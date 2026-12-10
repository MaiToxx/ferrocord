//! Gabarits des images d'un même message : la mosaïque du client officiel
//! (2 côte à côte, 3 avec une grande à gauche, 4 en 2 × 2, puis des rangées de
//! trois). Géométrie pure : le nombre d'images et la largeur disponible
//! donnent les rectangles et les rayons par coin ; le dessin
//! (`attachments.rs`) ne fait que les suivre, et la mesure de la liste
//! virtualisée prend la même hauteur.

use eframe::egui::{pos2, CornerRadius, Rect, Vec2};

/// Hauteur d'une rangée de la mosaïque, au plus (valeur relevée sur le client).
pub(super) const MAX_ROW: f32 = 280.0;
/// Hauteur totale d'une mosaïque de 3 ou 4 images, au plus (valeur relevée sur
/// le client : plafond de la grille, comme l'image seule).
pub(super) const MAX_GRID: f32 = 350.0;
/// Rayon des coins intérieurs d'une case, entre deux cases voisines.
pub(super) const INNER_RADIUS: u8 = 2;

/// Une case de la mosaïque : rectangle (origine en haut à gauche de la
/// mosaïque) et rayon de chacun de ses quatre coins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cell {
    pub rect: Rect,
    pub radius: CornerRadius,
}

/// Mosaïque de `n` images sur `width` points : taille totale et cases dans
/// l'ordre des images. `gap` : écart entre cases ; `outer` : rayon des quatre
/// coins extérieurs de la mosaïque ; les coins intérieurs valent
/// [`INNER_RADIUS`] (jamais plus que `outer`).
pub(super) fn layout(n: usize, width: f32, gap: f32, outer: u8) -> (Vec2, Vec<Cell>) {
    let width = width.floor().max(1.0);
    let gap = gap.max(0.0);
    let inner = INNER_RADIUS.min(outer);
    // Une seule allocation : les cases, dont les rayons sont posés à la fin (ils dépendent de la hauteur totale).
    let mut cells: Vec<Cell> = Vec::with_capacity(n);
    let mut put = |rect: Rect| cells.push(Cell { rect, radius: CornerRadius::ZERO });
    let mut y = 0.0_f32;
    // Quatre images en 2 × 2 : les deux rangées et l'écart tiennent sous le plafond de la grille.
    let row_cap = if n == 4 { ((MAX_GRID - gap) / 2.0).floor().max(1.0) } else { MAX_ROW };
    if n == 3 {
        // Une grande à gauche (deux tiers), deux empilées à droite.
        let left = ((width - gap) * 2.0 / 3.0).floor().max(1.0);
        let right = (width - gap - left).max(1.0);
        let h = left.min(MAX_GRID);
        let top = ((h - gap) / 2.0).floor().max(1.0);
        put(Rect::from_min_size(pos2(0.0, 0.0), Vec2::new(left, h)));
        put(Rect::from_min_size(pos2(left + gap, 0.0), Vec2::new(right, top)));
        put(Rect::from_min_max(pos2(left + gap, top + gap), pos2(left + gap + right, h)));
        y = h;
    } else {
        for (r, cols) in rows(n).enumerate() {
            if r > 0 {
                y += gap;
            }
            let usable = (width - gap * (cols as f32 - 1.0)).max(cols as f32);
            // Une rangée pleine largeur est moins haute qu'une case carrée.
            let h = if cols == 1 { (width / 2.0).floor().min(row_cap) } else { (usable / cols as f32).floor().min(row_cap) }.max(1.0);
            // Largeurs entières dont la somme est exactement la largeur utile.
            let edge = |i: usize| (usable * i as f32 / cols as f32).floor();
            for i in 0..cols {
                let (x0, x1) = (edge(i) + gap * i as f32, edge(i + 1) + gap * i as f32);
                put(Rect::from_min_max(pos2(x0, y), pos2(x1, y + h)));
            }
            y += h;
        }
    }
    for c in &mut cells {
        let pick = |is_outer: bool| if is_outer { outer } else { inner };
        let (left, top, right, bottom) = (c.rect.min.x <= 0.0, c.rect.min.y <= 0.0, c.rect.max.x >= width, c.rect.max.y >= y);
        c.radius = CornerRadius { nw: pick(left && top), ne: pick(right && top), sw: pick(left && bottom), se: pick(right && bottom) };
    }
    (Vec2::new(width, y), cells)
}

/// Nombre de cases de chaque rangée (hors le cas de trois images, à part), sans
/// allocation : 2 côte à côte, 2 × 2, puis des rangées de trois, la rangée de
/// tête (1 ou 2 cases) recevant le reste.
fn rows(n: usize) -> impl Iterator<Item = usize> {
    let (first, cols) = if n == 4 { (2, 2) } else { (n % 3, 3) };
    Some(first).filter(|f| *f > 0).into_iter().chain(std::iter::repeat_n(cols, (n - first) / cols))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTHS: [f32; 5] = [550.0, 400.0, 300.0, 120.0, 40.0];

    #[test]
    fn every_template_tiles_without_overlap_or_overflow() {
        for n in 1..=12usize {
            for w in WIDTHS {
                let (size, cells) = layout(n, w, 4.0, 8);
                assert_eq!(cells.len(), n, "{n} images sur {w}");
                assert_eq!(size.x, w, "{n} images : largeur de la mosaïque");
                for c in &cells {
                    assert!(c.rect.min.x >= 0.0 && c.rect.min.y >= 0.0 && c.rect.max.x <= w && c.rect.max.y <= size.y, "{n} sur {w} : case hors de la mosaïque {:?}", c.rect);
                    assert!(c.rect.width() >= 1.0 && c.rect.height() >= 1.0, "{n} sur {w} : case vide {:?}", c.rect);
                }
                // Le bas de la mosaïque est le bas de sa dernière case.
                assert_eq!(cells.iter().map(|c| c.rect.max.y).fold(0.0, f32::max), size.y);
                for (i, a) in cells.iter().enumerate() {
                    for b in &cells[i + 1..] {
                        // Deux cases ne se touchent jamais de plus près que l'écart, sur au moins un axe.
                        let dx = (a.rect.min.x - b.rect.max.x).max(b.rect.min.x - a.rect.max.x);
                        let dy = (a.rect.min.y - b.rect.max.y).max(b.rect.min.y - a.rect.max.y);
                        assert!(dx.max(dy) >= 4.0 - 0.001, "{n} sur {w} : recouvrement ou écart trop petit {:?} / {:?}", a.rect, b.rect);
                    }
                }
            }
        }
    }

    /// Chaque case touche au moins une autre à exactement l'écart : l'écart est respecté, pas dépassé.
    #[test]
    fn gaps_are_exactly_the_gap() {
        for n in 2..=10usize {
            let (_, cells) = layout(n, 550.0, 4.0, 8);
            for (i, a) in cells.iter().enumerate() {
                let close = cells.iter().enumerate().any(|(j, b)| {
                    let dx = (a.rect.min.x - b.rect.max.x).max(b.rect.min.x - a.rect.max.x);
                    let dy = (a.rect.min.y - b.rect.max.y).max(b.rect.min.y - a.rect.max.y);
                    i != j && (dx == 4.0 && dy < 0.0 || dy == 4.0 && dx < 0.0)
                });
                assert!(close, "{n} images : la case {i} n'a pas de voisine à 4");
            }
        }
    }

    #[test]
    fn only_the_four_outer_corners_are_round() {
        for n in 1..=12usize {
            for w in WIDTHS {
                let (size, cells) = layout(n, w, 4.0, 8);
                let (mut nw, mut ne, mut sw, mut se) = (0, 0, 0, 0);
                for c in &cells {
                    let (r, left, top, right, bottom) = (c.radius, c.rect.min.x == 0.0, c.rect.min.y == 0.0, c.rect.max.x == w, c.rect.max.y == size.y);
                    let expect = |outer: bool| if outer { 8 } else { INNER_RADIUS };
                    assert_eq!(r.nw, expect(left && top), "{n} sur {w} nw {:?}", c.rect);
                    assert_eq!(r.ne, expect(right && top), "{n} sur {w} ne {:?}", c.rect);
                    assert_eq!(r.sw, expect(left && bottom), "{n} sur {w} sw {:?}", c.rect);
                    assert_eq!(r.se, expect(right && bottom), "{n} sur {w} se {:?}", c.rect);
                    nw += (left && top) as u8;
                    ne += (right && top) as u8;
                    sw += (left && bottom) as u8;
                    se += (right && bottom) as u8;
                }
                assert_eq!((nw, ne, sw, se), (1, 1, 1, 1), "{n} sur {w} : un seul coin de chaque côté");
            }
        }
        // Un rayon extérieur plus petit que l'intérieur ne l'est jamais moins.
        let (_, cells) = layout(4, 550.0, 4.0, 1);
        assert!(cells.iter().all(|c| c.radius.nw <= 1 && c.radius.ne <= 1 && c.radius.sw <= 1 && c.radius.se <= 1));
    }

    #[test]
    fn templates_follow_the_client() {
        let rows = |n: usize| {
            let (_, cells) = layout(n, 550.0, 4.0, 8);
            let mut rows: Vec<usize> = Vec::new();
            let mut last = f32::NAN;
            for c in &cells {
                if c.rect.min.y == last {
                    *rows.last_mut().unwrap_or_else(|| panic!("rangée")) += 1;
                } else {
                    rows.push(1);
                    last = c.rect.min.y;
                }
            }
            rows
        };
        assert_eq!(rows(2), [2]);
        assert_eq!(rows(4), [2, 2]);
        assert_eq!(rows(5), [2, 3]);
        assert_eq!(rows(6), [3, 3]);
        assert_eq!(rows(7), [1, 3, 3]);
        assert_eq!(rows(8), [2, 3, 3]);
        assert_eq!(rows(9), [3, 3, 3]);
        assert_eq!(rows(10), [1, 3, 3, 3]);

        // 2 : deux cases égales, 280 au plus.
        let (size, c) = layout(2, 550.0, 4.0, 8);
        assert_eq!(c[0].rect.width(), c[1].rect.width());
        assert!(size.y <= MAX_ROW);
        // 3 : une grande à gauche (deux tiers), deux empilées à droite, 350 au plus.
        let (size, c) = layout(3, 550.0, 4.0, 8);
        assert_eq!(size.y, 350.0, "{size:?}");
        assert_eq!(c[0].rect.height(), size.y);
        assert_eq!(c[0].rect.min, egui_pos(0.0, 0.0));
        assert!(c[0].rect.width() > 1.9 * c[1].rect.width() && c[0].rect.width() < 2.1 * c[1].rect.width(), "{:?}", c);
        assert_eq!((c[1].rect.min.x, c[2].rect.min.x), (c[0].rect.max.x + 4.0, c[0].rect.max.x + 4.0));
        assert_eq!(c[2].rect.min.y, c[1].rect.max.y + 4.0);
        assert_eq!(c[2].rect.max.y, size.y);
        // 4 : deux rangées de 173 et l'écart, 350 au plus (et non 550).
        let (size, c) = layout(4, 550.0, 4.0, 8);
        assert_eq!(size.y, 350.0, "{size:?}");
        assert!(c.iter().all(|c| c.rect.height() == 173.0), "{c:?}");
        // Cinq images ou plus : rangées de 280 au plus, inchangées.
        assert!(layout(5, 550.0, 4.0, 8).1.iter().all(|c| c.rect.height() <= MAX_ROW));
        // Plus étroit, plus bas : les hauteurs suivent la largeur.
        assert!(layout(4, 300.0, 4.0, 8).0.y < layout(4, 550.0, 4.0, 8).0.y);
    }

    fn egui_pos(x: f32, y: f32) -> eframe::egui::Pos2 {
        eframe::egui::pos2(x, y)
    }
}
