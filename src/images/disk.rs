//! Cache disque des images téléchargées (fichiers d'origine, compressés).
//!
//! Politique d'éviction : un fichier plus vieux que `max_age` (date de
//! dernière utilisation) est supprimé ; au-delà de `max_bytes`, les fichiers
//! utilisés le moins récemment sont supprimés en premier, jusqu'à redescendre
//! à 90 % du plafond (un seul tri pour de nombreuses écritures). Toutes les
//! méthodes font des E/S bloquantes : elles ne sont appelées que depuis les
//! fils de travail (`spawn_blocking`), jamais depuis l'interface.
//!
//! L'ouverture ne parcourt pas le dossier : [`Disk::scan`] le fait ensuite,
//! pendant que les images sont déjà lues et écrites (une lecture va
//! directement au fichier ; l'index ne sert qu'aux plafonds).
//!
//! Chaque fichier porte un nom dérivé d'une empreinte de la clé (jamais la
//! clé elle-même) et commence par cette clé : une collision d'empreintes ou
//! un fichier abîmé se lit comme une absence. La clé est l'adresse sans la
//! signature d'une pièce jointe ([`crate::net::cdn::cache_key`]) : ni `ex`,
//! ni `is`, ni `hm` n'est écrit sur le disque.
//!
//! Deux parties ([`Layout`]) : `commun/` pour ce qui n'a rien de personnel
//! (emojis, autocollants, badges, décorations), 64 Mo ; `<compte>/` pour le
//! reste (pièces jointes, avatars, bannières, icônes), 256 Mo par compte.
//! Le dossier d'un compte disparaît avec lui (déconnexion, compte retiré).

use crate::state::model::ImageRef;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, SystemTime},
};

/// Début de chaque fichier du cache.
/// Format 2 : l'en-tête garde la longueur et l'empreinte du contenu (un
/// fichier tronqué se lit comme absent). Les fichiers de l'ancien format
/// (`FCI1`) sont oubliés : retéléchargés une fois.
const MAGIC: &[u8; 4] = b"FCI2";
/// Date d'utilisation d'un fichier posée seulement au-delà de ce délai.
const TOUCH_AFTER: Duration = Duration::from_secs(24 * 3600);
const EXT: &str = "img";
const TMP_EXT: &str = "tmp";
/// Nouveaux essais d'un renommage refusé parce qu'un autre programme
/// (antivirus, indexeur) tient le fichier ouvert.
const RENAME_TRIES: u32 = 5;

#[derive(Clone, Debug)]
pub struct DiskConfig {
    pub dir: PathBuf,
    pub max_bytes: u64,
    pub max_age: Duration,
}

impl DiskConfig {
    /// Plafonds par défaut : 256 Mo, 30 jours sans utilisation.
    pub fn new(dir: PathBuf) -> Self {
        DiskConfig { dir, max_bytes: 256 << 20, max_age: Duration::from_secs(30 * 24 * 3600) }
    }
}

/// Plafond de la partie commune.
const COMMON_BYTES: u64 = 64 << 20;
/// Nom du dossier de la partie commune (les comptes portent leur identifiant).
pub const COMMON_DIR: &str = "commun";

/// Cette image n'a rien de personnel : elle va dans la partie commune.
pub fn is_common(image: &ImageRef) -> bool {
    matches!(
        image,
        ImageRef::Twemoji(_)
            | ImageRef::CustomEmoji { .. }
            | ImageRef::Sticker { .. }
            | ImageRef::LottieSticker { .. }
            | ImageRef::BadgeIcon { .. }
            | ImageRef::BadgeArt { .. }
            | ImageRef::TagBadge { .. }
            | ImageRef::Decoration { .. }
            | ImageRef::Nameplate { .. }
    )
}

/// Dossier d'un compte sous la racine du cache.
pub fn account_dir(root: &Path, user: u64) -> PathBuf {
    root.join(user.to_string())
}

/// Les deux parties du cache : la commune (ouverte tout de suite) et celle
/// du compte ouvert (rouverte à chaque changement de compte ; avant la
/// connexion, il n'y en a pas : les images personnelles ne passent pas par
/// le disque).
pub struct Layout {
    cfg: DiskConfig,
    common: Option<Arc<Disk>>,
    account: Option<(u64, Arc<Disk>)>,
}

impl Layout {
    /// Ouvre la partie commune (E/S bloquantes). L'ancien dossier à plat ne
    /// se supprime pas ici (il peut compter des milliers de fichiers) :
    /// l'appelant lance [`remove_flat_files`] en tâche de fond.
    pub fn open(cfg: DiskConfig) -> Layout {
        let common = Disk::open(DiskConfig { dir: cfg.dir.join(COMMON_DIR), max_bytes: COMMON_BYTES.min(cfg.max_bytes), max_age: cfg.max_age }).ok().map(Arc::new);
        Layout { cfg, common, account: None }
    }

    pub fn root(&self) -> &Path {
        &self.cfg.dir
    }

    pub fn common(&self) -> Option<&Arc<Disk>> {
        self.common.as_ref()
    }

    /// Compte dont la partie est ouverte.
    pub fn account(&self) -> Option<u64> {
        self.account.as_ref().map(|(u, _)| *u)
    }

    /// Ouvre la partie de `user` (aucune pour `None`). Rend le cache
    /// nouvellement ouvert, que l'appelant parcourt ([`Disk::scan`]) hors du
    /// fil des demandes ; `None` : rien de neuf (même compte, ou fermeture).
    pub fn set_account(&mut self, user: Option<u64>) -> Option<Arc<Disk>> {
        if self.account() == user {
            return None;
        }
        self.account = user.and_then(|u| Disk::open(DiskConfig { dir: account_dir(&self.cfg.dir, u), ..self.cfg.clone() }).ok().map(|d| (u, Arc::new(d))));
        self.account.as_ref().map(|(_, d)| d.clone())
    }

    /// Partie où va `image` ; `None` : image personnelle sans compte ouvert.
    pub fn disk_for(&self, image: &ImageRef) -> Option<Arc<Disk>> {
        if is_common(image) { self.common.clone() } else { self.account.as_ref().map(|(_, d)| d.clone()) }
    }

    /// Comptes à garder : `users` et le compte ouvert (jamais supprimé sous ses pieds).
    pub fn keep(&self, users: &[u64]) -> Vec<u64> {
        let mut keep = users.to_vec();
        keep.extend(self.account());
        keep
    }

    /// Ferme la partie de `user` si c'est la partie ouverte : son dossier va
    /// être supprimé, plus aucune écriture n'y est prévue.
    pub fn close_account(&mut self, user: u64) {
        if self.account() == Some(user) {
            self.account = None;
        }
    }
}

/// Supprime les fichiers du cache posés à plat sous `root` (ancienne
/// disposition, plus lue : il se reconstruit) ; les dossiers (parties) ne
/// sont pas touchés, ni rien qui ne soit un fichier du cache. L'absence du
/// dossier n'est pas une erreur. E/S bloquantes, potentiellement longues.
pub(super) fn remove_flat_files(root: &Path) {
    let Ok(dir) = fs::read_dir(root) else { return };
    for entry in dir.flatten() {
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str());
        if entry.metadata().is_ok_and(|m| m.is_file()) && (ext == Some(EXT) || ext == Some(TMP_EXT)) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Supprime les dossiers des comptes absents de `users` (E/S bloquantes).
/// La partie commune et tout dossier qui n'est pas un identifiant restent ;
/// les restes d'un effacement interrompu (`<id>.efface-<n>`) sont supprimés.
pub fn keep_only(root: &Path, users: &[u64]) {
    let Ok(dir) = fs::read_dir(root) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let (id, leftover) = match name.split_once(LEFTOVER) {
            Some((id, _)) => (id, true),
            None => (name, false),
        };
        let Ok(user) = id.parse::<u64>() else { continue };
        if !(leftover || !users.contains(&user)) || !entry.metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        // Un compte retiré est écarté avant d'être supprimé : rouvert entre-temps,
        // il repart d'un dossier neuf (les restes sont supprimés tels quels).
        match if leftover { None } else { detach(root, user) } {
            Some(aside) => remove_detached(&aside),
            None => remove_detached(&entry.path()),
        }
    }
}

/// Séparateur du nom d'un dossier en cours d'effacement.
const LEFTOVER: &str = ".efface-";

/// Écarte le dossier de `user` en le renommant (instantané, sans parcours) :
/// une réouverture du même compte recrée un dossier neuf, sans attendre la
/// suppression. Rend le dossier à supprimer en tâche de fond
/// ([`remove_detached`]) ; `None` : le compte n'a pas de dossier. Le nom écarté
/// porte l'identifiant du processus : le reste d'un lancement interrompu en
/// pleine suppression ne bloque pas le renommage. Si le renommage est refusé
/// (fichier tenu par un antivirus ou une tâche en vol), rien n'est supprimé
/// ici : le dossier du compte lui-même est rendu et l'appelant le supprime en
/// tâche de fond, comme avant le renommage (dans ce seul cas rare, une
/// réouverture immédiate du compte peut croiser la suppression).
pub fn detach(root: &Path, user: u64) -> Option<PathBuf> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let from = account_dir(root, user);
    if !from.exists() {
        return None;
    }
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let to = root.join(format!("{user}{LEFTOVER}{}-{n}", std::process::id()));
    if fs::rename(&from, &to).is_ok() {
        return Some(to);
    }
    Some(from)
}

/// Supprime un dossier écarté par [`detach`] (E/S bloquantes).
pub fn remove_detached(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

struct Entry {
    used: SystemTime,
    size: u64,
}

pub struct Disk {
    cfg: DiskConfig,
    index: Mutex<Index>,
}

#[derive(Default)]
struct Index {
    files: HashMap<String, Entry>,
    total: u64,
}

/// Empreinte de 128 bits (deux FNV-1a 64 bits) de la clé, en hexadécimal.
/// Stable d'une version à l'autre (contrairement au hachage de `std`).
pub fn file_name(key: &str) -> String {
    let fnv = |seed: u64| key.bytes().fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3));
    format!("{:016x}{:016x}.{EXT}", fnv(0xCBF2_9CE4_8422_2325), fnv(0x6C62_272E_07BB_0142))
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Renomme `from` en `to`. Refusé parce que l'un des deux est ouvert
/// ailleurs (Windows : partage ou accès refusé), réessaie au plus
/// [`RENAME_TRIES`] fois en appelant `wait(essai)` entre deux.
fn rename_retrying(from: &Path, to: &Path, mut wait: impl FnMut(u32)) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if attempt < RENAME_TRIES && held_elsewhere(&e) => {
                attempt += 1;
                wait(attempt);
            }
            other => return other,
        }
    }
}

/// Fichier tenu ouvert par un autre programme (erreurs Windows 5, 32 et 33).
fn held_elsewhere(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

impl Disk {
    /// Ouvre (crée au besoin) le dossier, sans le parcourir : appeler
    /// [`Disk::scan`] ensuite, hors du chemin des premières images.
    pub fn open(cfg: DiskConfig) -> std::io::Result<Disk> {
        fs::create_dir_all(&cfg.dir)?;
        Ok(Disk { cfg, index: Mutex::new(Index::default()) })
    }

    /// Parcourt le dossier : supprime les fichiers temporaires abandonnés et
    /// les fichiers périmés, ajoute les autres à l'index (ce qui a été écrit
    /// entre-temps est gardé tel quel), puis ramène le total sous le plafond.
    pub fn scan(&self) {
        let Ok(dir) = fs::read_dir(&self.cfg.dir) else { return };
        let now = SystemTime::now();
        // Les fichiers temporaires de ce processus sont peut-être en cours d'écriture.
        let mine = format!(".{}.", std::process::id());
        let mut found = Vec::new();
        for entry in dir.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str());
            let used = meta.modified().unwrap_or(now);
            let expired = now.duration_since(used).is_ok_and(|age| age > self.cfg.max_age);
            if (ext == Some(TMP_EXT) && !name.contains(&mine)) || (ext == Some(EXT) && expired) {
                let _ = fs::remove_file(&path);
                continue;
            }
            if ext == Some(EXT) {
                found.push((name, Entry { used, size: meta.len() }));
            }
        }
        {
            let mut idx = self.index();
            for (name, e) in found {
                if !idx.files.contains_key(&name) {
                    idx.total += e.size;
                    idx.files.insert(name, e);
                }
            }
        }
        self.shrink();
    }

    fn index(&self) -> MutexGuard<'_, Index> {
        // Rien ne panique sous ce verrou ; et même alors, l'index resterait utilisable.
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.cfg.dir.join(name)
    }

    /// Octets occupés par le cache (fichiers connus de l'index).
    pub fn total(&self) -> u64 {
        self.index().total
    }

    /// Contenu enregistré pour la clé `key`, s'il est intact et pas périmé.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let name = file_name(key);
        let path = self.path(&name);
        // Ouvert en lecture seule : un descripteur ouvert en écriture peut être
        // traité par un antivirus comme une modification possible. Il n'est
        // rouvert en écriture que pour poser la date, une fois par jour.
        let mut f = fs::File::open(&path).ok()?;
        let modified = f.metadata().and_then(|m| m.modified()).ok();
        let mut data = Vec::new();
        let read = f.read_to_end(&mut data);
        let now = SystemTime::now();
        let age = modified.map(|t| now.duration_since(t).unwrap_or_default());
        let fresh = age.is_some_and(|age| age <= self.cfg.max_age);
        let body = (read.is_ok() && fresh).then(|| body_range(&data, key)).flatten();
        let Some(body) = body else {
            drop(f);
            self.remove(&name);
            return None;
        };
        // La date du fichier sert de date de dernière utilisation, à la journée
        // près : la poser à chaque lecture coûtait une écriture de métadonnées
        // par image relue. L'index, lui, garde l'instant exact.
        drop(f);
        if age.is_some_and(|a| a > TOUCH_AFTER)
            && let Ok(w) = fs::File::options().write(true).open(&path)
        {
            let _ = w.set_modified(now);
        }
        if let Some(e) = self.index().files.get_mut(&name) {
            e.used = now;
        }
        data.drain(..body.start);
        Some(data)
    }

    /// Enregistre `data` pour la clé `key` (écriture dans un fichier temporaire
    /// puis renommage : un fichier n'est jamais lu à moitié écrit).
    pub fn put(&self, key: &str, data: &[u8]) {
        let head = MAGIC.len() + 4 + key.len() + 16;
        let size = (head + data.len()) as u64;
        if size > self.cfg.max_bytes || u32::try_from(key.len()).is_err() {
            return;
        }
        let name = file_name(key);
        let tmp = self.path(&format!("{name}.{}.{}.{TMP_EXT}", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
        let written = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            // Pas de `sync_all` : il vidait le tampon du disque à chaque image. Un
            // fichier que la coupure de courant laisserait tronqué se lit comme
            // absent grâce à la longueur et à l'empreinte de l'en-tête.
            let mut header = Vec::with_capacity(head);
            header.extend_from_slice(MAGIC);
            header.extend_from_slice(&(key.len() as u32).to_le_bytes());
            header.extend_from_slice(key.as_bytes());
            header.extend_from_slice(&(data.len() as u64).to_le_bytes());
            header.extend_from_slice(&fingerprint(data).to_le_bytes());
            f.write_all(&header)?;
            f.write_all(data)?;
            drop(f);
            rename_retrying(&tmp, &self.path(&name), |n| std::thread::sleep(Duration::from_millis(10 * u64::from(n))))
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
            return;
        }
        {
            let mut idx = self.index();
            if let Some(old) = idx.files.insert(name, Entry { used: SystemTime::now(), size }) {
                idx.total -= old.size.min(idx.total);
            }
            idx.total += size;
        }
        self.shrink();
    }

    /// Oublie le fichier de la clé `key` (image abîmée).
    pub fn forget(&self, key: &str) {
        self.remove(&file_name(key));
    }

    fn remove(&self, name: &str) {
        let _ = fs::remove_file(self.path(name));
        let mut idx = self.index();
        if let Some(old) = idx.files.remove(name) {
            idx.total -= old.size.min(idx.total);
        }
    }

    /// Au-delà du plafond, supprime les fichiers utilisés le moins récemment
    /// jusqu'à redescendre à 90 % du plafond.
    fn shrink(&self) {
        let mut idx = self.index();
        if idx.total <= self.cfg.max_bytes {
            return;
        }
        let target = self.cfg.max_bytes / 10 * 9;
        let mut order: Vec<(SystemTime, String)> = idx.files.iter().map(|(n, e)| (e.used, n.clone())).collect();
        order.sort();
        for (_, name) in order {
            if idx.total <= target {
                break;
            }
            let _ = fs::remove_file(self.cfg.dir.join(&name));
            if let Some(old) = idx.files.remove(&name) {
                idx.total -= old.size.min(idx.total);
            }
        }
    }

    pub fn dir(&self) -> &Path {
        &self.cfg.dir
    }
}

/// Empreinte de 64 bits du contenu (mélange par mots de huit octets, pour
/// rester rapide sur des fichiers de plusieurs Mo) : une troncature ou un
/// octet abîmé change l'empreinte.
fn fingerprint(data: &[u8]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ data.len() as u64;
    let (words, rest) = data.as_chunks::<8>();
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 29;
    }
    for &b in rest {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h ^ (h >> 32)
}

/// Place du contenu dans un fichier du cache s'il est bien celui de `key` et
/// entier (longueur et empreinte de l'en-tête vérifiées) ; sinon `None`.
fn body_range(data: &[u8], key: &str) -> Option<std::ops::Range<usize>> {
    let rest = data.strip_prefix(MAGIC)?;
    let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let stored = rest.get(4..4usize.checked_add(len)?)?;
    if stored != key.as_bytes() {
        return None;
    }
    let tail = rest.get(4 + len..)?;
    let body_len = usize::try_from(u64::from_le_bytes(tail.get(..8)?.try_into().ok()?)).ok()?;
    let print = u64::from_le_bytes(tail.get(8..16)?.try_into().ok()?);
    let body = tail.get(16..)?;
    let start = data.len() - body.len();
    (body.len() == body_len && fingerprint(body) == print).then_some(start..data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ferrocord-disk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn file_names_are_hashes_not_urls() {
        let a = file_name("https://cdn.discordapp.com/avatars/1/x.webp?size=64");
        assert_eq!(a.len(), 32 + 1 + EXT.len());
        assert!(a.trim_end_matches(".img").bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, file_name("https://cdn.discordapp.com/avatars/1/x.webp?size=128"));
        assert_eq!(a, file_name("https://cdn.discordapp.com/avatars/1/x.webp?size=64"), "stable");
        // Valeur figée : un changement viderait le cache de tous les utilisateurs.
        assert_eq!(file_name(""), "cbf29ce4842223256c62272e07bb0142.img");
    }

    #[test]
    fn put_get_and_reopen() {
        let d = dir("roundtrip");
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None);
        disk.put("u1", b"abc");
        assert_eq!(disk.get("u1").as_deref(), Some(&b"abc"[..]));
        drop(disk);
        // Réouverture : le dossier n'est pas encore parcouru, la lecture fonctionne déjà.
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.total(), 0);
        assert_eq!(disk.get("u1").as_deref(), Some(&b"abc"[..]));
        // Écrit pendant le parcours : gardé, et compté une seule fois.
        disk.put("u2", b"de");
        let after_put = disk.total();
        disk.scan();
        assert!(disk.total() > after_put);
        disk.scan();
        let twice = disk.total();
        disk.scan();
        assert_eq!(disk.total(), twice, "parcours répétés : rien de compté deux fois");
        assert_eq!(disk.get("u2").as_deref(), Some(&b"de"[..]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_or_foreign_files_are_misses() {
        let d = dir("corrupt");
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        disk.put("u1", b"abc");
        let path = d.join(file_name("u1"));
        fs::write(&path, b"FCI").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None);
        assert!(!path.exists(), "fichier abîmé supprimé");
        // Collision simulée : le fichier d'une autre adresse sous ce nom.
        disk.put("u2", b"xyz");
        fs::copy(d.join(file_name("u2")), &path).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None);
        // Longueur d'adresse absurde.
        let mut bad = MAGIC.to_vec();
        bad.extend_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&path, bad).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None);
        let _ = fs::remove_dir_all(&d);
    }

    /// Un fichier tronqué après l'en-tête (coupure pendant l'écriture, sans
    /// `sync_all`), un octet abîmé et un fichier de l'ancien format se lisent
    /// comme absents, et sont supprimés.
    #[test]
    fn truncated_damaged_or_legacy_files_are_misses() {
        let d = dir("truncated");
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        let blob: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
        let path = d.join(file_name("u1"));
        disk.put("u1", &blob);
        assert_eq!(disk.get("u1").as_deref(), Some(&blob[..]));
        let whole = fs::read(&path).unwrap_or_else(|e| panic!("{e}"));
        // Tronqué : quelques octets de moins, puis juste l'en-tête.
        fs::write(&path, &whole[..whole.len() - 3]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None, "tronqué");
        assert!(!path.exists(), "supprimé");
        let head = MAGIC.len() + 4 + "u1".len() + 16;
        fs::write(&path, &whole[..head]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None, "en-tête seul");
        // Même longueur, un octet changé : l'empreinte ne correspond plus.
        let mut bad = whole.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        fs::write(&path, &bad).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None, "octet abîmé");
        // Ancien format : oublié.
        let mut old = b"FCI1".to_vec();
        old.extend_from_slice(&2u32.to_le_bytes());
        old.extend_from_slice(b"u1");
        old.extend_from_slice(&blob);
        fs::write(&path, &old).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(disk.get("u1"), None, "FCI1");
        // Fichier vide (créé puis coupé) : absent aussi.
        disk.put("vide", b"");
        assert_eq!(disk.get("vide").as_deref(), Some(&b""[..]));
        let _ = fs::remove_dir_all(&d);
    }

    /// La relecture ne réécrit la date du fichier que s'il a plus d'un jour :
    /// pas d'écriture de métadonnées par image relue.
    #[test]
    fn reading_touches_the_date_only_once_a_day() {
        let d = dir("touch");
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        let path = d.join(file_name("u1"));
        disk.put("u1", b"abc");
        let set = |ago: Duration| {
            let f = fs::File::options().write(true).open(&path).unwrap_or_else(|e| panic!("{e}"));
            f.set_modified(SystemTime::now() - ago).unwrap_or_else(|e| panic!("{e}"));
        };
        let age = || SystemTime::now().duration_since(fs::metadata(&path).and_then(|m| m.modified()).unwrap_or_else(|e| panic!("{e}"))).unwrap_or_default();
        set(Duration::from_secs(3600));
        assert!(disk.get("u1").is_some());
        assert!(age() > Duration::from_secs(3000), "date d'il y a une heure : inchangée");
        set(Duration::from_secs(3 * 24 * 3600));
        assert!(disk.get("u1").is_some());
        assert!(age() < Duration::from_secs(60), "date d'il y a trois jours : remise à maintenant");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn cap_evicts_least_recently_used() {
        let d = dir("cap");
        let cfg = DiskConfig { dir: d.clone(), max_bytes: 10_000, max_age: Duration::from_secs(3600) };
        let disk = Disk::open(cfg.clone()).unwrap_or_else(|e| panic!("{e}"));
        let blob = vec![7u8; 1000];
        let base = SystemTime::now() - Duration::from_secs(600);
        for i in 0..30 {
            disk.put(&format!("u{i}"), &blob);
            // Dates de fichiers distinctes même sur un système de fichiers peu précis.
            if let Ok(f) = fs::File::options().write(true).open(d.join(file_name(&format!("u{i}")))) {
                let _ = f.set_modified(base + Duration::from_secs(i));
            }
            if let Ok(mut idx) = disk.index.lock()
                && let Some(e) = idx.files.get_mut(&file_name(&format!("u{i}")))
            {
                e.used = base + Duration::from_secs(i);
            }
            assert!(disk.total() <= cfg.max_bytes);
        }
        let on_disk: u64 = fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        assert!(on_disk <= cfg.max_bytes, "{on_disk}");
        assert_eq!(disk.get("u0"), None, "la plus ancienne est partie");
        assert!(disk.get("u29").is_some(), "la plus récente reste");
        // Un fichier plus gros que le plafond n'est pas enregistré.
        disk.put("énorme", &vec![0u8; 20_000]);
        assert_eq!(disk.get("énorme"), None);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn open_removes_temporary_and_expired_files() {
        let d = dir("expire");
        fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
        let cfg = DiskConfig { dir: d.clone(), max_bytes: 1 << 20, max_age: Duration::from_secs(3600) };
        {
            let disk = Disk::open(cfg.clone()).unwrap_or_else(|e| panic!("{e}"));
            disk.put("vieux", b"1");
            disk.put("neuf", b"2");
        }
        let old = d.join(file_name("vieux"));
        if let Ok(f) = fs::File::options().write(true).open(&old) {
            f.set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap_or_else(|e| panic!("{e}"));
        }
        fs::write(d.join("abandon.1.2.tmp"), b"x").unwrap_or_else(|e| panic!("{e}"));
        let disk = Disk::open(cfg).unwrap_or_else(|e| panic!("{e}"));
        assert!(old.exists(), "rien n'est parcouru à l'ouverture");
        disk.scan();
        assert!(!old.exists());
        assert!(!d.join("abandon.1.2.tmp").exists());
        assert_eq!(disk.get("neuf").as_deref(), Some(&b"2"[..]));
        let _ = fs::remove_dir_all(&d);
    }

    /// Fichier temporaire tenu ouvert sans partage (comme le ferait un
    /// antivirus) : le renommage est réessayé, puis réussit dès qu'il est relâché.
    #[cfg(windows)]
    #[test]
    fn rename_waits_for_a_file_held_elsewhere() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dir("rename");
        fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
        let (from, to) = (d.join("a.tmp"), d.join("a.img"));
        fs::write(&from, b"x").unwrap_or_else(|e| panic!("{e}"));
        let hold = || fs::File::options().read(true).share_mode(0).open(&from).unwrap_or_else(|e| panic!("{e}"));
        // Relâché au deuxième essai : réussi.
        let mut held = Some(hold());
        let mut waits = Vec::new();
        rename_retrying(&from, &to, |n| {
            waits.push(n);
            if n == 2 {
                held = None;
            }
        })
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(waits, vec![1, 2]);
        assert!(to.exists() && !from.exists());
        // Jamais relâché : abandon après un nombre borné d'essais.
        fs::write(&from, b"y").unwrap_or_else(|e| panic!("{e}"));
        let _held = hold();
        let mut n = 0;
        assert!(rename_retrying(&from, &to, |_| n += 1).is_err());
        assert_eq!(n, RENAME_TRIES);
        drop(_held);
        let _ = fs::remove_dir_all(&d);
    }

    /// La tête d'un fichier garde la clé, jamais la signature de l'adresse.
    #[test]
    fn file_head_holds_the_key_without_signature() {
        let d = dir("head");
        let disk = Disk::open(DiskConfig::new(d.clone())).unwrap_or_else(|e| panic!("{e}"));
        let signed = "https://cdn.discordapp.com/attachments/1/2/a.png?ex=0a&is=0b&hm=0c&width=64&height=64";
        let renewed = "https://cdn.discordapp.com/attachments/1/2/a.png?ex=ff&is=ee&hm=dd&width=64&height=64";
        let key = crate::net::cdn::cache_key(signed);
        disk.put(&key, b"abc");
        // Une signature renouvelée retrouve le fichier : aucun nouveau téléchargement.
        assert_eq!(disk.get(&crate::net::cdn::cache_key(renewed)).as_deref(), Some(&b"abc"[..]));
        let raw = fs::read(d.join(file_name(&key))).unwrap_or_else(|e| panic!("{e}"));
        let text = String::from_utf8_lossy(&raw);
        assert!(text.contains("width=64") && !text.contains("hm=") && !text.contains("ex=") && !text.contains("is="), "{text}");
        let _ = fs::remove_dir_all(&d);
    }

    fn files(d: &Path) -> usize {
        fs::read_dir(d).map_or(0, |r| r.flatten().filter(|e| e.path().extension().is_some_and(|x| x == EXT)).count())
    }

    /// Un emoji va dans la partie commune, une pièce jointe dans celle du compte ;
    /// sans compte ouvert, le personnel ne passe pas par le disque.
    #[test]
    fn layout_routes_common_and_personal_images() {
        let root = dir("layout");
        let emoji = ImageRef::CustomEmoji { id: 5 };
        let media = ImageRef::Media { owner: 1, slot: 0, rev: 7 };
        let mut layout = Layout::open(DiskConfig::new(root.clone()));
        assert!(layout.disk_for(&media).is_none(), "avant la connexion : commun seul");
        layout.disk_for(&emoji).unwrap_or_else(|| panic!("commun")).put("e", b"1");
        assert!(layout.set_account(Some(42)).is_some());
        assert!(layout.set_account(Some(42)).is_none(), "même compte : rien de rouvert");
        layout.disk_for(&media).unwrap_or_else(|| panic!("compte")).put("m", b"2");
        assert_eq!(files(&root.join(COMMON_DIR)), 1);
        assert_eq!(files(&root.join("42")), 1);
        assert_eq!(layout.disk_for(&emoji).and_then(|d| d.get("m")), None, "les parties ne se mélangent pas");
        // Changement de compte : l'autre partie, la commune reste.
        layout.set_account(Some(43));
        assert_eq!(layout.disk_for(&media).and_then(|d| d.get("m")), None);
        assert_eq!(layout.disk_for(&emoji).and_then(|d| d.get("e")).as_deref(), Some(&b"1"[..]));
        layout.set_account(None);
        assert!(layout.disk_for(&media).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    /// `keep_only` supprime les comptes retirés, jamais la partie commune ni
    /// le compte ouvert ; la déconnexion supprime le dossier du compte.
    #[test]
    fn removed_accounts_lose_their_folder() {
        let root = dir("accounts");
        let mut layout = Layout::open(DiskConfig::new(root.clone()));
        for u in [1u64, 2, 3] {
            layout.set_account(Some(u));
            layout.disk_for(&ImageRef::Media { owner: u, slot: 0, rev: 1 }).unwrap_or_else(|| panic!("compte")).put("m", b"x");
        }
        layout.disk_for(&ImageRef::CustomEmoji { id: 1 }).unwrap_or_else(|| panic!("commun")).put("e", b"x");
        fs::create_dir_all(root.join("divers")).unwrap_or_else(|e| panic!("{e}"));
        // Le compte 3 est ouvert : gardé même absent de la liste.
        keep_only(&root, &layout.keep(&[1]));
        assert!(root.join("1").exists() && !root.join("2").exists() && root.join("3").exists());
        assert!(root.join(COMMON_DIR).exists() && root.join("divers").exists());
        assert_eq!(files(&root.join(COMMON_DIR)), 1);
        // Déconnexion du compte 3 : fermé puis supprimé ; les autres restent.
        layout.close_account(3);
        remove_detached(&detach(&root, 3).unwrap_or_else(|| panic!("dossier présent")));
        assert!(!root.join("3").exists() && root.join("1").exists());
        assert!(layout.disk_for(&ImageRef::Media { owner: 1, slot: 0, rev: 1 }).is_none());
        assert_eq!(files(&root.join(COMMON_DIR)), 1, "la partie commune reste");
        assert!(detach(&root, 99).is_none());
        // Restes non vides d'un lancement précédent (`<id>.efface-0`, et les
        // noms que ce lancement-ci prendrait) : un chemin est rendu quand
        // même, et une fois supprimé le dossier du compte n'existe plus.
        let pid = std::process::id();
        let mut olds = vec![root.join("2.efface-0")];
        olds.extend((0..16).map(|n| root.join(format!("2{LEFTOVER}{pid}-{n}"))));
        for old in &olds {
            fs::create_dir_all(old).unwrap_or_else(|e| panic!("{e}"));
            fs::write(old.join("f"), b"x").unwrap_or_else(|e| panic!("{e}"));
        }
        fs::create_dir_all(root.join("2")).unwrap_or_else(|e| panic!("{e}"));
        remove_detached(&detach(&root, 2).unwrap_or_else(|| panic!("un chemin est rendu")));
        assert!(!root.join("2").exists(), "le dossier du compte n'existe plus");
        keep_only(&root, &layout.keep(&[1]));
        assert!(olds.iter().all(|o| !o.exists()), "restes nettoyés");
        // Écarté puis rouvert : le compte repart d'un dossier neuf, l'écarté
        // (encore là) ne gêne pas et `keep_only` en nettoie les restes.
        let aside = detach(&root, 1).unwrap_or_else(|| panic!("dossier présent"));
        assert!(!root.join("1").exists() && aside.exists());
        assert!(layout.set_account(Some(1)).is_some());
        assert!(root.join("1").exists());
        keep_only(&root, &layout.keep(&[1]));
        assert!(!aside.exists() && root.join("1").exists(), "restes supprimés, compte ouvert gardé");
        let _ = fs::remove_dir_all(&root);
    }

    /// Ancien dossier à plat : ses fichiers sont supprimés une fois, sans
    /// toucher aux parties, et son absence n'est pas une erreur.
    #[test]
    fn legacy_flat_files_are_removed_once() {
        let root = dir("legacy");
        let _ = Layout::open(DiskConfig::new(root.join("absent").join("images")));
        fs::create_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
        fs::write(root.join(file_name("a")), b"x").unwrap_or_else(|e| panic!("{e}"));
        fs::write(root.join("b.img.1.2.tmp"), b"x").unwrap_or_else(|e| panic!("{e}"));
        fs::create_dir_all(root.join("7")).unwrap_or_else(|e| panic!("{e}"));
        fs::write(root.join("7").join(file_name("a")), b"x").unwrap_or_else(|e| panic!("{e}"));
        let layout = Layout::open(DiskConfig::new(root.clone()));
        assert!(files(&root) == 1 && root.join("b.img.1.2.tmp").exists(), "l'ouverture ne supprime rien");
        remove_flat_files(&root);
        assert_eq!(files(&root), 0);
        assert!(!root.join("b.img.1.2.tmp").exists());
        assert_eq!(files(&root.join("7")), 1, "les dossiers de comptes restent");
        drop(layout);
        let _ = Layout::open(DiskConfig::new(root.clone()));
        let _ = fs::remove_dir_all(&root);
    }

    /// Les budgets sont séparés : 64 Mo au plus pour le commun.
    #[test]
    fn common_part_has_its_own_smaller_budget() {
        let root = dir("budget");
        let layout = Layout::open(DiskConfig::new(root.clone()));
        assert_eq!(layout.common().map(|d| d.cfg.max_bytes), Some(COMMON_BYTES));
        let mut layout = layout;
        let account = layout.set_account(Some(1)).map(|d| d.cfg.max_bytes);
        assert_eq!(account, Some(256 << 20));
        let _ = fs::remove_dir_all(&root);
    }

    /// Une erreur qui n'est pas un partage refusé n'est pas réessayée.
    #[test]
    fn rename_does_not_retry_other_errors() {
        let d = dir("rename-absent");
        let mut n = 0;
        assert!(rename_retrying(&d.join("absent"), &d.join("b"), |_| n += 1).is_err());
        assert_eq!(n, 0);
    }
}
