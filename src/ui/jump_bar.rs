//! Barres « mentions » et « non-lus » posées en haut ou en bas d'une liste défilante (rail des
//! serveurs, colonne des salons et des conversations) quand ce qu'elles annoncent est hors de la vue.
//!
//! Aucun parcours de plus : les lignes qui se dessinent déjà (ou qui se contentent de réserver leur
//! place) disent ici, seulement si elles sont hors de la vue et non lues, où elles sont. La zone retient
//! pour chaque bord (au-dessus, au-dessous) la plus proche de la vue, mention d'abord, dans une petite
//! structure `Copy`. Après la zone, la barre se peint par-dessus la liste (elle ne prend la place ni
//! les clics de personne hors de son propre rectangle) ; un clic garde le rectangle visé, et l'image
//! suivante fait défiler la zone jusqu'à lui, centré.

use crate::i18n::{table::a11y::t as ax, Lang};
use crate::theme::Tokens;
use eframe::egui::{self, Align, CornerRadius, Id, Rect, Sense, Vec2};

/// Écart entre la barre et le bord de la vue.
const MARGIN: f32 = 6.0;
/// Marge de chaque côté du texte.
const PAD: f32 = 12.0;

/// De quel côté de la vue est une ligne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Above,
    Below,
}

/// Côté d'un rectangle par rapport à la vue, `None` s'il y est au moins en partie.
pub(super) fn side(view: Rect, rect: Rect) -> Option<Side> {
    if rect.bottom() <= view.top() {
        Some(Side::Above)
    } else if rect.top() >= view.bottom() {
        Some(Side::Below)
    } else {
        None
    }
}

/// Ce qui est caché d'un côté : la ligne la plus proche de la vue qui porte une mention, et celle qui
/// est seulement non lue.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Edge {
    pub mention: Option<Rect>,
    pub unread: Option<Rect>,
}

impl Edge {
    /// Ce que la barre de ce côté annonce : les mentions d'abord (`true`), sinon les non-lus.
    pub(super) fn pick(&self) -> Option<(bool, Rect)> {
        self.mention.map(|r| (true, r)).or_else(|| self.unread.map(|r| (false, r)))
    }
}

/// Les deux bords d'une zone, remplis pendant l'image.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Scan {
    pub above: Edge,
    pub below: Edge,
}

impl Scan {
    /// Retient `rect` (hors de la vue, de ce côté) s'il est plus proche de la vue que celui déjà gardé.
    pub(super) fn add(&mut self, side: Side, rect: Rect, unread: bool, mention: bool) {
        let edge = if side == Side::Above { &mut self.above } else { &mut self.below };
        let closer = |old: Option<Rect>| old.is_none_or(|o| if side == Side::Above { rect.bottom() > o.bottom() } else { rect.top() < o.top() });
        if mention && closer(edge.mention) {
            edge.mention = Some(rect);
        }
        if unread && !mention && closer(edge.unread) {
            edge.unread = Some(rect);
        }
    }
}

/// Zone de la colonne des salons et des conversations.
pub(super) fn channels_id() -> Id {
    Id::unique("ferrocord-sauts-salons")
}

/// Zone du rail des serveurs.
pub(super) fn rail_id() -> Id {
    Id::unique("ferrocord-sauts-rail")
}

/// Rectangle visé par un clic, à joindre à la zone à l'image suivante.
#[derive(Clone, Copy)]
struct Pending(Rect);

impl Default for Pending {
    fn default() -> Self {
        Pending(Rect::NOTHING)
    }
}

/// Début d'image d'une zone : repart d'un balayage vide, et rend le rectangle visé par un clic de
/// l'image d'avant, que la zone doit rejoindre (`ui.scroll_to_rect`) dès son premier instant.
pub(super) fn begin(ctx: &egui::Context, area: Id) -> Option<Rect> {
    ctx.data_mut(|d| {
        d.remove_temp::<Scan>(area);
        let p = d.get_temp::<Pending>(area.with("visee")).map(|p| p.0);
        d.remove_temp::<Pending>(area.with("visee"));
        p
    })
}

/// À poser en tête de la zone : la rejoint si un clic l'a demandé.
pub(super) fn follow(ui: &mut egui::Ui, target: Option<Rect>) {
    if let Some(r) = target {
        ui.scroll_to_rect(r, Some(Align::Center));
    }
}

/// Une ligne hors de la vue, non lue ou mentionnée : à retenir pour la barre de son côté.
pub(super) fn note(ui: &egui::Ui, area: Id, side: Side, rect: Rect, unread: bool, mention: bool) {
    if unread || mention {
        ui.data_mut(|d| d.get_temp_mut_or_default::<Scan>(area).add(side, rect, unread, mention));
    }
}

/// Après la zone : peint les barres du haut et du bas dans `view`, et garde le clic. `compact` : libellés
/// courts (le rail est étroit) ; le nom lu par les lecteurs d'écran est toujours le long.
pub(super) fn show(ui: &mut egui::Ui, area: Id, view: Rect, t: &Tokens, lang: Lang, compact: bool) {
    let Some(scan) = ui.data(|d| d.get_temp::<Scan>(area)) else { return };
    for (side, edge) in [(Side::Above, scan.above), (Side::Below, scan.below)] {
        let Some((mention, target)) = edge.pick() else { continue };
        let (long, short) = if mention { (ax::JUMP_MENTIONS, ax::JUMP_MENTIONS_SHORT) } else { (ax::JUMP_UNREAD, ax::JUMP_UNREAD_SHORT) };
        let (long, text) = (long.get(lang), if compact { short.get(lang) } else { long.get(lang) });
        let look = t.jump_bar(mention);
        let galley = ui.painter().layout_no_wrap(text.to_string(), super::fonts::demi_font(t.typography.small), look.ink);
        let size = Vec2::new((galley.size().x + 2.0 * PAD).min((view.width() - 2.0 * MARGIN).max(0.0)), look.height);
        let top = if side == Side::Above { view.top() + MARGIN } else { view.bottom() - MARGIN - size.y };
        let rect = Rect::from_min_size(egui::pos2(view.center().x - size.x / 2.0, top), size);
        let resp = ui.interact(rect, area.with(("saut", side == Side::Above)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, long));
        let p = ui.painter();
        let radius = CornerRadius::same(look.radius);
        p.add(look.shadow.as_shape(rect, radius));
        p.rect(rect, radius, look.fill, look.stroke, egui::StrokeKind::Inside);
        // Un libellé plus large que la barre (police plus large, rail de 72) est coupé à son bord.
        p.with_clip_rect(rect).galley(rect.center() - galley.size() / 2.0, galley, look.ink);
        super::keys::focus_ring(ui, t, &resp);
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(area.with("visee"), Pending(target)));
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(top: f32) -> Rect {
        Rect::from_min_size(egui::pos2(0.0, top), egui::vec2(40.0, 40.0))
    }

    /// Hors de la vue, de chaque côté ; en partie dedans : dedans.
    #[test]
    fn side_of_a_row() {
        let view = Rect::from_min_max(egui::pos2(0.0, 100.0), egui::pos2(40.0, 300.0));
        assert_eq!(side(view, rect(40.0)), Some(Side::Above));
        assert_eq!(side(view, rect(300.0)), Some(Side::Below));
        assert_eq!(side(view, rect(80.0)), None, "à moitié visible");
        assert_eq!(side(view, rect(260.0)), None);
    }

    /// Mention d'abord, puis non-lu ; la ligne la plus proche de la vue de chaque côté.
    #[test]
    fn nearest_mention_then_unread() {
        let mut s = Scan::default();
        s.add(Side::Above, rect(0.0), true, false);
        s.add(Side::Above, rect(40.0), true, false);
        s.add(Side::Above, rect(10.0), false, true);
        s.add(Side::Above, rect(20.0), false, true);
        assert_eq!(s.above.unread, Some(rect(40.0)), "le plus proche du haut de la vue : le plus bas");
        assert_eq!(s.above.mention, Some(rect(20.0)));
        assert_eq!(s.above.pick(), Some((true, rect(20.0))), "la mention passe devant");
        s.add(Side::Below, rect(500.0), true, false);
        s.add(Side::Below, rect(400.0), true, false);
        assert_eq!(s.below.pick(), Some((false, rect(400.0))));
        assert_eq!(Scan::default().above.pick(), None);
    }
}
