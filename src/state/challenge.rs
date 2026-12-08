//! Le défi de vérification (captcha) en attente de la personne : UN SEUL pour
//! toute l'application, lié à son action (la cible), à son numéro de requête et
//! à la session qui l'a vu naître. Changer de compte, se déconnecter ou fermer
//! l'écran de connexion le jette ; passé 300 s il n'est plus rejouable.
//!
//! Rien ici ne résout quoi que ce soit : la réponse vient de la fenêtre de
//! vérification (`ui::captcha`), tapée par la personne.

use crate::net::captcha::{Challenge, Solution, Solved};
use super::event::Event;
use std::time::Instant;

/// L'action qui a reçu le défi. Liste fermée : seules ces actions sont rejouées.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Connexion par mot de passe.
    Login,
    /// Échange du ticket de la connexion par QR code.
    Qr,
    /// Rejoindre un serveur par ce code d'invitation.
    Invite { code: String },
    /// Demande d'ami envoyée à ce nom d'utilisateur (ou identifiant).
    Friend { name: String },
    /// Demande d'ami acceptée.
    Accept { user_id: u64 },
    /// Ouverture d'un message privé avec cette personne.
    Dm { user_id: u64 },
}

/// Un défi attendu, avec son action.
#[derive(Debug)]
pub struct Pending {
    pub target: Target,
    /// Numéro de la requête qui l'a reçu (rejouée par ce numéro, une seule fois).
    pub request: u64,
    pub challenge: Challenge,
}

/// Pourquoi une réponse n'est pas rejouée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    /// Plus de défi en attente pour cette action (jeté, remplacé, déjà rejoué).
    Missing,
    /// Les 300 s sont passées.
    Expired,
    /// Réponse hors des formes admises.
    Invalid,
}

/// Réseau -> interface : un défi posé à une écriture rejouable.
#[derive(Debug)]
pub enum ChallengeEvent {
    /// Discord demande une vérification : la personne peut la résoudre.
    Offer(Pending),
    /// Le geste rejoué est refusé à nouveau : rien n'est redemandé.
    Again { target: Target, request: u64 },
}

#[derive(Debug, Default)]
pub struct ChallengeSlot {
    pending: Option<Pending>,
    next: u64,
}

impl ChallengeSlot {
    /// Un numéro de requête pour une action de l'interface (connexion, QR).
    pub fn next_request(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Prend ce défi s'il n'y en a pas déjà un qui attend ; `false` : refusé
    /// (l'action garde alors son comportement d'avant : « faites-le dans
    /// l'application officielle »). Un défi expiré ne bloque personne.
    pub fn offer(&mut self, pending: Pending, now: Instant) -> bool {
        if self.pending.as_ref().is_some_and(|p| p.challenge.expired_at(now)) {
            self.pending = None;
        }
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(pending);
        true
    }

    pub fn pending(&self) -> Option<&Pending> {
        self.pending.as_ref()
    }

    pub fn is_pending_for(&self, target: &Target) -> bool {
        self.pending.as_ref().is_some_and(|p| p.target == *target)
    }

    /// Jette le défi expiré et le rend (l'action est alors refusée avec son message).
    pub fn expire(&mut self, now: Instant) -> Option<Pending> {
        if self.pending.as_ref().is_some_and(|p| p.challenge.expired_at(now)) { self.pending.take() } else { None }
    }

    /// Jette le défi (changement de session, écran quitté, annulation).
    pub fn clear(&mut self) -> Option<Pending> {
        self.pending.take()
    }

    /// Consomme le défi de cette action avec la réponse de la personne : une
    /// seule fois. Mauvaise action ou mauvais numéro : rien n'est touché.
    pub fn solve(&mut self, target: &Target, request: u64, solution: String, now: Instant) -> Result<Solved, Gone> {
        if !self.pending.as_ref().is_some_and(|p| p.target == *target && p.request == request) {
            return Err(Gone::Missing);
        }
        let Some(pending) = self.pending.take() else { return Err(Gone::Missing) };
        if pending.challenge.expired_at(now) {
            return Err(Gone::Expired);
        }
        let solution = Solution::new(solution).ok_or(Gone::Invalid)?;
        Ok(Solved::new(pending.challenge, solution))
    }
}

impl super::Store {
    /// Le défi d'une écriture est annulé, expiré, refusé à nouveau ou sans fenêtre : l'action prend
    /// son repli d'avant (« à faire dans l'application officielle »). La connexion et le QR code
    /// le disent eux-mêmes.
    pub fn challenge_abandoned(&mut self, target: &Target, _request: u64, _expired: bool) {
        use super::relations::{RelationsAction, RelationsEvent};
        use super::servers::{Failure, ServerAction, ServerEvent};
        let event = match target {
            Target::Invite { .. } => Event::Servers(ServerEvent::Failed { action: ServerAction::Join, failure: Failure::Captcha }),
            Target::Friend { .. } => Event::Relations(RelationsEvent::Captcha { action: RelationsAction::AddFriend }),
            Target::Accept { .. } => Event::Relations(RelationsEvent::Captcha { action: RelationsAction::Accept }),
            Target::Dm { .. } => Event::Relations(RelationsEvent::Captcha { action: RelationsAction::OpenDm }),
            Target::Login | Target::Qr => return,
        };
        self.apply(event);
    }

    /// Un défi arrive du réseau.
    pub(super) fn apply_challenge(&mut self, event: ChallengeEvent) {
        match event {
            ChallengeEvent::Offer(pending) => {
                let (target, request) = (pending.target.clone(), pending.request);
                // Un défi déjà en attente : celui-ci ne peut pas s'afficher, repli d'avant.
                if !self.challenge.offer(pending, Instant::now()) {
                    self.challenge_abandoned(&target, request, false);
                }
            }
            ChallengeEvent::Again { target, request } => self.challenge_abandoned(&target, request, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn challenge(at: Instant) -> Challenge {
        Challenge::new_at("cle-de-site".into(), None, None, None, false, at).unwrap()
    }

    fn pending(target: Target, request: u64, at: Instant) -> Pending {
        Pending { target, request, challenge: challenge(at) }
    }

    #[test]
    fn only_one_challenge_waits_at_a_time() {
        let t0 = Instant::now();
        let mut slot = ChallengeSlot::default();
        assert!(slot.offer(pending(Target::Invite { code: "a".into() }, 1, t0), t0));
        assert!(!slot.offer(pending(Target::Dm { user_id: 2 }, 2, t0), t0), "le second est refusé");
        assert!(slot.is_pending_for(&Target::Invite { code: "a".into() }));
        assert!(!slot.is_pending_for(&Target::Dm { user_id: 2 }));
    }

    #[test]
    fn a_solution_is_taken_once_for_its_own_action_and_request() {
        let t0 = Instant::now();
        let mut slot = ChallengeSlot::default();
        let target = Target::Friend { name: "alice".into() };
        slot.offer(pending(target.clone(), 7, t0), t0);
        assert_eq!(slot.solve(&target, 8, "rep".into(), t0).unwrap_err(), Gone::Missing, "autre requête");
        assert_eq!(slot.solve(&Target::Qr, 7, "rep".into(), t0).unwrap_err(), Gone::Missing, "autre action");
        assert!(slot.solve(&target, 7, "rep".into(), t0).is_ok());
        assert_eq!(slot.solve(&target, 7, "rep".into(), t0).unwrap_err(), Gone::Missing, "jamais deux rejeux");
    }

    #[test]
    fn a_challenge_lives_300_seconds_from_its_arrival() {
        let t0 = Instant::now();
        let mut slot = ChallengeSlot::default();
        slot.offer(pending(Target::Login, 1, t0), t0);
        assert!(slot.expire(t0 + Duration::from_secs(299)).is_none());
        assert_eq!(slot.solve(&Target::Login, 1, "rep".into(), t0 + Duration::from_secs(300)).unwrap_err(), Gone::Expired);
        assert!(slot.pending().is_none());
        // Un défi expiré ne bloque pas le suivant.
        slot.offer(pending(Target::Login, 2, t0), t0);
        assert!(slot.offer(pending(Target::Qr, 3, t0 + Duration::from_secs(400)), t0 + Duration::from_secs(400)));
    }

    #[test]
    fn clearing_drops_the_challenge() {
        let t0 = Instant::now();
        let mut slot = ChallengeSlot::default();
        slot.offer(pending(Target::Qr, 1, t0), t0);
        assert!(slot.clear().is_some());
        assert_eq!(slot.solve(&Target::Qr, 1, "rep".into(), t0).unwrap_err(), Gone::Missing);
    }

    fn store_with(target: Target, request: u64) -> super::super::Store {
        let mut s = super::super::Store::new();
        let ev = ChallengeEvent::Offer(pending(target, request, Instant::now()));
        s.apply(Event::Challenge(ev));
        s
    }

    #[test]
    fn a_challenge_from_the_network_waits_for_the_person() {
        let target = Target::Invite { code: "abc".into() };
        let s = store_with(target.clone(), 4);
        assert_eq!(s.challenge.pending().map(|p| (p.target.clone(), p.request)), Some((target, 4)));
    }

    #[test]
    fn a_second_challenge_while_one_waits_takes_the_fallback_at_once() {
        use super::super::relations::{RelationsAction, RelationsNotice};
        let mut s = store_with(Target::Invite { code: "abc".into() }, 1);
        s.apply(Event::Challenge(ChallengeEvent::Offer(pending(Target::Friend { name: "alice".into() }, 2, Instant::now()))));
        assert!(s.challenge.is_pending_for(&Target::Invite { code: "abc".into() }), "le premier garde sa place");
        assert_eq!(s.relations.take_notice(), Some(RelationsNotice::Captcha { action: RelationsAction::AddFriend }));
    }

    #[test]
    fn every_replayable_action_has_its_old_fallback() {
        use super::super::relations::{RelationsAction, RelationsNotice};
        use super::super::servers::{Failure, ServerAction, ServerNotice};
        let mut s = super::super::Store::new();
        assert!(s.join_invite("abc"));
        s.challenge_abandoned(&Target::Invite { code: "abc".into() }, 1, false);
        assert_eq!(s.servers.take_notice(), Some(ServerNotice::Failed { action: ServerAction::Join, failure: Failure::Captcha }));
        assert!(!s.servers.pending(ServerAction::Join), "la jonction est terminée, une autre peut partir");
        for (target, action) in [
            (Target::Friend { name: "alice".into() }, RelationsAction::AddFriend),
            (Target::Accept { user_id: 5 }, RelationsAction::Accept),
            (Target::Dm { user_id: 5 }, RelationsAction::OpenDm),
        ] {
            s.challenge_abandoned(&target, 1, true);
            assert_eq!(s.relations.take_notice(), Some(RelationsNotice::Captcha { action }));
        }
        // La connexion et le QR code disent leur repli eux-mêmes.
        s.challenge_abandoned(&Target::Login, 1, false);
        s.challenge_abandoned(&Target::Qr, 1, false);
        assert_eq!(s.relations.take_notice(), None);
    }

    #[test]
    fn a_second_refusal_after_the_replay_takes_the_fallback_and_asks_nothing() {
        use super::super::relations::{RelationsAction, RelationsNotice};
        let mut s = super::super::Store::new();
        s.apply(Event::Challenge(ChallengeEvent::Again { target: Target::Accept { user_id: 9 }, request: 3 }));
        assert!(s.challenge.pending().is_none());
        assert_eq!(s.relations.take_notice(), Some(RelationsNotice::Captcha { action: RelationsAction::Accept }));
    }

    #[test]
    fn a_new_session_drops_the_waiting_challenge() {
        let mut s = store_with(Target::Dm { user_id: 3 }, 1);
        s.clear();
        assert!(s.challenge.pending().is_none());
    }

    #[test]
    fn an_invalid_solution_is_refused_without_keeping_the_challenge() {
        let t0 = Instant::now();
        let mut slot = ChallengeSlot::default();
        slot.offer(pending(Target::Login, 1, t0), t0);
        assert_eq!(slot.solve(&Target::Login, 1, "a b".into(), t0).unwrap_err(), Gone::Invalid);
    }
}
