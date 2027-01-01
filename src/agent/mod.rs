//! Agent d'arrière-plan : une fenêtre cachée, une icône et deux fils de travail.
mod audio;
mod clip;
mod film;
mod game;
pub mod keys;
mod mf;
pub mod tray;
mod video;

use crate::config::{home, Action, Buffer, Config};
use crate::ipc::{self, Status};
use crate::mp4::VideoCodec;
use crate::ring::Ring;
use crate::store::{self, Store};
use crate::win::{self, log, now};
use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

pub use audio::{MicMeter, BITRATE as AUDIO_BITRATE};
pub use video::output_size;

pub struct VideoInfo {
    width: u32,
    height: u32,
    codec: VideoCodec,
}

/// État partagé entre la capture, le son et la sauvegarde.
pub struct Shared {
    t0: i64,
    fps: u32,
    duration_s: u32,
    stop: AtomicBool,
    recording: AtomicBool,
    video: Mutex<Ring>,
    video_info: OnceLock<VideoInfo>,
    audio: Vec<Mutex<Ring>>,
}

struct Engine {
    sh: Arc<Shared>,
    video: JoinHandle<Result<(), video::Error>>,
    audio: JoinHandle<()>,
    /// Les minutes devraient être sur le disque, qui n'était pas prêt.
    fallback: bool,
}

impl Engine {
    fn start(cfg: &Config) -> Result<Self, String> {
        let store = shelf(cfg)?;
        let fallback = store.is_none() && cfg.buffer == Buffer::Disk;
        let audio_bytes = AUDIO_BITRATE as usize / 8 * (cfg.duration_s + 6 + SLOW_DISK) as usize * 5 / 4;
        let sh = Arc::new(Shared {
            t0: now(),
            fps: cfg.fps,
            duration_s: cfg.duration_s,
            stop: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            // Rien n'expire pendant une sauvegarde : au-delà de la durée, deux secondes suffisent.
            video: Mutex::new(
                Ring::with_span(cfg.video_ring_bytes(), (cfg.duration_s as i64 + 2) * cfg.fps as i64)
                    .slack(cfg.video_bytes(SLOW_DISK))
                    .on(store.clone()),
            ),
            video_info: OnceLock::new(),
            audio: audio::track_layout(cfg).iter().map(|_| Mutex::new(Ring::new(audio_bytes).on(store.clone()))).collect(),
        });
        let spawn = |name: &str| std::thread::Builder::new().name(name.into());
        let (c, s) = (cfg.clone(), sh.clone());
        let video = spawn("video").spawn(move || video::run(&c, &s)).expect("fil vidéo");
        let (c, s) = (cfg.clone(), sh.clone());
        let audio = spawn("audio")
            .spawn(move || {
                // Une panne de son ne doit jamais arrêter l'image.
                let mut failures = 0u32;
                while let Err(e) = audio::run(&c, &s) {
                    failures += 1;
                    if worth_logging(failures) {
                        log(format!("son : {e}"));
                    }
                    for _ in 0..20 {
                        if s.stop.load(Relaxed) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            })
            .expect("fil audio");
        Ok(Self { sh, video, audio, fallback })
    }

    /// Arrête la capture et rend l'erreur éventuelle.
    fn stop(self) -> Option<String> {
        self.sh.stop.store(true, Relaxed);
        let _ = self.audio.join();
        self.video.join().ok()?.err().map(|e| e.to_string())
    }

    fn buffered_s(&self) -> u32 {
        let r = self.sh.video.lock().unwrap();
        let mut m = r.metas();
        let span = m.next().map_or(0, |a| m.next_back().map_or(0, |b| b.time - a.time));
        ((span / self.sh.fps as i64) as u32).min(self.sh.duration_s)
    }
}

/// Tampon sur disque, si c'est le réglage. Un disque plein ou débranché n'empêche pas
/// d'enregistrer : les minutes restent en mémoire vive quand elles y tiennent à l'aise.
fn shelf(cfg: &Config) -> Result<Option<Store>, String> {
    if cfg.buffer == Buffer::Memory {
        return Ok(None);
    }
    let e = match disk(cfg) {
        Ok(s) => return Ok(Some(s)),
        Err(e) => e,
    };
    if cfg.duration_s > Buffer::Memory.longest() || cfg.video_ring_bytes() as u64 > win::total_memory() / 4 {
        return Err(e);
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        log(format!("minutes gardées en mémoire vive en attendant : {e}"));
    }
    Ok(None)
}

fn disk(cfg: &Config) -> Result<Store, String> {
    let short = || win::free_space(&cfg.clips_dir).is_some_and(|f| f < cfg.video_ring_bytes() as u64 + (2 << 30));
    if short() {
        // La place peut être prise par le tampon d'avant une coupure de courant.
        store::sweep(&cfg.clips_dir);
        if short() {
            return Err("pas assez de place sur le disque des clips. Réduis la durée ou garde-la en mémoire vive.".into());
        }
    }
    if cfg.video_ring_bytes() as u64 > 3_500_000_000 && win::small_files(&cfg.clips_dir) {
        return Err("le disque des clips refuse les fichiers de plus de 4 Go. Réduis la durée ou choisis un autre dossier.".into());
    }
    Store::open(&cfg.clips_dir).map_err(|e| format!("tampon sur disque impossible : {e}"))
}

/// Secondes de vidéo gardées en plus pendant une sauvegarde, le temps qu'un disque se réveille.
const SLOW_DISK: u32 = 20;

/// Une panne qui dure ne remplit pas le journal.
fn worth_logging(failures: u32) -> bool {
    failures <= 3 || failures % 50 == 0
}

/// « disque plein » devient « Disque plein. »
fn phrase(e: &str) -> String {
    let mut c = e.chars();
    let s = c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect());
    if s.ends_with('.') { s } else { s + "." }
}

struct App {
    hwnd: HWND,
    cfg: Config,
    /// Les réglages n'ont pas pu être lus : à refaire dès que le fichier est libre.
    stale: bool,
    /// Ce que montre l'icône ; rien si Windows ne l'a pas encore acceptée.
    shown: Option<tray::Look>,
    engine: Option<Engine>,
    paused: bool,
    film: Option<film::Film>,
    /// La capture s'est coupée pendant un film : en recommencer un dès qu'elle revient.
    film_again: bool,
    keys: keys::Keys,
    /// Clips en cours d'écriture.
    saves: Vec<JoinHandle<()>>,
    failures: u32,
    retry_at: i64,
    history: game::History,
    /// Essai du disque en cours, quand le tampon a dû rester en mémoire vive.
    probe: Option<JoinHandle<bool>>,
    probe_at: i64,
    taskbar_created: u32,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

const TIMER: usize = 1;

/// Deux notes courtes, plus graves en cas d'échec, synthétisées une seule fois.
fn chime(ok: bool) {
    static WAV: [OnceLock<Vec<u8>>; 2] = [OnceLock::new(), OnceLock::new()];
    let wav = WAV[ok as usize].get_or_init(|| {
        const R: u32 = 22_050;
        let notes = if ok { [880.0f32, 1318.5] } else { [330.0, 220.0] };
        let mut pcm = Vec::new();
        for f in notes {
            let n = R / 11;
            for i in 0..n {
                let t = i as f32 / R as f32;
                let env = (1.0 - i as f32 / n as f32).powi(2) * (i as f32 / 60.0).min(1.0);
                let v = (t * f * std::f32::consts::TAU).sin() * env * 6000.0;
                pcm.extend((v as i16).to_le_bytes());
            }
        }
        let mut o = b"RIFF".to_vec();
        o.extend((36 + pcm.len() as u32).to_le_bytes());
        o.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        o.extend(R.to_le_bytes());
        o.extend((R * 2).to_le_bytes());
        o.extend(b"\x02\0\x10\0data");
        o.extend((pcm.len() as u32).to_le_bytes());
        o.extend(pcm);
        o
    });
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

impl App {
    /// Met l'icône à jour, ou la pose si elle manque.
    fn draw(&mut self) {
        let look = self.look();
        self.shown = (tray::set(self.hwnd, look, false) || tray::set(self.hwnd, look, true)).then_some(look);
    }

    fn register_hotkeys(&mut self) {
        self.keys.set(self.hwnd, &self.cfg);
        if self.keys.refused != 0 {
            log("raccourci déjà utilisé par un autre logiciel");
        }
        if self.keys.refused & 1 != 0 {
            tray::notify(self.hwnd, "Raccourci indisponible", "Un autre logiciel l'utilise déjà. Choisis-en un autre dans les réglages.");
        }
    }

    fn sync_autostart(&self) {
        // Une instance de test ne touche pas au démarrage de Windows.
        if std::env::var_os("REC_HOME").is_none() {
            if let Err(e) = win::set_autostart(self.cfg.autostart) {
                log(format!("démarrage automatique : {e}"));
            }
        }
    }

    fn start(&mut self) {
        if self.engine.is_none() && (!self.paused || self.film_again) {
            match Engine::start(&self.cfg) {
                Ok(e) => self.engine = Some(e),
                Err(e) => self.failed(e),
            }
        }
    }

    fn failed(&mut self, e: String) {
        self.failures += 1;
        // Espace les tentatives sans remplir le journal.
        if worth_logging(self.failures) {
            log(format!("capture interrompue : {e}"));
        }
        if self.failures == 3 {
            tray::notify(self.hwnd, "Capture impossible", &phrase(&e));
        }
        self.retry_at = now() + (self.failures.min(15) as i64 - 1) * 20_000_000;
    }

    fn stop(&mut self) -> Option<String> {
        self.engine.take().and_then(Engine::stop)
    }

    fn reload(&mut self) {
        let read = Config::load();
        self.stale = read.is_none();
        let Some(new) = read else {
            log("réglages tenus par un autre programme : ils seront relus");
            return;
        };
        let restart = !new.same_capture(&self.cfg);
        let key = self.keys.refused != 0 || Action::ALL.iter().any(|a| new.key(*a) != self.cfg.key(*a));
        self.cfg = new;
        self.sync_autostart();
        if key {
            self.register_hotkeys();
        }
        if restart {
            // Un film en cours s'arrête là, et il est gardé.
            self.end_film();
            self.stop();
            (self.failures, self.retry_at) = (0, 0);
            self.start();
        }
    }

    /// Toutes les 2 s : jeu au premier plan et bonne santé de la capture.
    fn tick(&mut self) {
        self.collect_film();
        self.keys.tick(self.hwnd, &self.cfg);
        // L'explorateur peut avoir refusé l'icône à l'ouverture d'une session chargée.
        if self.shown != Some(self.look()) {
            self.draw();
        }
        if self.stale && Config::reachable() {
            self.reload();
        }
        if self.paused && self.film.is_none() && !self.film_again {
            return;
        }
        let film_s = self.film.as_ref().map_or(0, |f| f.seconds());
        self.history.sample(self.cfg.duration_s.max(film_s));
        if let Some(f) = &self.film {
            f.set_game(self.history.dominant(film_s));
        }
        let dead = self.engine.as_ref().is_some_and(|e| e.video.is_finished());
        if dead {
            let e = self.stop().unwrap_or_else(|| "arrêt inattendu".into());
            self.failed(e);
        } else if self.engine.as_ref().is_some_and(|e| e.buffered_s() >= 10) {
            self.failures = 0;
        }
        self.back_to_disk();
        if now() >= self.retry_at {
            self.start();
        }
        if self.film_again && self.film.is_none() && self.engine.as_ref().is_some_and(|e| e.sh.recording.load(Relaxed)) {
            self.begin_film();
        }
    }

    /// Tampon resté en mémoire vive faute de disque : il y retourne dès que le disque répond.
    /// Les minutes gardées sont perdues, donc jamais quand elles montrent un jeu.
    fn back_to_disk(&mut self) {
        if !self.engine.as_ref().is_some_and(|e| e.fallback) {
            return;
        }
        if let Some(p) = self.probe.take_if(|p| p.is_finished()) {
            let busy = self.film.is_some() || self.film_again || self.saves.iter().any(|s| !s.is_finished());
            if p.join().unwrap_or(false) && !busy && self.history.dominant(self.cfg.duration_s) == game::DESKTOP {
                log("le disque répond : minutes gardées sur le disque");
                self.stop();
                self.start();
            }
        } else if self.probe.is_none() && now() >= self.probe_at {
            self.probe_at = now() + 300_000_000;
            // À part : un disque réseau peut mettre longtemps à répondre.
            let cfg = self.cfg.clone();
            self.probe = Some(std::thread::spawn(move || disk(&cfg).is_ok()));
        }
    }

    fn begin_film(&mut self) {
        let Some(e) = &self.engine else { return };
        let game = self.history.dominant(10);
        self.film = Some(film::Film::start(e.sh.clone(), self.cfg.clips_dir.clone(), game));
        self.film_again = false;
        self.draw();
    }

    fn save(&mut self, seconds: u32) {
        let end = now();
        const FAILED: &str = "Clip non sauvegardé";
        let Some(sh) = self.engine.as_ref().map(|e| e.sh.clone()) else {
            let why = if self.paused { "Les clips sont en pause." } else { "La capture ne tourne pas en ce moment. rec réessaie." };
            tray::notify(self.hwnd, FAILED, why);
            if self.cfg.sound {
                chime(false);
            }
            return;
        };
        let hold = clip::Hold::new(sh.clone());
        // Répond à l'appui : recopier un gros clip prend plusieurs secondes sur un disque lent.
        // Ses minutes sont déjà retenues ; un échec se fait entendre ensuite.
        if self.cfg.sound && clip::ready(&sh) {
            chime(true);
        }
        let t = win::local_time();
        let place = clip::Place {
            root: self.cfg.clips_dir.clone(),
            game: self.history.dominant(seconds),
            date: t.date(),
            clock: t.clock("-"),
        };
        let (sound, h) = (self.cfg.sound, self.hwnd.0 as usize);
        self.saves.retain(|s| !s.is_finished());
        self.saves.push(std::thread::spawn(move || {
            // Laisse au son le temps de rattraper l'instant de l'appui.
            std::thread::sleep(std::time::Duration::from_millis(250));
            audio::wait_for(&sh, end);
            let r = clip::save(&sh, end, seconds, &place);
            drop(hold);
            match &r {
                Ok((p, s)) => log(format!("clip de {s:.1} s : {}", p.display())),
                Err(e) => {
                    log(format!("clip non sauvegardé : {e}"));
                    tray::notify(HWND(h as _), FAILED, &phrase(e));
                }
            }
            if sound && r.is_err() {
                chime(false);
            }
        }));
    }

    /// Avant de quitter : ce qui est en cours d'écriture est terminé.
    fn finish(&mut self) {
        self.end_film();
        for s in self.saves.drain(..) {
            let _ = s.join();
        }
    }

    fn act(&mut self, a: Action) {
        match a {
            Action::Save => self.save(self.cfg.duration_s),
            Action::Short => self.save(self.cfg.short_s),
            Action::Film => self.toggle_film(),
            Action::Pause => {
                self.toggle_pause();
                if self.cfg.sound {
                    chime(!self.paused);
                }
            }
            Action::Open => open_ui(&[]),
        }
    }

    /// Commence un film, ou demande l'arrêt de celui en cours.
    fn toggle_film(&mut self) {
        if let Some(f) = &self.film {
            // Un second appui pendant l'écriture de la fin ne relance rien.
            if !f.stopping() {
                f.ask_stop();
                if self.cfg.sound {
                    chime(true);
                }
                self.draw();
            }
            return;
        }
        if self.film_again {
            // Arrêt demandé pendant une coupure : rien ne reprendra.
            self.film_again = false;
            if self.paused {
                self.stop();
            }
            self.draw();
            return;
        }
        if self.engine.is_none() {
            // En pause, la capture ne tourne que le temps du film.
            match Engine::start(&self.cfg) {
                Ok(e) => self.engine = Some(e),
                Err(e) => {
                    log(format!("enregistrement impossible : {e}"));
                    tray::notify(self.hwnd, "Enregistrement impossible", &phrase(&e));
                }
            }
        }
        self.begin_film();
        if self.cfg.sound {
            chime(self.film.is_some());
        }
    }

    fn collect_film(&mut self) {
        if self.film.as_ref().is_some_and(|f| f.finished()) {
            self.film_done();
        }
    }

    /// Film en cours, sans celui dont l'arrêt est demandé.
    fn filming(&self) -> Option<&film::Film> {
        self.film.as_ref().filter(|f| !f.stopping())
    }

    /// Le film s'est terminé, de lui-même ou non. Attend au besoin la fin de son écriture.
    fn film_done(&mut self) {
        let Some(f) = self.film.take() else { return };
        // Un arrêt demandé pendant que la capture se coupait reste un arrêt.
        let asked = f.stopping();
        let (r, end) = f.join();
        match &r {
            Ok((p, s)) => log(format!("enregistrement de {s:.1} s : {}", p.display())),
            Err(e) => log(format!("enregistrement non gardé : {e}")),
        }
        match (&r, end) {
            (Ok(_), film::End::DiskFull) => tray::notify(self.hwnd, "Enregistrement arrêté", "Le disque des clips est presque plein. Ce qui a été enregistré est gardé."),
            (Ok(_), film::End::Broken) => tray::notify(self.hwnd, "Enregistrement arrêté", "Le disque des clips ne répond plus. Ce qui a été enregistré est gardé."),
            (Err(_), film::End::Broken) => tray::notify(self.hwnd, "Enregistrement interrompu", "Le disque des clips ne répond plus. Rebranche-le, puis quitte et relance rec : ce qui est déjà écrit sera récupéré."),
            (_, film::End::Capture) if !asked => log("capture coupée pendant un enregistrement : un autre suivra"),
            (Err(e), _) => tray::notify(self.hwnd, "Enregistrement non gardé", &phrase(e)),
            _ => {}
        }
        self.film_again = end == film::End::Capture && !asked;
        // Un arrêt demandé a déjà sonné, au moment de l'appui.
        if self.cfg.sound && !self.film_again && (r.is_err() || !asked) {
            chime(false);
        }
        if self.paused && !self.film_again {
            self.stop();
        }
        self.draw();
    }

    fn end_film(&mut self) {
        if let Some(f) = &self.film {
            f.ask_stop();
            self.film_done();
        }
    }

    fn look(&self) -> tray::Look {
        match (self.filming().is_some() || self.film_again, self.paused) {
            (true, _) => tray::Look::Film,
            (_, true) => tray::Look::Paused,
            _ if self.failures >= 3 => tray::Look::Broken,
            _ => tray::Look::Live,
        }
    }

    fn status(&self) -> Status {
        Status {
            recording: self.engine.as_ref().is_some_and(|e| e.sh.recording.load(Relaxed) && !e.video.is_finished()),
            paused: self.paused,
            refused: self.keys.refused,
            film_s: self.filming().map(|f| f.seconds()).or(self.film_again.then_some(0)),
            buffered_s: self.engine.as_ref().map_or(0, Engine::buffered_s),
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if !self.paused {
            self.start();
        } else if self.film.is_none() {
            self.stop();
        }
        self.draw();
    }
}

/// Option qui ouvre la fenêtre au lieu de l'agent.
pub const UI: &str = "--ui";

/// Programme qui enregistre en ce moment, s'il vient d'un autre dossier que celui-ci. Il a ses
/// propres réglages : les nôtres ne lui feraient rien.
fn other_copy() -> Option<std::path::PathBuf> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(ipc::agent()?, Some(&mut pid)) };
    let theirs = std::path::PathBuf::from(game::program(pid, &mut None)?.path.clone());
    let id = |p: &Path| p.parent().map(win::path_id);
    (id(&theirs) != id(&std::env::current_exe().ok()?)).then_some(theirs)
}

/// rec lancé à la main : ouvre la fenêtre de la copie qui enregistre, ou la nôtre. Faux si
/// l'agent d'une autre copie tourne déjà.
pub fn open() -> bool {
    if let Some(p) = other_copy() {
        if std::process::Command::new(&p).arg(UI).spawn().is_ok() {
            return false;
        }
    }
    open_ui(&[]);
    true
}

pub fn open_ui(args: &[&str]) {
    crate::update::repair();
    // Un raccourci appuyé en jeu nous donne le droit de passer devant : la fenêtre en hérite.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let exe = std::env::current_exe().unwrap_or_default();
    if let Err(e) = std::process::Command::new(&exe).arg(UI).args(args).spawn() {
        log(format!("fenêtre impossible ({}) : {e}", exe.display()));
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_TIMER => {
            with_app(App::tick);
        }
        WM_HOTKEY => {
            let i = wp.0.wrapping_sub(1);
            if let Some(a) = Action::ALL.get(i) {
                // Windows joint les touches à son annonce, rec non.
                let (read, t) = (lp.0 == 0, GetMessageTime());
                with_app(|app| {
                    if !app.keys.echo(i, read, t) {
                        app.act(*a);
                    }
                });
            }
        }
        // Fermeture de la session : un film ou un clip en cours est terminé proprement. Sans
        // raison affichée, Windows ne laisserait que quelques secondes.
        WM_QUERYENDSESSION => {
            if with_app(|a| a.film.is_some() || a.saves.iter().any(|s| !s.is_finished())).unwrap_or(false) {
                let _ = ShutdownBlockReasonCreate(h, w!("Vidéo en cours d'écriture"));
            }
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wp.0 != 0 {
                with_app(App::finish);
            }
            let _ = ShutdownBlockReasonDestroy(h);
        }
        ipc::WM_CMD => match wp.0 {
            ipc::STATUS => return LRESULT(with_app(|a| a.status().pack()).unwrap_or(0)),
            ipc::RELOAD => {
                with_app(App::reload);
            }
            ipc::SAVE => {
                with_app(|a| a.act(Action::Save));
            }
            ipc::SHORT => {
                with_app(|a| a.act(Action::Short));
            }
            ipc::TOGGLE_PAUSE => {
                with_app(App::toggle_pause);
            }
            ipc::FILM => {
                with_app(App::toggle_film);
            }
            ipc::FILM_DONE => {
                with_app(App::collect_film);
            }
            ipc::KEYS => {
                with_app(|a| match lp.0 {
                    0 => a.keys.set(a.hwnd, &a.cfg),
                    _ => a.keys.suspend(a.hwnd),
                });
            }
            ipc::QUIT => {
                let _ = DestroyWindow(h);
            }
            _ => {}
        },
        tray::WM_TRAY => match lp.0 as u32 & 0xFFFF {
            WM_LBUTTONUP => open_ui(&[]),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                // L'emprunt est rendu avant le menu, qui traite lui-même des messages.
                if let Some((look, paused)) = with_app(|a| (a.look(), a.paused)) {
                    tray::menu(h, look, paused);
                }
            }
            _ => {}
        },
        WM_DESTROY => {
            with_app(|a| {
                a.finish();
                a.stop()
            });
            tray::remove(h);
            PostQuitMessage(0);
        }
        _ => {
            // L'explorateur a redémarré : il a oublié l'icône.
            if with_app(|a| (a.taskbar_created == m && m != 0).then(|| a.draw())).flatten().is_none() {
                return DefWindowProcW(h, m, wp, lp);
            }
        }
    }
    LRESULT(0)
}

/// Lance l'agent. Faux s'il tournait déjà.
pub fn run() -> windows::core::Result<bool> {
    std::panic::set_hook(Box::new(|i| log(format!("plantage : {i}"))));
    unsafe {
        // Sans cela, un écran agrandi à 125 % ou 150 % serait vu, et enregistré, plus petit.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _mutex = CreateMutexW(None, false, ipc::lock())?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(false);
        }
        let hinst = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: ipc::class(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            ipc::class(),
            w!("rec"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )?;
        let read = Config::load();
        let stale = read.is_none();
        let cfg = read.unwrap_or_else(|| {
            log("réglages tenus par un autre programme : ceux d'origine servent en attendant");
            let mut c = Config::default();
            c.sanitize();
            c
        });
        if !Path::exists(&home().join("config.json")) {
            if let Err(e) = cfg.save() {
                log(format!("réglages non enregistrés : {e}"));
            }
        }
        let mut app = App {
            hwnd,
            cfg,
            stale,
            shown: None,
            engine: None,
            paused: false,
            film: None,
            film_again: false,
            keys: Default::default(),
            saves: Vec::new(),
            failures: 0,
            retry_at: 0,
            history: Default::default(),
            probe: None,
            probe_at: 0,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        };
        // Reçu même si rec tourne avec plus de droits que l'explorateur.
        let _ = ChangeWindowMessageFilterEx(hwnd, app.taskbar_created, MSGFLT_ALLOW, None);
        app.draw();
        // Restes d'une coupure : films à récupérer, clips inachevés à effacer. À part : un
        // dossier réseau peut mettre longtemps à répondre au démarrage de Windows.
        let (start, root) = (std::time::SystemTime::now(), app.cfg.clips_dir.clone());
        std::thread::spawn(move || {
            for p in film::leftovers(&root, start) {
                match film::repair(&root, &p) {
                    Ok((to, s)) => log(format!("enregistrement interrompu récupéré, {s:.1} s : {}", to.display())),
                    Err(e) => log(format!("enregistrement interrompu illisible, {} : {e}", p.display())),
                }
            }
            clip::sweep(&root, start);
            store::sweep(&root);
        });
        app.register_hotkeys();
        if !stale {
            app.sync_autostart();
        }
        app.start();
        APP.with(|a| *a.borrow_mut() = Some(app));
        SetTimer(Some(hwnd), TIMER, 2000, None);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
    }
    Ok(true)
}
