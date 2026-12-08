//! Champ de texte qui a le clavier : le style d'egui y trace un seul contour
//! (`selection.stroke`, qui colore aussi le texte sélectionné) ; ce fournisseur
//! le remplace par le trait du thème ([`Tokens::field_active_stroke`]) sans
//! toucher aux autres widgets. Le champ ne change pas de taille : la marge
//! intérieure se réduit de ce que le trait gagne en épaisseur.
//!
//! Le fournisseur des boutons ([`ChoiceStyle`]) règle, dans les préréglages
//! calqués, l'option ou l'onglet choisi et la liste déroulante.

use super::{Preset, Tokens};
use eframe::egui::{
    self,
    class::HasClasses,
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, StyleArgs, TextEditStyle, WidgetState},
    Button, Color32, ComboBox, Stroke, TextEdit,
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

/// Ce que le fournisseur des boutons impose dans les préréglages calqués.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ChoiceSpec {
    /// Fond et texte d'un bouton choisi (option d'une liste, onglet).
    pub selected_fill: Color32,
    pub selected_ink: Color32,
    /// Hauteur d'une liste déroulante fermée.
    pub combo_height: f32,
    /// Marge à gauche du texte d'une liste déroulante, filet compris.
    pub combo_pad: i8,
    /// Fond et filet d'une liste déroulante (`None` : ceux d'egui, comme Cendre).
    pub combo_look: Option<(Color32, Stroke)>,
    /// Anneau d'une liste déroulante ouverte.
    pub combo_open: Stroke,
}

impl ChoiceSpec {
    /// Valeurs du préréglage de `t` ; `None` hors des préréglages calqués.
    pub(super) fn of(t: &Tokens) -> Option<ChoiceSpec> {
        if !t.calque() {
            return None;
        }
        let grey = |a: u8| Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, a);
        // Valeurs relevées sur le client : fond noir translucide, filet gris.
        let combo_look = t.exact().then(|| match t.base {
            Preset::Clair => (Color32::from_black_alpha(5), Stroke::new(1.0, grey(102))),
            Preset::Onyx => (Color32::from_black_alpha(31), Stroke::new(1.0, grey(61))),
            _ => (Color32::from_black_alpha(31), Stroke::new(1.0, grey(51))),
        });
        Some(ChoiceSpec { selected_fill: t.colors.selected, selected_ink: t.colors.text_strong, combo_height: t.field_height(), combo_pad: 12, combo_look, combo_open: t.field_active_stroke() })
    }
}

/// Style des boutons : celui d'egui, sauf dans les préréglages calqués, où
/// l'option ou l'onglet choisi se lit (texte fort sur le fond « choisi », et non
/// le texte de lien sur l'accent) et où la liste déroulante a le champ du client.
pub(super) struct ChoiceStyle(pub Option<ChoiceSpec>);

impl StyleProvider<ButtonStyle> for ChoiceStyle {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut style: ButtonStyle = DefaultStyle.style(args);
        let Some(s) = self.0 else { return style };
        let a = &mut style.atom_layout;
        if args.classes.has_class(&Button::CLASS_SELECTED) {
            a.frame.fill = s.selected_fill;
            if a.image_tint == a.text_style.color {
                a.image_tint = s.selected_ink;
            }
            a.text_style.color = s.selected_ink;
        }
        if args.classes.has_class(&ComboBox::CLASS) {
            a.min_size.y = a.min_size.y.max(s.combo_height);
            let open = args.classes.has_class(&ComboBox::CLASS_OPEN);
            if let Some((fill, stroke)) = s.combo_look {
                a.frame.fill = fill;
                a.frame = a.frame.apply_stroke_and_expansion_without_layout_shift(if open { s.combo_open } else { stroke }, 0.0);
            } else if open {
                a.frame = a.frame.apply_stroke_and_expansion_without_layout_shift(s.combo_open, 0.0);
            }
            // Marge de gauche fixe, filet compris.
            a.frame.inner_margin.left = s.combo_pad.saturating_sub(a.frame.stroke.width.round() as i8);
        }
        style
    }
}

/// Pose le style des champs de texte et des boutons du thème dans `ctx`.
pub(super) fn install(t: &Tokens, ctx: &egui::Context) {
    ctx.replace_widget_theme::<TextEditStyle>(ActiveField(t.field_active_stroke()));
    // Posé à chaque application du thème, hors des calqués aussi : sans cela, passer
    // de Sombre à Rouille garderait les couleurs de Sombre.
    ctx.replace_widget_theme::<ButtonStyle>(ChoiceStyle(ChoiceSpec::of(t)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, MIN_TEXT};

    /// Dans les calqués, le texte d'une option choisie se lit sur son fond (4,5:1) ;
    /// ailleurs, le fournisseur ne retouche rien.
    #[test]
    fn chosen_option_is_readable() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let s = ChoiceSpec::of(&t).expect("préréglage calqué");
            assert!(contrast_ratio(s.selected_ink, s.selected_fill) >= MIN_TEXT, "{p:?}");
            for page in [t.colors.menu_bg, t.colors.bg2] {
                assert!(contrast_ratio(s.selected_ink, s.selected_fill) >= MIN_TEXT && contrast_ratio(t.colors.text_strong, page) >= MIN_TEXT, "{p:?}");
            }
        }
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(ChoiceSpec::of(&p.tokens()), None, "{p:?}");
        }
    }

    /// Le style d'un bouton choisi : texte fort en Sombre, puis celui d'egui après un passage à Rouille.
    #[test]
    fn chosen_button_follows_the_theme_in_use() {
        let ctx = egui::Context::default();
        let sombre = Preset::Sombre.tokens();
        sombre.apply(&ctx);
        let spec = ChoiceSpec::of(&sombre).unwrap();
        let styled = |ctx: &egui::Context| {
            let mut found = None;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let classes = egui::class::Classes::default().with_class(Button::CLASS_SELECTED);
                found = Some(ui.widget_style::<ButtonStyle>(egui::Id::unique("b"), &classes).atom_layout.text_style.color);
            });
            out.textures_delta.clear();
            found.unwrap()
        };
        assert_eq!(styled(&ctx), spec.selected_ink);
        let rouille = Preset::Rouille.tokens();
        rouille.apply(&ctx);
        assert_eq!(styled(&ctx), rouille.visuals().selection.stroke.color, "Rouille : le texte redevient celui d'egui");
    }
}
