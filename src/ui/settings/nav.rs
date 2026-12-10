//! Colonne de navigation des Paramètres, à la façon de Discord : en-tête du
//! compte (avatar, nom, « Modifier les profils »), champ de recherche à
//! loupe, entrées précédées d'une icône et rangées par groupes, entrée
//! ouverte dépliée en sous-entrées le long d'un trait vertical, pied de
//! version.
//!
//! Une sous-entrée mène à une page (« Compte » réunit Mon compte, Profils,
//! Statut…) ou à une section de la page (repère de défilement, `shell`).
//! Rien n'est mémorisé sur le dépliage : l'entrée ouverte est celle de la
//! page affichée, d'où qu'on l'ait ouverte.

use super::{shell, Page};
use crate::i18n::table::audio::t as au;
use crate::i18n::table::install::t as it;
use crate::i18n::table::s::t as st;
use crate::i18n::table::s2::t as s2;
use crate::i18n::{Lang, Text};
use crate::theme::{client_grey_pct, icons, icons::Icon, Preset, Tokens};
use crate::ui::App;
use eframe::egui::{self, Color32, Rect, RichText, Sense};

/// Sous-entrée d'une entrée dépliée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Sub {
    pub label: Text,
    pub page: Page,
    /// Titre de la section visée dans la page ; `None` : le haut de la page.
    pub anchor: Option<Text>,
}

/// Entrée de la colonne.
#[derive(Clone, Copy, Debug)]
pub(in crate::ui) struct Entry {
    pub icon: Icon,
    /// Libellé propre à la colonne ; `None` : le titre de la page.
    pub title: Option<Text>,
    /// Page ouverte par l'entrée.
    pub page: Page,
    pub subs: &'static [Sub],
    /// Pastille à droite du libellé (« NOUVEAU » dans Discord).
    pub badge: Option<Text>,
}

const fn entry(icon: Icon, page: Page, subs: &'static [Sub]) -> Entry {
    Entry { icon, title: None, page, subs, badge: None }
}

/// Sous-entrée qui ouvre une autre page.
const fn to(page: Page, label: Text) -> Sub {
    Sub { label, page, anchor: None }
}

/// Sous-entrée qui mène à la section `title` de `page`.
const fn at(page: Page, title: Text) -> Sub {
    Sub { label: title, page, anchor: Some(title) }
}

impl Entry {
    pub fn title(&self) -> Text {
        self.title.unwrap_or(self.page.title())
    }

    /// La page `page` est celle de l'entrée ou d'une de ses sous-entrées.
    pub fn holds(&self, page: Page) -> bool {
        self.page == page || self.subs.iter().any(|s| s.page == page)
    }
}


/// Groupes de la colonne, dans l'ordre de Discord ; `None` : groupe sans titre.
pub(in crate::ui) const GROUPS: &[(Option<Text>, &[Entry])] = &[
    (
        None,
        &[
            Entry {
                icon: Icon::User,
                title: Some(st::NAV_ACCOUNT),
                page: Page::MyAccount,
                subs: &[
                    to(Page::MyAccount, st::SUB_ACCOUNT_INFO),
                    to(Page::Profile, st::PAGE_PROFILE),
                    to(Page::Status, st::PAGE_STATUS),
                    Sub { label: st::SUB_PASSWORD, page: Page::MyAccount, anchor: Some(st::IN_DISCORD_ONLY) },
                    to(Page::Devices, st::PAGE_DEVICES),
                    to(Page::Connections, st::PAGE_CONNECTIONS),
                ],
                badge: None,
            },
            entry(Icon::ShieldLock, Page::DataPrivacy, &[at(Page::DataPrivacy, s2::SEC_DATA_USE), at(Page::DataPrivacy, crate::i18n::table::offline::t::SECTION)]),
            entry(
                Icon::ChatShield,
                Page::Privacy,
                &[at(Page::Privacy, st::SECTION_DMS), at(Page::Privacy, st::FRIEND_REQUESTS), at(Page::Privacy, st::EXPLICIT_FILTER), at(Page::Privacy, crate::i18n::table::nd::t::SAFETY)],
            ),
            entry(
                Icon::Bell,
                Page::Notifications,
                &[
                    at(Page::Notifications, crate::i18n::table::notify::t::SECTION_DESKTOP),
                    at(Page::Notifications, crate::i18n::table::journal::t::KW_SECTION),
                    at(Page::Notifications, st::SERVER_NOTIFICATIONS),
                    at(Page::Notifications, st::SECTION_ACCOUNT_NOTIFICATIONS),
                ],
            ),
        ],
    ),
    (Some(st::GROUP_BILLING), &[entry(Icon::Nitro, Page::Billing, &[])]),
    (
        Some(st::GROUP_EXPERIENCE),
        &[
            entry(
                Icon::Mic,
                Page::Voice,
                &[at(Page::Voice, au::SEC_VOICE), at(Page::Voice, au::SEC_TEST), at(Page::Voice, au::SEC_MODE), at(Page::Voice, au::SEC_PROCESSING), at(Page::Voice, au::SEC_VIDEO), at(Page::Voice, au::SEC_SHARE), at(Page::Voice, au::SEC_DUCK)],
            ),
            entry(Icon::Palette, Page::Appearance, &[]),
            entry(Icon::Accessibility, Page::Accessibility, &[at(Page::Accessibility, s2::SEC_MOTION), at(Page::Accessibility, s2::SEC_SCROLL), at(Page::Accessibility, s2::SEC_COLORS), at(Page::Accessibility, s2::SEC_TEXT)]),
            entry(
                Icon::Media,
                Page::TextImages,
                &[at(Page::TextImages, st::SECTION_MEDIA), at(Page::TextImages, st::SECTION_EMBEDS), at(Page::TextImages, st::SECTION_EMOJI), at(Page::TextImages, st::SECTION_COMMANDS)],
            ),
            entry(Icon::Keyboard, Page::Keybinds, &[at(Page::Keybinds, crate::i18n::table::nav::t::SHORTCUTS_EDITABLE), at(Page::Keybinds, crate::i18n::table::lotn::t::FIXED_TITLE)]),
            entry(Icon::Language, Page::Language, &[]),
            entry(Icon::Folder, Page::Folders, &[]),
            entry(Icon::Screen, Page::Streamer, &[]),
            entry(Icon::Sliders, Page::Advanced, &[at(Page::Advanced, s2::SEC_DISPLAY), at(Page::Advanced, s2::SEC_IDENTITY), at(Page::Advanced, s2::SEC_DEBUG), at(Page::Advanced, crate::i18n::table::ff::t::TRUSTED_DOMAINS)]),
        ],
    ),
    (
        Some(st::GROUP_GAMES),
        &[
            entry(
                Icon::Gamepad,
                Page::Activity,
                &[
                    at(Page::Activity, crate::i18n::table::activity::t::SEC_DETECTED),
                    at(Page::Activity, crate::i18n::table::activity::t::SEC_RECENT),
                    at(Page::Activity, crate::i18n::table::activity::t::SEC_ADDED),
                    at(Page::Activity, crate::i18n::table::rpc::t::SECTION),
                ],
            ),
            entry(Icon::Apps, Page::Apps, &[]),
        ],
    ),
    (
        Some(crate::i18n::table::plug::t::GROUP),
        &[
            entry(Icon::Gear, Page::Ferrocord, &[at(Page::Ferrocord, st::SAVED_ACCOUNTS), at(Page::Ferrocord, it::SEC_STARTUP), at(Page::Ferrocord, it::SEC_LINKS), at(Page::Ferrocord, it::SEC_UPDATES)]),
            entry(Icon::Puzzle, Page::Plugins, &[]),
            entry(Icon::Info, Page::About, &[at(Page::About, st::UNOFFICIAL), at(Page::About, s2::SEC_LICENSES), at(Page::About, s2::SEC_ATTRIBUTIONS)]),
        ],
    ),
];

/// Toutes les entrées, dans l'ordre de la colonne.
pub(in crate::ui) fn entries() -> impl Iterator<Item = &'static Entry> {
    GROUPS.iter().flat_map(|(_, entries)| entries.iter())
}

/// Toutes les pages, dans l'ordre de la colonne : celle de l'entrée, puis
/// celles de ses sous-entrées.
pub(in crate::ui) fn pages() -> impl Iterator<Item = Page> {
    entries().flat_map(|e| std::iter::once(e.page).chain(e.subs.iter().filter(move |s| s.anchor.is_none() && s.page != e.page).map(|s| s.page)))
}

/// Entrée ou sous-entrée trouvée par la recherche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Hit {
    pub label: Text,
    pub page: Page,
    pub anchor: Option<Text>,
}

/// Recherche de la colonne : les entrées et les sous-entrées dont le libellé
/// contient `query`, puis les réglages de l'index ([`super::search`]).
pub(in crate::ui) fn search(lang: Lang, query: &str) -> Vec<Hit> {
    let q = super::fold(query.trim());
    if q.is_empty() {
        return Vec::new();
    }
    let hit = |label: Text| super::fold(label.get(lang)).contains(&q);
    let mut out: Vec<Hit> = Vec::new();
    for e in entries() {
        if hit(e.title()) {
            out.push(Hit { label: e.title(), page: e.page, anchor: None });
        }
        out.extend(e.subs.iter().filter(|s| hit(s.label)).map(|s| Hit { label: s.label, page: s.page, anchor: s.anchor }));
    }
    for (page, label) in super::search(lang, query) {
        if !out.iter().any(|h| h.page == page && h.label.get(lang) == label.get(lang)) {
            out.push(Hit { label, page, anchor: None });
        }
    }
    out
}

/// Géométrie des lignes, tirée des jetons du thème.
struct Metrics {
    /// Hauteur d'une entrée, d'une sous-entrée.
    row: f32,
    sub_row: f32,
    /// Marge à gauche et à droite du contenu d'une ligne.
    pad: f32,
    /// Côté de l'icône, et son écart au libellé.
    icon: f32,
    gap: f32,
    /// Marge au-dessus et au-dessous du texte d'une entrée sur plusieurs lignes.
    vpad: f32,
    /// Idem pour une sous-entrée : 6 dans les calqués ((32 − 20) / 2), la même ailleurs.
    sub_vpad: f32,
}

/// Géométrie de la colonne : valeurs relevées sur le client pour les quatre préréglages calqués
/// (entrée de 36, sous-entrée de 32, marge de 8, icône de 20 à 8 du texte), celle d'avant ailleurs.
fn metrics(t: &Tokens) -> Metrics {
    if t.calque() {
        return Metrics { row: 36.0, sub_row: 32.0, pad: 8.0, icon: 20.0, gap: 8.0, vpad: 8.0, sub_vpad: 6.0 };
    }
    Metrics { row: t.field_height(), sub_row: t.spacing.channel_row, pad: t.spacing.item_x + t.spacing.item_y, icon: Tokens::icon_side(t.typography.body * 1.2), gap: t.spacing.item_x + t.spacing.item_y, vpad: t.spacing.item_y, sub_vpad: t.spacing.item_y }
}

/// Préréglage Onyx : seul à porter les couleurs relevées sur le client.
fn onyx(t: &Tokens) -> bool {
    t.base == Preset::Onyx
}

/// Fond d'une entrée ouverte : gris du client à 20 % dans Onyx.
fn open_fill(t: &Tokens) -> Color32 {
    if onyx(t) { client_grey_pct(20) } else { t.colors.selected }
}

/// Fond d'une entrée survolée : gris du client à 8 % dans Onyx.
fn hover_fill(t: &Tokens) -> Color32 {
    if onyx(t) { t.tint_muted() } else { t.colors.row_hover }
}

/// Encre des entrées au repos : `#81828a` dans Onyx.
fn rest_ink(t: &Tokens) -> Color32 {
    t.client_faint(t.colors.muted)
}

/// Pas vertical entre deux lignes de la colonne : 4 pour les calqués, la moitié de l'écart ailleurs.
fn row_gap(t: &Tokens) -> f32 {
    if t.calque() { t.spacing.item_y } else { (t.spacing.item_y / 2.0).round() }
}

/// Marge de chaque côté du texte de la pastille « nouveau » dans les calqués.
const CHIP_MARGIN: f32 = 8.0;

/// Taille de la pastille autour d'un texte de taille `text` : 16 de haut dans les calqués,
/// le texte et la marge verticale ordinaire ailleurs.
fn chip_size(t: &Tokens, text: egui::Vec2, margin_x: f32) -> egui::Vec2 {
    if t.calque() { egui::vec2(text.x + 2.0 * margin_x, 16.0) } else { text + egui::vec2(2.0 * margin_x, t.spacing.item_y) }
}

/// Ligne d'une entrée : icône, libellé (sur deux lignes s'il est long),
/// pastille éventuelle. `tint` : couleur imposée (« Déconnexion »). Sert aussi
/// aux colonnes des paramètres de serveur et de salon (mêmes lignes, sans
/// sous-entrées).
pub(in crate::ui) fn entry_row(ui: &mut egui::Ui, t: &Tokens, icon: Icon, label: &str, badge: Option<&str>, tint: Option<Color32>, selected: bool) -> egui::Response {
    let m = metrics(t);
    let width = ui.available_width();
    // Pastille : 12 en demi-gras, 16 de haut, 8 de marge de chaque côté pour les calqués.
    let (chip_font, chip_px) = if t.calque() { (crate::ui::fonts::demi_font(t.typography.small), CHIP_MARGIN) } else { (crate::ui::fonts::demi_font((t.typography.small * 0.85).round()), t.spacing.item_y) };
    let chip = badge.map(|b| ui.painter().layout_no_wrap(b.to_uppercase(), chip_font, t.colors.on_accent));
    let chip_w = chip.as_ref().map_or(0.0, |g| g.size().x + 2.0 * chip_px + m.gap);
    let text_w = (width - 2.0 * m.pad - m.icon - m.gap - chip_w).max(1.0);
    let galley = ui.painter().layout(label.to_owned(), egui::FontId::new(t.typography.body, crate::ui::fonts::weighted(t.settings_entry_weight())), Color32::PLACEHOLDER, text_w);
    let height = m.row.max(galley.size().y + 2.0 * m.vpad);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, t.r_row(), open_fill(t));
        } else if hot {
            p.rect_filled(rect, t.r_row(), hover_fill(t));
        }
        let color = tint.unwrap_or(if selected || hot { t.colors.text_strong } else { rest_ink(t) });
        // « Déconnexion » : le texte en rouge, l'icône à l'encre des entrées dans Onyx.
        let icon_color = if tint.is_some() && onyx(t) { rest_ink(t) } else { color };
        let at = crate::ui::util::pixel_square(ui, egui::pos2(rect.left() + m.pad, rect.center().y - m.icon / 2.0), m.icon);
        icons::paint(icon, p, at, icon_color);
        p.galley(egui::pos2(at.right() + m.gap, rect.top() + Tokens::centered_top(height, galley.size().y)), galley, color);
        if let Some(g) = chip {
            let size = chip_size(t, g.size(), chip_px);
            let pill = Rect::from_center_size(egui::pos2(rect.right() - m.pad - size.x / 2.0, rect.center().y), size);
            p.rect_filled(pill, size.y / 2.0, t.colors.accent);
            p.galley(pill.center() - g.size() / 2.0, g, t.colors.on_accent);
        }
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    crate::ui::keys::focus_ring(ui, t, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Place d'une sous-entrée dans sa liste : le trait vertical est rentré aux deux bouts.
#[derive(Clone, Copy)]
struct SubEnds {
    first: bool,
    last: bool,
}

/// Sous-entrée : libellé aligné sur ceux des entrées, le long d'un trait
/// vertical passant sous les icônes ; `current` : en clair, avec sa barre.
fn sub_row(ui: &mut egui::Ui, t: &Tokens, label: &str, current: bool, ends: SubEnds) -> egui::Response {
    let m = metrics(t);
    let width = ui.available_width();
    let left = m.pad + m.icon + m.gap;
    // Graisse normale pour les calqués (400), demi-gras ailleurs.
    let font = if t.calque() { egui::FontId::proportional(t.typography.body) } else { crate::ui::fonts::demi_font(t.typography.body) };
    let galley = ui.painter().layout(label.to_owned(), font, Color32::PLACEHOLDER, (width - left - m.pad).max(1.0));
    let height = m.sub_row.max(galley.size().y + 2.0 * m.sub_vpad);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let p = ui.painter();
        // Le trait court d'une sous-entrée à l'autre, par-dessus l'écart entre les lignes.
        let x = (rect.left() + m.pad + m.icon / 2.0).round();
        let gap = ui.spacing().item_spacing.y;
        if t.calque() {
            // 2 de large ; du haut du premier libellé (boîte de 20 au moins) au bas du dernier :
            // rentré de 6 aux deux bouts d'une ligne de 32, calé sur le libellé s'il est sur
            // plusieurs lignes.
            let inset = Tokens::centered_top(height, galley.size().y.max(20.0));
            let top = if ends.first { rect.top() + inset } else { rect.top() - gap };
            let bottom = if ends.last { rect.bottom() - inset } else { rect.bottom() };
            let ink = if onyx(t) { t.tint_subtle() } else { t.colors.border };
            p.rect_filled(Rect::from_min_max(egui::pos2(x - 1.0, top), egui::pos2(x + 1.0, bottom)), 1.0, ink);
            if current {
                p.rect_filled(Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(2.0, 20.0)), 1.0, t.colors.text_strong);
            }
        } else {
            let w = t.shapes.border.max(1.0);
            p.rect_filled(Rect::from_min_max(egui::pos2(x - w / 2.0, rect.top() - gap), egui::pos2(x + w / 2.0, rect.bottom())), 0.0, t.colors.border);
            if current {
                let bar = Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(w + 1.0, (height * 0.6).round()));
                p.rect_filled(bar, bar.width() / 2.0, t.colors.text_strong);
            }
        }
        let color = if current || hot { t.colors.text_strong } else { rest_ink(t) };
        p.galley(egui::pos2(rect.left() + left, rect.top() + Tokens::centered_top(height, galley.size().y)), galley, color);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, label));
    crate::ui::keys::focus_ring(ui, t, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Filet de la recherche : gris à 24 % dans Onyx, posé sur les visuels du champ seul (les autres
/// champs gardent le leur).
fn search_visuals(t: &Tokens, visuals: &mut egui::Visuals) {
    if onyx(t) {
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, t.edge_normal());
    }
}

/// Champ de recherche : haut, arrondi, loupe à gauche.
fn search_field(ui: &mut egui::Ui, t: &Tokens, text: &mut String, hint: &str) -> egui::Response {
    let m = metrics(t);
    let calque = t.calque();
    let size = egui::vec2(ui.available_width(), if calque { t.field_height() } else { t.field_height() + 2.0 * t.spacing.item_y });
    // Calqués : loupe de 16 à 12 du bord, texte à 38 (valeurs posées ici, pas tirées de `metrics`).
    let (glass, glass_x, text_x) = if calque { (16.0, 12.0, 38.0) } else { (m.icon, m.pad, m.pad + m.icon + m.gap) };
    let margin = |v: f32| v.round().clamp(0.0, 127.0) as i8;
    let edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(t.colors.faint))
        .font(egui::FontId::proportional(t.typography.body))
        .margin(egui::Margin { left: margin(text_x), right: margin(m.pad), top: 0, bottom: 0 })
        .align(egui::Align2::LEFT_CENTER);
    let resp = ui
        .scope(|ui| {
            search_visuals(t, ui.visuals_mut());
            ui.add_sized(size, edit)
        })
        .inner;
    let at = crate::ui::util::pixel_square(ui, egui::pos2(resp.rect.left() + glass_x, resp.rect.center().y - glass / 2.0), glass);
    icons::paint(Icon::Search, ui.painter(), at, t.colors.muted);
    resp
}

/// Ligne de version du pied : « Ferrocord 0.1.0 (commit) • windows x86_64 ».
fn version_line() -> &'static str {
    static LINE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let commit = super::pages::COMMIT.map(|c| format!(" ({})", c.get(..7).unwrap_or(c))).unwrap_or_default();
        format!("Ferrocord {}{commit} \u{2022} {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)
    });
    &LINE
}

/// Puce entre les liens du pied.
const BULLET: &str = "\u{2022}";

/// Lien du pied (petit, couleur des liens).
fn foot_link(ui: &mut egui::Ui, t: &Tokens, text: &str, size: f32) -> bool {
    let resp = ui.add(egui::Label::new(RichText::new(text).size(size).color(t.colors.link)).selectable(false).sense(Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
    if resp.hovered() || resp.has_focus() {
        let y = resp.rect.bottom() - 1.0;
        ui.painter().line_segment([egui::pos2(resp.rect.left(), y), egui::pos2(resp.rect.right(), y)], egui::Stroke::new(1.0, t.colors.link));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Géométrie de l'entrée du profil : côté de l'avatar, marge autour, écart avant le texte.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ProfileGeom {
    side: f32,
    pad: f32,
    text_gap: f32,
}

/// Calqués : avatar de 48 à 8 du bord, 64 de haut, texte 12 après l'avatar. Ailleurs, la
/// décoration déborde de l'avatar et la marge la contient.
fn profile_geom(t: &Tokens) -> ProfileGeom {
    if t.calque() {
        let side = (t.layout.avatar_size * 1.2).round();
        ProfileGeom { side, pad: metrics(t).pad, text_gap: t.spacing.item_x + t.spacing.item_y }
    } else {
        let side = (t.layout.avatar_size * 1.4).round();
        ProfileGeom { side, pad: (side * 0.1).ceil(), text_gap: metrics(t).gap }
    }
}

/// Pied de la colonne : la version, puis ce que la page « À propos » offre. Calqués : ni filet ni
/// retrait, texte de 10, le milieu de la version à 42 sous le dernier lien. Renvoie la page
/// demandée par un clic, et le rectangle de la ligne de version.
fn nav_foot(ui: &mut egui::Ui, t: &Tokens, lang: Lang) -> (Option<(Page, Option<Text>)>, Rect) {
    let m = metrics(t);
    let mut go = None;
    let calque = t.calque();
    let (foot, foot_ink, indent) = if calque { (t.typography.small - 2.0, t.client_faint(t.colors.faint), 0.0) } else { (t.typography.small, t.colors.faint, m.pad) };
    if calque {
        ui.add_space(22.0);
    } else {
        shell::nav_divider(ui, t);
    }
    let mut version = Rect::NOTHING;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(t.spacing.item_y, 0.0);
        ui.add_space(indent);
        version = ui.add(egui::Label::new(RichText::new(version_line()).size(foot).color(foot_ink)).selectable(false)).rect;
        ui.end_row();
        ui.add_space(indent);
        if foot_link(ui, t, s2::PAGE_ABOUT.get(lang), foot) {
            go = Some((Page::About, None));
        }
        ui.label(RichText::new(BULLET).size(foot).color(foot_ink));
        if foot_link(ui, t, st::FOOT_LICENSES.get(lang), foot) {
            go = Some((Page::About, Some(s2::SEC_LICENSES)));
        }
    });
    (go, version)
}

impl App {
    /// En-tête du compte : avatar et sa décoration, nom (au style de nom du
    /// profil), « Modifier les profils » et son crayon. `true` : cliqué.
    fn nav_account(&mut self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        let Some(me) = self.store.me.clone() else { return false };
        let lang = self.lang;
        let shown = self.shown(me.id, None);
        let name = crate::ui::profile::name_of(&me.name, &shown);
        let worn = crate::ui::cosmetics::worn(ui.ctx(), None, me.id);
        let calque = t.calque();
        let ProfileGeom { side, pad, text_gap } = profile_geom(t);
        let avatars = t.avatars_shown();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), side + 2.0 * pad), Sense::click());
        let link = st::EDIT_PROFILES.get(lang);
        if ui.is_rect_visible(rect) {
            let hot = resp.hovered() || resp.has_focus();
            let mut left = rect.left() + pad;
            if avatars {
                let at = crate::ui::util::pixel_square(ui, egui::pos2(left, rect.top() + pad), side);
                crate::ui::util::paint_avatar(ui, &self.images, t, at, &me.avatar, &name);
                crate::ui::cosmetics::row_decoration(ui, &self.images, at, &worn);
                left = at.right() + text_gap;
            }
            let width = (rect.right() - left).max(1.0);
            let (title, glow) = crate::ui::cosmetics::styled_line(ui, &name, t.typography.title, worn.look.name_style(), t.colors.bg1, t.colors.text_strong, width);
            let pencil = if calque { 12.0 } else { Tokens::icon_side(t.typography.small) };
            let color = if hot { t.colors.text_strong } else { rest_ink(t) };
            let sub_size = if calque { t.typography.body - 2.0 } else { t.typography.body - 1.0 };
            let sub = ui.painter().layout_no_wrap(link.to_owned(), egui::FontId::proportional(sub_size), color);
            let top = rect.top() + Tokens::centered_top(rect.height(), title.size().y + t.spacing.item_y / 2.0 + sub.size().y);
            let sub_at = egui::pos2(left, top + title.size().y + t.spacing.item_y / 2.0);
            crate::ui::cosmetics::paint_styled(ui.painter(), egui::pos2(left, top), title, glow, t.colors.text_strong);
            let at = crate::ui::util::pixel_square(ui, egui::pos2(sub_at.x + sub.size().x + t.spacing.item_y, sub_at.y + (sub.size().y - pencil) / 2.0), pencil);
            ui.painter().galley(sub_at, sub, color);
            if at.right() <= rect.right() {
                icons::paint(Icon::Pencil, ui.painter(), at, color);
            }
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name}, {link}")));
        crate::ui::keys::focus_ring(ui, t, &resp);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    /// Sous-entrée marquée dans l'entrée ouverte : la section où la page est
    /// rendue, sinon la sous-entrée de la page elle-même.
    fn current_sub(&self, e: &Entry) -> Option<usize> {
        let (page, lang) = (self.params.page(), self.lang);
        let spy = self.params.spy;
        let section = e.subs.iter().position(|s| s.page == page && s.anchor.is_some_and(|a| Some(shell::anchor_of(a.get(lang))) == spy));
        section.or_else(|| e.subs.iter().position(|s| s.page == page && s.anchor.is_none()))
    }

    pub(super) fn settings_nav(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let m = metrics(t);
        let mut go: Option<(Page, Option<Text>)> = None;
        if self.nav_account(ui, t) {
            go = Some((Page::Profile, None));
        }
        ui.add_space(t.spacing.item_y);
        let r = search_field(ui, t, &mut self.params.search, st::SEARCH_HINT.get(lang));
        crate::ui::a11y::name(ui.ctx(), r.id, st::SEARCH.get(lang));
        ui.add_space(t.spacing.item_x);
        egui::ScrollArea::vertical().id_salt("parametres_nav").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = row_gap(t);
            if self.params.search.trim().is_empty() {
                let page = self.params.page();
                for (i, (group, entries)) in GROUPS.iter().enumerate() {
                    if i > 0 {
                        shell::nav_divider(ui, t);
                    }
                    if let Some(g) = group {
                        shell::nav_title(ui, t, g.get(lang));
                    }
                    for e in entries.iter() {
                        let open = e.holds(page);
                        let row = entry_row(ui, t, e.icon, e.title().get(lang), e.badge.map(|b| b.get(lang)), None, open);
                        if row.clicked() {
                            go = Some((e.page, None));
                        }
                        if !open {
                            continue;
                        }
                        let current = self.current_sub(e);
                        let mut area = row.rect;
                        for (k, s) in e.subs.iter().enumerate() {
                            let ends = SubEnds { first: k == 0, last: k + 1 == e.subs.len() };
                            let sub = sub_row(ui, t, s.label.get(lang), current == Some(k), ends);
                            area = area.union(sub.rect);
                            if sub.clicked() {
                                go = Some((s.page, s.anchor));
                            }
                        }
                        if std::mem::take(&mut self.params.reveal) {
                            // Page ouverte d'ailleurs (palette, raccourci, lien) : son entrée
                            // et ses sous-entrées sont amenées en vue (rien ne bouge si elles y sont).
                            ui.scroll_to_rect(area, None);
                        }
                    }
                }
            } else {
                let found = search(lang, &self.params.search);
                if found.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(m.pad);
                        ui.label(RichText::new(st::NO_RESULT.get(lang)).color(t.colors.muted));
                    });
                }
                for h in found {
                    if super::nav_row(ui, t, h.label.get(lang), Some(h.page.title().get(lang)), self.params.page() == h.page).clicked() {
                        go = Some((h.page, h.anchor));
                    }
                }
            }
            // « Déconnexion », en rouge, dans le dernier groupe (sans titre).
            shell::nav_divider(ui, t);
            if entry_row(ui, t, Icon::Logout, st::LOG_OUT.get(lang), None, Some(t.colors.danger), false).on_hover_text(self.logout_wording().1).clicked() {
                self.params.logout_asked = true;
                self.params.open = false;
            }
            if let (Some(to), _) = nav_foot(ui, t, lang) {
                go = Some(to);
            }
            ui.add_space(t.spacing.category_gap);
        });
        if let Some((page, anchor)) = go {
            self.params.show_at(page, anchor, lang);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::over;
    use eframe::egui::RawInput;

    fn setup(p: Preset) -> (egui::Context, Tokens) {
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        let t = p.tokens().scaled();
        t.apply(&ctx);
        (ctx, t)
    }

    /// Taille d'un widget posé seul dans une colonne de 280.
    fn size_of(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui) -> egui::Rect) -> egui::Vec2 {
        let mut add = Some(add);
        let mut out = egui::Vec2::ZERO;
        let mut full = ctx.run_ui(RawInput::default(), |ui| {
            ui.set_width(280.0);
            if let Some(f) = add.take() {
                out = f(ui).size();
            }
        });
        full.textures_delta.clear();
        out
    }

    /// Les quatre calqués : entrée de 36, sous-entrée de 32, marge de 8, icône de 20 à 8 du texte ;
    /// les autres gardent leur géométrie d'avant.
    #[test]
    fn calque_metrics_follow_the_client() {
        for p in Preset::ALL {
            let t = p.tokens();
            let m = metrics(&t);
            if t.calque() {
                assert_eq!((m.row, m.sub_row, m.pad, m.icon, m.gap), (36.0, 32.0, 8.0, 20.0, 8.0), "{}", p.key());
                assert_eq!(row_gap(&t), 4.0, "{}", p.key());
            } else {
                assert_eq!((m.row, m.sub_row, m.pad), (t.field_height(), t.spacing.channel_row, t.spacing.item_x + t.spacing.item_y), "{}", p.key());
                assert_eq!(m.gap, m.pad, "{}", p.key());
                assert_eq!(row_gap(&t), (t.spacing.item_y / 2.0).round(), "{}", p.key());
            }
        }
    }

    /// Onyx : entrée ouverte `#1e1e20`, survolée `#0c0c0d` sur noir, encre au repos `#81828a` ;
    /// les autres préréglages gardent leurs jetons.
    #[test]
    fn onyx_inks_and_fills_follow_the_client() {
        let black = Color32::BLACK;
        let o = Preset::Onyx.tokens();
        assert_eq!(over(open_fill(&o), black), Color32::from_rgb(0x1e, 0x1e, 0x20));
        let hover = over(hover_fill(&o), black);
        assert!([hover.r(), hover.g(), hover.b()].iter().all(|c| (0x0c..=0x0d).contains(c)), "{hover:?}");
        assert_eq!(rest_ink(&o), Color32::from_rgb(0x81, 0x82, 0x8a));
        assert_eq!(over(o.tint_subtle(), black), Color32::from_rgb(0x12, 0x12, 0x13));
        for p in Preset::ALL.into_iter().filter(|p| *p != Preset::Onyx) {
            let t = p.tokens();
            assert_eq!((open_fill(&t), hover_fill(&t), rest_ink(&t)), (t.colors.selected, t.colors.row_hover, t.colors.muted), "{}", p.key());
        }
    }

    /// Une entrée tient 36 de haut dans les calqués et passe sur deux lignes (marge de 8) quand le
    /// libellé est long ; la recherche fait 40 ; les autres préréglages gardent leur hauteur.
    #[test]
    fn calque_rows_and_search_have_the_client_heights() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let (ctx, t) = setup(p);
            let row = size_of(&ctx, |ui| entry_row(ui, &t, Icon::User, "Compte", None, None, false).rect);
            assert_eq!(row.y, 36.0, "{}", p.key());
            let long = "Un libellé vraiment très long qui ne tient jamais sur une seule ligne de la colonne des paramètres";
            let two = size_of(&ctx, |ui| entry_row(ui, &t, Icon::User, long, None, None, false).rect);
            assert!(two.y > 36.0 && two.y >= 16.0 + t.typography.body * 2.0, "{} {}", p.key(), two.y);
            let mut text = String::new();
            let field = size_of(&ctx, |ui| search_field(ui, &t, &mut text, "Rechercher").rect);
            assert_eq!(field.y, 40.0, "{}", p.key());
        }
        let (ctx, t) = setup(Preset::Rouille);
        let row = size_of(&ctx, |ui| entry_row(ui, &t, Icon::User, "Compte", None, None, false).rect);
        assert_eq!(row.y, metrics(&t).row);
    }

    /// Pose `add` dans une colonne de 280 au pas de la colonne et rend ce qu'elle mesure.
    fn column<R>(ctx: &egui::Context, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let mut add = Some(add);
        let mut out = None;
        let mut full = ctx.run_ui(RawInput::default(), |ui| {
            ui.set_width(280.0);
            ui.spacing_mut().item_spacing.y = row_gap(t);
            if let Some(f) = add.take() {
                out = Some(f(ui));
            }
        });
        full.textures_delta.clear();
        out.expect("colonne posée")
    }

    /// Une sous-entrée fait 32 de haut dans les quatre calqués, deux sous-entrées l'une sous
    /// l'autre sont au pas de 36 ; Rouille garde sa hauteur d'avant.
    #[test]
    fn sub_rows_are_32_high_at_a_pitch_of_36() {
        let ends = |first, last| SubEnds { first, last };
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let (ctx, t) = setup(p);
            let (a, b) = column(&ctx, &t, |ui| (sub_row(ui, &t, "Infos du compte", false, ends(true, false)).rect, sub_row(ui, &t, "Profils", true, ends(false, true)).rect));
            assert_eq!((a.height(), b.height()), (32.0, 32.0), "{}", p.key());
            assert_eq!(b.top() - a.top(), 36.0, "{}", p.key());
        }
        let (ctx, t) = setup(Preset::Rouille);
        let (a, b) = column(&ctx, &t, |ui| (sub_row(ui, &t, "Infos du compte", false, ends(true, false)).rect, sub_row(ui, &t, "Profils", true, ends(false, true)).rect));
        assert_eq!(a.height(), t.spacing.channel_row);
        assert_eq!(b.top() - a.top(), t.spacing.channel_row + row_gap(&t));
    }

    /// Onyx : le filet de la recherche vaut `#242426` sur noir, posé sur les visuels du champ ;
    /// les autres préréglages gardent celui d'un champ ordinaire.
    #[test]
    fn search_edge_follows_the_client_in_onyx() {
        let o = Preset::Onyx.tokens();
        assert_eq!(over(o.edge_normal(), Color32::BLACK), Color32::from_rgb(0x24, 0x24, 0x26));
        let mut v = egui::Visuals::dark();
        let before = v.widgets.inactive.bg_stroke;
        search_visuals(&o, &mut v);
        assert_eq!(v.widgets.inactive.bg_stroke, egui::Stroke::new(1.0, o.edge_normal()));
        for p in Preset::ALL.into_iter().filter(|p| *p != Preset::Onyx) {
            let mut v = egui::Visuals::dark();
            search_visuals(&p.tokens(), &mut v);
            assert_eq!(v.widgets.inactive.bg_stroke, before, "{}", p.key());
        }
    }

    /// Entrée du profil des calqués : avatar de 48 à 8 du bord, 12 avant le texte, donc 64 de haut
    /// et le texte à 68 ; Rouille garde sa géométrie.
    #[test]
    fn profile_entry_geometry_follows_the_client() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let g = profile_geom(&t);
            assert_eq!((g.side, g.pad, g.text_gap), (48.0, 8.0, 12.0), "{}", p.key());
            assert_eq!(g.side + 2.0 * g.pad, 64.0, "{}", p.key());
            assert_eq!(g.pad + g.side + g.text_gap, 68.0, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        let side = (t.layout.avatar_size * 1.4).round();
        assert_eq!(profile_geom(&t), ProfileGeom { side, pad: (side * 0.1).ceil(), text_gap: metrics(&t).gap });
    }

    /// Pastille « nouveau » : 16 de haut avec 8 de marge dans les calqués ; Rouille garde la sienne.
    #[test]
    fn badge_chip_is_16_high_with_an_8_margin() {
        let text = egui::vec2(40.0, 15.0);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!(chip_size(&t, text, CHIP_MARGIN), egui::vec2(56.0, 16.0), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!(chip_size(&t, text, t.spacing.item_y), text + egui::vec2(2.0 * t.spacing.item_y, t.spacing.item_y));
    }

    /// Pied des calqués : le milieu de la ligne de version tombe à 42 sous le bas du dernier lien.
    #[test]
    fn foot_version_sits_42_below_the_last_link() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let (ctx, t) = setup(p);
            let (row, version) = column(&ctx, &t, |ui| {
                let row = entry_row(ui, &t, Icon::Logout, "Déconnexion", None, None, false).rect;
                (row, nav_foot(ui, &t, Lang::Fr).1)
            });
            assert_eq!(version.center().y - row.bottom(), 42.0, "{}", p.key());
        }
    }
}
