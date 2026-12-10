//! Priorité des fils audio : inscription à MMCSS (« Pro Audio »).
//!
//! Les rappels des flux (capture, lecture, son d'un partage) tournent sur des
//! fils que `cpal` crée à priorité normale : quand un jeu occupe tous les
//! cœurs, ils sont servis en retard et le son craque. L'inscription à MMCSS
//! (le service multimédia de Windows) leur donne la priorité d'un fil audio
//! temps réel sans toucher au reste du processus.
//!
//! Si MMCSS refuse, repli sur `THREAD_PRIORITY_HIGHEST` au plus (jamais
//! `TIME_CRITICAL` : les rappels font la DSP, Opus et le mixage). L'échec est
//! dit une seule fois dans le journal du partage.
//!
//! À appeler une fois par fil, au premier rappel : jamais sur le fil de
//! contrôle. L'inscription est rendue (`AvRevertMmThreadCharacteristics`) par
//! une garde rangée dans le fil, à sa destruction.

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};

/// Ce que l'appel a obtenu pour le fil courant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Niveau {
    /// Inscrit à MMCSS, priorité haute.
    Mmcss,
    /// MMCSS refusé : priorité du fil relevée d'un cran (`HIGHEST`).
    Repli,
    /// Rien n'a pu être relevé (ou plateforme sans MMCSS).
    Aucun,
}

/// Échec déjà journalisé : une ligne par session, pas une par flux ouvert.
#[cfg(windows)]
static DIT: AtomicBool = AtomicBool::new(false);

/// Journalise `niveau` s'il est dégradé, la première fois seulement.
#[cfg(windows)]
fn dire_une_fois(niveau: Niveau) {
    if niveau != Niveau::Mmcss && !DIT.swap(true, Ordering::Relaxed) {
        let texte = if niveau == Niveau::Repli { "MMCSS refusé, priorité du fil relevée d'un cran" } else { "MMCSS refusé, priorité du fil inchangée" };
        crate::sharelog::line(format_args!("son : {texte}"));
    }
}

/// Inscription MMCSS du fil courant, rendue quand le fil se termine.
#[cfg(windows)]
struct Inscription(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for Inscription {
    fn drop(&mut self) {
        // SAFETY: handle rendu par `AvSetMmThreadCharacteristicsW` pour ce fil,
        // rendu une seule fois ici ; un refus n'a pas de suite.
        let _ = unsafe { windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(self.0) };
    }
}

#[cfg(windows)]
thread_local! {
    static INSCRIPTION: std::cell::RefCell<Option<Inscription>> = const { std::cell::RefCell::new(None) };
}

/// Inscrit le fil courant à MMCSS « Pro Audio ».
#[cfg(windows)]
pub fn elever_fil_audio() -> Niveau {
    use windows::core::w;
    use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, GetCurrentThread, SetThreadPriority, AVRT_PRIORITY_HIGH, THREAD_PRIORITY_HIGHEST};
    let mut index = 0u32;
    // SAFETY: le nom est une chaîne large terminée par zéro qui vit pendant
    // l'appel ; `index` est une variable locale valide pour l'écriture. Le
    // handle rendu est gardé dans le fil et rendu à sa destruction.
    let niveau = match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index) } {
        Ok(h) => {
            // SAFETY: handle que MMCSS vient de rendre pour ce fil. Un refus
            // laisse la priorité normale de la tâche « Pro Audio » : déjà
            // celle d'un fil audio.
            let _ = unsafe { AvSetMmThreadPriority(h, AVRT_PRIORITY_HIGH) };
            // Un fil déjà inscrit garde sa première inscription : la seconde est rendue tout de suite.
            if INSCRIPTION.with(|i| i.borrow().is_some()) {
                drop(Inscription(h));
            } else {
                INSCRIPTION.with(|i| *i.borrow_mut() = Some(Inscription(h)));
            }
            Niveau::Mmcss
        }
        Err(_) => {
            // SAFETY: pseudo-handle du fil courant, toujours valide.
            if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) }.is_ok() { Niveau::Repli } else { Niveau::Aucun }
        }
    };
    dire_une_fois(niveau);
    niveau
}

#[cfg(not(windows))]
pub fn elever_fil_audio() -> Niveau {
    Niveau::Aucun
}

/// Garde « une fois par fil » d'un rappel : élève au premier appel seulement.
/// Une fermeture refaite à chaque réouverture du flux en reprend une neuve,
/// ce qui couvre le nouveau fil de `cpal`.
#[derive(Default)]
pub struct UneFois(bool);

impl UneFois {
    /// Élève le fil courant la première fois ; rien ensuite (un booléen lu).
    pub fn elever(&mut self) {
        if !self.0 {
            self.0 = true;
            elever_fil_audio();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sur un fil à part (la priorité ne doit pas rester sur le fil du test),
    /// l'inscription ne plante pas et se répète sans effet de bord.
    #[test]
    fn le_fil_est_eleve_sans_planter() {
        std::thread::spawn(|| {
            let a = elever_fil_audio();
            let b = elever_fil_audio();
            if cfg!(windows) {
                assert_ne!(a, Niveau::Aucun, "ni MMCSS ni repli");
                assert_ne!(b, Niveau::Aucun);
            }
        })
        .join()
        .expect("le fil n'a pas paniqué");
    }

    #[test]
    fn la_garde_n_eleve_qu_une_fois_par_fermeture() {
        let mut g = UneFois::default();
        assert!(!g.0);
        g.elever();
        assert!(g.0);
        // Une fermeture refaite repart de zéro.
        assert!(!UneFois::default().0);
    }
}
