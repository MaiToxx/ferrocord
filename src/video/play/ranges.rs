//! Fichier lu par plages : les gros fichiers joints (au-delà de
//! [`super::MAX_BYTES`]) ne sont pas téléchargés en entier. Le lecteur tire
//! des blocs de [`BLOCK`] octets à la demande ; quelques-uns restent en
//! mémoire ([`CACHED`] au plus), plus un bloc lu en avant quand la lecture
//! avance sans saut.
//!
//! Ce module ne sait rien du réseau ni de Windows : il reçoit un [`Fetch`]
//! (les requêtes `Range` passent par `net::cdn`, avec le client et les
//! limites des autres téléchargements). Le flux d'octets de Media Foundation
//! qui s'en sert est dans `video::codec::byte_stream`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// Rappel d'attente du réseau : `true` quand une lecture du lecteur attend un
/// téléchargement, `false` quand plus aucune n'attend.
pub type OnStall = Arc<dyn Fn(bool) + Send + Sync>;

/// Taille d'un bloc tiré du serveur.
pub const BLOCK: usize = 1 << 20;
/// Blocs gardés en mémoire, au plus (la mémoire du fichier reste bornée à `CACHED × BLOCK`).
pub const CACHED: usize = 8;
/// Taille maximale d'un fichier lu par plages.
pub const MAX_RANGED: u64 = 1 << 30;

/// Source d'octets lisible par plages (bloquante : appelée hors du fil d'interface).
pub trait Fetch: Send + Sync + 'static {
    /// Les `len` octets à partir de `start` ; moins seulement si le fichier finit avant.
    fn fetch(&self, start: u64, len: usize) -> Result<Vec<u8>, String>;
}

#[derive(Default)]
struct Cache {
    /// Blocs en mémoire, le plus récemment servi en dernier.
    blocks: Vec<(u64, Arc<Vec<u8>>)>,
    /// Blocs en cours de téléchargement.
    inflight: Vec<u64>,
    /// Dernier bloc servi (pour reconnaître une lecture sans saut).
    last: Option<u64>,
}

struct Inner {
    src: Box<dyn Fetch>,
    len: u64,
    cache: Mutex<Cache>,
    done: Condvar,
    closed: AtomicBool,
    /// Lectures du lecteur (pas la lecture en avant) qui attendent le réseau.
    stalls: AtomicUsize,
    on_stall: Mutex<Option<OnStall>>,
}

/// Une attente du réseau en cours : annoncée à la création, levée à la chute.
struct Stalled<'a>(&'a Inner);

impl<'a> Stalled<'a> {
    fn begin(inner: &'a Inner) -> Self {
        if inner.stalls.fetch_add(1, Ordering::SeqCst) == 0 {
            inner.notify(true);
        }
        Stalled(inner)
    }
}

impl Drop for Stalled<'_> {
    fn drop(&mut self) {
        if self.0.stalls.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.notify(false);
        }
    }
}

/// Fichier de `len` octets lu par blocs.
#[derive(Clone)]
pub struct Ranged(Arc<Inner>);

impl Ranged {
    /// `len` : taille du fichier, connue du serveur ; `first` : son premier
    /// bloc, déjà reçu (il a servi à connaître la taille), mis en cache.
    pub fn new(src: impl Fetch, len: u64, first: Vec<u8>) -> Ranged {
        let mut cache = Cache::default();
        if !first.is_empty() && first.len() <= BLOCK {
            cache.blocks.push((0, Arc::new(first)));
        }
        Ranged(Arc::new(Inner { src: Box::new(src), len, cache: Mutex::new(cache), done: Condvar::new(), closed: AtomicBool::new(false), stalls: AtomicUsize::new(0), on_stall: Mutex::new(None) }))
    }

    pub fn len(&self) -> u64 {
        self.0.len
    }

    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    /// Dit à `f` quand le lecteur se met à attendre le réseau (`true`), et
    /// quand il n'attend plus (`false`) : un bloc absent du cache bloque la
    /// lecture jusqu'à son téléchargement. La lecture en avant n'y compte pas.
    pub fn on_stall(&self, f: impl Fn(bool) + Send + Sync + 'static) {
        *self.0.on_stall.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Arrête la lecture en avant et les lectures à venir.
    pub fn close(&self) {
        self.0.closed.store(true, Ordering::Relaxed);
        self.0.done.notify_all();
    }

    /// Blocs en mémoire (essais).
    #[cfg(test)]
    fn cached(&self) -> usize {
        self.0.cache.lock().unwrap_or_else(PoisonError::into_inner).blocks.len()
    }

    /// Lit à partir de `pos` jusqu'à remplir `buf` ; moins seulement à la fin
    /// du fichier. Rend le nombre d'octets lus (0 : fin du fichier).
    pub fn read_at(&self, pos: u64, buf: &mut [u8]) -> Result<usize, String> {
        let mut done = 0;
        while done < buf.len() {
            let at = pos + done as u64;
            if at >= self.0.len {
                break;
            }
            let idx = at / BLOCK as u64;
            let block = self.0.block(idx, false)?;
            let off = (at - idx * BLOCK as u64) as usize;
            let part = block.get(off..).unwrap_or_default();
            if part.is_empty() {
                // Bloc plus court que prévu : le serveur a servi moins que la taille annoncée.
                return Err("fichier plus court qu'annoncé".into());
            }
            let n = part.len().min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&part[..n]);
            done += n;
            self.0.read_ahead(idx);
        }
        Ok(done)
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self, waiting: bool) {
        let f = self.on_stall.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(f) = f {
            f(waiting);
        }
    }

    /// Le bloc `idx`, en cache ou tiré du serveur (un seul téléchargement par
    /// bloc à la fois). `ahead` : lecture en avant, qui n'est pas une attente du lecteur.
    fn block(&self, idx: u64, ahead: bool) -> Result<Arc<Vec<u8>>, String> {
        let mut stall = None;
        let mut g = self.lock();
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return Err("lecture fermée".into());
            }
            if let Some(i) = g.blocks.iter().position(|(n, _)| *n == idx) {
                let hit = g.blocks.remove(i);
                let data = hit.1.clone();
                g.blocks.push(hit);
                return Ok(data);
            }
            if !ahead && stall.is_none() {
                // Le bloc manque : le lecteur attend (annoncé hors du verrou).
                drop(g);
                stall = Some(Stalled::begin(self));
                g = self.lock();
                continue;
            }
            if g.inflight.contains(&idx) {
                g = self.done.wait(g).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            g.inflight.push(idx);
            drop(g);
            let start = idx * BLOCK as u64;
            let want = (self.len - start).min(BLOCK as u64) as usize;
            let got = self.src.fetch(start, want);
            let mut g = self.lock();
            g.inflight.retain(|n| *n != idx);
            let out = got.map(|data| {
                let data = Arc::new(data);
                g.blocks.push((idx, data.clone()));
                if g.blocks.len() > CACHED {
                    g.blocks.remove(0);
                }
                data
            });
            self.done.notify_all();
            return out;
        }
    }

    /// Lecture sans saut (même bloc qu'avant, ou le suivant) : le bloc d'après est tiré à l'avance.
    fn read_ahead(self: &Arc<Self>, idx: u64) {
        let next = idx + 1;
        {
            let mut g = self.lock();
            let sequential = g.last.is_none_or(|l| l == idx || l + 1 == idx);
            g.last = Some(idx);
            if !sequential || next * BLOCK as u64 >= self.len || g.inflight.contains(&next) || g.blocks.iter().any(|(n, _)| *n == next) {
                return;
            }
        }
        let this = self.clone();
        // Échec du fil : la lecture ira chercher le bloc elle-même.
        let _ = std::thread::Builder::new().name("ferrocord-plages".into()).spawn(move || {
            let _ = this.block(next, true);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Faux serveur : un tampon, et le compte des requêtes.
    struct Fake {
        data: Arc<Vec<u8>>,
        calls: Arc<AtomicUsize>,
        fail: Arc<AtomicBool>,
    }

    impl Fetch for Fake {
        fn fetch(&self, start: u64, len: usize) -> Result<Vec<u8>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err("réseau".into());
            }
            let s = start as usize;
            Ok(self.data.get(s..(s + len).min(self.data.len())).unwrap_or_default().to_vec())
        }
    }

    fn file(len: usize) -> (Ranged, Arc<Vec<u8>>, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let data: Arc<Vec<u8>> = Arc::new((0..len).map(|i| (i % 251) as u8).collect());
        let (calls, fail) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let first = data[..BLOCK.min(len)].to_vec();
        let r = Ranged::new(Fake { data: data.clone(), calls: calls.clone(), fail: fail.clone() }, len as u64, first);
        (r, data, calls, fail)
    }

    #[test]
    fn lecture_sequentielle_et_fin_de_fichier() {
        let len = 5 * BLOCK / 2 + 123;
        let (r, data, _, _) = file(len);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 300_000];
        loop {
            let n = r.read_at(out.len() as u64, &mut buf).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out.len(), len);
        assert_eq!(&out, &*data);
        // Au-delà de la fin : rien.
        assert_eq!(r.read_at(len as u64 + 10, &mut buf).unwrap(), 0);
    }

    #[test]
    fn recherche_au_milieu_sans_tout_tirer() {
        let (r, data, calls, _) = file(40 * BLOCK);
        let mut buf = vec![0u8; 2000];
        // Lecture à cheval sur deux blocs, loin du début.
        let at = 25 * BLOCK as u64 - 1000;
        assert_eq!(r.read_at(at, &mut buf).unwrap(), 2000);
        assert_eq!(&buf[..], &data[at as usize..at as usize + 2000]);
        assert!(calls.load(Ordering::SeqCst) <= 3, "pas de lecture du reste : {}", calls.load(Ordering::SeqCst));
    }

    #[test]
    fn memoire_bornee_a_quelques_blocs() {
        let (r, _, _, _) = file(40 * BLOCK);
        let mut buf = vec![0u8; BLOCK];
        for i in 0..40u64 {
            assert_eq!(r.read_at(i * BLOCK as u64, &mut buf).unwrap(), BLOCK);
            assert!(r.cached() <= CACHED, "{} blocs", r.cached());
        }
    }

    #[test]
    fn lecture_en_avant_d_un_bloc() {
        let (r, _, calls, _) = file(10 * BLOCK);
        let mut buf = vec![0u8; 1000];
        // Le bloc 0 est déjà en cache : sa lecture lance le bloc 1 en avant.
        r.read_at(0, &mut buf).unwrap();
        let t = std::time::Instant::now();
        while calls.load(Ordering::SeqCst) < 1 && t.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1, "le bloc suivant est tiré à l'avance");
        // Un saut ne déclenche pas de lecture en avant.
        let before = calls.load(Ordering::SeqCst);
        r.read_at(7 * BLOCK as u64, &mut buf).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn erreur_du_serveur_rendue_puis_reprise() {
        let (r, data, _, fail) = file(4 * BLOCK);
        let mut buf = vec![0u8; 100];
        fail.store(true, Ordering::SeqCst);
        assert!(r.read_at(2 * BLOCK as u64, &mut buf).is_err());
        fail.store(false, Ordering::SeqCst);
        assert_eq!(r.read_at(2 * BLOCK as u64, &mut buf).unwrap(), 100);
        assert_eq!(&buf[..], &data[2 * BLOCK..2 * BLOCK + 100]);
    }

    #[test]
    fn fermee_elle_ne_lit_plus() {
        let (r, _, _, _) = file(4 * BLOCK);
        r.close();
        assert!(r.read_at(3 * BLOCK as u64, &mut [0u8; 10]).is_err());
    }
}
