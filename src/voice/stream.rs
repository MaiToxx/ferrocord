//! Tâche d'un direct (Go Live) : une connexion vocale à part
//! (`ConnKind::Stream`, DAVE sur le groupe du direct), ouverte après
//! STREAM_CREATE et STREAM_SERVER_UPDATE, la connexion de l'appel restant
//! ouverte à côté.
//! - Mon partage : capture de la source → encodeur → connexion, et le son
//!   de la source (si demandé) en Opus sur cette même connexion.
//! - Un direct regardé : réception seule ; images de son auteur → décodeur
//!   → tuile du direct ; son de l'auteur → fil de lecture de l'appel.

use super::call::{close_media, failure, joined, SharedDave, Task};
use super::media::{error_text, Media, PlayMsg, Shared};
use super::video::{voice_config, Receiving, Report, SendCfg, Sending};
use super::{Options, Player, Settings, Up, STREAM_AUDIO};
use crate::audio::engine::SHARE_BITRATE;
use crate::audio::io::AudioError;
use crate::i18n::table::video::f as vf;
use crate::net::voice::dave::DaveSession;
use crate::net::voice::e2ee::{FrameCrypto, Passthrough};
use crate::net::voice::{self, CloseReason, VoiceCtl, VoiceEvent as NetEvent, VoiceParams};
use crate::state::audio_prefs::{AudioPrefs, InputMode};
use crate::state::stream::StreamEvent;
use crate::state::video::{Tile, VideoSink};
use crate::state::video_link::VideoUp;
use crate::video::Quality;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::mpsc as tmpsc;

/// Images clés de rattrapage après l'arrivée de quelqu'un sur mon partage,
/// comptées depuis son arrivée. La première part tout de suite ; si elle
/// s'est perdue, ou est partie avant que la personne puisse la recevoir,
/// celles-ci lui évitent un chargement sans fin.
///
/// Jusqu'à la 0.1.51, une image clé partait en plus toutes les dix secondes
/// pendant tout le partage. Journal d'un partage en 1080p à 60 images/s :
/// 56 à 293 Ko chacune pour 16 Ko par image ordinaire, soit jusqu'à un tiers
/// de seconde de débit d'un coup, que ceux qui regardent reçoivent en
/// retard : un à-coup toutes les dix secondes. Le client officiel n'en
/// envoie que sur demande (PLI, FIR), et celui qui attend une image clé la
/// redemande ; l'encodeur en garde une par minute (`video::codec::mf`).
const CATCH_UP_KEYS: [std::time::Duration; 2] = [std::time::Duration::from_secs(2), std::time::Duration::from_secs(6)];

/// Attend l'instant `when` ; sans instant, n'aboutit jamais.
async fn at(when: Option<tokio::time::Instant>) {
    match when {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

/// Instant de la prochaine image clé de rattrapage : `(arrivée, rang)`.
fn catch_up_due(c: Option<(tokio::time::Instant, usize)>) -> Option<tokio::time::Instant> {
    c.and_then(|(t, i)| Some(t + *CATCH_UP_KEYS.get(i)?))
}

/// Ce que je fais de ce direct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Share { source_id: String, quality: Quality, audio: bool },
    Watch { owner: u64 },
}

/// Interface -> tâche du direct.
pub(super) enum StreamMsg {
    /// Qualité voulue de l'image de l'auteur (op 15, 0 à 100).
    Quality(u8),
    /// Mon partage change de source, de qualité ou de son : la connexion
    /// reste, seules la capture et l'encodage repartent (F23).
    Source { source_id: String, quality: Quality, audio: bool },
    Stop,
}

/// Vers l'interface : chaque envoi la réveille.
pub(super) struct StreamOut {
    pub generation: u64,
    pub key: String,
    pub tx: mpsc::Sender<(u64, Up)>,
    pub wake: super::Wake,
}

impl StreamOut {
    fn event(&self, event: StreamEvent) {
        if self.tx.send((self.generation, Up::Stream { key: self.key.clone(), event })).is_ok() {
            (self.wake)();
        }
    }

    fn ended(&self) {
        if self.tx.send((self.generation, Up::StreamEnded(self.key.clone()))).is_ok() {
            (self.wake)();
        }
    }
}

pub(super) struct StreamStart {
    pub params: VoiceParams,
    pub role: Role,
    pub opts: Options,
    pub sink: VideoSink,
    pub report: Report,
    pub player: Player,
    pub out: StreamOut,
}

/// Le son partagé part toujours : pas de porte, aucun étage de la voix (ni
/// bruit, écho, gain, ni passe-haut : `Shared::set` les coupe pour `share`),
/// encodeur musique stéréo au débit du partage.
fn share_settings() -> Settings {
    let prefs = AudioPrefs { mode: InputMode::PushToTalk, noise_suppression: false, echo_cancellation: false, auto_gain: false, input_device: None, output_device: None, ..AudioPrefs::default() };
    Settings { muted: false, deafened: true, prefs, share: true, bitrate: SHARE_BITRATE, ..Default::default() }
}

/// Ouvre le son de la source partagée sur un fil à part (l'ouverture peut
/// prendre une seconde) ; la boucle du direct n'attend jamais dessus.
fn start_sound(s: &StreamStart, source_id: &str, net: &tmpsc::Sender<VoiceCtl>) -> Option<Task<(Media, Option<AudioError>)>> {
    let source = super::video::source_of(source_id)?;
    let backend = s.opts.video.share_sound(&source)?;
    let net = net.clone();
    let job = move || {
        let settings = share_settings();
        let shared = Arc::new(Shared::new(&settings, true));
        // Personne n'écoute « je parle » pour un partage.
        let (up, _) = tmpsc::unbounded_channel();
        // L'erreur d'ouverture est dite par la boucle du direct (une seule fois, avec réouverture).
        Media::open(backend.as_ref(), &settings.prefs, shared, net, up, &HashMap::new())
    };
    Some(tokio::task::spawn_blocking(job))
}

/// Attente avant de rouvrir le son d'un partage tombé en panne : 2, 4, 8, 16
/// puis 30 s au plus. `failures` : pannes de suite avant celle-ci (0 pour la première).
fn sound_retry_delay(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((2u64 << failures.min(4)).min(30))
}

/// Son stable depuis ce délai : le compte des pannes repart de zéro.
const SOUND_CALM: std::time::Duration = std::time::Duration::from_secs(60);

/// Suivi du son de mon partage : panne dite une seule fois, réouverture avec
/// un recul qui grandit, compte remis à zéro quand le son tient.
#[derive(Default)]
struct SoundWatch {
    failures: u32,
    reported: bool,
    /// Prochaine réouverture voulue.
    due: Option<tokio::time::Instant>,
    /// Depuis quand le son tourne sans erreur.
    calm_since: Option<tokio::time::Instant>,
}

impl SoundWatch {
    /// Une panne : programme la réouverture ; vrai s'il faut la dire (la première seulement).
    fn failed(&mut self, now: tokio::time::Instant) -> bool {
        let first = !self.reported;
        self.reported = true;
        self.calm_since = None;
        self.due = Some(now + sound_retry_delay(self.failures));
        self.failures = self.failures.saturating_add(1);
        first
    }

    /// Un son vient d'être ouvert sans erreur.
    fn opened(&mut self, now: tokio::time::Instant) {
        self.calm_since = Some(now);
    }

    /// Relevé périodique sans erreur : le compte repart si le son tient depuis assez longtemps.
    fn healthy(&mut self, now: tokio::time::Instant) {
        if self.calm_since.is_some_and(|t| now.saturating_duration_since(t) >= SOUND_CALM) {
            self.failures = 0;
            self.reported = false;
        }
    }

    /// Nouvelle source ou son coupé puis remis : tout repart de zéro.
    fn reset(&mut self) {
        *self = SoundWatch::default();
    }
}

/// Décision au retour de l'ouverture du son.
enum Opening {
    /// Son ouvert et sain : à garder.
    Keep(Media),
    /// Ouverture ratée : `dead` est à fermer, `sound` reste vide pour que la
    /// réouverture programmée parte ; `say` : texte à dire (la première fois seulement).
    Failed { dead: Media, say: Option<String> },
}

fn judge_opening(m: Media, err: Option<AudioError>, watch: &mut SoundWatch, now: tokio::time::Instant) -> Opening {
    if err.is_none() && m.is_open() {
        watch.opened(now);
        return Opening::Keep(m);
    }
    let say = watch.failed(now).then(|| err.as_ref().map_or_else(String::new, error_text));
    Opening::Failed { dead: m, say }
}

/// Lance la capture et l'encodage de mon partage.
fn start_sending(s: &StreamStart, source_id: &str, quality: Quality, codec: crate::video::Codec, tile: &Tile, net: &tmpsc::Sender<VoiceCtl>) -> Sending {
    Sending::start(SendCfg {
        backend: s.opts.video.clone(),
        source: Some(source_id.to_string()),
        quality,
        screen: true,
        codec,
        tile: tile.clone(),
        sink: s.sink.clone(),
        net: net.clone(),
        announce: None,
        report: s.report.clone(),
        fail: VideoUp::ShareFailed,
    })
}

pub(super) async fn run(s: StreamStart, rx: tmpsc::UnboundedReceiver<StreamMsg>) {
    let dave = DaveSession::new(s.params.user_id, s.params.dave_group_id()).ok().map(|d| Arc::new(Mutex::new(d)));
    let crypto: Box<dyn FrameCrypto> = match &dave {
        Some(d) => Box::new(SharedDave(d.clone())),
        None => Box::new(Passthrough),
    };
    let (net, net_rx) = voice::spawn_with(&tokio::runtime::Handle::current(), s.params.clone(), crypto, voice_config(&s.opts));
    run_with(s, rx, net, net_rx).await;
}

/// Boucle du direct, une fois la connexion lancée : les essais lui donnent
/// leurs propres files à la place de la connexion.
async fn run_with(s: StreamStart, mut rx: tmpsc::UnboundedReceiver<StreamMsg>, net: tmpsc::Sender<VoiceCtl>, mut net_rx: tmpsc::Receiver<NetEvent>) {
    let key = s.out.key.clone();
    let tile = Tile::Stream(key.clone());
    // Ce que je partage, si c'est mon direct ; change sans couper la connexion.
    let mut share = match &s.role {
        Role::Share { source_id, quality, audio } => Some((source_id.clone(), *quality, *audio)),
        Role::Watch { .. } => None,
    };
    let mut ready = false;
    let mut send_codec = crate::video::Codec::H264;
    let mut sending: Option<Sending> = None;
    let mut sound: Option<Media> = None;
    // Son en cours d'ouverture, et la source pour laquelle il a été demandé.
    let mut sound_opening: Option<Task<(Media, Option<AudioError>)>> = None;
    let mut sound_src: Option<String> = None;
    // Panne du son partagé : relevée à chaque `device_check`, rouverte avec recul.
    let mut watch = SoundWatch::default();
    let mut sound_check = tokio::time::interval(s.opts.device_check);
    sound_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Qualité demandée pas encore partie.
    let mut wants: Option<Vec<(u64, u8)>> = None;
    // Direct regardé : son et image synchronisés par les rapports d'émetteur (`FERROCORD_SYNC=0` : image montrée à son arrivée).
    let presence = if matches!(s.role, Role::Watch { .. }) { super::sync::Presence::new() } else { None };
    let mut receiving = Receiving::new(s.opts.video.clone(), s.sink.clone(), net.clone(), s.report.clone()).with_presence(presence.clone());
    // Dernière arrivée sur mon partage et rang de la prochaine image clé de
    // rattrapage ([`CATCH_UP_KEYS`]) ; rien hors de ces arrivées.
    let mut catch_up: Option<(tokio::time::Instant, usize)> = None;
    // Trou d'envoi signalé par la connexion : un partage relancé le garde.
    let mut held = false;
    loop {
        tokio::select! {
            m = joined(&mut sound_opening) => {
                // Le partage a pu changer pendant l'ouverture : son gardé
                // seulement s'il est encore voulu pour cette source.
                let want = share.as_ref().filter(|(_, _, audio)| *audio).map(|(src, _, _)| src.clone());
                let (m, err) = m.unzip();
                let err = err.flatten();
                let wanted = want.is_some() && want == sound_src;
                match m {
                  Some(m) if wanted => {
                    let now = tokio::time::Instant::now();
                    // Ouverture ratée (aucun périphérique) : dite une fois, son non gardé,
                    // réouverture programmée par `watch` (la branche `watch.due` veut `sound` vide).
                    let m = match judge_opening(m, err, &mut watch, now) {
                        Opening::Keep(m) => Some(m),
                        Opening::Failed { dead, say } => {
                            if let Some(why) = say {
                                (s.report)(VideoUp::Problem(vf::share_sound_failed(crate::i18n::language(), why)));
                            }
                            close_media(dead);
                            None
                        }
                    };
                    if let Some(old) = std::mem::replace(&mut sound, m) {
                        close_media(old);
                    }
                  }
                  m => {
                    if let Some(m) = m {
                        close_media(m);
                    }
                    if let Some(src) = want.filter(|w| Some(w) != sound_src.as_ref()) {
                        sound_opening = start_sound(&s, &src, &net);
                        sound_src = Some(src);
                    }
                  }
                }
            }
            // Le son du partage a signalé une panne (service audio redémarré, boucle
            // arrêtée) : une fois dite, il est fermé et rouvert avec un recul.
            _ = sound_check.tick(), if sound.is_some() => {
                let now = tokio::time::Instant::now();
                match sound.as_ref().and_then(Media::take_error) {
                    Some(e) => {
                        crate::sharelog::line(format_args!("direct : son du partage en panne, réouverture programmée"));
                        if watch.failed(now) {
                            (s.report)(VideoUp::Problem(vf::share_sound_failed(crate::i18n::language(), error_text(&e))));
                        }
                        if let Some(m) = sound.take() {
                            close_media(m);
                        }
                    }
                    None => watch.healthy(now),
                }
            }
            _ = at(watch.due), if watch.due.is_some() && sound.is_none() && sound_opening.is_none() => {
                watch.due = None;
                if let Some(src) = share.as_ref().filter(|(_, _, audio)| *audio).map(|(src, _, _)| src.clone()) {
                    crate::sharelog::line(format_args!("direct : réouverture du son du partage"));
                    sound_opening = start_sound(&s, &src, &net);
                    sound_src = Some(src);
                }
            }
            // Jamais d'attente sur la file de la connexion sans continuer à la lire.
            p = net.reserve(), if wants.is_some() => {
                if let (Ok(p), Some(w)) = (p, wants.take()) {
                    p.send(VoiceCtl::SinkWants(w));
                }
            }
            _ = at(catch_up_due(catch_up)), if sending.is_some() => {
                if let Some(v) = &sending {
                    v.keyframe();
                }
                catch_up = catch_up.map(|(t, i)| (t, i + 1)).filter(|c| catch_up_due(Some(*c)).is_some());
            }
            e = net_rx.recv() => match e {
                Some(NetEvent::Ready { .. }) => {
                    crate::sharelog::line(format_args!("direct : connexion prête"));
                    s.out.event(StreamEvent::Connected { key: key.clone() });
                    ready = true;
                    if let Some((source_id, quality, audio)) = &share
                        && sending.is_none()
                    {
                        sending = Some(start_sending(&s, source_id, *quality, send_codec, &tile, &net));
                        if held && let Some(v) = &sending {
                            v.hold(true);
                        }
                        if *audio && sound_opening.is_none() {
                            sound_opening = start_sound(&s, source_id, &net);
                            sound_src = Some(source_id.clone());
                        }
                    }
                }
                Some(NetEvent::SendCodec(c)) => {
                    crate::sharelog::line(format_args!("direct : codec d'envoi {}", c.name()));
                    send_codec = c;
                    if let Some(v) = &sending {
                        v.set_codec(c);
                    }
                }
                Some(NetEvent::KeyframeRequested) => {
                    if let Some(v) = &sending {
                        v.keyframe();
                    }
                }
                Some(NetEvent::KeyframeNow) => {
                    if let Some(v) = &sending {
                        v.keyframe_now();
                    }
                }
                // Pas de clé de bout en bout avant le premier spectateur : l'encodeur
                // ne produit rien d'inutile, et sert une image clé dès que la clé est là.
                Some(NetEvent::VideoHeld(on)) => {
                    held = on;
                    if let Some(v) = &sending {
                        v.hold(on);
                    }
                }
                Some(NetEvent::VideoLoss(n)) => {
                    if let Some(v) = &sending {
                        v.lost(n);
                    }
                }
                Some(NetEvent::Video { user_id, frame }) => {
                    if s.role == (Role::Watch { owner: user_id }) {
                        receiving.frame(user_id, tile.clone(), frame);
                    }
                }
                Some(NetEvent::Audio { user_id, seq, timestamp, opus }) => {
                    if s.role == (Role::Watch { owner: user_id })
                        && let Some(p) = s.player.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()
                    {
                        let user_id = user_id | STREAM_AUDIO;
                        let _ = p.send(match &presence {
                            Some(pr) => PlayMsg::Synced { user_id, seq, ts: timestamp, opus, clock: pr.clock.clone() },
                            None => PlayMsg::Packet { user_id, seq, opus },
                        });
                    }
                }
                Some(NetEvent::SenderReport { user_id, video, ntp, rtp, valid }) => {
                    if s.role == (Role::Watch { owner: user_id })
                        && let Some(p) = &presence
                    {
                        p.report(video, ntp, rtp, valid, std::time::Instant::now());
                    }
                }
                Some(NetEvent::VideoState { user_id, active: false }) | Some(NetEvent::UserLeft(user_id)) => receiving.stop(user_id),
                // Quelqu'un arrive sur mon direct : une image clé tout de suite.
                Some(NetEvent::UserJoined(_)) => {
                    crate::sharelog::line(format_args!("direct : quelqu'un arrive"));
                    if let Some(v) = &sending {
                        v.keyframe();
                        catch_up = Some((tokio::time::Instant::now(), 0));
                    }
                }
                // Le chiffrement du direct n'est pas affiché : seul celui de l'appel l'est.
                Some(NetEvent::VideoState { .. } | NetEvent::Speaking { .. } | NetEvent::Priority { .. } | NetEvent::Ping(_) | NetEvent::AudioLoss(_) | NetEvent::Step(_) | NetEvent::EndToEnd(_)) => {}
                // Le direct garde son état « connecté » pendant une reprise ; le journal seul le dit.
                Some(NetEvent::Reconnecting) => {
                    crate::sharelog::line(format_args!("direct : coupure, reprise en cours"));
                    // Les repères de synchronisation repartent à la reprise.
                    if let Some(p) = &presence {
                        p.restart();
                    }
                }
                Some(NetEvent::Resumed) => {
                    crate::sharelog::line(format_args!("direct : reprise réussie"));
                    if let Some(p) = &presence {
                        p.restart();
                    }
                }
                Some(NetEvent::Closed(r)) => {
                    crate::sharelog::line(format_args!("direct : connexion fermée ({r:?})"));
                    match r {
                        CloseReason::Requested => {}
                        CloseReason::Disconnected(_) | CloseReason::SessionExpired(_) => s.out.event(StreamEvent::Closed { key: key.clone() }),
                        r => {
                            if let Some(why) = failure(r) {
                                s.out.event(StreamEvent::Failed { key: key.clone(), why: vf::stream_failed(crate::i18n::language(), why) });
                            }
                        }
                    }
                    break;
                }
                None => break,
            },
            m = rx.recv() => match m {
                None | Some(StreamMsg::Stop) => {
                    drop(sending.take());
                    let _ = net.try_send(VoiceCtl::Disconnect);
                    break;
                }
                Some(StreamMsg::Source { source_id, quality, audio }) => {
                    let Some(old) = share.replace((source_id.clone(), quality, audio)) else { continue };
                    // Pas encore connecté : la nouvelle source partira à la connexion.
                    if !ready {
                        continue;
                    }
                    if old.0 != source_id || old.1 != quality {
                        if let Some(v) = &sending {
                            // Le fil d'envoi ouvre la nouvelle capture à côté de l'ancienne
                            // et bascule à sa première image : même horloge, une image clé,
                            // aucun trou chez ceux qui regardent.
                            v.switch(&source_id, quality);
                        } else {
                            sending = Some(start_sending(&s, &source_id, quality, send_codec, &tile, &net));
                            if held && let Some(v) = &sending {
                                v.hold(true);
                            }
                        }
                    }
                    if old.0 != source_id || old.2 != audio {
                        watch.reset();
                        if let Some(m) = sound.take() {
                            close_media(m);
                        }
                        // Une ouverture en cours se termine d'abord, puis s'ajuste (voir plus haut).
                        if audio && sound_opening.is_none() {
                            sound_opening = start_sound(&s, &source_id, &net);
                            sound_src = Some(source_id.clone());
                        }
                    }
                }
                Some(StreamMsg::Quality(q)) => {
                    if let Role::Watch { owner } = s.role {
                        wants = Some(vec![(owner, q)]);
                    }
                }
            },
        }
    }
    drop(sending);
    drop(receiving);
    if let Some(m) = sound {
        close_media(m);
    }
    s.out.ended();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::io::{CaptureFn, PlaybackFn};
    use crate::voice::AudioBackend;
    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn the_share_settings_are_a_music_stream_without_the_microphone_rules() {
        let s = share_settings();
        assert!(s.share && !s.muted);
        assert_eq!(s.bitrate, SHARE_BITRATE);
        assert_eq!(s.prefs.mode, InputMode::PushToTalk);
    }

    #[test]
    fn the_sound_is_reopened_after_2_4_8_16_then_30_seconds() {
        let secs: Vec<u64> = (0..7).map(|n| sound_retry_delay(n).as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(sound_retry_delay(u32::MAX).as_secs(), 30);
    }

    /// Une panne est dite une seule fois, mais chacune programme sa réouverture
    /// avec un recul qui grandit ; un son qui tient remet le compte à zéro.
    #[test]
    fn a_failure_is_told_once_and_reopened_with_a_growing_delay() {
        let t0 = Instant::now();
        let mut w = SoundWatch::default();
        assert!(w.failed(t0), "la première panne est dite");
        assert_eq!(w.due, Some(t0 + Duration::from_secs(2)));
        assert!(!w.failed(t0 + Duration::from_secs(2)), "pas de second message");
        assert_eq!(w.due, Some(t0 + Duration::from_secs(2) + Duration::from_secs(4)));
        // Rouvert, puis stable plus d'une minute : le recul repart de 2 s.
        let t1 = t0 + Duration::from_secs(10);
        w.opened(t1);
        w.healthy(t1 + Duration::from_secs(30));
        assert_eq!(w.failures, 2, "pas encore assez calme");
        w.healthy(t1 + SOUND_CALM);
        assert_eq!(w.failures, 0);
        assert!(w.failed(t1 + SOUND_CALM), "une nouvelle panne après un long calme est dite");
        // Une nouvelle source recommence aussi à dire la panne.
        w.reset();
        assert!(w.failed(t1));
    }

    /// Un flux qui tombe en panne après l'ouverture : l'erreur est relevée par
    /// le même chemin que dans la boucle (`Media::take_error`), une fois, et
    /// déclenche le message puis la réouverture.
    #[test]
    fn a_stream_that_fails_after_opening_gives_a_message_then_a_reopening() {
        /// Sain à l'ouverture, en panne au relevé suivant, puis plus rien à dire.
        struct Dies(std::sync::atomic::AtomicU8);
        impl crate::voice::AudioStreams for Dies {
            fn take_error(&self) -> Option<AudioError> {
                (self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1).then(|| AudioError::Backend("service audio arrêté".into()))
            }
        }
        struct Fake;
        impl AudioBackend for Fake {
            fn open(&self, _: Option<&str>, _: Option<&str>, _: CaptureFn, _: PlaybackFn) -> Result<Box<dyn crate::voice::AudioStreams>, AudioError> {
                Ok(Box::new(Dies(Default::default())))
            }
        }
        let settings = share_settings();
        let shared = Arc::new(Shared::new(&settings, true));
        let (net, _net_rx) = tmpsc::channel(8);
        let (up, _) = tmpsc::unbounded_channel();
        let (m, err) = Media::open(&Fake, &settings.prefs, shared, net, up, &HashMap::new());
        assert!(m.is_open());
        assert_eq!(err, None, "sain à l'ouverture");
        let mut w = SoundWatch::default();
        let t = Instant::now();
        let e = m.take_error().expect("la panne est relevée");
        assert!(w.failed(t), "le message part");
        assert_eq!(w.due, Some(t + Duration::from_secs(2)), "et la réouverture est programmée");
        assert!(!error_text(&e).is_empty());
        assert_eq!(m.take_error(), None, "relevée une seule fois");
    }

    /// Ouverture ratée : le son n'est pas gardé, la réouverture est due à 2 s,
    /// puis une seconde ouverture ratée la repousse à 4 s sans second message.
    #[test]
    fn a_failed_opening_is_not_kept_and_is_reopened_later() {
        struct NoDevice;
        impl AudioBackend for NoDevice {
            fn open(&self, _: Option<&str>, _: Option<&str>, _: CaptureFn, _: PlaybackFn) -> Result<Box<dyn crate::voice::AudioStreams>, AudioError> {
                Err(AudioError::Backend("aucun périphérique".into()))
            }
        }
        let open = || {
            let settings = share_settings();
            let shared = Arc::new(Shared::new(&settings, true));
            let (net, _net_rx) = tmpsc::channel(8);
            let (up, _) = tmpsc::unbounded_channel();
            Media::open(&NoDevice, &settings.prefs, shared, net, up, &HashMap::new())
        };
        let mut w = SoundWatch::default();
        let t = Instant::now();
        let (m, err) = open();
        match judge_opening(m, err, &mut w, t) {
            Opening::Failed { say, .. } => assert!(say.is_some(), "dit une fois"),
            Opening::Keep(_) => panic!("un son mort ne doit pas être gardé"),
        }
        assert_eq!(w.due, Some(t + Duration::from_secs(2)));
        let t2 = t + Duration::from_secs(2);
        let (m, err) = open();
        match judge_opening(m, err, &mut w, t2) {
            Opening::Failed { say, .. } => assert!(say.is_none(), "pas de second message"),
            Opening::Keep(_) => panic!("un son mort ne doit pas être gardé"),
        }
        assert_eq!(w.due, Some(t2 + Duration::from_secs(4)));
    }

    // ---- Essais par la vraie boucle du direct (minuteries tokio en pause) ----

    /// Fond audio d'essai : les premières ouvertures échouent selon `script`
    /// (vrai : échec), les suivantes réussissent ; avec `dies`, la première
    /// ouverture réussie tombe en panne à son premier relevé. Chaque ouverture est notée.
    struct Scripted {
        script: Mutex<Vec<bool>>,
        dies: std::sync::atomic::AtomicBool,
        opened: Mutex<Vec<Instant>>,
    }

    /// Flux sain, ou en panne une seule fois à son premier relevé.
    struct Stream(std::sync::atomic::AtomicBool);

    impl crate::voice::AudioStreams for Stream {
        fn take_error(&self) -> Option<AudioError> {
            self.0.swap(false, std::sync::atomic::Ordering::SeqCst).then(|| AudioError::Backend("service audio arrêté".into()))
        }
    }

    impl AudioBackend for Scripted {
        fn open(&self, _: Option<&str>, _: Option<&str>, _: CaptureFn, _: PlaybackFn) -> Result<Box<dyn crate::voice::AudioStreams>, AudioError> {
            self.opened.lock().unwrap().push(Instant::now());
            let fail = {
                let mut script = self.script.lock().unwrap();
                !script.is_empty() && script.remove(0)
            };
            if fail {
                return Err(AudioError::Backend("service audio arrêté".into()));
            }
            Ok(Box::new(Stream(std::sync::atomic::AtomicBool::new(self.dies.swap(false, std::sync::atomic::Ordering::SeqCst)))))
        }
    }

    struct Screen(Arc<Scripted>);

    struct Alive;

    impl crate::voice::Capturing for Alive {
        fn ended(&self) -> bool {
            false
        }
    }

    impl crate::voice::VideoBackend for Screen {
        fn cameras(&self) -> Vec<crate::video::capture::Source> {
            Vec::new()
        }
        fn open(&self, _: &crate::video::capture::Source, _: Quality, _: Box<dyn FnMut(crate::video::Frame) + Send>) -> Result<Box<dyn crate::voice::Capturing>, crate::video::capture::CaptureError> {
            Ok(Box::new(Alive))
        }
        fn encoder(&self, _: crate::video::Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn crate::video::codec::Encoder>> {
            None
        }
        fn decoder(&self, _: crate::video::Codec) -> Option<Box<dyn crate::video::codec::Decoder>> {
            None
        }
        fn share_sound(&self, _: &crate::video::capture::Source) -> Option<Arc<dyn AudioBackend>> {
            Some(self.0.clone())
        }
    }

    struct Running {
        audio: Arc<Scripted>,
        told: Arc<Mutex<Vec<VideoUp>>>,
        msg_tx: tmpsc::UnboundedSender<StreamMsg>,
        task: tokio::task::JoinHandle<()>,
        // Gardés ouverts : fermés, la boucle s'arrêterait.
        _ev_tx: tmpsc::Sender<NetEvent>,
        _net_rx: tmpsc::Receiver<VoiceCtl>,
    }

    /// Lance la boucle d'un partage avec son et lui dit « connexion prête ».
    async fn start_share(script: Vec<bool>, dies: bool) -> Running {
        let audio = Arc::new(Scripted { script: Mutex::new(script), dies: dies.into(), opened: Mutex::new(Vec::new()) });
        let told = Arc::new(Mutex::new(Vec::new()));
        let told2 = told.clone();
        let opts = Options { voice: Default::default(), backend: Arc::new(crate::voice::Devices), video: Arc::new(Screen(audio.clone())), join_timeout: Duration::from_secs(10), device_check: Duration::from_secs(1) };
        let (tx, _events) = mpsc::channel();
        let s = StreamStart {
            params: VoiceParams { guild_id: Some(1), channel_id: 2, user_id: 3, session_id: "s".into(), endpoint: "x".into(), token: voice::Secret::new("t".into()), kind: Default::default() },
            role: Role::Share { source_id: "screen:1".into(), quality: Quality::HD_30, audio: true },
            opts,
            sink: VideoSink::default(),
            report: Arc::new(move |u| told2.lock().unwrap().push(u)),
            player: Default::default(),
            out: StreamOut { generation: 1, key: "guild:1:2:3".into(), tx, wake: Arc::new(|| {}) },
        };
        let (net, net_rx) = tmpsc::channel(64);
        let (ev_tx, ev_rx) = tmpsc::channel(8);
        let (msg_tx, msg_rx) = tmpsc::unbounded_channel();
        let task = tokio::spawn(run_with(s, msg_rx, net, ev_rx));
        ev_tx.send(NetEvent::Ready { ssrc: 1 }).await.unwrap();
        Running { audio, told, msg_tx, task, _ev_tx: ev_tx, _net_rx: net_rx }
    }

    impl Running {
        fn problems(&self) -> usize {
            self.told.lock().unwrap().iter().filter(|u| matches!(u, VideoUp::Problem(_))).count()
        }
        fn opened(&self) -> Vec<Instant> {
            self.audio.opened.lock().unwrap().clone()
        }
        async fn stop(self) {
            self.msg_tx.send(StreamMsg::Stop).unwrap();
            self.task.await.unwrap();
        }
    }

    /// Ouverture ratée deux fois de suite (service audio arrêté) : le problème
    /// est dit une seule fois, le son est rouvert à 2 s puis 4 s plus tard, et
    /// la troisième ouverture le rend.
    #[tokio::test(start_paused = true)]
    async fn a_failed_opening_is_told_once_and_retried_after_2_then_4_seconds() {
        let run = start_share(vec![true, true], false).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        let opened = run.opened();
        assert_eq!(opened.len(), 3, "trois ouvertures : deux ratées, une réussie");
        let (g1, g2) = (opened[1] - opened[0], opened[2] - opened[1]);
        assert!(g1 >= Duration::from_secs(2) && g1 < Duration::from_secs(3), "premier écart {g1:?}");
        assert!(g2 >= Duration::from_secs(4) && g2 < Duration::from_secs(5), "second écart {g2:?}");
        assert_eq!(run.problems(), 1, "le problème n'est dit qu'une fois");
        // Le son rouvert est gardé : plus aucune ouverture ensuite.
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(run.opened().len(), 3);
        run.stop().await;
    }

    /// Flux qui tombe en panne après l'ouverture : le relevé périodique le dit
    /// une fois, ferme le son et le rouvre 2 s plus tard.
    #[tokio::test(start_paused = true)]
    async fn a_stream_failing_after_opening_is_told_once_and_reopened() {
        let run = start_share(Vec::new(), true).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        let opened = run.opened();
        assert_eq!(opened.len(), 2, "ouvert, tombé en panne, rouvert");
        assert!(opened[1] - opened[0] >= Duration::from_secs(2), "recul de 2 s");
        assert_eq!(run.problems(), 1);
        run.stop().await;
    }
}
