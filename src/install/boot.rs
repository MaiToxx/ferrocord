//! Début d'un lancement : instance unique d'abord, mise à jour ensuite.
//!
//! L'ordre compte. Tant que la mise à jour se décidait avant de savoir si une
//! autre instance tournait, un second lancement (double-clic, lien
//! `discord://`) pendant le premier démarrage d'une nouvelle version la
//! prenait pour une version qui n'avait pas démarré : retour arrière, et
//! version « refusée » pour de bon. Le même second lancement pouvait aussi
//! remplacer l'exécutable d'une instance ouverte (audit 0.1.53, constat 8).
//! Seule l'instance qui tient le canal touche donc à l'exécutable.

use super::single::{self, Args, Claim, Listener};
use super::update::swap::{self, Layout, Startup};
use std::time::Duration;

/// Ce que le lancement doit faire.
pub enum Boot {
    /// Une autre instance a reçu la demande : se fermer.
    Forwarded,
    /// L'exécutable a changé : le relancer avec `--reprendre` (le canal reste
    /// à ce processus jusqu'à sa fin), puis se fermer.
    Relaunch,
    /// Continuer, avec les demandes des lancements suivants si le canal est à nous.
    Run(Option<Listener>),
}

/// `layout` : l'exécutable lancé (`None` : rien n'est jamais remplacé).
pub fn boot(pipe: &str, args: &Args, wait: Duration, layout: Option<&Layout>) -> Boot {
    let requests = match single::claim(pipe, &args.request(), args.takeover, wait) {
        Claim::Forwarded => return Boot::Forwarded,
        Claim::First(l) => Some(l),
        // Une autre instance est là : la mise à jour est son affaire.
        Claim::Busy => return Boot::Run(None),
        // Pas de canal du tout (hors Windows, ou création refusée) : rien ne
        // dit qu'une autre instance tourne, on fait comme si on était seul.
        Claim::Unavailable => None,
    };
    if let Some(l) = layout
        && let Ok(Startup::Relaunch) = swap::startup(l)
    {
        return Boot::Relaunch;
    }
    Boot::Run(requests)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::install::update::manifest::{Manifest, Version};
    use aws_lc_rs::digest;

    const WAIT: Duration = Duration::from_secs(2);

    /// Dossier d'installation factice, la version 1 en place.
    fn home(name: &str) -> Layout {
        let dir = std::env::temp_dir().join(format!("ferrocord-boot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("ferrocord.exe");
        std::fs::write(&exe, b"version 1").unwrap();
        Layout { exe }
    }

    /// La version 2, téléchargée et vérifiée, attend le lancement suivant.
    fn stage_v2(l: &Layout) {
        let body = b"version 2";
        std::fs::write(l.file(swap::NEW), body).unwrap();
        let sha: [u8; 32] = digest::digest(&digest::SHA256, body).as_ref().try_into().unwrap();
        swap::stage(l, &Manifest { version: Version(2, 0, 0), url: String::new(), sha256: sha, size: body.len() as u64, notes: String::new(), deflate: None, history: Vec::new() }).unwrap();
    }

    /// Un canal par « processus en vie » : un processus terminé a rendu le sien.
    fn pipe(name: &str) -> String {
        format!(r"\\.\pipe\ferrocord-test-boot-{}-{name}", std::process::id())
    }

    fn exe(l: &Layout) -> String {
        String::from_utf8(std::fs::read(&l.exe).unwrap()).unwrap()
    }

    fn done(l: &Layout) {
        let _ = std::fs::remove_dir_all(l.exe.parent().unwrap());
    }

    #[test]
    fn a_second_launch_does_not_roll_back_a_version_that_is_starting() {
        let l = home("second");
        stage_v2(&l);
        // Le lancement qui installe : il remplace, se relance, puis se termine.
        assert!(matches!(boot(&pipe("second-a"), &Args::default(), WAIT, Some(&l)), Boot::Relaunch));
        assert_eq!(exe(&l), "version 2");
        // La nouvelle version démarre : le canal est à elle, sa première image n'est pas encore là.
        let Boot::Run(Some(_starting)) = boot(&pipe("second-b"), &Args { takeover: true, ..Default::default() }, WAIT, Some(&l)) else { panic!("la nouvelle version devait démarrer") };
        // Double-clic ou lien `discord://` pendant ce démarrage.
        assert!(matches!(boot(&pipe("second-b"), &Args::default(), WAIT, Some(&l)), Boot::Forwarded));
        assert_eq!(exe(&l), "version 2", "la nouvelle version reste en place");
        assert_eq!(swap::refused(&l), None, "elle n'est pas écartée");
        assert!(l.file(swap::OLD).exists(), "le retour arrière reste possible");
        // Sa première image : elle est gardée.
        swap::confirm(&l).unwrap();
        assert!(!l.file(swap::STATE).exists() && !l.file(swap::OLD).exists());
        done(&l);
    }

    #[test]
    fn a_second_launch_does_not_replace_the_executable_of_the_open_instance() {
        let l = home("ouverte");
        let Boot::Run(Some(_open)) = boot(&pipe("ouverte"), &Args::default(), WAIT, Some(&l)) else { panic!("première instance attendue") };
        // L'instance ouverte a téléchargé la version suivante.
        stage_v2(&l);
        assert!(matches!(boot(&pipe("ouverte"), &Args::default(), WAIT, Some(&l)), Boot::Forwarded));
        assert_eq!(exe(&l), "version 1");
        assert!(l.read().pending.is_some() && l.read().trial.is_none(), "elle attend toujours le prochain vrai lancement");
        // Une reprise qui n'obtient pas le canal (l'instance ouverte ne part pas) n'installe rien non plus.
        assert!(matches!(boot(&pipe("ouverte"), &Args { takeover: true, ..Default::default() }, Duration::from_millis(200), Some(&l)), Boot::Run(None)));
        assert_eq!(exe(&l), "version 1");
        assert!(l.read().pending.is_some());
        done(&l);
    }

    #[test]
    fn a_version_that_never_showed_a_frame_is_still_rolled_back() {
        let l = home("plantage");
        stage_v2(&l);
        assert!(matches!(boot(&pipe("plantage-a"), &Args::default(), WAIT, Some(&l)), Boot::Relaunch));
        // Elle démarre, puis plante avant sa première image : son canal disparaît avec elle.
        assert!(matches!(boot(&pipe("plantage-b"), &Args { takeover: true, ..Default::default() }, WAIT, Some(&l)), Boot::Run(Some(_))));
        // Le lancement suivant est seul : il revient à l'ancienne version.
        assert!(matches!(boot(&pipe("plantage-c"), &Args::default(), WAIT, Some(&l)), Boot::Relaunch));
        assert_eq!(exe(&l), "version 1");
        assert_eq!(swap::refused(&l).as_deref(), Some("2.0.0"));
        assert!(matches!(boot(&pipe("plantage-d"), &Args { takeover: true, ..Default::default() }, WAIT, Some(&l)), Boot::Run(Some(_))));
        assert_eq!(exe(&l), "version 1");
        done(&l);
    }
}
