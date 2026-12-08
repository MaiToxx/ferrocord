// Adapté de Serein (crates/discord-voice/src/limiter.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
// L'idée de la rampe (un gain glissé sur une trame de 20 ms au lieu d'une
// marche) vient de là ; le code est écrit pour le moteur de Ferrocord.
//! Limiteur doux de la sortie et rampe de gain (la mesure de niveau est
//! `dsp::level::rms_db`).

/// Crête visée après réduction de gain (environ -0,9 dBFS).
const CEILING: f32 = 0.9;
/// Remontée du gain vers 1 par trame de 20 ms (constante d'environ 200 ms).
const RELEASE: f32 = 0.1;
/// Échantillons par voie d'une trame de 20 ms : durée de la rampe de gain.
const RAMP_FRAMES: usize = 960;

/// Gain qui glisse vers sa cible sur une trame de 20 ms au lieu de sauter :
/// un curseur de volume tiré ne fait pas de marche audible. Le premier gain
/// demandé est appliqué tout de suite (rien à glisser depuis le silence).
#[derive(Clone, Copy, Default)]
pub struct Ramp {
    /// Gain atteint ; `None` avant le premier appel.
    current: Option<f32>,
    /// Gain de départ et cible de la rampe en cours, échantillons déjà faits.
    from: f32,
    goal: f32,
    done: usize,
}

impl Ramp {
    /// Appelle `f(index, gain)` pour chacune des `frames` trames stéréo avec
    /// le gain de cet échantillon, puis garde le gain atteint : une tranche
    /// plus courte que 20 ms reprend là où la précédente s'est arrêtée, sur la
    /// même droite.
    pub fn run(&mut self, target: f32, frames: usize, mut f: impl FnMut(usize, f32)) {
        match self.current {
            None => (self.from, self.goal, self.done) = (target, target, RAMP_FRAMES),
            Some(now) if target != self.goal => (self.from, self.goal, self.done) = (now, target, 0),
            Some(_) => {}
        }
        let (from, goal, done) = (self.from, self.goal, self.done);
        let at = |k: usize| if k >= RAMP_FRAMES { goal } else { from + (goal - from) * k as f32 / RAMP_FRAMES as f32 };
        (0..frames).for_each(|i| f(i, at(done + i + 1)));
        self.done = (done + frames).min(RAMP_FRAMES);
        self.current = Some(at(self.done));
    }

    /// Ajoute `src` (stéréo entrelacé) multiplié par le gain à `out`.
    pub fn add(&mut self, out: &mut [f32], src: &[f32], target: f32) {
        let frames = out.len().min(src.len()) / 2;
        let (out, src) = (out.as_chunks_mut::<2>().0, src.as_chunks::<2>().0);
        self.run(target, frames, |i, g| {
            out[i][0] += src[i][0] * g;
            out[i][1] += src[i][1] * g;
        });
    }

    /// Multiplie `buf` (stéréo entrelacé) par le gain, sur place.
    pub fn scale(&mut self, buf: &mut [f32], target: f32) {
        // Volume à 100 % depuis toujours : rien à multiplier.
        if target == 1.0 && self.current.is_none_or(|c| c == 1.0) {
            // L'état entier, pas seulement `current` : un passage direct à 0 doit
            // lancer une rampe depuis 1, pas tomber d'un coup.
            *self = Self { current: Some(1.0), from: 1.0, goal: 1.0, done: RAMP_FRAMES };
            return;
        }
        let frames = buf.len() / 2;
        let pairs = buf.as_chunks_mut::<2>().0;
        self.run(target, frames, |i, g| {
            pairs[i][0] *= g;
            pairs[i][1] *= g;
        });
    }

    /// Le gain repart de zéro (personne rendue muette ou sourde) : le
    /// prochain gain demandé monte en 20 ms.
    pub fn mute(&mut self) {
        *self = Self { current: Some(0.0), from: 0.0, goal: 0.0, done: RAMP_FRAMES };
    }
}

/// Réduit le gain d'une tranche dès que sa crête dépasse le plafond (la
/// tranche entière sert d'anticipation, d'où une attaque immédiate sans
/// dépassement), puis le remonte lentement, en rampe le long de la tranche
/// pour ne pas claquer. Un coude doux, par sécurité, garde tout échantillon
/// sous 1. C'est le seul étage qui borne la sortie : il passe après le
/// mixage des voix, les sons, le fichier joué et le volume de sortie.
pub struct Limiter {
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}

impl Limiter {
    pub fn apply(&mut self, buf: &mut [f32]) {
        // Une valeur non finie (pilote ou fichier fautif) deviendrait NaN en
        // passant par le gain : elle est mise à zéro d'abord.
        let peak = buf.iter_mut().fold(0.0f32, |m, x| {
            if !x.is_finite() {
                *x = 0.0;
            }
            m.max(x.abs())
        });
        let target = if peak > CEILING { CEILING / peak } else { 1.0 };
        // La remontée vaut `RELEASE` par trame de 20 ms, quelle que soit la
        // longueur de la tranche rendue par le périphérique.
        let release = 1.0 - (1.0 - RELEASE).powf(buf.len() as f32 / (2 * RAMP_FRAMES) as f32);
        let mut to = if target < self.gain { target } else { (self.gain + (1.0 - self.gain) * release).min(target) };
        if to > 0.999 {
            to = 1.0;
        }
        let from = if to < self.gain { to } else { self.gain };
        self.gain = to;
        if from == 1.0 && to == 1.0 {
            return;
        }
        let n = buf.len().max(1) as f32;
        for (i, x) in buf.iter_mut().enumerate() {
            let g = from + (to - from) * (i as f32 / n);
            *x = soft_clip(*x * g);
        }
    }
}

fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= CEILING {
        return x;
    }
    // Un peu sous 1 - CEILING : en f32, tanh sature à 1 et le résultat toucherait 1.
    let knee = 0.99 - CEILING;
    (CEILING + knee * ((a - CEILING) / knee).tanh()).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiteur_empeche_l_ecretage_et_laisse_le_reste() {
        let mut l = Limiter::default();
        let mut quiet: Vec<f32> = (0..1920).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let orig = quiet.clone();
        l.apply(&mut quiet);
        assert_eq!(quiet, orig);
        for _ in 0..20 {
            // Trois voix pleines additionnées : crête 3.
            let mut loud: Vec<f32> = (0..1920).map(|i| 3.0 * (i as f32 * 0.05).sin()).collect();
            l.apply(&mut loud);
            assert!(loud.iter().all(|x| x.abs() < 1.0));
        }
        // Le gain remonte ensuite progressivement.
        let mut after = orig.clone();
        l.apply(&mut after);
        assert!(after.iter().all(|x| x.abs() < 0.3 + 1e-6));
        for _ in 0..100 {
            after = orig.clone();
            l.apply(&mut after);
        }
        assert!((after[100] - orig[100]).abs() < 0.01);
    }

    /// Le volume de sortie à 100 % depuis toujours, puis directement à 0 :
    /// la décroissance prend 960 échantillons par voie, sans marche.
    #[test]
    fn le_volume_de_sortie_de_100_a_0_glisse_sans_marche() {
        let mut r = Ramp::default();
        let mut a = vec![1.0f32; 1920];
        r.scale(&mut a, 1.0);
        assert!(a.iter().all(|x| *x == 1.0));
        let mut b = vec![1.0f32; 1920];
        r.scale(&mut b, 0.0);
        let left: Vec<f32> = b.chunks(2).map(|s| s[0]).collect();
        assert!((left[0] - (1.0 - 1.0 / 960.0)).abs() < 1e-6, "premier échantillon {}", left[0]);
        assert_eq!(left[959], 0.0);
        let worst = left.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max);
        assert!(worst < 2.0 / 960.0, "marche de {worst}");
    }

    /// Un saut de 1 à 0 décroît sur 960 échantillons par voie, sans marche.
    #[test]
    fn la_rampe_glisse_sur_une_trame_sans_marche() {
        let mut r = Ramp::default();
        let ones = vec![1.0f32; 1920];
        let mut a = vec![0.0f32; 1920];
        r.add(&mut a, &ones, 1.0);
        assert!(a.iter().all(|x| *x == 1.0), "le premier gain est appliqué tout de suite");
        let mut b = vec![0.0f32; 1920];
        r.add(&mut b, &ones, 0.0);
        let left: Vec<f32> = b.chunks(2).map(|s| s[0]).collect();
        assert!((left[0] - (1.0 - 1.0 / 960.0)).abs() < 1e-6);
        assert_eq!(left[959], 0.0);
        let worst = left.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max);
        assert!(worst < 2.0 / 960.0, "marche de {worst}");
        assert!(b.chunks(2).all(|s| s[0] == s[1]), "les deux voies suivent la même rampe");
        // Une fois arrivé, le gain tient.
        let mut c = vec![0.0f32; 1920];
        r.add(&mut c, &ones, 0.0);
        assert!(c.iter().all(|x| *x == 0.0));
    }

    /// Une rampe coupée en tranches rend la même courbe qu'une seule trame.
    #[test]
    fn la_rampe_est_la_meme_par_tranches() {
        let ones = vec![1.0f32; 1920];
        let mut whole = Ramp { current: Some(1.0), from: 1.0, goal: 1.0, done: RAMP_FRAMES };
        let mut a = vec![0.0f32; 1920];
        whole.add(&mut a, &ones, 0.25);
        let mut parts = Ramp { current: Some(1.0), from: 1.0, goal: 1.0, done: RAMP_FRAMES };
        let mut b = vec![0.0f32; 1920];
        for (o, s) in b.chunks_mut(200).zip(ones.chunks(200)) {
            parts.add(o, s, 0.25);
        }
        let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-5, "écart {worst}");
    }

    /// Voix et son court pleins (crête 2) : rien hors de ±1 et aucun palier
    /// plat ; une voix à -6 dBFS ne déclenche pas le limiteur.
    #[test]
    fn le_limiteur_ne_coupe_pas_la_crete_et_laisse_une_voix_a_moins_6_db() {
        let mut l = Limiter::default();
        let mut quiet: Vec<f32> = (0..1920).map(|i| 0.5 * (i as f32 * 0.05).sin()).collect();
        let orig = quiet.clone();
        l.apply(&mut quiet);
        assert_eq!(quiet, orig, "une voix à -6 dBFS ne déclenche pas le limiteur");
        let mut out = Vec::new();
        for _ in 0..10 {
            let mut loud: Vec<f32> = (0..1920).map(|i| 2.0 * (i as f32 * 0.05).sin()).collect();
            l.apply(&mut loud);
            out.extend(loud);
        }
        assert!(out.iter().all(|x| x.abs() < 1.0));
        // Pas de crête plate : un écrêtage dur laisse des échantillons de suite au plafond.
        let top = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let flat = out.windows(3).filter(|w| w.iter().all(|x| x.abs() >= top - 1e-6)).count();
        assert_eq!(flat, 0, "crête plate sur {flat} échantillons");
    }

    /// La remontée du gain suit le temps, pas le nombre d'appels.
    #[test]
    fn la_remontee_du_limiteur_ne_depend_pas_de_la_tranche() {
        let drive = |chunk: usize| {
            let mut l = Limiter::default();
            l.apply(&mut vec![3.0f32; 1920]);
            for _ in 0..(1920 / chunk) * 5 {
                l.apply(&mut vec![0.1f32; chunk]);
            }
            l.gain
        };
        assert!((drive(1920) - drive(480)).abs() < 0.01, "{} contre {}", drive(1920), drive(480));
    }

    #[test]
    fn une_valeur_non_finie_est_mise_a_zero() {
        let mut l = Limiter::default();
        let mut x = vec![0.2f32, f32::INFINITY, f32::NAN, -0.2];
        l.apply(&mut x);
        assert!(x.iter().all(|v| v.is_finite()));
    }
}
