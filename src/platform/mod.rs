//! Ce qui dépend du système, hors Windows (phase 7) : dossiers de
//! l'application, bureau (notifications), et le point d'entrée Android.
//!
//! Windows garde son code tel quel (`desk::system`, `install`, Gestionnaire
//! d'identifiants…) ; ce module n'y ajoute qu'un aiguillage. Sur Android,
//! [`android`] fournit le reste par JNI (Keystore, Intent, notifications,
//! permission du micro).

#[cfg(target_os = "android")]
pub mod android;
// Recherche des DLL réduite à System32 (audit 2, lot L91).
#[cfg(windows)]
pub mod dll;
/// Hors Windows : rien à régler.
#[cfg(not(windows))]
pub mod dll {
    pub fn harden() -> bool {
        true
    }
}
// Fichiers projetés en mémoire (polices du système, lot C9).
#[cfg(windows)]
pub mod mapped;
// Barre de titre intégrée : procédure de fenêtre doublée (lot V1).
#[cfg(windows)]
pub mod caption;
// Fond de fenêtre Mica ou acrylique de Windows 11 (lot E5).
#[cfg(windows)]
pub mod backdrop;
/// Hors Windows : pas de fond de fenêtre du système.
#[cfg(not(windows))]
pub mod backdrop {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Material {
        Mica,
        Acrylic,
    }
    pub fn set_window(_: isize) {}
    pub fn window() -> isize {
        0
    }
    pub fn set_transparent(_: bool) {}
    pub fn transparent() -> bool {
        false
    }
    pub fn supported() -> bool {
        false
    }
    pub fn apply(_: Option<Material>, _: bool) -> bool {
        false
    }
}
#[cfg(not(windows))]
mod prefs_desk;
// Lecture à voix haute d'un message (lot R du groupe 3).
pub mod speech;
// Enregistrer un fichier : nom sûr, écriture atomique, boîte « Enregistrer sous » (audit 2, lot L122).
pub mod save;
// Horloge de dernière entrée, pour le statut inactif automatique (lot FF).
pub mod idle;
// Identité d'application de Windows (AppUserModelID) du processus (audit 2, lot L90).
pub mod app_identity;
// Correcteur orthographique de Windows (audit 2, lot L120).
pub mod orthographe;
// Résolution des minuteries pendant un média (audit 2, lot L90).
pub mod media_timer;
// Volume des autres applications baissé pendant la parole (audit 2, lot L38).
pub mod attenuation;
// Priorité MMCSS « Pro Audio » des fils des flux audio (audit 2, lot L10).
pub mod mmcss;
// Mémoire de travail rendue en arrière-plan (audit 2, lot L92).
pub mod memoire;
// Retour du réseau et sortie de veille (audit 2, lot L06).
pub mod netwatch;
// Vue de vérification (captcha) temporaire, WebView2 sous Windows (lot L106).
pub mod captcha;
// Fichiers copiés dans l'Explorateur, lus au presse-papiers (audit 2, lot L116).
pub mod clipboard_files;

// Pastille du nombre de mentions sur le bouton de la barre des tâches (lot L118).
pub mod badge;
// Raccourcis globaux (micro, casque) hors de la fenêtre.
pub mod hotkeys;
// Pointeur pendant un glisser-déposer de fichiers (dépôt sur un salon de la liste).
pub mod drop_point;

// Fenêtre recouverte par un jeu plein écran (audit 2, lot L12).
pub mod couverture;
// Signal de changement d'un dossier, icône de la fenêtre (lot « cpu »).
pub mod dirwatch;
pub mod app_icon;
// Ressources de l'exécutable (lot « icône ») : le code est celui de `build.rs`, relu ici par ses tests.
#[cfg(test)]
mod winres;

use crate::desk::Desktop;
use crate::images::Source;
use crate::net::Wake;
use std::path::PathBuf;
use std::sync::Arc;

/// Racine de remplacement des dossiers de réglages et de cache, pour un
/// outil qui ne doit pas toucher aux données de l'utilisateur (l'aperçu).
static PRIVATE_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Range réglages et cache sous `root` pour toute la vie du processus, au
/// lieu des dossiers du système. À appeler avant toute lecture ; le premier
/// appel gagne.
pub fn use_private_dirs(root: PathBuf) {
    let _ = PRIVATE_ROOT.set(root);
}

/// Dossier du système, ou `None` dans les essais de la bibliothèque : ils
/// ne doivent jamais lire ni écrire dans les dossiers réels de la personne qui
/// les lance (réglages, jetons, cache). Une racine privée ([`use_private_dirs`])
/// reste servie.
#[cfg(not(target_os = "android"))]
fn system(dir: fn() -> Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(test) { None } else { dir() }
}

/// Dossier des réglages (`<dossier>/ferrocord/…`) : celui du système sur
/// ordinateur, le stockage privé de l'application sur Android. Aucun dossier
/// dans les essais de la bibliothèque (voir [`system`]).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(root) = PRIVATE_ROOT.get() {
        return Some(root.join("reglages"));
    }
    #[cfg(target_os = "android")]
    return android::files_dir();
    #[cfg(not(target_os = "android"))]
    system(dirs::config_dir)
}

/// Dossier du cache (images, mesures) : celui du système, ou le cache privé
/// de l'application sur Android (que le système peut vider).
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(root) = PRIVATE_ROOT.get() {
        return Some(root.join("cache"));
    }
    #[cfg(target_os = "android")]
    return android::cache_dir();
    #[cfg(not(target_os = "android"))]
    system(dirs::cache_dir)
}

/// Données locales à la machine (`%LOCALAPPDATA%` : rapports de plantage,
/// journal du partage, installation). Rien sur Android.
pub fn data_local_dir() -> Option<PathBuf> {
    if let Some(root) = PRIVATE_ROOT.get() {
        return Some(root.join("local"));
    }
    #[cfg(target_os = "android")]
    return None;
    #[cfg(not(target_os = "android"))]
    system(dirs::data_local_dir)
}

/// Données itinérantes (`%APPDATA%` : menu Démarrer, réglages de l'installation).
pub fn data_roaming_dir() -> Option<PathBuf> {
    if let Some(root) = PRIVATE_ROOT.get() {
        return Some(root.join("itinerant"));
    }
    #[cfg(target_os = "android")]
    return None;
    #[cfg(not(target_os = "android"))]
    system(dirs::data_dir)
}

/// Bureau de l'utilisateur (raccourci facultatif de l'installation).
pub fn desktop_dir() -> Option<PathBuf> {
    if PRIVATE_ROOT.get().is_some() {
        return None;
    }
    #[cfg(target_os = "android")]
    return None;
    #[cfg(not(target_os = "android"))]
    system(dirs::desktop_dir)
}

/// Client HTTP à compléter (agent, délais…). Sur Android, les certificats
/// sont vérifiés par les racines de Mozilla embarquées : le vérificateur du
/// système de reqwest y exige une classe Java absente de l'APK. La
/// décompression est coupée (les options `gzip` et `deflate` de reqwest
/// l'activent sinon partout) : seul le client de l'API la rallume.
pub fn http_builder() -> reqwest::ClientBuilder {
    #[cfg(target_os = "android")]
    return reqwest::Client::builder().tls_certs_only(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c).ok())).no_gzip().no_deflate();
    #[cfg(not(target_os = "android"))]
    reqwest::Client::builder().no_gzip().no_deflate()
}

/// Touche retour sans écran précédent : sur Android, l'application passe en
/// arrière-plan ; ailleurs, rien.
pub fn back_at_root() {
    #[cfg(target_os = "android")]
    android::keyboard::to_background();
}

/// Le bureau de ce système : toasts, sons et icône sous Windows ;
/// notifications (si permises) sur Android ; ailleurs, le seul fichier
/// `notify.toml`.
pub fn desk(wake: Wake, source: Arc<dyn Source>, images: Option<PathBuf>) -> Box<dyn Desktop> {
    #[cfg(windows)]
    return Box::new(crate::desk::Desk::start(wake, source, images));
    #[cfg(not(windows))]
    {
        let _ = (source, images);
        #[cfg(target_os = "android")]
        let notify: Option<prefs_desk::Notify> = Some(Box::new(android::notify::show));
        #[cfg(not(target_os = "android"))]
        let notify: Option<prefs_desk::Notify> = None;
        Box::new(prefs_desk::PrefsDesk::start(wake, notify))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// Les dossiers réels ne sont calculés qu'ici : un essai qui passerait
    /// par la crate des dossiers du système lirait ou écrirait chez la
    /// personne qui le lance.
    #[test]
    fn real_folders_are_only_computed_in_this_module() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let this = root.join("src").join("platform").join("mod.rs");
        let mut files = vec![root.join("build.rs")];
        for d in ["src", "tests", "examples"] {
            walk(&root.join(d), &mut files);
        }
        let needle = ["dirs", "::"].concat();
        let mut found = Vec::new();
        for f in files.iter().filter(|f| **f != this) {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            for (n, line) in text.lines().enumerate() {
                let mut from = 0;
                while let Some(i) = line[from..].find(&needle) {
                    let at = from + i;
                    let before = line[..at].chars().next_back();
                    // Le nom seul : pas `font_dirs::`, ni `read_dirs::`.
                    if !before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        found.push(format!("{}:{}", f.strip_prefix(root).unwrap_or(f).display(), n + 1));
                    }
                    from = at + needle.len();
                }
            }
        }
        assert!(found.is_empty(), "dossiers réels hors de `platform` : {found:?}");
    }

    /// Dans les essais, aucun dossier du système n'est rendu.
    #[test]
    fn no_real_folder_in_tests() {
        for dir in [super::config_dir(), super::cache_dir(), super::data_local_dir(), super::data_roaming_dir(), super::desktop_dir()] {
            assert_eq!(dir, None);
        }
        assert_eq!(super::system(|| Some(PathBuf::from("x"))), None);
    }
}
