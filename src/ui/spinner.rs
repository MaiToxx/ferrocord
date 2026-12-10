//! Indicateur de chargement sobre (lot C9) : le même dessin que
//! `egui::Spinner`, mais redessiné au plus [`FPS`] fois par seconde. Celui
//! d'egui demande une image à chaque image, soit 120 à 240 images par
//! seconde sur un écran rapide, et toute l'interface est redessinée à
//! chacune pendant le chargement. C'est le seul indicateur de l'interface
//! (un essai le garde). Animations réduites ou coupées, il ne tourne pas et
//! ne demande aucune image.

use eframe::egui::{self, emath::lerp, vec2, Pos2, Sense, Shape, Stroke};
use std::time::Duration;

/// Images par seconde de l'animation : assez pour qu'elle reste fluide à l'œil.
pub const FPS: u64 = 25;

/// Arc dessiné quand rien ne bouge (degrés) : trois quarts de tour, ouvert en haut à droite.
const STILL: (f64, f64) = (0.0, 270.0);

/// Dessine l'indicateur (taille : `interact_size` du style, comme egui).
pub(super) fn spinner(ui: &mut egui::Ui) -> egui::Response {
    let color = ui.visuals().strong_text_color();
    tinted(ui, color)
}

/// Le même indicateur, de la couleur `color`.
pub(super) fn tinted(ui: &mut egui::Ui, color: egui::Color32) -> egui::Response {
    let size = ui.style().spacing.interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::Role::ProgressIndicator));
    if ui.is_rect_visible(rect) {
        let radius = (rect.height().min(rect.width()) * 0.5) - 2.0;
        let n_points = (radius.round() as u32).clamp(8, 128);
        let (start_angle, end_angle) = if super::motion::get(ui.ctx()).level == super::motion::Level::None {
            // « Réduire les animations », cran « aucune » : arc fixe, aucune image demandée.
            (STILL.0.to_radians(), STILL.1.to_radians())
        } else {
            // Fenêtre inactive : même cadence que les points d'écriture (12 images par seconde).
            let ms = if super::motion::idle(ui.ctx()) { super::motion::dur::IDLE_FRAME_MS } else { 1000 / FPS };
            ui.ctx().request_repaint_after(crate::rendu::cadence::wake_after(Duration::from_millis(ms)));
            // Temps arrondi au pas de l'animation : une image due à autre chose
            // (souris) ne la fait pas avancer plus vite.
            let step = ms as f64 / 1000.0;
            let time = (ui.input(|i| i.time) / step).floor() * step;
            let start_angle = time * std::f64::consts::TAU;
            (start_angle, start_angle + 240f64.to_radians() * time.sin())
        };
        let points: Vec<Pos2> = (0..n_points)
            .map(|i| {
                let angle = lerp(start_angle..=end_angle, i as f64 / n_points as f64);
                let (sin, cos) = angle.sin_cos();
                rect.center() + radius * vec2(cos as f32, sin as f32)
            })
            .collect();
        ui.painter().add(Shape::line(points, Stroke::new(3.0, color)));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// L'indicateur ne demande pas d'image immédiate, seulement après le pas de l'animation.
    #[test]
    fn asks_for_a_frame_per_step_not_every_frame() {
        let ctx = egui::Context::default();
        crate::ui::motion::set(&ctx, crate::ui::motion::Motion::default().with_level(crate::ui::motion::Level::Full));
        let mut delays = Vec::new();
        for i in 0..6 {
            let input = egui::RawInput { time: Some(f64::from(i) * 0.01), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                spinner(ui);
            });
            out.textures_delta.clear();
            delays.push(out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay));
        }
        // Les premières images, egui en demande lui-même (atlas, mise en page).
        for d in delays.into_iter().skip(3) {
            let d = d.expect("fenêtre principale");
            assert!(d >= Duration::from_millis(1000 / FPS - 2), "{d:?}");
            // Calé sur la grille commune des animations : moins de 20 ms de plus.
            assert!(d < Duration::from_millis(1000 / FPS) + crate::rendu::cadence::GRID, "{d:?}");
        }
    }

    /// Fenêtre inactive : réveil d'au moins 66 ms, comme les points d'écriture.
    #[test]
    fn beats_slower_when_no_window_is_active() {
        let ctx = egui::Context::default();
        crate::ui::motion::set(&ctx, crate::ui::motion::Motion::default().with_level(crate::ui::motion::Level::Full).in_window(false));
        let mut delays = Vec::new();
        for i in 0..6 {
            let input = egui::RawInput { time: Some(f64::from(i) * 0.01), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                spinner(ui);
            });
            out.textures_delta.clear();
            delays.push(out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay));
        }
        for d in delays.into_iter().skip(3) {
            let d = d.expect("fenêtre principale");
            assert!(d >= Duration::from_millis(66), "{d:?}");
        }
    }

    /// Animations réduites ou coupées (niveau « aucune », celui d'un contexte
    /// jamais réglé) : le même dessin d'une image à l'autre, et aucune image demandée.
    #[test]
    fn stands_still_when_animations_are_off() {
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for i in 0..6 {
            let input = egui::RawInput { time: Some(f64::from(i) * 0.37), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                spinner(ui);
            });
            out.textures_delta.clear();
            let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).expect("fenêtre principale");
            seen.push((delay, format!("{:?}", out.shapes)));
        }
        // Les premières images, egui en demande lui-même (atlas, mise en page).
        let (_, first) = &seen[3];
        assert!(first.contains("Path"), "l'indicateur reste dessiné : {first}");
        for (delay, shapes) in seen.iter().skip(3) {
            assert!(*delay >= Duration::from_secs(3600), "aucune image demandée : {delay:?}");
            assert_eq!(shapes, first, "dessin immobile");
        }
    }

    /// La roue d'egui (une image demandée à chaque image, soit toute
    /// l'interface redessinée à la cadence de l'écran) ne sert nulle part
    /// dans l'interface : seule celle de ce fichier.
    #[test]
    fn the_egui_spinner_is_not_used_in_the_interface() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("dossier des sources").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && path.file_name().is_some_and(|n| n != "spinner.rs") {
                    let text = std::fs::read_to_string(&path).expect("source lisible");
                    for (n, line) in text.lines().enumerate() {
                        if line.contains(".spinner()") || line.contains("Spinner::new") {
                            found.push(format!("{}:{}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "roue d'egui encore appelée (utiliser `crate::ui::spinner::spinner`) : {found:#?}");
    }
}
