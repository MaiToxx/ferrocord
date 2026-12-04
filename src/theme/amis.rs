//! Page Amis, colonne des messages privés, colonne « En ligne » et menus dans les
//! préréglages calqués (Sombre, Cendre, Onyx, Clair), aux mesures relevées sur le
//! client. Même règle que `shell.rs` : chaque valeur propre au calque passe par ici,
//! en petite fonction pure essayée ; les autres préréglages gardent leur rendu d'avant
//! (la valeur `before` ou la branche `else`). Les géométries valent pour les quatre
//! préréglages calqués ; les couleurs relevées, pour Onyx seulement.

use super::{over, Preset, Tokens, Weight};
use eframe::egui::{Color32, CornerRadius, Shadow, Stroke};

/// Mesures de la carte de la colonne « En ligne » : rayon, marge intérieure, écart entre cartes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveCard {
    pub radius: u8,
    pub pad: f32,
    pub gap: f32,
}

impl Tokens {
    /// Texte discret du client (`#81828a`) aux endroits relevés d'Onyx (entrées et lignes de MP,
    /// seconde ligne des amis, en-tête « Messages privés », colonne « En ligne ») ; `before`
    /// ailleurs, et dans un Onyx dont `faint` a été réglé à la main.
    pub fn client_faint(&self, before: Color32) -> Color32 {
        if self.base == Preset::Onyx && self.colors.faint == Color32::from_rgb(0x8b, 0x8c, 0x94) { Color32::from_rgb(0x81, 0x82, 0x8a) } else { before }
    }

    /// Le gris du client (`#97979f`) à l'opacité `alpha` sur 255.
    fn client_grey(alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, alpha)
    }

    /// Préréglage d'Onyx, dont seules les couleurs relevées changent.
    fn onyx(&self) -> bool {
        self.base == Preset::Onyx
    }

    // --- Onglets et en-tête de la page Amis ---

    /// Hauteur imposée d'un onglet de la page Amis : 32 (un contrôle) ; `None` : celle du texte et des marges.
    pub fn friend_tab_height(&self) -> Option<f32> {
        self.calque().then_some(32.0)
    }

    /// Marge latérale d'un onglet : 12 dans le client, `item_x` ailleurs.
    pub fn friend_tab_pad_x(&self) -> f32 {
        if self.calque() { 12.0 } else { self.spacing.item_x }
    }

    /// Rayon d'un onglet : celui des contrôles (8), 4 au plus ailleurs.
    pub fn friend_tab_radius(&self) -> CornerRadius {
        if self.calque() { self.r_control() } else { self.r_row().at_most(4) }
    }

    /// Écart entre deux onglets : 16 dans le client, `before` (celui d'egui) ailleurs.
    pub fn friend_tab_gap(&self, before: f32) -> f32 {
        if self.calque() { 16.0 } else { before }
    }

    /// Icône de l'en-tête de la page : côté du dessin, largeur de sa case et couleur
    /// (20 dans une case de 32, couleur des salons pour Onyx ; `side` et `muted` ailleurs).
    pub fn friend_head_icon(&self, side: f32) -> (f32, f32, Color32) {
        if !self.calque() {
            return (side, side, self.colors.muted);
        }
        (20.0, 32.0, if self.onyx() { self.colors.channel_idle } else { self.colors.muted })
    }

    /// Point entre le titre et les onglets : largeur de sa case (4 et 4 de marge) et couleur.
    pub fn friend_head_dot(&self, before: f32) -> (f32, Color32) {
        if !self.calque() {
            return (before, self.colors.faint);
        }
        (12.0, if self.onyx() { self.colors.selected } else { self.colors.faint })
    }

    // --- Champ de recherche de la page ---

    /// Rayon du champ de recherche : celui des contrôles (8) ; celui des cartes ailleurs.
    pub fn friend_search_radius(&self) -> CornerRadius {
        if self.calque() { self.r_control() } else { self.r_card() }
    }

    /// Loupe du champ : côté, retrait gauche, début du texte (16 à 12, texte à 39).
    pub fn friend_search_icon(&self) -> (f32, f32, f32) {
        if self.calque() {
            return (16.0, 12.0, 39.0);
        }
        let (pad, side) = (self.spacing.item_x * 1.5, Self::icon_side(self.typography.body));
        (side, pad, (pad + side + self.spacing.item_x).round())
    }

    /// Contour au repos du champ de recherche : le gris du client à 24 % (`#242426` sur le noir) pour Onyx ;
    /// `None` : celui des champs ordinaires.
    pub fn friend_search_edge(&self) -> Option<Color32> {
        self.onyx().then_some(self.colors.selected)
    }

    // --- Liste d'amis ---

    /// Marges gauche et droite de la page (24 et 16) ; `before` des deux côtés ailleurs.
    pub fn friend_page_margin(&self, before: i8) -> (i8, i8) {
        if self.calque() { (24, 16) } else { (before, before) }
    }

    /// Débord du fond de survol d'une ligne, à gauche et à droite de la zone de contenu (négatif : en retrait).
    pub fn friend_row_bleed(&self) -> (f32, f32) {
        if self.calque() { (10.0, -10.0) } else { (self.spacing.item_x, self.spacing.item_x) }
    }

    /// Retraits du filet d'une ligne depuis la zone de contenu, à gauche et à droite.
    pub fn friend_row_rule(&self) -> (f32, f32) {
        if self.calque() { (6.0, 20.0) } else { (self.spacing.item_x, self.spacing.item_x) }
    }

    /// Marge entre l'en-tête de la page et le champ de recherche : 12 dans le client, `before` ailleurs.
    pub fn friend_page_top(&self, before: i8) -> i8 {
        if self.calque() { 12 } else { before }
    }

    /// Dont l'avatar d'une ligne d'ami est remonté au-dessus de l'axe du texte (2,75 dans le client : l'avatar de 32
    /// est aligné en haut du bloc nom et seconde ligne, qui fait 37,5) ; 0 ailleurs.
    pub fn friend_avatar_lift(&self) -> f32 {
        if self.calque() { 2.75 } else { 0.0 }
    }

    /// Au survol d'une ligne, le filet de la ligne suivante (son bord bas) disparaît aussi : client seulement.
    pub fn friend_rule_pairs(&self) -> bool {
        self.calque()
    }

    /// Place laissée entre les boutons d'une ligne et le bord droit de la zone de contenu.
    pub fn friend_row_trail(&self) -> f32 {
        if self.calque() { 20.0 } else { 0.0 }
    }

    /// Corps du nom d'un ami : 16 dans le client, un cran de moins ailleurs.
    pub fn friend_name_size(&self) -> f32 {
        if self.calque() { self.dm_text() } else { self.dm_text() - 1.0 }
    }

    /// Écart entre le nom d'un ami et son identifiant (5 dans le client, `item_x` ailleurs) et couleur de l'identifiant.
    pub fn friend_id(&self) -> (f32, Color32) {
        if !self.calque() {
            return (self.spacing.item_x, self.colors.muted);
        }
        (5.0, if self.onyx() { self.colors.text } else { self.colors.muted })
    }

    /// Seconde ligne d'un ami : `faint` du client pour Onyx, `muted` ailleurs.
    pub fn friend_second_ink(&self) -> Color32 {
        self.client_faint(self.colors.muted)
    }

    /// Écart entre un nom et la puce de tag de serveur (4 dans le client, `item_x` ailleurs).
    pub fn tag_chip_gap(&self) -> f32 {
        if self.calque() { 4.0 } else { self.spacing.item_x }
    }

    /// Fond de la puce de tag de serveur d'une ligne d'ami ou de MP : `selected` pour Onyx, `bg3` ailleurs.
    pub fn tag_chip_fill(&self) -> Color32 {
        if self.onyx() { self.colors.selected } else { self.colors.bg3 }
    }

    /// Titre « En ligne — n » : graisse et couleur (500 et texte pour Onyx ; demi-gras et `muted` ailleurs).
    pub fn friend_count_look(&self) -> (Weight, Color32) {
        if !self.calque() {
            return (Weight::Demi, self.colors.muted);
        }
        (Weight::Medium, if self.onyx() { self.colors.text } else { self.colors.muted })
    }

    /// Espaces de la liste : sous le champ, au-dessus du titre, sous le titre (8, 16 et 16 dans le client).
    pub fn friend_list_gaps(&self, field_gap: f32, title_gap: f32) -> (f32, f32, f32) {
        if self.calque() { (8.0, 16.0, 16.0) } else { (field_gap, 0.0, title_gap) }
    }

    // --- Colonne « En ligne » ---

    /// Corps du titre de la colonne : 20 dans le client, celui des titres ailleurs.
    pub fn active_title_size(&self) -> f32 {
        if self.calque() { 20.0 } else { self.typography.title }
    }

    /// Carte de la colonne : rayon, marge intérieure et écart (16, 16 et 12 dans le client ; 14, 14 et `before_gap` ailleurs).
    pub fn active_card(&self, before_gap: f32) -> ActiveCard {
        if self.calque() { ActiveCard { radius: 16, pad: 16.0, gap: 12.0 } } else { ActiveCard { radius: 14, pad: 14.0, gap: before_gap } }
    }

    /// Fond de la tête d'une carte : le gris du client à 8 % sur le fond pour Onyx, `bg1` ailleurs.
    pub fn active_head_fill(&self) -> Color32 {
        if self.onyx() { over(Self::client_grey(20), self.colors.bg2) } else { self.colors.bg1 }
    }

    /// Ombre d'une carte : `0 1 4` noir à 14 % pour Onyx, aucune ailleurs.
    pub fn active_card_shadow(&self) -> Shadow {
        if self.onyx() { Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(36) } } else { Shadow::NONE }
    }

    /// Nom dans la tête d'une carte : texte pour Onyx, texte fort ailleurs.
    pub fn active_name_ink(&self) -> Color32 {
        if self.onyx() { self.colors.text } else { self.colors.text_strong }
    }

    /// Résumé sous le nom : corps (14 dans le client) et couleur.
    pub fn active_summary(&self) -> (f32, Color32) {
        (if self.calque() { 14.0 } else { self.typography.body - 1.0 }, self.client_faint(self.colors.muted))
    }

    /// Corps du nom du salon, corps du nom du serveur et couleur de ce dernier, dans une carte vocale.
    pub fn active_voice(&self) -> (f32, f32, Color32) {
        let (channel, server) = if self.calque() { (14.0, 12.0) } else { (self.typography.body - 1.0, self.typography.small + 1.0) };
        (channel, server, self.client_faint(self.colors.muted))
    }

    /// Chevauchement des visages d'une carte vocale : 2 dans le client, `before` ailleurs.
    pub fn active_face_overlap(&self, before: f32) -> f32 {
        if self.calque() { 2.0 } else { before }
    }

    /// L'image du serveur d'une carte vocale est ronde (client).
    pub fn active_server_round(&self) -> bool {
        self.calque()
    }

    /// Image d'activité : rayon et côté de l'icône de l'application dans l'en-tête (4 et 24 dans le client).
    pub fn active_activity(&self, before_radius: u8, before_icon: f32) -> (u8, f32) {
        if self.calque() { (4, 24.0) } else { (before_radius, before_icon) }
    }

    /// Fond de l'insigne haut-parleur d'une carte vocale : fond des menus pour Onyx, `bg3` ailleurs.
    pub fn active_badge_fill(&self) -> Color32 {
        if self.onyx() { self.colors.menu_bg } else { self.colors.bg3 }
    }

    // --- Colonne des messages privés ---

    /// Marge latérale de la bande de recherche de la colonne des MP : 8 dans le client, celle du titre ailleurs.
    pub fn dm_head_x(&self) -> f32 {
        if self.calque() { 8.0 } else { self.spacing.guild_title_x }
    }

    /// Entrées du haut des MP : (icône, retrait de l'icône, retrait du texte) depuis le bord de la ligne ;
    /// `None` : l'icône occupe la place d'un avatar.
    pub fn dm_entry_parts(&self) -> Option<(f32, f32, f32)> {
        self.calque().then_some((20.0, 8.0, 40.0))
    }

    /// Graisse du libellé d'une entrée du haut : moyenne partout dans le client, demi-grasse si choisie ailleurs.
    pub fn dm_entry_weight(&self, selected: bool) -> Weight {
        if selected && !self.calque() { Weight::Demi } else { Weight::Medium }
    }

    /// Texte au repos d'une entrée ou d'une ligne de MP : `faint` du client pour Onyx, `channel_idle` ailleurs.
    pub fn dm_rest_ink(&self) -> Color32 {
        self.client_faint(self.colors.channel_idle)
    }

    /// Filet au-dessus de l'en-tête « Messages privés » : espace au-dessus, espace au-dessous, couleur.
    pub fn dm_head_rule(&self) -> Option<(f32, f32, Color32)> {
        self.calque().then_some((12.0, 12.0, self.colors.separator))
    }

    /// En-tête « Messages privés » : couleur du titre, côté du « + », sa distance au bord droit et sa couleur.
    pub fn dm_head_look(&self) -> (Color32, f32, f32, Color32) {
        if self.calque() {
            return (self.colors.channel_idle, 16.0, 16.0, self.client_faint(self.colors.faint));
        }
        let side = Self::icon_side(self.typography.button);
        (self.colors.muted, side, self.spacing.mention_inset, self.colors.muted)
    }

    /// Rond derrière la croix d'une ligne de MP : diamètre (18 dans le client), aucun ailleurs.
    pub fn dm_cross_disc(&self) -> Option<f32> {
        self.calque().then_some(18.0)
    }

    // --- Panneau utilisateur, menus, infobulle du rail ---

    /// Écart entre les boutons du panneau utilisateur : 8 dans le client, `before` ailleurs.
    pub fn panel_button_gap(&self, before: f32) -> f32 {
        if self.calque() { 8.0 } else { before }
    }

    /// Hauteur d'une ligne de menu dont la marque de droite fait `mark` de côté (0 : aucune) :
    /// 34 sans icône, 36 avec une icône de 20 dans le client ; `before` ailleurs.
    pub fn menu_row_height(&self, mark: f32, before: f32) -> f32 {
        if self.calque() { mark.max(18.0) + 16.0 } else { before }
    }

    /// Côté d'une icône de fin de ligne de menu : 20 dans le client, `before` ailleurs.
    pub fn menu_icon_side(&self, before: f32) -> f32 {
        if self.calque() { 20.0 } else { before }
    }

    /// Rayon du fond d'une ligne de menu survolée : 2 dans le client, 4 au plus ailleurs.
    pub fn menu_row_radius(&self) -> CornerRadius {
        if self.calque() { CornerRadius::same(2) } else { self.r_row().at_most(4) }
    }

    /// Contour du cadre d'un menu : le gris du client à 20 % (celui des filets) pour Onyx, le contour ordinaire ailleurs.
    pub fn menu_stroke(&self) -> Stroke {
        if self.onyx() { Stroke::new(self.shapes.border, self.colors.panel_border) } else { self.border() }
    }

    /// Écart vertical entre deux lignes d'un menu : aucun dans le client (les lignes se touchent), `before` ailleurs.
    pub fn menu_row_gap(&self, before: f32) -> f32 {
        if self.calque() { 0.0 } else { before }
    }

    /// Largeur maximale du nom dans l'infobulle du rail : 176 dans le client (200 avec les marges), 220 ailleurs.
    pub fn rail_tip_width(&self) -> f32 {
        if self.calque() { 176.0 } else { 220.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{over, Preset};

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const AUTRES: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    fn grey(a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, a)
    }

    fn rgb(hex: u32) -> Color32 {
        Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    }

    /// Onglets : 32 de haut, 12 de marge, rayon des contrôles, 16 entre deux ; les autres préréglages gardent les leurs.
    #[test]
    fn friend_tabs_are_32_high_with_the_control_radius() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.friend_tab_height(), t.friend_tab_pad_x(), t.friend_tab_radius(), t.friend_tab_gap(8.0)), (Some(32.0), 12.0, t.r_control(), 16.0), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.friend_tab_height(), t.friend_tab_pad_x(), t.friend_tab_radius(), t.friend_tab_gap(8.0)), (None, t.spacing.item_x, t.r_row().at_most(4), 8.0), "{}", p.key());
        }
    }

    /// En-tête de la page : icône de 20 dans une case de 32 (couleur des salons pour Onyx), point de 4 entre deux marges de 4.
    #[test]
    fn friend_head_icon_and_dot_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let onyx = p == Preset::Onyx;
            assert_eq!(t.friend_head_icon(24.0), (20.0, 32.0, if onyx { t.colors.channel_idle } else { t.colors.muted }), "{}", p.key());
            assert_eq!(t.friend_head_dot(16.0), (12.0, if onyx { t.colors.selected } else { t.colors.faint }), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.friend_head_icon(24.0), t.friend_head_dot(16.0)), ((24.0, 24.0, t.colors.muted), (16.0, t.colors.faint)), "{}", p.key());
        }
    }

    /// Champ de recherche : 40 de haut, rayon des contrôles, loupe de 16 à 12, texte à 39.
    #[test]
    fn friend_search_field_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.search_height(), t.friend_search_radius(), t.friend_search_icon()), (40.0, t.r_control(), (16.0, 12.0, 39.0)), "{}", p.key());
            assert_eq!(t.friend_search_edge(), (p == Preset::Onyx).then_some(rgb(0x242426)), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.search_height(), t.field_height().max((t.layout.small_avatar * 1.5).round()), "{}", p.key());
            assert_eq!((t.friend_search_radius(), t.friend_search_edge()), (t.r_card(), None), "{}", p.key());
            let side = Tokens::icon_side(t.typography.body);
            let (pad, gap) = (t.spacing.item_x * 1.5, t.spacing.item_x);
            assert_eq!(t.friend_search_icon(), (side, pad, (pad + side + gap).round()), "{}", p.key());
        }
    }

    /// Lignes d'amis : avatar à 24 de la colonne, fond de survol débordant de 10 à gauche et en retrait de 10 à
    /// droite, filet de 6 à 20, boutons à 20 du bord, nom de 16, identifiant à 5, puce à 4.
    #[test]
    fn friend_rows_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let onyx = p == Preset::Onyx;
            assert_eq!(t.friend_page_margin(30), (24, 16), "{}", p.key());
            assert_eq!((t.friend_row_bleed(), t.friend_row_rule(), t.friend_row_trail()), ((10.0, -10.0), (6.0, 20.0), 20.0), "{}", p.key());
            assert!(t.friend_rule_pairs(), "{}", p.key());
            assert_eq!((t.friend_page_top(16), t.friend_avatar_lift()), (12, 2.75), "{}", p.key());
            assert_eq!(t.friend_name_size(), 16.0, "{}", p.key());
            assert_eq!(t.friend_id(), (5.0, if onyx { t.colors.text } else { t.colors.muted }), "{}", p.key());
            assert_eq!(t.friend_second_ink(), if onyx { rgb(0x81828a) } else { t.colors.muted }, "{}", p.key());
            assert_eq!((t.tag_chip_gap(), t.tag_chip_fill()), (4.0, if onyx { t.colors.selected } else { t.colors.bg3 }), "{}", p.key());
            assert_eq!(t.friend_count_look(), (Weight::Medium, if onyx { t.colors.text } else { t.colors.muted }), "{}", p.key());
            assert_eq!(t.friend_list_gaps(16.0, 4.0), (8.0, 16.0, 16.0), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            let x = t.spacing.item_x;
            assert_eq!(t.friend_page_margin(30), (30, 30), "{}", p.key());
            assert_eq!((t.friend_row_bleed(), t.friend_row_rule(), t.friend_row_trail()), ((x, x), (x, x), 0.0), "{}", p.key());
            assert!(!t.friend_rule_pairs(), "{}", p.key());
            assert_eq!((t.friend_page_top(16), t.friend_avatar_lift()), (16, 0.0), "{}", p.key());
            assert_eq!(t.friend_name_size(), t.dm_text() - 1.0, "{}", p.key());
            assert_eq!((t.friend_id(), t.friend_second_ink()), ((x, t.colors.muted), t.colors.muted), "{}", p.key());
            assert_eq!((t.tag_chip_gap(), t.tag_chip_fill()), (x, t.colors.bg3), "{}", p.key());
            assert_eq!(t.friend_count_look(), (Weight::Demi, t.colors.muted), "{}", p.key());
            assert_eq!(t.friend_list_gaps(16.0, 4.0), (16.0, 0.0, 4.0), "{}", p.key());
        }
    }

    /// Le `faint` du client ne remplace celui d'Onyx qu'aux endroits relevés, et pas dans un Onyx réglé à la main.
    #[test]
    fn client_faint_is_onyx_only_and_respects_a_tuned_token() {
        let o = Preset::Onyx.tokens();
        assert_eq!(o.client_faint(o.colors.muted), rgb(0x81828a));
        let mut tuned = Preset::Onyx.tokens();
        tuned.colors.faint = rgb(0xaaaaaa);
        assert_eq!(tuned.client_faint(tuned.colors.muted), tuned.colors.muted);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Clair, Preset::Rouille, Preset::Minuit] {
            let t = p.tokens();
            assert_eq!(t.client_faint(t.colors.muted), t.colors.muted, "{}", p.key());
        }
    }

    /// Colonne « En ligne » : titre de 20, carte de rayon 16 à marge 16 et 12 d'écart, tête à 8 % de gris et ombre
    /// `0 1 4` (Onyx), textes de 14 et 12, visages à 2, image de serveur ronde, activité à rayon 4 et icône de 24.
    #[test]
    fn active_column_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let onyx = p == Preset::Onyx;
            assert_eq!((t.active_title_size(), t.active_card(16.0)), (20.0, ActiveCard { radius: 16, pad: 16.0, gap: 12.0 }), "{}", p.key());
            assert_eq!(t.active_head_fill(), if onyx { over(grey(20), t.colors.bg2) } else { t.colors.bg1 }, "{}", p.key());
            let shadow = Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(36) };
            assert_eq!(t.active_card_shadow(), if onyx { shadow } else { Shadow::NONE }, "{}", p.key());
            assert_eq!(t.active_name_ink(), if onyx { t.colors.text } else { t.colors.text_strong }, "{}", p.key());
            let faint = if onyx { rgb(0x81828a) } else { t.colors.muted };
            assert_eq!((t.active_summary(), t.active_voice()), ((14.0, faint), (14.0, 12.0, faint)), "{}", p.key());
            assert_eq!((t.active_face_overlap(6.0), t.active_server_round(), t.active_activity(8, 32.0)), (2.0, true, (4, 24.0)), "{}", p.key());
            assert_eq!(t.active_badge_fill(), if onyx { t.colors.menu_bg } else { t.colors.bg3 }, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.active_title_size(), t.active_card(16.0)), (t.typography.title, ActiveCard { radius: 14, pad: 14.0, gap: 16.0 }), "{}", p.key());
            assert_eq!((t.active_head_fill(), t.active_card_shadow(), t.active_name_ink()), (t.colors.bg1, Shadow::NONE, t.colors.text_strong), "{}", p.key());
            assert_eq!((t.active_summary(), t.active_voice()), ((t.typography.body - 1.0, t.colors.muted), (t.typography.body - 1.0, t.typography.small + 1.0, t.colors.muted)), "{}", p.key());
            assert_eq!((t.active_face_overlap(6.0), t.active_server_round(), t.active_activity(8, 32.0), t.active_badge_fill()), (6.0, false, (8, 32.0), t.colors.bg3), "{}", p.key());
        }
    }

    /// Colonne des MP : bande de recherche à 8, entrées du haut (icône de 20 à 8, texte à 40, entrée de 38), filet de
    /// 12 sous « Messages privés », « + » de 16 à 16 du bord, croix dans un rond de 18.
    #[test]
    fn dm_column_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let onyx = p == Preset::Onyx;
            assert_eq!(t.dm_head_x(), 8.0, "{}", p.key());
            assert_eq!(t.dm_entry_row(), 38.0, "{}", p.key());
            assert_eq!((t.dm_entry_parts(), t.dm_entry_weight(true), t.dm_entry_weight(false)), (Some((20.0, 8.0, 40.0)), Weight::Medium, Weight::Medium), "{}", p.key());
            assert_eq!(t.dm_rest_ink(), if onyx { rgb(0x81828a) } else { t.colors.channel_idle }, "{}", p.key());
            assert_eq!(t.dm_head_rule(), Some((12.0, 12.0, t.colors.separator)), "{}", p.key());
            assert_eq!(t.dm_head_look(), (t.colors.channel_idle, 16.0, 16.0, if onyx { rgb(0x81828a) } else { t.colors.faint }), "{}", p.key());
            assert_eq!(t.dm_cross_disc(), Some(18.0), "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.dm_head_x(), t.spacing.guild_title_x, "{}", p.key());
            assert_eq!(t.dm_entry_row(), t.spacing.channel_row.max(t.layout.small_avatar + 2.0 * t.spacing.item_y), "{}", p.key());
            assert_eq!((t.dm_entry_parts(), t.dm_entry_weight(true), t.dm_entry_weight(false)), (None, Weight::Demi, Weight::Medium), "{}", p.key());
            assert_eq!((t.dm_rest_ink(), t.dm_head_rule(), t.dm_cross_disc()), (t.colors.channel_idle, None, None), "{}", p.key());
            assert_eq!(t.dm_head_look(), (t.colors.muted, Tokens::icon_side(t.typography.button), t.spacing.mention_inset, t.colors.muted), "{}", p.key());
        }
    }

    /// Panneau utilisateur : 8 entre les groupes de boutons ; menus : lignes de 34 (36 avec une icône de 20), rayon 2,
    /// contour à 20 % de gris (Onyx) ; infobulle du rail : 176 de large.
    #[test]
    fn panel_menu_and_rail_tip_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.panel_button_gap(2.0), t.menu_icon_side(18.0), t.menu_row_radius(), t.rail_tip_width()), (8.0, 20.0, CornerRadius::same(2), 176.0), "{}", p.key());
            assert_eq!([0.0, 18.0, 20.0].map(|m| t.menu_row_height(m, 32.0)), [34.0, 34.0, 36.0], "{}", p.key());
            let want = if p == Preset::Onyx { Stroke::new(t.shapes.border, t.colors.panel_border) } else { t.border() };
            assert_eq!(t.menu_stroke(), want, "{}", p.key());
            assert_eq!(t.menu_row_gap(4.0), 0.0, "{}", p.key());
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.panel_button_gap(2.0), t.menu_icon_side(18.0), t.menu_row_radius(), t.rail_tip_width()), (2.0, 18.0, t.r_row().at_most(4), 220.0), "{}", p.key());
            assert_eq!([0.0, 18.0, 20.0].map(|m| t.menu_row_height(m, 32.0)), [32.0; 3], "{}", p.key());
            assert_eq!((t.menu_stroke(), t.menu_row_gap(4.0)), (t.border(), 4.0), "{}", p.key());
        }
    }
}
