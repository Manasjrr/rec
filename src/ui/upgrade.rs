//! Mise à jour vue de la fenêtre : la recherche, l'annonce et l'installation.
use super::look::*;
use super::settings::{head, note};
use super::*;
use rec::update::{self, Release, Version};

/// Option donnée à la nouvelle fenêtre, qui attend la fermeture de l'ancienne.
pub const DONE: &str = "--maj";

enum State {
    Idle,
    Checking,
    UpToDate,
    Found(Release),
    Loading(u32),
    Installed,
    Failed(String),
}

pub struct News {
    state: State,
    /// Recherche faite sans qu'on l'ait demandée : un échec ne se signale pas.
    quiet: bool,
    /// Version d'où l'on vient, tant que ses nouveautés n'ont pas été lues.
    from: Option<String>,
    /// Historique ouvert, et la dernière version que la personne connaissait déjà.
    open: Option<String>,
    inbox: Receiver<State>,
    outbox: Sender<State>,
}

impl News {
    pub fn new(ctx: &Context, look: bool) -> Self {
        let from = update::updated_from();
        std::thread::spawn(update::clean);
        let (outbox, inbox) = channel();
        let mut me = Self { state: State::Idle, quiet: true, from, open: None, inbox, outbox };
        if look {
            me.check(ctx);
        }
        me
    }

    fn check(&mut self, ctx: &Context) {
        self.state = State::Checking;
        let (out, ctx) = (self.outbox.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = out.send(match update::check() {
                Ok(Some(r)) => State::Found(r),
                Ok(None) => State::UpToDate,
                Err(e) => State::Failed(e),
            });
            ctx.request_repaint();
        });
    }

    fn install(&mut self, ctx: &Context, r: Release) {
        self.state = State::Loading(0);
        let (out, ctx) = (self.outbox.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut last = 0;
            let done = update::download(&r, |p| {
                if p != last {
                    last = p;
                    let _ = out.send(State::Loading(p));
                    ctx.request_repaint();
                }
            })
            .and_then(|_| update::install());
            let _ = out.send(done.map_or_else(State::Failed, |_| State::Installed));
            // Répété : la suite dépend de cette image, même si la fenêtre est réduite.
            for _ in 0..40 {
                ctx.request_repaint();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });
    }

    pub fn poll(&mut self) {
        while let Ok(s) = self.inbox.try_recv() {
            self.state = match s {
                State::Failed(_) if self.quiet => State::Idle,
                s => s,
            };
        }
    }

    /// L'agent s'arrête et les programmes s'échangent : fermer la fenêtre laisserait rec arrêté.
    pub fn installing(&self) -> bool {
        matches!(self.state, State::Loading(100..))
    }

    /// Téléchargement ou installation : la fenêtre va se fermer toute seule.
    pub fn working(&self) -> bool {
        matches!(self.state, State::Loading(_) | State::Installed)
    }

    pub fn installed(&self) -> bool {
        matches!(self.state, State::Installed)
    }

    /// Ouvre l'historique, sur ce qui a changé depuis la dernière fois.
    pub fn read(&mut self) {
        update::seen();
        self.open = Some(match (&self.state, self.from.take()) {
            (_, Some(v)) => v,
            (State::Found(_), _) => update::VERSION.into(),
            _ => String::new(),
        });
    }

    /// Toutes les versions, la plus récente en haut.
    pub fn panel(&mut self, ctx: &Context) {
        let Some(known) = &self.open else { return };
        let mut all = update::history();
        if let State::Found(r) = &self.state {
            all.splice(0..0, r.news.iter().cloned());
        }
        let new = if known.is_empty() { 0 } else { all.iter().filter(|v| v.after(known)).count() };
        let frame = Frame::NONE.fill(RAISED).stroke(Stroke::new(1.0, veil(34))).corner_radius(8.0).inner_margin(Margin::same(24));
        let m = Modal::new(Id::unique("versions")).frame(frame).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new(if new > 0 { format!("Nouveau depuis la {known}") } else { "Toutes les versions".into() }).font(title(24.0)));
            ui.add_space(4.0);
            ScrollArea::vertical().max_height(ctx.content_rect().height() - 240.0).show(ui, |ui| {
                ui.set_width(534.0);
                for (i, v) in all.iter().enumerate() {
                    if i > 0 && i == new {
                        ui.add_space(20.0);
                        ui.label(RichText::new("Avant").font(title(21.0)));
                    }
                    notes(ui, v);
                }
                ui.add_space(4.0);
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let shut = button(ui, "Fermer", Kind::Gold, true).clicked();
                if button(ui, "Ouvrir sur GitHub", Kind::Quiet, true).clicked() {
                    library::open(Path::new(update::PAGE));
                }
                shut
            })
            .inner
        });
        if m.inner || m.should_close() {
            self.open = None;
        }
    }

    /// Une version attend, et l'installation n'a pas commencé.
    pub fn waiting(&self) -> bool {
        matches!(self.state, State::Found(_))
    }
}

/// Une version et ses nouveautés, le début de chacune en clair.
fn notes(ui: &mut egui::Ui, v: &Version) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&v.version).font(medium(16.5)));
        let mine = if v.version == update::VERSION { ", ta version" } else { "" };
        ui.label(RichText::new(format!("{}{mine}", v.date)).font(text(14.5)).color(SOFT));
    });
    for parts in &v.changes {
        let mut j = text::LayoutJob::default();
        for (i, s) in parts.iter().enumerate() {
            let (font, color) = if i % 2 == 1 { (medium(15.0), BONE) } else { (text(15.0), SOFT) };
            j.append(s, 0.0, TextFormat { font_id: font, color, ..Default::default() });
        }
        j.wrap.max_width = ui.available_width().min(640.0) - 18.0;
        let g = ui.painter().layout_job(j);
        let (r, resp) = ui.allocate_exact_size(g.size() + vec2(18.0, 2.0), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, parts.concat()));
        ui.painter().circle_filled(r.left_top() + vec2(4.0, 11.0), 2.5, GOLD);
        ui.painter().galley(r.min + vec2(18.0, 0.0), g, SOFT);
    }
}

impl Ui {
    pub fn upgrades(&mut self, ui: &mut egui::Ui) {
        head(ui, "Mises à jour");
        let mine = format!("Tu as la version {}", update::VERSION);
        let busy = match &self.news.state {
            State::Found(r) => {
                note(ui, format!("La version {} est disponible. {mine}.", r.version), GOLD);
                note(ui, "Tes clips et tes réglages ne bougent pas. Les minutes déjà gardées sont perdues.", SOFT);
                false
            }
            State::Loading(p) if *p < 100 => {
                note(ui, format!("Téléchargement… {p} %"), GOLD);
                true
            }
            State::Installed if self.draft != self.saved => {
                note(ui, "La mise à jour est prête. Applique ou annule tes changements, et rec se rouvrira.", GOLD);
                true
            }
            State::Loading(_) | State::Installed => {
                note(ui, "Installation… rec va se rouvrir tout seul.", GOLD);
                true
            }
            State::Checking => {
                note(ui, format!("{mine}. Recherche…"), SOFT);
                true
            }
            State::UpToDate => {
                note(ui, format!("{mine}, c'est la dernière."), SOFT);
                false
            }
            State::Failed(e) => {
                note(ui, e.clone(), EMBER);
                false
            }
            State::Idle => {
                note(ui, format!("{mine}."), SOFT);
                false
            }
        };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ctx = ui.ctx().clone();
            if let State::Found(r) = &self.news.state {
                if button(ui, "Mettre à jour", Kind::Gold, true).clicked() {
                    let r = r.clone();
                    self.news.quiet = false;
                    if self.draft != self.saved {
                        self.say("Applique ou annule d'abord tes changements");
                    } else if self.status.is_some_and(|s| s.film_s.is_some()) {
                        self.say("Arrête d'abord l'enregistrement en cours");
                    } else if self.shares.progress().is_some() {
                        self.say("Un clip se met en ligne, attends qu'il ait fini");
                    } else {
                        self.news.install(&ctx, r);
                    }
                }
            } else if button(ui, "Chercher maintenant", Kind::Quiet, !busy).clicked() {
                self.news.quiet = false;
                self.news.check(&ctx);
            }
            // Doré tant que les nouveautés n'ont pas été lues ; une seule couleur vive à la fois.
            let (words, kind) = match self.news.state {
                State::Found(_) => ("Ce qui va changer", Kind::Quiet),
                _ if self.news.from.is_some() => ("Ce qui a changé", Kind::Gold),
                _ => ("Ce qui a changé", Kind::Quiet),
            };
            if button(ui, words, kind, true).clicked() {
                self.news.read();
            }
        });
        ui.add_space(10.0);
        switch(ui, &mut self.draft.updates, "Prévenir quand une version sort", "Demande à GitHub en ouvrant cette fenêtre. Rien n'est installé sans toi.");
    }
}
