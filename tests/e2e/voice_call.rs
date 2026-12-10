//! Orchestrateur du vocal (lot V7) de bout en bout : faux serveur vocal
//! (127.0.0.1) et faux périphérique audio. Rejoindre, audio dans les deux
//! sens, muet, sourdine, déplacement (4014), session expirée (4006),
//! départ ; et l'échec annoncé quand Discord ne répond pas à l'op 4.

use crate::support::audio::{Backend, FakeAudio};
use crate::support::voice::*;
use crate::support::within;
use ferrocord::audio::engine::{Engine, Gate, FRAME};
use ferrocord::audio::io::AudioError;
use ferrocord::net::voice::Secret;
use ferrocord::state::audio_prefs::AudioPrefs;
use ferrocord::state::voice::VoiceEvent;
use ferrocord::state::voice_link::{CallTarget, CallWant, VoiceLink, VoiceWant};
use ferrocord::voice::{Options, Voice};
use serde_json::json;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::Duration;

const AES: &str = "aead_aes256_gcm_rtpsize";
const OTHER: u64 = 41_771_983_423_143_937;
const OTHER_SSRC: u32 = 777;
const CHANNEL_2: u64 = CHANNEL + 1;

fn prefs() -> AudioPrefs {
    AudioPrefs { noise_suppression: false, echo_cancellation: false, auto_gain: false, auto_threshold: false, threshold_db: -40, ..Default::default() }
}

fn opts(dev: &Arc<FakeAudio>) -> Options {
    Options { voice: config(), backend: Arc::new(Backend(dev.clone())), video: Arc::new(crate::support::video::Video(crate::support::video::FakeVideo::new(dev.clone()))), join_timeout: Duration::from_millis(300), device_check: Duration::from_millis(200) }
}

struct Want {
    channel: u64,
    endpoint: String,
    token: Secret,
    call: u8,
    muted: bool,
    deafened: bool,
    prefs: AudioPrefs,
    listen_only: bool,
}

const STOP: u8 = 0;
const WAIT_OP4: u8 = 1;
const OPEN: u8 = 2;
const KEEP: u8 = 3;
const WAIT_SERVER: u8 = 4;

impl Want {
    fn new(server: &FakeVoice) -> Self {
        Want { channel: CHANNEL, endpoint: server.endpoint(), token: Secret::new(VOICE_TOKEN.into()), call: OPEN, muted: false, deafened: false, prefs: prefs(), listen_only: false }
    }

    fn sync(&self, v: &mut Voice) {
        let target = CallTarget { guild_id: Some(GUILD), channel_id: self.channel, user_id: ME, endpoint: &self.endpoint, session_id: SESSION, token: &self.token };
        let call = match self.call {
            STOP => CallWant::Stop,
            WAIT_OP4 => CallWant::Wait,
            WAIT_SERVER => CallWant::WaitServer,
            OPEN => CallWant::Open(target),
            _ => CallWant::Keep,
        };
        v.sync(&VoiceWant { call, muted: self.muted, deafened: self.deafened, audio: &self.prefs, force_ptt: false, listen_only: self.listen_only, priority_ok: false, bitrate: 64_000 });
    }
}

/// Relève les événements jusqu'à celui que `pred` reconnaît.
async fn until(v: &mut Voice, what: &str, mut pred: impl FnMut(&VoiceEvent) -> bool) -> VoiceEvent {
    within(what, async {
        loop {
            if let Some(e) = v.poll().into_iter().find(|e| pred(e)) {
                return e;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

/// Op 5 du client avec ce drapeau `speaking`.
async fn speaking_op(c: &mut VoiceConn, on: u64) {
    within("op 5 du client", async {
        loop {
            let v = c.recv_op(5).await;
            if v["d"]["speaking"] == on {
                return;
            }
        }
    })
    .await
}

/// L'autre participant parle : `n` trames Opus d'un sinus, au rythme réel.
async fn other_speaks(server: &FakeVoice, h: &Handshake, first_seq: u16, n: usize) {
    let mut enc = Engine::new();
    enc.set_gate(Gate::PushToTalk { pressed: true });
    let tone: Vec<f32> = (0..FRAME * n).map(|i| 0.5 * (i as f32 * 0.04).sin()).collect();
    for (i, pk) in enc.push_capture(&tone).into_iter().enumerate() {
        let seq = first_seq.wrapping_add(i as u16);
        server.send_audio(h, OTHER_SSRC, seq, u32::from(seq) * FRAME as u32, u32::from(seq), &pk).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    within(what, async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn appel_complet_de_bout_en_bout() {
    let dev = FakeAudio::new();
    let mut server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(&dev), Arc::new(|| {}));
    let mut want = Want::new(&server);
    assert_eq!(dev.open_now.load(SeqCst), 0, "rien d'ouvert avant l'appel");

    // Rejoindre : connexion, puis périphériques ouverts.
    want.sync(&mut v);
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(h.identify["max_dave_protocol_version"], 1, "DAVE proposé");
    until(&mut v, "Connected", |e| matches!(e, VoiceEvent::Connected)).await;
    wait_for("périphériques ouverts", || dev.open_now.load(SeqCst) == 1).await;
    want.call = KEEP;
    want.sync(&mut v);

    // J'émets : Speaking puis de l'Opus chiffré.
    dev.set_mic(0.5);
    speaking_op(&mut c, 1).await;
    let (_, _, ssrc, opus) = server.recv_audio(&h.cipher).await;
    assert_eq!(ssrc, MY_SSRC);
    assert!(opus.len() > 3, "vraie trame Opus");
    until(&mut v, "je parle", |e| matches!(e, VoiceEvent::Speaking { user_id: ME, speaking: true })).await;

    // J'entends l'autre : il parle et sa voix sort du faux casque.
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    c.send(json!({"op": 5, "seq": 2, "d": {"user_id": OTHER.to_string(), "ssrc": OTHER_SSRC, "speaking": 1}})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    dev.take_peak();
    other_speaks(&server, &h, 0, 40).await;
    assert!(dev.take_peak() > 0.05, "voix de l'autre jouée");
    until(&mut v, "l'autre parle", |e| matches!(e, VoiceEvent::Speaking { user_id: OTHER, speaking: true })).await;

    // Muet : arrêt de l'émission malgré le micro.
    want.muted = true;
    want.sync(&mut v);
    speaking_op(&mut c, 0).await;
    until(&mut v, "je ne parle plus", |e| matches!(e, VoiceEvent::Speaking { user_id: ME, speaking: false })).await;
    want.muted = false;
    want.sync(&mut v);
    speaking_op(&mut c, 1).await;

    // Sourdine : plus rien n'est joué.
    want.deafened = true;
    want.sync(&mut v);
    tokio::time::sleep(Duration::from_millis(100)).await;
    dev.take_peak();
    other_speaks(&server, &h, 100, 30).await;
    assert_eq!(dev.take_peak(), 0.0, "sourdine");
    want.deafened = false;
    want.sync(&mut v);

    // Déplacé par un modérateur : 4014, puis Discord donne le nouveau salon.
    c.close(4014).await;
    until(&mut v, "Closed après 4014", |e| matches!(e, VoiceEvent::Closed)).await;
    wait_for("fin de l'appel", || !v.in_call()).await;
    let mut server2 = FakeVoice::start().await;
    want = Want { channel: CHANNEL_2, endpoint: server2.endpoint(), token: Secret::new("jeton-2".into()), ..want };
    want.call = OPEN;
    want.sync(&mut v);
    let mut c2 = server2.accept().await;
    let h2 = server2.handshake(&mut c2, &[AES], 0).await;
    assert_eq!(h2.identify["token"], "jeton-2");
    until(&mut v, "Connected dans le nouveau salon", |e| matches!(e, VoiceEvent::Connected)).await;
    want.call = KEEP;
    want.sync(&mut v);

    // Session expirée : l'interface doit renvoyer l'op 4.
    c2.close(4006).await;
    until(&mut v, "Expired", |e| matches!(e, VoiceEvent::Expired)).await;
    wait_for("fin de l'appel", || !v.in_call()).await;
    // L'audio de l'ancienne session, encore en file, n'intéresse plus le serveur.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut buf = [0u8; 2048];
    while server2.udp.try_recv_from(&mut buf).is_ok() {}
    want.token = Secret::new("jeton-3".into());
    want.call = OPEN;
    want.sync(&mut v);
    let mut c3 = server2.accept().await;
    server2.handshake(&mut c3, &[AES], 0).await;
    until(&mut v, "Connected après la nouvelle session", |e| matches!(e, VoiceEvent::Connected)).await;

    // Départ : connexion fermée, périphériques lâchés, plus rien ne tourne.
    want.call = STOP;
    want.sync(&mut v);
    assert!(!v.in_call());
    c3.expect_closed().await;
    wait_for("périphériques fermés", || dev.open_now.load(SeqCst) == 0).await;
    let opened = dev.opened.load(SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(dev.opened.load(SeqCst), opened, "rien ne se rouvre au repos");
    assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::Failed(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn op4_sans_reponse_annonce_l_echec() {
    let dev = FakeAudio::new();
    let server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(&dev), Arc::new(|| {}));
    let mut want = Want::new(&server);
    want.call = WAIT_OP4;
    want.sync(&mut v);
    let e = until(&mut v, "échec après l'attente", |e| matches!(e, VoiceEvent::Failed(_))).await;
    let VoiceEvent::Failed(why) = e else { unreachable!() };
    assert!(!why.is_empty());
    assert_eq!(dev.opened.load(SeqCst), 0);

    // Réponse arrivée à temps : pas d'échec.
    want.call = STOP;
    want.sync(&mut v);
    want.call = WAIT_OP4;
    want.sync(&mut v);
    want.call = STOP;
    want.sync(&mut v);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::Failed(_))));
}

/// Point d'accès nul (serveur vocal réattribué) : la patience est de quatre fois le
/// délai d'une réponse à l'op 4, et elle remplace une attente ordinaire déjà lancée.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdrawn_server_waits_four_times_longer() {
    let dev = FakeAudio::new();
    let server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(&dev), Arc::new(|| {}));
    let mut want = Want::new(&server);
    want.call = WAIT_SERVER;
    want.sync(&mut v);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::Failed(_))), "pas d'échec après 2 délais");
    until(&mut v, "échec après 4 délais", |e| matches!(e, VoiceEvent::Failed(_))).await;

    // Op 4 envoyée (attente ordinaire), puis point d'accès nul : la patience longue
    // remplace la minuterie courte, qui ne doit plus annoncer d'échec.
    want.call = STOP;
    want.sync(&mut v);
    want.call = WAIT_OP4;
    want.sync(&mut v);
    want.call = WAIT_SERVER;
    want.sync(&mut v);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::Failed(_))), "la minuterie courte est remplacée");
    until(&mut v, "échec à l'échéance longue", |e| matches!(e, VoiceEvent::Failed(_))).await;
}

/// Appel connecté sur le faux périphérique, prêt à relever les événements.
async fn connected(dev: &Arc<FakeAudio>) -> (FakeVoice, Voice, VoiceConn) {
    let mut server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(dev), Arc::new(|| {}));
    let want = Want::new(&server);
    want.sync(&mut v);
    let mut c = server.accept().await;
    server.handshake(&mut c, &[AES], 0).await;
    (server, v, c)
}

/// Première ouverture ratée : le bandeau s'affiche, puis la relance (2 s plus
/// tard) ouvre les périphériques et l'efface.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_open_is_retried_and_clears_the_banner() {
    let dev = FakeAudio::new();
    dev.fail_next_opens(1);
    // Mesuré depuis avant l'échec : un relevé tardif du bandeau (PC chargé) ne fausse pas la borne.
    let t = std::time::Instant::now();
    let (_server, mut v, _c) = connected(&dev).await;
    until(&mut v, "bandeau d'erreur audio", |e| matches!(e, VoiceEvent::AudioProblem(Some(_)))).await;
    assert_eq!(dev.open_now.load(SeqCst), 0, "rien d'ouvert après l'échec");
    until(&mut v, "bandeau effacé par la relance", |e| matches!(e, VoiceEvent::AudioProblem(None))).await;
    assert!(t.elapsed() > Duration::from_millis(1_200), "relance à environ 2 s : {:?}", t.elapsed());
    assert_eq!(dev.open_now.load(SeqCst), 1);
    assert_eq!(dev.attempts.load(SeqCst), 2, "une seule relance");
}

/// Session expirée (4006) : la tâche s'arrête tout de suite, mais l'expiration n'est
/// annoncée qu'après le délai de grâce, pour laisser passer l'état qui annonce une
/// prise de relais par un autre appareil (rien ne doit alors renvoyer d'op 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_session_is_announced_after_the_grace_delay() {
    let dev = FakeAudio::new();
    let (_server, mut v, mut c) = connected(&dev).await;
    until(&mut v, "Connected", |e| matches!(e, VoiceEvent::Connected)).await;
    let t = std::time::Instant::now();
    c.close(4006).await;
    // La tâche s'arrête sans attendre ; l'annonce, elle, vient plus tard.
    let (stopped, announced) = within("fin de l'appel puis expiration", async {
        let (mut stopped, mut announced) = (None, None);
        while announced.is_none() {
            let events = v.poll();
            if stopped.is_none() && !v.in_call() {
                stopped = Some(t.elapsed());
            }
            if events.iter().any(|e| matches!(e, VoiceEvent::Expired)) {
                announced = Some(t.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (stopped, announced.unwrap_or_default())
    })
    .await;
    assert!(announced >= Duration::from_millis(1_900), "annoncée après environ 2 s : {announced:?}");
    assert!(stopped.is_some_and(|s| s < announced), "la tâche s'arrête avant l'annonce : {stopped:?} / {announced:?}");
}

/// Session refusée à l'identification (4006 avant `Connected`) : la tâche s'arrête
/// tout de suite, mais tant que l'expiration n'est pas annoncée, redemander la même
/// connexion ne relance rien (sinon, boucle de reconnexions sans fin).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expiring_session_is_not_relaunched_with_the_same_key() {
    let dev = FakeAudio::new();
    let mut server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(&dev), Arc::new(|| {}));
    let want = Want::new(&server);
    want.sync(&mut v);
    let mut c = server.accept().await;
    let t = std::time::Instant::now();
    c.close(4006).await;
    within("fin de la tâche", async {
        while v.in_call() {
            v.poll();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // Le même état voulu, rappelé à chaque passage : aucune nouvelle connexion.
    let end = std::time::Instant::now() + Duration::from_millis(1_000);
    while std::time::Instant::now() < end {
        assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::Expired)), "pas d'expiration avant le délai de grâce");
        want.sync(&mut v);
        assert!(!v.in_call(), "aucune tâche relancée avec la même session");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.expect_no_conn(Duration::from_millis(100)).await;
    until(&mut v, "Expired", |e| matches!(e, VoiceEvent::Expired)).await;
    assert!(t.elapsed() >= Duration::from_millis(1_900), "annoncée après environ 2 s : {:?}", t.elapsed());
}

/// Une erreur du flux affiche le bandeau, son rétablissement l'efface.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_then_a_recovery_show_then_clear_the_banner() {
    let dev = FakeAudio::new();
    let (_server, mut v, _c) = connected(&dev).await;
    wait_for("périphériques ouverts", || dev.open_now.load(SeqCst) == 1).await;
    dev.signal(Some(AudioError::NoDevice { input: true }), false);
    until(&mut v, "bandeau d'erreur audio", |e| matches!(e, VoiceEvent::AudioProblem(Some(_)))).await;
    dev.signal(None, true);
    until(&mut v, "bandeau effacé au rétablissement", |e| matches!(e, VoiceEvent::AudioProblem(None))).await;
}

/// Rétablissement puis nouvelle erreur dans le même intervalle : le bandeau
/// reste (le drapeau de rétablissement est consommé avec l'erreur).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_error_after_a_recovery_keeps_the_banner() {
    let dev = FakeAudio::new();
    let (_server, mut v, _c) = connected(&dev).await;
    wait_for("périphériques ouverts", || dev.open_now.load(SeqCst) == 1).await;
    dev.signal(Some(AudioError::NoDevice { input: true }), true);
    until(&mut v, "bandeau d'erreur audio", |e| matches!(e, VoiceEvent::AudioProblem(Some(_)))).await;
    // Plusieurs relevés plus tard, rien n'a effacé le bandeau.
    let end = std::time::Instant::now() + Duration::from_millis(800);
    while std::time::Instant::now() < end {
        assert!(v.poll().iter().all(|e| !matches!(e, VoiceEvent::AudioProblem(None))), "le bandeau ne doit pas s'effacer");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Sans droit de parler (écoute seule), seule la sortie est ouverte : pas de
/// micro, donc pas d'indicateur de confidentialité. Le droit rendu rouvre avec
/// la capture ; le muet du serveur ne rouvre rien.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ecoute_seule_n_ouvre_que_la_sortie() {
    let dev = FakeAudio::new();
    let mut server = FakeVoice::start().await;
    let mut v = Voice::new(tokio::runtime::Handle::current(), opts(&dev), Arc::new(|| {}));
    let mut want = Want::new(&server);
    want.listen_only = true;
    want.muted = true;
    want.sync(&mut v);
    let mut c = server.accept().await;
    server.handshake(&mut c, &[AES], 0).await;
    until(&mut v, "Connected", |e| matches!(e, VoiceEvent::Connected)).await;
    wait_for("sortie ouverte", || dev.open_now.load(SeqCst) == 1).await;
    assert_eq!(dev.output_only.load(SeqCst), 1, "ouverture de la sortie seule");
    want.call = KEEP;
    want.sync(&mut v);

    // Droit de parler rendu : réouverture complète (capture comprise).
    want.listen_only = false;
    want.muted = false;
    want.sync(&mut v);
    wait_for("réouverture avec capture", || dev.opened.load(SeqCst) == 2 && dev.open_now.load(SeqCst) == 1).await;
    assert_eq!(dev.output_only.load(SeqCst), 1, "plus d'ouverture de la sortie seule");

    // Muet du serveur : le micro est coupé, aucun périphérique n'est rouvert.
    want.muted = true;
    want.sync(&mut v);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(dev.opened.load(SeqCst), 2, "muet : aucune réouverture");

    // Droit retiré de nouveau : retour à la sortie seule.
    want.listen_only = true;
    want.sync(&mut v);
    wait_for("retour à la sortie seule", || dev.output_only.load(SeqCst) == 2 && dev.open_now.load(SeqCst) == 1).await;
}
