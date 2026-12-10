//! Vue d'appel dans les préréglages calqués (Sombre, Cendre, Onyx, Clair), aux mesures
//! relevées sur le client : tuiles, scène, écart, anneau de parole, filet du bandeau et
//! étiquette du nom. Même règle que `shell.rs` : chaque valeur propre au calque est une
//! petite fonction pure essayée ; les autres préréglages gardent leur rendu d'avant
//! (`None` ou la branche `else`).

use super::{client_grey_pct, Preset, Tokens};
use eframe::egui::{vec2, Color32, Stroke, Vec2};

/// Étiquette du nom posée sur une tuile : marges, remplissage, rayon, voile, encre et disque d'avatar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileLabelLook {
    /// Distance au bord de la tuile.
    pub margin: f32,
    /// Remplissage intérieur (horizontal, vertical).
    pub pad: Vec2,
    pub radius: u8,
    pub veil: Color32,
    /// Encre du nom et des icônes d'état : jamais atténuée ni rouge sur ce voile.
    pub ink: Color32,
    /// Diamètre du disque d'avatar et écart qui le sépare du nom.
    pub disc: f32,
    pub disc_gap: f32,
}

/// Fond d'une tuile d'appel (valeur relevée sur le client).
const TILE_FILL: u32 = 0x1e1f22;
/// Anneau de parole (valeur relevée sur le client).
const SPEAKING_GREEN: u32 = 0x3d9e60;

impl Tokens {
    /// Fond d'une tuile d'appel : `#1e1f22` dans les quatre calqués (valeur relevée sur le client), `bg3` ailleurs.
    pub fn call_tile_fill(&self) -> Color32 {
        if self.calque() { Color32::from_rgb((TILE_FILL >> 16) as u8, (TILE_FILL >> 8) as u8, TILE_FILL as u8) } else { self.colors.bg3 }
    }

    /// Fond de la scène d'appel (et de sa barre de commandes) : noir dans les calqués, Clair compris ;
    /// celui de la vue d'appel (`call_bg()`) ailleurs.
    pub fn call_stage_bg(&self) -> Color32 {
        if self.calque() { Color32::BLACK } else { self.call_bg() }
    }

    /// Fond du bandeau d'appel d'un message privé. Calqués : la surface haute du thème sans vidéo
    /// (`window_fill()`, valeur relevée sur le client par le jeton de fenêtre : Sombre `#242429`,
    /// Onyx `#0a0a0c`, Clair `#ffffff`), noir quand la vidéo agrandit le bandeau, comme le cadre
    /// d'appel agrandi du client. Cendre n'a pas de surface haute propre et rend `bg2` : c'est un
    /// écart voulu, car l'aplat rouge de la pastille « micro coupé » n'y ferait que 2,73:1 sur
    /// `bg3`, contre 3,12:1 sur `bg2`. Un `window_bg` réglé à la main passe devant. Hors calque,
    /// `call_bg()` pour les deux cas (il sert aussi au sélecteur de partage).
    pub fn call_band_bg(&self, video: bool) -> Color32 {
        if self.calque() && !video { self.window_fill() } else { self.call_stage_bg() }
    }

    /// Écart entre deux tuiles : 8 dans les calqués, l'écart des médias (2 au moins) ailleurs.
    pub fn call_tile_gap(&self) -> f32 {
        if self.calque() { 8.0 } else { self.spacing.media_gap.max(2.0) }
    }

    /// Anneau d'une tuile dont la personne parle : un trait vert de 2 puis un trait noir de 1,
    /// tracés en dedans dans cet ordre ; `None` hors calque (le rendu d'avant). Le vert du client
    /// n'est rendu que si `online` est celui du préréglage ; désaturé ou réglé à la main, l'anneau
    /// se dérive de `online`, éclairci vers `on_media()` jusqu'à `MIN_MUTED` sur le fond des
    /// tuiles et sur le noir de la scène (les tuiles sont sombres aussi en Clair).
    pub fn speaking_tile_ring(&self) -> Option<(Stroke, Stroke)> {
        if !self.calque() {
            return None;
        }
        let green = if self.online_is_preset() {
            Color32::from_rgb((SPEAKING_GREEN >> 16) as u8, (SPEAKING_GREEN >> 8) as u8, SPEAKING_GREEN as u8)
        } else {
            let tile = Color32::from_rgb((TILE_FILL >> 16) as u8, (TILE_FILL >> 8) as u8, TILE_FILL as u8);
            Self::reach_toward(self.colors.online, self.on_media(), &[tile, Color32::BLACK], super::MIN_MUTED)
        };
        Some((Stroke::new(2.0, green), Stroke::new(1.0, Color32::BLACK)))
    }

    /// Filet sous le bandeau de l'appel d'un message privé : seul Onyx en porte un (le gris du client
    /// à 20 %) ; Sombre, Cendre et Clair `None` ; ailleurs, le contour ordinaire.
    pub fn band_rule(&self) -> Option<Stroke> {
        match self.base {
            Preset::Onyx => Some(Stroke::new(1.0, client_grey_pct(20))),
            Preset::Sombre | Preset::Cendre | Preset::Clair => None,
            _ => Some(Stroke::new(self.shapes.border.max(1.0), self.colors.border)),
        }
    }

    /// Étiquette du nom d'une tuile : `compact` pour les petites tuiles de la bande ; `None` hors calque.
    pub fn tile_label_look(&self, compact: bool) -> Option<TileLabelLook> {
        self.calque().then(|| TileLabelLook {
            margin: if compact { 4.0 } else { 12.0 },
            pad: vec2(12.0, 6.0),
            radius: 8,
            veil: self.overlay_fill(),
            ink: self.on_media(),
            disc: 32.0,
            disc_gap: 8.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, over, MIN_MUTED, MIN_TEXT};

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const AUTRES: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    #[test]
    fn call_band_follows_the_client() {
        let rgb = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
        for (p, want) in [(Preset::Sombre, rgb(0x242429)), (Preset::Cendre, rgb(0x2b2d31)), (Preset::Onyx, rgb(0x0a0a0c)), (Preset::Clair, rgb(0xffffff))] {
            let t = p.tokens();
            assert_eq!(t.call_band_bg(false), want, "{} sans vidéo", p.key());
            assert_eq!(t.call_band_bg(true), Color32::BLACK, "{} avec vidéo", p.key());
        }
        assert_eq!(Preset::Cendre.tokens().call_band_bg(false), Preset::Cendre.tokens().colors.bg2);
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.call_band_bg(false), t.call_band_bg(true)), (t.call_bg(), t.call_bg()), "{}", p.key());
        }
        let mut t = Preset::Sombre.tokens();
        t.colors.window_bg = rgb(0x010203);
        assert_eq!(t.call_band_bg(false), rgb(0x010203));
    }

    #[test]
    fn band_inks_read_on_the_band() {
        let pill = Color32::from_rgb(0xda, 0x3e, 0x44);
        for p in CALQUES {
            let t = p.tokens();
            let bg = t.call_band_bg(false);
            let c = &t.colors;
            assert!(contrast_ratio(c.danger, bg) >= MIN_TEXT, "{} danger", p.key());
            assert!(contrast_ratio(c.text_strong, bg) >= MIN_TEXT, "{} text_strong", p.key());
            assert!(contrast_ratio(c.online, bg) >= MIN_MUTED, "{} online", p.key());
            assert!(contrast_ratio(c.focus, bg) >= MIN_MUTED, "{} focus", p.key());
            assert!(contrast_ratio(pill, bg) >= MIN_MUTED, "{} pastille", p.key());
            assert!(contrast_ratio(c.focus, t.call_band_bg(true)) >= MIN_MUTED, "{} focus sur vidéo", p.key());
            assert!(contrast_ratio(c.button_text, c.button_bg) >= MIN_TEXT, "{} bouton", p.key());
            assert_ne!(c.button_bg, bg, "{} case +N", p.key());
        }
    }

    #[test]
    fn call_view_follows_the_client() {
        let tile = Color32::from_rgb(0x1e, 0x1f, 0x22);
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!((t.call_tile_fill(), t.call_stage_bg(), t.call_tile_gap()), (tile, Color32::BLACK, 8.0), "{}", p.key());
            let (green, black) = t.speaking_tile_ring().unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((green.width, black.width, black.color), (2.0, 1.0, Color32::BLACK), "{}", p.key());
            for ground in [tile, Color32::BLACK] {
                assert!(contrast_ratio(green.color, ground) >= MIN_MUTED, "{} anneau sur {ground:?}", p.key());
                assert!(contrast_ratio(t.on_media_dim(), ground) >= MIN_TEXT, "{} texte atténué sur {ground:?}", p.key());
            }
            let look = t.tile_label_look(false).unwrap_or_else(|| panic!("{}", p.key()));
            assert_eq!((look.margin, look.pad, look.radius, look.veil, look.ink, look.disc, look.disc_gap), (12.0, vec2(12.0, 6.0), 8, t.overlay_fill(), t.on_media(), 32.0, 8.0), "{}", p.key());
            assert_eq!(t.tile_label_look(true).map(|l| l.margin), Some(4.0), "{}", p.key());
            assert!(contrast_ratio(look.ink, over(look.veil, Color32::WHITE)) >= MIN_TEXT, "{}", p.key());
        }
        // `online` désaturé (gris) ou réglé : l'anneau se dérive de `online` et garde son contraste.
        for online in [Color32::from_rgb(0x85, 0x85, 0x85), Color32::from_rgb(0x22, 0x55, 0xcc)] {
            for p in CALQUES {
                let mut t = p.tokens();
                t.colors.online = online;
                let (ring, _) = t.speaking_tile_ring().unwrap_or_else(|| panic!("{}", p.key()));
                assert_ne!(ring.color, Color32::from_rgb(0x3d, 0x9e, 0x60), "{} {online:?}", p.key());
                for ground in [tile, Color32::BLACK] {
                    assert!(contrast_ratio(ring.color, ground) >= MIN_MUTED, "{} {online:?} anneau sur {ground:?}", p.key());
                }
                // Dérivé de `online` : un gris reste gris, un bleu reste plus bleu que rouge.
                if online.r() == online.b() {
                    assert!(ring.color.r() == ring.color.b() && ring.color.g() == ring.color.b(), "{} gris", p.key());
                } else {
                    assert!(ring.color.b() > ring.color.r(), "{} bleu", p.key());
                }
            }
        }
        // Le filet du bandeau : Onyx seul parmi les calqués.
        assert_eq!(Preset::Onyx.tokens().band_rule(), Some(Stroke::new(1.0, client_grey_pct(20))));
        for p in [Preset::Sombre, Preset::Cendre, Preset::Clair] {
            assert_eq!(p.tokens().band_rule(), None, "{}", p.key());
        }
        // Rouille : valeurs d'avant (écart de 6, trait du contour, fond de tuile et de scène).
        let r = Preset::Rouille.tokens();
        assert_eq!((r.call_tile_gap(), r.call_tile_fill(), r.call_stage_bg()), (r.spacing.media_gap.max(2.0), r.colors.bg3, r.call_bg()));
        assert_eq!(r.band_rule(), Some(Stroke::new(r.shapes.border.max(1.0), r.colors.border)));
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!((t.speaking_tile_ring(), t.tile_label_look(false)), (None, None), "{}", p.key());
            assert_eq!(t.call_tile_fill(), t.colors.bg3, "{}", p.key());
        }
    }
}
