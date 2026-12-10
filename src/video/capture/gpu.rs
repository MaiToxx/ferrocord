//! Réduction et conversion BGRA → NV12 par la carte graphique (bloc vidéo de
//! Direct3D 11, `ID3D11VideoProcessor`) pour le partage d'écran.
//!
//! Avant : chaque image capturée était relue en entier (BGRA, 33 Mo en 4K),
//! réduite par le processeur, puis convertie en NV12 par l'encodeur. Ici la
//! carte réduit et convertit dans une texture NV12 à la taille de l'encodeur,
//! et seule celle-ci est relue (5,5 Mo en 1440p) : plus de réduction ni de
//! conversion sur le processeur, et la relecture pèse six fois moins.
//!
//! Même conversion qu'avant : BT.601, plage réduite (16 à 235), RGB complet en
//! entrée. L'image sort en [`FrameData::Nv12`](crate::video::FrameData), que
//! l'encodeur de la carte, l'encodeur logiciel et l'aperçu local acceptent
//! déjà. Le chemin n'est tenté que pour les partages suivis, derrière le
//! réglage « Partage vidéo par la carte graphique » des réglages avancés :
//! toute erreur ramène la capture au chemin par le processeur (voir [`Path`]).
//!
//! L'encodeur ne reçoit pas encore les textures telles quelles (pas de
//! gestionnaire de périphériques partagé avec lui) : l'image NV12 traverse une
//! relecture, puis un échantillon en mémoire.
#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};

/// Textures d'entrée (celles du bassin de la capture) dont la vue est gardée.
/// Le bassin de Windows en compte deux ou trois ; au-delà, la réserve repart de zéro.
const MAX_INPUT_VIEWS: usize = 8;

/// Échecs de suite tolérés avant de rendre la capture au processeur pour de bon.
const GIVE_UP_AFTER: u32 = 3;

fn failure(what: &str, e: windows::core::Error) -> String {
    format!("{what} ({:#010x})", e.code().0)
}

/// Espace de couleurs en bits : `RGB_Range` (bit 1, 0 = complet), `YCbCr_Matrix`
/// (bit 2, 0 = BT.601), `Nominal_Range` (bits 4 et 5, 1 = 16 à 235).
const RGB_FULL: u32 = 0;
const YCBCR_601_STUDIO: u32 = 1 << 4;

/// Réducteur et convertisseur BGRA → NV12 pour une taille d'entrée et de sortie.
/// Refait quand l'une des deux change (changement de palier d'encodage, source redimensionnée).
pub(super) struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    context: ID3D11DeviceContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    src: (u32, u32),
    dst: (u32, u32),
    target: ID3D11Texture2D,
    target_view: ID3D11VideoProcessorOutputView,
    staging: ID3D11Texture2D,
    /// Vues d'entrée par texture du bassin de la capture (`pointeur de la texture`, vue).
    inputs: Vec<(usize, ID3D11VideoProcessorInputView)>,
}

// SAFETY: le convertisseur est créé et servi par le seul fil de capture (le
// premier appel qui en a besoin le crée) ; il ne fait que suivre le gestionnaire
// de la capture dans le déplacement de sa structure au démarrage du fil.
unsafe impl Send for Converter {}

impl Converter {
    /// Prépare la conversion de `src` (texture BGRA de la capture) vers `dst`
    /// (côtés pairs). Erreur : pas de bloc vidéo, ou format refusé par le pilote.
    pub(super) fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, src: (u32, u32), dst: (u32, u32)) -> Result<Self, String> {
        if src.0 == 0 || src.1 == 0 || dst.0 == 0 || dst.1 == 0 || !dst.0.is_multiple_of(2) || !dst.1.is_multiple_of(2) {
            return Err("tailles inutilisables".into());
        }
        // SAFETY: appels COM sur des objets vivants de ce fil ; les sorties sont des
        // variables locales, rendues ou détruites avec la structure.
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast().map_err(|e| failure("pas de bloc vidéo sur ce périphérique", e))?;
            let video_context: ID3D11VideoContext = context.cast().map_err(|e| failure("pas de contexte vidéo", e))?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: src.0,
                InputHeight: src.1,
                OutputFrameRate: rate,
                OutputWidth: dst.0,
                OutputHeight: dst.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content).map_err(|e| failure("énumérateur vidéo", e))?;
            let input = enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM).map_err(|e| failure("format d'entrée", e))?;
            let output = enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12).map_err(|e| failure("format de sortie", e))?;
            if input & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
                return Err("le pilote n'accepte pas le BGRA en entrée".into());
            }
            if output & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
                return Err("le pilote ne produit pas de NV12".into());
            }
            let processor = video_device.CreateVideoProcessor(&enumerator, 0).map_err(|e| failure("processeur vidéo", e))?;

            // Texture de sortie (cible du bloc vidéo) et texture de relecture, toutes deux NV12.
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: dst.0,
                Height: dst.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut target = None;
            device.CreateTexture2D(&desc, None, Some(&mut target)).map_err(|e| failure("texture NV12", e))?;
            let target = target.ok_or("texture NV12 absente")?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            device.CreateTexture2D(&desc, None, Some(&mut staging)).map_err(|e| failure("texture de relecture NV12", e))?;
            let staging = staging.ok_or("texture de relecture absente")?;
            let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } } };
            let mut target_view = None;
            video_device.CreateVideoProcessorOutputView(&target, &enumerator, &view_desc, Some(&mut target_view)).map_err(|e| failure("vue de sortie", e))?;
            let target_view = target_view.ok_or("vue de sortie absente")?;

            // Mêmes valeurs que la conversion du processeur : RGB complet vers BT.601 plage réduite.
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: RGB_FULL });
            video_context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: YCBCR_601_STUDIO });
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // Ni retouche automatique du pilote, ni fond : l'image remplit toute la sortie.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let from = RECT { left: 0, top: 0, right: src.0 as i32, bottom: src.1 as i32 };
            let to = RECT { left: 0, top: 0, right: dst.0 as i32, bottom: dst.1 as i32 };
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&from));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&to));
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&to));
            Ok(Converter { video_device, video_context, context: context.clone(), enumerator, processor, src, dst, target, target_view, staging, inputs: Vec::new() })
        }
    }

    /// Ce convertisseur sert-il ces tailles ?
    pub(super) fn serves(&self, src: (u32, u32), dst: (u32, u32)) -> bool {
        self.src == src && self.dst == dst
    }

    /// Vue d'entrée de `texture`, créée une fois par texture du bassin.
    fn input_view(&mut self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView, String> {
        let key = texture.as_raw() as usize;
        if let Some((_, v)) = self.inputs.iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        if self.inputs.len() >= MAX_INPUT_VIEWS {
            self.inputs.clear();
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut view = None;
        // SAFETY: `texture` est la texture de l'image en cours, du même périphérique que le convertisseur ; la sortie est locale.
        unsafe { self.video_device.CreateVideoProcessorInputView(texture, &self.enumerator, &desc, Some(&mut view)) }.map_err(|e| failure("vue d'entrée", e))?;
        let view = view.ok_or("vue d'entrée absente")?;
        // La vue garde la texture en vie : son adresse ne peut pas être reprise par une autre tant qu'elle est ici.
        self.inputs.push((key, view.clone()));
        Ok(view)
    }

    /// Réduit et convertit `texture` puis relit le NV12 dans `y` (`dst.0 * dst.1`
    /// octets) et `uv` (la moitié), sans marge en fin de ligne.
    pub(super) fn convert(&mut self, texture: &ID3D11Texture2D, y: &mut Vec<u8>, uv: &mut Vec<u8>) -> Result<(), String> {
        let view = self.input_view(texture)?;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(Some(view)), ..Default::default() };
        // SAFETY: tous les objets sont du même périphérique et vivants ; le flux ne sert que pendant l'appel et
        // sa référence à la vue, prêtée par `ManuallyDrop`, est rendue juste après.
        let blt = unsafe { self.video_context.VideoProcessorBlt(&self.processor, &self.target_view, 0, std::slice::from_ref(&stream)) };
        // SAFETY: `pInputSurface` a été rempli ci-dessus et n'est rendu qu'ici.
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        blt.map_err(|e| failure("conversion par la carte", e))?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: les deux textures sont NV12 de même taille, du même périphérique ; la nôtre est une texture
        // de lecture (STAGING, accès processeur). Entre Map et Unmap, `pData` désigne la luminance (`RowPitch`
        // octets par ligne, `dst.1` lignes) puis les chromas (`dst.1 / 2` lignes de même pas) ; rien n'est gardé après Unmap.
        unsafe {
            self.context.CopyResource(&self.staging, &self.target);
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).map_err(|e| failure("lecture de la texture NV12", e))?;
            let (w, h, pitch) = (self.dst.0 as usize, self.dst.1 as usize, map.RowPitch as usize);
            // Garde-fou : un pilote qui alignerait la hauteur de la luminance déplacerait le plan de chroma.
            let depth = map.DepthPitch as usize;
            let got = if map.pData.is_null() || pitch < w || (depth != 0 && depth < pitch * h * 3 / 2) {
                false
            } else {
                // Longueur lisible : luminance entière puis chromas, dernière ligne sans bourrage.
                let len = pitch * h + pitch * (h / 2 - 1) + w;
                copy_planes(std::slice::from_raw_parts(map.pData.cast::<u8>(), len), pitch, w, h, y, uv)
            };
            self.context.Unmap(&self.staging, 0);
            if got {
                Ok(())
            } else {
                Err("texture NV12 illisible".into())
            }
        }
    }
}

/// Copie les plans d'une texture NV12 relue (`pitch` octets par ligne, chromas à
/// la suite de la luminance) dans `y` et `uv` sans marge. Faux si `data` est trop courte.
fn copy_planes(data: &[u8], pitch: usize, w: usize, h: usize, y: &mut Vec<u8>, uv: &mut Vec<u8>) -> bool {
    if w == 0 || h < 2 || pitch < w || data.len() < pitch * h + pitch * (h / 2 - 1) + w {
        return false;
    }
    y.clear();
    uv.clear();
    for row in data[..pitch * h].chunks(pitch).take(h) {
        y.extend_from_slice(&row[..w]);
    }
    for row in data[pitch * h..].chunks(pitch).take(h / 2) {
        uv.extend_from_slice(&row[..w]);
    }
    true
}

/// Le chemin par la carte d'une capture : crée son convertisseur au premier
/// besoin, le refait quand les tailles changent, et rend la capture au
/// processeur après [`GIVE_UP_AFTER`] échecs de suite.
pub(super) struct Path {
    converter: Option<Converter>,
    failures: u32,
    announced: bool,
}

impl Path {
    pub(super) fn new() -> Self {
        Path { converter: None, failures: 0, announced: false }
    }

    /// Image NV12 de `texture` (`src` → `dst`) dans les plans `(y, uv)`. `Err` : cette image passe par le processeur ;
    /// voir [`Path::exhausted`].
    pub(super) fn frame(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, texture: &ID3D11Texture2D, src: (u32, u32), dst: (u32, u32), planes: (&mut Vec<u8>, &mut Vec<u8>)) -> Result<(), String> {
        let result = self.try_frame(device, context, texture, src, dst, planes);
        match &result {
            Ok(()) => {
                self.failures = 0;
                if !self.announced {
                    self.announced = true;
                    crate::sharelog::line(format_args!("capture : réduction et conversion par la carte graphique ({}x{} vers {}x{})", src.0, src.1, dst.0, dst.1));
                }
            }
            Err(_) => {
                // Périphérique perdu, pilote capricieux : tout est refait à la prochaine tentative.
                self.converter = None;
                self.failures += 1;
            }
        }
        result
    }

    fn try_frame(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, texture: &ID3D11Texture2D, src: (u32, u32), dst: (u32, u32), (y, uv): (&mut Vec<u8>, &mut Vec<u8>)) -> Result<(), String> {
        if !self.converter.as_ref().is_some_and(|c| c.serves(src, dst)) {
            self.converter = None;
            self.converter = Some(Converter::new(device, context, src, dst)?);
        }
        match self.converter.as_mut() {
            Some(c) => c.convert(texture, y, uv),
            None => Err("convertisseur absent".into()),
        }
    }

    /// L'échec qui vient d'arriver est-il le premier d'une série (à journaliser) ?
    pub(super) fn first_failure(&self) -> bool {
        self.failures == 1
    }

    /// Trop d'échecs de suite : la capture n'essaie plus la carte.
    pub(super) fn exhausted(&self) -> bool {
        exhausted(self.failures)
    }
}

/// `failures` échecs de suite suffisent-ils pour abandonner le chemin par la carte ?
fn exhausted(failures: u32) -> bool {
    failures >= GIVE_UP_AFTER
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::convert::bgra_to_nv12;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT};

    #[test]
    fn la_carte_est_abandonnee_apres_trois_echecs_de_suite() {
        assert!(!exhausted(0));
        assert!(!exhausted(GIVE_UP_AFTER - 1));
        assert!(exhausted(GIVE_UP_AFTER));
    }

    /// Le vrai `Path::frame` : une taille de sortie impaire est refusée avant tout appel au pilote.
    /// Le premier échec seul est signalé, le troisième épuise la carte, une réussite remet à zéro.
    #[test]
    fn le_repli_suit_les_echecs_reels_de_la_carte() {
        let Some((device, context)) = device() else {
            eprintln!("pas de périphérique D3D11 matériel ici : essai sauté");
            return;
        };
        let (w, h) = (128u32, 72u32);
        let tex = texture(&device, w, h, &pattern(w as usize, h as usize));
        let (mut y, mut uv) = (Vec::new(), Vec::new());
        let mut path = Path::new();
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        assert!(path.first_failure() && !path.exhausted());
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        assert!(!path.first_failure() && !path.exhausted());
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        assert!(path.exhausted(), "trois échecs de suite");

        // Une réussite intercalée remet le compte à zéro.
        let mut path = Path::new();
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        if let Err(e) = path.frame(&device, &context, &tex, (w, h), (64, 36), (&mut y, &mut uv)) {
            eprintln!("pas de bloc vidéo ici ({e}) : fin de l'essai");
            return;
        }
        assert!(path.frame(&device, &context, &tex, (w, h), (63, 36), (&mut y, &mut uv)).is_err());
        assert!(path.first_failure() && !path.exhausted(), "la réussite a remis le compte à zéro");
    }

    #[test]
    fn les_plans_relus_perdent_leur_bourrage() {
        // 4 x 4, lignes de 6 octets (2 de bourrage) : luminance 4 lignes, chromas 2 lignes.
        let mut data = Vec::new();
        for row in 0..4u8 {
            data.extend_from_slice(&[row, row, row, row, 99, 99]);
        }
        for row in 0..2u8 {
            data.extend_from_slice(&[100 + row, 200 + row, 100 + row, 200 + row, 99, 99]);
        }
        // La dernière ligne de chroma peut s'arrêter sans bourrage.
        data.truncate(6 * 4 + 6 + 4);
        let (mut y, mut uv) = (Vec::new(), Vec::new());
        assert!(copy_planes(&data, 6, 4, 4, &mut y, &mut uv));
        assert_eq!(y, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]);
        assert_eq!(uv, [100, 200, 100, 200, 101, 201, 101, 201]);
        assert!(!copy_planes(&data[..data.len() - 1], 6, 4, 4, &mut y, &mut uv), "trop courte");
        assert!(!copy_planes(&data, 3, 4, 4, &mut y, &mut uv), "pas plus court qu'une ligne");
    }

    /// Périphérique matériel avec bloc vidéo, ou rien (machine sans carte, session sans écran).
    fn device() -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut device, mut context) = (None, None);
        // SAFETY: sorties vers des variables locales vivantes.
        unsafe {
            D3D11CreateDevice(None::<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).ok()?;
        }
        device.zip(context)
    }

    /// Mire de barres de couleur et de dégradés, `w` × `h` BGRA.
    fn pattern(w: usize, h: usize) -> Vec<u8> {
        const BARS: [[u8; 3]; 8] = [[255, 255, 255], [255, 255, 0], [0, 255, 255], [0, 255, 0], [255, 0, 255], [255, 0, 0], [0, 0, 255], [0, 0, 0]];
        let mut px = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = if y < h * 2 / 3 { BARS[x * 8 / w] } else { let v = (x * 255 / w) as u8; [v, v, v] };
                px.extend_from_slice(&[b, g, r, 255]);
            }
        }
        px
    }

    fn texture(device: &ID3D11Device, w: u32, h: u32, px: &[u8]) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32 | D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let mut tex = None;
        // SAFETY: `px` tient `w * h * 4` octets le temps de l'appel ; le pilote copie les données.
        unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)) }.unwrap_or_else(|e| panic!("texture d'essai : {e}"));
        tex.unwrap_or_else(|| panic!("texture d'essai absente"))
    }

    /// Mire convertie par la carte et par le processeur, à la même taille : mêmes
    /// valeurs à quelques niveaux près (arrondis du pilote). Passe sans rien tester
    /// là où il n'y a pas de carte ou pas de bloc vidéo (repli : le chemin du processeur).
    #[test]
    fn la_conversion_de_la_carte_suit_celle_du_processeur() {
        let Some((device, context)) = device() else {
            eprintln!("pas de périphérique D3D11 matériel ici : essai sauté");
            return;
        };
        let (w, h) = (128usize, 72usize);
        let px = pattern(w, h);
        let tex = texture(&device, w as u32, h as u32, &px);
        let mut conv = match Converter::new(&device, &context, (w as u32, h as u32), (w as u32, h as u32)) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("pas de bloc vidéo ici ({e}) : essai sauté, le repli prend la suite");
                return;
            }
        };
        let (mut y, mut uv) = (Vec::new(), Vec::new());
        conv.convert(&tex, &mut y, &mut uv).unwrap_or_else(|e| panic!("conversion : {e}"));
        let mut want = vec![0u8; w * h * 3 / 2];
        bgra_to_nv12(w, &px, w, h, &mut want).unwrap_or_else(|_| panic!("conversion du processeur"));
        let (wy, wuv) = want.split_at(w * h);
        assert_eq!((y.len(), uv.len()), (wy.len(), wuv.len()));
        // Une barre franche garde un écart faible partout sauf au bord des barres (moyennes de chroma).
        let worst = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).collect::<Vec<_>>();
        let dy = worst(&y, wy);
        eprintln!("écart max luminance {:?}, chroma {:?}", dy.iter().max(), worst(&uv, wuv).iter().max());
        let far = dy.iter().filter(|d| **d > 4).count();
        assert!(far * 100 < dy.len(), "luminance : {far} points sur {} s'écartent de plus de 4 niveaux", dy.len());
        let duv = worst(&uv, wuv);
        let far = duv.iter().filter(|d| **d > 8).count();
        assert!(far * 20 < duv.len(), "chroma : {far} points sur {} s'écartent de plus de 8 niveaux", duv.len());
        // Plage réduite : ni noir sous 16 ni blanc au-dessus de 235 (le BT.601 de l'encodeur).
        assert!(y.iter().all(|v| (16..=235).contains(v) || v.abs_diff(16) <= 2 || v.abs_diff(235) <= 2), "luminance hors de la plage réduite");
    }

    #[test]
    fn la_reduction_se_fait_sur_la_carte_a_la_taille_demandee() {
        let Some((device, context)) = device() else {
            eprintln!("pas de périphérique D3D11 matériel ici : essai sauté");
            return;
        };
        let (w, h) = (256u32, 144u32);
        let tex = texture(&device, w, h, &pattern(w as usize, h as usize));
        let mut path = Path::new();
        let (mut y, mut uv) = (Vec::new(), Vec::new());
        match path.frame(&device, &context, &tex, (w, h), (64, 36), (&mut y, &mut uv)) {
            Ok(()) => assert_eq!((y.len(), uv.len()), (64 * 36, 64 * 36 / 2)),
            Err(e) => {
                eprintln!("pas de bloc vidéo ici ({e}) : essai sauté");
                assert!(!path.exhausted(), "un seul échec ne coupe pas la carte");
                return;
            }
        }
        // Changement de palier : le convertisseur est refait à la nouvelle taille.
        path.frame(&device, &context, &tex, (w, h), (128, 72), (&mut y, &mut uv)).unwrap_or_else(|e| panic!("second palier : {e}"));
        assert_eq!((y.len(), uv.len()), (128 * 72, 128 * 72 / 2));
        assert!(!path.exhausted());
    }

    /// Traits fins de 2 points tous les 8 (verticaux en haut, horizontaux en bas) sur fond noir : le texte partagé.
    fn fine_lines(w: usize, h: usize) -> Vec<u8> {
        let mut px = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let on = if y < h / 2 { x % 8 < 2 } else { y % 8 < 2 };
                let v = if on { 255 } else { 0 };
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        px
    }

    /// Mire à taille HD réduite par la carte puis par le processeur : mêmes couleurs à l'intérieur des
    /// barres (espace de couleurs et plage corrects), traits fins moyennés comme chez le processeur
    /// (pas de plus proche voisin), luminance dans la plage réduite.
    #[test]
    fn la_reduction_de_la_carte_suit_celle_du_processeur_en_hd() {
        let Some((device, context)) = device() else {
            eprintln!("pas de périphérique D3D11 matériel ici : essai sauté");
            return;
        };
        for ((sw, sh), (dw, dh), max_lines) in [((1920usize, 1080usize), (1280usize, 720usize), 30.0), ((3840, 2160), (1280, 720), 55.0)] {
            let cpu = |px: &[u8]| {
                let mut small = Vec::new();
                assert!(crate::video::capture::pixels::scale_bgra(px, sw as u32, sh as u32, sw * 4, dw as u32, dh as u32, &mut small), "réduction du processeur");
                let mut nv12 = vec![0u8; dw * dh * 3 / 2];
                bgra_to_nv12(dw, &small, dw, dh, &mut nv12).unwrap_or_else(|_| panic!("conversion du processeur"));
                nv12
            };
            let mut path = Path::new();
            let gpu = |px: &[u8], path: &mut Path| -> Option<(Vec<u8>, Vec<u8>)> {
                let tex = texture(&device, sw as u32, sh as u32, px);
                let (mut y, mut uv) = (Vec::new(), Vec::new());
                match path.frame(&device, &context, &tex, (sw as u32, sh as u32), (dw as u32, dh as u32), (&mut y, &mut uv)) {
                    Ok(()) => Some((y, uv)),
                    Err(e) => {
                        eprintln!("pas de bloc vidéo ici ({e}) : essai sauté");
                        None
                    }
                }
            };
            // (a) barres unies : à distance des bords, l'écart reste de quelques niveaux.
            let bars = pattern(sw, sh);
            let Some((y, uv)) = gpu(&bars, &mut path) else { return };
            let want = cpu(&bars);
            let (wy, wuv) = want.split_at(dw * dh);
            assert_eq!((y.len(), uv.len()), (wy.len(), wuv.len()));
            let (mut worst_y, mut worst_c) = (0u8, 0u8);
            let margin = 24;
            for row in (margin..dh * 2 / 3 - margin).step_by(3) {
                for col in 0..dw {
                    let bar_x = col % (dw / 8);
                    if bar_x < margin || bar_x + margin > dw / 8 {
                        continue;
                    }
                    worst_y = worst_y.max(y[row * dw + col].abs_diff(wy[row * dw + col]));
                    let i = (row / 2) * dw + col;
                    worst_c = worst_c.max(uv[i].abs_diff(wuv[i]));
                }
            }
            eprintln!("{sw}x{sh} vers {dw}x{dh} : écart des barres, luminance {worst_y}, chroma {worst_c}");
            assert!(worst_y <= 3, "luminance des barres : écart {worst_y} (espace de couleurs ou plage faux ?)");
            assert!(worst_c <= 3, "chroma des barres : écart {worst_c} (espace de couleurs ou plage faux ?)");
            // (c) plage réduite.
            assert!(y.iter().all(|v| (16..=235).contains(v) || v.abs_diff(16) <= 2 || v.abs_diff(235) <= 2), "luminance hors de la plage réduite");
            // (b) traits fins : l'écart moyen reste borné (relevé : 14 et 37 niveaux ; un plus proche voisin dépasse 80).
            let lines = fine_lines(sw, sh);
            let Some((ly, _)) = gpu(&lines, &mut path) else { return };
            let want = cpu(&lines);
            let mean = ly.iter().zip(&want[..dw * dh]).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>() as f64 / (dw * dh) as f64;
            eprintln!("{sw}x{sh} vers {dw}x{dh} : écart moyen des traits fins {mean:.2}");
            assert!(mean <= max_lines, "traits fins : écart moyen {mean:.2} (filtre trop grossier ?)");
        }
    }
}
