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
    class::{ClassName, HasClasses},
    theme::{DefaultStyle, StyleProvider},
    widget_style::{ButtonStyle, StyleArgs, TextEditStyle, WidgetState},
    Button, Color32, ComboBox, Stroke, TextEdit,
};

/// Classe d'un champ qui garde son contour gris quand il a le clavier, sans anneau d'accent
/// (champ du sélecteur rapide, comme le client).
pub const QUIET_FIELD: ClassName = ClassName::from_static("ferrocord::champ_discret");

/// Style des champs de texte : celui d'egui, sauf le trait d'un champ actif (et, dans les
/// préréglages calqués, le contour gris d'un champ de classe [`QUIET_FIELD`]).
struct ActiveField(Stroke, Option<Stroke>);

impl StyleProvider<TextEditStyle> for ActiveField {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = DefaultStyle.style(args);
        // Un champ en lecture seule n'a pas de contour de saisie.
        if args.state == WidgetState::Active && !args.classes.has_class(&TextEdit::CLASS_READ_ONLY) {
            let quiet = if args.classes.has_class(&QUIET_FIELD) { self.1 } else { None };
            let frame = &mut style.atom_layout.frame;
            *frame = frame.apply_stroke_and_expansion_without_layout_shift(quiet.unwrap_or(self.0), 0.0);
        }
        style
    }
}

/// Ce que le fournisseur des boutons impose dans les préréglages calqués.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ChoiceSpec {
    /// Fond (translucide) et texte d'un bouton choisi (option d'une liste, onglet).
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
        // Option ou onglet choisi : gris translucide (valeur relevée sur le client, 20 % en
        // Sombre et Cendre, 24 % en Onyx et Clair), qui se compose sur tout fond, menu ou page.
        let selected_fill = grey(if matches!(t.base, Preset::Onyx | Preset::Clair) { 61 } else { 51 });
        Some(ChoiceSpec { selected_fill, selected_ink: t.colors.text_strong, combo_height: t.field_height(), combo_pad: 12, combo_look, combo_open: t.field_active_stroke() })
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
            }
            // Cendre (sans `combo_look`) : géométrie seulement, pas d'anneau à l'ouverture.
            // Marge de gauche fixe, filet compris.
            a.frame.inner_margin.left = s.combo_pad.saturating_sub(a.frame.stroke.width.round() as i8);
        }
        style
    }
}

/// Pose le style des champs de texte et des boutons du thème dans `ctx`.
pub(super) fn install(t: &Tokens, ctx: &egui::Context) {
    ctx.replace_widget_theme::<TextEditStyle>(ActiveField(t.field_active_stroke(), t.calque().then(|| Stroke::new(t.border().width, t.edge_normal()))));
    // Posé à chaque application du thème, hors des calqués aussi : sans cela, passer
    // de Sombre à Rouille garderait les couleurs de Sombre.
    ctx.replace_widget_theme::<ButtonStyle>(ChoiceStyle(ChoiceSpec::of(t)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, MIN_TEXT};

    /// Composition d'un fond translucide sur un fond opaque.
    fn over(fg: Color32, bg: Color32) -> Color32 {
        let k = f32::from(255 - fg.a()) / 255.0;
        let m = |f: u8, b: u8| (f32::from(f) + f32::from(b) * k).round().min(255.0) as u8;
        Color32::from_rgb(m(fg.r(), bg.r()), m(fg.g(), bg.g()), m(fg.b(), bg.b()))
    }

    /// Dans les calqués, l'option choisie se voit sur le menu comme sur la page (fond
    /// composé à 1,3:1 au moins du fond qu'il couvre, 1,2:1 en Clair) et son texte s'y lit (4,5:1) ;
    /// ailleurs, le fournisseur ne retouche rien.
    #[test]
    fn chosen_option_is_readable() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let s = ChoiceSpec::of(&t).expect("préréglage calqué");
            let page_fill = if t.calque() && t.colors.panel_bg.a() > 0 { t.colors.panel_bg } else { t.colors.bg2 };
            for (name, under) in [("menu", t.colors.menu_bg), ("page", page_fill)] {
                let shown = over(s.selected_fill, under);
                let seen = contrast_ratio(shown, under);
                // Clair : la valeur relevée sur le client (gris à 24 %) ne donne que 1,25:1 sur un menu blanc.
                let least = if p == Preset::Clair { 1.2 } else { 1.3 };
                assert!(seen >= least, "{p:?} sur {name} : fond choisi à {seen:.2}:1 du fond");
                let read = contrast_ratio(s.selected_ink, shown);
                assert!(read >= MIN_TEXT, "{p:?} sur {name} : texte à {read:.2}:1");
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

    /// DF2 : un champ actif de classe `QUIET_FIELD` garde le contour gris dans les calqués (pas l'anneau
    /// d'accent) ; sans la classe, l'anneau reste ; dans un préréglage non calqué, rien ne change.
    #[test]
    fn quiet_field_keeps_the_grey_edge_in_the_calques() {
        let stroke_of = |t: &Tokens, quiet: bool| {
            let ctx = egui::Context::default();
            t.apply(&ctx);
            let mut found = None;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let mut classes = egui::class::Classes::default();
                if quiet {
                    classes = classes.with_class(QUIET_FIELD);
                }
                let args = egui::widget_style::StyleArgs { classes: &classes, state: WidgetState::Active, stack: ui.stack(), style: ui.style(), ctx: ui.ctx() };
                let style: TextEditStyle = ui.ctx().get_widget_style(&args);
                found = Some(style.atom_layout.frame.stroke);
            });
            out.textures_delta.clear();
            found.unwrap()
        };
        let onyx = Preset::Onyx.tokens();
        assert_eq!(stroke_of(&onyx, true), Stroke::new(onyx.border().width, onyx.edge_normal()));
        assert_eq!(stroke_of(&onyx, false), onyx.field_active_stroke());
        let rouille = Preset::Rouille.tokens();
        assert_eq!(stroke_of(&rouille, true), rouille.field_active_stroke());
    }
}
