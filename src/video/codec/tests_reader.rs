//! Lecteur de fichiers de Media Foundation face à de vrais fichiers, fabriqués
//! ici (aucun fichier d'essai dans le dépôt) : un WAV écrit à la main, et un
//! MP4 H.264 écrit par l'enregistreur de Windows (`IMFSinkWriter`).

use super::super::{new_sample, pair};
use super::*;

/// WAV PCM 16 bits : `frames` trames d'une rampe, `channels` voies à `rate` Hz.
fn wav(rate: u32, channels: u16, frames: u32) -> Vec<u8> {
    let data = frames * u32::from(channels) * 2;
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    v.extend_from_slice(&(channels * 2).to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        for _ in 0..channels {
            v.extend_from_slice(&((i % 1000) as i16 * 16).to_le_bytes());
        }
    }
    v
}

#[test]
fn wav_is_read_with_its_duration_and_seeks() {
    let Ok(mut r) = FileReader::open(&wav(44_100, 2, 44_100), Some("audio/wav")) else {
        assert!(!FileReader::available(), "WAV refusé alors que Media Foundation est là");
        return;
    };
    let info = r.info();
    assert!(info.audio && info.video.is_none());
    assert!((990_000..=1_010_000).contains(&info.duration_us), "{info:?}");
    assert!(r.video().is_ok_and(|f| f.is_none()));
    let (mut frames, mut first) = (0usize, None);
    while let Some(c) = r.audio().unwrap_or_else(|e| panic!("lecture : {e}")) {
        assert_eq!((c.rate, c.channels), (44_100, 2));
        first.get_or_insert(c.samples[..4].to_vec());
        frames += c.samples.len() / 2;
    }
    assert_eq!(frames, 44_100);
    // Trames 0 et 1 de la rampe, sur les deux voies.
    let k = 16.0 / 32768.0;
    assert_eq!(first, Some(vec![0.0, 0.0, k, k]));
    // Saut au milieu : la suite reprend là, pas au début.
    r.seek(500_000).unwrap_or_else(|e| panic!("saut : {e}"));
    let c = r.audio().ok().flatten().unwrap_or_else(|| panic!("rien après le saut"));
    assert!((400_000..=500_000).contains(&c.pts_us), "{}", c.pts_us);
}

#[test]
fn garbage_is_refused_without_panic() {
    assert!(FileReader::open(b"ceci n'est pas un film", Some("video/mp4")).is_err());
    assert!(FileReader::open(&[], None).is_err());
}

/// MP4 H.264 de `n` images `w` × `h` à 30 i/s, en mémoire (fichier temporaire
/// lu puis effacé) ; `None` sans encodeur H.264 dans ce Windows. Sert aussi
/// aux essais des images (GIF de Tenor).
pub(crate) fn write_test_mp4(w: u32, h: u32, n: u32) -> Option<Vec<u8>> {
    // Prépare COM et Media Foundation sur ce fil d'essai (sinon l'écrivain échoue selon l'ordre des essais).
    if !FileReader::available() {
        return None;
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("ferrocord-essai-mp4-{}-{id}.mp4", std::process::id()));
    let done = mp4(&path, w, h, n);
    let data = match done {
        Ok(()) => std::fs::read(&path).ok(),
        Err(e) => {
            eprintln!("MP4 d'essai non écrit : {e}");
            None
        }
    };
    let _ = std::fs::remove_file(&path);
    data
}

/// MP4 H.264 de `n` images `w` × `h` à 30 i/s ; l'image `i` est d'un gris `16 + 4 i`.
fn mp4(path: &std::path::Path, w: u32, h: u32, n: u32) -> windows::core::Result<()> {
    let describe = |t: &IMFMediaType| -> windows::core::Result<()> {
        // SAFETY: type valide, valeurs simples.
        unsafe {
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(30, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
        }
    };
    // SAFETY: objets neufs et possédés ; le chemin vit pendant l'appel.
    unsafe {
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None::<&IMFByteStream>, None::<&IMFAttributes>)?;
        let out = video_type(&MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, 600_000)?;
        describe(&out)?;
        let stream = writer.AddStream(&out)?;
        let input = video_type(&MFVideoFormat_NV12)?;
        describe(&input)?;
        writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>)?;
        writer.BeginWriting()?;
        let luma = (w * h) as usize;
        for i in 0..n {
            let s = new_sample(luma * 3 / 2, i64::from(i) * 10_000_000 / 30, |b| {
                b[..luma].fill(16 + 4 * i as u8);
                b[luma..].fill(128);
            })?;
            s.SetSampleDuration(10_000_000 / 30)?;
            writer.WriteSample(stream, &s)?;
        }
        writer.Finalize()
    }
}

/// Fichier tenu en mémoire, servi comme un serveur qui donne des plages.
struct Mem(std::sync::Arc<Vec<u8>>);

impl crate::video::play::ranges::Fetch for Mem {
    fn fetch(&self, start: u64, len: usize) -> Result<Vec<u8>, String> {
        let s = start as usize;
        Ok(self.0.get(s..(s + len).min(self.0.len())).unwrap_or_default().to_vec())
    }
}

fn ranged(bytes: &std::sync::Arc<Vec<u8>>) -> Ranged {
    let first = bytes[..crate::video::play::ranges::BLOCK.min(bytes.len())].to_vec();
    Ranged::new(Mem(bytes.clone()), bytes.len() as u64, first)
}

#[test]
fn mp4_frames_come_in_order_and_seek_lands_before_the_target() {
    if !FileReader::available() {
        return;
    }
    let path = std::env::temp_dir().join(format!("ferrocord-essai-lecteur-{}.mp4", std::process::id()));
    if let Err(e) = mp4(&path, 320, 240, 30) {
        // Pas d'encodeur H.264 dans ce Windows (édition N) : rien à vérifier.
        eprintln!("MP4 d'essai non écrit : {e}");
        let _ = std::fs::remove_file(&path);
        return;
    }
    let data = std::fs::read(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let mut r = FileReader::open(&data, Some("video/mp4")).unwrap_or_else(|e| panic!("ouverture : {e}"));
    let info = r.info();
    assert_eq!((info.video, info.audio, info.rotation), (Some((320, 240)), false, 0));
    assert!((900_000..=1_100_000).contains(&info.duration_us), "{info:?}");
    let mut seen = Vec::new();
    while let Some(f) = r.video().unwrap_or_else(|e| panic!("lecture : {e}")) {
        assert!((f.width, f.height) == (320, 240) && f.is_consistent());
        let crate::video::FrameData::I420 { y, .. } = &f.data else { panic!("pas en I420") };
        seen.push((f.pts_us, y[y.len() / 2]));
    }
    assert_eq!(seen.len(), 30);
    assert!(seen.windows(2).all(|p| p[0].0 < p[1].0), "{seen:?}");
    // Le gris monte d'image en image (compression : à quelques niveaux près).
    assert!(seen[0].1 < 30 && seen[29].1 > 120, "{seen:?}");
    r.seek(500_000).unwrap_or_else(|e| panic!("saut : {e}"));
    let f = r.video().ok().flatten().unwrap_or_else(|| panic!("rien après le saut"));
    assert!(f.pts_us <= 500_000, "{}", f.pts_us);
    // Le même fichier par plages : mêmes images, mêmes couleurs.
    let mut b = FileReader::open_ranged(ranged(&std::sync::Arc::new(data)), Some("video/mp4")).unwrap_or_else(|e| panic!("ouverture par plages : {e}"));
    assert_eq!(b.info(), info);
    assert_eq!(b.color(), r.color());
    let mut n = 0;
    while b.video().unwrap_or_else(|e| panic!("lecture par plages : {e}")).is_some() {
        n += 1;
    }
    assert_eq!(n, 30);
    b.seek(500_000).unwrap_or_else(|e| panic!("saut par plages : {e}"));
    assert!(b.video().ok().flatten().is_some_and(|f| f.pts_us <= 500_000));
}

/// Plans décodés plus larges et plus hauts que l'image (pas de ligne et
/// lignes de bourrage), côtés impairs : chaque plan est relevé à sa place,
/// sans cisaillement, en I420 comme en NV12.
#[test]
fn plans_avec_bourrage_et_cotes_impairs() {
    let (w, h, st, rows) = (5usize, 3usize, 9usize, 5usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (cst, crows) = (st.div_ceil(2), rows.div_ceil(2));
    // Valeur d'un échantillon : plan (centaines), ligne (dizaines), colonne ; bourrage à 255.
    let fill = |b: &mut [u8], off: usize, stride: usize, pw: usize, ph: usize, step: usize, base: u8| {
        for r in 0..ph {
            for c in 0..pw {
                b[off + r * stride + c * step] = base + (r * 10 + c) as u8;
            }
        }
    };
    let want_y: Vec<u8> = (0..h).flat_map(|r| (0..w).map(move |c| (r * 10 + c) as u8)).collect();
    let want_c = |base: u8| -> Vec<u8> { (0..ch).flat_map(|r| (0..cw).map(move |c| base + (r * 10 + c) as u8)).collect() };
    let mut i420 = vec![255u8; st * rows + 2 * cst * crows];
    fill(&mut i420, 0, st, w, h, 1, 0);
    fill(&mut i420, st * rows, cst, cw, ch, 1, 100);
    fill(&mut i420, st * rows + cst * crows, cst, cw, ch, 1, 200);
    let mut nv12 = vec![255u8; st * rows + st * crows + 1];
    fill(&mut nv12, 0, st, w, h, 1, 0);
    fill(&mut nv12, st * rows, st, cw, ch, 2, 100);
    fill(&mut nv12, st * rows + 1, st, cw, ch, 2, 200);
    for (bytes, is_nv12) in [(&i420, false), (&nv12, true)] {
        // Dans des plans déjà servis, plus grands que l'image : rien n'en reste.
        let f = i420_frame(bytes, Shape { width: w, height: h, stride: st, rows, nv12: is_nv12 }, 0, [vec![9; 400], vec![9; 400], vec![9; 400]]).unwrap_or_else(|| panic!("image (nv12 : {is_nv12})"));
        assert_eq!((f.width, f.height), (5, 3));
        let crate::video::FrameData::I420 { y, u, v } = f.data else { panic!("format") };
        assert_eq!((y, u, v), (want_y.clone(), want_c(100), want_c(200)), "nv12 : {is_nv12}");
    }
    // Tampon plus court qu'annoncé : refusé, jamais lu au-delà.
    assert!(i420_frame(&i420[..st * rows + cst * crows + cst], Shape { width: w, height: h, stride: st, rows, nv12: false }, 0, Default::default()).is_none());
}

#[test]
fn colors_follow_the_tags_then_the_height() {
    use crate::video::convert::{Color, Matrix};
    // Étiquettes de la norme : BT.709 = 1, BT.601 = 2 ; plage 0–255 = 1, 16–235 = 2.
    assert_eq!(color_from_tags(Some(1), Some(2), 480), Color { matrix: Matrix::Bt709, full_range: false });
    assert_eq!(color_from_tags(Some(2), Some(1), 1080), Color { matrix: Matrix::Bt601, full_range: true });
    // Sans étiquette : la hauteur décide, plage limitée.
    assert_eq!(color_from_tags(None, None, 1080), Color { matrix: Matrix::Bt709, full_range: false });
    assert_eq!(color_from_tags(None, None, 720), Color { matrix: Matrix::Bt709, full_range: false });
    assert_eq!(color_from_tags(None, None, 719), Color { matrix: Matrix::Bt601, full_range: false });
    // Étiquette inconnue (0 : non précisé) : comme sans étiquette.
    assert_eq!(color_from_tags(Some(0), Some(0), 1080).matrix, Matrix::Bt709);
}

/// Les étiquettes lues sur un vrai type Media Foundation (matrice et plage posées par `SetUINT32`).
#[test]
fn colors_are_read_from_a_media_type() {
    use crate::video::convert::{Color, Matrix};
    if !FileReader::available() || !ready() {
        return;
    }
    // SAFETY: type neuf et possédé ; entiers de 32 bits.
    let t = unsafe { MFCreateMediaType() }.unwrap_or_else(|e| panic!("type : {e}"));
    // Sans étiquette : la hauteur décide.
    assert_eq!(color_of(&t, 1080), Color { matrix: Matrix::Bt709, full_range: false });
    assert_eq!(color_of(&t, 480), Color { matrix: Matrix::Bt601, full_range: false });
    // SAFETY: idem.
    unsafe {
        t.SetUINT32(&MF_MT_YUV_MATRIX, 2).unwrap_or_else(|e| panic!("{e}"));
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, 1).unwrap_or_else(|e| panic!("{e}"));
    }
    assert_eq!(color_of(&t, 1080), Color { matrix: Matrix::Bt601, full_range: true });
}

/// Le même WAV lu en mémoire et par plages (flux d'octets maison, serveur factice) : mêmes échantillons.
#[test]
fn ranged_reading_gives_the_same_samples_as_memory() {
    if !FileReader::available() {
        return;
    }
    let bytes = std::sync::Arc::new(wav(22_050, 2, 44_100));
    let file = ranged(&bytes);
    let (Ok(mut a), Ok(mut b)) = (FileReader::open(&bytes, Some("audio/wav")), FileReader::open_ranged(file, Some("audio/wav"))) else { panic!("ouverture") };
    assert_eq!(a.info(), b.info());
    let (mut x, mut y) = (Vec::new(), Vec::new());
    while let Some(c) = a.audio().unwrap_or_else(|e| panic!("{e}")) {
        x.extend(c.samples);
    }
    while let Some(c) = b.audio().unwrap_or_else(|e| panic!("{e}")) {
        y.extend(c.samples);
    }
    assert!(!x.is_empty());
    assert_eq!(x, y);
    // Saut au milieu : la lecture reprend là.
    b.seek(500_000).unwrap_or_else(|e| panic!("saut : {e}"));
    let c = b.audio().ok().flatten().unwrap_or_else(|| panic!("rien après le saut"));
    assert!((400_000..=500_000).contains(&c.pts_us), "{}", c.pts_us);
}

/// Le même MP4 ouvert avec et sans gestionnaire Direct3D : mêmes métadonnées, mêmes images.
#[test]
fn the_file_reader_opens_the_same_with_and_without_the_gpu_manager() {
    if !FileReader::available() {
        return;
    }
    let Some(manager) = super::super::super::dxva::manager() else {
        eprintln!("pas de gestionnaire Direct3D sur cette machine : sauté");
        return;
    };
    let path = std::env::temp_dir().join(format!("ferrocord-essai-dxva-{}.mp4", std::process::id()));
    if let Err(e) = mp4(&path, 320, 240, 20) {
        eprintln!("MP4 d'essai non écrit : {e}");
        let _ = std::fs::remove_file(&path);
        return;
    }
    let data = std::fs::read(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let open = |m: Option<&IMFDXGIDeviceManager>| {
        let stream = memory_stream(&data).unwrap_or_else(|e| panic!("{e}"));
        // SAFETY: objet neuf et possédé.
        let bytes = unsafe { MFCreateMFByteStreamOnStream(&stream) }.unwrap_or_else(|e| panic!("{e}"));
        FileReader::open_with(&bytes, Some("video/mp4"), m).unwrap_or_else(|e| panic!("ouverture : {e}"))
    };
    let (mut soft, mut hard) = (open(None), open(Some(&manager)));
    assert_eq!(soft.info(), hard.info());
    assert_eq!(soft.color(), hard.color());
    let luma_mean = |f: &crate::video::Frame| {
        let y = crate::video::codec::tests::luma(f);
        y.iter().map(|&v| f64::from(v)).sum::<f64>() / y.len() as f64
    };
    let mut n = 0;
    loop {
        let (a, b) = (soft.video().unwrap_or_else(|e| panic!("{e}")), hard.video().unwrap_or_else(|e| panic!("{e}")));
        let (Some(a), Some(b)) = (a, b) else {
            break;
        };
        n += 1;
        assert!((b.width, b.height) == (320, 240) && b.is_consistent());
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert!((luma_mean(&a) - luma_mean(&b)).abs() <= 2.0, "luminance moyenne : {} contre {}", luma_mean(&a), luma_mean(&b));
        let q = crate::video::codec::tests::psnr(&a, &b);
        assert!(q > 35.0, "image {n} différente : {q:.1} dB");
    }
    // Les deux lectures rendent les 20 images, ni plus ni moins.
    assert_eq!(n, 20);
    assert!(soft.video().ok().flatten().is_none() && hard.video().ok().flatten().is_none());
}
