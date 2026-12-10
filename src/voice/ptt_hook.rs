//! Appui-pour-parler global : crochet clavier bas niveau de Windows
//! (`WH_KEYBOARD_LL`), pour que la touche marche quand la fenêtre n'a pas le
//! focus, et lecture de l'état asynchrone des boutons de souris (aucun
//! crochet de souris : un `GetAsyncKeyState` par bouton choisi et par passe de
//! capture, plus les modificateurs seulement à l'enfoncement et seulement si
//! le raccourci en exige).
//! Seul fichier `unsafe` du vocal : l'API Win32 l'exige, et aucune crate déjà
//! présente ne l'enveloppe.
//!
//! Un seul crochet par processus, sur un fil à lui qui fait tourner la boucle
//! de messages exigée par Windows. Deux propriétaires s'en servent : le vocal
//! (appui-pour-parler et appui-pour-couper, pendant un appel) et l'interface
//! (bascules globales du micro et du casque sur une touche seule, lot L118).
//! Il est posé tant que l'un des deux veut une touche, retiré quand plus
//! personne n'en veut. Le crochet ne regarde que les
//! touches choisies (`ptt_keys::filter`) : aucune autre frappe n'est lue ni
//! retenue, et toutes sont transmises telles quelles au reste du système.
//! Une minuterie du même fil relâche un appui dont le relâchement a échappé
//! au crochet (fenêtre élevée au premier plan), sans jamais toucher à un
//! appui de moins de 100 ms : Windows appelle le crochet avant de mettre à
//! jour l'état asynchrone de la touche. Elle n'est armée que pendant qu'une
//! case est tenue : hors appui, le fil du crochet ne se réveille jamais.
#![cfg_attr(not(windows), allow(dead_code))]

use super::ptt_keys::{Slots, Target, Targets, Toggles, SLOTS, TOGGLE_SLOTS, VOICE_SLOTS};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Touches choisies enfoncées (une case par raccourci ; lu par le fil de capture de l'appel).
static PRESSED: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];

/// Fronts d'appui vus pour chaque bascule globale, pas encore repris par l'interface.
/// Atomiques : le crochet n'y prend aucun verrou.
static FIRED_TOGGLE: [AtomicU32; TOGGLE_SLOTS] = [const { AtomicU32::new(0) }; TOGGLE_SLOTS];

/// Reprend (et remet à zéro) les fronts des deux bascules : combien de fois
/// chacune a été frappée depuis le dernier appel.
pub fn take_toggles() -> [u32; TOGGLE_SLOTS] {
    std::array::from_fn(|i| FIRED_TOGGLE[i].swap(0, Ordering::AcqRel))
}

/// Un front d'appui de la bascule `i`, et le réveil de l'interface. Sans verrou.
fn fire_toggle(i: usize) {
    FIRED_TOGGLE[i].fetch_add(1, Ordering::AcqRel);
    wake();
}

/// Front simulé sur la bascule `i` (essais : aucun crochet réel).
#[cfg(test)]
pub fn simulate_toggle(i: usize) {
    FIRED_TOGGLE[i].fetch_add(1, Ordering::AcqRel);
}

/// Réveil de l'interface à chaque front (appui, relâchement) vu par le crochet
/// ou par le sondage des boutons de souris : le son d'appui part tout de suite,
/// même fenêtre sans focus (en jeu), sans attendre une image.
///
/// Le réveil de l'appli (`request_repaint`) prend un verrou du contexte egui et
/// peut attendre : il ne doit jamais tourner dans le crochet bas niveau (toute
/// attente retarderait la frappe dans tout le système), ni dans la capture.
/// Les fronts ne font donc qu'un atomique et un `unpark` ; le réveil lui-même
/// est appelé par un petit fil à part, qui peut attendre.
struct Reveil {
    commun: std::sync::Arc<Commun>,
    fil: std::thread::Thread,
}

/// Ce que partagent les fronts et le fil du réveil.
struct Commun {
    /// Un front attend d'être signalé à l'interface.
    attente: AtomicBool,
    /// Rappel de l'appli ; seul le fil du réveil et `regler` le verrouillent, jamais un front.
    rappel: std::sync::Mutex<Option<super::Wake>>,
}

impl Reveil {
    fn new() -> Option<Reveil> {
        let commun = std::sync::Arc::new(Commun { attente: AtomicBool::new(false), rappel: std::sync::Mutex::new(None) });
        let c = commun.clone();
        let fil = std::thread::Builder::new()
            .name("ferrocord-reveil-appui".into())
            .spawn(move || loop {
                // `park` peut se réveiller sans signal : l'atomique tranche.
                std::thread::park();
                if c.attente.swap(false, Ordering::AcqRel)
                    && let Ok(w) = c.rappel.lock()
                    && let Some(f) = w.as_ref()
                {
                    f();
                }
            })
            .ok()?;
        Some(Reveil { commun, fil: fil.thread().clone() })
    }

    /// Sans verrou ni attente : un atomique et un `unpark`.
    fn signaler(&self) {
        self.commun.attente.store(true, Ordering::Release);
        self.fil.unpark();
    }

    fn regler(&self, wake: super::Wake) {
        if let Ok(mut w) = self.commun.rappel.lock() {
            *w = Some(wake);
        }
    }
}

static REVEIL: std::sync::OnceLock<Option<Reveil>> = std::sync::OnceLock::new();

/// Branche le réveil de l'interface (remplace le précédent) et lance le fil
/// du réveil à la première fois.
pub fn set_wake(wake: super::Wake) {
    if let Some(r) = REVEIL.get_or_init(Reveil::new) {
        r.regler(wake);
    }
}

/// Signale un front à l'interface. Jamais bloquant : appelé depuis le crochet
/// clavier de Windows et depuis la capture ; sans effet tant que `set_wake`
/// n'a pas lancé le fil.
fn wake() {
    if let Some(Some(r)) = REVEIL.get() {
        r.signaler();
    }
}

/// Une touche ou un bouton de l'appui-pour-parler est tenu, où que soit le
/// focus. Lecture sans effet, pour l'interface : seule la capture fait avancer
/// l'état des boutons de souris (voir [`poll`]).
pub fn pressed() -> bool {
    PRESSED[..2].iter().any(|p| p.load(Ordering::Relaxed)) || imp::mouse_held(0..2) || priority_held()
}

/// La touche ou le bouton de la voix prioritaire est tenu (lecture sans effet) :
/// elle ouvre aussi le micro, comme l'appui-pour-parler.
pub fn priority_held() -> bool {
    PRESSED[PRIORITY].load(Ordering::Relaxed) || imp::mouse_held(PRIORITY..PRIORITY + 1)
}

/// Case de la voix prioritaire dans les cases du vocal.
const PRIORITY: usize = 3;

/// Comme [`pressed`], mais interroge aussi l'état asynchrone des boutons de
/// souris et le retient : appelée par le seul fil de capture de l'appel.
/// Rend (micro à ouvrir, voix prioritaire tenue) : la voix prioritaire ouvre
/// le micro comme l'appui-pour-parler.
pub fn poll() -> (bool, bool) {
    // Les bascules globales sur un bouton de souris sont lues à chaque passe, quoi qu'il en soit des autres.
    imp::mouse_pressed(VOICE_SLOTS..SLOTS);
    let priority = PRESSED[PRIORITY].load(Ordering::Relaxed) || imp::mouse_pressed(PRIORITY..PRIORITY + 1);
    let talk = PRESSED[..2].iter().any(|p| p.load(Ordering::Relaxed)) || imp::mouse_pressed(0..2);
    (talk || priority, priority)
}

/// La touche ou le bouton de l'appui-pour-couper est tenu, où que soit le focus ;
/// interroge aussi les boutons de souris : appelée par le seul fil de capture de l'appel.
pub fn mute_pressed() -> bool {
    PRESSED[2].load(Ordering::Relaxed) || imp::mouse_pressed(2..3)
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
    use super::super::ptt_keys::{filter, mouse_step, stale, toggle_front, watchdog_needed, Mods, Slots, SLOTS, VOICE_SLOTS};
    use super::{fire_toggle, pack_opt, unpack, PRESSED};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{mpsc, OnceLock};
    use std::thread::JoinHandle;
    use std::time::Instant;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MapVirtualKeyW, MAPVK_VK_TO_CHAR, VK_CONTROL, VK_MENU, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT, WM_TIMER,
    };

    /// Touches surveillées par le crochet, lues par le rappel.
    static TARGETS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    /// Boutons de souris surveillés, lus par la capture.
    static MOUSE: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    /// Bouton de souris retenu comme enfoncé (un par case) : les modificateurs
    /// ne sont exigés qu'au passage de relâché à enfoncé.
    static MOUSE_HELD: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];
    /// Instant (ms depuis le premier appui lu) où chaque touche a été vue enfoncée.
    static PRESS_AT: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    /// Délai de la minuterie anti-blocage (ms) : un relâchement manqué est
    /// repris moins de 100 + 150 ms après (jamais en dessous de l'âge minimal).
    const WATCHDOG_MS: u32 = 150;
    /// Numéro de la minuterie armée (0 = aucune) ; lu et écrit par le seul fil
    /// du crochet (rappel compris), qui est aussi celui de la minuterie.
    static TIMER: AtomicUsize = AtomicUsize::new(0);

    /// Arme la minuterie si une case est tenue, la coupe sinon : hors appui, le
    /// fil du crochet ne se réveille pas. À n'appeler que depuis le fil du crochet.
    fn sync_timer() {
        let need = watchdog_needed(PRESSED.iter().map(|p| p.load(Ordering::Relaxed)));
        let id = TIMER.load(Ordering::Relaxed);
        if need && id == 0 {
            // SAFETY: minuterie du fil courant, sans fenêtre ni rappel.
            TIMER.store(unsafe { SetTimer(None, 0, WATCHDOG_MS, None) }, Ordering::Relaxed);
        } else if !need && id != 0 {
            // SAFETY: coupe la minuterie armée plus haut sur ce même fil.
            let _ = unsafe { KillTimer(None, id) };
            TIMER.store(0, Ordering::Relaxed);
        }
    }

    fn now_ms() -> u64 {
        EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn down(vk: u16) -> bool {
        // SAFETY: GetAsyncKeyState ne prend qu'un entier et ne touche à
        // aucune mémoire de l'appelant.
        (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16) & 0x8000 != 0
    }

    fn mods() -> Mods {
        Mods { ctrl: down(VK_CONTROL.0), alt: down(VK_MENU.0), shift: down(VK_SHIFT.0) }
    }

    /// Un bouton de souris choisi est tenu. Les modificateurs voulus ne sont
    /// lus qu'au passage de relâché à enfoncé ; ensuite seul le bouton compte.
    ///
    /// Les cases des bascules (à partir de `VOICE_SLOTS`) ne renvoient rien :
    /// un front d'appui y est compté pour l'interface (`fire_toggle`).
    pub fn mouse_pressed(slots: std::ops::Range<usize>) -> bool {
        let mut any = false;
        let first = slots.start;
        for (i, (slot, held)) in MOUSE[slots.clone()].iter().zip(&MOUSE_HELD[slots]).enumerate() {
            let Some(t) = unpack(slot.load(Ordering::Relaxed)) else {
                held.store(false, Ordering::Relaxed);
                continue;
            };
            let was = held.load(Ordering::Relaxed);
            let now = mouse_step(&t, was, down(t.vk as u16), mods);
            held.store(now, Ordering::Relaxed);
            let at = first + i;
            if at >= VOICE_SLOTS {
                if now && !was {
                    fire_toggle(at - VOICE_SLOTS);
                }
            } else {
                if now != was {
                    super::wake();
                }
                any |= now;
            }
        }
        any
    }

    /// Un bouton de souris choisi est retenu comme tenu (lecture sans effet).
    pub fn mouse_held(slots: std::ops::Range<usize>) -> bool {
        MOUSE_HELD[slots].iter().any(|h| h.load(Ordering::Relaxed))
    }

    /// Boutons de souris à surveiller (le reste des cases est vidé) ; un
    /// changement de bouton remet à zéro l'état « tenu ».
    pub fn set_mouse(t: &Slots) {
        for ((slot, held), t) in MOUSE.iter().zip(&MOUSE_HELD).zip(t) {
            let new = pack_opt(t);
            if slot.swap(new, Ordering::Relaxed) != new {
                held.store(false, Ordering::Relaxed);
            }
        }
    }

    /// La touche de code virtuel `vk` est tenue à cet instant (choix du
    /// raccourci : egui ne distingue ni le pavé numérique de la rangée du
    /// haut, ni la place d'une touche de ponctuation selon la disposition).
    pub fn key_down(vk: u32) -> bool {
        u16::try_from(vk).is_ok_and(down)
    }

    /// Caractère (en majuscule) que donne la touche de code `vk` dans la
    /// disposition en cours, pour l'afficher ; `None` si elle n'en donne pas.
    pub fn vk_char(vk: u32) -> Option<char> {
        // SAFETY: MapVirtualKeyW ne prend que deux entiers.
        let c = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) };
        // Le bit de poids fort signale une touche morte (accent) : son caractère reste lisible.
        char::from_u32(c & 0x7FFF_FFFF).filter(|c| !c.is_control() && !c.is_whitespace()).map(|c| c.to_uppercase().next().unwrap_or(c))
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: pour WH_KEYBOARD_LL et HC_ACTION, Windows garantit que
            // `lparam` pointe un KBDLLHOOKSTRUCT valide le temps de l'appel ;
            // on n'en lit qu'un champ, sans le garder.
            let vk = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode };
            let mut changed = false;
            for (i, ((slot, pressed), at)) in TARGETS.iter().zip(&PRESSED).zip(&PRESS_AT).enumerate() {
                let was = pressed.load(Ordering::Relaxed);
                let Some(t) = unpack(slot.load(Ordering::Relaxed)) else { continue };
                // Bascule (cases après le vocal) : un front par appui, aucun si la
                // fenêtre de Ferrocord a le clavier (règle pure : `toggle_front`).
                let (state, fire) = if i >= VOICE_SLOTS { toggle_front(&t, wparam.0 as u32, vk, was, ours, mods) } else { (filter(&t, wparam.0 as u32, vk, was, mods), false) };
                if let Some(p) = state {
                    if p && !was {
                        at.store(now_ms(), Ordering::Relaxed);
                    }
                    pressed.store(p, Ordering::Relaxed);
                    changed |= p != was;
                    if fire {
                        fire_toggle(i - VOICE_SLOTS);
                    } else if i < VOICE_SLOTS && p != was {
                        super::wake();
                    }
                }
            }
            if changed {
                sync_timer();
            }
        }
        // SAFETY: les paramètres reçus sont transmis tels quels au crochet
        // suivant, comme l'exige Windows ; la frappe n'est jamais retenue.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// La fenêtre principale de Ferrocord a le clavier. Sans allocation ni verrou.
    fn ours() -> bool {
        // SAFETY: GetForegroundWindow ne prend aucun argument et ne touche à aucune mémoire de l'appelant.
        let front = unsafe { GetForegroundWindow() };
        crate::platform::caption::window() == Some(front)
    }

    /// Relâche un appui que l'état asynchrone dit fini (et qui dure depuis
    /// assez longtemps pour que cet état soit à jour).
    fn release_stale() {
        for (i, ((slot, pressed), at)) in TARGETS.iter().zip(&PRESSED).zip(&PRESS_AT).enumerate() {
            if let Some(t) = unpack(slot.load(Ordering::Relaxed))
                && pressed.load(Ordering::Relaxed)
                && stale(true, down(t.vk as u16), now_ms().saturating_sub(at.load(Ordering::Relaxed)))
            {
                pressed.store(false, Ordering::Relaxed);
                if i < VOICE_SLOTS {
                    super::wake();
                }
            }
        }
    }

    pub struct Hook {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    impl Hook {
        pub fn start(targets: Slots) -> Option<Hook> {
            // Les essais ne posent jamais de crochet réel.
            if cfg!(test) {
                return None;
            }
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
                        // Aucune minuterie au départ : `hook_proc` l'arme à l'enfoncement d'une case.
                        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                            if msg.message == WM_TIMER {
                                release_stale();
                                sync_timer();
                            }
                        }
                        let timer = TIMER.swap(0, Ordering::Relaxed);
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
    use super::super::ptt_keys::Slots;

    pub struct Hook;

    impl Hook {
        pub fn start(_targets: Slots) -> Option<Hook> {
            None
        }
    }

    pub fn mouse_pressed(_slots: std::ops::Range<usize>) -> bool {
        false
    }

    pub fn mouse_held(_slots: std::ops::Range<usize>) -> bool {
        false
    }

    pub fn set_mouse(_t: &Slots) {}

    pub fn key_down(_vk: u32) -> bool {
        false
    }

    pub fn vk_char(_vk: u32) -> Option<char> {
        None
    }
}

pub use imp::{key_down, vk_char, Hook};

/// Les cases voulues : celles du vocal puis les bascules de l'interface.
fn merge(voice: Targets, toggles: Toggles) -> Slots {
    std::array::from_fn(|i| if i < VOICE_SLOTS { voice[i] } else { toggles[i - VOICE_SLOTS] })
}

/// Cibles au clavier seulement (le crochet) et aux boutons de souris seulement
/// (lus par état asynchrone, sans crochet).
fn split(want: Slots) -> (Slots, Slots) {
    let mut kb = want;
    let mut mouse = want;
    for i in 0..want.len() {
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
/// nouvel essai à chaque image. `start` pose le crochet (double dans les essais).
fn resync<H>(hook: &mut Option<(Slots, Option<H>)>, kb: Slots, start: impl FnOnce(Slots) -> Option<H>) {
    if hook.as_ref().map_or([None; SLOTS], |h| h.0) == kb {
        return;
    }
    *hook = None;
    if kb.iter().any(Option::is_some) {
        *hook = Some((kb, start(kb)));
    }
}

/// Ce que veulent les deux propriétaires du crochet, et le crochet posé.
struct Shared {
    voice: Targets,
    toggles: Toggles,
    hook: Option<(Slots, Option<Hook>)>,
}

impl Shared {
    fn apply(&mut self) {
        let (kb, mouse) = split(merge(self.voice, self.toggles));
        imp::set_mouse(&mouse);
        resync(&mut self.hook, kb, Hook::start);
    }
}

static SHARED: std::sync::Mutex<Shared> = std::sync::Mutex::new(Shared { voice: [None; VOICE_SLOTS], toggles: [None; TOGGLE_SLOTS], hook: None });

fn with_shared(f: impl FnOnce(&mut Shared)) {
    if let Ok(mut s) = SHARED.lock() {
        f(&mut s);
    }
}

/// Touches voulues par le vocal (appui-pour-parler, appui-pour-couper) : le
/// crochet reste posé tant que les bascules de l'interface en veulent une.
pub(super) fn sync_voice(want: Targets) {
    with_shared(|s| {
        s.voice = want;
        s.apply();
    });
}

/// Touches voulues par l'interface pour ses deux bascules globales.
pub(super) fn sync_toggles(want: Toggles) {
    with_shared(|s| {
        s.toggles = want;
        s.apply();
    });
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
    fn a_front_wakes_the_ui_from_another_thread_without_a_lock() {
        let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = Reveil::new().expect("fil du réveil");
        let n2 = n.clone();
        r.regler(std::sync::Arc::new(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        }));
        // Même verrou du rappel tenu : un front (crochet) ne l'attend pas.
        let tenu = r.commun.rappel.lock().unwrap();
        let t = std::time::Instant::now();
        r.signaler();
        assert!(t.elapsed() < std::time::Duration::from_millis(50), "un front ne doit rien attendre");
        drop(tenu);
        let fin = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while n.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < fin {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    fn key(vk: u32) -> Option<Target> {
        Some(Target { vk, ctrl: false, alt: false, shift: false })
    }

    /// Cases du vocal à vide, bascules à vide.
    const NO_VOICE: Targets = [None; VOICE_SLOTS];
    const NO_TOGGLE: Toggles = [None; TOGGLE_SLOTS];

    fn toggles(at: usize, t: Option<Target>) -> Toggles {
        let mut w = NO_TOGGLE;
        w[at] = t;
        w
    }

    #[test]
    fn mouse_targets_never_get_a_keyboard_hook() {
        let (k, mouse) = (key(0x56), key(0x05));
        let mut voice = NO_VOICE;
        (voice[0], voice[1]) = (k, mouse);
        let mut kb = [None; SLOTS];
        kb[0] = k;
        let mut ms = [None; SLOTS];
        ms[1] = mouse;
        assert_eq!(split(merge(voice, NO_TOGGLE)), (kb, ms));
        // Une bascule sur un bouton de souris n'appelle pas de crochet non plus.
        let mut ms = [None; SLOTS];
        ms[VOICE_SLOTS] = mouse;
        assert_eq!(split(merge(NO_VOICE, toggles(0, mouse))), ([None; SLOTS], ms));
        let mut h: Option<(Slots, Option<u8>)> = None;
        let mut voice = NO_VOICE;
        voice[0] = mouse;
        resync(&mut h, split(merge(voice, toggles(0, mouse))).0, |_| Some(1));
        assert!(h.is_none());
    }

    /// Le crochet est partagé : posé tant que le vocal OU l'interface veut une touche,
    /// retiré quand plus personne n'en veut ; aucun crochet réel ici (`start` est un double).
    #[test]
    fn the_hook_stays_while_either_owner_wants_a_key() {
        let (v, m) = (key(0x56), key(0x4D));
        let starts = std::cell::Cell::new(0);
        let start = |_: Slots| {
            starts.set(starts.get() + 1);
            Some(())
        };
        let mut h: Option<(Slots, Option<()>)> = None;
        let want = |voice: Targets, toggles: Toggles| split(merge(voice, toggles)).0;
        let mut call = NO_VOICE;
        call[0] = v;
        // L'appel pose le crochet, la bascule globale vient s'y ajouter : un seul crochet, remplacé.
        resync(&mut h, want(call, NO_TOGGLE), start);
        assert!(h.is_some());
        resync(&mut h, want(call, toggles(0, m)), start);
        assert_eq!(starts.get(), 2, "remplacé pour ajouter la case");
        // Même demande : rien n'est refait.
        resync(&mut h, want(call, toggles(0, m)), start);
        assert_eq!(starts.get(), 2);
        // L'appel finit alors qu'une bascule globale reste : crochet gardé (avec la seule bascule).
        resync(&mut h, want(NO_VOICE, toggles(0, m)), start);
        let mut only = [None; SLOTS];
        only[VOICE_SLOTS] = m;
        assert!(h.as_ref().is_some_and(|h| h.0 == only), "gardé pour la bascule");
        // Plus personne : retiré.
        resync(&mut h, want(NO_VOICE, NO_TOGGLE), start);
        assert!(h.is_none(), "retiré quand plus personne n'en veut");
        // Une bascule seule, sans appel, pose bien le crochet ; la dernière aussi (tableau de sons).
        resync(&mut h, want(NO_VOICE, toggles(TOGGLE_SLOTS - 1, m)), start);
        assert!(h.is_some());
    }

    /// La voix prioritaire a sa propre case, après l'appui-pour-couper : posée avec le vocal, elle
    /// remplit la case 3 du crochet et ne gêne ni l'appui-pour-parler ni les bascules.
    #[test]
    fn the_priority_key_has_its_own_slot() {
        let p = key(0x50);
        let mut voice = NO_VOICE;
        voice[PRIORITY] = p;
        let slots = merge(voice, toggles(4, key(0x4D)));
        assert_eq!(slots[PRIORITY], p);
        assert_eq!(slots[VOICE_SLOTS + 4], key(0x4D));
        assert_eq!(slots[..3], [None; 3]);
        assert_eq!(PRIORITY, VOICE_SLOTS - 1, "la voix prioritaire est la dernière case du vocal");
    }

    /// Les fronts des bascules se comptent sans verrou et se reprennent à zéro, pour chacune des cinq.
    #[test]
    fn toggle_fronts_are_counted_and_taken_once() {
        let _lock = super::super::toggle_test_lock();
        let _ = take_toggles();
        simulate_toggle(0);
        simulate_toggle(0);
        simulate_toggle(1);
        simulate_toggle(4);
        simulate_toggle(3);
        simulate_toggle(3);
        simulate_toggle(3);
        assert_eq!(take_toggles(), [2, 1, 0, 3, 1]);
        assert_eq!(take_toggles(), [0; TOGGLE_SLOTS]);
    }
}

