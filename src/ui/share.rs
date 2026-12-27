//! Partage par lien vu de la fenêtre : l'envoi en cours, les liens déjà faits.
use super::look::*;
use super::settings::{head, note};
use super::*;
use rec::share::{self, Link};

enum Event {
    /// Numéro de l'envoi, puis où il en est.
    Progress(u32, u32),
    Sent(u32, Result<Link, String>),
    /// Ce lien n'existe plus en ligne.
    Dead(String),
    Removed(String, Result<(), String>),
}

struct Sending {
    number: u32,
    clip: PathBuf,
    percent: u32,
    /// Sa page s'ouvre une fois en ligne, pour le couper.
    cut: bool,
    stop: Arc<AtomicBool>,
}

/// Où en est un clip.
#[derive(PartialEq)]
pub enum Place {
    Here,
    Leaving,
    Online,
}

pub struct Shares {
    links: Vec<Link>,
    sending: Option<Sending>,
    /// Envois lancés depuis l'ouverture.
    count: u32,
    /// Premier partage : ce qu'il implique est expliqué avant.
    asking: Option<Clip>,
    /// Clip à couper : il faut d'abord le mettre en ligne.
    cutting: Option<Clip>,
    /// Lien que l'utilisateur veut effacer.
    removing: Option<Link>,
    /// Fermeture demandée pendant un envoi.
    closing: Option<Instant>,
    inbox: Receiver<Event>,
    outbox: Sender<Event>,
}

impl Shares {
    pub fn new() -> Self {
        let (outbox, inbox) = channel();
        Self { links: share::links(), sending: None, count: 0, asking: None, cutting: None, removing: None, closing: None, inbox, outbox }
    }

    pub fn place(&self, clip: &Path) -> Place {
        if self.sending.as_ref().is_some_and(|s| s.clip == clip) {
            Place::Leaving
        } else if self.of(clip).is_some() {
            Place::Online
        } else {
            Place::Here
        }
    }

    pub fn of(&self, clip: &Path) -> Option<&Link> {
        self.links.iter().rev().find(|l| l.clip == clip)
    }

    pub fn progress(&self) -> Option<String> {
        self.sending.as_ref().map(|s| if s.percent < 100 { format!("Envoi du clip… {} %", s.percent) } else { "Vérification du clip…".into() })
    }

    fn start(&mut self, ctx: &Context, c: &Clip, cut: bool) {
        let stop = Arc::new(AtomicBool::new(false));
        self.count += 1;
        let number = self.count;
        self.sending = Some(Sending { number, clip: c.path.clone(), percent: 0, cut, stop: stop.clone() });
        let (out, ctx, c) = (self.outbox.clone(), ctx.clone(), c.clone());
        std::thread::spawn(move || {
            let mut last = 0;
            let r = share::send(&c.path, &c.game, &c.date, &stop, |p| {
                if p != last {
                    last = p;
                    let _ = out.send(Event::Progress(number, p));
                    ctx.request_repaint();
                }
            });
            let _ = out.send(Event::Sent(number, r));
            ctx.request_repaint();
        });
    }
}

impl Ui {
    /// Nouvelles des envois. Appelé même fenêtre réduite.
    pub fn poll_shares(&mut self, ctx: &Context) {
        while let Ok(e) = self.shares.inbox.try_recv() {
            match e {
                Event::Progress(n, p) => {
                    if let Some(s) = self.shares.sending.as_mut().filter(|s| s.number == n) {
                        s.percent = p;
                    }
                }
                // Annulé entre-temps : rien à dire, et un clip arrivé quand même s'en va.
                Event::Sent(n, r) if self.shares.sending.as_ref().is_none_or(|s| s.number != n) => {
                    if let Ok(l) = r {
                        std::thread::spawn(move || share::remove(&l));
                    }
                }
                Event::Dead(id) => {
                    self.shares.links.retain(|l| l.id != id);
                    self.say("Ce lien ne marche plus : personne ne l'avait ouvert depuis 30 jours. Partage le clip à nouveau.");
                }
                Event::Sent(_, r) => {
                    let cut = self.shares.sending.take().is_some_and(|s| s.cut);
                    match r {
                        Ok(l) if cut => {
                            self.say("Clip en ligne. Clique sur « Couper » pour choisir le passage");
                            // Jamais par-dessus un jeu repris entre-temps.
                            if ctx.input(|i| i.focused) {
                                self.open_link(&l);
                            }
                            self.shares.links.push(l);
                        }
                        Ok(l) => {
                            let copied = win::copy_text(&l.url);
                            self.shares.links.push(l);
                            self.say(if copied { "Clip en ligne, lien copié : colle-le où tu veux" } else { "Clip en ligne. Clique sur « Copier le lien » pour l'avoir" });
                        }
                        Err(e) => self.say(e),
                    }
                    self.waits = true;
                }
                Event::Removed(id, r) => match r {
                    Ok(()) => {
                        self.shares.links.retain(|l| l.id != id);
                        self.say("Lien supprimé, le clip n'est plus en ligne");
                    }
                    Err(e) => self.say(e),
                },
            }
        }
        // Fermer la fenêtre arrête l'envoi et oublie les réglages en attente : il faut le vouloir.
        let lost = if self.shares.sending.is_some() {
            "Un clip se met en ligne. Ferme encore une fois pour l'annuler."
        } else if self.draft != self.saved {
            "Tes nouveaux réglages ne sont pas appliqués. Ferme encore une fois pour les oublier."
        } else {
            ""
        };
        if !lost.is_empty() && ctx.input(|i| i.viewport().close_requested()) && !self.leaving {
            if self.shares.closing.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
                self.shares.closing = Some(Instant::now());
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                // Fermée depuis la barre des tâches, elle doit pouvoir le dire.
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                self.say(lost);
            }
        }
    }

    pub fn share(&mut self, ctx: &Context, c: &Clip) {
        if self.news.working() {
            self.say("rec se met à jour, partage ton clip juste après");
        } else if self.shares.sending.is_some() {
            self.say("Un clip se met déjà en ligne, attends qu'il ait fini");
        } else if share::known() {
            self.shares.start(ctx, c, false);
        } else {
            self.shares.asking = Some(c.clone());
        }
    }

    /// La coupe se fait sur la page du clip : il part d'abord en ligne, si l'utilisateur veut bien.
    pub fn cut(&mut self, c: &Clip) {
        if let Some(l) = self.shares.of(&c.path).cloned() {
            self.open_link(&l);
        } else if self.news.working() {
            self.say("rec se met à jour, coupe ton clip juste après");
        } else if self.shares.sending.is_some() {
            self.say("Un clip se met déjà en ligne, attends qu'il ait fini");
        } else {
            self.shares.cutting = Some(c.clone());
        }
    }

    pub fn stop_sharing(&mut self) {
        // Sans attendre le fil, qui peut être bloqué un moment sur le réseau.
        if let Some(s) = self.shares.sending.take() {
            s.stop.store(true, Relaxed);
            self.say("Envoi annulé");
        }
    }

    pub fn copy_link(&mut self, l: &Link) {
        self.copy(&l.url, "Lien copié");
        // Copié tout de suite, vérifié ensuite : le site efface les liens que personne n'ouvre.
        let (out, l) = (self.shares.outbox.clone(), l.clone());
        std::thread::spawn(move || {
            if share::dead(&l) {
                let _ = out.send(Event::Dead(l.id));
            }
        });
    }

    pub fn copy(&mut self, s: &str, done: &str) {
        self.say(if win::copy_text(s) { done } else { "Windows refuse la copie pour l'instant, réessaie" });
    }

    pub fn open_link(&mut self, l: &Link) {
        if !library::open(Path::new(&l.owner_url())) {
            self.say("Impossible d'ouvrir ton navigateur");
        }
    }

    pub fn ask_unshare(&mut self, l: &Link) {
        self.shares.removing = Some(l.clone());
    }

    /// Questions posées par-dessus la fenêtre.
    pub fn share_dialogs(&mut self, ctx: &Context) {
        if let Some(c) = self.shares.asking.take() {
            let t = "Toute personne qui a le lien pourra voir ce clip, avec ta voix si ton micro était allumé, et en couper un passage.\n\nTu peux supprimer le lien quand tu veux. Il s'efface tout seul si personne ne l'ouvre pendant 30 jours.";
            match ask(ctx, "Partager ce clip par un lien", t, "Mettre en ligne", Kind::Gold) {
                Some(true) => self.shares.start(ctx, &c, false),
                Some(false) => {}
                None => self.shares.asking = Some(c),
            }
        }
        if let Some(c) = self.shares.cutting.take() {
            let t = "La coupe se fait dans ton navigateur : ton clip est d'abord mis en ligne. Toute personne qui a le lien peut le voir, avec ta voix si ton micro était allumé.\n\nTu choisis ensuite le passage, à télécharger ou à partager. Tu peux supprimer le lien quand tu veux, et le clip de ton PC ne change pas.";
            match ask(ctx, "Couper ce clip", t, "Mettre en ligne et couper", Kind::Gold) {
                Some(true) => self.shares.start(ctx, &c, true),
                Some(false) => {}
                None => self.shares.cutting = Some(c),
            }
        }
        if let Some(l) = self.shares.removing.take() {
            let t = "Plus personne ne pourra voir ce clip avec ce lien. Le clip de ton PC ne bouge pas.";
            match ask(ctx, "Supprimer ce lien", t, "Supprimer", Kind::Ember) {
                Some(true) => {
                    let (out, ctx) = (self.shares.outbox.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let r = share::remove(&l);
                        let _ = out.send(Event::Removed(l.id, r));
                        ctx.request_repaint();
                    });
                }
                Some(false) => {}
                None => self.shares.removing = Some(l),
            }
        }
    }

    /// Tous les liens, même ceux dont le clip a quitté le PC.
    pub fn shared_links(&mut self, ui: &mut egui::Ui) {
        if self.shares.links.is_empty() {
            return;
        }
        head(ui, "Clips partagés");
        note(ui, "Un lien que personne n'ouvre pendant 30 jours s'efface tout seul.", SOFT);
        ui.add_space(4.0);
        let today = win::local_time().date();
        for l in self.shares.links.clone().iter().rev() {
            ui.push_id(&l.id, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(620.0), 34.0), Sense::hover());
                let row = UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center));
                let used = ui.scope_builder(row, |ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    if link(ui, "Supprimer", 15.0, false).clicked() {
                        self.ask_unshare(l);
                    }
                    if link(ui, "Ouvrir", 15.0, false).clicked() {
                        self.open_link(l);
                    }
                    if link(ui, "Copier", 15.0, false).clicked() {
                        self.copy_link(l);
                    }
                    ui.min_rect().left()
                });
                let hour = l.clip.file_stem().and_then(|s| s.to_str()).map(|s| library::time_of(s, &l.date)).unwrap_or_default();
                let mut when = format!(", {}", date_label(&l.date, &today).to_lowercase());
                if !hour.is_empty() {
                    when += &format!(" à {}", hour.replace(':', " h "));
                }
                // Un nom de jeu trop long se coupe, pas la date.
                let p = ui.painter();
                let when = p.layout_no_wrap(when, medium(16.0), BONE);
                let g = line(p, r.left_center(), Align2::LEFT_CENTER, &l.game, medium(16.0), BONE, used.inner - r.left() - 20.0 - when.size().x);
                p.galley(g.right_top(), when, BONE);
            });
        }
    }
}

/// Question à deux réponses ; rien tant qu'elle attend.
fn ask(ctx: &Context, name: &str, words: &str, yes: &str, kind: Kind) -> Option<bool> {
    let frame = Frame::NONE.fill(RAISED).stroke(Stroke::new(1.0, veil(34))).corner_radius(8.0).inner_margin(Margin::same(24));
    let m = Modal::new(Id::unique(name)).frame(frame).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.label(RichText::new(name).font(title(24.0)));
        ui.add_space(6.0);
        note(ui, words, SOFT);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if button(ui, yes, kind, true).clicked() {
                return Some(true);
            }
            button(ui, "Annuler", Kind::Quiet, true).clicked().then_some(false)
        })
        .inner
    });
    m.inner.or(m.should_close().then_some(false))
}
