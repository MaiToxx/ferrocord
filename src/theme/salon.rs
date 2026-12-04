//! Colonne des salons, discussion, saisie, liste des membres : mesures relevées sur le
//! client, dans les préréglages calqués (Sombre, Cendre, Onyx, Clair). Même règle que
//! `amis.rs` : chaque valeur propre au calque passe par ici, en petite fonction pure
//! essayée ; les autres préréglages gardent leur rendu d'avant (la valeur `before` ou
//! la branche `else`). Les géométries valent pour les quatre préréglages calqués ; les
//! couleurs relevées, pour Onyx seulement.

use super::{Elevation, Preset, Tokens};
use eframe::egui::{Color32, Margin, Shadow};

/// Bouton « + » de la saisie : côté de la cible, côté du dessin, écart entre la cible et le texte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComposerPlus {
    pub side: f32,
    pub icon: f32,
    pub gap: f32,
}

impl Tokens {
    // --- Saisie ---

    /// Marges intérieures de la carte de saisie : dans le client, le « + » est à 12 du bord de la
    /// carte (11 sous le contour) et le dernier bouton de droite à 12 du bord intérieur ; ailleurs, la marge ordinaire.
    pub fn composer_pad(&self) -> Margin {
        let pad = self.composer_inner();
        if !self.calque() {
            return pad;
        }
        let right = self.composer_buttons_inset().unwrap_or(f32::from(pad.right));
        Margin { left: (12.0 - self.shapes.border).round() as i8, right: right.round() as i8, ..pad }
    }

    /// Bouton « + » : cible de 32, croix de 20, texte à 64 du bord de la carte (client) ; `None` ailleurs.
    pub fn composer_plus(&self) -> Option<ComposerPlus> {
        self.calque().then(|| {
            // Contour, marge gauche et cible déjà posés : le reste jusqu'à 64 est l'écart avant le texte.
            let (side, left) = (32.0, 12.0);
            ComposerPlus { side, icon: 20.0, gap: 64.0 - left - side }
        })
    }

    /// Côté du dessin d'un bouton de la saisie : 20, et 18 pour l'emoji (client) ; `before` ailleurs.
    pub fn composer_glyph(&self, before: f32, emoji: bool) -> f32 {
        match (self.calque(), emoji) {
            (false, _) => before,
            (true, true) => 18.0,
            (true, false) => 20.0,
        }
    }

    // --- Barre d'actions du message ---

    /// Marge intérieure de la barre d'actions, de chaque côté : 2 dans le client, le contour ailleurs.
    pub fn action_bar_pad(&self) -> f32 {
        if self.calque() { 2.0 } else { self.shapes.border }
    }

    /// Place prise par la marge et le contour de la barre, sur chaque axe : de chaque côté la marge
    /// et le contour dans le client ; le double du contour ailleurs (le calcul d'avant).
    pub fn action_bar_extra(&self) -> f32 {
        if self.calque() { 2.0 * (self.action_bar_pad() + self.shapes.border) } else { 2.0 * self.shapes.border }
    }

    /// Ombre de la barre d'actions : 0 1 4 dans le client (noir à 14 % pour Onyx) ; celle des menus ailleurs.
    pub fn action_bar_shadow(&self) -> Shadow {
        let menu = self.shadow(Elevation::Menu);
        if !self.calque() {
            return menu;
        }
        let color = if self.base == Preset::Onyx { Color32::from_black_alpha(36) } else { menu.color };
        Shadow { offset: [0, 1], blur: 4, spread: 0, color }
    }

    /// Hauteur de la barre d'actions au-dessus du bord haut du message : 16 dans le client (haut de
    /// la barre à −16 du message), la moitié de la barre (`height / 2`, à cheval sur le bord) ailleurs.
    pub fn action_bar_rise(&self, height: f32) -> f32 {
        if self.calque() { 16.0 } else { height / 2.0 }
    }

    /// Retrait de la barre d'actions depuis le bord droit du message : 14 dans le client, `before` ailleurs.
    pub fn action_bar_inset(&self, before: f32) -> f32 {
        if self.calque() { 14.0 } else { before }
    }

    // --- En-tête du serveur et catégories ---

    /// Chevron du nom du serveur : côté (16 dans le client) et écart qui le colle au nom
    /// (2) ; `None` : au bord droit de l'en-tête, comme avant.
    pub fn guild_chevron(&self) -> (f32, Option<f32>) {
        if self.calque() { (16.0, Some(2.0)) } else { (Self::icon_side(self.typography.small), None) }
    }

    /// Rangée d'une catégorie : hauteur (24 dans le client) et espace à ajouter au-dessus (celui
    /// d'avant, moins les 2 que la liste ajoute déjà, pour que le bloc entier fasse 42 : 2 + 14 + 24 + 2) ;
    /// `None` : le calcul d'avant.
    pub fn category_row(&self) -> Option<(f32, f32)> {
        self.calque().then(|| (24.0, self.spacing.category_gap - self.channel_gap()))
    }

    // --- En-tête du salon ---

    /// Côté de la cible d'un bouton de l'en-tête : 32 dans le client, `before` ailleurs.
    pub fn head_button(&self, before: f32) -> f32 {
        if self.calque() { 32.0 } else { before }
    }

    /// Écart entre deux boutons de l'en-tête : 8 dans le client, `before` ailleurs.
    pub fn head_button_gap(&self, before: f32) -> f32 {
        if self.calque() { 8.0 } else { before }
    }

    // --- Liste des membres ---

    /// Pas d'une ligne de la liste : 42 sans sous-texte, 44 avec (client) ; la ligne et l'écart `gap` ailleurs.
    pub fn member_pitch(&self, lined: bool, gap: f32) -> f32 {
        if self.calque() && !lined { self.spacing.member_row } else { self.spacing.member_row + gap }
    }

    // --- Embed ---

    /// Largeur du contenu d'un embed de boîte `width` : le contour est pris sur l'intérieur dans les
    /// préréglages calqués (le client mesure 432 contour compris) ; ajouté par-dessus la marge sinon.
    pub fn embed_inner_width(&self, width: f32, margin: Margin) -> f32 {
        let stroke = if self.calque() { 2.0 * self.border().width } else { 0.0 };
        (width - margin.sum().x - stroke).max(1.0)
    }

    // --- Infobulle ---

    /// Hauteur de la flèche d'une infobulle au-dessus ou au-dessous de son élément : 7 dans le client, 5 ailleurs.
    pub fn tip_arrow(&self) -> f32 {
        if self.calque() { 7.0 } else { 5.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;
    use eframe::egui::Color32;

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const AUTRES: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    /// Carte de saisie : « + » à 12 du bord, dernier bouton à 12 du bord intérieur, texte à 64, cible de 32 et dessin de 20
    /// (18 pour l'emoji) ; les autres préréglages gardent leur marge.
    #[test]
    fn composer_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let pad = t.composer_pad();
            assert_eq!((pad.left, pad.right, pad.top, pad.bottom), (11, 12, t.composer_inner().top, t.composer_inner().bottom), "{}", p.key());
            assert_eq!(t.composer_buttons_inset(), Some(12.0), "{}", p.key());
            let plus = t.composer_plus().unwrap();
            assert_eq!(plus, ComposerPlus { side: 32.0, icon: 20.0, gap: 20.0 }, "{}", p.key());
            // 1 de contour + 11 de marge + 32 de cible + 20 d'écart : le texte est à 64 du bord de la carte.
            assert_eq!(t.shapes.border + f32::from(pad.left) + plus.side + plus.gap, 64.0, "{}", p.key());
            assert_eq!((t.composer_glyph(22.0, false), t.composer_glyph(22.0, true)), (20.0, 18.0), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.composer_pad(), t.composer_plus(), t.composer_glyph(22.0, true)), (t.composer_inner(), None, 22.0), "{}", p.key());
        }
    }

    /// Boutons de la saisie survolés : le gris du client à 24 % pour Onyx, à 20 % ailleurs.
    #[test]
    fn composer_buttons_hover_at_24_percent_in_onyx() {
        for p in CALQUES {
            let t = p.tokens();
            let (fill, radius) = t.composer_button_fill();
            assert_eq!(fill, t.hover_at(if p == Preset::Onyx { 24 } else { 20 }), "{}", p.key());
            assert_eq!(radius, eframe::egui::CornerRadius::same(8), "{}", p.key());
        }
        // 24 % de 255 : un alpha de 62, sur le gris du client (`#242426` une fois posé sur le noir).
        assert_eq!(Preset::Onyx.tokens().composer_button_fill().0.a(), 62);
    }

    /// Barre d'actions : marge de 2, ombre 0 1 4 (noir à 14 % pour Onyx), retrait de 14.
    #[test]
    fn action_bar_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.action_bar_pad(), t.action_bar_extra(), t.action_bar_inset(16.0)), (2.0, 2.0 * (2.0 + t.shapes.border), 14.0), "{}", p.key());
            assert_eq!(t.action_bar_rise(34.0), 16.0, "{}", p.key());
            let s = t.action_bar_shadow();
            assert_eq!((s.offset, s.blur, s.spread), ([0, 1], 4, 0), "{}", p.key());
            assert_eq!(s.color, if p == Preset::Onyx { Color32::from_black_alpha(36) } else { t.colors.shadow }, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.action_bar_pad(), t.action_bar_extra(), t.action_bar_inset(16.0)), (t.shapes.border, 2.0 * t.shapes.border, 16.0), "{}", p.key());
            assert_eq!(t.action_bar_shadow(), t.shadow(Elevation::Menu), "{}", p.key());
            assert_eq!(t.action_bar_rise(36.0), 18.0, "{}", p.key());
        }
    }

    /// Nom du serveur en demi-gras, chevron de 16 collé au nom à 2 (client) ; chevron de l'icône au bord droit ailleurs.
    #[test]
    fn guild_header_follows_the_client() {
        for p in CALQUES {
            assert_eq!(p.tokens().guild_chevron(), (16.0, Some(2.0)), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.guild_chevron(), (Tokens::icon_side(t.typography.small), None), "{}", p.key());
        }
        for p in Preset::ALL {
            assert_eq!(p.tokens().guild_title_weight(), crate::theme::Weight::Demi, "{}", p.key());
        }
    }

    /// Catégorie : rangée de 24, 14 d'espace au-dessus (16 moins les 2 que la liste ajoute) pour que le bloc fasse 42 comme dans le client.
    #[test]
    fn category_row_is_24_high() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.category_row(), Some((24.0, t.spacing.category_gap - t.channel_gap())), "{}", p.key());
            assert_eq!(t.category_row().map(|(h, g)| g + t.channel_gap() + h + t.channel_gap()), Some(42.0), "{}", p.key());
        }
        for p in AUTRES {
            assert_eq!(p.tokens().category_row(), None, "{}", p.key());
        }
    }

    /// Boutons de l'en-tête du salon : cases de 32 séparées de 8 (pas de 40, comme avant).
    #[test]
    fn head_buttons_are_32_apart_by_8() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.head_button(24.0), t.head_button_gap(16.0)), (32.0, 8.0), "{}", p.key());
            assert_eq!(t.head_button(24.0) + t.head_button_gap(16.0), 24.0 + 16.0, "{}", p.key());
        }
        for p in AUTRES {
            assert_eq!((p.tokens().head_button(24.0), p.tokens().head_button_gap(16.0)), (24.0, 16.0), "{}", p.key());
        }
    }

    /// Liste des membres : pas de 42 sans sous-texte, 44 avec ; 44 pour tous ailleurs ; titre de groupe de 42.
    #[test]
    fn member_rows_have_two_pitches() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.member_pitch(false, 2.0), t.member_pitch(true, 2.0), t.spacing.member_header), (42.0, 44.0, 42.0), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.member_pitch(false, 2.0), t.member_pitch(true, 2.0), t.spacing.member_header), (44.0, 44.0, 40.0), "{}", p.key());
        }
    }

    /// Embed : 432 de large au plus dans les préréglages calqués, 520 ailleurs ; 10 de marge haute (2 de plus qu'avant).
    #[test]
    fn embed_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.layout.embed_width, 432.0, "{}", p.key());
            assert_eq!(t.embed_card_margin().top, 10, "{}", p.key());
            // Boîte de 432 contour compris : le contour est pris sur l'intérieur.
            let m = t.embed_card_margin();
            let inner = t.embed_inner_width(432.0, m);
            assert_eq!(inner + m.sum().x + 2.0 * t.border().width, 432.0, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.layout.embed_width, 520.0, "{}", p.key());
            assert_eq!(t.embed_card_margin(), t.embed_margin(), "{}", p.key());
            let m = t.embed_card_margin();
            assert_eq!(t.embed_inner_width(520.0, m), 520.0 - m.sum().x, "{}", p.key());
        }
    }

    /// Infobulle au-dessus ou au-dessous : flèche de 7 dans le client (bulle à 11 de l'élément), 5 ailleurs (9).
    #[test]
    fn tip_sits_eleven_from_its_element() {
        for p in CALQUES {
            assert_eq!(p.tokens().tip_arrow(), 7.0, "{}", p.key());
        }
        for p in AUTRES {
            assert_eq!(p.tokens().tip_arrow(), 5.0, "{}", p.key());
        }
    }

    /// Réaction survolée : fond à 20 % et contour à 16 % pour Onyx ; ailleurs, fond à 16 % et pas de contour.
    #[test]
    fn hovered_reaction_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let (rest_fill, rest_edge, _) = t.reaction_ink(false, false, 0.0);
            assert_eq!((rest_fill, rest_edge), (t.colors.hover, Color32::TRANSPARENT), "{}", p.key());
            let (fill, edge, _) = t.reaction_ink(false, false, 1.0);
            if p == Preset::Onyx {
                assert_eq!((fill, edge), (t.hover_at(20), t.hover_at(16)), "{}", p.key());
            } else {
                assert_eq!((fill, edge), (t.press_fill(), Color32::TRANSPARENT), "{}", p.key());
            }
        }
    }
}
