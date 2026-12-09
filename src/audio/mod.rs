//! Audio du vocal (phase 4). Format commun : 48 kHz, trames de 20 ms
//! (960 échantillons), `f32` dans [-1, 1] ; capture en mono, lecture en
//! stéréo entrelacée.
//!
//! - [`engine`] : codec Opus, tampon de gigue, mixage, porte (lot V2) ;
//! - [`io`] : périphériques Windows (capture, lecture, rééchantillonnage) ;
//! - [`dsp`] : traitement de la voix captée (passe-haut, écho, bruit, gain) ;
//! - [`clip`] : sons courts (tableau de sons, messages vocaux) : décodage
//!   MP3 et Ogg/Opus, enregistrement en Ogg/Opus, onde (phase 6) ;
//! - [`sons`] : sons d'interface (sonneries, micro, notifications) fabriqués
//!   par un petit synthétiseur, et sons personnels de l'utilisateur.

pub mod clip;
pub mod dsp;
pub mod engine;
pub mod io;
pub mod sons;

/// Traitement de la capture (suppression d'écho, de bruit, gain…) appliqué
/// avant la porte et l'encodage.
pub trait Processor: Send {
    /// Traite la trame sur place et rend son niveau (dBFS) mesuré AVANT le
    /// gain automatique : la porte de voix et le vumètre décident sur ce
    /// niveau, que le gain ne gonfle pas.
    fn process(&mut self, mono: &mut [f32] /* 960 */, far_end: &[f32] /* dernière trame lue, mono, pour l'écho */) -> f32;

    /// Micro coupé : la trame n'est pas traitée, mais l'historique du son
    /// joué avance, pour que l'annulation d'écho reprenne sans réapprendre.
    fn idle(&mut self, _far_end: &[f32]) {}

    /// Remise à zéro de tout ce que le traitement a appris (écho, gain,
    /// filtres) : le périphérique a été rouvert, ou la référence d'écho s'est
    /// rompue.
    fn reset(&mut self) {}
}
