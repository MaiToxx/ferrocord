//! Son d'un partage fourni par Timbre, quand il tourne.
//!
//! Timbre isole une application en tenant ses sessions audio à 1e-5 et en
//! la faisant entendre par son mélangeur. Or une boucle par processus reçoit
//! le son APRÈS le volume des sessions captées : partagée par Windows, une
//! application isolée par Timbre est muette (mesuré : Chrome à 0,39 donnait
//! 0,0000039). Timbre ouvre donc un tube local, `\\.\pipe\Timbre.Partage`,
//! qui donne le son à partager tel qu'on l'entendrait sans lui :
//! - fenêtre : l'application de la fenêtre (et ses enfants) ;
//! - écran : tout l'ordinateur sauf Ferrocord (les voix de l'appel ne
//!   repartent pas vers l'appel), sans les sorties de Timbre (ni doublons, ni
//!   micro).
//!
//! Protocole (version 1) : une ligne JSON
//! `{"version":1,"mode":"window"|"screen","pid":N}`, puis Timbre répond par
//! une ligne JSON (`rate`, `channels`, ou `error`) et envoie sans fin des
//! flottants 32 bits entrelacés, petit boutiste, silence compris (remis en
//! stéréo à 48 kHz par `Downmixer`, comme la boucle de Windows). Fermer le
//! tube arrête le partage.
//!
//! Sans Timbre (tube absent, occupé, refus) : la boucle de Windows, comme
//! avant. Timbre qui se ferme en plein partage : la boucle de Windows prend
//! le relais aussitôt. Aucun `unsafe` : le tube s'ouvre comme un fichier.

use super::process_sound::{Running as WindowsSound, Target};
use super::sound::Downmixer;
use crate::audio::io::{AudioError, CaptureFn};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// Tube de Timbre (`ShareRelay.DefaultPipeName`, côté Timbre).
const PIPE: &str = r"\\.\pipe\Timbre.Partage";
const PROTOCOL: u64 = 1;
/// Réponse de Timbre attendue au plus tant (il répond aussitôt).
const HANDSHAKE_WAIT: Duration = Duration::from_secs(2);
/// Lecture par paquets de 10 ms de stéréo à 48 kHz.
const READ_BYTES: usize = 480 * 2 * 4;

/// Demande envoyée à Timbre ; `None` pour une sortie choisie (Timbre n'y
/// est pour rien : c'est déjà le son d'une de ses sorties).
pub(super) fn request_line(target: &Target) -> Option<String> {
    let (mode, pid) = match target {
        Target::Include(pid) => ("window", *pid),
        Target::Exclude(pid) => ("screen", *pid),
        Target::Output(_) => return None,
    };
    Some(format!("{{\"version\":{PROTOCOL},\"mode\":\"{mode}\",\"pid\":{pid}}}\n"))
}

/// Format annoncé par Timbre : (voies, fréquence) ; `Err` avec son refus.
pub(super) fn parse_header(line: &str) -> Result<(usize, u32), String> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
    if v.get("version").and_then(serde_json::Value::as_u64) != Some(PROTOCOL) {
        return Err("version".into());
    }
    if let Some(e) = v.get("error").and_then(serde_json::Value::as_str) {
        return Err(e.to_string());
    }
    let channels = v.get("channels").and_then(serde_json::Value::as_u64).filter(|c| (1..=8).contains(c)).ok_or("channels")?;
    let rate = v.get("rate").and_then(serde_json::Value::as_u64).filter(|r| (8_000..=384_000).contains(r)).ok_or("rate")?;
    Ok((channels as usize, rate as u32))
}

/// Flottants petit boutiste d'un paquet (les octets d'un flottant coupé
/// restent dans `pending` pour le paquet suivant).
pub(super) fn decode(pending: &mut Vec<u8>, data: &[u8], out: &mut Vec<f32>) {
    pending.extend_from_slice(data);
    let whole = pending.len() / 4 * 4;
    out.clear();
    out.extend(pending[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
    pending.drain(..whole);
}

/// Partage servi par Timbre ; s'arrête quand on le lâche.
pub(super) struct Running {
    stop: Arc<AtomicBool>,
    /// Boucle de Windows qui a pris le relais si Timbre s'est fermé.
    fallback: Arc<Mutex<Option<WindowsSound>>>,
    error: Arc<Mutex<Option<AudioError>>>,
}

impl Running {
    /// `Err` si Timbre ne sert pas ce partage (absent, occupé, refus) :
    /// l'appelant passe alors par Windows.
    pub(super) fn start(target: Target, cb: CaptureFn) -> Result<Self, AudioError> {
        let line = request_line(&target).ok_or(AudioError::NoDevice { input: true })?;
        let mut pipe = std::fs::OpenOptions::new().read(true).write(true).open(PIPE).map_err(|e| AudioError::Backend(e.to_string()))?;
        pipe.write_all(line.as_bytes()).map_err(|e| AudioError::Backend(e.to_string()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let fallback = Arc::new(Mutex::new(None));
        let error = Arc::new(Mutex::new(None));
        let (ready_tx, ready) = mpsc::channel();
        let (s, fb, err) = (stop.clone(), fallback.clone(), error.clone());
        std::thread::Builder::new()
            .name("ferrocord-son-timbre".into())
            .spawn(move || serve(pipe, target, cb, &s, &fb, &err, &ready_tx))
            .map_err(|e| AudioError::Backend(e.to_string()))?;
        match ready.recv_timeout(HANDSHAKE_WAIT) {
            Ok(Ok(())) => Ok(Running { stop, fallback, error }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                // Timbre ne répond pas : le fil s'arrêtera à sa première lecture.
                stop.store(true, Ordering::Relaxed);
                Err(AudioError::Backend("Timbre ne répond pas".into()))
            }
        }
    }

    pub(super) fn take_error(&self) -> Option<AudioError> {
        if let Some(e) = self.error.lock().unwrap_or_else(|p| p.into_inner()).take() {
            return Some(e);
        }
        self.fallback.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(WindowsSound::take_error)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Le fil n'est pas attendu : il lit un paquet toutes les 10 ms, voit
        // l'arrêt et ferme le tube (Timbre arrête alors le partage).
        self.stop.store(true, Ordering::Relaxed);
        drop(self.fallback.lock().unwrap_or_else(|p| p.into_inner()).take());
    }
}

fn serve(
    pipe: std::fs::File,
    target: Target,
    mut cb: CaptureFn,
    stop: &AtomicBool,
    fallback: &Mutex<Option<WindowsSound>>,
    error: &Mutex<Option<AudioError>>,
    ready: &mpsc::Sender<Result<(), AudioError>>,
) {
    let mut reader = BufReader::new(pipe);
    let mut header = String::new();
    let format = match reader.read_line(&mut header) {
        Ok(n) if n > 0 => parse_header(&header).map_err(AudioError::Backend),
        Ok(_) => Err(AudioError::Backend("Timbre a fermé le tube".into())),
        Err(e) => Err(AudioError::Backend(e.to_string())),
    };
    let (channels, rate) = match format {
        Ok(f) => f,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(())).is_err() || stop.load(Ordering::Relaxed) {
        return;
    }
    // Fil audio à la priorité MMCSS, comme la boucle de Windows.
    crate::platform::mmcss::elever_fil_audio();
    let mut mixer = Downmixer::new(channels, rate);
    let (mut buf, mut pending, mut samples) = (vec![0u8; READ_BYTES], Vec::new(), Vec::new());
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match reader.read(&mut buf) {
            Ok(n) if n > 0 => {
                decode(&mut pending, &buf[..n], &mut samples);
                // Trames entières seulement (un reste de voie attend le paquet suivant).
                let whole = samples.len() / channels * channels;
                if whole < samples.len() {
                    let rest: Vec<u8> = samples[whole..].iter().flat_map(|s| s.to_le_bytes()).collect();
                    pending.splice(0..0, rest);
                    samples.truncate(whole);
                }
                mixer.feed(&samples, &mut cb);
            }
            _ => break,
        }
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    // Timbre s'est fermé en plein partage : Windows prend le relais.
    match WindowsSound::start(target, cb) {
        Ok(r) => {
            let mut slot = fallback.lock().unwrap_or_else(|p| p.into_inner());
            if !stop.load(Ordering::Relaxed) {
                *slot = Some(r);
            }
        }
        Err(e) => *error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_asks_for_its_app_and_a_screen_for_everything_but_ferrocord() {
        assert_eq!(request_line(&Target::Include(1234)).as_deref(), Some("{\"version\":1,\"mode\":\"window\",\"pid\":1234}\n"));
        assert_eq!(request_line(&Target::Exclude(42)).as_deref(), Some("{\"version\":1,\"mode\":\"screen\",\"pid\":42}\n"));
        // Une sortie choisie dans les réglages reste captée par Windows.
        assert_eq!(request_line(&Target::Output("{0.0.0.00000000}.{x}".into())), None);
    }

    #[test]
    fn reads_timbres_answer() {
        assert_eq!(parse_header("{\"version\":1,\"rate\":48000,\"channels\":2}\n"), Ok((2, 48_000)));
        assert_eq!(parse_header("{\"version\":1,\"error\":\"un partage est déjà en cours\"}"), Err("un partage est déjà en cours".into()));
        assert!(parse_header("{\"version\":2,\"rate\":48000,\"channels\":2}").is_err());
        assert!(parse_header("{\"version\":1,\"rate\":0,\"channels\":2}").is_err());
        assert!(parse_header("{\"version\":1,\"rate\":48000,\"channels\":0}").is_err());
        assert!(parse_header("pas du json").is_err());
    }

    #[test]
    fn floats_cut_between_packets_are_kept() {
        let bytes: Vec<u8> = [0.5f32, -0.25].iter().flat_map(|f| f.to_le_bytes()).collect();
        let (mut pending, mut out) = (Vec::new(), Vec::new());
        decode(&mut pending, &bytes[..6], &mut out);
        assert_eq!(out, [0.5]);
        assert_eq!(pending.len(), 2);
        decode(&mut pending, &bytes[6..], &mut out);
        assert_eq!(out, [-0.25]);
        assert!(pending.is_empty());
    }
}
