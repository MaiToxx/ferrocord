//! Journal technique du partage d'écran et de la connexion vocale :
//! `%LOCALAPPDATA%\ferrocord\partage.log`.
//!
//! Un partage qui se fige chez ceux qui regardent ne laisse rien à voir du
//! côté de celui qui partage (constaté par l'utilisateur, 0.1.38 : deux
//! correctifs faits sur des suppositions n'ont rien changé). Ce journal dit,
//! avec l'heure, ce que l'encodeur a rendu, ce qui est parti, ce que la
//! connexion a jeté et ce que le serveur a demandé.
//!
//! Une fois par session (au READY), il dit aussi l'état des réglages de
//! non-lus du compte, en nombres seulement.
//!
//! **Rien ne part sur le réseau**, et rien de privé n'entre ici : des
//! nombres (tailles, débits, numéros d'opération) et des noms écrits dans le
//! code. Aucun identifiant, aucun texte reçu de Discord.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Au-delà, le journal est mis de côté (`partage.1.log`, qui remplace
/// l'ancien) à l'ouverture suivante et un journal neuf est commencé : deux
/// générations au plus restent sur le disque, de quoi les lire à temps.
const MAX_BYTES: u64 = 2 << 20;

/// Images clés demandées par le serveur (PLI, FIR) depuis la dernière mesure.
pub static PLI: AtomicU32 = AtomicU32::new(0);
/// Images arrivées à la connexion et jetées (pas de clé, attente d'une image clé).
pub static GAP: AtomicU32 = AtomicU32::new(0);
/// Images parties sur le réseau.
pub static SENT: AtomicU32 = AtomicU32::new(0);

static PATH: OnceLock<PathBuf> = OnceLock::new();
static FILE: Mutex<Option<File>> = Mutex::new(None);

/// Fichier du journal : `%LOCALAPPDATA%\ferrocord\partage.log`.
pub fn default_path() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    return None;
    #[cfg(not(target_os = "android"))]
    Some(crate::platform::data_local_dir()?.join("ferrocord").join("partage.log"))
}

/// À appeler une fois au lancement. Sans cet appel (tests), rien n'est écrit.
pub fn install(path: Option<PathBuf>) {
    if let Some(p) = path {
        let _ = PATH.set(p);
    }
}

/// Ouvre le journal. Au-delà de `MAX_BYTES`, l'ancien est renommé en
/// `partage.1.log` (dans le même dossier, l'éventuel précédent est remplacé)
/// puis un journal neuf est ouvert ; si le renommage échoue, il est vidé.
fn open(path: &Path) -> Option<File> {
    let mut big = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if big && std::fs::rename(path, path.with_file_name("partage.1.log")).is_ok() {
        big = false;
    }
    std::fs::OpenOptions::new().create(true).append(!big).write(true).truncate(big).open(path).ok()
}

/// Ajoute une ligne datée. Le fichier n'est créé qu'à la première ligne.
pub fn line(args: std::fmt::Arguments<'_>) {
    let Some(path) = PATH.get() else { return };
    let mut file = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    if file.is_none() {
        *file = open(path);
        if let Some(f) = file.as_mut() {
            let _ = writeln!(f, "{} ---- Ferrocord {} ----", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"), env!("CARGO_PKG_VERSION"));
        }
    }
    if let Some(f) = file.as_mut() {
        let _ = writeln!(f, "{} {args}", chrono::Local::now().format("%H:%M:%S%.3f"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_is_written_without_install() {
        // Les tests n'appellent jamais `install` : aucune ligne, aucun fichier.
        super::line(format_args!("essai"));
        assert!(super::FILE.lock().unwrap().is_none());
    }

    #[test]
    fn un_journal_trop_gros_est_garde() {
        let dir = std::env::temp_dir().join(format!("ferrocord-sharelog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("partage.log");
        std::fs::write(&log, vec![b'x'; super::MAX_BYTES as usize + 1]).unwrap();
        drop(super::open(&log));
        let old = std::fs::metadata(dir.join("partage.1.log")).unwrap();
        assert_eq!(old.len(), super::MAX_BYTES + 1);
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        // Sous la borne : ouvert en ajout, intact.
        std::fs::write(&log, b"abc").unwrap();
        drop(super::open(&log));
        assert_eq!(std::fs::read(&log).unwrap(), b"abc");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
