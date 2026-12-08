//! Conversions de couleurs et mise à l'échelle des images vidéo.
//!
//! Tout écrit dans des tampons fournis par l'appelant (`&mut Vec<u8>`) :
//! ils ne sont agrandis que si l'image grandit, donc aucune allocation par
//! image en régime établi. Couleurs : par défaut BT.601 à plage limitée
//! (16–235), ce que produisent et attendent les codecs du temps réel (WebRTC,
//! OpenH264) ; le lecteur des fichiers joints passe une [`Color`] (BT.709,
//! plage pleine) lue dans le fichier.

use super::{Frame, FrameData};

/// Taille de tampon incohérente avec les dimensions annoncées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadSize;

impl std::fmt::Display for BadSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("taille d'image incohérente")
    }
}

impl std::error::Error for BadSize {}

/// Plans I420 contigus, dimensions comprises.
#[derive(Debug, Clone, Copy)]
pub struct I420<'a> {
    pub width: usize,
    pub height: usize,
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
}

impl I420<'_> {
    fn check(&self) -> Result<(), BadSize> {
        let c = self.width.div_ceil(2) * self.height.div_ceil(2);
        if self.y.len() == self.width * self.height && self.u.len() == c && self.v.len() == c {
            Ok(())
        } else {
            Err(BadSize)
        }
    }
}

/// Plans NV12 contigus, dimensions comprises : la luminance, puis U et V entrelacés.
#[derive(Debug, Clone, Copy)]
pub struct Nv12<'a> {
    pub width: usize,
    pub height: usize,
    pub y: &'a [u8],
    pub uv: &'a [u8],
}

impl Nv12<'_> {
    fn check(&self) -> Result<(), BadSize> {
        let c = 2 * self.width.div_ceil(2) * self.height.div_ceil(2);
        if self.y.len() == self.width * self.height && self.uv.len() == c { Ok(()) } else { Err(BadSize) }
    }
}

/// Sépare le plan UV entrelacé d'une image NV12 de `width` × `height` en
/// deux plans U et V (leurs tampons sont réutilisés). Pour les encodeurs qui
/// veulent de l'I420 (OpenH264, VP8) : rare, le chemin ordinaire garde le NV12.
pub fn nv12_planes(width: usize, height: usize, uv: &[u8], u: &mut Vec<u8>, v: &mut Vec<u8>) -> Result<(), BadSize> {
    let c = width.div_ceil(2) * height.div_ceil(2);
    if uv.len() != 2 * c {
        return Err(BadSize);
    }
    u.clear();
    v.clear();
    u.extend(uv.as_chunks::<2>().0.iter().map(|p| p[0]));
    v.extend(uv.as_chunks::<2>().0.iter().map(|p| p[1]));
    Ok(())
}

fn fit(buf: &mut Vec<u8>, len: usize) {
    if buf.capacity() < len {
        // Tampon neuf ou trop petit : demandé déjà à zéro au système, qui
        // donne des pages vierges sans les écrire. `resize` aurait recopié
        // l'ancien contenu puis rempli le reste, avant que la conversion ne
        // réécrive tout.
        *buf = vec![0; len];
    } else {
        // Le contenu sera écrasé.
        buf.resize(len, 0);
    }
}

#[inline(always)]
fn clamp8(x: i32) -> u8 {
    x.clamp(0, 255) as u8
}

#[inline(always)]
fn sat8(x: i16) -> u8 {
    x.clamp(0, 255) as u8
}

// Vitesse (lot « vidéo ») : ces boucles traitent chaque pixel d'une image, et
// leur forme décide de tout. Écrites ligne par ligne, sur des tranches de
// même longueur, en entiers de 16 bits et sans indice calculé, le
// compilateur les traite par 16 octets à la fois ; compilées une seconde
// fois pour AVX2 (`*_avx2`, choisies à l'exécution quand le processeur le
// sait), par 32. Mesuré sur un i9 à 32 cœurs logiques, une image de 1080p :
// affichage d'un direct 22 ms → 0,27 ms (la boucle d'origine calculait une
// division et quatre contrôles de bornes par pixel), lecteur vidéo 9,5 ms →
// 0,27 ms.

/// Matrice de passage des couleurs : celle des définitions publiques des
/// normes (Recommandations UIT-R BT.601 et BT.709).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Matrix {
    /// Définition standard : les codecs du temps réel, et les vidéos sous 720 lignes.
    #[default]
    Bt601,
    /// Haute définition : la plupart des fichiers de 720 lignes et plus.
    Bt709,
}

/// Couleurs d'une vidéo : matrice et plage. Par défaut BT.601 à plage limitée
/// (16–235), comme les directs et les tuiles d'appel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color {
    pub matrix: Matrix,
    /// Plage pleine (0–255) au lieu de la plage limitée.
    pub full_range: bool,
}

impl Color {
    /// Couleurs d'une vidéo sans étiquette : BT.709 à partir de 720 lignes,
    /// BT.601 en dessous (règle de Serein, © 2026 Serein contributors).
    pub fn untagged(height: u32) -> Color {
        Color { matrix: if height >= 720 { Matrix::Bt709 } else { Matrix::Bt601 }, full_range: false }
    }
}

/// Coefficients de [`row444`], en virgule fixe ×64 (le rouge, le vert et le
/// bleu sortent de `>> 6`), recalculés depuis les coefficients de luminance
/// de la norme : `Kr` et `Kb`, et le rapport de plage (255/219 pour la
/// luminance, 255/224 pour la chrominance en plage limitée).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Coeffs {
    /// Gain de luminance ×128 (la boucle divise par 2 : 74,5 est un demi-entier).
    ky: u16,
    /// Décalage de luminance : noir de la plage × gain, moins 32 d'arrondi.
    off: i16,
    /// Rouge selon V.
    rv: i16,
    /// Vert selon U, puis selon V (à retrancher).
    gu: i16,
    gv: i16,
    /// Bleu selon U.
    bu: i16,
}

impl Coeffs {
    fn of(color: Color) -> Coeffs {
        let (kr, kb) = match color.matrix {
            Matrix::Bt601 => (0.299f64, 0.114f64),
            Matrix::Bt709 => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let (ys, cs, black): (f64, f64, f64) = if color.full_range { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0) };
        let q = |x: f64| (x * 64.0).round() as i16;
        let ky = (ys * 128.0).round();
        Coeffs {
            ky: ky as u16,
            off: (black * ky / 2.0 - 32.0) as i16,
            rv: q(2.0 * (1.0 - kr) * cs),
            gu: q(2.0 * kb * (1.0 - kb) / kg * cs),
            gv: q(2.0 * kr * (1.0 - kr) / kg * cs),
            bu: q(2.0 * (1.0 - kb) * cs),
        }
    }
}

/// Coefficients envoyés au shader de la conversion par la carte graphique
/// (`ui::video::gpu`) : les mêmes constantes de norme que [`Coeffs`], en flottants
/// sur des échantillons normalisés (0..1). [`ShaderCoeffs::apply`] est la même
/// formule sur le processeur : elle sert d'étalon aux essais, sans contexte
/// OpenGL.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaderCoeffs {
    /// Noir de la luminance (16/255 en plage limitée, 0 en plage pleine).
    pub y_black: f32,
    /// Gain de luminance (255/219 en plage limitée, 1 en plage pleine).
    pub y_gain: f32,
    /// Milieu de la chrominance (128/255).
    pub c_mid: f32,
    /// Rouge selon V ; vert selon U puis selon V (à retrancher) ; bleu selon U.
    pub rv: f32,
    pub gu: f32,
    pub gv: f32,
    pub bu: f32,
}

impl ShaderCoeffs {
    pub fn of(color: Color) -> ShaderCoeffs {
        let (kr, kb) = match color.matrix {
            Matrix::Bt601 => (0.299f64, 0.114f64),
            Matrix::Bt709 => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let (ys, cs, black): (f64, f64, f64) = if color.full_range { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0) };
        ShaderCoeffs {
            y_black: (black / 255.0) as f32,
            y_gain: ys as f32,
            c_mid: (128.0 / 255.0) as f32,
            rv: (2.0 * (1.0 - kr) * cs) as f32,
            gu: (2.0 * kb * (1.0 - kb) / kg * cs) as f32,
            gv: (2.0 * kr * (1.0 - kr) / kg * cs) as f32,
            bu: (2.0 * (1.0 - kb) * cs) as f32,
        }
    }

    /// Le calcul du shader sur un triplet d'octets (arrondi au plus proche, comme la carte).
    pub fn apply(&self, [y, u, v]: [u8; 3]) -> [u8; 3] {
        let c = (f32::from(y) / 255.0 - self.y_black) * self.y_gain;
        let d = f32::from(u) / 255.0 - self.c_mid;
        let e = f32::from(v) / 255.0 - self.c_mid;
        let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(c + self.rv * e), q(c - self.gu * d - self.gv * e), q(c + self.bu * d)]
    }
}

/// Une ligne : un Y, un U et un V par pixel → RGBA opaque, en virgule fixe
/// ×64 (voir [`Coeffs`] ; BT.601 à plage limitée : 1,164 soit 74,5 (×149
/// puis ÷2), 1,596, 0,391, 0,813, 2,018). Tout tient sur 16 bits, sauf le
/// bleu d'une couleur hors gamme, que l'addition saturée borne comme
/// l'aurait fait le calcul exact.
#[inline(always)]
fn row444(k: Coeffs, y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
    for (((px, &y), &u), &v) in out.as_chunks_mut::<4>().0.iter_mut().zip(y).zip(u).zip(v) {
        let c = ((u16::from(y) * k.ky) >> 1) as i16 - k.off;
        let d = i16::from(u) - 128;
        let e = i16::from(v) - 128;
        let r = c + k.rv * e;
        let g = c - k.gu * d - k.gv * e;
        let b = c.saturating_add(k.bu * d);
        *px = [sat8(r >> 6), sat8(g >> 6), sat8(b >> 6), 255];
    }
}

/// Lignes de travail de [`i420_to_rgba_sized`], gardées par fil : rien n'est
/// alloué d'une image à l'autre.
#[derive(Default)]
struct Rows {
    /// (largeur source, largeur de sortie) de `xs`.
    key: (usize, usize),
    /// Colonne source de chaque colonne de sortie (plus proche voisin).
    xs: Vec<u32>,
    /// Y, U et V de la ligne en cours, un par pixel de sortie.
    yuv: Vec<u8>,
}

thread_local! {
    static ROWS: std::cell::RefCell<Rows> = std::cell::RefCell::default();
}

impl Rows {
    fn prepare(&mut self, sw: usize, w: usize) {
        if self.key != (sw, w) || self.xs.len() != w {
            self.xs.clear();
            self.xs.extend((0..w).map(|ox| (ox * sw / w) as u32));
            self.key = (sw, w);
        }
        fit(&mut self.yuv, w * 3);
    }
}

#[inline(always)]
fn i420_rows(k: Coeffs, src: I420<'_>, w: usize, h: usize, out: &mut [u8], rows: &mut Rows) {
    let (sw, sh) = (src.width, src.height);
    let cw = sw.div_ceil(2);
    let (ty, rest) = rows.yuv.split_at_mut(w);
    let (tu, tv) = rest.split_at_mut(w);
    for (oy, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let sy = oy * sh / h;
        let ys = &src.y[sy * sw..sy * sw + sw];
        let us = &src.u[(sy / 2) * cw..(sy / 2) * cw + cw];
        let vs = &src.v[(sy / 2) * cw..(sy / 2) * cw + cw];
        if sw == w {
            // Même largeur : la chrominance est doublée, la luminance lue en place.
            for (d, &s) in tu.as_chunks_mut::<2>().0.iter_mut().zip(us) {
                *d = [s, s];
            }
            for (d, &s) in tv.as_chunks_mut::<2>().0.iter_mut().zip(vs) {
                *d = [s, s];
            }
            if !w.is_multiple_of(2) {
                tu[w - 1] = us[cw - 1];
                tv[w - 1] = vs[cw - 1];
            }
            row444(k, ys, tu, tv, line);
        } else {
            for (((a, b), c), &x) in ty.iter_mut().zip(tu.iter_mut()).zip(tv.iter_mut()).zip(&rows.xs) {
                let x = x as usize;
                *a = ys[x];
                *b = us[x / 2];
                *c = vs[x / 2];
            }
            row444(k, ty, tu, tv, line);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn i420_rows_avx2(k: Coeffs, src: I420<'_>, w: usize, h: usize, out: &mut [u8], rows: &mut Rows) {
    i420_rows(k, src, w, h, out, rows)
}

/// [`i420_rows`] pour une source NV12 : la chrominance se lit entrelacée.
#[inline(always)]
fn nv12_to_rgba_rows(k: Coeffs, src: Nv12<'_>, w: usize, h: usize, out: &mut [u8], rows: &mut Rows) {
    let (sw, sh) = (src.width, src.height);
    let cw = sw.div_ceil(2);
    let (ty, rest) = rows.yuv.split_at_mut(w);
    let (tu, tv) = rest.split_at_mut(w);
    for (oy, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let sy = oy * sh / h;
        let ys = &src.y[sy * sw..sy * sw + sw];
        let uvs = &src.uv[(sy / 2) * cw * 2..(sy / 2) * cw * 2 + cw * 2];
        if sw == w {
            for ((d, e), s) in tu.as_chunks_mut::<2>().0.iter_mut().zip(tv.as_chunks_mut::<2>().0.iter_mut()).zip(uvs.as_chunks::<2>().0) {
                *d = [s[0], s[0]];
                *e = [s[1], s[1]];
            }
            if !w.is_multiple_of(2) {
                tu[w - 1] = uvs[cw * 2 - 2];
                tv[w - 1] = uvs[cw * 2 - 1];
            }
            row444(k, ys, tu, tv, line);
        } else {
            for (((a, b), c), &x) in ty.iter_mut().zip(tu.iter_mut()).zip(tv.iter_mut()).zip(&rows.xs) {
                let x = x as usize;
                *a = ys[x];
                *b = uvs[(x / 2) * 2];
                *c = uvs[(x / 2) * 2 + 1];
            }
            row444(k, ty, tu, tv, line);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn nv12_to_rgba_rows_avx2(k: Coeffs, src: Nv12<'_>, w: usize, h: usize, out: &mut [u8], rows: &mut Rows) {
    nv12_to_rgba_rows(k, src, w, h, out, rows)
}

/// NV12 → RGBA (alpha opaque) de `w` × `h`, au plus proche voisin, dans une
/// tranche de `w * h * 4` octets : l'aperçu local d'une caméra, sans repasser par l'I420.
pub fn nv12_to_rgba_into(src: Nv12<'_>, w: usize, h: usize, out: &mut [u8]) -> Result<(), BadSize> {
    nv12_to_rgba_into_color(src, w, h, out, Color::default())
}

/// Comme [`nv12_to_rgba_into`], avec les couleurs `color`.
pub fn nv12_to_rgba_into_color(src: Nv12<'_>, w: usize, h: usize, out: &mut [u8], color: Color) -> Result<(), BadSize> {
    let k = Coeffs::of(color);
    let (sw, sh) = (src.width, src.height);
    if sw == 0 || sh == 0 || w == 0 || h == 0 || out.len() != w * h * 4 {
        return Err(BadSize);
    }
    src.check()?;
    ROWS.with_borrow_mut(|rows| {
        rows.prepare(sw, w);
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 vient d'être constaté sur ce processeur.
            return unsafe { nv12_to_rgba_rows_avx2(k, src, w, h, out, rows) };
        }
        nv12_to_rgba_rows(k, src, w, h, out, rows)
    });
    Ok(())
}

/// Met `buf` à `pixels` pixels et rend ses octets : quatre par pixel, dans
/// l'ordre rouge, vert, bleu, alpha. Un tampon de mots de 32 bits peut devenir
/// une image d'egui sans être recopié : les pixels d'egui sont alignés sur
/// quatre octets, ce qu'un `Vec<u8>` ne garantit pas (lot « textures »).
pub fn pixel_bytes(buf: &mut Vec<u32>, pixels: usize) -> &mut [u8] {
    if buf.capacity() < pixels {
        // Demandé à zéro au système : des pages vierges, que personne n'écrit avant la conversion.
        *buf = vec![0; pixels];
    } else {
        buf.resize(pixels, 0);
    }
    bytemuck::cast_slice_mut(buf)
}

/// I420 → RGBA (alpha opaque) de `w` × `h`, au plus proche voisin : pour une
/// texture à la taille affichée. Des plans plus longs qu'annoncé sont
/// acceptés ; trop courts, ou une taille nulle : refusés.
pub fn i420_to_rgba_sized(src: I420<'_>, w: usize, h: usize, out: &mut Vec<u8>) -> Result<(), BadSize> {
    if w == 0 || h == 0 {
        return Err(BadSize);
    }
    fit(out, w * h * 4);
    i420_to_rgba_into(src, w, h, out)
}

/// Comme [`i420_to_rgba_sized`], dans une tranche de `w * h * 4` octets.
pub fn i420_to_rgba_into(src: I420<'_>, w: usize, h: usize, out: &mut [u8]) -> Result<(), BadSize> {
    i420_to_rgba_into_color(src, w, h, out, Color::default())
}

/// Comme [`i420_to_rgba_into`], avec les couleurs `color`.
pub fn i420_to_rgba_into_color(src: I420<'_>, w: usize, h: usize, out: &mut [u8], color: Color) -> Result<(), BadSize> {
    let k = Coeffs::of(color);
    let (sw, sh) = (src.width, src.height);
    let c = sw.div_ceil(2) * sh.div_ceil(2);
    if sw == 0 || sh == 0 || w == 0 || h == 0 || out.len() != w * h * 4 || src.y.len() < sw * sh || src.u.len() < c || src.v.len() < c {
        return Err(BadSize);
    }
    ROWS.with_borrow_mut(|rows| {
        rows.prepare(sw, w);
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 vient d'être constaté sur ce processeur.
            return unsafe { i420_rows_avx2(k, src, w, h, out, rows) };
        }
        i420_rows(k, src, w, h, out, rows)
    });
    Ok(())
}

/// I420 → RGBA (alpha opaque).
pub fn i420_to_rgba(src: I420<'_>, out: &mut Vec<u8>) -> Result<(), BadSize> {
    src.check()?;
    if src.width == 0 || src.height == 0 {
        out.clear();
        return Ok(());
    }
    i420_to_rgba_sized(src, src.width, src.height, out)
}

#[inline(always)]
fn bgra_rows(src: &[u8], sw: usize, sh: usize, w: usize, h: usize, out: &mut [u8], xs: &[u32]) {
    for (oy, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let sy = oy * sh / h;
        let row = src[sy * sw * 4..(sy * sw + sw) * 4].as_chunks::<4>().0;
        if sw == w {
            for (d, s) in line.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                *d = [s[2], s[1], s[0], 255];
            }
        } else {
            for (d, &x) in line.as_chunks_mut::<4>().0.iter_mut().zip(xs) {
                let s = row[x as usize];
                *d = [s[2], s[1], s[0], 255];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn bgra_rows_avx2(src: &[u8], sw: usize, sh: usize, w: usize, h: usize, out: &mut [u8], xs: &[u32]) {
    bgra_rows(src, sw, sh, w, h, out, xs)
}

/// BGRA de `sw` × `sh` → RGBA de `w` × `h` (plus proche voisin, échange
/// rouge/bleu, alpha forcé opaque). Une source plus longue qu'annoncé est
/// acceptée ; trop courte, ou une taille nulle : refusée.
pub fn bgra_to_rgba_sized(sw: usize, sh: usize, src: &[u8], w: usize, h: usize, out: &mut Vec<u8>) -> Result<(), BadSize> {
    if w == 0 || h == 0 {
        return Err(BadSize);
    }
    fit(out, w * h * 4);
    bgra_to_rgba_into(sw, sh, src, w, h, out)
}

/// Comme [`bgra_to_rgba_sized`], dans une tranche de `w * h * 4` octets.
pub fn bgra_to_rgba_into(sw: usize, sh: usize, src: &[u8], w: usize, h: usize, out: &mut [u8]) -> Result<(), BadSize> {
    if sw == 0 || sh == 0 || w == 0 || h == 0 || out.len() != w * h * 4 || src.len() < sw * sh * 4 {
        return Err(BadSize);
    }
    ROWS.with_borrow_mut(|rows| {
        rows.prepare(sw, w);
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 vient d'être constaté sur ce processeur.
            return unsafe { bgra_rows_avx2(src, sw, sh, w, h, out, &rows.xs) };
        }
        bgra_rows(src, sw, sh, w, h, out, &rows.xs)
    });
    Ok(())
}

/// BGRA → RGBA (échange rouge/bleu, alpha forcé opaque : les captures
/// d'écran laissent souvent un alpha à 0).
pub fn bgra_to_rgba(width: usize, height: usize, src: &[u8], out: &mut Vec<u8>) -> Result<(), BadSize> {
    if src.len() != width * height * 4 {
        return Err(BadSize);
    }
    if src.is_empty() {
        out.clear();
        return Ok(());
    }
    bgra_to_rgba_sized(width, height, src, width, height, out)
}

/// N'importe quelle [`Frame`] → RGBA, pour une texture.
pub fn frame_to_rgba(f: &Frame, out: &mut Vec<u8>) -> Result<(), BadSize> {
    let (w, h) = (f.width as usize, f.height as usize);
    match &f.data {
        FrameData::I420 { y, u, v } => i420_to_rgba(I420 { width: w, height: h, y, u, v }, out),
        FrameData::Nv12 { y, uv } => {
            if w == 0 || h == 0 {
                out.clear();
                return Ok(());
            }
            fit(out, w * h * 4);
            nv12_to_rgba_into(Nv12 { width: w, height: h, y, uv }, w, h, out)
        }
        FrameData::Bgra(b) => bgra_to_rgba(w, h, b, out),
    }
}

/// N'importe quelle [`Frame`] → RGBA à sa taille, dans une tranche de
/// `largeur * hauteur * 4` octets.
pub fn frame_to_rgba_into(f: &Frame, out: &mut [u8]) -> Result<(), BadSize> {
    frame_to_rgba_into_color(f, out, Color::default())
}

/// Comme [`frame_to_rgba_into`], avec les couleurs `color` (les images BGRA, déjà
/// en RVB, n'en dépendent pas).
pub fn frame_to_rgba_into_color(f: &Frame, out: &mut [u8], color: Color) -> Result<(), BadSize> {
    let (w, h) = (f.width as usize, f.height as usize);
    match &f.data {
        FrameData::I420 { y, u, v } => {
            let src = I420 { width: w, height: h, y, u, v };
            src.check()?;
            i420_to_rgba_into_color(src, w, h, out, color)
        }
        FrameData::Nv12 { y, uv } => nv12_to_rgba_into_color(Nv12 { width: w, height: h, y, uv }, w, h, out, color),
        FrameData::Bgra(b) if b.len() == w * h * 4 => bgra_to_rgba_into(w, h, b, w, h, out),
        FrameData::Bgra(_) => Err(BadSize),
    }
}

#[inline(always)]
fn luma(b: u8, g: u8, r: u8) -> u8 {
    // BT.601, plage limitée, virgule fixe ×256 : 0.257, 0.504, 0.098.
    // Somme au plus 56 228 : tient sur 16 bits, que le compilateur vectorise par 16 ou 32 pixels.
    (((66 * u16::from(r) + 129 * u16::from(g) + 25 * u16::from(b) + 128) >> 8) + 16) as u8
}

/// Luminance des `ew` premiers pixels de chaque ligne, la source ayant des
/// lignes de `width` pixels.
#[inline(always)]
fn luma_rows(width: usize, src: &[u8], ew: usize, dy: &mut [u8]) {
    for (d, line) in dy.chunks_exact_mut(ew).zip(src.chunks_exact(width * 4)) {
        for (d, p) in d.iter_mut().zip(line[..ew * 4].as_chunks::<4>().0) {
            *d = luma(p[0], p[1], p[2]);
        }
    }
}

/// U et V d'un bloc 2×2 : `p` en est les deux pixels du haut, `q` ceux du bas.
#[inline(always)]
fn chroma2x2(p: &[u8; 8], q: &[u8; 8]) -> [u8; 2] {
    let sb = i32::from(u16::from(p[0]) + u16::from(p[4]) + u16::from(q[0]) + u16::from(q[4]));
    let sg = i32::from(u16::from(p[1]) + u16::from(p[5]) + u16::from(q[1]) + u16::from(q[5]));
    let sr = i32::from(u16::from(p[2]) + u16::from(p[6]) + u16::from(q[2]) + u16::from(q[6]));
    // Somme de 4 pixels : les coefficients ×256 deviennent ×1024.
    [clamp8(((-38 * sr - 74 * sg + 112 * sb + 512) >> 10) + 128), clamp8(((112 * sr - 94 * sg - 18 * sb + 512) >> 10) + 128)]
}

/// Côtés pairs (toute image envoyée à un encodeur) : les blocs 2×2 sont lus
/// par tranches de huit octets sur deux lignes, sans calcul d'indice ni test
/// de bord, ce que le compilateur vectorise. Mêmes formules, mêmes valeurs
/// que la boucle générale (test `even_fast_path_matches`).
/// Mesuré en 4K : 9,0 ms par image avant, 7,7 ms après.
#[inline(always)]
fn i420_even(width: usize, src: &[u8], y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    let (stride, cw) = (width * 4, width / 2);
    luma_rows(width, src, width, y);
    for ((rows, du), dv) in src.chunks_exact(stride * 2).zip(u.chunks_exact_mut(cw)).zip(v.chunks_exact_mut(cw)) {
        let (top, bottom) = rows.split_at(stride);
        for (((p, q), du), dv) in top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0).zip(du.iter_mut()).zip(dv.iter_mut()) {
            [*du, *dv] = chroma2x2(p, q);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn i420_even_avx2(width: usize, src: &[u8], y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    i420_even(width, src, y, u, v)
}

/// BGRA → I420. La chrominance est la moyenne de chaque bloc 2×2 (ou de ce
/// qu'il en reste sur un bord impair).
pub fn bgra_to_i420(width: usize, height: usize, src: &[u8], y: &mut Vec<u8>, u: &mut Vec<u8>, v: &mut Vec<u8>) -> Result<(), BadSize> {
    if src.len() != width * height * 4 {
        return Err(BadSize);
    }
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    fit(y, width * height);
    fit(u, cw * ch);
    fit(v, cw * ch);
    if width == 0 || height == 0 {
        return Ok(());
    }
    let stride = width * 4;
    if width.is_multiple_of(2) && height.is_multiple_of(2) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 vient d'être constaté sur ce processeur.
            unsafe { i420_even_avx2(width, src, y, u, v) };
            return Ok(());
        }
        i420_even(width, src, y, u, v);
        return Ok(());
    }
    luma_rows(width, src, width, y);
    for cy in 0..ch {
        let r0 = cy * 2;
        let r1 = (r0 + 1).min(height - 1);
        for cx in 0..cw {
            let x0 = cx * 2;
            let x1 = (x0 + 1).min(width - 1);
            let (mut sb, mut sg, mut sr) = (0i32, 0i32, 0i32);
            for (row, col) in [(r0, x0), (r0, x1), (r1, x0), (r1, x1)] {
                let p = &src[row * stride + col * 4..row * stride + col * 4 + 4];
                sb += i32::from(p[0]);
                sg += i32::from(p[1]);
                sr += i32::from(p[2]);
            }
            u[cy * cw + cx] = clamp8(((-38 * sr - 74 * sg + 112 * sb + 512) >> 10) + 128);
            v[cy * cw + cx] = clamp8(((112 * sr - 94 * sg - 18 * sb + 512) >> 10) + 128);
        }
    }
    Ok(())
}

/// BGRA (lignes de `width` pixels) → NV12 de `ew` × `eh`, écrit dans `dst`
/// (`ew * eh * 3 / 2` octets : la luminance, puis U et V entrelacés).
/// `ew` et `eh` sont pairs et tiennent dans la source : une dernière colonne
/// ou ligne impaire est rognée. Mêmes valeurs que [`bgra_to_i420`].
///
/// Pour l'encodeur de la carte graphique : la conversion s'écrit dans son
/// tampon d'entrée, sans passer par trois plans intermédiaires (12 Mo gardés
/// pendant un partage en 4K, et une copie de plus par image).
pub fn bgra_to_nv12(width: usize, src: &[u8], ew: usize, eh: usize, dst: &mut [u8]) -> Result<(), BadSize> {
    let stride = width * 4;
    if ew == 0 || eh == 0 || !ew.is_multiple_of(2) || !eh.is_multiple_of(2) || ew > width || src.len() < stride * eh || dst.len() != ew * eh * 3 / 2 {
        return Err(BadSize);
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 vient d'être constaté sur ce processeur.
        unsafe { nv12_rows_avx2(width, src, ew, eh, dst) };
        return Ok(());
    }
    nv12_rows(width, src, ew, eh, dst);
    Ok(())
}

#[inline(always)]
fn nv12_rows(width: usize, src: &[u8], ew: usize, eh: usize, dst: &mut [u8]) {
    let stride = width * 4;
    let (dy, duv) = dst.split_at_mut(ew * eh);
    luma_rows(width, src, ew, dy);
    for (rows, d) in src.chunks_exact(stride * 2).zip(duv.chunks_exact_mut(ew)) {
        let (top, bottom) = rows.split_at(stride);
        for ((p, q), d) in top[..ew * 4].as_chunks::<8>().0.iter().zip(bottom[..ew * 4].as_chunks::<8>().0).zip(d.as_chunks_mut::<2>().0) {
            *d = chroma2x2(p, q);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn nv12_rows_avx2(width: usize, src: &[u8], ew: usize, eh: usize, dst: &mut [u8]) {
    nv12_rows(width, src, ew, eh, dst)
}

/// Seuil provisoire de la moyenne 2 × 2, à ajuster après la mesure des
/// textures : quand la taille affichée tient dans cette part de la source (sur
/// chaque côté), l'image est d'abord réduite de moitié par une moyenne 2 × 2
/// (qui garde les traits fins) ; au-delà, on téléverse la taille de la source
/// et la carte graphique, en filtrage linéaire, réduit seule.
pub const HALVE_AT: f64 = 0.5;

/// L'image `sw` × `sh` affichée en `w` × `h` passe-t-elle par la moyenne 2 × 2 ?
pub fn halves(sw: u32, sh: u32, w: u32, h: u32) -> bool {
    sw > 1 && sh > 1 && f64::from(w) <= f64::from(sw) * HALVE_AT && f64::from(h) <= f64::from(sh) * HALVE_AT
}

/// Nombre de moyennes 2 × 2 à enchaîner : la règle de [`halves`] est reprise sur
/// l'image déjà réduite, tant que la taille affichée tient encore dans sa moitié
/// (sans cela, la carte réduirait de plus de 2 : 1 en linéaire et sauterait des lignes).
pub fn halvings(sw: u32, sh: u32, w: u32, h: u32) -> u32 {
    let (mut cw, mut ch, mut n) = (sw, sh, 0);
    while halves(cw, ch, w, h) {
        let (hw, hh) = half_size(cw as usize, ch as usize);
        (cw, ch, n) = (hw as u32, hh as u32, n + 1);
    }
    n
}

/// Taille d'une image de `w` × `h` après `n` réductions de moitié.
pub fn halved_size(w: usize, h: usize, n: u32) -> (usize, usize) {
    (0..n).fold((w, h), |(w, h), _| half_size(w, h))
}

/// Taille d'une image de `w` × `h` réduite de moitié (arrondie au-dessus).
pub fn half_size(w: usize, h: usize) -> (usize, usize) {
    (w.div_ceil(2), h.div_ceil(2))
}

/// Plans de travail de la réduction de moitié, gardés d'une image à l'autre.
#[derive(Default)]
pub struct Halved {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    /// Plan UV moyenné, avant sa séparation (NV12).
    uv: Vec<u8>,
    /// Second jeu de plans : cible des passes suivantes, échangé avec le premier.
    y2: Vec<u8>,
    u2: Vec<u8>,
    v2: Vec<u8>,
}

/// Une passe de plus sur un plan déjà réduit : `plane` est remplacé par sa moyenne 2 × 2.
fn halve_again(plane: &mut Vec<u8>, tmp: &mut Vec<u8>, pw: usize, ph: usize, ch: usize) {
    halve_plane(plane, pw, ph, ch, tmp);
    std::mem::swap(plane, tmp);
}

/// Moyenne 2 × 2 d'un plan de `pw` × `ph` échantillons de `ch` octets (1 ou 2
/// ou 4, entrelacés) vers `ceil(pw / 2)` × `ceil(ph / 2)` ; un bord impair se
/// moyenne avec lui-même. Arrondi au plus proche, comme [`Scaler`] à la moitié exacte.
#[inline(always)]
fn halve_rows(src: &[u8], pw: usize, ph: usize, ch: usize, dst: &mut [u8]) {
    let (dw, _) = half_size(pw, ph);
    let stride = pw * ch;
    for (oy, line) in dst.chunks_exact_mut(dw * ch).enumerate() {
        let top = &src[2 * oy * stride..(2 * oy + 1) * stride];
        let b = (2 * oy + 1).min(ph - 1);
        let bottom = &src[b * stride..(b + 1) * stride];
        if ch == 1 {
            for ((d, p), q) in line.iter_mut().zip(top.as_chunks::<2>().0).zip(bottom.as_chunks::<2>().0) {
                *d = ((u16::from(p[0]) + u16::from(p[1]) + u16::from(q[0]) + u16::from(q[1]) + 2) >> 2) as u8;
            }
        } else if ch == 4 {
            for ((d, p), q) in line.as_chunks_mut::<4>().0.iter_mut().zip(top.as_chunks::<8>().0).zip(bottom.as_chunks::<8>().0) {
                for c in 0..4 {
                    d[c] = ((u16::from(p[c]) + u16::from(p[c + 4]) + u16::from(q[c]) + u16::from(q[c + 4]) + 2) >> 2) as u8;
                }
            }
        } else {
            for ((d, p), q) in line.as_chunks_mut::<2>().0.iter_mut().zip(top.as_chunks::<4>().0).zip(bottom.as_chunks::<4>().0) {
                for c in 0..2 {
                    d[c] = ((u16::from(p[c]) + u16::from(p[c + 2]) + u16::from(q[c]) + u16::from(q[c + 2]) + 2) >> 2) as u8;
                }
            }
        }
        if pw % 2 == 1 {
            // Dernière colonne seule : moyenne verticale.
            for c in 0..ch {
                line[(dw - 1) * ch + c] = ((u16::from(top[stride - ch + c]) + u16::from(bottom[stride - ch + c]) + 1) >> 1) as u8;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn halve_rows_avx2(src: &[u8], pw: usize, ph: usize, ch: usize, dst: &mut [u8]) {
    halve_rows(src, pw, ph, ch, dst)
}

fn halve_plane(src: &[u8], pw: usize, ph: usize, ch: usize, dst: &mut Vec<u8>) {
    let (dw, dh) = half_size(pw, ph);
    fit(dst, dw * dh * ch);
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 vient d'être constaté sur ce processeur.
        return unsafe { halve_rows_avx2(src, pw, ph, ch, dst) };
    }
    halve_rows(src, pw, ph, ch, dst)
}

/// N'importe quelle [`Frame`] → RGBA réduit de moitié `n` fois (au moins une)
/// par moyenne 2 × 2 (les plans YUV sont moyennés avant la conversion), dans
/// une tranche de [`halved_size`] × 4 octets. `work` garde les plans réduits :
/// aucune allocation d'une image à l'autre.
pub fn frame_to_rgba_halved_into(f: &Frame, n: u32, work: &mut Halved, out: &mut [u8]) -> Result<(), BadSize> {
    frame_to_rgba_halved_into_color(f, n, work, out, Color::default())
}

/// Comme [`frame_to_rgba_halved_into`], avec les couleurs `color`.
pub fn frame_to_rgba_halved_into_color(f: &Frame, n: u32, work: &mut Halved, out: &mut [u8], color: Color) -> Result<(), BadSize> {
    let (w, h) = (f.width as usize, f.height as usize);
    let (hw, hh) = halved_size(w, h, n);
    if n == 0 || w == 0 || h == 0 || out.len() != hw * hh * 4 {
        return Err(BadSize);
    }
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let Halved { y, u, v, uv, y2, u2, v2 } = work;
    match &f.data {
        FrameData::I420 { y: sy, u: su, v: sv } => {
            if sy.len() != w * h || su.len() != cw * ch || sv.len() != cw * ch {
                return Err(BadSize);
            }
            halve_plane(sy, w, h, 1, y);
            halve_plane(su, cw, ch, 1, u);
            halve_plane(sv, cw, ch, 1, v);
        }
        FrameData::Nv12 { y: sy, uv: suv } => {
            if sy.len() != w * h || suv.len() != cw * ch * 2 {
                return Err(BadSize);
            }
            halve_plane(sy, w, h, 1, y);
            halve_plane(suv, cw, ch, 2, uv);
            let (dw, dh) = half_size(cw, ch);
            fit(u, dw * dh);
            fit(v, dw * dh);
            for ((pair, du), dv) in uv.as_chunks::<2>().0.iter().zip(u.iter_mut()).zip(v.iter_mut()) {
                *du = pair[0];
                *dv = pair[1];
            }
        }
        FrameData::Bgra(b) => {
            if b.len() != w * h * 4 {
                return Err(BadSize);
            }
            // Moyenne en BGRA dans le tampon `y`, puis échange rouge/bleu.
            halve_plane(b, w, h, 4, y);
            let (mut pw, mut ph) = half_size(w, h);
            for _ in 1..n {
                halve_again(y, y2, pw, ph, 4);
                (pw, ph) = half_size(pw, ph);
            }
            for (d, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(y.as_chunks::<4>().0) {
                *d = [s[2], s[1], s[0], 255];
            }
            return Ok(());
        }
    }
    // Passes suivantes (I420, et NV12 dont les plans sont séparés) : luma, puis chroma.
    let (mut pw, mut ph) = half_size(w, h);
    let (mut qw, mut qh) = half_size(cw, ch);
    for _ in 1..n {
        halve_again(y, y2, pw, ph, 1);
        halve_again(u, u2, qw, qh, 1);
        halve_again(v, v2, qw, qh, 1);
        (pw, ph) = half_size(pw, ph);
        (qw, qh) = half_size(qw, qh);
    }
    i420_to_rgba_into_color(I420 { width: hw, height: hh, y, u, v }, hw, hh, out, color)
}

/// Mise à l'échelle bilinéaire d'images RGBA. Garde ses tables de
/// coefficients d'un appel à l'autre : rien n'est alloué tant que les
/// dimensions ne changent pas.
#[derive(Default)]
pub struct Scaler {
    key: (usize, usize, usize, usize),
    /// Par colonne de destination : indice de la colonne source de gauche et poids de droite (×256).
    xs: Vec<(u32, u32)>,
    ys: Vec<(u32, u32)>,
    /// Les deux lignes sources d'une ligne de sortie, mêlées, sur 16 bits.
    mix: Vec<u16>,
}

fn table(src: usize, dst: usize, out: &mut Vec<(u32, u32)>) {
    out.clear();
    // Centres de pixels alignés (comme la plupart des bibliothèques d'images), en ×65536.
    let step = ((src as u64) << 16) / dst as u64;
    let max = (src - 1) as i64;
    for i in 0..dst {
        let pos = ((i as i64 * step as i64) + (step as i64 >> 1) - (1 << 15)).max(0);
        let i0 = (pos >> 16).min(max);
        let frac = if i0 >= max { 0 } else { (pos & 0xffff) >> 8 };
        out.push((i0 as u32, frac as u32));
    }
}

impl Scaler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Met `src` (`sw`×`sh`, RGBA) à la taille `dw`×`dh` dans `out`.
    pub fn scale_rgba(&mut self, src: &[u8], sw: usize, sh: usize, out: &mut Vec<u8>, dw: usize, dh: usize) -> Result<(), BadSize> {
        if src.len() != sw * sh * 4 || sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return Err(BadSize);
        }
        fit(out, dw * dh * 4);
        self.scale_rgba_into(src, sw, sh, out, dw, dh)
    }

    /// Comme [`Scaler::scale_rgba`], dans une tranche de `dw * dh * 4` octets.
    pub fn scale_rgba_into(&mut self, src: &[u8], sw: usize, sh: usize, out: &mut [u8], dw: usize, dh: usize) -> Result<(), BadSize> {
        if src.len() != sw * sh * 4 || sw == 0 || sh == 0 || dw == 0 || dh == 0 || out.len() != dw * dh * 4 {
            return Err(BadSize);
        }
        if (sw, sh) == (dw, dh) {
            out.copy_from_slice(src);
            return Ok(());
        }
        let stride = sw * 4;
        // Moitié exacte : les quatre poids valent un quart, et le calcul
        // général se réduit à la moyenne arrondie de chaque bloc 2×2.
        // Mesuré, de la 4K au 1080p : 7,5 ms → 1,8 ms.
        if (sw, sh) == (dw * 2, dh * 2) {
            for (line, rows) in out.chunks_exact_mut(dw * 4).zip(src.chunks_exact(stride * 2)) {
                let (top, bottom) = rows.split_at(stride);
                for ((d, p), q) in line.as_chunks_mut::<4>().0.iter_mut().zip(top.as_chunks::<8>().0).zip(bottom.as_chunks::<8>().0) {
                    for c in 0..4 {
                        d[c] = ((u16::from(p[c]) + u16::from(p[c + 4]) + u16::from(q[c]) + u16::from(q[c + 4]) + 2) >> 2) as u8;
                    }
                }
            }
            return Ok(());
        }
        if self.key != (sw, sh, dw, dh) {
            table(sw, dw, &mut self.xs);
            table(sh, dh, &mut self.ys);
            self.key = (sw, sh, dw, dh);
        }
        self.mix.resize(stride, 0);
        // En deux passes, aux mêmes valeurs qu'en une (aucun arrondi entre
        // les deux) : la verticale mêle deux lignes entières sans indice, ce
        // que le compilateur vectorise ; l'horizontale ne lit plus que deux
        // pixels par pixel de sortie. Mesuré, de la 4K au 1440p : 13,2 ms → 7,8 ms.
        for (line, &(y0, fy)) in out.chunks_exact_mut(dw * 4).zip(&self.ys) {
            let y0 = y0 as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let (top, bottom) = (&src[y0 * stride..y0 * stride + stride], &src[y1 * stride..y1 * stride + stride]);
            // 255 × 256 = 65 280 : tient sur 16 bits.
            let (fy, gy) = (fy as u16, 256 - fy as u16);
            for ((m, &a), &b) in self.mix.iter_mut().zip(top).zip(bottom) {
                *m = u16::from(a) * gy + u16::from(b) * fy;
            }
            let px = self.mix.as_chunks::<4>().0;
            for (d, &(x0, fx)) in line.as_chunks_mut::<4>().0.iter_mut().zip(&self.xs) {
                let x0 = x0 as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let (l, r) = (px[x0], px[x1]);
                for c in 0..4 {
                    d[c] = ((u32::from(l[c]) * (256 - fx) + u32::from(r[c]) * fx + (1 << 15)) >> 16) as u8;
                }
            }
        }
        Ok(())
    }
}

/// Plus grande taille qui tient dans `max_w`×`max_h` en gardant les
/// proportions (jamais agrandie, jamais nulle).
pub fn fit_within(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= max_w && h <= max_h) {
        return (w, h);
    }
    let s = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
    (((f64::from(w) * s).round() as u32).max(1), ((f64::from(h) * s).round() as u32).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn i420_gris_et_couleurs_primaires() {
        // Y=235, U=V=128 : blanc ; Y=16 : noir.
        let (y, u, v) = (vec![235, 16, 235, 16], vec![128], vec![128]);
        let mut out = Vec::new();
        i420_to_rgba(I420 { width: 2, height: 2, y: &y, u: &u, v: &v }, &mut out).unwrap();
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);
        assert_eq!(&out[4..8], &[0, 0, 0, 255]);
    }

    /// Couleur RVB → (Y, U, V) selon la définition de la norme, sur 8 bits.
    fn yuv_of(rgb: [f64; 3], kr: f64, kb: f64, full: bool) -> [u8; 3] {
        let kg = 1.0 - kr - kb;
        let y = kr * rgb[0] + kg * rgb[1] + kb * rgb[2];
        let (u, v) = ((rgb[2] - y) / (2.0 * (1.0 - kb)), (rgb[0] - y) / (2.0 * (1.0 - kr)));
        let (ys, yo, cs) = if full { (255.0, 0.0, 255.0) } else { (219.0, 16.0, 224.0) };
        [(ys * y / 255.0 + yo).round() as u8, (cs * u / 255.0 + 128.0).round() as u8, (cs * v / 255.0 + 128.0).round() as u8]
    }

    fn one(color: Color, [y, u, v]: [u8; 3]) -> [u8; 3] {
        let mut out = vec![0u8; 16];
        let (py, pu, pv) = (vec![y; 4], vec![u], vec![v]);
        i420_to_rgba_into_color(I420 { width: 2, height: 2, y: &py, u: &pu, v: &pv }, 2, 2, &mut out, color).unwrap();
        [out[0], out[1], out[2]]
    }

    #[test]
    fn bt709_rouge_pur_et_couleurs_connues() {
        // Rouge pur en BT.709 à plage limitée : Y = 63, U = 102, V = 240.
        let red = yuv_of([255.0, 0.0, 0.0], 0.2126, 0.0722, false);
        assert_eq!(red, [63, 102, 240]);
        let got = one(Color { matrix: Matrix::Bt709, full_range: false }, red);
        assert!(got[0] >= 254 && got[1] <= 1 && got[2] <= 1, "{got:?}");
        // Le même triplet lu en BT.601 donne un rouge faux : la table compte.
        let wrong = one(Color::default(), red);
        assert!(wrong[1] > 5 || wrong[0] < 250, "{wrong:?}");
        // Aller-retour de couleurs variées, dans les deux matrices et les deux plages.
        for (matrix, kr, kb) in [(Matrix::Bt601, 0.299, 0.114), (Matrix::Bt709, 0.2126, 0.0722)] {
            for full_range in [false, true] {
                for c in [[30.0, 60.0, 200.0], [200.0, 30.0, 60.0], [60.0, 200.0, 30.0], [255.0, 255.0, 255.0], [0.0, 0.0, 0.0]] {
                    let got = one(Color { matrix, full_range }, yuv_of(c, kr, kb, full_range));
                    for k in 0..3 {
                        assert!((f64::from(got[k]) - c[k]).abs() <= 3.0, "{matrix:?} {full_range} {c:?} → {got:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn plage_pleine_et_noir_blanc() {
        let full = Color { matrix: Matrix::Bt709, full_range: true };
        assert_eq!(one(full, [0, 128, 128]), [0, 0, 0]);
        assert_eq!(one(full, [255, 128, 128]), [255, 255, 255]);
        // En plage limitée, le noir et le blanc sont à 16 et 235.
        assert_eq!(one(Color::default(), [16, 128, 128]), [0, 0, 0]);
        assert_eq!(one(Color::default(), [235, 128, 128]), [255, 255, 255]);
    }

    #[test]
    fn coefficients_du_shader_donnent_les_memes_pixels_que_le_processeur() {
        // Un maillage du cube (Y, U, V), dans les deux matrices et les deux plages.
        for matrix in [Matrix::Bt601, Matrix::Bt709] {
            for full_range in [false, true] {
                let color = Color { matrix, full_range };
                let k = ShaderCoeffs::of(color);
                for y in (0..=255).step_by(17) {
                    for u in (0..=255).step_by(17) {
                        for v in (0..=255).step_by(17) {
                            let want = one(color, [y, u, v]);
                            let got = k.apply([y, u, v]);
                            for c in 0..3 {
                                assert!(want[c].abs_diff(got[c]) <= 1, "{color:?} {:?} : processeur {want:?}, shader {got:?}", [y, u, v]);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn coefficients_601_inchanges() {
        let k = Coeffs::of(Color::default());
        assert_eq!((k.ky, k.off, k.rv, k.gu, k.gv, k.bu), (149, 1160, 102, 25, 52, 129));
    }

    #[test]
    fn couleurs_sans_etiquette() {
        assert_eq!(Color::untagged(719).matrix, Matrix::Bt601);
        assert_eq!(Color::untagged(720).matrix, Matrix::Bt709);
        assert_eq!(Color::untagged(1080), Color { matrix: Matrix::Bt709, full_range: false });
    }

    #[test]
    fn aller_retour_bgra_i420_rgba() {
        // Aplats (la chrominance 4:2:0 ne perd alors rien) de couleurs variées, taille impaire.
        let colors = [[30u8, 60, 200], [200, 30, 60], [60, 200, 30], [128, 128, 128]];
        for c in colors {
            let (w, h) = (5, 3);
            let bgra: Vec<u8> = (0..w * h).flat_map(|_| [c[2], c[1], c[0], 0]).collect();
            let (mut y, mut u, mut v, mut rgba) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            bgra_to_i420(w, h, &bgra, &mut y, &mut u, &mut v).unwrap();
            assert_eq!((y.len(), u.len(), v.len()), (15, 6, 6));
            i420_to_rgba(I420 { width: w, height: h, y: &y, u: &u, v: &v }, &mut rgba).unwrap();
            for px in rgba.as_chunks::<4>().0 {
                for k in 0..3 {
                    assert!((i32::from(px[k]) - i32::from(c[k])).abs() <= 3, "{c:?} → {px:?}");
                }
                assert_eq!(px[3], 255);
            }
        }
    }

    #[test]
    fn tailles_incoherentes_refusees() {
        let mut out = Vec::new();
        assert_eq!(bgra_to_rgba(2, 2, &[0; 15], &mut out), Err(BadSize));
        assert_eq!(i420_to_rgba(I420 { width: 2, height: 2, y: &[0; 4], u: &[0; 2], v: &[0; 1] }, &mut out), Err(BadSize));
        assert_eq!(Scaler::new().scale_rgba(&[0; 4], 1, 1, &mut out, 0, 1), Err(BadSize));
    }

    #[test]
    fn mise_a_l_echelle_bilineaire() {
        let mut s = Scaler::new();
        let mut out = Vec::new();
        // Un aplat reste un aplat.
        let src = [10u8, 20, 30, 255].repeat(7 * 5);
        s.scale_rgba(&src, 7, 5, &mut out, 3, 2).unwrap();
        assert!(out.as_chunks::<4>().0.iter().all(|p| p == &[10, 20, 30, 255]));
        // Un dégradé horizontal 0 → 255 réduit de moitié reste croissant, aux bonnes bornes.
        let src: Vec<u8> = (0..2).flat_map(|_| (0..4).flat_map(|x| [x * 85, 0, 0, 255])).collect();
        s.scale_rgba(&src, 4, 2, &mut out, 2, 1).unwrap();
        assert!(out[0] < out[4], "{out:?}");
        assert!((40..=45).contains(&out[0]) && (210..=215).contains(&out[4]), "{out:?}");
        // Agrandissement : les bords gardent les valeurs des bords.
        s.scale_rgba(&src, 4, 2, &mut out, 8, 4).unwrap();
        assert_eq!(out[0], 0);
        assert_eq!(out[7 * 4], 255);
    }

    /// La mise à l'échelle d'origine, en une passe : quatre pixels lus et
    /// pesés par pixel de sortie.
    fn bilinear(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        table(sw, dw, &mut xs);
        table(sh, dh, &mut ys);
        let mut out = Vec::with_capacity(dw * dh * 4);
        for &(y0, fy) in &ys {
            let y1 = (y0 as usize + 1).min(sh - 1);
            for &(x0, fx) in &xs {
                let x1 = (x0 as usize + 1).min(sw - 1);
                for c in 0..4 {
                    let at = |x: usize, y: usize| u32::from(src[(y * sw + x) * 4 + c]);
                    let t = at(x0 as usize, y0 as usize) * (256 - fx) + at(x1, y0 as usize) * fx;
                    let m = at(x0 as usize, y1) * (256 - fx) + at(x1, y1) * fx;
                    out.push(((t * (256 - fy) + m * fy + (1 << 15)) >> 16) as u8);
                }
            }
        }
        out
    }

    #[test]
    fn mise_a_l_echelle_identique_a_la_reference() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut s = Scaler::new();
        let mut out = Vec::new();
        // Moitié exacte, réductions quelconques, agrandissement, une seule ligne ou colonne.
        for (sw, sh, dw, dh) in [(64, 36, 32, 18), (2, 2, 1, 1), (64, 36, 48, 27), (65, 37, 21, 9), (33, 17, 64, 40), (1, 9, 3, 3), (9, 1, 4, 1), (128, 2, 64, 2)] {
            let src: Vec<u8> = (0..sw * sh * 4)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 24) as u8
                })
                .collect();
            s.scale_rgba(&src, sw, sh, &mut out, dw, dh).unwrap();
            assert_eq!(out, bilinear(&src, sw, sh, dw, dh), "{sw}x{sh} → {dw}x{dh}");
        }
        // Tout blanc : aucun débordement des lignes mêlées sur 16 bits.
        s.scale_rgba(&[255; 7 * 5 * 4], 7, 5, &mut out, 4, 3).unwrap();
        assert!(out.iter().all(|&b| b == 255));
    }

    /// I420 → RGBA par le calcul exact en nombres à virgule, pixel par pixel.
    fn exact(src: I420<'_>, w: usize, h: usize) -> Vec<f64> {
        let cw = src.width.div_ceil(2);
        let mut out = Vec::with_capacity(w * h * 3);
        for oy in 0..h {
            let sy = oy * src.height / h;
            for ox in 0..w {
                let sx = ox * src.width / w;
                let c = 1.164 * (f64::from(src.y[sy * src.width + sx]) - 16.0);
                let d = f64::from(src.u[(sy / 2) * cw + sx / 2]) - 128.0;
                let e = f64::from(src.v[(sy / 2) * cw + sx / 2]) - 128.0;
                out.extend([c + 1.596 * e, c - 0.391 * d - 0.813 * e, c + 2.018 * d].map(|x| x.clamp(0.0, 255.0)));
            }
        }
        out
    }

    #[test]
    fn i420_a_la_taille_affichee() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = |len: usize| -> Vec<u8> {
            (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 24) as u8
                })
                .collect()
        };
        let mut out = Vec::new();
        // Même taille (paire, impaire, plus large qu'un registre), réduite, agrandie.
        for (sw, sh, w, h) in [(64usize, 36usize, 64usize, 36usize), (67, 5, 67, 5), (1, 1, 1, 1), (3, 3, 3, 3), (64, 36, 43, 24), (67, 37, 20, 11), (16, 10, 40, 25), (130, 70, 1, 1)] {
            let (cw, ch) = (sw.div_ceil(2), sh.div_ceil(2));
            // Toute la plage, couleurs hors gamme comprises : le calcul sur 16 bits ne doit jamais déborder.
            let (y, u, v) = (noise(sw * sh), noise(cw * ch), noise(cw * ch));
            let src = I420 { width: sw, height: sh, y: &y, u: &u, v: &v };
            i420_to_rgba_sized(src, w, h, &mut out).unwrap();
            assert_eq!(out.len(), w * h * 4);
            for (i, (got, want)) in out.as_chunks::<4>().0.iter().zip(exact(src, w, h).as_chunks::<3>().0).enumerate() {
                assert_eq!(got[3], 255);
                for k in 0..3 {
                    // Virgule fixe ×64 : un niveau et demi d'écart au plus avec le calcul exact.
                    assert!((f64::from(got[k]) - want[k]).abs() <= 1.6, "{sw}x{sh} → {w}x{h}, pixel {i}, canal {k} : {} au lieu de {:.2}", got[k], want[k]);
                }
            }
        }
        // Extrêmes : rien ne déborde.
        for (yy, uu, vv) in [(255u8, 255u8, 255u8), (255, 0, 0), (0, 255, 255), (0, 0, 0), (255, 255, 0), (0, 0, 255)] {
            let (y, u, v) = (vec![yy; 40 * 2], vec![uu; 20], vec![vv; 20]);
            let src = I420 { width: 40, height: 2, y: &y, u: &u, v: &v };
            i420_to_rgba_sized(src, 40, 2, &mut out).unwrap();
            for (got, want) in out.as_chunks::<4>().0.iter().zip(exact(src, 40, 2).as_chunks::<3>().0) {
                for k in 0..3 {
                    assert!((f64::from(got[k]) - want[k]).abs() <= 1.6, "Y {yy} U {uu} V {vv} : {got:?} au lieu de {want:?}");
                }
            }
        }
        // Plans plus longs qu'annoncé : acceptés ; trop courts ou taille nulle : refusés.
        let (y, u, v) = (vec![100; 20], vec![128; 6], vec![128; 6]);
        assert!(i420_to_rgba_sized(I420 { width: 4, height: 4, y: &y, u: &u, v: &v }, 2, 2, &mut out).is_ok());
        assert_eq!(i420_to_rgba_sized(I420 { width: 4, height: 4, y: &y[..15], u: &u, v: &v }, 2, 2, &mut out), Err(BadSize));
        assert_eq!(i420_to_rgba_sized(I420 { width: 4, height: 4, y: &y, u: &u[..3], v: &v }, 2, 2, &mut out), Err(BadSize));
        assert_eq!(i420_to_rgba_sized(I420 { width: 4, height: 4, y: &y, u: &u, v: &v }, 0, 2, &mut out), Err(BadSize));
        assert_eq!(i420_to_rgba_sized(I420 { width: 0, height: 0, y: &[], u: &[], v: &[] }, 2, 2, &mut out), Err(BadSize));
    }

    #[test]
    fn bgra_a_la_taille_affichee() {
        // 3 × 2, chaque pixel porte son rang dans le bleu.
        let src: Vec<u8> = (0..6u8).flat_map(|i| [i, 100, 200, 7]).collect();
        let mut out = Vec::new();
        bgra_to_rgba_sized(3, 2, &src, 3, 2, &mut out).unwrap();
        assert_eq!(out, (0..6u8).flat_map(|i| [200, 100, i, 255]).collect::<Vec<_>>());
        // Plus proche voisin : colonnes 0 et 1, ligne 0 ; puis agrandi.
        bgra_to_rgba_sized(3, 2, &src, 2, 1, &mut out).unwrap();
        assert_eq!(out, [200, 100, 0, 255, 200, 100, 1, 255]);
        bgra_to_rgba_sized(3, 2, &src, 6, 2, &mut out).unwrap();
        assert_eq!(out.as_chunks::<4>().0.iter().map(|p| p[2]).collect::<Vec<_>>(), [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
        // Deux tailles de suite sur le même fil : la table des colonnes suit.
        bgra_to_rgba_sized(3, 2, &src, 1, 2, &mut out).unwrap();
        assert_eq!(out, [200, 100, 0, 255, 200, 100, 3, 255]);
        assert_eq!(bgra_to_rgba_sized(3, 2, &src[..23], 3, 2, &mut out), Err(BadSize));
        assert_eq!(bgra_to_rgba_sized(3, 2, &src, 3, 0, &mut out), Err(BadSize));
        // Image vide : rien, sans erreur (comme avant).
        assert_eq!(bgra_to_rgba(0, 0, &[], &mut out), Ok(()));
        assert!(out.is_empty());
        assert_eq!(i420_to_rgba(I420 { width: 0, height: 0, y: &[], u: &[], v: &[] }, &mut out), Ok(()));
        assert!(out.is_empty());
    }

    #[test]
    fn proportions() {
        assert_eq!(fit_within(1920, 1080, 640, 640), (640, 360));
        assert_eq!(fit_within(100, 50, 640, 640), (100, 50));
        assert_eq!(fit_within(10000, 1, 100, 100), (100, 1));
    }

    #[test]
    fn tampons_reutilises_sans_reallocation() {
        let (w, h) = (64, 48);
        let bgra = vec![50u8; w * h * 4];
        let (mut y, mut u, mut v, mut rgba, mut small) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut s = Scaler::new();
        let mut run = |y: &mut Vec<u8>, u: &mut Vec<u8>, v: &mut Vec<u8>, rgba: &mut Vec<u8>, small: &mut Vec<u8>| {
            bgra_to_i420(w, h, &bgra, y, u, v).unwrap();
            i420_to_rgba(I420 { width: w, height: h, y, u, v }, rgba).unwrap();
            s.scale_rgba(rgba, w, h, small, 32, 24).unwrap();
        };
        run(&mut y, &mut u, &mut v, &mut rgba, &mut small);
        let ptrs = [y.as_ptr(), u.as_ptr(), v.as_ptr(), rgba.as_ptr(), small.as_ptr()];
        for _ in 0..3 {
            run(&mut y, &mut u, &mut v, &mut rgba, &mut small);
        }
        assert_eq!(ptrs, [y.as_ptr(), u.as_ptr(), v.as_ptr(), rgba.as_ptr(), small.as_ptr()]);
    }

    /// Mesure indicative (affichée avec `--nocapture`) ; le seuil n'est vérifié
    /// qu'en mode optimisé, le mode de débogage étant 10 à 30 fois plus lent.
    #[test]
    fn bench_1080p() {
        let (w, h) = (1920, 1080);
        let bgra: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let (mut y, mut u, mut v, mut rgba, mut small) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut s = Scaler::new();
        let mut best = [f64::MAX; 4];
        for _ in 0..3 {
            let t = Instant::now();
            bgra_to_i420(w, h, &bgra, &mut y, &mut u, &mut v).unwrap();
            best[0] = best[0].min(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            i420_to_rgba(I420 { width: w, height: h, y: &y, u: &u, v: &v }, &mut rgba).unwrap();
            best[1] = best[1].min(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            bgra_to_rgba(w, h, &bgra, &mut rgba).unwrap();
            best[2] = best[2].min(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            s.scale_rgba(&rgba, w, h, &mut small, 640, 360).unwrap();
            best[3] = best[3].min(t.elapsed().as_secs_f64() * 1e3);
        }
        eprintln!(
            "1080p : BGRA→I420 {:.2} ms, I420→RGBA {:.2} ms, BGRA→RGBA {:.2} ms, RGBA 1080p→360p {:.2} ms",
            best[0], best[1], best[2], best[3]
        );
        if !cfg!(debug_assertions) {
            assert!(best[1] < 16.0, "I420→RGBA trop lent : {:.2} ms", best[1]);
        }
    }
}

#[cfg(test)]
mod direct_tests {
    use super::*;

    fn noise(len: usize) -> Vec<u8> {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect()
    }

    /// Référence : la boucle générale, bloc par bloc, sans chemin rapide.
    fn slow(width: usize, height: usize, src: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let y = src.as_chunks::<4>().0.iter().map(|p| ((66 * i32::from(p[2]) + 129 * i32::from(p[1]) + 25 * i32::from(p[0]) + 128) >> 8).wrapping_add(16) as u8).collect();
        let (mut u, mut v) = (vec![0; cw * ch], vec![0; cw * ch]);
        for cy in 0..ch {
            for cx in 0..cw {
                let (mut sb, mut sg, mut sr) = (0i32, 0i32, 0i32);
                for (row, col) in [(cy * 2, cx * 2), (cy * 2, (cx * 2 + 1).min(width - 1)), ((cy * 2 + 1).min(height - 1), cx * 2), ((cy * 2 + 1).min(height - 1), (cx * 2 + 1).min(width - 1))] {
                    let p = &src[(row * width + col) * 4..];
                    sb += i32::from(p[0]);
                    sg += i32::from(p[1]);
                    sr += i32::from(p[2]);
                }
                u[cy * cw + cx] = clamp8(((-38 * sr - 74 * sg + 112 * sb + 512) >> 10) + 128);
                v[cy * cw + cx] = clamp8(((112 * sr - 94 * sg - 18 * sb + 512) >> 10) + 128);
            }
        }
        (y, u, v)
    }

    #[test]
    fn even_fast_path_matches() {
        for (w, h) in [(64usize, 36usize), (2, 2), (130, 6), (7, 5), (8, 3)] {
            let src = noise(w * h * 4);
            let (mut y, mut u, mut v) = (Vec::new(), Vec::new(), Vec::new());
            bgra_to_i420(w, h, &src, &mut y, &mut u, &mut v).unwrap();
            assert_eq!((y, u, v), slow(w, h, &src), "{w}x{h}");
        }
    }

    #[test]
    fn nv12_written_directly_matches_the_planes() {
        // Source paire, puis impaire (dernière colonne et dernière ligne rognées).
        for (w, h) in [(64usize, 36usize), (65, 37), (2, 2)] {
            let (ew, eh) = (w & !1, h & !1);
            let src = noise(w * h * 4);
            let (y, u, v) = slow(w, h, &src);
            let mut dst = vec![0u8; ew * eh * 3 / 2];
            bgra_to_nv12(w, &src, ew, eh, &mut dst).unwrap();
            let cw = w.div_ceil(2);
            for r in 0..eh {
                assert_eq!(dst[r * ew..(r + 1) * ew], y[r * w..r * w + ew], "luminance, ligne {r} ({w}x{h})");
            }
            for r in 0..eh / 2 {
                for c in 0..ew / 2 {
                    assert_eq!([dst[ew * eh + r * ew + 2 * c], dst[ew * eh + r * ew + 2 * c + 1]], [u[r * cw + c], v[r * cw + c]], "chrominance {c},{r} ({w}x{h})");
                }
            }
        }
        // Tampon de la mauvaise taille, côtés impairs ou plus grands que la source : refusés.
        let src = noise(8 * 8 * 4);
        assert!(bgra_to_nv12(8, &src, 8, 8, &mut [0; 10]).is_err());
        assert!(bgra_to_nv12(8, &src, 7, 8, &mut [0; 84]).is_err());
        assert!(bgra_to_nv12(8, &src, 10, 8, &mut [0; 120]).is_err());
        assert!(bgra_to_nv12(8, &src, 8, 10, &mut [0; 120]).is_err());
    }

    #[test]
    fn nv12_to_rgba_matches_the_i420_path() {
        // Mêmes plans, entrelacés ou non : le même RGBA, à la taille de la source puis réduit.
        for (sw, sh, dw, dh) in [(16usize, 8usize, 16usize, 8usize), (16, 8, 10, 6), (15, 9, 15, 9), (15, 9, 8, 4), (64, 36, 20, 12)] {
            let (cw, ch) = (sw.div_ceil(2), sh.div_ceil(2));
            let y: Vec<u8> = (0..sw * sh).map(|i| (i * 7 % 220) as u8 + 16).collect();
            let u: Vec<u8> = (0..cw * ch).map(|i| (i * 13 % 200) as u8 + 20).collect();
            let v: Vec<u8> = (0..cw * ch).map(|i| (i * 29 % 200) as u8 + 20).collect();
            let uv: Vec<u8> = u.iter().zip(&v).flat_map(|(a, b)| [*a, *b]).collect();
            let (mut a, mut b) = (vec![0u8; dw * dh * 4], vec![0u8; dw * dh * 4]);
            i420_to_rgba_into(I420 { width: sw, height: sh, y: &y, u: &u, v: &v }, dw, dh, &mut a).unwrap();
            nv12_to_rgba_into(Nv12 { width: sw, height: sh, y: &y, uv: &uv }, dw, dh, &mut b).unwrap();
            assert_eq!(a, b, "{sw}x{sh} vers {dw}x{dh}");
        }
        // Plans trop courts, taille nulle : refusés.
        let mut out = vec![0u8; 16];
        assert!(nv12_to_rgba_into(Nv12 { width: 2, height: 2, y: &[0; 3], uv: &[0; 2] }, 2, 2, &mut out).is_err());
        assert!(nv12_to_rgba_into(Nv12 { width: 2, height: 2, y: &[0; 4], uv: &[0; 2] }, 0, 2, &mut out).is_err());
    }

    #[test]
    fn nv12_frames_convert_like_i420_ones() {
        let (w, h) = (6usize, 4usize);
        let y: Vec<u8> = (0..w * h).map(|i| (i * 9) as u8 + 30).collect();
        let (u, v): (Vec<u8>, Vec<u8>) = (vec![90, 100, 110, 120, 130, 140], vec![200, 190, 180, 170, 160, 150]);
        let uv: Vec<u8> = u.iter().zip(&v).flat_map(|(a, b)| [*a, *b]).collect();
        let a = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: y.clone(), u: u.clone(), v: v.clone() } };
        let b = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Nv12 { y, uv: uv.clone() } };
        assert!(b.is_consistent());
        let (mut ra, mut rb) = (Vec::new(), Vec::new());
        frame_to_rgba(&a, &mut ra).unwrap();
        frame_to_rgba(&b, &mut rb).unwrap();
        assert_eq!(ra, rb);
        let (mut sa, mut sb) = (vec![0u8; w * h * 4], vec![0u8; w * h * 4]);
        frame_to_rgba_into(&a, &mut sa).unwrap();
        frame_to_rgba_into(&b, &mut sb).unwrap();
        assert_eq!(sa, sb);
        // Séparation du plan entrelacé.
        let (mut pu, mut pv) = (Vec::new(), Vec::new());
        nv12_planes(w, h, &uv, &mut pu, &mut pv).unwrap();
        assert_eq!((pu, pv), (u, v));
        assert!(nv12_planes(w, h, &uv[..5], &mut Vec::new(), &mut Vec::new()).is_err());
    }

    /// Moyenne 2 × 2 de référence, bord impair replié sur lui-même.
    fn ref_half(src: &[u8], w: usize, h: usize) -> Vec<u8> {
        let (hw, hh) = half_size(w, h);
        let mut out = Vec::new();
        for oy in 0..hh {
            for ox in 0..hw {
                let (x0, x1, y0, y1) = (2 * ox, (2 * ox + 1).min(w - 1), 2 * oy, (2 * oy + 1).min(h - 1));
                let s = u32::from(src[y0 * w + x0]) + u32::from(src[y0 * w + x1]) + u32::from(src[y1 * w + x0]) + u32::from(src[y1 * w + x1]);
                out.push(((s + 2) >> 2) as u8);
            }
        }
        out
    }

    fn bruit(n: usize, seed: u32) -> Vec<u8> {
        (0..n as u32).map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed.wrapping_mul(40_503)) >> 11) as u8).collect()
    }

    #[test]
    fn moyenne_2x2_egale_la_reference_cotes_impairs_compris() {
        for (w, h) in [(8usize, 6usize), (7, 5), (9, 4), (2, 2), (3, 3), (1, 7), (10, 1)] {
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let (y, u, v) = (bruit(w * h, 1), bruit(cw * ch, 2), bruit(cw * ch, 3));
            let (hw, hh) = half_size(w, h);
            // Référence : plans moyennés un à un, puis conversion à la taille réduite.
            let (ry, ru, rv) = (ref_half(&y, w, h), ref_half(&u, cw, ch), ref_half(&v, cw, ch));
            let mut want = vec![0u8; hw * hh * 4];
            i420_to_rgba_into(I420 { width: hw, height: hh, y: &ry, u: &ru, v: &rv }, hw, hh, &mut want).unwrap();
            let mut work = Halved::default();
            let mut got = vec![0u8; hw * hh * 4];
            let f = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: y.clone(), u: u.clone(), v: v.clone() } };
            frame_to_rgba_halved_into(&f, 1, &mut work, &mut got).unwrap();
            assert_eq!(got, want, "I420 {w}x{h}");
            // Même image en NV12 : même résultat.
            let uv: Vec<u8> = u.iter().zip(&v).flat_map(|(a, b)| [*a, *b]).collect();
            let g = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Nv12 { y: y.clone(), uv } };
            let mut got2 = vec![0u8; hw * hh * 4];
            frame_to_rgba_halved_into(&g, 1, &mut work, &mut got2).unwrap();
            assert_eq!(got2, want, "NV12 {w}x{h}");
            // BGRA : moyenne de chaque canal, rouge et bleu échangés, alpha plein.
            let bgra = bruit(w * h * 4, 4);
            let chan = |c: usize| ref_half(&bgra.iter().skip(c).step_by(4).copied().collect::<Vec<_>>(), w, h);
            let (b, g1, r) = (chan(0), chan(1), chan(2));
            let k = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Bgra(bgra) };
            let mut got3 = vec![0u8; hw * hh * 4];
            frame_to_rgba_halved_into(&k, 1, &mut work, &mut got3).unwrap();
            for i in 0..hw * hh {
                assert_eq!(got3[i * 4..i * 4 + 4], [r[i], g1[i], b[i], 255], "BGRA {w}x{h} pixel {i}");
            }
        }
    }

    #[test]
    fn moyenne_2x2_garde_une_trace_des_lignes_d_un_point() {
        // Lignes d'un point, une sur deux claire : le plus proche voisin ne voit
        // que les lignes claires, la moyenne donne un gris.
        let (w, h) = (8usize, 8usize);
        let y: Vec<u8> = (0..h).flat_map(|r| vec![if r % 2 == 0 { 235 } else { 16 }; w]).collect();
        let (u, v) = (vec![128; 16], vec![128; 16]);
        let f = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: y.clone(), u: u.clone(), v: v.clone() } };
        let (mut half, mut near) = (vec![0u8; 16 * 4], vec![0u8; 16 * 4]);
        frame_to_rgba_halved_into(&f, 1, &mut Halved::default(), &mut half).unwrap();
        i420_to_rgba_into(I420 { width: w, height: h, y: &y, u: &u, v: &v }, 4, 4, &mut near).unwrap();
        assert!(near.chunks(4).all(|p| p[0] >= 250), "plus proche voisin : les lignes sombres disparaissent");
        assert!(half.chunks(4).all(|p| (100..160).contains(&p[0])), "moyenne : un gris, la trace des deux lignes");
    }

    #[test]
    fn seuil_de_la_moyenne_2x2() {
        assert!(halves(3840, 2160, 1920, 1080), "4K en 1080p : exactement la moitié");
        assert!(halves(1920, 1080, 640, 360));
        assert!(!halves(1920, 1080, 1835, 1032), "1080p en plein écran : la carte réduit");
        assert!(!halves(1920, 1080, 961, 540), "juste au-dessus de la moitié");
        assert!(!halves(1, 1, 1, 1));
    }

    #[test]
    fn moyennes_enchainees_et_nombre_de_passes() {
        assert_eq!(halvings(1920, 1080, 1835, 1032), 0);
        assert_eq!(halvings(1920, 1080, 960, 540), 1);
        assert_eq!(halvings(1920, 1080, 480, 270), 2);
        assert_eq!(halvings(3840, 2160, 480, 270), 3);
        assert_eq!(halvings(64, 36, 12, 7), 2);
        assert_eq!(halved_size(64, 36, 2), (16, 9));
        assert_eq!(halved_size(7, 5, 2), (2, 2));
        // Deux passes = deux moyennes de référence l'une après l'autre (côtés impairs compris).
        for (w, h) in [(16usize, 12usize), (13, 9), (7, 5)] {
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let (y, u, v) = (bruit(w * h, 5), bruit(cw * ch, 6), bruit(cw * ch, 7));
            let (hw, hh) = half_size(w, h);
            let (qw, qh) = half_size(hw, hh);
            let (hcw, hch) = half_size(cw, ch);
            let (ry, ru, rv) = (ref_half(&ref_half(&y, w, h), hw, hh), ref_half(&ref_half(&u, cw, ch), hcw, hch), ref_half(&ref_half(&v, cw, ch), hcw, hch));
            let mut want = vec![0u8; qw * qh * 4];
            i420_to_rgba_into(I420 { width: qw, height: qh, y: &ry, u: &ru, v: &rv }, qw, qh, &mut want).unwrap();
            let mut work = Halved::default();
            let mut got = vec![0u8; qw * qh * 4];
            let f = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: y.clone(), u: u.clone(), v: v.clone() } };
            frame_to_rgba_halved_into(&f, 2, &mut work, &mut got).unwrap();
            assert_eq!(got, want, "I420 {w}x{h}");
            let uv: Vec<u8> = u.iter().zip(&v).flat_map(|(a, b)| [*a, *b]).collect();
            let g = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Nv12 { y, uv } };
            got.fill(0);
            frame_to_rgba_halved_into(&g, 2, &mut work, &mut got).unwrap();
            assert_eq!(got, want, "NV12 {w}x{h}");
            // BGRA : chaque canal moyenné deux fois, rouge et bleu échangés.
            let bgra = bruit(w * h * 4, 8);
            let chan = |c: usize| {
                let p = ref_half(&bgra.iter().skip(c).step_by(4).copied().collect::<Vec<_>>(), w, h);
                ref_half(&p, hw, hh)
            };
            let (b, g1, r) = (chan(0), chan(1), chan(2));
            let k = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Bgra(bgra) };
            frame_to_rgba_halved_into(&k, 2, &mut work, &mut got).unwrap();
            for i in 0..qw * qh {
                assert_eq!(got[i * 4..i * 4 + 4], [r[i], g1[i], b[i], 255], "BGRA {w}x{h} pixel {i}");
            }
        }
        // Une taille de sortie pour une seule passe est refusée quand on en demande deux.
        let f = Frame { width: 8, height: 8, pts_us: 0, data: FrameData::I420 { y: vec![0; 64], u: vec![0; 16], v: vec![0; 16] } };
        assert!(frame_to_rgba_halved_into(&f, 2, &mut Halved::default(), &mut [0u8; 64]).is_err());
        assert!(frame_to_rgba_halved_into(&f, 0, &mut Halved::default(), &mut [0u8; 256]).is_err());
    }

    /// Banc du lecteur (à lancer à la main : `cargo test --release --lib
    /// banc_conversion_du_lecteur -- --ignored --nocapture`) : une image 1080p
    /// dans un cadre de 1835 × 1032 (conversion à la taille de la source), puis une
    /// image 4K dans un cadre de 1920 × 1080 (moyenne 2 × 2 puis conversion),
    /// tampons réutilisés comme en régime. Temps d'horloge, au plus proche : sur
    /// un PC chargé, répéter et prendre le minimum.
    #[test]
    #[ignore = "banc à lancer en --release, à la main"]
    fn banc_conversion_du_lecteur() {
        for (sw, sh, bw, bh) in [(1920usize, 1080usize, 1835u32, 1032u32), (3840, 2160, 1920, 1080)] {
            let (cw, ch) = (sw / 2, sh / 2);
            let f = Frame { width: sw as u32, height: sh as u32, pts_us: 0, data: FrameData::I420 { y: bruit(sw * sh, 1), u: bruit(cw * ch, 2), v: bruit(cw * ch, 3) } };
            let (w, h) = fit_within(f.width, f.height, bw, bh);
            let n = halvings(f.width, f.height, w, h);
            let (ow, oh) = if n > 0 { halved_size(sw, sh, n) } else { (sw, sh) };
            let mut out = vec![0u8; ow * oh * 4];
            let mut work = Halved::default();
            let mut run = || {
                if n > 0 {
                    frame_to_rgba_halved_into(&f, n, &mut work, &mut out).unwrap();
                } else {
                    frame_to_rgba_into(&f, &mut out).unwrap();
                }
            };
            run();
            let best = (0..20)
                .map(|_| {
                    let t = std::time::Instant::now();
                    for _ in 0..5 {
                        run();
                    }
                    t.elapsed() / 5
                })
                .min()
                .unwrap_or_default();
            println!("{sw}x{sh} dans {bw}x{bh} : {n} moyenne(s), texture {ow}x{oh}, {best:?} par image");
        }
    }

    #[test]
    fn tailles_refusees_par_la_moyenne_2x2() {
        let f = Frame { width: 4, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 16], u: vec![0; 4], v: vec![0; 4] } };
        assert!(frame_to_rgba_halved_into(&f, 1, &mut Halved::default(), &mut [0u8; 12]).is_err());
        let bad = Frame { width: 4, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 15], u: vec![0; 4], v: vec![0; 4] } };
        assert!(frame_to_rgba_halved_into(&bad, 1, &mut Halved::default(), &mut [0u8; 16]).is_err());
    }
}
