//! Gabarit commun des préréglages calqués (Sombre, Cendre, Onyx, Clair) : gris et filets
//! du client, ombres, voile des commandes posées sur un média, cadres communs (fenêtre
//! modale, toast, sélecteur d'expressions), états des boutons, styles de défilement, barre
//! des non-lus et curseur. Même règle que `shell.rs` et `amis.rs` : chaque valeur propre
//! au calque est une petite fonction pure essayée ; les préréglages non calqués (Rouille,
//! Minuit, Contraste élevé, Compact, Aéré) gardent leur rendu d'avant (`None`, la valeur
//! `fallback` ou la branche `else`). Les aides de famille (`tint_*`, `edge_*`) rendent les
//! valeurs du client pour les calqués et, ailleurs, celles de Sombre : elles ne s'emploient
//! que dans une branche calquée. Toute valeur prise sur le client est une « valeur relevée
//! sur le client ».

use super::shell::lerp_color;
use super::{contrast_ratio, over, Elevation, Preset, Tokens, MIN_MUTED};
use eframe::egui::{self, Color32, CornerRadius, Margin, Shadow, Stroke};

/// Opacité du voile des commandes posées sur un média : noir à 56 % (valeur relevée sur le client).
pub const CLIENT_OVERLAY_ALPHA: u8 = 143;

/// Le gris du client (`#97979f`) à l'opacité `alpha` sur 255.
pub fn client_grey(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, alpha)
}

/// Le gris du client à `percent` pour cent d'opacité (arrondi au plus proche sur 255).
pub fn client_grey_pct(percent: u32) -> Color32 {
    client_grey(((percent * 255 + 50) / 100).min(255) as u8)
}

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Ton d'un bouton plein du gabarit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonTone {
    Primary,
    Danger,
    Success,
    Secondary,
}

/// Survol, appui et contour intérieur d'un bouton (le repos reste celui du bouton).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonStates {
    pub hover: Color32,
    pub active: Color32,
    pub edge: Stroke,
}

/// Bouton rond posé sur la bannière d'un profil.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerButton {
    pub side: f32,
    pub fill: Color32,
    pub stroke: Stroke,
    pub hover_stroke: Stroke,
    pub icon: f32,
    pub ink: Color32,
    /// Retrait du haut et du bord droit pour la carte (et la carte du compte).
    pub inset_card: (f32, f32),
    /// Retrait du haut et du bord droit pour le panneau d'un MP.
    pub inset_panel: (f32, f32),
}

/// Barre « non-lus » ou « mentions » posée en haut ou en bas d'une liste.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JumpBar {
    pub height: f32,
    pub radius: u8,
    pub fill: Color32,
    pub stroke: Stroke,
    pub ink: Color32,
    pub shadow: Shadow,
}

/// Famille de barre de défilement : fine (listes) ou large (discussion).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollKind {
    Thin,
    Chat,
}

/// Curseur : rail, partie remplie et poignée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderLook {
    pub rail_height: f32,
    pub rail_radius: u8,
    pub rail: Color32,
    pub fill: Color32,
    pub fill_edge: Stroke,
    pub handle: f32,
    pub handle_fill: Color32,
    pub handle_edge: Stroke,
    pub handle_shadow: Shadow,
}

impl Tokens {
    /// Préréglage d'Onyx ou de Clair : leurs gris et filets sont d'une autre opacité que ceux de Sombre.
    fn grey_family(&self) -> u8 {
        match self.base {
            Preset::Onyx => 1,
            Preset::Clair => 2,
            _ => 0,
        }
    }

    /// `want` s'il atteint `min` sur chacun des fonds `grounds`, sinon la couleur la plus proche,
    /// sur la route vers le texte fort (au pas de 1/64), qui l'atteint ; le texte fort en dernier recours.
    pub(super) fn reach(&self, want: Color32, grounds: &[Color32], min: f64) -> Color32 {
        Self::reach_toward(want, self.colors.text_strong, grounds, min)
    }

    /// Comme [`Tokens::reach`], sur la route vers `toward` (éclaircir vers le blanc des médias,
    /// foncer vers le noir) au lieu du texte fort.
    pub(super) fn reach_toward(want: Color32, toward: Color32, grounds: &[Color32], min: f64) -> Color32 {
        let ok = |c: Color32| grounds.iter().all(|g| contrast_ratio(c, *g) >= min);
        (0..=64).map(|i| lerp_color(want, toward, i as f32 / 64.0)).find(|c| ok(*c)).unwrap_or(toward)
    }

    // --- Surface la plus haute ---

    /// Surface la plus haute (notifications, bulles, encarts) : le jeton `highest_bg` s'il est
    /// posé, sinon `fallback`, le fond d'avant de l'usage.
    pub fn highest_fill(&self, fallback: Color32) -> Color32 {
        if self.colors.highest_bg.a() > 0 { self.colors.highest_bg } else { fallback }
    }

    // --- Familles de fonds et de filets ---

    /// Fond au repos d'un élément teinté : le gris du client à 8 %.
    pub fn tint_muted(&self) -> Color32 {
        client_grey_pct(8)
    }

    /// Fond survolé : le gris du client à 12 %.
    pub fn tint_subtle(&self) -> Color32 {
        client_grey_pct(12)
    }

    /// Fond choisi ou fond fort : 20 %, 24 % dans Onyx et Clair.
    pub fn tint_strong(&self) -> Color32 {
        client_grey_pct(if self.grey_family() == 0 { 20 } else { 24 })
    }

    /// Filet le plus discret : 4 %, 16 % dans Onyx, 20 % dans Clair.
    pub fn edge_muted(&self) -> Color32 {
        client_grey_pct([4, 16, 20][self.grey_family() as usize])
    }

    /// Filet discret : 12 %, 20 % dans Onyx, 28 % dans Clair.
    pub fn edge_subtle(&self) -> Color32 {
        client_grey_pct([12, 20, 28][self.grey_family() as usize])
    }

    /// Filet ordinaire : 20 %, 24 % dans Onyx, 40 % dans Clair.
    pub fn edge_normal(&self) -> Color32 {
        client_grey_pct([20, 24, 40][self.grey_family() as usize])
    }

    /// Filet marqué : 44 %, 52 % dans Clair.
    pub fn edge_strong(&self) -> Color32 {
        client_grey_pct(if self.grey_family() == 2 { 52 } else { 44 })
    }

    // --- Ombres et voile ---

    /// Ombre basse du client : `0 1 4`, noir à 14 % (8 % en Clair) ; aucune hors calque.
    pub fn shadow_low(&self) -> Shadow {
        if !self.calque() {
            return Shadow::NONE;
        }
        Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(if self.is_light() { 20 } else { 36 }) }
    }

    /// Ombre moyenne du client : `0 4 8`, noir à 16 % (8 % en Clair) ; aucune hors calque.
    pub fn shadow_medium(&self) -> Shadow {
        if !self.calque() {
            return Shadow::NONE;
        }
        Shadow { offset: [0, 4], blur: 8, spread: 0, color: Color32::from_black_alpha(if self.is_light() { 20 } else { 41 }) }
    }

    /// Voile des commandes posées sur un média : noir à 56 %, le même dans les quatre calqués.
    /// Le texte posé dessus est `on_media()` (4,5:1 au moins), jamais `on_media_dim()`.
    pub fn overlay_fill(&self) -> Color32 {
        Color32::from_black_alpha(CLIENT_OVERLAY_ALPHA)
    }

    // --- Boutons ---

    /// Boutons ronds de la bannière d'un profil ; `None` hors calque (disque `media_veil()`, icône 18, marge 16).
    pub fn banner_button(&self) -> Option<BannerButton> {
        self.calque().then(|| BannerButton {
            side: 32.0,
            fill: self.overlay_fill(),
            stroke: Stroke::new(1.0, Color32::from_white_alpha(20)),
            hover_stroke: Stroke::new(1.0, Color32::from_white_alpha(41)),
            icon: 16.0,
            ink: self.on_media(),
            inset_card: (8.0, 12.0),
            inset_panel: (8.0, 8.0),
        })
    }

    /// Accent du préréglage : `#5865f2`, `#5966f2` dans Cendre (valeurs relevées sur le client).
    /// Constante, pour ne pas reconstruire le préréglage à chaque image.
    fn preset_accent(&self) -> Color32 {
        if self.base == Preset::Cendre { rgb(0x5966f2) } else { rgb(0x5865f2) }
    }

    /// L'accent est celui du préréglage (et non un accent réglé dans Apparence ou le fichier).
    pub(super) fn accent_is_preset(&self) -> bool {
        self.colors.accent == self.preset_accent()
    }

    /// Le vert `online` est celui du préréglage (table de `voice_client_inks`, la seule) ; faux
    /// hors calque.
    pub(super) fn online_is_preset(&self) -> bool {
        Self::voice_client_inks(self.base).is_some_and(|(online, ..)| self.colors.online == online)
    }

    /// Survol et appui d'un repos réglé à la main : le repos assombri (facteurs 0,78 et 0,67 comme
    /// l'accent du client), davantage s'il le faut pour garder `on_accent` à `MIN_TEXT` ; `None` si
    /// le texte ne l'atteint pas en assombrissant (texte `on_accent` sombre).
    fn derived_states(&self, rest: Color32) -> Option<(Color32, Color32)> {
        let on = self.colors.on_accent;
        let dark = |mut k: f32| {
            let mul = |f: f32| Color32::from_rgb((f32::from(rest.r()) * f) as u8, (f32::from(rest.g()) * f) as u8, (f32::from(rest.b()) * f) as u8);
            while contrast_ratio(on, mul(k)) < super::MIN_TEXT {
                k *= 0.95;
                if k < 0.1 {
                    return None;
                }
            }
            Some((k, mul(k)))
        };
        let (k, hover) = dark(0.78)?;
        let (_, active) = dark(k * 0.86)?;
        Some((hover, active))
    }

    /// Survol, appui et contour d'un bouton du gabarit ; `None` hors calque (les mélanges de `widgets` restent).
    /// Les boutons secondaires posent le gris du client en couches sur le fond de repos `button_bg`
    /// (opacités (survol, appui) : Sombre et Cendre 11 et 23, Onyx 23 et 34, Clair 11 et 34).
    /// Les tons pleins rendent la paire du client si le repos est celui du préréglage (accent,
    /// `danger_fill()` ou `online` non réglés) ; sinon une paire dérivée du repos réel, ou `None`
    /// si `on_accent` n'y tient pas à 4,5:1 (`widgets` garde alors ses mélanges).
    pub fn button_states(&self, tone: ButtonTone) -> Option<ButtonStates> {
        if !self.calque() {
            return None;
        }
        let edge = Stroke::new(1.0, Color32::from_white_alpha(20));
        // Le repos n'est calculé (recherche de `success_fill`) que si la paire du client n'est pas rendue.
        let full = |client: bool, pair: (u32, u32), rest: &dyn Fn() -> Color32| {
            if client {
                Some(ButtonStates { hover: rgb(pair.0), active: rgb(pair.1), edge })
            } else {
                self.derived_states(rest()).map(|(hover, active)| ButtonStates { hover, active, edge })
            }
        };
        match tone {
            ButtonTone::Primary => full(self.accent_is_preset(), (0x4452bb, 0x3a48a3), &|| self.colors.accent),
            ButtonTone::Danger => {
                let rest = self.danger_fill();
                full(rest == rgb(0xd22d39), (0xa9232e, 0x971d28), &|| rest)
            }
            ButtonTone::Success => full(self.online_is_preset(), (0x006c37, 0x005f30), &|| self.success_fill()),
            ButtonTone::Secondary => {
                let (hover, active) = match self.base {
                    Preset::Onyx => (23, 34),
                    Preset::Clair => (11, 34),
                    _ => (11, 23),
                };
                Some(ButtonStates {
                    hover: over(client_grey(hover), self.colors.button_bg),
                    active: over(client_grey(active), self.colors.button_bg),
                    edge: Stroke::new(1.0, self.edge_muted()),
                })
            }
        }
    }

    // --- Cadres communs ---

    /// Cadre d'une fenêtre modale. Dans Sombre, Onyx et Clair : contour du filet ordinaire du
    /// client, ombre moyenne. Ailleurs, exactement le cadre d'avant.
    pub fn modal_frame(&self) -> egui::Frame {
        let frame = egui::Frame::new().fill(self.window_fill()).corner_radius(self.r_card());
        if self.exact() {
            frame.stroke(Stroke::new(self.border().width, self.edge_normal())).shadow(self.shadow_medium())
        } else {
            frame.stroke(self.border()).shadow(self.shadow(Elevation::Window))
        }
    }

    /// Filet entre deux lignes d'un menu : le filet des zones dans Sombre et Onyx, le séparateur ailleurs.
    pub fn menu_rule(&self) -> Color32 {
        if self.exact() && !self.is_light() { self.colors.panel_border } else { self.colors.separator }
    }

    /// Cadre d'une notification : surface la plus haute, rayon et marge de 12 dans les calqués ;
    /// ailleurs, le cadre d'avant (`float_frame` aux jetons du toast).
    pub fn toast_frame(&self) -> egui::Frame {
        if self.calque() {
            egui::Frame::new().fill(self.highest_fill(self.colors.bg3)).stroke(self.border()).shadow(self.shadow(Elevation::Menu)).corner_radius(12).inner_margin(12)
        } else {
            self.float_frame().corner_radius(self.r_toast()).inner_margin(self.toast_margin())
        }
    }

    /// Largeur du texte d'une notification : 256 (280 moins les marges) dans les calqués ; sans borne ailleurs.
    pub fn toast_text_width(&self) -> Option<f32> {
        self.calque().then_some(256.0)
    }

    /// Cadre du sélecteur d'expressions : rayon 8, marge haute de 16 seulement dans les calqués ;
    /// ailleurs, le cadre d'une fenêtre à la marge des embeds.
    pub fn picker_frame(&self) -> egui::Frame {
        if self.calque() {
            self.window_frame().corner_radius(8).inner_margin(Margin { left: 0, right: 0, top: 16, bottom: 0 })
        } else {
            self.window_frame().inner_margin(self.embed_margin())
        }
    }

    /// Case survolée du sélecteur d'expressions : fond, contour intérieur et rayon. Calqués : rayon 4 ;
    /// gris du client à 20 % (24 % dans Onyx) sans contour, sauf Clair (fond `bg2` cerné du filet discret).
    /// Ailleurs : le survol ordinaire.
    pub fn picker_cell_hover(&self) -> (Color32, Stroke, CornerRadius) {
        if !self.calque() {
            return (self.colors.hover, Stroke::NONE, self.r_row());
        }
        let r = CornerRadius::same(4);
        match self.base {
            Preset::Clair => (self.colors.bg2, Stroke::new(1.0, self.edge_subtle()), r),
            Preset::Onyx => (client_grey_pct(24), Stroke::NONE, r),
            _ => (client_grey_pct(20), Stroke::NONE, r),
        }
    }

    // --- Défilement ---

    /// Couleur du pouce d'une barre de défilement : valeur relevée sur le client, ramenée si besoin
    /// à `MIN_MUTED` sur `bg1` et sur `bg2`. Hors calque, celles de Sombre (la barre n'y change pas).
    pub fn scroll_thumb(&self, kind: ScrollKind) -> Color32 {
        let want = match (self.base, kind) {
            (Preset::Cendre, ScrollKind::Thin) => 0x767780,
            (Preset::Onyx, ScrollKind::Thin) => 0x595a63,
            (Preset::Clair, ScrollKind::Thin) => 0x8b8c94,
            (Preset::Cendre, ScrollKind::Chat) => 0x7d7e87,
            (Preset::Onyx, ScrollKind::Chat) => 0x595a63,
            (Preset::Clair, ScrollKind::Chat) => 0x8f9097,
            (_, ScrollKind::Thin) => 0x5f606a,
            (_, ScrollKind::Chat) => 0x666770,
        };
        self.reach(rgb(want), &[self.colors.bg1, self.colors.bg2], MIN_MUTED)
    }

    /// Copie de `base` aux barres de défilement du client (flottantes, 4 de large, 8 pour la
    /// discussion) ; `None` hors calque. Le contenu reprend le style normal : l'appelant le lui rend.
    pub fn scroll_style(&self, base: &egui::Style, kind: ScrollKind) -> Option<egui::Style> {
        if !self.calque() {
            return None;
        }
        let chat = kind == ScrollKind::Chat;
        let mut s = base.clone();
        let (width, margin) = if chat { (8.0, 4.0) } else { (4.0, 2.0) };
        let sc = &mut s.spacing.scroll;
        sc.floating = true;
        sc.bar_width = width;
        sc.floating_width = width;
        sc.floating_allocated_width = 0.0;
        sc.bar_inner_margin = 0.0;
        sc.bar_outer_margin = margin;
        sc.handle_min_length = if chat { 32.0 } else { 36.0 };
        sc.foreground_color = true;
        (sc.dormant_handle_opacity, sc.active_handle_opacity, sc.interact_handle_opacity) = (0.0, 1.0, 1.0);
        (sc.dormant_background_opacity, sc.active_background_opacity, sc.interact_background_opacity) = (0.0, 0.0, 0.0);
        let (thumb, r) = (self.scroll_thumb(kind), CornerRadius::same(if chat { 4 } else { 2 }));
        let w = &mut s.visuals.widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.fg_stroke.color = thumb;
            state.corner_radius = r;
        }
        Some(s)
    }

    // --- Barre des non-lus et curseur ---

    /// Barre « non-lus » (`mention` faux) ou « mentions » (vrai) hors de la vue. Calqués : valeurs
    /// relevées sur le client ; ailleurs, `bg3` (ou `danger_fill()`), le contour ordinaire et l'ombre des menus.
    pub fn jump_bar(&self, mention: bool) -> JumpBar {
        let (height, radius) = (24.0, 12);
        if !self.calque() {
            return if mention {
                JumpBar { height, radius, fill: self.danger_fill(), stroke: Stroke::NONE, ink: self.colors.on_accent, shadow: self.shadow(Elevation::Menu) }
            } else {
                JumpBar { height, radius, fill: self.colors.bg3, stroke: self.border(), ink: self.colors.text_strong, shadow: self.shadow(Elevation::Menu) }
            };
        }
        if mention {
            JumpBar { height, radius, fill: self.danger_fill(), stroke: Stroke::new(1.0, self.edge_subtle()), ink: self.colors.on_accent, shadow: self.shadow_medium() }
        } else {
            JumpBar {
                height,
                radius,
                fill: self.highest_fill(self.colors.bg3),
                stroke: Stroke::new(1.0, self.edge_normal()),
                ink: self.colors.text_strong,
                shadow: Shadow { offset: [0, 2], blur: 6, spread: 0, color: Color32::from_black_alpha(61) },
            }
        }
    }

    /// Curseur du client : rail de 4, rempli en `accent` opaque, poignée ronde blanche de 16 ;
    /// `None` hors calque.
    pub fn slider_look(&self) -> Option<SliderLook> {
        if !self.calque() {
            return None;
        }
        let rail = match self.base {
            Preset::Sombre => rgb(0x474851),
            Preset::Onyx => rgb(0x383940),
            Preset::Clair => rgb(0xc5c6ca),
            _ => self.box_fill(),
        };
        Some(SliderLook {
            rail_height: 4.0,
            rail_radius: 2,
            rail,
            fill: Color32::from_rgb(self.colors.accent.r(), self.colors.accent.g(), self.colors.accent.b()),
            fill_edge: Stroke::new(1.0, Color32::from_white_alpha(26)),
            handle: 16.0,
            handle_fill: Color32::WHITE,
            handle_edge: Stroke::new(1.0, self.edge_normal()),
            handle_shadow: self.shadow_low(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const AUTRES: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    fn luma(c: Color32) -> f64 {
        super::super::contrast::luminance(c)
    }

    #[test]
    fn client_greys_follow_the_client() {
        for (pct, a) in [(4, 10), (8, 20), (12, 31), (16, 41), (20, 51), (24, 61), (28, 71), (40, 102), (44, 112), (52, 133), (56, 143)] {
            assert_eq!(client_grey_pct(pct), client_grey(a), "{pct} %");
        }
        assert_eq!(client_grey(77), Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 77));
        // (muted, subtle, strong ; edges muted, subtle, normal, strong) en pour cent.
        let table = [
            (Preset::Sombre, [8, 12, 20], [4, 12, 20, 44]),
            (Preset::Cendre, [8, 12, 20], [4, 12, 20, 44]),
            (Preset::Onyx, [8, 12, 24], [16, 20, 24, 44]),
            (Preset::Clair, [8, 12, 24], [20, 28, 40, 52]),
        ];
        for (p, tints, edges) in table {
            let t = p.tokens();
            assert_eq!([t.tint_muted(), t.tint_subtle(), t.tint_strong()], tints.map(client_grey_pct), "{}", p.key());
            assert_eq!([t.edge_muted(), t.edge_subtle(), t.edge_normal(), t.edge_strong()], edges.map(client_grey_pct), "{}", p.key());
        }
        // Les aides ne dépendent que du préréglage : le fond du thème ne les déplace pas.
        assert_eq!(Preset::Sombre.tokens().edge_normal().a(), 51);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let mut t = p.tokens();
            let before = (t.tint_muted(), t.tint_strong(), t.edge_muted(), t.edge_normal(), t.edge_strong());
            (t.colors.bg0, t.colors.bg1, t.colors.bg2, t.colors.bg3) = (Color32::WHITE, Color32::from_rgb(9, 9, 9), Color32::from_rgb(200, 30, 30), Color32::BLACK);
            assert_eq!(before, (t.tint_muted(), t.tint_strong(), t.edge_muted(), t.edge_normal(), t.edge_strong()), "{}", p.key());
        }
    }

    #[test]
    fn highest_surface_follows_the_token_or_falls_back() {
        let mut t = Preset::Sombre.tokens();
        let fallback = Color32::from_rgb(1, 2, 3);
        assert_eq!(t.highest_fill(fallback), Color32::from_rgb(0x2c, 0x2d, 0x32));
        t.colors.highest_bg = Color32::TRANSPARENT;
        assert_eq!(t.highest_fill(fallback), fallback);
        assert_eq!(Preset::Onyx.tokens().highest_fill(fallback), Color32::from_rgb(0x17, 0x18, 0x1b));
        assert_eq!(Preset::Clair.tokens().highest_fill(fallback), Color32::WHITE);
        for p in [Preset::Cendre, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(p.tokens().highest_fill(fallback), fallback, "{}", p.key());
        }
    }

    #[test]
    fn shadows_follow_the_client() {
        let black = |a: u8, y: i8, blur: u8| Shadow { offset: [0, y], blur, spread: 0, color: Color32::from_black_alpha(a) };
        for p in [Preset::Sombre, Preset::Onyx] {
            assert_eq!(p.tokens().shadow_low(), black(36, 1, 4), "{}", p.key());
            assert_eq!(p.tokens().shadow_medium(), black(41, 4, 8), "{}", p.key());
        }
        assert_eq!(Preset::Clair.tokens().shadow_low(), black(20, 1, 4));
        assert_eq!(Preset::Clair.tokens().shadow_medium(), black(20, 4, 8));
        for p in AUTRES {
            assert_eq!(p.tokens().shadow_low(), Shadow::NONE, "{}", p.key());
            assert_eq!(p.tokens().shadow_medium(), Shadow::NONE, "{}", p.key());
        }
        // La carte active de la page Amis garde son ombre : celle de l'ombre basse d'Onyx.
        let onyx = Preset::Onyx.tokens();
        assert_eq!(onyx.active_card_shadow(), onyx.shadow_low());
        assert_eq!(Preset::Sombre.tokens().active_card_shadow(), Shadow::NONE);
    }

    #[test]
    fn overlay_keeps_media_text_readable() {
        assert_eq!(CLIENT_OVERLAY_ALPHA, 143);
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.overlay_fill(), Color32::from_black_alpha(143), "{}", p.key());
            for ground in [Color32::WHITE, Color32::BLACK, t.colors.bg2, t.colors.bg3, Color32::from_rgb(0x1e, 0x1f, 0x22)] {
                let seen = over(t.overlay_fill(), ground);
                assert!(contrast_ratio(t.on_media(), seen) >= super::super::MIN_TEXT, "{} sur {ground:?}", p.key());
            }
            // Le texte atténué ne tient pas sur le voile posé sur du blanc : il n'y est pas admis.
            assert!(contrast_ratio(t.on_media_dim(), over(t.overlay_fill(), Color32::WHITE)) < super::super::MIN_TEXT, "{}", p.key());
        }
    }

    #[test]
    fn banner_buttons_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            let b = t.banner_button().unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((b.side, b.icon, b.inset_card, b.inset_panel), (32.0, 16.0, (8.0, 12.0), (8.0, 8.0)), "{}", p.key());
            assert_eq!((b.stroke.color.a(), b.hover_stroke.color.a(), b.fill), (20, 41, t.overlay_fill()), "{}", p.key());
            for ground in [Color32::WHITE, Color32::BLACK] {
                assert!(contrast_ratio(b.ink, over(b.fill, ground)) >= MIN_MUTED, "{} sur {ground:?}", p.key());
            }
        }
        for p in AUTRES {
            assert_eq!(p.tokens().banner_button(), None, "{}", p.key());
        }
    }

    #[test]
    fn button_states_follow_the_client() {
        let hex = |v: u32| rgb(v);
        for p in CALQUES {
            let t = p.tokens();
            let pri = t.button_states(ButtonTone::Primary).unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((pri.hover, pri.active, pri.edge), (hex(0x4452bb), hex(0x3a48a3), Stroke::new(1.0, Color32::from_white_alpha(20))), "{}", p.key());
            let dan = t.button_states(ButtonTone::Danger).unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((dan.hover, dan.active), (hex(0xa9232e), hex(0x971d28)), "{}", p.key());
            let suc = t.button_states(ButtonTone::Success).unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((suc.hover, suc.active), (hex(0x006c37), hex(0x005f30)), "{}", p.key());
            for s in [pri, dan, suc] {
                for fill in [s.hover, s.active] {
                    assert!(contrast_ratio(t.colors.on_accent, fill) >= 6.0, "{} {fill:?}", p.key());
                }
            }
            let sec = t.button_states(ButtonTone::Secondary).unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!(sec.edge, Stroke::new(1.0, t.edge_muted()), "{}", p.key());
            for fill in [sec.hover, sec.active] {
                assert!(contrast_ratio(t.colors.button_text, fill) >= super::super::MIN_TEXT, "{} {fill:?}", p.key());
            }
            let (rest, hover, active) = (luma(t.colors.button_bg), luma(sec.hover), luma(sec.active));
            if t.is_light() {
                assert!(rest > hover && hover > active, "{}", p.key());
            } else {
                assert!(rest < hover && hover < active, "{}", p.key());
            }
        }
        // Les couches du gris du client sur le repos de Sombre redonnent ses valeurs à une unité près.
        let sombre = Preset::Sombre.tokens();
        let sec = sombre.button_states(ButtonTone::Secondary).expect("sombre");
        let near = |a: Color32, b: Color32| a.r().abs_diff(b.r()) <= 1 && a.g().abs_diff(b.g()) <= 1 && a.b().abs_diff(b.b()) <= 1;
        assert!(near(sec.hover, hex(0x36363c)));
        assert!(near(sec.active, hex(0x3b3b41)));
        for p in AUTRES {
            for tone in [ButtonTone::Primary, ButtonTone::Danger, ButtonTone::Success, ButtonTone::Secondary] {
                assert_eq!(p.tokens().button_states(tone), None, "{}", p.key());
            }
        }
    }

    /// Un accent, un rouge ou un vert réglé change le repos : les états ne sont plus ceux du client
    /// mais dérivés du repos réel, avec `on_accent` à 4,5:1 ; le contour du sondage suit l'accent.
    #[test]
    fn button_states_follow_a_tuned_rest() {
        let orange = rgb(0xe67e22);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let mut t = p.tokens();
            t.colors.accent = orange;
            let s = t.button_states(ButtonTone::Primary).unwrap_or_else(|| panic!("{}", p.key()));
            assert_ne!(s.hover, rgb(0x4452bb), "{}", p.key());
            assert_ne!(s.active, rgb(0x3a48a3), "{}", p.key());
            assert_ne!(s.hover, s.active, "{}", p.key());
            for fill in [s.hover, s.active] {
                assert!(contrast_ratio(t.colors.on_accent, fill) >= super::super::MIN_TEXT, "{} {fill:?}", p.key());
                // Dérivé de l'orange : le rouge domine encore le bleu.
                assert!(fill.r() > fill.b(), "{} {fill:?}", p.key());
            }
            assert!(luma(s.active) < luma(s.hover), "{}", p.key());
            // Les autres tons gardent la paire du client tant que leur repos est celui du préréglage.
            assert_eq!(t.button_states(ButtonTone::Danger).map(|d| d.hover), Some(rgb(0xa9232e)), "{}", p.key());
            // Le contour de « ma réponse » suit l'accent réglé, ramené à MIN_MUTED sur la carte.
            let look = t.poll_look().unwrap_or_else(|| panic!("{}", p.key()));
            assert!(look.stroke_mine.b() < 0xc0 && look.stroke_mine.r() > look.stroke_mine.b(), "{} {:?}", p.key(), look.stroke_mine);
            assert!(contrast_ratio(look.stroke_mine, t.content_card_fill()) >= MIN_MUTED, "{}", p.key());
            // Rouge et vert réglés.
            let mut d = p.tokens();
            d.colors.danger_bg = rgb(0x228822);
            let s = d.button_states(ButtonTone::Danger).map(|d| d.hover);
            assert_ne!(s, Some(rgb(0xa9232e)), "{}", p.key());
            let mut g = p.tokens();
            g.colors.online = rgb(0x2255cc);
            assert_ne!(g.button_states(ButtonTone::Success).map(|d| d.hover), Some(rgb(0x006c37)), "{}", p.key());
        }
        // Un texte `on_accent` sombre sur un accent clair : pas de paire (`widgets` garde ses mélanges).
        let mut t = Preset::Sombre.tokens();
        t.colors.accent = rgb(0xf1c40f);
        t.colors.on_accent = rgb(0x707070);
        assert_eq!(t.button_states(ButtonTone::Primary), None);
    }

    #[test]
    fn modal_frame_follows_the_client() {
        for (p, pct) in [(Preset::Sombre, 20), (Preset::Onyx, 24), (Preset::Clair, 40)] {
            let t = p.tokens();
            let f = t.modal_frame();
            assert_eq!(f.stroke, Stroke::new(t.border().width, client_grey_pct(pct)), "{}", p.key());
            assert_eq!(f.shadow, t.shadow_medium(), "{}", p.key());
            assert_eq!(f.fill, t.window_fill(), "{}", p.key());
        }
        // Sur la surface haute de Sombre, le filet à 20 % fait environ #3b3b41.
        let sombre = Preset::Sombre.tokens();
        let seen = over(sombre.modal_frame().stroke.color, sombre.window_fill());
        assert!(seen.r().abs_diff(0x3b) <= 1 && seen.g().abs_diff(0x3b) <= 1 && seen.b().abs_diff(0x41) <= 1, "{seen:?}");
        for p in [Preset::Cendre, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            let old = egui::Frame::new().fill(t.window_fill()).stroke(t.border()).corner_radius(t.r_card()).shadow(t.shadow(Elevation::Window));
            assert_eq!(t.modal_frame(), old, "{}", p.key());
        }
    }

    #[test]
    fn menu_rule_follows_the_menu_edge() {
        for p in [Preset::Sombre, Preset::Onyx] {
            let t = p.tokens();
            assert_eq!(t.menu_rule(), t.colors.panel_border, "{}", p.key());
        }
        for p in [Preset::Clair, Preset::Cendre, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            let t = p.tokens();
            assert_eq!(t.menu_rule(), t.colors.separator, "{}", p.key());
        }
    }

    #[test]
    fn modal_menu_and_toast_follow_the_client() {
        for (p, fill) in [(Preset::Sombre, Color32::from_rgb(0x2c, 0x2d, 0x32)), (Preset::Onyx, Color32::from_rgb(0x17, 0x18, 0x1b)), (Preset::Clair, Color32::WHITE)] {
            let t = p.tokens();
            let f = t.toast_frame();
            assert_eq!((f.fill, f.corner_radius, f.inner_margin, t.toast_text_width()), (fill, CornerRadius::same(12), Margin::same(12), Some(256.0)), "{}", p.key());
        }
        let cendre = Preset::Cendre.tokens();
        assert_eq!(cendre.toast_frame().fill, cendre.colors.bg3);
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.toast_frame(), t.float_frame().corner_radius(t.r_toast()).inner_margin(t.toast_margin()), "{}", p.key());
            assert_eq!(t.toast_text_width(), None, "{}", p.key());
        }
    }

    #[test]
    fn picker_follows_the_client() {
        let onyx = Preset::Onyx.tokens();
        let f = onyx.picker_frame();
        assert_eq!((f.corner_radius, f.inner_margin), (CornerRadius::same(8), Margin { left: 0, right: 0, top: 16, bottom: 0 }));
        assert_eq!(onyx.picker_cell_hover(), (client_grey_pct(24), Stroke::NONE, CornerRadius::same(4)));
        assert_eq!(Preset::Sombre.tokens().picker_cell_hover().0, client_grey_pct(20));
        assert_eq!(Preset::Cendre.tokens().picker_cell_hover().0, client_grey_pct(20));
        let clair = Preset::Clair.tokens();
        assert_eq!(clair.picker_cell_hover(), (clair.colors.bg2, Stroke::new(1.0, clair.edge_subtle()), CornerRadius::same(4)));
        let rouille = Preset::Rouille.tokens();
        assert_eq!(rouille.picker_frame(), rouille.window_frame().inner_margin(rouille.embed_margin()));
        assert_eq!(rouille.picker_cell_hover(), (rouille.colors.hover, Stroke::NONE, rouille.r_row()));
    }

    #[test]
    fn scroll_looks_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            for (kind, width, margin, min_len, radius) in [(ScrollKind::Thin, 4.0, 2.0, 36.0, 2), (ScrollKind::Chat, 8.0, 4.0, 32.0, 4)] {
                let base = egui::Style::default();
                let s = t.scroll_style(&base, kind).unwrap_or_else(|| panic!("{}", p.key()));
                let sc = &s.spacing.scroll;
                assert_eq!((sc.bar_width, sc.floating_width, sc.bar_outer_margin, sc.bar_inner_margin, sc.handle_min_length), (width, width, margin, 0.0, min_len), "{}", p.key());
                assert!(sc.floating && sc.foreground_color && sc.floating_allocated_width == 0.0, "{}", p.key());
                assert_eq!((sc.dormant_handle_opacity, sc.active_handle_opacity, sc.interact_handle_opacity), (0.0, 1.0, 1.0), "{}", p.key());
                assert_eq!(sc.fade, base.spacing.scroll.fade, "{}", p.key());
                let thumb = t.scroll_thumb(kind);
                for state in [&s.visuals.widgets.inactive, &s.visuals.widgets.hovered, &s.visuals.widgets.active] {
                    assert_eq!((state.fg_stroke.color, state.corner_radius), (thumb, CornerRadius::same(radius)), "{}", p.key());
                }
                for ground in [t.colors.bg1, t.colors.bg2] {
                    assert!(contrast_ratio(thumb, ground) >= MIN_MUTED, "{} {kind:?}", p.key());
                }
            }
        }
        // Une valeur du client qui tient déjà le seuil est gardée telle quelle ; sinon, mélangée vers le texte fort.
        for (p, want) in [(Preset::Sombre, 0x666770), (Preset::Cendre, 0x7d7e87), (Preset::Onyx, 0x595a63), (Preset::Clair, 0x8f9097)] {
            let t = p.tokens();
            let holds = [t.colors.bg1, t.colors.bg2].iter().all(|g| contrast_ratio(rgb(want), *g) >= MIN_MUTED);
            if holds {
                assert_eq!(t.scroll_thumb(ScrollKind::Chat), rgb(want), "{}", p.key());
            } else {
                assert_ne!(t.scroll_thumb(ScrollKind::Chat), rgb(want), "{}", p.key());
            }
        }
        for p in AUTRES {
            assert!(p.tokens().scroll_style(&egui::Style::default(), ScrollKind::Thin).is_none(), "{}", p.key());
        }
    }

    #[test]
    fn jump_bars_are_readable() {
        for p in Preset::ALL {
            let t = p.tokens();
            for mention in [false, true] {
                let b = t.jump_bar(mention);
                assert!(contrast_ratio(b.ink, b.fill) >= super::super::MIN_TEXT, "{} {mention}", p.key());
                assert_eq!((b.height, b.radius), (24.0, 12), "{}", p.key());
            }
        }
        let s = Preset::Sombre.tokens();
        let (read, mention) = (s.jump_bar(false), s.jump_bar(true));
        assert_eq!((read.fill, read.stroke.color, read.ink), (Color32::from_rgb(0x2c, 0x2d, 0x32), s.edge_normal(), s.colors.text_strong));
        assert_eq!(read.shadow, Shadow { offset: [0, 2], blur: 6, spread: 0, color: Color32::from_black_alpha(61) });
        assert_eq!((mention.fill, mention.stroke.color, mention.ink, mention.shadow), (s.danger_fill(), s.edge_subtle(), s.colors.on_accent, s.shadow_medium()));
        let r = Preset::Rouille.tokens();
        assert_eq!((r.jump_bar(false).fill, r.jump_bar(false).stroke, r.jump_bar(true).stroke), (r.colors.bg3, r.border(), Stroke::NONE));
    }

    #[test]
    fn slider_follows_the_client() {
        for (p, rail) in [(Preset::Sombre, 0x474851), (Preset::Onyx, 0x383940), (Preset::Clair, 0xc5c6ca)] {
            let t = p.tokens();
            let s = t.slider_look().unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((s.rail_height, s.rail_radius, s.rail, s.handle, s.handle_fill), (4.0, 2, rgb(rail), 16.0, Color32::WHITE), "{}", p.key());
            assert_eq!((s.fill.a(), s.fill_edge.color.a(), s.handle_edge.color, s.handle_shadow), (255, 26, t.edge_normal(), t.shadow_low()), "{}", p.key());
        }
        let clair = Preset::Clair.tokens();
        let s = clair.slider_look().expect("clair");
        assert!(contrast_ratio(s.fill, s.rail) >= 2.69, "contraste du client en Clair (2,70:1) : {}", contrast_ratio(s.fill, s.rail));
        let cendre = Preset::Cendre.tokens();
        assert_eq!(cendre.slider_look().expect("cendre").rail, cendre.box_fill());
        for p in AUTRES {
            assert_eq!(p.tokens().slider_look(), None, "{}", p.key());
        }
    }
}
