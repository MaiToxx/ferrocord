//! Cases à cocher et boutons radio des préréglages calqués : dessin aux mesures
//! relevées sur le client. Les valeurs passent par ici, en fonctions pures
//! essayées ; `ui::choice` les dessine, pour les réglages, les fenêtres et les
//! menus. Les autres préréglages gardent le rendu d'egui (`choice_look` rend `None`).

use super::{contrast_ratio, shell::over, Tokens};
use eframe::egui::Color32;

/// Épaisseur du contour d'une case non cochée.
pub const CHECK_EDGE: f32 = 1.0;
/// Épaisseur de l'anneau d'un bouton radio.
pub const RADIO_EDGE: f32 = 2.0;

/// Mesures et couleurs fixes d'une case ou d'un bouton radio ; le gris du
/// contour, qui dépend du fond et du survol, vient de [`Tokens::choice_edge`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChoiceLook {
    /// Côté de la case ou du bouton.
    pub side: f32,
    /// Rayon des coins d'une case (le bouton radio est rond).
    pub radius: f32,
    /// Fond d'une case non cochée : noir à 8 %.
    pub off_fill: Color32,
    /// Aplat d'une case cochée ou d'un bouton choisi.
    pub on_fill: Color32,
    /// Coche ou point posé sur l'aplat.
    pub mark: Color32,
}

/// Gris du contour relevé sur le client, et sa part d'opacité au repos et au survol.
const GREY: [u8; 3] = [0x97, 0x97, 0x9f];
const REST_ALPHA: f32 = 0.64;
const HOT_ALPHA: f32 = 0.80;
/// Contraste minimal d'un contour ou d'un aplat avec le fond qui le porte.
const MIN_EDGE: f64 = 3.0;
/// Opacité (sur 255) du noir sous une case non cochée : 8 %.
const OFF_FILL_ALPHA: u8 = 20;

impl Tokens {
    /// Dessin des cases et des boutons radio : celui du client dans les préréglages
    /// calqués, `None` ailleurs (egui garde son rendu).
    pub fn choice_look(&self) -> Option<ChoiceLook> {
        self.calque().then(|| ChoiceLook { side: self.box_side(), radius: 4.0, off_fill: Color32::from_black_alpha(OFF_FILL_ALPHA), on_fill: self.colors.accent, mark: self.colors.on_accent })
    }

    /// Fonds sur lesquels une case ou un bouton radio peuvent paraître : colonne, page,
    /// menu et fenêtre.
    pub fn choice_grounds(&self) -> [Color32; 4] {
        [self.colors.bg1, self.colors.bg2, self.colors.menu_bg, self.window_fill()]
    }

    /// Contour d'une case non cochée ou anneau d'un bouton radio non choisi : `#97979f` à
    /// 64 % (80 % au survol) dans le client. Quand ce gris ne se voit pas à 3:1 sur l'un des
    /// fonds ([`Self::choice_grounds`]), il gagne en opacité puis, s'il le faut (thème clair),
    /// fonce vers le noir, de la plus petite quantité qui tient. Le survol n'est jamais plus
    /// discret que le repos.
    pub fn choice_edge(&self, hot: bool) -> Color32 {
        let under = Color32::from_black_alpha(OFF_FILL_ALPHA);
        let grounds = self.choice_grounds();
        let toward = if self.is_light() { 0.0 } else { 255.0 };
        let at = |base: f32, step: u32| {
            let s = step as f32 * 0.1;
            let alpha = base + (1.0 - base) * s.min(1.0);
            let k = (s - 1.0).max(0.0);
            let f = |c: u8| (f32::from(c) + (toward - f32::from(c)) * k).round() as u8;
            Color32::from_rgba_unmultiplied(f(GREY[0]), f(GREY[1]), f(GREY[2]), (alpha * 255.0).round() as u8)
        };
        let holds = |c: Color32| grounds.iter().all(|g| contrast_ratio(over(c, over(under, *g)), *g) >= MIN_EDGE);
        let step = (0..=20).find(|s| holds(at(REST_ALPHA, *s))).unwrap_or(20);
        at(if hot { HOT_ALPHA } else { REST_ALPHA }, step)
    }

    /// Contour d'une case cochée : aucun dans le client (l'aplat d'accent suffit), sauf quand
    /// l'accent ne se détache pas à 3:1 du fond `ground` (Cendre, dans un menu) : le gris du
    /// contour ordinaire borde alors l'aplat.
    pub fn choice_on_edge(&self, ground: Color32) -> Option<Color32> {
        (contrast_ratio(self.colors.accent, ground) < MIN_EDGE).then(|| self.choice_edge(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const NAMES: [&str; 4] = ["bg1", "bg2", "menu_bg", "fenêtre"];

    /// Mesures du client : 20 de côté, rayon 4, fond noir à 8 %, aplat d'accent et coche `on_accent` ;
    /// rien de tout cela ailleurs (egui garde son rendu).
    #[test]
    fn choice_look_follows_the_client_in_calque_presets() {
        for p in Preset::ALL {
            let t = p.tokens();
            match t.choice_look() {
                Some(l) => {
                    assert!(p.calque(), "{}", p.key());
                    assert_eq!((l.side, l.radius, l.off_fill), (20.0, 4.0, Color32::from_black_alpha(20)), "{}", p.key());
                    assert_eq!((l.on_fill, l.mark), (t.colors.accent, t.colors.on_accent), "{}", p.key());
                }
                None => assert!(!p.calque(), "{}", p.key()),
            }
        }
        assert_eq!((CHECK_EDGE, RADIO_EDGE), (1.0, 2.0));
    }

    /// Le contour d'une case non cochée et l'anneau d'un radio, posés sur le fond de la case,
    /// se voient (3:1) sur tous les fonds, au repos comme au survol (règle : ne se relâche pas).
    #[test]
    fn unchecked_edge_is_visible_on_every_ground() {
        for p in CALQUES {
            let t = p.tokens();
            let look = t.choice_look().unwrap();
            for (name, bg) in NAMES.into_iter().zip(t.choice_grounds()) {
                for hot in [false, true] {
                    let seen = over(t.choice_edge(hot), over(look.off_fill, bg));
                    let r = contrast_ratio(seen, bg);
                    assert!(r >= 3.0, "{} contour {} sur {name} : {r:.2}", p.key(), if hot { "survolé" } else { "au repos" });
                }
            }
        }
    }

    /// L'aplat d'une case cochée se détache (3:1) de chaque fond, ou à défaut est bordé du gris du
    /// contour (qui, lui, tient) ; la coche s'y lit (4,5:1). Règle : ne se relâche pas.
    #[test]
    fn checked_fill_is_visible_on_every_ground() {
        for p in CALQUES {
            let t = p.tokens();
            let look = t.choice_look().unwrap();
            for (name, bg) in NAMES.into_iter().zip(t.choice_grounds()) {
                let r = contrast_ratio(look.on_fill, bg);
                if r < 3.0 {
                    let edge = t.choice_on_edge(bg).unwrap_or_else(|| panic!("{} aplat sur {name} : {r:.2} sans contour", p.key()));
                    let seen = contrast_ratio(over(edge, bg), bg);
                    assert!(seen >= 3.0, "{} contour de l'aplat sur {name} : {seen:.2}", p.key());
                } else {
                    assert_eq!(t.choice_on_edge(bg), None, "{} {name}", p.key());
                }
            }
            assert!(contrast_ratio(look.mark, look.on_fill) >= 4.5, "{} coche", p.key());
        }
    }

    /// Le survol ne rend jamais le contour plus discret que le repos.
    #[test]
    fn hovered_edge_is_never_fainter() {
        for p in CALQUES {
            let t = p.tokens();
            let look = t.choice_look().unwrap();
            let bg = t.colors.bg2;
            let at = |hot| contrast_ratio(over(t.choice_edge(hot), over(look.off_fill, bg)), bg);
            assert!(at(true) >= at(false), "{}", p.key());
        }
    }

    /// Dans le gris relevé : au repos et au survol, tant que ce gris tient (Onyx).
    #[test]
    fn edge_keeps_the_measured_grey_where_it_holds() {
        let t = Preset::Onyx.tokens();
        assert_eq!(t.choice_edge(false), Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 163));
        assert_eq!(t.choice_edge(true), Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 204));
    }
}
