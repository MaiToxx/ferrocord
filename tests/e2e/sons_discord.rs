//! Sons de Discord téléchargés sur le poste (lot L115) : écriture seulement si
//! l'empreinte est juste, réponse bornée, rien redemandé quand le fichier est
//! déjà bon, hors ligne sans plantage.
//!
//! Aucun état global partagé entre ces essais : chacun a son faux serveur, son
//! dossier temporaire et ses propres faux octets.
//!
//! Aucun vrai son de Discord ici : le faux serveur sert de faux octets dont
//! l'essai calcule lui-même l'empreinte.

use crate::support::*;
use ferrocord::audio::sons::discord::{self, Bilan, Entree, TAILLE_MAX};
use ferrocord::net::cdn::{Cdn, CdnHosts, Limits};
use ferrocord::state::notify::Kind;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ferrocord-e2e-sons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Faux octets (pas de l'audio) propres à chaque essai.
fn faux(graine: u8, taille: usize) -> Vec<u8> {
    (0..taille).map(|i| (i as u8).wrapping_mul(31).wrapping_add(graine)).collect()
}

/// Entrée d'essai : l'empreinte vient des faux octets, jamais d'un vrai son.
fn entree(kind: Kind, fichier: &'static str, id: &'static str, octets: &[u8]) -> Entree {
    let sha256: &'static str = Box::leak(discord::sha256(octets).into_boxed_str());
    Entree { kind, symbole: "essai", fichier, id, sha256 }
}

fn chemin(id: &str) -> String {
    format!("/cdn/assets/{id}.mp3")
}

/// Une passe contre le faux serveur, avec le client du CDN (hôtes de l'essai) et la même borne qu'en production.
async fn passe(http: &FakeHttp, dossier: &std::path::Path, table: &[Entree]) -> Bilan {
    let cdn = Cdn::new(http.cdn(), CdnHosts::Loopback, Limits::default());
    // Le faux serveur sert sous `/cdn` : l'hôte de l'essai le contient.
    let hote = http.cdn();
    discord::telecharger(|url| {
        let cdn = cdn.clone();
        async move { cdn.fetch_sound(&url, TAILLE_MAX).await }
    }, dossier, table, &hote)
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn une_empreinte_juste_est_ecrite() {
    let http = FakeHttp::start().await;
    let dir = temp_dir("juste");
    let octets = faux(1, 5_000);
    let table = [entree(Kind::VoiceMute, "mute.mp3", "aaaa000000000001", &octets)];
    http.on("GET", &chemin("aaaa000000000001"), [Response::bytes(200, octets.clone(), "audio/mpeg")]);

    let bilan = passe(&http, &dir, &table).await;
    assert_eq!(bilan, Bilan { ecrits: 1, deja: 0, refuses: 0, interrompue: false });
    assert_eq!(std::fs::read(dir.join("mute.mp3")).unwrap(), octets);
    assert!(!dir.join("mute.mp3.tmp").exists(), "aucun fichier temporaire ne reste");
    // Aucune donnée d'identification, une seule requête.
    let reqs = http.requests();
    assert_eq!(reqs.len(), 1, "{reqs:#?}");
    assert_eq!(reqs[0].path, chemin("aaaa000000000001"));
    assert!(reqs[0].authorization.is_none());
    assert!(reqs[0].headers.iter().all(|(n, _)| n != "cookie" && n != "authorization"), "{:?}", reqs[0].headers);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn une_empreinte_fausse_n_ecrit_rien() {
    let http = FakeHttp::start().await;
    let dir = temp_dir("fausse");
    let attendus = faux(2, 4_000);
    let table = [entree(Kind::VoiceUnmute, "unmute.mp3", "aaaa000000000002", &attendus)];
    // Le serveur répond autre chose que ce qui était attendu (son changé, page d'erreur…).
    http.on("GET", &chemin("aaaa000000000002"), [Response::bytes(200, faux(99, 4_000), "audio/mpeg")]);

    let bilan = passe(&http, &dir, &table).await;
    assert_eq!(bilan, Bilan { ecrits: 0, deja: 0, refuses: 1, interrompue: false });
    assert!(!dir.join("unmute.mp3").exists());
    assert!(!dir.join("unmute.mp3.tmp").exists());
    // Un fichier présent mais faux est SUPPRIMÉ avant d'être redemandé : ici le serveur donne encore le mauvais, il ne reste rien.
    assert!(!dir.join("unmute.mp3").exists());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("unmute.mp3"), b"corrompu").unwrap();
    let bilan = passe(&http, &dir, &table).await;
    assert_eq!((bilan.ecrits, bilan.refuses), (0, 1));
    assert_eq!(http.requests().len(), 2, "le fichier faux est redemandé");
    assert!(!dir.join("unmute.mp3").exists(), "le fichier corrompu a disparu, rien de faux ne reste");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn une_reponse_trop_grosse_est_refusee() {
    let http = FakeHttp::start().await;
    let dir = temp_dir("grosse");
    // L'empreinte serait juste : c'est la taille qui refuse.
    let gros = faux(3, TAILLE_MAX + 1);
    // Sans longueur annoncée, le serveur envoie des zéros : l'empreinte de ce flux est juste,
    // seule la borne, tenue pendant la lecture, peut le refuser.
    let flot = vec![0u8; TAILLE_MAX + 1];
    let table = [entree(Kind::VoiceDeafen, "deafen.mp3", "aaaa000000000003", &gros), entree(Kind::VoiceUndeafen, "undeafen.mp3", "aaaa000000000004", &flot)];
    http.on("GET", &chemin("aaaa000000000003"), [Response::bytes(200, gros, "audio/mpeg")]);
    // Sans longueur annoncée : la lecture s'arrête au plafond, même si l'empreinte du flux est juste.
    http.on("GET", &chemin("aaaa000000000004"), [Response::streamed(TAILLE_MAX + 1)]);

    let bilan = passe(&http, &dir, &table).await;
    assert_eq!((bilan.ecrits, bilan.refuses, bilan.interrompue), (0, 2, false));
    assert!(!dir.join("deafen.mp3").exists() && !dir.join("undeafen.mp3").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn un_fichier_deja_juste_ne_demande_rien() {
    let http = FakeHttp::start().await;
    let dir = temp_dir("present");
    let octets = faux(5, 3_000);
    let table = [entree(Kind::CameraOn, "camera-on.mp3", "aaaa000000000005", &octets)];
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("camera-on.mp3"), &octets).unwrap();

    let bilan = passe(&http, &dir, &table).await;
    assert_eq!(bilan, Bilan { ecrits: 0, deja: 1, refuses: 0, interrompue: false });
    assert!(http.requests().is_empty(), "aucune requête : {:#?}", http.requests());
    assert_eq!(std::fs::read(dir.join("camera-on.mp3")).unwrap(), octets, "intact");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hors_ligne_rien_ne_plante_et_rien_n_est_ecrit() {
    // Un port où plus rien n'écoute.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dir = temp_dir("hors-ligne");
    let octets = faux(6, 2_000);
    let table = [entree(Kind::ViewerJoin, "viewer-join.mp3", "aaaa000000000006", &octets), entree(Kind::PttStart, "ptt-start.mp3", "aaaa000000000007", &octets)];
    let cdn = Cdn::new(format!("http://127.0.0.1:{port}/cdn"), CdnHosts::Loopback, Limits::default());
    let hote = format!("http://127.0.0.1:{port}/cdn");
    let bilan = discord::telecharger(|url| {
        let cdn = cdn.clone();
        async move { cdn.fetch_sound(&url, TAILLE_MAX).await }
    }, &dir, &table, &hote)
    .await;
    assert!(bilan.interrompue, "{bilan:?}");
    assert_eq!((bilan.ecrits, bilan.deja), (0, 0));
    assert!(!dir.join("viewer-join.mp3").exists() && !dir.join("ptt-start.mp3").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn une_passe_continue_apres_un_404_et_s_arrete_sur_une_panne() {
    let http = FakeHttp::start().await;
    let dir = temp_dir("passe");
    let (a, b, c, d) = (faux(7, 1_000), faux(8, 1_000), faux(9, 1_000), faux(10, 1_000));
    let table = [
        entree(Kind::VoiceJoin, "user-join.mp3", "aaaa000000000008", &a),
        entree(Kind::VoiceLeave, "user-leave.mp3", "aaaa000000000009", &b),
        entree(Kind::PttStop, "ptt-stop.mp3", "aaaa00000000000a", &c),
        entree(Kind::StreamStart, "screen-share-on.mp3", "aaaa00000000000b", &d),
    ];
    http.on("GET", &chemin("aaaa000000000008"), [Response::bytes(200, a.clone(), "audio/mpeg")]);
    // Absent chez Discord : on passe au suivant.
    http.on("GET", &chemin("aaaa000000000009"), [Response::bytes(404, Vec::new(), "text/plain")]);
    // Panne du serveur : la passe s'arrête là, le dernier n'est pas demandé.
    http.on("GET", &chemin("aaaa00000000000a"), [Response::bytes(503, Vec::new(), "text/plain")]);
    http.on("GET", &chemin("aaaa00000000000b"), [Response::bytes(200, d, "audio/mpeg")]);

    let bilan = passe(&http, &dir, &table).await;
    assert_eq!(bilan, Bilan { ecrits: 1, deja: 0, refuses: 1, interrompue: true });
    assert!(dir.join("user-join.mp3").exists() && !dir.join("user-leave.mp3").exists() && !dir.join("screen-share-on.mp3").exists());
    let chemins: Vec<String> = http.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(chemins, [chemin("aaaa000000000008"), chemin("aaaa000000000009"), chemin("aaaa00000000000a")], "pas de nouvelle tentative");
    let _ = std::fs::remove_dir_all(&dir);
}
