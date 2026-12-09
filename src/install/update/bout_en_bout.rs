//! Mise à jour de bout en bout, en local (lot distrib) : un faux serveur de
//! « Releases » sur 127.0.0.1, un manifeste signé par une clé de test, le
//! vrai fil d'installation, un dossier temporaire à la place de celui de
//! l'exécutable. Détection → téléchargement → vérification → remplacement →
//! relance simulée → confirmation, puis les refus. Rien ne sort de la machine.

use super::manifest::{envelope_json, payload_json, payload_json_on};
use super::{swap, Manifest, Status, Version};
use crate::install::hive::MemoryHive;
use crate::install::memo;
use crate::install::service::{Config, InstallService, MIN_GAP};
use crate::install::{InstallEvent, Installer};
use aws_lc_rs::digest;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
enum Reply {
    Body(Vec<u8>),
    /// Annonce la taille entière, n'envoie que le début, puis coupe.
    Cut(Vec<u8>, usize),
    Redirect(String),
}

/// Faux serveur de fichiers sur 127.0.0.1 ; retient chaque requête reçue.
#[derive(Clone)]
struct Server {
    base: String,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Server { base: format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port()), routes: Arc::default(), seen: Arc::default() };
        let (routes, seen) = (s.routes.clone(), s.seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                seen.lock().unwrap().push(head);
                let reply = routes.lock().unwrap().get(&path).cloned();
                let _ = match reply {
                    None => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    Some(Reply::Redirect(to)) => stream.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()),
                    Some(Reply::Body(b)) => stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes()).and_then(|()| stream.write_all(&b)),
                    Some(Reply::Cut(b, sent)) => stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes()).and_then(|()| stream.write_all(&b[..sent])),
                };
            }
        });
        s
    }

    fn route(&self, path: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(path.to_string(), reply);
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Chemins demandés jusqu'ici.
    fn paths(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|h| h.split_whitespace().nth(1).unwrap_or("").to_string()).collect()
    }
}

fn keypair() -> Ed25519KeyPair {
    Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap()
}

fn public(k: &Ed25519KeyPair) -> [u8; 32] {
    k.public_key().as_ref().try_into().unwrap()
}

fn sign(k: &Ed25519KeyPair, payload: &str) -> Vec<u8> {
    envelope_json(payload, k.sign(payload.as_bytes()).as_ref()).into_bytes()
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, bytes).as_ref().try_into().unwrap()
}

/// Un « exécutable » assez gros pour arriver en plusieurs morceaux.
fn binary(seed: u8) -> Vec<u8> {
    (0..300_000u32).map(|i| (i.wrapping_mul(31).wrapping_add(u32::from(seed)) % 251) as u8).collect()
}

/// Dossier d'installation factice, avec la version 1 en place.
struct Home {
    dir: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("ferrocord-bout-en-bout-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ferrocord.exe"), b"version 1").unwrap();
        Home { dir }
    }

    fn exe(&self) -> PathBuf {
        self.dir.join("ferrocord.exe")
    }

    fn layout(&self) -> swap::Layout {
        swap::Layout { exe: self.exe() }
    }

    fn memo(&self) -> PathBuf {
        self.dir.join("reglages").join(memo::FILE)
    }

    /// Un « lancement » : le fil d'installation de cette version.
    fn service(&self, key: [u8; 32], default_url: &str, current: Version, min_gap: Duration) -> InstallService {
        InstallService::start_with(Config { hive: Box::new(MemoryHive::default()), exe: Some(self.exe()), key: Some(key), default_url: default_url.to_string(), memo: Some(self.memo()), current, min_gap, wake: Arc::new(|| {}) })
    }

    /// Rien d'une mise à jour à moitié faite ne traîne.
    fn assert_untouched(&self) {
        assert_eq!(std::fs::read(self.exe()).unwrap(), b"version 1");
        for name in [swap::NEW, swap::OLD, swap::STATE, "ferrocord.new.exe.part"] {
            assert!(!self.dir.join(name).exists(), "{name} ne devrait pas exister");
        }
        assert_eq!(swap::startup(&self.layout()).unwrap(), swap::Startup::Continue);
        assert_eq!(std::fs::read(self.exe()).unwrap(), b"version 1");
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Attend l'état final d'une opération (ni « recherche », ni « téléchargement »).
fn settle(s: &mut InstallService) -> Status {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        for e in s.poll() {
            if let InstallEvent::Update(st) = e
                && !matches!(st, Status::Checking | Status::Downloading { .. })
            {
                return st;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("le fil d'installation n'a pas répondu");
}

fn available(s: Status) -> Manifest {
    match s {
        Status::Available(m) => m,
        other => panic!("version attendue, reçu {other:?}"),
    }
}

fn failure(s: Status) -> String {
    match s {
        Status::Failed(why) => why,
        other => panic!("échec attendu, reçu {other:?}"),
    }
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const V1: Version = Version(1, 0, 0);

/// Publie `exe` comme la version `version`, à la façon des Releases de
/// GitHub : l'adresse fixe « latest » redirige vers la version, et le
/// fichier vers le stockage. Rend l'adresse fixe du manifeste.
fn publish(srv: &Server, k: &Ed25519KeyPair, version: &str, exe: &[u8], notes: &str) -> String {
    let file = super::source::binary_name(version);
    let payload = payload_json(version, &srv.url(&format!("/moi/ferrocord/releases/download/v{version}/{file}")), &sha(exe), exe.len() as u64, notes);
    srv.route("/moi/ferrocord/releases/latest/download/ferrocord-manifeste.json", Reply::Redirect(srv.url(&format!("/moi/ferrocord/releases/download/v{version}/ferrocord-manifeste.json"))));
    srv.route(&format!("/moi/ferrocord/releases/download/v{version}/ferrocord-manifeste.json"), Reply::Redirect(format!("/stockage/{version}/manifeste")));
    srv.route(&format!("/stockage/{version}/manifeste"), Reply::Body(sign(k, &payload)));
    srv.route(&format!("/moi/ferrocord/releases/download/v{version}/{file}"), Reply::Redirect(srv.url(&format!("/stockage/{version}/exe"))));
    srv.route(&format!("/stockage/{version}/exe"), Reply::Body(exe.to_vec()));
    srv.url("/moi/ferrocord/releases/latest/download/ferrocord-manifeste.json")
}

#[test]
fn update_from_detection_to_confirmed_relaunch() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("complet"));
    let v2 = binary(2);
    let latest = publish(&srv, &k, "9.1.0", &v2, "Corrections et nouveautés");

    // Lancement de la version 1 : adresse intégrée (rien dans local.toml).
    let mut s = home.service(public(&k), &latest, V1, MIN_GAP);
    s.configure_updates(String::new());
    let m = available(settle(&mut s));
    assert_eq!((m.version, m.notes.as_str(), m.size), (Version(9, 1, 0), "Corrections et nouveautés", v2.len() as u64));
    assert_eq!(s.auto_check(), Some(true), "activée par défaut dès qu'une adresse existe");
    assert!(!home.dir.join(swap::NEW).exists(), "rien n'est téléchargé avant le clic");

    // Clic « Télécharger et vérifier ».
    s.download(m);
    assert_eq!(settle(&mut s), Status::Ready(Version(9, 1, 0)));
    assert_eq!(std::fs::read(home.dir.join(swap::NEW)).unwrap(), v2);
    assert_eq!(std::fs::read(home.exe()).unwrap(), b"version 1", "rien n'est remplacé avant le redémarrage");
    assert!(!home.dir.join("ferrocord.new.exe.part").exists());

    // Les requêtes : seulement ce serveur, sans jeton, témoin ni identifiant.
    let seen = srv.seen.lock().unwrap().clone();
    assert_eq!(srv.paths(), ["/moi/ferrocord/releases/latest/download/ferrocord-manifeste.json", "/moi/ferrocord/releases/download/v9.1.0/ferrocord-manifeste.json", "/stockage/9.1.0/manifeste", "/moi/ferrocord/releases/download/v9.1.0/Ferrocord-9.1.0-x64.exe", "/stockage/9.1.0/exe"]);
    for head in &seen {
        let lower = head.to_lowercase();
        assert!(head.starts_with("GET "), "{head}");
        assert!(lower.contains(&format!("user-agent: ferrocord/{}\r\n", env!("CARGO_PKG_VERSION"))), "{head}");
        for banned in ["authorization", "cookie", "x-super-properties", "x-discord", "discord", "x-fingerprint", "referer", "accept-encoding", "?"] {
            assert!(!lower.contains(banned), "« {banned} » dans {head}");
        }
        // Rien que les en-têtes ordinaires d'un client HTTP.
        for line in lower.lines().skip(1).filter(|l| !l.is_empty()) {
            let name = line.split(':').next().unwrap();
            assert!(["host", "user-agent", "accept"].contains(&name), "en-tête inattendu : {line}");
        }
    }
    drop(s);

    // « Redémarrer pour mettre à jour » : le lancement suivant remplace, puis relance.
    let l = home.layout();
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Relaunch);
    assert_eq!(std::fs::read(home.exe()).unwrap(), v2);
    assert_eq!(std::fs::read(home.dir.join(swap::OLD)).unwrap(), b"version 1", "l'ancienne est gardée pour le retour arrière");
    // La relance : la version 9.1.0 démarre à l'essai, affiche sa première image.
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Continue);
    let before = srv.paths().len();
    let mut s = home.service(public(&k), &latest, Version(9, 1, 0), MIN_GAP);
    s.configure_updates(String::new());
    // Vérifiée il y a un instant : pas de nouvelle requête (jamais en rafale).
    assert_eq!(settle(&mut s), Status::Idle);
    assert_eq!(srv.paths().len(), before);
    s.confirm_started();
    wait_for("confirmation de la nouvelle version", || !home.dir.join(swap::OLD).exists() && !home.dir.join(swap::STATE).exists());
    // « Rechercher maintenant » vérifie toujours : à jour.
    s.check_updates();
    assert_eq!(settle(&mut s), Status::UpToDate { refused: None });
    assert_eq!(srv.paths().len(), before + 3);
    assert!(memo::read(&home.memo()).derniere_verification > 0);
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Continue);
    assert_eq!(std::fs::read(home.exe()).unwrap(), v2);
}

/// La première image confirme la version à l'essai même si la vérification
/// du lancement attend un serveur qui ne répond pas : fermer Ferrocord
/// pendant cette attente ne doit pas la faire passer pour une version qui
/// n'a pas démarré.
/// Notes de plusieurs versions : publication avec historique → manifeste lu par le fil d'installation
/// → notes de chaque version sautée (de la plus récente à la plus ancienne) → notes cumulées gardées au
/// téléchargement → rendues au lancement de la nouvelle version.
#[test]
fn skipped_versions_notes_reach_the_banner() {
    use super::manifest::payload_json_history;
    let (srv, k, home) = (Server::start(), keypair(), Home::new("historique"));
    let v2 = binary(2);
    let file = super::source::binary_name("9.1.0");
    let history = [("9.0.5", "- cinq"), ("9.0.4", "- quatre"), ("9.0.2", "- deux"), ("0.9.0", "- trop vieux")];
    let payload = payload_json_history("stable", "9.1.0", &srv.url(&format!("/m/f/releases/download/v9.1.0/{file}")), &sha(&v2), v2.len() as u64, "- neuf", &history);
    srv.route("/m/f/releases/latest/download/ferrocord-manifeste.json", Reply::Body(sign(&k, &payload)));
    srv.route("/m/f/releases/download/v9.1.0/Ferrocord-9.1.0-x64.exe", Reply::Body(v2.clone()));
    let latest = srv.url("/m/f/releases/latest/download/ferrocord-manifeste.json");

    // Installé : 9.0.3, donc 9.0.4, 9.0.5 et 9.1.0 sont nouvelles.
    let installed = Version(9, 0, 3);
    let mut s = home.service(public(&k), &latest, installed, MIN_GAP);
    s.configure_updates(String::new());
    let m = available(settle(&mut s));
    let seen: Vec<String> = m.notes_since(installed).iter().map(|(v, n)| format!("{v} {n}")).collect();
    assert_eq!(seen, ["9.1.0 - neuf", "9.0.5 - cinq", "9.0.4 - quatre"]);

    // Au clic : les notes cumulées sont gardées, puis rendues au lancement de 9.1.0.
    let dir = home.dir.join("notes");
    let text = super::news::cumulative(&m, installed, crate::i18n::Lang::Fr);
    super::news::save(&dir, "9.1.0", &text);
    assert_eq!(super::news::pending(&dir, "9.1.0").as_deref(), Some("Version 9.1.0\n- neuf\n\nVersion 9.0.5\n- cinq\n\nVersion 9.0.4\n- quatre"));
}

#[test]
fn confirmation_does_not_wait_for_a_silent_server() {
    let (k, home) = (keypair(), Home::new("muet"));
    // Un serveur qui accepte la connexion et ne répond jamais.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = format!("http://127.0.0.1:{}/manifeste", listener.local_addr().unwrap().port());
    let kept = Arc::new(Mutex::new(Vec::new()));
    let keep = kept.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            keep.lock().unwrap().push(stream);
        }
    });
    // La version 2 vient de remplacer la 1 : elle démarre à l'essai.
    let l = home.layout();
    std::fs::write(home.dir.join(swap::NEW), b"version 2").unwrap();
    swap::stage(&l, &Manifest { version: Version(2, 0, 0), url: String::new(), sha256: sha(b"version 2"), size: 9, notes: String::new(), deflate: None, history: Vec::new() }).unwrap();
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Relaunch);
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Continue);
    let mut s = home.service(public(&k), &silent, Version(2, 0, 0), Duration::ZERO);
    s.configure_updates(String::new());
    let start = Instant::now();
    while kept.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "la vérification n'a pas commencé");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Première image.
    s.confirm_started();
    let start = Instant::now();
    while home.dir.join(swap::STATE).exists() || home.dir.join(swap::OLD).exists() {
        assert!(start.elapsed() < Duration::from_secs(3), "confirmation retenue derrière la vérification");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn version_that_does_not_start_is_rolled_back_and_not_offered_again() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("retour"));
    let v2 = binary(3);
    let latest = publish(&srv, &k, "9.2.0", &v2, "");
    let mut s = home.service(public(&k), &latest, V1, Duration::ZERO);
    s.configure_updates(String::new());
    let m = available(settle(&mut s));
    s.download(m);
    assert_eq!(settle(&mut s), Status::Ready(Version(9, 2, 0)));
    drop(s);
    let l = home.layout();
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Relaunch);
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Continue, "à l'essai");
    // Elle plante avant sa première image ; l'utilisateur relance.
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Relaunch);
    assert_eq!(std::fs::read(home.exe()).unwrap(), b"version 1");
    assert_eq!(swap::startup(&l).unwrap(), swap::Startup::Continue);
    let mut s = home.service(public(&k), &latest, V1, Duration::ZERO);
    s.configure_updates(String::new());
    assert_eq!(settle(&mut s), Status::UpToDate { refused: Some("9.2.0".into()) });
}

#[test]
fn bad_signature_other_channel_and_older_versions_are_refused() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("refus"));
    let exe = binary(4);
    let url = srv.url("/f.exe");
    srv.route("/f.exe", Reply::Body(exe.clone()));
    let good = payload_json("9.0.0", &url, &sha(&exe), exe.len() as u64, "");
    // Signé par une autre clé ; altéré après signature ; autre canal.
    srv.route("/autre-cle.json", Reply::Body(sign(&keypair(), &good)));
    srv.route("/altere.json", Reply::Body(String::from_utf8(sign(&k, &good)).unwrap().replace("9.0.0", "9.9.0").into_bytes()));
    srv.route("/beta.json", Reply::Body(sign(&k, &payload_json_on("beta", "9.0.0", &url, &sha(&exe), exe.len() as u64, ""))));
    // Plus ancienne que la version installée, puis la même.
    srv.route("/ancienne.json", Reply::Body(sign(&k, &payload_json("0.9.9", &url, &sha(&exe), exe.len() as u64, ""))));
    srv.route("/meme.json", Reply::Body(sign(&k, &payload_json("1.0.0", &url, &sha(&exe), exe.len() as u64, ""))));
    let mut s = home.service(public(&k), "", V1, Duration::ZERO);
    for (path, why) in [("/autre-cle.json", "signature invalide"), ("/altere.json", "signature invalide"), ("/beta.json", "autre canal"), ("/absent.json", "404")] {
        s.configure_updates(srv.url(path));
        let got = failure(settle(&mut s));
        assert!(got.contains(why), "{path} : {got}");
    }
    for path in ["/ancienne.json", "/meme.json"] {
        s.configure_updates(srv.url(path));
        assert_eq!(settle(&mut s), Status::UpToDate { refused: None }, "{path} : pas de retour en arrière");
    }
    // Même demandée de force, une version plus ancienne n'est pas téléchargée.
    s.download(Manifest { version: Version(0, 9, 9), url: url.clone(), sha256: sha(&exe), size: exe.len() as u64, notes: String::new(), deflate: None, history: Vec::new() });
    assert!(failure(settle(&mut s)).contains("plus ancienne"));
    assert!(!srv.paths().iter().any(|p| p == "/f.exe"), "l'exécutable n'a jamais été demandé");
    drop(s);
    home.assert_untouched();
}

#[test]
fn wrong_hash_and_cut_download_leave_nothing_behind() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("abime"));
    let exe = binary(5);
    // Le serveur rend un autre fichier que celui du manifeste (même taille).
    srv.route("/autre.exe", Reply::Body(binary(6)));
    srv.route("/faux-sha.json", Reply::Body(sign(&k, &payload_json("9.0.0", &srv.url("/autre.exe"), &sha(&exe), exe.len() as u64, ""))));
    // Le téléchargement est coupé à mi-chemin.
    srv.route("/coupe.exe", Reply::Cut(exe.clone(), exe.len() / 2));
    srv.route("/coupe.json", Reply::Body(sign(&k, &payload_json("9.0.0", &srv.url("/coupe.exe"), &sha(&exe), exe.len() as u64, ""))));
    // Le fichier est plus gros qu'annoncé par le manifeste.
    srv.route("/gros.json", Reply::Body(sign(&k, &payload_json("9.0.0", &srv.url("/autre.exe"), &sha(&exe), 1000, ""))));
    let mut s = home.service(public(&k), "", V1, Duration::ZERO);
    for (path, why) in [("/faux-sha.json", "SHA-256"), ("/coupe.json", "interrompu"), ("/gros.json", "trop grosse")] {
        s.configure_updates(srv.url(path));
        let m = available(settle(&mut s));
        s.download(m);
        let got = failure(settle(&mut s));
        assert!(got.contains(why), "{path} : {got}");
        assert!(!home.dir.join(swap::NEW).exists() && !home.dir.join("ferrocord.new.exe.part").exists(), "{path}");
    }
    drop(s);
    home.assert_untouched();
}

#[test]
fn redirection_to_an_unexpected_host_is_refused_before_any_connection() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("redirection"));
    let exe = binary(7);
    let port = srv.base.rsplit(':').next().unwrap().to_string();
    // Le manifeste renvoie ailleurs : hôte inconnu en HTTPS, puis un autre nom local.
    srv.route("/ailleurs.json", Reply::Redirect("https://exemple.invalid/manifeste.json".into()));
    srv.route("/autre-nom.json", Reply::Redirect(format!("http://localhost:{port}/bon.json")));
    srv.route("/bon.json", Reply::Body(sign(&k, &payload_json("9.0.0", &srv.url("/f.exe"), &sha(&exe), exe.len() as u64, ""))));
    // Le manifeste est bon, mais l'exécutable renvoie ailleurs.
    srv.route("/f.exe", Reply::Redirect("https://exemple.invalid/f.exe".into()));
    let mut s = home.service(public(&k), "", V1, Duration::ZERO);
    for path in ["/ailleurs.json", "/autre-nom.json"] {
        s.configure_updates(srv.url(path));
        let got = failure(settle(&mut s));
        assert!(got.contains("hôte non autorisé"), "{path} : {got}");
    }
    assert!(!srv.paths().iter().any(|p| p == "/bon.json"), "la redirection n'a pas été suivie");
    s.configure_updates(srv.url("/bon.json"));
    let m = available(settle(&mut s));
    s.download(m);
    let got = failure(settle(&mut s));
    assert!(got.contains("hôte non autorisé"), "{got}");
    drop(s);
    home.assert_untouched();
}

#[test]
fn automatic_check_can_be_turned_off_and_is_remembered() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("reglage"));
    let latest = publish(&srv, &k, "9.3.0", &binary(8), "");
    let mut s = home.service(public(&k), &latest, V1, MIN_GAP);
    s.set_auto_check(false);
    wait_for("réglage pris en compte", || s.auto_check() == Some(false));
    s.configure_updates(String::new());
    assert_eq!(settle(&mut s), Status::Idle);
    assert!(srv.paths().is_empty(), "aucune requête sans le réglage");
    // Le bouton, lui, vérifie.
    s.check_updates();
    assert_eq!(available(settle(&mut s)).version, Version(9, 3, 0));
    drop(s);
    // Lancement suivant : le réglage est resté, toujours aucune requête.
    let before = srv.paths().len();
    let mut s = home.service(public(&k), &latest, V1, MIN_GAP);
    s.configure_updates(String::new());
    assert_eq!(settle(&mut s), Status::Idle);
    assert_eq!((s.auto_check(), srv.paths().len()), (Some(false), before));
    assert_eq!(memo::read(&home.memo()).verifier_auto, Some(false));
    // Une adresse de local.toml l'emporte sur celle intégrée.
    srv.route("/a-moi.json", Reply::Body(sign(&k, &payload_json("9.4.0", &srv.url("/f.exe"), &[1; 32], 10, ""))));
    s.configure_updates(srv.url("/a-moi.json"));
    assert_eq!(settle(&mut s), Status::Idle);
    s.check_updates();
    assert_eq!(available(settle(&mut s)).version, Version(9, 4, 0));
}

/// Deflate brut, niveau 9, comme `tools/signer`.
fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

/// Mise à jour proposée avec son exécutable compressé : `packed` est ce que
/// sert « /f.deflate », `announced` la taille compressée écrite au manifeste,
/// `announced_raw` la taille de l'exécutable qu'il annonce.
fn with_deflate(srv: &Server, k: &Ed25519KeyPair, exe: &[u8], packed: Vec<u8>, announced: u64, announced_raw: u64) -> String {
    srv.route("/f.exe", Reply::Body(exe.to_vec()));
    srv.route("/f.deflate", Reply::Body(packed));
    let payload = super::manifest::payload_json_deflate("stable", "9.0.0", &srv.url("/f.exe"), &sha(exe), announced_raw, "", Some((&srv.url("/f.deflate"), announced)));
    srv.route("/m.json", Reply::Body(sign(k, &payload)));
    srv.url("/m.json")
}

/// Télécharge la mise à jour du manifeste `manifest` ; rend l'état final.
fn download_from(home: &Home, k: &Ed25519KeyPair, manifest: String) -> Status {
    let mut s = home.service(public(k), "", V1, Duration::ZERO);
    s.configure_updates(manifest);
    let m = available(settle(&mut s));
    s.download(m);
    settle(&mut s)
}

#[test]
fn compressed_update_is_unpacked_and_checked() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("compresse"));
    let exe = binary(9);
    let packed = deflate(&exe);
    assert!(packed.len() < exe.len() / 2, "l'exécutable d'essai se compresse");
    let m = with_deflate(&srv, &k, &exe, packed.clone(), packed.len() as u64, exe.len() as u64);
    assert_eq!(download_from(&home, &k, m), Status::Ready(Version(9, 0, 0)));
    // Les octets installés sont ceux de l'exécutable, vérifiés sur le décompressé.
    assert_eq!(std::fs::read(home.dir.join(swap::NEW)).unwrap(), exe);
    assert_eq!(srv.paths(), ["/m.json", "/f.deflate"], "le brut n'est pas demandé");
    assert!(!home.dir.join("ferrocord.new.exe.part").exists());
}

#[test]
fn corrupt_compressed_update_falls_back_to_the_raw_executable() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("compresse-abime"));
    let exe = binary(10);
    let good = deflate(&exe);
    // Octets du milieu changés : flux illisible ou empreinte fausse.
    let mut bad = good.clone();
    let mid = bad.len() / 2;
    for b in &mut bad[mid..mid + 16] {
        *b ^= 0xA5;
    }
    let m = with_deflate(&srv, &k, &exe, bad, good.len() as u64, exe.len() as u64);
    assert_eq!(download_from(&home, &k, m), Status::Ready(Version(9, 0, 0)));
    assert_eq!(std::fs::read(home.dir.join(swap::NEW)).unwrap(), exe);
    assert_eq!(srv.paths(), ["/m.json", "/f.deflate", "/f.exe"], "compressé d'abord, puis brut une seule fois");

    // Compressé coupé en route : même repli.
    let (srv, home) = (Server::start(), Home::new("compresse-coupe"));
    srv.route("/f.exe", Reply::Body(exe.clone()));
    srv.route("/f.deflate", Reply::Cut(good.clone(), good.len() / 2));
    let payload = super::manifest::payload_json_deflate("stable", "9.0.0", &srv.url("/f.exe"), &sha(&exe), exe.len() as u64, "", Some((&srv.url("/f.deflate"), good.len() as u64)));
    srv.route("/m.json", Reply::Body(sign(&k, &payload)));
    assert_eq!(download_from(&home, &k, srv.url("/m.json")), Status::Ready(Version(9, 0, 0)));
    assert_eq!(std::fs::read(home.dir.join(swap::NEW)).unwrap(), exe);
}

#[test]
fn compressed_update_bigger_than_announced_is_refused_then_raw_is_used() {
    let (srv, k, home) = (Server::start(), keypair(), Home::new("compresse-gros"));
    let exe = binary(11);
    let packed = deflate(&exe);
    // Le fichier compressé a plus d'octets qu'annoncé : refusé, repli sur le brut.
    let m = with_deflate(&srv, &k, &exe, packed.clone(), packed.len() as u64 - 10, exe.len() as u64);
    assert_eq!(download_from(&home, &k, m), Status::Ready(Version(9, 0, 0)));
    assert_eq!(std::fs::read(home.dir.join(swap::NEW)).unwrap(), exe);
    assert_eq!(srv.paths(), ["/m.json", "/f.deflate", "/f.exe"]);

    // Décompressé plus gros que la taille signée : refusé aux deux essais, rien ne reste.
    let (srv, home) = (Server::start(), Home::new("compresse-bombe"));
    let m = with_deflate(&srv, &k, &exe, packed.clone(), packed.len() as u64, 1000);
    let got = failure(download_from(&home, &k, m));
    assert!(got.contains("trop grosse"), "{got}");
    assert_eq!(srv.paths(), ["/m.json", "/f.deflate", "/f.exe"]);
    assert!(!home.dir.join(swap::NEW).exists() && !home.dir.join("ferrocord.new.exe.part").exists());
    home.assert_untouched();
}

