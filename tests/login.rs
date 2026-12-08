//! Connexion par identifiant et mot de passe (lot L106) de bout en bout : le
//! vrai `net::login` face à une fausse API sur 127.0.0.1. Rien ne quitte la
//! machine, aucun identifiant n'est réel.

use ferrocord::net::captcha::{Solution, Solved};
use ferrocord::net::login::{start, LoginEndpoints};
use ferrocord::state::login::{LoginError, LoginEvent, LoginRequest, LoginSession, LoginStep, MfaMethod};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

const FAKE_TOKEN: &str = "faux.jeton.mdp-DE-TEST-0123456789";
const FAKE_LOGIN: &str = "alice@exemple.test";
const FAKE_PASSWORD: &str = "mot-de-passe-DE-TEST";
const FAKE_TICKET: &str = "ticket-factice-DE-TEST";
const FAKE_FINGERPRINT: &str = "empreinte-DE-TEST.123";
const ANSWER: &str = "reponse-de-test";

/// Une requête reçue par la fausse API.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    /// En-têtes en minuscules, une ligne chacun.
    head: String,
    body: Value,
}

/// Réponse programmée : statut, corps, en-têtes en plus.
struct Reply {
    status: u16,
    body: String,
    content_type: &'static str,
    extra: Vec<(&'static str, &'static str)>,
}

impl Reply {
    fn json(status: u16, body: Value) -> Self {
        Self { status, body: body.to_string(), content_type: "application/json", extra: Vec::new() }
    }
}

type Script = Box<dyn Fn(&Seen, usize) -> Reply + Send + Sync>;

struct Fake {
    api: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    fn count(&self, path: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|s| s.path == path).count()
    }

    fn of(&self, path: &str) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.path == path).cloned().collect()
    }
}

async fn fake(script: Script) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    let script = Arc::new(script);
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let (log, script) = (log.clone(), script.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head, body) = loop {
                    let n = tcp.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        while buf.len() < i + 4 + len {
                            let n = tcp.read(&mut chunk).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        break (head, buf[i + 4..i + 4 + len].to_vec());
                    }
                };
                let line = head.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split(' ');
                let (method, path) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
                let seen = Seen { method, path, head, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
                let nth = {
                    let mut all = log.lock().unwrap();
                    all.push(seen.clone());
                    all.iter().filter(|s| s.path == seen.path).count()
                };
                let reply = script(&seen, nth);
                let extra: String = reply.extra.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
                let out = format!("HTTP/1.1 {} X\r\nContent-Type: {}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{}", reply.status, reply.content_type, reply.body.len(), reply.body);
                let _ = tcp.write_all(out.as_bytes()).await;
            });
        }
    });
    Fake { api: format!("http://{addr}"), seen }
}

fn open(fake: &Fake) -> (LoginSession, Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let ep = LoginEndpoints {
        api: fake.api.clone(),
        identity: Default::default(),
        log: Arc::new(move |line: &str| l.lock().unwrap().push(line.to_string())),
    };
    let session = start(&tokio::runtime::Handle::current(), ep, Arc::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    }));
    (session, log, wakes)
}

/// Attend la prochaine réponse de la tentative.
async fn next(session: &LoginSession) -> LoginEvent {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(e) = session.poll().into_iter().next() {
            return e;
        }
        assert!(std::time::Instant::now() < deadline, "pas de réponse");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn password(solved: Option<Solved>) -> LoginRequest {
    LoginRequest::Password { login: Zeroizing::new(FAKE_LOGIN.into()), password: Zeroizing::new(FAKE_PASSWORD.into()), solved }
}

fn granted() -> Reply {
    Reply::json(200, json!({ "token": FAKE_TOKEN, "user_id": "1" }))
}

fn captcha() -> Reply {
    Reply::json(400, json!({ "captcha_key": ["captcha-required"], "captcha_sitekey": "cle-fictive", "captcha_service": "hcaptcha", "captcha_rqtoken": "rqtoken-de-test", "captcha_session_id": "session-de-test" }))
}

fn experiments() -> Reply {
    Reply::json(200, json!({ "fingerprint": FAKE_FINGERPRINT, "assignments": [] }))
}

fn mfa(totp: bool, sms: bool, backup: bool) -> Reply {
    Reply::json(200, json!({ "mfa": true, "ticket": FAKE_TICKET, "totp": totp, "sms": sms, "backup": backup, "webauthn": null }))
}

/// Aucune trace des secrets dans le journal ni dans les événements affichables.
fn assert_no_secret(log: &Mutex<Vec<String>>, events: &[String]) {
    let log = log.lock().unwrap().clone();
    for line in log.iter().chain(events) {
        for secret in [FAKE_TOKEN, FAKE_LOGIN, FAKE_PASSWORD, FAKE_TICKET, FAKE_FINGERPRINT, ANSWER, "rqtoken-de-test"] {
            assert!(!line.contains(secret), "secret dans « {line} »");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_password_logs_in_with_the_experiments_fingerprint_and_no_token() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => experiments(),
        "/auth/login" => granted(),
        _ => Reply::json(404, json!({})),
    }))
    .await;
    let (session, log, wakes) = open(&f);
    assert!(session.send(password(None)));
    let event = next(&session).await;
    let shown = format!("{event:?}");
    let LoginEvent::Step(Ok(LoginStep::Token(token))) = event else { panic!("{shown}") };
    assert_eq!(token.expose(), FAKE_TOKEN);
    let login = &f.of("/auth/login")[0];
    assert_eq!((login.method.as_str(), &login.body), ("post", &json!({ "login": FAKE_LOGIN, "password": FAKE_PASSWORD, "undelete": false })));
    assert!(login.head.contains(&format!("x-fingerprint: {}", FAKE_FINGERPRINT.to_ascii_lowercase())), "{}", login.head);
    assert!(!login.head.contains("authorization"), "aucun jeton n'est envoyé");
    assert!(login.head.contains("ferrocord/"), "User-Agent de Ferrocord");
    assert_eq!(f.count("/experiments"), 1, "l'empreinte est lue une seule fois");
    assert_eq!(f.count("/auth/location-metadata"), 0, "aucune requête de lieu");
    assert!(wakes.load(Ordering::SeqCst) >= 1);
    assert_no_secret(&log, &[shown]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_fingerprint_is_sent_when_experiments_fails() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => Reply::json(500, json!({})),
        _ => granted(),
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Ok(LoginStep::Token(_)))));
    assert!(!f.of("/auth/login")[0].head.contains("x-fingerprint"));
    assert_eq!(f.count("/experiments"), 1, "rien n'est redemandé");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_or_odd_fingerprint_is_dropped() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => Reply::json(200, json!({ "fingerprint": "avec des espaces" })),
        _ => granted(),
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    next(&session).await;
    assert!(!f.of("/auth/login")[0].head.contains("x-fingerprint"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_challenge_is_given_to_the_person_then_replayed_once_with_its_headers() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => experiments(),
        "/auth/login" if s.head.contains(&format!("x-captcha-key: {ANSWER}")) => granted(),
        "/auth/login" => captcha(),
        _ => Reply::json(404, json!({})),
    }))
    .await;
    let (session, log, _) = open(&f);
    assert!(session.send(password(None)));
    let event = next(&session).await;
    let shown = format!("{event:?}");
    let LoginEvent::Step(Ok(LoginStep::Captcha(challenge))) = event else { panic!("{shown}") };
    assert_eq!(challenge.sitekey(), "cle-fictive");
    let solved = Solved::new(challenge, Solution::new(ANSWER.into()).unwrap());
    assert!(session.send(password(Some(solved))));
    let event = next(&session).await;
    let shown2 = format!("{event:?}");
    assert!(matches!(event, LoginEvent::Step(Ok(LoginStep::Token(_)))), "{shown2}");
    let sent = f.of("/auth/login");
    assert_eq!(sent.len(), 2, "un envoi et un seul rejeu");
    assert_eq!(f.count("/experiments"), 1, "l'empreinte est lue une seule fois pour les deux envois");
    let replay = &sent[1].head;
    assert!(replay.contains("x-captcha-rqtoken: rqtoken-de-test") && replay.contains("x-captcha-session-id: session-de-test"), "{replay}");
    assert!(!sent[0].head.contains("x-captcha-key"));
    assert_no_secret(&log, &[shown, shown2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_challenge_after_the_answer_ends_the_attempt() {
    let f = fake(Box::new(|s, _| if s.path == "/experiments" { experiments() } else { captcha() })).await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Captcha(challenge))) = next(&session).await else { panic!("défi attendu") };
    assert!(session.send(password(Some(Solved::new(challenge, Solution::new(ANSWER.into()).unwrap())))));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::CaptchaRejected))));
    assert_eq!(f.count("/auth/login"), 2, "jamais de troisième essai");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_challenge_for_another_service_is_not_offered() {
    let f = fake(Box::new(|s, _| {
        if s.path == "/experiments" {
            experiments()
        } else {
            Reply::json(400, json!({ "captcha_key": ["captcha-required"], "captcha_sitekey": "x", "captcha_service": "recaptcha" }))
        }
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::UnsupportedCaptcha))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_second_step_sends_the_ticket_and_the_normalised_code() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => experiments(),
        "/auth/login" => mfa(true, true, true),
        "/auth/mfa/totp" => granted(),
        _ => Reply::json(404, json!({})),
    }))
    .await;
    let (session, log, _) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Mfa(challenge))) = next(&session).await else { panic!("A2F attendue") };
    assert_eq!(challenge.default_method(), Some(MfaMethod::Totp));
    let challenge = Arc::new(challenge);
    // Longueur fausse : aucune requête ne part.
    assert!(session.send(LoginRequest::Mfa { challenge: challenge.clone(), method: MfaMethod::Totp, code: Zeroizing::new("12345".into()) }));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::InvalidCode))));
    assert_eq!(f.count("/auth/mfa/totp"), 0);
    assert!(session.send(LoginRequest::Mfa { challenge, method: MfaMethod::Totp, code: Zeroizing::new("123 456".into()) }));
    let event = next(&session).await;
    let shown = format!("{event:?}");
    assert!(matches!(event, LoginEvent::Step(Ok(LoginStep::Token(_)))), "{shown}");
    let sent = &f.of("/auth/mfa/totp")[0];
    assert_eq!(sent.body, json!({ "code": "123456", "ticket": FAKE_TICKET }));
    assert!(sent.head.contains(&format!("x-fingerprint: {}", FAKE_FINGERPRINT.to_ascii_lowercase())));
    assert_no_secret(&log, &[shown]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_code_and_an_expired_ticket_are_fixed_cases() {
    let f = fake(Box::new(|s, nth| match s.path.as_str() {
        "/experiments" => experiments(),
        "/auth/login" => mfa(true, false, false),
        "/auth/mfa/totp" if nth == 1 => Reply::json(400, json!({ "message": "Texte de Discord à ne jamais montrer", "code": 60008 })),
        "/auth/mfa/totp" => Reply::json(400, json!({ "message": "Texte de Discord à ne jamais montrer", "code": 60006 })),
        _ => Reply::json(404, json!({})),
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Mfa(challenge))) = next(&session).await else { panic!("A2F attendue") };
    let challenge = Arc::new(challenge);
    let code = || Zeroizing::new("123456".to_string());
    assert!(session.send(LoginRequest::Mfa { challenge: challenge.clone(), method: MfaMethod::Totp, code: code() }));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::InvalidCode))));
    assert!(session.send(LoginRequest::Mfa { challenge, method: MfaMethod::Totp, code: code() }));
    let event = next(&session).await;
    assert!(matches!(event, LoginEvent::Step(Err(LoginError::TicketExpired))), "{event:?}");
    assert!(!format!("{event:?}").contains("Discord"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_message_is_sent_only_when_sms_is_offered() {
    let f = fake(Box::new(|s, _| match s.path.as_str() {
        "/experiments" => experiments(),
        "/auth/login" => mfa(false, true, false),
        "/auth/mfa/sms/send" => Reply::json(200, json!({ "phone": "+33•••••12" })),
        _ => Reply::json(404, json!({})),
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Mfa(challenge))) = next(&session).await else { panic!("A2F attendue") };
    assert!(challenge.sms_only());
    assert!(session.send(LoginRequest::Sms { challenge: Arc::new(challenge) }));
    assert!(matches!(next(&session).await, LoginEvent::SmsSent(Ok(()))));
    assert_eq!(f.of("/auth/mfa/sms/send")[0].body, json!({ "ticket": FAKE_TICKET }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limit_gives_its_wait_and_is_never_retried() {
    let f = fake(Box::new(|s, _| {
        if s.path == "/experiments" {
            experiments()
        } else {
            Reply { extra: vec![("Retry-After", "6")], ..Reply::json(429, json!({ "message": "limite", "retry_after": 2.5, "global": false })) }
        }
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::RateLimited(6)))));
    assert_eq!(f.count("/auth/login"), 1, "aucun nouvel essai");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_are_fixed_cases_and_never_discords_text() {
    for (status, body, expected) in [
        (400, json!({ "message": "Données invalides", "errors": { "login": { "_errors": [{ "code": "INVALID_LOGIN", "message": "Texte de Discord" }] } } }), LoginError::InvalidLogin),
        (400, json!({ "errors": { "login": { "_errors": [{ "code": "ACCOUNT_LOGIN_VERIFICATION_EMAIL", "message": "Texte de Discord" }] } } }), LoginError::NewLocation),
        (403, json!({ "message": "Texte de Discord", "code": 40002 }), LoginError::Restricted),
        (500, json!({ "message": "Texte de Discord" }), LoginError::Rejected(500)),
    ] {
        let reply = move || Reply::json(status, body.clone());
        let f = fake(Box::new(move |s, _| if s.path == "/experiments" { experiments() } else { reply() })).await;
        let (session, ..) = open(&f);
        assert!(session.send(password(None)));
        let event = next(&session).await;
        assert!(matches!(&event, LoginEvent::Step(Err(e)) if *e == expected), "{event:?}");
        assert!(!format!("{event:?}").contains("Discord"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_firewall_page_is_a_blocked_case_and_a_required_action_is_not_followed() {
    let f = fake(Box::new(|s, _| {
        if s.path == "/experiments" {
            experiments()
        } else {
            Reply { content_type: "text/html", body: "<html>blocked</html>".into(), ..Reply::json(403, json!({})) }
        }
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::Blocked))));

    let f = fake(Box::new(|s, _| if s.path == "/experiments" { experiments() } else { Reply::json(200, json!({ "token": FAKE_TOKEN, "required_actions": ["UPDATE_PASSWORD"] })) })).await;
    let (session, log, _) = open(&f);
    assert!(session.send(password(None)));
    let event = next(&session).await;
    let shown = format!("{event:?}");
    assert!(matches!(event, LoginEvent::Step(Err(LoginError::RequiredAction))), "{shown}");
    assert_no_secret(&log, &[shown]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_the_attempt_stops_it() {
    let f = fake(Box::new(|s, _| if s.path == "/experiments" { experiments() } else { granted() })).await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    next(&session).await;
    drop(session);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = f.count("/auth/login");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.count("/auth/login"), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_answer_is_never_sent() {
    let f = fake(Box::new(|s, _| if s.path == "/experiments" { experiments() } else { captcha() })).await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Captcha(_))) = next(&session).await else { panic!("défi attendu") };
    let old = std::time::Instant::now().checked_sub(Duration::from_secs(301)).expect("horloge assez avancée");
    let stale = ferrocord::net::captcha::Challenge::new_at("cle-fictive".into(), None, None, None, false, old).unwrap();
    assert!(session.send(password(Some(Solved::new(stale, Solution::new(ANSWER.into()).unwrap())))));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::CaptchaAbandoned))));
    assert_eq!(f.count("/auth/login"), 1, "la réponse périmée ne part pas");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_security_key_alone_is_unsupported_but_with_an_app_code_the_code_is_offered() {
    let f = fake(Box::new(|s, _| {
        if s.path == "/experiments" {
            experiments()
        } else {
            Reply::json(200, json!({ "mfa": true, "ticket": FAKE_TICKET, "totp": false, "sms": false, "backup": false, "webauthn": "demande" }))
        }
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::UnsupportedMfa))));

    let f = fake(Box::new(|s, _| {
        if s.path == "/experiments" {
            experiments()
        } else {
            Reply::json(200, json!({ "mfa": true, "ticket": FAKE_TICKET, "totp": true, "sms": false, "backup": false, "webauthn": "demande" }))
        }
    }))
    .await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    let LoginEvent::Step(Ok(LoginStep::Mfa(challenge))) = next(&session).await else { panic!("A2F attendue") };
    assert_eq!(challenge.default_method(), Some(MfaMethod::Totp));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_over_64_kib_is_a_protocol_error() {
    let f = fake(Box::new(|s, _| if s.path == "/experiments" { experiments() } else { Reply { body: "x".repeat(70_000), ..Reply::json(200, json!({})) } })).await;
    let (session, ..) = open(&f);
    assert!(session.send(password(None)));
    assert!(matches!(next(&session).await, LoginEvent::Step(Err(LoginError::Protocol))));
}
