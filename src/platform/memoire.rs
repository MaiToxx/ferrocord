//! Mémoire de travail rendue au système quand Ferrocord est en arrière-plan
//! (audit 2, lot L92).
//!
//! Un fil `ferrocord-memoire` dort (canal avec délai de [`CHECK_EVERY`]) et,
//! à chaque réveil, relit trois atomiques publiés par l'interface : dernière
//! entrée, fenêtre masquée depuis quand, appel en cours depuis quand. Il ne
//! réveille jamais l'interface. La décision est un cœur pur ([`Decider`], heure
//! en paramètre) ; seule la réduction elle-même (`EmptyWorkingSet`) est propre
//! à Windows.
//!
//! Seuils : choix de Ferrocord, à mesurer (docs/mesures.md, § Arrière-plan).
//! - fenêtre masquée depuis [`HIDDEN_AFTER`] (60 s), ou au premier plan sans
//!   entrée depuis [`IDLE_AFTER`] (300 s) : on réduit ;
//! - ensuite seulement si la mémoire de travail a regrossi de plus de
//!   [`REGROWTH`] (64 Mo) depuis le niveau stable qui suit la réduction
//!   précédente (relevé au tour suivant, pas juste après `EmptyWorkingSet`,
//!   où elle est au plus bas) ;
//! - en appel : une fois après [`CALL_AFTER`] (60 s d'appel, une fois les
//!   périphériques et les tampons stabilisés), puis seulement sur regrossissement ;
//! - jamais au premier plan récent : réduire une fenêtre qu'on utilise
//!   provoque une rafale de fautes de page à l'image suivante (en appel,
//!   [`CALL_QUIET`] sans entrée est exigé).

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
        OnceLock,
    },
    time::{Duration, Instant},
};

/// Intervalle de sommeil du fil.
pub const CHECK_EVERY: Duration = Duration::from_secs(10);
/// Fenêtre masquée depuis ce temps : réduction.
pub const HIDDEN_AFTER: Duration = Duration::from_secs(60);
/// Premier plan sans entrée depuis ce temps : réduction.
pub const IDLE_AFTER: Duration = Duration::from_secs(300);
/// Appel établi depuis ce temps : une réduction.
pub const CALL_AFTER: Duration = Duration::from_secs(60);
/// En appel, sans entrée depuis ce temps au moins (jamais au premier plan récent).
pub const CALL_QUIET: Duration = Duration::from_secs(10);
/// Regrossissement de la mémoire de travail qui autorise une nouvelle réduction.
pub const REGROWTH: u64 = 64 << 20;

/// Ce que le fil voit d'un instant : toutes les heures sont des durées depuis
/// le lancement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub now: Duration,
    pub hidden_since: Option<Duration>,
    pub last_input: Duration,
    pub call_since: Option<Duration>,
    /// Mémoire de travail du processus, en octets.
    pub working: u64,
}

/// Cœur de la décision : se souvient de la mémoire de travail qui a suivi la
/// dernière réduction et de l'appel pendant lequel une réduction a eu lieu.
#[derive(Debug, Default)]
pub struct Decider {
    /// Mémoire de travail de référence : relevée au tour qui suit une réduction.
    after_trim: Option<u64>,
    /// Une réduction vient d'avoir lieu : la référence est à relever au prochain tour.
    reference_due: bool,
    /// Début de l'appel pendant lequel on a déjà réduit.
    call_done_for: Option<Duration>,
}

impl Decider {
    /// Faut-il réduire la mémoire de travail maintenant ? L'appelant qui
    /// réduit vraiment dit ensuite [`Decider::trimmed`].
    pub fn decide(&mut self, v: &View) -> bool {
        if self.reference_due {
            // La mémoire de travail est retombée à son niveau stable : c'est d'elle
            // que se mesure le regrossissement, pas du minimum juste après la réduction.
            self.reference_due = false;
            self.after_trim = Some(v.working);
            return false;
        }
        let since = |t: Duration| v.now.saturating_sub(t);
        let quiet = since(v.last_input);
        let hidden = v.hidden_since.is_some_and(|t| since(t) >= HIDDEN_AFTER);
        let idle = v.hidden_since.is_none() && quiet >= IDLE_AFTER;
        let call = v.call_since.is_some_and(|t| self.call_done_for != Some(t) && since(t) >= CALL_AFTER) && quiet >= CALL_QUIET;
        if !(hidden || idle || call) {
            return false;
        }
        if self.after_trim.is_some_and(|w| v.working <= w.saturating_add(REGROWTH)) {
            return false;
        }
        if v.call_since.is_some() {
            self.call_done_for = v.call_since;
        }
        true
    }

    /// Une réduction vient d'avoir lieu : la référence de regrossissement
    /// sera relevée au prochain tour.
    pub fn trimmed(&mut self) {
        self.reference_due = true;
    }
}

const NONE: u64 = u64::MAX;
static LAST_INPUT: AtomicU64 = AtomicU64::new(0);
static HIDDEN_SINCE: AtomicU64 = AtomicU64::new(NONE);
static CALL_SINCE: AtomicU64 = AtomicU64::new(NONE);

fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    u64::try_from(base().elapsed().as_millis()).unwrap_or(NONE - 1)
}

/// L'interface a reçu une entrée (clavier, souris).
pub fn note_input() {
    LAST_INPUT.store(now_ms(), Ordering::Relaxed);
}

/// La fenêtre principale est masquée (ou réduite) ou revenue.
pub fn set_hidden(hidden: bool) {
    set_since(&HIDDEN_SINCE, hidden);
}

/// Un appel est établi ou fini.
pub fn set_call(in_call: bool) {
    set_since(&CALL_SINCE, in_call);
}

/// Pose l'heure de début au premier `true`, l'efface au `false`.
fn set_since(slot: &AtomicU64, on: bool) {
    if on {
        let _ = slot.compare_exchange(NONE, now_ms(), Ordering::Relaxed, Ordering::Relaxed);
    } else {
        slot.store(NONE, Ordering::Relaxed);
    }
}

fn view(working: u64) -> View {
    let ms = |a: &AtomicU64| Some(a.load(Ordering::Relaxed)).filter(|v| *v != NONE).map(Duration::from_millis);
    View { now: Duration::from_millis(now_ms()), hidden_since: ms(&HIDDEN_SINCE), last_input: Duration::from_millis(LAST_INPUT.load(Ordering::Relaxed)), call_since: ms(&CALL_SINCE), working }
}

/// Fil vivant : à sa chute, le fil s'arrête.
pub struct Guard {
    _tx: Sender<()>,
}

/// Lance le fil `ferrocord-memoire` (Windows seulement ; ailleurs rien).
pub fn start() -> Option<Guard> {
    #[cfg(windows)]
    {
        use std::sync::mpsc::{self, RecvTimeoutError};
        base();
        note_input();
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("ferrocord-memoire".into())
            .spawn(move || {
                let mut decider = Decider::default();
                loop {
                    match rx.recv_timeout(CHECK_EVERY) {
                        Err(RecvTimeoutError::Timeout) => {}
                        _ => return,
                    }
                    let Some(u) = crate::perf::memory::usage() else { continue };
                    if decider.decide(&view(u.working)) {
                        trim();
                        decider.trimmed();
                    }
                }
            })
            .ok()?;
        Some(Guard { _tx: tx })
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Rend les pages de travail inutilisées au système (elles reviennent à la demande).
#[cfg(windows)]
fn trim() {
    use windows::Win32::System::{ProcessStatus::EmptyWorkingSet, Threading::GetCurrentProcess};
    // SAFETY: GetCurrentProcess rend un pseudo-handle constant, valable pour
    // ce seul appel ; EmptyWorkingSet ne lit rien de la mémoire du processus.
    let _ = unsafe { EmptyWorkingSet(GetCurrentProcess()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;
    const MB: u64 = 1 << 20;

    fn view(now: u64, hidden: Option<u64>, input: u64, call: Option<u64>, working: u64) -> View {
        View { now: S(now), hidden_since: hidden.map(S), last_input: S(input), call_since: call.map(S), working }
    }

    /// Masquée : rien à 59 s, une réduction à 61 s, puis aucune sans regrossissement de 64 Mo
    /// au-delà du niveau stable relevé au tour suivant.
    #[test]
    fn hidden_window_trims_once_then_waits_for_regrowth() {
        let mut d = Decider::default();
        assert!(!d.decide(&view(159, Some(100), 90, None, 200 * MB)), "59 s");
        assert!(d.decide(&view(161, Some(100), 90, None, 200 * MB)), "61 s");
        d.trimmed();
        assert!(!d.decide(&view(171, Some(100), 90, None, 100 * MB)), "ce tour relève la référence");
        assert!(!d.decide(&view(180, Some(100), 90, None, 160 * MB)), "regrossi de 60 Mo seulement");
        assert!(!d.decide(&view(190, Some(100), 90, None, 164 * MB)), "exactement 64 Mo : pas plus");
        assert!(d.decide(&view(200, Some(100), 90, None, 165 * MB)), "plus de 64 Mo");
    }

    /// Une mémoire chaude (direct regardé sans entrée) qui remonte tout de suite
    /// après la réduction ne la redéclenche pas : la référence est le niveau stable.
    #[test]
    fn a_hot_working_set_after_trimming_is_not_trimmed_again() {
        let mut d = Decider::default();
        assert!(d.decide(&view(1000, None, 700, None, 300 * MB)));
        d.trimmed();
        assert!(!d.decide(&view(1010, None, 700, None, 180 * MB)), "référence 180 Mo");
        assert!(!d.decide(&view(1020, None, 700, None, 185 * MB)));
        assert!(d.decide(&view(1030, None, 700, None, 260 * MB)), "plus de 64 Mo au-dessus");
    }

    /// Au premier plan : jamais tant qu'une entrée est récente, après 300 s sans entrée.
    #[test]
    fn foreground_needs_five_quiet_minutes() {
        let mut d = Decider::default();
        assert!(!d.decide(&view(1000, None, 900, None, 300 * MB)), "100 s sans entrée");
        assert!(!d.decide(&view(1000, None, 701, None, 300 * MB)), "299 s");
        assert!(d.decide(&view(1000, None, 700, None, 300 * MB)), "300 s");
        // Réduite masquée, puis revenue : une entrée récente au premier plan ne déclenche rien.
        let mut d = Decider::default();
        assert!(d.decide(&view(161, Some(100), 90, None, 300 * MB)));
        d.trimmed();
        assert!(!d.decide(&view(170, None, 169, None, 300 * MB)));
        assert!(!d.decide(&view(180, None, 179, None, 500 * MB)));
    }

    /// En appel : une seule réduction à 60 s, puis seulement sur regrossissement ; un nouvel appel en refait une.
    #[test]
    fn call_trims_once() {
        let mut d = Decider::default();
        assert!(!d.decide(&view(159, None, 100, Some(100), 300 * MB)), "59 s d'appel");
        assert!(!d.decide(&view(161, None, 155, Some(100), 300 * MB)), "entrée il y a 6 s : premier plan récent");
        assert!(d.decide(&view(165, None, 100, Some(100), 300 * MB)), "60 s d'appel, calme");
        d.trimmed();
        assert!(!d.decide(&view(175, None, 100, Some(100), 120 * MB)), "référence 120 Mo");
        assert!(!d.decide(&view(180, None, 100, Some(100), 120 * MB)), "pas deux fois");
        assert!(!d.decide(&view(190, None, 100, Some(100), 150 * MB)));
        // Fin d'appel, puis un autre : la mémoire n'a pas regrossi, rien.
        assert!(!d.decide(&view(400, None, 395, None, 130 * MB)));
        assert!(!d.decide(&view(500, None, 395, Some(420), 130 * MB)), "pas de regrossissement");
        assert!(d.decide(&view(500, None, 395, Some(420), 200 * MB)), "regrossi : de nouveau permis");
    }

    /// Un appel fini et un autre commencé entre deux relevés : le nouveau a sa réduction.
    #[test]
    fn a_new_call_between_two_readings_gets_its_trim() {
        let mut d = Decider::default();
        assert!(d.decide(&view(165, None, 100, Some(100), 300 * MB)));
        d.trimmed();
        assert!(!d.decide(&view(175, None, 100, Some(100), 100 * MB)), "référence 100 Mo");
        assert!(!d.decide(&view(300, None, 100, Some(100), 300 * MB)), "même appel : déjà fait");
        assert!(d.decide(&view(400, None, 100, Some(310), 300 * MB)), "autre appel, sans relevé entre les deux");
    }

    #[test]
    fn publication_sets_and_clears_the_hidden_state() {
        let slot = AtomicU64::new(NONE);
        set_since(&slot, true);
        let first = slot.load(Ordering::Relaxed);
        assert_ne!(first, NONE);
        std::thread::sleep(Duration::from_millis(5));
        set_since(&slot, true);
        assert_eq!(slot.load(Ordering::Relaxed), first, "l'heure du début ne bouge pas");
        set_since(&slot, false);
        assert_eq!(slot.load(Ordering::Relaxed), NONE);
    }
}
