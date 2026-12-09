//! Traits de soulignement et de barré posés d'après les tables de la police.
//!
//! egui trace le soulignement au bas de la boîte de ligne de chaque glyphe et le barré au centre de
//! cette boîte : avec l'interligne de Ferrocord, le trait tombait 3 à 5 px trop bas. Ici, la position
//! et l'épaisseur viennent de la table `post` (soulignement) et de la table `OS/2` (barré) de la
//! première police de la famille, lues une fois par police ; le trait se pose à partir de la ligne de
//! base du glyphe et s'aligne sur un pixel entier de l'écran.
//!
//! Les lectures sont de simples accès à des octets bornés : aucune allocation par image, un verrou
//! court sur une petite table. Une police illisible garde des proportions courantes.

use eframe::egui::{self, FontFamily};
use std::collections::HashMap;
use std::sync::Mutex;

/// Positions et épaisseurs d'une police, en fractions du corps (em) ; distances positives vers le bas
/// pour le soulignement, vers le haut pour le barré, mesurées depuis la ligne de base.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rel {
    pub under_below: f32,
    pub under_thick: f32,
    pub strike_above: f32,
    pub strike_thick: f32,
    /// Décalage vertical que le réglage de la police impose à ses glyphes (`y_offset_factor` et
    /// `y_offset`, vers le bas) : egui l'ajoute à l'encre mais pas à `glyph.pos.y`, donc la ligne de
    /// base réelle est `glyph.pos.y` plus ce décalage. En fraction du corps, puis en points.
    pub shift_em: f32,
    pub shift_pt: f32,
}

/// Proportions courantes, quand la police n'en donne pas.
pub(super) const FALLBACK: Rel = Rel { under_below: 0.1, under_thick: 0.07, strike_above: 0.3, strike_thick: 0.07, shift_em: 0.0, shift_pt: 0.0 };

fn be16(b: &[u8], at: usize) -> Option<i16> {
    Some(i16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]))
}

/// Début de la table `tag` d'une police (fichier simple, ou collection : la police `index`).
fn table(font: &[u8], index: u32, tag: &[u8; 4]) -> Option<usize> {
    let head = if font.get(..4)? == b"ttcf" { be32(font, 12 + 4 * index as usize)? as usize } else { 0 };
    let count = be16(font, head + 4)? as usize;
    (0..count.min(64)).find_map(|i| {
        let rec = head + 12 + 16 * i;
        (font.get(rec..rec + 4)? == tag).then(|| be32(font, rec + 8).map(|o| o as usize)).flatten()
    })
}

/// Lit les tables d'une police ; rien si une table manque ou si les valeurs sont absurdes.
pub(super) fn parse(font: &[u8], index: u32) -> Option<Rel> {
    let upem = f32::from(be16(font, table(font, index, b"head")? + 18)?);
    if upem < 16.0 {
        return None;
    }
    let post = table(font, index, b"post")?;
    // `post` : underlinePosition (HAUT du trait, négatif sous la ligne de base) et épaisseur.
    let (pos, thick) = (f32::from(be16(font, post + 8)?), f32::from(be16(font, post + 10)?));
    let (under_below, under_thick) = ((-pos + thick / 2.0) / upem, thick / upem);
    // `OS/2` : ySize puis yPosition du barré (HAUT du trait, au-dessus de la ligne de base : la bande
    // couvre `[pos - size, pos]`).
    let (strike_thick, strike_above) = match table(font, index, b"OS/2").and_then(|os| Some((be16(font, os + 26)?, be16(font, os + 28)?))) {
        Some((size, pos)) if size > 0 && pos > 0 => (f32::from(size) / upem, (f32::from(pos) - f32::from(size) / 2.0) / upem),
        _ => (under_thick, FALLBACK.strike_above),
    };
    // Une valeur hors de l'em est une table corrompue.
    let ok = |v: f32| (0.0..=1.0).contains(&v);
    (ok(under_below) && ok(under_thick) && ok(strike_above) && ok(strike_thick) && under_thick > 0.0).then_some(Rel { under_below, under_thick, strike_above, strike_thick, shift_em: 0.0, shift_pt: 0.0 })
}

/// Clé : empreinte du nom de la police et taille de son fichier (pas de `String` à cloner par appel).
type Cache = Mutex<HashMap<(u64, usize), Rel>>;
static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();

/// Proportions de la première police de `family` (lues une fois par police, gardées avec son nom et sa
/// taille de fichier : une police remplacée est relue). Le facteur d'échelle du réglage de la police
/// est inclus.
pub(super) fn of(ctx: &egui::Context, family: &FontFamily) -> Rel {
    ctx.fonts(|f| {
        let defs = f.definitions();
        let Some((name, data)) = defs.families.get(family).and_then(|c| c.first()).and_then(|n| defs.font_data.get(n).map(|d| (n, d))) else { return FALLBACK };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            name.hash(&mut h);
            (h.finish(), data.font.as_ref().as_ref().len())
        };
        let cache = CACHE.get_or_init(Default::default);
        if let Some(r) = cache.lock().ok().and_then(|c| c.get(&key).copied()) {
            return r;
        }
        let scale = if data.tweak.scale > 0.0 { data.tweak.scale } else { 1.0 };
        let r = parse(data.font.as_ref().as_ref(), data.index).map_or(FALLBACK, |r| Rel {
            under_below: r.under_below * scale,
            under_thick: r.under_thick * scale,
            strike_above: r.strike_above * scale,
            strike_thick: r.strike_thick * scale,
            shift_em: data.tweak.y_offset_factor * scale,
            shift_pt: data.tweak.y_offset,
        });
        if let Ok(mut c) = cache.lock() {
            if c.len() > 64 {
                c.clear();
            }
            c.insert(key, r);
        }
        r
    })
}

/// Un trait posé : bande horizontale `[top, top + thick]`, en points, depuis la ligne de base.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Band {
    pub top: f32,
    pub thick: f32,
}

/// Soulignement d'un texte de corps `size` : bande sous la ligne de base, épaisseur et position
/// arrondies au pixel de l'écran (`ppp` pixels par point), un pixel au moins.
pub(super) fn under(rel: Rel, size: f32, ppp: f32) -> Band {
    snap(rel, rel.under_below - rel.under_thick / 2.0, rel.under_thick, size, ppp, 1.0)
}

/// Barré : bande au-dessus de la ligne de base (`top` négatif).
pub(super) fn strike(rel: Rel, size: f32, ppp: f32) -> Band {
    snap(rel, -(rel.strike_above + rel.strike_thick / 2.0), rel.strike_thick, size, ppp, 1.0)
}

fn snap(rel: Rel, top_em: f32, thick_em: f32, size: f32, ppp: f32, min_px: f32) -> Band {
    let ppp = ppp.max(0.5);
    let thick = (thick_em * size * ppp).round().max(min_px) / ppp;
    // La bande se compte depuis `glyph.pos.y` : le décalage du réglage de la police s'y ajoute.
    let shift = (size * rel.shift_em + rel.shift_pt).round();
    let top = ((top_em * size + shift) * ppp).round() / ppp;
    Band { top, thick }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIGTREE: &[u8] = include_bytes!("../../assets/fonts/Figtree-wght.ttf");

    #[test]
    fn figtree_tables_are_read() {
        let r = parse(FIGTREE, 0).expect("tables de Figtree");
        assert_eq!(r, parse(FIGTREE, 0).unwrap());
        // Valeurs lues dans les octets de Figtree (em de 1000) : souligné à 100 sous la ligne de base,
        // épaisseur 50 (table `post`) ; barré dont le haut est à 300 au-dessus, épaisseur 50 (table
        // `OS/2`). Les positions sont celles du HAUT du trait : le centre est une demi-épaisseur plus près.
        let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
        assert!(near(r.under_below, 0.125) && near(r.under_thick, 0.05), "{r:?}");
        assert!(near(r.strike_above, 0.275) && near(r.strike_thick, 0.05), "{r:?}");
        // Bandes en points pour un corps de 1000 à l'échelle 1 : souligné [100, 150] sous la ligne de base,
        // barré [-300, -250] (le haut du trait à 300 au-dessus).
        let (u, s) = (under(r, 1000.0, 1.0), strike(r, 1000.0, 1.0));
        assert!(near(u.top, 100.0) && near(u.thick, 50.0), "{u:?}");
        assert!(near(s.top, -300.0) && near(s.thick, 50.0), "{s:?}");
    }

    #[test]
    fn broken_fonts_give_nothing() {
        assert_eq!(parse(&[], 0), None);
        assert_eq!(parse(b"ttcf\0\0\0\0\0\0\0\x01", 3), None);
        assert_eq!(parse(&FIGTREE[..200], 0), None);
        assert_eq!(parse(&[0u8; 64], 0), None);
    }

    #[test]
    fn bands_are_whole_pixels_and_at_least_one() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            for size in [10.0_f32, 14.0, 16.0, 40.0] {
                for band in [under(FALLBACK, size, ppp), strike(FALLBACK, size, ppp)] {
                    let (top, thick) = (band.top * ppp, band.thick * ppp);
                    assert!((top - top.round()).abs() < 1e-3, "{band:?} @ {ppp}");
                    assert!((thick - thick.round()).abs() < 1e-3 && thick >= 1.0 - 1e-3, "{band:?} @ {ppp}");
                }
            }
        }
        // Le souligné est sous la ligne de base, le barré au-dessus.
        assert!(under(FALLBACK, 16.0, 1.0).top > 0.0);
        assert!(strike(FALLBACK, 16.0, 1.0).top < 0.0);
        // Et plus près de la ligne de base que du bas de la boîte de ligne d'egui (≈ 0,25 em).
        let r = parse(FIGTREE, 0).unwrap();
        assert!(under(r, 16.0, 1.0).top < 0.25 * 16.0);
    }

    /// Une police au décalage vertical réglé (`y_offset_factor`) : la ligne de base réelle est plus bas
    /// que `glyph.pos.y`, et les deux traits descendent d'autant.
    #[test]
    fn tweaked_fonts_move_both_bands() {
        let shifted = Rel { shift_em: 0.25, shift_pt: 1.0, ..FALLBACK };
        for (a, b) in [(under(FALLBACK, 12.0, 1.0), under(shifted, 12.0, 1.0)), (strike(FALLBACK, 12.0, 1.0), strike(shifted, 12.0, 1.0))] {
            assert!((b.top - a.top - 4.0).abs() < 1e-3, "{a:?} {b:?}");
            assert!((a.thick - b.thick).abs() < 1e-3);
        }
    }
}
