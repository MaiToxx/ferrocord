//! Liste d'autocomplétion de la saisie (`@`, `#`, `:`), propre à Ferrocord : même comportement
//! clavier que `egui::CompletionPopup` (flèches, Tab et Entrée pour choisir, Échap pour fermer,
//! pris avant le champ de texte), mais des lignes dessinées ici, avec l'image de chaque
//! proposition (emoji, avatar du membre, icône du type de salon) et l'habillage du client dans les
//! préréglages calqués.
//!
//! Le calcul des propositions (`complete::suggest`) reste celui d'avant : cette fenêtre ne le
//! refait pas, elle reçoit les lignes déjà prêtes et ne les relit qu'au changement du mot.

use super::complete::Mark;
use crate::images::Images;
use crate::theme::Tokens;
use eframe::egui::{self, text::CCursor, text::CCursorRange, text::CharIndex, Color32, Event, Id, Key, LayerId, Popup, PopupKind, Rect, Sense, Ui};
use std::ops::Range;

/// Ligne de la liste : ce qui est montré, détail à droite, image, texte inséré (espace finale comprise).
pub(super) struct Row {
    pub label: String,
    pub detail: Option<&'static str>,
    pub mark: Mark,
    pub insert: String,
}

/// Mot en cours : le texte du champ et la place du mot qui finit au curseur (en caractères).
pub(super) struct Query<'a> {
    pub text: &'a str,
    pub word_range: Range<usize>,
}

/// Résultat d'une image : le champ, la ligne choisie (son rang dans la liste) et l'état de la liste.
pub(super) struct Out {
    pub text_edit: egui::text_edit::TextEditOutput,
    pub accepted: Option<usize>,
    pub is_open: bool,
}

/// Lignes montrées avant de défiler : toute la liste (8 propositions au plus).
const ROWS_SHOWN: f32 = super::complete::MAX_SUGGESTIONS as f32;
/// Côté de la place de l'image, écart avec le texte, écart minimal avec le détail.
const SLOT: f32 = 20.0;
const SLOT_GAP: f32 = 8.0;
const DETAIL_GAP: f32 = 16.0;

#[derive(Clone, Default)]
struct State {
    selected: usize,
    /// Mot pour lequel `selected` a été choisi : un autre mot ramène à la première ligne.
    selected_word: String,
    open: bool,
    /// Mot pour lequel Échap a fermé la liste : elle reste fermée tant qu'il ne change pas.
    dismissed_word: Option<String>,
}

/// Touches prises à la liste avant le champ de texte.
#[derive(Default)]
struct Keys {
    down: usize,
    up: usize,
    accept: bool,
    dismiss: bool,
}

/// Retire les appuis sur `key` sans touche de modification (Maj+Entrée reste au champ) et les compte.
fn take_plain(input: &mut egui::InputState, key: Key) -> usize {
    let mut count = 0;
    input.events.retain(|e| {
        let hit = matches!(e, Event::Key { key: k, modifiers, pressed: true, .. } if *k == key && modifiers.is_none());
        count += usize::from(hit);
        !hit
    });
    count
}

/// Place du mot qui finit au curseur : après le dernier blanc.
fn word_before(text: &str, cursor: usize) -> Range<usize> {
    let start = text.chars().take(cursor).enumerate().filter(|(_, c)| c.is_whitespace()).last().map_or(0, |(i, _)| i + 1);
    start..cursor
}

/// Rang choisi après `down` flèches vers le bas et `up` vers le haut, parmi `len` lignes.
fn moved(selected: usize, down: usize, up: usize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (selected + down + (len - up % len)) % len
}

/// Champ de texte et sa liste : `suggest` est appelée une fois par image, après le champ, et rend les
/// lignes du mot en cours (vide : pas de liste).
pub(super) fn show(ui: &mut Ui, id: Id, t: &Tokens, images: &Images, text_edit: egui::TextEdit<'_>, suggest: impl FnOnce(&Query<'_>) -> Vec<Row>) -> Out {
    let mut state: State = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    // Les touches de la liste sont prises avant le champ ; elles servent après lui, quand le texte
    // et le curseur sont connus.
    let mut keys = Keys::default();
    if state.open {
        ui.input_mut(|i| {
            keys.down = take_plain(i, Key::ArrowDown);
            keys.up = take_plain(i, Key::ArrowUp);
            for key in [Key::Enter, Key::Tab] {
                keys.accept |= take_plain(i, key) > 0;
            }
            keys.dismiss = take_plain(i, Key::Escape) > 0;
        });
    }
    let filter = text_edit.get_event_filter();
    let text_edit = text_edit.id(id).event_filter(egui::EventFilter { tab: filter.tab || state.open, escape: filter.escape || state.open, ..filter });
    // Cliquer dans la liste ne doit pas retirer le focus au champ.
    let popup_id = id.with("liste_propositions");
    let popup_layer = LayerId::new(PopupKind::Popup.order(), popup_id);
    let on_popup = state.open && ui.ctx().pointer_interact_pos().and_then(|p| ui.ctx().layer_id_at(p)) == Some(popup_layer);
    let surrender = ui.ctx().options(|o| o.input_options.surrender_focus_on);
    if on_popup {
        ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
    }
    let (output, text) = text_edit.show_returning_text(ui);
    ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender);
    let response = output.response.response.clone();
    let cursor = output.cursor_range.map_or_else(|| text.as_str().chars().count(), |r| r.primary.index.0);
    let word_range = word_before(text.as_str(), cursor);
    let char_range = CharIndex(word_range.start)..CharIndex(word_range.end);
    let word = text.char_range(char_range.clone()).to_owned();
    state.dismissed_word = dismissal(state.dismissed_word.take(), &word, keys.dismiss);
    let rows = if state.dismissed_word.as_deref() == Some(word.as_str()) { Vec::new() } else { suggest(&Query { text: text.as_str(), word_range: word_range.clone() }) };
    if state.selected_word != word {
        state.selected = 0;
        state.selected_word = word;
    }
    if !rows.is_empty() {
        state.selected = moved(state.selected, keys.down, keys.up, rows.len());
    }
    let mut accepted = (keys.accept && !rows.is_empty()).then_some(state.selected);
    // Pas de liste dans l'image du choix : pas d'éclair de propositions périmées.
    let is_open = response.has_focus() && !rows.is_empty() && accepted.is_none();
    let slot = rows.iter().any(|r| r.mark != Mark::None);
    let frame = popup_frame(t);
    let clicked = Popup::from_response(&response)
        .id(popup_id)
        .kind(PopupKind::Popup)
        .open(is_open)
        .align(egui::RectAlign::TOP_START)
        .align_alternatives(&[egui::RectAlign::TOP_START.flipped_y()])
        .width(response.rect.width())
        .frame(frame)
        .show(|ui| {
            let height = row_height(t) * ROWS_SHOWN;
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    let moving = ui.input(|i| i.pointer.is_moving());
                    let mut clicked = None;
                    for (i, row) in rows.iter().enumerate() {
                        let picked = i == state.selected;
                        let r = row_ui(ui, t, images, row, picked, slot);
                        if picked && (keys.down != keys.up) {
                            r.scroll_to_me(None);
                        }
                        if r.hovered() && moving {
                            state.selected = i;
                        }
                        if r.clicked() {
                            clicked = Some(i);
                        }
                    }
                    clicked
                })
                .inner
        })
        .and_then(|inner| inner.inner);
    if clicked.is_some() {
        accepted = clicked;
    }
    let accepted = accepted.filter(|i| *i < rows.len());
    if let Some(row) = accepted.and_then(|i| rows.get(i)) {
        text.delete_char_range(char_range.clone());
        let mut at = CCursor::new(char_range.start);
        text.insert_text_at(&mut at, &row.insert, usize::MAX);
        let mut edit_state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        edit_state.cursor.set_char_range(Some(CCursorRange::one(at)));
        edit_state.store(ui.ctx(), id);
        state.dismissed_word = None;
        state.selected = 0;
    }
    state.open = is_open;
    ui.data_mut(|d| d.insert_temp(id, state));
    Out { text_edit: output, accepted, is_open }
}

/// Mot dont la liste reste fermée : Échap retient le mot en cours ; dès que le mot diffère, le rejet est
/// oublié (le même mot retapé plus tard rouvre donc la liste).
fn dismissal(prev: Option<String>, word: &str, escape: bool) -> Option<String> {
    if escape {
        Some(word.to_owned())
    } else {
        prev.filter(|w| w == word)
    }
}

/// Hauteur d'une ligne : 16 d'interligne et 8 de marge de chaque côté dans le client.
fn row_height(t: &Tokens) -> f32 {
    if t.calque() { 16.0 + 2.0 * 8.0 } else { t.spacing.member_row }
}

/// Cadre de la fenêtre : la surface haute du client, coins du haut arrondis de 5 et ceux du bas droits
/// (elle est posée sur la saisie) dans les préréglages calqués ; le menu du thème ailleurs.
fn popup_frame(t: &Tokens) -> egui::Frame {
    if t.calque() {
        egui::Frame::new()
            .fill(t.window_fill())
            .stroke(egui::Stroke::new(t.border().width, t.edge_subtle()))
            .corner_radius(egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 })
            .inner_margin(egui::Margin::same(8))
            .shadow(t.shadow(crate::theme::Elevation::Menu))
    } else {
        egui::Frame::new().fill(t.colors.menu_bg).stroke(t.border()).corner_radius(t.r_embed()).inner_margin(egui::Margin::same(4)).shadow(t.shadow(crate::theme::Elevation::Menu))
    }
}

/// Fond de la ligne choisie : le survol du client, la sélection du thème ailleurs.
pub(super) fn picked_fill(t: &Tokens) -> Color32 {
    if t.calque() { t.colors.hover } else { t.colors.selected }
}

/// Une ligne : image, texte (14 en graisse moyenne dans le client) et détail discret à droite.
fn row_ui(ui: &mut Ui, t: &Tokens, images: &Images, row: &Row, picked: bool, slot: bool) -> egui::Response {
    let calque = t.calque();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_height(t)), Sense::click());
    let pad = if calque { 8.0 } else { t.spacing.item_x };
    if ui.is_rect_visible(rect) {
        if picked {
            ui.painter().rect_filled(rect, if calque { egui::CornerRadius::same(3) } else { t.r_row() }, picked_fill(t));
        }
        let font = if calque { crate::ui::fonts::medium_font(14.0) } else { egui::TextStyle::Body.resolve(ui.style()) };
        let mut x = rect.left() + pad;
        if slot {
            let at = Rect::from_min_size(egui::pos2(x, rect.center().y - SLOT / 2.0), egui::vec2(SLOT, SLOT));
            paint_mark(ui, t, images, row, at);
            x += SLOT + SLOT_GAP;
        }
        let right = rect.right() - pad;
        let detail = row.detail.map(|d| ui.painter().layout_no_wrap(d.to_owned(), egui::FontId::proportional(if calque { 14.0 } else { t.typography.small }), t.colors.muted));
        let room = right - x - detail.as_ref().map_or(0.0, |d| d.size().x + DETAIL_GAP);
        let mut job = egui::text::LayoutJob::simple_singleline(row.label.clone(), font, t.colors.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(1.0));
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, t.colors.text);
        if let Some(d) = detail {
            ui.painter().galley(egui::pos2(right - d.size().x, rect.center().y - d.size().y / 2.0), d, t.colors.muted);
        }
    }
    let name = match row.detail {
        Some(d) => format!("{}, {d}", row.label),
        None => row.label.clone(),
    };
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, &name));
    resp
}

/// Image de la ligne dans sa place de 20 : emoji, avatar ou icône de 16 au centre.
fn paint_mark(ui: &Ui, t: &Tokens, images: &Images, row: &Row, at: Rect) {
    match row.mark {
        Mark::None => {}
        Mark::Unicode(u) => super::emoji::paint(ui, at, super::emoji::Img::Unicode(u)),
        Mark::Custom { id, animated } => super::emoji::paint(ui, at, super::emoji::Img::custom(id, animated)),
        Mark::Member(id) => {
            let base = super::profile::hub(ui.ctx()).and_then(|hub| hub.lock().user(id).map(|u| u.avatar)).unwrap_or_else(|| crate::state::model::Avatar::default_for(id));
            // Comme dans les messages : l'avatar du serveur affiché s'il y en a un.
            let avatar = super::cosmetics::author(ui.ctx(), id).avatar(id, &base);
            super::util::paint_avatar(ui, images, t, at, &avatar, row.label.trim_start_matches('@'));
        }
        Mark::Channel(icon) => crate::theme::icons::paint(icon, ui.painter(), Rect::from_center_size(at.center(), egui::Vec2::splat(16.0)), t.colors.muted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_ends_at_the_cursor() {
        assert_eq!(word_before("", 0), 0..0);
        assert_eq!(word_before("salut @Mo", 9), 6..9);
        assert_eq!(word_before("salut @Mo", 6), 6..6);
        assert_eq!(word_before("héllo wörld", 11), 6..11);
    }

    /// Habillage du client dans les quatre calqués : surface haute, coins du haut de 5 et du bas droits,
    /// ligne choisie sur le gris de survol ; le texte et le détail restent lisibles (4,5:1) sur la fenêtre,
    /// sur la ligne choisie et sur un fond teinté posé dessus.
    #[test]
    fn the_list_is_dressed_like_the_client_and_stays_legible() {
        use crate::theme::{contrast_ratio, over, Preset, MIN_TEXT};
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let frame = popup_frame(&t);
            assert_eq!(frame.fill, t.window_fill(), "{}", p.key());
            assert_eq!(frame.corner_radius, egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, "{}", p.key());
            assert_eq!((picked_fill(&t), row_height(&t)), (t.colors.hover, 32.0), "{}", p.key());
            let ground = t.window_fill();
            for (name, bg) in [("fenêtre", ground), ("ligne choisie", over(t.colors.hover, ground)), ("fond teinté", over(t.tint_subtle(), ground))] {
                for (what, ink) in [("texte", t.colors.text), ("détail", t.colors.muted)] {
                    let ratio = contrast_ratio(ink, bg);
                    assert!(ratio >= MIN_TEXT, "{} : {what} sur {name} {ratio:.2}", p.key());
                }
            }
        }
        // Hors calque : le menu du thème.
        let old = crate::theme::Preset::Rouille.tokens();
        assert_eq!(popup_frame(&old).fill, old.colors.menu_bg);
    }

    /// Échap ferme la liste pour le mot en cours ; un autre mot l'oublie, et le même mot retapé la rouvre.
    #[test]
    fn escape_is_forgotten_when_the_word_changes() {
        let mut state = dismissal(None, ":smi", true);
        assert_eq!(state.as_deref(), Some(":smi"));
        state = dismissal(state, ":smi", false);
        assert_eq!(state.as_deref(), Some(":smi"), "même mot : reste fermée");
        state = dismissal(state, "", false);
        assert_eq!(state, None, "autre mot : rejet oublié");
        state = dismissal(state, ":smi", false);
        assert_ne!(state.as_deref(), Some(":smi"), "même mot retapé : la liste se rouvre");
    }

    #[test]
    fn selection_wraps_around_in_both_directions() {
        assert_eq!(moved(0, 1, 0, 3), 1);
        assert_eq!(moved(2, 1, 0, 3), 0);
        assert_eq!(moved(0, 0, 1, 3), 2);
        assert_eq!(moved(1, 0, 4, 3), 0);
        assert_eq!(moved(0, 0, 0, 0), 0);
    }
}
