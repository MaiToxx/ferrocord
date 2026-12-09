//! Contrôle automatique du gain : ramène la voix vers un niveau cible,
//! sans gonfler le silence, et sans jamais écrêter (limiteur doux).

use super::level::{rms_db, FLOOR_DB};

/// Niveau visé pour la voix (efficace, dB pleine échelle).
pub const TARGET_DB: f32 = -18.0;
const MAX_GAIN_DB: f32 = 20.0;
const MIN_GAIN_DB: f32 = -20.0;
/// Sous ce niveau, la trame est du silence ou du bruit : le gain ne monte pas.
const ACTIVITY_DB: f32 = -50.0;
/// Une trame est de la voix si elle dépasse le bruit de fond appris d'au
/// moins cette marge : un bruit constant, même fort, ne fait pas monter le gain.
const VOICE_MARGIN_DB: f32 = 12.0;
/// Remontée du bruit de fond appris, par trame (1,5 dB/s) ; il descend tout de suite.
const FLOOR_RISE_DB: f32 = 0.03;
/// Baisse rapide (une voix forte est corrigée en quelques trames)…
const ATTACK: f32 = 0.3;
/// …remontée lente : 0,1 dB par trame de 20 ms, soit 5 dB/s.
const RELEASE_DB: f32 = 0.1;
/// Retour vers 0 dB hors voix : dix fois plus lent que la montée (0,5 dB/s).
/// Une voix faible, qui parle puis écoute à tour de rôle, garde son gain.
const RETURN_DB: f32 = 0.01;
/// Au-delà, le limiteur arrondit le signal au lieu de l'écrêter.
const KNEE: f32 = 0.9;
/// En f32, tanh atteint 1 : plafond explicite, sous la pleine échelle.
const CEILING: f32 = 0.999;

#[derive(Clone, Debug)]
pub struct Agc {
    gain_db: f32,
    /// Bruit de fond appris (dBFS).
    floor_db: f32,
}

impl Default for Agc {
    fn default() -> Self {
        Agc { gain_db: 0.0, floor_db: ACTIVITY_DB }
    }
}

fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

impl Agc {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Traite la trame sur place et rend son niveau d'avant le gain.
    pub fn process(&mut self, x: &mut [f32]) -> f32 {
        let level = rms_db(x);
        self.apply(x, level);
        level
    }

    /// Comme [`Agc::process`], le niveau de la trame (avant gain) étant déjà connu.
    pub fn apply(&mut self, x: &mut [f32], level: f32) {
        if x.is_empty() {
            return;
        }
        let before = self.gain_db;
        // Le bruit de fond descend tout de suite, remonte lentement.
        self.floor_db = if level < self.floor_db { level.max(FLOOR_DB) } else { (self.floor_db + FLOOR_RISE_DB).min(level) };
        if level > ACTIVITY_DB && level > self.floor_db + VOICE_MARGIN_DB {
            // Voix : le gain vise la cible.
            let wanted = (TARGET_DB - level).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            self.gain_db = if wanted < before { before + (wanted - before) * ATTACK } else { (before + RELEASE_DB).min(wanted) };
        } else if before > 0.0 {
            // Silence ou bruit constant : retour très lent vers 0 dB, jamais d'élan.
            self.gain_db = (before - RETURN_DB).max(0.0);
        } else if before < 0.0 {
            self.gain_db = (before + RETURN_DB).min(0.0);
        }
        // Gain interpolé sur la trame : pas de marche audible.
        let (g0, g1) = (db_to_lin(before), db_to_lin(self.gain_db));
        let step = (g1 - g0) / x.len() as f32;
        for (i, s) in x.iter_mut().enumerate() {
            *s = soft_limit(*s * (g0 + step * i as f32));
        }
    }
}

/// Écrêtage doux d'une trame sur place : ce qui précède l'encodeur quand le
/// gain automatique est coupé (il limite lui-même la trame sinon). Identité
/// sous le genou, puis arrondi : libopus ne reçoit jamais de crête plate.
pub fn limit_frame(x: &mut [f32]) {
    for s in x {
        *s = soft_limit(*s);
    }
}

/// Limiteur doux : identité sous `KNEE`, puis tend vers 1 sans l'atteindre.
fn soft_limit(s: f32) -> f32 {
    let a = s.abs();
    if a <= KNEE {
        return s;
    }
    let room = 1.0 - KNEE;
    (KNEE + room * ((a - KNEE) / room).tanh()).min(CEILING).copysign(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_frames(amp: f32, frames: usize) -> Vec<Vec<f32>> {
        (0..frames).map(|f| (0..960).map(|i| amp * (2.0 * std::f32::consts::PI * 440.0 * (f * 960 + i) as f32 / 48_000.0).sin()).collect()).collect()
    }

    fn run(amp: f32, seconds: usize) -> (Agc, Vec<f32>) {
        let mut agc = Agc::new();
        let mut last = Vec::new();
        // Un court silence d'abord : le bruit de fond de la pièce est appris,
        // comme avant toute vraie phrase.
        for _ in 0..15 {
            agc.process(&mut vec![1e-5f32; 960]);
        }
        for mut f in sine_frames(amp, seconds * 50) {
            agc.process(&mut f);
            last = f;
        }
        (agc, last)
    }

    #[test]
    fn quiet_voice_is_raised_toward_the_target() {
        // -43 dB efficace : relevé au maximum (+20 dB) en quelques secondes.
        let (agc, last) = run(0.01, 6);
        assert!((agc.gain_db() - MAX_GAIN_DB).abs() < 0.5, "{}", agc.gain_db());
        assert!(rms_db(&last) > -25.0);
        // -28 dB : atteint la cible.
        let (_, last) = run(0.056, 6);
        assert!((rms_db(&last) - TARGET_DB).abs() < 1.5, "{}", rms_db(&last));
    }

    #[test]
    fn loud_voice_is_lowered_without_clipping() {
        let (agc, last) = run(0.95, 2);
        assert!(agc.gain_db() < -8.0, "{}", agc.gain_db());
        assert!((rms_db(&last) - TARGET_DB).abs() < 2.0);
        let mut burst = vec![1.0f32; 960];
        Agc::new().process(&mut burst);
        assert!(burst.iter().all(|s| s.abs() < 1.0));
    }

    #[test]
    fn silence_is_not_pumped_up() {
        let (agc, _) = run(0.001, 5);
        assert_eq!(agc.gain_db(), 0.0);
    }

    /// Un bruit constant, même au-dessus du seuil d'activité, ne fait pas
    /// monter le gain ; et un gain monté retombe vers 0 dB dans le bruit.
    #[test]
    fn constant_noise_is_not_pumped_up_and_the_gain_returns() {
        let noise = |seed: &mut u32| -> Vec<f32> {
            (0..960)
                .map(|_| {
                    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    0.0097 * ((*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
                })
                .collect()
        };
        let mut seed = 1;
        let mut agc = Agc::new();
        for _ in 0..500 {
            let mut f = noise(&mut seed);
            assert!(rms_db(&f) > ACTIVITY_DB, "bruit à -45 dB, au-dessus de l'activité");
            agc.process(&mut f);
            assert!(agc.gain_db() < 0.5, "gain {}", agc.gain_db());
        }
        // Gain monté par une voix, puis silence : retour vers 0 dB.
        let (mut agc, _) = run(0.01, 6);
        assert!(agc.gain_db() > 15.0);
        for _ in 0..2500 {
            agc.process(&mut vec![1e-5f32; 960]);
        }
        assert!(agc.gain_db() < 0.5, "gain {}", agc.gain_db());
    }

    /// Une voix faible qui parle une seconde puis écoute une seconde, en
    /// boucle : le gain gagné en parlant n'est pas reperdu en écoutant.
    #[test]
    fn quiet_voice_keeps_its_gain_through_pauses() {
        let mut agc = Agc::new();
        for _ in 0..15 {
            agc.process(&mut vec![1e-5f32; 960]);
        }
        let voice = sine_frames(0.01, 50);
        for _ in 0..20 {
            for f in &voice {
                agc.process(&mut f.clone());
            }
            for _ in 0..50 {
                agc.process(&mut vec![1e-5f32; 960]);
            }
        }
        assert!(agc.gain_db() > 15.0, "{}", agc.gain_db());
    }

    #[test]
    fn limit_frame_never_reaches_full_scale_and_keeps_quiet_samples() {
        let mut x = [0.2, -0.5, 0.9, 1.5, -3.0, 200.0];
        limit_frame(&mut x);
        assert_eq!(&x[..3], &[0.2, -0.5, 0.9]);
        assert!(x[3] > 0.9 && x[3] < 1.0 && x[4] < -0.9 && x[4] > -1.0 && x[5] <= CEILING);
        assert!(x[3] <= x[5], "croissant");
    }

    #[test]
    fn limiter_is_continuous() {
        assert_eq!(soft_limit(0.5), 0.5);
        assert!((soft_limit(KNEE + 1e-4) - KNEE).abs() < 1e-3);
        assert!(soft_limit(-5.0) > -1.0 && soft_limit(-5.0) < -0.99);
    }
}
