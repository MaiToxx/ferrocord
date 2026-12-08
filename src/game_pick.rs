//! Programme ajouté à la main comme jeu (lot C3, page Activités) : boîte
//! « Ouvrir » de Windows dans un fil à part ; l'interface reprend le chemin
//! choisi par [`GamePicker::poll`] quand elle est réveillée. Rien n'est lu
//! dans le fichier : seul son chemin compte.

use crate::attach::Wake;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

pub struct GamePicker {
    // Hors Windows, pas de boîte « Ouvrir » : rien n'est jamais envoyé.
    #[cfg_attr(not(windows), allow(dead_code))]
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<String>,
    #[cfg_attr(not(windows), allow(dead_code))]
    wake: Wake,
    busy: Arc<AtomicBool>,
}

impl GamePicker {
    pub fn new(wake: Wake) -> Self {
        let (tx, rx) = mpsc::channel();
        GamePicker { tx, rx, wake, busy: Arc::default() }
    }

    /// La boîte de dialogue existe sur cette plateforme.
    pub const CAN_PICK: bool = cfg!(windows);

    /// Boîte « Ouvrir » (un programme) ; annulée : rien.
    #[cfg(windows)]
    pub fn pick(&self, title: &str, filter: &str) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (title, filter) = (title.to_string(), filter.to_string());
        let (tx, wake, busy) = (self.tx.clone(), self.wake.clone(), self.busy.clone());
        let spawned = std::thread::Builder::new().name("programme-jeu".into()).spawn(move || {
            if let Some(path) = rfd::FileDialog::new().set_title(title).add_filter(filter, &["exe"]).pick_file() {
                let _ = tx.send(path.to_string_lossy().into_owned());
            }
            busy.store(false, Ordering::SeqCst);
            wake();
        });
        if spawned.is_err() {
            self.busy.store(false, Ordering::SeqCst);
        }
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub fn poll(&self) -> Option<String> {
        self.rx.try_iter().last()
    }
}

/// Assistants et programmes du système : jamais proposés comme jeux
/// (noms de fichier en minuscules).
const SYSTEM_PROGRAMS: &[&str] = &[
    "applicationframehost.exe",
    "audiodg.exe",
    "backgroundtaskhost.exe",
    "cmd.exe",
    "conhost.exe",
    "csrss.exe",
    "ctfmon.exe",
    "dllhost.exe",
    "dwm.exe",
    "explorer.exe",
    "ferrocord.exe",
    "fontdrvhost.exe",
    "lsass.exe",
    "msedgewebview2.exe",
    "powershell.exe",
    "runtimebroker.exe",
    "searchhost.exe",
    "securityhealthsystray.exe",
    "services.exe",
    "shellexperiencehost.exe",
    "sihost.exe",
    "smss.exe",
    "spoolsv.exe",
    "startmenuexperiencehost.exe",
    "svchost.exe",
    "taskhostw.exe",
    "taskmgr.exe",
    "textinputhost.exe",
    "wininit.exe",
    "winlogon.exe",
    "wmiprvse.exe",
];

/// Programmes en cours proposables : un seul par exécutable (casse
/// ignorée), sans les assistants du système, triés par nom.
pub fn proposable(list: &[crate::procs::Proc]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = list
        .iter()
        .filter(|p| {
            let low = p.file.to_lowercase();
            low.ends_with(".exe") && low.len() > 4 && !SYSTEM_PROGRAMS.contains(&low.as_str()) && seen.insert(low)
        })
        .map(|p| p.file.clone())
        .collect();
    out.sort_by_cached_key(|f| (f.to_lowercase(), f.clone()));
    out
}

/// Liste des programmes en cours, relevée par un fil à part (l'instantané
/// ne bloque pas l'interface) ; l'interface la reprend par [`Running::poll`].
pub struct Running {
    tx: mpsc::Sender<Vec<String>>,
    rx: mpsc::Receiver<Vec<String>>,
    wake: Wake,
    busy: Arc<AtomicBool>,
}

impl Running {
    pub fn new(wake: Wake) -> Self {
        let (tx, rx) = mpsc::channel();
        Running { tx, rx, wake, busy: Arc::default() }
    }

    /// Relevé demandé ; sans effet s'il y en a un en cours.
    pub fn refresh(&self) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (tx, wake, busy) = (self.tx.clone(), self.wake.clone(), self.busy.clone());
        let spawned = std::thread::Builder::new().name("programmes-en-cours".into()).spawn(move || {
            let _ = tx.send(proposable(&crate::procs::list()));
            busy.store(false, Ordering::SeqCst);
            wake();
        });
        if spawned.is_err() {
            self.busy.store(false, Ordering::SeqCst);
        }
    }

    /// Dernier relevé reçu depuis le précédent appel.
    pub fn poll(&self) -> Option<Vec<String>> {
        self.rx.try_iter().last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::Proc;

    fn procs(names: &[&str]) -> Vec<Proc> {
        names.iter().enumerate().map(|(i, n)| Proc { pid: i as u32 + 1, file: (*n).into() }).collect()
    }

    #[test]
    fn running_programs_are_unique_without_helpers_and_sorted() {
        let list = procs(&["svchost.exe", "Zeta.exe", "alpha.exe", "ALPHA.EXE", "explorer.exe", "SVCHOST.EXE", "beta.exe", "System", ".exe", "notes.txt", "Beta.exe"]);
        assert_eq!(proposable(&list), ["alpha.exe", "beta.exe", "Zeta.exe"]);
        assert!(proposable(&[]).is_empty());
    }

    #[test]
    fn running_list_reaches_the_interface() {
        let woken = Arc::new(AtomicBool::new(false));
        let w = woken.clone();
        let r = Running::new(Arc::new(move || w.store(true, Ordering::SeqCst)));
        r.refresh();
        let start = std::time::Instant::now();
        let mut got = None;
        while got.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
            got = r.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got.is_some(), "relevé reçu");
    }
}
