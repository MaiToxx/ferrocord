//! Vidéo d'un appel et des directs (lot M5) : capture → mise à la taille →
//! encodeur → connexion vocale, et images reçues → décodeur → tuile.
//!
//! Chaque encodeur et chaque décodeur tourne sur son propre fil (Media
//! Foundation ne doit jamais tourner sur le fil d'interface, et un codec
//! lent ne retarde ni l'audio ni la boucle de l'appel). Ces fils n'existent
//! que pendant la vidéo : caméra ou partage allumés, ou une personne qui
//! envoie de la vidéo. Hors vidéo, rien ne tourne.
//!
//! Capture et codecs passent par [`VideoBackend`] : Windows en vrai, une
//! fausse source dans les tests.

use super::sync::{judge, Envelope, Presence, Queue, Verdict};
use super::AudioBackend;
use crate::i18n::table::share::{f as sf, t as st};
use crate::i18n::table::video::{f as vf, t as vt};
use crate::net::voice::{VoiceConfig, VoiceCtl};
use crate::state::video::{Tile, VideoSink};
use crate::state::video_link::{SendStats, VideoUp};
use crate::video::capture::{self, CaptureError, CaptureHandle, Quality, Source, SourceKind};
use crate::video::codec::{self, CodecError, Decoder, Encoder};
use crate::video::{Codec, EncodedFrame, Frame, FrameData};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tmpsc;

/// Capture en cours ; elle s'arrête quand on la lâche.
pub trait Capturing: Send {
    /// Plus aucune image ne viendra : source disparue, ou capture arrêtée sur une erreur.
    fn ended(&self) -> bool;
    /// La capture s'est arrêtée sur une erreur graphique : une réouverture peut la relancer.
    fn failed(&self) -> bool {
        false
    }
    /// L'encodeur travaille dans la boîte `w` × `h` (son palier) : une capture
    /// qui sait réduire y met ses images d'un coup. Sans effet par défaut.
    fn fit_to(&self, _w: u32, _h: u32) {}
    /// Taille native de la source, avant la réduction à la boîte de `fit_to` :
    /// sans elle, un palier qui remonte se calculerait sur l'image déjà
    /// réduite, qui n'est jamais agrandie. `None` : caméra, ou pas d'image encore.
    fn source_size(&self) -> Option<(u32, u32)> {
        None
    }
}

impl Capturing for CaptureHandle {
    fn ended(&self) -> bool {
        CaptureHandle::ended(self)
    }
    fn failed(&self) -> bool {
        CaptureHandle::failed(self)
    }
    fn fit_to(&self, w: u32, h: u32) {
        CaptureHandle::fit_to(self, w, h);
    }
    fn source_size(&self) -> Option<(u32, u32)> {
        CaptureHandle::source_size(self)
    }
}

/// Qui capture et qui code : Windows en vrai, des faux dans les tests.
pub trait VideoBackend: Send + Sync {
    fn cameras(&self) -> Vec<Source>;
    /// `on_frame` est appelé sur le fil de capture.
    fn open(&self, source: &Source, want: Quality, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<Box<dyn Capturing>, CaptureError>;
    /// `None` : pas d'encodeur pour cette définition (carte graphique qui refuse).
    fn encoder(&self, codec: Codec, width: u32, height: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>>;
    /// Encodeur de repli quand celui d'[`encoder`](Self::encoder) s'ouvre
    /// mais échoue à l'envoi (encodeur de la carte graphique occupé ou en
    /// panne) ; `None` : pas de repli.
    fn fallback_encoder(&self, _codec: Codec, _width: u32, _height: u32, _fps: u32, _bps: u32) -> Option<Box<dyn Encoder>> {
        None
    }
    /// Encodeur de la carte graphique seulement, sans le repli logiciel
    /// d'[`encoder`](Self::encoder) : sert à savoir si le matériel est revenu.
    fn hardware_encoder(&self, codec: Codec, width: u32, height: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>> {
        self.encoder(codec, width, height, fps, bps).filter(|e| !e.software())
    }
    fn decoder(&self, codec: Codec) -> Option<Box<dyn Decoder>>;
    /// Décodeur sur le processeur, pour remplacer celui d'[`decoder`](Self::decoder)
    /// quand il décode par la carte graphique et échoue sur une image clé ;
    /// `None` : pas de repli.
    fn software_decoder(&self, _codec: Codec) -> Option<Box<dyn Decoder>> {
        None
    }
    /// Codecs (encodables, décodables) à proposer à la passerelle vocale.
    fn codecs(&self) -> (Vec<Codec>, Vec<Codec>) {
        (vec![Codec::H264], vec![Codec::H264])
    }
    /// Son d'une source partagée, en lieu et place du micro.
    fn share_sound(&self, source: &Source) -> Option<Arc<dyn AudioBackend>>;
}

/// Caméras, écrans et fenêtres de Windows ; codecs de `video::codec`.
pub struct WindowsVideo;

impl VideoBackend for WindowsVideo {
    fn cameras(&self) -> Vec<Source> {
        capture::cameras()
    }
    fn open(&self, source: &Source, want: Quality, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<Box<dyn Capturing>, CaptureError> {
        capture::open(source, want, on_frame).map(|h| Box::new(h) as Box<dyn Capturing>)
    }
    fn encoder(&self, codec: Codec, width: u32, height: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>> {
        codec::encoder(codec, width, height, fps, bps)
    }
    fn fallback_encoder(&self, codec: Codec, width: u32, height: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>> {
        codec::fallback_encoder(codec, width, height, fps, bps)
    }
    fn hardware_encoder(&self, codec: Codec, width: u32, height: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>> {
        codec::hardware_only_encoder(codec, width, height, fps, bps)
    }
    fn decoder(&self, codec: Codec) -> Option<Box<dyn Decoder>> {
        codec::decoder(codec)
    }
    fn software_decoder(&self, codec: Codec) -> Option<Box<dyn Decoder>> {
        codec::software_decoder_for(codec)
    }
    fn codecs(&self) -> (Vec<Codec>, Vec<Codec>) {
        (codec::supported_encoders(), codec::supported_decoders())
    }
    fn share_sound(&self, source: &Source) -> Option<Arc<dyn AudioBackend>> {
        capture::sound::ShareSound::for_source(source).map(|s| Arc::new(s) as Arc<dyn AudioBackend>)
    }
}

/// Réglage « Recevoir la vidéo en VP9 et AV1 » (`[voix] codecs_vp9_av1`),
/// lu à l'ouverture de chaque connexion vocale.
static EXTRA_CODECS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows décode VP9 ou AV1 sur cet ordinateur (premier appel : une
/// énumération des décodeurs, quelques millisecondes).
pub fn extra_codecs_available() -> bool {
    codec::supported_decoders().iter().any(|c| matches!(c, Codec::Vp9 | Codec::Av1))
}

/// Pose le réglage ; il vaut pour les appels et les directs ouverts ensuite.
pub fn set_extra_codecs(on: bool) {
    EXTRA_CODECS.store(on, Relaxed);
}

/// Réglages de la connexion vocale : les codecs vidéo proposés sont ceux du
/// moteur vidéo (VP8 quand Windows en a un ; VP9 et AV1 en réception si le
/// réglage le demande) ; une liste vide reste « pas de vidéo ».
pub(super) fn voice_config(opts: &super::Options) -> VoiceConfig {
    let mut c = opts.voice.clone();
    if !c.video_codecs.is_empty() {
        let (enc, mut dec) = opts.video.codecs();
        if !EXTRA_CODECS.load(Relaxed) {
            dec.retain(|c| !matches!(c, Codec::Vp9 | Codec::Av1));
        }
        c.video_codecs = crate::net::voice::video::offers(&enc, &dec);
    }
    c
}

/// Vers l'interface (et son réveil), depuis n'importe quel fil.
pub(super) type Report = Arc<dyn Fn(VideoUp) + Send + Sync>;

/// Source d'après son identifiant (`screen:`, `window:`, `camera:`).
pub fn source_of(id: &str) -> Option<Source> {
    let kind = [("screen:", SourceKind::Screen), ("window:", SourceKind::Window), ("camera:", SourceKind::Camera)].into_iter().find(|(p, _)| id.starts_with(p))?.1;
    Some(Source { id: id.to_string(), name: String::new(), kind })
}

/// Texte d'une erreur de capture, dans la langue de l'interface.
pub(super) fn capture_text(e: &CaptureError) -> String {
    let lang = crate::i18n::language();
    match e {
        CaptureError::CameraDenied => st::ERR_CAMERA_PRIVACY.get(lang).to_string(),
        CaptureError::ScreenDenied => st::ERR_SCREEN_PRIVACY.get(lang).to_string(),
        CaptureError::NotFound => st::ERR_GONE.get(lang).to_string(),
        CaptureError::Unsupported => st::ERR_UNSUPPORTED.get(lang).to_string(),
        CaptureError::Backend(m) => sf::capture_error(lang, m),
    }
}

/// Définitions essayées, de la plus grande à la plus petite : quand la carte
/// graphique en refuse une, on passe à la suivante.
const LEVELS: [(u32, u32); 7] = [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720), (960, 540), (640, 360), (320, 180)];

/// Palier de départ pour la qualité demandée (« Source » : le plus grand).
fn first_level(q: Quality) -> usize {
    if q.is_source() {
        return 0;
    }
    LEVELS.iter().position(|(w, h)| *w <= q.width.max(320) && *h <= q.height.max(180)).unwrap_or(LEVELS.len() - 1)
}

/// Taille d'encodage d'une image `w`×`h` au palier `level` : jamais agrandie, côtés pairs.
fn level_size(w: u32, h: u32, level: usize) -> (u32, u32) {
    let (lw, lh) = LEVELS[level.min(LEVELS.len() - 1)];
    capture::fit(w, h, Quality { width: lw, height: lh, fps: 30 })
}

/// Débit visé : environ 0,08 bit par pixel pour un écran (texte net),
/// 0,05 pour une caméra, borné.
pub fn bitrate(width: u32, height: u32, fps: u32, screen: bool) -> u32 {
    let px = u64::from(width) * u64::from(height) * u64::from(fps.max(1));
    // Partage au-delà de 30 images/s : le plafond monte, sinon chaque image
    // aurait moitié moins de bits. Il monte aussi avec la définition : à
    // 8 Mb/s, un partage en 4K n'avait qu'un quart des bits par pixel d'un
    // partage en 1080p et sortait très pixélisé (constaté par l'utilisateur,
    // 0.1.25). Jamais au-delà de ce qui est annoncé à Discord (`max_bitrate`).
    let area = u64::from(width) * u64::from(height);
    let screen_max = match (area > 2560 * 1440, area > 1920 * 1080, fps > 30) {
        (true, _, true) => 18_000_000,
        (true, _, false) => 14_000_000,
        (false, true, true) => 12_000_000,
        (false, true, false) => 10_000_000,
        (false, false, true) => 8_000_000,
        (false, false, false) => 6_000_000,
    };
    let (num, max) = if screen { (8, screen_max) } else { (5, 2_500_000) };
    (px * num / 100).clamp(150_000, max) as u32
}

/// Débit à régler sur l'encodeur pour qu'il produise vraiment `base` quand
/// la chaîne ne tient que `real` images par seconde au lieu de `fps`.
/// L'encodeur répartit son débit sur `fps` images : à 30 images réelles
/// pour 60 annoncées, un partage en 4K ne sortait que la moitié du débit
/// visé, d'où une image pixélisée (constaté par l'utilisateur, 0.1.29).
/// Seulement quand la chaîne est en retard (`behind`) : un écran immobile
/// donne peu d'images sans manquer de débit. Jamais plus du double.
fn tuned_bitrate(base: u32, fps: u32, real: u32, behind: bool) -> u32 {
    if !behind || real == 0 || real >= fps {
        return base;
    }
    (u64::from(base) * u64::from(fps) / u64::from(real)).min(u64::from(base) * 2) as u32
}

/// Écart de taille, en pixels par côté, sous lequel l'encodeur ouvert est
/// gardé. Une fenêtre partagée dont la taille bouge d'un ou deux pixels
/// faisait rouvrir l'encodeur à chaque fois (journal d'un partage en 0.1.50 :
/// 1920×1078 et 1920×1080 en alternance, neuf fois en cinq minutes, jusqu'à
/// quatre fois en six secondes). Chaque réouverture coûte une image clé, une
/// définition réannoncée et une fraction de seconde sans image chez ceux qui
/// regardent (55 à 67 images parties au lieu de 78 sur ces deux secondes).
const SIZE_SLACK: u32 = 8;

/// Deux tailles assez proches pour le même encodeur.
fn close_enough(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0.abs_diff(b.0) <= SIZE_SLACK && a.1.abs_diff(b.1) <= SIZE_SLACK
}

/// Plan de `sw`×`sh` (pixels de `px` octets) recadré ou bordé sur place à
/// `dw`×`dh`, ancré en haut à gauche : colonnes et lignes en trop coupées,
/// celles qui manquent répètent le bord.
fn reframe_plane(v: &mut Vec<u8>, (sw, sh): (usize, usize), (dw, dh): (usize, usize), px: usize) -> bool {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || v.len() < sw * sh * px {
        return false;
    }
    let need = dw * dh * px;
    // Au plus juste : un tampon d'image doublé par `Vec` coûterait huit mégaoctets de trop en 1080p.
    v.reserve_exact(need.saturating_sub(v.len()));
    let rows = sh.min(dh);
    if dw < sw {
        // Lignes resserrées vers l'avant.
        for y in 1..rows {
            v.copy_within(y * sw * px..(y * sw + dw) * px, y * dw * px);
        }
        v.truncate(rows * dw * px);
    } else if dw > sw {
        // Lignes écartées depuis la dernière, leur dernier pixel répété.
        v.resize(rows * dw * px, 0);
        for y in (0..rows).rev() {
            v.copy_within(y * sw * px..(y + 1) * sw * px, y * dw * px);
            for x in sw..dw {
                v.copy_within((y * dw + sw - 1) * px..(y * dw + sw) * px, (y * dw + x) * px);
            }
        }
    } else {
        v.truncate(rows * dw * px);
    }
    for _ in rows..dh {
        v.extend_from_within((rows - 1) * dw * px..rows * dw * px);
    }
    true
}

/// Image recadrée ou bordée à `w`×`h` sans remise à l'échelle : pour un écart
/// de quelques pixels, le texte reste net et rien n'est recalculé.
fn reframed(mut f: Frame, w: u32, h: u32) -> Option<Frame> {
    let (src, dst) = ((f.width as usize, f.height as usize), (w as usize, h as usize));
    let half = |(w, h): (usize, usize)| (w.div_ceil(2), h.div_ceil(2));
    let ok = match &mut f.data {
        FrameData::Bgra(b) => reframe_plane(b, src, dst, 4),
        FrameData::I420 { y, u, v } => reframe_plane(y, src, dst, 1) && reframe_plane(u, half(src), half(dst), 1) && reframe_plane(v, half(src), half(dst), 1),
        // Chrominance entrelacée : deux octets par point.
        FrameData::Nv12 { y, uv } => reframe_plane(y, src, dst, 1) && reframe_plane(uv, half(src), half(dst), 2),
    };
    ok.then_some(Frame { width: w, height: h, pts_us: f.pts_us, data: f.data })
}

/// Colonnes et lignes source de chaque point d'un plan réduit au plus proche
/// voisin, refaites seulement quand les tailles changent (une division par
/// point et par image, c'était 1,4 million de divisions pour une caméra en 1080p).
#[derive(Default)]
struct Picks {
    /// (largeur source, hauteur source, largeur de sortie, hauteur de sortie).
    key: (usize, usize, usize, usize),
    /// Colonne source de chaque colonne de sortie.
    xs: Vec<u32>,
    /// Début de la ligne source de chaque ligne de sortie.
    rows: Vec<usize>,
}

impl Picks {
    fn prepare(&mut self, (sw, sh): (usize, usize), (dw, dh): (usize, usize)) {
        if self.key != (sw, sh, dw, dh) || self.xs.len() != dw || self.rows.len() != dh {
            self.xs.clear();
            self.xs.extend((0..dw).map(|ox| (ox * sw / dw) as u32));
            self.rows.clear();
            self.rows.extend((0..dh).map(|oy| (oy * sh / dh) * sw));
            self.key = (sw, sh, dw, dh);
        }
    }

    /// Plan de `src` (pixels de `N` octets) mis à la taille de sortie, écrit dans `out`
    /// (un tampon recyclé : rien n'est alloué d'une image à l'autre).
    fn plane<const N: usize>(&mut self, src: &[u8], from: (usize, usize), to: (usize, usize), out: &mut Vec<u8>) -> Option<()> {
        if from.0 == 0 || from.1 == 0 || to.0 == 0 || to.1 == 0 || src.len() < from.0 * from.1 * N {
            return None;
        }
        self.prepare(from, to);
        out.clear();
        out.reserve_exact(to.0 * to.1 * N);
        for &row in &self.rows {
            let line = &src[row * N..(row + from.0) * N];
            for &x in &self.xs {
                let x = x as usize * N;
                out.extend_from_slice(&line[x..x + N]);
            }
        }
        Some(())
    }
}

/// Réduction des images du fil d'envoi : tables gardées d'une image à l'autre.
#[derive(Default)]
struct Reducer {
    luma: Picks,
    chroma: Picks,
}

/// Image mise à `w`×`h` : moyenne de zone pour le BGRA (une seule réduction,
/// dans un tampon de la réserve), plus proche voisin par tables pour la
/// caméra (NV12, I420) ; à quelques pixels près, seulement recadrée
/// ([`reframed`]). Les tampons de l'image source sont rendus à la réserve de la capture.
fn scaled(f: Frame, w: u32, h: u32, reducer: &mut Reducer) -> Option<Frame> {
    if (f.width, f.height) == (w, h) {
        return Some(f);
    }
    if close_enough((f.width, f.height), (w, h)) {
        return reframed(f, w, h);
    }
    let (sw, sh, dw, dh) = (f.width as usize, f.height as usize, w as usize, h as usize);
    let (scw, sch, dcw, dch) = (sw.div_ceil(2), sh.div_ceil(2), dw.div_ceil(2), dh.div_ceil(2));
    let data = match &f.data {
        FrameData::Bgra(b) => {
            let mut out = capture::spare(4 * dw * dh);
            if !crate::video::capture::pixels::scale_bgra(b, f.width, f.height, 4 * sw, w, h, &mut out) {
                capture::recycle(Frame { width: w, height: h, pts_us: 0, data: FrameData::Bgra(out) });
                return None;
            }
            FrameData::Bgra(out)
        }
        FrameData::I420 { y, u, v } => {
            let (mut oy, mut ou, mut ov) = (capture::spare(dw * dh), capture::spare(dcw * dch), capture::spare(dcw * dch));
            let done = reducer.luma.plane::<1>(y, (sw, sh), (dw, dh), &mut oy).is_some()
                && reducer.chroma.plane::<1>(u, (scw, sch), (dcw, dch), &mut ou).is_some()
                && reducer.chroma.plane::<1>(v, (scw, sch), (dcw, dch), &mut ov).is_some();
            if !done {
                capture::recycle(Frame { width: w, height: h, pts_us: 0, data: FrameData::I420 { y: oy, u: ou, v: ov } });
                return None;
            }
            FrameData::I420 { y: oy, u: ou, v: ov }
        }
        FrameData::Nv12 { y, uv } => {
            let (mut oy, mut ouv) = (capture::spare(dw * dh), capture::spare(2 * dcw * dch));
            let done = reducer.luma.plane::<1>(y, (sw, sh), (dw, dh), &mut oy).is_some() && reducer.chroma.plane::<2>(uv, (scw, sch), (dcw, dch), &mut ouv).is_some();
            if !done {
                capture::recycle(Frame { width: w, height: h, pts_us: 0, data: FrameData::Nv12 { y: oy, uv: ouv } });
                return None;
            }
            FrameData::Nv12 { y: oy, uv: ouv }
        }
    };
    let pts_us = f.pts_us;
    capture::recycle(f);
    Some(Frame { width: w, height: h, pts_us, data })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Boîte aux lettres entre la capture et l'encodeur : seule la dernière
/// image compte (un encodeur en retard saute des images, il ne les empile pas).
#[derive(Default)]
struct Slot {
    frame: Option<Frame>,
    keyframe: bool,
    /// Nouveau codec d'envoi négocié, pas encore pris par l'encodeur.
    codec: Option<Codec>,
    stop: bool,
    /// Image clé servie sans attendre [`MIN_KEY_GAP`] : l'envoi vient de redevenir possible.
    urgent: bool,
    /// Trou d'envoi (pas de clé de bout en bout) : l'encodeur n'est plus nourri.
    held: bool,
    /// Images livrées par la capture depuis le début de cette vidéo.
    delivered: u32,
    /// Autre source ou autre qualité demandée en cours de direct, pas encore prise par le fil d'envoi.
    switch: Option<(String, Quality)>,
    /// Résultat de l'ouverture de la nouvelle source (voir [`open_candidate`]), à adopter ou à signaler.
    switched: Option<Result<Candidate, String>>,
}

#[derive(Default)]
struct Mailbox {
    slot: Mutex<Slot>,
    ready: Condvar,
    /// Paquets redemandés par ceux qui regardent depuis la dernière mesure.
    nacked: std::sync::atomic::AtomicU32,
}

/// Ce que montre et envoie une vidéo à émettre.
pub(super) struct SendCfg {
    pub backend: Arc<dyn VideoBackend>,
    /// `None` : la première caméra.
    pub source: Option<String>,
    pub quality: Quality,
    /// Partage d'écran (débit plus élevé, op 12 de type `screen` côté connexion).
    pub screen: bool,
    /// Codec négocié (H.264 tant que la connexion n'a rien dit d'autre).
    pub codec: Codec,
    /// Tuile de l'aperçu local.
    pub tile: Tile,
    pub sink: VideoSink,
    pub net: tmpsc::Sender<VoiceCtl>,
    /// Où dire la taille à annoncer (op 12) : la tâche qui possède cette vidéo
    /// la relaie, ou non si elle a changé de vidéo entre-temps. `None` : le fil
    /// l'envoie lui-même à la connexion (directs, où rien ne la coupe en cours de route).
    pub announce: Option<tmpsc::UnboundedSender<Announce>>,
    pub report: Report,
    /// Comment annoncer un échec qui arrête tout (caméra éteinte, partage arrêté).
    pub fail: fn(String) -> VideoUp,
}

/// Taille et cadence d'une vidéo émise, à annoncer à la connexion (op 12),
/// avec le numéro du [`Sending`] qui la dit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Announce {
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// Numéros donnés aux vidéos émises, dans l'ordre de leur départ.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Une vidéo émise (caméra ou partage) ; tout s'arrête quand on la lâche.
pub(super) struct Sending {
    mail: Arc<Mailbox>,
    generation: u64,
}

impl Sending {
    pub fn start(cfg: SendCfg) -> Sending {
        #[cfg(test)]
        capture::hold_spares();
        let mail = Arc::new(Mailbox { slot: Mutex::new(Slot { keyframe: true, ..Default::default() }), ready: Condvar::new(), nacked: Default::default() });
        let m = mail.clone();
        let report = cfg.report.clone();
        let fail = cfg.fail;
        let generation = GENERATION.fetch_add(1, Relaxed);
        // Compté avant le lancement, relâché quand le fil a rendu son encodeur : la sortie de l'application l'attend.
        let counted = super::teardown::Thread::start();
        let spawned = std::thread::Builder::new().name("ferrocord-video-envoi".into()).spawn(move || {
            let _counted = counted;
            send_thread(cfg, m, generation);
        });
        if let Err(e) = spawned {
            report(fail(vf::video_error(crate::i18n::language(), e)));
        }
        Sending { mail, generation }
    }

    /// Numéro de cette vidéo, porté par ses [`Announce`].
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Image clé demandée (PLI, FIR) : la prochaine image en sera une.
    pub fn keyframe(&self) {
        lock(&self.mail.slot).keyframe = true;
        // Écran immobile : le fil d'envoi attend une image qui ne viendra pas.
        self.mail.ready.notify_one();
    }

    /// Image clé tout de suite, sans attendre l'écart minimal entre deux images clés.
    pub fn keyframe_now(&self) {
        let mut s = lock(&self.mail.slot);
        s.keyframe = true;
        s.urgent = true;
        drop(s);
        self.mail.ready.notify_one();
    }

    /// Trou d'envoi : plus rien de ce qui serait encodé ne peut partir (clé de
    /// bout en bout absente). `true` : l'encodeur n'est plus nourri (la capture
    /// et l'aperçu continuent). `false` : l'envoi reprend sur une image clé
    /// servie tout de suite.
    pub fn hold(&self, on: bool) {
        let mut s = lock(&self.mail.slot);
        s.held = on;
        if !on {
            s.keyframe = true;
            s.urgent = true;
        }
        drop(s);
        self.mail.ready.notify_one();
    }

    /// Ceux qui regardent ont redemandé `packets` paquets perdus.
    pub fn lost(&self, packets: u32) {
        self.mail.nacked.fetch_add(packets, Relaxed);
    }

    /// La connexion a négocié un autre codec : l'encodeur change à l'image suivante.
    pub fn set_codec(&self, codec: Codec) {
        lock(&self.mail.slot).codec = Some(codec);
    }

    /// Autre source ou autre qualité sans couper le direct : la nouvelle
    /// capture s'ouvre à côté de l'ancienne, qui continue d'alimenter
    /// l'encodeur jusqu'à la première image de la nouvelle ; la bascule garde
    /// l'horloge et demande une image clé : ceux qui regardent ne voient
    /// passer qu'une image clé, pas une fin de direct. Si la nouvelle source
    /// échoue, l'ancienne continue et un message le dit.
    pub fn switch(&self, source_id: &str, quality: Quality) {
        lock(&self.mail.slot).switch = Some((source_id.to_string(), quality));
        self.mail.ready.notify_one();
    }
}

/// Attente de la première image d'une nouvelle source avant d'y renoncer.
#[cfg(not(test))]
const SWITCH_WAIT: Duration = Duration::from_secs(3);
#[cfg(test)]
const SWITCH_WAIT: Duration = Duration::from_millis(600);

/// Où vont les images d'une capture ouverte pour une bascule : gardées (la
/// dernière seule) tant que l'ancienne source sert encore, puis droit dans la
/// boîte aux lettres une fois la bascule faite.
enum Gate {
    Holding(Option<Frame>),
    Live,
}

struct SwitchGate {
    state: Mutex<Gate>,
    ready: Condvar,
}

impl SwitchGate {
    /// La capture passe en service : rend la dernière image gardée.
    fn go_live(&self) -> Option<Frame> {
        match std::mem::replace(&mut *lock(&self.state), Gate::Live) {
            Gate::Holding(f) => f,
            Gate::Live => None,
        }
    }
}

/// Nouvelle capture prête à prendre le relais : sa première image est arrivée.
struct Candidate {
    source: Source,
    quality: Quality,
    capture: Box<dyn Capturing>,
    gate: Arc<SwitchGate>,
}

/// Ouvre la nouvelle source et attend sa première image ([`SWITCH_WAIT`] au
/// plus), sur un fil à part : le fil d'envoi continue d'encoder l'ancienne.
/// `live` est le rappel normal de la capture, appelé une fois la bascule faite.
fn open_candidate(backend: &dyn VideoBackend, source: Source, quality: Quality, mut live: Box<dyn FnMut(Frame) + Send>) -> Result<Candidate, String> {
    let lang = crate::i18n::language();
    let gate = Arc::new(SwitchGate { state: Mutex::new(Gate::Holding(None)), ready: Condvar::new() });
    let g = gate.clone();
    let on_frame: Box<dyn FnMut(Frame) + Send> = Box::new(move |f| {
        let mut st = lock(&g.state);
        match &mut *st {
            Gate::Holding(held) => {
                if let Some(old) = held.replace(f) {
                    capture::recycle(old);
                }
                drop(st);
                g.ready.notify_all();
            }
            Gate::Live => {
                drop(st);
                live(f);
            }
        }
    });
    let capture = backend.open(&source, quality, on_frame).map_err(|e| capture_text(&e))?;
    let deadline = Instant::now() + SWITCH_WAIT;
    let mut st = lock(&gate.state);
    loop {
        if matches!(&*st, Gate::Holding(Some(_))) {
            drop(st);
            return Ok(Candidate { source, quality, capture, gate });
        }
        if capture.ended() {
            return Err(vt::SOURCE_ENDED.get(lang).to_string());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(vt::SWITCH_SILENT.get(lang).to_string());
        }
        st = gate.ready.wait_timeout(st, left.min(Duration::from_millis(100))).unwrap_or_else(PoisonError::into_inner).0;
    }
}

/// Délai avant le premier aperçu envoyé d'un partage : la première image n'est
/// souvent pas représentative (fenêtre qui s'ouvre, écran noir).
const PREVIEW_FIRST: Duration = Duration::from_secs(10);
/// Écart entre deux aperçus envoyés (règle 1.2.5 : un aperçu toutes les 5 minutes environ).
const PREVIEW_EVERY: Duration = Duration::from_secs(300);
/// Boîte de l'aperçu envoyé, et qualité de son JPEG.
const PREVIEW_BOX: (u32, u32) = (640, 360);
const PREVIEW_QUALITY: u8 = 70;

/// Minuterie des aperçus d'un partage : pure, sans fil ni horloge interne.
struct PreviewClock {
    next: Instant,
}

impl PreviewClock {
    fn new(start: Instant) -> Self {
        PreviewClock { next: start + PREVIEW_FIRST }
    }

    /// Un aperçu est-il à envoyer maintenant ? Oui une fois par échéance ; la suivante est 5 minutes plus loin.
    fn due(&mut self, now: Instant) -> bool {
        let due = now >= self.next;
        if due {
            self.next = now + PREVIEW_EVERY;
        }
        due
    }
}

/// Image JPEG (au plus [`PREVIEW_BOX`], proportions gardées) tirée d'une image
/// encodée, pour l'aperçu du direct. `None` si l'image est incohérente.
fn preview_jpeg(f: &Frame) -> Option<Vec<u8>> {
    use crate::video::convert;
    let mut rgba = Vec::new();
    convert::frame_to_rgba(f, &mut rgba).ok()?;
    let (dw, dh) = convert::fit_within(f.width, f.height, PREVIEW_BOX.0, PREVIEW_BOX.1);
    let mut small = Vec::new();
    convert::Scaler::new().scale_rgba(&rgba, f.width as usize, f.height as usize, &mut small, dw as usize, dh as usize).ok()?;
    let rgb: Vec<u8> = small.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, PREVIEW_QUALITY).encode(&rgb, dw, dh, image::ExtendedColorType::Rgb8).ok()?;
    Some(out)
}

/// Fabrique l'aperçu sur un fil à part (conversion et JPEG : quelques
/// millisecondes, jamais sur le fil d'envoi) et le remet à l'interface.
fn spawn_preview(frame: Frame, report: Report) {
    let _ = std::thread::Builder::new().name("ferrocord-apercu-direct".into()).spawn(move || {
        if let Some(jpeg) = preview_jpeg(&frame) {
            report(VideoUp::PreviewImage(jpeg));
        }
    });
}

/// Lance l'ouverture de la nouvelle source sur son fil ; son résultat arrive
/// dans `slot.switched`. Erreur : identifiant inconnu, ou fil qui n'a pas pu partir.
fn spawn_switch(backend: Arc<dyn VideoBackend>, mail: Arc<Mailbox>, id: &str, quality: Quality, live: Box<dyn FnMut(Frame) + Send>) -> Result<(), String> {
    let source = source_of(id).ok_or_else(|| vt::ERR_UNKNOWN_SOURCE.get(crate::i18n::language()).to_string())?;
    std::thread::Builder::new()
        .name("ferrocord-video-bascule".into())
        .spawn(move || {
            let result = open_candidate(backend.as_ref(), source, quality, live);
            let mut s = lock(&mail.slot);
            if s.stop {
                drop(s);
                drop(result);
                return;
            }
            s.switched = Some(result);
            drop(s);
            mail.ready.notify_one();
        })
        .map(drop)
        .map_err(|e| e.to_string())
}

impl Drop for Sending {
    fn drop(&mut self) {
        lock(&self.mail.slot).stop = true;
        self.mail.ready.notify_all();
    }
}

/// Encodeur en service et le palier où il tient.
struct Enc {
    codec: Codec,
    level: usize,
    size: (u32, u32),
    enc: Option<Box<dyn Encoder>>,
    /// L'encodeur ordinaire a échoué à l'envoi : le repli logiciel sert
    /// jusqu'à la fin de cette vidéo.
    fallback: bool,
    /// Images données de suite à l'encodeur sans qu'il rende rien.
    dry: u32,
    /// Pannes de suite de l'encodeur ordinaire, avant le repli.
    errors: u32,
    /// Palier déjà annoncé à l'écran : une réduction après une panne à
    /// l'envoi se dit comme une définition refusée à l'ouverture.
    told: usize,
    /// Dernière panne à l'envoi : dite avec la définition réduite (sans elle,
    /// « la carte graphique refuse » ne disait pas pourquoi, 0.1.31).
    why: Option<String>,
    /// Repli logiciel pris sans panne (l'encodeur de la carte graphique ne
    /// s'est pas ouvert) : quand il faut réessayer le matériel, et combien de
    /// fois c'est déjà arrivé.
    soft_retry: Option<(Instant, u32)>,
    /// Palier à retrouver si le matériel revient (avant que le repli le baisse).
    restore: usize,
}

impl Enc {
    fn new(codec: Codec, level: usize) -> Enc {
        Enc { codec, level, size: (0, 0), enc: None, fallback: false, dry: 0, errors: 0, told: level, why: None, soft_retry: None, restore: level }
    }
}

/// Attente avant de rouvrir l'encodeur de la carte graphique quand
/// l'encodeur logiciel sert faute d'avoir pu l'ouvrir : 30 secondes d'abord,
/// puis deux minutes à chaque nouvel essai (qui rouvre un encodeur sur le fil
/// d'envoi : pas plus souvent).
fn soft_retry_delay(tries: u32) -> Duration {
    if cfg!(test) {
        return Duration::from_millis(150 * u64::from(tries + 1));
    }
    if tries == 0 { Duration::from_secs(30) } else { Duration::from_secs(120) }
}

/// Pannes de suite de l'encodeur ordinaire avant le repli logiciel : à la
/// première, il est rouvert (une panne passagère de la carte graphique ne
/// condamne plus tout le partage à l'encodeur logiciel, cinq à dix fois
/// plus lent).
const HARD_ERRORS: u32 = 2;

/// Palier le plus grand tenu par l'encodeur logiciel : 1280×720. Mesuré
/// sur la machine de l'utilisateur (0.1.24) : 44 ms par image en 1080p,
/// 61 ms en 1440p, soit 16 à 22 images par seconde, contre 6 à 11 ms pour
/// l'encodeur de la carte graphique.
const SOFT_LEVEL: usize = 3;

/// Secondes pendant lesquelles la dernière image est redonnée à l'encodeur
/// quand la source ne bouge plus. La capture ne livre une image que si
/// l'écran change : sans cela, l'encodeur restait sur la dernière, encodée
/// avec le budget d'un soixantième de seconde, et un écran immobile (texte)
/// restait flou chez ceux qui regardent (constaté par l'utilisateur,
/// 0.1.30). Mesuré en 4K à 18 Mb/s sur une page de texte : 23,8 dB sans
/// rien redonner, 31,6 dB après 40 images redonnées. Ensuite, une par
/// seconde.
const REFINE_SECS: u32 = 2;

/// Silence de la source avant que sa dernière image soit redonnée à
/// l'encodeur. La minuterie partait une période après la dernière image :
/// la capture en livre une à peine plus tard (16,74 ms sur un écran à 239 Hz
/// pour une période de 16,67 ms ; 14 ou 21 ms à 143 Hz) et la minuterie
/// gagnait la course une fois sur quatre. Journal de partages en 1080p à
/// 60 images/s (0.1.50) : 78 images parties par seconde au lieu de 60, donc
/// 10,4 Mb/s pour 8 visés (l'encodeur compte son débit par image), et
/// l'image suivante de la capture retardée du temps d'encoder le doublon,
/// d'où un mouvement irrégulier chez ceux qui regardent. Une source qui
/// bouge livre bien avant ce délai ; une source immobile n'y perd qu'un
/// dixième de seconde avant d'être affinée.
const STILL_AFTER: Duration = Duration::from_millis(100);

/// Écart minimal entre deux relevés du garde-fou d'une caméra muette (et attente
/// d'une première image). 100 ms pendant les essais.
#[cfg(not(test))]
const STALL_TICK: Duration = Duration::from_secs(1);
#[cfg(test)]
const STALL_TICK: Duration = Duration::from_millis(100);

/// Un relevé qui arrive plus de 3 s après le précédent ne compte pas, il
/// réarme : fil d'envoi privé de processeur ou bloqué, veille.
const STALL_GAP: Duration = Duration::from_secs(3);

/// Relevés de suite sans aucune image avant d'agir (environ 5 s).
const STALL_TICKS: u32 = 5;

/// Au plus une réouverture par minute : un second blocage dans la minute
/// éteint la caméra.
const REOPEN_SPACING: Duration = Duration::from_secs(60);

/// Ce que décide le garde-fou d'une caméra.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum StallVerdict {
    Fine,
    Reopen,
    GiveUp,
}

/// Garde-fou d'une caméra qui cesse de livrer des images sans signaler
/// d'erreur : pure, sans fil ni horloge interne.
struct Stall {
    /// Images livrées au dernier relevé.
    seen: u32,
    /// Relevés de suite sans image nouvelle.
    quiet: u32,
    /// Moment du dernier relevé.
    tick: Instant,
    /// Moment de la dernière réouverture décidée.
    reopened_at: Option<Instant>,
}

impl Stall {
    fn new(now: Instant, delivered: u32) -> Self {
        Stall { seen: delivered, quiet: 0, tick: now, reopened_at: None }
    }

    fn rearm(&mut self, now: Instant, delivered: u32) {
        self.seen = delivered;
        self.quiet = 0;
        self.tick = now;
    }

    fn check(&mut self, now: Instant, delivered: u32) -> StallVerdict {
        let since = now.saturating_duration_since(self.tick);
        if since < STALL_TICK {
            return StallVerdict::Fine;
        }
        if delivered != self.seen || since > STALL_GAP {
            self.rearm(now, delivered);
            return StallVerdict::Fine;
        }
        self.tick = now;
        self.quiet += 1;
        if self.quiet < STALL_TICKS {
            return StallVerdict::Fine;
        }
        self.quiet = 0;
        if self.reopened_at.is_some_and(|t| now.saturating_duration_since(t) < REOPEN_SPACING) {
            return StallVerdict::GiveUp;
        }
        self.reopened_at = Some(now);
        StallVerdict::Reopen
    }
}

/// Ferme la capture puis en ouvre une neuve. Jamais appelée verrou du slot
/// tenu : le rappel de la capture le prend.
fn reopen(capture: Box<dyn Capturing>, cfg: &SendCfg, quality: Quality, source: &Source, make: &dyn Fn() -> Box<dyn FnMut(Frame) + Send>) -> Result<Box<dyn Capturing>, CaptureError> {
    drop(capture);
    cfg.backend.open(source, quality, make())
}

/// Attente, depuis la dernière image donnée à l'encodeur, avant de lui
/// redonner la même : `repeats` déjà redonnées, `key` si une image clé est
/// demandée (servie sans attendre, même si rien ne bouge).
fn repeat_wait(period: Duration, fps: u32, repeats: u32, key: bool) -> Duration {
    if key {
        period
    } else if repeats == 0 {
        (period * 4).max(STILL_AFTER)
    } else if repeats < fps * REFINE_SECS {
        period
    } else {
        Duration::from_secs(1)
    }
}

/// Écart minimal entre deux images clés demandées. Chaque spectateur qui
/// perd des paquets en redemande une ; servies une à une, sans limite, ces
/// images de plus d'un mégaoctet en 4K engorgeaient encore la liaison, les
/// pertes continuaient et le direct restait figé chez ceux qui regardent
/// jusqu'à ce qu'il soit relancé (constaté par l'utilisateur, 0.1.33 ; cause
/// supposée, non vérifiée sur une liaison réelle).
const MIN_KEY_GAP: Duration = Duration::from_secs(1);

/// Instant où la dernière image donnée à l'encodeur est redonnée. Une image
/// clé demandée trop tôt est différée : elle attend l'écart minimal depuis la
/// précédente (`last_key`) au lieu de faire repartir la minuterie d'une période,
/// ce qui redonnait la même image à chaque période, doublons que la capture
/// aurait dû seuls fournir, jusqu'à la seconde écoulée. `urgent` : l'écart ne
/// compte pas (l'envoi vient de redevenir possible).
fn repeat_due(last: Instant, last_key: Option<Instant>, period: Duration, fps: u32, repeats: u32, key: bool, urgent: bool) -> Instant {
    let due = last + repeat_wait(period, fps, repeats, key);
    match last_key {
        Some(k) if key && !urgent => due.max(k + MIN_KEY_GAP),
        _ => due,
    }
}

/// Mesures de suite (de [`STATS_EVERY_MS`]) où la cadence reste sous les trois
/// quarts de la cadence visée, sans image redonnée, avant d'en tenir compte.
const SLOW_RUNS: u32 = 2;

/// Un réglage du débit dû à la cadence au plus toutes les 6 secondes : Quick
/// Sync est rouvert à chaque changement de débit.
const TUNE_EVERY: Duration = Duration::from_secs(6);

/// Débit réglé d'après la cadence réellement produite.
///
/// Une source à 30 images/s partagée avec 60 visées ne sortait que la moitié
/// du débit voulu (journal : 4 021 kb/s pour 8 000, rapport de 0,50 sur 579
/// mesures) : l'encodeur répartit son débit sur `fps` images, et la chaîne
/// n'était pas « en retard » puisque aucune image de la capture n'était remplacée.
#[derive(Default)]
struct Tune {
    /// Mesures de suite à cadence basse et sans image redonnée.
    slow: u32,
    /// Dernier réglage dû à la cadence (ou son retrait).
    set_at: Option<Instant>,
    /// Le débit réglé est relevé d'après la cadence.
    boosted: bool,
}

impl Tune {
    /// Débit à régler après une mesure, ou `None` : rien à changer.
    /// `full` : débit plein, `cur` : débit réglé en ce moment, `base` : débit
    /// plein après les pertes du réseau, `redone_pct` : part des images
    /// données à l'encodeur qui étaient redonnées (écran immobile),
    /// `falling` : le réseau fait baisser le débit (jamais retardé).
    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, now: Instant, full: u32, cur: u32, base: u32, fps: u32, real: u32, behind: bool, redone_pct: u32, falling: bool) -> Option<u32> {
        // Peu d'images neuves mais aucune redonnée : la source ne va pas plus vite, et l'écran ne dort pas.
        let sparse = !behind && real > 0 && real * 4 < fps * 3 && redone_pct < 10;
        self.slow = if sparse { self.slow + 1 } else { 0 };
        let boost = self.slow >= SLOW_RUNS;
        let want = tuned_bitrate(base, fps, real, behind || boost);
        let slow_path = boost || self.boosted;
        let ok = if slow_path && !falling {
            // Écart de plus de 20 %, au plus un changement toutes les 6 s.
            cur.abs_diff(want) > cur / 5 && self.set_at.is_none_or(|t| now.saturating_duration_since(t) >= TUNE_EVERY)
        } else {
            cur.abs_diff(want) > full / 10
        };
        if !ok {
            return None;
        }
        if slow_path {
            self.set_at = Some(now);
        }
        self.boosted = boost;
        Some(want)
    }
}

/// Part du débit gardée d'après les pertes chez ceux qui regardent.
///
/// Journal d'un partage en 4K (0.1.46) : aucune perte pendant dix-sept
/// secondes entre 12 et 17 Mb/s, puis 51 à 100 % de paquets redemandés dès
/// que le débit touche 19 Mb/s ; l'image fige huit secondes, le temps de
/// trois baisses de 30 %. Une fois à 4,5 Mb/s, 1 % de pertes résiduelles
/// (ordinaires) empêchait toute remontée, et une remontée serait revenue
/// buter au même endroit. D'où :
/// - pertes lourdes (30 % et plus) : le débit est divisé par deux d'un coup ;
/// - le niveau qui a cassé est retenu : le débit reste un cinquième en
///   dessous ([`Pace::cap`]) pendant une minute, puis le plafond remonte
///   doucement ;
/// - jusqu'à 2 % de pertes, la liaison est tenue pour saine.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pace {
    /// Part du débit plein visée (0,25 à 1).
    pressure: f32,
    /// Part à ne pas dépasser : sous le dernier niveau qui a fait perdre des paquets.
    cap: f32,
    /// Mesures saines à attendre avant que le plafond remonte.
    held: u32,
    /// La dernière mesure était saine : les pertes qui suivent disent quel niveau casse.
    clean: bool,
}

/// Mesures (de [`STATS_EVERY_MS`]) pendant lesquelles le plafond reste où il est : une minute.
const CAP_HOLD: u32 = 30;

impl Pace {
    const FULL: Pace = Pace { pressure: 1.0, cap: 1.0, held: 0, clean: true };

    fn step(&mut self, lost_pct: u32) {
        match lost_pct {
            0..=2 => {
                if self.held > 0 {
                    self.held -= 1;
                } else {
                    self.cap = (self.cap * 1.05).min(1.0);
                }
                self.pressure = (self.pressure * 1.15).min(self.cap);
                self.clean = true;
            }
            3..=4 => {}
            _ => {
                // Premières pertes après une mesure saine : c'est ce niveau qui casse.
                // Les suivantes ne sont que la queue de l'engorgement.
                if self.clean {
                    self.cap = (self.pressure * 0.8).max(0.25);
                    self.held = CAP_HOLD;
                }
                self.clean = false;
                self.pressure = (self.pressure * if lost_pct >= 30 { 0.5 } else { 0.7 }).max(0.25);
            }
        }
    }
}

/// Intervalle entre deux mesures de ce que le partage envoie.
const STATS_EVERY_MS: u64 = 2000;

/// Images sans sortie avant de tenir l'encodeur ordinaire pour muet : il
/// s'ouvre et accepte les images mais ne rend rien, et ceux qui regardent
/// voient le direct charger sans fin (constaté par l'utilisateur, 0.1.12).
/// Un encodeur qui saute des images pour tenir son débit n'en saute jamais
/// autant de suite.
const DRY_FRAMES: u32 = 90;

fn send_thread(cfg: SendCfg, mail: Arc<Mailbox>, generation: u64) {
    let lang = crate::i18n::language();
    let fail = |why: String| (cfg.report)((cfg.fail)(why));
    let source = match &cfg.source {
        // Caméra choisie débranchée : la première de Windows la remplace.
        Some(id) => source_of(id).map(|s| {
            let list = if s.kind == SourceKind::Camera { cfg.backend.cameras() } else { Vec::new() };
            // Identifiant enregistré avant les caméras DirectShow (sans moteur) : lu comme Media Foundation.
            let wanted = capture::canonical_id(&s.id).into_owned();
            match list.iter().find(|c| c.id == wanted) {
                Some(found) => Source { id: found.id.clone(), ..s },
                None => list.into_iter().next().unwrap_or(s),
            }
        }),
        None => cfg.backend.cameras().into_iter().next(),
    };
    let Some(mut source) = source else {
        fail(vt::NO_CAMERA.get(lang).to_string());
        return;
    };
    let m = mail.clone();
    // Images de la capture remplacées avant d'avoir été encodées : la chaîne est en retard.
    let skipped = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let sk = skipped.clone();
    // Rappel de la capture ; refait pour la réouverture après une erreur graphique.
    let make_on_frame = move || -> Box<dyn FnMut(Frame) + Send> {
        let (m, sk) = (m.clone(), sk.clone());
        Box::new(move |f: Frame| {
            let mut s = lock(&m.slot);
            if !s.stop {
                // On compte ce que livre la capture, jamais ce que prend l'encodeur :
                // une pause de l'encodeur ne doit pas passer pour un blocage.
                s.delivered = s.delivered.wrapping_add(1);
                // Image pas encore prise par l'encodeur : remplacée, son tampon resservira.
                if let Some(old) = s.frame.replace(f) {
                    capture::recycle(old);
                    sk.fetch_add(1, Relaxed);
                }
                drop(s);
                m.ready.notify_one();
            }
        })
    };
    if lock(&mail.slot).stop {
        return;
    }
    // Qualité en service : elle change quand la source change en cours de direct.
    let mut quality = cfg.quality;
    let mut capture = match cfg.backend.open(&source, quality, make_on_frame()) {
        Ok(c) => c,
        Err(e) => {
            fail(capture_text(&e));
            return;
        }
    };
    // Fin du fil, quelle qu'en soit la raison : les tampons recyclés sont rendus.
    struct Spares;
    impl Drop for Spares {
        fn drop(&mut self) {
            capture::drop_spares();
        }
    }
    let _spares = Spares;
    let mut fps = quality.fps.clamp(1, 60);
    let mut enc = Enc::new(cfg.codec, first_level(quality));
    // Une bascule de source est en cours d'ouverture sur son fil, vers cette source et cette qualité.
    let mut switching: Option<(String, Quality)> = None;
    // Échec d'une bascule : l'ancienne source continue, et l'interface est priée d'y revenir
    // (bandeau, magasin, rôle du direct), sinon elle afficherait la source refusée.
    let switch_failed = |why: String, wanted: (String, Quality), kept: &Source, quality: Quality| {
        (cfg.report)(VideoUp::SwitchFailed { why: vf::switch_failed(lang, why), wanted, kept: (kept.id.clone(), quality) });
    };
    let mut reducer = Reducer::default();
    // Boîte d'encodage déjà dite à la capture (`None` : à redire, capture neuve).
    let mut told_box: Option<(u32, u32)> = None;
    let mut announced = None;
    // Mesure de ce qui part vraiment : (début, images, octets, images perdues).
    let mut seen = (Instant::now(), 0u32, 0u64, 0u32);
    // Débit réglé sur l'encodeur en service (`None` : celui de son ouverture).
    let mut tuned: Option<u32> = None;
    let mut tune = Tune::default();
    // Images données à l'encodeur depuis la dernière mesure, dont les redonnées.
    let (mut fed, mut redone) = (0u32, 0u32);
    // Part du débit de la mesure précédente : une baisse due au réseau n'attend pas.
    let mut last_pressure = 1.0f32;
    let mut period = Duration::from_micros(1_000_000 / u64::from(fps));
    // La capture a déjà été rouverte une fois après une erreur graphique.
    let mut reopened = false;
    // Décalage des horodatages de la capture rouverte : son horloge repart de zéro.
    let mut pts_shift = 0u64;
    // Recaler `pts_shift` sur la première vraie image après une réouverture.
    let mut rebase = false;
    // Garde-fou d'une caméra qui ne livre plus d'images.
    let mut camera = source.kind == SourceKind::Camera;
    let mut stall = Stall::new(Instant::now(), lock(&mail.slot).delivered);
    // Dire dans le journal que les images sont revenues après la réouverture.
    let mut resumed_note = false;
    // Dernière image donnée à l'encodeur, redonnée tant que la source ne bouge pas.
    let mut still: Option<Frame> = None;
    // Images redonnées depuis la dernière image de la capture.
    let mut repeats = 0u32;
    // Horodatage et moment de la dernière image donnée à l'encodeur.
    let mut last = (0u64, Instant::now());
    // Dernière image clé partie, et part du débit gardée (pertes du réseau).
    let mut last_key: Option<Instant> = None;
    let mut pace = Pace::FULL;
    // Pour le journal : (images clés, plus grosse image en octets, images sans sortie) de la mesure.
    let mut logged = (0u32, 0usize, 0u32);
    // Aperçu du direct (partage d'écran seulement).
    let mut preview_clock = PreviewClock::new(Instant::now());
    crate::sharelog::line(format_args!("partage : début, qualité {}x{} à {} images/s, écran : {}", quality.width, quality.height, quality.fps, cfg.screen));
    loop {
        // Une image de la capture, l'arrêt, ou la dernière image redonnée
        // (source immobile, ou image clé demandée alors que rien ne bouge).
        let (mut frame, mut key, mut urgent, repeat, held) = {
            let mut s = lock(&mail.slot);
            loop {
                if s.stop {
                    return;
                }
                if let Some(c) = s.codec.take().filter(|c| *c != enc.codec) {
                    enc = Enc::new(c, first_level(quality));
                }
                // Autre source ou autre qualité : la nouvelle capture est prête, ou a échoué.
                if let Some(done) = s.switched.take() {
                    drop(s);
                    let wanted = switching.take();
                    match done {
                        Ok(cand) => {
                            let Candidate { source: next, quality: q, capture: fresh, gate } = cand;
                            // L'ancienne capture se ferme sans le verrou du slot : son rappel le prend.
                            drop(std::mem::replace(&mut capture, fresh));
                            // L'ancienne capture est fermée : ce qui reste dans la boîte vient d'elle,
                            // avec une horloge qui n'est pas celle de la nouvelle. Elle est jetée, et
                            // la nouvelle passe en service sous le même verrou : sa première image
                            // prend la place, sans qu'aucune autre n'ait pu s'y glisser.
                            let mut sl = lock(&mail.slot);
                            if let Some(old) = sl.frame.take() {
                                capture::recycle(old);
                            }
                            if let Some(f) = gate.go_live() {
                                sl.delivered = sl.delivered.wrapping_add(1);
                                sl.frame = Some(f);
                                // La première image de la nouvelle source est une image clé, servie tout de suite.
                                sl.keyframe = true;
                                sl.urgent = true;
                            }
                            drop(sl);
                            crate::sharelog::line(format_args!("partage : bascule vers {} en {}x{} à {} images/s", next.id.split(':').next().unwrap_or(""), q.width, q.height, q.fps));
                            // L'encodeur est rouvert si la cadence change ; la définition, elle, suit le palier.
                            if q.fps.clamp(1, 60) != fps {
                                enc.enc = None;
                            }
                            fps = q.fps.clamp(1, 60);
                            period = Duration::from_micros(1_000_000 / u64::from(fps));
                            enc.restore = first_level(q);
                            enc.level = if enc.fallback { enc.restore.max(SOFT_LEVEL) } else { enc.restore };
                            enc.told = enc.level;
                            camera = next.kind == SourceKind::Camera;
                            (source, quality) = (next, q);
                            // L'horloge de la nouvelle capture repart de zéro : recalée sur la première image.
                            rebase = true;
                            reopened = false;
                            told_box = None;
                            announced = None;
                            repeats = 0;
                            if let Some(old) = still.take() {
                                capture::recycle(old);
                            }
                        }
                        Err(why) => {
                            crate::sharelog::line(format_args!("partage : bascule impossible ({why}), l'ancienne source continue"));
                            if let Some(wanted) = wanted {
                                switch_failed(why, wanted, &source, quality);
                            }
                        }
                    }
                    s = lock(&mail.slot);
                    stall.rearm(Instant::now(), s.delivered);
                    last.1 = Instant::now();
                    continue;
                }
                if switching.is_none() && let Some((id, q)) = s.switch.take() {
                    drop(s);
                    // Même source, même qualité : rien à rouvrir (une seconde capture pour rien).
                    if q == quality && capture::canonical_id(&id) == capture::canonical_id(&source.id) {
                        s = lock(&mail.slot);
                        continue;
                    }
                    match spawn_switch(cfg.backend.clone(), mail.clone(), &id, q, make_on_frame()) {
                        Ok(()) => switching = Some((id, q)),
                        Err(why) => switch_failed(why, (id, q), &source, quality),
                    }
                    s = lock(&mail.slot);
                    continue;
                }
                if let Some(f) = s.frame.take() {
                    break (f, std::mem::take(&mut s.keyframe), std::mem::take(&mut s.urgent), false, s.held);
                }
                // Trou d'envoi : rien ne sert de redonner la dernière image à l'encodeur.
                let due = if still.is_some() && !s.held { repeat_due(last.1, last_key, period, fps, repeats, s.keyframe, s.urgent) } else { last.1 + STALL_TICK };
                let now = Instant::now();
                if now >= due {
                    // Sans image depuis une seconde : la source a peut-être disparu.
                    if capture.ended() {
                        drop(s);
                        // Erreur graphique : une seule réouverture, sur un périphérique neuf.
                        if capture.failed() && !reopened {
                            reopened = true;
                            rebase = true;
                            crate::sharelog::line(format_args!("capture : réouverture après une erreur graphique"));
                            capture = match reopen(capture, &cfg, quality, &source, &make_on_frame) {
                                Ok(c) => c,
                                Err(e) => {
                                    fail(capture_text(&e));
                                    return;
                                }
                            };
                            told_box = None;
                            s = lock(&mail.slot);
                            last.1 = Instant::now();
                            continue;
                        }
                        let why = if capture.failed() { vt::CAPTURE_BROKEN } else { vt::SOURCE_ENDED };
                        fail(why.get(lang).to_string());
                        return;
                    }
                    if camera {
                        match stall.check(now, s.delivered) {
                            StallVerdict::Fine => {}
                            StallVerdict::Reopen => {
                                drop(s);
                                crate::sharelog::line(format_args!("caméra : aucune image depuis {} s, réouverture", (STALL_TICK * STALL_TICKS).as_secs()));
                                capture = match reopen(capture, &cfg, quality, &source, &make_on_frame) {
                                    Ok(c) => c,
                                    Err(e) => {
                                        fail(capture_text(&e));
                                        return;
                                    }
                                };
                                told_box = None;
                                rebase = true;
                                resumed_note = true;
                                s = lock(&mail.slot);
                                stall.rearm(Instant::now(), s.delivered);
                                last.1 = Instant::now();
                                continue;
                            }
                            StallVerdict::GiveUp => {
                                drop(s);
                                crate::sharelog::line(format_args!("caméra : toujours aucune image après la réouverture, caméra éteinte"));
                                fail(vt::CAMERA_STALLED.get(lang).to_string());
                                return;
                            }
                        }
                    }
                    if !s.held
                        && let Some(f) = still.take()
                    {
                        break (f, std::mem::take(&mut s.keyframe), std::mem::take(&mut s.urgent), true, false);
                    }
                    last.1 = now;
                    continue;
                }
                s = mail.ready.wait_timeout(s, due - now).unwrap_or_else(PoisonError::into_inner).0;
            }
        };
        // Après toute réouverture, l'horloge de la capture repart : celle d'une
        // caméra de sa première image, celle d'un écran de son ouverture. L'image
        // figée continue d'être redonnée entre la réouverture et la première
        // image : un décalage fixé à la réouverture collerait les premières
        // images à 1 µs, avec le même horodatage RTP. On le fixe donc ici.
        if !repeat && rebase {
            pts_shift = (last.0 + (last.1.elapsed().as_micros() as u64).max(1_000)).saturating_sub(frame.pts_us);
            rebase = false;
        }
        if !repeat && resumed_note {
            crate::sharelog::line(format_args!("caméra : images revenues après la réouverture"));
            resumed_note = false;
        }
        // Horodatages toujours croissants, images redonnées comprises.
        frame.pts_us = if repeat { last.0 + (last.1.elapsed().as_micros() as u64).max(1) } else { frame.pts_us.saturating_add(pts_shift).max(last.0 + 1) };
        last = (frame.pts_us, Instant::now());
        repeats = if repeat { repeats + 1 } else { 0 };
        // Taille de la source : celle des paliers, même si la capture livre déjà
        // l'image réduite à la boîte d'un palier plus bas (jamais agrandie).
        let native = capture.source_size().unwrap_or((frame.width, frame.height));
        // L'encodeur logiciel sert faute d'avoir pu ouvrir celui de la carte
        // graphique : celle-ci est réessayée de loin en loin, et reprend la
        // main sur une image clé si elle s'ouvre.
        if enc.fallback
            && let Some((at, tries)) = enc.soft_retry
            && Instant::now() >= at
        {
            let back = level_size(native.0, native.1, enc.restore);
            match cfg.backend.hardware_encoder(enc.codec, back.0, back.1, fps, bitrate(back.0, back.1, fps, cfg.screen)) {
                Some(e) => {
                    crate::sharelog::line(format_args!("encodeur : {} rouvert en {}x{}, retour au matériel", e.name(), back.0, back.1));
                    enc.enc = Some(e);
                    enc.size = back;
                    enc.level = enc.restore;
                    enc.told = enc.level;
                    enc.fallback = false;
                    enc.soft_retry = None;
                    enc.errors = 0;
                    enc.dry = 0;
                    tuned = None;
                    tune.boosted = false;
                    urgent = true;
                    key = true;
                }
                None => enc.soft_retry = Some((Instant::now() + soft_retry_delay(tries + 1), tries + 1)),
            }
        }
        let mut size = level_size(native.0, native.1, enc.level);
        // À quelques pixels près : l'encodeur ouvert est gardé, l'image y est recadrée.
        if enc.enc.is_some() && close_enough(size, enc.size) {
            size = enc.size;
        }
        if enc.enc.is_none() || size != enc.size {
            loop {
                let bps = bitrate(size.0, size.1, fps, cfg.screen);
                let made = if enc.fallback { cfg.backend.fallback_encoder(enc.codec, size.0, size.1, fps, bps) } else { None };
                if let Some(e) = made.or_else(|| cfg.backend.encoder(enc.codec, size.0, size.1, fps, bps)) {
                    crate::sharelog::line(format_args!("encodeur : {} ouvert en {}x{} à {fps} images/s, {} kb/s, logiciel : {}", e.name(), size.0, size.1, bps / 1000, e.software()));
                    // Ouvert logiciel sans que le repli ait été demandé : même traitement
                    // qu'un repli après panne (palier ramené, message, matériel réessayé).
                    let implicit = !enc.fallback && enc.codec == Codec::H264 && e.software();
                    enc.enc = Some(e);
                    enc.size = size;
                    tuned = None;
                    if implicit {
                        enc.fallback = true;
                        enc.restore = enc.level;
                        enc.soft_retry = Some((Instant::now() + soft_retry_delay(0), 0));
                        enc.level = enc.level.max(SOFT_LEVEL);
                        enc.told = enc.level;
                        crate::sharelog::line(format_args!("encodeur : logiciel dès l'ouverture, repli au palier {}", enc.level));
                        (cfg.report)(VideoUp::Problem(vf::soft_encoder(lang, vt::ENCODER_UNAVAILABLE.get(lang))));
                        let reduced = level_size(native.0, native.1, enc.level);
                        if reduced != size {
                            // Rouvert à la définition que tient le logiciel.
                            size = reduced;
                            enc.enc = None;
                            continue;
                        }
                    }
                    break;
                }
                // Refusé : palier suivant, s'il réduit vraiment l'image.
                let Some(next) = (enc.level + 1..LEVELS.len()).find(|l| level_size(native.0, native.1, *l) != size) else {
                    fail(vt::NO_ENCODER.get(lang).to_string());
                    return;
                };
                enc.level = next;
                size = level_size(native.0, native.1, next);
            }
            key = true;
            last_key = None;
        }
        // L'envoi vient de redevenir possible : image clé tout de suite.
        if urgent && !held {
            key = true;
            last_key = None;
        }
        // Trou d'envoi : aucune image clé n'est produite, ni gardée pour plus tard.
        if held {
            key = false;
        }
        // Image clé demandée trop tôt après la précédente : remise à plus tard.
        if key && last_key.is_some_and(|t| t.elapsed() < MIN_KEY_GAP) {
            key = false;
            lock(&mail.slot).keyframe = true;
        }
        if key {
            last_key = Some(Instant::now());
            // L'image clé coûte cher : l'encodeur a besoin des images suivantes pour l'affiner.
            repeats = 0;
        }
        // Palier de l'encodeur dit à la capture : elle réduit d'un coup, à la
        // source, les images suivantes (celle-ci, déjà arrivée, l'est ici).
        let boxed = LEVELS[enc.level.min(LEVELS.len() - 1)];
        if told_box != Some(boxed) {
            capture.fit_to(boxed.0, boxed.1);
            told_box = Some(boxed);
        }
        let Some(img) = scaled(frame, size.0, size.1, &mut reducer) else { continue };
        // L'image précédente ne servira plus : son tampon retourne à la capture.
        if let Some(old) = still.take() {
            capture::recycle(old);
        }
        let img = &*still.insert(img);
        // Partage d'écran (pas la caméra) : l'aperçu du direct part de cette image, une fois par échéance.
        if cfg.screen && !held && preview_clock.due(Instant::now()) {
            spawn_preview(img.clone(), cfg.report.clone());
        }
        if announced != Some(size) {
            announced = Some(size);
            let a = Announce { generation, width: size.0, height: size.1, fps };
            // Dite à la tâche qui possède la vidéo, qui la relaie si elle l'est encore (voir `Announce`).
            let gone = match &cfg.announce {
                Some(tx) => tx.send(a).is_err(),
                None => cfg.net.blocking_send(VoiceCtl::VideoState { active: true, width: size.0, height: size.1, fps }).is_err(),
            };
            if gone {
                return;
            }
        }
        // Trou d'envoi : l'aperçu local continue, l'encodeur n'est pas nourri.
        if held {
            if !repeat {
                cfg.sink.push(cfg.tile.clone(), img);
            }
            continue;
        }
        // File vers la connexion pleine : pas d'encodage (idée de Serein, crate
        // discord-voice, fil de partage). L'encodeur ne référence ainsi jamais
        // une image que le destinataire n'aurait pas reçue, et aucune image clé
        // n'est forcée sur une liaison déjà saturée. Une image clé attendue reste attendue.
        if cfg.net.capacity() == 0 {
            seen.3 += 1;
            if key {
                lock(&mail.slot).keyframe = true;
                last_key = None;
            }
            if !repeat {
                cfg.sink.push(cfg.tile.clone(), img);
            }
            continue;
        }
        let Some(e) = enc.enc.as_mut() else { continue };
        let (software, encoder) = (e.software(), e.name());
        match e.encode(img, key) {
            Ok(list) => {
                // Une image redonnée peut ne rien coûter : ce n'est pas un encodeur muet.
                if !repeat || !list.is_empty() {
                    enc.dry = if list.is_empty() { enc.dry + 1 } else { 0 };
                }
                logged.2 += u32::from(list.is_empty());
                fed += 1;
                redone += u32::from(repeat);
                for f in &list {
                    logged.0 += u32::from(f.keyframe);
                    logged.1 = logged.1.max(f.data.len());
                }
                if !list.is_empty() {
                    enc.errors = 0;
                    // Définition réduite (refusée à l'ouverture, ou en panne à
                    // l'envoi) : dite une fois que l'encodeur y tient.
                    if enc.level != enc.told {
                        enc.told = enc.level;
                        (cfg.report)(VideoUp::Problem(match enc.why.take() {
                            Some(why) => vf::lowered_why(lang, size.0, size.1, why),
                            None => vf::lowered(lang, size.0, size.1),
                        }));
                    }
                }
                if enc.dry >= DRY_FRAMES && !enc.fallback && cfg.backend.fallback_encoder(enc.codec, size.0, size.1, fps, 1).is_some() {
                    enc.enc = None;
                    enc.fallback = true;
                    enc.level = enc.level.max(SOFT_LEVEL);
                    // Le message du repli dit déjà la définition : pas de second message par-dessus.
                    enc.told = enc.level;
                    enc.dry = 0;
                    crate::sharelog::line(format_args!("encodeur : muet, repli sur l'encodeur logiciel"));
                    lock(&mail.slot).keyframe = true;
                    (cfg.report)(VideoUp::Problem(vf::soft_encoder(lang, vt::ENCODER_MUTE.get(lang))));
                    continue;
                }
                for f in list {
                    let bytes = f.data.len() as u64;
                    match cfg.net.try_send(VoiceCtl::Video(f)) {
                        Ok(()) => (seen.1, seen.2) = (seen.1 + 1, seen.2 + bytes),
                        // Connexion en retard : image perdue, la suivante sera une image clé.
                        Err(tmpsc::error::TrySendError::Full(_)) => {
                            seen.3 += 1;
                            lock(&mail.slot).keyframe = true;
                        }
                        Err(tmpsc::error::TrySendError::Closed(_)) => return,
                    }
                }
                let ms = seen.0.elapsed().as_millis() as u64;
                if ms >= STATS_EVERY_MS {
                    let real = ((u64::from(seen.1) * 1000 + ms / 2) / ms) as u32;
                    let behind = skipped.swap(0, Relaxed) > seen.1 / 8;
                    // Pertes chez ceux qui regardent : paquets redemandés sur paquets partis.
                    let packets = (seen.2 / crate::net::voice::video::send::MAX_PAYLOAD as u64).max(1);
                    let lost_pct = (u64::from(mail.nacked.swap(0, Relaxed)) * 100 / packets).min(100) as u32;
                    pace.step(lost_pct);
                    let pressure = pace.pressure;
                    let full = bitrate(size.0, size.1, fps, cfg.screen);
                    let base = (f64::from(full) * f64::from(pressure)) as u32;
                    let redone_pct = (redone * 100).checked_div(fed).unwrap_or(100);
                    if let Some(set) = tune.step(Instant::now(), full, tuned.unwrap_or(full), base, fps, real, behind, redone_pct, pressure < last_pressure) {
                        tuned = Some(set);
                        e.set_bitrate(set);
                    }
                    last_pressure = pressure;
                    (fed, redone) = (0, 0);
                    let set_kbps = tuned.unwrap_or(base) / 1000;
                    {
                        use crate::sharelog::{GAP, PLI, SENT};
                        crate::sharelog::line(format_args!(
                            "envoi : {}x{} {real} images/s {} kb/s (visé {} kb/s, réglé {} kb/s), clés {}, plus grosse image {} Ko, sans sortie {}, file pleine {}, paquets redemandés {lost_pct} %, parties {}, jetées par la connexion {}, images clés demandées par le serveur {}",
                            size.0,
                            size.1,
                            seen.2 * 8 / ms,
                            base / 1000,
                            set_kbps,
                            logged.0,
                            logged.1 / 1024,
                            logged.2,
                            seen.3,
                            SENT.swap(0, Relaxed),
                            GAP.swap(0, Relaxed),
                            PLI.swap(0, Relaxed)
                        ));
                        logged = (0, 0, 0);
                    }
                    if cfg.screen {
                        let st = SendStats {
                            width: size.0,
                            height: size.1,
                            fps: ((u64::from(seen.1) * 1000 + ms / 2) / ms) as u32,
                            kbps: (seen.2 * 8 / ms) as u32,
                            software,
                            codec: enc.codec.name(),
                            encoder,
                            lost: seen.3,
                            network_loss: lost_pct,
                            reduced: pressure < 1.0,
                        };
                        (cfg.report)(VideoUp::ShareStats(st));
                    }
                    seen = (Instant::now(), 0, 0, 0);
                }
            }
            Err(CodecError::BadFrame(_)) => continue,
            Err(err) => {
                crate::sharelog::line(format_args!("encodeur : erreur ({err}), palier {}, logiciel : {}", enc.level, enc.fallback));
                enc.enc = None;
                enc.why = Some(err.to_string());
                // Première panne à l'envoi (constaté : « Media Foundation :
                // 0x8000ffff » de l'encodeur de la carte graphique, qui
                // s'ouvrait pourtant) : même définition, encodeur logiciel.
                if !enc.fallback {
                    enc.errors += 1;
                    // Première panne : l'encodeur ordinaire est rouvert tel quel.
                    if enc.errors < HARD_ERRORS {
                        lock(&mail.slot).keyframe = true;
                        continue;
                    }
                    // Il lâche encore : la même carte graphique à la définition
                    // en dessous (1440p, 1080p) avant l'encodeur logiciel, qui
                    // ne tient que 720p (un partage en 4K tombait d'un coup à
                    // 720p, très flou chez ceux qui regardent).
                    let smaller = (enc.level + 1..SOFT_LEVEL).find(|l| level_size(img.width, img.height, *l) != size);
                    if let Some(next) = smaller {
                        enc.level = next;
                        enc.errors = 0;
                        lock(&mail.slot).keyframe = true;
                        continue;
                    }
                    if cfg.backend.fallback_encoder(enc.codec, size.0, size.1, fps, 1).is_some() {
                        enc.fallback = true;
                        // L'encodeur logiciel ne tient pas la cadence au-delà de 720p :
                        // image réduite (et annoncée) plutôt que saccadée.
                        enc.level = enc.level.max(SOFT_LEVEL);
                        enc.told = enc.level;
                        lock(&mail.slot).keyframe = true;
                        (cfg.report)(VideoUp::Problem(vf::soft_encoder(lang, err)));
                        continue;
                    }
                }
                // L'encodeur lâche à cette définition : palier suivant au prochain tour.
                match (enc.level + 1..LEVELS.len()).find(|l| level_size(img.width, img.height, *l) != size) {
                    Some(next) => enc.level = next,
                    None => {
                        fail(vf::video_error(lang, err));
                        return;
                    }
                }
                continue;
            }
        }
        // L'aperçu local a déjà une image redonnée.
        if !repeat {
            cfg.sink.push(cfg.tile.clone(), img);
        }
    }
}

/// Un décodeur, sur son fil.
struct Dec {
    tx: mpsc::SyncSender<EncodedFrame>,
    /// Image jetée faute de place : le décodeur doit repartir d'une image clé.
    gap: Arc<AtomicBool>,
    /// Images dans la file, pas encore prises par le fil de décodage.
    waiting: Arc<std::sync::atomic::AtomicUsize>,
}

/// Images reçues : un décodeur par personne (ou par direct), sur son fil.
pub(super) struct Receiving {
    backend: Arc<dyn VideoBackend>,
    sink: VideoSink,
    net: tmpsc::Sender<VoiceCtl>,
    report: Report,
    users: HashMap<u64, Dec>,
    /// Direct regardé : images présentées à l'heure du son (`voice::sync`) ; rien pour la caméra d'un appel.
    presence: Option<Arc<Presence>>,
}

/// Images en attente par décodeur : environ une demi-seconde à 60 images/s,
/// au-delà elles sont jetées (et une image clé redemandée, en dernier recours).
/// Une file en retard est vidée par des décodages sans conversion
/// ([`Decoder::decode_skip`]) : la chaîne de référence reste intacte, seul
/// l'affichage saute les images dépassées.
const DECODE_QUEUE: usize = 32;
/// Une demande d'image clé au plus par demi-seconde et par personne.
const KEYFRAME_EVERY: Duration = Duration::from_millis(500);
/// File de décodage à ce nombre d'images ou plus...
const LAG_FRAMES: usize = 4;
/// ... pendant ce temps : la qualité demandée pour cette tuile baisse (op 15).
const LAG_FOR: Duration = Duration::from_secs(2);
/// Qualité demandée à la place de la pleine qualité quand le décodage ne suit pas.
const LAG_QUALITY: u8 = 50;
/// File restée sous `LAG_FRAMES` pendant ce temps : la qualité voulue par
/// l'interface est rendue. Doublé à chaque retour du retard (jusqu'à
/// `RESTORE_MAX`) pour ne pas osciller.
#[cfg(not(test))]
const RESTORE_AFTER: Duration = Duration::from_secs(30);
#[cfg(test)]
const RESTORE_AFTER: Duration = Duration::from_millis(400);
const RESTORE_MAX: Duration = Duration::from_secs(600);
/// Si la dernière image montrée date de plus que cela, l'image en cours est
/// montrée même quand d'autres attendent derrière : un décodeur trop lent pour
/// le flux ne fige pas la tuile.
const SHOW_AT_LEAST_EVERY: Duration = Duration::from_millis(100);

impl Receiving {
    pub fn new(backend: Arc<dyn VideoBackend>, sink: VideoSink, net: tmpsc::Sender<VoiceCtl>, report: Report) -> Self {
        Receiving { backend, sink, net, report, users: HashMap::new(), presence: None }
    }

    /// Les images d'un direct regardé sont présentées à l'heure du son (ou lissées sans rapport).
    pub fn with_presence(mut self, presence: Option<Arc<Presence>>) -> Self {
        self.presence = presence;
        self
    }

    /// Image de `user`, pour la tuile `tile`.
    pub fn frame(&mut self, user: u64, tile: Tile, f: EncodedFrame) {
        if !self.users.contains_key(&user) {
            let (tx, rx) = mpsc::sync_channel(DECODE_QUEUE);
            let gap = Arc::new(AtomicBool::new(false));
            let waiting = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let job = DecodeJob { user, tile, rx, gap: gap.clone(), waiting: waiting.clone(), backend: self.backend.clone(), sink: self.sink.clone(), net: self.net.clone(), report: self.report.clone(), presence: self.presence.clone(), first_sent: std::cell::Cell::new(false), last_pic: std::cell::Cell::new(Instant::now()), longest: std::cell::Cell::new(Duration::ZERO), seq: DECODER_SEQ.fetch_add(1, Relaxed) + 1 };
            let counted = super::teardown::Thread::start();
            let spawned = std::thread::Builder::new().name("ferrocord-video-decodage".into()).spawn(move || {
                let _counted = counted;
                decode_thread(job);
            });
            if spawned.is_err() {
                return;
            }
            self.users.insert(user, Dec { tx, gap, waiting });
        }
        let Some(d) = self.users.get(&user) else { return };
        // Comptée avant l'envoi : le fil de décodage ne la retranche qu'une fois l'image prise.
        d.waiting.fetch_add(1, Relaxed);
        match d.tx.try_send(f) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                d.waiting.fetch_sub(1, Relaxed);
                d.gap.store(true, Relaxed);
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.users.remove(&user);
            }
        }
    }

    /// Vidéo coupée ou personne partie : son fil s'arrête.
    pub fn stop(&mut self, user: u64) {
        self.users.remove(&user);
    }
}

struct DecodeJob {
    user: u64,
    tile: Tile,
    rx: mpsc::Receiver<EncodedFrame>,
    gap: Arc<AtomicBool>,
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    backend: Arc<dyn VideoBackend>,
    sink: VideoSink,
    net: tmpsc::Sender<VoiceCtl>,
    report: Report,
    presence: Option<Arc<Presence>>,
    /// La première image d'un direct a été signalée au magasin.
    first_sent: std::cell::Cell<bool>,
    /// Dernière image affichée (ou départ du fil, ou dernier instant où la
    /// tuile était cachée) et plus long silence depuis le dernier bilan.
    last_pic: std::cell::Cell<Instant>,
    longest: std::cell::Cell<Duration>,
    /// Numéro du fil, pour reconnaître ses lignes dans le journal (aucun identifiant de personne).
    seq: u32,
}

/// Fils de décodage lancés (numéro des lignes du journal).
static DECODER_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Sans image affichée depuis ce temps, une ligne « gel » entre dans le journal.
const FREEZE_AFTER: Duration = Duration::from_secs(1);
/// Des images entrent depuis ce temps sans qu'aucune sorte : le décodeur est muet.
const SILENT_AFTER: Duration = Duration::from_secs(1);
/// ... et au moins ce nombre d'images sont entrées (un écran immobile n'en envoie guère).
const SILENT_MIN_INPUTS: u32 = 3;
/// Bilan du décodage dans le journal.
const DECODE_LOG_EVERY: Duration = Duration::from_secs(10);
/// Réveil du fil de décodage sans image : gel et bilan se jugent même flux coupé.
const IDLE_TICK: Duration = Duration::from_millis(250);

/// Décompte du décodage (par période du bilan, et depuis le départ du fil).
#[derive(Clone, Copy, Default)]
struct Counts {
    inputs: u32,
    outputs: u32,
    empty: u32,
    corrupt: u32,
    errors: u32,
    recreated: u32,
    /// Images dont la tuile a jeté l'attente (image perdue, tuile cachée).
    discarded: u32,
}

#[derive(Default)]
struct Stats {
    period: Counts,
    total: Counts,
}

impl Stats {
    fn bump(&mut self, f: fn(&mut Counts) -> &mut u32) {
        *f(&mut self.period) += 1;
        *f(&mut self.total) += 1;
    }
}

fn kind(d: &Option<(Codec, Box<dyn Decoder>)>) -> &'static str {
    match d {
        Some((_, d)) if d.hardware() => "matériel",
        Some(_) => "logiciel",
        None => "aucun",
    }
}

/// Un décodeur de la carte graphique a échoué sur une image clé : il est
/// remplacé par un décodeur logiciel, pour toute la vie de ce fil (donc
/// jusqu'à la fin de la vidéo de cette personne). Rend vrai si le
/// remplacement a eu lieu et que l'image peut être redonnée.
fn fall_back_to_software(backend: &dyn VideoBackend, d: &mut Box<dyn Decoder>, f: &EncodedFrame, software_only: &mut bool) -> bool {
    if !f.keyframe || *software_only || !d.hardware() {
        return false;
    }
    let Some(soft) = backend.software_decoder(f.codec) else { return false };
    *software_only = true;
    *d = soft;
    crate::sharelog::line(format_args!("décodage vidéo par la carte graphique en échec sur une image clé : décodage sur le processeur"));
    true
}

/// Aucune image affichée depuis `FREEZE_AFTER` sur une tuile visible : une ligne
/// du journal, une seule par gel (rien d'autre n'est fait ici).
fn watch_decode(j: &DecodeJob, dec: &Option<(Codec, Box<dyn Decoder>)>, stats: &Stats, frozen: &mut bool, need_key: bool) {
    let idle = j.last_pic.get().elapsed();
    if idle < FREEZE_AFTER {
        *frozen = false;
        return;
    }
    if *frozen {
        return;
    }
    if !j.sink.is_visible(&j.tile) {
        // Tuile cachée : aucune image n'est attendue, le silence recommence à la réapparition.
        j.last_pic.set(Instant::now());
        return;
    }
    *frozen = true;
    let t = stats.total;
    crate::sharelog::line(format_args!(
        "vidéo : gel, aucune image affichée depuis {} ms (décodeur {}, {}) : au total {} entrées, {} sorties, {} vides, {} Corrupt, {} autres erreurs, {} jetées, {} recréé, image clé attendue : {}",
        idle.as_millis(),
        j.seq,
        kind(dec),
        t.inputs,
        t.outputs,
        t.empty,
        t.corrupt,
        t.errors,
        t.discarded,
        t.recreated,
        if need_key { "oui" } else { "non" },
    ));
}

/// Bilan de dix secondes du décodage d'un flux regardé.
fn log_decode(j: &DecodeJob, dec: &Option<(Codec, Box<dyn Decoder>)>, stats: &mut Stats, need_key: bool) {
    let c = std::mem::take(&mut stats.period);
    // Le silence en cours compte : un gel qui dure n'a pas encore d'image pour le clore.
    let longest = j.longest.replace(Duration::ZERO).max(j.last_pic.get().elapsed());
    crate::sharelog::line(format_args!(
        "décodage ({}, {}) : bilan de 10 s : {} entrées, {} sorties, {} sorties vides, {} Corrupt, {} autres erreurs, {} jetées, {} décodeur recréé, décodeur {} ; plus long temps sans image affichée {} ms, image clé attendue : {}",
        j.seq,
        if matches!(j.tile, Tile::Stream(_)) { "direct" } else { "caméra" },
        c.inputs,
        c.outputs,
        c.empty,
        c.corrupt,
        c.errors,
        c.discarded,
        c.recreated,
        kind(dec),
        longest.as_millis(),
        if need_key { "oui" } else { "non" },
    ));
}

/// Pause entre deux lignes du journal sur la synchronisation d'un direct.
const SYNC_LOG_EVERY: Duration = Duration::from_secs(10);

/// Pousse une image décodée vers la tuile ; la première d'un direct est aussi
/// signalée au magasin, qui cesse d'attendre (une seule fois par direct).
fn push_picture(j: &DecodeJob, img: &Frame) {
    let now = Instant::now();
    let gap = now.saturating_duration_since(j.last_pic.replace(now));
    if gap > j.longest.get() {
        j.longest.set(gap);
    }
    j.sink.push(j.tile.clone(), img);
    if let Tile::Stream(key) = &j.tile
        && !j.first_sent.replace(true)
    {
        (j.report)(VideoUp::Stream(crate::state::stream::StreamEvent::FirstPicture { key: key.clone() }));
    }
}

/// Montre une image décodée et rend ses plans au décodeur courant (s'il y en a un).
fn show(j: &DecodeJob, dec: &mut Option<(Codec, Box<dyn Decoder>)>, img: Frame) {
    push_picture(j, &img);
    // Convertie pour l'affichage : ses plans serviront à la suivante.
    if let Some((_, d)) = dec {
        d.recycle(img);
    }
}

/// Montre les images de la file dont l'échéance est venue.
fn show_due(j: &DecodeJob, dec: &mut Option<(Codec, Box<dyn Decoder>)>, queue: &mut Queue<Frame>, last_shown: &mut Option<Instant>) {
    let now = Instant::now();
    while let Some((deadline, img)) = queue.pop_due(now) {
        if let Some(p) = &j.presence {
            p.note_gap(now, deadline);
        }
        *last_shown = Some(now);
        show(j, dec, img);
    }
}

fn decode_thread(j: DecodeJob) {
    let mut dec: Option<(Codec, Box<dyn Decoder>)> = None;
    // Décodeur de la carte graphique abandonné pour ce participant.
    let mut software_only = false;
    let mut need_key = true;
    let mut asked: Option<Instant> = None;
    let mut told = false;
    // Depuis quand la file compte `LAG_FRAMES` images ou plus, et si la qualité a déjà été baissée.
    let mut lagging: Option<Instant> = None;
    let mut lowered = false;
    // Depuis quand la file est calme après une baisse, délai avant de rendre la qualité, retours du retard.
    let mut calm: Option<Instant> = None;
    let mut restore_after = RESTORE_AFTER;
    let mut lowered_before = false;
    // Dernière image montrée : garantit un affichage même si le décodage est en retard.
    let mut last_shown: Option<Instant> = None;
    // Images décodées qui attendent leur heure (direct regardé), enveloppe de gigue sans échéance connue, dernière ligne du journal.
    let mut queue: Queue<Frame> = Queue::default();
    let mut envelope: Option<Envelope> = None;
    let mut last_log = Instant::now();
    // Décompte du journal, dernier bilan, gel déjà signalé, images entrées sans sortie, erreurs de flux de suite.
    let mut stats = Stats::default();
    let mut last_bilan = Instant::now();
    let mut frozen = false;
    let mut silent_since: Option<Instant> = None;
    let mut silent_inputs = 0u32;
    let mut corrupt_run = 0u8;
    let ask = |asked: &mut Option<Instant>| {
        if asked.is_none_or(|t| t.elapsed() >= KEYFRAME_EVERY) {
            *asked = Some(Instant::now());
            let _ = j.net.try_send(VoiceCtl::RequestKeyframe(j.user));
        }
    };
    loop {
        show_due(&j, &mut dec, &mut queue, &mut last_shown);
        watch_decode(&j, &dec, &stats, &mut frozen, need_key);
        if last_bilan.elapsed() >= DECODE_LOG_EVERY {
            last_bilan = Instant::now();
            log_decode(&j, &dec, &mut stats, need_key);
        }
        let wait = queue.next_due().map_or(IDLE_TICK, |due| due.saturating_duration_since(Instant::now()).min(IDLE_TICK));
        let f = match j.rx.recv_timeout(wait) {
            Ok(f) => f,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let arrived = Instant::now();
        if let Some(p) = &j.presence
            && last_log.elapsed() >= SYNC_LOG_EVERY
        {
            last_log = arrived;
            crate::sharelog::line(format_args!("{}", p.line()));
        }
        // Images encore en attente derrière celle-ci.
        let behind = j.waiting.fetch_sub(1, Relaxed).saturating_sub(1);
        if behind >= LAG_FRAMES {
            calm = None;
            let since = *lagging.get_or_insert_with(Instant::now);
            if !lowered && since.elapsed() >= LAG_FOR {
                // Le décodage ne suit pas : une image plus petite plutôt qu'une image clé.
                // Seulement pour une tuile visible dont la qualité voulue dépasse déjà celle-là.
                let wanted = crate::state::video_link::sink_quality(j.sink.wanted_quality(&j.tile));
                if wanted > LAG_QUALITY && j.net.try_send(VoiceCtl::SinkWants(vec![(j.user, LAG_QUALITY)])).is_ok() {
                    lowered = true;
                    if std::mem::replace(&mut lowered_before, true) {
                        restore_after = (restore_after * 2).min(RESTORE_MAX);
                    }
                    crate::sharelog::line(format_args!("décodage en retard ({behind} images en file) : qualité demandée à {LAG_QUALITY}"));
                }
            }
        } else {
            lagging = None;
            if lowered {
                // Rattrapé depuis assez longtemps : la qualité voulue par l'interface revient.
                let since = *calm.get_or_insert_with(Instant::now);
                if since.elapsed() >= restore_after {
                    let wanted = crate::state::video_link::sink_quality(j.sink.wanted_quality(&j.tile));
                    if j.net.try_send(VoiceCtl::SinkWants(vec![(j.user, wanted)])).is_ok() {
                        lowered = false;
                        calm = None;
                        crate::sharelog::line(format_args!("décodage rattrapé : qualité demandée à {wanted}"));
                    }
                }
            }
        }
        // Tuile hors champ : rien n'est décodé ; il faudra une image clé au retour.
        // Une image clé attendue résout l'image perdue : elle n'est pas jetée avec elle.
        let visible = j.sink.is_visible(&j.tile);
        let gapped = visible && j.gap.swap(false, Relaxed);
        if !visible || (gapped && !f.keyframe) {
            need_key = true;
            stats.bump(|c| &mut c.discarded);
            // Une image perdue : celles qui attendent ne valent plus rien.
            queue.clear().for_each(drop);
            continue;
        }
        if need_key && !f.keyframe {
            ask(&mut asked);
            continue;
        }
        if dec.as_ref().is_none_or(|(c, _)| *c != f.codec) {
            let made = if software_only { j.backend.software_decoder(f.codec).or_else(|| j.backend.decoder(f.codec)) } else { j.backend.decoder(f.codec) };
            dec = made.map(|d| (f.codec, d));
        }
        let Some((_, d)) = dec.as_mut() else {
            if !std::mem::replace(&mut told, true) {
                (j.report)(VideoUp::Problem(vt::NO_DECODER.get(crate::i18n::language()).to_string()));
            }
            continue;
        };
        // Des images attendent derrière : celle-ci n'est pas montrée, seulement décodée,
        // sauf si rien n'a été montré depuis `SHOW_AT_LEAST_EVERY`.
        if behind > 0 && last_shown.is_some_and(|t| t.elapsed() < SHOW_AT_LEAST_EVERY) {
            stats.bump(|c| &mut c.inputs);
            let mut skipped = d.decode_skip(&f);
            if skipped.is_err() && fall_back_to_software(&*j.backend, d, &f, &mut software_only) {
                skipped = d.decode_skip(&f);
            }
            match skipped {
                Ok(()) => {
                    need_key = false;
                    corrupt_run = 0;
                }
                Err(CodecError::Corrupt(_)) => {
                    stats.bump(|c| &mut c.corrupt);
                    need_key = true;
                    queue.clear().for_each(drop);
                    corrupt_run += 1;
                    if corrupt_run >= 2 {
                        corrupt_run = 0;
                        stats.bump(|c| &mut c.recreated);
                        crate::sharelog::line(format_args!("décodage ({}) : deux erreurs de flux de suite, décodeur recréé", j.seq));
                        dec = None;
                    }
                    ask(&mut asked);
                }
                Err(_) => {
                    stats.bump(|c| &mut c.errors);
                    stats.bump(|c| &mut c.recreated);
                    dec = None;
                    need_key = true;
                    queue.clear().for_each(drop);
                    ask(&mut asked);
                }
            }
            continue;
        }
        stats.bump(|c| &mut c.inputs);
        let mut decoded = d.decode(&f);
        if decoded.is_err() && fall_back_to_software(&*j.backend, d, &f, &mut software_only) {
            decoded = d.decode(&f);
        }
        let mut mute = false;
        match decoded {
            Ok(Some(img)) => {
                need_key = false;
                stats.bump(|c| &mut c.outputs);
                (silent_since, silent_inputs, corrupt_run) = (None, 0, 0);
                // Échéance : l'heure où sort le son de même instant, sinon l'enveloppe de gigue ;
                // la caméra d'un appel (aucune synchronisation) est montrée tout de suite.
                let now = Instant::now();
                let (verdict, known) = match &j.presence {
                    None => (Verdict::Now, None),
                    Some(p) => match p.deadline(f.ts90k, now) {
                        Some(d) => (judge(d, now), Some(d)),
                        None => (judge(envelope.get_or_insert_with(|| Envelope::new(arrived)).observe(arrived, f.ts90k), now), None),
                    },
                };
                // Les comptes ne regardent que les échéances sûres (celles du son).
                if let (Some(p), Some(_)) = (&j.presence, known) {
                    match verdict {
                        Verdict::Late => p.note_late(),
                        Verdict::Reset => {
                            p.reset();
                            envelope = None;
                        }
                        _ => {}
                    }
                }
                let due = match verdict {
                    Verdict::Wait(d) => Some(d),
                    // Derrière des images qui attendent : à leur suite, jamais avant elles.
                    _ if !queue.is_empty() => Some(now),
                    _ => None,
                };
                match due {
                    None => {
                        if let (Some(p), Some(d), true) = (&j.presence, known, verdict != Verdict::Reset) {
                            p.note_gap(now, d);
                        }
                        last_shown = Some(now);
                        push_picture(&j, &img);
                        // Convertie pour l'affichage : ses plans serviront à la suivante.
                        d.recycle(img);
                    }
                    Some(at) => {
                        // File pleine : la plus ancienne est montrée tout de suite.
                        if let Some(old) = queue.push(at, img) {
                            last_shown = Some(now);
                            show(&j, &mut dec, old);
                        }
                    }
                }
            }
            Ok(None) => {
                need_key = false;
                stats.bump(|c| &mut c.empty);
                silent_inputs += 1;
                // Des images entrent depuis une seconde sans qu'une seule sorte : le
                // décodeur est muet, il ne le dira jamais (Ok(None) à chaque image).
                let first = *silent_since.get_or_insert(arrived);
                mute = silent_inputs >= SILENT_MIN_INPUTS && first.elapsed() >= SILENT_AFTER;
            }
            Err(CodecError::Corrupt(_)) => {
                stats.bump(|c| &mut c.corrupt);
                need_key = true;
                queue.clear().for_each(drop);
                corrupt_run += 1;
                if corrupt_run >= 2 {
                    // Deux erreurs de flux de suite : l'état interne est douteux, un neuf repart.
                    corrupt_run = 0;
                    stats.bump(|c| &mut c.recreated);
                    crate::sharelog::line(format_args!("décodage ({}) : deux erreurs de flux de suite, décodeur recréé", j.seq));
                    dec = None;
                }
                ask(&mut asked);
            }
            Err(_) => {
                // Décodeur en panne : un neuf repartira de la prochaine image clé.
                stats.bump(|c| &mut c.errors);
                stats.bump(|c| &mut c.recreated);
                dec = None;
                need_key = true;
                queue.clear().for_each(drop);
                ask(&mut asked);
            }
        }
        if mute {
            // Décodeur de la carte graphique muet : le logiciel prend la suite.
            if dec.as_ref().is_some_and(|(_, d)| d.hardware()) {
                software_only = true;
            }
            stats.bump(|c| &mut c.recreated);
            crate::sharelog::line(format_args!("décodage ({}) : décodeur muet depuis 1 s, recréé (logiciel : {})", j.seq, if software_only { "oui" } else { "non" }));
            dec = None;
            need_key = true;
            (silent_since, silent_inputs) = (None, 0);
            queue.clear().for_each(drop);
            asked = None;
            ask(&mut asked);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::AtomicU64;

    type Feed = Box<dyn FnMut(Frame) + Send>;

    /// Fausse carte graphique : son encodeur échoue au-delà de `hard_max`
    /// pixels de large ; chaque essai d'encodage est noté (largeur, logiciel).
    struct Fake {
        hard_max: u32,
        feed: Mutex<Option<Feed>>,
        tries: Arc<Mutex<Vec<(u32, bool)>>>,
    }

    struct Alive;

    impl Capturing for Alive {
        fn ended(&self) -> bool {
            false
        }
    }

    struct FakeEnc {
        fail: bool,
        soft: bool,
        tries: Arc<Mutex<Vec<(u32, bool)>>>,
    }

    impl Encoder for FakeEnc {
        fn encode(&mut self, f: &Frame, key: bool) -> Result<Vec<EncodedFrame>, CodecError> {
            lock(&self.tries).push((f.width, self.soft));
            if self.fail {
                return Err(CodecError::Internal("panne d'essai".into()));
            }
            Ok(vec![EncodedFrame { codec: Codec::H264, keyframe: key, ts90k: 0, data: vec![0; 100] }])
        }
        fn set_bitrate(&mut self, _: u32) {}
        fn software(&self) -> bool {
            self.soft
        }
    }

    impl VideoBackend for Fake {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            *lock(&self.feed) = Some(on_frame);
            Ok(Box::new(Alive))
        }
        fn encoder(&self, _: Codec, w: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            Some(Box::new(FakeEnc { fail: w > self.hard_max, soft: false, tries: self.tries.clone() }))
        }
        fn fallback_encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            Some(Box::new(FakeEnc { fail: false, soft: true, tries: self.tries.clone() }))
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    /// Partage d'un écran 4K en « Source » avec une carte graphique qui ne
    /// tient que jusqu'à `hard_max` : essais d'encodage et messages affichés.
    fn share_4k(hard_max: u32, frames: usize) -> (Vec<(u32, bool)>, Vec<String>) {
        share(hard_max, frames, frames)
    }

    /// Une seule image de la capture ; attend `tries` passages par l'encodeur.
    fn share_still(tries: usize) -> (Vec<(u32, bool)>, Vec<String>) {
        share(3840, tries, 1)
    }

    fn share(hard_max: u32, frames: usize, fed: usize) -> (Vec<(u32, bool)>, Vec<String>) {
        let tries = Arc::new(Mutex::new(Vec::new()));
        let backend = Arc::new(Fake { hard_max, feed: Mutex::new(None), tries: tries.clone() });
        let said = Arc::new(Mutex::new(Vec::new()));
        let s = said.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::Problem(t) = u {
                lock(&s).push(t);
            }
        });
        let (net, mut rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        let wait = |ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(20), "le fil d'envoi ne suit pas");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&|| lock(&backend.feed).is_some());
        let (w, h) = (3840usize, 2160usize);
        let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: vec![0; w * h], u: vec![0; w * h / 4], v: vec![0; w * h / 4] } };
        for n in 1..=frames.min(fed) {
            if let Some(feed) = lock(&backend.feed).as_mut() {
                feed(frame.clone());
            }
            wait(&|| lock(&tries).len() >= n);
        }
        wait(&|| lock(&tries).len() >= frames);
        drop(sending);
        while rx.try_recv().is_ok() {}
        (lock(&tries).clone(), lock(&said).clone())
    }

    /// Capture déjà arrêtée sur une erreur graphique (`failed`) ou par sa source.
    struct Dead {
        failed: bool,
    }

    impl Capturing for Dead {
        fn ended(&self) -> bool {
            true
        }
        fn failed(&self) -> bool {
            self.failed
        }
    }

    /// Fond dont les captures sont mortes dès l'ouverture ; compte les ouvertures.
    struct Broken {
        failed: bool,
        opens: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl VideoBackend for Broken {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, _: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            self.opens.fetch_add(1, Relaxed);
            Ok(Box::new(Dead { failed: self.failed }))
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            None
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    /// Partage dont la capture meurt : nombre d'ouvertures et message de ShareFailed.
    fn share_dead(failed: bool) -> (usize, String) {
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let backend = Arc::new(Broken { failed, opens: opens.clone() });
        let said = Arc::new(Mutex::new(None));
        let s = said.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::ShareFailed(t) = u {
                *lock(&s) = Some(t);
            }
        });
        let (net, _rx) = tmpsc::channel(8);
        let sending = Sending::start(SendCfg {
            backend,
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        let t0 = Instant::now();
        while lock(&said).is_none() {
            assert!(t0.elapsed() < Duration::from_secs(8), "ShareFailed jamais annoncé");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(sending);
        let msg = lock(&said).clone().unwrap_or_default();
        (opens.load(Relaxed), msg)
    }

    /// Fond dont chaque capture a un drapeau d'arrêt et horodate ses images
    /// depuis son ouverture, comme la vraie ; l'encodeur note les `pts_us`.
    struct Reopening {
        feeds: Mutex<Vec<Feed>>,
        flags: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>,
        pts: Arc<Mutex<Vec<u64>>>,
        /// Identifiants des sources ouvertes, dans l'ordre.
        opened: Mutex<Vec<String>>,
        /// Sources dont l'ouverture échoue.
        refuse: Mutex<Vec<String>>,
    }

    struct Flagged(Arc<std::sync::atomic::AtomicBool>);

    impl Capturing for Flagged {
        fn ended(&self) -> bool {
            self.0.load(Relaxed)
        }
        fn failed(&self) -> bool {
            self.0.load(Relaxed)
        }
    }

    struct PtsEnc(Arc<Mutex<Vec<u64>>>);

    impl Encoder for PtsEnc {
        fn encode(&mut self, f: &Frame, key: bool) -> Result<Vec<EncodedFrame>, CodecError> {
            lock(&self.0).push(f.pts_us);
            Ok(vec![EncodedFrame { codec: Codec::H264, keyframe: key, ts90k: 0, data: vec![0; 100] }])
        }
        fn set_bitrate(&mut self, _: u32) {}
    }

    impl VideoBackend for Reopening {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, source: &Source, _: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            if lock(&self.refuse).contains(&source.id) {
                return Err(CaptureError::NotFound);
            }
            lock(&self.opened).push(source.id.clone());
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            lock(&self.flags).push(flag.clone());
            lock(&self.feeds).push(on_frame);
            Ok(Box::new(Flagged(flag)))
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            Some(Box::new(PtsEnc(self.pts.clone())))
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    #[test]
    fn timestamps_keep_growing_after_the_capture_is_reopened() {
        let backend = Arc::new(Reopening { feeds: Mutex::new(Vec::new()), flags: Mutex::new(Vec::new()), pts: Arc::new(Mutex::new(Vec::new())), opened: Mutex::new(Vec::new()), refuse: Mutex::new(Vec::new()) });
        let report: Report = Arc::new(|_| {});
        let (net, _rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        let wait = |ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(20), "le fil d'envoi ne suit pas");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        // Image I420 minuscule, horodatée depuis l'ouverture de sa capture.
        let feed = |index: usize, since: Instant| {
            let frame = Frame { width: 8, height: 4, pts_us: since.elapsed().as_micros() as u64, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } };
            if let Some(f) = lock(&backend.feeds).get_mut(index) {
                f(frame);
            }
        };
        wait(&|| lock(&backend.feeds).len() == 1);
        let opened = Instant::now();
        for n in 1..=8 {
            feed(0, opened);
            wait(&|| lock(&backend.pts).len() >= n);
            std::thread::sleep(Duration::from_millis(10));
        }
        // Panne de la première capture : le fil la rouvre au bout d'un moment.
        lock(&backend.flags)[0].store(true, Relaxed);
        wait(&|| lock(&backend.feeds).len() == 2);
        let before = lock(&backend.pts).len();
        let reopened = Instant::now();
        for n in 1..=8 {
            std::thread::sleep(Duration::from_millis(5));
            feed(1, reopened);
            wait(&|| lock(&backend.pts).len() > before + n - 1);
        }
        drop(sending);
        let pts = lock(&backend.pts).clone();
        for pair in pts[before - 1..].windows(2) {
            assert!(pair[1] >= pair[0] + 1_000, "images collées à quelques microsecondes : {:?}", &pts[before - 1..]);
        }
    }

    /// Instant `k` relevés après `t0`.
    fn at(t0: Instant, k: u32) -> Instant {
        t0 + STALL_TICK * k
    }

    #[test]
    fn stall_is_fine_while_images_keep_coming() {
        let t0 = Instant::now();
        let mut st = Stall::new(t0, 0);
        for k in 1..=3 * STALL_TICKS {
            assert_eq!(st.check(at(t0, k), k), StallVerdict::Fine);
        }
    }

    #[test]
    fn stall_reopens_after_the_silent_ticks_then_gives_up() {
        let t0 = Instant::now();
        let mut st = Stall::new(t0, 7);
        for k in 1..STALL_TICKS {
            assert_eq!(st.check(at(t0, k), 7), StallVerdict::Fine, "relevé {k}");
        }
        assert_eq!(st.check(at(t0, STALL_TICKS), 7), StallVerdict::Reopen);
        let now = at(t0, STALL_TICKS);
        st.rearm(now, 7);
        for k in 1..STALL_TICKS {
            assert_eq!(st.check(at(now, k), 7), StallVerdict::Fine);
        }
        assert_eq!(st.check(at(now, STALL_TICKS), 7), StallVerdict::GiveUp);
    }

    #[test]
    fn stall_reopens_again_when_the_next_block_is_a_minute_later() {
        let t0 = Instant::now();
        let mut st = Stall::new(t0, 0);
        for k in 1..=STALL_TICKS {
            st.check(at(t0, k), 0);
        }
        let now = at(t0, STALL_TICKS);
        st.rearm(now, 0);
        // Des images reviennent, puis plus rien, bien plus d'une minute après.
        let later = now + REOPEN_SPACING + Duration::from_secs(1);
        assert_eq!(st.check(later, 5), StallVerdict::Fine);
        let mut verdict = StallVerdict::Fine;
        for k in 1..=STALL_TICKS {
            verdict = st.check(at(later, k), 5);
        }
        assert_eq!(verdict, StallVerdict::Reopen);
    }

    #[test]
    fn stall_ignores_readings_that_come_too_soon() {
        let t0 = Instant::now();
        let mut st = Stall::new(t0, 0);
        for q in 1..=4 * (STALL_TICKS - 1) {
            assert_eq!(st.check(t0 + STALL_TICK * q / 4, 0), StallVerdict::Fine);
        }
    }

    #[test]
    fn stall_rearms_after_a_long_gap_between_readings() {
        let t0 = Instant::now();
        let mut st = Stall::new(t0, 0);
        let gap = t0 + STALL_GAP + Duration::from_millis(1);
        assert_eq!(st.check(gap, 0), StallVerdict::Fine);
        for k in 1..STALL_TICKS {
            assert_eq!(st.check(at(gap, k), 0), StallVerdict::Fine);
        }
        assert_eq!(st.check(at(gap, STALL_TICKS), 0), StallVerdict::Reopen);
    }

    /// Échecs rapportés : (caméra, texte).
    type Said = Arc<Mutex<Vec<(bool, String)>>>;

    /// Envoi d'une source sur le faux fond `Reopening` : rapport des échecs.
    fn start_on(backend: &Arc<Reopening>, source: &str, screen: bool) -> (Sending, Said, tmpsc::Receiver<VoiceCtl>) {
        let said = Arc::new(Mutex::new(Vec::new()));
        let s = said.clone();
        let report: Report = Arc::new(move |u| match u {
            VideoUp::CameraFailed(t) => lock(&s).push((true, t)),
            VideoUp::ShareFailed(t) => lock(&s).push((false, t)),
            _ => {}
        });
        let (net, rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some(source.into()),
            quality: if screen { Quality { width: 0, height: 0, fps: 60 } } else { Quality::HD_30 },
            screen,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: if screen { VideoUp::ShareFailed } else { VideoUp::CameraFailed },
        });
        (sending, said, rx)
    }

    fn reopening() -> Arc<Reopening> {
        Arc::new(Reopening { feeds: Mutex::new(Vec::new()), flags: Mutex::new(Vec::new()), pts: Arc::new(Mutex::new(Vec::new())), opened: Mutex::new(Vec::new()), refuse: Mutex::new(Vec::new()) })
    }

    fn wait_until(what: &str, ok: &dyn Fn() -> bool) {
        let t0 = Instant::now();
        while !ok() {
            assert!(t0.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tiny(pts_us: u64) -> Frame {
        Frame { width: 8, height: 4, pts_us, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } }
    }

    fn feed_to(backend: &Reopening, index: usize, pts_us: u64) {
        if let Some(f) = lock(&backend.feeds).get_mut(index) {
            f(tiny(pts_us));
        }
    }

    /// Partage d'écran sur le faux fond `Reopening`, avec les messages « à signaler » (`Problem`).
    fn start_share(backend: &Arc<Reopening>) -> (Sending, Arc<Mutex<Vec<String>>>, tmpsc::Receiver<VoiceCtl>) {
        let problems = Arc::new(Mutex::new(Vec::new()));
        let p = problems.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::Problem(t) | VideoUp::SwitchFailed { why: t, .. } = u {
                lock(&p).push(t);
            }
        });
        let (sending, rx) = start_share_with(backend, report);
        (sending, problems, rx)
    }

    fn start_share_with(backend: &Arc<Reopening>, report: Report) -> (Sending, tmpsc::Receiver<VoiceCtl>) {
        let (net, rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        (sending, rx)
    }

    /// Images clés, parmi celles que la connexion a reçues depuis le dernier vidage.
    fn keys_sent(rx: &mut tmpsc::Receiver<VoiceCtl>) -> usize {
        let mut keys = 0;
        while let Ok(m) = rx.try_recv() {
            if let VoiceCtl::Video(f) = m {
                keys += usize::from(f.keyframe);
            }
        }
        keys
    }

    /// Écarts d'exactement 16 000 µs entre images qui se suivent : celles de la
    /// nouvelle source, dont l'écart d'origine est conservé par le recalage.
    /// Sans recalage, elles seraient toutes ramenées à 1 µs après la précédente.
    fn true_gaps(pts: &[u64], after: u64) -> usize {
        let tail: Vec<u64> = pts.iter().copied().filter(|p| *p > after).collect();
        tail.windows(2).filter(|p| p[1] - p[0] == 16_000).count()
    }

    #[test]
    fn switching_the_source_keeps_the_clock_and_sends_one_key_frame() {
        let backend = reopening();
        let (sending, problems, mut rx) = start_share(&backend);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        // L'ancienne source compte depuis longtemps : son horloge est loin devant celle d'une capture neuve.
        let old = |n: u64| 10_000_000 + n * 16_000;
        for n in 1..=6 {
            feed_to(&backend, 0, old(n));
            wait_until("image encodée", &|| lock(&backend.pts).len() >= n as usize);
        }
        let _ = keys_sent(&mut rx);
        sending.switch("window:7", Quality::HD_30);
        // La nouvelle capture s'ouvre à côté de l'ancienne, qui sert encore.
        wait_until("nouvelle source ouverte", &|| lock(&backend.feeds).len() == 2);
        assert_eq!(*lock(&backend.opened), ["screen:1", "window:7"]);
        let before = lock(&backend.pts).len();
        feed_to(&backend, 0, old(7));
        wait_until("l'ancienne source encode encore", &|| lock(&backend.pts).len() > before);
        let old_last = lock(&backend.pts).iter().copied().max().unwrap_or(0);
        assert!(old_last >= old(7), "l'ancienne horloge est en avance : {old_last}");
        // Première image de la nouvelle : elle prend le relais, son horloge repart de zéro.
        for n in 0..8 {
            let seen = lock(&backend.pts).len();
            feed_to(&backend, 1, 1_000 + n * 16_000);
            wait_until("image de la nouvelle source encodée", &|| lock(&backend.pts).len() > seen);
        }
        drop(sending);
        let pts = lock(&backend.pts).clone();
        assert!(pts.windows(2).all(|p| p[1] > p[0]), "horodatages croissants sans retour en arrière : {pts:?}");
        assert!(true_gaps(&pts, old_last) >= 3, "les images de la nouvelle source gardent leur écart d'origine : {pts:?}");
        assert_eq!(keys_sent(&mut rx), 1, "une seule image clé pour la bascule");
        assert!(lock(&problems).is_empty(), "rien à signaler : {:?}", lock(&problems));
    }

    #[test]
    fn a_leftover_picture_of_the_old_source_does_not_set_the_clock_of_the_new_one() {
        let backend = reopening();
        let (sending, problems, _rx) = start_share(&backend);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        let old = |n: u64| 10_000_000 + n * 16_000;
        for n in 1..=6 {
            feed_to(&backend, 0, old(n));
            wait_until("image encodée", &|| lock(&backend.pts).len() >= n as usize);
        }
        let old_last = lock(&backend.pts).iter().copied().max().unwrap_or(0);
        // La nouvelle capture est ouverte à la main, avec le rappel normal : le résultat
        // est déposé avec une image de l'ancienne encore dans la boîte, d'un seul geste.
        let m = sending.mail.clone();
        let live: Box<dyn FnMut(Frame) + Send> = Box::new(move |f| {
            lock(&m.slot).frame = Some(f);
            m.ready.notify_one();
        });
        let b = backend.clone();
        let opening = std::thread::spawn(move || open_candidate(b.as_ref(), source_of("window:7").unwrap(), Quality::HD_30, live));
        wait_until("nouvelle source ouverte", &|| lock(&backend.feeds).len() == 2);
        feed_to(&backend, 1, 1_000);
        let Ok(cand) = opening.join().unwrap() else { panic!("la nouvelle source devait s'ouvrir") };
        let stale = old(8);
        {
            let mut s = lock(&sending.mail.slot);
            s.frame = Some(tiny(stale));
            s.switched = Some(Ok(cand));
        }
        sending.mail.ready.notify_one();
        for n in 1..8 {
            let seen = lock(&backend.pts).len();
            // La première image est celle gardée par la porte : elle part seule, les suivantes en direct.
            wait_until("image de la nouvelle source encodée", &|| lock(&backend.pts).len() > seen);
            feed_to(&backend, 1, 1_000 + n * 16_000);
        }
        wait_until("dernière image encodée", &|| lock(&backend.pts).len() >= 14);
        drop(sending);
        let pts = lock(&backend.pts).clone();
        assert!(!pts.contains(&stale), "l'image de l'ancienne source est jetée : {pts:?}");
        assert!(pts.windows(2).all(|p| p[1] > p[0]), "horodatages croissants : {pts:?}");
        assert!(true_gaps(&pts, old_last) >= 3, "la nouvelle horloge est recalée sur sa propre première image : {pts:?}");
        assert!(lock(&problems).is_empty(), "rien à signaler : {:?}", lock(&problems));
    }

    /// L'échec d'une bascule dit à l'interface quelle source sert encore, et une
    /// demande de la source en service ne rouvre rien.
    #[test]
    fn a_failed_switch_tells_which_source_is_still_running() {
        let backend = reopening();
        lock(&backend.refuse).push("window:9".into());
        let said: Arc<Mutex<Vec<VideoUp>>> = Arc::default();
        let s = said.clone();
        let report: Report = Arc::new(move |u| lock(&s).push(u));
        let (sending, _rx) = start_share_with(&backend, report);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        feed_to(&backend, 0, 10_000);
        wait_until("image encodée", &|| !lock(&backend.pts).is_empty());
        sending.switch("window:9", Quality::FHD_30);
        wait_until("échec rapporté", &|| lock(&said).iter().any(|u| matches!(u, VideoUp::SwitchFailed { .. })));
        let failed = lock(&said).iter().find_map(|u| if let VideoUp::SwitchFailed { wanted, kept, .. } = u { Some((wanted.clone(), kept.clone())) } else { None });
        assert_eq!(failed, Some((("window:9".to_string(), Quality::FHD_30), ("screen:1".to_string(), Quality { width: 0, height: 0, fps: 60 }))));
        // L'interface redemande la source en service (retour après l'échec) : rien ne s'ouvre.
        sending.switch("screen:1", Quality { width: 0, height: 0, fps: 60 });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*lock(&backend.opened), ["screen:1"], "aucune capture rouverte pour la source déjà en service");
        assert_eq!(lock(&said).iter().filter(|u| matches!(u, VideoUp::SwitchFailed { .. })).count(), 1, "et rien à signaler");
        // Un nouvel essai de la source refusée, lui, repart.
        sending.switch("window:9", Quality::FHD_30);
        wait_until("nouvel essai", &|| lock(&said).iter().filter(|u| matches!(u, VideoUp::SwitchFailed { .. })).count() == 2);
        drop(sending);
    }

    #[test]
    fn a_new_source_that_cannot_open_leaves_the_old_one_running() {
        let backend = reopening();
        lock(&backend.refuse).push("window:9".into());
        let (sending, problems, _rx) = start_share(&backend);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        feed_to(&backend, 0, 10_000);
        wait_until("image encodée", &|| !lock(&backend.pts).is_empty());
        sending.switch("window:9", Quality::FHD_30);
        wait_until("message de l'échec", &|| !lock(&problems).is_empty());
        let lang = crate::i18n::language();
        assert_eq!(lock(&problems)[0], vf::switch_failed(lang, st::ERR_GONE.get(lang)));
        let before = lock(&backend.pts).len();
        feed_to(&backend, 0, 30_000);
        wait_until("l'ancienne source continue", &|| lock(&backend.pts).len() > before);
        assert_eq!(lock(&backend.feeds).len(), 1, "aucune capture de remplacement");
        drop(sending);
    }

    #[test]
    fn a_new_source_that_sends_no_picture_in_time_is_given_up() {
        let backend = reopening();
        let (sending, problems, _rx) = start_share(&backend);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        feed_to(&backend, 0, 10_000);
        wait_until("image encodée", &|| !lock(&backend.pts).is_empty());
        sending.switch("window:silent", Quality::HD_30);
        // Ouverte, mais muette : elle est abandonnée au bout du délai.
        wait_until("message de l'abandon", &|| !lock(&problems).is_empty());
        let lang = crate::i18n::language();
        assert_eq!(lock(&problems)[0], vf::switch_failed(lang, vt::SWITCH_SILENT.get(lang)));
        assert_eq!(*lock(&backend.opened), ["screen:1", "window:silent"]);
        let before = lock(&backend.pts).len();
        feed_to(&backend, 0, 40_000);
        wait_until("l'ancienne source continue", &|| lock(&backend.pts).len() > before);
        // Une image tardive de la capture abandonnée ne change rien.
        feed_to(&backend, 1, 1);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(lock(&problems).len(), 1);
        drop(sending);
    }

    #[test]
    fn a_camera_that_stops_sending_is_reopened_then_turned_off() {
        let backend = reopening();
        let (sending, said, _rx) = start_on(&backend, "camera:x", false);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        for n in 1..=10 {
            feed_to(&backend, 0, n * 33_000);
            wait_until("image encodée", &|| lock(&backend.pts).len() >= n as usize);
        }
        wait_until("caméra jamais éteinte", &|| !lock(&said).is_empty());
        assert_eq!(lock(&said)[0], (true, vt::CAMERA_STALLED.get(crate::i18n::language()).to_string()));
        assert_eq!(lock(&backend.feeds).len(), 2, "une réouverture, pas plus");
        std::thread::sleep(STALL_TICK * STALL_TICKS * 2);
        assert_eq!(lock(&backend.feeds).len(), 2);
        drop(sending);
    }

    #[test]
    fn a_camera_that_never_sends_is_turned_off_with_a_message() {
        let backend = reopening();
        let (sending, said, mut rx) = start_on(&backend, "camera:x", false);
        wait_until("caméra jamais éteinte", &|| !lock(&said).is_empty());
        assert_eq!(lock(&said)[0], (true, vt::CAMERA_STALLED.get(crate::i18n::language()).to_string()));
        assert_eq!(lock(&backend.feeds).len(), 2);
        drop(sending);
        while let Ok(m) = rx.try_recv() {
            assert!(!matches!(m, VoiceCtl::VideoState { active: true, .. }), "caméra annoncée sans image");
        }
    }

    #[test]
    fn a_camera_that_comes_back_after_the_reopen_keeps_running() {
        let backend = reopening();
        let (sending, said, _rx) = start_on(&backend, "camera:x", false);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        for n in 1..=10 {
            feed_to(&backend, 0, n * 33_000);
            wait_until("image encodée", &|| lock(&backend.pts).len() >= n as usize);
        }
        wait_until("réouverture", &|| lock(&backend.feeds).len() == 2);
        // L'image figée est redonnée à l'encodeur pendant l'attente de la nouvelle caméra.
        let before = lock(&backend.pts).len();
        wait_until("images redonnées", &|| lock(&backend.pts).len() >= before + 2);
        let from = lock(&backend.pts).len() - 1;
        // Horloge de la nouvelle caméra : 0 à sa première image.
        let start = Instant::now();
        feed_to(&backend, 1, 0);
        while start.elapsed() < STALL_TICK * 20 {
            std::thread::sleep(STALL_TICK / 2);
            feed_to(&backend, 1, start.elapsed().as_micros() as u64);
        }
        drop(sending);
        assert!(lock(&said).is_empty(), "caméra éteinte : {:?}", lock(&said));
        assert_eq!(lock(&backend.feeds).len(), 2);
        let pts = lock(&backend.pts).clone();
        for pair in pts[from..].windows(2) {
            assert!(pair[1] >= pair[0] + 1_000, "images collées : {:?}", &pts[from..]);
        }
    }

    #[test]
    fn a_still_screen_is_never_reopened() {
        let backend = reopening();
        let (sending, said, _rx) = start_on(&backend, "screen:1", true);
        wait_until("première ouverture", &|| lock(&backend.feeds).len() == 1);
        feed_to(&backend, 0, 0);
        std::thread::sleep(STALL_TICK * 20);
        drop(sending);
        assert_eq!(lock(&backend.feeds).len(), 1);
        assert!(lock(&said).is_empty());
    }

    #[test]
    fn graphics_failure_reopens_once_then_reports_a_distinct_message() {
        let (opens, msg) = share_dead(true);
        assert_eq!(opens, 2, "une réouverture, pas plus");
        assert_eq!(msg, vt::CAPTURE_BROKEN.get(crate::i18n::language()));
    }

    #[test]
    fn vanished_source_is_reported_without_reopening() {
        let (opens, msg) = share_dead(false);
        assert_eq!(opens, 1);
        assert_eq!(msg, vt::SOURCE_ENDED.get(crate::i18n::language()));
    }

    #[test]
    fn bitrate_follows_the_real_frame_rate_when_the_pipeline_is_behind() {
        let base = 18_000_000;
        assert_eq!(tuned_bitrate(base, 60, 60, true), base);
        assert_eq!(tuned_bitrate(base, 60, 45, true), 24_000_000);
        assert_eq!(tuned_bitrate(base, 60, 30, true), 36_000_000);
        assert_eq!(tuned_bitrate(base, 60, 10, true), 36_000_000, "jamais plus du double");
        // Écran immobile : peu d'images, mais la chaîne n'est pas en retard.
        assert_eq!(tuned_bitrate(base, 60, 5, false), base);
        assert_eq!(tuned_bitrate(base, 60, 0, true), base);
    }

    #[test]
    fn bitrate_drops_under_loss_and_comes_back() {
        let mut p = Pace::FULL;
        for _ in 0..10 {
            p.step(20);
        }
        assert_eq!(p.pressure, 0.25, "jamais sous le quart");
        let mut q = Pace { pressure: 0.5, ..Pace::FULL };
        q.step(3);
        assert_eq!(q.pressure, 0.5, "quelques pertes : on ne bouge pas");
        // Le niveau qui a cassé (le plein débit) est retenu : remontée jusqu'à un cinquième en dessous…
        assert_eq!(p.cap, 0.8);
        for _ in 0..CAP_HOLD {
            p.step(0);
        }
        assert_eq!(p.pressure, 0.8, "sous le niveau qui a cassé pendant une minute");
        // … puis le plafond remonte doucement jusqu'au débit plein.
        for _ in 0..10 {
            p.step(1);
        }
        assert_eq!((p.pressure, p.cap), (1.0, 1.0), "revenu au débit plein, 1 % de pertes n'y change rien");
    }

    #[test]
    fn heavy_loss_halves_at_once_and_the_tail_does_not_lower_the_cap() {
        let mut p = Pace::FULL;
        p.step(100);
        assert_eq!((p.pressure, p.cap), (0.5, 0.8));
        // Queue de l'engorgement : le débit baisse encore, pas le plafond.
        p.step(60);
        assert_eq!((p.pressure, p.cap), (0.25, 0.8));
        // Remonté sous le plafond, il recasse : le plafond descend d'un cran.
        for _ in 0..10 {
            p.step(0);
        }
        assert_eq!(p.pressure, 0.8);
        p.step(10);
        assert!((p.cap - 0.64).abs() < 1e-6 && (p.pressure - 0.56).abs() < 1e-6, "{p:?}");
    }

    /// Aperçu du direct : le premier part après 10 s, puis un toutes les 5 minutes.
    #[test]
    fn the_stream_preview_is_due_after_ten_seconds_then_every_five_minutes() {
        let t0 = Instant::now();
        let mut clock = PreviewClock::new(t0);
        assert!(!clock.due(t0), "pas de première image");
        assert!(!clock.due(t0 + Duration::from_secs(9)));
        let first = t0 + Duration::from_secs(10);
        assert!(clock.due(first));
        assert!(!clock.due(first), "une fois par échéance");
        assert!(!clock.due(first + Duration::from_secs(299)));
        assert!(clock.due(first + Duration::from_secs(300)));
    }

    /// L'aperçu est un JPEG qui tient dans 640×360, aux proportions de l'image encodée.
    #[test]
    fn the_stream_preview_is_a_small_jpeg_of_the_encoded_frame() {
        let (w, h) = (1920usize, 1080usize);
        let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Bgra((0..w * h).flat_map(|i| [(i % w) as u8, 40, 200, 255]).collect()) };
        let jpeg = preview_jpeg(&frame).expect("jpeg");
        assert_eq!(&jpeg[..3], &[0xff, 0xd8, 0xff], "signature JPEG");
        assert!(jpeg.len() < crate::state::video::MAX_PREVIEW_JPEG, "{} octets", jpeg.len());
        let img = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).expect("relisible");
        assert_eq!((img.width(), img.height()), (640, 360));
        // Image incohérente : rien.
        let bad = Frame { width: 64, height: 64, pts_us: 0, data: FrameData::Bgra(vec![0; 10]) };
        assert!(preview_jpeg(&bad).is_none());
    }

    #[test]
    fn a_still_screen_is_fed_again_to_the_encoder() {
        // Une seule image de la capture, puis plus rien : l'encodeur la
        // reçoit encore, pour l'affiner et pour servir une image clé demandée.
        let (tries, _) = share_4k(3840, 1);
        assert_eq!(tries[0], (3840, false));
        let (tries, _) = share_still(10);
        assert!(tries.len() >= 10 && tries.iter().all(|t| *t == (3840, false)), "{tries:?}");
    }

    #[test]
    fn nothing_is_encoded_while_the_send_queue_is_full() {
        // File d'une place, déjà occupée : l'encodeur ne reçoit aucune image
        // (ni image clé forcée) ; la place libérée, il reprend par une image clé.
        let tries = Arc::new(Mutex::new(Vec::new()));
        let backend = Arc::new(Fake { hard_max: 3840, feed: Mutex::new(None), tries: tries.clone() });
        let report: Report = Arc::new(|_| {});
        let (net, mut rx) = tmpsc::channel(1);
        net.try_send(VoiceCtl::RequestKeyframe(1)).unwrap();
        // L'annonce de la taille passe par son propre canal, pas par la file pleine.
        let (ann, _ann_rx) = tmpsc::unbounded_channel();
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: Some(ann),
            report,
            fail: VideoUp::ShareFailed,
        });
        let wait = |ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(20), "le fil d'envoi ne suit pas");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&|| lock(&backend.feed).is_some());
        let (w, h) = (3840usize, 2160usize);
        let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: vec![0; w * h], u: vec![0; w * h / 4], v: vec![0; w * h / 4] } };
        let feed = |n: usize| {
            for _ in 0..n {
                if let Some(f) = lock(&backend.feed).as_mut() {
                    f(frame.clone());
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        feed(4);
        std::thread::sleep(Duration::from_millis(300));
        assert!(lock(&tries).is_empty(), "image encodée malgré la file pleine : {:?}", lock(&tries));
        assert!(matches!(rx.try_recv(), Ok(VoiceCtl::RequestKeyframe(1))));
        feed(2);
        wait(&|| !lock(&tries).is_empty());
        let first = loop {
            if let Ok(VoiceCtl::Video(f)) = rx.try_recv() {
                break f;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(first.keyframe, "la première image encodée est une image clé");
        drop(sending);
    }

    #[test]
    fn a_moving_source_is_never_doubled() {
        let period = Duration::from_micros(1_000_000 / 60);
        // Source qui bouge : la capture livre toutes les 14 à 21 ms selon
        // l'écran ; la minuterie de l'image redonnée ne doit pas passer devant.
        assert!(repeat_wait(period, 60, 0, false) >= Duration::from_millis(100));
        assert!(repeat_wait(Duration::from_millis(200), 5, 0, false) >= Duration::from_millis(800), "cadence lente : quatre périodes");
        // Source immobile : affinée à la cadence voulue, puis une image par seconde.
        assert_eq!(repeat_wait(period, 60, 1, false), period);
        assert_eq!(repeat_wait(period, 60, 60 * REFINE_SECS - 1, false), period);
        assert_eq!(repeat_wait(period, 60, 60 * REFINE_SECS, false), Duration::from_secs(1));
        // Image clé demandée : servie sans attendre, où qu'on en soit.
        assert_eq!(repeat_wait(period, 60, 0, true), period);
        assert_eq!(repeat_wait(period, 60, 60 * REFINE_SECS, true), period);
    }

    #[test]
    fn a_few_pixels_of_difference_keep_the_encoder() {
        assert!(close_enough((1920, 1078), (1920, 1080)) && close_enough((1920, 1080), (1920, 1078)));
        assert!(close_enough((1912, 1088), (1920, 1080)));
        assert!(!close_enough((1920, 1070), (1920, 1080)) && !close_enough((1280, 720), (1920, 1080)));
        // BGRA : chaque pixel porte sa position, pour suivre lignes et colonnes.
        let bgra = |w: u32, h: u32| Frame { width: w, height: h, pts_us: 3, data: FrameData::Bgra((0..h).flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect()) };
        let at = |f: &Frame, x: u32, y: u32| match &f.data {
            FrameData::Bgra(b) => (b[((y * f.width + x) * 4) as usize], b[((y * f.width + x) * 4 + 1) as usize]),
            FrameData::I420 { .. } | FrameData::Nv12 { .. } => panic!("bgra attendu"),
        };
        let mut s = Reducer::default();
        // Deux lignes de moins que l'encodeur : la dernière est répétée, rien n'est remis à l'échelle.
        let out = scaled(bgra(12, 6), 12, 8, &mut s).unwrap_or_else(|| panic!("bordée"));
        assert!(out.is_consistent() && out.pts_us == 3);
        assert_eq!((at(&out, 0, 0), at(&out, 11, 5), at(&out, 11, 6), at(&out, 3, 7)), ((0, 0), (11, 5), (11, 5), (3, 5)));
        // Deux lignes de plus : coupées en bas.
        let out = scaled(bgra(12, 8), 12, 6, &mut s).unwrap_or_else(|| panic!("coupée"));
        assert!(out.is_consistent());
        assert_eq!((at(&out, 0, 0), at(&out, 11, 5)), ((0, 0), (11, 5)));
        // Colonnes en plus et lignes en moins, puis l'inverse.
        let out = scaled(bgra(10, 8), 14, 6, &mut s).unwrap_or_else(|| panic!("élargie"));
        assert!(out.is_consistent());
        assert_eq!((at(&out, 9, 5), at(&out, 10, 5), at(&out, 13, 0), at(&out, 0, 3)), ((9, 5), (9, 5), (9, 0), (0, 3)));
        let out = scaled(bgra(14, 6), 10, 8, &mut s).unwrap_or_else(|| panic!("resserrée"));
        assert!(out.is_consistent());
        assert_eq!((at(&out, 9, 0), at(&out, 9, 5), at(&out, 9, 7), at(&out, 4, 6)), ((9, 0), (9, 5), (9, 5), (4, 5)));
        // I420 : les trois plans suivent.
        let i420 = Frame { width: 8, height: 4, pts_us: 7, data: FrameData::I420 { y: (0..32).collect(), u: (0..8).collect(), v: (8..16).collect() } };
        let out = scaled(i420, 8, 6, &mut s).unwrap_or_else(|| panic!("i420"));
        assert!(out.is_consistent() && out.pts_us == 7);
        match &out.data {
            FrameData::I420 { y, u, v } => {
                assert_eq!((&y[24..32], &y[32..40], &y[40..48]), (&y[24..32], &y[24..32], &y[24..32]));
                assert_eq!((&u[..8], &u[8..12], &v[8..12]), (&(0..8).collect::<Vec<u8>>()[..], &[4u8, 5, 6, 7][..], &[12u8, 13, 14, 15][..]));
            }
            FrameData::Bgra(_) | FrameData::Nv12 { .. } => panic!("i420 attendu"),
        }
        let short = Frame { width: 8, height: 4, pts_us: 0, data: FrameData::Bgra(vec![0; 8]) };
        assert!(scaled(short, 8, 6, &mut s).is_none());
    }

    #[test]
    fn the_encoder_survives_a_window_that_changes_by_two_pixels() {
        // Fenêtre partagée dont la hauteur alterne entre 1078 et 1080 : un
        // seul encodeur ouvert, toutes les images à sa taille.
        let opened = Arc::new(Mutex::new(Vec::new()));
        let tries = Arc::new(Mutex::new(Vec::new()));
        struct Win {
            feed: Mutex<Option<Feed>>,
            opened: Arc<Mutex<Vec<(u32, u32)>>>,
            tries: Arc<Mutex<Vec<(u32, bool)>>>,
        }
        struct SizedEnc(Arc<Mutex<Vec<(u32, bool)>>>);
        impl Encoder for SizedEnc {
            fn encode(&mut self, f: &Frame, key: bool) -> Result<Vec<EncodedFrame>, CodecError> {
                lock(&self.0).push((f.height, key));
                Ok(vec![EncodedFrame { codec: Codec::H264, keyframe: key, ts90k: 0, data: vec![0; 100] }])
            }
            fn set_bitrate(&mut self, _: u32) {}
            fn software(&self) -> bool {
                false
            }
        }
        impl VideoBackend for Win {
            fn cameras(&self) -> Vec<Source> {
                Vec::new()
            }
            fn open(&self, _: &Source, _: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
                *lock(&self.feed) = Some(on_frame);
                Ok(Box::new(Alive))
            }
            fn encoder(&self, _: Codec, w: u32, h: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
                lock(&self.opened).push((w, h));
                Some(Box::new(SizedEnc(self.tries.clone())))
            }
            fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
                None
            }
            fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
                None
            }
        }
        let backend = Arc::new(Win { feed: Mutex::new(None), opened: opened.clone(), tries: tries.clone() });
        let (net, mut rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("window:1".into()),
            quality: Quality::FHD_60,
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report: Arc::new(|_| {}),
            fail: VideoUp::ShareFailed,
        });
        let wait = |ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(20), "le fil d'envoi ne suit pas");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&|| lock(&backend.feed).is_some());
        let heights = [1078u32, 1080, 1078, 1080, 1080, 1078];
        for (n, h) in heights.into_iter().enumerate() {
            let frame = Frame { width: 1920, height: h, pts_us: n as u64 * 16_667, data: FrameData::Bgra(vec![0; 1920 * h as usize * 4]) };
            if let Some(feed) = lock(&backend.feed).as_mut() {
                feed(frame);
            }
            wait(&|| lock(&tries).len() > n);
        }
        drop(sending);
        let mut announced = Vec::new();
        while let Ok(m) = rx.try_recv() {
            if let VoiceCtl::VideoState { width, height, .. } = m {
                announced.push((width, height));
            }
        }
        assert_eq!(*lock(&opened), vec![(1920, 1078)], "un seul encodeur, à la première taille");
        assert_eq!(announced, vec![(1920, 1078)], "définition annoncée une seule fois");
        let tries = lock(&tries).clone();
        assert!(tries.len() >= heights.len() && tries.iter().all(|(h, _)| *h == 1078), "{tries:?}");
        assert_eq!(tries.iter().filter(|(_, key)| *key).count(), 1, "une seule image clé : la première");
    }

    #[test]
    fn a_failing_graphics_encoder_steps_down_before_software() {
        assert!(Quality { width: 0, height: 0, fps: 60 }.is_source());
        // La carte graphique lâche en 4K et en 1440p mais tient en 1080p : elle
        // sert en 1080p, l'encodeur logiciel (720p) ne sert jamais.
        let (tries, said) = share_4k(1920, 6);
        assert_eq!(tries[..6], [(3840, false), (3840, false), (2560, false), (2560, false), (1920, false), (1920, false)]);
        assert!(tries[6..].iter().all(|t| *t == (1920, false)), "{tries:?}");
        assert_eq!(said, vec![vf::lowered_why(crate::i18n::language(), 1920, 1080, "erreur du codec : panne d'essai")]);
        // Elle lâche partout : encodeur logiciel en 720p, et le message dit pourquoi.
        let (tries, said) = share_4k(0, 8);
        assert_eq!(tries[..6], [(3840, false), (3840, false), (2560, false), (2560, false), (1920, false), (1920, false)]);
        assert!(tries.len() >= 8 && tries[6..].iter().all(|t| *t == (1280, true)), "{tries:?}");
        assert!(said.iter().any(|t| t.contains("panne d'essai")), "{said:?}");
    }

    #[test]
    fn extra_codecs_follow_the_setting() {
        let opts = crate::voice::Options::real();
        let offer = |c: &VoiceConfig, k| c.video_codecs.iter().copied().find(|o| o.codec == k);
        set_extra_codecs(false);
        let off = voice_config(&opts);
        assert!(offer(&off, Codec::H264).is_some());
        assert!(offer(&off, Codec::Vp9).is_none() && offer(&off, Codec::Av1).is_none());
        set_extra_codecs(true);
        let on = voice_config(&opts);
        set_extra_codecs(false);
        let (_, dec) = opts.video.codecs();
        for k in [Codec::Vp9, Codec::Av1] {
            assert_eq!(offer(&on, k).is_some(), dec.contains(&k), "{k:?}");
            // Reçu seulement, jamais envoyé.
            assert!(offer(&on, k).is_none_or(|o| o.decode && !o.encode));
        }
        assert_eq!(extra_codecs_available(), dec.iter().any(|c| matches!(c, Codec::Vp9 | Codec::Av1)));
    }

    #[test]
    fn levels_and_sizes() {
        assert_eq!(LEVELS[first_level(Quality::HD_30)], (1280, 720));
        assert_eq!(LEVELS[first_level(Quality::FHD_60)], (1920, 1080));
        assert_eq!(first_level(Quality::SOURCE), 0);
        assert_eq!(LEVELS[first_level(Quality { width: 10, height: 10, fps: 30 })], (320, 180));
        assert_eq!(level_size(2560, 1440, first_level(Quality::HD_30)), (1280, 720));
        assert_eq!(level_size(640, 480, first_level(Quality::FHD_30)), (640, 480), "jamais agrandie");
        assert_eq!(bitrate(1920, 1080, 30, true), 4_976_640);
        assert_eq!(bitrate(1280, 720, 30, false), 1_382_400);
        // Le plafond d'un partage monte avec la définition et la cadence.
        assert_eq!(bitrate(1920, 1080, 60, true), 8_000_000);
        assert_eq!(bitrate(2560, 1440, 30, true), 8_847_360);
        assert_eq!(bitrate(2560, 1440, 60, true), 12_000_000);
        assert_eq!(bitrate(3840, 2160, 30, true), 14_000_000);
        assert_eq!(bitrate(3840, 2160, 60, true), 18_000_000);
        assert_eq!(bitrate(1920, 1080, 60, false), 2_500_000);
        assert_eq!(bitrate(16, 16, 1, false), 150_000);
        assert_eq!(source_of("window:12").map(|s| s.kind), Some(SourceKind::Window));
        assert_eq!(source_of("camera:\\\\?\\usb").map(|s| s.kind), Some(SourceKind::Camera));
        assert!(source_of("autre:1").is_none());
    }

    #[test]
    fn scaling_keeps_planes_consistent() {
        let mut s = Reducer::default();
        let i420 = Frame { width: 8, height: 4, pts_us: 7, data: FrameData::I420 { y: vec![9; 32], u: vec![1; 8], v: vec![2; 8] } };
        let out = scaled(i420, 4, 2, &mut s).unwrap_or_else(|| panic!("i420"));
        assert!(out.is_consistent() && out.pts_us == 7);
        let bgra = crate::state::video::test_pattern(64, 36, 0, 1);
        let out = scaled(bgra, 32, 18, &mut s).unwrap_or_else(|| panic!("bgra"));
        assert!(out.is_consistent());
        let short = Frame { width: 8, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![], u: vec![], v: vec![] } };
        assert!(scaled(short, 4, 2, &mut s).is_none());
    }

    // ---- L14 : copies et allocations de la capture à l'encodeur ----

    /// Réduction au plus proche voisin telle que l'écrivait l'ancienne version
    /// (une division par point), pour comparer.
    fn nearest(src: &[u8], (sw, sh): (usize, usize), (dw, dh): (usize, usize), px: usize) -> Vec<u8> {
        (0..dh).flat_map(|oy| (0..dw).map(move |ox| (oy * sh / dh) * sw + ox * sw / dw)).flat_map(|i| src[i * px..(i + 1) * px].to_vec()).collect()
    }

    /// Plan de `n` octets tous différents, pour suivre chaque point.
    fn ramp(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed)).collect()
    }

    #[test]
    fn the_camera_reduction_keeps_the_nearest_neighbour_planes() {
        capture::hold_spares();
        let (sw, sh, dw, dh) = (64usize, 36usize, 40usize, 22usize);
        let (cw, ch, dcw, dch) = (sw / 2, sh / 2, dw / 2, dh / 2);
        let mut r = Reducer::default();
        // I420 : mêmes plans que le calcul d'origine.
        let (y, u, v) = (ramp(sw * sh, 1), ramp(cw * ch, 2), ramp(cw * ch, 3));
        let f = Frame { width: sw as u32, height: sh as u32, pts_us: 5, data: FrameData::I420 { y: y.clone(), u: u.clone(), v: v.clone() } };
        let out = scaled(f, dw as u32, dh as u32, &mut r).unwrap_or_else(|| panic!("i420"));
        assert!(out.is_consistent() && out.pts_us == 5);
        match &out.data {
            FrameData::I420 { y: oy, u: ou, v: ov } => {
                assert_eq!(*oy, nearest(&y, (sw, sh), (dw, dh), 1));
                assert_eq!(*ou, nearest(&u, (cw, ch), (dcw, dch), 1));
                assert_eq!(*ov, nearest(&v, (cw, ch), (dcw, dch), 1));
            }
            _ => panic!("i420 attendu"),
        }
        // NV12 : la luminance comme avant, la chrominance par couples (U, V).
        let uv = ramp(2 * cw * ch, 4);
        let f = Frame { width: sw as u32, height: sh as u32, pts_us: 6, data: FrameData::Nv12 { y: y.clone(), uv: uv.clone() } };
        let out = scaled(f, dw as u32, dh as u32, &mut r).unwrap_or_else(|| panic!("nv12"));
        assert!(out.is_consistent() && out.pts_us == 6);
        match &out.data {
            FrameData::Nv12 { y: oy, uv: ouv } => {
                assert_eq!(*oy, nearest(&y, (sw, sh), (dw, dh), 1));
                assert_eq!(*ouv, nearest(&uv, (cw, ch), (dcw, dch), 2));
            }
            _ => panic!("nv12 attendu"),
        }
        // Un plan trop court est refusé.
        let short = Frame { width: sw as u32, height: sh as u32, pts_us: 0, data: FrameData::Nv12 { y: vec![0; 8], uv: vec![0; 8] } };
        assert!(scaled(short, dw as u32, dh as u32, &mut r).is_none());
    }

    #[test]
    fn the_reduction_draws_its_planes_from_the_reserve() {
        capture::hold_spares();
        capture::drop_spares();
        // Réserve amorcée avec deux tampons connus, de la taille des plans de sortie
        // (720p en NV12) : la réduction doit les reprendre, pas en allouer d'autres.
        let (sw, sh, dw, dh) = (1920usize, 1080usize, 1280usize, 720usize);
        let (known_y, known_uv) = (Vec::<u8>::with_capacity(dw * dh), Vec::<u8>::with_capacity(dw * dh / 2));
        let wanted = [known_y.as_ptr() as usize, known_uv.as_ptr() as usize];
        capture::recycle(Frame { width: 0, height: 0, pts_us: 0, data: FrameData::Nv12 { y: known_y, uv: known_uv } });
        let mut r = Reducer::default();
        // Une image source, de tampons à part (la réserve est amorcée à l'identique).
        let src = Frame { width: sw as u32, height: sh as u32, pts_us: 0, data: FrameData::Nv12 { y: vec![9; sw * sh], uv: vec![128; sw * sh / 2] } };
        let out = scaled(src, dw as u32, dh as u32, &mut r).unwrap_or_else(|| panic!("nv12"));
        let FrameData::Nv12 { y, uv } = &out.data else { panic!("nv12 attendu") };
        let mut got = [y.as_ptr() as usize, uv.as_ptr() as usize];
        got.sort_unstable();
        let mut wanted = wanted;
        wanted.sort_unstable();
        assert_eq!(got, wanted, "les plans de sortie viennent de la réserve");
        // Rendus, ils resservent à l'image suivante : cent images sans nouveau tampon de sortie.
        capture::recycle(out);
        for _ in 0..100 {
            let (mut y, mut uv) = (capture::spare(sw * sh), capture::spare(sw * sh / 2));
            y.resize(sw * sh, 9);
            uv.resize(sw * sh / 2, 128);
            let src = Frame { width: sw as u32, height: sh as u32, pts_us: 0, data: FrameData::Nv12 { y, uv } };
            let out = scaled(src, dw as u32, dh as u32, &mut r).unwrap_or_else(|| panic!("nv12"));
            capture::recycle(out);
        }
        assert!(capture::spare_count() <= 6);
        capture::drop_spares();
    }

    #[test]
    fn a_screen_frame_is_reduced_in_one_pass() {
        capture::hold_spares();
        capture::drop_spares();
        let f = crate::state::video::test_pattern(128, 72, 0, 1);
        let mut r = Reducer::default();
        let out = scaled(f, 64, 36, &mut r).unwrap_or_else(|| panic!("bgra"));
        assert!(out.is_consistent() && (out.width, out.height) == (64, 36));
        capture::drop_spares();
    }

    /// Capture d'essai : note les boîtes d'encodage que le fil d'envoi lui dit.
    struct Boxes(Arc<Mutex<Vec<(u32, u32)>>>);

    impl Capturing for Boxes {
        fn ended(&self) -> bool {
            false
        }
        fn fit_to(&self, w: u32, h: u32) {
            lock(&self.0).push((w, h));
        }
    }

    /// Carte graphique qui refuse d'ouvrir au-delà de `max_w` de large.
    struct Narrow {
        max_w: u32,
        feed: Mutex<Option<Feed>>,
        boxes: Arc<Mutex<Vec<(u32, u32)>>>,
        tries: Arc<Mutex<Vec<(u32, bool)>>>,
    }

    impl VideoBackend for Narrow {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            *lock(&self.feed) = Some(on_frame);
            Ok(Box::new(Boxes(self.boxes.clone())))
        }
        fn encoder(&self, _: Codec, w: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            (w <= self.max_w).then(|| Box::new(FakeEnc { fail: false, soft: false, tries: self.tries.clone() }) as Box<dyn Encoder>)
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    #[test]
    fn the_lowered_level_is_told_to_the_capture() {
        let (boxes, tries) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let backend = Arc::new(Narrow { max_w: 1300, feed: Mutex::new(None), boxes: boxes.clone(), tries: tries.clone() });
        let report: Report = Arc::new(|_| {});
        let (net, mut rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 60 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        let wait = |ok: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !ok() {
                assert!(t0.elapsed() < Duration::from_secs(20), "le fil d'envoi ne suit pas");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&|| lock(&backend.feed).is_some());
        let feed = |w: usize, h: usize| {
            let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::Bgra(vec![0; 4 * w * h]) };
            if let Some(f) = lock(&backend.feed).as_mut() {
                f(frame);
            }
        };
        // Écran en 1440p : la carte refuse 1440p et 1080p, tient 720p.
        feed(2560, 1440);
        wait(&|| !lock(&tries).is_empty());
        assert_eq!(*lock(&boxes), [(1280, 720)], "le palier retenu est dit à la capture, une seule fois");
        // La capture livre désormais à cette taille : rien n'est remis à l'échelle, rien n'est redit.
        feed(1280, 720);
        wait(&|| lock(&tries).len() >= 2);
        assert_eq!(*lock(&tries), [(1280, false), (1280, false)]);
        assert_eq!(*lock(&boxes), [(1280, 720)]);
        drop(sending);
        while rx.try_recv().is_ok() {}
        capture::drop_spares();
    }

    // ---- L07 : trous d'envoi, images clés différées, débit, repli, retard de décodage ----

    /// Fond d'essai : chaque image encodée est notée (moment, clé) ; l'encodeur
    /// de la carte graphique s'ouvre ou non selon `hardware`, sinon c'est un
    /// encodeur logiciel qui sert. Les ouvertures sont notées (largeur, hauteur, logiciel).
    struct Probe {
        feed: Mutex<Option<Feed>>,
        hardware: AtomicBool,
        opened: Mutex<Vec<(u32, u32, bool)>>,
        coded: Arc<Mutex<Vec<(Instant, bool)>>>,
    }

    struct ProbeEnc {
        soft: bool,
        coded: Arc<Mutex<Vec<(Instant, bool)>>>,
    }

    impl Encoder for ProbeEnc {
        fn encode(&mut self, _: &Frame, key: bool) -> Result<Vec<EncodedFrame>, CodecError> {
            lock(&self.coded).push((Instant::now(), key));
            Ok(vec![EncodedFrame { codec: Codec::H264, keyframe: key, ts90k: 0, data: vec![0; 100] }])
        }
        fn set_bitrate(&mut self, _: u32) {}
        fn software(&self) -> bool {
            self.soft
        }
    }

    impl Probe {
        fn new(hardware: bool) -> Arc<Probe> {
            Arc::new(Probe { feed: Mutex::new(None), hardware: AtomicBool::new(hardware), opened: Mutex::new(Vec::new()), coded: Arc::new(Mutex::new(Vec::new())) })
        }
        fn frame(&self, w: u32, h: u32) {
            let (w, h) = (w as usize, h as usize);
            let f = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y: vec![0; w * h], u: vec![0; w * h / 4], v: vec![0; w * h / 4] } };
            if let Some(feed) = lock(&self.feed).as_mut() {
                feed(f);
            }
        }
        fn coded(&self) -> Vec<(Instant, bool)> {
            lock(&self.coded).clone()
        }
    }

    impl VideoBackend for Probe {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            *lock(&self.feed) = Some(on_frame);
            Ok(Box::new(Alive))
        }
        fn encoder(&self, _: Codec, w: u32, h: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            let soft = !self.hardware.load(Relaxed);
            lock(&self.opened).push((w, h, soft));
            Some(Box::new(ProbeEnc { soft, coded: self.coded.clone() }))
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    fn start_probe(backend: &Arc<Probe>, quality: Quality, report: Report) -> (Sending, tmpsc::Receiver<VoiceCtl>) {
        let (net, rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality,
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report,
            fail: VideoUp::ShareFailed,
        });
        let t0 = Instant::now();
        while lock(&backend.feed).is_none() {
            assert!(t0.elapsed() < Duration::from_secs(20), "la capture ne s'ouvre pas");
            std::thread::sleep(Duration::from_millis(2));
        }
        (sending, rx)
    }

    fn until(what: &str, secs: u64, ok: &dyn Fn() -> bool) {
        let t0 = Instant::now();
        while !ok() {
            assert!(t0.elapsed() < Duration::from_secs(secs), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_held_send_feeds_no_encoder_and_resumes_on_a_key_frame_without_waiting() {
        let backend = Probe::new(true);
        let (sending, _rx) = start_probe(&backend, Quality { width: 0, height: 0, fps: 30 }, Arc::new(|_| {}));
        backend.frame(640, 360);
        until("première image", 20, &|| !backend.coded().is_empty());
        assert!(backend.coded()[0].1, "la première image est une image clé");
        // Pas de clé de bout en bout : l'encodeur n'est plus nourri, même par les images redonnées ni les demandes d'image clé.
        sending.hold(true);
        std::thread::sleep(Duration::from_millis(30));
        let before = backend.coded().len();
        for _ in 0..15 {
            backend.frame(640, 360);
            sending.keyframe();
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(backend.coded().len(), before, "rien n'est encodé pendant le trou");
        // La clé arrive : une image clé tout de suite, bien avant l'écart minimal de MIN_KEY_GAP.
        let at = Instant::now();
        sending.hold(false);
        backend.frame(640, 360);
        until("image clé de reprise", 5, &|| backend.coded().len() > before);
        let (when, key) = backend.coded()[before];
        assert!(key, "la reprise est une image clé");
        assert!(when.duration_since(at) < Duration::from_millis(250) && at.elapsed() < MIN_KEY_GAP + Duration::from_millis(400), "servie sans attendre MIN_KEY_GAP");
        drop(sending);
    }

    #[test]
    fn urgent_key_frame_skips_the_minimum_gap_but_an_ordinary_one_waits() {
        let backend = Probe::new(true);
        let (sending, _rx) = start_probe(&backend, Quality { width: 0, height: 0, fps: 30 }, Arc::new(|_| {}));
        backend.frame(640, 360);
        until("première image", 20, &|| !backend.coded().is_empty());
        let n = backend.coded().len();
        sending.keyframe();
        backend.frame(640, 360);
        until("image suivante", 5, &|| backend.coded().len() > n);
        assert!(!backend.coded()[n].1, "demande ordinaire : différée");
        let n = backend.coded().len();
        sending.keyframe_now();
        backend.frame(640, 360);
        until("image clé urgente", 5, &|| backend.coded().len() > n);
        assert!(backend.coded()[n].1, "demande urgente : servie tout de suite");
        drop(sending);
    }

    #[test]
    fn a_deferred_key_frame_does_not_double_the_images() {
        // Capture à 30 images/s pour 60 visées (la minuterie de répétition, à
        // +16,7 ms, bat donc toujours la capture, quelle que soit l'horloge du
        // système) et image clé redemandée toutes les 100 ms : pas plus de
        // quelques images encodées de plus que la capture, et peu d'images clés.
        let backend = Probe::new(true);
        let (sending, _rx) = start_probe(&backend, Quality { width: 0, height: 0, fps: 60 }, Arc::new(|_| {}));
        let t0 = Instant::now();
        let mut fed = 0u32;
        let mut next_key = t0;
        while t0.elapsed() < Duration::from_millis(2500) {
            backend.frame(320, 180);
            fed += 1;
            if Instant::now() >= next_key {
                sending.keyframe();
                next_key += Duration::from_millis(100);
            }
            std::thread::sleep(Duration::from_millis(33));
        }
        std::thread::sleep(Duration::from_millis(150));
        let coded = backend.coded();
        let keys = coded.iter().filter(|c| c.1).count();
        assert!(coded.len() as u32 <= fed + 3, "{} images encodées pour {fed} de la capture", coded.len());
        assert!(keys <= 3, "{keys} images clés en 2,5 s");
        drop(sending);
    }

    #[test]
    fn the_deferred_key_frame_keeps_its_own_due_time() {
        let t0 = Instant::now();
        let period = Duration::from_micros(1_000_000 / 30);
        let last = t0 + Duration::from_millis(300);
        let last_key = Some(t0 + Duration::from_millis(250));
        // Demandée trop tôt : l'échéance est celle de l'écart minimal, pas une période après la dernière image.
        assert_eq!(repeat_due(last, last_key, period, 30, 0, true, false), t0 + Duration::from_millis(250) + MIN_KEY_GAP);
        // Urgente, ou sans image clé précédente : servie à la période.
        assert_eq!(repeat_due(last, last_key, period, 30, 0, true, true), last + period);
        assert_eq!(repeat_due(last, None, period, 30, 0, true, false), last + period);
        // Pas de demande : la minuterie ordinaire.
        assert_eq!(repeat_due(last, last_key, period, 30, 0, false, false), last + repeat_wait(period, 30, 0, false));
        // Écart déjà écoulé : rien à attendre de plus.
        let old = Some(t0 - Duration::from_secs(5));
        assert_eq!(repeat_due(last, old, period, 30, 0, true, false), last + period);
    }

    #[test]
    fn a_content_at_30_images_for_60_is_tuned_up_with_hysteresis() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let (full, fps) = (8_000_000u32, 60u32);
        let mut t = Tune::default();
        // 30 images neuves par seconde, aucune redonnée : à la deuxième mesure, le double.
        assert_eq!(t.step(at(2), full, full, full, fps, 30, false, 0, false), None, "une seule mesure ne suffit pas");
        assert_eq!(t.step(at(4), full, full, full, fps, 30, false, 0, false), Some(16_000_000));
        // Déjà réglé : plus rien.
        assert_eq!(t.step(at(6), full, 16_000_000, full, fps, 30, false, 0, false), None);
        assert_eq!(t.step(at(8), full, 16_000_000, full, fps, 31, false, 0, false), None, "écart sous 20 %");
        // 60 images par seconde : aucun changement pour un encodeur au débit plein.
        let mut t = Tune::default();
        for s in [2, 4, 6, 8] {
            assert_eq!(t.step(at(s), full, full, full, fps, 60, false, 0, false), None);
        }
        // Écran immobile : beaucoup d'images redonnées, rien ne change.
        let mut t = Tune::default();
        for s in [2, 4, 6, 8] {
            assert_eq!(t.step(at(s), full, full, full, fps, 12, false, 80, false), None);
        }
        // Retour au plein débit : pas avant 6 s après le dernier réglage, sauf si le réseau fait baisser le débit.
        let mut t = Tune::default();
        t.step(at(2), full, full, full, fps, 30, false, 0, false);
        assert_eq!(t.step(at(4), full, full, full, fps, 30, false, 0, false), Some(16_000_000));
        assert_eq!(t.step(at(6), full, 16_000_000, full, fps, 60, false, 0, false), None, "moins de 6 s depuis le réglage");
        assert_eq!(t.step(at(10), full, 16_000_000, full, fps, 60, false, 0, false), Some(full));
        let mut t = Tune::default();
        t.step(at(2), full, full, full, fps, 30, false, 0, false);
        t.step(at(4), full, full, full, fps, 30, false, 0, false);
        assert_eq!(t.step(at(6), full, 16_000_000, full / 2, fps, 60, false, 0, true), Some(full / 2), "une baisse due au réseau n'attend pas");
        // Le comportement d'une chaîne en retard est inchangé.
        let mut t = Tune::default();
        assert_eq!(t.step(at(2), full, full, full, fps, 30, true, 0, false), Some(16_000_000));
    }

    #[test]
    fn a_software_encoder_opened_without_a_fallback_is_reported_and_the_hardware_retried() {
        let backend = Probe::new(false);
        let said = Arc::new(Mutex::new(Vec::new()));
        let s = said.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::Problem(t) = u {
                lock(&s).push(t);
            }
        });
        let (sending, _rx) = start_probe(&backend, Quality { width: 0, height: 0, fps: 30 }, report);
        // Source en 1080p : le logiciel ne tient que 720p, le palier est ramené et dit.
        backend.frame(1920, 1080);
        until("encodeur logiciel en 720p", 20, &|| lock(&backend.opened).contains(&(1280, 720, true)));
        until("message", 5, &|| !lock(&said).is_empty());
        assert_eq!(lock(&said)[0], vf::soft_encoder(crate::i18n::language(), vt::ENCODER_UNAVAILABLE.get(crate::i18n::language())));
        // Le matériel revient : l'image clé suivante repart en 1080p dessus (avec un délai d'essai, 150 ms ici).
        backend.hardware.store(true, Relaxed);
        let n = backend.coded().len();
        for _ in 0..60 {
            backend.frame(1920, 1080);
            std::thread::sleep(Duration::from_millis(20));
            if lock(&backend.opened).contains(&(1920, 1080, false)) {
                break;
            }
        }
        assert!(lock(&backend.opened).contains(&(1920, 1080, false)), "{:?}", lock(&backend.opened));
        until("image clé du retour", 5, &|| backend.coded().len() > n);
        backend.frame(1920, 1080);
        until("image après le retour", 5, &|| backend.coded().len() > n + 1);
        let after: Vec<bool> = backend.coded()[n..].iter().map(|c| c.1).collect();
        assert!(after.contains(&true), "le matériel reprend sur une image clé : {after:?}");
        drop(sending);
    }

    /// Capture d'essai qui réduit vraiment à la boîte dite par `fit_to`, comme
    /// celle de l'écran, et connaît la taille native de sa source.
    struct Reducing {
        boxed: Arc<Mutex<(u32, u32)>>,
        native: (u32, u32),
    }

    impl Capturing for Reducing {
        fn ended(&self) -> bool {
            false
        }
        fn fit_to(&self, w: u32, h: u32) {
            *lock(&self.boxed) = (w, h);
        }
        fn source_size(&self) -> Option<(u32, u32)> {
            Some(self.native)
        }
    }

    /// Fond dont la capture réduit vraiment ; les ouvertures sont notées (largeur, hauteur, logiciel).
    struct Shrinking {
        probe: Arc<Probe>,
        boxed: Arc<Mutex<(u32, u32)>>,
        native: (u32, u32),
    }

    impl VideoBackend for Shrinking {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, s: &Source, q: Quality, on_frame: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            self.probe.open(s, q, on_frame)?;
            Ok(Box::new(Reducing { boxed: self.boxed.clone(), native: self.native }))
        }
        fn encoder(&self, c: Codec, w: u32, h: u32, fps: u32, bps: u32) -> Option<Box<dyn Encoder>> {
            self.probe.encoder(c, w, h, fps, bps)
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            None
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    #[test]
    fn the_hardware_comes_back_once_at_the_size_of_the_restored_level() {
        // Écran 1080p, encodeur logiciel faute de matériel : palier ramené à 720p,
        // et la capture, qui réduit à la boîte dite, livre du 720p.
        let probe = Probe::new(false);
        let boxed = Arc::new(Mutex::new((0, 0)));
        let backend = Arc::new(Shrinking { probe: probe.clone(), boxed: boxed.clone(), native: (1920, 1080) });
        let (net, _rx) = tmpsc::channel(256);
        let sending = Sending::start(SendCfg {
            backend: backend.clone(),
            source: Some("screen:1".into()),
            quality: Quality { width: 0, height: 0, fps: 30 },
            screen: true,
            codec: Codec::H264,
            tile: Tile::Stream("guild:1:2:3".into()),
            sink: VideoSink::default(),
            net,
            announce: None,
            report: Arc::new(|_| {}),
            fail: VideoUp::ShareFailed,
        });
        until("capture ouverte", 20, &|| lock(&probe.feed).is_some());
        let feed = || {
            let (bw, bh) = *lock(&boxed);
            let (w, h) = if bw == 0 { (1920, 1080) } else { capture::fit(1920, 1080, Quality { width: bw, height: bh, fps: 30 }) };
            probe.frame(w, h);
        };
        feed();
        until("encodeur logiciel en 720p", 20, &|| lock(&probe.opened).contains(&(1280, 720, true)));
        until("boîte du palier dite", 5, &|| *lock(&boxed) == (1280, 720));
        // Le matériel revient : une seule ouverture matérielle, à la taille du palier restauré.
        probe.hardware.store(true, Relaxed);
        for _ in 0..100 {
            feed();
            std::thread::sleep(Duration::from_millis(20));
            if lock(&probe.opened).iter().any(|o| !o.2) && *lock(&boxed) == (3840, 2160) {
                break;
            }
        }
        for _ in 0..10 {
            feed();
            std::thread::sleep(Duration::from_millis(20));
        }
        let hardware: Vec<_> = lock(&probe.opened).iter().filter(|o| !o.2).copied().collect();
        assert_eq!(hardware, [(1920, 1080, false)], "une seule ouverture matérielle, en 1080p : {:?}", lock(&probe.opened));
        assert_eq!(*lock(&boxed), (3840, 2160), "boîte du palier restauré");
        drop(sending);
        capture::drop_spares();
    }

    #[test]
    fn a_hardware_encoder_that_opens_is_not_reported_as_a_fallback() {
        let backend = Probe::new(true);
        let said = Arc::new(Mutex::new(Vec::new()));
        let s = said.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::Problem(t) = u {
                lock(&s).push(t);
            }
        });
        let (sending, _rx) = start_probe(&backend, Quality { width: 0, height: 0, fps: 30 }, report);
        backend.frame(1920, 1080);
        until("encodeur", 20, &|| !backend.coded().is_empty());
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(*lock(&backend.opened), vec![(1920, 1080, false)]);
        assert!(lock(&said).is_empty());
        drop(sending);
    }

    // ---- Retard de décodage ----

    /// Décodeur d'essai : `stall` à la première image, puis `each` par image
    /// décodée, comme les images passées sans conversion (`decode_skip`),
    /// que le décodage lui-même retarde. Note les `ts90k` montrés et sautés.
    struct SlowDec {
        stall: Duration,
        /// Temps par image, en microsecondes ; l'essai peut le changer en route.
        each: Arc<AtomicU64>,
        seen: Arc<Mutex<(Vec<u64>, Vec<u64>)>>,
        shown_at: Arc<Mutex<Vec<Instant>>>,
        first: bool,
    }

    impl SlowDec {
        fn each(&self) -> Duration {
            Duration::from_micros(self.each.load(Relaxed))
        }
    }

    impl Decoder for SlowDec {
        fn decode(&mut self, f: &EncodedFrame) -> Result<Option<Frame>, CodecError> {
            std::thread::sleep(if std::mem::take(&mut self.first) { self.stall } else { self.each() });
            lock(&self.seen).0.push(u64::from(f.ts90k));
            lock(&self.shown_at).push(Instant::now());
            Ok(Some(Frame { width: 8, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } }))
        }
        fn decode_skip(&mut self, f: &EncodedFrame) -> Result<(), CodecError> {
            std::thread::sleep(self.each());
            lock(&self.seen).1.push(u64::from(f.ts90k));
            Ok(())
        }
    }

    struct Slow {
        stall: Duration,
        each: Arc<AtomicU64>,
        seen: Arc<Mutex<(Vec<u64>, Vec<u64>)>>,
        shown_at: Arc<Mutex<Vec<Instant>>>,
    }

    impl VideoBackend for Slow {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, _: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            Err(CaptureError::NotFound)
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            None
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            Some(Box::new(SlowDec { stall: self.stall, each: self.each.clone(), seen: self.seen.clone(), shown_at: self.shown_at.clone(), first: true }))
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    /// Ce qu'une réception d'essai a vu passer.
    struct Got {
        asked: Vec<VoiceCtl>,
        shown: Vec<u64>,
        skipped: Vec<u64>,
        shown_at: Vec<Instant>,
        sink: VideoSink,
        tile: Tile,
    }

    /// `n` images à 30 par seconde reçues d'une personne, affichée en grand ;
    /// `each_us` est le temps de décodage par image, que `speed` peut changer
    /// avant chaque image (son rang en argument).
    fn receive_with(stall: u64, each_us: u64, n: u64, mut speed: impl FnMut(u64, &AtomicU64)) -> Got {
        let seen = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let shown_at = Arc::new(Mutex::new(Vec::new()));
        let each = Arc::new(AtomicU64::new(each_us));
        let backend = Arc::new(Slow { stall: Duration::from_millis(stall), each: each.clone(), seen: seen.clone(), shown_at: shown_at.clone() });
        let sink = VideoSink::default();
        let tile = Tile::Camera(7);
        sink.show(&[(tile.clone(), (1920, 1080))]);
        let (net, mut rx) = tmpsc::channel(256);
        let mut r = Receiving::new(backend, sink.clone(), net, Arc::new(|_| {}));
        for i in 0..n {
            speed(i, &each);
            r.frame(7, tile.clone(), EncodedFrame { codec: Codec::H264, keyframe: i == 0, ts90k: (i + 1) as u32, data: vec![1; 10] });
            std::thread::sleep(Duration::from_micros(33_333));
        }
        // Le fil de décodage finit ce qui est en file.
        until("file vidée", 30, &|| {
            let s = lock(&seen);
            s.0.len() + s.1.len() >= n as usize
        });
        drop(r);
        let mut asked = Vec::new();
        while let Ok(m) = rx.try_recv() {
            asked.push(m);
        }
        let (shown, skipped) = lock(&seen).clone();
        let shown_at = lock(&shown_at).clone();
        Got { asked, shown, skipped, shown_at, sink, tile }
    }

    fn receive(stall: u64, each_us: u64, n: u64) -> Got {
        receive_with(stall, each_us, n, |_, _| {})
    }

    #[test]
    fn a_300_ms_stall_of_the_decoder_asks_no_key_frame_and_catches_up() {
        let g = receive(300, 2_700, 45);
        assert!(!g.asked.iter().any(|m| matches!(m, VoiceCtl::RequestKeyframe(_))), "{:?}", g.asked);
        assert_eq!(g.shown.len() + g.skipped.len(), 45, "aucune image jetée");
        assert!(!g.skipped.is_empty(), "le retard se rattrape sans convertir");
        assert_eq!(g.shown.last(), Some(&45), "la dernière image est montrée");
    }

    #[test]
    fn a_decoder_slower_than_the_stream_lowers_the_requested_quality_instead_of_asking_a_key_frame() {
        // 45 ms par image pour 33 ms d'arrivée : la file grossit sans déborder.
        let g = receive(0, 45_000, 90);
        assert!(!g.asked.iter().any(|m| matches!(m, VoiceCtl::RequestKeyframe(_))), "{:?}", g.asked);
        assert!(g.asked.contains(&VoiceCtl::SinkWants(vec![(7, LAG_QUALITY)])), "{:?}", g.asked);
        assert_eq!(g.shown.len() + g.skipped.len(), 90);
    }

    #[test]
    fn a_decoder_slower_than_the_stream_still_shows_an_image_every_150_ms() {
        let g = receive(0, 45_000, 90);
        assert!(g.shown.len() >= 15, "la tuile ne reste pas figée : {} images montrées sur 90", g.shown.len());
        for w in g.shown_at.windows(2) {
            let gap = w[1].duration_since(w[0]);
            assert!(gap <= Duration::from_millis(250), "tuile figée {gap:?}");
        }
    }

    #[test]
    fn a_passing_decoder_lag_lowers_the_quality_then_gives_it_back() {
        // Lent (45 ms) pendant 3 s, puis rapide : la file se vide et la qualité voulue revient.
        let g = receive_with(0, 45_000, 150, |i, each| {
            if i == 90 {
                each.store(3_000, Relaxed);
            }
        });
        let wants: Vec<u8> = g.asked.iter().filter_map(|m| if let VoiceCtl::SinkWants(w) = m { w.first().map(|x| x.1) } else { None }).collect();
        let full = crate::state::video_link::sink_quality(g.sink.wanted_quality(&g.tile));
        assert!(full > LAG_QUALITY);
        assert_eq!(wants, vec![LAG_QUALITY, full], "baisse puis qualité rendue : {:?}", g.asked);
    }

    // ---- Présentation à l'heure du son (direct regardé, L112) ----

    /// Décodeur qui montre toute image, sauf celle dont le premier octet est 0xFF (illisible).
    struct Marked;

    impl Decoder for Marked {
        fn decode(&mut self, f: &EncodedFrame) -> Result<Option<Frame>, CodecError> {
            if f.data.first() == Some(&0xFF) {
                return Err(CodecError::Corrupt("image perdue".into()));
            }
            Ok(Some(Frame { width: 8, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } }))
        }
    }

    struct MarkedBackend;

    impl VideoBackend for MarkedBackend {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, _: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            Err(CaptureError::NotFound)
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            None
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            Some(Box::new(Marked))
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    /// Envoie les images `(horodatage, image clé, premier octet)` d'un coup à un décodeur d'essai
    /// et rend les moments (depuis l'envoi) où la tuile en montre une, observée `watch_ms` ms.
    fn presented(presence: Option<Arc<Presence>>, frames: &[(u32, bool, u8)], watch_ms: u64) -> Vec<Duration> {
        let sink = VideoSink::default();
        let tile = Tile::Stream("guild:1:2:3".into());
        sink.show(&[(tile.clone(), (1920, 1080))]);
        let (net, _rx) = tmpsc::channel(256);
        let mut r = Receiving::new(Arc::new(MarkedBackend), sink.clone(), net, Arc::new(|_| {})).with_presence(presence);
        let start = Instant::now();
        for &(ts90k, keyframe, byte) in frames {
            r.frame(7, tile.clone(), EncodedFrame { codec: Codec::H264, keyframe, ts90k, data: vec![byte; 10] });
            // Pas d'arriéré : une image décodée derrière d'autres qui attendent n'est pas montrée.
            std::thread::sleep(Duration::from_millis(3));
        }
        let (mut seen, mut at) = (0, Vec::new());
        while start.elapsed() < Duration::from_millis(watch_ms) {
            if let Some((g, _)) = sink.take_image(&tile, seen) {
                // Plusieurs images poussées entre deux relevés comptent chacune.
                at.extend(std::iter::repeat_n(start.elapsed(), (g - seen) as usize));
                seen = g;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(r);
        at
    }

    /// Un direct dont le son de l'horodatage image 0 sort `out_ms` ms après maintenant (négatif : avant).
    fn synced(out_ms: i64) -> Arc<Presence> {
        let p = Arc::new(Presence::forced());
        let now = Instant::now();
        let at = super::super::sync::us_of(now) as i64 + out_ms * 1000;
        p.clock.played(0, at as u64);
        p.report(false, 1 << 40, 0, true, now);
        p.report(true, 1 << 40, 0, true, now);
        p
    }

    /// Ces essais mesurent l'horloge murale : sur une machine chargée, un fil peut perdre
    /// 200 ms d'un coup. Une mesure ratée est refaite (trois essais au plus) ; une vraie
    /// régression échoue à chaque fois.
    fn timed(check: impl Fn() -> Result<(), String>) {
        let mut last = String::new();
        for _ in 0..3 {
            match check() {
                Ok(()) => return,
                Err(e) => last = e,
            }
        }
        panic!("{last}");
    }

    macro_rules! ensure {
        ($cond:expr, $($msg:tt)+) => {
            if !$cond {
                return Err(format!($($msg)+));
            }
        };
    }

    #[test]
    fn a_watched_image_waits_for_the_output_time_of_its_sound() {
        timed(|| {
            let p = synced(300);
            let at = presented(Some(p.clone()), &[(0, true, 1), (3000, false, 1)], 600);
            ensure!(at.len() == 2, "{at:?}");
            ensure!(at[0] >= Duration::from_millis(280) && at[0] < Duration::from_millis(420), "première image à {:?}", at[0]);
            let step = at[1] - at[0];
            ensure!(step >= Duration::from_millis(20) && step < Duration::from_millis(80), "deuxième image {step:?} après");
            ensure!(p.counts().0 == 0, "sync_late {}", p.counts().0);
            Ok(())
        });
    }

    #[test]
    fn without_synchronisation_the_image_is_shown_at_once() {
        timed(|| {
            let at = presented(None, &[(0, true, 1)], 300);
            ensure!(at.len() == 1 && at[0] < Duration::from_millis(100), "{at:?}");
            Ok(())
        });
    }

    #[test]
    fn an_image_more_than_250_ms_late_is_shown_at_once_and_counted() {
        timed(|| {
            let p = synced(-400);
            let at = presented(Some(p.clone()), &[(0, true, 1)], 300);
            ensure!(at.len() == 1 && at[0] < Duration::from_millis(100), "{at:?}");
            ensure!(p.counts().0 == 1, "sync_late {}", p.counts().0);
            Ok(())
        });
    }

    #[test]
    fn an_image_more_than_500_ms_early_is_shown_at_once_and_resets_the_clock() {
        timed(|| {
            let p = synced(800);
            let at = presented(Some(p.clone()), &[(0, true, 1)], 300);
            ensure!(at.len() == 1 && at[0] < Duration::from_millis(100), "{at:?}");
            ensure!(p.counts().1 == 1, "sync_reset {}", p.counts().1);
            ensure!(p.deadline(0, Instant::now()).is_none(), "repères non remis à zéro");
            Ok(())
        });
    }

    #[test]
    fn a_lost_image_empties_the_waiting_images() {
        let p = synced(300);
        // Trois images attendent, puis une image illisible : celles qui attendent ne sont jamais montrées.
        let at = presented(Some(p), &[(0, true, 1), (3000, false, 1), (6000, false, 1), (9000, false, 0xFF)], 700);
        assert!(at.is_empty(), "{at:?}");
    }

    #[test]
    fn at_most_eight_images_wait_and_the_oldest_leaves_at_once() {
        timed(|| {
            let p = synced(300);
            let frames: Vec<_> = (0..12u32).map(|k| (k * 300, k == 0, 1u8)).collect();
            let at = presented(Some(p), &frames, 600);
            ensure!(at.len() == 12, "{at:?}");
            let early = at.iter().filter(|t| **t < Duration::from_millis(200)).count();
            ensure!(early == 4, "quatre images cèdent leur place : {at:?}");
            Ok(())
        });
    }

    #[test]
    fn without_a_report_the_envelope_holds_the_first_image_for_its_target() {
        // Un direct sans son ni rapport : enveloppe de gigue, cible de 60 ms au départ.
        timed(|| {
            let p = Arc::new(Presence::forced());
            let at = presented(Some(p), &[(0, true, 1)], 400);
            ensure!(at.len() == 1 && at[0] >= Duration::from_millis(50) && at[0] < Duration::from_millis(150), "{at:?}");
            Ok(())
        });
    }

    // ---- Repli du décodage par la carte graphique ----

    /// Décodeur « matériel » qui échoue toujours, ou décodeur logiciel qui montre chaque image.
    struct Gpu {
        hardware: bool,
        fails: bool,
        log: Arc<Mutex<Vec<(bool, u64)>>>,
    }

    impl Decoder for Gpu {
        fn decode(&mut self, f: &EncodedFrame) -> Result<Option<Frame>, CodecError> {
            lock(&self.log).push((self.hardware, u64::from(f.ts90k)));
            if self.fails {
                return Err(CodecError::Internal("pilote".into()));
            }
            Ok(Some(Frame { width: 8, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } }))
        }
        fn hardware(&self) -> bool {
            self.hardware
        }
    }

    /// Fond dont `decoder` est matériel et défaillant ; `software_decoder` est sain (ou absent).
    struct GpuBackend {
        log: Arc<Mutex<Vec<(bool, u64)>>>,
        hardware_made: Arc<std::sync::atomic::AtomicUsize>,
        software_made: Arc<std::sync::atomic::AtomicUsize>,
        has_software: bool,
    }

    impl VideoBackend for GpuBackend {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, _: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            Err(CaptureError::NotFound)
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            None
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            self.hardware_made.fetch_add(1, Relaxed);
            Some(Box::new(Gpu { hardware: true, fails: true, log: self.log.clone() }))
        }
        fn software_decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            self.software_made.fetch_add(1, Relaxed);
            self.has_software.then(|| Box::new(Gpu { hardware: false, fails: false, log: self.log.clone() }) as Box<dyn Decoder>)
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    /// Images reçues une à une ; rend ce que les décodeurs ont vu, les décodeurs
    /// matériels et logiciels demandés, et les images montrées.
    fn gpu_run(has_software: bool, frames: &[(bool, u32)]) -> (Vec<(bool, u64)>, usize, usize, u64) {
        gpu_run_on(Codec::H264, Tile::Camera(7), Arc::new(|_| {}), has_software, frames)
    }

    /// Comme `gpu_run`, pour un codec, une tuile et un rapport donnés.
    fn gpu_run_on(codec: Codec, tile: Tile, report: Report, has_software: bool, frames: &[(bool, u32)]) -> (Vec<(bool, u64)>, usize, usize, u64) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (hw, sw) = (Arc::new(std::sync::atomic::AtomicUsize::new(0)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let backend = Arc::new(GpuBackend { log: log.clone(), hardware_made: hw.clone(), software_made: sw.clone(), has_software });
        let sink = VideoSink::default();
        sink.show(&[(tile.clone(), (1920, 1080))]);
        let (net, _rx) = tmpsc::channel(256);
        let mut r = Receiving::new(backend, sink.clone(), net, report);
        let wanted = frames.len() + usize::from(has_software);
        // Le repli ajoute un appel au journal, une fois, à la première image clé.
        let retry = usize::from(has_software && frames.first().is_some_and(|f| f.0));
        for (i, &(key, ts)) in frames.iter().enumerate() {
            r.frame(7, tile.clone(), EncodedFrame { codec, keyframe: key, ts90k: ts, data: vec![1; 10] });
            // Une image à la fois : on attend que le journal l'ait vue avant d'envoyer la suivante
            // (un temps fixe laissait deux images en file sur un PC chargé).
            until("image décodée", 10, &|| lock(&log).len() > i + retry);
        }
        until("images décodées", 10, &|| lock(&log).len() >= wanted);
        std::thread::sleep(Duration::from_millis(100));
        let shown = sink.take(&tile, 0).map_or(0, |(generation, _)| generation);
        drop(r);
        let log = lock(&log).clone();
        (log, hw.load(Relaxed), sw.load(Relaxed), shown)
    }

    #[test]
    fn a_hardware_decoder_failing_on_a_key_frame_is_replaced_once_by_software() {
        let (log, hw, sw, shown) = gpu_run(true, &[(true, 1), (false, 2), (true, 3), (false, 4)]);
        // La première image clé échoue en matériel, est redonnée au logiciel, qui garde les suivantes.
        assert_eq!(log, [(true, 1), (false, 1), (false, 2), (false, 3), (false, 4)]);
        assert_eq!((hw, sw), (1, 1), "un décodeur matériel, un seul repli");
        assert_eq!(shown, 4, "l'image clé de l'échec s'affiche déjà, et les suivantes");
    }

    #[test]
    fn a_failure_with_no_software_decoder_behaves_as_before() {
        let (log, hw, _, shown) = gpu_run(false, &[(true, 1), (true, 2)]);
        assert_eq!(log, [(true, 1), (true, 2)], "ni repli ni boucle");
        assert_eq!(hw, 2, "décodeur refait après chaque échec, comme avant");
        assert_eq!(shown, 0);
    }

    #[test]
    fn a_vp9_hardware_decoder_failing_on_a_key_frame_is_replaced_by_software() {
        let (log, hw, sw, shown) = gpu_run_on(Codec::Vp9, Tile::Camera(7), Arc::new(|_| {}), true, &[(true, 1), (false, 2)]);
        assert_eq!(log, [(true, 1), (false, 1), (false, 2)]);
        assert_eq!((hw, sw), (1, 1));
        assert_eq!(shown, 2);
    }

    /// Événements `FirstPicture` rendus par `report` pendant une passe.
    fn first_pictures(tile: Tile) -> Vec<String> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let report: Report = Arc::new(move |u| {
            if let VideoUp::Stream(crate::state::stream::StreamEvent::FirstPicture { key }) = u {
                lock(&s2).push(key);
            }
        });
        gpu_run_on(Codec::H264, tile, report, true, &[(true, 1), (false, 2), (false, 3)]);
        let mut got = lock(&seen);
        std::mem::take(&mut *got)
    }

    #[test]
    fn the_first_decoded_picture_of_a_stream_is_reported_once() {
        assert_eq!(first_pictures(Tile::Stream("call:1:2".into())), ["call:1:2"]);
    }

    #[test]
    fn a_camera_tile_reports_no_first_picture() {
        assert!(first_pictures(Tile::Camera(7)).is_empty());
    }

    // ---- Décodeur muet, erreurs de flux répétées, image clé et image perdue ----

    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        /// Ok(None) à chaque image : le décodeur ne dit jamais rien.
        Silent,
        Corrupt,
        Good,
    }

    struct Scripted {
        mode: Mode,
        hardware: bool,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Decoder for Scripted {
        fn decode(&mut self, _: &EncodedFrame) -> Result<Option<Frame>, CodecError> {
            self.calls.fetch_add(1, Relaxed);
            match self.mode {
                Mode::Silent => Ok(None),
                Mode::Corrupt => Err(CodecError::Corrupt("essai".into())),
                Mode::Good => Ok(Some(Frame { width: 8, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 32], u: vec![0; 8], v: vec![0; 8] } })),
            }
        }
        fn hardware(&self) -> bool {
            self.hardware
        }
    }

    /// `decoder` suit `mode` (matériel ou non) ; `software_decoder` est sain.
    struct ScriptedBackend {
        mode: Mode,
        hardware: bool,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        made: Arc<std::sync::atomic::AtomicUsize>,
        software_made: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl VideoBackend for ScriptedBackend {
        fn cameras(&self) -> Vec<Source> {
            Vec::new()
        }
        fn open(&self, _: &Source, _: Quality, _: Feed) -> Result<Box<dyn Capturing>, CaptureError> {
            Err(CaptureError::NotFound)
        }
        fn encoder(&self, _: Codec, _: u32, _: u32, _: u32, _: u32) -> Option<Box<dyn Encoder>> {
            None
        }
        fn decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            self.made.fetch_add(1, Relaxed);
            Some(Box::new(Scripted { mode: self.mode, hardware: self.hardware, calls: self.calls.clone() }))
        }
        fn software_decoder(&self, _: Codec) -> Option<Box<dyn Decoder>> {
            self.software_made.fetch_add(1, Relaxed);
            Some(Box::new(Scripted { mode: Mode::Good, hardware: false, calls: self.calls.clone() }))
        }
        fn share_sound(&self, _: &Source) -> Option<Arc<dyn AudioBackend>> {
            None
        }
    }

    struct Scene {
        r: Receiving,
        rx: tmpsc::Receiver<VoiceCtl>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        made: Arc<std::sync::atomic::AtomicUsize>,
        software_made: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Scene {
        fn new(mode: Mode, hardware: bool) -> Scene {
            let counter = || Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (calls, made, software_made) = (counter(), counter(), counter());
            let backend = Arc::new(ScriptedBackend { mode, hardware, calls: calls.clone(), made: made.clone(), software_made: software_made.clone() });
            let sink = VideoSink::default();
            sink.show(&[(Tile::Camera(7), (1920, 1080))]);
            let (net, rx) = tmpsc::channel(256);
            Scene { r: Receiving::new(backend, sink, net, Arc::new(|_| {})), rx, calls, made, software_made }
        }

        fn send(&mut self, key: bool, ts: u32) {
            self.r.frame(7, Tile::Camera(7), EncodedFrame { codec: Codec::H264, keyframe: key, ts90k: ts, data: vec![1; 10] });
        }

        fn wait_asked(&mut self) {
            let t0 = Instant::now();
            while !self.asked() {
                assert!(t0.elapsed() < Duration::from_secs(10), "image clé redemandée");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn asked(&mut self) -> bool {
            let mut any = false;
            while let Ok(m) = self.rx.try_recv() {
                any |= matches!(m, VoiceCtl::RequestKeyframe(7));
            }
            any
        }
    }

    #[test]
    fn a_decoder_that_never_outputs_is_recreated_and_a_key_frame_is_asked() {
        let mut sc = Scene::new(Mode::Silent, false);
        sc.send(true, 0);
        until("première image décodée", 10, &|| sc.calls.load(Relaxed) == 1);
        assert!(!sc.asked());
        // Des images entrent pendant plus d'une seconde, aucune ne sort.
        for k in 1..=13u32 {
            std::thread::sleep(Duration::from_millis(100));
            sc.send(false, k * 3000);
        }
        sc.wait_asked();
        // L'image clé suivante trouve un décodeur neuf.
        sc.send(true, 99_000);
        until("décodeur recréé", 10, &|| sc.made.load(Relaxed) >= 2);
        assert_eq!(sc.software_made.load(Relaxed), 0, "pas de repli : le décodeur n'était pas matériel");
    }

    #[test]
    fn a_silent_hardware_decoder_is_replaced_by_software() {
        let mut sc = Scene::new(Mode::Silent, true);
        sc.send(true, 0);
        until("première image décodée", 10, &|| sc.calls.load(Relaxed) == 1);
        for k in 1..=13u32 {
            std::thread::sleep(Duration::from_millis(100));
            sc.send(false, k * 3000);
        }
        sc.wait_asked();
        sc.send(true, 99_000);
        until("décodeur logiciel", 10, &|| sc.software_made.load(Relaxed) >= 1);
        assert_eq!(sc.made.load(Relaxed), 1, "le matériel n'est pas refait");
    }

    #[test]
    fn a_working_decoder_is_never_recreated() {
        let mut sc = Scene::new(Mode::Good, false);
        for k in 0..13u32 {
            sc.send(k == 0, k * 3000);
            std::thread::sleep(Duration::from_millis(100));
        }
        until("images décodées", 10, &|| sc.calls.load(Relaxed) == 13);
        assert_eq!(sc.made.load(Relaxed), 1);
        assert!(!sc.asked());
    }

    #[test]
    fn two_corrupt_errors_in_a_row_recreate_the_decoder() {
        let mut sc = Scene::new(Mode::Corrupt, false);
        sc.send(true, 0);
        until("première erreur", 10, &|| sc.calls.load(Relaxed) == 1);
        assert_eq!(sc.made.load(Relaxed), 1);
        sc.send(true, 3000);
        until("deuxième erreur", 10, &|| sc.calls.load(Relaxed) == 2);
        // Le troisième essai tombe sur un décodeur neuf.
        sc.send(true, 6000);
        until("décodeur recréé", 10, &|| sc.made.load(Relaxed) == 2);
        assert!(sc.asked());
    }

    #[test]
    fn a_lost_frame_does_not_throw_away_the_key_frame_that_resolves_it() {
        let mut sc = Scene::new(Mode::Good, false);
        sc.send(true, 0);
        until("première image", 10, &|| sc.calls.load(Relaxed) == 1);
        // Une image perdue faute de place : une image P suivante est jetée...
        sc.r.users[&7].gap.store(true, Relaxed);
        sc.send(false, 3000);
        until("image P jetée", 10, &|| !sc.r.users[&7].gap.load(Relaxed));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(sc.calls.load(Relaxed), 1, "l'image P jetée n'est pas décodée");
        // ... mais une image clé l'est, et elle résout le trou.
        sc.r.users[&7].gap.store(true, Relaxed);
        sc.send(true, 6000);
        until("image clé décodée", 10, &|| sc.calls.load(Relaxed) == 2);
        assert!(!sc.r.users[&7].gap.load(Relaxed), "le trou est résolu");
        sc.send(false, 9000);
        until("la suite passe", 10, &|| sc.calls.load(Relaxed) == 3);
    }
}
