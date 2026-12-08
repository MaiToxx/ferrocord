//! Fils médias qui peuvent encore fermer un encodeur matériel alors que leur
//! propriétaire est déjà lâché.
//!
//! Lâcher un travailleur de capture ou d'encodage demande seulement à son fil
//! de s'arrêter : quitter l'application pendant un partage ou une caméra
//! revient de `main` pendant que l'encodeur (Media Foundation) se détruit
//! encore, et la sortie du processus peut alors se bloquer ou planter. On
//! compte donc ces fils, et la sortie les attend un temps borné.
//!
//! Adapté de Serein (crates/discord-voice/src/teardown.rs), © 2026 Serein
//! contributors, MIT OR Apache-2.0, repris sous MIT.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

static RUNNING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

/// Compte un fil média. À créer avant de lancer le fil (un arrêt demandé juste
/// après le lancement est ainsi attendu aussi), à lâcher une fois le fil
/// arrivé au bout de ce qu'il tient.
pub(crate) struct Thread(());

impl Thread {
    pub(crate) fn start() -> Self {
        if let Ok(mut running) = RUNNING.lock() {
            *running += 1;
        }
        Self(())
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        if let Ok(mut running) = RUNNING.lock() {
            *running = running.saturating_sub(1);
        }
        ENDED.notify_all();
    }
}

/// Attend au plus `timeout` que les fils de capture et d'encodage arrêtés aient
/// rendu leur encodeur. À appeler une fois leurs propriétaires lâchés, avant
/// de quitter le processus. Faux si le délai est dépassé.
pub fn wait_for_media_threads(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let Ok(mut running) = RUNNING.lock() else { return false };
    while *running > 0 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        running = match ENDED.wait_timeout(running, left) {
            Ok((running, _)) => running,
            Err(_) => return false,
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_stopped_thread_counted_before_it_was_spawned() {
        let thread = Thread::start();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            let _thread = thread;
            let _ = released.recv();
        });
        assert!(!wait_for_media_threads(Duration::ZERO), "fil encore compté : délai nul = échec");
        drop(release);
        assert!(wait_for_media_threads(Duration::from_secs(10)));
        worker.join().unwrap();
    }
}
