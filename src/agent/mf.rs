//! Encodeur vidéo des cartes AMD et Intel, piloté par Media Foundation. Même usage que `nvenc` :
//! l'image reste sur la carte graphique, seul le flux compressé en sort.
use crate::config::Codec;
use crate::mp4::VideoCodec;
use crate::nvenc::{bitstream, Params};
use crate::win::log;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{IUnknown, IUnknown_Vtbl, Interface, Result as WResult, GUID, HRESULT};
use windows::Win32::Foundation::{E_FAIL, E_NOINTERFACE, E_NOTIMPL, LUID, S_OK};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;

/// Certains encodeurs gardent plusieurs images avant de rendre la première.
pub const SURFACES: usize = 8;
/// Images en attente d'une place dans l'encodeur : au-delà, la capture attend.
const WAITING: usize = 3;
/// Un pilote bloqué ne doit pas figer la capture pour toujours.
const STUCK: Duration = Duration::from_secs(5);

/// Compte les lectures en cours d'une surface. Windows y voit un objet COM, qu'il appelle
/// depuis ses propres fils quand l'encodeur a rendu une image.
#[repr(C)]
struct Uses {
    vtable: &'static IMFAsyncCallback_Vtbl,
    count: AtomicU32,
}

impl Uses {
    const VTABLE: IMFAsyncCallback_Vtbl = IMFAsyncCallback_Vtbl {
        base__: IUnknown_Vtbl { QueryInterface: Self::query, AddRef: Self::add_ref, Release: Self::release },
        GetParameters: Self::parameters,
        Invoke: Self::freed,
    };

    fn new() -> Arc<Self> {
        Arc::new(Self { vtable: &Self::VTABLE, count: AtomicU32::new(0) })
    }

    fn callback(self: &Arc<Self>) -> IMFAsyncCallback {
        // Une référence COM est une référence de l'`Arc` : `Release` la rend.
        unsafe { IMFAsyncCallback::from_raw(Arc::into_raw(self.clone()) as *mut c_void) }
    }

    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        let known = *iid == IMFAsyncCallback::IID || *iid == IUnknown::IID;
        *out = if known { this } else { std::ptr::null_mut() };
        if !known {
            return E_NOINTERFACE;
        }
        Self::add_ref(this);
        S_OK
    }
    /// Le nombre rendu ne sert à personne : COM le réserve au débogage.
    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        Arc::increment_strong_count(this as *const Self);
        2
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        Arc::decrement_strong_count(this as *const Self);
        1
    }
    unsafe extern "system" fn parameters(_: *mut c_void, _: *mut u32, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn freed(this: *mut c_void, _: *mut c_void) -> HRESULT {
        (*(this as *const Self)).count.fetch_sub(1, AcqRel);
        S_OK
    }
}

struct Surface {
    tex: ID3D11Texture2D,
    uses: Arc<Uses>,
}

pub struct Encoder {
    activate: IMFActivate,
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    /// Gardé tant que l'encodeur vit.
    _manager: IMFDXGIDeviceManager,
    codec: Codec,
    fps: i64,
    surfaces: Vec<Surface>,
    waiting: VecDeque<(usize, i64)>,
    /// Images que l'encodeur réclame, et paquets qu'il tient prêts.
    needs: u32,
    ready: u32,
    config: Option<VideoCodec>,
    last_key: Option<i64>,
}

fn pair(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

/// Encodeur matériel de cette carte graphique, et son nom.
fn find(luid: LUID, codec: &GUID) -> WResult<Option<(IMFActivate, String)>> {
    let ty = |sub| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: sub };
    unsafe {
        let mut at = None;
        MFCreateAttributes(&mut at, 1)?;
        let at = at.ok_or(E_FAIL)?;
        let id = std::slice::from_raw_parts((&luid as *const LUID).cast::<u8>(), size_of::<LUID>());
        at.SetBlob(&MFT_ENUM_ADAPTER_LUID, id)?;
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        let (input, output) = (ty(MFVideoFormat_NV12), ty(*codec));
        MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(&input), Some(&output), &at, &mut list, &mut n)?;
        let mut first = None;
        for i in 0..n as usize {
            let a = std::ptr::read(list.add(i));
            first = first.or(a);
        }
        if !list.is_null() {
            CoTaskMemFree(Some(list.cast()));
        }
        Ok(first.map(|a| {
            let (mut p, mut len) = (windows::core::PWSTR::null(), 0);
            let name = match a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len) {
                Ok(()) => {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0.cast()));
                    s
                }
                Err(_) => "encodeur sans nom".into(),
            };
            (a, name)
        }))
    }
}

impl Encoder {
    pub fn new(device: &ID3D11Device, p: &Params) -> Result<Self, String> {
        let (sub, name) = match p.codec {
            Codec::H264 => (MFVideoFormat_H264, "H.264"),
            Codec::Hevc => (MFVideoFormat_HEVC, "HEVC"),
            Codec::Av1 => (MFVideoFormat_AV1, "AV1"),
        };
        let failed = |e: windows::core::Error| format!("encodeur vidéo {name} : {e}");
        let luid = unsafe { device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()?.GetDesc()) }.map_err(failed)?.AdapterLuid;
        let Some((activate, label)) = find(luid, &sub).map_err(failed)? else {
            return Err(match p.codec {
                Codec::H264 => "cette carte graphique n'a pas d'encodeur vidéo, ou son pilote est à mettre à jour".into(),
                _ => format!("cette carte graphique ne sait pas enregistrer en {name}. Choisis H.264 dans les réglages"),
            });
        };
        let me = Self::open(device, p, sub, activate).map_err(failed)?;
        log(format!("encodeur : {label}, {name}"));
        Ok(me)
    }

    fn open(device: &ID3D11Device, p: &Params, sub: GUID, activate: IMFActivate) -> WResult<Self> {
        unsafe {
            let mft: IMFTransform = activate.ActivateObject()?;
            let at = mft.GetAttributes()?;
            at.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let _ = at.SetUINT32(&MF_LOW_LATENCY, 1);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(device, token)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let me = Self {
                events: mft.cast()?,
                api: mft.cast().ok(),
                activate,
                mft,
                _manager: manager,
                codec: p.codec,
                fps: p.fps as i64,
                surfaces: Vec::new(),
                waiting: VecDeque::new(),
                needs: 0,
                ready: 0,
                config: None,
                last_key: None,
            };
            // Mêmes choix qu'avec NVENC. Chaque pilote en accepte une partie.
            let mean = p.bitrate_mbps * 1_000_000;
            let modes = [
                eAVEncCommonRateControlMode_PeakConstrainedVBR,
                eAVEncCommonRateControlMode_UnconstrainedVBR,
                eAVEncCommonRateControlMode_CBR,
            ];
            let _ = modes.iter().any(|m| me.set(&CODECAPI_AVEncCommonRateControlMode, (m.0 as u32).into()));
            me.set(&CODECAPI_AVEncCommonMeanBitRate, mean.into());
            me.set(&CODECAPI_AVEncCommonMaxBitRate, (mean / 2 * 3).into());
            me.set(&CODECAPI_AVEncMPVGOPSize, (p.fps * 2).into());
            me.set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
            me.set(&CODECAPI_AVLowLatencyMode, true.into());

            let ty = |sub: &GUID| -> WResult<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(p.width, p.height))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(p.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let out = ty(&sub)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, mean)?;
            if p.codec == Codec::H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            me.mft.SetOutputType(0, &out, 0)?;
            me.mft.SetInputType(0, &ty(&MFVideoFormat_NV12)?, 0)?;
            me.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            me.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(me)
        }
    }

    fn set(&self, what: &GUID, v: VARIANT) -> bool {
        self.api.as_ref().is_some_and(|a| unsafe { a.SetValue(what, &v) }.is_ok())
    }

    pub fn register(&mut self, tex: &ID3D11Texture2D) {
        self.surfaces.push(Surface { tex: tex.clone(), uses: Uses::new() });
    }

    pub fn free_surface(&self) -> Option<usize> {
        self.surfaces.iter().position(|s| s.uses.count.load(Acquire) == 0)
    }

    /// Confie une surface à l'encodeur et récupère les images terminées. La même surface peut
    /// resservir si l'image n'a pas changé. `sink(configuration du décodeur, image, image clé,
    /// données)`.
    pub fn encode(&mut self, surface: usize, frame: i64, mut sink: impl FnMut(&VideoCodec, i64, bool, &[u8])) -> Result<(), String> {
        self.surfaces[surface].uses.count.fetch_add(1, AcqRel);
        self.waiting.push_back((surface, frame));
        let since = Instant::now();
        loop {
            self.drain(&mut sink)?;
            if self.waiting.len() < WAITING {
                return Ok(());
            }
            if since.elapsed() > STUCK {
                return Err("l'encodeur vidéo ne répond plus".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Lit les demandes de l'encodeur et lui donne les images en attente.
    fn pump(&mut self) -> WResult<()> {
        loop {
            match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => unsafe {
                    e.GetStatus()?.ok()?;
                    let ty = MF_EVENT_TYPE(e.GetType()? as i32);
                    if ty == METransformNeedInput {
                        self.needs += 1;
                    } else if ty == METransformHaveOutput {
                        self.ready += 1;
                    }
                },
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                Err(e) => return Err(e),
            }
        }
        while self.needs > 0 {
            let Some((surface, frame)) = self.waiting.pop_front() else { break };
            self.needs -= 1;
            self.feed(surface, frame)?;
        }
        Ok(())
    }

    fn feed(&mut self, surface: usize, frame: i64) -> WResult<()> {
        // L'intervalle demandé à l'ouverture n'est pas toujours respecté.
        let gop = self.fps * 2;
        if self.last_key.is_some_and(|k| frame - k > gop + self.fps / 2) {
            self.set(&CODECAPI_AVEncVideoForceKeyFrame, 1u32.into());
            self.last_key = Some(frame);
        }
        let s = &self.surfaces[surface];
        let time = |f: i64| f * 10_000_000 / self.fps;
        unsafe {
            let tracked = MFCreateTrackedSample()?;
            let sample: IMFSample = tracked.cast()?;
            sample.AddBuffer(&MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &s.tex, 0, false)?)?;
            sample.SetSampleTime(time(frame))?;
            sample.SetSampleDuration(time(frame + 1) - time(frame))?;
            tracked.SetAllocator(&s.uses.callback(), None)?;
            self.mft.ProcessInput(0, &sample, 0)
        }
    }

    fn drain(&mut self, sink: &mut impl FnMut(&VideoCodec, i64, bool, &[u8])) -> Result<(), String> {
        let failed = |e: windows::core::Error| format!("encodeur vidéo : {e}");
        self.pump().map_err(failed)?;
        while self.ready > 0 {
            self.ready -= 1;
            if let Some(s) = self.output().map_err(failed)? {
                self.read(&s, sink)?;
            }
        }
        self.pump().map_err(failed)
    }

    fn output(&mut self) -> WResult<Option<IMFSample>> {
        unsafe {
            let info = self.mft.GetOutputStreamInfo(0)?;
            let provides = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            let mine = if info.dwFlags & provides as u32 == 0 {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                Some(s)
            } else {
                None
            };
            let mut o = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(mine), ..Default::default() }];
            let mut st = 0;
            let r = self.mft.ProcessOutput(0, &mut o, &mut st);
            let sample = ManuallyDrop::take(&mut o[0].pSample);
            ManuallyDrop::drop(&mut o[0].pEvents);
            match r {
                Ok(()) => Ok(sample),
                // Le pilote précise le format du flux : on l'accepte, l'image suivra.
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.mft.SetOutputType(0, &self.mft.GetOutputAvailableType(0, 0)?, 0)?;
                    Ok(None)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
                Err(e) => Err(e),
            }
        }
    }

    fn read(&mut self, s: &IMFSample, sink: &mut impl FnMut(&VideoCodec, i64, bool, &[u8])) -> Result<(), String> {
        let failed = |e: windows::core::Error| format!("encodeur vidéo : {e}");
        unsafe {
            let frame = (s.GetSampleTime().map_err(failed)? * self.fps + 5_000_000) / 10_000_000;
            let key = s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let b = s.ConvertToContiguousBuffer().map_err(failed)?;
            let (mut p, mut len) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut len)).map_err(failed)?;
            let data = if p.is_null() { &[][..] } else { std::slice::from_raw_parts(p, len as usize) };
            if key {
                self.last_key = self.last_key.max(Some(frame));
            }
            let mut r = Ok(());
            if self.config.is_none() {
                self.config = self.header(data);
                if self.config.is_none() && key {
                    r = Err("en-tête vidéo illisible".into());
                }
            }
            // Rien ne se lit sans l'en-tête ni avant la première image clé.
            if let (Some(c), Some(_), false) = (&self.config, self.last_key, data.is_empty()) {
                sink(c, frame, key, data);
            }
            b.Unlock().map_err(failed)?;
            r
        }
    }

    /// L'en-tête est dans la première image clé ou, à défaut, dans le format annoncé.
    fn header(&self, data: &[u8]) -> Option<VideoCodec> {
        let parse = |raw: &[u8]| match self.codec {
            Codec::H264 => bitstream::avcc(raw).map(VideoCodec::H264),
            Codec::Hevc => bitstream::hvcc(raw).map(VideoCodec::Hevc),
            Codec::Av1 => bitstream::av1c(raw).map(VideoCodec::Av1),
        };
        parse(data).or_else(|| unsafe {
            let t = self.mft.GetOutputCurrentType(0).ok()?;
            let mut raw = vec![0; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize];
            t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut raw, None).ok()?;
            parse(&raw)
        })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_rendue_par_windows() {
        let uses = Uses::new();
        uses.count.store(1, Release);
        unsafe {
            let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
            let sample = MFCreateTrackedSample().unwrap();
            sample.SetAllocator(&uses.callback(), None).unwrap();
            assert_eq!(uses.count.load(Acquire), 1, "échantillon encore tenu");
            drop(sample);
            // Windows prévient depuis un autre fil.
            for _ in 0..200 {
                if uses.count.load(Acquire) == 0 && Arc::strong_count(&uses) == 1 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = MFShutdown();
        }
        assert_eq!((uses.count.load(Acquire), Arc::strong_count(&uses)), (0, 1));
    }
}
