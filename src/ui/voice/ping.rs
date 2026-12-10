// Adapté de Serein (crates/ui/src/voice_latency.rs), © 2026 Serein contributors,
// MIT OR Apache-2.0, repris sous MIT.
//! Latence de la connexion vocale : le texte du panneau se survole (dernière
//! valeur) et se clique (graphique des dernières mesures, moyenne, dernière).
//! Les couleurs viennent du thème.

use crate::i18n::table::voice::{f as vf, t as vt};
use crate::i18n::Lang;
use crate::state::voice::{E2ee, PingHistory, PING_SAMPLES};
use crate::theme::Tokens;
use eframe::egui::{self, Align2, FontId, Pos2, Sense, Shape, Stroke, Ui};

/// Largeur du menu surgissant.
const POPUP_WIDTH: f32 = 260.0;
/// Hauteur du graphique.
const GRAPH_HEIGHT: f32 = 88.0;

/// Plus haute graduation de l'axe : la centaine au-dessus de la mesure la plus
/// haute, 100 ms au moins.
pub(in crate::ui) fn axis_max(samples: &[u16]) -> u32 {
    let top = samples.iter().copied().max().map_or(0, u32::from).max(100);
    top.div_ceil(100) * 100
}

/// Place d'une mesure sur le graphique : abscisse et ordonnée de 0 à 1 (0 en
/// bas). Le graphique se remplit de la droite vers la gauche.
pub(in crate::ui) fn plot_point(index: usize, len: usize, ms: u16, max: u32) -> (f32, f32) {
    let x = (PING_SAMPLES - len.min(PING_SAMPLES) + index) as f32 / (PING_SAMPLES - 1) as f32;
    (x, f32::from(ms) / max.max(1) as f32)
}

/// Autres détails de la connexion, montrés dans la bulle.
pub(in crate::ui) struct Details {
    /// Hôte du serveur vocal.
    pub host: Option<std::sync::Arc<str>>,
    /// Part de mes paquets de son perdue au dernier rapport (dixièmes de %), si un rapport est arrivé.
    pub loss: Option<u16>,
    /// État du chiffrement de bout en bout (DAVE).
    pub e2ee: E2ee,
}

/// Le texte de latence `text` (déjà écrit), survolable et cliquable.
pub(in crate::ui) fn label(ui: &mut Ui, t: &Tokens, lang: Lang, text: String, history: &PingHistory, details: &Details) {
    let resp = ui.add(egui::Label::new(egui::RichText::new(text).small().color(t.colors.muted)).sense(Sense::click()).selectable(false));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = match history.last() {
        Some(last) => resp.on_hover_text(vf::ping(lang, last)),
        None => resp,
    };
    egui::Popup::menu(&resp).width(POPUP_WIDTH).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(POPUP_WIDTH);
        ui.label(egui::RichText::new(vt::PING_TITLE.get(lang)).family(crate::ui::fonts::demi()).color(t.colors.text_strong));
        ui.separator();
        if let (Some(last), Some(average)) = (history.last(), history.average()) {
            graph(ui, t, history.samples());
            ui.label(vf::ping_average(lang, average));
            ui.label(vf::ping_last(lang, last));
        } else {
            ui.label(vt::PING_PENDING.get(lang));
        }
        // Lignes longues : à gauche, sans l'étirement du menu (qui espacerait les mots).
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            if let Some(host) = &details.host {
                ui.label(vf::ping_host(lang, &**host));
            }
            if let Some(loss) = details.loss {
                ui.label(vf::ping_loss(lang, loss_percent(lang, loss)));
            }
            ui.label(e2ee_text(details.e2ee).get(lang));
        });
        ui.label(egui::RichText::new(vt::PING_NOTE.get(lang)).small().color(t.colors.muted));
    });
}

/// Part perdue écrite en pourcentage à une décimale (virgule en français).
pub(in crate::ui) fn loss_percent(lang: Lang, tenths: u16) -> String {
    let sep = if lang == Lang::Fr { ',' } else { '.' };
    format!("{}{sep}{}", tenths / 10, tenths % 10)
}

/// Ligne de l'état du chiffrement de bout en bout.
fn e2ee_text(e: E2ee) -> crate::i18n::Text {
    match e {
        E2ee::On => vt::PING_E2EE_ON,
        E2ee::Pending => vt::PING_E2EE_PENDING,
        E2ee::Off => vt::PING_E2EE_OFF,
    }
}

/// Courbe des mesures, axe gradué à 0, à la moitié et au maximum.
fn graph(ui: &mut Ui, t: &Tokens, samples: &[u16]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), GRAPH_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, t.r_control(), t.colors.bg3);
    let plot = rect.shrink(8.0);
    let right = plot.right() - 36.0;
    let max = axis_max(samples);
    for (fraction, value) in [(0.0, max), (0.5, max / 2), (1.0, 0)] {
        let y = egui::lerp(plot.top()..=plot.bottom(), fraction);
        painter.hline(plot.left()..=right, y, Stroke::new(1.0, t.colors.muted.gamma_multiply(0.3)));
        painter.text(Pos2::new(plot.right(), y), Align2::RIGHT_CENTER, value.to_string(), FontId::proportional(t.typography.small), t.colors.muted);
    }
    let points: Vec<Pos2> = samples
        .iter()
        .enumerate()
        .map(|(i, &ms)| {
            let (x, y) = plot_point(i, samples.len(), ms, max);
            Pos2::new(egui::lerp(plot.left()..=right, x), plot.bottom() - y * plot.height())
        })
        .collect();
    if let [point] = points.as_slice() {
        painter.circle_filled(*point, 2.0, t.colors.accent);
    } else {
        painter.add(Shape::line(points, Stroke::new(1.5, t.colors.accent)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_perte_s_ecrit_a_une_decimale() {
        assert_eq!(loss_percent(Lang::Fr, 0), "0,0");
        assert_eq!(loss_percent(Lang::Fr, 25), "2,5");
        assert_eq!(loss_percent(Lang::En, 1000), "100.0");
    }

    #[test]
    fn l_axe_monte_a_la_centaine_au_dessus() {
        assert_eq!(axis_max(&[]), 100);
        assert_eq!(axis_max(&[20, 99]), 100);
        assert_eq!(axis_max(&[100]), 100);
        assert_eq!(axis_max(&[101]), 200);
        assert_eq!(axis_max(&[30, 250, 40]), 300);
    }

    #[test]
    fn le_graphique_se_remplit_de_la_droite() {
        // Une seule mesure : tout à droite ; 60 mesures : de bord à bord.
        assert_eq!(plot_point(0, 1, 50, 100), (1.0, 0.5));
        assert_eq!(plot_point(0, PING_SAMPLES, 0, 100).0, 0.0);
        assert_eq!(plot_point(PING_SAMPLES - 1, PING_SAMPLES, 100, 100), (1.0, 1.0));
    }
}
