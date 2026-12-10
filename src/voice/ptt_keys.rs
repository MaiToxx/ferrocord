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
        // Opérateurs du pavé numérique : retenus par leur code, egui les confond avec le bloc principal.
        "NumpadAdd" => 0x6B,
        "NumpadSubtract" => 0x6D,
        "NumpadDivide" => 0x6F,
        "NumpadDecimal" => 0x6E,
        // Touche de ponctuation dont le code a été relevé au choix (« Oem222 »).
        n if oem_code(n).is_some() => return oem_code(n),
        // Boutons de souris : milieu, premier et second bouton latéral.
        "Mouse3" => VK_MBUTTON,
        "Mouse4" => VK_XBUTTON1,
        "Mouse5" => VK_XBUTTON2,
        _ => return vk_of(name),
    })
}

/// Codes des touches de ponctuation (VK_OEM_*) : leur place change avec la
/// disposition du clavier.
pub fn is_oem_vk(vk: u32) -> bool {
    matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

/// Code d'un nom « Oem222 » (touche de ponctuation retenue par son code réel).
pub fn oem_code(name: &str) -> Option<u32> {
    name.strip_prefix("Oem").and_then(|n| n.parse::<u32>().ok()).filter(|v| is_oem_vk(*v))
}

/// Le code d'une touche de ponctuation nommée par egui (`Backtick`, `Quote`…)
/// est lu au moment du choix : egui donne le nom de la touche américaine
/// (² en AZERTY est « Backtick »), alors que le crochet reçoit le code de la
/// disposition en cours. Si la touche tenue n'a pas le code attendu d'après
/// le nom, rend le nom qui porte le code réel (« Oem222 ») ; sinon `None` :
/// le nom d'egui reste le bon.
pub fn oem_name(name: &str, is_down: impl Fn(u32) -> bool) -> Option<String> {
    const PUNCT: [&str; 18] = [
        "Backtick", "Quote", "Minus", "Plus", "Equals", "OpenBracket", "CloseBracket", "Backslash", "Semicolon", "Comma", "Period", "Slash", "Colon", "Pipe", "Questionmark", "Exclamationmark", "OpenCurlyBracket", "CloseCurlyBracket",
    ];
    if !PUNCT.contains(&name) {
        return None;
    }
    let expected = vk_of(name);
    let held: Vec<u32> = (0xBAu32..=0xE2).filter(|v| is_oem_vk(*v) && is_down(*v)).collect();
    if held.iter().any(|v| Some(*v) == expected) {
        return None;
    }
    held.first().map(|v| format!("Oem{v}"))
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

/// Comme `mods_ok`, mais les modificateurs ne sont lus (`mods`) que si la
/// cible en exige : aucune lecture de l'état asynchrone pour une touche seule.
pub fn mods_ok_lazy(t: &Target, mods: impl FnOnce() -> Mods) -> bool {
    !(t.ctrl || t.alt || t.shift) || mods_ok(t, mods())
}

/// Un bouton de souris tenu (`held` : déjà retenu comme enfoncé) : les
/// modificateurs ne sont exigés qu'au passage de relâché à enfoncé ; une fois
/// l'appui commencé, seul le relâchement du bouton y met fin.
pub fn mouse_step(t: &Target, held: bool, down: bool, mods: impl FnOnce() -> Mods) -> bool {
    down && (held || mods_ok_lazy(t, mods))
}

/// Cases du vocal dans [`Slots`] : appui-pour-parler (principal et second),
/// appui-pour-couper, voix prioritaire ; les suivantes sont les bascules.
pub const VOICE_SLOTS: usize = 4;

/// Bascules globales de l'interface : micro, casque, mode d'entrée, mode
/// streamer, tableau de sons.
pub const TOGGLE_SLOTS: usize = 5;

/// Toutes les cases du crochet : le vocal, puis les bascules.
pub const SLOTS: usize = VOICE_SLOTS + TOGGLE_SLOTS;

/// Les raccourcis du vocal, tenus : appui-pour-parler (principal et second),
/// appui-pour-couper, voix prioritaire.
pub type Targets = [Option<Target>; VOICE_SLOTS];

/// Les bascules globales de l'interface (lot L118) : « Couper le micro »,
/// « Couper le casque », mode d'entrée, mode streamer, tableau de sons, sur
/// une touche seule, une combinaison ou un bouton de souris.
pub type Toggles = [Option<Target>; TOGGLE_SLOTS];

/// Les cases du crochet : celles du vocal, puis les bascules.
pub type Slots = [Option<Target>; SLOTS];

/// Âge (ms) en dessous duquel un appui n'est jamais jugé périmé : Windows
/// appelle le crochet AVANT de mettre à jour l'état asynchrone de la touche,
/// qui paraît donc encore relâchée juste après l'enfoncement.
pub const MIN_PRESS_AGE_MS: u64 = 100;

/// Un appui retenu n'est plus vrai : la touche est relâchée d'après l'état
/// asynchrone alors que le relâchement n'est pas arrivé au crochet (fenêtre
/// élevée au premier plan, crochet sauté). `age_ms` : temps écoulé depuis
/// l'enfoncement vu par le crochet.
pub fn stale(pressed: bool, key_down: bool, age_ms: u64) -> bool {
    pressed && !key_down && age_ms >= MIN_PRESS_AGE_MS
}

pub fn target(k: &PttKey<'_>) -> Option<Target> {
    let (ctrl, alt, shift) = strip_own(k.key, k.ctrl, k.alt, k.shift);
    Some(Target { vk: vk_of_ptt(k.key)?, ctrl, alt, shift })
}

/// Ce que devient l'appui pour un événement du crochet : `Some(true)` la
/// touche choisie est enfoncée avec ses modificateurs, `Some(false)` elle
/// est relâchée, `None` rien ne change (autre touche, autre message). Les
/// modificateurs ne sont exigés (et lus, `mods`) qu'à l'enfoncement : la
/// répétition automatique d'une touche déjà enfoncée (`held`) reste un appui,
/// même si un modificateur a été lâché entre-temps.
pub fn filter(t: &Target, msg: u32, vk: u32, held: bool, mods: impl FnOnce() -> Mods) -> Option<bool> {
    if vk != t.vk {
        return None;
    }
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(held || mods_ok_lazy(t, mods)),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

/// Ce que devient une bascule globale pour un événement du crochet : le nouvel
/// état « tenu » (comme [`filter`]) et si un front d'appui est à signaler à
/// l'interface. Un front par appui : la répétition automatique tient `was` et
/// n'en donne aucun. Aucun front non plus si la fenêtre de Ferrocord a le
/// clavier (`focused`, lu seulement à l'enfoncement) : le raccourci local de
/// `keys.toml` fait déjà l'action ; l'état « tenu » est mis à jour malgré tout.
pub fn toggle_front(t: &Target, msg: u32, vk: u32, was: bool, focused: impl FnOnce() -> bool, mods: impl FnOnce() -> Mods) -> (Option<bool>, bool) {
    let state = filter(t, msg, vk, was, mods);
    let fire = state == Some(true) && !was && !focused();
    (state, fire)
}

/// La minuterie anti-blocage du crochet n'a de raison de tourner que si une
/// case est tenue : hors de là, le fil du crochet dort sans se réveiller.
pub fn watchdog_needed(pressed: impl IntoIterator<Item = bool>) -> bool {
    pressed.into_iter().any(|p| p)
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
        assert_eq!(filter(&t, WM_KEYDOWN, 0x41, false, never), None);
        assert_eq!(filter(&t, WM_KEYUP, 0x41, false, never), None);
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, ctrl), Some(true));
        assert_eq!(filter(&t, WM_SYSKEYDOWN, 0x56, false, ctrl), Some(true));
        // Modificateur voulu absent : pas d'appui.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, Mods::default), Some(false));
        // Un modificateur en plus (courir, s'accroupir) ne gêne pas.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, || Mods { ctrl: true, shift: true, alt: false }), Some(true));
        // Relâchée : toujours la fin de l'appui.
        assert_eq!(filter(&t, WM_KEYUP, 0x56, false, never), Some(false));
        assert_eq!(filter(&t, WM_SYSKEYUP, 0x56, false, never), Some(false));
        assert_eq!(filter(&t, 0x0200, 0x56, false, never), None);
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
        assert_eq!(filter(&t, WM_KEYDOWN, 0xA0, false, || Mods { shift: true, ..Mods::default() }), Some(true));
        // Ctrl gauche + Alt : Ctrl retiré, Alt gardé.
        let t = target(&PttKey { key: "ControlLeft", ctrl: true, alt: true, shift: false }).unwrap();
        assert_eq!((t.ctrl, t.alt), (false, true));
    }

    #[test]
    fn held_extra_modifiers_do_not_refuse_the_press() {
        let t = Target { vk: 0x56, ctrl: false, alt: false, shift: false };
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, || Mods { shift: true, ..Mods::default() }), Some(true));
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, || Mods { ctrl: true, alt: true, shift: true }), Some(true));
    }

    #[test]
    fn stuck_press_is_released_only_when_the_key_is_really_up() {
        assert!(stale(true, false, 300));
        assert!(!stale(true, true, 300));
        assert!(!stale(false, false, 300));
        // Juste après l'enfoncement, l'état asynchrone n'est pas encore à jour.
        assert!(!stale(true, false, 0));
        assert!(!stale(true, false, MIN_PRESS_AGE_MS - 1));
        assert!(stale(true, false, MIN_PRESS_AGE_MS));
    }

    #[test]
    fn auto_repeat_keeps_the_press_when_a_modifier_is_let_go() {
        let t = Target { vk: 0x56, ctrl: true, alt: false, shift: false };
        let never = || -> Mods { panic!("modificateurs relus pendant l'appui") };
        // Ctrl+V tenu, Ctrl lâché, V répété : toujours un appui.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, true, never), Some(true));
        assert_eq!(filter(&t, WM_SYSKEYDOWN, 0x56, true, never), Some(true));
        // Pas encore enfoncée : le modificateur est exigé.
        assert_eq!(filter(&t, WM_KEYDOWN, 0x56, false, Mods::default), Some(false));
        // Le relâchement de la touche met fin à l'appui.
        assert_eq!(filter(&t, WM_KEYUP, 0x56, true, never), Some(false));
    }

    #[test]
    fn a_held_mouse_button_keeps_the_press_without_its_modifiers() {
        let t = Target { vk: 0x05, ctrl: false, alt: false, shift: true };
        let shift = || Mods { shift: true, ..Mods::default() };
        let never = || -> Mods { panic!("modificateurs relus pendant l'appui") };
        assert!(!mouse_step(&t, false, false, never));
        assert!(!mouse_step(&t, false, true, Mods::default));
        assert!(mouse_step(&t, false, true, shift));
        // Maj lâchée, bouton tenu : l'appui continue ; bouton lâché : fin.
        assert!(mouse_step(&t, true, true, never));
        assert!(!mouse_step(&t, true, false, never));
        // Sans modificateur voulu, l'état des modificateurs n'est pas lu.
        let free = Target { shift: false, ..t };
        assert!(mouse_step(&free, false, true, never));
    }

    #[test]
    fn a_punctuation_key_keeps_the_virtual_code_of_the_layout() {
        // ² en AZERTY : egui dit « Backtick » (0xC0 en américain), la touche tenue est 0xDE.
        assert_eq!(oem_name("Backtick", |v| v == 0xDE).as_deref(), Some("Oem222"));
        assert_eq!(vk_of_ptt("Oem222"), Some(0xDE));
        // Disposition américaine : le code attendu est tenu, le nom reste.
        assert_eq!(oem_name("Backtick", |v| v == 0xC0), None);
        // Rien de tenu (relâchée avant la lecture) : le nom reste.
        assert_eq!(oem_name("Backtick", |_| false), None);
        // Une touche qui n'est pas de la ponctuation n'est jamais réécrite.
        assert_eq!(oem_name("V", |_| true), None);
        assert_eq!(oem_name("Copy", |_| true), None);
        assert_eq!(vk_of_ptt("Oem65"), None);
        assert_eq!(vk_of_ptt("Oem9999"), None);
    }

    fn toggle_m() -> Target {
        Target { vk: 0x4D, ctrl: false, alt: false, shift: false }
    }

    /// Rejoue une suite (message, code) sur une bascule et rend le nombre de fronts.
    fn replay(t: &Target, events: &[(u32, u32)], focused: bool) -> u32 {
        let (mut was, mut fronts) = (false, 0);
        for &(msg, vk) in events {
            let (state, fire) = toggle_front(t, msg, vk, was, || focused, Mods::default);
            if let Some(p) = state {
                was = p;
            }
            fronts += u32::from(fire);
        }
        fronts
    }

    #[test]
    fn a_held_toggle_key_with_repeats_gives_one_front() {
        let t = toggle_m();
        let held = [(WM_KEYDOWN, 0x4D), (WM_KEYDOWN, 0x4D), (WM_KEYDOWN, 0x4D), (WM_KEYDOWN, 0x4D)];
        assert_eq!(replay(&t, &held, false), 1);
        // Une autre touche entre-temps ne change rien.
        assert_eq!(replay(&t, &[(WM_KEYDOWN, 0x4D), (WM_KEYDOWN, 0x41), (WM_KEYUP, 0x41), (WM_KEYDOWN, 0x4D)], false), 1);
    }

    #[test]
    fn releasing_then_pressing_again_gives_a_second_front() {
        let t = toggle_m();
        let ev = [(WM_KEYDOWN, 0x4D), (WM_KEYDOWN, 0x4D), (WM_KEYUP, 0x4D), (WM_KEYDOWN, 0x4D)];
        assert_eq!(replay(&t, &ev, false), 2);
    }

    #[test]
    fn no_front_with_the_window_in_front_but_the_key_is_still_tracked() {
        let t = toggle_m();
        assert_eq!(replay(&t, &[(WM_KEYDOWN, 0x4D), (WM_KEYUP, 0x4D), (WM_KEYDOWN, 0x4D)], true), 0);
        // L'état « tenu » est mis à jour : la répétition ne devient pas un front en perdant le focus.
        let (state, fire) = toggle_front(&t, WM_KEYDOWN, 0x4D, false, || true, Mods::default);
        assert_eq!((state, fire), (Some(true), false));
        let (state, fire) = toggle_front(&t, WM_KEYDOWN, 0x4D, true, || false, Mods::default);
        assert_eq!((state, fire), (Some(true), false));
        // Le premier plan n'est lu qu'à l'enfoncement.
        let never = || -> bool { panic!("premier plan lu hors enfoncement") };
        assert_eq!(toggle_front(&t, WM_KEYUP, 0x4D, true, never, Mods::default), (Some(false), false));
        assert_eq!(toggle_front(&t, WM_KEYDOWN, 0x4D, true, never, Mods::default), (Some(true), false));
        assert_eq!(toggle_front(&t, WM_KEYDOWN, 0x41, false, never, Mods::default), (None, false));
    }

    #[test]
    fn the_watchdog_runs_only_while_a_slot_is_held() {
        assert!(!watchdog_needed([false; 5]));
        assert!(!watchdog_needed(std::iter::empty()));
        assert!(watchdog_needed([false, false, false, true, false]));
        assert!(watchdog_needed([true; 5]));
    }

    /// Mesure du lot (sans fenêtre) : cycles du fil par frappe pour les cinq cases remplies, sur
    /// 10 000 frappes simulées (appui puis relâchement, surtout d'autres touches). « Avant » :
    /// le filtre seul sur les cinq cases (ce que faisait le rappel) ; « après » : le filtre
    /// pour les trois cases du vocal et `toggle_front` pour les deux bascules. À la main :
    /// `cargo test --lib ptt_keys::tests::measure_cycles_per_keystroke -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn measure_cycles_per_keystroke() {
        use std::hint::black_box;
        let slots: Vec<Target> = [0x56, 0x42, 0x4E, 0x4D, 0x4C].into_iter().map(|vk| Target { vk, ctrl: false, alt: false, shift: false }).collect();
        // Frappes : 26 lettres, appui puis relâchement ; de temps en temps une des touches choisies.
        let events: Vec<(u32, u32)> = (0..10_000u32).map(|i| (if i % 2 == 0 { WM_KEYDOWN } else { WM_KEYUP }, 0x41 + (i / 2) % 26)).collect();
        let pass = |after: bool| {
            let mut held = [false; 5];
            let mut sink = 0u32;
            for &(msg, vk) in &events {
                for (i, t) in slots.iter().enumerate() {
                    let (state, fire) = if after && i >= VOICE_SLOTS { toggle_front(t, msg, vk, held[i], || false, Mods::default) } else { (filter(t, msg, vk, held[i], Mods::default), false) };
                    if let Some(p) = state {
                        held[i] = p;
                    }
                    sink += u32::from(fire);
                }
            }
            black_box(sink);
        };
        let best = |after: bool| (0..15).map(|_| {
            let c0 = crate::voice::sante::cycles();
            pass(black_box(after));
            crate::voice::sante::cycles() - c0
        }).min().unwrap_or(0);
        let (avant, apres) = (best(false), best(true));
        println!("5 cases, 10 000 frappes : avant {} cycles par frappe, apres {} cycles par frappe", avant / 10_000, apres / 10_000);
    }
}
