//! Moteur audio du vocal, sans périphérique : la capture y entre en
//! échantillons et en sort en trames Opus ; les trames reçues y entrent par
//! personne et la lecture en tire le mixage stéréo.
//!
//! Il se coupe en deux moitiés indépendantes, [`Capture`] et [`Playback`],
//! pour vivre sur les deux fils audio sans verrou : le son joué (référence
//! de l'annulation d'écho) passe de l'une à l'autre par une file sans
//! verrou (`audio::io::ring`). [`Engine`] les réunit (tests, banc).
//!
//! Côté lecture, tout est préalloué : en marche normale, le côté lecture ne
//! prend ni ne rend rien au tas. Une personne silencieuse depuis 5 s passe au
//! réservoir (16 places) et en ressort remise à neuf à son retour ; seule
//! l'arrivée d'une personne quand le réservoir est vide alloue.

mod codec;
mod jitter;
mod mix;
#[cfg(test)]
pub(crate) mod tests;

pub use codec::{DEFAULT_BITRATE, FRAME, MAX_PACKET, SAMPLE_RATE, SHARE_BITRATE, SILENCE};
/// Décodeur Opus des sons courts (`audio::clip`).
pub use codec::{MAX_DECODED, VoiceDecoder};

use crate::audio::dsp::level::{self, rms_db, VoiceGate, FLOOR_DB};
use codec::{MusicEncoder, VoiceEncoder};
use jitter::{Jitter, Next};
use crate::voice::sante::{self, Etage, SANTE};
use mix::{Limiter, Ramp};
use crate::voice::sync::Clock;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Trames de silence envoyées à chaque arrêt de l'émission (demandé par Discord).
const TRAILING_SILENCE: usize = 5;
/// Personne purgée après 5 s sans rien à jouer.
const PURGE_FRAMES: u32 = 250;
/// Une personne dont la voix n'est pas décodée (sourdine, personne rendue
/// muette) « parle » si un paquet de plus de 3 octets est arrivé depuis moins que ça.
const SPEAKING_WINDOW: Duration = Duration::from_millis(250);
/// Niveau (dBFS, valeur efficace d'une trame décodée) au-dessus duquel une
/// personne « parle » : un souffle ou un appui-pour-parler tenu en silence,
/// qui passent la porte de l'autre, restent dessous.
const SPEAKING_DB: f32 = -45.0;
/// Maintien de « parle » après la dernière trame au-dessus du seuil : 200 ms.
const SPEAKING_HOLD_FRAMES: u32 = 10;
/// Une trame décodée plus basse que ça (dBFS) est jetée en priorité quand la
/// lecture a du retard à rattraper : le décodeur l'a vue, son état reste juste.
const QUIET_DB: f32 = -48.0;
/// Borne du nombre de personnes suivies (un salon vocal en compte 99 au plus).
const MAX_PEERS: usize = 128;
/// Personnes purgées gardées en vue d'être reprises sans allocation.
const MAX_SPARE: usize = 16;
const MAX_PREFS: usize = 1024;
/// Personnes en voix prioritaire retenues à la fois (au-delà, ignorées).
const MAX_PRIORITY: usize = 16;
/// Facteur appliqué aux autres voix tant qu'une personne parle en voix
/// prioritaire (environ -10 dB), glissé sur 20 ms comme tout changement de volume.
pub const PRIORITY_DUCK: f32 = 0.3;

/// Prise sur le micro (enregistrement local d'un appel, lot E4) : chaque
/// trame telle qu'elle est émise ; une tranche vide quand rien ne part
/// (micro coupé, porte fermée).
pub type MicTap = Box<dyn FnMut(&[f32]) + Send>;
/// Prise sur les voix reçues : `Some(personne)` et sa trame stéréo décodée
/// (avant volume, muet local et sourdine), puis `None` à la fin de chaque
/// trame mixée (l'horloge de l'enregistrement).
pub type PeerTap = Box<dyn FnMut(Option<u64>, &[f32]) + Send>;

/// Ouverture de la capture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gate {
    /// Détection de voix (la porte de `dsp::level`, la même que celle du test
    /// du micro) : ouverte au-dessus du seuil (dBFS), avec maintien ; `auto` :
    /// seuil déduit du bruit de fond.
    Voice { auto: bool, threshold_db: f32 },
    /// Appui-pour-parler : ouverte tant que la touche est enfoncée.
    PushToTalk { pressed: bool },
}

impl Default for Gate {
    fn default() -> Self {
        Gate::Voice { auto: false, threshold_db: -50.0 }
    }
}

#[derive(Clone, Copy)]
struct Prefs {
    volume: f32,
    muted: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { volume: 1.0, muted: false }
    }
}

struct Peer {
    jitter: Jitter,
    dec: VoiceDecoder,
    /// Échantillons décodés pas encore mixés (paquets plus longs que 20 ms).
    pend: Vec<f32>,
    pend_pos: usize,
    pend_len: usize,
    idle: u32,
    /// Dernier paquet de plus de 3 octets (filtre préalable : un paquet DTX
    /// est muet sans qu'on ait à le décoder).
    last_voice: Option<Instant>,
    /// Trames restantes de maintien de « parle », posées par l'énergie du son décodé.
    voiced: u32,
    /// La voix est décodée à chaque trame (faux : sourdine ou personne rendue muette).
    decoding: bool,
    /// Volume de la personne, glissé sur 20 ms quand il change.
    gain: Ramp,
    /// Des paquets ont été avancés sans être décodés (sourdine, personne
    /// rendue muette) : le décodeur repart de zéro au prochain décodage.
    stale: bool,
    /// Trames décodées puis jetées au rattrapage : pas encore rendues à
    /// [`Playback::take_stats`].
    quiet_trimmed: u32,
    /// Compteurs de la gigue déjà rendus.
    seen_lost: u64,
    seen_dropped: u64,
    seen_restarts: u64,
    /// Horloge du direct regardé dont c'est le son (rien pour une voix d'appel).
    clock: Option<Arc<Clock>>,
    /// Dernier paquet de ce mixage, pour l'horloge : son horodatage RTP et sa
    /// position (en paires stéréo) dans la trame mixée.
    mark: Option<(u32, usize)>,
}

/// Ce que la lecture a rencontré depuis le dernier relevé (compteurs de santé).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayStats {
    /// Trames perdues masquées ou reconstruites.
    pub concealed: u32,
    /// Tampons de gigue remis à zéro (flux recommencé).
    pub restarts: u32,
    /// Trames jetées pour rattraper un retard ou un débordement.
    pub trimmed: u32,
}

impl Peer {
    /// Une personne purgée, remise à neuf pour être reprise sans allocation.
    /// Destructuration exhaustive : un champ ajouté à `Peer` doit prendre ici
    /// sa valeur de [`Peer::new`], le compilateur l'impose. `None` si le
    /// décodeur ne se remet pas à neuf (on retombe sur `Peer::new`).
    fn renew(self) -> Option<Self> {
        let Peer {
            mut jitter,
            mut dec,
            pend,
            pend_pos: _,
            pend_len: _,
            idle: _,
            last_voice: _,
            voiced: _,
            decoding: _,
            gain: _,
            stale: _,
            quiet_trimmed: _,
            seen_lost: _,
            seen_dropped: _,
            seen_restarts: _,
            clock: _,
            mark: _,
        } = self;
        if !dec.reset() {
            return None;
        }
        jitter.reset();
        // `pend` est gardé tel quel : `pend_len` vaut 0, son contenu n'est jamais relu.
        Some(Self {
            jitter,
            dec,
            pend,
            pend_pos: 0,
            pend_len: 0,
            idle: 0,
            last_voice: None,
            voiced: 0,
            decoding: true,
            gain: Ramp::default(),
            stale: false,
            quiet_trimmed: 0,
            seen_lost: 0,
            seen_dropped: 0,
            seen_restarts: 0,
            clock: None,
            mark: None,
        })
    }

    fn new() -> Option<Self> {
        Some(Self {
            jitter: Jitter::new(),
            dec: VoiceDecoder::new()?,
            pend: vec![0.0; MAX_DECODED * 2],
            pend_pos: 0,
            pend_len: 0,
            idle: 0,
            last_voice: None,
            voiced: 0,
            decoding: true,
            gain: Ramp::default(),
            stale: false,
            quiet_trimmed: 0,
            seen_lost: 0,
            seen_dropped: 0,
            seen_restarts: 0,
            clock: None,
            mark: None,
        })
    }

    /// Remplit `out` (une trame stéréo) ; rend faux si la personne n'a rien à jouer.
    fn render(&mut self, out: &mut [f32]) -> bool {
        if self.stale {
            // Après des paquets avancés sans décodage : état neuf, rien de périmé.
            self.dec.reset_state();
            self.pend_pos = 0;
            self.pend_len = 0;
            self.stale = false;
        }
        let len = out.len();
        self.decoding = true;
        let active = self.advance(len, Some(&mut *out));
        if !active {
            self.pend_len = 0;
        }
        // « Parle » suit l'énergie du son décodé, pas la taille des paquets.
        if active && rms_db(out) > SPEAKING_DB {
            self.voiced = SPEAKING_HOLD_FRAMES;
        } else {
            self.voiced = self.voiced.saturating_sub(1);
        }
        active
    }

    /// Vrai si la personne parle : son décodé au-dessus du seuil depuis moins
    /// de 200 ms ; sans décodage, un paquet de plus de 3 octets depuis moins de 250 ms.
    fn speaking(&self, now: Instant) -> bool {
        if self.decoding {
            self.voiced > 0
        } else {
            self.last_voice.is_some_and(|t| now.saturating_duration_since(t) < SPEAKING_WINDOW)
        }
    }

    /// Rend à `st` ce que la gigue et le décodage ont compté depuis le dernier relevé.
    fn drain(&mut self, st: &mut PlayStats) {
        let (lost, dropped) = (self.jitter.lost, self.jitter.dropped);
        let restarts = self.jitter.restarts;
        st.trimmed += u32::try_from(dropped - self.seen_dropped).unwrap_or(u32::MAX) + std::mem::take(&mut self.quiet_trimmed);
        st.restarts += u32::try_from(restarts - self.seen_restarts).unwrap_or(u32::MAX);
        // Les vrais trous de numérotation seulement : les masquages de fin de
        // flux (file vide) ne sont pas des pertes.
        st.concealed += u32::try_from(lost - self.seen_lost).unwrap_or(u32::MAX);
        (self.seen_lost, self.seen_dropped, self.seen_restarts) = (lost, dropped, restarts);
    }

    /// Avance le tampon de gigue d'une trame comme `render`, sans décoder :
    /// la voix n'est pas entendue (sourdine, personne rendue muette).
    fn skip(&mut self, len: usize) {
        self.stale = true;
        self.decoding = false;
        self.voiced = 0;
        // Réentendue, la voix monte en 20 ms au lieu de sauter.
        self.gain.mute();
        self.advance(len, None);
    }

    /// Consomme `len` échantillons stéréo ; avec `out`, ils sont décodés et
    /// copiés, sans lui seule la durée des paquets compte. Rend faux si la
    /// personne n'avait rien à jouer.
    fn advance(&mut self, len: usize, mut out: Option<&mut [f32]>) -> bool {
        let mut filled = 0;
        // Borne : chaque tour consomme un paquet ou une trame de masquage.
        for _ in 0..8 {
            if self.pend_pos < self.pend_len {
                let n = (self.pend_len - self.pend_pos).min(len - filled);
                if let Some(o) = out.as_deref_mut() {
                    o[filled..filled + n].copy_from_slice(&self.pend[self.pend_pos..self.pend_pos + n]);
                }
                filled += n;
                self.pend_pos += n;
            }
            if filled == len {
                break;
            }
            let decode = out.is_some();
            let n = match self.jitter.pop_mode(decode) {
                Next::Packet(p) if decode => {
                    let n = self.dec.decode(p, &mut self.pend);
                    // En retard, une trame décodée presque muette est jetée
                    // (le décodeur l'a vue) : la parole n'est pas rognée.
                    if n > 0 && self.jitter.behind() && rms_db(&self.pend[..n * 2]) < QUIET_DB {
                        self.quiet_trimmed += 1;
                        self.pend_pos = 0;
                        self.pend_len = 0;
                        continue;
                    }
                    if n > 0 && self.clock.is_some() && self.mark.is_none() {
                        self.mark = Some((self.jitter.last_ts, filled / 2));
                    }
                    n
                }
                Next::Packet(p) => codec::packet_samples(p),
                Next::Recover(p) if decode => self.dec.recover(p, &mut self.pend),
                Next::Conceal if decode => self.dec.conceal(&mut self.pend),
                Next::Recover(_) | Next::Conceal => FRAME,
                Next::Silent => break,
            };
            self.pend_pos = 0;
            self.pend_len = n * 2;
        }
        if let Some(o) = out {
            o[filled..].fill(0.0);
        }
        if filled == 0 {
            self.idle += 1;
            false
        } else {
            self.idle = 0;
            true
        }
    }
}

/// Niveau brut (dBFS, avant tout traitement) sous lequel le micro « n'envoie
/// aucun son » : le silence numérique d'un micro coupé au matériel (casque,
/// Windows) ou d'un mauvais périphérique. Un vrai micro, même dans une pièce
/// calme, garde un bruit de fond bien au-dessus.
pub const SILENT_MIC_DB: f32 = -90.0;
/// Durée de silence continu, en échantillons à 48 kHz (5 s), avant l'avertissement.
pub const SILENT_MIC_SAMPLES: usize = 5 * SAMPLE_RATE as usize;

/// Changement d'état du détecteur de micro silencieux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilentMicChange {
    /// Cinq secondes de silence numérique, micro ouvert : à signaler.
    Silent,
    /// Le son est revenu après un signalement.
    Heard,
}

/// Détecteur de micro silencieux : compte le silence continu d'un micro
/// ouvert. Sans allocation, une addition par rappel audio. Le signalement
/// n'a lieu qu'une fois par détecteur (le retour du son, lui, se dit).
#[derive(Clone, Copy, Debug, Default)]
pub struct SilentMic {
    quiet: usize,
    /// Le signalement a été fait : plus de nouvel avertissement.
    fired: bool,
    /// Le signalement est en cours (pas encore suivi d'un retour du son).
    shown: bool,
}

impl SilentMic {
    /// `level_db` : niveau brut de la dernière trame ; `samples` : échantillons
    /// écoulés depuis le dernier appel ; `listening` : le micro compte
    /// (ni coupé, ni casque coupé, ni volume d'entrée à zéro, avertissement voulu).
    pub fn update(&mut self, level_db: f32, samples: usize, listening: bool) -> Option<SilentMicChange> {
        if !listening || level_db >= SILENT_MIC_DB {
            self.quiet = 0;
            // Le bandeau se lève aussi quand le micro cesse de compter (coupé,
            // casque coupé, réglage décoché) : jamais affiché micro coupé.
            return if std::mem::take(&mut self.shown) { Some(SilentMicChange::Heard) } else { None };
        }
        self.quiet = self.quiet.saturating_add(samples);
        if self.quiet >= SILENT_MIC_SAMPLES && !self.fired {
            self.fired = true;
            self.shown = true;
            return Some(SilentMicChange::Silent);
        }
        None
    }
}

/// Moitié capture : traitement, porte, encodage.
pub struct Capture {
    enc: Option<VoiceEncoder>,
    gate: Gate,
    vad: VoiceGate,
    muted: bool,
    cap: Vec<f32>,
    cap_len: usize,
    level_db: f32,
    /// Niveau de la dernière trame avant tout traitement.
    raw_db: f32,
    open: bool,
    processor: Option<Box<dyn crate::audio::Processor>>,
    far_end: Vec<f32>,
    tap: Option<MicTap>,
}

impl Default for Capture {
    fn default() -> Self {
        Self::new()
    }
}

impl Capture {
    pub fn new() -> Self {
        let mut c = Self {
            enc: VoiceEncoder::new(),
            gate: Gate::default(),
            vad: VoiceGate::new(false, -50.0),
            muted: false,
            cap: vec![0.0; FRAME],
            cap_len: 0,
            level_db: FLOOR_DB,
            raw_db: FLOOR_DB,
            open: false,
            processor: None,
            far_end: vec![0.0; FRAME],
            tap: None,
        };
        c.set_gate(Gate::default());
        c
    }

    /// Trames Opus prêtes à envoyer ; `far` remplit, avant chaque trame, la
    /// référence d'écho (dernier son joué, mono, 960 échantillons).
    pub fn push_with(&mut self, mono: &[f32], mut far: impl FnMut(&mut [f32])) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut rest = mono;
        while !rest.is_empty() {
            let n = (FRAME - self.cap_len).min(rest.len());
            self.cap[self.cap_len..self.cap_len + n].copy_from_slice(&rest[..n]);
            self.cap_len += n;
            rest = &rest[n..];
            if self.cap_len == FRAME {
                self.cap_len = 0;
                far(&mut self.far_end);
                self.frame(&mut out);
            }
        }
        out
    }

    fn frame(&mut self, out: &mut Vec<Vec<u8>>) {
        // Trame brute entièrement nulle (coupure au matériel, volume d'entrée à
        // 0) avec la porte de voix : traitée comme un micro coupé, sinon la
        // porte apprendrait un bruit de fond à -100 dB et resterait ouverte
        // sur le bruit de la pièce au retour du micro. En appui-pour-parler,
        // la décision ne dépend pas du niveau : la trame suit le chemin normal.
        self.raw_db = rms_db(&self.cap);
        let dead = matches!(self.gate, Gate::Voice { .. }) && self.cap.iter().all(|s| *s == 0.0);
        if self.muted {
            self.vad.reset_hold();
        }
        // Trame nulle pendant le maintien de la porte : elle reste ouverte
        // (la DTX code le silence), sans chaîne ni apprentissage du bruit de
        // fond, pour que les pauses d'un micro virtuel à porte ne fassent pas
        // basculer « je parle ».
        let coasting = dead && !self.muted && self.vad.coast();
        if self.muted || dead {
            // Micro coupé : la chaîne ne tourne pas (seul l'historique du son
            // joué avance, pour reprendre sans réapprendre l'écho), la porte
            // ne s'apprend rien. Le niveau reste mesuré pour le vumètre.
            if let Some(p) = &mut self.processor {
                p.idle(&self.far_end);
            }
            self.level_db = self.raw_db;
            if coasting {
                if let Some(tap) = &mut self.tap {
                    tap(&self.cap);
                }
                if let Some(f) = self.encode()
                    && f.len() > 2
                {
                    out.push(f);
                }
                self.open = true;
                return;
            }
            if let Some(tap) = &mut self.tap {
                tap(&[]);
            }
            if self.open && !self.muted {
                out.extend((0..TRAILING_SILENCE).map(|_| SILENCE.to_vec()));
            }
            self.open = false;
            return;
        }
        // Le niveau décide de la porte : mesuré avant le gain automatique.
        self.level_db = match &mut self.processor {
            Some(p) => p.process(&mut self.cap, &self.far_end),
            None => rms_db(&self.cap),
        };
        let want = match self.gate {
            Gate::Voice { .. } => self.vad.update(self.level_db),
            Gate::PushToTalk { pressed } => pressed,
        };
        // Fondu de 5 ms à l'ouverture de la porte ; à la fermeture, une dernière
        // trame qui s'éteint avant le silence : pas de marche, donc pas de clic.
        let closing = !want && self.open;
        if want && !self.open {
            level::fade_in(&mut self.cap);
        } else if closing {
            level::fade_out(&mut self.cap);
        }
        if let Some(tap) = &mut self.tap {
            // Enregistrement local : ce qui est émis, sinon un silence.
            if want || closing { tap(&self.cap) } else { tap(&[]) }
        }
        if want || closing {
            // libopus : un paquet de 2 octets ou moins est une trame DTX à ne pas envoyer.
            if let Some(f) = self.encode()
                && f.len() > 2
            {
                out.push(f);
            }
        }
        if closing {
            out.extend((0..TRAILING_SILENCE).map(|_| SILENCE.to_vec()));
        }
        self.open = want;
    }

    /// Encode la trame en cours, en mesurant les cycles de l'encodeur.
    fn encode(&mut self) -> Option<Vec<u8>> {
        let t = sante::chronometre();
        let f = self.enc.as_mut().and_then(|e| e.encode(&self.cap));
        sante::noter(Etage::Encodage, t);
        f
    }

    pub fn set_gate(&mut self, g: Gate) {
        if let Gate::Voice { auto, threshold_db } = g {
            // Le bruit de fond appris est gardé : seul le seuil change.
            self.vad.auto = auto;
            self.vad.threshold_db = threshold_db;
        }
        self.gate = g;
        // En détection de voix, la DTX allège les fins de mots maintenues ;
        // en appui-pour-parler, on émet tel quel ce que la personne veut dire.
        if let Some(e) = &mut self.enc {
            e.set_dtx(matches!(g, Gate::Voice { .. }));
        }
    }

    pub fn set_muted(&mut self, b: bool) {
        self.muted = b;
    }

    /// Périphérique rouvert : le traitement et la porte repartent de zéro.
    pub fn reset(&mut self) {
        self.reset_processing();
        self.vad.reset();
    }

    /// Référence d'écho rompue (son joué jeté en bloc) : seul le traitement
    /// repart de zéro, la porte garde son bruit de fond appris.
    pub fn reset_processing(&mut self) {
        if let Some(p) = &mut self.processor {
            p.reset();
        }
    }

    /// Débit voulu de l'encodeur, en bits par seconde ; relu à chaque rappel,
    /// il ne touche à libopus que s'il change (jamais d'encodeur recréé).
    pub fn set_bitrate(&mut self, bps: u32) {
        if let Some(e) = &mut self.enc {
            e.set_bitrate(bps);
        }
    }

    /// Débit réglé dans libopus (pour les essais).
    #[cfg(test)]
    pub fn bitrate_in_codec(&mut self) -> Option<i32> {
        self.enc.as_mut()?.bitrate_in_codec()
    }

    /// Niveau de la dernière trame capturée (après traitement, avant le gain
    /// automatique), en dBFS.
    pub fn input_level_db(&self) -> f32 {
        self.level_db
    }

    /// Niveau de la dernière trame capturée avant tout traitement, en dBFS.
    pub fn raw_level_db(&self) -> f32 {
        self.raw_db
    }

    /// Seuil de détection de voix en vigueur (réglé ou automatique).
    pub fn threshold_db(&self) -> f32 {
        self.vad.threshold()
    }

    /// Vrai si la dernière trame capturée a été émise.
    pub fn speaking_now(&self) -> bool {
        self.open
    }

    pub fn set_processor(&mut self, p: Option<Box<dyn crate::audio::Processor>>) {
        self.processor = p;
    }

    /// Pose ou retire la prise de l'enregistrement local.
    pub fn set_tap(&mut self, tap: Option<MicTap>) {
        self.tap = tap;
    }
}

/// Capture du son d'un partage : stéréo entrelacé à 48 kHz, directement vers
/// l'encodeur musique. Aucun étage de la voix (ni passe-haut, ni écho, ni
/// porte, ni fondu) : le son d'un film ou d'un jeu part tel quel, graves
/// compris.
pub struct ShareCapture {
    enc: Option<MusicEncoder>,
    buf: Vec<f32>,
    len: usize,
}

impl Default for ShareCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl ShareCapture {
    pub fn new() -> Self {
        Self { enc: MusicEncoder::new(), buf: vec![0.0; FRAME * 2], len: 0 }
    }

    /// Débit voulu, en bits par seconde (relu à chaque rappel ; sans effet s'il ne change pas).
    pub fn set_bitrate(&mut self, bps: u32) {
        if let Some(e) = &mut self.enc {
            e.set_bitrate(bps);
        }
    }

    /// Trames Opus prêtes à envoyer, à partir de stéréo entrelacé de longueur quelconque.
    pub fn push(&mut self, stereo: &[f32]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut rest = stereo;
        while !rest.is_empty() {
            let n = (self.buf.len() - self.len).min(rest.len());
            self.buf[self.len..self.len + n].copy_from_slice(&rest[..n]);
            self.len += n;
            rest = &rest[n..];
            if self.len == self.buf.len() {
                self.len = 0;
                let t = sante::chronometre();
                let f = self.enc.as_mut().and_then(|e| e.encode(&self.buf));
                sante::noter(Etage::Encodage, t);
                // libopus : un paquet de 2 octets ou moins est une trame DTX à ne pas envoyer.
                if let Some(f) = f.filter(|f| f.len() > 2) {
                    out.push(f);
                }
            }
        }
        out
    }

    /// Débit réglé dans libopus (pour les essais).
    #[cfg(test)]
    pub fn bitrate_in_codec(&mut self) -> Option<i32> {
        self.enc.as_mut()?.bitrate_in_codec()
    }
}

/// Moitié lecture : tampons de gigue, décodage, mixage.
pub struct Playback {
    deafened: bool,
    peers: HashMap<u64, Peer>,
    /// Personnes purgées, prêtes à être reprises (au plus [`MAX_SPARE`]).
    spare: Vec<Peer>,
    prefs: HashMap<u64, Prefs>,
    /// Personnes qui parlent en voix prioritaire : les autres voix sont baissées de [`PRIORITY_DUCK`].
    priority: Vec<u64>,
    mix: Vec<f32>,
    mix_pos: usize,
    scratch: Vec<f32>,
    /// Égaliseur des voix (plugin, lot E4) ; à plat, il ne traite rien.
    eq: crate::audio::dsp::eq::Eq3,
    /// Le limiteur unique de la sortie : il passe après les voix, les sons,
    /// le fichier joué et le volume de sortie (voir [`Playback::finish`]).
    limiter: Limiter,
    /// Volume de sortie, glissé sur 20 ms quand il change.
    out_gain: Ramp,
    far_end: Vec<f32>,
    tap: Option<PeerTap>,
    stats: PlayStats,
    /// Heure (µs depuis `voice::sync::epoch`) où sortira la première
    /// trame du prochain tirage, et position (paires stéréo) du début du
    /// mixage en cours dans ce tirage ; pour les horloges des directs.
    out_at_us: u64,
    block_at: usize,
}

impl Default for Playback {
    fn default() -> Self {
        Self::new()
    }
}

impl Playback {
    pub fn new() -> Self {
        Self {
            deafened: false,
            peers: HashMap::with_capacity(MAX_PEERS),
            spare: Vec::with_capacity(MAX_SPARE),
            prefs: HashMap::new(),
            priority: Vec::with_capacity(MAX_PRIORITY),
            mix: vec![0.0; FRAME * 2],
            mix_pos: FRAME * 2,
            scratch: vec![0.0; FRAME * 2],
            eq: crate::audio::dsp::eq::Eq3::new(),
            limiter: Limiter::default(),
            out_gain: Ramp::default(),
            far_end: vec![0.0; FRAME],
            tap: None,
            stats: PlayStats::default(),
            out_at_us: 0,
            block_at: 0,
        }
    }

    pub fn receive(&mut self, user_id: u64, seq: u16, timestamp: u32, opus: &[u8]) {
        self.receive_at(user_id, seq, timestamp, opus, Instant::now());
    }

    // Le numéro de séquence suffit à ordonner ; l'horodatage saute pendant les
    // pauses (aucune trame envoyée) sans que ce soit une perte.
    fn receive_at(&mut self, user_id: u64, seq: u16, timestamp: u32, opus: &[u8], now: Instant) {
        if !self.peers.contains_key(&user_id) {
            if self.peers.len() >= MAX_PEERS {
                return;
            }
            let Some(p) = self.spare.pop().and_then(Peer::renew).or_else(Peer::new) else { return };
            self.peers.insert(user_id, p);
        }
        let Some(peer) = self.peers.get_mut(&user_id) else { return };
        peer.jitter.insert_ts(seq, timestamp, opus);
        peer.idle = 0;
        // Trames de 3 octets ou moins : silence ou DTX, pas de la parole
        // (filtre préalable ; l'énergie du son décodé tranche ensuite).
        if opus.len() > SILENCE.len() {
            peer.last_voice = Some(now);
        }
    }

    /// Mixage de toutes les personnes, stéréo entrelacé, de longueur quelconque.
    /// Aucun limiteur ici : l'appelant ajoute ses sons, puis passe par
    /// [`finish`](Self::finish).
    pub fn pull_playback(&mut self, stereo: &mut [f32]) {
        let mut filled = 0;
        while filled < stereo.len() {
            if self.mix_pos == self.mix.len() {
                self.block_at = filled / 2;
                self.render_mix();
                self.mix_pos = 0;
            }
            let n = (self.mix.len() - self.mix_pos).min(stereo.len() - filled);
            stereo[filled..filled + n].copy_from_slice(&self.mix[self.mix_pos..self.mix_pos + n]);
            filled += n;
            self.mix_pos += n;
        }
    }

    fn render_mix(&mut self) {
        let start = sante::chronometre();
        let mut decoding = 0u64;
        let ducking = self.priority_active();
        self.mix.fill(0.0);
        for (id, peer) in self.peers.iter_mut() {
            let p = self.prefs.get(id).copied().unwrap_or_default();
            // Voix entendue, ou enregistrée : sinon le tampon avance (il reste
            // à l'heure) sans rien décoder.
            let heard = !self.deafened && !p.muted;
            if !heard && self.tap.is_none() {
                peer.skip(self.scratch.len());
                continue;
            }
            let t = sante::chronometre();
            let active = peer.render(&mut self.scratch);
            let cost = sante::cycles().saturating_sub(t);
            SANTE.etages.noter(Etage::Decodage, cost);
            decoding += cost;
            if !active {
                continue;
            }
            // Le son d'un direct regardé : l'heure où son premier paquet sort du périphérique.
            if let (Some((ts, at)), Some(clock)) = (peer.mark.take(), &peer.clock) {
                clock.played(ts, self.out_at_us + ((self.block_at + at) as u64 * 1_000_000 / u64::from(SAMPLE_RATE)));
            }
            if let Some(tap) = &mut self.tap {
                tap(Some(*id), &self.scratch);
            }
            if !heard {
                peer.gain.mute();
                continue;
            }
            // Une voix prioritaire est entendue : les autres sont baissées (la sienne reste telle quelle).
            let duck = if !ducking || self.priority.contains(id) { 1.0 } else { PRIORITY_DUCK };
            peer.gain.add(&mut self.mix, &self.scratch, p.volume * duck);
        }
        for peer in self.peers.values_mut() {
            peer.drain(&mut self.stats);
        }
        // Les personnes silencieuses passent au réservoir (au-delà : rendues au tas).
        for (_, p) in self.peers.extract_if(|_, p| p.idle >= PURGE_FRAMES) {
            if self.spare.len() < MAX_SPARE {
                self.spare.push(p);
            }
        }
        // Avant le limiteur : une bande poussée ne sature pas la sortie.
        self.eq.process(&mut self.mix);
        SANTE.etages.noter(Etage::Mixage, sante::cycles().saturating_sub(start).saturating_sub(decoding));
        if let Some(tap) = &mut self.tap {
            tap(None, &[]);
        }
    }

    /// Dernière étape de la sortie, sur ce que `pull_playback` a rendu et que
    /// l'appelant a complété (sons courts, fichier joué) : volume de sortie
    /// (glissé sur 20 ms), puis le limiteur unique, qui garde la crête sous 1
    /// sans couper la forme d'onde. `out` est alors ce qui part au périphérique.
    pub fn finish(&mut self, out: &mut [f32], volume: f32) {
        let t = sante::chronometre();
        self.out_gain.scale(out, volume);
        self.limiter.apply(out);
        sante::noter(Etage::Mixage, t);
    }

    /// Ce que la lecture a rencontré depuis le dernier appel.
    pub fn take_stats(&mut self) -> PlayStats {
        std::mem::take(&mut self.stats)
    }

    /// `user_id` est le son d'un direct regardé : son horloge est publiée à
    /// chaque mixage. Sans allocation quand l'horloge est déjà la bonne ; à
    /// appeler après `receive` (la personne existe).
    pub fn watch(&mut self, user_id: u64, clock: &Arc<Clock>) {
        if let Some(p) = self.peers.get_mut(&user_id)
            && !p.clock.as_ref().is_some_and(|c| Arc::ptr_eq(c, clock))
        {
            p.clock = Some(clock.clone());
        }
    }

    /// Heure (µs depuis `voice::sync::epoch`) où sortira le premier échantillon du prochain tirage.
    pub fn set_output_time(&mut self, us: u64) {
        self.out_at_us = us;
    }

    /// Garde dans la référence d'écho de l'`Engine` la fin du son joué (mono).
    fn track_far(&mut self, out: &[f32]) {
        let pairs = out.as_chunks::<2>().0;
        let n = pairs.len().min(FRAME);
        self.far_end.copy_within(n.., 0);
        let tail = FRAME - n;
        for (f, s) in self.far_end[tail..].iter_mut().zip(&pairs[pairs.len() - n..]) {
            *f = (s[0] + s[1]) * 0.5;
        }
    }

    /// Pose ou retire la prise de l'enregistrement local.
    pub fn set_tap(&mut self, tap: Option<PeerTap>) {
        self.tap = tap;
    }

    pub fn set_deafened(&mut self, b: bool) {
        self.deafened = b;
    }

    /// Égaliseur des voix : grave, médium, aigu, en dB (tout à 0 : aucun traitement).
    pub fn set_eq(&mut self, gains_db: [i8; 3]) {
        self.eq.set(gains_db);
    }

    pub fn set_user_volume(&mut self, user_id: u64, v: f32) {
        let v = if v.is_finite() { v.clamp(0.0, 2.0) } else { 1.0 };
        self.update_prefs(user_id, |p| p.volume = v);
    }

    pub fn set_user_muted(&mut self, user_id: u64, b: bool) {
        self.update_prefs(user_id, |p| p.muted = b);
    }

    /// Cette personne parle (ou ne parle plus) en voix prioritaire : tant qu'une
    /// l'est, les autres voix sont baissées. Une personne rendue muette pour moi
    /// ne baisse personne : on ne l'entend pas.
    pub fn set_user_priority(&mut self, user_id: u64, on: bool) {
        match (on, self.priority.iter().position(|u| *u == user_id)) {
            (true, None) if self.priority.len() < MAX_PRIORITY => self.priority.push(user_id),
            (false, Some(i)) => {
                self.priority.swap_remove(i);
            }
            _ => {}
        }
    }

    /// Personne ne parle plus en voix prioritaire (connexion reprise).
    pub fn clear_priority(&mut self) {
        self.priority.clear();
    }

    /// Une voix prioritaire est en cours (pour les essais et l'affichage).
    pub fn priority_active(&self) -> bool {
        self.priority.iter().any(|u| !self.prefs.get(u).is_some_and(|p| p.muted))
    }

    fn update_prefs(&mut self, user_id: u64, f: impl FnOnce(&mut Prefs)) {
        let mut p = self.prefs.get(&user_id).copied().unwrap_or_default();
        f(&mut p);
        if p.volume == 1.0 && !p.muted {
            self.prefs.remove(&user_id);
        } else if self.prefs.len() < MAX_PREFS || self.prefs.contains_key(&user_id) {
            self.prefs.insert(user_id, p);
        }
    }

    pub fn speaking_users(&self) -> Vec<u64> {
        self.speaking_users_at(Instant::now())
    }

    fn speaking_users_at(&self, now: Instant) -> Vec<u64> {
        let mut v: Vec<u64> = self
            .peers
            .iter()
            .filter(|(_, p)| p.speaking(now))
            .map(|(id, _)| *id)
            .collect();
        v.sort_unstable();
        v
    }
}

/// Les deux moitiés réunies, sur un seul fil.
#[derive(Default)]
pub struct Engine {
    cap: Capture,
    play: Playback,
}

impl Engine {
    pub fn new() -> Self {
        Self { cap: Capture::new(), play: Playback::new() }
    }

    /// Les deux moitiés, pour les fils de capture et de lecture.
    pub fn split(self) -> (Capture, Playback) {
        (self.cap, self.play)
    }

    /// Trames Opus prêtes à envoyer (après traitement et porte).
    pub fn push_capture(&mut self, mono: &[f32]) -> Vec<Vec<u8>> {
        let far = &self.play.far_end;
        self.cap.push_with(mono, |f| f.copy_from_slice(far))
    }

    pub fn receive(&mut self, user_id: u64, seq: u16, timestamp: u32, opus: &[u8]) {
        self.play.receive(user_id, seq, timestamp, opus);
    }

    pub fn watch(&mut self, user_id: u64, clock: &Arc<Clock>) {
        self.play.watch(user_id, clock);
    }

    pub fn set_output_time(&mut self, us: u64) {
        self.play.set_output_time(us);
    }

    #[cfg(test)]
    fn receive_at(&mut self, user_id: u64, seq: u16, timestamp: u32, opus: &[u8], now: Instant) {
        self.play.receive_at(user_id, seq, timestamp, opus, now);
    }

    /// Mixage de toutes les personnes, stéréo entrelacé, de longueur quelconque.
    pub fn pull_playback(&mut self, stereo: &mut [f32]) {
        self.play.pull_playback(stereo);
        self.play.finish(stereo, 1.0);
        self.play.track_far(stereo);
    }

    /// Ce que la lecture a rencontré depuis le dernier appel.
    pub fn take_stats(&mut self) -> PlayStats {
        self.play.take_stats()
    }

    pub fn set_gate(&mut self, g: Gate) {
        self.cap.set_gate(g);
    }

    pub fn set_muted(&mut self, b: bool) {
        self.cap.set_muted(b);
    }

    pub fn set_deafened(&mut self, b: bool) {
        self.play.set_deafened(b);
    }

    pub fn set_user_volume(&mut self, user_id: u64, v: f32) {
        self.play.set_user_volume(user_id, v);
    }

    pub fn set_user_muted(&mut self, user_id: u64, b: bool) {
        self.play.set_user_muted(user_id, b);
    }

    /// Niveau de la dernière trame capturée (après traitement), en dBFS.
    pub fn input_level_db(&self) -> f32 {
        self.cap.input_level_db()
    }

    /// Vrai si la dernière trame capturée a été émise.
    pub fn speaking_now(&self) -> bool {
        self.cap.speaking_now()
    }

    pub fn speaking_users(&self) -> Vec<u64> {
        self.play.speaking_users()
    }

    #[cfg(test)]
    fn speaking_users_at(&self, now: Instant) -> Vec<u64> {
        self.play.speaking_users_at(now)
    }

    pub fn set_processor(&mut self, p: Option<Box<dyn crate::audio::Processor>>) {
        self.cap.set_processor(p);
    }
}
