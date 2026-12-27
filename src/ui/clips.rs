//! Bibliothèque : le dernier clip en grand, les autres rangés par jour.
use super::look::*;
use super::share::Place;
use super::*;

const LEFT: f32 = 26.0;
const GAP: f32 = 16.0;
/// Hauteur du texte sous une miniature.
const UNDER: f32 = 46.0;

impl Ui {
    /// Colonne des jeux. La première étoile réunit tous les clips.
    pub fn games(&mut self, ui: &mut egui::Ui) {
        let room = self.space(&self.saved.clips_dir.clone(), ui.ctx());
        let mut games: BTreeMap<&str, (usize, &Clip)> = BTreeMap::new();
        for c in self.clips.iter() {
            games.entry(&c.game).or_insert((0, c)).0 += 1;
        }
        if self.game.as_ref().is_some_and(|g| !games.contains_key(g.as_str())) {
            self.game = None;
        }
        // Le jeu joué en dernier passe en premier.
        let mut games: Vec<_> = games.into_iter().collect();
        games.sort_by(|a, b| b.1 .1.modified.cmp(&a.1 .1.modified));
        let most = games.iter().map(|g| g.1 .0).max().unwrap_or(1) as f32;
        let count = |n: usize| format!("{n} clip{}", if n > 1 { "s" } else { "" });

        let total: u64 = self.clips.iter().map(|c| c.size).sum();
        let mut open = false;
        Panel::bottom("espace").frame(Frame::NONE.inner_margin(Margin { left: 26, right: 8, top: 10, bottom: 18 })).show_separator_line(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            if total > 0 {
                ui.label(RichText::new(format!("{} de clips", size_text(total))).font(text(14.0)).color(SOFT));
            }
            let (t, col) = match room {
                Some(Some((free, _))) => (format!("{} libres", size_text(free)), SOFT),
                Some(None) => ("Disque absent".into(), EMBER),
                None => (" ".into(), SOFT),
            };
            ui.label(RichText::new(t).font(text(14.0)).color(col));
            ui.add_space(4.0);
            open = link(ui, "Ouvrir le dossier", 14.5, false).clicked();
        });
        if open {
            let _ = std::fs::create_dir_all(&self.saved.clips_dir);
            library::open(&self.saved.clips_dir);
        }

        let mut items = vec![Item { name: "Tous les jeux", note: if self.clips.is_empty() { String::new() } else { count(self.clips.len()) }, color: BONE, weight: 0.8 }];
        for (g, (n, last)) in &games {
            items.push(Item { name: g, note: count(*n), color: self.tint_of(last), weight: (*n as f32 / most).sqrt() });
        }
        let selected = self.game.as_ref().and_then(|g| games.iter().position(|x| x.0 == g)).map_or(0, |i| i + 1);
        let picked = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| constellation(ui, &items, selected)).inner;
        if let Some(i) = picked {
            let g = i.checked_sub(1).map(|i| games[i].0.to_string());
            self.game = g;
            self.to_top = true;
        }
    }

    /// Couleur d'un jeu : celle de l'image de son dernier clip.
    pub fn tint_of(&self, c: &Clip) -> Color32 {
        self.thumbs.get(&c.path).and_then(|t| t.image.as_ref()).map_or(SOFT, |t| t.1)
    }

    pub fn shown(&self) -> impl Iterator<Item = &Clip> {
        self.clips.iter().filter(|c| self.game.as_ref().is_none_or(|g| *g == c.game))
    }

    fn want(&mut self, path: &Path, big: bool) {
        let map = if big { &mut self.posters } else { &mut self.thumbs };
        if let Some(t) = map.get_mut(path) {
            t.seen = Instant::now();
        } else {
            // Une image vide sert de marque d'attente : une seule demande par clip.
            map.insert(path.to_path_buf(), Picture { image: None, seen: Instant::now() });
            let _ = self.jobs.send(Job::Thumb(path.to_path_buf(), big));
        }
    }

    /// Place libre et taille du disque de `dir`, relues à part toutes les 3 s : un disque
    /// endormi ou un réseau coupé figerait la fenêtre. Rien avant la première réponse.
    pub fn space(&mut self, dir: &Path, ctx: &Context) -> Option<Room> {
        let s = self.spaces.entry(dir.to_path_buf()).or_default();
        if !s.asked && s.at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            s.asked = true;
            let _ = self.jobs.send(Job::Space(dir.to_path_buf(), s.room));
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        s.room
    }

    pub fn library(&mut self, ui: &mut egui::Ui) {
        self.menu_open = Popup::is_any_open(ui.ctx());
        let clips = self.clips.clone();
        let shown: Vec<&Clip> = clips.iter().filter(|c| self.game.as_ref().is_none_or(|g| *g == c.game)).collect();
        // La couleur de chaque jeu vient de son clip le plus récent.
        let mut seen = std::collections::HashSet::new();
        clips.iter().filter(|c| seen.insert(&c.game)).for_each(|c| self.want(&c.path, false));

        let Some(first) = shown.first() else {
            self.empty(ui);
            return;
        };
        let today = win::local_time().date();
        let view = ui.available_height();
        let mut area = ScrollArea::vertical().auto_shrink(false);
        if std::mem::take(&mut self.to_top) {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let full = ui.available_width();
            self.hero(ui, first, &today, (view * 0.44).clamp(230.0, 380.0));
            let width = full - LEFT - 30.0;
            let cols = ((width + GAP) / if width > 1200.0 { 290.0 } else { 232.0 }).floor().max(1.0);
            let w = ((width - GAP * (cols - 1.0)) / cols).floor();
            let tall = (w * 9.0 / 16.0).round() + UNDER;
            let view = ui.clip_rect().expand2(vec2(0.0, tall));
            for day in shown[1..].chunk_by(|a, b| a.date == b.date) {
                let (r, _) = ui.allocate_exact_size(vec2(full, 48.0), Sense::hover());
                ui.painter().text(r.left_top() + vec2(LEFT, 12.0), Align2::LEFT_TOP, date_label(&day[0].date, &today), title(20.0), BONE);
                for row in day.chunks(cols as usize) {
                    // Rangée loin de l'écran : sa place suffit.
                    let y = ui.cursor().top();
                    if y > view.bottom() || y + tall < view.top() {
                        ui.allocate_space(vec2(full, tall));
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(LEFT);
                        for (i, c) in row.iter().enumerate() {
                            if i > 0 {
                                ui.add_space(GAP);
                            }
                            self.card(ui, c, w);
                        }
                    });
                }
                ui.add_space(8.0);
            }
            ui.add_space(20.0);
        });
        // Les images des clips passés depuis longtemps rendent leur mémoire vidéo.
        if self.thumbs.len() > 200 {
            self.thumbs.retain(|_, t| t.seen.elapsed() < Duration::from_secs(10));
        }
    }

    fn empty(&mut self, ui: &mut egui::Ui) {
        let r = ui.available_rect_before_wrap();
        let c = r.center() - vec2(0.0, 40.0);
        let p = ui.painter();
        if !self.loaded {
            if self.away {
                p.text(c, Align2::CENTER_CENTER, "Le dossier des clips ne répond pas", title(28.0), BONE);
                let t = format!("{}\nRebranche son disque : tes clips reviendront tout seuls.", self.saved.clips_dir.display());
                let g = p.layout_job({
                    let mut j = text::LayoutJob::simple(t, text(16.5), SOFT, 520.0);
                    j.halign = Align::Center;
                    j
                });
                p.galley(c + vec2(0.0, 34.0), g, SOFT);
            }
            return;
        }
        star(p, c - vec2(0.0, 74.0), 20.0, GOLD, 0.7);
        let paused = self.status.is_some_and(|s| s.paused && s.film_s.is_none());
        if self.stopped() || paused {
            let (t, b) = if paused { ("Les clips sont en pause", "Reprendre les clips") } else { ("Les clips sont désactivés", "Activer les clips") };
            p.text(c, Align2::CENTER_CENTER, t, title(32.0), BONE);
            let why = format!("Une fois activés, rec garde tes {} en continu.", last_words(self.saved.duration_s));
            p.text(c + vec2(0.0, 45.0), Align2::CENTER_CENTER, why, text(16.5), SOFT);
            p.text(c + vec2(0.0, 65.0), Align2::CENTER_CENTER, "Un appui sur ton raccourci en fait un clip.", text(16.5), SOFT);
            let r = Rect::from_center_size(c + vec2(0.0, 116.0), vec2(200.0, 38.0));
            let b = ui.scope_builder(UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Center)), |ui| button(ui, b, Kind::Gold, true));
            if b.inner.clicked() {
                self.wake();
            }
            return;
        }
        p.text(c, Align2::CENTER_CENTER, "Aucun clip pour l'instant", title(32.0), BONE);
        let taken = self.refused(Action::Save);
        let t = if taken {
            "Un autre logiciel utilise déjà ton raccourci :\nchoisis-en un autre dans Réglages, Raccourcis.".into()
        } else {
            format!("En jeu, appuie sur ce raccourci :\nles {} arrivent ici, rangées par jeu et par jour.", last_words(self.saved.duration_s))
        };
        let g = p.layout_job({
            let mut j = text::LayoutJob::simple(t, text(16.5), SOFT, 520.0);
            j.halign = Align::Center;
            j
        });
        p.galley(c + vec2(0.0, 34.0), g, SOFT);
        if taken {
            return;
        }
        let keys = hotkey_text(self.saved.hotkey);
        let ghost = keycaps(&p.with_clip_rect(Rect::NOTHING), Pos2::ZERO, &keys, 17.0, BONE);
        keycaps(p, c + vec2(-ghost.width() / 2.0, 122.0), &keys, 17.0, BONE);
    }

    fn hero(&mut self, ui: &mut egui::Ui, c: &Clip, today: &str, h: f32) {
        self.want(&c.path, true);
        self.want(&c.path, false);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        if !ui.is_rect_visible(r) {
            return;
        }
        let iw = ((h + HEAD) * 16.0 / 9.0 * 1.06).min(r.width());
        let img = Rect::from_min_max(pos2(r.right() - iw, r.top()), r.max);
        let resp = ui.interact(img, Id::unique("affiche"), Sense::click());
        let small = self.thumbs.get(&c.path).and_then(|t| t.image.as_ref()).map(|t| &t.0);
        let tex = self.posters.get(&c.path).and_then(|t| t.image.as_ref()).map(|t| &t.0).or(small);
        if let Some(t) = tex {
            // Elle monte jusque sous la barre du haut, dessinée après.
            let sky = Rect::from_min_max(img.min - vec2(0.0, HEAD), img.max);
            let mut p = ui.painter().clone();
            p.set_clip_rect(ui.clip_rect().union(sky.intersect(ui.ctx().content_rect())));
            // L'image sort de la nuit : elle se perd à gauche et en bas.
            let soft = |a: f32, b: f32, x: f32| {
                let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            // Même un clip très clair ne doit pas gêner la lecture du titre.
            let ink = ((r.left() + LEFT + 330.0 - sky.left()) / sky.width()).clamp(0.0, 0.62);
            picture(&p, sky, t, |u, v| soft(ink * 0.45, ink * 0.8 + 0.42, u) * soft(1.0, 0.68, v) * (0.35 + 0.65 * soft(0.0, 0.26, v)));
        }
        let p = ui.painter();
        let k = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
        if k > 0.0 {
            let at = img.center() + vec2(img.width() * 0.14, -10.0);
            p.circle_filled(at, 34.0, Color32::from_black_alpha((150.0 * k) as u8));
            p.circle_stroke(at, 34.0, Stroke::new(1.5, BONE.gamma_multiply(k)));
            play(p, at, 20.0, BONE.gamma_multiply(k));
        }
        focus(p, &resp, img.shrink(8.0), 4.0);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !self.menu_open {
            self.play(&c.path);
        }

        let x = r.left() + LEFT;
        let base = r.bottom() - 28.0;
        let max = (r.width() * 0.56).max(300.0);
        let mut when = date_label(&c.date, today);
        if !c.time.is_empty() {
            when += &format!(" à {}", c.time.replace(':', " h "));
        }
        let p = ui.painter();
        let font = title(46.0);
        let name = p.layout(c.game.clone(), font, BONE, max);
        let lines = name.rows.len().min(2) as f32;
        let mut job = text::LayoutJob::simple(c.game.clone(), title(if lines > 1.0 { 38.0 } else { 46.0 }), BONE, max);
        job.wrap.max_rows = 2;
        let name = p.layout_job(job);
        let top = base - 38.0 - 54.0 - name.size().y;
        p.galley(pos2(x, top), name.clone(), BONE);
        let mut info = when;
        if let Some(d) = c.duration {
            info += &format!(",  {}", duration_long(d.round() as u32));
        }
        info += &format!(",  {}", size_text(c.size));
        p.text(pos2(x + 1.0, top + name.size().y + 10.0), Align2::LEFT_TOP, info, text(16.0), lerp_color(SOFT, BONE, 0.45));

        let bar = Rect::from_min_size(pos2(x, base - 38.0), vec2(max, 38.0));
        // Un enfant à part : la suite se place sous l'image, pas sous les boutons. Il porte le
        // nom du clip : un menu ouvert ne doit jamais passer à celui qui prend sa place.
        let ui = &mut ui.new_child(UiBuilder::new().id_salt(&c.path).max_rect(bar).layout(Layout::left_to_right(Align::Center)));
        ui.spacing_mut().item_spacing.x = 10.0;
        if button(ui, "Regarder", Kind::Gold, true).clicked() {
            self.play(&c.path);
        }
        let ctx = ui.ctx().clone();
        match self.shares.place(&c.path) {
            Place::Here => {
                if button(ui, "Partager", Kind::Quiet, true).clicked() {
                    self.share(&ctx, c);
                }
            }
            Place::Leaving => {
                if button(ui, "Annuler l'envoi", Kind::Quiet, true).clicked() {
                    self.stop_sharing();
                }
            }
            Place::Online => {
                if button(ui, "Copier le lien", Kind::Quiet, true).clicked() {
                    if let Some(l) = self.shares.of(&c.path).cloned() {
                        self.copy_link(&l);
                    }
                }
            }
        }
        if button(ui, "Couper", Kind::Quiet, true).clicked() {
            self.cut(c);
        }
        // Fenêtre étroite : il reste dans le menu.
        if r.width() > 700.0 && button(ui, "Afficher dans le dossier", Kind::Quiet, true).clicked() {
            let _ = library::reveal(&c.path);
        }
        let more = round(ui, 38.0, dots);
        Popup::menu(&more).show(|ui| self.menu(ui, c));
    }

    fn card(&mut self, ui: &mut egui::Ui, c: &Clip, w: f32) {
        let ih = (w * 9.0 / 16.0).round();
        let (_, r) = ui.allocate_space(vec2(w, ih + UNDER));
        // Repéré par son fichier et non par sa place : quand un nouveau clip décale la grille,
        // un menu ouvert reste sur le bon.
        let resp = ui.interact(r, Id::unique(("clip", &c.path)), Sense::click());
        if resp.gained_focus() {
            resp.scroll_to_me(None);
        }
        if !ui.is_rect_visible(r) {
            return;
        }
        self.want(&c.path, false);
        let img = Rect::from_min_size(r.min, vec2(w, ih));
        let more_at = Rect::from_center_size(img.right_top() + vec2(-22.0, 22.0), Vec2::splat(28.0));
        let more = ui.interact(more_at, resp.id.with("plus"), Sense::click());
        let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&more));
        let k = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || more.hovered() || open, 0.13);
        let p = ui.painter();
        p.rect_filled(img, 3.0, RAISED);
        match self.thumbs.get(&c.path) {
            Some(Picture { image: Some(t), .. }) => thumb(p, img, &t.0),
            _ => play(p, img.center(), 18.0, veil(40)),
        }
        p.rect_stroke(img, 3.0, Stroke::new(1.0, veil(22 + (170.0 * k) as u8)), StrokeKind::Inside);
        if let Some(d) = c.duration {
            let g = p.layout_no_wrap(duration_text(d), medium(13.0), BONE);
            let b = Rect::from_min_size(img.max - g.size() - vec2(18.0, 13.0), g.size() + vec2(10.0, 5.0));
            p.rect_filled(b, 3.0, Color32::from_black_alpha(185));
            p.galley(b.min + vec2(5.0, 2.5), g, BONE);
        }
        if k > 0.0 {
            p.circle_filled(img.center(), 21.0, Color32::from_black_alpha((165.0 * k) as u8));
            play(p, img.center(), 13.0, BONE.gamma_multiply(k));
        }
        // Toujours là, plus discret sans la souris : partager et couper passent par ce menu.
        let hot = if more.hovered() || open { 235.0 } else { 165.0 };
        p.circle_filled(more_at.center(), 14.0, Color32::from_black_alpha((hot * (0.6 + 0.4 * k)) as u8));
        dots(p, more_at.center(), BONE.gamma_multiply(0.7 + 0.3 * k));
        let mark = match self.shares.place(&c.path) {
            Place::Here => "",
            Place::Leaving => "Envoi…",
            Place::Online => "En ligne",
        };
        if !mark.is_empty() {
            let g = p.layout_no_wrap(mark.into(), medium(13.0), GOLD);
            let b = Rect::from_min_size(pos2(img.left() + 8.0, img.bottom() - g.size().y - 13.0), g.size() + vec2(10.0, 5.0));
            p.rect_filled(b, 3.0, Color32::from_black_alpha(185));
            p.galley(b.min + vec2(5.0, 2.5), g, GOLD);
        }
        if resp.has_focus() {
            p.rect_stroke(img.expand(3.0), 5.0, Stroke::new(1.5, BONE), StrokeKind::Outside);
        }
        // Dans la vue d'un seul jeu, répéter son nom n'apprend rien.
        let y = img.bottom() + 8.0;
        let time = c.time.replace(':', " h ");
        let size = p.text(pos2(r.right(), y + 1.0), Align2::RIGHT_TOP, size_text(c.size), text(14.0), SOFT);
        let time_font = if self.game.is_some() { medium(15.5) } else { text(14.0) };
        if self.game.is_some() {
            p.text(pos2(r.left(), y), Align2::LEFT_TOP, time, time_font, BONE);
        } else {
            let t = p.layout_no_wrap(time, time_font, SOFT);
            let max = size.left() - r.left() - t.size().x - 22.0;
            let n = line(p, pos2(r.left(), y), Align2::LEFT_TOP, &c.game, medium(15.5), BONE, max);
            p.galley(pos2(n.right() + 8.0, y + 1.0), t, SOFT);
        }

        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && !self.menu_open {
            self.play(&c.path);
        }
        Popup::menu(&more).show(|ui| self.menu(ui, c));
        resp.context_menu(|ui| self.menu(ui, c));
    }

    fn play(&mut self, p: &Path) {
        if self.played.as_ref().is_some_and(|(last, t)| last == p && t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        if !library::open(p) {
            self.say("Impossible d'ouvrir ce clip");
        }
        // Après l'ouverture, qui peut elle-même prendre plus longtemps qu'un double-clic.
        self.played = Some((p.to_path_buf(), Instant::now()));
    }

    fn menu(&mut self, ui: &mut egui::Ui, c: &Clip) {
        ui.set_min_width(200.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.spacing_mut().button_padding = vec2(10.0, 7.0);
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            if ui.button("Regarder").clicked() {
                self.play(&c.path);
                ui.close();
            }
            if ui.button("Afficher dans le dossier").clicked() {
                let _ = library::reveal(&c.path);
                ui.close();
            }
            if ui.button("Copier le chemin").clicked() {
                self.copy(&c.path.display().to_string(), "Chemin copié");
                ui.close();
            }
            ui.separator();
            if ui.button("Couper").clicked() {
                self.cut(c);
                ui.close();
            }
            let ctx = ui.ctx().clone();
            match self.shares.place(&c.path) {
                Place::Here => {
                    if ui.button("Partager par un lien").clicked() {
                        self.share(&ctx, c);
                        ui.close();
                    }
                }
                Place::Leaving => {
                    if ui.button("Annuler l'envoi").clicked() {
                        self.stop_sharing();
                        ui.close();
                    }
                }
                Place::Online => {
                    if let Some(l) = self.shares.of(&c.path).cloned() {
                        if ui.button("Copier le lien").clicked() {
                            self.copy_link(&l);
                            ui.close();
                        }
                        if ui.button("Supprimer le lien").clicked() {
                            self.ask_unshare(&l);
                            ui.close();
                        }
                    }
                }
            }
            ui.separator();
            if ui.button(RichText::new("Mettre à la corbeille").color(EMBER)).clicked() {
                match library::recycle(&c.path) {
                    Some(true) => {
                        Arc::make_mut(&mut self.clips).retain(|x| x.path != c.path);
                        // Une lecture du dossier commencée avant le ferait réapparaître.
                        self.outdated = self.scanning;
                        self.next_scan = Instant::now();
                        if self.shares.place(&c.path) == Place::Leaving {
                            self.stop_sharing();
                        }
                        self.say(match self.shares.of(&c.path) {
                            Some(_) => "Clip mis à la corbeille. Son lien marche encore : voir Réglages, Application.",
                            None => "Clip mis à la corbeille",
                        });
                    }
                    Some(false) if library::too_deep(&c.path) => {
                        self.say("Son dossier a un nom trop long pour la corbeille : efface-le depuis l'Explorateur");
                    }
                    Some(false) => self.say("Suppression impossible : le clip est peut-être en cours de lecture"),
                    // Refusé à la question de Windows : rien à ajouter.
                    None => {}
                }
                ui.close();
            }
        });
    }
}

fn dots(p: &Painter, c: Pos2, col: Color32) {
    for dx in [-5.0, 0.0, 5.0] {
        p.circle_filled(c + vec2(dx, 0.0), 1.6, col);
    }
}
