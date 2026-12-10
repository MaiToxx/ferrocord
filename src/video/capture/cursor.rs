//! Le pointeur de la souris, dessiné dans les images capturées.
//!
//! Windows Graphics Capture sait dessiner le pointeur, mais l'omet des jeux qui
//! présentent en flip indépendant ou par un plan de pointeur matériel : les
//! spectateurs ne voient alors aucun pointeur. Quand l'option « montrer le
//! pointeur » est active, la capture coupe donc celui de Windows et compose ici
//! le pointeur système dans chaque image : il apparaît là où Windows le montre
//! et disparaît quand un jeu le cache.
//!
//! Adapté de RustCord (crates/voice/src/screen/cursor_windows.rs), Copyright (c) 2026 Serein contributors, Copyright (c) 2026 VRonGitHub (RustCord), MIT.
#![allow(unsafe_code)]

use super::pixels::scale_bgra;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
        Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetMonitorInfoW, GetObjectW, SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HMONITOR, MONITORINFO,
        },
    },
    UI::{
        HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{DrawIconEx, GetAncestor, GetCursorInfo, GetIconInfo, IsIconic, WindowFromPoint, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, GA_ROOTOWNER, HCURSOR, HICON, ICONINFO},
    },
};

/// Plus grand que tout pointeur système (le plus grand cran d'accessibilité fait 256 pixels à 100 %).
const MAX_SHAPE_SIZE: u32 = 512;

/// Ce que la capture vise : le pointeur est placé par rapport à lui. Les
/// poignées sont gardées en entiers (elles ne sont rendues qu'à Windows, qui
/// les vérifie), ce qui rend le pointeur transmissible au fil de capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Display(usize),
    Window(usize),
}

/// Rectangle de l'écran : gauche, haut, droite, bas.
type Bounds = (i32, i32, i32, i32);

/// Pointeur système composé dans les images d'une capture.
pub(super) struct Pointer {
    target: Target,
    cache: ShapeCache,
    /// Forme remise à la taille des images réduites.
    fitted: Option<Fitted>,
    /// Tampon de travail du mélange dans une image NV12, gardé d'une image à l'autre.
    scratch: Vec<u8>,
}

/// Forme remise à l'échelle, avec ce qui la détermine.
struct Fitted {
    cursor: usize,
    width: u32,
    src_w: u32,
    shape: Shape,
}

/// Forme du pointeur, lue une seule fois par poignée (`HCURSOR`).
#[derive(Default)]
struct ShapeCache {
    /// Poignée lue en dernier, avec sa forme (`None` : illisible, non réessayée à chaque image).
    last: Option<(usize, Option<Shape>)>,
    /// Nombre de rastérisations faites (pour les essais).
    reads: u32,
}

impl ShapeCache {
    /// Forme de `cursor`, rastérisée par `read` seulement si la poignée a changé.
    fn get(&mut self, cursor: usize, read: impl FnOnce(usize) -> Option<Shape>) -> Option<&Shape> {
        if self.last.as_ref().is_none_or(|(c, _)| *c != cursor) {
            self.reads += 1;
            self.last = Some((cursor, read(cursor)));
        }
        self.last.as_ref().and_then(|(_, s)| s.as_ref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Shape {
    hotspot: (i32, i32),
    width: usize,
    height: usize,
    /// BGRA prémultiplié.
    pixels: Vec<u8>,
    /// Pixels qui inversent ce qu'ils couvrent (le curseur de texte, lisible sur tout fond).
    invert: Vec<bool>,
}

impl Pointer {
    pub(super) fn new(target: Target) -> Self {
        Self { target, cache: ShapeCache::default(), fitted: None, scratch: Vec::new() }
    }

    /// Dessine le pointeur dans une image BGRA `width` × `height` de la cible
    /// (réduite depuis `src_w` × `src_h`), s'il se trouve au-dessus d'elle.
    pub(super) fn draw(&mut self, frame: &mut [u8], (width, height): (u32, u32), (src_w, _src_h): (u32, u32)) {
        self.with_placed((width, height), src_w, |shape, origin| shape.blend(frame, (width as usize, height as usize), origin));
    }

    /// Comme [`Pointer::draw`], dans une image NV12 (plans `y` et `uv`, côtés pairs) :
    /// le partage converti par la carte graphique n'a plus de BGRA à portée.
    pub(super) fn draw_nv12(&mut self, y: &mut [u8], uv: &mut [u8], (width, height): (u32, u32), (src_w, _src_h): (u32, u32)) {
        let mut scratch = std::mem::take(&mut self.scratch);
        self.with_placed((width, height), src_w, |shape, origin| shape.blend_nv12(y, uv, (width as usize, height as usize), origin, &mut scratch));
        self.scratch = scratch;
    }

    /// Appelle `draw` avec la forme du pointeur et la place de son coin haut gauche, s'il est au-dessus de la cible.
    fn with_placed(&mut self, size: (u32, u32), src_w: u32, draw: impl FnOnce(&Shape, (i64, i64))) {
        // Positions du pointeur, de l'écran et de la fenêtre toutes en pixels physiques, comme la capture.
        // SAFETY: ne change que le mode de ce fil, rétabli plus bas.
        let previous = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if let Some((shape, origin)) = self.placed(size, src_w) {
            draw(shape, origin);
        }
        if !previous.is_invalid() {
            // SAFETY: comme ci-dessus.
            unsafe { SetThreadDpiAwarenessContext(previous) };
        }
    }

    fn placed(&mut self, (width, height): (u32, u32), src_w: u32) -> Option<(&Shape, (i64, i64))> {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        // SAFETY: `info` est un CURSORINFO de la bonne taille.
        if unsafe { GetCursorInfo(&mut info) }.is_err() {
            return None;
        }
        let (point, handle) = shown(&info)?;
        let bounds = self.bounds(point)?;
        let origin = place((point.x, point.y), bounds, (width, height))?;
        let Some(native) = self.cache.get(handle, |c| Shape::read(HCURSOR(std::ptr::with_exposed_provenance_mut(c)))) else {
            self.fitted = None;
            return None;
        };
        let shape = if width == src_w || src_w == 0 {
            native
        } else {
            // Forme à l'échelle de l'image réduite, refaite seulement quand la poignée ou l'une des tailles change.
            if self.fitted.as_ref().is_none_or(|f| (f.cursor, f.width, f.src_w) != (handle, width, src_w)) {
                self.fitted = native.resized(width, src_w).map(|shape| Fitted { cursor: handle, width, src_w, shape });
            }
            &self.fitted.as_ref()?.shape
        };
        Some((shape, (origin.0 - i64::from(shape.hotspot.0), origin.1 - i64::from(shape.hotspot.1))))
    }

    /// Rectangle de la cible à l'écran, ou `None` quand le pointeur n'est pas au-dessus d'elle.
    fn bounds(&self, point: POINT) -> Option<Bounds> {
        match self.target {
            Target::Display(monitor) => {
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                // SAFETY: `info` est un MONITORINFO de la bonne taille ; une poignée périmée échoue seulement.
                unsafe { GetMonitorInfoW(HMONITOR(std::ptr::with_exposed_provenance_mut(monitor)), &mut info) }.as_bool().then_some(rect(info.rcMonitor))
            }
            Target::Window(window) => {
                let window = HWND(std::ptr::with_exposed_provenance_mut(window));
                // SAFETY: une poignée périmée ou étrangère fait seulement échouer ces appels ou rend nul.
                unsafe {
                    if IsIconic(window).as_bool() {
                        return None;
                    }
                    // Une autre fenêtre par-dessus cache le pointeur comme elle cache la fenêtre ;
                    // les fenêtres filles de la cible (menus, bulles) ne le cachent pas.
                    if GetAncestor(WindowFromPoint(point), GA_ROOTOWNER) != GetAncestor(window, GA_ROOTOWNER) {
                        return None;
                    }
                    // La zone que Windows Graphics Capture enregistre : la fenêtre sans son ombre.
                    let mut bounds = RECT::default();
                    DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut bounds).cast(), size_of::<RECT>() as u32).ok()?;
                    Some(rect(bounds))
                }
            }
        }
    }
}

/// Position et poignée du pointeur quand Windows le montre : `None` si le jeu
/// ou le système le cache (`CURSOR_SHOWING` absent, `CURSOR_SUPPRESSED` compris)
/// ou si la poignée est nulle.
fn shown(info: &CURSORINFO) -> Option<(POINT, usize)> {
    (info.flags.0 & CURSOR_SHOWING.0 != 0 && !info.hCursor.is_invalid()).then(|| (info.ptScreenPos, info.hCursor.0.expose_provenance()))
}

fn rect(r: RECT) -> Bounds {
    (r.left, r.top, r.right, r.bottom)
}

/// Point d'accroche du pointeur dans l'image `size`, pour un pointeur à
/// `point` sur l'écran et une cible qui occupe `bounds`. `None` quand le
/// pointeur n'est pas au-dessus de la cible. Proportionnel : l'image peut
/// avoir été réduite, ou être en retard d'un redimensionnement.
fn place(point: (i32, i32), (left, top, right, bottom): Bounds, (width, height): (u32, u32)) -> Option<(i64, i64)> {
    let (bw, bh) = (i64::from(right) - i64::from(left), i64::from(bottom) - i64::from(top));
    if bw <= 0 || bh <= 0 || !(left..right).contains(&point.0) || !(top..bottom).contains(&point.1) {
        return None;
    }
    Some((i64::from(point.0 - left) * i64::from(width) / bw, i64::from(point.1 - top) * i64::from(height) / bh))
}

fn scaled_hotspot(shape: &Shape, to: u32, from: u32) -> (i32, i32) {
    let s = |v: i32| (i64::from(v) * i64::from(to) / i64::from(from.max(1))) as i32;
    (s(shape.hotspot.0), s(shape.hotspot.1))
}

impl Shape {
    /// Rend `cursor` sur noir puis sur blanc : la différence donne la
    /// couverture de chaque pixel, ce qui vaut pour les pointeurs en couleur,
    /// à canal alpha ou monochromes.
    fn read(cursor: HCURSOR) -> Option<Self> {
        let icon = HICON(cursor.0);
        let mut info = ICONINFO::default();
        // SAFETY: `info` reçoit deux bitmaps que cette fonction possède et supprime plus bas.
        unsafe { GetIconInfo(icon, &mut info) }.ok()?;
        let size = |bitmap| {
            let mut header = BITMAP::default();
            // SAFETY: écrit au plus `size_of::<BITMAP>()` octets dans `header`.
            let written = unsafe { GetObjectW(bitmap, size_of::<BITMAP>() as i32, Some((&raw mut header).cast())) };
            (written > 0).then_some((header.bmWidth, header.bmHeight))
        };
        let dimensions = if info.hbmColor.is_invalid() {
            // Un pointeur monochrome empile son masque ET au-dessus de son masque XOR.
            size(info.hbmMask.into()).map(|(width, height)| (width, height / 2))
        } else {
            size(info.hbmColor.into())
        };
        // SAFETY: GetIconInfo a cédé les deux bitmaps ; supprimer un bitmap nul ne fait rien.
        unsafe {
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
        }
        let (width, height) = dimensions?;
        let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
        if width == 0 || height == 0 || width > MAX_SHAPE_SIZE || height > MAX_SHAPE_SIZE {
            return None;
        }
        let on_black = render(icon, width, height, 0x00)?;
        let on_white = render(icon, width, height, 0xFF)?;
        let count = width as usize * height as usize;
        let mut pixels = Vec::with_capacity(count * 4);
        let mut invert = Vec::with_capacity(count);
        for (black, white) in on_black.as_chunks::<4>().0.iter().zip(on_white.as_chunks::<4>().0) {
            // Un pixel couvert est pareil sur les deux fonds ; un pixel non couvert montre le fond.
            let shown = (0..3).map(|i| i32::from(white[i]) - i32::from(black[i])).max().unwrap_or(0);
            if shown < 0 {
                // Noir sur blanc et blanc sur noir : le pixel inverse son fond.
                pixels.extend_from_slice(&[0; 4]);
                invert.push(true);
                continue;
            }
            let alpha = (255 - shown.min(255)) as u8;
            pixels.extend_from_slice(&[black[0].min(alpha), black[1].min(alpha), black[2].min(alpha), alpha]);
            invert.push(false);
        }
        Some(Self { hotspot: (info.xHotspot as i32, info.yHotspot as i32), width: width as usize, height: height as usize, pixels, invert })
    }

    /// La forme remise à l'échelle `to / from` (largeur de l'image réduite sur
    /// celle de la source), par moyenne de blocs sur les pixels prémultipliés.
    /// `None` si la forme disparaîtrait.
    fn resized(&self, to: u32, from: u32) -> Option<Shape> {
        if from == 0 || to == 0 || self.width == 0 || self.height == 0 {
            return None;
        }
        let dim = |n: usize| ((n as u64 * u64::from(to)).div_ceil(u64::from(from)).max(1)) as u32;
        let (dw, dh) = (dim(self.width), dim(self.height));
        let mut pixels = Vec::new();
        if !scale_bgra(&self.pixels, self.width as u32, self.height as u32, 4 * self.width, dw, dh, &mut pixels) {
            return None;
        }
        // Au plus proche voisin pour le masque d'inversion (une moyenne n'aurait pas de sens).
        let invert = (0..dh as usize).flat_map(|y| (0..dw as usize).map(move |x| (x, y))).map(|(x, y)| self.invert[(y * self.height / dh as usize).min(self.height - 1) * self.width + (x * self.width / dw as usize).min(self.width - 1)]).collect();
        Some(Shape { hotspot: scaled_hotspot(self, to, from), width: dw as usize, height: dh as usize, pixels, invert })
    }

    /// Mélange le pointeur dans `frame`, son coin haut gauche en `origin`, découpé aux bords.
    fn blend(&self, frame: &mut [u8], (width, height): (usize, usize), origin: (i64, i64)) {
        if frame.len() < width * height * 4 {
            return;
        }
        for row in 0..self.height {
            let Ok(y) = usize::try_from(origin.1 + row as i64) else { continue };
            if y >= height {
                break;
            }
            for column in 0..self.width {
                let Ok(x) = usize::try_from(origin.0 + column as i64) else { continue };
                if x >= width {
                    break;
                }
                let source = row * self.width + column;
                let target = &mut frame[(y * width + x) * 4..][..3];
                if self.invert[source] {
                    for channel in target {
                        *channel = 255 - *channel;
                    }
                    continue;
                }
                let pixel = &self.pixels[source * 4..][..4];
                let behind = 255 - u16::from(pixel[3]);
                if behind == 255 {
                    continue;
                }
                for (channel, &colour) in target.iter_mut().zip(pixel) {
                    *channel = (u16::from(colour) + (u16::from(*channel) * behind + 127) / 255) as u8;
                }
            }
        }
    }

    /// Mélange le pointeur dans une image NV12 `width` × `height` (côtés pairs),
    /// son coin haut gauche en `origin`. Le rectangle touché (aligné sur les
    /// blocs de chroma 2 × 2) est repassé en BGRA, mélangé comme [`Shape::blend`],
    /// reconverti, et seuls les échantillons dont un pixel a changé sont
    /// réécrits : le reste de l'image n'est pas retouché d'un bit.
    fn blend_nv12(&self, y: &mut [u8], uv: &mut [u8], (width, height): (usize, usize), origin: (i64, i64), scratch: &mut Vec<u8>) {
        use crate::video::convert::{bgra_to_nv12, nv12_to_rgba_into, Nv12};
        if width % 2 != 0 || height % 2 != 0 || y.len() != width * height || uv.len() != width * height / 2 {
            return;
        }
        let clip = |start: i64, len: usize, max: usize| (start.max(0).min(max as i64) as usize, (start + len as i64).max(0).min(max as i64) as usize);
        let ((x0, x1), (y0, y1)) = (clip(origin.0, self.width, width), clip(origin.1, self.height, height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Aligné sur les blocs de chroma (`width` et `height` sont pairs : reste dans l'image).
        let (x0, x1, y0, y1) = (x0 & !1, (x1 + 1) & !1, y0 & !1, (y1 + 1) & !1);
        let (pw, ph) = (x1 - x0, y1 - y0);
        // Le tampon porte : le rectangle en BGRA, sa copie d'avant, puis le rectangle reconverti en NV12.
        scratch.clear();
        scratch.resize(pw * ph * 8 + pw * ph * 3 / 2, 0);
        let (bgra, rest) = scratch.split_at_mut(pw * ph * 4);
        let (before, nv12) = rest.split_at_mut(pw * ph * 4);
        let (py, puv) = nv12.split_at_mut(pw * ph);
        // Rectangle de l'image en entrée : luminance et chromas dans les plans temporaires `py` et `puv`.
        for row in 0..ph {
            py[row * pw..][..pw].copy_from_slice(&y[(y0 + row) * width + x0..][..pw]);
        }
        for row in 0..ph / 2 {
            puv[row * pw..][..pw].copy_from_slice(&uv[(y0 / 2 + row) * width + x0..][..pw]);
        }
        if nv12_to_rgba_into(Nv12 { width: pw, height: ph, y: py, uv: puv }, pw, ph, bgra).is_err() {
            return;
        }
        for p in bgra.as_chunks_mut::<4>().0.iter_mut() {
            p.swap(0, 2);
        }
        before.copy_from_slice(bgra);
        self.blend(bgra, (pw, ph), (origin.0 - x0 as i64, origin.1 - y0 as i64));
        if bgra_to_nv12(pw, bgra, pw, ph, nv12).is_err() {
            return;
        }
        let (py, puv) = nv12.split_at(pw * ph);
        let changed = |px: usize, row: usize| bgra[(row * pw + px) * 4..][..3] != before[(row * pw + px) * 4..][..3];
        for row in 0..ph {
            for px in 0..pw {
                if changed(px, row) {
                    y[(y0 + row) * width + x0 + px] = py[row * pw + px];
                }
            }
        }
        for row in 0..ph / 2 {
            for block in 0..pw / 2 {
                if [(0, 0), (1, 0), (0, 1), (1, 1)].iter().any(|(dx, dy)| changed(2 * block + dx, 2 * row + dy)) {
                    uv[(y0 / 2 + row) * width + x0 + 2 * block..][..2].copy_from_slice(&puv[row * pw + 2 * block..][..2]);
                }
            }
        }
    }
}

/// `icon` dessinée à sa taille sur un bitmap 32 bits rempli de `background`, en lignes BGRA.
fn render(icon: HICON, width: u32, height: u32, background: u8) -> Option<Vec<u8>> {
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        // Négatif : lignes de haut en bas, comme l'image capturée.
        biHeight: -(height as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let len = width as usize * height as usize * 4;
    // SAFETY: les `len` octets du bitmap restent valides jusqu'à sa suppression, après leur
    // copie ; le contexte et le bitmap sont rendus sur tous les chemins.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let previous = SelectObject(dc, bitmap.into());
        std::ptr::write_bytes(bits.cast::<u8>(), background, len);
        let drawn = DrawIconEx(dc, 0, 0, icon, width as i32, height as i32, 0, None, DI_NORMAL).is_ok();
        let _ = GdiFlush();
        let pixels = drawn.then(|| std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec());
        SelectObject(dc, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(width: usize, height: usize, pixels: Vec<u8>, invert: Vec<bool>) -> Shape {
        Shape { hotspot: (0, 0), width, height, pixels, invert }
    }

    /// Flèche de 16 × 16 : un carré opaque blanc de 8 × 8 en haut à gauche, le reste transparent.
    fn arrow() -> Shape {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..8 {
            for x in 0..8 {
                pixels[(y * 16 + x) * 4..][..4].copy_from_slice(&[255; 4]);
            }
        }
        Shape { hotspot: (2, 2), width: 16, height: 16, pixels, invert: vec![false; 256] }
    }

    #[test]
    fn le_melange_respecte_la_transparence_et_l_inversion() {
        // Un pixel blanc opaque et un pixel qui inverse son fond.
        let pointer = shape(2, 1, vec![255, 255, 255, 255, 0, 0, 0, 0], vec![false, true]);
        let mut frame = vec![10, 20, 30, 255, 10, 20, 30, 255];
        pointer.blend(&mut frame, (2, 1), (0, 0));
        assert_eq!(frame, [255, 255, 255, 255, 245, 235, 225, 255]);
        // Un pixel transparent laisse le fond intact.
        let clear = shape(1, 1, vec![0; 4], vec![false]);
        let mut frame = vec![7, 8, 9, 255];
        clear.blend(&mut frame, (1, 1), (0, 0));
        assert_eq!(frame, [7, 8, 9, 255]);
    }

    /// NV12 uni de `w` × `h` : luminance `y`, chromas `(u, v)`.
    fn flat_nv12(w: usize, h: usize, y: u8, uv: (u8, u8)) -> (Vec<u8>, Vec<u8>) {
        (vec![y; w * h], (0..w * h / 2).map(|i| if i % 2 == 0 { uv.0 } else { uv.1 }).collect())
    }

    #[test]
    fn le_melange_nv12_ne_retouche_que_les_blocs_du_pointeur() {
        let (mut y, mut uv) = flat_nv12(16, 16, 100, (110, 150));
        let (y0, uv0) = (y.clone(), uv.clone());
        // Carré rouge opaque de 4 × 4 posé en (6, 6) : blocs de chroma 3 à 4.
        let red = shape(4, 4, [0, 0, 255, 255].repeat(16), vec![false; 16]);
        let mut scratch = Vec::new();
        red.blend_nv12(&mut y, &mut uv, (16, 16), (6, 6), &mut scratch);
        for row in 0..16 {
            for col in 0..16 {
                let inside = (6..10).contains(&row) && (6..10).contains(&col);
                // Rouge BT.601 en plage réduite : luminance 81, nettement plus haute en V qu'en U.
                if inside {
                    assert!(y[row * 16 + col].abs_diff(81) <= 2, "luminance du rouge en ({col}, {row}) : {}", y[row * 16 + col]);
                } else {
                    assert_eq!(y[row * 16 + col], y0[row * 16 + col], "hors du pointeur : intact ({col}, {row})");
                }
            }
        }
        for row in 0..8 {
            for block in 0..8 {
                let inside = (3..5).contains(&row) && (3..5).contains(&block);
                let got = &uv[row * 16 + 2 * block..][..2];
                if inside {
                    assert!(got[0] < 110 && got[1] > 200, "chroma du rouge : {got:?}");
                } else {
                    assert_eq!(got, &uv0[row * 16 + 2 * block..][..2], "bloc ({block}, {row}) intact");
                }
            }
        }
    }

    #[test]
    fn le_melange_nv12_est_decoupe_aux_bords_et_ignore_ce_qui_est_dehors() {
        let (mut y, mut uv) = flat_nv12(8, 8, 50, (128, 128));
        let white = shape(4, 4, [255; 64].to_vec(), vec![false; 16]);
        let mut scratch = Vec::new();
        // Coin bas droit, en partie dehors : les 2 × 2 pixels du coin passent au blanc (235).
        white.blend_nv12(&mut y, &mut uv, (8, 8), (6, 6), &mut scratch);
        assert!(y[7 * 8 + 7].abs_diff(235) <= 2 && y[6 * 8 + 6].abs_diff(235) <= 2);
        assert_eq!(y[5 * 8 + 5], 50);
        // Entièrement dehors : rien ne bouge, et pas de panique.
        let (before_y, before_uv) = (y.clone(), uv.clone());
        white.blend_nv12(&mut y, &mut uv, (8, 8), (-10, -10), &mut scratch);
        white.blend_nv12(&mut y, &mut uv, (8, 8), (8, 0), &mut scratch);
        assert_eq!((y, uv), (before_y, before_uv));
        // Plans de mauvaise taille : refusés sans panique.
        let mut short = [0u8; 3];
        white.blend_nv12(&mut short, &mut [0; 2], (8, 8), (0, 0), &mut scratch);
    }

    #[test]
    fn le_melange_nv12_donne_la_meme_image_que_le_melange_bgra_converti() {
        // Pointeur translucide de 6 × 6 sur un fond uni : même résultat, à l'arrondi près, que BGRA puis conversion.
        let pointer = shape(6, 6, [40, 120, 200, 200].repeat(36), vec![false; 36]);
        let bg = [30u8, 90, 160, 255];
        let mut bgra = bg.repeat(16 * 16);
        pointer.blend(&mut bgra, (16, 16), (5, 5));
        let mut want = vec![0u8; 16 * 16 * 3 / 2];
        crate::video::convert::bgra_to_nv12(16, &bgra, 16, 16, &mut want).unwrap_or_else(|_| panic!("conversion"));
        let mut base = bg.repeat(16 * 16);
        let mut start = vec![0u8; 16 * 16 * 3 / 2];
        crate::video::convert::bgra_to_nv12(16, &base, 16, 16, &mut start).unwrap_or_else(|_| panic!("conversion"));
        base.clear();
        let (mut y, mut uv) = (start[..256].to_vec(), start[256..].to_vec());
        pointer.blend_nv12(&mut y, &mut uv, (16, 16), (5, 5), &mut Vec::new());
        assert!(y.iter().zip(&want[..256]).all(|(a, b)| a.abs_diff(*b) <= 3), "luminance");
        assert!(uv.iter().zip(&want[256..]).all(|(a, b)| a.abs_diff(*b) <= 3), "chroma");
    }

    #[test]
    fn un_pointeur_de_16_sur_16_dans_une_image_de_64_sur_64_est_decoupe_juste() {
        let pointer = arrow();
        // Entièrement dedans : le carré opaque de 8 × 8 en (10, 10).
        let mut frame = vec![0u8; 64 * 64 * 4];
        pointer.blend(&mut frame, (64, 64), (10, 10));
        let lit = frame.as_chunks::<4>().0.iter().filter(|p| p[0] == 255).count();
        assert_eq!(lit, 64);
        assert_eq!(frame[(10 * 64 + 10) * 4], 255);
        assert_eq!(frame[(17 * 64 + 17) * 4], 255);
        assert_eq!(frame[(18 * 64 + 18) * 4], 0, "hors du carré opaque");
        // Partiellement hors de l'image : coin bas droit (60, 60) et coin haut gauche (-4, -4).
        let mut frame = vec![0u8; 64 * 64 * 4];
        pointer.blend(&mut frame, (64, 64), (60, 60));
        assert_eq!(frame.as_chunks::<4>().0.iter().filter(|p| p[0] == 255).count(), 16, "4 × 4 pixels visibles");
        let mut frame = vec![0u8; 64 * 64 * 4];
        pointer.blend(&mut frame, (64, 64), (-4, -4));
        assert_eq!(frame.as_chunks::<4>().0.iter().filter(|p| p[0] == 255).count(), 16);
        assert_eq!(frame[0], 255);
        // Entièrement dehors : image inchangée.
        let mut frame = vec![0u8; 64 * 64 * 4];
        pointer.blend(&mut frame, (64, 64), (64, 0));
        pointer.blend(&mut frame, (64, 64), (0, -16));
        assert!(frame.iter().all(|&b| b == 0));
    }

    #[test]
    fn un_pointeur_cache_ou_hors_de_la_cible_ne_change_rien() {
        let bounds = (100, 50, 1100, 650);
        // Au-dessus : position proportionnelle à l'image.
        assert_eq!(place((600, 350), bounds, (500, 300)), Some((250, 150)));
        assert_eq!(place((100, 50), bounds, (1000, 600)), Some((0, 0)));
        // Hors de la cible (autre écran, autre fenêtre) ou cible vide : rien.
        assert_eq!(place((99, 350), bounds, (500, 300)), None);
        assert_eq!(place((1100, 350), bounds, (500, 300)), None);
        assert_eq!(place((600, 650), bounds, (500, 300)), None);
        assert_eq!(place((0, 0), (0, 0, 0, 0), (500, 300)), None);
        use windows::Win32::UI::WindowsAndMessaging::{CURSORINFO_FLAGS, CURSOR_SUPPRESSED};
        let at = POINT { x: 600, y: 350 };
        let info = |flags, handle: usize| CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, flags: CURSORINFO_FLAGS(flags), hCursor: HCURSOR(std::ptr::with_exposed_provenance_mut(handle)), ptScreenPos: at };
        // Caché par un jeu (aucun drapeau), supprimé par le système (tactile, saisie au stylet) : rien à dessiner.
        // (`draw_physical` rend avant toute position, donc l'image reste inchangée.)
        assert_eq!(shown(&info(0, 7)), None);
        assert_eq!(shown(&info(CURSOR_SUPPRESSED.0, 7)), None);
        // Montré mais sans poignée : rien non plus.
        assert_eq!(shown(&info(CURSOR_SHOWING.0, 0)), None);
        // Montré avec une poignée : position et poignée rendues.
        assert_eq!(shown(&info(CURSOR_SHOWING.0, 7)), Some((at, 7)));
    }

    #[test]
    fn la_meme_poignee_ne_rasterise_qu_une_fois() {
        let mut cache = ShapeCache::default();
        for _ in 0..5 {
            assert!(cache.get(7, |_| Some(arrow())).is_some());
        }
        assert_eq!(cache.reads, 1);
        // Une autre poignée : nouvelle lecture ; une forme illisible n'est pas relue à chaque image.
        assert!(cache.get(8, |_| None).is_none());
        assert!(cache.get(8, |_| unreachable!("déjà tentée")).is_none());
        assert_eq!(cache.reads, 2);
        // Retour à la première : relue (une seule forme gardée).
        assert!(cache.get(7, |_| Some(arrow())).is_some());
        assert_eq!(cache.reads, 3);
    }

    #[test]
    fn la_forme_suit_la_reduction_de_l_image() {
        // Source 1920 de large réduite à 960 : la flèche et son point d'accroche sont divisés par deux.
        let half = arrow().resized(960, 1920).expect("forme réduite");
        assert_eq!((half.width, half.height), (8, 8));
        assert_eq!(half.hotspot, (1, 1));
        assert_eq!(half.pixels.len(), 8 * 8 * 4);
        assert_eq!(half.invert.len(), 64);
        // Le carré opaque (8 × 8 sur 16) couvre les 4 × 4 pixels du haut gauche.
        assert_eq!(half.pixels[3], 255);
        assert_eq!(half.pixels[(3 * 8 + 3) * 4 + 3], 255);
        assert_eq!(half.pixels[(5 * 8 + 5) * 4 + 3], 0);
        // Même taille : forme identique.
        assert_eq!(arrow().resized(1920, 1920), Some(arrow()));
    }

    #[test]
    fn la_fleche_du_systeme_a_une_couverture() {
        use windows::Win32::UI::WindowsAndMessaging::{LoadCursorW, IDC_ARROW};
        // SAFETY: pointeur partagé du système, jamais détruit.
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.expect("pointeur flèche");
        let shape = Shape::read(arrow).expect("forme de la flèche");
        assert!(shape.width >= 16 && shape.height >= 16);
        assert!(shape.pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        assert!(shape.pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
    }
}
