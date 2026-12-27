//! Interface : bibliothèque de clips et réglages. Rien ne reste en mémoire une fois fermée.
mod clips;
mod look;
mod settings;
mod share;
mod upgrade;

use eframe::egui::{self, *};
use look::*;
use rec::agent::{output_size, MicMeter, AUDIO_BITRATE};
use rec::config::{Action, Buffer, Codec, Config, Hotkey, Mic};
use rec::library::{self, Clip, Scanner};
use rec::{agent, ipc, win};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

enum Job {
    /// Dossier à lire, et la liste affichée si elle est déjà chargée.
    Scan(PathBuf, Option<Arc<Vec<Clip>>>),
    /// Grande image pour le clip mis en avant, petite pour les autres.
    Thumb(PathBuf, bool),
    /// Place sur le disque de ce dossier, et ce qui est affiché.
    Space(PathBuf, Option<Room>),
}
enum Done {
    /// Clips du dossier, ou rien si son disque ne répond pas ; puis le temps de lecture.
    Clips(PathBuf, Option<Arc<Vec<Clip>>>, Duration),
    Thumb(PathBuf, bool, Option<ColorImage>, Color32),
    Space(PathBuf, Room),
}

/// Place libre et taille d'un disque ; rien s'il est absent.
type Room = Option<(u64, u64)>;

#[derive(Default)]
struct Space {
    room: Option<Room>,
    at: Option<Instant>,
    asked: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Clips,
    Settings,
}

struct Screen {
    name: String,
    width: u32,
    height: u32,
    at: (i32, i32),
    primary: bool,
}

impl Screen {
    fn area(&self) -> Rect {
        Rect::from_min_size(pos2(self.at.0 as f32, self.at.1 as f32), vec2(self.width as f32, self.height as f32))
    }
}

/// Micro écouté pendant que la page Son est ouverte, et seulement là.
#[derive(Default)]
struct Ear {
    mic: Option<MicMeter>,
    retry: Option<Instant>,
    level: f32,
    heard: Option<Instant>,
}

/// Image d'un clip, vide tant qu'elle n'est pas arrivée ou si Windows n'en a pas.
struct Picture {
    image: Option<(TextureHandle, Color32)>,
    seen: Instant,
}

type Images = HashMap<PathBuf, Picture>;

struct Ui {
    tab: Tab,
    page: usize,
    saved: Config,
    draft: Config,
    /// Les réglages n'ont pas pu être lus : ceux affichés ne doivent pas remplacer les vrais.
    blind: bool,
    monitors: Vec<Screen>,
    screens_at: Instant,
    clips: Arc<Vec<Clip>>,
    loaded: bool,
    /// Le disque des clips ne répond pas.
    away: bool,
    /// Lecture du dossier en cours, et si une suppression l'a rendue fausse.
    scanning: bool,
    outdated: bool,
    spaces: HashMap<PathBuf, Space>,
    game: Option<String>,
    to_top: bool,
    /// Un menu était ouvert au début de l'image : un clic à côté ne fait que le fermer.
    menu_open: bool,
    /// Dernier clip ouvert, pour qu'un double-clic ne l'ouvre pas deux fois.
    played: Option<(PathBuf, Instant)>,
    thumbs: Images,
    posters: Images,
    grain: TextureHandle,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    status: Option<ipc::Status>,
    /// Dernière réponse de l'agent, et depuis quand il n'arrive pas à capturer.
    answered: Instant,
    stuck: Option<Instant>,
    /// La nouvelle version prend la suite ; cette fenêtre se ferme.
    leaving: bool,
    /// Images dessinées depuis l'ouverture, jusqu'à deux.
    frames: u8,
    next_poll: Instant,
    next_scan: Instant,
    /// Raccourci attendu : son action, puis si l'attente a commencé.
    capture_key: Option<(Action, bool)>,
    /// Dernière demande de suspendre les raccourcis, le temps d'en choisir un.
    keys_off: Option<Instant>,
    /// Demandes d'affichage venues d'un second lancement.
    calls: Receiver<bool>,
    news: upgrade::News,
    shares: share::Shares,
    ear: Ear,
    /// Choix de dossier en cours.
    picking: Option<Receiver<Option<PathBuf>>>,
    message: Option<(String, Instant)>,
    /// Ce message attend que la fenêtre soit regardée pour commencer à s'effacer.
    waits: bool,
}

fn worker(ctx: Context, jobs: Receiver<Job>, out: Sender<Done>) {
    library::com_init();
    let mut scanner = Scanner::default();
    let mut todo = Vec::new();
    loop {
        if todo.is_empty() {
            let Ok(j) = jobs.recv() else { return };
            todo.push(j);
        }
        todo.extend(jobs.try_iter());
        // Le dossier d'abord, puis l'image demandée en dernier : celle qu'on regarde.
        let next = todo.iter().position(|j| !matches!(j, Job::Thumb(..))).unwrap_or(todo.len() - 1);
        // Liste inchangée : la prochaine image la lira, inutile d'en dessiner une exprès.
        let mut quiet = false;
        let r = match todo.remove(next) {
            Job::Scan(p, shown) => {
                let t = Instant::now();
                // Dossier vide et disque absent se ressemblent : la liste affichée ne part pas
                // pour un câble débranché.
                let away = !p.is_dir() && !p.ancestors().last().is_some_and(Path::is_dir);
                let clips = (!away).then(|| Arc::new(scanner.scan(&p)));
                quiet = clips.is_some() && shown == clips;
                Done::Clips(p, clips, t.elapsed())
            }
            Job::Space(p, shown) => {
                let room = win::disk_space(&p);
                quiet = shown == Some(room);
                Done::Space(p, room)
            }
            Job::Thumb(p, big) => {
                // Opaque : la conversion sans calcul d'alpha donne les mêmes octets.
                let t = library::thumbnail(&p, if big { 1280 } else { 480 });
                let tint = t.as_ref().map_or(SOFT, |t| dominant(&t.1));
                Done::Thumb(p, big, t.map(|(s, px)| ColorImage::from_rgba_premultiplied(s, &px)), tint)
            }
        };
        if out.send(r).is_err() {
            return;
        }
        if !quiet {
            ctx.request_repaint();
        }
    }
}

/// Couleur qui ressort d'une image, ramenée à celle d'une étoile bien visible.
fn dominant(px: &[u8]) -> Color32 {
    let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
    for p in px.chunks_exact(4).step_by(23) {
        let c = [p[0] as f32, p[1] as f32, p[2] as f32];
        let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        let w = (hi - lo) * (hi - lo) + 0.01;
        (0..3).for_each(|i| sum[i] += c[i] * w);
        n += w;
    }
    let c = sum.map(|v| v / n.max(0.01));
    let hi = c[0].max(c[1]).max(c[2]).max(1.0);
    let c = c.map(|v| (v / hi * 215.0 + 32.0) as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

fn size_text(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} Go", b as f64 / (1u64 << 30) as f64).replace('.', ",")
    } else {
        format!("{} Mo", b.div_ceil(1 << 20))
    }
}

/// Part d'un tout, en pour cent.
fn percent(part: u64, all: u64) -> String {
    match part as f64 * 100.0 / all.max(1) as f64 {
        _ if part == 0 => "0 %".into(),
        p if p < 1.0 => "moins de 1 %".into(),
        p if p < 9.95 => format!("{p:.1} %").replace('.', ",").replace(",0 ", " "),
        p => format!("{p:.0} %"),
    }
}

fn duration_text(s: f64) -> String {
    let s = s.round() as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn duration_long(s: u32) -> String {
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, _) if m >= 60 && m % 60 == 0 => format!("{} h", m / 60),
        (m, _) if m >= 60 => format!("{} h {:02} min", m / 60, m % 60),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s:02} s"),
    }
}

/// « 2 dernières minutes », « 45 dernières secondes ».
fn last_words(s: u32) -> String {
    match (s / 60, s % 60) {
        (1, 0) => "60 dernières secondes".into(),
        (m, 0) => format!("{m} dernières minutes"),
        (0, s) => format!("{s} dernières secondes"),
        _ => format!("{} dernières", duration_long(s)),
    }
}

/// Numéro de jour, pour reconnaître « hier » sans bibliothèque de dates.
fn day_number(d: &str) -> Option<i64> {
    let mut p = d.split('-').map(|x| x.parse::<i64>());
    let (y, m, d) = (p.next()?.ok()?, p.next()?.ok()?, p.next()?.ok()?);
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    Some(365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d)
}

fn date_label(d: &str, today: &str) -> String {
    match day_number(today).zip(day_number(d)).map(|(a, b)| a - b) {
        Some(0) => return "Aujourd'hui".into(),
        Some(1) => return "Hier".into(),
        _ => {}
    }
    win::date_in_words(d)
}

fn key_name(vk: u32) -> String {
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    let special = match vk {
        0x04 => "Clic molette",
        0x05 => "Souris 4",
        0x06 => "Souris 5",
        0x13 => "Pause",
        0x2C => "Impr. écran",
        0x90 => "Verr. num",
        _ => "",
    };
    if !special.is_empty() {
        return special.into();
    }
    unsafe {
        let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
        let extended = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x6F) as u32;
        let mut b = [0u16; 64];
        let n = GetKeyNameTextW((sc << 16 | extended << 24) as i32, &mut b);
        if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { format!("Touche {vk}") }
    }
}

/// Vide s'il n'y a pas de raccourci.
fn hotkey_text(h: Hotkey) -> String {
    if !h.is_set() {
        return String::new();
    }
    let mut s = String::new();
    for (m, n) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Maj"), (MOD_WIN, "Win")] {
        if h.mods & m.0 != 0 {
            s += n;
            s += " + ";
        }
    }
    s + &key_name(h.vk)
}

fn screens() -> Vec<Screen> {
    let all = win::monitors().unwrap_or_default().into_iter();
    all.map(|m| Screen { name: m.name, width: m.width, height: m.height, at: m.at, primary: m.primary }).collect()
}

/// Refuse les raccourcis qui empêcheraient d'écrire normalement.
fn acceptable(h: Hotkey) -> bool {
    let standalone = matches!(h.vk, 5 | 6 | 0x13 | 0x21..=0x24 | 0x2C | 0x2D | 0x60..=0x6F | 0x70..=0x87 | 0x91);
    standalone || h.mods & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) != 0
}

fn pressed_key() -> (u32, Option<u32>) {
    let down = |vk: u32| unsafe { GetAsyncKeyState(vk as i32) } < 0;
    let key = (0x04..0xFF)
        .filter(|vk| !matches!(vk, 0x07 | 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5))
        .find(|vk| down(*vk));
    (agent::keys::held(), key)
}

impl Ui {
    fn new(cc: &eframe::CreationContext, only: win::Only, updated: bool) -> Self {
        install(&cc.egui_ctx);
        let (jobs, jr) = channel();
        let (dt, done) = channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || worker(ctx, jr, dt));
        let (tx, calls) = channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            while let Some(settings) = only.wait() {
                if tx.send(settings).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        let read = Config::load();
        let blind = read.is_none();
        let hello = if blind {
            Some(BLIND.into())
        } else {
            updated.then(|| format!("rec est à jour : version {}. Nouveautés dans Réglages, Application", rec::update::VERSION))
        };
        let cfg = read.unwrap_or_else(|| {
            let mut c = Config::default();
            c.sanitize();
            c
        });
        let news = upgrade::News::new(&cc.egui_ctx, cfg.updates && !blind);
        Self {
            tab: if std::env::args().any(|a| a == "--settings") { Tab::Settings } else { Tab::Clips },
            page: 0,
            draft: cfg.clone(),
            saved: cfg,
            blind,
            monitors: screens(),
            screens_at: Instant::now(),
            clips: Arc::default(),
            loaded: false,
            away: false,
            scanning: false,
            outdated: false,
            spaces: HashMap::new(),
            game: None,
            to_top: false,
            menu_open: false,
            played: None,
            thumbs: HashMap::new(),
            posters: HashMap::new(),
            grain: grain(&cc.egui_ctx),
            jobs,
            done,
            status: None,
            answered: Instant::now(),
            stuck: None,
            leaving: false,
            frames: 0,
            next_poll: Instant::now(),
            next_scan: Instant::now(),
            capture_key: None,
            keys_off: None,
            calls,
            news,
            shares: share::Shares::new(),
            ear: Ear::default(),
            picking: None,
            message: hello.map(|m| (m, Instant::now())),
            waits: false,
        }
    }

    fn say(&mut self, m: impl Into<String>) {
        self.message = Some((m.into(), Instant::now()));
        self.waits = false;
    }

    fn poll(&mut self, ctx: &Context) {
        let t = Instant::now();
        if t >= self.next_poll {
            let film = |s: Option<ipc::Status>| s.is_some_and(|s| s.film_s.is_some());
            let was = film(self.status);
            let answer = ipc::status();
            if answer.is_some() {
                self.answered = t;
            }
            // Occupé à finir un enregistrement ou à appliquer un réglage, l'agent tarde à
            // répondre : il n'est pas arrêté pour autant.
            if answer.is_some() || ipc::agent().is_none() || t - self.answered > Duration::from_secs(10) {
                self.status = answer;
            }
            let failing = self.status.is_some_and(|s| !s.recording && !s.paused);
            self.stuck = if failing { self.stuck.or(Some(t)) } else { None };
            if was && !film(self.status) {
                self.next_scan = t + Duration::from_millis(600);
            }
            self.next_poll = t + Duration::from_secs(1);
            if let Some(c) = (self.blind && Config::reachable()).then(Config::load).flatten() {
                (self.saved, self.draft, self.blind) = (c.clone(), c, false);
                (self.loaded, self.away, self.outdated, self.next_scan) = (false, false, self.scanning, t);
            }
        }
        if t >= self.next_scan && !self.scanning {
            self.scanning = true;
            let _ = self.jobs.send(Job::Scan(self.saved.clips_dir.clone(), self.loaded.then(|| self.clips.clone())));
            self.next_scan = t + Duration::from_secs(3);
        }
        while let Ok(d) = self.done.try_recv() {
            match d {
                Done::Clips(dir, clips, took) => {
                    self.scanning = false;
                    // Dossier changé ou clip supprimé entre-temps : cette liste ne vaut plus rien.
                    if std::mem::take(&mut self.outdated) || dir != self.saved.clips_dir {
                        self.next_scan = t;
                        ctx.request_repaint();
                        continue;
                    }
                    if took > Duration::from_millis(300) {
                        // Disque ou réseau lent : inutile de le relire sans arrêt.
                        self.next_scan = t + (took * 10).min(Duration::from_secs(30));
                    }
                    self.away = clips.is_none();
                    if let Some(c) = clips {
                        if std::mem::replace(&mut self.loaded, true) {
                            self.announce(&c);
                        }
                        self.receive(c);
                    }
                }
                Done::Thumb(p, big, img, tint) => {
                    // Oubliée si son clip n'est plus à l'écran depuis longtemps.
                    if let Some(t) = if big { &mut self.posters } else { &mut self.thumbs }.get_mut(&p) {
                        t.image = img.map(|i| (ctx.load_texture(p.to_string_lossy(), i, TextureOptions::LINEAR), tint));
                    }
                }
                Done::Space(p, room) => {
                    self.spaces.insert(p, Space { room: Some(room), at: Some(t), asked: false });
                }
            }
        }
        if let Some(r) = self.picking.as_ref().map(|p| p.try_recv()) {
            if let Ok(Some(dir)) = &r {
                self.draft.clips_dir = dir.clone();
            }
            if r != Err(TryRecvError::Empty) {
                self.picking = None;
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// Un clip vient d'arriver : le dire, même depuis les réglages ou la vue d'un autre jeu.
    fn announce(&mut self, new: &[Clip]) {
        let fresh = |c: &&Clip| c.modified.elapsed().is_ok_and(|t| t < Duration::from_secs(10));
        let Some(c) = new.iter().filter(fresh).find(|c| self.clips.iter().all(|o| o.path != c.path)) else { return };
        let long = c.duration.map_or(String::new(), |d| format!(" : {}", duration_long(d.round() as u32)));
        self.say(format!("Clip sauvegardé dans {}{long}", c.game));
    }

    /// Nouvelle liste de clips.
    fn receive(&mut self, c: Arc<Vec<Clip>>) {
        if *c != *self.clips {
            // Un fichier modifié depuis redonne son image : il était peut-être encore en copie.
            let dates = |v: &[Clip]| v.iter().map(|c| (c.path.clone(), c.modified)).collect::<HashMap<_, _>>();
            let (old, new) = (dates(&self.clips), dates(&c));
            let same = |p: &PathBuf| new.get(p).is_some_and(|m| old.get(p).is_none_or(|o| o == m));
            self.thumbs.retain(|p, _| same(p));
            self.posters.retain(|p, _| same(p));
            self.clips = c;
        }
        // Une seule grande image suffit : celle qu'on regarde.
        let top = self.shown().next().map(|c| c.path.clone());
        self.posters.retain(|p, _| Some(p) == top.as_ref());
    }

    /// Barre du haut : elle remplace aussi le cadre de Windows.
    fn header(&mut self, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        let ctx = ui.ctx().clone();
        let full = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let grab = ui.interact(r, Id::unique("titre"), Sense::CLICK | Sense::DRAG);
        if grab.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!full));
        } else if grab.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let p = ui.painter();
        let on = self.status.is_some_and(|s| s.recording);
        let w = p.text(r.left_center() + vec2(26.0, -1.0), Align2::LEFT_CENTER, "rec", title(27.0), BONE);
        let dot = pos2(w.right() + 8.0, r.center().y + 6.0);
        if on {
            glow(p, dot, 16.0, EMBER, 0.5);
            p.circle_filled(dot, 4.0, EMBER);
        } else {
            p.circle_stroke(dot, 3.5, Stroke::new(1.2, SOFT));
        }

        let tabs = Rect::from_min_max(pos2(r.left() + SIDE + 26.0, r.top()), r.max);
        ui.scope_builder(UiBuilder::new().max_rect(tabs).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 26.0;
            for (t, n) in [(Tab::Clips, "Clips"), (Tab::Settings, "Réglages")] {
                if tab(ui, n, self.tab == t) {
                    self.tab = t;
                    self.capture_key = None;
                }
            }
            if self.news.waiting() && notice(ui, "Mise à jour disponible") {
                self.tab = Tab::Settings;
                self.page = settings::APP;
                self.capture_key = None;
            }
        });

        // Fond discret : les boutons restent visibles sur une image claire.
        let back = Rect::from_min_max(pos2(r.right() - 138.0, r.top()), pos2(r.right(), r.top() + 34.0));
        ui.painter().rect_filled(back, CornerRadius { sw: 8, ..Default::default() }, Color32::from_black_alpha(120));
        let mut x = r.right();
        for (i, tip) in ["Fermer", "Agrandir", "Réduire"].into_iter().enumerate() {
            let b = Rect::from_min_size(pos2(x - 46.0, r.top()), vec2(46.0, 34.0));
            x -= 46.0;
            let resp = ui.interact(b, Id::unique(tip), Sense::click());
            let p = ui.painter();
            focus(p, &resp, b.shrink(6.0), 2.0);
            if resp.hovered() {
                p.rect_filled(b, 0.0, if i == 0 { Color32::from_rgb(196, 52, 40) } else { veil(26) });
            }
            let (c, s) = (b.center().round() + vec2(0.5, 0.5), Stroke::new(1.0, BONE));
            match i {
                0 => {
                    p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
                    p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
                }
                1 if full => {
                    p.rect_stroke(Rect::from_center_size(c + vec2(-1.0, 1.0), Vec2::splat(8.0)), 0.0, s, StrokeKind::Middle);
                    p.line(vec![c + vec2(-3.0, -5.0), c + vec2(5.0, -5.0), c + vec2(5.0, 3.0)], s);
                }
                1 => {
                    p.rect_stroke(Rect::from_center_size(c, Vec2::splat(10.0)), 0.0, s, StrokeKind::Middle);
                }
                _ => {
                    p.hline(c.x - 5.0..=c.x + 5.0, c.y, s);
                }
            }
            if resp.clicked() {
                ctx.send_viewport_cmd(match i {
                    0 => ViewportCommand::Close,
                    1 => ViewportCommand::Maximized(!full),
                    _ => ViewportCommand::Minimized(true),
                });
            }
        }
    }

    /// Barre du bas : ce que rec a en mémoire, et le bouton pour le garder.
    fn footer(&mut self, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(r, 0.0, Color32::from_rgb(12, 10, 17));
        p.hline(r.x_range(), r.top(), Stroke::new(1.0, veil(24)));
        let inner = Rect::from_min_max(r.min + vec2(26.0, 0.0), r.max - vec2(30.0, 0.0));
        let layout = |l| UiBuilder::new().max_rect(inner).layout(l);

        if self.draft != self.saved {
            let restart = !self.draft.same_capture(&self.saved);
            let t = match (restart, self.status.is_some_and(|s| s.film_s.is_some())) {
                (true, true) => "En appliquant, l'enregistrement s'arrête et les minutes déjà gardées sont perdues.",
                (true, false) => "En appliquant, les minutes déjà gardées sont perdues.",
                _ => "Tes nouveaux réglages ne sont pas encore appliqués.",
            };
            // Un refus se lit ici aussi, avant le rappel.
            let (t, col) = match &self.message {
                Some((m, _)) => (m.as_str(), GOLD),
                None => (t, if restart { GOLD } else { SOFT }),
            };
            let g = p.layout(t.into(), text(16.0), col, inner.width() - 260.0);
            p.galley(Align2::LEFT_CENTER.anchor_size(inner.left_center(), g.size()).min, g, col);
            ui.scope_builder(layout(Layout::right_to_left(Align::Center)), |ui| {
                if button(ui, "Appliquer", Kind::Gold, true).clicked() {
                    self.capture_key = None;
                    self.apply();
                }
                if button(ui, "Annuler", Kind::Quiet, true).clicked() {
                    self.capture_key = None;
                    self.draft = self.saved.clone();
                }
            });
            return;
        }

        let (live, paused) = self.status.map_or((false, false), |s| (s.recording, s.paused));
        let film = self.status.and_then(|s| s.film_s);
        let stuck = self.stuck.is_some_and(|t| t.elapsed() > Duration::from_secs(10));
        let head = match self.status {
            None if self.stopped() => "Clips désactivés".into(),
            None => "Démarre…".into(),
            _ if film.is_some() => format!("Enregistre  {}", duration_text(film.unwrap_or(0) as f64)),
            Some(_) if paused => "Clips en pause".into(),
            Some(_) if live => "Clips activés".into(),
            Some(_) if stuck => "En panne".into(),
            Some(_) => "Démarre…".into(),
        };
        ui.scope_builder(layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let stopped = self.status.is_none();
            if film.is_some() {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                glow(ui.painter(), r.center(), 24.0, EMBER, 0.6);
                ui.painter().circle_filled(r.center(), 7.0, EMBER);
            } else if round(ui, 40.0, |p, c, col| {
                if stopped || paused {
                    play(p, c + vec2(1.0, 0.0), 11.0, col);
                } else {
                    for dx in [-3.5, 3.5] {
                        p.rect_filled(Rect::from_center_size(c + vec2(dx, 0.0), vec2(3.0, 12.0)), 0.5, col);
                    }
                }
            })
            .on_hover_text(if stopped { "Activer les clips" } else if paused { "Reprendre les clips" } else { "Mettre les clips en pause" })
            .clicked()
            {
                self.wake();
            }
            // Sous l'état, ce que devient la voix ; un clic mène au réglage.
            let (r, resp) = ui.allocate_exact_size(vec2(140.0, 44.0), if live { Sense::click() } else { Sense::hover() });
            let p = ui.painter();
            if live {
                let voice = if self.saved.mic == Mic::Off { "Sans ton micro" } else { "Avec ton micro" };
                p.text(r.left_center() - vec2(0.0, 10.0), Align2::LEFT_CENTER, head, medium(16.0), if film.is_some() { EMBER } else { BONE });
                let col = if resp.hovered() { BONE } else { SOFT };
                p.text(r.left_center() + vec2(0.0, 11.0), Align2::LEFT_CENTER, voice, text(14.0), col);
                if resp.has_focus() {
                    p.rect_stroke(r, 4.0, Stroke::new(1.5, BONE), StrokeKind::Outside);
                }
                if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Régler le micro").clicked() {
                    self.tab = Tab::Settings;
                    self.page = settings::SOUND;
                    self.capture_key = None;
                }
            } else {
                p.text(r.left_center(), Align2::LEFT_CENTER, head, medium(16.0), BONE);
            }
        });

        let mut right = inner.right();
        ui.scope_builder(layout(Layout::right_to_left(Align::Center)), |ui| {
            // rec à l'arrêt ou en pause : le bouton doré le remet en marche.
            let asleep = if self.stopped() { "Activer les clips" } else if paused && film.is_none() { "Reprendre les clips" } else { "" };
            if !asleep.is_empty() {
                let b = button(ui, asleep, Kind::Gold, true);
                right = b.rect.left();
                if b.clicked() {
                    self.wake();
                }
                return;
            }
            let keys = self.active_keys(Action::Save);
            let b = action(ui, "Sauvegarder un clip", &keys, Kind::Gold, live);
            right = b.rect.left();
            if b.on_hover_text(format!("Fait un clip des {}.", last_words(self.saved.duration_s))).clicked() {
                ipc::send(ipc::SAVE);
                self.say("Sauvegarde du clip…");
                self.next_scan = Instant::now() + Duration::from_millis(900);
            }
        });
        let left_of = Rect::from_min_max(inner.min, pos2(right - 12.0, inner.max.y));
        ui.scope_builder(UiBuilder::new().max_rect(left_of).layout(Layout::right_to_left(Align::Center)), |ui| {
            let (t, kind) = if film.is_some() { ("Arrêter l'enregistrement", Kind::Ember) } else { ("Démarrer un enregistrement", Kind::Quiet) };
            let keys = self.active_keys(Action::Film);
            let b = action(ui, t, &keys, kind, self.status.is_some());
            right = b.rect.left();
            let tip = "Garde tout, du début à la fin : une partie entière, un tuto…\nUn premier appui commence, un second arrête.";
            if b.on_hover_text(tip).clicked() {
                ipc::send(ipc::FILM);
                // Répond dès le clic ; l'agent confirme juste après.
                if let Some(s) = &mut self.status {
                    s.film_s = if film.is_some() { None } else { Some(0) };
                }
                self.next_poll = Instant::now() + Duration::from_millis(300);
                self.next_scan = Instant::now() + Duration::from_millis(900);
            }
        });

        let (a, b) = (r.left() + SIDE + 26.0, right - 34.0);
        if b - a < 90.0 {
            return;
        }
        let track = Rect::from_min_max(pos2(a, r.top() + 14.0), pos2(b, r.top() + 44.0));
        let held = self.status.map_or(0, |s| s.buffered_s).min(self.saved.duration_s);
        // Le raccourci principal ne marche pas : un clic mène où le changer.
        let taken = live && self.message.is_none() && self.shares.progress().is_none() && self.refused(Action::Save);
        if taken && ui.interact(track.with_max_y(r.bottom()), Id::unique("raccourci pris"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.tab = Tab::Settings;
            self.page = settings::KEYS;
        }
        let p = ui.painter();
        if let Some((m, _)) = &self.message {
            // Trop long pour une ligne : il prend la place du fil plutôt que d'être coupé.
            let g = p.layout_job({
                let mut j = text::LayoutJob::simple(m.clone(), text(14.5), GOLD, track.width());
                j.halign = Align::Center;
                j
            });
            if g.rows.len() > 1 {
                p.galley(pos2(track.center().x, r.center().y - g.size().y / 2.0), g, GOLD);
                return;
            }
        }
        memory_thread(p, track, held as f32 / self.saved.duration_s as f32, paused, live);
        let place = if self.saved.buffer == Buffer::Disk { "gardées" } else { "en mémoire" };
        let sending = self.shares.progress();
        let (t, col) = match &self.message {
            Some((m, _)) => (m.clone(), GOLD),
            None if sending.is_some() => (sending.unwrap_or_default(), GOLD),
            // Fenêtre étroite : l'essentiel, sans couper la phrase.
            None if taken && track.width() < 380.0 => ("Raccourci déjà pris".into(), EMBER),
            None if taken => (format!("{} est pris par un autre logiciel. Clique ici.", hotkey_text(self.saved.hotkey)), EMBER),
            None if live && track.width() < 310.0 => (format!("{} {place}", duration_long(held)), SOFT),
            None if live && held >= self.saved.duration_s => (format!("Tu peux sauvegarder les {}", last_words(self.saved.duration_s)), BONE),
            None if live => (format!("{} {place} sur {}", duration_long(held), duration_long(self.saved.duration_s)), SOFT),
            None if paused && film.is_some() => ("L'enregistrement continue".into(), SOFT),
            None if paused && track.width() < 265.0 => ("Rien n'est gardé".into(), SOFT),
            None if paused => ("Rien n'est gardé pendant la pause".into(), SOFT),
            None if stuck && track.width() < 265.0 => ("Capture impossible".into(), EMBER),
            None if stuck => ("Capture impossible, rec réessaie".into(), EMBER),
            None if self.stopped() => ("Rien n'est gardé pour l'instant".into(), SOFT),
            None => (String::new(), SOFT),
        };
        line(p, pos2(track.center().x, r.bottom() - 25.0), Align2::CENTER_CENTER, &t, text(14.5), col, track.width());
    }

    /// L'agent ne tourne pas. Au premier lancement, la fenêtre peut s'ouvrir juste avant lui.
    fn stopped(&self) -> bool {
        self.status.is_none() && self.answered.elapsed() > Duration::from_secs(2)
    }

    /// Lance rec s'il est arrêté, sinon le met en pause ou le reprend.
    fn wake(&mut self) {
        if self.status.is_none() {
            let exe = std::env::current_exe().unwrap_or_default();
            if std::process::Command::new(exe).arg("--agent").spawn().is_err() {
                self.say("Windows refuse de lancer rec.exe");
            }
        } else {
            ipc::send(ipc::TOGGLE_PAUSE);
        }
        self.next_poll = Instant::now() + Duration::from_millis(150);
    }

    fn refused(&self, a: Action) -> bool {
        self.status.is_some_and(|s| s.refused >> a as u8 & 1 != 0)
    }

    /// Raccourci à afficher sur un bouton ; vide s'il n'y en a pas ou s'il ne marche pas.
    fn active_keys(&self, a: Action) -> String {
        if self.refused(a) { String::new() } else { hotkey_text(self.saved.key(a)) }
    }

    fn capture_hotkey(&mut self, ctx: &Context) {
        // Sans cela, essayer un raccourci déjà en service le déclencherait.
        if self.capture_key.is_some() {
            if self.keys_off.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                ipc::send_with(ipc::KEYS, 1);
                self.keys_off = Some(Instant::now());
            }
        } else if self.keys_off.is_some() {
            if pressed_key().1.is_none() {
                ipc::send_with(ipc::KEYS, 0);
                self.keys_off = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        let Some((action, armed)) = self.capture_key else { return };
        ctx.request_repaint_after(Duration::from_millis(16));
        if !ctx.input(|i| i.focused) {
            self.capture_key = None;
            return;
        }
        let (mods, key) = pressed_key();
        if !armed {
            // Attend que les touches déjà enfoncées soient relâchées.
            if key.is_none() {
                self.capture_key = Some((action, true));
            }
            return;
        }
        match key {
            Some(0x1B) => self.capture_key = None,
            Some(vk) => {
                let h = Hotkey { mods, vk };
                if Action::ALL.iter().any(|a| *a != action && self.draft.key(*a) == h) {
                    self.say("Ce raccourci sert déjà à une autre action");
                } else if acceptable(h) {
                    *self.draft.key_mut(action) = h;
                } else if h.is_mouse() {
                    self.say("Ajoute Ctrl ou Alt : la molette seule sert trop souvent");
                } else {
                    self.say("Ajoute Ctrl ou Alt à cette touche, sinon tu ne pourras plus l'écrire");
                }
                self.capture_key = None;
            }
            None => {}
        }
    }

    fn apply(&mut self) {
        if self.blind {
            return self.say(BLIND);
        }
        self.draft.sanitize();
        match self.draft.save() {
            Ok(()) => {
                if self.saved.clips_dir != self.draft.clips_dir {
                    (self.clips, self.loaded, self.away) = (Arc::default(), false, false);
                }
                self.saved = self.draft.clone();
                self.next_scan = Instant::now();
                self.next_poll = Instant::now() + Duration::from_millis(400);
                let live = ipc::send(ipc::RELOAD);
                // D'ordinaire, c'est l'agent qui s'inscrit au démarrage de Windows.
                if !live && std::env::var_os("REC_HOME").is_none() {
                    if let Err(e) = win::set_autostart(self.saved.autostart) {
                        win::log(format!("démarrage automatique : {e}"));
                    }
                }
                self.say(if live { "Réglages appliqués" } else { "Réglages enregistrés" });
            }
            Err(e) => self.say(format!("Réglages non enregistrés : {e}")),
        }
    }
}

/// Sans cadre Windows, les bords se tirent d'ici.
fn edges(ctx: &Context) {
    use viewport::ResizeDirection as D;
    let (at, down, full) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.viewport().maximized.unwrap_or(false)));
    let (Some(at), false) = (at, full) else { return };
    let (r, e) = (ctx.content_rect(), 5.0);
    let (l, rt, t, b) = (at.x < r.left() + e, at.x > r.right() - e, at.y < r.top() + e, at.y > r.bottom() - e);
    let (d, c) = match (l, rt, t, b) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (D::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (D::SouthWest, CursorIcon::ResizeNeSw),
        (true, ..) => (D::West, CursorIcon::ResizeHorizontal),
        (_, true, ..) => (D::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (D::North, CursorIcon::ResizeVertical),
        (.., true) => (D::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(c);
    if down {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
    }
}

/// Largeur de la colonne de gauche.
const SIDE: f32 = 236.0;
/// Hauteur de la barre du haut.
const HEAD: f32 = 60.0;

impl eframe::App for Ui {
    /// Développement seulement : rejoue `REC_GESTES`, par exemple
    /// `c 358 32;r -3;m 400 500` (clic, molette, survol), pour vérifier les écrans.
    #[cfg(debug_assertions)]
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static STEP: AtomicUsize = AtomicUsize::new(0);
        let Ok(all) = std::env::var("REC_GESTES") else { return };
        if std::env::args().any(|a| a == upgrade::DONE) {
            return; // les gestes étaient pour la fenêtre d'avant
        }
        ctx.request_repaint();
        let n = STEP.load(Ordering::Relaxed);
        if input.time.unwrap_or(0.0) < 1.2 + 0.2 * n as f64 {
            return;
        }
        STEP.store(n + 1, Ordering::Relaxed);
        // Trois temps par geste : viser, appuyer, relâcher.
        let Some(g) = all.split(';').nth(n / 3) else { return };
        let v: Vec<f32> = g.split(' ').skip(1).filter_map(|x| x.parse().ok()).collect();
        let button = |pressed| Event::PointerButton { pos: pos2(v[0], v[1]), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        match (g.as_bytes().first(), n % 3) {
            (Some(b'c' | b'm'), 0) => input.events.push(Event::PointerMoved(pos2(v[0], v[1]))),
            (Some(b'c'), 1) => input.events.push(button(true)),
            (Some(b'c'), 2) => input.events.push(button(false)),
            (Some(b'r'), 1) => input.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, v[0]),
                source: MouseWheelSource::Wheel,
                phase: TouchPhase::Move,
                modifiers: Modifiers::NONE,
            }),
            _ => {}
        }
    }

    /// Appelé même fenêtre réduite, quand `ui` ne l'est plus : le micro est alors relâché.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.news.poll();
        if self.news.installing() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.say("Installation en cours : rec va se rouvrir tout seul");
        }
        self.poll_shares(ctx);
        // Les changements en attente ne se perdent pas : rec se rouvre une fois réglés.
        if self.news.installed() && !self.leaving && self.draft == self.saved {
            // `main` lance la nouvelle fenêtre une fois celle-ci fermée.
            self.leaving = true;
            LEAVING.store(true, Relaxed);
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        while let Ok(settings) = self.calls.try_recv() {
            self.tab = if settings { Tab::Settings } else { Tab::Clips };
            self.capture_key = None;
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if self.tab != Tab::Settings || self.page != settings::SOUND || ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.ear = Ear::default();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Ouverte depuis un jeu, la fenêtre peut naître derrière lui.
        if self.frames < 2 {
            self.frames += 1;
            if self.frames == 2 && !ctx.input(|i| i.focused) && std::env::var_os("REC_HOME").is_none() {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            ctx.request_repaint();
        }
        self.poll(&ctx);
        self.capture_hotkey(&ctx);
        if self.waits {
            self.waits = !ctx.input(|i| i.focused);
            if let Some(m) = &mut self.message {
                m.1 = Instant::now();
            }
        }
        if self.message.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(4)) {
            self.message = None;
        }
        // Le ciel prend doucement la couleur du jeu regardé.
        let goal = if self.tab == Tab::Clips { self.shown().next().map(|c| self.tint_of(c)) } else { None }.unwrap_or(Color32::from_rgb(112, 92, 190));
        let [r, g, b, _] = goal.to_array();
        let ease = |n: &str, v: u8| ctx.animate_value_with_time(Id::unique(n), v as f32, 0.5) as u8;
        let tint = Color32::from_rgb(ease("ciel r", r), ease("ciel g", g), ease("ciel b", b));
        sky(ui.painter(), ctx.content_rect(), tint, &self.grain);

        let head = Panel::top("entete").frame(Frame::NONE).exact_size(HEAD).show_separator_line(false).show(ui, |ui| ui.max_rect()).inner;
        Panel::bottom("memoire").frame(Frame::NONE).exact_size(82.0).show_separator_line(false).show(ui, |ui| self.footer(ui));
        Panel::left("colonne").frame(Frame::NONE).resizable(false).exact_size(SIDE).show_separator_line(false).show(ui, |ui| match self.tab {
            Tab::Clips => self.games(ui),
            Tab::Settings => self.pages(ui),
        });
        CentralPanel::default().frame(Frame::NONE).show(ui, |ui| match self.tab {
            Tab::Clips => self.library(ui),
            Tab::Settings => self.settings(ui),
        });
        // Après l'image, qui passe dessous.
        ui.scope_builder(UiBuilder::new().max_rect(head), |ui| self.header(ui));
        self.share_dialogs(&ctx);
        self.news.panel(&ctx);
        if !ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            ui.painter().rect_stroke(ctx.content_rect(), 0.0, Stroke::new(1.0, veil(40)), StrokeKind::Inside);
        }
        edges(&ctx);
        // Un clic a pu avancer la prochaine question à l'agent.
        ctx.request_repaint_after(self.next_poll.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
    }
}

const BLIND: &str = "Un autre programme tient tes réglages. Ils s'afficheront dès qu'il les aura rendus.";

/// Fermée pour laisser la place à la nouvelle version.
static LEAVING: AtomicBool = AtomicBool::new(false);

pub fn run() -> eframe::Result {
    let arg = |x: &str| std::env::args().any(|a| a == x);
    let updated = arg(upgrade::DONE);
    let Some(only) = win::Only::new(arg("--settings"), updated) else { return Ok(()) };
    library::com_init();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icones/fenetre.png")).unwrap_or_default();
    let viewport = ViewportBuilder::default()
        .with_title("rec")
        .with_icon(icon)
        .with_decorations(false)
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([860.0, 560.0]);
    // Sur un petit écran, ou agrandi à 150 %, le bas passerait sous la barre des tâches.
    let fit = |b: ViewportBuilder| {
        // Développement seulement : `REC_PLACE=1930,20` ouvre la fenêtre là, sans passer devant.
        #[cfg(debug_assertions)]
        if let Some((x, y)) = std::env::var("REC_PLACE").ok().and_then(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?))
        }) {
            return b.with_position([x, y]).with_active(false);
        }
        let tight = b.position.is_some_and(|p| p.y < 22.0);
        b.with_maximized(tight)
    };
    let options = eframe::NativeOptions { viewport, centered: true, window_builder: Some(Box::new(fit)), ..Default::default() };
    let r = eframe::run_native("rec", options, Box::new(|cc| Ok(Box::new(Ui::new(cc, only, updated)))));
    if LEAVING.load(Relaxed) {
        // Un antivirus peut retenir plusieurs secondes un programme tout neuf : autant que ce
        // soit sans fenêtre figée à l'écran.
        let open = |args: &[&str]| std::process::Command::new(rec::update::program()).args(args).spawn();
        if let Err(e) = open(&[agent::UI, upgrade::DONE]) {
            win::log(format!("nouvelle fenêtre : {e}"));
            if rec::update::restore() {
                if ipc::agent().is_none() {
                    let _ = open(&["--agent"]);
                }
                let _ = open(&[agent::UI]);
            }
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_en_clair() {
        assert_eq!(date_label("2026-12-23", "2026-12-23"), "Aujourd'hui");
        assert_eq!(date_label("2026-12-31", "2027-01-01"), "Hier");
        assert_eq!(date_label("2028-02-29", "2028-03-01"), "Hier");
        assert_eq!(date_label("2026-05-01", "2026-12-23"), "1er mai 2026");
        assert_eq!(date_label("n'importe quoi", "2026-12-23"), "n'importe quoi");
    }

    #[test]
    fn liste_inchangee_sans_nouvelle_image() {
        let root = std::env::temp_dir().join(format!("rec-ui-{}", std::process::id()));
        let dir = root.join("Rust").join("2026-12-22");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Rust_2026-12-22_10-00-00.mp4"), b"x").unwrap();
        let ((jobs, jr), (dt, done), ctx) = (channel(), channel(), Context::default());
        let one = Arc::new(Scanner::default().scan(&root));
        let none = Arc::default();
        // Premier chargement, rien de neuf, clip remis en place, clip disparu, toujours vide.
        jobs.send(Job::Thumb(root.join("absent.mp4"), false)).unwrap();
        for (p, shown) in [(&root, None), (&root, Some(&one)), (&root, Some(&none)), (&dir, Some(&one)), (&dir, Some(&none))] {
            jobs.send(Job::Scan(p.clone(), shown.cloned())).unwrap();
        }
        drop(jobs);
        worker(ctx.clone(), jr, dt);
        std::fs::remove_dir_all(&root).unwrap();
        // Le dossier passe avant la miniature demandée plus tôt. Toutes les réponses arrivent,
        // mais seuls les trois changements et la miniature demandent une image.
        let n: Vec<_> = done.iter().map(|d| if let Done::Clips(_, Some(c), _) = d { c.len() } else { 9 }).collect();
        assert_eq!(n, [1, 1, 1, 0, 0, 9]);
        ctx.run_ui(RawInput::default(), |_| {}).drop_without_applying_deltas();
        assert_eq!(ctx.repaint_causes().len(), 4);
    }

    #[test]
    fn miniature_opaque_identique() {
        let px: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v.wrapping_mul(7), 255]).collect();
        assert!(ColorImage::from_rgba_premultiplied([16, 16], &px) == ColorImage::from_rgba_unmultiplied([16, 16], &px));
    }

    #[test]
    fn raccourcis_surs() {
        assert!(acceptable(Hotkey { mods: 0, vk: 0x77 }));
        assert!(!acceptable(Hotkey { mods: MOD_SHIFT.0, vk: 0x41 }));
        assert!(acceptable(Hotkey { mods: MOD_CONTROL.0, vk: 0x41 }));
        assert_eq!(hotkey_text(Hotkey { mods: MOD_CONTROL.0, vk: 0x77 }), "Ctrl + F8");
        assert!(acceptable(Hotkey { mods: 0, vk: 5 }) && !acceptable(Hotkey { mods: 0, vk: 4 }));
        assert_eq!(hotkey_text(Hotkey { mods: MOD_ALT.0, vk: 6 }), "Alt + Souris 5");
        assert_eq!(hotkey_text(Hotkey::NONE), "");
    }
}
