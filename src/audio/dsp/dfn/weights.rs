// Adapté de Serein (crates/deepfilternet, poids `src/dfn3.weights`), © 2026 Serein contributors,
// MIT OR Apache-2.0, repris sous MIT ; modèle DeepFilterNet3 de Hendrik Schröter, MIT OR Apache-2.0.
//! Poids de DeepFilterNet3 : 2 133 871 nombres, gardés dans l'exécutable en demi-précision
//! (`dfn3.f16`, 4,27 Mo, au lieu de 8,5 Mo en `f32`) et convertis en `f32` seulement quand le
//! plugin passe à « actif » ([`load`]). Plugin coupé, rien n'est converti ni alloué ; les
//! poids convertis (8,5 Mio) sont rendus avec le réseau qui les lit.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Les poids en demi-précision, petit-boutiens, dans l'ordre que lit [`super::net`].
pub static F16: &[u8] = include_bytes!("dfn3.f16");

/// Nombre de poids.
pub const COUNT: usize = 2_133_871;

/// Empreinte SHA-256 de `dfn3.f16` ; vérifiée par un essai.
pub const F16_SHA256: &str = "a40de27692a3fb372f9cf895d26dcedcdef2c59e6f7c09293baffbc940ff0ce7";
/// Empreinte SHA-256 du fichier de poids en `f32` de Serein, dont `dfn3.f16` est l'arrondi.
pub const F32_SOURCE_SHA256: &str = "7a66ac8f2dc465839070037cc2487bcad1854c974188df4a3046cd0940dcfc22";

#[cfg(target_endian = "big")]
compile_error!("les poids de DeepFilterNet sont petit-boutiens");

/// Conversions faites depuis le lancement (l'essai « plugin coupé » vérifie qu'elle ne bouge pas).
static CONVERSIONS: AtomicUsize = AtomicUsize::new(0);

pub fn conversions() -> usize {
    CONVERSIONS.load(Ordering::Relaxed)
}

/// Convertit un demi-flottant IEEE 754 en `f32`, exactement.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = (u32::from(h) & 0x8000) << 16;
    let exponent = u32::from(h >> 10) & 0x1f;
    let mantissa = u32::from(h) & 0x3ff;
    match exponent {
        0 if mantissa == 0 => f32::from_bits(sign),
        // Sous-normal : mantissa × 2^-24, exact en `f32`.
        0 => {
            let value = mantissa as f32 * (1.0 / 16_777_216.0);
            if sign == 0 { value } else { -value }
        }
        // Infini ou NaN : le contenu passe tel quel.
        31 => f32::from_bits(sign | 0x7f80_0000 | mantissa << 13),
        _ => f32::from_bits(sign | (exponent + 112) << 23 | mantissa << 13),
    }
}

/// Convertit les poids en `f32`. Appelé depuis le fil de traitement, jamais depuis un rappel audio.
pub fn load() -> Arc<[f32]> {
    CONVERSIONS.fetch_add(1, Ordering::Relaxed);
    debug_assert_eq!(F16.len(), COUNT * 2);
    let weights: Vec<f32> = F16.as_chunks::<2>().0.iter().map(|b| f16_to_f32(u16::from_le_bytes(*b))).collect();
    weights.into()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Arrondi au plus proche (pair en cas d'égalité) d'un `f32` en demi-précision ; `None` pour
    /// un NaN, un infini ou un nombre trop grand. Sert à l'outil qui écrit `dfn3.f16`.
    pub(in crate::audio::dsp) fn f32_to_f16(x: f32) -> Option<u16> {
        if !x.is_finite() {
            return None;
        }
        let bits = x.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exponent = ((bits >> 23) & 0xff) as i32;
        let mantissa = bits & 0x7f_ffff;
        if exponent == 0 {
            // Zéro ou sous-normal de `f32` : bien en dessous du plus petit demi-flottant.
            return Some(sign);
        }
        let e = exponent - 127 + 15;
        if e >= 31 {
            return None;
        }
        if e <= 0 {
            if e < -10 {
                return Some(sign);
            }
            let full = mantissa | 0x80_0000;
            let shift = (14 - e) as u32;
            let half = 1u32 << (shift - 1);
            let mut kept = full >> shift;
            let rest = full & ((1 << shift) - 1);
            if rest > half || (rest == half && kept & 1 == 1) {
                kept += 1;
            }
            return Some(sign | kept as u16);
        }
        let mut kept = ((e as u32) << 10) | (mantissa >> 13);
        let rest = mantissa & 0x1fff;
        if rest > 0x1000 || (rest == 0x1000 && kept & 1 == 1) {
            kept += 1;
        }
        // Un report jusqu'à l'exposant 31 serait un infini : refusé.
        if kept >= 0x7c00 {
            return None;
        }
        Some(sign | kept as u16)
    }

    fn sha256(data: &[u8]) -> String {
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, data).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Valeurs particulières : zéros, plus petit normal, sous-normaux, maximum, infinis, NaN.
    #[test]
    fn special_half_values_convert_exactly() {
        assert_eq!(f16_to_f32(0x0000).to_bits(), 0.0f32.to_bits());
        assert_eq!(f16_to_f32(0x8000).to_bits(), (-0.0f32).to_bits());
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0400), 2f32.powi(-14), "plus petit normal");
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24), "plus petit sous-normal");
        assert_eq!(f16_to_f32(0x03ff), 1023.0 * 2f32.powi(-24), "plus grand sous-normal");
        assert_eq!(f16_to_f32(0x8001), -(2f32.powi(-24)));
        assert_eq!(f16_to_f32(0x7bff), 65_504.0, "plus grand fini");
        assert_eq!(f16_to_f32(0x7c00), f32::INFINITY);
        assert_eq!(f16_to_f32(0xfc00), f32::NEG_INFINITY);
        assert!(f16_to_f32(0x7e00).is_nan());
    }

    /// Chaque demi-flottant fini fait l'aller-retour, et la conversion en `f32` est strictement croissante.
    #[test]
    fn every_finite_half_round_trips() {
        let mut last = f32::NEG_INFINITY;
        for h in (0x8000u16..0xfc00).rev().chain(0x0000..0x7c00) {
            let x = f16_to_f32(h);
            if h == 0x0000 {
                // -0 puis +0 : égaux comme nombres.
                assert!(x >= last);
            } else {
                assert!(x > last, "{h:#06x}");
            }
            last = x;
            let back = f32_to_f16(x).unwrap();
            // Seul -0 et +0 ne se distinguent pas par la valeur ; leurs bits, si.
            assert_eq!(back, h, "{h:#06x} -> {x}");
        }
    }

    /// L'arrondi est au plus proche, pair en cas d'égalité ; NaN, infinis et trop grands sont refusés.
    #[test]
    fn rounding_is_to_nearest_even_and_refuses_non_finite_values() {
        // 1 + 2^-11 est à mi-chemin de 1 et 1 + 2^-10 : pair, donc 1.
        assert_eq!(f32_to_f16(1.0 + 2f32.powi(-11)), Some(0x3c00));
        // 1 + 3 × 2^-11 est à mi-chemin de 1 + 2^-10 et 1 + 2^-9 : pair, donc 1 + 2^-9.
        assert_eq!(f32_to_f16(1.0 + 3.0 * 2f32.powi(-11)), Some(0x3c02));
        assert_eq!(f32_to_f16(1.0 + 2f32.powi(-11) + 2f32.powi(-20)), Some(0x3c01));
        assert_eq!(f32_to_f16(2f32.powi(-25)), Some(0), "mi-chemin de 0 et du plus petit sous-normal : pair");
        assert_eq!(f32_to_f16(2f32.powi(-25) * 1.01), Some(1));
        assert_eq!(f32_to_f16(1e-30), Some(0));
        assert_eq!(f32_to_f16(65_504.0), Some(0x7bff));
        assert_eq!(f32_to_f16(65_520.0), None, "s'arrondirait à l'infini");
        assert_eq!(f32_to_f16(1e6), None);
        assert_eq!(f32_to_f16(f32::NAN), None);
        assert_eq!(f32_to_f16(f32::INFINITY), None);
        assert_eq!(f32_to_f16(f32::NEG_INFINITY), None);
    }

    /// Le fichier versionné est celui dont l'empreinte est écrite ici et dans `THIRD_PARTY_NOTICES.md`.
    #[test]
    fn the_embedded_weights_have_the_documented_hash() {
        assert_eq!(F16.len(), COUNT * 2);
        assert_eq!(sha256(F16), F16_SHA256);
        let notices = include_str!("../../../../THIRD_PARTY_NOTICES.md");
        assert!(notices.contains(F16_SHA256) && notices.contains(F32_SOURCE_SHA256));
    }

    /// Aucun poids n'est fini ni nul en trop : tous sont des nombres, et la conversion en `f32` en rend autant.
    #[test]
    fn loading_converts_every_weight() {
        let before = conversions();
        let weights = load();
        assert!(conversions() > before);
        assert_eq!(weights.len(), COUNT);
        assert!(weights.iter().all(|w| w.is_finite()));
    }

    /// Outil, non lancé par défaut : relit les poids `f32` de Serein (chemin dans
    /// `FERROCORD_DFN_F32`, jamais versionné) et vérifie que leur arrondi est exactement
    /// `dfn3.f16` ; avec `FERROCORD_DFN_ECRIRE=<fichier>`, écrit aussi ce fichier.
    ///
    /// `FERROCORD_DFN_F32=… cargo test --lib regenerate_the_half_precision_weights -- --ignored`
    #[test]
    #[ignore = "demande le fichier de poids f32 de Serein"]
    fn regenerate_the_half_precision_weights() {
        let path = std::env::var("FERROCORD_DFN_F32").expect("FERROCORD_DFN_F32 : chemin des poids f32");
        let source = std::fs::read(path).unwrap();
        assert_eq!(sha256(&source), F32_SOURCE_SHA256, "ce ne sont pas les poids de Serein attendus");
        let mut out = Vec::with_capacity(source.len() / 2);
        for b in source.as_chunks::<4>().0 {
            let x = f32::from_le_bytes(*b);
            out.extend_from_slice(&f32_to_f16(x).expect("poids non fini ou trop grand").to_le_bytes());
        }
        if let Ok(target) = std::env::var("FERROCORD_DFN_ECRIRE") {
            std::fs::write(target, &out).unwrap();
        }
        assert_eq!(out, F16, "dfn3.f16 n'est pas l'arrondi des poids f32");
    }
}
