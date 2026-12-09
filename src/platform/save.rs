// Adapté de Serein (crates/platform/src/save.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Enregistrer un fichier choisi par l'utilisateur : nom sûr pour Windows, écriture par un fichier
//! voisin renommé à la fin (un arrêt en cours ne laisse jamais un fichier tronqué à la place de
//! l'ancien), boîte « Enregistrer sous ». La partie pure compile partout.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Suffixe du fichier voisin dans lequel on écrit avant le renommage.
const PARTIAL_SUFFIX: &str = ".ferrocord-partiel";
/// Longueur au plus d'un nom proposé (caractères).
const NAME_MAX: usize = 120;

/// Nom de fichier proposé pour `name` (nom ou adresse) : dernier segment de chemin, sans fin
/// d'adresse (`?`, `#`), sans caractère de contrôle ni `/ \ : < > " | ? *`, 120 caractères au
/// plus, sans point ni blanc de bord, et jamais un nom réservé de Windows (`CON`, `NUL`,
/// `COM1`… même avec une extension : préfixé de `_`). Vide : `fallback`.
pub fn safe_file_name(name: &str, fallback: &str) -> String {
    let last = name.split(['?', '#']).next().unwrap_or(name).rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')).take(NAME_MAX).collect();
    let clean = clean.trim_matches(['.', ' ']);
    if clean.is_empty() {
        return fallback.to_string();
    }
    if is_reserved(clean) { format!("_{clean}") } else { clean.to_string() }
}

/// Le radical (avant le premier point, sans casse) est un nom d'appareil de Windows.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|n| matches!(n.as_bytes(), [b'0'..=b'9']) || matches!(n, "¹" | "²" | "³"))
}

/// Fichier voisin de `dest` où écrire avant le renommage.
pub fn partial_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(PARTIAL_SUFFIX);
    dest.with_file_name(name)
}

/// Écrit `dest` sans jamais le laisser à moitié : `fill` remplit un fichier voisin créé
/// exclusivement, qui est synchronisé puis renommé sur `dest` (qu'il remplace : l'utilisateur
/// a déjà accepté d'écraser dans la boîte de dialogue). Tout échec supprime le partiel et
/// laisse l'ancien fichier intact ; un partiel orphelin d'un arrêt précédent est supprimé avant.
pub fn write_new_or_replace(dest: &Path, fill: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut pending = Pending::start(dest)?;
    fill(pending.file())?;
    pending.commit()
}

/// Écriture en cours d'un fichier, dans son voisin partiel : [`Pending::commit`] le synchronise
/// et le renomme sur la destination ; abandonné avant (échec, tâche coupée), il supprime le
/// partiel et laisse la destination telle qu'elle était. Sert aussi aux écritures asynchrones
/// (téléchargement d'une pièce jointe) que [`write_new_or_replace`] ne sait pas faire.
pub struct Pending {
    file: Option<File>,
    partial: PathBuf,
    dest: PathBuf,
}

impl Pending {
    /// Crée exclusivement le partiel de `dest` ; un partiel orphelin d'un arrêt précédent est supprimé avant.
    pub fn start(dest: &Path) -> io::Result<Pending> {
        let partial = partial_path(dest);
        match std::fs::remove_file(&partial) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let file = OpenOptions::new().write(true).create_new(true).open(&partial)?;
        Ok(Pending { file: Some(file), partial, dest: dest.to_path_buf() })
    }

    /// Le fichier partiel, où écrire.
    pub fn file(&mut self) -> &mut File {
        // `file` n'est vidé que par `commit`, qui consomme `self`.
        self.file.as_mut().expect("partiel ouvert")
    }

    /// Synchronise puis renomme le partiel sur la destination (qu'il remplace).
    pub fn commit(mut self) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            file.sync_all()?;
        }
        std::fs::rename(&self.partial, &self.dest)?;
        // Renommé : plus rien à supprimer.
        self.partial = PathBuf::new();
        Ok(())
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.partial.as_os_str().is_empty() {
            self.file = None;
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

/// Boîte « Enregistrer sous » : bloque, à appeler dans un fil à part. `None` : annulée.
#[cfg(windows)]
pub fn ask_save_path(title: &str, suggested: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).set_file_name(suggested).save_file()
}

/// Hors Windows : pas de boîte de dialogue.
#[cfg(not(windows))]
pub fn ask_save_path(_: &str, _: &str) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrocord-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reserved_names_are_prefixed_even_with_an_extension() {
        for (name, want) in [("CON.png", "_CON.png"), ("nul", "_nul"), ("COM1.txt", "_COM1.txt"), ("lpt9.log", "_lpt9.log"), ("COM¹.png", "_COM¹.png"), ("Aux.tar.gz", "_Aux.tar.gz")] {
            assert_eq!(safe_file_name(name, "image"), want, "{name}");
        }
        for name in ["COM10.png", "CONSOLE.txt", "photo.png", "COM⁴.png", "LPT12.png"] {
            assert_eq!(safe_file_name(name, "image"), name, "{name}");
        }
    }

    #[test]
    fn names_never_leave_the_chosen_folder_nor_end_empty() {
        assert_eq!(safe_file_name("../../a.png", "image"), "a.png");
        assert_eq!(safe_file_name("C:\\prive\\b.png", "image"), "b.png");
        assert_eq!(safe_file_name("https://exemple.invalid/x/c.png?ex=1&hm=2#f", "image"), "c.png");
        assert_eq!(safe_file_name("...", "image"), "image");
        assert_eq!(safe_file_name("\0\n", "pièce"), "pièce");
        assert_eq!(safe_file_name("CON .txt", "image"), "_CON .txt");
        assert_eq!(safe_file_name(" .d. ", "image"), "d");
        assert_eq!(safe_file_name(&"a".repeat(300), "image").chars().count(), 120);
        assert_eq!(safe_file_name("a<b>:c|d\"e*f.txt", "image"), "abcdef.txt");
    }

    #[test]
    fn a_file_is_written_whole_and_replaces_an_existing_one() {
        let dir = temp("ecrit");
        let dest = dir.join("sortie.bin");
        write_new_or_replace(&dest, |f| f.write_all(b"premier")).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"premier");
        write_new_or_replace(&dest, |f| f.write_all(b"second")).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"second");
        assert!(!partial_path(&dest).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failing_fill_leaves_the_original_and_no_partial() {
        let dir = temp("echec");
        let dest = dir.join("sortie.bin");
        std::fs::write(&dest, b"origine").unwrap();
        let r = write_new_or_replace(&dest, |f| {
            f.write_all(b"moitie")?;
            Err(io::Error::other("coupé à mi-course"))
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"origine");
        assert!(!partial_path(&dest).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_orphan_partial_is_replaced() {
        let dir = temp("orphelin");
        let dest = dir.join("sortie.bin");
        std::fs::write(partial_path(&dest), b"reste d'un arret").unwrap();
        write_new_or_replace(&dest, |f| f.write_all(b"neuf")).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"neuf");
        assert!(!partial_path(&dest).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
