//! Capture vidéo (lot M3) : caméras (`Windows.Media.Capture`, et DirectShow
//! pour les caméras virtuelles qu'il est seul à déclarer), écrans et
//! fenêtres (Windows Graphics Capture, par la crate `windows-capture`), et le
//! son d'un partage (`sound`). `process_sound` (boucle WASAPI par processus),
//! `cursor` (pointeur système dessiné dans les images, formes GDI), `dshow`
//! (caméras virtuelles de DirectShow) et, pour
//! l'initialisation WinRT de la demande d'autorisation, `screen` contiennent
//! de l'`unsafe`, que Windows n'offre pas autrement.
//!
//! Rien ne tourne hors d'une capture : chaque [`open`] crée son fil, arrêté
//! quand on lâche le [`CaptureHandle`]. Les vignettes ([`thumbnail`]) ouvrent
//! une capture le temps d'une image.
//!
//! Écrans et fenêtres sortent en BGRA, mis à la taille demandée (réduits une
//! seule fois, à la source, à la taille que dit l'encodeur : voir
//! [`CaptureHandle::fit_to`]) ; les caméras en NV12, au format de la caméra le
//! plus proche de la qualité demandée (pas de mise à l'échelle : la caméra le
//! fait mieux).

#[cfg(windows)]
mod camera;
pub mod pixels;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod dshow;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod process_sound;
#[cfg(windows)]
mod screen;
#[cfg(windows)]
mod timbre_relay;
pub mod service;
pub mod sound;

use super::Frame;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Screen,
    Window,
    Camera,
}

/// Ce qu'on peut partager. `id` n'a de sens que pour cette session de Windows
/// (écran et fenêtre : poignée système ; caméra : identifiant du périphérique).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
}

pub use super::Quality;

impl Quality {
    pub const HD_30: Quality = Quality { width: 1280, height: 720, fps: 30 };
    pub const FHD_30: Quality = Quality { width: 1920, height: 1080, fps: 30 };
    pub const FHD_60: Quality = Quality { width: 1920, height: 1080, fps: 60 };
    pub const SOURCE: Quality = Quality { width: 0, height: 0, fps: 30 };
    /// Taille d'origine à 60 images par seconde (jeux, vidéo).
    pub const SOURCE_60: Quality = Quality { width: 0, height: 0, fps: 60 };
    /// Choix du sélecteur de partage, dans l'ordre affiché.
    pub const PRESETS: [Quality; 5] = [Quality::HD_30, Quality::FHD_30, Quality::FHD_60, Quality::SOURCE, Quality::SOURCE_60];

    pub fn is_source(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

impl Default for Quality {
    fn default() -> Self {
        Quality::HD_30
    }
}

/// Réglage « Partage vidéo par la carte graphique » (réglages avancés) :
/// vrai par défaut. Lu à l'ouverture de chaque partage ; ceux déjà ouverts
/// gardent leur mode.
static GPU_CONVERSION: AtomicBool = AtomicBool::new(true);

/// Donne le réglage de secours qui coupe la réduction et la conversion des
/// images partagées par la carte graphique (le processeur s'en charge alors,
/// comme avant). Un simple stockage atomique : sans coût à chaque passage de l'interface.
pub fn set_gpu_conversion(on: bool) {
    GPU_CONVERSION.store(on, Ordering::Relaxed);
}

/// Vrai tant que le réglage n'a pas coupé le partage par la carte graphique.
pub fn gpu_conversion() -> bool {
    GPU_CONVERSION.load(Ordering::Relaxed)
}

/// Réglages d'une capture d'écran ou de fenêtre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Montrer le pointeur de la souris.
    pub cursor: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { cursor: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// La source n'existe plus (fenêtre fermée, écran débranché, caméra retirée).
    NotFound,
    /// Les réglages de confidentialité de Windows refusent la caméra.
    CameraDenied,
    /// Les réglages de confidentialité de Windows 11 (« Captures d'écran et
    /// enregistrement ») refusent la capture d'écran à Ferrocord.
    ScreenDenied,
    /// Rien à capturer sur ce système (Windows trop ancien, autre système).
    Unsupported,
    /// Erreur de Windows, telle quelle.
    Backend(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::NotFound => write!(f, "source introuvable"),
            CaptureError::CameraDenied => write!(f, "caméra refusée par Windows"),
            CaptureError::ScreenDenied => write!(f, "capture d'écran refusée par Windows"),
            CaptureError::Unsupported => write!(f, "capture non prise en charge"),
            CaptureError::Backend(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// HRESULT E_ACCESSDENIED : refus de la confidentialité de Windows.
pub const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;

/// Capture en cours : elle s'arrête quand on la lâche.
pub struct CaptureHandle {
    stop: Option<Box<dyn FnOnce() + Send>>,
    ended: Arc<AtomicBool>,
    /// Capture arrêtée par une erreur graphique (périphérique perdu…), et non par la source.
    failed: Arc<AtomicBool>,
    /// Drapeau d'arrêt de la bibliothèque de capture : vrai aussi quand son fil
    /// s'arrête sur une erreur, sans que `on_closed` soit appelé.
    halt: Option<Arc<AtomicBool>>,
    /// Boîte (largeur, hauteur) où l'encodeur veut les images, lue par la
    /// capture à chaque image ; 0 : celle de la qualité demandée.
    target: Arc<AtomicU64>,
    /// Taille native de la source (largeur en haut, hauteur en bas), écrite par
    /// la capture à chaque image ; 0 : pas encore connue, ou caméra.
    source: Arc<AtomicU64>,
}

/// Boîte d'encodage dite à la capture, en un seul mot atomique (largeur en haut, hauteur en bas).
pub(crate) fn pack_box(w: u32, h: u32) -> u64 {
    u64::from(w) << 32 | u64::from(h)
}

/// Qualité réellement visée par la capture : la boîte dite par l'encodeur
/// (`packed`, voir [`pack_box`]) si elle en a dit une, la qualité demandée sinon.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn effective_quality(want: Quality, packed: u64) -> Quality {
    let (w, h) = ((packed >> 32) as u32, packed as u32);
    if w == 0 || h == 0 { want } else { Quality { width: w, height: h, fps: want.fps } }
}

impl CaptureHandle {
    // Hors Windows, aucune capture ne démarre (phase 7 : Android sans partage d'écran).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn new(stop: Box<dyn FnOnce() + Send>, ended: Arc<AtomicBool>) -> Self {
        CaptureHandle { stop: Some(stop), ended, failed: Arc::default(), halt: None, target: Arc::default(), source: Arc::default() }
    }

    /// Partage avec la capture la boîte d'encodage que [`fit_to`](Self::fit_to) écrit.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn with_target(mut self, target: Arc<AtomicU64>) -> Self {
        self.target = target;
        self
    }

    /// Partage avec la capture le mot où elle écrit la taille native de sa source.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn with_source(mut self, source: Arc<AtomicU64>) -> Self {
        self.source = source;
        self
    }

    /// Taille native de la source, avant toute réduction, dès qu'une image
    /// est arrivée ; `None` avant, et pour une caméra.
    pub fn source_size(&self) -> Option<(u32, u32)> {
        let packed = self.source.load(Ordering::Relaxed);
        let (w, h) = ((packed >> 32) as u32, packed as u32);
        (w > 0 && h > 0).then_some((w, h))
    }

    /// L'encodeur travaille dans la boîte `w` × `h` (son palier) : la
    /// capture d'un écran ou d'une fenêtre y réduit chaque image d'un seul
    /// coup, à la source, au lieu de la livrer en grand pour que le fil
    /// d'envoi la réduise une seconde fois. Sans effet pour une caméra.
    pub fn fit_to(&self, w: u32, h: u32) {
        self.target.store(pack_box(w, h), Ordering::Relaxed);
    }

    /// Ajoute le drapeau d'échec (posé par la capture) et celui d'arrêt de la bibliothèque.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn with_failure(mut self, failed: Arc<AtomicBool>, halt: Arc<AtomicBool>) -> Self {
        self.failed = failed;
        self.halt = Some(halt);
        self
    }

    /// Plus aucune image ne viendra : source disparue (fenêtre fermée, caméra
    /// débranchée) ou capture arrêtée sur une erreur.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed) || self.halt.as_ref().is_some_and(|h| h.load(Ordering::Relaxed))
    }

    /// La capture s'est arrêtée sur une erreur graphique (périphérique perdu) : la
    /// rouvrir sur un périphérique neuf peut la relancer.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

/// Tampons de pixels rendus par l'encodeur, repris par la capture.
///
/// Une image d'écran en 4K pèse 33 Mo : en allouer une neuve soixante fois
/// par seconde, c'est autant de mémoire demandée à Windows, mise à zéro puis
/// rendue à chaque image. Quelques tampons tournent à la place (celui que la
/// capture remplit, celui que l'encodeur tient, ceux de la réduction à
/// l'envoi). Une image de caméra en NV12 en prend deux (luminance et
/// chrominance), d'où la place de six. Rien ne survit au partage :
/// [`drop_spares`] les rend à sa fin.
static SPARES: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(Vec::new());
const MAX_SPARES: usize = 6;

/// Rend les tampons d'une image qui ne servira plus.
pub fn recycle(f: Frame) {
    use crate::video::FrameData;
    let buffers = match f.data {
        FrameData::Bgra(v) => [v, Vec::new(), Vec::new()],
        FrameData::Nv12 { y, uv } => [y, uv, Vec::new()],
        FrameData::I420 { y, u, v } => [y, u, v],
    };
    let mut spares = SPARES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for v in buffers {
        if v.capacity() > 0 && spares.len() < MAX_SPARES {
            spares.push(v);
        }
    }
}

/// Tampon vide d'au moins `len` octets de capacité : le plus juste des
/// tampons rendus s'il y en a un qui convient, un neuf sinon.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn spare(len: usize) -> Vec<u8> {
    let mut spares = SPARES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match spares.iter().enumerate().filter(|(_, v)| v.capacity() >= len).min_by_key(|(_, v)| v.capacity()).map(|(i, _)| i) {
        Some(i) => {
            let mut v = spares.swap_remove(i);
            v.clear();
            v
        }
        None => {
            // Les plus petits (la source a grandi) ne serviront plus.
            spares.retain(|v| v.capacity() >= len);
            Vec::with_capacity(len)
        }
    }
}

/// Essais : verrou pris par tous ceux qui touchent la réserve statique ou qui
/// lancent un fil d'envoi (qui la remplit), pour qu'ils ne se gênent pas.
#[cfg(test)]
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Prend le verrou des essais jusqu'à la fin du fil de l'essai qui l'appelle
/// (un essai par fil) ; sans effet si ce fil le tient déjà.
#[cfg(test)]
pub(crate) fn hold_spares() {
    thread_local! {
        static HELD: std::cell::RefCell<Option<std::sync::MutexGuard<'static, ()>>> = const { std::cell::RefCell::new(None) };
    }
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        if h.is_none() {
            *h = Some(TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        }
    });
}

/// Tampons en attente dans la réserve (pour les essais).
#[cfg(test)]
pub(crate) fn spare_count() -> usize {
    SPARES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()
}

/// Fin d'un partage : les tampons en attente sont libérés.
pub fn drop_spares() {
    SPARES.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
}

const SCREEN: &str = "screen:";
const WINDOW: &str = "window:";
const CAMERA: &str = "camera:";

pub(crate) fn source_id(kind: SourceKind, raw: &str) -> String {
    let prefix = match kind {
        SourceKind::Screen => SCREEN,
        SourceKind::Window => WINDOW,
        SourceKind::Camera => CAMERA,
    };
    format!("{prefix}{raw}")
}

/// Partie système d'un identifiant, si son préfixe correspond à `kind`.
pub(crate) fn raw_id(s: &Source) -> Option<&str> {
    let prefix = match s.kind {
        SourceKind::Screen => SCREEN,
        SourceKind::Window => WINDOW,
        SourceKind::Camera => CAMERA,
    };
    s.id.strip_prefix(prefix)
}

/// Une fenêtre de premier niveau telle que Windows la donne.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub handle: usize,
    pub title: String,
    pub pid: u32,
    /// Nom de l'exécutable, s'il a pu être lu.
    pub exe: Option<String>,
    /// Rectangle de la fenêtre (gauche, haut, largeur, hauteur).
    pub rect: (i32, i32, i32, i32),
}

/// Programmes du système dont les fenêtres « visibles » ne se voient jamais
/// (claviers tactiles, menu Démarrer, recherche, écran de verrouillage).
const SHELL_EXES: [&str; 6] = ["textinputhost.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "searchhost.exe", "lockapp.exe", "shellhost.exe"];
/// Fenêtre du bureau d'`explorer.exe`.
const DESKTOP_TITLE: &str = "Program Manager";
/// Position où Windows range les fenêtres réduites.
const MINIMIZED_AT: i32 = -32000;

/// Fenêtres proposées au partage : titrées, ni réduites ni minuscules, ni
/// d'un programme du système, ni de Ferrocord (`own_pid`). Les fenêtres
/// cachées, d'outil et enfants sont déjà écartées par l'énumération.
pub fn filter_windows(list: Vec<WindowInfo>, own_pid: u32) -> Vec<Source> {
    list.into_iter()
        .filter(|w| {
            let title = w.title.trim();
            let exe = w.exe.as_deref().map(str::to_ascii_lowercase);
            let (x, y, width, height) = w.rect;
            !title.is_empty()
                && w.pid != own_pid
                && !(title == DESKTOP_TITLE && exe.as_deref().is_none_or(|e| e == "explorer.exe"))
                && !exe.as_deref().is_some_and(|e| SHELL_EXES.contains(&e))
                && x > MINIMIZED_AT
                && y > MINIMIZED_AT
                && width >= 32
                && height >= 32
        })
        .map(|w| Source { id: source_id(SourceKind::Window, &w.handle.to_string()), name: w.title.trim().to_string(), kind: SourceKind::Window })
        .collect()
}

/// Taille de sortie pour une source de `w` × `h` : dans la boîte de `want`
/// sans jamais agrandir, proportions gardées, côtés pairs (I420).
pub fn fit(w: u32, h: u32, want: Quality) -> (u32, u32) {
    let even = |n: u32| (n & !1).max(2);
    if w == 0 || h == 0 {
        return (2, 2);
    }
    if want.is_source() {
        return (even(w), even(h));
    }
    let scale = (f64::from(want.width) / f64::from(w)).min(f64::from(want.height) / f64::from(h)).min(1.0);
    let side = |n: u32| even((f64::from(n) * scale).round() as u32);
    (side(w), side(h))
}

/// Un format proposé par une caméra.
#[derive(Clone, Debug, PartialEq)]
pub struct CamFormat {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    /// Sous-type Media Foundation (« NV12 », « YUY2 », « MJPG »…).
    pub subtype: String,
}

/// Format de caméra le plus proche de `want` : la définition d'abord (plus
/// petite que voulue : pénalisée), puis la fréquence (plus lente : pénalisée),
/// puis les formats bruts (NV12, YUY2) plutôt que compressés. « Source » :
/// la plus grande définition.
pub fn closest_format(formats: &[CamFormat], want: Quality) -> Option<usize> {
    let max_area = formats.iter().map(|f| u64::from(f.width) * u64::from(f.height)).max()?;
    let want_area = if want.is_source() { max_area as f64 } else { f64::from(want.width) * f64::from(want.height) };
    let want_fps = f64::from(want.fps.max(1));
    let cost = |f: &CamFormat| {
        let area = (f64::from(f.width) * f64::from(f.height)).max(1.0);
        let fps = f64::from(f.fps).max(0.1);
        let res = (area / want_area).ln().abs() + if area < want_area { 0.3 } else { 0.0 };
        let rate = 0.5 * (fps / want_fps).ln().abs() + if fps < want_fps * 0.9 { 0.2 } else { 0.0 };
        let kind = match f.subtype.to_ascii_uppercase().as_str() {
            "NV12" => 0.0,
            "YUY2" => 0.02,
            _ => 0.05,
        };
        res + rate + kind
    };
    formats.iter().enumerate().filter(|(_, f)| f.width > 0 && f.height > 0).min_by(|a, b| cost(a.1).total_cmp(&cost(b.1))).map(|(i, _)| i)
}

/// Capture (caméra, écrans, fenêtres) possible sur ce système : Windows
/// seulement pour l'instant (Android : boutons masqués, phase 7).
pub const AVAILABLE: bool = cfg!(windows);

/// Préfixe, dans la partie système de l'identifiant d'une caméra, du moteur
/// qui la lit : Media Foundation (`Windows.Media.Capture`) ou DirectShow.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MF_PREFIX: &str = "mf:";
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const DSHOW_PREFIX: &str = "dshow:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum CameraEngine {
    MediaFoundation,
    DirectShow,
}

/// Moteur d'une caméra et identifiant propre à ce moteur, d'après la partie
/// système de son identifiant. Sans préfixe (source enregistrée avant les
/// caméras DirectShow) : Media Foundation.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn camera_engine(raw: &str) -> (CameraEngine, &str) {
    if let Some(id) = raw.strip_prefix(DSHOW_PREFIX) {
        (CameraEngine::DirectShow, id)
    } else {
        (CameraEngine::MediaFoundation, raw.strip_prefix(MF_PREFIX).unwrap_or(raw))
    }
}

/// Identifiant d'une source sous sa forme actuelle : une caméra enregistrée
/// sans préfixe de moteur (`camera:…`) devient `camera:mf:…`, pour être
/// retrouvée dans la liste des caméras ; les autres identifiants ne changent pas.
pub fn canonical_id(id: &str) -> std::borrow::Cow<'_, str> {
    match id.strip_prefix(CAMERA) {
        Some(raw) if !raw.starts_with(MF_PREFIX) && !raw.starts_with(DSHOW_PREFIX) => std::borrow::Cow::Owned(format!("{CAMERA}{MF_PREFIX}{raw}")),
        _ => std::borrow::Cow::Borrowed(id),
    }
}

/// Fusionne les caméras des deux moteurs (identifiant brut préfixé, nom) :
/// celles de Media Foundation d'abord, puis celles de DirectShow dont le nom
/// n'y figure pas déjà (la même caméra physique apparaît dans les deux
/// listes ; deux caméras de même nom comptent pour deux). Si Media
/// Foundation ne liste rien, DirectShow reste seul.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn merge_cameras(mf: Vec<(String, String)>, dshow: Vec<(String, String)>) -> Vec<Source> {
    let key = |name: &str| name.trim().to_lowercase();
    let mut known: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (_, name) in &mf {
        *known.entry(key(name)).or_default() += 1;
    }
    let extra = dshow.into_iter().filter(|(_, name)| match known.get_mut(&key(name)) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    mf.into_iter().chain(extra).map(|(raw, name)| Source { id: source_id(SourceKind::Camera, &raw), name, kind: SourceKind::Camera }).collect()
}

/// Caméras branchées (vide si aucune, ou hors de Windows) : Media Foundation
/// et DirectShow fusionnés (voir [`merge_cameras`]).
pub fn cameras() -> Vec<Source> {
    #[cfg(windows)]
    return merge_cameras(camera::list(), dshow::list().into_iter().map(|(id, name)| (format!("{DSHOW_PREFIX}{id}"), name)).collect());
    #[cfg(not(windows))]
    Vec::new()
}

/// Écrans, dans l'ordre de Windows.
pub fn screens() -> Vec<Source> {
    #[cfg(windows)]
    return screen::screens();
    #[cfg(not(windows))]
    Vec::new()
}

/// Fenêtres partageables (voir [`filter_windows`]).
pub fn windows() -> Vec<Source> {
    #[cfg(windows)]
    return filter_windows(screen::windows(), std::process::id());
    #[cfg(not(windows))]
    Vec::new()
}

/// Les vignettes peuvent être reprises sans rien montrer à l'écran : Windows
/// sait capturer sans son cadre jaune (Windows 11). Faux : chaque capture
/// ferait clignoter le cadre, les vignettes ne sont prises qu'une fois.
pub fn quiet_snapshots() -> bool {
    #[cfg(windows)]
    return screen::borderless();
    #[cfg(not(windows))]
    false
}

/// Une image de la source, en BGRA, large d'au plus `max_w` pixels.
pub fn thumbnail(s: &Source, max_w: u32) -> Option<Frame> {
    snapshot(s, max_w).ok()
}

/// Comme [`thumbnail`], avec la raison de l'échec (caméra refusée…).
pub fn snapshot(s: &Source, max_w: u32) -> Result<Frame, CaptureError> {
    let raw = raw_id(s).ok_or(CaptureError::NotFound)?;
    #[cfg(windows)]
    return match s.kind {
        SourceKind::Camera => match camera_engine(raw) {
            (CameraEngine::DirectShow, id) => dshow::snapshot(id, max_w),
            (CameraEngine::MediaFoundation, id) => camera::snapshot(id, max_w),
        },
        SourceKind::Screen | SourceKind::Window => screen::snapshot(s.kind, raw, max_w),
    };
    #[cfg(not(windows))]
    {
        let _ = (raw, max_w);
        Err(CaptureError::Unsupported)
    }
}

/// Lance la capture ; `on_frame` est appelé sur le fil de capture.
pub fn open(s: &Source, want: Quality, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<CaptureHandle, CaptureError> {
    open_with(s, want, Options::default(), on_frame)
}

/// [`open`] avec les réglages (pointeur de la souris).
pub fn open_with(s: &Source, want: Quality, opts: Options, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<CaptureHandle, CaptureError> {
    let raw = raw_id(s).ok_or(CaptureError::NotFound)?;
    #[cfg(windows)]
    return match s.kind {
        SourceKind::Camera => match camera_engine(raw) {
            (CameraEngine::DirectShow, id) => dshow::open(id, want, on_frame),
            (CameraEngine::MediaFoundation, id) => camera::open(id, want, on_frame),
        },
        SourceKind::Screen | SourceKind::Window => screen::open(s.kind, raw, want, opts, on_frame),
    };
    #[cfg(not(windows))]
    {
        let _ = (raw, want, opts, on_frame);
        Err(CaptureError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(handle: usize, title: &str, pid: u32, exe: Option<&str>, rect: (i32, i32, i32, i32)) -> WindowInfo {
        WindowInfo { handle, title: title.into(), pid, exe: exe.map(str::to_string), rect }
    }

    #[test]
    fn ended_reads_the_halt_flag_of_the_capture_library() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let (ended, failed, halt) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let handle = CaptureHandle::new(Box::new(|| {}), ended).with_failure(failed.clone(), halt.clone());
        assert!(!handle.ended() && !handle.failed());
        // Le fil de la bibliothèque s'arrête sans appeler `on_closed`.
        halt.store(true, Relaxed);
        assert!(handle.ended() && !handle.failed());
        failed.store(true, Relaxed);
        assert!(handle.failed());
    }

    #[test]
    fn window_filter() {
        let r = (10, 10, 800, 600);
        let list = vec![
            win(1, "Bloc-notes", 100, Some("notepad.exe"), r),
            win(2, "   ", 100, Some("notepad.exe"), r),
            win(3, "Ferrocord", 42, Some("ferrocord.exe"), r),
            win(4, "Program Manager", 7, Some("explorer.exe"), (0, 0, 2560, 1440)),
            win(5, "Expérience d'entrée Windows", 8, Some("TextInputHost.exe"), r),
            win(6, "Réduite", 9, None, (-32000, -32000, 160, 28)),
            win(7, "Minuscule", 9, None, (0, 0, 1, 1)),
            win(8, " Navigateur ", 11, None, r),
            win(9, "Explorateur", 7, Some("explorer.exe"), r),
        ];
        let got = filter_windows(list, 42);
        let names: Vec<&str> = got.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Bloc-notes", "Navigateur", "Explorateur"]);
        assert_eq!(got[0].id, "window:1");
        assert!(got.iter().all(|s| s.kind == SourceKind::Window));
    }

    #[test]
    fn ids_round_trip() {
        let s = Source { id: source_id(SourceKind::Camera, r"\\?\usb#vid"), name: "Cam".into(), kind: SourceKind::Camera };
        assert_eq!(raw_id(&s), Some(r"\\?\usb#vid"));
        let wrong = Source { kind: SourceKind::Screen, ..s };
        assert_eq!(raw_id(&wrong), None, "préfixe d'un autre genre");
    }

    fn cams(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect()
    }

    #[test]
    fn the_two_camera_lists_are_merged_without_duplicates_and_prefixed() {
        let mf = cams(&[("mf:usb#a", "Webcam HD"), ("mf:usb#b", "Webcam HD")]);
        let dshow = cams(&[("dshow:@device:1", "  webcam hd "), ("dshow:@device:2", "Webcam HD"), ("dshow:@device:3", "Webcam HD"), ("dshow:@device:4", "Virtual Cam")]);
        let all = merge_cameras(mf, dshow);
        let got: Vec<(&str, &str)> = all.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect();
        // Deux caméras de Media Foundation : deux doublons de DirectShow retirés, le troisième est une autre caméra.
        assert_eq!(got, [("camera:mf:usb#a", "Webcam HD"), ("camera:mf:usb#b", "Webcam HD"), ("camera:dshow:@device:3", "Webcam HD"), ("camera:dshow:@device:4", "Virtual Cam")]);
        assert!(all.iter().all(|s| s.kind == SourceKind::Camera));
        // Media Foundation ne liste rien : DirectShow reste seul.
        let only = merge_cameras(Vec::new(), cams(&[("dshow:x", "OBS Virtual Camera")]));
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].id, "camera:dshow:x");
        assert!(merge_cameras(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn a_camera_saved_without_an_engine_prefix_is_read_as_media_foundation() {
        assert_eq!(camera_engine(r"\\?\usb#vid"), (CameraEngine::MediaFoundation, r"\\?\usb#vid"));
        assert_eq!(camera_engine(r"mf:\\?\usb#vid"), (CameraEngine::MediaFoundation, r"\\?\usb#vid"));
        assert_eq!(camera_engine("dshow:@device:pnp:x"), (CameraEngine::DirectShow, "@device:pnp:x"));
        assert_eq!(canonical_id(r"camera:\\?\usb#vid"), r"camera:mf:\\?\usb#vid");
        assert_eq!(canonical_id("camera:mf:abc"), "camera:mf:abc");
        assert_eq!(canonical_id("camera:dshow:abc"), "camera:dshow:abc");
        assert_eq!(canonical_id("screen:1"), "screen:1", "seules les caméras changent");
        // L'ancien identifiant retrouve sa caméra dans la liste fusionnée.
        let list = merge_cameras(cams(&[(r"mf:\\?\usb#vid", "Cam")]), Vec::new());
        assert!(list.iter().any(|s| s.id == canonical_id(r"camera:\\?\usb#vid")));
    }

    #[test]
    fn fit_keeps_ratio_and_never_upscales() {
        assert_eq!(fit(2560, 1440, Quality::HD_30), (1280, 720));
        assert_eq!(fit(3440, 1440, Quality::FHD_30), (1920, 804));
        assert_eq!(fit(800, 600, Quality::FHD_60), (800, 600));
        assert_eq!(fit(1001, 777, Quality::SOURCE), (1000, 776));
        assert_eq!(fit(600, 1200, Quality::HD_30), (360, 720), "fenêtre en hauteur");
        assert_eq!(fit(0, 10, Quality::HD_30), (2, 2));
    }

    fn fmt(width: u32, height: u32, fps: f32, subtype: &str) -> CamFormat {
        CamFormat { width, height, fps, subtype: subtype.into() }
    }

    #[test]
    fn closest_camera_format() {
        let list = [
            fmt(640, 480, 30.0, "YUY2"),
            fmt(1280, 720, 30.0, "MJPG"),
            fmt(1280, 720, 30.0, "NV12"),
            fmt(1920, 1080, 30.0, "MJPG"),
            fmt(1280, 720, 10.0, "YUY2"),
            fmt(1280, 720, 60.0, "MJPG"),
        ];
        assert_eq!(closest_format(&list, Quality::HD_30), Some(2), "même taille, même fréquence, brut");
        assert_eq!(closest_format(&list, Quality::FHD_30), Some(3));
        assert_eq!(closest_format(&list, Quality::FHD_60), Some(3), "la définition passe avant la fréquence");
        assert_eq!(closest_format(&list, Quality::SOURCE), Some(3));
        assert_eq!(closest_format(&list[..1], Quality::FHD_60), Some(0), "un seul format : celui-là");
        assert_eq!(closest_format(&[], Quality::HD_30), None);
        let small = [fmt(640, 480, 30.0, "NV12"), fmt(1280, 720, 15.0, "NV12")];
        assert_eq!(closest_format(&small, Quality::HD_30), Some(1), "720p à 15 i/s plutôt que 480p");
    }

    #[test]
    fn spare_buffers_are_reused_then_dropped() {
        hold_spares();
        drop_spares();
        let mut v = spare(1000);
        v.extend_from_slice(&[7; 1000]);
        let ptr = v.as_ptr();
        recycle(Frame { width: 1, height: 1, pts_us: 0, data: crate::video::FrameData::Bgra(v) });
        let again = spare(800);
        assert!(again.is_empty() && again.capacity() >= 1000);
        assert_eq!(again.as_ptr(), ptr, "le même tampon, sans nouvelle allocation");
        recycle(Frame { width: 1, height: 1, pts_us: 0, data: crate::video::FrameData::Bgra(again) });
        // Plus grand que ce qui attend : un neuf, et l'ancien est lâché.
        assert!(spare(5000).capacity() >= 5000);
        assert!(SPARES.lock().unwrap().is_empty());
        for _ in 0..MAX_SPARES + 3 {
            recycle(Frame { width: 1, height: 1, pts_us: 0, data: crate::video::FrameData::Bgra(vec![0; 16]) });
        }
        assert_eq!(SPARES.lock().unwrap().len(), MAX_SPARES);
        drop_spares();
        assert!(SPARES.lock().unwrap().is_empty());
    }

    #[test]
    fn the_encoder_box_replaces_the_wanted_quality() {
        let want = Quality::SOURCE_60;
        assert_eq!(effective_quality(want, 0), want, "rien de dit : la qualité demandée");
        assert_eq!(effective_quality(want, pack_box(0, 720)), want, "boîte incomplète : ignorée");
        let q = effective_quality(want, pack_box(1280, 720));
        assert_eq!((q.width, q.height, q.fps), (1280, 720, 60));
        // Un écran large est réduit une seule fois, directement à la taille de l'encodeur.
        assert_eq!(fit(5120, 1440, q), (1280, 360));
        assert_eq!(fit(2560, 1440, effective_quality(Quality::FHD_30, pack_box(1920, 1080))), (1920, 1080));
        // Ce que dit `fit_to` arrive à la capture par le mot partagé.
        let target = Arc::new(AtomicU64::new(0));
        let handle = CaptureHandle::new(Box::new(|| {}), Arc::default()).with_target(target.clone());
        handle.fit_to(1920, 1080);
        assert_eq!(target.load(Ordering::Relaxed), pack_box(1920, 1080));
        handle.fit_to(1280, 720);
        assert_eq!(effective_quality(want, target.load(Ordering::Relaxed)).width, 1280);
    }

    #[test]
    fn presets() {
        assert!(Quality::SOURCE.is_source() && !Quality::HD_30.is_source());
        // « Source » existe aux deux cadences ; la taille ne dépend pas de la cadence.
        assert!(Quality::SOURCE_60.is_source() && Quality::SOURCE_60.fps == 60 && Quality::SOURCE_60 != Quality::SOURCE);
        assert_eq!(fit(1001, 777, Quality::SOURCE_60), (1000, 776));
        assert_eq!(Quality::PRESETS.len(), 5);
        assert_eq!(Quality::default(), Quality::HD_30);
    }
}

#[cfg(all(test, windows))]
mod live_tests {
    use super::*;

    /// Capture réelle du premier écran (à lancer à la main : `--ignored`).
    #[test]
    #[ignore]
    fn a_real_screen_is_captured_through_the_kept_texture() {
        let Some(s) = screens().into_iter().next() else { return };
        let snap = snapshot(&s, 640).expect("vignette");
        let crate::video::FrameData::Bgra(px) = &snap.data else { panic!("BGRA attendu") };
        assert_eq!(px.len(), 4 * snap.width as usize * snap.height as usize);
        assert!(px.iter().any(|b| *b != 0), "image toute noire");
        let seen = std::sync::Arc::new(std::sync::Mutex::new((0u32, 0usize, (0u32, 0u32))));
        let s2 = seen.clone();
        let h = open(
            &s,
            Quality::SOURCE_60,
            Box::new(move |f| {
                let mut g = s2.lock().unwrap();
                g.0 += 1;
                g.2 = (f.width, f.height);
                if let crate::video::FrameData::Bgra(v) = &f.data {
                    g.1 = v.len();
                }
                recycle(f);
            }),
        )
        .expect("capture");
        std::thread::sleep(std::time::Duration::from_secs(3));
        drop(h);
        let g = seen.lock().unwrap();
        eprintln!("{} images en 3 s, {}x{}, {} octets", g.0, g.2.0, g.2.1, g.1);
        assert!(g.0 >= 1);
        assert_eq!(g.1, 4 * g.2.0 as usize * g.2.1 as usize);
        drop_spares();
    }
}
