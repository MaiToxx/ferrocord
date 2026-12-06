//! Coque de l'application dans les préréglages calqués (Sombre, Cendre, Onyx,
//! Clair) : barre de titre (hors boutons de fenêtre), rail des serveurs,
//! colonne des salons, panneau utilisateur, panneau vocal et en-tête de salon,
//! aux mesures relevées sur le client. Chaque valeur propre au calque passe
//! par ici, en petite fonction pure essayée ; les autres préréglages gardent
//! leur rendu d'avant (branche `else` de chaque fonction).

use super::{contrast_ratio, Preset, Tokens};
use eframe::egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Stroke};

/// Graisse d'un texte : la normale, la moyenne (500) ou la demi-grasse (600).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Demi,
}

/// État d'une ligne de la colonne des salons.
#[derive(Clone, Copy, Debug, Default)]
pub struct RowState {
    pub selected: bool,
    pub unread: bool,
    pub muted: bool,
    pub hovered: bool,
    /// Texte plus visible au repos (fil rejoint).
    pub emphasized: bool,
    /// Conversation privée : nom en graisse moyenne même au repos.
    pub dm: bool,
}

/// État annoncé par le panneau vocal (voir `voice_status_ink`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceStatus {
    Connected,
    Connecting,
    EncryptionOff,
    Failed,
}

/// Ce que peint une ligne de salon vocal : fond (s'il y en a un), encre du nom, de l'icône, graisse du nom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceRowLook {
    pub fill: Option<Color32>,
    pub text: Color32,
    pub icon: Color32,
    pub weight: Weight,
}

/// Ce qu'une ligne de la colonne des salons peint : texte, icône, graisse du nom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowInk {
    pub text: Color32,
    pub icon: Color32,
    pub weight: Weight,
}

/// Arborescence des fils sous leur salon : le trait vertical, et pour chaque
/// fil le chemin de son coude (points d'un quart de cercle puis un trait).
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadTree {
    pub spine: Rect,
    pub elbows: Vec<Vec<Pos2>>,
}

/// Rayon du coude d'un fil.
const ELBOW_RADIUS: f32 = 6.0;
/// Fondu des boutons du bas du rail et déroulement d'un dossier dans le client : 150 ms.
const RAIL_FADE: f32 = 0.15;
/// Fondu de la zone avatar + nom et des boutons du panneau utilisateur dans le client : 200 ms.
const PANEL_FADE: f32 = 0.2;

/// Couleur entre `a` et `b`, à l'avancement `k`.
pub(super) fn lerp_color(a: Color32, b: Color32, k: f32) -> Color32 {
    if k <= 0.0 {
        return a;
    }
    if k >= 1.0 {
        return b;
    }
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    Color32::from_rgba_premultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

/// Couleur `top` posée sur le fond opaque `bg`.
pub fn over(top: Color32, bg: Color32) -> Color32 {
    let k = u16::from(255 - top.a());
    let f = |t: u8, b: u8| (u16::from(t) + (u16::from(b) * k + 127) / 255).min(255) as u8;
    Color32::from_rgb(f(top.r(), bg.r()), f(top.g(), bg.g()), f(top.b(), bg.b()))
}

impl Tokens {
    /// Le préréglage suit les mesures du client.
    fn shell(&self) -> bool {
        self.calque()
    }

    /// Le jeton `hover` (12 % dans le client) porté à `percent` pour cent, sans changer sa teinte.
    pub(super) fn hover_at(&self, percent: u32) -> Color32 {
        let h = self.colors.hover;
        // Les composantes de `Color32` sont prémultipliées : les mettre à l'échelle change l'opacité seule.
        let f = |v: u8| ((u32::from(v) * percent + 6) / 12).min(255) as u8;
        Color32::from_rgba_premultiplied(f(h.r()), f(h.g()), f(h.b()), f(h.a()))
    }

    /// Survol appuyé (16 % dans le client) : le jeton `hover`, un tiers plus dense.
    pub fn press_fill(&self) -> Color32 {
        self.hover_at(16)
    }

    // --- Rail ---

    /// Hauteur de la marque du rail, en part de la pastille : ouverte, survolée, non lue.
    /// 40, 20 et 8 pour une pastille de 40 dans le client (48 : 40, 20 et 8 avant).
    pub fn rail_mark_shares(&self) -> (f32, f32, f32) {
        if self.shell() { (1.0, 0.5, 0.2) } else { (40.0 / 48.0, 20.0 / 48.0, 8.0 / 48.0) }
    }

    /// Marque du rail contre le bord `edge` : 4 de large collée au bord, coins gauches droits
    /// (client) ; ailleurs, un peu plus large, décollée d'un point et arrondie de tous côtés.
    pub fn rail_mark_rect(&self, edge: f32, tile: Rect, share: f32) -> (Rect, CornerRadius) {
        let (mark, r) = self.rail_mark(edge, tile, share);
        if self.shell() {
            return (mark, r);
        }
        let w = (mark.width() * 1.5).round();
        let mark = Rect::from_min_size(pos2(mark.left() + 1.0, mark.top()), vec2(w, mark.height().max(w)));
        (mark, CornerRadius::same(r.ne.max((w / 2.0).round() as u8)))
    }

    /// Boutons « Ajouter un serveur » et « Découvrir » à l'avancement `k` (0 : repos,
    /// 1 : survolé ou ouvert) : fond et icône. Client : fond du survol translucide au repos,
    /// accent ensuite, icône du texte puis `on_accent` ; ailleurs, vert.
    pub fn rail_action_colors(&self, k: f32) -> (Color32, Color32) {
        let c = &self.colors;
        let mix = |a: Color32, b: Color32| lerp_color(a, b, k);
        if self.shell() {
            (mix(over(c.hover, c.bg0), c.accent), mix(c.text, c.on_accent))
        } else {
            (mix(c.pill, c.online), mix(c.online, c.on_accent))
        }
    }

    /// Marge de l'icône dans un bouton du rail de côté `side` : icône de 20 dans le client.
    pub fn rail_action_inset(&self, side: f32) -> f32 {
        if self.shell() { ((side - 20.0) / 2.0).max(0.0) } else { side * 0.32 }
    }

    /// Séparateur du rail sous les messages privés : demi-largeur, épaisseur, couleur.
    pub fn rail_divider(&self, button: f32) -> (f32, f32, Color32) {
        if self.shell() { (16.0, 1.0, self.colors.panel_border) } else { ((button / 3.0).round(), self.shapes.border.max(1.0) * 2.0, self.colors.border) }
    }

    /// Écart entre deux entrées du rail en pastilles (accueil, MP non lus, serveurs, contenu d'un
    /// dossier déplié) : 8 dans le client, l'écart ordinaire (`item_y`) ailleurs.
    pub fn rail_step(&self) -> f32 {
        if self.shell() { 8.0 } else { self.spacing.item_y }
    }

    /// Hauteur prise par le filet du rail : l'épaisseur du trait seule dans le client (les 8 d'écart de
    /// chaque côté sont ceux du rail), l'écart du rail en plus ailleurs.
    pub fn rail_divider_room(&self) -> f32 {
        if self.shell() { self.rail_divider(0.0).1 } else { self.spacing.rail_gap + self.shapes.border }
    }

    /// Côté d'un serveur dans un dossier déplié, en part de la pastille (40 comme dehors, sinon 40 pour 48).
    pub fn folder_tile(&self) -> f32 {
        if self.shell() { 1.0 } else { 40.0 / 48.0 }
    }

    /// Côté de la case d'un dossier (replié, ou sa tête une fois déplié) et largeur de sa capsule.
    pub fn folder_side(&self, button: f32) -> f32 {
        if self.shell() { 48.0 } else { button }
    }

    /// Rayon d'un dossier : 16 dans le client, le rayon du rail un peu agrandi ailleurs.
    pub fn folder_radius(&self) -> CornerRadius {
        if self.shell() { CornerRadius::same(16) } else { super::radius((self.shapes.rail * 1.15).round()) }
    }

    /// Bord d'un dossier : 1 à 4 % du texte dans le client, texte fort à 14 % ailleurs.
    pub fn folder_stroke(&self) -> Stroke {
        if self.shell() {
            let tint = if self.is_light() { Color32::from_black_alpha(10) } else { Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 10) };
            Stroke::new(1.0, tint)
        } else {
            Stroke::new(1.0, self.colors.text_strong.gamma_multiply(0.14))
        }
    }

    /// Part de la couleur du dossier dans le fond d'un dossier replié : 40 % dans le client, 22 % ailleurs.
    pub fn folder_tint(&self) -> f32 {
        if self.shell() { 0.4 } else { 0.22 }
    }

    /// Marge et écart des mini-icônes d'un dossier replié de côté `side`.
    pub fn folder_minis(&self, side: f32) -> (f32, f32) {
        if self.shell() { (4.0, 2.0) } else { let g = (side * 0.11).round(); (g, g) }
    }

    /// Durée du déroulement d'un dossier, et fondu des boutons du bas du rail : 150 ms dans le client.
    pub fn rail_secs(&self, before: f32) -> f32 {
        if self.shell() { RAIL_FADE } else { before }
    }

    /// Durée du fondu de la zone avatar + nom et des boutons du panneau utilisateur : 200 ms dans le client, aucun fondu ailleurs.
    pub fn panel_secs(&self) -> f32 {
        if self.shell() { PANEL_FADE } else { 0.0 }
    }

    /// Largeur d'une pastille de mentions de hauteur `h` : 16 (moins de 10), 22 (moins de 100), 30
    /// au-delà dans le client ; la largeur du texte et un peu d'air ailleurs.
    pub fn mention_width(&self, n: u32, text_w: f32, h: f32) -> f32 {
        if self.shell() {
            if n < 10 { h } else if n < 100 { 22.0 } else { 30.0 }
        } else {
            (text_w + h * 0.5).round().max(h)
        }
    }

    // --- Colonne des salons ---

    /// Côté de l'icône d'une ligne de salon : 20 dans le client.
    pub fn channel_icon_side(&self) -> f32 {
        if self.shell() { 20.0 } else { Self::icon_side(self.typography.body) }
    }

    /// Écart vertical entre deux lignes d'un serveur : 2 dans le client (pas de 34), le pas ordinaire ailleurs.
    pub fn channel_gap(&self) -> f32 {
        if self.shell() { self.dm_gap() } else { self.spacing.item_y }
    }

    /// Retrait d'une ligne de fil sous son salon : 28 dans le client, aucun ailleurs (le jeton `channel_indent`).
    pub fn thread_indent(&self) -> f32 {
        if self.shell() { 28.0 } else { self.spacing.channel_indent }
    }

    /// Les lignes de fil se dessinent sans icône, sous un trait vertical (client).
    pub fn thread_tree_drawn(&self) -> bool {
        self.shell()
    }

    /// Début du texte d'un fil depuis le bord de la liste : 36 dans le client (28 de retrait et la marge de la ligne).
    pub fn thread_text_left(&self) -> f32 {
        self.thread_indent() + self.spacing.item_x
    }

    /// Trait vertical des fils et coudes. `list_left` : bord gauche de la liste, `from_y` : bas du
    /// salon parent, `mids` : milieu de chaque ligne de fil. Trait de 2 à 24 du bord, du parent
    /// jusqu'au milieu du dernier fil ; coude d'un quart de cercle de 6 puis trait horizontal
    /// jusqu'à 4 avant le texte.
    pub fn thread_tree(&self, list_left: f32, from_y: f32, mids: &[f32]) -> Option<ThreadTree> {
        let last = *mids.last()?;
        let x = list_left + 24.0;
        let spine = Rect::from_min_max(pos2(x, from_y), pos2(x + 2.0, last - ELBOW_RADIUS));
        let end = list_left + self.thread_text_left() - 4.0;
        let cx = x + 1.0;
        let elbows = mids
            .iter()
            .map(|&mid| {
                let center = pos2(cx + ELBOW_RADIUS, mid - ELBOW_RADIUS);
                let mut path: Vec<Pos2> = (0..=8)
                    .map(|i| {
                        let a = std::f32::consts::PI * (1.0 - i as f32 / 16.0);
                        pos2(center.x + ELBOW_RADIUS * a.cos(), center.y + ELBOW_RADIUS * a.sin())
                    })
                    .collect();
                if end > cx + ELBOW_RADIUS {
                    path.push(pos2(end, mid));
                }
                path
            })
            .collect();
        Some(ThreadTree { spine, elbows })
    }

    /// Couleur du trait des fils : celle de la barre de citation.
    pub fn thread_tree_color(&self) -> Color32 {
        self.markdown.quote_bar
    }

    /// Ce qu'une ligne de la colonne des salons peint, selon son état.
    pub fn channel_row_ink(&self, s: RowState) -> RowInk {
        let c = &self.colors;
        let strong = s.selected || s.unread;
        if !self.shell() {
            let dim = c.channel_idle.gamma_multiply(0.7);
            return RowInk {
                text: if strong { c.text_strong } else if s.hovered || s.emphasized { c.text } else if s.muted { dim } else { c.channel_idle },
                icon: if strong { c.text_strong } else if s.muted { dim } else { c.channel_idle },
                weight: if strong { Weight::Demi } else if s.dm { Weight::Medium } else { Weight::Regular },
            };
        }
        let faint = c.faint.gamma_multiply(0.5);
        let rest = if s.dm { self.dm_rest_ink() } else { c.channel_idle };
        // Ligne muette survolée (hors MP) : le texte fort à moitié au moins, jusqu'à tenir `MIN_MUTED`
        // sur le fond de survol ; un MP muet est au texte discret du client, à pleine opacité.
        let muted_text = if s.dm { self.client_faint(c.faint) } else { faint };
        let text = if s.selected || s.unread { c.text_strong } else if s.hovered { if s.muted && !s.dm { self.muted_hot_ink(c.row_hover) } else { c.text_strong } } else if s.emphasized { c.text } else if s.muted { muted_text } else { rest };
        let icon = if s.selected {
            c.text_strong
        } else if s.unread {
            c.muted
        } else if s.muted {
            faint
        } else {
            c.channel_idle
        };
        // Graisse 500 pour toute ligne (relevé sur le client), au repos comme au survol.
        RowInk { text, icon, weight: Weight::Medium }
    }

    /// Décalage de la marque « non lu » depuis le bord de la colonne : 1 vers la droite dans le client.
    pub fn unread_mark_dx(&self) -> f32 {
        if self.shell() { 1.0 } else { 0.0 }
    }

    /// Retrait du nom d'une catégorie depuis le bord de la liste (16 du bord de la colonne dans le client).
    pub fn category_inset(&self) -> f32 {
        if self.shell() { self.spacing.item_x } else { 0.0 }
    }

    /// Nom et chevron d'une catégorie : couleur des salons au repos, texte fort au survol (client) ;
    /// atténuée ailleurs. Catégorie muette (client) : `faint` à moitié au repos, le texte fort à moitié
    /// au moins au survol, jusqu'à tenir `MIN_MUTED` sur `bg1`.
    pub fn category_ink(&self, hot: bool, muted: bool) -> Color32 {
        match (self.shell(), hot, muted) {
            (true, true, true) => self.muted_hot_ink(self.colors.bg1),
            (true, false, true) => self.colors.faint.gamma_multiply(0.5),
            (true, true, false) => self.colors.text_strong,
            (true, false, false) => self.colors.channel_idle,
            _ => self.colors.muted,
        }
    }

    /// Encre d'une ligne ou d'une catégorie muette survolée : le texte fort à 50 %, augmenté par pas
    /// de 1 % jusqu'au premier taux qui tient `MIN_MUTED` sur `ground` (50 % en Sombre, Cendre et Onyx,
    /// un peu plus en Clair).
    pub fn muted_hot_ink(&self, ground: Color32) -> Color32 {
        let strong = self.colors.text_strong;
        (50..=100).map(|k| strong.gamma_multiply(k as f32 / 100.0)).find(|c| contrast_ratio(over(*c, ground), ground) >= super::MIN_MUTED).unwrap_or(strong)
    }

    /// Pastille vocale du rail : (fond, icône). Calqués : fond du vert positif du client quand je suis
    /// connecté, noir sinon, icône blanche ; `None` ailleurs (le rail garde `bg3` et le texte fort).
    pub fn rail_voice_disc(&self, connected: bool) -> Option<(Color32, Color32)> {
        if !self.shell() {
            return None;
        }
        if !connected {
            return Some((Color32::BLACK, Color32::WHITE));
        }
        // Verts positifs : valeurs relevées sur le client (#3d9e60, et #269153 dans Clair), tant que
        // `online` est celui du préréglage ; réglé à la main ou désaturé, le fond se dérive de
        // `online`, foncé jusqu'à ce que l'icône blanche y tienne `MIN_MUTED`.
        let green = if !self.online_is_preset() {
            Self::reach_toward(self.colors.online, Color32::BLACK, &[Color32::WHITE], super::MIN_MUTED)
        } else if self.base == Preset::Clair {
            Color32::from_rgb(0x26, 0x91, 0x53)
        } else {
            Color32::from_rgb(0x3d, 0x9e, 0x60)
        };
        Some((green, Color32::WHITE))
    }

    /// Côté du chevron d'une catégorie : 12 dans le client.
    pub fn category_chevron(&self) -> f32 {
        if self.shell() { 12.0 } else { Self::icon_side(self.typography.small) * 0.75 }
    }

    /// Nom du serveur dans l'en-tête de la colonne : demi-gras (600 relevé sur le client), comme ailleurs.
    pub fn guild_title_weight(&self) -> Weight {
        Weight::Demi
    }

    /// Chevron de l'en-tête du serveur : texte fort dans le client, texte ailleurs.
    pub fn guild_chevron_color(&self) -> Color32 {
        if self.shell() { self.colors.text_strong } else { self.colors.text }
    }

    // --- Messages privés ---

    /// Fond du bouton « Rechercher ou lancer une conversation » : noir à 12 % dans les thèmes
    /// sombres du client (16 % au survol), le fond d'avant en clair et ailleurs.
    pub fn find_fill(&self, hot: bool) -> Color32 {
        if self.base == Preset::Onyx {
            // Le gris du client à 12 % (16 % au survol) : le noir disparaissait sur le noir d'Onyx.
            return Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, if hot { 41 } else { 31 });
        }
        if self.shell() && !self.is_light() { Color32::from_black_alpha(if hot { 41 } else { 31 }) } else if hot { self.colors.bg3 } else { self.colors.bg0 }
    }

    /// Bord du bouton de recherche : `#97979f` à 20 % dans les thèmes sombres du client.
    pub fn find_stroke(&self) -> Stroke {
        if self.base == Preset::Onyx {
            return Stroke::new(self.shapes.border, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 41));
        }
        if self.shell() && !self.is_light() { Stroke::new(self.shapes.border, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 51)) } else { self.border() }
    }

    /// Texte du bouton de recherche : couleur, graisse, et alignement à gauche (client) ou centré.
    pub fn find_text(&self) -> (Color32, Weight, bool) {
        // Texte centré (décision) ; fort pour Onyx.
        if self.shell() { (if self.base == Preset::Onyx { self.colors.text_strong } else { self.colors.faint }, Weight::Medium, false) } else { (self.colors.text, Weight::Demi, false) }
    }

    /// Côté de la croix de fermeture d'une ligne de MP, et son opacité (repos, survol).
    pub fn dm_cross(&self) -> (f32, f32, f32) {
        if self.shell() { (16.0, 0.7, 1.0) } else { (Self::icon_side(self.typography.small), 1.0, 1.0) }
    }

    // --- Panneau utilisateur ---

    /// Nom dans le panneau : graisse moyenne sans style de profil (client), demi-grasse ailleurs.
    pub fn panel_name_weight(&self) -> Weight {
        if self.shell() { Weight::Medium } else { Weight::Demi }
    }

    /// Ligne de statut du panneau : en graisse moyenne dans le client.
    pub fn panel_status_weight(&self) -> Weight {
        if self.shell() { Weight::Medium } else { Weight::Regular }
    }

    /// Fond d'une zone ou d'un bouton du panneau survolé : le survol à 16 % (client), le fond de ligne ailleurs.
    pub fn panel_hover_fill(&self) -> Color32 {
        if self.shell() { self.press_fill() } else { self.colors.row_hover }
    }

    /// Rayon de la zone avatar + nom survolée : 4 dans le client.
    pub fn panel_zone_radius(&self) -> CornerRadius {
        if self.shell() { CornerRadius::same(4) } else { self.r_row() }
    }

    /// Fond d'un bouton coupé du panneau (micro, casque) : rouge à 12 %, 24 % au survol
    /// dans le client ; `under` mélangé de rouge à 30 % ailleurs.
    pub fn panel_off_fill(&self, under: Color32, hot: bool) -> Color32 {
        if self.shell() {
            let base = self.danger_fill();
            Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), if hot { 62 } else { 31 })
        } else {
            let (a, b) = (under, self.colors.danger);
            lerp_color(a, b, 0.3)
        }
    }

    /// Écart entre l'icône et le chevron d'un bouton du panneau : 1 dans le client.
    pub fn panel_split_gap(&self) -> f32 {
        if self.shell() { 1.0 } else { 0.0 }
    }

    // --- Panneau vocal ---

    /// Côté de l'icône d'un bouton large du panneau vocal : 20 dans le client.
    pub fn voice_tool_icon(&self, button_icon: f32) -> f32 {
        if self.shell() { 20.0 } else { button_icon }
    }

    /// Bouton large du panneau vocal, état actif : fond, bord et encre. Client : vert (`online`) à
    /// 12 % (24 % au survol), bord vert à 12 %, icône verte ; si le vert n'atteint pas 3:1 sur
    /// ce fond, l'aplat d'accent d'avant. Hors actif : `None` (l'appelant garde son rendu).
    pub fn voice_tool_active(&self, hot: bool) -> (Color32, Stroke, Color32) {
        let c = &self.colors;
        if self.shell() {
            let g = c.online;
            let fill = Color32::from_rgba_unmultiplied(g.r(), g.g(), g.b(), if hot { 62 } else { 31 });
            if contrast_ratio(g, over(fill, self.panel_bg())) >= super::MIN_MUTED {
                return (fill, Stroke::new(1.0, Color32::from_rgba_unmultiplied(g.r(), g.g(), g.b(), 31)), g);
            }
        }
        (c.accent, Stroke::NONE, c.on_accent)
    }

    /// Côté d'un bouton-icône du panneau vocal : 32 dans le client (même bouton que le panneau
    /// utilisateur), le bouton-icône d'avant ailleurs. `padding` : marge intérieure du bouton.
    pub fn voice_button_side(&self, padding: f32) -> f32 {
        if self.shell() { self.panel_button(padding) } else { Self::icon_button_side(self.typography.button, padding) }
    }

    /// Côté de l'icône d'un bouton-icône du panneau vocal : 20 dans le client, le bouton moins ses marges ailleurs.
    pub fn voice_button_icon(&self, padding: f32) -> f32 {
        if self.shell() { self.panel_icon() } else { Self::icon_button_side(self.typography.button, padding) - 2.0 * padding }
    }

    /// Fond d'un bouton-icône du panneau vocal survolé : le survol des boutons du panneau utilisateur (client), le fond de ligne ailleurs.
    pub fn voice_button_hover(&self) -> Color32 {
        self.panel_hover_fill()
    }

    /// Écart entre deux boutons d'une rangée du panneau vocal : 4 dans le client, la moitié de `item_y` ailleurs.
    pub fn voice_button_gap(&self) -> f32 {
        if self.shell() { 4.0 } else { self.spacing.item_y / 2.0 }
    }

    /// Espace ajouté entre la rangée du haut du panneau vocal et celle du bas, avant l'écart
    /// vertical de la disposition (`item_y`, celui de l'`Ui` à l'appel) : de quoi faire 12 entre
    /// les rangées dans le client, quel que soit cet écart.
    pub fn voice_rows_space(&self, item_y: f32) -> f32 {
        if self.shell() { (12.0 - item_y).max(0.0) } else { self.spacing.item_y }
    }

    /// Ce que peint une ligne de salon vocal de la colonne des salons.
    /// `mine` : j'y suis connecté ; `open` : c'est le salon de la vue principale ;
    /// `occupied` : au moins une personne y est ; `unread` : le salon a des messages non lus (texte fort
    /// dans tous les préréglages, le reste inchangé). Calqués : encre, icône et graisse des
    /// salons, fond « sélectionné » seulement si le salon est ouvert, survol des salons.
    /// Ailleurs : le rendu d'avant.
    pub fn voice_row_look(&self, mine: bool, open: bool, hovered: bool, occupied: bool, unread: bool) -> VoiceRowLook {
        let mut look = self.voice_row_base(mine, open, hovered, occupied);
        if unread {
            look.text = self.colors.text_strong;
        }
        look
    }

    fn voice_row_base(&self, mine: bool, open: bool, hovered: bool, occupied: bool) -> VoiceRowLook {
        let c = &self.colors;
        if self.shell() {
            let ink = self.channel_row_ink(RowState { selected: mine || open, hovered, ..RowState::default() });
            let fill = if open { Some(c.selected) } else if hovered { Some(c.row_hover) } else { None };
            // Salon occupé où je ne suis pas et qui n'est pas ouvert : le haut-parleur garde sa teinte
            // verte, faute de relevé d'une autre (le client donne l'icône forte au salon connecté ou ouvert).
            return VoiceRowLook { fill, text: ink.text, icon: if occupied && !(mine || open) { c.online } else { ink.icon }, weight: ink.weight };
        }
        let fill = if mine { Some(c.selected) } else if hovered { Some(c.row_hover) } else { None };
        let text = if mine { c.text_strong } else if hovered { c.text } else { c.muted };
        let icon = if occupied { c.online } else if mine { c.text_strong } else { c.faint };
        VoiceRowLook { fill, text, icon, weight: Weight::Regular }
    }

    /// Nom d'une personne connectée sous un salon vocal : couleur des salons au repos, texte
    /// fort au survol et pendant qu'elle parle (client) ; atténué, fort si elle parle, ailleurs.
    pub fn voice_user_ink(&self, speaking: bool, hovered: bool) -> Color32 {
        let c = &self.colors;
        match (self.shell(), speaking || hovered) {
            (true, true) => c.text_strong,
            (true, false) => c.channel_idle,
            (false, true) => if speaking { c.text_strong } else { c.muted },
            (false, false) => c.muted,
        }
    }

    /// Icône d'état (caméra, sourdine ou micro coupé choisis par la personne) d'une ligne
    /// vocale : couleur des salons dans le client, atténuée ailleurs.
    pub fn voice_user_icon_ink(&self) -> Color32 {
        if self.shell() { self.colors.channel_idle } else { self.colors.muted }
    }

    /// Marge droite d'une ligne de personne connectée : 8 dans le client, la moitié ailleurs.
    pub fn voice_user_edge(&self) -> f32 {
        if self.shell() { self.spacing.item_x } else { self.spacing.item_x / 2.0 }
    }

    /// Texte d'état du panneau vocal : connecté, connexion en cours, chiffrement de bout en
    /// bout absent, échec. Calqués : couleurs de retour du client (positif, avertissement),
    /// à condition que `online` et `idle` soient ceux du préréglage (un thème réglé à la main
    /// ou désaturé garde ses jetons) et que la valeur tienne 4,5:1 sur `panel_bg` ; sinon le
    /// jeton, ramené à 4,5:1 par la recherche de `readable_on`. Critique : `danger`, de même.
    /// Ailleurs : en ligne, absent et danger comme avant. `idle` reste celui des pastilles.
    pub fn voice_status_ink(&self, s: VoiceStatus) -> Color32 {
        let c = &self.colors;
        let before = match s {
            VoiceStatus::Connected => c.online,
            VoiceStatus::Connecting | VoiceStatus::EncryptionOff => c.idle,
            VoiceStatus::Failed => c.danger,
        };
        if !self.shell() {
            return before;
        }
        let ground = self.panel_bg();
        if let Some((online, idle, positive, warning)) = Self::voice_client_inks(self.base)
            && c.online == online
            && c.idle == idle
        {
            // Valeurs relevées sur le client : retour positif et avertissement du préréglage.
            let want = match s {
                VoiceStatus::Connected => Some(positive),
                VoiceStatus::Connecting | VoiceStatus::EncryptionOff => Some(warning),
                VoiceStatus::Failed => None,
            };
            if let Some(want) = want.filter(|w| contrast_ratio(*w, ground) >= super::MIN_TEXT) {
                return want;
            }
        }
        self.readable_on(before, ground)
    }

    /// Par préréglage calqué : `online` et `idle` d'origine, puis le retour positif et
    /// l'avertissement du client (valeurs relevées sur le client).
    pub(super) fn voice_client_inks(base: Preset) -> Option<(Color32, Color32, Color32, Color32)> {
        let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        let (online, idle, positive, warning) = match base {
            Preset::Sombre => (0x3d9e60, 0xffcb6e, 0x5eb479, 0xea9800),
            Preset::Cendre => (0x23a55a, 0xf0b232, 0x7ecb94, 0xfcb529),
            Preset::Onyx => (0x45a366, 0xffc04e, 0x41a063, 0xce8100),
            Preset::Clair => (0x01783e, 0xa87708, 0x01713a, 0x945300),
            _ => return None,
        };
        Some((rgb(online), rgb(idle), rgb(positive), rgb(warning)))
    }

    /// `want` s'il tient 4,5:1 sur `ground`, sinon la couleur la plus proche, sur la route vers
    /// le texte fort, qui le tient (le texte fort lui-même en dernier recours).
    fn readable_on(&self, want: Color32, ground: Color32) -> Color32 {
        let ok = |c: Color32| contrast_ratio(c, ground) >= super::MIN_TEXT;
        if ok(want) {
            return want;
        }
        let strong = self.colors.text_strong;
        (1..=16).map(|i| lerp_color(want, strong, i as f32 / 16.0)).find(|c| ok(*c)).unwrap_or(strong)
    }

    // --- En-tête de salon ---

    /// Marge droite de l'en-tête d'un salon : 8 dans le client, la marge latérale ailleurs.
    pub fn chat_head_right(&self, x: f32) -> f32 {
        if self.shell() { 8.0 } else { x }
    }

    /// Icône du salon dans l'en-tête : côté et couleur (20 en couleur des salons dans le client).
    pub fn head_channel_icon(&self, side: f32) -> (f32, Color32) {
        if self.shell() { (20.0, self.colors.channel_idle) } else { (side, self.colors.faint) }
    }

    /// Titre d'un salon dans l'en-tête : graisse moyenne (client), demi-grasse ailleurs.
    pub fn head_title_weight(&self) -> Weight {
        if self.shell() { Weight::Medium } else { Weight::Demi }
    }

    /// Sujet du salon : corps et graisse (14 en moyenne dans le client).
    pub fn head_topic(&self) -> (f32, Weight) {
        if self.shell() { (self.typography.button, Weight::Medium) } else { (self.typography.body - 1.0, Weight::Regular) }
    }

    /// Filet entre le titre et le sujet : couleur et écart qui le suit (4 dans le client).
    pub fn head_rule(&self) -> (Color32, f32) {
        if self.shell() { (self.colors.panel_border, 4.0) } else { (self.colors.border, self.spacing.item_x) }
    }

    /// Icône de la barre de l'en-tête : repos, survol, actif.
    pub fn head_icon_ink(&self, hot: bool, active: bool) -> Color32 {
        let c = &self.colors;
        if self.shell() {
            if active { c.text_strong } else if hot { c.muted } else { c.faint }
        } else if active || hot {
            c.text_strong
        } else {
            c.muted.lerp_to_gamma(c.text, 0.45)
        }
    }

    // --- Barre de titre (hors boutons de fenêtre) ---

    /// Case d'un bouton de la barre (boîte de réception, aide, flèches) : côté et rayon.
    /// 24 de côté, rayon 6 dans le client ; la hauteur de la barre, sans rayon ailleurs.
    pub fn bar_item(&self, bar: f32) -> (f32, f32) {
        if self.shell() { (24.0, 6.0) } else { (bar, 0.0) }
    }

    /// Côté du dessin d'une icône de la barre haute de `bar` : 18 pour 32 dans le client, 20 ailleurs
    /// (jamais plus que l'icône du thème).
    pub fn bar_glyph_side(&self, bar: f32) -> f32 {
        (bar * if self.shell() { 0.5625 } else { 0.625 }).round().min(self.typography.icon).max(1.0)
    }

    /// Forme peinte de la pastille du rail dont la part visible est `mark` (rayons `r`). Client : une
    /// forme deux fois plus large, qui déborde de sa largeur à gauche et que le bord du rail découpe,
    /// pour que les coins droits gardent leur rayon (egui le ramène à la moitié de la largeur) ; ailleurs, `mark`.
    pub fn rail_mark_shape(&self, mark: Rect, r: CornerRadius) -> (Rect, CornerRadius) {
        if !self.shell() {
            return (mark, r);
        }
        (Rect::from_min_max(pos2(mark.left() - mark.width(), mark.top()), mark.max), r)
    }

    /// Contour de la carte du panneau utilisateur : en Onyx, le gris du client à 16 % (le filet des
    /// colonnes est à 20 %) ; le filet des colonnes ailleurs.
    pub fn panel_card_stroke(&self) -> Stroke {
        if self.base == Preset::Onyx {
            return Stroke::new(self.panel_stroke().width, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 41));
        }
        self.panel_stroke()
    }

    /// Largeur, contour compris, du menu du serveur : 220 dans le client (au moins : un libellé plus long l'élargit) ; `None` ailleurs (celle du texte le plus long).
    pub fn menu_fixed_width(&self) -> Option<f32> {
        self.shell().then_some(220.0)
    }

    /// Écart entre la boîte de réception et l'aide (12), puis entre les flèches (8).
    pub fn bar_gaps(&self) -> (f32, f32) {
        if self.shell() { (12.0, 8.0) } else { (0.0, 0.0) }
    }

    /// Bord gauche du groupe des flèches précédent / suivant : centré sur la largeur du rail
    /// (72) dans le client, à une marge du bord ailleurs. `item` : côté d'une case.
    pub fn bar_arrows_left(&self, bar_left: f32, item: f32) -> f32 {
        if self.shell() { bar_left + ((self.rail_panel_width() - (2.0 * item + self.bar_gaps().1)) / 2.0).round() } else { bar_left + self.spacing.item_x }
    }

    /// Icône de la barre au repos : `faint` (boîte de réception, aide) ou `muted` (flèches) dans
    /// le client ; `muted` partout ailleurs.
    pub fn bar_rest_ink(&self, faint: bool) -> Color32 {
        if self.shell() && faint { self.colors.faint } else { self.colors.muted }
    }

    /// Flèche sans pas à faire : opacité 0,3 dans le client, `faint` à 0,45 ailleurs.
    pub fn bar_arrow_off(&self) -> Color32 {
        if self.shell() { self.colors.muted.gamma_multiply(0.3) } else { self.colors.faint.gamma_multiply(0.45) }
    }

    /// Fond d'une case de la barre survolée ou appuyée ; transparent au repos. Le fond translucide
    /// du survol est posé sur celui de la barre : le contraste se lit sur la couleur réelle.
    pub fn bar_item_fill(&self, hot: bool, pressed: bool) -> Color32 {
        if !self.shell() || !(hot || pressed) {
            return Color32::TRANSPARENT;
        }
        over(if pressed { self.press_fill() } else { self.colors.hover }, self.colors.bg0)
    }

    /// Encre d'une icône de la barre : `rest` au repos, texte fort au survol ou actif.
    pub fn bar_item_ink(&self, rest: Color32, hot: bool, on: bool) -> Color32 {
        if hot || on { self.colors.text_strong } else if self.shell() { rest } else { self.colors.muted }
    }

    /// Réduire et agrandir : fond survolé (le survol, l'appui à 16 %) sur le fond de la barre dans le client.
    pub fn bar_window_fill(&self, pressed: bool) -> Color32 {
        if self.shell() { over(if pressed { self.press_fill() } else { self.colors.hover }, self.colors.bg0) } else if pressed { self.colors.selected } else { self.colors.row_hover }
    }

    // --- Filets ---

    /// Le filet entre la colonne des salons et la discussion se dessine : pas quand leurs fonds
    /// diffèrent dans le client (Sombre, Clair), si, quand tout est du même fond (Onyx).
    pub fn channels_border_drawn(&self) -> bool {
        !self.shell() || self.colors.bg1 == self.colors.bg2
    }

    /// Rayon du coin haut gauche de la colonne des salons, au croisement des filets : 12 dans le client.
    pub fn channels_corner(&self) -> f32 {
        if self.shell() { 12.0 } else { 0.0 }
    }

    // --- Occupants d'un salon vocal ---

    /// Icônes d'état d'un occupant (muet, sourd) : 16 dans le client, un peu plus que le petit texte ailleurs.
    pub fn voice_state_icon(&self) -> f32 {
        if self.shell() { 16.0 } else { Self::icon_side(self.typography.small) }
    }

    // --- Colonne des paramètres ---

    /// Libellé d'une entrée de la colonne des paramètres : graisse moyenne (client), demi-grasse ailleurs.
    pub fn settings_entry_weight(&self) -> Weight {
        if self.shell() { Weight::Medium } else { Weight::Demi }
    }

    /// Titre de groupe de la colonne des paramètres : taille et graisse (14 en moyenne dans le client,
    /// petite taille en demi-gras ailleurs).
    pub fn settings_group_title(&self) -> (f32, Weight) {
        if self.shell() { (14.0, Weight::Medium) } else { (self.typography.small, Weight::Demi) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;

    const CALQUES: [Preset; 3] = [Preset::Sombre, Preset::Onyx, Preset::Clair];

    fn tile() -> Rect {
        Rect::from_min_size(pos2(16.0, 100.0), vec2(40.0, 40.0))
    }

    /// Pilule du rail : 4 de large contre le bord, hauteurs 8, 20 et 40 pour une pastille de 40.
    #[test]
    fn rail_mark_is_4_wide_on_the_edge_with_8_20_40() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let (open, hot, unread) = t.rail_mark_shares();
            let want = [40.0, 20.0, 8.0];
            for (share, h) in [open, hot, unread].into_iter().zip(want) {
                let (mark, r) = t.rail_mark_rect(0.0, tile(), share);
                assert_eq!((mark.left(), mark.width(), mark.height()), (0.0, 4.0, h), "{}", p.key());
                assert_eq!((r.nw, r.sw, r.ne, r.se), (0, 0, 4, 4), "{}", p.key());
                // Forme peinte : deux fois plus large, débordant à gauche (le bord du rail la découpe),
                // pour que le rayon de 4 des coins droits ne soit pas ramené à 2 par egui.
                let (shape, sr) = t.rail_mark_shape(mark, r);
                assert_eq!((shape.left(), shape.right(), shape.top(), shape.bottom()), (mark.left() - 4.0, mark.right(), mark.top(), mark.bottom()), "{}", p.key());
                assert_eq!((sr.nw, sr.sw, sr.ne, sr.se), (0, 0, 4, 4), "{}", p.key());
                assert!(f32::from(sr.ne) <= shape.width().min(shape.height()) / 2.0, "rayon gardé : {}", p.key());
            }
        }
        // Les autres préréglages gardent leur marque : 1,5 fois plus large, décollée d'un point.
        let t = Preset::Rouille.tokens();
        let (mark, _) = t.rail_mark_rect(0.0, Rect::from_min_size(Pos2::ZERO, vec2(48.0, 48.0)), t.rail_mark_shares().0);
        assert_eq!((mark.left(), mark.width()), (1.0, 6.0));
        let (mark, r) = t.rail_mark_rect(0.0, Rect::from_min_size(Pos2::ZERO, vec2(48.0, 48.0)), t.rail_mark_shares().0);
        assert_eq!(t.rail_mark_shape(mark, r), (mark, r));
    }

    /// Icônes de la barre de titre : 18 dans une case de 24 (centrées, à 3) dans le client, 20 ailleurs.
    #[test]
    fn title_bar_glyphs_are_18_in_the_client_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!(t.bar_glyph_side(32.0), 18.0, "{}", p.key());
            assert_eq!((t.bar_item(32.0).0 - t.bar_glyph_side(32.0)) / 2.0, 3.0, "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!(r.bar_glyph_side(32.0), 20.0);
    }

    /// Carte du panneau utilisateur : contour du gris du client à 16 % en Onyx (#18181a sur le noir),
    /// le filet des colonnes ailleurs.
    #[test]
    fn user_card_stroke_follows_the_client() {
        let onyx = Preset::Onyx.tokens();
        let s = onyx.panel_card_stroke();
        assert_eq!((s.width, s.color), (onyx.panel_stroke().width, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 41)));
        assert_eq!(over(s.color, onyx.colors.bg1), Color32::from_rgb(0x18, 0x18, 0x1a));
        for p in [Preset::Sombre, Preset::Cendre, Preset::Clair, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            assert_eq!(t.panel_card_stroke(), t.panel_stroke(), "{}", p.key());
        }
    }

    /// Menu du serveur : 220 de large, contour compris, dans les préréglages calqués ; celle du texte ailleurs.
    #[test]
    fn server_menu_is_220_wide_in_the_client_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            assert_eq!(p.tokens().menu_fixed_width(), Some(220.0), "{}", p.key());
        }
        assert_eq!(Preset::Rouille.tokens().menu_fixed_width(), None);
    }

    /// « Ajouter » et « Découvrir » : plus de vert ; fond du survol au repos, accent ensuite.
    #[test]
    fn rail_actions_are_not_green_in_the_client_presets() {
        for p in CALQUES {
            let t = p.tokens();
            let (rest_fill, rest_ink) = t.rail_action_colors(0.0);
            let (hot_fill, hot_ink) = t.rail_action_colors(1.0);
            assert_eq!((rest_fill, rest_ink), (over(t.colors.hover, t.colors.bg0), t.colors.text), "{}", p.key());
            assert_eq!((hot_fill, hot_ink), (t.colors.accent, t.colors.on_accent), "{}", p.key());
            assert_eq!(t.rail_action_inset(40.0), 10.0, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!(t.rail_action_colors(1.0).0, t.colors.online);
    }

    /// Séparateur du rail 32 × 1 en `panel_border` ; dossiers de 48 à rayon 16, serveurs de 40.
    #[test]
    fn rail_divider_and_folders_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.rail_divider(40.0), (16.0, 1.0, t.colors.panel_border), "{}", p.key());
            assert_eq!((t.folder_tile(), t.folder_side(40.0), t.folder_radius(), t.folder_tint(), t.folder_minis(48.0)), (1.0, 48.0, CornerRadius::same(16), 0.4, (4.0, 2.0)), "{}", p.key());
            assert_eq!((t.rail_secs(0.18), t.panel_secs()), (0.15, 0.2));
            assert_eq!(t.folder_stroke().color.a(), 10, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.folder_side(48.0), t.rail_secs(0.18), t.folder_tint()), (48.0, 0.18, 0.22));
    }

    /// Rail en pastilles : 8 entre deux entrées dans le client (le filet garde ses 8 de chaque côté),
    /// l'écart d'avant ailleurs.
    #[test]
    fn rail_entries_are_8_apart_in_the_client_presets() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.rail_step(), 8.0, "{}", p.key());
            assert_eq!(t.rail_divider_room(), 1.0, "{}", p.key());
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.rail_step(), t.rail_divider_room()), (t.spacing.item_y, t.spacing.rail_gap + t.shapes.border));
    }

    /// Pastille de mentions : 16 sous 10, 22 sous 100, 30 au-delà.
    #[test]
    fn mention_badge_widths_are_16_22_30() {
        let t = Preset::Sombre.tokens();
        assert_eq!([1, 9, 10, 99, 100, 999].map(|n| t.mention_width(n, 12.0, 16.0)), [16.0, 16.0, 22.0, 22.0, 30.0, 30.0]);
        let r = Preset::Rouille.tokens();
        assert_eq!(r.mention_width(5, 7.0, 16.0), 16.0);
        assert_eq!(r.mention_width(50, 14.0, 16.0), 22.0);
    }

    /// Ligne de salon : pas de 34, icône de 20, graisse moyenne ouverte ou non lue,
    /// icône grise non lue, muet à 50 %, texte fort au survol.
    #[test]
    fn channel_rows_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let c = &t.colors;
            assert_eq!((t.spacing.channel_row + t.channel_gap(), t.channel_icon_side()), (34.0, 20.0), "{}", p.key());
            let rest = t.channel_row_ink(RowState::default());
            // Graisse 500 pour toute ligne, au repos comme au survol (relevé sur le client).
            assert_eq!(rest, RowInk { text: c.channel_idle, icon: c.channel_idle, weight: Weight::Medium }, "{}", p.key());
            let hover = t.channel_row_ink(RowState { hovered: true, ..Default::default() });
            assert_eq!((hover.text, hover.weight), (c.text_strong, Weight::Medium), "{}", p.key());
            let open = t.channel_row_ink(RowState { selected: true, ..Default::default() });
            assert_eq!(open, RowInk { text: c.text_strong, icon: c.text_strong, weight: Weight::Medium }, "{}", p.key());
            let unread = t.channel_row_ink(RowState { unread: true, ..Default::default() });
            assert_eq!(unread, RowInk { text: c.text_strong, icon: c.muted, weight: Weight::Medium }, "{}", p.key());
            let muted = t.channel_row_ink(RowState { muted: true, ..Default::default() });
            assert_eq!((muted.text, muted.icon), (c.faint.gamma_multiply(0.5), c.faint.gamma_multiply(0.5)), "{}", p.key());
            let muted_hot = t.channel_row_ink(RowState { muted: true, hovered: true, ..Default::default() });
            // Survolée, la ligne muette ne passe plus au texte fort plein : 50 % au moins, 3:1 sur le survol.
            assert_eq!(muted_hot.text, t.muted_hot_ink(c.row_hover), "{}", p.key());
            assert!(contrast_ratio(over(muted_hot.text, c.row_hover), c.row_hover) >= super::super::MIN_MUTED, "{}", p.key());
            assert_eq!(muted_hot.icon, c.faint.gamma_multiply(0.5), "{} : l'icône garde son encre de muet", p.key());
            if p != Preset::Clair {
                assert_eq!(muted_hot.text, c.text_strong.gamma_multiply(0.5), "{}", p.key());
            }
            // Un MP muet survolé garde le texte fort.
            assert_eq!(t.channel_row_ink(RowState { muted: true, hovered: true, dm: true, ..Default::default() }).text, c.text_strong, "{}", p.key());
            assert_eq!(t.unread_mark_dx(), 1.0);
        }
        // Les autres préréglages : pas de 36, demi-gras ouvert, muet à 70 %, graisse normale au repos.
        let t = Preset::Rouille.tokens();
        assert_eq!(t.spacing.channel_row + t.channel_gap(), 36.0);
        assert_eq!(t.channel_row_ink(RowState::default()).weight, Weight::Regular);
        assert_eq!(t.channel_row_ink(RowState { selected: true, ..Default::default() }).weight, Weight::Demi);
        assert_eq!(t.channel_row_ink(RowState { muted: true, ..Default::default() }).text, t.colors.channel_idle.gamma_multiply(0.7));
        assert_eq!(t.channel_row_ink(RowState { dm: true, ..Default::default() }).weight, Weight::Medium);
    }

    /// Catégories : nom à 16 du bord de la colonne (8 de la liste), couleur des salons, texte fort au survol.
    #[test]
    fn categories_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.category_inset() + t.spacing.channels_pad, t.category_chevron()), (16.0, 12.0), "{}", p.key());
            assert_eq!((t.category_ink(false, false), t.category_ink(true, false)), (t.colors.channel_idle, t.colors.text_strong), "{}", p.key());
            // Catégorie muette : `faint` à moitié au repos, au moins 3:1 sur la colonne au survol.
            assert_eq!(t.category_ink(false, true), t.colors.faint.gamma_multiply(0.5), "{}", p.key());
            assert_eq!(t.category_ink(true, true), t.muted_hot_ink(t.colors.bg1), "{}", p.key());
            assert!(contrast_ratio(over(t.category_ink(true, true), t.colors.bg1), t.colors.bg1) >= super::super::MIN_MUTED, "{}", p.key());
            assert_eq!(t.guild_title_weight(), Weight::Demi);
            assert_eq!(t.guild_chevron_color(), t.colors.text_strong);
        }
        let t = Preset::Rouille.tokens();
        assert_eq!((t.category_inset(), t.category_ink(true, false), t.guild_title_weight()), (0.0, t.colors.muted, Weight::Demi));
        assert_eq!((t.category_ink(false, true), t.category_ink(true, true)), (t.colors.muted, t.colors.muted), "Rouille inchangé");
    }

    /// Fils : texte à 36 du bord de la liste, trait de 2 à 24, coude de 6, bout 4 avant le texte.
    #[test]
    fn thread_tree_follows_the_client() {
        let t = Preset::Sombre.tokens();
        assert_eq!((t.thread_indent(), t.thread_text_left()), (28.0, 36.0));
        let tree = t.thread_tree(8.0, 100.0, &[120.0, 154.0]).expect("arbre");
        assert_eq!((tree.spine.left(), tree.spine.width(), tree.spine.top(), tree.spine.bottom()), (32.0, 2.0, 100.0, 154.0 - 6.0));
        assert_eq!(tree.elbows.len(), 2);
        for (path, mid) in tree.elbows.iter().zip([120.0, 154.0]) {
            let (first, last) = (path[0], path[path.len() - 1]);
            assert!((first.x - 33.0).abs() < 1e-3 && (first.y - (mid - 6.0)).abs() < 1e-3, "{first:?}");
            assert!((last.x - (8.0 + 36.0 - 4.0)).abs() < 1e-3 && (last.y - mid).abs() < 1e-3, "{last:?}");
        }
        assert!(t.thread_tree(0.0, 0.0, &[]).is_none());
        assert_eq!(t.thread_tree_color(), t.markdown.quote_bar);
        assert!(!Preset::Rouille.tokens().thread_tree_drawn());
        assert_eq!(Preset::Rouille.tokens().thread_indent(), 0.0);
    }

    /// Messages privés : bouton de recherche centré en graisse moyenne (texte fort pour Onyx), croix de 16 à 0,7,
    /// nom d'une ligne de MP au repos en `faint` du client pour Onyx.
    #[test]
    fn dm_column_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let onyx = p == Preset::Onyx;
            assert_eq!(t.find_text(), (if onyx { t.colors.text_strong } else { t.colors.faint }, Weight::Medium, false), "{}", p.key());
            assert_eq!(t.dm_cross(), (16.0, 0.7, 1.0), "{}", p.key());
            assert_eq!(t.find_fill(false) == t.colors.bg0, t.is_light(), "{}", p.key());
            let rest = t.channel_row_ink(RowState { dm: true, ..Default::default() });
            assert_eq!((rest.text, rest.icon), (t.dm_rest_ink(), t.colors.channel_idle), "{}", p.key());
            // MP muet au repos : le texte discret du client à pleine opacité ; l'icône ne change pas.
            let muted = t.channel_row_ink(RowState { dm: true, muted: true, ..Default::default() });
            assert_eq!((muted.text, muted.icon), (t.client_faint(t.colors.faint), t.colors.faint.gamma_multiply(0.5)), "{}", p.key());
        }
        assert_eq!(Preset::Onyx.tokens().channel_row_ink(RowState { dm: true, muted: true, ..Default::default() }).text, Color32::from_rgb(0x81, 0x82, 0x8a));
        let dark = Preset::Sombre.tokens();
        assert_eq!(dark.find_fill(false), Color32::from_black_alpha(31));
        assert_eq!(dark.find_stroke().color, Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 51));
        // Onyx : fond et contour du client (le gris à 12 % et à 16 %), sans le noir qui disparaissait sur le noir.
        let onyx = Preset::Onyx.tokens();
        let grey = |a: u8| Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, a);
        assert_eq!((onyx.find_fill(false), onyx.find_fill(true), onyx.find_stroke().color), (grey(31), grey(41), grey(41)));
        let r = Preset::Rouille.tokens();
        assert_eq!(r.find_text(), (r.colors.text, Weight::Demi, false));
        assert_eq!(r.dm_cross().1, 1.0);
    }

    /// Panneau utilisateur : nom et statut en 500, survol à 16 %, coupé en rouge à 12 et 24 %.
    #[test]
    fn user_panel_follows_the_client() {
        let t = Preset::Sombre.tokens();
        assert_eq!((t.panel_name_weight(), t.panel_status_weight()), (Weight::Medium, Weight::Medium));
        // `#97979f` à 16 % (à un cran de prémultiplication près).
        let (fill, want) = (t.panel_hover_fill(), Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 41));
        assert!(fill.a() == 41 && [(fill.r(), want.r()), (fill.g(), want.g()), (fill.b(), want.b())].iter().all(|(a, b)| a.abs_diff(*b) <= 1), "{fill:?}");
        assert_eq!(t.panel_zone_radius(), CornerRadius::same(4));
        assert_eq!(t.panel_off_fill(t.panel_bg(), false), Color32::from_rgba_unmultiplied(0xd2, 0x2d, 0x39, 31));
        assert_eq!(t.panel_off_fill(t.panel_bg(), true), Color32::from_rgba_unmultiplied(0xd2, 0x2d, 0x39, 62));
        assert_eq!(t.panel_split_gap(), 1.0);
        let r = Preset::Rouille.tokens();
        assert_eq!((r.panel_name_weight(), r.panel_hover_fill(), r.panel_split_gap()), (Weight::Demi, r.colors.row_hover, 0.0));
    }

    /// Panneau vocal : bouton actif en vert à 12 % (24 % au survol) ; l'icône y tient 3:1
    /// dans chaque préréglage calqué, sinon l'aplat d'accent d'avant.
    #[test]
    fn voice_tool_active_is_translucent_green_with_readable_icon() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            for hot in [false, true] {
                let (fill, stroke, ink) = t.voice_tool_active(hot);
                let under = over(fill, t.panel_bg());
                assert!(contrast_ratio(ink, under) >= super::super::MIN_MUTED, "{} : icône {:.2}", p.key(), contrast_ratio(ink, under));
                if fill.a() < 255 {
                    assert_eq!((ink, stroke.width), (t.colors.online, 1.0), "{}", p.key());
                    assert_eq!(fill.a(), if hot { 62 } else { 31 }, "{}", p.key());
                } else {
                    assert_eq!((fill, ink), (t.colors.accent, t.colors.on_accent), "{}", p.key());
                }
            }
        }
        let t = Preset::Sombre.tokens();
        assert_eq!(t.voice_tool_active(false).0.a(), 31, "Sombre : le vert tient");
        assert_eq!(t.voice_tool_icon(24.0), 20.0);
        let r = Preset::Rouille.tokens();
        assert_eq!(r.voice_tool_active(false).0, r.colors.accent);
        assert_eq!(r.voice_tool_icon(24.0), 24.0);
    }

    const QUATRE: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];

    /// Pastille vocale du rail : noir au repos, vert positif du client connecté, icône blanche lisible.
    #[test]
    fn rail_voice_disc_follows_the_client() {
        let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let green = if p == Preset::Clair { rgb(0x269153) } else { rgb(0x3d9e60) };
            assert_eq!(t.rail_voice_disc(true), Some((green, Color32::WHITE)), "{}", p.key());
            assert_eq!(t.rail_voice_disc(false), Some((Color32::BLACK, Color32::WHITE)), "{}", p.key());
            for connected in [false, true] {
                let (fill, icon) = t.rail_voice_disc(connected).expect("pastille");
                assert!(contrast_ratio(icon, fill) >= super::super::MIN_MUTED, "{} {connected}", p.key());
            }
        }
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(p.tokens().rail_voice_disc(true), None, "{}", p.key());
        }
        // `online` désaturé (gris) ou réglé : le fond se dérive de `online` et l'icône blanche y tient.
        for online in [Color32::from_rgb(0x85, 0x85, 0x85), Color32::from_rgb(0x22, 0x55, 0xcc)] {
            for p in QUATRE {
                let mut t = p.tokens();
                t.colors.online = online;
                let (fill, icon) = t.rail_voice_disc(true).expect("pastille");
                assert!(![rgb(0x3d9e60), rgb(0x269153)].contains(&fill), "{} {online:?}", p.key());
                assert!(contrast_ratio(icon, fill) >= super::super::MIN_MUTED, "{} {online:?}", p.key());
                if online.r() == online.b() {
                    assert!(fill.r() == fill.b() && fill.g() == fill.b(), "{} gris", p.key());
                } else {
                    assert!(fill.b() > fill.r(), "{} bleu", p.key());
                }
                assert_eq!(t.rail_voice_disc(false), Some((Color32::BLACK, Color32::WHITE)));
            }
        }
    }

    /// Salon vocal : encre, icône et graisse des salons ; fond « sélectionné » seulement ouvert.
    #[test]
    fn voice_row_look() {
        for p in QUATRE {
            let t = p.tokens();
            let c = &t.colors;
            let idle = t.voice_row_look(false, false, false, false, false);
            assert_eq!((idle.fill, idle.text, idle.icon, idle.weight), (None, c.channel_idle, c.channel_idle, Weight::Medium), "{}", p.key());
            let hot = t.voice_row_look(false, false, true, false, false);
            assert_eq!((hot.fill, hot.text), (Some(c.row_hover), c.text_strong), "{}", p.key());
            let mine = t.voice_row_look(true, false, false, true, false);
            assert_eq!((mine.fill, mine.text, mine.weight, mine.icon), (None, c.text_strong, Weight::Medium, t.channel_row_ink(RowState { selected: true, ..RowState::default() }).icon), "{} : connecté, le haut-parleur prend l'icône forte", p.key());
            let away = t.voice_row_look(false, false, false, true, false);
            assert_eq!(away.icon, c.online, "{} : occupé sans moi, il garde le vert", p.key());
            assert_eq!(t.voice_row_look(false, true, false, true, false).icon, t.channel_row_ink(RowState { selected: true, ..RowState::default() }).icon, "{} : ouvert", p.key());
            assert_eq!(t.voice_row_look(true, true, false, false, false).fill, Some(c.selected), "{}", p.key());
        }
        // Non lu : le texte fort dans tous les préréglages, le reste inchangé.
        for p in Preset::ALL {
            let t = p.tokens();
            let (plain, unread) = (t.voice_row_look(false, false, false, false, false), t.voice_row_look(false, false, false, false, true));
            assert_eq!(unread.text, t.colors.text_strong, "{}", p.key());
            assert_eq!((unread.fill, unread.icon, unread.weight), (plain.fill, plain.icon, plain.weight), "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        let c = &r.colors;
        let mine = r.voice_row_look(true, false, false, false, false);
        assert_eq!((mine.fill, mine.text, mine.icon, mine.weight), (Some(c.selected), c.text_strong, c.text_strong, Weight::Regular));
        let idle = r.voice_row_look(false, false, false, false, false);
        assert_eq!((idle.fill, idle.text, idle.icon), (None, c.muted, c.faint));
        assert_eq!(r.voice_row_look(false, false, true, true, false).text, c.text);
    }

    /// Occupants : nom en couleur des salons au repos, fort au survol et en parlant ; icônes
    /// d'état au moins 3:1 sur le survol ; marge droite de 8. Rouille : muted, 4.
    #[test]
    fn voice_user_ink() {
        for p in QUATRE {
            let t = p.tokens();
            let c = &t.colors;
            assert_eq!((t.voice_user_ink(false, false), t.voice_user_ink(false, true), t.voice_user_ink(true, false)), (c.channel_idle, c.text_strong, c.text_strong), "{}", p.key());
            assert!(contrast_ratio(t.voice_user_icon_ink(), c.row_hover) >= super::super::MIN_MUTED, "{}", p.key());
            assert_eq!(t.voice_user_edge(), 8.0, "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!((r.voice_user_ink(false, false), r.voice_user_ink(false, true), r.voice_user_ink(true, false)), (r.colors.muted, r.colors.muted, r.colors.text_strong));
        assert_eq!((r.voice_user_icon_ink(), r.voice_user_edge()), (r.colors.muted, r.spacing.item_x / 2.0));
    }

    /// États du panneau vocal : lisibles (4,5:1) sur le fond de la carte, couleurs de retour du client.
    #[test]
    fn voice_status_ink() {
        for p in Preset::ALL {
            let t = p.tokens();
            for s in [VoiceStatus::Connected, VoiceStatus::Connecting, VoiceStatus::EncryptionOff, VoiceStatus::Failed] {
                let r = contrast_ratio(t.voice_status_ink(s), t.panel_bg());
                assert!(r >= super::super::MIN_TEXT, "{} {s:?} : {r:.2}", p.key());
            }
        }
        let ink = |p: Preset, s| p.tokens().voice_status_ink(s);
        let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        // Table entière : positif, avertissement ; critique = danger.
        for (p, positive, warning) in [(Preset::Sombre, 0x5eb479, 0xea9800), (Preset::Cendre, 0x7ecb94, 0xfcb529), (Preset::Onyx, 0x41a063, 0xce8100), (Preset::Clair, 0x01713a, 0x945300)] {
            assert_eq!((ink(p, VoiceStatus::Connected), ink(p, VoiceStatus::Connecting), ink(p, VoiceStatus::EncryptionOff)), (rgb(positive), rgb(warning), rgb(warning)), "{}", p.key());
            assert_eq!(ink(p, VoiceStatus::Failed), p.tokens().colors.danger, "{}", p.key());
            // La table des pastilles d'origine suit le préréglage.
            let c = p.tokens().colors;
            assert_eq!(Tokens::voice_client_inks(p).map(|v| (v.0, v.1)), Some((c.online, c.idle)), "{}", p.key());
        }
        // Un thème dont online ou idle sont réglés à la main garde ses jetons (ramenés à 4,5:1).
        let mut tuned = Preset::Clair.tokens();
        tuned.colors.online = rgb(0x00aa00);
        tuned.colors.idle = rgb(0xaa00aa);
        for s in [VoiceStatus::Connected, VoiceStatus::Connecting] {
            assert!(contrast_ratio(tuned.voice_status_ink(s), tuned.panel_bg()) >= super::super::MIN_TEXT, "{s:?}");
        }
        let mut keep = Preset::Clair.tokens();
        keep.colors.online = rgb(0x005a2a);
        assert_eq!(keep.voice_status_ink(VoiceStatus::Connected), rgb(0x005a2a), "un jeton déjà lisible reste tel quel");
        let r = Preset::Rouille.tokens();
        assert_eq!((r.voice_status_ink(VoiceStatus::Connected), r.voice_status_ink(VoiceStatus::EncryptionOff), r.voice_status_ink(VoiceStatus::Failed)), (r.colors.online, r.colors.idle, r.colors.danger));
    }

    /// Boutons-icônes du panneau vocal : 32 de côté et icône de 20 dans le client, écart de 4,
    /// 12 entre les rangées ; Rouille garde ses 27 et son écart de 2.
    #[test]
    fn voice_buttons_follow_the_client() {
        for p in QUATRE {
            let t = p.tokens();
            assert_eq!((t.voice_button_side(6.0), t.voice_button_icon(6.0), t.voice_button_gap(), t.voice_rows_space(4.0)), (32.0, 20.0, 4.0, 8.0), "{}", p.key());
            assert_eq!((t.voice_rows_space(4.0), t.voice_rows_space(6.0), t.voice_rows_space(14.0)), (8.0, 6.0, 0.0), "{} : 12 entre les rangées, quel que soit item_y", p.key());
            assert_eq!(t.voice_button_hover(), t.press_fill(), "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!(r.voice_button_side(6.0), Tokens::icon_button_side(r.typography.button, 6.0));
        assert_eq!(r.voice_button_side(6.0), 27.0);
        assert_eq!((r.voice_button_gap(), r.voice_rows_space(4.0), r.voice_button_hover()), (r.spacing.item_y / 2.0, r.spacing.item_y, r.colors.row_hover));
    }

    /// En-tête de salon : icône de 20, titre et sujet en 500, filet de `panel_border` suivi de 4,
    /// marge droite de 8, icônes faint / muted / text_strong.
    #[test]
    fn chat_head_follows_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let c = &t.colors;
            assert_eq!(t.head_channel_icon(24.0), (20.0, c.channel_idle), "{}", p.key());
            assert_eq!((t.head_title_weight(), t.head_topic()), (Weight::Medium, (14.0, Weight::Medium)), "{}", p.key());
            assert_eq!(t.head_rule(), (c.panel_border, 4.0), "{}", p.key());
            assert_eq!(t.chat_head_right(16.0), 8.0, "{}", p.key());
            assert_eq!((t.head_icon_ink(false, false), t.head_icon_ink(true, false), t.head_icon_ink(true, true), t.head_icon_ink(false, true)), (c.faint, c.muted, c.text_strong, c.text_strong), "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!((r.head_channel_icon(24.0), r.chat_head_right(16.0), r.head_title_weight()), ((24.0, r.colors.faint), 16.0, Weight::Demi));
        assert_eq!(r.head_icon_ink(true, false), r.colors.text_strong);
    }

    /// Barre de titre : cases de 24 de rayon 6, écart 12, flèches écartées de 8 ; survol translucide.
    #[test]
    fn title_bar_items_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.bar_item(32.0), t.bar_gaps()), ((24.0, 6.0), (12.0, 8.0)), "{}", p.key());
            assert_eq!(t.bar_item_fill(false, false), Color32::TRANSPARENT);
            assert_eq!(t.bar_item_fill(true, false), over(t.colors.hover, t.colors.bg0), "{}", p.key());
            assert_eq!(t.bar_item_fill(true, true), over(t.press_fill(), t.colors.bg0), "{}", p.key());
            assert_eq!(t.bar_window_fill(false), over(t.colors.hover, t.colors.bg0), "{}", p.key());
            assert_eq!(t.bar_item_ink(t.colors.faint, false, false), t.colors.faint);
            assert_eq!(t.bar_item_ink(t.colors.faint, true, false), t.colors.text_strong);
        }
        let r = Preset::Rouille.tokens();
        assert_eq!((r.bar_item(32.0), r.bar_gaps(), r.bar_item_fill(true, false)), ((32.0, 0.0), (0.0, 0.0), Color32::TRANSPARENT));
        // Flèches : 24 + 8 + 24 centrés sur les 72 du rail, soit à 8 du bord ; éteintes à 0,3.
        let t = Preset::Sombre.tokens();
        assert_eq!(t.bar_arrows_left(0.0, 24.0), 8.0);
        assert_eq!(t.bar_arrow_off(), t.colors.muted.gamma_multiply(0.3));
        assert_eq!((t.bar_rest_ink(true), t.bar_rest_ink(false)), (t.colors.faint, t.colors.muted));
        assert_eq!((r.bar_arrows_left(0.0, 32.0), r.bar_arrow_off(), r.bar_rest_ink(true)), (r.spacing.item_x, r.colors.faint.gamma_multiply(0.45), r.colors.muted));
    }

    /// Le filet entre colonne et discussion : absent en Sombre et en Clair (fonds différents), présent en Onyx.
    #[test]
    fn channels_border_only_when_both_backgrounds_match() {
        assert!(!Preset::Sombre.tokens().channels_border_drawn());
        assert!(!Preset::Clair.tokens().channels_border_drawn());
        assert!(Preset::Onyx.tokens().channels_border_drawn());
        assert!(Preset::Rouille.tokens().channels_border_drawn());
        assert_eq!((Preset::Sombre.tokens().channels_corner(), Preset::Rouille.tokens().channels_corner()), (12.0, 0.0));
    }

    /// Anneau d'un occupant qui parle : 1 de large, écarté de 2 ; icônes d'état de 16.
    #[test]
    fn speaking_ring_and_state_icons() {
        let t = Preset::Sombre.tokens();
        assert_eq!(t.speaking_ring(), (2.0, 1.0));
        assert_eq!(t.voice_state_icon(), 16.0);
        // L'avatar de l'occupant reste de 24 dans une ligne de 32.
        assert_eq!(t.voice_avatar_in(32.0), 24.0);
        assert_eq!(Preset::Rouille.tokens().speaking_ring(), (1.0, 2.0));
    }

    /// Le survol fort est le jeton `hover` à 16 % (un tiers plus dense que 12 %).
    #[test]
    fn press_fill_is_a_third_denser_than_hover() {
        let t = Preset::Sombre.tokens();
        assert_eq!((t.colors.hover.a(), t.press_fill().a()), (31, 41));
        assert_eq!(over(Color32::from_rgba_unmultiplied(255, 255, 255, 0), Color32::BLACK), Color32::BLACK);
        assert_eq!(over(Color32::from_rgba_unmultiplied(255, 255, 255, 255), Color32::BLACK), Color32::WHITE);
    }

    /// Colonne des paramètres : libellé d'entrée en graisse moyenne, titre de groupe de 14 en moyenne ;
    /// les autres préréglages gardent le demi-gras et la petite taille.
    #[test]
    fn settings_column_follows_the_client() {
        for p in Preset::ALL {
            let t = p.tokens();
            if t.calque() {
                assert_eq!((t.settings_entry_weight(), t.settings_group_title()), (Weight::Medium, (14.0, Weight::Medium)), "{}", p.key());
            } else {
                assert_eq!((t.settings_entry_weight(), t.settings_group_title()), (Weight::Demi, (t.typography.small, Weight::Demi)), "{}", p.key());
            }
        }
    }
}
