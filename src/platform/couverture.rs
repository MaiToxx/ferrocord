//! Fenêtre recouverte par un jeu (audit 2, lot L12). Windows ne dit pas à une
//! application qu'une autre fenêtre plein écran la cache (`Occluded` n'existe
//! pas sous Windows) : sans cela, l'interface continue d'animer pour personne,
//! et partage la carte graphique avec le jeu.
//!
//! La décision se prend au début de chaque image de la fenêtre principale
//! (quelques appels au gestionnaire de fenêtres, de l'ordre de la
//! microseconde) ; elle est refaite à l'image suivante, donc dès que le premier
//! plan change. Elle est volontairement stricte : un faux positif figerait
//! une fenêtre que l'on regarde. La fenêtre au premier plan doit être d'un
//! autre processus, sur le même écran, en couvrir tout le rectangle, et ne
//! pas être le bureau, une incrustation (transparente ou en fenêtre d'outil)
//! ni une fenêtre masquée par le système. Une fenêtre de Ferrocord qui reste
//! toujours au premier plan n'est jamais tenue pour recouverte.

/// Rectangle en pixels de l'écran (bords gauche, haut, droit, bas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Zone {
    /// Cette zone contient entièrement `other`.
    pub fn contains(self, other: Zone) -> bool {
        self.left <= other.left && self.top <= other.top && self.right >= other.right && self.bottom >= other.bottom
    }
}

/// Ce que l'on sait de la fenêtre au premier plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Avant {
    /// Processus de la fenêtre.
    pub pid: u32,
    /// Son rectangle.
    pub zone: Zone,
    /// L'écran sur lequel elle se trouve (son rectangle).
    pub ecran: Zone,
    /// Fenêtre à couches (`WS_EX_LAYERED`) : incrustation, souvent transparente.
    pub couches: bool,
    /// `WS_EX_TRANSPARENT` : les clics la traversent.
    pub transparente: bool,
    /// `WS_EX_TOOLWINDOW` : fenêtre d'outil (barre flottante, incrustation).
    pub outil: bool,
    /// Masquée par le système (`DWMWA_CLOAKED`) : autre bureau virtuel, application suspendue.
    pub masquee: bool,
    /// Le bureau lui-même (fenêtre du shell, classes `Progman` et `WorkerW`).
    pub bureau: bool,
}

/// Ce que l'on sait de notre fenêtre principale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notre {
    pub pid: u32,
    /// L'écran sur lequel elle se trouve.
    pub ecran: Zone,
    /// Toujours au premier plan (`WS_EX_TOPMOST`) : un autre plein écran ne la recouvre pas.
    pub toujours_dessus: bool,
}

/// La fenêtre au premier plan recouvre-t-elle notre fenêtre ?
pub fn recouverte(notre: Notre, avant: Avant) -> bool {
    avant.pid != notre.pid
        && !notre.toujours_dessus
        && !avant.bureau
        && !avant.couches
        && !avant.transparente
        && !avant.outil
        && !avant.masquee
        && avant.ecran == notre.ecran
        && avant.zone.contains(notre.ecran)
}

/// Fenêtre principale (0 : aucune), posée avec la cadence (`rendu::cadence::watch_window`).
#[cfg(windows)]
static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Fenêtre principale, dont on surveille le recouvrement.
#[cfg(windows)]
pub fn watch_window(hwnd: isize) {
    WINDOW.store(hwnd, std::sync::atomic::Ordering::Relaxed);
}

/// Hors de Windows : rien à surveiller.
#[cfg(not(windows))]
pub fn watch_window(_hwnd: isize) {}

#[cfg(test)]
thread_local! {
    /// Réservé aux essais : fait rendre vrai à `covered()` sur le fil courant.
    static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Réservé aux essais : force (ou non) le résultat de `covered()` sur le fil courant.
#[cfg(test)]
pub fn force_covered(on: bool) {
    FORCED.with(|f| f.set(on));
}

/// La fenêtre principale est-elle recouverte par une fenêtre plein écran d'un autre
/// programme ? Faux hors de Windows, sans fenêtre, ou au moindre doute.
pub fn covered() -> bool {
    #[cfg(test)]
    if FORCED.with(std::cell::Cell::get) {
        return true;
    }
    #[cfg(windows)]
    {
        win::covered()
    }
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
mod win {
    use super::{Avant, Notre, Zone, recouverte};
    use std::ffi::c_void;
    use std::sync::atomic::Ordering::Relaxed;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT};

    fn zone(r: RECT) -> Zone {
        Zone { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }

    /// Rectangle de l'écran `m`.
    fn screen(m: HMONITOR) -> Option<Zone> {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `info` est locale, de la taille annoncée, remplie par Windows ; `m` vient de `MonitorFromWindow`.
        unsafe { GetMonitorInfoW(m, &mut info).as_bool() }.then(|| zone(info.rcMonitor))
    }

    fn ex_style(w: HWND) -> u32 {
        // SAFETY: lecture d'un mot de style ; une poignée périmée fait rendre 0.
        unsafe { GetWindowLongW(w, GWL_EXSTYLE) as u32 }
    }

    pub(super) fn covered() -> bool {
        let own = super::WINDOW.load(Relaxed);
        if own == 0 {
            return false;
        }
        let own = HWND(own as *mut c_void);
        // SAFETY: appel sans argument ; rend une poignée de fenêtre, nulle s'il n'y en a pas.
        let front = unsafe { GetForegroundWindow() };
        if front.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        // SAFETY: `pid` est un entier local valide pendant l'appel ; une poignée périmée fait seulement rendre 0.
        unsafe { GetWindowThreadProcessId(front, Some(&mut pid)) };
        // Le plus courant : une fenêtre de Ferrocord au premier plan. Rien d'autre à demander.
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        // SAFETY: poignées de fenêtre seulement comparées aux fenêtres existantes ; nulles si disparues.
        let (own_screen, front_screen) = unsafe { (MonitorFromWindow(own, MONITOR_DEFAULTTONULL), MonitorFromWindow(front, MONITOR_DEFAULTTONULL)) };
        let (Some(own_zone), Some(front_zone)) = (screen(own_screen), screen(front_screen)) else { return false };
        let mut rect = RECT::default();
        // SAFETY: `rect` est locale et valide pendant l'appel.
        if unsafe { GetWindowRect(front, &mut rect) }.is_err() {
            return false;
        }
        let mut cloaked = 0u32;
        // SAFETY: `cloaked` est un entier de 4 octets, la taille annoncée, valide pendant l'appel.
        let cloak = unsafe { DwmGetWindowAttribute(front, DWMWA_CLOAKED, (&raw mut cloaked).cast::<c_void>(), size_of::<u32>() as u32) };
        let mut class = [0u16; 64];
        // SAFETY: `class` est locale ; l'API écrit au plus sa longueur et rend le nombre de caractères.
        let len = unsafe { GetClassNameW(front, &mut class) }.max(0) as usize;
        let class = String::from_utf16_lossy(&class[..len.min(class.len())]);
        // SAFETY: appel sans argument.
        let shell = unsafe { GetShellWindow() };
        let style = ex_style(front);
        recouverte(
            Notre { pid: std::process::id(), ecran: own_zone, toujours_dessus: ex_style(own) & WS_EX_TOPMOST.0 != 0 },
            Avant {
                pid,
                zone: zone(rect),
                ecran: front_zone,
                couches: style & WS_EX_LAYERED.0 != 0,
                transparente: style & WS_EX_TRANSPARENT.0 != 0,
                outil: style & WS_EX_TOOLWINDOW.0 != 0,
                // Un refus de Windows : on ne conclut pas que la fenêtre est cachée, ni qu'elle est visible.
                masquee: cloak.is_err() || cloaked != 0,
                bureau: front == shell || class == "Progman" || class == "WorkerW",
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ECRAN: Zone = Zone { left: 0, top: 0, right: 2560, bottom: 1440 };
    const AUTRE: Zone = Zone { left: 2560, top: 0, right: 4480, bottom: 1080 };

    fn notre() -> Notre {
        Notre { pid: 10, ecran: ECRAN, toujours_dessus: false }
    }

    /// Un jeu plein écran sur le même écran : le cas à reconnaître.
    fn jeu() -> Avant {
        Avant { pid: 99, zone: ECRAN, ecran: ECRAN, couches: false, transparente: false, outil: false, masquee: false, bureau: false }
    }

    #[test]
    fn un_jeu_plein_ecran_sur_le_meme_ecran_recouvre() {
        assert!(recouverte(notre(), jeu()));
        // Une fenêtre sans bordure qui déborde de l'écran couvre aussi.
        assert!(recouverte(notre(), Avant { zone: Zone { left: -8, top: -8, right: 2568, bottom: 1448 }, ..jeu() }));
    }

    #[test]
    fn un_jeu_sur_un_autre_ecran_ne_recouvre_pas() {
        let ailleurs = Avant { zone: AUTRE, ecran: AUTRE, ..jeu() };
        assert!(!recouverte(notre(), ailleurs));
    }

    #[test]
    fn une_fenetre_qui_ne_couvre_pas_tout_l_ecran_ne_recouvre_pas() {
        // Fenêtre agrandie : la barre des tâches reste visible.
        assert!(!recouverte(notre(), Avant { zone: Zone { bottom: 1400, ..ECRAN }, ..jeu() }));
        // Jeu en fenêtre.
        assert!(!recouverte(notre(), Avant { zone: Zone { left: 200, top: 100, right: 1800, bottom: 1000 }, ..jeu() }));
    }

    #[test]
    fn le_bureau_et_les_incrustations_ne_recouvrent_pas() {
        assert!(!recouverte(notre(), Avant { bureau: true, ..jeu() }), "bureau au premier plan");
        assert!(!recouverte(notre(), Avant { couches: true, transparente: true, ..jeu() }), "incrustation transparente");
        assert!(!recouverte(notre(), Avant { couches: true, ..jeu() }), "fenêtre à couches");
        assert!(!recouverte(notre(), Avant { transparente: true, ..jeu() }), "les clics la traversent");
        assert!(!recouverte(notre(), Avant { outil: true, ..jeu() }), "fenêtre d'outil");
        assert!(!recouverte(notre(), Avant { masquee: true, ..jeu() }), "masquée par le système");
    }

    #[test]
    fn une_fenetre_de_ferrocord_ou_toujours_dessus_n_est_pas_recouverte() {
        assert!(!recouverte(notre(), Avant { pid: 10, ..jeu() }), "Ferrocord lui-même");
        assert!(!recouverte(Notre { toujours_dessus: true, ..notre() }, jeu()), "toujours au premier plan");
    }

    #[test]
    fn sans_fenetre_surveillee_rien_n_est_recouvert() {
        // Les essais n'ont pas de fenêtre : la question rend faux, sans appel système.
        assert!(!covered());
    }
}
