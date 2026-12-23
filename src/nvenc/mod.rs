//! Pilotage direct de NVENC. La DLL vient du pilote NVIDIA et est chargée à la demande.
pub mod bitstream;
mod sys;

use crate::config::Codec;
use crate::mp4::VideoCodec;
use std::collections::VecDeque;
use std::ffi::{c_void, CStr};
use sys::*;
use windows::core::{s, w, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

pub type Result<T> = std::result::Result<T, String>;

/// Images confiées au GPU avant d'attendre la plus ancienne : le fil de capture ne
/// bloque pas même si le jeu sature la carte.
const IN_FLIGHT: usize = 3;
/// `drain` en laisse au plus `IN_FLIGHT - 1` en cours : il reste toujours une surface
/// et un tampon de sortie libres pour l'image suivante.
pub const SURFACES: usize = IN_FLIGHT;

struct Surface {
    registered: *mut c_void,
    mapped: *mut c_void,
    refs: u32,
}

struct Pending {
    surface: usize,
    bitstream: *mut c_void,
    frame: i64,
}

pub struct Params {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: Codec,
    pub bitrate_mbps: u32,
}

pub struct Encoder {
    api: NV_ENCODE_API_FUNCTION_LIST,
    enc: *mut c_void,
    codec: Codec,
    size: (u32, u32),
    surfaces: Vec<Surface>,
    /// Garde les textures en vie jusqu'à la fermeture de la session.
    textures: Vec<ID3D11Texture2D>,
    free: Vec<*mut c_void>,
    pending: VecDeque<Pending>,
    submitted: u32,
}

macro_rules! call {
    ($self:expr, $f:ident $(, $a:expr)*) => {{
        let st = ($self.api.$f.ok_or(concat!("NVENC : ", stringify!($f), " indisponible"))?)($self.enc $(, $a)*);
        $self.check(st, stringify!($f))
    }};
}

impl Encoder {
    pub fn new(device: &ID3D11Device, p: &Params) -> Result<Self> {
        unsafe {
            let dll = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| "NVENC introuvable : une carte NVIDIA et son pilote sont requis")?;
            type Create =
                unsafe extern "system" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS;
            let create: Create = std::mem::transmute(
                GetProcAddress(dll, s!("NvEncodeAPICreateInstance")).ok_or("NVENC incomplet")?,
            );
            let mut api = NV_ENCODE_API_FUNCTION_LIST {
                version: NV_ENCODE_API_FUNCTION_LIST_VER,
                ..Default::default()
            };
            if create(&mut api) != NVENCSTATUS::NV_ENC_SUCCESS {
                return Err("pilote NVIDIA trop ancien pour NVENC 12.1".into());
            }
            let mut me = Self {
                api,
                enc: std::ptr::null_mut(),
                codec: p.codec,
                size: (p.width, p.height),
                surfaces: Vec::new(),
                textures: Vec::new(),
                free: Vec::new(),
                pending: VecDeque::new(),
                submitted: 0,
            };
            let mut open = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
                version: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
                deviceType: NV_ENC_DEVICE_TYPE::NV_ENC_DEVICE_TYPE_DIRECTX,
                device: device.as_raw(),
                apiVersion: NVENCAPI_VERSION,
                ..Default::default()
            };
            let open_fn = me.api.nvEncOpenEncodeSessionEx.ok_or("NVENC incomplet")?;
            let mut enc = std::ptr::null_mut();
            let st = open_fn(&mut open, &mut enc);
            me.enc = enc;
            me.check(st, "nvEncOpenEncodeSessionEx")?;
            me.init(p)?;
            for _ in 0..SURFACES {
                let mut b = NV_ENC_CREATE_BITSTREAM_BUFFER {
                    version: NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
                    ..Default::default()
                };
                call!(me, nvEncCreateBitstreamBuffer, &mut b)?;
                me.free.push(b.bitstreamBuffer);
            }
            Ok(me)
        }
    }

    unsafe fn init(&mut self, p: &Params) -> Result<()> {
        let codec = match p.codec {
            Codec::H264 => NV_ENC_CODEC_H264_GUID,
            Codec::Hevc => NV_ENC_CODEC_HEVC_GUID,
            Codec::Av1 => NV_ENC_CODEC_AV1_GUID,
        };
        let tuning = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_HIGH_QUALITY;
        let mut preset = NV_ENC_PRESET_CONFIG {
            version: NV_ENC_PRESET_CONFIG_VER,
            ..Default::default()
        };
        preset.presetCfg.version = NV_ENC_CONFIG_VER;
        call!(self, nvEncGetEncodePresetConfigEx, codec, NV_ENC_PRESET_P4_GUID, tuning, &mut preset)?;

        let mut cfg = preset.presetCfg;
        // Une image clé toutes les 2 s : début de clip précis sans gaspiller de débit.
        let gop = p.fps * 2;
        cfg.gopLength = gop;
        cfg.frameIntervalP = 1; // pas d'images B : ni réordonnancement, ni latence
        let rc = &mut cfg.rcParams;
        rc.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_VBR;
        rc.averageBitRate = p.bitrate_mbps * 1_000_000;
        rc.maxBitRate = rc.averageBitRate / 2 * 3;
        rc.vbvBufferSize = rc.averageBitRate / 2 * 3;
        rc.vbvInitialDelay = 0;
        rc.multiPass = NV_ENC_MULTI_PASS::NV_ENC_MULTI_PASS_DISABLED;
        rc.set_enableAQ(1);
        rc.set_enableLookahead(0);
        rc.lookaheadDepth = 0;

        let bt709 = (
            NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709,
            NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709,
            NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_BT709,
        );
        let vui = |v: &mut NV_ENC_CONFIG_H264_VUI_PARAMETERS| {
            v.videoSignalTypePresentFlag = 1;
            v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
            v.videoFullRangeFlag = 0;
            v.colourDescriptionPresentFlag = 1;
            (v.colourPrimaries, v.transferCharacteristics, v.colourMatrix) = bt709;
        };
        // Les en-têtes (SPS, PPS…) vont dans le MP4, pas dans chaque image clé.
        match p.codec {
            Codec::H264 => {
                let c = &mut cfg.encodeCodecConfig.h264Config;
                c.idrPeriod = gop;
                c.sliceMode = 3;
                c.sliceModeData = 1;
                c.set_repeatSPSPPS(0);
                c.set_outputAUD(0);
                vui(&mut c.h264VUIParameters);
            }
            Codec::Hevc => {
                let c = &mut cfg.encodeCodecConfig.hevcConfig;
                c.idrPeriod = gop;
                c.sliceMode = 3;
                c.sliceModeData = 1;
                c.set_repeatSPSPPS(0);
                c.set_outputAUD(0);
                vui(&mut c.hevcVUIParameters);
            }
            Codec::Av1 => {
                let c = &mut cfg.encodeCodecConfig.av1Config;
                c.idrPeriod = gop;
                c.set_repeatSeqHdr(0);
                (c.colorPrimaries, c.transferCharacteristics, c.matrixCoefficients) = bt709;
                c.colorRange = 0;
            }
        }
        let mut ip = NV_ENC_INITIALIZE_PARAMS {
            version: NV_ENC_INITIALIZE_PARAMS_VER,
            encodeGUID: codec,
            presetGUID: NV_ENC_PRESET_P4_GUID,
            encodeWidth: p.width,
            encodeHeight: p.height,
            darWidth: p.width,
            darHeight: p.height,
            frameRateNum: p.fps,
            frameRateDen: 1,
            enablePTD: 1,
            encodeConfig: &mut cfg,
            maxEncodeWidth: p.width,
            maxEncodeHeight: p.height,
            tuningInfo: tuning,
            ..Default::default()
        };
        call!(self, nvEncInitializeEncoder, &mut ip)
            .map_err(|e| format!("{e} (codec ou résolution non pris en charge ?)"))
    }

    fn check(&self, st: NVENCSTATUS, what: &str) -> Result<()> {
        if st == NVENCSTATUS::NV_ENC_SUCCESS {
            return Ok(());
        }
        let detail = (!self.enc.is_null())
            .then_some(self.api.nvEncGetLastErrorString)
            .flatten()
            .map(|f| unsafe {
                let p = f(self.enc);
                if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            })
            .unwrap_or_default();
        Err(format!("NVENC {what} : code {} {detail}", st as i32))
    }

    /// Déclare une texture NV12 ; son numéro est l'ordre d'appel.
    pub fn register(&mut self, tex: &ID3D11Texture2D) -> Result<()> {
        let mut r = NV_ENC_REGISTER_RESOURCE {
            version: NV_ENC_REGISTER_RESOURCE_VER,
            resourceType: NV_ENC_INPUT_RESOURCE_TYPE::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
            width: self.size.0,
            height: self.size.1,
            resourceToRegister: tex.as_raw(),
            bufferFormat: NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_NV12,
            ..Default::default()
        };
        unsafe { call!(self, nvEncRegisterResource, &mut r)? };
        self.surfaces.push(Surface {
            registered: r.registeredResource,
            mapped: std::ptr::null_mut(),
            refs: 0,
        });
        self.textures.push(tex.clone());
        Ok(())
    }

    /// Surface que l'encodeur ne lit plus et que l'on peut donc réécrire.
    pub fn free_surface(&self) -> Option<usize> {
        self.surfaces.iter().position(|s| s.refs == 0)
    }

    /// Lance l'encodage d'une surface. La même peut resservir si l'image n'a pas changé.
    pub fn submit(&mut self, surface: usize, frame: i64) -> Result<()> {
        unsafe {
            if self.surfaces[surface].refs == 0 {
                let mut m = NV_ENC_MAP_INPUT_RESOURCE {
                    version: NV_ENC_MAP_INPUT_RESOURCE_VER,
                    registeredResource: self.surfaces[surface].registered,
                    ..Default::default()
                };
                call!(self, nvEncMapInputResource, &mut m)?;
                self.surfaces[surface].mapped = m.mappedResource;
            }
            let bitstream = *self.free.last().ok_or("NVENC : file pleine")?;
            let mut pic = NV_ENC_PIC_PARAMS {
                version: NV_ENC_PIC_PARAMS_VER,
                inputWidth: self.size.0,
                inputHeight: self.size.1,
                inputPitch: self.size.0,
                frameIdx: self.submitted,
                inputTimeStamp: frame as u64,
                inputBuffer: self.surfaces[surface].mapped,
                outputBitstream: bitstream,
                bufferFmt: NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_NV12,
                pictureStruct: NV_ENC_PIC_STRUCT::NV_ENC_PIC_STRUCT_FRAME,
                ..Default::default()
            };
            call!(self, nvEncEncodePicture, &mut pic)?;
            self.free.pop();
            self.submitted = self.submitted.wrapping_add(1);
            self.surfaces[surface].refs += 1;
            self.pending.push_back(Pending { surface, bitstream, frame });
            Ok(())
        }
    }

    /// Récupère les images terminées au-delà de la file autorisée.
    /// `sink(image, image clé, nombre de tranches, données)`.
    pub fn drain(&mut self, mut sink: impl FnMut(i64, bool, u32, &[u8])) -> Result<()> {
        while self.pending.len() >= IN_FLIGHT {
            let p = self.pending.pop_front().unwrap();
            // Rendu tout de suite : détruit avec les autres même si la suite échoue.
            self.free.push(p.bitstream);
            unsafe {
                let mut l = NV_ENC_LOCK_BITSTREAM {
                    version: NV_ENC_LOCK_BITSTREAM_VER,
                    outputBitstream: p.bitstream,
                    ..Default::default()
                };
                call!(self, nvEncLockBitstream, &mut l)?;
                let data = std::slice::from_raw_parts(
                    l.bitstreamBufferPtr as *const u8,
                    l.bitstreamSizeInBytes as usize,
                );
                let key = l.pictureType == NV_ENC_PIC_TYPE::NV_ENC_PIC_TYPE_IDR;
                sink(p.frame, key, l.numSlices, data);
                call!(self, nvEncUnlockBitstream, p.bitstream)?;
                let s = &mut self.surfaces[p.surface];
                s.refs -= 1;
                if s.refs == 0 {
                    let m = std::mem::replace(&mut s.mapped, std::ptr::null_mut());
                    call!(self, nvEncUnmapInputResource, m)?;
                }
            }
        }
        Ok(())
    }

    /// Configuration du décodeur, à placer dans le MP4.
    pub fn codec_config(&self) -> Result<VideoCodec> {
        let mut buf = [0u8; 1024];
        let mut len = 0u32;
        let mut p = NV_ENC_SEQUENCE_PARAM_PAYLOAD {
            version: NV_ENC_SEQUENCE_PARAM_PAYLOAD_VER,
            inBufferSize: buf.len() as u32,
            spsppsBuffer: buf.as_mut_ptr().cast(),
            outSPSPPSPayloadSize: &mut len,
            ..Default::default()
        };
        unsafe { call!(self, nvEncGetSequenceParams, &mut p)? };
        let raw = &buf[..len as usize];
        match self.codec {
            Codec::H264 => bitstream::avcc(raw).map(VideoCodec::H264),
            Codec::Hevc => bitstream::hvcc(raw).map(VideoCodec::Hevc),
            Codec::Av1 => bitstream::av1c(raw).map(VideoCodec::Av1),
        }
        .ok_or_else(|| "en-tête vidéo illisible".into())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if self.enc.is_null() {
            return;
        }
        unsafe {
            // Attend les images en cours avant de rendre les ressources.
            for p in std::mem::take(&mut self.pending) {
                let mut l = NV_ENC_LOCK_BITSTREAM {
                    version: NV_ENC_LOCK_BITSTREAM_VER,
                    outputBitstream: p.bitstream,
                    ..Default::default()
                };
                if let (Some(lock), Some(unlock)) =
                    (self.api.nvEncLockBitstream, self.api.nvEncUnlockBitstream)
                {
                    if lock(self.enc, &mut l) == NVENCSTATUS::NV_ENC_SUCCESS {
                        unlock(self.enc, p.bitstream);
                    }
                }
                self.free.push(p.bitstream);
            }
            for s in &self.surfaces {
                if let (false, Some(f)) = (s.mapped.is_null(), self.api.nvEncUnmapInputResource) {
                    f(self.enc, s.mapped);
                }
                if let Some(f) = self.api.nvEncUnregisterResource {
                    f(self.enc, s.registered);
                }
            }
            if let Some(f) = self.api.nvEncDestroyBitstreamBuffer {
                self.free.iter().for_each(|b| {
                    f(self.enc, *b);
                });
            }
            if let Some(f) = self.api.nvEncDestroyEncoder {
                f(self.enc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use NVENCSTATUS::{NV_ENC_ERR_GENERIC, NV_ENC_SUCCESS};

    /// Faux pilote : note les appels, sans carte graphique ni session réelle.
    #[derive(Default)]
    struct Fake {
        mapped: Vec<usize>,
        waiting: VecDeque<(usize, usize)>,
        destroyed: Vec<usize>,
        unregistered: usize,
        closed: bool,
        fail_encode: bool,
        fail_lock: bool,
    }
    thread_local!(static FAKE: RefCell<Fake> = RefCell::default());
    fn fake<T>(f: impl FnOnce(&mut Fake) -> T) -> T {
        FAKE.with(|x| f(&mut x.borrow_mut()))
    }
    fn status(fail: bool) -> NVENCSTATUS {
        if fail { NV_ENC_ERR_GENERIC } else { NV_ENC_SUCCESS }
    }

    unsafe extern "C" fn map(_: *mut c_void, m: *mut NV_ENC_MAP_INPUT_RESOURCE) -> NVENCSTATUS {
        (*m).mappedResource = (*m).registeredResource;
        fake(|f| f.mapped.push((*m).registeredResource as usize));
        NV_ENC_SUCCESS
    }
    unsafe extern "C" fn unmap(_: *mut c_void, r: *mut c_void) -> NVENCSTATUS {
        fake(|f| {
            let i = f.mapped.iter().position(|m| *m == r as usize).expect("surface non déclarée");
            f.mapped.remove(i);
        });
        NV_ENC_SUCCESS
    }
    unsafe extern "C" fn encode(_: *mut c_void, p: *mut NV_ENC_PIC_PARAMS) -> NVENCSTATUS {
        fake(|f| {
            if !f.fail_encode {
                let out = (*p).outputBitstream as usize;
                assert!(f.waiting.iter().all(|w| w.1 != out), "tampon de sortie déjà pris");
                f.waiting.push_back(((*p).inputBuffer as usize, out));
            }
            status(f.fail_encode)
        })
    }
    unsafe extern "C" fn lock(_: *mut c_void, l: *mut NV_ENC_LOCK_BITSTREAM) -> NVENCSTATUS {
        static DATA: [u8; 4] = [1, 2, 3, 4];
        fake(|f| {
            if !f.fail_lock {
                let w = f.waiting.pop_front().unwrap();
                assert_eq!(w.1, (*l).outputBitstream as usize, "images rendues dans le désordre");
                (*l).bitstreamBufferPtr = DATA.as_ptr() as *mut c_void;
                (*l).bitstreamSizeInBytes = 4;
            }
            status(f.fail_lock)
        })
    }
    unsafe extern "C" fn unlock(_: *mut c_void, _: *mut c_void) -> NVENCSTATUS {
        NV_ENC_SUCCESS
    }
    unsafe extern "C" fn destroy_buffer(_: *mut c_void, b: *mut c_void) -> NVENCSTATUS {
        fake(|f| f.destroyed.push(b as usize));
        NV_ENC_SUCCESS
    }
    unsafe extern "C" fn unregister(_: *mut c_void, _: *mut c_void) -> NVENCSTATUS {
        fake(|f| f.unregistered += 1);
        NV_ENC_SUCCESS
    }
    unsafe extern "C" fn close(_: *mut c_void) -> NVENCSTATUS {
        fake(|f| f.closed = true);
        NV_ENC_SUCCESS
    }

    /// Encodeur branché sur le faux pilote : surfaces 1, 2, 3… et tampons 101, 102, 103…
    fn encoder(count: usize) -> Encoder {
        FAKE.with(|f| *f.borrow_mut() = Fake::default());
        let ptr = |n: usize| n as *mut c_void;
        Encoder {
            api: NV_ENCODE_API_FUNCTION_LIST {
                nvEncMapInputResource: Some(map),
                nvEncUnmapInputResource: Some(unmap),
                nvEncEncodePicture: Some(encode),
                nvEncLockBitstream: Some(lock),
                nvEncUnlockBitstream: Some(unlock),
                nvEncDestroyBitstreamBuffer: Some(destroy_buffer),
                nvEncUnregisterResource: Some(unregister),
                nvEncDestroyEncoder: Some(close),
                ..Default::default()
            },
            enc: ptr(1),
            codec: Codec::H264,
            size: (1920, 1080),
            surfaces: (1..=count)
                .map(|n| Surface { registered: ptr(n), mapped: ptr(0), refs: 0 })
                .collect(),
            textures: Vec::new(),
            free: (1..=count).map(|n| ptr(100 + n)).collect(),
            pending: VecDeque::new(),
            submitted: 0,
        }
    }

    fn all_released(count: usize) {
        fake(|f| {
            f.destroyed.sort();
            assert_eq!(f.destroyed, (101..=100 + count).collect::<Vec<_>>());
            assert!(f.mapped.is_empty() && f.unregistered == count && f.closed);
        });
    }

    /// Déroule la boucle de capture. Rend la surface choisie et les images sorties à chaque tour.
    fn play(count: usize) -> Vec<(usize, Vec<i64>)> {
        let mut e = encoder(count);
        let (mut current, mut seed, mut log) = (None, 7u32, Vec::new());
        for i in 0..5000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            // Tantôt tout change, tantôt rien, tantôt une image sur deux.
            let changed = match i / 500 % 3 { 0 => true, 1 => i % 100 == 0, _ => seed >> 16 & 1 == 0 };
            if changed || current.is_none() {
                let s = e.free_surface().expect("aucune surface libre");
                let id = s + 1;
                assert!(fake(|f| f.waiting.iter().all(|w| w.0 != id)), "surface encore lue");
                current = Some(s);
            }
            e.submit(current.unwrap(), i).unwrap();
            let mut out = Vec::new();
            e.drain(|f, _, _, d| {
                assert_eq!(d, [1, 2, 3, 4]);
                out.push(f)
            })
            .unwrap();
            log.push((current.unwrap(), out));
        }
        drop(e);
        all_released(count);
        log
    }

    #[test]
    fn la_quatrieme_surface_ne_servait_jamais() {
        let new = play(SURFACES);
        assert_eq!(new, play(IN_FLIGHT + 1));
        assert!(new[1].1.is_empty());
        assert_eq!(new[2].1, vec![0i64]);
    }

    #[test]
    fn tout_est_rendu_apres_un_echec() {
        let mut e = encoder(SURFACES);
        fake(|f| f.fail_encode = true);
        assert!(e.submit(0, 0).is_err());
        drop(e);
        all_released(SURFACES);

        let mut e = encoder(SURFACES);
        for i in 0..SURFACES {
            e.submit(i, i as i64).unwrap();
        }
        fake(|f| f.fail_lock = true);
        assert!(e.drain(|_, _, _, _| {}).is_err());
        drop(e);
        all_released(SURFACES);
    }
}
