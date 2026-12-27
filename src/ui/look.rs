//! Tout ce qui se dessine : couleurs, polices, étoiles, fil et commandes.
use eframe::egui::{self, *};
use std::f32::consts::TAU;

pub const NIGHT: Color32 = Color32::from_rgb(7, 6, 10);
pub const RAISED: Color32 = Color32::from_rgb(18, 15, 24);
pub const BONE: Color32 = Color32::from_rgb(236, 230, 218);
pub const SOFT: Color32 = Color32::from_rgb(164, 158, 174);
pub const GOLD: Color32 = Color32::from_rgb(243, 210, 122);
pub const EMBER: Color32 = Color32::from_rgb(240, 98, 70);

pub fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("titre".into()))
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("demi".into()))
}
pub fn text(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn veil(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(236, 230, 218, alpha)
}
fn alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}
/// Lumière qui s'ajoute à ce qu'il y a dessous.
fn light(c: Color32, k: f32) -> Color32 {
    let m = |v: u8| (v as f32 * k.clamp(0.0, 1.0)) as u8;
    Color32::from_rgba_premultiplied(m(c.r()), m(c.g()), m(c.b()), 0)
}

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::empty();
    // Pour les noms de jeux en grec ou en cyrillique, que les autres n'ont pas.
    let spare = &include_bytes!("../../assets/fonts/Ubuntu-Light.ttf")[..];
    f.font_data.insert("secours".into(), FontData::from_static(spare).into());
    for (family, name, bytes) in [
        (FontFamily::Proportional, "texte", &include_bytes!("../../assets/fonts/Barlow-Regular.ttf")[..]),
        (FontFamily::Name("demi".into()), "demi", &include_bytes!("../../assets/fonts/Barlow-Medium.ttf")[..]),
        (FontFamily::Name("titre".into()), "titre", &include_bytes!("../../assets/fonts/AveriaSerifLibre-Regular.ttf")[..]),
    ] {
        f.font_data.insert(name.into(), FontData::from_static(bytes).into());
        f.families.insert(family, vec![name.into(), "secours".into()]);
    }
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = vec2(10.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.menu_margin = Margin::same(6);
        for (_, f) in s.text_styles.iter_mut() {
            *f = text(15.5);
        }
        let v = &mut s.visuals;
        v.panel_fill = NIGHT;
        v.window_fill = RAISED;
        v.window_stroke = Stroke::new(1.0, veil(34));
        v.menu_corner_radius = CornerRadius::same(5);
        v.override_text_color = Some(BONE);
        let w = &mut v.widgets;
        for (st, fill) in [
            (&mut w.noninteractive, Color32::TRANSPARENT),
            (&mut w.inactive, Color32::TRANSPARENT),
            (&mut w.hovered, veil(20)),
            (&mut w.active, veil(34)),
            (&mut w.open, veil(20)),
        ] {
            st.bg_fill = fill;
            st.weak_bg_fill = fill;
            st.bg_stroke = Stroke::NONE;
            st.expansion = 0.0;
            st.corner_radius = CornerRadius::same(4);
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, veil(26));
        w.inactive.bg_fill = veil(60);
        w.hovered.bg_fill = veil(110);
    });
}

/// Grain de pellicule, à répéter sur toute la fenêtre.
pub fn grain(ctx: &Context) -> TextureHandle {
    let mut s = 0x2545_F491u32;
    let px = (0..192 * 192)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            veil((s % 7) as u8)
        })
        .collect();
    ctx.load_texture("grain", ColorImage::new([192, 192], px), TextureOptions::NEAREST_REPEAT)
}

/// Le ciel : une lueur de la couleur du jeu, de la poussière d'étoiles, du grain.
pub fn sky(p: &Painter, r: Rect, tint: Color32, grain: &TextureHandle) {
    p.rect_filled(r, 0.0, NIGHT);
    glow(p, r.right_top() + vec2(-r.width() * 0.22, 40.0), r.width() * 0.62, tint, 0.10);
    glow(p, r.left_bottom() + vec2(60.0, 40.0), r.width() * 0.4, Color32::from_rgb(92, 74, 160), 0.10);
    let mut s = 0x9E37_79B9u32;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        (s & 0xFFFF) as f32 / 65535.0
    };
    for _ in 0..150 {
        let (x, y, k) = (next(), next(), next());
        let at = r.min + vec2(x * 2000.0, y * 1300.0);
        if r.contains(at) {
            p.rect_filled(Rect::from_min_size(at.round(), Vec2::splat(1.0)), 0.0, veil((14.0 + k * k * 120.0) as u8));
        }
    }
    let uv = Rect::from_min_size(Pos2::ZERO, r.size() / 192.0 * p.ctx().pixels_per_point());
    p.image(grain.id(), r, uv, Color32::WHITE);
}

pub fn glow(p: &Painter, c: Pos2, radius: f32, col: Color32, k: f32) {
    // Trois anneaux suffisent pour une retombée douce.
    const N: u32 = 40;
    let mut m = Mesh::default();
    m.colored_vertex(c, light(col, k));
    for (d, f) in [(0.28, 0.52), (0.6, 0.14), (1.0, 0.0)] {
        for i in 0..N {
            m.colored_vertex(c + Vec2::angled(i as f32 / N as f32 * TAU) * radius * d, light(col, k * f));
        }
    }
    for i in 0..N {
        let j = (i + 1) % N;
        m.add_triangle(0, 1 + i, 1 + j);
        for ring in 0..2 {
            let (a, b) = (1 + ring * N, 1 + (ring + 1) * N);
            m.add_triangle(a + i, b + i, b + j);
            m.add_triangle(a + i, b + j, a + j);
        }
    }
    p.add(m);
}

/// Étoile à quatre branches. `k` : son éclat, de 0 à 1.
pub fn star(p: &Painter, c: Pos2, size: f32, col: Color32, k: f32) {
    glow(p, c, size * (1.2 + 2.2 * k), col, 0.2 + 0.4 * k);
    let mut m = Mesh::default();
    for i in 0..4 {
        let d = Vec2::angled(i as f32 * TAU / 4.0);
        let len = size * (0.7 + 2.0 * k) * if i % 2 == 1 { 1.35 } else { 1.0 };
        let n = m.vertices.len() as u32;
        m.colored_vertex(c + d.rot90() * size * 0.13, light(col, 0.9));
        m.colored_vertex(c - d.rot90() * size * 0.13, light(col, 0.9));
        m.colored_vertex(c + d * len, light(col, 0.0));
        m.add_triangle(n, n + 1, n + 2);
    }
    p.add(m);
    p.circle_filled(c, size * 0.24, lerp_color(col, Color32::WHITE, 0.55 + 0.4 * k));
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Une ligne tronquée proprement si elle dépasse.
pub fn line(p: &Painter, at: Pos2, align: Align2, s: &str, font: FontId, col: Color32, max: f32) -> Rect {
    let mut j = text::LayoutJob::simple_singleline(s.into(), font, col);
    j.wrap = text::TextWrapping::truncate_at_width(max);
    let g = p.layout_job(j);
    let r = align.anchor_size(at, g.size());
    p.galley(r.min, g, col);
    r
}

pub fn focus(p: &Painter, resp: &Response, r: Rect, radius: f32) {
    if resp.has_focus() {
        p.rect_stroke(r.expand(3.0), radius + 3.0, Stroke::new(1.5, BONE), StrokeKind::Outside);
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Gold,
    Quiet,
    Ember,
}

pub fn button(ui: &mut egui::Ui, s: &str, kind: Kind, on: bool) -> Response {
    action(ui, s, "", kind, on)
}

/// Bouton qui porte son raccourci clavier sous son nom.
pub fn action(ui: &mut egui::Ui, s: &str, keys: &str, kind: Kind, on: bool) -> Response {
    let g = ui.painter().layout_no_wrap(s.into(), medium(15.5), Color32::PLACEHOLDER);
    let k = ui.painter().layout_no_wrap(keys.into(), medium(13.0), Color32::PLACEHOLDER);
    let (tall, up) = if keys.is_empty() { (38.0, 0.0) } else { (52.0, 9.0) };
    let round = tall / 2.0;
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x.max(k.size().x) + 36.0, tall), if on { Sense::click() } else { Sense::hover() });
    let h = ui.ctx().animate_bool_with_time(resp.id, on && resp.hovered(), 0.12);
    let p = ui.painter();
    let ink = match (kind, on) {
        (Kind::Gold, true) => {
            glow(p, r.center(), r.width() * 0.75, GOLD, 0.10 + 0.14 * h);
            p.rect_filled(r, round, lerp_color(GOLD, Color32::WHITE, 0.28 * h));
            Color32::from_rgb(34, 24, 8)
        }
        (Kind::Ember, true) => {
            glow(p, r.center(), r.width() * 0.75, EMBER, 0.12 + 0.14 * h);
            p.rect_filled(r, round, lerp_color(EMBER, Color32::WHITE, 0.2 * h));
            Color32::from_rgb(30, 8, 4)
        }
        (_, on) => {
            p.rect_filled(r, round, veil((26.0 * h) as u8));
            p.rect_stroke(r, round, Stroke::new(1.0, veil(if on { 80 } else { 34 })), StrokeKind::Inside);
            if on { BONE } else { alpha(SOFT, 0.6) }
        }
    };
    p.galley_with_override_text_color(r.center() - vec2(0.0, up) - g.size() / 2.0, g, ink);
    p.galley_with_override_text_color(r.center() + vec2(0.0, 11.0) - k.size() / 2.0, k, alpha(ink, 0.8));
    focus(p, &resp, r, round);
    if on { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

/// Texte souligné, pour les actions secondaires et les onglets.
pub fn link(ui: &mut egui::Ui, s: &str, size: f32, on: bool) -> Response {
    let g = ui.painter().layout_no_wrap(s.into(), text(size), Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(0.0, 8.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, on || resp.hovered(), 0.15);
    let p = ui.painter();
    p.galley_with_override_text_color(r.min, g, lerp_color(SOFT, BONE, h));
    let y = r.bottom() - 3.0;
    p.hline(r.x_range(), y, Stroke::new(1.0, veil(if on { 230 } else { 50 + (90.0 * h) as u8 })));
    focus(p, &resp, r, 3.0);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Onglet : le nom, souligné quand on y est.
pub fn tab(ui: &mut egui::Ui, s: &str, on: bool) -> bool {
    let g = ui.painter().layout_no_wrap(s.into(), medium(17.0), Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(0.0, 16.0), Sense::click());
    let k = ui.ctx().animate_bool_with_time(resp.id, on, 0.18);
    let h = if resp.hovered() { 1.0 } else { k };
    let p = ui.painter();
    p.galley_with_override_text_color(r.center() - g.size() / 2.0, g, lerp_color(SOFT, BONE, h));
    let half = r.width() / 2.0 * k;
    if k > 0.0 {
        p.hline(r.center().x - half..=r.center().x + half, r.bottom() - 2.0, Stroke::new(1.5, GOLD));
    }
    focus(p, &resp, r, 3.0);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Annonce discrète, à cliquer.
pub fn notice(ui: &mut egui::Ui, s: &str) -> bool {
    let g = ui.painter().layout_no_wrap(s.into(), medium(15.0), Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(18.0, 16.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    glow(p, r.left_center() + vec2(5.0, 1.0), 13.0, GOLD, 0.4);
    p.circle_filled(r.left_center() + vec2(5.0, 1.0), 3.0, GOLD);
    let at = pos2(r.left() + 18.0, r.center().y - g.size().y / 2.0);
    p.galley_with_override_text_color(at, g, lerp_color(GOLD, BONE, h));
    focus(p, &resp, r, 4.0);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Un choix parmi plusieurs, posé dans une rangée.
pub fn choice(ui: &mut egui::Ui, s: &str, on: bool) -> bool {
    let g = ui.painter().layout_no_wrap(s.into(), if on { medium(15.5) } else { text(15.5) }, Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 30.0, 38.0), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect_filled(r, 5.0, if on { alpha(GOLD, 0.13) } else { veil(8 + (16.0 * h) as u8) });
    p.rect_stroke(r, 5.0, Stroke::new(1.0, if on { alpha(GOLD, 0.85) } else { veil(26 + (40.0 * h) as u8) }), StrokeKind::Inside);
    p.galley_with_override_text_color(r.center() - g.size() / 2.0, g, if on { GOLD } else { lerp_color(SOFT, BONE, h) });
    focus(p, &resp, r, 5.0);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Bouton d'un menu déroulant : le choix en cours, coupé s'il est trop long, et un chevron.
pub fn dropdown(ui: &mut egui::Ui, name: &str, s: &str, width: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{name} : {s}")));
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&resp));
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || open, 0.12);
    let p = ui.painter();
    p.rect_filled(r, 5.0, veil(8 + (16.0 * h) as u8));
    p.rect_stroke(r, 5.0, Stroke::new(1.0, if open { alpha(GOLD, 0.85) } else { veil(40 + (40.0 * h) as u8) }), StrokeKind::Inside);
    line(p, r.left_center() + vec2(15.0, 0.0), Align2::LEFT_CENTER, s, medium(15.5), BONE, width - 56.0);
    let c = r.right_center() - vec2(20.0, 0.0);
    let k = if open { -3.0 } else { 3.0 };
    p.line(vec![c + vec2(-5.0, -k), c + vec2(0.0, k), c + vec2(5.0, -k)], Stroke::new(1.5, lerp_color(SOFT, BONE, h)));
    focus(p, &resp, r, 5.0);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Choix expliqué : un nom, puis ce qu'il implique.
pub fn card(ui: &mut egui::Ui, name: &str, lines: &str, width: f32, on: bool) -> bool {
    let g = ui.painter().layout(lines.into(), text(14.5), if on { BONE } else { SOFT }, width - 32.0);
    let (r, resp) = ui.allocate_exact_size(vec2(width, g.size().y + 52.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect_filled(r, 6.0, if on { alpha(GOLD, 0.10) } else { veil(8 + (12.0 * h) as u8) });
    p.rect_stroke(r, 6.0, Stroke::new(1.0, if on { alpha(GOLD, 0.85) } else { veil(26 + (40.0 * h) as u8) }), StrokeKind::Inside);
    p.text(r.min + vec2(16.0, 12.0), Align2::LEFT_TOP, name, medium(16.5), if on { GOLD } else { BONE });
    p.galley(r.min + vec2(16.0, 38.0), g, BONE);
    focus(p, &resp, r, 6.0);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Point d'interrogation qui ouvre une bulle d'aide, au survol ou au clavier.
pub fn help(ui: &mut egui::Ui, name: &str, bubble: impl FnOnce(&mut egui::Ui)) {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let on = resp.hovered() || resp.has_focus();
    let h = ui.ctx().animate_bool_with_time(resp.id, on, 0.12);
    let p = ui.painter();
    let col = lerp_color(SOFT, GOLD, h);
    p.circle(r.center(), 10.0, veil((22.0 * h) as u8), Stroke::new(1.0, alpha(col, 0.8)));
    p.text(r.center() + vec2(0.0, -0.5), Align2::CENTER_CENTER, "?", medium(14.5), col);
    focus(p, &resp, r.shrink(2.0), 10.0);
    if on {
        resp.show_tooltip_ui(bubble);
    }
}

/// Interrupteur avec son nom et ce qu'il change ; toute la ligne se clique.
pub fn switch(ui: &mut egui::Ui, on: &mut bool, name: &str, what: &str) {
    let w = ui.available_width().min(600.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 58.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let k = ui.ctx().animate_bool_with_time(resp.id, *on, 0.16);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r.expand2(vec2(14.0, 0.0)), 5.0, veil(9));
    }
    let max = w - 80.0;
    line(p, r.left_top() + vec2(0.0, 9.0), Align2::LEFT_TOP, name, medium(16.5), BONE, max);
    line(p, r.left_top() + vec2(0.0, 31.0), Align2::LEFT_TOP, what, text(14.5), SOFT, max);
    let b = Rect::from_center_size(r.right_center() - vec2(24.0, 0.0), vec2(46.0, 24.0));
    p.rect_filled(b, 12.0, lerp_color(Color32::from_rgb(40, 36, 48), Color32::from_rgb(120, 98, 48), k));
    let knob = pos2(b.left() + 12.0 + 22.0 * k, b.center().y);
    if k > 0.0 {
        glow(p, knob, 22.0, GOLD, 0.4 * k);
    }
    p.circle_filled(knob, 8.0, lerp_color(SOFT, GOLD, k));
    focus(p, &resp, r.expand2(vec2(10.0, 0.0)), 5.0);
    resp.on_hover_cursor(CursorIcon::PointingHand);
}

/// Curseur : un fil, des repères et une étoile qu'on déplace. Les repères sont
/// à égale distance, quelle que soit leur valeur.
pub fn slider(ui: &mut egui::Ui, id: &str, value: &mut u32, stops: &[(u32, &str)], round: fn(u32) -> u32) {
    let w = ui.available_width().min(600.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 62.0), Sense::hover());
    let track = Rect::from_min_size(r.min + vec2(8.0, 0.0), vec2(w - 16.0, 36.0));
    let resp = ui.interact(track.expand2(vec2(10.0, 0.0)), Id::unique(id), Sense::click_and_drag());
    let n = (stops.len() - 1) as f32;
    let pos = |v: u32| {
        let i = stops.windows(2).position(|s| v <= s[1].0).unwrap_or(stops.len() - 2);
        let (a, b) = (stops[i].0 as f32, stops[i + 1].0 as f32);
        (i as f32 + ((v as f32 - a) / (b - a)).clamp(0.0, 1.0)) / n
    };
    if let Some(at) = resp.interact_pointer_pos() {
        let t = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0) * n;
        let near = t.round();
        *value = if (t - near).abs() < 0.07 {
            stops[near as usize].0
        } else {
            let i = (t as usize).min(stops.len() - 2);
            let (a, b) = (stops[i].0 as f32, stops[i + 1].0 as f32);
            round((a + (b - a) * (t - i as f32)) as u32)
        };
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, EventFilter { horizontal_arrows: true, ..Default::default() }));
        let (l, d) = ui.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
        if d {
            *value = stops.iter().map(|s| s.0).find(|s| s > value).unwrap_or(*value);
        } else if l {
            *value = stops.iter().rev().map(|s| s.0).find(|s| s < value).unwrap_or(*value);
        }
    }
    let p = ui.painter();
    let y = track.center().y;
    let x = |t: f32| track.left() + t * track.width();
    let knob = pos2(x(pos(*value)), y);
    p.hline(track.x_range(), y, Stroke::new(1.0, veil(60)));
    p.hline(track.left()..=knob.x, y, Stroke::new(2.0, GOLD));
    for (i, (v, name)) in stops.iter().enumerate() {
        let at = pos2(x(i as f32 / n), y);
        let on = v == value;
        p.circle_filled(at, 2.5, if v <= value { GOLD } else { Color32::from_rgb(98, 93, 106) });
        let align = if i == 0 { Align2::LEFT_TOP } else if i as f32 == n { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
        p.text(at + vec2(0.0, 19.0), align, name, if on { medium(14.5) } else { text(14.5) }, if on { BONE } else { SOFT });
    }
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || resp.dragged(), 0.15);
    star(p, knob, 13.0 + 3.0 * h, GOLD, 0.45 + 0.35 * h);
    focus(p, &resp, track.expand2(vec2(8.0, -4.0)), 5.0);
    resp.on_hover_cursor(CursorIcon::PointingHand);
}

/// Touches de clavier dessinées. Renvoie la place prise.
pub fn keycaps(p: &Painter, at: Pos2, keys: &str, size: f32, col: Color32) -> Rect {
    let mut x = at.x;
    let h = size * 2.0;
    for (i, k) in keys.split(" + ").enumerate() {
        if i > 0 {
            x += size * 0.45;
        }
        let g = p.layout_no_wrap(k.into(), medium(size), col);
        let r = Rect::from_min_size(pos2(x, at.y - h / 2.0), vec2((g.size().x + size * 1.1).max(h), h));
        p.rect_filled(r.translate(vec2(0.0, size * 0.16)), size * 0.3, Color32::from_rgb(4, 3, 6));
        p.rect_filled(r, size * 0.3, Color32::from_rgb(33, 28, 41));
        p.rect_stroke(r, size * 0.3, Stroke::new(1.0, alpha(col, 0.35)), StrokeKind::Inside);
        p.galley(r.center() - g.size() / 2.0, g, col);
        x = r.right();
    }
    Rect::from_min_max(pos2(at.x, at.y - h / 2.0), pos2(x, at.y + h / 2.0))
}

/// Colonne de gauche : des étoiles reliées par un fil. Plus l'étoile est
/// grosse, plus elle contient de clips.
pub struct Item<'a> {
    pub name: &'a str,
    pub note: String,
    pub color: Color32,
    pub weight: f32,
}

pub fn constellation(ui: &mut egui::Ui, items: &[Item], selected: usize) -> Option<usize> {
    const SWAY: [f32; 7] = [0.0, 9.0, -3.0, 7.0, -6.0, 4.0, -1.0];
    const STEP: f32 = 58.0;
    let w = ui.available_width();
    let (all, _) = ui.allocate_exact_size(vec2(w, STEP * items.len() as f32), Sense::hover());
    let spot = |i: usize| all.min + vec2(30.0 + SWAY[i % SWAY.len()], STEP * (i as f32 + 0.5));
    let mut out = None;
    for i in 1..items.len() {
        let (a, b) = (spot(i - 1), spot(i));
        let bend = pos2((a.x + b.x) / 2.0 + if i % 2 == 0 { 9.0 } else { -9.0 }, (a.y + b.y) / 2.0);
        let s = Stroke::new(1.0, alpha(GOLD, 0.36));
        ui.painter().add(epaint::QuadraticBezierShape::from_points_stroke([a, bend, b], false, Color32::TRANSPARENT, s));
    }
    for (i, it) in items.iter().enumerate() {
        let r = Rect::from_min_size(all.min + vec2(0.0, STEP * i as f32), vec2(w, STEP));
        if !ui.is_rect_visible(r) {
            continue;
        }
        let resp = ui.interact(r, ui.scope_id().with(("astre", i)), Sense::click());
        let on = i == selected;
        let k = ui.ctx().animate_bool_with_time(resp.id, on, 0.25);
        let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
        let p = ui.painter();
        let back = Rect::from_min_max(r.min + vec2(12.0, 3.0), r.max - vec2(0.0, 3.0));
        p.rect_filled(back, 6.0, veil((15.0 * k + 8.0 * h) as u8));
        star(p, spot(i), 6.0 + 4.0 * it.weight, it.color, 0.08 + 0.42 * k + 0.12 * h);
        let x = r.left() + 62.0;
        let col = lerp_color(SOFT, BONE, k.max(h));
        let max = r.right() - x - 6.0;
        if it.note.is_empty() {
            line(p, pos2(x, r.center().y), Align2::LEFT_CENTER, it.name, title(19.0), col, max);
        } else {
            line(p, pos2(x, r.center().y - 9.0), Align2::LEFT_CENTER, it.name, title(18.0), col, max);
            line(p, pos2(x, r.center().y + 12.0), Align2::LEFT_CENTER, &it.note, text(13.5), SOFT, max);
        }
        focus(p, &resp, Rect::from_min_max(pos2(x - 8.0, r.top() + 5.0), r.max - vec2(4.0, 5.0)), 4.0);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            out = Some(i);
        }
    }
    out
}

/// Image recadrée pour remplir `r`, avec un éclat réglable par endroit.
pub fn picture(p: &Painter, r: Rect, t: &TextureHandle, fade: impl Fn(f32, f32) -> f32) {
    const NX: u32 = 24;
    const NY: u32 = 12;
    let s = t.resolution_vec2();
    let k = (r.width() / s.x).max(r.height() / s.y);
    let half = vec2(r.width() / (s.x * k), r.height() / (s.y * k)) / 2.0;
    let mut m = Mesh::with_texture(t.id());
    for j in 0..=NY {
        for i in 0..=NX {
            let (u, v) = (i as f32 / NX as f32, j as f32 / NY as f32);
            m.vertices.push(epaint::Vertex {
                pos: r.min + vec2(u, v) * r.size(),
                uv: pos2(0.5 + (u - 0.5) * 2.0 * half.x, 0.5 + (v - 0.5) * 2.0 * half.y),
                color: Color32::from_white_alpha((fade(u, v).clamp(0.0, 1.0) * 255.0) as u8),
            });
            if i < NX && j < NY {
                let a = j * (NX + 1) + i;
                m.add_triangle(a, a + 1, a + NX + 1);
                m.add_triangle(a + 1, a + NX + 2, a + NX + 1);
            }
        }
    }
    p.add(m);
}

/// Miniature simple, coins à peine arrondis.
pub fn thumb(p: &Painter, r: Rect, t: &TextureHandle) {
    let s = t.resolution_vec2();
    let k = (r.width() / s.x).max(r.height() / s.y);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(r.width() / (s.x * k), r.height() / (s.y * k)));
    p.add(epaint::RectShape::filled(r, 3.0, Color32::WHITE).with_texture(t.id(), uv));
}

pub fn play(p: &Painter, c: Pos2, s: f32, col: Color32) {
    let pts = vec![c + vec2(-0.36, -0.55) * s, c + vec2(0.6, 0.0) * s, c + vec2(-0.36, 0.55) * s];
    p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
}

/// Bouton rond à pictogramme.
pub fn round(ui: &mut egui::Ui, d: f32, draw: impl FnOnce(&Painter, Pos2, Color32)) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(d), Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    p.circle(r.center(), d / 2.0 - 0.5, veil((26.0 * h) as u8), Stroke::new(1.0, veil(80)));
    draw(p, r.center(), BONE);
    focus(p, &resp, r, d / 2.0);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// La mémoire : un fil qui se remplit de lumière, toujours courbé pareil. En pause, il est coupé.
pub fn memory_thread(p: &Painter, r: Rect, full: f32, paused: bool, live: bool) {
    let at = |t: f32| pos2(r.left() + t * r.width(), r.center().y + 11.0 * 4.0 * t * (1.0 - t));
    let run = |a: f32, b: f32| (0..=32).map(|i| at(a + (b - a) * i as f32 / 32.0)).collect::<Vec<_>>();
    let dim = Stroke::new(1.0, veil(if live { 64 } else { 40 }));
    if paused {
        p.line(run(0.0, 0.45), dim);
        p.line(run(0.55, 1.0), dim);
        return;
    }
    p.line(run(0.0, 1.0), dim);
    if live {
        p.line(run(0.0, full), Stroke::new(5.0, alpha(GOLD, 0.12)));
        p.line(run(0.0, full), Stroke::new(1.8, GOLD));
        star(p, at(full), 11.0, GOLD, 0.35 + 0.25 * full);
    }
}
