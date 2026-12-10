//! Gabarit plein écran des fenêtres de réglages (utilisateur, serveur,
//! salon) : colonne des catégories à gauche, alignée contre la page ; page
//! centrée, de largeur bornée ; bouton rond de fermeture à sa droite
//! (`docs/design.md`, « Paramètres »). Les composants des pages (ligne de
//! réglage, interrupteur, section) sont ici aussi, pour que toutes les pages
//! se ressemblent.

use crate::i18n::{table::s::t as st, Lang};
use crate::theme::{icons, icons::Icon, Tokens, CLIENT_SETTINGS as CS};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, Stroke};

/// Largeur de la colonne des catégories.
pub(in crate::ui) const NAV_WIDTH: f32 = 218.0;
/// Colonne des paramètres utilisateur : plus large (une icône devant chaque
/// entrée, des sous-entrées indentées).
pub(in crate::ui) const USER_NAV_WIDTH: f32 = 264.0;
/// Colonne des paramètres utilisateur dans les préréglages calqués (valeur relevée sur le client).
const USER_NAV_WIDTH_CLIENT: f32 = 220.0;
/// Largeur maximale d'une page.
const PAGE_WIDTH: f32 = 660.0;
/// Largeur maximale d'une page dans les préréglages calqués (valeur relevée sur le client).
const PAGE_WIDTH_CLIENT: f32 = 696.0;

/// Largeur de la colonne des paramètres utilisateur : 220 dans les calqués, 264 ailleurs.
pub(in crate::ui) fn user_nav_width(t: &Tokens) -> f32 {
    if t.calque() { USER_NAV_WIDTH_CLIENT } else { USER_NAV_WIDTH }
}

/// Largeur maximale d'une page : 696 dans les calqués, 660 ailleurs.
pub(in crate::ui) fn page_width(t: &Tokens) -> f32 {
    if t.calque() { PAGE_WIDTH_CLIENT } else { PAGE_WIDTH }
}
/// Marge autour de la page, et au-dessus des deux colonnes.
const GUTTER: f32 = 40.0;
const TOP: f32 = 56.0;
/// Côté du bouton de fermeture.
const CLOSE: f32 = 36.0;
/// Écart entre la page et le bouton de fermeture.
const CLOSE_GAP: f32 = 40.0;
/// Rangée de réglage des calqués : marge en haut et en bas, écart entre le texte et le contrôle,
/// hauteur minimale, largeur maximale de la description (valeurs relevées sur le client).
const ROW_PAD: f32 = 8.0;
const ROW_GAP: f32 = 24.0;
const ROW_MIN_HEIGHT: f32 = 48.0;
const DETAIL_MAX_WIDTH: f32 = 572.0;
/// Hauteur de la boîte du titre d'une section dans les calqués.
const SECTION_TITLE_BOX: f32 = 32.0;
/// Interrupteur : largeur, hauteur.
const SWITCH: egui::Vec2 = egui::vec2(48.0, 24.0);

/// Durée du tremblement de la barre d'enregistrement (secondes).
pub(in crate::ui) const SHAKE: f64 = 0.4;

/// Décalage de la barre d'enregistrement pendant son tremblement (`shake` : l'instant du refus).
pub(in crate::ui) fn shake_offset(shake: Option<f64>, now: f64) -> Option<f32> {
    let k = ((now - shake?) / SHAKE) as f32;
    (0.0..1.0).contains(&k).then(|| (k * std::f32::consts::TAU * 3.0).sin() * 10.0 * (1.0 - k))
}

/// Refus de fermer ou de quitter une page qui porte un brouillon : la barre
/// « modifications non enregistrées » rougit et tremble.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::ui) struct Guard {
    pub warned: bool,
    /// La barre est à amener en vue (elle peut être au bas d'une longue page) : levé par celui qui la dessine.
    /// Les barres de « Modifier le salon » (panneau bas toujours visible) ne le consomment pas : il y reste levé jusqu'à `clear()`, sans effet.
    pub reveal: bool,
    shake: Option<f64>,
}

impl Guard {
    /// Garde sans tremblement, pour qui gère le sien (l'éditeur de profil) : `warned` rougit la barre.
    pub fn flagged(warned: bool) -> Guard {
        Guard { warned, ..Guard::default() }
    }

    /// Un brouillon a retenu la fenêtre : la barre tremble.
    pub fn refuse(&mut self, ctx: &egui::Context) {
        self.warned = true;
        self.reveal = true;
        self.shake = Some(ctx.input(|i| i.time));
        ctx.request_repaint();
    }

    /// Le brouillon est enregistré ou remis à zéro.
    pub fn clear(&mut self) {
        *self = Guard::default();
    }

    /// Décalage de la barre à cet instant ; une image est redemandée tant que la barre tremble.
    pub fn offset(&self, ctx: &egui::Context) -> f32 {
        let shift = shake_offset(self.shake, ctx.input(|i| i.time));
        if shift.is_some() {
            ctx.request_repaint();
        }
        shift.unwrap_or(0.0)
    }

    /// Encre du texte de la barre : rouge tant que la fermeture a été refusée.
    pub fn ink(&self, t: &Tokens) -> Color32 {
        if self.warned { t.colors.danger } else { t.colors.text_strong }
    }

    /// Marge extérieure qui décale la barre de `shift` (positif : vers la droite).
    pub fn margin(shift: f32) -> egui::Margin {
        egui::Margin { left: shift.max(0.0).round() as i8, right: (-shift).max(0.0).round() as i8, ..Default::default() }
    }
}

/// Hauteur de la barre flottante des modifications non enregistrées : le plancher, que le texte sur
/// plusieurs lignes (avertissement de perte d'accès, fenêtre étroite) fait grandir.
const NOTICE_H: f32 = 52.0;
/// Marge de la barre : à gauche, à droite et en bas de la zone visible de la page (valeur relevée sur le client).
const NOTICE_GAP: f32 = 20.0;
/// Largeur de la zone qui porte la barre, marges comprises (valeur relevée sur le client).
const NOTICE_MAX: f32 = 740.0;

/// Place que la page réserve sous son dernier réglage tant que la barre de hauteur `h` est montrée : sa hauteur et sa marge.
pub(in crate::ui) fn notice_reserve(h: f32) -> f32 {
    h + NOTICE_GAP
}

/// Zone visible de la page, vue du contenu d'une zone de défilement : la largeur de la page (celle du
/// contenu, que l'appelant a bornée) et la hauteur visible (le défilement vertical ne borne pas la
/// largeur du clip, qui reste celle de la fenêtre).
pub(in crate::ui) fn notice_view(ui: &egui::Ui) -> Rect {
    Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.clip_rect().y_range())
}

/// Largeur de la barre dans la zone visible `view` : 740 au plus (la zone), 20 de marge de chaque côté.
fn notice_width(view: Rect) -> f32 {
    (view.width().min(NOTICE_MAX) - 2.0 * NOTICE_GAP).max(1.0).min(view.width())
}

/// Rectangle de la barre, de hauteur `h` (au moins `NOTICE_H`, au plus la zone), dans la zone visible
/// `view` de la page : posé en bas, 20 de marge de chaque côté et sous elle.
pub(in crate::ui) fn notice_rect(view: Rect, h: f32) -> Rect {
    let w = notice_width(view);
    let h = h.max(NOTICE_H).min(view.height());
    let gap = NOTICE_GAP.min(view.height() - h);
    Rect::from_min_size(egui::pos2(view.center().x - w / 2.0, view.bottom() - gap - h), egui::vec2(w, h))
}

/// Contenu de la barre « modifications non enregistrées » : le texte et les deux boutons sont
/// communs à toutes les pages ; l'appelant ne donne que ce qui change.
pub(in crate::ui) struct Notice<'a> {
    pub lang: Lang,
    /// Texte et encre à la place de l'avertissement commun (perte d'accès, refus, envoi en cours) ;
    /// `None` : l'avertissement commun, rouge après une fermeture refusée.
    pub message: Option<(&'a str, Color32)>,
    /// Libellé de « Enregistrer » à la place du commun (« Enregistrement… », « Enregistrer quand même »).
    pub save: Option<&'a str>,
    /// Envoi en cours : boutons éteints, roue d'attente.
    pub busy: bool,
    /// « Enregistrer » est permis (nom valide, brouillon complet).
    pub can_save: bool,
    /// « Réinitialiser » est permis.
    pub can_reset: bool,
    pub guard: Guard,
}

impl Notice<'_> {
    fn text(&self, t: &Tokens) -> (&str, Color32) {
        self.message.unwrap_or_else(|| (st::NOTICE_TEXT.get(self.lang), self.guard.ink(t)))
    }
    fn save_label(&self) -> &str {
        self.save.unwrap_or_else(|| st::NOTICE_SAVE.get(self.lang))
    }
}

/// Texte de la barre : demi-gras.
fn notice_text(text: &str, ink: Color32) -> RichText {
    RichText::new(text).family(crate::ui::fonts::demi()).color(ink)
}

/// Place du texte à côté des boutons en dessous de laquelle ils passent sous lui.
const NOTICE_TEXT_MIN: f32 = 200.0;

/// Largeur des boutons de la barre (et de la roue), écarts compris.
fn notice_taken(ui: &egui::Ui, t: &Tokens, n: &Notice) -> f32 {
    use crate::ui::widgets::{button_width, Kind};
    let gap = t.spacing.item_x;
    let mut taken = button_width(ui, t, Kind::Success, n.save_label()) + gap + button_width(ui, t, Kind::Link, st::NOTICE_RESET.get(n.lang)) + gap;
    if n.busy {
        taken += ui.spacing().interact_size.y + gap;
    }
    taken
}

/// Plus petite largeur de barre qui contient ses boutons sur une rangée (marges comprises) : en deçà,
/// ils sortiraient de la barre même passés sous le texte. Pour qui place lui-même la barre.
pub(in crate::ui) fn notice_min_width(ui: &egui::Ui, t: &Tokens, n: &Notice) -> f32 {
    notice_taken(ui, t, n) + 4.0 * t.spacing.item_x + 2.0
}

/// Mise en page de la barre de largeur `width` : sa hauteur (52 au moins) et si les boutons passent sous
/// le texte. Le texte est mesuré dans ce qui reste après les boutons (et la roue) ; trop étroit
/// (`NOTICE_TEXT_MIN`), il prend toute la largeur et les boutons font une rangée dessous.
pub(in crate::ui) fn notice_layout(ui: &egui::Ui, t: &Tokens, n: &Notice, width: f32) -> (f32, bool) {
    use crate::ui::widgets::button_height;
    let gap = t.spacing.item_x;
    let taken = notice_taken(ui, t, n);
    let inner = width - 4.0 * gap - 2.0;
    let stacked = inner - taken < NOTICE_TEXT_MIN;
    let avail = if stacked { inner } else { inner - taken }.max(60.0);
    let (text, ink) = n.text(t);
    let galley = egui::WidgetText::from(notice_text(text, ink)).into_galley(ui, Some(egui::TextWrapMode::Wrap), avail, egui::TextStyle::Body);
    let rows = if stacked { galley.size().y + t.spacing.item_y + button_height(t).max(ui.spacing().interact_size.y) } else { galley.size().y };
    ((rows + 2.0 * t.spacing.item_y).ceil().max(NOTICE_H), stacked)
}

/// Dessine la barre dans `rect` : fond, ombre, filet (rouge sur refus), « Enregistrer », « Réinitialiser »,
/// roue d'attente et texte (`stacked` : les boutons sous le texte, à droite). Elle prend les clics et les
/// glissements : rien ne passe au réglage qu'elle recouvre. Renvoie (réinitialiser, enregistrer).
pub(in crate::ui) fn paint_notice(ui: &mut egui::Ui, t: &Tokens, rect: Rect, n: &Notice, stacked: bool) -> (bool, bool) {
    use crate::ui::widgets::{button, Kind};
    let c = &t.colors;
    ui.interact(rect, ui.scope_id().with("barre_non_enregistre"), Sense::click_and_drag());
    let edge = if n.guard.warned { c.danger } else { t.hairline(true) };
    let p = ui.painter();
    p.add(t.shadow(crate::theme::Elevation::Window).as_shape(rect, t.r_embed()));
    p.rect(rect, t.r_embed(), c.bg0, Stroke::new(t.shapes.border.max(1.0), edge), egui::StrokeKind::Inside);
    let inner = rect.shrink2(egui::vec2(t.spacing.item_x * 2.0, t.spacing.item_y));
    let (text, ink) = n.text(t);
    // Les boutons de droite à gauche : « Enregistrer », « Réinitialiser », la roue.
    let buttons = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = t.spacing.item_x;
        let save = ui.add_enabled_ui(n.can_save && !n.busy, |ui| button(ui, t, Kind::Success, n.save_label())).inner.clicked();
        let reset = ui.add_enabled_ui(n.can_reset && !n.busy, |ui| button(ui, t, Kind::Link, st::NOTICE_RESET.get(n.lang))).inner.clicked();
        if n.busy {
            crate::ui::spinner::spinner(ui);
        }
        (reset, save)
    };
    if stacked {
        let mut col = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
        col.add(egui::Label::new(notice_text(text, ink)).wrap());
        col.add_space(t.spacing.item_y);
        return col.with_layout(Layout::right_to_left(Align::Center), buttons).inner;
    }
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)));
    let out = buttons(&mut bar);
    bar.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Label::new(notice_text(text, ink)).wrap());
    });
    out
}

/// Barre commune des modifications non enregistrées (salon, serveur, rôle, profil) : un bandeau
/// flottant au bas de la zone visible `view` de la page, dessiné après le contenu, par-dessus. Sa hauteur
/// suit le texte (52 au moins). Rouge et tremblante après une fermeture refusée. Réserve sous le contenu
/// de quoi ne pas masquer le dernier réglage. Renvoie (réinitialiser, enregistrer).
pub(in crate::ui) fn unsaved_notice(ui: &mut egui::Ui, t: &Tokens, view: Rect, n: &Notice) -> (bool, bool) {
    let shift = n.guard.offset(ui.ctx());
    let (h, stacked) = notice_layout(ui, t, n, notice_width(view));
    let rect = notice_rect(view, h).translate(egui::vec2(shift, 0.0));
    let out = paint_notice(ui, t, rect, n, stacked);
    ui.add_space(notice_reserve(h));
    out
}

/// Zones du gabarit, dans la fenêtre.
pub(in crate::ui) struct Shell {
    /// Fond sombre de gauche, jusqu'au bord de la fenêtre.
    pub left: Rect,
    pub nav: Rect,
    pub page: Rect,
    pub close: Rect,
}

/// Assez de place pour deux colonnes (sinon : la liste des pages ou la page).
pub(in crate::ui) fn wide(ctx: &egui::Context) -> bool {
    wide_for(ctx, NAV_WIDTH)
}

/// [`wide`], pour une colonne de largeur `nav`.
pub(in crate::ui) fn wide_for(ctx: &egui::Context, nav: f32) -> bool {
    !crate::ui::mobile::is_active(ctx) && ctx.content_rect().width() >= NAV_WIDTH + nav + 2.0 * GUTTER + CLOSE + CLOSE_GAP - GUTTER / 2.0
}

/// Découpe `full` : la colonne et la page sont centrées ensemble.
pub(in crate::ui) fn layout(full: Rect, t: &Tokens) -> Shell {
    layout_for(full, NAV_WIDTH, t)
}

/// [`layout`], pour une colonne de largeur `nav_width`.
pub(in crate::ui) fn layout_for(full: Rect, nav_width: f32, t: &Tokens) -> Shell {
    let close_col = CLOSE + CLOSE_GAP;
    let page_w = (full.width() - nav_width - 2.0 * GUTTER - close_col).clamp(1.0, page_width(t));
    let side = ((full.width() - nav_width - 2.0 * GUTTER - page_w - close_col) / 2.0).max(0.0).floor();
    let nav_left = full.left() + side + GUTTER / 2.0;
    let nav_right = full.left() + side + nav_width + GUTTER / 2.0;
    let left = Rect::from_min_max(full.min, egui::pos2(nav_right + GUTTER / 4.0, full.bottom()));
    let nav = Rect::from_min_max(egui::pos2(nav_left, full.top() + TOP), egui::pos2(nav_right, full.bottom() - GUTTER / 2.0));
    let page_left = left.right() + GUTTER;
    let page = Rect::from_min_max(egui::pos2(page_left, full.top() + TOP), egui::pos2(page_left + page_w, full.bottom()));
    let close = Rect::from_min_size(egui::pos2(page.right() + CLOSE_GAP, full.top() + TOP), egui::Vec2::splat(CLOSE));
    Shell { left, nav, page, close }
}

/// Fond de la page : celui du panneau dans les préréglages calqués (quand le jeton est posé), le fond principal ailleurs.
pub(in crate::ui) fn page_fill(t: &Tokens) -> Color32 {
    if t.calque() && t.colors.panel_bg.a() > 0 { t.colors.panel_bg } else { t.colors.bg2 }
}

/// Fonds du gabarit : la page est sur le fond principal, la colonne sur celui des listes.
pub(in crate::ui) fn backdrop(ui: &egui::Ui, t: &Tokens, full: Rect, s: &Shell) {
    ui.painter().rect_filled(full, 0.0, page_fill(t));
    ui.painter().rect_filled(s.left, 0.0, t.colors.bg1);
    // Préréglages calqués : filet d'un point au bord droit de la colonne (valeur relevée sur le client).
    if t.calque() {
        let edge = Rect::from_min_max(egui::pos2(s.left.right() - 1.0, s.left.top()), s.left.max);
        ui.painter().rect_filled(edge, 0.0, t.edge_muted());
    }
}

/// Bouton rond « X », le nom de la touche dessous ; `true` s'il est cliqué.
pub(in crate::ui) fn close_button(ui: &mut egui::Ui, t: &Tokens, lang: Lang, rect: Rect) -> bool {
    let tip = crate::i18n::t::CLOSE_TIP.get(lang);
    let resp = ui.interact(rect, ui.scope_id().with("fermer_reglages"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = resp.hovered() || resp.has_focus();
    let color = if hot { t.colors.text_strong } else { t.colors.muted };
    let p = ui.painter();
    // Préréglages calqués : disque gris translucide au survol puis à l'appui, dessin enfoncé de 1,
    // nom de la touche à 6 et de la couleur du trait (valeurs relevées sur le client).
    let calque = t.calque();
    let down = calque && resp.is_pointer_button_down_on();
    let (disk, shift, key_ink, key_gap) = if calque {
        let alpha = match (down, t.base == crate::theme::Preset::Onyx) {
            (false, _) => 31,
            (true, false) => 41,
            (true, true) => 51,
        };
        (Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, alpha), if down { 1.0 } else { 0.0 }, color, 6.0)
    } else {
        (t.colors.row_hover, 0.0, t.colors.muted, t.spacing.item_y)
    };
    let center = rect.center() + egui::vec2(0.0, shift);
    if hot {
        p.circle_filled(center, rect.width() / 2.0, disk);
    }
    p.circle_stroke(center, rect.width() / 2.0 - 1.0, Stroke::new(2.0, color));
    icons::paint(Icon::Close, p, rect.shrink(rect.width() * 0.3).translate(egui::vec2(0.0, shift)), color);
    p.text(egui::pos2(rect.center().x, rect.bottom() + key_gap), egui::Align2::CENTER_TOP, st::ESC_KEY.get(lang), crate::ui::fonts::demi_font(t.typography.small), key_ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    crate::ui::keys::focus_ring(ui, t, &resp);
    resp.on_hover_text(tip).clicked()
}

/// Fenêtre des paramètres utilisateur des préréglages calqués : où elle est, et si elle flotte sur un voile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct ClientWindow {
    pub rect: Rect,
    /// Fenêtre centrée sur le voile (rayon, filet, ombre) ; sinon plein écran, sans rien de tout cela.
    pub framed: bool,
}

/// Fenêtre des paramètres utilisateur dans `screen` : `None` hors des calqués ou quand les deux
/// colonnes ne tiennent pas (la disposition d'avant s'applique alors). De 1080 de large : fenêtre
/// de 1400 au plus, à 40 du bord (72 dès 1600 de large) ; plus étroit : l'écran entier.
pub(in crate::ui) fn client_window(ctx: &egui::Context, t: &Tokens, screen: Rect) -> Option<ClientWindow> {
    if !t.calque() || !wide_for(ctx, user_nav_width(t)) {
        return None;
    }
    if screen.width() < CS.window_min {
        return Some(ClientWindow { rect: screen, framed: false });
    }
    // Dès 1600 : 72 du haut et du bas de l'écran, barre de titre comprise (valeur relevée sur le client) ;
    // `content_rect` commence sous la barre intégrée. Plus étroit : 40 du bord de la zone utile.
    let (area, margin) = if screen.width() >= CS.wide_from { (ctx.viewport_rect(), CS.margin_wide) } else { (screen, CS.margin) };
    let size = egui::vec2((screen.width() - 2.0 * margin).min(CS.max_width), (area.height() - 2.0 * margin).max(1.0));
    // Le filet de 1 que le cadre ajoute autour du contenu fait partie de la fenêtre.
    let inner = (size - egui::Vec2::splat(2.0)).max(egui::Vec2::splat(1.0));
    Some(ClientWindow { rect: Rect::from_center_size(egui::pos2(screen.center().x, area.center().y), inner), framed: true })
}

/// Zones de la fenêtre des calqués.
pub(in crate::ui) struct ClientZones {
    /// Fond de la colonne, filet droit compris.
    pub column: Rect,
    pub nav: Rect,
    /// En-tête du contenu : fil d'Ariane et bouton Fermer.
    pub header: Rect,
    pub crumb: Rect,
    pub close: Rect,
    /// Le contenu sous l'en-tête (la barre de défilement est à son bord).
    pub page: Rect,
}

pub(in crate::ui) fn client_zones(full: Rect) -> ClientZones {
    let column = Rect::from_min_max(full.min, egui::pos2(full.left() + CS.column, full.bottom()));
    let nav = Rect::from_min_max(
        egui::pos2(full.left() + CS.column_left, full.top() + CS.column_top),
        egui::pos2(full.left() + CS.column_left + USER_NAV_WIDTH_CLIENT, full.bottom() - GUTTER / 2.0),
    );
    let header = Rect::from_min_max(egui::pos2(column.right(), full.top()), egui::pos2(full.right(), full.top() + CS.header));
    let close = Rect::from_min_size(egui::pos2(header.right() - CS.close_inset - CS.close, header.center().y - CS.close / 2.0), egui::Vec2::splat(CS.close));
    let crumb = Rect::from_min_max(egui::pos2(header.left() + CS.crumb_inset, header.top()), egui::pos2(close.left() - CS.crumb_inset, header.bottom()));
    let page = Rect::from_min_max(egui::pos2(column.right(), header.bottom() + 1.0), full.max);
    ClientZones { column, nav, header, crumb, close, page }
}

/// Marge du défileur d'une page de la fenêtre des calqués : 64 au-dessus de la première ligne.
pub(in crate::ui) fn client_page_margin() -> egui::Margin {
    egui::Margin { left: 0, right: 0, top: CS.page_top as i8, bottom: 0 }
}

/// Retrait de chaque côté de la page, centrée dans un contenu de largeur `avail`
/// (une marge d'egui est bornée à 127 : le retrait se pose dans la page).
pub(in crate::ui) fn client_page_inset(avail: f32, t: &Tokens) -> f32 {
    ((avail - page_width(t)) / 2.0).max(0.0).floor()
}

/// Fonds de la fenêtre des calqués : la colonne sur le fond des listes (arrondie à gauche quand la
/// fenêtre flotte), un filet à droite de la colonne et sous l'en-tête. La page garde le fond du cadre.
pub(in crate::ui) fn client_backdrop(ui: &egui::Ui, t: &Tokens, c: &ClientWindow, z: &ClientZones) {
    let p = ui.painter();
    let r = if c.framed { CS.radius.saturating_sub(1) } else { 0 };
    p.rect_filled(z.column, egui::CornerRadius { nw: r, sw: r, ne: 0, se: 0 }, t.colors.bg1);
    p.rect_filled(Rect::from_min_max(egui::pos2(z.column.right() - 1.0, z.column.top()), z.column.max), 0.0, t.edge_muted());
    p.rect_filled(Rect::from_min_max(egui::pos2(z.header.left(), z.header.bottom()), egui::pos2(z.header.right(), z.header.bottom() + 1.0)), 0.0, t.edge_muted());
}

/// Fil d'Ariane de l'en-tête : le nom de la page, 16 en graisse moyenne.
pub(in crate::ui) fn breadcrumb(ui: &mut egui::Ui, t: &Tokens, rect: Rect, title: &str) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.add(egui::Label::new(RichText::new(title).family(crate::ui::fonts::medium()).size(16.0).color(t.colors.text)).truncate().selectable(false));
    });
}

/// Bouton Fermer carré de l'en-tête (31,33, rayon 8, icône de 16) ; `true` s'il est cliqué.
/// Fond gris translucide au survol, plus marqué à l'appui (valeurs relevées sur le client).
pub(in crate::ui) fn close_square(ui: &mut egui::Ui, t: &Tokens, lang: Lang, rect: Rect) -> bool {
    let tip = crate::i18n::t::CLOSE_TIP.get(lang);
    let resp = ui.interact(rect, ui.scope_id().with("fermer_reglages"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hot = resp.hovered() || resp.has_focus();
    let down = resp.is_pointer_button_down_on();
    let alpha = match (down, t.base == crate::theme::Preset::Onyx) {
        (false, _) => 31,
        (true, false) => 41,
        (true, true) => 51,
    };
    let p = ui.painter();
    if hot {
        p.rect_filled(rect, CS.close_radius, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, alpha));
    }
    let ink = if hot { t.colors.text_strong } else { t.colors.muted };
    icons::paint(Icon::Close, p, Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)), ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    crate::ui::keys::focus_ring(ui, t, &resp);
    resp.on_hover_text(tip).clicked()
}

/// Espace sous le dernier réglage d'une page : 64 dans une fenêtre de 1080 de large ou plus,
/// 80 en dessous (valeurs relevées sur le client), moins l'écart que le contenu laisse déjà.
/// Préréglages calqués seulement.
pub(in crate::ui) fn page_end(ui: &mut egui::Ui) {
    if detail_ink(ui.ctx()).is_none() {
        return;
    }
    let bottom = if ui.ctx().content_rect().width() >= 1080.0 { 64.0 } else { 80.0 };
    ui.add_space(bottom - ui.spacing().item_spacing.y);
}

/// Style des pages en deux colonnes : une ligne a d'emblée la hauteur d'un
/// bouton, donc un libellé posé devant un bouton est centré sur lui.
pub(in crate::ui) fn page_style(ui: &mut egui::Ui, t: &Tokens) {
    ui.spacing_mut().interact_size.y = t.head_row();
}

/// En-tête d'une page. Deux colonnes : le titre, en grand (la fermeture est
/// le bouton rond). Une colonne : titre, « X » et filet ; `true` si « X » est cliqué.
pub(in crate::ui) fn header(ui: &mut egui::Ui, t: &Tokens, lang: Lang, title: &str) -> bool {
    if wide(ui.ctx()) {
        ui.add(egui::Label::new(RichText::new(title).family(crate::ui::fonts::demi()).size(t.typography.title * 1.25).color(t.colors.text_strong)).truncate());
        ui.add_space(t.spacing.category_gap);
        return false;
    }
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).family(crate::ui::fonts::demi()).strong().size(t.typography.title).color(t.colors.text_strong));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = crate::ui::util::icon_button(ui, t, Icon::Close, crate::i18n::t::CLOSE_TIP.get(lang)).clicked();
        });
    });
    ui.separator();
    close
}

/// Filet entre deux groupes de la colonne des catégories.
pub(in crate::ui) fn nav_divider(ui: &mut egui::Ui, t: &Tokens) {
    if t.calque() {
        // Calqués : filet pleine largeur, 8 dessus et 8 dessous (valeurs relevées sur le client),
        // moins l'écart que le contenu laisse déjà.
        let air = t.spacing.item_x - ui.spacing().item_spacing.y;
        ui.add_space(air);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), t.shapes.border.max(1.0)), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, t.edge_subtle());
        ui.add_space(air);
        return;
    }
    ui.add_space(t.spacing.item_x);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), t.shapes.border.max(1.0)), Sense::hover());
    ui.painter().rect_filled(rect.shrink2(egui::vec2(t.spacing.item_x, 0.0)), 0.0, t.colors.border);
    ui.add_space(t.spacing.item_y);
}

/// Titre de groupe en casse normale, à la façon des paramètres de Discord
/// (utilisateur, serveur et salon).
pub(in crate::ui) fn nav_title(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    let (size, weight) = t.settings_group_title();
    // Calqués : encre discrète du client, retrait de 8.
    let (indent, ink) = if t.calque() { (t.spacing.item_x, t.client_faint(t.colors.muted)) } else { (t.spacing.item_x + t.spacing.item_y, t.colors.muted) };
    if t.calque() {
        // Valeurs relevées sur le client : texte à 16 sous le filet (8 du filet + 8 ici) et à 8 au-dessus du
        // premier lien ; la rangée n'a que la hauteur du texte, au lieu de celle d'une rangée de 32.
        ui.add_space(t.spacing.item_x);
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.add(egui::Label::new(RichText::new(text).size(size).family(crate::ui::fonts::weighted(weight)).color(ink)).truncate().selectable(false));
            });
        });
        ui.add_space(t.spacing.item_x - ui.spacing().item_spacing.y);
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.add(egui::Label::new(RichText::new(text).size(size).family(crate::ui::fonts::weighted(weight)).color(ink)).truncate().selectable(false));
    });
    ui.add_space(t.spacing.item_y);
}

/// Repères des sections de la page affichée : la colonne des paramètres
/// utilisateur y lit la section courante (sous-entrée marquée) et y dépose
/// celle à amener en haut de la page.
#[derive(Clone, Default)]
struct Anchors {
    /// Une page est en cours de dessin entre [`anchors_begin`] et [`anchors_end`].
    active: bool,
    goto: Option<egui::Id>,
    /// Sections dessinées, dans l'ordre : identifiant et haut à l'écran.
    seen: Vec<(egui::Id, f32)>,
}

fn anchors_id() -> egui::Id {
    egui::Id::unique("ferrocord-reperes-de-sections")
}

/// Identifiant d'une section d'après son titre affiché.
pub(in crate::ui) fn anchor_of(title: &str) -> egui::Id {
    egui::Id::unique(("section-de-reglages", title))
}

/// Repère du haut de la page (aucune section ne le porte).
pub(in crate::ui) fn anchor_top() -> egui::Id {
    egui::Id::unique("ferrocord-haut-de-page")
}

/// Début du dessin d'une page ; `goto` : section à amener en haut.
pub(in crate::ui) fn anchors_begin(ctx: &egui::Context, goto: Option<egui::Id>) {
    ctx.data_mut(|d| {
        let a = d.get_temp_mut_or_default::<Anchors>(anchors_id());
        a.active = true;
        a.goto = goto;
        a.seen.clear();
    });
}

/// Fin du dessin d'une page : les sections qu'elle a dessinées.
pub(in crate::ui) fn anchors_end(ctx: &egui::Context) -> Vec<(egui::Id, f32)> {
    ctx.data_mut(|d| {
        let a = d.get_temp_mut_or_default::<Anchors>(anchors_id());
        a.active = false;
        a.goto = None;
        std::mem::take(&mut a.seen)
    })
}

/// Titre de section d'une page, sous un filet.
pub(in crate::ui) fn section(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    // Première chose de la page : pas de filet (il restait nu sous le titre de la page).
    let first = ui.min_rect().height() < 1.0;
    let rect = if first {
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 0.0))
    } else {
        // Calqués : 40 de chaque côté du filet gris du client (valeur relevée sur le client), moins l'écart
        // que le contenu laisse déjà.
        let (air, edge) = if t.calque() { (40.0 - ui.spacing().item_spacing.y, t.edge_subtle()) } else { (t.spacing.category_gap, t.colors.border) };
        ui.add_space(air);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), t.shapes.border.max(1.0)), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, edge);
        ui.add_space(air);
        rect
    };
    let title = if t.calque() {
        // Titre de 24 en graisse moyenne, dans une boîte de 32.
        ui.scope(|ui| {
            ui.set_min_height(SECTION_TITLE_BOX);
            ui.add(egui::Label::new(RichText::new(text).family(crate::ui::fonts::medium()).size(t.typography.title * 1.5).color(t.colors.text_strong)).wrap())
        })
        .inner
    } else {
        ui.add(egui::Label::new(RichText::new(text).family(crate::ui::fonts::demi()).size(t.typography.title).color(t.colors.text_strong)).wrap())
    };
    ui.add_space(t.spacing.item_y);
    let key = anchor_of(text);
    let goto = ui.data_mut(|d| {
        let a = d.get_temp_mut_or_default::<Anchors>(anchors_id());
        if !a.active {
            return false;
        }
        a.seen.push((key, rect.top()));
        a.goto.take_if(|g| *g == key).is_some()
    });
    if goto {
        ui.scroll_to_rect(rect.union(title.rect), Some(Align::TOP));
    }
}

/// Couleurs de l'interrupteur, posées dans le contexte par le thème : les
/// lignes de réglage sont dessinées par des fonctions qui n'ont pas les jetons.
#[derive(Clone, Copy)]
struct SwitchColors {
    on: Color32,
    /// Allumé et survolé.
    on_hover: Color32,
    off: Color32,
    knob: Color32,
    /// Contour de l'interrupteur éteint, au repos et survolé (aucun : transparent).
    edge: Color32,
    edge_hover: Color32,
    /// Contour de l'interrupteur allumé (aucun : transparent).
    edge_on: Color32,
    /// Bouton de l'interrupteur éteint.
    knob_off: Color32,
    /// Fond de l'interrupteur allumé pendant l'appui.
    pressed: Color32,
    /// Anneau du clavier (`None` : le trait de sélection d'egui).
    focus: Option<Color32>,
    /// Coche et croix dans le bouton, quand l'interrupteur est éteint.
    off_ink: Color32,
    /// Libellés en graisse moyenne et descriptions de cette taille (`None` : petit texte).
    detail: Option<f32>,
    /// Encre des descriptions et des notes (`None` : le texte discret d'egui).
    detail_ink: Option<Color32>,
    /// Encre des libellés simples d'une valeur de rangée (`None` : celle d'egui).
    value_ink: Option<Color32>,
    /// Chevron des listes déroulantes.
    chevron: Color32,
    /// Coche de l'option choisie d'une liste (`None` : hors des préréglages calqués, pas de coche).
    check: Option<Color32>,
}

/// Teinte d'accent des interrupteurs survolés : un cran plus sombre (valeur relevée sur le client).
fn accent_hover(a: Color32) -> Color32 {
    let k = |c: u8, f: f32| (f32::from(c) * f).round() as u8;
    Color32::from_rgb(k(a.r(), 0.7727), k(a.g(), 0.8119), k(a.b(), 0.7727))
}

fn switch_colors(t: &Tokens) -> SwitchColors {
    let detail = t.calque().then(|| (t.typography.body - 2.0).max(1.0));
    let detail_ink = t.calque().then_some(t.colors.muted);
    let value_ink = t.calque().then_some(t.colors.text);
    let chevron = t.colors.muted;
    let check = t.calque().then_some(t.colors.text_strong);
    if t.exact() {
        let grey = |a: u8| Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, a);
        let on = t.colors.accent;
        // Fond du bouton pendant l'appui (valeur relevée sur le client).
        let pressed = Color32::from_rgb(0x3a, 0x48, 0xa3);
        let focus = Some(t.colors.focus);
        if t.base == crate::theme::Preset::Clair {
            // Valeurs relevées sur le client : éteint presque transparent sur une page claire, le bouton gris foncé
            // (#62636d) et le contour noir (16 %, 44 % au survol) le montrent ; contour allumé gris à 28 %.
            let black = Color32::from_black_alpha;
            SwitchColors { on, on_hover: accent_hover(on), off: black(5), knob: Color32::WHITE, edge: black(41), edge_hover: black(112), edge_on: grey(71), knob_off: Color32::from_rgb(0x62, 0x63, 0x6d), pressed, focus, off_ink: Color32::WHITE, detail, detail_ink, value_ink, chevron, check }
        } else {
            let edge_on = if t.base == crate::theme::Preset::Onyx { 51 } else { 31 };
            SwitchColors { on, on_hover: accent_hover(on), off: Color32::from_black_alpha(31), knob: Color32::WHITE, edge: grey(51), edge_hover: grey(102), edge_on: grey(edge_on), knob_off: Color32::WHITE, pressed, focus, off_ink: Color32::from_rgb(0x2f, 0x30, 0x35), detail, detail_ink, value_ink, chevron, check }
        }
    } else {
        // Cendre et préréglages non calqués : leurs couleurs d'avant le relevé.
        SwitchColors { on: t.colors.online, on_hover: t.colors.online, off: t.colors.offline, knob: Color32::WHITE, edge: Color32::TRANSPARENT, edge_hover: Color32::TRANSPARENT, edge_on: Color32::TRANSPARENT, knob_off: Color32::WHITE, pressed: t.colors.online, focus: None, off_ink: t.colors.offline, detail, detail_ink, value_ink, chevron, check }
    }
}

/// Chevron des listes déroulantes de l'interface (le texte discret du thème).
pub(in crate::ui) fn chevron_ink(ctx: &egui::Context) -> Option<Color32> {
    ctx.data(|d| d.get_temp::<SwitchColors>(switch_id())).map(|c| c.chevron)
}

/// Encre de la coche de l'option choisie d'une liste (`None` : pas de coche hors des préréglages calqués).
pub(in crate::ui) fn check_ink(ctx: &egui::Context) -> Option<Color32> {
    ctx.data(|d| d.get_temp::<SwitchColors>(switch_id())).and_then(|c| c.check)
}

/// Encre des descriptions et des notes des pages de réglages (`None` : le texte discret d'egui).
pub(in crate::ui) fn detail_ink(ctx: &egui::Context) -> Option<Color32> {
    ctx.data(|d| d.get_temp::<SwitchColors>(switch_id())).and_then(|c| c.detail_ink)
}

fn switch_id() -> egui::Id {
    egui::Id::unique("ferrocord-interrupteur")
}

/// À appeler quand le thème change (et au premier passage).
pub(in crate::ui) fn remember(ctx: &egui::Context, t: &Tokens) {
    let c = switch_colors(t);
    ctx.data_mut(|d| d.insert_temp(switch_id(), c));
}

/// Interrupteur en pilule, vert quand il est activé.
pub(in crate::ui) fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(SWITCH, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let checked = *on;
    crate::sonde!(ui, "interrupteur", rect, choisi = checked, survol = resp.hovered());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), checked, ""));
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let c = ui.ctx().data(|d| d.get_temp::<SwitchColors>(switch_id())).unwrap_or(SwitchColors {
            on: v.selection.bg_fill,
            on_hover: v.selection.bg_fill,
            off: v.widgets.inactive.bg_fill,
            knob: Color32::WHITE,
            edge: Color32::TRANSPARENT,
            edge_hover: Color32::TRANSPARENT,
            edge_on: Color32::TRANSPARENT,
            knob_off: Color32::WHITE,
            pressed: v.selection.bg_fill,
            focus: None,
            off_ink: v.widgets.inactive.bg_fill,
            detail: None,
            detail_ink: None,
            value_ink: None,
            chevron: v.weak_text_color(),
            check: None,
        });
        let how = crate::ui::motion::toward(ui.ctx(), resp.id, checked, crate::ui::motion::dur::MORPH);
        let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
        let mix = |a: Color32, b: Color32| Color32::from_rgb(egui::lerp(f32::from(a.r())..=f32::from(b.r()), how) as u8, egui::lerp(f32::from(a.g())..=f32::from(b.g()), how) as u8, egui::lerp(f32::from(a.b())..=f32::from(b.b()), how) as u8);
        let r = rect.height() / 2.0;
        let hot = resp.hovered() && ui.is_enabled();
        let down = hot && resp.is_pointer_button_down_on();
        let on = if down { c.pressed } else if hot { c.on_hover } else { c.on };
        let edge = if hot { c.edge_hover } else { c.edge };
        // Éteint : fond translucide (il laisse voir la page) et contour ; allumé : aplat d'accent.
        // Les couleurs translucides se mélangent en non prémultiplié.
        let body = |a: Color32, b: Color32| {
            let (a, b) = (a.to_srgba_unmultiplied(), b.to_srgba_unmultiplied());
            let k = |i: usize| egui::lerp(f32::from(a[i])..=f32::from(b[i]), how) as u8;
            Color32::from_rgba_unmultiplied(k(0), k(1), k(2), k(3))
        };
        ui.painter().rect_filled(rect, r, body(c.off, on).gamma_multiply(fade));
        // Le contour passe de celui de l'interrupteur éteint à celui de l'allumé (aucun, ailleurs que dans les calqués).
        let edge = body(edge, c.edge_on);
        if edge.a() > 0 {
            ui.painter().rect_stroke(rect, r, Stroke::new(1.0, edge.gamma_multiply(fade)), egui::StrokeKind::Inside);
        }
        let x = egui::lerp((rect.left() + r)..=(rect.right() - r), how);
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 3.0, mix(c.knob_off, c.knob).gamma_multiply(fade));
        // Dans le bouton : coche (activé) ou croix (désactivé), de la couleur du fond (lot V1).
        let (k, o, ink) = (r - 3.0, egui::pos2(x, rect.center().y), Stroke::new(1.6, mix(c.off_ink, on).gamma_multiply(fade)));
        if how > 0.5 {
            ui.painter().line(vec![o + egui::vec2(-0.42 * k, 0.02 * k), o + egui::vec2(-0.12 * k, 0.32 * k), o + egui::vec2(0.42 * k, -0.28 * k)], ink);
        } else {
            let d = 0.3 * k;
            ui.painter().line_segment([o + egui::vec2(-d, -d), o + egui::vec2(d, d)], ink);
            ui.painter().line_segment([o + egui::vec2(-d, d), o + egui::vec2(d, -d)], ink);
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(rect.expand(2.0), r + 2.0, Stroke::new(2.0, c.focus.unwrap_or(v.selection.stroke.color)), egui::StrokeKind::Outside);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Interrupteur suivi de son libellé, là où une page posait une case à cocher.
pub(in crate::ui) fn switch_label(ui: &mut egui::Ui, on: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    let text = text.into();
    let name = text.text().to_string();
    let inner = ui.horizontal(|ui| {
        let mut resp = switch(ui, on);
        let label = ui.add(egui::Label::new(text).wrap().selectable(false).sense(Sense::click()));
        if label.clicked() {
            *on = !*on;
            resp.mark_changed();
        }
        resp
    });
    let checked = *on;
    inner.inner.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, checked, &name));
    inner.inner
}

/// Ligne de réglage : libellé et description grise à gauche, réglage à
/// droite. `end` : le réglage est collé au bord droit (interrupteur, bouton).
///
/// La ligne occupe exactement la largeur disponible : son contenu ne peut
/// pas élargir la page.
pub(in crate::ui) fn settings_row(ui: &mut egui::Ui, label: &str, detail: &str, end: bool, add: impl FnOnce(&mut egui::Ui)) {
    // Préréglages calqués : libellé en graisse moyenne, description en 14.
    let colors = ui.ctx().data(|d| d.get_temp::<SwitchColors>(switch_id()));
    let detail_size = colors.and_then(|c| c.detail);
    let client = detail_size.is_some();
    // Calqués (valeurs relevées sur le client) : marge de 8 en haut et en bas, 24 entre le texte et le
    // contrôle, 4 entre le libellé et la description, 48 de haut au moins.
    let pad = if client { ROW_PAD } else { ui.spacing().item_spacing.y + 2.0 };
    let gap = if client { ROW_GAP } else { 2.0 * ui.spacing().item_spacing.x };
    let line_gap = if client { 4.0 } else { 2.0 };
    let full = ui.available_width();
    let control_w = if end { (full * 0.4).min(280.0) } else { (full * 0.45).min(320.0) };
    // Réglage plus large que sa colonne (curseur, valeur et bouton dans une page
    // étroite) : la colonne prend la largeur mesurée à l'image précédente, au lieu
    // de couper le dernier contrôle (« Ess »). Le libellé garde au moins un tiers.
    let need_id = ui.scope_id().with(("largeur-de-reglage", label));
    let need = ui.data(|d| d.get_temp::<(f32, f32)>(need_id)).filter(|(w, _)| (*w - full).abs() < 0.5).map_or(0.0, |(_, n)| n);
    let mut control_w = control_w.max(need).min((full * 0.67).max(control_w));
    // Calqués, contrôle collé à droite : la colonne du contrôle a la largeur qu'il occupe (mesurée
    // à l'image précédente), et le texte prend tout le reste, à 24 du contrôle.
    // Identifiant propre à la rangée (rang dans le scope) : deux rangées de même libellé ne partagent pas leur mesure.
    let width_id = ui.next_auto_id().with(("largeur-du-controle", label));
    let known = (client && end).then(|| ui.data(|d| d.get_temp::<f32>(width_id))).flatten();
    if let Some(w) = known {
        control_w = w.min((full * 0.67).max(control_w));
    }
    let text_w = (full - control_w - gap).max(1.0);
    let control_h = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button).max(ui.text_style_height(&egui::TextStyle::Body)) + 2.0 * ui.spacing().button_padding.y);
    // Description : l'encre discrète du client dans les calqués, le texte faible d'egui ailleurs.
    let detail_ink = colors.and_then(|c| c.detail_ink).unwrap_or_else(|| ui.visuals().weak_text_color());
    let label_text = RichText::new(label).color(ui.visuals().strong_text_color());
    let label_text = if detail_size.is_some() { label_text.family(crate::ui::fonts::medium()) } else { label_text };
    let name = egui::WidgetText::from(label_text).into_galley(ui, Some(egui::TextWrapMode::Wrap), text_w, egui::TextStyle::Body);
    let shown = !detail.is_empty() && detail != label;
    let more = shown.then(|| {
        let text = RichText::new(detail).color(detail_ink);
        let text = match detail_size { Some(size) => text.size(size), None => text.small() };
        let wrap = if client { text_w.min(DETAIL_MAX_WIDTH) } else { text_w };
        egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Wrap), wrap, egui::TextStyle::Small)
    });
    let text_h = name.size().y + more.as_ref().map_or(0.0, |m| m.size().y + line_gap);
    let height = control_h.max(text_h) + 2.0 * pad;
    let height = if client { height.max(ROW_MIN_HEIGHT) } else { height };
    // Calqués : avec une description, le texte est à `pad` du haut et le contrôle (collé à droite) est
    // posé au même niveau ; sans description, tout est centré.
    let top_aligned = client && end && shown;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(full, height), Sense::hover());
    if ui.is_rect_visible(rect) {
        let top = if top_aligned { rect.top() + pad } else { rect.top() + (height - text_h) / 2.0 };
        let at = egui::pos2(rect.left(), top);
        let below = at + egui::vec2(0.0, name.size().y + line_gap);
        ui.painter().galley(at, name, ui.visuals().strong_text_color());
        if let Some(m) = more {
            ui.painter().galley(below, m, detail_ink);
        }
    }
    let rest = Rect::from_min_max(egui::pos2(rect.right() - control_w, if top_aligned { rect.top() + pad } else { rect.top() }), rect.max);
    let layout = match (end, top_aligned) {
        (true, true) => Layout::right_to_left(Align::Min),
        (true, false) => Layout::right_to_left(Align::Center),
        (false, _) => Layout::left_to_right(Align::Center),
    };
    // Un réglage posé de gauche à droite (curseur et valeur, pastille de
    // couleur, bouton et texte) et plus étroit que sa colonne est décalé de
    // la place qu'il a laissée à l'image précédente : tous les réglages
    // d'une page finissent ainsi sur le même bord droit. La largeur offerte
    // ne change pas, donc un réglage qui la remplit ne bouge pas.
    let slack_id = ui.scope_id().with(("ligne-de-reglage", label));
    let slack = if end { 0.0 } else { ui.data(|d| d.get_temp::<f32>(slack_id)).unwrap_or(0.0).clamp(0.0, control_w) };
    let mut value = ui.new_child(egui::UiBuilder::new().max_rect(rest.translate(egui::vec2(slack, 0.0))).layout(layout));
    // Curseur et case de valeur sur la même ligne médiane.
    value.spacing_mut().interact_size.y = control_h;
    // Calqués : les libellés simples d'une valeur prennent l'encre du texte (valeur relevée sur le client).
    if let Some(ink) = colors.and_then(|c| c.value_ink) {
        value.visuals_mut().widgets.noninteractive.fg_stroke.color = ink;
    }
    value.set_clip_rect(rest.with_max_y(ui.clip_rect().bottom()).intersect(ui.clip_rect()));
    add(&mut value);
    let used = value.min_rect().width().ceil();
    if client && end {
        if known.is_none_or(|w| (w - used).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(width_id, used));
            ui.ctx().request_discard("largeur d'un réglage");
        }
    } else if used > control_w + 0.5 && used > need + 0.5 {
        ui.data_mut(|d| d.insert_temp(need_id, (full, used)));
        ui.ctx().request_discard("largeur d'un réglage");
    }
    if !end {
        let left = (rest.right() - value.min_rect().right() + slack).clamp(0.0, control_w);
        let left = (left * ui.pixels_per_point()).floor() / ui.pixels_per_point();
        if (left - slack).abs() > 0.01 {
            ui.data_mut(|d| d.insert_temp(slack_id, left));
            // Première image de la page : refaite avant d'être montrée.
            ui.ctx().request_discard("alignement d'un réglage");
        }
    }
    // Une palette peut passer à la ligne : la place en plus est réservée.
    let extra = value.min_rect().bottom() - rect.bottom();
    if extra > 0.0 {
        ui.allocate_space(egui::vec2(0.0, extra));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La barre des modifications non enregistrées : posée en bas de la zone visible, 20 de marge
    /// de chaque côté et en dessous, 740 de large au plus avec ses marges.
    #[test]
    fn notice_sits_at_the_bottom_of_the_view_with_20_margins() {
        let view = Rect::from_min_size(egui::pos2(300.0, 100.0), egui::vec2(1000.0, 600.0));
        let r = notice_rect(view, NOTICE_H);
        assert_eq!((r.bottom(), r.width(), r.center().x), (view.bottom() - 20.0, 700.0, view.center().x));
        // Un texte sur trois lignes fait grandir la barre vers le haut, le bas reste à 20.
        let tall = notice_rect(view, 96.0);
        assert_eq!((tall.height(), tall.bottom()), (96.0, view.bottom() - 20.0));
        let narrow = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 600.0));
        let r = notice_rect(narrow, NOTICE_H);
        assert_eq!((r.left(), r.right()), (20.0, 380.0));
        // Zone très basse : la barre reste dedans.
        let low = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 30.0));
        assert!(low.contains_rect(notice_rect(low, NOTICE_H)));
        assert_eq!(notice_reserve(NOTICE_H), NOTICE_H + 20.0);
    }

    /// `client_window` dans un écran de `size`, vu d'une passe d'interface de cette taille.
    fn window_in(p: crate::theme::Preset, size: egui::Vec2) -> Option<ClientWindow> {
        let ctx = egui::Context::default();
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
        let mut out = None;
        ctx.run_ui(raw, |ui| out = client_window(ui.ctx(), &p.tokens(), ui.ctx().content_rect())).textures_delta.clear();
        out
    }

    /// Fenêtre des calqués : 1400 au plus, centrée, à 72 du bord de haut en bas (40 sous 1600 de large) ;
    /// l'écran entier, sans cadre, sous 1080 de large ; jamais hors des calqués.
    #[test]
    fn client_window_is_centred_on_a_veil_and_full_screen_when_narrow() {
        use crate::theme::Preset;
        // Le cadre ajoute un point de filet de chaque côté du contenu.
        let w = window_in(Preset::Onyx, egui::vec2(2560.0, 1440.0)).unwrap_or_else(|| panic!("fenêtre attendue"));
        assert!(w.framed);
        assert_eq!(w.rect.size() + egui::Vec2::splat(2.0), egui::vec2(1400.0, 1296.0));
        assert_eq!(w.rect.center(), egui::pos2(1280.0, 720.0));
        let w = window_in(Preset::Sombre, egui::vec2(1500.0, 900.0)).unwrap_or_else(|| panic!("fenêtre attendue"));
        assert_eq!(w.rect.size() + egui::Vec2::splat(2.0), egui::vec2(1400.0, 820.0), "marge de 40 sous 1600");
        let w = window_in(Preset::Clair, egui::vec2(1200.0, 800.0)).unwrap_or_else(|| panic!("fenêtre attendue"));
        assert_eq!(w.rect.size() + egui::Vec2::splat(2.0), egui::vec2(1120.0, 720.0));
        let w = window_in(Preset::Onyx, egui::vec2(1079.0, 700.0)).unwrap_or_else(|| panic!("plein écran attendu"));
        assert!(!w.framed);
        assert_eq!(w.rect, Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1079.0, 700.0)));
        assert!(window_in(Preset::Rouille, egui::vec2(1920.0, 1080.0)).is_none(), "hors des calqués : la page plein écran d'avant");
        assert!(window_in(Preset::Onyx, egui::vec2(400.0, 700.0)).is_none(), "trop étroit pour deux colonnes");
    }

    /// Avec la barre de titre intégrée (32, réservée par `safe_area_insets`), la fenêtre large reste à 72 du
    /// haut et du bas de l'écran, hauteur de l'écran moins 144 ; sous 1600, la marge de 40 vaut pour la zone sous la barre.
    #[test]
    fn client_window_ignores_the_title_bar_inset_from_1600() {
        let at = |size: egui::Vec2| {
            let ctx = egui::Context::default();
            let insets = egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 32.0, ..Default::default() });
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), safe_area_insets: Some(insets), ..Default::default() };
            let mut out = None;
            ctx.run_ui(raw, |ui| {
                assert_eq!(ui.ctx().content_rect().top(), 32.0, "la barre est réservée");
                out = client_window(ui.ctx(), &crate::theme::Preset::Onyx.tokens(), ui.ctx().content_rect());
            })
            .textures_delta
            .clear();
            out.unwrap_or_else(|| panic!("fenêtre attendue"))
        };
        let w = at(egui::vec2(2560.0, 1440.0));
        // Filet compris : 72 du haut de l'écran, hauteur de 1296.
        assert_eq!(w.rect.top() - 1.0, 72.0);
        assert_eq!(w.rect.bottom() + 1.0, 1440.0 - 72.0);
        assert_eq!(w.rect.height() + 2.0, 1296.0);
        let w = at(egui::vec2(1500.0, 900.0));
        assert_eq!((w.rect.top() - 1.0, w.rect.height() + 2.0), (32.0 + 40.0, 900.0 - 32.0 - 80.0), "sous 1600 : inchangé");
    }

    /// Colonne de 252 (contenu de 220 à 12 du bord, 16 sous le haut), en-tête de 48 avec Fermer carré de
    /// 31,33 à 8 du bord et centré, page sous l'en-tête et le filet ; la page de 696 est centrée, 64 sous l'en-tête.
    #[test]
    fn client_zones_follow_the_client() {
        let full = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1400.0, 900.0));
        let z = client_zones(full);
        assert_eq!(z.column.width(), 252.0);
        assert_eq!((z.nav.left() - full.left(), z.nav.width(), z.nav.top() - full.top()), (12.0, 220.0, 16.0));
        assert_eq!(z.header.height(), 48.0);
        assert_eq!((z.header.left(), z.header.right()), (z.column.right(), full.right()));
        assert_eq!(full.right() - z.close.right(), 8.0);
        assert!((z.close.width() - 31.33).abs() < 1e-3 && (z.close.height() - 31.33).abs() < 1e-3);
        assert!((z.close.center().y - z.header.center().y).abs() < 1e-3);
        assert!(z.crumb.right() <= z.close.left() && z.crumb.left() - z.header.left() == 16.0);
        assert!(z.page.top() > z.header.bottom() && z.page.bottom() == full.bottom());
        let t = crate::theme::Preset::Onyx.tokens();
        assert_eq!(client_page_margin().top, 64);
        assert_eq!(client_page_inset(z.page.width(), &t), 226.0, "page de 696 centrée dans 1148");
        assert_eq!(client_page_inset(500.0, &t), 0.0);
    }

    /// Mêmes garanties dans les préréglages calqués (colonne de 220, page de 696), aux petites largeurs comme aux grandes.
    #[test]
    fn zones_fit_and_do_not_overlap_in_calque_presets() {
        for p in [crate::theme::Preset::Sombre, crate::theme::Preset::Onyx] {
            let t = p.tokens();
            for w in [520.0, 800.0, 1280.0, 1920.0, 3840.0] {
                let full = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, 800.0));
                let s = layout_for(full, user_nav_width(&t), &t);
                assert!(s.nav.left() >= full.left() && s.close.right() <= full.right() + 0.5, "{p:?} largeur {w}");
                assert!(s.nav.right() <= s.left.right() && s.left.right() < s.page.left() && s.page.right() < s.close.left(), "{p:?} largeur {w}");
                assert!(s.page.width() <= page_width(&t) && s.page.width() >= 1.0, "{p:?} largeur {w}");
                assert_eq!(s.nav.width(), 220.0, "{p:?} largeur {w}");
            }
        }
    }

    /// La colonne, la page et le bouton tiennent dans la fenêtre sans se
    /// chevaucher, et la page ne dépasse jamais sa largeur maximale.
    #[test]
    fn zones_fit_and_do_not_overlap() {
        for w in [520.0, 800.0, 1280.0, 1920.0, 3840.0] {
            let full = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, 800.0));
            let t = crate::theme::Preset::Rouille.tokens();
            let s = layout(full, &t);
            assert!(s.nav.left() >= full.left() && s.close.right() <= full.right() + 0.5, "largeur {w} : {:?} {:?}", s.nav, s.close);
            assert!(s.nav.right() <= s.left.right() && s.left.right() < s.page.left() && s.page.right() < s.close.left(), "largeur {w}");
            assert!(s.page.width() <= page_width(&t) && s.page.width() >= 1.0, "largeur {w}");
            assert_eq!(s.close.left() - s.page.right(), 40.0, "la croix est à 40 de la page");
            assert_eq!(s.nav.width(), NAV_WIDTH);
            // Colonne plus large des paramètres utilisateur : mêmes garanties.
            let s = layout_for(full, USER_NAV_WIDTH, &t);
            assert!(s.nav.left() >= full.left() && s.nav.right() <= s.left.right() && s.left.right() < s.page.left() && s.page.right() < s.close.left(), "largeur {w}");
            assert_eq!(s.nav.width(), USER_NAV_WIDTH);
        }
    }

    /// Interrupteur de 48 sur 24 ; allumé en accent (un cran plus sombre au survol), éteint
    /// translucide à contour gris ; ailleurs, le vert et le gris d'avant.
    #[test]
    fn switch_follows_the_client() {
        assert_eq!((SWITCH.x, SWITCH.y), (48.0, 24.0));
        let t = crate::theme::Preset::Sombre.tokens();
        assert_eq!(page_width(&t), 696.0);
        assert_eq!(page_width(&crate::theme::Preset::Rouille.tokens()), 660.0);
        let c = switch_colors(&t);
        assert_eq!(c.on, t.colors.accent);
        assert_eq!(c.on_hover, Color32::from_rgb(0x44, 0x52, 0xbb));
        assert_eq!((c.off.a(), c.edge.a(), c.edge_hover.a()), (31, 51, 102));
        assert_eq!(c.detail, Some(t.typography.body - 2.0));
        let r = crate::theme::Preset::Rouille.tokens();
        let c = switch_colors(&r);
        assert_eq!((c.on, c.off, c.detail), (r.colors.online, r.colors.offline, None));
        assert_eq!(page_fill(&crate::theme::Preset::Rouille.tokens()), r.colors.bg2);
        assert_eq!(page_fill(&t), if t.colors.panel_bg.a() > 0 { t.colors.panel_bg } else { t.colors.bg2 });
    }

    /// Composite `top` (translucide) sur `under`.
    fn over(top: Color32, under: Color32) -> Color32 {
        let [r, g, b, a] = top.to_srgba_unmultiplied();
        let k = f32::from(a) / 255.0;
        let m = |t: u8, u: u8| (f32::from(t) * k + f32::from(u) * (1.0 - k)).round() as u8;
        Color32::from_rgb(m(r, under.r()), m(g, under.g()), m(b, under.b()))
    }

    /// Interrupteur éteint lisible dans les trois préréglages relevés : le bouton se détache de la
    /// piste (3:1 en Clair) et la croix du bouton se lit ; contour allumé, appui et anneau relevés.
    #[test]
    fn switch_is_readable_off_in_every_exact_preset() {
        use crate::theme::{contrast_ratio, Preset};
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let c = switch_colors(&t);
            let track = over(c.off, page_fill(&t));
            assert!(contrast_ratio(c.knob_off, track) >= 3.0, "{p:?} : bouton sur piste");
            assert!(contrast_ratio(c.off_ink, c.knob_off) >= 3.0, "{p:?} : croix sur bouton");
            assert!(c.edge_on.a() > 0, "{p:?} : contour allumé");
            assert_eq!((c.pressed, c.focus), (Color32::from_rgb(0x3a, 0x48, 0xa3), Some(t.colors.focus)), "{p:?}");
        }
        let (sombre, onyx) = (switch_colors(&Preset::Sombre.tokens()), switch_colors(&Preset::Onyx.tokens()));
        assert_eq!((sombre.off_ink, onyx.off_ink), (Color32::from_rgb(0x2f, 0x30, 0x35), Color32::from_rgb(0x2f, 0x30, 0x35)));
        assert_eq!((sombre.edge_on.a(), onyx.edge_on.a()), (31, 51));
        let clair = switch_colors(&Preset::Clair.tokens());
        assert_eq!((clair.off.a(), clair.edge.a(), clair.edge_hover.a(), clair.knob_off), (5, 41, 112, Color32::from_rgb(0x62, 0x63, 0x6d)));
        // Cendre et préréglages non calqués : comme avant.
        let cendre = switch_colors(&Preset::Cendre.tokens());
        assert_eq!((cendre.edge_on, cendre.focus, cendre.knob_off), (Color32::TRANSPARENT, None, Color32::WHITE));
        let rouille = Preset::Rouille.tokens();
        assert_eq!(switch_colors(&rouille).detail_ink, None);
    }

    /// Les descriptions suivent l'encre discrète du client dans les calqués, avec 4,5:1 sur la page.
    #[test]
    fn details_use_the_muted_ink_in_calque_presets() {
        use crate::theme::{contrast_ratio, Preset, MIN_TEXT};
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let ink = switch_colors(&t).detail_ink.expect("calqué");
            assert_eq!(ink, t.colors.muted);
            assert!(contrast_ratio(ink, page_fill(&t)) >= MIN_TEXT, "{p:?}");
        }
        assert_eq!(switch_colors(&Preset::Minuit.tokens()).detail_ink, None);
    }

    /// Dessine `draw` dans une page de `width` de large avec le thème `t` (deux images : les mesures
    /// d'une image à l'autre sont prises) et renvoie les formes de la dernière.
    fn page(t: &Tokens, width: f32, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        remember(&ctx, t);
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 40.0, 900.0))), ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.set_max_width(width);
                draw(ui);
            });
            let mut out = out;
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        shapes
    }

    /// Largeurs des textes dessinés (celle de chacun) dans l'ordre du dessin.
    fn text_widths(shapes: &[egui::epaint::ClippedShape]) -> Vec<f32> {
        shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.rect.width()) } else { None }).collect()
    }

    const LONG: &str = "Un texte de description très long, qui doit passer à la ligne plusieurs fois avant de finir, \
        afin de remplir toute la place que la rangée laisse au texte, quelle que soit la largeur de la page, \
        et de montrer jusqu'où la colonne de texte s'étend vers le contrôle de droite, sans le toucher jamais.";

    /// Avec l'avertissement de perte d'accès (long, à côté de « Enregistrer quand même »), la barre
    /// grandit : le texte mis en page, les deux boutons et la roue restent dans son fond, dans une page
    /// large comme dans une fenêtre étroite ; le texte ordinaire tient dans les 52 du plancher quand il
    /// y a la place, et le bas de la barre reste à 20 du bas de la zone.
    #[test]
    fn notice_grows_with_a_long_warning_and_keeps_its_text_inside() {
        use crate::theme::Preset;
        let warning = crate::i18n::table::chadmin::t::LOSE_ACCESS.get(Lang::Fr);
        let anyway = crate::i18n::table::chadmin::t::SAVE_ANYWAY.get(Lang::Fr);
        for preset in [Preset::Sombre, Preset::Clair, Preset::Rouille] {
            let t = preset.tokens();
            for width in [695.0_f32, 420.0] {
                let view = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
                let notice = Notice {
                    lang: Lang::Fr,
                    message: Some((warning, t.colors.danger)),
                    save: Some(anyway),
                    busy: false,
                    can_save: true,
                    can_reset: true,
                    guard: Guard::default(),
                };
                let shapes = page(&t, width, |ui| {
                    unsaved_notice(ui, &t, view, &notice);
                });
                let bar = shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::epaint::Shape::Rect(r) if r.fill == t.colors.bg0 && r.stroke.width > 0.0 => Some(r.rect),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{} {width} : fond de la barre introuvable", preset.key()));
                if width < 500.0 {
                    assert!(bar.height() > NOTICE_H, "{} {width} : l'avertissement fait grandir la barre ({bar:?})", preset.key());
                }
                assert_eq!(bar.bottom(), view.bottom() - NOTICE_GAP, "{} {width} : le bas reste à 20", preset.key());
                assert!(view.contains_rect(bar), "{} {width} : la barre reste dans la zone ({bar:?})", preset.key());
                let texts: Vec<Rect> = shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::epaint::Shape::Text(x) => Some(x.galley.rect.translate(x.pos.to_vec2())),
                        _ => None,
                    })
                    .collect();
                assert!(texts.len() >= 3, "{} {width} : texte et deux boutons dessinés ({texts:?})", preset.key());
                for r in &texts {
                    assert!(bar.contains_rect(*r), "{} {width} : texte hors de la barre ({r:?} dans {bar:?})", preset.key());
                }
            }
            // Le texte ordinaire, dans une page large, tient dans le plancher de 52.
            let view = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(695.0, 600.0));
            let notice = Notice { lang: Lang::Fr, message: None, save: None, busy: false, can_save: true, can_reset: true, guard: Guard::default() };
            let mut height = 0.0;
            page(&t, 695.0, |ui| height = notice_layout(ui, &t, &notice, notice_width(view)).0);
            assert!(height <= NOTICE_H + 22.0, "{} : le texte ordinaire ne fait pas grandir la barre au-delà de deux lignes ({height})", preset.key());
        }
    }

    /// Rangée à interrupteur dans les calqués : 48 de haut sur une ligne, interrupteur centré ; avec une
    /// description, le haut de l'interrupteur est au haut du libellé (8 sous le haut de la rangée).
    #[test]
    fn settings_row_follows_the_client() {
        let t = crate::theme::Preset::Onyx.tokens();
        let (mut one, mut two, mut sw_one, mut sw_two) = (0.0, 0.0, Rect::NOTHING, Rect::NOTHING);
        page(&t, 696.0, |ui| {
            let top = ui.cursor().min.y;
            settings_row(ui, "Libellé", "", true, |ui| {
                let mut on = true;
                sw_one = switch(ui, &mut on).rect;
            });
            sw_one = sw_one.translate(egui::vec2(0.0, -top));
            one = ui.min_rect().bottom() - top;
            let top2 = ui.cursor().min.y;
            settings_row(ui, "Libellé", "Une description", true, |ui| {
                let mut on = true;
                sw_two = switch(ui, &mut on).rect;
            });
            sw_two = sw_two.translate(egui::vec2(0.0, -top2));
            two = ui.min_rect().bottom() - top2;
        });
        assert_eq!(one, 48.0, "une ligne : 48 de haut");
        assert!((sw_one.center().y - 24.0).abs() <= 0.5, "interrupteur centré : {sw_one:?}");
        assert!(two >= 48.0, "{two}");
        assert!((sw_two.top() - 8.0).abs() <= 0.5, "interrupteur au haut du libellé (8 sous le haut) : {sw_two:?}");
    }

    /// Le texte d'une rangée à interrupteur prend la place qui reste (696 − 48 − 24 = 624), la description
    /// 572 au plus ; hors calqués, la colonne de texte reste à 60 % de la rangée.
    #[test]
    fn settings_row_text_column_fills_the_row() {
        let t = crate::theme::Preset::Onyx.tokens();
        let shapes = page(&t, 696.0, |ui| {
            settings_row(ui, "Libellé", LONG, true, |ui| {
                let mut on = false;
                switch(ui, &mut on);
            });
        });
        let w = text_widths(&shapes);
        let desc = w.iter().copied().fold(0.0, f32::max);
        assert!(desc > 520.0 && desc <= 572.5, "description : {desc}");
        let r = crate::theme::Preset::Rouille.tokens();
        let shapes = page(&r, 660.0, |ui| {
            settings_row(ui, "Libellé", LONG, true, |ui| {
                let mut on = false;
                switch(ui, &mut on);
            });
        });
        let desc = text_widths(&shapes).iter().copied().fold(0.0, f32::max);
        assert!(desc <= 660.0 * 0.6 - 16.0 + 0.5, "hors calqués : texte inchangé ({desc})");
    }

    /// Hors calqués, la rangée garde ses mesures d'avant (marge 6, pas de minimum).
    #[test]
    fn settings_row_is_unchanged_outside_calque_presets() {
        let t = crate::theme::Preset::Rouille.tokens();
        let mut h = 0.0;
        page(&t, 660.0, |ui| {
            let top = ui.cursor().min.y;
            settings_row(ui, "Libellé", "", true, |ui| {
                let mut on = true;
                switch(ui, &mut on);
            });
            h = ui.min_rect().bottom() - top;
        });
        assert!(h < 48.0, "hors calqués : pas de minimum de 48 ({h})");
    }

    /// Valeur d'une rangée : l'encre du texte dans les calqués (`#d4d5d8` en Onyx), celle d'egui ailleurs.
    #[test]
    fn settings_row_value_uses_the_text_ink() {
        let t = crate::theme::Preset::Onyx.tokens();
        let mut ink = Color32::TRANSPARENT;
        page(&t, 696.0, |ui| settings_row(ui, "Libellé", "", true, |ui| ink = ui.visuals().widgets.noninteractive.fg_stroke.color));
        assert_eq!(ink, t.colors.text);
        assert_eq!(ink, Color32::from_rgb(0xd4, 0xd5, 0xd8));
        let r = crate::theme::Preset::Rouille.tokens();
        let mut ink = Color32::TRANSPARENT;
        let mut before = Color32::TRANSPARENT;
        page(&r, 660.0, |ui| {
            before = ui.visuals().widgets.noninteractive.fg_stroke.color;
            settings_row(ui, "Libellé", "", true, |ui| ink = ui.visuals().widgets.noninteractive.fg_stroke.color);
        });
        assert_eq!(ink, before);
    }

    /// Section dans les calqués : titre de 24, 40 + filet de 1 + 40 autour du filet, filet gris du client.
    #[test]
    fn section_follows_the_client() {
        let t = crate::theme::Preset::Onyx.tokens();
        let (mut before, mut after) = (0.0, 0.0);
        let shapes = page(&t, 696.0, |ui| {
            ui.label("Avant");
            before = ui.min_rect().bottom();
            section(ui, &t, "Titre");
            after = ui.min_rect().bottom();
        });
        let rule = shapes.iter().find_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) if r.rect.height() == 1.0 && r.fill == t.edge_subtle() => Some(r.rect),
            _ => None,
        });
        let rule = rule.expect("filet de la section");
        // 40 entre le bas du texte et le filet (l'écart d'egui compte dans les 40), et sous le filet.
        assert!((rule.top() - before - 40.0).abs() <= 0.5, "dessus : {}", rule.top() - before);
        let title = shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(x) = &s.shape { (x.galley.job.text == "Titre").then_some(x.pos.y) } else { None });
        assert!(title.expect("titre") - rule.bottom() >= 40.0 - 0.5);
        assert!(after - rule.bottom() >= 40.0 + 32.0 - 0.5, "titre de 32 de haut au moins");
        let sizes: Vec<f32> = shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(x) = &s.shape { (x.galley.job.text == "Titre").then(|| x.galley.rect.height()) } else { None }).collect();
        assert!(sizes[0] >= 24.0, "titre de 24 : {sizes:?}");
    }

    /// Titre de groupe de la colonne : texte à 16 sous le filet et 8 au-dessus du lien suivant (à 1 près).
    #[test]
    fn nav_title_follows_the_client() {
        let t = crate::theme::Preset::Onyx.tokens();
        let mut next = 0.0;
        let shapes = page(&t, 220.0, |ui| {
            ui.spacing_mut().item_spacing.y = t.spacing.item_y;
            ui.label("Avant");
            nav_divider(ui, &t);
            nav_title(ui, &t, "Groupe");
            next = ui.cursor().min.y;
        });
        let rule = shapes.iter().find_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) if r.rect.height() == 1.0 => Some(r.rect),
            _ => None,
        });
        let rule = rule.expect("filet");
        let text = shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(x) = &s.shape { (x.galley.job.text == "Groupe").then(|| (x.pos.y, x.galley.rect.height())) } else { None });
        let (top, h) = text.expect("titre");
        assert!((top - rule.bottom() - 16.0).abs() <= 1.0, "16 sous le filet : {}", top - rule.bottom());
        assert!((next - (top + h) - 8.0).abs() <= 1.0, "8 avant le lien : {}", next - (top + h));
    }

    /// Filet de la colonne : pleine largeur, 8 dessus et 8 dessous ; titre de groupe en encre discrète du client.
    #[test]
    fn nav_divider_follows_the_client() {
        let t = crate::theme::Preset::Onyx.tokens();
        let (mut top, mut bottom) = (0.0, 0.0);
        let shapes = page(&t, 220.0, |ui| {
            ui.spacing_mut().item_spacing.y = t.spacing.item_y;
            ui.label("Avant");
            top = ui.min_rect().bottom();
            nav_divider(ui, &t);
            bottom = ui.cursor().min.y;
        });
        let rule = shapes.iter().find_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) if r.rect.height() == 1.0 => Some((r.rect, r.fill)),
            _ => None,
        });
        let (rule, fill) = rule.expect("filet");
        assert_eq!(fill, t.edge_subtle());
        assert_eq!(rule.width(), 220.0, "pleine largeur");
        assert!((rule.top() - top - 8.0).abs() <= 0.5, "8 dessus : {}", rule.top() - top);
        assert!((bottom - rule.bottom() - 8.0).abs() <= 0.5, "8 dessous : {}", bottom - rule.bottom());
    }

    /// Colonne de 220 et page de 696 dans les calqués ; 264 et 660 ailleurs ; filet d'un point au bord droit de la colonne.
    #[test]
    fn layout_follows_the_client_in_calque_presets() {
        use crate::theme::Preset;
        let full = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(2400.0, 900.0));
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!((user_nav_width(&t), page_width(&t)), (220.0, 696.0), "{p:?}");
            let z = layout_for(full, user_nav_width(&t), &t);
            assert_eq!((z.nav.width(), z.page.width()), (220.0, 696.0), "{p:?}");
        }
        for p in [Preset::Rouille, Preset::Minuit] {
            let t = p.tokens();
            assert_eq!((user_nav_width(&t), page_width(&t)), (264.0, 660.0), "{p:?}");
            let z = layout_for(full, user_nav_width(&t), &t);
            assert_eq!((z.nav.width(), z.page.width()), (264.0, 660.0), "{p:?}");
        }
    }
    /// Espace ajouté par `page_end` dans une fenêtre de `width` de large, avec l'écart
    /// d'egui qu'il porte déjà (celui du thème : le test ne le suppose pas).
    fn page_end_gap_and_spacing(p: crate::theme::Preset, width: f32) -> (f32, f32) {
        let t = p.tokens();
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        remember(&ctx, &t);
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 800.0))), ..Default::default() };
        let mut out = (0.0, 0.0);
        let mut done = ctx.run_ui(raw, |ui| {
            let before = ui.cursor().top();
            page_end(ui);
            out = (ui.cursor().top() - before + ui.spacing().item_spacing.y, ui.spacing().item_spacing.y);
        });
        done.textures_delta.clear();
        out
    }

    fn page_end_gap(p: crate::theme::Preset, width: f32) -> f32 {
        page_end_gap_and_spacing(p, width).0
    }

    /// Sous le dernier réglage : 64 dans une fenêtre de 1080 de large ou plus, 80 en dessous
    /// (calqués) ; rien ailleurs.
    #[test]
    fn page_end_leaves_64_or_80_below_the_last_setting() {
        use crate::theme::Preset;
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
            assert!((page_end_gap(p, 1400.0) - 64.0).abs() < 0.01, "{p:?} : {}", page_end_gap(p, 1400.0));
            assert!((page_end_gap(p, 1080.0) - 64.0).abs() < 0.01, "{p:?}");
            assert!((page_end_gap(p, 900.0) - 80.0).abs() < 0.01, "{p:?}");
        }
        let (gap, spacing) = page_end_gap_and_spacing(Preset::Rouille, 1400.0);
        assert_eq!(gap, spacing, "seul l'écart d'egui, comme avant");
    }
}
