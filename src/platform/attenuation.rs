//! Atténuation des autres applications pendant la parole (audit 2, lot L38).
//!
//! Pendant un appel, quand on parle (ou quand les autres parlent), le volume des
//! sessions audio des autres applications (musique d'un navigateur, jeu…) est
//! baissé du pourcentage choisi, puis rétabli un moment après la fin de la
//! parole, à la fin de l'appel, et au lancement suivant si Ferrocord s'est
//! arrêté en pleine atténuation.
//!
//! Le travail ne se fait jamais sur un fil audio : la tâche de l'appel redit
//! seulement qui parle ([`Attenuation::set`], sans attente), et un fil à part
//! (lancé au premier besoin, absent tant que le réglage est à 0) parle à
//! Windows (`IAudioSessionManager2`, `ISimpleAudioVolume`).
//!
//! Garanties :
//! - la session de Ferrocord (même processus) n'est jamais touchée, ni les
//!   sons système de Windows ;
//! - les volumes d'origine sont écrits sur disque avant d'être baissés
//!   (journal `attenuation.txt` dans les données locales) : après un arrêt
//!   brutal, [`recover`] les rend au lancement suivant ;
//! - une application fermée (ou relancée) en pleine atténuation n'est pas
//!   oubliée : Windows garde le volume d'une application, donc l'entrée reste
//!   au journal avec l'identité stable de la session, et le volume d'origine
//!   est rendu à la session de même identité qui réapparaît (si elle porte
//!   encore la valeur baissée) ;
//! - un volume qu'on a changé à la main pendant l'atténuation n'est ni
//!   repris ni écrasé (le volume rendu n'est écrit que si la session porte
//!   encore la valeur baissée par nous) ;
//! - l'hystérésis : la baisse est immédiate, le rétablissement attend
//!   [`RELEASE`] après la dernière parole, pour ne pas pomper entre deux mots.

use std::time::{Duration, Instant};

/// Délai entre la dernière parole et le rétablissement des volumes.
pub const RELEASE: Duration = Duration::from_millis(1200);

/// Pas de relecture des sessions pendant une atténuation (applications qui
/// ouvrent un son en cours de parole).
#[cfg(windows)]
const TICK: Duration = Duration::from_secs(1);

/// Écart de volume toléré entre ce qu'on a écrit et ce qu'on relit (Windows
/// arrondit : on ne prend pas un arrondi pour un geste de la personne).
const TOLERANCE: f32 = 0.02;

/// Réglage de l'atténuation (section `[voix]` de `local.toml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reglage {
    /// De 0 (rien) à 100 (silence) : part du volume retirée.
    pub percent: u8,
    /// Baisser quand je parle.
    pub when_me: bool,
    /// Baisser quand les autres parlent.
    pub when_others: bool,
}

impl Reglage {
    /// Faut-il baisser les autres applications, selon qui parle ?
    pub fn voulu(self, me: bool, others: bool) -> bool {
        self.percent > 0 && ((me && self.when_me) || (others && self.when_others))
    }

    /// Multiplicateur du volume d'origine.
    pub fn facteur(self) -> f32 {
        1.0 - f32::from(self.percent.min(100)) / 100.0
    }
}

/// Hystérésis : on baisse tout de suite, on rétablit [`RELEASE`] après la
/// dernière demande.
#[derive(Clone, Copy, Debug)]
pub struct Retenue {
    release: Duration,
    /// Fin du maintien (la dernière demande + `release`), quand on est baissé.
    jusqu_a: Option<Instant>,
}

impl Retenue {
    pub fn new(release: Duration) -> Self {
        Retenue { release, jusqu_a: None }
    }

    /// État voulu à l'instant `now`, `voulu` étant la demande du moment.
    pub fn update(&mut self, now: Instant, voulu: bool) -> bool {
        if voulu {
            self.jusqu_a = Some(now + self.release);
            return true;
        }
        match self.jusqu_a {
            Some(fin) if now < fin => true,
            _ => {
                self.jusqu_a = None;
                false
            }
        }
    }

    /// Instant où le rétablissement est dû, tant qu'on est baissé.
    pub fn echeance(&self) -> Option<Instant> {
        self.jusqu_a
    }
}

/// Volume d'une session après atténuation.
fn baisse(original: f32, facteur: f32) -> f32 {
    (original * facteur).clamp(0.0, 1.0)
}

/// La session porte-t-elle encore (à l'arrondi près) la valeur qu'on y a écrite ?
fn proche(courant: f32, ecrit: f32) -> bool {
    (courant - ecrit).abs() <= TOLERANCE
}

/// Une session baissée : ses identités, le volume d'origine et celui qu'on a écrit.
#[derive(Clone, Debug, PartialEq)]
pub struct Entree {
    /// Identité de l'instance (propre à une exécution de l'application).
    pub id: String,
    /// Identité stable d'une instance à l'autre : sert à retrouver l'application relancée.
    pub stable: String,
    pub original: f32,
    pub applique: f32,
}

/// Une session vue au moment d'une énumération.
#[derive(Clone, Debug, PartialEq)]
pub struct Vue {
    pub id: String,
    pub stable: String,
    pub volume: f32,
}

/// Nombre d'entrées gardées pour des sessions absentes (applications fermées en pleine atténuation).
const ABSENTES_MAX: usize = 32;

/// Journal des volumes d'origine : une ligne `identité TAB stable TAB origine TAB écrit`.
pub fn ecrire_journal(entrees: &[Entree]) -> String {
    let mut s = String::new();
    for e in entrees.iter().filter(|e| ![&e.id, &e.stable].iter().any(|t| t.contains(['\t', '\n', '\r']))) {
        s += &format!("{}\t{}\t{}\t{}\n", e.id, e.stable, e.original, e.applique);
    }
    s
}

/// Relit un journal ; une ligne abîmée est ignorée.
pub fn lire_journal(text: &str) -> Vec<Entree> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (id, st, o, a) = (p.next()?, p.next()?, p.next()?, p.next()?);
            let (original, applique): (f32, f32) = (o.parse().ok()?, a.parse().ok()?);
            let ok = |v: f32| (0.0..=1.0).contains(&v);
            (!id.is_empty() && !st.is_empty() && p.next().is_none() && ok(original) && ok(applique)).then(|| Entree { id: id.to_string(), stable: st.to_string(), original, applique })
        })
        .collect()
}

/// Les sessions audio du système, vues par le mixeur (un double sert aux essais).
pub trait Sessions {
    /// Sessions des autres applications : identités et volume courant.
    fn lister(&mut self) -> Vec<Vue>;
    /// Écrit le volume d'une session listée ; faux si elle a disparu.
    fn regler(&mut self, id: &str, volume: f32) -> bool;
}

/// Ce qui est baissé en ce moment, et ce qu'il faut rendre.
#[derive(Debug, Default)]
pub struct Mixeur {
    entrees: Vec<Entree>,
    /// Sessions dont la personne a changé le volume pendant l'atténuation :
    /// on n'y touche plus jusqu'au rétablissement.
    libres: Vec<String>,
}

/// Session présente qui reprend une entrée dont l'instance a disparu : même identité
/// stable, dont l'id n'appartient à aucune entrée (`ids` : les ids de toutes les entrées,
/// reprises comprises, pas seulement celles déjà traitées), et portant encore la valeur
/// baissée (Windows garde le volume d'une application d'une exécution à l'autre).
fn reapparue<'a>(e: &Entree, presentes: &'a [Vue], ids: &[String]) -> Option<&'a Vue> {
    presentes.iter().find(|v| v.stable == e.stable && proche(v.volume, e.applique) && !ids.contains(&v.id))
}

/// Entrée périmée : l'application est revenue (une session de même identité stable
/// est présente) mais aucune ne porte la valeur baissée, donc la personne a repris
/// la main ; l'origine ne vaut plus rien et ne doit rien écraser.
fn perimee(e: &Entree, presentes: &[Vue]) -> bool {
    let memes = || presentes.iter().filter(|v| v.stable == e.stable);
    memes().next().is_some() && !memes().any(|v| proche(v.volume, e.applique))
}

impl Mixeur {
    /// Mixeur qui doit rendre ce qu'un journal a gardé (reprise après arrêt brutal).
    pub fn depuis_journal(entrees: Vec<Entree>) -> Self {
        Mixeur { entrees, libres: Vec::new() }
    }

    pub fn entrees(&self) -> &[Entree] {
        &self.entrees
    }

    pub fn actif(&self) -> bool {
        !self.entrees.is_empty()
    }

    /// Baisse les sessions (nouvelles comprises) au `facteur` de leur volume d'origine.
    /// Les entrées prévues sont confiées à `sauver` AVANT tout réglage (le journal
    /// garde ainsi les volumes d'origine même si l'arrêt survient en route) ;
    /// un réglage refusé retire son entrée, et `sauver` est rappelé.
    /// Vrai si le journal a changé.
    pub fn baisser(&mut self, sessions: &mut dyn Sessions, facteur: f32, sauver: &mut dyn FnMut(&[Entree])) -> bool {
        let presentes = sessions.lister();
        let avant = self.entrees.clone();
        let mut regler: Vec<(String, f32)> = Vec::new();
        // Volume repris en main : on la lâche, sans rien rendre. Session absente :
        // on garde l'entrée, pour la rendre si l'application revient.
        let mut gardees: Vec<Entree> = Vec::new();
        let mut ids: Vec<String> = avant.iter().map(|e| e.id.clone()).collect();
        for mut e in std::mem::take(&mut self.entrees) {
            match presentes.iter().find(|v| v.id == e.id) {
                Some(v) if proche(v.volume, e.applique) => gardees.push(e),
                Some(_) => self.libres.push(e.id.clone()),
                None => {
                    // Application relancée : nouvelle instance, même identité stable.
                    let revenue = reapparue(&e, &presentes, &ids).map(|v| v.id.clone());
                    if let Some(id) = revenue {
                        ids.push(id.clone());
                        e.id = id;
                        gardees.push(e);
                    } else if !perimee(&e, &presentes) {
                        gardees.push(e);
                    }
                }
            }
        }
        self.entrees = gardees;
        for v in &presentes {
            if self.libres.contains(&v.id) {
                continue;
            }
            match self.entrees.iter_mut().find(|e| e.id == v.id) {
                Some(e) => {
                    // Réglage changé pendant l'atténuation : nouvelle valeur, même origine.
                    let cible = baisse(e.original, facteur);
                    if !proche(cible, e.applique) {
                        e.applique = cible;
                        regler.push((v.id.clone(), cible));
                    }
                }
                None => {
                    let cible = baisse(v.volume, facteur);
                    if cible < v.volume {
                        self.entrees.push(Entree { id: v.id.clone(), stable: v.stable.clone(), original: v.volume, applique: cible });
                        regler.push((v.id.clone(), cible));
                    }
                }
            }
        }
        // Les plus anciennes absentes d'abord : on n'en garde qu'un nombre borné.
        let absente = |e: &Entree| !presentes.iter().any(|v| v.id == e.id);
        while self.entrees.iter().filter(|e| absente(e)).count() > ABSENTES_MAX {
            if let Some(i) = self.entrees.iter().position(absente) {
                self.entrees.remove(i);
            }
        }
        if self.entrees != avant {
            sauver(&self.entrees);
        }
        let mut refus = false;
        for (id, cible) in regler {
            if !sessions.regler(&id, cible) {
                self.entrees.retain(|e| e.id != id);
                refus = true;
            }
        }
        if refus {
            sauver(&self.entrees);
        }
        self.entrees != avant
    }

    /// Rend les volumes d'origine aux sessions qui portent encore la valeur baissée
    /// (l'instance listée, ou l'application relancée de même identité stable).
    /// Les entrées dont la session est absente restent, pour une prochaine fois.
    pub fn rendre(&mut self, sessions: &mut dyn Sessions) {
        let presentes = sessions.lister();
        let mut restantes: Vec<Entree> = Vec::new();
        let mut ids: Vec<String> = self.entrees.iter().map(|e| e.id.clone()).collect();
        for e in std::mem::take(&mut self.entrees) {
            match presentes.iter().find(|v| v.id == e.id) {
                Some(v) => {
                    if proche(v.volume, e.applique) {
                        sessions.regler(&e.id, e.original);
                    }
                }
                None => match reapparue(&e, &presentes, &ids) {
                    Some(v) => {
                        let id = v.id.clone();
                        sessions.regler(&id, e.original);
                        ids.push(id);
                    }
                    None if perimee(&e, &presentes) => {}
                    None => restantes.push(e),
                },
            }
        }
        let trop = restantes.len().saturating_sub(ABSENTES_MAX);
        restantes.drain(..trop);
        self.entrees = restantes;
        self.libres.clear();
    }
}

/// Fichier du journal : `<données locales>/ferrocord/attenuation.txt` (aucun dans les essais).
pub fn chemin_journal() -> Option<std::path::PathBuf> {
    Some(super::data_local_dir()?.join("ferrocord").join("attenuation.txt"))
}

/// Écrit (ou retire, s'il n'y a rien à garder) le journal.
fn sauver(chemin: &std::path::Path, entrees: &[Entree]) {
    if entrees.is_empty() {
        let _ = std::fs::remove_file(chemin);
        return;
    }
    if let Some(dir) = chemin.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = chemin.with_extension("tmp");
    if std::fs::write(&tmp, ecrire_journal(entrees)).is_ok() {
        let _ = std::fs::rename(&tmp, chemin);
    }
}

#[cfg(windows)]
pub use reel::{recover, Attenuation};

/// Hors Windows : pas de session audio à régler.
#[cfg(not(windows))]
pub fn recover() {}

/// Hors Windows : rien à baisser.
#[cfg(not(windows))]
#[derive(Default)]
pub struct Attenuation;

#[cfg(not(windows))]
impl Attenuation {
    pub fn new() -> Self {
        Attenuation
    }

    pub fn set(&mut self, _: Reglage, _: bool, _: bool) {}
}

#[cfg(windows)]
mod reel {
    use super::{chemin_journal, lire_journal, sauver, Mixeur, Reglage, Retenue, Sessions, Vue, RELEASE, TICK};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::Instant;
    use windows::core::{Interface, HRESULT};
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Media::Audio::{eConsole, eRender, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

    /// Sessions de la sortie par défaut de Windows, hors Ferrocord et sons système.
    struct Reel {
        volumes: Vec<(String, String, ISimpleAudioVolume)>,
    }

    impl Reel {
        fn new() -> Self {
            Reel { volumes: Vec::new() }
        }

        fn enumerer(&mut self) -> windows::core::Result<()> {
            self.volumes.clear();
            // SAFETY: COM est initialisé sur ce fil (voir `travail`) ; interfaces du système.
            unsafe {
                let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let list = manager.GetSessionEnumerator()?;
                let own = std::process::id();
                for i in 0..list.GetCount()? {
                    let Ok(control) = list.GetSession(i) else { continue };
                    let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                    if est_sons_systeme(control2.IsSystemSoundsSession()) {
                        continue;
                    }
                    if control2.GetProcessId().is_ok_and(|p| p == own) || control.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                        continue;
                    }
                    let Ok(raw) = control2.GetSessionInstanceIdentifier() else { continue };
                    let id = raw.to_string().ok();
                    CoTaskMemFree(Some(raw.0 as *const _));
                    // Identité stable d'une exécution à l'autre : retrouve l'application relancée.
                    let stable = control2.GetSessionIdentifier().ok().and_then(|raw| {
                        let t = raw.to_string().ok();
                        CoTaskMemFree(Some(raw.0 as *const _));
                        t
                    });
                    let (Some(id), Some(stable), Ok(volume)) = (id, stable, control.cast::<ISimpleAudioVolume>()) else { continue };
                    self.volumes.push((id, stable, volume));
                }
            }
            Ok(())
        }
    }

    /// `IsSystemSoundsSession` rend S_OK pour la session des sons système et S_FALSE
    /// pour toutes les autres : `HRESULT::is_ok` (vrai dès 0) ne les distingue pas.
    pub(super) fn est_sons_systeme(hr: HRESULT) -> bool {
        hr == S_OK
    }

    impl Sessions for Reel {
        fn lister(&mut self) -> Vec<Vue> {
            if self.enumerer().is_err() {
                self.volumes.clear();
            }
            // SAFETY: interfaces valides de la dernière énumération.
            self.volumes.iter().filter_map(|(id, stable, v)| Some(Vue { id: id.clone(), stable: stable.clone(), volume: unsafe { v.GetMasterVolume() }.ok()? })).collect()
        }

        fn regler(&mut self, id: &str, volume: f32) -> bool {
            let Some((_, _, v)) = self.volumes.iter().find(|(i, _, _)| i == id) else { return false };
            // SAFETY: interface valide ; aucun contexte d'événement.
            unsafe { v.SetMasterVolume(volume, std::ptr::null()) }.is_ok()
        }
    }

    /// Attente maximale de la fin du rétablissement à l'arrêt d'un appel.
    const ATTENTE_ARRET: std::time::Duration = std::time::Duration::from_secs(3);

    enum Cmd {
        Etat { reglage: Reglage, me: bool, others: bool },
        Stop,
    }

    /// Poignée de la tâche de l'appel : redit qui parle, sans jamais attendre.
    /// Le fil de travail ne naît que si le réglage est au-dessus de 0 ; la
    /// poignée le rend (volumes rétablis) quand elle est lâchée.
    #[derive(Default)]
    pub struct Attenuation {
        tx: Option<mpsc::Sender<Cmd>>,
        fil: Option<JoinHandle<()>>,
        /// Signal de fin du fil de travail (pour borner l'attente à l'arrêt).
        fini: Option<mpsc::Receiver<()>>,
        dernier: Option<(Reglage, bool, bool)>,
    }

    impl Attenuation {
        pub fn new() -> Self {
            Self::default()
        }

        /// À appeler à chaque passe de la boucle de l'appel : ne fait rien tant que rien n'a changé.
        pub fn set(&mut self, reglage: Reglage, me: bool, others: bool) {
            let etat = (reglage, me, others);
            if self.dernier == Some(etat) || (self.fil.is_none() && reglage.percent == 0) {
                return;
            }
            self.dernier = Some(etat);
            if self.fil.is_none() {
                let (tx, rx) = mpsc::channel();
                let (fin_tx, fin_rx) = mpsc::channel();
                let fil = std::thread::Builder::new().name("ferrocord-attenuation".into()).spawn(move || {
                    travail(rx, chemin_journal());
                    let _ = fin_tx.send(());
                });
                match fil {
                    Ok(f) => {
                        self.tx = Some(tx);
                        self.fil = Some(f);
                        self.fini = Some(fin_rx);
                    }
                    Err(_) => return,
                }
            }
            if let Some(tx) = &self.tx {
                let _ = tx.send(Cmd::Etat { reglage, me, others });
            }
        }
    }

    impl Drop for Attenuation {
        fn drop(&mut self) {
            if let Some(tx) = self.tx.take() {
                let _ = tx.send(Cmd::Stop);
            }
            // Les volumes sont rendus avant que l'appel ne se termine ; l'attente est
            // bornée (si Windows ne répond plus, le fil finit seul, sans bloquer l'appel).
            if let (Some(f), Some(fini)) = (self.fil.take(), self.fini.take())
                && fini.recv_timeout(ATTENTE_ARRET).is_ok()
            {
                let _ = f.join();
            }
        }
    }

    fn travail(rx: mpsc::Receiver<Cmd>, journal: Option<std::path::PathBuf>) {
        // SAFETY: initialise COM (MTA) pour ce fil seulement, avant tout appel COM.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut reel = Reel::new();
        // Ce qu'une atténuation précédente a laissé (application absente alors) : rendu si elle revient.
        let mut mixeur = Mixeur::depuis_journal(journal.as_deref().and_then(|j| std::fs::read_to_string(j).ok()).map(|t| lire_journal(&t)).unwrap_or_default());
        let mut sauve = |e: &[super::Entree]| {
            if let Some(j) = &journal {
                sauver(j, e);
            }
        };
        let mut retenue = Retenue::new(RELEASE);
        let (mut reglage, mut me, mut others) = (Reglage::default(), false, false);
        let mut stop = false;
        while !stop {
            // Au repos (rien de baissé), aucune échéance : le fil dort jusqu'à la prochaine commande.
            let cmd = match retenue.echeance().filter(|_| mixeur.actif() || reglage.voulu(me, others)) {
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                Some(fin) => rx.recv_timeout(fin.saturating_duration_since(Instant::now()).min(TICK)),
            };
            match cmd {
                Ok(Cmd::Etat { reglage: r, me: m, others: o }) => (reglage, me, others) = (r, m, o),
                Ok(Cmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => stop = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let baisse = !stop && retenue.update(Instant::now(), reglage.voulu(me, others));
            let avant = mixeur.entrees().to_vec();
            if baisse {
                // Le journal est écrit par `baisser` avant les réglages.
                mixeur.baisser(&mut reel, reglage.facteur(), &mut sauve);
            } else if mixeur.actif() {
                mixeur.rendre(&mut reel);
                if mixeur.entrees() != avant {
                    sauve(mixeur.entrees());
                }
            }
        }
        mixeur.rendre(&mut reel);
        sauve(mixeur.entrees());
    }

    /// Au lancement : rend les volumes qu'un arrêt brutal a laissés baissés.
    /// Rien à faire (et aucun fil) sans journal.
    pub fn recover() {
        let Some(chemin) = chemin_journal() else { return };
        let Ok(text) = std::fs::read_to_string(&chemin) else { return };
        let entrees = lire_journal(&text);
        let _ = std::thread::Builder::new().name("ferrocord-attenuation-reprise".into()).spawn(move || {
            // SAFETY: initialise COM (MTA) pour ce fil seulement, avant tout appel COM.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut mixeur = Mixeur::depuis_journal(entrees);
            mixeur.rendre(&mut Reel::new());
            // On ne touche au journal que s'il n'a pas changé depuis : un appel déjà
            // commencé a pu y écrire ses propres volumes d'origine.
            if std::fs::read_to_string(&chemin).is_ok_and(|t| t == text) {
                sauver(&chemin, mixeur.entrees());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Double du système : des sessions et leurs volumes.
    #[derive(Default)]
    struct Faux {
        sessions: Vec<(String, f32)>,
    }

    /// Identité stable d'un id d'essai « stable#instance » (sans `#` : l'id entier).
    fn stable(id: &str) -> String {
        id.split('#').next().unwrap().to_string()
    }

    /// Ne retient rien : les essais qui ne regardent pas le journal.
    fn sans_journal(_: &[Entree]) {}

    impl Faux {
        fn avec(v: &[(&str, f32)]) -> Self {
            Faux { sessions: v.iter().map(|(i, v)| (i.to_string(), *v)).collect() }
        }

        fn volume(&self, id: &str) -> f32 {
            self.sessions.iter().find(|(i, _)| i == id).unwrap().1
        }
    }

    impl Sessions for Faux {
        fn lister(&mut self) -> Vec<Vue> {
            self.sessions.iter().map(|(i, v)| Vue { id: i.clone(), stable: stable(i), volume: *v }).collect()
        }

        fn regler(&mut self, id: &str, volume: f32) -> bool {
            self.sessions.iter_mut().find(|(i, _)| i == id).map(|s| s.1 = volume).is_some()
        }
    }

    #[test]
    fn the_setting_decides_who_triggers_it() {
        let r = Reglage { percent: 60, when_me: true, when_others: false };
        assert!(r.voulu(true, false) && r.voulu(true, true));
        assert!(!r.voulu(false, true) && !r.voulu(false, false));
        let a = Reglage { percent: 60, when_me: false, when_others: true };
        assert!(a.voulu(false, true) && !a.voulu(true, false));
        assert!(!Reglage { percent: 0, when_me: true, when_others: true }.voulu(true, true), "0 % : jamais");
        assert_eq!(Reglage { percent: 25, ..Default::default() }.facteur(), 0.75);
        assert_eq!(Reglage { percent: 100, ..Default::default() }.facteur(), 0.0);
        assert_eq!(Reglage { percent: 250, ..Default::default() }.facteur(), 0.0, "au-delà de 100 : silence, jamais négatif");
    }

    #[test]
    fn the_volume_comes_back_only_after_the_delay() {
        let t0 = Instant::now();
        let mut r = Retenue::new(Duration::from_millis(1000));
        assert!(!r.update(t0, false));
        assert!(r.update(t0, true), "on baisse tout de suite");
        assert!(r.update(t0 + Duration::from_millis(900), false), "encore tenu");
        // Une parole qui reprend repousse l'échéance : pas de pompage entre deux mots.
        assert!(r.update(t0 + Duration::from_millis(950), true));
        assert!(r.update(t0 + Duration::from_millis(1900), false));
        assert_eq!(r.echeance(), Some(t0 + Duration::from_millis(1950)));
        assert!(!r.update(t0 + Duration::from_millis(1950), false), "rétabli à l'échéance");
        assert_eq!(r.echeance(), None);
    }

    #[test]
    fn lowering_then_restoring_gives_the_original_volumes() {
        let mut sys = Faux::avec(&[("musique", 0.8), ("jeu", 0.5)]);
        let mut m = Mixeur::default();
        assert!(m.baisser(&mut sys, 0.5, &mut sans_journal));
        assert!((sys.volume("musique") - 0.4).abs() < 1e-6 && (sys.volume("jeu") - 0.25).abs() < 1e-6);
        // Une passe de plus ne baisse pas encore : l'origine reste l'origine.
        assert!(!m.baisser(&mut sys, 0.5, &mut sans_journal));
        assert!((sys.volume("musique") - 0.4).abs() < 1e-6);
        m.rendre(&mut sys);
        assert_eq!((sys.volume("musique"), sys.volume("jeu")), (0.8, 0.5));
        assert!(!m.actif());
    }

    #[test]
    fn a_session_opened_during_the_attenuation_is_lowered_too() {
        let mut sys = Faux::avec(&[("a", 1.0)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.2, &mut sans_journal);
        sys.sessions.push(("b".into(), 0.6));
        assert!(m.baisser(&mut sys, 0.2, &mut sans_journal));
        assert!((sys.volume("b") - 0.12).abs() < 1e-6);
        m.rendre(&mut sys);
        assert_eq!((sys.volume("a"), sys.volume("b")), (1.0, 0.6));
    }

    #[test]
    fn changing_the_percent_during_the_attenuation_starts_from_the_original() {
        let mut sys = Faux::avec(&[("a", 0.8)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        m.baisser(&mut sys, 0.25, &mut sans_journal);
        assert!((sys.volume("a") - 0.2).abs() < 1e-6, "0,8 × 0,25, pas 0,4 × 0,25");
        m.rendre(&mut sys);
        assert_eq!(sys.volume("a"), 0.8);
    }

    #[test]
    fn a_volume_the_person_changed_is_left_alone() {
        let mut sys = Faux::avec(&[("a", 0.8)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        // La personne remonte le curseur de l'application pendant l'atténuation.
        sys.sessions[0].1 = 0.9;
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        assert_eq!(sys.volume("a"), 0.9, "pas rebaissé");
        assert!(!m.actif(), "plus rien à rendre pour cette session");
        m.rendre(&mut sys);
        assert_eq!(sys.volume("a"), 0.9, "pas écrasé par l'ancien volume");
    }

    #[test]
    fn a_session_gone_is_kept_and_a_full_silence_is_restored() {
        let mut sys = Faux::avec(&[("a", 0.7), ("b", 0.3)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.0, &mut sans_journal);
        assert_eq!(sys.volume("a"), 0.0);
        sys.sessions.remove(1);
        m.baisser(&mut sys, 0.0, &mut sans_journal);
        assert_eq!(m.entrees().len(), 2, "l'entrée de la session disparue reste");
        m.rendre(&mut sys);
        assert_eq!(sys.volume("a"), 0.7);
        assert_eq!(m.entrees().len(), 1, "la disparue reste dans le journal, pour son retour");
    }

    #[test]
    fn an_application_restarted_during_the_attenuation_gets_its_volume_back() {
        let mut sys = Faux::avec(&[("nav#1", 0.8)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        // L'application est fermée puis rouverte : nouvelle instance, Windows rend le volume gardé (baissé).
        sys.sessions = vec![("nav#2".into(), 0.4)];
        assert!(m.baisser(&mut sys, 0.5, &mut sans_journal));
        assert_eq!(m.entrees().len(), 1);
        assert_eq!(m.entrees()[0].id, "nav#2");
        assert_eq!(sys.volume("nav#2"), 0.4, "pas rebaissé une seconde fois");
        m.rendre(&mut sys);
        assert_eq!(sys.volume("nav#2"), 0.8);
        assert!(!m.actif());
    }

    #[test]
    fn an_application_restarted_after_the_end_is_restored_by_the_journal() {
        let mut sys = Faux::avec(&[("jeu#1", 0.6)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        // Arrêt brutal, puis le jeu est relancé avant Ferrocord.
        let lu = lire_journal(&ecrire_journal(m.entrees()));
        sys.sessions = vec![("jeu#2".into(), 0.3)];
        let mut apres = Mixeur::depuis_journal(lu);
        apres.rendre(&mut sys);
        assert!((sys.volume("jeu#2") - 0.6).abs() < 1e-6);
        // Une session de même identité stable remontée à la main n'est pas écrasée.
        let mut sys = Faux::avec(&[("jeu#3", 0.9)]);
        let mut a = Mixeur::depuis_journal(lire_journal(&ecrire_journal(m.entrees())));
        a.rendre(&mut sys);
        assert_eq!(sys.volume("jeu#3"), 0.9);
        assert!(!a.actif(), "l'application est revenue avec une autre valeur : l'entrée est périmée");
    }

    #[test]
    fn a_gone_entry_never_takes_the_id_of_a_session_that_has_its_own_entry() {
        let mut sys = Faux::avec(&[("nav#2", 0.5)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.8, &mut sans_journal);
        assert!((sys.volume("nav#2") - 0.4).abs() < 1e-6);
        // Reste d'une instance fermée, placé devant l'entrée de nav#2.
        let vieille = Entree { id: "nav#1".into(), stable: "nav".into(), original: 0.8, applique: 0.4 };
        let propre = m.entrees()[0].clone();
        let mut m = Mixeur::depuis_journal(vec![vieille, propre]);
        m.baisser(&mut sys, 0.8, &mut sans_journal);
        m.baisser(&mut sys, 0.8, &mut sans_journal);
        assert!((sys.volume("nav#2") - 0.4).abs() < 1e-6, "jamais relevé pendant l'atténuation");
        let mut ids: Vec<&str> = m.entrees().iter().map(|e| e.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), m.entrees().len(), "une seule entrée par id");
        m.rendre(&mut sys);
        assert_eq!(sys.volume("nav#2"), 0.5);
    }

    #[test]
    fn the_journal_is_written_before_any_volume_is_lowered() {
        struct Surveille {
            sys: Faux,
            sauve: std::rc::Rc<std::cell::RefCell<Vec<Vec<Entree>>>>,
            reglages_avant_journal: usize,
        }
        impl Sessions for Surveille {
            fn lister(&mut self) -> Vec<Vue> {
                self.sys.lister()
            }
            fn regler(&mut self, id: &str, volume: f32) -> bool {
                if self.sauve.borrow().is_empty() {
                    self.reglages_avant_journal += 1;
                }
                self.sys.regler(id, volume)
            }
        }
        let sauve = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut sys = Surveille { sys: Faux::avec(&[("a", 0.8)]), sauve: sauve.clone(), reglages_avant_journal: 0 };
        let mut m = Mixeur::default();
        let s2 = sauve.clone();
        m.baisser(&mut sys, 0.5, &mut |e: &[Entree]| s2.borrow_mut().push(e.to_vec()));
        assert_eq!(sys.reglages_avant_journal, 0, "aucun réglage avant le journal");
        let premier = sauve.borrow()[0].clone();
        assert_eq!((premier[0].original, premier[0].applique), (0.8, 0.4));
    }

    #[test]
    fn a_refused_setting_leaves_no_entry() {
        struct Refuse(Faux);
        impl Sessions for Refuse {
            fn lister(&mut self) -> Vec<Vue> {
                self.0.lister()
            }
            fn regler(&mut self, _: &str, _: f32) -> bool {
                false
            }
        }
        let mut sys = Refuse(Faux::avec(&[("a", 0.8)]));
        let mut m = Mixeur::default();
        let mut dernier = Vec::new();
        m.baisser(&mut sys, 0.5, &mut |e: &[Entree]| dernier = e.to_vec());
        assert!(!m.actif() && dernier.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn only_s_ok_means_the_system_sounds_session() {
        use windows::core::HRESULT;
        assert!(reel::est_sons_systeme(HRESULT(0)));
        assert!(!reel::est_sons_systeme(HRESULT(1)), "S_FALSE : session ordinaire");
        assert!(!reel::est_sons_systeme(HRESULT(-2147467259)));
    }

    #[test]
    fn a_muted_session_is_not_touched() {
        let mut sys = Faux::avec(&[("a", 0.0)]);
        let mut m = Mixeur::default();
        assert!(!m.baisser(&mut sys, 0.5, &mut sans_journal), "rien à baisser sous 0");
        assert!(!m.actif());
    }

    #[test]
    fn the_journal_round_trips_and_restores_after_a_crash() {
        let mut sys = Faux::avec(&[("{0.0.0}.{abc}|\\Device\\x\\musique.exe%b{1}", 0.8)]);
        let mut m = Mixeur::default();
        m.baisser(&mut sys, 0.5, &mut sans_journal);
        let texte = ecrire_journal(m.entrees());
        // Ferrocord s'arrête ici : le mixeur est perdu, le journal reste.
        let lu = lire_journal(&texte);
        assert_eq!(lu, m.entrees());
        let mut apres = Mixeur::depuis_journal(lu);
        apres.rendre(&mut sys);
        assert_eq!(sys.sessions[0].1, 0.8);
    }

    #[test]
    fn a_damaged_journal_is_ignored_line_by_line() {
        let lu = lire_journal("a\ta\t0.8\t0.4\nn'importe quoi\nb\tb\t2\t0.4\n\ta\t0.5\t0.2\nc\tc\t0.5\nd\td\t0.5\t0.1\t9\ne\te\t0.6\t0.3\n");
        assert_eq!(lu.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["a", "e"]);
        assert!(ecrire_journal(&[Entree { id: "x\ty".into(), stable: "s".into(), original: 0.5, applique: 0.2 }]).is_empty(), "identité à tabulation : non écrite");
    }

    #[test]
    fn no_journal_folder_in_tests() {
        assert_eq!(chemin_journal(), None);
    }

    #[test]
    fn saving_writes_then_clears_the_journal() {
        let dir = std::env::temp_dir().join(format!("ferrocord-att-{}", std::process::id()));
        let chemin = dir.join("sous").join("attenuation.txt");
        let e = [Entree { id: "a".into(), stable: "a".into(), original: 0.8, applique: 0.4 }];
        sauver(&chemin, &e);
        assert_eq!(lire_journal(&std::fs::read_to_string(&chemin).unwrap()), e);
        sauver(&chemin, &[]);
        assert!(!chemin.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
