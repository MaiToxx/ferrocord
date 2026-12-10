//! Réception d'un flux vidéo : remise en ordre, NACK des trous, images
//! rendues complètes (du paquet suivant le dernier marqueur au marqueur
//! suivant), abandon d'une image trop en retard puis demande d'image clé
//! (PLI). Les réparations sont évaluées à l'arrivée d'un paquet et aussi par
//! [`Receiver::tick`], appelé par la connexion à intervalle court : sans lui,
//! un flux qui s'arrête sur une image incomplète (dernier paquet perdu, écran
//! immobile) ne relançait plus rien.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use super::{av1, h264, vp8, vp9};
use crate::video::Codec;

/// Trou plus long : le flux repart de zéro (et attend une image clé).
const MAX_GAP: u64 = 512;
/// Paquets en attente au plus : l'historique d'envoi de Ferrocord
/// (`send::HISTORY`), pour qu'une image clé de direct en 4K (plus d'un
/// mégaoctet, donc plus de 1 024 paquets) puisse attendre un RTX. Environ
/// 4,5 Mo par flux reçu au pire.
const MAX_BUFFER: usize = super::send::HISTORY;
/// Paquets consécutifs en retard de plus de `MAX_GAP` sur le plus récent
/// avant de conclure que l'émetteur a recommencé sa numérotation.
const RESTART_AFTER: u8 = 8;
/// Paquets manquants suivis à la fois (redemandés par NACK).
const MAX_MISSING: usize = 512;
/// Budget d'abandon d'une image incomplète : le délai de réparation appris
/// plus cette marge, borné par `GIVE_UP_MIN` et `GIVE_UP_MAX` (sans mesure : le
/// minimum). Une image plus vieille que la plus récente de ce budget est
/// abandonnée ; bloquée depuis ce budget d'horloge, elle l'est aussi même si
/// aucun paquet plus récent n'arrive (jugé par `tick`).
const GIVE_UP_MARGIN: Duration = Duration::from_millis(40);
const GIVE_UP_MIN: Duration = Duration::from_millis(120);
const GIVE_UP_MAX: Duration = Duration::from_millis(400);
const NACK_TRIES: u8 = 3;
/// Intervalle de relance tant que le délai des réparations n'est pas appris.
const NACK_RETRY: Duration = Duration::from_millis(100);
/// Réparations (RTX) mesurées avant de se fier au délai appris.
const REPAIR_SAMPLES: u8 = 3;
/// Un RTX arrivé plus d'une seconde après le premier NACK n'est pas une mesure
/// du lien (rattrapage tardif) : il est ignoré.
const REPAIR_MAX: Duration = Duration::from_secs(1);
/// Bornes de l'intervalle de relance appris.
const RETRY_MIN: Duration = Duration::from_millis(30);
const RETRY_MAX: Duration = Duration::from_millis(160);
/// Intervalle entre deux lignes du délai de réparation appris dans `partage.log`.
const REPAIR_LOG_EVERY: Duration = Duration::from_secs(10);
/// Un PLI au plus par ce délai (récepteur, décodeur et chien de garde confondus).
pub const PLI_EVERY: Duration = Duration::from_millis(500);

/// Bilan de réception depuis la dernière lecture ([`Receiver::take_stats`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RxStats {
    /// Paquets reçus (médias, RTX et bourrage).
    pub packets: u32,
    /// Paquets manquants constatés (trous).
    pub gaps: u32,
    /// Numéros redemandés par NACK.
    pub nacks: u32,
    /// Trous comblés par un RTX.
    pub repaired: u32,
    /// Images abandonnées (trou trop ancien, NACK épuisés, tampon plein).
    pub abandoned: u32,
    /// Plus long délai de réparation mesuré, en millisecondes.
    pub repair_max_ms: u32,
    /// Images assemblées et rendues.
    pub frames: u32,
    /// Images assemblées mais jetées en attendant une image clé.
    pub dropped_for_key: u32,
}

/// Paquet reçu (RTX déjà déballé).
#[derive(Clone, Debug)]
pub struct Incoming {
    pub seq: u16,
    pub ts: u32,
    pub marker: bool,
    pub payload: Vec<u8>,
}

/// Image complète, encore chiffrée de bout en bout le cas échéant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assembled {
    pub ts: u32,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

#[derive(Default, Debug)]
pub struct Output {
    pub frames: Vec<Assembled>,
    /// Numéros à redemander.
    pub nack: Vec<u16>,
    /// Image clé à demander.
    pub pli: bool,
}

struct Missing {
    tries: u8,
    last: Option<Instant>,
    /// Instant du premier NACK envoyé (départ de la mesure d'une réparation).
    first: Option<Instant>,
}

pub struct Receiver {
    codec: Codec,
    buf: BTreeMap<u64, Incoming>,
    /// Premier paquet de la prochaine image ; `None` : en attente d'un marqueur.
    next: Option<u64>,
    highest: Option<u64>,
    missing: BTreeMap<u64, Missing>,
    need_key: bool,
    /// Instant où l'attente d'une image clé a commencé (pour le journal).
    key_since: Option<Instant>,
    /// Dernier instant vu (paquet ou minuterie) : sert aux transitions faites loin d'un `now`.
    clock: Option<Instant>,
    /// SSRC du flux (journal seulement ; 0 : inconnue).
    ssrc: u32,
    /// Clés de bout en bout pas encore installées : l'image clé voulue n'est
    /// pas redemandée tant que `release` n'a pas été appelé.
    held: bool,
    stats: RxStats,
    last_pli: Option<Instant>,
    /// Image en tête (premier paquet `next`) incomplète depuis cet instant.
    block: Option<(u64, Instant)>,
    /// Paquets de bourrage (charge vide, sans marqueur) reçus : comptés comme
    /// reçus, mais sans rien porter ; l'assemblage les saute.
    skip: BTreeSet<u64>,
    /// Assemblage incrémental : les paquets de `next` à `scan` (exclu) sont
    /// tous là, sans marqueur ; la recherche du marqueur reprend à `scan`.
    scan: u64,
    /// Paquets consécutifs très en retard sur le plus récent.
    behind: u8,
    /// Délai lissé entre le premier NACK et l'arrivée de la réparation (RTX) ;
    /// survit au `reset` : le lien n'a pas changé avec la numérotation.
    repair_delay: Option<Duration>,
    /// Réparations mesurées (saturé à `REPAIR_SAMPLES`).
    samples: u8,
    /// Dernière ligne de `partage.log` sur le délai appris (une toutes les 10 s) ;
    /// survit au `reset` comme `repair_delay`.
    repair_logged: Option<Instant>,
    /// Recherches du marqueur faites par `assemble` (preuve d'un coût linéaire).
    #[cfg(test)]
    lookups: usize,
}

impl Receiver {
    pub fn new(codec: Codec) -> Self {
        Receiver { codec, buf: BTreeMap::new(), next: None, highest: None, missing: BTreeMap::new(), need_key: true, key_since: None, clock: None, ssrc: 0, held: false, stats: RxStats::default(), last_pli: None, block: None, skip: BTreeSet::new(), scan: 0, behind: 0, repair_delay: None, samples: 0, repair_logged: None, #[cfg(test)] lookups: 0 }
    }

    /// Essais : un récepteur qui a déjà appris ce délai de réparation.
    #[cfg(test)]
    pub fn with_learned_delay(mut self, d: Duration) -> Self {
        self.repair_delay = Some(d);
        self.samples = REPAIR_SAMPLES;
        self
    }

    pub fn codec(&self) -> Codec {
        self.codec
    }

    /// SSRC du flux, pour les lignes du journal.
    pub fn with_ssrc(mut self, ssrc: u32) -> Self {
        self.ssrc = ssrc;
        self
    }

    /// Le décodeur a perdu le fil : on jette jusqu'à la prochaine image clé.
    pub fn want_keyframe(&mut self) {
        self.need_key();
    }

    /// Image clé voulue, mais pas redemandée avant `release` : les clés de
    /// bout en bout ne sont pas encore là, un PLI ne servirait à rien.
    pub fn hold(&mut self) {
        self.need_key();
        self.held = true;
    }

    /// Les clés sont installées : le PLI voulu peut partir.
    pub fn release(&mut self) {
        self.held = false;
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// Le décodeur demande une image clé : le récepteur jette jusqu'à elle, et
    /// rend vrai si un PLI doit partir maintenant (pas s'il en est parti un il
    /// y a moins de `PLI_EVERY` : le suivant partira de `repair`).
    pub fn request_pli(&mut self, now: Instant) -> bool {
        self.need_key();
        self.take_pli(now)
    }

    /// Un PLI part de l'extérieur (chien de garde) : il vaut celui du récepteur,
    /// sans rien jeter (l'image clé n'est pas pour autant attendue).
    pub fn note_pli(&mut self, now: Instant) {
        self.last_pli = Some(now);
    }

    fn take_pli(&mut self, now: Instant) -> bool {
        if self.held || self.last_pli.is_some_and(|t| now.saturating_duration_since(t) < PLI_EVERY) {
            return false;
        }
        self.last_pli = Some(now);
        true
    }

    /// Une image clé est attendue (le décodage ne peut plus suivre les images P).
    fn need_key(&mut self) {
        if !self.need_key {
            self.need_key = true;
            self.key_since = self.clock;
        }
    }

    /// Bilan depuis la dernière lecture.
    pub fn take_stats(&mut self) -> RxStats {
        std::mem::take(&mut self.stats)
    }

    /// Budget d'abandon d'une image incomplète : délai de réparation appris
    /// plus `GIVE_UP_MARGIN`, entre `GIVE_UP_MIN` et `GIVE_UP_MAX`.
    fn give_up_age(&self) -> Duration {
        (self.repair_delay.unwrap_or_default() + GIVE_UP_MARGIN).clamp(GIVE_UP_MIN, GIVE_UP_MAX)
    }

    /// Le même budget en ticks de l'horloge RTP à 90 kHz.
    fn give_up_90k(&self) -> i32 {
        (self.give_up_age().as_millis() as i32).saturating_mul(90)
    }

    /// Note l'instant courant (et le début de l'attente de la première image clé).
    fn see(&mut self, now: Instant) {
        self.clock = Some(now);
        if self.need_key && self.key_since.is_none() {
            self.key_since = Some(now);
        }
    }

    fn extend(&self, seq: u16) -> u64 {
        match self.highest {
            // Base décalée : un paquet un peu plus ancien que le premier reste représentable.
            None => (1 << 32) + u64::from(seq),
            Some(h) => {
                let d = i64::from(seq.wrapping_sub(h as u16) as i16);
                (h as i64 + d).max(0) as u64
            }
        }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.missing.clear();
        self.skip.clear();
        self.next = None;
        self.block = None;
        self.need_key();
    }

    fn set_next(&mut self, n: u64) {
        self.next = Some(n);
        self.scan = n;
    }

    /// Paquet de bourrage (charge vide, sans marqueur) : il compte comme reçu
    /// (pas de NACK) et l'assemblage le saute.
    pub fn padding(&mut self, seq: u16, now: Instant, out: &mut Output) {
        self.accept(seq, None, false, now, out);
    }

    pub fn push(&mut self, p: Incoming, now: Instant, out: &mut Output) {
        self.push_from(p, false, now, out);
    }

    /// Paquet arrivé par retransmission (RTX) : il comble un trou, mais ne
    /// compte jamais comme un recul de la numérotation, et un doublon tardif
    /// d'une image déjà rendue est simplement jeté.
    pub fn push_rtx(&mut self, p: Incoming, now: Instant, out: &mut Output) {
        self.push_from(p, true, now, out);
    }

    fn push_from(&mut self, p: Incoming, rtx: bool, now: Instant, out: &mut Output) {
        let seq = p.seq;
        if p.payload.is_empty() && !p.marker {
            return self.accept(seq, None, rtx, now, out);
        }
        self.accept(seq, Some(p), rtx, now, out);
    }

    /// `p` : `None` pour un paquet de bourrage ; `rtx` : arrivé par retransmission.
    fn accept(&mut self, seq: u16, p: Option<Incoming>, rtx: bool, now: Instant, out: &mut Output) {
        self.see(now);
        self.stats.packets += 1;
        let ext = self.extend(seq);
        if rtx {
            // Un RTX ne dit rien du flux : ni recul, ni redémarrage. Jeté s'il
            // est derrière l'image à venir ou trop loin devant (ancien flux).
            if self.next.is_some_and(|n| ext < n) || self.highest.is_some_and(|h| ext > h + MAX_GAP) {
                return;
            }
        }
        let recul = !rtx && self.highest.is_some_and(|h| h > ext + MAX_GAP) && !self.missing.contains_key(&ext) && self.next.is_none_or(|n| ext < n);
        if rtx {
            // Un RTX ne touche pas à `behind`.
        } else if recul {
            // Flux reparti en arrière sur la même SSRC (émetteur redémarré, sans
            // nouvelle annonce) : au huitième paquet de suite, on repart de là.
            self.behind += 1;
            if self.behind < RESTART_AFTER {
                return;
            }
            self.behind = 0;
            self.reset();
            self.highest = Some(ext);
            self.last_pli = None;
        } else {
            self.behind = 0;
        }
        if self.next.is_some_and(|n| ext < n) || self.buf.contains_key(&ext) || self.skip.contains(&ext) {
            return;
        }
        match self.highest {
            Some(h) if ext > h + MAX_GAP => {
                self.reset();
                self.highest = Some(ext);
            }
            Some(h) if ext > h => {
                for s in h + 1..ext {
                    self.missing.insert(s, Missing { tries: 0, last: None, first: None });
                }
                self.stats.gaps = self.stats.gaps.saturating_add((ext - h - 1) as u32);
                self.highest = Some(ext);
                // Les plus anciens d'abord : un flux dont les numéros sautent sans
                // cesse faisait grossir la table, parcourue à chaque paquet (audit 0.1.33).
                while self.missing.len() > MAX_MISSING {
                    self.missing.pop_first();
                }
            }
            Some(_) => {}
            None => self.highest = Some(ext),
        }
        if let Some(m) = self.missing.remove(&ext)
            && rtx
            && let Some(t) = m.first
        {
            // Seule une réparation (RTX) mesure le lien : un original arrivé en
            // retard n'en est pas une.
            self.stats.repaired += 1;
            self.observe_repair(now.saturating_duration_since(t));
        }
        let marker = p.as_ref().is_some_and(|p| p.marker);
        match p {
            Some(p) => {
                self.buf.insert(ext, p);
            }
            None => {
                self.skip.insert(ext);
            }
        }
        if self.next.is_none() && marker {
            // Début de flux (ou reprise) : on se cale sur la fin d'une image.
            self.drop_through(ext);
        }
        self.assemble(out);
        self.give_up(out);
        // Tampon plein : seule l'image bloquée la plus ancienne est abandonnée.
        while self.buf.len() + self.skip.len() > MAX_BUFFER {
            if self.next.is_none() {
                self.reset();
                break;
            }
            self.abandon_oldest(out);
        }
        self.watch_block(now);
        // Un paquet accepté (média ou RTX) d'indice >= `next` est un progrès :
        // l'âge de l'image en tête repart de là, une grosse image clé étalée
        // par l'émetteur n'est pas coupée en pleine arrivée.
        if let Some((n, t)) = self.block.as_mut()
            && ext >= *n
        {
            *t = now;
        }
        self.repair(now, out);
    }

    /// Au plus une ligne toutes les `REPAIR_LOG_EVERY` dans `partage.log`, et
    /// seulement une fois une réparation mesurée : rien par paquet.
    fn log_repair(&mut self, now: Instant) {
        let Some(r) = self.repair_delay.filter(|_| self.samples > 0) else { return };
        if self.repair_logged.is_some_and(|t| now.saturating_duration_since(t) < REPAIR_LOG_EVERY) {
            return;
        }
        self.repair_logged = Some(now);
        crate::sharelog::line(format_args!("vidéo reçue : réparation apprise {} ms ({} mesures), relance {} ms", r.as_millis(), self.samples, self.retry().as_millis()));
    }

    /// Minuterie : à appeler à intervalle court (de l'ordre de 40 ms) sans
    /// attendre de paquet. Abandonne l'image bloquée sans progrès depuis le budget (`give_up_age`),
    /// relance les NACK dus et redemande une image clé au rythme borné.
    /// L'idée d'une minuterie de réception vient de Serein (© 2026 Serein
    /// contributors) ; la structure ici est propre à Ferrocord.
    pub fn tick(&mut self, now: Instant, out: &mut Output) {
        self.see(now);
        self.watch_block(now);
        while self.block.is_some_and(|(_, t)| now.saturating_duration_since(t) >= self.give_up_age()) {
            let before = self.next;
            self.abandon_oldest(out);
            self.watch_block(now);
            if self.next == before {
                break;
            }
        }
        self.repair(now, out);
        self.log_repair(now);
    }

    /// Suit l'âge de l'image en tête (remis à chaque progrès) : elle est
    /// bloquée tant que des paquets de `next` attendent un trou ou un marqueur.
    fn watch_block(&mut self, now: Instant) {
        let blocked = self.next.filter(|&n| self.buf.range(n..).next().is_some());
        self.block = match (blocked, self.block) {
            (Some(n), Some((b, t))) if b == n => Some((n, t)),
            (Some(n), _) => Some((n, now)),
            (None, _) => None,
        };
    }

    /// Prend une mesure de réparation : lissage exponentiel (7/8 de l'ancien,
    /// 1/8 du nouveau), la première mesure telle quelle. L'idée de mesurer le
    /// délai des réparations vient de Serein (© 2026 Serein contributors) ; la
    /// règle de relance est propre à Ferrocord.
    fn observe_repair(&mut self, d: Duration) {
        if d > REPAIR_MAX {
            return;
        }
        self.repair_delay = Some(match self.repair_delay {
            None => d,
            Some(old) => (old * 7 + d) / 8,
        });
        self.samples = (self.samples + 1).min(REPAIR_SAMPLES);
        self.stats.repair_max_ms = self.stats.repair_max_ms.max(d.as_millis() as u32);
    }

    /// Intervalle entre deux NACK d'un même trou : le délai appris plus une
    /// marge de moitié (10 ms au moins), borné ; `NACK_RETRY` tant que moins de
    /// trois réparations ont été mesurées.
    fn retry(&self) -> Duration {
        match self.repair_delay {
            Some(r) if self.samples >= REPAIR_SAMPLES => (r + (r / 2).max(Duration::from_millis(10))).clamp(RETRY_MIN, RETRY_MAX),
            _ => NACK_RETRY,
        }
    }

    /// NACK dus (trois essais, `retry()` entre deux) et PLI (au plus toutes les 500 ms).
    fn repair(&mut self, now: Instant, out: &mut Output) {
        let retry = self.retry();
        let missing_ok = |m: &Missing| m.tries < NACK_TRIES && m.last.is_none_or(|t| now.saturating_duration_since(t) >= retry);
        for (s, m) in self.missing.iter_mut() {
            if missing_ok(m) {
                m.tries += 1;
                m.last = Some(now);
                m.first.get_or_insert(now);
                out.nack.push(*s as u16);
                self.stats.nacks += 1;
            }
        }
        if self.need_key && self.take_pli(now) {
            out.pli = true;
        }
    }

    /// Oublie tout jusqu'au paquet `ext` compris ; l'image suivante commence après.
    fn drop_through(&mut self, ext: u64) {
        self.buf = self.buf.split_off(&(ext + 1));
        self.missing = self.missing.split_off(&(ext + 1));
        self.skip = self.skip.split_off(&(ext + 1));
        self.set_next(ext + 1);
    }

    fn assemble(&mut self, out: &mut Output) {
        while let Some(mut n) = self.next {
            // Le bourrage en tête n'est pas le début d'une image.
            let start = n;
            while self.skip.remove(&n) {
                n += 1;
            }
            if n != start {
                self.set_next(n);
            }
            // Reprise de la recherche du marqueur là où elle s'était arrêtée.
            let mut s = self.scan.max(n);
            let end = loop {
                #[cfg(test)]
                {
                    self.lookups += 1;
                }
                match self.buf.get(&s) {
                    None if self.skip.contains(&s) => s += 1,
                    None => break None,
                    Some(p) if p.marker => break Some(s),
                    Some(_) => s += 1,
                }
            };
            let Some(end) = end else {
                self.scan = s;
                return;
            };
            let parts: Vec<Incoming> = (n..=end).filter_map(|k| self.buf.remove(&k)).collect();
            self.skip = self.skip.split_off(&(end + 1));
            self.set_next(end + 1);
            let ts = parts[0].ts;
            let data = if parts.iter().all(|p| p.ts == ts) { self.depacketize(&parts) } else { None };
            match data {
                Some((data, keyframe)) => {
                    if keyframe && self.need_key {
                        self.need_key = false;
                        let waited = self.key_since.take().zip(self.clock).map_or(0, |(a, b)| b.saturating_duration_since(a).as_millis());
                        crate::sharelog::line(format_args!("vidéo reçue (ssrc {}) : image clé reçue après {waited} ms d'attente", self.ssrc));
                    }
                    if !self.need_key {
                        self.stats.frames += 1;
                        out.frames.push(Assembled { ts, keyframe, data });
                    } else {
                        self.stats.dropped_for_key += 1;
                    }
                }
                None => self.need_key(),
            }
        }
    }

    /// Image et « image clé ». H.264 et VP8 : lu dans l'image (ces octets
    /// restent en clair sous DAVE) ; VP9 et AV1 : dans les en-têtes des paquets.
    fn depacketize(&self, parts: &[Incoming]) -> Option<(Vec<u8>, bool)> {
        let it = parts.iter().map(|p| p.payload.as_slice());
        match self.codec {
            Codec::H264 => h264::depacketize(it).map(|d| {
                let key = h264::is_keyframe(&d);
                (d, key)
            }),
            Codec::Vp8 => vp8::depacketize(it).map(|d| {
                let key = vp8::is_keyframe(&d);
                (d, key)
            }),
            Codec::Vp9 => vp9::depacketize(it),
            Codec::Av1 => av1::depacketize(it),
        }
    }

    /// Image bloquée par un trou trop ancien ou des NACK épuisés : sautée.
    fn give_up(&mut self, out: &mut Output) {
        loop {
            let Some(n) = self.next else { return };
            let Some((_, first)) = self.buf.range(n..).next() else { return };
            let newest = self.highest.and_then(|h| self.buf.get(&h)).map_or(first.ts, |p| p.ts);
            let stale = newest.wrapping_sub(first.ts) as i32 > self.give_up_90k();

            if !stale {
                return;
            }
            self.abandon_oldest(out);
        }
    }

    /// Abandonne l'image bloquée la plus ancienne (du trou au marqueur suivant)
    /// et demande une image clé ; sans marqueur après le trou, tout est vidé.
    fn abandon_oldest(&mut self, out: &mut Output) {
        let Some(n) = self.next else { return };
        // `assemble` a déjà avancé `scan` jusqu'au premier trou.
        let gap = self.scan.max(n);
        let marker = self.buf.range(gap..).find(|(_, p)| p.marker).map(|(k, _)| *k);
        self.stats.abandoned += 1;
        self.need_key();
        match marker {
            Some(m) => {
                self.drop_through(m);
                self.assemble(out);
            }
            None => {
                self.buf.clear();
                self.missing.clear();
                self.skip.clear();
                self.next = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paquets VP8 de `frames` images de `size` octets ; la première est une image clé.
    fn stream(frames: u32, size: usize) -> Vec<Incoming> {
        let mut out = Vec::new();
        let mut seq = 0u16;
        for f in 0..frames {
            let mut data = vec![(f as u8) | 1; size];
            if f == 0 {
                data[0] = 0;
            }
            let p = vp8::packetize(&data, 500);
            let n = p.len();
            for (k, payload) in p.into_iter().enumerate() {
                out.push(Incoming { seq, ts: f * 3000, marker: k + 1 == n, payload });
                seq = seq.wrapping_add(1);
            }
        }
        out
    }

    fn feed(r: &mut Receiver, pkts: impl IntoIterator<Item = Incoming>, now: Instant) -> Output {
        let mut out = Output::default();
        for p in pkts {
            r.push(p, now, &mut out);
        }
        out
    }

    /// Le premier paquet porte un marqueur factice (fin d'une image précédente).
    fn primed(r: &mut Receiver, first_seq: u16, now: Instant) {
        feed(r, [Incoming { seq: first_seq.wrapping_sub(1), ts: 0, marker: true, payload: vec![0x10] }], now);
    }

    #[test]
    fn ordre_et_desordre() {
        let now = Instant::now();
        let pkts = stream(4, 1800);
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let mut shuffled = pkts.clone();
        shuffled.swap(1, 3);
        shuffled.swap(5, 6);
        let out = feed(&mut r, shuffled, now);
        assert_eq!(out.frames.len(), 4);
        assert!(out.frames[0].keyframe);
        assert_eq!(out.frames.iter().map(|f| f.ts).collect::<Vec<_>>(), vec![0, 3000, 6000, 9000]);
        assert_eq!(out.frames[2].data, vec![3u8; 1800]);
    }

    #[test]
    fn perte_nack_puis_retransmission() {
        let now = Instant::now();
        let pkts = stream(3, 1800);
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let lost = pkts[5].clone();
        let mut out = feed(&mut r, pkts.iter().filter(|p| p.seq != 5).cloned(), now);
        assert_eq!(out.nack, vec![5]);
        assert_eq!(out.frames.len(), 1, "la deuxième image attend le paquet perdu");
        // Pas de nouvelle demande avant 100 ms.
        let again = feed(&mut r, [], now);
        assert!(again.nack.is_empty());
        r.push(lost, now, &mut out);
        assert_eq!(out.frames.len(), 3);
        assert!(r.missing.is_empty());
    }

    #[test]
    fn image_abandonnee_puis_image_cle() {
        let t0 = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t0);
        let pkts = stream(30, 600);
        // Le paquet 3 (deuxième image) ne revient jamais.
        let t1 = t0 + Duration::from_secs(1);
        let out = feed(&mut r, pkts.iter().filter(|p| p.seq != 3).cloned(), t1);
        assert!(out.pli, "PLI demandé");
        // Seule la première image passe : les suivantes ne sont pas des images clés.
        assert_eq!(out.frames.len(), 1);
        // Image clé suivante : le flux reprend.
        let mut key = vec![0u8; 600];
        key[1] = 9;
        let seq = 60u16;
        let mut out = Output::default();
        for (k, payload) in vp8::packetize(&key, 500).into_iter().enumerate() {
            r.push(Incoming { seq: seq + k as u16, ts: 400_000, marker: k == 1, payload }, t1, &mut out);
        }
        assert_eq!(out.frames.len(), 1);
        assert!(out.frames[0].keyframe);
    }

    #[test]
    fn numeros_qui_rebouclent_et_doublons() {
        let now = Instant::now();
        let mut pkts = stream(3, 1200);
        for p in &mut pkts {
            p.seq = p.seq.wrapping_add(65530);
        }
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 65530, now);
        let mut all = pkts.clone();
        all.insert(2, pkts[1].clone());
        let out = feed(&mut r, all, now);
        assert_eq!(out.frames.len(), 3);
        assert!(out.nack.is_empty());
    }

    #[test]
    fn grand_saut_repart_de_zero() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let now = now + Duration::from_secs(1);
        let mut out = feed(&mut r, [Incoming { seq: 2000, ts: 1, marker: false, payload: vec![0x10, 0] }], now);
        assert!(out.nack.is_empty(), "pas de NACK sur 2000 paquets");
        assert!(out.pli);
        r.push(Incoming { seq: 2001, ts: 1, marker: true, payload: vec![0x10, 0] }, now, &mut out);
        assert!(out.frames.is_empty());
    }

    /// Une image de `n` paquets, numéros `first..`, horodatage `ts` ; clé ou non (VP8).
    fn big_frame(first: u16, n: usize, ts: u32, key: bool) -> Vec<Incoming> {
        (0..n)
            .map(|k| {
                let payload = match (k, key) {
                    (0, true) => vec![0x10, 0],
                    (0, false) => vec![0x10, 7],
                    _ => vec![0x00, 7],
                };
                Incoming { seq: first.wrapping_add(k as u16), ts, marker: k + 1 == n, payload }
            })
            .collect()
    }

    #[test]
    fn image_de_plus_de_1024_paquets_dans_l_ordre() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        // Une petite image clé, puis la grande image, une seconde plus tard :
        // un PLI serait de nouveau permis (PLI_EVERY), donc son absence prouve.
        assert_eq!(feed(&mut r, big_frame(0, 2, 0, true), now).frames.len(), 1);
        let now = now + Duration::from_secs(1);
        let out = feed(&mut r, big_frame(2, 1500, 3000, false), now);
        assert_eq!(out.frames.len(), 1);
        assert_eq!(out.frames[0].ts, 3000);
        assert!(!out.pli, "aucune image clé redemandée");
        assert!(out.nack.is_empty());
    }

    #[test]
    fn assemblage_sans_cout_quadratique() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let mut pkts = big_frame(0, 4000, 0, true);
        let last = pkts.pop().expect("dernier paquet");
        let mut out = Output::default();
        for p in pkts {
            r.push(p, now, &mut out);
        }
        // La recherche du marqueur n'a pas à repartir de `next` à chaque paquet :
        // un nombre de recherches linéaire (l'ancien parcours en faisait ~8 millions).
        assert_eq!(r.scan, r.next.expect("calé") + 3999);
        assert!(r.lookups < 3 * 4000, "recherches : {}", r.lookups);
        r.push(last, now, &mut out);
        assert_eq!(out.frames.len(), 1);
        assert!(r.lookups < 4 * 4000, "recherches : {}", r.lookups);
    }

    #[test]
    fn grande_image_avec_trou_comble_tard() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        assert_eq!(feed(&mut r, big_frame(0, 2, 0, true), now).frames.len(), 1);
        let pkts = big_frame(2, 1500, 3000, false);
        let held = pkts[3].clone();
        let now = now + Duration::from_secs(1);
        let mut out = feed(&mut r, pkts.into_iter().filter(|p| p.seq != 5), now);
        assert!(out.frames.is_empty());
        assert!(!out.pli);
        assert_eq!(r.buf.len(), 1499);
        r.push(held, now, &mut out);
        assert_eq!(out.frames.len(), 1, "image rendue après le paquet en retard");
        assert!(!out.pli);
    }

    #[test]
    fn debordement_n_abandonne_que_l_image_bloquee() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let mut out = feed(&mut r, big_frame(0, 2, 0, true), now);
        assert_eq!(out.frames.len(), 1);
        // Image X bloquée par son paquet 3 (jamais livré), puis une image Y
        // complète dont les paquets font déborder le tampon.
        for p in big_frame(2, 2000, 100, false).into_iter().filter(|p| p.seq != 3) {
            r.push(p, now, &mut out);
        }
        let y = big_frame(2002, 2300, 200, false);
        let now = now + Duration::from_secs(1);
        for p in &y[..2150] {
            r.push(p.clone(), now, &mut out);
        }
        assert!(out.pli, "image clé redemandée");
        assert!(r.next.is_some(), "le flux n'est pas remis à zéro");
        assert!(r.buf.len() > 2000 && r.buf.len() <= MAX_BUFFER, "Y reste en tampon : {}", r.buf.len());
        // Le reste de Y arrive, puis une image clé : le flux reprend.
        for p in &y[2150..] {
            r.push(p.clone(), now, &mut out);
        }
        for p in big_frame(4302, 3, 3000, true) {
            r.push(p, now, &mut out);
        }
        assert!(out.frames.last().is_some_and(|f| f.keyframe && f.ts == 3000));
    }

    #[test]
    fn flux_reparti_en_arriere() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 20_000, now);
        let out = feed(&mut r, big_frame(20_000, 100, 0, true), now);
        assert_eq!(out.frames.len(), 1);
        let later = now + Duration::from_millis(100);
        let mut out = Output::default();
        for k in 0..7u16 {
            r.push(Incoming { seq: k, ts: 9000, marker: false, payload: vec![0x10, 0] }, later, &mut out);
            assert!(!out.pli, "pas encore au paquet {k}");
        }
        r.push(Incoming { seq: 7, ts: 9000, marker: true, payload: vec![0x10, 0] }, later, &mut out);
        assert!(out.pli, "PLI au huitième paquet");
        // Image clé suivante : le flux reprend.
        for p in big_frame(8, 3, 12_000, true) {
            r.push(p, later, &mut out);
        }
        assert!(out.frames.last().is_some_and(|f| f.keyframe && f.ts == 12_000));
    }

    #[test]
    fn vieux_paquets_epars_ignores() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 20_000, now);
        let mut out = feed(&mut r, big_frame(20_000, 10, 0, true), now);
        let (next, highest) = (r.next, r.highest);
        // Quelques vieux paquets épars ne font pas repartir le flux.
        for k in 0..5u16 {
            r.push(Incoming { seq: k, ts: 1, marker: false, payload: vec![0x10, 0] }, now, &mut out);
        }
        r.push(Incoming { seq: 20_010, ts: 3000, marker: true, payload: vec![0x10, 1] }, now, &mut out);
        for k in 5..10u16 {
            r.push(Incoming { seq: k, ts: 1, marker: false, payload: vec![0x10, 0] }, now, &mut out);
        }
        assert_eq!(out.frames.len(), 2);
        assert!(!out.pli);
        assert_eq!(r.highest, Some(highest.expect("calé") + 1));
        assert_eq!(r.next, next.map(|n| n + 1));
    }

    /// Un doublon RTX tardif d'une image déjà rendue ne compte pas comme un recul.
    #[test]
    fn doublons_rtx_tardifs_sans_reset() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let now = now + Duration::from_secs(1);
        let frame = big_frame(0, 1000, 0, true);
        let held: Vec<Incoming> = frame.iter().filter(|p| p.seq < 8).cloned().collect();
        let mut out = feed(&mut r, frame.into_iter().filter(|p| p.seq >= 8), now);
        assert!(out.frames.is_empty());
        for p in held.iter().cloned() {
            r.push_rtx(p, now, &mut out);
        }
        assert_eq!(out.frames.len(), 1, "image clé rendue");
        // La suite avance de plus de MAX_GAP, puis les mêmes RTX reviennent.
        let later = now + Duration::from_secs(1);
        let mut out = feed(&mut r, big_frame(1000, 600, 3000, false), later);
        assert_eq!(out.frames.len(), 1);
        let (next, highest) = (r.next, r.highest);
        let much_later = later + Duration::from_secs(1);
        for p in held {
            r.push_rtx(p, much_later, &mut out);
        }
        assert!(!out.pli, "aucun PLI");
        assert_eq!((r.next, r.highest), (next, highest));
        assert_eq!(r.behind, 0);
        for p in big_frame(1600, 3, 6000, false) {
            r.push(p, much_later, &mut out);
        }
        assert_eq!(out.frames.len(), 2, "l'image P suivante sort");
    }

    #[test]
    fn paquet_de_bourrage_saute() {
        let now = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, now);
        let mut out = feed(&mut r, big_frame(0, 3, 0, true), now);
        // Bourrage vide au numéro suivant, sans marqueur, puis une image P.
        r.push(Incoming { seq: 3, ts: 0, marker: false, payload: Vec::new() }, now, &mut out);
        for p in big_frame(4, 2, 3000, false) {
            r.push(p, now, &mut out);
        }
        assert_eq!(out.frames.iter().map(|f| f.ts).collect::<Vec<_>>(), vec![0, 3000]);
        assert!(!r.need_key);
        assert!(out.nack.is_empty());
        assert!(r.skip.is_empty());
    }

    /// Flux qui s'arrête sur une image incomplète : NACK relancés au rythme
    /// prévu puis abandon et PLI, sans qu'aucun paquet n'arrive (horloge simulée).
    #[test]
    fn minuterie_relance_puis_abandonne_sans_paquet() {
        // Le PLI du départ du flux est parti à `t00` : celui de l'abandon peut repartir à `t0`.
        let t00 = Instant::now();
        let t0 = t00 + Duration::from_secs(1);
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t00);
        assert_eq!(feed(&mut r, big_frame(0, 2, 0, true), t00).frames.len(), 1);
        // Image P de 5 paquets (2 à 6) : le paquet 4 est perdu, le marqueur aussi.
        let out = feed(&mut r, big_frame(2, 5, 3000, false).into_iter().filter(|p| p.seq != 4 && p.seq != 6), t0);
        assert_eq!(out.nack, vec![4]);
        assert!(!out.pli);
        fn tick_at(r: &mut Receiver, t0: Instant, ms: u64) -> Output {
            let mut o = Output::default();
            r.tick(t0 + Duration::from_millis(ms), &mut o);
            o
        }
        assert!(tick_at(&mut r, t0, 40).nack.is_empty(), "pas avant 100 ms");
        assert_eq!(tick_at(&mut r, t0, 100).nack, vec![4], "deuxième essai");
        let o = tick_at(&mut r, t0, 119);
        assert!(!o.pli && o.nack.is_empty(), "l'image n'a pas encore 120 ms");
        // 120 ms d'âge réel (sans mesure du lien), sans nouveau paquet : abandon et PLI.
        let o = tick_at(&mut r, t0, 120);
        assert!(o.pli, "PLI à l'abandon");
        assert!(o.frames.is_empty());
        assert!(r.missing.is_empty() && r.next.is_none(), "image abandonnée");
        // Le PLI se répète au plus toutes les 500 ms tant qu'aucune image clé.
        assert!(!tick_at(&mut r, t0, 500).pli);
        assert!(tick_at(&mut r, t0, 700).pli);
    }

    /// Image sans trou mais sans marqueur (dernier paquet perdu sur un écran
    /// immobile) : abandonnée sur son âge, pas sur un horodatage plus récent.
    #[test]
    fn minuterie_abandonne_l_image_dont_le_marqueur_manque() {
        let t00 = Instant::now();
        let t0 = t00 + Duration::from_secs(1);
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t00);
        assert_eq!(feed(&mut r, big_frame(0, 2, 0, true), t00).frames.len(), 1);
        let out = feed(&mut r, big_frame(2, 4, 3000, false).into_iter().take(3), t0);
        assert!(out.nack.is_empty() && out.frames.is_empty());
        let mut o = Output::default();
        r.tick(t0 + Duration::from_millis(119), &mut o);
        assert!(!o.pli && r.next.is_some());
        r.tick(t0 + Duration::from_millis(120), &mut o);
        assert!(o.pli, "image abandonnée");
        assert!(r.buf.is_empty());
        // Sans marqueur en attente, le flux se recale sur la fin d'une image :
        // l'image clé suivante reprend le flux.
        for p in big_frame(6, 3, 9000, true).into_iter().chain(big_frame(9, 3, 12_000, true)) {
            r.push(p, t0 + Duration::from_millis(600), &mut o);
        }
        assert!(o.frames.last().is_some_and(|f| f.keyframe));
    }

    /// Image dont le marqueur manque, sur un récepteur qui a appris `delay_ms` :
    /// le tic (en ms après la dernière arrivée) où elle est abandonnée.
    fn abandoned_at(delay_ms: u64) -> Option<u64> {
        let (mut r, t, seq) = if delay_ms == 0 {
            let t00 = Instant::now();
            let t = t00 + Duration::from_secs(1);
            let mut r = Receiver::new(Codec::Vp8);
            primed(&mut r, 0, t00);
            feed(&mut r, big_frame(0, 2, 0, true), t00);
            (r, t, 2)
        } else {
            learned(delay_ms, 3)
        };
        let out = feed(&mut r, big_frame(seq, 4, 90_000, false).into_iter().take(3), t);
        assert!(!out.pli && out.frames.is_empty());
        (1..800).find(|&ms| {
            let mut o = Output::default();
            r.tick(t + Duration::from_millis(ms), &mut o);
            o.pli
        })
    }

    /// Budget d'abandon : délai appris plus 40 ms, entre 120 et 400 ms.
    #[test]
    fn budget_d_abandon_adaptatif() {
        assert_eq!(abandoned_at(0), Some(120), "sans mesure : le minimum");
        assert_eq!(abandoned_at(20), Some(120), "20 + 40 reste sous le minimum");
        assert_eq!(abandoned_at(100), Some(140), "délai appris + 40 ms");
        assert_eq!(abandoned_at(250), Some(290));
        assert_eq!(abandoned_at(900), Some(400), "borné à 400 ms");
    }

    /// Grosse image clé étalée par l'émetteur : tant que ses paquets arrivent,
    /// elle n'est pas abandonnée (l'âge repart à chaque progrès).
    #[test]
    fn minuterie_n_abandonne_pas_une_image_qui_progresse() {
        let t0 = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t0);
        let mut frames = Vec::new();
        for (k, p) in big_frame(0, 30, 0, true).into_iter().enumerate() {
            // Un paquet par 30 ms, un tic toutes les 10 ms entre deux.
            let at = t0 + Duration::from_millis(30 * k as u64);
            let mut o = Output::default();
            r.push(p, at, &mut o);
            for d in [10, 20] {
                r.tick(at + Duration::from_millis(d), &mut o);
            }
            frames.append(&mut o.frames);
        }
        assert_eq!(frames.len(), 1, "image rendue entière");
        assert!(frames[0].keyframe);
    }

    /// Un flux complet et au repos n'a rien à faire pour la minuterie.
    #[test]
    fn minuterie_ne_touche_pas_un_flux_complet() {
        let t0 = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t0);
        feed(&mut r, big_frame(0, 2, 0, true), t0);
        let mut o = Output::default();
        r.tick(t0 + Duration::from_secs(10), &mut o);
        assert!(!o.pli && o.nack.is_empty() && o.frames.is_empty());
    }

    /// Récepteur ayant mesuré `repairs` réparations de `delay_ms` chacune (un
    /// trou par image, RTX reçu `delay_ms` après le premier NACK). Rend aussi
    /// l'instant courant et le prochain numéro libre.
    fn learned(delay_ms: u64, repairs: usize) -> (Receiver, Instant, u16) {
        let mut t = Instant::now();
        let mut r = Receiver::new(Codec::Vp8);
        primed(&mut r, 0, t);
        assert_eq!(feed(&mut r, big_frame(0, 2, 0, true), t).frames.len(), 1);
        let mut seq = 2u16;
        for i in 0..repairs {
            let ts = 3000 * (i as u32 + 1);
            let out = feed(&mut r, big_frame(seq, 3, ts, false).into_iter().filter(|p| p.seq != seq + 1), t);
            assert_eq!(out.nack, vec![seq + 1]);
            let mut out = Output::default();
            let lost = big_frame(seq, 3, ts, false).remove(1);
            r.push_rtx(lost, t + Duration::from_millis(delay_ms), &mut out);
            assert_eq!(out.frames.len(), 1, "le RTX comble le trou");
            seq += 3;
            t += Duration::from_secs(1);
        }
        (r, t, seq)
    }

    /// Premier NACK d'un nouveau trou à `t`, puis les instants (en ms après `t`)
    /// où les relances partent, vus au pas de 1 ms.
    fn retry_times(r: &mut Receiver, t: Instant, seq: u16) -> Vec<u64> {
        let out = feed(r, big_frame(seq, 3, 90_000, false).into_iter().filter(|p| p.seq != seq + 1), t);
        assert_eq!(out.nack, vec![seq + 1]);
        let mut times = vec![0];
        for ms in 1..600 {
            let mut o = Output::default();
            r.tick(t + Duration::from_millis(ms), &mut o);
            if o.nack.contains(&(seq + 1)) {
                times.push(ms);
            }
        }
        times
    }

    #[test]
    fn relance_apprise_sur_un_lien_rapide() {
        let (mut r, t, seq) = learned(20, 3);
        // 20 ms de réparation + marge de 10 ms : relance à 30 ms et non 100.
        assert_eq!(&retry_times(&mut r, t, seq)[..2], &[0, 30]);
    }

    #[test]
    fn relance_apprise_bornee_sur_un_lien_lent() {
        let (mut r, t, seq) = learned(200, 3);
        let times = retry_times(&mut r, t, seq);
        assert_eq!(&times[..2], &[0, 160], "borne haute de 160 ms");
    }

    #[test]
    fn relance_par_defaut_avant_trois_mesures() {
        let (mut r, t, seq) = learned(20, 2);
        assert_eq!(&retry_times(&mut r, t, seq)[..2], &[0, 100]);
    }

    #[test]
    fn original_tardif_ne_change_pas_la_relance() {
        let (mut r, mut t, seq) = learned(20, 3);
        let before = r.repair_delay;
        // Trou comblé par le paquet d'origine (arrivé tard, sans RTX) : aucune mesure.
        let out = feed(&mut r, big_frame(seq, 3, 90_000, false).into_iter().filter(|p| p.seq != seq + 1), t);
        assert_eq!(out.nack, vec![seq + 1]);
        t += Duration::from_millis(400);
        let mut out = Output::default();
        r.push(big_frame(seq, 3, 90_000, false).remove(1), t, &mut out);
        assert_eq!(out.frames.len(), 1);
        assert_eq!(r.repair_delay, before);
        assert_eq!(&retry_times(&mut r, t, seq + 3)[..2], &[0, 30]);
    }

    #[test]
    fn ligne_du_delai_appris_toutes_les_10_s() {
        let (mut r, t0, _) = learned(20, 3);
        let mut o = Output::default();
        let t = t0 + Duration::from_secs(60);
        r.tick(t, &mut o);
        assert_eq!(r.repair_logged, Some(t));
        r.tick(t + Duration::from_secs(9), &mut o);
        assert_eq!(r.repair_logged, Some(t), "pas avant 10 s");
        r.tick(t + Duration::from_secs(10), &mut o);
        assert_eq!(r.repair_logged, Some(t + Duration::from_secs(10)));
        // Sans mesure, rien n'est écrit.
        let (mut r, t, _) = learned(2000, 3);
        r.tick(t, &mut o);
        assert!(r.repair_logged.is_none());
    }

    #[test]
    fn reparation_de_plus_d_une_seconde_ignoree() {
        let (r, _, _) = learned(2000, 3);
        assert_eq!(r.samples, 0);
        assert!(r.repair_delay.is_none());
        assert_eq!(r.retry(), NACK_RETRY);
    }
}
