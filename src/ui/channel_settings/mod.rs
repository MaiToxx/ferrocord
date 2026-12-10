//! Fenêtre « Modifier le salon » (lot A2), distincte de « Paramètres du
//! serveur » mais du même style que la fenêtre Paramètres : pages à gauche
//! (vue d'ensemble, permissions, invitations, intégrations, supprimer), page
//! à droite, une seule colonne en fenêtre étroite, Échap pour fermer.
//!
//! Fenêtres de création, de clonage et de suppression (`dialogs.rs`), et ce
//! que la liste des salons gagne (menus, « + » des catégories, glisser-
//! déposer : `list.rs`). Rien ne part sans un clic ; les données affichées
//! viennent du magasin (`state::admin::channels`).

mod dialogs;
mod integrations;
mod invites;
pub(super) mod list;
mod overview;
mod permissions;

use crate::ui::form;
use super::settings::nav::entry_row;
use super::{settings::shell, App, ToastText};
use crate::i18n::table::chadmin::{f, t as tx};
use crate::i18n::{Lang, Text};
use crate::state::admin::channels::{ChanAction, ChanFailure, ChanNotice};
use crate::state::model::ChannelKind;
use crate::theme::{icons::Icon, Tokens, SETTINGS_WINDOW};
use eframe::egui::{self, Align, Id, Key, Layout, Modifiers, RichText};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Overview,
    Permissions,
    Invites,
    Integrations,
}

impl Page {
    fn title(self) -> Text {
        match self {
            Page::Overview => tx::PAGE_OVERVIEW,
            Page::Permissions => tx::PAGE_PERMISSIONS,
            Page::Invites => tx::PAGE_INVITES,
            Page::Integrations => tx::PAGE_INTEGRATIONS,
        }
    }

    /// Icône de l'entrée dans la colonne.
    fn icon(self) -> Icon {
        match self {
            Page::Overview => Icon::Sliders,
            Page::Permissions => Icon::Lock,
            Page::Invites => Icon::Link,
            Page::Integrations => Icon::Puzzle,
        }
    }
}

pub(super) struct EditWindow {
    pub channel: u64,
    pub page: Page,
    overview: Option<overview::Draft>,
    perms: Option<permissions::Draft>,
    /// Fenêtre étroite : la liste des pages est affichée à la place de la page.
    nav_shown: bool,
    /// Fermeture refusée à cause d'un brouillon : la barre rougit et tremble.
    guard: shell::Guard,
}

#[derive(Default)]
pub(super) struct ChannelUi {
    pub edit: Option<EditWindow>,
    create: Option<dialogs::Create>,
    clone: Option<dialogs::Clone>,
    delete: Option<dialogs::Delete>,
    pub dnd: list::ChanDnd,
}

impl ChannelUi {
    /// Une fenêtre de ce module est ouverte (elle prend Échap avant les autres).
    pub(super) fn is_open(&self) -> bool {
        self.edit.is_some() || self.create.is_some() || self.clone.is_some() || self.delete.is_some()
    }
}

fn action_word(lang: Lang, a: ChanAction) -> &'static str {
    match a {
        ChanAction::Load => tx::ACTION_LOAD.get(lang),
        ChanAction::Create => tx::ACTION_CREATE.get(lang),
        ChanAction::Save => tx::ACTION_SAVE.get(lang),
        ChanAction::Delete => tx::ACTION_DELETE.get(lang),
        ChanAction::Move => tx::ACTION_MOVE.get(lang),
        ChanAction::Regions => tx::ACTION_REGIONS.get(lang),
    }
}

fn failure_text(lang: Lang, f: &ChanFailure, h24: bool) -> String {
    match f {
        ChanFailure::Problem(p) => super::words::problem(lang, p, h24),
        ChanFailure::NotFound => tx::NOT_FOUND.get(lang).to_string(),
    }
}

/// Lien d'un salon, comme « Copier le lien » de Discord.
pub(super) fn channel_link(guild: u64, channel: u64) -> String {
    format!("https://discord.com/channels/{guild}/{channel}")
}

/// Bandeau « modifications non enregistrées » : (réinitialiser, enregistrer). Préréglages calqués :
/// la barre commune des paramètres, flottante au bas de la page (`warning` remplace le texte, en
/// rouge) ; ailleurs, le bandeau du panneau du bas.
fn unsaved_bar(ui: &mut egui::Ui, t: &Tokens, lang: Lang, busy: bool, save_label: Option<&str>, guard: shell::Guard, warning: Option<&str>) -> (bool, bool) {
    if t.calque() {
        let notice = shell::Notice {
            lang,
            message: warning.map(|w| (w, t.colors.danger)),
            save: save_label,
            busy,
            can_save: true,
            can_reset: true,
            guard,
        };
        return shell::unsaved_notice(ui, t, shell::notice_view(ui), &notice);
    }
    if let Some(w) = warning {
        ui.label(RichText::new(w).color(t.colors.danger));
    }
    let (mut reset, mut save) = (false, false);
    ui.add_space(t.spacing.category_gap);
    let shift = guard.offset(ui.ctx());
    egui::Frame::new().fill(t.colors.bg0).corner_radius(t.r_card()).inner_margin(t.card_margin()).outer_margin(shell::Guard::margin(shift)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(crate::i18n::table::s::t::NOTICE_TEXT.get(lang)).color(guard.ink(t)));
            reset = ui.add_enabled(!busy, form::page_link(t, crate::i18n::table::s::t::NOTICE_RESET.get(lang))).clicked();
            save = ui.add_enabled(!busy, form::page_accent(t, save_label.unwrap_or_else(|| crate::i18n::table::s::t::NOTICE_SAVE.get(lang)))).clicked();
            if busy {
                crate::ui::spinner::spinner(ui);
            }
        });
    });
    (reset, save)
}

impl App {
    /// Ouvre « Modifier le salon » sur `page` ; `false` sans le droit de le faire.
    pub(super) fn open_channel_settings(&mut self, channel: u64, page: Page) -> bool {
        if !self.store.can_edit_channel(channel) {
            return false;
        }
        let same = self.chan_ui.edit.as_ref().is_some_and(|e| e.channel == channel);
        if !same {
            self.chan_ui.edit = Some(EditWindow { channel, page, overview: None, perms: None, nav_shown: false, guard: Default::default() });
            self.store.load_channel(channel);
            // Salon vocal : sa page propose les régions.
            if self.store.voice.channel(channel).is_some() {
                self.store.load_voice_regions();
            }
        } else if let Some(e) = self.chan_ui.edit.as_mut() {
            e.page = page;
        }
        true
    }

    /// « Modifier le salon » sur une page (aperçu, tests) : « vue », « permissions », « invitations ».
    pub fn show_channel_settings(&mut self, channel: u64, page: &str) -> bool {
        let p = match page {
            "vue" => Page::Overview,
            "permissions" => Page::Permissions,
            "invitations" => Page::Invites,
            _ => return false,
        };
        let ok = self.open_channel_settings(channel, p);
        self.flush_commands();
        ok
    }

    /// Aperçu : un brouillon modifié sur la page ouverte (salon, serveur, rôle ou Profils), de quoi
    /// montrer la barre commune des modifications non enregistrées. `refuse` : la fermeture est refusée
    /// (filet et texte rouges, tremblement) ; `lose` : permissions du salon qui retirent l'accès, avec
    /// l'avertissement. Renvoie `false` tant que le brouillon n'existe pas (à rappeler).
    pub fn preview_unsaved(&mut self, refuse: bool, lose: bool) -> bool {
        if let Some(e) = self.chan_ui.edit.as_mut() {
            let ctx = &self.ctx;
            let done = match e.page {
                Page::Overview => e.overview.as_mut().map(|d| d.preview_change()).is_some(),
                Page::Permissions => e.perms.as_mut().map(|d| d.preview_change(lose)).is_some(),
                _ => false,
            };
            if done && refuse {
                e.guard.refuse(ctx);
            }
            return done;
        }
        self.preview_role_draft(refuse) || self.preview_profile_draft() || self.preview_guild_unsaved(refuse)
    }

    /// Fenêtres des salons et messages de fin des actions (chaque image).
    pub(super) fn channel_admin_ui(&mut self, ui: &mut egui::Ui) {
        while let Some(n) = self.store.chan_admin.take_notice() {
            let text = match n {
                ChanNotice::Saved => tx::SAVED.get(self.lang).to_string(),
                ChanNotice::Deleted { name } => f::deleted(self.lang, name),
                // L'A2F se dit seule, comme dans « Paramètres du serveur ».
                ChanNotice::Failed { failure: ChanFailure::Problem(crate::state::Problem::MfaRequired), .. } => crate::i18n::table::admin::t::MFA_REQUIRED.get(self.lang).to_string(),
                ChanNotice::Failed { action, failure } => f::failed(self.lang, action_word(self.lang, action), failure_text(self.lang, &failure, self.h24())),
            };
            self.notify(ToastText::Text(text));
        }
        match self.store.chan_admin.take_done() {
            Some(ChanAction::Create) => {
                self.chan_ui.create = None;
                self.chan_ui.clone = None;
            }
            Some(ChanAction::Delete) => {
                self.chan_ui.delete = None;
                self.chan_ui.edit = None;
            }
            // Brouillons refaits d'après ce que Discord a enregistré.
            Some(ChanAction::Save) => {
                if let Some(e) = self.chan_ui.edit.as_mut() {
                    e.overview = None;
                    e.perms = None;
                }
            }
            _ => {}
        }
        if self.store.open_created_channel() {
            self.scroll_to_bottom = true;
        }
        self.create_channel_dialog(ui);
        self.clone_channel_dialog(ui);
        self.delete_channel_dialog(ui);
        self.edit_window(ui);
    }

    fn edit_window(&mut self, ui: &mut egui::Ui) {
        let Some(channel) = self.chan_ui.edit.as_ref().map(|e| e.channel) else { return };
        // Salon supprimé, ou droit perdu : la fenêtre se ferme.
        let exists = self.store.channel_exists(channel) || self.store.voice.channel(channel).is_some();
        if !exists || !self.store.can_edit_channel(channel) {
            self.close_channel_settings();
            return;
        }
        let modal_open = self.chan_ui.delete.is_some() || self.chan_ui.create.is_some() || self.chan_ui.clone.is_some() || self.servers.invites.is_open();
        // Une liste déroulante ou un menu ouvert la prend avant : le premier Échap le ferme, le second la fenêtre.
        if !modal_open && !egui::Popup::is_any_open(ui.ctx()) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) && self.request_close_channel_settings(ui.ctx()) {
            return;
        }
        if self.chan_ui.edit.as_ref().is_some_and(|e| e.guard.warned)
            && self.channel_draft_page().is_none()
            && let Some(e) = self.chan_ui.edit.as_mut()
        {
            e.guard.clear();
        }
        let t = self.theme.clone();
        let g = SETTINGS_WINDOW;
        let screen = ui.ctx().content_rect();
        // Plein écran par-dessus l'application (`shell`).
        let size = screen.size();
        let frame = egui::Frame::new().fill(shell::page_fill(&t));
        let mut close = false;
        egui::Window::new(tx::EDIT_CHANNEL.get(self.lang))
            .id(Id::unique("modifier-salon"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .frame(frame)
            .show(ui.ctx(), |ui| {
                crate::ui::motion::pop_window(ui);
                ui.set_min_size(size);
                ui.set_max_size(size);
                if !shell::wide(ui.ctx()) {
                    egui::Frame::new().inner_margin(g.inner_margin()).show(ui, |ui| {
                        let inner = size - g.inner_margin().sum();
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        if self.chan_ui.edit.as_ref().is_some_and(|e| e.nav_shown) {
                            self.edit_nav(ui, &t);
                        } else {
                            if ui.add(form::page(&t, tx::ALL_PAGES.get(self.lang))).clicked()
                                && let Some(e) = self.chan_ui.edit.as_mut()
                            {
                                e.nav_shown = true;
                            }
                            self.edit_page(ui, &t);
                        }
                    });
                    return;
                }
                let full = ui.max_rect();
                let zones = shell::layout(full, &t);
                shell::backdrop(ui, &t, full, &zones);
                ui.scope_builder(egui::UiBuilder::new().max_rect(zones.nav).layout(Layout::top_down(Align::Min)), |ui| self.edit_nav(ui, &t));
                ui.scope_builder(egui::UiBuilder::new().max_rect(zones.page).layout(Layout::top_down(Align::Min)), |ui| {
                    ui.set_max_size(zones.page.size());
                    shell::page_style(ui, &t);
                    self.edit_page(ui, &t);
                });
                close = shell::close_button(ui, &t, self.lang, zones.close);
            });
        if close {
            self.request_close_channel_settings(ui.ctx());
        }
    }

    /// Fermeture forcée (salon supprimé, droit perdu, autre fenêtre à ouvrir) : le brouillon est jeté.
    fn close_channel_settings(&mut self) {
        self.chan_ui.edit = None;
        self.store.chan_admin.forget();
    }

    /// Page qui porte un brouillon non enregistré (vue d'ensemble ou permissions), sinon `None` ;
    /// la page affichée passe la première. Un enregistrement en vol ne retient rien.
    pub(super) fn channel_draft_page(&self) -> Option<Page> {
        let e = self.chan_ui.edit.as_ref()?;
        if self.store.chan_admin.pending(ChanAction::Save) {
            return None;
        }
        let pages = [(Page::Overview, e.overview.as_ref().is_some_and(|d| !d.patch().is_empty())), (Page::Permissions, e.perms.as_ref().is_some_and(permissions::Draft::changed))];
        pages.iter().find(|(p, dirty)| *dirty && *p == e.page).or_else(|| pages.iter().find(|(_, dirty)| *dirty)).map(|(p, _)| *p)
    }

    /// Demande de fermeture (Échap, croix, « X ») : refusée s'il reste un brouillon, auquel cas la
    /// fenêtre revient à la page qui le porte, liste des pages cachée, et sa barre tremble.
    /// `true` si la fenêtre est fermée.
    fn request_close_channel_settings(&mut self, ctx: &egui::Context) -> bool {
        let Some(page) = self.channel_draft_page() else {
            self.close_channel_settings();
            return true;
        };
        if let Some(e) = self.chan_ui.edit.as_mut() {
            e.page = page;
            e.nav_shown = false;
            e.guard.refuse(ctx);
        }
        false
    }

    /// Pages proposées pour ce salon, selon ses permissions et son type.
    fn edit_pages(&self, channel: u64) -> Vec<Page> {
        // Salon vocal : ses dérogations vivent avec le vocal, seule la vue d'ensemble est proposée.
        if self.store.voice.channel(channel).is_some() {
            return vec![Page::Overview];
        }
        let category = self.store.guilds.iter().flat_map(|g| g.channels.iter()).any(|c| c.id == channel && c.kind == ChannelKind::Category);
        let mut pages = vec![Page::Overview];
        if self.store.can_edit_overwrites(channel) {
            pages.push(Page::Permissions);
        }
        if !category {
            pages.push(Page::Invites);
        }
        if !category && integrations::available(self, channel) {
            pages.push(Page::Integrations);
        }
        pages
    }

    fn edit_nav(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let Some((channel, current)) = self.chan_ui.edit.as_ref().map(|e| (e.channel, e.page)) else { return };
        let (name, category) = self
            .store
            .guilds
            .iter()
            .flat_map(|g| g.channels.iter())
            .find(|c| c.id == channel)
            .map(|c| (c.name.clone(), c.kind == ChannelKind::Category))
            .unwrap_or_default();
        let voice = self.store.voice.channel(channel).map(|c| c.name.clone());
        let head = match &voice {
            Some(v) => v.clone(),
            None if category => name,
            None => format!("#{name}"),
        };
        // Mêmes lignes que la colonne des paramètres utilisateur (`settings::nav`).
        ui.spacing_mut().item_spacing.y = (t.spacing.item_y / 2.0).round();
        ui.add_space(t.spacing.item_x);
        shell::nav_title(ui, t, &head);
        let mut go = None;
        for p in self.edit_pages(channel) {
            if entry_row(ui, t, p.icon(), p.title().get(lang), None, None, current == p).clicked() {
                go = Some(p);
            }
        }
        // La suppression demande de retaper le nom : celui d'un salon vocal n'est pas dans cette liste.
        let mut ask_delete = false;
        if voice.is_none() {
            shell::nav_divider(ui, t);
            let del = if category { tx::DELETE_CATEGORY } else { tx::DELETE_CHANNEL };
            ask_delete = entry_row(ui, t, Icon::Trash, del.get(lang), None, Some(t.colors.danger), false).clicked();
        }
        // « Intégrations » ferme la fenêtre : refusé comme Échap tant qu'un brouillon est sale.
        if go == Some(Page::Integrations) && self.channel_draft_page().is_some() {
            let ctx = ui.ctx().clone();
            self.request_close_channel_settings(&ctx);
            go = None;
        }
        if let Some(p) = go
            && let Some(e) = self.chan_ui.edit.as_mut()
        {
            e.page = p;
            e.nav_shown = false;
        }
        if ask_delete {
            self.ask_delete_channel(channel);
        }
    }

    fn edit_page(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let Some((channel, mut page)) = self.chan_ui.edit.as_ref().map(|e| (e.channel, e.page)) else { return };
        // Page devenue indisponible (permission perdue) : vue d'ensemble.
        if !self.edit_pages(channel).contains(&page) {
            page = Page::Overview;
        }
        if shell::header(ui, t, lang, page.title().get(lang)) {
            self.request_close_channel_settings(ui.ctx());
        }
        if self.chan_ui.edit.is_none() {
            return;
        }
        // La demande refusée a pu changer de page : la page affichée est celle du brouillon.
        let page = self.chan_ui.edit.as_ref().map_or(page, |e| e.page);
        // Bandeau d'enregistrement fixé en bas : visible quelle que soit la longueur de la page.
        let dirty = self.chan_ui.edit.as_ref().is_some_and(|e| match page {
            Page::Overview => e.overview.as_ref().is_some_and(|d| !d.patch().is_empty()),
            Page::Permissions => e.perms.as_ref().is_some_and(permissions::Draft::changed),
            _ => false,
        });
        // Calqués : la barre flotte au bas de la page, dessinée dans la zone de défilement.
        if dirty && !t.calque() {
            egui::Panel::bottom(if page == Page::Overview { "barre-salon-vue" } else { "barre-salon-permissions" }).frame(egui::Frame::new()).resizable(false).show(ui, |ui| match page {
                Page::Overview => self.overview_bar(ui, t, channel),
                Page::Permissions => self.permissions_bar(ui, t, channel),
                _ => {}
            });
        }
        egui::ScrollArea::vertical().id_salt(("modifier-salon-page", page as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(shell::page_width(t)));
            match page {
                Page::Overview => self.channel_overview(ui, t, channel),
                Page::Permissions => self.channel_permissions(ui, t, channel),
                Page::Invites => self.channel_invites(ui, t, channel),
                // Renvoi vers les webhooks de « Paramètres du serveur ».
                Page::Integrations => integrations::open(self, channel),
            }
            shell::page_end(ui);
            if dirty && t.calque() {
                match page {
                    Page::Overview => self.overview_bar(ui, t, channel),
                    Page::Permissions => self.permissions_bar(ui, t, channel),
                    _ => {}
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{find, frame, offline_boot};
    use super::*;
    use crate::state::admin::channels::{ChanCmd, ChanEvent, Details};
    use crate::state::model::{Channel, Guild, Member, Overwrite, OverwriteKind, Role, User};
    use crate::state::{Cmd, Event, Permissions, Store};
    use std::sync::{Arc, Mutex};

    pub(super) const G: u64 = 100;
    pub(super) const ME: u64 = 1;
    pub(super) const CAT: u64 = 10;
    pub(super) const TEXT: u64 = 11;
    pub(super) const R_MOD: u64 = 200;

    #[derive(Clone, Default)]
    pub(super) struct Online(pub Arc<Mutex<Vec<Cmd>>>);

    impl crate::ui::Backend for Online {
        fn set_wake(&mut self, _: crate::ui::Wake) {}
        fn connect(&mut self, _: crate::account::Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn send(&mut self, cmds: Vec<Cmd>) {
            if let Ok(mut v) = self.0.lock() {
                v.extend(cmds);
            }
        }
    }

    /// Serveur dont je suis propriétaire : une catégorie, #général dedans.
    pub(super) fn app(net: Online) -> App {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut store = Store::new();
        let ch = |id, kind, parent, overwrites| Channel { id, name: if id == CAT { "Salons".into() } else { "général".into() }, kind, position: 0, parent, overwrites: Some(overwrites), slowmode: 0 };
        let deny = vec![Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: Permissions::SEND_MESSAGES }];
        let mut g = Guild::new(G, "Club".into(), vec![ch(CAT, ChannelKind::Category, None, deny.clone()), ch(TEXT, ChannelKind::Text, Some(CAT), Vec::new())]);
        g.owner_id = Some(ME);
        g.roles = vec![
            Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: Permissions::VIEW_CHANNEL, mentionable: false },
            Role { id: R_MOD, name: "Modération".into(), color: 0, position: 1, permissions: Permissions::NONE, mentionable: false },
        ];
        g.me = Some(Member::default());
        store.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![g], dms: Vec::new() });
        store.select_guild(G);
        store.take_commands();
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = App::with_context(ctx, offline_boot(Box::new(net), store, images));
        app.lang = Lang::Fr;
        app
    }

    /// Quelques images (fenêtres et fenêtres modales se placent d'après la précédente).
    pub(super) fn shown(a: &mut App) -> egui::FullOutput {
        frame(a, Vec::new());
        frame(a, Vec::new());
        frame(a, Vec::new())
    }

    pub(super) fn labels(out: &egui::FullOutput) -> Vec<String> {
        out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string))).collect()
    }

    /// Clic sur l'élément nommé exactement `label` (`click` accepte une
    /// partie du nom : « Supprimer » trouverait aussi le titre).
    pub(super) fn click_exact(a: &mut App, label: &str) {
        let out = shown(a);
        let at = out
            .platform_output
            .accesskit_update
            .as_ref()
            .and_then(|u| u.nodes.iter().filter(|(_, n)| n.label().is_some_and(|l| l == label)).find_map(|(_, n)| n.bounds()))
            .map(|b| egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .unwrap_or_else(|| panic!("« {label} » introuvable : {:?}", labels(&out)));
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(a, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(a, vec![button(false)]);
        frame(a, Vec::new());
    }

    pub(super) fn sent(net: &Online) -> Vec<ChanCmd> {
        net.0.lock().map(|mut v| v.drain(..).filter_map(|c| if let Cmd::ChannelAdmin(c) = c { Some(c) } else { None }).collect()).unwrap_or_default()
    }

    #[test]
    fn edit_overview_then_save_sends_only_changes() {
        let net = Online::default();
        let mut a = app(net.clone());
        assert!(a.show_channel_settings(TEXT, "vue"));
        assert_eq!(sent(&net), vec![ChanCmd::Load { channel_id: TEXT }]);
        a.store.apply(Event::ChannelAdmin(ChanEvent::Details(Details { id: TEXT, guild_id: Some(G), kind: 0, name: "général".into(), topic: "Bienvenue".into(), ..Details::default() })));
        let out = shown(&mut a);
        assert!(find(&out, tx::ANNOUNCEMENT.get(Lang::Fr)).is_some(), "page affichée : {:?}", labels(&out));
        assert!(find(&out, crate::i18n::table::s::t::NOTICE_TEXT.get(Lang::Fr)).is_none(), "rien de modifié");
        // Mode lent changé : le bandeau apparaît, l'enregistrement n'envoie que lui.
        if let Some(d) = a.chan_ui.edit.as_mut().and_then(|e| e.overview.as_mut()) {
            d.set_slowmode(30);
        }
        // Même texte et mêmes boutons que le serveur, le rôle et Profils.
        let out = shown(&mut a);
        assert!(crate::ui::tests::find_text(&out, crate::i18n::table::s::t::NOTICE_TEXT.get(Lang::Fr)).is_some(), "texte commun absent de la barre du salon : {:?}", labels(&out));
        for common in [crate::i18n::table::s::t::NOTICE_RESET, crate::i18n::table::s::t::NOTICE_SAVE] {
            assert!(find(&out, common.get(Lang::Fr)).is_some(), "« {} » absent de la barre du salon", common.get(Lang::Fr));
        }
        click_exact(&mut a, tx::SAVE.get(Lang::Fr));
        let cmds = sent(&net);
        let [ChanCmd::Modify { channel_id: TEXT, patch }] = cmds.as_slice() else { panic!("{cmds:?}") };
        assert_eq!((patch.slowmode, patch.name.clone(), patch.topic.clone()), (Some(30), None, None));
    }

    /// « Intégrations » ferme la fenêtre : avec un brouillon sale, le choix de la page est refusé.
    #[test]
    fn integrations_page_does_not_drop_a_dirty_draft() {
        let net = Online::default();
        let mut a = app(net);
        assert!(a.show_channel_settings(TEXT, "vue"));
        a.store.apply(Event::ChannelAdmin(ChanEvent::Details(Details { id: TEXT, guild_id: Some(G), kind: 0, name: "général".into(), ..Details::default() })));
        shown(&mut a);
        if let Some(d) = a.chan_ui.edit.as_mut().and_then(|e| e.overview.as_mut()) {
            d.set_slowmode(30);
        }
        click_exact(&mut a, tx::PAGE_INTEGRATIONS.get(Lang::Fr));
        let e = a.chan_ui.edit.as_ref().expect("la fenêtre reste ouverte");
        assert!(e.guard.warned, "la barre est avertie");
        assert_eq!(e.page, Page::Overview);
        assert!(e.overview.as_ref().is_some_and(|d| !d.patch().is_empty()), "brouillon intact");
        assert!(a.guild_settings.win.is_none(), "les webhooks ne se sont pas ouverts");
    }

    /// Un brouillon non enregistré retient la fenêtre (Échap, croix) : elle revient à la page qui le
    /// porte et la barre rougit ; « Réinitialiser » libère ; une fermeture forcée ferme toujours.
    #[test]
    fn unsaved_draft_holds_the_window_back() {
        use crate::ui::keys::tests::key;
        let esc = || vec![key(egui::Key::Escape, egui::Modifiers::NONE)];
        let net = Online::default();
        let mut a = app(net.clone());
        assert!(a.show_channel_settings(TEXT, "vue"));
        a.store.apply(Event::ChannelAdmin(ChanEvent::Details(Details { id: TEXT, guild_id: Some(G), kind: 0, name: "général".into(), ..Details::default() })));
        shown(&mut a);
        // Rien de modifié : Échap ferme.
        frame(&mut a, esc());
        assert!(a.chan_ui.edit.is_none(), "sans brouillon, Échap ferme");
        assert!(a.show_channel_settings(TEXT, "vue"));
        a.store.apply(Event::ChannelAdmin(ChanEvent::Details(Details { id: TEXT, guild_id: Some(G), kind: 0, name: "général".into(), ..Details::default() })));
        shown(&mut a);
        if let Some(d) = a.chan_ui.edit.as_mut().and_then(|e| e.overview.as_mut()) {
            d.set_slowmode(30);
        }
        // Depuis la page des permissions, Échap refuse et ramène à la vue d'ensemble.
        if let Some(e) = a.chan_ui.edit.as_mut() {
            e.page = Page::Permissions;
        }
        frame(&mut a, esc());
        let e = a.chan_ui.edit.as_ref().expect("la fenêtre reste ouverte");
        assert_eq!(e.page, Page::Overview);
        assert!(e.guard.warned, "la barre est avertie");
        assert!(e.overview.as_ref().is_some_and(|d| !d.patch().is_empty()), "brouillon intact");
        // « Réinitialiser » libère, puis Échap ferme.
        click_exact(&mut a, crate::i18n::table::s::t::NOTICE_RESET.get(Lang::Fr));
        assert!(a.chan_ui.edit.as_ref().is_some_and(|e| !e.guard.warned));
        frame(&mut a, esc());
        assert!(a.chan_ui.edit.is_none());
        // Fermeture forcée : brouillon sale, fenêtre fermée quand même.
        assert!(a.show_channel_settings(TEXT, "vue"));
        a.store.apply(Event::ChannelAdmin(ChanEvent::Details(Details { id: TEXT, guild_id: Some(G), kind: 0, name: "général".into(), ..Details::default() })));
        shown(&mut a);
        if let Some(d) = a.chan_ui.edit.as_mut().and_then(|e| e.overview.as_mut()) {
            d.set_slowmode(30);
        }
        a.close_channel_settings();
        assert!(a.chan_ui.edit.is_none());
    }

    /// Une liste déroulante ouverte prend Échap : la fenêtre reste, le second Échap la ferme.
    #[test]
    fn escape_closes_an_open_list_before_the_window() {
        use crate::ui::keys::tests::key;
        let esc = || vec![key(egui::Key::Escape, egui::Modifiers::NONE)];
        let mut a = app(Online::default());
        assert!(a.show_channel_settings(TEXT, "vue"));
        shown(&mut a);
        egui::Popup::open_id(&a.ctx, egui::Id::unique("liste-d-essai"));
        assert!(egui::Popup::is_any_open(&a.ctx));
        frame(&mut a, esc());
        assert!(a.chan_ui.edit.is_some(), "la liste ouverte prend Échap");
        egui::Popup::close_all(&a.ctx);
        frame(&mut a, esc());
        assert!(a.chan_ui.edit.is_none(), "sans liste ouverte, Échap ferme");
    }

    #[test]
    fn delete_needs_the_typed_name() {
        let net = Online::default();
        let mut a = app(net.clone());
        a.ask_delete_channel(TEXT);
        let out = shown(&mut a);
        assert!(labels(&out).iter().any(|l| l == tx::DELETE.get(Lang::Fr)), "{:?}", labels(&out));
        click_exact(&mut a, tx::DELETE.get(Lang::Fr));
        assert!(sent(&net).is_empty(), "nom pas encore saisi");
        a.type_delete_name("général");
        click_exact(&mut a, tx::DELETE.get(Lang::Fr));
        assert_eq!(sent(&net), vec![ChanCmd::Delete { channel_id: TEXT }]);
    }

    /// Liste des salons (phase 10, lot S) : un clic sur la catégorie la replie
    /// (écriture des réglages du compte), le salon ouvert reste visible ; le
    /// bouton « Fils » de l'en-tête ouvre son panneau.
    #[test]
    fn category_click_folds_and_threads_button_opens_its_panel() {
        use crate::state::usersettings::notif::Change;
        use crate::state::usersettings::AccountCmd;
        let net = Online::default();
        let mut a = app(net.clone());
        let out = shown(&mut a);
        assert!(labels(&out).iter().any(|l| l == "général"), "{:?}", labels(&out));
        click_exact(&mut a, "Salons : Replier la catégorie");
        let cmds: Vec<Cmd> = net.0.lock().map(|mut v| v.drain(..).collect()).unwrap_or_default();
        assert!(
            cmds.iter().any(|c| matches!(c, Cmd::Account(AccountCmd::PatchGuild { guild: Some(G), patch, .. }) if patch.change == Change::Collapsed(vec![(CAT, true)]))),
            "{cmds:?}"
        );
        let out = shown(&mut a);
        assert!(labels(&out).iter().any(|l| l == "Salons : Déplier la catégorie"), "{:?}", labels(&out));
        assert!(labels(&out).iter().any(|l| l == "général"), "le salon ouvert reste visible : {:?}", labels(&out));
        a.show_head_popup("fils");
        let out = shown(&mut a);
        let fr = |t: crate::i18n::Text| t.get(Lang::Fr);
        assert!(find(&out, fr(crate::i18n::table::threads::t::TAB_ARCHIVED)).is_some() && find(&out, fr(crate::i18n::table::threads::t::TAB_ACTIVE)).is_some(), "{:?}", labels(&out));
    }

    #[test]
    fn pages_follow_permissions_and_kind() {
        let a = app(Online::default());
        // Intégrations : renvoi vers les webhooks de « Paramètres du serveur ».
        assert_eq!(a.edit_pages(TEXT), vec![Page::Overview, Page::Permissions, Page::Invites, Page::Integrations]);
        assert_eq!(a.edit_pages(CAT), vec![Page::Overview, Page::Permissions]);
        assert_eq!(channel_link(G, TEXT), "https://discord.com/channels/100/11");
    }

    type OpenPage = fn(&mut App) -> bool;

    /// Les trois pages qui couvrent toute l'interface.
    fn full_pages() -> [(&'static str, OpenPage); 3] {
        [
            ("Paramètres", |a| {
                a.show_settings(crate::ui::settings::Page::Appearance);
                true
            }),
            ("Paramètres du serveur", |a| a.show_guild_settings(G, crate::ui::guild_settings::Page::Overview)),
            ("Modifier le salon", |a| a.show_channel_settings(TEXT, "vue")),
        ]
    }

    /// Le bouton du salon ouvert, dans la colonne des salons : un élément de dessous.
    fn is_channel_row(n: &egui::accesskit::Node) -> bool {
        n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("général"))
    }

    /// Une page plein écran couvre l'interface : un lecteur d'écran ne lit plus
    /// ce qui est dessous, il lit la page.
    #[test]
    fn a_full_page_hides_the_interface_below_from_screen_readers() {
        use crate::ui::a11y::tests::exposed;
        for (name, open) in full_pages() {
            let mut a = app(Online::default());
            a.open(Some(G), TEXT);
            let rows = |out: &egui::FullOutput| exposed(out).iter().filter(|(_, n)| is_channel_row(n)).count();
            let out = shown(&mut a);
            assert_eq!(rows(&out), 1, "{name} fermée : le salon est lu");
            let before = exposed(&out).len();
            assert!(open(&mut a), "{name} s'ouvre");
            let out = shown(&mut a);
            assert_eq!(rows(&out), 0, "{name} ouverte : le salon de dessous est encore lu");
            assert!(exposed(&out).len() > 10, "{name} : la page, elle, est lue ({} nœuds, {before} avant)", exposed(&out).len());
        }
    }

    /// Page plein écran ouverte : Tab et Maj+Tab restent dans ce qui se voit,
    /// jamais sur un élément caché dessous.
    #[test]
    fn tab_stays_in_a_full_page() {
        use crate::ui::keys::tests::key;
        use egui::{Key, Modifiers};
        for (name, open) in full_pages() {
            let mut a = app(Online::default());
            a.open(Some(G), TEXT);
            shown(&mut a);
            assert!(open(&mut a), "{name} s'ouvre");
            shown(&mut a);
            for (i, shift) in (0..80).map(|i| (i, i >= 40)) {
                let mods = if shift { Modifiers::SHIFT } else { Modifiers::NONE };
                let out = frame(&mut a, vec![key(Key::Tab, mods)]);
                let update = out.platform_output.accesskit_update.as_ref().expect("arbre d'accessibilité");
                let focused = update.nodes.iter().find(|(id, _)| *id == update.focus).map(|(_, n)| n);
                assert!(!focused.is_some_and(is_channel_row), "{name} : Tab n° {i} donne le clavier à un salon de dessous");
                let below = focused.is_some_and(|n| n.role() == egui::accesskit::Role::MultilineTextInput);
                assert!(!below, "{name} : Tab n° {i} donne le clavier au champ de message de dessous");
            }
        }
    }
}
