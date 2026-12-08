//! Ferrocord — client Discord natif (non officiel).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Attente, à la sortie, des fils de capture et d'encodage qui rendent encore leur encodeur matériel.
const MEDIA_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

fn main() -> eframe::Result {
    // Avant toute autre chose : plus aucune DLL cherchée à côté de l'exécutable (audit 2, lot L91).
    ferrocord::platform::dll::harden();
    // Identité d'application de Windows, avant toute fenêtre (audit 2, lot L90).
    ferrocord::platform::app_identity::declare();
    let result = ferrocord::run();
    // Une sortie pendant un partage ou une caméra ne doit pas couper un encodeur en pleine fermeture.
    if !ferrocord::voice::teardown::wait_for_media_threads(MEDIA_EXIT_WAIT) {
        ferrocord::sharelog::line(format_args!("sortie : fils médias encore ouverts après {} s, sortie quand même", MEDIA_EXIT_WAIT.as_secs()));
    }
    result
}
