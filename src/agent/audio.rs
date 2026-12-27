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
use windows::core::{Result as WResult, HSTRING};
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
/// Écart moyen, en échantillons, à partir duquel la file est retouchée : 2 ms.
const NUDGE: f32 = 96.0;
/// Trou le plus long comblé par du silence quand le son reprend après une panne.
const HOLE: i64 = RATE * 60;

fn index(t0: i64, t: i64) -> i64 {
    (t - t0) * RATE / 10_000_000
}

/// Heure de capture annoncée, si elle est crédible. Certains pilotes en donnent une fausse :
/// la suivre rendrait la piste muette, ou remplirait la mémoire de silence.
fn plausible(at: Option<i64>, t: i64) -> Option<i64> {
    at.filter(|at| (t - 30_000_000..=t + 10_000_000).contains(at))
}

/// File d'échantillons stéréo continue, repérée par l'indice de son premier élément.
#[derive(Default)]
struct Timeline {
    base: i64,
    data: VecDeque<f32>,
    /// Paquets de suite arrivés entièrement en retard, et correction qui en découle.
    late: u32,
    shift: i64,
    /// Avance moyenne de la source sur la file, en échantillons, et paquets à laisser
    /// passer avant la prochaine retouche.
    lag: f32,
    wait: u32,
}

impl Timeline {
    fn starting(base: i64) -> Self {
        Self { base, ..Default::default() }
    }

    fn end(&self) -> i64 {
        self.base + self.data.len() as i64 / 2
    }

    /// Nouveau périphérique : son horloge n'a rien à voir avec la précédente.
    fn reset(&mut self) {
        (self.late, self.shift, self.lag, self.wait) = (0, 0, 0.0, 0);
    }

    /// Place un paquet ; `None` pour du silence.
    fn place(&mut self, at: Option<i64>, frames: i64, samples: Option<&[f32]>) {
        let mut skip = 0;
        if let Some(at) = at {
            let mut delta = at + self.shift - self.end();
            // Certains pilotes datent tout trop tôt : sans cela, chaque paquet serait jeté.
            self.late = if delta + frames <= -DRIFT { self.late + 1 } else { 0 };
            if self.late >= 20 {
                self.shift -= delta;
                (self.late, delta) = (0, 0);
            }
            if delta > DRIFT {
                self.silence_to(at + self.shift);
                self.lag = 0.0;
            } else if delta < -DRIFT {
                skip = (-delta).min(frames);
                self.lag = 0.0;
            } else {
                self.lag += (delta as f32 - self.lag) / 64.0;
            }
        }
        self.wait = self.wait.saturating_sub(1);
        match samples {
            // L'horloge d'une carte son s'écarte peu à peu de celle du PC. Un échantillon
            // de plus ou de moins de temps en temps ne s'entend pas ; attendre que l'écart
            // demande un vrai saut, si.
            Some(s) if skip == 0 && frames > 2 && self.wait == 0 && self.lag.abs() > NUDGE => {
                let i = flattest(s);
                self.wait = 8;
                if self.lag > 0.0 {
                    self.data.extend(&s[..2 * i]);
                    self.data.extend([(s[2 * i - 2] + s[2 * i]) / 2.0, (s[2 * i - 1] + s[2 * i + 1]) / 2.0]);
                    self.data.extend(&s[2 * i..]);
                    self.lag -= 1.0;
                } else {
                    self.data.extend(&s[..2 * i]);
                    self.data.extend(&s[2 * i + 2..]);
                    self.lag += 1.0;
                }
            }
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

/// Échantillon stéréo le plus proche de ses deux voisins : le retoucher s'entend le moins.
fn flattest(s: &[f32]) -> usize {
    let step = |i: usize| (2 * i..2 * i + 2).map(|k| (s[k] - s[k - 2]).abs() + (s[k + 2] - s[k]).abs()).sum::<f32>();
    (1..s.len() / 2 - 1).min_by(|a, b| step(*a).total_cmp(&step(*b))).unwrap_or(1)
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

/// Ce qu'une source doit écouter.
#[derive(Clone, Copy)]
enum Want<'a> {
    /// Sortie par défaut de Windows.
    Pc,
    /// Micro de cet identifiant ; celui de Windows s'il est vide, débranché ou désactivé.
    Mic(&'a str),
}

fn id_of(d: &IMMDevice) -> WResult<String> {
    unsafe {
        let id = d.GetId()?;
        let s = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as _));
        Ok(s)
    }
}

fn name_of(d: &IMMDevice) -> WResult<String> {
    unsafe { Ok(d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string()) }
}

fn device(en: &IMMDeviceEnumerator, want: Want) -> WResult<(IMMDevice, String)> {
    unsafe {
        if let Want::Mic(id) = want {
            let chosen = (!id.is_empty()).then(|| en.GetDevice(&HSTRING::from(id)).ok()).flatten();
            if let Some(d) = chosen.filter(|d| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE)) {
                return Ok((d, id.into()));
            }
        }
        let d = en.GetDefaultAudioEndpoint(if matches!(want, Want::Mic(_)) { eCapture } else { eRender }, eConsole)?;
        let id = id_of(&d)?;
        Ok((d, id))
    }
}

impl Stream {
    fn open(en: &IMMDeviceEnumerator, want: Want) -> WResult<Self> {
        unsafe {
            let (d, id) = device(en, want)?;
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
            if matches!(want, Want::Pc) {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            // Tampon de 2 s : ouvrir l'autre source peut bloquer ce fil un long moment, un
            // casque sans fil par exemple. Rien ne doit déborder pendant ce temps.
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_000_000, 0, &fmt, None)?;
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

/// Périphérique d'entrée connu de Windows.
pub struct Input {
    pub id: String,
    pub name: String,
    /// Pourquoi il ne peut pas servir ; vide s'il est prêt.
    pub off: &'static str,
}

/// Les périphériques d'entrée, ceux qui sont prêts d'abord. Pas ceux que Windows a connus un jour.
fn inputs(en: &IMMDeviceEnumerator) -> WResult<Vec<Input>> {
    unsafe {
        let list = en.EnumAudioEndpoints(eCapture, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0))?;
        let one = |i| -> WResult<Input> {
            let d = list.Item(i)?;
            let off = match d.GetState()? {
                DEVICE_STATE_ACTIVE => "",
                DEVICE_STATE_DISABLED => "désactivé dans Windows",
                _ => "débranché",
            };
            Ok(Input { id: id_of(&d)?, name: name_of(&d)?, off })
        };
        let mut all: Vec<_> = (0..list.GetCount()?).filter_map(|i| one(i).ok()).collect();
        all.sort_by(|a, b| (!a.off.is_empty(), &a.name).cmp(&(!b.off.is_empty(), &b.name)));
        Ok(all)
    }
}

/// Écoute un micro pour l'interface : son nom et son niveau. Rien n'est gardé.
pub struct MicMeter {
    en: IMMDeviceEnumerator,
    check_at: i64,
    /// Rien si un autre programme garde ce micro pour lui, ou si Windows le refuse à rec.
    stream: Option<Stream>,
    want: String,
    /// Micro écouté : celui demandé, ou son remplaçant.
    id: String,
    /// Micro par défaut de Windows.
    pub usual: String,
    pub all: Vec<Input>,
    count: u32,
}

impl MicMeter {
    /// `want` : identifiant du micro, vide pour celui de Windows. COM doit déjà être initialisé sur ce fil.
    pub fn open(want: &str) -> WResult<Self> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let id = device(&en, Want::Mic(want))?.1;
            let stream = Stream::open(&en, Want::Mic(want)).ok();
            let usual = device(&en, Want::Mic("")).and_then(|d| name_of(&d.0)).unwrap_or_default();
            let count = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?.GetCount()?;
            let all = inputs(&en)?;
            Ok(Self { en, check_at: 0, stream, want: want.into(), id, usual, all, count })
        }
    }

    /// Écoute bien ce qui est demandé, et non un remplaçant ou un choix d'avant.
    pub fn hears(&self, want: &str) -> bool {
        self.want == want && (want.is_empty() || self.id == want)
    }

    /// Le micro est là, mais ne se laisse pas écouter.
    pub fn refused(&self) -> bool {
        self.stream.is_none()
    }

    pub fn wants(&self, want: &str) -> bool {
        self.want == want
    }

    /// Plus forte valeur reçue depuis le dernier appel, de 0 à 1. Une erreur
    /// signale un micro branché, débranché ou remplacé.
    pub fn peak(&mut self) -> WResult<f32> {
        // Quatre fois par seconde suffit : cette lecture bloque 2,4 ms, à chaque image sinon.
        let t = now();
        if t >= self.check_at {
            self.check_at = t + if self.stream.is_some() { 2_500_000 } else { 20_000_000 };
            let count = unsafe { self.en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?.GetCount()? };
            if count != self.count || device(&self.en, Want::Mic(&self.want))?.1 != self.id {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
            if self.stream.is_none() {
                self.stream = Stream::open(&self.en, Want::Mic(&self.want)).ok();
            }
        }
        let mut peak = 0f32;
        let Some(stream) = &self.stream else { return Ok(0.0) };
        stream.pump(|_, _, s| peak = s.unwrap_or_default().iter().fold(peak, |m, v| v.abs().max(m)))?;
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

/// Media Foundation et COM, rendus à la fin du fil ou après une erreur.
pub(super) struct Media;

impl Media {
    pub(super) fn new() -> WResult<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let me = Self;
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            Ok(me)
        }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// Attend que le son ait rejoint l'instant `end`, une seconde au plus.
pub fn wait_for(sh: &Shared, end: i64) {
    let want = index(sh.t0, end);
    let there = || sh.audio.iter().all(|r| r.lock().unwrap().metas().next_back().is_none_or(|m| m.time + FRAME >= want));
    for _ in 0..50 {
        if there() || sh.stop.load(Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn run(cfg: &Config, sh: &Shared) -> Result<(), super::video::Error> {
    let layout = track_layout(cfg);
    if layout.is_empty() {
        return Ok(());
    }
    let _media = Media::new()?;
    let en: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    // Reprend où la piste s'est arrêtée, au début ou après une panne : le trou devient du
    // silence. Sans cela, un clip qui commence dedans aurait tout son son en avance.
    let start = index(sh.t0, now());
    let last = sh.audio.iter().filter_map(|r| r.lock().unwrap().metas().next_back().map(|m| m.time + FRAME)).max();
    let mut done = last.unwrap_or(0).max(start - HOLE);
    let mut sources: Vec<Source> = layout
        .iter()
        .flatten()
        .map(|&mic| Source {
            mic,
            stream: None,
            retry_at: 0,
            line: Timeline::starting(done),
        })
        .collect();
    let mut encoders = layout.iter().map(|_| Aac::new(done)).collect::<WResult<Vec<_>>>()?;
    let (mut mix, mut pcm) = (Vec::new(), Vec::new());
    let mut check_at = now() + 20_000_000;
    let want = |mic| if mic { Want::Mic(&cfg.mic_id) } else { Want::Pc };
    while !sh.stop.load(Relaxed) {
        std::thread::sleep(POLL);
        let t = now();
        let check = t >= check_at;
        if check {
            check_at = t + 20_000_000;
        }
        for s in &mut sources {
            if s.stream.is_none() && t >= s.retry_at {
                match Stream::open(&en, want(s.mic)) {
                    Ok(st) => {
                        s.line.reset();
                        s.stream = Some(st);
                    }
                    Err(e) => {
                        if s.retry_at == 0 {
                            log(format!("{} indisponible : {e}", if s.mic { "micro" } else { "son du PC" }));
                        }
                        s.retry_at = t + 20_000_000;
                    }
                }
            }
            if let Some(st) = &s.stream {
                // Suit le périphérique par défaut (casque branché, sortie changée…) ou le micro choisi.
                let moved = check && device(&en, want(s.mic)).is_ok_and(|d| d.1 != st.id);
                let line = &mut s.line;
                let r = st.pump(|at, n, pcm| {
                    let t = now();
                    let here = index(sh.t0, t);
                    // Sans heure fiable, seule limite : un son ne finit pas dans le futur.
                    let at = plausible(at, t).map(|t| index(sh.t0, t)).or_else(|| (line.end() + n > here + DRIFT).then_some(here - n));
                    line.place(at, n, pcm)
                });
                if r.is_err() || moved {
                    s.stream = None;
                    s.retry_at = 1;
                }
            }
        }
        // Heure lue avant de vider les sources : ce qu'elles ont reçu depuis attend encore, et
        // serait remplacé par du silence.
        let n = (index(sh.t0, t) - LATENESS - done).max(0) / FRAME * FRAME;
        if n > RATE * 5 && done >= start {
            return Err("reprise du son après une mise en veille".into());
        }
        if n == 0 {
            continue;
        }
        // Un trou se comble par morceaux d'une seconde.
        let n = n.min(RATE / FRAME * FRAME);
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
        let mut m = MicMeter::open("").unwrap();
        println!("{} parmi {}", m.usual, m.all.len());
        for Input { id, name, off } in &m.all {
            if !off.is_empty() {
                println!("  {name}, {off}");
                assert!(!MicMeter::open(id).unwrap().hears(id));
                continue;
            }
            let t = std::time::Instant::now();
            let c = MicMeter::open(id).unwrap();
            assert!(c.hears(id), "{name}");
            println!("  {name} ({} ms)", t.elapsed().as_millis());
        }
        // Micro débranché : celui de Windows, sans se faire passer pour l'autre.
        let absent = "{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}";
        let c = MicMeter::open(absent).unwrap();
        assert!(c.id == m.id && !c.hears(absent) && c.wants(absent));
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(500));
            println!("{:.5}", m.peak().unwrap());
        }
    }

    #[test]
    fn la_ligne_de_temps_reste_continue() {
        let mut l = Timeline::starting(1000);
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

    /// Dix minutes de son pur, avec une carte son un peu rapide ou un peu lente.
    #[test]
    fn derive_d_horloge_sans_coupure() {
        const N: i64 = 480;
        for ppm in [-200.0f64, 0.0, 200.0] {
            let mut l = Timeline::starting(0);
            let w = 1000.0 * std::f64::consts::TAU / RATE as f64;
            let (mut last, mut worst, mut far) = ([0f32; 2], 0f32, 0i64);
            for p in 0..60_000i64 {
                // Heure réelle de ce paquet, avec une gigue de 3 ms.
                let true_at = (p * N) as f64 * (1.0 + ppm / 1e6);
                let at = true_at as i64 + (p * 7919 % 289) - 144;
                let s: Vec<f32> = (0..N).flat_map(|i| [((p * N + i) as f64 * w).sin() as f32 * 0.5; 2]).collect();
                l.place(Some(at), N, Some(&s));
                far = far.max((l.end() - N - true_at as i64).abs());
                // Une coupure casse la pente du son ; une retouche la suit.
                for v in l.data.iter().step_by(2) {
                    worst = worst.max((v - 2.0 * last[1] + last[0]).abs());
                    last = [last[1], *v];
                }
                l.base += l.data.len() as i64 / 2;
                l.data.clear();
            }
            assert!(far < DRIFT / 2, "{ppm} ppm : {far} échantillons d'écart");
            // Pente d'un son de 1 kHz à ce volume : 0,065 par échantillon.
            assert!(worst < 0.07, "{ppm} ppm : rupture de {worst}");
        }
    }

    #[test]
    fn pilote_toujours_en_retard() {
        let mut l = Timeline::starting(0);
        let mut kept = 0;
        for p in 0..1000i64 {
            // Ce que `run` a déjà rempli, puis un paquet daté 300 ms trop tôt.
            l.silence_to(p * 480 + 480 - LATENESS);
            let before = l.end();
            l.place(Some(p * 480 - RATE * 3 / 10), 480, Some(&[0.5; 960]));
            kept += (l.end() - before == 480) as u32;
        }
        assert!(kept > 970, "{kept}");
        assert!((l.end() - 1000 * 480).abs() < LATENESS + DRIFT);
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
        let mut l = Timeline::starting(7);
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
