//! Fil de discussion et zone de saisie dans les préréglages calqués (Sombre,
//! Cendre, Onyx, Clair), aux mesures relevées sur le client : texte formaté
//! (code, divulgâcheur, mentions, titres), en-tête et mode compact, réactions,
//! réponse citée, embeds, filets, bandeau, boutons de la saisie, barre
//! d'actions. Chaque valeur propre au calque passe par ici, en petite fonction
//! pure essayée ; les autres préréglages gardent leur rendu d'avant (branche
//! `else` de chaque fonction).

use super::shell::lerp_color;
use super::{client_grey_pct, contrast_ratio, over, Preset, Tokens, Weight, MIN_MUTED, MIN_TEXT};
use eframe::egui::{self, Color32, CornerRadius, Stroke};

/// Couleurs d'un sondage dans le client (réponses, barres, contours de ma réponse et de la gagnante).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PollLook {
    pub answer_fill: Color32,
    pub bar: Color32,
    pub bar_mine: Color32,
    pub stroke_mine: Color32,
    pub bar_winner: Color32,
    pub stroke_winner: Color32,
}

/// Fond arrondi peint sous un passage de texte, un rectangle par ligne du passage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pill {
    pub fill: Color32,
    pub stroke: Stroke,
    pub radius: u8,
    /// Marge latérale, réservée dans la ligne de chaque côté du passage.
    pub pad: f32,
}

/// Largeur de plus qu'un embed sans grand média peut prendre par rapport à un embed à image
/// (521 contre 432 contour compris, valeur relevée sur le client).
pub const EMBED_TEXT_EXTRA: f32 = 89.0;

/// Mesures d'un embed dans le client : texte courant, émojis, icônes, pied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EmbedText {
    /// Corps et interligne de la description et des valeurs de champ.
    pub size: f32,
    pub line: f32,
    /// Côté d'un émoji dans ces textes.
    pub emoji: f32,
}

/// Mesures du bandeau « nouveaux messages » du haut de la liste.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerLook {
    pub height: f32,
    pub left: f32,
    pub right: f32,
    /// Fondu d'apparition, en secondes.
    pub fade: f32,
}

/// Fondu de survol des pastilles de texte (mention : 50 ms, divulgâcheur : 200 ms).
/// Marge latérale d'une mention, de chaque côté.
pub const MENTION_PAD: f32 = 2.0;
pub const MENTION_FADE: f32 = 0.05;
pub const SPOILER_FADE: f32 = 0.2;
/// Fondu du fond d'une réaction et de la ligne citée d'une réponse.
pub const REACTION_FADE: f32 = 0.1;
pub const REPLY_FADE: f32 = 0.05;
/// Fondu du survol des boutons de droite de la saisie.
pub const COMPOSER_FADE: f32 = 0.2;

impl Tokens {
    /// Le préréglage suit les mesures du client pour le fil et la saisie.
    fn chat(&self) -> bool {
        self.calque()
    }

    // --- Fichiers à envoyer (cartes de la saisie) ---

    /// Rayon d'une carte : 8 dans le client, celui des embeds ailleurs.
    pub fn upload_card_radius(&self) -> CornerRadius {
        if self.chat() { CornerRadius::same(8) } else { self.r_embed() }
    }

    /// Rayon de l'aperçu dans la carte : 4 dans le client, celui des lignes ailleurs.
    pub fn upload_preview_radius(&self) -> CornerRadius {
        if self.chat() { CornerRadius::same(4) } else { self.r_row() }
    }

    /// Corps du nom du fichier : 14 dans le client, le corps du texte ailleurs.
    pub fn upload_name_size(&self) -> f32 {
        if self.chat() { 14.0 } else { self.typography.body }
    }

    // --- Bloc de code et code en ligne ---

    /// Corps et interligne d'un bloc de code : 14 et 18 dans le client (le corps du message ailleurs).
    pub fn code_block_text(&self) -> Option<(f32, f32)> {
        self.chat().then_some((14.0, 18.0))
    }

    /// Couleur d'une classe de coloration syntaxique. Les classes riches (types, fonctions, constantes,
    /// attributs, balises, ponctuation) se déduisent des quatre jetons existants et du texte : aucun
    /// jeton de plus dans les fichiers de thème, et le contraste reste borné par ceux de départ.
    pub fn code_color(&self, class: crate::state::markdown::Class) -> Color32 {
        use crate::state::markdown::Class;
        let (c, m) = (&self.colors, &self.markdown);
        match class {
            Class::Plain => c.text,
            Class::Keyword | Class::Tag => m.keyword,
            Class::String | Class::Added => m.string,
            Class::Number | Class::Type | Class::Constant => m.number,
            Class::Comment => m.comment,
            Class::Removed => c.danger,
            Class::Function => lerp_color(m.keyword, c.text, 0.4),
            Class::Attribute => lerp_color(m.string, c.text, 0.4),
            Class::Punctuation => lerp_color(c.text, m.comment, 0.5),
        }
    }

    /// Corps et interligne du sous-texte (`-#`) : 14 et 19 dans le client ; `None` ailleurs (le petit corps d'avant).
    pub fn subtext_text(&self) -> Option<(f32, f32)> {
        self.chat().then_some((14.0, 19.0))
    }

    /// Largeur d'une citation dans `avail` : au plus 90 % de celle du message dans le client, pleine largeur ailleurs.
    /// (À ne pas confondre avec `markdown.quote_width`, la largeur de la barre.)
    pub fn quote_block_width(&self, avail: f32) -> f32 {
        if self.chat() { (avail * 0.9).floor() } else { avail }
    }

    /// Largeur d'un bloc de code dans `avail` : au plus 90 % de celle du message dans le client.
    pub fn code_block_width(&self, avail: f32) -> f32 {
        if self.chat() { (avail * 0.9).floor() } else { avail }
    }

    /// Corps du code en ligne dans un texte de corps `size` : 85 % dans le client.
    pub fn inline_code_size(&self, size: f32) -> f32 {
        if self.chat() { (size * 0.85).round() } else { size }
    }

    /// Fond du code en ligne : arrondi de 4, contour de 1, 3 de marge latérale (client) ;
    /// ailleurs, l'aplat d'avant (peint par la police du texte).
    pub fn inline_code_pill(&self) -> Option<Pill> {
        self.chat().then(|| Pill { fill: self.markdown.code_bg, stroke: Stroke::new(1.0, self.colors.border), radius: 4, pad: 3.0 })
    }

    // --- Divulgâcheur ---

    /// Fond d'un divulgâcheur à l'avancement `k` du survol : l'aplat du jeton, un cran plus clair
    /// au survol, arrondi de 4 ; révélé, un fond léger (le jeton `hover`) reste.
    pub fn spoiler_pill(&self, revealed: bool, k: f32) -> Option<Pill> {
        if !self.chat() {
            return None;
        }
        let fill = if revealed { self.colors.hover } else { lerp_color(self.markdown.spoiler, self.spoiler_hover(), k) };
        Some(Pill { fill, stroke: Stroke::NONE, radius: 4, pad: 0.0 })
    }

    /// Divulgâcheur masqué survolé : le jeton éclairci d'un cinquième vers le blanc.
    pub fn spoiler_hover(&self) -> Color32 {
        lerp_color(self.markdown.spoiler, Color32::WHITE, 0.2)
    }

    // --- Mentions et horodatage ---

    /// Pastille d'une mention de fond `fill`, à l'avancement `k` du survol (mention cliquable) :
    /// arrondi de 3, 2 de marge latérale ; au survol, fond d'accent plein.
    pub fn mention_pill(&self, fill: Color32, k: f32) -> Option<Pill> {
        self.chat().then(|| Pill { fill: lerp_color(fill, self.colors.accent, k), stroke: Stroke::NONE, radius: 3, pad: MENTION_PAD })
    }

    /// Texte d'une mention de couleur `ink`, à l'avancement `k` du survol : `on_accent` sur le fond d'accent.
    pub fn mention_ink(&self, ink: Color32, k: f32) -> Color32 {
        if self.chat() { lerp_color(ink, self.colors.on_accent, k) } else { ink }
    }

    /// Graisse des mentions : moyenne (500) dans le client.
    pub fn mention_weight(&self) -> Weight {
        if self.chat() { Weight::Medium } else { Weight::Regular }
    }

    /// Pastille d'un horodatage `<t:…>` : `#97979f` à 16 %, arrondi de 3 (client).
    pub fn time_pill(&self) -> Option<Pill> {
        self.chat().then(|| Pill { fill: self.press_fill(), stroke: Stroke::NONE, radius: 3, pad: MENTION_PAD })
    }

    // --- Titres, citations, listes ---

    /// Espaces avant et après un titre : 16 et 8 (8 avant s'il ouvre le message) dans le client.
    pub fn heading_gaps(&self, first: bool) -> Option<(f32, f32)> {
        self.chat().then_some((if first { 8.0 } else { 16.0 }, 8.0))
    }

    /// Interligne d'un titre de corps `size` : 1,375 fois son corps dans le client.
    pub fn heading_leading(&self, size: f32) -> Option<f32> {
        self.chat().then(|| (size * 1.375).round())
    }

    /// Texte d'une citation : atténué (`muted`) dans le client.
    pub fn quote_ink(&self) -> Color32 {
        if self.chat() { self.colors.muted } else { self.colors.text }
    }

    /// Puce d'une liste à puces au niveau `depth` : « • » puis « ◦ » dans le client, « • » ailleurs.
    pub fn list_bullet(&self, depth: u8) -> &'static str {
        if self.chat() && depth > 0 { "◦" } else { "•" }
    }

    /// Couleur de la puce : celle du texte dans le client, atténuée ailleurs.
    pub fn list_bullet_ink(&self) -> Color32 {
        if self.chat() { self.colors.text } else { self.colors.muted }
    }

    /// Corps de « (modifié) » : 10 dans le client, le petit corps ailleurs.
    pub fn edited_size(&self) -> f32 {
        if self.chat() { 10.0 } else { self.typography.small }
    }

    // --- En-tête, mode compact, états du message ---

    /// Graisse du nom d'un auteur sans style de profil : moyenne dans le client, demi-grasse ailleurs.
    pub fn author_weight(&self) -> Weight {
        if self.chat() { Weight::Medium } else { Weight::Demi }
    }

    /// Graisse de l'heure d'un en-tête.
    pub fn stamp_weight(&self) -> Weight {
        if self.chat() { Weight::Medium } else { Weight::Regular }
    }

    /// Écart entre le nom et l'heure : 4 dans le client, l'écart ordinaire (`None`) ailleurs.
    pub fn header_gap(&self) -> Option<f32> {
        self.chat().then_some(4.0)
    }

    /// Heure d'un message groupé survolé, de largeur `w`, dans le retrait qui commence à `left` :
    /// bord droit à 4 du texte dans le client, centrée ailleurs.
    pub fn grouped_stamp_x(&self, left: f32, w: f32) -> f32 {
        let indent = self.message_indent();
        if self.chat() { left + indent - 4.0 - w } else { left + (indent - w) / 2.0 }
    }

    /// Coins du voile de survol d'un message : ceux de droite arrondis de 4 dans le client.
    pub fn message_veil_radius(&self) -> CornerRadius {
        if self.chat() { CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 } } else { self.r_hover() }
    }

    /// Fonds d'un message qui me mentionne à l'avancement `k` du survol : (fond, couche en plus).
    /// Dans le client le fond s'allège de moitié au survol ; ailleurs, une couche s'ajoute.
    pub fn mention_row_fills(&self, k: f32) -> (Color32, Color32) {
        let row = self.markdown.mention_row;
        if self.chat() { (row.gamma_multiply(1.0 - 0.5 * k), Color32::TRANSPARENT) } else { (row, row.gamma_multiply(0.5 * k)) }
    }

    /// Fond d'un message visé par un saut ou un lien, et barre de 2 à gauche, à l'avancement `k`
    /// du fondu : accent à 16 % et barre de la couleur de mention dans le client.
    pub fn flash_fills(&self, k: f32) -> (Color32, Option<Color32>) {
        if self.chat() {
            (self.colors.accent.linear_multiply(0.16 * k), Some(self.markdown.mention_text.gamma_multiply(k)))
        } else {
            (self.markdown.mention_bg.gamma_multiply(k), None)
        }
    }

    /// Mode compact : retrait suspendu mesuré depuis le bord du message (80 dans le client) ; `None`
    /// ailleurs, où la ligne repart du bord et le retrait des pièces jointes est `compact_indent`.
    pub fn compact_hang(&self) -> Option<f32> {
        self.chat().then_some(self.spacing.compact_indent)
    }

    /// Heure du mode compact : corps 11 dans une boîte alignée à droite, de 36 (horloge de 12 h) ou
    /// 50 (24 h) ; marge de 4 avant le nom.
    pub fn compact_stamp(&self, h24: bool) -> (f32, f32, f32) {
        (11.0, if h24 { 50.0 } else { 36.0 }, 4.0)
    }

    /// Un message fait d'émojis seuls s'affiche en grand : pas en mode compact dans le client.
    pub fn jumbo_allowed(&self, compact: bool) -> bool {
        !(self.chat() && compact)
    }

    // --- Réactions ---

    /// Hauteur d'une pastille de réaction : 30 dans le client ; ailleurs 24 pour un contrôle de 32,
    /// jamais moins que son compte et un peu d'air.
    pub fn reaction_height(&self) -> f32 {
        if self.chat() {
            30.0
        } else {
            (self.spacing.control_height - 2.0 * self.spacing.item_y).max((self.typography.button * 1.35).ceil() + self.spacing.item_y)
        }
    }

    /// Côté de l'émoji d'une pastille de réaction : 20 dans le client ; les deux tiers de la pastille ailleurs.
    pub fn reaction_emoji(&self) -> f32 {
        if self.chat() { 20.0 } else { (self.reaction_height() * 2.0 / 3.0).round() }
    }

    /// Fond, contour et couleur du compte d'une pastille de réaction, à l'avancement `k` du survol.
    /// `mine` : ma réaction ; `burst` : super-réaction (les autres le sont rarement).
    pub fn reaction_ink(&self, mine: bool, burst: bool, k: f32) -> (Color32, Color32, Color32) {
        let c = &self.colors;
        if !self.chat() {
            let fill = self.card_fill();
            return match (mine, burst) {
                (true, _) => (self.accent_tint(), c.accent, c.text_strong),
                (false, true) => (fill, c.link, c.text),
                (false, false) => (fill, fill, c.muted),
            };
        }
        let rest = self.colors.hover;
        // Onyx, relevé sur le client : survolée, fond à 20 % et contour à 16 % du gris du client.
        let onyx = self.base == Preset::Onyx;
        let hot = if onyx { self.hover_at(20) } else { self.press_fill() };
        if mine {
            return (c.accent.linear_multiply(0.24), c.accent, self.reaction_count_mine());
        }
        let fill = lerp_color(rest, hot, k);
        let (stroke, count) = if burst {
            (c.link, c.text)
        } else {
            (if onyx { lerp_color(Color32::TRANSPARENT, self.hover_at(16), k) } else { Color32::TRANSPARENT }, lerp_color(c.muted, c.text_strong, k))
        };
        (fill, stroke, count)
    }

    /// Compte de ma réaction : la couleur du texte des mentions si elle tient le contraste sur le
    /// fond de la pastille, le texte fort sinon.
    pub fn reaction_count_mine(&self) -> Color32 {
        let ink = self.markdown.mention_text;
        let ground = over(self.colors.accent.linear_multiply(0.24), self.colors.bg2);
        if contrast_ratio(ink, ground) >= MIN_TEXT { ink } else { self.colors.text_strong }
    }

    // --- Réponse citée ---

    /// Corps du texte de la ligne citée : 14 dans le client, le petit corps ailleurs.
    pub fn reply_size(&self) -> f32 {
        if self.chat() { 14.0 } else { self.typography.small }
    }

    /// Côté du mini-avatar de la ligne citée : 16 dans le client.
    pub fn reply_avatar(&self) -> f32 {
        if self.chat() { 16.0 } else { Self::icon_side(self.typography.small) }
    }

    /// Texte de la ligne citée à l'avancement `k` du survol de la ligne : `text` puis texte fort (client), `muted` ailleurs.
    pub fn reply_ink(&self, k: f32) -> Color32 {
        if self.chat() { lerp_color(self.colors.text, self.colors.text_strong, k) } else { self.colors.muted }
    }

    /// Opacité du nom cité : 0,64 dans le client.
    pub fn reply_name_opacity(&self) -> f32 {
        if self.chat() { 0.64 } else { 1.0 }
    }

    /// Rayon du trait coudé de la réponse : 6 dans le client ; le rayon des lignes ailleurs.
    pub fn reply_spine_radius(&self) -> f32 {
        if self.chat() { 6.0 } else { self.shapes.row }
    }

    /// Trait coudé de la réponse à l'avancement `k` du survol de la ligne : s'éclaircit dans le client.
    pub fn reply_spine_ink(&self, k: f32) -> Color32 {
        if self.chat() { lerp_color(self.markdown.quote_bar, self.colors.muted, k) } else { self.markdown.quote_bar }
    }

    // --- Embeds ---

    /// Rayon de la carte d'un embed : 4 au plus dans le client (les images hors embed gardent
    /// `shapes.embed`), `shapes.embed` ailleurs.
    pub fn embed_card_radius(&self) -> CornerRadius {
        if self.chat() { CornerRadius::same(self.shapes.embed.min(4.0).round() as u8) } else { self.r_embed() }
    }

    /// Rayon du grand média dans un embed : comme la carte dans le client, celui des images ailleurs.
    pub fn embed_media_radius(&self) -> CornerRadius {
        if self.chat() { self.embed_card_radius() } else { self.r_media() }
    }

    /// Largeur maximale d'un embed sans grand média (contour compris) : celle d'un embed à image
    /// (`layout.embed_width`) plus [`EMBED_TEXT_EXTRA`] dans le client, où la carte épouse son
    /// contenu jusque-là ; `None` quand la carte garde sa largeur fixe (grand média, autres préréglages).
    pub fn embed_fit_max(&self, big_media: bool) -> Option<f32> {
        (self.chat() && !big_media).then_some(self.layout.embed_width + EMBED_TEXT_EXTRA)
    }

    /// Texte d'un embed : description et valeurs de champ en 14 / 18, émojis de 18 (client).
    pub fn embed_text(&self) -> Option<EmbedText> {
        self.chat().then_some(EmbedText { size: 14.0, line: 18.0, emoji: 18.0 })
    }

    /// Fond d'une carte d'embed : la surface haute des fenêtres dans les préréglages aux couleurs du client.
    pub fn embed_fill(&self) -> Color32 {
        if self.exact() { self.window_fill() } else { self.card_fill() }
    }

    /// Fond d'une carte de contenu (fichier, sondage, invitation) : la surface des embeds
    /// (`embed_fill`) dans Sombre, Onyx et Clair, le fond des cartes (`card_fill`) ailleurs.
    pub fn content_card_fill(&self) -> Color32 {
        if self.exact() { self.embed_fill() } else { self.card_fill() }
    }

    /// Cadre d'une carte de contenu : celui de `card_frame()`, au fond de `content_card_fill()`.
    /// `card_frame()` reste celui des autres cartes (commandes, demandes, comptes, profil).
    pub fn content_card_frame(&self) -> egui::Frame {
        self.card_frame().fill(self.content_card_fill())
    }

    /// Couleurs d'un sondage : réponse au gris du client à 8 %, barre à 20 %, ma réponse en `accent` à
    /// 20 % cernée de `#8ca0fd` (de `accent` en Clair), la gagnante en `online` à 20 % cernée de `online` ;
    /// les deux contours sont ramenés si besoin à `MIN_MUTED` sur la carte. `None` hors calque.
    pub fn poll_look(&self) -> Option<PollLook> {
        if !self.chat() {
            return None;
        }
        let (c, card) = (&self.colors, self.content_card_fill());
        // Valeur relevée sur le client ; l'accent lui-même dans Clair ou dès qu'il est réglé.
        let mine = if self.base == Preset::Clair || !self.accent_is_preset() { c.accent } else { Color32::from_rgb(0x8c, 0xa0, 0xfd) };
        let tint = |k: Color32| Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), 51);
        let reach = |want: Color32| self.reach(want, &[card], MIN_MUTED);
        Some(PollLook {
            answer_fill: self.tint_muted(),
            bar: client_grey_pct(20),
            bar_mine: tint(c.accent),
            stroke_mine: reach(mine),
            bar_winner: tint(c.online),
            stroke_winner: reach(c.online),
        })
    }

    /// Pied d'un embed : graisse et couleur (500 et `text` dans le client).
    pub fn embed_footer(&self) -> (Weight, Color32) {
        if self.chat() { (Weight::Medium, self.colors.text) } else { (Weight::Regular, self.colors.faint) }
    }

    /// Icône de l'auteur et du pied d'un embed : 24 et 20 dans le client (une ligne de corps ailleurs).
    pub fn embed_icons(&self) -> (f32, f32) {
        if self.chat() {
            (24.0, 20.0)
        } else {
            let side = Self::icon_side(self.typography.body);
            (side, side)
        }
    }

    /// Écart entre le texte d'un embed et sa vignette : 16 dans le client.
    pub fn embed_thumb_gap(&self) -> f32 {
        if self.chat() { 16.0 } else { self.spacing.item_x }
    }

    // --- Fichier joint ---

    /// Carte d'un fichier joint : largeur et marge intérieure (432 et 16 dans le client).
    pub fn file_card(&self) -> Option<(f32, f32)> {
        self.chat().then_some((432.0, 16.0))
    }

    // --- Filets et bandeau ---

    /// Étiquette « NOUVEAU » : corps 10 en gras, hauteur 13, rayon 4 dans le client.
    pub fn new_tag(&self) -> Option<(f32, f32, u8)> {
        self.chat().then_some((10.0, 13.0, 4))
    }

    /// Marge à droite du filet : 14 dans le client, la marge des messages ailleurs.
    pub fn divider_right(&self) -> f32 {
        if self.chat() { 14.0 } else { self.spacing.message_x }
    }

    /// Espaces au-dessus et au-dessous d'un filet sans date : 4 et 4 dans le client, `None` (l'espace
    /// ordinaire entre groupes) ailleurs.
    pub fn bare_divider_gaps(&self) -> Option<(f32, f32)> {
        self.chat().then_some((4.0, 4.0))
    }

    /// Écart entre la date et le filet : 4 dans le client, 8 ailleurs.
    pub fn divider_gap(&self) -> f32 {
        if self.chat() { 4.0 } else { self.spacing.item_x }
    }

    /// Bandeau « nouveaux messages » du haut : hauteur 32, à 8 du bord gauche et 16 du droit, fondu de 0,15 s.
    pub fn banner_look(&self) -> Option<BannerLook> {
        self.chat().then_some(BannerLook { height: 32.0, left: 8.0, right: 16.0, fade: 0.15 })
    }

    // --- Zone de saisie ---

    /// Côté des boutons de droite de la saisie : 32 dans le client (la cible d'un bouton-icône ailleurs).
    pub fn composer_button(&self, fallback: f32) -> f32 {
        if self.chat() { 32.0 } else { fallback }
    }

    /// Distance entre le dernier bouton et le bord intérieur de la carte de saisie : 12 dans le client ;
    /// la marge intérieure de la carte (`None`) ailleurs.
    pub fn composer_buttons_inset(&self) -> Option<f32> {
        self.chat().then_some(12.0)
    }

    /// Fond d'un bouton de la saisie survolé : `#97979f` à 24 % pour Onyx (20 % ailleurs), arrondi de 8 (client).
    pub fn composer_button_fill(&self) -> (Color32, CornerRadius) {
        if self.chat() { (self.hover_at(if self.base == Preset::Onyx { 24 } else { 20 }), CornerRadius::same(8)) } else { (self.colors.row_hover, self.r_row()) }
    }

    /// Durée du fondu de ce survol.
    pub fn composer_button_secs(&self, before: f32) -> f32 {
        if self.chat() { COMPOSER_FADE } else { before }
    }

    /// Ligne « écrit… » : hauteur, graisse du texte et des noms (24, 500 et 600 dans le client).
    pub fn typing_look(&self) -> (f32, Weight, Weight) {
        if self.chat() { (24.0, Weight::Medium, Weight::Demi) } else { ((self.typography.small * 1.5).ceil(), Weight::Demi, Weight::Demi) }
    }

    /// Compteur de caractères dans le coin bas droit de la carte : (corps, distance du bas, distance de la droite).
    pub fn counter_look(&self) -> Option<(f32, f32, f32)> {
        self.chat().then_some((12.0, 12.0, 14.0))
    }

    /// Fond de la barre « Réponse à » et marge de son texte : le fond de la discussion, à 16 du bord (client).
    pub fn reply_bar_look(&self) -> (Color32, f32) {
        if self.chat() { (self.colors.bg2, 16.0) } else { (self.colors.bg1, self.spacing.composer_inner_x) }
    }

    // --- Barre d'actions du message ---

    /// Bouton de la barre d'actions : côté 28, icône 20, rayon 6 dans le client ; ailleurs, côté `fallback`,
    /// l'icône à l'intérieur de la marge et le rayon des lignes (`None` pour l'icône : le calcul d'avant).
    pub fn action_button(&self, fallback: f32) -> (f32, Option<f32>, CornerRadius) {
        if self.chat() { (28.0, Some(20.0), CornerRadius::same(6)) } else { (fallback, None, self.r_row()) }
    }

    /// Séparateur de la barre d'actions : 1 × 24 en `panel_border` dans le client (`None` ailleurs).
    pub fn action_separator(&self) -> Option<(f32, f32, Color32)> {
        self.chat().then_some((1.0, 24.0, self.colors.panel_border))
    }

    /// Fond de la barre d'actions : la surface haute des fenêtres dans les préréglages aux couleurs du client.
    pub fn action_bar_fill(&self) -> Color32 {
        if self.exact() { self.window_fill() } else { self.colors.bg2 }
    }

    /// Agrandissement de l'icône de la barre d'actions survolée : 1,1 dans le client.
    pub fn action_icon_grow(&self) -> f32 {
        if self.chat() { 1.1 } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const OTHERS: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    /// Sous-texte 14 / 19 et citation à 90 % de large dans les calqués ; le rendu d'avant ailleurs.
    #[test]
    fn subtext_and_quotes_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.subtext_text(), t.quote_block_width(500.0)), (Some((14.0, 19.0)), 450.0), "{}", p.key());
        }
        for p in OTHERS {
            let t = p.tokens();
            assert_eq!((t.subtext_text(), t.quote_block_width(500.0)), (None, 500.0), "{}", p.key());
        }
    }

    /// Cartes de contenu sur la surface des embeds (Sombre, Onyx, Clair), le fond des cartes ailleurs ;
    /// couleurs du sondage lisibles sur la carte.
    #[test]
    fn content_cards_and_polls_follow_the_client() {
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!((t.content_card_frame().fill, t.embed_fill(), t.colors.window_bg), (t.colors.window_bg, t.colors.window_bg, t.colors.window_bg), "{}", p.key());
            assert_eq!(t.content_card_frame().stroke, t.card_frame().stroke, "{}", p.key());
        }
        for p in [Preset::Cendre, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            assert_eq!(t.content_card_frame(), t.card_frame(), "{}", p.key());
        }
        for p in CALQUES {
            let t = p.tokens();
            let look = t.poll_look().unwrap_or_else(|| panic!("{}", p.key()));
            let card = t.content_card_fill();
            assert!(contrast_ratio(look.stroke_mine, card) >= MIN_MUTED, "{} ma réponse", p.key());
            assert!(contrast_ratio(look.stroke_winner, card) >= MIN_MUTED, "{} gagnante", p.key());
            assert_eq!((look.answer_fill.a(), look.bar, look.bar_mine.a(), look.bar_winner.a()), (20, client_grey_pct(20), 51, 51), "{}", p.key());
        }
        assert_eq!(Preset::Sombre.tokens().poll_look().map(|l| l.stroke_mine), Some(Color32::from_rgb(0x8c, 0xa0, 0xfd)));
        for p in OTHERS {
            assert_eq!(p.tokens().poll_look(), None, "{}", p.key());
        }
    }

    /// Bloc de code 14 / 18, au plus 90 % de large ; code en ligne à 85 %, fond arrondi de 4 avec contour.
    #[test]
    fn code_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.code_block_text(), t.code_block_width(500.0), t.inline_code_size(16.0)), (Some((14.0, 18.0)), 450.0, 14.0), "{}", p.key());
            let pill = t.inline_code_pill().unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((pill.radius, pill.pad, pill.stroke), (4, 3.0, Stroke::new(1.0, t.colors.border)), "{}", p.key());
        }
        for p in OTHERS {
            let t = p.tokens();
            assert_eq!((t.code_block_text(), t.code_block_width(500.0), t.inline_code_size(16.0), t.inline_code_pill()), (None, 500.0, 16.0, None), "{}", p.key());
        }
    }

    /// Carte d'un fichier à envoyer : rayon 8, aperçu 4, nom en 14 dans le client ;
    /// ailleurs le rayon des embeds, celui des lignes et le corps du texte.
    #[test]
    fn staged_file_card_measures_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.upload_card_radius(), t.upload_preview_radius(), t.upload_name_size()), (CornerRadius::same(8), CornerRadius::same(4), 14.0), "{}", p.key());
        }
        for p in OTHERS {
            let t = p.tokens();
            assert_eq!((t.upload_card_radius(), t.upload_preview_radius(), t.upload_name_size()), (t.r_embed(), t.r_row(), t.typography.body), "{}", p.key());
        }
    }

    /// Divulgâcheur : le jeton arrondi de 4, un cran plus clair au survol, un fond léger révélé.
    #[test]
    fn spoiler_pill_is_lighter_when_hovered_and_stays_when_revealed() {
        for p in CALQUES {
            let t = p.tokens();
            let (rest, hot) = (t.spoiler_pill(false, 0.0), t.spoiler_pill(false, 1.0));
            assert_eq!(rest.map(|r| (r.fill, r.radius)), Some((t.markdown.spoiler, 4)), "{}", p.key());
            assert_eq!(hot.map(|r| r.fill), Some(t.spoiler_hover()), "{}", p.key());
            assert!(crate::theme::contrast::luminance(t.spoiler_hover()) > crate::theme::contrast::luminance(t.markdown.spoiler), "{}", p.key());
            assert_eq!(t.spoiler_pill(true, 1.0).map(|r| r.fill), Some(t.colors.hover), "{}", p.key());
        }
        // Le cran du client (#84858d) Ã  un niveau prÃ¨s par canal.
        let (got, want) = (Preset::Sombre.tokens().spoiler_hover(), Color32::from_rgb(0x84, 0x85, 0x8d));
        assert!([(got.r(), want.r()), (got.g(), want.g()), (got.b(), want.b())].iter().all(|(a, b)| a.abs_diff(*b) <= 1), "{got:?}");
        assert_eq!(Preset::Rouille.tokens().spoiler_pill(false, 0.0), None);
    }

    /// Mention : arrondi de 3, 2 de marge, accent plein et `on_accent` au survol ; horodatage à 16 %.
    #[test]
    fn mention_pill_turns_accent_on_hover() {
        for p in CALQUES {
            let t = p.tokens();
            let (rest, hot) = (t.mention_pill(t.markdown.mention_bg, 0.0), t.mention_pill(t.markdown.mention_bg, 1.0));
            assert_eq!(rest.map(|r| (r.fill, r.radius, r.pad)), Some((t.markdown.mention_bg, 3, 2.0)), "{}", p.key());
            assert_eq!(hot.map(|r| r.fill), Some(t.colors.accent), "{}", p.key());
            assert_eq!((t.mention_ink(t.markdown.mention_text, 0.0), t.mention_ink(t.markdown.mention_text, 1.0)), (t.markdown.mention_text, t.colors.on_accent), "{}", p.key());
            assert_eq!(t.mention_weight(), Weight::Medium);
            assert_eq!(t.time_pill().map(|r| (r.fill, r.radius)), Some((t.press_fill(), 3)), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.mention_pill(t.markdown.mention_bg, 1.0), t.mention_ink(t.markdown.mention_text, 1.0), t.mention_weight(), t.time_pill()), (None, t.markdown.mention_text, Weight::Regular, None));
    }

    /// Titres : 16 avant, 8 après (8 avant s'il ouvre le message), interligne 1,375 ; citation atténuée ; puces.
    #[test]
    fn headings_quotes_and_lists_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.heading_gaps(false), t.heading_gaps(true), t.heading_leading(24.0), t.heading_leading(16.0)), (Some((16.0, 8.0)), Some((8.0, 8.0)), Some(33.0), Some(22.0)), "{}", p.key());
            assert_eq!((t.quote_ink(), t.list_bullet(0), t.list_bullet(1), t.list_bullet_ink(), t.edited_size()), (t.colors.muted, "•", "◦", t.colors.text, 10.0), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.heading_gaps(false), t.heading_leading(24.0), t.quote_ink(), t.list_bullet(1), t.list_bullet_ink(), t.edited_size()), (None, None, t.colors.text, "•", t.colors.muted, t.typography.small));
    }

    /// En-tête : écart de 4, graisses 500, heure d'un groupe alignée à droite à 4 du texte, voile arrondi à droite.
    #[test]
    fn header_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.header_gap(), t.author_weight(), t.stamp_weight()), (Some(4.0), Weight::Medium, Weight::Medium), "{}", p.key());
            // Retrait de 56 : une heure de 30 de large finit à 4 du texte.
            assert_eq!(t.grouped_stamp_x(10.0, 30.0) + 30.0, 10.0 + 56.0 - 4.0, "{}", p.key());
            assert_eq!(t.message_veil_radius(), CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.header_gap(), t.author_weight(), t.stamp_weight(), t.message_veil_radius()), (None, Weight::Demi, Weight::Regular, t.r_hover()));
        assert_eq!(t.grouped_stamp_x(0.0, 20.0), (t.message_indent() - 20.0) / 2.0);
    }

    /// Message qui me mentionne : le fond s'allège de moitié au survol ; message visé : accent à 16 % et barre.
    #[test]
    fn row_states_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let row = t.markdown.mention_row;
            assert_eq!(t.mention_row_fills(0.0), (row, Color32::TRANSPARENT), "{}", p.key());
            let (hot, extra) = t.mention_row_fills(1.0);
            assert_eq!((hot, extra), (row.gamma_multiply(0.5), Color32::TRANSPARENT), "{}", p.key());
            assert!(hot.a() < row.a(), "{}", p.key());
            let (fill, bar) = t.flash_fills(1.0);
            assert_eq!((fill, bar), (t.colors.accent.linear_multiply(0.16), Some(t.markdown.mention_text)), "{}", p.key());
            assert_eq!(t.flash_fills(0.0).1.map(|c| c.a()), Some(0), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert!(t.mention_row_fills(1.0).1.a() > 0);
        assert_eq!(t.flash_fills(1.0), (t.markdown.mention_bg, None));
    }

    /// Mode compact : retrait suspendu de 80 du bord du message, heure de 11 dans une boîte de largeur fixe, pas de « jumbo ».
    #[test]
    fn compact_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.compact_hang(), Some(80.0), "{}", p.key());
            // Le retrait des pièces jointes est mesuré depuis le bord du message : 80 moins la marge de 16.
            assert_eq!(t.compact_indent().left, 64, "{}", p.key());
            assert_eq!((t.compact_stamp(true), t.compact_stamp(false)), ((11.0, 50.0, 4.0), (11.0, 36.0, 4.0)), "{}", p.key());
            assert_eq!((t.jumbo_allowed(true), t.jumbo_allowed(false)), (false, true), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.compact_hang(), t.compact_indent().left, t.jumbo_allowed(true)), (None, 48, true));
    }

    /// Réactions : pastille de 30, émoji de 20 ; fonds à 12 % puis 16 % ; ma réaction à 24 % avec un compte lisible.
    #[test]
    fn reactions_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.reaction_height(), t.reaction_emoji()), (30.0, 20.0), "{}", p.key());
            let (rest, edge, count) = t.reaction_ink(false, false, 0.0);
            assert_eq!((rest, edge, count), (t.colors.hover, Color32::TRANSPARENT, t.colors.muted), "{}", p.key());
            let (hot, _, count) = t.reaction_ink(false, false, 1.0);
            // Survolée : fond à 16 % (20 % pour Onyx, avec un contour à 16 %).
            assert_eq!((hot, count), (if p == Preset::Onyx { t.hover_at(20) } else { t.press_fill() }, t.colors.text_strong), "{}", p.key());
            let (mine, edge, count) = t.reaction_ink(true, false, 0.0);
            assert_eq!((mine, edge), (t.colors.accent.linear_multiply(0.24), t.colors.accent), "{}", p.key());
            // Compte de ma réaction : lisible sur son fond (règle d'accessibilité).
            let ground = over(mine, t.colors.bg2);
            assert!(contrast_ratio(count, ground) >= MIN_TEXT, "{} : {count:?} sur {ground:?}", p.key());
        }
        assert_eq!(Preset::Sombre.tokens().reaction_count_mine(), Preset::Sombre.tokens().markdown.mention_text);
        let t = Preset::Rouille.tokens();
        let old = (t.spacing.control_height - 2.0 * t.spacing.item_y).max((t.typography.button * 1.35).ceil() + t.spacing.item_y);
        assert_eq!((t.reaction_height(), t.reaction_emoji()), (old, (old * 2.0 / 3.0).round()));
        assert_eq!(t.reaction_ink(false, false, 1.0).0, t.card_fill());
    }

    /// Réponse citée : 14 en `text` puis texte fort, nom à 0,64, avatar de 16, trait de rayon 6 qui s'éclaircit.
    #[test]
    fn reply_line_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.reply_size(), t.reply_avatar(), t.reply_name_opacity(), t.reply_spine_radius()), (14.0, 16.0, 0.64, 6.0), "{}", p.key());
            assert_eq!((t.reply_ink(0.0), t.reply_ink(1.0)), (t.colors.text, t.colors.text_strong), "{}", p.key());
            assert_eq!((t.reply_spine_ink(0.0), t.reply_spine_ink(1.0)), (t.markdown.quote_bar, t.colors.muted), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.reply_size(), t.reply_name_opacity(), t.reply_spine_radius(), t.reply_ink(1.0)), (t.typography.small, 1.0, t.shapes.row, t.colors.muted));
    }

    /// Embeds : rayon 4 sans toucher aux images, texte 14 / 18, émojis 18, icônes 24 et 20, vignette à 16.
    #[test]
    fn embeds_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.embed_card_radius(), CornerRadius::same(4), "{}", p.key());
            assert_eq!(t.embed_media_radius(), CornerRadius::same(4), "{}", p.key());
            assert_eq!(t.r_media(), CornerRadius::same(t.shapes.embed as u8), "les images hors embed gardent leur rayon : {}", p.key());
            assert_eq!(t.embed_text(), Some(EmbedText { size: 14.0, line: 18.0, emoji: 18.0 }), "{}", p.key());
            assert_eq!((t.embed_icons(), t.embed_thumb_gap(), t.embed_footer()), ((24.0, 20.0), 16.0, (Weight::Medium, t.colors.text)), "{}", p.key());
        }
        // Surface haute des fenêtres là où les couleurs sont celles du client ; les cartes d'avant ailleurs.
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!(t.embed_fill(), t.window_fill(), "{}", p.key());
            assert_eq!(t.action_bar_fill(), t.window_fill(), "{}", p.key());
        }
        let t = Preset::Cendre.tokens();
        assert_eq!((t.embed_fill(), t.action_bar_fill()), (t.card_fill(), t.colors.bg2));
        let t = Preset::Rouille.tokens();
        assert_eq!((t.embed_card_radius(), t.embed_media_radius(), t.embed_text(), t.embed_footer(), t.embed_thumb_gap()), (t.r_embed(), t.r_media(), None, (Weight::Regular, t.colors.faint), t.spacing.item_x));
    }

    /// Filet et bandeau : « NOUVEAU » en 10 de 13 de haut, 14 à droite, 4 et 4 sans date, bandeau de 32.
    #[test]
    fn dividers_and_banner_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.new_tag(), t.divider_right(), t.bare_divider_gaps(), t.divider_gap()), (Some((10.0, 13.0, 4)), 14.0, Some((4.0, 4.0)), 4.0), "{}", p.key());
            assert_eq!(t.banner_look(), Some(BannerLook { height: 32.0, left: 8.0, right: 16.0, fade: 0.15 }), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.new_tag(), t.divider_right(), t.bare_divider_gaps(), t.banner_look()), (None, t.spacing.message_x, None, None));
    }

    /// Boutons de la saisie : cibles de 32, à 12 du bord intérieur, survol à 20 % (24 % pour Onyx) arrondi de 8 en 0,2 s ; « écrit… » de 24.
    #[test]
    fn composer_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert!(t.composer_button(27.0) >= 32.0, "cible cliquable trop petite : {}", p.key());
            assert_eq!((t.composer_button(27.0), t.composer_buttons_inset(), t.composer_button_fill(), t.composer_button_secs(0.12)), (32.0, Some(12.0), (t.hover_at(if p == Preset::Onyx { 24 } else { 20 }), CornerRadius::same(8)), 0.2), "{}", p.key());
            assert_eq!((t.typing_look(), t.counter_look(), t.reply_bar_look()), ((24.0, Weight::Medium, Weight::Demi), Some((12.0, 12.0, 14.0)), (t.colors.bg2, 16.0)), "{}", p.key());
            // Les 56 de la carte tiennent : deux fois le retrait vertical et un bouton de 32.
            assert_eq!(2.0 * t.spacing.composer_inner_y + t.composer_button(27.0), 56.0, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.composer_button(27.0), t.composer_buttons_inset(), t.composer_button_secs(0.12), t.counter_look()), (27.0, None, 0.12, None));
        assert_eq!(t.composer_button_fill(), (t.colors.row_hover, t.r_row()));
    }

    /// Barre d'actions : bouton de 28 (icône de 20, rayon 6), séparateur 1 × 24, fichier de 432 à 16 de marge.
    #[test]
    fn action_bar_and_file_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let (side, icon, r) = t.action_button(36.0);
            assert!(side >= 24.0, "cible cliquable : {}", p.key());
            assert_eq!((side, icon, r), (28.0, Some(20.0), CornerRadius::same(6)), "{}", p.key());
            assert_eq!((t.action_separator(), t.action_icon_grow(), t.file_card()), (Some((1.0, 24.0, t.colors.panel_border)), 1.1, Some((432.0, 16.0))), "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.action_button(36.0), t.action_separator(), t.action_icon_grow(), t.file_card()), ((36.0, None, t.r_row()), None, 1.0, None));
    }
}

#[cfg(test)]
#[path = "code_color_tests.rs"]
mod code_color_tests;
