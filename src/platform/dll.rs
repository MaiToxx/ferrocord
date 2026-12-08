//! Recherche des DLL réduite à ce qui est sûr (audit 2, lot L91).
//!
//! `ferrocord.exe` est souvent lancé depuis Téléchargements, et plusieurs de ses
//! DLL sont chargées en différé (`build.rs`) : par l'ordre de recherche par défaut
//! de Windows, qui commence par le dossier de l'exécutable. Un fichier du même nom
//! posé à côté de lui (Direct3D, Media Foundation, WASAPI…) serait chargé à sa place.
//!
//! Deux réglages documentés de Windows y mettent fin :
//! - `/DEPENDENTLOADFLAG:0x800` à l'édition de liens (`build.rs`) : les DLL de
//!   l'exécutable ne se cherchent que dans `System32` ;
//! - [`harden`], tout premier appel de `main` : les chargements faits ensuite par nom
//!   (`LoadLibrary`, pilotes, composants du système) ne cherchent que dans `System32` et
//!   dans les dossiers ajoutés expressément par `AddDllDirectory` (aucun).
//!
//! Les bibliothèques ANGLE posées à côté de l'exécutable installé se chargent par leur
//! chemin complet, après vérification de leur empreinte (`rendu::angle`) : elles ne
//! dépendent pas de ce réglage.

use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_FLAGS, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS};

/// `LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS`.
pub const FLAGS: u32 = LOAD_LIBRARY_SEARCH_SYSTEM32.0 | LOAD_LIBRARY_SEARCH_USER_DIRS.0;

/// Réduit la recherche des DLL de ce processus. À appeler une fois, avant tout autre
/// chargement. Rend vrai si Windows a accepté (il l'accepte depuis Windows 8).
pub fn harden() -> bool {
    // SAFETY: appel sans pointeur, avec une combinaison de drapeaux documentée.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_FLAGS(FLAGS)) }.is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn flags_are_system32_and_user_dirs_only() {
        // Ni le dossier de l'application (0x200) ni les dossiers par défaut (0x1000), qui rouvriraient celui de l'exécutable.
        assert_eq!(super::FLAGS, 0x800 | 0x400);
        assert_eq!(super::FLAGS & (0x200 | 0x1000), 0);
    }
}
