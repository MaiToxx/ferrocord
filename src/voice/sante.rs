// Adapté de RustCord (crates/voice/src/health.rs), Copyright (c) 2026 Serein contributors, Copyright (c) 2026 VRonGitHub (RustCord), MIT.
//! Compteurs de santé d'un appel : de quoi dire, après un appel qui « a
//! coupé », si la cause est le réseau, la machine ou un périphérique.
//!
//! Chaque compteur est un atomique, sans verrou : la boucle de connexion et
//! les fils audio l'incrémentent sans jamais attendre. Un rapporteur, appelé
//! depuis la boucle de connexion existante (aucun fil de plus), écrit dans le
//! journal technique une ligne toutes les 30 s si un compteur a bougé, et une
//! dernière en fin d'appel. Les compteurs sont globaux et couvrent toutes les
//! connexions vocales (appel et directs regardés) : seule la connexion d'appel
//! les vide. Rien ne part sur le réseau.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Intervalle entre deux lignes du journal (si un compteur a bougé).
pub const INTERVALLE: Duration = Duration::from_secs(30);

/// Déclare un jeu de compteurs `AtomicU32` avec leur libellé français.
macro_rules! compteurs {
    ($( $(#[$doc:meta])* $nom:ident : $libelle:literal ),+ $(,)?) => {
        /// Les compteurs d'un appel (voir [`SANTE`] pour le jeu partagé).
        pub struct Compteurs {
            $( $(#[$doc])* pub $nom: AtomicU32, )+
            /// Temps par étage du son, en cycles du processeur.
            pub etages: Etages,
        }

        impl Compteurs {
            pub const fn new() -> Self {
                Self { $( $nom: AtomicU32::new(0), )+ etages: Etages::new() }
            }

            /// Vide tous les compteurs d'un coup et rend un résumé d'une
            /// ligne, ou `None` si aucun n'avait bougé.
            pub fn vider(&self) -> Option<String> {
                let mut parts = Vec::new();
                $(
                    let v = self.$nom.swap(0, Ordering::Relaxed);
                    if v > 0 {
                        parts.push(format!("{} {}", $libelle, v));
                    }
                )+
                if let Some(e) = self.etages.vider() {
                    parts.push(e);
                }
                // Le mode du traitement du micro (WebRTC ou repli) et ses mesures
                // accompagnent une ligne qui serait écrite de toute façon.
                if !parts.is_empty()
                    && let Some(m) = crate::audio::dsp::webrtc::resume()
                {
                    parts.push(m);
                }
                (!parts.is_empty()).then(|| parts.join(", "))
            }
        }

        impl Default for Compteurs {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

compteurs! {
    /// Paquets UDP que le système a refusés (tampon d'envoi plein) : jetés.
    envois_refuses: "envois UDP refusés",
    /// Envois WebSocket vocaux qui ont dépassé leur délai.
    envois_ws_hors_delai: "envois WebSocket hors délai",
    /// Paquets UDP reçus.
    paquets_recus: "paquets reçus",
    /// Pire durée de traitement (en millisecondes) d'un tour de la boucle de connexion.
    retard_tour_ms: "pire durée de traitement d'un tour (ms)",
    /// Trames perdues que le décodeur a dû masquer ou reconstruire.
    pertes_masquees: "pertes masquées",
    /// Tampons de gigue remis à zéro (le flux d'une personne a recommencé).
    gigue_reinitialisee: "réinitialisations de gigue",
    /// Trames de voix jetées pour rattraper un retard (silences d'abord).
    rognages: "trames rognées",
    /// Rappels de lecture du périphérique rendus en silence (verrou pris).
    manques_lecture: "manques de lecture",
    /// Échantillons joués que la référence d'écho n'a pas pu garder.
    debordements_lecture: "débordements de lecture",
    /// Trames de micro perdues : file vers le réseau pleine, ou rappel de capture manqué.
    micro_perdues: "trames de micro perdues",
    /// Discontinuités signalées par le pilote sur un flux de capture (Xrun).
    xruns_capture: "discontinuités de capture (Xrun)",
    /// Paquets reçus jetés parce que la file de lecture était pleine (sortie absente).
    paquets_lecture_jetes: "paquets de lecture jetés (file pleine)",
    /// Pire écart (en millisecondes) entre deux rappels d'un même périphérique.
    ecart_rappel_ms: "pire écart entre deux rappels (ms)",
    /// Rappels de capture qui ont pris plus de la moitié de leur période.
    rappels_capture_longs: "rappels de capture au-delà de la moitié de leur période",
}

/// Le jeu de compteurs de l'appel en cours.
pub static SANTE: Compteurs = Compteurs::new();

impl Compteurs {
    /// Garde le plus grand retard vu depuis la dernière ligne.
    pub fn retard_tour(&self, d: Duration) {
        self.retard_tour_ms.fetch_max(u32::try_from(d.as_millis()).unwrap_or(u32::MAX), Ordering::Relaxed);
    }

    /// Ajoute un au compteur.
    pub fn incr(c: &AtomicU32) {
        c.fetch_add(1, Ordering::Relaxed);
    }

    /// Ajoute `n` au compteur (rien si `n` est nul).
    pub fn ajoute(c: &AtomicU32, n: u32) {
        if n > 0 {
            c.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// Garde le plus grand écart vu entre deux rappels d'un périphérique.
    pub fn ecart_rappel(&self, d: Duration) {
        self.ecart_rappel_ms.fetch_max(u32::try_from(d.as_millis()).unwrap_or(u32::MAX), Ordering::Relaxed);
    }
}

/// Les étages du son dont on mesure le coût.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Etage {
    Echo,
    Bruit,
    Gain,
    Encodage,
    Mixage,
    Decodage,
}

impl Etage {
    pub const TOUS: [Etage; 6] = [Etage::Echo, Etage::Bruit, Etage::Gain, Etage::Encodage, Etage::Mixage, Etage::Decodage];

    pub fn libelle(self) -> &'static str {
        match self {
            Etage::Echo => "écho",
            Etage::Bruit => "bruit",
            Etage::Gain => "gain automatique",
            Etage::Encodage => "encodage",
            Etage::Mixage => "mixage",
            Etage::Decodage => "décodage",
        }
    }

    /// Clé du journal `FERROCORD_PERF` (`audio.mcycles.<étage>`).
    pub fn cle(self) -> &'static str {
        match self {
            Etage::Echo => "audio.mcycles.echo",
            Etage::Bruit => "audio.mcycles.bruit",
            Etage::Gain => "audio.mcycles.gain",
            Etage::Encodage => "audio.mcycles.encodage",
            Etage::Mixage => "audio.mcycles.mixage",
            Etage::Decodage => "audio.mcycles.decodage",
        }
    }
}

pub const NB_ETAGES: usize = Etage::TOUS.len();

/// Cycles du processeur dépensés par chaque étage, sur le fil qui l'exécute
/// (`QueryThreadCycleTime`, jamais le temps de fil de Windows : il sous-estime
/// le travail calé sur l'horloge de l'écran). Les cumuls ne sont jamais remis
/// à zéro : chaque lecteur (ligne de santé, journal de performance) garde le
/// point où il s'est arrêté.
pub struct Etages {
    total: [AtomicU64; NB_ETAGES],
    /// Plus grand coût d'un seul passage depuis la dernière ligne.
    pire: [AtomicU64; NB_ETAGES],
    /// Cumul déjà dit par la ligne de santé.
    dit: [AtomicU64; NB_ETAGES],
}

impl Etages {
    pub const fn new() -> Self {
        Self { total: [const { AtomicU64::new(0) }; NB_ETAGES], pire: [const { AtomicU64::new(0) }; NB_ETAGES], dit: [const { AtomicU64::new(0) }; NB_ETAGES] }
    }

    /// Note un passage de l'étage, qui a coûté `cycles`.
    pub fn noter(&self, e: Etage, cycles: u64) {
        self.total[e as usize].fetch_add(cycles, Ordering::Relaxed);
        self.pire[e as usize].fetch_max(cycles, Ordering::Relaxed);
    }

    /// Cumul des cycles de l'étage depuis le début du processus.
    pub fn cumul(&self, e: Etage) -> u64 {
        self.total[e as usize].load(Ordering::Relaxed)
    }

    /// Dit le coût depuis la dernière ligne, en millions de cycles, avec le
    /// pire passage ; `None` si aucun étage n'a travaillé.
    pub fn vider(&self) -> Option<String> {
        let mut parts = Vec::new();
        for e in Etage::TOUS {
            let i = e as usize;
            let total = self.total[i].load(Ordering::Relaxed);
            let delta = total.saturating_sub(self.dit[i].swap(total, Ordering::Relaxed));
            let pire = self.pire[i].swap(0, Ordering::Relaxed);
            if delta > 0 {
                parts.push(format!("{} {:.1} M (pire {:.2} M)", e.libelle(), delta as f64 / 1e6, pire as f64 / 1e6));
            }
        }
        (!parts.is_empty()).then(|| format!("cycles par étage : {}", parts.join(" ; ")))
    }

    /// Pour le journal de performance : le cumul de chaque étage depuis le
    /// relevé précédent (`vu`, tenu par l'appelant), en millions de cycles.
    pub fn releve(&self, vu: &mut [u64; NB_ETAGES]) -> Vec<(&'static str, f64)> {
        let mut out = Vec::new();
        for e in Etage::TOUS {
            let total = self.cumul(e);
            let delta = total.saturating_sub(std::mem::replace(&mut vu[e as usize], total));
            if delta > 0 {
                out.push((e.cle(), delta as f64 / 1e6));
            }
        }
        out
    }
}

impl Default for Etages {
    fn default() -> Self {
        Self::new()
    }
}

/// Cycles consommés par le fil courant depuis son démarrage (0 si le système
/// ne les donne pas).
#[cfg(windows)]
pub fn cycles() -> u64 {
    use windows::Win32::System::Threading::GetCurrentThread;
    use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let mut c = 0u64;
    // SAFETY : le pseudo-descripteur du fil courant est toujours valide et
    // `c` est une variable locale.
    let _ = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut c) };
    c
}

#[cfg(not(windows))]
pub fn cycles() -> u64 {
    0
}

/// Point de départ d'une mesure de cycles (voir [`noter`]).
pub fn chronometre() -> u64 {
    cycles()
}

/// Note dans [`SANTE`] ce que l'étage a coûté depuis `depuis`.
pub fn noter(e: Etage, depuis: u64) {
    SANTE.etages.noter(e, cycles().saturating_sub(depuis));
}

/// Écrit au journal la ligne de santé, toutes les [`INTERVALLE`].
pub struct Rapporteur {
    prochain: Instant,
}

impl Rapporteur {
    pub fn new(now: Instant) -> Self {
        Self { prochain: now + INTERVALLE }
    }

    /// À appeler à chaque tour de boucle : un simple test d'horloge tant que
    /// l'échéance n'est pas venue. Rend la ligne due, s'il y en a une.
    pub fn echeance(&mut self, now: Instant, c: &Compteurs) -> Option<String> {
        if now < self.prochain {
            return None;
        }
        self.prochain = now + INTERVALLE;
        c.vider()
    }

    /// Appel de la boucle de connexion : écrit la ligne si elle est due.
    pub fn tick(&mut self, now: Instant, etiquette: &str) {
        if let Some(l) = self.echeance(now, &SANTE) {
            crate::sharelog::line(format_args!("{etiquette} : santé : {l}"));
        }
        // Repli du traitement du micro : une ligne, une seule fois par cause
        // (dite ici, jamais depuis le fil audio).
        if let Some(c) = crate::audio::dsp::webrtc::cause_a_journaliser() {
            crate::sharelog::line(format_args!("{etiquette} : {c}"));
        }
    }
}

/// Dernière ligne, à la fin de l'appel.
pub fn fin_d_appel(etiquette: &str) {
    if let Some(l) = SANTE.vider() {
        crate::sharelog::line(format_args!("{etiquette} : santé en fin d'appel : {l}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deux_vidages_ne_rendent_pas_le_meme_jeu() {
        let c = Compteurs::new();
        Compteurs::incr(&c.paquets_recus);
        let mut a = Rapporteur::new(Instant::now());
        let mut b = Rapporteur::new(Instant::now());
        let t = Instant::now() + INTERVALLE * 2;
        assert!(a.echeance(t, &c).is_some());
        assert_eq!(b.echeance(t, &c), None);
    }

    #[test]
    fn rien_d_ecrit_quand_tout_est_nul() {
        let c = Compteurs::new();
        assert_eq!(c.vider(), None);
        let mut r = Rapporteur::new(Instant::now());
        assert_eq!(r.echeance(Instant::now() + INTERVALLE * 2, &c), None);
    }

    #[test]
    fn les_compteurs_sont_vides_en_un_seul_resume() {
        let c = Compteurs::new();
        Compteurs::incr(&c.envois_refuses);
        Compteurs::incr(&c.envois_refuses);
        c.retard_tour(Duration::from_millis(40));
        c.retard_tour(Duration::from_millis(15));
        let l = c.vider().expect("un compteur a bougé");
        assert!(l.contains("envois UDP refusés 2"), "{l}");
        assert!(l.contains("pire durée de traitement d'un tour (ms) 40"), "{l}");
        assert!(!l.contains("WebSocket"), "un compteur nul n'est pas dit : {l}");
        assert_eq!(c.vider(), None, "tout est remis à zéro");
    }

    #[test]
    fn les_compteurs_du_son_sont_dits_dans_la_meme_ligne() {
        let c = Compteurs::new();
        Compteurs::ajoute(&c.pertes_masquees, 3);
        Compteurs::ajoute(&c.rognages, 2);
        Compteurs::ajoute(&c.manques_lecture, 0);
        Compteurs::incr(&c.micro_perdues);
        c.ecart_rappel(Duration::from_millis(35));
        c.ecart_rappel(Duration::from_millis(12));
        c.etages.noter(Etage::Mixage, 2_500_000);
        c.etages.noter(Etage::Mixage, 500_000);
        let l = c.vider().expect("des compteurs ont bougé");
        for attendu in ["pertes masquées 3", "trames rognées 2", "trames de micro perdues 1", "pire écart entre deux rappels (ms) 35", "mixage 3.0 M (pire 2.50 M)"] {
            assert!(l.contains(attendu), "{attendu} manque : {l}");
        }
        assert!(!l.contains("manques de lecture") && !l.contains("décodage"), "un compteur nul n'est pas dit : {l}");
        assert_eq!(c.vider(), None, "tout est remis à zéro, étages compris");
    }

    #[test]
    fn le_releve_de_performance_garde_son_propre_point() {
        let e = Etages::new();
        e.noter(Etage::Echo, 4_000_000);
        let mut vu = [0; NB_ETAGES];
        assert_eq!(e.releve(&mut vu), vec![("audio.mcycles.echo", 4.0)]);
        assert!(e.releve(&mut vu).is_empty());
        // La ligne de santé n'a pas touché au cumul.
        assert_eq!(e.cumul(Etage::Echo), 4_000_000);
        e.noter(Etage::Echo, 1_000_000);
        assert_eq!(e.releve(&mut vu), vec![("audio.mcycles.echo", 1.0)]);
    }

    #[cfg(windows)]
    #[test]
    fn les_cycles_du_fil_avancent_avec_le_travail() {
        let t = chronometre();
        let mut x = 0u64;
        for i in 0..2_000_000u64 {
            x = std::hint::black_box(x.wrapping_add(i * i));
        }
        assert!(x > 0 && cycles() > t, "les cycles n'ont pas avancé");
    }

    #[test]
    fn le_rapporteur_attend_son_echeance() {
        let c = Compteurs::new();
        Compteurs::incr(&c.paquets_recus);
        let t0 = Instant::now();
        let mut r = Rapporteur::new(t0);
        assert_eq!(r.echeance(t0 + Duration::from_secs(29), &c), None);
        assert!(r.echeance(t0 + Duration::from_secs(31), &c).is_some());
        Compteurs::incr(&c.paquets_recus);
        assert_eq!(r.echeance(t0 + Duration::from_secs(40), &c), None, "prochaine échéance 30 s plus tard");
    }
}
