//! Son du PC et micro (WASAPI), encodés en AAC au fil de l'eau.
//!
//! Chaque source est replacée sur l'horloge commune : les silences, que Windows ne
//! transmet pas, sont recréés, et l'image reste synchronisée.
use super::Shared;
use crate::config::{Config, Mic};
use crate::win::{log, now};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::core::Result as WResult;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;

pub const RATE: i64 = 48_000;
pub const FRAME: i64 = 1024;
pub const BITRATE: u32 = 192_000;
const POLL: Duration = Duration::from_millis(40);
/// Marge laissée aux paquets en retard avant de considérer qu'il y a silence.
const LATENESS: i64 = RATE / 10;
/// Écart d'horloge toléré avant de recaler.
const DRIFT: i64 = RATE / 50;

fn index(t0: i64, t: i64) -> i64 {
    (t - t0) * RATE / 10_000_000
}

/// Heure de capture annoncée, si elle est crédible. Certains pilotes en donnent une fausse :
/// la suivre rendrait la piste muette, ou remplirait la mémoire de silence.
fn plausible(at: Option<i64>, t: i64) -> Option<i64> {
    at.filter(|at| (t - 30_000_000..=t + 10_000_000).contains(at))
}

/// File d'échantillons stéréo continue, repérée par l'indice de son premier élément.
struct Timeline {
    base: i64,
    data: VecDeque<f32>,
}

impl Timeline {
    fn end(&self) -> i64 {
        self.base + self.data.len() as i64 / 2
    }

    /// Place un paquet ; `None` pour du silence.
    fn place(&mut self, at: Option<i64>, frames: i64, samples: Option<&[f32]>) {
        let mut skip = 0;
        if let Some(at) = at {
            let delta = at - self.end();
            if delta > DRIFT {
                self.silence_to(at);
            } else if delta < -DRIFT {
                skip = (-delta).min(frames);
            }
        }
        match samples {
            Some(s) => self.data.extend(&s[skip as usize * 2..]),
            None => self.silence_to(self.end() + frames - skip),
        }
    }

    fn silence_to(&mut self, end: i64) {
        let n = (end - self.end()).max(0) as usize * 2;
        self.data.extend(std::iter::repeat_n(0.0, n));
    }

    /// Retire les premiers échantillons et les ajoute à `mix`. Deux boucles sur des blocs
    /// contigus, que le compilateur vectorise (9 fois plus rapide qu'en passant par la file).
    fn mix_into(&mut self, mix: &mut [f32]) {
        let (a, b) = self.data.as_slices();
        let (x, y) = mix.split_at_mut(a.len().min(mix.len()));
        x.iter_mut().zip(a).for_each(|(m, v)| *m += v);
        y.iter_mut().zip(b).for_each(|(m, v)| *m += v);
        self.data.drain(..mix.len());
        self.base += mix.len() as i64 / 2;
    }
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

struct Source {
    mic: bool,
    stream: Option<Stream>,
    retry_at: i64,
    line: Timeline,
}

fn device(en: &IMMDeviceEnumerator, mic: bool) -> WResult<(IMMDevice, String)> {
    unsafe {
        let d = en.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
        let id = d.GetId()?;
        let s = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as _));
        Ok((d, s))
    }
}

impl Stream {
    fn open(en: &IMMDeviceEnumerator, mic: bool) -> WResult<Self> {
        unsafe {
            let (d, id) = device(en, mic)?;
            let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
            let fmt = WAVEFORMATEX {
                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if !mic {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            // Tampon de 500 ms : large marge pour ne se réveiller que 25 fois par seconde.
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &fmt, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture, id })
        }
    }

    /// Vide les paquets en attente : heure de capture, nombre d'échantillons, contenu
    /// (`None` pour du silence).
    fn pump(&self, mut sink: impl FnMut(Option<i64>, i64, Option<&[f32]>)) -> WResult<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut qpc) = (std::ptr::null_mut(), 0, 0, 0u64);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                let flag = |f: _AUDCLNT_BUFFERFLAGS| flags & f.0 as u32 != 0;
                let at = (!flag(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR)).then_some(qpc as i64);
                let silent = flag(AUDCLNT_BUFFERFLAGS_SILENT) || data.is_null();
                let s = (!silent)
                    .then(|| std::slice::from_raw_parts(data as *const f32, frames as usize * 2));
                sink(at, frames as i64, s);
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Écoute le micro par défaut pour l'interface : son nom et son niveau. Rien n'est gardé.
pub struct MicMeter {
    en: IMMDeviceEnumerator,
    check_at: i64,
    stream: Stream,
    pub name: String,
}

impl MicMeter {
    /// COM doit déjà être initialisé sur ce fil.
    pub fn open() -> WResult<Self> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let stream = Stream::open(&en, true)?;
            let name = device(&en, true)?.0.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            Ok(Self { en, check_at: 0, stream, name })
        }
    }

    /// Plus forte valeur reçue depuis le dernier appel, de 0 à 1. Une erreur
    /// signale un micro débranché ou remplacé.
    pub fn peak(&mut self) -> WResult<f32> {
        // Quatre fois par seconde suffit : cette lecture bloque 2,4 ms, à chaque image sinon.
        let t = now();
        if t >= self.check_at {
            self.check_at = t + 2_500_000;
            if device(&self.en, true)?.1 != self.stream.id {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
        }
        let mut peak = 0f32;
        self.stream.pump(|_, _, s| peak = s.unwrap_or_default().iter().fold(peak, |m, v| v.abs().max(m)))?;
        Ok(peak)
    }
}

/// Encodeur AAC-LC fourni par Windows. Mesuré avec une salve de test : le paquet n
/// restitue bien les échantillons à partir de n * 1024, sans retard à compenser.
struct Aac {
    mft: IMFTransform,
    out: IMFSample,
    time: i64,
}

impl Aac {
    fn new(start: i64) -> WResult<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let ty = |sub, set: &dyn Fn(&IMFMediaType) -> WResult<()>| -> WResult<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                set(&t)?;
                Ok(t)
            };
            let output = ty(&MFAudioFormat_AAC, &|t| {
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, BITRATE / 8)
            })?;
            let input = ty(&MFAudioFormat_PCM, &|t| {
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * 4)
            })?;
            mft.SetOutputType(0, &output, 0)?;
            mft.SetInputType(0, &input, 0)?;
            let size = mft.GetOutputStreamInfo(0)?.cbSize.max(8192);
            let out = MFCreateSample()?;
            out.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { mft, out, time: start })
        }
    }

    fn encode(&mut self, pcm: &[i16], mut sink: impl FnMut(i64, &[u8])) -> WResult<()> {
        unsafe {
            let bytes = std::mem::size_of_val(pcm);
            let buf = MFCreateMemoryBuffer(bytes as u32)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr().cast(), p, bytes);
            buf.Unlock()?;
            buf.SetCurrentLength(bytes as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&buf)?;
            s.SetSampleTime(0)?;
            self.mft.ProcessInput(0, &s, 0)?;
            loop {
                self.out.GetBufferByIndex(0)?.SetCurrentLength(0)?;
                let mut o = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self.out.clone())),
                    ..Default::default()
                }];
                let mut st = 0;
                let r = self.mft.ProcessOutput(0, &mut o, &mut st);
                ManuallyDrop::drop(&mut o[0].pSample);
                ManuallyDrop::drop(&mut o[0].pEvents);
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                let b = self.out.GetBufferByIndex(0)?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut len))?;
                sink(self.time, std::slice::from_raw_parts(p, len as usize));
                b.Unlock()?;
                self.time += FRAME;
            }
        }
    }
}

/// Sources à mélanger pour chaque piste.
pub fn track_layout(cfg: &Config) -> Vec<Vec<bool>> {
    match (cfg.desktop_audio, cfg.mic) {
        (true, Mic::Off) => vec![vec![false]],
        (true, Mic::Mixed) => vec![vec![false, true]],
        (true, Mic::Separate) => vec![vec![false], vec![true]],
        (false, Mic::Off) => vec![],
        (false, _) => vec![vec![true]],
    }
}

pub fn run(cfg: &Config, sh: &Shared) -> Result<(), super::video::Error> {
    let layout = track_layout(cfg);
    if layout.is_empty() {
        return Ok(());
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
    }
    let en: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut done = index(sh.t0, now());
    let mut sources: Vec<Source> = layout
        .iter()
        .flatten()
        .map(|&mic| Source {
            mic,
            stream: None,
            retry_at: 0,
            line: Timeline { base: done, data: VecDeque::new() },
        })
        .collect();
    let mut encoders = layout.iter().map(|_| Aac::new(done)).collect::<WResult<Vec<_>>>()?;
    let (mut mix, mut pcm) = (Vec::new(), Vec::new());
    let mut check_at = now() + 20_000_000;
    while !sh.stop.load(Relaxed) {
        std::thread::sleep(POLL);
        let t = now();
        let check = t >= check_at;
        if check {
            check_at = t + 20_000_000;
        }
        for s in &mut sources {
            if s.stream.is_none() && t >= s.retry_at {
                match Stream::open(&en, s.mic) {
                    Ok(st) => s.stream = Some(st),
                    Err(e) => {
                        if s.retry_at == 0 {
                            log(format!("{} indisponible : {e}", if s.mic { "micro" } else { "son du PC" }));
                        }
                        s.retry_at = t + 20_000_000;
                    }
                }
            }
            if let Some(st) = &s.stream {
                // Suit le périphérique par défaut (casque branché, sortie changée…).
                let moved = check && device(&en, s.mic).is_ok_and(|d| d.1 != st.id);
                let line = &mut s.line;
                let r = st.pump(|at, n, pcm| line.place(plausible(at, now()).map(|t| index(sh.t0, t)), n, pcm));
                if r.is_err() || moved {
                    s.stream = None;
                    s.retry_at = 1;
                }
            }
        }
        let n = (index(sh.t0, now()) - LATENESS - done).max(0) / FRAME * FRAME;
        if n > RATE * 5 {
            return Err("reprise du son après une mise en veille".into());
        }
        if n == 0 {
            continue;
        }
        let mut it = sources.iter_mut();
        for (i, group) in layout.iter().enumerate() {
            mix.clear();
            mix.resize(n as usize * 2, 0f32);
            for s in it.by_ref().take(group.len()) {
                s.line.silence_to(done + n);
                s.line.mix_into(&mut mix);
            }
            pcm.clear();
            pcm.extend(mix.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16));
            encoders[i].encode(&pcm, |time, d| sh.audio[i].lock().unwrap().push(time, true, &[d]))?;
        }
        done += n;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test micro -- --ignored --nocapture` : affiche le niveau reçu.
    #[test]
    #[ignore = "demande un vrai micro"]
    fn niveau_du_micro() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut m = MicMeter::open().unwrap();
        println!("{}", m.name);
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(500));
            println!("{:.5}", m.peak().unwrap());
        }
    }

    #[test]
    fn la_ligne_de_temps_reste_continue() {
        let mut l = Timeline { base: 1000, data: VecDeque::new() };
        l.place(Some(1000), 480, Some(&[0.5; 960]));
        // Léger écart d'horloge : on enchaîne sans trou.
        l.place(Some(1500), 480, Some(&[0.5; 960]));
        assert_eq!(l.end(), 1960);
        // Vrai trou : silence.
        l.place(Some(5000), 480, None);
        assert_eq!(l.end(), 5480);
        assert_eq!(l.data[960 * 2], 0.0);
        // Paquet en retard : seule la partie nouvelle est gardée.
        l.place(Some(4000), 480, Some(&[0.7; 960]));
        assert_eq!(l.end(), 5480);
        l.place(Some(3520), 2400, Some(&[0.7; 4800]));
        assert_eq!(l.end(), 5920);
    }

    #[test]
    fn heure_fausse_ignoree() {
        let t = 5_000_000_000;
        assert_eq!(plausible(Some(t - 5_000_000), t), Some(t - 5_000_000));
        for faux in [0, t * 1000, -t] {
            assert_eq!(plausible(Some(faux), t), None);
        }
    }

    #[test]
    fn le_melange_est_inchange() {
        let bruit = |i: usize| ((i * 7919 % 2001) as f32 / 1000.0 - 1.0) * 1.3;
        let mut l = Timeline { base: 7, data: VecDeque::new() };
        let (mut coupee, mut i) = (false, 0);
        for tour in 0..200 {
            let n = 2048 * (1 + tour % 3);
            while l.data.len() < n {
                let s: Vec<f32> = (i..i + 960).map(bruit).collect();
                l.place(None, 480, (i % 7 != 0).then_some(&s[..]));
                i += 960;
            }
            coupee |= l.data.as_slices().0.len() < n;
            let depart: Vec<f32> = (0..n).map(|k| bruit(k + tour)).collect();
            // Ancien calcul.
            let (mut attendu, mut file) = (depart.clone(), l.data.clone());
            attendu.iter_mut().zip(file.drain(..n)).for_each(|(m, v)| *m += v);
            let base = l.base;
            let mut mix = depart;
            l.mix_into(&mut mix);
            assert!(mix.iter().zip(&attendu).all(|(a, b)| a.to_bits() == b.to_bits()));
            assert_eq!((l.base, &l.data), (base + n as i64 / 2, &file));
        }
        assert!(coupee, "la file doit avoir été coupée en deux au moins une fois");
    }
}
