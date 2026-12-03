//! Couleurs : lecture (`rgb()`, `rgba()`, `oklab()`, hexadécimal), composition
//! sur un fond, distance perceptuelle OKLab.
//!
//! Tout est ramené en sRGB 8 bits (canaux de 0 à 255, alpha de 0 à 1) avant
//! d'être composé ou comparé. Une notation inconnue (`color(...)`,
//! `color-mix(...)`) donne `None` (« couleur non lue ») : jamais une erreur.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// Fond de repli sous tout : noir opaque.
pub const NOIR: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

fn canal(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|v| v * 2.55),
        None => s.parse().ok(),
    }
}

fn fraction(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|v| v / 100.0),
        None => s.parse().ok(),
    }
}

fn encoder(lin: f64) -> f64 {
    let c = lin.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round().clamp(0.0, 255.0)
}

fn decoder(c: f64) -> f64 {
    let c = c / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub fn new(r: f64, g: f64, b: f64, a: f64) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// Lit une couleur CSS ; `None` si la notation est inconnue.
    pub fn analyser(texte: &str) -> Option<Rgba> {
        let t = texte.trim().to_ascii_lowercase();
        if t == "transparent" {
            return Some(Rgba::TRANSPARENT);
        }
        if let Some(h) = t.strip_prefix('#') {
            return hexa(h);
        }
        let (nom, reste) = t.split_once('(')?;
        let interieur = reste.rsplit_once(')')?.0.replace([',', '/'], " ");
        let parts: Vec<&str> = interieur.split_whitespace().collect();
        match nom.trim() {
            "rgb" | "rgba" => {
                if parts.len() < 3 {
                    return None;
                }
                let a = parts.get(3).map(|a| fraction(a)).unwrap_or(Some(1.0))?;
                Some(Rgba { r: canal(parts[0])?, g: canal(parts[1])?, b: canal(parts[2])?, a: a.clamp(0.0, 1.0) })
            }
            "hsl" | "hsla" => {
                if parts.len() < 3 {
                    return None;
                }
                // « none » vaut 0 ; teinte en degrés (suffixe « deg » toléré).
                let nb = |t: &str| if t == "none" { Some(0.0) } else { t.trim_end_matches("deg").trim_end_matches('%').parse::<f64>().ok() };
                let (h, sat, lum) = (nb(parts[0])?, nb(parts[1])? / 100.0, nb(parts[2])? / 100.0);
                let a = parts.get(3).map(|a| if *a == "none" { Some(0.0) } else { fraction(a) }).unwrap_or(Some(1.0))?;
                let (sat, lum) = (sat.clamp(0.0, 1.0), lum.clamp(0.0, 1.0));
                let c = (1.0 - (2.0 * lum - 1.0).abs()) * sat;
                let hp = h.rem_euclid(360.0) / 60.0;
                let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
                let (r1, g1, b1) = match hp as u32 {
                    0 => (c, x, 0.0),
                    1 => (x, c, 0.0),
                    2 => (0.0, c, x),
                    3 => (0.0, x, c),
                    4 => (x, 0.0, c),
                    _ => (c, 0.0, x),
                };
                let m = lum - c / 2.0;
                Some(Rgba { r: ((r1 + m) * 255.0).round(), g: ((g1 + m) * 255.0).round(), b: ((b1 + m) * 255.0).round(), a: a.clamp(0.0, 1.0) })
            }
            "oklab" => {
                if parts.len() < 3 {
                    return None;
                }
                let l = fraction(parts[0])?;
                let (a, b) = (parts[1].parse::<f64>().ok()?, parts[2].parse::<f64>().ok()?);
                let alpha = parts.get(3).map(|a| fraction(a)).unwrap_or(Some(1.0))?;
                let (l_, m_, s_) = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b, l - 0.105_561_345_8 * a - 0.063_854_172_8 * b, l - 0.089_484_177_5 * a - 1.291_485_548 * b);
                let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
                Some(Rgba {
                    r: encoder(4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3),
                    g: encoder(-1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3),
                    b: encoder(-0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701 * s3),
                    a: alpha.clamp(0.0, 1.0),
                })
            }
            _ => None,
        }
    }

    /// `self` posée sur `dessous`.
    pub fn sur(self, dessous: Rgba) -> Rgba {
        let a = self.a + dessous.a * (1.0 - self.a);
        if a <= 0.0 {
            return Rgba::TRANSPARENT;
        }
        let mix = |c: f64, d: f64| (c * self.a + d * dessous.a * (1.0 - self.a)) / a;
        Rgba { r: mix(self.r, dessous.r), g: mix(self.g, dessous.g), b: mix(self.b, dessous.b), a }
    }

    /// Coordonnées OKLab (L, a, b).
    pub fn oklab(self) -> [f64; 3] {
        let (r, g, b) = (decoder(self.r), decoder(self.g), decoder(self.b));
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        [0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s, 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s, 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s]
    }

    /// Distance ΔE dans OKLab (0 : identiques ; environ 0,08 : bien visible).
    pub fn delta_e(self, autre: Rgba) -> f64 {
        let (p, q) = (self.oklab(), autre.oklab());
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    }

    /// Chaque canal (et l'alpha en 255es) à `tolerance` près.
    pub fn proche(self, autre: Rgba, tolerance: f64) -> bool {
        (self.r - autre.r).abs() <= tolerance && (self.g - autre.g).abs() <= tolerance && (self.b - autre.b).abs() <= tolerance && ((self.a - autre.a) * 255.0).abs() <= tolerance
    }

    /// Les trois canaux arrondis à l'octet.
    pub fn octets(self) -> [u8; 3] {
        [self.r.round().clamp(0.0, 255.0) as u8, self.g.round().clamp(0.0, 255.0) as u8, self.b.round().clamp(0.0, 255.0) as u8]
    }

    /// Écriture lisible : `rgb(r, g, b)` ou `rgba(r, g, b, a)`.
    pub fn css(self) -> String {
        let [r, g, b] = self.octets();
        if self.a >= 0.999 { format!("rgb({r}, {g}, {b})") } else { format!("rgba({r}, {g}, {b}, {:.2})", self.a) }
    }
}

fn hexa(h: &str) -> Option<Rgba> {
    let n = |i: usize, l: usize| u8::from_str_radix(h.get(i..i + l)?, 16).ok();
    let d = |i: usize| n(i, 1).map(|v| f64::from(v * 17));
    match h.len() {
        3 => Some(Rgba { r: d(0)?, g: d(1)?, b: d(2)?, a: 1.0 }),
        6 => Some(Rgba { r: f64::from(n(0, 2)?), g: f64::from(n(2, 2)?), b: f64::from(n(4, 2)?), a: 1.0 }),
        8 => Some(Rgba { r: f64::from(n(0, 2)?), g: f64::from(n(2, 2)?), b: f64::from(n(4, 2)?), a: f64::from(n(6, 2)?) / 255.0 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_rgba_hexa_et_notations_modernes() {
        assert_eq!(Rgba::analyser("rgb(10, 20, 30)"), Some(Rgba::new(10.0, 20.0, 30.0, 1.0)));
        assert_eq!(Rgba::analyser("rgba(10, 20, 30, 0.5)"), Some(Rgba::new(10.0, 20.0, 30.0, 0.5)));
        assert_eq!(Rgba::analyser("rgb(10 20 30 / 50%)"), Some(Rgba::new(10.0, 20.0, 30.0, 0.5)));
        assert_eq!(Rgba::analyser("#0a141e"), Some(Rgba::new(10.0, 20.0, 30.0, 1.0)));
        assert_eq!(Rgba::analyser("transparent"), Some(Rgba::TRANSPARENT));
    }

    #[test]
    fn oklab_ramene_en_srgb_8_bits() {
        assert_eq!(Rgba::analyser("oklab(0 0 0)").unwrap().octets(), [0, 0, 0]);
        assert_eq!(Rgba::analyser("oklab(1 0 0)").unwrap().octets(), [255, 255, 255]);
        let c = Rgba::analyser("oklab(0.678923 0.00325415 -0.0111644 / 0.2)").unwrap();
        assert!((c.a - 0.2).abs() < 1e-9);
        assert!(c.r > 150.0 && c.r < 175.0, "gris clair : {c:?}");
        let pct = Rgba::analyser("oklab(50% 0 0 / 25%)").unwrap();
        assert!((pct.a - 0.25).abs() < 1e-9);
        // Aller-retour : le rouge pur d'OKLab est celui de sRGB.
        let rouge = Rgba::analyser("oklab(0.627955 0.224863 0.125846)").unwrap();
        assert_eq!(rouge.octets(), [255, 0, 0]);
    }

    #[test]
    fn hsl_avec_none() {
        let c = Rgba::analyser("hsl(none 0% 0% / 0.24)").unwrap();
        assert_eq!(c.octets(), [0, 0, 0]);
        assert!((c.a - 0.24).abs() < 1e-9);
        assert_eq!(Rgba::analyser("hsl(0 100% 50%)").unwrap().octets(), [255, 0, 0]);
        assert_eq!(Rgba::analyser("hsla(120, 100%, 50%, 0.5)").unwrap().octets(), [0, 255, 0]);
    }

    #[test]
    fn notation_inconnue_donne_none() {
        assert_eq!(Rgba::analyser("color(srgb 1 0 0)"), None);
        assert_eq!(Rgba::analyser("color-mix(in srgb, red, blue)"), None);
        assert_eq!(Rgba::analyser("n'importe quoi"), None);
        assert_eq!(Rgba::analyser("rgb(1, 2)"), None);
    }

    #[test]
    fn composition_et_distance() {
        let c = Rgba::new(255.0, 0.0, 0.0, 0.5).sur(Rgba::new(0.0, 0.0, 255.0, 1.0));
        assert_eq!(c.octets(), [128, 0, 128]);
        assert!(c.a > 0.999);
        let blanc = Rgba::new(255.0, 255.0, 255.0, 1.0);
        assert!(blanc.delta_e(blanc) < 1e-9);
        assert!((blanc.delta_e(NOIR) - 1.0).abs() < 0.01);
        assert!(Rgba::new(10.0, 10.0, 10.0, 1.0).proche(Rgba::new(12.0, 8.0, 10.0, 1.0), 2.0));
        assert!(!Rgba::new(10.0, 10.0, 10.0, 1.0).proche(Rgba::new(13.0, 10.0, 10.0, 1.0), 2.0));
    }
}
