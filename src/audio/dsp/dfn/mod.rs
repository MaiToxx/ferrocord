// Adapté de Serein (crates/deepfilternet), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT ;
// modèle DeepFilterNet3 de Hendrik Schröter, MIT OR Apache-2.0.
//! Suppression de bruit DeepFilterNet3 pour de la parole mono à 48 kHz, en Rust pur, sans moteur
//! d'inférence. Les poids sont dans l'exécutable en demi-précision ([`weights`]) ; rien n'est
//! téléchargé ni alloué par trame.
//!
//! Le plugin « Suppression de bruit DeepFilterNet » tourne sur son propre fil ([`stage`]) : un
//! réseau de cette taille n'a rien à faire dans un rappel audio temps réel.
mod dsp;
mod net;
pub mod stage;
pub mod weights;

use dsp::{BANDS, FILTERED, Features, Spectrum, Stft, apply_band_gains, post_filter};
use net::{COEFFICIENTS, Network, TAPS};
use realfft::num_complex::Complex32;

/// Échantillons par trame : 10 ms à 48 kHz.
pub const FRAME: usize = dsp::HOP;
/// Trames que le modèle regarde en avant. Avec le recouvrement des fenêtres, la sortie retarde
/// l'entrée de 30 ms.
const LOOKAHEAD: usize = 2;

pub struct DeepFilterNet<'w> {
    stft: Stft,
    features: Features,
    network: Network<'w>,
    /// Spectres bruités des `TAPS` dernières trames, le plus ancien d'abord.
    spectra: Box<[Spectrum; TAPS]>,
    /// Part du signal bruité remise dans la sortie, qui plafonne l'atténuation.
    noisy_share: f32,
    post_filter: f32,
}
impl<'w> DeepFilterNet<'w> {
    /// Filtre sur ces poids (ceux de [`weights::load`]).
    pub fn new(weights: &'w [f32]) -> Self {
        Self {
            stft: Stft::new(),
            features: Features::new(),
            network: Network::new(weights),
            spectra: Box::new([[Complex32::ZERO; dsp::SPECTRUM]; TAPS]),
            noisy_share: 0.0,
            post_filter: 0.0,
        }
    }

    /// Plafonne l'atténuation du bruit à `decibels`, en laissant un peu du son de la pièce ;
    /// 100 ou plus retire le plafond.
    pub fn set_attenuation_limit(&mut self, decibels: f32) {
        self.noisy_share = if decibels >= 100.0 {
            0.0
        } else {
            10f32.powf(-decibels.max(0.0) / 20.0)
        };
    }

    /// Atténue un peu plus les bins que le modèle a déjà fortement réduits. Zéro coupe le
    /// filtre ; le réglage de référence est 0,02.
    pub fn set_post_filter(&mut self, beta: f32) {
        self.post_filter = beta.max(0.0);
    }

    /// Oublie tout l'historique audio : la trame suivante commence un nouveau flux.
    pub fn reset(&mut self) {
        self.stft.reset();
        self.features = Features::new();
        self.network.reset();
        self.spectra.fill([Complex32::ZERO; dsp::SPECTRUM]);
    }

    /// Remplace `frame` par le son débruité de la trame située 30 ms plus tôt.
    pub fn process(&mut self, frame: &mut [f32; FRAME]) {
        self.spectra.rotate_left(1);
        self.stft.analysis(frame, &mut self.spectra[TAPS - 1]);
        let (mut bands, mut bins) = ([0.0; BANDS], [[0.0; FILTERED]; 2]);
        self.features
            .extract(&self.spectra[TAPS - 1], &mut bands, &mut bins);
        let (mut gains, mut filters) = ([0.0; BANDS], [[0.0; COEFFICIENTS]; FILTERED]);
        self.network
            .forward(&bands, &bins, &mut gains, &mut filters);

        let noisy = &self.spectra[TAPS - 1 - LOOKAHEAD];
        let mut enhanced = *noisy;
        apply_band_gains(&mut enhanced, &gains);
        // Les bins les plus graves sont plutôt reconstruits depuis les trames bruitées voisines.
        for (bin, (enhanced, filter)) in enhanced.iter_mut().zip(&filters).enumerate() {
            *enhanced = self
                .spectra
                .iter()
                .zip(filter.as_chunks::<2>().0)
                .map(|(spectrum, [re, im])| spectrum[bin] * Complex32::new(*re, *im))
                .sum();
        }
        if self.post_filter > 0.0 {
            post_filter(noisy, &mut enhanced, self.post_filter);
        }
        if self.noisy_share > 0.0 {
            for (enhanced, noisy) in enhanced.iter_mut().zip(noisy) {
                *enhanced = *enhanced * (1.0 - self.noisy_share) + noisy * self.noisy_share;
            }
        }
        self.stft.synthesis(&mut enhanced, frame);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Les essais qui convertissent les poids se suivent : le compteur de `weights` est global.
    pub(crate) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Une « voix » en dents de scie passée dans deux résonateurs de formants, sous une enveloppe
    /// de syllabes à 4 Hz, dans un bruit blanc. Arithmétique entière et IEEE de base seulement :
    /// toutes les plateformes produisent les mêmes échantillons.
    struct Voice {
        sample: u32,
        seed: u32,
        formants: [[f32; 2]; 2],
    }

    impl Voice {
        fn new() -> Self {
            Self { sample: 0, seed: 17, formants: [[0.0; 2]; 2] }
        }

        fn frame(&mut self, voiced: bool) -> [f32; FRAME] {
            std::array::from_fn(|_| {
                self.sample += 1;
                self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let saw = (self.sample * 110 % 48_000) as f32 / 24_000.0 - 1.0;
                let mut voice = 0.0;
                // Résonances près de 500 Hz et 1,9 kHz.
                for (memory, (a1, a2)) in self.formants.iter_mut().zip([(1.955_803, -0.9604), (1.880_308, -0.9409)]) {
                    let resonance = saw + a1 * memory[0] + a2 * memory[1];
                    *memory = [resonance, memory[0]];
                    voice += 0.002 * resonance;
                }
                let syllable = 1.0 - ((self.sample % 12_000) as f32 / 6_000.0 - 1.0).abs();
                let noise = self.seed as i32 as f32 / i32::MAX as f32 * 0.02;
                if voiced { syllable * voice + noise } else { noise }
            })
        }
    }

    /// `dfn_reference.f32` : les trames 150 à 170 de ce flux, rendues par le moteur d'exécution de
    /// DeepFilterNet lui-même (libDF sur tract 0.22.5, seuils d'étages -15/35/35 dB, ni plafond
    /// d'atténuation ni post-filtre), repris de Serein. Un mauvais rangement des poids, un mauvais
    /// ordre des points ou une mise à jour d'état fausse laisse une erreur du niveau du signal ;
    /// un portage fidèle n'en diffère que par l'arrondi des flottants, et ici par celui des poids
    /// en demi-précision : l'écart doit rester sous -30 dB du signal.
    #[test]
    fn matches_the_reference_runtime_within_half_precision() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let golden = include_bytes!("../../../../tests/fixtures/dfn_reference.f32").as_chunks::<4>().0;
        let mut golden = golden.iter().map(|bytes| f32::from_le_bytes(*bytes));
        let mut voice = Voice::new();
        let weights = weights::load();
        let mut filter = DeepFilterNet::new(&weights);
        let (mut error, mut power) = (0.0, 0.0);
        for tick in 0..170 {
            let mut frame = voice.frame(tick >= 50);
            filter.process(&mut frame);
            if tick >= 150 {
                for (actual, expected) in frame.iter().zip(&mut golden) {
                    error += f64::from(actual - expected).powi(2);
                    power += f64::from(expected).powi(2);
                }
            }
        }
        assert!(golden.next().is_none() && power > 1.0, "{power}");
        let ratio_db = 10.0 * (power / error).log10();
        println!("DeepFilterNet, poids en demi-précision : rapport signal-écart {ratio_db:.1} dB (Serein, f32 : plus de 90 dB)");
        assert!(ratio_db >= 30.0, "{error} d'écart sur {power} de signal : {ratio_db:.1} dB");
    }

    /// Le retard est de 30 ms : avec un plafond d'atténuation de 0 dB la sortie est l'entrée, rendue
    /// trois pas plus tard.
    #[test]
    fn the_output_trails_the_input_by_thirty_milliseconds() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let mut seed = 9u32;
        let input: Vec<f32> = (0..FRAME * 40)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.1 * ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect();
        let weights = weights::load();
        let mut filter = DeepFilterNet::new(&weights);
        filter.set_attenuation_limit(0.0);
        let mut out = Vec::new();
        for step in input.chunks(FRAME) {
            let mut frame = [0.0; FRAME];
            frame.copy_from_slice(step);
            filter.process(&mut frame);
            out.extend_from_slice(&frame);
        }
        let lag = 3 * FRAME;
        let from = 10 * FRAME;
        let err: f32 = (from..input.len()).map(|i| (out[i] - input[i - lag]).powi(2)).sum();
        let power: f32 = (from..input.len()).map(|i| input[i - lag].powi(2)).sum();
        assert!(err < power * 1e-4, "{err} sur {power}");
    }

    /// Le plafond de 12 dB laisse au moins 12 dB de bruit ; le modèle entier en retire davantage.
    #[test]
    fn the_attenuation_limit_caps_the_noise_reduction() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let run = |limit: f32| {
            let mut voice = Voice::new();
            let weights = weights::load();
            let mut filter = DeepFilterNet::new(&weights);
            filter.set_attenuation_limit(limit);
            let mut energy = 0.0f64;
            for tick in 0..200 {
                let mut frame = voice.frame(false);
                // Un bruit plus fort que celui de la voix d'essai : du souffle à -30 dBFS environ.
                frame.iter_mut().for_each(|v| *v *= 10.0);
                filter.process(&mut frame);
                if tick >= 100 {
                    energy += f64::from(frame.iter().map(|v| v * v).sum::<f32>());
                }
            }
            energy
        };
        let (capped, full) = (run(12.0), run(100.0));
        assert!(capped > full, "le plafond garde plus de bruit : {capped} contre {full}");
    }

    /// Mémoire de la fenêtre, de la prévision, des moyennes et de l'état récurrent : une remise à
    /// zéro les efface toutes.
    #[test]
    fn reset_restarts_the_stream() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let weights = weights::load();
        let mut voice = Voice::new();
        let mut used = DeepFilterNet::new(&weights);
        for _ in 0..30 {
            used.process(&mut voice.frame(true));
        }
        used.reset();
        let mut fresh = DeepFilterNet::new(&weights);
        for _ in 0..10 {
            let [mut first, mut second] = [voice.frame(true); 2];
            used.process(&mut first);
            fresh.process(&mut second);
            assert_eq!(first, second);
        }
    }

    /// Mesure, non lancée par défaut : coût d'un pas de 10 ms sur 1 000 pas (bruit, voix d'essai,
    /// silence), en cycles du fil (`QueryThreadCycleTime`, que le temps de fil de Windows sous-estime
    /// jusqu'à 4 fois) et en temps mural ; médiane et 99e centile. En version optimisée, la barrière
    /// du lot s'applique : médiane sous 1 ms et 99e centile sous 3 ms.
    ///
    /// `cargo test --release --lib measure_the_cost_of_a_step -- --ignored --nocapture`
    #[test]
    #[ignore = "mesure : à lancer en version optimisée, sur un PC au repos puis chargé"]
    fn measure_the_cost_of_a_step() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let mut voice = Voice::new();
        let weights = weights::load();
        let mut filter = DeepFilterNet::new(&weights);
        let (limit, post) = crate::audio::dsp::dfn::stage::limits(4);
        filter.set_attenuation_limit(limit);
        filter.set_post_filter(post);
        let mut seed = 5u32;
        let mut cycles = Vec::new();
        let mut micros = Vec::new();
        for tick in 0..1_000 {
            let mut frame = match tick / 334 {
                // Bruit blanc à -26 dBFS environ.
                0 => std::array::from_fn(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    0.1 * ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
                }),
                1 => voice.frame(true),
                _ => [0.0; FRAME],
            };
            let (c0, t0) = (crate::voice::sante::cycles(), std::time::Instant::now());
            filter.process(&mut frame);
            cycles.push(crate::voice::sante::cycles().saturating_sub(c0));
            micros.push(t0.elapsed().as_secs_f64() * 1e6);
        }
        let pick = |v: &mut Vec<f64>, q: f64| {
            v.sort_by(f64::total_cmp);
            v[((v.len() - 1) as f64 * q) as usize]
        };
        let mut c: Vec<f64> = cycles.iter().map(|c| *c as f64).collect();
        let (c50, c99) = (pick(&mut c, 0.5), pick(&mut c, 0.99));
        let (m50, m99) = (pick(&mut micros, 0.5), pick(&mut micros, 0.99));
        println!("DeepFilterNet, pas de 10 ms ({}) : médiane {c50:.0} cycles ({m50:.0} µs), 99e centile {c99:.0} cycles ({m99:.0} µs)", if cfg!(debug_assertions) { "débogage" } else { "optimisé" });
        if !cfg!(debug_assertions) {
            assert!(m50 <= 1_000.0 && m99 <= 3_000.0, "barrière du lot dépassée : médiane {m50:.0} µs, 99e centile {m99:.0} µs");
        }
    }
}
