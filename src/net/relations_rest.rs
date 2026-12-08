//! Écritures sociales et accusés de lecture (points d'API réservés aux
//! comptes utilisateur, autorisés par l'utilisateur le 13 novembre 2026).
//! Chacune suit un geste de l'utilisateur et passe par `api`, donc par le
//! limiteur de débit commun. Liste et sources : `docs/passerelle-utilisateur.md`.
//!
//! Aucun en-tête propre au client officiel n'est ajouté (ni
//! `X-Super-Properties` ni `X-Context-Properties`) : si Discord exige une
//! vérification (captcha), la personne la résout elle-même dans la fenêtre
//! de Ferrocord pour ajouter un ami, accepter une demande et ouvrir un message
//! privé (le geste est rejoué une fois) ; les autres gestes sont refusés et
//! l'utilisateur est invité à les faire dans l'application officielle.

use super::super::ratelimit::Route;
use super::super::raw::RawChannel;
use super::super::relations as parse;
use super::super::captcha::Solved;
use super::{api_with, ApiError, Ctx};
use crate::state::model::DISCORD_EPOCH;
use crate::state::relations::{Done, RelationsAction, RelationsCmd, RelationsEvent};
use crate::state::challenge::Target;
use crate::state::{Cmd, Event, Problem};
use reqwest::Method;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// Attente maximale d'une écriture avant de partir : au-delà, l'échec est
/// annoncé (l'utilisateur peut recommencer).
const SOCIAL_MAX_WAIT: Duration = Duration::from_secs(10);

/// Réponse d'erreur qui demande un captcha (`captcha_key`, documentation
/// communautaire « CAPTCHA Handling »).
pub(super) fn is_captcha(v: Option<&Value>) -> bool {
    v.is_some_and(|v| v.get("captcha_key").is_some())
}

struct Request {
    route: Route,
    method: Method,
    /// Chemin sous la racine de l'API.
    path: String,
    body: Option<Value>,
}

/// Jours écoulés depuis l'époque de Discord (`last_viewed` d'un accusé).
fn days_since_epoch(now_ms: i64) -> i64 {
    (now_ms - DISCORD_EPOCH as i64).max(0) / 86_400_000
}

fn request(cmd: &RelationsCmd, now_ms: i64) -> Request {
    let r = |template: &'static str, major: u64, method: Method, path: String, body: Option<Value>| Request { route: Route { template, major }, method, path, body };
    match cmd {
        RelationsCmd::Ack { channel_id, message_id } => r(
            "POST /channels/{}/messages/{}/ack",
            *channel_id,
            Method::POST,
            format!("/channels/{channel_id}/messages/{message_id}/ack"),
            Some(json!({ "token": null, "last_viewed": days_since_epoch(now_ms) })),
        ),
        // Accusé posé à la main juste avant le message (docs.discord.food,
        // « Read State », Acknowledge Message : `manual`, `mention_count`).
        RelationsCmd::Unack { channel_id, message_id, mentions } => r(
            "POST /channels/{}/messages/{}/ack",
            *channel_id,
            Method::POST,
            format!("/channels/{channel_id}/messages/{}/ack", message_id.saturating_sub(1)),
            Some(json!({ "manual": true, "mention_count": mentions })),
        ),
        RelationsCmd::AckBulk(list) => r(
            "POST /read-states/ack-bulk",
            0,
            Method::POST,
            "/read-states/ack-bulk".into(),
            Some(json!({ "read_states": list.iter().map(|(c, m)| json!({ "channel_id": c.to_string(), "message_id": m.to_string(), "read_state_type": 0 })).collect::<Vec<_>>() })),
        ),
        // `note` (non documenté officiellement ; docs.discord.food, « Send Friend
        // Request » : 120 caractères au plus) n'est envoyé que s'il y a un texte.
        RelationsCmd::AddFriend { username, note } => {
            let mut body = json!({ "username": username });
            if let Some(n) = note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                body["note"] = json!(n.chars().take(crate::state::relations::NOTE_MAX).collect::<String>());
            }
            r("POST /users/@me/relationships", 0, Method::POST, "/users/@me/relationships".into(), Some(body))
        }
        // `confirm_stranger_request` (docs.discord.food, « Create Relationship ») : sans lui, Discord
        // refuse la demande d'une personne sans ami ni serveur en commun (« Tu dois confirmer la
        // demande d'ami »). Le clic sur « Accepter » est ce consentement.
        RelationsCmd::Accept { user_id } => r("PUT /users/@me/relationships/{}", 0, Method::PUT, format!("/users/@me/relationships/{user_id}"), Some(json!({ "confirm_stranger_request": true }))),
        RelationsCmd::Block { user_id } => r("PUT /users/@me/relationships/{}", 0, Method::PUT, format!("/users/@me/relationships/{user_id}"), Some(json!({ "type": 2 }))),
        RelationsCmd::Remove { user_id } => r("DELETE /users/@me/relationships/{}", 0, Method::DELETE, format!("/users/@me/relationships/{user_id}"), None),
        RelationsCmd::Unignore { user_id } => r("DELETE /users/@me/relationships/{}/ignore", 0, Method::DELETE, format!("/users/@me/relationships/{user_id}/ignore"), None),
        RelationsCmd::OpenDm { user_id } => r("POST /users/@me/channels", 0, Method::POST, "/users/@me/channels".into(), Some(json!({ "recipients": [user_id.to_string()] }))),
        RelationsCmd::CreateGroup { recipients } => r(
            "POST /users/@me/channels",
            0,
            Method::POST,
            "/users/@me/channels".into(),
            Some(json!({ "recipients": recipients.iter().map(u64::to_string).collect::<Vec<_>>() })),
        ),
        RelationsCmd::AddRecipient { channel_id, user_id } => r("PUT /channels/{}/recipients/{}", *channel_id, Method::PUT, format!("/channels/{channel_id}/recipients/{user_id}"), None),
        RelationsCmd::RemoveRecipient { channel_id, user_id } => r("DELETE /channels/{}/recipients/{}", *channel_id, Method::DELETE, format!("/channels/{channel_id}/recipients/{user_id}"), None),
        RelationsCmd::Rename { channel_id, name } => r("PATCH /channels/{}", *channel_id, Method::PATCH, format!("/channels/{channel_id}"), Some(json!({ "name": name }))),
        // Modify Channel d'un MP de groupe : `icon` (image `data:`) est documenté ;
        // `owner` l'est sur docs.discord.food (« Modify Channel », paramètres d'un Group DM).
        RelationsCmd::SetIcon { channel_id, icon } => r("PATCH /channels/{}", *channel_id, Method::PATCH, format!("/channels/{channel_id}"), Some(json!({ "icon": icon }))),
        RelationsCmd::Transfer { channel_id, user_id } => r("PATCH /channels/{}", *channel_id, Method::PATCH, format!("/channels/{channel_id}"), Some(json!({ "owner": user_id.to_string() }))),
        RelationsCmd::Close { channel_id } => r("DELETE /channels/{}", *channel_id, Method::DELETE, format!("/channels/{channel_id}"), None),
        // docs.discord.food, « Relationships » : Ignore User, Modify Relationship (`nickname`, amis seulement).
        RelationsCmd::Ignore { user_id } => r("PUT /users/@me/relationships/{}/ignore", 0, Method::PUT, format!("/users/@me/relationships/{user_id}/ignore"), None),
        RelationsCmd::Nickname { user_id, nickname } => r("PATCH /users/@me/relationships/{}", 0, Method::PATCH, format!("/users/@me/relationships/{user_id}"), Some(json!({ "nickname": nickname }))),
        // docs.discord.food, « Channels » : Update Message Request (`consent_status` 2 = ACCEPTED), Reject Message Request.
        RelationsCmd::AcceptRequest { channel_id } => r("PUT /channels/{}/recipients/@me", *channel_id, Method::PUT, format!("/channels/{channel_id}/recipients/@me"), Some(json!({ "consent_status": 2 }))),
        RelationsCmd::RejectRequest { channel_id } => r("DELETE /channels/{}/recipients/@me", *channel_id, Method::DELETE, format!("/channels/{channel_id}/recipients/@me"), None),
    }
}

/// Issue d'un changement d'ami, pour la file espacée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    Fait,
    /// Limite de débit ou pare-feu : la file fait une pause.
    Limite,
    /// Discord veut un captcha : la file est vidée.
    Captcha,
}

/// Changements d'amis qui passent un par un par la file espacée (les
/// renommages, accusés de lecture et le reste partent comme avant).
pub(super) fn spaced(cmd: &RelationsCmd) -> bool {
    matches!(cmd, RelationsCmd::AddFriend { .. } | RelationsCmd::Accept { .. } | RelationsCmd::Remove { .. } | RelationsCmd::Block { .. } | RelationsCmd::Ignore { .. })
}

/// Écart fixe entre deux changements d'amis. Aucun hasard : un rythme
/// régulier et documenté, pas une imitation de comportement humain. Valeurs
/// propres à Ferrocord (un changement toutes les 2 s, « tout accepter » de
/// vingt demandes dure donc moins d'une minute).
const GAP: Duration = Duration::from_secs(2);
/// Écart plus long une fois `BURST` changements faits dans la dernière minute.
const GAP_LONG: Duration = Duration::from_secs(6);
/// 4 changements en 45 s : « tout accepter » passe en écart long dès le
/// quatrième, avant que la cadence ne ressemble à un script.
const BURST: usize = 4;
const BURST_WINDOW: Duration = Duration::from_secs(45);
/// Pause de la file après un refus pour limite de débit.
const PAUSE_LIMITED: Duration = Duration::from_secs(60);

/// Rythme de la file d'amis : pur, l'heure est un paramètre.
pub(super) struct Rythme {
    gap: Duration,
    gap_long: Duration,
    burst: usize,
    window: Duration,
    pause: Duration,
    /// Fins des derniers changements (dans la fenêtre).
    done: std::collections::VecDeque<std::time::Instant>,
    /// Pas de changement avant cet instant.
    not_before: Option<std::time::Instant>,
}

impl Rythme {
    pub(super) fn new() -> Self {
        Self::with(GAP, GAP_LONG, BURST, BURST_WINDOW, PAUSE_LIMITED)
    }

    fn with(gap: Duration, gap_long: Duration, burst: usize, window: Duration, pause: Duration) -> Self {
        Self { gap, gap_long, burst, window, pause, done: Default::default(), not_before: None }
    }

    /// Attente avant de pouvoir envoyer le prochain changement à l'instant `now`.
    pub(super) fn wait(&self, now: std::time::Instant) -> Duration {
        self.not_before.map_or(Duration::ZERO, |t| t.saturating_duration_since(now))
    }

    /// Un changement vient de se terminer : l'écart suivant en découle.
    pub(super) fn sent(&mut self, now: std::time::Instant) {
        while self.done.front().is_some_and(|t| now.saturating_duration_since(*t) >= self.window) {
            self.done.pop_front();
        }
        self.done.push_back(now);
        let gap = if self.done.len() >= self.burst { self.gap_long } else { self.gap };
        self.not_before = Some(self.not_before.map_or(now + gap, |t| t.max(now + gap)));
    }

    /// Refus pour limite de débit : pause fixe.
    pub(super) fn limited(&mut self, now: std::time::Instant) {
        self.not_before = Some(self.not_before.map_or(now + self.pause, |t| t.max(now + self.pause)));
    }

    /// Écart ordinaire, en secondes (pour l'affichage).
    pub(super) fn gap_secs(&self) -> u32 {
        u32::try_from(self.gap.as_secs().max(1)).unwrap_or(1)
    }
}

/// File unique des changements d'amis : un à la fois, espacés par `rythme`.
/// `waiting` : changements acceptés et pas encore traités. `announce(n,
/// secondes)` est appelé une fois par rafale quand un changement doit
/// attendre. Un captcha vide la file : chaque action restante signale son échec.
pub(super) async fn spaced_queue<F, Fut>(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<RelationsCmd>,
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    mut rythme: Rythme,
    mut execute: F,
    fail: impl Fn(RelationsCmd),
    announce: impl Fn(u32, u32),
) where
    F: FnMut(RelationsCmd) -> Fut,
    Fut: std::future::Future<Output = Issue>,
{
    use std::sync::atomic::Ordering;
    let mut announced = false;
    while let Some(cmd) = rx.recv().await {
        let wait = rythme.wait(std::time::Instant::now());
        if !wait.is_zero() {
            if !announced {
                announced = true;
                announce(u32::try_from(waiting.load(Ordering::SeqCst)).unwrap_or(u32::MAX), rythme.gap_secs());
            }
            tokio::time::sleep(wait).await;
        }
        let issue = execute(cmd).await;
        let now = std::time::Instant::now();
        rythme.sent(now);
        match issue {
            Issue::Fait => {}
            Issue::Limite => rythme.limited(now),
            Issue::Captcha => {
                while let Ok(rest) = rx.try_recv() {
                    waiting.fetch_sub(1, Ordering::SeqCst);
                    fail(rest);
                }
            }
        }
        if waiting.fetch_sub(1, Ordering::SeqCst) <= 1 {
            announced = false;
        }
    }
}

/// Tâche de la file d'amis d'une connexion.
pub(super) async fn run_spaced(ctx: Arc<Ctx>, rx: tokio::sync::mpsc::UnboundedReceiver<RelationsCmd>, waiting: Arc<std::sync::atomic::AtomicUsize>) {
    let (c1, c2) = (ctx.clone(), ctx.clone());
    spaced_queue(
        rx,
        waiting,
        Rythme::new(),
        move |cmd| run_issue(c1.clone(), cmd),
        move |cmd| {
            // Captcha : le reste de la file est abandonné, chaque action le dit.
            let action = cmd.action();
            c2.out.send(Event::Relations(RelationsEvent::Captcha { action }));
        },
        {
            let ctx = ctx.clone();
            move |n, every_s| ctx.out.send(Event::Relations(RelationsEvent::Queued { waiting: n, every_s }))
        },
    )
    .await;
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: RelationsCmd) {
    run_with(ctx, cmd, None).await;
}

/// Rejeu après la vérification de la personne : une seule fois, hors de la file
/// espacée (c'est la suite d'un geste déjà passé par elle, l'écart n'est pas doublé).
pub(super) async fn run_replayed(ctx: Arc<Ctx>, cmd: RelationsCmd, solved: Solved, request: u64) {
    run_with(ctx, cmd, Some((solved, request))).await;
}

/// Cible d'un défi posé à ce geste, s'il peut être rejoué.
fn target(cmd: &RelationsCmd) -> Option<Target> {
    match cmd {
        RelationsCmd::AddFriend { username, .. } => Some(Target::Friend { name: username.clone() }),
        RelationsCmd::Accept { user_id } => Some(Target::Accept { user_id: *user_id }),
        RelationsCmd::OpenDm { user_id } => Some(Target::Dm { user_id: *user_id }),
        _ => None,
    }
}

/// Un geste de la file espacée : le défi éventuel est d'abord offert à la personne
/// (geste gardé, rejoué une fois), puis `Issue::Captcha` fait vider le reste de la file.
pub(super) async fn run_issue(ctx: Arc<Ctx>, cmd: RelationsCmd) -> Issue {
    run_with(ctx, cmd, None).await
}

/// Issue d'un changement d'ami d'après le résultat de la requête et le fait
/// qu'elle ait reçu au moins un 429 (même rejoué avec succès). Un défi de
/// vérification vide la file comme un captcha : le geste défié est déjà gardé
/// pour être rejoué une fois, les suivants échouent.
fn classify(result: &Result<String, ApiError>, got_429: bool) -> Issue {
    match result {
        Err(ApiError::Captcha | ApiError::Challenge(_)) => Issue::Captcha,
        Err(ApiError::Blocked(_) | ApiError::Other(Problem::TooManyRequests)) => Issue::Limite,
        _ if got_429 => Issue::Limite,
        _ => Issue::Fait,
    }
}

async fn run_with(ctx: Arc<Ctx>, cmd: RelationsCmd, replay: Option<(Solved, u64)>) -> Issue {
    let action = cmd.action();
    let req = request(&cmd, chrono::Utc::now().timestamp_millis());
    let url = format!("{}{}", ctx.api_root, req.path);
    let limits_before = ctx.limited_count();
    let result = api_with(&ctx, req.route, req.method, &url, req.body, SOCIAL_MAX_WAIT, std::future::pending(), replay.as_ref().map(|(s, _)| s)).await;
    // Un 429 rejoué avec succès compte aussi : la file marque sa pause.
    let issue = classify(&result, ctx.limited_count() != limits_before);
    match result {
        Ok(body) => match cmd {
            RelationsCmd::AddFriend { username, .. } => ctx.out.send(Event::Relations(RelationsEvent::RequestSent { username })),
            RelationsCmd::OpenDm { user_id } => opened(&ctx, &body, Some(user_id)),
            RelationsCmd::CreateGroup { .. } => opened(&ctx, &body, None),
            // Demande acceptée : la réponse est le MP, sans son drapeau de demande.
            RelationsCmd::AcceptRequest { .. } => {
                if let Some(e) = parse::private_channel(&body) {
                    ctx.out.send(Event::Relations(e));
                }
            }
            // Retrait accepté par Discord (ami retiré, demande annulée, blocage levé) :
            // appliqué tout de suite, sans dépendre du RELATIONSHIP_REMOVE de la
            // passerelle, qui le répétera sans effet. Sans cela, un blocage levé dont
            // l'événement ne venait pas laissait les messages masqués.
            RelationsCmd::Remove { user_id } => ctx.out.send(Event::Relations(RelationsEvent::RelationRemove { id: user_id })),
            RelationsCmd::Block { user_id } => done(&ctx, user_id, Done::Blocked),
            RelationsCmd::Accept { user_id } => done(&ctx, user_id, Done::Accepted),
            RelationsCmd::Ignore { user_id } => done(&ctx, user_id, Done::Ignored),
            RelationsCmd::Nickname { user_id, nickname } => ctx.out.send(Event::Relations(RelationsEvent::RelationUpdate { id: user_id, kind: None, nickname: Some(nickname), ignored: None })),
            RelationsCmd::Unignore { user_id } => ctx.out.send(Event::Relations(RelationsEvent::RelationUpdate { id: user_id, kind: None, nickname: None, ignored: Some(false) })),
            // MP et groupes : même principe, la réponse suffit. MP fermé, groupe quitté
            // ou demande refusée : la conversation sort de la liste.
            RelationsCmd::Close { channel_id } | RelationsCmd::RejectRequest { channel_id } => ctx.out.send(Event::ChannelDelete { guild_id: None, id: channel_id }),
            // Groupe renommé, icône ou propriétaire changés : la réponse est le groupe.
            // Ajout à un MP à deux : la réponse est le groupe créé (sinon elle est vide,
            // et le nouveau membre vient par CHANNEL_RECIPIENT_ADD).
            RelationsCmd::Rename { .. } | RelationsCmd::SetIcon { .. } | RelationsCmd::Transfer { .. } | RelationsCmd::AddRecipient { .. } => updated(&ctx, &body),
            RelationsCmd::RemoveRecipient { channel_id, user_id } => ctx.out.send(Event::Relations(RelationsEvent::RecipientRemove { channel_id, user_id })),
            // Le reste revient par la passerelle (MESSAGE_ACK).
            _ => {}
        },
        Err(ApiError::Challenge(challenge)) => match target(&cmd) {
            Some(target) => ctx.challenged(target, Cmd::Relations(cmd), *challenge, replay.map(|(_, request)| request)),
            None => ctx.out.send(Event::Relations(RelationsEvent::Captcha { action })),
        },
        Err(ApiError::Captcha) => ctx.out.send(Event::Relations(RelationsEvent::Captcha { action })),
        // Accusé perdu ou refusé : voir `ack_failure`.
        Err(e) => match ack_failure(&cmd, &e) {
            Some(events) => {
                for event in events {
                    ctx.out.send(event);
                }
            }
            None => ctx.out.send(e.into_event(|problem| Event::Relations(RelationsEvent::Failed { action, problem }))),
        },
    }
    issue
}

/// Sort d'un accusé de lecture qui échoue : `Some(événements)` quand l'échec
/// reste muet (aucune notification), `None` pour les autres commandes et
/// erreurs. Perdu en route (toute erreur sauf 401, 403, 404 et annulation :
/// connexion impossible, issue inconnue, pare-feu, 429, 5xx) :
/// `Ack` et `AckBulk` signalent chaque salon au magasin, qui renverra l'accusé
/// au retour de la connexion (sans cela, salons lus ici et non lus sur
/// Discord) ; `Unack` se tait, le geste se refait à la main. Refusé pour de
/// bon (salon disparu, accès retiré) : rien.
fn ack_failure(cmd: &RelationsCmd, err: &ApiError) -> Option<Vec<Event>> {
    if cmd.action() != RelationsAction::Ack {
        return None;
    }
    let lost = |list: &[(u64, u64)]| list.iter().map(|&(channel_id, message_id)| Event::Relations(RelationsEvent::AckFailed { channel_id, message_id })).collect::<Vec<_>>();
    match err {
        ApiError::Blocked(_) | ApiError::Unknown(_) | ApiError::Other(_) => Some(match cmd {
            RelationsCmd::Ack { channel_id, message_id } => lost(&[(*channel_id, *message_id)]),
            RelationsCmd::AckBulk(list) => lost(list),
            _ => Vec::new(),
        }),
        ApiError::Cancelled | ApiError::NotFound(_) | ApiError::Forbidden => Some(Vec::new()),
        _ => None,
    }
}

fn done(ctx: &Ctx, id: u64, what: Done) {
    ctx.out.send(Event::Relations(RelationsEvent::Done { id, what }));
}

/// MP ou groupe rendu par une écriture : publié comme le ferait CHANNEL_UPDATE.
/// Réponse vide ou qui n'est pas un MP : rien.
fn updated(ctx: &Ctx, body: &str) {
    for e in updated_events(body) {
        ctx.out.send(e);
    }
}

fn updated_events(body: &str) -> Vec<Event> {
    let Ok(c) = serde_json::from_str::<RawChannel>(body) else { return Vec::new() };
    if c.guild_id.is_some() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let group = c.group_recipients(&std::collections::HashMap::new());
    if let Some((dm, known)) = c.into_dm_update() {
        out.push(Event::DmUpsert { dm, known });
    }
    if let Some((channel_id, users)) = group {
        out.push(Event::GroupRecipients { channel_id, users });
    }
    if let Some(e) = parse::private_channel(body) {
        out.push(Event::Relations(e));
    }
    out
}

/// MP créé ou retrouvé (réponse de Create DM) : publié comme par la
/// passerelle, puis ouvert.
fn opened(ctx: &Ctx, body: &str, user_id: Option<u64>) {
    let Ok(c) = serde_json::from_str::<RawChannel>(body) else { return };
    let Some((dm, known)) = c.into_dm_update() else { return };
    let channel_id = dm.id;
    ctx.out.send(Event::DmUpsert { dm, known });
    if let Some(e) = parse::private_channel(body) {
        ctx.out.send(Event::Relations(e));
    }
    ctx.out.send(Event::Relations(RelationsEvent::DmOpened { channel_id, user_id }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Problem;

    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };
    use std::time::Instant;

    /// Fait passer `cmds` par la file ; rend les instants d'exécution, les
    /// échecs signalés et les annonces. `issues[i]` : issue du i-ème changement.
    async fn run_queue(rythme: Rythme, cmds: Vec<RelationsCmd>, issues: Vec<Issue>) -> (Vec<Instant>, Vec<RelationsAction>, Vec<(u32, u32)>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        for c in cmds {
            waiting.fetch_add(1, Ordering::SeqCst);
            tx.send(c).unwrap_or_default();
        }
        drop(tx);
        let (times, failed, told) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (t2, f2, a2) = (times.clone(), failed.clone(), told.clone());
        let index = AtomicUsize::new(0);
        spaced_queue(
            rx,
            waiting.clone(),
            rythme,
            |_cmd| {
                t2.lock().unwrap_or_else(|e| e.into_inner()).push(Instant::now());
                let issue = issues.get(index.fetch_add(1, Ordering::SeqCst)).copied().unwrap_or(Issue::Fait);
                async move { issue }
            },
            move |cmd| f2.lock().unwrap_or_else(|e| e.into_inner()).push(cmd.action()),
            move |n, s| a2.lock().unwrap_or_else(|e| e.into_inner()).push((n, s)),
        )
        .await;
        assert_eq!(waiting.load(Ordering::SeqCst), 0, "compteur remis à zéro");
        (take(&times), take(&failed), take(&told))
    }

    fn take<T>(m: &Mutex<Vec<T>>) -> Vec<T> {
        std::mem::take(&mut *m.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn accepts(n: u64) -> Vec<RelationsCmd> {
        (0..n).map(|user_id| RelationsCmd::Accept { user_id }).collect()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[tokio::test]
    async fn ten_accepts_leave_one_by_one_with_the_fixed_gap_and_a_longer_one_in_a_burst() {
        // Écart 40 ms, 120 ms une fois 4 changements faits dans la fenêtre.
        let rythme = Rythme::with(ms(40), ms(120), 4, Duration::from_secs(60), ms(500));
        let (times, failed, told) = run_queue(rythme, accepts(10), Vec::new()).await;
        assert_eq!(times.len(), 10);
        assert!(failed.is_empty());
        let gaps: Vec<Duration> = times.windows(2).map(|w| w[1] - w[0]).collect();
        // Les trois premiers écarts suivent le 1er, 2e, 3e changement : ordinaires ; ensuite, longs.
        assert!(gaps[..2].iter().all(|g| *g >= ms(40)), "{gaps:?}");
        assert!(gaps[3..].iter().all(|g| *g >= ms(120)), "{gaps:?}");
        // Une seule annonce pour la rafale, avec l'écart ordinaire arrondi à la seconde.
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, 9);
    }

    #[tokio::test]
    async fn the_queue_pauses_after_a_rate_limit() {
        let rythme = Rythme::with(ms(10), ms(10), 100, Duration::from_secs(60), ms(250));
        let (times, failed, _) = run_queue(rythme, accepts(3), vec![Issue::Fait, Issue::Limite, Issue::Fait]).await;
        assert_eq!(times.len(), 3);
        assert!(failed.is_empty());
        assert!(times[2] - times[1] >= ms(250), "pause fixe après le refus : {:?}", times[2] - times[1]);
    }

    #[tokio::test]
    async fn a_captcha_empties_the_queue_and_each_remaining_action_fails() {
        let rythme = Rythme::with(ms(10), ms(10), 100, Duration::from_secs(60), ms(250));
        let cmds = vec![RelationsCmd::Accept { user_id: 1 }, RelationsCmd::Remove { user_id: 2 }, RelationsCmd::Block { user_id: 3 }, RelationsCmd::Ignore { user_id: 4 }];
        let (times, failed, _) = run_queue(rythme, cmds, vec![Issue::Captcha]).await;
        assert_eq!(times.len(), 1, "seule la première est partie");
        assert_eq!(failed, vec![RelationsAction::Remove, RelationsAction::Block, RelationsAction::Ignore]);
    }

    #[test]
    fn only_friend_changes_are_spaced() {
        assert!(spaced(&RelationsCmd::Accept { user_id: 1 }));
        assert!(spaced(&RelationsCmd::AddFriend { username: "a".into(), note: None }));
        assert!(spaced(&RelationsCmd::Remove { user_id: 1 }) && spaced(&RelationsCmd::Block { user_id: 1 }) && spaced(&RelationsCmd::Ignore { user_id: 1 }));
        // Renommage, accusés de lecture, pseudo : hors de la file.
        assert!(!spaced(&RelationsCmd::Rename { channel_id: 1, name: "x".into() }));
        assert!(!spaced(&RelationsCmd::Ack { channel_id: 1, message_id: 2 }));
        assert!(!spaced(&RelationsCmd::Nickname { user_id: 1, nickname: None }));
    }

    /// Un 429 rejoué avec succès donne tout de même la pause ; sans 429, rien.
    #[test]
    fn the_outcome_is_classified_with_the_429_seen_during_the_request() {
        let ok: Result<String, ApiError> = Ok(String::new());
        assert_eq!(classify(&ok, false), Issue::Fait);
        assert_eq!(classify(&ok, true), Issue::Limite, "429 isolé rejoué avec succès");
        assert_eq!(classify(&Err(ApiError::Other(Problem::TooManyRequests)), false), Issue::Limite);
        assert_eq!(classify(&Err(ApiError::Captcha), true), Issue::Captcha);
        let defi = || {
            let corps = br#"{"captcha_key":["x"],"captcha_sitekey":"s","captcha_service":"hcaptcha"}"#;
            Err::<String, _>(ApiError::Challenge(Box::new(
                crate::net::captcha::Challenge::from_refusal(corps).unwrap().unwrap(),
            )))
        };
        assert_eq!(classify(&defi(), false), Issue::Captcha);
        assert_eq!(classify(&defi(), true), Issue::Captcha, "le défi l'emporte sur le 429");
        assert_eq!(classify(&Err(ApiError::Other(Problem::Http(404))), false), Issue::Fait);
    }

    #[test]
    fn the_rhythm_has_no_randomness() {
        let t = Instant::now();
        let (mut a, mut b) = (Rythme::new(), Rythme::new());
        for r in [&mut a, &mut b] {
            r.sent(t);
        }
        assert_eq!(a.wait(t), b.wait(t));
        assert_eq!(a.wait(t), GAP);
        assert_eq!(a.wait(t + GAP), Duration::ZERO);
        for i in 1..BURST as u32 {
            a.sent(t + ms(u64::from(i)));
        }
        assert_eq!(a.wait(t + ms(BURST as u64)), GAP_LONG - ms(1));
        a.limited(t + ms(10));
        assert_eq!(a.wait(t + ms(10)), PAUSE_LIMITED);
    }

    #[test]
    fn a_lost_ack_is_reported_per_channel_or_stays_silent() {
        let failed = |events: Option<Vec<Event>>| events.map(|v| v.into_iter().map(|e| matches!(e, Event::Relations(RelationsEvent::AckFailed { .. }))).collect::<Vec<_>>());
        let blocked = ApiError::Blocked(std::time::Instant::now());
        let unknown = ApiError::Unknown(Problem::Forbidden);
        let ack = RelationsCmd::Ack { channel_id: 3, message_id: 5 };
        let unack = RelationsCmd::Unack { channel_id: 3, message_id: 5, mentions: 0 };
        let bulk = RelationsCmd::AckBulk(vec![(3, 5), (4, 6)]);
        assert_eq!(failed(ack_failure(&ack, &blocked)), Some(vec![true]));
        assert_eq!(failed(ack_failure(&ack, &unknown)), Some(vec![true]));
        assert_eq!(failed(ack_failure(&ack, &ApiError::Other(Problem::Forbidden))), Some(vec![true]));
        assert_eq!(failed(ack_failure(&bulk, &blocked)), Some(vec![true, true]));
        // « Marquer comme non lu » : silence, pas de notification d'échec.
        assert_eq!(failed(ack_failure(&unack, &blocked)), Some(Vec::new()));
        assert_eq!(failed(ack_failure(&unack, &unknown)), Some(Vec::new()));
        // Refus définitif : silence aussi.
        assert_eq!(failed(ack_failure(&bulk, &ApiError::Forbidden)), Some(Vec::new()));
        assert_eq!(failed(ack_failure(&ack, &ApiError::Cancelled)), Some(Vec::new()));
        // Jeton mort : pas muet.
        assert!(ack_failure(&ack, &ApiError::Unauthorized).is_none());
        // Autres commandes : jamais muettes.
        assert!(ack_failure(&RelationsCmd::Block { user_id: 7 }, &blocked).is_none());
    }

    #[test]
    fn request_shapes() {
        // 2026-11-13 00:00 UTC : 4334 jours après le 1er janvier 2015.
        let now = 1_794_528_000_000;
        let ack = request(&RelationsCmd::Ack { channel_id: 3, message_id: 5 }, now);
        assert_eq!((ack.method, ack.path.as_str(), ack.route.template, ack.route.major), (Method::POST, "/channels/3/messages/5/ack", "POST /channels/{}/messages/{}/ack", 3));
        assert_eq!(ack.body, Some(json!({ "token": null, "last_viewed": 4334 })));
        let unack = request(&RelationsCmd::Unack { channel_id: 3, message_id: 5, mentions: 2 }, now);
        assert_eq!((unack.method, unack.path.as_str(), unack.route.template), (Method::POST, "/channels/3/messages/4/ack", "POST /channels/{}/messages/{}/ack"));
        assert_eq!(unack.body, Some(json!({ "manual": true, "mention_count": 2 })));
        let bulk = request(&RelationsCmd::AckBulk(vec![(3, 5), (4, 6)]), now);
        assert_eq!(bulk.body, Some(json!({ "read_states": [ { "channel_id": "3", "message_id": "5", "read_state_type": 0 }, { "channel_id": "4", "message_id": "6", "read_state_type": 0 } ] })));
        let add = request(&RelationsCmd::AddFriend { username: "alice".into(), note: None }, now);
        assert_eq!((add.method, add.path.as_str(), add.body), (Method::POST, "/users/@me/relationships", Some(json!({ "username": "alice" }))));
        // Message joint : seulement s'il y a un texte, coupé à 120 caractères.
        let note = |n: &str| request(&RelationsCmd::AddFriend { username: "alice".into(), note: Some(n.into()) }, now).body;
        assert_eq!(note("  "), Some(json!({ "username": "alice" })));
        assert_eq!(note(" Salut, c'est Bob "), Some(json!({ "username": "alice", "note": "Salut, c'est Bob" })));
        assert_eq!(note(&"é".repeat(200)), Some(json!({ "username": "alice", "note": "é".repeat(120) })));
        let block = request(&RelationsCmd::Block { user_id: 7 }, now);
        assert_eq!((block.method, block.path.as_str(), block.body), (Method::PUT, "/users/@me/relationships/7", Some(json!({ "type": 2 }))));
        assert_eq!(request(&RelationsCmd::Accept { user_id: 7 }, now).body, Some(json!({ "confirm_stranger_request": true })));
        let rm = request(&RelationsCmd::Remove { user_id: 7 }, now);
        assert_eq!((rm.method, rm.path.as_str(), rm.body), (Method::DELETE, "/users/@me/relationships/7", None));
        assert_eq!(request(&RelationsCmd::Unignore { user_id: 7 }, now).path, "/users/@me/relationships/7/ignore");
        // Groupes (lot FF2) : icône et transfert de propriété, par Modify Channel.
        let icon = request(&RelationsCmd::SetIcon { channel_id: 9, icon: "data:image/png;base64,AAAA".into() }, now);
        assert_eq!((icon.method, icon.path.as_str(), icon.route.major, icon.body), (Method::PATCH, "/channels/9", 9, Some(json!({ "icon": "data:image/png;base64,AAAA" }))));
        let give = request(&RelationsCmd::Transfer { channel_id: 9, user_id: 7 }, now);
        assert_eq!((give.method, give.path.as_str(), give.body), (Method::PATCH, "/channels/9", Some(json!({ "owner": "7" }))));
        assert_eq!(request(&RelationsCmd::OpenDm { user_id: 7 }, now).body, Some(json!({ "recipients": ["7"] })));
        assert_eq!(request(&RelationsCmd::CreateGroup { recipients: vec![7, 8] }, now).body, Some(json!({ "recipients": ["7", "8"] })));
        let add = request(&RelationsCmd::AddRecipient { channel_id: 9, user_id: 7 }, now);
        assert_eq!((add.method, add.path.as_str(), add.route.major), (Method::PUT, "/channels/9/recipients/7", 9));
        assert_eq!(request(&RelationsCmd::RemoveRecipient { channel_id: 9, user_id: 7 }, now).method, Method::DELETE);
        let ren = request(&RelationsCmd::Rename { channel_id: 9, name: "Les amis".into() }, now);
        assert_eq!((ren.method, ren.body), (Method::PATCH, Some(json!({ "name": "Les amis" }))));
        let close = request(&RelationsCmd::Close { channel_id: 9 }, now);
        assert_eq!((close.method, close.path.as_str()), (Method::DELETE, "/channels/9"));
        let ign = request(&RelationsCmd::Ignore { user_id: 7 }, now);
        assert_eq!((ign.method, ign.path.as_str(), ign.body), (Method::PUT, "/users/@me/relationships/7/ignore", None));
        let nick = request(&RelationsCmd::Nickname { user_id: 7, nickname: Some("Ali".into()) }, now);
        assert_eq!((nick.method, nick.path.as_str(), nick.body), (Method::PATCH, "/users/@me/relationships/7", Some(json!({ "nickname": "Ali" }))));
        assert_eq!(request(&RelationsCmd::Nickname { user_id: 7, nickname: None }, now).body, Some(json!({ "nickname": null })));
        let acc = request(&RelationsCmd::AcceptRequest { channel_id: 9 }, now);
        assert_eq!((acc.method, acc.path.as_str(), acc.route.major, acc.body), (Method::PUT, "/channels/9/recipients/@me", 9, Some(json!({ "consent_status": 2 }))));
        let rej = request(&RelationsCmd::RejectRequest { channel_id: 9 }, now);
        assert_eq!((rej.method, rej.path.as_str(), rej.body), (Method::DELETE, "/channels/9/recipients/@me", None));
    }

    #[test]
    fn a_group_returned_by_a_write_is_applied_like_a_gateway_update() {
        let body = r#"{ "id": "9", "type": 3, "name": "Les amis", "icon": null, "owner_id": "1", "recipients": [{ "id": "7", "username": "eve", "global_name": "Eve" }] }"#;
        let ev = updated_events(body);
        assert!(ev.iter().any(|e| matches!(e, Event::DmUpsert { dm, .. } if dm.id == 9 && dm.name == "Les amis")), "{ev:?}");
        assert!(ev.iter().any(|e| matches!(e, Event::Relations(RelationsEvent::Dm { info, .. }) if info.id == 9)), "{ev:?}");
        // Réponse vide (204), illisible, ou salon de serveur : rien.
        assert!(updated_events("").is_empty() && updated_events("{}").is_empty());
        assert!(updated_events(r#"{ "id": "9", "type": 0, "guild_id": "4", "name": "général" }"#).is_empty());
    }

    #[test]
    fn captcha_is_recognised() {
        let v: Value = serde_json::from_str(r#"{ "captcha_key": ["captcha-required"], "captcha_sitekey": "x", "captcha_service": "hcaptcha" }"#).unwrap_or_default();
        assert!(is_captcha(Some(&v)));
        assert!(!is_captcha(Some(&json!({ "message": "Unknown User", "code": 10013 }))));
        assert!(!is_captcha(None));
    }
}
