//! Gardes de la passerelle et de l'API : attente du READY, restrictions du
//! compte, 401 qui ne tuent pas le jeton, reconnexion à la demande.

use crate::support::{ids::*, *};
use ferrocord::state::store::Effect;
use ferrocord::state::{Cmd, Event, Problem};
use serde_json::json;
use std::time::{Duration, Instant};

/// Délai du READY dans les essais : `reconnect_base` (20 ms) × 60.
const READY_WAIT: Duration = Duration::from_millis(1200);

async fn fast_ready_client() -> (FakeGateway, FakeHttp, Client) {
    let gw = FakeGateway::start().await;
    let http = FakeHttp::start().await;
    let mut ep = endpoints(&gw, &http);
    ep.reconnect_base = Duration::from_millis(20);
    let client = Client::start(USER_TOKEN, ep);
    (gw, http, client)
}

/// Identify sans READY : au bout de `READY_WAIT`, le client ferme et revient.
#[tokio::test]
async fn an_identify_never_answered_reconnects_after_the_ready_wait() {
    let (mut gw, _http, _client) = fast_ready_client().await;
    let mut conn = gw.accept().await;
    let at = Instant::now();
    conn.hello_identify(QUIET).await;
    conn.expect_closed().await;
    let waited = at.elapsed();
    assert!(waited >= READY_WAIT - Duration::from_millis(200), "fermé trop tôt : {waited:?}");
    // La tentative suivante arrive (un échec de plus, recul compris).
    let mut again = gw.accept().await;
    again.hello(QUIET).await;
}

/// Les trames de données repoussent l'échéance (un READY lourd sur une ligne
/// lente passe) ; les accusés de battement, eux, ne la repoussent pas.
#[tokio::test]
async fn data_frames_push_the_ready_deadline_back_but_acks_do_not() {
    let (mut gw, _http, _client) = fast_ready_client().await;
    let mut conn = gw.accept().await;
    let start = Instant::now();
    conn.hello_identify(QUIET).await;
    for s in 1..=3 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        conn.dispatch("TYPING_START", s, json!({})).await;
    }
    conn.expect_closed().await;
    assert!(start.elapsed() >= Duration::from_millis(2500), "les trames n'ont pas repoussé l'échéance : {:?}", start.elapsed());

    let mut conn = gw.accept().await;
    let start = Instant::now();
    conn.hello_identify(QUIET).await;
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        conn.heartbeat_ack().await;
    }
    conn.expect_closed().await;
    assert!(start.elapsed() < Duration::from_millis(1800), "des accusés ont repoussé l'échéance : {:?}", start.elapsed());
}

/// Une session qui a reçu son READY n'est plus soumise à l'échéance : au repos,
/// sans aucune trame de données bien au-delà de l'attente du READY (600 ms avec
/// la base de 10 ms de `connected`), elle n'est ni fermée ni relancée.
#[tokio::test]
async fn an_established_session_is_not_cut_by_the_ready_wait() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(s.gw.try_accept().is_none(), "une nouvelle connexion est arrivée");
    // La connexion est toujours ouverte : aucune fermeture n'arrive.
    let closed = tokio::time::timeout(Duration::from_millis(100), s.conn.closed_with()).await;
    assert!(closed.is_err(), "la session a été fermée au repos");
}

/// 401 portant un autre code que « jeton mort » : refus de l'action, le jeton est gardé.
#[tokio::test]
async fn a_401_with_another_code_is_a_refused_action_not_a_dead_token() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &messages_path(GENERAL), [Response::raw(401, json!({ "message": "Action non permise", "code": 20001 }))]);
    let nonce = s.client.post(GENERAL, "essai");
    s.client.until("envoi refusé", |e| matches!(e, Event::SendError { nonce: n, .. } if *n == nonce)).await;
    assert!(s.client.effects.iter().all(|e| !matches!(e, Effect::Fatal { .. })), "{:?}", s.client.effects);
    // Le code 50014 (jeton invalide, documentation publique) reste un jeton mort.
    s.http.on("POST", &messages_path(GENERAL), [Response::raw(401, json!({ "message": "Invalid authentication token provided", "code": 50014 }))]);
    s.client.post(GENERAL, "encore");
    s.client.until("jeton refusé", |e| matches!(e, Event::Fatal { bad_token: true, .. })).await;
}

fn posts(http: &FakeHttp) -> usize {
    http.requests().iter().filter(|r| r.method == "POST" && r.path.starts_with(&messages_path(GENERAL))).count()
}

/// 40002 : plus aucune requête ne part, lecture comprise, jusqu'à « Reconnecter » ;
/// la bannière est annoncée, puis levée.
#[tokio::test]
async fn an_account_restriction_stops_all_traffic_until_reconnect() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &messages_path(GENERAL), [Response::raw(403, json!({ "message": "Vérification requise", "code": 40002 }))]);
    let first = s.client.post(GENERAL, "un");
    s.client.until("restriction annoncée", |e| matches!(e, Event::AccountRestricted(true))).await;
    s.client.until("envoi refusé", |e| matches!(e, Event::SendError { nonce, error: Problem::AccountRestricted, .. } if *nonce == first)).await;
    assert!(s.client.store.account_restricted);
    assert_eq!(posts(&s.http), 1);

    // Écriture et lecture : refusées sur place, rien ne part.
    let second = s.client.post(GENERAL, "deux");
    s.client.until("refus local", |e| matches!(e, Event::SendError { nonce, error: Problem::AccountRestricted, .. } if *nonce == second)).await;
    s.client.send(Cmd::History { channel_id: GENERAL, before: None });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(posts(&s.http), 1, "aucune écriture de plus");
    assert!(s.http.requests().iter().all(|r| r.method != "GET" || !r.path.starts_with(&messages_path(GENERAL))), "aucune lecture");

    // Reconnexion demandée : tout est levé, les requêtes repartent.
    s.client.send(Cmd::Reconnect);
    s.client.until("restriction levée", |e| matches!(e, Event::AccountRestricted(false))).await;
    assert!(!s.client.store.account_restricted);
    s.http.on("POST", &messages_path(GENERAL), [Response::error(400, "refus ordinaire")]);
    s.client.post(GENERAL, "trois");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(posts(&s.http), 2);
}

/// 50007 : ce salon-là n'accepte plus d'envoi ; un autre salon n'est pas touché.
#[tokio::test]
async fn a_channel_that_answered_50007_refuses_later_sends_locally() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &messages_path(GENERAL), [Response::raw(403, json!({ "message": "Cannot send messages to this user", "code": 50007 }))]);
    let first = s.client.post(GENERAL, "un");
    s.client.until("envoi refusé", |e| matches!(e, Event::SendError { nonce, error: Problem::NotMessageable, .. } if *nonce == first)).await;
    let second = s.client.post(GENERAL, "deux");
    s.client.until("refus local", |e| matches!(e, Event::SendError { nonce, error: Problem::NotMessageable, .. } if *nonce == second)).await;
    assert_eq!(posts(&s.http), 1);
    assert!(!s.client.store.account_restricted);
}

async fn established_slow(base: Duration) -> (FakeGateway, Client, GwConn) {
    let mut gw = FakeGateway::start().await;
    let http = FakeHttp::start().await;
    let mut ep = endpoints(&gw, &http);
    ep.reconnect_base = base;
    let mut client = Client::start(USER_TOKEN, ep);
    let mut conn = gw.accept().await;
    conn.hello_identify(QUIET).await;
    conn.send(ready_with_resume(&gw, "ready_user_classic")).await;
    client.until("READY", |e| matches!(e, Event::Ready { .. })).await;
    (gw, client, conn)
}

/// « Reconnecter maintenant » écourte l'attente du recul ; dix demandes rapprochées
/// donnent une seule tentative.
#[tokio::test]
async fn reconnect_now_cuts_the_wait_short_and_close_requests_merge() {
    let (mut gw, client, mut conn) = established_slow(Duration::from_secs(30)).await;
    conn.close(4000).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let at = Instant::now();
    for _ in 0..5 {
        client.send(Cmd::Reconnect);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut first = gw.accept().await;
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
    assert_eq!(first.hello_resume(QUIET).await["session_id"], "session-fictive-0001");
    // L'essai échoue ; d'autres demandes rapprochées ne relancent rien avant l'écart minimal.
    first.drop_abruptly();
    for _ in 0..5 {
        client.send(Cmd::Reconnect);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(gw.try_accept().is_none(), "une demande de plus a relancé une tentative");
}

/// Un message envoyé pendant que la session n'est pas établie réveille la reconnexion.
#[tokio::test]
async fn a_message_sent_while_disconnected_wakes_the_reconnection() {
    let (mut gw, client, mut conn) = established_slow(Duration::from_secs(30)).await;
    conn.close(4000).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let at = Instant::now();
    client.post(GENERAL, "pendant la coupure");
    let mut again = gw.accept().await;
    assert!(at.elapsed() < Duration::from_secs(3), "{:?}", at.elapsed());
    again.hello_resume(QUIET).await;
}
