//! Partie pure de l'appui-pour-parler global : touche choisie (nom de
//! touche d'egui) vers code de touche virtuelle de Windows, et tri des
//! événements du crochet clavier. Seule la touche choisie est regardée :
//! toute autre touche est ignorée sans rien en retenir.
// Hors Windows, pas de crochet clavier : seuls les tests s'en servent.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::state::voice_msg::PttKey;

/// Messages du crochet (WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP).
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;

/// Touche surveillée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub vk: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Modificateurs tenus au moment où la touche est enfoncée.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Code de touche virtuelle d'un nom de touche d'egui (`Key::name`). Les
/// signes de ponctuation suivent la disposition américaine (VK_OEM_*).
pub fn vk_of(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    if let [c] = b
        && (c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Some(u32::from(*c));
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    Some(match name {
        "Space" => 0x20,
        "Enter" => 0x0D,
        "Tab" => 0x09,
        "Backspace" => 0x08,
        "Escape" => 0x1B,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Left" => 0x25,
        "Up" => 0x26,
        "Right" => 0x27,
        "Down" => 0x28,
        "Semicolon" => 0xBA,
        "Plus" | "Equals" => 0xBB,
        "Comma" => 0xBC,
        "Minus" => 0xBD,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Backtick" => 0xC0,
        "OpenBracket" => 0xDB,
        "Backslash" => 0xDC,
        "CloseBracket" => 0xDD,
        "Quote" => 0xDE,
        _ => return None,
    })
}

/// Code de touche virtuelle d'une cible d'appui-pour-parler : `vk_of` plus
/// les touches que `vk_of` laisse de côté pour les raccourcis globaux
/// (Verr. Maj, modificateurs seuls, pavé numérique, boutons de souris).
pub fn vk_of_ptt(name: &str) -> Option<u32> {
    if let Some(n) = name.strip_prefix("Numpad").and_then(|n| n.parse::<u32>().ok())
        && n <= 9
    {
        return Some(0x60 + n);
    }
    Some(match name {
        "CapsLock" => 0x14,
        "Pause" => 0x13,
        "ScrollLock" => 0x91,
        "ShiftLeft" => 0xA0,
        "ShiftRight" => 0xA1,
        "ControlLeft" => 0xA2,
        "ControlRight" => 0xA3,
        "AltLeft" => 0xA4,
        "AltRight" => 0xA5,
        "IntlBackslash" => 0xE2,
        // Boutons de souris : milieu, premier et second bouton latéral.
        "Mouse3" => VK_MBUTTON,
        "Mouse4" => VK_XBUTTON1,
        "Mouse5" => VK_XBUTTON2,
        _ => return vk_of(name),
    })
}

pub const VK_MBUTTON: u32 = 0x04;
pub const VK_XBUTTON1: u32 = 0x05;
pub const VK_XBUTTON2: u32 = 0x06;

/// Le code est celui d'un bouton de souris (lu par l'état asynchrone, sans crochet).
pub fn is_mouse(vk: u32) -> bool {
    (VK_MBUTTON..=VK_XBUTTON2).contains(&vk)
}

/// Une touche de modification choisie comme cible ne se compare pas à
/// elle-même : (ctrl, alt, shift) sans le modificateur qu'elle est.
pub fn strip_own(name: &str, ctrl: bool, alt: bool, shift: bool) -> (bool, bool, bool) {
    match name {
        "ControlLeft" | "ControlRight" => (false, alt, shift),
        "AltLeft" | "AltRight" => (ctrl, false, shift),
        "ShiftLeft" | "ShiftRight" => (ctrl, alt, false),
        _ => (ctrl, alt, shift),
    }
}

/// Les modificateurs voulus sont tenus ; ceux en plus (courir, s'accroupir en
/// jeu) ne gênent pas.
pub fn mods_ok(t: &Target, m: Mods) -> bool {
    (!t.ctrl || m.ctrl) && (!t.alt || m.alt) && (!t.shift || m.shift)
}

/// Les deux raccourcis d'appui-pour-parler (principal et second).
pub type Targets = [Option<Target>; 2];

/// Un appui retenu n'est plus vrai : la touche est relâchée d'après l'état
/// asynchrone alors que le relâchement n'est pas arrivé au crochet (fenêtre
/// élevée au premier plan, crochet sauté).
pub fn stale(pressed: bool, key_down: bool) -> bool {
    pressed && !key_down
}

pub fn target(k: &PttKey<'_>) -> Option<Target> {
    let (ctrl, alt, shift) = strip_own(k.key, k.ctrl, k.alt, k.shift);
    Some(Target { vk: vk_of_ptt(k.key)?, ctrl, alt, shift })
}

/// Ce que devient l'appui pour un événement du crochet : `Some(true)` la
/// touche choisie est enfoncée avec ses modificateurs, `Some(false)` elle
/// est relâchée, `None` rien ne change (autre touche, autre message). Les
/// modificateurs ne sont lus (`mods`) que pour la touche choisie.
pub fn filter(t: &Target, msg: u32, vk: u32, mods: impl FnOnce() -> Mods) -> Option<bool> {
    if vk != t.vk {
        return None;
    }
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            Some(mods_ok(t, mods()))
        }
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> PttKey<'_> {
        PttKey { key: k, ctrl: false, alt: false, shift: false }
    }

    #[test]
    fn names_to_virtual_keys() {
        assert_eq!(vk_of("V"), Some(0x56));
        assert_eq!(vk_of("0"), Some(0x30));
        assert_eq!(vk_of("F1"), Some(0x70));
        assert_eq!(vk_of("F24"), Some(0x87));
        assert_eq!(vk_of("F25"), None);
        assert_eq!(vk_of("Backtick"), Some(0xC0));
        assert_eq!(vk_of("Down"), Some(0x28));
        assert_eq!(vk_of("v"), None);
        assert_eq!(vk_of("Copy"), None);
        assert_eq!(target(&key("Space")), Some(Target { vk: 0x20, ctrl: false, alt: false, shift: false }));
    }

    #[test]
    fn only_the_chosen_key_is_looked_at() {
        let t = Target { vk: 0x56, ctrl: true, alt: false, shift: false };
        let ctrl = || Mods { ctrl: true, ..Mods::default() };
        let never = || -> Mods { panic!("modificateurs lus pour une autre touche") };
        // Une autre touche : rien, et les modificateurs ne sont pas lus.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x41, never), None);
        assert_eq!(filter(&t, WM_KEYUP, 0x41, never), None);
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, ctrl), Some(true));
        assert_eq!(filter(&t, WM_SYSKEYDOWN, 0x56, ctrl), Some(true));
        // Modificateur voulu absent : pas d'appui.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, Mods::default), Some(false));
        // Un modificateur en plus (courir, s'accroupir) ne gêne pas.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, || Mods { ctrl: true, shift: true, alt: false }), Some(true));
        // Relâchée : toujours la fin de l'appui.
        assert_eq!(filter(&t, WM_KEYUP, 0x56, never), Some(false));
        assert_eq!(filter(&t, WM_SYSKEYUP, 0x56, never), Some(false));
        assert_eq!(filter(&t, 0x0200, 0x56, never), None);
    }

    #[test]
    fn ptt_table_covers_caps_modifiers_numpad_and_mouse() {
        assert_eq!(vk_of("CapsLock"), None);
        for (n, vk) in [("CapsLock", 0x14), ("Pause", 0x13), ("ControlLeft", 0xA2), ("ShiftRight", 0xA1), ("AltLeft", 0xA4), ("IntlBackslash", 0xE2), ("Numpad0", 0x60), ("Numpad9", 0x69), ("Mouse4", 0x05), ("Mouse5", 0x06), ("Mouse3", 0x04), ("V", 0x56)] {
            assert_eq!(vk_of_ptt(n), Some(vk), "{n}");
        }
        assert_eq!(vk_of_ptt("Numpad10"), None);
        assert_eq!(vk_of_ptt("Copy"), None);
        assert!(is_mouse(0x05) && !is_mouse(0x56));
    }

    #[test]
    fn modifier_target_is_registered_without_itself() {
        // Maj gauche choisie : egui la donne avec shift, la cible n'exige pas Maj.
        let t = target(&PttKey { key: "ShiftLeft", ctrl: false, alt: false, shift: true }).unwrap();
        assert_eq!(t, Target { vk: 0xA0, ctrl: false, alt: false, shift: false });
        // La répétition, Maj déjà tenue, reste un appui.
        assert_eq!(filter(&t, WM_KEYDOWN, 0xA0, || Mods { shift: true, ..Mods::default() }), Some(true));
        // Ctrl gauche + Alt : Ctrl retiré, Alt gardé.
        let t = target(&PttKey { key: "ControlLeft", ctrl: true, alt: true, shift: false }).unwrap();
        assert_eq!((t.ctrl, t.alt), (false, true));
    }

    #[test]
    fn held_extra_modifiers_do_not_refuse_the_press() {
        let t = Target { vk: 0x56, ctrl: false, alt: false, shift: false };
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, || Mods { shift: true, ..Mods::default() }), Some(true));
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, || Mods { ctrl: true, alt: true, shift: true }), Some(true));
    }

    #[test]
    fn stuck_press_is_released_only_when_the_key_is_really_up() {
        assert!(stale(true, false));
        assert!(!stale(true, true));
        assert!(!stale(false, false));
    }
}
