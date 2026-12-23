//! Agent d'arrière-plan : une fenêtre cachée, une icône et deux fils de travail.
mod audio;
mod clip;
mod game;
pub mod tray;
mod video;

use crate::config::{home, Config};
use crate::ipc::{self, Status};
use crate::mp4::VideoCodec;
use crate::ring::Ring;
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
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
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
}

impl Engine {
    fn start(cfg: &Config) -> Self {
        let audio_bytes = AUDIO_BITRATE as usize / 8 * (cfg.duration_s as usize + 6) * 5 / 4;
        let sh = Arc::new(Shared {
            t0: now(),
            fps: cfg.fps,
            duration_s: cfg.duration_s,
            stop: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            // Dix secondes de marge : le temps qu'une sauvegarde démarre.
            video: Mutex::new(Ring::with_span(cfg.video_ring_bytes(), (cfg.duration_s as i64 + 10) * cfg.fps as i64)),
            video_info: OnceLock::new(),
            audio: audio::track_layout(cfg).iter().map(|_| Mutex::new(Ring::new(audio_bytes))).collect(),
        });
        let spawn = |name: &str| std::thread::Builder::new().name(name.into());
        let (c, s) = (cfg.clone(), sh.clone());
        let video = spawn("video").spawn(move || video::run(&c, &s)).expect("fil vidéo");
        let (c, s) = (cfg.clone(), sh.clone());
        let audio = spawn("audio")
            .spawn(move || {
                // Une panne de son ne doit jamais arrêter l'image.
                while let Err(e) = audio::run(&c, &s) {
                    log(format!("son : {e}"));
                    for _ in 0..20 {
                        if s.stop.load(Relaxed) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            })
            .expect("fil audio");
        Self { sh, video, audio }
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

struct App {
    hwnd: HWND,
    cfg: Config,
    engine: Option<Engine>,
    paused: bool,
    hotkey_ok: bool,
    failures: u32,
    retry_at: i64,
    history: game::History,
    taskbar_created: u32,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

const TIMER: usize = 1;
const HOTKEY: i32 = 1;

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
    fn register_hotkey(&mut self) {
        let k = self.cfg.hotkey;
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY);
            let mods = HOT_KEY_MODIFIERS(k.mods) | MOD_NOREPEAT;
            self.hotkey_ok = RegisterHotKey(Some(self.hwnd), HOTKEY, mods, k.vk).is_ok();
        }
        if !self.hotkey_ok {
            log("raccourci déjà utilisé par un autre logiciel");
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
        if self.engine.is_none() && !self.paused {
            self.engine = Some(Engine::start(&self.cfg));
        }
    }

    fn stop(&mut self) -> Option<String> {
        self.engine.take().and_then(Engine::stop)
    }

    fn reload(&mut self) {
        let new = Config::load();
        let restart = !new.same_capture(&self.cfg);
        let key = new.hotkey != self.cfg.hotkey || !self.hotkey_ok;
        self.cfg = new;
        self.sync_autostart();
        if key {
            self.register_hotkey();
        }
        if restart {
            self.stop();
            (self.failures, self.retry_at) = (0, 0);
            self.start();
        }
    }

    /// Toutes les 2 s : jeu au premier plan et bonne santé de la capture.
    fn tick(&mut self) {
        if self.paused {
            return;
        }
        self.history.sample(self.cfg.duration_s);
        let dead = self.engine.as_ref().is_some_and(|e| e.video.is_finished());
        if dead {
            let e = self.stop().unwrap_or_else(|| "arrêt inattendu".into());
            self.failures += 1;
            // Espace les tentatives sans remplir le journal.
            if self.failures <= 3 || self.failures % 50 == 0 {
                log(format!("capture interrompue : {e}"));
            }
            if self.failures == 3 {
                tray::notify(self.hwnd, "Capture impossible", &e);
            }
            self.retry_at = now() + (self.failures.min(15) as i64 - 1) * 20_000_000;
        } else if self.engine.as_ref().is_some_and(|e| e.buffered_s() >= 10) {
            self.failures = 0;
        }
        if now() >= self.retry_at {
            self.start();
        }
    }

    fn save(&self) {
        let end = now();
        let Some(sh) = self.engine.as_ref().map(|e| e.sh.clone()) else {
            if self.cfg.sound {
                chime(false);
            }
            return;
        };
        let hold = clip::Hold::new(sh.clone());
        let game = self.history.dominant(self.cfg.duration_s);
        let path = clip::file_path(&self.cfg.clips_dir, &game, &win::local_time());
        let sound = self.cfg.sound;
        std::thread::spawn(move || {
            // Laisse au son le temps de rattraper l'instant de l'appui.
            std::thread::sleep(std::time::Duration::from_millis(250));
            let r = clip::save(&sh, end, &path);
            drop(hold);
            match &r {
                Ok(s) => log(format!("clip de {s:.1} s : {}", path.display())),
                Err(e) => log(format!("clip non sauvegardé : {e}")),
            }
            if sound {
                chime(r.is_ok());
            }
        });
    }

    fn status(&self) -> Status {
        Status {
            recording: self.engine.as_ref().is_some_and(|e| e.sh.recording.load(Relaxed) && !e.video.is_finished()),
            paused: self.paused,
            hotkey_ok: self.hotkey_ok,
            buffered_s: self.engine.as_ref().map_or(0, Engine::buffered_s),
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused {
            self.stop();
        } else {
            self.start();
        }
        tray::set(self.hwnd, self.paused, false);
    }
}

pub fn open_ui(args: &[&str]) {
    let exe = std::env::current_exe().unwrap_or_default().with_file_name("rec-ui.exe");
    if let Err(e) = std::process::Command::new(&exe).args(args).spawn() {
        log(format!("interface introuvable ({}) : {e}", exe.display()));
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
            with_app(|a| a.save());
        }
        ipc::WM_CMD => match wp.0 {
            ipc::STATUS => return LRESULT(with_app(|a| a.status().pack()).unwrap_or(0)),
            ipc::RELOAD => {
                with_app(App::reload);
            }
            ipc::SAVE => {
                with_app(|a| a.save());
            }
            ipc::TOGGLE_PAUSE => {
                with_app(App::toggle_pause);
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
                if let Some(paused) = with_app(|a| a.paused) {
                    tray::menu(h, paused);
                }
            }
            _ => {}
        },
        WM_DESTROY => {
            with_app(|a| a.stop());
            tray::remove(h);
            PostQuitMessage(0);
        }
        _ => {
            if with_app(|a| (a.taskbar_created == m && m != 0).then_some(a.paused)).flatten().map(|p| tray::set(h, p, true)).is_none() {
                return DefWindowProcW(h, m, wp, lp);
            }
        }
    }
    LRESULT(0)
}

/// Lance l'agent. Faux s'il tournait déjà.
pub fn run() -> windows::core::Result<bool> {
    unsafe {
        // Une instance de test (`REC_HOME`) reste soumise à la même règle.
        let _mutex = CreateMutexW(None, false, w!("Local\\rec_agent"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(false);
        }
        let hinst = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: ipc::CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            ipc::CLASS,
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
        let cfg = Config::load();
        if !Path::exists(&home().join("config.json")) {
            if let Err(e) = cfg.save() {
                log(format!("réglages non enregistrés : {e}"));
            }
        }
        let mut app = App {
            hwnd,
            cfg,
            engine: None,
            paused: false,
            hotkey_ok: false,
            failures: 0,
            retry_at: 0,
            history: Default::default(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        };
        tray::set(hwnd, false, true);
        app.register_hotkey();
        app.sync_autostart();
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
