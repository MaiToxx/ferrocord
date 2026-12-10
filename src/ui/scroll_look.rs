//! Barres de défilement des préréglages calqués : egui lit le style de défilement du `ui` qui pose la
//! zone, sans réglage par zone. Les deux styles (fin pour les colonnes, large pour la discussion)
//! sont donc construits une fois au changement de thème, gardés dans le contexte en `Arc`, puis
//! posés sur le `ui` le temps d'une zone : à chaque image, des clones d'`Arc` seulement, aucun clone
//! de `Style`. Hors calque, rien ne change (`begin` rend `None`).
//!
//! Les styles sont figés par `install` : ils ne suivent pas les retouches ultérieures du style
//! global (mode mobile, réglages locaux). Sans effet aujourd'hui : la zone ne lit que
//! `spacing.scroll` et les visuels, et son contenu reprend le style normal (y compris
//! `scroll_animation` pour `scroll_to_rect`).

use crate::theme::{ScrollKind, Tokens};
use eframe::egui::{self, Id};
use std::sync::Arc;

/// Les deux styles prêts, `None` hors calque.
#[derive(Clone, Default)]
struct Looks {
    thin: Option<Arc<egui::Style>>,
    chat: Option<Arc<egui::Style>>,
}

fn looks_id() -> Id {
    Id::unique("ferrocord-scroll-looks")
}

/// Construit les styles d'après le style courant du contexte (à appeler après `Tokens::apply`).
pub(super) fn install(ctx: &egui::Context, t: &Tokens) {
    let base = ctx.global_style();
    let looks = Looks {
        thin: t.scroll_style(&base, ScrollKind::Thin).map(Arc::new),
        chat: t.scroll_style(&base, ScrollKind::Chat).map(|mut s| {
            // Pas d'élastique au bord : egui le calcule avec les bornes de l'image précédente et
            // ramènerait la vue vers l'ancien bas quand le contenu change.
            s.spacing.scroll.kinetic.rubber_band = false;
            Arc::new(s)
        }),
    };
    ctx.data_mut(|d| d.insert_temp(looks_id(), looks));
}

/// Style normal du `ui`, gardé pendant qu'une zone de défilement porte le style des barres.
pub(super) struct Normal(Option<Arc<egui::Style>>);

/// Pose le style des barres du client sur `ui` pour la zone qui suit. À appeler juste avant
/// `ScrollArea::show` ; `inside` dans son contenu, `end` après elle.
pub(super) fn begin(ui: &mut egui::Ui, kind: ScrollKind) -> Normal {
    let Some(looks) = ui.ctx().data(|d| d.get_temp::<Looks>(looks_id())) else { return Normal(None) };
    let Some(bars) = (if kind == ScrollKind::Chat { looks.chat } else { looks.thin }) else { return Normal(None) };
    let normal = ui.style().clone();
    ui.set_style(bars);
    Normal(Some(normal))
}

impl Normal {
    /// Un style de barres est posé (thème calqué).
    pub(super) fn is_set(&self) -> bool {
        self.0.is_some()
    }
}

/// Bas de piste laissé libre dans la discussion (valeur relevée sur le client).
pub(super) const CHAT_TRACK_BOTTOM: f32 = 36.0;
/// Bas de piste laissé libre dans la colonne des salons et des MP (valeur relevée sur le client).
pub(super) const COLUMN_TRACK_BOTTOM: f32 = 16.0;

impl Normal {
    /// Rectangle de la piste, raccourci de `bottom` en bas, à donner à `ScrollArea::scroll_bar_rect`
    /// (calqués seulement ; `None` ailleurs : la piste garde alors la hauteur de la zone).
    pub(super) fn track(&self, area: egui::Rect, bottom: f32) -> Option<egui::Rect> {
        self.is_set().then(|| egui::Rect::from_min_max(area.min, egui::pos2(area.right(), (area.bottom() - bottom).max(area.top()))))
    }
}

/// Dans le contenu de la zone : retour au style normal.
pub(super) fn inside(ui: &mut egui::Ui, normal: &Normal) {
    if let Some(n) = &normal.0 {
        ui.set_style(n.clone());
    }
}

/// Après la zone : le `ui` parent retrouve son style.
pub(super) fn end(ui: &mut egui::Ui, normal: Normal) {
    if let Some(n) = normal.0 {
        ui.set_style(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;

    fn ctx_for(p: Preset) -> (egui::Context, Tokens) {
        let ctx = egui::Context::default();
        let t = p.tokens();
        t.apply(&ctx);
        install(&ctx, &t);
        (ctx, t)
    }

    /// Calqués : la zone voit des barres flottantes de 4 (8 pour la discussion) ; son contenu et
    /// le `ui` parent gardent le style normal, sans cloner de `Style` (les `Arc` sont les mêmes).
    #[test]
    fn bars_apply_to_the_area_only() {
        let (ctx, _) = ctx_for(Preset::Sombre);
        let mut seen = None;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let before = ui.style().clone();
            let normal = begin(ui, ScrollKind::Thin);
            let (bar, floating) = (ui.spacing().scroll.bar_width, ui.spacing().scroll.floating_width);
            let on_bars = ui.style().clone();
            inside(ui, &normal);
            let inner = ui.style().clone();
            end(ui, normal);
            seen = Some((bar, floating, Arc::ptr_eq(&before, &inner), Arc::ptr_eq(&before, ui.style()), Arc::ptr_eq(&before, &on_bars)));
            let normal = begin(ui, ScrollKind::Chat);
            assert_eq!(ui.spacing().scroll.bar_width, 8.0);
            assert!(!ui.spacing().scroll.kinetic.rubber_band);
            end(ui, normal);
        });
        out.textures_delta.clear();
        let (bar, floating, inner_same, parent_same, bars_same) = seen.unwrap();
        assert_eq!((bar, floating), (4.0, 4.0));
        assert!(inner_same && parent_same, "le contenu et le parent gardent le même style");
        assert!(!bars_same);
    }

    /// Calqués : la piste est raccourcie du bas relevé ; hors calque, aucun rectangle n'est donné.
    #[test]
    fn the_track_is_shortened_in_shell_themes_only() {
        let area = egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(110.0, 420.0));
        let (ctx, _) = ctx_for(Preset::Sombre);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let bars = begin(ui, ScrollKind::Chat);
            let r = bars.track(area, CHAT_TRACK_BOTTOM).expect("rectangle en calqué");
            assert_eq!((r.min, r.right(), r.bottom()), (area.min, 110.0, 384.0));
            assert_eq!(bars.track(area, COLUMN_TRACK_BOTTOM).unwrap().bottom(), 404.0);
            end(ui, bars);
        });
        out.textures_delta.clear();
        let (ctx, _) = ctx_for(Preset::Rouille);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let bars = begin(ui, ScrollKind::Chat);
            assert!(bars.track(area, CHAT_TRACK_BOTTOM).is_none());
            end(ui, bars);
        });
        out.textures_delta.clear();
    }

    /// Rouille et les autres hors calque : aucun style posé.
    #[test]
    fn other_presets_keep_their_style() {
        let (ctx, _) = ctx_for(Preset::Rouille);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let before = ui.style().clone();
            let normal = begin(ui, ScrollKind::Thin);
            assert!(Arc::ptr_eq(&before, ui.style()));
            end(ui, normal);
        });
        out.textures_delta.clear();
    }
}
