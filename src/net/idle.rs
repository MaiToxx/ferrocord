//! Statut « inactif » automatique (F2) : comme le client de bureau, la
//! présence passe en inactif après dix minutes sans clavier ni souris sur
//! cet ordinateur, et revient au premier geste. Deux seuils, comme chez
//! Discord : au délai d'inactivité des notifications push du compte (réglage
//! synchronisé, dix minutes au plus), la présence devient « absente » (`afk`
//! de l'op 3 : Discord envoie alors les notifications au téléphone) sans
//! changer de statut ; à dix minutes, le statut passe à « inactif ».
//!
//! Le verrouillage de la session Windows rend tout de suite absent et
//! inactif (personne devant l'écran), sauf pendant un appel : en appel, on
//! n'est jamais ni absent ni inactif, même sans geste.
//!
//! Aucune requête : la tâche lit, à un rythme lent et hors du fil
//! d'interface, l'horloge de dernière entrée de Windows
//! (`GetLastInputInfo`, valable pour toute la session de l'utilisateur, pas
//! seulement pour la fenêtre de Ferrocord) et l'état de verrouillage. Elle
//! n'envoie un événement, donc ne réveille l'interface, qu'aux transitions ;
//! au repos, rien n'est redessiné. La présence part ensuite par l'op 3
//! documentée (« Update Presence » : `since`, `status`, `afk`), à travers
//! le même garde-fou que les jeux ([`super::games::PresenceGate`]).

use super::Out;
use crate::state::activity::{ActivityEvent, IdleCfg};
use crate::state::Event;
use std::time::{Duration, Instant};

/// Délai d'inactivité du client de bureau de Discord (dix minutes).
pub const IDLE_AFTER: Duration = Duration::from_secs(600);
/// Plus petit délai d'absence admis : le client officiel ne propose rien en dessous d'une minute.
const AFK_MIN: Duration = Duration::from_secs(60);
/// Rythme de lecture de l'horloge de dernière entrée.
pub(super) const POLL_EVERY: Duration = Duration::from_secs(20);

/// Ce qui a changé à un relevé : `away` (`Some(true)` : absent, `Some(false)` :
/// de retour) et `idle` (`Some(Some(d))` : inactif depuis `d`, `Some(None)` :
/// de retour). `None` : rien de nouveau.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub(super) away: Option<bool>,
    pub(super) idle: Option<Option<Duration>>,
}

/// Seuils d'un relevé.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// Absent après ce délai sans geste.
    pub(super) afk_after: Duration,
    /// Inactif après ce délai sans geste.
    pub(super) idle_after: Duration,
    /// En appel : ni absent ni inactif.
    pub(super) in_call: bool,
}

impl Limits {
    /// Seuils pour la configuration du magasin : le délai du compte reste entre une minute
    /// (une valeur nulle rendrait « absent » 20 s après chaque geste) et l'inactivité.
    pub(super) fn of(cfg: IdleCfg) -> Limits {
        Limits { afk_after: Duration::from_secs(u64::from(cfg.afk_after_s)).clamp(AFK_MIN, IDLE_AFTER), idle_after: IDLE_AFTER, in_call: cfg.in_call }
    }
}

/// Suit l'horloge de dernière entrée d'un relevé à l'autre. Elle n'est
/// jamais soustraite (elle reboucle tous les 49 jours) : seule compte la
/// durée pendant laquelle elle n'a pas changé.
pub(super) struct IdleWatch {
    tick: Option<u32>,
    /// Premier relevé où `tick` avait cette valeur.
    since: Instant,
    locked: bool,
    away: bool,
    idle: bool,
}

impl IdleWatch {
    pub(super) fn new(now: Instant) -> Self {
        IdleWatch { tick: None, since: now, locked: false, away: false, idle: false }
    }

    /// De retour : l'absence et l'inactivité en cours cessent.
    fn back(&mut self) -> Change {
        Change { away: std::mem::take(&mut self.away).then_some(false), idle: std::mem::take(&mut self.idle).then_some(None) }
    }

    /// Relevé `tick` fait à `now`, session `locked` ou non.
    pub(super) fn step(&mut self, tick: u32, locked: bool, now: Instant, limits: Limits) -> Change {
        let first = self.tick.is_none();
        let gesture = !first && self.tick != Some(tick);
        // Le déverrouillage est lui-même un geste (le mot de passe ou le visage), que l'horloge d'entrée ne montre pas toujours.
        let unlocked = std::mem::replace(&mut self.locked, locked) && !locked;
        self.tick = Some(tick);
        if gesture || unlocked {
            self.since = now;
            return self.back();
        }
        if first {
            self.since = now;
        }
        if limits.in_call {
            // Le temps d'un appel ne compte pas comme une absence ; ce qui est déjà acquis reste jusqu'au prochain geste.
            if !self.away && !self.idle {
                self.since = now;
            }
            return Change::default();
        }
        let mut change = Change::default();
        let quiet = now.saturating_duration_since(self.since);
        if locked {
            // Personne devant l'écran : absent et inactif tout de suite, depuis l'instant du verrouillage.
            if !self.away {
                self.away = true;
                change.away = Some(true);
            }
            if !self.idle {
                self.idle = true;
                change.idle = Some(Some(Duration::ZERO));
            }
            return change;
        }
        if !self.away && quiet >= limits.afk_after.min(limits.idle_after) {
            self.away = true;
            change.away = Some(true);
        }
        if !self.idle && quiet >= limits.idle_after {
            // Inactif implique absent, même si les seuils sont confondus.
            if !self.away {
                self.away = true;
                change.away = Some(true);
            }
            self.idle = true;
            change.idle = Some(Some(quiet));
        }
        change
    }
}

/// Tâche de fond : un relevé par [`POLL_EVERY`], un événement par transition.
/// S'arrête d'elle-même là où le système ne donne pas l'horloge.
pub(super) async fn idle_task(out: Out, cfg: tokio::sync::watch::Receiver<IdleCfg>) {
    let mut watch = IdleWatch::new(Instant::now());
    loop {
        // Appels Win32 (le service de session peut tarder) : hors du fil asynchrone.
        let read = tokio::task::spawn_blocking(|| (crate::platform::idle::last_input_tick(), crate::platform::idle::session_locked())).await;
        let Ok((tick, locked)) = read else { return };
        let Some(tick) = tick else { return };
        let limits = Limits::of(*cfg.borrow());
        let change = watch.step(tick, locked, Instant::now(), limits);
        if let Some(away) = change.away {
            out.send(Event::Activity(ActivityEvent::Away(away)));
        }
        match change.idle {
            Some(Some(quiet)) => {
                let since = chrono::Utc::now().timestamp_millis() - i64::try_from(quiet.as_millis()).unwrap_or(0);
                out.send(Event::Activity(ActivityEvent::Idle(Some(since))));
            }
            Some(None) => out.send(Event::Activity(ActivityEvent::Idle(None))),
            None => {}
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn limits(afk: u64, in_call: bool) -> Limits {
        Limits { afk_after: S(afk), idle_after: S(600), in_call }
    }

    fn away(on: bool) -> Change {
        Change { away: Some(on), idle: None }
    }

    #[test]
    fn idle_after_the_delay_and_back_on_input() {
        let t0 = Instant::now();
        let l = limits(600, false);
        let mut w = IdleWatch::new(t0);
        assert_eq!(w.step(100, false, t0, l), Change::default());
        assert_eq!(w.step(100, false, t0 + S(300), l), Change::default());
        // Un geste remet le compte à zéro.
        assert_eq!(w.step(250, false, t0 + S(320), l), Change::default());
        assert_eq!(w.step(250, false, t0 + S(900), l), Change::default());
        // Seuils confondus : absent et inactif ensemble.
        assert_eq!(w.step(250, false, t0 + S(920), l), Change { away: Some(true), idle: Some(Some(S(600))) });
        // Une seule annonce tant que rien ne bouge.
        assert_eq!(w.step(250, false, t0 + S(4000), l), Change::default());
        // Retour, y compris quand l'horloge a rebouclé (valeur plus petite).
        assert_eq!(w.step(3, false, t0 + S(4020), l), Change { away: Some(false), idle: Some(None) });
        assert_eq!(w.step(3, false, t0 + S(4040), l), Change::default());
    }

    /// Deux seuils : `afk` au délai du compte sans changer de statut, inactif plus tard, retour au geste.
    #[test]
    fn away_first_then_idle_then_back() {
        let t0 = Instant::now();
        let l = limits(120, false);
        let mut w = IdleWatch::new(t0);
        assert_eq!(w.step(1, false, t0, l), Change::default());
        assert_eq!(w.step(1, false, t0 + S(100), l), Change::default());
        assert_eq!(w.step(1, false, t0 + S(130), l), away(true), "absent, pas encore inactif");
        assert_eq!(w.step(1, false, t0 + S(400), l), Change::default());
        assert_eq!(w.step(1, false, t0 + S(610), l), Change { away: None, idle: Some(Some(S(610))) });
        assert_eq!(w.step(2, false, t0 + S(620), l), Change { away: Some(false), idle: Some(None) });
    }

    /// Un geste entre les deux seuils ne fait que lever l'absence.
    #[test]
    fn a_gesture_between_the_thresholds_only_clears_away() {
        let t0 = Instant::now();
        let l = limits(120, false);
        let mut w = IdleWatch::new(t0);
        w.step(1, false, t0, l);
        assert_eq!(w.step(1, false, t0 + S(130), l), away(true));
        assert_eq!(w.step(9, false, t0 + S(150), l), away(false));
        assert_eq!(w.step(9, false, t0 + S(200), l), Change::default());
    }

    #[test]
    fn locking_the_session_goes_idle_at_once() {
        let t0 = Instant::now();
        let l = limits(600, false);
        let mut w = IdleWatch::new(t0);
        w.step(1, false, t0, l);
        // Verrouillé après une minute : inactif tout de suite, depuis cet instant.
        assert_eq!(w.step(1, true, t0 + S(60), l), Change { away: Some(true), idle: Some(Some(Duration::ZERO)) });
        assert_eq!(w.step(1, true, t0 + S(80), l), Change::default(), "une seule annonce");
        // Déverrouillé : de retour, même si l'horloge d'entrée n'a pas bougé.
        assert_eq!(w.step(1, false, t0 + S(100), l), Change { away: Some(false), idle: Some(None) });
        assert_eq!(w.step(1, false, t0 + S(120), l), Change::default());
    }

    /// Une session déjà verrouillée au premier relevé est inactive aussi.
    #[test]
    fn a_session_locked_from_the_start_is_idle() {
        let t0 = Instant::now();
        let mut w = IdleWatch::new(t0);
        assert_eq!(w.step(1, true, t0, limits(600, false)), Change { away: Some(true), idle: Some(Some(Duration::ZERO)) });
    }

    /// Jamais absent ni inactif pendant un appel : ni au verrouillage, ni après des minutes sans geste.
    #[test]
    fn never_away_or_idle_in_a_call() {
        let t0 = Instant::now();
        let call = limits(120, true);
        let mut w = IdleWatch::new(t0);
        w.step(1, false, t0, call);
        assert_eq!(w.step(1, true, t0 + S(30), call), Change::default(), "verrouillage en appel : rien");
        assert_eq!(w.step(1, false, t0 + S(40), call), Change::default());
        assert_eq!(w.step(1, false, t0 + S(5000), call), Change::default(), "ni sans geste pendant l'appel");
        // L'appel fini, le compte repart de zéro : rien tout de suite, absent après le délai.
        let free = limits(120, false);
        assert_eq!(w.step(1, false, t0 + S(5010), free), Change::default());
        assert_eq!(w.step(1, false, t0 + S(5140), free), away(true));
    }

    /// Un appel qui commence alors qu'on est déjà absent ne lève rien : le prochain geste le fait.
    #[test]
    fn a_call_does_not_clear_an_existing_absence() {
        let t0 = Instant::now();
        let mut w = IdleWatch::new(t0);
        w.step(1, false, t0, limits(120, false));
        assert_eq!(w.step(1, false, t0 + S(130), limits(120, false)), away(true));
        assert_eq!(w.step(1, false, t0 + S(900), limits(120, true)), Change::default());
        assert_eq!(w.step(2, false, t0 + S(910), limits(120, true)), away(false));
    }

    /// Le délai du compte reste entre une minute et l'inactivité automatique.
    #[test]
    fn the_account_delay_is_capped_at_the_idle_delay() {
        let of = |s| Limits::of(IdleCfg { afk_after_s: s, in_call: false });
        assert_eq!(of(60).afk_after, S(60));
        assert_eq!(of(3600).afk_after, IDLE_AFTER);
        assert_eq!(of(0).afk_after, AFK_MIN, "une valeur nulle du compte ne rend pas absent aussitôt");
        assert_eq!(of(30).afk_after, AFK_MIN);
        assert_eq!(of(60).idle_after, IDLE_AFTER);
    }
}
