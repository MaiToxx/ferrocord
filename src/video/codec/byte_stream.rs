//! Flux d'octets de Media Foundation (`IMFByteStream`) lu par plages : le
//! lecteur de fichiers de Windows ouvre ainsi une vidéo de plusieurs centaines
//! de Mio sans qu'elle soit tenue en mémoire ni que Media Foundation ne touche
//! au réseau. Chaque lecture passe par un [`Ranged`] (`video::play::ranges`),
//! qui tire des blocs d'1 Mio du serveur par `net::cdn`, avec le client, la
//! vérification d'adresse et les limites des autres téléchargements.
//!
//! Tout le code COM de la lecture par plages est ici (crate `windows` : chaque
//! appel est `unsafe` ; chaque bloc dit ce qui le rend correct). Le flux est en
//! lecture seule et se déplace librement.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{BOOL, GUID, IUnknown, Interface, Ref, implement};

use crate::video::play::ranges::Ranged;

/// Clé de l'attribut qui porte le nombre d'octets lus dans le résultat d'une lecture asynchrone.
const COUNT: GUID = GUID::from_u128(0x6f1c_3a52_9b7d_4e08_a3c4_5d21_f0b8_7e19);

#[implement(IMFByteStream)]
struct Stream {
    file: Ranged,
    /// Position de lecture.
    pos: Mutex<u64>,
    closed: AtomicBool,
}

/// Flux d'octets sur `file`, curseur au début.
pub(super) fn create(file: Ranged) -> windows::core::Result<IMFByteStream> {
    Ok(Stream { file, pos: Mutex::new(0), closed: AtomicBool::new(false) }.into())
}

impl Stream {
    fn position(&self) -> u64 {
        *self.pos.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_position(&self, at: u64) {
        *self.pos.lock().unwrap_or_else(PoisonError::into_inner) = at;
    }

    /// Lit à la position courante dans `pb` (`cb` octets) et avance. Rend le nombre d'octets lus.
    fn read_into(&self, pb: *mut u8, cb: u32) -> windows::core::Result<u32> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(E_FAIL.into());
        }
        if cb == 0 {
            return Ok(0);
        }
        if pb.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Media Foundation garantit que `pb` pointe sur `cb` octets
        // inscriptibles, à nous seuls jusqu'à la fin de la lecture (`Read`, ou
        // `EndRead` pour `BeginRead`) ; la lecture est faite avant de rendre la main.
        let buf = unsafe { std::slice::from_raw_parts_mut(pb, cb as usize) };
        let at = self.position();
        let n = self.file.read_at(at, buf).map_err(|_| windows::core::Error::from(E_FAIL))?;
        self.set_position(at + n as u64);
        Ok(n as u32)
    }
}

impl IMFByteStream_Impl for Stream_Impl {
    fn GetCapabilities(&self) -> windows::core::Result<u32> {
        Ok(MFBYTESTREAM_IS_READABLE | MFBYTESTREAM_IS_SEEKABLE | MFBYTESTREAM_IS_REMOTE)
    }

    fn GetLength(&self) -> windows::core::Result<u64> {
        Ok(self.file.len())
    }

    fn SetLength(&self, _: u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetCurrentPosition(&self) -> windows::core::Result<u64> {
        Ok(self.position())
    }

    fn SetCurrentPosition(&self, position: u64) -> windows::core::Result<()> {
        self.set_position(position.min(self.file.len()));
        Ok(())
    }

    fn IsEndOfStream(&self) -> windows::core::Result<BOOL> {
        Ok((self.position() >= self.file.len()).into())
    }

    fn Read(&self, pb: *mut u8, cb: u32, pcbread: *mut u32) -> windows::core::Result<()> {
        let n = self.read_into(pb, cb)?;
        if !pcbread.is_null() {
            // SAFETY: non nul ; Media Foundation passe l'adresse d'un entier à lui.
            unsafe { *pcbread = n };
        }
        Ok(())
    }

    fn BeginRead(&self, pb: *mut u8, cb: u32, pcallback: Ref<IMFAsyncCallback>, punkstate: Ref<IUnknown>) -> windows::core::Result<()> {
        // La lecture se fait tout de suite (un bloc en cache : une copie ; sinon
        // l'attente du serveur, que le lecteur de fichiers supporte), le rappel
        // est ensuite mis en file par Media Foundation.
        let done = self.read_into(pb, cb);
        // SAFETY: objets neufs ; le résultat garde ses références (rappel, état,
        // attributs) jusqu'à `EndRead`.
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            if let Ok(n) = &done {
                attrs.SetUINT32(&COUNT, *n)?;
            }
            let object: IUnknown = attrs.cast()?;
            let result = MFCreateAsyncResult(&object, pcallback.as_ref(), punkstate.as_ref())?;
            result.SetStatus(match &done {
                Ok(_) => windows::core::HRESULT(0),
                Err(e) => e.code(),
            })?;
            MFInvokeCallback(&result)
        }
    }

    fn EndRead(&self, presult: Ref<IMFAsyncResult>) -> windows::core::Result<u32> {
        let result = presult.ok()?;
        // SAFETY: résultat créé par `BeginRead` : son objet est le jeu d'attributs.
        unsafe {
            result.GetStatus()?;
            let attrs: IMFAttributes = result.GetObject()?.cast()?;
            attrs.GetUINT32(&COUNT)
        }
    }

    fn Write(&self, _: *const u8, _: u32) -> windows::core::Result<u32> {
        Err(E_NOTIMPL.into())
    }

    fn BeginWrite(&self, _: *const u8, _: u32, _: Ref<IMFAsyncCallback>, _: Ref<IUnknown>) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EndWrite(&self, _: Ref<IMFAsyncResult>) -> windows::core::Result<u32> {
        Err(E_NOTIMPL.into())
    }

    fn Seek(&self, origin: MFBYTESTREAM_SEEK_ORIGIN, offset: i64, _: u32) -> windows::core::Result<u64> {
        let base = if origin == msoCurrent { self.position() } else { 0 };
        let len = self.file.len();
        let at = i128::from(base) + i128::from(offset);
        if at < 0 {
            return Err(E_FAIL.into());
        }
        let at = u64::try_from(at).unwrap_or(len).min(len);
        self.set_position(at);
        Ok(at)
    }

    fn Flush(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn Close(&self) -> windows::core::Result<()> {
        self.closed.store(true, Ordering::Relaxed);
        self.file.close();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::play::ranges::{BLOCK, Fetch};
    use std::sync::Arc;

    struct Mem(Arc<Vec<u8>>);

    impl Fetch for Mem {
        fn fetch(&self, start: u64, len: usize) -> Result<Vec<u8>, String> {
            let s = start as usize;
            Ok(self.0.get(s..(s + len).min(self.0.len())).unwrap_or_default().to_vec())
        }
    }

    fn stream(len: usize) -> (IMFByteStream, Arc<Vec<u8>>) {
        let data: Arc<Vec<u8>> = Arc::new((0..len).map(|i| (i % 249) as u8).collect());
        let first = data[..BLOCK.min(len)].to_vec();
        let file = Ranged::new(Mem(data.clone()), len as u64, first);
        (create(file).unwrap_or_else(|e| panic!("{e}")), data)
    }

    #[test]
    fn read_seek_and_end_of_stream() {
        let len = 3 * BLOCK + 17;
        let (s, data) = stream(len);
        // SAFETY: tampons locaux valides pour les tailles passées.
        unsafe {
            assert_eq!(s.GetLength().unwrap(), len as u64);
            assert_eq!(s.GetCapabilities().unwrap() & (MFBYTESTREAM_IS_READABLE | MFBYTESTREAM_IS_SEEKABLE), MFBYTESTREAM_IS_READABLE | MFBYTESTREAM_IS_SEEKABLE);
            let mut buf = vec![0u8; 5000];
            let mut got = 0u32;
            s.Read(&mut buf, &mut got).unwrap();
            assert_eq!((got, &buf[..]), (5000, &data[..5000]));
            assert_eq!(s.GetCurrentPosition().unwrap(), 5000);
            // Recherche au milieu, à cheval sur deux blocs.
            let at = 2 * BLOCK as i64 - 2500;
            assert_eq!(s.Seek(msoBegin, at, 0).unwrap(), at as u64);
            assert_eq!(s.GetCurrentPosition().unwrap(), at as u64);
            s.Read(&mut buf, &mut got).unwrap();
            assert_eq!(&buf[..], &data[at as usize..at as usize + 5000]);
            // Fin : lecture courte, puis plus rien.
            s.SetCurrentPosition(len as u64 - 10).unwrap();
            s.Read(&mut buf, &mut got).unwrap();
            assert_eq!(got, 10);
            assert!(s.IsEndOfStream().unwrap().as_bool());
            s.Read(&mut buf, &mut got).unwrap();
            assert_eq!(got, 0);
            // Écriture refusée.
            assert!(s.SetLength(0).is_err());
        }
    }

    #[test]
    fn closed_stream_refuses_reads() {
        let (s, _) = stream(2 * BLOCK);
        // SAFETY: tampon local valide.
        unsafe {
            s.Close().unwrap();
            let mut buf = [0u8; 10];
            assert!(s.Read(&mut buf, std::ptr::null_mut()).is_err());
        }
    }
}
