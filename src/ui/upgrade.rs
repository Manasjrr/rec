//! Mise à jour vue de la fenêtre : la recherche, l'annonce et l'installation.
use super::look::*;
use super::settings::{head, note};
use super::*;
use rec::update::{self, Release};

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
    inbox: Receiver<State>,
    outbox: Sender<State>,
}

impl News {
    pub fn new(ctx: &Context, look: bool) -> Self {
        std::thread::spawn(update::clean);
        let (outbox, inbox) = channel();
        let mut me = Self { state: State::Idle, quiet: true, inbox, outbox };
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

    pub fn installed(&self) -> bool {
        matches!(self.state, State::Installed)
    }

    /// Une version attend, et l'installation n'a pas commencé.
    pub fn waiting(&self) -> bool {
        matches!(self.state, State::Found(_))
    }
}

/// Les nouveautés d'une version, le début de chacune en clair.
fn whats_new(ui: &mut egui::Ui, name: &str, notes: &str) {
    let list = update::changes(notes);
    if list.is_empty() {
        return;
    }
    ui.add_space(10.0);
    ui.label(RichText::new(name).font(medium(16.5)));
    for parts in list {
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
                note(ui, "Tes clips et tes réglages ne bougent pas. Les minutes en mémoire repartent de zéro.", SOFT);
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
                    } else {
                        self.news.install(&ctx, r);
                    }
                }
            } else if button(ui, "Chercher maintenant", Kind::Quiet, !busy).clicked() {
                self.news.quiet = false;
                self.news.check(&ctx);
            }
            if button(ui, "Voir les versions", Kind::Quiet, true).clicked() {
                library::open(Path::new(update::PAGE));
            }
        });
        match &self.news.state {
            State::Found(r) => whats_new(ui, &format!("Ce qui change dans la {}", r.version), &r.notes),
            _ => whats_new(ui, &format!("Ce qui a changé dans la {}", update::VERSION), update::NOTES),
        }
        ui.add_space(10.0);
        switch(ui, &mut self.draft.updates, "Prévenir quand une version sort", "Demande à GitHub en ouvrant cette fenêtre. Rien n'est installé sans toi.");
    }
}
