//! Sélecteur rapide (Ctrl+K) : mesures et encres relevées sur le client, dans les préréglages
//! calqués (Sombre, Cendre, Onyx, Clair). Même règle que `salon.rs` : chaque valeur propre au
//! calque passe par ici, en petite fonction pure essayée ; les autres préréglages gardent leur
//! rendu d'avant. Les géométries valent pour les quatre calqués ; le voile et le fond de la
//! ligne choisie, pour Onyx seulement. Les encres ne descendent jamais sous 4,5:1.

use super::commun::client_grey;
use super::shell::lerp_color;
use super::{over, Elevation, Preset, Tokens, MIN_TEXT};
use eframe::egui::{Color32, CornerRadius, Margin, Shadow};

/// Hauteur de la liste des résultats (valeur relevée sur le client).
const LIST_HEIGHT: f32 = 236.0;
/// Largeur du contenu du cadre (valeur relevée sur le client).
const CONTENT_WIDTH: f32 = 638.67;
/// Part de l'encre `muted` du contexte d'une ligne au repos (valeur relevée sur le client : opacité 0,6,
/// remontée jusqu'à tenir 4,5:1).
const CONTEXT_REST: f32 = 0.79;

/// Géométrie d'une ligne du sélecteur ; les abscisses sont comptées depuis le bord gauche de la ligne.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitcherRow {
    /// Hauteur d'une ligne.
    pub step: f32,
    /// Espace vertical entre deux lignes (`None` : celui d'egui).
    pub gap: Option<f32>,
    pub radius: CornerRadius,
    /// Début de la case de l'icône, sa largeur et le côté du dessin, centré dans la case.
    pub cell_left: f32,
    pub cell: f32,
    pub draw: f32,
    /// Début du nom.
    pub name_left: f32,
    /// Retrait du contexte (ou du nom) avant le bord droit.
    pub right_pad: f32,
    /// Le contexte est calé à droite de la ligne (sinon à la suite du nom).
    pub context_right: bool,
    /// Taille du texte du contexte à droite (14, valeur relevée sur le client).
    pub context_size: f32,
}

/// Champ de recherche : police, marges de côté, hauteur minimale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitcherField {
    pub font: f32,
    pub pad_x: i8,
    pub min_height: f32,
}

impl Tokens {
    /// Ligne du sélecteur : 34 jointives, rayon 3, case de 20 à 10 du bord, dessin de 16, nom à 35,
    /// contexte à droite à 10 du bord (client) ; ailleurs, la ligne d'avant.
    pub fn switcher_row(&self) -> SwitcherRow {
        if self.calque() {
            return SwitcherRow { step: 34.0, gap: Some(0.0), radius: CornerRadius::same(3), cell_left: 10.0, cell: 20.0, draw: 16.0, name_left: 35.0, right_pad: 10.0, context_right: true, context_size: 14.0 };
        }
        let side = Self::icon_side(self.typography.body);
        SwitcherRow {
            step: self.spacing.channel_row + self.spacing.item_y,
            gap: None,
            radius: self.r_row(),
            cell_left: self.spacing.item_x,
            cell: side,
            draw: side,
            name_left: self.spacing.item_x + side + self.spacing.item_x,
            right_pad: self.spacing.item_x,
            context_right: false,
            context_size: (self.typography.body - 2.0).max(1.0),
        }
    }

    /// Hauteur imposée de la liste : 236 même courte (client) ; `None` ailleurs (neuf lignes au plus, resserrée).
    pub fn switcher_list_height(&self) -> Option<f32> {
        self.calque().then_some(LIST_HEIGHT)
    }

    /// Marges du cadre : 20 en haut et sur les côtés, 16 en bas (client) ; ailleurs, celles d'un toast.
    pub fn switcher_margin(&self) -> Margin {
        if self.calque() { Margin { left: 20, right: 20, top: 20, bottom: 16 } } else { self.toast_margin() }
    }

    /// Largeur du contenu dans une fenêtre de `screen` de large : 638,67 (client) ; ailleurs, une fois et demie une carte.
    pub fn switcher_width(&self, screen: f32) -> f32 {
        let most = if self.calque() { CONTENT_WIDTH } else { self.layout.card_width * 1.5 };
        (screen - 2.0 * self.spacing.card_pad).clamp(1.0, most)
    }

    /// Champ de recherche : texte de 20, marges de 12 de côté, 70 de haut (client) ; `None` ailleurs.
    pub fn switcher_field(&self) -> Option<SwitcherField> {
        self.calque().then_some(SwitcherField { font: 20.0, pad_x: 12, min_height: 70.0 })
    }

    /// Espace du champ à la liste : 16 (client) ; ailleurs, `item_y`.
    pub fn switcher_field_gap(&self) -> f32 {
        if self.calque() { 16.0 } else { self.spacing.item_y }
    }

    /// Espace de la liste à l'astuce : 21,33 (client) ; ailleurs, `item_y`.
    pub fn switcher_tip_gap(&self) -> f32 {
        if self.calque() { 21.33 } else { self.spacing.item_y }
    }

    /// Voile derrière le sélecteur (et la palette de commandes) : noir à 72 % dans Onyx (valeur relevée sur le
    /// client) ; ailleurs, le jeton `scrim` à moitié, comme avant.
    pub fn switcher_scrim(&self) -> Color32 {
        if self.base == Preset::Onyx { Color32::from_black_alpha(184) } else { self.colors.scrim.linear_multiply(0.5) }
    }

    /// Ombre du cadre : celle d'un menu du client (12 / 24) dans les calqués ; ailleurs, celle d'une fenêtre.
    pub fn switcher_shadow(&self) -> Shadow {
        self.shadow(if self.calque() { Elevation::Menu } else { Elevation::Window })
    }

    /// Fond de la ligne choisie : gris du client à 24 % dans Onyx ; ailleurs, `selected`.
    pub fn switcher_selected_fill(&self) -> Color32 {
        if self.base == Preset::Onyx { client_grey(61) } else { self.colors.selected }
    }

    /// Fond sur lequel se lit une ligne : choisie, survolée ou au repos.
    fn switcher_ground(&self, selected: bool, hovered: bool) -> Color32 {
        let window = self.window_fill();
        if selected {
            over(self.switcher_selected_fill(), window)
        } else if hovered {
            over(self.colors.row_hover, window)
        } else {
            window
        }
    }

    /// Encre de l'icône : `muted`, choisie ou non (client), remontée si le fond de la ligne la rend illisible ;
    /// ailleurs, `text_strong` sur la ligne choisie et `faint` sinon.
    pub fn switcher_icon_ink(&self, selected: bool, hovered: bool) -> Color32 {
        if self.calque() {
            self.reach(self.colors.muted, &[self.switcher_ground(selected, hovered)], MIN_TEXT)
        } else if selected {
            self.colors.text_strong
        } else {
            self.colors.faint
        }
    }

    /// Encre du nom : `muted` (client), `text_strong` pour une conversation non lue ; ailleurs, `text_strong`
    /// sur la ligne choisie et `text` sinon.
    pub fn switcher_name_ink(&self, selected: bool, hovered: bool, unread: bool) -> Color32 {
        if self.calque() {
            if unread { self.colors.text_strong } else { self.reach(self.colors.muted, &[self.switcher_ground(selected, hovered)], MIN_TEXT) }
        } else if selected {
            self.colors.text_strong
        } else {
            self.colors.text
        }
    }

    /// Encre du contexte : `muted` à 79 % au repos, plein sur une ligne survolée ou choisie, jamais sous 4,5:1
    /// (le client l'écrit à 60 %, qui n'y tient pas) ; ailleurs, `faint`.
    pub fn switcher_context_ink(&self, selected: bool, hovered: bool) -> Color32 {
        if !self.calque() {
            return self.colors.faint;
        }
        let ground = self.switcher_ground(selected, hovered);
        let want = if selected || hovered { self.colors.muted } else { lerp_color(ground, self.colors.muted, CONTEXT_REST) };
        self.reach(want, &[ground], MIN_TEXT)
    }

    /// Encre de l'astuce sous la liste : `muted` (client) ; ailleurs, `faint`.
    pub fn switcher_tip_ink(&self) -> Color32 {
        if self.calque() { self.colors.muted } else { self.colors.faint }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{contrast_ratio, Preset};

    const CALQUES: [Preset; 4] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair];
    const AUTRES: [Preset; 5] = [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];

    #[test]
    fn rows_follow_the_client_in_the_calques() {
        for p in CALQUES {
            let r = p.tokens().switcher_row();
            assert_eq!((r.step, r.gap, r.radius), (34.0, Some(0.0), CornerRadius::same(3)), "{p:?}");
            assert_eq!((r.cell_left, r.cell, r.draw, r.name_left, r.right_pad), (10.0, 20.0, 16.0, 35.0, 10.0), "{p:?}");
            assert!(r.context_right);
            assert_eq!(r.context_size, 14.0, "{p:?}");
            // Le nom commence 5 après la case.
            assert_eq!(r.name_left, r.cell_left + r.cell + 5.0);
        }
    }

    #[test]
    fn other_presets_keep_their_old_rows() {
        for p in AUTRES {
            let t = p.tokens();
            let r = t.switcher_row();
            assert_eq!(r.step, t.spacing.channel_row + t.spacing.item_y, "{p:?}");
            assert_eq!(r.gap, None);
            assert_eq!(r.radius, t.r_row());
            assert_eq!(r.cell_left, t.spacing.item_x);
            assert_eq!(r.context_size, t.typography.body - 2.0, "{p:?}");
            assert!(!r.context_right);
            assert_eq!(t.switcher_list_height(), None);
            assert_eq!(t.switcher_field(), None);
            assert_eq!(t.switcher_margin(), t.toast_margin());
            assert_eq!(t.switcher_field_gap(), t.spacing.item_y);
            assert_eq!(t.switcher_tip_gap(), t.spacing.item_y);
            assert_eq!(t.switcher_scrim(), t.colors.scrim.linear_multiply(0.5));
            assert_eq!(t.switcher_shadow(), t.shadow(Elevation::Window));
            assert_eq!(t.switcher_selected_fill(), t.colors.selected);
            assert_eq!(t.switcher_icon_ink(true, false), t.colors.text_strong);
            assert_eq!(t.switcher_icon_ink(false, false), t.colors.faint);
            assert_eq!(t.switcher_name_ink(false, false, true), t.colors.text);
            assert_eq!(t.switcher_context_ink(false, false), t.colors.faint);
            assert_eq!(t.switcher_tip_ink(), t.colors.faint);
            assert_eq!(t.switcher_width(10_000.0), t.layout.card_width * 1.5);
        }
    }

    #[test]
    fn frame_measures_follow_the_client() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.switcher_list_height(), Some(236.0));
            assert_eq!(t.switcher_margin(), Margin { left: 20, right: 20, top: 20, bottom: 16 });
            assert_eq!(t.switcher_width(10_000.0), 638.67);
            assert_eq!(t.switcher_width(300.0), (300.0 - 2.0 * t.spacing.card_pad).max(1.0));
            assert_eq!(t.switcher_field(), Some(SwitcherField { font: 20.0, pad_x: 12, min_height: 70.0 }));
            assert_eq!(t.switcher_field_gap(), 16.0);
            assert_eq!(t.switcher_tip_gap(), 21.33);
            assert_eq!(t.switcher_tip_ink(), t.colors.muted);
        }
    }

    #[test]
    fn shadow_is_a_menu_shadow_in_the_calques_and_a_window_one_elsewhere() {
        for p in CALQUES {
            let t = p.tokens();
            assert_eq!(t.switcher_shadow(), t.shadow(Elevation::Menu), "{p:?}");
            assert_eq!(t.switcher_shadow().offset, [0, 12]);
            assert_eq!(t.switcher_shadow().blur, if t.is_light() { 36 } else { 24 });
        }
        for p in AUTRES {
            let t = p.tokens();
            assert_eq!(t.switcher_shadow(), t.shadow(Elevation::Window), "{p:?}");
        }
    }

    #[test]
    fn onyx_scrim_and_chosen_row_follow_the_client() {
        let o = Preset::Onyx.tokens();
        assert_eq!(o.switcher_scrim(), Color32::from_black_alpha(184));
        assert_eq!(o.switcher_selected_fill(), client_grey(61));
        for p in [Preset::Sombre, Preset::Cendre, Preset::Clair] {
            let t = p.tokens();
            assert_eq!(t.switcher_scrim(), t.colors.scrim.linear_multiply(0.5), "{p:?}");
            assert_eq!(t.switcher_selected_fill(), t.colors.selected, "{p:?}");
        }
    }

    #[test]
    fn inks_stay_readable_and_follow_the_client_in_onyx() {
        for p in CALQUES {
            let t = p.tokens();
            for (selected, hovered) in [(false, false), (false, true), (true, false)] {
                let ground = t.switcher_ground(selected, hovered);
                for (what, ink) in [("icône", t.switcher_icon_ink(selected, hovered)), ("nom", t.switcher_name_ink(selected, hovered, false)), ("nom non lu", t.switcher_name_ink(selected, hovered, true)), ("contexte", t.switcher_context_ink(selected, hovered))] {
                    let seen = contrast_ratio(ink, ground);
                    assert!(seen >= MIN_TEXT, "{p:?} {what} (choisie {selected}, survol {hovered}) à {seen:.2}:1");
                }
            }
        }
        let o = Preset::Onyx.tokens();
        assert_eq!(o.switcher_name_ink(false, false, false), o.colors.muted, "nom en muted");
        assert_eq!(o.switcher_name_ink(true, false, false), o.colors.muted, "même choisie");
        assert_eq!(o.switcher_name_ink(false, false, true), o.colors.text_strong, "non lu");
        assert_eq!(o.switcher_icon_ink(false, false), o.colors.muted);
        assert_eq!(o.switcher_context_ink(true, false), o.colors.muted, "plein sur la ligne choisie");
        assert_eq!(o.switcher_context_ink(false, true), o.colors.muted, "plein au survol");
        assert_ne!(o.switcher_context_ink(false, false), o.colors.muted, "estompé au repos");
    }
}
