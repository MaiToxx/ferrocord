//! Annulation d'écho, version légère : ce que le micro reprend du son joué.
//! C'est le repli de l'AEC3 de WebRTC (`webrtc.rs`, la chaîne par défaut) : il
//! sert quand celui-ci ne peut pas être créé, ou tombe en panne en cours d'appel.
//!
//! 1. Estimation du retard entre la trame lue et son écho (jusqu'à 250 ms),
//!    par corrélation des enveloppes par blocs de 1 ms : peu coûteux, et
//!    insensible à la coloration de la pièce.
//! 2. Filtre adaptatif NLMS de 512 coefficients (10,7 ms) placé à ce retard :
//!    il apprend le trajet haut-parleur → micro et retranche l'écho prévu.
//!    L'apprentissage est figé quand l'utilisateur parle en même temps
//!    (détecteur de Geigel), pour ne pas effacer sa voix.
//! 3. Atténuation du résidu (12 dB) quand seul l'écho est présent.
//!
//! Limites : un écho plus long que 10 ms après son arrivée (grande pièce
//! réverbérante) n'est que partiellement retranché ; le résidu est alors
//! surtout traité par l'atténuation et la suppression de bruit.
//! Tout est alloué à la création : rien n'alloue pendant le traitement.

/// Bloc d'analyse : 1 ms à 48 kHz.
pub const BLOCK: usize = 48;
const MAX_DELAY_BLOCKS: usize = 250;
const ENV_LEN: usize = MAX_DELAY_BLOCKS + 1;
const TAPS: usize = 512;
/// Le filtre commence un peu avant le retard estimé (incertitude d'un bloc).
const MARGIN: usize = 2 * BLOCK;
const HIST: usize = MAX_DELAY_BLOCKS * BLOCK + TAPS + BLOCK;
const MU: f32 = 0.5;
/// Lissage des enveloppes et de la corrélation (constante de temps 0,5 s).
const BETA: f32 = 0.002;
/// Blocs pendant lesquels le nouveau retard doit rester le meilleur avant d'être adopté.
const STABLE_BLOCKS: u32 = 100;
/// Son joué en dessous : rien à annuler.
const SILENT: f32 = 1e-4;
/// Voix locale plus forte que le son joué (crête) : double parole.
const GEIGEL: f32 = 1.0;
const TALK_HOLD_BLOCKS: u32 = 30;
const NLP_FLOOR: f32 = 0.25;

pub struct EchoCanceller {
    /// Son joué ; les `HIST` derniers échantillons se terminent à `end`.
    buf: Vec<f32>,
    end: usize,
    w: Vec<f32>,
    far_env: Vec<f32>,
    corr: Vec<f32>,
    block: usize,
    mean_near: f32,
    mean_far: f32,
    delay: usize,
    candidate: usize,
    stable: u32,
    talk_hold: u32,
    nlp_gain: f32,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller {
    pub fn new() -> Self {
        EchoCanceller {
            buf: vec![0.0; 2 * HIST],
            end: HIST,
            w: vec![0.0; TAPS],
            far_env: vec![0.0; ENV_LEN],
            corr: vec![0.0; ENV_LEN],
            block: 0,
            mean_near: 0.0,
            mean_far: 0.0,
            delay: 0,
            candidate: 0,
            stable: 0,
            talk_hold: 0,
            nlp_gain: 1.0,
        }
    }

    /// Oublie le trajet appris (sans allouer).
    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.end = HIST;
        self.w.fill(0.0);
        self.far_env.fill(0.0);
        self.corr.fill(0.0);
        (self.block, self.mean_near, self.mean_far, self.delay, self.candidate, self.stable, self.talk_hold, self.nlp_gain) = (0, 0.0, 0.0, 0, 0, 0, 0, 1.0);
    }

    /// Retard estimé de l'écho, en échantillons.
    pub fn delay_samples(&self) -> usize {
        self.delay * BLOCK
    }

    /// `near` : trame captée, traitée sur place par blocs de 1 ms (un reste
    /// plus court passe tel quel) ; `far` : son joué au même moment (plus
    /// court : complété par du silence).
    pub fn process(&mut self, near: &mut [f32], far: &[f32]) {
        for (b, chunk) in near.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
            let fb = far_block(far, b);
            // Micro à zéro exact (coupé au matériel) : rien à retrancher, et
            // surtout rien à apprendre ni à désapprendre. Le bloc reste nul ;
            // le filtre et le retard appris servent à la reprise.
            if chunk.iter().all(|s| *s == 0.0) {
                self.note_far(&fb);
                continue;
            }
            self.push_far(&fb);
            self.track_delay(&chunk[..], &fb);
            self.cancel(&mut chunk[..]);
        }
    }

    /// Fait avancer l'historique du son joué sans traiter de micro (micro
    /// coupé) : le retard et le filtre appris restent valables à la reprise.
    pub fn feed_far(&mut self, far: &[f32]) {
        for b in 0..far.len() / BLOCK {
            let fb = far_block(far, b);
            self.note_far(&fb);
        }
    }

    /// Historique et enveloppe du son joué, sans corrélation ni filtrage.
    fn note_far(&mut self, fb: &[f32; BLOCK]) {
        self.push_far(fb);
        let k = self.block;
        self.block += 1;
        self.far_env[k % ENV_LEN] = env(fb);
    }

    fn push_far(&mut self, fb: &[f32; BLOCK]) {
        if self.end + BLOCK > self.buf.len() {
            self.buf.copy_within(self.end - HIST..self.end, 0);
            self.end = HIST;
        }
        self.buf[self.end..self.end + BLOCK].copy_from_slice(fb);
        self.end += BLOCK;
    }

    fn track_delay(&mut self, near: &[f32], far: &[f32; BLOCK]) {
        let (ne, fe) = (env(near), env(far));
        let k = self.block;
        self.block += 1;
        self.far_env[k % ENV_LEN] = fe;
        if fe < SILENT {
            return;
        }
        self.mean_near = flush(self.mean_near + BETA * (ne - self.mean_near));
        self.mean_far = flush(self.mean_far + BETA * (fe - self.mean_far));
        let n = ne - self.mean_near;
        for d in 0..ENV_LEN.min(k + 1) {
            let f = self.far_env[(k - d) % ENV_LEN] - self.mean_far;
            self.corr[d] = flush(self.corr[d] + BETA * (n * f - self.corr[d]));
        }
        let Some((best, peak)) = self.corr.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)) else { return };
        if peak <= 0.0 {
            return;
        }
        if best.abs_diff(self.candidate) <= 1 {
            self.stable = self.stable.saturating_add(1);
        } else {
            (self.candidate, self.stable) = (best, 0);
        }
        if self.stable >= STABLE_BLOCKS && self.candidate.abs_diff(self.delay) > 1 {
            let before = self.first_tap_lag();
            self.delay = self.candidate;
            // Le trajet appris suit le retard : les coefficients sont décalés,
            // pas effacés (une gigue de l'anneau ne coûte plus le réapprentissage).
            let shift = self.first_tap_lag() as isize - before as isize;
            self.shift_taps(shift);
            self.talk_hold = 0;
        }
    }

    /// Retard, en échantillons, du premier coefficient du filtre.
    fn first_tap_lag(&self) -> usize {
        (self.delay * BLOCK).saturating_sub(MARGIN)
    }

    /// Le coefficient `k` devient le `k + by` : même retard d'écho, fenêtre déplacée.
    fn shift_taps(&mut self, by: isize) {
        let n = by.unsigned_abs();
        if n >= TAPS {
            self.w.fill(0.0);
        } else if by > 0 {
            self.w.copy_within(0..TAPS - n, n);
            self.w[..n].fill(0.0);
        } else if by < 0 {
            self.w.copy_within(n..TAPS, 0);
            self.w[TAPS - n..].fill(0.0);
        }
    }

    fn cancel(&mut self, chunk: &mut [f32]) {
        let d0 = self.first_tap_lag();
        let first = self.end - BLOCK;
        let lo = first - d0 + 1 - TAPS;
        let span = &self.buf[lo..first + BLOCK - d0];
        let far_max = span.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if far_max < SILENT {
            self.nlp_gain += 0.3 * (1.0 - self.nlp_gain);
            return;
        }
        let near_max = chunk.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if near_max > GEIGEL * far_max {
            self.talk_hold = TALK_HOLD_BLOCKS;
        }
        let adapt = self.talk_hold == 0;
        self.talk_hold = self.talk_hold.saturating_sub(1);

        let buf = &self.buf;
        let w = &mut self.w;
        let mut energy: f32 = buf[lo..lo + TAPS].iter().map(|x| x * x).sum();
        let (mut ed, mut ee) = (0.0f32, 0.0f32);
        for (i, s) in chunk.iter_mut().enumerate() {
            let start = lo + i;
            let win = &buf[start..start + TAPS];
            if i > 0 {
                energy = (energy + win[TAPS - 1] * win[TAPS - 1] - buf[start - 1] * buf[start - 1]).max(0.0);
            }
            let y = dot(w, win);
            let d = *s;
            let e = d - y;
            if adapt {
                let g = MU * e / (energy + 1e-6 * TAPS as f32);
                for (a, b) in w.iter_mut().zip(win) {
                    *a += g * b;
                }
            }
            ed += d * d;
            ee += e * e;
            *s = e;
        }
        // Filtre parti dans le décor (changement brutal du trajet) : on réapprend.
        if adapt && ed > 1e-8 && ee > 4.0 * ed {
            self.w.fill(0.0);
            chunk.iter_mut().for_each(|s| *s = 0.0);
        }
        let target = if adapt && ee < 0.1 * ed { NLP_FLOOR } else { 1.0 };
        self.nlp_gain += 0.3 * (target - self.nlp_gain);
        let g = self.nlp_gain;
        chunk.iter_mut().for_each(|s| *s *= g);
    }
}

/// Enveloppe efficace d'un bloc.
fn env(x: &[f32]) -> f32 {
    (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
}

/// Le bloc `b` du son joué, complété par du silence s'il est plus court.
fn far_block(far: &[f32], b: usize) -> [f32; BLOCK] {
    let mut fb = [0.0f32; BLOCK];
    if let Some(src) = far.get(b * BLOCK..) {
        let n = src.len().min(BLOCK);
        fb[..n].copy_from_slice(&src[..n]);
    }
    fb
}

/// Sous 1e-30, une moyenne ne compte plus : zéro plutôt qu'un nombre
/// sous-normal, très lent à calculer.
fn flush(v: f32) -> f32 {
    if v.abs() < 1e-30 { 0.0 } else { v }
}

/// Produit scalaire en seize sommes menées de front. L'addition des nombres
/// à virgule n'est pas associative : écrite comme une seule somme, elle est
/// calculée terme après terme, chacun attendant le précédent (512 additions
/// à la file par échantillon : 1,3 % d'un cœur mesuré quand quelqu'un parle).
/// En seize sommes indépendantes, le compilateur en traite quatre ou huit par
/// instruction : 0,3 %.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((ca, ra), (cb, rb)) = (a.as_chunks::<16>(), b.as_chunks::<16>());
    let mut acc = [0.0f32; 16];
    for (x, y) in ca.iter().zip(cb) {
        for k in 0..16 {
            acc[k] += x[k] * y[k];
        }
    }
    acc.iter().sum::<f32>() + ra.iter().zip(rb).map(|(x, y)| x * y).sum::<f32>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::level::rms_db;

    fn noise(seed: u32, amp: f32, n: usize) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    /// Écho d'une pièce simple : 80,6 ms de retard, deux réflexions.
    fn echo_of(far: &[f32]) -> Vec<f32> {
        const D: usize = 3870;
        (0..far.len()).map(|i| if i >= D + 7 { 0.6 * far[i - D] + 0.2 * far[i - D - 7] } else { 0.0 }).collect()
    }

    fn run(aec: &mut EchoCanceller, near: &mut [f32], far: &[f32]) {
        for (n, f) in near.chunks_mut(960).zip(far.chunks(960)) {
            aec.process(n, f);
        }
    }

    #[test]
    fn synthetic_echo_is_attenuated() {
        let far = noise(1, 0.3, 48_000 * 4);
        let mut near = echo_of(&far);
        for (s, n) in near.iter_mut().zip(noise(2, 1e-4, far.len())) {
            *s += n;
        }
        let before = rms_db(&near[48_000 * 3..]);
        let mut aec = EchoCanceller::new();
        run(&mut aec, &mut near, &far);
        let after = rms_db(&near[48_000 * 3..]);
        assert!(aec.delay_samples().abs_diff(3870) <= BLOCK, "retard estimé {}", aec.delay_samples());
        assert!(before - after > 20.0, "avant {before:.1} dB, après {after:.1} dB");
    }

    #[test]
    fn local_voice_survives_double_talk() {
        let n = 48_000 * 5;
        let far = noise(3, 0.3, n);
        let voice = noise(4, 0.3, n);
        let echo = echo_of(&far);
        // 3 s d'écho seul (apprentissage), puis la voix locale s'y ajoute.
        let mut near: Vec<f32> = (0..n).map(|i| echo[i] + if i >= 48_000 * 3 { voice[i] } else { 0.0 }).collect();
        let mut aec = EchoCanceller::new();
        run(&mut aec, &mut near, &far);
        let kept = rms_db(&near[48_000 * 4..]);
        let voice_alone = rms_db(&voice[48_000 * 4..]);
        assert!((kept - voice_alone).abs() < 3.0, "voix {voice_alone:.1} dB, sortie {kept:.1} dB");
    }

    /// Micro nul (coupé au matériel) pendant que du son est joué : aucune
    /// valeur sous-normale dans les moyennes ni dans la corrélation.
    #[test]
    fn zero_microphone_leaves_no_subnormal() {
        let mut aec = EchoCanceller::new();
        let far = noise(7, 0.3, BLOCK * 60_000);
        // Un peu d'activité d'abord, pour que les moyennes ne soient pas nulles.
        let near = noise(8, 0.2, BLOCK * 200);
        for (n, f) in near.chunks(BLOCK).zip(far.chunks(BLOCK)) {
            aec.track_delay(n, f.try_into().unwrap());
        }
        let zeros = [0.0f32; BLOCK];
        for f in far.chunks(BLOCK) {
            aec.track_delay(&zeros, f.try_into().unwrap());
        }
        let ok = |v: f32| v == 0.0 || v.is_normal();
        assert!(ok(aec.mean_near) && ok(aec.mean_far), "{} {}", aec.mean_near, aec.mean_far);
        assert!(aec.corr.iter().all(|c| ok(*c)));
    }

    /// 8 s d'apprentissage avec écho, puis 2 s de micro nul avec du son joué :
    /// sortie entièrement nulle, retard et filtre gardés ; au retour de
    /// l'écho, l'atténuation est immédiate.
    #[test]
    fn zero_microphone_gives_silence_and_keeps_what_was_learned() {
        let n = 48_000 * 12;
        let far = noise(11, 0.3, n);
        let echo = echo_of(&far);
        let mut aec = EchoCanceller::new();
        let learn = 48_000 * 8;
        let mut near = echo[..learn].to_vec();
        run(&mut aec, &mut near, &far[..learn]);
        let delay = aec.delay_samples();
        assert!(delay.abs_diff(3870) <= BLOCK);
        let w_before = aec.w.clone();
        let mut zeros = vec![0.0f32; 48_000 * 2];
        run(&mut aec, &mut zeros, &far[learn..learn + 48_000 * 2]);
        assert!(zeros.iter().all(|s| *s == 0.0), "un micro nul ressort nul");
        assert_eq!(aec.delay_samples(), delay, "le retard ne dérive pas");
        assert_eq!(aec.w, w_before, "le filtre est gardé");
        // Reprise : l'écho est atténué dès la première centaine de millisecondes.
        let from = learn + 48_000 * 2;
        let mut back = echo[from..from + 4_800].to_vec();
        let before = rms_db(&back);
        run(&mut aec, &mut back, &far[from..from + 4_800]);
        assert!(before - rms_db(&back) > 12.0, "avant {before:.1} dB, après {:.1} dB", rms_db(&back));
    }

    /// Micro coupé : l'historique du son joué avance sans traitement, et
    /// l'écho est retranché dès la reprise, sans réapprendre le retard.
    #[test]
    fn feeding_far_while_muted_keeps_the_echo_cancelled_on_resume() {
        let n = 48_000 * 17;
        let far = noise(12, 0.3, n);
        let echo = echo_of(&far);
        let mut aec = EchoCanceller::new();
        let learn = 48_000 * 6;
        let mut near = echo[..learn].to_vec();
        run(&mut aec, &mut near, &far[..learn]);
        let delay = aec.delay_samples();
        // 10 s de micro coupé : seule la référence avance.
        for f in far[learn..learn + 48_000 * 10].chunks(960) {
            aec.feed_far(f);
        }
        assert_eq!(aec.delay_samples(), delay);
        let from = learn + 48_000 * 10;
        let mut back = echo[from..from + 4_800].to_vec();
        let before = rms_db(&back);
        run(&mut aec, &mut back, &far[from..from + 4_800]);
        assert!(before - rms_db(&back) > 12.0, "avant {before:.1} dB, après {:.1} dB", rms_db(&back));
    }

    /// Un changement de retard décale le filtre au lieu de l'effacer.
    #[test]
    fn delay_change_shifts_the_taps() {
        let mut aec = EchoCanceller::new();
        for (k, w) in aec.w.iter_mut().enumerate() {
            *w = k as f32 + 1.0;
        }
        aec.shift_taps(3);
        assert_eq!(&aec.w[..4], &[0.0, 0.0, 0.0, 1.0]);
        assert_eq!(aec.w[TAPS - 1], (TAPS - 3) as f32);
        aec.shift_taps(-3);
        assert_eq!(aec.w[0], 1.0);
        assert_eq!(&aec.w[TAPS - 3..], &[0.0; 3]);
        aec.shift_taps(TAPS as isize);
        assert!(aec.w.iter().all(|w| *w == 0.0));
    }

    /// Le trajet de l'écho s'allonge de 96 échantillons (2 ms) toutes les 6 s :
    /// à chaque adoption du nouveau retard, le filtre appris est décalé (ni
    /// effacé, ni décalé à l'envers), et l'écho reste atténué de 20 à 40 ms après.
    /// (Un glissement d'un échantillon toutes les 20 ms irait plus vite que
    /// l'apprentissage du filtre : ce n'est pas l'écart d'horloge d'une carte.)
    #[test]
    fn echo_stays_cancelled_after_each_delay_adoption() {
        let n = 48_000 * 26;
        let far = noise(31, 0.3, n);
        let echo: Vec<f32> = (0..n)
            .map(|i| {
                let d = 3870 + 96 * ((i + 48_000 * 2) / (48_000 * 6));
                if i >= d { 0.6 * far[i - d] } else { 0.0 }
            })
            .collect();
        let mut near = echo.clone();
        let mut aec = EchoCanceller::new();
        let mut adoptions = Vec::new();
        let mut last = 0;
        for b in 0..n / BLOCK {
            let r = b * BLOCK..(b + 1) * BLOCK;
            aec.process(&mut near[r.clone()], &far[r]);
            if b * BLOCK > 48_000 * 5 && aec.delay_samples() != last {
                adoptions.push(b);
            }
            last = aec.delay_samples();
        }
        assert!(adoptions.len() >= 3, "adoptions constatées : {}", adoptions.len());
        for b in adoptions {
            // De 20 à 40 ms après l'adoption.
            let r = (b + 20) * BLOCK..(b + 40) * BLOCK;
            let gain = rms_db(&echo[r.clone()]) - rms_db(&near[r]);
            assert!(gain > 15.0, "adoption au bloc {b} : {gain:.1} dB");
        }
    }

    /// Référence d'écho prise dans l'anneau comme en appel : rappels de lecture
    /// de 480 échantillons gigués de ±5 ms, écart d'horloge de 100 ppm, écho
    /// à 50 ms. L'âge de la référence est tenu et le filtre n'est jamais
    /// effacé : l'atténuation en fin de test reste forte.
    #[test]
    fn echo_is_cancelled_through_a_jittery_ring() {
        use crate::audio::io::ring::Ring;
        const ECHO: usize = 2_400;
        const KEEP: usize = 960 + 480;
        let secs = 25;
        let n = 48_000 * secs;
        let play = noise(21, 0.3, n + 4_800);
        let ring = Ring::new(2_880);
        let mut aec = EchoCanceller::new();
        let mut rng = 99u32;
        let mut jitter = move || {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((rng >> 8) % 481) as i64 - 240
        };
        let (mut chunk, mut due) = (0usize, 0i64);
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let mut adoptions = 0;
        let mut frame = [0.0f32; 960];
        let mut far = [0.0f32; 960];
        for k in 0..n / 960 - 2 {
            let t = ((k + 1) as f64 * 960.0 * (1.0 + 1e-4)) as usize;
            // Les rappels de lecture dont l'heure est venue déposent leurs 480 échantillons.
            while (due.max(0) as usize) <= t && (chunk + 1) * 480 <= play.len() {
                ring.push(&play[chunk * 480..(chunk + 1) * 480]);
                chunk += 1;
                due = (chunk * 480) as i64 + jitter();
            }
            for (i, s) in frame.iter_mut().enumerate() {
                let tau = t - 960 + i;
                *s = if tau >= ECHO { 0.6 * play[tau - ECHO] } else { 0.0 };
            }
            ring.pop_frame(KEEP, &mut far);
            let e = rms_db(&frame);
            let delay_before = aec.delay_samples();
            aec.process(&mut frame, &far);
            // Adoption d'un retard après la convergence : le filtre est décalé, pas effacé.
            if k >= 8 * 50 && aec.delay_samples() != delay_before {
                adoptions += 1;
            }
            if k >= (secs - 5) * 50 {
                before.push(e);
                after.push(rms_db(&frame));
            }
        }
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let gain = mean(&before) - mean(&after);
        assert!(gain > 15.0, "atténuation moyenne {gain:.1} dB, retard {}", aec.delay_samples());
        assert!(adoptions >= 1, "aucune adoption de retard après la convergence");
    }

    #[test]
    fn nothing_played_means_nothing_changed() {
        let mut near = noise(5, 0.2, 9_600);
        let copy = near.clone();
        let mut aec = EchoCanceller::new();
        for frame in near.chunks_mut(960) {
            aec.process(frame, &[]);
        }
        assert_eq!(near, copy);
    }
}
