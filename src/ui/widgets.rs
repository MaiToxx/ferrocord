//! Composants partagés (lot V1, `docs/ecarts-visuels.md` § 2.15 et 2.16) :
//! bouton (primaire, secondaire, danger, succès, lien), champ de formulaire,
//! infobulle à flèche, fenêtre modale à en-tête et pied. Tout vient des
//! jetons : aucun écran n'a de couleur ni de taille à écrire.
//!
//! Les menus sont dans `menu.rs`, l'interrupteur dans `settings/shell.rs`.

use super::{fonts, motion};
use crate::theme::{icons, icons::Icon, ButtonStates, ButtonTone, Elevation, Tokens};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Layout, Margin, Rect, Response, RichText, Sense, Shape, Stroke, Ui, Vec2};

/// Rôle d'un bouton : il règle son aplat et son texte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Action principale d'une fenêtre : aplat d'accent.
    Primary,
    /// Action ordinaire (« Annuler ») : aplat neutre.
    Secondary,
    /// Action destructrice : aplat rouge.
    Danger,
    /// Action positive (« Rejoindre », « Enregistrer ») : aplat vert.
    Success,
    /// Action discrète : texte seul, souligné au survol.
    Link,
}

/// Fonce (thème sombre) ou éclaircit (aplat sombre sur thème clair) un aplat survolé.
fn shade(c: Color32, by: f32) -> Color32 {
    let f = |v: u8| (f32::from(v) * (1.0 - by)).round() as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// Aplat au repos, aplat survolé, texte.
fn colors(t: &Tokens, kind: Kind) -> (Color32, Color32, Color32) {
    let c = &t.colors;
    match kind {
        Kind::Primary => (c.accent, shade(c.accent, 0.14), c.on_accent),
        Kind::Secondary => (c.button_bg, c.control_bg, c.button_text),
        Kind::Danger => (t.danger_fill(), shade(t.danger_fill(), 0.14), c.on_accent),
        Kind::Success => (t.success_fill(), shade(t.success_fill(), 0.14), c.on_accent),
        Kind::Link => (Color32::TRANSPARENT, Color32::TRANSPARENT, c.text),
    }
}

/// Ton du gabarit d'un rôle de bouton (`None` pour le lien, qui n'a pas d'aplat).
fn tone(kind: Kind) -> Option<ButtonTone> {
    match kind {
        Kind::Primary => Some(ButtonTone::Primary),
        Kind::Secondary => Some(ButtonTone::Secondary),
        Kind::Danger => Some(ButtonTone::Danger),
        Kind::Success => Some(ButtonTone::Success),
        Kind::Link => None,
    }
}

/// Survol, appui et contour du client pour un bouton actif des préréglages calqués ;
/// `None` ailleurs et pour un lien (les mélanges d'avant restent).
fn states(t: &Tokens, kind: Kind) -> Option<ButtonStates> {
    tone(kind).and_then(|tone| t.button_states(tone))
}

/// Marge latérale d'un bouton : 12 pour un bouton de 32 des préréglages calqués, 16 pour le
/// bouton moyen du pied d'une fenêtre ; la marge des contrôles du thème ailleurs.
fn button_pad(t: &Tokens, kind: Kind, medium: bool) -> f32 {
    if kind == Kind::Link {
        t.spacing.item_x
    } else if t.calque() && !medium {
        12.0
    } else {
        t.spacing.control_x
    }
}

/// Largeur minimale d'un bouton plein : 60 pour 32 de haut, 100 pour le bouton moyen,
/// dans les préréglages calqués ; aucune ailleurs ni pour un lien.
fn button_min_width(t: &Tokens, kind: Kind, medium: bool) -> f32 {
    if kind == Kind::Link || !t.calque() {
        0.0
    } else if medium {
        100.0
    } else {
        60.0
    }
}

/// Aplat d'un bouton plein : repos, survol (fondu) ou appui, puis contour intérieur du client
/// dans les préréglages calqués. `hover` est l'aplat survolé d'avant (mélanges), repris hors calque.
fn paint_fill(ui: &Ui, p: &egui::Painter, t: &Tokens, kind: Kind, resp: &Response, rect: Rect, (fill, hover): (Color32, Color32)) {
    let states = if ui.is_enabled() { states(t, kind) } else { None };
    let (hover, pressed) = states.map_or((hover, shade(hover, 0.1)), |s| (s.hover, s.active));
    let k = motion::hover(ui.ctx(), resp.id, resp.hovered() || resp.has_focus());
    let fill = if resp.is_pointer_button_down_on() { pressed } else { motion::mix(fill, hover, k) };
    p.rect_filled(rect, t.r_control(), fill);
    if let Some(s) = states {
        p.rect_stroke(rect, t.r_control(), s.edge, egui::StrokeKind::Inside);
    }
}

/// Aplat et texte d'un bouton désactivé : l'aplat fondu dans le fond de la
/// fenêtre, et celui du texte du bouton ou du texte du thème qui s'y lit le
/// mieux (blanc sur lavande pâle était invisible en thème clair), adouci tant
/// qu'il garde 3:1.
pub(crate) fn disabled(t: &Tokens, kind: Kind) -> (Color32, Color32) {
    disabled_on(t, kind, t.colors.bg2)
}

/// Comme [`disabled`], mais fondu dans `surface` (le pied d'une fenêtre modale a le fond de la
/// fenêtre). L'encre se calcule sur l'aplat mélangé : changer de surface ne relâche pas 3:1.
pub(crate) fn disabled_on(t: &Tokens, kind: Kind, surface: Color32) -> (Color32, Color32) {
    use crate::theme::{contrast_ratio, Preset, MIN_MUTED};
    let (fill, _, ink) = colors(t, kind);
    let onyx = t.base == Preset::Onyx && kind != Kind::Link;
    // Onyx : le client estompe tout le bouton à moitié ; les autres gardent 45 %.
    let fill = if kind == Kind::Link { Color32::TRANSPARENT } else { motion::mix(surface, fill, if onyx { 0.5 } else { 0.45 }) };
    let under = if kind == Kind::Link { surface } else { fill };
    let best = if contrast_ratio(ink, under) >= contrast_ratio(t.colors.text_strong, under) { ink } else { t.colors.text_strong };
    if onyx {
        // Gris relevé sur le client ; si 3:1 manque, le plus proche qui tient.
        let target = Color32::from_gray(0x80);
        let soft = (0..=64).map(|i| motion::mix(target, best, i as f32 / 64.0)).find(|c| contrast_ratio(*c, under) >= MIN_MUTED);
        return (fill, soft.unwrap_or(best));
    }
    let soft = motion::mix(under, best, 0.6);
    (fill, if contrast_ratio(soft, under) >= MIN_MUTED { soft } else { best })
}

/// Pinceau d'un bouton. En Onyx, un bouton désactivé a déjà son estompage à
/// moitié dans `disabled` (aplat et encre relevés sur le client) : on rend donc à
/// egui le sien, qui s'y ajouterait et rendrait le bouton deux fois trop pâle.
fn button_painter(ui: &Ui, t: &Tokens, kind: Kind) -> egui::Painter {
    let mut p = ui.painter().clone();
    if !ui.is_enabled() && kind != Kind::Link && t.base == crate::theme::Preset::Onyx {
        p.set_opacity(p.opacity() / ui.visuals().disabled_alpha());
    }
    p
}

/// Voile des fenêtres modales : noir à 72 % (alpha 184, valeur relevée sur le
/// client) en Onyx ; le voile par défaut d'egui (alpha 100) ailleurs. Ne dépend
/// pas du jeton `scrim`, qui sert aux médias.
pub(crate) fn modal_veil(t: &Tokens) -> Color32 {
    Color32::from_black_alpha(if t.base == crate::theme::Preset::Onyx { 184 } else { 100 })
}

/// Hauteur d'un bouton : celle des contrôles du thème, jamais moins que son texte et ses marges.
pub(crate) fn button_height(t: &Tokens) -> f32 {
    t.spacing.control_height.max((t.typography.button * 1.35).ceil() + 2.0 * t.spacing.control_y)
}

/// Hauteur des boutons du pied d'une fenêtre modale : un champ de formulaire
/// (40) dans les préréglages calqués, un bouton ordinaire ailleurs.
pub(crate) fn footer_height(t: &Tokens) -> f32 {
    if t.calque() { t.field_height() } else { button_height(t) }
}

/// Repère posé dans le contexte le temps de dessiner le pied d'une fenêtre modale.
fn footer_mark() -> Id {
    Id::unique("ferrocord-pied-de-fenetre")
}

fn in_footer(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp::<bool>(footer_mark())).unwrap_or(false)
}

/// Pose `add` comme s'il était au pied d'une fenêtre : dans les préréglages calqués, les boutons
/// y sont moyens (40 de haut, texte du corps). Pour un pied en colonne que [`modal`] ne sait pas
/// poser.
pub(crate) fn footer_scope<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let before = in_footer(ui);
    ui.data_mut(|d| d.insert_temp(footer_mark(), true));
    let out = add(ui);
    ui.data_mut(|d| d.insert_temp(footer_mark(), before));
    out
}

/// Bouton plein sur toute la largeur offerte et de la hauteur donnée (bouton de connexion de 44) :
/// même aplat, mêmes états et mêmes marges que [`button_in`].
pub(crate) fn button_tall(ui: &mut Ui, t: &Tokens, kind: Kind, text: &str, height: f32) -> Response {
    let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
    button_in(ui, t, kind, text, None, rect)
}

/// Bouton plein (ou lien), en graisse moyenne. Désactivé si `ui` l'est.
pub(crate) fn button(ui: &mut Ui, t: &Tokens, kind: Kind, text: &str) -> Response {
    button_wide(ui, t, kind, text, 0.0)
}

/// Largeur qu'aura [`button`] pour ce texte (hors pied de fenêtre modale).
pub(crate) fn button_width(ui: &Ui, t: &Tokens, kind: Kind, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), fonts::medium_font(t.typography.button), Color32::WHITE);
    galley.size().x + 2.0 * if kind == Kind::Link { t.spacing.item_x } else { t.spacing.control_x }
}

/// Comme [`button`], large de `min_width` au moins (bouton pleine largeur d'un formulaire).
pub(crate) fn button_wide(ui: &mut Ui, t: &Tokens, kind: Kind, text: &str, min_width: f32) -> Response {
    let (mut fill, mut hover, mut ink) = colors(t, kind);
    // Pied d'une fenêtre modale des préréglages calqués : bouton moyen (40 de haut, texte de 16).
    let medium = t.calque() && in_footer(ui);
    if !ui.is_enabled() {
        // Au pied d'une fenêtre calquée, le désactivé se fond dans le fond de la fenêtre.
        (fill, ink) = disabled_on(t, kind, if medium { t.window_fill() } else { t.colors.bg2 });
        hover = fill;
    }
    let font = fonts::medium_font(if medium { t.typography.body } else { t.typography.button });
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, ink);
    let pad = button_pad(t, kind, medium);
    let size = vec2((galley.size().x + 2.0 * pad).max(min_width).max(button_min_width(t, kind, medium)), if medium { footer_height(t) } else { button_height(t) });
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    crate::sonde!(ui, "bouton", rect, survol = resp.hovered() || resp.has_focus());
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let p = &button_painter(ui, t, kind);
        if kind != Kind::Link {
            paint_fill(ui, p, t, kind, &resp, rect, (fill, hover));
        }
        let at = rect.center() - galley.size() / 2.0;
        if kind == Kind::Link && hot {
            let y = (at.y + galley.size().y).round() - 1.0;
            p.line_segment([pos2(at.x, y), pos2(at.x + galley.size().x, y)], Stroke::new(1.0, ink));
        }
        p.galley(at, galley, ink);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Comme [`button`], dans un rectangle imposé (boutons de même largeur au pied
/// d'une carte) : un texte trop long finit par « … » ; `icon` le suit à droite
/// (chevron d'un menu). Le nom accessible reste le texte entier.
pub(crate) fn button_in(ui: &mut Ui, t: &Tokens, kind: Kind, text: &str, icon: Option<Icon>, rect: Rect) -> Response {
    let (mut fill, mut hover, mut ink) = colors(t, kind);
    if !ui.is_enabled() {
        (fill, ink) = disabled(t, kind);
        hover = fill;
    }
    let resp = ui.allocate_rect(rect, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    crate::sonde!(ui, "bouton", rect, survol = resp.hovered() || resp.has_focus());
    if ui.is_rect_visible(rect) {
        let p = &button_painter(ui, t, kind);
        paint_fill(ui, p, t, kind, &resp, rect, (fill, hover));
        let side = Tokens::icon_side(t.typography.button);
        let extra = if icon.is_some() { side + t.spacing.item_x / 2.0 } else { 0.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), fonts::medium_font(t.typography.button), ink);
        job.wrap = egui::text::TextWrapping { max_width: (rect.width() - 2.0 * t.spacing.item_x - extra).max(0.0), max_rows: 1, break_anywhere: true, ..Default::default() };
        let galley = p.layout_job(job);
        let width = galley.size().x + extra;
        let at = pos2(rect.center().x - width / 2.0, rect.center().y - galley.size().y / 2.0);
        if let Some(icon) = icon {
            let slot = Rect::from_center_size(pos2(at.x + width - side / 2.0, rect.center().y), Vec2::splat(side));
            icons::paint(icon, p, slot, ink);
        }
        p.galley(at, galley, ink);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Hauteur d'un bouton compact : un cran sous celle des contrôles, jamais
/// moins que 26 (le texte de 14 garde de l'air au-dessus et au-dessous).
pub(crate) const COMPACT_TRIM: f32 = 4.0;

/// Bouton neutre compact, pour une action posée dans une ligne (« Réessayer »,
/// « Actualiser », « Aller au message ») : texte de bouton, hauteur des
/// contrôles moins [`COMPACT_TRIM`]. Remplace `small_button` d'egui, dont la
/// hauteur (24) écrasait le texte à côté de contrôles de 32 à 40.
pub(crate) fn compact(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    let h = (ui.spacing().interact_size.y - COMPACT_TRIM).max(26.0);
    let pad = ui.spacing().button_padding.x.min(10.0);
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(pad, 0.0);
        ui.spacing_mut().interact_size.y = h;
        ui.add(egui::Button::new(text).min_size(vec2(0.0, h)))
    })
    .inner
}

/// Champ de formulaire sur une ligne, haut de [`Tokens::field_height`] (40),
/// sur toute la largeur offerte.
pub(crate) fn field(ui: &mut Ui, t: &Tokens, text: &mut String, hint: &str) -> Response {
    let size = vec2(ui.available_width(), t.field_height());
    let edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(t.colors.faint))
        .font(egui::FontId::proportional(t.typography.body))
        .margin(Margin::symmetric(px(t.spacing.item_x + t.spacing.item_y), 0))
        .align(egui::Align2::LEFT_CENTER);
    let resp = ui.add_sized(size, edit);
    // Nommé par son invite : un lecteur d'écran ne lit pas toujours l'indication.
    super::a11y::name(ui.ctx(), resp.id, hint);
    crate::sonde!(ui, "champ", resp.rect, actif = resp.has_focus());
    resp
}

/// Marge latérale du texte d'un champ des préréglages calqués : 12.
fn field_pad(t: &Tokens) -> i8 {
    px(t.spacing.item_x + t.spacing.item_y)
}

/// Champ d'une ligne des pages de paramètres, à poser avec `ui.add` : dans les préréglages
/// calqués, haut de [`Tokens::field_height`] (40), marge de 12, texte du corps centré, comme
/// [`field`] ; la limite de caractères, l'indication et la largeur de `edit` sont gardées.
/// Ailleurs, `edit` est rendu tel quel.
pub(crate) fn field_edit<'a>(t: &Tokens, edit: egui::TextEdit<'a>) -> egui::TextEdit<'a> {
    if !t.calque() {
        return edit;
    }
    edit.min_size(vec2(0.0, t.field_height()))
        .margin(Margin::symmetric(field_pad(t), 0))
        .font(egui::FontId::proportional(t.typography.body))
        .align(Align2::LEFT_CENTER)
}

/// Comme [`field_edit`], pour une zone de plusieurs lignes : marge de 12 sur les côtés et de 10
/// dessus et dessous (valeur relevée sur le client pour une zone de texte), texte calé en haut.
pub(crate) fn field_area<'a>(t: &Tokens, edit: egui::TextEdit<'a>) -> egui::TextEdit<'a> {
    if !t.calque() {
        return edit;
    }
    edit.min_size(vec2(0.0, t.field_height()))
        .margin(Margin::symmetric(field_pad(t), 10))
        .font(egui::FontId::proportional(t.typography.body))
}

/// Rangée « champ et bouton » : haute comme le champ, le bouton centré sur lui
/// (dans une rangée ordinaire, posé le premier, il restait calé sur le haut du
/// champ, plus haut que lui). `add` pose de droite à gauche : le bouton
/// d'abord, le champ ensuite, qui prend la place restante.
pub(crate) fn field_row<R>(ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), t.field_height()), Layout::right_to_left(Align::Center), add).inner
}

/// Libellé d'un champ de formulaire : petit, gras, au-dessus du champ.
pub(crate) fn field_label(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.label(RichText::new(text).size(t.typography.small).family(fonts::demi()).color(t.colors.muted));
}

/// Côté d'où part une infobulle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// Au-dessus de l'élément (en dessous si la place manque).
    Above,
    /// À sa droite (rail des serveurs).
    Right,
}

/// Infobulle à flèche, immédiate, au-dessus de `resp` quand il est survolé.
pub(crate) fn tip(resp: Response, t: &Tokens, text: &str) -> Response {
    tip_at(resp, t, text, Side::Above)
}

/// Écart entre l'élément et la pointe de la flèche, et hauteur de la flèche.
const TIP_GAP: f32 = 4.0;
const TIP_ARROW: f32 = 5.0;
/// Largeur maximale d'une infobulle : celle du texte ailleurs, celle de la boîte entière
/// (contour et marges compris) dans les préréglages calqués.
const TIP_WIDTH: f32 = 190.0;

/// Marge latérale d'une infobulle.
fn tip_pad_x(t: &Tokens) -> f32 {
    t.spacing.control_x.min(12.0)
}

/// Largeur maximale du texte d'une infobulle : 190 moins le contour et les deux marges
/// (164) dans les préréglages calqués, 190 ailleurs.
fn tip_text_width(t: &Tokens) -> f32 {
    if t.calque() { TIP_WIDTH - 2.0 * (tip_pad_x(t) + 1.0) } else { TIP_WIDTH }
}

pub(crate) fn tip_at(resp: Response, t: &Tokens, text: &str, side: Side) -> Response {
    if text.is_empty() || !resp.hovered() || resp.ctx.input(|i| i.pointer.any_down()) {
        return resp;
    }
    tip_paint(&resp, resp.rect, t, text, side);
    resp
}

/// Dessine l'infobulle de `resp` au-dessus ou à côté de `target` (sans condition de survol).
fn tip_paint(resp: &Response, target: Rect, t: &Tokens, text: &str, side: Side) {
    let ctx = &resp.ctx;
    let screen = ctx.content_rect();
    let font = fonts::medium_font(t.typography.button);
    let galley = ctx.fonts_mut(|f| f.layout(text.to_owned(), font, t.colors.text, tip_text_width(t)));
    let pad = vec2(tip_pad_x(t), t.spacing.item_y * 2.0);
    let size = galley.size() + 2.0 * pad;
    // Au-dessus ou au-dessous : flèche de 7 dans le client (bulle à 11 de l'élément), 5 ailleurs.
    let arrow = if side == Side::Above { t.tip_arrow() } else { TIP_ARROW };
    let reach = TIP_GAP + arrow;
    // Rectangle de la bulle et pointe de la flèche ; `dir` : de la bulle vers l'élément.
    let (rect, tip, dir) = match side {
        Side::Right => {
            let rect = Rect::from_min_size(pos2(target.right() + reach, target.center().y - size.y / 2.0), size);
            (rect, pos2(target.right() + TIP_GAP, target.center().y), vec2(-1.0, 0.0))
        }
        Side::Above => {
            let x = (target.center().x - size.x / 2.0).clamp(screen.left() + 4.0, (screen.right() - 4.0 - size.x).max(screen.left() + 4.0));
            if target.top() - reach - size.y >= screen.top() {
                (Rect::from_min_size(pos2(x, target.top() - reach - size.y), size), pos2(target.center().x, target.top() - TIP_GAP), vec2(0.0, 1.0))
            } else {
                (Rect::from_min_size(pos2(x, target.bottom() + reach), size), pos2(target.center().x, target.bottom() + TIP_GAP), vec2(0.0, -1.0))
            }
        }
    };
    let layer = egui::LayerId::new(egui::Order::Tooltip, Id::unique("ferrocord-infobulle"));
    crate::sonde!(&ctx.layer_painter(layer), "infobulle", rect);
    // Une clé par élément visé : passer d'un bouton au voisin rejoue l'apparition.
    motion::pop(ctx, layer, Id::unique(("infobulle", resp.id)), tip, 0, motion::dur::POP);
    let p = ctx.layer_painter(layer);
    let r = t.r_embed();
    p.add(t.shadow(Elevation::Menu).as_shape(rect, r));
    p.rect_filled(rect, r, t.tip_fill());
    p.rect_stroke(rect, r, t.border(), egui::StrokeKind::Inside);
    // Flèche : triangle dont la base est sur le bord de la bulle.
    let across = vec2(dir.y, dir.x) * arrow;
    let base = tip - dir * arrow;
    p.add(Shape::convex_polygon(vec![base - across, base + across, tip], t.tip_fill(), Stroke::NONE));
    p.galley(rect.min + pad, galley, t.colors.text);
}

/// Ce que rend [`modal`].
pub(crate) struct ModalOut<R> {
    /// Ce que le contenu a rendu.
    #[allow(dead_code)]
    pub inner: R,
    /// Croix, Échap ou clic hors de la fenêtre.
    pub closed: bool,
    /// Clic sur le voile (une fenêtre qui garde un brouillon peut alors rester ouverte).
    pub veil_clicked: bool,
    /// Rectangle de la fenêtre.
    #[allow(dead_code)]
    pub rect: Rect,
}

/// Fenêtre modale au gabarit du client : titre et croix en haut, contenu,
/// puis pied en bande plus sombre où les boutons sont alignés à droite, le
/// principal au bout (`footer` les pose de droite à gauche : le principal
/// d'abord, « Annuler » ensuite). `width` : largeur du contenu.
#[allow(clippy::too_many_arguments)]
pub(crate) fn modal<R>(ctx: &egui::Context, t: &Tokens, id: Id, width: f32, title: &str, close_tip: &str, body: impl FnOnce(&mut Ui) -> R, footer: impl FnOnce(&mut Ui)) -> ModalOut<R> {
    modal_impl(ctx, t, id, width, title, close_tip, body, Some(footer), Head::PLAIN)
}

/// Fenêtre du même gabarit sans pied : titre et croix, contenu qui défile quand
/// la fenêtre est basse. Pour un contenu qui porte ses propres actions (assistant
/// à plusieurs pages, liste à choisir).
pub(crate) fn sheet<R>(ctx: &egui::Context, t: &Tokens, id: Id, width: f32, title: &str, close_tip: &str, body: impl FnOnce(&mut Ui) -> R) -> ModalOut<R> {
    modal_impl(ctx, t, id, width, title, close_tip, body, None::<fn(&mut Ui)>, Head::PLAIN)
}

/// Comme [`sheet`], avec la tête du client pour une fenêtre de choix : titre centré en gras,
/// sous-titre centré en dessous, croix à 12 du haut et 16 de la droite. Ailleurs que dans les
/// préréglages calqués, la tête reste celle de [`sheet`] (l'appelant garde alors le sous-titre
/// dans son contenu).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sheet_centered<R>(ctx: &egui::Context, t: &Tokens, id: Id, width: f32, title: &str, subtitle: &str, close_tip: &str, body: impl FnOnce(&mut Ui) -> R) -> ModalOut<R> {
    modal_impl(ctx, t, id, width, title, close_tip, body, None::<fn(&mut Ui)>, Head { subtitle: Some(subtitle), centered: true })
}

/// Tête d'une fenêtre : titre à gauche (ordinaire) ou centré avec son sous-titre.
#[derive(Clone, Copy)]
struct Head<'a> {
    subtitle: Option<&'a str>,
    centered: bool,
}

impl Head<'static> {
    const PLAIN: Head<'static> = Head { subtitle: None, centered: false };
}

#[allow(clippy::too_many_arguments)]
fn modal_impl<R, F: FnOnce(&mut Ui)>(ctx: &egui::Context, t: &Tokens, id: Id, width: f32, title: &str, close_tip: &str, body: impl FnOnce(&mut Ui) -> R, footer: Option<F>, style: Head) -> ModalOut<R> {
    let pad = t.spacing.card_pad;
    let r = t.r_card();
    let frame = t.modal_frame();
    // Tête centrée : seulement dans les préréglages calqués ; ailleurs, le titre ordinaire.
    let centered = style.centered && t.calque();
    let head = if centered { centered_head_margin() } else { head_margin(t) };
    // Ce que la fenêtre laisse au contenu : sa hauteur, moins le titre, le pied et de l'air autour.
    let foot = if footer.is_some() { 4.0 * t.spacing.item_x + footer_height(t) } else { 0.0 };
    let chrome = f32::from(head.top) + close_side(t) + t.spacing.item_x + pad + foot + 2.0 * pad;
    let room = (ctx.content_rect().height() - chrome).max(4.0 * button_height(t));
    let mut cross = false;
    // Nommée pour les lecteurs d'écran : le rôle « dialogue » vient de l'aire, le nom du titre.
    let area = egui::Modal::default_area(id).accessible_name(title);
    let shown = egui::Modal::new(id).frame(frame).area(area).backdrop_color(modal_veil(t)).show(ctx, |ui| {
        ui.set_width(modal_inner_width(t, width));
        ui.spacing_mut().item_spacing.y = 0.0;
        // Contenu : la largeur donnée, moins les marges latérales quand elle compte la fenêtre entière.
        let width = modal_inner_width(t, width) - 2.0 * pad;
        egui::Frame::new().inner_margin(head).show(ui, |ui| {
            if centered {
                // Titre et sous-titre centrés ; la croix est posée à part, à 12 du haut et 16 de la droite.
                let side = close_side(t);
                let at = Rect::from_min_size(pos2(ui.max_rect().right() - side, ui.max_rect().top() - f32::from(head.top) + 12.0), Vec2::splat(side));
                ui.vertical_centered(|ui| {
                    ui.add(egui::Label::new(RichText::new(title).family(fonts::demi()).size(t.typography.title * 1.25).color(t.colors.text_strong)).wrap());
                    if let Some(sub) = style.subtitle {
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(sub).color(t.colors.text)).wrap());
                    }
                });
                let mut cross_ui = ui.new_child(egui::UiBuilder::new().max_rect(at));
                cross = close_button(&mut cross_ui, t, close_tip).clicked();
                return;
            }
            ui.horizontal(|ui| {
                let room = ui.available_width() - close_side(t) - t.spacing.item_x;
                ui.allocate_ui_with_layout(vec2(room, 0.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(title).family(fonts::demi()).size(t.typography.title * 1.25).color(t.colors.text_strong)).wrap());
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| cross = close_button(ui, t, close_tip).clicked());
            });
        });
        // Avec un pied (préréglages calqués) : pas de marge basse, l'écart avec les boutons est celui du pied.
        let bottom = if t.calque() && footer.is_some() { 0 } else { px(pad) };
        let inner = egui::Frame::new()
            .inner_margin(Margin { left: px(pad), right: px(pad), top: 0, bottom })
            .show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = t.spacing.item_y;
                // Fenêtre basse : le contenu défile, le titre et le pied restent à l'écran.
                // Seulement quand il dépasse (hauteur de l'image d'avant) : une zone de
                // défilement autour d'un contenu qui tient déplace la fenêtre d'une image à l'autre.
                let tall_id = id.with("haut");
                let tall = ui.data(|d| d.get_temp::<f32>(tall_id)).is_some_and(|h| h > room);
                if tall {
                    egui::ScrollArea::vertical()
                        .id_salt(id)
                        .max_height(room)
                        .show(ui, |ui| {
                            ui.set_width(width);
                            let top = ui.cursor().top();
                            let inner = body(ui);
                            let h = ui.min_rect().bottom() - top;
                            ui.data_mut(|d| d.insert_temp(tall_id, h));
                            inner
                        })
                        .inner
                } else {
                    let top = ui.cursor().top();
                    let inner = body(ui);
                    let h = ui.min_rect().bottom() - top;
                    ui.data_mut(|d| d.insert_temp(tall_id, h));
                    inner
                }
            })
            .inner;
        // Pied : bande plus sombre sur toute la largeur, coins du bas arrondis avec la fenêtre
        // (du fond de la fenêtre dans les préréglages calqués).
        if let Some(footer) = footer {
            egui::Frame::new().fill(footer_fill(t)).corner_radius(CornerRadius { nw: 0, ne: 0, sw: r.sw, se: r.se }).inner_margin(Margin::symmetric(px(pad), px(t.spacing.item_x * 2.0))).show(ui, |ui| {
            // Mêmes marges de côté que le contenu : le bouton principal finit au bord droit des champs.
            let wide = width;
            ui.set_width(wide);
            ui.spacing_mut().item_spacing.y = t.spacing.item_y;
            // Hauteur donnée : centrés dans toute la place restante, les boutons étiraient le pied.
            ui.allocate_ui_with_layout(vec2(wide, footer_height(t)), Layout::right_to_left(Align::Center), |ui| {
                ui.data_mut(|d| d.insert_temp(footer_mark(), true));
                footer(ui);
                ui.data_mut(|d| d.remove::<bool>(footer_mark()));
            });
            });
        }
        crate::sonde!(ui, "modale", crate::ui::releve::sonde::cadre(ui));
        inner
    });
    ModalOut { closed: cross || shown.should_close(), veil_clicked: shown.backdrop_response.clicked(), inner: shown.inner, rect: shown.response.rect }
}

/// Marges de l'en-tête d'une fenêtre (titre et croix). Préréglages calqués : 16 en haut et 24 de
/// chaque côté (la croix finit à 24 du bord droit, à 16 du haut, comme dans le client) ; ailleurs,
/// la marge de carte à gauche et sa moitié à droite et en haut.
fn head_margin(t: &Tokens) -> Margin {
    let pad = t.spacing.card_pad;
    if t.calque() {
        Margin { left: px(pad), right: px(pad), top: 16, bottom: px(t.spacing.item_x) }
    } else {
        Margin { left: px(pad), right: px(pad / 2.0), top: px(pad / 2.0), bottom: px(t.spacing.item_x) }
    }
}

/// Marges de la tête centrée d'une fenêtre de choix (préréglages calqués) : 24 en haut, 16 sur les
/// côtés, 0 en bas (valeurs relevées sur le client).
fn centered_head_margin() -> Margin {
    Margin { left: 16, right: 16, top: 24, bottom: 0 }
}

/// Largeur de la fenêtre, marges latérales comprises (contour exclu) : le contenu
/// demandé et ses deux marges ; dans les préréglages calqués, la largeur donnée
/// est celle de la fenêtre (440 donnent 442 avec le contour, comme le client).
fn modal_inner_width(t: &Tokens, width: f32) -> f32 {
    if t.calque() { width } else { width + 2.0 * t.spacing.card_pad }
}

/// Fond du pied d'une fenêtre modale : celui de la fenêtre dans les préréglages
/// calqués, une bande plus sombre ailleurs.
fn footer_fill(t: &Tokens) -> Color32 {
    if t.calque() { Color32::TRANSPARENT } else { t.colors.bg1 }
}

/// Fenêtre nue, de taille fixe : même fond, même bord, même voile que [`modal`],
/// sans titre ni croix (sélecteur de partage, à la façon du client). Elle se
/// ferme par Échap ou par un clic hors d'elle ; `name` est son nom pour les
/// lecteurs d'écran. `body` reçoit le rectangle intérieur (marges retirées).
pub(crate) fn pane<R>(ctx: &egui::Context, t: &Tokens, id: Id, size: Vec2, name: &str, body: impl FnOnce(&mut Ui, Rect) -> R) -> ModalOut<R> {
    // Le nœud « dialogue » nommé est posé à la main : il porte le rectangle de la fenêtre, que les
    // lecteurs d'écran et les essais utilisent (le nœud de l'aire n'en a pas).
    let shown = egui::Modal::new(id).frame(t.modal_frame()).backdrop_color(modal_veil(t)).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, name));
        let inner = rect.shrink(t.spacing.card_pad);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
        body(&mut child, inner)
    });
    ModalOut { closed: shown.should_close(), veil_clicked: shown.backdrop_response.clicked(), inner: shown.inner, rect: shown.response.rect }
}

fn px(v: f32) -> i8 {
    v.round().clamp(0.0, f32::from(i8::MAX)) as i8
}

pub(crate) fn close_side(t: &Tokens) -> f32 {
    t.spacing.control_height.max(28.0)
}

/// Croix de fermeture d'une fenêtre (coin haut droit).
pub(crate) fn close_button(ui: &mut Ui, t: &Tokens, tip_text: &str) -> Response {
    if t.calque() {
        return close_button_faded(ui, t, tip_text);
    }
    close_button_inked(ui, t, tip_text, (t.colors.muted, t.colors.text_strong), t.colors.row_hover)
}

/// Côté de l'icône d'une croix de fenêtre : 24 dans les préréglages calqués, 16 ailleurs.
fn close_icon(t: &Tokens) -> f32 {
    if t.calque() { t.typography.icon } else { 16.0 }
}

/// Croix du client : icône de 24 dans une boîte de 32, sans fond au survol, à
/// moitié opaque au repos et pleine au survol (fondu de 0,2 s).
fn close_button_faded(ui: &mut Ui, t: &Tokens, tip_text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(close_side(t)), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    let k = motion::toward(ui.ctx(), resp.id, hot, motion::dur::CLOSE);
    let ink = t.colors.text_strong.gamma_multiply(egui::lerp(0.5..=1.0, k));
    icons::paint(Icon::Close, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(close_icon(t).min(rect.width()))), ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip_text));
    tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip_text)
}

/// Croix posée sur une image (bannière d'un profil), sur le disque sombre
/// [`Tokens::media_veil`] : traits clairs dans tous les thèmes.
pub(crate) fn close_button_on_media(ui: &mut Ui, t: &Tokens, tip_text: &str) -> Response {
    close_button_inked(ui, t, tip_text, (t.on_media_dim(), t.on_media()), Color32::TRANSPARENT)
}

fn close_button_inked(ui: &mut Ui, t: &Tokens, tip_text: &str, ink: (Color32, Color32), hover: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(close_side(t)), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    let k = motion::hover(ui.ctx(), resp.id, hot);
    if k > 0.0 && hover != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, t.r_row(), hover.gamma_multiply(k));
    }
    icons::paint(Icon::Close, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0_f32.min(rect.width()))), motion::mix(ink.0, ink.1, k));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip_text));
    tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip_text)
}

/// Onglet souligné (profil complet) : texte en graisse moyenne, trait de 2
/// sous l'onglet actif, fondu au survol. À poser dans une rangée horizontale.
pub(crate) fn tab(ui: &mut Ui, t: &Tokens, text: &str, active: bool) -> Response {
    let ink = if active { t.colors.text_strong } else { t.colors.muted };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), fonts::medium_font(t.typography.button), ink);
    let line = 2.0 * t.shapes.border.max(1.0);
    let size = vec2(galley.size().x, button_height(t) + line);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, active, text));
    crate::sonde!(ui, "onglet", rect, survol = resp.hovered(), choisi = active);
    if ui.is_rect_visible(rect) {
        let k = if active { 1.0 } else { motion::hover(ui.ctx(), resp.id, resp.hovered() || resp.has_focus()) * 0.5 };
        let p = ui.painter();
        p.galley(pos2(rect.left(), rect.top() + (button_height(t) - galley.size().y) / 2.0), galley, motion::mix(ink, t.colors.text_strong, k));
        if k > 0.0 {
            let under = Rect::from_min_max(pos2(rect.left(), rect.bottom() - line), rect.max);
            p.rect_filled(under, line / 2.0, t.colors.text_strong.gamma_multiply(k));
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Vrai dans les préréglages calqués : les listes déroulantes y suivent le champ du client.
fn calque(ctx: &egui::Context) -> bool {
    super::settings::shell::check_ink(ctx).is_some()
}

/// Liste déroulante des réglages. Dans les préréglages calqués : le champ de
/// sélection du client (hauteur, fond et filet viennent du fournisseur de style
/// du thème), un chevron discret retourné quand la liste est ouverte, des
/// options de la hauteur d'un champ et une marge de 4. Dans les autres, la liste
/// d'egui, inchangée (triangle compris).
pub(crate) fn combo<'a>(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug, selected: impl egui::IntoAtoms<'a>) -> egui::ComboBox<'a> {
    let combo = egui::ComboBox::from_id_salt(id).selected_text(selected);
    if !calque(ui.ctx()) {
        return combo;
    }
    combo
        .icon(|ui, rect, visuals, open| {
            let ink = super::settings::shell::chevron_ink(ui.ctx()).unwrap_or(visuals.fg_stroke.color);
            let side = rect.width().min(16.0);
            icons::paint(if open { Icon::ChevronUp } else { Icon::ChevronDown }, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(side)), ink);
        })
        .popup_style(egui::style::StyleModifier::new(|style| {
            style.spacing.interact_size.y = 40.0;
            style.spacing.menu_margin = Margin::same(4);
        }))
}

/// Option d'une liste déroulante (ou d'un menu de choix). Dans les préréglages
/// calqués, une coche en texte fort à droite marque l'option choisie ; ailleurs,
/// c'est l'étiquette sélectionnable d'egui.
pub(crate) fn option<'a>(ui: &mut Ui, selected: bool, text: impl egui::IntoAtoms<'a>) -> Response {
    let Some(ink) = super::settings::shell::check_ink(ui.ctx()) else {
        return ui.selectable_label(selected, text);
    };
    // La place de la coche est toujours réservée : la liste garde sa largeur quel que soit le choix.
    let check = egui::Atom::paint(Vec2::splat(16.0), move |ui, args| {
        if selected {
            icons::paint(Icon::Check, ui.painter(), args.rect, ink);
        }
    });
    ui.add(egui::Button::selectable(selected, (text, egui::Atom::grow(), check)))
}

/// [`option`] qui range `value` dans `current` au clic, comme `selectable_value`.
pub(crate) fn option_value<'a, V: PartialEq>(ui: &mut Ui, current: &mut V, value: V, text: impl egui::IntoAtoms<'a>) -> Response {
    let mut response = option(ui, *current == value, text);
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

/// Ancre d'un texte centré dans un rectangle (raccourci des pastilles et étiquettes).
pub(crate) fn centered(p: &egui::Painter, rect: Rect, text: &str, font: egui::FontId, color: Color32) {
    p.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}

/// Curseur des réglages. Dans les préréglages calqués : celui du client (rail de 4, partie
/// remplie en accent opaque, poignée ronde blanche de 16, valeur en infobulle pendant le
/// glisser). Ailleurs : le curseur d'egui, inchangé, avec sa case de valeur.
///
/// `step` : pas de la valeur et des flèches ; 0 pour un curseur continu (les flèches font
/// alors un centième de l'étendue). `show` met la valeur en texte (infobulle, case d'egui).
/// La largeur est `spacing.slider_width` (180 au moins en calqué). Le contour de focus est celui de `a11y::focus_ring`, au clavier seulement. Glisser, clic sur le rail, flèches, Début, Fin et les
/// demandes d'un lecteur d'écran (valeur, plus, moins) changent la valeur.
pub(crate) fn slider<N: egui::emath::Numeric>(ui: &mut Ui, t: &Tokens, value: &mut N, range: std::ops::RangeInclusive<N>, step: f64, show: impl Fn(f64) -> String) -> Response {
    let Some(look) = t.slider_look() else {
        return ui.add(egui::Slider::new(value, range).step_by(step).custom_formatter(|v, _| show(v)));
    };
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let span = hi - lo;
    // Pas effectif : celui demandé, sinon l'unité d'un entier ou un centième de l'étendue.
    let unit = if step > 0.0 { step } else if N::INTEGRAL { 1.0 } else { span / 100.0 };
    let snap = |v: f64| {
        let v = if step > 0.0 { lo + ((v - lo) / step).round() * step } else { v };
        let v = if N::INTEGRAL { v.round() } else { v };
        v.clamp(lo.min(hi), hi.max(lo))
    };
    let enabled = ui.is_enabled();
    // Rail d'au moins 180 : les curseurs calqués n'ont pas de case de valeur, un rail de 100 serait court.
    let size = vec2(ui.spacing().slider_width.max(180.0), ui.spacing().interact_size.y.max(look.handle));
    let mut response = ui.allocate_response(size, Sense::click_and_drag());
    let (id, half) = (response.id, look.handle / 2.0);
    let travel = (response.rect.width() - look.handle).max(1.0);
    let old = value.to_f64().clamp(lo.min(hi), hi.max(lo));
    let mut new = old;
    if enabled {
        if (response.is_pointer_button_down_on() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
            && span > 0.0
        {
            let f = f64::from(((pos.x - response.rect.left() - half) / travel).clamp(0.0, 1.0));
            new = snap(lo + f * span);
        }
        if response.is_pointer_button_down_on() && !response.has_focus() {
            response.request_focus();
        }
        if response.has_focus() {
            // Les flèches règlent la valeur : elles ne déplacent pas le focus.
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
            let (more, less, home, end) = ui.input(|i| {
                (
                    i.num_presses(egui::Key::ArrowRight) + i.num_presses(egui::Key::ArrowUp),
                    i.num_presses(egui::Key::ArrowLeft) + i.num_presses(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::Home),
                    i.key_pressed(egui::Key::End),
                )
            });
            new = snap(new + (more as f64 - less as f64) * unit);
            if home {
                new = lo;
            }
            if end {
                new = hi;
            }
        }
        // Lecteur d'écran : plus, moins, valeur donnée.
        let (inc, dec, set) = ui.input(|i| {
            use egui::accesskit::{Action, ActionData};
            (
                i.num_accesskit_action_requests(id, Action::Increment),
                i.num_accesskit_action_requests(id, Action::Decrement),
                i.accesskit_action_requests(id, Action::SetValue).filter_map(|r| if let Some(ActionData::NumericValue(v)) = r.data { Some(v) } else { None }).last(),
            )
        });
        if let Some(v) = set {
            new = snap(v);
        }
        new = snap(new + (inc as f64 - dec as f64) * unit);
    }
    if new != old || value.to_f64() != old {
        *value = N::from_f64(new);
    }
    if new != old {
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::slider(enabled, new, ""));
    ui.ctx().accesskit_node_builder(id, |b| {
        use egui::accesskit::Action;
        b.set_min_numeric_value(lo);
        b.set_max_numeric_value(hi);
        b.set_numeric_value_step(unit);
        b.add_action(Action::SetValue);
        if new < hi {
            b.add_action(Action::Increment);
        }
        if lo < new {
            b.add_action(Action::Decrement);
        }
    });
    if ui.is_rect_visible(response.rect) {
        let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.5) };
        let p = ui.painter();
        let f = if span > 0.0 { ((new - lo) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let (cy, x) = (response.rect.center().y, response.rect.left() + half + travel * f);
        let rail = Rect::from_center_size(pos2(response.rect.center().x, cy), vec2(response.rect.width(), look.rail_height));
        let r = CornerRadius::same(look.rail_radius);
        p.rect_filled(rail, r, fade(look.rail));
        let filled = Rect::from_min_max(rail.min, pos2(x, rail.max.y));
        p.rect_filled(filled, r, fade(look.fill));
        p.rect_stroke(filled, r, Stroke::new(look.fill_edge.width, fade(look.fill_edge.color)), egui::StrokeKind::Inside);
        let knob = Rect::from_center_size(pos2(x, cy), Vec2::splat(look.handle));
        p.add(look.handle_shadow.as_shape(knob, CornerRadius::same(half as u8)));
        p.circle(knob.center(), half - look.handle_edge.width / 2.0, fade(look.handle_fill), Stroke::new(look.handle_edge.width, fade(look.handle_edge.color)));
        if enabled && response.dragged() {
            tip_paint(&response, knob, t, &show(new), Side::Above);
        }
    }
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, Preset, MIN_TEXT};

    #[test]
    fn modal_veil_onyx_184_ailleurs_100() {
        for p in Preset::ALL {
            let a = modal_veil(&p.tokens()).a();
            assert_eq!(a, if p == Preset::Onyx { 184 } else { 100 }, "{p:?}");
        }
    }

    #[test]
    fn disabled_primary_onyx_moitie_et_gris_releve() {
        let t = Preset::Onyx.tokens();
        let (fill, ink) = disabled(&t, Kind::Primary);
        assert_eq!(fill, motion::mix(t.colors.bg2, t.colors.accent, 0.5));
        assert!(contrast_ratio(ink, fill) >= crate::theme::MIN_MUTED);
        assert!(ink.r().abs_diff(0x83) <= 4 && ink.r() == ink.g() && ink.g() == ink.b(), "{ink:?}");
        // Les autres préréglages gardent 45 %.
        let r = Preset::Rouille.tokens();
        assert_eq!(disabled(&r, Kind::Primary).0, motion::mix(r.colors.bg2, r.colors.accent, 0.45));
    }

    #[test]
    fn disabled_primary_in_footer_fades_into_window_fill() {
        use crate::theme::MIN_MUTED;
        let t = Preset::Sombre.tokens();
        let (fill, ink) = disabled_on(&t, Kind::Primary, t.window_fill());
        assert_eq!(fill, motion::mix(t.window_fill(), t.colors.accent, 0.45));
        assert!(contrast_ratio(ink, fill) >= MIN_MUTED);
        // Hors pied : l'aplat reste celui de bg2.
        assert_eq!(disabled(&t, Kind::Primary).0, motion::mix(t.colors.bg2, t.colors.accent, 0.45));
        // Rendu : l'aplat peint du bouton désactivé suit le repère du pied.
        let painted = |footer: bool| {
            let t = t.scaled();
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            t.apply(&ctx);
            let mut out = egui::FullOutput::default();
            for _ in 0..2 {
                out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.data_mut(|d| d.insert_temp(footer_mark(), footer));
                    ui.add_enabled_ui(false, |ui| button(ui, &t, Kind::Primary, "Enregistrer"));
                });
                out.textures_delta.clear();
            }
            out.shapes.iter().find_map(|s| match &s.shape { Shape::Rect(r) if r.fill.a() > 0 => Some(r.fill), _ => None }).expect("aplat")
        };
        let (pied, hors) = (painted(true), painted(false));
        // egui estompe le bouton désactivé : l'aplat peint garde la teinte du mélange attendu.
        assert_ne!(pied, hors);
        assert!(pied.a() > 0 && hors.a() > 0);
    }

    fn pass(ctx: &egui::Context, f: impl FnMut(&mut Ui)) {
        let mut out = ctx.run_ui(egui::RawInput::default(), f);
        out.textures_delta.clear();
    }

    /// Hauteur d'une liste déroulante fermée sous ce préréglage.
    fn combo_height(p: Preset) -> f32 {
        let ctx = egui::Context::default();
        let t = p.tokens();
        t.apply(&ctx);
        crate::ui::settings::shell::remember(&ctx, &t);
        let mut height = 0.0;
        pass(&ctx, |ui| {
            height = combo(ui, "liste", "Français").show_ui(ui, |_| {}).response.rect.height();
        });
        // Deuxième image : les styles du thème sont lus.
        pass(&ctx, |ui| {
            height = combo(ui, "liste", "Français").show_ui(ui, |_| {}).response.rect.height();
        });
        height
    }

    /// Formes d'une liste fermée, par `combo` ou (`plain`) par la liste d'egui telle quelle.
    fn closed_list_look(p: Preset, plain: bool) -> String {
        let ctx = egui::Context::default();
        let t = p.tokens();
        t.apply(&ctx);
        crate::ui::settings::shell::remember(&ctx, &t);
        let mut look = String::new();
        // Deuxième image : les styles du thème sont lus.
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                if plain {
                    egui::ComboBox::from_id_salt("liste").selected_text("Français").show_ui(ui, |_| {});
                } else {
                    combo(ui, "liste", "Français").show_ui(ui, |_| {});
                }
            });
            out.textures_delta.clear();
            look = format!("{:?}", out.shapes);
        }
        look
    }

    /// Hors des préréglages calqués, `combo` rend exactement la liste d'egui (triangle compris) ;
    /// dans les calqués, le chevron et la hauteur la distinguent.
    #[test]
    fn combo_keeps_the_egui_list_outside_calque_presets() {
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(closed_list_look(p, false), closed_list_look(p, true), "{p:?}");
        }
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            assert_ne!(closed_list_look(p, false), closed_list_look(p, true), "{p:?}");
        }
    }

    /// Option d'une liste : l'étiquette d'egui hors des calqués ; dans les calqués, la place de la
    /// coche est réservée, choisie ou non (la liste garde sa largeur).
    #[test]
    fn option_reserves_the_check_in_calque_presets_only() {
        let option_width = |p: Preset, selected: bool, plain: bool| {
            let ctx = egui::Context::default();
            let t = p.tokens();
            t.apply(&ctx);
            crate::ui::settings::shell::remember(&ctx, &t);
            let mut width = 0.0;
            pass(&ctx, |ui| {
                width = if plain { ui.selectable_label(selected, "Français").rect.width() } else { option(ui, selected, "Français").rect.width() };
            });
            width
        };
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(option_width(p, true, false), option_width(p, true, true), "{p:?} : étiquette d'egui");
        }
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            assert_eq!(option_width(p, true, false), option_width(p, false, false), "{p:?}");
            assert!(option_width(p, true, false) > option_width(p, true, true), "{p:?} : place de la coche");
        }
    }

    /// Dans les préréglages calqués, la liste déroulante a la hauteur d'un champ (40) ;
    /// les autres préréglages gardent celle d'egui.
    #[test]
    fn combo_has_the_field_height_in_calque_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            assert_eq!(combo_height(p), p.tokens().field_height(), "{p:?}");
            assert_eq!(combo_height(p), 40.0, "{p:?}");
        }
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert!(combo_height(p) < 40.0, "{p:?} : inchangée");
        }
    }

    /// Chaque bouton plein porte un texte lisible, au repos comme survolé, dans tous les préréglages.
    #[test]
    fn button_text_is_readable_on_every_fill() {
        for p in Preset::ALL {
            let t = p.tokens();
            for kind in [Kind::Primary, Kind::Secondary, Kind::Danger, Kind::Success] {
                let (fill, hover, ink) = colors(&t, kind);
                assert!(contrast_ratio(ink, fill) >= MIN_TEXT, "{} {kind:?} : {:.2}", p.key(), contrast_ratio(ink, fill));
                assert!(contrast_ratio(ink, hover) >= MIN_TEXT, "{} {kind:?} survolé : {:.2}", p.key(), contrast_ratio(ink, hover));
            }
        }
    }

    /// Un bouton désactivé reste lisible (3:1) dans tous les préréglages : en
    /// thème clair, « Envoyer » désactivé était blanc sur lavande pâle.
    #[test]
    fn disabled_button_text_is_readable_in_every_preset() {
        let mut fails = Vec::new();
        for p in Preset::ALL {
            let t = p.tokens();
            for kind in [Kind::Primary, Kind::Secondary, Kind::Danger, Kind::Success, Kind::Link] {
                let (fill, ink) = disabled(&t, kind);
                let under = if kind == Kind::Link { t.colors.bg2 } else { fill };
                let r = contrast_ratio(ink, under);
                if r < crate::theme::MIN_MUTED {
                    fails.push(format!("{} {kind:?} désactivé : {r:.2}", p.key()));
                }
                // Désactivé se voit : l'aplat n'est plus celui du bouton actif.
                if kind != Kind::Link && fill == colors(&t, kind).0 {
                    fails.push(format!("{} {kind:?} : aplat désactivé identique", p.key()));
                }
            }
        }
        assert!(fails.is_empty(), "{fails:#?}");
    }

    /// Ce qui se pose sur une image, une vidéo ou une tuile d'appel (nom,
    /// durée, bouton de lecture) se lit dans tous les préréglages, que la
    /// pastille soit sur du blanc, du noir ou le fond des tuiles.
    #[test]
    fn media_labels_are_readable_in_every_preset() {
        let over = |fg: Color32, bg: Color32| {
            let a = f32::from(fg.a()) / 255.0;
            let [r, g, b, _] = fg.to_srgba_unmultiplied();
            let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
            Color32::from_rgb(mix(r, bg.r()), mix(g, bg.g()), mix(b, bg.b()))
        };
        let mut fails = Vec::new();
        for p in Preset::ALL {
            let t = p.tokens();
            for (name, bg) in [("blanc", Color32::WHITE), ("noir", Color32::BLACK), ("bg3", t.colors.bg3), ("bg2", t.colors.bg2)] {
                let pill = over(t.media_veil(), bg);
                for (what, ink, min) in [("on_media", t.on_media(), MIN_TEXT), ("on_media_dim", t.on_media_dim(), crate::theme::MIN_MUTED), ("on_media_danger", t.on_media_danger(), crate::theme::MIN_MUTED)] {
                    let r = contrast_ratio(ink, pill);
                    if r < min {
                        fails.push(format!("{} {what} sur {name} : {r:.2} < {min}", p.key()));
                    }
                }
            }
        }
        assert!(fails.is_empty(), "{fails:#?}");
    }

    /// Une case ou un bouton radio non cochés se détachent de la page dans tous
    /// les préréglages (dans Onyx, ils se fondaient dans le noir).
    #[test]
    fn unchecked_boxes_stand_out_in_every_preset() {
        for p in Preset::ALL {
            let t = p.tokens();
            let fill = t.visuals().widgets.inactive.bg_fill;
            for (name, bg) in [("bg2", t.colors.bg2), ("bg1", t.colors.bg1)] {
                let r = contrast_ratio(fill, bg);
                assert!(r >= crate::theme::BOX_CONTRAST - 0.25, "{} case sur {name} : {r:.2}", p.key());
            }
        }
    }

    /// Un champ qui prend le clavier garde sa taille, et son trait devient l'anneau du thème
    /// (2 en accent dans les calqués, 1 en `link` ailleurs).
    #[test]
    fn focused_field_draws_the_theme_ring_without_resizing() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille] {
            let t = p.tokens().scaled();
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            t.apply(&ctx);
            let id = Id::unique("champ-essai");
            let run = |focus: bool| {
                let (mut size, mut text) = (Vec2::ZERO, String::new());
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let edit = egui::TextEdit::singleline(&mut text).id(id).desired_width(300.0).margin(Margin::symmetric(12, 0));
                    let r = ui.add_sized(vec2(300.0, t.field_height()), edit);
                    if focus {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    size = r.rect.size();
                });
                out.textures_delta.clear();
                let ring = t.field_active_stroke();
                let drawn = out.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke.width == ring.width && r.stroke.color == ring.color));
                (size, drawn)
            };
            let (rest, drawn_rest) = run(false);
            run(true);
            let (focused, drawn_focused) = run(true);
            assert_eq!(rest, focused, "{} : le champ change de taille", p.key());
            assert!(drawn_focused, "{} : pas d'anneau au clavier", p.key());
            assert!(!drawn_rest, "{} : anneau sans clavier", p.key());
        }
    }

    /// Hauteurs du client dans les thèmes calqués : bouton de 32, champ de 40.
    #[test]
    fn sizes_follow_the_client() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let (mut b, mut f, mut wide, mut small) = (Vec2::ZERO, Vec2::ZERO, 0.0, 0.0);
        for _ in 0..2 {
            pass(&ctx, |ui| {
                small = button(ui, &t, Kind::Secondary, "Ok").rect.width();
                b = button(ui, &t, Kind::Primary, "Enregistrer").rect.size();
                wide = button_wide(ui, &t, Kind::Secondary, "Ok", 200.0).rect.width();
                ui.allocate_ui(vec2(300.0, 100.0), |ui| f = field(ui, &t, &mut String::new(), "Nom").rect.size());
            });
        }
        assert_eq!(b.y, 32.0);
        assert!(b.x > 2.0 * t.spacing.control_x);
        assert_eq!(wide, 200.0);
        assert!(small >= 60.0, "« Ok » mesure {small}, moins que la largeur mini de 60");
        assert_eq!(f, vec2(300.0, 40.0));
        // Rouille garde sa hauteur d'avant : le texte et ses marges.
        assert_eq!(button_height(&Preset::Rouille.tokens()), 31.0);
    }

    /// Champ d'une page de paramètres : 40 de haut dans les préréglages calqués (une ligne, et une
    /// zone de plusieurs lignes d'au moins autant), inchangé dans Rouille.
    #[test]
    fn page_fields_follow_the_client() {
        fn heights(p: Preset) -> (f32, f32, f32) {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let (mut line, mut area, mut plain) = (0.0, 0.0, 0.0);
            for _ in 0..2 {
                pass(&ctx, |ui| {
                    let mut text = String::new();
                    line = ui.add(field_edit(&t, egui::TextEdit::singleline(&mut text))).rect.height();
                    area = ui.add(field_area(&t, egui::TextEdit::multiline(&mut text).desired_rows(3))).rect.height();
                    plain = ui.add(egui::TextEdit::singleline(&mut text)).rect.height();
                });
            }
            (line, area, plain)
        }
        let (line, area, _) = heights(Preset::Sombre);
        assert_eq!(line, 40.0);
        assert!(area >= 40.0, "zone de {area}");
        let (line, _, plain) = heights(Preset::Rouille);
        assert_eq!(line, plain, "Rouille garde son champ");
    }

    /// Dans une zone de plusieurs lignes calquée, le texte est à 12 du bord et à 10 du haut.
    #[test]
    fn area_text_sits_at_the_client_margins() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let (mut rect, mut galley) = (egui::Rect::NOTHING, egui::Pos2::ZERO);
        for _ in 0..2 {
            pass(&ctx, |ui| {
                let mut text = String::from("Motif");
                let out = field_area(&t, egui::TextEdit::multiline(&mut text).desired_rows(3)).show(ui);
                rect = out.response.rect;
                galley = out.galley_pos;
            });
        }
        assert_eq!(galley.x - rect.left(), 12.0);
        assert_eq!(galley.y - rect.top(), 10.0);
    }

    /// Les pages de paramètres (utilisateur, salon, serveur, apparence) n'emploient plus les
    /// boutons d'egui : tout passe par `form`. Les champs de texte y passent par `field_edit` ou
    /// `field_area` (la recherche de la colonne et le champ hexadécimal gardent leur taille).
    /// Garde de source, ligne par ligne : un `TextEdit` construit sur une ligne puis enveloppé par
    /// `field_edit` sur la suivante serait refusé à tort, et une construction écrite sur plusieurs
    /// lignes peut passer à travers. C'est acceptable pour ce type de garde.
    #[test]
    fn settings_pages_use_the_form_buttons() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut files = vec![root.join("appearance.rs"), root.join("look.rs")];
        for dir in ["settings", "channel_settings", "guild_settings"] {
            files.extend(std::fs::read_dir(root.join(dir)).unwrap().flatten().map(|e| e.path()));
        }
        for path in files.into_iter().filter(|p| p.extension().is_some_and(|e| e == "rs")) {
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // Les essais du fichier (après `mod tests`) ne comptent pas.
            let code_part = text.split("#[cfg(test)]").next().unwrap_or(&text);
            for (n, line) in code_part.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                assert!(!code.contains("ui.button(") && !code.contains("egui::Button::new("), "{}:{} : bouton d'egui dans une page de paramètres", path.display(), n + 1);
                let raw_edit = code.contains("egui::TextEdit::") && !code.contains("field_edit(") && !code.contains("field_area(");
                // Deux champs gardent leur taille : la recherche de la colonne (nav.rs) et le champ
                // hexadécimal en police monospace (look.rs). Seule leur ligne est exemptée : un
                // nouveau champ brut dans ces fichiers est refusé.
                let own_size = (name == "nav.rs" && code.starts_with("let edit = egui::TextEdit::singleline(text)")) || (name == "look.rs" && code.contains("TextStyle::Monospace"));
                assert!(!raw_edit || own_size, "{}:{} : champ de texte brut dans une page de paramètres", path.display(), n + 1);
            }
        }
    }

    /// Fenêtre modale des préréglages calqués : 442 de large au total pour un contenu
    /// de 440, pied du fond de la fenêtre (plus de bande), boutons du pied de 40 de
    /// haut (les autres restent à 32), croix à icône de 24 dans une boîte de 32.
    #[test]
    fn modal_follows_the_client_measures() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let (mut window, mut foot, mut outside, mut cross) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
        for _ in 0..3 {
            pass(&ctx, |ui| {
                let out = modal(
                    ui.ctx(),
                    &t,
                    Id::unique("largeur"),
                    440.0,
                    "Titre",
                    "Fermer",
                    |ui| {
                        outside = button(ui, &t, Kind::Secondary, "Corps").rect.size();
                        cross = close_button(ui, &t, "Fermer").rect.size();
                    },
                    |ui| foot = button(ui, &t, Kind::Primary, "Oui").rect.size(),
                );
                window = out.rect.size();
            });
        }
        assert_eq!(window.x, 442.0, "fenêtre : {window:?}");
        assert_eq!((foot.y, outside.y, cross), (40.0, 32.0, Vec2::splat(32.0)));
        assert_eq!((footer_fill(&t), close_icon(&t)), (Color32::TRANSPARENT, 24.0));
        // Hors des calqués : la bande plus sombre, l'icône de 16 et la largeur d'avant.
        let r = Preset::Rouille.tokens().scaled();
        assert_eq!((footer_fill(&r), close_icon(&r)), (r.colors.bg1, 16.0));
        assert_eq!(modal_inner_width(&r, 440.0), 440.0 + 2.0 * r.spacing.card_pad);
        assert_eq!(modal_inner_width(&t, 440.0), 440.0);
        assert_eq!(footer_height(&t), t.field_height());
        assert_eq!(footer_height(&r), button_height(&r));
    }

    /// Infobulle : sur la surface haute du thème, pas sur le fond des menus.
    #[test]
    fn tooltip_uses_the_raised_surface() {
        let t = Preset::Sombre.tokens();
        assert_eq!(t.tip_fill(), Color32::from_rgb(0x24, 0x24, 0x29));
        assert_ne!(t.tip_fill(), t.colors.menu_bg);
    }

    /// La fenêtre modale rend la valeur du contenu ; ni croix ni Échap : elle reste ouverte.
    #[test]
    fn modal_returns_its_body_and_stays_open() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let mut seen = None;
        for _ in 0..2 {
            pass(&ctx, |ui| {
                let out = modal(
                    ui.ctx(),
                    &t,
                    Id::unique("essai"),
                    400.0,
                    "Titre",
                    "Fermer",
                    |ui| {
                        ui.label("corps");
                        7
                    },
                    |ui| {
                        button(ui, &t, Kind::Primary, "Oui");
                        button(ui, &t, Kind::Link, "Annuler");
                    },
                );
                seen = Some((out.inner, out.closed));
            });
        }
        assert_eq!(seen, Some((7, false)));
    }

    /// Une image avec l'arbre d'accessibilité.
    fn tree(ctx: &egui::Context, events: Vec<egui::Event>, f: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, f);
        out.textures_delta.clear();
        out
    }

    fn node_rect(n: &egui::accesskit::Node) -> Rect {
        let b = n.bounds().unwrap_or_else(|| panic!("nœud sans rectangle"));
        Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
    }

    /// Une fenêtre modale est un dialogue nommé par son titre, et la fenêtre nue par son nom,
    /// pour tous les préréglages ; la croix finit à 24 du bord droit et à 16 du haut dans les
    /// calqués (contour compris), à 12 et 12 ailleurs.
    #[test]
    fn modal_is_a_named_dialog_with_the_cross_at_the_client_corner() {
        use egui::accesskit::Role;
        for p in Preset::ALL {
            let t = p.tokens().scaled();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            fonts::install_quiet(&ctx);
            t.apply(&ctx);
            let mut out = egui::FullOutput::default();
            let mut window = Rect::NOTHING;
            for _ in 0..3 {
                out = tree(&ctx, Vec::new(), |ui| {
                    window = modal(ui.ctx(), &t, Id::unique("modale-nommee"), 440.0, "Titre de la fenêtre", "Fermer la fenêtre", |ui| ui.label("corps"), |_| {}).rect;
                    pane(ui.ctx(), &t, Id::unique("fenetre-nue"), vec2(200.0, 100.0), "Fenêtre nue", |_, _| {});
                });
            }
            let nodes = &out.platform_output.accesskit_update.as_ref().unwrap_or_else(|| panic!("arbre")).nodes;
            let dialog = |name: &str| nodes.iter().any(|(_, n)| n.role() == Role::Dialog && n.label() == Some(name));
            assert!(dialog("Titre de la fenêtre"), "{} : fenêtre sans nom", p.key());
            assert!(dialog("Fenêtre nue"), "{} : fenêtre nue sans nom", p.key());
            assert_eq!(nodes.iter().filter(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Fenêtre nue")).count(), 1, "{} : un seul dialogue", p.key());
            let cross = nodes.iter().find(|(_, n)| n.role() == Role::Button && n.label() == Some("Fermer la fenêtre")).map(|(_, n)| node_rect(n)).unwrap_or_else(|| panic!("croix"));
            let edge = t.border().width;
            let (right, top) = (window.right() - cross.right(), cross.top() - window.top());
            let (want_right, want_top) = if t.calque() { (24.0, 16.0) } else { (t.spacing.card_pad / 2.0, t.spacing.card_pad / 2.0) };
            assert!((right - (want_right + edge)).abs() <= 1.0 && (top - (want_top + edge)).abs() <= 1.0, "{} : croix à {right} de la droite et {top} du haut", p.key());
        }
    }

    /// Cadre d'une fenêtre : le contour et l'ombre de `modal_frame` dans les calqués exacts.
    #[test]
    fn modal_window_uses_the_client_frame() {
        let t = Preset::Sombre.tokens().scaled();
        assert_eq!(t.modal_frame().stroke.color, t.edge_normal());
        assert_ne!(t.modal_frame().stroke.color, t.border().color);
        let r = Preset::Rouille.tokens().scaled();
        assert_eq!(r.modal_frame().stroke, r.border());
    }

    /// États du client des boutons : survol et appui pris sur le client dans les calqués (Sombre,
    /// Onyx, Clair), contour intérieur, texte lisible sur chaque aplat ; Rouille garde ses mélanges
    /// et ne trace aucun contour.
    #[test]
    fn button_states_follow_the_client() {
        let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            for (kind, hover, active) in [(Kind::Primary, 0x4452bb, 0x3a48a3), (Kind::Danger, 0xa9232e, 0x971d28), (Kind::Success, 0x006c37, 0x005f30)] {
                let s = states(&t, kind).unwrap_or_else(|| panic!("{} {kind:?}", p.key()));
                assert_eq!((s.hover, s.active), (rgb(hover), rgb(active)), "{} {kind:?}", p.key());
                for (what, fill) in [("survol", s.hover), ("appui", s.active)] {
                    assert!(contrast_ratio(t.colors.on_accent, fill) >= MIN_TEXT, "{} {kind:?} {what}", p.key());
                }
            }
            // Le secondaire s'éclaircit à l'appui plus qu'au survol (jamais l'inverse), avec son contour.
            let s = states(&t, Kind::Secondary).unwrap_or_else(|| panic!("secondaire"));
            let lum = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
            assert!(lum(s.active) > lum(s.hover) || t.is_light(), "{} : l'appui n'est pas plus marqué", p.key());
            assert_ne!(s.active, t.colors.button_bg, "{} : l'appui est l'aplat du repos", p.key());
            assert_eq!(s.edge.color, t.edge_muted(), "{}", p.key());
        }
        assert_eq!(Preset::Onyx.tokens().colors.button_text, rgb(0xdcdcdf));
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert!(states(&p.tokens(), Kind::Primary).is_none() && states(&p.tokens(), Kind::Secondary).is_none(), "{}", p.key());
        }
        assert!(states(&Preset::Sombre.tokens(), Kind::Link).is_none());

        // Rendu : le bouton plein des calqués trace un contour intérieur, Rouille aucun.
        let strokes = |p: Preset| {
            let t = p.tokens().scaled();
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            t.apply(&ctx);
            let mut out = egui::FullOutput::default();
            for _ in 0..2 {
                out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    button(ui, &t, Kind::Primary, "Enregistrer");
                });
                out.textures_delta.clear();
            }
            out.shapes.iter().filter(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke.width > 0.0 && r.stroke.color.a() > 0)).count()
        };
        assert_eq!(strokes(Preset::Sombre), 1);
        assert_eq!(strokes(Preset::Rouille), 0);
    }

    /// Boutons de 32 des calqués : marge de 12 et largeur minimale de 60 ; bouton moyen du pied :
    /// marge de 16 et largeur minimale de 100. Rouille garde ses marges et n'a pas de minimum.
    #[test]
    fn button_margins_and_min_widths_follow_the_client() {
        let measure = |p: Preset| {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let (mut ok, mut save, mut yes, mut text) = (0.0, 0.0, 0.0, 0.0);
            for _ in 0..3 {
                pass(&ctx, |ui| {
                    ok = button(ui, &t, Kind::Secondary, "Ok").rect.width();
                    save = button(ui, &t, Kind::Primary, "Enregistrer").rect.width();
                    text = ui.painter().layout_no_wrap("Enregistrer".to_owned(), fonts::medium_font(t.typography.button), Color32::WHITE).size().x;
                    ui.data_mut(|d| d.insert_temp(footer_mark(), true));
                    yes = button(ui, &t, Kind::Primary, "Oui").rect.width();
                    ui.data_mut(|d| d.remove::<bool>(footer_mark()));
                });
            }
            (ok, save, yes, text)
        };
        let (ok, save, yes, text) = measure(Preset::Sombre);
        assert!(ok >= 60.0, "« Ok » : {ok}");
        assert!(yes >= 100.0, "« Oui » au pied : {yes}");
        assert!((save - (text + 24.0)).abs() < 0.01, "« Enregistrer » : {save} pour un texte de {text}");
        let (ok, save, _, text) = measure(Preset::Rouille);
        let t = Preset::Rouille.tokens().scaled();
        assert!(ok < 60.0, "Rouille : « Ok » {ok}");
        assert!((save - (text + 2.0 * t.spacing.control_x)).abs() < 0.01);
    }

    /// Infobulle générique : boîte de 190 au plus (164 de texte) dans les calqués ; 190 de texte ailleurs.
    #[test]
    fn tooltip_box_stays_within_190_in_calque_presets() {
        let long = "Une infobulle qui dit beaucoup trop de choses pour une seule ligne de texte";
        for p in Preset::ALL {
            let t = p.tokens().scaled();
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            // Boîte réellement peinte par `tip_at` : son contour (intérieur) est le seul rectangle
            // vide à bord de la couleur de bordure du calque des infobulles.
            let mut boxed = None;
            for i in 0..8 {
                let mut raw = egui::RawInput { time: Some(f64::from(i) * 0.1), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))), ..Default::default() };
                if i > 0 {
                    raw.events.push(egui::Event::PointerMoved(pos2(100.0, 100.0)));
                }
                let mut out = ctx.run_ui(raw, |ui| {
                    let resp = ui.put(Rect::from_min_size(pos2(80.0, 80.0), vec2(40.0, 40.0)), egui::Label::new("x").sense(Sense::hover()));
                    tip_at(resp, &t, long, Side::Right);
                });
                out.textures_delta.clear();
                boxed = out.shapes.iter().rev().find_map(|s| match &s.shape {
                    Shape::Rect(r) if r.fill == Color32::TRANSPARENT && r.stroke.width > 0.0 && r.stroke.color == t.border().color => Some(r.rect.width()),
                    _ => None,
                });
            }
            let boxed = boxed.unwrap_or_else(|| panic!("{} : aucune infobulle peinte", p.key()));
            if t.calque() {
                assert_eq!(tip_text_width(&t), 164.0, "{}", p.key());
                // 164 de texte et 12 de marge de chaque côté (contour peint à l'intérieur) : 188.
                assert!(boxed <= 190.0 && boxed > 150.0, "{} : boîte de {boxed}", p.key());
            } else {
                assert_eq!(tip_text_width(&t), 190.0, "{}", p.key());
            }
        }
    }

    // --- Curseur du client ---

    const ZONE: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 100.0));

    /// Une image du curseur (valeur de 0 à 100) dans une fenêtre de 400 x 100 ; rend son
    /// rectangle, si la valeur a changé et les formes peintes.
    fn slider_frame(ctx: &egui::Context, t: &Tokens, value: &mut u8, events: Vec<egui::Event>) -> (Rect, bool, egui::FullOutput) {
        let (mut rect, mut changed) = (Rect::NOTHING, false);
        let raw = egui::RawInput { screen_rect: Some(ZONE), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            ui.spacing_mut().slider_width = 200.0;
            let r = slider(ui, t, value, 0..=100, 1.0, |v| format!("{v} %"));
            (rect, changed) = (r.rect, r.changed());
        });
        out.textures_delta.clear();
        (rect, changed, out)
    }

    fn slider_ctx(p: Preset) -> (egui::Context, Tokens) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        fonts::install_quiet(&ctx);
        let t = p.tokens().scaled();
        t.apply(&ctx);
        (ctx, t)
    }

    /// Identifiant du curseur (deux images pour que la mise en page se pose).
    fn slider_id(ctx: &egui::Context, t: &Tokens, value: &mut u8) -> Id {
        let mut id = Id::NULL;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(ZONE), ..Default::default() }, |ui| {
                id = slider(ui, t, value, 0..=100, 1.0, |v| v.to_string()).id;
            });
            out.textures_delta.clear();
        }
        id
    }

    fn press(pos: egui::Pos2, down: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: down, modifiers: egui::Modifiers::NONE }
    }

    /// Rail de 4 (rayon 2), partie remplie en accent opaque, poignée ronde blanche de 16 dans les
    /// quatre préréglages calqués ; les autres gardent le curseur d'egui.
    #[test]
    fn slider_draws_the_client_look_in_calque_presets() {
        for p in Preset::ALL {
            let (ctx, t) = slider_ctx(p);
            let mut v = 50u8;
            slider_frame(&ctx, &t, &mut v, vec![]);
            let (_, _, out) = slider_frame(&ctx, &t, &mut v, vec![]);
            let shapes: Vec<Shape> = out.shapes.iter().map(|s| s.shape.clone()).collect();
            let rails: Vec<_> = shapes.iter().filter_map(|s| if let Shape::Rect(r) = s { Some(r.clone()) } else { None }).filter(|r| r.rect.height() == 4.0).collect();
            let knobs: Vec<_> = shapes.iter().filter_map(|s| if let Shape::Circle(c) = s { Some(*c) } else { None }).filter(|c| c.fill == Color32::WHITE).collect();
            match t.slider_look() {
                Some(look) => {
                    assert_eq!(knobs.len(), 1, "{} : une poignée blanche", p.key());
                    // Poignée de 16 : rayon du disque plus demi-trait.
                    assert_eq!(knobs[0].radius + knobs[0].stroke.width / 2.0, 8.0, "{}", p.key());
                    assert!(rails.iter().any(|r| r.fill == look.rail && r.corner_radius.nw == 2), "{} : rail", p.key());
                    let fill = rails.iter().find(|r| r.fill == look.fill).unwrap_or_else(|| panic!("{} : rempli", p.key()));
                    assert_eq!(fill.fill.a(), 255, "{} : rempli opaque", p.key());
                }
                None => assert!(knobs.is_empty() && rails.is_empty(), "{} : curseur d'egui inchangé", p.key()),
            }
        }
    }

    /// En Clair, le rempli se distingue du rail d'au moins 2,7 : 1 (valeur relevée sur le client).
    #[test]
    fn slider_fill_is_visible_in_clair() {
        let look = Preset::Clair.tokens().slider_look().expect("calque");
        assert!(contrast_ratio(look.fill, look.rail) >= 2.69, "{}", contrast_ratio(look.fill, look.rail));
    }

    /// Un appui sur le rail, puis un glisser, règlent la valeur au point visé, bornée aux extrémités.
    #[test]
    fn slider_follows_the_pointer() {
        let (ctx, t) = slider_ctx(Preset::Sombre);
        let mut v = 0u8;
        slider_frame(&ctx, &t, &mut v, vec![]);
        let (rect, ..) = slider_frame(&ctx, &t, &mut v, vec![]);
        let at = |f: f32| pos2(rect.left() + 8.0 + (rect.width() - 16.0) * f, rect.center().y);
        slider_frame(&ctx, &t, &mut v, vec![egui::Event::PointerMoved(at(0.5)), press(at(0.5), true)]);
        assert_eq!(v, 50);
        let (_, changed, _) = slider_frame(&ctx, &t, &mut v, vec![egui::Event::PointerMoved(at(0.9))]);
        assert_eq!(v, 90);
        assert!(changed);
        slider_frame(&ctx, &t, &mut v, vec![egui::Event::PointerMoved(pos2(rect.right() + 80.0, rect.center().y))]);
        assert_eq!(v, 100);
        slider_frame(&ctx, &t, &mut v, vec![press(at(1.0), false)]);
        assert_eq!(v, 100);
    }

    /// Flèches, Début et Fin au clavier, avec le focus sur le curseur.
    #[test]
    fn slider_keyboard() {
        let (ctx, t) = slider_ctx(Preset::Sombre);
        let mut v = 50u8;
        let id = slider_id(&ctx, &t, &mut v);
        ctx.memory_mut(|m| m.request_focus(id));
        let key = |k: egui::Key| egui::Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        for (k, want) in [(egui::Key::ArrowRight, 51), (egui::Key::ArrowLeft, 50), (egui::Key::ArrowUp, 51), (egui::Key::ArrowDown, 50), (egui::Key::End, 100), (egui::Key::Home, 0)] {
            slider_frame(&ctx, &t, &mut v, vec![key(k)]);
            assert_eq!(v, want, "{k:?}");
        }
    }

    /// Contour de focus : jamais à la souris, un seul au clavier (celui de `a11y::focus_ring`,
    /// aux jetons `focus`).
    #[test]
    fn slider_focus_ring_only_on_keyboard_and_single() {
        let (ctx, t) = slider_ctx(Preset::Sombre);
        let mut v = 50u8;
        let (focus, width) = (t.colors.focus, t.shapes.focus);
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput { screen_rect: Some(ZONE), events, ..Default::default() };
            let mut rect = Rect::NOTHING;
            let mut out = ctx.run_ui(raw, |ui| {
                ui.spacing_mut().slider_width = 200.0;
                rect = slider(ui, &t, &mut v, 0..=100, 1.0, |v| v.to_string()).rect;
                super::super::a11y::focus_ring(ui.ctx(), &t);
            });
            out.textures_delta.clear();
            let rings = out.shapes.iter().filter(|s| match &s.shape {
                Shape::Rect(r) => r.stroke.color == focus && r.stroke.width == width,
                Shape::Circle(c) => c.fill == Color32::TRANSPARENT && c.stroke.width > 0.0,
                _ => false,
            }).count();
            (rect, rings)
        };
        frame(vec![]);
        let (rect, _) = frame(vec![]);
        let at = rect.center();
        frame(vec![egui::Event::PointerMoved(at), press(at, true)]);
        let (_, rings) = frame(vec![press(at, false)]);
        assert_eq!(rings, 0, "pas de contour après un clic");
        ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(Id::NULL)));
        let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: Some(egui::Key::Tab), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(vec![tab]);
        let (_, rings) = frame(vec![]);
        assert_eq!(rings, 1, "un seul contour au clavier");
    }

    /// Lecteur d'écran : rôle curseur, valeur et bornes ; plus, moins et valeur donnée agissent.
    #[test]
    fn slider_is_exposed_to_screen_readers() {
        use egui::accesskit::{Action, ActionData, ActionRequest, Role};
        let (ctx, t) = slider_ctx(Preset::Sombre);
        let mut v = 30u8;
        slider_frame(&ctx, &t, &mut v, vec![]);
        let (_, _, out) = slider_frame(&ctx, &t, &mut v, vec![]);
        let node = super::super::a11y::tests::nodes(&out).into_iter().find(|n| n.role() == Role::Slider).expect("curseur dans l'arbre");
        assert_eq!(node.numeric_value(), Some(30.0));
        assert_eq!((node.min_numeric_value(), node.max_numeric_value()), (Some(0.0), Some(100.0)));
        assert!(node.supports_action(Action::Increment) && node.supports_action(Action::Decrement) && node.supports_action(Action::SetValue));
        let id = slider_id(&ctx, &t, &mut v);
        let request = |action, data| egui::Event::AccessKitActionRequest(ActionRequest { action, target_tree: egui::accesskit::TreeId::ROOT, target_node: id.accesskit_id(), data });
        slider_frame(&ctx, &t, &mut v, vec![request(Action::Increment, None)]);
        assert_eq!(v, 31);
        slider_frame(&ctx, &t, &mut v, vec![request(Action::Decrement, None)]);
        assert_eq!(v, 30);
        slider_frame(&ctx, &t, &mut v, vec![request(Action::SetValue, Some(ActionData::NumericValue(77.0)))]);
        assert_eq!(v, 77);
    }
}
