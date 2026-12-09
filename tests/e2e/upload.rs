//! Envoi de fichiers (lot T8) : Create Message en multipart, rejoué après
//! un 429, progression, annulation, fichier modifié avant l'envoi.

use crate::support::{ids::*, *};
use ferrocord::state::upload::{Failure, OutFile, Source, UploadCmd, UploadEvent};
use ferrocord::state::{Cmd, Event};
use std::sync::Arc;
use std::time::Duration;

fn path() -> String {
    format!("/api/v10/channels/{GENERAL}/messages")
}

fn memory(name: &str, bytes: &[u8]) -> OutFile {
    OutFile { source: Source::Memory(Arc::from(bytes)), name: name.into(), size: bytes.len() as u64, description: String::new(), spoiler: false }
}

fn temp_file(name: &str, bytes: &[u8]) -> (std::path::PathBuf, OutFile) {
    let dir = std::env::temp_dir().join(format!("ferrocord-e2e-upload-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    let f = OutFile { source: Source::Path(p.clone()), name: name.into(), size: bytes.len() as u64, description: String::new(), spoiler: false };
    (p, f)
}

fn boundary(r: &Request) -> String {
    let ct = r.headers.iter().find(|(n, _)| n == "content-type").map(|(_, v)| v.clone()).unwrap_or_default();
    ct.strip_prefix("multipart/form-data; boundary=").unwrap_or_else(|| panic!("type : {ct}")).to_string()
}

#[tokio::test]
async fn files_are_posted_as_multipart_and_replayed_after_429() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    // Compte utilisateur : la réservation est tentée d'abord ; refusée (404), l'envoi se fait en un bloc.
    s.http.on("POST", &reserve_path(), [Response::error(404, "Unknown")]);
    s.http.on("POST", &path(), [Response::rate_limited(0.05), Response::ok(fixture("rest_message_upload"))]);
    let mut photo = memory("photo.png", b"PNG-image");
    photo.spoiler = true;
    photo.description = "un chat".into();
    let (disk, notes) = temp_file("notes.txt", b"bonjour");
    let nonce = 123_456_789;
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce, content: "regarde".into(), files: vec![photo, notes], kind: None }));
    let reserved = s.http.next_request().await;
    assert_eq!(reserved.path, reserve_path());
    let first = s.http.next_request().await;
    let r = s.http.next_request().await;
    // Le corps en flux est refait en entier pour le nouvel essai.
    assert_eq!(first.body, r.body);
    assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", path().as_str()));
    assert_eq!(r.authorization.as_deref(), Some(USER_TOKEN));
    let b = boundary(&r);
    let len: usize = r.headers.iter().find(|(n, _)| n == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    assert_eq!(len, r.body.len());
    let parts: Vec<&str> = r.body.split(&format!("--{b}")).collect();
    // Vide avant le premier séparateur, trois parties, « --\r\n » final.
    assert_eq!(parts.len(), 5, "{}", r.body);
    assert_eq!(parts[4], "--\r\n");
    let (head, json) = parts[1].split_once("\r\n\r\n").unwrap();
    assert!(head.contains("name=\"payload_json\"") && head.contains("application/json"), "{head}");
    let payload: serde_json::Value = serde_json::from_str(json.trim_end()).unwrap();
    assert_eq!(payload["content"], "regarde");
    assert_eq!(payload["nonce"], nonce.to_string());
    assert_eq!(payload["enforce_nonce"], true);
    assert_eq!(payload["attachments"], serde_json::json!([{ "id": 0, "filename": "SPOILER_photo.png", "description": "un chat" }, { "id": 1, "filename": "notes.txt" }]));
    assert!(parts[2].contains("name=\"files[0]\"; filename=\"SPOILER_photo.png\"") && parts[2].ends_with("\r\n\r\nPNG-image\r\n"), "{:?}", parts[2]);
    assert!(parts[3].contains("name=\"files[1]\"; filename=\"notes.txt\"") && parts[3].ends_with("\r\n\r\nbonjour\r\n"), "{:?}", parts[3]);
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { nonce: n, .. }) if *n == nonce)).await;
    let _ = std::fs::remove_file(disk);
}

#[tokio::test]
async fn upload_can_be_cancelled_while_in_flight() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [Response::error(404, "Unknown")]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload")).delayed(Duration::from_secs(5))]);
    let nonce = 42;
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce, content: String::new(), files: vec![memory("a.txt", b"abc")], kind: None }));
    let reserved = s.http.next_request().await;
    assert_eq!(reserved.path, reserve_path());
    let r = s.http.next_request().await;
    assert!(r.body.contains("name=\"files[0]\"; filename=\"a.txt\""));
    // Fichiers seuls : pas de texte dans le corps.
    assert!(!r.body.contains("\"content\""), "{}", r.body);
    s.client.send(Cmd::Upload(UploadCmd::Cancel { nonce }));
    let seen = s.client.until("annulation", |e| matches!(e, Event::Upload(UploadEvent::Cancelled { .. } | UploadEvent::Sent { .. }))).await;
    assert!(seen.contains("Cancelled"), "{seen}");
}

#[tokio::test]
async fn changed_file_fails_before_anything_is_sent() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    let (disk, mut f) = temp_file("modifie.txt", b"court");
    f.size = 999;
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 7, content: "x".into(), files: vec![f], kind: None }));
    let seen = s.client.until("échec", |e| matches!(e, Event::Upload(UploadEvent::Failed { .. }))).await;
    assert!(seen.contains(&format!("{:?}", Failure::Changed("modifie.txt".into()))), "{seen}");
    assert!(s.http.requests().iter().all(|r| r.method != "POST"), "rien ne doit partir");
    let _ = std::fs::remove_file(disk);
}

// ====================================================================== en deux temps (L125)

fn reserve_path() -> String {
    format!("/api/v10/channels/{GENERAL}/attachments")
}

/// Réponse de réservation d'une place, dont le dépôt est `/stockage/<n>` sur le même faux serveur.
fn reservation(s: &Setup, n: usize) -> Response {
    Response::ok(serde_json::json!({ "attachments": [{ "id": n.to_string(), "upload_url": format!("{}/stockage/{n}?sig=secret{n}", s.http.origin()), "upload_filename": format!("depot/{n}/nom") }] }))
}

fn stored() -> Response {
    Response::bytes(200, Vec::new(), "text/plain")
}

fn header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    r.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

fn count(s: &Setup, method: &str, prefix: &str) -> usize {
    s.http.requests().iter().filter(|r| r.method == method && r.path.starts_with(prefix)).count()
}

fn is_block(r: &Request) -> bool {
    header(r, "content-type").is_some_and(|c| c.starts_with("multipart/form-data"))
}

#[tokio::test]
async fn two_step_upload_reserves_puts_then_creates_the_message() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0), reservation(&s, 1)]);
    s.http.on("PUT", "/stockage/0", [stored()]);
    s.http.on("PUT", "/stockage/1", [stored()]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    let mut photo = memory("photo.png", b"PNG-image");
    photo.spoiler = true;
    photo.description = "un chat".into();
    let (disk, notes) = temp_file("notes2.txt", b"bonjour");
    let nonce = 555;
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce, content: "regarde".into(), files: vec![photo, notes], kind: None }));
    let r1 = s.http.next_request().await;
    assert_eq!((r1.method.as_str(), r1.path.as_str()), ("POST", reserve_path().as_str()));
    assert_eq!(r1.authorization.as_deref(), Some(USER_TOKEN));
    assert_eq!(r1.json()["files"][0], serde_json::json!({ "id": "0", "filename": "SPOILER_photo.png", "file_size": 9, "is_clip": false, "original_content_type": "image/png" }));
    let p1 = s.http.next_request().await;
    assert_eq!((p1.method.as_str(), p1.path.as_str()), ("PUT", "/stockage/0?sig=secret0"));
    assert_eq!(p1.body, "PNG-image");
    assert_eq!(header(&p1, "content-type"), Some("application/octet-stream"));
    assert_eq!(header(&p1, "content-length"), Some("9"));
    let r2 = s.http.next_request().await;
    assert_eq!(r2.path, reserve_path());
    assert_eq!(r2.json()["files"][0], serde_json::json!({ "id": "1", "filename": "notes2.txt", "file_size": 7, "is_clip": false, "original_content_type": "text/plain" }));
    let p2 = s.http.next_request().await;
    assert_eq!((p2.method.as_str(), p2.path.as_str(), p2.body.as_str()), ("PUT", "/stockage/1?sig=secret1", "bonjour"));
    // Le stockage ne reçoit ni jeton, ni en-tête d'identité, ni témoin.
    for p in [&p1, &p2] {
        assert!(p.authorization.is_none());
        for (n, v) in &p.headers {
            assert!(n != "x-super-properties" && !n.starts_with("x-discord") && n != "cookie" && n != "origin" && n != "referer" && n != "authorization", "{n}");
            assert!(!v.contains(USER_TOKEN), "{n}");
        }
    }
    let m = s.http.next_request().await;
    assert_eq!((m.method.as_str(), m.path.as_str()), ("POST", path().as_str()));
    assert_eq!(header(&m, "content-type"), Some("application/json"));
    let body = m.json();
    assert_eq!(body["content"], "regarde");
    assert_eq!(body["nonce"], nonce.to_string());
    assert_eq!(body["enforce_nonce"], true);
    assert_eq!(
        body["attachments"],
        serde_json::json!([
            { "id": "0", "filename": "SPOILER_photo.png", "uploaded_filename": "depot/0/nom", "description": "un chat" },
            { "id": "1", "filename": "notes2.txt", "uploaded_filename": "depot/1/nom" }
        ])
    );
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { nonce: n, .. }) if *n == nonce)).await;
    let _ = std::fs::remove_file(disk);
}

#[tokio::test]
async fn two_step_progress_counts_stored_bytes() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
    s.http.on("PUT", "/stockage/0", [stored()]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    let size = 1 << 20;
    let (disk, f) = temp_file("gros.bin", &vec![7u8; size]);
    s.client.record = Some(Vec::new());
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 9, content: String::new(), files: vec![f], kind: None }));
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
    // Tous les événements reçus jusqu'à la fin de l'envoi.
    let seen = s.client.record.take().unwrap_or_default().join("\n");
    let put = s.http.requests().into_iter().find(|r| r.method == "PUT").expect("un dépôt");
    assert_eq!(put.body.len(), size);
    // Le total est la somme des tailles (1 Mio), pas celle du corps multipart, et la dernière annonce l'atteint.
    assert!(seen.contains(&format!("Progress {{ nonce: 9, sent: {size}, total: {size} }}")), "{seen}");
    // Aucune annonce ne dépasse le total.
    for line in seen.lines().filter(|l| l.starts_with("Progress { nonce: 9")) {
        let sent: u64 = line.split("sent: ").nth(1).and_then(|r| r.split(',').next()).and_then(|n| n.trim().parse().ok()).expect("sent");
        assert!(sent <= size as u64, "{seen}");
    }
    let _ = std::fs::remove_file(disk);
}

#[tokio::test]
async fn cancel_during_storage_put_creates_no_message() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
    s.http.on("PUT", "/stockage/0", [stored().delayed(Duration::from_secs(5))]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    let nonce = 31;
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce, content: String::new(), files: vec![memory("a.txt", b"abc")], kind: None }));
    let _reserve = s.http.next_request().await;
    let put = s.http.next_request().await;
    assert_eq!(put.method, "PUT");
    s.client.send(Cmd::Upload(UploadCmd::Cancel { nonce }));
    let seen = s.client.until("annulation", |e| matches!(e, Event::Upload(UploadEvent::Cancelled { .. } | UploadEvent::Sent { .. }))).await;
    assert!(seen.contains("Cancelled"), "{seen}");
    assert_eq!(count(&s, "POST", &path()), 0, "aucun message");
}

#[tokio::test]
async fn storage_refusal_fails_without_message() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
    s.http.on("PUT", "/stockage/0", [Response::error(403, "refuse")]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 5, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    let seen = s.client.until("échec", |e| matches!(e, Event::Upload(UploadEvent::Failed { .. }))).await;
    assert!(seen.contains(&format!("{:?}", Failure::Problem(ferrocord::state::Problem::Http(403)))), "{seen}");
    assert_eq!(count(&s, "POST", &path()), 0);
    assert_eq!(count(&s, "PUT", "/stockage"), 1, "pas de nouvel essai");
}

#[tokio::test]
async fn storage_redirect_is_not_followed() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
    s.http.on("PUT", "/stockage/0", [Response::bytes(307, Vec::new(), "text/plain").header("location", "/ailleurs")]);
    s.http.on("PUT", "/ailleurs", [stored()]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 6, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    s.client.until("échec", |e| matches!(e, Event::Upload(UploadEvent::Failed { .. }))).await;
    assert!(s.http.requests().iter().all(|r| !r.path.starts_with("/ailleurs")));
    assert_eq!(count(&s, "POST", &path()), 0);
}

#[tokio::test]
async fn foreign_storage_host_falls_back_to_one_block() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [Response::ok(serde_json::json!({ "attachments": [{ "id": "0", "upload_url": "https://exemple.test/x?sig=1", "upload_filename": "depot" }] }))]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 8, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
    assert!(s.http.requests().iter().all(|r| r.method != "PUT"));
    let m = s.http.requests().into_iter().find(|r| r.path == path()).expect("message");
    assert!(is_block(&m));
}

#[tokio::test]
async fn missing_reservation_route_falls_back_to_one_block() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [Response::error(404, "Unknown")]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 10, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
    let m = s.http.requests().into_iter().find(|r| r.path == path()).expect("message");
    assert!(is_block(&m));
}

#[tokio::test]
async fn rejected_reservation_fails_without_fallback() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [Response::raw(400, serde_json::json!({ "message": "Fichier refuse", "code": 50035 }))]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 11, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    let seen = s.client.until("échec", |e| matches!(e, Event::Upload(UploadEvent::Failed { .. }))).await;
    assert!(seen.contains("Fichier refuse"), "{seen}");
    assert_eq!(count(&s, "POST", &path()), 0);
    assert_eq!(count(&s, "PUT", "/"), 0);
}

#[tokio::test]
async fn bot_account_keeps_one_block() {
    let mut s = connected(BOT_TOKEN, "ready_bot").await;
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 12, content: "x".into(), files: vec![memory("a.txt", b"abc")], kind: None }));
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
    assert_eq!(count(&s, "POST", &reserve_path()), 0);
    let m = s.http.requests().into_iter().find(|r| r.path == path()).expect("message");
    assert!(is_block(&m));
}

#[tokio::test]
async fn voice_message_goes_through_staging() {
    let mut s = connected(USER_TOKEN, "ready_user_classic").await;
    s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
    s.http.on("PUT", "/stockage/0", [stored()]);
    s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
    let kind = ferrocord::state::social::SendKind::Voice { duration_ms: 3520, waveform: "AP8=".into() };
    s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 13, content: String::new(), files: vec![memory("voice-message.ogg", b"OggS")], kind: Some(kind) }));
    s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
    let m = s.http.requests().into_iter().find(|r| r.path == path()).expect("message");
    let body = m.json();
    assert_eq!(body["flags"], 8192);
    assert_eq!(body["attachments"][0]["uploaded_filename"], "depot/0/nom");
    assert_eq!(body["attachments"][0]["duration_secs"], 3.52);
    assert_eq!(body["attachments"][0]["waveform"], "AP8=");
}

/// Mesure hors ligne (lot L125) : un fichier de 200 Mio du disque, envoyé en deux
/// temps puis en un bloc (réservation en 404), vers le faux serveur local (qui jette
/// les gros corps). Relève la mémoire de travail du processus (échantillonnée toutes
/// les 20 ms) et les cycles du processus par Mio envoyé, jamais le temps de fil.
/// À lancer seul : `cargo test --offline --test e2e -- --ignored --nocapture --test-threads=1 upload_cost`.
#[cfg(windows)]
#[test]
#[ignore]
fn upload_cost() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const MIB: u64 = 1 << 20;
    const TOTAL: u64 = 200 * MIB;
    fn process_cycles() -> u64 {
        use windows::Win32::System::{Threading::GetCurrentProcess, WindowsProgramming::QueryProcessCycleTime};
        let mut c = 0u64;
        // SAFETY : le pseudo-descripteur du processus est toujours valide, `c` est locale.
        let _ = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut c) };
        c
    }
    let dir = std::env::temp_dir().join(format!("ferrocord-e2e-upload-cost-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("gros.bin");
    {
        let mut w = std::io::BufWriter::new(std::fs::File::create(&disk).unwrap());
        let block = vec![0x5au8; MIB as usize];
        for _ in 0..200 {
            w.write_all(&block).unwrap();
        }
        w.flush().unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    // Rend (mémoire de travail de départ, pic, cycles du processus pendant l'envoi).
    let run = |two_step: bool| -> (u64, u64, u64) {
        rt.block_on(async {
            let mut s = connected(USER_TOKEN, "ready_user_classic").await;
            if two_step {
                s.http.on("POST", &reserve_path(), [reservation(&s, 0)]);
                s.http.on("PUT", "/stockage/0", [stored()]);
            } else {
                s.http.on("POST", &reserve_path(), [Response::error(404, "absent")]);
            }
            s.http.on("POST", &path(), [Response::ok(fixture("rest_message_upload"))]);
            let f = OutFile { source: Source::Path(disk.clone()), name: "gros.bin".into(), size: TOTAL, description: String::new(), spoiler: false };
            let base = ferrocord::perf::memory::usage().map_or(0, |u| u.working);
            let peak = Arc::new(AtomicU64::new(base));
            let stop = Arc::new(AtomicBool::new(false));
            let sampler = {
                let (peak, stop) = (peak.clone(), stop.clone());
                tokio::spawn(async move {
                    while !stop.load(Ordering::Relaxed) {
                        if let Some(u) = ferrocord::perf::memory::usage() {
                            peak.fetch_max(u.working, Ordering::Relaxed);
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
            };
            let t = process_cycles();
            s.client.send(Cmd::Upload(UploadCmd::Send { channel_id: GENERAL, nonce: 77, content: String::new(), files: vec![f], kind: None }));
            s.client.until("envoi terminé", |e| matches!(e, Event::Upload(UploadEvent::Sent { .. }))).await;
            let cycles = process_cycles() - t;
            stop.store(true, Ordering::Relaxed);
            let _ = sampler.await;
            (base, peak.load(Ordering::Relaxed), cycles)
        })
    };
    for round in 1..=2 {
        for (label, two_step) in [("deux temps", true), ("un bloc", false)] {
            let (base, peak, cycles) = run(two_step);
            println!(
                "tour {round}, {label} : mémoire de travail {} Mio au départ, pic +{} Kio ; {} milliers de cycles par Mio envoyé",
                base / MIB,
                peak.saturating_sub(base) / 1024,
                cycles / 200 / 1000
            );
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
