//! Interface : bibliothèque de clips et réglages. Rien ne reste en mémoire une fois fermée.
#![windows_subsystem = "windows"]
use eframe::egui::{self, *};
use rec::agent::{output_size, tray, AUDIO_BITRATE};
use rec::config::{Codec, Config, Hotkey, Mic};
use rec::library::{self, Clip, Scanner};
use rec::{ipc, win};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const BG: Color32 = Color32::from_rgb(17, 18, 22);
const PANEL: Color32 = Color32::from_rgb(24, 25, 31);
const CARD: Color32 = Color32::from_rgb(33, 35, 43);
const TEXT: Color32 = Color32::from_rgb(232, 233, 238);
const MUTED: Color32 = Color32::from_rgb(150, 154, 168);
const ACCENT: Color32 = Color32::from_rgb(226, 62, 62);
const GREEN: Color32 = Color32::from_rgb(82, 196, 120);
const AMBER: Color32 = Color32::from_rgb(236, 178, 74);

enum Job {
    Scan(PathBuf),
    Thumb(PathBuf),
}
enum Done {
    Clips(Vec<Clip>),
    Thumb(PathBuf, Option<([usize; 2], Vec<u8>)>),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Clips,
    Settings,
}

struct Ui {
    tab: Tab,
    saved: Config,
    draft: Config,
    monitors: Vec<(String, u32, u32, bool)>,
    clips: Vec<Clip>,
    loaded: bool,
    game: Option<String>,
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    status: Option<ipc::Status>,
    next_poll: Instant,
    next_scan: Instant,
    capture_key: Option<bool>,
    message: Option<(String, Instant)>,
}

fn worker(ctx: Context, jobs: Receiver<Job>, out: Sender<Done>) {
    library::com_init();
    let mut scanner = Scanner::default();
    for j in jobs {
        let r = match j {
            Job::Scan(p) => Done::Clips(scanner.scan(&p)),
            Job::Thumb(p) => {
                let t = library::thumbnail(&p);
                Done::Thumb(p, t)
            }
        };
        if out.send(r).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn style(ctx: &Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(10.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.combo_width = 220.0;
        s.spacing.slider_width = 220.0;
        for (t, f) in s.text_styles.iter_mut() {
            f.size = match t {
                TextStyle::Heading => 20.0,
                TextStyle::Small => 12.0,
                _ => 14.5,
            };
        }
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.extreme_bg_color = Color32::from_rgb(12, 13, 16);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.75);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = ACCENT;
        let w = &mut v.widgets;
        for (st, fill) in [
            (&mut w.noninteractive, PANEL),
            (&mut w.inactive, CARD),
            (&mut w.hovered, Color32::from_rgb(46, 49, 60)),
            (&mut w.active, Color32::from_rgb(58, 61, 74)),
            (&mut w.open, Color32::from_rgb(46, 49, 60)),
        ] {
            st.bg_fill = fill;
            st.weak_bg_fill = fill;
            st.corner_radius = CornerRadius::same(7);
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(40, 42, 51));
        w.inactive.bg_stroke = Stroke::NONE;
    });
}

fn size_text(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} Go", b as f64 / (1u64 << 30) as f64).replace('.', ",")
    } else {
        format!("{} Mo", b.div_ceil(1 << 20))
    }
}

fn duration_text(s: f64) -> String {
    let s = s.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn duration_long(s: u32) -> String {
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s:02} s"),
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
    const MONTHS: [&str; 12] = [
        "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre",
        "novembre", "décembre",
    ];
    match day_number(today).zip(day_number(d)).map(|(a, b)| a - b) {
        Some(0) => return "Aujourd'hui".into(),
        Some(1) => return "Hier".into(),
        _ => {}
    }
    let mut p = d.split('-');
    let (y, m, day) = (p.next(), p.next(), p.next());
    let month = m.and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1)));
    match (y, month, day.and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(m), Some(day)) => format!("{day}{} {m} {y}", if day == 1 { "er" } else { "" }),
        _ => d.to_string(),
    }
}

fn key_name(vk: u32) -> String {
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    let special = match vk {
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

fn hotkey_text(h: Hotkey) -> String {
    let mut s = String::new();
    for (m, n) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Maj"), (MOD_WIN, "Win")] {
        if h.mods & m.0 != 0 {
            s += n;
            s += " + ";
        }
    }
    s + &key_name(h.vk)
}

/// Refuse les raccourcis qui empêcheraient d'écrire normalement.
fn acceptable(h: Hotkey) -> bool {
    let standalone = matches!(h.vk, 0x13 | 0x21..=0x24 | 0x2C | 0x2D | 0x60..=0x6F | 0x70..=0x87 | 0x91);
    standalone || h.mods & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) != 0
}

fn pressed_key() -> (u32, Option<u32>) {
    let down = |vk: u32| unsafe { GetAsyncKeyState(vk as i32) } < 0;
    let mut mods = 0;
    for (vk, m) in [(0x11, MOD_CONTROL), (0x12, MOD_ALT), (0x10, MOD_SHIFT), (0x5B, MOD_WIN), (0x5C, MOD_WIN)] {
        if down(vk) {
            mods |= m.0;
        }
    }
    let key = (0x08..0xFF)
        .filter(|vk| !matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5))
        .find(|vk| down(*vk));
    (mods, key)
}

impl Ui {
    fn new(cc: &eframe::CreationContext) -> Self {
        style(&cc.egui_ctx);
        let (jobs, jr) = channel();
        let (dt, done) = channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || worker(ctx, jr, dt));
        let cfg = Config::load();
        let monitors = win::monitors()
            .unwrap_or_default()
            .into_iter()
            .map(|m| (m.name, m.width, m.height, m.primary))
            .collect();
        Self {
            tab: if std::env::args().any(|a| a == "--settings") { Tab::Settings } else { Tab::Clips },
            draft: cfg.clone(),
            saved: cfg,
            monitors,
            clips: Vec::new(),
            loaded: false,
            game: None,
            thumbs: HashMap::new(),
            jobs,
            done,
            status: None,
            next_poll: Instant::now(),
            next_scan: Instant::now(),
            capture_key: None,
            message: None,
        }
    }

    fn say(&mut self, m: impl Into<String>) {
        self.message = Some((m.into(), Instant::now()));
    }

    fn poll(&mut self, ctx: &Context) {
        let t = Instant::now();
        if t >= self.next_poll {
            self.status = ipc::status();
            self.next_poll = t + Duration::from_secs(1);
        }
        if t >= self.next_scan {
            let _ = self.jobs.send(Job::Scan(self.saved.clips_dir.clone()));
            self.next_scan = t + Duration::from_secs(3);
        }
        while let Ok(d) = self.done.try_recv() {
            match d {
                Done::Clips(c) => {
                    self.loaded = true;
                    self.thumbs.retain(|p, _| c.iter().any(|c| c.path == *p));
                    self.clips = c;
                }
                Done::Thumb(p, t) => {
                    let tex = t.map(|(size, px)| {
                        let img = ColorImage::from_rgba_unmultiplied(size, &px);
                        ctx.load_texture(p.to_string_lossy(), img, TextureOptions::LINEAR)
                    });
                    self.thumbs.insert(p, tex);
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("rec").size(22.0).strong());
            ui.add_space(12.0);
            for (t, n) in [(Tab::Clips, "Clips"), (Tab::Settings, "Réglages")] {
                if ui.selectable_label(self.tab == t, n).clicked() {
                    self.tab = t;
                    self.capture_key = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let on = self.status.is_some_and(|s| s.recording);
                let b = Button::new(RichText::new("Sauvegarder un clip").color(Color32::WHITE)).fill(ACCENT);
                if ui.add_enabled(on, b).on_hover_text(hotkey_text(self.saved.hotkey)).clicked() {
                    ipc::send(ipc::SAVE);
                    self.next_scan = Instant::now() + Duration::from_millis(900);
                }
                let (color, text) = match self.status {
                    None => (MUTED, "Arrêté".to_string()),
                    Some(s) if s.paused => (AMBER, "En pause".into()),
                    Some(s) if s.recording => (GREEN, format!("{} en mémoire", duration_long(s.buffered_s))),
                    Some(_) => (AMBER, "Démarrage…".into()),
                };
                match self.status {
                    None => {
                        if ui.button("Démarrer").clicked() {
                            let exe = std::env::current_exe().unwrap_or_default().with_file_name("rec.exe");
                            if std::process::Command::new(exe).arg("--agent").spawn().is_err() {
                                self.say("rec.exe est introuvable à côté de rec-ui.exe");
                            }
                        }
                    }
                    Some(s) => {
                        if ui.button(if s.paused { "Reprendre" } else { "Pause" }).clicked() {
                            ipc::send(ipc::TOGGLE_PAUSE);
                            self.next_poll = Instant::now() + Duration::from_millis(150);
                        }
                    }
                }
                ui.label(RichText::new(text).color(MUTED));
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, color);
            });
        });
    }

    fn games(&mut self, ui: &mut egui::Ui) {
        let mut games: BTreeMap<String, usize> = BTreeMap::new();
        for c in &self.clips {
            *games.entry(c.game.clone()).or_default() += 1;
        }
        if self.game.as_ref().is_some_and(|g| !games.contains_key(g)) {
            self.game = None;
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Jeux").color(MUTED));
        let total: u64 = self.clips.iter().map(|c| c.size).sum();
        Panel::bottom("espace").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            let free = win::free_space(&self.saved.clips_dir).unwrap_or(0);
            let t = format!("{} de clips\n{} libres", size_text(total), size_text(free));
            ui.label(RichText::new(t).small().color(MUTED));
            if ui.button("Ouvrir le dossier").clicked() {
                let _ = std::fs::create_dir_all(&self.saved.clips_dir);
                library::open(&self.saved.clips_dir);
            }
        });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, name: &str, n: usize, on: bool| -> bool {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                let fill = if on { ACCENT.gamma_multiply(0.35) } else if resp.hovered() { CARD } else { Color32::TRANSPARENT };
                ui.painter().rect_filled(r, 7.0, fill);
                let font = FontId::proportional(14.5);
                let count = ui.painter().text(r.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, n, font.clone(), MUTED);
                let mut job = text::LayoutJob::simple_singleline(name.into(), font, TEXT);
                job.wrap = text::TextWrapping::truncate_at_width(count.left() - r.left() - 18.0);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(pos2(r.left() + 10.0, r.center().y - g.size().y / 2.0), g, TEXT);
                resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
            };
            if row(ui, "Tous les clips", self.clips.len(), self.game.is_none()) {
                self.game = None;
            }
            for (g, n) in &games {
                if row(ui, g, *n, self.game.as_ref() == Some(g)) {
                    self.game = Some(g.clone());
                }
            }
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui) {
        let shown: Vec<Clip> =
            self.clips.iter().filter(|c| self.game.as_ref().is_none_or(|g| *g == c.game)).cloned().collect();
        if shown.is_empty() {
            ui.centered_and_justified(|ui| {
                let t = if self.loaded {
                    format!("Aucun clip pour l'instant.\nAppuie sur {} pendant une partie.", hotkey_text(self.saved.hotkey))
                } else {
                    "Chargement…".into()
                };
                ui.label(RichText::new(t).color(MUTED).size(16.0));
            });
            return;
        }
        let today = win::local_time().date();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width() - 12.0;
            let cols = ((width + 14.0) / 250.0).floor().max(1.0);
            let w = ((width - 14.0 * (cols - 1.0)) / cols).min(380.0);
            for day in shown.chunk_by(|a, b| a.date == b.date) {
                ui.add_space(6.0);
                ui.heading(date_label(&day[0].date, &today));
                for line in day.chunks(cols as usize) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        for c in line {
                            self.card(ui, c, w);
                        }
                    });
                    ui.add_space(6.0);
                }
            }
        });
    }

    fn card(&mut self, ui: &mut egui::Ui, c: &Clip, w: f32) {
        let ih = (w * 9.0 / 16.0).round();
        let (r, resp) = ui.allocate_exact_size(vec2(w, ih + 50.0), Sense::click());
        if !ui.is_rect_visible(r) {
            return;
        }
        let p = ui.painter_at(r);
        p.rect_filled(r, 9.0, if resp.hovered() { Color32::from_rgb(46, 49, 60) } else { CARD });
        let img = Rect::from_min_size(r.min, vec2(w, ih));
        match self.thumbs.get(&c.path) {
            Some(Some(t)) => {
                // Remplit le cadre 16:9 en rognant les bords.
                let s = t.resolution_vec2();
                let k = (img.width() / s.x).max(img.height() / s.y);
                let v = vec2(img.width() / (s.x * k), img.height() / (s.y * k));
                let uv = Rect::from_center_size(pos2(0.5, 0.5), v);
                let top = CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
                p.add(epaint::RectShape::filled(img, top, Color32::WHITE).with_texture(t.id(), uv));
            }
            Some(None) => {
                let c = img.center();
                let pts = vec![c + vec2(-11.0, -15.0), c + vec2(16.0, 0.0), c + vec2(-11.0, 15.0)];
                p.add(Shape::convex_polygon(pts, MUTED, Stroke::NONE));
            }
            None => {
                // Demandée une seule fois ; `None` sert de marque d'attente.
                self.thumbs.insert(c.path.clone(), None);
                let _ = self.jobs.send(Job::Thumb(c.path.clone()));
            }
        }
        if let Some(d) = c.duration {
            let g = p.layout_no_wrap(duration_text(d), FontId::proportional(12.5), Color32::WHITE);
            let b = Rect::from_min_size(img.max - g.size() - vec2(18.0, 13.0), g.size() + vec2(10.0, 5.0));
            p.rect_filled(b, 4.0, Color32::from_black_alpha(190));
            p.galley(b.min + vec2(5.0, 2.5), g, Color32::WHITE);
        }
        let at = pos2(r.left() + 11.0, img.bottom() + 8.0);
        let name = p.layout_job({
            let mut j = text::LayoutJob::simple_singleline(c.game.clone(), FontId::proportional(14.5), TEXT);
            j.wrap = text::TextWrapping::truncate_at_width(w - 22.0);
            j
        });
        p.galley(at, name, TEXT);
        let info = format!("{}  ·  {}", c.time, size_text(c.size));
        p.text(at + vec2(0.0, 19.0), Align2::LEFT_TOP, info, FontId::proportional(12.5), MUTED);

        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && !library::open(&c.path) {
            self.say("Impossible d'ouvrir ce clip");
        }
        resp.context_menu(|ui| {
            if ui.button("Lire").clicked() {
                library::open(&c.path);
                ui.close();
            }
            if ui.button("Afficher dans le dossier").clicked() {
                let _ = library::reveal(&c.path);
                ui.close();
            }
            if ui.button("Copier le chemin").clicked() {
                ui.ctx().copy_text(c.path.display().to_string());
                ui.close();
            }
            ui.separator();
            if ui.button(RichText::new("Mettre à la corbeille").color(ACCENT)).clicked() {
                if library::recycle(&c.path) {
                    self.clips.retain(|x| x.path != c.path);
                    self.say("Clip mis à la corbeille");
                } else {
                    self.say("Suppression impossible : le clip est peut-être en cours de lecture");
                }
                ui.close();
            }
        });
    }

    fn capture_hotkey(&mut self, ctx: &Context) {
        let Some(armed) = self.capture_key else { return };
        ctx.request_repaint_after(Duration::from_millis(16));
        if !ctx.input(|i| i.focused) {
            self.capture_key = None;
            return;
        }
        let (mods, key) = pressed_key();
        if !armed {
            // Attend que les touches déjà enfoncées soient relâchées.
            if key.is_none() {
                self.capture_key = Some(true);
            }
            return;
        }
        match key {
            Some(0x1B) => self.capture_key = None,
            Some(vk) => {
                let h = Hotkey { mods, vk };
                if acceptable(h) {
                    self.draft.hotkey = h;
                } else {
                    self.say("Ajoute Ctrl ou Alt à cette touche, sinon tu ne pourras plus l'écrire");
                }
                self.capture_key = None;
            }
            None => {}
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        let dirty = self.draft != self.saved;
        Panel::bottom("appliquer").frame(Frame::NONE.inner_margin(Margin::symmetric(0, 10))).show(ui, |ui| {
            ui.horizontal(|ui| {
                let b = Button::new(RichText::new("Appliquer").color(Color32::WHITE)).fill(ACCENT);
                if ui.add_enabled(dirty, b).clicked() {
                    self.apply();
                }
                if ui.add_enabled(dirty, Button::new("Annuler")).clicked() {
                    self.draft = self.saved.clone();
                }
                if dirty && !self.draft.same_capture(&self.saved) {
                    ui.label(RichText::new("La mémoire repartira de zéro.").color(AMBER));
                }
            });
        });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let d = &mut self.draft;
            let section = |ui: &mut egui::Ui, t: &str| {
                ui.add_space(12.0);
                ui.heading(t);
            };
            fn row(ui: &mut egui::Ui, label: &str, f: impl FnOnce(&mut egui::Ui)) {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(190.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(190.0);
                        ui.label(label);
                    });
                    f(ui);
                });
            }

            section(ui, "Clip");
            row(ui, "Durée", |ui| {
                for s in [30, 60, 120, 300] {
                    ui.selectable_value(&mut d.duration_s, s, duration_long(s));
                }
                ui.add(DragValue::new(&mut d.duration_s).range(10..=1200).suffix(" s"));
            });
            row(ui, "Raccourci", |ui| {
                let t = if self.capture_key.is_some() { "Appuie sur les touches…  (Échap : annuler)".into() } else { hotkey_text(d.hotkey) };
                if ui.add(Button::new(t).min_size(vec2(220.0, 30.0))).clicked() {
                    self.capture_key = Some(false);
                }
                if self.status.is_some_and(|s| !s.hotkey_ok) && d.hotkey == self.saved.hotkey {
                    ui.label(RichText::new("Déjà pris par un autre logiciel").color(AMBER));
                }
            });

            section(ui, "Image");
            let current = self.monitors.iter().find(|m| m.0 == d.monitor).or(self.monitors.iter().find(|m| m.3));
            let size = current.map_or((1920, 1080), |m| (m.1, m.2));
            row(ui, "Écran", |ui| {
                let name = |i: usize, m: &(String, u32, u32, bool)| {
                    format!("Écran {} ({} × {}){}", i + 1, m.1, m.2, if m.3 { ", principal" } else { "" })
                };
                let text = self.monitors.iter().enumerate().find(|(_, m)| Some(*m) == current).map_or("Aucun".into(), |(i, m)| name(i, m));
                ComboBox::from_id_salt("ecran").selected_text(text).width(260.0).show_ui(ui, |ui| {
                    for (i, m) in self.monitors.iter().enumerate() {
                        let v = if m.3 { String::new() } else { m.0.clone() };
                        ui.selectable_value(&mut d.monitor, v, name(i, m));
                    }
                });
            });
            row(ui, "Définition", |ui| {
                let label = |h: u32| {
                    let (w, h2) = output_size(size.0, size.1, h);
                    if h == 0 { format!("Celle de l'écran ({w} × {h2})") } else { format!("{w} × {h2}") }
                };
                ComboBox::from_id_salt("definition").selected_text(label(d.height)).width(260.0).show_ui(ui, |ui| {
                    for h in [0, 1440, 1080, 900, 720, 480] {
                        if h < size.1 {
                            ui.selectable_value(&mut d.height, h, label(h));
                        }
                    }
                });
            });
            row(ui, "Images par seconde", |ui| {
                for f in [30, 60, 120, 144] {
                    ui.selectable_value(&mut d.fps, f, f.to_string());
                }
            });
            row(ui, "Qualité", |ui| {
                for (b, n) in [(10, "Légère"), (20, "Élevée"), (35, "Très élevée"), (60, "Maximale")] {
                    ui.selectable_value(&mut d.bitrate_mbps, b, n);
                }
                ui.add(DragValue::new(&mut d.bitrate_mbps).range(2..=150).suffix(" Mb/s"));
            });
            row(ui, "Format", |ui| {
                for (c, n, tip) in [
                    (Codec::H264, "H.264", "Lisible partout : Windows, Discord, téléphone, logiciels de montage."),
                    (Codec::Hevc, "HEVC", "Meilleure image à débit égal. Windows peut demander une extension pour le lire."),
                    (Codec::Av1, "AV1", "Le plus efficace, mais réservé aux cartes RTX 40 et suivantes, et aux lecteurs récents."),
                ] {
                    ui.selectable_value(&mut d.codec, c, n).on_hover_text(tip);
                }
            });
            row(ui, "Curseur de la souris", |ui| {
                ui.checkbox(&mut d.cursor, "Visible dans les clips");
            });

            section(ui, "Son");
            row(ui, "Son du PC", |ui| {
                ui.checkbox(&mut d.desktop_audio, "Enregistré");
            });
            row(ui, "Micro", |ui| {
                ui.selectable_value(&mut d.mic, Mic::Off, "Désactivé");
                ui.selectable_value(&mut d.mic, Mic::Mixed, "Mélangé");
                ui.selectable_value(&mut d.mic, Mic::Separate, "Piste séparée")
                    .on_hover_text("Pratique au montage. La plupart des lecteurs ne jouent que la première piste.");
            });

            section(ui, "Application");
            row(ui, "Dossier des clips", |ui| {
                if ui.button("Changer…").clicked() {
                    if let Some(p) = library::pick_folder(&d.clips_dir) {
                        d.clips_dir = p;
                    }
                }
                ui.label(RichText::new(d.clips_dir.display().to_string()).color(MUTED));
            });
            row(ui, "Au démarrage de Windows", |ui| {
                ui.checkbox(&mut d.autostart, "Lancer automatiquement");
            });
            row(ui, "Son de confirmation", |ui| {
                ui.checkbox(&mut d.sound, "Quand un clip est sauvegardé");
            });

            ui.add_space(14.0);
            let tracks = d.desktop_audio as usize + (d.mic == Mic::Separate || !d.desktop_audio && d.mic != Mic::Off) as usize;
            let file = d.duration_s as u64 * (d.bitrate_mbps as u64 * 1_000_000 + tracks as u64 * AUDIO_BITRATE as u64) / 8;
            let t = format!(
                "Mémoire vive réservée au tampon : {} au plus. Un clip pèse {} au plus.",
                size_text(d.video_ring_bytes() as u64),
                size_text(file)
            );
            ui.label(RichText::new(t).color(MUTED));
            ui.add_space(10.0);
        });
    }

    fn apply(&mut self) {
        self.draft.sanitize();
        match self.draft.save() {
            Ok(()) => {
                self.saved = self.draft.clone();
                self.next_scan = Instant::now();
                self.next_poll = Instant::now() + Duration::from_millis(400);
                let live = ipc::send(ipc::RELOAD);
                self.say(if live { "Réglages appliqués" } else { "Réglages enregistrés" });
            }
            Err(e) => self.say(format!("Réglages non enregistrés : {e}")),
        }
    }
}

impl eframe::App for Ui {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.capture_hotkey(&ctx);
        let pad = |x, y, c| Frame::NONE.fill(c).inner_margin(Margin::symmetric(x, y));
        Panel::top("entete").frame(pad(18, 12, PANEL)).show(ui, |ui| self.header(ui));
        if self.tab == Tab::Clips {
            Panel::left("jeux").frame(pad(12, 10, PANEL)).default_size(210.0).size_range(150.0..=340.0).show(ui, |ui| self.games(ui));
        }
        CentralPanel::default().frame(pad(20, 8, BG)).show(ui, |ui| match self.tab {
            Tab::Clips => self.grid(ui),
            Tab::Settings => self.settings(ui),
        });
        if let Some((m, t)) = &self.message {
            if t.elapsed() > Duration::from_secs(4) {
                self.message = None;
            } else {
                Area::new(Id::unique("message")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -22.0)).interactable(false).show(&ctx, |ui| {
                    Frame::NONE.fill(Color32::from_rgb(58, 61, 74)).corner_radius(8.0).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| ui.label(m));
                });
            }
        }
    }
}

fn main() -> eframe::Result {
    library::com_init();
    let icon = IconData { rgba: tray::icon_rgba(64, false), width: 64, height: 64 };
    let viewport = ViewportBuilder::default()
        .with_title("rec")
        .with_icon(icon)
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([760.0, 480.0]);
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native("rec", options, Box::new(|cc| Ok(Box::new(Ui::new(cc)))))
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
    fn raccourcis_surs() {
        assert!(acceptable(Hotkey { mods: 0, vk: 0x77 }));
        assert!(!acceptable(Hotkey { mods: MOD_SHIFT.0, vk: 0x41 }));
        assert!(acceptable(Hotkey { mods: MOD_CONTROL.0, vk: 0x41 }));
        assert_eq!(hotkey_text(Hotkey { mods: MOD_CONTROL.0, vk: 0x77 }), "Ctrl + F8");
    }
}
