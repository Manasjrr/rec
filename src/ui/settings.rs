//! Réglages, une page par sujet.
use super::look::*;
use super::*;

/// Numéro de la page Son.
pub const SOUND: usize = 2;
/// Numéro de la page Raccourcis.
pub const KEYS: usize = 3;
/// Numéro de la page Application.
pub const APP: usize = 4;
/// Où commence le nom d'un raccourci : après trois touches.
const NAMES_AT: f32 = 186.0;
const PAGES: [&str; 5] = ["Clip", "Image", "Son", "Raccourcis", "Application"];

pub fn head(ui: &mut egui::Ui, s: &str) {
    ui.add_space(26.0);
    ui.label(RichText::new(s).font(title(21.0)));
    ui.add_space(4.0);
}

/// Titre suivi d'une bulle d'aide.
fn head_help(ui: &mut egui::Ui, s: &str, bubble: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(26.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(s).font(title(21.0)));
        help(ui, s, |ui| {
            Frame::NONE.inner_margin(Margin::symmetric(12, 10)).show(ui, bubble);
        });
    });
    ui.add_space(4.0);
}

/// Écritures garanties d'un SSD courant de 1 To, et heures d'usage par an à 4 h par jour.
const SSD_LIFE: u64 = 600_000_000_000_000;
const HOURS_A_YEAR: u64 = 4 * 365;
/// Mémoire vive de l'agent sans les minutes gardées, mesurée en 1080p.
const AGENT: u64 = 160 << 20;

/// `E:`, ou le dossier entier s'il est ailleurs (réseau).
fn drive(p: &Path) -> String {
    match p.components().next() {
        Some(std::path::Component::Prefix(x)) => x.as_os_str().to_string_lossy().into_owned(),
        _ => p.display().to_string(),
    }
}

/// « jusqu'à 3 % », mais « moins de 1 % ».
fn up_to(part: u64, all: u64) -> String {
    let p = percent(part, all);
    if p.starts_with("moins") { p } else { format!("jusqu'à {p}") }
}

/// Part du disque prise par `part`, si la taille du disque est connue.
fn of_disk(part: u64, disk: u64) -> String {
    if disk == 0 { size_text(part) } else { format!("{}, soit {}", percent(part, disk), size_text(part)) }
}

/// Mémoire vive ou disque, chiffres du PC à l'appui.
fn compare(ui: &mut egui::Ui, d: &Config, disk: u64) {
    let (size, ram) = (d.video_ring_bytes() as u64, win::total_memory());
    let of = |part, all| format!("{}, soit {}", percent(part, all), size_text(part));
    let wear = percent(d.video_bytes(3600) * HOURS_A_YEAR, SSD_LIFE);
    let rows = [
        ("Prend sur ta mémoire vive", of(AGENT, ram), of(size + AGENT, ram)),
        (&*format!("Prend sur ton disque {}", drive(&d.clips_dir)), of_disk(size, disk), "0 %".into()),
        ("Use ton SSD, par an", format!("{wear} au plus"), "0 %".into()),
        ("Garde au maximum", duration_long(Buffer::Disk.longest()), duration_long(Buffer::Memory.longest())),
    ]
    .map(|(a, b, c)| (a.to_string(), b, c));
    let line = |ui: &mut egui::Ui, s: &str, size: f32, col: Color32| ui.label(RichText::new(s).font(text(size)).color(col));
    line(ui, &format!("rec garde sans arrêt les {}, prêtes à devenir un clip.", last_words(d.duration_s)), 15.5, BONE);
    line(ui, "Ici, tu choisis seulement où elles attendent que tu appuies.", 15.5, BONE);
    line(ui, "Tes clips sont identiques, et vont au même endroit.", 15.5, BONE);
    ui.add_space(10.0);
    Grid::new("comparaison").num_columns(3).spacing(vec2(26.0, 9.0)).show(ui, |ui| {
        ui.label("");
        for (b, n) in [(Buffer::Disk, "Disque"), (Buffer::Memory, "Mémoire vive")] {
            ui.label(RichText::new(n).font(medium(16.0)).color(if d.buffer == b { GOLD } else { BONE }));
        }
        ui.end_row();
        for (a, b, c) in rows {
            line(ui, &a, 15.0, SOFT);
            line(ui, &b, 15.0, BONE);
            line(ui, &c, 15.0, BONE);
            ui.end_row();
        }
    });
    ui.add_space(8.0);
    line(ui, "ShadowPlay écrit toujours sur le disque. rec te laisse choisir, comme Medal.", 15.5, BONE);
    line(ui, "Dans le doute, garde Disque : c'est le plus léger pour ton PC.", 15.5, GOLD);
    line(ui, "Usure estimée pour un SSD de 1 To garanti 600 To, avec le PC allumé 4 h par jour.", 13.5, SOFT);
}

pub fn note(ui: &mut egui::Ui, s: impl Into<String>, col: Color32) {
    ui.label(RichText::new(s).font(text(15.0)).color(col));
}

/// Grande valeur, et ce qu'elle représente à côté.
fn value(ui: &mut egui::Ui, big: &str, rest: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let p = ui.painter();
    let b = p.text(r.left_bottom(), Align2::LEFT_BOTTOM, big, title(54.0), BONE);
    p.text(pos2(b.right() + 14.0, b.bottom() - 13.0), Align2::LEFT_BOTTOM, rest, text(16.5), SOFT);
}

/// Taille maximale d'un clip complet, image et son.
fn file_size(d: &Config) -> u64 {
    let tracks = d.desktop_audio as u64 + (d.mic == Mic::Separate || !d.desktop_audio && d.mic != Mic::Off) as u64;
    d.video_bytes(d.duration_s) + d.duration_s as u64 * tracks * AUDIO_BITRATE as u64 / 8
}

impl Ui {
    pub fn pages(&mut self, ui: &mut egui::Ui) {
        let items = PAGES.map(|name| Item { name, note: String::new(), color: GOLD, weight: 0.6 });
        if let Some(i) = constellation(ui, &items, self.page) {
            self.page = i;
            self.capture_key = None;
        }
    }

    pub fn settings(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().id_salt(self.page).auto_shrink(false).show(ui, |ui| {
            Frame::NONE.inner_margin(Margin { left: 26, right: 30, top: 0, bottom: 24 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                match self.page {
                    0 => self.page_clip(ui),
                    1 => self.page_image(ui),
                    SOUND => self.page_sound(ui),
                    KEYS => self.page_keys(ui),
                    _ => self.page_app(ui),
                }
            });
        });
    }

    fn page_clip(&mut self, ui: &mut egui::Ui) {
        let room = self.space(&self.draft.clips_dir.clone(), ui.ctx());
        let d = &mut self.draft;
        value(ui, &duration_long(d.duration_s), "dans chaque clip, juste avant ton appui");
        ui.add_space(6.0);
        let mut stops = vec![(10, "10 s"), (30, "30 s"), (60, "1 min"), (120, "2 min"), (300, "5 min"), (600, "10 min"), (1200, "20 min")];
        if d.buffer == Buffer::Disk {
            stops.extend([(1800, "30 min"), (3600, "1 h")]);
        }
        slider(ui, "duree", &mut d.duration_s, &stops, |v| {
            let step = if v < 120 { 5 } else if v < 600 { 15 } else { 60 };
            (v + step / 2) / step * step
        });
        note(ui, format!("Un clip pèse {} au plus.", size_text(file_size(d))), SOFT);

        let (free, disk) = room.flatten().unwrap_or_default();
        let (size, ram) = (d.video_ring_bytes() as u64, win::total_memory());
        head_help(ui, "Où garder ces minutes", |ui| compare(ui, d, disk));
        let on = drive(&d.clips_dir);
        note(ui, format!("rec garde sans arrêt les {}. Choisis où elles attendent :", last_words(d.duration_s)), SOFT);
        let cards = [
            (
                Buffer::Disk,
                "Disque",
                format!(
                    "Comme ShadowPlay, et Medal au choix\n+ Léger : {} de ta mémoire vive\n+ Garde jusqu'à 1 h\n– Écrit sans arrêt sur ton disque {on}",
                    up_to(AGENT, ram)
                ),
            ),
            (
                Buffer::Memory,
                "Mémoire vive",
                format!(
                    "Absent de ShadowPlay, au choix sur Medal\n+ N'écrit que tes clips sur ton disque\n– Prend {} de ta mémoire vive\n– Garde 20 min au plus",
                    up_to(size + AGENT, ram)
                ),
            ),
        ];
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let w = (ui.available_width().min(640.0) - 12.0) / 2.0;
            for (b, n, lines) in cards {
                if card(ui, n, &lines, w, d.buffer == b) {
                    d.buffer = b;
                    d.sanitize();
                }
            }
        });
        note(ui, "Tes clips sont identiques dans les deux cas.", SOFT);
        let hour = file_size(&Config { duration_s: 3600, ..d.clone() });
        match d.buffer {
            Buffer::Memory => {
                if size > ram / 4 {
                    note(ui, "C'est beaucoup : choisis Disque, ou réduis la durée si tes jeux manquent de mémoire.", EMBER);
                }
            }
            Buffer::Disk => {
                // Le tampon en place compte dans la place déjà prise, s'il est sur ce disque.
                let here = self.saved.buffer == Buffer::Disk && drive(&self.saved.clips_dir) == on;
                let held = if here { self.saved.video_ring_bytes() as u64 } else { 0 };
                if disk > 0 && free + held < size + (2 << 30) {
                    let now = if d.duration_s <= Buffer::Memory.longest() && size <= ram / 4 { " En attendant, rec se sert de la mémoire vive." } else { "" };
                    note(ui, format!("Il n'y a pas assez de place libre sur {on} : réduis la durée, ou change de dossier.{now}"), EMBER);
                }
            }
        }

        head(ui, "Enregistrer une partie entière");
        let part = if free > 0 { format!(", soit {} de la place libre sur {on}", percent(hour, free)) } else { String::new() };
        note(ui, format!("Une heure d'enregistrement pèse {} au plus{part}.", size_text(hour)), SOFT);
        if room == Some(None) {
            note(ui, "Le dossier des clips ne répond pas : rebranche son disque, ou change de dossier.", EMBER);
        }
    }

    fn page_keys(&mut self, ui: &mut egui::Ui) {
        ui.add_space(-12.0);
        head(ui, "Raccourcis");
        note(ui, "Au clavier ou avec les boutons de ta souris. Ils marchent aussi en jeu.", SOFT);
        for (a, name) in [
            (Action::Save, "Sauvegarder un clip"),
            (Action::Film, "Démarrer un enregistrement, puis l'arrêter"),
            (Action::Short, "Sauvegarder un clip court"),
            (Action::Pause, "Mettre les clips en pause, puis reprendre"),
            (Action::Open, "Ouvrir rec"),
        ] {
            self.shortcut(ui, a, name);
            if a == Action::Short && self.draft.short_hotkey.is_set() {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(NAMES_AT);
                    note(ui, "Durée du clip court", SOFT);
                    ui.add_space(4.0);
                    for s in [15, 30, 60] {
                        if choice(ui, &duration_long(s), self.draft.short_s == s) {
                            self.draft.short_s = s;
                        }
                    }
                });
            }
        }
        if Action::ALL.iter().any(|a| self.draft.key(*a).is_mouse()) {
            note(ui, "Un bouton de souris garde aussi son rôle habituel dans tes jeux et ton navigateur.", SOFT);
        }
    }

    /// Un raccourci et ce qu'il fait ; un clic permet de le changer.
    fn shortcut(&mut self, ui: &mut egui::Ui, a: Action, name: &str) {
        let waiting = self.capture_key.is_some_and(|c| c.0 == a);
        let key = self.draft.key(a);
        let keys = match key.is_set() {
            _ if waiting => "…".to_string(),
            true => hotkey_text(key),
            false => "Aucun".into(),
        };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(600.0), 64.0), Sense::click());
        let hot = resp.hovered() || waiting;
        let p = ui.painter();
        let idle = if key.is_set() { BONE } else { SOFT };
        let caps = keycaps(p, r.left_center() + vec2(1.0, 0.0), &keys, 20.0, if hot { GOLD } else { idle });
        let (t, col) = if waiting {
            ("Appuie sur ce que tu veux. Échap pour annuler.", GOLD)
        } else if self.refused(a) && key == self.saved.key(a) {
            ("Déjà pris ailleurs. Clique pour le changer.", EMBER)
        } else if key.is_set() {
            ("Clique pour le changer", SOFT)
        } else {
            ("Clique pour en choisir un", SOFT)
        };
        // Le raccourci principal se change, mais ne se retire pas.
        let removable = key.is_set() && !waiting && a != Action::Save;
        let x = (caps.right() + 20.0).max(r.left() + NAMES_AT);
        let end = r.right() - if removable { 66.0 } else { 0.0 };
        line(p, pos2(x, r.center().y - 11.0), Align2::LEFT_CENTER, name, medium(16.5), BONE, end - x);
        line(p, pos2(x, r.center().y + 11.0), Align2::LEFT_CENTER, t, text(14.5), col, end - x);
        if resp.has_focus() && !waiting {
            p.rect_stroke(caps.expand(5.0), 9.0, Stroke::new(1.5, BONE), StrokeKind::Outside);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !waiting {
            self.capture_key = Some((a, false));
        }
        if removable {
            let at = Rect::from_min_max(pos2(end, r.top()), r.max);
            ui.scope_builder(UiBuilder::new().max_rect(at).layout(Layout::right_to_left(Align::Center)).id_salt(a as u8), |ui| {
                if link(ui, "Retirer", 14.5, false).clicked() {
                    *self.draft.key_mut(a) = Hotkey::NONE;
                    self.capture_key = None;
                }
            });
        }
    }

    fn page_image(&mut self, ui: &mut egui::Ui) {
        // Un écran branché ou réglé autrement pendant que la page est ouverte.
        if self.screens_at.elapsed() > Duration::from_secs(3) {
            self.screens_at = Instant::now();
            let now = screens();
            if !now.is_empty() {
                self.monitors = now;
            }
        }
        let d = &mut self.draft;
        let current = self.monitors.iter().find(|m| m.name == d.monitor).or(self.monitors.iter().find(|m| m.primary));
        let size = current.map_or((1920, 1080), |m| (m.width, m.height));

        ui.add_space(-12.0);
        head(ui, "Écran enregistré");
        // Les écrans, à leur place réelle sur le bureau.
        let all = self.monitors.iter().fold(Rect::NOTHING, |r, m| r.union(m.area()));
        if all.is_positive() {
            let k = (420.0 / all.width()).min(104.0 / all.height());
            let (r, _) = ui.allocate_exact_size(all.size() * k, Sense::hover());
            for (i, m) in self.monitors.iter().enumerate() {
                let a = m.area().translate(-all.min.to_vec2());
                let a = Rect::from_min_max(r.min + a.min.to_vec2() * k, r.min + a.max.to_vec2() * k).shrink(3.0);
                let resp = ui.interact(a, Id::unique(("ecran", i)), Sense::click());
                let on = current.is_some_and(|c| c.name == m.name);
                let p = ui.painter();
                if on {
                    glow(p, a.center(), a.width() * 0.6, GOLD, 0.16);
                }
                p.rect_filled(a, 4.0, if on { RAISED } else { veil(if resp.hovered() { 24 } else { 10 }) });
                let edge = if on { GOLD } else { veil(if resp.hovered() || resp.has_focus() { 150 } else { 50 }) };
                p.rect_stroke(a, 4.0, Stroke::new(if on || resp.has_focus() { 1.5 } else { 1.0 }, edge), StrokeKind::Inside);
                p.text(a.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, i + 1, title(26.0), if on { GOLD } else { SOFT });
                let t = format!("{} × {}", m.width, m.height);
                p.text(a.center() + vec2(0.0, 17.0), Align2::CENTER_CENTER, t, text(13.5), SOFT);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    d.monitor = if m.primary { String::new() } else { m.name.clone() };
                }
            }
        } else {
            note(ui, "Aucun écran trouvé.", EMBER);
        }

        head(ui, "Qualité");
        let stops = [(2, "2 Mb/s"), (10, "Légère"), (20, "Élevée"), (35, "Très élevée"), (60, "Maximale"), (150, "150 Mb/s")];
        slider(ui, "qualite", &mut d.bitrate_mbps, &stops, |v| v);
        note(ui, format!("{} Mb/s, soit {} au plus pour un clip de {}.", d.bitrate_mbps, size_text(file_size(d)), duration_long(d.duration_s)), SOFT);

        head(ui, "Définition");
        ui.horizontal_wrapped(|ui| {
            for h in [0, 1440, 1080, 900, 720, 480] {
                if h < size.1 {
                    let (w, h2) = output_size(size.0, size.1, h, d.codec);
                    let t = match h {
                        0 if (w, h2) == (size.0 & !1, size.1 & !1) => format!("{w} × {h2}, comme l'écran"),
                        0 => format!("{w} × {h2}, le plus grand en H.264"),
                        _ => format!("{w} × {h2}"),
                    };
                    // Une définition plus haute que l'écran revient à celle de l'écran.
                    if choice(ui, &t, d.height == h || h == 0 && d.height >= size.1) {
                        d.height = h;
                    }
                }
            }
        });

        head(ui, "Images par seconde");
        ui.horizontal(|ui| {
            for f in [30, 60, 120, 144] {
                if choice(ui, &f.to_string(), d.fps == f) {
                    d.fps = f;
                }
            }
        });

        head(ui, "Format");
        ui.horizontal(|ui| {
            for (c, n) in [(Codec::H264, "H.264"), (Codec::Hevc, "HEVC"), (Codec::Av1, "AV1")] {
                if choice(ui, n, d.codec == c) {
                    d.codec = c;
                }
            }
        });
        let t = match d.codec {
            Codec::H264 => "Se lit partout : Windows, Discord, téléphone, logiciels de montage.",
            Codec::Hevc => "Plus beau à poids égal, mais Windows peut demander une extension pour le lire.",
            Codec::Av1 => "Le plus beau à poids égal. Il faut une carte récente (RTX 40, RX 7000, Intel Arc) et un lecteur récent.",
        };
        note(ui, t, SOFT);

        ui.add_space(18.0);
        switch(ui, &mut d.cursor, "Curseur de la souris", "On le voit dans les clips.");
    }

    fn page_sound(&mut self, ui: &mut egui::Ui) {
        ui.add_space(-12.0);
        head(ui, "Ta voix dans les clips");
        let d = &mut self.draft;
        ui.horizontal(|ui| {
            for (m, n) in [(Mic::Off, "Non"), (Mic::Mixed, "Oui"), (Mic::Separate, "Oui, sur une piste à part")] {
                if choice(ui, n, d.mic == m) {
                    d.mic = m;
                }
            }
        });
        let t = match d.mic {
            Mic::Off => "Ta voix n'est pas dans les clips.",
            Mic::Mixed => "Ta voix et le jeu ensemble : le clip se partage tel quel.",
            Mic::Separate => "Pratique au montage. La plupart des lecteurs ne jouent que la première piste, sans ta voix.",
        };
        note(ui, t, if d.mic == Mic::Off { GOLD } else { SOFT });
        head(ui, "Micro");
        self.listen(ui);

        let d = &mut self.draft;
        ui.add_space(22.0);
        switch(ui, &mut d.desktop_audio, "Son du PC", "Le jeu, Discord, la musique : tout ce que tu entends.");
        switch(ui, &mut d.sound, "Son de confirmation", "Une note dès que tu demandes un clip. Une autre, plus grave, s'il échoue.");
    }

    /// Le micro trouvé et son niveau en direct, pour voir qu'il capte.
    fn listen(&mut self, ui: &mut egui::Ui) {
        let (e, d) = (&mut self.ear, &mut self.draft);
        let t = Instant::now();
        if e.mic.as_ref().is_some_and(|m| !m.wants(&d.mic_id)) {
            (e.mic, e.retry) = (None, None);
        }
        if e.mic.is_none() && e.retry.is_none_or(|r| t >= r) {
            e.mic = MicMeter::open(&d.mic_id).ok();
            e.retry = Some(t + Duration::from_secs(2));
            e.heard = Some(t);
        }
        match e.mic.as_mut().map(|m| m.peak()) {
            Some(Ok(p)) => {
                // De -60 dB à 0 dB ; monte d'un coup, redescend doucement.
                let now = (1.0 + p.max(1e-6).log10() / 3.0).clamp(0.0, 1.0);
                e.level = now.max(e.level - ui.input(|i| i.stable_dt).min(0.1) * 0.9);
                if p > 0.0003 {
                    e.heard = Some(t);
                }
            }
            Some(Err(_)) => e.mic = None,
            None => e.level = 0.0,
        }
        ui.ctx().request_repaint_after(Duration::from_millis(if e.mic.is_some() { 40 } else { 500 }));

        let wide = ui.available_width().min(600.0);
        let Some(mic) = &e.mic else {
            let (r, _) = ui.allocate_exact_size(vec2(wide, 62.0), Sense::hover());
            let p = ui.painter();
            line(p, r.left_top() + vec2(0.0, 4.0), Align2::LEFT_TOP, "Aucun micro trouvé", medium(16.5), EMBER, r.width());
            line(p, r.left_top() + vec2(0.0, 28.0), Align2::LEFT_TOP, "Branche-le, ou choisis-le par défaut dans les réglages de son de Windows.", text(14.5), SOFT, r.width());
            return;
        };
        note(ui, "Périphérique d'entrée", SOFT);
        let usual = format!("Par défaut : {}", mic.usual);
        let lost = !mic.hears(&d.mic_id);
        let shown = if d.mic_id.is_empty() {
            usual.clone()
        } else if lost {
            format!("{}, absent", d.mic_name)
        } else {
            d.mic_name.clone()
        };
        let menu = dropdown(ui, "Périphérique d'entrée", &shown, wide.min(480.0));
        Popup::menu(&menu).width(menu.rect.width() - 12.0).show(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.spacing_mut().button_padding = vec2(10.0, 7.0);
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                let ink = |on| if on { GOLD } else { BONE };
                if ui.button(RichText::new(&usual).color(ink(d.mic_id.is_empty()))).clicked() {
                    (d.mic_id, d.mic_name) = Default::default();
                    ui.close();
                }
                let most = ui.ctx().content_rect().height() - 150.0;
                ScrollArea::vertical().max_height(most).show(ui, |ui| {
                    for i in &mic.all {
                        if !i.off.is_empty() {
                            ui.add_enabled(false, Button::new(RichText::new(format!("{}, {}", i.name, i.off)).color(SOFT)));
                        } else if ui.button(RichText::new(&i.name).color(ink(d.mic_id == i.id))).clicked() {
                            (d.mic_id, d.mic_name) = (i.id.clone(), i.name.clone());
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Ouvrir les réglages de son de Windows").clicked() {
                    library::open(Path::new("ms-settings:sound"));
                    ui.close();
                }
            });
        });
        if lost {
            note(ui, format!("{} n'est pas disponible : rec prend celui de Windows en attendant.", d.mic_name), EMBER);
        }
        let (r, _) = ui.allocate_exact_size(vec2(wide, 30.0), Sense::hover());
        let p = ui.painter();
        let y = r.center().y;
        let bar = Rect::from_min_max(pos2(r.left(), y - 2.0), pos2(r.left() + 320.0, y + 2.0));
        p.rect_filled(bar, 2.0, veil(36));
        p.rect_filled(Rect::from_min_size(bar.min, vec2(320.0 * e.level, 4.0)), 2.0, GOLD);
        let refused = mic.refused();
        let mute = refused || e.heard.is_some_and(|h| h.elapsed() > Duration::from_secs(4));
        let t = if refused { "Occupé, ou bloqué par Windows" } else if mute { "Rien reçu : est-il coupé sur le casque ?" } else { "Parle pour voir s'il t'entend" };
        line(p, pos2(bar.right() + 16.0, y), Align2::LEFT_CENTER, t, text(14.5), if mute { EMBER } else { SOFT }, r.right() - bar.right() - 16.0 + 60.0);
    }

    fn page_app(&mut self, ui: &mut egui::Ui) {
        let d = &mut self.draft;
        ui.add_space(14.0);
        switch(ui, &mut d.autostart, "Démarrer avec Windows", "rec tourne dès l'ouverture de la session, sans fenêtre.");

        head(ui, "Où vont les clips");
        ui.label(RichText::new(d.clips_dir.display().to_string()).font(medium(17.0)));
        note(ui, "Rangés tout seuls par jeu, puis par jour.", SOFT);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if button(ui, "Changer de dossier", Kind::Quiet, self.picking.is_none()).clicked() {
                let (tx, rx) = channel();
                let ctx = ui.ctx().clone();
                library::ask_folder(d.clips_dir.clone(), move |p| {
                    let _ = tx.send(p);
                    ctx.request_repaint();
                });
                self.picking = Some(rx);
            }
            if button(ui, "Ouvrir", Kind::Quiet, true).clicked() {
                let _ = std::fs::create_dir_all(&d.clips_dir);
                library::open(&d.clips_dir);
            }
        });
        self.shared_links(ui);
        self.upgrades(ui);
    }
}
