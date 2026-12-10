//! Lignes de menu contextuel au gabarit du client (lot V1,
//! `docs/ecarts-visuels.md` § 2.16) : texte à gauche en graisse moyenne,
//! icône, case ou rond à droite, ligne survolée en aplat, action
//! destructrice en rouge. À poser dans un menu d'egui (`context_menu`,
//! `menu_button`) : son cadre (fond `menu_bg`, rayon, marge, ombre) vient du
//! thème, pour tous les menus, ceux qui posent encore de simples boutons compris.

use super::fonts;
use crate::theme::{icons, icons::Icon, Tokens};
use eframe::egui::{self, pos2, vec2, Color32, Rect, Response, Sense, Stroke, Ui, Vec2};

/// Largeur minimale d'un menu.
pub(crate) const MIN_WIDTH: f32 = 188.0;
/// Côté de l'icône, de la case ou du rond posés à droite d'une ligne.
const MARK: f32 = 18.0;

/// Ce qu'une ligne porte à droite de son texte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    None,
    Icon(Icon),
    /// Case à cocher.
    Check(bool),
    /// Choix unique.
    Radio(bool),
    /// Ouvre un sous-menu.
    Submenu,
    /// Flèche de durée des lignes de statut (lot L44) : 20 de côté, à 8 après le texte, encre discrète (valeurs
    /// relevées sur le client) ; la flèche de la carte reste [`Mark::Submenu`].
    Duration,
}

/// Côté de la flèche de durée.
const DURATION_MARK: f32 = 20.0;

/// Ce qu'une ligne de carte porte à gauche de son texte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Lead {
    None,
    Icon(Icon),
    /// Pastille de couleur (statut).
    Dot(Color32),
}

/// Ligne de menu d'une carte (carte de mon compte) ou de son sous-menu :
/// icône ou pastille à gauche, texte, description facultative dessous, marque
/// à droite.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line<'a> {
    pub lead: Lead,
    pub text: &'a str,
    /// Courte description, sous le texte.
    pub hint: Option<&'a str>,
    pub mark: Mark,
    /// Son sous-menu est ouvert : elle reste en aplat.
    pub open: bool,
    /// Posée sur le fond d'une carte (aplat de survol discret, texte de la
    /// carte) et non dans un menu (aplat d'accent).
    pub on_card: bool,
    /// Posée sur la carte d'un profil à thème : les couleurs de la carte d'avant (le fond est un
    /// dégradé choisi, que le gris du client ne suit pas).
    pub themed: bool,
}

impl<'a> Line<'a> {
    pub(crate) fn new(lead: Lead, text: &'a str) -> Self {
        Line { lead, text, hint: None, mark: Mark::None, open: false, on_card: false, themed: false }
    }
}

/// Couleurs d'une ligne de carte : fond (survolée), texte, description. Dans les préréglages calqués,
/// une ligne posée sur une carte est au repos en texte atténué et, survolée, sur le gris du client à
/// 12 % en texte fort (valeurs relevées sur le client) ; `themed` : carte d'un profil à thème, qui
/// garde les couleurs d'avant.
pub(crate) fn line_colors(t: &Tokens, hot: bool, on_card: bool, themed: bool) -> (Color32, Color32, Color32) {
    let client = t.calque() && !themed;
    match (on_card, hot) {
        (true, false) => (Color32::TRANSPARENT, if client { t.colors.muted } else { t.colors.text }, t.colors.muted),
        (true, true) => (if client { t.tint_subtle() } else { t.colors.row_hover }, t.colors.text_strong, t.colors.text),
        // Hors carte : texte fort et description à la teinte discrète du client dans les calqués (valeurs relevées).
        (false, false) => (Color32::TRANSPARENT, if t.menu_client_ink() { t.colors.text_strong } else { t.colors.text }, t.client_faint(t.colors.muted)),
        (false, true) => {
            let (fill, ink) = t.menu_hover();
            (fill, ink, ink)
        }
    }
}

/// Alloue `size` en laissant, dans les préréglages calqués, aucun écart vertical après : les lignes d'un menu se
/// touchent (le pas est la hauteur de la ligne). Ailleurs, l'écart d'egui reste. L'écart du `ui` est remis ensuite.
fn allocate_tight(ui: &mut Ui, t: &Tokens, size: Vec2, sense: Sense) -> (Rect, Response) {
    let before = ui.spacing().item_spacing.y;
    let gap = t.menu_row_gap(before);
    if gap == before {
        return ui.allocate_exact_size(size, sense);
    }
    ui.spacing_mut().item_spacing.y = gap;
    let out = ui.allocate_exact_size(size, sense);
    ui.spacing_mut().item_spacing.y = before;
    out
}

/// Hauteur d'une ligne de statut (pastille de tête, hors carte) dans les préréglages calqués : 8 de marge,
/// le plus grand de la case (20) et du texte (18) augmenté, avec description, de 2 et de 16 par ligne, puis 8
/// (36, 52, 68 pour 0, 1, 2 lignes ; valeurs relevées sur le client). `before` ailleurs.
pub(crate) fn status_row_height(t: &Tokens, hint_lines: usize, before: f32) -> f32 {
    if !t.calque() {
        return before;
    }
    let body = if hint_lines == 0 { 18.0 } else { 18.0 + 2.0 + 16.0 * hint_lines as f32 };
    16.0 + body.max(20.0)
}

/// Hauteur réelle d'une ligne de statut : les valeurs du client ([`status_row_height`]) servent de plancher,
/// mais le contenu n'est jamais rogné (texte de `text_h`, description de `hint_h` si `hint_lines > 0`), même
/// avec une typographie agrandie.
pub(crate) fn status_fit_height(t: &Tokens, hint_lines: usize, text_h: f32, hint_h: f32) -> f32 {
    let text_box = text_h.max(18.0);
    let body = text_box + if hint_lines == 0 { 0.0 } else { 2.0 + hint_h };
    status_row_height(t, hint_lines, 0.0).max((16.0 + body.max(20.0)).ceil())
}

/// Rayon de la pastille d'une ligne de statut : 5 dans les préréglages calqués (pastille de 10), la
/// pastille de mention ailleurs.
pub(crate) fn status_dot_radius(t: &Tokens) -> f32 {
    if t.calque() { 5.0 } else { t.shapes.mention_dot }
}

/// Ligne à icône de tête (voir [`Line`]) ; large de toute la place offerte.
/// Le texte trop long est coupé, la description passe à la ligne.
pub(crate) fn line(ui: &mut Ui, t: &Tokens, l: Line<'_>) -> Response {
    let pad = t.spacing.item_x;
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    // Ligne de statut des préréglages calqués : case de 20 (texte à 36 du bord), hauteur du client.
    let status = t.calque() && !l.on_card && matches!(l.lead, Lead::Dot(_));
    // Sur une carte, calqués : icône de 16 (texte à 32 du bord) et pastille de 12.
    let card16 = t.calque() && l.on_card;
    let lead_side = if status { t.menu_icon_side(MARK) } else if card16 { 16.0 } else { MARK };
    let lead_w = if l.lead == Lead::None { 0.0 } else { lead_side + pad };
    let mark_side = if l.mark == Mark::Duration { DURATION_MARK } else { MARK };
    let mark_w = if l.mark == Mark::None { 0.0 } else { mark_side + pad };
    let width = offered(ui).max(MIN_WIDTH);
    let room = (width - 2.0 * pad - lead_w - mark_w).max(1.0);
    let mut job = egui::text::LayoutJob::simple_singleline(l.text.to_owned(), fonts::medium_font(t.typography.button), Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let text = ui.painter().layout_job(job);
    let hint = l.hint.map(|h| ui.painter().layout(h.to_owned(), egui::FontId::proportional(t.typography.small), Color32::PLACEHOLDER, room));
    let hint_h = hint.as_ref().map_or(0.0, |g| g.size().y);
    let hint_lines = hint.as_ref().map_or(0, |g| g.rows.len());
    let height = if status { status_fit_height(t, hint_lines, text.size().y, hint_h) } else { row_height(t).max(text.size().y + hint_h + 2.0 * t.spacing.item_y).ceil() };
    let (rect, resp) = allocate_tight(ui, t, vec2(width, height), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), l.text));
    super::zones::enter_menu(ui, &resp);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hot = ui.is_enabled() && (resp.hovered() || resp.has_focus() || l.open);
    crate::sonde!(ui, "menu.carte", crate::ui::releve::sonde::carte(ui));
    crate::sonde!(ui, "menu.ligne", rect, survol = hot, ouvert = l.open);
    let (fill, ink, soft) = line_colors(t, hot, l.on_card, l.themed);
    let (ink, soft) = (ink.gamma_multiply(fade), soft.gamma_multiply(fade));
    let p = ui.painter();
    if hot {
        let k = super::motion::hover(ui.ctx(), resp.id, true);
        p.rect_filled(rect, if l.on_card { t.card_row_radius() } else { t.menu_row_radius() }, fill.gamma_multiply(k.max(0.35)));
    } else {
        super::motion::hover(ui.ctx(), resp.id, false);
    }
    // Icône et marque à la hauteur de la première ligne de texte.
    // Statut : texte dans sa boîte de 18, description 2 dessous (valeurs relevées sur le client).
    let (text_box, hint_gap) = if status { (text.size().y.max(18.0), 2.0) } else { (text.size().y, 0.0) };
    let top = rect.top() + (height - text_box - if hint.is_some() { hint_h + hint_gap } else { 0.0 }) / 2.0;
    let mid = top + text_box / 2.0;
    let slot = Rect::from_center_size(pos2(rect.left() + pad + lead_side / 2.0, mid), Vec2::splat(lead_side));
    match l.lead {
        Lead::None => {}
        Lead::Icon(icon) => icons::paint(icon, p, slot, ink),
        Lead::Dot(color) => {
            p.circle_filled(slot.center(), if status { status_dot_radius(t) } else if card16 { 6.0 } else { t.shapes.mention_dot }, color.gamma_multiply(fade));
        }
    }
    let x = rect.left() + pad + lead_w;
    let text_h = text.size().y;
    p.galley(pos2(x, top + (text_box - text_h) / 2.0), text, ink);
    if let Some(g) = hint {
        p.galley(pos2(x, top + text_box + hint_gap), g, soft);
    }
    let slot = Rect::from_center_size(pos2(rect.right() - pad - mark_side / 2.0, mid), Vec2::splat(mark_side));
    match l.mark {
        Mark::Icon(icon) => icons::paint(icon, p, slot, ink),
        Mark::Submenu => icons::paint(Icon::ChevronRight, p, slot.shrink(2.0), ink),
        // Encre discrète au repos, celle de la ligne survolée ensuite.
        Mark::Duration => icons::paint(Icon::ChevronRight, p, slot, if hot { ink } else { t.colors.muted.gamma_multiply(fade) }),
        _ => {}
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Ligne de texte seul, d'une hauteur imposée (`height`), pour un sous-menu de choix (durées d'un statut :
/// 34 de haut dans les préréglages calqués, valeur relevée sur le client). Même fond de survol et même
/// encre que [`line`] hors carte.
pub(crate) fn plain_row(ui: &mut Ui, t: &Tokens, text: &str, height: f32) -> Response {
    let pad = t.spacing.item_x;
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    let width = offered(ui);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), fonts::medium_font(t.typography.button), Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - 2.0 * pad).max(1.0));
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = allocate_tight(ui, t, vec2(width, height.max(galley.size().y + 2.0 * t.spacing.item_y).ceil()), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    super::zones::enter_menu(ui, &resp);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hot = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    let (fill, ink, _) = line_colors(t, hot, false, false);
    if hot {
        let k = super::motion::hover(ui.ctx(), resp.id, true);
        ui.painter().rect_filled(rect, t.menu_row_radius(), fill.gamma_multiply(k.max(0.35)));
    } else {
        super::motion::hover(ui.ctx(), resp.id, false);
    }
    ui.painter().galley(pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0), galley, ink.gamma_multiply(fade));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Hauteur d'une ligne : celle des contrôles du thème (32).
pub(crate) fn row_height(t: &Tokens) -> f32 {
    t.spacing.control_height.max((t.typography.button * 1.35).ceil() + 2.0 * t.spacing.item_y)
}

/// Ligne de menu ; `danger` : action destructrice. Le menu se ferme au clic
/// comme pour un bouton d'egui (sauf case et rond, qui restent ouverts : à
/// l'appelant d'appeler `ui.close()` s'il le veut).
pub(crate) fn item(ui: &mut Ui, t: &Tokens, text: &str, icon: Option<Icon>, danger: bool) -> Response {
    let resp = row(ui, t, text, icon.map_or(Mark::None, Mark::Icon), danger);
    if resp.clicked() {
        ui.close();
    }
    resp
}

/// Ligne sans fermeture : pour un menu qui n'est pas un menu d'egui (menu d'un
/// utilisateur, posé dans une zone flottante) et qui se ferme lui-même.
#[allow(dead_code)]
pub(crate) fn plain(ui: &mut Ui, t: &Tokens, text: &str, icon: Option<Icon>, danger: bool) -> Response {
    row(ui, t, text, icon.map_or(Mark::None, Mark::Icon), danger)
}

/// Ligne d'information non cliquable, en teinte atténuée du thème : l'atténuation d'une ligne
/// désactivée (`fade`) tombe sous 3:1 sur le fond du menu, celle-ci garde la lisibilité de `muted`.
pub(crate) fn note(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let pad = t.spacing.item_x;
    let galley = ui.painter().layout_no_wrap(text.to_owned(), fonts::medium_font(t.typography.button), t.colors.muted);
    let width = offered(ui).max(MIN_WIDTH).max(galley.size().x + 2.0 * pad);
    let (rect, resp) = allocate_tight(ui, t, vec2(width, t.menu_row_height(0.0, row_height(t))), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, false, text));
    if ui.is_rect_visible(rect) {
        ui.painter().galley(pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0), galley, t.colors.muted);
    }
    resp
}

/// Case à cocher dans un menu (à droite du texte) ; `true` si elle vient de changer.
pub(crate) fn check(ui: &mut Ui, t: &Tokens, text: &str, on: &mut bool) -> bool {
    let clicked = row(ui, t, text, Mark::Check(*on), false).clicked();
    if clicked {
        *on = !*on;
    }
    clicked
}

/// Choix unique dans un menu (rond à droite du texte).
pub(crate) fn radio(ui: &mut Ui, t: &Tokens, text: &str, on: bool) -> Response {
    row(ui, t, text, Mark::Radio(on), false)
}

/// Ligne qui ouvre un sous-menu (chevron à droite).
pub(crate) fn submenu(ui: &mut Ui, t: &Tokens, text: &str, add: impl FnOnce(&mut Ui)) {
    let resp = row(ui, t, text, Mark::Submenu, false);
    egui::containers::menu::SubMenu::default().show(ui, &resp, add);
}

/// Titre d'un menu : de qui ou de quoi il s'agit (la personne, la
/// conversation). Une liste peut bouger sous un menu ouvert : son titre dit
/// sur quoi portent ses lignes. Pas cliquable ; coupé s'il est trop long (il
/// n'élargit pas le menu) ; rien si `text` est vide.
pub(crate) fn title(ui: &mut Ui, t: &Tokens, text: &str) {
    if text.is_empty() {
        return;
    }
    let pad = t.spacing.item_x;
    let width = offered(ui).max(MIN_WIDTH);
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), title_font(t), Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - 2.0 * pad).max(1.0));
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = allocate_tight(ui, t, vec2(width, title_height(t, galley.size().y)), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    crate::sonde!(ui, "menu.titre", rect);
    if ui.is_rect_visible(rect) {
        ui.painter().galley(pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0), galley, title_color(t));
    }
}

/// Police d'un titre de menu : 14 en graisse moyenne dans les préréglages
/// calqués, le petit texte demi-gras ailleurs.
fn title_font(t: &Tokens) -> egui::FontId {
    if t.calque() { fonts::medium_font(t.typography.button) } else { fonts::demi_font(t.typography.small) }
}

/// Couleur d'un titre de menu : le texte atténué dans les préréglages calqués, le texte ailleurs.
fn title_color(t: &Tokens) -> Color32 {
    if t.calque() { t.colors.muted } else { t.colors.text }
}

/// Hauteur d'un titre de menu dont le texte fait `text` de haut : plus basse qu'une ligne.
fn title_height(t: &Tokens, text: f32) -> f32 {
    (text + 2.0 * t.spacing.item_y).ceil()
}

/// Filet entre deux groupes de lignes.
pub(crate) fn separator(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = allocate_tight(ui, t, vec2(offered(ui), 2.0 * separator_inset(t) + 1.0), Sense::hover());
    let y = rect.center().y.round();
    let side = t.menu_separator_side(separator_inset(t));
    crate::sonde!(ui, "menu.filet", Rect::from_center_size(pos2(rect.center().x, y), vec2(rect.width() - 2.0 * side, 1.0)));
    ui.painter().line_segment([pos2(rect.left() + side, y), pos2(rect.right() - side, y)], Stroke::new(1.0, t.menu_rule()));
}

/// Marge d'un séparateur, au-dessus et au-dessous : 8 dans les préréglages calqués, le pas
/// vertical ailleurs. Sur les côtés : `Tokens::menu_separator_side` (aucune dans les calqués :
/// les lignes sont déjà à 8 du cadre).
fn separator_inset(t: &Tokens) -> f32 {
    if t.calque() { t.spacing.item_x } else { t.spacing.item_y }
}

/// Largeur offerte à une ligne. À la passe de mesure d'un menu d'egui, la
/// largeur disponible est celle de l'écran : la prendre étirerait le menu ;
/// chaque ligne ne compte alors que pour son contenu.
fn offered(ui: &Ui) -> f32 {
    if ui.is_sizing_pass() { 0.0 } else { ui.available_width() }
}

/// Couleurs d'une ligne : fond (survolée), texte.
pub(crate) fn row_colors(t: &Tokens, hot: bool, danger: bool) -> (Color32, Color32) {
    match (hot, danger) {
        (false, false) => (Color32::TRANSPARENT, if t.menu_client_ink() { t.colors.text_strong } else { t.colors.muted }),
        (false, true) => (Color32::TRANSPARENT, t.colors.danger),
        (true, false) => t.menu_hover(),
        // Rouge à 8 % posé sur le fond du menu, texte qui reste rouge.
        (true, true) if t.menu_client_ink() => {
            let red = t.danger_fill();
            (Color32::from_rgba_unmultiplied(red.r(), red.g(), red.b(), 20), t.colors.danger)
        }
        (true, true) => (t.danger_fill(), t.colors.on_accent),
    }
}

/// Couleur de l'icône d'une ligne : `muted` au repos dans les préréglages calqués (le texte est plus clair qu'elle), celle du texte sinon.
pub(crate) fn row_icon(t: &Tokens, hot: bool, danger: bool) -> Color32 {
    let (_, ink) = row_colors(t, hot, danger);
    if t.menu_client_ink() && !hot && !danger { t.colors.muted } else { ink }
}

fn row(ui: &mut Ui, t: &Tokens, text: &str, mark: Mark, danger: bool) -> Response {
    let pad = t.spacing.item_x;
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), fonts::medium_font(t.typography.button), Color32::PLACEHOLDER);
    // Icône : 20 dans le client (18 ailleurs) ; cases et ronds gardent 18. Dans le client, l'icône passe devant le
    // texte (8 du bord, texte à 36) ; ailleurs elle reste à droite, comme les cases, les ronds et les chevrons.
    let icon_side = t.menu_icon_side(MARK);
    let mark_side = if matches!(mark, Mark::Icon(_)) { icon_side } else { MARK };
    let leads = t.menu_icon_leads() && matches!(mark, Mark::Icon(_));
    let (lead_w, mark_w) = if leads { (mark_side + pad, 0.0) } else { (0.0, if mark == Mark::None { 0.0 } else { mark_side + pad }) };
    let width = offered(ui).max(MIN_WIDTH).max(galley.size().x + 2.0 * pad + lead_w + mark_w);
    let (rect, resp) = allocate_tight(ui, t, vec2(width, t.menu_row_height(if matches!(mark, Mark::Icon(_)) { icon_side } else { 0.0 }, row_height(t))), Sense::click());
    let (role, selected) = match mark {
        Mark::Check(on) => (egui::Role::CheckBox, Some(on)),
        Mark::Radio(on) => (egui::Role::RadioButton, Some(on)),
        _ => (egui::Role::Button, None),
    };
    resp.widget_info(|| match selected {
        Some(on) => egui::WidgetInfo::selected(role, ui.is_enabled(), on, text),
        None => egui::WidgetInfo::labeled(role, ui.is_enabled(), text),
    });
    // Menu ouvert au clavier (touche Menu) : sa première ligne prend le clavier.
    super::zones::enter_menu(ui, &resp);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let hot = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    crate::sonde!(ui, "menu.carte", crate::ui::releve::sonde::carte(ui));
    crate::sonde!(ui, "menu.ligne", rect, survol = hot, danger = danger);
    let (fill, ink) = row_colors(t, hot, danger);
    let ink = ink.gamma_multiply(fade);
    let icon_ink = row_icon(t, hot, danger).gamma_multiply(fade);
    let p = ui.painter();
    if hot {
        // Le texte change tout de suite (il doit rester lisible), l'aplat arrive en fondu.
        let k = super::motion::hover(ui.ctx(), resp.id, true);
        p.rect_filled(rect, t.menu_row_radius(), fill.gamma_multiply(k.max(0.35)));
    } else {
        super::motion::hover(ui.ctx(), resp.id, false);
    }
    p.galley(pos2(rect.left() + pad + lead_w, rect.center().y - galley.size().y / 2.0), galley, ink);
    let slot_x = if leads { rect.left() + pad + mark_side / 2.0 } else { rect.right() - pad - mark_side / 2.0 };
    let slot = Rect::from_center_size(pos2(slot_x, rect.center().y), Vec2::splat(mark_side));
    match mark {
        Mark::None => {}
        Mark::Icon(icon) => icons::paint(icon, p, slot, icon_ink),
        Mark::Submenu | Mark::Duration => icons::paint(Icon::ChevronRight, p, slot.shrink(2.0), icon_ink),
        // Préréglages calqués : le dessin des cases et des radios des réglages, sur le fond du menu.
        Mark::Check(on) if t.calque() => super::choice::paint_check(p, t, slot, on, hot, t.colors.menu_bg),
        Mark::Radio(on) if t.calque() => super::choice::paint_radio(p, t, slot, on, hot, t.colors.menu_bg),
        Mark::Check(on) => {
            let r = (slot.width() * 0.22).round();
            if on {
                // Coché : aplat d'accent (blanc sur une ligne survolée en accent), coche du ton opposé.
                let (bg, fg) = if hot && fill == t.colors.accent { (t.colors.on_accent, t.colors.accent) } else { (t.colors.accent, t.colors.on_accent) };
                p.rect_filled(slot, r, bg.gamma_multiply(fade));
                icons::paint(Icon::Check, p, slot.shrink(3.0), fg);
            } else {
                p.rect_stroke(slot, r, Stroke::new(1.5, ink), egui::StrokeKind::Inside);
            }
        }
        Mark::Radio(on) => {
            p.circle_stroke(slot.center(), slot.width() / 2.0 - 1.0, Stroke::new(1.5, ink));
            if on {
                p.circle_filled(slot.center(), slot.width() / 2.0 - 4.5, ink);
            }
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// Menus construits depuis le début du fil d'essai (voir `lazy_context_menu`).
#[cfg(test)]
thread_local! {
    pub(crate) static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Menu du clic droit créé au clic : `Response::context_menu` construit une fenêtre flottante
/// et son style (une allocation) à chaque appel, menu ouvert ou non, soit un appel par ligne
/// d'une liste à chaque image. Ici rien n'est construit tant que le menu n'est pas ouvert,
/// par un clic droit à cet instant ou par un autre chemin (clavier, ouverture programmée :
/// `Popup::open_id`) ; ouvert, il est construit à chaque image et gère seul sa fermeture
/// (clic gauche sur la ligne, clic ailleurs, Échap).
pub(crate) fn lazy_context_menu(resp: &Response, add: impl FnOnce(&mut Ui)) -> Option<egui::InnerResponse<()>> {
    if !resp.secondary_clicked() && !egui::Popup::is_id_open(&resp.ctx, egui::Popup::default_response_id(resp)) {
        return None;
    }
    #[cfg(test)]
    BUILT.with(|c| c.set(c.get() + 1));
    resp.context_menu(add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, Preset, MIN_MUTED, MIN_TEXT};

    /// Couleur `fg` (translucide) posée sur `bg`.
    fn over(fg: Color32, bg: Color32) -> Color32 {
        let a = f32::from(fg.a()) / 255.0;
        let [r, g, b, _] = fg.to_srgba_unmultiplied();
        let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
        Color32::from_rgb(mix(r, bg.r()), mix(g, bg.g()), mix(b, bg.b()))
    }

    /// Texte d'une ligne lisible sur le fond des menus, au repos, survolée et en rouge.
    #[test]
    fn rows_are_readable_in_every_preset() {
        for p in Preset::ALL {
            let t = p.tokens();
            let bg = t.colors.menu_bg;
            for danger in [false, true] {
                let (_, ink) = row_colors(&t, false, danger);
                // Le rouge de danger est un texte court et gras : 3:1 suffit, comme sur les autres fonds sombres.
                let min = if danger { MIN_MUTED } else { MIN_TEXT };
                assert!(contrast_ratio(ink, bg) >= min, "{} danger={danger} : {:.2}", p.key(), contrast_ratio(ink, bg));
                let (fill, ink) = row_colors(&t, true, danger);
                // Fond translucide (le rouge à 8 %) : lu posé sur le fond du menu.
                let under = if fill.a() < 255 { over(fill, bg) } else { fill };
                assert!(contrast_ratio(ink, under) >= MIN_TEXT, "{} survol danger={danger} : {:.2}", p.key(), contrast_ratio(ink, under));
                let (rest, _) = (row_icon(&t, false, danger), ());
                assert!(contrast_ratio(rest, bg) >= MIN_MUTED, "{} icône danger={danger} : {:.2}", p.key(), contrast_ratio(rest, bg));
            }
        }
    }

    /// Préréglages calqués (Cendre compris) : texte des lignes au repos en `text_strong`,
    /// icône en `muted` ; ligne dangereuse survolée : fond rouge à 8 % (le rouge de
    /// l'aplat à l'opacité 20) et texte qui reste `danger`. Les non calqués gardent
    /// le gris, l'aplat plein et le texte blanc.
    #[test]
    fn exact_presets_use_strong_text_and_a_tinted_danger_row() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert!(t.menu_client_ink(), "{}", p.key());
            assert_eq!(row_colors(&t, false, false), (Color32::TRANSPARENT, t.colors.text_strong), "{}", p.key());
            assert_eq!(row_icon(&t, false, false), t.colors.muted, "{}", p.key());
            assert_eq!(row_icon(&t, false, true), t.colors.danger, "{}", p.key());
            let (fill, ink) = row_colors(&t, true, true);
            let red = t.danger_fill();
            assert_eq!((fill, ink), (Color32::from_rgba_unmultiplied(red.r(), red.g(), red.b(), 20), t.colors.danger), "{}", p.key());
            // Le texte hors survol et survolé ne change pas de couleur d'une ligne dangereuse.
            assert_eq!(row_colors(&t, false, true).1, ink, "{}", p.key());
        }
        assert_eq!(row_colors(&Preset::Sombre.tokens(), true, true).0, Color32::from_rgba_unmultiplied(0xd2, 0x2d, 0x39, 20));
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            assert!(!t.menu_client_ink(), "{}", p.key());
            assert_eq!(row_colors(&t, false, false), (Color32::TRANSPARENT, t.colors.muted), "{}", p.key());
            assert_eq!(row_icon(&t, false, false), t.colors.muted, "{}", p.key());
            assert_eq!(row_colors(&t, true, true), (t.danger_fill(), t.colors.on_accent), "{}", p.key());
        }
    }

    /// Ligne de statut des préréglages calqués : 36, 52, 68 selon 0, 1, 2 lignes de description, pastille de
    /// rayon 5 ; ailleurs, rien ne change.
    #[test]
    fn status_rows_follow_the_client_metrics() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!([0, 1, 2].map(|n| status_row_height(&t, n, 32.0)), [36.0, 52.0, 68.0], "{}", p.key());
            assert_eq!(status_dot_radius(&t), 5.0, "{}", p.key());
        }
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            assert_eq!([0, 1, 2].map(|n| status_row_height(&t, n, 32.0)), [32.0; 3], "{}", p.key());
            assert_eq!(status_dot_radius(&t), t.shapes.mention_dot, "{}", p.key());
        }
    }

    /// Une ligne de statut ne rogne jamais son contenu : avec un `small` agrandi, elle grandit avec sa description.
    #[test]
    fn status_row_grows_with_enlarged_text() {
        let mut t = Preset::Sombre.tokens();
        t.typography.small = 18.0;
        let (text_h, hint_h) = (22.0, 44.0);
        let h = status_fit_height(&t, 2, text_h, hint_h);
        assert!(h >= 16.0 + text_h + 2.0 + hint_h, "{h}");
        // Valeurs du client conservées avec les tailles par défaut.
        let d = Preset::Sombre.tokens();
        assert_eq!([0, 1, 2].map(|n| status_fit_height(&d, n, 16.0, 15.0 * n as f32)), [36.0, 52.0, 68.0]);
    }

    /// Hors carte : texte fort au repos dans les calqués ; description `#81828a` en Onyx, `muted` ailleurs.
    #[test]
    fn menu_lines_use_the_client_ink_and_faint_hint() {
        let onyx = Preset::Onyx.tokens();
        let (_, ink, soft) = line_colors(&onyx, false, false, false);
        assert_eq!((ink, soft), (onyx.colors.text_strong, Color32::from_rgb(0x81, 0x82, 0x8a)));
        let sombre = Preset::Sombre.tokens();
        let (_, ink, soft) = line_colors(&sombre, false, false, false);
        assert_eq!((ink, soft), (sombre.colors.text_strong, sombre.colors.muted));
        let rouille = Preset::Rouille.tokens();
        assert_eq!(line_colors(&rouille, false, false, false), (Color32::TRANSPARENT, rouille.colors.text, rouille.colors.muted));
        // Sur une carte, calqués : texte atténué au repos, gris du client à 12 % au survol ; sur un profil
        // à thème et hors calque, rien ne change.
        assert_eq!(line_colors(&onyx, false, true, false), (Color32::TRANSPARENT, onyx.colors.muted, onyx.colors.muted));
        assert_eq!(line_colors(&onyx, true, true, false), (onyx.tint_subtle(), onyx.colors.text_strong, onyx.colors.text));
        assert_eq!(line_colors(&onyx, false, true, true), (Color32::TRANSPARENT, onyx.colors.text, onyx.colors.muted));
        assert_eq!(line_colors(&onyx, true, true, true), (onyx.colors.row_hover, onyx.colors.text_strong, onyx.colors.text));
        assert_eq!(line_colors(&rouille, false, true, false), (Color32::TRANSPARENT, rouille.colors.text, rouille.colors.muted));
    }

    /// Séparateur : 8 de marge au-dessus et au-dessous dans les calqués (le pas vertical de chaque
    /// côté ailleurs ; les côtés : voir `separator_reaches_the_rows_in_calque_presets`) ; titre de groupe en 14, moyen.
    #[test]
    fn separator_and_group_title_follow_the_client() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let (sombre, rouille) = (Preset::Sombre.tokens().scaled(), Preset::Rouille.tokens().scaled());
        let (mut a, mut b) = (Vec2::ZERO, Vec2::ZERO);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            a = ui.allocate_ui(vec2(100.0, 200.0), |ui| separator(ui, &sombre)).response.rect.size();
            b = ui.allocate_ui(vec2(100.0, 200.0), |ui| separator(ui, &rouille)).response.rect.size();
        });
        out.textures_delta.clear();
        assert_eq!(a.y, 17.0);
        assert_eq!(b.y, 2.0 * rouille.spacing.item_y + 1.0);
        assert_eq!(separator_inset(&sombre), 8.0);
        assert_eq!(separator_inset(&rouille), rouille.spacing.item_y);
        assert_eq!(title_font(&sombre).size, 14.0);
        assert_eq!(title_font(&rouille).size, rouille.typography.small);
        assert_eq!(title_color(&sombre), sombre.colors.muted);
        assert_eq!(title_color(&rouille), rouille.colors.text);
    }

    /// Le filet d'un menu est peint avec `menu_rule` : le filet des zones dans Sombre et Onyx
    /// (valeur relevée sur le client), le séparateur ailleurs.
    #[test]
    fn separator_is_painted_with_the_menu_rule() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        for p in Preset::ALL {
            let t = p.tokens().scaled();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| separator(ui, &t));
            out.textures_delta.clear();
            let ink = out.shapes.iter().find_map(|s| if let egui::Shape::LineSegment { stroke, .. } = &s.shape { Some(stroke.color) } else { None });
            assert_eq!(ink, Some(t.menu_rule()), "{}", p.key());
            let want = if matches!(p, Preset::Sombre | Preset::Onyx) { t.colors.panel_border } else { t.colors.separator };
            assert_eq!(t.menu_rule(), want, "{}", p.key());
        }
    }

    /// Pose `top` (translucide) sur `bg`.
    fn composed(bg: Color32, top: Color32) -> Color32 {
        let a = f32::from(top.a()) / 255.0;
        let f = |b: u8, t: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        Color32::from_rgb(f(bg.r(), top.r()), f(bg.g(), top.g()), f(bg.b(), top.b()))
    }

    /// Ligne de carte : lisible au repos et survolée, sur l'encart que la carte pose vraiment (la surface
    /// la plus haute du client sur la carte, ou la teinte translucide) comme dans un sous-menu (`menu_bg`),
    /// description comprise ; le fond de survol, translucide, est composé sur l'encart avant le calcul.
    #[test]
    fn card_lines_are_readable_in_every_preset() {
        for p in Preset::ALL {
            let t = p.tokens();
            let tint = t.colors.text_strong.gamma_multiply(0.06);
            let block = composed(t.profile_fill(), if t.calque() { t.highest_fill(tint) } else { tint });
            for (on_card, ground) in [(true, block), (false, t.colors.menu_bg)] {
                let (_, ink, soft) = line_colors(&t, false, on_card, false);
                assert!(contrast_ratio(ink, ground) >= MIN_TEXT, "{} carte={on_card} : {:.2}", p.key(), contrast_ratio(ink, ground));
                assert!(contrast_ratio(soft, ground) >= MIN_MUTED, "{} carte={on_card} description : {:.2}", p.key(), contrast_ratio(soft, ground));
                let (fill, ink, soft) = line_colors(&t, true, on_card, false);
                let fill = composed(ground, fill);
                assert!(contrast_ratio(ink, fill) >= MIN_TEXT, "{} carte={on_card} survol : {:.2}", p.key(), contrast_ratio(ink, fill));
                assert!(contrast_ratio(soft, fill) >= MIN_TEXT, "{} carte={on_card} survol, description : {:.2}", p.key(), contrast_ratio(soft, fill));
            }
        }
    }

    /// Une ligne fait la hauteur des contrôles et au moins la largeur minimale ; la case bascule au clic.
    #[test]
    fn row_geometry_and_check() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let (mut size, mut plain, mut old) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
        let r = Preset::Rouille.tokens().scaled();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui(vec2(40.0, 200.0), |ui| size = row(ui, &t, "Copier le lien", Mark::Icon(Icon::Link), false).rect.size());
            ui.allocate_ui(vec2(40.0, 200.0), |ui| plain = row(ui, &t, "Copier le lien", Mark::None, false).rect.size());
            ui.allocate_ui(vec2(40.0, 200.0), |ui| old = row(ui, &r, "Copier le lien", Mark::Icon(Icon::Link), false).rect.size());
        });
        out.textures_delta.clear();
        // Préréglages calqués : 34 sans icône, 36 avec une icône de 20 (relevé sur le client) ; ailleurs, la hauteur d'avant.
        assert_eq!((size.y, plain.y, old.y), (36.0, 34.0, row_height(&r)));
        assert!(size.x >= MIN_WIDTH);
    }

    /// Dans les préréglages calqués, les lignes d'un menu se touchent (le pas est la hauteur de la ligne : 34, 36
    /// avec une icône de 20) et un filet laisse 8 + 1 + 8 d'une ligne à l'autre ; titre, cases, radios et lignes
    /// à icône ne se chevauchent pas. Ailleurs, l'écart vertical d'avant reste entre les lignes.
    #[test]
    fn menu_rows_touch_in_calque_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille, Preset::Aere] {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let mut rects = Vec::new();
            let (mut sep, mut gap, mut before_sep) = (0.0, 0.0, 0.0);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                gap = ui.spacing().item_spacing.y;
                ui.allocate_ui(vec2(220.0, 800.0), |ui| {
                    let top = ui.cursor().top();
                    title(ui, &t, "Alice");
                    let trailing = if t.calque() { 0.0 } else { gap };
                    rects.push(Rect::from_min_size(pos2(0.0, top), vec2(1.0, ui.cursor().top() - top - trailing)));
                    rects.push(row(ui, &t, "Icône", Mark::Icon(Icon::Link), false).rect);
                    rects.push(row(ui, &t, "Simple", Mark::None, false).rect);
                    rects.push(row(ui, &t, "Case", Mark::Check(true), false).rect);
                    rects.push(row(ui, &t, "Radio", Mark::Radio(false), false).rect);
                    before_sep = ui.cursor().top();
                    separator(ui, &t);
                    sep = ui.cursor().top() - before_sep;
                    rects.push(row(ui, &t, "Après le filet", Mark::Submenu, false).rect);
                });
            });
            out.textures_delta.clear();
            let calque = t.calque();
            let want_gap = if calque { 0.0 } else { gap };
            // Titre puis ligne à icône, puis lignes de suite : le pas est la hauteur plus l'écart voulu.
            for (i, pair) in rects.windows(2).enumerate().filter(|(i, _)| *i != 4) {
                assert!((pair[1].top() - pair[0].bottom() - want_gap).abs() < 0.01, "{} paire {i} : {:?} {:?}", p.key(), pair[0], pair[1]);
            }
            // Hauteurs : 36 avec une icône de 20, 34 sans, ailleurs celle d'avant.
            if calque {
                assert_eq!([rects[1].height(), rects[2].height(), rects[3].height(), rects[4].height()], [36.0, 34.0, 34.0, 34.0], "{}", p.key());
                // Filet : 8 + 1 + 8 d'une ligne à l'autre.
                assert!((rects[5].top() - rects[4].bottom() - 17.0).abs() < 0.01, "{} filet", p.key());
                assert!((sep - 17.0).abs() < 0.01, "{} filet seul : {sep}", p.key());
            } else {
                let inset = t.spacing.item_y;
                assert!((rects[5].top() - rects[4].bottom() - (gap + 2.0 * inset + 1.0 + gap)).abs() < 0.01, "{} filet : {:?} {:?}", p.key(), rects[4], rects[5]);
            }
        }
    }

    /// Dans les préréglages calqués, la case et le bouton radio d'un menu prennent le dessin des
    /// réglages (aplat d'accent et coche, ou disque d'accent et point) ; ailleurs, celui d'avant.
    #[test]
    fn menu_marks_use_the_shared_box_look() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille] {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                row(ui, &t, "Case", Mark::Check(true), false);
                row(ui, &t, "Radio", Mark::Radio(true), false);
            });
            out.textures_delta.clear();
            let shapes: Vec<_> = out.shapes.iter().map(|s| s.shape.clone()).collect();
            let boxes = shapes.iter().filter(|s| matches!(s, egui::Shape::Rect(r) if r.rect.size() == Vec2::splat(20.0) && r.fill == t.colors.accent)).count();
            let discs = shapes.iter().filter(|s| matches!(s, egui::Shape::Circle(c) if c.radius >= 9.0 && c.fill == t.colors.accent)).count();
            let dots = shapes.iter().filter(|s| matches!(s, egui::Shape::Circle(c) if c.radius < 9.0 && c.fill == t.colors.on_accent)).count();
            if t.calque() {
                assert_eq!((boxes, discs, dots), (1, 1, 1), "{}", p.key());
            } else {
                assert_eq!((boxes, discs, dots), (0, 0, 0), "{}", p.key());
            }
        }
    }

    /// Un titre de menu est plus bas qu'une ligne, n'élargit pas le menu
    /// (un nom très long est coupé) et ne prend pas de place s'il est vide.
    #[test]
    fn a_title_is_low_and_never_widens_the_menu() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        let t = Preset::Sombre.tokens().scaled();
        t.apply(&ctx);
        let (mut short, mut long, mut empty) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
        let sized = |ui: &mut Ui, text: &str| ui.allocate_ui(vec2(40.0, 200.0), |ui| title(ui, &t, text)).response.rect.size();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            short = sized(ui, "Alice");
            long = sized(ui, &"Un nom de groupe interminable ".repeat(12));
            empty = sized(ui, "");
        });
        out.textures_delta.clear();
        assert!(short.y > 0.0 && short.y < row_height(&t), "{short:?}");
        assert_eq!(long, short, "le nom long est coupé");
        assert_eq!(empty.y, 0.0);
    }

    /// Texte et icône d'une ligne à icône : dans les préréglages calqués, l'icône de 20 est à 8 du bord et le texte à
    /// 36 ; une ligne sans icône garde son texte à 8 ; un chevron reste à droite. Ailleurs, l'icône reste à droite et
    /// le texte à 8.
    #[test]
    fn menu_icon_leads_the_row_in_calque_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille, Preset::Aere] {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let mut rects = Vec::new();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.allocate_ui(vec2(260.0, 800.0), |ui| {
                    rects.push(row(ui, &t, "Avec icône", Mark::Icon(Icon::Link), false).rect);
                    rects.push(row(ui, &t, "Sans icône", Mark::None, false).rect);
                    rects.push(row(ui, &t, "Chevron", Mark::Submenu, false).rect);
                });
            });
            out.textures_delta.clear();
            let (mut texts, mut meshes) = (Vec::new(), Vec::new());
            for s in &out.shapes {
                match &s.shape {
                    egui::Shape::Text(text) => texts.push(text.pos),
                    egui::Shape::Mesh(m) => meshes.push(m.calc_bounds()),
                    _ => {}
                }
            }
            // Un texte par ligne, de haut en bas.
            assert_eq!(texts.len(), 3, "{} : {texts:?}", p.key());
            let text_x = |i: usize| texts[i].x - rects[i].left();
            let icon = meshes.iter().find(|m| m.center().y > rects[0].top() && m.center().y < rects[0].bottom()).expect("l'icône de la première ligne");
            if t.calque() {
                assert_eq!([text_x(0), text_x(1), text_x(2)], [36.0, 8.0, 8.0], "{}", p.key());
                assert!(icon.left() - rects[0].left() < 12.0 && icon.width() <= 21.0, "{} icône : {icon:?}", p.key());
            } else {
                assert_eq!([text_x(0), text_x(1), text_x(2)], [t.spacing.item_x; 3], "{}", p.key());
                assert!(rects[0].right() - icon.right() < 12.0, "{} icône à droite : {icon:?}", p.key());
            }
        }
    }

    /// Une icône à gauche ne rend pas la ligne plus étroite que son texte : la largeur naturelle d'une ligne à icône
    /// est celle d'avant (le texte, l'icône et leurs deux marges), sans coupure.
    #[test]
    fn a_leading_icon_keeps_the_natural_width() {
        let ctx = egui::Context::default();
        fonts::install_quiet(&ctx);
        for p in [Preset::Onyx, Preset::Rouille] {
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let (mut icon, mut plain) = (Vec2::ZERO, Vec2::ZERO);
            let text = "Un libellé de menu assez long pour dépasser la largeur minimale du menu";
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                icon = ui.allocate_ui(vec2(40.0, 200.0), |ui| row(ui, &t, text, Mark::Icon(Icon::Link), false)).inner.rect.size();
                plain = ui.allocate_ui(vec2(40.0, 200.0), |ui| row(ui, &t, text, Mark::None, false)).inner.rect.size();
            });
            out.textures_delta.clear();
            let side = t.menu_icon_side(MARK);
            assert!((icon.x - (plain.x + side + t.spacing.item_x)).abs() < 0.01, "{} : {icon:?} {plain:?}", p.key());
        }
    }

    /// Filet d'un menu : dans les préréglages calqués, il va d'un bord de ligne à l'autre (les lignes sont déjà à 8
    /// du cadre) ; ailleurs, il garde le retrait d'avant.
    #[test]
    fn separator_reaches_the_rows_in_calque_presets() {
        for p in [Preset::Sombre, Preset::Onyx, Preset::Rouille] {
            let ctx = egui::Context::default();
            fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            let mut rect = Rect::NOTHING;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                rect = ui.allocate_ui(vec2(200.0, 100.0), |ui| separator(ui, &t)).response.rect;
            });
            out.textures_delta.clear();
            let lines: Vec<_> = out.shapes.iter().filter_map(|s| if let egui::Shape::LineSegment { points, .. } = &s.shape { Some(*points) } else { None }).collect();
            assert_eq!(lines.len(), 1, "{}", p.key());
            let side = if t.calque() { 0.0 } else { t.spacing.item_y };
            assert_eq!((lines[0][0].x - rect.left(), rect.right() - lines[0][1].x), (side, side), "{}", p.key());
        }
    }
}
