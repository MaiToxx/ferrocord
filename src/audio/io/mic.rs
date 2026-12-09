// Adapté de RustCord (crates/voice/src/mic.rs), Copyright (c) 2026 Serein contributors, Copyright (c) 2026 VRonGitHub (RustCord), MIT.
//! Conditionnement du micro dans le rappel de capture, avant le découpage en
//! trames de 20 ms : les canaux du périphérique vers le mono, puis le
//! rééchantillonnage borné en bande vers 48 kHz pour les périphériques qui
//! tournent à une autre fréquence (casques Bluetooth à 16 kHz, interfaces à
//! 44,1 ou 96 kHz).
//!
//! Tout est alloué à l'avance (à la configuration, hors du fil temps réel) :
//! le travail par échantillon n'alloue rien.

/// Canaux au plus d'un périphérique de capture.
const MAX_CHANNELS: usize = 8;

/// Mono à partir des canaux du périphérique : la moyenne des canaux qui
/// portent la voix.
///
/// Un canal 30 dB sous le plus fort, ou en opposition de phase avec lui, est
/// laissé de côté. Les interfaces audio mettent le micro sur une seule entrée
/// d'une paire stéréo : moyenner l'entrée vide divise la voix par deux et y
/// mêle son bruit ; un canal inversé (certains réseaux de micros, périphériques
/// virtuels) annulerait la voix.
pub struct Downmix {
    channels: usize,
    weights: [f32; MAX_CHANNELS],
    /// Poids visés par la dernière décision : `weights` y glisse sans marche.
    target: [f32; MAX_CHANNELS],
    step: [f32; MAX_CHANNELS],
    glide_left: u32,
    glide: u32,
    /// Canal le plus fort de la dernière fenêtre décidée : la phase est jugée contre lui.
    reference: usize,
    energy: [f32; MAX_CHANNELS],
    correlation: [f32; MAX_CHANNELS],
    frames: u32,
    window: u32,
}

impl Downmix {
    pub fn new(channels: usize, rate: u32) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let mut weights = [0.0; MAX_CHANNELS];
        weights[..channels].fill(1.0 / channels as f32);
        Self {
            channels,
            weights,
            target: weights,
            step: [0.0; MAX_CHANNELS],
            glide_left: 0,
            // Glissement des poids sur environ 10 ms : pas de marche au changement.
            glide: (rate / 100).max(1),
            reference: 0,
            energy: [0.0; MAX_CHANNELS],
            correlation: [0.0; MAX_CHANNELS],
            frames: 0,
            // Décision toutes les 100 ms.
            window: (rate / 10).max(1),
        }
    }

    /// Une trame du périphérique (un échantillon par canal) vers un échantillon mono.
    pub fn mix(&mut self, frame: &[f32]) -> f32 {
        if self.channels == 1 || frame.len() < self.channels {
            return frame.first().copied().unwrap_or(0.0);
        }
        let reference = frame[self.reference];
        if self.glide_left > 0 {
            self.glide_left -= 1;
            for channel in 0..self.channels {
                self.weights[channel] = if self.glide_left == 0 { self.target[channel] } else { self.weights[channel] + self.step[channel] };
            }
        }
        let mut mono = 0.0;
        for (channel, &value) in frame.iter().enumerate().take(self.channels) {
            mono += value * self.weights[channel];
            self.energy[channel] += value * value;
            self.correlation[channel] += value * reference;
        }
        self.frames += 1;
        if self.frames >= self.window {
            self.decide();
        }
        mono
    }

    fn decide(&mut self) {
        let channels = self.channels;
        let (loudest, peak) = self.energy[..channels]
            .iter()
            .copied()
            .enumerate()
            .fold((0, 0.0f32), |best, (channel, energy)| if energy > best.1 { (channel, energy) } else { best });
        // Sous environ -80 dBFS rien ne se distingue : on garde le choix en cours.
        if peak.is_finite() && peak > self.frames as f32 * 1e-8 {
            let reference = self.energy[self.reference];
            let mut used = [false; MAX_CHANNELS];
            for channel in 0..channels {
                let energy = self.energy[channel];
                let loud = energy >= peak * 1e-3;
                let opposed = reference > 0.0 && self.correlation[channel] < -0.5 * (energy * reference).sqrt();
                used[channel] = channel == loudest || (loud && !opposed);
            }
            // La phase se juge contre la référence : un canal le plus fort mais
            // opposé garde le côté de la référence.
            if used[self.reference] && self.correlation[loudest] < -0.5 * (peak * reference).sqrt() {
                used[loudest] = false;
            }
            let count = used[..channels].iter().filter(|used| **used).count().max(1);
            for channel in 0..channels {
                self.target[channel] = if used[channel] { 1.0 / count as f32 } else { 0.0 };
                self.step[channel] = (self.target[channel] - self.weights[channel]) / self.glide as f32;
            }
            self.glide_left = self.glide;
            if used[loudest] {
                self.reference = loudest;
            }
        }
        self.energy = [0.0; MAX_CHANNELS];
        self.correlation = [0.0; MAX_CHANNELS];
        self.frames = 0;
    }
}

/// Passages par zéro du filtre passe-bas de chaque côté d'un échantillon de
/// sortie, comptés à la plus basse des deux fréquences. 32 donne une bande
/// coupée proche de -60 dB avec la fenêtre de Kaiser ci-dessous.
const ZEROS: usize = 32;
/// Phases de filtre précalculées au plus. Les fréquences courantes en
/// demandent moins (44,1 kHz : 160, 16 kHz : 3, 96 kHz : 1) ; une fréquence
/// inhabituelle prend la plus proche des 1024 phases.
const MAX_PHASES: usize = 1024;
/// Bord de la bande passante, en part de la fréquence de Nyquist la plus basse.
const CUTOFF: f64 = 0.9;
/// Forme de la fenêtre de Kaiser pour environ 60 dB d'atténuation.
const KAISER_BETA: f64 = 5.65;

/// Conversion polyphasée en sinus cardinal fenêtré, bornée en bande, de la
/// fréquence du périphérique vers 48 kHz.
///
/// L'interpolation cubique qu'elle remplace pour la capture reflète la voix
/// d'un casque à 16 kHz en images métalliques et replie l'ultrason d'un micro
/// à 96 kHz dans la bande de la voix.
pub struct Resampler {
    /// Un filtre normalisé de `taps` coefficients par phase de sortie, à la suite.
    filters: Box<[f32]>,
    taps: usize,
    phases: usize,
    /// Les `taps` derniers échantillons d'entrée, écrits deux fois pour qu'une
    /// fenêtre soit toujours contiguë.
    history: Box<[f32]>,
    write: usize,
    primed: bool,
    /// Où tombe la prochaine sortie entre les deux entrées centrales :
    /// `position / denominator` échantillons d'entrée, avançant de
    /// `step / denominator` par sortie (exact, sans dérive).
    position: u64,
    step: u64,
    denominator: u64,
}

impl Resampler {
    /// `None` à 48 kHz, où les échantillons passent tels quels.
    pub fn new(rate: u32) -> Option<Self> {
        if rate == 48_000 || rate == 0 {
            return None;
        }
        let gcd = |mut a: u64, mut b: u64| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let divisor = gcd(u64::from(rate), 48_000);
        let (step, denominator) = (u64::from(rate) / divisor, 48_000 / divisor);
        let phases = (denominator as usize).min(MAX_PHASES);
        // Passages par zéro par échantillon d'entrée, et entrées atteintes de chaque côté.
        let scale = (48_000.0 / f64::from(rate)).min(1.0);
        let half = (ZEROS as f64 / scale).ceil() as usize;
        let taps = 2 * half;
        let bessel = |x: f64| {
            // I0 par sa série ; converge vite pour les arguments d'ici.
            let (mut sum, mut term, mut k) = (1.0f64, 1.0f64, 1.0f64);
            while term > 1e-12 * sum {
                term *= (x / (2.0 * k)).powi(2);
                sum += term;
                k += 1.0;
            }
            sum
        };
        let kernel = |z: f64| {
            if z >= ZEROS as f64 {
                return 0.0;
            }
            let u = std::f64::consts::PI * CUTOFF * z;
            let sinc = if u == 0.0 { 1.0 } else { u.sin() / u };
            let edge = z / ZEROS as f64;
            sinc * bessel(KAISER_BETA * (1.0 - edge * edge).sqrt()) / bessel(KAISER_BETA)
        };
        let mut filters = Vec::with_capacity(phases * taps);
        let mut filter = vec![0.0f64; taps];
        for phase in 0..phases {
            let centre = (half - 1) as f64 + phase as f64 / phases as f64;
            for (tap, h) in filter.iter_mut().enumerate() {
                *h = kernel((tap as f64 - centre).abs() * scale);
            }
            // Gain unité à chaque phase.
            let sum: f64 = filter.iter().sum();
            filters.extend(filter.iter().map(|h| (h / sum) as f32));
        }
        Some(Self {
            filters: filters.into_boxed_slice(),
            taps,
            phases,
            history: vec![0.0; 2 * taps].into_boxed_slice(),
            write: 0,
            primed: false,
            position: 0,
            step,
            denominator,
        })
    }

    /// Sorties au plus pour `frames` entrées (taille du tampon de sortie).
    pub fn max_output(rate: u32, frames: usize) -> usize {
        if rate == 0 { frames } else { (frames as u64 * 48_000).div_ceil(u64::from(rate)) as usize + 2 }
    }

    pub fn reset(&mut self) {
        self.primed = false;
        self.write = 0;
        self.position = 0;
    }

    /// Prend un échantillon d'entrée et remet à `emit` chaque échantillon à
    /// 48 kHz désormais dû. La sortie suit l'entrée de la moitié du filtre
    /// (0,7 ms à 44,1 kHz).
    pub fn process(&mut self, sample: f32, mut emit: impl FnMut(f32)) {
        let taps = self.taps;
        if self.primed {
            self.history[self.write] = sample;
            self.history[self.write + taps] = sample;
            self.write = (self.write + 1) % taps;
        } else {
            // Départ sur un signal stable plutôt qu'une marche depuis le silence.
            self.history.fill(sample);
            self.primed = true;
        }
        let window = &self.history[self.write..self.write + taps];
        while self.position < self.denominator {
            let phase = (self.position * self.phases as u64 / self.denominator) as usize;
            let filter = &self.filters[phase * taps..(phase + 1) * taps];
            emit(window.iter().zip(filter).map(|(x, h)| x * h).sum());
            self.position += self.step;
        }
        self.position -= self.denominator;
    }

    /// Traite un bloc d'entrée et range les sorties au début de `out` (ce qui
    /// ne tient pas est perdu : `out` est dimensionné par [`Self::max_output`]).
    /// Rend le nombre de sorties écrites.
    pub fn process_block(&mut self, input: &[f32], out: &mut [f32]) -> usize {
        let mut written = 0;
        for &x in input {
            self.process(x, |y| {
                if let Some(slot) = out.get_mut(written) {
                    *slot = y;
                    written += 1;
                }
            });
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fait passer une sinusoïde de `frequency` Hz depuis `rate` et mesure
    /// son amplitude puis tout le reste (images, repliements).
    fn tone_through(rate: u32, frequency: f64) -> (f64, f64) {
        let mut resampler = Resampler::new(rate).unwrap();
        let mut output = Vec::new();
        for n in 0..rate as usize / 2 {
            let x = (2.0 * std::f64::consts::PI * frequency * n as f64 / f64::from(rate)).sin() as f32 * 0.5;
            resampler.process(x, |y| output.push(y));
        }
        // On saute le début ; on ajuste la sinusoïde attendue à 48 kHz et on regarde le reste.
        let output = &output[4800..];
        let (mut sin, mut cos) = (0.0, 0.0);
        for (n, &y) in output.iter().enumerate() {
            let w = 2.0 * std::f64::consts::PI * frequency * n as f64 / 48_000.0;
            sin += f64::from(y) * w.sin();
            cos += f64::from(y) * w.cos();
        }
        let len = output.len() as f64;
        let (a, b) = (2.0 * sin / len, 2.0 * cos / len);
        let amplitude = (a * a + b * b).sqrt();
        let residual: f64 = output
            .iter()
            .enumerate()
            .map(|(n, &y)| {
                let w = 2.0 * std::f64::consts::PI * frequency * n as f64 / 48_000.0;
                (f64::from(y) - a * w.sin() - b * w.cos()).powi(2)
            })
            .sum::<f64>()
            / len;
        (amplitude, residual.sqrt())
    }

    #[test]
    fn resampling_keeps_the_voice_band_and_rejects_images() {
        for rate in [16_000, 44_100, 96_000] {
            for frequency in [300.0, 1_000.0, 3_000.0, 6_000.0] {
                let (amplitude, residual) = tone_through(rate, frequency);
                assert!((amplitude - 0.5).abs() < 0.005, "{rate} Hz, tonalité {frequency} Hz : {amplitude}");
                // Images et repliements à 55 dB au moins sous la tonalité.
                assert!(residual < 0.5 * 10f64.powf(-55.0 / 20.0), "{rate} Hz, {frequency} Hz : {residual}");
            }
        }
    }

    #[test]
    fn nothing_to_do_at_48_khz() {
        assert!(Resampler::new(48_000).is_none());
        assert!(Resampler::new(0).is_none());
    }

    #[test]
    fn output_count_follows_the_ratio_and_fits_the_buffer() {
        for rate in [8_000, 16_000, 22_050, 44_100, 88_200, 96_000, 192_000] {
            let mut resampler = Resampler::new(rate).unwrap();
            let input = vec![0.1f32; 1024];
            let mut out = vec![0.0f32; Resampler::max_output(rate, 1024)];
            let mut total = 0;
            for _ in 0..50 {
                let n = resampler.process_block(&input, &mut out);
                assert!(n < out.len(), "{rate} Hz : {n} sorties pour un tampon de {}", out.len());
                total += n;
            }
            let expected = 50 * 1024 * 48_000 / rate as usize;
            assert!(total.abs_diff(expected) <= 2, "{rate} Hz : {total} pour {expected}");
        }
    }

    #[test]
    fn downmix_leaves_out_silent_and_inverted_channels() {
        let voice = |n: usize| (n as f32 * 0.05).sin() * 0.3;
        // Une interface stéréo dont le micro n'est que sur l'entrée 1.
        let mut mix = Downmix::new(2, 48_000);
        let mut last = 0.0;
        for n in 0..9_600 {
            last = mix.mix(&[voice(n), 0.000_01]);
        }
        assert!((last - voice(9_599)).abs() < 1e-4, "l'entrée vivante à plein niveau");
        // Deux canaux vivants : moyenne.
        let mut mix = Downmix::new(2, 48_000);
        for n in 0..9_600 {
            last = mix.mix(&[voice(n), voice(n) * 0.5]);
        }
        assert!((last - voice(9_599) * 0.75).abs() < 1e-4);
        // Un second canal inversé annulerait la voix.
        let mut mix = Downmix::new(2, 48_000);
        for n in 0..9_600 {
            last = mix.mix(&[voice(n), -voice(n)]);
        }
        assert!((last - voice(9_599)).abs() < 1e-4);
        // Le silence ne décide rien.
        let mut mix = Downmix::new(2, 48_000);
        for _ in 0..9_600 {
            mix.mix(&[0.0, 0.0]);
        }
        assert_eq!(mix.mix(&[1.0, 1.0]), 1.0);
    }

    /// Le changement de poids glisse : pas de marche au début de la phrase.
    #[test]
    fn weights_glide_without_a_step() {
        let mut state = 0x1234_5678u32;
        let mut noise = move |amp: f32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as f32 / 8_388_608.0 - 1.0) * amp
        };
        let (n1, n2) = (3.2e-4, 3.2e-5);
        let mut mix = Downmix::new(2, 48_000);
        let mut input = Vec::new();
        let mut out = Vec::new();
        for n in 0..28_800 {
            let voice = if n >= 14_400 { 0.5 * (n as f32 * 0.05).sin() } else { 0.0 };
            let a = noise(n1) + voice;
            let b = noise(n2);
            input.push(a);
            out.push(mix.mix(&[a, b]));
        }
        let worst = |v: &[f32]| v.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        let (w_in, w_out) = (worst(&input[..]), worst(&out[..]));
        assert!(w_out <= w_in * 1.05 + 1e-3, "marche de {w_out} pour {w_in} en entrée");
        let last = out[28_799];
        assert!((last - input[28_799]).abs() < 1e-3, "la voix finit à plein niveau");
    }

    #[test]
    fn mono_and_short_frames_pass_through() {
        let mut mix = Downmix::new(1, 48_000);
        assert_eq!(mix.mix(&[0.25]), 0.25);
        let mut mix = Downmix::new(2, 48_000);
        assert_eq!(mix.mix(&[]), 0.0);
        assert_eq!(mix.mix(&[0.5]), 0.5);
    }
}
