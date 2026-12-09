//! Niveau d'une trame et porte de détection de la voix (seuil fixe ou
//! « automatique » d'après le bruit de fond).

/// Plancher des niveaux (silence numérique).
pub const FLOOR_DB: f32 = -100.0;

/// Niveau efficace d'une trame, en dB pleine échelle.
pub fn rms_db(x: &[f32]) -> f32 {
    if x.is_empty() {
        return FLOOR_DB;
    }
    let sum: f64 = x.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    let mean = sum / x.len() as f64;
    if mean <= 1e-10 { FLOOR_DB } else { ((10.0 * mean.log10()) as f32).max(FLOOR_DB) }
}

/// Seuil « automatique » : au-dessus du bruit de fond d'autant.
const AUTO_MARGIN_DB: f32 = 15.0;
/// Bornes du seuil automatique : jamais si bas qu'un souffle ouvre la
/// porte, jamais si haut qu'une voix normale ne l'ouvre plus.
const AUTO_MIN_DB: f32 = -70.0;
const AUTO_MAX_DB: f32 = -30.0;
/// Remontée du bruit de fond, par trame de 20 ms (1,5 dB/s) : une voix
/// continue ne passe pas pour du bruit, un bruit nouveau est appris en
/// quelques secondes.
const FLOOR_RISE_DB: f32 = 0.03;
/// Trames gardées ouvertes après la dernière trame forte (300 ms) : les
/// fins de mots ne sont pas coupées.
pub(crate) const HOLD_FRAMES: u32 = 15;
/// Hystérésis : une porte ouverte ne se referme que sous le seuil moins cette
/// marge. Un niveau qui oscille autour du seuil ne la fait plus battre.
pub const HYSTERESIS_DB: f32 = 3.0;
/// Fondu à l'ouverture et à la fermeture de la porte : 5 ms à 48 kHz.
pub const FADE_SAMPLES: usize = 240;

/// Fondu d'entrée : le début de la trame monte de 0 à 1 sur [`FADE_SAMPLES`].
pub fn fade_in(x: &mut [f32]) {
    for (i, s) in x.iter_mut().take(FADE_SAMPLES).enumerate() {
        *s *= i as f32 / FADE_SAMPLES as f32;
    }
}

/// Fondu de sortie : le début de la trame descend de 1 à 0 sur [`FADE_SAMPLES`],
/// le reste est du silence.
pub fn fade_out(x: &mut [f32]) {
    for (i, s) in x.iter_mut().enumerate() {
        *s *= if i < FADE_SAMPLES { 1.0 - i as f32 / FADE_SAMPLES as f32 } else { 0.0 };
    }
}

/// Porte de la détection de la voix, une décision par trame.
#[derive(Clone, Debug)]
pub struct VoiceGate {
    pub auto: bool,
    pub threshold_db: f32,
    floor_db: f32,
    hold: u32,
}

impl VoiceGate {
    pub fn new(auto: bool, threshold_db: f32) -> Self {
        VoiceGate { auto, threshold_db, floor_db: -60.0, hold: 0 }
    }

    /// Seuil en vigueur (celui réglé, ou celui déduit du bruit de fond).
    pub fn threshold(&self) -> f32 {
        if self.auto { (self.floor_db + AUTO_MARGIN_DB).clamp(AUTO_MIN_DB, AUTO_MAX_DB) } else { self.threshold_db }
    }

    /// Niveau de la trame ; renvoie « porte ouverte ».
    pub fn update(&mut self, level_db: f32) -> bool {
        // Le bruit de fond descend tout de suite, remonte lentement.
        self.floor_db = if level_db < self.floor_db { level_db.max(FLOOR_DB) } else { (self.floor_db + FLOOR_RISE_DB).min(level_db) };
        // Porte ouverte (maintien en cours) : le seuil de fermeture est plus bas.
        let threshold = if self.hold > 0 { self.threshold() - HYSTERESIS_DB } else { self.threshold() };
        if level_db >= threshold {
            self.hold = HOLD_FRAMES;
            return true;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return true;
        }
        false
    }

    /// Trame sans niveau exploitable (zéros exacts) : le maintien décroît
    /// sans que le bruit de fond appris ni le seuil bougent. Vrai tant que
    /// la porte reste maintenue ouverte.
    pub fn coast(&mut self) -> bool {
        if self.hold > 0 {
            self.hold -= 1;
            return true;
        }
        false
    }

    /// Retour à l'état initial (périphérique rouvert) : le bruit de fond
    /// appris et le maintien sont oubliés.
    pub fn reset(&mut self) {
        self.floor_db = -60.0;
        self.hold = 0;
    }

    /// Oublie le maintien (micro coupé) : au retour, une trame faible ne
    /// passe pas sur le reste d'un mot d'avant la coupure.
    pub fn reset_hold(&mut self) {
        self.hold = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(rms_db(&[]), FLOOR_DB);
        assert_eq!(rms_db(&[0.0; 960]), FLOOR_DB);
        assert!((rms_db(&[1.0; 960])).abs() < 1e-4);
        assert!((rms_db(&[0.1; 960]) + 20.0).abs() < 1e-3);
    }

    #[test]
    fn auto_gate_learns_the_room_and_opens_on_voice() {
        let mut g = VoiceGate::new(true, -40.0);
        // 10 s d'un bruit de fond à -55 dB : rien ne passe.
        for _ in 0..500 {
            assert!(!g.update(-55.0));
        }
        assert!(!g.update(-55.0));
        assert!((g.threshold() - (-40.0)).abs() < 1.0, "seuil {}", g.threshold());
        assert!(g.update(-25.0), "une voix ouvre la porte");
        // Fin de mot gardée, puis fermeture.
        assert!(g.update(-60.0));
        for _ in 0..HOLD_FRAMES {
            g.update(-60.0);
        }
        assert!(!g.update(-60.0));
    }

    /// Un niveau entre « seuil - 3 dB » et le seuil ne ferme pas une porte
    /// ouverte, et ne rouvre pas une porte fermée.
    #[test]
    fn hysteresis_keeps_a_wobbling_level_from_beating() {
        let mut g = VoiceGate::new(false, -40.0);
        assert!(!g.update(-41.5), "fermée : le seuil d'ouverture ne bouge pas");
        assert!(g.update(-38.0));
        // Le niveau retombe à 1,5 dB sous le seuil : la porte reste ouverte bien au-delà du maintien.
        for _ in 0..HOLD_FRAMES * 4 {
            assert!(g.update(-41.5));
        }
        // Sous le seuil de fermeture : le maintien décroît, puis la porte se ferme.
        for _ in 0..HOLD_FRAMES {
            assert!(g.update(-44.0));
        }
        assert!(!g.update(-44.0));
        // Oscillation de ±2 dB autour du seuil, une fois ouverte : jamais fermée.
        assert!(g.update(-38.0));
        for i in 0..400 {
            assert!(g.update(if i % 2 == 0 { -42.0 } else { -38.0 }));
        }
    }

    #[test]
    fn reset_forgets_the_floor_and_the_hold() {
        let mut g = VoiceGate::new(true, -40.0);
        for _ in 0..500 {
            g.update(-55.0);
        }
        g.update(-20.0);
        assert!((g.threshold() - (-40.0)).abs() < 1.0);
        g.reset();
        assert!(!g.coast(), "maintien oublié");
        assert!((g.threshold() - (-45.0)).abs() < 1e-3, "plancher revenu à -60 dB : {}", g.threshold());
    }

    /// Fondus de 240 échantillons, sans marche aux deux bouts.
    #[test]
    fn fades_have_no_step() {
        let mut x = vec![1.0f32; 960];
        fade_in(&mut x);
        assert_eq!(x[0], 0.0);
        assert!(x.windows(2).take(FADE_SAMPLES).all(|w| w[1] - w[0] <= 1.0 / FADE_SAMPLES as f32 + 1e-6));
        assert!((x[FADE_SAMPLES - 1] - 239.0 / 240.0).abs() < 1e-6 && x[FADE_SAMPLES] == 1.0);
        let mut y = vec![1.0f32; 960];
        fade_out(&mut y);
        assert_eq!(y[0], 1.0);
        assert!(y[FADE_SAMPLES - 1] < 0.01 && y[FADE_SAMPLES..].iter().all(|v| *v == 0.0));
        assert!(y.windows(2).all(|w| (w[0] - w[1]).abs() <= 1.0 / FADE_SAMPLES as f32 + 1e-6));
    }

    #[test]
    fn manual_threshold_is_used_as_is() {
        let mut g = VoiceGate::new(false, -20.0);
        assert!(!g.update(-25.0));
        assert!(g.update(-19.0));
        assert_eq!(g.threshold(), -20.0);
    }
}
