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

use super::{crypt, key, keep_only, key_bytes, purge, purge_all, user_file, write_atomic, Keys};
use crate::state::journal::Journal;
use crate::state::local_index::{Delta, LocalIndex};
use std::{
    collections::{HashMap, HashSet},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

/// Début d'un index en journal : suivi d'enregistrements `longueur (4 octets,
/// petit-boutiste)` + texte chiffré. Un fichier qui n'en commence pas est
/// l'ancien format (un seul bloc chiffré), relu une fois puis remplacé.
const LOG_MAGIC: &[u8; 4] = b"FIX2";
/// Le journal est compacté (réécrit en un seul enregistrement) au plus tard
/// toutes les 30 min s'il a grandi, et dès qu'il dépasse cette taille.
const COMPACT_EVERY: Duration = Duration::from_secs(30 * 60);
const COMPACT_BYTES: usize = 8 << 20;
/// Différences gardées en attente quand le fichier n'a pas pu être écrit :
/// au-delà, les plus anciennes sont fusionnées (rien n'est jeté).
const MAX_BACKLOG: usize = 64;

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
    /// Petit contenu déjà encodé par son plugin (lot E3).
    Raw(Kind, Vec<u8>),
}

impl Payload {
    fn kind(&self) -> Kind {
        match self {
            Payload::Journal(_) => Kind::Journal,
            Payload::Raw(kind, _) => *kind,
        }
    }

    fn encode(self, user: u64) -> Vec<u8> {
        match self {
            Payload::Journal(j) => j.encode(user),
            Payload::Raw(_, bytes) => bytes,
        }
    }
}

/// Contenu relu (`None` : aucun, abîmé ou illisible), décodé dans le fil.
#[derive(Debug)]
pub enum Loaded {
    Journal(Option<Box<Journal>>),
    Index(Option<Box<LocalIndex>>),
    /// Le journal de l'index est reparti de zéro (clé recréée, fichier
    /// effacé de l'extérieur) : l'interface doit tout lui redonner.
    Fresh,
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

fn write_blob(dir: &Path, user: u64, plain: Vec<u8>, keys: &mut Keys) -> Option<()> {
    let sealed = crypt::seal(keys.get(dir)?, user, plain)?;
    write_atomic(&user_file(dir, user), &sealed).ok()
}

/// Index relu d'un fichier, et ce qu'il faut savoir pour y ajouter à la suite.
pub(crate) struct IndexRead {
    pub index: LocalIndex,
    /// Octets du fichier qui forment des enregistrements entiers.
    pub valid: usize,
    pub records: usize,
    /// Ancien format (un seul bloc), à remplacer.
    pub legacy: bool,
    /// Fin abîmée ou tronquée (écriture interrompue) : ignorée.
    pub torn: bool,
}

/// Rejoue un fichier d'index : journal (enregistrements entiers seulement, la
/// fin tronquée ou abîmée est ignorée) ou ancien format. `None` : ni l'un ni
/// l'autre (autre clé, autre compte, contenu abîmé dès le début).
pub(crate) fn replay(key: &crypt::Key, user: u64, raw: &[u8]) -> Option<IndexRead> {
    let Some(mut rest) = raw.strip_prefix(&LOG_MAGIC[..]) else {
        let index = LocalIndex::decode(&crypt::open(key, user, raw)?, user)?;
        return Some(IndexRead { index, valid: raw.len(), records: 1, legacy: true, torn: false });
    };
    let mut index = LocalIndex::default();
    let (mut valid, mut records, mut torn) = (LOG_MAGIC.len(), 0, false);
    while !rest.is_empty() {
        let record = (|| {
            let (len, tail) = rest.split_first_chunk::<4>()?;
            let (sealed, tail) = tail.split_at_checked(u32::from_le_bytes(*len) as usize)?;
            let delta = Delta::decode(&crypt::open(key, user, sealed)?, user)?;
            Some((delta, tail))
        })();
        let Some((delta, tail)) = record else {
            torn = true;
            break;
        };
        valid += rest.len() - tail.len();
        rest = tail;
        records += 1;
        index.apply(delta);
    }
    Some(IndexRead { index, valid, records, legacy: false, torn })
}

/// Un enregistrement du journal : longueur, puis texte chiffré.
fn frame(key: &crypt::Key, user: u64, plain: Vec<u8>) -> Option<Vec<u8>> {
    let sealed = crypt::seal(key, user, plain)?;
    let mut out = Vec::with_capacity(4 + sealed.len());
    out.extend_from_slice(&u32::try_from(sealed.len()).ok()?.to_le_bytes());
    out.extend_from_slice(&sealed);
    Some(out)
}

/// Fichier d'index tout neuf : l'index entier en un seul enregistrement.
pub(crate) fn index_file(key: &crypt::Key, user: u64, index: &LocalIndex) -> Option<Vec<u8>> {
    let mut out = LOG_MAGIC.to_vec();
    out.extend_from_slice(&frame(key, user, index.encode(user))?);
    Some(out)
}

/// Ajoute `bytes` après les `valid` premiers octets du fichier (ce qui suit,
/// fin abîmée d'une écriture interrompue, est coupé), puis le fait atteindre
/// le disque. `valid` nul : le fichier commence par son en-tête.
fn append_at(path: &Path, valid: usize, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    f.set_len(valid as u64)?;
    f.seek(SeekFrom::Start(valid as u64))?;
    if valid == 0 {
        f.write_all(LOG_MAGIC)?;
    }
    f.write_all(bytes)?;
    f.sync_data()
}

/// Où en est le journal d'un compte, dans le fil.
#[derive(Clone, Copy)]
struct Log {
    valid: usize,
    records: usize,
    compacted: Instant,
}

/// Journaux d'index du fil : ajouts, compactage, différences en attente.
#[derive(Default)]
struct IndexLogs {
    logs: HashMap<u64, Log>,
    backlog: HashMap<u64, Vec<Delta>>,
    /// Comptes dont le journal a déjà été écrit dans cette session : si leur
    /// fichier a disparu, l'interface doit le refaire en entier.
    seen: HashSet<u64>,
}

impl IndexLogs {
    /// Ajoute la différence au journal du compte. Fichier présent mais pas
    /// lu, ou écriture refusée : elle attend la suivante. Vrai si le journal
    /// est reparti de zéro sans que l'interface le sache (elle doit alors
    /// tout redonner).
    fn append(&mut self, dir: &Path, keys: &mut Keys, user: u64, delta: Delta) -> bool {
        let mut queue = self.backlog.remove(&user).unwrap_or_default();
        if !delta.is_empty() {
            queue.push(delta);
        }
        if queue.is_empty() {
            return false;
        }
        if let Some(fresh) = self.try_append(dir, keys, user, &queue) {
            return fresh;
        }
        self.logs.remove(&user);
        // Trop de différences en attente : les plus anciennes sont fusionnées.
        while queue.len() > MAX_BACKLOG {
            let oldest = queue.remove(0);
            queue[0] = oldest.then(std::mem::take(&mut queue[0]));
        }
        self.backlog.insert(user, queue);
        false
    }

    /// `None` : rien n'a pu être écrit. `Some(vrai)` : écrit, mais le journal
    /// est reparti de zéro alors qu'il avait déjà servi dans la session.
    fn try_append(&mut self, dir: &Path, keys: &mut Keys, user: u64, queue: &[Delta]) -> Option<bool> {
        let key = keys.get(dir)?;
        let path = user_file(dir, user);
        // Le fichier n'est plus tel que nous l'avons laissé (effacé, coupé,
        // changé de l'extérieur) : on le relit avant d'y ajouter quoi que ce soit.
        let intact = self.logs.get(&user).is_some_and(|log| std::fs::metadata(&path).is_ok_and(|m| m.len() == log.valid as u64));
        if !intact {
            self.logs.remove(&user);
        }
        let mut fresh = false;
        if !self.logs.contains_key(&user) {
            let seen = self.seen.contains(&user);
            let log = match std::fs::read(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fresh = seen;
                    Log { valid: 0, records: 0, compacted: Instant::now() }
                }
                Err(_) => return None,
                // Fichier lisible et entier : on continue à sa suite.
                Ok(raw) => match replay(key, user, &raw) {
                    Some(r) if !r.legacy && !r.torn => Log { valid: r.valid, records: r.records, compacted: Instant::now() },
                    // Ancien format, fin abîmée, ou illisible : réécrit en entier avec la différence.
                    found => {
                        fresh = seen && found.as_ref().is_none_or(|r| r.records == 0);
                        let mut index = found.map(|r| r.index).unwrap_or_default();
                        for d in queue {
                            index.apply(d.clone());
                        }
                        let bytes = index_file(key, user, &index)?;
                        write_atomic(&path, &bytes).ok()?;
                        self.logs.insert(user, Log { valid: bytes.len(), records: 1, compacted: Instant::now() });
                        self.seen.insert(user);
                        return Some(fresh);
                    }
                },
            };
            self.logs.insert(user, log);
        }
        let log = self.logs.get_mut(&user)?;
        for d in queue {
            let framed = frame(key, user, d.encode(user))?;
            append_at(&path, log.valid, &framed).ok()?;
            log.valid = log.valid.max(LOG_MAGIC.len()) + framed.len();
            log.records += 1;
        }
        self.seen.insert(user);
        if log.valid > COMPACT_BYTES || (log.records > 1 && log.compacted.elapsed() >= COMPACT_EVERY) {
            self.compact(dir, keys, user);
        }
        Some(fresh)
    }

    /// Réécrit le journal du compte en un seul enregistrement (rien à faire
    /// s'il n'en a qu'un).
    fn compact(&mut self, dir: &Path, keys: &mut Keys, user: u64) {
        let Some(key) = keys.get(dir) else { return };
        let path = user_file(dir, user);
        let Some(read) = std::fs::read(&path).ok().and_then(|raw| replay(key, user, &raw)) else { return };
        let Some(bytes) = index_file(key, user, &read.index) else { return };
        if write_atomic(&path, &bytes).is_ok() {
            self.logs.insert(user, Log { valid: bytes.len(), records: 1, compacted: Instant::now() });
        }
    }

    /// Fermeture : ce qui attendait est écrit, le journal compacté s'il a grandi.
    fn finish(&mut self, dir: &Path, keys: &mut Keys, user: u64) {
        self.append(dir, keys, user, Delta::default());
        if self.logs.get(&user).is_some_and(|l| l.records > 1) {
            self.compact(dir, keys, user);
        }
    }

    /// Le fichier du compte a été effacé : son état et sa file sont oubliés.
    fn forget_user(&mut self, user: u64) {
        self.logs.remove(&user);
        self.backlog.remove(&user);
        self.seen.remove(&user);
    }

    /// Seuls ces comptes gardent leur fichier. Un journal dont le fichier
    /// aurait disparu avec le dossier est reconnu à l'ajout suivant.
    fn forget_except(&mut self, users: &[u64]) {
        self.logs.retain(|u, _| users.contains(u));
        self.backlog.retain(|u, _| users.contains(u));
        self.seen.retain(|u| users.contains(u));
    }

    fn forget_all(&mut self) {
        self.logs.clear();
        self.backlog.clear();
        self.seen.clear();
    }
}

fn decoded(kind: Kind, user: u64, bytes: Option<Vec<u8>>) -> Loaded {
    match kind {
        Kind::Journal => Loaded::Journal(bytes.and_then(|b| Journal::decode(&b, user)).map(Box::new)),
        Kind::Index => Loaded::Index(bytes.and_then(|b| LocalIndex::decode(&b, user)).map(Box::new)),
        Kind::Drafts | Kind::Scheduled | Kind::Secrets => Loaded::Raw(kind, bytes),
    }
}

#[cfg(all(test, windows))]
fn load(root: &Path, kind: Kind, user: u64) -> Result<Loaded, Unread> {
    load_with_log(root, kind, user, &mut IndexLogs::default())
}

/// Lit le fichier ; l'index d'un journal entier et sain laisse à `logs` ce
/// que la lecture a appris (octets valides, enregistrements) : le premier
/// ajout de la session n'a pas à tout rejouer une seconde fois.
fn load_with_log(root: &Path, kind: Kind, user: u64, logs: &mut IndexLogs) -> Result<Loaded, Unread> {
    let dir = kind.dir(root);
    if kind == Kind::Index {
        // Journal d'ajouts (ou ancien fichier entier) : rejoué dans ce fil.
        let raw = match std::fs::read(user_file(&dir, user)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(decoded(kind, user, None)),
            Err(_) => return Err(Unread),
        };
        if key_bytes(&dir).is_err() {
            return Err(Unread);
        }
        let read = key(&dir, false).and_then(|k| replay(&k, user, &raw));
        if let Some(r) = &read
            && !r.legacy
            && !r.torn
        {
            logs.logs.insert(user, Log { valid: r.valid, records: r.records, compacted: Instant::now() });
        }
        return Ok(Loaded::Index(read.map(|r| Box::new(r.index))));
    }
    Ok(decoded(kind, user, read_blob(&dir, user)?))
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
    /// Différence de l'index de recherche, ajoutée à son journal.
    Append(u64, Box<Delta>),
    /// Fermeture : le journal de l'index est compacté.
    Finish(u64),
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
            let read = |kind: Kind, user: u64, tries: usize, retries: &mut Vec<Retry>, logs: &mut IndexLogs| match load_with_log(&root, kind, user, logs) {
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
            let mut keys = Keys::default();
            let mut logs = IndexLogs::default();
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
                                read(r.kind, r.user, r.tries, &mut retries, &mut logs);
                            }
                            continue;
                        }
                    },
                };
                match job {
                    Job::Load(kind, user) => {
                        retries.retain(|r| (r.kind, r.user) != (kind, user));
                        read(kind, user, 0, &mut retries, &mut logs);
                    }
                    Job::Save(user, payload) => {
                        let dir = payload.kind().dir(&root);
                        let _ = write_blob(&dir, user, payload.encode(user), &mut keys);
                    }
                    Job::Append(user, delta) => {
                        if logs.append(&Kind::Index.dir(&root), &mut keys, user, *delta) {
                            answer(user, Loaded::Fresh);
                        }
                    }
                    Job::Finish(user) => logs.finish(&Kind::Index.dir(&root), &mut keys, user),
                    Job::Purge(kind, user) => {
                        let dir = kind.dir(&root);
                        purge(&dir, user);
                        keys.forget(&dir);
                        if kind == Kind::Index {
                            logs.forget_user(user);
                        }
                        forget(&mut retries, &|r| (r.kind, r.user) == (kind, user));
                    }
                    Job::KeepOnly(kind, users) => {
                        let dir = kind.dir(&root);
                        keep_only(&dir, &users);
                        keys.forget(&dir);
                        if kind == Kind::Index {
                            logs.forget_except(&users);
                        }
                        forget(&mut retries, &|r| r.kind == kind && !users.contains(&r.user));
                    }
                    Job::PurgeAll(kind) => {
                        let dir = kind.dir(&root);
                        purge_all(&dir);
                        keys.forget(&dir);
                        if kind == Kind::Index {
                            logs.forget_all();
                        }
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

    /// Ajoute à l'index enregistré ce qui a changé depuis (journal en ajout seul).
    pub fn append_index(&self, user: u64, delta: Delta) {
        let _ = self.jobs.send(Job::Append(user, Box::new(delta)));
    }

    /// Fermeture : le journal de l'index est compacté (ce qui attendait est écrit d'abord).
    pub fn finish_index(&self, user: u64) {
        let _ = self.jobs.send(Job::Finish(user));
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

    fn put(ix: &mut LocalIndex, id: u64, text: &str) {
        assert!(ix.upsert(&message(id, 9, text), None));
    }

    /// Journal de l'index : chaque enregistrement n'ajoute que la différence,
    /// la relecture rejoue tout, une fin tronquée est ignorée (et coupée à
    /// l'écriture suivante), l'ancien fichier entier est relu puis remplacé,
    /// et la fermeture compacte.
    #[test]
    fn the_index_journal_appends_replays_and_compacts() {
        let root = temp_root("index-journal");
        let dir = Kind::Index.dir(&root);
        let path = user_file(&dir, 42);
        let (mut keys, mut logs) = (Keys::default(), IndexLogs::default());
        let size = || std::fs::metadata(&path).map_or(0, |m| m.len());
        let replayed = |keys: &mut Keys| {
            let raw = std::fs::read(&path).unwrap();
            replay(keys.get(&dir).unwrap(), 42, &raw).expect("relu")
        };

        let mut ix = LocalIndex::default();
        for id in 1..=20 {
            put(&mut ix, id, &format!("un texte assez long pour compter {id}"));
        }
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        let first = size();
        put(&mut ix, 21, "un seul message de plus");
        ix.remove(3);
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        let second = size() - first;
        assert!(second < first / 4, "seule la différence est écrite : {second} octets après {first}");
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"assez "), "chiffré au repos");
        let r = replayed(&mut keys);
        assert!(r.records == 2 && !r.torn && !r.legacy && r.valid as u64 == size());
        assert_eq!(r.index.encode(42), ix.encode(42), "rejouer le journal = l'index complet");

        // Écriture interrompue : la fin abîmée est ignorée.
        let good = size();
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&[200, 0, 0, 0, 1, 2, 3]).unwrap();
        let r = replayed(&mut keys);
        assert!(r.torn && r.valid as u64 == good && r.index.len() == ix.len());
        // Un fil neuf (autre lancement) coupe cette fin avant d'ajouter.
        let mut logs = IndexLogs::default();
        put(&mut ix, 22, "après la coupure");
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        let r = replayed(&mut keys);
        assert!(!r.torn && r.index.encode(42) == ix.encode(42));

        // Fermeture : un seul enregistrement.
        logs.append(&dir, &mut keys, 42, Delta::default());
        put(&mut ix, 23, "dernier");
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        logs.finish(&dir, &mut keys, 42);
        let r = replayed(&mut keys);
        assert!(r.records == 1 && r.index.encode(42) == ix.encode(42));

        // Ancien format (un seul bloc chiffré) : relu, puis remplacé au premier ajout.
        let key = keys.get(&dir).unwrap();
        std::fs::write(&path, crypt::seal(key, 42, ix.encode(42)).unwrap()).unwrap();
        let r = replayed(&mut keys);
        assert!(r.legacy && r.index.len() == ix.len());
        let mut logs = IndexLogs::default();
        put(&mut ix, 24, "après la migration");
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        let r = replayed(&mut keys);
        assert!(!r.legacy && !r.torn && r.index.encode(42) == ix.encode(42));
        // Chargé par le fil comme l'interface le demande.
        assert!(matches!(load(&root, Kind::Index, 42), Ok(Loaded::Index(Some(back))) if back.len() == ix.len()));
        assert_eq!(logs.logs[&42].valid as u64, size(), "octets valides pris sur ce qui vient d'être écrit");
        // Fichier absent : rien.
        assert!(matches!(load(&root, Kind::Index, 43), Ok(Loaded::Index(None))));
        // Fichier d'un autre compte (copié sous un autre nom) : aucun message n'en sort.
        std::fs::copy(&path, user_file(&dir, 44)).unwrap();
        assert!(matches!(load(&root, Kind::Index, 44), Ok(Loaded::Index(i)) if i.as_ref().is_none_or(|b| b.is_empty())));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Le fil se sert de sa clé déchiffrée : plus de DPAPI ni de relecture du
    /// fichier de clé à chaque écriture, mais une clé perdue n'est pas gardée.
    #[test]
    fn the_thread_keeps_the_key_and_drops_it_with_its_file() {
        let root = temp_root("cle-gardee");
        let dir = Kind::Index.dir(&root);
        let mut keys = Keys::default();
        assert!(keys.get(&dir).is_some());
        let sealed_key = std::fs::read(dir.join(super::super::KEY_FILE)).unwrap();
        // Le fichier de clé retiré (et remplacé par un autre) : la clé gardée n'est pas réutilisée.
        std::fs::remove_file(dir.join(super::super::KEY_FILE)).unwrap();
        assert!(keys.get(&dir).is_some());
        assert_ne!(std::fs::read(dir.join(super::super::KEY_FILE)).unwrap(), sealed_key);
        // Un enregistrement scellé avec la clé gardée, et le fichier d'un compte.
        let sealed = crypt::seal(keys.get(&dir).unwrap(), 42, b"avant".to_vec()).unwrap();
        let account = user_file(&dir, 42);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&account, b"fichier du compte").unwrap();
        // Une clé gardée sert sans relire le fichier : illisible (abîmé, puis
        // tenu par un autre programme), elle sert encore. Sans cache, la clé
        // serait refaite et les fichiers des comptes effacés.
        let key_path = dir.join(super::super::KEY_FILE);
        std::fs::write(&key_path, b"octets quelconques").unwrap();
        for held in [false, true] {
            let _hold = held.then(|| {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().read(true).share_mode(0).open(&key_path).unwrap()
            });
            let key = keys.get(&dir).expect("la clé gardée sert encore");
            assert_eq!(crypt::open(key, 42, &sealed).as_deref(), Some(&b"avant"[..]), "même clé qu'avant (tenu : {held})");
            assert!(account.exists(), "le fichier du compte n'est pas effacé (tenu : {held})");
        }
        assert_eq!(std::fs::read(&key_path).unwrap(), b"octets quelconques", "le fichier de clé n'est pas remplacé");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Rejoue le fichier d'index du compte 42.
    fn replayed_file(keys: &mut Keys, dir: &Path) -> IndexRead {
        let raw = std::fs::read(user_file(dir, 42)).unwrap();
        replay(keys.get(dir).unwrap(), 42, &raw).expect("relu")
    }

    /// Un fichier tenu ou une écriture refusée : la différence attend (les
    /// plus anciennes fusionnées au-delà de la limite, jamais jetées), puis
    /// tout est ajouté une fois le fichier rendu.
    #[test]
    fn a_held_journal_keeps_its_differences_and_gets_them_once_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root("journal-tenu");
        let dir = Kind::Index.dir(&root);
        let path = user_file(&dir, 42);
        let (mut keys, mut logs) = (Keys::default(), IndexLogs::default());
        let mut ix = LocalIndex::default();
        for id in 1..=3 {
            put(&mut ix, id, &format!("message {id}"));
        }
        assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()), "premier fichier : rien à redonner");
        let before = std::fs::metadata(&path).unwrap().len();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        for id in 4..=5 {
            put(&mut ix, id, &format!("message {id}"));
            ix.remove(id - 3);
            assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()));
        }
        assert_eq!(logs.backlog[&42].len(), 2, "en attente");
        assert_eq!(std::fs::metadata(&path).unwrap().len(), before, "rien n'est écrit tant qu'il est tenu");
        drop(held);
        put(&mut ix, 6, "message 6");
        assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()));
        assert!(!logs.backlog.contains_key(&42));
        assert_eq!(replayed_file(&mut keys, &dir).index.encode(42), ix.encode(42), "tout est ajouté, rien de perdu");
        // Plus de différences en attente que la limite : fusionnées, pas jetées.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        for id in 10..(10 + MAX_BACKLOG as u64 + 5) {
            put(&mut ix, id, &format!("message {id}"));
            ix.remove(id - 5);
            logs.append(&dir, &mut keys, 42, ix.take_delta());
        }
        assert_eq!(logs.backlog[&42].len(), MAX_BACKLOG);
        drop(held);
        assert!(!logs.append(&dir, &mut keys, 42, Delta::default()));
        assert_eq!(replayed_file(&mut keys, &dir).index.encode(42), ix.encode(42), "les suppressions fusionnées ne reviennent pas");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Journal reparti de zéro (fichier effacé de l'extérieur, clé recréée) :
    /// le fil le dit, pour que l'interface redonne tout.
    #[test]
    fn a_journal_that_starts_over_is_reported() {
        let root = temp_root("journal-neuf");
        let dir = Kind::Index.dir(&root);
        let (mut keys, mut logs) = (Keys::default(), IndexLogs::default());
        let mut ix = LocalIndex::default();
        put(&mut ix, 1, "premier");
        assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()));
        put(&mut ix, 2, "deuxième");
        assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()), "ajout normal");
        // Fichier effacé de l'extérieur.
        std::fs::remove_file(user_file(&dir, 42)).unwrap();
        put(&mut ix, 3, "troisième");
        assert!(logs.append(&dir, &mut keys, 42, ix.take_delta()), "fichier disparu : à refaire en entier");
        assert_eq!(replayed_file(&mut keys, &dir).index.len(), 1, "seule la dernière différence y est");
        // Clé recréée : l'ancien contenu ne s'ouvre plus.
        put(&mut ix, 4, "quatrième");
        assert!(!logs.append(&dir, &mut keys, 42, ix.take_delta()));
        std::fs::remove_file(dir.join(super::super::KEY_FILE)).unwrap();
        put(&mut ix, 5, "cinquième");
        assert!(logs.append(&dir, &mut keys, 42, ix.take_delta()), "clé recréée : à refaire en entier");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Ce que la lecture du fichier a appris sert au premier ajout ; un
    /// fichier qui a changé depuis est relu.
    #[test]
    fn the_first_append_reuses_what_the_load_learned() {
        let root = temp_root("journal-relu");
        let dir = Kind::Index.dir(&root);
        let path = user_file(&dir, 42);
        let (mut keys, mut logs) = (Keys::default(), IndexLogs::default());
        let mut ix = LocalIndex::default();
        for id in 1..=3 {
            put(&mut ix, id, &format!("message {id}"));
        }
        logs.append(&dir, &mut keys, 42, ix.take_delta());
        let size = std::fs::metadata(&path).unwrap().len() as usize;
        let mut next = IndexLogs::default();
        assert!(matches!(load_with_log(&root, Kind::Index, 42, &mut next), Ok(Loaded::Index(Some(back))) if back.len() == 3));
        assert!(next.logs[&42].valid == size && next.logs[&42].records == 1, "octets valides et enregistrements retenus");
        put(&mut ix, 4, "message 4");
        assert!(!next.append(&dir, &mut keys, 42, ix.take_delta()));
        assert_eq!(next.logs[&42].records, 2);
        assert_eq!(replayed_file(&mut keys, &dir).index.encode(42), ix.encode(42));
        // Fichier changé de l'extérieur depuis : relu, jamais écrasé à l'aveugle.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&[9, 0, 0, 0, 1]).unwrap();
        put(&mut ix, 5, "message 5");
        assert!(!next.append(&dir, &mut keys, 42, ix.take_delta()));
        let r = replayed_file(&mut keys, &dir);
        assert!(!r.torn && r.index.encode(42) == ix.encode(42));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_a_folder_nothing_runs() {
        let mut vault = Vault::default();
        assert!(!vault.attached() && vault.files().is_none() && !vault.running());
    }
}
