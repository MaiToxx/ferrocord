//! Périphérique Direct3D 11 partagé par les décodeurs de Media Foundation :
//! le décodage H.264 passe sur le bloc vidéo de la carte graphique (DXVA) au
//! lieu du processeur. Windows relit les images décodées lui-même : les
//! échantillons restent lus en NV12 comme avec le décodeur logiciel.
//!
//! Adapté de Serein (`crates/platform/src/video/media_foundation.rs`,
//! `dxgi_manager`), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous
//! MIT : périphérique matériel avec prise en charge vidéo, rendu multifil,
//! enveloppé dans un gestionnaire de périphériques DXGI.
//!
//! Le périphérique est distinct de celui du rendu de l'interface : aucune
//! texture n'est partagée avec lui.

use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample, MFCreateDXGIDeviceManager};
use windows::core::Interface;

/// Gestionnaire gardé pour la vie du processus.
struct Shared(IMFDXGIDeviceManager);

// SAFETY: le gestionnaire de périphériques DXGI de Media Foundation est
// conçu pour être appelé depuis plusieurs fils (accès au périphérique
// verrouillés par `LockDevice`), et le périphérique qu'il tient est protégé
// pour le multifil (`SetMultithreadProtected`).
unsafe impl Send for Shared {}
// SAFETY: voir `Send` ci-dessus.
unsafe impl Sync for Shared {}

/// Vrai si `FERROCORD_DXVA=0` (diagnostic) ou si le réglage « Décodage vidéo
/// par la carte graphique » des réglages avancés est coupé : décodage sur le
/// processeur. Ne touche pas aux décodeurs déjà ouverts : ils gardent leur
/// mode jusqu'à leur réouverture (prochain appel, prochain participant).
fn disabled() -> bool {
    disabled_by(super::hardware_decoding(), std::env::var_os("FERROCORD_DXVA").is_some_and(|v| v == "0"))
}

/// Le processeur décode si le réglage est coupé ou si la variable le force
/// (fonction pure : les essais ne touchent pas au drapeau global).
fn disabled_by(setting_on: bool, forced_off: bool) -> bool {
    !setting_on || forced_off
}

/// Gestionnaire de périphériques DXGI pour les décodeurs et le lecteur de
/// fichiers, ou `None` : pas de carte graphique utilisable, ou matériel coupé
/// par `FERROCORD_DXVA=0` (le décodage se fait alors sur le processeur).
/// Créé une fois par processus (quelques Mio) et gardé ; l'échec est journalisé
/// une fois. Utilisable depuis tout fil.
pub(super) fn manager() -> Option<IMFDXGIDeviceManager> {
    static MANAGER: OnceLock<Option<Shared>> = OnceLock::new();
    if disabled() {
        return None;
    }
    MANAGER
        .get_or_init(|| match create() {
            Ok(m) => Some(Shared(m)),
            Err(e) => {
                crate::sharelog::line(format_args!("décodage vidéo par la carte graphique indisponible ({:#010x}) : décodage sur le processeur", e.code().0));
                None
            }
        })
        .as_ref()
        .map(|s| s.0.clone())
}

fn create() -> windows::core::Result<IMFDXGIDeviceManager> {
    // SAFETY: sorties vers des variables locales vivantes ; objets neufs et possédés.
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        D3D11CreateDevice(
            None::<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
        // Le décodeur et les lecteurs touchent au périphérique depuis leurs propres fils.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let (mut token, mut manager) = (0u32, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
        manager.ResetDevice(&device, token)?;
        Ok(manager)
    }
}

/// Relecture des images décodées par la carte graphique : une texture de
/// relecture par décodeur, gardée d'une image à l'autre. `Lock` d'un tampon
/// DXGI en refait une à chaque image, ce qui coûte plus que le décodage
/// logiciel (mesuré, voir `docs/mesures.md`).
#[derive(Default)]
pub(super) struct Readback {
    staging: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

impl Readback {
    /// Montre à `read` les octets NV12 de l'image de l'échantillon (plan Y
    /// puis plan UV entrelacé, à `pitch` octets par ligne, `rows` lignes de Y) ;
    /// `None` si l'échantillon n'est pas une texture de la carte graphique ou
    /// si la relecture échoue : l'appelant lit alors le tampon comme d'habitude.
    pub(super) fn with_bytes<R>(&mut self, sample: &IMFSample, read: impl FnOnce(&[u8], usize, usize) -> R) -> Option<R> {
        // SAFETY: objets valides ; entre `Map` et `Unmap`, `data` désigne
        // `pitch × lignes × 3/2` octets de la texture de relecture, que seul
        // ce décodeur utilise ; la tranche n'est vue que par `read`.
        unsafe {
            let buffer = sample.GetBufferByIndex(0).ok()?;
            let dxgi: IMFDXGIBuffer = buffer.cast().ok()?;
            let mut raw = std::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
            if raw.is_null() {
                return None;
            }
            let source = ID3D11Texture2D::from_raw(raw);
            let index = dxgi.GetSubresourceIndex().ok()?;
            let mut want = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut want);
            want.Usage = D3D11_USAGE_STAGING;
            want.BindFlags = 0;
            want.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            want.MiscFlags = 0;
            want.ArraySize = 1;
            want.MipLevels = 1;
            let device = source.GetDevice().ok()?;
            let reusable = self.staging.as_ref().is_some_and(|(_, d)| (d.Width, d.Height, d.Format) == (want.Width, want.Height, want.Format));
            if !reusable {
                let mut texture = None;
                device.CreateTexture2D(&want, None, Some(&mut texture)).ok()?;
                self.staging = Some((texture?, want));
            }
            let (staging, _) = self.staging.as_ref()?;
            let context = device.GetImmediateContext().ok()?;
            context.CopySubresourceRegion(staging, 0, 0, 0, 0, &source, index, None);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let (pitch, rows) = (mapped.RowPitch as usize, want.Height as usize);
            let out = (!mapped.pData.is_null()).then(|| read(std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * rows * 3 / 2), pitch, rows));
            context.Unmap(staging, 0);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_cuts_the_graphics_card_and_gives_it_back() {
        assert!(disabled_by(false, false), "réglage coupé : le processeur décode");
        assert!(disabled_by(true, true), "variable FERROCORD_DXVA=0");
        assert!(!disabled_by(true, false), "réglage actif, rien ne force le processeur");
    }

    #[test]
    fn the_manager_is_stable_and_never_panics() {
        // Selon la machine (carte graphique, `FERROCORD_DXVA`) : un gestionnaire ou rien ;
        // jamais de panique, et le même résultat à chaque appel.
        let first = manager().map(|m| m.as_raw() as usize);
        assert_eq!(first, manager().map(|m| m.as_raw() as usize));
    }
}
