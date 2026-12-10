//! Codec Opus (libopus liée statiquement, par la crate `opus`).

use opus::{Application, Bitrate, Channels, Decoder, Encoder, Signal};

pub const SAMPLE_RATE: u32 = 48_000;
/// Échantillons par voie dans une trame de 20 ms.
pub const FRAME: usize = 960;
/// Taille maximale d'une trame Opus unique (RFC 6716, 3.4).
pub const MAX_PACKET: usize = 1275;
/// Échantillons par voie d'un paquet de 120 ms, le plus long qu'Opus permet.
pub const MAX_DECODED: usize = 5760;
/// Échantillons par voie de 2,5 ms, la plus courte trame d'Opus : le masquage
/// se fait par multiples de cette durée.
const MIN_CONCEAL: usize = 120;
/// Trame de silence que Discord demande d'envoyer à chaque arrêt de l'émission,
/// pour que les autres clients n'interpolent pas la dernière trame.
pub const SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];

/// Débit de la voix quand le salon n'en annonce pas (appel privé, salon inconnu).
pub const DEFAULT_BITRATE: u32 = 64_000;
/// Bornes du débit d'un salon (Discord annonce de 8 à 384 kb/s selon le niveau du serveur).
pub const MIN_BITRATE: u32 = 8_000;
pub const MAX_BITRATE: u32 = 510_000;

pub struct VoiceEncoder {
    enc: Encoder,
    buf: [u8; MAX_PACKET],
    bitrate: u32,
}

impl VoiceEncoder {
    pub fn new() -> Option<Self> {
        let mut enc = Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip).ok()?;
        // Un réglage refusé laisse la valeur par défaut de libopus : on encode quand même.
        let _ = enc.set_bitrate(Bitrate::Bits(DEFAULT_BITRATE as i32));
        // Débit variable mais borné autour de la cible : la voix calme coûte moins, sans à-coups.
        let _ = enc.set_vbr(true);
        let _ = enc.set_vbr_constraint(true);
        let _ = enc.set_signal(Signal::Voice);
        let _ = enc.set_inband_fec(true);
        // libopus n'ajoute la FEC que si une perte est annoncée.
        let _ = enc.set_packet_loss_perc(10);
        Some(Self { enc, buf: [0; MAX_PACKET], bitrate: DEFAULT_BITRATE })
    }

    pub fn set_dtx(&mut self, on: bool) {
        let _ = self.enc.set_dtx(on);
    }

    /// Change le débit entre deux trames, sans recréer l'encodeur ; rien n'est
    /// fait s'il ne change pas. Borné à 8 000-510 000 b/s.
    /// Adapté de Serein (`crates/discord-voice/src/microphone.rs`), © 2026 Serein
    /// contributors, MIT OR Apache-2.0, repris sous MIT : débit changé en cours
    /// d'appel, VBR contrainte.
    pub fn set_bitrate(&mut self, bps: u32) {
        let bps = bps.clamp(MIN_BITRATE, MAX_BITRATE);
        if bps != self.bitrate && self.enc.set_bitrate(Bitrate::Bits(bps as i32)).is_ok() {
            self.bitrate = bps;
        }
    }

    /// Débit réglé dans libopus (pour les essais).
    #[cfg(test)]
    pub fn bitrate_in_codec(&mut self) -> Option<i32> {
        match self.enc.get_bitrate().ok()? {
            Bitrate::Bits(b) => Some(b),
            _ => None,
        }
    }

    /// Encode une trame mono de 960 échantillons.
    pub fn encode(&mut self, mono: &[f32]) -> Option<Vec<u8>> {
        let n = self.enc.encode_float(mono, &mut self.buf).ok()?;
        Some(self.buf[..n].to_vec())
    }
}

/// Débit du son d'un partage (musique stéréo), en bits par seconde.
/// Valeur choisie pour la musique ; le débit du client officiel reste à
/// relever à l'écoute d'un direct.
pub const SHARE_BITRATE: u32 = 128_000;

/// Encodeur du son d'un partage : stéréo, mode musique, sans le filtrage
/// de la voix que libopus ajoute en mode VoIP.
pub struct MusicEncoder {
    enc: Encoder,
    buf: [u8; MAX_PACKET],
    bitrate: u32,
}

impl MusicEncoder {
    pub fn new() -> Option<Self> {
        let mut enc = Encoder::new(SAMPLE_RATE, Channels::Stereo, Application::Audio).ok()?;
        let _ = enc.set_bitrate(Bitrate::Bits(SHARE_BITRATE as i32));
        let _ = enc.set_vbr(true);
        let _ = enc.set_vbr_constraint(true);
        let _ = enc.set_signal(Signal::Music);
        // FEC permise mais aucune perte annoncée : dès qu'une perte est annoncée
        // (10 % mesuré), libopus passe en mode hybride (SILK + CELT) pour la porter,
        // et la musique y perd en fidélité. Le masquage du décodeur couvre les trous.
        let _ = enc.set_inband_fec(true);
        let _ = enc.set_packet_loss_perc(0);
        Some(Self { enc, buf: [0; MAX_PACKET], bitrate: SHARE_BITRATE })
    }

    /// Change le débit entre deux trames ; rien n'est fait s'il ne change pas.
    pub fn set_bitrate(&mut self, bps: u32) {
        let bps = bps.clamp(MIN_BITRATE, MAX_BITRATE);
        if bps != self.bitrate && self.enc.set_bitrate(Bitrate::Bits(bps as i32)).is_ok() {
            self.bitrate = bps;
        }
    }

    /// Débit réglé dans libopus (pour les essais).
    #[cfg(test)]
    pub fn bitrate_in_codec(&mut self) -> Option<i32> {
        match self.enc.get_bitrate().ok()? {
            Bitrate::Bits(b) => Some(b),
            _ => None,
        }
    }

    /// Encode une trame stéréo entrelacée de 960 échantillons par voie.
    pub fn encode(&mut self, stereo: &[f32]) -> Option<Vec<u8>> {
        let n = self.enc.encode_float(stereo, &mut self.buf).ok()?;
        Some(self.buf[..n].to_vec())
    }
}

/// Échantillons par voie d'un paquet, sans le décoder (0 s'il est invalide).
pub fn packet_samples(packet: &[u8]) -> usize {
    opus::packet::get_nb_samples(packet, SAMPLE_RATE).unwrap_or(0).min(MAX_DECODED)
}

/// Décodeur stéréo d'une personne. Chaque méthode écrit dans `out` (stéréo
/// entrelacé) et rend le nombre d'échantillons par voie, 0 en cas d'erreur.
pub struct VoiceDecoder {
    dec: Decoder,
    /// Durée (par voie) du dernier paquet décodé : une trame perdue est
    /// masquée sur autant, pas sur 20 ms quelle que soit la cadence reçue.
    last: usize,
}

impl VoiceDecoder {
    pub fn new() -> Option<Self> {
        Some(Self { dec: Decoder::new(SAMPLE_RATE, Channels::Stereo).ok()?, last: FRAME })
    }

    /// Remet le décodeur à neuf (après des paquets avancés sans être décodés).
    pub fn reset_state(&mut self) {
        let _ = self.dec.reset_state();
    }

    /// Remet le décodeur à l'état d'un décodeur neuf, sans allocation ;
    /// faux si la bibliothèque refuse (la personne est alors recréée).
    pub fn reset(&mut self) -> bool {
        self.last = FRAME;
        self.dec.reset_state().is_ok()
    }

    pub fn decode(&mut self, packet: &[u8], out: &mut [f32]) -> usize {
        let n = self.dec.decode_float(packet, out, false).unwrap_or(0);
        if n > 0 {
            self.last = n;
        }
        n
    }

    /// Longueur (en échantillons stéréo entrelacés) de la trame à masquer :
    /// la durée du dernier paquet, de 2,5 à 120 ms, par multiples de 2,5 ms.
    fn lost_len(&self, out: &[f32]) -> usize {
        let per_channel = (self.last / MIN_CONCEAL * MIN_CONCEAL).clamp(MIN_CONCEAL, MAX_DECODED);
        (per_channel * 2).min(out.len() / 2 * 2)
    }

    /// Masquage d'une trame perdue (PLC), de la durée du dernier paquet.
    pub fn conceal(&mut self, out: &mut [f32]) -> usize {
        let n = self.lost_len(out);
        self.dec.decode_float(&[], &mut out[..n], false).unwrap_or(0)
    }

    /// Reconstruit la trame perdue à partir de la FEC portée par la suivante.
    pub fn recover(&mut self, next: &[u8], out: &mut [f32]) -> usize {
        let n = self.lost_len(out);
        match self.dec.decode_float(next, &mut out[..n], true) {
            Ok(n) if n > 0 => n,
            _ => self.conceal(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::engine::tests::{best_corr, sine};

    /// Débit réglé au départ (64 kb/s), puis changé sans recréer l'encodeur,
    /// borné à 8-510 kb/s ; VBR contrainte.
    #[test]
    fn le_debit_se_regle_entre_deux_trames_dans_les_bornes() {
        let mut enc = VoiceEncoder::new().unwrap();
        assert_eq!(enc.bitrate_in_codec(), Some(64_000));
        assert_eq!(enc.enc.get_vbr().ok(), Some(true));
        assert_eq!(enc.enc.get_vbr_constraint().ok(), Some(true));
        enc.set_bitrate(96_000);
        assert_eq!(enc.bitrate_in_codec(), Some(96_000));
        enc.set_bitrate(1);
        assert_eq!(enc.bitrate_in_codec(), Some(8_000));
        enc.set_bitrate(10_000_000);
        assert_eq!(enc.bitrate_in_codec(), Some(510_000));
        // Le même encodeur continue d'encoder.
        assert!(enc.encode(&[0.1; FRAME]).is_some());
    }

    /// 30 s de parole mono à 48 kHz : le fichier PCM 16 bits petit-boutiste donné par
    /// `FERROCORD_PAROLE_PCM` s'il existe, sinon un signal de type parole synthétisé
    /// (voyelles à harmoniques dont la hauteur et l'amplitude varient, souffle, silences).
    fn parole_de_30_s() -> (Vec<f32>, &'static str) {
        const N: usize = 30 * SAMPLE_RATE as usize;
        if let Some(octets) = std::env::var_os("FERROCORD_PAROLE_PCM").and_then(|p| std::fs::read(p).ok()) {
            let mut v: Vec<f32> = octets.as_chunks::<2>().0.iter().map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0).collect();
            if !v.is_empty() {
                v.resize(N, 0.0);
                return (v, "fichier local");
            }
        }
        let mut graine = 12_345u32;
        let mut bruit = move || {
            graine = graine.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (graine >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let mut phase = 0.0f32;
        let v = (0..N)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                // Phrases de 1,5 s : 1,1 s de voix, 0,4 s de silence.
                let dans = t % 1.5;
                let phrase = if dans < 1.1 { (std::f32::consts::PI * dans / 1.1).sin() } else { 0.0 };
                // Syllabes à 4 Hz, hauteur de 100 à 180 Hz.
                let syllabe = 0.5 + 0.5 * (std::f32::consts::TAU * 4.0 * t).sin();
                let f0 = 140.0 + 40.0 * (std::f32::consts::TAU * 0.7 * t).sin();
                phase = (phase + f0 / SAMPLE_RATE as f32).fract();
                // Harmoniques en 1/k, renforcées autour de deux formants qui glissent.
                let (f1, f2) = (500.0 + 300.0 * (std::f32::consts::TAU * 0.5 * t).sin(), 1500.0 + 600.0 * (std::f32::consts::TAU * 0.3 * t).cos());
                let voix: f32 = (1..=30)
                    .map(|k| {
                        let f = f0 * k as f32;
                        let poids = 1.0 / k as f32 * (1.0 + 4.0 * (-((f - f1) / 150.0).powi(2)).exp() + 3.0 * (-((f - f2) / 250.0).powi(2)).exp());
                        poids * (std::f32::consts::TAU * phase * k as f32).sin()
                    })
                    .sum();
                (0.12 * voix * syllabe + 0.02 * bruit()) * phrase
            })
            .collect();
        (v, "synthétisé")
    }

    /// Banc hors ligne (spec du lot « parole en appel », § 6) : octets Opus émis sur
    /// 30 s de parole à 64, 96 et 128 kb/s (VBR contrainte), puis coût d'encodage par
    /// trame en cycles (`QueryThreadCycleTime`, jamais le temps de fil).
    /// À lancer seul : `cargo test --offline --lib debit_reel_de_la_voix -- --ignored --nocapture`.
    #[test]
    #[ignore = "banc de 30 s de parole, à lancer à la main"]
    fn debit_reel_de_la_voix() {
        let (parole, origine) = parole_de_30_s();
        println!("signal : {origine}, {} s", parole.len() / SAMPLE_RATE as usize);
        for cible in [64_000u32, 96_000, 128_000] {
            let mut enc = VoiceEncoder::new().unwrap();
            enc.set_bitrate(cible);
            let (mut octets, mut cycles, mut pire) = (0usize, 0u64, 0u64);
            let (mut trames, mut voisees, mut octets_voises) = (0u64, 0u64, 0usize);
            for f in parole.as_chunks::<FRAME>().0 {
                let debut = crate::voice::sante::cycles();
                let p = enc.encode(f).unwrap();
                let c = crate::voice::sante::cycles().saturating_sub(debut);
                cycles += c;
                pire = pire.max(c);
                trames += 1;
                octets += p.len();
                // Trame « voisée » : de la voix, pas le silence entre deux phrases.
                if (f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt() > 0.01 {
                    voisees += 1;
                    octets_voises += p.len();
                }
            }
            let debit = |o: usize, n: u64| o as f64 * 8.0 / (n as f64 * 0.02);
            let (bps, bps_voix) = (debit(octets, trames), debit(octets_voises, voisees));
            let ecart = (bps_voix / f64::from(cible) - 1.0) * 100.0;
            println!(
                "cible {cible} b/s : {bps:.0} b/s sur tout le signal, {bps_voix:.0} b/s sur les {voisees}/{trames} trames voisées ({ecart:+.1} %), {} cycles par trame en moyenne, pire {pire}",
                cycles / trames
            );
            assert!(ecart.abs() <= 15.0, "{cible} : {bps_voix:.0} b/s sur la voix, hors de ±15 % de la cible");
        }
    }

    #[test]
    fn aller_retour_sinus_correle() {
        let mut enc = VoiceEncoder::new().unwrap();
        let mut dec = VoiceDecoder::new().unwrap();
        let src = sine(440.0, 0.5, 0, FRAME * 50);
        let mut left = Vec::new();
        let mut out = vec![0.0; MAX_DECODED * 2];
        for chunk in src.chunks(FRAME) {
            let p = enc.encode(chunk).unwrap();
            assert!(p.len() <= MAX_PACKET);
            let n = dec.decode(&p, &mut out);
            assert_eq!(n, FRAME);
            // Mono décodé en stéréo : les deux voies sont égales.
            left.extend(out[..n * 2].chunks(2).map(|s| {
                assert!((s[0] - s[1]).abs() < 1e-6);
                s[0]
            }));
        }
        // On ignore la mise en route de l'encodeur ; décalage du codec < 1 trame.
        let c = best_corr(&src[FRAME * 10..FRAME * 40], &left[FRAME * 10..], FRAME);
        assert!(c > 0.95, "corrélation {c}");
    }

    /// Après un paquet de 10 ms, 10 ms sont masquées ; après 60 ms, 60 ms.
    #[test]
    fn le_masquage_dure_comme_le_dernier_paquet() {
        let mut enc = VoiceEncoder::new().unwrap();
        let mut dec = VoiceDecoder::new().unwrap();
        let mut out = vec![0.0; MAX_DECODED * 2];
        for (ms, per_channel) in [(10, 480), (60, 2880), (2, 120), (120, 5760)] {
            // Un paquet de `ms` millisecondes (le plus court : 2,5 ms, arrondi à 2 ms ici).
            let len = if ms == 2 { 120 } else { per_channel };
            let p = enc.encode(&sine(300.0, 0.4, 0, len)).unwrap();
            assert_eq!(dec.decode(&p, &mut out), len, "paquet de {ms} ms");
            assert_eq!(dec.conceal(&mut out), per_channel, "masquage après {ms} ms");
        }
        // Avant tout paquet : 20 ms.
        assert_eq!(VoiceDecoder::new().unwrap().conceal(&mut out), FRAME);
    }

    #[test]
    fn plc_et_fec_rendent_une_trame() {
        let mut enc = VoiceEncoder::new().unwrap();
        let mut dec = VoiceDecoder::new().unwrap();
        let mut out = vec![0.0; MAX_DECODED * 2];
        let frames: Vec<Vec<u8>> =
            (0..10).map(|i| enc.encode(&sine(300.0, 0.4, i * FRAME, FRAME)).unwrap()).collect();
        for p in &frames[..5] {
            dec.decode(p, &mut out);
        }
        assert_eq!(dec.recover(&frames[6], &mut out), FRAME);
        assert_eq!(dec.decode(&frames[6], &mut out), FRAME);
        assert_eq!(dec.conceal(&mut out), FRAME);
        // Paquet invalide : erreur absorbée.
        assert_eq!(dec.decode(&[0xFF; 2], &mut out), 0);
    }
}
