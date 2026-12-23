//! Réglages, une page par sujet.
use crate::look::*;
use crate::*;

/// Numéro de la page Son.
pub const SOUND: usize = 2;
const PAGES: [&str; 4] = ["Clip", "Image", "Son", "Application"];

fn head(ui: &mut egui::Ui, s: &str) {
    ui.add_space(26.0);
    ui.label(RichText::new(s).font(title(21.0)));
    ui.add_space(4.0);
}

fn note(ui: &mut egui::Ui, s: impl Into<String>, col: Color32) {
    ui.label(RichText::new(s).font(text(15.0)).color(col));
}

/// Grande valeur, et ce qu'elle représente à côté.
fn value(ui: &mut egui::Ui, big: &str, rest: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let p = ui.painter();
    let b = p.text(r.left_bottom(), Align2::LEFT_BOTTOM, big, title(54.0), BONE);
    p.text(pos2(b.right() + 14.0, b.bottom() - 13.0), Align2::LEFT_BOTTOM, rest, text(16.5), SOFT);
}

/// Taille d'un clip complet, image et son.
fn file_size(d: &Config) -> u64 {
    let tracks = d.desktop_audio as u64 + (d.mic == Mic::Separate || !d.desktop_audio && d.mic != Mic::Off) as u64;
    d.duration_s as u64 * (d.bitrate_mbps as u64 * 1_000_000 + tracks * AUDIO_BITRATE as u64) / 8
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
                    _ => self.page_app(ui),
                }
            });
        });
    }

    fn page_clip(&mut self, ui: &mut egui::Ui) {
        let d = &mut self.draft;
        value(ui, &duration_long(d.duration_s), "par clip : ce qui vient de se passer quand tu appuies");
        ui.add_space(6.0);
        let stops = [(10, "10 s"), (30, "30 s"), (60, "1 min"), (120, "2 min"), (300, "5 min"), (600, "10 min"), (1200, "20 min")];
        slider(ui, "duree", &mut d.duration_s, &stops, |v| {
            let step = if v < 120 { 5 } else if v < 600 { 15 } else { 60 };
            (v + step / 2) / step * step
        });
        let file = file_size(d);
        let ram = d.video_ring_bytes() as u64;
        note(ui, format!("Un clip pèse {} au plus. La mémoire vive en prend {} au plus.", size_text(file), size_text(ram)), SOFT);
        if ram > 4 << 30 {
            note(ui, "C'est beaucoup de mémoire vive : réduis la durée ou la qualité si tes jeux en manquent.", EMBER);
        }

        head(ui, "Raccourci");
        let waiting = self.capture_key.is_some();
        let keys = if waiting { "…".to_string() } else { hotkey_text(self.draft.hotkey) };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(600.0), 64.0), Sense::click());
        let hot = resp.hovered() || waiting;
        let p = ui.painter();
        let caps = keycaps(p, r.left_center() + vec2(1.0, 0.0), &keys, 20.0, if hot { GOLD } else { BONE });
        let (t, col) = if waiting {
            ("Appuie sur les touches que tu veux. Échap pour annuler.", GOLD)
        } else if self.status.is_some_and(|s| !s.hotkey_ok) && self.draft.hotkey == self.saved.hotkey {
            ("Déjà pris par un autre logiciel. Clique pour en choisir un autre.", EMBER)
        } else {
            ("Clique pour le changer", SOFT)
        };
        line(p, pos2(caps.right() + 20.0, r.center().y), Align2::LEFT_CENTER, t, text(15.5), col, r.right() - caps.right() - 20.0);
        if resp.has_focus() && !waiting {
            p.rect_stroke(caps.expand(5.0), 9.0, Stroke::new(1.5, BONE), StrokeKind::Outside);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !waiting {
            self.capture_key = Some(false);
        }
    }

    fn page_image(&mut self, ui: &mut egui::Ui) {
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
                    let (w, h2) = output_size(size.0, size.1, h);
                    let t = if h == 0 { format!("{w} × {h2}, comme l'écran") } else { format!("{w} × {h2}") };
                    if choice(ui, &t, d.height == h) {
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
            Codec::Av1 => "Le plus beau à poids égal. Il faut une RTX 40 ou plus, et un lecteur récent.",
        };
        note(ui, t, SOFT);

        ui.add_space(18.0);
        switch(ui, &mut d.cursor, "Curseur de la souris", "On le voit dans les clips.");
    }

    fn page_sound(&mut self, ui: &mut egui::Ui) {
        ui.add_space(-12.0);
        head(ui, "Micro");
        self.listen(ui);
        let d = &mut self.draft;
        ui.horizontal(|ui| {
            for (m, n) in [(Mic::Off, "Coupé"), (Mic::Mixed, "Mélangé au jeu"), (Mic::Separate, "Sur sa propre piste")] {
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

        ui.add_space(22.0);
        switch(ui, &mut d.desktop_audio, "Son du PC", "Le jeu, Discord, la musique : tout ce que tu entends.");
        switch(ui, &mut d.sound, "Son de confirmation", "Une note quand un clip est bien gardé.");
    }

    /// Le micro trouvé et son niveau en direct, pour voir qu'il capte.
    fn listen(&mut self, ui: &mut egui::Ui) {
        let e = &mut self.ear;
        let t = Instant::now();
        if e.mic.is_none() && e.retry.is_none_or(|r| t >= r) {
            e.mic = MicMeter::open().ok();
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

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(600.0), 62.0), Sense::hover());
        let p = ui.painter();
        let Some(mic) = &e.mic else {
            line(p, r.left_top() + vec2(0.0, 4.0), Align2::LEFT_TOP, "Aucun micro trouvé", medium(16.5), EMBER, r.width());
            line(p, r.left_top() + vec2(0.0, 28.0), Align2::LEFT_TOP, "Branche-le, ou choisis-le par défaut dans les réglages de son de Windows.", text(14.5), SOFT, r.width());
            return;
        };
        line(p, r.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, &mic.name, medium(16.5), BONE, r.width());
        let y = r.top() + 34.0;
        let bar = Rect::from_min_max(pos2(r.left(), y - 2.0), pos2(r.left() + 320.0, y + 2.0));
        p.rect_filled(bar, 2.0, veil(36));
        p.rect_filled(Rect::from_min_size(bar.min, vec2(320.0 * e.level, 4.0)), 2.0, GOLD);
        let mute = e.heard.is_some_and(|h| h.elapsed() > Duration::from_secs(4));
        let t = if mute { "Rien reçu : vérifie qu'il n'est pas coupé sur le casque" } else { "Parle pour voir s'il t'entend" };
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
    }
}
