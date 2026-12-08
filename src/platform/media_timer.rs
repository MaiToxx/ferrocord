//! Minuterie précise pour les boucles média.
//!
//! Windows arrondit toute attente chronométrée à son tick par défaut de
//! 15,6 ms : les paquets Opus de 20 ms prennent de la gigue. On demande donc
//! 1 ms, comme les navigateurs pendant un appel, seulement le temps d'une
//! boucle média (appel, partage). Windows 11 ignore aussi cette demande, et
//! peut ranger le processus sur les cœurs économes, quand toutes ses
//! fenêtres sont masquées (derrière un jeu) : tant qu'une boucle tourne, le
//! processus demande à sortir de cette économie d'énergie.
//!
//! Compté par référence : la résolution est montée à la première prise et
//! rendue à la dernière libération. Le comptage est séparé des appels système
//! (le trait [`Timer`]) pour être essayé sans toucher à Windows.
//!
//! État : la prise n'est pas encore branchée sur l'appel ni sur le partage,
//! faute de la mesure de gigue que la fiche du lot exige avant de la garder
//! (voir `docs/mesures.md`).
//!
// Adapté de Serein (crates/platform/src/media_timer.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use std::sync::Mutex;

/// Appels système derrière la résolution.
pub trait Timer {
    /// Monte la résolution à 1 ms ; faux si Windows refuse.
    fn raise(&self) -> bool;
    /// Rend la résolution (équilibre un `raise` réussi).
    fn lower(&self);
    /// Sort (`true`) ou rentre (`false`) dans l'économie d'énergie du processus.
    fn exempt(&self, on: bool);
}

#[derive(Default)]
struct Held {
    count: usize,
    /// La montée à 1 ms a réussi : elle doit être rendue.
    raised: bool,
}

/// Compteur de prises sur un [`Timer`].
pub struct Counted<T: Timer> {
    held: Mutex<Held>,
    timer: T,
}

impl<T: Timer> Counted<T> {
    pub const fn new(timer: T) -> Self {
        Counted { held: Mutex::new(Held { count: 0, raised: false }), timer }
    }

    /// Une prise de plus ; la première monte la résolution.
    pub fn acquire(&self) {
        let mut h = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if h.count == 0 {
            self.timer.exempt(true);
            h.raised = self.timer.raise();
        }
        h.count += 1;
    }

    /// Une prise de moins ; la dernière rend la résolution.
    pub fn release(&self) {
        let mut h = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if h.count == 0 {
            return;
        }
        h.count -= 1;
        if h.count == 0 {
            if std::mem::take(&mut h.raised) {
                self.timer.lower();
            }
            self.timer.exempt(false);
        }
    }

    /// Prises en cours.
    pub fn held(&self) -> usize {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).count
    }
}

/// Windows.
struct System;

#[cfg(windows)]
impl Timer for System {
    fn raise(&self) -> bool {
        // SAFETY: demande valable pour tout le processus, équilibrée par
        // `timeEndPeriod` dans `lower` quand elle a réussi (0 : réussi).
        unsafe { windows::Win32::Media::timeBeginPeriod(1) == 0 }
    }

    fn lower(&self) {
        // SAFETY: équilibre le `timeBeginPeriod(1)` réussi de `raise`.
        unsafe { windows::Win32::Media::timeEndPeriod(1) };
    }

    fn exempt(&self, on: bool) {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            PROCESS_POWER_THROTTLING_STATE,
        };
        // Un masque de contrôle nul rend les deux règles au système.
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION } else { 0 },
            StateMask: 0,
        };
        // SAFETY: le pseudo-descripteur ne se ferme pas ; la structure vit
        // pendant l'appel et sa taille est exacte. Un Windows plus ancien
        // refuse les drapeaux inconnus : le comportement par défaut reste.
        let _ = unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) };
    }
}

#[cfg(not(windows))]
impl Timer for System {
    fn raise(&self) -> bool {
        false
    }

    fn lower(&self) {}

    fn exempt(&self, _: bool) {}
}

static GLOBAL: Counted<System> = Counted::new(System);

/// Tenue par une boucle média (appel, partage) ; rendue au `drop`.
pub struct Resolution(());

impl Resolution {
    pub fn acquire() -> Self {
        GLOBAL.acquire();
        Resolution(())
    }
}

impl Drop for Resolution {
    fn drop(&mut self) {
        GLOBAL.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Double : note chaque appel système.
    #[derive(Default)]
    struct Log {
        calls: RefCell<Vec<&'static str>>,
        refuse: bool,
    }

    impl Timer for &Log {
        fn raise(&self) -> bool {
            self.calls.borrow_mut().push("raise");
            !self.refuse
        }

        fn lower(&self) {
            self.calls.borrow_mut().push("lower");
        }

        fn exempt(&self, on: bool) {
            self.calls.borrow_mut().push(if on { "exempt" } else { "restore" });
        }
    }

    // `Counted` exige un `Mutex`, donc `Sync` seulement pour la statique : l'essai reste sur un fil.
    fn counted(log: &Log) -> Counted<&Log> {
        Counted::new(log)
    }

    #[test]
    fn two_acquisitions_one_release_stay_held() {
        let log = Log::default();
        let c = counted(&log);
        c.acquire();
        c.acquire();
        c.release();
        assert_eq!(c.held(), 1);
        assert_eq!(*log.calls.borrow(), ["exempt", "raise"], "une seule montée pour deux prises, rien de rendu");
        c.release();
        assert_eq!(c.held(), 0);
        assert_eq!(*log.calls.borrow(), ["exempt", "raise", "lower", "restore"], "rendu à la dernière libération");
    }

    #[test]
    fn a_refused_raise_is_never_lowered() {
        let log = Log { refuse: true, ..Log::default() };
        let c = counted(&log);
        c.acquire();
        c.release();
        assert_eq!(*log.calls.borrow(), ["exempt", "raise", "restore"]);
    }

    #[test]
    fn extra_release_does_not_underflow() {
        let log = Log::default();
        let c = counted(&log);
        c.release();
        assert!(log.calls.borrow().is_empty(), "rien à rendre");
        c.acquire();
        assert_eq!(c.held(), 1);
    }
}
