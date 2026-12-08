// Budget : adapté de Serein (crates/discord-voice/src/audio/echo.rs), © 2026 Serein contributors,
// MIT OR Apache-2.0, repris sous MIT.
//! L'étage DeepFilterNet de la chaîne vocale : un fil de traitement, un budget de calcul et le
//! repli sur RNNoise.
//!
//! Le rappel de capture ne calcule rien : il confie la trame de 20 ms au fil « ferrocord-dfn »
//! par une petite file bornée (aucune allocation, aucun verrou) et reprend la trame traitée
//! *précédente*, ce qui ajoute 20 ms de retard fixe (50 ms en tout avec les 30 ms du modèle). Si
//! le fil n'a pas rendu sa trame à temps, le son brut passe, retardé de ces mêmes 50 ms (sans saut
//! ni répétition), et un manque est compté. Le fil, lui, mesure ce que coûte chaque pas de 10 ms ([`Budget`]).
//!
//! Trop de manques, ou un budget dépassé : [`DfnStage::overloaded`] devient vrai et la chaîne
//! passe à RNNoise (voir `VoiceChain`), jusqu'au prochain changement de réglage ou d'appel.
//!
//! Les poids ne sont convertis qu'à la création de l'étage, sur le fil de traitement ; l'étage
//! rendu, le fil s'arrête et les rend.

use super::{DeepFilterNet, FRAME, weights};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Trame de la chaîne vocale : 20 ms, soit deux pas du modèle.
pub const CHAIN_FRAME: usize = 2 * FRAME;
/// Retard ajouté au son, en millisecondes : 30 du modèle et 20 de la file vers le fil de traitement.
pub const DELAY_MS: u32 = 50;
/// Intensités : faible (plafond de 12 dB), moyen (24 dB), fort (modèle entier), très fort (+ post-filtre).
pub const LEVELS: u8 = 4;

/// Essais : intensité fictive dont le plafond d'atténuation est de 0 dB.
#[cfg(test)]
const TEST_NO_GAIN: u8 = 200;

/// Plafond d'atténuation en dB (100 : aucun) et force du post-filtre d'une intensité (1 à 4),
/// comme Serein.
pub fn limits(level: u8) -> (f32, f32) {
    match level {
        0 | 1 => (12.0, 0.0),
        2 => (24.0, 0.0),
        3 => (100.0, 0.0),
        // Essais : plafond nul, la sortie du filtre est l'entrée retardée de 30 ms.
        #[cfg(test)]
        TEST_NO_GAIN => (0.0, 0.0),
        _ => (100.0, 0.02),
    }
}

/// Le repli sur RNNoise a eu lieu : lu par l'interface pour le dire dans le panneau vocal.
static FELL_BACK: AtomicBool = AtomicBool::new(false);

pub fn fell_back() -> bool {
    FELL_BACK.load(Relaxed)
}

pub(crate) fn set_fell_back(on: bool) {
    FELL_BACK.store(on, Relaxed);
}

/// Ce que DeepFilterNet peut coûter avant que RNNoise le remplace.
pub struct Budget {
    /// Microsecondes de chacun des derniers pas, aucun compté au-delà de `HOP`.
    hops: [u16; Self::WINDOW],
    next: usize,
    total: u32,
    last: Option<Instant>,
    /// Gardé jusqu'au changement de réglage : une machine occupée ne doit pas osciller pendant un appel.
    exceeded: bool,
}

impl Budget {
    /// Une demi-seconde de pas de 10 ms.
    pub const WINDOW: usize = 50;
    /// Un pas compte au plus ses 10 ms : un long arrêt de toute la machine (page lue sur disque,
    /// processus suspendu) n'est pas pris pour une charge soutenue.
    const HOP: u16 = 10_000;
    /// 3 ms par pas en moyenne : 30 % du temps réel sur le fil de traitement.
    pub const LIMIT: u32 = 3_000 * Self::WINDOW as u32;
    /// Un écart plus long est une capture en pause (micro coupé, appui-pour-parler). Un
    /// dépassement relance la capture en quelques millisecondes et doit garder ses preuves.
    const PAUSE: Duration = Duration::from_secs(1);

    pub fn new() -> Self {
        Self { hops: [0; Self::WINDOW], next: 0, total: 0, last: None, exceeded: false }
    }

    /// Note le pas commencé à `start` et dit si DeepFilterNet peut continuer.
    pub fn observe(&mut self, start: Instant, elapsed: Duration) -> bool {
        let paused = |last| start.saturating_duration_since(last) > Self::PAUSE;
        if self.last.is_some_and(paused) {
            self.hops = [0; Self::WINDOW];
            self.total = 0;
        }
        self.last = Some(start);
        let cost = elapsed.as_micros().min(u128::from(Self::HOP)) as u16;
        self.total -= u32::from(std::mem::replace(&mut self.hops[self.next], cost));
        self.total += u32::from(cost);
        self.next = (self.next + 1) % Self::WINDOW;
        self.exceeded |= self.total > Self::LIMIT;
        !self.exceeded
    }

    pub fn exceeded(&self) -> bool {
        self.exceeded
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::new()
    }
}

/// Une trame confiée au fil, puis rendue traitée.
struct Block {
    /// Se change à chaque remise à zéro : le fil oublie alors son historique.
    generation: u32,
    seq: u64,
    samples: [f32; CHAIN_FRAME],
}

/// Ce que se partagent l'étage et son fil.
struct Shared {
    level: AtomicU8,
    /// Le repli automatique est permis.
    auto: AtomicBool,
    /// Le fil a ses poids : avant cela, les manques ne comptent pas.
    ready: AtomicBool,
    /// Le budget du fil est dépassé.
    exceeded: AtomicBool,
    /// Dernier numéro de trame rendu par le fil.
    completed: AtomicU64,
    /// Essais : le fil ne rend plus rien tant que c'est vrai.
    #[cfg(test)]
    hold: AtomicBool,
}

/// Manques tolérés sur [`MISS_WINDOW`] trames avant le repli.
const MISS_LIMIT: usize = 10;
const MISS_WINDOW: usize = 50;

pub struct DfnStage {
    jobs: SyncSender<Block>,
    done: Receiver<Block>,
    shared: Arc<Shared>,
    generation: u32,
    seq: u64,
    /// Résultat arrivé en avance, pour la prochaine trame.
    pending: Option<Block>,
    /// Les trois dernières trames d'entrée, la plus ancienne d'abord : RNNoise les reprend au repli,
    /// et un manque rend le son brut retardé de [`DELAY_MS`] tiré d'elles.
    history: [[f32; CHAIN_FRAME]; 3],
    misses: [bool; MISS_WINDOW],
    missed: usize,
    next_miss: usize,
    /// Une pause (micro coupé) a eu lieu : la prochaine trame repart de zéro.
    stale: bool,
}

impl DfnStage {
    /// Crée l'étage et lance son fil, qui convertit les poids. `level` : 1 à 4 ; `auto` : repli permis.
    pub fn new(level: u8, auto: bool) -> Self {
        Self::build(level, auto, true)
    }

    fn build(level: u8, auto: bool, watched: bool) -> Self {
        let shared = Arc::new(Shared { level: AtomicU8::new(level), auto: AtomicBool::new(auto), ready: AtomicBool::new(false), exceeded: AtomicBool::new(false), completed: AtomicU64::new(0), #[cfg(test)] hold: AtomicBool::new(false) });
        let (jobs, work) = sync_channel::<Block>(4);
        let (give, done) = sync_channel::<Block>(4);
        let worker = shared.clone();
        #[cfg(test)]
        WORKERS.fetch_add(1, Relaxed);
        let spawned = std::thread::Builder::new().name("ferrocord-dfn".into()).spawn(move || run(work, give, worker, watched));
        if spawned.is_err() {
            // Pas de fil : l'étage ne sera jamais prêt et ses manques ne compteront pas ; on
            // déclare le dépassement tout de suite pour que la chaîne prenne RNNoise.
            shared.exceeded.store(true, Relaxed);
            #[cfg(test)]
            WORKERS.fetch_sub(1, Relaxed);
        }
        DfnStage {
            jobs,
            done,
            shared,
            generation: 0,
            seq: 0,
            pending: None,
            history: [[0.0; CHAIN_FRAME]; 3],
            misses: [false; MISS_WINDOW],
            missed: 0,
            next_miss: 0,
            stale: false,
        }
    }

    /// Change l'intensité (1 à 4) et la permission de repli, sans rien recréer.
    pub fn set(&mut self, level: u8, auto: bool) {
        self.shared.level.store(level, Relaxed);
        self.shared.auto.store(auto, Relaxed);
    }

    /// Le micro est coupé : la prochaine trame repart d'un historique vide.
    pub fn idle(&mut self) {
        self.stale = true;
    }

    /// Les trois dernières trames d'entrée, la plus ancienne d'abord.
    pub fn history(&self) -> &[[f32; CHAIN_FRAME]; 3] {
        &self.history
    }

    /// Le fil a ses poids.
    pub fn ready(&self) -> bool {
        self.shared.ready.load(Relaxed)
    }

    /// Le budget de calcul est dépassé, ou le fil ne suit pas : la chaîne doit passer à RNNoise.
    /// Toujours faux si le repli automatique est refusé.
    pub fn overloaded(&self) -> bool {
        self.shared.auto.load(Relaxed) && (self.shared.exceeded.load(Relaxed) || self.missed >= MISS_LIMIT)
    }

    fn note(&mut self, miss: bool) {
        let old = std::mem::replace(&mut self.misses[self.next_miss], miss);
        self.missed = self.missed + usize::from(miss) - usize::from(old);
        self.next_miss = (self.next_miss + 1) % MISS_WINDOW;
    }

    /// Traite `mono` sur place, par trames entières de 20 ms ; un reste plus court passe tel quel.
    /// Rend la trame traitée *précédente* : le son est retardé de [`DELAY_MS`].
    pub fn process(&mut self, mono: &mut [f32]) {
        for frame in mono.as_chunks_mut::<CHAIN_FRAME>().0 {
            if std::mem::take(&mut self.stale) {
                self.generation = self.generation.wrapping_add(1);
                self.seq = 0;
                self.pending = None;
                self.history = [[0.0; CHAIN_FRAME]; 3];
                while self.done.try_recv().is_ok() {}
            }
            self.seq += 1;
            let want = self.seq - 1;
            // File pleine : le fil est très en retard, la trame est perdue pour lui.
            let _ = self.jobs.try_send(Block { generation: self.generation, seq: self.seq, samples: *frame });
            // Le résultat de la trame précédente, s'il est là ; un plus récent attend la suivante.
            let mut found = None;
            let mut next = self.pending.take();
            while let Some(block) = next.take().or_else(|| self.done.try_recv().ok()) {
                if block.generation != self.generation {
                    continue;
                }
                if block.seq == want {
                    found = Some(block);
                } else if block.seq > want {
                    self.pending = Some(block);
                }
            }
            // Le son brut retardé comme les trames traitées (50 ms) : la fin de l'avant-avant-dernière
            // trame, puis le début de l'avant-dernière. Il se lit avant le décalage de `history`.
            let mut raw = [0.0; CHAIN_FRAME];
            raw[..FRAME].copy_from_slice(&self.history[0][FRAME..]);
            raw[FRAME..].copy_from_slice(&self.history[1][..FRAME]);
            self.history = [self.history[1], self.history[2], *frame];
            match found {
                Some(block) => {
                    *frame = block.samples;
                    self.note(false);
                }
                None => {
                    // Le son brut passe, au même retard que le son traité : aucun saut. Ni au
                    // premier appel (rien avant) ni tant que le fil charge ses poids, ce n'est un manque.
                    *frame = raw;
                    let miss = want > 0 && self.ready();
                    self.note(miss);
                }
            }
        }
    }

    /// Attend que le fil ait rendu la dernière trame envoyée (essais seulement).
    #[cfg(test)]
    pub(crate) fn settle(&self) {
        let until = Instant::now() + Duration::from_secs(60);
        while self.shared.completed.load(std::sync::atomic::Ordering::Acquire) < self.seq && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Attend que le fil ait converti ses poids (essais seulement).
    #[cfg(test)]
    pub(crate) fn wait_ready(&self) {
        let until = Instant::now() + Duration::from_secs(60);
        while !self.ready() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(self.ready());
    }

    /// Déclare le dépassement (essais seulement).
    #[cfg(test)]
    pub(crate) fn force_overload(&self) {
        self.shared.exceeded.store(true, Relaxed);
    }
}

/// Le fil de traitement : possède le réseau, rend chaque trame traitée.
/// Fils « ferrocord-dfn » encore en vie (essais) : un étage lâché laisse le sien finir de
/// convertir les poids après coup, ce qu'un essai suivant compterait à tort.
#[cfg(test)]
static WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Attend la fin des fils laissés par les essais précédents (60 s au plus).
#[cfg(test)]
pub(crate) fn wait_workers_gone() {
    let until = Instant::now() + Duration::from_secs(60);
    while WORKERS.load(Relaxed) != 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn run(work: Receiver<Block>, give: SyncSender<Block>, shared: Arc<Shared>, watched: bool) {
    #[cfg(test)]
    struct Gone;
    #[cfg(test)]
    impl Drop for Gone {
        fn drop(&mut self) {
            WORKERS.fetch_sub(1, Relaxed);
        }
    }
    #[cfg(test)]
    let _gone = Gone;
    let weights = weights::load();
    let mut filter = DeepFilterNet::new(&weights);
    shared.ready.store(true, Relaxed);
    let mut budget = Budget::new();
    let mut level = 0;
    let mut generation = 0;
    // `recv` rend `Err` quand l'étage est lâché : le fil s'arrête et rend ses poids.
    while let Ok(mut block) = work.recv() {
        if block.generation != generation {
            generation = block.generation;
            filter.reset();
        }
        let now = shared.level.load(Relaxed);
        if now != level {
            level = now;
            let (limit, post) = limits(level);
            filter.set_attenuation_limit(limit);
            filter.set_post_filter(post);
        }
        #[cfg(test)]
        while shared.hold.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        for step in block.samples.as_chunks_mut::<FRAME>().0 {
            let start = Instant::now();
            filter.process(step);
            if watched && !budget.observe(start, start.elapsed()) {
                shared.exceeded.store(true, Relaxed);
            }
        }
        // Le bloc est dans la file avant que son numéro soit annoncé : `settle` ne rend la main qu'après.
        let seq = block.seq;
        let _ = give.try_send(block);
        shared.completed.store(seq, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::dfn::tests::SERIAL;

    /// Retard de l'étage en échantillons (50 ms à 48 kHz).
    const DELAYED: usize = 2_400;

    fn noise(seed: u32, amp: f32, n: usize) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    /// Essais de Serein (`automatic_budget_ignores_stalls_and_pauses_but_bounds_sustained_load`) :
    /// un long arrêt isolé, des pauses et des pas ponctuels ne comptent pas ; une charge soutenue, si.
    #[test]
    fn budget_ignores_stalls_and_pauses_but_bounds_sustained_load() {
        let start = Instant::now();
        let at = |hop: u32| start + Duration::from_millis(10) * hop;
        let ms = Duration::from_millis;
        let mut budget = Budget::new();
        assert!(budget.observe(at(0), Duration::from_secs(2)));
        for hop in 1..200 {
            assert!(budget.observe(at(hop), ms(2)));
        }
        // Des pas de 4 ms remplacent ceux de 2 ms : les cinquante derniers passent 150 ms au 26e.
        for hop in 200..225 {
            assert!(budget.observe(at(hop), ms(4)));
        }
        assert!(!budget.observe(at(225), ms(4)));
        assert!(!budget.observe(at(226), Duration::ZERO), "le dépassement est gardé");

        // Quatorze pas pleins avant une pause ne comptent pas avec quatorze après ; à travers
        // l'écart court d'un dépassement, si.
        for (gap, kept) in [(ms(2_000), true), (ms(200), false)] {
            let mut budget = Budget::new();
            let mut hops = (0..14).map(|hop| budget.observe(at(hop), ms(10)));
            assert!(hops.all(|kept| kept));
            let mut hops = (0..14).map(|hop| budget.observe(at(14 + hop) + gap, ms(10)));
            assert_eq!(hops.all(|kept| kept), kept);
        }
    }

    /// L'étage rend exactement ce que rend le filtre appelé directement, une trame (20 ms) plus tard.
    #[test]
    fn the_stage_returns_the_direct_output_one_frame_later() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let input = noise(3, 0.1, CHAIN_FRAME * 40);
        let weights = weights::load();
        let mut direct = DeepFilterNet::new(&weights);
        let (limit, post) = limits(3);
        direct.set_attenuation_limit(limit);
        direct.set_post_filter(post);
        let expected: Vec<f32> = input
            .chunks(FRAME)
            .flat_map(|c| {
                let mut step = [0.0; FRAME];
                step.copy_from_slice(c);
                direct.process(&mut step);
                step
            })
            .collect();

        let mut stage = DfnStage::build(3, false, false);
        stage.wait_ready();
        let mut out = Vec::new();
        for frame in input.chunks(CHAIN_FRAME) {
            let mut x = frame.to_vec();
            stage.process(&mut x);
            stage.settle();
            out.extend_from_slice(&x);
        }
        assert!(out[..CHAIN_FRAME].iter().all(|v| *v == 0.0), "la première trame est vide : rien avant elle");
        assert_eq!(out[CHAIN_FRAME..], expected[..expected.len() - CHAIN_FRAME]);
        assert!(!stage.overloaded());
    }

    /// Un fil qui ne rend rien : le son passe brut, retardé de 50 ms comme le son traité, et le
    /// repli est demandé après trop de manques, seulement si le repli automatique est permis.
    #[test]
    fn a_stalled_worker_leaves_the_audio_through_and_asks_for_the_fallback() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let input = noise(5, 0.1, CHAIN_FRAME * 14);
        for (auto, asks) in [(true, true), (false, false)] {
            let mut stage = DfnStage::build(3, auto, false);
            stage.wait_ready();
            stage.shared.hold.store(true, Relaxed);
            let mut out = Vec::new();
            for (n, frame) in input.chunks(CHAIN_FRAME).enumerate() {
                assert!(!stage.overloaded() || n > MISS_LIMIT, "pas de repli avant {MISS_LIMIT} manques");
                let mut x = frame.to_vec();
                stage.process(&mut x);
                out.extend_from_slice(&x);
            }
            stage.shared.hold.store(false, Relaxed);
            assert_eq!(stage.overloaded(), asks);
            assert!(out[..DELAYED].iter().all(|v| *v == 0.0));
            assert_eq!(out[DELAYED..], input[..input.len() - DELAYED], "le son brut, retardé comme le son traité");
        }
    }

    /// Le fil est bloqué une seule trame au milieu d'un flux traité : sans plafond de gain, la sortie
    /// reste l'entrée retardée de 50 ms partout, le manque compris (ni saut ni répétition).
    #[test]
    fn a_single_miss_leaves_the_delayed_stream_continuous() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let input = noise(9, 0.1, CHAIN_FRAME * 30);
        let mut stage = DfnStage::build(TEST_NO_GAIN, false, false);
        stage.wait_ready();
        let mut out = Vec::new();
        for (n, frame) in input.chunks(CHAIN_FRAME).enumerate() {
            let mut x = frame.to_vec();
            // Le fil se bloque sur le bloc n° 15 (envoyé à la trame 14) : à la trame 15, l'étage
            // cherche ce bloc et ne le trouve pas. Aucun `settle` à la trame 14 : il attendrait en vain.
            stage.shared.hold.store(n == 14 || n == 15, Relaxed);
            stage.process(&mut x);
            if n == 15 {
                stage.shared.hold.store(false, Relaxed);
            }
            if n != 14 {
                stage.settle();
            }
            out.extend_from_slice(&x);
        }
        assert_eq!(stage.missed, 1, "le manque a bien eu lieu");
        for (i, (got, want)) in out[DELAYED..].iter().zip(&input).enumerate() {
            assert!((got - want).abs() < 1e-4, "échantillon {i} : {got} au lieu de {want}");
        }
    }

    /// Une remise à zéro (micro coupé) fait repartir l'historique : la première trame rendue est vide.
    #[test]
    fn idle_restarts_the_stream() {
        let _guard = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let mut stage = DfnStage::build(3, false, false);
        stage.wait_ready();
        for f in noise(7, 0.1, CHAIN_FRAME * 6).chunks(CHAIN_FRAME) {
            let mut x = f.to_vec();
            stage.process(&mut x);
            stage.settle();
        }
        stage.idle();
        let mut x = noise(8, 0.1, CHAIN_FRAME);
        stage.process(&mut x);
        assert!(x.iter().all(|v| *v == 0.0), "rien de l'ancien flux ne ressort");
        assert_eq!(stage.history()[0], [0.0; CHAIN_FRAME]);
    }
}
