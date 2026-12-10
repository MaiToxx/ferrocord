//! Réactions émoji en vocal : choix d'une réaction à envoyer (barre d'appel,
//! panneau vocal) et émoji flottant 3 s au-dessus de la tuile ou à côté du
//! nom de qui a réagi.
//!
//! Le dessin est propre à Ferrocord : l'émoji monte de quelques pixels et
//! s'efface sur son dernier tiers. Rien ne redemande d'image hors de la vue :
//! seul le dessin d'un émoji visible programme la suivante, et rien ne
//! tourne quand plus aucun émoji n'est montré.

use crate::state::calls::{EffectEmoji, REACTIONS, REACTION_SHOWN_MS};
use crate::theme::Tokens;
use crate::ui::emoji::Img;
use eframe::egui::{self, Rect, Sense, Vec2};
use std::time::Duration;

/// Intervalle entre deux images pendant qu'un émoji flotte.
const FRAME: Duration = Duration::from_millis(33);

/// Part de la durée pendant laquelle l'émoji reste pleinement opaque.
const SOLID: f32 = 2.0 / 3.0;

/// Montée et opacité d'un émoji de `age_ms` : (montée de 0 à 1, opacité de 0 à 1).
/// `animated` faux (animations réduites) : il ne monte pas et ne s'efface pas (opacité pleine,
/// un seul réveil le retire à la fin des 3 s : le rendu ne dépend pas d'un redessin fortuit).
pub(in crate::ui) fn phase(age_ms: i64, animated: bool) -> (f32, f32) {
    let k = (age_ms.max(0) as f32 / REACTION_SHOWN_MS as f32).clamp(0.0, 1.0);
    let rise = if animated { crate::ui::motion::ease_out(k) } else { 0.0 };
    let alpha = if !animated || k <= SOLID { 1.0 } else { ((1.0 - k) / (1.0 - SOLID)).clamp(0.0, 1.0) };
    (rise, alpha)
}

/// Image de l'émoji d'un effet (`None` : séquence inconnue de la table).
fn image(e: &EffectEmoji) -> Option<Img> {
    match e {
        EffectEmoji::Unicode(u) => crate::state::emoji::find(u).map(Img::Unicode),
        EffectEmoji::Custom { id, .. } => Some(Img::Custom(*id)),
    }
}

/// Rangée des réactions proposées : l'indice de celle qu'on vient de choisir. `enabled` faux
/// (une réaction part encore) : la rangée est grisée, aucun choix n'est pris.
pub(in crate::ui) fn picker(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, enabled: bool) -> Option<usize> {
    let side = t.typography.body * 1.6;
    let mut picked = None;
    ui.add_enabled_ui(enabled, |ui| ui.horizontal(|ui| {
        for (i, e) in REACTIONS.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side + t.spacing.item_y * 2.0), Sense::click());
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(rect, t.r_row(), t.colors.row_hover);
            }
            if let Some(img) = crate::state::emoji::find(e).map(Img::Unicode) {
                crate::ui::emoji::paint(ui, Rect::from_center_size(rect.center(), Vec2::splat(side)), img);
            }
            crate::ui::keys::focus_ring(ui, t, &resp);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {e}", crate::i18n::table::calls::t::REACT.get(lang))));
            if resp.clicked() {
                picked = Some(i);
            }
        }
    }));
    picked
}

/// Dessine l'émoji flottant d'une personne autour de `anchor` (le point d'où il part,
/// centré), `side` de côté. Rien hors de la vue ; sinon, demande l'image suivante.
pub(in crate::ui) fn float(ui: &egui::Ui, anchor: egui::Pos2, side: f32, emoji: &EffectEmoji, age_ms: i64) {
    let Some(img) = image(emoji) else { return };
    let animated = crate::ui::motion::level(ui.ctx()) != crate::ui::motion::Level::None;
    let (rise, alpha) = phase(age_ms, animated);
    let at = Rect::from_center_size(anchor - Vec2::new(0.0, rise * side * 1.2), Vec2::splat(side));
    if !ui.is_rect_visible(at) {
        return;
    }
    crate::ui::emoji::paint_faded(ui, at, img, alpha);
    // Animé : une image toutes les 33 ms. Sinon, un seul réveil, à la fin des 3 s.
    if animated {
        ui.ctx().request_repaint_after(FRAME);
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(u64::try_from(REACTION_SHOWN_MS - age_ms).unwrap_or(0)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_emoji_rises_then_fades_in_three_seconds() {
        assert_eq!(phase(0, true), (0.0, 1.0));
        let (rise, alpha) = phase(1_000, true);
        assert!(rise > 0.0 && alpha == 1.0);
        let (_, alpha) = phase(2_500, true);
        assert!(alpha > 0.0 && alpha < 1.0);
        assert_eq!(phase(REACTION_SHOWN_MS, true), (1.0, 0.0));
        // Animations réduites : il ne bouge pas et reste plein jusqu'à sa disparition.
        assert_eq!(phase(1_000, false).0, 0.0);
        assert_eq!(phase(2_900, false).1, 1.0);
    }

    #[test]
    fn every_proposed_reaction_has_an_image() {
        for e in REACTIONS {
            assert!(crate::state::emoji::find(e).is_some(), "{e}");
        }
    }
}
