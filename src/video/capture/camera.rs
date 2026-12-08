//! Caméras par `Windows.Media.Capture` (WinRT) : un `MediaCapture` en mémoire
//! processeur, un `MediaFrameReader` qui convertit en NV12 (partage) ou BGRA
//! (vignettes). Les pixels sont lus droit dans le tampon verrouillé de la
//! `SoftwareBitmap` (`IMemoryBufferByteAccess`, un seul `unsafe`), et recopiés
//! une fois dans des tampons recyclés : pas de `CopyToBuffer`, pas de
//! `DataReader`, pas de détour par l'I420.
//!
//! `MediaCapture` ne passe pas d'un fil à l'autre : chaque caméra ouverte a
//! son fil « ferrocord-camera », qui la ferme quand on lâche la capture.

use super::pixels::{nv12_split, scale_bgra, Plane};
use super::{closest_format, fit, recycle, source_id, spare, CamFormat, CaptureError, CaptureHandle, Quality, Source, SourceKind, E_ACCESSDENIED};
use crate::video::{Frame, FrameData};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{IInspectable, Interface, Ref, HSTRING};
use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Capture::Frames::{MediaFrameArrivedEventArgs, MediaFrameReader, MediaFrameReaderAcquisitionMode, MediaFrameReaderStartStatus, MediaFrameSource, MediaFrameSourceKind};
use windows::Media::Capture::{MediaCapture, MediaCaptureDeviceExclusiveControlStatusChangedEventArgs, MediaCaptureFailedEventHandler, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, MediaCaptureSharingMode, MediaStreamType, StreamingCaptureMode};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;

/// Une vignette attend que la caméra ait réglé son exposition.
const WARM_UP: Duration = Duration::from_millis(400);
const SNAPSHOT_WAIT: Duration = Duration::from_secs(4);

fn backend(e: windows::core::Error) -> CaptureError {
    if e.code().0 == E_ACCESSDENIED { CaptureError::CameraDenied } else { CaptureError::Backend(e.message()) }
}

pub(super) fn list() -> Vec<Source> {
    let Ok(all) = DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::VideoCapture).and_then(|op| op.join()) else { return Vec::new() };
    all.into_iter()
        .filter(|d| d.IsEnabled().unwrap_or(true))
        .filter_map(|d| Some(Source { id: source_id(SourceKind::Camera, &d.Id().ok()?.to_string_lossy()), name: d.Name().ok()?.to_string_lossy(), kind: SourceKind::Camera }))
        .collect()
}

enum Sink {
    Stream(Box<dyn FnMut(Frame) + Send>),
    Once(mpsc::Sender<Frame>),
}

#[derive(Clone, Copy)]
enum Out {
    Nv12,
    Bgra { max_w: u32 },
}

/// Ce que fait le rappel de chaque image (sur un fil de Windows).
struct Frames {
    sink: Option<Sink>,
    out: Out,
    start: Option<Instant>,
}

impl Frames {
    fn on_bitmap(&mut self, bmp: &SoftwareBitmap) -> windows::core::Result<()> {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        if matches!(self.sink, Some(Sink::Once(_))) && now.duration_since(start) < WARM_UP {
            return Ok(());
        }
        let (w, h) = (bmp.PixelWidth()?.max(0) as u32, bmp.PixelHeight()?.max(0) as u32);
        let format = bmp.BitmapPixelFormat()?;
        let pts_us = now.duration_since(start).as_micros() as u64;
        let out = self.out;
        let lock = bmp.LockBuffer(BitmapBufferAccessMode::Read)?;
        // Les pixels sont lus droit dans le tampon verrouillé ; il est refermé quoi qu'il arrive.
        let built = (|| -> windows::core::Result<Option<Frame>> {
            // Disposition des plans (début, pas) dans ce tampon.
            let mut planes = [Plane { offset: 0, stride: 0 }; 3];
            let count = lock.GetPlaneCount()?.clamp(0, 3) as usize;
            for (i, plane) in planes.iter_mut().enumerate().take(count) {
                let p = lock.GetPlaneDescription(i as i32)?;
                *plane = Plane { offset: p.StartIndex.max(0) as usize, stride: p.Stride.max(0) as usize };
            }
            let access: IMemoryBufferByteAccess = lock.CreateReference()?.cast()?;
            let (mut data, mut capacity) = (std::ptr::null_mut::<u8>(), 0u32);
            // SAFETY: tampon verrouillé en lecture ; `GetBuffer` rend `capacity`
            // octets valides jusqu'à `lock.Close()`, qui n'a lieu qu'après la fin
            // de `bytes` (l'image construite en recopie ce qu'il lui faut).
            let bytes = unsafe {
                access.GetBuffer(&mut data, &mut capacity)?;
                if data.is_null() { &[][..] } else { std::slice::from_raw_parts(data, capacity as usize) }
            };
            Ok(match (out, format, &planes[..count]) {
                (Out::Nv12, BitmapPixelFormat::Nv12, [y, uv, ..]) => {
                    let (cw, ch) = ((w as usize).div_ceil(2), (h as usize).div_ceil(2));
                    let (mut yb, mut uvb) = (spare(w as usize * h as usize), spare(2 * cw * ch));
                    if nv12_split(bytes, w, h, *y, *uv, &mut yb, &mut uvb) {
                        Some(Frame { width: w, height: h, pts_us, data: FrameData::Nv12 { y: yb, uv: uvb } })
                    } else {
                        // Tampon trop court : les plans reviennent à la réserve.
                        recycle(Frame { width: w, height: h, pts_us, data: FrameData::Nv12 { y: yb, uv: uvb } });
                        None
                    }
                }
                (Out::Bgra { max_w }, BitmapPixelFormat::Bgra8, [p, ..]) => {
                    let (dw, dh) = fit(w, h, Quality { width: max_w.max(2), height: u32::MAX / 2, fps: 30 });
                    let mut px = Vec::with_capacity(4 * dw as usize * dh as usize);
                    scale_bgra(&bytes[p.offset.min(bytes.len())..], w, h, p.stride, dw, dh, &mut px).then_some(Frame { width: dw, height: dh, pts_us, data: FrameData::Bgra(px) })
                }
                _ => None,
            })
        })();
        let _ = lock.Close();
        let image = built?;
        let Some(image) = image else { return Ok(()) };
        match &mut self.sink {
            Some(Sink::Stream(on_frame)) => on_frame(image),
            Some(Sink::Once(tx)) => {
                let _ = tx.send(image);
                self.sink = None;
            }
            None => {}
        }
        Ok(())
    }
}

/// Caméra ouverte : à fermer sur le fil qui l'a ouverte.
struct Session {
    capture: MediaCapture,
    reader: MediaFrameReader,
    token: i64,
}

impl Session {
    fn close(self) {
        let _ = self.reader.RemoveFrameArrived(self.token);
        let _ = self.reader.StopAsync().and_then(|op| op.join());
        let _ = self.reader.Close();
        let _ = self.capture.Close();
    }
}

fn init(device: &str, exclusive: bool) -> Result<MediaCapture, CaptureError> {
    let settings = MediaCaptureInitializationSettings::new().map_err(backend)?;
    settings.SetVideoDeviceId(&HSTRING::from(device)).map_err(backend)?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video).map_err(backend)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu).map_err(backend)?;
    settings.SetSharingMode(if exclusive { MediaCaptureSharingMode::ExclusiveControl } else { MediaCaptureSharingMode::SharedReadOnly }).map_err(backend)?;
    let capture = MediaCapture::new().map_err(backend)?;
    capture.InitializeWithSettingsAsync(&settings).and_then(|op| op.join()).map_err(backend)?;
    Ok(capture)
}

/// Format courant de la source, pour le journal : `{l}x{h} à {i} images/s ({sous-type})`.
fn current_format(source: &MediaFrameSource) -> String {
    let read = || -> windows::core::Result<String> {
        let format = source.CurrentFormat()?;
        let video = format.VideoFormat()?;
        let rate = format.FrameRate()?;
        let fps = rate.Numerator()?.checked_div(rate.Denominator()?).unwrap_or(0);
        Ok(format!("{}x{} à {fps} images/s ({})", video.Width()?, video.Height()?, format.Subtype()?))
    };
    read().unwrap_or_else(|_| "format inconnu".into())
}

/// Source couleur de la caméra, celle d'enregistrement de préférence.
fn color_source(capture: &MediaCapture) -> Result<MediaFrameSource, CaptureError> {
    let mut best: Option<(bool, MediaFrameSource)> = None;
    for pair in capture.FrameSources().and_then(|m| m.First()).map_err(backend)? {
        let Ok(source) = pair.Value() else { continue };
        let Ok(info) = source.Info() else { continue };
        if info.SourceKind().ok() != Some(MediaFrameSourceKind::Color) {
            continue;
        }
        let record = info.MediaStreamType().ok() == Some(MediaStreamType::VideoRecord);
        if best.as_ref().is_none_or(|(r, _)| record && !r) {
            best = Some((record, source));
        }
    }
    best.map(|(_, s)| s).ok_or(CaptureError::NotFound)
}

/// Règle la caméra sur le format le plus proche de `want` (sans effet si
/// elle est partagée avec une autre application).
fn set_format(source: &MediaFrameSource, want: Quality) {
    let Ok(formats) = source.SupportedFormats() else { return };
    let all: Vec<_> = formats.into_iter().collect();
    let described: Vec<CamFormat> = all
        .iter()
        .map(|f| {
            let video = f.VideoFormat().ok();
            let rate = f.FrameRate().ok();
            let fps = rate.and_then(|r| Some(r.Numerator().ok()? as f32 / r.Denominator().ok()?.max(1) as f32)).unwrap_or(0.0);
            CamFormat {
                width: video.as_ref().and_then(|v| v.Width().ok()).unwrap_or(0),
                height: video.as_ref().and_then(|v| v.Height().ok()).unwrap_or(0),
                fps,
                subtype: f.Subtype().map(|s| s.to_string_lossy()).unwrap_or_default(),
            }
        })
        .collect();
    if let Some(f) = closest_format(&described, want).and_then(|i| all.get(i)) {
        let _ = source.SetFormatAsync(f).and_then(|op| op.join());
    }
}

fn start(device: &str, want: Option<Quality>, frames: Frames, ended: Arc<AtomicBool>) -> Result<Session, CaptureError> {
    // Partage : contrôle exclusif pour choisir le format ; caméra déjà prise
    // par une autre application : en lecture partagée, à son format.
    let (capture, exclusive) = match want {
        Some(_) => match init(device, true) {
            Ok(c) => (c, true),
            Err(CaptureError::CameraDenied) => return Err(CaptureError::CameraDenied),
            Err(_) => (init(device, false)?, false),
        },
        None => (init(device, false)?, false),
    };
    let source = color_source(&capture)?;
    if let (Some(want), true) = (want, exclusive) {
        set_format(&source, want);
    }
    if want.is_some() {
        let mode = if exclusive { "ouverte en contrôle exclusif" } else { "ouverte en lecture partagée (ouverture exclusive refusée)" };
        crate::sharelog::line(format_args!("caméra : {mode}, {}", current_format(&source)));
    }
    let subtype = match frames.out {
        Out::Nv12 => MediaEncodingSubtypes::Nv12(),
        Out::Bgra { .. } => MediaEncodingSubtypes::Bgra8(),
    }
    .map_err(backend)?;
    let reader = capture.CreateFrameReaderWithSubtypeAsync(&source, &subtype).and_then(|op| op.join()).map_err(backend)?;
    reader.SetAcquisitionMode(MediaFrameReaderAcquisitionMode::Realtime).map_err(backend)?;
    let frames = Arc::new(Mutex::new(frames));
    let token = reader
        .FrameArrived(&TypedEventHandler::new(move |r: Ref<MediaFrameReader>, _: Ref<MediaFrameArrivedEventArgs>| {
            let Ok(reference) = r.ok()?.TryAcquireLatestFrame() else { return Ok(()) };
            let bitmap = reference.VideoMediaFrame().and_then(|v| v.SoftwareBitmap());
            if let (Ok(bmp), Ok(mut f)) = (&bitmap, frames.try_lock()) {
                let _ = f.on_bitmap(bmp);
            }
            // Rendre l'image tout de suite : en temps réel, le lecteur n'en garde que quelques-unes.
            if let Ok(b) = bitmap {
                let _ = b.Close();
            }
            let _ = reference.Close();
            Ok(())
        }))
        .map_err(backend)?;
    let _ = capture.Failed(&MediaCaptureFailedEventHandler::new(move |_, _| {
        ended.store(true, Ordering::Relaxed);
        Ok(())
    }));
    // Journal seul, sans effet : ce que dit Windows du flux et du contrôle exclusif.
    if want.is_some() {
        let _ = capture.CameraStreamStateChanged(&TypedEventHandler::<MediaCapture, IInspectable>::new(|c: Ref<MediaCapture>, _: Ref<IInspectable>| {
            let state = c.ok().ok().and_then(|c| c.CameraStreamState().ok()).map_or(-1, |s| s.0);
            crate::sharelog::line(format_args!("caméra : état du flux {state} (0 arrêté, 1 en cours, 2 images retenues pour la confidentialité, 3 flux perdu)"));
            Ok(())
        }));
        if !exclusive {
            let _ = capture.CaptureDeviceExclusiveControlStatusChanged(&TypedEventHandler::<MediaCapture, MediaCaptureDeviceExclusiveControlStatusChangedEventArgs>::new(|_, args: Ref<MediaCaptureDeviceExclusiveControlStatusChangedEventArgs>| {
                match args.ok().ok().and_then(|a| a.Status().ok()).map(|s| s.0) {
                    Some(0) => crate::sharelog::line(format_args!("caméra : contrôle exclusif disponible")),
                    Some(1) => crate::sharelog::line(format_args!("caméra : contrôle exclusif pris par une autre application")),
                    _ => {}
                }
                Ok(())
            }));
        }
    }
    let session = Session { capture, reader, token };
    match session.reader.StartAsync().and_then(|op| op.join()) {
        Ok(MediaFrameReaderStartStatus::Success) => Ok(session),
        Ok(status) => {
            session.close();
            Err(CaptureError::Backend(format!("caméra indisponible ({})", status.0)))
        }
        Err(e) => {
            session.close();
            Err(backend(e))
        }
    }
}

pub(super) fn open(device: &str, want: Quality, on_frame: Box<dyn FnMut(Frame) + Send>) -> Result<CaptureHandle, CaptureError> {
    let device = device.to_string();
    let ended = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let ended_cam = ended.clone();
    let thread = std::thread::Builder::new()
        .name("ferrocord-camera".into())
        .spawn(move || {
            let frames = Frames { sink: Some(Sink::Stream(on_frame)), out: Out::Nv12, start: None };
            match start(&device, Some(want), frames, ended_cam) {
                Ok(session) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv();
                    session.close();
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        })
        .map_err(|e| CaptureError::Backend(e.to_string()))?;
    match ready.recv() {
        Ok(Ok(())) => Ok(CaptureHandle::new(
            Box::new(move || {
                let _ = stop_tx.send(());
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
            Err(CaptureError::Backend("camera thread stopped".into()))
        }
    }
}

pub(super) fn snapshot(device: &str, max_w: u32) -> Result<Frame, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let frames = Frames { sink: Some(Sink::Once(tx)), out: Out::Bgra { max_w }, start: None };
    let session = start(device, None, frames, Arc::default())?;
    let got = rx.recv_timeout(SNAPSHOT_WAIT);
    session.close();
    got.map_err(|_| CaptureError::Backend("aucune image".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Image NV12 de synthèse (chaque octet différent) et ses plans serrés attendus.
    fn synthetic(w: i32, h: i32) -> (SoftwareBitmap, Vec<u8>, Vec<u8>) {
        let bmp = SoftwareBitmap::Create(BitmapPixelFormat::Nv12, w, h).unwrap_or_else(|e| panic!("bitmap : {e}"));
        let lock = bmp.LockBuffer(BitmapBufferAccessMode::Write).unwrap_or_else(|e| panic!("verrou : {e}"));
        let planes: Vec<(usize, usize)> = (0..lock.GetPlaneCount().unwrap_or(0))
            .map(|i| {
                let p = lock.GetPlaneDescription(i).unwrap_or_else(|e| panic!("plan : {e}"));
                (p.StartIndex as usize, p.Stride as usize)
            })
            .collect();
        let access: IMemoryBufferByteAccess = lock.CreateReference().and_then(|r| r.cast()).unwrap_or_else(|e| panic!("accès : {e}"));
        let (mut data, mut capacity) = (std::ptr::null_mut::<u8>(), 0u32);
        // SAFETY: tampon verrouillé en écriture, valide jusqu'à `Close` plus bas.
        let buf = unsafe {
            access.GetBuffer(&mut data, &mut capacity).unwrap_or_else(|e| panic!("tampon : {e}"));
            std::slice::from_raw_parts_mut(data, capacity as usize)
        };
        let (wu, hu) = (w as usize, h as usize);
        let (mut y, mut uv) = (Vec::new(), Vec::new());
        for r in 0..hu {
            for c in 0..wu {
                let v = ((r * 31 + c * 7) % 251) as u8;
                buf[planes[0].0 + r * planes[0].1 + c] = v;
                y.push(v);
            }
        }
        for r in 0..hu / 2 {
            for c in 0..wu {
                let v = ((r * 17 + c * 5 + 3) % 241) as u8;
                buf[planes[1].0 + r * planes[1].1 + c] = v;
                uv.push(v);
            }
        }
        let _ = lock.Close();
        (bmp, y, uv)
    }

    #[test]
    fn a_nv12_bitmap_gives_its_planes_as_they_are() {
        super::super::hold_spares();
        let (tx, rx) = mpsc::channel();
        let mut frames = Frames { sink: Some(Sink::Stream(Box::new(move |f| drop(tx.send(f))))), out: Out::Nv12, start: None };
        for (w, h) in [(64, 36), (48, 20)] {
            let (bmp, y, uv) = synthetic(w, h);
            frames.on_bitmap(&bmp).unwrap_or_else(|e| panic!("image : {e}"));
            let f = rx.try_recv().unwrap_or_else(|e| panic!("aucune image : {e}"));
            assert_eq!((f.width, f.height), (w as u32, h as u32));
            assert!(f.is_consistent());
            match &f.data {
                FrameData::Nv12 { y: gy, uv: guv } => assert_eq!((gy, guv), (&y, &uv), "plans identiques, sans bourrage"),
                _ => panic!("NV12 attendu"),
            }
            // Les plans repartent à la réserve, d'où viendront ceux de l'image suivante.
            recycle(f);
        }
        super::super::drop_spares();
    }
}
