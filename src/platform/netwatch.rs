//! Retour du réseau et sortie de veille (audit 2, lot L06).
//!
//! Sans signal du système, une passerelle ou un chargement d'image en échec
//! n'est retenté qu'à l'échéance de son attente (jusqu'à 60 s pour la
//! passerelle, 10 min pour les images), même quand le réseau est revenu
//! depuis longtemps. Windows prévient : une adresse IP qui apparaît
//! (`NotifyUnicastIpAddressChange`, iphlpapi) et la sortie de veille
//! (`PowerRegisterSuspendResumeNotification`, powrprof). Les deux sont
//! abonnés une fois pour tout le processus, à la première écoute ; les
//! écouteurs sont des fonctions courtes (réveiller une tâche, envoyer un
//! message), appelées sur un fil du système.
//!
//! Choix du signal d'adresse plutôt que du changement de connectivité
//! (`NotifyNetworkConnectivityHintChange`) ou d'interface
//! (`NotifyIpInterfaceChange`, présente depuis Vista) : seule la première est
//! une API de Windows 10 2004 au moins, et l'apparition d'une adresse est le
//! signal le plus proche d'un réseau utilisable. Le signal d'adresse, importé
//! statiquement (raw-dylib), couvre une carte réseau ou le Wi-Fi
//! qui revient. Une panne de box ou de fournisseur qui se termine sans
//! changement d'adresse n'est pas signalée : l'attente de reconnexion suit
//! alors son cours normal.
//!
//! Ailleurs que sous Windows, rien n'est abonné : les attentes restent celles
//! d'avant.

use std::sync::{Arc, Mutex, Weak};

/// Fonction appelée au retour du réseau ou à la sortie de veille.
pub type Listener = Arc<dyn Fn() + Send + Sync>;

/// Écouteurs vivants : l'abonnement se défait en lâchant le [`Listener`].
struct Registry(Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>);

impl Registry {
    const fn new() -> Self {
        Registry(Mutex::new(Vec::new()))
    }

    fn add(&self, f: impl Fn() + Send + Sync + 'static) -> Listener {
        let l: Listener = Arc::new(f);
        let mut all = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&l));
        l
    }

    #[cfg(any(windows, test))]
    fn fire(&self) {
        let alive: Vec<Listener> = {
            let mut all = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            all.retain(|w| w.strong_count() > 0);
            all.iter().filter_map(Weak::upgrade).collect()
        };
        for l in alive {
            l();
        }
    }
}

static GLOBAL: Registry = Registry::new();

/// Écoute le retour du réseau et la sortie de veille tant que le résultat vit.
pub fn listen(f: impl Fn() + Send + Sync + 'static) -> Listener {
    let l = GLOBAL.add(f);
    subscribe_once();
    l
}

/// Coupe les vrais signaux du système pour le processus : les essais de bout
/// en bout (`tests/support`) l'appellent, un changement d'adresse réel (VPN,
/// carte virtuelle, adresse IPv6 temporaire) ne devant ni remettre le recul à
/// zéro ni ajouter un battement dans des essais qui comptent les envois.
pub fn silence_system() {
    SILENCED.store(true, std::sync::atomic::Ordering::SeqCst);
}

static SILENCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Signal venu du système, sans les rafales.
#[cfg(windows)]
fn from_system() {
    if SILENCED.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    /// Une adresse IPv4 et plusieurs IPv6 arrivent ensemble : au plus un
    /// signal par `BURST`.
    const BURST: std::time::Duration = std::time::Duration::from_millis(300);
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = std::time::Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < BURST) {
            return;
        }
        *last = Some(now);
    }
    GLOBAL.fire();
}

#[cfg(not(windows))]
fn subscribe_once() {}

#[cfg(windows)]
fn subscribe_once() {
    // Sous les essais de la bibliothèque (bancs d'images, interface), aucun
    // abonnement réel : le processus d'essai ne doit pas suivre le réseau.
    if cfg!(test) {
        return;
    }
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        // Un échec d'abonnement n'est pas une erreur : les attentes d'avant restent.
        let _ = sys::subscribe();
    });
}

/// Liaisons minimales (raw-dylib : aucune bibliothèque d'import à fournir),
/// seul `unsafe` du module. Seul Windows 64 bits : les rappels reçoivent
/// leurs arguments par pointeur ou entier, jamais une structure par valeur.
#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    /// `MibAddInstance` : une adresse vient d'apparaître.
    const ADD_INSTANCE: u32 = 1;
    /// `PBT_APMRESUMEAUTOMATIC`, `PBT_APMRESUMESUSPEND`.
    const RESUME_AUTOMATIC: u32 = 0x12;
    const RESUME_SUSPEND: u32 = 0x7;
    /// `DEVICE_NOTIFY_CALLBACK`.
    const NOTIFY_CALLBACK: u32 = 2;

    type IpCallback = unsafe extern "system" fn(*const c_void, *const c_void, u32);
    type PowerCallback = unsafe extern "system" fn(*const c_void, u32, *const c_void) -> u32;

    #[repr(C)]
    struct Subscribe {
        callback: PowerCallback,
        context: *const c_void,
    }

    #[link(name = "iphlpapi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NotifyUnicastIpAddressChange(family: u16, callback: IpCallback, context: *const c_void, initial: u8, handle: *mut *mut c_void) -> u32;
    }

    #[link(name = "powrprof", kind = "raw-dylib")]
    unsafe extern "system" {
        fn PowerRegisterSuspendResumeNotification(flags: u32, recipient: *const c_void, handle: *mut *mut c_void) -> u32;
    }

    unsafe extern "system" fn on_address(_: *const c_void, _row: *const c_void, kind: u32) {
        if kind == ADD_INSTANCE {
            super::from_system();
        }
    }

    unsafe extern "system" fn on_power(_: *const c_void, kind: u32, _: *const c_void) -> u32 {
        if kind == RESUME_AUTOMATIC || kind == RESUME_SUSPEND {
            super::from_system();
        }
        0
    }

    /// Abonne les deux signaux pour la vie du processus. `true` si au moins un l'est.
    pub(super) fn subscribe() -> bool {
        if cfg!(not(target_pointer_width = "64")) {
            return false;
        }
        let mut address: *mut c_void = std::ptr::null_mut();
        // SAFETY: `on_address` a la signature attendue ; le contexte est nul et
        // inutilisé ; `address` est un emplacement valide pour le descripteur,
        // jamais fermé (abonnement du processus entier).
        let a = unsafe { NotifyUnicastIpAddressChange(0, on_address, std::ptr::null(), 0, &mut address) } == 0;
        // Les paramètres d'abonnement restent valides pour toute la vie du processus.
        let params = Box::into_raw(Box::new(Subscribe { callback: on_power, context: std::ptr::null() }));
        let mut power: *mut c_void = std::ptr::null_mut();
        // SAFETY: `params` vit autant que le processus (jamais libéré) ;
        // `on_power` a la signature attendue ; `power` est un emplacement
        // valide, jamais fermé.
        let p = unsafe { PowerRegisterSuspendResumeNotification(NOTIFY_CALLBACK, params.cast(), &mut power) } == 0;
        a || p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn listeners_are_called_until_dropped() {
        // Registre à part : le global réveillerait les autres essais du processus.
        let registry = Registry::new();
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        let l = registry.add(move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        registry.fire();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(l);
        registry.fire();
        assert_eq!(n.load(Ordering::SeqCst), 1, "écouteur lâché : plus appelé");
    }
}
