//! Synchronisation du son et de l'image d'un direct regardé (lot L112).
//!
//! Le son passe par la mémoire de gigue de l'audio puis par le périphérique,
//! l'image est décodée à part : sans horloge commune, l'un précède l'autre de
//! quelques dizaines à quelques centaines de millisecondes. Les rapports
//! d'émetteur (SR) relient pourtant l'horodatage RTP du son (48 kHz) et celui
//! de l'image (90 kHz) à une même horloge NTP. Le son mène : l'heure de
//! présentation d'une image est celle où le son de même instant NTP sort
//! réellement du périphérique.
//!
//! Chaîne : horodatage de l'image -> instant NTP (SR de l'image) -> horodatage
//! du son (SR du son) -> heure de sortie de ce son ([`Clock`], publiée par le
//! rappel de lecture). Sans SR, ou sans son joué depuis 2 s, l'échéance est
//! inconnue : une enveloppe de gigue ([`Envelope`]) lisse alors l'arrivée des
//! images (direct sans son), jamais pour la caméra d'un appel.
//!
//! La validation des rapports et les bornes (`MAX_AHEAD`, `MAX_LATE`, pas de
//! phase) suivent les règles décrites par Serein (`crates/discord-voice`,
//! MIT OR Apache-2.0) ; le code est propre à Ferrocord (idée seule, voir
//! `THIRD_PARTY_NOTICES.md`).
//!
//! Le rappel de lecture n'écrit que des atomiques ([`Clock::played`]) : aucun
//! verrou, aucune allocation. Les références (SR) vivent derrière un verrou
//! pris par la tâche du direct et le fil de décodage, jamais par l'audio.

use std::collections::VecDeque;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Cadence du son et de l'image sur le fil RTP.
const AUDIO_HZ: i64 = 48_000;
const VIDEO_HZ: i64 = 90_000;

/// Un rapport plus vieux que cela est ignoré.
pub const MAX_REF_AGE: Duration = Duration::from_secs(30);
/// Sans son joué depuis ce temps, l'horloge du son n'est plus fiable.
pub const CLOCK_VALID: Duration = Duration::from_secs(2);
/// Image en avance de plus que cela : montrée tout de suite, horloge remise à zéro.
pub const MAX_AHEAD: Duration = Duration::from_millis(500);
/// Image en retard de plus que cela : montrée tout de suite.
pub const MAX_LATE: Duration = Duration::from_millis(250);
/// Correction de phase d'un rapport au plus (évite les sauts).
pub const MAX_PHASE_STEP: Duration = Duration::from_millis(100);
/// Écart de phase au-delà duquel un rapport est pris tel quel (saut d'horloge de l'émetteur).
const PHASE_JUMP: Duration = Duration::from_secs(1);
/// Écart entre deux heures de sortie au-delà duquel l'horloge repart de zéro.
const CLOCK_JUMP: Duration = Duration::from_millis(500);
/// Écart RTP toléré entre un rapport et le dernier paquet reçu du même flux.
pub const MAX_RTP_GAP: Duration = Duration::from_secs(10);
/// Images en attente de présentation au plus.
pub const MAX_QUEUE: usize = 8;

/// Zéro commun des heures en microsecondes (atomiques : pas d'`Instant`),
/// posé dix secondes en arrière : une heure un peu antérieure à la première
/// lue reste positive.
pub fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(|| {
        let now = Instant::now();
        now.checked_sub(Duration::from_secs(10)).unwrap_or(now)
    })
}

/// Microsecondes écoulées depuis [`epoch`] jusqu'à `t`.
pub fn us_of(t: Instant) -> u64 {
    u64::try_from(t.saturating_duration_since(epoch()).as_micros()).unwrap_or(u64::MAX)
}

pub fn now_us() -> u64 {
    us_of(Instant::now())
}

/// L'instant qui correspond à `us` microsecondes après [`epoch`].
pub fn instant_of(us: i64) -> Instant {
    epoch() + Duration::from_micros(us.max(0) as u64)
}

/// `FERROCORD_SYNC=0` : interrupteur de diagnostic (l'image est montrée à son arrivée, comme avant).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("FERROCORD_SYNC").map_or(true, |v| v.trim() != "0"))
}

fn ticks_to_us(ticks: i64, hz: i64) -> i64 {
    (i128::from(ticks) * 1_000_000 / i128::from(hz)) as i64
}

fn us_to_ticks(us: i64, hz: i64) -> i64 {
    (i128::from(us) * i128::from(hz) / 1_000_000) as i64
}

/// Écart `a - b` de deux heures NTP (32.32), en microsecondes.
fn ntp_diff_us(a: u64, b: u64) -> i64 {
    (((i128::from(a) - i128::from(b)) * 1_000_000) >> 32) as i64
}

/// `ntp` décalée de `us` microsecondes.
fn ntp_add_us(ntp: u64, us: i64) -> u64 {
    let d = (i128::from(us) << 32) / 1_000_000;
    (i128::from(ntp) + d).clamp(0, i128::from(u64::MAX)) as u64
}

/// Horloge du son joué d'un direct : relie l'horodatage RTP du son à l'heure
/// où il sort du périphérique. Écrite par le rappel de lecture, lue par le
/// fil de décodage ; que des atomiques.
#[derive(Default)]
pub struct Clock {
    /// Heure de sortie moins l'heure logique du son (µs), filtrée au 1/16.
    offset_us: AtomicI64,
    /// Dernier horodatage du son publié, déroulé sur 64 bits (ticks de 48 kHz).
    ext: AtomicI64,
    /// Heure de sortie du dernier son publié (µs depuis [`epoch`]) ; 0 : rien de joué.
    played_at: AtomicU64,
    /// Remises à zéro (changement de flux, reprise, saut) ; pour le journal.
    generation: AtomicU32,
}

impl Clock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rappel de lecture : le paquet d'horodatage RTP `rtp` sort du
    /// périphérique à `out_us` (µs depuis [`epoch`]). Sans verrou ni allocation.
    pub fn played(&self, rtp: u32, out_us: u64) {
        let prev = self.played_at.load(Acquire);
        let last = self.ext.load(Relaxed);
        let fresh = prev == 0 || out_us.saturating_sub(prev) > CLOCK_VALID.as_micros() as u64;
        let ext = if fresh { i64::from(rtp) } else { last + i64::from(rtp.wrapping_sub(last as u32) as i32) };
        let raw = out_us as i64 - ticks_to_us(ext, AUDIO_HZ);
        let off = self.offset_us.load(Relaxed);
        let jump = (raw - off).unsigned_abs() > CLOCK_JUMP.as_micros() as u64;
        let next = if fresh || jump {
            if prev != 0 {
                self.generation.fetch_add(1, Relaxed);
            }
            raw
        } else {
            off + (raw - off) / 16
        };
        self.ext.store(ext, Relaxed);
        self.offset_us.store(next, Relaxed);
        self.played_at.store(out_us.max(1), Release);
    }

    /// Le son n'est plus joué ou le flux a changé : plus rien n'est fiable jusqu'au prochain son.
    pub fn reset(&self) {
        self.played_at.store(0, Release);
        self.generation.fetch_add(1, Relaxed);
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Relaxed)
    }

    /// Heure de sortie (µs depuis [`epoch`]) du son d'horodatage `rtp`, si
    /// l'horloge est fiable à `now_us` (du son a été joué depuis 2 s).
    pub fn out_time_us(&self, rtp: u32, now_us: u64) -> Option<i64> {
        let at = self.played_at.load(Acquire);
        if at == 0 || now_us.saturating_sub(at) > CLOCK_VALID.as_micros() as u64 {
            return None;
        }
        let last = self.ext.load(Relaxed);
        let ext = last + i64::from(rtp.wrapping_sub(last as u32) as i32);
        Some(ticks_to_us(ext, AUDIO_HZ) + self.offset_us.load(Relaxed))
    }
}

/// Rapport d'émetteur lu : l'instant NTP de l'émetteur et l'horodatage RTP du même instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderReport {
    pub ssrc: u32,
    pub ntp: u64,
    pub rtp: u32,
}

#[derive(Clone, Copy)]
struct Ref {
    ntp: u64,
    rtp: u32,
    at: Instant,
}

/// Derniers rapports acceptés du son et de l'image d'un direct (deux au plus).
#[derive(Default)]
pub struct References {
    audio: Option<Ref>,
    video: Option<Ref>,
}

impl References {
    /// Retient un rapport déjà validé. La phase ne bouge que de
    /// [`MAX_PHASE_STEP`] par rapport (au-delà de [`PHASE_JUMP`], l'horloge de
    /// l'émetteur a sauté : le rapport est pris tel quel).
    pub fn accept(&mut self, video: bool, ntp: u64, rtp: u32, now: Instant) {
        let (slot, hz) = if video { (&mut self.video, VIDEO_HZ) } else { (&mut self.audio, AUDIO_HZ) };
        let next = match slot.as_ref() {
            None => Ref { ntp, rtp, at: now },
            Some(old) => {
                let elapsed = ticks_to_us(i64::from(rtp.wrapping_sub(old.rtp) as i32), hz);
                let predicted = ntp_add_us(old.ntp, elapsed);
                let error = ntp_diff_us(ntp, predicted);
                if error.unsigned_abs() > PHASE_JUMP.as_micros() as u64 {
                    Ref { ntp, rtp, at: now }
                } else {
                    let step = MAX_PHASE_STEP.as_micros() as i64;
                    Ref { ntp: ntp_add_us(predicted, error.clamp(-step, step)), rtp, at: now }
                }
            }
        };
        *slot = Some(next);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Heure de sortie (µs depuis [`epoch`]) du son qui correspond à l'image
    /// d'horodatage `rtp90k`. `None` : un rapport manque ou date de plus de 30 s,
    /// ou l'horloge du son n'est pas fiable.
    pub fn video_out_us(&self, clock: &Clock, rtp90k: u32, now: Instant) -> Option<i64> {
        let (v, a) = (self.video?, self.audio?);
        if now.saturating_duration_since(v.at) > MAX_REF_AGE || now.saturating_duration_since(a.at) > MAX_REF_AGE {
            return None;
        }
        let image_us = ticks_to_us(i64::from(rtp90k.wrapping_sub(v.rtp) as i32), VIDEO_HZ);
        let from_audio_ref = ntp_diff_us(v.ntp, a.ntp) + image_us;
        let audio_rtp = a.rtp.wrapping_add(us_to_ticks(from_audio_ref, AUDIO_HZ) as u32);
        clock.out_time_us(audio_rtp, us_of(now))
    }
}

/// Ce que décide l'heure de présentation d'une image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// À montrer tout de suite, à l'heure ou en retard de moins de `MAX_LATE`.
    Now,
    /// En retard de plus de `MAX_LATE` : montrée tout de suite (compteur `sync_late`).
    Late,
    /// En avance de plus de `MAX_AHEAD` : montrée tout de suite, horloge remise à zéro (`sync_reset`).
    Reset,
    /// Attendre cette échéance.
    Wait(Instant),
}

pub fn judge(deadline: Instant, now: Instant) -> Verdict {
    if deadline > now + MAX_AHEAD {
        Verdict::Reset
    } else if deadline + MAX_LATE < now {
        Verdict::Late
    } else if deadline <= now {
        Verdict::Now
    } else {
        Verdict::Wait(deadline)
    }
}

/// Compteurs d'un direct regardé, pour le journal.
#[derive(Default)]
struct Counters {
    late: AtomicU32,
    resets: AtomicU32,
    accepted: AtomicU32,
    refused: AtomicU32,
    /// Somme des écarts (µs, signés) entre le moment où l'image est montrée et son échéance, et leur nombre.
    gap_sum: AtomicI64,
    gap_n: AtomicU32,
}

/// Tout ce qu'un direct regardé partage entre sa tâche, le rappel de lecture et son fil de décodage.
pub struct Presence {
    pub clock: std::sync::Arc<Clock>,
    refs: Mutex<References>,
    counters: Counters,
}

impl Presence {
    /// `None` quand `FERROCORD_SYNC=0`.
    pub fn new() -> Option<std::sync::Arc<Self>> {
        enabled().then(|| std::sync::Arc::new(Self::forced()))
    }

    /// Sans regarder l'interrupteur (essais).
    pub fn forced() -> Self {
        // Le zéro des heures est posé avant toute heure lue.
        let _ = epoch();
        Self { clock: std::sync::Arc::new(Clock::new()), refs: Mutex::new(References::default()), counters: Counters::default() }
    }

    fn refs(&self) -> std::sync::MutexGuard<'_, References> {
        self.refs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Un rapport d'émetteur reçu ; `valid` : la connexion l'a accepté.
    pub fn report(&self, video: bool, ntp: u64, rtp: u32, valid: bool, now: Instant) {
        if valid {
            self.counters.accepted.fetch_add(1, Relaxed);
            self.refs().accept(video, ntp, rtp, now);
        } else {
            self.counters.refused.fetch_add(1, Relaxed);
        }
    }

    /// Échéance de présentation de l'image d'horodatage `rtp90k` ; `None` : inconnue.
    pub fn deadline(&self, rtp90k: u32, now: Instant) -> Option<Instant> {
        let us = self.refs().video_out_us(&self.clock, rtp90k, now)?;
        Some(instant_of(us))
    }

    /// Une image en avance de plus de `MAX_AHEAD` : les repères sont périmés.
    pub fn reset(&self) {
        self.counters.resets.fetch_add(1, Relaxed);
        self.clock.reset();
        self.refs().clear();
    }

    /// Coupure, reprise ou changement de flux : les repères repartent à zéro (sans compter une avance).
    pub fn restart(&self) {
        self.clock.reset();
        self.refs().clear();
    }

    pub fn note_late(&self) {
        self.counters.late.fetch_add(1, Relaxed);
    }

    /// Une image à échéance connue a été montrée à `shown`.
    pub fn note_gap(&self, shown: Instant, deadline: Instant) {
        let gap = if shown >= deadline { shown.duration_since(deadline).as_micros() as i64 } else { -(deadline.duration_since(shown).as_micros() as i64) };
        self.counters.gap_sum.fetch_add(gap, Relaxed);
        self.counters.gap_n.fetch_add(1, Relaxed);
    }

    /// Ligne du journal (écart moyen entre l'échéance et le moment où l'image
    /// est montrée, retards, remises à zéro, rapports acceptés et refusés),
    /// compteurs d'écart remis à zéro.
    pub fn line(&self) -> String {
        let n = self.counters.gap_n.swap(0, Relaxed);
        let sum = self.counters.gap_sum.swap(0, Relaxed);
        let gap = if n == 0 { "inconnu".to_string() } else { format!("{} ms", sum / i64::from(n) / 1000) };
        format!(
            "direct : synchronisation son-image, écart moyen {gap} ({n} images), en retard {}, remises à zéro {}, rapports acceptés {} refusés {}",
            self.counters.late.load(Relaxed),
            self.counters.resets.load(Relaxed),
            self.counters.accepted.load(Relaxed),
            self.counters.refused.load(Relaxed)
        )
    }

    #[cfg(test)]
    pub fn counts(&self) -> (u32, u32, u32, u32) {
        (self.counters.late.load(Relaxed), self.counters.resets.load(Relaxed), self.counters.accepted.load(Relaxed), self.counters.refused.load(Relaxed))
    }
}

/// File de présentation bornée : les images attendent leur échéance, dans
/// l'ordre. `MAX_QUEUE` images au plus (la plus ancienne cède sa place et
/// doit être montrée tout de suite).
pub struct Queue<T> {
    items: VecDeque<(Instant, T)>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self { items: VecDeque::new() }
    }
}

impl<T> Queue<T> {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Met `item` en attente jusqu'à `deadline` (jamais avant l'échéance de la
    /// précédente : l'ordre est gardé). Rend l'image la plus ancienne si la file débordait.
    pub fn push(&mut self, deadline: Instant, item: T) -> Option<T> {
        let deadline = self.items.back().map_or(deadline, |(d, _)| deadline.max(*d));
        let spilled = if self.items.len() >= MAX_QUEUE { self.items.pop_front().map(|(_, i)| i) } else { None };
        self.items.push_back((deadline, item));
        spilled
    }

    /// Échéance de la plus ancienne.
    pub fn next_due(&self) -> Option<Instant> {
        self.items.front().map(|(d, _)| *d)
    }

    /// La plus ancienne image dont l'échéance est passée.
    pub fn pop_due(&mut self, now: Instant) -> Option<(Instant, T)> {
        if self.items.front().is_some_and(|(d, _)| *d <= now) { self.items.pop_front() } else { None }
    }

    /// Vide la file (perte, image clé redemandée) ; rend les images retirées.
    pub fn clear(&mut self) -> impl Iterator<Item = T> + '_ {
        self.items.drain(..).map(|(_, i)| i)
    }
}

/// Enveloppe de gigue pour une image sans échéance connue (direct sans son ou
/// sans rapport) : la cible de délai monte vite avec la gigue d'arrivée (au
/// plus +100 ms/s) et redescend lentement (-2 ms/s), entre 60 et 240 ms.
pub struct Envelope {
    start: Option<Start>,
    /// Plus petit transit vu (µs), qui remonte de 1 ms/s au plus (dérive d'horloge).
    base: i64,
    target: i64,
    last: Instant,
}

struct Start {
    at: Instant,
    rtp: u32,
    ext: i64,
}

const TARGET_MIN: i64 = 60_000;
const TARGET_MAX: i64 = 240_000;
/// µs de cible gagnées par seconde au plus, et perdues au repos.
const TARGET_UP: i64 = 100_000;
const TARGET_DOWN: i64 = 2_000;
const BASE_RELAX: i64 = 1_000;

impl Envelope {
    pub fn new(now: Instant) -> Self {
        Self { start: None, base: 0, target: TARGET_MIN, last: now }
    }

    /// Cible de délai actuelle.
    pub fn target(&self) -> Duration {
        Duration::from_micros(self.target as u64)
    }

    /// Image d'horodatage `rtp90k` arrivée à `now` : son échéance de présentation.
    pub fn observe(&mut self, now: Instant, rtp90k: u32) -> Instant {
        let Some(start) = &mut self.start else {
            self.start = Some(Start { at: now, rtp: rtp90k, ext: 0 });
            self.last = now;
            return now + Duration::from_micros(self.target as u64);
        };
        let ext = start.ext + i64::from(rtp90k.wrapping_sub(start.rtp.wrapping_add(start.ext as u32)) as i32);
        let media = ticks_to_us(ext, VIDEO_HZ);
        let arrival = now.saturating_duration_since(start.at).as_micros() as i64;
        let transit = arrival - media;
        let dt_us = now.saturating_duration_since(self.last).as_micros() as i64;
        self.last = now;
        // Gain ou perte, en µs, pendant `dt_us` à `rate` µs par seconde.
        let step = |rate: i64| rate * dt_us / 1_000_000;
        if transit < self.base {
            self.base = transit;
        } else {
            self.base += (transit - self.base).min(step(BASE_RELAX));
        }
        let lateness = transit - self.base;
        if lateness > self.target {
            self.target += (lateness - self.target).min(step(TARGET_UP));
        } else {
            self.target -= (self.target - TARGET_MIN).min(step(TARGET_DOWN));
        }
        self.target = self.target.clamp(TARGET_MIN, TARGET_MAX);
        start.ext = ext;
        start.at + Duration::from_micros((media + self.base + self.target).max(0) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Heure NTP d'un instant `secs` secondes après une origine fixe.
    fn ntp_at(secs: f64) -> u64 {
        ((3_900_000_000.0 + secs) * 4_294_967_296.0) as u64
    }

    /// Joue `n` paquets de 20 ms du son : `rtp0 + 960 k`, sortant à `out0 + 20 ms k`.
    fn play(c: &Clock, rtp0: u32, out0_us: u64, n: u32) {
        for k in 0..n {
            c.played(rtp0.wrapping_add(960 * k), out0_us + u64::from(k) * 20_000);
        }
    }

    fn setup() -> (Instant, u64) {
        let t0 = Instant::now();
        (t0, us_of(t0))
    }

    #[test]
    fn an_image_lands_on_the_output_time_of_the_sound_of_the_same_ntp() {
        for (fps, step90k) in [(30u32, 3000u32), (60, 1500)] {
            let (t0, base) = setup();
            let c = Clock::new();
            // Le son de RTP 1_000_000 sort à base + 300 ms ; 50 paquets joués.
            play(&c, 1_000_000, base + 300_000, 50);
            let mut refs = References::default();
            // Même instant NTP : son à RTP 1_000_000, image à RTP 5_000.
            refs.accept(false, ntp_at(10.0), 1_000_000, t0);
            refs.accept(true, ntp_at(10.0), 5_000, t0);
            for k in 0..20 {
                let rtp = 5_000 + step90k * k;
                let want = 300_000 + i64::from(k) * 1_000_000 / i64::from(fps);
                let got = refs.video_out_us(&c, rtp, t0 + Duration::from_millis(100)).unwrap() - base as i64;
                assert!((got - want).abs() <= 1_000, "{fps} i/s, image {k} : {got} contre {want}");
            }
        }
    }

    #[test]
    fn the_rtp_wrap_changes_nothing() {
        let (t0, base) = setup();
        let c = Clock::new();
        // Le son passe par 2^32 : 4_294_966_000 + 960 k.
        play(&c, u32::MAX - 1_000, base + 200_000, 50);
        let mut refs = References::default();
        refs.accept(false, ntp_at(5.0), u32::MAX - 1_000, t0);
        refs.accept(true, ntp_at(5.0), u32::MAX - 5_000, t0);
        // 5000 ticks d'image plus tard (56 ms), l'image passe le zéro.
        let got = refs.video_out_us(&c, (u32::MAX - 5_000).wrapping_add(5_000), t0 + Duration::from_millis(100)).unwrap() - base as i64;
        assert!((got - (200_000 + 55_555)).abs() <= 1_000, "{got}");
        // Une image après le bouclage de l'image.
        let got = refs.video_out_us(&c, 2_000, t0 + Duration::from_millis(100)).unwrap() - base as i64;
        assert!((got - (200_000 + 1_000_000 * 7_000 / 90_000)).abs() <= 1_000, "{got}");
    }

    #[test]
    fn without_a_report_or_without_sound_the_deadline_is_unknown() {
        let (t0, base) = setup();
        let c = Clock::new();
        let mut refs = References::default();
        assert_eq!(refs.video_out_us(&c, 0, t0), None);
        refs.accept(true, ntp_at(1.0), 0, t0);
        assert_eq!(refs.video_out_us(&c, 0, t0), None, "pas de rapport du son");
        refs.accept(false, ntp_at(1.0), 0, t0);
        assert_eq!(refs.video_out_us(&c, 0, t0), None, "aucun son joué");
        play(&c, 0, base, 10);
        assert!(refs.video_out_us(&c, 0, t0).is_some());
        // Deux secondes sans son joué : plus fiable.
        assert_eq!(refs.video_out_us(&c, 0, t0 + Duration::from_secs(3)), None);
        // Rapports de plus de 30 s : ignorés (même avec du son frais).
        let late = t0 + Duration::from_secs(31);
        c.played(960 * 10, us_of(late));
        assert_eq!(refs.video_out_us(&c, 0, late), None);
    }

    #[test]
    fn the_phase_moves_by_at_most_100_ms_per_report() {
        let (t0, _) = setup();
        let mut refs = References::default();
        refs.accept(true, ntp_at(10.0), 90_000, t0);
        // Rapport suivant, 5 s plus tard, mais l'horloge de l'émetteur a avancé de 400 ms de trop.
        refs.accept(true, ntp_at(15.4), 90_000 + 5 * 90_000, t0);
        let v = refs.video.unwrap();
        let predicted = ntp_at(15.0);
        let moved = ntp_diff_us(v.ntp, predicted);
        assert!((moved - 100_000).abs() <= 2, "{moved}");
        // Un saut de plus d'une seconde est pris tel quel.
        refs.accept(true, ntp_at(30.0), 90_000 + 10 * 90_000, t0);
        assert_eq!(refs.video.unwrap().ntp, ntp_at(30.0));
    }

    /// Une heure d'horloge d'émetteur 50 ppm plus rapide pour le son : l'écart reste petit, sans remise à zéro.
    #[test]
    fn an_hour_of_sender_drift_keeps_the_gap_small_without_a_reset() {
        let (t0, base) = setup();
        let c = Clock::new();
        let mut refs = References::default();
        let latency_us = 120_000.0;
        let drift = 50e-6;
        let mut worst = 0i64;
        let generation = c.generation();
        // Temps réel de l'émetteur `s` : le son compte 48000 (1+d) s ticks, l'image 90000 s ; il sort à s + 120 ms.
        let audio_rtp = |s: f64| (48_000.0 * (1.0 + drift) * s) as u64 as u32;
        let video_rtp = |s: f64| (90_000.0 * s) as u64 as u32;
        for i in 0..180_000u32 {
            let s = f64::from(i) * 0.02;
            // Un paquet de son toutes les 20 ms (sortie à s + latence).
            c.played(audio_rtp(s), base + ((s + latency_us / 1e6) * 1e6) as u64);
            if i % 250 == 0 {
                let now = t0 + Duration::from_secs_f64(s);
                refs.accept(false, ntp_at(s), audio_rtp(s), now);
                refs.accept(true, ntp_at(s), video_rtp(s), now);
            }
            if i > 1_500 && i % 350 == 0 {
                // Image émise à l'instant s - 40 ms : sortie voulue à s - 40 ms + latence.
                let img = s - 0.04;
                let now = t0 + Duration::from_secs_f64(s);
                let got = refs.video_out_us(&c, video_rtp(img), now).unwrap();
                let want = base as i64 + ((img + latency_us / 1e6) * 1e6) as i64;
                worst = worst.max((got - want).abs());
            }
        }
        assert!(worst < 20_000, "écart maximal {worst} µs");
        assert_eq!(c.generation(), generation, "aucune remise à zéro");
    }

    #[test]
    fn the_clock_filters_a_jittery_output_time_and_restarts_on_a_jump() {
        let (_, base) = setup();
        let c = Clock::new();
        play(&c, 0, base, 20);
        let g = c.generation();
        // Un paquet 40 ms en retard ne déplace l'horloge que du seizième.
        let before = c.out_time_us(960 * 20, base + 400_000).unwrap();
        c.played(960 * 20, base + 400_000 + 40_000);
        let after = c.out_time_us(960 * 20, base + 440_000).unwrap();
        assert!((after - before - 2_500).abs() <= 5, "{}", after - before);
        assert_eq!(c.generation(), g);
        // Une demi-seconde de plus : l'horloge repart (nouvelle génération).
        c.played(960 * 21, base + 420_000 + 700_000);
        assert_eq!(c.generation(), g + 1);
        assert_eq!(c.out_time_us(960 * 21, base + 1_120_000), Some(base as i64 + 1_120_000));
    }

    #[test]
    fn the_verdict_follows_the_bounds() {
        let now = Instant::now();
        assert_eq!(judge(now + Duration::from_millis(100), now), Verdict::Wait(now + Duration::from_millis(100)));
        assert_eq!(judge(now, now), Verdict::Now);
        assert_eq!(judge(now - Duration::from_millis(250), now), Verdict::Now);
        assert_eq!(judge(now - Duration::from_millis(251), now), Verdict::Late);
        assert_eq!(judge(now + Duration::from_millis(500), now), Verdict::Wait(now + Duration::from_millis(500)));
        assert_eq!(judge(now + Duration::from_millis(501), now), Verdict::Reset);
    }

    #[test]
    fn the_queue_never_holds_more_than_eight_images_and_keeps_order() {
        let now = Instant::now();
        let mut q = Queue::default();
        let mut spilled = Vec::new();
        for k in 0..20u32 {
            if let Some(s) = q.push(now + Duration::from_millis(10 * u64::from(k)), k) {
                spilled.push(s);
            }
            assert!(q.len() <= MAX_QUEUE);
        }
        assert_eq!(spilled, (0..12).collect::<Vec<_>>(), "la plus ancienne cède la place");
        // Une échéance plus tôt que la dernière est ramenée à elle : l'ordre tient.
        q.push(now, 99);
        let mut last = now;
        while let Some((d, _)) = q.pop_due(now + Duration::from_secs(1)) {
            assert!(d >= last);
            last = d;
        }
        assert!(q.is_empty());
    }

    #[test]
    fn a_loss_empties_the_queue() {
        let now = Instant::now();
        let mut q = Queue::default();
        for k in 0..5u32 {
            q.push(now + Duration::from_millis(100), k);
        }
        assert_eq!(q.clear().count(), 5);
        assert!(q.is_empty() && q.next_due().is_none());
    }

    #[test]
    fn the_envelope_rises_at_most_100_ms_per_second_and_falls_2_ms_per_second() {
        let t0 = Instant::now();
        let mut e = Envelope::new(t0);
        // Régime calme : 30 images/s à l'heure.
        for k in 0..30u32 {
            e.observe(t0 + Duration::from_micros(u64::from(k) * 33_333), k * 3000);
        }
        assert_eq!(e.target(), Duration::from_millis(60));
        // Rafale : 10 images en 5 ms après 300 ms de trou, leurs horodatages restant espacés.
        let last = t0 + Duration::from_micros(29 * 33_333);
        let t1 = t0 + Duration::from_micros(30 * 33_333) + Duration::from_millis(300);
        let before = e.target();
        for k in 0..10u32 {
            e.observe(t1 + Duration::from_micros(u64::from(k) * 500), (30 + k) * 3000);
        }
        // Jamais plus de 100 ms de cible par seconde écoulée depuis la dernière image vue.
        let elapsed = (t1 + Duration::from_micros(4_500)).duration_since(last);
        let rise = e.target() - before;
        assert!(rise.as_micros() <= elapsed.as_micros() / 10 + 1, "montée {rise:?} en {elapsed:?}");
        // Gigue durable : chaque image arrive 300 ms après son horodatage ; en une seconde, au plus 100 ms de plus.
        let mut t = t1 + Duration::from_millis(5);
        let rtp_at = |t: Instant| ((t.duration_since(t0).as_secs_f64() - 0.3) * 90_000.0) as u32;
        let start = e.target();
        for _ in 0..30 {
            t += Duration::from_micros(33_333);
            e.observe(t, rtp_at(t));
        }
        let up = e.target() - start;
        assert!(up <= Duration::from_millis(101) && up >= Duration::from_millis(90), "montée {up:?} en une seconde");
        // Vingt secondes de gigue : la cible est au plafond.
        for _ in 0..600 {
            t += Duration::from_micros(33_333);
            e.observe(t, rtp_at(t));
        }
        assert_eq!(e.target(), Duration::from_millis(240));
    }

    #[test]
    fn the_envelope_falls_slowly_when_calm_returns() {
        let t0 = Instant::now();
        let mut e = Envelope::new(t0);
        e.target = TARGET_MAX;
        e.start = Some(Start { at: t0, rtp: 0, ext: 0 });
        e.base = 0;
        e.last = t0;
        // Dix secondes à l'heure : la cible perd 20 ms.
        for k in 1..=300u32 {
            e.observe(t0 + Duration::from_micros(u64::from(k) * 33_333), k * 3000);
        }
        let lost = TARGET_MAX - e.target;
        assert!((19_000..=21_000).contains(&lost), "perdu {lost} µs");
    }

    #[test]
    fn counters_and_the_line() {
        let p = Presence::forced();
        let now = Instant::now();
        p.report(true, ntp_at(1.0), 0, true, now);
        p.report(false, ntp_at(1.0), 0, false, now);
        p.note_late();
        p.note_gap(now + Duration::from_millis(30), now);
        p.note_gap(now, now + Duration::from_millis(10));
        assert_eq!(p.counts(), (1, 0, 1, 1));
        assert!(p.line().contains("écart moyen 10 ms"), "{}", p.line());
        p.reset();
        assert_eq!(p.counts().1, 1);
        assert_eq!(p.deadline(0, now), None);
    }
}
