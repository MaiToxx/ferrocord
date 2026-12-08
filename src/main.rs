//! Ferrocord — client Discord natif (non officiel).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    // Avant toute autre chose : plus aucune DLL cherchée à côté de l'exécutable (audit 2, lot L91).
    ferrocord::platform::dll::harden();
    ferrocord::run()
}
