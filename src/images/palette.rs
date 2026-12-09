//! Couleur dominante d'une image (la bande d'un profil sans bannière prend
//! celle de l'avatar). Une moyenne de pixels donne un gris rosé à un logo
//! rouge sur fond blanc ; ici les pixels sont regroupés par couleur voisine
//! et c'est le groupe le plus peuplé et le plus étalé qui l'emporte.
//!
//! Quantification par coupe médiane (algorithme public, dit MMCQ), réécrite :
//! histogramme à 5 bits par canal sur un pixel sur dix, boîtes de l'espace
//! couleur coupées en deux au rang médian de leur axe le plus long, puis boîte
//! gagnante par population × volume. Tourne sur le fil de décodage, jamais sur
//! celui de l'interface.

use egui::ColorImage;

/// Bits gardés par canal.
const BITS: u32 = 5;
/// Valeurs par canal après quantification.
const SIDE: usize = 1 << BITS;
/// Un pixel sur `STRIDE` est lu.
const STRIDE: usize = 10;
/// Nombre de boîtes cherché.
const TARGET: usize = 8;
/// Canal à partir duquel un pixel est « quasi blanc » (fond d'un logo).
const NEAR_WHITE: u8 = 245;

#[derive(Clone, Copy, Default)]
struct Bin {
    n: u32,
    sum: [u32; 3],
}

/// Boîte de l'espace couleur : bornes incluses, en valeurs quantifiées.
#[derive(Clone, Copy)]
struct Boite {
    min: [usize; 3],
    max: [usize; 3],
}

fn index(c: [usize; 3]) -> usize {
    (c[0] * SIDE + c[1]) * SIDE + c[2]
}

impl Boite {
    fn volume(&self) -> u64 {
        (0..3).map(|a| (self.max[a] - self.min[a] + 1) as u64).product()
    }

    fn cases(&self, h: &[Bin], mut f: impl FnMut([usize; 3], &Bin)) {
        for r in self.min[0]..=self.max[0] {
            for g in self.min[1]..=self.max[1] {
                for b in self.min[2]..=self.max[2] {
                    let bin = &h[index([r, g, b])];
                    if bin.n > 0 {
                        f([r, g, b], bin);
                    }
                }
            }
        }
    }

    fn population(&self, h: &[Bin]) -> u64 {
        let mut n = 0u64;
        self.cases(h, |_, b| n += u64::from(b.n));
        n
    }

    /// Couleur moyenne exacte des pixels de la boîte.
    fn couleur(&self, h: &[Bin]) -> [u8; 3] {
        let (mut sum, mut n) = ([0u64; 3], 0u64);
        self.cases(h, |_, b| {
            n += u64::from(b.n);
            for (s, v) in sum.iter_mut().zip(b.sum) {
                *s += u64::from(v);
            }
        });
        sum.map(|s| (s / n.max(1)) as u8)
    }

    /// Coupe au rang médian de l'axe le plus long ; `None` si la boîte tient
    /// en une seule case ou ne contient qu'une couleur.
    fn couper(&self, h: &[Bin]) -> Option<(Boite, Boite)> {
        let axe = (0..3).max_by_key(|&a| self.max[a] - self.min[a])?;
        if self.max[axe] == self.min[axe] {
            return None;
        }
        let mut par_tranche = [0u64; SIDE];
        self.cases(h, |c, b| par_tranche[c[axe]] += u64::from(b.n));
        let total: u64 = par_tranche.iter().sum();
        let (mut cumul, mut coupe) = (0u64, self.min[axe]);
        for (v, n) in par_tranche.iter().enumerate().take(self.max[axe] + 1).skip(self.min[axe]) {
            cumul += n;
            coupe = v;
            if cumul * 2 >= total {
                break;
            }
        }
        // La tranche médiane reste à gauche, sauf si elle est la dernière.
        let coupe = coupe.min(self.max[axe] - 1);
        let (mut a, mut b) = (*self, *self);
        a.max[axe] = coupe;
        b.min[axe] = coupe + 1;
        Some((a, b))
    }

    /// Resserre la boîte autour des cases occupées.
    fn resserrer(mut self, h: &[Bin]) -> Boite {
        let (mut min, mut max) = ([SIDE; 3], [0usize; 3]);
        self.cases(h, |c, _| {
            for a in 0..3 {
                min[a] = min[a].min(c[a]);
                max[a] = max[a].max(c[a]);
            }
        });
        if min[0] < SIDE {
            self.min = min;
            self.max = max;
        }
        self
    }
}

fn histogramme(img: &ColorImage, sans_blanc: bool) -> (Vec<Bin>, u64) {
    let mut h = vec![Bin::default(); SIDE * SIDE * SIDE];
    let mut total = 0u64;
    let decalage = 8 - BITS;
    for p in img.pixels.iter().step_by(STRIDE).filter(|p| p.a() > 127) {
        let (r, g, b) = (p.r(), p.g(), p.b());
        if sans_blanc && r >= NEAR_WHITE && g >= NEAR_WHITE && b >= NEAR_WHITE {
            continue;
        }
        let bin = &mut h[index([usize::from(r >> decalage), usize::from(g >> decalage), usize::from(b >> decalage)])];
        bin.n += 1;
        for (s, v) in bin.sum.iter_mut().zip([r, g, b]) {
            *s += u32::from(v);
        }
        total += 1;
    }
    (h, total)
}

/// Couleur dominante des pixels opaques de `img` ; `None` si elle n'en a aucun.
/// Les pixels quasi blancs sont écartés (fond d'un logo), sauf si l'image n'est
/// faite que de cela.
pub fn dominant(img: &ColorImage) -> Option<[u8; 3]> {
    let (mut h, mut total) = histogramme(img, true);
    if total == 0 {
        (h, total) = histogramme(img, false);
    }
    if total == 0 {
        return None;
    }
    let tout = Boite { min: [0; 3], max: [SIDE - 1; 3] }.resserrer(&h);
    let mut boites = vec![tout];
    // Première moitié des coupes : les boîtes les plus peuplées ; la suite :
    // population × volume, pour séparer aussi les couleurs rares et étalées.
    let premiere = TARGET * 3 / 4;
    while boites.len() < TARGET {
        let par_population = boites.len() < premiere;
        let choix = boites
            .iter()
            .enumerate()
            .filter(|(_, b)| b.volume() > 1)
            .max_by_key(|(_, b)| {
                let n = b.population(&h);
                if par_population { n } else { n * b.volume() }
            })
            .map(|(i, _)| i);
        let Some(i) = choix else { break };
        match boites[i].couper(&h) {
            Some((a, b)) => {
                boites[i] = a.resserrer(&h);
                boites.push(b.resserrer(&h));
            }
            None => break,
        }
    }
    let gagnante = boites.iter().max_by_key(|b| b.population(&h) * b.volume())?;
    Some(gagnante.couleur(&h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> Color32) -> ColorImage {
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                pixels.push(f(x, y));
            }
        }
        ColorImage::new([w, h], pixels)
    }

    fn proche(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 12)
    }

    #[test]
    fn red_logo_on_white_is_red() {
        let img = image(64, 64, |x, _| if x < 32 { Color32::from_rgb(220, 20, 30) } else { Color32::WHITE });
        let c = dominant(&img).unwrap();
        assert!(proche(c, [220, 20, 30]), "{c:?}");
    }

    #[test]
    fn uniform_image_gives_its_colour() {
        let img = image(40, 40, |_, _| Color32::from_rgb(30, 120, 200));
        assert!(proche(dominant(&img).unwrap(), [30, 120, 200]));
    }

    #[test]
    fn white_only_image_keeps_white() {
        let img = image(20, 20, |_, _| Color32::WHITE);
        assert_eq!(dominant(&img), Some([255, 255, 255]));
    }

    #[test]
    fn transparent_image_has_none() {
        let img = image(20, 20, |_, _| Color32::TRANSPARENT);
        assert_eq!(dominant(&img), None);
        assert_eq!(dominant(&ColorImage::new([0, 0], Vec::new())), None);
    }

    #[test]
    fn majority_colour_beats_a_small_spot() {
        let img = image(100, 100, |x, y| if x < 20 && y < 20 { Color32::from_rgb(0, 200, 0) } else { Color32::from_rgb(40, 60, 220) });
        assert!(proche(dominant(&img).unwrap(), [40, 60, 220]));
    }
}
