//! Lien entre l'interface et la vidéo de l'orchestrateur (lot M5,
//! `crate::voice`). Comme pour le vocal (`voice_link`), l'interface décrit
//! à chaque passe ce qu'elle veut ([`VideoWant`], lu dans le magasin) et
//! relève ce qui s'est passé ([`VideoUp`]) : connexions des directs, et
//! pannes de capture ou de codec à afficher.

use super::stream::{parse_key, StreamConnState, StreamEvent};
use super::video::VideoSink;
use super::voice::Secret;
use super::Store;
use crate::video::Quality;

/// Ce qu'il faut pour ouvrir la connexion d'un direct (STREAM_CREATE et
/// STREAM_SERVER_UPDATE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamTarget<'a> {
    /// `rtc_server_id` : tient lieu de serveur dans l'Identify.
    pub server_id: u64,
    /// `rtc_channel_id`, sinon le salon de la clé.
    pub channel_id: u64,
    pub endpoint: &'a str,
    pub token: &'a Secret,
    pub session_id: &'a str,
}

/// Que doit faire la connexion d'un direct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamWant<'a> {
    /// Discord n'a pas (ou plus) donné de serveur, ou échec affiché : rien ne tourne.
    Wait,
    /// Ouvrir (ou rouvrir si autre chose).
    Open(StreamTarget<'a>),
    /// Connexion établie : la garder.
    Keep,
}

/// Mon partage d'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareWant<'a> {
    pub key: &'a str,
    pub source_id: &'a str,
    pub quality: Quality,
    pub audio: bool,
    pub conn: StreamWant<'a>,
}

/// Un direct que je regarde.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchWant<'a> {
    pub key: &'a str,
    pub owner: u64,
    pub conn: StreamWant<'a>,
}

/// Ce que l'interface veut de la vidéo, à cette passe.
#[derive(Clone)]
pub struct VideoWant<'a> {
    /// Moi (`None` avant READY) : les directs se connectent en mon nom.
    pub user_id: Option<u64>,
    /// Ma caméra : `Some(None)` = la caméra par défaut.
    pub camera: Option<Option<&'a str>>,
    /// Personnes de mon salon (moi exclu) dont la caméra est allumée.
    pub cameras: Vec<u64>,
    pub share: Option<ShareWant<'a>>,
    pub watch: Vec<WatchWant<'a>>,
    /// Images vers les tuiles, et taille affichée de chacune.
    pub sink: &'a VideoSink,
}

/// Ce que mon partage envoie vraiment, mesuré sur les dernières secondes :
/// montré sous « Vous partagez » (un partage flou chez ceux qui regardent
/// sans rien qui dise pourquoi, constaté par l'utilisateur, 0.1.27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendStats {
    pub width: u32,
    pub height: u32,
    /// Images réellement encodées par seconde.
    pub fps: u32,
    /// Débit réellement produit, en kilobits par seconde.
    pub kbps: u32,
    /// Encodeur logiciel (celui de la carte graphique absent ou en panne).
    pub software: bool,
    /// Codec négocié avec Discord (« H264 », « VP8 »).
    pub codec: &'static str,
    /// Nom de l'encodeur (« NVIDIA H.264 Encoder MFT ») ; vide s'il n'en a pas.
    pub encoder: &'static str,
    /// Images perdues parce que la connexion n'a pas suivi.
    pub lost: u32,
    /// Paquets que ceux qui regardent ont redemandés, en pourcentage.
    pub network_loss: u32,
    /// Débit baissé à cause de ces pertes.
    pub reduced: bool,
}

/// Vidéo -> interface.
#[derive(Debug)]
pub enum VideoUp {
    /// Mesure périodique de mon partage.
    ShareStats(SendStats),
    /// Connexion d'un direct : `Connected`, `Failed`, `Closed`.
    Stream(StreamEvent),
    /// La caméra n'a pas pu tourner (message à afficher) : elle est éteinte.
    CameraFailed(String),
    /// Le partage n'a pas pu tourner (message à afficher) : il est arrêté.
    ShareFailed(String),
    /// À signaler sans rien arrêter (définition réduite, codec absent…).
    Problem(String),
    /// Le changement de source ou de qualité de mon partage a échoué (message à
    /// afficher) : l'ancienne capture continue. `wanted` : ce qui était demandé ;
    /// `kept` : ce qui est resté en service (identifiant, qualité).
    SwitchFailed { why: String, wanted: (String, Quality), kept: (String, Quality) },
    /// Image JPEG de la dernière image encodée de mon partage, à envoyer comme
    /// aperçu de mon direct (une toutes les 5 minutes, voir `voice::video`).
    PreviewImage(Vec<u8>),
}

/// Qualité à demander (op 15, 0 à 100) pour une tuile affichée à cette
/// définition : 0 hors champ, 100 au-delà de 720p, 50 en dessous.
pub fn sink_quality((w, h): (u32, u32)) -> u8 {
    match (w, h) {
        (0, _) | (_, 0) => 0,
        (w, h) if w >= 1280 || h >= 720 => 100,
        _ => 50,
    }
}

impl Store {
    fn stream_want(&self, key: &str) -> StreamWant<'_> {
        let Some(c) = self.stream.get(key) else { return StreamWant::Wait };
        match &c.state {
            StreamConnState::Connected => StreamWant::Keep,
            StreamConnState::Connecting { endpoint, token, rtc_server_id } => {
                let channel = c.rtc_channel_id.or_else(|| parse_key(key).map(|p| p.channel_id));
                match (channel, self.voice.session_id()) {
                    (Some(channel_id), Some(session_id)) => StreamWant::Open(StreamTarget { server_id: *rtc_server_id, channel_id, endpoint, token, session_id }),
                    _ => StreamWant::Wait,
                }
            }
            StreamConnState::Requested | StreamConnState::Failed(_) => StreamWant::Wait,
        }
    }

    /// Ce que la vidéo doit faire, d'après le magasin.
    pub fn video_want(&self) -> VideoWant<'_> {
        let v = &self.video;
        let me = self.me.as_ref().map(|u| u.id);
        let my = self.voice.me;
        let camera = (v.camera && my.is_some()).then_some(v.camera_source.as_deref());
        let cameras = match my {
            Some(m) => self.voice.members(m.channel_id).filter(|s| s.self_video && Some(s.user_id) != me).map(|s| s.user_id).collect(),
            None => Vec::new(),
        };
        let share = v.share.as_ref().map(|s| ShareWant { key: &s.key, source_id: &s.source_id, quality: s.quality, audio: s.audio, conn: self.stream_want(&s.key) });
        let watch = v.watched().iter().filter_map(|k| Some(WatchWant { key: k, owner: parse_key(k)?.owner, conn: self.stream_want(k) })).collect();
        VideoWant { user_id: me, camera, cameras, share, watch, sink: &v.sink }
    }

    /// Applique ce que la vidéo a donné ; rend le message à afficher.
    pub fn apply_video_up(&mut self, u: VideoUp) -> Option<String> {
        match u {
            // Échec de la connexion d'un direct : la tâche s'est arrêtée, rien ne la
            // relancera. Le direct est retiré (op 19 dans les deux cas : mon partage, direct regardé) et le texte
            // rendu ; sinon il restait annoncé sans rien qui le dise.
            VideoUp::Stream(StreamEvent::Failed { key, why }) => {
                if self.video.share.as_ref().is_some_and(|s| s.key == key) {
                    self.video_stop_share();
                    Some(why)
                } else if self.video.watching(&key) {
                    self.video_stop_watching(&key);
                    Some(why)
                } else {
                    None
                }
            }
            VideoUp::Stream(e) => {
                self.apply_stream(e);
                None
            }
            VideoUp::CameraFailed(why) => {
                self.video_set_camera(false);
                Some(why)
            }
            VideoUp::ShareFailed(why) => {
                self.video_stop_share();
                Some(why)
            }
            VideoUp::Problem(why) => Some(why),
            VideoUp::SwitchFailed { why, wanted, kept } => {
                self.video_revert_share((&wanted.0, wanted.1), (&kept.0, kept.1));
                Some(why)
            }
            VideoUp::ShareStats(st) => {
                if let Some(sh) = self.video.share.as_mut() {
                    sh.stats = Some(st);
                }
                None
            }
            VideoUp::PreviewImage(jpeg) => {
                self.video_upload_preview(jpeg);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::{Avatar, User};
    use crate::state::stream::stream_key;
    use crate::state::voice::{VoiceEvent, VoiceState};
    use crate::state::Event;

    const ME: u64 = 1;
    const BOB: u64 = 2;
    const G: u64 = 100;
    const VOC: u64 = 501;

    fn store() -> Store {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::default_for(ME) }, guilds: vec![], dms: vec![] });
        let st = |user_id, video, stream| VoiceState { user_id, guild_id: Some(G), channel_id: VOC, self_video: video, self_stream: stream, ..Default::default() };
        s.apply(Event::Voice(VoiceEvent::States(vec![st(BOB, true, true)])));
        s.voice.me = Some(crate::state::voice::MyVoice { guild_id: Some(G), channel_id: VOC });
        s.voice.conn = crate::state::voice::VoiceConnState::Joining;
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(st(ME, false, false)), session_id: Some("sess".into()) }));
        s.take_commands();
        s
    }

    fn video_cmds(s: &mut Store) -> Vec<crate::state::video::VideoCmd> {
        s.take_commands().into_iter().filter_map(|c| if let crate::state::Cmd::Video(v) = c { Some(v) } else { None }).collect()
    }

    fn server_and_create(s: &mut Store, key: &str) {
        s.apply(Event::Stream(StreamEvent::Create { key: key.into(), rtc_server_id: Some(77), rtc_channel_id: Some(78), region: None, viewers: vec![], paused: false }));
        s.apply(Event::Stream(StreamEvent::Server { key: key.into(), endpoint: Some("d.example.invalid".into()), token: Secret::new("jeton-direct".into()) }));
    }

    #[test]
    fn failed_share_is_stopped_and_reported() {
        let mut s = store();
        assert!(s.video_start_share("src", "Écran", Quality { width: 1280, height: 720, fps: 30 }, false));
        let key = s.video.share.as_ref().map(|x| x.key.clone()).unwrap_or_default();
        s.take_commands();
        server_and_create(&mut s, &key);
        let msg = s.apply_video_up(VideoUp::Stream(StreamEvent::Failed { key: key.clone(), why: "refusé".into() }));
        assert_eq!(msg.as_deref(), Some("refusé"));
        assert!(s.video.share.is_none());
        assert!(s.stream.get(&key).is_none());
        assert_eq!(video_cmds(&mut s), vec![crate::state::video::VideoCmd::StopShare]);
    }

    /// Aperçu de mon direct de serveur : une requête par image reçue de la vidéo ;
    /// rien sans partage, ni pour une image vide ou trop grosse.
    #[test]
    fn the_preview_of_my_stream_is_uploaded_once_per_image() {
        let uploads = |s: &mut Store| s.take_commands().into_iter().filter_map(|c| if let crate::state::Cmd::Stream(c) = c { Some(c) } else { None }).collect::<Vec<_>>();
        let mut s = store();
        assert_eq!(s.apply_video_up(VideoUp::PreviewImage(vec![1, 2, 3])), None);
        assert!(uploads(&mut s).is_empty(), "pas de partage : rien ne part");
        assert!(s.video_start_share("src", "Écran", Quality { width: 1280, height: 720, fps: 30 }, false));
        let key = s.video.share.as_ref().map(|x| x.key.clone()).unwrap_or_default();
        s.take_commands();
        s.apply_video_up(VideoUp::PreviewImage(vec![0xff, 0xd8]));
        assert_eq!(uploads(&mut s), vec![crate::state::stream::StreamCmd::UploadPreview { key, jpeg: vec![0xff, 0xd8] }]);
        s.apply_video_up(VideoUp::PreviewImage(Vec::new()));
        s.apply_video_up(VideoUp::PreviewImage(vec![0; crate::state::video::MAX_PREVIEW_JPEG + 1]));
        assert!(uploads(&mut s).is_empty(), "image vide ou trop grosse");
        // Appel privé : pas d'aperçu public.
        let mut s = store();
        s.voice.me = Some(crate::state::voice::MyVoice { guild_id: None, channel_id: VOC });
        assert!(s.video_start_share("src", "Écran", Quality { width: 1280, height: 720, fps: 30 }, false));
        s.take_commands();
        s.apply_video_up(VideoUp::PreviewImage(vec![1]));
        assert!(uploads(&mut s).is_empty());
    }

    #[test]
    fn failed_watched_stream_is_dropped_and_reported() {
        let mut s = store();
        let key = stream_key(Some(G), VOC, BOB);
        assert!(s.video_watch(&key));
        s.take_commands();
        server_and_create(&mut s, &key);
        let msg = s.apply_video_up(VideoUp::Stream(StreamEvent::Failed { key: key.clone(), why: "refusé".into() }));
        assert_eq!(msg.as_deref(), Some("refusé"));
        assert!(!s.video.watching(&key));
        assert_eq!(video_cmds(&mut s), vec![crate::state::video::VideoCmd::StopWatching(key.clone())]);
        // Un échec tardif d'un direct qui n'est plus suivi : rien.
        assert_eq!(s.apply_video_up(VideoUp::Stream(StreamEvent::Failed { key, why: "x".into() })), None);
        assert!(video_cmds(&mut s).is_empty());
    }

    #[test]
    fn want_follows_the_store() {
        let mut s = store();
        let w = s.video_want();
        assert_eq!((w.camera, w.cameras.as_slice(), w.share.is_none(), w.watch.is_empty()), (None, &[BOB][..], true, true));
        s.video_set_camera(true);
        assert_eq!(s.video_want().camera, Some(None));
        let key = stream_key(Some(G), VOC, BOB);
        assert!(s.video_watch(&key));
        assert_eq!(s.video_want().watch, vec![WatchWant { key: &key, owner: BOB, conn: StreamWant::Wait }]);
        s.apply(Event::Stream(StreamEvent::Create { key: key.clone(), rtc_server_id: Some(77), rtc_channel_id: Some(78), region: None, viewers: vec![], paused: false }));
        let token = Secret::new("jeton-direct".into());
        s.apply(Event::Stream(StreamEvent::Server { key: key.clone(), endpoint: Some("d.example.invalid".into()), token: token.clone() }));
        let w = s.video_want();
        assert_eq!(w.watch[0].conn, StreamWant::Open(StreamTarget { server_id: 77, channel_id: 78, endpoint: "d.example.invalid", token: &token, session_id: "sess" }));
        assert_eq!(s.apply_video_up(VideoUp::Stream(StreamEvent::Connected { key: key.clone() })), None);
        assert_eq!(s.video_want().watch[0].conn, StreamWant::Keep);
        // Panne de caméra : éteinte, message rendu, op 4 repartie.
        assert_eq!(s.apply_video_up(VideoUp::CameraFailed("x".into())).as_deref(), Some("x"));
        // Une mesure sans partage en cours : rien à afficher, rien de retenu.
        let st = SendStats { width: 3840, height: 2160, fps: 60, kbps: 17_000, software: false, codec: "H264", encoder: "", lost: 0, network_loss: 0, reduced: false };
        assert_eq!(s.apply_video_up(VideoUp::ShareStats(st)), None);
        assert!(s.video.share.is_none());
        assert!(!s.video.camera);
        assert_eq!(s.video_want().camera, None);
        assert_eq!(sink_quality((0, 0)), 0);
        assert_eq!(sink_quality((640, 360)), 50);
        assert_eq!(sink_quality((1920, 1080)), 100);
    }

    // ---- Direct regardé sans image : abandon au bout de 30 s ----

    use crate::state::stream::FIRST_PICTURE_WAIT;
    use std::time::Duration;

    /// Direct de Bob regardé, connecté ; rend la clé et l'instant du début de l'attente.
    fn watched() -> (Store, String, std::time::Instant) {
        let mut s = store();
        let key = stream_key(Some(G), VOC, BOB);
        assert!(s.video_watch(&key));
        server_and_create(&mut s, &key);
        s.apply_video_up(VideoUp::Stream(StreamEvent::Connected { key: key.clone() }));
        s.take_commands();
        let t0 = s.stream.get(&key).and_then(|c| c.since).expect("attente commencée");
        (s, key, t0)
    }

    #[test]
    fn a_watched_stream_with_no_picture_is_given_up_after_thirty_seconds() {
        let (mut s, key, t0) = watched();
        let just_before = t0 + FIRST_PICTURE_WAIT - Duration::from_millis(100);
        assert!(s.stream_overdue(just_before).is_empty());
        assert!(s.stream_give_up_overdue(just_before).is_empty());
        assert!(s.video.watching(&key));
        let due = t0 + FIRST_PICTURE_WAIT;
        assert_eq!(s.stream_overdue(due), vec![key.clone()]);
        assert_eq!(s.stream_give_up_overdue(due), vec![key.clone()]);
        assert!(!s.video.watching(&key));
        assert!(s.video.gave_up(&key));
        assert_eq!(video_cmds(&mut s), vec![crate::state::video::VideoCmd::StopWatching(key.clone())]);
        // Une seule fois : plus rien à abandonner ensuite.
        assert!(s.stream_give_up_overdue(due + Duration::from_secs(60)).is_empty());
    }

    #[test]
    fn a_first_picture_cancels_the_give_up() {
        let (mut s, key, t0) = watched();
        assert_eq!(s.apply_video_up(VideoUp::Stream(StreamEvent::FirstPicture { key: key.clone() })), None);
        assert!(s.stream_overdue(t0 + Duration::from_secs(1000)).is_empty());
        assert_eq!(s.stream_deadline(t0), None);
        assert!(s.video.watching(&key));
    }

    #[test]
    fn my_own_stream_is_never_given_up() {
        let mut s = store();
        assert!(s.video_start_share("src", "Écran", Quality { width: 1280, height: 720, fps: 30 }, false));
        let key = s.video.share.as_ref().map(|x| x.key.clone()).unwrap_or_default();
        server_and_create(&mut s, &key);
        let far = std::time::Instant::now() + Duration::from_secs(10_000);
        assert!(s.stream_overdue(far).is_empty());
        assert_eq!(s.stream_deadline(far), None);
    }

    #[test]
    fn the_deadline_is_the_time_left_and_absent_when_nothing_waits() {
        let (s, _, t0) = watched();
        assert_eq!(s.stream_deadline(t0 + Duration::from_secs(10)), Some(Duration::from_secs(20)));
        assert_eq!(s.stream_deadline(t0 + Duration::from_secs(40)), Some(Duration::ZERO));
        assert_eq!(store().stream_deadline(std::time::Instant::now()), None);
    }

    #[test]
    fn watching_again_clears_the_give_up_and_restarts_the_wait() {
        let (mut s, key, t0) = watched();
        s.stream_give_up_overdue(t0 + FIRST_PICTURE_WAIT);
        assert!(s.video.gave_up(&key));
        assert!(s.video_watch(&key));
        assert!(!s.video.gave_up(&key));
        let again = s.stream.get(&key).and_then(|c| c.since).expect("attente repartie");
        assert!(again > t0, "l'attente repart de zéro");
        assert!(s.stream_overdue(t0 + FIRST_PICTURE_WAIT).is_empty());
    }

    #[test]
    fn the_end_of_a_given_up_stream_forgets_it() {
        let (mut s, key, t0) = watched();
        s.stream_give_up_overdue(t0 + FIRST_PICTURE_WAIT);
        s.apply(Event::Stream(StreamEvent::Delete { key: key.clone(), reason: crate::state::stream::EndReason::StreamEnded }));
        assert!(!s.video.gave_up(&key));
    }
}
