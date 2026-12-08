// Adapté de Serein (crates/discord-api/src/login.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Connexion par identifiant (e-mail ou téléphone) et mot de passe, puis
//! A2F : les appels sans jeton que fait la page de connexion de Discord.
//!
//! Protocole NON DOCUMENTÉ par Discord ; formes tirées de docs.discord.food,
//! « Authentication » et « CAPTCHA Handling » :
//!
//! - `GET /experiments` : seul le champ `fingerprint` est gardé, en mémoire,
//!   et renvoyé en `X-Fingerprint` ; sa lecture n'est faite qu'une fois par
//!   tentative, et son échec n'empêche rien ;
//! - `POST /auth/login` { `login`, `password`, `undelete` } → { `token` } ou
//!   { `mfa`, `ticket`, `totp`, `sms`, `backup` } ;
//! - `POST /auth/mfa/{totp,sms,backup}` { `code`, `ticket`,
//!   `login_instance_id` } → { `token` } ; `POST /auth/mfa/sms/send` { `ticket` } ;
//! - un défi (400 portant `captcha_key`) est rendu à l'interface, qui le fait
//!   résoudre par la personne puis rejoue la demande UNE fois (`X-Captcha-*`).
//!
//! Chaque appel est UN essai : aucun nouvel essai, même sur 429 ou 5xx, et
//! rien n'est résolu ni retenté d'office. L'identité annoncée est celle de
//! `net::identity` (comme l'échange du QR) : ni `Referer` propre, ni
//! `X-Context-Properties`, ni `X-Installation-ID`, ni `/auth/location-metadata`.
//!
//! Mot de passe, codes, ticket et jeton sont dans des tampons effacés à leur
//! libération (`zeroize`), corps de requête compris. Le journal ne dit que les
//! étapes et le statut : jamais un identifiant, un secret, ni rien d'un défi.

use super::captcha::{Challenge, Solved};
use super::identity::{Config, Identity};
use super::remote_auth::Log;
use super::Wake;
use crate::account::Token;
use crate::state::login::{LoginError, LoginEvent, LoginRequest, LoginSession, LoginStep, MfaChallenge, MfaMethod};
use reqwest::{header::HeaderValue, Method};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::sync::mpsc as tmpsc;
use zeroize::Zeroizing;

/// Où se connecter. La valeur par défaut est celle de Discord ; les essais
/// posent leur faux serveur sur 127.0.0.1.
#[derive(Clone)]
pub struct LoginEndpoints {
    /// Racine de l'API REST, sans `/` final.
    pub api: String,
    pub identity: Config,
    pub log: Log,
}

impl Default for LoginEndpoints {
    fn default() -> Self {
        Self {
            api: super::Endpoints::default().api,
            identity: Config::default(),
            log: Arc::new(|_line: &str| {
                #[cfg(debug_assertions)]
                eprintln!("[connexion] {_line}");
            }),
        }
    }
}

/// Les réponses de connexion sont petites : la borne protège d'une réponse
/// hostile ou cassée.
const MAX_BYTES: usize = 64 * 1024;
/// Corps de `/experiments` : seul `fingerprint` en est gardé.
const MAX_EXPERIMENTS: usize = 1 << 20;
/// Un ticket ou une empreinte plus longs ne viennent pas de Discord.
const MAX_TICKET: usize = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const EXPERIMENTS_TIMEOUT: Duration = Duration::from_secs(10);
/// Plus longue attente annoncée par un 429 : 24 h.
const MAX_WAIT_SECS: f64 = 86_400.0;

/// Ouvre une tentative : une tâche, une file d'une place ; `wake` est appelé
/// à chaque réponse. Lâcher la tentative arrête la tâche.
pub fn start(rt: &tokio::runtime::Handle, ep: LoginEndpoints, wake: Wake) -> LoginSession {
    let (tx, mut rx) = tmpsc::channel::<LoginRequest>(1);
    let (events_tx, events) = mpsc::channel();
    let task = rt.spawn(async move {
        let send = |e: LoginEvent| {
            let _ = events_tx.send(e);
            wake();
        };
        let Ok(api) = Api::new(&ep) else {
            while let Some(req) = rx.recv().await {
                send(match req {
                    LoginRequest::Sms { .. } => LoginEvent::SmsSent(Err(LoginError::Network)),
                    _ => LoginEvent::Step(Err(LoginError::Network)),
                });
            }
            return;
        };
        let fingerprint = api.experiments().await;
        (ep.log)(if fingerprint.is_some() { "connexion : empreinte reçue" } else { "connexion : sans empreinte" });
        while let Some(req) = rx.recv().await {
            send(match req {
                LoginRequest::Password { login, password, solved } => LoginEvent::Step(api.login(&login, &password, solved.as_ref(), fingerprint.as_ref()).await),
                LoginRequest::Mfa { challenge, method, code } => {
                    LoginEvent::Step(api.mfa(&challenge, method, &code, fingerprint.as_ref()).await.map(LoginStep::Token))
                }
                LoginRequest::Sms { challenge } => LoginEvent::SmsSent(api.send_sms(&challenge, fingerprint.as_ref()).await),
            });
        }
    });
    LoginSession::new(tx, events, Box::new(Abort(task)))
}

struct Abort(tokio::task::JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Réponse lue, corps effacé à la libération.
struct Answer {
    status: u16,
    bytes: Zeroizing<Vec<u8>>,
    retry_after: Option<f64>,
    /// Le pare-feu répond à un client bloqué par une page, pas par du JSON.
    page: bool,
}

struct Api {
    http: reqwest::Client,
    who: Identity,
    root: String,
    log: Log,
}

impl Api {
    fn new(ep: &LoginEndpoints) -> Result<Self, reqwest::Error> {
        let who = Identity::new(&ep.identity, false);
        let http = crate::platform::http_builder().user_agent(who.user_agent()).no_proxy().redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(Self { http, who, root: ep.api.clone(), log: ep.log.clone() })
    }

    /// `fingerprint` de `/experiments`, 1 à 256 caractères ASCII visibles ;
    /// `None` au moindre accroc (rien n'est redemandé).
    async fn experiments(&self) -> Option<HeaderValue> {
        #[derive(serde::Deserialize)]
        struct Experiments {
            fingerprint: String,
        }
        let fetch = async {
            let req = self.who.rest(self.http.get(format!("{}/experiments", self.root)), &Method::GET).timeout(EXPERIMENTS_TIMEOUT);
            let resp = req.send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let bytes = read(resp, MAX_EXPERIMENTS).await?;
            let mut found = serde_json::from_slice::<Experiments>(&bytes).ok()?;
            let fingerprint = std::mem::take(&mut found.fingerprint);
            let fingerprint = Zeroizing::new(fingerprint);
            let valid = (1..=256).contains(&fingerprint.len()) && fingerprint.bytes().all(|b| b.is_ascii_graphic());
            let mut value = valid.then(|| HeaderValue::from_str(&fingerprint).ok())??;
            value.set_sensitive(true);
            Some(value)
        };
        tokio::time::timeout(EXPERIMENTS_TIMEOUT, fetch).await.ok().flatten()
    }

    /// Un POST : le corps part d'un tampon effacé ; défi résolu : ses en-têtes.
    async fn post(&self, step: &str, path: &str, body: &impl serde::Serialize, solved: Option<&Solved>, fingerprint: Option<&HeaderValue>) -> Result<Answer, LoginError> {
        if solved.is_some_and(Solved::expired) {
            return Err(LoginError::CaptchaAbandoned);
        }
        // Largement de quoi tenir un identifiant et un mot de passe échappés : le tampon ne se réalloue pas.
        let mut buf = Zeroizing::new(Vec::with_capacity(4096));
        serde_json::to_writer(&mut *buf, body).map_err(|_| LoginError::Protocol)?;
        let mut req = self
            .who
            .rest(self.http.post(format!("{}{path}", self.root)), &Method::POST)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            // La copie du transport est effacée avec la requête, pas seulement libérée.
            .body(reqwest::Body::from(bytes::Bytes::from_owner(buf)))
            .timeout(REQUEST_TIMEOUT);
        if let Some(fingerprint) = fingerprint {
            req = req.header("X-Fingerprint", fingerprint.clone());
        }
        if let Some(solved) = solved {
            req = solved.apply(req);
        }
        let resp = req.send().await.map_err(|_| LoginError::Network)?;
        let status = resp.status().as_u16();
        let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<f64>().ok());
        let retry_after = header("retry-after").or_else(|| header("x-ratelimit-reset-after"));
        let page = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html") || v.starts_with("text/plain"));
        let bytes = match read(resp, MAX_BYTES).await {
            Some(bytes) => bytes,
            // L'attente d'un 429 est dans son statut et ses en-têtes, corps ou non.
            None if status == 429 => Zeroizing::default(),
            None => {
                (self.log)(&format!("connexion : {step}, statut {status}, réponse illisible"));
                return Err(LoginError::Protocol);
            }
        };
        (self.log)(&format!("connexion : {step}, statut {status}"));
        Ok(Answer { status, bytes, retry_after, page })
    }

    /// Envoie le formulaire une fois. `solved` : le défi que la personne a résolu.
    async fn login(&self, login: &str, password: &str, solved: Option<&Solved>, fingerprint: Option<&HeaderValue>) -> Result<LoginStep, LoginError> {
        #[derive(serde::Serialize)]
        struct Form<'a> {
            login: &'a str,
            password: &'a str,
            undelete: bool,
        }
        let answer = self.post("mot de passe", "/auth/login", &Form { login, password, undelete: false }, solved, fingerprint).await?;
        if let Some(challenge) = captcha(&answer) {
            // Un second défi après un défi résolu arrête la tentative.
            return if solved.is_some() { Err(LoginError::CaptchaRejected) } else { challenge.map(LoginStep::Captcha) };
        }
        granted(&answer)
    }

    async fn mfa(&self, challenge: &MfaChallenge, method: MfaMethod, code: &str, fingerprint: Option<&HeaderValue>) -> Result<Token, LoginError> {
        #[derive(serde::Serialize)]
        struct Form<'a> {
            code: &'a str,
            ticket: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            login_instance_id: Option<&'a str>,
        }
        if !challenge.allows(method) {
            return Err(LoginError::UnsupportedMfa);
        }
        // Longueur fausse : aucune requête ne part.
        let code = method.normalize(code).ok_or(LoginError::InvalidCode)?;
        let form = Form { code: &code, ticket: &challenge.ticket, login_instance_id: challenge.instance.as_deref() };
        let answer = self.post("A2F", method.route(), &form, None, fingerprint).await?;
        match granted(&answer)? {
            LoginStep::Token(token) => Ok(token),
            LoginStep::Mfa(_) | LoginStep::Captcha(_) => Err(LoginError::Protocol),
        }
    }

    async fn send_sms(&self, challenge: &MfaChallenge, fingerprint: Option<&HeaderValue>) -> Result<(), LoginError> {
        #[derive(serde::Serialize)]
        struct Form<'a> {
            ticket: &'a str,
        }
        if !challenge.sms {
            return Err(LoginError::UnsupportedMfa);
        }
        let answer = self.post("SMS", "/auth/mfa/sms/send", &Form { ticket: &challenge.ticket }, None, fingerprint).await?;
        rejected(&answer)
    }
}

/// Lit un corps d'au plus `max` octets, dans un tampon effacé à la libération ;
/// `None` s'il est plus long ou si la lecture échoue.
async fn read(mut resp: reqwest::Response, max: usize) -> Option<Zeroizing<Vec<u8>>> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return None;
    }
    // Réservé d'avance (au plus la borne) : pas de réallocation qui laisserait une copie non effacée.
    let mut bytes = Zeroizing::new(Vec::with_capacity(resp.content_length().map_or(4096, |n| n as usize).min(max)));
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len() + chunk.len() > max {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

/// Le défi que la réponse pose, s'il y en a un ; `Some(Err)` : un défi que
/// Ferrocord ne sait pas afficher. Un 429 n'est jamais un défi.
fn captcha(answer: &Answer) -> Option<Result<Challenge, LoginError>> {
    if (200..300).contains(&answer.status) || answer.page || answer.status == 429 {
        return None;
    }
    Challenge::from_refusal(&answer.bytes).map(|c| c.map_err(|_| LoginError::UnsupportedCaptcha))
}

/// Un refus devient son cas fixe ; `Ok` pour un 2xx. Seuls les champs qui
/// décident du cas sont lus : le reste du refus n'est copié nulle part.
fn rejected(answer: &Answer) -> Result<(), LoginError> {
    #[derive(serde::Deserialize, Default)]
    struct Refusal {
        code: Option<u64>,
        retry_after: Option<f64>,
        suspended_user_token: Option<serde::de::IgnoredAny>,
        required_actions: Option<serde::de::IgnoredAny>,
        #[serde(default)]
        errors: serde_json::Value,
    }
    if (200..300).contains(&answer.status) {
        return Ok(());
    }
    let body = if answer.page { Refusal::default() } else { serde_json::from_slice::<Refusal>(&answer.bytes).unwrap_or_default() };
    // L'attente passe avant tout : la plus longue du corps et des en-têtes, 24 h au plus.
    if answer.status == 429 {
        let seconds = body.retry_after.into_iter().chain(answer.retry_after).filter(|s| s.is_finite()).fold(1.0_f64, f64::max);
        return Err(LoginError::RateLimited(seconds.ceil().min(MAX_WAIT_SECS) as u32));
    }
    if answer.page {
        return Err(LoginError::Blocked);
    }
    match body.code {
        Some(60008) => return Err(LoginError::InvalidCode),
        // Ticket de l'A2F ou session que Discord n'accepte plus.
        Some(60006 | 60009) => return Err(LoginError::TicketExpired),
        _ => {}
    }
    if body.suspended_user_token.is_some() || body.required_actions.is_some() || matches!(body.code, Some(20013 | 40002 | 40007)) || matches!(answer.status, 401 | 403) {
        return Err(LoginError::Restricted);
    }
    if answer.status != 400 {
        return Err(LoginError::Rejected(answer.status));
    }
    // Les erreurs du formulaire portent un code à côté du texte localisé.
    Err(match field_code(&body.errors, 0) {
        Some("ACCOUNT_LOGIN_VERIFICATION_EMAIL") => LoginError::NewLocation,
        Some("ACCOUNT_COMPROMISED_RESET_PASSWORD") => LoginError::PasswordReset,
        Some("INVALID_TOTP_CODE" | "INVALID_CODE") => LoginError::InvalidCode,
        _ => LoginError::InvalidLogin,
    })
}

/// Premier `_errors[].code` d'un objet d'erreurs de formulaire : quatre
/// niveaux et seize champs au plus.
fn field_code(errors: &serde_json::Value, depth: u8) -> Option<&str> {
    let fields = errors.as_object()?;
    if let Some(code) = fields.get("_errors").and_then(|list| list.as_array()).and_then(|list| list.iter().find_map(|error| error["code"].as_str())) {
        return Some(code);
    }
    if depth == 4 {
        return None;
    }
    fields.values().take(16).find_map(|field| field_code(field, depth + 1))
}

/// Une réponse 2xx de connexion ou d'A2F : le jeton, ou la seconde étape.
fn granted(answer: &Answer) -> Result<LoginStep, LoginError> {
    #[derive(serde::Deserialize)]
    struct Granted {
        token: Option<String>,
        ticket: Option<String>,
        #[serde(default)]
        mfa: bool,
        #[serde(default)]
        totp: Option<bool>,
        #[serde(default)]
        sms: Option<bool>,
        #[serde(default)]
        backup: Option<bool>,
        login_instance_id: Option<String>,
        required_actions: Option<Vec<serde::de::IgnoredAny>>,
    }
    impl Drop for Granted {
        fn drop(&mut self) {
            zeroize::Zeroize::zeroize(&mut self.token);
            zeroize::Zeroize::zeroize(&mut self.ticket);
        }
    }
    rejected(answer)?;
    let mut body = serde_json::from_slice::<Granted>(&answer.bytes).map_err(|_| LoginError::Protocol)?;
    // Une étape comme `update_password` que seul le site de Discord termine : la
    // session reçue n'est pas utilisée (le jeton est effacé avec `body`).
    if body.required_actions.as_ref().is_some_and(|actions| !actions.is_empty()) {
        return Err(LoginError::RequiredAction);
    }
    if let Some(token) = body.token.take() {
        let token = Zeroizing::new(token);
        return Token::parse(&token).map(LoginStep::Token).map_err(|_| LoginError::Protocol);
    }
    let ticket = Zeroizing::new(body.ticket.take().ok_or(LoginError::Protocol)?);
    let valid = |value: &str| (1..=MAX_TICKET).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic());
    let instance = body.login_instance_id.take();
    if !body.mfa || !valid(&ticket) || instance.as_deref().is_some_and(|id| !valid(id)) {
        return Err(LoginError::Protocol);
    }
    let challenge = MfaChallenge { ticket, instance, totp: body.totp == Some(true), sms: body.sms == Some(true), backup: body.backup == Some(true) };
    // Clé de sécurité ou clé d'accès seulement : rien à proposer ici.
    if !(challenge.totp || challenge.sms || challenge.backup) {
        return Err(LoginError::UnsupportedMfa);
    }
    Ok(LoginStep::Mfa(challenge))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str) -> Answer {
        Answer { status, bytes: Zeroizing::new(body.as_bytes().to_vec()), retry_after: None, page: false }
    }

    #[test]
    fn field_codes_are_found_a_few_levels_down() {
        let v = serde_json::json!({ "login": { "_errors": [{ "code": "ACCOUNT_LOGIN_VERIFICATION_EMAIL", "message": "x" }] } });
        assert_eq!(field_code(&v, 0), Some("ACCOUNT_LOGIN_VERIFICATION_EMAIL"));
        let deep = serde_json::json!({ "a": { "b": { "c": { "d": { "e": { "_errors": [{ "code": "TROP_PROFOND" }] } } } } } });
        assert_eq!(field_code(&deep, 0), None, "quatre niveaux au plus");
    }

    #[test]
    fn a_rate_limit_is_never_a_challenge_and_the_longest_wait_wins() {
        let mut a = answer(429, r#"{"retry_after": 2.5, "captcha_key": ["x"], "captcha_sitekey": "s"}"#);
        a.retry_after = Some(7.0);
        assert!(captcha(&a).is_none());
        assert_eq!(rejected(&a), Err(LoginError::RateLimited(7)));
        assert_eq!(rejected(&answer(429, r#"{"retry_after": 100000000}"#)), Err(LoginError::RateLimited(86_400)));
    }

    #[test]
    fn refusals_become_fixed_cases() {
        let r = |status, body| rejected(&answer(status, body));
        assert_eq!(r(400, r#"{"code":60008}"#), Err(LoginError::InvalidCode));
        assert_eq!(r(400, r#"{"code":60006}"#), Err(LoginError::TicketExpired));
        assert_eq!(r(400, r#"{"code":60009}"#), Err(LoginError::TicketExpired));
        assert_eq!(r(400, r#"{"errors":{"login":{"_errors":[{"code":"ACCOUNT_COMPROMISED_RESET_PASSWORD"}]}}}"#), Err(LoginError::PasswordReset));
        assert_eq!(r(400, r#"{"errors":{"code":{"_errors":[{"code":"INVALID_CODE"}]}}}"#), Err(LoginError::InvalidCode));
        assert_eq!(r(400, r#"{"message":"quoi que ce soit"}"#), Err(LoginError::InvalidLogin));
        assert_eq!(r(400, r#"{"suspended_user_token":"x"}"#), Err(LoginError::Restricted));
        assert_eq!(r(403, ""), Err(LoginError::Restricted));
        assert_eq!(r(500, ""), Err(LoginError::Rejected(500)));
        assert_eq!(r(204, ""), Ok(()));
    }
}
