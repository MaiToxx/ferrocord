//! Fenêtres des serveurs (lot A1) : « Ajouter un serveur » (créer le mien,
//! depuis un modèle, rejoindre par une invitation), confirmation de
//! « Quitter le serveur », paramètres d'un dossier du rail ; messages de fin
//! de ces actions. L'état du rail (dossiers dépliés, glisser-déposer) vit
//! aussi ici, dans [`ServersUi`].

use super::invites_manage::InvitesUi;
use super::rail_dnd::RailDnd;
use super::{App, ToastText};
use crate::guild_icon::{IconPicker, Outcome, Picked};
use crate::i18n::table::guilds::{f, p, t as tx};
use crate::i18n::Lang;
use crate::state::guild_folders::{self, Edit, Item};
use crate::state::servers::{Failure, ServerAction, ServerNotice, NAME_MAX};
use crate::state::usersettings::schema::Folder;
use crate::state::usersettings::Refusal;
use super::form;
use crate::theme::icons::{self, Icon};
use crate::theme::Tokens;
use eframe::egui::{self, Color32, Id, Key, RichText};
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

/// Adresse de la découverte de serveurs (aucune route publique ne la donne
/// sans se faire passer pour le client officiel : ouverte dans le navigateur).
pub(super) const DISCOVERY_URL: &str = "https://discord.com/discovery";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Choose,
    Create,
    Template,
    Join,
}

pub(super) struct Dialog {
    pub page: Page,
    name: String,
    template: String,
    invite: String,
    icon: Option<Picked>,
    icon_tex: Option<egui::TextureHandle>,
    icon_failed: bool,
}

/// Paramètres d'un dossier ouverts : entrée, nom saisi, couleur.
pub(super) struct FolderEdit {
    pub entry: usize,
    pub name: String,
    pub color: Option<u64>,
}

/// Rail tel qu'affiché, refait seulement quand les dossiers ou les serveurs changent.
#[derive(Default)]
pub(super) struct RailCache {
    folders: Vec<Folder>,
    known: Vec<u64>,
    pub items: Vec<Item>,
    /// Taille de la liste complète (serveurs absents des réglages compris).
    pub entries: usize,
}

impl RailCache {
    pub(super) fn refresh(&mut self, folders: &[Folder], guilds: &[crate::state::model::Guild]) {
        if self.folders == folders && self.known.iter().copied().eq(guilds.iter().map(|g| g.id)) && !(self.items.is_empty() && !guilds.is_empty()) {
            return;
        }
        self.folders = folders.to_vec();
        self.known = guilds.iter().map(|g| g.id).collect();
        self.items = guild_folders::layout(&self.folders, &self.known);
        self.entries = guild_folders::missing(&self.folders, &self.known).len() + self.folders.len();
    }
}

#[derive(Default)]
pub(super) struct ServersUi {
    pub dnd: RailDnd,
    /// Dossiers dépliés (clé : [`folder_key`]).
    pub open_folders: HashSet<u64>,
    pub cache: RailCache,
    /// Amis en vocal par serveur (`rail_voice.rs`).
    pub voice: super::rail_voice::RailVoice,
    /// MP non lus en haut du rail (`rail_dms.rs`).
    pub dms: super::rail_dms::RailDms,
    pub dialog: Option<Dialog>,
    /// « Quitter le serveur » demandé : serveur à confirmer.
    pub leave: Option<u64>,
    pub folder_edit: Option<FolderEdit>,
    pub invites: InvitesUi,
    icon: Option<IconPicker>,
}

/// Clé d'un dossier, stable tant qu'il existe : son identifiant, ou son
/// premier serveur s'il n'en a pas.
pub(super) fn folder_key(id: Option<i64>, guilds: &[(u64, usize)]) -> u64 {
    id.map_or_else(|| guilds.first().map_or(0, |g| g.0), |i| i as u64)
}

pub(super) fn color_of(c: u64) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn action_word(lang: Lang, a: ServerAction) -> &'static str {
    match a {
        ServerAction::Join => tx::ACTION_JOIN.get(lang),
        ServerAction::Leave => tx::ACTION_LEAVE.get(lang),
        ServerAction::Create => tx::ACTION_CREATE.get(lang),
        ServerAction::Template => tx::ACTION_TEMPLATE.get(lang),
        ServerAction::Invite => tx::ACTION_INVITE.get(lang),
        ServerAction::Invites => tx::ACTION_INVITES.get(lang),
        ServerAction::Revoke => tx::ACTION_REVOKE.get(lang),
    }
}

pub(super) fn failure_text(lang: Lang, f: &Failure, h24: bool) -> String {
    match f {
        Failure::Problem(p) => super::words::problem(lang, p, h24),
        Failure::Captcha => tx::CAPTCHA.get(lang).to_string(),
        Failure::NotFound => tx::NOT_FOUND.get(lang).to_string(),
        Failure::InvitesDisabled => tx::INVITES_DISABLED.get(lang).to_string(),
    }
}

pub(super) fn notice_text(lang: Lang, n: &ServerNotice, h24: bool) -> String {
    match n {
        ServerNotice::Joined { name, verify: false } => f::joined(lang, name),
        ServerNotice::Joined { name, verify: true } => f::joined_verify(lang, name),
        ServerNotice::Left { name } => f::left(lang, name),
        // Un captcha se dit seul : il dit déjà quoi faire.
        ServerNotice::Failed { failure: Failure::Captcha, .. } => tx::CAPTCHA.get(lang).to_string(),
        ServerNotice::Failed { action, failure } => f::failed(lang, action_word(lang, *action), failure_text(lang, failure, h24)),
        ServerNotice::BadCode => tx::BAD_CODE.get(lang).to_string(),
        ServerNotice::Owner => tx::OWNER_CANNOT_LEAVE.get(lang).to_string(),
    }
}

/// Ligne d'option de la page de choix (préréglages calqués) : fond gris à 8 % (12 % au survol),
/// contour fin, rayon 8, icône à 16 du bord et flèche à 16 du bord droit.
fn option_row(ui: &mut egui::Ui, t: &Tokens, icon: Icon, text: &str) -> egui::Response {
    const HEIGHT: f32 = 72.0;
    const EDGE: f32 = 16.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEIGHT), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let k = crate::ui::motion::hover(ui.ctx(), resp.id, hot);
        let fill = crate::ui::motion::mix(t.tint_muted(), t.tint_subtle(), k);
        let radius = egui::CornerRadius::same(8);
        let p = ui.painter();
        p.rect_filled(rect, radius, fill);
        p.rect_stroke(rect, radius, egui::Stroke::new(1.0, t.colors.panel_border), egui::StrokeKind::Inside);
        let side = HEIGHT - 2.0 * EDGE;
        let slot = egui::Rect::from_min_size(egui::pos2(rect.left() + EDGE, rect.top() + EDGE), egui::Vec2::splat(side));
        icons::paint(icon, p, egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(Tokens::icon_side(t.typography.icon))), t.colors.text_strong);
        let galley = p.layout_no_wrap(text.to_owned(), crate::ui::fonts::demi_font(t.typography.body), t.colors.text_strong);
        p.galley(egui::pos2(slot.right() + EDGE, rect.center().y - galley.size().y / 2.0), galley, t.colors.text_strong);
        let arrow = Tokens::icon_side(t.typography.small);
        icons::paint(Icon::ChevronRight, p, egui::Rect::from_center_size(egui::pos2(rect.right() - EDGE - arrow / 2.0, rect.center().y), egui::Vec2::splat(arrow)), t.colors.muted);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl App {
    /// Ouvre « Ajouter un serveur » sur une page (rail, aperçu).
    pub(super) fn open_server_dialog(&mut self, page: Page) {
        let me = self.store.me.as_ref().map(|u| u.name.clone()).unwrap_or_default();
        let name: String = f::default_name(self.lang, &me).chars().take(NAME_MAX).collect();
        self.servers.dialog = Some(Dialog { page, name, template: String::new(), invite: String::new(), icon: None, icon_tex: None, icon_failed: false });
    }

    /// « Rejoindre un serveur » prérempli par un lien d'invitation (lot C6) :
    /// rejoindre reste un clic de l'utilisateur.
    pub(super) fn open_join_with(&mut self, code: &str) {
        self.open_server_dialog(Page::Join);
        if let Some(d) = self.servers.dialog.as_mut() {
            d.invite = code.to_string();
        }
    }

    /// Fenêtre « Ajouter un serveur », sur la page `page` (aperçu : « choisir », « creer », « modele », « rejoindre »).
    pub fn show_server_dialog(&mut self, page: &str) -> bool {
        let p = match page {
            "choisir" => Page::Choose,
            "creer" => Page::Create,
            "modele" => Page::Template,
            "rejoindre" => Page::Join,
            _ => return false,
        };
        self.open_server_dialog(p);
        true
    }

    /// Déplie le dernier dossier du rail (aperçu, tests) ; `false` s'il n'y en a pas.
    pub fn unfold_rail_folders(&mut self) -> bool {
        let known: Vec<u64> = self.store.guilds.iter().map(|g| g.id).collect();
        let items = guild_folders::layout(&self.store.account.snapshot().folders, &known);
        let Some(key) = items.iter().rev().find_map(|i| if let Item::Folder { id, guilds, .. } = i { Some(folder_key(*id, guilds)) } else { None }) else { return false };
        self.servers.open_folders.insert(key);
        true
    }

    /// Écrit une modification des dossiers du rail ; un refus est annoncé.
    pub(super) fn write_folders(&mut self, edit: Edit) {
        let known: Vec<u64> = self.store.guilds.iter().map(|g| g.id).collect();
        let seed = self.now_secs().wrapping_mul(1000).wrapping_add(u64::from(self.ctx.cumulative_frame_nr() as u32));
        match guild_folders::write(&mut self.store.account, &known, &edit, seed) {
            Ok(_) => {}
            Err(Refusal::Unknown) => self.notify(tx::FOLDERS_UNKNOWN),
            Err(Refusal::Busy) => self.notify(tx::FOLDERS_BUSY),
        }
    }

    /// Fenêtres des serveurs et messages de fin des actions (chaque image).
    pub(super) fn servers_ui(&mut self, ui: &mut egui::Ui) {
        while let Some(n) = self.store.servers.take_notice() {
            let text = notice_text(self.lang, &n, self.h24());
            self.notify(ToastText::Text(text));
        }
        if let Some(done) = self.store.servers.take_done()
            && matches!(done, ServerAction::Join | ServerAction::Create)
        {
            self.servers.dialog = None;
            self.scroll_to_bottom = true;
        }
        self.server_dialog(ui);
        self.leave_dialog(ui);
        self.folder_dialog(ui);
        self.invite_dialogs(ui);
        self.verification_dialog(ui);
    }

    fn poll_icon(&mut self) {
        let Some(out) = self.servers.icon.as_ref().and_then(IconPicker::poll) else { return };
        if let Some(d) = self.servers.dialog.as_mut() {
            match out {
                Outcome::Ready(p) => {
                    d.icon = Some(p);
                    d.icon_tex = None;
                    d.icon_failed = false;
                }
                Outcome::Unreadable => d.icon_failed = true,
            }
        }
    }

    fn pick_icon(&mut self) {
        let ctx = self.ctx.clone();
        let picker = self.servers.icon.get_or_insert_with(|| IconPicker::new(Arc::new(move || ctx.request_repaint())));
        #[cfg(windows)]
        picker.pick(tx::ICON_PICK.get(self.lang));
        #[cfg(not(windows))]
        let _ = picker;
    }

    /// Icône (aperçu) puis nom : partie commune de « Créer le mien » et du modèle.
    fn name_and_icon(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.clone();
        let lang = self.lang;
        let busy = self.servers.icon.as_ref().is_some_and(IconPicker::busy);
        let Some(d) = self.servers.dialog.as_mut() else { return false };
        let (mut pick, mut submit) = (false, false);
        ui.horizontal(|ui| {
            let side = t.layout.rail_button;
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
            match &d.icon {
                Some(p) => {
                    // Texture faite une fois par image choisie.
                    let tex = d.icon_tex.get_or_insert_with(|| ui.ctx().load_texture("icone-nouveau-serveur", p.image.clone(), egui::TextureOptions::LINEAR));
                    ui.painter().add(crate::images::textured(rect, t.r_rail(true), tex.id()));
                }
                None => {
                    ui.painter().rect_filled(rect, t.r_rail(true), t.colors.pill);
                    let font = egui::FontId::proportional(t.typography.rail);
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, super::util::initials(&d.name), font, t.colors.text_strong);
                }
            }
            ui.vertical(|ui| {
                if IconPicker::CAN_PICK {
                    pick = ui.add_enabled(!busy, form::page(&t, tx::ICON_PICK.get(lang))).clicked();
                }
                if d.icon.is_some() && ui.add(form::page(&t, tx::ICON_REMOVE.get(lang))).clicked() {
                    d.icon = None;
                    d.icon_tex = None;
                }
            });
        });
        if d.icon_failed {
            ui.label(RichText::new(tx::ICON_UNREADABLE.get(lang)).color(t.colors.danger));
        }
        ui.label(RichText::new(tx::SERVER_NAME.get(lang)).small().color(t.colors.muted));
        let field = ui.add(crate::ui::widgets::field_edit(&t, egui::TextEdit::singleline(&mut d.name).char_limit(NAME_MAX).desired_width(f32::INFINITY)));
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if pick {
            self.pick_icon();
        }
        submit
    }

    fn server_dialog(&mut self, ui: &mut egui::Ui) {
        if self.servers.dialog.is_none() {
            return;
        }
        self.poll_icon();
        let t = self.theme.clone();
        let lang = self.lang;
        let mut close = false;
        let Some(page) = self.servers.dialog.as_ref().map(|d| d.page) else { return };
        let title = match page {
            Page::Choose | Page::Create | Page::Template => tx::CREATE_SERVER,
            Page::Join => tx::JOIN_SERVER,
        };
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.0);
        let id = Id::unique("ajouter-serveur");
        if t.calque() {
            close |= self.server_dialog_calque(ui, &t, page, id, width);
        } else {
            // Gabarit commun (titre et croix) ; chaque page garde ses actions.
            let modal = crate::ui::widgets::sheet(ui.ctx(), &t, id, width, title.get(lang), crate::i18n::t::CLOSE_TIP.get(lang), |ui| {
                crate::ui::settings::shell::page_style(ui, &t);
                match page {
                    Page::Choose => close |= self.page_choose(ui),
                    Page::Create => close |= self.page_create(ui),
                    Page::Template => close |= self.page_template(ui),
                    Page::Join => close |= self.page_join(ui),
                }
            });
            close |= modal.closed;
        }
        if close {
            self.servers.dialog = None;
        }
    }

    /// Fenêtre « Ajouter un serveur » des préréglages calqués : la page de choix a la tête centrée,
    /// les lignes d'option et le pied en colonne du client ; les autres pages passent par
    /// [`crate::ui::widgets::modal`], leur bouton principal au bout du pied et « Retour » en lien.
    /// Rend `true` quand la fenêtre se ferme.
    fn server_dialog_calque(&mut self, ui: &mut egui::Ui, t: &Tokens, page: Page, id: Id, width: f32) -> bool {
        use crate::ui::widgets::{button, modal, sheet_centered, Kind};
        let lang = self.lang;
        let close_tip = crate::i18n::t::CLOSE_TIP.get(lang);
        if page == Page::Choose {
            let out = sheet_centered(ui.ctx(), t, id, width, tx::CREATE_SERVER.get(lang), tx::CREATE_TIP.get(lang), close_tip, |ui| self.choose_calque(ui, t));
            return out.closed;
        }
        // Ce que le contenu apprend au pied : Entrée et « on peut valider ».
        let (enter, ok) = (Cell::new(false), Cell::new(false));
        let (busy, yes_text, title) = match page {
            Page::Create => (self.store.servers.pending(ServerAction::Create), tx::CREATE, tx::CREATE_SERVER),
            Page::Template => (self.store.servers.pending(ServerAction::Create), tx::CREATE, tx::CREATE_SERVER),
            _ => (self.store.servers.pending(ServerAction::Join), tx::JOIN, tx::JOIN_SERVER),
        };
        let (mut yes, mut back) = (false, false);
        let out = modal(
            ui.ctx(),
            t,
            id,
            width,
            title.get(lang),
            close_tip,
            |ui| {
                crate::ui::settings::shell::page_style(ui, t);
                let (e, o) = match page {
                    Page::Template => self.template_body(ui),
                    Page::Join => self.join_body(ui),
                    _ => self.create_body(ui),
                };
                enter.set(e);
                ok.set(o);
            },
            |ui| {
                yes = ui.add_enabled_ui(ok.get(), |ui| button(ui, t, Kind::Primary, yes_text.get(lang))).inner.clicked();
                back = button(ui, t, Kind::Link, tx::BACK.get(lang)).clicked();
                if busy {
                    crate::ui::spinner::spinner(ui);
                }
            },
        );
        match page {
            Page::Template => self.template_apply(yes, back, enter.get(), ok.get()),
            Page::Join => self.join_apply(yes, back, enter.get(), ok.get()),
            _ => self.create_apply(yes, back, enter.get(), ok.get()),
        }
        out.closed
    }

    /// Page de choix des préréglages calqués : deux lignes d'option, puis le pied en colonne
    /// (la question et le bouton pleine largeur « Rejoindre un serveur »).
    fn choose_calque(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        use crate::ui::widgets::{button_wide, footer_scope, Kind};
        let lang = self.lang;
        ui.add_space(24.0);
        if option_row(ui, t, Icon::PlusCircle, tx::CREATE_MY_OWN.get(lang)).clicked() {
            self.set_page(Page::Create);
        }
        if option_row(ui, t, Icon::Apps, tx::FROM_TEMPLATE.get(lang)).clicked() {
            self.set_page(Page::Template);
        }
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(tx::HAVE_INVITE.get(lang)).family(crate::ui::fonts::demi()).size(t.typography.title).color(t.colors.text_strong));
            ui.add_space(8.0);
            let width = ui.available_width();
            if footer_scope(ui, |ui| button_wide(ui, t, Kind::Secondary, tx::JOIN_SERVER.get(lang), width)).clicked() {
                self.set_page(Page::Join);
            }
            if ui.link(tx::DISCOVER.get(lang)).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(DISCOVERY_URL));
            }
        });
    }

    fn set_page(&mut self, p: Page) {
        if let Some(d) = self.servers.dialog.as_mut() {
            d.page = p;
        }
    }

    fn page_choose(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.clone();
        let lang = self.lang;
        ui.label(RichText::new(tx::CREATE_TIP.get(lang)).color(t.colors.muted));
        let wide = |ui: &mut egui::Ui, text: &str| ui.add_sized([ui.available_width(), t.layout.button_height], egui::Button::new(text.to_string())).clicked();
        if wide(ui, tx::CREATE_MY_OWN.get(lang)) {
            self.set_page(Page::Create);
        }
        if wide(ui, tx::FROM_TEMPLATE.get(lang)) {
            self.set_page(Page::Template);
        }
        ui.separator();
        ui.label(RichText::new(tx::HAVE_INVITE.get(lang)).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
        if wide(ui, tx::JOIN_SERVER.get(lang)) {
            self.set_page(Page::Join);
        }
        if ui.link(tx::DISCOVER.get(lang)).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(DISCOVERY_URL));
        }
        ui.button(tx::CANCEL.get(lang)).clicked()
    }

    /// Contenu de « Créer le mien » : icône et nom. Rend (Entrée dans le champ, on peut valider).
    fn create_body(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let enter = self.name_and_icon(ui);
        let busy = self.store.servers.pending(ServerAction::Create);
        let Some(d) = self.servers.dialog.as_ref() else { return (false, false) };
        let ok = (crate::state::servers::NAME_MIN..=NAME_MAX).contains(&d.name.trim().chars().count()) && !busy;
        (enter, ok)
    }

    /// Fin de « Créer le mien » : « Créer » (ou Entrée) lance la création, « Retour » revient au choix.
    fn create_apply(&mut self, yes: bool, back: bool, enter: bool, ok: bool) {
        if (yes || (enter && ok))
            && let Some(d) = self.servers.dialog.as_ref()
        {
            let (name, icon) = (d.name.clone(), d.icon.as_ref().map(|p| p.data_uri.clone()));
            self.store.create_guild(&name, icon);
        }
        if back {
            self.set_page(Page::Choose);
        }
    }

    fn page_create(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.clone();
        let lang = self.lang;
        let (enter, ok) = self.create_body(ui);
        let busy = self.store.servers.pending(ServerAction::Create);
        let (mut yes, mut back) = (false, false);
        ui.horizontal(|ui| {
            yes = ui.add_enabled(ok, form::page_accent(&t, tx::CREATE.get(lang))).clicked();
            back = ui.add(form::page(&t, tx::BACK.get(lang))).clicked();
            if busy {
                crate::ui::spinner::spinner(ui);
            }
        });
        self.create_apply(yes, back, enter, ok);
        false
    }

    /// Contenu de « Depuis un modèle » : lien du modèle, aperçu, puis icône et nom une fois le
    /// modèle connu. Rend (Entrée dans le champ du nom, on peut valider).
    fn template_body(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let t = self.theme.clone();
        let lang = self.lang;
        let loading = self.store.servers.pending(ServerAction::Template);
        let creating = self.store.servers.pending(ServerAction::Create);
        let mut ask = false;
        if let Some(d) = self.servers.dialog.as_mut() {
            ui.label(RichText::new(tx::TEMPLATE_LINK.get(lang)).small().color(t.colors.muted));
            if t.calque() {
                // Champ de 40 et bouton centré sur lui : posés de droite à gauche, le champ prend le reste.
                crate::ui::widgets::field_row(ui, &t, |ui| {
                    let mut asked = false;
                    if loading {
                        crate::ui::spinner::spinner(ui);
                    }
                    asked |= ui.add_enabled(!loading && !d.template.trim().is_empty(), form::page(&t, tx::PREVIEW.get(lang))).clicked();
                    let edit = egui::TextEdit::singleline(&mut d.template).hint_text(tx::TEMPLATE_HINT.get(lang)).desired_width(f32::INFINITY);
                    let field = ui.add(crate::ui::widgets::field_edit(&t, edit));
                    asked |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !d.template.trim().is_empty();
                    ask = asked;
                });
            } else {
                ui.horizontal(|ui| {
                    let field = ui.add(crate::ui::widgets::field_edit(&t, egui::TextEdit::singleline(&mut d.template).hint_text(tx::TEMPLATE_HINT.get(lang)).desired_width(ui.available_width() * 0.7)));
                    ask = ui.add_enabled(!loading && !d.template.trim().is_empty(), form::page(&t, tx::PREVIEW.get(lang))).clicked();
                    ask |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !d.template.trim().is_empty();
                    if loading {
                        crate::ui::spinner::spinner(ui);
                    }
                });
            }
        }
        if ask && let Some(code) = self.servers.dialog.as_ref().map(|d| d.template.clone()) {
            self.store.load_template(&code);
        }
        let preview = self.store.servers.template.clone();
        if let Some(tp) = &preview {
            egui::Frame::new().fill(t.colors.bg1).corner_radius(t.r_embed()).inner_margin(t.embed_margin()).show(ui, |ui| {
                ui.label(RichText::new(&tp.name).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
                if !tp.description.is_empty() {
                    ui.label(RichText::new(&tp.description).color(t.colors.text));
                }
                ui.label(RichText::new(p::used(lang, tp.usage_count)).small().color(t.colors.faint));
                if !tp.channels.is_empty() {
                    ui.label(RichText::new(tx::TEMPLATE_CHANNELS.get(lang)).small().family(crate::ui::fonts::demi()).strong().color(t.colors.muted));
                    ui.label(RichText::new(tp.channels.join(", ")).small().color(t.colors.muted));
                }
            });
        }
        let mut enter = false;
        if preview.is_some() {
            enter = self.name_and_icon(ui);
        }
        let Some(d) = self.servers.dialog.as_ref() else { return (false, false) };
        let ok = preview.is_some() && !creating && (crate::state::servers::NAME_MIN..=NAME_MAX).contains(&d.name.trim().chars().count());
        (enter, ok)
    }

    /// Fin de « Depuis un modèle » : création à partir du modèle, ou retour au choix.
    fn template_apply(&mut self, yes: bool, back: bool, enter: bool, ok: bool) {
        let preview = self.store.servers.template.clone();
        if (yes || (enter && ok))
            && let (Some(tp), Some(d)) = (&preview, self.servers.dialog.as_ref())
        {
            let (name, icon) = (d.name.clone(), d.icon.as_ref().map(|p| p.data_uri.clone()));
            self.store.create_from_template(&tp.code, &name, icon);
        }
        if back {
            self.store.servers.template = None;
            self.set_page(Page::Choose);
        }
    }

    fn page_template(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.clone();
        let lang = self.lang;
        let creating = self.store.servers.pending(ServerAction::Create);
        let (enter, ok) = self.template_body(ui);
        let (mut yes, mut back) = (false, false);
        ui.horizontal(|ui| {
            yes = ui.add_enabled(ok, form::page_accent(&t, tx::CREATE.get(lang))).clicked();
            back = ui.add(form::page(&t, tx::BACK.get(lang))).clicked();
            if creating {
                crate::ui::spinner::spinner(ui);
            }
        });
        self.template_apply(yes, back, enter, ok);
        false
    }

    /// Contenu de « Rejoindre un serveur » : le lien d'invitation. Rend (Entrée dans le champ, on
    /// peut valider).
    fn join_body(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let t = self.theme.clone();
        let lang = self.lang;
        let busy = self.store.servers.pending(ServerAction::Join);
        let Some(d) = self.servers.dialog.as_mut() else { return (false, false) };
        ui.label(RichText::new(tx::INVITE_LINK.get(lang)).small().color(t.colors.muted));
        let edit = egui::TextEdit::singleline(&mut d.invite).hint_text(tx::INVITE_HINT.get(lang)).desired_width(f32::INFINITY);
        let field = ui.add(crate::ui::widgets::field_edit(&t, edit));
        if !field.has_focus() && d.invite.is_empty() {
            field.request_focus();
        }
        ui.label(RichText::new(tx::JOIN_TIP.get(lang)).small().color(t.colors.faint));
        let ok = !busy && !d.invite.trim().is_empty();
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        (enter, ok)
    }

    /// Fin de « Rejoindre un serveur » : « Rejoindre » (ou Entrée) envoie l'invitation, « Retour »
    /// revient au choix.
    fn join_apply(&mut self, yes: bool, back: bool, enter: bool, ok: bool) {
        if (yes || (enter && ok))
            && let Some(code) = self.servers.dialog.as_ref().map(|d| d.invite.clone())
        {
            self.store.join_invite(&code);
        }
        if back {
            self.set_page(Page::Choose);
        }
    }

    fn page_join(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.clone();
        let lang = self.lang;
        let busy = self.store.servers.pending(ServerAction::Join);
        let (enter, ok) = self.join_body(ui);
        let (mut yes, mut back) = (false, false);
        ui.horizontal(|ui| {
            yes = ui.add_enabled(ok, form::page_accent(&t, tx::JOIN.get(lang))).clicked();
            back = ui.add(form::page(&t, tx::BACK.get(lang))).clicked();
            if busy {
                crate::ui::spinner::spinner(ui);
            }
        });
        self.join_apply(yes, back, enter, ok);
        false
    }

    /// Confirmation de « Quitter le serveur ».
    fn leave_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.servers.leave else { return };
        let Some(name) = self.store.guilds.iter().find(|g| g.id == id).map(|g| super::words::guild_name(self.lang, &g.name).to_string()) else {
            self.servers.leave = None;
            return;
        };
        let t = self.theme.clone();
        let lang = self.lang;
        let (mut yes, mut no) = (false, false);
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.0);
        let modal = crate::ui::widgets::modal(
            ui.ctx(),
            &t,
            Id::unique("quitter-serveur"),
            width,
            tx::LEAVE_SERVER.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                ui.add(egui::Label::new(RichText::new(f::leave_question(lang, &name)).color(t.colors.text)).wrap());
            },
            |ui| {
                yes = crate::ui::widgets::button(ui, &t, crate::ui::widgets::Kind::Danger, tx::LEAVE.get(lang)).clicked();
                no = crate::ui::widgets::button(ui, &t, crate::ui::widgets::Kind::Link, tx::CANCEL.get(lang)).clicked();
            },
        );
        if yes {
            self.store.leave_guild(id);
            self.servers.leave = None;
        } else if no || modal.closed {
            self.servers.leave = None;
        }
    }

    /// Paramètres d'un dossier : nom et couleur.
    fn folder_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(fe) = self.servers.folder_edit.as_mut() else { return };
        let t = self.theme.clone();
        let lang = self.lang;
        let (mut save, mut cancel) = (false, false);
        let (mut entered, mut saved) = (false, false);
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.0);
        let modal = crate::ui::widgets::modal(
            ui.ctx(),
            &t,
            Id::unique("dossier-serveurs"),
            width,
            tx::FOLDER_SETTINGS.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                crate::ui::settings::shell::page_style(ui, &t);
                let field = ui.add(crate::ui::widgets::field_edit(&t, egui::TextEdit::singleline(&mut fe.name).hint_text(tx::FOLDER_NAME_HINT.get(lang)).char_limit(NAME_MAX).desired_width(f32::INFINITY)));
                entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.horizontal(|ui| {
                    ui.label(tx::FOLDER_COLOR.get(lang));
                    // Couleur choisie par l'utilisateur (donnée du compte, pas du thème).
                    let current = fe.color.map_or(t.colors.accent, color_of);
                    let mut rgb = [current.r(), current.g(), current.b()];
                    if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
                        fe.color = Some((u64::from(rgb[0]) << 16) | (u64::from(rgb[1]) << 8) | u64::from(rgb[2]));
                    }
                    if fe.color.is_some() && ui.button(tx::FOLDER_DEFAULT_COLOR.get(lang)).clicked() {
                        fe.color = None;
                    }
                });
            },
            |ui| {
                use crate::ui::widgets::{button, Kind};
                saved = button(ui, &t, Kind::Primary, tx::SAVE.get(lang)).clicked();
                cancel = button(ui, &t, Kind::Link, tx::CANCEL.get(lang)).clicked();
            },
        );
        save |= entered || saved;
        if save {
            if let Some(fe) = self.servers.folder_edit.take() {
                let name = Some(fe.name).filter(|n| !n.trim().is_empty());
                self.write_folders(Edit::Settings { entry: fe.entry, name, color: fe.color });
            }
        } else if cancel || modal.closed {
            self.servers.folder_edit = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;
    use crate::ui::a11y::tests::nodes;
    use crate::ui::keys::tests::app;
    use crate::ui::tests::frame;
    use eframe::egui::accesskit::Role;

    /// Image posée : la fenêtre a eu le temps de prendre sa place.
    fn settled(app: &mut App) -> egui::FullOutput {
        let mut out = frame(app, Vec::new());
        for _ in 0..5 {
            out = frame(app, Vec::new());
        }
        out
    }

    fn rect_of(n: &egui::accesskit::Node) -> egui::Rect {
        let b = n.bounds().expect("nœud sans rectangle");
        egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))
    }

    /// Rectangle du nœud de ce rôle dont le nom est exactement `name`.
    fn named(out: &egui::FullOutput, role: Role, name: &str) -> Option<egui::Rect> {
        nodes(out).iter().find(|n| n.role() == role && (n.label() == Some(name) || n.value() == Some(name))).map(rect_of)
    }

    fn inputs(out: &egui::FullOutput) -> Vec<egui::Rect> {
        nodes(out).iter().filter(|n| n.role() == Role::TextInput).map(rect_of).collect()
    }

    fn open(preset: Preset, page: &str) -> (App, egui::FullOutput) {
        let mut a = app();
        // Le thème de départ est posé par la première image : on change de préréglage après.
        settled(&mut a);
        a.look.edited = preset.tokens();
        a.theme = preset.tokens().scaled();
        assert!(a.show_server_dialog(page));
        let out = settled(&mut a);
        (a, out)
    }

    /// Dans les préréglages calqués, « Créer » est au pied de la fenêtre (40 de haut, au bout, après
    /// « Retour ») et le champ du nom mesure 40 ; dans Rouille, les boutons restent sous le champ,
    /// « Créer » d'abord, et le champ garde sa hauteur d'avant.
    #[test]
    fn create_page_puts_its_buttons_in_the_footer_and_the_field_at_40() {
        let (a, out) = open(Preset::Sombre, "creer");
        assert!(a.theme.calque());
        let (yes, back) = (named(&out, Role::Button, "Créer").expect("« Créer »"), named(&out, Role::Button, "Retour").expect("« Retour »"));
        assert_eq!(yes.height(), 40.0, "bouton du pied");
        assert!(back.center().x < yes.center().x, "« Créer » au bout du pied");
        let field = inputs(&out);
        assert_eq!(field.len(), 1);
        assert_eq!(field[0].height(), 40.0, "champ du nom");
        assert!(yes.top() > field[0].bottom(), "le pied est sous le champ");

        let (_, out) = open(Preset::Rouille, "creer");
        let (yes, back) = (named(&out, Role::Button, "Créer").expect("« Créer »"), named(&out, Role::Button, "Retour").expect("« Retour »"));
        assert!(yes.center().x < back.center().x, "Rouille : « Créer » puis « Retour », comme avant ({yes:?} {back:?})");
        assert!(inputs(&out)[0].height() < 40.0, "Rouille garde son champ");
    }

    /// La page « Rejoindre » passe aussi par le pied, et son champ mesure 40 dans les calqués.
    #[test]
    fn join_page_follows_the_modal_footer() {
        let (_, out) = open(Preset::Sombre, "rejoindre");
        let yes = named(&out, Role::Button, "Rejoindre").expect("« Rejoindre »");
        let back = named(&out, Role::Button, "Retour").expect("« Retour »");
        assert_eq!(yes.height(), 40.0);
        assert!(back.center().x < yes.center().x);
        assert_eq!(inputs(&out)[0].height(), 40.0);
    }

    /// Page de choix des calqués : titre centré, deux lignes d'option larges, pied en colonne avec un
    /// bouton pleine largeur de 40 et plus de « Annuler » ; Rouille garde sa page d'avant.
    #[test]
    fn choose_page_has_option_rows_and_a_column_footer() {
        let (_, out) = open(Preset::Sombre, "choisir");
        let title = nodes(&out).iter().filter(|n| n.role() == Role::Label && (n.label() == Some("Créer un serveur") || n.value() == Some("Créer un serveur"))).map(rect_of).next().expect("titre");
        assert!((title.center().x - 550.0).abs() < 4.0, "titre centré : {title:?}");
        let own = named(&out, Role::Button, "Créer le mien").expect("ligne « Créer le mien »");
        let template = named(&out, Role::Button, "Depuis un modèle").expect("ligne « Depuis un modèle »");
        assert!(own.height() > 60.0 && own.width() > 300.0, "{own:?}");
        assert_eq!(own.width(), template.width());
        let join = named(&out, Role::Button, "Rejoindre un serveur").expect("« Rejoindre un serveur »");
        assert_eq!(join.height(), 40.0);
        assert!((join.width() - own.width()).abs() < 1.0, "bouton pleine largeur : {join:?} contre {own:?}");
        assert!(join.top() > template.bottom(), "le pied est sous les options");
        assert!(named(&out, Role::Button, "Annuler").is_none(), "la croix suffit");

        let (_, out) = open(Preset::Rouille, "choisir");
        assert!(named(&out, Role::Button, "Annuler").is_some(), "Rouille garde « Annuler »");
        assert!(named(&out, Role::Button, "Créer le mien").is_some_and(|r| r.height() < 60.0));
    }

    /// Un bouton plein de la connexion change d'aplat à l'appui dans les préréglages calqués
    /// (survol et appui du client), au lieu de rester figé ; il garde ses 44 de haut.
    #[test]
    fn login_button_changes_fill_when_pressed() {
        fn fill_of(out: &egui::FullOutput, min_width: f32) -> egui::Color32 {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.rect.width() >= min_width && r.fill != egui::Color32::TRANSPARENT => Some(r.fill),
                    _ => None,
                })
                .next_back()
                .expect("aplat du bouton")
        }
        for (preset, changes) in [(Preset::Sombre, true), (Preset::Clair, true), (Preset::Rouille, false)] {
            let t = preset.tokens().scaled();
            let ctx = egui::Context::default();
            crate::ui::fonts::install_quiet(&ctx);
            t.apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
            let run = |events: Vec<egui::Event>| {
                let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
                let mut height = 0.0;
                let mut out = ctx.run_ui(raw, |ui| {
                    height = crate::ui::login_form::primary_button(ui, &t, "Connexion", true).rect.height();
                });
                out.textures_delta.clear();
                (out, height)
            };
            let (_, _) = run(Vec::new());
            let (rest, height) = run(Vec::new());
            assert_eq!(height, t.layout.button_height, "{} : hauteur de la connexion", preset.key());
            let at = egui::pos2(100.0, 30.0);
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            run(vec![egui::Event::PointerMoved(at)]);
            let (down, _) = run(vec![press(true)]);
            let (a, b) = (fill_of(&rest, 200.0), fill_of(&down, 200.0));
            assert_eq!(a != b, changes, "{} : aplat au repos {a:?}, à l'appui {b:?}", preset.key());
        }
    }

    /// Lignes de code d'un fichier de `src/ui`, sans les commentaires ni les essais.
    fn code_lines(rel: &str) -> Vec<(usize, String)> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui").join(rel);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let end = text.find("#[cfg(test)]\nmod tests").unwrap_or(text.len());
        text[..end].lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")).map(|(n, l)| (n + 1, l.to_string())).collect()
    }

    fn all_ui_files() -> Vec<String> {
        fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut out = Vec::new();
        walk(&base, &base, &mut out);
        out
    }

    /// Garde de source : les fenêtres n'ont plus de champ d'egui posé tel quel (ils passent par
    /// `field_edit` ou `field_area`), plus de `small_button`, et les boutons à fond d'accent ou de
    /// danger d'egui ne restent que là où ils sont la version hors préréglages calqués.
    #[test]
    fn windows_use_the_theme_fields_and_buttons() {
        for file in ["guild_create.rs", "channel_settings/dialogs.rs", "modal.rs", "threads.rs", "polls.rs", "events.rs", "moderation.rs", "commands.rs"] {
            for (n, line) in code_lines(file) {
                assert!(!line.contains("ui.add(egui::TextEdit::"), "{file}:{n} : champ d'egui posé tel quel");
            }
        }
        for file in all_ui_files() {
            for (n, line) in code_lines(&file) {
                assert!(!line.contains(".small_button("), "{file}:{n} : small_button (voir widgets::compact)");
                let plain_fill = line.contains("Button::new(") && (line.contains(".fill(t.colors.accent)") || line.contains(".fill(t.danger_fill())") || line.contains(".fill(self.t.colors.accent)"));
                let allowed = ["form.rs", "login_form.rs", "video/mod.rs", "streamer_banner.rs"].contains(&file.as_str());
                assert!(!plain_fill || allowed, "{file}:{n} : bouton plein d'egui (voir widgets::button)");
            }
        }
        for file in ["threads.rs", "polls.rs"] {
            for (n, line) in code_lines(file) {
                assert!(!(line.contains("Button::new(") && line.contains(".small()")), "{file}:{n} : bouton au texte de 12");
            }
        }
    }
}
