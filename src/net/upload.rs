//! Envoi d'un message avec pièces jointes, de deux façons.
//!
//! Compte utilisateur : en deux temps (lot L125), comme le client officiel.
//! Pour chaque fichier, l'un après l'autre : réservation d'une place
//! (`POST /channels/{id}/attachments`, qui rend une adresse de dépôt signée et
//! un nom de dépôt), puis dépôt du fichier en flux (`PUT`) vers cette adresse
//! sur un client à part, sans jeton ni en-tête d'identité ; enfin Create
//! Message en JSON, dont `attachments` nomme les dépôts (`uploaded_filename`).
//! Cette forme ne figure dans aucune page officielle : elle suit la
//! documentation de Serein (`docs/discord-compatibility.md`) ; voir
//! `docs/non-documente.md`. Si la réservation est indisponible avant tout
//! dépôt, l'envoi retombe sur la forme en un bloc.
//!
//! Compte bot, et repli : Create Message en `multipart/form-data`
//! (documentation de Discord, « Uploading Files »,
//! https://discord.com/developers/docs/reference#uploading-files) :
//! une partie `payload_json` (corps JSON habituel et `attachments`, qui
//! relie chaque `files[n]` à son nom et à sa description par `id` = n),
//! puis une partie `files[n]` par fichier.
//!
//! Les corps sont produits en flux par un fil bloquant (`spawn_blocking`) :
//! un fichier n'est jamais lu en entier en mémoire, et rien ne touche le
//! disque sur le fil d'interface. Les octets remis à la connexion sont
//! comptés pour la progression. Module enfant de `rest` : même limiteur,
//! mêmes erreurs que les autres requêtes.

use crate::net::cdn::CdnHosts;
use super::{api_req, ApiError, Ctx};
use crate::state::social::SendKind;
use crate::state::upload::{Failure, OutFile, Source, UploadEvent};
use crate::state::{Event, Problem};
use bytes::Bytes;
use serde_json::json;
use std::{
    collections::HashMap,
    io::Read,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, PoisonError,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

/// Morceaux lus et envoyés à la fois.
const CHUNK: usize = 64 << 10;
/// Morceaux prêts d'avance, au plus (mémoire bornée : 4 × 64 Kio).
const AHEAD: usize = 4;
/// Écart minimal entre deux annonces de progression.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Attente maximale dans le limiteur avant de partir.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// Envoi à faire, tel que la file du salon le reçoit.
pub(super) struct Job {
    pub channel_id: u64,
    pub nonce: u64,
    pub content: String,
    pub files: Vec<OutFile>,
    pub kind: Option<SendKind>,
    pub cancel: watch::Receiver<bool>,
}

/// Annulations des envois en file ou en cours, par nonce.
#[derive(Clone, Default)]
pub(super) struct Cancels(Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>);

impl Cancels {
    /// Inscrit un envoi ; un nouvel essai du même nonce remplace l'ancien.
    pub(super) fn register(&self, nonce: u64) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(nonce, tx);
        rx
    }

    pub(super) fn cancel(&self, nonce: u64) {
        if let Some(tx) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get(&nonce) {
            tx.send_replace(true);
        }
    }

    pub(super) fn forget(&self, nonce: u64) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&nonce);
    }
}

/// Partie du corps.
#[derive(Clone)]
enum Part {
    Bytes(Bytes),
    File { path: std::path::PathBuf, size: u64, name: String },
}

impl Part {
    fn len(&self) -> u64 {
        match self {
            Part::Bytes(b) => b.len() as u64,
            Part::File { size, .. } => *size,
        }
    }
}

/// Séparateur des parties : assez long pour ne jamais se trouver dans un fichier.
fn boundary(nonce: u64) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("ferrocord-{nonce:016x}-{t:032x}")
}

/// Nom de fichier entre guillemets dans `Content-Disposition` : guillemets
/// et fins de ligne encodés comme le font les navigateurs (WHATWG).
fn quoted(name: &str) -> String {
    name.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A")
}

/// Type d'après l'extension : Discord se fie au nom, ceci n'est qu'indicatif.
fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "txt" | "log" | "md" => "text/plain",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// `payload_json` : le corps de Create Message (nonce imposé, réponse) et
/// la liste `attachments`.
fn payload(content: &str, nonce: u64, kind: Option<&SendKind>, files: &[OutFile]) -> serde_json::Value {
    build_payload(content, nonce, kind, files, None)
}

/// Corps de Create Message quand les fichiers sont déjà déposés (envoi en deux
/// temps) : chaque pièce jointe nomme son dépôt (`uploaded_filename`).
fn payload_staged(content: &str, nonce: u64, kind: Option<&SendKind>, files: &[OutFile], uploaded: &[String]) -> serde_json::Value {
    build_payload(content, nonce, kind, files, Some(uploaded))
}

/// Corps commun : `uploaded` vaut `None` pour l'envoi en un bloc (`id` numérique,
/// relié à `files[n]`), les noms de dépôt pour l'envoi en deux temps (`id` en chaîne).
fn build_payload(content: &str, nonce: u64, kind: Option<&SendKind>, files: &[OutFile], uploaded: Option<&[String]>) -> serde_json::Value {
    let mut body = super::super::social::send_body(super::send_body(content, nonce), kind);
    let attachments: Vec<serde_json::Value> = files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut a = match uploaded.and_then(|u| u.get(i)) {
                Some(up) => json!({ "id": i.to_string(), "filename": f.sent_name(), "uploaded_filename": up }),
                None => json!({ "id": i, "filename": f.sent_name() }),
            };
            let d = f.description.trim();
            if !d.is_empty() {
                a["description"] = json!(d.chars().take(crate::state::upload::DESCRIPTION_MAX).collect::<String>());
            }
            if let Some(SendKind::Voice { duration_ms, waveform }) = kind {
                a["duration_secs"] = json!(f64::from(*duration_ms) / 1000.0);
                a["waveform"] = json!(waveform);
            }
            a
        })
        .collect();
    body["attachments"] = json!(attachments);
    // Un message fait seulement de fichiers n'a pas de texte.
    if content.is_empty()
        && let Some(o) = body.as_object_mut()
    {
        o.remove("content");
    }
    body
}

/// Corps `multipart/form-data` entier en mémoire (fichiers déjà lus) : pour
/// une interaction avec des options pièce jointe (`POST /interactions`,
/// docs.discord.food, « Create Interaction ») ; les fichiers d'une commande
/// sont petits et peu nombreux. Renvoie le type (avec sa frontière) et le corps.
pub(in crate::net) fn multipart_in_memory(seed: u64, payload: &serde_json::Value, files: &[(String, Vec<u8>)]) -> (String, Vec<u8>) {
    let b = boundary(seed);
    let mut out = format!("--{b}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n").into_bytes();
    for (i, (name, bytes)) in files.iter().enumerate() {
        out.extend_from_slice(format!("--{b}\r\nContent-Disposition: form-data; name=\"files[{i}]\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", quoted(name), content_type(name)).as_bytes());
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), out)
}

/// Parties du corps multipart, dans l'ordre.
fn parts(boundary: &str, payload: &serde_json::Value, files: &[OutFile]) -> Vec<Part> {
    let mut out = vec![Part::Bytes(Bytes::from(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n"
    )))];
    for (i, f) in files.iter().enumerate() {
        let name = f.sent_name();
        out.push(Part::Bytes(Bytes::from(format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files[{i}]\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            quoted(&name),
            content_type(&name)
        ))));
        out.push(match &f.source {
            Source::Memory(b) => Part::Bytes(Bytes::from_owner(b.clone())),
            Source::Path(p) => Part::File { path: p.clone(), size: f.size, name: f.name.clone() },
        });
        out.push(Part::Bytes(Bytes::from_static(b"\r\n")));
    }
    out.push(Part::Bytes(Bytes::from(format!("--{boundary}--\r\n"))));
    out
}

/// Corps en flux : reçoit les morceaux du fil de lecture et compte ce qui
/// est remis à la connexion.
struct Streamed {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
    sent: Arc<AtomicU64>,
    total: u64,
}

impl http_body::Body for Streamed {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<http_body::Frame<Bytes>, std::io::Error>>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(Ok(b))) => {
                self.sent.fetch_add(b.len() as u64, Ordering::Relaxed);
                Poll::Ready(Some(Ok(http_body::Frame::data(b))))
            }
            Poll::Ready(Some(Err(e))) => Poll::Ready(Some(Err(e))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact(self.total)
    }
}

/// Lit les parties dans l'ordre (fil bloquant) ; un fichier illisible ou
/// modifié arrête le corps et laisse sa raison dans `failed`.
fn produce(parts: Vec<Part>, tx: mpsc::Sender<Result<Bytes, std::io::Error>>, failed: Arc<Mutex<Option<Failure>>>) {
    let fail = |f: Failure| {
        *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
        let _ = tx.blocking_send(Err(std::io::Error::other("pièce jointe illisible")));
    };
    for part in parts {
        match part {
            Part::Bytes(b) => {
                for start in (0..b.len()).step_by(CHUNK) {
                    if tx.blocking_send(Ok(b.slice(start..(start + CHUNK).min(b.len())))).is_err() {
                        return;
                    }
                }
            }
            Part::File { path, size, name } => {
                let Ok(mut file) = std::fs::File::open(&path) else { return fail(Failure::Unreadable(name)) };
                let mut left = size;
                let mut buf = vec![0u8; CHUNK];
                while left > 0 {
                    let want = usize::try_from(left).unwrap_or(CHUNK).min(CHUNK);
                    match file.read(&mut buf[..want]) {
                        Ok(0) => return fail(Failure::Changed(name)),
                        Ok(n) => {
                            left -= n as u64;
                            if tx.blocking_send(Ok(Bytes::copy_from_slice(&buf[..n]))).is_err() {
                                return;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return fail(Failure::Unreadable(name)),
                    }
                }
                // Plus long qu'à l'ajout : modifié entre-temps.
                if file.read(&mut buf[..1]).is_ok_and(|n| n > 0) {
                    return fail(Failure::Changed(name));
                }
            }
        }
    }
}

/// Taille de chaque fichier du disque vérifiée juste avant l'envoi.
fn check_files(files: &[OutFile]) -> Result<(), Failure> {
    for f in files {
        if let Source::Path(p) = &f.source {
            match std::fs::metadata(p) {
                Ok(m) if m.is_file() && m.len() == f.size => {}
                Ok(_) => return Err(Failure::Changed(f.name.clone())),
                Err(_) => return Err(Failure::Unreadable(f.name.clone())),
            }
        }
    }
    Ok(())
}

/// Délai total accordé à la requête : 60 s, plus le temps d'envoyer le corps
/// à 64 Kio/s (connexion lente), au plus 6 h. L'utilisateur peut annuler avant.
fn timeout_for(total: u64) -> Duration {
    Duration::from_secs(60 + (total >> 16)).min(Duration::from_secs(6 * 3600))
}

async fn cancelled(mut rx: watch::Receiver<bool>) {
    if rx.wait_for(|c| *c).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Envoie le message et annonce progression et issue.
/// L'annulation est oubliée avant que l'issue soit annoncée : un nouvel
/// essai (même nonce), demandé en réponse, inscrit la sienne sans être effacé.
pub(super) async fn run(ctx: &Ctx, job: Job, cancels: &Cancels) {
    let nonce = job.nonce;
    // Compte utilisateur : en deux temps, comme le client officiel ; bot : en un bloc.
    let ev = if ctx.is_bot() || job.files.is_empty() {
        attempt(ctx, job).await
    } else {
        match attempt_staged(ctx, &job).await {
            Ok(ev) => ev,
            Err(Fallback) => {
                log::info!("réservation indisponible, envoi en un bloc");
                attempt(ctx, job).await
            }
        }
    };
    cancels.forget(nonce);
    ctx.out.send(ev);
}

async fn attempt(ctx: &Ctx, job: Job) -> Event {
    let Job { channel_id, nonce, content, files, kind, cancel } = job;
    let out = &ctx.out;
    let failed = |failure: Failure| Event::Upload(UploadEvent::Failed { channel_id, nonce, failure });
    if *cancel.borrow() {
        return Event::Upload(UploadEvent::Cancelled { channel_id, nonce });
    }
    let checked = {
        let files = files.clone();
        tokio::task::spawn_blocking(move || check_files(&files)).await.unwrap_or(Err(Failure::Problem(Problem::Api(String::new()))))
    };
    if let Err(f) = checked {
        return failed(f);
    }
    let boundary = boundary(nonce);
    let parts = parts(&boundary, &payload(&content, nonce, kind.as_ref(), &files), &files);
    let total: u64 = parts.iter().map(Part::len).sum();
    let sent = Arc::new(AtomicU64::new(0));
    let read_failure: Arc<Mutex<Option<Failure>>> = Arc::default();
    let url = format!("{}/channels/{channel_id}/messages", ctx.api_root);
    let route = super::Route::channel_messages_post(channel_id);
    let build = |req: reqwest::RequestBuilder| {
        // Chaque essai (après un 429) repart du début.
        sent.store(0, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(AHEAD);
        let (parts, failed) = (parts.clone(), read_failure.clone());
        tokio::task::spawn_blocking(move || produce(parts, tx, failed));
        req.timeout(timeout_for(total))
            .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .header(reqwest::header::CONTENT_LENGTH, total)
            .body(reqwest::Body::wrap(Streamed { rx, sent: sent.clone(), total }))
    };
    let request = api_req(ctx, route, reqwest::Method::POST, &url, build, MAX_WAIT, cancelled(cancel.clone()));
    tokio::pin!(request);
    let stop = cancelled(cancel);
    tokio::pin!(stop);
    let mut tick = tokio::time::interval(PROGRESS_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut shown = u64::MAX;
    let result = loop {
        tokio::select! {
            r = &mut request => break Some(r),
            _ = &mut stop => break None,
            _ = tick.tick() => {
                let now = sent.load(Ordering::Relaxed).min(total);
                if now != shown {
                    shown = now;
                    out.send(Event::Upload(UploadEvent::Progress { nonce, sent: now, total }));
                }
            }
        }
    };
    let read_failure = read_failure.lock().unwrap_or_else(PoisonError::into_inner).take();
    match (result, read_failure) {
        // Annulé pendant l'envoi : la requête est abandonnée (connexion fermée).
        (None | Some(Err(ApiError::Cancelled)), _) => Event::Upload(UploadEvent::Cancelled { channel_id, nonce }),
        (Some(Ok(_)), _) => Event::Upload(UploadEvent::Sent { channel_id, nonce }),
        // Corps interrompu par la lecture : rien n'a pu être créé.
        (Some(Err(_)), Some(f)) => failed(f),
        (Some(Err(ApiError::Unauthorized)), None) => ApiError::Unauthorized.into_event(Event::Error),
        (Some(Err(ApiError::Unknown(p))), None) => failed(Failure::Unknown(p)),
        (Some(Err(ApiError::Other(Problem::Http(413)))), None) => failed(Failure::TooLarge),
        (Some(Err(e)), None) => e.into_event(|p| failed(Failure::Problem(p))),
    }
}

// ============================================================ envoi en deux temps

/// Texte de la réponse de la réservation et de celle du stockage, au plus (64 Kio).
const STAGING_MAX: usize = 64 << 10;
/// Longueur maximale du nom de dépôt rendu par la réservation.
const UPLOADED_NAME_MAX: usize = 1024;

/// La réservation n'est pas disponible (avant tout dépôt) : retour à l'envoi en un bloc.
struct Fallback;

/// Ce qui arrête le premier temps.
enum Stage {
    Fallback,
    /// Échec à annoncer (aucun message créé).
    Failed(Failure),
    /// Issue déjà formée (annulation, jeton refusé, erreur de réservation).
    End(Box<Event>),
}

/// Réponse de la réservation d'une place : adresse de dépôt et nom de dépôt,
/// si la réponse est utilisable.
///
/// Adapté de Serein (crates/discord-api/src/upload.rs), © 2026 Serein
/// contributors, MIT OR Apache-2.0, repris sous MIT.
///
/// Une seule entrée, `id` absent ou égal à `index` (chaîne ou nombre), nom de
/// dépôt non vide, d'au plus 1024 octets et sans caractère de contrôle, adresse
/// acceptée par [`CdnHosts::check_upload`].
fn parse_reservation(text: &str, index: usize, hosts: CdnHosts) -> Option<(reqwest::Url, String)> {
    if text.len() > STAGING_MAX {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let [entry] = v.get("attachments")?.as_array()?.as_slice() else { return None };
    match entry.get("id") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(s)) if *s == index.to_string() => {}
        Some(serde_json::Value::Number(n)) if n.as_u64() == Some(index as u64) => {}
        Some(_) => return None,
    }
    let name = entry.get("upload_filename")?.as_str()?;
    if name.is_empty() || name.len() > UPLOADED_NAME_MAX || name.chars().any(char::is_control) {
        return None;
    }
    let url = hosts.check_upload(entry.get("upload_url")?.as_str()?)?;
    Some((url, name.to_string()))
}

/// Corps de la réservation d'une place de dépôt pour le fichier `index`.
fn reservation_body(index: usize, f: &OutFile) -> serde_json::Value {
    let name = f.sent_name();
    let mut file = json!({ "id": index.to_string(), "filename": name, "file_size": f.size, "is_clip": false });
    let ct = content_type(&name);
    if ct != "application/octet-stream" {
        file["original_content_type"] = json!(ct);
    }
    json!({ "files": [file] })
}

/// Lit la réponse du stockage, jetée ; faux si elle dépasse la borne ou si sa lecture échoue.
async fn drain_bounded(mut r: reqwest::Response) -> bool {
    let mut left = STAGING_MAX;
    loop {
        match r.chunk().await {
            Ok(Some(chunk)) => {
                if chunk.len() > left {
                    return false;
                }
                left -= chunk.len();
            }
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

/// Dépose un fichier à l'adresse rendue par la réservation (`PUT`, en flux) :
/// ni jeton, ni en-tête d'identité, aucune redirection suivie, aucun nouvel essai.
async fn put_file(ctx: &Ctx, f: &OutFile, url: reqwest::Url, sent: &Arc<AtomicU64>) -> Result<(), Failure> {
    let part = match &f.source {
        Source::Memory(b) => Part::Bytes(Bytes::from_owner(b.clone())),
        Source::Path(p) => Part::File { path: p.clone(), size: f.size, name: f.name.clone() },
    };
    let before = sent.load(Ordering::Relaxed);
    let (tx, rx) = mpsc::channel(AHEAD);
    let read_failure: Arc<Mutex<Option<Failure>>> = Arc::default();
    let rf = read_failure.clone();
    // Le fil de lecture s'arrête de lui-même quand le corps est lâché.
    drop(tokio::task::spawn_blocking(move || produce(vec![part], tx, rf)));
    let sending = ctx
        .storage
        .put(url)
        .timeout(timeout_for(f.size))
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .header(reqwest::header::CONTENT_LENGTH, f.size)
        .body(reqwest::Body::wrap(Streamed { rx, sent: sent.clone(), total: f.size }))
        .send()
        .await;
    let taken = read_failure.lock().unwrap_or_else(PoisonError::into_inner).take();
    let resp = match (sending, taken) {
        (_, Some(failure)) => return Err(failure),
        (Ok(r), None) => r,
        // L'adresse est signée : elle ne figure jamais dans le texte de l'erreur.
        (Err(e), None) => return Err(Failure::Problem(Problem::Network(e.without_url().to_string()))),
    };
    let status = resp.status();
    if status.as_u16() == 413 {
        return Err(Failure::TooLarge);
    }
    if !status.is_success() {
        return Err(Failure::Problem(Problem::Http(status.as_u16())));
    }
    // Réponse trop longue ou illisible : le statut réel dit mieux ce qui s'est passé qu'un texte vide.
    if !drain_bounded(resp).await {
        return Err(Failure::Problem(Problem::Http(status.as_u16())));
    }
    if sent.load(Ordering::Relaxed) - before != f.size {
        return Err(Failure::Changed(f.name.clone()));
    }
    Ok(())
}

/// Premier temps : réserve une place puis dépose chaque fichier, l'un après
/// l'autre. Renvoie les noms de dépôt dans l'ordre des fichiers, ou ce qui
/// arrête l'envoi.
async fn stage_files(ctx: &Ctx, job: &Job, sent: &Arc<AtomicU64>) -> Result<Vec<String>, Stage> {
    let (channel_id, nonce) = (job.channel_id, job.nonce);
    let route = super::Route { template: "POST /channels/{}/attachments", major: channel_id };
    let url = format!("{}/channels/{channel_id}/attachments", ctx.api_root);
    let mut uploaded = Vec::with_capacity(job.files.len());
    for (i, f) in job.files.iter().enumerate() {
        let body = reservation_body(i, f);
        let text = match api_req(ctx, route, reqwest::Method::POST, &url, |r| r.json(&body), MAX_WAIT, cancelled(job.cancel.clone())).await {
            Ok(t) => t,
            // Place de dépôt indisponible : repli, mais seulement avant tout dépôt.
            Err(ApiError::NotFound(_) | ApiError::Other(Problem::Http(405))) if i == 0 => return Err(Stage::Fallback),
            Err(ApiError::Cancelled) => return Err(Stage::End(Box::new(Event::Upload(UploadEvent::Cancelled { channel_id, nonce })))),
            Err(ApiError::Other(Problem::Http(413))) => return Err(Stage::Failed(Failure::TooLarge)),
            Err(ApiError::Unknown(p)) => return Err(Stage::Failed(Failure::Problem(p))),
            Err(e) => return Err(Stage::End(Box::new(e.into_event(|p| Event::Upload(UploadEvent::Failed { channel_id, nonce, failure: Failure::Problem(p) }))))),
        };
        let Some((put_url, name)) = parse_reservation(&text, i, ctx.upload_hosts) else {
            return Err(if i == 0 { Stage::Fallback } else { Stage::Failed(Failure::Problem(Problem::Api(String::new()))) });
        };
        put_file(ctx, f, put_url, sent).await.map_err(Stage::Failed)?;
        // Fichier du disque revérifié avant de passer au suivant.
        if let Source::Path(p) = &f.source {
            let (p, size) = (p.clone(), f.size);
            let same = tokio::task::spawn_blocking(move || std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)).await.unwrap_or(false);
            if !same {
                return Err(Stage::Failed(Failure::Changed(f.name.clone())));
            }
        }
        uploaded.push(name);
    }
    Ok(uploaded)
}

/// Envoi en deux temps : réservation et dépôt de chaque fichier, puis Create
/// Message en JSON qui nomme les dépôts. `Err(Fallback)` : rien n'a été déposé
/// et la réservation n'est pas disponible.
async fn attempt_staged(ctx: &Ctx, job: &Job) -> Result<Event, Fallback> {
    let (channel_id, nonce) = (job.channel_id, job.nonce);
    let failed = |failure: Failure| Event::Upload(UploadEvent::Failed { channel_id, nonce, failure });
    if *job.cancel.borrow() {
        return Ok(Event::Upload(UploadEvent::Cancelled { channel_id, nonce }));
    }
    let checked = {
        let files = job.files.clone();
        tokio::task::spawn_blocking(move || check_files(&files)).await.unwrap_or(Err(Failure::Problem(Problem::Api(String::new()))))
    };
    if let Err(f) = checked {
        return Ok(failed(f));
    }
    let total: u64 = job.files.iter().map(|f| f.size).sum();
    let sent = Arc::new(AtomicU64::new(0));
    let progress = |now: u64| ctx.out.send(Event::Upload(UploadEvent::Progress { nonce, sent: now.min(total), total }));
    let staging = stage_files(ctx, job, &sent);
    tokio::pin!(staging);
    let stop = cancelled(job.cancel.clone());
    tokio::pin!(stop);
    let mut tick = tokio::time::interval(PROGRESS_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut shown = u64::MAX;
    let staged = loop {
        tokio::select! {
            r = &mut staging => break Some(r),
            _ = &mut stop => break None,
            _ = tick.tick() => {
                let now = sent.load(Ordering::Relaxed);
                if now != shown {
                    shown = now;
                    progress(now);
                }
            }
        }
    };
    // Annulé pendant une réservation ou un dépôt : la requête est abandonnée.
    let Some(staged) = staged else { return Ok(Event::Upload(UploadEvent::Cancelled { channel_id, nonce })) };
    let uploaded = match staged {
        Ok(u) => u,
        Err(Stage::Fallback) => return Err(Fallback),
        Err(Stage::Failed(f)) => return Ok(failed(f)),
        Err(Stage::End(e)) => return Ok(*e),
    };
    progress(total);
    // Création du message : plus interrompue par l'annulation (l'abandonner
    // rendrait l'issue inconnue) ; seule l'attente dans le limiteur l'est.
    let body = payload_staged(&job.content, nonce, job.kind.as_ref(), &job.files, &uploaded);
    let url = format!("{}/channels/{channel_id}/messages", ctx.api_root);
    let r = api_req(ctx, super::Route::channel_messages_post(channel_id), reqwest::Method::POST, &url, |r| r.json(&body), MAX_WAIT, cancelled(job.cancel.clone())).await;
    Ok(match r {
        Ok(_) => Event::Upload(UploadEvent::Sent { channel_id, nonce }),
        Err(ApiError::Cancelled) => Event::Upload(UploadEvent::Cancelled { channel_id, nonce }),
        Err(ApiError::Unauthorized) => ApiError::Unauthorized.into_event(Event::Error),
        Err(ApiError::Unknown(p)) => failed(Failure::Unknown(p)),
        Err(ApiError::Other(Problem::Http(413))) => failed(Failure::TooLarge),
        Err(e) => e.into_event(|p| failed(Failure::Problem(p))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: &[u8]) -> OutFile {
        OutFile { source: Source::Memory(Arc::from(bytes)), name: name.into(), size: bytes.len() as u64, description: String::new(), spoiler: false }
    }

    fn collect(parts: Vec<Part>) -> Vec<u8> {
        let (tx, mut rx) = mpsc::channel(1024);
        let failed = Arc::default();
        std::thread::spawn(move || produce(parts, tx, failed));
        let mut out = Vec::new();
        while let Some(Ok(b)) = rx.blocking_recv() {
            out.extend_from_slice(&b);
        }
        out
    }

    #[test]
    fn payload_links_each_file_by_id() {
        let mut a = file("chat.png", b"x");
        a.spoiler = true;
        a.description = "  un chat  ".into();
        let b = file("notes.txt", b"y");
        let p = payload("salut", 9, Some(&SendKind::Reply { message_id: 5, mention: false }), &[a, b]);
        assert_eq!(p["nonce"], "9");
        assert_eq!(p["enforce_nonce"], true);
        assert_eq!(p["content"], "salut");
        assert_eq!(p["message_reference"]["message_id"], "5");
        assert_eq!(p["attachments"], json!([{ "id": 0, "filename": "SPOILER_chat.png", "description": "un chat" }, { "id": 1, "filename": "notes.txt" }]));
        // Fichiers seuls : pas de texte.
        let p = payload("", 9, None, &[file("a", b"z")]);
        assert!(p.get("content").is_none(), "{p}");
    }

    #[test]
    fn staged_payload_names_the_stored_files() {
        let mut a = file("chat.png", b"x");
        a.spoiler = true;
        a.description = "un chat".into();
        let b = file("notes.txt", b"y");
        let up = vec!["u/a".to_string(), "u/b".to_string()];
        let p = payload_staged("", 9, None, &[a, b], &up);
        assert_eq!(p["nonce"], "9");
        assert_eq!(p["enforce_nonce"], true);
        assert!(p.get("content").is_none(), "{p}");
        assert_eq!(
            p["attachments"],
            json!([
                { "id": "0", "filename": "SPOILER_chat.png", "uploaded_filename": "u/a", "description": "un chat" },
                { "id": "1", "filename": "notes.txt", "uploaded_filename": "u/b" }
            ])
        );
        let kind = SendKind::Voice { duration_ms: 3520, waveform: "AP8=".into() };
        let p = payload_staged("", 9, Some(&kind), &[file("voice-message.ogg", b"OggS")], &["u/v".to_string()]);
        assert_eq!(p["flags"], 8192);
        assert_eq!(p["attachments"], json!([{ "id": "0", "filename": "voice-message.ogg", "uploaded_filename": "u/v", "duration_secs": 3.52, "waveform": "AP8=" }]));
    }

    #[test]
    fn reservation_body_names_size_and_type() {
        let mut a = file("chat.png", b"xyz");
        a.spoiler = true;
        assert_eq!(reservation_body(0, &a), json!({ "files": [{ "id": "0", "filename": "SPOILER_chat.png", "file_size": 3, "is_clip": false, "original_content_type": "image/png" }] }));
        assert_eq!(reservation_body(2, &file("x.bin", b"")), json!({ "files": [{ "id": "2", "filename": "x.bin", "file_size": 0, "is_clip": false }] }));
    }

    #[test]
    fn reservation_answer_is_checked() {
        let h = CdnHosts::Loopback;
        let entry = |id: serde_json::Value, name: &str| {
            let mut e = json!({ "upload_url": "http://127.0.0.1:9/p?sig=1", "upload_filename": name });
            if !id.is_null() {
                e["id"] = id;
            }
            e
        };
        let one = |e: serde_json::Value| json!({ "attachments": [e] }).to_string();
        assert!(parse_reservation(&one(entry(json!(null), "a/b.png")), 0, h).is_some());
        assert!(parse_reservation(&one(entry(json!("1"), "a")), 1, h).is_some());
        assert!(parse_reservation(&one(entry(json!(1), "a")), 1, h).is_some());
        // Deux entrées, id différent, noms invalides, JSON illisible : refusés.
        let two = json!({ "attachments": [entry(json!(null), "a"), entry(json!(null), "b")] }).to_string();
        assert!(parse_reservation(&two, 0, h).is_none());
        assert!(parse_reservation(&one(entry(json!("2"), "a")), 0, h).is_none());
        assert!(parse_reservation(&one(entry(json!(null), "")), 0, h).is_none());
        assert!(parse_reservation(&one(entry(json!(null), &"a".repeat(1025))), 0, h).is_none());
        assert!(parse_reservation(&one(entry(json!(null), &"a".repeat(1024))), 0, h).is_some());
        assert!(parse_reservation(&one(entry(json!(null), "a\nb")), 0, h).is_none());
        assert!(parse_reservation("pas du json", 0, h).is_none());
        assert!(parse_reservation("{}", 0, h).is_none());
        // Adresse hors de l'hôte de dépôt.
        let foreign = json!({ "attachments": [{ "upload_url": "https://exemple.test/x", "upload_filename": "a" }] }).to_string();
        assert!(parse_reservation(&foreign, 0, h).is_none());
    }

    #[test]
    fn voice_message_payload() {
        let kind = SendKind::Voice { duration_ms: 3520, waveform: "AP8=".into() };
        let p = payload("texte d'échec", 9, Some(&kind), &[file("voice-message.ogg", b"OggS")]);
        assert_eq!(p["flags"], 8192);
        assert!(p.get("content").is_none(), "{p}");
        assert_eq!(p["attachments"], json!([{ "id": 0, "filename": "voice-message.ogg", "duration_secs": 3.52, "waveform": "AP8=" }]));
        assert_eq!(content_type("voice-message.ogg"), "audio/ogg");
    }

    #[test]
    fn multipart_body_is_well_formed_and_its_length_announced() {
        let files = [file("a\"b.png", b"\x89PNG\r\n--"), file("c.txt", b"bonjour")];
        let p = payload("", 1, None, &files);
        let parts = parts("B", &p, &files);
        let total: u64 = parts.iter().map(Part::len).sum();
        let body = collect(parts);
        assert_eq!(body.len() as u64, total);
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("--B\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{"), "{text}");
        assert!(text.contains("name=\"files[0]\"; filename=\"a%22b.png\"\r\nContent-Type: image/png\r\n\r\n\u{FFFD}PNG\r\n--\r\n--B\r\n"), "{text}");
        assert!(text.contains("name=\"files[1]\"; filename=\"c.txt\"\r\nContent-Type: text/plain\r\n\r\nbonjour\r\n--B--\r\n"), "{text}");
        assert!(text.ends_with("--B--\r\n"));
    }

    #[test]
    fn files_on_disk_are_streamed_and_changes_detected() {
        let dir = std::env::temp_dir().join(format!("ferrocord-upload-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("gros.bin");
        let data: Vec<u8> = (0..(3 * CHUNK + 17)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let f = OutFile { source: Source::Path(path.clone()), name: "gros.bin".into(), size: data.len() as u64, description: String::new(), spoiler: false };
        assert_eq!(check_files(std::slice::from_ref(&f)), Ok(()));
        let body = collect(vec![Part::File { path: path.clone(), size: f.size, name: f.name.clone() }]);
        assert_eq!(body, data);
        // Fichier raccourci depuis l'ajout.
        std::fs::write(&path, b"court").unwrap();
        assert_eq!(check_files(std::slice::from_ref(&f)), Err(Failure::Changed("gros.bin".into())));
        let (tx, mut rx) = mpsc::channel(1024);
        let failed: Arc<Mutex<Option<Failure>>> = Arc::default();
        let f2 = failed.clone();
        let (p, s) = (path.clone(), f.size);
        std::thread::spawn(move || produce(vec![Part::File { path: p, size: s, name: "gros.bin".into() }], tx, f2)).join().unwrap();
        let mut saw_error = false;
        while let Some(r) = rx.blocking_recv() {
            saw_error |= r.is_err();
        }
        assert!(saw_error);
        assert_eq!(*failed.lock().unwrap(), Some(Failure::Changed("gros.bin".into())));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(check_files(&[f]), Err(Failure::Unreadable("gros.bin".into())));
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn timeouts_grow_with_size() {
        assert_eq!(timeout_for(0), Duration::from_secs(60));
        assert_eq!(timeout_for(10 << 20), Duration::from_secs(60 + 160));
        assert_eq!(timeout_for(u64::MAX), Duration::from_secs(6 * 3600));
    }
}
