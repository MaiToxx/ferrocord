// Adapté de Serein (crates/client-core/src/captcha.rs et crates/discord-api/src/lib.rs, `invite_captcha`), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Défi de vérification (captcha hCaptcha) que Discord pose sur certaines
//! actions : lu et borné ici, résolu PAR LA PERSONNE dans la vue temporaire de
//! `platform::captcha`, puis rejoué une seule fois avec sa réponse.
//!
//! Rien n'est résolu automatiquement, rien n'est écrit sur disque, et aucune
//! valeur du défi (clé de site, `rqdata`, `rqtoken`, session, réponse) n'entre
//! dans un `Debug`, un journal ou un message d'erreur. Les valeurs secrètes
//! sont effacées de la mémoire à leur libération (`zeroize`).
//!
//! Forme lue : docs.discord.food, « CAPTCHA Handling » (`captcha_key`,
//! `captcha_service`, `captcha_sitekey`, `captcha_rqdata`, `captcha_rqtoken`,
//! `captcha_session_id`, `should_serve_invisible`) ; rejeu par les en-têtes
//! `X-Captcha-Key`, `X-Captcha-Rqtoken`, `X-Captcha-Session-Id`.

use std::fmt;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Durée de vie d'un défi, comptée depuis son arrivée : réponse comprise.
pub const LIFETIME: Duration = Duration::from_secs(300);
/// Plus longue réponse acceptée de la vue.
pub const MAX_SOLUTION: usize = 8192;
const MAX_SITEKEY: usize = 128;
const MAX_RQDATA: usize = 4096;
const MAX_RQTOKEN: usize = 2048;
const MAX_SESSION: usize = 512;

/// Un défi posé par Discord, tel que la vue doit l'afficher.
#[derive(Clone)]
pub struct Challenge {
    sitekey: String,
    rqdata: Zeroizing<Option<String>>,
    rqtoken: Zeroizing<Option<String>>,
    session_id: Zeroizing<Option<String>>,
    invisible: bool,
    /// Arrivée du défi : sa durée de vie en part.
    arrived: Instant,
}

/// Ce que Discord a demandé quand ce n'est pas un défi affichable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// Un autre service que hCaptcha, ou des champs hors bornes.
    Service,
}

impl Challenge {
    /// `None` si une valeur sort des bornes : clé de site vide, de plus de
    /// 128 caractères ou hors `[A-Za-z0-9-]` ; `rqdata` > 4096, `rqtoken` >
    /// 2048, session > 512 ; tout caractère hors ASCII visible.
    pub fn new(sitekey: String, rqdata: Option<String>, rqtoken: Option<String>, session_id: Option<String>, invisible: bool) -> Option<Self> {
        Self::new_at(sitekey, rqdata, rqtoken, session_id, invisible, Instant::now())
    }

    /// Comme [`Challenge::new`], l'arrivée étant donnée (horloge des essais).
    pub fn new_at(sitekey: String, rqdata: Option<String>, rqtoken: Option<String>, session_id: Option<String>, invisible: bool, arrived: Instant) -> Option<Self> {
        let rqdata = Zeroizing::new(rqdata);
        let rqtoken = Zeroizing::new(rqtoken);
        let session_id = Zeroizing::new(session_id);
        if sitekey.is_empty()
            || sitekey.len() > MAX_SITEKEY
            || !sitekey.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || !valid_optional(&rqdata, MAX_RQDATA)
            || !valid_optional(&rqtoken, MAX_RQTOKEN)
            || !valid_optional(&session_id, MAX_SESSION)
        {
            return None;
        }
        Some(Self { sitekey, rqdata, rqtoken, session_id, invisible, arrived })
    }

    /// Lit un refus de Discord : `None` s'il ne parle pas de captcha ;
    /// `Some(Err)` si c'est un captcha que Ferrocord ne sait pas afficher.
    pub fn from_refusal(body: &[u8]) -> Option<Result<Self, Unsupported>> {
        Self::from_refusal_at(body, Instant::now())
    }

    pub fn from_refusal_at(body: &[u8], now: Instant) -> Option<Result<Self, Unsupported>> {
        #[derive(serde::Deserialize)]
        struct Asked {
            captcha_key: Option<serde::de::IgnoredAny>,
            captcha_sitekey: Option<String>,
            captcha_service: Option<String>,
            captcha_rqdata: Option<String>,
            captcha_rqtoken: Option<String>,
            captcha_session_id: Option<String>,
            #[serde(default)]
            should_serve_invisible: bool,
        }
        impl Drop for Asked {
            fn drop(&mut self) {
                zeroize::Zeroize::zeroize(&mut self.captcha_rqdata);
                zeroize::Zeroize::zeroize(&mut self.captcha_rqtoken);
                zeroize::Zeroize::zeroize(&mut self.captcha_session_id);
            }
        }
        let mut asked: Asked = serde_json::from_slice(body).ok()?;
        if asked.captcha_key.is_none() && asked.captcha_sitekey.is_none() {
            return None;
        }
        let known = asked.captcha_service.as_deref() == Some("hcaptcha");
        let challenge = known
            .then(|| {
                Self::new_at(
                    asked.captcha_sitekey.take()?,
                    asked.captcha_rqdata.take(),
                    asked.captcha_rqtoken.take(),
                    asked.captcha_session_id.take(),
                    asked.should_serve_invisible,
                    now,
                )
            })
            .flatten();
        Some(challenge.ok_or(Unsupported::Service))
    }

    pub fn sitekey(&self) -> &str {
        &self.sitekey
    }

    pub fn rqdata(&self) -> Option<&str> {
        self.rqdata.as_deref()
    }

    pub fn invisible(&self) -> bool {
        self.invisible
    }

    /// Fin de vie de ce défi (et de sa réponse).
    pub fn expires(&self) -> Instant {
        self.arrived + LIFETIME
    }

    pub fn expired_at(&self, now: Instant) -> bool {
        now >= self.expires()
    }
}

fn valid_optional(value: &Option<String>, max: usize) -> bool {
    value.as_ref().is_none_or(|v| valid(v, max))
}

fn valid(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && value.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

impl fmt::Debug for Challenge {
    /// Jamais le contenu du défi.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Challenge(<masqué>)")
    }
}

/// La réponse de la personne : ASCII visible (0x21 à 0x7e), 8192 au plus.
pub struct Solution(Zeroizing<String>);

impl Solution {
    pub fn new(value: String) -> Option<Self> {
        let value = Zeroizing::new(value);
        let ok = !value.is_empty() && value.len() <= MAX_SOLUTION && value.bytes().all(|b| (0x21..=0x7e).contains(&b));
        ok.then_some(Self(value))
    }
}

impl fmt::Debug for Solution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Solution(<masqué>)")
    }
}

/// Un défi résolu : à rejouer UNE fois avec la requête qui l'a posé.
pub struct Solved {
    challenge: Challenge,
    solution: Solution,
}

impl Solved {
    pub fn new(challenge: Challenge, solution: Solution) -> Self {
        Self { challenge, solution }
    }

    pub fn expired_at(&self, now: Instant) -> bool {
        self.challenge.expired_at(now)
    }

    pub fn expired(&self) -> bool {
        self.expired_at(Instant::now())
    }

    /// En-têtes du rejeu, valeurs marquées sensibles (jamais montrées par
    /// `Debug`). Le `rqtoken` et la session ne partent que s'ils existent.
    pub fn headers(&self) -> Vec<(&'static str, reqwest::header::HeaderValue)> {
        let mut out = Vec::with_capacity(3);
        for (name, value) in [
            ("x-captcha-key", Some(self.solution.0.as_str())),
            ("x-captcha-rqtoken", self.challenge.rqtoken.as_deref()),
            ("x-captcha-session-id", self.challenge.session_id.as_deref()),
        ] {
            if let Some(Ok(mut value)) = value.map(reqwest::header::HeaderValue::from_str) {
                value.set_sensitive(true);
                out.push((name, value));
            }
        }
        out
    }

    /// Pose ces en-têtes sur la requête.
    pub fn apply(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in self.headers() {
            req = req.header(name, value);
        }
        req
    }
}

/// Égalité pour les commandes comparées dans les essais : même clé de site, même réponse.
impl PartialEq for Solved {
    fn eq(&self, other: &Self) -> bool {
        self.challenge.sitekey == other.challenge.sitekey && self.solution.0.as_str() == other.solution.0.as_str()
    }
}

impl Eq for Solved {}

impl fmt::Debug for Solved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Solved(<masqué>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(key: &str) -> Option<Challenge> {
        Challenge::new(key.into(), None, None, None, false)
    }

    #[test]
    fn sitekey_is_bounded_and_plain() {
        assert!(site("a1b2-c3").is_some());
        assert!(site("").is_none(), "vide");
        assert!(site(&"a".repeat(128)).is_some());
        assert!(site(&"a".repeat(129)).is_none(), "trop longue");
        assert!(site("clé").is_none(), "hors ASCII");
        assert!(site("a b").is_none(), "espace");
        assert!(site("a/b").is_none());
    }

    #[test]
    fn optional_fields_are_bounded() {
        let ch = |d: Option<String>, t: Option<String>, s: Option<String>| Challenge::new("k".into(), d, t, s, false);
        assert!(ch(Some("x".repeat(4096)), None, None).is_some());
        assert!(ch(Some("x".repeat(4097)), None, None).is_none());
        assert!(ch(None, Some("x".repeat(2049)), None).is_none());
        assert!(ch(None, None, Some("x".repeat(513))).is_none());
        assert!(ch(Some(String::new()), None, None).is_none(), "vide");
        assert!(ch(Some("é".into()), None, None).is_none(), "hors ASCII");
        assert!(ch(Some("a\tb".into()), None, None).is_none(), "contrôle");
    }

    #[test]
    fn debug_shows_no_content() {
        let c = Challenge::new("sitekey-secret".into(), Some("rqdata-secret".into()), Some("rqtoken-secret".into()), Some("session-secret".into()), false).unwrap();
        let s = Solution::new("reponse-secrete".into()).unwrap();
        let solved = Solved::new(c.clone(), Solution::new("reponse-secrete".into()).unwrap());
        for text in [format!("{c:?}"), format!("{s:?}"), format!("{solved:?}"), format!("{:#?}", vec![c.clone()])] {
            for secret in ["secret", "sitekey", "rqdata", "rqtoken", "session", "reponse"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
    }

    #[test]
    fn solution_is_visible_ascii_and_bounded() {
        assert!(Solution::new("P1_eyJ0eXAi.x".into()).is_some());
        assert!(Solution::new(String::new()).is_none());
        assert!(Solution::new("a b".into()).is_none(), "espace");
        assert!(Solution::new("é".into()).is_none());
        assert!(Solution::new("a".repeat(8192)).is_some());
        assert!(Solution::new("a".repeat(8193)).is_none());
    }

    #[test]
    fn life_runs_from_the_arrival_of_the_challenge() {
        let t0 = Instant::now();
        let c = Challenge::new_at("k".into(), None, None, None, false, t0).unwrap();
        let solved = Solved::new(c, Solution::new("r".into()).unwrap());
        assert!(!solved.expired_at(t0 + Duration::from_secs(299)));
        assert!(solved.expired_at(t0 + Duration::from_secs(300)));
    }

    #[test]
    fn refusal_is_read_into_a_challenge() {
        let body = br#"{"captcha_key":["captcha-required"],"captcha_sitekey":"site-1","captcha_service":"hcaptcha","captcha_rqdata":"rq","captcha_rqtoken":"tok","captcha_session_id":"sess","should_serve_invisible":true}"#;
        let c = Challenge::from_refusal(body).unwrap().unwrap();
        assert_eq!((c.sitekey(), c.rqdata(), c.invisible()), ("site-1", Some("rq"), true));
        let solved = Solved::new(c, Solution::new("rep".into()).unwrap());
        let names: Vec<_> = solved.headers().into_iter().map(|(n, v)| (n, v.is_sensitive())).collect();
        assert_eq!(names, [("x-captcha-key", true), ("x-captcha-rqtoken", true), ("x-captcha-session-id", true)]);
        // Sans rqtoken ni session : seule la réponse part.
        let c = Challenge::from_refusal(br#"{"captcha_key":["x"],"captcha_sitekey":"s","captcha_service":"hcaptcha"}"#).unwrap().unwrap();
        assert_eq!(Solved::new(c, Solution::new("rep".into()).unwrap()).headers().len(), 1);
    }

    #[test]
    fn other_services_and_other_refusals() {
        assert!(matches!(Challenge::from_refusal(br#"{"captcha_key":["x"],"captcha_sitekey":"s","captcha_service":"autre"}"#), Some(Err(Unsupported::Service))));
        assert!(matches!(Challenge::from_refusal(r#"{"captcha_key":["x"],"captcha_sitekey":"é","captcha_service":"hcaptcha"}"#.as_bytes()), Some(Err(_))), "hors bornes");
        assert!(matches!(Challenge::from_refusal(br#"{"captcha_key":["x"]}"#), Some(Err(_))), "sans clé de site");
        assert!(Challenge::from_refusal(br#"{"message":"Unknown","code":10013}"#).is_none());
        assert!(Challenge::from_refusal(b"<html>").is_none());
    }
}
