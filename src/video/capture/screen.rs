//! Écrans et fenêtres par Windows Graphics Capture (crate `windows-capture`,
//! qui porte l'interop COM et D3D11). Chaque capture a son fil, créé par la
//! crate ; les pixels sont lus par une texture intermédiaire D3D11 (copie
//! GPU puis lecture mappée), puis réduits à la taille voulue.
//!
//! Bordure jaune de Windows : comportement standard pendant un partage (on
//! ne la retire pas, c'est l'indicateur de Windows). Seules les vignettes la
//! retirent quand Windows le permet, pour ne pas faire clignoter chaque fenêtre.

use super::cursor::{Pointer, Target as PointerTarget};
use super::gpu;
use super::pixels::scale_bgra;
use super::{effective_quality, fit, source_id, CaptureError, E_ACCESSDENIED, CaptureHandle, Options, Quality, Source, SourceKind, WindowInfo};
use crate::video::{Frame, FrameData};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame as WgcFrame;
use windows_capture::graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl};
use windows_capture::monitor::Monitor;
use windows_capture::settings::{ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, GraphicsCaptureItemType, MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings};
use windows_capture::window::Window;

/// Attente de la première image d'une vignette.
const SNAPSHOT_WAIT: Duration = Duration::from_millis(1500);

fn backend(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Backend(e.to_string())
}

/// Erreur de Windows : le refus de la confidentialité (`E_ACCESSDENIED`, réglage
/// « Captures d'écran et enregistrement » de Windows 11) devient
/// [`CaptureError::ScreenDenied`], toute autre erreur reste telle quelle.
fn classify(code: i32, message: String) -> CaptureError {
    if code == E_ACCESSDENIED {
        CaptureError::ScreenDenied
    } else {
        CaptureError::Backend(message)
    }
}

/// Attente au plus longue d'une réponse à l'invite de Windows.
const CONSENT_LIMIT: Duration = Duration::from_secs(120);
/// Pas de l'attente de la réponse de Windows.
const CONSENT_POLL: Duration = Duration::from_millis(50);

/// Demande à Windows l'autorisation de capture programmatique dont cette
/// application a besoin (Windows 11 récent), avec la réponse attendue au plus
/// [`CONSENT_LIMIT`].
///
/// Sûr : un refus net (réglage « Captures d'écran et enregistrement » coupé)
/// est rendu tel quel, et la réponse est attendue sans bloquer l'interface.
/// À vérifier sur Windows 11 : si l'invite du système apparaît pour cet
/// exécutable, et à quelle première ouverture ; un exécutable non empaqueté
/// peut répondre « non déclaré » sans invite, auquel cas l'appel est sans effet
/// et la décision revient à l'ouverture de la capture.
///
/// Interface absente (Windows plus ancien) ou réponse indécise : `Ok`, la
/// capture part comme avant et c'est Windows qui tranche à son ouverture.
/// Seul un refus net (`DeniedByUser`, `DeniedBySystem`) donne `ScreenDenied`.
///
/// Adapté de Serein (crates/discord-voice/src/screen/capture_windows.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
fn request_access() -> Result<(), CaptureError> {
    use windows_future::{AsyncStatus, IAsyncInfo};
    use windows::core::Interface;
    use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
    // SAFETY: l'activation WinRT demande un appartement initialisé sur ce fil ;
    // un mode déjà initialisé est sans effet, seul l'appel ci-dessous décide.
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
    }
    // Les versions de Windows sans cette interface disent leur décision à l'ouverture de la capture.
    let Ok(operation) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Programmatic) else { return Ok(()) };
    let Ok(info) = operation.cast::<IAsyncInfo>() else { return Ok(()) };
    let start = Instant::now();
    while info.Status() == Ok(AsyncStatus::Started) {
        if start.elapsed() > CONSENT_LIMIT {
            let _ = info.Cancel();
            return Ok(());
        }
        std::thread::sleep(CONSENT_POLL);
    }
    match operation.GetResults() {
        Ok(status) if consent_refused(status) => Err(CaptureError::ScreenDenied),
        // Un exécutable non empaqueté répond « non déclaré » même là où la capture est
        // permise : cette décision revient à l'ouverture de la capture.
        _ => Ok(()),
    }
}

/// Le propriétaire a-t-il refusé la capture ?
fn consent_refused(status: windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus) -> bool {
    use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus as Status;
    status == Status::DeniedByUser || status == Status::DeniedBySystem
}

pub(super) fn screens() -> Vec<Source> {
    let Ok(list) = Monitor::enumerate() else { return Vec::new() };
    list.iter()
        .enumerate()
        .map(|(i, m)| {
            let name = m.name().ok().filter(|n| !n.trim().is_empty()).or_else(|| m.device_string().ok()).unwrap_or_else(|| (i + 1).to_string());
            Source { id: source_id(SourceKind::Screen, &m.as_raw_hmonitor().expose_provenance().to_string()), name, kind: SourceKind::Screen }
        })
        .collect()
}

pub(super) fn windows() -> Vec<WindowInfo> {
    let Ok(list) = Window::enumerate() else { return Vec::new() };
    list.iter()
        .filter_map(|w| {
            let r = w.rect().ok()?;
            Some(WindowInfo {
                handle: w.as_raw_hwnd().expose_provenance(),
                title: w.title().unwrap_or_default(),
                pid: w.process_id().unwrap_or(0),
                exe: w.process_name().ok(),
                rect: (r.left, r.top, r.right - r.left, r.bottom - r.top),
            })
        })
        .collect()
}

/// Processus d'une fenêtre (pour capter le son de son application).
pub(super) fn window_pid(raw: &str) -> Option<u32> {
    let addr: usize = raw.parse().ok()?;
    let w = Window::from_raw_hwnd(std::ptr::with_exposed_provenance_mut(addr));
    w.is_valid().then(|| w.process_id().ok()).flatten()
}

/// Ce que la capture vise, retrouvé d'après l'identifiant.
enum Target {
    Screen(Monitor),
    Window(Window),
}

impl TryFrom<Target> for GraphicsCaptureItemType {
    type Error = windows::core::Error;

    fn try_from(t: Target) -> Result<Self, Self::Error> {
        match t {
            Target::Screen(m) => m.try_into(),
            Target::Window(w) => w.try_into(),
        }
    }
}

fn target(kind: SourceKind, raw: &str) -> Result<Target, CaptureError> {
    let addr: usize = raw.parse().map_err(|_| CaptureError::NotFound)?;
    let ptr = std::ptr::with_exposed_provenance_mut(addr);
    match kind {
        SourceKind::Screen => {
            let m = Monitor::from_raw_hmonitor(ptr);
            // Une poignée d'écran périmée (écran débranché) n'est plus dans la liste.
            Monitor::enumerate().map_err(backend)?.contains(&m).then_some(Target::Screen(m)).ok_or(CaptureError::NotFound)
        }
        SourceKind::Window => {
            let w = Window::from_raw_hwnd(ptr);
            w.is_valid().then_some(Target::Window(w)).ok_or(CaptureError::NotFound)
        }
        SourceKind::Camera => Err(CaptureError::NotFound),
    }
}

enum Sink {
    Stream(Box<dyn FnMut(Frame) + Send>),
    Once(mpsc::Sender<Frame>),
}

struct Flags {
    want: Quality,
    sink: Sink,
    ended: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    /// Boîte d'encodage dite par le fil d'envoi (voir [`CaptureHandle::fit_to`]).
    target: Arc<AtomicU64>,
    /// Taille native de la source, écrite à chaque image (voir [`CaptureHandle::source_size`]).
    source: Arc<AtomicU64>,
    /// Pointeur composé dans les images (le pointeur de Windows est alors coupé).
    pointer: Option<Pointer>,
    /// Réduction et conversion par la carte graphique demandées (partage suivi, réglage actif).
    gpu: bool,
}

/// Durée d'échecs de lecture de suite tolérée avant d'abandonner la capture.
const FAILURE_GRACE: Duration = Duration::from_millis(1500);

/// Nombre d'images gardées de suite sans lecture réussie au-delà duquel la
/// capture est abandonnée : `FAILURE_GRACE` à la cadence voulue, 3 au moins.
fn failure_limit(fps: u32) -> u32 {
    ((u64::from(fps.max(1)) * FAILURE_GRACE.as_millis() as u64 / 1000) as u32).max(3)
}

/// Un échec de lecture de plus : vrai s'il faut abandonner (`count` échecs
/// de suite, `limit` atteint). Le compteur est remis à 0 par la première lecture réussie.
fn give_up(count: &mut u32, limit: u32) -> bool {
    *count += 1;
    *count >= limit
}

struct Handler {
    want: Quality,
    sink: Sink,
    ended: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    target: Arc<AtomicU64>,
    source: Arc<AtomicU64>,
    /// Lectures ratées de suite.
    failures: u32,
    period: Duration,
    start: Instant,
    /// Instant où la prochaine image est due.
    due: Option<Instant>,
    /// Texture de lecture, gardée d'une image à l'autre.
    staging: Option<Staging>,
    pointer: Option<Pointer>,
    /// Chemin par la carte graphique ; `None` : coupé, ou abandonné après des échecs (le processeur prend la suite).
    gpu: Option<gpu::Path>,
}

/// Texture intermédiaire lisible par le processeur, à la taille de la source.
/// La crate en créait une neuve à chaque image (33 Mo en 4K, demandés au
/// pilote graphique puis rendus soixante fois par seconde) : celle-ci sert
/// tant que la taille ne change pas.
struct Staging {
    tex: windows_capture::d3d11::SendDirectX<windows_capture::d3d11::StagingTexture>,
    size: (u32, u32),
}

impl Staging {
    /// Copie `frame` dans la texture et donne ses octets (lignes espacées de
    /// `stride`) à `read`.
    fn read<R>(slot: &mut Option<Staging>, frame: &WgcFrame, read: impl FnOnce(&[u8], usize) -> R) -> Result<R, String> {
        use windows::Win32::Graphics::Direct3D11::{D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ};
        let size = (frame.width(), frame.height());
        if slot.as_ref().is_none_or(|s| s.size != size) {
            let tex = windows_capture::d3d11::StagingTexture::new(frame.device(), size.0, size.1, frame.desc().Format).map_err(|e| e.to_string())?;
            *slot = Some(Staging { tex: windows_capture::d3d11::SendDirectX::new(tex), size });
        }
        let Some(s) = slot.as_ref() else { return Err("texture de lecture absente".into()) };
        let (ctx, tex) = (frame.device_context(), s.tex.0.texture());
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: les deux textures sont du même périphérique, de même taille
        // et de même format ; la nôtre est une texture de lecture (STAGING,
        // accès processeur). Entre Map et Unmap, `pData` désigne
        // `RowPitch` octets par ligne sur `size.1` lignes, dont on ne lit que
        // les `4 * largeur` premiers de la dernière ; rien n'est gardé après Unmap.
        unsafe {
            ctx.CopyResource(tex, frame.as_raw_texture());
            ctx.Map(tex, 0, D3D11_MAP_READ, 0, Some(&mut map)).map_err(|e| e.to_string())?;
            let stride = map.RowPitch as usize;
            let (w, h) = (size.0 as usize, size.1 as usize);
            let out = if map.pData.is_null() || h == 0 || stride < 4 * w {
                Err("texture de lecture illisible".to_string())
            } else {
                Ok(read(std::slice::from_raw_parts(map.pData.cast::<u8>(), stride * (h - 1) + 4 * w), stride))
            };
            ctx.Unmap(tex, 0);
            out
        }
    }
}

/// Intervalle minimal à demander à Windows entre deux images, d'après la
/// fréquence de l'écran `hz` et la cadence voulue `fps`. Windows livre sinon
/// une image à chaque rafraîchissement (239 par seconde sur un écran à
/// 239 Hz) pour qu'on en jette les trois quarts.
///
/// Seulement quand la cadence voulue tombe sur un multiple entier `k` de la
/// période de l'écran (à 2 % près) : l'intervalle vaut alors `k − ½` périodes,
/// et une image sur `k` passe, à intervalles réguliers. Un intervalle
/// quelconque (les trois quarts d'une période, par exemple) livrerait des
/// images irrégulières (12,6 et 25,1 ms en alternance à 239 Hz). Sinon (143 ou
/// 144 Hz pour 60 images par seconde) : `None`, l'intervalle de Windows, et
/// `keep` trie.
///
/// Exemples : 239 Hz → 14,6 ms pour 60 images par seconde, 31,4 ms pour 30 ;
/// 120 Hz → 12,5 ms pour 60.
fn min_interval(hz: u32, fps: u32) -> Option<Duration> {
    if hz == 0 || fps == 0 {
        return None;
    }
    // Rapport entre la période voulue et celle de l'écran : hz / fps.
    let k = (u64::from(hz) * 2 + u64::from(fps)) / (2 * u64::from(fps));
    // |k / hz − 1 / fps| ≤ 2 % de 1 / fps, soit |k × fps − hz| × 50 ≤ hz.
    let off = (k * u64::from(fps)).abs_diff(u64::from(hz));
    if k < 2 || off * 50 > u64::from(hz) {
        return None;
    }
    // (k − ½) / hz, en microsecondes.
    Some(Duration::from_micros((2 * k - 1) * 1_000_000 / (2 * u64::from(hz))))
}

/// Fréquence de l'écran visé (de celui qui porte la fenêtre partagée).
fn refresh_hz(t: &Target) -> Option<u32> {
    let monitor = match t {
        Target::Screen(m) => m.refresh_rate().ok()?,
        Target::Window(w) => {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
            // SAFETY: la poignée vient d'une fenêtre que Windows a énumérée ;
            // MonitorFromWindow la valide lui-même et rend l'écran le plus proche.
            let hmon = unsafe { MonitorFromWindow(HWND(w.as_raw_hwnd()), MONITOR_DEFAULTTONEAREST) };
            Monitor::from_raw_hmonitor(hmon.0).refresh_rate().ok()?
        }
    };
    Some(monitor)
}

/// Faut-il garder l'image arrivée à `now` ? Rend alors la nouvelle échéance.
/// L'échéance avance d'une période exacte à chaque image gardée : sur un
/// écran plus rapide que la cadence voulue (144 Hz pour 60 images/s), la
/// moyenne tombe juste, là où « assez loin de la précédente » n'en gardait
/// qu'une sur trois (48 images/s, irrégulières).
fn keep(due: Option<Instant>, now: Instant, period: Duration) -> Option<Instant> {
    match due {
        None => Some(now + period),
        Some(d) if now + period / 8 < d => None,
        // Très en retard (écran resté immobile) : on repart de maintenant.
        Some(d) if now > d + period => Some(now + period),
        Some(d) => Some(d + period),
    }
}

impl Handler {
    /// L'image réduite et convertie en NV12 par la carte graphique, le pointeur composé dedans.
    /// `None` : chemin coupé ou en échec pour cette image, le processeur la prend (après trop
    /// d'échecs de suite, la carte n'est plus essayée pour cette capture).
    fn gpu_image(&mut self, frame: &WgcFrame, src: (u32, u32), dst: (u32, u32), now: Instant) -> Option<Frame> {
        let path = self.gpu.as_mut()?;
        let (mut y, mut uv) = (super::spare(dst.0 as usize * dst.1 as usize), super::spare(dst.0 as usize * dst.1 as usize / 2));
        match path.frame(frame.device(), frame.device_context(), frame.as_raw_texture(), src, dst, (&mut y, &mut uv)) {
            Ok(()) => {
                // La carte a réussi : le compte d'échecs de lecture du processeur repart de zéro.
                self.failures = 0;
                if let Some(pointer) = &mut self.pointer {
                    pointer.draw_nv12(&mut y, &mut uv, dst, src);
                }
                Some(Frame { width: dst.0, height: dst.1, pts_us: now.duration_since(self.start).as_micros() as u64, data: FrameData::Nv12 { y, uv } })
            }
            Err(e) => {
                super::recycle(Frame { width: 0, height: 0, pts_us: 0, data: FrameData::Nv12 { y, uv } });
                if path.exhausted() {
                    crate::sharelog::line(format_args!("capture : carte graphique abandonnée après des échecs répétés ({e}), conversion par le processeur"));
                    self.gpu = None;
                } else if path.first_failure() {
                    crate::sharelog::line(format_args!("capture : conversion par la carte graphique impossible ({e}), image prise par le processeur"));
                }
                None
            }
        }
    }
}

impl GraphicsCaptureApiHandler for Handler {
    type Flags = Flags;
    type Error = String;

    fn new(ctx: Context<Flags>) -> Result<Self, String> {
        let Flags { want, sink, ended, failed, target, source, pointer, gpu } = ctx.flags;
        let period = Duration::from_micros(1_000_000 / u64::from(want.fps.max(1)));
        Ok(Handler { want, sink, ended, failed, target, source, failures: 0, period, start: Instant::now(), due: None, staging: None, pointer, gpu: gpu.then(gpu::Path::new) })
    }

    fn on_frame_arrived(&mut self, frame: &mut WgcFrame, control: InternalCaptureControl) -> Result<(), String> {
        let now = Instant::now();
        // Windows livre au rythme de l'écran : on ne garde que la fréquence voulue.
        let Some(due) = keep(self.due, now, self.period) else { return Ok(()) };
        self.due = Some(due);
        let (w, h) = (frame.width(), frame.height());
        self.source.store(super::pack_box(w, h), Ordering::Relaxed);
        // Réduite une seule fois, à la taille que veut l'encodeur (son palier) :
        // le fil d'envoi n'a plus à la réduire de nouveau, ni à réallouer.
        let (dw, dh) = fit(w, h, effective_quality(self.want, self.target.load(Ordering::Relaxed)));
        if let Some(image) = self.gpu_image(frame, (w, h), (dw, dh), now) {
            if let Sink::Stream(on_frame) = &mut self.sink {
                on_frame(image);
            }
            return Ok(());
        }
        let mut out = super::spare(4 * dw as usize * dh as usize);
        let read = match Staging::read(&mut self.staging, frame, |src, stride| scale_bgra(src, w, h, stride, dw, dh, &mut out)) {
            Ok(r) => r,
            // Échec passager (périphérique perdu, redimensionnement) : la texture de
            // lecture est refaite à l'image suivante ; propager l'erreur arrêterait la
            // bibliothèque sans `on_closed`, et le direct resterait figé sans message.
            Err(e) => {
                self.staging = None;
                if self.failures == 0 {
                    crate::sharelog::line(format_args!("capture : lecture de l'image impossible ({e})"));
                }
                if give_up(&mut self.failures, failure_limit(self.want.fps)) {
                    crate::sharelog::line(format_args!("capture : abandon après des échecs de lecture répétés"));
                    self.failed.store(true, Ordering::Relaxed);
                    self.ended.store(true, Ordering::Relaxed);
                    control.stop();
                }
                return Ok(());
            }
        };
        self.failures = 0;
        if !read {
            return Ok(());
        }
        // Le pointeur système, là où Windows le montre (absent des jeux en présentation
        // indépendante pour la capture de Windows) : une lecture de position et un mélange
        // de quelques centaines de pixels, forme gardée par poignée.
        if let Some(pointer) = &mut self.pointer {
            pointer.draw(&mut out, (dw, dh), (w, h));
        }
        let image = Frame { width: dw, height: dh, pts_us: now.duration_since(self.start).as_micros() as u64, data: FrameData::Bgra(out) };
        match &mut self.sink {
            Sink::Stream(on_frame) => on_frame(image),
            Sink::Once(tx) => {
                let _ = tx.send(image);
                control.stop();
            }
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), String> {
        self.ended.store(true, Ordering::Relaxed);
        Ok(())
    }
}

type Control = windows_capture::capture::CaptureControl<Handler, String>;

/// Ce que partagent le fil de capture et celui qui l'a ouverte.
#[derive(Clone, Default)]
struct Shared {
    ended: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    target: Arc<AtomicU64>,
    source: Arc<AtomicU64>,
    /// Partage suivi (et non vignette d'une image) : l'intervalle minimal d'images peut être demandé.
    paced: bool,
    /// Pointeur composé par Ferrocord (partage suivi seulement) plutôt que dessiné par Windows.
    compose_pointer: bool,
}

fn start(kind: SourceKind, raw: &str, want: Quality, cursor: bool, border: DrawBorderSettings, sink: Sink, shared: Shared) -> Result<Control, CaptureError> {
    let item = target(kind, raw)?;
    // Pointeur composé par nous (partage suivi) : celui de Windows est coupé, pour qu'il ne soit pas en double.
    let compose = cursor && shared.compose_pointer;
    let cursor = if cursor && !compose { CursorCaptureSettings::Default } else { CursorCaptureSettings::WithoutCursor };
    // Une seule image sur `k` demandée à Windows quand la cadence voulue en est un multiple entier.
    let interval = if shared.paced && GraphicsCaptureApi::is_minimum_update_interval_supported().unwrap_or(false) { refresh_hz(&item).and_then(|hz| min_interval(hz, want.fps)) } else { None };
    let pointer = compose.then(|| {
        Pointer::new(match &item {
            Target::Screen(m) => PointerTarget::Display(m.as_raw_hmonitor().expose_provenance()),
            Target::Window(w) => PointerTarget::Window(w.as_raw_hwnd().expose_provenance()),
        })
    });
    // La bibliothèque perd le code de Windows quand la conversion de la source échoue (elle ne
    // dit plus que « conversion impossible ») : un essai à part le garde, pour reconnaître le refus.
    if let Err(e) = GraphicsCaptureItemType::try_from(target(kind, raw)?) {
        let message = e.message();
        return Err(classify(e.code().0, if message.is_empty() { e.to_string() } else { message }));
    }
    let gpu = shared.paced && super::gpu_conversion();
    let Shared { ended, failed, target, source, .. } = shared;
    let settings = Settings::new(
        item,
        cursor,
        border,
        SecondaryWindowSettings::Default,
        interval.map_or(MinimumUpdateIntervalSettings::Default, MinimumUpdateIntervalSettings::Custom),
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        Flags { want, sink, ended, failed, target, source, pointer, gpu },
    );
    Handler::start_free_threaded(settings).map_err(|e| match &e {
        windows_capture::capture::GraphicsCaptureApiError::GraphicsCaptureApiError(windows_capture::graphics_capture_api::Error::WindowsError(w)) => classify(w.code().0, e.to_string()),
        _ => backend(e),
    })
}

pub(super) fn open(kind: SourceKind, raw: &str, want: Quality, opts: Options, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<CaptureHandle, CaptureError> {
    // Autorisation de capture de Windows 11, demandée à l'ouverture d'un partage (pas aux
    // vignettes, pour ne pas montrer l'invite sur la liste des sources).
    request_access()?;
    let shared = Shared { paced: true, compose_pointer: true, ..Shared::default() };
    // Sans le cadre jaune que Windows dessine autour de ce qui est capturé
    // (gênant pendant tout un partage, signalé par l'utilisateur, 0.1.15),
    // là où Windows le permet (Windows 11) ; refusé : avec, comme avant.
    // Le rappel est partagé pour pouvoir servir au second essai.
    let callback = Arc::new(std::sync::Mutex::new(on_frame));
    let run = |border| {
        let s = callback.clone();
        let sink: Box<dyn FnMut(Frame) + Send> = Box::new(move |f| (s.lock().unwrap_or_else(std::sync::PoisonError::into_inner))(f));
        start(kind, raw, want, opts.cursor, border, Sink::Stream(sink), shared.clone())
    };
    let control = if borderless() { run(DrawBorderSettings::WithoutBorder).or_else(|_| run(DrawBorderSettings::Default))? } else { run(DrawBorderSettings::Default)? };
    let halt = control.halt_handle();
    Ok(CaptureHandle::new(
        Box::new(move || {
            let _ = control.stop();
        }),
        shared.ended,
    )
    .with_failure(shared.failed, halt)
    .with_target(shared.target)
    .with_source(shared.source))
}

/// Windows sait capturer sans dessiner son cadre jaune.
pub(super) fn borderless() -> bool {
    GraphicsCaptureApi::is_border_settings_supported().unwrap_or(false)
}

pub(super) fn snapshot(kind: SourceKind, raw: &str, max_w: u32) -> Result<Frame, CaptureError> {
    let want = Quality { width: max_w.max(2), height: u32::MAX / 2, fps: 30 };
    let run = |border| {
        let (tx, rx) = mpsc::channel();
        start(kind, raw, want, true, border, Sink::Once(tx), Shared::default()).map(|c| (c, rx))
    };
    let (control, rx) = if borderless() {
        // Sans bordure refusé par Windows : avec, comme un partage.
        run(DrawBorderSettings::WithoutBorder).or_else(|_| run(DrawBorderSettings::Default))?
    } else {
        run(DrawBorderSettings::Default)?
    };
    let got = rx.recv_timeout(SNAPSHOT_WAIT);
    let _ = control.stop();
    got.map_err(|_| CaptureError::Backend("aucune image".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Images gardées en une seconde pour un écran à `hz` et une cadence voulue `fps`.
    fn kept(hz: u64, fps: u64) -> usize {
        let (t0, period) = (Instant::now(), Duration::from_micros(1_000_000 / fps));
        let mut due = None;
        (0..hz)
            .filter(|k| {
                let next = keep(due, t0 + Duration::from_micros(k * 1_000_000 / hz), period);
                if next.is_some() {
                    due = next;
                }
                next.is_some()
            })
            .count()
    }

    fn ms(d: Option<Duration>) -> Option<f64> {
        d.map(|d| (d.as_secs_f64() * 10_000.0).round() / 10.0)
    }

    #[test]
    fn l_intervalle_minimal_ne_se_pose_que_sur_un_multiple_entier() {
        // 239 Hz : une image sur quatre (60 i/s) ou sur huit (30 i/s), à (k − ½) périodes.
        assert_eq!(ms(min_interval(239, 60)), Some(14.6));
        assert_eq!(ms(min_interval(239, 30)), Some(31.4));
        assert_eq!(ms(min_interval(120, 60)), Some(12.5));
        assert_eq!(ms(min_interval(240, 60)), Some(14.6));
        assert_eq!(ms(min_interval(144, 60)), None, "144 Hz : pas un multiple");
        assert_eq!(ms(min_interval(143, 60)), None);
        assert_eq!(ms(min_interval(144, 30)), None, "4,8 périodes : pas un multiple");
        assert_eq!(ms(min_interval(60, 60)), None, "écran à la cadence voulue");
        assert_eq!(ms(min_interval(60, 30)), Some(25.0));
        assert_eq!(ms(min_interval(30, 60)), None, "écran plus lent");
        assert_eq!(ms(min_interval(0, 60)), None);
    }

    #[test]
    fn avec_l_intervalle_minimal_toutes_les_images_livrees_sont_gardees() {
        // Windows livre une image sur quatre à 239 Hz : toutes les 16,74 ms.
        let (t0, period) = (Instant::now(), Duration::from_micros(1_000_000 / 60));
        let mut due = None;
        let kept = (0..60u64)
            .filter(|k| {
                let next = keep(due, t0 + Duration::from_micros(k * 4 * 1_000_000 / 239), period);
                if next.is_some() {
                    due = next;
                }
                next.is_some()
            })
            .count();
        assert_eq!(kept, 60);
    }

    #[test]
    fn le_refus_de_confidentialite_de_windows_est_distingue_des_autres_erreurs() {
        assert_eq!(classify(E_ACCESSDENIED, "Accès refusé".into()), CaptureError::ScreenDenied);
        assert_eq!(classify(0x8000_4005_u32 as i32, "échec".into()), CaptureError::Backend("échec".into()), "autre erreur : inchangée");
        assert_eq!(classify(0, "x".into()), CaptureError::Backend("x".into()));
    }

    #[test]
    fn seul_un_refus_net_de_l_autorisation_arrete_le_partage() {
        use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus as S;
        assert!(consent_refused(S::DeniedByUser));
        assert!(consent_refused(S::DeniedBySystem));
        assert!(!consent_refused(S::Allowed));
        assert!(!consent_refused(S::NotDeclaredByApp), "exécutable non empaqueté : Windows tranche à l'ouverture");
        assert!(!consent_refused(S::UserPromptRequired));
    }

    #[test]
    fn la_capture_tolere_les_echecs_passagers_puis_abandonne() {
        assert_eq!(failure_limit(60), 90);
        assert_eq!(failure_limit(30), 45);
        assert_eq!(failure_limit(1), 3);
        let limit = failure_limit(30);
        let mut n = 0;
        // Une rafale plus courte que le seuil : on continue.
        assert!((0..limit - 1).all(|_| !give_up(&mut n, limit)));
        // Une lecture réussie remet le compteur à 0 (fait par l'appelant).
        n = 0;
        assert!((0..limit - 1).all(|_| !give_up(&mut n, limit)));
        // Un échec de plus : abandon.
        assert!(give_up(&mut n, limit));
    }

    #[test]
    fn la_cadence_voulue_est_tenue_quel_que_soit_l_ecran() {
        assert_eq!(kept(60, 60), 60);
        assert_eq!(kept(60, 30), 30);
        assert!((59..=61).contains(&kept(144, 60)), "{}", kept(144, 60));
        assert!((29..=31).contains(&kept(144, 30)), "{}", kept(144, 30));
        assert!((59..=61).contains(&kept(240, 60)), "{}", kept(240, 60));
        assert_eq!(kept(30, 60), 30, "écran plus lent : toutes ses images");
    }
}
