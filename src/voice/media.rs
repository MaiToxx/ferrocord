//! Les deux fils audio d'un appel : capture → volume d'entrée → traitement
//! → porte → Opus → connexion vocale ; trames reçues → gigue, mixage →
//! volume de sortie → lecture.
//!
//! Aucun verrou dans les rappels : le moteur est coupé en deux moitiés
//! (`audio::engine::{Capture, Playback}`), une par fil. Les réglages
//! arrivent par des atomiques ([`Shared`]), les trames reçues par une file
//! `std::sync::mpsc` (sans verrou côté lecteur), le son joué (référence de
//! l'annulation d'écho) par la file `audio::io::ring::Ring`.

use crate::audio::clip::Pcm;
use crate::audio::dsp::{DspSettings, VoiceChain};
use super::recorder::{RecMsg, RecTx};
use crate::audio::engine::{Capture, Gate, MicTap, PeerTap, Playback, ShareCapture, SilentMic, SilentMicChange, DEFAULT_BITRATE, SILENCE};
use crate::audio::io::{ring::Ring, AudioError, CaptureFn, PlaybackFn, Streams};
use crate::audio::Processor;
use crate::i18n::table::audio::{f as af, t as at};
use crate::net::voice::VoiceCtl;
use crate::state::audio_prefs::{AudioPrefs, InputMode};
use super::sante::{Compteurs, SANTE};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::mpsc as tmpsc;

const RATE_PER_MS: usize = 48;
/// Âge visé de la référence d'écho : une trame plus une période de lecture
/// (480). Le surplus est jeté à chaque trame, de sorte que l'âge ne dérive
/// plus avec les rappels en retard ni avec l'écart d'horloge.
const FAR_KEEP: usize = crate::audio::engine::FRAME + 480;
/// Volume d'entrée appliqué par morceaux de cette taille (tampon préalloué).
const CAP_CHUNK: usize = 4096;
const PLAY_CHUNK: usize = 2048;
/// Qui parle : relevé toutes les 100 ms de son joué.
const SPEAKING_EVERY: usize = 100 * RATE_PER_MS;

/// Périphériques ouverts ; tout s'arrête quand on les lâche.
pub trait AudioStreams: Send {
    /// Dernière erreur depuis l'ouverture (périphérique perdu…), une fois.
    fn take_error(&self) -> Option<AudioError>;
    /// Un sens en erreur s'est rétabli depuis le dernier appel (une fois) :
    /// le bandeau d'erreur doit s'effacer.
    fn take_recovered(&self) -> bool {
        false
    }
}

impl AudioStreams for Streams {
    fn take_error(&self) -> Option<AudioError> {
        Streams::take_error(self)
    }
    fn take_recovered(&self) -> bool {
        Streams::take_recovered(self)
    }
}

/// Attente avant de retenter une ouverture ratée : 2, 5, puis 10 s (plafond).
/// `attempt` : nombre d'échecs de suite, 1 pour le premier.
pub(super) fn retry_delay(attempt: u32) -> std::time::Duration {
    std::time::Duration::from_secs(match attempt {
        0 | 1 => 2,
        2 => 5,
        _ => 10,
    })
}

/// Qui ouvre les périphériques : Windows en vrai, un faux dans les tests.
pub trait AudioBackend: Send + Sync {
    fn open(&self, input: Option<&str>, output: Option<&str>, capture: CaptureFn, playback: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError>;
    /// Lecture seule (hors appel : direct regardé, sons courts).
    fn open_output(&self, output: Option<&str>, playback: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        self.open(None, output, Box::new(|_| {}), playback)
    }
    /// Capture seule (message vocal).
    fn open_input(&self, input: Option<&str>, capture: CaptureFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        self.open(input, None, capture, Box::new(|o: &mut [f32]| o.fill(0.0)))
    }
}

/// Les périphériques de Windows (`audio::io`).
pub struct Devices;

impl AudioBackend for Devices {
    fn open(&self, input: Option<&str>, output: Option<&str>, capture: CaptureFn, playback: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        crate::audio::io::open(input, output, capture, playback).map(|s| Box::new(s) as Box<dyn AudioStreams>)
    }
    fn open_output(&self, output: Option<&str>, playback: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        crate::audio::io::open_output(output, playback).map(|s| Box::new(s) as Box<dyn AudioStreams>)
    }
    fn open_input(&self, input: Option<&str>, capture: CaptureFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        crate::audio::io::open_input(input, capture).map(|s| Box::new(s) as Box<dyn AudioStreams>)
    }
}

/// Texte d'une erreur audio, dans la langue de l'interface.
pub(super) fn error_text(e: &AudioError) -> String {
    let lang = crate::i18n::language();
    match e {
        AudioError::NoDevice { input: true } => at::ERR_NO_INPUT.get(lang).to_string(),
        AudioError::NoDevice { input: false } => at::ERR_NO_OUTPUT.get(lang).to_string(),
        AudioError::DeviceLost { input: true, name } if name.is_empty() => at::ERR_INPUT_GONE.get(lang).to_string(),
        AudioError::DeviceLost { input: false, name } if name.is_empty() => at::ERR_OUTPUT_GONE.get(lang).to_string(),
        AudioError::DeviceLost { input: true, name } => af::lost_input(lang, name),
        AudioError::DeviceLost { input: false, name } => af::lost_output(lang, name),
        AudioError::Unsupported(m) => af::unsupported(lang, m),
        AudioError::Backend(m) if crate::audio::io::is_access_denied(m) => at::ERR_MIC_PRIVACY.get(lang).to_string(),
        AudioError::Backend(m) => crate::audio::io::backend_text(m, lang).map_or_else(|| af::audio_error(lang, m), str::to_string),
    }
}

/// Réglages lus par les fils audio à chaque rappel.
pub(super) struct Shared {
    input_gain: AtomicU32,
    output_gain: AtomicU32,
    muted: AtomicBool,
    deafened: AtomicBool,
    voice_mode: AtomicBool,
    auto: AtomicBool,
    threshold: AtomicU32,
    ptt: AtomicBool,
    /// Appui-pour-couper tenu : ferme la porte comme le muet, sans rien annoncer.
    ptm: AtomicBool,
    /// Le salon exige l'appui-pour-parler : la détection de la voix n'ouvre rien.
    force_ptt: AtomicBool,
    /// Réglage « Avertir quand le micro n'envoie aucun son ».
    warn_silent: AtomicBool,
    /// Son partagé d'un direct : les touches du micro (appui-pour-couper) ne le touchent pas.
    share: AtomicBool,
    /// La permission « Voix prioritaire » est là : la touche de voix prioritaire annonce le drapeau 4.
    priority_ok: AtomicBool,
    /// Débit voulu de l'encodeur (b/s).
    bitrate: AtomicU32,
    release_ms: AtomicU32,
    dsp: AtomicU16,
    /// Égaliseur des voix (`audio::dsp::eq::pack`).
    eq: AtomicU32,
    /// Enregistrement local (plugin, lot E4) : le fil d'écriture, et un
    /// compteur qui change quand il change. Les fils audio ne regardent le
    /// verrou que ce jour-là (et sans attendre) : hors enregistrement, une
    /// lecture d'atomique par rappel.
    rec: Mutex<Option<RecTx>>,
    rec_gen: AtomicU32,
}

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}

impl Shared {
    pub(super) fn new(s: &super::Settings, ptt: bool) -> Self {
        let sh = Shared {
            input_gain: AtomicU32::new(0),
            output_gain: AtomicU32::new(0),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            voice_mode: AtomicBool::new(true),
            auto: AtomicBool::new(true),
            threshold: AtomicU32::new(0),
            ptt: AtomicBool::new(ptt),
            ptm: AtomicBool::new(false),
            force_ptt: AtomicBool::new(false),
            warn_silent: AtomicBool::new(true),
            share: AtomicBool::new(false),
            priority_ok: AtomicBool::new(false),
            bitrate: AtomicU32::new(DEFAULT_BITRATE),
            release_ms: AtomicU32::new(0),
            dsp: AtomicU16::new(0),
            eq: AtomicU32::new(0),
            rec: Mutex::new(None),
            rec_gen: AtomicU32::new(0),
        };
        sh.set(s);
        sh
    }

    pub(super) fn set(&self, s: &super::Settings) {
        let p = &s.prefs;
        self.input_gain.store(p.input_gain().to_bits(), Relaxed);
        self.output_gain.store(p.output_gain().to_bits(), Relaxed);
        self.muted.store(s.muted, Relaxed);
        self.deafened.store(s.deafened, Relaxed);
        self.voice_mode.store(p.mode == InputMode::Voice, Relaxed);
        self.force_ptt.store(s.force_ptt, Relaxed);
        self.warn_silent.store(p.warn_silent_mic, Relaxed);
        self.share.store(s.share, Relaxed);
        self.priority_ok.store(s.priority_ok, Relaxed);
        self.bitrate.store(if s.bitrate == 0 { DEFAULT_BITRATE } else { s.bitrate }, Relaxed);
        self.auto.store(p.auto_threshold, Relaxed);
        self.threshold.store(f32::from(p.threshold_db).to_bits(), Relaxed);
        // Le son d'un partage n'est pas une voix : aucun étage (pas même le passe-haut).
        let dsp = if s.share { crate::audio::dsp::DspSettings::none() } else { p.dsp().with(s.extras) };
        // DeepFilterNet retarde la voix de 50 ms : la fin des phrases n'est pas coupée au relâchement.
        self.release_ms.store(u32::from(p.ptt_release_ms) + dsp.voice_delay_ms(), Relaxed);
        self.dsp.store(dsp.bits(), Relaxed);
        self.eq.store(crate::audio::dsp::eq::pack(s.extras.eq), Relaxed);
    }

    pub(super) fn set_ptm(&self, down: bool) {
        self.ptm.store(down, Relaxed);
    }

    pub(super) fn set_ptt(&self, down: bool) {
        self.ptt.store(down, Relaxed);
    }

    /// Branche (ou débranche) le fil d'écriture de l'enregistrement local.
    pub(super) fn set_rec(&self, tx: Option<RecTx>) {
        *self.rec.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = tx;
        self.rec_gen.fetch_add(1, Relaxed);
    }

    /// Sur un fil audio : le fil d'écriture, s'il a changé depuis `seen`.
    /// Verrou pris ailleurs à cet instant : on réessaie au rappel suivant.
    fn rec_changed(&self, seen: &mut u32) -> Option<Option<RecTx>> {
        let g = self.rec_gen.load(Relaxed);
        if g == *seen {
            return None;
        }
        let tx = self.rec.try_lock().ok()?.clone();
        *seen = g;
        Some(tx)
    }
}

/// Vers le fil de lecture.
pub(super) enum PlayMsg {
    Packet { user_id: u64, seq: u16, opus: Vec<u8> },
    /// Paquet du son d'un direct regardé : son horodatage RTP, et l'horloge
    /// que la lecture publie (heure de sortie du son, `voice::sync`).
    Synced { user_id: u64, seq: u16, ts: u32, opus: Vec<u8>, clock: Arc<super::sync::Clock> },
    Volume(u64, f32),
    Muted(u64, bool),
    /// Cette personne parle (ou ne parle plus) en voix prioritaire : les autres voix sont baissées.
    Priority(u64, bool),
    /// Plus aucune voix prioritaire (connexion reprise : les drapeaux seront redits).
    PriorityClear,
    /// Son court mixé à la sortie (phase 6) à partir de la trame `pos` ;
    /// `deafen` : coupé par la sourdine (sons du tableau).
    Clip { id: u64, pcm: Pcm, pos: usize, volume: f32, deafen: bool },
    StopClip(u64),
}

/// Paquets reçus que la file de lecture garde au plus (environ 20 s d'une
/// personne) : au-delà, la sortie est absente ou figée, et les paquets en
/// retard ne valent plus rien.
pub(super) const PACKET_QUEUE: usize = 1024;

/// Côté émetteur de la lecture : les paquets sur une file bornée (jetés et
/// comptés quand elle est pleine), les commandes (volume, muet, sons courts)
/// sur une file à part, rares et jamais perdues.
#[derive(Clone)]
pub(super) struct PlayTx {
    cmd: mpsc::Sender<PlayMsg>,
    pkt: mpsc::SyncSender<PlayMsg>,
}

/// Côté lecture : les commandes d'abord, puis les paquets.
pub(super) struct PlayRx {
    cmd: mpsc::Receiver<PlayMsg>,
    pkt: mpsc::Receiver<PlayMsg>,
}

/// Les deux files de la lecture.
pub(super) fn play_channel() -> (PlayTx, PlayRx) {
    let (cmd, cmd_rx) = mpsc::channel();
    let (pkt, pkt_rx) = mpsc::sync_channel(PACKET_QUEUE);
    (PlayTx { cmd, pkt }, PlayRx { cmd: cmd_rx, pkt: pkt_rx })
}

impl PlayTx {
    /// `Err` seulement si la lecture n'existe plus. Un paquet qui ne tient
    /// pas dans la file pleine est jeté et compté, sans attendre.
    pub(super) fn send(&self, m: PlayMsg) -> Result<(), mpsc::SendError<PlayMsg>> {
        match m {
            PlayMsg::Packet { .. } | PlayMsg::Synced { .. } => match self.pkt.try_send(m) {
                Ok(()) => Ok(()),
                Err(mpsc::TrySendError::Full(_)) => {
                    Compteurs::incr(&SANTE.paquets_lecture_jetes);
                    Ok(())
                }
                Err(mpsc::TrySendError::Disconnected(m)) => Err(mpsc::SendError(m)),
            },
            m => self.cmd.send(m),
        }
    }
}

impl PlayRx {
    pub(super) fn try_recv(&self) -> Result<PlayMsg, mpsc::TryRecvError> {
        match self.cmd.try_recv() {
            Err(mpsc::TryRecvError::Empty) => self.pkt.try_recv(),
            Err(mpsc::TryRecvError::Disconnected) => self.pkt.try_recv(),
            ok => ok,
        }
    }
}

/// Sons courts joués en même temps, au plus (le plus ancien cède sa place).
const MAX_CLIPS: usize = 16;

struct Playing {
    id: u64,
    pcm: Pcm,
    pos: usize,
    volume: f32,
    deafen: bool,
}

/// Ajoute les sons courts à `out` (stéréo entrelacé) ; ceux qui sont finis partent.
fn mix_clips(clips: &mut Vec<Playing>, out: &mut [f32], deafened: bool) {
    for c in clips.iter_mut() {
        let silent = c.deafen && deafened;
        for lr in out.as_chunks_mut::<2>().0 {
            if !silent {
                let [l, r] = c.pcm.stereo(c.pos);
                lr[0] += l * c.volume;
                lr[1] += r * c.volume;
            }
            c.pos += 1;
        }
    }
    clips.retain(|c| c.pos < c.pcm.frames());
}

/// Des fils audio vers la tâche de l'appel.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AudioUp {
    /// J'émets, ou plus.
    Me(bool),
    /// Qui parle parmi les autres (trié).
    Others(Vec<u64>),
    /// Le micro ouvert n'envoie aucun son (`true`), ou le son est revenu (`false`).
    MicSilent(bool),
}

/// La chaîne de traitement, réglée depuis l'interface sans verrou.
struct Tunable {
    chain: VoiceChain,
    shared: Arc<Shared>,
    bits: u16,
}

impl Processor for Tunable {
    fn process(&mut self, mono: &mut [f32], far_end: &[f32]) -> f32 {
        let b = self.shared.dsp.load(Relaxed);
        if b != self.bits {
            self.bits = b;
            self.chain.set_settings(DspSettings::from_bits(b));
        }
        // Le volume d'entrée passe après l'écho, dans la chaîne (voir `VoiceChain`).
        self.chain.set_input_gain(load(&self.shared.input_gain));
        self.chain.process(mono, far_end)
    }

    fn idle(&mut self, far_end: &[f32]) {
        self.chain.idle(far_end);
    }

    fn reset(&mut self) {
        Processor::reset(&mut self.chain);
    }
}

/// Surplus de son joué jeté d'un coup par la référence d'écho au-delà duquel
/// elle est jugée rompue (un arrêt du fil de lecture, un périphérique rouvert) :
/// 100 ms. Les rattrapages d'horloge courants jettent quelques échantillons.
const FAR_JUMP: usize = 4_800;

/// Le traitement du micro doit repartir de zéro : surplus jeté d'un coup par
/// la référence d'écho, `before` échantillons en attente avant la prise.
fn far_broke(before: usize, keep: usize, frame: usize) -> bool {
    before.saturating_sub(keep.max(frame)) > FAR_JUMP
}

/// Rappel de capture du son d'un partage : stéréo entrelacé à 48 kHz, sans
/// traitement de la voix, vers l'encodeur musique.
fn share_capture_fn(shared: Arc<Shared>, net: tmpsc::Sender<VoiceCtl>) -> CaptureFn {
    let mut eng = ShareCapture::new();
    Box::new(move |stereo: &[f32]| {
        eng.set_bitrate(shared.bitrate.load(Relaxed));
        for f in eng.push(stereo) {
            // File pleine (réseau en retard) : la trame est perdue plutôt que d'attendre.
            if net.try_send(VoiceCtl::Opus(f)).is_err() {
                Compteurs::incr(&SANTE.micro_perdues);
            }
        }
    })
}

/// La voix prioritaire est demandée : touche tenue, permission présente, et
/// jamais pour le son d'un partage.
fn priority_wanted(held: bool, allowed: bool, sharing: bool) -> bool {
    held && allowed && !sharing
}

/// Rappel de capture.
fn capture_fn(shared: Arc<Shared>, net: tmpsc::Sender<VoiceCtl>, up: tmpsc::UnboundedSender<AudioUp>, far: Arc<Ring>) -> CaptureFn {
    let mut eng = Capture::new();
    let bits = shared.dsp.load(Relaxed);
    eng.set_processor(Some(Box::new(Tunable { chain: VoiceChain::new(DspSettings::from_bits(bits)), shared: shared.clone(), bits })));
    let mut gate = Gate::default();
    eng.set_gate(gate);
    let mut muted = false;
    // Échantillons qui restent à émettre après le relâchement de l'appui.
    let mut release_left = 0usize;
    let mut spoke = false;
    // Voix prioritaire annoncée au serveur (drapeau 4) : un message par changement.
    let mut priority = false;
    let mut buf = vec![0.0f32; CAP_CHUNK];
    let mut rec_seen = 0u32;
    let mut last_call: Option<std::time::Instant> = None;
    let mut reopened = crate::audio::io::StreamWatch::new();
    let mut silent_mic = SilentMic::default();
    let s = shared;
    Box::new(move |mono: &[f32]| {
        let started = std::time::Instant::now();
        if let Some(t) = last_call.replace(started) {
            SANTE.ecart_rappel(started.saturating_duration_since(t));
        }
        // Capture ou lecture rouverte (autre casque) : l'écho appris ne vaut plus.
        if reopened.poll() {
            eng.reset();
        }
        if let Some(tx) = s.rec_changed(&mut rec_seen) {
            eng.set_tap(tx.map(|tx| {
                Box::new(move |pcm: &[f32]| {
                    let _ = tx.send(RecMsg::Mic(pcm.to_vec()));
                }) as MicTap
            }));
        }
        // Touche tenue dans la fenêtre, ou n'importe où (crochet clavier global).
        let (hook_down, hook_priority) = super::ptt_hook::poll();
        let down = s.ptt.load(Relaxed) || hook_down;
        // Voix prioritaire : la touche tenue, avec la permission (jamais pour le son d'un partage).
        let want_priority = priority_wanted(hook_priority, s.priority_ok.load(Relaxed), s.share.load(Relaxed));
        // File pleine : le changement est retenté au rappel suivant.
        if want_priority != priority && net.try_send(VoiceCtl::Priority(want_priority)).is_ok() {
            priority = want_priority;
        }
        if down {
            release_left = s.release_ms.load(Relaxed) as usize * RATE_PER_MS;
        }
        let want = if s.voice_mode.load(Relaxed) && !s.force_ptt.load(Relaxed) {
            Gate::Voice { auto: s.auto.load(Relaxed), threshold_db: load(&s.threshold) }
        } else {
            Gate::PushToTalk { pressed: down || release_left > 0 }
        };
        if want != gate {
            gate = want;
            eng.set_gate(gate);
        }
        // Appui-pour-couper tenu (fenêtre ou crochet global) : la porte se ferme comme au muet.
        // Seulement pour le micro de l'appel : le son partagé d'un direct part toujours.
        let m = s.muted.load(Relaxed) || (!s.share.load(Relaxed) && (s.ptm.load(Relaxed) || super::ptt_hook::mute_pressed()));
        if m != muted {
            muted = m;
            eng.set_muted(m);
        }
        eng.set_bitrate(s.bitrate.load(Relaxed));
        // Volume à zéro : la trame brute est nulle (micro traité comme coupé) ;
        // sinon le volume est appliqué par la chaîne, après l'écho.
        let silenced = load(&s.input_gain) == 0.0;
        for chunk in mono.chunks(CAP_CHUNK) {
            let b: &[f32] = if silenced {
                buf[..chunk.len()].fill(0.0);
                &buf[..chunk.len()]
            } else {
                chunk
            };
            let mut broke = false;
            let frames = eng.push_with(b, |f| {
                broke |= far_broke(far.len(), FAR_KEEP, f.len());
                far.pop_frame(FAR_KEEP, f);
            });
            if broke {
                eng.reset_processing();
            }
            for f in frames {
                // Les silences de fin partent avec l'arrêt de l'émission (connexion vocale).
                if f.as_slice() != SILENCE {
                    // File pleine (réseau en retard) : la trame est perdue plutôt que d'attendre.
                    if net.try_send(VoiceCtl::Opus(f)).is_err() {
                        Compteurs::incr(&SANTE.micro_perdues);
                    }
                }
            }
        }
        if !down {
            release_left = release_left.saturating_sub(mono.len());
        }
        // Micro ouvert qui n'envoie que du silence numérique : un avertissement, une fois.
        let listening = !muted && !silenced && !s.deafened.load(Relaxed) && s.warn_silent.load(Relaxed);
        if let Some(change) = silent_mic.update(eng.raw_level_db(), mono.len(), listening) {
            let _ = up.send(AudioUp::MicSilent(change == SilentMicChange::Silent));
        }
        let now = eng.speaking_now();
        if now != spoke {
            spoke = now;
            if !now {
                let _ = net.try_send(VoiceCtl::Speaking(false));
            }
            let _ = up.send(AudioUp::Me(now));
        }
        // Un rappel qui prend plus de la moitié de sa période laisse peu de marge au suivant.
        if started.elapsed().as_micros() * 2 > mono.len() as u128 * 1_000_000 / 48_000 {
            Compteurs::incr(&SANTE.rappels_capture_longs);
        }
    })
}

/// Rappel de lecture.
fn playback_fn(shared: Arc<Shared>, rx: PlayRx, up: tmpsc::UnboundedSender<AudioUp>, far: Option<Arc<Ring>>) -> PlaybackFn {
    let mut eng = Playback::new();
    let mut mono = vec![0.0f32; PLAY_CHUNK];
    let mut since = 0usize;
    let mut speaking: Vec<u64> = Vec::new();
    let mut clips: Vec<Playing> = Vec::with_capacity(MAX_CLIPS);
    let mut eq = 0u32;
    let mut rec_seen = 0u32;
    let mut far_plein = false;
    let mut last_call: Option<std::time::Instant> = None;
    // Un direct regardé est joué : le rappel donne l'heure de sortie du son (aucun surcoût sinon).
    let mut watching = false;
    let s = shared;
    Box::new(move |out: &mut [f32]| {
        let started = std::time::Instant::now();
        if let Some(t) = last_call.replace(started) {
            SANTE.ecart_rappel(started.saturating_duration_since(t));
        }
        if let Some(tx) = s.rec_changed(&mut rec_seen) {
            eng.set_tap(tx.map(|tx| {
                Box::new(move |who: Option<u64>, stereo: &[f32]| {
                    let _ = tx.send(match who {
                        Some(user) => RecMsg::Peer(user, stereo.as_chunks::<2>().0.iter().map(|s| (s[0] + s[1]) * 0.5).collect()),
                        None => RecMsg::Tick,
                    });
                }) as PeerTap
            }));
        }
        let e = s.eq.load(Relaxed);
        if e != eq {
            eq = e;
            eng.set_eq(crate::audio::dsp::eq::unpack(e));
        }
        while let Ok(m) = rx.try_recv() {
            match m {
                PlayMsg::Packet { user_id, seq, opus } => eng.receive(user_id, seq, 0, &opus),
                PlayMsg::Synced { user_id, seq, ts, opus, clock } => {
                    eng.receive(user_id, seq, ts, &opus);
                    eng.watch(user_id, &clock);
                    watching = true;
                }
                PlayMsg::Volume(u, v) => eng.set_user_volume(u, v),
                PlayMsg::Muted(u, b) => eng.set_user_muted(u, b),
                PlayMsg::Priority(u, b) => eng.set_user_priority(u, b),
                PlayMsg::PriorityClear => eng.clear_priority(),
                PlayMsg::Clip { id, pcm, pos, volume, deafen } => {
                    if clips.len() == MAX_CLIPS {
                        clips.remove(0);
                    }
                    clips.push(Playing { id, pcm, pos, volume, deafen });
                }
                PlayMsg::StopClip(id) => clips.retain(|c| c.id != id),
            }
        }
        let deafened = s.deafened.load(Relaxed);
        eng.set_deafened(deafened);
        if watching {
            // Le premier échantillon rendu sort du périphérique après sa latence annoncée.
            eng.set_output_time(super::sync::us_of(started) + u64::from(crate::audio::io::output_latency_us()));
        }
        // Voix, sons courts, fichier joué, puis le volume de sortie et le limiteur
        // unique : plus aucun écrêtage dur après lui.
        eng.pull_playback(out);
        mix_clips(&mut clips, out, deafened);
        super::player::mix(out);
        eng.finish(out, load(&s.output_gain));
        let st = eng.take_stats();
        Compteurs::ajoute(&SANTE.pertes_masquees, st.concealed);
        Compteurs::ajoute(&SANTE.gigue_reinitialisee, st.restarts);
        Compteurs::ajoute(&SANTE.rognages, st.trimmed);
        // La référence d'écho est le son réellement joué, en mono.
        // Sans lecteur (sortie seule), personne ne la vide : rien à copier ni à compter.
        if let Some(far) = &far {
            for chunk in out.chunks(2 * PLAY_CHUNK) {
                let frames = chunk.len() / 2;
                for (m, lr) in mono.iter_mut().zip(chunk.as_chunks::<2>().0) {
                    *m = (lr[0] + lr[1]) * 0.5;
                }
                // Un épisode (de « pas plein » à « plein »), pas chaque rappel.
                let plein = far.push(&mono[..frames]) < frames;
                if plein && !far_plein {
                    Compteurs::incr(&SANTE.debordements_lecture);
                }
                far_plein = plein;
            }
        }
        since += out.len() / 2;
        if since >= SPEAKING_EVERY {
            since = 0;
            let now = eng.speaking_users();
            if now != speaking {
                speaking = now.clone();
                let _ = up.send(AudioUp::Others(now));
            }
        }
    })
}

/// Périphériques ouverts pour un appel.
pub(super) struct Media {
    streams: Option<Box<dyn AudioStreams>>,
    play: PlayTx,
}

impl Media {
    /// Ouvre les périphériques choisis (peut prendre une seconde : hors de
    /// la boucle de l'appel). `users` : volumes et muets réglés par personne.
    pub(super) fn open(
        backend: &dyn AudioBackend,
        prefs: &AudioPrefs,
        shared: Arc<Shared>,
        net: tmpsc::Sender<VoiceCtl>,
        up: tmpsc::UnboundedSender<AudioUp>,
        users: &HashMap<u64, (f32, bool)>,
    ) -> (Media, Option<AudioError>) {
        let (tx, rx) = play_channel();
        for (u, (v, m)) in users {
            let _ = tx.send(PlayMsg::Volume(*u, *v));
            let _ = tx.send(PlayMsg::Muted(*u, *m));
        }
        let far = Arc::new(Ring::new(48_000));
        // Le son d'un partage arrive en stéréo et ne passe par aucun étage de la voix.
        let capture = if shared.share.load(Relaxed) { share_capture_fn(shared.clone(), net) } else { capture_fn(shared.clone(), net, up.clone(), far.clone()) };
        let playback = playback_fn(shared, rx, up, Some(far));
        let (input, output) = (prefs.input_device.clone(), prefs.output_device.clone());
        let (streams, err) = match backend.open(input.as_deref(), output.as_deref(), capture, playback) {
            // Un sens raté alors que l'autre tourne : son erreur est montrée tout de suite.
            Ok(s) => {
                let err = s.take_error();
                (Some(s), err)
            }
            Err(e) => (None, Some(e)),
        };
        (Media { streams, play: tx }, err)
    }

    /// Écoute seule pendant un appel (aucun droit de parler) : la sortie est
    /// ouverte, le micro ni choisi ni ouvert (l'indicateur de confidentialité de
    /// Windows reste éteint). « Qui parle » et les volumes par personne
    /// marchent comme en appel complet.
    pub(super) fn open_listen(backend: &dyn AudioBackend, prefs: &AudioPrefs, shared: Arc<Shared>, up: tmpsc::UnboundedSender<AudioUp>, users: &HashMap<u64, (f32, bool)>) -> (Media, Option<AudioError>) {
        let (tx, rx) = play_channel();
        for (u, (v, m)) in users {
            let _ = tx.send(PlayMsg::Volume(*u, *v));
            let _ = tx.send(PlayMsg::Muted(*u, *m));
        }
        let playback = playback_fn(shared, rx, up, None);
        let output = prefs.output_device.clone();
        let (streams, err) = match backend.open_output(output.as_deref(), playback) {
            Ok(s) => {
                let err = s.take_error();
                (Some(s), err)
            }
            Err(e) => (None, Some(e)),
        };
        (Media { streams, play: tx }, err)
    }

    /// Sortie seule, hors appel (son d'un direct regardé, sons courts) : le
    /// micro n'est pas ouvert. Peut prendre une seconde.
    pub(super) fn open_output(backend: &dyn AudioBackend, prefs: &AudioPrefs, shared: Arc<Shared>) -> (Media, Option<AudioError>) {
        let (tx, rx) = play_channel();
        // Personne n'écoute « qui parle » hors appel.
        let (up, _) = tmpsc::unbounded_channel();
        let playback = playback_fn(shared, rx, up, None);
        let output = prefs.output_device.clone();
        let (streams, err) = match backend.open_output(output.as_deref(), playback) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        };
        (Media { streams, play: tx }, err)
    }

    /// Aucun périphérique ouvert.
    pub(super) fn closed() -> Media {
        let (play, _) = play_channel();
        Media { streams: None, play }
    }

    pub(super) fn send(&self, m: PlayMsg) {
        let _ = self.play.send(m);
    }

    /// File du fil de lecture (le son des directs regardés y passe aussi).
    pub(super) fn player(&self) -> PlayTx {
        self.play.clone()
    }

    pub(super) fn take_error(&self) -> Option<AudioError> {
        self.streams.as_ref()?.take_error()
    }

    pub(super) fn take_recovered(&self) -> bool {
        self.streams.as_ref().is_some_and(|s| s.take_recovered())
    }

    pub(super) fn is_open(&self) -> bool {
        self.streams.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::engine::{Engine, FRAME};
    use crate::voice::Settings;

    /// Voix prioritaire : touche tenue ET permission ET pas de partage.
    #[test]
    fn priority_is_wanted_only_when_held_allowed_and_not_sharing() {
        assert!(priority_wanted(true, true, false));
        assert!(!priority_wanted(false, true, false), "touche relâchée");
        assert!(!priority_wanted(true, false, false), "sans la permission");
        assert!(!priority_wanted(true, true, true), "jamais sur un partage");
    }

    /// La référence d'écho n'est dite rompue que par un gros surplus jeté d'un coup.
    #[test]
    fn the_echo_reference_breaks_only_on_a_big_discard() {
        assert!(!far_broke(FAR_KEEP, FAR_KEEP, 960), "pile l'âge visé");
        assert!(!far_broke(FAR_KEEP + 480, FAR_KEEP, 960), "un rattrapage d'horloge");
        assert!(!far_broke(100, FAR_KEEP, 960), "référence qui manque");
        assert!(far_broke(FAR_KEEP + 5_000, FAR_KEEP, 960), "lecture figée puis reprise");
    }

    #[test]
    fn open_retries_are_spaced_2_5_10() {
        let secs: Vec<u64> = (0..6).map(|n| retry_delay(n).as_secs()).collect();
        assert_eq!(secs, [2, 2, 5, 10, 10, 10]);
    }

    #[test]
    fn a_lost_device_without_a_name_gets_a_text_without_any_identifier() {
        for input in [true, false] {
            let text = error_text(&AudioError::DeviceLost { input, name: String::new() });
            assert!(!text.is_empty() && !text.contains('{') && !text.contains("()"), "{text}");
        }
        assert!(error_text(&AudioError::DeviceLost { input: true, name: "Micro X".into() }).contains("Micro X"));
    }

    /// Faux flux qui a une erreur, puis un rétablissement.
    struct Flaky(std::sync::atomic::AtomicU8);

    impl AudioStreams for Flaky {
        fn take_error(&self) -> Option<AudioError> {
            (self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0).then_some(AudioError::NoDevice { input: true })
        }
        fn take_recovered(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::SeqCst) >= 2
        }
    }

    /// Sens raté à l'ouverture, l'autre tourne : l'erreur est rendue tout de suite.
    struct Partial;

    impl AudioBackend for Partial {
        fn open(&self, _: Option<&str>, _: Option<&str>, _: CaptureFn, _: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError> {
            Ok(Box::new(Flaky(Default::default())))
        }
    }

    #[test]
    fn partial_open_shows_its_error_at_once_and_recovery_is_reported() {
        let settings = settings(|_| {});
        let shared = Arc::new(Shared::new(&settings, false));
        let (net, _net_rx) = tmpsc::channel(8);
        let (up, _up_rx) = tmpsc::unbounded_channel();
        let (m, err) = Media::open(&Partial, &settings.prefs, shared, net, up, &HashMap::new());
        assert!(m.is_open(), "la lecture tourne");
        assert_eq!(err, Some(AudioError::NoDevice { input: true }));
        assert!(!m.take_recovered());
        assert_eq!(m.take_error(), None);
        assert!(m.take_recovered(), "rétabli : le bandeau doit s'effacer");
    }

    fn sine(n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| amp * (i as f32 * 0.05).sin()).collect()
    }

    fn settings(f: impl FnOnce(&mut AudioPrefs)) -> Settings {
        let mut prefs = AudioPrefs { noise_suppression: false, echo_cancellation: false, auto_gain: false, auto_threshold: false, threshold_db: -40, ..Default::default() };
        f(&mut prefs);
        Settings { prefs, ..Default::default() }
    }

    struct Rig {
        shared: Arc<Shared>,
        cap: CaptureFn,
        net: tmpsc::Receiver<VoiceCtl>,
        up: tmpsc::UnboundedReceiver<AudioUp>,
    }

    fn rig(s: &Settings) -> Rig {
        let shared = Arc::new(Shared::new(s, false));
        let (ntx, net) = tmpsc::channel(512);
        let (utx, up) = tmpsc::unbounded_channel();
        let cap = capture_fn(shared.clone(), ntx, utx, Arc::new(Ring::new(48_000)));
        Rig { shared, cap, net, up }
    }

    fn drain(r: &mut Rig) -> Vec<VoiceCtl> {
        let mut v = Vec::new();
        while let Ok(c) = r.net.try_recv() {
            v.push(c);
        }
        v
    }

    #[test]
    fn capture_sends_opus_then_stop_without_silences() {
        let mut r = rig(&settings(|_| {}));
        (r.cap)(&sine(FRAME * 10, 0.5));
        let sent = drain(&mut r);
        assert_eq!(sent.len(), 10);
        assert!(sent.iter().all(|c| matches!(c, VoiceCtl::Opus(f) if f.len() > 3)));
        assert_eq!(r.up.try_recv().ok(), Some(AudioUp::Me(true)));
        // Silence au-delà du maintien : fin de l'émission, sans trames de silence ici.
        (r.cap)(&vec![0.0; FRAME * 30]);
        let sent = drain(&mut r);
        assert_eq!(sent.last(), Some(&VoiceCtl::Speaking(false)));
        assert!(sent.iter().all(|c| !matches!(c, VoiceCtl::Opus(f) if f.as_slice() == SILENCE)));
        assert_eq!(r.up.try_recv().ok(), Some(AudioUp::Me(false)));
    }

    #[test]
    fn muted_and_input_volume() {
        let mut r = rig(&settings(|_| {}));
        r.shared.set(&Settings { muted: true, ..settings(|_| {}) });
        (r.cap)(&sine(FRAME * 5, 0.5));
        assert!(drain(&mut r).is_empty());
        // Volume d'entrée à 0 : la voix ne passe plus la porte.
        let mut r = rig(&settings(|p| p.input_volume = 0));
        (r.cap)(&sine(FRAME * 5, 0.5));
        assert!(drain(&mut r).is_empty());
    }

    #[test]
    fn push_to_talk_with_release_delay() {
        let s = settings(|p| {
            p.mode = InputMode::PushToTalk;
            p.ptt_release_ms = 100;
        });
        let mut r = rig(&s);
        let quiet = vec![0.0f32; FRAME];
        (r.cap)(&quiet);
        assert!(drain(&mut r).is_empty(), "touche relâchée : rien");
        r.shared.set_ptt(true);
        (r.cap)(&sine(FRAME * 2, 0.5));
        assert_eq!(drain(&mut r).len(), 2);
        r.shared.set_ptt(false);
        // 100 ms de délai : encore 5 trames (par rappels de 10 ms), puis l'arrêt.
        let mut opus = 0;
        let mut stopped = false;
        for _ in 0..20 {
            (r.cap)(&sine(FRAME / 2, 0.5));
            for c in drain(&mut r) {
                match c {
                    VoiceCtl::Opus(_) => opus += 1,
                    VoiceCtl::Speaking(false) => stopped = true,
                    _ => {}
                }
            }
        }
        assert!((4..=6).contains(&opus), "{opus}");
        assert!(stopped);
    }

    /// DeepFilterNet retarde la voix de 50 ms : le relâchement de l'appui-pour-parler dure d'autant de plus.
    #[test]
    fn the_dfn_delay_extends_the_push_to_talk_release() {
        let release = |dfn: u8, noise: bool| {
            let mut s = settings(|p| {
                p.ptt_release_ms = 100;
                p.noise_suppression = noise;
            });
            s.extras.dfn = dfn;
            Shared::new(&s, false).release_ms.load(Relaxed)
        };
        assert_eq!(release(0, true), 100);
        assert_eq!(release(3, true), 150);
        assert_eq!(release(3, false), 100, "étage coupé : pas de retard");
    }

    /// Salon sans détection de la voix : même en mode « voix », la porte exige la touche.
    #[test]
    fn a_room_without_vad_forces_the_push_to_talk_gate() {
        let base = settings(|p| p.ptt_release_ms = 100);
        assert_eq!(base.prefs.mode, InputMode::Voice);
        let s = Settings { force_ptt: true, ..base };
        let mut r = rig(&s);
        (r.cap)(&sine(FRAME * 5, 0.5));
        assert!(drain(&mut r).is_empty(), "touche relâchée : rien n'est émis malgré la voix");
        r.shared.set_ptt(true);
        (r.cap)(&sine(FRAME * 2, 0.5));
        assert_eq!(drain(&mut r).iter().filter(|c| matches!(c, VoiceCtl::Opus(_))).count(), 2, "touche tenue : émis");
        r.shared.set_ptt(false);
        // Délai de relâchement respecté : encore quelques trames, puis l'arrêt.
        let mut opus = 0;
        let mut stopped = false;
        for _ in 0..20 {
            (r.cap)(&sine(FRAME / 2, 0.5));
            for c in drain(&mut r) {
                match c {
                    VoiceCtl::Opus(_) => opus += 1,
                    VoiceCtl::Speaking(false) => stopped = true,
                    _ => {}
                }
            }
        }
        assert!((4..=6).contains(&opus), "{opus}");
        assert!(stopped);
        // Le salon redevient permissif : la détection de la voix reprend.
        r.shared.set(&Settings { force_ptt: false, ..settings(|p| p.ptt_release_ms = 100) });
        (r.cap)(&sine(FRAME * 5, 0.5));
        assert!(!drain(&mut r).is_empty());
    }

    /// Appui-pour-couper : tenu, aucune trame en détection de la voix ; relâché,
    /// l'émission reprend ; rien d'autre que des trames et la fin d'émission ne part.
    #[test]
    fn push_to_mute_closes_the_gate_while_held() {
        let mut r = rig(&settings(|_| {}));
        (r.cap)(&sine(FRAME * 3, 0.5));
        assert_eq!(drain(&mut r).iter().filter(|c| matches!(c, VoiceCtl::Opus(_))).count(), 3);
        r.shared.set_ptm(true);
        (r.cap)(&sine(FRAME * 30, 0.5));
        let held = drain(&mut r);
        assert!(held.iter().all(|c| !matches!(c, VoiceCtl::Opus(_))), "aucune trame tant que la touche est tenue");
        assert!(held.iter().all(|c| matches!(c, VoiceCtl::Speaking(false))), "ni op 4 ni autre message : {held:?}");
        r.shared.set_ptm(false);
        (r.cap)(&sine(FRAME * 3, 0.5));
        assert!(drain(&mut r).iter().any(|c| matches!(c, VoiceCtl::Opus(_))), "relâchée : émission reprise");
    }

    /// Son partagé d'un direct : l'appui-pour-couper tenu ne coupe rien.
    #[test]
    fn push_to_mute_does_not_touch_the_shared_sound() {
        let mut r = rig(&Settings { share: true, ..settings(|p| p.mode = InputMode::PushToTalk) });
        r.shared.set_ptt(true);
        r.shared.set_ptm(true);
        (r.cap)(&sine(FRAME * 5, 0.5));
        assert_eq!(drain(&mut r).iter().filter(|c| matches!(c, VoiceCtl::Opus(_))).count(), 5, "les trames partent malgré la touche");
    }

    /// Le débit change entre deux trames sans recréer l'encodeur : à 8 kb/s les
    /// paquets sont bien plus petits qu'à 128 kb/s, sur le même bruit.
    #[test]
    fn the_rooms_bitrate_changes_the_packet_size_in_the_same_call() {
        fn noise(n: usize, seed: &mut u32) -> Vec<f32> {
            (0..n)
                .map(|_| {
                    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((*seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.8
                })
                .collect()
        }
        fn mean_len(r: &mut Rig, seed: &mut u32) -> f32 {
            (r.cap)(&noise(FRAME * 60, seed));
            let sizes: Vec<usize> = drain(r).into_iter().filter_map(|c| if let VoiceCtl::Opus(f) = c { Some(f.len()) } else { None }).collect();
            assert!(sizes.len() > 50, "{}", sizes.len());
            // Les premières trames suivent encore l'ancien débit.
            sizes[10..].iter().sum::<usize>() as f32 / (sizes.len() - 10) as f32
        }
        let mut seed = 7;
        let mut r = rig(&Settings { bitrate: 8_000, ..settings(|_| {}) });
        let low = mean_len(&mut r, &mut seed);
        r.shared.set(&Settings { bitrate: 128_000, ..settings(|_| {}) });
        let high = mean_len(&mut r, &mut seed);
        assert!(high > low * 3.0, "8 kb/s : {low} o par trame, 128 kb/s : {high} o");
        assert!(low < 40.0, "{low}");
    }

    /// Sans débit annoncé (0), l'encodeur garde les 64 kb/s d'avant.
    #[test]
    fn an_unknown_bitrate_means_the_default() {
        let sh = Shared::new(&settings(|_| {}), false);
        assert_eq!(sh.bitrate.load(Relaxed), DEFAULT_BITRATE);
        sh.set(&Settings { bitrate: 96_000, ..settings(|_| {}) });
        assert_eq!(sh.bitrate.load(Relaxed), 96_000);
    }

    /// Le son d'un partage n'a aucun étage de la voix, passe-haut compris, même
    /// avec des réglages de micro qui les demandent tous.
    #[test]
    fn the_share_sound_has_no_voice_stage_at_all() {
        let voice = Settings { prefs: AudioPrefs { noise_suppression: true, echo_cancellation: true, auto_gain: true, ..Default::default() }, ..Default::default() };
        assert_ne!(Shared::new(&voice, false).dsp.load(Relaxed) & 1, 0, "la voix garde son passe-haut");
        let share = Settings { share: true, ..voice };
        assert_eq!(Shared::new(&share, true).dsp.load(Relaxed), 0);
    }

    /// Du stéréo entrelacé entre, des paquets Opus stéréo (musique) sortent vers
    /// la connexion, sans porte.
    #[test]
    fn the_share_capture_sends_stereo_music_packets() {
        let s = Settings { share: true, bitrate: crate::audio::engine::SHARE_BITRATE, ..Default::default() };
        let shared = Arc::new(Shared::new(&s, true));
        let (ntx, mut net) = tmpsc::channel(512);
        let mut cap = share_capture_fn(shared, ntx);
        let stereo: Vec<f32> = (0..FRAME * 10).flat_map(|i| [0.4 * (i as f32 * 0.05).sin(), 0.0]).collect();
        cap(&stereo);
        let mut sent = Vec::new();
        while let Ok(VoiceCtl::Opus(f)) = net.try_recv() {
            sent.push(f);
        }
        assert_eq!(sent.len(), 10);
        assert!(sent.iter().all(|f| f[0] & 0x04 != 0 && f[0] >> 3 >= 16), "paquets stéréo en mode CELT");
    }

    /// La file des paquets est bornée : sortie absente, 10 000 paquets envoyés,
    /// seuls 1 024 restent et les autres sont comptés ; volume, muet et sons
    /// courts passent malgré la file pleine.
    #[test]
    fn the_packet_queue_is_bounded_and_commands_always_pass() {
        let (tx, rx) = play_channel();
        let before = SANTE.paquets_lecture_jetes.load(Relaxed);
        for seq in 0..10_000u32 {
            tx.send(PlayMsg::Packet { user_id: 1, seq: seq as u16, opus: vec![0u8; 80] }).expect("la lecture existe");
        }
        let dropped = SANTE.paquets_lecture_jetes.load(Relaxed) - before;
        assert!(dropped >= 10_000 - PACKET_QUEUE as u32, "{dropped} paquets jetés comptés");
        tx.send(PlayMsg::Volume(1, 0.5)).expect("volume");
        tx.send(PlayMsg::Muted(1, true)).expect("muet");
        tx.send(PlayMsg::StopClip(3)).expect("arrêt");
        let (mut packets, mut commands) = (0, 0);
        while let Ok(m) = rx.try_recv() {
            match m {
                PlayMsg::Packet { .. } => packets += 1,
                PlayMsg::Volume(..) | PlayMsg::Muted(..) | PlayMsg::StopClip(_) => {
                    commands += 1;
                    assert_eq!(packets, 0, "les commandes passent avant les paquets");
                }
                _ => unreachable!(),
            }
        }
        assert_eq!((packets, commands), (PACKET_QUEUE, 3));
        // La lecture partie, l'envoi le dit.
        drop(rx);
        assert!(tx.send(PlayMsg::Volume(1, 1.0)).is_err());
        assert!(tx.send(PlayMsg::Packet { user_id: 1, seq: 0, opus: vec![] }).is_err());
    }

    #[test]
    fn clips_are_mixed_with_their_volume_and_the_output_volume() {
        let s = settings(|p| p.output_volume = 50);
        let shared = Arc::new(Shared::new(&s, false));
        let (tx, rx) = play_channel();
        let (utx, _up) = tmpsc::unbounded_channel();
        let mut play = playback_fn(shared.clone(), rx, utx, Some(Arc::new(Ring::new(48_000))));
        let pcm = Pcm { channels: 1, data: vec![16384i16; 1500].into() };
        let _ = tx.send(PlayMsg::Clip { id: 1, pcm: pcm.clone(), pos: 500, volume: 0.5, deafen: true });
        let mut out = vec![0.0f32; FRAME * 2];
        play(&mut out);
        // 0,5 (son) × 0,5 (volume du son) × 0,5 (volume de sortie), sur 1 000 trames restantes.
        assert!((out[0] - 0.125).abs() < 1e-3 && (out[1] - 0.125).abs() < 1e-3, "{}", out[0]);
        play(&mut out);
        assert!((out[2 * 39] - 0.125).abs() < 1e-3 && out[2 * 40] == 0.0, "fin du son");
        // Sourdine : un son du tableau se tait, un message vocal non.
        shared.set(&Settings { deafened: true, ..s });
        let _ = tx.send(PlayMsg::Clip { id: 2, pcm: pcm.clone(), pos: 0, volume: 1.0, deafen: true });
        let _ = tx.send(PlayMsg::Clip { id: 3, pcm, pos: 0, volume: 1.0, deafen: false });
        play(&mut out);
        assert!((out[0] - 0.25).abs() < 1e-3, "{}", out[0]);
        let _ = tx.send(PlayMsg::StopClip(3));
        play(&mut out);
        assert!(out.iter().all(|x| *x == 0.0));
    }

    /// Sans lecteur de la référence d'écho (sortie seule), le compteur de
    /// débordements ne bouge pas, même après des centaines de rappels.
    #[test]
    fn playback_without_echo_reader_counts_no_overflow() {
        let s = settings(|_| {});
        let shared = Arc::new(Shared::new(&s, false));
        let (_tx, rx) = play_channel();
        let (utx, _up) = tmpsc::unbounded_channel();
        let mut play = playback_fn(shared, rx, utx, None);
        let avant = SANTE.debordements_lecture.load(Relaxed);
        let mut out = vec![0.0f32; FRAME * 2];
        for _ in 0..100 {
            play(&mut out);
        }
        assert_eq!(SANTE.debordements_lecture.load(Relaxed), avant);
    }

    /// Un son court plein échelle à volume de sortie 200 % : le limiteur unique
    /// le garde sous 1 (plus d'écrêtage dur après lui), et la référence
    /// d'écho reçoit ce qui est vraiment joué.
    #[test]
    fn a_full_scale_clip_at_double_output_volume_is_limited_not_clipped() {
        let s = settings(|p| p.output_volume = 200);
        let shared = Arc::new(Shared::new(&s, false));
        let (tx, rx) = play_channel();
        let (utx, _up) = tmpsc::unbounded_channel();
        let far = Arc::new(Ring::new(48_000));
        let mut play = playback_fn(shared, rx, utx, Some(far.clone()));
        let wave: Vec<i16> = (0..FRAME * 20).map(|i| (30_000.0 * (i as f32 * 0.09).sin()) as i16).collect();
        let _ = tx.send(PlayMsg::Clip { id: 1, pcm: Pcm { channels: 1, data: wave.into() }, pos: 0, volume: 1.0, deafen: false });
        let mut all = Vec::new();
        let mut out = vec![0.0f32; FRAME * 2];
        for _ in 0..20 {
            play(&mut out);
            all.extend_from_slice(&out);
        }
        let top = all.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(top < 1.0 && top > 0.5, "crête {top}");
        let flat = all.windows(3).filter(|w| w.iter().all(|x| x.abs() >= top - 1e-6)).count();
        assert_eq!(flat, 0, "crête plate sur {flat} échantillons");
        let mut heard = vec![0.0f32; 2 * FRAME];
        assert!(far.pop(&mut heard) > 0 && heard.iter().all(|x| x.abs() < 1.0), "la référence d'écho est le son limité");
    }

    /// Enregistrement local, de bout en bout sans périphérique : les deux
    /// rappels audio alimentent le fil d'écriture, et le fichier se relit.
    /// Sans enregistrement, aucune prise n'est posée ; après l'arrêt, plus
    /// rien ne part.
    #[test]
    fn recording_taps_both_audio_threads_and_the_file_reads_back() {
        use crate::state::call_rec::CallRecUp;
        let s = settings(|p| p.mode = InputMode::PushToTalk);
        let shared = Arc::new(Shared::new(&s, true));
        let (ntx, _net) = tmpsc::channel(512);
        let (utx, _up) = tmpsc::unbounded_channel();
        let far = Arc::new(Ring::new(48_000));
        let mut cap = capture_fn(shared.clone(), ntx, utx.clone(), far.clone());
        let (ptx, prx) = play_channel();
        let mut play = playback_fn(shared.clone(), prx, utx, Some(far));
        let mut enc = Engine::new();
        enc.set_gate(Gate::PushToTalk { pressed: true });
        let pk: Vec<Vec<u8>> = enc.push_capture(&sine(FRAME * 100, 0.3));
        let mut out = vec![0.0f32; FRAME * 2];
        let mut seq = 0u16;
        let mut second = |cap: &mut CaptureFn, play: &mut PlaybackFn| {
            for p in pk.iter().take(50) {
                cap(&sine(FRAME, 0.2));
                let _ = ptx.send(PlayMsg::Packet { user_id: 9, seq, opus: p.clone() });
                seq = seq.wrapping_add(1);
                play(&mut out);
            }
        };

        // Avant : rien n'est posé, rien ne part.
        second(&mut cap, &mut play);
        let dir = std::env::temp_dir().join(format!("ferrocord-test-enr-appel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (rtx, rrx) = mpsc::channel();
        let cfg = crate::voice::recorder::Config { dir: dir.clone(), base: "appel".into(), tracks: true, me: 1, names: vec![(9, "Neuf".into())], me_label: "moi".into(), stream_label: "direct".into() };
        shared.set_rec(Some(rtx.clone()));
        second(&mut cap, &mut play);
        shared.set_rec(None);
        let _ = rtx.send(RecMsg::Stop);
        // Après l'arrêt : les rappels retirent leur prise et n'envoient plus rien.
        second(&mut cap, &mut play);
        drop(rtx);
        let queued: Vec<RecMsg> = rrx.try_iter().collect();
        let stop = queued.iter().position(|m| matches!(m, RecMsg::Stop)).unwrap();
        assert_eq!(stop, queued.len() - 1, "rien après l'arrêt");
        assert_eq!(queued.iter().filter(|m| matches!(m, RecMsg::Tick)).count(), 50);
        assert_eq!(queued.iter().filter(|m| matches!(m, RecMsg::Mic(_))).count(), 50);

        let (tx, rx) = mpsc::channel();
        for m in queued {
            let _ = tx.send(m);
        }
        let mut up = None;
        crate::voice::recorder::run(cfg, rx, |u| up = Some(u));
        let Some(CallRecUp::Done { file, files, ms }) = up else { panic!("{up:?}") };
        assert_eq!((files, ms), (3, 1000));
        for path in [file, dir.join("appel - Neuf.ogg"), dir.join("appel - moi.ogg")] {
            let pcm = crate::audio::clip::decode(std::fs::read(&path).unwrap()).unwrap();
            let x: Vec<f32> = pcm.data.iter().map(|v| f32::from(*v) / 32768.0).collect();
            let rms = (x[14_400..43_200].iter().map(|v| v * v).sum::<f32>() / 28_800.0).sqrt();
            assert!(pcm.duration_ms().abs_diff(1000) <= 20 && rms > 0.05, "{} : {} ms, niveau {rms}", path.display(), pcm.duration_ms());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Égaliseur : à plat (plugin coupé), le son joué est le même au bit près ;
    /// réglé, il change, et suit un changement fait pendant l'appel.
    #[test]
    fn equalizer_follows_the_shared_setting() {
        let mut enc = Engine::new();
        enc.set_gate(Gate::PushToTalk { pressed: true });
        // Un sinus grave (99 Hz), dans la bande du plateau des graves.
        let low: Vec<f32> = (0..FRAME * 30).map(|i| 0.25 * (i as f32 * 0.013).sin()).collect();
        let pk: Vec<Vec<u8>> = enc.push_capture(&low);
        let run = |first: [i8; 3], then: [i8; 3]| {
            let s = Settings { extras: crate::audio::dsp::Extras { eq: first, ..Default::default() }, ..settings(|_| {}) };
            let shared = Arc::new(Shared::new(&s, false));
            let (tx, rx) = play_channel();
            let (utx, _up) = tmpsc::unbounded_channel();
            let mut play = playback_fn(shared.clone(), rx, utx, Some(Arc::new(Ring::new(48_000))));
            let mut all = Vec::new();
            let mut out = vec![0.0f32; FRAME * 2];
            for (i, p) in pk.iter().enumerate() {
                if i == 15 {
                    shared.set(&Settings { extras: crate::audio::dsp::Extras { eq: then, ..Default::default() }, ..s.clone() });
                }
                let _ = tx.send(PlayMsg::Packet { user_id: 9, seq: i as u16, opus: p.clone() });
                play(&mut out);
                all.extend_from_slice(&out);
            }
            all
        };
        let flat = run([0; 3], [0; 3]);
        let half = FRAME * 2 * 15;
        let late = run([0; 3], [9, 0, 0]);
        assert_eq!(flat[..half], late[..half], "avant le réglage : rien ne change");
        assert_ne!(flat[half..], late[half..], "réglé pendant l'appel");
        let boosted = run([9, 0, 0], [9, 0, 0]);
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let gain = rms(&boosted[half..]) / rms(&flat[half..]);
        // +9 dB de graves : environ 2,8 fois plus fort.
        assert!(gain > 2.0 && gain < 3.2, "gain {gain}");
        assert!(boosted.iter().all(|v| v.abs() < 1.0));
    }

    #[test]
    fn playback_mixes_with_output_volume_deafen_and_reports_speakers() {
        let s = settings(|p| p.output_volume = 50);
        let shared = Arc::new(Shared::new(&s, false));
        let (tx, rx) = play_channel();
        let (utx, mut up) = tmpsc::unbounded_channel();
        let far = Arc::new(Ring::new(48_000));
        let mut play = playback_fn(shared.clone(), rx, utx, Some(far.clone()));
        let mut enc = Engine::new();
        enc.set_gate(Gate::PushToTalk { pressed: true });
        let pk: Vec<Vec<u8>> = enc.push_capture(&sine(FRAME * 20, 0.5));
        let mut out = vec![0.0f32; FRAME * 2];
        let mut peak = 0.0f32;
        for (i, p) in pk.iter().enumerate() {
            let _ = tx.send(PlayMsg::Packet { user_id: 9, seq: i as u16, opus: p.clone() });
            play(&mut out);
            peak = out.iter().fold(peak, |m, x| m.max(x.abs()));
        }
        assert!(peak > 0.1 && peak <= 0.3, "volume de sortie 50 % : {peak}");
        assert!(!far.is_empty(), "référence d'écho remplie");
        assert_eq!(up.try_recv().ok(), Some(AudioUp::Others(vec![9])));
        shared.set(&Settings { deafened: true, ..s });
        for (i, p) in pk.iter().enumerate() {
            let _ = tx.send(PlayMsg::Packet { user_id: 9, seq: (100 + i) as u16, opus: p.clone() });
            play(&mut out);
        }
        assert!(out.iter().all(|x| *x == 0.0), "sourdine");
    }
}
