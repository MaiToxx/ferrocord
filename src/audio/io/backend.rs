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

use super::{downmix, resample::Resampler, spread, AudioError, CaptureFn, DeviceInfo, PlaybackFn};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use std::str::FromStr;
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
    crate::panics::contain(f).unwrap_or_else(|| Err(AudioError::Backend("pilote audio : panique".into())))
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
    rs: Resampler,
    mono: Vec<f32>,
    out: Vec<f32>,
}

impl Capture {
    fn new(cb: CaptureFn) -> Self {
        Capture { cb, channels: 1, rs: Resampler::new(RATE, RATE, 1), mono: vec![0.0; CHUNK], out: Vec::new() }
    }

    /// Hors du fil temps réel : le flux n'est pas encore lancé.
    fn configure(&mut self, channels: usize, rate: u32) {
        self.channels = channels.max(1);
        self.rs = Resampler::new(rate, RATE, 1);
        self.out = vec![0.0; self.rs.max_output(CHUNK)];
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
            self.mono[n] = downmix(&frame[..k]);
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
        let (_, written) = rs.process(&mono[..n], out);
        if written > 0 {
            cb(&out[..written]);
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

/// Le sens auquel se rapporte une erreur publiée (`None` : aucun en particulier).
fn error_side(e: &AudioError) -> Option<bool> {
    match e {
        AudioError::NoDevice { input } | AudioError::DeviceLost { input, .. } => Some(*input),
        _ => None,
    }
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
    /// Dernière erreur publiée pour ce sens (rien n'est republié à l'identique).
    reported: Option<AudioError>,
}

struct Shared {
    capture: Mutex<Capture>,
    playback: Mutex<Playback>,
    error: Mutex<Option<AudioError>>,
    /// Un sens en erreur s'est rétabli : l'erreur affichée n'a plus lieu d'être.
    recovered: std::sync::atomic::AtomicBool,
}

impl Side {
    fn new(input: bool, wanted: Option<String>) -> Self {
        Side { input, wanted, stream: None, name: None, numero: 0, fallback: false, reported: None }
    }

    /// Ouvre le périphérique voulu, ou celui par défaut s'il manque ; le
    /// résultat est publié (erreur, repli, ou rétablissement).
    fn open(&mut self, host: &cpal::Host, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<(), AudioError> {
        let res = guarded(|| self.open_stream(host, shared, ctl));
        match &res {
            Err(e) => self.report(shared, e.clone()),
            Ok(()) if self.fallback => {
                let name = self.name.clone().or_else(|| self.wanted.clone()).unwrap_or_default();
                self.report(shared, AudioError::DeviceLost { input: self.input, name });
            }
            Ok(()) => self.recover(shared),
        }
        res
    }

    fn open_stream(&mut self, host: &cpal::Host, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<(), AudioError> {
        self.stream = None;
        self.numero += 1;
        let chosen = self.wanted.as_deref().and_then(|w| cpal::DeviceId::from_str(w).ok()).and_then(|id| host.device_by_id(&id));
        let lost = self.wanted.is_some() && chosen.is_none();
        let device = chosen.or_else(|| default_device(host, self.input)).ok_or(AudioError::NoDevice { input: self.input })?;
        let stream = if self.input { build_input(&device, shared, ctl, self.numero)? } else { build_output(&device, shared, ctl, self.numero)? };
        stream.play().map_err(backend)?;
        self.fallback = lost;
        if !lost {
            self.name = name_of(&device);
        }
        self.stream = Some(stream);
        Ok(())
    }

    /// Publie une erreur de ce sens, une seule fois tant qu'elle ne change pas.
    fn report(&mut self, shared: &Arc<Shared>, e: AudioError) {
        if self.reported.as_ref() == Some(&e) {
            return;
        }
        crate::sharelog::line(format_args!("son : {} : {e:?}", if self.input { "le micro" } else { "la sortie" }));
        *locked(&shared.error) = Some(e.clone());
        self.reported = Some(e);
    }

    /// Ce sens fonctionne, sur le périphérique voulu : l'erreur qu'il avait
    /// publiée est effacée.
    fn recover(&mut self, shared: &Arc<Shared>) {
        if self.reported.take().is_none() {
            return;
        }
        let mut slot = locked(&shared.error);
        if slot.as_ref().is_some_and(|e| error_side(e).is_none_or(|i| i == self.input)) {
            *slot = None;
        }
        shared.recovered.store(true, std::sync::atomic::Ordering::Relaxed);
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

fn build_input(device: &cpal::Device, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
    let supported = device.default_input_config().map_err(backend)?;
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
                move |data: &[T], _| {
                    // Jamais d'attente sur le fil temps réel : le verrou n'est
                    // pris ailleurs que pendant une réouverture.
                    if let Ok(mut c) = s.capture.try_lock() {
                        c.feed(data);
                    }
                },
                on_error(true, numero, ctl.clone()),
                None,
            )
            .map_err(backend)
    }
    match supported.sample_format() {
        SampleFormat::F32 => typed::<f32>(device, config, shared, ctl, numero),
        SampleFormat::I16 => typed::<i16>(device, config, shared, ctl, numero),
        SampleFormat::I32 => typed::<i32>(device, config, shared, ctl, numero),
        SampleFormat::U16 => typed::<u16>(device, config, shared, ctl, numero),
        SampleFormat::U8 => typed::<u8>(device, config, shared, ctl, numero),
        other => Err(AudioError::Unsupported(other.to_string())),
    }
}

fn build_output(device: &cpal::Device, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
    let supported = device.default_output_config().map_err(backend)?;
    let config = supported.config();
    locked(&shared.playback).configure(usize::from(config.channels), config.sample_rate);
    fn typed<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: cpal::StreamConfig, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, numero: u64) -> Result<cpal::Stream, AudioError> {
        let s = shared.clone();
        device
            .build_output_stream::<T, _, _>(
                config,
                move |data: &mut [T], _| match s.playback.try_lock() {
                    Ok(mut p) => p.fill(data),
                    Err(_) => data.iter_mut().for_each(|d| *d = T::EQUILIBRIUM),
                },
                on_error(false, numero, ctl.clone()),
                None,
            )
            .map_err(backend)
    }
    match supported.sample_format() {
        SampleFormat::F32 => typed::<f32>(device, config, shared, ctl, numero),
        SampleFormat::I16 => typed::<i16>(device, config, shared, ctl, numero),
        SampleFormat::I32 => typed::<i32>(device, config, shared, ctl, numero),
        SampleFormat::U16 => typed::<u16>(device, config, shared, ctl, numero),
        SampleFormat::U8 => typed::<u8>(device, config, shared, ctl, numero),
        other => Err(AudioError::Unsupported(other.to_string())),
    }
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
            recovered: std::sync::atomic::AtomicBool::new(false),
        });
        let (ctl, rx) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let (done_tx, done) = mpsc::channel::<()>();
        let (s, tx) = (shared.clone(), ctl.clone());
        let thread = std::thread::Builder::new()
            .name("ferrocord-audio".into())
            .spawn(move || {
                let _done = done_tx;
                let host = cpal::default_host();
                let mut sides: Vec<Side> = [Side::new(true, input), Side::new(false, output)].into_iter().filter(|s| if s.input { open.0 } else { open.1 }).collect();
                let mut first_err = None;
                let mut any_ok = false;
                for side in &mut sides {
                    match side.open(&host, &s, &tx) {
                        Ok(()) => any_ok = true,
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                }
                if let (false, Some(e)) = (any_ok, first_err) {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                drop(ready_tx);
                run(&host, &mut sides, &s, &tx, &rx);
            })
            .map_err(backend)?;
        match ready.recv_timeout(OPEN_WAIT) {
            Ok(Ok(())) => Ok(Running { ctl, thread: Some(thread), done, shared }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Pilote figé : le fil est laissé (il s'arrête seul s'il finit un jour).
                let _ = ctl.send(Ctl::Stop);
                crate::sharelog::line(format_args!("son : ouverture sans réponse après {} s, abandonnée", OPEN_WAIT.as_secs()));
                Err(AudioError::Backend("audio device open timed out".into()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(AudioError::Backend("audio thread stopped".into()))
            }
        }
    }

    pub(super) fn take_error(&self) -> Option<AudioError> {
        locked(&self.shared.error).take()
    }

    /// Un sens en erreur s'est rétabli depuis le dernier appel (une fois).
    pub(super) fn take_recovered(&self) -> bool {
        self.shared.recovered.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Attend `wait` sur la file ; `true` si l'arrêt a été demandé (ou la file fermée).
fn stopped_within(rx: &mpsc::Receiver<Ctl>, wait: Duration) -> bool {
    let end = Instant::now() + wait;
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Ctl::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Ok(Ctl::Lost { .. }) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return false,
        }
    }
}

/// Boucle du fil : attend les pertes et les rouvre. Pendant qu'un sens est
/// sans périphérique ou en repli sur le défaut, on réessaie toutes les
/// [`RETRY`] (le périphérique voulu est repris à son retour) ; sinon aucun réveil.
fn run(host: &cpal::Host, sides: &mut [Side], shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>, rx: &mpsc::Receiver<Ctl>) {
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
                let Verdict::Reopen { input, output } = fold(batch, |i| sides.iter().find(|s| s.input == i).map(|s| s.numero)) else { return };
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
                if !wait.is_zero() && stopped_within(rx, wait) {
                    return;
                }
                for side in sides.iter_mut().filter(|s| if s.input { input } else { output }) {
                    // Le résultat est publié par `Side::open` ; un échec laisse le
                    // flux à `None` et la boucle réessaie à chaque [`RETRY`].
                    let _ = side.open(host, shared, ctl);
                }
            }
            None => {
                for side in sides.iter_mut() {
                    if side.stream.is_none() || (side.fallback && side.wanted_is_back(host)) {
                        let _ = side.open(host, shared, ctl);
                    }
                }
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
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
    fn errors_name_their_side() {
        assert_eq!(error_side(&AudioError::NoDevice { input: true }), Some(true));
        assert_eq!(error_side(&AudioError::DeviceLost { input: false, name: "x".into() }), Some(false));
        assert_eq!(error_side(&AudioError::Backend("x".into())), None);
    }
}
