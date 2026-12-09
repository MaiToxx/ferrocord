//! Icône de Ferrocord dessinée au vol (aucun fichier embarqué) : un disque
//! de la couleur d'accent du thème, un anneau clair, et une pastille dans
//! le coin quand il y a des mentions non lues.

/// Côté de l'icône de la zone de notification, en pixels.
pub const TRAY_SIDE: u32 = 32;
/// Côté de l'icône des notifications (fichier PNG du registre).
pub const LOGO_SIDE: u32 = 64;

/// Ce que l'icône de la zone de notification dit de l'appel (lot L118).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Hors appel : le logo seul.
    Idle,
    /// En appel : point vert en bas à gauche.
    InCall,
    /// Je parle : anneau vert autour du disque.
    Speaking,
    /// Micro coupé : point rouge barré.
    Muted,
    /// Sourdine : point rouge à barre épaisse.
    Deafened,
}

/// Couleurs des repères vocaux (jetons du thème).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub online: [u8; 3],
    pub danger: [u8; 3],
}

/// Pixels RGBA (`side` × `side`), hors appel.
pub fn rgba(side: u32, accent: [u8; 3], badge: Option<[u8; 3]>) -> Vec<u8> {
    rgba_look(side, accent, badge, Look::Idle, Marks { online: [0; 3], danger: [0; 3] })
}

/// Mélange `c` avec `with` à la part `w` (0 à 1).
fn blend(c: [u8; 3], with: [u8; 3], w: f32) -> [u8; 3] {
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * w).round() as u8;
    [m(c[0], with[0]), m(c[1], with[1]), m(c[2], with[2])]
}

/// Pixels RGBA (`side` × `side`) avec le repère vocal `look` : point en bas à
/// gauche (en appel, micro coupé, sourdine) ou anneau vert (je parle). La
/// pastille de mentions reste en bas à droite : les deux ne se recouvrent jamais.
pub fn rgba_look(side: u32, accent: [u8; 3], badge: Option<[u8; 3]>, look: Look, marks: Marks) -> Vec<u8> {
    let s = side as f32;
    let c = s / 2.0;
    let r = s / 2.0 - 0.5;
    let ring = (r * 0.55, r * 0.72);
    let (bc, br) = (s * 0.76, s * 0.24);
    // Repère vocal : point plus petit que la pastille, collé au coin opposé.
    let (vc, vr) = ((s * 0.2, s * 0.8), s * 0.19);
    // Demi-épaisseur de la barre du micro coupé et de la sourdine.
    let bar = if look == Look::Deafened { s * 0.07 } else { (s * 0.03).max(0.6) };
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((px - c).powi(2) + (py - c).powi(2)).sqrt();
            // Bord adouci sur un pixel.
            let cover = |dist: f32, radius: f32| (radius - dist + 0.5).clamp(0.0, 1.0);
            let mut px_rgba = [accent[0], accent[1], accent[2], (cover(d, r) * 255.0) as u8];
            // Anneau : part de blanc adoucie sur un pixel à ses deux bords, comme le
            // bord du disque (sans cela il est en escalier aux grandes tailles
            // et irrégulier aux petites) ; mêmes rayons.
            let white = cover(d, ring.1) - cover(d, ring.0);
            if white > 0.0 {
                for c in &mut px_rgba[..3] {
                    *c = (f32::from(*c) + (255.0 - f32::from(*c)) * white).round() as u8;
                }
            }
            if look == Look::Speaking {
                // Anneau vert le long du bord du disque.
                let green = (cover(d, r) - cover(d, r * 0.8)).clamp(0.0, 1.0);
                if green > 0.0 {
                    let c = blend([px_rgba[0], px_rgba[1], px_rgba[2]], marks.online, green);
                    px_rgba[..3].copy_from_slice(&c);
                }
            }
            if matches!(look, Look::InCall | Look::Muted | Look::Deafened) {
                let dv = ((px - vc.0).powi(2) + (py - vc.1).powi(2)).sqrt();
                if dv < vr + 1.0 {
                    let inner = cover(dv, vr - 1.0);
                    let fill = if look == Look::InCall { marks.online } else { marks.danger };
                    let mut c = blend([255; 3], fill, inner);
                    if look != Look::InCall {
                        // Barre blanche en diagonale (du haut gauche au bas droite) à travers le point.
                        let dist = ((px - vc.0) - (py - vc.1)).abs() / std::f32::consts::SQRT_2;
                        c = blend(c, [255; 3], (bar - dist + 0.5).clamp(0.0, 1.0) * cover(dv, vr - 0.5));
                    }
                    px_rgba = [c[0], c[1], c[2], px_rgba[3].max((cover(dv, vr + 0.5) * 255.0) as u8)];
                }
            }
            if let Some(b) = badge {
                let db = ((px - bc).powi(2) + (py - bc).powi(2)).sqrt();
                if db < br + 1.0 {
                    // Liseré blanc autour de la pastille.
                    let inner = cover(db, br - 1.0);
                    let mix = |a: u8, w: u8| (f32::from(a) * inner + f32::from(w) * (1.0 - inner)) as u8;
                    px_rgba = [mix(b[0], 255), mix(b[1], 255), mix(b[2], 255), px_rgba[3].max((cover(db, br + 0.5) * 255.0) as u8)];
                }
            }
            out.extend_from_slice(&px_rgba);
        }
    }
    out
}

/// Côté de la pastille posée sur le bouton de la barre des tâches.
pub const OVERLAY_SIDE: u32 = 16;

/// Texte de la pastille pour `count` mentions : le chiffre, ou « 9+ » au-delà.
pub fn overlay_label(count: u32) -> &'static str {
    const LABELS: [&str; 10] = ["", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    match count {
        0..=9 => LABELS[count as usize],
        _ => "9+",
    }
}

/// Police bitmap de 3 × 5 pixels, dessinée par Ferrocord : chiffres de 1 à 9 et « + ».
fn glyph(c: char) -> [&'static str; 5] {
    match c {
        '1' => [".#.", "##.", ".#.", ".#.", "###"],
        '2' => ["###", "..#", "###", "#..", "###"],
        '3' => ["###", "..#", "###", "..#", "###"],
        '4' => ["#.#", "#.#", "###", "..#", "..#"],
        '5' => ["###", "#..", "###", "..#", "###"],
        '6' => ["###", "#..", "###", "#.#", "###"],
        '7' => ["###", "..#", ".#.", ".#.", ".#."],
        '8' => ["###", "#.#", "###", "#.#", "###"],
        '9' => ["###", "#.#", "###", "..#", "###"],
        _ => ["...", ".#.", "###", ".#.", "..."],
    }
}

/// Pastille de `count` mentions (16 × 16 RGBA) : disque de `color`, texte blanc
/// (un chiffre doublé en taille, ou « 9+ » en taille simple).
pub fn overlay_pixels(count: u32, color: [u8; 3]) -> Vec<u8> {
    let side = OVERLAY_SIDE as usize;
    let text = overlay_label(count);
    let glyphs: Vec<[&str; 5]> = text.chars().map(glyph).collect();
    // Un seul glyphe : taille double ; deux : taille simple, une colonne entre eux.
    let scale = if glyphs.len() == 1 { 2 } else { 1 };
    let width = (glyphs.len() * 3 + glyphs.len().saturating_sub(1)) * scale;
    let (x0, y0) = ((side - width) / 2, (side - 5 * scale) / 2);
    let mut white = vec![false; side * side];
    for (g, glyph) in glyphs.iter().enumerate() {
        for (row, line) in glyph.iter().enumerate() {
            for (col, ch) in line.bytes().enumerate() {
                if ch != b'#' {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (x, y) = (x0 + (g * 4 + col) * scale + dx, y0 + row * scale + dy);
                        white[y * side + x] = true;
                    }
                }
            }
        }
    }
    let r = side as f32 / 2.0 - 0.5;
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let d = ((x as f32 + 0.5 - side as f32 / 2.0).powi(2) + (y as f32 + 0.5 - side as f32 / 2.0).powi(2)).sqrt();
            let alpha = ((r - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            let c = if white[y * side + x] { [255; 3] } else { color };
            out.extend_from_slice(&[c[0], c[1], c[2], alpha]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(px: &[u8], side: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * side + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    #[test]
    fn disc_with_transparent_corners_and_badge() {
        let accent = [200, 80, 40];
        let plain = rgba(TRAY_SIDE, accent, None);
        assert_eq!(plain.len(), (TRAY_SIDE * TRAY_SIDE * 4) as usize);
        assert_eq!(at(&plain, TRAY_SIDE, 0, 0)[3], 0, "coin transparent");
        assert_eq!(at(&plain, TRAY_SIDE, 16, 16), [200, 80, 40, 255], "centre plein");
        let badged = rgba(TRAY_SIDE, accent, Some([230, 20, 20]));
        assert_eq!(at(&badged, TRAY_SIDE, 24, 24), [230, 20, 20, 255], "pastille dans le coin");
        assert_eq!(at(&badged, TRAY_SIDE, 16, 16), [200, 80, 40, 255]);
    }

    const MARKS: Marks = Marks { online: [20, 200, 60], danger: [220, 30, 40] };
    const RED: [u8; 4] = [220, 30, 40, 255];

    fn look(look: Look, badge: Option<[u8; 3]>) -> Vec<u8> {
        rgba_look(TRAY_SIDE, [200, 80, 40], badge, look, MARKS)
    }

    #[test]
    fn idle_is_the_icon_of_before() {
        // Empreintes (FNV-1a 64 bits) des pixels de l'icône d'avant ce lot, relevées sur l'ancien dessin.
        fn fnv(b: &[u8]) -> u64 {
            b.iter().fold(0xcbf2_9ce4_8422_2325, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3))
        }
        let (accent, badge) = ([200, 80, 40], Some([230, 20, 20]));
        for (side, badge, before) in [(32, None, 0x727d_7b55_b794_aaa5), (32, badge, 0x983f_b7b0_3fa7_a55d), (16, None, 0x5d83_bfe3_7114_9125), (16, badge, 0xaf5e_c0a1_f40a_85da)] {
            assert_eq!(fnv(&rgba(side, accent, badge)), before, "hors appel, {side} px : pixels d'avant");
            assert_eq!(rgba_look(side, accent, badge, Look::Idle, MARKS), rgba(side, accent, badge));
        }
    }

    #[test]
    fn each_look_has_its_mark_in_the_right_place_and_colour() {
        let idle = look(Look::Idle, None);
        // Point en bas à gauche : centre (6, 25) à 32 pixels.
        let in_call = look(Look::InCall, None);
        assert_eq!(at(&in_call, TRAY_SIDE, 6, 25), [20, 200, 60, 255], "en appel : point vert");
        assert_eq!(at(&in_call, TRAY_SIDE, 16, 16), at(&idle, TRAY_SIDE, 16, 16), "le centre ne bouge pas");
        // Parle : anneau vert le long du bord, point absent.
        let speaking = look(Look::Speaking, None);
        assert_eq!(at(&speaking, TRAY_SIDE, 1, 16), [20, 200, 60, 255], "parle : anneau vert au bord");
        // Hors de l'anneau, rien ne change : pas de point en bas à gauche.
        for y in 0..TRAY_SIDE {
            for x in 0..TRAY_SIDE {
                let d = ((x as f32 + 0.5 - 16.0).powi(2) + (y as f32 + 0.5 - 16.0).powi(2)).sqrt();
                if d < 11.5 {
                    assert_eq!(at(&speaking, TRAY_SIDE, x, y), at(&idle, TRAY_SIDE, x, y), "parle : intérieur intact en ({x}, {y})");
                }
            }
        }
        assert_eq!(at(&speaking, TRAY_SIDE, 16, 16), at(&idle, TRAY_SIDE, 16, 16));
        // Micro coupé et sourdine : point rouge, barre blanche plus épaisse à la sourdine.
        let (muted, deaf) = (look(Look::Muted, None), look(Look::Deafened, None));
        for px in [&muted, &deaf] {
            assert_eq!(at(px, TRAY_SIDE, 3, 28), RED, "point rouge hors de la barre");
        }
        assert_eq!(at(&muted, TRAY_SIDE, 8, 25)[..3], [220, 30, 40][..], "micro coupé : barre fine, ce pixel reste rouge");
        assert_eq!(at(&deaf, TRAY_SIDE, 8, 25)[..3], [255, 255, 255][..], "sourdine : barre épaisse, ce pixel est blanc");
        assert_eq!(at(&muted, TRAY_SIDE, 6, 25)[..3], [255, 255, 255][..], "la barre passe par le centre");
        // Ces repères sont distincts les uns des autres.
        assert!([&in_call, &speaking, &muted, &deaf, &idle].iter().enumerate().all(|(i, a)| [&in_call, &speaking, &muted, &deaf, &idle].iter().skip(i + 1).all(|b| a != b)));
    }

    #[test]
    fn a_mention_and_a_voice_mark_do_not_overlap() {
        let badge = Some([230, 20, 20]);
        let only_badge = look(Look::Idle, badge);
        for l in [Look::InCall, Look::Muted, Look::Deafened] {
            let both = look(l, badge);
            // La pastille est intacte (bas à droite), le repère aussi (bas à gauche).
            assert_eq!(at(&both, TRAY_SIDE, 24, 24), [230, 20, 20, 255], "{l:?} : pastille");
            for y in 0..TRAY_SIDE {
                for x in 16..TRAY_SIDE {
                    assert_eq!(at(&both, TRAY_SIDE, x, y), at(&only_badge, TRAY_SIDE, x, y), "{l:?} : moitié droite intacte en ({x}, {y})");
                }
            }
            assert_ne!(at(&both, TRAY_SIDE, 6, 25), at(&only_badge, TRAY_SIDE, 6, 25), "{l:?} : repère");
        }
        // Même à 16 pixels, le repère et la pastille ne se touchent pas.
        let small_badge = rgba(16, [200, 80, 40], badge);
        let small = rgba_look(16, [200, 80, 40], badge, Look::Muted, MARKS);
        for y in 0..16 {
            for x in 8..16 {
                assert_eq!(at(&small, 16, x, y), at(&small_badge, 16, x, y), "16 px : ({x}, {y})");
            }
        }
    }

    #[test]
    fn the_overlay_badge_shows_the_count() {
        let color = [200, 30, 40];
        let whites = |p: &[u8]| p.as_chunks::<4>().0.iter().filter(|q| q[..3] == [255, 255, 255] && q[3] == 255).count();
        for (count, label) in [(1, "1"), (9, "9"), (10, "9+"), (250, "9+")] {
            let px = overlay_pixels(count, color);
            let side = OVERLAY_SIDE;
            assert_eq!(px.len(), (side * side * 4) as usize);
            assert_eq!(overlay_label(count), label);
            assert_eq!(at(&px, side, 0, 0)[3], 0, "{count} : coin transparent");
            assert_eq!(at(&px, side, 15, 15)[3], 0);
            assert_eq!(at(&px, side, 2, 8), [200, 30, 40, 255], "{count} : fond de la couleur voulue");
            assert!(whites(&px) >= 8, "{count} : chiffres blancs présents ({})", whites(&px));
        }
        // Au-delà de 9, le même dessin : « 9+ ».
        assert_eq!(overlay_pixels(10, color), overlay_pixels(250, color));
        assert_ne!(overlay_pixels(1, color), overlay_pixels(9, color));
        assert_ne!(overlay_pixels(9, color), overlay_pixels(10, color));
        // Tout reste dans le disque : aucun pixel blanc dans un coin.
        for count in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] {
            let px = overlay_pixels(count, color);
            for (x, y) in [(0, 0), (15, 0), (0, 15), (15, 15), (1, 1), (14, 1), (1, 14), (14, 14)] {
                assert!(at(&px, OVERLAY_SIDE, x, y)[3] < 255 || at(&px, OVERLAY_SIDE, x, y)[..3] == color, "{count} : glyphe hors du disque en ({x}, {y})");
            }
        }
    }

    /// Propre à toutes les tailles de l'icône de l'application (lot « icône ») :
    /// bord du disque et bords de l'anneau adoucis, anneau lisible.
    #[test]
    fn edges_are_smoothed_and_the_ring_reads_at_every_size() {
        let accent = [0x58, 0x65, 0xf2];
        for side in [16, 20, 24, 32, 48, 256] {
            let px = rgba(side, accent, None);
            let mid = side / 2;
            // Rangée du milieu, du bord gauche au centre.
            let row: Vec<[u8; 4]> = (0..=mid).map(|x| at(&px, side, x, mid)).collect();
            assert!(row[0][3] > 0 && row[0][3] < 255, "{side} : bord du disque adouci ({})", row[0][3]);
            assert!(row[1..].iter().all(|p| p[3] == 255), "{side} : intérieur opaque");
            assert_eq!(*row.last().unwrap(), [0x58, 0x65, 0xf2, 255], "{side} : centre de la couleur d'accent");
            // L'anneau : au moins un pixel presque blanc en son milieu, de l'accent pur de part et d'autre.
            let ring = row.iter().map(|p| p[0].min(p[1])).max().unwrap_or(0);
            assert!(ring >= 200, "{side} : anneau lisible (au plus clair : {ring})");
            assert_eq!(row[1][..3], accent, "{side} : accent entre le bord et l'anneau");
            // Aucun pixel n'est d'une autre teinte qu'un mélange d'accent et de blanc.
            assert!(px.as_chunks::<4>().0.iter().all(|p| p[0] >= accent[0] && p[1] >= accent[1] && p[2] >= accent[2]), "{side} : teintes");
        }
        // En 256, les bords de l'anneau passent par des tons intermédiaires (pas d'escalier).
        let px = rgba(256, accent, None);
        let tones = px.as_chunks::<4>().0.iter().filter(|p| p[3] == 255 && p[0] > accent[0] && p[0] < 255).count();
        assert!(tones > 500, "anneau adouci en 256 ({tones} pixels intermédiaires)");
    }
}
