//! Champ de texte qui a le clavier : le style d'egui y trace un seul contour
//! (`selection.stroke`, qui colore aussi le texte sélectionné) ; ce fournisseur
//! le remplace par le trait du thème ([`Tokens::field_active_stroke`]) sans
//! toucher aux autres widgets. Le champ ne change pas de taille : la marge
//! intérieure se réduit de ce que le trait gagne en épaisseur.

use super::Tokens;
use eframe::egui::{
    self,
    class::HasClasses,
    theme::{DefaultStyle, StyleProvider},
    widget_style::{StyleArgs, TextEditStyle, WidgetState},
    Stroke, TextEdit,
};

/// Style des champs de texte : celui d'egui, sauf le trait d'un champ actif.
struct ActiveField(Stroke);

impl StyleProvider<TextEditStyle> for ActiveField {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = DefaultStyle.style(args);
        // Un champ en lecture seule n'a pas de contour de saisie.
        if args.state == WidgetState::Active && !args.classes.has_class(&TextEdit::CLASS_READ_ONLY) {
            let frame = &mut style.atom_layout.frame;
            *frame = frame.apply_stroke_and_expansion_without_layout_shift(self.0, 0.0);
        }
        style
    }
}

/// Pose le style des champs de texte du thème dans `ctx`.
pub(super) fn install(t: &Tokens, ctx: &egui::Context) {
    ctx.replace_widget_theme::<TextEditStyle>(ActiveField(t.field_active_stroke()));
}
