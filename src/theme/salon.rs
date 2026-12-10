//! Colonne des salons, discussion, saisie, liste des membres : mesures relevées sur le
//! client, dans les préréglages calqués (Sombre, Cendre, Onyx, Clair). Même règle que
//! `amis.rs` : chaque valeur propre au calque passe par ici, en petite fonction pure
//! essayée ; les autres préréglages gardent leur rendu d'avant (la valeur `before` ou
//! la branche `else`). Les géométries valent pour les quatre préréglages calqués ; les
//! couleurs relevées, pour Onyx seulement.

use super::shell::lerp_color;
use super::{contrast_ratio, over, Elevation, Preset, Tokens, MIN_TEXT};
use eframe::egui::{Color32, Margin, Rect, Shadow};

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

    // --- Voile de survol, réactions, encres du message et de la saisie ---

    /// Gouttière à droite du voile de survol d'un message : 16 dans le client (celle du défileur), aucune ailleurs.
    pub fn message_veil_gutter(&self) -> f32 {
        if self.calque() { 16.0 } else { 0.0 }
    }

    /// Voile de survol d'un message dont la ligne est `row`. `flush` : la marge haute de la ligne est
    /// déjà celle d'une suite de groupe. Client : le voile commence 2 au-dessus du contenu (l'écart
    /// entre deux groupes reste dehors) et s'arrête avant la gouttière du défileur ; ailleurs, toute la ligne.
    pub fn message_veil(&self, row: Rect, flush: bool) -> Rect {
        if !self.calque() {
            return row;
        }
        let top = if flush { 0.0 } else { (self.spacing.message_gap - self.spacing.message_gap_grouped).max(0.0) };
        Rect::from_min_max(row.min + eframe::egui::vec2(0.0, top), row.max - eframe::egui::vec2(self.message_veil_gutter(), 0.0))
    }

    /// Bord droit de la barre d'actions d'un message dont la ligne finit à `row_right` : à 14 du voile.
    pub fn action_bar_right(&self, row_right: f32) -> f32 {
        row_right - self.message_veil_gutter() - self.action_bar_inset(self.spacing.message_x)
    }

    /// Le « + » d'ajout de réaction est-il peint ? Client : toujours (sous un message qui a des
    /// réactions) ; ailleurs, seulement quand la barre d'actions est sur ce message, ou au doigt.
    pub fn reaction_add_visible(&self, bar_here: bool, touch: bool) -> bool {
        self.calque() || bar_here || touch
    }

    /// Boîte du bouton « + » d'une réaction (côté de l'icône, largeur) : icône de 18 dans une pastille de
    /// 33,33 de large dans le client ; ailleurs l'icône de l'emoji, dans la largeur que `pad` lui donne.
    pub fn reaction_add_box(&self, pad: f32) -> (f32, f32) {
        if self.calque() {
            (18.0, 100.0 / 3.0)
        } else {
            (self.reaction_emoji(), (self.reaction_emoji() + 2.0 * pad).round())
        }
    }

    /// Corps du compte d'une réaction : 16 dans le client, celui des boutons ailleurs.
    pub fn reaction_count_size(&self) -> f32 {
        if self.calque() { self.typography.body } else { self.typography.button }
    }

    /// Encre de l'heure d'un message : en Onyx, celle du client si elle tient le contraste du texte
    /// courant (4,5:1) sur chaque fond où l'heure se pose (message survolé, cité, mentionné compris), sinon la
    /// plus proche qui le tient ; `faint` ailleurs.
    pub fn message_time_ink(&self) -> Color32 {
        if self.base != Preset::Onyx {
            return self.colors.faint;
        }
        let c = &self.colors;
        let grounds = [c.bg0, c.bg1, c.bg2, over(c.hover, c.bg2), over(c.row_hover, c.bg2), over(self.markdown.mention_row, c.bg2), over(c.accent.linear_multiply(0.16), c.bg2)];
        self.closest_readable(Color32::from_rgb(0x73, 0x74, 0x7d), &grounds)
    }

    /// Encre de l'invite de la saisie : même règle, sur le fond de la carte de saisie.
    pub fn composer_hint_ink(&self) -> Color32 {
        if self.base != Preset::Onyx {
            return self.colors.faint;
        }
        let c = &self.colors;
        self.closest_readable(Color32::from_rgb(0x6c, 0x6d, 0x76), &[c.bg3, over(c.hover, c.bg3), over(c.row_hover, c.bg3)])
    }

    /// `want` s'il tient le contraste du texte courant (4,5:1) sur chaque fond de `grounds` ; sinon la couleur la
    /// plus proche de `want`, sur la route vers `faint`, qui le tient (`faint` le tient par construction).
    fn closest_readable(&self, want: Color32, grounds: &[Color32]) -> Color32 {
        let ok = |c: Color32| grounds.iter().all(|g| contrast_ratio(c, *g) >= MIN_TEXT);
        if ok(want) {
            return want;
        }
        (1..=16).map(|i| lerp_color(want, self.colors.faint, i as f32 / 16.0)).find(|c| ok(*c)).unwrap_or(self.colors.faint)
    }

    // --- En-tête du serveur et catégories ---

    /// Marge dont la zone cliquable du menu du serveur dépasse son nom et son chevron, de chaque
    /// côté : 8 dans le client (la zone commence à 8 de la colonne), aucune ailleurs.
    pub fn guild_menu_reach(&self) -> f32 {
        if self.calque() { 8.0 } else { 0.0 }
    }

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

    // --- Conversation privée : en-tête, heure groupée, épingles, panneau ---

    /// Case de l'avatar du correspondant dans l'en-tête d'un MP : celle de son dessin (`glyph`, 20) dans le
    /// client, pour que l'avatar soit à 16 du bord et le titre à 44 ; la case des icônes (`side`) ailleurs.
    pub fn head_avatar_slot(&self, side: f32, glyph: f32) -> f32 {
        if self.calque() { glyph } else { side }
    }

    /// Heure d'un message groupé, montrée dans la marge au survol : graisse moyenne dans le client, normale ailleurs.
    pub fn grouped_stamp_medium(&self) -> bool {
        self.calque()
    }

    /// Corps du titre de la fenêtre des épingles : 20 dans le client, le titre du thème ailleurs.
    pub fn pins_title_size(&self) -> f32 {
        if self.calque() { 20.0 } else { self.typography.title }
    }

    /// Fond d'une carte d'épingle : celui des menus en Onyx (valeur relevée sur le client), `bg2` ailleurs.
    pub fn pins_card_fill(&self) -> Color32 {
        if self.base == Preset::Onyx { self.colors.menu_bg } else { self.colors.bg2 }
    }

    /// Contour d'une carte d'épingle : le gris du client à 20 % en Onyx (celui des menus), le contour ordinaire ailleurs.
    pub fn pins_card_stroke(&self) -> eframe::egui::Stroke {
        self.menu_stroke()
    }

    /// Largeur de la fenêtre flottante des épingles : 420 (valeur relevée sur le client).
    pub const PINS_WIDTH: f32 = 420.0;

    /// Écart entre le bouton des épingles et le haut de la fenêtre : 8.
    pub const PINS_GAP: f32 = 8.0;

    /// Hauteur de l'en-tête de la fenêtre des épingles : 56,67 (valeur relevée sur le client).
    pub const PINS_HEAD: f32 = 170.0 / 3.0;

    /// Cadre de la fenêtre flottante des épingles : fond `#0a0a0c` en Onyx, anneau blanc à 8 % dans les
    /// calqués sombres, rayon 8, ombre 0 12 24 ; ailleurs, le cadre des fenêtres d'avant, au même rayon.
    pub fn pins_window_frame(&self) -> eframe::egui::Frame {
        let frame = eframe::egui::Frame::new().corner_radius(8);
        if !self.calque() {
            return frame.fill(self.window_fill()).stroke(self.border()).shadow(self.shadow(Elevation::Window));
        }
        let fill = if self.base == Preset::Onyx { Color32::from_rgb(0x0a, 0x0a, 0x0c) } else { self.window_fill() };
        let ring = if self.is_light() { self.border() } else { eframe::egui::Stroke::new(self.border().width, Color32::from_white_alpha(20)) };
        frame.fill(fill).stroke(ring).shadow(self.shadow(Elevation::Menu))
    }

    /// Largeur de la carte du panneau de profil d'un MP : 304 dans le client (320 de colonne moins 8 de
    /// chaque côté), `profile_width` ailleurs.
    pub fn dm_profile_card_width(&self) -> f32 {
        if self.calque() { 304.0 } else { self.layout.profile_width }
    }

    // --- Embed ---

    /// Largeur du contenu d'un embed de boîte `width` : le contour est pris sur l'intérieur dans les
    /// préréglages calqués (le client mesure 432 contour compris) ; ajouté par-dessus la marge sinon.
    pub fn embed_inner_width(&self, width: f32, margin: Margin) -> f32 {
        let stroke = if self.calque() { 2.0 * self.border().width } else { 0.0 };
        (width - margin.sum().x - stroke).max(1.0)
    }

    /// Largeur de la boîte d'un embed dont le contenu mesure `inner` : l'inverse exact de [`Self::embed_inner_width`].
    pub fn embed_outer_width(&self, inner: f32, margin: Margin) -> f32 {
        let stroke = if self.calque() { 2.0 * self.border().width } else { 0.0 };
        inner + margin.sum().x + stroke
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

    /// Embed : 432 de large au plus avec un grand média dans les préréglages calqués (521 sans, la
    /// carte épousant son contenu), 520 ailleurs ; 10 de marge haute (2 de plus qu'avant).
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
            assert_eq!((t.embed_fit_max(false), t.embed_fit_max(true)), (Some(521.0), None), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.layout.embed_width, 520.0, "{}", p.key());
            assert_eq!(t.embed_card_margin(), t.embed_margin(), "{}", p.key());
            let m = t.embed_card_margin();
            assert_eq!(t.embed_inner_width(520.0, m), 520.0 - m.sum().x, "{}", p.key());
            assert_eq!((t.embed_fit_max(false), t.embed_fit_max(true)), (None, None), "{}", p.key());
        }
        for p in CALQUES.into_iter().chain(AUTRES) {
            let t = p.tokens();
            let m = t.embed_card_margin();
            for w in [432.0, 521.0] {
                assert_eq!(t.embed_outer_width(t.embed_inner_width(w, m), m), w, "{}", p.key());
            }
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

    /// Bouton « + » d'une réaction : icône de 18 dans 33,33 de large dans les préréglages calqués.
    #[test]
    fn add_reaction_box_is_18_in_33_and_a_third_in_the_client_presets() {
        for p in CALQUES {
            assert_eq!(p.tokens().reaction_add_box(6.0), (18.0, 100.0 / 3.0), "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!(r.reaction_add_box(6.0), (r.reaction_emoji(), (r.reaction_emoji() + 12.0).round()));
    }

    #[test]
    fn server_menu_zone_reaches_8_on_each_side_in_the_client_presets() {
        for p in CALQUES {
            assert_eq!(p.tokens().guild_menu_reach(), 8.0, "{}", p.key());
        }
        for p in [Preset::Rouille, Preset::Minuit] {
            assert_eq!(p.tokens().guild_menu_reach(), 0.0, "{}", p.key());
        }
    }

    /// Voile de survol : 2 au-dessus du contenu pour le premier message d'un groupe, bord droit à 16 de la
    /// colonne ; la barre d'actions à 14 du voile (30 de la colonne). Ailleurs : toute la ligne.
    #[test]
    fn message_veil_follows_the_client() {
        let row = Rect::from_min_max(eframe::egui::pos2(340.0, 100.0), eframe::egui::pos2(2350.0, 200.0));
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.message_veil_gutter(), 16.0, "{}", p.key());
            let first = t.message_veil(row, false);
            assert_eq!((first.left(), first.top(), first.right(), first.bottom()), (340.0, 100.0 + t.spacing.message_gap - t.spacing.message_gap_grouped, 2334.0, 200.0), "{}", p.key());
            // Le contenu du premier message commence à `message_gap` sous le haut de la ligne : le voile le dépasse de 2.
            assert_eq!(100.0 + t.spacing.message_gap - first.top(), t.spacing.message_gap_grouped, "{}", p.key());
            let next = t.message_veil(row, true);
            assert_eq!((next.top(), next.right()), (100.0, 2334.0), "{}", p.key());
            assert_eq!(t.action_bar_right(2350.0), 2350.0 - 30.0, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.message_veil_gutter(), t.message_veil(row, false), t.message_veil(row, true)), (0.0, row, row), "{}", p.key());
            assert_eq!(t.action_bar_right(2350.0), 2350.0 - t.spacing.message_x, "{}", p.key());
        }
    }

    /// « + » d'ajout de réaction : toujours peint dans les préréglages calqués, au survol de la barre
    /// ou au doigt ailleurs. Compte de 16.
    #[test]
    fn add_reaction_is_always_drawn_in_the_client_presets() {
        for p in CALQUES {
            let t = p.tokens();
            assert!(t.reaction_add_visible(false, false), "{}", p.key());
            assert_eq!(t.reaction_count_size(), t.typography.body, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert!(!t.reaction_add_visible(false, false), "{}", p.key());
            assert!(t.reaction_add_visible(true, false) && t.reaction_add_visible(false, true), "{}", p.key());
            assert_eq!(t.reaction_count_size(), t.typography.button, "{}", p.key());
        }
    }

    /// Heure d'un message et invite de la saisie : les gris du client en Onyx, `faint` ailleurs ; jamais
    /// sous le contraste du texte courant (4,5:1) en Onyx ; ailleurs `faint`, que `presets_meet_wcag_aa` tient déjà.
    #[test]
    fn time_and_hint_ink_follow_the_client_within_contrast() {
        for p in Preset::ALL {
            let t = p.tokens();
            let c = &t.colors;
            let time_grounds = [c.bg0, c.bg1, c.bg2, over(c.hover, c.bg2), over(c.row_hover, c.bg2), over(t.markdown.mention_row, c.bg2), over(c.accent.linear_multiply(0.16), c.bg2)];
            if p == Preset::Onyx {
                // La valeur du client, ou la plus proche qui tient 4,5:1 sur tous les fonds : jamais plus loin
                // que `faint`, et la valeur du client elle-même dès qu'elle passe.
                for (ink, want, grounds) in [
                    (t.message_time_ink(), Color32::from_rgb(0x73, 0x74, 0x7d), time_grounds.to_vec()),
                    (t.composer_hint_ink(), Color32::from_rgb(0x6c, 0x6d, 0x76), vec![c.bg3, over(c.hover, c.bg3), over(c.row_hover, c.bg3)]),
                ] {
                    let low = |c: Color32| grounds.iter().map(|g| contrast_ratio(c, *g)).fold(f64::MAX, f64::min);
                    assert_eq!(low(want) >= MIN_TEXT, ink == want, "la valeur du client est gardée si elle passe");
                    assert!(low(ink) >= MIN_TEXT);
                }
            } else {
                assert_eq!((t.message_time_ink(), t.composer_hint_ink()), (c.faint, c.faint), "{}", p.key());
            }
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

    /// Conversation privée : case d'avatar de 20, heure groupée moyenne, titre des épingles de 20, cartes
    /// d'épingle aux menus d'Onyx, carte de profil de 304 (colonne de 320) ; ailleurs, les valeurs d'avant.
    #[test]
    fn private_conversation_follows_the_client() {
        use eframe::egui::{CornerRadius, Stroke};
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.head_avatar_slot(24.0, 20.0), 20.0, "{}", p.key());
            assert!(t.grouped_stamp_medium(), "{}", p.key());
            assert_eq!(t.pins_title_size(), 20.0, "{}", p.key());
            assert_eq!(t.dm_profile_card_width(), 304.0, "{}", p.key());
            let onyx = p == Preset::Onyx;
            assert_eq!(t.pins_card_fill(), if onyx { t.colors.menu_bg } else { t.colors.bg2 }, "{}", p.key());
            assert_eq!(t.pins_card_stroke(), if onyx { Stroke::new(t.shapes.border, t.colors.panel_border) } else { t.border() }, "{}", p.key());
            let f = t.pins_window_frame();
            assert_eq!(f.corner_radius, CornerRadius::same(8), "{}", p.key());
            assert_eq!((f.shadow.offset, f.shadow.blur), ([0, 12], if t.is_light() { 36 } else { 24 }), "{}", p.key());
        }
        assert_eq!(Preset::Onyx.tokens().pins_window_frame().fill, Color32::from_rgb(0x0a, 0x0a, 0x0c));
        assert_eq!(Preset::Onyx.tokens().pins_window_frame().stroke.color, Color32::from_white_alpha(20));
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.head_avatar_slot(24.0, 20.0), t.grouped_stamp_medium(), t.pins_title_size()), (24.0, false, t.typography.title), "{}", p.key());
            assert_eq!((t.dm_profile_card_width(), t.pins_card_fill(), t.pins_card_stroke()), (t.layout.profile_width, t.colors.bg2, t.border()), "{}", p.key());
            assert_eq!(t.pins_window_frame().fill, t.window_fill(), "{}", p.key());
        }
    }
}
