//! Côté Windows de [`super`] : WASAPI par `cpal` (aucun `unsafe` ici).
//!
//! Un fil « ferrocord-audio » possède les deux flux ; `cpal` crée en plus
//! un fil temps réel par flux, où tournent les rappels. Quand un flux
//! signale une perte (périphérique débranché, défaut de Windows changé,
//! service audio redémarré), son rappel d'erreur prévient le fil, qui le
//! rouvre. Les pertes des deux sens sont fusionnées, chacune numérotée par
//! la génération du flux qui l'a émise (la perte d'un flux déjà remplacé est
//! ignorée). L'ouverture et l'arrêt du fil sont bornés dans le temps, et les
//! paniques de `cpal` sont contenues.

use super::mic::{Downmix, Resampler as MicResampler};
use super::{resample::Resampler, spread, AudioError, CaptureFn, DeviceInfo, PlaybackFn};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::{Relaxed, SeqCst}};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;
/// Trames du périphérique traitées d'un coup par la capture.
const CHUNK: usize = 1024;
/// Trames à 48 kHz demandées d'un coup à la lecture (10 ms).
const PLAY_FRAMES: usize = 480;
/// Sans périphérique, on réessaie à ce rythme (seulement pendant un appel).
const RETRY: Duration = Duration::from_secs(2);
/// Attente de la première ouverture avant d'abandonner (pilote figé, casque
/// Bluetooth très lent) : le fil est alors laissé à lui-même, jamais rejoint.
const OPEN_WAIT: Duration = Duration::from_secs(10);
/// Attente de l'arrêt du fil à la fermeture, avant de le laisser.
const JOIN_WAIT: Duration = Duration::from_secs(3);
/// Ouvertures abandonnées (pilote figé) dont le fil n'est pas revenu, et le
/// plafond au-delà duquel on n'en lance plus : chaque fil figé garde un hôte
/// `cpal` et les rappels de l'appel.
static ABANDONED: AtomicUsize = AtomicUsize::new(0);
const MAX_ABANDONED: usize = 2;
/// Le périphérique voulu est là mais ne se construit pas : pas de nouvel essai
/// de retour avant ce délai (le flux de repli est coupé à chaque essai).
const RETURN_SPACING: Duration = Duration::from_secs(30);
/// Après une perte, on attend ce délai pour regrouper celles de l'autre sens
/// et laisser Windows élire le nouveau périphérique par défaut.
const GROUP: Duration = Duration::from_millis(200);
/// Pertes rapprochées (dans cette fenêtre) avant de ralentir les réouvertures.
const BURST_WINDOW: Duration = Duration::from_secs(10);
const BURST_MAX: u32 = 3;
/// Canaux de périphérique pris en compte en lecture (au-delà : silence).
const MAX_DEVICE_CHANNELS: usize = 8;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn backend(e: impl std::fmt::Display) -> AudioError {
    AudioError::Backend(e.to_string())
}

/// Appel à `cpal` dont une panique devient une erreur, pas l'arrêt de
/// l'application. Rien de ce qui est passé ici ne tient un verrou de Ferrocord
/// pendant l'appel au pilote.
fn guarded<T>(f: impl FnOnce() -> Result<T, AudioError>) -> Result<T, AudioError> {
    crate::panics::contain(f).unwrap_or_else(|| Err(AudioError::Backend(super::DRIVER_PANIC.into())))
}

fn name_of(d: &cpal::Device) -> Option<String> {
    crate::panics::contain(|| d.description().ok().map(|x| x.name().to_string())).flatten()
}

fn default_device(host: &cpal::Host, input: bool) -> Option<cpal::Device> {
    if input { host.default_input_device() } else { host.default_output_device() }
}

pub(super) fn list(input: bool) -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default_id = default_device(&host, input).and_then(|d| d.id().ok());
    let devices: Vec<cpal::Device> = if input { host.input_devices().map(Iterator::collect) } else { host.output_devices().map(Iterator::collect) }.unwrap_or_default();
    devices
        .into_iter()
        .filter_map(|d| {
            let id = d.id().ok()?;
            let name = name_of(&d).unwrap_or_else(|| id.to_string());
            Some(DeviceInfo { is_default: Some(&id) == default_id.as_ref(), id: id.to_string(), name })
        })
        .collect()
}

/// Rappel de capture et ses tampons : du périphérique vers le mono à 48 kHz.
struct Capture {
    cb: CaptureFn,
    channels: usize,
    /// Mono intelligent d'un flux de capture : son état repart à chaque ouverture.
    downmix: Downmix,
    /// Rééchantillonneur polyphasé ; `None` à 48 kHz.
    rs: Option<MicResampler>,
    mono: Vec<f32>,
    out: Vec<f32>,
}

impl Capture {
    fn new(cb: CaptureFn) -> Self {
        Capture { cb, channels: 1, downmix: Downmix::new(1, RATE), rs: None, mono: vec![0.0; CHUNK], out: Vec::new() }
    }

    /// Hors du fil temps réel : le flux n'est pas encore lancé.
    fn configure(&mut self, channels: usize, rate: u32) {
        self.channels = channels.max(1);
        self.downmix = Downmix::new(self.channels, rate);
        self.rs = MicResampler::new(rate);
        self.out = if self.rs.is_some() { vec![0.0; MicResampler::max_output(rate, CHUNK)] } else { Vec::new() };
    }

    fn feed<T: Copy>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let ch = self.channels;
        let mut n = 0;
        let mut frame = [0.0f32; MAX_DEVICE_CHANNELS];
        for f in data.chunks_exact(ch) {
            let k = ch.min(MAX_DEVICE_CHANNELS);
            for (d, s) in frame[..k].iter_mut().zip(f) {
                *d = f32::from_sample_(*s);
            }
            self.mono[n] = self.downmix.mix(&frame[..k]);
            n += 1;
            if n == CHUNK {
                self.flush(n);
                n = 0;
            }
        }
        if n > 0 {
            self.flush(n);
        }
    }

    fn flush(&mut self, n: usize) {
        let Capture { cb, rs, mono, out, .. } = self;
        match rs {
            None => cb(&mono[..n]),
            Some(rs) => {
                let written = rs.process_block(&mono[..n], out);
                if written > 0 {
                    cb(&out[..written]);
                }
            }
        }
    }
}

/// Rappel de lecture et ses tampons : du stéréo à 48 kHz vers le périphérique.
struct Playback {
    cb: PlaybackFn,
    channels: usize,
    rs: Resampler,
    src: Vec<f32>,
    src_pos: usize,
    fifo: Vec<f32>,
    fifo_pos: usize,
    fifo_len: usize,
}

impl Playback {
    fn new(cb: PlaybackFn) -> Self {
        Playback { cb, channels: 2, rs: Resampler::new(RATE, RATE, 2), src: vec![0.0; 2 * PLAY_FRAMES], src_pos: PLAY_FRAMES, fifo: Vec::new(), fifo_pos: 0, fifo_len: 0 }
    }

    fn configure(&mut self, channels: usize, rate: u32) {
        self.channels = channels.max(1);
        self.rs = Resampler::new(RATE, rate, 2);
        self.fifo = vec![0.0; 2 * self.rs.max_output(PLAY_FRAMES)];
        (self.src_pos, self.fifo_pos, self.fifo_len) = (PLAY_FRAMES, 0, 0);
    }

    fn fill<T: FromSample<f32>>(&mut self, data: &mut [T]) {
        let ch = self.channels;
        let k = ch.min(MAX_DEVICE_CHANNELS);
        let mut frame = [0.0f32; MAX_DEVICE_CHANNELS];
        for out in data.chunks_exact_mut(ch) {
            if self.fifo_pos == self.fifo_len {
                self.refill();
            }
            let i = 2 * self.fifo_pos;
            let lr = [self.fifo.get(i).copied().unwrap_or(0.0), self.fifo.get(i + 1).copied().unwrap_or(0.0)];
            self.fifo_pos = (self.fifo_pos + 1).min(self.fifo_len);
            spread(lr, &mut frame[..k]);
            for (j, d) in out.iter_mut().enumerate() {
                *d = T::from_sample_(if j < k { frame[j] } else { 0.0 });
            }
        }
    }

    fn refill(&mut self) {
        (self.fifo_pos, self.fifo_len) = (0, 0);
        for _ in 0..4 {
            if self.src_pos == PLAY_FRAMES {
                (self.cb)(&mut self.src);
                self.src_pos = 0;
            }
            let (read, written) = self.rs.process(&self.src[2 * self.src_pos..], &mut self.fifo);
            self.src_pos += read;
            if written > 0 {
                self.fifo_len = written;
                return;
            }
        }
    }
}

enum Ctl {
    /// Le flux de capture (`input`) ou de lecture a cessé : à rouvrir.
    /// `numero` : génération du flux qui le dit (voir [`Side::numero`]).
    Lost { input: bool, numero: u64 },
    Stop,
}

/// Ce que décident les messages reçus pendant une perte.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Stop,
    /// Sens à rouvrir.
    Reopen { input: bool, output: bool },
}

/// Fusionne les messages d'une rafale : l'arrêt l'emporte, sinon chaque sens
/// perdu est rouvert une fois. `current` donne la génération du flux ouvert
/// d'un sens (`None` : sens absent) ; une perte d'une autre génération vient
/// d'un flux déjà remplacé et est ignorée.
fn fold(msgs: impl IntoIterator<Item = Ctl>, current: impl Fn(bool) -> Option<u64>) -> Verdict {
    let (mut input, mut output) = (false, false);
    for m in msgs {
        match m {
            Ctl::Stop => return Verdict::Stop,
            Ctl::Lost { input: i, numero } if current(i) == Some(numero) => {
                if i {
                    input = true;
                } else {
                    output = true;
                }
            }
            Ctl::Lost { .. } => {}
        }
    }
    Verdict::Reopen { input, output }
}

/// Une erreur du flux demande-t-elle de le rouvrir ? Oui pour tout, sauf les
/// sous-alimentations (le flux continue) et le refus de la priorité temps réel
/// (le son passe quand même) : un service audio redémarré, un périphérique pris
/// en exclusif ou un format qui change se règlent tous par une réouverture.
fn reopen_on(kind: ErrorKind) -> bool {
    !matches!(kind, ErrorKind::Xrun | ErrorKind::RealtimeDenied)
}

/// Recul des réouvertures en rafale (Bluetooth qui bascule, pilote figé) : au
/// bout de [`BURST_MAX`] pertes rapprochées, chaque réouverture attend [`RETRY`].
#[derive(Default)]
struct Backoff {
    recent: u32,
    last: Option<Instant>,
}

impl Backoff {
    fn delay(&mut self, now: Instant) -> Duration {
        self.recent = if self.last.is_some_and(|l| now.duration_since(l) < BURST_WINDOW) { self.recent + 1 } else { 0 };
        self.last = Some(now);
        if self.recent >= BURST_MAX { RETRY } else { Duration::ZERO }
    }
}

/// Sens sur lequel s'attend le recul d'une rafale : regroupe, pendant `wait`,
/// les pertes qui arrivent encore (l'autre sens d'un casque qui bascule) et les
/// ajoute à `reopen` (entrée, sortie). `None` : arrêt demandé ou file fermée.
fn settle(rx: &mpsc::Receiver<Ctl>, wait: Duration, reopen: (bool, bool), current: impl Fn(bool) -> Option<u64>) -> Option<(bool, bool)> {
    let end = Instant::now() + wait;
    let mut msgs = Vec::new();
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Ctl::Stop) => return None,
            Ok(m) => msgs.push(m),
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    match fold(msgs, current) {
        Verdict::Stop => None,
        Verdict::Reopen { input, output } => Some((reopen.0 || input, reopen.1 || output)),
    }
}

/// Règle d'une ouverture à un ou deux sens : réussie dès qu'un sens s'ouvre
/// (l'autre est réessayé par le fil), ratée seulement si tous les sens
/// demandés échouent, avec l'erreur du premier.
fn start_verdict(results: impl IntoIterator<Item = Result<(), AudioError>>) -> Result<(), AudioError> {
    let (mut any_ok, mut first_err) = (false, None);
    for r in results {
        match r {
            Ok(()) => any_ok = true,
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match (any_ok, first_err) {
        (false, Some(e)) => Err(e),
        _ => Ok(()),
    }
}

/// Ce qui est dit de l'erreur d'un sens dans le journal : le genre seulement,
/// jamais le nom du périphérique.
fn kind_of(e: &AudioError) -> String {
    match e {
        AudioError::NoDevice { .. } => "aucun périphérique".into(),
        AudioError::DeviceLost { .. } => "remplacé par le défaut".into(),
        AudioError::Unsupported(_) => "format non pris en charge".into(),
        AudioError::Backend(m) => format!("erreur : {m}"),
    }
}

/// L'ouverture est attendue par `Running::start` (`AWAITED`), terminée à temps
/// (`DONE`), ou abandonnée au délai (`GIVEN_UP`) : le fil qui revient ensuite
/// rend sa place dans [`ABANDONED`] et s'arrête.
const AWAITED: u8 = 0;
const DONE: u8 = 1;
const GIVEN_UP: u8 = 2;

/// Côté appelant, au délai : `true` si l'ouverture est abandonnée (et comptée).
fn give_up(state: &AtomicU8, count: &AtomicUsize) -> bool {
    count.fetch_add(1, SeqCst);
    let given = state.compare_exchange(AWAITED, GIVEN_UP, SeqCst, SeqCst).is_ok();
    if !given {
        count.fetch_sub(1, SeqCst);
    }
    given
}

/// Côté fil, quand l'ouverture se termine : `true` si l'appelant attend encore ;
/// sinon l'ouverture avait été abandonnée, elle n'est plus comptée.
fn still_awaited(state: &AtomicU8, count: &AtomicUsize) -> bool {
    let awaited = state.compare_exchange(AWAITED, DONE, SeqCst, SeqCst).is_ok();
    if !awaited {
        count.fetch_sub(1, SeqCst);
    }
    awaited
}

/// Ce que le corps d'une ouverture a pour annoncer son verdict à l'appelant.
struct Announce {
    state: Arc<AtomicU8>,
    count: &'static AtomicUsize,
    ready: mpsc::Sender<Result<(), AudioError>>,
}

impl Announce {
    /// Annonce le verdict ; `false` si l'ouverture avait été abandonnée (plus
    /// personne n'attend : le corps doit s'arrêter là).
    fn send(self, verdict: Result<(), AudioError>) -> bool {
        if !still_awaited(&self.state, self.count) {
            return false;
        }
        let _ = self.ready.send(verdict);
        true
    }
}

/// Lance `body` sur un fil et attend son verdict au plus `wait`. Au-delà, le
/// fil est abandonné et compté dans `count` (il rend sa place en revenant) ;
/// `count` au plafond, l'ouverture échoue tout de suite sans créer de fil.
/// Rend le fil et le canal qui se ferme quand il se termine.
fn open_bounded(wait: Duration, count: &'static AtomicUsize, body: impl FnOnce(Announce) + Send + 'static) -> Result<(std::thread::JoinHandle<()>, mpsc::Receiver<()>), AudioError> {
    // Des ouvertures figées déjà abandonnées gardent chacune un fil : pas un de plus.
    if count.load(SeqCst) >= MAX_ABANDONED {
        return Err(AudioError::Backend(super::OPEN_TIMEOUT.into()));
    }
    let (ready_tx, ready) = mpsc::channel();
    let (done_tx, done) = mpsc::channel::<()>();
    let state = Arc::new(AtomicU8::new(AWAITED));
    let announce = Announce { state: state.clone(), count, ready: ready_tx };
    let thread = std::thread::Builder::new()
        .name("ferrocord-audio".into())
        .spawn(move || {
            let _done = done_tx;
            body(announce);
        })
        .map_err(backend)?;
    match ready.recv_timeout(wait) {
        Ok(Ok(())) => Ok((thread, done)),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if give_up(&state, count) {
                // Pilote figé : le fil est laissé (il rend sa place et s'arrête s'il finit un jour).
                crate::sharelog::line(format_args!("son : ouverture sans réponse après {} s, abandonnée", wait.as_secs()));
                return Err(AudioError::Backend(super::OPEN_TIMEOUT.into()));
            }
            // Le fil a fini au dernier instant : son résultat est en route.
            match ready.recv() {
                Ok(Ok(())) => Ok((thread, done)),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => Err(AudioError::Backend("audio thread stopped".into())),
            }
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = thread.join();
            Err(AudioError::Backend("audio thread stopped".into()))
        }
    }
}

/// Publie l'état des sens : l'erreur du premier sens qui en a une (le micro
/// d'abord), ou le rétablissement quand plus aucun n'en a. `shown` : ce qui
/// est déjà publié, rien n'est republié à l'identique.
fn publish(sides: &[Side], shown: &mut Option<AudioError>, shared: &Shared) {
    let now = sides.iter().find_map(|s| s.reported.clone());
    if *shown == now {
        return;
    }
    {
        let mut slot = locked(&shared.error);
        match &now {
            Some(e) => {
                *slot = Some(e.clone());
                // Une erreur plus récente l'emporte sur un rétablissement non relevé.
                shared.recovered.store(false, SeqCst);
            }
            None => {
                *slot = None;
                shared.recovered.store(true, SeqCst);
            }
        }
    }
    *shown = now;
}

/// Un sens (capture ou lecture) : ce qui est voulu, ce qui est ouvert.
struct Side {
    input: bool,
    wanted: Option<String>,
    stream: Option<cpal::Stream>,
    /// Nom du périphérique ouvert (pour dire lequel a été perdu).
    name: Option<String>,
    /// Génération du flux ouvert : change à chaque ouverture, et porte les
    /// pertes que ce flux signale.
    numero: u64,
    /// Le périphérique voulu manquait : le défaut de Windows a pris la place.
    /// Tant que c'est le cas, on guette le retour du voulu.
    fallback: bool,
    /// Le périphérique voulu est présent mais ne s'est pas construit (le défaut
    /// a pris le relais) : quand, pour ne pas le retenter à chaque tour.
    chosen_failed: Option<Instant>,
    /// Échecs de suite du périphérique voulu, présent mais inutilisable : espace les retours.
    return_fails: u32,
    /// L'erreur de ce dernier échec, dite à la place d'un faux « débranché ».
    chosen_err: Option<AudioError>,
    /// Erreur de ce sens, tant qu'il en a une (voir [`publish`]).
    reported: Option<AudioError>,
}

struct Shared {
    capture: Mutex<Capture>,
    playback: Mutex<Playback>,
    error: Mutex<Option<AudioError>>,
    /// Plus aucun sens n'est en erreur : l'erreur affichée n'a plus lieu d'être.
    recovered: AtomicBool,
    /// Le [`Running`] est parti (ouverture abandonnée ou fermeture sans réponse) :
    /// un fil laissé derrière ne doit plus rien produire par ses rappels.
    left: AtomicBool,
}

impl Side {
    fn new(input: bool, wanted: Option<String>) -> Self {
        Side { input, wanted, stream: None, name: None, numero: 0, fallback: false, chosen_failed: None, return_fails: 0, chosen_err: None, reported: None }
    }

    /// Ouvre le périphérique voulu, ou celui par défaut s'il manque ou ne se
    /// construit pas ; l'erreur ou le repli sont retenus (publiés par [`publish`]).
    fn open(&mut self, host: &cpal::Host, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<(), AudioError> {
        let res = self.open_stream(host, shared, ctl);
        match &res {
            Err(e) => self.report(e.clone()),
            Ok(()) if self.fallback => {
                // Présent mais inutilisable : l'erreur de construction, pas un faux « débranché » ;
                // absent : son nom s'il a été vu, jamais l'identifiant brut.
                let e = self.chosen_err.clone().unwrap_or_else(|| AudioError::DeviceLost { input: self.input, name: self.name.clone().unwrap_or_default() });
                self.report(e);
            }
            Ok(()) => self.reported = None,
        }
        res
    }

    /// Chaque appel au pilote est sous [`guarded`] ; `configure` (qui prend un
    /// verrou de Ferrocord) reste hors de la protection.
    fn open_stream(&mut self, host: &cpal::Host, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<(), AudioError> {
        self.stream = None;
        self.numero += 1;
        let (input, numero) = (self.input, self.numero);
        let chosen = guarded(|| Ok(self.wanted.as_deref().and_then(|w| cpal::DeviceId::from_str(w).ok()).and_then(|id| host.device_by_id(&id))))?;
        let build = |d: &cpal::Device| if input { build_input(d, shared, ctl, numero) } else { build_output(d, shared, ctl, numero) };
        let mut first_err = None;
        let mut stream = None;
        self.chosen_err = None;
        if let Some(d) = &chosen {
            if let Some(n) = name_of(d) {
                self.name = Some(n);
            }
            // Construction puis lancement : l'un ou l'autre qui échoue laisse la place au défaut.
            match build(d).and_then(|s| guarded(|| s.play().map_err(backend)).map(|()| s)) {
                Ok(s) => stream = Some(s),
                Err(e) => {
                    self.chosen_failed = Some(Instant::now());
                    self.return_fails = self.return_fails.saturating_add(1);
                    crate::sharelog::line(format_args!("son : {} voulu présent mais non ouvert ({})", if input { "le micro" } else { "la sortie" }, kind_of(&e)));
                    first_err = Some(e);
                }
            }
        }
        // Voulu absent, ou présent mais pas construit : le défaut de Windows.
        let fell_back = stream.is_none() && self.wanted.is_some();
        let stream = match stream {
            Some(s) => s,
            None => {
                let device = guarded(|| Ok(default_device(host, input)))?.ok_or_else(|| first_err.clone().unwrap_or(AudioError::NoDevice { input }))?;
                let s = build(&device).map_err(|e| first_err.clone().unwrap_or(e))?;
                guarded(|| s.play().map_err(backend))?;
                s
            }
        };
        self.chosen_err = first_err;
        self.fallback = fell_back;
        if !fell_back {
            self.chosen_failed = None;
            self.return_fails = 0;
        }
        self.stream = Some(stream);
        // Seule une ouverture réussie remet les chaînes à zéro : une construction
        // qui échoue et se réessaie toutes les 2 s ne doit pas les faire pomper.
        super::bump_stream_generation();
        Ok(())
    }

    /// Retient l'erreur de ce sens (une ligne au journal par changement, sans
    /// le nom du périphérique : seulement le sens et le genre d'erreur).
    fn report(&mut self, e: AudioError) {
        if self.reported.as_ref() == Some(&e) {
            return;
        }
        crate::sharelog::line(format_args!("son : {} : {}", if self.input { "le micro" } else { "la sortie" }, kind_of(&e)));
        self.reported = Some(e);
    }

    /// Peut-on tenter de revenir au périphérique voulu ?
    fn may_return(&self) -> bool {
        // L'espacement double à chaque échec (30 s, 1, 2, 4, 8 min) : chaque essai coupe le flux de repli.
        let spacing = RETURN_SPACING * (1u32 << self.return_fails.saturating_sub(1).min(4));
        self.chosen_failed.is_none_or(|t| t.elapsed() >= spacing)
    }

    /// Le périphérique voulu, absent à l'ouverture, répond-il de nouveau ?
    fn wanted_is_back(&self, host: &cpal::Host) -> bool {
        crate::panics::contain(|| self.wanted.as_deref().and_then(|w| cpal::DeviceId::from_str(w).ok()).and_then(|id| host.device_by_id(&id)).is_some()).unwrap_or(false)
    }
}

fn on_error(input: bool, numero: u64, ctl: mpsc::Sender<Ctl>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e: cpal::Error| {
        if reopen_on(e.kind()) {
            let _ = ctl.send(Ctl::Lost { input, numero });
        }
    }
}

/// Corps du rappel de capture. Jamais d'attente sur le fil temps réel : le
/// verrou n'est pris ailleurs que pendant une réouverture. Un fil laissé
/// (`left`) ne passe plus rien.
fn capture_data<T: Copy>(shared: &Shared, data: &[T])
where
    f32: FromSample<T>,
{
    if shared.left.load(Relaxed) {
        return;
    }
    if let Ok(mut c) = shared.capture.try_lock() {
        c.feed(data);
    } else {
        // Verrou pris : ce morceau de micro est perdu.
        crate::voice::sante::Compteurs::incr(&crate::voice::sante::SANTE.micro_perdues);
    }
}

/// Corps du rappel de lecture : du silence si le verrou est pris ou si le fil est laissé.
fn playback_data<T: SizedSample + FromSample<f32>>(shared: &Shared, data: &mut [T]) {
    if !shared.left.load(Relaxed)
        && let Ok(mut p) = shared.playback.try_lock()
    {
        p.fill(data);
        return;
    }
    if !shared.left.load(Relaxed) {
        crate::voice::sante::Compteurs::incr(&crate::voice::sante::SANTE.manques_lecture);
    }
    data.iter_mut().for_each(|d| *d = T::EQUILIBRIUM);
}

fn build_input(device: &cpal::Device, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
    let supported = guarded(|| device.default_input_config().map_err(backend))?;
    let config = supported.config();
    locked(&shared.capture).configure(usize::from(config.channels), config.sample_rate);
    fn typed<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError>
    where
        f32: FromSample<T>,
    {
        let s = shared.clone();
        device
            .build_input_stream::<T, _, _>(
                config,
                move |data: &[T], _| capture_data(&s, data),
                on_error(true, numero, ctl.clone()),
                None,
            )
            .map_err(backend)
    }
    let format = supported.sample_format();
    guarded(|| match format {
        SampleFormat::F32 => typed::<f32>(device, config, shared, ctl, numero),
        SampleFormat::I16 => typed::<i16>(device, config, shared, ctl, numero),
        SampleFormat::I32 => typed::<i32>(device, config, shared, ctl, numero),
        SampleFormat::U16 => typed::<u16>(device, config, shared, ctl, numero),
        SampleFormat::U8 => typed::<u8>(device, config, shared, ctl, numero),
        other => Err(AudioError::Unsupported(other.to_string())),
    })
}

fn build_output(device: &cpal::Device, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
    let supported = guarded(|| device.default_output_config().map_err(backend))?;
    let config = supported.config();
    locked(&shared.playback).configure(usize::from(config.channels), config.sample_rate);
    fn typed<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: cpal::StreamConfig, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
        let s = shared.clone();
        device
            .build_output_stream::<T, _, _>(
                config,
                move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                    // Latence annoncée du pilote, pour dater le son d'un direct regardé.
                    let ts = info.timestamp();
                    super::set_output_latency(ts.playback.saturating_duration_since(ts.callback));
                    playback_data(&s, data);
                },
                on_error(false, numero, ctl.clone()),
                None,
            )
            .map_err(backend)
    }
    let format = supported.sample_format();
    guarded(|| match format {
        SampleFormat::F32 => typed::<f32>(device, config, shared, ctl, numero),
        SampleFormat::I16 => typed::<i16>(device, config, shared, ctl, numero),
        SampleFormat::I32 => typed::<i32>(device, config, shared, ctl, numero),
        SampleFormat::U16 => typed::<u16>(device, config, shared, ctl, numero),
        SampleFormat::U8 => typed::<u8>(device, config, shared, ctl, numero),
        other => Err(AudioError::Unsupported(other.to_string())),
    })
}

/// Le fil « ferrocord-audio » et ce qu'il partage avec [`super::Streams`].
pub(super) struct Running {
    ctl: mpsc::Sender<Ctl>,
    thread: Option<JoinHandle<()>>,
    /// Se ferme (côté émetteur) quand le fil se termine : borne l'attente de son arrêt.
    done: mpsc::Receiver<()>,
    shared: Arc<Shared>,
}

impl Running {
    /// `open` : (capture, lecture) à ouvrir ; un sens fermé n'ouvre aucun périphérique.
    /// Si l'un des sens demandés s'ouvre, l'autre peut échouer : son erreur est
    /// rendue par [`Self::take_error`] et le fil le réessaie. Si aucun ne
    /// s'ouvre, l'erreur est rendue ici.
    pub(super) fn start(input: Option<String>, output: Option<String>, open: (bool, bool), on_capture: CaptureFn, on_playback: PlaybackFn) -> Result<Self, AudioError> {
        let shared = Arc::new(Shared {
            capture: Mutex::new(Capture::new(on_capture)),
            playback: Mutex::new(Playback::new(on_playback)),
            error: Mutex::new(None),
            recovered: AtomicBool::new(false),
            left: AtomicBool::new(false),
        });
        let (ctl, rx) = mpsc::channel();
        let (s, tx) = (shared.clone(), ctl.clone());
        let (thread, done) = open_bounded(OPEN_WAIT, &ABANDONED, move |announce| {
            let host = cpal::default_host();
            let mut sides: Vec<Side> = [Side::new(true, input), Side::new(false, output)].into_iter().filter(|s| if s.input { open.0 } else { open.1 }).collect();
            let results: Vec<Result<(), AudioError>> = sides.iter_mut().map(|side| side.open(&host, &s, &tx)).collect();
            let mut shown = None;
            publish(&sides, &mut shown, &s);
            let verdict = start_verdict(results);
            let failed = verdict.is_err();
            // Ouverture abandonnée entre-temps : plus personne n'attend, on s'arrête.
            if announce.send(verdict) && !failed {
                run(&host, &mut sides, &s, &tx, &rx, &mut shown);
            }
        })
        .inspect_err(|_| {
            // Le fil laissé peut avoir lancé des flux : ses rappels se taisent.
            shared.left.store(true, Relaxed);
            let _ = ctl.send(Ctl::Stop);
        })?;
        Ok(Running { ctl, thread: Some(thread), done, shared })
    }

    pub(super) fn take_error(&self) -> Option<AudioError> {
        locked(&self.shared.error).take()
    }

    /// Un sens en erreur s'est rétabli depuis le dernier appel (une fois).
    pub(super) fn take_recovered(&self) -> bool {
        self.shared.recovered.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Boucle du fil : attend les pertes et les rouvre. Pendant qu'un sens est
/// sans périphérique ou en repli sur le défaut, on réessaie toutes les
/// [`RETRY`] (le périphérique voulu est repris à son retour) ; sinon aucun réveil.
fn run(host: &cpal::Host, sides: &mut [Side], shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, rx: &mpsc::Receiver<Ctl>, shown: &mut Option<AudioError>) {
    let mut backoff = Backoff::default();
    loop {
        let waiting = sides.iter().any(|s| s.stream.is_none() || s.fallback);
        let msg = if waiting {
            match rx.recv_timeout(RETRY) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            }
        };
        match msg {
            Some(Ctl::Stop) => return,
            Some(first) => {
                // Une perte en signale souvent plusieurs, des deux sens : on les regroupe.
                let mut batch = vec![first];
                while batch.len() < 16 {
                    match rx.recv_timeout(GROUP) {
                        Ok(Ctl::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Ok(m) => batch.push(m),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                let current = |sides: &[Side], i: bool| sides.iter().find(|s| s.input == i).map(|s| s.numero);
                let Verdict::Reopen { input, output } = fold(batch, |i| current(sides, i)) else { return };
                if !input && !output {
                    continue;
                }
                let what = match (input, output) {
                    (true, true) => "micro et sortie",
                    (true, false) => "micro",
                    _ => "périphérique de sortie",
                };
                crate::sharelog::line(format_args!("son : {what} perdu, rouvert"));
                let wait = backoff.delay(Instant::now());
                // Pendant l'attente, les pertes de l'autre sens sont gardées, pas jetées.
                let (input, output) = if wait.is_zero() {
                    (input, output)
                } else {
                    let Some(both) = settle(rx, wait, (input, output), |i| current(sides, i)) else { return };
                    both
                };
                for side in sides.iter_mut().filter(|s| if s.input { input } else { output }) {
                    // Un échec laisse le flux à `None` : la boucle réessaie à chaque [`RETRY`].
                    let _ = side.open(host, shared, ctl);
                }
                publish(sides, shown, shared);
            }
            None => {
                for side in sides.iter_mut() {
                    if side.stream.is_none() || (side.fallback && side.may_return() && side.wanted_is_back(host)) {
                        let _ = side.open(host, shared, ctl);
                    }
                }
                publish(sides, shown, shared);
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.left.store(true, Relaxed);
        let _ = self.ctl.send(Ctl::Stop);
        // Attente bornée : un pilote figé ne doit pas bloquer la fermeture (le fil est alors laissé).
        if matches!(self.done.recv_timeout(JOIN_WAIT), Err(mpsc::RecvTimeoutError::Timeout)) {
            crate::sharelog::line(format_args!("son : le fil audio ne s'arrête pas, laissé"));
            return;
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gens(i: bool) -> Option<u64> {
        Some(if i { 3 } else { 5 })
    }

    #[test]
    fn losses_of_both_sides_are_merged() {
        let l = |input, numero| Ctl::Lost { input, numero };
        assert_eq!(fold([l(false, 5), l(true, 3), l(false, 5)], gens), Verdict::Reopen { input: true, output: true });
        assert_eq!(fold([l(true, 3)], gens), Verdict::Reopen { input: true, output: false });
        assert_eq!(fold([l(true, 3), Ctl::Stop], gens), Verdict::Stop);
        // Perte d'un flux déjà remplacé : ignorée.
        assert_eq!(fold([l(true, 2), l(false, 4)], gens), Verdict::Reopen { input: false, output: false });
        // Sens absent : rien à rouvrir.
        assert_eq!(fold([l(true, 3)], |_| None), Verdict::Reopen { input: false, output: false });
    }

    #[test]
    fn only_glitches_and_denied_priority_keep_the_stream() {
        use ErrorKind::*;
        for k in [DeviceBusy, DeviceChanged, DeviceNotAvailable, HostUnavailable, InvalidInput, PermissionDenied, ResourceExhausted, StreamInvalidated, UnsupportedConfig, UnsupportedOperation, BackendError, Other] {
            assert!(reopen_on(k), "{k:?}");
        }
        assert!(!reopen_on(Xrun));
        assert!(!reopen_on(RealtimeDenied));
    }

    #[test]
    fn rapid_losses_back_off() {
        let mut b = Backoff::default();
        let t = Instant::now();
        let secs = Duration::from_secs;
        assert_eq!(b.delay(t), Duration::ZERO);
        assert_eq!(b.delay(t + secs(1)), Duration::ZERO);
        assert_eq!(b.delay(t + secs(2)), Duration::ZERO);
        assert_eq!(b.delay(t + secs(3)), RETRY, "quatrième perte en rafale");
        assert_eq!(b.delay(t + secs(60)), Duration::ZERO, "calme revenu");
    }

    #[test]
    fn a_panic_in_the_driver_becomes_an_error() {
        let r: Result<(), AudioError> = guarded(|| panic!("pilote fictif"));
        assert!(matches!(r, Err(AudioError::Backend(_))), "{r:?}");
        assert_eq!(guarded(|| Ok(4)), Ok(4));
    }

    #[test]
    fn a_loss_of_the_other_side_during_the_wait_reopens_both() {
        let (tx, rx) = mpsc::channel();
        let late = tx.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            late.send(Ctl::Lost { input: false, numero: 5 }).unwrap();
            // Flux déjà remplacé : sans effet.
            late.send(Ctl::Lost { input: true, numero: 1 }).unwrap();
        });
        assert_eq!(settle(&rx, Duration::from_millis(300), (true, false), gens), Some((true, true)));
        t.join().unwrap();
        // Rien de nouveau : seul ce qui était déjà perdu est rouvert.
        assert_eq!(settle(&rx, Duration::from_millis(20), (false, true), gens), Some((false, true)));
        // L'arrêt pendant l'attente l'emporte.
        tx.send(Ctl::Lost { input: true, numero: 3 }).unwrap();
        tx.send(Ctl::Stop).unwrap();
        assert_eq!(settle(&rx, Duration::from_millis(20), (false, true), gens), None);
        // Et il rend la main tout de suite, sans attendre la fin du recul.
        tx.send(Ctl::Stop).unwrap();
        let t0 = Instant::now();
        assert_eq!(settle(&rx, Duration::from_secs(2), (false, true), gens), None);
        assert!(t0.elapsed() < Duration::from_millis(500));
        // File fermée.
        drop(tx);
        assert_eq!(settle(&rx, Duration::from_millis(20), (true, true), gens), None);
    }

    #[test]
    fn a_partial_open_is_a_success_only_if_a_side_opens() {
        let no_mic = || AudioError::NoDevice { input: true };
        assert_eq!(start_verdict([Err(no_mic()), Ok(())]), Ok(()), "l'entrée échoue, la sortie tourne");
        assert_eq!(start_verdict([Ok(()), Err(AudioError::NoDevice { input: false })]), Ok(()));
        assert_eq!(start_verdict([Err(no_mic())]), Err(no_mic()), "seul sens demandé qui échoue");
        assert_eq!(start_verdict([Err(no_mic()), Err(AudioError::Backend("x".into()))]), Err(no_mic()), "l'erreur du premier");
        assert_eq!(start_verdict([Ok(()), Ok(())]), Ok(()));
    }

    #[test]
    fn abandoned_opens_are_counted_until_their_thread_returns() {
        let count = AtomicUsize::new(0);
        // Abandonnée au délai, puis le fil revient : compte rendu, fil arrêté.
        let state = AtomicU8::new(AWAITED);
        assert!(give_up(&state, &count));
        assert_eq!(count.load(SeqCst), 1);
        assert!(!still_awaited(&state, &count));
        assert_eq!(count.load(SeqCst), 0);
        // Terminée juste avant le délai : rien n'est abandonné ni compté.
        let state = AtomicU8::new(AWAITED);
        assert!(still_awaited(&state, &count));
        assert!(!give_up(&state, &count));
        assert_eq!(count.load(SeqCst), 0);
    }

    #[test]
    fn a_stuck_open_gives_up_after_the_wait_and_is_counted() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let (release, held) = mpsc::channel::<()>();
        let (after_tx, after) = mpsc::channel::<bool>();
        let t0 = Instant::now();
        let r = open_bounded(Duration::from_millis(50), &COUNT, move |announce| {
            let _ = held.recv();
            // La suite ne doit pas s'exécuter : l'ouverture est abandonnée.
            let _ = after_tx.send(announce.send(Ok(())));
        });
        assert!(matches!(r, Err(AudioError::Backend(ref m)) if m == crate::audio::io::OPEN_TIMEOUT));
        assert!(t0.elapsed() >= Duration::from_millis(50) && t0.elapsed() < Duration::from_secs(5));
        assert_eq!(COUNT.load(SeqCst), 1);
        release.send(()).unwrap();
        assert_eq!(after.recv_timeout(Duration::from_secs(5)), Ok(false), "le fil apprend qu'il est abandonné");
        let end = Instant::now() + Duration::from_secs(5);
        while COUNT.load(SeqCst) != 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(COUNT.load(SeqCst), 0, "la place est rendue");
    }

    #[test]
    fn an_open_is_refused_without_a_thread_when_the_cap_is_reached() {
        static COUNT: AtomicUsize = AtomicUsize::new(MAX_ABANDONED);
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        let res = open_bounded(Duration::from_secs(5), &COUNT, move |_| r.store(true, SeqCst));
        assert!(matches!(res, Err(AudioError::Backend(_))));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!ran.load(SeqCst));
        assert_eq!(COUNT.load(SeqCst), MAX_ABANDONED);
    }

    #[test]
    fn an_open_that_answers_in_time_returns_its_thread() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let (thread, _done) = open_bounded(Duration::from_secs(5), &COUNT, |announce| {
            announce.send(Ok(()));
        })
        .unwrap();
        thread.join().unwrap();
        assert_eq!(COUNT.load(SeqCst), 0);
    }

    fn shared() -> Shared {
        Shared { capture: Mutex::new(Capture::new(Box::new(|_| {}))), playback: Mutex::new(Playback::new(Box::new(|_| {}))), error: Mutex::new(None), recovered: AtomicBool::new(false), left: AtomicBool::new(false) }
    }

    #[test]
    fn the_published_state_keeps_an_error_while_any_side_has_one() {
        let sh = shared();
        let (mic, out) = (AudioError::Backend("accès refusé".into()), AudioError::DeviceLost { input: false, name: "x".into() });
        let mut sides = [Side::new(true, None), Side::new(false, None)];
        let mut shown = None;
        sides[0].reported = Some(mic.clone());
        sides[1].reported = Some(out.clone());
        publish(&sides, &mut shown, &sh);
        assert_eq!(locked(&sh.error).take(), Some(mic.clone()), "le micro d'abord");
        // La sortie se rétablit : l'erreur du micro reste, rien n'est republié ni effacé.
        sides[1].reported = None;
        publish(&sides, &mut shown, &sh);
        assert_eq!(*locked(&sh.error), None);
        assert!(!sh.recovered.load(SeqCst));
        assert_eq!(shown, Some(mic.clone()));
        // Le micro se rétablit à son tour, la sortie retombe en repli : c'est elle qu'on publie.
        sides[0].reported = None;
        sides[1].reported = Some(out.clone());
        publish(&sides, &mut shown, &sh);
        assert_eq!(locked(&sh.error).take(), Some(out));
        // Plus aucune erreur : rétabli, une fois.
        sides[1].reported = None;
        publish(&sides, &mut shown, &sh);
        assert!(sh.recovered.swap(false, SeqCst));
        assert_eq!(*locked(&sh.error), None);
        // Une erreur qui revient l'emporte sur un rétablissement non relevé.
        sides[0].reported = Some(mic.clone());
        publish(&sides, &mut shown, &sh);
        assert!(!sh.recovered.load(SeqCst));
        assert_eq!(locked(&sh.error).take(), Some(mic));
    }

    #[test]
    fn callbacks_of_a_left_thread_produce_nothing() {
        let fed = Arc::new(AtomicUsize::new(0));
        let f = fed.clone();
        let sh = Shared { capture: Mutex::new(Capture::new(Box::new(move |_| { f.fetch_add(1, SeqCst); }))), playback: Mutex::new(Playback::new(Box::new(|d| d.fill(0.5)))), ..shared() };
        locked(&sh.capture).configure(1, RATE);
        locked(&sh.playback).configure(2, RATE);
        let mic = [0.1f32; 960];
        capture_data(&sh, &mic);
        assert!(fed.load(SeqCst) > 0, "avant : la capture passe");
        let mut out = [0.0f32; 960]; // stéréo
        playback_data(&sh, &mut out);
        assert!(out.iter().any(|v| *v != 0.0), "avant : la lecture sonne");
        let before = fed.load(SeqCst);
        sh.left.store(true, SeqCst);
        capture_data(&sh, &mic);
        assert_eq!(fed.load(SeqCst), before, "laissé : plus rien n'est passé");
        let mut out = [0.3f32; 960];
        playback_data(&sh, &mut out);
        assert!(out.iter().all(|v| *v == 0.0), "laissé : du silence");
    }

    #[test]
    fn a_wanted_device_that_stays_unusable_is_retried_less_and_less() {
        let mut side = Side::new(true, Some("x".into()));
        assert!(side.may_return(), "jamais échoué");
        side.chosen_failed = Some(Instant::now() - RETURN_SPACING);
        side.return_fails = 1;
        assert!(side.may_return(), "30 s après le premier échec");
        side.return_fails = 2;
        assert!(!side.may_return(), "le deuxième échec double l'espacement");
        side.return_fails = 9;
        side.chosen_failed = Some(Instant::now() - RETURN_SPACING * 16);
        assert!(side.may_return(), "plafonné à 16 fois");
    }

    #[test]
    fn the_log_names_the_kind_of_error_never_the_device() {
        let lost = AudioError::DeviceLost { input: true, name: "AirPods de quelqu'un".into() };
        assert!(!kind_of(&lost).contains("AirPods"));
        assert_eq!(kind_of(&lost), "remplacé par le défaut");
    }
}

