//! Pastille du nombre de mentions sur le bouton de la barre des tâches (lot L118).
//!
//! Adapté de Serein (crates/platform/src/badge.rs), © 2026 Serein contributors,
//! MIT OR Apache-2.0, repris sous MIT : la séquence `ITaskbarList3::HrInit`
//! puis `SetOverlayIcon`, l'icône nulle pour un compte nul, l'icône détruite
//! juste après la pose (Windows en garde une copie). L'image 16 × 16, elle,
//! est dessinée par Ferrocord (`desk::icon::overlay_pixels`).
//!
//! Appelée seulement quand le compte affiché change, sur le fil de la fenêtre
//! (celui qui a initialisé COM). Un échec (Explorateur redémarré, barre
//! absente) est ignoré : la liste est abandonnée et refaite à la pose
//! suivante ; quand l'Explorateur refait le bouton (`TaskbarButtonCreated`),
//! [`take_recreated`] le dit à l'interface, qui repose la pastille.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Suivi du message `TaskbarButtonCreated`.
struct Watch {
    /// Numéro du message (0 : pas encore inscrit).
    message: AtomicU32,
    /// L'Explorateur a refait le bouton : la pastille est perdue.
    recreated: AtomicBool,
}

impl Watch {
    const fn new() -> Watch {
        Watch { message: AtomicU32::new(0), recreated: AtomicBool::new(false) }
    }

    fn note(&self, msg: u32) -> bool {
        let m = self.message.load(Ordering::Relaxed);
        let hit = m != 0 && msg == m;
        if hit {
            self.recreated.store(true, Ordering::Release);
        }
        hit
    }

    fn take(&self) -> bool {
        self.recreated.swap(false, Ordering::AcqRel)
    }
}

static WATCH: Watch = Watch::new();

/// Note `msg` si c'est `TaskbarButtonCreated` ; rend vrai dans ce cas.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn note_message(msg: u32) -> bool {
    WATCH.note(msg)
}

/// La pastille est à reposer (le bouton a été refait) ; lu une fois.
pub fn take_recreated() -> bool {
    WATCH.take()
}

/// Inscrit le message `TaskbarButtonCreated` auprès de Windows.
#[cfg(windows)]
pub fn register_message() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
    // SAFETY: chaîne constante terminée par zéro, que la fonction lit sans la garder.
    let id = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
    WATCH.message.store(id, Ordering::Relaxed);
}

/// Pose la pastille de `count` mentions (0 : aucune), de couleur `color`, avec
/// `label` pour les lecteurs d'écran. Sans effet hors Windows.
#[cfg(not(windows))]
pub fn set_overlay(_count: u32, _color: [u8; 3], _label: &str) {}

#[cfg(windows)]
pub fn set_overlay(count: u32, color: [u8; 3], label: &str) {
    imp::set(count, color, label);
}

#[cfg(windows)]
mod imp {
    use crate::desk::icon::{overlay_label, overlay_pixels, OVERLAY_SIDE};
    use std::cell::RefCell;
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR};

    /// Images d'icône gardées (étiquette, couleur, DIB), les plus récentes en dernier.
    const KEPT: usize = 10;
    /// Une image gardée : étiquette, couleur, DIB.
    type Kept = (&'static str, [u8; 3], Vec<u8>);

    thread_local! {
        /// La liste de la barre des tâches, créée une fois sur le fil de la fenêtre.
        static LIST: RefCell<Option<ITaskbarList3>> = const { RefCell::new(None) };
        static DIBS: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
    }

    fn dib_of(count: u32, color: [u8; 3]) -> Vec<u8> {
        let label = overlay_label(count);
        DIBS.with(|d| {
            let mut d = d.borrow_mut();
            if let Some(i) = d.iter().position(|(l, c, _)| *l == label && *c == color) {
                return d[i].2.clone();
            }
            let bytes = crate::platform::app_icon::dib(OVERLAY_SIDE, &overlay_pixels(count, color));
            if d.len() >= KEPT {
                d.remove(0);
            }
            d.push((label, color, bytes.clone()));
            bytes
        })
    }

    fn make_icon(count: u32, color: [u8; 3]) -> Option<HICON> {
        let bytes = dib_of(count, color);
        let side = OVERLAY_SIDE as i32;
        // SAFETY: `bytes` est une image d'icône entière (DIB), vivante pendant
        // l'appel, que la fonction lit sans la garder ; 0x00030000 est la
        // version attendue des icônes.
        unsafe { CreateIconFromResourceEx(&bytes, true, 0x0003_0000, side, side, LR_DEFAULTCOLOR) }.ok()
    }

    pub(super) fn set(count: u32, color: [u8; 3], label: &str) {
        let Some(hwnd) = crate::platform::caption::window() else { return };
        LIST.with(|cell| {
            let mut list = cell.borrow_mut();
            if list.is_none() {
                // SAFETY: appelé sur le fil de la fenêtre, où winit a initialisé COM
                // (OleInitialize) ; l'objet est gardé dans ce fil seulement. Un
                // échec (pas d'Explorateur) laisse la liste vide : nouvel essai à
                // la pose suivante.
                let made = unsafe { CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok();
                // SAFETY: l'objet vient d'être créé, aucun pointeur n'est passé.
                *list = made.filter(|l| unsafe { l.HrInit() }.is_ok());
            }
            let Some(l) = list.as_ref() else { return };
            // Compte nul : icône nulle, qui retire la pastille.
            let icon = if count == 0 { Some(HICON::default()) } else { make_icon(count, color) };
            let Some(icon) = icon else { return };
            let text = HSTRING::from(if count == 0 { "" } else { label });
            // SAFETY: `hwnd` est la fenêtre principale vivante (sinon l'appel échoue
            // sans effet), `icon` est valide ou nulle, `text` vit pendant l'appel.
            let posed = unsafe { l.SetOverlayIcon(hwnd, icon, &text) };
            if posed.is_err() {
                *list = None;
            }
            if !icon.is_invalid() {
                // SAFETY: l'icône nous appartient (créée ci-dessus) ; Windows en a gardé sa copie.
                unsafe {
                    let _ = DestroyIcon(icon);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le message n'est reconnu qu'une fois inscrit, et se lit une seule fois.
    #[test]
    fn the_recreated_button_is_noted_once() {
        // Un suivi à part : les statiques du processus servent aux images de l'interface.
        let w = Watch::new();
        // Jamais inscrit (0) tant que la fenêtre n'est pas doublée.
        assert!(!w.note(0x1234));
        assert!(!w.take());
        w.message.store(0xC123, Ordering::Relaxed);
        assert!(!w.note(0xC124));
        assert!(w.note(0xC123));
        assert!(w.take());
        assert!(!w.take());
    }
}
