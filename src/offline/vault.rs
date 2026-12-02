//! Fichiers des plugins locaux (lot E1) : journal des messages supprimés et
//! modifiés, index de la recherche locale. Mêmes garanties que l'historique
//! hors ligne, avec les mêmes fonctions : un fichier par compte, chiffré en
//! AES-256-GCM, la clé protégée par DPAPI ; sans DPAPI, rien n'est écrit.
//! Chaque sorte a son dossier, voisin de `historique` dans le cache local
//! (`%LOCALAPPDATA%\ferrocord\journal`, `…\recherche`), et sa propre clé :
//! effacer l'une ne touche pas aux autres.
//!
//! Le fil ne naît qu'à la première demande ([`Vault::files`]) et s'arrête
//! quand l'interface le rend ([`Vault::release`]) : aucun plugin activé,
//! aucun fil.

//!
//! Un fichier présent mais qui ne se lit pas (tenu par un antivirus, une
//! sauvegarde, erreur passagère du disque) n'est pas un fichier absent : le
//! fil ne répond rien, le relit plus tard ([`RETRY_MS`]), et l'interface
//! n'écrit rien pour ce compte tant qu'elle n'a pas de réponse. Sans cela,
//! la première écriture de la session remplaçait le fichier (audit 0.1.53,
//! constat 12).

use super::{crypt, key, keep_only, key_bytes, purge, purge_all, user_file, write_atomic};
use crate::state::journal::Journal;
use crate::state::local_index::LocalIndex;
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

/// Ce qui est gardé, et dans quel dossier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Journal,
    Index,
    /// Brouillons persistants (lot E3).
    Drafts,
    /// Messages programmés (lot E3).
    Scheduled,
    /// Clé du service de traduction (lot E3) : un seul fichier, compte 0.
    Secrets,
}

impl Kind {
    fn dir(self, root: &Path) -> PathBuf {
        root.join(match self {
            Kind::Journal => "journal",
            Kind::Index => "recherche",
            Kind::Drafts => "brouillons",
            Kind::Scheduled => "programmes",
            Kind::Secrets => "secrets",
        })
    }
}

/// Contenu à enregistrer (encodé dans le fil).
pub enum Payload {
    Journal(Box<Journal>),
    Index(Box<LocalIndex>),
    /// Petit contenu déjà encodé par son plugin (lot E3).
    Raw(Kind, Vec<u8>),
}

impl Payload {
    fn kind(&self) -> Kind {
        match self {
            Payload::Journal(_) => Kind::Journal,
            Payload::Index(_) => Kind::Index,
            Payload::Raw(kind, _) => *kind,
        }
    }

    fn encode(self, user: u64) -> Vec<u8> {
        match self {
            Payload::Journal(j) => j.encode(user),
            Payload::Index(i) => i.encode(user),
            Payload::Raw(_, bytes) => bytes,
        }
    }
}

/// Contenu relu (`None` : aucun, abîmé ou illisible), décodé dans le fil.
#[derive(Debug)]
pub enum Loaded {
    Journal(Option<Box<Journal>>),
    Index(Option<Box<LocalIndex>>),
    /// Contenu déchiffré, décodé par son plugin (lot E3).
    Raw(Kind, Option<Vec<u8>>),
}

#[derive(Debug)]
pub struct VaultEvent {
    pub user: u64,
    pub data: Loaded,
}

/// Dossier parent des dossiers des plugins : celui de `historique`.
pub fn default_root() -> Option<PathBuf> {
    Some(super::default_dir()?.parent()?.to_path_buf())
}

/// Fichier (ou clé) présent mais pas lu : à relire, et à ne pas écraser.
struct Unread;

/// `Ok(None)` : aucun fichier, ou un fichier que rien ne déchiffrera (clé
/// perdue, contenu abîmé).
fn read_blob(dir: &Path, user: u64) -> Result<Option<Vec<u8>>, Unread> {
    let sealed = match std::fs::read(user_file(dir, user)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Unread),
    };
    if key_bytes(dir).is_err() {
        return Err(Unread);
    }
    Ok(key(dir, false).and_then(|k| crypt::open(&k, user, &sealed)))
}

fn write_blob(dir: &Path, user: u64, plain: Vec<u8>) -> Option<()> {
    let key = key(dir, true)?;
    let sealed = crypt::seal(&key, user, plain)?;
    write_atomic(&user_file(dir, user), &sealed).ok()
}

fn decoded(kind: Kind, user: u64, bytes: Option<Vec<u8>>) -> Loaded {
    match kind {
        Kind::Journal => Loaded::Journal(bytes.and_then(|b| Journal::decode(&b, user)).map(Box::new)),
        Kind::Index => Loaded::Index(bytes.and_then(|b| LocalIndex::decode(&b, user)).map(Box::new)),
        Kind::Drafts | Kind::Scheduled | Kind::Secrets => Loaded::Raw(kind, bytes),
    }
}

fn load(root: &Path, kind: Kind, user: u64) -> Result<Loaded, Unread> {
    Ok(decoded(kind, user, read_blob(&kind.dir(root), user)?))
}

/// Délais avant chaque relecture d'un fichier présent mais pas lu : serrés
/// d'abord (un antivirus rend le fichier en quelques instants), puis
/// espacés. Au bout, plus d'essai : rien n'est écrit pour ce compte avant le
/// prochain lancement.
const RETRY_MS: [u64; 9] = [50, 200, 1_000, 2_000, 5_000, 10_000, 30_000, 60_000, 60_000];

/// Lecture à refaire.
struct Retry {
    due: Instant,
    kind: Kind,
    user: u64,
    /// Relectures déjà faites.
    tries: usize,
}

enum Job {
    Load(Kind, u64),
    Save(u64, Payload),
    Purge(Kind, u64),
    KeepOnly(Kind, Vec<u64>),
    PurgeAll(Kind),
    Flush(mpsc::Sender<()>),
}

/// Fil des fichiers des plugins locaux.
pub struct VaultFiles {
    jobs: mpsc::Sender<Job>,
    events: mpsc::Receiver<VaultEvent>,
}

impl VaultFiles {
    fn start(root: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, events) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("ferrocord-journal".into()).spawn(move || {
            let answer = |user: u64, data: Loaded| {
                let _ = tx.send(VaultEvent { user, data });
                wake();
            };
            // Lit, ou remet la lecture à plus tard si le fichier est tenu.
            let read = |kind: Kind, user: u64, tries: usize, retries: &mut Vec<Retry>| match load(&root, kind, user) {
                Ok(data) => answer(user, data),
                Err(Unread) => {
                    if let Some(ms) = RETRY_MS.get(tries) {
                        retries.push(Retry { due: Instant::now() + Duration::from_millis(*ms), kind, user, tries: tries + 1 });
                    }
                }
            };
            // Fichier effacé pendant qu'on attendait de le relire : « aucun ».
            let forget = |retries: &mut Vec<Retry>, gone: &dyn Fn(&Retry) -> bool| {
                retries.retain(|r| {
                    if gone(r) {
                        answer(r.user, decoded(r.kind, r.user, None));
                    }
                    !gone(r)
                });
            };
            let mut retries: Vec<Retry> = Vec::new();
            // Le fil s'arrête quand l'interface rend `VaultFiles` (file fermée).
            loop {
                let job = match retries.iter().map(|r| r.due).min() {
                    None => match rx.recv() {
                        Ok(job) => job,
                        Err(_) => return,
                    },
                    Some(due) => match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let now = Instant::now();
                            let (ready, later): (Vec<Retry>, Vec<Retry>) = std::mem::take(&mut retries).into_iter().partition(|r| r.due <= now);
                            retries = later;
                            for r in ready {
                                read(r.kind, r.user, r.tries, &mut retries);
                            }
                            continue;
                        }
                    },
                };
                match job {
                    Job::Load(kind, user) => {
                        retries.retain(|r| (r.kind, r.user) != (kind, user));
                        read(kind, user, 0, &mut retries);
                    }
                    Job::Save(user, payload) => {
                        let dir = payload.kind().dir(&root);
                        let _ = write_blob(&dir, user, payload.encode(user));
                    }
                    Job::Purge(kind, user) => {
                        purge(&kind.dir(&root), user);
                        forget(&mut retries, &|r| (r.kind, r.user) == (kind, user));
                    }
                    Job::KeepOnly(kind, users) => {
                        keep_only(&kind.dir(&root), &users);
                        forget(&mut retries, &|r| r.kind == kind && !users.contains(&r.user));
                    }
                    Job::PurgeAll(kind) => {
                        purge_all(&kind.dir(&root));
                        forget(&mut retries, &|r| r.kind == kind);
                    }
                    Job::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        // Fil impossible à lancer : les demandes restent sans effet.
        drop(spawned);
        VaultFiles { jobs, events }
    }

    pub fn load(&self, kind: Kind, user: u64) {
        let _ = self.jobs.send(Job::Load(kind, user));
    }

    pub fn save(&self, user: u64, payload: Payload) {
        let _ = self.jobs.send(Job::Save(user, payload));
    }

    pub fn purge(&self, kind: Kind, user: u64) {
        let _ = self.jobs.send(Job::Purge(kind, user));
    }

    pub fn keep_only(&self, kind: Kind, users: Vec<u64>) {
        let _ = self.jobs.send(Job::KeepOnly(kind, users));
    }

    pub fn purge_all(&self, kind: Kind) {
        let _ = self.jobs.send(Job::PurgeAll(kind));
    }

    /// Attend, au plus `wait`, que ce qui a été demandé soit fait.
    pub fn flush(&self, wait: Duration) {
        let (done, rx) = mpsc::channel();
        if self.jobs.send(Job::Flush(done)).is_ok() {
            let _ = rx.recv_timeout(wait);
        }
    }
}

/// Accès aux fichiers des plugins : le dossier et, tant qu'un plugin s'en
/// sert, le fil.
#[derive(Default)]
pub struct Vault {
    /// `None` : rien n'est lu ni écrit (tests, aperçu, système sans DPAPI).
    root: Option<PathBuf>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    files: Option<VaultFiles>,
}

impl Vault {
    pub fn new(root: Option<PathBuf>, wake: Arc<dyn Fn() + Send + Sync>) -> Vault {
        Vault { root: root.filter(|_| super::AVAILABLE), wake: Some(wake), files: None }
    }

    /// Un disque est branché (sinon tout reste en mémoire).
    pub fn attached(&self) -> bool {
        self.root.is_some()
    }

    /// Le fil tourne.
    pub fn running(&self) -> bool {
        self.files.is_some()
    }

    /// Le fil, lancé à la première demande ; `None` sans disque.
    pub fn files(&mut self) -> Option<&VaultFiles> {
        if self.files.is_none() {
            let (root, wake) = (self.root.clone()?, self.wake.clone()?);
            self.files = Some(VaultFiles::start(root, wake));
        }
        self.files.as_ref()
    }

    /// Réponses du fil (rien s'il ne tourne pas).
    pub fn poll(&mut self) -> Vec<VaultEvent> {
        self.files.as_ref().map(|f| f.events.try_iter().collect()).unwrap_or_default()
    }

    /// Plus aucun plugin ne s'en sert : ce qui est demandé se termine, puis
    /// le fil s'arrête.
    pub fn release(&mut self) {
        self.files = None;
    }

    pub fn flush(&self, wait: Duration) {
        if let Some(f) = &self.files {
            f.flush(wait);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::state::journal::tests_support::message;

    fn temp_root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ferrocord-test-coffre-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn journal_is_encrypted_loaded_back_and_purged_and_the_thread_is_lazy() {
        let root = temp_root("journal");
        let mut vault = Vault::new(Some(root.clone()), Arc::new(|| {}));
        assert!(vault.attached() && !vault.running(), "aucun fil avant la première demande");
        assert!(vault.poll().is_empty());
        let mut j = Journal::default();
        j.record_delete(&message(5, 9, "secret du journal"), None, 1000, true);
        let files = vault.files().unwrap();
        files.save(42, Payload::Journal(Box::new(j.clone())));
        files.load(Kind::Journal, 42);
        files.load(Kind::Journal, 43);
        vault.flush(Duration::from_secs(10));
        let raw = std::fs::read(user_file(&root.join("journal"), 42)).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"secret"), "chiffré au repos");
        let got = vault.poll();
        assert!(matches!(&got[0], VaultEvent { user: 42, data: Loaded::Journal(Some(back)) } if back.ghosts(9) == j.ghosts(9)), "{got:?}");
        assert!(matches!(&got[1], VaultEvent { user: 43, data: Loaded::Journal(None) }), "{got:?}");
        vault.files().unwrap().purge_all(Kind::Journal);
        vault.flush(Duration::from_secs(10));
        assert!(!root.join("journal").exists());
        vault.release();
        assert!(!vault.running());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn wait_events(vault: &mut Vault) -> Vec<VaultEvent> {
        let start = std::time::Instant::now();
        loop {
            let got = vault.poll();
            if !got.is_empty() {
                return got;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "aucune réponse du fil");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Un fichier présent mais tenu par un autre programme (antivirus,
    /// sauvegarde) n'est pas « rien » : pas de réponse tant qu'il n'est pas
    /// lu, donc rien ne vient l'écraser ; il est relu dès qu'il est rendu.
    /// De même quand c'est la clé qui est tenue.
    #[test]
    fn a_held_file_is_not_reported_absent_and_is_read_once_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root("tenu");
        let mut vault = Vault::new(Some(root.clone()), Arc::new(|| {}));
        vault.files().unwrap().save(42, Payload::Raw(Kind::Drafts, b"brouillons".to_vec()));
        vault.flush(Duration::from_secs(10));
        let dir = root.join("brouillons");
        for path in [user_file(&dir, 42), dir.join(super::super::KEY_FILE)] {
            let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            vault.files().unwrap().load(Kind::Drafts, 42);
            vault.flush(Duration::from_secs(10));
            // Le temps d'une relecture au moins, le fichier toujours tenu.
            std::thread::sleep(Duration::from_millis(150));
            assert!(vault.poll().is_empty(), "{} tenu : ni contenu, ni « aucun »", path.display());
            drop(held);
            let got = wait_events(&mut vault);
            assert!(matches!(&got[0], VaultEvent { user: 42, data: Loaded::Raw(Kind::Drafts, Some(b)) } if b == b"brouillons"), "{got:?}");
        }
        // Un fichier absent, lui, se dit tout de suite.
        vault.files().unwrap().load(Kind::Drafts, 43);
        vault.flush(Duration::from_secs(10));
        assert!(matches!(&vault.poll()[..], [VaultEvent { user: 43, data: Loaded::Raw(Kind::Drafts, None) }]));
        // Effacé pendant qu'on attend de le relire : « aucun », l'attente s'arrête.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(user_file(&dir, 42)).unwrap();
        vault.files().unwrap().load(Kind::Drafts, 42);
        vault.files().unwrap().purge(Kind::Drafts, 42);
        vault.flush(Duration::from_secs(10));
        assert!(matches!(&vault.poll()[..], [VaultEvent { user: 42, data: Loaded::Raw(Kind::Drafts, None) }]));
        drop(held);
        vault.release();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_a_folder_nothing_runs() {
        let mut vault = Vault::default();
        assert!(!vault.attached() && vault.files().is_none() && !vault.running());
    }
}
