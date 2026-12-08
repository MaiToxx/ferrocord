//! Retours du spectateur : ce que le client dit à ceux dont il reçoit la
//! vidéo, pour qu'ils règlent leur débit sur ce qui arrive vraiment.
//!
//! - rapports de réception (RR, RFC 3550 6.4.2) par source regardée : pertes
//!   cumulées et fraction, plus haut numéro étendu, gigue, LSR et DLSR tirés
//!   des rapports d'émetteur reçus ; un par seconde ;
//! - retour de transport (TWCC, voir `transport_feedback`) : au plus deux
//!   rapports toutes les 100 ms.
//!
//! Rien ne part tant qu'aucun paquet n'est arrivé, et ces retours ne servent
//! pas à régler notre propre débit.
//!
//! Adapté de Serein (crates/discord-voice/src/video_feedback.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use std::time::{Duration, Instant};

use super::transport_feedback::TransportFeedback;

/// Sources suivies au plus (borne le rapport comme la mémoire).
pub const MAX_SOURCES: usize = 16;
/// Cadence des rapports de réception.
pub const RR_EVERY: Duration = Duration::from_secs(1);
/// Cadence des retours de transport.
pub const TWCC_EVERY: Duration = Duration::from_millis(100);
/// Rapports de transport au plus par échéance.
const TWCC_PER_TICK: usize = 2;
/// Horloge de la vidéo, en Hz.
const CLOCK: u128 = 90_000;

struct Source {
    ssrc: u32,
    base: u16,
    max: u16,
    cycles: u64,
    bad_sequence: u32,
    received: u64,
    expected_prior: u64,
    received_prior: u64,
    transit: Option<u32>,
    jitter: f64,
    /// Milieu de l'heure NTP du dernier rapport d'émetteur reçu, et son arrivée.
    sender_report: Option<(u32, Instant)>,
}

impl Source {
    fn new(ssrc: u32, sequence: u16) -> Self {
        Self {
            ssrc,
            base: sequence,
            max: sequence,
            cycles: 0,
            bad_sequence: 65_537,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            transit: None,
            jitter: 0.0,
            sender_report: None,
        }
    }

    fn receive(&mut self, sequence: u16, timestamp: u32, arrival: u32) {
        // RFC 3550 annexe A.1 : le retour à zéro et le désordre sont admis, un
        // grand saut doit être confirmé par le paquet suivant avant de
        // repartir sur une nouvelle période.
        let delta = sequence.wrapping_sub(self.max);
        if delta < 3000 {
            if sequence < self.max {
                self.cycles += 65_536;
            }
            self.max = sequence;
        } else if u32::from(delta) <= 65_536 - 100 {
            if u32::from(sequence) != self.bad_sequence {
                self.bad_sequence = u32::from(sequence.wrapping_add(1));
                return;
            }
            let sender_report = self.sender_report;
            *self = Self::new(self.ssrc, sequence);
            self.sender_report = sender_report;
        }
        self.received += 1;
        let transit = arrival.wrapping_sub(timestamp);
        if let Some(previous) = self.transit {
            let delta = (transit.wrapping_sub(previous) as i32).unsigned_abs();
            self.jitter += (f64::from(delta) - self.jitter) / 16.0;
        }
        self.transit = Some(transit);
    }

    fn report(&mut self, now: Instant, body: &mut Vec<u8>) {
        let highest = self.cycles + u64::from(self.max);
        let expected = highest - u64::from(self.base) + 1;
        let lost = i128::from(expected) - i128::from(self.received);
        let interval = expected - self.expected_prior;
        let interval_lost = i128::from(interval) - i128::from(self.received - self.received_prior);
        let fraction = if interval == 0 || interval_lost <= 0 { 0 } else { ((interval_lost * 256 / i128::from(interval)).min(255)) as u32 };
        self.expected_prior = expected;
        self.received_prior = self.received;
        let loss = (fraction << 24) | ((lost.clamp(-8_388_608, 8_388_607) as i32 as u32) & 0x00ff_ffff);
        // DLSR : temps écoulé depuis le dernier rapport d'émetteur, en 1/65536 s.
        let (lsr, delay) = self.sender_report.map_or((0, 0), |(lsr, at)| {
            let delay = now.saturating_duration_since(at).as_micros().saturating_mul(65_536) / 1_000_000;
            (lsr, delay.min(u128::from(u32::MAX)) as u32)
        });
        for word in [self.ssrc, loss, highest as u32, self.jitter as u32, lsr, delay] {
            body.extend_from_slice(&word.to_be_bytes());
        }
    }
}

/// Compteurs de réception des sources vidéo regardées.
pub struct ReceiveReports {
    started: Instant,
    sources: Vec<Source>,
    /// Un paquet est arrivé depuis le dernier rapport.
    fresh: bool,
}

impl ReceiveReports {
    pub fn new(now: Instant) -> Self {
        Self { started: now, sources: Vec::new(), fresh: false }
    }

    /// Ne garde que les sources que `keep` accepte (flux retirés).
    pub fn retain(&mut self, mut keep: impl FnMut(u32) -> bool) {
        self.sources.retain(|source| keep(source.ssrc));
    }

    pub fn receive(&mut self, ssrc: u32, sequence: u16, timestamp: u32, now: Instant) {
        let index = match self.sources.iter().position(|source| source.ssrc == ssrc) {
            Some(index) => index,
            None if ssrc != 0 && self.sources.len() < MAX_SOURCES => {
                self.sources.push(Source::new(ssrc, sequence));
                self.sources.len() - 1
            }
            None => return,
        };
        let arrival = (now.saturating_duration_since(self.started).as_nanos() * CLOCK / 1_000_000_000) as u32;
        self.sources[index].receive(sequence, timestamp, arrival);
        self.fresh = true;
    }

    /// Rapports d'émetteur d'un RTCP composé reçu (en clair) : retient le
    /// milieu de leur heure NTP (LSR) et l'instant d'arrivée pour le DLSR. Un
    /// composé tronqué ou mal formé n'est pas pris en compte du tout.
    pub fn sender_reports(&mut self, mut packet: &[u8], now: Instant) {
        let mut clocks = Vec::new();
        while !packet.is_empty() {
            if packet.len() < 8 || packet[0] >> 6 != 2 {
                return;
            }
            let size = (usize::from(u16::from_be_bytes([packet[2], packet[3]])) + 1) * 4;
            if size > packet.len() {
                return;
            }
            if packet[1] == 200 {
                if size < 28 + usize::from(packet[0] & 31) * 24 {
                    return;
                }
                let ssrc = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
                let lsr = u32::from_be_bytes([packet[10], packet[11], packet[12], packet[13]]);
                if clocks.len() < MAX_SOURCES * 2 {
                    clocks.push((ssrc, lsr));
                }
            }
            packet = &packet[size..];
        }
        for (ssrc, lsr) in clocks {
            if let Some(source) = self.sources.iter_mut().find(|source| source.ssrc == ssrc) {
                source.sender_report = Some((lsr, now));
            }
        }
    }

    /// Rapport de réception (paquet RTCP en clair), s'il est arrivé quelque
    /// chose depuis le dernier.
    pub fn report(&mut self, sender: u32, now: Instant) -> Option<Vec<u8>> {
        if !self.fresh || self.sources.is_empty() {
            return None;
        }
        self.fresh = false;
        let mut packet = vec![0x80 | self.sources.len() as u8, 201, 0, 0];
        packet.extend_from_slice(&sender.to_be_bytes());
        for source in &mut self.sources {
            source.report(now, &mut packet);
        }
        let words = (packet.len() / 4 - 1) as u16;
        packet[2..4].copy_from_slice(&words.to_be_bytes());
        Some(packet)
    }
}

/// Retours à émettre pour la vidéo reçue ; l'état naît au premier paquet.
#[derive(Default)]
pub struct Retours {
    twcc: Option<TransportFeedback>,
    rr: Option<ReceiveReports>,
    rr_at: Option<Instant>,
    twcc_at: Option<Instant>,
}

impl Retours {
    /// Paquet authentifié portant ce numéro d'extension 5, de n'importe quel média.
    pub fn transport(&mut self, sequence: u16, now: Instant) {
        self.twcc.get_or_insert_with(|| TransportFeedback::new(now)).receive(sequence, now);
        self.twcc_at.get_or_insert(now);
    }

    /// Paquet vidéo de la source `ssrc` (les renvois RTX n'y comptent pas).
    pub fn media(&mut self, ssrc: u32, sequence: u16, timestamp: u32, now: Instant) {
        self.rr.get_or_insert_with(|| ReceiveReports::new(now)).receive(ssrc, sequence, timestamp, now);
        self.rr_at.get_or_insert(now);
    }

    /// RTCP reçu en clair : ses rapports d'émetteur nourrissent LSR et DLSR.
    pub fn on_rtcp(&mut self, plain: &[u8], now: Instant) {
        if let Some(rr) = self.rr.as_mut() {
            rr.sender_reports(plain, now);
        }
    }

    /// Retours dus à `now` (RTCP en clair), `sender` : notre SSRC ; `live` :
    /// les sources encore regardées.
    pub fn due(&mut self, sender: u32, now: Instant, live: impl FnMut(u32) -> bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if let Some(rr) = self.rr.as_mut() {
            rr.retain(live);
            if self.rr_at.is_some_and(|t| now.saturating_duration_since(t) >= RR_EVERY)
                && let Some(p) = rr.report(sender, now)
            {
                self.rr_at = Some(now);
                out.push(p);
            }
        }
        if let Some(twcc) = self.twcc.as_mut()
            && self.twcc_at.is_some_and(|t| now.saturating_duration_since(t) >= TWCC_EVERY)
        {
            self.twcc_at = Some(now);
            for _ in 0..TWCC_PER_TICK {
                match twcc.report(sender, now) {
                    Some(p) => out.push(p),
                    None => break,
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(packet: &[u8]) -> Vec<u32> {
        packet.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect()
    }

    #[test]
    fn pertes_desordre_retour_a_zero_et_intervalles_recuperes() {
        let now = Instant::now();
        let mut reports = ReceiveReports::new(now);
        for seq in [65_534, 65_535, 1] {
            reports.receive(42, seq, 100, now);
        }
        let packet = reports.report(9, now).unwrap();
        assert_eq!(&packet[..8], &[0x81, 201, 0, 7, 0, 0, 0, 9]);
        // Un manquant sur quatre attendus : 64/256, une perte cumulée, plus haut numéro étendu.
        assert_eq!(words(&packet[8..]), vec![42, (64 << 24) | 1, 65_537, 0, 0, 0]);
        // Le paquet en retard comble le trou : plus de perte dans l'intervalle.
        reports.receive(42, 0, 100, now);
        let packet = reports.report(9, now).unwrap();
        assert_eq!(words(&packet[8..])[1], 0);
        // Un doublon rend le cumul négatif, borné sur 24 bits.
        reports.receive(42, 1, 100, now);
        let packet = reports.report(9, now).unwrap();
        assert_eq!(words(&packet[8..])[1], 0x00ff_ffff);
        // Un grand saut isolé n'est pas pris pour la suite, confirmé il l'est.
        reports.receive(42, 30_000, 100, now);
        let packet = reports.report(9, now).unwrap();
        assert_eq!(words(&packet[8..])[2], 65_537);
        reports.receive(42, 30_001, 100, now);
        let packet = reports.report(9, now).unwrap();
        assert_eq!(words(&packet[8..])[1..3], [0, 30_001]);
    }

    #[test]
    fn gigue_sur_une_suite_connue() {
        let now = Instant::now();
        let mut reports = ReceiveReports::new(now);
        // Paquets cadencés à 90 kHz sans écart : gigue nulle. Un retard de 20 ms
        // (1 800 unités) l'élève de 1 800 / 16, arrondi vers le bas.
        reports.receive(7, 1, 0, now);
        reports.receive(7, 2, 9_000, now + Duration::from_millis(100));
        assert_eq!(words(&reports.report(9, now).unwrap()[8..])[3], 0);
        reports.receive(7, 3, 18_000, now + Duration::from_millis(220));
        assert_eq!(words(&reports.report(9, now).unwrap()[8..])[3], 112);
    }

    #[test]
    fn horloge_d_emetteur_lsr_et_dlsr_a_partir_d_un_composé_valide() {
        let now = Instant::now();
        let mut reports = ReceiveReports::new(now);
        reports.receive(42, 100, 0, now);
        reports.receive(42, 101, 900, now + Duration::from_millis(20));
        let mut sr = vec![0x80, 200, 0, 6, 0, 0, 0, 42];
        sr.extend_from_slice(&[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0]);
        sr.resize(28, 0);
        let mut malformed = sr.clone();
        malformed.push(0);
        reports.sender_reports(&malformed, now);
        assert_eq!(words(&reports.report(9, now).unwrap()[8..])[4..], [0, 0]);
        reports.receive(42, 102, 1_800, now + Duration::from_millis(40));
        for end in 0..sr.len() {
            reports.sender_reports(&sr[..end], now);
        }
        assert_eq!(words(&reports.report(9, now).unwrap()[8..])[4..], [0, 0]);
        reports.sender_reports(&sr, now);
        reports.receive(42, 103, 2_700, now + Duration::from_millis(60));
        // Une demi-seconde plus tard : LSR = milieu de l'heure NTP, DLSR = 0,5 s en 1/65536 s.
        let packet = reports.report(9, now + Duration::from_millis(500)).unwrap();
        assert_eq!(words(&packet[8..])[4..], [0x5678_9abc, 32_768]);
    }

    #[test]
    fn sources_bornees_et_retirees_et_rien_sans_arrivee() {
        let now = Instant::now();
        let mut reports = ReceiveReports::new(now);
        assert!(reports.report(9, now).is_none());
        for ssrc in 0..100 {
            reports.receive(ssrc, 1, 0, now);
        }
        let packet = reports.report(9, now).unwrap();
        assert_eq!(packet[0] & 31, 16);
        assert_eq!(packet.len(), 8 + 16 * 24);
        assert!(reports.report(9, now).is_none(), "rien d'arrivé depuis le dernier");
        reports.retain(|ssrc| ssrc == 1);
        reports.receive(1, 2, 0, now);
        assert_eq!(reports.report(9, now).unwrap().len(), 8 + 24);
        reports.retain(|_| false);
        reports.fresh = true;
        assert!(reports.report(9, now).is_none());
    }

    #[test]
    fn cadences_un_rr_par_seconde_et_twcc_toutes_les_100_ms() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut r = Retours::default();
        assert!(r.due(9, ms(5_000), |_| true).is_empty(), "rien reçu, rien envoyé");
        let mut rr = 0;
        let mut twcc = Vec::new();
        for n in (0..1_200u64).step_by(40) {
            if n < 1_200 - 80 {
                let k = (n / 40) as u16;
                r.media(42, k, u32::from(k) * 3_000, ms(n));
                r.transport(k, ms(n));
            }
            for p in r.due(9, ms(n), |_| true) {
                if p[1] == 201 {
                    rr += 1;
                } else {
                    assert_eq!((p[0] & 31, p[1]), (15, 205));
                    twcc.push(n);
                }
            }
        }
        assert_eq!(rr, 1, "un seul RR dans la première seconde");
        assert!(twcc.windows(2).all(|w| w[1] - w[0] >= 100), "TWCC espacés d'au moins 100 ms : {twcc:?}");
        assert!(!twcc.is_empty());
        // Le RR des dernières arrivées part à la seconde suivante ; ensuite, plus rien
        // d'arrivé : plus de RR ni de TWCC.
        let late = r.due(9, ms(2_200), |_| true);
        assert_eq!(late.iter().filter(|p| p[1] == 201).count(), 1);
        assert!(r.due(9, ms(5_000), |_| true).is_empty());
        assert!(r.due(9, ms(6_000), |_| true).is_empty());
        // Une source qui n'est plus regardée sort des rapports.
        r.media(42, 99, 0, ms(7_000));
        assert!(r.due(9, ms(8_500), |_| false).is_empty());
    }
}
