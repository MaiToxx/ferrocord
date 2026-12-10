use super::*;
use std::time::Duration;

const A: u64 = 1001;
const B: u64 = 2002;

fn h264_image(seed: u8, len: usize, key: bool) -> Vec<u8> {
    let mut f = Vec::new();
    if key {
        f.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    }
    f.extend_from_slice(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }]);
    f.extend((0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed) | 1));
    f
}

/// A annonce sa vidéo, B l'apprend par l'op 12 (relayé par le serveur avec `user_id`).
fn pair() -> (Link, Link) {
    let mut a = Link::new(default_offers(), false);
    a.on_ready(&json!({"ssrc": 10, "streams": [{"type": "video", "ssrc": 100, "rtx_ssrc": 101, "rid": "100", "quality": 100, "active": false}]}), 10);
    a.on_session(&json!({"audio_codec": "opus", "video_codec": "H264"}));
    let mut op = a.set_state(true, 1280, 720, 30);
    assert_eq!(op["op"], 12);
    assert_eq!(op["d"]["video_ssrc"], 100);
    assert_eq!(op["d"]["rtx_ssrc"], 101);
    assert_eq!(op["d"]["streams"][0]["max_resolution"], json!({"type": "fixed", "width": 1280, "height": 720}));
    op["d"]["user_id"] = json!(A.to_string());
    let mut b = Link::new(default_offers(), false);
    b.on_ready(&json!({"ssrc": 20}), 20);
    assert_eq!(b.video_ssrc(), 21, "sans streams : SSRC audio + 1");
    assert_eq!(b.on_video_op(&op["d"], B), Some((A, true)));
    assert!(b.owns(100) && b.owns(101) && !b.owns(10));
    (a, b)
}

fn deliver(b: &mut Link, p: &RtpOut, now: Instant) -> Option<Received> {
    let h = &p.header;
    let seq = u16::from_be_bytes([h[2], h[3]]);
    let ts = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
    let ssrc = u32::from_be_bytes([h[8], h[9], h[10], h[11]]);
    b.on_rtp(RtpMeta { ssrc, payload_type: h[1] & 0x7F, seq, ts, marker: h[1] & 0x80 != 0 }, &p.payload, now)
}

#[test]
fn codecs_proposes() {
    let offers = offers(&[Codec::H264, Codec::Vp9, Codec::Av1], &[Codec::H264, Codec::Vp8, Codec::Av1]);
    let c = select_codecs(&offers);
    assert_eq!(c[0], json!({"name": "opus", "type": "audio", "priority": 1000, "payload_type": 120}));
    assert_eq!(c[1], json!({"name": "H264", "type": "video", "priority": 1000, "payload_type": 103, "rtx_payload_type": 104, "encode": true, "decode": true}));
    assert_eq!(c[2]["name"], "VP8");
    assert_eq!(c[2]["priority"], 2000);
    assert_eq!(c[2]["encode"], false);
    // AV1 : reçu seulement, même si la machine sait l'encoder ; VP9 ni décodé ni envoyé : absent.
    assert_eq!(c[3], json!({"name": "AV1", "type": "video", "priority": 3000, "payload_type": 101, "rtx_payload_type": 102, "encode": false, "decode": true}));
    assert_eq!(c.as_array().map(Vec::len), Some(4));
    assert!(c.as_array().into_iter().flatten().all(|c| c["payload_type"] != 96 && c["rtx_payload_type"] != 96));
    assert_eq!(identify_streams(true)[0]["type"], "screen");
    assert!(!Link::new(Vec::new(), false).enabled());
}

#[test]
fn coupure_et_depart() {
    let (mut a, mut b) = pair();
    let off = a.set_state(false, 0, 0, 0);
    assert_eq!(off["d"]["video_ssrc"], 0);
    assert_eq!(off["d"]["streams"], json!([]));
    assert_eq!(a.send_frame(Codec::H264, 0, &h264_image(1, 10, true), Instant::now()).0.len(), 0, "vidéo coupée : rien ne part");
    assert_eq!(b.on_video_op(&json!({"user_id": A.to_string(), "audio_ssrc": 10, "video_ssrc": 0, "streams": []}), B), Some((A, false)));
    assert!(!b.owns(100));
    let (_, mut b) = pair();
    b.user_left(A);
    assert!(!b.owns(100) && !b.owns(101));
}

#[test]
fn grosses_images_pertes_et_retransmissions() {
    let (mut a, mut b) = pair();
    let t = Instant::now();
    let images: Vec<Vec<u8>> = (0..6).map(|i| h264_image(i, if i == 0 { 120_000 } else { 9_000 }, i == 0)).collect();
    let mut pkts = Vec::new();
    for (i, img) in images.iter().enumerate() {
        let (p, sr) = a.send_frame(Codec::H264, 1000 * i as u32, img, t);
        assert_eq!(sr.is_some(), i == 0, "un seul rapport d'émetteur en 5 s");
        pkts.extend(p);
    }
    // Calage du récepteur : un paquet marqué juste avant le flux (fin d'une image précédente).
    let first = u16::from_be_bytes([pkts[0].header[2], pkts[0].header[3]]);
    let r = b.on_rtp(RtpMeta { ssrc: 100, payload_type: 103, seq: first.wrapping_sub(1), ts: 0, marker: true }, &[0x41, 1], t).unwrap_or_default();
    assert!(r.frames.is_empty());
    // Deux paquets perdus : un dans l'image clé, un dans la troisième image.
    let lost = [5usize, pkts.len() - 12];
    let t1 = t + Duration::from_secs(1);
    let mut frames = Vec::new();
    let mut feedback = Vec::new();
    for (k, p) in pkts.iter().enumerate() {
        if lost.contains(&k) {
            continue;
        }
        let r = deliver(&mut b, p, t1).unwrap_or_default();
        assert_eq!(r.user_id, A);
        frames.extend(r.frames);
        feedback.extend(r.rtcp);
    }
    assert!(frames.is_empty(), "tout attend l'image clé incomplète");
    assert!(!feedback.is_empty());
    // A reçoit les NACK et retransmet par RTX.
    let mut rtx = Vec::new();
    for f in &feedback {
        let fb = a.on_rtcp(f);
        rtx.extend(fb.retransmit);
    }
    assert_eq!(rtx.len(), 2);
    assert!(rtx.iter().all(|p| p.header[1] & 0x7F == 104 && p.header[8..12] == 101u32.to_be_bytes()));
    for p in &rtx {
        frames.extend(deliver(&mut b, p, t1).unwrap_or_default().frames);
    }
    assert_eq!(frames.len(), images.len());
    assert!(frames[0].keyframe && !frames[1].keyframe);
    for (f, img) in frames.iter().zip(&images) {
        assert_eq!(&f.data, img);
    }
    // Retransmission en double : ignorée.
    assert!(deliver(&mut b, &rtx[0], t1).unwrap_or_default().frames.is_empty());
}

#[test]
fn demandes_d_image_cle_dans_les_deux_sens() {
    let (mut a, mut b) = pair();
    let req = b.request_keyframe(A, Instant::now()).unwrap_or_default();
    let parsed = rtcp::parse(&req);
    assert_eq!(parsed.len(), 1, "un PLI seul : le FIR est réservé au chien de garde");
    assert!(a.on_rtcp(&req).keyframe);
    // Un PLI pour une autre SSRC ne concerne pas A.
    assert!(!a.on_rtcp(&rtcp::pli(5, 999)).keyframe);
    assert!(a.on_rtcp(&rtcp::fir(5, 100, 1)).keyframe);
    a.set_state(false, 0, 0, 0);
    assert!(!a.on_rtcp(&rtcp::pli(5, 100)).keyframe, "vidéo coupée : pas d'image clé à forcer");
    assert!(b.request_keyframe(9999, Instant::now()).is_none());
}

fn is_pli(p: &[u8]) -> bool {
    rtcp::parse(p).iter().any(|f| matches!(f, rtcp::Feedback::Pli { .. }))
}

/// PLI portés par un tic (récepteur et chien de garde).
fn plis(tk: &Tick) -> usize {
    tk.received.iter().flat_map(|r| &r.rtcp).chain(&tk.rtcp).filter(|p| is_pli(p)).count()
}

/// B reçoit de A une image clé complète (son récepteur existe et a rendu l'image).
fn primed_pair(t: Instant) -> (Link, Link) {
    let (mut a, mut b) = pair();
    let (pkts, _) = a.send_frame(Codec::H264, 0, &h264_image(1, 2_000, true), t);
    let first = u16::from_be_bytes([pkts[0].header[2], pkts[0].header[3]]);
    b.on_rtp(RtpMeta { ssrc: 100, payload_type: 103, seq: first.wrapping_sub(1), ts: 0, marker: true }, &[0x41, 1], t);
    let frames: usize = pkts.iter().filter_map(|p| deliver(&mut b, p, t)).map(|r| r.frames.len()).sum();
    assert_eq!(frames, 1, "image clé rendue");
    (a, b)
}

#[test]
fn deux_demandes_d_image_cle_proches_ne_font_qu_un_pli() {
    let t = Instant::now();
    let (_, mut b) = primed_pair(t);
    // Le PLI du départ du flux est parti à `t` : on se place une seconde plus tard.
    let t = t + Duration::from_secs(1);
    let first = b.request_keyframe(A, t);
    assert!(first.is_some_and(|p| rtcp::parse(&p).len() == 1));
    assert!(b.request_keyframe(A, t + Duration::from_millis(10)).is_none(), "un PLI vient de partir");
    // Le récepteur ne redemande pas non plus aussitôt : une seule file de demandes.
    assert_eq!(plis(&b.tick(t + Duration::from_millis(40))), 0);
    // Plus tard, la demande reste voulue : le PLI repart une fois.
    assert_eq!(plis(&b.tick(t + Duration::from_millis(600))), 1);
    assert!(b.request_keyframe(A, t + Duration::from_millis(650)).is_none());
}

#[test]
fn le_chien_de_garde_ne_jette_pas_les_images_p_d_un_ecran_immobile() {
    let t = Instant::now();
    let (mut a, mut b) = primed_pair(t);
    b.set_wants(&[(A, 100)]);
    b.tick(t);
    // Flux muet pendant 1,5 s : le chien de garde demande une image clé (PLI et FIR)...
    let dog = |tk: &Tick| tk.rtcp.iter().find(|p| rtcp::parse(p).len() == 2).cloned();
    let tk = b.tick(t + Duration::from_millis(1500));
    let first_dog = dog(&tk).expect("PLI et FIR du chien de garde");
    // ... sans jeter la suite : les images P qui reviennent sortent.
    let later = t + Duration::from_millis(1600);
    let (pkts, _) = a.send_frame(Codec::H264, 3000, &h264_image(2, 700, false), later);
    let out: usize = pkts.iter().filter_map(|p| deliver(&mut b, p, later)).map(|r| r.frames.len()).sum();
    assert_eq!(out, 1, "image P rendue après le chien de garde");
    // Même demande, même numéro FIR, tant que l'image clé n'est pas venue.
    let again = b.tick(t + Duration::from_millis(2700));
    assert_eq!(dog(&again), Some(first_dog.clone()), "numéro FIR inchangé");
    // Une image clé close la demande : la suivante a un autre numéro.
    let key_at = t + Duration::from_millis(2800);
    let (pkts, _) = a.send_frame(Codec::H264, 6000, &h264_image(3, 700, true), key_at);
    for p in &pkts {
        deliver(&mut b, p, key_at);
    }
    let next = dog(&b.tick(t + Duration::from_millis(4000))).expect("nouvelle demande");
    assert_ne!(next, first_dog, "nouvelle demande, nouveau numéro FIR");
}

#[test]
fn pas_de_pli_en_boucle_avant_les_cles_de_bout_en_bout() {
    let t = Instant::now();
    let (_, mut b) = primed_pair(t);
    b.set_wants(&[(A, 100)]);
    b.tick(t);
    let pli_count = plis;
    // Image perdue faute de clés : l'image clé reste voulue, mais rien ne part.
    b.lost_frame_waiting_keys(A);
    for ms in [600, 1200, 1800, 2400] {
        let tk = b.tick(t + Duration::from_millis(ms));
        assert_eq!(pli_count(&tk), 0, "{ms} ms");
    }
    // Les clés sont installées : une demande part, une seule.
    b.keys_ready(|u| u == A);
    let tk = b.tick(t + Duration::from_millis(2500));
    assert_eq!(pli_count(&tk), 1);
    let tk = b.tick(t + Duration::from_millis(2600));
    assert_eq!(pli_count(&tk), 0, "au rythme borné");
}

#[test]
fn codec_non_negocie_ou_inconnu() {
    let (mut a, mut b) = pair();
    assert!(a.send_frame(Codec::Vp8, 0, &[0x10; 30], Instant::now()).0.is_empty(), "VP8 non négocié");
    assert!(b.on_rtp(RtpMeta { ssrc: 100, payload_type: 77, seq: 1, ts: 0, marker: true }, &[1], Instant::now()).is_none(), "type de charge inconnu");
}

#[test]
fn media_sink_wants() {
    let (_, mut b) = pair();
    // Op 15 : clé = SSRC vidéo principale de A (pas RTX), valeur bornée à 100.
    assert_eq!(b.set_wants(&[(A, 250)]), Some(json!({"op": 15, "d": {"100": 100}})));
    assert_eq!(b.set_wants(&[(A, 100)]), None, "rien de changé");
    assert_eq!(b.set_wants(&[(A, 0)]), Some(json!({"op": 15, "d": {"100": 0}})));
    // Personne sans SSRC connue : retenue, envoyée après son op 12.
    assert_eq!(b.set_wants(&[(3003, 50)]), Some(json!({"op": 15, "d": {"100": 0}})));
    assert!(b.wanted(3003) && !b.wanted(4004));
    b.on_video_op(&json!({"user_id": "3003", "audio_ssrc": 30, "video_ssrc": 300}), B);
    assert_eq!(b.wants_op(), Some(json!({"op": 15, "d": {"100": 0, "300": 50}})));
}

#[test]
fn offre_vp8_et_bascule_du_codec_d_envoi() {
    let both = [Codec::H264, Codec::Vp8];
    let all = offers(&both, &both);
    let c = select_codecs(&all);
    assert_eq!(c[1]["name"], "H264", "H.264 d'abord");
    assert_eq!(c[2], json!({"name": "VP8", "type": "video", "priority": 2000, "payload_type": 105, "rtx_payload_type": 106, "encode": true, "decode": true}));
    // VP8 décodé seulement ; AV1 jamais proposé (pas de paquétiseur).
    assert_eq!(offers(&[Codec::H264], &[Codec::H264, Codec::Vp8, Codec::Av1])[1], CodecOffer::new(Codec::Vp8, false, true));
    assert_eq!(offers(&[Codec::H264], &[Codec::H264]), default_offers());

    let mut a = Link::new(all.clone(), false);
    a.on_ready(&json!({"ssrc": 10, "streams": [{"ssrc": 100, "rtx_ssrc": 101}]}), 10);
    assert_eq!(a.send_codec(), Some(Codec::H264), "avant la Session Description : le premier encodable");
    a.on_session(&json!({"video_codec": "VP8"}));
    assert_eq!(a.send_codec(), Some(Codec::Vp8));
    let mut op = a.set_state(true, 640, 360, 30);
    op["d"]["user_id"] = json!(A.to_string());
    let mut b = Link::new(all, false);
    b.on_ready(&json!({"ssrc": 20}), 20);
    b.on_video_op(&op["d"], B);
    let now = Instant::now();
    assert!(a.send_frame(Codec::H264, 0, &h264_image(1, 50, true), now).0.is_empty(), "H.264 n'est plus le codec négocié");
    let mut key = vec![0x50, 0x0c, 0x00, 0x9d, 0x01, 0x2a, 0x80, 0x02, 0x68, 0x01];
    key.extend((0..3000u32).map(|i| i as u8));
    let (pkts, _) = a.send_frame(Codec::Vp8, 0, &key, now);
    assert!(pkts.len() > 2 && pkts.iter().all(|p| p.header[1] & 0x7f == 105));
    // Le premier paquet ferme une image factice : B se cale sur la suivante.
    let mut frames = Vec::new();
    for p in &pkts {
        let r = deliver(&mut b, p, now).expect("paquet VP8 accepté");
        assert_eq!(r.codec, Some(Codec::Vp8));
        frames.extend(r.frames);
    }
    let (pkts, _) = a.send_frame(Codec::Vp8, 3000, &key, now);
    for p in &pkts {
        frames.extend(deliver(&mut b, p, now).expect("paquet").frames);
    }
    assert_eq!(frames.last().map(|f| (f.keyframe, f.data.clone())), Some((true, key)));
    // Session Update : retour à H.264.
    a.on_session(&json!({"video_codec": "H264"}));
    assert_eq!(a.send_codec(), Some(Codec::H264));
}

#[test]
fn vp9_et_av1_recus_sans_etre_envoyes() {
    let mut b = Link::new(offers(&[Codec::H264, Codec::Av1], &[Codec::H264, Codec::Vp9, Codec::Av1]), false);
    b.on_ready(&json!({"streams": []}), 20);
    let op = json!({"user_id": A.to_string(), "audio_ssrc": 10, "video_ssrc": 100, "streams": [{"ssrc": 100, "rtx_ssrc": 101, "active": true}]});
    assert_eq!(b.on_video_op(&op, B), Some((A, true)));
    // La passerelle choisit AV1 : on ne sait pas l'envoyer, l'envoi reste en H.264.
    b.on_session(&json!({"video_codec": "AV1"}));
    assert_eq!(b.send_codec(), Some(Codec::H264));
    let now = Instant::now();
    let meta = |payload_type, seq| RtpMeta { ssrc: 100, payload_type, seq, ts: 9000, marker: true };
    // Chaque récepteur se cale d'abord sur une fin d'image.
    assert!(b.on_rtp(meta(107, 1), &[0x0c, 0], now).is_some_and(|r| r.frames.is_empty()));
    let r = b.on_rtp(meta(107, 2), &[0x0c, 1, 2, 3], now).unwrap_or_else(|| panic!("VP9 accepté"));
    assert_eq!(r.codec, Some(Codec::Vp9));
    assert_eq!(r.frames, vec![Assembled { ts: 9000, keyframe: true, data: vec![1, 2, 3] }]);
    // Le même flux passe en AV1 : nouveau récepteur, image clé au bit N.
    assert!(b.on_rtp(meta(101, 3), &[0x10, 0x30, 0], now).is_some_and(|r| r.frames.is_empty()));
    let r = b.on_rtp(meta(101, 4), &[0x18, 0x08, 0xaa], now).unwrap_or_else(|| panic!("AV1 accepté"));
    assert_eq!(r.codec, Some(Codec::Av1));
    assert_eq!(r.frames, vec![Assembled { ts: 9000, keyframe: true, data: vec![0x08, 0xaa] }]);
    // Paquet abîmé : pas d'image, et une image clé est redemandée.
    let r = b.on_rtp(meta(101, 5), &[0x80, 1], now).unwrap_or_else(|| panic!("AV1 accepté"));
    assert!(r.frames.is_empty());
    // Codec non annoncé en réception : paquet ignoré.
    let mut c = Link::new(offers(&[Codec::H264], &[Codec::H264]), false);
    c.on_ready(&json!({"streams": []}), 20);
    assert_eq!(c.on_video_op(&op, B), Some((A, true)));
    assert!(c.on_rtp(meta(107, 1), &[0x0c, 0], now).is_none());
    assert!(c.on_rtp(meta(101, 1), &[0x18, 0x08, 0xaa], now).is_none());
}

fn op12_de_a() -> Value {
    json!({"user_id": A.to_string(), "audio_ssrc": 10, "video_ssrc": 100, "streams": [{"type": "video", "ssrc": 100, "rtx_ssrc": 101, "active": true}]})
}

fn header_seq_ts(p: &RtpOut) -> (u16, u32) {
    (u16::from_be_bytes([p.header[2], p.header[3]]), u32::from_be_bytes([p.header[4], p.header[5], p.header[6], p.header[7]]))
}

#[test]
fn op_12_inchangee_garde_le_recepteur() {
    let (mut a, mut b) = pair();
    let t = Instant::now();
    let imgs = [h264_image(0, 400, true), h264_image(1, 400, false), h264_image(2, 400, false)];
    let sent: Vec<Vec<RtpOut>> = imgs.iter().enumerate().map(|(i, img)| a.send_frame(Codec::H264, 3000 * i as u32, img, t).0).collect();
    let (first, _) = header_seq_ts(&sent[0][0]);
    let r = b.on_rtp(RtpMeta { ssrc: 100, payload_type: 103, seq: first.wrapping_sub(1), ts: 0, marker: true }, &[0x41, 1], t);
    assert!(r.is_some());
    let mut frames = Vec::new();
    for p in &sent[0] {
        frames.extend(deliver(&mut b, p, t).unwrap_or_default().frames);
    }
    assert_eq!(frames.len(), 1);
    // Le serveur répète la même annonce : le flux continue sans repasser par l'image clé.
    assert_eq!(b.on_video_op(&op12_de_a(), B), Some((A, true)));
    assert!(b.owns(100) && b.owns(101));
    let t1 = t + Duration::from_secs(1);
    for p in &sent[1] {
        let r = deliver(&mut b, p, t1).unwrap_or_default();
        assert!(r.rtcp.is_empty(), "pas de demande d'image clé");
        frames.extend(r.frames);
    }
    assert_eq!(frames.len(), 2, "l'image P sort");
    // Un changement de SSRC refait le récepteur.
    let mut other = op12_de_a();
    other["video_ssrc"] = json!(200);
    other["streams"] = json!([{"ssrc": 200, "rtx_ssrc": 201, "active": true}]);
    assert_eq!(b.on_video_op(&other, B), Some((A, true)));
    assert!(b.owns(200) && !b.owns(100) && !b.owns(101));
}

#[test]
fn rtx_d_un_ancien_codec_ne_refait_pas_le_recepteur() {
    let both = [Codec::H264, Codec::Vp8];
    let mut b = Link::new(offers(&both, &both), false);
    b.on_ready(&json!({"ssrc": 20}), 20);
    b.on_video_op(&op12_de_a(), B);
    let t = Instant::now();
    let media = |pt: u8, seq: u16| RtpMeta { ssrc: 100, payload_type: pt, seq, ts: 0, marker: true };
    assert!(b.on_rtp(media(103, 1), &[0x41, 1], t).is_some());
    assert_eq!(b.remotes[&100].rx.as_ref().map(Receiver::codec), Some(Codec::H264));
    // L'émetteur passe à VP8 : un paquet média change le codec.
    assert!(b.on_rtp(media(105, 2), &[0x10, 1], t).is_some());
    assert_eq!(b.remotes[&100].rx.as_ref().map(Receiver::codec), Some(Codec::Vp8));
    // Un RTX de l'ancien codec (H.264, type 104) est jeté.
    let rtx = RtpMeta { ssrc: 101, payload_type: 104, seq: 9, ts: 0, marker: true };
    assert!(b.on_rtp(rtx, &[0, 1, 0x41, 1], t).is_none());
    assert_eq!(b.remotes[&100].rx.as_ref().map(Receiver::codec), Some(Codec::Vp8));
}

#[test]
fn numeros_continus_apres_coupure_et_rallumage() {
    let (mut a, _b) = pair();
    let t = Instant::now();
    let mut heads = Vec::new();
    let mut send = |a: &mut Link, n: u32| {
        for i in 0..n {
            let img = h264_image(i as u8, 3000, i == 0);
            heads.extend(a.send_frame(Codec::H264, 3000 * i, &img, t).0.iter().map(|p| (header_seq_ts(p), p.header[1] & 0x80 != 0)));
        }
    };
    send(&mut a, 10);
    a.set_state(false, 0, 0, 0);
    a.set_state(true, 1280, 720, 30);
    // L'horloge de capture repart de zéro à la reprise.
    send(&mut a, 10);
    assert!(heads.windows(2).all(|w| w[1].0.0 == w[0].0.0.wrapping_add(1)), "numéros consécutifs");
    // Un horodatage par image, croissant d'au moins une période.
    let per_frame: Vec<u32> = heads.iter().filter(|h| h.1).map(|h| h.0.1).collect();
    assert_eq!(per_frame.len(), 20);
    assert!(per_frame.windows(2).all(|w| w[1].wrapping_sub(w[0]) as i32 >= 3000), "{per_frame:?}");
}

#[test]
fn numeros_continus_apres_changement_de_codec() {
    let both = [Codec::H264, Codec::Vp8];
    let mut a = Link::new(offers(&both, &both), false);
    a.on_ready(&json!({"ssrc": 10, "streams": [{"ssrc": 100, "rtx_ssrc": 101}]}), 10);
    a.on_session(&json!({"video_codec": "H264"}));
    a.set_state(true, 640, 360, 30);
    let t = Instant::now();
    let mut heads = Vec::new();
    for i in 0..5u32 {
        heads.extend(a.send_frame(Codec::H264, 3000 * i, &h264_image(i as u8, 200, i == 0), t).0.iter().map(header_seq_ts));
    }
    a.on_session(&json!({"video_codec": "VP8"}));
    let mut key = vec![0x50, 0x0c, 0x00, 0x9d, 0x01, 0x2a, 0x80, 0x02, 0x68, 0x01];
    key.extend((0..200u32).map(|i| i as u8));
    for i in 5..8u32 {
        heads.extend(a.send_frame(Codec::Vp8, 3000 * i, &key, t).0.iter().map(header_seq_ts));
    }
    assert!(heads.windows(2).all(|w| w[1].0 == w[0].0.wrapping_add(1)), "numéros consécutifs");
    let mut stamps: Vec<u32> = heads.iter().map(|h| h.1).collect();
    stamps.dedup();
    assert_eq!(stamps.len(), 8);
    assert!(stamps.windows(2).all(|w| w[1].wrapping_sub(w[0]) as i32 >= 3000));
}

#[test]
fn coupure_longue_horodatage_selon_le_temps_ecoule() {
    let (mut a, _b) = pair();
    let t = Instant::now();
    let stamp = |a: &mut Link, ts: u32, t: Instant| header_seq_ts(&a.send_frame(Codec::H264, ts, &h264_image(1, 200, true), t).0[0]).1;
    let before = stamp(&mut a, 3000, t);
    a.set_state(false, 0, 0, 0);
    a.set_state(true, 1280, 720, 30);
    // Deux secondes plus tard, la capture repart de zéro.
    let after = stamp(&mut a, 0, t + Duration::from_secs(2));
    assert!(after.wrapping_sub(before) as i32 >= 180_000, "{before} puis {after}");
}

#[test]
fn minuterie_chien_de_garde_et_op_15() {
    let (_, mut b) = pair();
    let t0 = Instant::now();
    // Rien de regardé : la minuterie ne dit rien, même longtemps après.
    let t = b.tick(t0 + Duration::from_secs(30));
    assert!(t.rtcp.is_empty() && t.wants.is_none() && t.received.is_empty());
    // Regardé : le premier tic arme l'horloge sans rien envoyer.
    b.set_wants(&[(A, 100)]);
    assert!(b.receiving());
    let t = b.tick(t0);
    assert!(t.rtcp.is_empty() && t.wants.is_none());
    let t = b.tick(t0 + Duration::from_millis(900));
    assert!(t.rtcp.is_empty() && t.wants.is_none());
    // Une seconde sans image : image clé redemandée (PLI et FIR) et op 15.
    let t = b.tick(t0 + Duration::from_millis(1000));
    assert_eq!(t.rtcp.len(), 1);
    assert_eq!(rtcp::parse(&t.rtcp[0]).len(), 2);
    assert_eq!(t.wants, Some(json!({"op": 15, "d": {"100": 100}})));
    // Pendant le blocage : au plus un PLI et une op 15 par seconde.
    for ms in [1040, 1500, 1990] {
        let t = b.tick(t0 + Duration::from_millis(ms));
        assert!(t.rtcp.is_empty() && t.wants.is_none(), "{ms} ms");
    }
    let t = b.tick(t0 + Duration::from_millis(2000));
    assert_eq!((t.rtcp.len(), t.wants.is_some()), (1, true));
    // Hors blocage, l'op 15 repart toutes les 5 s : ici le flux est regardé
    // avec une image rendue à chaque seconde (simulée par `since`).
    let (_, mut c) = pair();
    c.set_wants(&[(A, 100)]);
    c.tick(t0);
    let mut sent = 0;
    for s in 1..=11u64 {
        for r in c.remotes.values_mut() {
            r.since = Some(t0 + Duration::from_secs(s));
        }
        let t = c.tick(t0 + Duration::from_secs(s));
        assert!(t.rtcp.is_empty(), "image rendue : pas de PLI");
        sent += usize::from(t.wants.is_some());
    }
    assert_eq!(sent, 2, "op 15 à 5 s et à 10 s");
    // Qualité 0 : plus regardé, plus rien.
    c.set_wants(&[(A, 0)]);
    let t = c.tick(t0 + Duration::from_secs(60));
    assert!(t.rtcp.is_empty() && t.wants.is_none());
}

#[test]
fn minuterie_relance_les_nack_sans_nouveau_paquet() {
    let (mut a, mut b) = pair();
    let t = Instant::now();
    let (pkts, _) = a.send_frame(Codec::H264, 0, &h264_image(1, 9_000, true), t);
    let first = u16::from_be_bytes([pkts[0].header[2], pkts[0].header[3]]);
    b.on_rtp(RtpMeta { ssrc: 100, payload_type: 103, seq: first.wrapping_sub(1), ts: 0, marker: true }, &[0x41, 1], t);
    // Un paquet du milieu perdu : un NACK à l'arrivée, puis aucun paquet.
    let mut nacks = 0;
    for (k, p) in pkts.iter().enumerate() {
        if k == 3 {
            continue;
        }
        nacks += deliver(&mut b, p, t).map_or(0, |r| r.rtcp.len());
    }
    assert_eq!(nacks, 1);
    let early = b.tick(t + Duration::from_millis(40));
    assert!(early.received.is_empty(), "pas avant 100 ms");
    let again = b.tick(t + Duration::from_millis(100));
    assert_eq!(again.received.len(), 1);
    assert_eq!(again.received[0].user_id, A);
    assert!(rtcp::parse(&again.received[0].rtcp[0]).iter().any(|f| matches!(f, rtcp::Feedback::Nack { media: 100, .. })));
}

#[test]
fn minuterie_se_tait_pour_une_qualite_voulue_a_zero() {
    let (mut a, mut b) = pair();
    let t = Instant::now();
    let (pkts, _) = a.send_frame(Codec::H264, 0, &h264_image(1, 9_000, false), t);
    let first = u16::from_be_bytes([pkts[0].header[2], pkts[0].header[3]]);
    b.on_rtp(RtpMeta { ssrc: 100, payload_type: 103, seq: first.wrapping_sub(1), ts: 0, marker: true }, &[0x41, 1], t);
    // Quelques paquets d'une image P, sans image clé : le récepteur attend une clé.
    for p in pkts.iter().take(3) {
        deliver(&mut b, p, t);
    }
    // Tuile sortie du champ : plus de NACK ni de PLI vers un flux non regardé.
    b.set_wants(&[(A, 0)]);
    for s in [1, 2] {
        let tk = b.tick(t + Duration::from_secs(s));
        assert!(tk.received.is_empty() && tk.rtcp.is_empty(), "{s} s");
    }
}
