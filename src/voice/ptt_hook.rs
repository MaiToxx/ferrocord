//! Appui-pour-parler global : crochet clavier bas niveau de Windows
//! (`WH_KEYBOARD_LL`), pour que la touche marche quand la fenêtre n'a pas le
//! focus, et lecture de l'état asynchrone des boutons de souris (aucun
//! crochet de souris : un seul `GetAsyncKeyState` par passe de capture).
//! Seul fichier `unsafe` du vocal : l'API Win32 l'exige, et aucune crate déjà
//! présente ne l'enveloppe.
//!
//! Posé seulement pendant un appel en appui-pour-parler (l'orchestrateur
//! tient le [`Hook`] et le lâche à la fin), sur un fil à lui qui fait tourner
//! la boucle de messages exigée par Windows. Le crochet ne regarde que les
//! touches choisies (`ptt_keys::filter`) : aucune autre frappe n'est lue ni
//! retenue, et toutes sont transmises telles quelles au reste du système.
//! Une minuterie du même fil relâche un appui dont le relâchement a échappé
//! au crochet (fenêtre élevée au premier plan).
#![cfg_attr(not(windows), allow(dead_code))]

use super::ptt_keys::{Target, Targets};
use std::sync::atomic::{AtomicBool, Ordering};

/// Touches choisies enfoncées (une case par raccourci ; lu par le fil de capture de l'appel).
static PRESSED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Une touche ou un bouton de l'appui-pour-parler est tenu, où que soit le focus.
pub fn pressed() -> bool {
    PRESSED.iter().any(|p| p.load(Ordering::Relaxed)) || imp::mouse_pressed()
}

/// Cible empaquetée dans un entier atomique (le rappel ne peut rien
/// capturer) : code en bas, modificateurs en bits 32 à 34, bit 35 = actif.
const ACTIVE: u64 = 1 << 35;

fn pack(t: &Target) -> u64 {
    u64::from(t.vk) | (u64::from(t.ctrl) << 32) | (u64::from(t.alt) << 33) | (u64::from(t.shift) << 34) | ACTIVE
}

fn unpack(v: u64) -> Option<Target> {
    (v & ACTIVE != 0).then_some(Target { vk: v as u32, ctrl: v & (1 << 32) != 0, alt: v & (1 << 33) != 0, shift: v & (1 << 34) != 0 })
}

fn pack_opt(t: &Option<Target>) -> u64 {
    t.as_ref().map_or(0, pack)
}

#[cfg(windows)]
mod imp {
    use super::super::ptt_keys::{filter, mods_ok, stale, Mods, Targets};
    use super::{pack_opt, unpack, PRESSED};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT, WM_TIMER,
    };

    /// Touches surveillées par le crochet, lues par le rappel.
    static TARGETS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
    /// Boutons de souris surveillés, lus par la capture.
    static MOUSE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
    /// Délai de la minuterie anti-blocage (ms).
    const WATCHDOG_MS: u32 = 250;

    fn down(vk: u16) -> bool {
        // SAFETY: GetAsyncKeyState ne prend qu'un entier et ne touche à
        // aucune mémoire de l'appelant.
        (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16) & 0x8000 != 0
    }

    fn mods() -> Mods {
        Mods { ctrl: down(VK_CONTROL.0), alt: down(VK_MENU.0), shift: down(VK_SHIFT.0) }
    }

    /// Un bouton de souris choisi est tenu (modificateurs voulus compris).
    pub fn mouse_pressed() -> bool {
        MOUSE.iter().any(|m| unpack(m.load(Ordering::Relaxed)).is_some_and(|t| down(t.vk as u16) && mods_ok(&t, mods())))
    }

    /// Boutons de souris à surveiller (le reste des cases est vidé).
    pub fn set_mouse(t: &Targets) {
        for (slot, t) in MOUSE.iter().zip(t) {
            slot.store(pack_opt(t), Ordering::Relaxed);
        }
    }

    /// Le premier chiffre du pavé numérique tenu, s'il y en a un (0 à 9) :
    /// egui donne le même nom à ce pavé et à la rangée du haut.
    pub fn numpad_down() -> Option<u8> {
        (0u8..=9).find(|n| down(0x60 + u16::from(*n)))
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: pour WH_KEYBOARD_LL et HC_ACTION, Windows garantit que
            // `lparam` pointe un KBDLLHOOKSTRUCT valide le temps de l'appel ;
            // on n'en lit qu'un champ, sans le garder.
            let vk = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode };
            for (slot, pressed) in TARGETS.iter().zip(&PRESSED) {
                if let Some(t) = unpack(slot.load(Ordering::Relaxed))
                    && let Some(p) = filter(&t, wparam.0 as u32, vk, mods)
                {
                    pressed.store(p, Ordering::Relaxed);
                }
            }
        }
        // SAFETY: les paramètres reçus sont transmis tels quels au crochet
        // suivant, comme l'exige Windows ; la frappe n'est jamais retenue.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// Relâche un appui que l'état asynchrone dit fini.
    fn release_stale() {
        for (slot, pressed) in TARGETS.iter().zip(&PRESSED) {
            if let Some(t) = unpack(slot.load(Ordering::Relaxed))
                && stale(pressed.load(Ordering::Relaxed), down(t.vk as u16))
            {
                pressed.store(false, Ordering::Relaxed);
            }
        }
    }

    pub struct Hook {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    impl Hook {
        pub fn start(targets: Targets) -> Option<Hook> {
            for (slot, t) in TARGETS.iter().zip(&targets) {
                slot.store(pack_opt(t), Ordering::Relaxed);
            }
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("ferrocord-appui".into())
                .spawn(move || {
                    // SAFETY: appels Win32 sans pointeur gardé : le module de
                    // l'exécutable (jamais libéré), le rappel `hook_proc`
                    // (fonction statique) ; le crochet est retiré sur ce même
                    // fil avant sa fin.
                    let hook = unsafe {
                        let module = GetModuleHandleW(None).ok();
                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), module.map(|m| HINSTANCE(m.0)), 0)
                    };
                    let Ok(hook) = hook else {
                        let _ = tx.send(None);
                        return;
                    };
                    let mut msg = MSG::default();
                    // SAFETY: `msg` est une variable locale valide ; l'appel
                    // crée la file de messages du fil (pour WM_QUIT).
                    let id = unsafe {
                        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                        GetCurrentThreadId()
                    };
                    let _ = tx.send(Some(id));
                    // SAFETY: minuterie du fil (sans fenêtre ni rappel) : ses
                    // WM_TIMER arrivent dans la boucle ci-dessous ; boucle de
                    // messages exigée par les crochets bas niveau, `msg`
                    // reste une variable locale valide.
                    unsafe {
                        let timer = SetTimer(None, 0, WATCHDOG_MS, None);
                        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                            if msg.message == WM_TIMER {
                                release_stale();
                            }
                        }
                        if timer != 0 {
                            let _ = KillTimer(None, timer);
                        }
                        let _ = UnhookWindowsHookEx(hook);
                    }
                })
                .ok()?;
            match rx.recv() {
                Ok(Some(thread_id)) => Some(Hook { thread_id, thread: Some(thread) }),
                _ => {
                    let _ = thread.join();
                    for t in &TARGETS {
                        t.store(0, Ordering::Relaxed);
                    }
                    None
                }
            }
        }
    }

    impl Drop for Hook {
        fn drop(&mut self) {
            for t in &TARGETS {
                t.store(0, Ordering::Relaxed);
            }
            // SAFETY: simple envoi d'un message au fil du crochet, identifié
            // par son numéro ; aucun pointeur.
            let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok();
            if posted && let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            for p in &PRESSED {
                p.store(false, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::super::ptt_keys::Targets;

    pub struct Hook;

    impl Hook {
        pub fn start(_targets: Targets) -> Option<Hook> {
            None
        }
    }

    pub fn mouse_pressed() -> bool {
        false
    }

    pub fn set_mouse(_t: &Targets) {}

    pub fn numpad_down() -> Option<u8> {
        None
    }
}

pub use imp::{numpad_down, Hook};


/// Cibles au clavier seulement (le crochet) et aux boutons de souris seulement
/// (lus par état asynchrone, sans crochet).
fn split(want: Targets) -> (Targets, Targets) {
    let mut kb = want;
    let mut mouse = want;
    for i in 0..2 {
        if want[i].is_some_and(|t| super::ptt_keys::is_mouse(t.vk)) {
            kb[i] = None;
        } else {
            mouse[i] = None;
        }
    }
    (kb, mouse)
}

/// Le crochet voulu : posé, remplacé ou retiré (jamais posé pour des boutons
/// de souris seuls). Un échec de pose est retenu avec ses touches : pas de
/// nouvel essai à chaque image.
pub(super) fn sync(hook: &mut Option<(Targets, Option<Hook>)>, want: Targets) {
    let (kb, mouse) = split(want);
    imp::set_mouse(&mouse);
    if hook.as_ref().map_or([None, None], |h| h.0) == kb {
        return;
    }
    *hook = None;
    if kb.iter().any(Option::is_some) {
        *hook = Some((kb, Hook::start(kb)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_survive_packing() {
        let t = Target { vk: 0xA0, ctrl: true, alt: false, shift: true };
        assert_eq!(unpack(pack(&t)), Some(t));
        assert_eq!(unpack(pack_opt(&None)), None);
        // Un code de zéro n'est pas confondu avec « pas de cible ».
        assert!(unpack(pack(&Target { vk: 0, ctrl: false, alt: false, shift: false })).is_some());
    }

    #[test]
    fn mouse_targets_never_get_a_keyboard_hook() {
        let key = Some(Target { vk: 0x56, ctrl: false, alt: false, shift: false });
        let mouse = Some(Target { vk: 0x05, ctrl: false, alt: false, shift: false });
        assert_eq!(split([key, mouse]), ([key, None], [None, mouse]));
        let mut h = None;
        sync(&mut h, [mouse, None]);
        assert!(h.is_none());
    }
}
