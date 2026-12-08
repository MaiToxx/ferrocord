// Adapté de Serein (crates/discord-api/src/restrictions.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Freins sur les codes d'erreur de restriction du compte (documentation
//! publique de Discord, « JSON Error Codes »). Quand Discord exige une
//! vérification du compte, continuer d'écrire est la conduite d'un client
//! douteux : ces codes retiennent donc ce qui est concerné, sans rien retenter.
//!
//! - 40002 et 40004 : le compte doit être vérifié ou est limité. Tout trafic
//!   authentifié s'arrête jusqu'à une reconnexion demandée par l'utilisateur
//!   ([`Restrictions::reset`]).
//! - 40003 : ouverture de MP trop rapide ; retenue le temps de `retry_after`
//!   (dix minutes à défaut, une heure au plus).
//! - 50007 : ce correspondant ne reçoit pas de messages ; le salon est noté et
//!   les envois suivants y sont refusés localement.
//!
//! Cœur pur : l'heure est passée en paramètre, les tables sont bornées.

use crate::state::Problem;
use reqwest::Method;
use std::{
    collections::{hash_map::DefaultHasher, VecDeque},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

/// 40003 sans `retry_after` utilisable : choix local prudent (Discord n'en documente aucun).
const OPENING_HOLD: Duration = Duration::from_secs(10 * 60);
/// Retenue la plus longue qu'un `retry_after` venu du serveur puisse déclencher.
const MAX_OPENING_HOLD: Duration = Duration::from_secs(60 * 60);
/// Routes retenues en même temps, au plus.
const MAX_HELD_ROUTES: usize = 16;
/// Salons notés injoignables, au plus.
const MAX_UNREACHABLE: usize = 64;
const OPEN_DM: &str = "/users/@me/channels";

#[derive(Default, Debug)]
pub(super) struct Restrictions {
    /// Restriction du compte entier : plus rien d'authentifié ne part.
    account: bool,
    /// Classe de route, instant de libération et raison.
    held: Vec<(u64, Instant, Problem)>,
    /// Salons qui ont répondu 50007, le plus ancien en tête.
    unreachable: VecDeque<u64>,
}

/// Une classe d'écriture : la méthode et la route, identifiants retirés.
fn route(method: &Method, path: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    method.hash(&mut hasher);
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    for part in path.split('/') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            part.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Le salon visé par la création d'un message.
fn message_channel(method: &Method, path: &str) -> Option<u64> {
    if method != Method::POST {
        return None;
    }
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    path.strip_prefix("/channels/")?.strip_suffix("/messages")?.parse().ok()
}

impl Restrictions {
    /// Le compte est-il à l'arrêt (40002 ou 40004) ?
    #[cfg(test)]
    pub(super) fn account_stopped(&self) -> bool {
        self.account
    }

    /// Reconnexion demandée par l'utilisateur : tout est levé. Rend `true` si
    /// quelque chose était retenu.
    pub(super) fn reset(&mut self) -> bool {
        let was = self.account || !self.held.is_empty() || !self.unreachable.is_empty();
        *self = Restrictions::default();
        was
    }

    /// Refuse, avant toute requête, ce qu'une réponse antérieure a retenu.
    pub(super) fn check(&mut self, method: &Method, path: &str, now: Instant) -> Result<(), Problem> {
        if self.account {
            return Err(Problem::AccountRestricted);
        }
        if method == Method::GET || method == Method::HEAD {
            return Ok(());
        }
        self.held.retain(|(_, until, _)| *until > now);
        let class = route(method, path);
        if let Some((_, _, why)) = self.held.iter().find(|(held, ..)| *held == class) {
            return Err(why.clone());
        }
        if message_channel(method, path).is_some_and(|c| self.unreachable.contains(&c)) {
            return Err(Problem::NotMessageable);
        }
        Ok(())
    }

    fn hold(&mut self, class: u64, until: Instant, why: Problem) {
        self.held.retain(|(held, ..)| *held != class);
        if self.held.len() == MAX_HELD_ROUTES {
            self.held.remove(0);
        }
        self.held.push((class, until, why));
    }

    /// Note le code d'erreur d'une requête refusée et rend le problème à
    /// annoncer pour elle, s'il en est un. Rien n'est jamais retenté.
    pub(super) fn rejected(&mut self, method: &Method, path: &str, code: Option<u64>, retry_after: Option<f64>, now: Instant) -> Option<Problem> {
        // Refus de sécurité du compte : lectures et écritures, sans reprise automatique.
        if matches!(code, Some(40002 | 40004)) {
            self.account = true;
            return Some(Problem::AccountRestricted);
        }
        if method == Method::GET || method == Method::HEAD {
            return None;
        }
        match code? {
            40003 => {
                let wait = retry_after
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .map_or(OPENING_HOLD, |s| Duration::from_secs_f64(s.min(MAX_OPENING_HOLD.as_secs_f64())));
                self.hold(route(&Method::POST, OPEN_DM), now + wait, Problem::OpeningTooFast);
                Some(Problem::OpeningTooFast)
            }
            50007 => {
                if let Some(channel) = message_channel(method, path)
                    && !self.unreachable.contains(&channel)
                {
                    if self.unreachable.len() == MAX_UNREACHABLE {
                        self.unreachable.pop_front();
                    }
                    self.unreachable.push_back(channel);
                }
                Some(Problem::NotMessageable)
            }
            _ => None,
        }
    }
}

/// `code` du corps d'une erreur de l'API : un entier, sinon rien (une chaîne,
/// un corps illisible ou absent ne retiennent rien).
pub(super) fn error_code(body: &serde_json::Value) -> Option<u64> {
    body.get("code")?.as_u64()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: fn() -> Instant = Instant::now;

    #[test]
    fn account_codes_stop_everything_until_reset() {
        for code in [40002, 40004] {
            let mut r = Restrictions::default();
            let now = NOW();
            assert_eq!(r.rejected(&Method::POST, "/channels/5/messages", Some(code), None, now), Some(Problem::AccountRestricted));
            assert!(r.account_stopped());
            // Écritures et lectures, toutes routes.
            assert_eq!(r.check(&Method::POST, "/channels/6/messages", now), Err(Problem::AccountRestricted));
            assert_eq!(r.check(&Method::GET, "/users/@me", now + Duration::from_secs(86_400)), Err(Problem::AccountRestricted));
            assert!(r.reset());
            assert!(r.check(&Method::POST, "/channels/6/messages", now).is_ok());
            assert!(!r.reset(), "rien à lever la seconde fois");
        }
    }

    #[test]
    fn a_read_refused_with_an_account_code_stops_writes_too() {
        let mut r = Restrictions::default();
        r.rejected(&Method::GET, "/users/@me", Some(40004), None, NOW());
        assert!(r.check(&Method::POST, "/channels/1/messages", NOW()).is_err());
    }

    #[test]
    fn dm_opening_is_held_for_retry_after_or_ten_minutes() {
        let mut r = Restrictions::default();
        let now = NOW();
        assert_eq!(r.rejected(&Method::POST, OPEN_DM, Some(40003), Some(120.0), now), Some(Problem::OpeningTooFast));
        assert_eq!(r.check(&Method::POST, OPEN_DM, now + Duration::from_secs(119)), Err(Problem::OpeningTooFast));
        assert!(r.check(&Method::POST, OPEN_DM, now + Duration::from_secs(121)).is_ok());
        // Le reste des écritures n'est pas touché.
        r.rejected(&Method::POST, OPEN_DM, Some(40003), Some(120.0), now);
        assert!(r.check(&Method::POST, "/channels/5/messages", now).is_ok());
        // Sans `retry_after` (ou inutilisable) : dix minutes.
        for bad in [None, Some(-3.0), Some(0.0), Some(f64::NAN), Some(f64::INFINITY)] {
            let mut r = Restrictions::default();
            r.rejected(&Method::POST, OPEN_DM, Some(40003), bad, now);
            assert!(r.check(&Method::POST, OPEN_DM, now + Duration::from_secs(599)).is_err(), "{bad:?}");
            assert!(r.check(&Method::POST, OPEN_DM, now + Duration::from_secs(601)).is_ok(), "{bad:?}");
        }
        // Un `retry_after` démesuré est plafonné à une heure.
        let mut r = Restrictions::default();
        r.rejected(&Method::POST, OPEN_DM, Some(40003), Some(1e12), now);
        assert!(r.check(&Method::POST, OPEN_DM, now + MAX_OPENING_HOLD / 2).is_err());
        assert!(r.check(&Method::POST, OPEN_DM, now + MAX_OPENING_HOLD).is_ok());
    }

    #[test]
    fn a_closed_channel_blocks_that_channel_only() {
        let mut r = Restrictions::default();
        let now = NOW();
        assert_eq!(r.rejected(&Method::POST, "/channels/5/messages", Some(50007), None, now), Some(Problem::NotMessageable));
        assert_eq!(r.check(&Method::POST, "/channels/5/messages", now), Err(Problem::NotMessageable));
        assert!(r.check(&Method::POST, "/channels/6/messages", now).is_ok());
        assert!(r.check(&Method::GET, "/channels/5/messages", now).is_ok());
        assert!(r.reset());
        assert!(r.check(&Method::POST, "/channels/5/messages", now).is_ok());
    }

    #[test]
    fn unknown_missing_or_misshapen_codes_hold_nothing() {
        let mut r = Restrictions::default();
        let now = NOW();
        for body in [r#"{"code":"40002"}"#, r#"{"code":null}"#, r#"{"message":"x"}"#, r#"{"code":-1}"#, "[]", "\"x\""] {
            let v = serde_json::from_str::<serde_json::Value>(body).unwrap();
            assert_eq!(error_code(&v), None, "{body}");
            assert_eq!(r.rejected(&Method::POST, "/channels/5/messages", error_code(&v), None, now), None);
        }
        assert_eq!(r.rejected(&Method::POST, "/channels/5/messages", Some(50013), None, now), None);
        assert!(!r.account_stopped());
        assert!(r.check(&Method::POST, "/channels/5/messages", now).is_ok());
        assert_eq!(error_code(&serde_json::json!({ "code": 40002 })), Some(40002));
    }

    #[test]
    fn tables_are_bounded_and_holds_expire() {
        let mut r = Restrictions::default();
        let now = NOW();
        for channel in 0..200u64 {
            r.rejected(&Method::POST, &format!("/channels/{channel}/messages"), Some(50007), None, now);
            r.rejected(&Method::PUT, &format!("/x{channel}/1"), Some(40003), None, now);
        }
        assert_eq!(r.unreachable.len(), MAX_UNREACHABLE);
        // Un seul code retient (40003) et une seule classe : la table ne grossit pas.
        assert_eq!(r.held.len(), 1);
        // La borne elle-même, éprouvée sur des classes distinctes.
        for class in 0..100u64 {
            r.hold(class, now + MAX_OPENING_HOLD, Problem::OpeningTooFast);
        }
        assert_eq!(r.held.len(), MAX_HELD_ROUTES);
        // Les plus anciens ont cédé leur place.
        assert!(r.check(&Method::POST, "/channels/0/messages", now).is_ok());
        assert!(r.check(&Method::POST, "/channels/199/messages", now).is_err());
        r.check(&Method::POST, "/channels/1/messages", now + MAX_OPENING_HOLD).ok();
        assert!(r.held.is_empty(), "les retenues échues sont retirées");
    }

    #[test]
    fn the_route_class_ignores_ids_and_query() {
        assert_eq!(route(&Method::POST, "/channels/1/messages"), route(&Method::POST, "/channels/22/messages?x=1"));
        assert_ne!(route(&Method::POST, "/channels/1/messages"), route(&Method::PUT, "/channels/1/messages"));
        assert_eq!(message_channel(&Method::POST, "/channels/7/messages"), Some(7));
        assert_eq!(message_channel(&Method::PUT, "/channels/7/messages"), None);
        assert_eq!(message_channel(&Method::POST, "/channels/7/messages/9"), None);
    }
}
