//! Vidéo dans la connexion vocale (lot M1) face au faux serveur vocal :
//! négociation, op 12, image envoyée puis retransmise sur NACK, PLI reçu,
//! image d'un autre participant reçue malgré une perte, direct (Go Live).

use crate::support::voice::*;
use crate::support::within;
use ferrocord::net::voice::{
    self,
    e2ee::Passthrough,
    rtp,
    video::{h264, rtcp},
    ConnKind, VoiceCtl, VoiceEvent,
};
use ferrocord::video::{Codec, EncodedFrame};
use serde_json::json;
use tokio::sync::mpsc;

const AES: &str = "aead_aes256_gcm_rtpsize";
const OTHER: u64 = 41_771_983_423_143_937;
const OTHER_VIDEO: u32 = 900;
const OTHER_RTX: u32 = 901;

async fn next(rx: &mut mpsc::Receiver<VoiceEvent>) -> VoiceEvent {
    loop {
        match within("événement vocal", rx.recv()).await {
            Some(VoiceEvent::Ping(_) | VoiceEvent::Step(_)) => {}
            Some(e) => return e,
            None => panic!("connexion vocale arrêtée sans Closed"),
        }
    }
}

async fn ctl(tx: &mpsc::Sender<VoiceCtl>, c: VoiceCtl) {
    tx.send(c).await.unwrap_or_else(|_| panic!("connexion arrêtée"));
}

fn image(seed: u8, len: usize, key: bool) -> Vec<u8> {
    let mut f = Vec::new();
    if key {
        f.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    }
    f.extend_from_slice(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }]);
    f.extend((0..len).map(|i| (i as u8).wrapping_mul(17).wrapping_add(seed) | 1));
    f
}

/// Prochain paquet RTP du client (les RTCP, rapports d'émetteur compris, sont sautés).
async fn next_rtp(server: &FakeVoice, h: &Handshake) -> (u8, bool, u16, u32, u32, Vec<u8>) {
    loop {
        if let Media::Rtp { pt, marker, seq, ts, ssrc, payload } = server.recv_media(&h.cipher).await {
            return (pt, marker, seq, ts, ssrc, payload);
        }
    }
}

/// Prochain NACK envoyé par le client (PLI et autres RTCP sautés).
async fn next_nack(server: &FakeVoice, h: &Handshake) -> (u32, Vec<u16>) {
    loop {
        if let Media::Rtcp(plain) = server.recv_media(&h.cipher).await {
            for f in rtcp::parse(&plain) {
                if let rtcp::Feedback::Nack { media, seqs } = f {
                    return (media, seqs);
                }
            }
        }
    }
}

#[tokio::test]
async fn video_dans_les_deux_sens() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });

    // Négociation : vidéo proposée, H.264 avec son RTX.
    assert_eq!(h.identify["video"], true);
    assert_eq!(h.identify["streams"][0]["type"], "video");
    assert!(h.identify.get("channel_id").is_none(), "salon vocal : pas de channel_id");
    let codecs = h.select["codecs"].as_array().cloned().unwrap_or_default();
    assert_eq!(codecs[0]["name"], "opus");
    assert_eq!(codecs[1]["name"], "H264");
    assert_eq!(codecs[1]["payload_type"], 103);
    assert_eq!(codecs[1]["rtx_payload_type"], 104);

    // Ready sans streams : vidéo sur SSRC audio + 1, RTX sur + 2.
    let video_ssrc = MY_SSRC + 1;
    let rtx_ssrc = MY_SSRC + 2;
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    let op = c.recv_op(12).await;
    assert_eq!(op["d"]["audio_ssrc"], MY_SSRC);
    assert_eq!(op["d"]["video_ssrc"], video_ssrc);
    assert_eq!(op["d"]["rtx_ssrc"], rtx_ssrc);
    assert_eq!(op["d"]["streams"][0]["max_framerate"], 30);

    // Envoi d'une grosse image clé : paquets H.264, marqueur sur le dernier.
    let key = image(3, 60_000, true);
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 90_000, data: key.clone() })).await;
    let mut payloads = Vec::new();
    let mut seqs = Vec::new();
    loop {
        let (pt, marker, seq, ts, ssrc, payload) = next_rtp(&server, &h).await;
        assert_eq!((pt, ts, ssrc), (103, 90_000, video_ssrc));
        seqs.push(seq);
        payloads.push(payload);
        if marker {
            break;
        }
    }
    assert!(payloads.len() > 50);
    assert_eq!(h264::depacketize(payloads.iter().map(Vec::as_slice)).as_deref(), Some(key.as_slice()));

    // NACK du serveur : le paquet revient par RTX.
    server.send_rtcp_sealed(&h, &rtcp::nack(1, video_ssrc, &[seqs[7]]), 1).await;
    let (pt, _, _, ts, ssrc, payload) = next_rtp(&server, &h).await;
    assert_eq!((pt, ts, ssrc), (104, 90_000, rtx_ssrc));
    assert_eq!(&payload[..2], &seqs[7].to_be_bytes());
    assert_eq!(&payload[2..], payloads[7].as_slice());
    // … et la perte est dite à l'encodeur, qui règle son débit dessus.
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoLoss(1));

    // PLI du serveur : le client demande une image clé à l'encodeur.
    server.send_rtcp_sealed(&h, &rtcp::pli(1, video_ssrc), 2).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::KeyframeRequested);

    // Un autre participant allume sa caméra.
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::UserJoined(OTHER));
    c.send(json!({"op": 12, "seq": 2, "d": {
        "user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": OTHER_VIDEO,
        "streams": [{"type": "video", "rid": "100", "ssrc": OTHER_VIDEO, "rtx_ssrc": OTHER_RTX, "active": true, "quality": 100}],
    }})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoState { user_id: OTHER, active: true });

    // Ses paquets : une fin d'image (calage), puis une image clé dont un paquet se perd.
    let theirs = image(9, 30_000, true);
    let parts = h264::packetize(&theirs, 1100);
    let mut counter = 10u32;
    let prev = rtp::header_with(103, true, 499, 87_000, OTHER_VIDEO);
    server.send_sealed(&h, &prev, &[0x41, 0x9a], counter).await;
    let lost = 4usize;
    for (k, p) in parts.iter().enumerate() {
        counter += 1;
        if k == lost {
            continue;
        }
        let hdr = rtp::header_with(103, k + 1 == parts.len(), 500 + k as u16, 90_000, OTHER_VIDEO);
        server.send_sealed(&h, &hdr, p, counter).await;
    }
    let (media, nacked) = next_nack(&server, &h).await;
    assert_eq!((media, nacked), (OTHER_VIDEO, vec![500 + lost as u16]));
    // Retransmission RTX du serveur.
    let mut rtx = (500 + lost as u16).to_be_bytes().to_vec();
    rtx.extend_from_slice(&parts[lost]);
    let hdr = rtp::header_with(104, false, 1, 90_000, OTHER_RTX);
    server.send_sealed(&h, &hdr, &rtx, counter + 1).await;
    match next(&mut rx).await {
        VoiceEvent::Video { user_id, frame } => {
            assert_eq!(user_id, OTHER);
            assert_eq!(frame.codec, Codec::H264);
            assert!(frame.keyframe);
            assert_eq!(frame.ts90k, 90_000);
            assert_eq!(frame.data, theirs);
        }
        e => panic!("image attendue, reçu {e:?}"),
    }

    // Le décodeur demande une image clé : PLI puis FIR vers le serveur.
    ctl(&tx, VoiceCtl::RequestKeyframe(OTHER)).await;
    loop {
        if let Media::Rtcp(plain) = server.recv_media(&h.cipher).await {
            let f = rtcp::parse(&plain);
            if f.contains(&rtcp::Feedback::Pli { media: OTHER_VIDEO }) {
                assert!(f.contains(&rtcp::Feedback::Fir { ssrcs: vec![OTHER_VIDEO] }));
                break;
            }
        }
    }

    // Il coupe sa caméra ; nous aussi.
    c.send(json!({"op": 12, "seq": 3, "d": {"user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": 0, "streams": []}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoState { user_id: OTHER, active: false });
    ctl(&tx, VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 }).await;
    assert_eq!(c.recv_op(12).await["d"]["video_ssrc"], 0);
    ctl(&tx, VoiceCtl::Disconnect).await;
}

#[tokio::test]
async fn direct_go_live() {
    let mut server = FakeVoice::start().await;
    let mut p = server.params();
    p.kind = ConnKind::Stream { stream_key: format!("guild:{GUILD}:{CHANNEL}:{ME}") };
    assert_eq!(p.dave_group_id(), GUILD - 1);
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), p, Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    assert_eq!(h.identify["server_id"], GUILD.to_string());
    assert_eq!(h.identify["channel_id"], CHANNEL.to_string());
    assert_eq!(h.identify["streams"][0]["type"], "screen");
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1920, height: 1080, fps: 30 }).await;
    // Sur un direct, une op 5 (son du direct) précède toujours l'annonce de la vidéo.
    let speaking = c.recv_op(5).await;
    assert_eq!((speaking["d"]["speaking"].as_u64(), speaking["d"]["ssrc"].as_u64()), (Some(2), Some(u64::from(MY_SSRC))));
    assert_eq!(c.recv_op(12).await["d"]["streams"][0]["type"], "video", "« screen » ne sert que dans l'Identify");
    // Son de l'écran partagé : Speaking « son partagé » avec la première trame.
    ctl(&tx, VoiceCtl::Opus(b"son".to_vec())).await;
    assert_eq!(c.recv_op(5).await["d"]["speaking"], 2);
    assert_eq!(server.recv_audio(&h.cipher).await.3, b"son".to_vec());
    // Le son se tait : les silences partent, mais le Speaking n'est jamais
    // retiré (le direct chargeait sans fin chez ceux qui regardent). La
    // reprise du son et une nouvelle annonce de la vidéo ne le redisent pas.
    ctl(&tx, VoiceCtl::Speaking(false)).await;
    for _ in 0..5 {
        assert_eq!(server.recv_audio(&h.cipher).await.3, rtp::SILENCE.to_vec());
    }
    ctl(&tx, VoiceCtl::Opus(b"encore".to_vec())).await;
    assert_eq!(server.recv_audio(&h.cipher).await.3, b"encore".to_vec());
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    loop {
        match c.recv().await {
            Msg::Json(v) if v["op"] == 5 => panic!("Speaking redit ou retiré sur un direct : {v}"),
            Msg::Json(v) if v["op"] == 12 => break,
            _ => {}
        }
    }
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// L'op 15 reçue du serveur (Media Sink Wants vers l'émetteur) est seulement
/// journalisée : la vidéo continue de partir, aucun événement ne remonte.
#[tokio::test]
async fn op_15_recue_sans_effet() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    let video_ssrc = MY_SSRC + 1;
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    c.recv_op(12).await;
    let wants = json!({"op": 15, "d": {video_ssrc.to_string(): 0, "any": 0, "pixelCounts": {video_ssrc.to_string(): 0.0}}});
    c.send(wants.clone()).await;
    for (n, ts) in [(1u8, 90_000u32), (2, 93_000)] {
        ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: n == 1, ts90k: ts, data: image(n, 3000, n == 1) })).await;
        loop {
            let (_, marker, _, t, ssrc, _) = next_rtp(&server, &h).await;
            assert_eq!((t, ssrc), (ts, video_ssrc));
            if marker {
                break;
            }
        }
        // Une seconde op 15 pendant l'envoi.
        c.send(wants.clone()).await;
    }
    // Rien d'autre qu'un battement ne remonte, et la connexion reste ouverte.
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), async {
        loop {
            match rx.recv().await {
                Some(VoiceEvent::Ping(_) | VoiceEvent::Step(_)) => {}
                other => return other,
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "événement inattendu après l'op 15 : {quiet:?}");
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// VP8 proposé (encodé et décodé) : la Session Update qui choisit VP8 est
/// remontée à l'appelant, puis les images VP8 partent en type de charge 105.
#[tokio::test]
async fn vp8_negocie_puis_envoye() {
    let mut server = FakeVoice::start().await;
    let both = [Codec::H264, Codec::Vp8];
    let cfg = voice::VoiceConfig { video_codecs: voice::video::offers(&both, &both), ..config() };
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), cfg);
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    // Session Description sans `video_codec` : rien à dire, H.264 par défaut.
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    let codecs = h.select["codecs"].as_array().cloned().unwrap_or_default();
    assert_eq!(codecs.iter().map(|c| c["name"].as_str().unwrap_or("")).collect::<Vec<_>>(), ["opus", "H264", "VP8"]);
    assert_eq!(codecs[2]["payload_type"], 105);
    assert_eq!(codecs[2]["encode"], true);

    c.send(json!({"op": 14, "seq": 1, "d": {"video_codec": "VP8"}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::SendCodec(Codec::Vp8));
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 640, height: 360, fps: 30 }).await;
    c.recv_op(12).await;
    let mut key = vec![0x50, 0x0c, 0x00, 0x9d, 0x01, 0x2a, 0x80, 0x02, 0x68, 0x01];
    key.extend((0..5000u32).map(|i| (i * 7) as u8));
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::Vp8, keyframe: true, ts90k: 3000, data: key.clone() })).await;
    let mut parts = Vec::new();
    loop {
        let (pt, marker, _, ts, ssrc, payload) = next_rtp(&server, &h).await;
        if pt != 105 {
            continue;
        }
        assert_eq!((ts, ssrc), (3000, MY_SSRC + 1));
        parts.push(payload);
        if marker {
            break;
        }
    }
    assert!(parts.len() > 1);
    assert_eq!(voice::video::vp8::depacketize(parts.iter().map(Vec::as_slice)), Some(key));

    // Retour à H.264 : remonté aussi.
    c.send(json!({"op": 14, "seq": 2, "d": {"video_codec": "H264"}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::SendCodec(Codec::H264));
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Chiffrement de bout en bout dont la clé arrive quand l'essai le décide.
struct Gated {
    key: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Gated {
    fn has_key(&self) -> bool {
        self.key.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl voice::e2ee::FrameCrypto for Gated {
    fn max_protocol_version(&self) -> u16 {
        0
    }
    fn on_op(&mut self, _: u8, _: Option<&serde_json::Value>, _: Option<&[u8]>, _: &mut Vec<voice::e2ee::Outgoing>) {}
    fn on_users(&mut self, _: &[u64]) {}
    fn encrypt(&mut self, opus: &[u8]) -> Option<Vec<u8>> {
        Some(opus.to_vec())
    }
    fn decrypt(&mut self, _: u64, frame: &[u8]) -> Option<Vec<u8>> {
        Some(frame.to_vec())
    }
    fn verification_code(&self, _: u64) -> Option<String> {
        None
    }
    fn end_to_end(&self) -> voice::e2ee::EndToEnd {
        if self.has_key() { voice::e2ee::EndToEnd::On(1) } else { voice::e2ee::EndToEnd::Pending }
    }
    fn encrypt_video(&mut self, _: Codec, frame: &[u8]) -> Option<Vec<u8>> {
        self.has_key().then(|| frame.to_vec())
    }
    fn decrypt_video(&mut self, _: u64, _: Codec, frame: &[u8]) -> Option<Vec<u8>> {
        Some(frame.to_vec())
    }
}

/// Pas de clé de bout en bout avant le premier spectateur : soixante images
/// donnent un seul `VideoHeld(true)` et une seule demande d'image clé, puis la
/// clé arrive et `VideoHeld(false)` suit, sans autre demande entre-temps.
#[tokio::test]
async fn trou_d_envoi_une_seule_demande_puis_reprise() {
    let key = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Gated { key: key.clone() }), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::EndToEnd(voice::e2ee::EndToEnd::Pending));
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    c.recv_op(12).await;
    for n in 0..60u32 {
        ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: n == 0, ts90k: n * 3000, data: image(n as u8, 2000, n == 0) })).await;
    }
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoHeld(true));
    assert_eq!(next(&mut rx).await, VoiceEvent::KeyframeRequested);
    // La clé arrive (un opcode binaire de DAVE fait relire l'état) : reprise annoncée, et rien d'autre avant.
    key.store(true, std::sync::atomic::Ordering::Relaxed);
    c.send_binary(vec![0, 1, 25, 9]).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoHeld(false));
    assert_eq!(next(&mut rx).await, VoiceEvent::EndToEnd(voice::e2ee::EndToEnd::On(1)));
    // L'image clé de reprise part.
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 200_000, data: image(1, 2000, true) })).await;
    let (pt, _, _, ts, _, _) = next_rtp(&server, &h).await;
    assert_eq!((pt, ts), (103, 200_000));
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Images jetées avant que la vidéo soit annoncée : l'annonce réclame tout de
/// suite une image clé (sans attendre l'écart minimal entre deux images clés).
#[tokio::test]
async fn annonce_apres_des_images_jetees_demande_une_image_cle_tout_de_suite() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let _h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    // Première image clé partie avant l'annonce : jetée.
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 0, data: image(1, 2000, true) })).await;
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    c.recv_op(12).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::KeyframeNow);
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Direct de son partagé : un rapport d'émetteur du son part avec la première
/// trame, puis plus avant 5 s.
#[tokio::test]
async fn direct_rapport_d_emetteur_du_son() {
    let mut server = FakeVoice::start().await;
    let mut p = server.params();
    p.kind = ConnKind::Stream { stream_key: format!("guild:{GUILD}:{CHANNEL}:{ME}") };
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), p, Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    ctl(&tx, VoiceCtl::Opus(b"son".to_vec())).await;
    assert_eq!(c.recv_op(5).await["d"]["speaking"], 2);
    let ts = match server.recv_media(&h.cipher).await {
        Media::Rtp { ssrc, ts, .. } => {
            assert_eq!(ssrc, MY_SSRC);
            ts
        }
        m => panic!("le paquet audio d'abord : {m:?}"),
    };
    let Media::Rtcp(sr) = server.recv_media(&h.cipher).await else { panic!("rapport d'émetteur attendu") };
    assert_eq!(sr[1], 200);
    assert_eq!(u32::from_be_bytes(sr[4..8].try_into().unwrap()), MY_SSRC);
    let secs = i64::from(u32::from_be_bytes(sr[8..12].try_into().unwrap()));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 2_208_988_800;
    assert!((secs - now).abs() <= 2, "heure NTP : {secs} contre {now}");
    assert_eq!(u32::from_be_bytes(sr[16..20].try_into().unwrap()), ts + 960);
    assert_eq!(u32::from_be_bytes(sr[20..24].try_into().unwrap()), 1);
    assert_eq!(u32::from_be_bytes(sr[24..28].try_into().unwrap()), 3);
    ctl(&tx, VoiceCtl::Opus(b"deux".to_vec())).await;
    match server.recv_media(&h.cipher).await {
        // Sur un PC chargé le saut d'horodatage peut jouer : seul le type du paquet compte.
        Media::Rtp { ts: t2, .. } => assert!(t2 >= ts + 960),
        m => panic!("pas de second rapport : {m:?}"),
    }
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// L'envoi étalé d'une image ne fait pas avancer l'horloge du son : la file du
/// son est lue pendant l'étalement, les trames ne sont ni retenues ni en rafale.
#[tokio::test]
async fn direct_horloge_du_son_pendant_une_image_etalee() {
    let mut server = FakeVoice::start().await;
    let mut p = server.params();
    p.kind = ConnKind::Stream { stream_key: format!("guild:{GUILD}:{CHANNEL}:{ME}") };
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), p, Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 640, height: 360, fps: 30 }).await;
    c.recv_op(5).await;
    c.recv_op(12).await;
    ctl(&tx, VoiceCtl::Opus(b"a".to_vec())).await;
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 3000, data: image(1, 100_000, true) })).await;
    ctl(&tx, VoiceCtl::Opus(b"b".to_vec())).await;
    let mut audio = Vec::new();
    while audio.len() < 2 {
        if let Media::Rtp { pt, ts, ssrc, .. } = server.recv_media(&h.cipher).await
            && pt == rtp::PAYLOAD_TYPE
            && ssrc == MY_SSRC
        {
            audio.push(ts);
        }
    }
    assert_eq!(audio[0], 0);
    assert!(audio[1] < 5 * 960, "horloge du son avancée par l'envoi étalé : {}", audio[1]);
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Pendant l'étalement d'une image d'un mégaoctet, la boucle de connexion
/// continue de lire l'UDP : un NACK reçu au début est servi (paquet RTX) avant
/// la fin de l'image, et la perte est dite à l'encodeur sans attendre.
#[tokio::test]
async fn nack_servi_pendant_l_etalement_d_une_image() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    ctl(&tx, VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
    c.recv_op(12).await;
    let video_ssrc = MY_SSRC + 1;
    ctl(&tx, VoiceCtl::Video(EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 90_000, data: image(5, 1_000_000, true) })).await;
    let (pt, marker, first, _, ssrc, _) = next_rtp(&server, &h).await;
    assert_eq!((pt, marker, ssrc), (103, false, video_ssrc));
    server.send_rtcp_sealed(&h, &rtcp::nack(1, video_ssrc, &[first]), 1).await;
    // La perte arrive à l'encodeur avant que l'image soit finie d'envoyer.
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoLoss(1));
    // Battements courts : le WebSocket doit aussi être lu pendant l'étalement.
    c.hello(20.0).await;
    let (mut repaired_before_end, mut beat_before_end, mut count) = (false, false, 1);
    loop {
        let (pt, marker, _, _, _, _) = tokio::select! {
            r = next_rtp(&server, &h) => r,
            _ = c.wait_heartbeat(), if !beat_before_end => {
                beat_before_end = true;
                continue;
            }
        };
        count += 1;
        if pt == 104 {
            repaired_before_end = true;
        }
        if pt == 103 && marker {
            break;
        }
    }
    assert!(count > 800, "image d'un mégaoctet : {count} paquets");
    assert!(repaired_before_end, "le renvoi est parti après la fin de l'image : la boucle n'a pas lu le NACK pendant l'étalement");
    assert!(beat_before_end, "aucun battement traité avant la fin de l'image : la boucle n'a pas lu le WebSocket pendant l'étalement");
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Un autre participant arrive avec sa vidéo annoncée (op 11 puis op 12).
async fn other_with_video(c: &mut VoiceConn, rx: &mut mpsc::Receiver<VoiceEvent>) {
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    assert_eq!(next(rx).await, VoiceEvent::UserJoined(OTHER));
    c.send(json!({"op": 12, "seq": 2, "d": {
        "user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": OTHER_VIDEO,
        "streams": [{"type": "video", "rid": "100", "ssrc": OTHER_VIDEO, "rtx_ssrc": OTHER_RTX, "active": true, "quality": 100}],
    }})).await;
    assert_eq!(next(rx).await, VoiceEvent::VideoState { user_id: OTHER, active: true });
}

/// RTCP de retour (RR, TWCC) reçus par le serveur pendant `d`, avec leur instant.
async fn feedback_during(server: &FakeVoice, h: &Handshake, d: std::time::Duration) -> Vec<(std::time::Instant, Vec<u8>)> {
    let end = tokio::time::Instant::now() + d;
    let mut out = Vec::new();
    while let Ok(m) = tokio::time::timeout_at(end, server.recv_media(&h.cipher)).await {
        if let Media::Rtcp(plain) = m
            && (plain[1] == 201 || plain[1] == 205)
        {
            out.push((std::time::Instant::now(), plain));
        }
    }
    out
}

/// Pendant la réception d'une vidéo portant l'extension 5 : un rapport de
/// réception par seconde (pour la bonne source) et des retours de transport
/// espacés d'au moins 100 ms, qui décrivent les numéros reçus.
#[tokio::test]
async fn retours_du_spectateur_pendant_la_reception_d_une_video() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    other_with_video(&mut c, &mut rx).await;
    let send = async {
        for k in 0..65u16 {
            let mut header = rtp::header_with(103, true, 500 + k, 90_000 + u32::from(k) * 1_800, OTHER_VIDEO);
            header[0] |= 0x10;
            let mut aad = header.to_vec();
            aad.extend_from_slice(&[0xBE, 0xDE, 0, 1]);
            let tw = 1_000 + k;
            let mut body = vec![0x51, (tw >> 8) as u8, tw as u8, 0];
            body.extend_from_slice(&[0x41, 0x9a, k as u8]);
            server.send_sealed(&h, &aad, &body, 10 + u32::from(k)).await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let (got, ()) = tokio::join!(feedback_during(&server, &h, std::time::Duration::from_millis(1_700)), send);
    let rr: Vec<_> = got.iter().filter(|(_, p)| p[1] == 201).collect();
    let twcc: Vec<_> = got.iter().filter(|(_, p)| p[1] == 205).collect();
    assert!((1..=2).contains(&rr.len()), "un RR par seconde : {}", rr.len());
    let plain = &rr[0].1;
    assert_eq!(plain[0] & 31, 1);
    assert_eq!(u32::from_be_bytes([plain[8], plain[9], plain[10], plain[11]]), OTHER_VIDEO);
    assert!(twcc.len() >= 8, "retours de transport : {}", twcc.len());
    assert_eq!(twcc[0].1[0] & 31, 15);
    assert_eq!(u16::from_be_bytes([twcc[0].1[12], twcc[0].1[13]]), 1_000, "premier numéro décrit");
    for w in twcc.windows(2) {
        let gap = w[1].0.duration_since(w[0].0);
        assert!(gap >= std::time::Duration::from_millis(50), "deux retours de transport à {gap:?}");
    }
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Rien reçu, rien envoyé : une vidéo annoncée mais muette ne déclenche ni RR ni TWCC.
#[tokio::test]
async fn aucun_retour_du_spectateur_quand_rien_n_est_recu() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    other_with_video(&mut c, &mut rx).await;
    let got = feedback_during(&server, &h, std::time::Duration::from_millis(1_500)).await;
    assert!(got.is_empty(), "retours sans rien reçu : {got:?}");
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Prochain PLI de `media` envoyé par le client (autres RTCP sautés).
async fn next_pli(server: &FakeVoice, h: &Handshake, media: u32) {
    loop {
        if let Media::Rtcp(plain) = server.recv_media(&h.cipher).await
            && rtcp::parse(&plain).contains(&rtcp::Feedback::Pli { media })
        {
            return;
        }
    }
}

/// Un émetteur qui se tait sur une image dont le dernier paquet est perdu
/// (écran immobile) : sans nouveau paquet, la minuterie du client abandonne
/// l'image et redemande une image clé ; la suivante reprend le flux.
#[tokio::test]
async fn emetteur_muet_apres_une_perte_retrouve_une_image_apres_pli() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::UserJoined(OTHER));
    c.send(json!({"op": 12, "seq": 2, "d": {
        "user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": OTHER_VIDEO,
        "streams": [{"type": "video", "rid": "100", "ssrc": OTHER_VIDEO, "rtx_ssrc": OTHER_RTX, "active": true, "quality": 100}],
    }})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoState { user_id: OTHER, active: true });
    let first = image(9, 12_000, true);
    let parts = h264::packetize(&first, 1100);
    let mut counter = 10u32;
    server.send_sealed(&h, &rtp::header_with(103, true, 499, 87_000, OTHER_VIDEO), &[0x41, 0x9a], counter).await;
    // Toute l'image sauf son paquet marqué, puis plus rien.
    for (k, p) in parts.iter().enumerate().take(parts.len() - 1) {
        counter += 1;
        server.send_sealed(&h, &rtp::header_with(103, false, 500 + k as u16, 90_000, OTHER_VIDEO), p, counter).await;
    }
    // Le premier PLI part à l'arrivée (image clé attendue), le second à l'abandon.
    next_pli(&server, &h, OTHER_VIDEO).await;
    next_pli(&server, &h, OTHER_VIDEO).await;
    // L'émetteur repart sur une image clé (deux, la première sert de calage).
    let mut seq = 500 + parts.len() as u16 - 1;
    for ts in [180_000u32, 270_000] {
        let img = image(3, 3_000, true);
        let ps = h264::packetize(&img, 1100);
        for (k, p) in ps.iter().enumerate() {
            counter += 1;
            server.send_sealed(&h, &rtp::header_with(103, k + 1 == ps.len(), seq, ts, OTHER_VIDEO), p, counter).await;
            seq += 1;
        }
    }
    match next(&mut rx).await {
        VoiceEvent::Video { user_id, frame } => {
            assert_eq!((user_id, frame.keyframe, frame.ts90k), (OTHER, true, 270_000));
        }
        e => panic!("image attendue, reçu {e:?}"),
    }
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Prochain rapport d'émetteur remonté (les autres événements sont sautés).
async fn next_report(rx: &mut mpsc::Receiver<VoiceEvent>) -> VoiceEvent {
    loop {
        let e = next(rx).await;
        if matches!(e, VoiceEvent::SenderReport { .. }) {
            return e;
        }
    }
}

/// Direct regardé : les rapports d'émetteur du son et de l'image remontent
/// pour la synchronisation, validés (SSRC vue, NTP croissant), et ceux d'une
/// SSRC inconnue sont ignorés.
#[tokio::test]
async fn direct_regarde_rapports_d_emetteur_remontes_et_valides() {
    let mut server = FakeVoice::start().await;
    let mut p = server.params();
    p.kind = ConnKind::Stream { stream_key: format!("guild:{GUILD}:{CHANNEL}:{OTHER}") };
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), p, Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::UserJoined(OTHER));
    c.send(json!({"op": 12, "seq": 2, "d": {
        "user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": OTHER_VIDEO,
        "streams": [{"type": "video", "rid": "100", "ssrc": OTHER_VIDEO, "rtx_ssrc": OTHER_RTX, "active": true, "quality": 100}],
    }})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::VideoState { user_id: OTHER, active: true });
    // Le son de l'auteur : son op 5 donne sa SSRC audio.
    c.send(json!({"op": 5, "d": {"user_id": OTHER.to_string(), "ssrc": 777, "speaking": 2}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Speaking { user_id: OTHER, speaking: true });
    // Un paquet de son et un paquet d'image : les SSRC deviennent connues du filtre.
    server.send_audio(&h, 777, 1, 48_000, 1, b"son").await;
    server.send_sealed(&h, &rtp::header_with(103, true, 500, 90_000, OTHER_VIDEO), &[0x41, 0x9a], 2).await;
    let ntp = 3_900_000_000u64 << 32;
    // Rapport de la SSRC inconnue d'abord : sans suite ; puis le son, l'image, un rapport rejoué, un saut RTP.
    server.send_rtcp_sealed(&h, &rtcp::sender_report(5555, ntp, 1, 1, 1), 3).await;
    server.send_rtcp_sealed(&h, &rtcp::sender_report(777, ntp, 48_480, 1, 1), 4).await;
    assert_eq!(next_report(&mut rx).await, VoiceEvent::SenderReport { user_id: OTHER, video: false, ntp, rtp: 48_480, valid: true });
    server.send_rtcp_sealed(&h, &rtcp::sender_report(OTHER_VIDEO, ntp, 91_500, 1, 1), 5).await;
    assert_eq!(next_report(&mut rx).await, VoiceEvent::SenderReport { user_id: OTHER, video: true, ntp, rtp: 91_500, valid: true });
    server.send_rtcp_sealed(&h, &rtcp::sender_report(777, ntp, 48_480, 1, 1), 6).await;
    assert_eq!(next_report(&mut rx).await, VoiceEvent::SenderReport { user_id: OTHER, video: false, ntp, rtp: 48_480, valid: false });
    server.send_rtcp_sealed(&h, &rtcp::sender_report(777, ntp + (5 << 32), 48_000 * 21, 1, 1), 7).await;
    assert_eq!(next_report(&mut rx).await, VoiceEvent::SenderReport { user_id: OTHER, video: false, ntp: ntp + (5 << 32), rtp: 48_000 * 21, valid: false });
    ctl(&tx, VoiceCtl::Disconnect).await;
}

/// Dans un appel (pas un direct), aucun rapport d'émetteur ne remonte.
#[tokio::test]
async fn appel_sans_rapports_d_emetteur_remontes() {
    let mut server = FakeVoice::start().await;
    let (tx, mut rx) = voice::spawn_with(&tokio::runtime::Handle::current(), server.params(), Box::new(Passthrough), config());
    let mut c = server.accept().await;
    let h = server.handshake(&mut c, &[AES], 0).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::Ready { ssrc: MY_SSRC });
    c.send(json!({"op": 11, "seq": 1, "d": {"user_ids": [OTHER.to_string()]}})).await;
    assert_eq!(next(&mut rx).await, VoiceEvent::UserJoined(OTHER));
    c.send(json!({"op": 12, "seq": 2, "d": {"user_id": OTHER.to_string(), "audio_ssrc": 777, "video_ssrc": 0, "streams": []}})).await;
    c.send(json!({"op": 5, "d": {"user_id": OTHER.to_string(), "ssrc": 777, "speaking": 1}})).await;
    server.send_audio(&h, 777, 1, 48_000, 1, b"son").await;
    server.send_rtcp_sealed(&h, &rtcp::sender_report(777, 3_900_000_000u64 << 32, 48_480, 1, 1), 2).await;
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(400), async {
        loop {
            if let Some(VoiceEvent::SenderReport { .. }) = rx.recv().await {
                return;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "un appel ne remonte pas les rapports d'émetteur");
    ctl(&tx, VoiceCtl::Disconnect).await;
}
