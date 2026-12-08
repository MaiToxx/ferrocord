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

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Intervalle entre deux lignes du journal (si un compteur a bougé).
pub const INTERVALLE: Duration = Duration::from_secs(30);

/// Déclare un jeu de compteurs `AtomicU32` avec leur libellé français.
macro_rules! compteurs {
    ($( $(#[$doc:meta])* $nom:ident : $libelle:literal ),+ $(,)?) => {
        /// Les compteurs d'un appel (voir [`SANTE`] pour le jeu partagé).
        pub struct Compteurs {
            $( $(#[$doc])* pub $nom: AtomicU32, )+
        }

        impl Compteurs {
            pub const fn new() -> Self {
                Self { $( $nom: AtomicU32::new(0), )+ }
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
