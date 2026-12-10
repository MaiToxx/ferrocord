//! Son d'un partage, en stéréo entrelacé à 48 kHz (la musique et les films
//! gardent leur image sonore, et aucun étage de la voix ne les touche), pour
//! passer par le même moteur (`voice::AudioBackend`) :
//! - fenêtre : le son de son application seule (boucle WASAPI par
//!   processus, `process_sound`) ;
//! - écran : tout le son de l'ordinateur sauf celui de Ferrocord (les voix
//!   de l'appel ne repartent pas vers l'appel), ou le son d'une seule
//!   sortie choisie dans les réglages (`[video] sortie_son_partage`) : avec
//!   un mélangeur comme Timbre, le même son passe par plusieurs sorties, et
//!   le capter partout l'enverrait plusieurs fois. Sortie choisie absente :
//!   tout l'ordinateur sauf Ferrocord, comme sans réglage.
//!
//! Timbre ouvert : il fournit ce son lui-même (`timbre_relay`), car la
//! boucle de Windows ne reçoit qu'un silence des applications qu'il isole.
//! Une sortie choisie reste captée par Windows.
//!
//! Windows trop ancien pour la boucle par processus (avant 10 build 20348) :
//! pour un écran seulement, repli sur la boucle de la sortie par défaut
//! (`cpal`, sans `unsafe`, Ferrocord compris) ; pour une fenêtre, pas de son.

use super::{Source, SourceKind};
use crate::audio::io::{AudioError, CaptureFn, PlaybackFn};
use crate::voice::{AudioBackend, AudioStreams};

/// Le son d'une source partagée à la place du micro ; la lecture est
/// ignorée (une connexion de partage ne fait qu'envoyer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareSound {
    source: Source,
}

impl ShareSound {
    /// `None` pour une caméra (pas de son à partager).
    pub fn for_source(source: &Source) -> Option<ShareSound> {
        (source.kind != SourceKind::Camera).then(|| ShareSound { source: source.clone() })
    }
}

impl AudioBackend for ShareSound {
    fn open(&self, _input: Option<&str>, _output: Option<&str>, capture: CaptureFn, _playback: PlaybackFn) -> Result<Box<dyn AudioStreams>, AudioError> {
        open(&self.source, capture).map(|s| Box::new(s) as Box<dyn AudioStreams>)
    }
}

/// Capture du son en cours ; elle s'arrête quand on la lâche.
pub struct SoundHandle {
    #[cfg(windows)]
    inner: Inner,
}

#[cfg(windows)]
enum Inner {
    Timbre(super::timbre_relay::Running),
    Process(super::process_sound::Running),
    System(imp::Running),
}

impl AudioStreams for SoundHandle {
    fn take_error(&self) -> Option<AudioError> {
        #[cfg(windows)]
        return match &self.inner {
            Inner::Timbre(r) => r.take_error(),
            Inner::Process(r) => r.take_error(),
            Inner::System(r) => r.take_error(),
        };
        #[cfg(not(windows))]
        None
    }
}

/// Sortie dont on partage le son avec un écran (identifiant de `cpal`,
/// « wasapi:{…}.{…} », comme `[voix] sortie`) ; `None` : tout l'ordinateur
/// sauf Ferrocord. Réglage lu à l'ouverture de chaque partage.
static SHARE_OUTPUT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Pose le réglage ; il vaut pour les partages ouverts ensuite.
pub fn set_share_output(id: Option<&str>) {
    let mut g = SHARE_OUTPUT.lock().unwrap_or_else(|p| p.into_inner());
    if g.as_deref() != id {
        *g = id.map(str::to_string);
    }
}

/// Identifiant de point de terminaison Windows d'un identifiant de `cpal`
/// (`None` : pas une sortie WASAPI).
#[cfg_attr(not(windows), allow(dead_code))]
fn endpoint_id(cpal_id: &str) -> Option<&str> {
    cpal_id.strip_prefix("wasapi:").filter(|s| !s.is_empty())
}

/// Ouvre la capture du son de `source` ; `on_capture` reçoit du stéréo
/// entrelacé à 48 kHz sur le fil audio.
pub fn open(source: &Source, on_capture: CaptureFn) -> Result<SoundHandle, AudioError> {
    #[cfg(windows)]
    {
        use super::process_sound::{Running, Target};
        use std::sync::{Arc, Mutex};
        let everything = Target::Exclude(std::process::id());
        let target = match source.kind {
            SourceKind::Camera => return Err(AudioError::NoDevice { input: true }),
            SourceKind::Screen => {
                let chosen = SHARE_OUTPUT.lock().unwrap_or_else(|p| p.into_inner()).clone();
                chosen.as_deref().and_then(endpoint_id).map_or_else(|| everything.clone(), |id| Target::Output(id.to_string()))
            }
            SourceKind::Window => Target::Include(super::raw_id(source).and_then(super::screen::window_pid).ok_or(AudioError::NoDevice { input: true })?),
        };
        // Un seul rappel pour la boucle par processus et son repli.
        let shared = Arc::new(Mutex::new(on_capture));
        let relay = |s: Arc<Mutex<CaptureFn>>| -> CaptureFn {
            Box::new(move |m: &[f32]| {
                if let Ok(mut cb) = s.try_lock() {
                    cb(m);
                }
            })
        };
        // Timbre ouvert : c'est lui qui donne le son, celui des applications
        // qu'il isole compris.
        if let Ok(r) = super::timbre_relay::Running::start(target.clone(), relay(shared.clone())) {
            return Ok(SoundHandle { inner: Inner::Timbre(r) });
        }
        let chose_output = matches!(target, Target::Output(_));
        let mut started = Running::start(target, relay(shared.clone()));
        if started.is_err() && chose_output {
            // Sortie choisie absente ou refusée : tout l'ordinateur.
            started = Running::start(everything, relay(shared.clone()));
        }
        match started {
            Ok(r) => Ok(SoundHandle { inner: Inner::Process(r) }),
            Err(_) if source.kind == SourceKind::Screen => imp::Running::start(relay(shared)).map(|r| SoundHandle { inner: Inner::System(r) }),
            Err(e) => Err(e),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (source, on_capture);
        Err(AudioError::NoDevice { input: false })
    }
}

/// Une trame du périphérique ramenée à deux voies : mono doublé, stéréo
/// telle quelle ; à partir de six voies (5.1, 7.1), la voie centrale (dialogues)
/// est ajoutée aux deux côtés à -3 dB, le tout ramené pour ne pas écrêter. Les
/// autres voies (basses, arrière, côtés) ne sont pas reprises.
fn stereo_of(frame: &[f32]) -> [f32; 2] {
    match frame {
        [] => [0.0, 0.0],
        [m] => [*m, *m],
        [l, r] => [*l, *r],
        [l, r, c, ..] if frame.len() >= 6 => {
            const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
            let g = 1.0 / (1.0 + K);
            [(l + K * c) * g, (r + K * c) * g]
        }
        [l, r, ..] => [*l, *r],
    }
}

/// Convertit les trames entrelacées du périphérique en stéréo entrelacé à 48 kHz.
pub struct Downmixer {
    channels: usize,
    rs: crate::audio::io::resample::Resampler,
    pair: Vec<f32>,
    out: Vec<f32>,
}

/// Trames du périphérique traitées d'un coup.
const CHUNK: usize = 1024;
const RATE: u32 = 48_000;

impl Downmixer {
    pub fn new(channels: usize, rate: u32) -> Self {
        let rs = crate::audio::io::resample::Resampler::new(rate, RATE, 2);
        let out = vec![0.0; 2 * rs.max_output(CHUNK)];
        Downmixer { channels: channels.max(1), rs, pair: vec![0.0; 2 * CHUNK], out }
    }

    pub fn feed(&mut self, data: &[f32], cb: &mut CaptureFn) {
        for block in data.chunks(CHUNK * self.channels) {
            let mut n = 0;
            for (p, f) in self.pair.as_chunks_mut::<2>().0.iter_mut().zip(block.chunks_exact(self.channels)) {
                *p = stereo_of(f);
                n += 1;
            }
            let (_, written) = self.rs.process(&self.pair[..2 * n], &mut self.out);
            if written > 0 {
                cb(&self.out[..2 * written]);
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::{CaptureFn, Downmixer};
    use crate::audio::io::AudioError;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
    use std::sync::{mpsc, Arc, Mutex, MutexGuard};
    use std::thread::JoinHandle;

    /// Sans périphérique, la boucle de repli réessaie à ce rythme.
    const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

    fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn backend(e: impl std::fmt::Display) -> AudioError {
        AudioError::Backend(e.to_string())
    }

    enum Ctl {
        /// La sortie a changé ou disparu : rouvrir sur celle par défaut.
        Lost,
        Stop,
    }

    struct Shared {
        cb: Mutex<(CaptureFn, Downmixer, Vec<f32>)>,
        error: Mutex<Option<AudioError>>,
    }

    pub(super) struct Running {
        ctl: mpsc::Sender<Ctl>,
        thread: Option<JoinHandle<()>>,
        shared: Arc<Shared>,
    }

    /// Boucle sur la sortie par défaut : `cpal` capture en boucle quand on
    /// ouvre une entrée sur un périphérique de sortie.
    fn build(shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<cpal::Stream, AudioError> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or(AudioError::NoDevice { input: false })?;
        let supported = device.default_output_config().map_err(backend)?;
        let config = supported.config();
        {
            let mut g = locked(&shared.cb);
            g.1 = Downmixer::new(usize::from(config.channels), config.sample_rate);
            g.2 = vec![0.0; 4096 * usize::from(config.channels.max(1))];
        }
        fn typed<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, shared: &Arc<Shared>, ctl: &mpsc::Sender<Ctl>) -> Result<cpal::Stream, AudioError>
        where
            f32: FromSample<T>,
        {
            let s = shared.clone();
            let tx = ctl.clone();
            let mut prio = crate::platform::mmcss::UneFois::default();
            device
                .build_input_stream::<T, _, _>(
                    config,
                    move |data: &[T], _| {
                        prio.elever();
                        // Jamais d'attente sur le fil temps réel.
                        if let Ok(mut g) = s.cb.try_lock() {
                            let (cb, mix, scratch) = &mut *g;
                            for part in data.chunks(scratch.len().max(1)) {
                                for (d, x) in scratch.iter_mut().zip(part) {
                                    *d = f32::from_sample_(*x);
                                }
                                mix.feed(&scratch[..part.len()], cb);
                            }
                        }
                    },
                    move |e: cpal::Error| {
                        if e.kind() == ErrorKind::Xrun {
                            crate::voice::sante::Compteurs::incr(&crate::voice::sante::SANTE.xruns_capture);
                        }
                        if matches!(e.kind(), ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated | ErrorKind::DeviceChanged | ErrorKind::BackendError) {
                            let _ = tx.send(Ctl::Lost);
                        }
                    },
                    None,
                )
                .map_err(backend)
        }
        let stream = match supported.sample_format() {
            SampleFormat::F32 => typed::<f32>(&device, config, shared, ctl),
            SampleFormat::I16 => typed::<i16>(&device, config, shared, ctl),
            SampleFormat::I32 => typed::<i32>(&device, config, shared, ctl),
            other => Err(AudioError::Unsupported(other.to_string())),
        }?;
        stream.play().map_err(backend)?;
        Ok(stream)
    }

    impl Running {
        pub(super) fn start(cb: CaptureFn) -> Result<Self, AudioError> {
            let shared = Arc::new(Shared { cb: Mutex::new((cb, Downmixer::new(2, 48_000), Vec::new())), error: Mutex::new(None) });
            let (ctl, rx) = mpsc::channel();
            let (ready_tx, ready) = mpsc::channel();
            let (s, tx) = (shared.clone(), ctl.clone());
            let thread = std::thread::Builder::new()
                .name("ferrocord-son-partage".into())
                .spawn(move || {
                    let mut stream = match build(&s, &tx) {
                        Ok(st) => Some(st),
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    // Panne déjà rangée pour `take_error` : une seule par série d'échecs.
                    let mut failed = false;
                    loop {
                        // Sans flux (rouverture ratée), on réessaie tous les `RETRY` au lieu d'attendre une perte qui ne viendra plus.
                        let msg = if stream.is_some() {
                            match rx.recv() {
                                Ok(m) => Some(m),
                                Err(_) => break,
                            }
                        } else {
                            match rx.recv_timeout(RETRY) {
                                Ok(m) => Some(m),
                                Err(mpsc::RecvTimeoutError::Timeout) => None,
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        };
                        match msg {
                            Some(Ctl::Stop) => return,
                            Some(Ctl::Lost) | None => {
                                stream = None;
                                match build(&s, &tx) {
                                    Ok(st) => {
                                        stream = Some(st);
                                        failed = false;
                                    }
                                    Err(e) if !failed => {
                                        failed = true;
                                        *locked(&s.error) = Some(e);
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                    }
                    drop(stream);
                })
                .map_err(backend)?;
            match ready.recv() {
                Ok(Ok(())) => Ok(Running { ctl, thread: Some(thread), shared }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = thread.join();
                    Err(AudioError::Backend("sound thread stopped".into()))
                }
            }
        }

        pub(super) fn take_error(&self) -> Option<AudioError> {
            locked(&self.shared.error).take()
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.ctl.send(Ctl::Stop);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_chosen_output_is_a_windows_endpoint() {
        assert_eq!(endpoint_id("wasapi:{0.0.0.00000000}.{e6e62f90-1111-2222-3333-444455556666}"), Some("{0.0.0.00000000}.{e6e62f90-1111-2222-3333-444455556666}"));
        assert_eq!(endpoint_id("wasapi:"), None);
        assert_eq!(endpoint_id("asio:Focusrite USB"), None, "pas une sortie WASAPI : tout l'ordinateur");
    }

    #[test]
    fn stereo_44k1_becomes_stereo_48k() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink = got.clone();
        let mut cb: CaptureFn = Box::new(move |m: &[f32]| sink.lock().unwrap().extend_from_slice(m));
        let mut mix = Downmixer::new(2, 44_100);
        // Une seconde de stéréo : gauche 0,5, droite 0,1 : chaque voie reste à sa place.
        let data: Vec<f32> = (0..44_100).flat_map(|_| [0.5f32, 0.1]).collect();
        mix.feed(&data, &mut cb);
        let out = got.lock().unwrap();
        let frames = out.len() / 2;
        // Le rééchantillonneur peut sortir un échantillon d'avance (arrondi de phase).
        assert!((47_900..=48_100).contains(&frames), "{frames} trames");
        assert!(out[200..].as_chunks::<2>().0.iter().all(|p| (p[0] - 0.5).abs() < 1e-3 && (p[1] - 0.1).abs() < 1e-3));
    }

    #[test]
    fn a_mono_device_is_doubled_and_surround_keeps_the_dialogue() {
        assert_eq!(stereo_of(&[0.4]), [0.4, 0.4]);
        assert_eq!(stereo_of(&[0.2, -0.3]), [0.2, -0.3]);
        // 5.1 : seule la voie centrale parle, elle sort des deux côtés.
        let [l, r] = stereo_of(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        assert!(l > 0.4 && (l - r).abs() < 1e-6, "{l} {r}");
        // Quatre voies : les deux premières seulement.
        assert_eq!(stereo_of(&[0.1, 0.2, 0.9, 0.9]), [0.1, 0.2]);
    }
}
