// Adapté de Serein (crates/discord-voice/src/camera/windows/directshow.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//
//! Caméras déclarées seulement auprès de DirectShow (caméras virtuelles
//! d'OBS ou de NVIDIA Broadcast, anciens pilotes) : Media Foundation ne les
//! liste pas. Un graphe « caméra → SampleGrabber (RGB24) → NullRenderer » tourne
//! sur un fil à part qui possède tout son COM ; chaque image est recopiée hors
//! du rappel de Windows, puis convertie en BGRA (`pixels`) et réduite à la
//! définition demandée sur ce même fil.
//!
//! Seul fichier de la capture, avec `process_sound`, `cursor` et `screen`,
//! à porter de l'`unsafe` pour DirectShow : l'interface `ISampleGrabber`
//! n'existe pas dans les métadonnées de la crate `windows`, et les types de
//! format (`AM_MEDIA_TYPE`) sont des blocs bruts rendus par les pilotes. Chaque
//! bloc `unsafe` dit ce qu'il suppose ; les interfaces COM sont des valeurs
//! qui se libèrent à leur sortie de portée, et le graphe est arrêté par un garde.
//!
//! Entrée bornée à 1080p ; tout format, toute taille d'image ou tout bloc de
//! format qui sort des bornes est refusé : un pilote virtuel n'est jamais cru sur parole.
#![allow(non_snake_case)] // Les interfaces de Qedit.h gardent le nom de leurs méthodes.

use super::pixels::{rgb24_to_bgra, scale_bgra};
use super::{closest_format, fit, recycle, spare, CamFormat, CaptureError, CaptureHandle, Quality};
use crate::video::{Frame, FrameData};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, interface, w, Interface, BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl};
use windows::Win32::Media::DirectShow::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::IPropertyBag;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, IMoniker};
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR};

const SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
const MAX_WIDTH: usize = 1920;
const MAX_HEIGHT: usize = 1080;
const MAX_BYTES: usize = MAX_WIDTH * MAX_HEIGHT * 4;

/// Sans image depuis ce temps, la caméra est tenue pour perdue.
const SILENCE: Duration = Duration::from_secs(5);
/// Une vignette attend que la caméra ait réglé son exposition.
const WARM_UP: Duration = Duration::from_millis(400);
const SNAPSHOT_WAIT: Duration = Duration::from_secs(4);

/// Pourquoi une caméra n'a pas pu s'ouvrir ou s'est perdue. Les textes passent par
/// `i18n` : ils remontent à l'utilisateur dans la langue de l'interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// COM ou un filtre du graphe refuse.
    Unavailable,
    /// Format de la caméra non pris en charge (hors RGB24, hors bornes).
    Invalid,
    /// La caméra choisie n'est plus dans la liste.
    Gone,
    /// Aucun mode de capture dans les bornes.
    NoMode,
    /// Windows ne sait pas convertir cette caméra en RGB.
    NoRgb,
    /// La caméra a changé de format en cours de route.
    Changed,
}

const UNAVAILABLE: Why = Why::Unavailable;
const INVALID: Why = Why::Invalid;
/// Sans image depuis [`SILENCE`] : réservé au journal.
const TIMEOUT: &str = "la caméra n'envoie plus d'images";

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::i18n::table::share::t as st;
        let lang = crate::i18n::language();
        f.write_str(match self {
            Why::Unavailable => st::ERR_DSHOW_UNAVAILABLE.get(lang),
            Why::Invalid => st::ERR_DSHOW_FORMAT.get(lang),
            Why::Gone => st::ERR_GONE.get(lang),
            Why::NoMode => st::ERR_DSHOW_NO_MODE.get(lang),
            Why::NoRgb => st::ERR_DSHOW_NO_RGB.get(lang),
            Why::Changed => st::ERR_DSHOW_CHANGED.get(lang),
        })
    }
}

fn failure(why: Why) -> CaptureError {
    match why {
        Why::Gone => CaptureError::NotFound,
        other => CaptureError::Backend(other.to_string()),
    }
}

// Les interfaces de Qedit.h sont absentes des métadonnées de `windows` : l'ordre
// des méthodes est celui du SDK, il ne doit jamais changer.
#[interface("6b652fff-11fe-4fce-92ad-0266b5d7c78f")]
unsafe trait ISampleGrabber: IUnknown {
    fn SetOneShot(&self, value: BOOL) -> HRESULT;
    fn SetMediaType(&self, media: *const AM_MEDIA_TYPE) -> HRESULT;
    fn GetConnectedMediaType(&self, media: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn SetBufferSamples(&self, value: BOOL) -> HRESULT;
    fn GetCurrentBuffer(&self, length: *mut i32, buffer: *mut i32) -> HRESULT;
    fn GetCurrentSample(&self, sample: *mut *mut c_void) -> HRESULT;
    fn SetCallback(&self, callback: *mut c_void, method: i32) -> HRESULT;
}

#[interface("0579154a-2b53-4994-b0d0-e773148eff85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn SampleCB(&self, time: f64, sample: *mut c_void) -> HRESULT;
    fn BufferCB(&self, time: f64, buffer: *mut u8, length: i32) -> HRESULT;
}

/// Cadence : au plus une image par période (à 10 % près), les autres sont lâchées dès le rappel.
struct Pacing {
    period: Duration,
    last: Option<Instant>,
}

impl Pacing {
    fn new(fps: u32) -> Self {
        Pacing { period: Duration::from_micros(1_000_000 / u64::from(fps.max(1))), last: None }
    }

    fn ready(&self, now: Instant) -> bool {
        self.last.is_none_or(|t| now.saturating_duration_since(t) >= self.period * 9 / 10)
    }

    fn commit(&mut self, now: Instant) {
        self.last = Some(now);
    }
}

/// Rend à la réserve de la capture le tampon d'une image copiée du pilote.
fn give_back(bytes: Vec<u8>) {
    recycle(Frame { width: 0, height: 0, pts_us: 0, data: FrameData::Bgra(bytes) });
}

/// État du rappel : cadence, et drapeau d'une image invalide déjà signalée.
struct Gate {
    pacing: Pacing,
    broken: bool,
}

#[implement(ISampleGrabberCB)]
struct Callback {
    send: mpsc::SyncSender<Result<Vec<u8>, Why>>,
    last: Mutex<Gate>,
    bytes: usize,
    dimensions: (usize, usize, bool),
}

impl ISampleGrabberCB_Impl for Callback_Impl {
    unsafe fn SampleCB(&self, _: f64, sample: *mut c_void) -> HRESULT {
        let Ok(mut gate) = self.last.try_lock() else {
            return HRESULT(0);
        };
        let now = Instant::now();
        // SAFETY: l'échantillon prêté reste valide jusqu'au retour du rappel. Il n'est
        // jamais gardé : ses octets sont recopiés, et l'encodage se fait sur un autre fil.
        let result = unsafe {
            (|| {
                if gate.broken {
                    return Err(INVALID);
                }
                let sample = IMediaSample::from_raw_borrowed(&sample).ok_or(INVALID)?;
                let length = sample.GetActualDataLength();
                let capacity = sample.GetSize();
                if length < 0 || capacity < length || capacity as usize > MAX_BYTES || length as usize != self.bytes {
                    return Err(INVALID);
                }
                let changed = sample.GetMediaType().map_err(|_| INVALID)?;
                if !changed.is_null() {
                    let media = Media::take(changed);
                    if rgb_dimensions(&media.0)? != self.dimensions {
                        return Err(Why::Changed);
                    }
                }
                if !gate.pacing.ready(now) {
                    return Ok(None);
                }
                let pointer = sample.GetPointer().map_err(|_| INVALID)?;
                if pointer.is_null() {
                    return Err(INVALID);
                }
                // Tampon puisé dans la réserve de la capture, rendu par le fil de travail : pas
                // d'allocation de plusieurs Mo à chaque image retenue.
                let mut bytes = spare(length as usize);
                bytes.extend_from_slice(std::slice::from_raw_parts(pointer, length as usize));
                Ok(Some(bytes))
            })()
        };
        // Une seule image, au plus `MAX_BYTES`, attend le fil de travail.
        match result {
            Ok(Some(bytes)) => {
                // Une image que le fil occupé ne prend pas ne use pas la cadence.
                match self.send.try_send(Ok(bytes)) {
                    Ok(()) => gate.pacing.commit(now),
                    Err(mpsc::TrySendError::Full(Ok(bytes)) | mpsc::TrySendError::Disconnected(Ok(bytes))) => give_back(bytes),
                    Err(_) => {}
                }
            }
            Ok(None) => {}
            Err(error) => {
                gate.broken = true;
                let _ = self.send.try_send(Err(error));
            }
        }
        HRESULT(0)
    }

    unsafe fn BufferCB(&self, _: f64, _: *mut u8, _: i32) -> HRESULT {
        HRESULT(0)
    }
}

/// Format de média rendu par DirectShow : ses deux champs alloués sont libérés avec lui.
struct Media(AM_MEDIA_TYPE);

impl Media {
    /// # Safety
    /// `pointer` est un bloc `CoTaskMem` rendu par DirectShow, dont l'appelant devient propriétaire.
    unsafe fn take(pointer: *mut AM_MEDIA_TYPE) -> Self {
        // SAFETY: l'appelant a obtenu ce bloc de DirectShow ; il est lu une fois, puis libéré.
        unsafe {
            let media = pointer.read();
            CoTaskMemFree(Some(pointer.cast()));
            Self(media)
        }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: DirectShow transmet ces deux champs à l'appelant, qui les libère ici (une fois).
        unsafe {
            CoTaskMemFree(Some(self.0.pbFormat.cast()));
            ManuallyDrop::drop(&mut self.0.pUnk);
        }
    }
}

/// COM initialisé sur ce fil jusqu'à la sortie de portée (à déclarer avant toute interface COM).
struct ComScope;

impl ComScope {
    fn new() -> Option<Self> {
        // SAFETY: appel sans pointeur ; l'appariement avec `CoUninitialize` est fait par `Drop`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok().then_some(ComScope) }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        // SAFETY: apparié avec le `CoInitializeEx` réussi de `new`, sur le même fil.
        unsafe { CoUninitialize() };
    }
}

/// Périphériques de capture vidéo de DirectShow : (identifiant, nom, moniker). À appeler
/// sur un fil dont le COM est initialisé ; les monikers ne sortent pas de ce fil.
fn monikers() -> Result<Vec<(String, String, IMoniker)>, Why> {
    // SAFETY: COM est initialisé par l'appelant. La liaison au stockage ne lit que
    // les informations d'enregistrement ; `BindToObject` est réservé à la capture
    // demandée, plus bas. Les chaînes de Windows sont bornées avant d'être lues.
    unsafe {
        let system: ICreateDevEnum = windows::Win32::System::Com::CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER).map_err(|_| UNAVAILABLE)?;
        let mut enumeration = None;
        system.CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut enumeration, 0).map_err(|_| UNAVAILABLE)?;
        // Aucune caméra DirectShow : pas d'énumérateur, et ce n'est pas une erreur.
        let Some(enumeration) = enumeration else {
            return Ok(Vec::new());
        };
        let mut devices = Vec::new();
        for _ in 0..32 {
            let mut entry = [None];
            if enumeration.Next(&mut entry, None) != HRESULT(0) {
                break;
            }
            let Some(moniker) = entry[0].take() else { break };
            let Ok(display) = moniker.GetDisplayName(None, None) else { continue };
            let id = if display.is_null() {
                None
            } else {
                let mut length = 0;
                while length <= 4096 && *display.0.add(length) != 0 {
                    length += 1;
                }
                (length <= 4096).then(|| String::from_utf16_lossy(std::slice::from_raw_parts(display.0, length)))
            };
            CoTaskMemFree(Some(display.0.cast()));
            let Some(id) = id.filter(|id| !id.is_empty() && id.len() <= 4090) else { continue };
            let Ok(bag) = moniker.BindToStorage::<_, _, IPropertyBag>(None, None) else { continue };
            let mut value = VARIANT::default();
            let read = bag.Read(w!("FriendlyName"), &mut value, None);
            let name = if read.is_ok() && value.Anonymous.Anonymous.vt == VT_BSTR {
                let bstr = &value.Anonymous.Anonymous.Anonymous.bstrVal;
                (bstr.len() <= 256).then(|| bstr.to_string())
            } else {
                None
            };
            let _ = VariantClear(&mut value);
            let name = name.filter(|name| !name.is_empty() && name.len() <= 256 && !name.contains('\0')).unwrap_or_else(|| "Caméra Windows".into());
            devices.push((id, name, moniker));
        }
        Ok(devices)
    }
}

/// Caméras de DirectShow : (identifiant, nom). Vide sans caméra, et vide aussi
/// si COM ou DirectShow refusent : ce n'est jamais une erreur pour l'appelant.
/// L'énumération a son propre fil, qui initialise et libère son COM.
pub(super) fn list() -> Vec<(String, String)> {
    let job = || {
        let _com = ComScope::new()?;
        monikers().ok().map(|all| all.into_iter().map(|(id, name, _)| (id, name)).collect::<Vec<_>>())
    };
    std::thread::Builder::new().name("ferrocord-dshow-liste".into()).spawn(move || job().unwrap_or_default()).ok().and_then(|t| t.join().ok()).unwrap_or_default()
}

/// Dimensions (largeur, hauteur, lignes du bas d'abord) d'un format vidéo borné à 1080p.
fn dimensions(media: &AM_MEDIA_TYPE) -> Result<(usize, usize, bool), Why> {
    if media.majortype != MEDIATYPE_Video || media.pbFormat.is_null() || media.cbFormat as usize > 65536 {
        return Err(INVALID);
    }
    // SAFETY: la taille annoncée du bloc de format est vérifiée avant de lire son en-tête ;
    // `read_unaligned` convient aussi aux filtres qui n'alignent pas leurs blocs.
    let bitmap = unsafe {
        if media.formattype == FORMAT_VideoInfo && media.cbFormat as usize >= size_of::<VIDEOINFOHEADER>() {
            media.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned().bmiHeader
        } else if media.formattype == FORMAT_VideoInfo2 && media.cbFormat as usize >= size_of::<VIDEOINFOHEADER2>() {
            media.pbFormat.cast::<VIDEOINFOHEADER2>().read_unaligned().bmiHeader
        } else {
            return Err(INVALID);
        }
    };
    if !(1..=MAX_WIDTH as i32).contains(&bitmap.biWidth) || !(1..=MAX_HEIGHT as u32).contains(&bitmap.biHeight.unsigned_abs()) || bitmap.biSizeImage as usize > MAX_BYTES {
        return Err(INVALID);
    }
    Ok((bitmap.biWidth as usize, bitmap.biHeight.unsigned_abs() as usize, bitmap.biHeight > 0))
}

/// Comme [`dimensions`], et le format est exactement du RGB24 de type `VideoInfo`.
fn rgb_dimensions(media: &AM_MEDIA_TYPE) -> Result<(usize, usize, bool), Why> {
    let dimensions = dimensions(media)?;
    if media.subtype != MEDIASUBTYPE_RGB24 || media.formattype != FORMAT_VideoInfo {
        return Err(INVALID);
    }
    // SAFETY: `dimensions` a vérifié que le bloc contient tout l'en-tête `VIDEOINFOHEADER`.
    let bitmap = unsafe { media.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned().bmiHeader };
    if bitmap.biBitCount != 24 || bitmap.biPlanes != 1 || bitmap.biCompression != 0 {
        return Err(INVALID);
    }
    Ok(dimensions)
}

/// Règle la caméra sur le mode natif (borné à 1080p) le plus proche de `want` :
/// les modes sont essayés du plus proche au moins proche jusqu'à ce que l'un soit accepté.
fn configure(builder: &ICaptureGraphBuilder2, source: &IBaseFilter, want: Quality) -> Result<(), Why> {
    // SAFETY: graphe possédé par ce fil ; seuls des formats bornés peuvent être choisis. Les blocs
    // rendus par `GetStreamCaps` sont repris par `Media::take`, et le bloc de capacités est lu sans alignement.
    unsafe {
        let mut pointer = std::ptr::null_mut();
        builder.FindInterface(Some(&PIN_CATEGORY_CAPTURE), Some(&MEDIATYPE_Video), source, &IAMStreamConfig::IID, &mut pointer).map_err(|_| INVALID)?;
        if pointer.is_null() {
            return Err(INVALID);
        }
        let config = IAMStreamConfig::from_raw(pointer);
        let (mut count, mut size) = (0, 0);
        config.GetNumberOfCapabilities(&mut count, &mut size).map_err(|_| INVALID)?;
        if !(1..=256).contains(&count) || !(1..=4096).contains(&size) {
            return Err(INVALID);
        }
        let mut capabilities = vec![0; size as usize];
        let mut modes: Vec<(CamFormat, Media)> = Vec::new();
        for index in 0..count {
            let mut pointer = std::ptr::null_mut();
            capabilities.fill(0);
            let result = config.GetStreamCaps(index, &mut pointer, capabilities.as_mut_ptr());
            if pointer.is_null() {
                continue;
            }
            let media = Media::take(pointer);
            if result.is_err() {
                continue;
            }
            let Ok((width, height, _)) = dimensions(&media.0) else { continue };
            // `dimensions` a vérifié la taille de l'en-tête : la durée d'image y est lue et écrite en place.
            let interval = if media.0.formattype == FORMAT_VideoInfo { std::ptr::addr_of_mut!((*media.0.pbFormat.cast::<VIDEOINFOHEADER>()).AvgTimePerFrame) } else { std::ptr::addr_of_mut!((*media.0.pbFormat.cast::<VIDEOINFOHEADER2>()).AvgTimePerFrame) };
            if size as usize >= size_of::<VIDEO_STREAM_CONFIG_CAPS>() {
                let caps = capabilities.as_ptr().cast::<VIDEO_STREAM_CONFIG_CAPS>().read_unaligned();
                if caps.MinFrameInterval > 0 && caps.MaxFrameInterval >= caps.MinFrameInterval {
                    let wanted = 10_000_000 / i64::from(want.fps.max(1));
                    interval.write_unaligned(wanted.clamp(caps.MinFrameInterval, caps.MaxFrameInterval));
                }
            }
            let duration = interval.read_unaligned();
            // Cadence inconnue du pilote : comptée à celle qu'on demande.
            let fps = if duration > 0 { 1e7 / duration as f32 } else { want.fps as f32 };
            modes.push((CamFormat { width: width as u32, height: height as u32, fps, subtype: "RGB".into() }, media));
        }
        while !modes.is_empty() {
            let formats: Vec<CamFormat> = modes.iter().map(|(f, _)| f.clone()).collect();
            let Some(best) = closest_format(&formats, want) else { break };
            let (_, media) = modes.swap_remove(best);
            if config.SetFormat(&media.0).is_ok() {
                return Ok(());
            }
        }
        Err(Why::NoMode)
    }
}

/// Le graphe en marche : il s'arrête quand on le lâche, rappel retiré.
struct Graph {
    control: IMediaControl,
    grabber: ISampleGrabber,
    callback: Option<ISampleGrabberCB>,
}

impl Drop for Graph {
    fn drop(&mut self) {
        // SAFETY: `Stop` attend la fin des rappels en cours avant que le fil lâche ses références
        // au graphe ; le rappel possède lui-même tout ce qu'il lui faut pour un appel en vol.
        unsafe {
            let _ = self.control.Stop();
            let _ = self.grabber.SetCallback(std::ptr::null_mut(), 0);
        }
    }
}

/// Ce que le fil de travail sait d'un graphe prêt.
struct Running {
    graph: Graph,
    receive: mpsc::Receiver<Result<Vec<u8>, Why>>,
    width: usize,
    height: usize,
    bottom_up: bool,
}

/// Construit le graphe de la caméra `device` (identifiant de [`list`]) et le lance.
fn build(device: &str, want: Quality, stopped: &AtomicBool) -> Result<Running, Why> {
    let (_, _, moniker) = monikers()?.into_iter().find(|(id, _, _)| id == device).ok_or(Why::Gone)?;
    // SAFETY: seul chemin d'activation, après un geste explicite d'allumage de la caméra. Le graphe,
    // la négociation du format et l'arrêt restent sur ce fil ; l'allocateur négocié est vérifié avant
    // qu'un filtre ne livre quoi que ce soit.
    unsafe {
        let source: IBaseFilter = moniker.BindToObject(None, None).map_err(|_| UNAVAILABLE)?;
        let graph: IGraphBuilder = CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER).map_err(|_| UNAVAILABLE)?;
        let builder: ICaptureGraphBuilder2 = CoCreateInstance(&CLSID_CaptureGraphBuilder2, None, CLSCTX_INPROC_SERVER).map_err(|_| UNAVAILABLE)?;
        builder.SetFiltergraph(&graph).map_err(|_| UNAVAILABLE)?;
        graph.AddFilter(&source, w!("Camera")).map_err(|_| UNAVAILABLE)?;
        configure(&builder, &source, want)?;
        let filter: IBaseFilter = CoCreateInstance(&SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER).map_err(|_| UNAVAILABLE)?;
        let grabber: ISampleGrabber = filter.cast().map_err(|_| UNAVAILABLE)?;
        let mut running = Graph { control: graph.cast().map_err(|_| UNAVAILABLE)?, grabber, callback: None };
        let requested = AM_MEDIA_TYPE { majortype: MEDIATYPE_Video, subtype: MEDIASUBTYPE_RGB24, formattype: FORMAT_VideoInfo, ..Default::default() };
        running.grabber.SetMediaType(&requested).ok().map_err(|_| INVALID)?;
        running.grabber.SetBufferSamples(BOOL(0)).ok().map_err(|_| INVALID)?;
        graph.AddFilter(&filter, w!("Camera frames")).map_err(|_| UNAVAILABLE)?;
        let sink: IBaseFilter = CoCreateInstance(&NULL_RENDERER, None, CLSCTX_INPROC_SERVER).map_err(|_| UNAVAILABLE)?;
        graph.AddFilter(&sink, w!("Camera sink")).map_err(|_| UNAVAILABLE)?;
        builder.RenderStream(Some(&PIN_CATEGORY_CAPTURE), &MEDIATYPE_Video, &source, &filter, &sink).map_err(|_| Why::NoRgb)?;
        let mut media = Media(AM_MEDIA_TYPE::default());
        running.grabber.GetConnectedMediaType(&mut media.0).ok().map_err(|_| INVALID)?;
        let (width, height, bottom_up) = rgb_dimensions(&media.0)?;
        let bytes = (width * 3).next_multiple_of(4) * height;
        // L'allocateur réellement négocié est vérifié avant le premier échantillon.
        let pins = filter.EnumPins().map_err(|_| INVALID)?;
        let mut bounded_allocator = false;
        for _ in 0..16 {
            let mut pin = [None];
            if pins.Next(&mut pin, None) != HRESULT(0) {
                break;
            }
            let Some(pin) = pin[0].take() else { break };
            if let Ok(input) = pin.cast::<IMemInputPin>() {
                let properties = input.GetAllocator().and_then(|allocator| allocator.GetProperties()).map_err(|_| INVALID)?;
                if !(1..=8).contains(&properties.cBuffers) || properties.cbBuffer < bytes as i32 || properties.cbBuffer as usize > MAX_BYTES || !(0..=4096).contains(&properties.cbPrefix) {
                    return Err(INVALID);
                }
                bounded_allocator = true;
            }
        }
        if !bounded_allocator {
            return Err(INVALID);
        }
        let (send, receive) = mpsc::sync_channel(1);
        let callback: ISampleGrabberCB = Callback { send, last: Mutex::new(Gate { pacing: Pacing::new(want.fps), broken: false }), bytes, dimensions: (width, height, bottom_up) }.into();
        running.grabber.SetCallback(callback.as_raw(), 0).ok().map_err(|_| INVALID)?;
        running.callback = Some(callback);
        if !stopped.load(Ordering::Acquire) {
            running.control.Run().map_err(|_| UNAVAILABLE)?;
        }
        Ok(Running { graph: running, receive, width, height, bottom_up })
    }
}

/// Image BGRA serrée, réduite dans la boîte de `want` (jamais agrandie), ou `None` si l'image
/// brute n'a pas la taille annoncée. Les tampons viennent de la réserve de la capture.
fn to_frame(bytes: &[u8], (width, height, bottom_up): (usize, usize, bool), want: Quality, pts_us: u64) -> Option<Frame> {
    if !(1..=MAX_WIDTH).contains(&width) || !(1..=MAX_HEIGHT).contains(&height) {
        return None;
    }
    let (w, h) = (width as u32, height as u32);
    let mut full = spare(4 * width * height);
    if !rgb24_to_bgra(bytes, w, h, bottom_up, &mut full) {
        recycle(Frame { width: w, height: h, pts_us: 0, data: FrameData::Bgra(full) });
        return None;
    }
    let (dw, dh) = fit(w, h, want);
    if (dw, dh) == (w, h) {
        return Some(Frame { width: w, height: h, pts_us, data: FrameData::Bgra(full) });
    }
    let mut small = spare(4 * dw as usize * dh as usize);
    let ok = scale_bgra(&full, w, h, 4 * width, dw, dh, &mut small);
    recycle(Frame { width: w, height: h, pts_us: 0, data: FrameData::Bgra(full) });
    if !ok {
        recycle(Frame { width: dw, height: dh, pts_us: 0, data: FrameData::Bgra(small) });
        return None;
    }
    Some(Frame { width: dw, height: dh, pts_us, data: FrameData::Bgra(small) })
}

/// Fil de travail : COM, graphe, puis les images jusqu'à l'arrêt. `ended` est levé quand
/// la caméra se perd ou envoie une image invalide.
fn work(device: String, want: Quality, stopped: Arc<AtomicBool>, ended: Arc<AtomicBool>, ready: mpsc::Sender<Result<(), CaptureError>>, mut on_frame: Box<dyn FnMut(Frame) + Send>) {
    // Déclaré en premier : COM reste en vie jusqu'après la libération de toutes les interfaces.
    let Some(_com) = ComScope::new() else {
        let _ = ready.send(Err(failure(UNAVAILABLE)));
        return;
    };
    let running = match build(&device, want, &stopped) {
        Ok(r) => r,
        Err(why) => {
            let _ = ready.send(Err(failure(why)));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let Running { graph, receive, width, height, bottom_up } = running;
    let (start, mut last) = (Instant::now(), Instant::now());
    while !stopped.load(Ordering::Acquire) {
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(bytes)) => {
                last = Instant::now();
                if let Some(frame) = to_frame(&bytes, (width, height, bottom_up), want, start.elapsed().as_micros() as u64) {
                    on_frame(frame);
                }
                give_back(bytes);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if last.elapsed() < SILENCE => {}
            Ok(Err(why)) => {
                crate::sharelog::line(format_args!("caméra DirectShow : {why}"));
                ended.store(true, Ordering::Relaxed);
                break;
            }
            _ => {
                crate::sharelog::line(format_args!("caméra DirectShow : {TIMEOUT}"));
                ended.store(true, Ordering::Relaxed);
                break;
            }
        }
    }
    drop(graph);
}

/// Ouvre la caméra DirectShow `device` ; `on_frame` est appelé sur le fil de travail, en BGRA.
pub(super) fn open(device: &str, want: Quality, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<CaptureHandle, CaptureError> {
    let (stopped, ended) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (ready_tx, ready) = mpsc::channel();
    let (device, stop_flag, ended_flag) = (device.to_string(), stopped.clone(), ended.clone());
    let thread = std::thread::Builder::new().name("ferrocord-dshow".into()).spawn(move || work(device, want, stop_flag, ended_flag, ready_tx, on_frame)).map_err(|e| CaptureError::Backend(e.to_string()))?;
    match ready.recv() {
        Ok(Ok(())) => Ok(CaptureHandle::new(
            Box::new(move || {
                stopped.store(true, Ordering::Release);
                let _ = thread.join();
            }),
            ended,
        )),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(failure(UNAVAILABLE))
        }
    }
}

/// Une image de la caméra DirectShow `device`, en BGRA, large d'au plus `max_w` pixels.
pub(super) fn snapshot(device: &str, max_w: u32) -> Result<Frame, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let want = Quality { width: max_w.max(2), height: u32::MAX / 2, fps: 30 };
    let handle = open(
        device,
        want,
        Box::new(move |f| {
            // Les premières images attendent que la caméra règle son exposition.
            if started.elapsed() >= WARM_UP {
                let _ = tx.send(f);
            } else {
                recycle(f);
            }
        }),
    )?;
    let got = rx.recv_timeout(SNAPSHOT_WAIT);
    drop(handle);
    got.map_err(|_| CaptureError::Backend(crate::i18n::table::share::t::ERR_NO_PICTURE.get(crate::i18n::language()).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video_info(width: i32, height: i32, bits: u16) -> (Box<VIDEOINFOHEADER>, AM_MEDIA_TYPE) {
        let mut header = Box::new(VIDEOINFOHEADER::default());
        header.bmiHeader.biWidth = width;
        header.bmiHeader.biHeight = height;
        header.bmiHeader.biPlanes = 1;
        header.bmiHeader.biBitCount = bits;
        let media = AM_MEDIA_TYPE { majortype: MEDIATYPE_Video, subtype: MEDIASUBTYPE_RGB24, formattype: FORMAT_VideoInfo, cbFormat: size_of::<VIDEOINFOHEADER>() as u32, ..Default::default() };
        (header, media)
    }

    #[test]
    fn only_bounded_rgb24_formats_are_accepted() {
        let (mut header, mut media) = video_info(1280, 720, 24);
        // Le bloc est sur le tas : son adresse ne bouge pas quand on le modifie plus bas.
        media.pbFormat = (&raw mut *header).cast();
        assert_eq!(rgb_dimensions(&media), Ok((1280, 720, true)), "hauteur positive : lignes du bas d'abord");
        header.bmiHeader.biHeight = -720;
        assert_eq!(rgb_dimensions(&media), Ok((1280, 720, false)));
        header.bmiHeader.biHeight = 720;
        // Bloc de format tronqué.
        media.cbFormat -= 1;
        assert!(rgb_dimensions(&media).is_err());
        media.cbFormat += 1;
        // Autre sous-type que RGB24.
        media.subtype = MEDIASUBTYPE_RGB32;
        assert!(rgb_dimensions(&media).is_err());
        media.subtype = MEDIASUBTYPE_RGB24;
        // Au-delà de 1080p, ou profondeur de couleur autre que 24 bits.
        for (w, h, bits) in [(1921, 720, 24), (1280, 1081, 24), (0, 720, 24), (1280, 720, 32)] {
            header.bmiHeader.biWidth = w;
            header.bmiHeader.biHeight = h;
            header.bmiHeader.biBitCount = bits;
            assert!(rgb_dimensions(&media).is_err(), "{w}x{h} à {bits} bits");
        }
        // Pas de bloc de format du tout.
        media.pbFormat = std::ptr::null_mut();
        assert!(dimensions(&media).is_err());
    }

    #[test]
    fn frames_are_flipped_then_reduced_to_the_wanted_box() {
        super::super::hold_spares();
        // 4 × 2 RGB24 : lignes de 12 octets (déjà alignées), la ligne du bas en premier.
        let mut bytes = vec![0u8; 24];
        bytes[..12].copy_from_slice(&[10; 12]);
        bytes[12..].copy_from_slice(&[20; 12]);
        let f = to_frame(&bytes, (4, 2, true), Quality::SOURCE, 7).expect("image");
        assert_eq!((f.width, f.height, f.pts_us), (4, 2, 7));
        let FrameData::Bgra(px) = &f.data else { panic!("BGRA attendu") };
        assert_eq!(&px[..4], &[20, 20, 20, 255], "la ligne du haut est celle du fond du tampon");
        assert_eq!(&px[16..20], &[10, 10, 10, 255]);
        // Réduite par deux : une seule colonne de sortie vaut la moyenne.
        let small = to_frame(&bytes, (4, 2, true), Quality { width: 2, height: 2, fps: 30 }, 0).expect("image réduite");
        assert_eq!((small.width, small.height), (2, 2));
        // Tampon de mauvaise taille ou taille hors bornes : refusé.
        assert!(to_frame(&bytes[..23], (4, 2, true), Quality::SOURCE, 0).is_none());
        assert!(to_frame(&bytes, (1921, 2, true), Quality::SOURCE, 0).is_none());
        super::super::drop_spares();
    }

    /// Les échecs qui remontent à l'utilisateur passent par `i18n` : la caméra disparue
    /// devient `NotFound`, les autres un texte traduit (jamais le même dans les deux langues).
    #[test]
    fn failures_reaching_the_user_are_translated() {
        use crate::i18n::table::share::t as st;
        use crate::i18n::Lang;
        assert_eq!(failure(Why::Gone), CaptureError::NotFound);
        for why in [Why::Unavailable, Why::Invalid, Why::NoMode, Why::NoRgb, Why::Changed] {
            let CaptureError::Backend(text) = failure(why) else { panic!("texte traduit attendu pour {why:?}") };
            assert!(!text.is_empty());
        }
        assert_ne!(st::ERR_DSHOW_NO_MODE.get(Lang::Fr), st::ERR_DSHOW_NO_MODE.get(Lang::En));
        assert!(st::ERR_DSHOW_CHANGED.get(Lang::Fr).contains('\u{a0}'), "espace insécable avant les deux-points");
    }

    #[test]
    fn the_pacing_lets_one_frame_through_per_period() {
        let mut p = Pacing::new(30);
        let t0 = Instant::now();
        assert!(p.ready(t0));
        p.commit(t0);
        assert!(!p.ready(t0 + Duration::from_millis(10)));
        assert!(p.ready(t0 + Duration::from_millis(31)));
    }

    /// Énumération sur la machine : sans caméra DirectShow, la liste est vide et rien n'échoue ;
    /// si COM refuse, la liste est vide aussi.
    #[test]
    fn listing_without_a_device_does_not_fail() {
        let all = list();
        assert!(all.iter().all(|(id, name)| !id.is_empty() && !name.is_empty()));
    }
}
