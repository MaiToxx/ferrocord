// Adapté de RustCord (crates/voice/src/echo.rs), Copyright (c) 2026 Serein contributors, Copyright (c) 2026 VRonGitHub (RustCord), MIT.
// Adapté de Serein (crates/discord-voice/src/audio/echo.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Traitement du micro par WebRTC (crate `sonora`, port en Rust pur) : annulation
//! d'écho AEC3, suppression de bruit légère et gain automatique AGC2.
//!
//! Deux instances, comme chez les projets dont ce module est adapté :
//! - l'instance principale porte l'AEC3 (case « Annulation de l'écho ») et la
//!   suppression de bruit (case « Suppression du bruit », quand RNNoise n'est
//!   pas là pour la remplacer). L'AEC3 impose son passe-haut. Il cherche seul
//!   le retard entre le son joué et son écho (jusqu'à environ 500 ms : casque
//!   Bluetooth, mémoires tampons des périphériques) et le suit ;
//! - l'instance de gain (AGC2 numérique adaptatif) passe après le niveau
//!   mesuré, plafonnée à 20 dB comme le gain automatique maison.
//!
//! Tout travaille en blocs de 10 ms (480 échantillons à 48 kHz), mono. Les
//! tampons de travail sont dans la structure : rien n'alloue après
//! [`Webrtc::new`] (changer d'étage en cours d'appel recrée l'étage touché).
//! Chaque appel à `sonora` passe sous [`crate::panics::contain`] : une panique
//! ou une erreur devient une [`Panne`], et la chaîne maison reprend la main
//! (voir `VoiceChain`). L'AEC3 ajoute environ 9 ms au micro.

use crate::panics;
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, MaxProcessingRate, NoiseSuppression, NoiseSuppressionLevel, Pipeline};
use sonora::{AudioProcessing, Config, StreamConfig};
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering::Relaxed};

/// Bloc de travail : 10 ms à 48 kHz.
pub const BLOCK: usize = 480;
/// Niveau de la suppression de bruit : « faible » (environ 6 dB), retenu par
/// l'arbitrage (voir docs/mesures.md) : le niveau moyen retirait près de 6 dB à
/// la voix d'essai. Plus léger que RNNoise : pas de réseau de neurones, pas de retard de plus.
pub const NOISE_LEVEL: NoiseSuppressionLevel = NoiseSuppressionLevel::Low;
/// Plafond du gain automatique (dB), celui du gain maison.
const GAIN_MAX_DB: f32 = 20.0;
/// Les statistiques sont publiées toutes les 100 blocs (1 s).
const STATS_EVERY: u32 = 100;

/// Une instance de `sonora` a paniqué ou refusé un bloc : elle n'est plus fiable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panne;

/// Qui traite le micro, pour l'interface et le journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// WebRTC (AEC3, bruit, AGC2).
    WebRtc = 0,
    /// Chaîne maison : l'instance n'a pas pu être créée.
    CreationImpossible = 1,
    /// Chaîne maison : l'instance est tombée en panne en cours d'appel.
    Panne = 2,
}

impl Backend {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Backend::WebRtc),
            1 => Some(Backend::CreationImpossible),
            2 => Some(Backend::Panne),
            _ => None,
        }
    }

    /// La chaîne maison tient la place de WebRTC.
    pub fn is_fallback(self) -> bool {
        self != Backend::WebRtc
    }
}

const NONE: u8 = 255;
/// Dernier état publié par une chaîne vocale (appel ou test du micro).
static BACKEND: AtomicU8 = AtomicU8::new(NONE);
/// Cause de repli déjà écrite au journal (une fois par cause).
static JOURNALISE: AtomicU8 = AtomicU8::new(NONE);
const SANS_MESURE: i32 = i32::MIN;
static ERLE_DIXIEMES: AtomicI32 = AtomicI32::new(SANS_MESURE);
static RETARD_MS: AtomicI32 = AtomicI32::new(SANS_MESURE);
static DIVERGENCE_MILLIEMES: AtomicI32 = AtomicI32::new(SANS_MESURE);

/// Publie l'état de la chaîne (lu par l'interface et la ligne de santé).
pub fn publish(b: Backend) {
    BACKEND.store(b as u8, Relaxed);
    if !b.is_fallback() {
        // Une nouvelle chaîne en bon état : une panne future sera dite de nouveau.
        JOURNALISE.store(NONE, Relaxed);
    }
}

/// Dernier état publié, ou `None` si aucune chaîne n'a encore travaillé.
pub fn backend() -> Option<Backend> {
    Backend::from_u8(BACKEND.load(Relaxed))
}

/// Le repli est actif (l'interface le dit, et la suppression de bruit y
/// demande le plugin RNNoise).
pub fn fallback_active() -> bool {
    backend().is_some_and(Backend::is_fallback)
}

/// La ligne du journal pour un repli, une seule fois par cause.
pub fn cause_a_journaliser() -> Option<&'static str> {
    cause(backend(), &JOURNALISE)
}

fn cause(etat: Option<Backend>, deja: &AtomicU8) -> Option<&'static str> {
    let b = etat.filter(|b| b.is_fallback())?;
    if deja.swap(b as u8, Relaxed) == b as u8 {
        return None;
    }
    Some(match b {
        Backend::CreationImpossible => "voix : le traitement WebRTC n'a pas pu être créé ; chaîne de repli (écho léger, gain maison)",
        _ => "voix : le traitement WebRTC est tombé en panne en cours d'appel ; chaîne de repli (écho léger, gain maison)",
    })
}

/// Résumé pour la ligne de santé : mode, ERLE, retard estimé, divergence.
pub fn resume() -> Option<String> {
    match backend()? {
        Backend::WebRtc => {}
        Backend::CreationImpossible => return Some("traitement du micro : repli (création impossible)".into()),
        Backend::Panne => return Some("traitement du micro : repli (panne en cours d'appel)".into()),
    }
    let mut details = Vec::new();
    let erle = ERLE_DIXIEMES.load(Relaxed);
    if erle != SANS_MESURE {
        details.push(format!("ERLE {:.1} dB", erle as f32 / 10.0));
    }
    let retard = RETARD_MS.load(Relaxed);
    if retard != SANS_MESURE {
        details.push(format!("retard estimé {retard} ms"));
    }
    let div = DIVERGENCE_MILLIEMES.load(Relaxed);
    if div != SANS_MESURE {
        details.push(format!("divergence {:.0} %", div as f32 / 10.0));
    }
    Some(if details.is_empty() { "traitement du micro : WebRTC".into() } else { format!("traitement du micro : WebRTC ({})", details.join(" ; ")) })
}

fn processor(config: Config) -> AudioProcessing {
    let mono = StreamConfig::new(48_000, 1);
    AudioProcessing::builder().config(config).capture_config(mono).render_config(mono).build()
}

/// Configuration de l'instance principale. Sans écho ni bruit, tout est coupé.
fn main_config(echo: bool, noise: bool) -> Config {
    Config {
        pipeline: Pipeline {
            // Le débit de l'appel : pas de rééchantillonnage (32 kHz coûtait plus cher, mesuré chez RustCord).
            maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
            multi_channel_render: false,
            multi_channel_capture: false,
            ..Pipeline::default()
        },
        // Comprend le passe-haut du micro que l'AEC3 exige.
        echo_canceller: echo.then(EchoCanceller::default),
        noise_suppression: noise.then(|| NoiseSuppression { level: NOISE_LEVEL, ..Default::default() }),
        ..Config::default()
    }
}

fn gain_config() -> Config {
    Config {
        gain_controller2: Some(GainController2 {
            // Gain numérique seulement : jamais le volume du micro de Windows. Départ à 0 dB
            // (la valeur de WebRTC, +15 dB, gonflerait le début de chaque appel).
            adaptive_digital: Some(AdaptiveDigital { max_gain_db: GAIN_MAX_DB, initial_gain_db: 0.0, ..Default::default() }),
            ..Default::default()
        }),
        ..Config::default()
    }
}

/// Exécute un appel à `sonora` à l'abri des paniques.
fn gardee<T>(f: impl FnOnce() -> Result<T, sonora::Error>) -> Result<T, Panne> {
    // Exception à la règle de panics.rs : instance jetée après une panique, aucun verrou pris par sonora.
    match panics::contain(f) {
        Some(Ok(v)) => Ok(v),
        _ => Err(Panne),
    }
}

/// Valeur utilisable par `sonora` : finie et dans [-1, 1].
fn sain(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
}

/// Efface les mesures publiées : écho coupé ou chaîne neuve.
fn clear_stats() {
    for a in [&ERLE_DIXIEMES, &RETARD_MS, &DIVERGENCE_MILLIEMES] {
        a.store(SANS_MESURE, Relaxed);
    }
}

pub struct Webrtc {
    main: AudioProcessing,
    gain: Option<AudioProcessing>,
    echo: bool,
    noise: bool,
    /// Entrée et sortie du bloc en cours : `sonora` lit et écrit des tampons distincts.
    src: [f32; BLOCK],
    dst: [f32; BLOCK],
    blocks: u32,
    /// Essais : appels de capture comptés, et celui à partir duquel `sonora` « panique ».
    #[cfg(test)]
    pub(crate) calls: u32,
    #[cfg(test)]
    pub(crate) panic_at: Option<u32>,
}

impl Webrtc {
    /// `None` si `sonora` ne peut pas être créée (panique contenue).
    pub fn new(echo: bool, noise: bool, auto_gain: bool) -> Option<Webrtc> {
        // Exception à la règle de panics.rs : constructeur sans verrou, rien de reçu, résultat jeté en cas de panique.
        clear_stats();
        let main = panics::contain(|| processor(main_config(echo, noise)))?;
        let gain = if auto_gain { Some(panics::contain(|| processor(gain_config()))?) } else { None };
        Some(Webrtc {
            main,
            gain,
            echo,
            noise,
            src: [0.0; BLOCK],
            dst: [0.0; BLOCK],
            blocks: 0,
            #[cfg(test)]
            calls: 0,
            #[cfg(test)]
            panic_at: None,
        })
    }

    /// L'instance de gain existe (case « Gain automatique » cochée).
    pub fn has_gain(&self) -> bool {
        self.gain.is_some()
    }

    /// Étages de l'instance principale : (écho, bruit).
    pub fn stages(&self) -> (bool, bool) {
        (self.echo, self.noise)
    }

    /// L'instance principale a quelque chose à faire.
    pub fn is_active(&self) -> bool {
        self.echo || self.noise
    }

    /// Change les étages de l'instance principale (réinitialise ceux qui bougent).
    pub fn set_stages(&mut self, echo: bool, noise: bool) -> Result<(), Panne> {
        if (echo, noise) == (self.echo, self.noise) {
            return Ok(());
        }
        let config = main_config(echo, noise);
        // Exception à la règle de panics.rs : instance jetée après une panique, aucun verrou pris par sonora.
        panics::contain(|| self.main.apply_config(config)).ok_or(Panne)?;
        (self.echo, self.noise) = (echo, noise);
        Ok(())
    }

    /// Crée ou rend l'instance de gain.
    pub fn set_gain(&mut self, on: bool) -> Result<(), Panne> {
        match (on, self.gain.is_some()) {
            (true, false) => {
                // Exception à la règle de panics.rs : constructeur sans verrou, rien de reçu, résultat jeté en cas de panique.
                self.gain = Some(panics::contain(|| processor(gain_config())).ok_or(Panne)?);
            }
            (false, true) => self.gain = None,
            _ => {}
        }
        Ok(())
    }

    /// Remet à zéro ce qui a été appris (nouveau périphérique), sans recréer.
    pub fn reset(&mut self) -> Result<(), Panne> {
        let c = StreamConfig::new(48_000, 1);
        let (main, gain) = (&mut self.main, &mut self.gain);
        panics::contain(|| {
            main.initialize(c, c, c, c);
            if let Some(g) = gain {
                g.initialize(c, c, c, c);
            }
        })
        .ok_or(Panne)?;
        self.blocks = 0;
        Ok(())
    }

    /// Le son joué (mono), pour que l'AEC3 sache ce qui peut revenir : deux
    /// blocs de 10 ms par trame de 960. Un son plus court est complété par du silence.
    pub fn render(&mut self, far: &[f32]) -> Result<(), Panne> {
        if !self.echo {
            return Ok(());
        }
        for b in 0..2 {
            let part = far.get(b * BLOCK..).unwrap_or(&[]);
            for (i, d) in self.src.iter_mut().enumerate() {
                *d = part.get(i).copied().map_or(0.0, sain);
            }
            let (main, src, dst) = (&mut self.main, &self.src, &mut self.dst);
            gardee(|| main.process_render_f32(&[src], &mut [dst]))?;
        }
        Ok(())
    }

    /// Micro coupé : le rendu avance, puis un bloc de micro nul est traité par
    /// bloc rendu, sortie jetée. Rendu et capture restent appariés : la file de
    /// rendu de `sonora` (100 trames, vidée à la capture seulement) ne se remplit
    /// pas : pas de remise à zéro de l'AEC3 ; le filtre continue de s'adapter
    /// sur la capture nulle, comme à la coupure matérielle.
    /// Aucune allocation : le bloc nul est le tampon d'entrée du bloc en cours.
    pub fn idle(&mut self, far: &[f32]) -> Result<(), Panne> {
        if !self.echo {
            return Ok(());
        }
        self.render(far)?;
        for _ in 0..2 {
            self.src.fill(0.0);
            let (main, src, dst) = (&mut self.main, &self.src, &mut self.dst);
            gardee(|| {
                main.set_stream_delay_ms(0)?;
                main.process_capture_f32(&[src], &mut [dst])
            })?;
        }
        Ok(())
    }

    /// Le micro (mono), traité sur place par blocs de 10 ms (un reste plus
    /// court passe tel quel). Un bloc rendu à zéro par le matériel reste à
    /// zéro : l'écho et le bruit n'ajoutent rien après une coupure.
    pub fn capture(&mut self, mono: &mut [f32]) -> Result<(), Panne> {
        for v in mono.iter_mut() {
            *v = sain(*v);
        }
        if !self.is_active() {
            return Ok(());
        }
        for chunk in mono.as_chunks_mut::<BLOCK>().0 {
            self.src = *chunk;
            // Première valeur du reste nul du bloc (BLOCK : aucun).
            let zeros_from = chunk.iter().rposition(|v| *v != 0.0).map_or(0, |i| i + 1);
            #[cfg(test)]
            {
                self.calls += 1;
            }
            #[cfg(test)]
            let boom = self.panic_at.is_some_and(|n| self.calls >= n);
            let (main, src, dst) = (&mut self.main, &self.src, &mut self.dst);
            gardee(|| {
                #[cfg(test)]
                if boom {
                    panic!("panne simulée de sonora");
                }
                // Le retard est cherché par l'AEC3 lui-même.
                main.set_stream_delay_ms(0)?;
                main.process_capture_f32(&[src], &mut [dst])
            })?;
            for (c, d) in chunk.iter_mut().zip(&self.dst) {
                *c = sain(*d);
            }
            chunk[zeros_from..].fill(0.0);
            self.blocks = self.blocks.wrapping_add(1);
            if self.blocks.is_multiple_of(STATS_EVERY) {
                self.publish_stats();
            }
        }
        Ok(())
    }

    /// Gain automatique (AGC2) sur la trame, après le niveau mesuré. Sans
    /// instance de gain, rien ne change.
    pub fn gain(&mut self, mono: &mut [f32]) -> Result<(), Panne> {
        let Some(g) = &mut self.gain else { return Ok(()) };
        for chunk in mono.as_chunks_mut::<BLOCK>().0 {
            self.src = *chunk;
            let (src, dst) = (&self.src, &mut self.dst);
            gardee(|| g.process_capture_f32(&[src], &mut [dst]))?;
            for (c, d) in chunk.iter_mut().zip(&self.dst) {
                *c = sain(*d);
            }
        }
        Ok(())
    }

    fn publish_stats(&self) {
        if !self.echo {
            clear_stats();
            return;
        }
        let s = self.main.statistics();
        let put = |a: &AtomicI32, v: Option<i32>| a.store(v.unwrap_or(SANS_MESURE), Relaxed);
        put(&ERLE_DIXIEMES, s.echo_return_loss_enhancement.map(|v| (v * 10.0).round() as i32));
        put(&RETARD_MS, s.delay_ms);
        put(&DIVERGENCE_MILLIEMES, s.divergent_filter_fraction.map(|v| (v * 1000.0).round() as i32));
    }

    /// Dernières statistiques de l'AEC3 (essais).
    #[cfg(test)]
    pub(crate) fn statistics(&self) -> sonora::AudioProcessingStats {
        self.main.statistics().clone()
    }
}

/// Un appel d'essai : `seconds` de quelque chose qui ressemble à la parole de
/// l'autre bout (bruit passé dans une résonance à 500 Hz, par rafales au rythme
/// des syllabes) et son écho `delay_ms` plus tard, par un chemin haut-parleur,
/// pièce et micro à deux réflexions.
#[cfg(test)]
pub(crate) fn test_call(seconds: usize, delay_ms: usize) -> (Vec<f32>, Vec<f32>) {
    let total = 48_000 * seconds;
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    };
    let (radius, angle) = (0.98f32, 2.0 * std::f32::consts::PI * 500.0 / 48_000.0);
    let (mut y1, mut y2) = (0.0f32, 0.0f32);
    let far: Vec<f32> = (0..total)
        .map(|n| {
            let y = noise() + 2.0 * radius * angle.cos() * y1 - radius * radius * y2;
            (y2, y1) = (y1, y);
            let syllables = 0.5 + 0.5 * (n as f32 * 2.0 * std::f32::consts::PI * 4.0 / 48_000.0).sin();
            y * 0.02 * syllables * syllables
        })
        .collect();
    let delay = 48 * delay_ms;
    let at = |n: usize, back: usize| n.checked_sub(back).map_or(0.0, |i| far[i]);
    let echo = (0..total).map(|n| 0.1 * (at(n, delay) + 0.4 * at(n, delay + 48 * 7) + 0.1 * at(n, delay + 48 * 23))).collect();
    (far, echo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::level::rms_db;

    fn energy_db(samples: &[f32]) -> f64 {
        let energy: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
        10.0 * (energy / samples.len() as f64).max(1e-20).log10()
    }

    /// Quatre secondes de l'autre bout, puis une de votre voix seule (un son à 1 kHz).
    #[test]
    fn removes_the_echo_and_keeps_your_voice() {
        let (far, echo) = test_call(5, 80);
        let voice = |n: usize| 0.05 * (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / 48_000.0).sin();
        let mic: Vec<f32> = (0..far.len()).map(|n| if n < 4 * 48_000 { echo[n] } else { voice(n) }).collect();
        let mut w = Webrtc::new(true, false, false).expect("sonora");
        let mut out = mic.clone();
        for k in 0..far.len() / 960 {
            let played = if k < 200 { far[k * 960..(k + 1) * 960].to_vec() } else { vec![0.0; 960] };
            w.render(&played).unwrap();
            w.capture(&mut out[k * 960..(k + 1) * 960]).unwrap();
        }
        let second = 3 * 48_000..4 * 48_000;
        let removed = energy_db(&mic[second.clone()]) - energy_db(&out[second]);
        assert!(removed > 25.0, "l'écho n'est atténué que de {removed:.1} dB");
        let alone = 4 * 48_000 + 4_800..5 * 48_000;
        let kept = energy_db(&out[alone.clone()]) - energy_db(&mic[alone]);
        assert!(kept.abs() < 1.0, "votre voix a changé de {kept:.1} dB");
    }

    /// Un casque Bluetooth : l'écho revient 300 ms plus tard.
    #[test]
    fn finds_a_long_echo_delay() {
        let (far, echo) = test_call(4, 300);
        let mut w = Webrtc::new(true, false, false).expect("sonora");
        let mut out = echo.clone();
        for k in 0..far.len() / 960 {
            w.render(&far[k * 960..(k + 1) * 960]).unwrap();
            w.capture(&mut out[k * 960..(k + 1) * 960]).unwrap();
        }
        let second = 3 * 48_000..4 * 48_000;
        let removed = energy_db(&echo[second.clone()]) - energy_db(&out[second]);
        assert!(removed > 25.0, "l'écho n'est atténué que de {removed:.1} dB");
        let retard = w.statistics().delay_ms;
        assert!(retard.is_some_and(|d| (250..=350).contains(&d)), "retard estimé {retard:?}");
    }

    /// La référence est prise dans l'anneau comme en appel (rappels de lecture
    /// de 480 échantillons gigués de ±5 ms, écart d'horloge de 100 ppm, âge
    /// visé `FAR_KEEP`), écho à 50 ms : l'AEC3 s'en accommode.
    #[test]
    fn echo_is_cancelled_through_a_jittery_ring() {
        use crate::audio::io::ring::Ring;
        const ECHO: usize = 2_400;
        const KEEP: usize = 960 + 480;
        let secs = 12;
        let n = 48_000 * secs;
        let (play, _) = test_call(secs + 1, 0);
        let ring = Ring::new(2_880);
        let mut w = Webrtc::new(true, false, false).expect("sonora");
        let mut rng = 99u32;
        let mut jitter = move || {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((rng >> 8) % 481) as i64 - 240
        };
        let (mut chunk, mut due) = (0usize, 0i64);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let mut frame = [0.0f32; 960];
        let mut far = [0.0f32; 960];
        for k in 0..n / 960 - 2 {
            let t = ((k + 1) as f64 * 960.0 * (1.0 + 1e-4)) as usize;
            while (due.max(0) as usize) <= t && (chunk + 1) * 480 <= play.len() {
                ring.push(&play[chunk * 480..(chunk + 1) * 480]);
                chunk += 1;
                due = (chunk * 480) as i64 + jitter();
            }
            for (i, s) in frame.iter_mut().enumerate() {
                let tau = t - 960 + i;
                *s = if tau >= ECHO { 2.0 * play[tau - ECHO] } else { 0.0 };
            }
            ring.pop_frame(KEEP, &mut far);
            let e = rms_db(&frame);
            w.render(&far).unwrap();
            w.capture(&mut frame).unwrap();
            if k >= (secs - 3) * 50 {
                before.push(e);
                after.push(rms_db(&frame));
            }
        }
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let gain = mean(&before) - mean(&after);
        println!("AEC3 à travers l'anneau : écho {:.1} dB, atténuation moyenne {gain:.1} dB", mean(&before));
        assert!(gain > 15.0, "atténuation moyenne {gain:.1} dB");
    }

    /// Un son sans écho (rien n'est joué) traverse l'AEC3 et le passe-haut sans
    /// changer de niveau à plus de 1 dB, avec le retard annoncé (moins de 12 ms).
    #[test]
    fn a_voice_alone_passes_with_a_small_delay() {
        let n = 48_000 * 3;
        let voice = crate::audio::dsp::rnn::tests::voice(n, 0.2);
        let mut out = voice.clone();
        let mut w = Webrtc::new(true, false, false).expect("sonora");
        for f in out.chunks_mut(960) {
            w.render(&[0.0; 960]).unwrap();
            w.capture(f).unwrap();
        }
        let range = 48_000..n;
        let delta = energy_db(&out[range.clone()]) - energy_db(&voice[range.clone()]);
        assert!(delta.abs() < 1.0, "niveau changé de {delta:.1} dB");
        // Retard : le décalage qui aligne le mieux la sortie sur l'entrée.
        let corr = |d: usize| (48_000..n - 1_000).map(|i| f64::from(out[i + d]) * f64::from(voice[i])).sum::<f64>();
        let (best, _) = (0..1_000usize).map(|d| (d, corr(d))).fold((0, f64::MIN), |a, b| if b.1 > a.1 { b } else { a });
        println!("AEC3, voix seule : niveau {delta:+.2} dB, retard {:.1} ms", best as f32 / 48.0);
        assert!(best <= 12 * 48, "retard de {best} échantillons");
    }

    /// Le micro à zéro exact reste à zéro, et ne brouille pas l'AEC3.
    #[test]
    fn a_hardware_cut_stays_silent() {
        let mut w = Webrtc::new(true, true, false).expect("sonora");
        let mut x = vec![0.0f32; 960];
        for _ in 0..20 {
            w.render(&[0.3; 960]).unwrap();
            w.capture(&mut x).unwrap();
            assert!(x.iter().all(|v| *v == 0.0));
        }
    }

    /// Une panique de `sonora` est contenue et devient une panne.
    #[test]
    fn a_panic_becomes_a_failure() {
        let mut w = Webrtc::new(true, false, false).expect("sonora");
        w.panic_at = Some(3);
        let mut x = vec![0.1f32; 960];
        let mut failed = false;
        for _ in 0..3 {
            failed |= w.capture(&mut x).is_err();
        }
        assert!(failed);
    }

    /// Les valeurs non finies ou hors bornes ne passent pas.
    #[test]
    fn unusable_samples_are_bounded() {
        let mut w = Webrtc::new(true, true, true).expect("sonora");
        let mut x: Vec<f32> = (0..960).map(|i| [f32::NAN, f32::INFINITY, 9.0, -9.0, 0.3][i % 5]).collect();
        w.render(&x.clone()).unwrap();
        w.capture(&mut x).unwrap();
        w.gain(&mut x).unwrap();
        assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }

    /// Une ligne au journal, une seule fois par cause de repli.
    #[test]
    fn each_fallback_cause_is_logged_once() {
        let deja = AtomicU8::new(NONE);
        assert_eq!(cause(None, &deja), None);
        assert_eq!(cause(Some(Backend::WebRtc), &deja), None);
        let creation = cause(Some(Backend::CreationImpossible), &deja);
        assert!(creation.is_some_and(|c| c.contains("pas pu être créé")));
        assert_eq!(cause(Some(Backend::CreationImpossible), &deja), None);
        let panne = cause(Some(Backend::Panne), &deja);
        assert!(panne.is_some_and(|c| c.contains("panne")));
        assert_eq!(cause(Some(Backend::Panne), &deja), None);
    }

    #[test]
    fn the_summary_names_the_backend() {
        publish(Backend::WebRtc);
        // Un autre essai peut publier en même temps : seul le format est vérifié.
        assert!(resume().is_some_and(|s| s.starts_with("traitement du micro : ")));
        assert_eq!(Backend::from_u8(Backend::Panne as u8), Some(Backend::Panne));
        assert_eq!(Backend::from_u8(NONE), None);
    }
}
