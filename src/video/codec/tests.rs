//! Encodage puis décodage de mires synthétiques, pour chaque paire
//! encodeur/décodeur présente sur la machine : OpenH264 (toujours là),
//! l'encodeur matériel et le décodeur de Windows (sautés, avec un message,
//! s'ils manquent). Les paires croisées vérifient que les flux s'échangent.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::*;
use crate::video::{Codec, EncodedFrame, Frame, FrameData};

type MakeEnc = fn(u32, u32, u32, u32) -> Option<Box<dyn Encoder>>;
type MakeDec = fn() -> Option<Box<dyn Decoder>>;

struct Pair {
    name: String,
    enc: MakeEnc,
    dec: MakeDec,
}

/// Paires disponibles ; les composants absents sont signalés puis sautés.
fn pairs() -> Vec<Pair> {
    let encs: [(&str, MakeEnc); 2] = [("OpenH264", software_encoder), ("matériel MF", hardware_encoder)];
    let decs: [(&str, MakeDec); 2] = [("OpenH264", software_decoder), ("Windows MF", system_decoder)];
    let mut out = Vec::new();
    for (en, e) in encs {
        if e(320, 240, 30, 1_000_000).is_none() {
            eprintln!("encodeur {en} absent : sauté");
            continue;
        }
        for (dn, d) in decs {
            if d().is_none() {
                eprintln!("décodeur {dn} absent : sauté");
                continue;
            }
            out.push(Pair { name: format!("{en} → {dn}"), enc: e, dec: d });
        }
    }
    out
}

impl Pair {
    fn make(&self) -> (Box<dyn Encoder>, Box<dyn Decoder>) {
        ((self.enc)(320, 240, 30, 1_500_000).expect("encodeur"), (self.dec)().expect("décodeur"))
    }
}

/// Mire mobile : dégradés et damier qui se déplacent avec `t`.
pub(super) fn pattern(w: u32, h: u32, t: u32) -> Frame {
    let (wu, hu) = (w as usize, h as usize);
    let (cw, ch) = (wu.div_ceil(2), hu.div_ceil(2));
    let mut y = vec![0u8; wu * hu];
    for (i, p) in y.iter_mut().enumerate() {
        let (x, r) = ((i % wu) as u32 + t * 3, (i / wu) as u32 + t);
        let check = if ((x / 16) + (r / 16)) % 2 == 0 { 40 } else { 0 };
        *p = (16 + (x * 2 + r) % 180 + check) as u8;
    }
    let u = (0..cw * ch).map(|i| (64 + (i % cw) * 128 / cw.max(1)) as u8).collect();
    let v = (0..cw * ch).map(|i| (64 + (i / cw) * 128 / ch.max(1)) as u8).collect();
    Frame { width: w, height: h, pts_us: u64::from(t) * 33_333, data: FrameData::I420 { y, u, v } }
}

pub(super) fn luma(f: &Frame) -> &[u8] {
    match &f.data {
        FrameData::I420 { y, .. } => y,
        FrameData::Bgra(_) | FrameData::Nv12 { .. } => panic!("I420 attendu"),
    }
}

/// PSNR de la luminance, sur la zone commune (le décodé peut être rogné d'une colonne/ligne).
pub(super) fn psnr(a: &Frame, b: &Frame) -> f64 {
    let (w, h) = (a.width.min(b.width) as usize, a.height.min(b.height) as usize);
    let (ya, yb) = (luma(a), luma(b));
    let mut se = 0f64;
    for r in 0..h {
        for c in 0..w {
            let d = f64::from(ya[r * a.width as usize + c]) - f64::from(yb[r * b.width as usize + c]);
            se += d * d;
        }
    }
    let mse = se / (w * h) as f64;
    if mse == 0.0 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() }
}

/// Temps laissé à un encodeur asynchrone pour rendre l'image d'un appel.
/// Borne, pas durée : l'attente s'arrête dès que l'image sort. Les anciennes
/// chutes (« une image encodée attendue », novembre) venaient de ce que
/// l'essai ne disposait que des 33 ms d'`encode` ; `frames_of` attend la sortie
/// tardive depuis ce temps-là. 15 s ne sont qu'une marge pour une machine
/// saturée. Revers : un encodeur matériel muet fait durer l'essai tout ce
/// temps à chaque appel avant l'échec.
const LATE: Duration = Duration::from_secs(15);

/// Un seul essai à la fois ouvre des encodeurs et des décodeurs : plusieurs
/// sessions matérielles de front se ralentissent, et certaines cartes en
/// limitent le nombre (l'encodeur passerait alors pour absent).
static CODECS: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    // Un essai qui échoue ne condamne pas les suivants.
    CODECS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Images d'un appel à `encode`, celle qui sort en retard comprise.
///
/// L'encodeur matériel est asynchrone : `encode` attend sa sortie une
/// période d'image (33 ms), puis la laisse à l'appel suivant. Sur une
/// machine chargée (la suite elle-même, un jeu, OBS) elle arrive après ; un
/// essai qui compare image par image en voyait alors zéro pour cet appel et
/// deux au suivant. Sept passes rouges sans défaut dans le code (audit
/// 0.1.53). Ici on l'attend.
fn frames_of(enc: &mut dyn Encoder, f: &Frame, key: bool) -> Vec<EncodedFrame> {
    let mut out = enc.encode(f, key).expect("encodage");
    if out.is_empty() {
        out = enc.late(LATE).expect("sortie tardive");
    }
    out
}

fn one(enc: &mut dyn Encoder, f: &Frame, key: bool) -> EncodedFrame {
    let mut out = frames_of(enc, f, key);
    assert_eq!(out.len(), 1, "une image encodée attendue");
    out.remove(0)
}

/// Encodeur asynchrone factice : rend chaque image un appel plus tard, ou
/// quand on l'attend.
struct Lagging {
    held: Option<EncodedFrame>,
    n: u32,
}

impl Encoder for Lagging {
    fn encode(&mut self, _: &Frame, _: bool) -> Result<Vec<EncodedFrame>, CodecError> {
        self.n += 1;
        let now = EncodedFrame { codec: Codec::H264, keyframe: self.n == 1, ts90k: self.n, data: vec![0, 0, 1] };
        Ok(self.held.replace(now).into_iter().collect())
    }
    fn set_bitrate(&mut self, _: u32) {}
    fn late(&mut self, _: Duration) -> Result<Vec<EncodedFrame>, CodecError> {
        Ok(self.held.take().into_iter().collect())
    }
}

/// L'image d'un appel est attendue quand elle sort en retard : une par
/// appel, dans l'ordre, sans doublon à l'appel suivant.
#[test]
fn a_late_frame_is_waited_for() {
    let mut enc = Lagging { held: None, n: 0 };
    let f = pattern(16, 16, 0);
    let got: Vec<u32> = (0..4).map(|_| one(&mut enc, &f, false).ts90k).collect();
    assert_eq!(got, [1, 2, 3, 4]);
    // Sans attente, le même encodeur ne rend rien au premier appel.
    let mut enc = Lagging { held: None, n: 0 };
    assert!(enc.encode(&f, false).expect("encodage").is_empty());
    assert_eq!(enc.encode(&f, false).expect("encodage").len(), 1);
    // Un encodeur synchrone n'a jamais rien en attente.
    let mut soft = software_encoder(320, 240, 30, 1_000_000).expect("OpenH264");
    assert!(soft.late(Duration::ZERO).expect("attente").is_empty());
}

#[test]
fn aller_retour_psnr() {
    let _alone = alone();
    for p in pairs() {
        let (mut enc, mut dec) = p.make();
        for t in 0..20 {
            let src = pattern(320, 240, t);
            let e = one(enc.as_mut(), &src, false);
            assert_eq!(e.codec, Codec::H264);
            assert!(e.data.starts_with(&[0, 0, 0, 1]) || e.data.starts_with(&[0, 0, 1]), "{} : Annex B attendu", p.name);
            // Ensuite, la détection de changement de scène peut aussi en placer.
            if t == 0 {
                assert!(e.keyframe, "{}", p.name);
            }
            assert_eq!(e.ts90k, (u64::from(t) * 33_333 * 9 / 100) as u32, "{}", p.name);
            let d = dec.decode(&e).unwrap_or_else(|x| panic!("{} image {t} : {x:?}", p.name)).unwrap_or_else(|| panic!("{} image {t} : rien décodé", p.name));
            assert_eq!((d.width, d.height), (320, 240), "{}", p.name);
            assert!(d.is_consistent());
            let q = psnr(&src, &d);
            assert!(q > 32.0, "{} : PSNR {q:.1} dB à l'image {t}", p.name);
        }
    }
}

/// Le SPS de chaque encodeur H.264 de cette machine se lit, sort conforme
/// de la mise en forme d'envoi (les clients officiels ne le réécriront pas,
/// DAVE reste valide) et les images mises en forme se décodent toujours.
#[test]
fn sps_des_encodeurs_conforme_apres_mise_en_forme() {
    let _alone = alone();
    use crate::net::voice::video::h264;
    let list = [("ordinaire", encoder(Codec::H264, 640, 360, 30, 1_000_000)), ("repli", fallback_encoder(Codec::H264, 640, 360, 30, 1_000_000))];
    for (name, enc) in list {
        let Some(mut enc) = enc else { continue };
        let Some(mut dec) = decoder(Codec::H264) else { continue };
        let mut norm = h264::Normalizer::default();
        let (mut seen, mut shown) = (false, 0);
        for t in 0..12 {
            for f in enc.encode(&pattern(640, 360, t), t == 0 || t == 6).unwrap_or_else(|e| panic!("{name} : {e:?}")) {
                let before = h264::nal_units(&f.data).into_iter().find(|n| h264::nal_type(n) == h264::NAL_SPS).map(h264::sps_conforming);
                let data = norm.frame(&f.data);
                for n in h264::nal_units(&data).into_iter().filter(|n| h264::nal_type(n) == h264::NAL_SPS) {
                    seen = true;
                    assert_eq!(h264::sps_conforming(n), Some(true), "{name} : SPS {n:02x?} (avant : {before:?})");
                }
                if f.keyframe {
                    assert!(h264::nal_units(&data).iter().any(|n| h264::nal_type(n) == h264::NAL_SPS), "{name} : image clé sans SPS");
                    eprintln!("{name} : SPS conforme avant mise en forme : {before:?}");
                }
                if dec.decode(&EncodedFrame { data, ..f }).unwrap_or_else(|e| panic!("{name} : {e:?}")).is_some() {
                    shown += 1;
                }
            }
        }
        assert!(seen && shown >= 6, "{name} : {shown} images décodées");
    }
}

#[test]
fn image_cle_forcee() {
    let _alone = alone();
    for p in pairs() {
        let (mut enc, mut dec) = p.make();
        let mut frames = Vec::new();
        for t in 0..6 {
            frames.push(one(enc.as_mut(), &pattern(320, 240, t), t == 4));
        }
        let keys: Vec<bool> = frames.iter().map(|f| f.keyframe).collect();
        assert_eq!(keys, [true, false, false, false, true, false], "{}", p.name);
        // Un spectateur qui arrive à l'image clé forcée décode sans l'historique.
        let mut late = (p.dec)().expect("décodeur");
        assert!(late.decode(&frames[4]).expect("décodage").is_some(), "{}", p.name);
        assert!(late.decode(&frames[5]).expect("décodage").is_some(), "{}", p.name);
        for f in &frames {
            assert!(dec.decode(f).expect("décodage").is_some(), "{}", p.name);
        }
    }
}

#[test]
fn changement_de_resolution() {
    let _alone = alone();
    for p in pairs() {
        let (mut enc, mut dec) = p.make();
        for (t, (w, h)) in [(320, 240), (320, 240), (640, 360), (640, 360), (176, 144)].into_iter().enumerate() {
            let src = pattern(w, h, t as u32);
            let e = one(enc.as_mut(), &src, false);
            assert_eq!(e.keyframe, t == 0 || t == 2 || t == 4, "{} : image {t}", p.name);
            let d = dec.decode(&e).expect("décodage").expect("image");
            assert_eq!((d.width, d.height), (w, h), "{}", p.name);
            assert!(psnr(&src, &d) > 30.0, "{}", p.name);
        }
    }
}

#[test]
fn dimensions_impaires_et_bgra() {
    let _alone = alone();
    for p in pairs() {
        let (mut enc, mut dec) = p.make();
        // 321×241 : rogné à 320×240.
        let src = pattern(321, 241, 0);
        let d = dec.decode(&one(enc.as_mut(), &src, false)).expect("décodage").expect("image");
        assert_eq!((d.width, d.height), (320, 240), "{}", p.name);
        assert!(psnr(&src, &d) > 30.0, "{}", p.name);
        // BGRA gris uni : la luminance décodée retombe sur celle de la conversion.
        let bgra = Frame { width: 320, height: 240, pts_us: 33_333, data: FrameData::Bgra([90, 90, 90, 255].repeat(320 * 240)) };
        let d = dec.decode(&one(enc.as_mut(), &bgra, false)).expect("décodage").expect("image");
        let mean = luma(&d).iter().map(|&p| u32::from(p)).sum::<u32>() / (320 * 240);
        assert!((92..=96).contains(&mean), "{} : luminance moyenne {mean}", p.name);
    }
}

#[test]
fn flux_corrompu_sans_plantage() {
    let _alone = alone();
    for p in pairs() {
        let (mut enc, mut dec) = p.make();
        let key = one(enc.as_mut(), &pattern(320, 240, 0), false);
        let next = one(enc.as_mut(), &pattern(320, 240, 1), false);
        let bad = |data: Vec<u8>| EncodedFrame { codec: Codec::H264, keyframe: false, ts90k: 0, data };

        assert!(matches!(dec.decode(&bad(Vec::new())), Err(CodecError::Corrupt(_))));
        let wrong = EncodedFrame { codec: Codec::Vp8, ..key.clone() };
        assert_eq!(dec.decode(&wrong), Err(CodecError::WrongCodec(Codec::Vp8)));

        // Octets au hasard (générateur déterministe), clé tronquée, clé abîmée, P sans référence.
        let mut seed = 0x2545_f491_u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..50 {
            let n = (rnd() % 2000) as usize + 1;
            let mut data: Vec<u8> = (0..n).map(|_| rnd() as u8).collect();
            if rnd() % 2 == 0 {
                data.splice(0..0, [0, 0, 0, 1, 0x65]);
            }
            let _ = dec.decode(&bad(data));
        }
        let _ = dec.decode(&bad(key.data[..key.data.len() / 2].to_vec()));
        let mut flipped = key.data.clone();
        for i in (40..flipped.len()).step_by(17) {
            flipped[i] ^= 0x5a;
        }
        let _ = dec.decode(&bad(flipped));
        let mut fresh = (p.dec)().expect("décodeur");
        assert!(!matches!(fresh.decode(&next), Ok(Some(_))), "{} : une image P seule ne doit rien montrer", p.name);

        // Le même décodeur repart sur une image clé saine.
        let d = dec.decode(&key).expect("décodage de la clé").expect("image");
        assert!(psnr(&pattern(320, 240, 0), &d) > 30.0, "{}", p.name);
    }
}

#[test]
fn debit_reglable() {
    let _alone = alone();
    // Bruit qui change à chaque image : le débit fixe la taille.
    let noisy = |t: u32| {
        let mut f = pattern(320, 240, t);
        if let FrameData::I420 { y, .. } = &mut f.data {
            let mut s = 0x9e37_79b9_u32.wrapping_mul(t + 1);
            for p in y.iter_mut() {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                *p = 16 + (s % 200) as u8;
            }
        }
        f
    };
    let total = |enc: &mut dyn Encoder, from: u32| -> usize {
        (from..from + 30).flat_map(|t| frames_of(enc, &noisy(t), false)).map(|e| e.data.len()).sum()
    };
    // Une fois par encodeur (le décodeur ne joue pas ici).
    for p in pairs().into_iter().filter(|p| p.name.ends_with("OpenH264")) {
        let mut enc = (p.enc)(320, 240, 30, 2_000_000).expect("encodeur");
        let high = total(enc.as_mut(), 0);
        enc.set_bitrate(150_000);
        // Le nouveau débit s'applique au plus tard à l'image clé suivante.
        let first = frames_of(enc.as_mut(), &noisy(30), true);
        assert!(first.iter().any(|e| e.keyframe), "{}", p.name);
        let low = total(enc.as_mut(), 31);
        assert!(low * 3 < high, "{} : débit non appliqué : {high} octets à 2 Mb/s, {low} à 150 kb/s", p.name);
    }
}

#[test]
fn entrees_invalides_et_codecs_absents() {
    let _alone = alone();
    assert_eq!(decoder(Codec::Vp8).is_some(), supported_decoders().contains(&Codec::Vp8));
    // VP9 et AV1 : décodés quand Windows a l'extension, jamais encodés.
    assert_eq!(decoder(Codec::Vp9).is_some(), supported_decoders().contains(&Codec::Vp9));
    assert_eq!(decoder(Codec::Av1).is_some(), supported_decoders().contains(&Codec::Av1));
    assert!(encoder(Codec::Vp9, 320, 240, 30, 1_000_000).is_none());
    assert!(encoder(Codec::Av1, 320, 240, 30, 1_000_000).is_none());
    assert!(!supported_encoders().contains(&Codec::Vp9) && !supported_encoders().contains(&Codec::Av1));
    assert_eq!(supported_decoders()[0], Codec::H264);
    assert_eq!(supported_encoders()[0], Codec::H264);
    assert!(encoder(Codec::H264, 0, 240, 30, 1_000_000).is_none());
    assert!(encoder(Codec::H264, 4096, 2160, 30, 1_000_000).is_none());

    for p in pairs() {
        let (mut enc, _) = p.make();
        let short = Frame { width: 320, height: 240, pts_us: 0, data: FrameData::Bgra(vec![0; 10]) };
        assert!(matches!(enc.encode(&short, false), Err(CodecError::BadFrame(_))));
        let tiny = pattern(1, 1, 0);
        assert!(matches!(enc.encode(&tiny, false), Err(CodecError::BadFrame(_))));
    }
}

/// Une image clé VP8 ou VP9 de dix octets peut annoncer 16 383 × 16 383
/// (65 536 de côté en VP9 et en AV1) : elle est refusée avant d'atteindre le
/// décodeur de Windows, qui réserverait des centaines de Mo par image (audit
/// 0.1.53). Le même décodeur repart ensuite sur une image saine.
#[test]
fn an_oversized_key_frame_is_refused_before_the_decoder() {
    let _alone = alone();
    // En-têtes d'image clé seuls : VP8 16 383 × 16 383, VP9 65 536 × 65 536.
    let headers: [(Codec, &[u8]); 2] = [
        (Codec::Vp8, &[0x10, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0xff, 0x3f, 0xff, 0x3f, 0x00, 0x00]),
        (Codec::Vp9, &[0x82, 0x49, 0x83, 0x42, 0x4f, 0xff, 0xff, 0xff, 0xf0, 0x00, 0x00]),
    ];
    assert_eq!(vp8::keyframe_size(headers[0].1), Some((16_383, 16_383)));
    assert_eq!(vp8::vp9_keyframe_size(headers[1].1), Some((65_536, 65_536)));
    for (codec, data) in headers {
        let Some(mut dec) = decoder(codec) else {
            eprintln!("décodeur {codec:?} absent : sauté");
            continue;
        };
        let huge = EncodedFrame { codec, keyframe: true, ts90k: 0, data: data.to_vec() };
        match dec.decode(&huge) {
            Err(CodecError::Corrupt(m)) => assert!(m.contains("trop grande"), "{codec:?} : {m}"),
            other => panic!("{codec:?} : image géante acceptée, ou autre erreur : {other:?}"),
        }
    }
    // VP8 : le décodeur qui a refusé repart sur une vraie image clé.
    if let (Some(mut enc), Some(mut dec)) = (encoder(Codec::Vp8, 320, 240, 30, 1_000_000), decoder(Codec::Vp8)) {
        let huge = EncodedFrame { codec: Codec::Vp8, keyframe: true, ts90k: 0, data: headers[0].1.to_vec() };
        assert!(dec.decode(&huge).is_err());
        let key = one(enc.as_mut(), &pattern(320, 240, 0), true);
        let shown = dec.decode(&key).expect("décodage après le refus").expect("image");
        assert_eq!((shown.width, shown.height), (320, 240));
    }
    // Limites : la 4K, un écran ultralarge et la 5K passent ; ni la 8K, ni un côté démesuré.
    let sizes = [(3840, 2160, true), (2160, 3840, true), (5120, 1440, true), (5120, 2880, true), (7680, 4320, false), (8193, 16, false), (16_383, 16_383, false), (65_536, 65_536, false), (0, 240, false)];
    for (w, h, ok) in sizes {
        assert_eq!(check_decoded_size(w, h).is_ok(), ok, "{w} × {h}");
    }
}

/// Mesure indicative en 1080p30 (affichée avec `--nocapture`) : temps par
/// image de chaque encodeur et décodeur, et taille du flux à 4 Mb/s.
#[test]
fn bench_codecs_1080p() {
    let _alone = alone();
    let (w, h, n) = (1920, 1080, 30u32);
    let src: Vec<Frame> = (0..n).map(|t| pattern(w, h, t)).collect();
    let encs: [(&str, MakeEnc); 2] = [("OpenH264", software_encoder), ("matériel MF", hardware_encoder)];
    let decs: [(&str, MakeDec); 2] = [("OpenH264", software_decoder), ("Windows MF", system_decoder)];
    let mut stream = Vec::new();
    for (name, make) in encs {
        let Some(mut e) = make(w, h, 30, 4_000_000) else { continue };
        let t = Instant::now();
        let out: Vec<EncodedFrame> = src.iter().flat_map(|f| e.encode(f, false).expect("encodage")).collect();
        let ms = t.elapsed().as_secs_f64() * 1e3 / f64::from(n);
        eprintln!("1080p encodage {name} : {ms:.1} ms/image, {} Kio pour {n} images", out.iter().map(|f| f.data.len()).sum::<usize>() / 1024);
        stream = out;
    }
    for (name, make) in decs {
        let Some(mut d) = make() else { continue };
        let t = Instant::now();
        let shown = stream.iter().filter(|f| matches!(d.decode(f), Ok(Some(_)))).count();
        let ms = t.elapsed().as_secs_f64() * 1e3 / stream.len().max(1) as f64;
        eprintln!("1080p décodage {name} : {ms:.1} ms/image, {shown}/{} images rendues", stream.len());
    }
}

/// Intel Quick Sync annonce un changement de format avant sa première
/// image : la sortie redemandée tout de suite rendait 0x8000ffff, et le
/// partage finissait en 720p logiciel (constaté par l'utilisateur, 0.1.32).
#[test]
fn every_hardware_encoder_gives_its_first_frames() {
    let _alone = alone();
    let (w, h) = (1280u32, 720u32);
    for (name, enc) in mf::MfEncoder::each(w, h, 30, 2_000_000) {
        let Ok(mut enc) = enc else { continue };
        let mut out = Vec::new();
        for n in 0..6u64 {
            let f = Frame { width: w, height: h, pts_us: n * 33_333, data: FrameData::Bgra(vec![(n * 9) as u8; (w * h * 4) as usize]) };
            out.extend(enc.encode(&f, n == 0).unwrap_or_else(|e| panic!("{name} : image {n} : {e}")));
        }
        // Machine chargée : les dernières sorties arrivent après le dernier appel.
        if out.len() < 4 {
            out.extend(enc.late(LATE).unwrap_or_else(|e| panic!("{name} : sortie tardive : {e}")));
        }
        assert!(out.len() >= 4, "{name} : {} images rendues sur 6", out.len());
        assert!(out[0].keyframe, "{name} : la première image est une image clé");
    }
}

/// Chaque encodeur matériel de la machine finit par tenir un débit baissé en
/// cours de route, qu'il le suive de lui-même ou qu'il faille le rouvrir
/// (Quick Sync : sourd au changement, constaté en 0.1.45).
///
/// À lancer seul (`cargo test --lib baisse_de_debit -- --ignored`) : il ouvre
/// tous les encodeurs matériels à la fois et, joué avec les autres essais,
/// retarde assez ceux qui partagent ces encodeurs pour les faire échouer.
#[test]
#[ignore = "ouvre tous les encodeurs matériels : à lancer seul"]
fn baisse_de_debit_tenue_par_chaque_encodeur_materiel() {
    let _alone = alone();
    let (w, h, fps) = (1280u32, 720u32, 30u32);
    let frames: Vec<Frame> = (0..8u32)
        .map(|t| {
            let mut f = pattern(w, h, t);
            if let FrameData::I420 { y, .. } = &mut f.data {
                let mut s = 0x9e37_79b9_u32.wrapping_mul(t + 1);
                for p in y.iter_mut() {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    *p = 16 + (s % 200) as u8;
                }
            }
            f
        })
        .collect();
    for (name, made) in super::mf::MfEncoder::each(w, h, fps, 8_000_000) {
        let Ok(mut e) = made else {
            eprintln!("{name} : ne s'ouvre pas, sauté");
            continue;
        };
        let enc: &mut dyn Encoder = &mut e;
        let mut t = 0u64;
        // Débit des images ordinaires sur une seconde, en kb/s.
        let mut second = |enc: &mut dyn Encoder| -> u64 {
            let mut sum = 0u64;
            for _ in 0..fps {
                let mut f = frames[(t % 8) as usize].clone();
                f.pts_us = t * 1_000_000 / u64::from(fps);
                t += 1;
                sum += enc.encode(&f, false).expect("encodage").iter().filter(|e| !e.keyframe).map(|e| e.data.len() as u64).sum::<u64>();
            }
            sum * 8 / 1000
        };
        let high = (second(enc), second(enc)).1;
        enc.set_bitrate(3_000_000);
        // Deux secondes pour constater et rouvrir au besoin, puis la mesure.
        let low = (second(enc), second(enc), second(enc)).2;
        eprintln!("{name} : {high} kb/s à 8 Mb/s, {low} kb/s à 3 Mb/s");
        assert!(high > 5_000, "{name} : le bruit devait remplir le débit ({high} kb/s)");
        assert!(low < 4_500, "{name} : baisse non tenue ({low} kb/s pour 3000 demandés)");
        // Et la remontée repasse par le même chemin.
        enc.set_bitrate(8_000_000);
        let back = (second(enc), second(enc)).1;
        assert!(back > 5_000, "{name} : remontée non tenue ({back} kb/s)");
    }
}
