//! GIF de Tenor (embeds `gifv`) : le MP4 que Discord sert pour ces GIF,
//! changé en images d'animation comme un GIF.
//!
//! Le fichier, tenu en mémoire, est lu par Media Foundation (`FileReader`,
//! décodeur H.264 de Windows) sur un fil de décodage de l'ordonnanceur, jamais
//! sur celui de l'interface ; le fil entre dans le MTA de COM à la première
//! ouverture. Sans ce décodeur (édition N de Windows, autre système) ou si le
//! fichier est illisible, le décodage échoue une fois pour toutes : la
//! vignette fixe de l'embed reste affichée, rien n'est redemandé.
//!
//! Bornes : au plus [`MAX_BYTES`] octets de fichier, [`anim::MAX_FRAMES`]
//! images et [`anim::MAX_ANIM_BYTES`] octets de pixels. Comme pour un GIF, les
//! images sont comptées d'abord (une passe de décodage de plus, sans rien
//! garder) quand la taille demandée ne tient pas, puis la boucle entière est
//! réduite et allégée d'une image sur `n` plutôt que coupée. Le son est ignoré.

use super::anim::{self, Frames};
use super::decode::{DecodeError, Fit};

/// Octets d'un MP4 acceptés au plus (la limite qu'on demande à Discord pour
/// un GIF) : au-delà, le fichier n'est pas lu comme une animation.
pub const MAX_BYTES: usize = 8 << 20;

/// Marques de la boîte `ftyp` d'un MP4 vidéo ; ni HEIF, ni AVIF, ni M4A, ni QuickTime.
const BRANDS: [&[u8; 4]; 10] = [b"isom", b"iso2", b"iso4", b"iso5", b"iso6", b"mp41", b"mp42", b"avc1", b"M4V ", b"M4VH"];

/// Les octets ouvrent-ils par la boîte `ftyp` d'un MP4 vidéo ?
pub fn is_mp4(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && &bytes[4..8] == b"ftyp" && BRANDS.iter().any(|b| &bytes[8..12] == *b)
}

/// Un MP4 que cette application veut lire : reconnu et pas plus gros que [`MAX_BYTES`].
pub fn acceptable(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_BYTES && is_mp4(bytes)
}

/// Images du MP4 `bytes`, ajustées à `fit`, au plus `max`. Aucun côté de la
/// source ne dépasse `max_side`. `Unsupported` : pas de décodeur sur cette
/// machine, ou pas de piste vidéo lisible.
pub fn frames(bytes: &[u8], max_side: u32, fit: Fit, max: usize, budget: usize) -> Result<Frames, DecodeError> {
    if !acceptable(bytes) {
        return Err(DecodeError::Unsupported);
    }
    #[cfg(windows)]
    {
        read::frames(bytes, max_side, fit, max, budget)
    }
    #[cfg(not(windows))]
    {
        let _ = (max_side, fit, max, budget);
        Err(DecodeError::Unsupported)
    }
}

#[cfg(windows)]
mod read {
    use super::{anim, DecodeError, Fit, Frames};
    use crate::video::codec::{CodecError, FileReader};
    use crate::video::convert;
    use crate::video::play::Source;
    use image::DynamicImage;
    use std::time::Duration;

    /// Durée d'une image, bornée : ni boucle folle, ni image figée.
    const MIN_DELAY: Duration = Duration::from_millis(8);
    const MAX_DELAY: Duration = Duration::from_secs(60);
    /// Durée de la dernière image quand rien ne la donne.
    const DEFAULT_DELAY: Duration = Duration::from_millis(40);

    fn open(bytes: &[u8]) -> Result<FileReader, DecodeError> {
        FileReader::open(bytes, Some("video/mp4")).map_err(|e| match e {
            // Media Foundation absent, pas de décodeur H.264 ou pas de piste vidéo.
            CodecError::Internal(_) | CodecError::BadFrame(_) => DecodeError::Unsupported,
            other => DecodeError::Corrupt(other.to_string()),
        })
    }

    /// Images de la vidéo, sans rien garder, au plus [`anim::COUNT_LIMIT`].
    fn count(bytes: &[u8]) -> Result<usize, DecodeError> {
        let mut r = open(bytes)?;
        let mut n = 0;
        while n < anim::COUNT_LIMIT {
            match r.video() {
                Ok(Some(f)) => {
                    n += 1;
                    r.recycle(f);
                }
                Ok(None) => break,
                Err(_) if n > 0 => break,
                Err(e) => return Err(DecodeError::Corrupt(e)),
            }
        }
        Ok(n)
    }

    pub(super) fn frames(bytes: &[u8], max_side: u32, fit: Fit, max: usize, budget: usize) -> Result<Frames, DecodeError> {
        let max_side = max_side.clamp(1, super::super::decode::MAX_SIDE);
        let mut r = open(bytes)?;
        let info = r.info();
        let (w, h) = info.video.ok_or(DecodeError::Unsupported)?;
        // Vidéo tournée : pas de rotation ici, la vignette fixe reste.
        if info.rotation != 0 {
            return Err(DecodeError::Unsupported);
        }
        if w == 0 || h == 0 || w > max_side || h > max_side {
            return Err(DecodeError::TooLarge { width: w, height: h });
        }
        let max = max.clamp(1, anim::MAX_FRAMES);
        // Comme pour un GIF : comptée d'avance seulement si `max` images à la
        // taille demandée ne tiennent pas dans le plafond.
        let (fw, fh) = anim::fitted_size(w, h, fit);
        let counted = if (fw as usize * fh as usize * 4).saturating_mul(max) > budget { Some(count(bytes)?) } else { None };
        let (fit, step, limit) = match counted {
            Some(n) => {
                let (fit, step) = anim::plan(n, fit, (w, h), max, budget);
                (fit, step, anim::COUNT_LIMIT)
            }
            None => (fit, 1, max),
        };
        let color = r.color();
        let mut out: Frames = Vec::new();
        // Instant de chaque image gardée : les durées en sont les écarts.
        let mut times: Vec<u64> = Vec::new();
        let (mut total, mut seen, mut complete) = (0usize, 0usize, true);
        loop {
            if seen >= limit {
                complete = false;
                break;
            }
            let f = match r.video() {
                Ok(Some(f)) => f,
                Ok(None) => break,
                // Fichier abîmé en cours de route : les images déjà lues sont gardées.
                Err(_) if !out.is_empty() => {
                    complete = false;
                    break;
                }
                Err(e) => return Err(DecodeError::Corrupt(e)),
            };
            seen += 1;
            // Image sautée : celle d'avant reste affichée pendant sa durée aussi.
            if (seen - 1) % step != 0 {
                r.recycle(f);
                continue;
            }
            let (fw, fh) = (f.width, f.height);
            if fw == 0 || fh == 0 || fw > max_side || fh > max_side {
                return Err(DecodeError::TooLarge { width: fw, height: fh });
            }
            let mut rgba = vec![0u8; fw as usize * fh as usize * 4];
            convert::frame_to_rgba_into_color(&f, &mut rgba, color).map_err(|_| DecodeError::Corrupt("image décodée incohérente".into()))?;
            let at = f.pts_us;
            r.recycle(f);
            let img = image::RgbaImage::from_raw(fw, fh, rgba).ok_or_else(|| DecodeError::Corrupt("image décodée incohérente".into()))?;
            let img = anim::fit_frame(DynamicImage::ImageRgba8(img), fit);
            let size = img.size[0] * img.size[1] * 4;
            if !out.is_empty() && total + size > budget {
                complete = false;
                break;
            }
            total += size;
            out.push((img, DEFAULT_DELAY));
            times.push(at);
        }
        if out.is_empty() {
            return Err(DecodeError::Corrupt("aucune image".into()));
        }
        // Durées : jusqu'à l'image gardée suivante (les images sautées y sont
        // comprises) ; la dernière va jusqu'à la fin du fichier s'il la donne
        // et s'il a été lu en entier, sinon elle dure autant que la précédente.
        let n = out.len();
        let clamp = |us: u64| Duration::from_micros(us).clamp(MIN_DELAY, MAX_DELAY);
        for i in 0..n - 1 {
            out[i].1 = clamp(times[i + 1].saturating_sub(times[i]));
        }
        let end = info.duration_us.saturating_sub(times[n - 1]);
        out[n - 1].1 = match (complete && end > 0, n) {
            (true, _) => clamp(end),
            (false, 1) => DEFAULT_DELAY,
            (false, _) => out[n - 2].1,
        };
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// MP4 H.264 de synthèse de `n` images de 160 × 96 à 30 images par
    /// seconde ; `None` sans encodeur H.264 (édition N de Windows) ou hors Windows.
    pub(crate) fn synthetic(n: u32) -> Option<Vec<u8>> {
        #[cfg(windows)]
        {
            crate::video::codec::write_test_mp4(160, 96, n)
        }
        #[cfg(not(windows))]
        {
            let _ = n;
            None
        }
    }

    /// En-tête `ftyp` d'un MP4 suivi de `rest`.
    pub(crate) fn with_header(brand: &[u8; 4], rest: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 16];
        v.extend_from_slice(b"ftyp");
        v.extend_from_slice(brand);
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(rest);
        v
    }

    #[test]
    fn only_video_mp4_brands_are_recognised() {
        assert!(is_mp4(&with_header(b"isom", b"")));
        assert!(is_mp4(&with_header(b"mp42", b"")));
        // Images HEIF et AVIF, audio M4A, QuickTime : pas des GIF.
        for brand in [b"heic", b"avif", b"M4A ", b"qt  "] {
            assert!(!is_mp4(&with_header(brand, b"")), "{brand:?}");
        }
        assert!(!is_mp4(b"GIF89a......ftypisom"));
        assert!(!is_mp4(&[]));
    }

    #[test]
    fn readable_follows_the_size_cap() {
        let small = with_header(b"isom", &[0; 64]);
        assert!(anim::readable(&small));
        let big = with_header(b"isom", &vec![0; MAX_BYTES]);
        assert!(!anim::readable(&big), "au-delà de 8 Mio : refusé");
        assert!(matches!(anim::decode_frames(&big, 1024, Fit::Contain(100, 100)), Err(DecodeError::Unsupported)));
        // Jamais une image déposée par l'utilisateur : `is_animated` ne décode pas.
        assert!(!anim::is_animated(&small));
    }

    /// Sans décodeur ou sur un fichier illisible : une erreur, jamais une panique ni un blocage.
    #[test]
    fn unreadable_mp4_fails_cleanly() {
        let junk = with_header(b"isom", &[0x55; 256]);
        assert!(anim::decode_frames(&junk, 1024, Fit::Contain(100, 100)).is_err());
    }

    /// 30 images à 30 par seconde : 30 images d'une trentième de seconde, la boucle d'une seconde.
    #[test]
    fn thirty_frames_keep_their_delays() {
        let Some(bytes) = synthetic(30) else {
            eprintln!("MP4 d'essai non écrit (pas d'encodeur H.264) : essai sauté");
            return;
        };
        assert!(anim::readable(&bytes));
        let f = anim::decode_frames(&bytes, 1024, Fit::Contain(160, 96)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(f.len(), 30);
        assert!(f.iter().all(|(i, _)| i.size == [160, 96]), "{:?}", f[0].0.size);
        let total: std::time::Duration = f.iter().map(|(_, d)| *d).sum();
        assert!((900..=1100).contains(&total.as_millis()), "{total:?}");
        assert!(f.iter().all(|(_, d)| (25..=42).contains(&d.as_millis())), "{:?}", f.iter().map(|(_, d)| *d).collect::<Vec<_>>());
        // Le gris monte d'image en image.
        let grey = |i: usize| f[i].0.pixels[f[i].0.pixels.len() / 2].r();
        assert!(grey(29) > grey(0) + 60, "{} {}", grey(0), grey(29));
    }

    /// Passe de comptage (240 images à la taille de la source dépassent le
    /// plafond) : la boucle entière est gardée, dans le plafond.
    #[test]
    fn counted_loop_is_kept_whole() {
        let Some(bytes) = synthetic(30) else { return };
        let f = anim::decode_frames(&bytes, 1024, Fit::Contain(4000, 4000)).unwrap_or_else(|e| panic!("{e}"));
        let bytes_used: usize = f.iter().map(|(i, _)| i.size[0] * i.size[1] * 4).sum();
        assert!(bytes_used <= anim::MAX_ANIM_BYTES);
        assert_eq!(f.len(), 30);
    }
}
