// Adapté de Serein (crates/discord-voice/src/video.rs, Pacer), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

//! Étalement des paquets vidéo hors de la boucle de connexion.
//!
//! Une grosse image clé (plusieurs centaines de paquets) ne part pas d'un
//! trait, et la boucle de connexion ne dort pas pour l'étaler : les paquets
//! attendent ici, la boucle en retire ce que le crédit permet puis arme une
//! échéance ([`Pacer::deadline`]) ; entre-temps elle lit l'UDP (NACK, son
//! reçu) et le WebSocket (battement). Les retransmissions passent par la même
//! file, sur une part réservée du débit (le « crédit de réparation »), pour
//! qu'une demande de plusieurs centaines de paquets ne parte pas d'un coup
//! non plus.
//!
//! Tout est piloté par l'heure passée en argument : aucun appel à l'horloge
//! dans les calculs, que les essais simulent.

use super::send::RtpOut;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

/// Octets de crédit d'une image neuve avant la première attente : ce qui part
/// d'un trait (une image courante tient dedans).
pub const INITIAL_BURST: f64 = 48_000.0;
/// Plus longue durée comptée à un réveil : une minuterie grossière (15,6 ms
/// sous Windows) ou une tâche en retard envoie proportionnellement plus au
/// réveil suivant au lieu de perdre du temps.
pub const MAX_CATCH_UP: Duration = Duration::from_millis(100);
/// Une file qui n'avance plus depuis ce temps est abandonnée.
pub const STALL: Duration = Duration::from_millis(500);
/// Part du débit d'étalement réservée aux retransmissions.
const REPAIR_SHARE: f64 = 0.20;
/// Crédit de réparation gardé au plus, en octets : environ une demi-douzaine
/// de paquets d'un trait, jamais une rafale de centaines.
pub const REPAIR_CAP: f64 = 8_000.0;
/// Retransmissions gardées en attente au plus ; au-delà, les nouvelles sont jetées
/// (le récepteur redemandera).
pub const MAX_REPAIRS: usize = 512;
/// Surcoût compté par paquet en plus de sa charge : en-tête RTP, extension,
/// étiquette et fin de nonce du chiffrement de transport.
const OVERHEAD: usize = 40;
/// Plus grande attente entre deux réveils, plus petite.
const MAX_WAIT: Duration = Duration::from_millis(100);
const MIN_WAIT: Duration = Duration::from_millis(1);

fn cost(p: &RtpOut) -> f64 {
    (p.payload.len() + OVERHEAD) as f64
}

/// File d'envoi étalée des paquets vidéo d'une connexion.
pub struct Pacer {
    media: VecDeque<RtpOut>,
    /// Coût total des paquets d'image en attente (tenu à jour avec `media`).
    media_cost: f64,
    repairs: VecDeque<RtpOut>,
    credit: f64,
    repair_credit: f64,
    updated: Instant,
    progress: Instant,
    deadline: Instant,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl Pacer {
    pub fn new(now: Instant) -> Self {
        Pacer { media: VecDeque::new(), media_cost: 0.0, repairs: VecDeque::new(), credit: INITIAL_BURST, repair_credit: 0.0, updated: now, progress: now, deadline: now }
    }

    /// Rien à envoyer.
    pub fn is_empty(&self) -> bool {
        self.media.is_empty() && self.repairs.is_empty()
    }

    /// Prochain réveil nécessaire (`None` : file vide, rien à armer).
    pub fn deadline(&self) -> Option<Instant> {
        (!self.is_empty()).then_some(self.deadline)
    }

    /// La file n'a rien laissé partir depuis [`STALL`] : la liaison ne suit plus.
    pub fn stalled(&self, now: Instant) -> bool {
        !self.is_empty() && now.saturating_duration_since(self.progress) >= STALL
    }

    /// Jette tout ce qui attend. Rend `true` si des paquets d'image sont jetés
    /// (le flux est coupé) ; jeter seulement des renvois ne coupe rien.
    pub fn clear(&mut self) -> bool {
        let media = !self.media.is_empty();
        self.media.clear();
        self.media_cost = 0.0;
        self.repairs.clear();
        media
    }

    /// Octets d'image en attente.
    fn backlog(&self) -> f64 {
        self.media_cost
    }

    /// Fin d'un repos : le temps passé sans rien à envoyer rend du crédit au
    /// débit d'étalement, jusqu'à l'avance d'une image neuve (voir `INITIAL_BURST`).
    fn wake(&mut self, now: Instant, rate: f64) {
        let idle = now.saturating_duration_since(self.updated).as_secs_f64();
        self.credit = (self.credit + idle * rate).min(INITIAL_BURST);
        self.updated = now;
        self.progress = now;
    }

    /// Met en file les paquets d'une image, après ceux de la précédente si elle
    /// n'est pas finie (la précédente est vidée d'abord, au rythme de rattrapage).
    /// `rate` : octets par seconde d'étalement.
    ///
    /// Si ce qui attend déjà représente plus d'une seconde d'envoi, tout est
    /// abandonné : les images suivantes ne se décodent pas sans celles qu'on
    /// jette. Rend `true` dans ce cas ; la nouvelle image n'est gardée que si
    /// c'est une image clé (`keyframe`), qui repart de zéro.
    pub fn queue(&mut self, packets: Vec<RtpOut>, now: Instant, rate: u64, keyframe: bool) -> bool {
        let rate = rate.max(1) as f64;
        let idle = self.media.is_empty();
        let abandoned = !idle && self.backlog() > rate;
        if abandoned {
            self.media.clear();
            self.media_cost = 0.0;
        }
        if abandoned && !keyframe {
            return true;
        }
        if self.is_empty() {
            // Le temps au repos ne se met pas en réserve au-delà de l'avance
            // d'une image neuve.
            self.wake(now, rate);
        }
        self.media_cost += packets.iter().map(cost).sum::<f64>();
        self.media.extend(packets);
        self.deadline = now;
        abandoned
    }

    /// Met en file des retransmissions (déjà plafonnées par demande). Rend le
    /// nombre de paquets réellement gardés.
    pub fn queue_repairs(&mut self, packets: impl IntoIterator<Item = RtpOut>, now: Instant, rate: u64) -> usize {
        if self.is_empty() {
            self.wake(now, rate.max(1) as f64);
        }
        let room = MAX_REPAIRS.saturating_sub(self.repairs.len());
        let before = self.repairs.len();
        self.repairs.extend(packets.into_iter().take(room));
        self.deadline = now;
        self.repairs.len() - before
    }

    fn refill(&mut self, now: Instant, rate: f64) {
        let elapsed = now.saturating_duration_since(self.updated).min(MAX_CATCH_UP).as_secs_f64();
        self.updated = now;
        let added = elapsed * rate;
        // Seau de 5 ms sur une minuterie précise ; un réveil tardif dépense ce qu'il a gagné.
        let limit = (rate * 0.005).max(INITIAL_BURST).max(added);
        self.credit = (self.credit + added).min(limit);
        self.repair_credit = (self.repair_credit + elapsed * rate * REPAIR_SHARE).min(REPAIR_CAP);
    }

    /// Paquets qui peuvent partir maintenant ; arme l'échéance du suivant.
    /// Les retransmissions passent d'abord, sur leur crédit propre et sur le
    /// crédit commun.
    pub fn next_batch(&mut self, now: Instant, rate: u64) -> Vec<RtpOut> {
        let rate = rate.max(1) as f64;
        self.refill(now, rate);
        let mut out = Vec::new();
        while let Some(p) = self.repairs.front() {
            let c = cost(p);
            if c > self.repair_credit || c > self.credit {
                break;
            }
            self.repair_credit -= c;
            self.credit -= c;
            out.extend(self.repairs.pop_front());
        }
        while let Some(p) = self.media.front() {
            let c = cost(p);
            if c > self.credit {
                break;
            }
            self.credit -= c;
            self.media_cost -= c;
            out.extend(self.media.pop_front());
        }
        if self.media.is_empty() {
            self.media_cost = 0.0;
        }
        if !out.is_empty() {
            self.progress = now;
        }
        // Attente jusqu'à ce que le prochain paquet (image, sinon réparation) soit payable.
        let mut wait = 0.0f64;
        if let Some(p) = self.media.front() {
            wait = wait.max((cost(p) - self.credit) / rate);
        }
        if let Some(p) = self.repairs.front() {
            wait = wait.max(((cost(p) - self.repair_credit) / (rate * REPAIR_SHARE)).max((cost(p) - self.credit) / rate));
        }
        self.deadline = now + Duration::from_secs_f64(wait.clamp(0.0, MAX_WAIT.as_secs_f64())).max(MIN_WAIT);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::voice::rtp;

    fn pkt(n: usize) -> RtpOut {
        RtpOut { header: [0; rtp::HEADER_LEN], payload: vec![0; n] }
    }

    fn frame(n: usize, len: usize) -> Vec<RtpOut> {
        (0..n).map(|_| pkt(len)).collect()
    }

    const RATE: u64 = 1_000_000;

    /// Fait tourner la file jusqu'à ce qu'elle soit vide sur une horloge simulée ;
    /// rend (paquets envoyés, temps écoulé).
    fn drain(p: &mut Pacer, t0: Instant, rate: u64) -> (usize, Duration) {
        let mut now = t0;
        let mut sent = 0;
        for _ in 0..100_000 {
            sent += p.next_batch(now, rate).len();
            match p.deadline() {
                Some(d) => now = d.max(now),
                None => break,
            }
        }
        (sent, now - t0)
    }

    #[test]
    fn credit_initial_part_d_un_trait() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        assert!(!p.queue(frame(20, 1_000), t0, RATE, true));
        // 20 paquets de 1 040 octets : 20 800 octets, sous le crédit initial.
        assert_eq!(p.next_batch(t0, RATE).len(), 20);
        assert!(p.is_empty());
        assert_eq!(p.deadline(), None, "rien à armer");
    }

    #[test]
    fn deux_images_courantes_partent_chacune_entiere() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        // 40 paquets de 1 000 octets : 41,6 Ko, sous l'avance de 48 Ko.
        p.queue(frame(40, 1_000), t0, RATE, true);
        assert_eq!(p.next_batch(t0, RATE).len(), 40);
        // 100 ms de repos à 1 Mo/s rendent l'avance : la suivante part d'un trait aussi.
        let t1 = t0 + Duration::from_millis(100);
        p.queue(frame(40, 1_000), t1, RATE, false);
        assert_eq!(p.next_batch(t1, RATE).len(), 40, "l'avance est rendue après le repos");
        assert!(p.is_empty());
    }

    #[test]
    fn clear_dit_si_des_images_sont_jetees() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue_repairs(frame(3, 100), t0, RATE);
        assert!(!p.clear(), "seulement des renvois");
        p.queue(frame(3, 100), t0, RATE, true);
        assert!(p.clear());
        assert!(p.is_empty());
    }

    #[test]
    fn grosse_image_videe_au_debit_prevu() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        // 1 000 paquets de 1 000 octets : 1,04 Mo à 1 Mo/s.
        p.queue(frame(1_000, 1_000), t0, u64::MAX / 2, true);
        let first = p.next_batch(t0, RATE).len();
        assert!((40..=50).contains(&first), "crédit initial seul : {first}");
        let (rest, took) = drain(&mut p, t0, RATE);
        assert_eq!(first + rest, 1_000);
        let s = took.as_secs_f64();
        assert!((0.9..1.15).contains(&s), "1,04 Mo à 1 Mo/s avec 48 Ko d'avance : {s} s");
    }

    #[test]
    fn rattrapage_borne_apres_un_reveil_tardif() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue(frame(1_000, 1_000), t0, RATE, true);
        p.next_batch(t0, RATE);
        // Réveil 2 s plus tard : on ne rattrape que 100 ms (100 Ko), pas 2 s.
        let late = p.next_batch(t0 + Duration::from_secs(2), RATE).len();
        assert!((90..=105).contains(&late), "rattrapage borné : {late}");
    }

    #[test]
    fn le_repos_ne_fait_pas_de_reserve() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue(frame(5, 1_000), t0, RATE, true);
        p.next_batch(t0, RATE);
        // Une image 10 s plus tard n'a pas dix secondes de crédit.
        let t1 = t0 + Duration::from_secs(10);
        p.queue(frame(1_000, 1_000), t1, RATE, true);
        let n = p.next_batch(t1, RATE).len();
        assert!(n <= 50, "seule l'avance initiale : {n}");
    }

    #[test]
    fn reparations_a_part_et_etalees() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        // 300 renvois demandés d'un coup : jamais plus que le crédit de réparation par intervalle.
        assert_eq!(p.queue_repairs(frame(300, 1_000), t0, RATE), 300);
        let mut now = t0;
        let mut sent = 0usize;
        let mut worst = 0usize;
        while !p.is_empty() && now - t0 < Duration::from_secs(10) {
            let n = p.next_batch(now, RATE).len();
            // Au réveil, l'intervalle écoulé donne 20 % du débit, plus le crédit gardé.
            worst = worst.max(n);
            sent += n;
            now = p.deadline().unwrap_or(now).max(now);
        }
        assert_eq!(sent, 300);
        assert!(worst * 1_040 <= REPAIR_CAP as usize + 1_040, "rafale de renvois : {worst} paquets");
        // 300 Ko de renvois à 200 Ko/s : environ 1,5 s, pas d'un trait.
        assert!((1.2..1.9).contains(&(now - t0).as_secs_f64()), "{:?}", now - t0);
    }

    #[test]
    fn reparations_bornees_en_attente() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        assert_eq!(p.queue_repairs(frame(400, 100), t0, RATE), 400);
        assert_eq!(p.queue_repairs(frame(400, 100), t0, RATE), MAX_REPAIRS - 400);
        assert_eq!(p.queue_repairs(frame(1, 100), t0, RATE), 0);
    }

    #[test]
    fn reparations_ne_privent_pas_l_image() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue(frame(1_000, 1_000), t0, RATE, true);
        p.queue_repairs(frame(200, 1_000), t0, RATE);
        let (sent, took) = drain(&mut p, t0, RATE);
        assert_eq!(sent, 1_200);
        // 1,25 Mo à 1 Mo/s moins l'avance : l'image n'attend pas la fin des renvois.
        assert!(took.as_secs_f64() < 1.4, "{took:?}");
    }

    #[test]
    fn file_bloquee_plus_de_500_ms_abandonnee() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue(frame(1_000, 1_000), t0, RATE, true);
        p.next_batch(t0, RATE);
        assert!(!p.stalled(t0 + Duration::from_millis(499)));
        assert!(p.stalled(t0 + Duration::from_millis(500)));
        // Un envoi remet le compteur à zéro.
        p.next_batch(t0 + Duration::from_millis(600), RATE);
        assert!(!p.stalled(t0 + Duration::from_millis(900)));
        p.clear();
        assert!(!p.stalled(t0 + Duration::from_secs(9)), "file vide : rien ne bloque");
    }

    #[test]
    fn image_suivante_apres_la_precedente() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        let mut a = frame(100, 1_000);
        a[0].payload[0] = 1;
        let mut b = frame(10, 1_000);
        b[0].payload[0] = 2;
        p.queue(a, t0, RATE, true);
        assert!(!p.queue(b, t0, RATE, false), "104 Ko en attente : sous une seconde");
        let mut order = Vec::new();
        let mut now = t0;
        while !p.is_empty() {
            order.extend(p.next_batch(now, RATE).into_iter().map(|x| x.payload[0]));
            now = p.deadline().unwrap_or(now).max(now);
        }
        assert_eq!(order.len(), 110);
        assert_eq!(order.iter().position(|v| *v == 1), Some(0));
        assert_eq!(order.iter().position(|v| *v == 2), Some(100), "la nouvelle image après l'ancienne");
    }

    #[test]
    fn retard_de_plus_d_une_seconde_abandonne_et_garde_une_image_cle() {
        let t0 = Instant::now();
        let mut p = Pacer::new(t0);
        p.queue(frame(2_000, 1_000), t0, RATE, true);
        // Plus d'une seconde d'envoi en attente : l'image delta qui arrive est jetée avec le reste.
        assert!(p.queue(frame(5, 1_000), t0, RATE, false));
        assert!(p.is_empty());
        p.queue(frame(2_000, 1_000), t0, RATE, true);
        // Une image clé repart de zéro : l'ancien est jeté, elle est gardée.
        assert!(p.queue(frame(5, 1_000), t0, RATE, true));
        assert_eq!(drain(&mut p, t0, RATE).0, 5);
    }
}
