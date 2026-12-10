//! Tâche d'un appel : connexion vocale (DAVE comme chiffrement de bout en
//! bout), périphériques, et ce qui remonte vers l'état vocal.

use super::media::{error_text, retry_delay, AudioUp, Media, PlayMsg, Shared};
use super::video::{voice_config, Announce, Receiving, Report, SendCfg, Sending};
use super::{Msg, Options, Player, Settings, Up, STREAM_AUDIO};
use crate::state::video::{Tile, VideoSink};
use crate::state::video_link::VideoUp;
use crate::video::{Codec, Quality};
use crate::i18n::table::voice::{f as vf, t as vt};
use crate::net::voice::dave::DaveSession;
use crate::net::voice::e2ee::{EndToEnd, FrameCrypto, Outgoing, Passthrough};
use crate::net::voice::{self, CloseReason, Phase, VoiceCtl, VoiceEvent as NetEvent, VoiceParams};
use crate::state::voice::{ConnStep, E2ee, VoiceCodes, VoiceEvent};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use tokio::sync::mpsc as tmpsc;

/// Vers l'interface : chaque envoi la réveille.
pub(super) struct Out {
    pub generation: u64,
    pub tx: mpsc::Sender<(u64, Up)>,
    pub wake: super::Wake,
}

impl Out {
    fn up(&self, u: Up) {
        if self.tx.send((self.generation, u)).is_ok() {
            (self.wake)();
        }
    }

    fn event(&self, e: VoiceEvent) {
        self.up(Up::Event(e));
    }

    /// Session vocale expirée : l'annonce ne part qu'après [`EXPIRED_GRACE`].
    /// L'état qui annonce une prise de relais par un autre appareil peut suivre
    /// la fermeture : renvoyer l'op 4 tout de suite reprendrait l'appel à
    /// l'autre appareil. La tâche, elle, s'arrête sans attendre ; l'envoi
    /// retardé passe par [`Up::Expired`], qui survit à la fin de la tâche.
    fn expired_later(&self) {
        self.up(Up::Expiring);
        let (generation, tx, wake) = (self.generation, self.tx.clone(), self.wake.clone());
        tokio::spawn(async move {
            tokio::time::sleep(EXPIRED_GRACE).await;
            if tx.send((generation, Up::Expired)).is_ok() {
                wake();
            }
        });
    }
}

/// Délai avant d'annoncer une session vocale expirée (4006, 4009).
pub(super) const EXPIRED_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) struct Start {
    pub params: VoiceParams,
    pub settings: Settings,
    pub users: HashMap<u64, (f32, bool)>,
    pub ptt: bool,
    pub ptm: bool,
    pub opts: Options,
    pub out: Out,
    /// Ma caméra : `Some(None)` = la caméra par défaut.
    pub camera: Option<Option<String>>,
    pub video: VideoCx,
}

/// Ce qu'il faut à la vidéo de l'appel.
pub(super) struct VideoCx {
    pub sink: VideoSink,
    pub report: Report,
    pub player: Player,
    /// Vrai tant que la sortie audio de cet appel tourne.
    pub in_call: Arc<std::sync::atomic::AtomicBool>,
}

impl VideoCx {
    fn camera(&self, opts: &Options, source: Option<String>, net: &tmpsc::Sender<VoiceCtl>, announce: &tmpsc::UnboundedSender<Announce>, me: u64, codec: Codec) -> Sending {
        Sending::start(SendCfg {
            backend: opts.video.clone(),
            source,
            quality: Quality::HD_30,
            screen: false,
            codec,
            tile: Tile::Camera(me),
            sink: self.sink.clone(),
            net: net.clone(),
            announce: Some(announce.clone()),
            report: self.report.clone(),
            fail: VideoUp::CameraFailed,
        })
    }
}

/// Ma caméra et la vidéo annoncée à la connexion, tenues par la seule tâche
/// d'appel : le fil d'envoi lui dit la taille à annoncer ([`Announce`]), elle
/// ne la relaie que si cette caméra est encore la sienne. Une annonce qui
/// arrive après « caméra coupée » (encodeur long à ouvrir) est donc ignorée,
/// au lieu de rallumer la caméra chez les autres sur une image figée.
type Camera = Option<(Option<String>, Sending)>;

/// Coupe ma caméra : plus rien n'est capturé, « coupée » est à annoncer. Dite
/// par `pending`, que la boucle sert dès que la file de la connexion a de la
/// place : jamais perdue, jamais attendue dans la boucle.
fn camera_off(cam: &mut Camera, pending: &mut Option<VoiceCtl>) {
    if cam.take().is_some() {
        *pending = Some(VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 });
    }
}

/// Taille annoncée par le fil d'envoi : relayée seulement si `cam` est encore cette vidéo.
fn relay_announce(cam: &Camera, a: Announce, pending: &mut Option<VoiceCtl>) {
    if cam.as_ref().is_some_and(|(_, s)| s.generation() == a.generation) {
        *pending = Some(VoiceCtl::VideoState { active: true, width: a.width, height: a.height, fps: a.fps });
    }
}

/// La session DAVE, partagée entre la connexion (qui chiffre et déchiffre)
/// et la demande des codes de vérification. Le verrou n'est tenu que le
/// temps d'une opération courte : les codes se calculent sur une copie.
pub(super) struct SharedDave(pub(super) Arc<Mutex<DaveSession>>);

fn locked(m: &Mutex<DaveSession>) -> MutexGuard<'_, DaveSession> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl FrameCrypto for SharedDave {
    fn max_protocol_version(&self) -> u16 {
        locked(&self.0).max_protocol_version()
    }
    fn on_op(&mut self, op: u8, json: Option<&serde_json::Value>, binary: Option<&[u8]>, out: &mut Vec<Outgoing>) {
        locked(&self.0).on_op(op, json, binary, out);
    }
    fn on_users(&mut self, connected: &[u64]) {
        locked(&self.0).on_users(connected);
    }
    fn encrypt(&mut self, opus: &[u8]) -> Option<Vec<u8>> {
        locked(&self.0).encrypt(opus)
    }
    fn decrypt(&mut self, user_id: u64, frame: &[u8]) -> Option<Vec<u8>> {
        locked(&self.0).decrypt(user_id, frame)
    }
    fn encrypt_video(&mut self, codec: crate::video::Codec, frame: &[u8]) -> Option<Vec<u8>> {
        locked(&self.0).encrypt_video(codec, frame)
    }
    fn decrypt_video(&mut self, user_id: u64, codec: crate::video::Codec, frame: &[u8]) -> Option<Vec<u8>> {
        locked(&self.0).decrypt_video(user_id, codec, frame)
    }
    fn media_keys_ready(&self, user_id: u64) -> bool {
        locked(&self.0).media_keys_ready(user_id)
    }
    fn verification_code(&self, user_id: u64) -> Option<String> {
        locked(&self.0).verification_code(user_id)
    }
    fn end_to_end(&self) -> EndToEnd {
        locked(&self.0).end_to_end()
    }
}

/// Texte d'une fin de connexion à annoncer comme un échec.
pub(super) fn failure(r: CloseReason) -> Option<String> {
    let lang = crate::i18n::language();
    Some(match r {
        CloseReason::Requested | CloseReason::Disconnected(_) | CloseReason::SessionExpired(_) => return None,
        CloseReason::Refused(code) => vf::refused(lang, code),
        CloseReason::Unsupported => vt::UNSUPPORTED.get(lang).to_string(),
        CloseReason::BadEndpoint => vt::BAD_ENDPOINT.get(lang).to_string(),
        CloseReason::Unreachable => vt::UNREACHABLE.get(lang).to_string(),
    })
}

/// Ouvre les périphériques sur un fil à part (l'ouverture peut prendre une
/// seconde ou plus). La boucle de l'appel n'attend jamais dessus : pendant
/// ce temps elle ne lisait plus la connexion vocale, dont la file se
/// remplissait jusqu'à la bloquer, battement compris (audit 0.1.33).
fn start_open(opts: &Options, prefs: &crate::state::audio_prefs::AudioPrefs, listen_only: bool, shared: &Arc<Shared>, net: &tmpsc::Sender<VoiceCtl>, aud: &tmpsc::UnboundedSender<AudioUp>, users: &HashMap<u64, (f32, bool)>) -> Task<(Media, Option<String>)> {
    let (backend, prefs, shared, net, aud, users) = (opts.backend.clone(), prefs.clone(), shared.clone(), net.clone(), aud.clone(), users.clone());
    tokio::task::spawn_blocking(move || {
        let (m, err) = if listen_only { Media::open_listen(backend.as_ref(), &prefs, shared, aud, &users) } else { Media::open(backend.as_ref(), &prefs, shared, net, aud, &users) };
        (m, err.as_ref().map(error_text))
    })
}

/// Travail lancé hors de la boucle, attendu par [`joined`].
pub(super) type Task<T> = tokio::task::JoinHandle<T>;

/// Résultat du travail en cours (`None` s'il a paniqué) ; sans travail,
/// n'aboutit jamais. Sûr à abandonner : le travail reste en place.
pub(super) async fn joined<T>(task: &mut Option<Task<T>>) -> Option<T> {
    match task {
        Some(t) => {
            let r = t.await.ok();
            *task = None;
            r
        }
        None => std::future::pending().await,
    }
}

/// Lâche les périphériques hors de la boucle (la fermeture attend les fils audio).
pub(super) fn close_media(m: Media) {
    let _ = std::thread::Builder::new().name("ferrocord-voix-arret".into()).spawn(move || drop(m));
}

/// État du chiffrement de bout en bout de l'appel, à l'instant.
fn e2ee_now(dave: &Option<Arc<Mutex<DaveSession>>>) -> EndToEnd {
    dave.as_ref().map(|d| locked(d).end_to_end()).unwrap_or_default()
}

/// Codes de vérification : scrypt par personne, hors du fil d'interface et de
/// la boucle. Rendus avec l'état du chiffrement pour lequel ils valent.
fn start_codes(dave: Option<Arc<Mutex<DaveSession>>>) -> Task<(EndToEnd, VoiceCodes)> {
    let (at, inputs) = dave
        .map(|d| {
            let d = locked(&d);
            (d.end_to_end(), d.code_inputs())
        })
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let users = inputs.users().map(|u| (u, inputs.pairwise(u))).collect();
        (at, VoiceCodes { call: inputs.call.clone(), users })
    })
}

/// L'état du chiffrement, tel que le magasin le retient (sans l'époque).
fn e2ee_up(e: EndToEnd) -> E2ee {
    match e {
        EndToEnd::Off => E2ee::Off,
        EndToEnd::Pending => E2ee::Pending,
        EndToEnd::On(_) => E2ee::On,
    }
}

pub(super) async fn run(s: Start, mut rx: tmpsc::UnboundedReceiver<Msg>) {
    let Start { params, mut settings, mut users, ptt, ptm, opts, out, camera, video } = s;
    let me = params.user_id;
    let dave = DaveSession::new(params.user_id, params.dave_group_id()).ok().map(|d| Arc::new(Mutex::new(d)));
    let crypto: Box<dyn FrameCrypto> = match &dave {
        Some(d) => Box::new(SharedDave(d.clone())),
        // Sans clé d'identité (cas qui ne devrait pas arriver) : chiffrement de transport seul.
        None => Box::new(Passthrough),
    };
    let (net, mut net_rx) = voice::spawn_with(&tokio::runtime::Handle::current(), params, crypto, voice_config(&opts));
    let mut send_codec = Codec::H264;
    let (aud_tx, mut aud_rx) = tmpsc::unbounded_channel();
    let shared = Arc::new(Shared::new(&settings, ptt));
    shared.set_ptm(ptm);
    let (announce_tx, mut announce_rx) = tmpsc::unbounded_channel::<Announce>();
    // Vidéo annoncée voulue, pas encore partie (la dernière remplace la précédente).
    let mut video_state: Option<VoiceCtl> = None;
    // Trou d'envoi signalé par la connexion : la caméra ne nourrit plus l'encodeur.
    let mut held = false;
    let mut cam: Camera = camera.map(|c| (c.clone(), video.camera(&opts, c, &net, &announce_tx, me, send_codec)));
    let mut receiving = Receiving::new(opts.video.clone(), video.sink.clone(), net.clone(), video.report.clone());
    let devices = |s: &Settings| (s.prefs.input_device.clone(), s.prefs.output_device.clone(), s.listen_only);
    // Périphériques en cours d'ouverture (ou ouverts) et leur ouverture en cours.
    let mut media = Media::closed();
    let mut asked = devices(&settings);
    let mut opening = Some(start_open(&opts, &settings.prefs, settings.listen_only, &shared, &net, &aud_tx, &users));
    // Ouverture ratée de bout en bout : nouvelle tentative à 2, 5, puis 10 s,
    // avec un seul message tant que l'erreur ne change pas.
    let mut retries: u32 = 0;
    let mut retry_at: Option<tokio::time::Instant> = None;
    let mut shown: Option<String> = None;
    let mut coding: Option<Task<(EndToEnd, VoiceCodes)>> = None;
    // Qualités demandées pas encore parties (la dernière remplace la précédente).
    let mut wants: Option<Vec<(u64, u8)>> = None;
    let mut check = tokio::time::interval(opts.device_check);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut others: Vec<u64> = Vec::new();
    let mut me_speaking = false;
    // « Micro silencieux » : dit au plus une fois par appel (le retour du son, lui, se dit).
    let mut mic_warned = false;
    // Le bandeau est affiché en ce moment (levé au retour du son ou à la réouverture de la capture).
    let mut mic_banner = false;
    // Autres applications baissées pendant la parole (fil à part, absent tant que le réglage est à 0).
    let mut attenuation = crate::platform::attenuation::Attenuation::new();
    loop {
        attenuation.set(attenuation_setting(&settings), me_speaking, !settings.deafened && !others.is_empty());
        tokio::select! {
            o = joined(&mut opening) => {
                // Panique à l'ouverture (pilote) : l'appel continue, sans son.
                let (m, err) = o.unwrap_or_else(|| (Media::closed(), Some(crate::i18n::tr(vt::AUDIO_FAILED).to_string())));
                // Un changement de périphérique remplace l'ouverture en cours (voir
                // `Msg::Settings`) : ce résultat est toujours celui des périphériques demandés.
                media = m;
                out.event(VoiceEvent::Step(None));
                *lock_player(&video.player) = Some(media.player());
                video.in_call.store(true, std::sync::atomic::Ordering::Relaxed);
                if media.is_open() {
                    retries = 0;
                    retry_at = None;
                } else {
                    retries += 1;
                    retry_at = Some(tokio::time::Instant::now() + retry_delay(retries));
                }
                // Les reprises qui échouent encore de la même façon ne redisent rien.
                if !(retries > 1 && err == shown) {
                    out.event(VoiceEvent::AudioProblem(err.clone()));
                }
                shown = err;
            }
            _ = tokio::time::sleep_until(retry_at.unwrap_or_else(tokio::time::Instant::now)), if retry_at.is_some() && opening.is_none() => {
                retry_at = None;
                opening = Some(start_open(&opts, &settings.prefs, settings.listen_only, &shared, &net, &aud_tx, &users));
            }
            c = joined(&mut coding) => match c {
                // Le groupe a changé pendant le calcul (arrivée, départ, retour
                // au chiffrement de transport seul) : ces codes ne valent plus.
                Some((at, _)) if at != e2ee_now(&dave) => coding = Some(start_codes(dave.clone())),
                c => out.event(VoiceEvent::Codes(c.map(|(_, codes)| codes).unwrap_or_default())),
            },
            // Jamais d'attente sur la file de la connexion sans continuer à la
            // lire : elle-même peut attendre que cette boucle la lise.
            p = net.reserve(), if wants.is_some() => {
                if let (Ok(p), Some(w)) = (p, wants.take()) {
                    p.send(VoiceCtl::SinkWants(w));
                }
            }
            a = announce_rx.recv() => {
                if let Some(a) = a {
                    relay_announce(&cam, a, &mut video_state);
                }
            }
            // Même règle que pour `wants` : jamais d'attente sur la file de la connexion.
            p = net.reserve(), if video_state.is_some() => {
                if let (Ok(p), Some(v)) = (p, video_state.take()) {
                    p.send(v);
                }
            }
            e = net_rx.recv() => match e {
                // Les rapports d'émetteur ne servent qu'aux directs regardés.
                Some(NetEvent::SenderReport { .. }) => {}
                Some(NetEvent::Audio { user_id, seq, opus, .. }) => media.send(PlayMsg::Packet { user_id, seq, opus }),
                Some(NetEvent::Step(p)) => out.event(VoiceEvent::Step(Some(match p {
                    Phase::Signaling => ConnStep::Signaling,
                    Phase::Network { tries } => ConnStep::Network(tries),
                    Phase::Media => ConnStep::Media,
                }))),
                Some(NetEvent::Ready { .. }) => {
                    out.event(VoiceEvent::Connected);
                    // Connecté, mais les périphériques s'ouvrent encore : le panneau le dit.
                    if opening.is_some() {
                        out.event(VoiceEvent::Step(Some(ConnStep::Devices)));
                    }
                }
                Some(NetEvent::Ping(ms)) => out.event(VoiceEvent::Ping(ms)),
                Some(NetEvent::AudioLoss(tenths)) => out.event(VoiceEvent::AudioLoss(tenths)),
                Some(NetEvent::Priority { user_id, on }) => media.send(PlayMsg::Priority(user_id, on)),
                Some(NetEvent::Reconnecting) => {
                    media.send(PlayMsg::PriorityClear);
                    crate::sharelog::line(format_args!("appel : coupure, reprise en cours"));
                    out.event(VoiceEvent::Reconnecting);
                }
                Some(NetEvent::Resumed) => {
                    crate::sharelog::line(format_args!("appel : reprise réussie"));
                    out.event(VoiceEvent::Resumed);
                }
                Some(NetEvent::EndToEnd(e)) => out.event(VoiceEvent::EndToEnd(e2ee_up(e))),
                // « Je parle » de la passerelle sans son derrière n'allume rien :
                // l'audio reçu décide ; son arrêt, lui, éteint tout de suite.
                Some(NetEvent::Speaking { user_id, speaking: false }) | Some(NetEvent::UserLeft(user_id)) => {
                    if matches!(e, Some(NetEvent::UserLeft(_))) {
                        receiving.stop(user_id);
                        media.send(PlayMsg::Priority(user_id, false));
                    }
                    if let Some(i) = others.iter().position(|u| *u == user_id) {
                        others.remove(i);
                        out.event(VoiceEvent::Speaking { user_id, speaking: false });
                    }
                }
                Some(NetEvent::Speaking { .. } | NetEvent::UserJoined(_)) => {}
                Some(NetEvent::Video { user_id, frame }) => receiving.frame(user_id, Tile::Camera(user_id), frame),
                Some(NetEvent::VideoState { user_id, active: false }) => receiving.stop(user_id),
                Some(NetEvent::VideoState { .. }) => {}
                Some(NetEvent::SendCodec(c)) => {
                    send_codec = c;
                    if let Some((_, s)) = &cam {
                        s.set_codec(c);
                    }
                }
                Some(NetEvent::KeyframeRequested) => {
                    if let Some((_, c)) = &cam {
                        c.keyframe();
                    }
                }
                Some(NetEvent::KeyframeNow) => {
                    if let Some((_, c)) = &cam {
                        c.keyframe_now();
                    }
                }
                Some(NetEvent::VideoHeld(on)) => {
                    held = on;
                    if let Some((_, c)) = &cam {
                        c.hold(on);
                    }
                }
                Some(NetEvent::VideoLoss(n)) => {
                    if let Some((_, c)) = &cam {
                        c.lost(n);
                    }
                }
                Some(NetEvent::Closed(r)) => {
                    crate::sharelog::line(format_args!("appel : connexion fermée ({r:?})"));
                    match r {
                        CloseReason::SessionExpired(_) => out.expired_later(),
                        CloseReason::Disconnected(_) => out.event(VoiceEvent::Closed),
                        r => {
                            if let Some(why) = failure(r) {
                                out.event(VoiceEvent::Failed(why));
                            }
                        }
                    }
                    break;
                }
                None => break,
            },
            a = aud_rx.recv() => match a {
                Some(AudioUp::Me(b)) => {
                    if b != me_speaking {
                        me_speaking = b;
                        out.event(VoiceEvent::Speaking { user_id: me, speaking: b });
                    }
                }
                Some(AudioUp::Others(mut now)) => {
                    // Le son d'un direct regardé n'est pas une personne qui parle.
                    now.retain(|u| u & STREAM_AUDIO == 0);
                    for u in others.iter().filter(|u| !now.contains(u)) {
                        out.event(VoiceEvent::Speaking { user_id: *u, speaking: false });
                    }
                    for u in now.iter().filter(|u| !others.contains(u)) {
                        out.event(VoiceEvent::Speaking { user_id: *u, speaking: true });
                    }
                    others = now;
                }
                Some(AudioUp::MicSilent(silent)) => {
                    if silent && !mic_warned {
                        mic_warned = true;
                        mic_banner = true;
                        crate::sharelog::line(format_args!("appel : le micro n'envoie aucun son (silence numérique depuis 5 s)"));
                        out.event(VoiceEvent::MicSilent(true));
                    } else if !silent && mic_banner {
                        mic_banner = false;
                        out.event(VoiceEvent::MicSilent(false));
                    }
                }
                None => {}
            },
            m = rx.recv() => match m {
                None | Some(Msg::Stop) => {
                    cam = None;
                    // File pleine : la connexion s'arrête de toute façon quand
                    // tous ses émetteurs sont lâchés, à la sortie de cette boucle.
                    let _ = net.try_send(VoiceCtl::Disconnect);
                    break;
                }
                Some(Msg::Camera(want)) => match want {
                    None => camera_off(&mut cam, &mut video_state),
                    Some(src) => {
                        if cam.as_ref().is_none_or(|(s, _)| *s != src) {
                            // Autre caméra : la précédente s'arrête d'abord.
                            drop(cam.take());
                            let c = video.camera(&opts, src.clone(), &net, &announce_tx, me, send_codec);
                            if held {
                                c.hold(true);
                            }
                            cam = Some((src, c));
                        }
                    }
                },
                Some(Msg::Wants(w)) => wants = Some(w),
                Some(Msg::Settings(n)) => {
                    shared.set(&n);
                    settings = n;
                    // Une ouverture en cours (peut-être figée) est abandonnée : son
                    // résultat, s'il vient, est lâché avec elle ; la nouvelle la remplace.
                    if devices(&settings) != asked {
                        asked = devices(&settings);
                        close_media(std::mem::replace(&mut media, Media::closed()));
                        // La capture fermée ne dira plus qu'on s'est tu : l'anneau « parle » s'éteint ici.
                        if me_speaking {
                            me_speaking = false;
                            out.event(VoiceEvent::Speaking { user_id: me, speaking: false });
                            let _ = net.try_send(VoiceCtl::Speaking(false));
                        }
                        // La nouvelle capture repart d'un détecteur neuf : aucun retour du
                        // son ne lèverait le bandeau (changer de micro en est le remède).
                        // `mic_warned` reste vrai : un seul avertissement par appel.
                        if mic_banner {
                            mic_banner = false;
                            out.event(VoiceEvent::MicSilent(false));
                        }
                        retries = 0;
                        retry_at = None;
                        opening = Some(start_open(&opts, &settings.prefs, settings.listen_only, &shared, &net, &aud_tx, &users));
                    }
                }
                Some(Msg::Ptt(b)) => shared.set_ptt(b),
                Some(Msg::Ptm(b)) => shared.set_ptm(b),
                // Enregistrement local : les fils audio prennent (ou rendent) leur prise au rappel suivant.
                Some(Msg::Record(tx)) => shared.set_rec(tx),
                Some(Msg::UserVolume(u, v)) => {
                    users.entry(u).or_insert((1.0, false)).0 = v;
                    media.send(PlayMsg::Volume(u, v));
                }
                Some(Msg::UserMuted(u, b)) => {
                    users.entry(u).or_insert((1.0, false)).1 = b;
                    media.send(PlayMsg::Muted(u, b));
                }
                Some(Msg::Codes) => {
                    if coding.is_none() {
                        coding = Some(start_codes(dave.clone()));
                    }
                }
            },
            _ = check.tick(), if media.is_open() => {
                // Les deux sont relevés à chaque fois : une erreur survenue après un
                // rétablissement, dans le même intervalle, l'emporte (le drapeau
                // resté levé effacerait sinon le bandeau au relevé suivant).
                let recovered = media.take_recovered();
                if let Some(e) = media.take_error() {
                    let text = error_text(&e);
                    shown = Some(text.clone());
                    out.event(VoiceEvent::AudioProblem(Some(text)));
                } else if recovered {
                    // Rétabli : le bandeau d'erreur s'efface.
                    shown = None;
                    out.event(VoiceEvent::AudioProblem(None));
                }
            }
        }
    }
    drop(cam);
    drop(receiving);
    // Fin de l'appel : l'enregistrement en cours est fermé (émetteurs lâchés).
    shared.set_rec(None);
    video.in_call.store(false, std::sync::atomic::Ordering::Relaxed);
    *lock_player(&video.player) = None;
    close_media(media);
    // Volumes des autres applications rendus avant la fin annoncée.
    drop(attenuation);
    out.up(Up::Ended);
}

/// Réglage d'atténuation de l'appel ; jamais pour le son d'un direct, qui n'est pas une voix.
fn attenuation_setting(s: &Settings) -> crate::platform::attenuation::Reglage {
    let p = &s.prefs;
    crate::platform::attenuation::Reglage { percent: if s.share { 0 } else { p.duck_percent }, when_me: p.duck_when_me, when_others: p.duck_when_others }
}

fn lock_player(p: &Player) -> MutexGuard<'_, Option<super::media::PlayTx>> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::video_link::VideoUp;
    use crate::video::capture::{CaptureError, Source, SourceKind};
    use crate::video::codec::{CodecError, Decoder, Encoder};
    use crate::video::{EncodedFrame, Frame, FrameData};
    use super::super::video::{Capturing, VideoBackend};
    use std::sync::Condvar;
    use std::time::{Duration, Instant};

    type Feed = Box<dyn FnMut(Frame) + Send>;

    struct Alive;

    impl Capturing for Alive {
        fn ended(&self) -> bool {
            false
        }
    }

    struct NullEnc;

    impl Encoder for NullEnc {
        fn encode(&mut self, _: &Frame, _: bool) -> Result<Vec<EncodedFrame>, CodecError> {
            Ok(Vec::new())
        }
        fn set_bitrate(&mut self, _: u32) {}
    }

    /// Caméra dont l'encodeur met le temps qu'on lui laisse à s'ouvrir.
    struct Slow {
        feed: Mutex<Option<Feed>>,
        /// Vrai quand le fil d'envoi est entré dans l'ouverture de l'encodeur.
        entered: std::sync::atomic::AtomicBool,
        /// Levée pour laisser l'ouverture se finir.
        go: (Mutex<bool>, Condvar),
    }

    impl VideoBackend for Slow {
        fn cameras(&self) -> Vec<Source> {
            vec![Source { id: "camera:1".into(), name: String::new(), kind: SourceKind::Camera }]
        }
        fn open(&self, _: &Source, _: crate::video::capture::Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            *self.feed.lock().unwrap_or_else(|p| p.into_inner()) = Some(on_frame);
            Ok(Box::new(Alive))
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            self.entered.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut open = self.go.0.lock().unwrap_or_else(|p| p.into_inner());
            while !*open {
                open = self.go.1.wait(open).unwrap_or_else(|p| p.into_inner());
            }
            Some(Box::new(NullEnc))
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &crate::video::capture::Source) -> Option<Arc<dyn super::super::AudioBackend>> {
            None
        }
    }

    #[test]
    fn the_attenuation_follows_the_prefs_but_never_applies_to_a_stream_sound() {
        let mut s = Settings::default();
        s.prefs.duck_percent = 40;
        s.prefs.duck_when_me = false;
        let r = attenuation_setting(&s);
        assert_eq!((r.percent, r.when_me, r.when_others), (40, false, true));
        s.share = true;
        assert_eq!(attenuation_setting(&s).percent, 0, "le son d'un direct n'est pas une voix");
    }

    fn wait_for(what: &str, ok: &dyn Fn() -> bool) {
        let t0 = Instant::now();
        while !ok() {
            assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn start(backend: &Arc<Slow>, announce: &tmpsc::UnboundedSender<Announce>, net: &tmpsc::Sender<VoiceCtl>) -> Sending {
        Sending::start(SendCfg {
            backend: backend.clone(),
            source: None,
            quality: Quality::HD_30,
            screen: false,
            codec: Codec::H264,
            tile: Tile::Camera(1),
            sink: VideoSink::default(),
            net: net.clone(),
            announce: Some(announce.clone()),
            report: Arc::new(|_: VideoUp| {}),
            fail: VideoUp::CameraFailed,
        })
    }

    fn slow() -> Arc<Slow> {
        Arc::new(Slow { feed: Mutex::new(None), entered: Default::default(), go: (Mutex::new(false), Condvar::new()) })
    }

    fn feed_one(b: &Slow) {
        wait_for("capture ouverte", &|| b.feed.lock().unwrap_or_else(|p| p.into_inner()).is_some());
        let f = Frame { width: 64, height: 36, pts_us: 0, data: FrameData::I420 { y: vec![0; 64 * 36], u: vec![0; 64 * 9], v: vec![0; 64 * 9] } };
        if let Some(feed) = b.feed.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            feed(f);
        }
        wait_for("ouverture de l'encodeur commencée", &|| b.entered.load(std::sync::atomic::Ordering::Relaxed));
    }

    fn release(b: &Slow) {
        *b.go.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
        b.go.1.notify_all();
    }

    /// Caméra coupée pendant l'ouverture de l'encodeur : la taille annoncée
    /// ensuite par le fil d'envoi n'est jamais relayée, « coupée » reste voulu.
    #[test]
    fn a_camera_turned_off_while_the_encoder_opens_is_never_announced_again() {
        let backend = slow();
        let (net, _net_rx) = tmpsc::channel(64);
        let (tx, mut rx) = tmpsc::unbounded_channel();
        let mut cam: Camera = Some((None, start(&backend, &tx, &net)));
        let mut pending = None;
        feed_one(&backend);
        camera_off(&mut cam, &mut pending);
        assert_eq!(pending, Some(VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 }));
        release(&backend);
        // Le fil finit d'ouvrir son encodeur et annonce sa taille, trop tard.
        let late = loop {
            if let Ok(a) = rx.try_recv() {
                break a;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        relay_announce(&cam, late, &mut pending);
        assert_eq!(pending, Some(VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 }), "l'annonce d'une caméra coupée est ignorée");
    }

    /// Une caméra rallumée à la place : l'annonce de l'ancienne ne compte pas, celle de la nouvelle oui.
    #[test]
    fn only_the_current_camera_is_announced() {
        let backend = slow();
        release(&backend);
        let (net, _net_rx) = tmpsc::channel(64);
        let (tx, mut rx) = tmpsc::unbounded_channel();
        let old = start(&backend, &tx, &net);
        let old_generation = old.generation();
        let mut cam: Camera = Some((None, old));
        let mut pending = None;
        feed_one(&backend);
        let first = loop {
            if let Ok(a) = rx.try_recv() {
                break a;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(first.generation, old_generation);
        camera_off(&mut cam, &mut pending);
        let fresh = start(&backend, &tx, &net);
        assert_ne!(fresh.generation(), old_generation);
        let fresh_generation = fresh.generation();
        cam = Some((None, fresh));
        relay_announce(&cam, first, &mut pending);
        assert_eq!(pending, Some(VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 }), "annonce de l'ancienne caméra ignorée");
        let now = Announce { generation: fresh_generation, width: 1280, height: 720, fps: 30 };
        relay_announce(&cam, now, &mut pending);
        assert_eq!(pending, Some(VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }));
    }
}
