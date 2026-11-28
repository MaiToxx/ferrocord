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
    fn sans_angle_rien_ne_bouge() {
        // Les essais tournent sans fenêtre ni ANGLE : `tick` ne doit rien appeler.
        let mut p = Pace::default();
        p.tick(Some(120), true);
        p.tick(None, false);
        assert_eq!((p.wanted, p.applied, p.root), (1, 1, 0));
        assert_eq!(now().1, 1);
    }
}
