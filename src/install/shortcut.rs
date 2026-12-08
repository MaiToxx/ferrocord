//! Raccourcis `.lnk` (menu Démarrer, bureau) derrière une petite interface :
//! le vrai par l'interface COM du Shell de Windows (`IShellLinkW`, seule voie
//! pour écrire un `.lnk` ; `unsafe` limité à ces appels), et un faux pour
//! les tests, qui n'écrivent jamais dans le vrai menu Démarrer.

use std::io;
use std::path::Path;

/// Ce qu'un raccourci lance.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut<'a> {
    pub target: &'a Path,
    /// Dossier de travail (celui de l'exécutable).
    pub dir: &'a Path,
    pub description: &'a str,
    /// Identité d'application de Windows (AppUserModelID) écrite dans le
    /// raccourci : la même que celle du processus et des notifications.
    pub app_id: &'a str,
}

pub trait Shell {
    /// Écrit (ou remplace) le raccourci `lnk`.
    fn create(&mut self, lnk: &Path, s: &Shortcut<'_>) -> io::Result<()>;
    /// Donne l'identité `id` au raccourci existant `lnk`, s'il vise `target`
    /// et ne la porte pas déjà (relue d'abord). Rend vrai si le fichier a été
    /// réécrit. Un raccourci absent n'est jamais créé (erreur `NotFound`) ;
    /// un raccourci qui vise autre chose reste intact.
    fn stamp_app_id(&mut self, lnk: &Path, target: &Path, id: &str) -> io::Result<bool>;
}

/// Faux Shell (tests) : un fichier texte qui nomme la cible, le dossier, la description et l'identité d'application.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlainShell;

impl Shell for PlainShell {
    fn create(&mut self, lnk: &Path, s: &Shortcut<'_>) -> io::Result<()> {
        std::fs::write(lnk, format!("{}\n{}\n{}\n{}\n", s.target.display(), s.dir.display(), s.description, s.app_id))
    }

    fn stamp_app_id(&mut self, lnk: &Path, target: &Path, id: &str) -> io::Result<bool> {
        let text = std::fs::read_to_string(lnk)?;
        let mut lines: Vec<&str> = text.lines().collect();
        if lines.first().map(Path::new) != Some(target) || lines.get(3) == Some(&id) {
            return Ok(false);
        }
        lines.truncate(3);
        lines.push(id);
        std::fs::write(lnk, lines.join("\n") + "\n")?;
        Ok(true)
    }
}

/// Le Shell de Windows.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsShell;

#[cfg(windows)]
impl Shell for WindowsShell {
    fn create(&mut self, lnk: &Path, s: &Shortcut<'_>) -> io::Result<()> {
        // Dans un fil à part : COM y est ouvert puis refermé sans rien
        // changer à celui du fil appelant (la fenêtre a le sien).
        // `contain` : une panique dans l'appel COM (aucun verrou n'y est pris)
        // devient un échec du raccourci, pas l'arrêt de l'application.
        std::thread::scope(|scope| scope.spawn(|| crate::panics::contain(|| win::create(lnk, s))).join())
            .ok()
            .flatten()
            .ok_or_else(|| io::Error::other("raccourci : fil interrompu"))?
            .map_err(|e| io::Error::other(format!("raccourci : {e}")))
    }

    fn stamp_app_id(&mut self, lnk: &Path, target: &Path, id: &str) -> io::Result<bool> {
        // Même précaution que pour l'écriture : un fil à part pour COM.
        std::thread::scope(|scope| scope.spawn(|| crate::panics::contain(|| win::stamp(lnk, target, id))).join())
            .ok()
            .flatten()
            .ok_or_else(|| io::Error::other("raccourci : fil interrompu"))?
    }
}

#[cfg(windows)]
mod win {
    use super::Shortcut;
    use std::io;
    use std::path::Path;
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READWRITE};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSCoerceToCanonicalValue};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

    /// Referme COM à la sortie, après les interfaces (déclaré avant elles).
    struct Com;

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: appelé une fois, dans le fil qui a réussi `CoInitializeEx`.
            unsafe { CoUninitialize() };
        }
    }

    /// Écrit l'identité d'application dans le raccourci chargé `link`.
    fn set_app_id(link: &IShellLinkW, id: &str) -> windows::core::Result<()> {
        let store: IPropertyStore = link.cast()?;
        let mut id = PROPVARIANT::from(id);
        // SAFETY: `id` est un PROPVARIANT valide ; la clé est une constante ;
        // la valeur est convertie dans le type canonique de la propriété
        // (chaîne large) et copiée par `SetValue` ; `id` se libère à sa chute.
        unsafe {
            PSCoerceToCanonicalValue(&PKEY_AppUserModel_ID, &mut id)?;
            store.SetValue(&PKEY_AppUserModel_ID, &id)?;
            store.Commit()
        }
    }

    /// Relit puis, si besoin seulement, réécrit l'identité d'un raccourci existant.
    pub(super) fn stamp(lnk: &Path, target: &Path, id: &str) -> io::Result<bool> {
        // SAFETY: premier appel COM de ce fil, créé pour cela ; pas de pointeur.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(io::Error::other)?;
        let _com = Com;
        let file = HSTRING::from(lnk);
        // SAFETY: COM est ouvert dans ce fil ; `ShellLink` implémente `IShellLinkW`.
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(io::Error::other)?;
        let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
        // Un fichier absent n'est pas créé : on le dit avant de charger.
        if !lnk.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        // SAFETY: chemin UTF-16 terminé par zéro, vivant pendant l'appel.
        unsafe { persist.Load(&file, STGM_READWRITE) }.map_err(io::Error::other)?;
        let mut buf = [0u16; 1024];
        // SAFETY: tampon valide de la taille annoncée ; la structure de
        // recherche est facultative (nulle) ; SLGP_RAWPATH : sans résolution.
        unsafe { link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }.map_err(io::Error::other)?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let aimed = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len]));
        if !crate::install::setup::same_path(&aimed, target) {
            return Ok(false);
        }
        let store: IPropertyStore = link.cast().map_err(io::Error::other)?;
        // SAFETY: clé constante ; la valeur rendue se libère à sa chute.
        let current = unsafe { store.GetValue(&PKEY_AppUserModel_ID) }.map_err(io::Error::other)?;
        if current.to_string() == id {
            return Ok(false);
        }
        set_app_id(&link, id).map_err(io::Error::other)?;
        // SAFETY: même garantie pour le chemin du fichier à réécrire.
        unsafe { persist.Save(&file, true) }.map_err(io::Error::other)?;
        Ok(true)
    }

    pub(super) fn create(lnk: &Path, s: &Shortcut<'_>) -> windows::core::Result<()> {
        // SAFETY: premier appel COM de ce fil, créé pour cela ; pas de pointeur.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let _com = Com;
        let (target, dir, description, file) = (HSTRING::from(s.target), HSTRING::from(s.dir), HSTRING::from(s.description), HSTRING::from(lnk));
        // SAFETY: COM est ouvert dans ce fil ; `ShellLink` est la classe du
        // Shell qui implémente `IShellLinkW`.
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
        // SAFETY: chaque argument est une chaîne UTF-16 terminée par zéro
        // (`HSTRING`), vivante pendant l'appel ; l'interface les copie.
        unsafe {
            link.SetPath(&target)?;
            link.SetWorkingDirectory(&dir)?;
            link.SetIconLocation(&target, 0)?;
            link.SetDescription(&description)?;
        }
        // Identité d'application : relie le raccourci, la fenêtre et les
        // notifications (voir `platform::app_identity`).
        if !s.app_id.is_empty() {
            set_app_id(&link, s.app_id)?;
        }
        let persist: IPersistFile = link.cast()?;
        // SAFETY: même garantie pour le chemin du fichier à écrire.
        unsafe { persist.Save(&file, true) }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Le vrai Shell, mais dans un dossier temporaire : jamais le menu Démarrer.
    #[test]
    fn windows_writes_a_real_shortcut_file() {
        let dir = std::env::temp_dir().join(format!("ferrocord-raccourci-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("ferrocord.exe");
        std::fs::write(&target, b"MZ").unwrap();
        let lnk = dir.join("Ferrocord.lnk");
        let s = Shortcut { target: &target, dir: &dir, description: "Client Discord natif et léger (non officiel)", app_id: "Ferrocord.Essai" };
        WindowsShell.create(&lnk, &s).unwrap();
        // Remplacer un raccourci existant ne doit pas échouer.
        WindowsShell.create(&lnk, &s).unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        // En-tête d'un fichier .lnk : taille 0x4C puis l'identifiant de classe du raccourci.
        assert_eq!(&bytes[..8], &[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0x00]);
        // Le nom de la cible y figure en UTF-16.
        let name: Vec<u8> = "ferrocord.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(bytes.windows(name.len()).any(|w| w == name));
        // L'icône est celle de la cible : drapeau « emplacement d'icône » (bit 6 des drapeaux, à
        // l'octet 0x14) et index 0 (à l'octet 0x38), le groupe d'icônes de l'exécutable.
        assert_ne!(bytes[0x14] & 0x40, 0, "emplacement d'icône absent");
        assert_eq!(&bytes[0x38..0x3C], &[0, 0, 0, 0], "index de l'icône");
        // L'identité d'application est dans le raccourci : relue par le Shell lui-même.
        assert_eq!(read_app_id(&lnk), "Ferrocord.Essai");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un raccourci posé par une version antérieure (sans identité) la reçoit, une seule fois ;
    /// un raccourci qui vise autre chose ou qui manque reste tel quel.
    #[test]
    fn windows_stamps_an_old_shortcut_once() {
        let dir = std::env::temp_dir().join(format!("ferrocord-raccourci-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("ferrocord.exe");
        let other = dir.join("autre.exe");
        std::fs::write(&target, b"MZ").unwrap();
        std::fs::write(&other, b"MZ").unwrap();
        let (old, foreign) = (dir.join("Ancien.lnk"), dir.join("Autre.lnk"));
        fn mk<'a>(t: &'a Path, dir: &'a Path) -> Shortcut<'a> {
            Shortcut { target: t, dir, description: "essai", app_id: "" }
        }
        WindowsShell.create(&old, &mk(&target, &dir)).unwrap();
        WindowsShell.create(&foreign, &mk(&other, &dir)).unwrap();
        assert_eq!(read_app_id(&old), "");
        assert!(WindowsShell.stamp_app_id(&old, &target, "Ferrocord.Essai").unwrap());
        assert_eq!(read_app_id(&old), "Ferrocord.Essai");
        assert!(!WindowsShell.stamp_app_id(&old, &target, "Ferrocord.Essai").unwrap(), "déjà à jour : pas de réécriture");
        assert!(!WindowsShell.stamp_app_id(&foreign, &target, "Ferrocord.Essai").unwrap());
        assert_eq!(read_app_id(&foreign), "");
        let missing = dir.join("Absent.lnk");
        assert_eq!(WindowsShell.stamp_app_id(&missing, &target, "Ferrocord.Essai").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!missing.exists(), "un raccourci absent n'est pas créé");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Identité d'application d'un raccourci existant, lue par le Shell.
    fn read_app_id(lnk: &Path) -> String {
        use windows::core::{Interface, HSTRING};
        use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
        use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let lnk = lnk.to_path_buf();
        // Un fil à part : COM y est ouvert puis refermé (comme pour l'écriture).
        std::thread::spawn(move || {
            // SAFETY: premier appel COM de ce fil ; refermé en fin de bloc, après les interfaces.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
            let text = {
                // SAFETY: COM est ouvert ; `ShellLink` implémente `IShellLinkW` ; le chemin est une chaîne terminée par zéro.
                let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.unwrap();
                let persist: IPersistFile = link.cast().unwrap();
                unsafe { persist.Load(&HSTRING::from(lnk.as_path()), STGM_READ) }.unwrap();
                let store: IPropertyStore = link.cast().unwrap();
                // SAFETY: clé constante ; la valeur rendue se libère à sa chute.
                let value = unsafe { store.GetValue(&PKEY_AppUserModel_ID) }.unwrap();
                value.to_string()
            };
            // SAFETY: équilibre le `CoInitializeEx` réussi ci-dessus.
            unsafe { CoUninitialize() };
            text
        })
        .join()
        .unwrap()
    }
}
