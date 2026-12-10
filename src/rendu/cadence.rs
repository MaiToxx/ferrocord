//! Cadence d'affichage (lot « cadence »).
//!
//! egui redessine toute la fenêtre à chaque image, et eframe en présente une par
//! rafraîchissement de l'écran dès que le pointeur bouge ou qu'une animation tourne.
//! Sur un écran à 240 Hz, cela fait 240 images par seconde : mesuré le 28 novembre
//! 2026, un tiers d'un cœur pour le processus tant que la souris bouge sur la fenêtre
//! (`docs/mesures.md`, lot « cadence »).
//!
//! La limite passe par l'intervalle d'échange d'EGL (`eglSwapInterval`) : avec 2, ANGLE
//! présente une image tous les deux rafraîchissements (`Present(2)` de DXGI). Rien n'est
//! minuté de notre côté : la cadence obtenue est une fraction entière de celle de
//! l'écran, sans battement contre lui.
//!
//! Sous ANGLE seulement (le rendu de l'application installée) : avec le pilote OpenGL ou
//! Direct3D 12, la cadence reste celle de l'écran.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Intervalle d'échange le plus long qu'acceptent ANGLE et DXGI.
pub const MAX_INTERVAL: u32 = 4;

/// Nombre de rafraîchissements de l'écran par image, pour un écran à `hz` et une limite
/// de `limit` images par seconde (`None` : la cadence de l'écran). La cadence obtenue ne
/// descend pas sous la limite, à 10 % près : 239 Hz et 120 donnent 2 (119,5 images par
/// seconde), 144 Hz et 120 donnent 1 (72 serait trop peu), 360 Hz et 120 donnent 3.
pub fn interval(hz: u32, limit: Option<u32>) -> u32 {
    match limit {
        Some(limit) if limit > 0 => ((hz + limit / 10) / limit).clamp(1, MAX_INTERVAL),
        _ => 1,
    }
}

/// Où est la fenêtre de Ferrocord, pour ce qui est de la cadence qu'elle mérite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Presence {
    /// Une fenêtre de Ferrocord est au premier plan : le réglage de l'utilisateur.
    #[default]
    Active,
    /// Aucune n'est au premier plan : au plus 60 images par seconde.
    Inactive,
    /// Recouverte par une fenêtre plein écran d'un autre programme : le plus lent possible.
    Covered,
}

/// Limite d'images par seconde à appliquer, sachant le réglage `limit` (`None` : l'écran) et
/// la présence de la fenêtre. Une fenêtre inactive n'a pas besoin de plus de 60 images par
/// seconde ; une fenêtre recouverte n'a besoin que d'une image par événement.
pub fn limit_for(limit: Option<u32>, presence: Presence) -> Option<u32> {
    match presence {
        Presence::Active => limit,
        Presence::Inactive => Some(limit.map_or(INACTIVE_FPS, |l| l.min(INACTIVE_FPS))),
        Presence::Covered => Some(1),
    }
}

/// Images par seconde au plus d'une fenêtre inactive.
const INACTIVE_FPS: u32 = 60;

/// Pas de la grille commune des animations décoratives (GIF, emojis, effets, points
/// d'écriture, squelettes, indicateur de chargement) : 50 Hz, le plus petit délai que
/// respectent les navigateurs pour un GIF.
pub const GRID: Duration = Duration::from_millis(20);

/// Délai à demander, `elapsed` après l'origine de l'horloge commune, pour se réveiller
/// `delay` plus tard, arrondi au multiple suivant de [`GRID`]. Jamais plus court que `delay`,
/// jamais plus long de `GRID`. Sans cela, chaque animation garde sa phase et la fenêtre se
/// réveille à la somme de leurs cadences ; calées sur la même grille, leurs échéances voisines
/// se réunissent en un seul réveil, et la fenêtre ne dépasse jamais 50 réveils par seconde.
pub fn snap(elapsed: Duration, delay: Duration) -> Duration {
    let grid = GRID.as_nanos();
    let due = elapsed.as_nanos() + delay.as_nanos();
    let on_grid = due.div_ceil(grid) * grid;
    Duration::from_nanos(u64::try_from(on_grid - elapsed.as_nanos()).unwrap_or(u64::MAX))
}

/// [`snap`] sur l'horloge du processus : la même origine pour toutes les animations.
pub fn wake_after(delay: Duration) -> Duration {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    snap(ORIGIN.get_or_init(Instant::now).elapsed(), delay)
}

/// Écart minimal entre deux déplacements du pointeur transmis à l'interface, sans bouton
/// enfoncé : 30 par seconde. Chaque déplacement redessine toute la fenêtre, et egui redemande
/// aussitôt une image de relance : deux images par déplacement transmis, soit 60 par seconde
/// en tout (à 1/60 s, 120, autant que sans brideur). Une souris à 1 000 Hz ferait sinon
/// redessiner à la cadence maximale pour rien (mesures du lot « cadence », `docs/mesures.md`).
pub const POINTER_PERIOD: Duration = Duration::from_nanos(33_333_333);

/// Bridage des déplacements du pointeur en service (limite de 120 images par seconde ou de l'écran).
static POINTER_LIMITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Règle le bridage : en service si la limite d'images effective dépasse 60 (`None` : l'écran).
/// À 60 et en dessous, l'intervalle d'échange borne déjà les images.
pub fn limit_pointer(limit: Option<u32>) {
    POINTER_LIMITED.store(limit.is_none_or(|l| l > 60), Relaxed);
}

/// Le bridage des déplacements du pointeur est-il en service ?
pub fn pointer_limited() -> bool {
    POINTER_LIMITED.load(Relaxed)
}

/// Bride une suite d'événements à un par [`POINTER_PERIOD`] : le premier passe, les suivants
/// sont retenus (le dernier remplace le précédent) jusqu'à l'échéance ou jusqu'à ce que l'appelant
/// les réclame. Un événement n'est jamais perdu en dernier : seul l'intermédiaire l'est.
#[derive(Debug)]
pub struct Throttle<T> {
    last: Option<Instant>,
    held: Option<T>,
}

impl<T> Default for Throttle<T> {
    fn default() -> Self {
        Throttle { last: None, held: None }
    }
}

impl<T> Throttle<T> {
    /// Un événement arrive à `now` : à transmettre tout de suite (`Some`), ou retenu (`None`).
    pub fn offer(&mut self, now: Instant, event: T) -> Option<T> {
        if self.last.is_none_or(|t| now.saturating_duration_since(t) >= POINTER_PERIOD) {
            self.last = Some(now);
            self.held = None;
            Some(event)
        } else {
            self.held = Some(event);
            None
        }
    }

    /// L'événement retenu, à transmettre avant tout autre événement ou à l'échéance.
    pub fn release(&mut self, now: Instant) -> Option<T> {
        let event = self.held.take()?;
        self.last = Some(now);
        Some(event)
    }

    /// Instant où l'événement retenu doit partir (`None` : rien de retenu).
    pub fn due(&self) -> Option<Instant> {
        self.held.as_ref().and(self.last).map(|t| t + POINTER_PERIOD)
    }
}

/// Cadence de l'écran de la fenêtre (Hz ; 0 : pas encore lue) et intervalle appliqué.
static HZ: AtomicU32 = AtomicU32::new(0);
static APPLIED: AtomicU32 = AtomicU32::new(1);

/// Ce que fait la fenêtre principale : cadence de son écran en Hz (0 : inconnue) et
/// nombre de rafraîchissements par image. Pour la page des réglages et les rapports.
pub fn now() -> (u32, u32) {
    (HZ.load(Relaxed), APPLIED.load(Relaxed))
}

/// Suivi de la cadence par le fil d'interface : un par application.
#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
pub struct Pace {
    /// Dernière lecture de la cadence de l'écran.
    checked: Option<std::time::Instant>,
    limit: Option<u32>,
    /// Intervalle voulu et intervalle en service.
    wanted: u32,
    applied: u32,
    /// Surface EGL de la fenêtre principale (0 : pas encore vue).
    root: usize,
}

impl Default for Pace {
    fn default() -> Self {
        // eframe crée la surface avec un échange par rafraîchissement.
        Pace { checked: None, limit: None, wanted: 1, applied: 1, root: 0 }
    }
}

impl Pace {
    /// À chaque image de la fenêtre principale, sur le fil d'interface. `limit` : images
    /// par seconde au plus (`None` : cadence de l'écran) ; `single` : la fenêtre
    /// principale est la seule, sa surface est donc la surface courante.
    ///
    /// Sans changement : une lecture d'horloge et trois comparaisons. La cadence de
    /// l'écran est relue deux fois par seconde au plus (la fenêtre a pu changer d'écran,
    /// ou l'écran de mode) ; EGL n'est appelé que pour changer l'intervalle.
    pub fn tick(&mut self, limit: Option<u32>, single: bool) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        self.tick_angle(limit, single);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = (limit, single);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    fn tick_angle(&mut self, limit: Option<u32>, single: bool) {
        if super::active() != super::Rendu::Angle {
            return;
        }
        let now = std::time::Instant::now();
        let due = self.checked.is_none_or(|t| now.duration_since(t) >= sys::CHECK);
        if !due && limit == self.limit && self.applied == self.wanted {
            return;
        }
        if due || limit != self.limit {
            self.checked = Some(now);
            self.limit = limit;
            if let Some(hz) = sys::screen_hz() {
                HZ.store(hz, Relaxed);
            }
            self.wanted = interval(HZ.load(Relaxed), limit);
        }
        if self.applied == self.wanted && self.root != 0 {
            return;
        }
        let Some(egl) = sys::Egl::find() else { return };
        let surface = egl.surface();
        if surface == 0 {
            return;
        }
        if single {
            self.root = surface;
        }
        // Une autre fenêtre (incrustation, fenêtre détachée) a dessiné en dernier : sa
        // surface est la courante, et l'intervalle se règle par surface. À l'image suivante.
        if self.applied == self.wanted || surface != self.root {
            return;
        }
        if egl.swap_every(self.wanted) {
            self.applied = self.wanted;
            APPLIED.store(self.wanted, Relaxed);
        } else {
            // Refusé : on n'insiste pas à chaque image, la prochaine lecture de l'écran réessaiera.
            self.wanted = self.applied;
        }
    }
}

/// Fenêtre principale dont l'écran donne la cadence.
#[cfg(windows)]
pub fn watch_window(hwnd: isize) {
    #[cfg(target_arch = "x86_64")]
    sys::WINDOW.store(hwnd, Relaxed);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = hwnd;
    // La même fenêtre sert à savoir si un jeu la recouvre.
    crate::platform::couverture::watch_window(hwnd);
}

/// Tout l'`unsafe` de la cadence : la question à Windows et les trois fonctions d'EGL.
#[cfg(all(windows, target_arch = "x86_64"))]
mod sys {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
    use std::time::Duration;

    /// Délai entre deux lectures de la cadence de l'écran.
    pub(super) const CHECK: Duration = Duration::from_millis(500);
    /// Fenêtre principale (0 : aucune).
    pub(super) static WINDOW: AtomicIsize = AtomicIsize::new(0);

    /// Cadence de l'écran de la fenêtre principale, en Hz. `None` : pas de fenêtre,
    /// fenêtre hors de tout écran (réduite), ou Windows ne donne pas la cadence.
    pub(super) fn screen_hz() -> Option<u32> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFOEXW, MonitorFromWindow};
        use windows::core::PCWSTR;
        let hwnd = WINDOW.load(Relaxed);
        if hwnd == 0 {
            return None;
        }
        // SAFETY: `hwnd` n'est que comparé aux fenêtres existantes ; fenêtre disparue ou hors de tout écran : nul.
        let screen = unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONULL) };
        if screen.0 as isize == 0 {
            return None;
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `info` et `mode` sont locales, de la taille annoncée, remplies par Windows ;
        // `szDevice`, écrit par `GetMonitorInfoW` quand il réussit, se termine par un zéro et
        // vit pendant l'appel suivant, qui ne le lit que dans ce cas.
        let ok = unsafe { GetMonitorInfoW(screen, &mut info.monitorInfo).as_bool() && EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool() };
        // 0 et 1 veulent dire « cadence par défaut du matériel » : inconnue.
        (ok && mode.dmDisplayFrequency > 1).then_some(mode.dmDisplayFrequency)
    }

    /// `EGL_DRAW` : la surface de dessin du contexte courant.
    const EGL_DRAW: i32 = 0x3059;

    /// Les trois fonctions d'EGL qui servent ici, dans la bibliothèque d'ANGLE déjà chargée.
    pub(super) struct Egl {
        display: unsafe extern "system" fn() -> *mut c_void,
        current: unsafe extern "system" fn(i32) -> *mut c_void,
        interval: unsafe extern "system" fn(*mut c_void, i32) -> u32,
    }

    impl Egl {
        pub(super) fn find() -> Option<Egl> {
            use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
            use windows::core::{HSTRING, s};
            // SAFETY: `libEGL.dll` est la bibliothèque d'ANGLE chargée par `angle::activate` et
            // jamais déchargée ; les trois fonctions sont celles de la norme EGL, avec leurs
            // signatures (convention d'appel unique en x64).
            unsafe {
                let egl = GetModuleHandleW(&HSTRING::from("libEGL.dll")).ok()?;
                let display = GetProcAddress(egl, s!("eglGetCurrentDisplay"))?;
                let current = GetProcAddress(egl, s!("eglGetCurrentSurface"))?;
                let interval = GetProcAddress(egl, s!("eglSwapInterval"))?;
                let display: unsafe extern "system" fn() -> *mut c_void = std::mem::transmute(display);
                let current: unsafe extern "system" fn(i32) -> *mut c_void = std::mem::transmute(current);
                let interval: unsafe extern "system" fn(*mut c_void, i32) -> u32 = std::mem::transmute(interval);
                Some(Egl { display, current, interval })
            }
        }

        /// Surface de dessin courante du fil appelant (0 : aucune).
        pub(super) fn surface(&self) -> usize {
            // SAFETY: fonction d'EGL sans autre argument qu'une constante ; elle lit l'état du fil appelant.
            unsafe { (self.current)(EGL_DRAW) as usize }
        }

        /// Une image tous les `n` rafraîchissements pour la surface courante du fil appelant.
        pub(super) fn swap_every(&self, n: u32) -> bool {
            // SAFETY: appelée sur le fil d'interface, celui du contexte courant, avec l'écran
            // qu'EGL vient de rendre lui-même ; un intervalle hors bornes est ramené dans les
            // bornes par EGL.
            unsafe { (self.interval)((self.display)(), n as i32) == 1 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_cadence_reste_une_fraction_entiere_jamais_sous_la_limite() {
        // Écran, limite, intervalle attendu.
        let cases = [
            (60, 120, 1),
            (75, 120, 1),
            (120, 120, 1),
            (144, 120, 1),
            (165, 120, 1),
            (180, 120, 1),
            (239, 120, 2),
            (240, 120, 2),
            (360, 120, 3),
            (480, 120, 4),
            (60, 60, 1),
            (75, 60, 1),
            (100, 60, 1),
            (120, 60, 2),
            (143, 60, 2),
            (144, 60, 2),
            (165, 60, 2),
            (239, 60, 4),
            (240, 60, 4),
            // Au-delà de quatre rafraîchissements, EGL et DXGI ne suivent plus.
            (360, 60, 4),
        ];
        for (hz, limit, want) in cases {
            let got = interval(hz, Some(limit));
            assert_eq!(got, want, "{hz} Hz, {limit} au plus");
            // Jamais plus de 10 % sous la limite, sauf si l'écran lui-même est plus lent.
            let fps = hz as f32 / got as f32;
            assert!(got == 1 || fps >= limit as f32 * 0.9, "{hz} Hz, {limit} : {fps}");
        }
        for hz in [0, 1, 60, 239, 1000] {
            assert_eq!(interval(hz, None), 1, "sans limite : la cadence de l'écran");
        }
        // Cadence inconnue ou limite nulle : rien ne change.
        assert_eq!(interval(0, Some(120)), 1);
        assert_eq!(interval(239, Some(0)), 1);
    }

    #[test]
    fn la_limite_suit_la_presence_de_la_fenetre() {
        // Fenêtre active : le réglage, tel quel.
        for limit in [None, Some(60), Some(120)] {
            assert_eq!(limit_for(limit, Presence::Active), limit);
        }
        // Inactive : 60 au plus, jamais plus que le réglage.
        assert_eq!(limit_for(None, Presence::Inactive), Some(60));
        assert_eq!(limit_for(Some(120), Presence::Inactive), Some(60));
        assert_eq!(limit_for(Some(30), Presence::Inactive), Some(30));
        // Recouverte : l'intervalle le plus long, sur tout écran.
        for hz in [60, 144, 239, 360] {
            assert_eq!(interval(hz, limit_for(Some(120), Presence::Covered)), (hz).clamp(1, MAX_INTERVAL), "{hz} Hz");
        }
        assert_eq!(interval(239, limit_for(None, Presence::Inactive)), 4, "239 Hz inactif : 59,75 images par seconde");
        assert_eq!(interval(239, limit_for(Some(120), Presence::Covered)), MAX_INTERVAL);
    }

    #[test]
    fn la_grille_arrondit_au_pas_suivant_sans_raccourcir() {
        let ms = Duration::from_millis;
        assert_eq!(snap(ms(0), ms(30)), ms(40));
        assert_eq!(snap(ms(7), ms(30)), ms(33));
        assert_eq!(snap(ms(10), ms(30)), ms(30));
        assert_eq!(snap(ms(1234), ms(0)), ms(6));
        for e in 0..200u64 {
            for d in [1u64, 19, 20, 21, 33, 40, 100] {
                let got = snap(ms(e), ms(d));
                assert!(got >= ms(d) && got < ms(d) + GRID, "{e} {d} : {got:?}");
                assert_eq!((e + got.as_millis() as u64) % 20, 0, "sur la grille : {e} {d}");
            }
        }
        // L'horloge réelle donne un délai dans les mêmes bornes.
        let d = wake_after(ms(30));
        assert!(d >= ms(30) && d < ms(50), "{d:?}");
    }

    /// Quatre lecteurs de phases différentes à 30 ms : sur une seconde, au plus 50 instants de
    /// réveil distincts (environ 130 sans grille).
    #[test]
    fn quatre_lecteurs_de_phases_differentes_ne_font_que_cinquante_reveils_par_seconde() {
        fn wakes(grid: bool) -> usize {
            let ms = Duration::from_millis;
            let mut due: Vec<Duration> = [0u64, 7, 13, 22].iter().map(|p| ms(*p)).collect();
            let (mut t, mut count) = (Duration::ZERO, 0);
            while t < ms(1000) {
                let next = *due.iter().min().expect("des lecteurs");
                let delay = next.saturating_sub(t);
                // Chaque lecteur demande son réveil après sa propre échéance ; egui garde le plus proche.
                t += if grid { snap(t, delay) } else { delay };
                count += usize::from(t < ms(1000));
                for d in &mut due {
                    while *d <= t {
                        *d += ms(30);
                    }
                }
            }
            count
        }
        assert!(wakes(false) > 60, "sans grille : {}", wakes(false));
        assert!(wakes(true) <= 50, "avec la grille : {}", wakes(true));
    }

    /// Une rafale de déplacements (1 000 par seconde) ne donne qu'un événement par 33,3 ms ; le
    /// dernier n'est jamais perdu.
    #[test]
    fn le_brideur_laisse_passer_trente_deplacements_par_seconde_sans_perdre_le_dernier() {
        let t0 = Instant::now();
        let mut b = Throttle::default();
        let mut sent = Vec::new();
        for n in 0..1000u32 {
            let now = t0 + Duration::from_millis(u64::from(n));
            // L'échéance passée est servie avant l'événement suivant.
            if b.due().is_some_and(|d| d <= now) {
                sent.extend(b.release(now));
            }
            sent.extend(b.offer(now, n));
        }
        assert!(sent.len() <= 31, "{} événements en 1 s", sent.len());
        assert!(sent.len() >= 28, "{} : assez pour suivre la main", sent.len());
        assert!(sent.windows(2).all(|w| w[0] < w[1]), "dans l'ordre");
        // Rafale finie : le dernier retenu part à l'échéance, ou avant un autre événement.
        match b.due() {
            Some(d) => assert_eq!(b.release(d), Some(999), "le dernier déplacement est livré"),
            None => assert_eq!(sent.last(), Some(&999)),
        }
        assert_eq!(b.due(), None);
        // Un déplacement isolé passe tout de suite.
        let mut b = Throttle::default();
        assert_eq!(b.offer(t0, 1), Some(1));
        assert_eq!(b.offer(t0 + Duration::from_millis(2), 2), None);
        assert_eq!(b.release(t0 + Duration::from_millis(3)), Some(2), "réclamé avant un clic");
        assert_eq!(b.release(t0 + Duration::from_millis(4)), None);
        assert_eq!(b.offer(t0 + Duration::from_millis(40), 3), Some(3));
    }

    #[test]
    fn le_brideur_n_est_en_service_qu_au_dessus_de_soixante() {
        limit_pointer(Some(120));
        assert!(pointer_limited());
        limit_pointer(None);
        assert!(pointer_limited());
        limit_pointer(Some(60));
        assert!(!pointer_limited());
        limit_pointer(Some(1));
        assert!(!pointer_limited());
        limit_pointer(Some(120));
    }

    #[test]
    fn sans_angle_rien_ne_bouge() {
        // Les essais tournent sans fenêtre ni ANGLE : `tick` ne doit rien appeler.
        let mut p = Pace::default();
        p.tick(Some(120), true);
        p.tick(None, false);
        assert_eq!((p.wanted, p.applied, p.root), (1, 1, 0));
        assert_eq!(now().1, 1);
    }
}
