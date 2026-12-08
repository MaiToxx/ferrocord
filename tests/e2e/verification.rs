//! Vérification (captcha) résolue par la personne, puis rejouée UNE fois (lot
//! L106) : rejoindre un serveur, demande d'ami, acceptation, message privé.
//! Le vrai `net::connect` et le vrai `state::Store` face au faux serveur ; la
//! réponse de la personne est donnée à la place de la fenêtre de vérification.
//! Rien ne quitte 127.0.0.1.

use crate::support::*;
use ferrocord::state::challenge::{ChallengeEvent, Target};
use ferrocord::state::relations::{RelationsAction, RelationsCmd, RelationsEvent, RelationsNotice};
use ferrocord::state::servers::{Failure, ServerEvent, ServerNotice};
use ferrocord::state::{Cmd, Event};
use serde_json::{json, Value};
use std::time::Instant;

const CAROL: u64 = 1000000000000000005;
const ANSWER: &str = "reponse-de-test";

fn challenge() -> Response {
    Response::raw(400, json!({ "captcha_key": ["captcha-required"], "captcha_sitekey": "cle-fictive", "captcha_service": "hcaptcha", "captcha_rqtoken": "rqtoken-de-test", "captcha_session_id": "session-de-test" }))
}

fn no_content() -> Response {
    Response { body: String::new(), ..Response::raw(204, Value::Null) }
}

fn offered(e: &Event) -> bool {
    matches!(e, Event::Challenge(ChallengeEvent::Offer(_)))
}

/// Le défi en attente dans le magasin : sa cible et son numéro.
fn pending(s: &Setup) -> (Target, u64) {
    let p = s.client.store.challenge.pending().unwrap_or_else(|| panic!("défi attendu"));
    (p.target.clone(), p.request)
}

/// La personne résout le défi : le geste est rejoué.
fn solve(s: &mut Setup) {
    let (target, request) = pending(s);
    let solved = s.client.store.challenge.solve(&target, request, ANSWER.into(), Instant::now()).unwrap_or_else(|e| panic!("réponse refusée : {e:?}"));
    s.client.send(Cmd::Replay { request, solved });
}

fn has_replay_headers(r: &Request) -> bool {
    let get = |name: &str| r.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    get("x-captcha-key") == Some(ANSWER) && get("x-captcha-rqtoken") == Some("rqtoken-de-test") && get("x-captcha-session-id") == Some("session-de-test")
}

#[tokio::test]
async fn a_join_is_replayed_once_with_the_answer() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", "/api/v10/invites/abc", [challenge(), Response::ok(fixture("rest_invite_accept"))]);
    assert!(s.client.store.join_invite("abc"));
    s.client.flush();
    let first = s.http.next_request().await;
    assert!(!first.headers.iter().any(|(n, _)| n.starts_with("x-captcha")), "le premier envoi n'a pas de réponse");
    s.client.until("défi posé", offered).await;
    assert_eq!(pending(&s).0, Target::Invite { code: "abc".into() });
    solve(&mut s);
    let second = s.http.next_request().await;
    assert_eq!((second.method.as_str(), second.path.as_str()), ("POST", "/api/v10/invites/abc"));
    assert!(has_replay_headers(&second), "{:?}", second.headers);
    s.client.until("rejoint", |e| matches!(e, Event::Servers(ServerEvent::Joined { .. }))).await;
    assert_eq!(s.client.store.servers.take_notice(), Some(ServerNotice::Joined { name: "Club fictif".into(), verify: true }));
    assert!(s.client.store.challenge.pending().is_none());
    assert_eq!(s.http.requests().len(), 2);
}

#[tokio::test]
async fn a_join_challenge_the_person_cancels_is_never_replayed() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", "/api/v10/invites/abc", [challenge(), Response::error(404, "Unknown Invite")]);
    assert!(s.client.store.join_invite("abc"));
    s.client.flush();
    s.http.next_request().await;
    s.client.until("défi posé", offered).await;
    let (target, request) = pending(&s);
    // Annuler : le repli d'avant, sans nouvelle requête.
    s.client.store.challenge.clear();
    s.client.store.challenge_abandoned(&target, request, false);
    assert_eq!(s.client.store.servers.take_notice(), Some(ServerNotice::Failed { action: ferrocord::state::servers::ServerAction::Join, failure: Failure::Captcha }));
    assert_eq!(s.http.requests().len(), 1, "jamais retenté");
    // La même invitation, demandée à nouveau, repart de zéro.
    assert!(s.client.store.join_invite("abc"));
    s.client.flush();
    s.client.until("inconnue", |e| matches!(e, Event::Servers(ServerEvent::Failed { failure: Failure::NotFound, .. }))).await;
}

#[tokio::test]
async fn a_second_challenge_after_the_replay_is_not_asked_again() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", "/api/v10/invites/abc", [challenge(), challenge(), Response::ok(fixture("rest_invite_accept"))]);
    assert!(s.client.store.join_invite("abc"));
    s.client.flush();
    s.http.next_request().await;
    s.client.until("défi posé", offered).await;
    solve(&mut s);
    s.http.next_request().await;
    s.client.until("refusé à nouveau", |e| matches!(e, Event::Challenge(ChallengeEvent::Again { .. }))).await;
    assert!(s.client.store.challenge.pending().is_none(), "aucun nouveau défi n'est posé");
    assert_eq!(s.client.store.servers.take_notice(), Some(ServerNotice::Failed { action: ferrocord::state::servers::ServerAction::Join, failure: Failure::Captcha }));
    assert_eq!(s.http.requests().len(), 2, "un envoi et un seul rejeu");
}

#[tokio::test]
async fn a_replay_for_another_request_number_sends_nothing() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", "/api/v10/invites/abc", [challenge(), Response::ok(fixture("rest_invite_accept"))]);
    assert!(s.client.store.join_invite("abc"));
    s.client.flush();
    s.http.next_request().await;
    s.client.until("défi posé", offered).await;
    let (target, request) = pending(&s);
    let solved = s.client.store.challenge.solve(&target, request, ANSWER.into(), Instant::now()).unwrap_or_else(|e| panic!("{e:?}"));
    // Mauvais numéro : rien ne part.
    s.client.send(Cmd::Replay { request: request + 100, solved });
    // Un envoi qui suit prouve que le réseau a déjà traité la commande d'avant.
    s.http.on("POST", "/api/v10/users/@me/relationships", [no_content()]);
    s.client.send(Cmd::Relations(RelationsCmd::AddFriend { username: "carol_fictive".into(), note: None }));
    s.client.until("demande envoyée", |e| matches!(e, Event::Relations(RelationsEvent::RequestSent { .. }))).await;
    let sent: Vec<_> = s.http.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(sent, vec!["/api/v10/invites/abc".to_string(), "/api/v10/users/@me/relationships".to_string()]);
}

#[tokio::test]
async fn a_friend_request_is_replayed_with_the_same_body() {
    let mut s = connected(USER_TOKEN, "ready_user_social").await;
    s.http.on("POST", "/api/v10/users/@me/relationships", [challenge(), no_content()]);
    s.client.send(Cmd::Relations(RelationsCmd::AddFriend { username: "carol_fictive".into(), note: Some("Salut !".into()) }));
    let first = s.http.next_request().await;
    s.client.until("défi posé", offered).await;
    assert_eq!(pending(&s).0, Target::Friend { name: "carol_fictive".into() });
    solve(&mut s);
    let second = s.http.next_request().await;
    assert!(has_replay_headers(&second), "{:?}", second.headers);
    assert_eq!(second.json(), first.json(), "le même geste, rien de plus");
    s.client.until("demande envoyée", |e| matches!(e, Event::Relations(RelationsEvent::RequestSent { .. }))).await;
}

#[tokio::test]
async fn an_abandoned_friend_request_falls_back_to_the_official_app_message() {
    let mut s = connected(USER_TOKEN, "ready_user_social").await;
    s.http.on("POST", "/api/v10/users/@me/relationships", [challenge()]);
    s.client.send(Cmd::Relations(RelationsCmd::AddFriend { username: "carol_fictive".into(), note: None }));
    s.client.until("défi posé", offered).await;
    let (target, request) = pending(&s);
    s.client.store.challenge.clear();
    s.client.store.challenge_abandoned(&target, request, false);
    assert_eq!(s.client.store.relations.take_notice(), Some(RelationsNotice::Captcha { action: RelationsAction::AddFriend }));
}

#[tokio::test]
async fn an_acceptance_and_a_direct_message_are_replayed_too() {
    let mut s = connected(USER_TOKEN, "ready_user_social").await;
    let accept = format!("/api/v10/users/@me/relationships/{CAROL}");
    s.http.on("PUT", &accept, [challenge(), no_content()]);
    s.client.send(Cmd::Relations(RelationsCmd::Accept { user_id: CAROL }));
    s.http.next_request().await;
    s.client.until("défi posé", offered).await;
    assert_eq!(pending(&s).0, Target::Accept { user_id: CAROL });
    solve(&mut s);
    let second = s.http.next_request().await;
    assert_eq!(second.path, accept);
    assert!(has_replay_headers(&second), "{:?}", second.headers);
    assert_eq!(second.json(), json!({ "confirm_stranger_request": true }));
    s.client.until("accepté", |e| matches!(e, Event::Relations(RelationsEvent::Done { .. }))).await;

    // « Envoyer un message » depuis une carte de profil : même mécanisme.
    s.http.on("POST", "/api/v10/users/@me/channels", [challenge(), Response::ok(fixture("rest_dm_create"))]);
    s.client.send(Cmd::OpenDm { user_id: CAROL });
    s.client.until("défi posé", offered).await;
    assert_eq!(pending(&s).0, Target::Dm { user_id: CAROL });
    solve(&mut s);
    s.client.until("MP ouvert", |e| matches!(e, Event::DmOpened { .. })).await;
    let sent: Vec<_> = s.http.requests().into_iter().filter(|r| r.path == "/api/v10/users/@me/channels").collect();
    assert_eq!(sent.len(), 2);
    assert!(has_replay_headers(&sent[1]), "{:?}", sent[1].headers);
}

#[tokio::test]
async fn two_challenged_acceptances_keep_their_own_gesture() {
    const DAVE: u64 = 1000000000000000006;
    let mut s = connected(USER_TOKEN, "ready_user_social").await;
    let first = format!("/api/v10/users/@me/relationships/{CAROL}");
    let second = format!("/api/v10/users/@me/relationships/{DAVE}");
    s.http.on("PUT", &first, [challenge(), no_content()]);
    s.http.on("PUT", &second, [challenge()]);
    s.client.send(Cmd::Relations(RelationsCmd::Accept { user_id: CAROL }));
    s.client.until("premier défi posé", offered).await;
    // Le second défi arrive pendant que le premier attend : repli d'avant pour lui seul.
    s.client.send(Cmd::Relations(RelationsCmd::Accept { user_id: DAVE }));
    s.client.until("second défi refusé par le magasin", offered).await;
    // Le second changement d'amis passe par la file : son attente est annoncée d'abord.
    assert_eq!(s.client.store.relations.take_notice(), Some(RelationsNotice::Queued { waiting: 1, every_s: 2 }));
    assert_eq!(s.client.store.relations.take_notice(), Some(RelationsNotice::Captcha { action: RelationsAction::Accept }));
    assert_eq!(pending(&s).0, Target::Accept { user_id: CAROL });
    solve(&mut s);
    s.client.until("premier accepté", |e| matches!(e, Event::Relations(RelationsEvent::Done { .. }))).await;
    let sent: Vec<_> = s.http.requests().into_iter().filter(|r| r.path == first).collect();
    assert_eq!(sent.len(), 2);
    assert!(!has_replay_headers(&sent[0]));
    assert!(has_replay_headers(&sent[1]), "{:?}", sent[1].headers);
    let other: Vec<_> = s.http.requests().into_iter().filter(|r| r.path == second).collect();
    assert_eq!(other.len(), 1, "le second n'est pas rejoué");
}
