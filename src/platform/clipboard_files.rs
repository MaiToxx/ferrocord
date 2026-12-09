//! Fichiers copiés dans l'Explorateur, lus au presse-papiers (Ctrl+V, « Coller »).
//!
//! Un fichier copié ne met que `CF_HDROP` : ni texte ni image, donc aucun
//! événement de collage pour la saisie. Le bornage (dix fichiers au plus,
//! chemins absolus de 4096 octets au plus) et l'ordre « liste de fichiers
//! d'abord, texte ou image ensuite » sont repris de Serein
//! (apps/desktop/src/clipboard.rs).

use crate::state::upload::MAX_FILES;
use std::path::{Path, PathBuf};

/// Longueur la plus grande d'un chemin accepté (octets).
pub const PATH_MAX: usize = 4096;

/// Ce que le presse-papiers offrait comme fichiers, une fois contrôlé.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    /// Fichiers à joindre (jamais plus de [`MAX_FILES`]).
    pub paths: Vec<PathBuf>,
    /// Plus de [`MAX_FILES`] fichiers : rien n'est joint.
    pub too_many: bool,
    /// Des dossiers ont été ignorés.
    pub folders: bool,
    /// Des chemins non absolus ou trop longs ont été ignorés.
    pub refused: bool,
}

impl Copied {
    /// Le presse-papiers avait des fichiers : ce que le champ aurait collé
    /// comme texte (le chemin) ne doit pas l'être.
    pub fn any(&self) -> bool {
        !self.paths.is_empty() || self.too_many || self.folders || self.refused
    }
}

/// Contrôle une liste de chemins : au plus [`MAX_FILES`], absolus, bornés,
/// sans dossier (`is_dir` : le test, injecté pour les essais).
pub fn check(paths: Vec<PathBuf>, is_dir: impl Fn(&Path) -> bool) -> Copied {
    let mut out = Copied::default();
    if paths.len() > MAX_FILES {
        out.too_many = true;
        return out;
    }
    for p in paths {
        if !p.is_absolute() || p.as_os_str().as_encoded_bytes().len() > PATH_MAX {
            out.refused = true;
        } else if is_dir(&p) {
            out.folders = true;
        } else {
            out.paths.push(p);
        }
    }
    out
}

/// Fichiers actuellement copiés (liste vide : le presse-papiers n'en a pas, ou
/// n'est pas lisible). Lu sur le fil appelant, une fois par geste : `CF_HDROP`
/// est une petite structure en mémoire. Attention : arboard rend toute la liste
/// avant que [`check`] applique la borne de [`MAX_FILES`] ; des milliers de
/// fichiers copiés se lisent donc en entier, une fois par geste (borné).
/// De même, plus de [`MAX_FILES`] entrées, dossiers compris, donnent « trop de fichiers ».
#[cfg(windows)]
pub fn files_on_clipboard() -> Copied {
    let Ok(mut clipboard) = arboard::Clipboard::new() else { return Copied::default() };
    match clipboard.get().file_list() {
        Ok(paths) => check(paths, Path::is_dir),
        Err(_) => Copied::default(),
    }
}

/// Hors Windows : pas de lecture de la liste de fichiers.
#[cfg(not(windows))]
pub fn files_on_clipboard() -> Copied {
    Copied::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(name: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:\\essai\\{name}"))
        } else {
            PathBuf::from(format!("/essai/{name}"))
        }
    }

    /// Mesure (docs/mesures.md, lot L116) : lecture de `CF_HDROP` pour dix fichiers, en cycles du
    /// fil appelant (`QueryThreadCycleTime`), médiane de 20 lectures. Met dix fichiers
    /// temporaires au presse-papiers (PowerShell, sans fenêtre) : à lancer à la main,
    /// `cargo test --release --lib -- --ignored clipboard_read_cost --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore = "mesure : écrit dans le presse-papiers, à lancer à la main"]
    fn clipboard_read_cost() {
        use crate::voice::sante::cycles;
        let dir = std::env::temp_dir().join(format!("ferrocord-l116-mesure-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dossier");
        let files: Vec<String> = (0..10)
            .map(|i| {
                let p = dir.join(format!("f{i}.txt"));
                std::fs::write(&p, b"x").expect("fichier");
                format!("'{}'", p.display())
            })
            .collect();
        let script = format!("Set-Clipboard -Path {}", files.join(","));
        let status = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status().expect("powershell");
        assert!(status.success());
        let mut v = Vec::new();
        for _ in 0..21 {
            let c0 = cycles();
            let got = files_on_clipboard();
            let c1 = cycles();
            assert_eq!(got.paths.len(), 10, "{got:?}");
            v.push(c1 - c0);
        }
        // La première lecture chauffe : écartée.
        v.remove(0);
        v.sort_unstable();
        println!("lecture de 10 fichiers : médiane {} cycles, max {} cycles", v[v.len() / 2], v[v.len() - 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_files_and_ignores_folders() {
        let got = check(vec![abs("a.txt"), abs("dossier"), abs("b.png")], |p| p.ends_with("dossier"));
        assert_eq!(got.paths, [abs("a.txt"), abs("b.png")]);
        assert!(got.folders && !got.too_many && !got.refused && got.any());
    }

    #[test]
    fn more_than_ten_files_join_nothing() {
        let got = check((0..11).map(|i| abs(&format!("{i}.txt"))).collect(), |_| false);
        assert!(got.paths.is_empty() && got.too_many && got.any());
        let ten = check((0..10).map(|i| abs(&format!("{i}.txt"))).collect(), |_| false);
        assert_eq!(ten.paths.len(), 10);
        assert!(!ten.too_many);
    }

    #[test]
    fn relative_and_overlong_paths_are_refused() {
        let long = PathBuf::from(format!("{}{}", abs("").display(), "x".repeat(PATH_MAX)));
        let got = check(vec![PathBuf::from("relatif.txt"), long, abs("ok.txt")], |_| false);
        assert_eq!(got.paths, [abs("ok.txt")]);
        assert!(got.refused);
        assert!(!check(Vec::new(), |_| false).any());
    }
}
