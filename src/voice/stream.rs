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

/// Le son partagé part toujours : pas de porte, pas de traitement de la voix.
fn share_settings() -> Settings {
    let prefs = AudioPrefs { mode: InputMode::PushToTalk, noise_suppression: false, echo_cancellation: false, auto_gain: false, input_device: None, output_device: None, ..AudioPrefs::default() };
    Settings { muted: false, deafened: true, prefs, share: true, ..Default::default() }
}

/// Ouvre le son de la source partagée sur un fil à part (l'ouverture peut
/// prendre une seconde) ; la boucle du direct n'attend jamais dessus.
fn start_sound(s: &StreamStart, source_id: &str, net: &tmpsc::Sender<VoiceCtl>) -> Option<Task<Media>> {
    let source = super::video::source_of(source_id)?;
    let backend = s.opts.video.share_sound(&source)?;
    let (net, report) = (net.clone(), s.report.clone());
    let job = move || {
        let settings = share_settings();
        let shared = Arc::new(Shared::new(&settings, true));
        // Personne n'écoute « je parle » pour un partage.
        let (up, _) = tmpsc::unbounded_channel();
        let (m, err) = Media::open(backend.as_ref(), &settings.prefs, shared, net, up, &HashMap::new());
        if let Some(e) = err {
            report(VideoUp::Problem(vf::share_sound_failed(crate::i18n::language(), error_text(&e))));
        }
        m
    };
    Some(tokio::task::spawn_blocking(job))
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

pub(super) async fn run(s: StreamStart, mut rx: tmpsc::UnboundedReceiver<StreamMsg>) {
    let key = s.out.key.clone();
    let tile = Tile::Stream(key.clone());
    // Ce que je partage, si c'est mon direct ; change sans couper la connexion.
    let mut share = match &s.role {
        Role::Share { source_id, quality, audio } => Some((source_id.clone(), *quality, *audio)),
        Role::Watch { .. } => None,
    };
    let mut ready = false;
    let dave = DaveSession::new(s.params.user_id, s.params.dave_group_id()).ok().map(|d| Arc::new(Mutex::new(d)));
    let crypto: Box<dyn FrameCrypto> = match &dave {
        Some(d) => Box::new(SharedDave(d.clone())),
        None => Box::new(Passthrough),
    };
    let (net, mut net_rx) = voice::spawn_with(&tokio::runtime::Handle::current(), s.params.clone(), crypto, voice_config(&s.opts));
    let mut send_codec = crate::video::Codec::H264;
    let mut sending: Option<Sending> = None;
    let mut sound: Option<Media> = None;
    // Son en cours d'ouverture, et la source pour laquelle il a été demandé.
    let mut sound_opening: Option<Task<Media>> = None;
    let mut sound_src: Option<String> = None;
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
                if m.is_some() && want.is_some() && want == sound_src {
                    if let Some(old) = std::mem::replace(&mut sound, m) {
                        close_media(old);
                    }
                } else {
                    if let Some(m) = m {
                        close_media(m);
                    }
                    if let Some(src) = want.filter(|w| Some(w) != sound_src.as_ref()) {
                        sound_opening = start_sound(&s, &src, &net);
                        sound_src = Some(src);
                    }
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
                Some(NetEvent::VideoState { .. } | NetEvent::Speaking { .. } | NetEvent::Ping(_) | NetEvent::Step(_) | NetEvent::EndToEnd(_)) => {}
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
