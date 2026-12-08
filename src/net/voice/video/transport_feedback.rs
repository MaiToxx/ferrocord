//! Retour de transport (TWCC) : rapport RTPFB de FMT 15 sur les arrivées
//! des paquets numérotés par l'extension d'en-tête 5. Aucune estimation de
//! débit ici : seuls les numéros authentifiés et les instants d'arrivée
//! observés sont rapportés. L'émetteur règle son débit sur ces retours.
//!
//! Adapté de Serein (crates/discord-voice/src/transport_feedback.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use std::{collections::VecDeque, time::Instant};

/// Arrivées gardées au plus (un numéro de plus que cela d'écart repart de zéro).
const HISTORY: usize = 2048;
/// Paquets décrits au plus par rapport (reste sous la taille d'un datagramme).
const REPORT: usize = 256;
/// Une seconde, en unités de 250 µs : une arrivée plus vieille n'est plus rapportée.
const AGE_TICKS: i64 = 4000;

pub struct TransportFeedback {
    started: Instant,
    /// Numéro du premier élément de `arrivals`.
    base: Option<u16>,
    /// Instant d'arrivée (en unités de 250 µs) par numéro, `None` : pas reçu.
    arrivals: VecDeque<Option<i64>>,
    /// Compteur de rapports (modulo 256).
    count: u8,
    last: Option<i64>,
}

impl TransportFeedback {
    pub fn new(started: Instant) -> Self {
        Self { started, base: None, arrivals: VecDeque::new(), count: 0, last: None }
    }

    fn ticks(&self, now: Instant) -> i64 {
        ((now.saturating_duration_since(self.started).as_nanos() + 125_000) / 250_000).min(i64::MAX as u128) as i64
    }

    /// Paquet authentifié arrivé avec ce numéro. Un doublon garde sa première arrivée.
    pub fn receive(&mut self, sequence: u16, now: Instant) {
        let at = self.ticks(now);
        // Longue pause : un numéro qui repart de zéro n'est pas un vieux paquet.
        if self.last.is_some_and(|last| at.saturating_sub(last) > AGE_TICKS) {
            self.arrivals.clear();
            self.base = None;
        }
        let base = *self.base.get_or_insert(sequence);
        let mut offset = i32::from(sequence.wrapping_sub(base) as i16);
        if offset < 0 {
            return; // Déjà rapporté, ou hors de la période de numéros bornée.
        }
        if offset as usize >= HISTORY {
            self.arrivals.clear();
            self.base = Some(sequence);
            offset = 0;
        }
        self.arrivals.resize(self.arrivals.len().max(offset as usize + 1), None);
        if self.arrivals[offset as usize].is_none() {
            self.arrivals[offset as usize] = Some(at);
            self.last = Some(at);
        }
    }

    fn advance(&mut self, count: usize) {
        self.arrivals.drain(..count);
        self.base = self.base.map(|base| base.wrapping_add(count as u16));
    }

    /// Prochain rapport (paquet RTCP en clair, en-tête de 8 octets compris),
    /// ou `None` s'il n'y a rien de récent à dire. Chaque appel consomme au
    /// plus `REPORT` numéros.
    pub fn report(&mut self, sender: u32, now: Instant) -> Option<Vec<u8>> {
        let oldest = self.ticks(now).saturating_sub(AGE_TICKS);
        while let Some(index) = self.arrivals.iter().position(Option::is_some) {
            if self.arrivals[index]? >= oldest {
                break;
            }
            self.advance(index + 1);
        }
        let anchor = self.arrivals.iter().flatten().next().copied()?;
        let reference = anchor / 256; // Temps de référence : unités de 64 ms, sur 24 bits.
        let mut previous = reference * 256;
        let count = self.arrivals.len().min(REPORT);
        let mut symbols = Vec::<u8>::with_capacity(count);
        let mut deltas = Vec::with_capacity(count * 2);
        for arrival in self.arrivals.iter().take(count) {
            let Some(at) = arrival else {
                symbols.push(0);
                continue;
            };
            let delta = i16::try_from(at - previous).ok()?;
            if let Ok(small) = u8::try_from(delta) {
                symbols.push(1);
                deltas.push(small);
            } else {
                symbols.push(2);
                deltas.extend_from_slice(&delta.to_be_bytes());
            }
            previous = *at;
        }
        let mut body = Vec::with_capacity(608);
        body.extend_from_slice(&[0; 4]); // Pas de SSRC de média unique pour un retour de transport.
        body.extend_from_slice(&self.base?.to_be_bytes());
        body.extend_from_slice(&(count as u16).to_be_bytes());
        body.extend_from_slice(&(reference as u32).to_be_bytes()[1..]);
        body.push(self.count);
        for chunk in symbols.chunks(7) {
            // Vecteur d'états à deux bits : pas d'ambiguïté de longueur d'étalement.
            let mut word = 0xc000u16;
            for (i, symbol) in chunk.iter().enumerate() {
                word |= u16::from(*symbol) << (12 - i * 2);
            }
            body.extend_from_slice(&word.to_be_bytes());
        }
        body.extend_from_slice(&deltas);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        let mut packet = Vec::with_capacity(8 + body.len());
        packet.extend_from_slice(&[0x8f, 205, 0, 0]);
        packet.extend_from_slice(&sender.to_be_bytes());
        packet.extend_from_slice(&body);
        let words = (packet.len() / 4 - 1) as u16;
        packet[2..4].copy_from_slice(&words.to_be_bytes());
        self.advance(count);
        self.count = self.count.wrapping_add(1);
        Some(packet)
    }

    /// Numéros en attente d'un rapport.
    #[cfg(test)]
    fn pending(&self) -> usize {
        self.arrivals.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// (reçus, manquants) d'après le nombre de paquets du rapport et ses états.
    fn counts(packet: &[u8]) -> (usize, usize) {
        let count = usize::from(u16::from_be_bytes([packet[14], packet[15]]));
        let words = count.div_ceil(7);
        let mut received = 0;
        for k in 0..count {
            let word = u16::from_be_bytes([packet[20 + 2 * (k / 7)], packet[21 + 2 * (k / 7)]]);
            if (word >> (12 - (k % 7) * 2)) & 3 != 0 {
                received += 1;
            }
        }
        assert!(packet.len() >= 20 + words * 2);
        (received, count - received)
    }

    #[test]
    fn rapport_conforme_avec_retour_a_zero_doublon_et_desordre() {
        let start = Instant::now();
        let mut feedback = TransportFeedback::new(start);
        for (seq, ms) in [(65534, 10), (0, 11), (65535, 12), (65535, 13), (1, 82)] {
            feedback.receive(seq, start + Duration::from_millis(ms));
        }
        let packet = feedback.report(9, start + Duration::from_millis(100)).unwrap();
        assert_eq!(&packet[..8], &[0x8f, 205, 0, 6, 0, 0, 0, 9]);
        assert_eq!(
            &packet[8..],
            &[0, 0, 0, 0, 255, 254, 0, 4, 0, 0, 0, 0, 0xd6, 0x80, 40, 8, 255, 252, 1, 28]
        );
        assert_eq!(counts(&packet), (4, 0));
        // Le doublon tardif d'un numéro déjà rapporté ne donne rien.
        feedback.receive(65535, start + Duration::from_millis(101));
        assert!(feedback.report(9, start + Duration::from_millis(102)).is_none());
        // Un statut manquant : le 2 n'est jamais venu, le 3 arrive.
        feedback.receive(3, start + Duration::from_millis(110));
        let packet = feedback.report(9, start + Duration::from_millis(120)).unwrap();
        assert_eq!(&packet[8..], &[0, 0, 0, 0, 0, 2, 0, 2, 0, 0, 1, 1, 0xc4, 0, 184, 0]);
        assert_eq!(counts(&packet), (1, 1));
        // Le compteur de rapports avance.
        assert_eq!(packet[19], 1);
    }

    #[test]
    fn historique_rapports_et_arrivees_perimees_sont_bornes() {
        let start = Instant::now();
        let mut feedback = TransportFeedback::new(start);
        for seq in 0..2048u16 {
            feedback.receive(seq, start + Duration::from_micros(u64::from(seq) * 200));
        }
        assert!(feedback.pending() <= HISTORY);
        let mut received = 0;
        while let Some(packet) = feedback.report(9, start + Duration::from_millis(500)) {
            assert!(packet.len() + 20 <= 1200, "rapport trop gros : {}", packet.len());
            received += counts(&packet).0;
        }
        assert_eq!(received, 2048);
        // Une arrivée de plus d'une seconde n'est plus rapportée.
        feedback.receive(2048, start + Duration::from_secs(1));
        assert!(feedback.report(9, start + Duration::from_secs(3)).is_none());
        // Un saut d'au moins l'historique repart de zéro.
        feedback.receive(2050, start + Duration::from_secs(3));
        feedback.receive(10000, start + Duration::from_secs(3));
        let packet = feedback.report(9, start + Duration::from_secs(3)).unwrap();
        assert_eq!(counts(&packet), (1, 0));
        // Numéros repartis de 1 après une longue pause : pas pris pour de vieux paquets.
        feedback.receive(1, start + Duration::from_secs(5));
        let packet = feedback.report(9, start + Duration::from_secs(5)).unwrap();
        assert_eq!(counts(&packet), (1, 0));
    }
}
