//! Pipeline d'images : demandes de l'interface, téléchargement (par
//! `net::cdn`), cache disque, décodage hors du fil d'interface, textures.
//!
//! L'interface n'appelle que [`Images::get`], qui ne bloque jamais : il
//! renvoie la texture si elle est prête, sinon lance (une fois) son
//! chargement et renvoie `EnAttente`. Quand des images arrivent,
//! l'interface est réveillée une seule fois ; rien n'est redessiné en
//! boucle pendant un chargement. Au plus [`MemoryConfig::uploads_per_frame`]
//! textures sont envoyées au processeur graphique par image ; le reste
//! attend l'image suivante (un redessin est alors demandé).
//!
//! Politique d'éviction des textures (mémoire) : quand les octets des
//! textures dépassent `MemoryConfig::max_bytes`, les textures affichées le
//! moins récemment sont libérées jusqu'à redescendre à 90 % du plafond (un
//! seul tri par dépassement) ; jamais celles de l'image en cours ni, au début
//! d'une image, celles de la précédente : ce qui est à l'écran reste, même
//! au-dessus du plafond (un profil dont la bannière et l'avatar sont de
//! longues animations le dépasse à lui seul), sinon l'écran se viderait et
//! se rechargerait sans fin. Une texture non affichée
//! depuis `MemoryConfig::idle` est libérée même sous le plafond ; ce
//! parcours-là n'a lieu qu'une fois par quart de `idle` (au plus toutes les
//! 10 s), pas à chaque image. Rien ne tourne entre deux images : une fenêtre
//! au repos ne libère rien, mais ne consomme rien non plus. Une fenêtre
//! masquée n'en dessinant plus, l'interface appelle [`Images::release_all`]
//! quand elle l'est depuis 30 s (`ui::desk`).
//!
//! Une image en échec réseau est redemandée au premier dessin qui suit la fin
//! de son délai : aucun réveil n'est programmé pour cela.
//!
//! Lots suivants (pièces jointes, emojis, GIF) : ajouter une variante à
//! `ImageRef`, son adresse dans `net::cdn`, et demander avec un autre
//! [`Fit`] ; l'ordonnanceur, les caches et les limites sont communs.

pub mod anim;
pub mod decode;
pub mod disk;
mod lottie;
mod mp4;
pub mod palette;
pub mod thumbhash;
mod webm;
mod worker;

pub use decode::Fit;
pub use disk::DiskConfig;
pub use worker::{Failure, WorkerConfig, WorkerStats};

use crate::net::cdn::{self, Cdn, FetchError};
use crate::state::model::ImageRef;
use eframe::egui::{self, TextureHandle, TextureId, TextureOptions};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::mpsc as tmpsc};
use worker::{FromWorker, Job, Probe, Reply, Shared, Ticket, ToWorker};

/// Octets compressés gardés en mémoire pour [`Images::fetch_cached`], au plus
/// (deux effets de profil de 8 Mio).
const RAW_KEEP_BYTES: usize = 16 << 20;
/// Octets de textures montrées le plus récemment gardés par `evict` quand
/// l'écran seul dépasse le plafond.
const EVICT_RESERVE: usize = 4 << 20;
/// Durée de garde de ces octets : le temps de refermer et rouvrir une carte.
const RAW_KEEP_FOR: Duration = Duration::from_secs(300);

/// Fichiers téléchargés récemment ([`Images::fetch_cached`]), les plus
/// anciens d'abord.
#[derive(Default)]
struct RawCache {
    files: VecDeque<(String, Arc<[u8]>, Instant)>,
    bytes: usize,
}

impl RawCache {
    /// Oublie ce qui a plus de [`RAW_KEEP_FOR`].
    fn expire(&mut self, now: Instant) {
        while let Some((_, f, at)) = self.files.front() {
            if now.duration_since(*at) < RAW_KEEP_FOR {
                break;
            }
            self.bytes -= f.len().min(self.bytes);
            self.files.pop_front();
        }
    }

    fn get(&mut self, url: &str, now: Instant) -> Option<Arc<[u8]>> {
        self.expire(now);
        self.files.iter().find(|(u, ..)| u == url).map(|(_, f, _)| f.clone())
    }

    fn put(&mut self, url: String, file: Arc<[u8]>, now: Instant) {
        self.expire(now);
        if file.len() > RAW_KEEP_BYTES || self.files.iter().any(|(u, ..)| *u == url) {
            return;
        }
        self.bytes += file.len();
        self.files.push_back((url, file, now));
        while self.bytes > RAW_KEEP_BYTES
            && let Some((_, f, _)) = self.files.pop_front()
        {
            self.bytes -= f.len().min(self.bytes);
        }
    }
}

/// Forme qui dessine la texture `tex` dans `rect`, coins arrondis de `radius`.
pub fn textured(rect: egui::Rect, radius: egui::CornerRadius, tex: TextureId) -> egui::Shape {
    textured_part(rect, radius, tex, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)))
}

/// Comme [`textured`], pour la partie `uv` de la texture (0 à 1 sur chaque axe).
pub fn textured_part(rect: egui::Rect, radius: egui::CornerRadius, tex: TextureId, uv: egui::Rect) -> egui::Shape {
    // Blanc = la texture telle quelle, sans teinte.
    egui::Shape::Rect(egui::epaint::RectShape::filled(rect, radius, egui::Color32::WHITE).with_texture(tex, uv))
}

/// Une image à une taille donnée : clé des caches et des demandes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub image: ImageRef,
    pub fit: Fit,
    /// Toutes les images d'une animation (sinon : la première seule).
    pub anim: bool,
}

pub type FetchFuture = Pin<Box<dyn Future<Output = Result<Vec<u8>, FetchError>> + Send>>;

/// D'où viennent les octets des images : le CDN de Discord, ou une source
/// locale (aperçu hors ligne, tests).
pub trait Source: Send + Sync + 'static {
    /// Adresse de `image` à la taille CDN `size` (puissance de deux).
    fn url(&self, image: &ImageRef, size: u32) -> String;
    /// Adresse d'une image de pièce jointe ou d'embed (`url` : reçue avec le
    /// message) redimensionnée à `width` × `height` pixels.
    fn media_url(&self, url: &str, width: u32, height: u32) -> String {
        cdn::media_url(url, width, height)
    }
    /// Comme [`Source::media_url`], pour une image fixe : copie sans perte
    /// de qualité ([`cdn::still_url`]). Une source locale garde `media_url`.
    fn still_url(&self, url: &str, width: u32, height: u32) -> String {
        self.media_url(url, width, height)
    }
    fn fetch(&self, url: String) -> FetchFuture;
    /// Télécharge un son de l'application (lot L115) : adresse vérifiée par
    /// la règle des sons, réponse de plus de `max` octets refusée. Par défaut,
    /// la borne est vérifiée après coup ; le CDN la fait respecter pendant la lecture.
    fn fetch_sound(&self, url: String, max: usize) -> FetchFuture {
        let job = self.fetch(url);
        Box::pin(async move {
            let body = job.await?;
            if body.len() > max { Err(FetchError::Refused("réponse trop grosse".into())) } else { Ok(body) }
        })
    }
    /// Adresse de la version animée de `image` (GIF, WebP animé, WebM d'une
    /// plaque), s'il en existe une ; `None` : l'image est fixe.
    fn anim_url(&self, _image: &ImageRef, _size: u32) -> Option<String> {
        None
    }
    /// Télécharge un fichier joint morceau par morceau vers `write` (jamais plus d'un morceau en
    /// mémoire), refusé au-delà de `max` octets. Seul le CDN le fait ; une source locale refuse.
    fn fetch_to(&self, _url: String, _max: u64, _cancel: Arc<AtomicBool>, _write: FileSink) -> FetchToFuture {
        Box::pin(async { Err(FetchError::Refused("téléchargement de fichier indisponible".into())) })
    }
}

/// Où [`Source::fetch_to`] écrit chaque morceau reçu.
pub type FileSink = Box<dyn FnMut(&[u8]) -> std::io::Result<()> + Send>;
pub type FetchToFuture = Pin<Box<dyn Future<Output = Result<u64, FetchError>> + Send>>;

impl Source for Cdn {
    fn url(&self, image: &ImageRef, size: u32) -> String {
        Cdn::url(self, image, size)
    }

    fn still_url(&self, url: &str, width: u32, height: u32) -> String {
        cdn::still_url(url, width, height)
    }

    fn anim_url(&self, image: &ImageRef, size: u32) -> Option<String> {
        Cdn::anim_url(self, image, size)
    }

    fn fetch(&self, url: String) -> FetchFuture {
        let cdn = self.clone();
        Box::pin(async move { cdn.fetch(&url).await })
    }

    fn fetch_sound(&self, url: String, max: usize) -> FetchFuture {
        let cdn = self.clone();
        Box::pin(async move { cdn.fetch_sound(&url, max).await })
    }

    fn fetch_to(&self, url: String, max: u64, cancel: Arc<AtomicBool>, write: FileSink) -> FetchToFuture {
        let cdn = self.clone();
        Box::pin(async move { cdn.fetch_to(&url, max, &cancel, write).await })
    }
}

/// Plafonds du cache de textures.
#[derive(Clone, Copy, Debug)]
pub struct MemoryConfig {
    /// Octets de textures (largeur × hauteur × 4) au plus, hors image en cours.
    pub max_bytes: usize,
    /// Une texture non affichée depuis ce délai est libérée.
    pub idle: Duration,
    /// Textures envoyées au processeur graphique par image, au plus.
    pub uploads_per_frame: usize,
}

/// Octets d'une seule texture de la visionneuse au plus (1 770 × 1 770 pixels) :
/// l'image en cours n'est jamais évincée, même au-dessus de `max_bytes`.
pub const VIEWER_MAX_BYTES: usize = 12 << 20;

/// Grand côté demandé au plus pour une animation recadrée
/// ([`Images::get_fill_moving`]) : celui de la taille que le CDN sert pour une
/// bannière de profil complet. Le décodeur réduit ensuite les images selon
/// leur nombre (`anim::fill_plan`) ; le processeur graphique étire le reste.
pub const ANIM_FILL_SIDE: u32 = 512;

/// Côté accepté au plus pour une image servie à taille fixe ([`Images::get_asset`]).
pub const ASSET_MAX_SIDE: u32 = 2048;

/// Côté accepté au moins pour une image recadrée : une plaque nominative est
/// servie à taille fixe, quelle que soit la taille demandée.
const FILL_MIN_ACCEPTED: u32 = 1024;

/// Côté accepté au moins pour l'animation d'une décoration d'avatar. Elle est
/// demandée avec `passthrough=true`, qui rend l'APNG d'origine : sa taille ne
/// suit sans doute pas `size` (non vérifié, voir la passerelle). 512 est ce que
/// le profil complet et l'aperçu de « Modifier le profil » acceptent déjà à
/// l'échelle 1 ; avec ce plancher, la carte de profil, le panneau d'un MP, la
/// carte du compte et « Mon compte » décident comme eux.
const DECORATION_MIN_ACCEPTED: u32 = 512;

/// Côté accepté d'une animation : [`decode::accepted_side`], porté au moins à
/// [`DECORATION_MIN_ACCEPTED`] pour une décoration (jamais abaissé).
fn anim_accepted_side(image: &ImageRef, size: u32) -> u32 {
    let side = decode::accepted_side(size);
    if matches!(image, ImageRef::Decoration { .. }) { side.max(DECORATION_MIN_ACCEPTED) } else { side }
}

impl Default for MemoryConfig {
    fn default() -> Self {
        // 16 Mo et non 48 (lot M) : le pilote OpenGL garde une copie de chaque
        // texture dans la mémoire du processus ; au banc, 32 Mo de textures de
        // moins font 64 Mo de mémoire privée de moins en fin de parcours.
        // Un écran plein d'images en tient environ 6 Mo (1 600 × 900 × 4).
        MemoryConfig { max_bytes: 16 << 20, idle: Duration::from_secs(120), uploads_per_frame: 32 }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Config {
    pub memory: MemoryConfig,
    pub worker: WorkerConfig,
}

/// Racine du cache disque : `<cache>/ferrocord/images`, avec dessous
/// `commun/` et un dossier par compte (`disk::Layout`).
pub fn default_dir() -> Option<PathBuf> {
    Some(crate::platform::cache_dir()?.join("ferrocord").join("images"))
}

/// État d'une image demandée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    Ready(TextureId),
    /// En cours de chargement : dessiner le remplaçant.
    Pending,
    /// Indisponible : dessiner le remplaçant.
    Failed,
}

/// Chiffres du cache, pour les tests et les mesures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub bytes: usize,
    pub textures: usize,
    pub pending: usize,
    pub failed: usize,
}

enum Entry {
    Pending,
    Ready { tex: TextureHandle, bytes: usize, last_frame: u64, last_used: Instant },
    /// Animation : `tex` montre l'image `player.shown` ; toutes les images
    /// restent en mémoire (comptées dans `bytes`).
    Anim { tex: TextureHandle, frames: Vec<Arc<egui::ColorImage>>, delays: Vec<Duration>, player: anim::Player, bytes: usize, last_frame: u64, last_used: Instant },
    /// `retry_at` : `None` = définitif pour la session. `seen` : dernière
    /// image où il a été demandé.
    Failed { retry_at: Option<Instant>, seen: u64 },
}

/// Couleurs dominantes d'avatars gardées au plus (au-delà, la table repart de zéro).
const MAX_TINTS: usize = 2048;
/// Aperçus flous gardés au plus (au-delà, la table repart de zéro : ils se redécodent en moins de 0,1 ms).
const MAX_BLURS: usize = 512;

/// Couleur dominante de `img` si `key` est un avatar (calculée sur le fil de décodage).
fn tint_of(key: &Key, img: &egui::ColorImage) -> Option<[u8; 3]> {
    matches!(key.image, ImageRef::Avatar { .. } | ImageRef::MemberAvatar { .. }).then(|| palette::dominant(img)).flatten()
}

/// Entrées gardées avant qu'on oublie les échecs qui ne sont plus affichés.
const MAX_ENTRIES: usize = 8192;
/// Intervalle le plus long entre deux recherches de textures inutilisées.
const IDLE_SCAN_MAX: Duration = Duration::from_secs(10);

/// Mémoire serrée signalée par le système (Android : `onLowMemory`, via
/// winit) : consommé à la fin de l'image suivante.
#[cfg_attr(test, allow(dead_code))]
static MEMORY_LOW: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Tests : un signal par fil, pour ne pas vider les caches des tests voisins.
    static MEMORY_LOW_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Le système manque de mémoire : à la fin de la prochaine image, toutes
/// les textures qui n'y sont pas affichées sont libérées (écrans quittés),
/// sans attendre `MemoryConfig::idle`. Elles reviennent du cache disque si
/// on y retourne.
pub fn memory_warning() {
    #[cfg(test)]
    MEMORY_LOW_TEST.with(|c| c.set(true));
    #[cfg(not(test))]
    MEMORY_LOW.store(true, Ordering::Release);
}

fn take_memory_warning() -> bool {
    #[cfg(test)]
    return MEMORY_LOW_TEST.with(|c| c.replace(false));
    #[cfg(not(test))]
    MEMORY_LOW.swap(false, Ordering::AcqRel)
}

struct Inner {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    frame: u64,
    now: Instant,
    /// Clés en attente demandées pendant l'image en cours.
    visible: HashSet<Key>,
    /// Dernier ensemble transmis à l'ordonnanceur.
    published: HashSet<Key>,
    /// Prochaine recherche de textures inutilisées.
    next_idle_scan: Instant,
    /// Nombre d'entrées au-delà duquel les échecs non affichés sont oubliés.
    purge_at: usize,
    /// Images prêtes au-delà des envois permis par image : envoyées aux
    /// images suivantes (toujours comptées dans la file de l'ordonnanceur).
    deferred: VecDeque<(Key, Arrived, Ticket)>,
    /// Prochaine image due parmi les animations jouées pendant l'image en cours.
    next_wake: Option<Instant>,
    /// Couleur dominante des avatars déjà décodés ([`Images::avatar_tint`]) :
    /// calculée par le fil de décodage, rangée une fois à l'envoi de la texture.
    tints: HashMap<ImageRef, [u8; 3]>,
    /// Aperçus flous (ThumbHash) des images en attente, décodés au premier
    /// dessin ; `None` : empreinte illisible, inutile de la relire.
    blurs: HashMap<ImageRef, Option<TextureHandle>>,
}

/// Demande d'une image recadrée ([`Images::get_fill_moving`]) : clé de
/// l'image fixe et de l'animation (plus petite au besoin), tailles CDN.
struct FillPlan {
    still: Key,
    akey: Key,
    size: u32,
    asize: u32,
}

/// Image prête reçue de l'ordonnanceur.
enum Arrived {
    /// Image et couleur dominante (avatars seulement), calculée par le décodeur.
    Still(egui::ColorImage, Option<[u8; 3]>),
    Anim(anim::Frames, Option<[u8; 3]>),
}

pub struct Images {
    ctx: egui::Context,
    /// Le réseau est revenu (ou l'ordinateur sorti de veille) depuis la
    /// dernière image : les échecs en attente sont redemandés sans attendre
    /// leur échéance (`begin_frame`).
    net_back: Arc<AtomicBool>,
    _net: Option<crate::platform::netwatch::Listener>,
    /// Où lancer un téléchargement à la demande ([`Images::fetch_raw`]).
    rt: Option<Handle>,
    source: Arc<dyn Source>,
    /// Derniers fichiers de [`Images::fetch_cached`] (partagé avec les réponses, sur d'autres fils).
    raw: Arc<Mutex<RawCache>>,
    /// `None` : chargement désactivé (tout est `Failed`, aucune demande).
    tx: Option<tmpsc::UnboundedSender<ToWorker>>,
    rx: mpsc::Receiver<FromWorker>,
    woken: Arc<AtomicBool>,
    shared: Arc<Shared>,
    memory: MemoryConfig,
    inner: RefCell<Inner>,
}

impl Images {
    /// Lance l'ordonnanceur sur `rt`. `wake` est appelé (une fois par lot
    /// d'images arrivées) pour redessiner l'interface.
    pub fn start(ctx: egui::Context, rt: &Handle, source: Arc<dyn Source>, disk: Option<DiskConfig>, cfg: Config, wake: crate::net::Wake) -> Self {
        let (tx, worker_rx) = tmpsc::unbounded_channel();
        let (reply_tx, rx) = mpsc::channel();
        let woken = Arc::new(AtomicBool::new(false));
        let probe = Arc::new(Probe::default());
        let shared = Shared::new(&cfg.worker, probe.clone());
        let reply = Reply { tx: reply_tx, woken: woken.clone(), wake, probe };
        rt.spawn(worker::run(cfg.worker, source.clone(), disk, shared.clone(), worker_rx, reply));
        let mut images = Self::with(ctx, source, Some(tx), rx, woken, shared, cfg.memory);
        images.rt = Some(rt.clone());
        // Retour du réseau : l'ordonnanceur oublie ses attentes, l'interface
        // redemande ses échecs à l'image suivante (un réveil, une seule fois).
        if let Some(tx) = images.tx.clone() {
            let (flag, ctx) = (images.net_back.clone(), images.ctx.clone());
            images._net = Some(crate::platform::netwatch::listen(move || {
                Self::network_back(&tx, &flag);
                ctx.request_repaint();
            }));
        }
        images
    }

    /// Le réseau est revenu : d'abord l'oubli des attentes de l'ordonnanceur,
    /// ensuite le drapeau de l'interface : une image qui commence entre les
    /// deux ne doit pas retomber sur l'ancienne échéance.
    fn network_back(tx: &tmpsc::UnboundedSender<ToWorker>, flag: &AtomicBool) {
        let _ = tx.send(ToWorker::NetworkBack);
        flag.store(true, Ordering::Release);
    }

    /// Télécharge `url` tel quel (les octets du fichier, sans cache ni
    /// redimensionnement) hors du fil d'interface : copier ou enregistrer
    /// une image, à la demande de l'utilisateur (lot VID). `done` est appelé
    /// sur un fil de l'ordonnanceur. `false` : chargement désactivé.
    pub fn fetch_raw(&self, url: String, done: impl FnOnce(Result<Vec<u8>, cdn::FetchError>) + Send + 'static) -> bool {
        let Some(rt) = &self.rt else { return false };
        let job = self.source.fetch(url);
        rt.spawn(async move { done(job.await) });
        true
    }

    /// Comme [`Images::fetch_raw`], par le cache : octets gardés en mémoire
    /// (16 Mio au plus, cinq minutes : refermer puis rouvrir une carte à
    /// effet de profil ne retélécharge rien), sinon lus sur la partie commune
    /// du cache disque, sinon téléchargés puis écrits sur le disque. `done`
    /// est appelé tout de suite si les octets sont en mémoire, sinon sur un
    /// fil de l'ordonnanceur. `false` : chargement désactivé.
    pub fn fetch_cached(&self, url: String, done: impl FnOnce(Result<Arc<[u8]>, cdn::FetchError>) + Send + 'static) -> bool {
        let Some(tx) = &self.tx else { return false };
        let kept = self.raw.lock().unwrap_or_else(|p| p.into_inner()).get(&url, Instant::now());
        if let Some(file) = kept {
            done(Ok(file));
            return true;
        }
        let (raw, key) = (self.raw.clone(), url.clone());
        let sent = tx.send(ToWorker::Raw(
            url,
            Box::new(move |res| {
                done(res.map(|bytes| {
                    let file: Arc<[u8]> = Arc::from(bytes.as_slice());
                    raw.lock().unwrap_or_else(|p| p.into_inner()).put(key, file.clone(), Instant::now());
                    file
                }));
            }),
        ));
        sent.is_ok()
    }

    /// Télécharge `url` dans le fichier `dest`, à la demande de l'utilisateur (pièce jointe) : en
    /// flux vers un fichier voisin (`platform::save::Pending`) renommé à la fin, donc rien en
    /// mémoire que le morceau en cours, et jamais de fichier tronqué à la place de l'ancien.
    /// `done` (taille écrite, ou l'échec) est appelé sur un fil du runtime ; création et validation (`sync_all`, renommage) passent par `spawn_blocking`, et chaque morceau écrit est celui du flux (quelques dizaines de Kio). `false` : chargement désactivé.
    pub fn download_to(&self, url: String, dest: PathBuf, max: u64, cancel: Arc<AtomicBool>, done: impl FnOnce(Result<u64, cdn::FetchError>) + Send + 'static) -> bool {
        use std::io::Write;
        let Some(rt) = &self.rt else { return false };
        let source = self.source.clone();
        rt.spawn(async move {
            // Création (et suppression d'un orphelin), puis `sync_all` et renommage à la fin : sur un
            // fil bloquant, pas sur les deux fils du runtime partagé (passerelle, signalement vocal).
            let started = tokio::task::spawn_blocking(move || crate::platform::save::Pending::start(&dest)).await;
            let pending = match started {
                Ok(Ok(p)) => Arc::new(std::sync::Mutex::new(Some(p))),
                Ok(Err(e)) => return done(Err(FetchError::Network(format!("écriture : {}", e.kind())))),
                Err(_) => return done(Err(FetchError::Network("écriture interrompue".into()))),
            };
            let sink = pending.clone();
            let write: FileSink = Box::new(move |chunk| {
                let mut guard = sink.lock().unwrap_or_else(|p| p.into_inner());
                guard.as_mut().map_or(Ok(()), |p| p.file().write_all(chunk))
            });
            let result = source.fetch_to(url, max, cancel, write).await;
            // Le partiel est renommé si tout est arrivé ; sinon il est supprimé (abandon).
            let taken = pending.lock().unwrap_or_else(|p| p.into_inner()).take();
            done(match (result, taken) {
                (Ok(size), Some(p)) => match tokio::task::spawn_blocking(move || p.commit()).await {
                    Ok(r) => r.map(|()| size).map_err(|e| FetchError::Network(format!("écriture : {}", e.kind()))),
                    Err(_) => Err(FetchError::Network("écriture interrompue".into())),
                },
                (Err(e), _) => Err(e),
                (Ok(_), None) => Err(FetchError::Network("écriture interrompue".into())),
            });
        });
        true
    }

    /// Lance une tâche de fond sur le runtime des images, avec la source de
    /// téléchargement (le client du CDN : sans jeton, hôtes vérifiés). Les
    /// sons de Discord passent par là (lot L115). `false` : chargement désactivé.
    pub fn spawn_with_source<Fut>(&self, task: impl FnOnce(Arc<dyn Source>) -> Fut) -> bool
    where
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let Some(rt) = &self.rt else { return false };
        rt.spawn(task(self.source.clone()));
        true
    }

    /// Compte ouvert (`None` : aucun) : la partie personnelle du cache disque
    /// (`<racine>/<compte>`) est rouverte, sans relancer le fil. Avant la
    /// connexion, seule la partie commune sert. Sans effet si rien n'a changé.
    pub fn set_account(&self, user: Option<u64>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(ToWorker::Account(user));
        }
    }

    /// Comptes gardés : le cache disque des autres comptes est supprimé (le
    /// compte ouvert et la partie commune restent).
    pub fn keep_only(&self, users: Vec<u64>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(ToWorker::KeepOnly(users));
        }
    }

    /// Supprime le cache disque de `user` (déconnexion), par le fil du cache.
    pub fn erase_account(&self, user: u64) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(ToWorker::Erase(user));
        }
    }

    /// Aucune image n'est chargée : les remplaçants sont dessinés.
    pub fn disabled(ctx: egui::Context) -> Self {
        let (_, rx) = mpsc::channel();
        let source: Arc<dyn Source> = Arc::new(Cdn::from_endpoints(&crate::net::Endpoints::default()));
        let shared = Shared::new(&WorkerConfig::default(), Arc::default());
        Self::with(ctx, source, None, rx, Arc::default(), shared, MemoryConfig::default())
    }

    fn with(
        ctx: egui::Context,
        source: Arc<dyn Source>,
        tx: Option<tmpsc::UnboundedSender<ToWorker>>,
        rx: mpsc::Receiver<FromWorker>,
        woken: Arc<AtomicBool>,
        shared: Arc<Shared>,
        memory: MemoryConfig,
    ) -> Self {
        let now = Instant::now();
        let inner = Inner {
            entries: HashMap::new(),
            bytes: 0,
            frame: 0,
            now,
            visible: HashSet::new(),
            published: HashSet::new(),
            next_idle_scan: now,
            purge_at: MAX_ENTRIES,
            deferred: VecDeque::new(),
            next_wake: None,
            tints: HashMap::new(),
            blurs: HashMap::new(),
        };
        Images { ctx, net_back: Arc::new(AtomicBool::new(false)), _net: None, rt: None, source, raw: Arc::default(), tx, rx, woken, shared, memory, inner: RefCell::new(inner) }
    }

    /// Image `image` affichée en carré de `points` points de côté (taille
    /// réelle en pixels déduite de l'échelle de l'écran). À n'appeler que
    /// pour ce qui est réellement visible : c'est ce qui déclenche le
    /// chargement, et ce qui le garde en vie.
    pub fn get(&self, image: ImageRef, points: f32) -> Image {
        self.get_key(self.key(image, points), cdn::cdn_size(points, self.ctx.pixels_per_point()))
    }

    /// Image de pièce jointe ou d'embed (`image` : sa clé, `url` : son
    /// adresse reçue) affichée entière dans `size` points. Le proxy média la
    /// redimensionne à cette taille ; une image servie bien plus grande est
    /// refusée avant décodage. Mêmes règles que [`Images::get`] : seulement
    /// pour ce qui est visible.
    pub fn get_media(&self, image: ImageRef, url: &str, size: egui::Vec2) -> Image {
        let key = self.media_key(image, size);
        let Fit::Contain(w, h) = key.fit else { return Image::Failed };
        // Copie sans perte, demandée par paliers ; ramenée ici à la taille exacte de l'écran.
        self.request(key, || {
            let (sw, sh) = cdn::stepped(w, h, decode::MAX_SIDE);
            (self.source.still_url(url, sw, sh), decode::accepted_side(sw.max(sh)))
        })
    }

    /// Clé utilisée par [`Images::get_media`] pour cette taille en points.
    pub fn media_key(&self, image: ImageRef, size: egui::Vec2) -> Key {
        let px = |v: f32| {
            let v = (v * self.ctx.pixels_per_point()).round();
            if v.is_finite() && v >= 1.0 { (v as u32).min(decode::MAX_SIDE) } else { 1 }
        };
        Key { image, fit: Fit::Contain(px(size.x), px(size.y)), anim: false }
    }

    /// Image fixe servie à taille fixe par le CDN (`/assets/…` : bannière de
    /// quête, aperçu d'un effet de profil ; lot ND), recadrée au centre pour
    /// remplir `size` points. L'adresse est demandée telle quelle ; une
    /// source de plus de [`ASSET_MAX_SIDE`] pixels de côté est refusée avant
    /// décodage. Mêmes règles que [`Images::get`] : seulement pour ce qui est visible.
    pub fn get_asset(&self, image: ImageRef, url: &str, size: egui::Vec2) -> Image {
        let Fit::Contain(w, h) = self.media_key(image, size).fit else { return Image::Failed };
        self.request(Key { image, fit: Fit::Fill(w, h), anim: false }, || (url.to_string(), ASSET_MAX_SIDE))
    }

    /// Image d'une quête, servie par le CDN dans le format et à la taille où
    /// l'éditeur l'a déposée (le paramètre `size` y est ignoré) : `fill`
    /// la recadre au centre pour remplir `size` points (image d'ambiance,
    /// vignette), sinon elle tient entière dans `size` sans agrandissement
    /// (logotype, dont les proportions ne sont connues qu'une fois chargé).
    /// Une source de plus de [`decode::MAX_SIDE`] pixels de côté est refusée
    /// avant décodage. Seulement pour ce qui est visible.
    pub fn get_original(&self, image: ImageRef, url: &str, size: egui::Vec2, fill: bool) -> Image {
        let key = self.media_key(image, size);
        let Fit::Contain(w, h) = key.fit else { return Image::Failed };
        let key = if fill { Key { image, fit: Fit::Fill(w, h), anim: false } } else { key };
        self.request(key, || (url.to_string(), decode::MAX_SIDE))
    }

    /// Octets d'une texture de la visionneuse au plus.
    pub fn max_texture_bytes(&self) -> usize {
        VIEWER_MAX_BYTES
    }

    /// Comme [`Images::get`] pour une image entière dans un rectangle de
    /// `w` × `h` points (bannière de profil), sans recadrage.
    pub fn get_within(&self, image: ImageRef, w: f32, h: f32) -> Image {
        let ppp = self.ctx.pixels_per_point();
        let px = |v: f32| {
            let v = (v * ppp).round();
            if v.is_finite() && v >= 1.0 { (v as u32).min(decode::MAX_SIDE) } else { 1 }
        };
        self.get_key(Key { image, fit: Fit::Contain(px(w), px(h)), anim: false }, cdn::cdn_size(w, ppp))
    }

    fn get_key(&self, key: Key, cdn_size: u32) -> Image {
        self.request(key, || (self.source.url(&key.image, cdn_size), decode::accepted_side(cdn_size)))
    }

    /// Comme [`Images::get`], animée si `play` (emoji, avatar ou autocollant
    /// animé) : l'image affichée suit les délais de l'animation, et un seul
    /// réveil est demandé pour la prochaine image due. Sans `play`, la
    /// première image (l'animation déjà chargée, sinon l'image fixe).
    /// Pendant le chargement de l'animation, l'image fixe si elle est là.
    pub fn get_moving(&self, image: ImageRef, points: f32, play: bool) -> Image {
        let key = self.key(image, points);
        let size = cdn::cdn_size(points, self.ctx.pixels_per_point());
        self.moving(key, play, || Some((self.source.anim_url(&image, size)?, anim_accepted_side(&image, size))), || self.get_key(key, size))
    }

    /// [`Images::get_moving`] pour un profil ouvert : l'image fixe est
    /// demandée d'emblée et tient la place tant que l'animation charge.
    pub fn get_moving_still_first(&self, image: ImageRef, points: f32, play: bool) -> Image {
        let key = self.key(image, points);
        let size = cdn::cdn_size(points, self.ctx.pixels_per_point());
        self.moving_as(key, Key { anim: true, ..key }, play, true, false, anim::MAX_ANIM_BYTES, || Some((self.source.anim_url(&image, size)?, anim_accepted_side(&image, size))), || self.get_key(key, size))
    }

    /// [`Images::get_within`], animée si `play`.
    pub fn get_within_moving(&self, image: ImageRef, w: f32, h: f32, play: bool) -> Image {
        let ppp = self.ctx.pixels_per_point();
        let size = cdn::cdn_size(w, ppp);
        let px = |v: f32| {
            let v = (v * ppp).round();
            if v.is_finite() && v >= 1.0 { (v as u32).min(decode::MAX_SIDE) } else { 1 }
        };
        let key = Key { image, fit: Fit::Contain(px(w), px(h)), anim: false };
        self.moving(key, play, || Some((self.source.anim_url(&image, size)?, anim_accepted_side(&image, size))), || self.get_key(key, size))
    }

    /// [`Images::get_media`], animée si `play` (GIF, WebP ou APNG joint).
    /// Une image d'une seule image reste fixe, sans réveil. `budget` : octets
    /// de pixels de l'animation au plus ([`anim::BUDGET_THREAD`] dans le fil,
    /// [`anim::BUDGET_PICKER`] dans une case de sélecteur,
    /// [`anim::MAX_ANIM_BYTES`] dans la visionneuse).
    ///
    /// L'animation est demandée à la taille arrondie au palier, comme l'image
    /// fixe : la même adresse, donc un seul téléchargement (le cache disque
    /// sert la seconde demande) ; le décodage l'ajuste à la taille exacte.
    /// Au repos, une animation chargée montre sa première image rembobinée :
    /// l'image fixe n'est pas redemandée.
    pub fn get_media_moving(&self, image: ImageRef, url: &str, size: egui::Vec2, play: bool, budget: usize) -> Image {
        let key = self.media_key(image, size);
        let Fit::Contain(w, h) = key.fit else { return Image::Failed };
        let job = || {
            let (sw, sh) = cdn::stepped(w, h, decode::MAX_SIDE);
            Some((self.source.media_url(url, sw, sh), decode::accepted_side(sw.max(sh))))
        };
        self.moving_as(key, Key { anim: true, ..key }, play, false, true, budget, job, || self.get_media(image, url, size))
    }

    /// [`Images::get_media_moving`] pour un GIF de Tenor (embed `gifv`) :
    /// `url` est la vignette (image fixe, demandée d'emblée et gardée tant
    /// que l'animation charge ou si elle échoue), `clip` le MP4 que Discord
    /// sert pour ce GIF, demandé tel quel (jamais redimensionné) seulement
    /// si `play`. Un MP4 illisible, ou sans décodeur H.264, garde la
    /// vignette sans nouvelle demande.
    pub fn get_clip_moving(&self, image: ImageRef, url: &str, clip: &str, size: egui::Vec2, play: bool, budget: usize) -> Image {
        let key = self.media_key(image, size);
        let job = || Some((clip.to_string(), decode::MAX_SIDE));
        self.moving_as(key, Key { anim: true, ..key }, play, true, true, budget, job, || self.get_media(image, url, size))
    }

    /// Image recadrée au centre pour remplir exactement `w` × `h` points,
    /// sans déformation ni bandes (bannière de profil, plaque) ; animée si
    /// `play`. `aspect` : proportions (largeur / hauteur) de l'image
    /// d'origine, pour demander au CDN une taille qui couvre aussi la hauteur.
    ///
    /// L'animation est demandée à [`ANIM_FILL_SIDE`] pixels de grand côté au
    /// plus, puis décodée à la taille qui la fait tenir entière dans
    /// [`anim::MAX_ANIM_BYTES`] (nette si la boucle est courte, réduite et
    /// étirée par le processeur graphique sinon). L'image fixe, à la taille
    /// exacte, tient la place tant que l'animation charge, si elle échoue, et
    /// si elle n'a en fait qu'une image.
    pub fn get_fill_moving(&self, image: ImageRef, w: f32, h: f32, aspect: f32, play: bool) -> Image {
        let p = self.fill_plan(image, w, h, aspect);
        self.moving_as(p.still, p.akey, play, true, false, anim::MAX_ANIM_BYTES, || Some((self.source.anim_url(&image, p.asize)?, decode::accepted_side(p.asize))), || self.fill_still(&p))
    }

    /// [`Images::get_fill_moving`] pour une image qui ne s'anime que sous le
    /// pointeur (plaque nominative d'une ligne) : au repos (`play` faux),
    /// l'image fixe, toujours, même si l'animation est en mémoire (sa
    /// première image n'est pas forcément l'image fixe), et rien n'est
    /// demandé ni réveillé ; l'animation, remise au début, n'est plus tenue
    /// pour affichée et suit les règles d'éviction. Survolée (`play`),
    /// l'animation est chargée (une fois : un échec garde l'image fixe sans
    /// nouvelle tentative) puis jouée en boucle, un réveil par image due.
    /// L'animation est servie à taille fixe, comme l'image fixe.
    pub fn get_fill_hover(&self, image: ImageRef, w: f32, h: f32, aspect: f32, play: bool) -> Image {
        let p = self.fill_plan(image, w, h, aspect);
        if !play {
            self.rest(&p.akey);
            return self.fill_still(&p);
        }
        self.moving_as(p.still, p.akey, true, true, false, anim::MAX_ANIM_BYTES, || Some((self.source.anim_url(&image, p.asize)?, decode::accepted_side(p.asize).max(FILL_MIN_ACCEPTED))), || self.fill_still(&p))
    }

    /// Animation `akey` au repos : remise à sa première image, sans compter
    /// comme affichée.
    fn rest(&self, akey: &Key) {
        if let Some(Entry::Anim { tex, frames, player, .. }) = self.inner.borrow_mut().entries.get_mut(akey) {
            if player.shown != 0
                && let Some(f) = frames.first()
            {
                tex.set(f.clone(), TextureOptions::LINEAR);
            }
            player.rewind();
        }
    }

    /// Image fixe d'une image recadrée, à la taille exacte.
    fn fill_still(&self, p: &FillPlan) -> Image {
        self.request(p.still, || (self.source.url(&p.still.image, p.size), decode::accepted_side(p.size).max(FILL_MIN_ACCEPTED)))
    }

    /// Clés et tailles CDN d'une image recadrée pour remplir `w` × `h` points.
    fn fill_plan(&self, image: ImageRef, w: f32, h: f32, aspect: f32) -> FillPlan {
        let ppp = self.ctx.pixels_per_point();
        let px = |v: f32| {
            let v = (v * ppp).round();
            if v.is_finite() && v >= 1.0 { (v as u32).min(decode::MAX_SIDE) } else { 1 }
        };
        let (pw, ph) = (px(w), px(h));
        let still = Key { image, fit: Fit::Fill(pw, ph), anim: false };
        let cover = |w: f32, h: f32| cdn::cdn_size(w.max(h * aspect.max(0.01)), 1.0);
        let size = cover(pw as f32, ph as f32);
        let scale = (ANIM_FILL_SIDE as f32 / pw.max(ph) as f32).min(1.0);
        let (aw, ah) = (((pw as f32 * scale).round() as u32).max(1), ((ph as f32 * scale).round() as u32).max(1));
        let akey = Key { image, fit: Fit::Fill(aw, ah), anim: true };
        let asize = cover(aw as f32, ah as f32);
        FillPlan { still, akey, size, asize }
    }

    fn moving(&self, still: Key, play: bool, job: impl FnOnce() -> Option<(String, u32)>, still_get: impl FnOnce() -> Image) -> Image {
        self.moving_as(still, Key { anim: true, ..still }, play, false, false, anim::BUDGET_THREAD, job, still_get)
    }

    /// `akey` : clé de l'animation (même image, éventuellement plus petite).
    /// `still_first` : l'image fixe est demandée en même temps que
    /// l'animation et affichée en l'attendant (une bannière animée pèse
    /// parfois plusieurs Mo : le profil ne reste pas vide entre-temps).
    ///
    /// `rest_on_anim` : au repos, l'animation en mémoire montre sa première
    /// image (rembobinée) au lieu de laisser passer l'image fixe, que l'on ne
    /// demande alors pas : pour un GIF joint, dont la première image est
    /// l'image fixe, évite un second téléchargement et un second décodage à
    /// chaque passage de la fenêtre au second plan.
    #[allow(clippy::too_many_arguments)]
    fn moving_as(&self, still: Key, akey: Key, play: bool, still_first: bool, rest_on_anim: bool, budget: usize, job: impl FnOnce() -> Option<(String, u32)>, still_get: impl FnOnce() -> Image) -> Image {
        // Animation en mémoire mais au repos (pointeur parti, animations
        // coupées) : l'image fixe passe devant dès qu'elle est là, et
        // l'animation n'est plus tenue pour affichée. Sans cela, toutes ses
        // images restaient en mémoire tant que l'image fixe était à l'écran
        // (jusqu'à 12 Mio par avatar ou bannière survolés une fois).
        let mut still_get = Some(still_get);
        // Lu à part : l'emprunt du cache est rendu avant de demander l'image fixe.
        let resting = !play && !rest_on_anim && matches!(self.inner.borrow().entries.get(&akey), Some(Entry::Anim { .. }));
        if resting
            && let Some(get) = still_get.take()
            && let Image::Ready(id) = get()
        {
            self.rest(&akey);
            return Image::Ready(id);
        }
        let mut still_get = move || still_get.take().map_or(Image::Pending, |get| get());
        {
            let mut inner = self.inner.borrow_mut();
            let (frame, now) = (inner.frame, inner.now);
            let mut wake = None;
            let mut shown = None;
            if let Some(Entry::Anim { tex, frames, delays, player, last_frame, last_used, .. }) = inner.entries.get_mut(&akey) {
                *last_frame = frame;
                *last_used = now;
                let changed = if play {
                    player.advance(delays, now)
                } else {
                    let moved = player.shown != 0;
                    player.rewind();
                    moved
                };
                if changed && let Some(f) = frames.get(player.shown) {
                    tex.set(f.clone(), TextureOptions::LINEAR);
                }
                if play {
                    wake = player.next_at;
                }
                shown = Some(tex.id());
            }
            if let Some(at) = wake {
                inner.next_wake = Some(inner.next_wake.map_or(at, |n| n.min(at)));
            }
            if let Some(id) = shown {
                return Image::Ready(id);
            }
        }
        // Animation d'une seule image : déjà une image fixe. Elle reste en
        // mémoire (pour ne pas être redemandée), mais l'image fixe demandée à
        // la taille exacte, plus nette, passe devant dès qu'elle est là.
        if self.is_loaded(&akey) {
            let single = self.request(akey, || (String::new(), 1));
            if still_first
                && let Image::Ready(id) = still_get()
            {
                return Image::Ready(id);
            }
            return single;
        }
        if !play {
            return still_get();
        }
        let Some(job) = job() else { return still_get() };
        match self.request_in(akey, budget, || job) {
            Image::Ready(id) => Image::Ready(id),
            Image::Pending if still_first || self.is_loaded(&still) => still_get(),
            Image::Pending => Image::Pending,
            Image::Failed => still_get(),
        }
    }

    /// `job` : adresse et côté accepté, calculés seulement s'il faut demander.
    fn request(&self, key: Key, job: impl FnOnce() -> (String, u32)) -> Image {
        self.request_in(key, anim::MAX_ANIM_BYTES, job)
    }

    /// [`Images::request`] pour une animation d'au plus `budget` octets de pixels.
    fn request_in(&self, key: Key, budget: usize, job: impl FnOnce() -> (String, u32)) -> Image {
        let Some(tx) = &self.tx else { return Image::Failed };
        let mut inner = self.inner.borrow_mut();
        let (frame, now) = (inner.frame, inner.now);
        match inner.entries.get_mut(&key) {
            Some(Entry::Ready { tex, last_frame, last_used, .. } | Entry::Anim { tex, last_frame, last_used, .. }) => {
                *last_frame = frame;
                *last_used = now;
                return Image::Ready(tex.id());
            }
            Some(Entry::Pending) => {
                inner.visible.insert(key);
                return Image::Pending;
            }
            Some(Entry::Failed { retry_at, seen }) if retry_at.is_none_or(|t| now < t) => {
                *seen = frame;
                return Image::Failed;
            }
            Some(Entry::Failed { .. }) | None => {}
        }
        inner.entries.insert(key, Entry::Pending);
        inner.visible.insert(key);
        let (url, max_side) = job();
        let _ = tx.send(ToWorker::Want(Job { key, url, max_side, budget }));
        Image::Pending
    }

    /// Début d'une image : textures arrivées envoyées au processeur
    /// graphique (au plus `uploads_per_frame`), échecs notés.
    pub fn begin_frame(&self) {
        self.woken.store(false, Ordering::Release);
        let mut inner = self.inner.borrow_mut();
        inner.frame += 1;
        inner.now = Instant::now();
        inner.visible.clear();
        inner.next_wake = None;
        let (frame, now) = (inner.frame, inner.now);
        if self.net_back.swap(false, Ordering::AcqRel) {
            for e in inner.entries.values_mut() {
                if let Entry::Failed { retry_at: retry_at @ Some(_), .. } = e {
                    *retry_at = Some(now);
                }
            }
        }
        let mut uploads = 0;
        // Celles qui attendent depuis l'image précédente d'abord.
        while uploads < self.memory.uploads_per_frame
            && let Some((key, img, ticket)) = inner.deferred.pop_front()
        {
            uploads += usize::from(self.upload(&mut inner, key, img, ticket));
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                msg @ (FromWorker::Ready(..) | FromWorker::Anim(..)) => {
                    let (key, img, ticket) = match msg {
                        FromWorker::Ready(k, i, c, t) => (k, Arrived::Still(i, c), t),
                        FromWorker::Anim(k, f, c, t) => (k, Arrived::Anim(f, c), t),
                        _ => continue,
                    };
                    if uploads < self.memory.uploads_per_frame {
                        uploads += usize::from(self.upload(&mut inner, key, img, ticket));
                    } else if matches!(inner.entries.get(&key), Some(Entry::Pending)) {
                        inner.deferred.push_back((key, img, ticket));
                    }
                }
                FromWorker::Failed(key, f) => {
                    if matches!(inner.entries.get(&key), Some(Entry::Pending)) {
                        let retry_at = match f {
                            Failure::Permanent => None,
                            Failure::Retry(d) => Some(now + d),
                        };
                        inner.entries.insert(key, Entry::Failed { retry_at, seen: frame });
                    }
                }
                FromWorker::Cancelled(key) => {
                    if matches!(inner.entries.get(&key), Some(Entry::Pending)) {
                        inner.entries.remove(&key);
                    }
                }
            }
        }
        if !inner.deferred.is_empty() {
            // Le reste passera à l'image suivante.
            self.ctx.request_repaint();
        }
        // Ce qui était à l'écran à l'image précédente y est sans doute encore.
        self.evict(&mut inner, frame.saturating_sub(1));
    }

    /// Couleur dominante de l'avatar `image`, connue dès qu'une de ses tailles a été
    /// décodée : la bande d'un profil sans bannière ni couleur d'accent, comme dans
    /// le client. Ne demande rien : `None` tant que l'avatar n'est pas arrivé.
    pub fn avatar_tint(&self, image: ImageRef) -> Option<egui::Color32> {
        self.inner.borrow().tints.get(&image).map(|[r, g, b]| egui::Color32::from_rgb(*r, *g, *b))
    }

    /// Aperçu flou de `image` d'après son empreinte ThumbHash `hash`, à peindre
    /// à la place de l'image pendant son chargement. Décodé au premier appel
    /// (moins de 0,1 ms), puis la texture est reprise telle quelle ; `None` si
    /// l'empreinte est illisible. Ne demande rien au réseau ni au disque.
    pub fn blur(&self, image: ImageRef, hash: &[u8]) -> Option<TextureId> {
        let mut inner = self.inner.borrow_mut();
        if let Some(known) = inner.blurs.get(&image) {
            return known.as_ref().map(TextureHandle::id);
        }
        if inner.blurs.len() >= MAX_BLURS {
            inner.blurs.clear();
        }
        let tex = thumbhash::decode(hash).map(|img| self.ctx.load_texture("flou", img, TextureOptions::LINEAR));
        let id = tex.as_ref().map(TextureHandle::id);
        inner.blurs.insert(image, tex);
        id
    }

    /// Envoie une image prête au processeur graphique, si elle est encore
    /// attendue (arrivée après une annulation : jetée). `true` si envoyée.
    fn upload(&self, inner: &mut Inner, key: Key, img: Arrived, ticket: Ticket) -> bool {
        if !matches!(inner.entries.get(&key), Some(Entry::Pending)) {
            return false;
        }
        let (frame, now) = (inner.frame, inner.now);
        // L'image est là : son aperçu flou ne sert plus.
        inner.blurs.remove(&key.image);
        if matches!(key.image, ImageRef::Avatar { .. } | ImageRef::MemberAvatar { .. }) && !inner.tints.contains_key(&key.image) {
            let tint = match &img {
                Arrived::Still(_, c) | Arrived::Anim(_, c) => *c,
            };
            if let Some(tint) = tint {
                if inner.tints.len() >= MAX_TINTS {
                    inner.tints.clear();
                }
                inner.tints.insert(key.image, tint);
            }
        }
        let entry = match img {
            Arrived::Anim(f, _) if f.len() > 1 => {
                let (frames, delays): (Vec<Arc<egui::ColorImage>>, Vec<Duration>) = f.into_iter().map(|(i, d)| (Arc::new(i), d)).unzip();
                // Images gardées en mémoire, plus celle de la texture.
                let one = frames[0].size[0] * frames[0].size[1] * 4;
                let bytes = frames.iter().map(|i| i.size[0] * i.size[1] * 4).sum::<usize>() + one;
                let tex = self.ctx.load_texture("anim", frames[0].clone(), TextureOptions::LINEAR);
                Entry::Anim { tex, frames, delays, player: anim::Player::new(), bytes, last_frame: frame, last_used: now }
            }
            Arrived::Anim(f, _) => {
                let Some((img, _)) = f.into_iter().next() else { return false };
                let bytes = img.size[0] * img.size[1] * 4;
                Entry::Ready { tex: self.ctx.load_texture("image", img, TextureOptions::LINEAR), bytes, last_frame: frame, last_used: now }
            }
            Arrived::Still(img, _) => {
                let bytes = img.size[0] * img.size[1] * 4;
                Entry::Ready { tex: self.ctx.load_texture("image", img, TextureOptions::LINEAR), bytes, last_frame: frame, last_used: now }
            }
        };
        // Devenue texture : elle ne compte plus dans la file de l'ordonnanceur.
        drop(ticket);
        inner.bytes += match &entry {
            Entry::Ready { bytes, .. } | Entry::Anim { bytes, .. } => *bytes,
            _ => 0,
        };
        inner.entries.insert(key, entry);
        true
    }

    /// Fin d'une image : libère ce qui dépasse les plafonds et dit à
    /// l'ordonnanceur ce qui est encore attendu.
    pub fn end_frame(&self) {
        let mut inner = self.inner.borrow_mut();
        let (frame, now, idle) = (inner.frame, inner.now, self.memory.idle);
        let squeezed = take_memory_warning();
        let idle = if squeezed { Duration::ZERO } else { idle };
        if squeezed {
            // Mémoire serrée : les aperçus flous repartent avec les textures.
            inner.blurs.clear();
        }
        if squeezed || now >= inner.next_idle_scan {
            let mut freed = 0;
            inner.entries.retain(|_, e| match e {
                Entry::Ready { bytes, last_frame, last_used, .. } | Entry::Anim { bytes, last_frame, last_used, .. } if *last_frame < frame && now.duration_since(*last_used) >= idle => {
                    freed += *bytes;
                    false
                }
                _ => true,
            });
            inner.bytes -= freed.min(inner.bytes);
            inner.next_idle_scan = now + (self.memory.idle / 4).min(IDLE_SCAN_MAX);
        }
        self.evict(&mut inner, frame);
        if inner.entries.len() > inner.purge_at {
            // Échecs qui ne sont plus affichés : oubliés (redemandés, ils
            // reçoivent la même réponse de l'ordonnanceur, sans requête).
            inner.entries.retain(|_, e| !matches!(e, Entry::Failed { seen, .. } if *seen < frame));
            let n = inner.entries.len();
            inner.purge_at = MAX_ENTRIES.max(n + n / 10);
        }
        if inner.visible != inner.published
            && let Some(tx) = &self.tx
        {
            let visible = inner.visible.clone();
            let _ = tx.send(ToWorker::Visible(visible.clone()));
            inner.published = visible;
        }
        // Une animation jouée dans cette image : un seul réveil, à l'échéance
        // de la plus proche. Aucune affichée : aucun réveil.
        if let Some(at) = inner.next_wake {
            // Sur la grille commune des animations : chaque lecteur garde sa phase, mais leurs
            // réveils se réunissent au lieu de s'additionner.
            self.ctx.request_repaint_after(crate::rendu::cadence::wake_after(at.saturating_duration_since(Instant::now())));
        }
    }

    /// Libère toutes les textures et animations gardées, affichées ou non :
    /// ce que fait [`memory_warning`] sans attendre une image (fenêtre
    /// masquée, qui n'en dessine plus). Les demandes en cours et les échecs
    /// restent ; ce qui est redemandé revient du cache disque.
    pub fn release_all(&self) {
        let mut inner = self.inner.borrow_mut();
        *self.raw.lock().unwrap_or_else(|p| p.into_inner()) = RawCache::default();
        inner.entries.retain(|_, e| !matches!(e, Entry::Ready { .. } | Entry::Anim { .. }));
        // Images décodées qui attendaient leur envoi : jetées avec leur demande,
        // sinon la prochaine passe de logique les renverrait en textures.
        let waiting: Vec<Key> = inner.deferred.drain(..).map(|(k, _, _)| k).collect();
        for k in waiting {
            if matches!(inner.entries.get(&k), Some(Entry::Pending)) {
                inner.entries.remove(&k);
            }
        }
        inner.bytes = 0;
    }

    /// Au-delà du plafond, libère les textures affichées le moins récemment
    /// jusqu'à 90 % du plafond ; jamais celles affichées depuis l'image
    /// `shown_from` (l'image en cours ; au début d'une image, la précédente).
    ///
    /// Si ce qui est à l'écran dépasse la cible (90 % du plafond), elle est
    /// hors d'atteinte (une longue animation et quelques avatars suffisent) :
    /// tout ce qui vient de quitter l'écran partait alors à l'image suivante,
    /// puis était relu et redécodé au défilement de retour. Une réserve de
    /// [`EVICT_RESERVE`] octets des textures montrées le plus récemment est
    /// gardée dans ce cas.
    ///
    /// Un premier parcours, sans rien allouer, compte ce qui est évictable :
    /// s'il n'y a rien, ou rien au-delà de la réserve, on sort avant de
    /// collecter et de trier (ce cas revient à chaque image tant que l'écran
    /// dépasse la cible).
    fn evict(&self, inner: &mut Inner, shown_from: u64) {
        if inner.bytes <= self.memory.max_bytes {
            return;
        }
        let target = self.memory.max_bytes / 10 * 9;
        let old_bytes: usize = inner
            .entries
            .values()
            .map(|e| match e {
                Entry::Ready { last_frame, bytes, .. } | Entry::Anim { last_frame, bytes, .. } if *last_frame < shown_from => *bytes,
                _ => 0,
            })
            .sum();
        let on_screen = inner.bytes - old_bytes.min(inner.bytes);
        let reserve = on_screen > target;
        if old_bytes == 0 || (reserve && old_bytes <= EVICT_RESERVE) {
            return;
        }
        let mut old: Vec<(u64, Instant, Key, usize)> = inner
            .entries
            .iter()
            .filter_map(|(k, e)| match e {
                Entry::Ready { last_frame, last_used, bytes, .. } | Entry::Anim { last_frame, last_used, bytes, .. } if *last_frame < shown_from => Some((*last_frame, *last_used, *k, *bytes)),
                _ => None,
            })
            .collect();
        old.sort_by_key(|(f, t, ..)| (*f, *t));
        // Les plus récentes sont au bout : la réserve se prend par là.
        let mut evictable = old.len();
        if reserve {
            let mut kept = 0usize;
            while evictable > 0 && kept + old[evictable - 1].3 <= EVICT_RESERVE {
                evictable -= 1;
                kept += old[evictable].3;
            }
        }
        for (_, _, key, _) in old.into_iter().take(evictable) {
            if inner.bytes <= target {
                break;
            }
            if let Some(Entry::Ready { bytes, .. } | Entry::Anim { bytes, .. }) = inner.entries.remove(&key) {
                inner.bytes -= bytes.min(inner.bytes);
            }
        }
    }

    pub fn stats(&self) -> Stats {
        let inner = self.inner.borrow();
        let mut s = Stats { bytes: inner.bytes, ..Stats::default() };
        for e in inner.entries.values() {
            match e {
                Entry::Pending => s.pending += 1,
                Entry::Ready { .. } | Entry::Anim { .. } => s.textures += 1,
                Entry::Failed { .. } => s.failed += 1,
            }
        }
        s
    }

    /// Chiffres de l'ordonnanceur (décodages, file vers l'interface, pause).
    pub fn worker_stats(&self) -> WorkerStats {
        self.shared.stats()
    }

    /// L'image est-elle prête à cette taille ? Ne demande rien (sans effet
    /// sur le chargement ni sur l'éviction).
    pub fn peek(&self, image: ImageRef, points: f32) -> bool {
        self.is_loaded(&self.key(image, points))
    }

    /// Une texture de cette clé est-elle en mémoire ?
    pub fn is_loaded(&self, key: &Key) -> bool {
        matches!(self.inner.borrow().entries.get(key), Some(Entry::Ready { .. }))
    }

    /// Clé utilisée par [`Images::get`] pour ce côté en points.
    pub fn key(&self, image: ImageRef, points: f32) -> Key {
        let side = (points * self.ctx.pixels_per_point()).round();
        let side = if side.is_finite() && side >= 1.0 { (side as u32).min(decode::MAX_SIDE) } else { 1 };
        Key { image, fit: Fit::Cover(side), anim: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::ImageHash;
    use std::sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Mutex,
    };

    /// PNG synthétique de `side` pixels, différent selon `seed`.
    fn png(side: u32, seed: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(side, side, |x, y| image::Rgba([seed, (x * 3) as u8, (y * 3) as u8, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
        out.into_inner()
    }

    #[derive(Default)]
    struct Counters {
        fetches: AtomicUsize,
        running: AtomicUsize,
        max_running: AtomicUsize,
    }

    /// Décrémente le nombre de téléchargements en cours, même si la future est annulée.
    struct Leave(Arc<Counters>);

    impl Drop for Leave {
        fn drop(&mut self) {
            self.0.running.fetch_sub(1, SeqCst);
        }
    }

    /// Source locale : compte les téléchargements, peut échouer, et peut
    /// retenir ses réponses jusqu'à ce que le test les libère (porte).
    struct Local {
        n: Arc<Counters>,
        gate: Option<Arc<tokio::sync::Semaphore>>,
        answer: Mutex<Result<(), FetchError>>,
    }

    impl Local {
        fn fetches(&self) -> usize {
            self.n.fetches.load(SeqCst)
        }
        fn answer(&self, a: Result<(), FetchError>) {
            if let Ok(mut s) = self.answer.lock() {
                *s = a;
            }
        }
        /// Laisse passer `n` réponses retenues.
        fn release(&self, n: usize) {
            if let Some(g) = &self.gate {
                g.add_permits(n);
            }
        }
    }

    impl Source for Local {
        fn url(&self, image: &ImageRef, size: u32) -> String {
            format!("local://{image:?}/{size}")
        }
        fn anim_url(&self, image: &ImageRef, size: u32) -> Option<String> {
            match image {
                ImageRef::CustomEmoji { .. } => Some(format!("local://{image:?}/{size}.gif")),
                // Bannière ou avatar animé d'un abonné : une longue boucle.
                ImageRef::Banner { hash, .. } | ImageRef::Avatar { hash, .. } if hash.animated => Some(format!("local://{image:?}/{size}.long.gif")),
                // Plaque animée : un WebM (ou des octets illisibles, pour la plaque « abimee »).
                // Décoration animée : l'APNG d'origine, plus grand que demandé.
                ImageRef::Decoration { asset } if asset.animated() => Some(format!("local://{image:?}/{size}.passthrough")),
                ImageRef::Nameplate { asset } if asset.name().contains("abimee") => Some(format!("local://{image:?}/bad.webm")),
                ImageRef::Nameplate { .. } => Some(format!("local://{image:?}/asset.webm")),
                _ => None,
            }
        }
        fn fetch(&self, url: String) -> FetchFuture {
            self.n.fetches.fetch_add(1, SeqCst);
            let now = self.n.running.fetch_add(1, SeqCst) + 1;
            self.n.max_running.fetch_max(now, SeqCst);
            let leave = Leave(self.n.clone());
            let answer = self.answer.lock().map(|a| a.clone()).unwrap_or(Ok(()));
            let gate = self.gate.clone();
            Box::pin(async move {
                let _leave = leave;
                if let Some(g) = gate
                    && let Ok(p) = g.acquire().await
                {
                    p.forget();
                }
                // L'utilisateur HOSTILE a un avatar qui fait paniquer le décodeur.
                answer.map(|()| if url.ends_with("bad.webm") {
                    // Signature WebM, piste VP9, données qui n'en sont pas : aucune image.
                    crate::video::mkv::write::webm(Some(("V_VP9", 320, 64)), None, &[(1, 0, true, vec![0x55; 64])], 40.0, false)
                } else if url.ends_with(".webm") {
                    // Sans le codec VP8 de Windows, un GIF : les règles du survol sont les mêmes.
                    webm::tests::plate().unwrap_or_else(|| anim::tests::gif_sized(webm::tests::FRAMES as usize, webm::tests::W, webm::tests::H))
                } else if url.ends_with(".passthrough") { anim::tests::gif_sized(3, 288, 288) } else if url.ends_with(".long.gif") { anim::tests::gif_sized(LONG_LOOP, 256, 96) } else if url.ends_with(".gif") { anim::tests::gif(3, 64) } else if url.contains(&format!("user_id: {HOSTILE},")) { decode::PANIC_TRIGGER.to_vec() } else { png(64, url.len() as u8) })
            })
        }
    }

    struct Bench {
        _rt: tokio::runtime::Runtime,
        images: Images,
        source: Arc<Local>,
        wakes: Arc<AtomicUsize>,
    }

    /// `gated` : les réponses n'arrivent que libérées par [`Local::release`].
    fn bench(gated: bool, cfg: Config) -> Bench {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
        let gate = gated.then(|| Arc::new(tokio::sync::Semaphore::new(0)));
        let source = Arc::new(Local { n: Arc::default(), gate, answer: Mutex::new(Ok(())) });
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let wake: crate::net::Wake = Arc::new(move || {
            w.fetch_add(1, SeqCst);
        });
        let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), None, cfg, wake);
        Bench { _rt: rt, images, source, wakes }
    }

    /// Images de la longue boucle servie pour une bannière ou un avatar animé.
    const LONG_LOOP: usize = 90;

    /// Utilisateur dont l'avatar fait paniquer le décodeur (hors des plages des autres tests).
    const HOSTILE: u64 = u64::MAX - 1;

    fn avatar(i: u64) -> ImageRef {
        ImageRef::Avatar { user_id: i, hash: ImageHash::synthetic(i) }
    }

    #[test]
    fn avatar_tint_comes_from_the_decoder_once_the_avatar_arrived() {
        let b = bench(false, Config::default());
        assert_eq!(b.images.avatar_tint(avatar(3)), None);
        frames(&b.images, &[(avatar(3), 32.0)], all_ready);
        assert!(b.images.avatar_tint(avatar(3)).is_some());
    }

    /// Empreinte ThumbHash de référence (coucher de soleil en portrait).
    const SUNSET: [u8; 21] = [0xd5, 0x07, 0x12, 0x1d, 0x04, 0x67, 0x87, 0x8f, 0x77, 0x57, 0x87, 0x48, 0x87, 0x87, 0x97, 0x87, 0x58, 0x78, 0x90, 0x95, 0x08];

    #[test]
    fn blur_texture_is_decoded_once_and_table_is_bounded() {
        let images = Images::disabled(egui::Context::default());
        let first = images.blur(avatar(1), &SUNSET).expect("empreinte valide");
        assert_eq!(images.blur(avatar(1), &SUNSET), Some(first), "la texture est reprise telle quelle");
        assert_eq!(images.inner.borrow().blurs.len(), 1);
        // Empreinte illisible : pas de texture, et on ne la relit pas.
        assert_eq!(images.blur(avatar(2), &SUNSET[..4]), None);
        assert_eq!(images.blur(avatar(2), &SUNSET), None);
        for i in 10..10 + MAX_BLURS as u64 + 5 {
            images.blur(avatar(i), &SUNSET);
        }
        assert!(images.inner.borrow().blurs.len() <= MAX_BLURS);
    }

    /// Fréquence nominale du processeur (MHz) lue dans le registre, pour convertir des cycles.
    #[cfg(windows)]
    fn nominal_mhz() -> Option<f64> {
        windows_registry::LOCAL_MACHINE.open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").ok()?.get_u32("~MHz").ok().map(f64::from)
    }

    #[cfg(not(windows))]
    fn nominal_mhz() -> Option<f64> {
        None
    }

    /// Mesure (docs/mesures.md, lot L95) : coût sur le fil d'interface de `Images::blur` pour
    /// 200 images en attente avec empreinte, en cycles du fil (`QueryThreadCycleTime`) et en
    /// temps d'horloge. Premier appel par image (décodage et envoi de la texture), puis appels
    /// suivants (table seule). À lancer en release :
    /// `cargo test --release --lib -- --ignored blur_cost --nocapture`.
    #[test]
    #[ignore = "mesure : à lancer en release, hors de la suite"]
    fn blur_cost_per_image() {
        use crate::voice::sante::cycles;
        let stats = |name: &str, mut v: Vec<u64>, hz: Option<f64>| {
            v.sort_unstable();
            let (med, p95, max) = (v[v.len() / 2], v[v.len() * 95 / 100], v[v.len() - 1]);
            let ms = |c: u64| hz.map_or(String::from("?"), |h| format!("{:.4}", c as f64 / h * 1000.0));
            println!("{name} : médiane {med} cycles ({} ms), p95 {p95} ({} ms), max {max} ({} ms)", ms(med), ms(p95), ms(max));
        };
        let hz = nominal_mhz().map(|m| m * 1e6);
        println!("fréquence nominale : {hz:?} Hz");
        let images = Images::disabled(egui::Context::default());
        // Chauffe : table, atlas et allocateur.
        for i in 0..20u64 {
            images.blur(avatar(1_000_000 + i), &SUNSET);
        }
        let (mut first, mut again, mut first_ns, mut again_ns) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in 0..200u64 {
            let (c0, t0) = (cycles(), Instant::now());
            let got = images.blur(avatar(i), &SUNSET);
            let (c1, t1) = (cycles(), t0.elapsed());
            assert!(got.is_some());
            first.push(c1 - c0);
            first_ns.push(t1.as_nanos() as u64);
        }
        for i in 0..200u64 {
            let (c0, t0) = (cycles(), Instant::now());
            let got = images.blur(avatar(i), &SUNSET);
            let (c1, t1) = (cycles(), t0.elapsed());
            assert!(got.is_some());
            again.push(c1 - c0);
            again_ns.push(t1.as_nanos() as u64);
        }
        stats("premier appel (200 images nouvelles)", first, hz);
        stats("appels suivants (table seule)", again, hz);
        // Horloge : en nanosecondes (1 GHz fictif pour réutiliser l'affichage).
        stats("horloge, premier appel (ns)", first_ns, Some(1e9));
        stats("horloge, appels suivants (ns)", again_ns, Some(1e9));
    }

    /// Attend (sans rien dessiner) que `cond` soit vrai.
    fn until(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !cond() {
            assert!(Instant::now() < deadline, "délai dépassé : {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Une image où `refs` sont affichées.
    fn frame(images: &Images, refs: &[(ImageRef, f32)]) -> Vec<Image> {
        images.begin_frame();
        let got = refs.iter().map(|(r, side)| images.get(*r, *side)).collect();
        images.end_frame();
        got
    }

    /// Images successives où `refs` sont affichées, jusqu'à ce que `done` soit vrai.
    fn frames(images: &Images, refs: &[(ImageRef, f32)], done: impl Fn(&[Image]) -> bool) -> Vec<Image> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let got = frame(images, refs);
            if done(&got) {
                return got;
            }
            assert!(Instant::now() < deadline, "délai dépassé : {got:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn all_ready(got: &[Image]) -> bool {
        got.iter().all(|i| matches!(i, Image::Ready(_)))
    }

    /// La clé du disque ignore la signature d'une pièce jointe : la même image
    /// resservie avec une autre signature (`ex`, `is`, `hm`) est lue sur le
    /// disque, sans nouveau téléchargement (le worker passe par `cache_key`).
    #[test]
    fn renewed_signature_is_served_by_disk() {
        struct Signed {
            sig: &'static str,
            fetches: AtomicUsize,
        }
        impl Source for Signed {
            fn url(&self, _: &ImageRef, _: u32) -> String {
                String::new()
            }
            fn still_url(&self, _: &str, width: u32, height: u32) -> String {
                let s = self.sig;
                format!("https://cdn.discordapp.com/attachments/1/2/photo.png?ex={s}&is={s}&hm={s}&width={width}&height={height}")
            }
            fn fetch(&self, _: String) -> FetchFuture {
                self.fetches.fetch_add(1, SeqCst);
                Box::pin(async { Ok(png(64, 1)) })
            }
        }
        let dir = std::env::temp_dir().join(format!("ferrocord-signature-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photo = ImageRef::Media { owner: 9, slot: 0, rev: 0 };
        let mut fetched = Vec::new();
        for sig in ["aaa", "bbb"] {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
            let source = Arc::new(Signed { sig, fetches: AtomicUsize::new(0) });
            let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), Some(DiskConfig::new(dir.clone())), Config::default(), Arc::new(|| {}));
            images.set_account(Some(5));
            until("image prête", || {
                images.begin_frame();
                let got = images.get_media(photo, "https://cdn.discordapp.com/attachments/1/2/photo.png", egui::vec2(64.0, 64.0));
                images.end_frame();
                matches!(got, Image::Ready(_))
            });
            fetched.push(source.fetches.load(SeqCst));
        }
        assert_eq!(fetched, [1, 0], "la seconde signature est servie par le disque");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Partie D : une vignette est demandée sans perte de qualité et par
    /// paliers ; la texture garde la taille exacte de l'écran.
    #[test]
    fn media_is_asked_lossless_and_by_steps() {
        struct Stills(Mutex<Vec<String>>);
        impl Source for Stills {
            fn url(&self, _: &ImageRef, _: u32) -> String {
                String::new()
            }
            fn still_url(&self, url: &str, width: u32, height: u32) -> String {
                let u = cdn::still_url(url, width, height);
                if let Ok(mut v) = self.0.lock() {
                    v.push(u.clone());
                }
                u
            }
            fn fetch(&self, _: String) -> FetchFuture {
                Box::pin(async { Ok(png(64, 1)) })
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
        let source = Arc::new(Stills(Mutex::new(Vec::new())));
        let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), None, Config::default(), Arc::new(|| {}));
        let photo = "https://media.discordapp.net/attachments/1/2/photo.jpg?ex=0a&is=0b&hm=0c";
        let image = |slot| ImageRef::Media { owner: 77, slot, rev: 0 };
        // Proportion 16:10, de 641 à 704 pixels de large : un seul palier (704).
        for (slot, width) in (641..=704u32).enumerate() {
            images.get_media(image(slot as u16), photo, egui::vec2(width as f32, (width as f32 / 1.6).round()));
        }
        let asked = source.0.lock().map(|v| v.clone()).unwrap_or_default();
        assert_eq!(asked.len(), 64);
        let mut distinct = asked.clone();
        distinct.sort();
        distinct.dedup();
        assert!(distinct.len() <= 2, "64 largeurs, un palier (hauteur à un pixel près) : {distinct:?}");
        for u in &distinct {
            assert!(u.starts_with(photo) && u.contains("&width=704&height=44") && u.ends_with("&format=webp&quality=lossless"), "{u}");
        }
        // La clé (taille de la texture) reste celle de l'écran, au pixel près.
        assert_eq!(images.media_key(image(0), egui::vec2(688.0, 430.0)).fit, Fit::Contain(688, 430));
    }

    /// Animation (lot A6) : chargée seulement quand elle joue, image fixe
    /// sinon ; un réveil programmé à l'échéance de l'image suivante pendant
    /// qu'elle est affichée et jouée, aucun sinon.
    #[test]
    fn animations_play_only_when_shown_and_asked() {
        let b = bench(false, Config::default());
        let emoji = ImageRef::CustomEmoji { id: 7 };
        let moving = |play: bool| {
            b.images.begin_frame();
            let got = b.images.get_moving(emoji, 32.0, play);
            let wake = b.images.inner.borrow().next_wake;
            b.images.end_frame();
            (got, wake)
        };
        // Sans jouer : l'image fixe seulement, aucun réveil.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !matches!(moving(false), (Image::Ready(_), None)) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((b.source.fetches(), b.images.stats().textures), (1, 1));
        // Jouée : l'animation est chargée (GIF de 3 images de 50 ms), l'image fixe sert d'attente.
        loop {
            let (got, wake) = moving(true);
            assert!(matches!(got, Image::Ready(_)), "l'image fixe en attendant : {got:?}");
            if wake.is_some() {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(b.source.fetches(), 2);
        let akey = Key { anim: true, ..b.images.key(emoji, 32.0) };
        let shown = || match b.images.inner.borrow().entries.get(&akey) {
            Some(Entry::Anim { player, frames, .. }) => (player.shown, frames.len()),
            _ => panic!("animation absente"),
        };
        assert_eq!(shown(), (0, 3));
        std::thread::sleep(Duration::from_millis(60));
        let (_, wake) = moving(true);
        assert!(wake.is_some());
        assert_eq!(shown().0, 1, "image suivante après son délai");
        // Plus jouée : retour à la première image, aucun réveil.
        assert!(matches!(moving(false), (Image::Ready(_), None)));
        assert_eq!(shown().0, 0);
        // Au repos, elle n'est plus tenue pour affichée : ses images peuvent être libérées.
        moving(false);
        let inner = b.images.inner.borrow();
        match inner.entries.get(&akey) {
            Some(Entry::Anim { last_frame, .. }) => assert!(*last_frame < inner.frame, "animation au repos encore épinglée"),
            _ => panic!("animation absente"),
        }
        drop(inner);
        // Pas affichée du tout : rien non plus.
        b.images.begin_frame();
        b.images.end_frame();
        assert_eq!(b.images.inner.borrow().next_wake, None);
        let bytes_per_frame = 32 * 32 * 4;
        assert!(b.images.stats().bytes >= 4 * bytes_per_frame, "toutes les images comptées : {:?}", b.images.stats());
    }

    /// Profil complet d'un abonné (retour d'utilisation) : sa bannière et son
    /// avatar animés, longs, pèsent à eux deux plus que le plafond du cache.
    /// Tant qu'ils sont à l'écran, rien de ce qui est affiché n'est libéré :
    /// sinon les textures affichées partaient au début de chaque image, puis
    /// étaient redemandées (bannière vide, clignotement, rechargement sans fin).
    #[test]
    fn shown_animations_are_never_evicted() {
        // Plafond abaissé : les animations, ramenées à un budget plus petit par le
        // plan de décodage, tiennent sinon dans les 16 Mio par défaut.
        let b = bench(false, Config { memory: MemoryConfig { max_bytes: 8 << 20, ..MemoryConfig::default() }, ..Config::default() });
        let moving = |seed: u64| {
            let mut h = ImageHash::synthetic(seed);
            h.animated = true;
            h
        };
        let banner = ImageRef::Banner { user_id: 1, hash: moving(1) };
        let face = ImageRef::Avatar { user_id: 1, hash: moving(2) };
        let show = || {
            b.images.begin_frame();
            let mut got = vec![b.images.get_fill_moving(banner, 600.0, 210.0, 17.0 / 6.0, true), b.images.get_moving_still_first(face, 160.0, true)];
            got.extend((10..40).map(|i| b.images.get(avatar(i), 40.0)));
            b.images.end_frame();
            got
        };
        let anims = || b.images.inner.borrow().entries.values().filter(|e| matches!(e, Entry::Anim { .. })).count();
        let deadline = Instant::now() + Duration::from_secs(120);
        // Jusqu'à ce que les deux animations soient arrivées (pas forcément
        // ensemble : c'est justement ce qui manquait).
        let mut arrived = HashSet::new();
        loop {
            let got = show();
            arrived.extend(b.images.inner.borrow().entries.iter().filter(|(_, e)| matches!(e, Entry::Anim { .. })).map(|(k, _)| k.image));
            if arrived.len() == 2 && all_ready(&got) {
                break;
            }
            assert!(Instant::now() < deadline, "animations jamais arrivées : {arrived:?}, {:?}", b.images.stats());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(anims(), 2, "la première arrivée a été libérée à l'arrivée de la seconde");
        assert!(b.images.stats().bytes > b.images.memory.max_bytes, "le cas visé : l'écran dépasse le plafond ({:?})", b.images.stats());
        let fetched = b.source.fetches();
        for n in 0..30 {
            let got = show();
            assert!(all_ready(&got), "image {n} : une texture affichée a été libérée ({got:?})");
            assert_eq!(anims(), 2, "image {n} : une animation affichée a été libérée");
        }
        assert_eq!(b.source.fetches(), fetched, "rien n'est rechargé");
        // Profil fermé : le plafond reprend ses droits.
        for _ in 0..3 {
            b.images.begin_frame();
            b.images.end_frame();
        }
        assert!(b.images.stats().bytes <= b.images.memory.max_bytes, "{:?}", b.images.stats());
    }

    /// Deux animations de 12 Mio à l'écran (plus que le plafond à elles
    /// seules) : les images fixes qui viennent de quitter l'écran restent en
    /// mémoire, dans la réserve ; avant, elles étaient libérées à l'image
    /// suivante, puis relues et redécodées au défilement de retour.
    #[test]
    fn evict_keeps_a_reserve_when_the_screen_alone_exceeds_the_cap() {
        let images = Images::disabled(egui::Context::default());
        let max = images.memory.max_bytes;
        let tex = || images.ctx.load_texture("essai", egui::ColorImage::filled([1, 1], egui::Color32::WHITE), TextureOptions::LINEAR);
        let base = Instant::now();
        let mut inner = images.inner.borrow_mut();
        inner.frame = 10;
        let add = |inner: &mut Inner, id: u64, bytes: usize, frame: u64, age: u64| {
            let key = Key { image: avatar(id), fit: Fit::Cover(64), anim: false };
            inner.entries.insert(key, Entry::Ready { tex: tex(), bytes, last_frame: frame, last_used: base + Duration::from_millis(age) });
            inner.bytes += bytes;
            key
        };
        // À l'écran : deux animations de 12 Mio.
        let shown = [add(&mut inner, 1, 12 << 20, 10, 0), add(&mut inner, 2, 12 << 20, 10, 0)];
        // Six images fixes de 1 Mio sorties de l'écran à l'image précédente, de la plus vieille à la plus récente.
        let stills: Vec<Key> = (0..6).map(|i| add(&mut inner, 10 + i, 1 << 20, 9, i)).collect();
        assert!(inner.bytes > max);
        images.evict(&mut inner, 10);
        for k in &shown {
            assert!(inner.entries.contains_key(k), "ce qui est à l'écran reste");
        }
        let kept: Vec<bool> = stills.iter().map(|k| inner.entries.contains_key(k)).collect();
        assert_eq!(kept, [false, false, true, true, true, true], "la réserve de 4 Mio garde les plus récentes, le reste part");
        assert_eq!(inner.bytes, (24 + 4) << 20);
        // L'écran tient dans le plafond : la règle d'avant (tout ce qui est évictable part jusqu'à 90 %).
        inner.entries.clear();
        inner.bytes = 0;
        let big = add(&mut inner, 1, 8 << 20, 10, 0);
        let olds: Vec<Key> = (0..4).map(|i| add(&mut inner, 10 + i, 4 << 20, 9, i)).collect();
        images.evict(&mut inner, 10);
        assert!(inner.entries.contains_key(&big) && inner.bytes <= max / 10 * 9, "{}", inner.bytes);
        assert!(!inner.entries.contains_key(&olds[0]), "la plus ancienne est partie");
        // Un seul long GIF (12 Mio) et 3 Mio d'images fixes à l'écran : 15 Mio sur 16,
        // sous le plafond mais au-dessus de la cible. La réserve joue aussi.
        inner.entries.clear();
        inner.bytes = 0;
        let anim = add(&mut inner, 1, 12 << 20, 10, 0);
        let fixed: Vec<Key> = (0..3).map(|i| add(&mut inner, 20 + i, 1 << 20, 10, 0)).collect();
        let stills: Vec<Key> = (0..6).map(|i| add(&mut inner, 30 + i, 1 << 20, 9, i)).collect();
        assert!(inner.bytes > max && 15 << 20 > max / 10 * 9 && 15 << 20 <= max);
        images.evict(&mut inner, 10);
        assert!(inner.entries.contains_key(&anim) && fixed.iter().all(|k| inner.entries.contains_key(k)), "ce qui est à l'écran reste");
        let kept: Vec<bool> = stills.iter().map(|k| inner.entries.contains_key(k)).collect();
        assert_eq!(kept, [false, false, true, true, true, true], "les images sorties de l'écran restent dans les 4 Mio");
        // Rien d'évictable au-delà de la réserve : le parcours sort tôt et ne change rien.
        let before = inner.bytes;
        images.evict(&mut inner, 10);
        assert_eq!(inner.bytes, before);
    }

    /// GIF joint : au repos (fenêtre inactive), l'animation chargée montre sa
    /// première image et l'image fixe n'est pas demandée ; l'animation est
    /// demandée à la taille au palier, la même adresse que l'image fixe.
    #[test]
    fn resting_attachment_gif_does_not_ask_for_its_still() {
        struct Gifs(Mutex<Vec<String>>);
        impl Source for Gifs {
            fn url(&self, _: &ImageRef, _: u32) -> String {
                String::new()
            }
            fn fetch(&self, url: String) -> FetchFuture {
                if let Ok(mut v) = self.0.lock() {
                    v.push(url);
                }
                Box::pin(async { Ok(anim::tests::gif(3, 64)) })
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
        let source = Arc::new(Gifs(Mutex::new(Vec::new())));
        let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), None, Config::default(), Arc::new(|| {}));
        let photo = "https://media.discordapp.net/attachments/1/2/a.gif?ex=0a&is=0b&hm=0c";
        let image = ImageRef::Media { owner: 5, slot: 0, rev: 0 };
        let size = egui::vec2(60.0, 60.0);
        let show = |play: bool| {
            images.begin_frame();
            let got = images.get_media_moving(image, photo, size, play, anim::MAX_ANIM_BYTES);
            images.end_frame();
            got
        };
        until("animation chargée", || matches!(show(true), Image::Ready(_)));
        let asked = || source.0.lock().map(|v| v.clone()).unwrap_or_default();
        let (sw, sh) = cdn::stepped(60, 60, decode::MAX_SIDE);
        assert_eq!(asked(), [cdn::still_url(photo, sw, sh)], "une seule adresse, au palier");
        // Fenêtre inactive : l'animation montre sa première image, rien n'est redemandé.
        for _ in 0..20 {
            assert!(matches!(show(false), Image::Ready(_)));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(asked().len(), 1, "aucun second téléchargement");
        assert_eq!(images.stats().pending, 0, "aucune demande de l'image fixe");
        assert_eq!(images.stats().textures, 1);
    }

    /// Source d'un GIF de Tenor : la vignette (PNG) et le MP4 (`clip`), dont
    /// `mp4` donne les octets ; compte ce qui est demandé.
    struct Tenor {
        mp4: Vec<u8>,
        asked: Mutex<Vec<String>>,
    }

    impl Source for Tenor {
        fn url(&self, _: &ImageRef, _: u32) -> String {
            String::new()
        }
        fn fetch(&self, url: String) -> FetchFuture {
            let body = if url.contains("/clip.mp4") { self.mp4.clone() } else { png(64, 1) };
            if let Ok(mut v) = self.asked.lock() {
                v.push(url);
            }
            Box::pin(async move { Ok(body) })
        }
    }

    const TENOR_STILL: &str = "https://media.discordapp.net/external/sig/https/media.tenor.com/vue.png";
    const TENOR_CLIP: &str = "https://media.discordapp.net/external/sig/https/media.tenor.com/clip.mp4";

    /// Session d'essai d'un GIF de Tenor : `run` reçoit les images, une
    /// fonction qui montre l'image (animée ou non) et ce qui a été demandé au réseau.
    fn tenor_session(mp4: Vec<u8>, size: egui::Vec2, run: impl FnOnce(&Images, &dyn Fn(bool) -> Image, &dyn Fn() -> Vec<String>)) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
        let source = Arc::new(Tenor { mp4, asked: Mutex::new(Vec::new()) });
        let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), None, Config::default(), Arc::new(|| {}));
        let image = ImageRef::Media { owner: 6, slot: 0, rev: 0 };
        let show = |play: bool| {
            images.begin_frame();
            let got = images.get_clip_moving(image, TENOR_STILL, TENOR_CLIP, size, play, anim::BUDGET_THREAD);
            images.end_frame();
            got
        };
        let asked = || source.asked.lock().map(|v| v.clone()).unwrap_or_default();
        run(&images, &show, &asked);
    }

    fn tenor_anim_key(images: &Images, size: egui::Vec2) -> Key {
        Key { anim: true, ..images.media_key(ImageRef::Media { owner: 6, slot: 0, rev: 0 }, size) }
    }

    /// GIF de Tenor : la vignette tient la place, le MP4 est demandé tel quel
    /// (jamais redimensionné) seulement quand l'animation joue, et ses 30
    /// images deviennent l'animation (essai sauté sans encodeur H.264).
    #[test]
    fn tenor_clip_plays_by_itself_and_stays_still_at_rest() {
        let Some(mp4) = mp4::tests::synthetic(30) else { return };
        let size = egui::vec2(80.0, 48.0);
        tenor_session(mp4, size, |images, show, asked| {
            // Animations coupées : la vignette seule, le MP4 n'est pas demandé.
            until("vignette", || matches!(show(false), Image::Ready(_)));
            assert!(asked().iter().all(|u| !u.contains("clip.mp4")), "{:?}", asked());
            until("animation chargée", || {
                show(true);
                matches!(images.inner.borrow().entries.get(&tenor_anim_key(images, size)), Some(Entry::Anim { .. }))
            });
            let n = match images.inner.borrow().entries.get(&tenor_anim_key(images, size)) {
                Some(Entry::Anim { frames, .. }) => frames.len(),
                _ => 0,
            };
            assert_eq!(n, 30);
            let clips: Vec<String> = asked().into_iter().filter(|u| u.contains("clip.mp4")).collect();
            assert_eq!(clips, [TENOR_CLIP], "le MP4, tel quel et une seule fois");
        });
    }

    /// MP4 illisible (ou décodeur H.264 absent) : la vignette reste, et le MP4
    /// n'est jamais redemandé.
    #[test]
    fn tenor_clip_that_fails_keeps_the_still_without_asking_again() {
        let junk = mp4::tests::with_header(b"isom", &[0x55; 512]);
        let size = egui::vec2(80.0, 48.0);
        tenor_session(junk, size, |images, show, asked| {
            // L'échec du MP4 peut précéder la fin du chargement de la vignette
            // (machine chargée) : on attend les deux.
            until("animation échouée, vignette prête", || {
                let still = matches!(show(true), Image::Ready(_));
                still && matches!(images.inner.borrow().entries.get(&tenor_anim_key(images, size)), Some(Entry::Failed { .. }))
            });
            for _ in 0..40 {
                assert!(matches!(show(true), Image::Ready(_)), "la vignette tient la place");
                std::thread::sleep(Duration::from_millis(2));
            }
            let clips = asked().iter().filter(|u| u.contains("clip.mp4")).count();
            assert_eq!(clips, 1, "{:?}", asked());
        });
    }

    /// Couches d'un effet de profil : ouvrir, fermer puis rouvrir la même
    /// carte ne télécharge chaque couche qu'une fois (mémoire), et une autre
    /// session la relit sur le disque.
    #[test]
    fn fetch_cached_downloads_once_then_serves_memory_and_disk() {
        struct Counting(AtomicUsize);
        impl Source for Counting {
            fn url(&self, _: &ImageRef, _: u32) -> String {
                String::new()
            }
            fn fetch(&self, _: String) -> FetchFuture {
                self.0.fetch_add(1, SeqCst);
                Box::pin(async { Ok(png(64, 3)) })
            }
        }
        let dir = std::env::temp_dir().join(format!("ferrocord-raw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let url = "https://cdn.discordapp.com/assets/profile-effects/x/layer.png";
        let session = || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
            let source = Arc::new(Counting(AtomicUsize::new(0)));
            let images = Images::start(egui::Context::default(), rt.handle(), source.clone(), Some(DiskConfig::new(dir.clone())), Config::default(), Arc::new(|| {}));
            (rt, source, images)
        };
        let get = |images: &Images| {
            let (tx, rx) = mpsc::channel();
            assert!(images.fetch_cached(url.to_string(), move |r| {
                let _ = tx.send(r);
            }));
            rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|e| panic!("{e}")).unwrap_or_else(|e| panic!("{e:?}"))
        };
        let (_rt, source, images) = session();
        let first = get(&images);
        assert_eq!(source.0.load(SeqCst), 1);
        // « Fermée puis rouverte » : la mémoire répond, sans téléchargement.
        assert_eq!(get(&images), first);
        assert_eq!(source.0.load(SeqCst), 1);
        // Autre session (mémoire vide) : le disque répond, une fois l'écriture de fond faite.
        until("fichier écrit sur le disque", || std::fs::read_dir(dir.join(disk::COMMON_DIR)).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "img"))));
        let (_rt2, source2, images2) = session();
        assert_eq!(get(&images2), first);
        assert_eq!(source2.0.load(SeqCst), 0, "relu sur le disque");
        // Désactivé : refusé.
        assert!(!Images::disabled(egui::Context::default()).fetch_cached(url.to_string(), |_| {}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mémoire des fichiers récents : bornée à 16 Mio, expirée après cinq minutes.
    #[test]
    fn raw_cache_is_bounded_and_expires() {
        let mut c = RawCache::default();
        let now = Instant::now();
        let file = |n: usize| -> Arc<[u8]> { vec![0u8; n].into() };
        c.put("a".into(), file(8 << 20), now);
        c.put("b".into(), file(8 << 20), now);
        c.put("c".into(), file(8 << 20), now);
        assert!(c.get("a", now).is_none() && c.get("b", now).is_some() && c.get("c", now).is_some(), "les deux derniers effets");
        assert!(c.bytes <= RAW_KEEP_BYTES);
        assert!(c.get("c", now + RAW_KEEP_FOR + Duration::from_secs(1)).is_none(), "expiré");
        assert_eq!(c.bytes, 0);
    }

    /// L'APNG d'une décoration est servi tel quel (288 px pour 96 demandés) :
    /// la carte l'accepte comme le profil complet, au lieu de le refuser.
    #[test]
    fn passthrough_decoration_animates_in_the_card() {
        let b = bench(false, Config::default());
        let deco = ImageRef::Decoration { asset: crate::state::cosmetics::Asset::decoration("a_dec0123").unwrap_or_else(|| panic!("empreinte")) };
        let akey = Key { image: deco, fit: Fit::Cover(96), anim: true };
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            b.images.begin_frame();
            b.images.get_moving_still_first(deco, 96.0, true);
            b.images.end_frame();
            assert_eq!(b.images.stats().failed, 0, "animation de décoration refusée");
            if let Some(Entry::Anim { frames, .. }) = b.images.inner.borrow().entries.get(&akey) {
                assert_eq!(frames.len(), 3);
                assert!(frames.iter().all(|f| f.size == [96, 96]), "images réduites à la taille d'affichage");
                break;
            }
            assert!(Instant::now() < deadline, "animation jamais arrivée : {:?}", b.images.stats());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn decoration_animation_side_has_a_floor() {
        let deco = ImageRef::Decoration { asset: crate::state::cosmetics::Asset::decoration("a_dec0123").unwrap_or_else(|| panic!("empreinte")) };
        assert_eq!(anim_accepted_side(&deco, 128), 512);
        assert_eq!(anim_accepted_side(&deco, 512), 1024, "le plancher n'abaisse rien");
        let mut h = ImageHash::synthetic(1);
        h.animated = true;
        assert_eq!(anim_accepted_side(&ImageRef::Avatar { user_id: 1, hash: h }, 128), 256);
        assert_eq!(anim_accepted_side(&ImageRef::CustomEmoji { id: 7 }, 128), 256);
    }

    fn plate(name: &str) -> ImageRef {
        let asset = crate::state::cosmetics::Asset::path(&format!("nameplates/essai/{name}/")).unwrap_or_else(|| panic!("chemin"));
        ImageRef::Nameplate { asset }
    }

    /// Compte les redessins demandés à egui par le cache d'images.
    fn repaints(images: &Images) -> Arc<AtomicUsize> {
        let n = Arc::new(AtomicUsize::new(0));
        let counter = n.clone();
        images.ctx.set_request_repaint_callback(move |_| {
            counter.fetch_add(1, SeqCst);
        });
        n
    }

    /// Plaque animée (lot plaques) : au repos, l'image fixe seule, sans
    /// téléchargement du WebM ni aucun redessin demandé, quel que soit le
    /// nombre d'images dessinées ; sous le pointeur, le WebM est chargé une
    /// fois, puis l'animation avance et demande l'image suivante ; le
    /// pointeur parti, retour à l'image fixe et au silence.
    #[test]
    fn nameplates_move_only_under_the_pointer() {
        // Fabriquée d'avance (encodeur VP8 de Windows), hors des fils de l'ordonnanceur.
        let real = webm::tests::plate().is_some();
        if !real {
            eprintln!("VP8 de Windows absent : plaque servie en GIF (mêmes règles de survol)");
        }
        let b = bench(false, Config::default());
        let asked = repaints(&b.images);
        let plate = plate("plaque");
        let show = |hovered: bool| {
            b.images.begin_frame();
            let got = b.images.get_fill_hover(plate, 224.0, 42.0, 16.0 / 3.0, hovered);
            let wake = b.images.inner.borrow().next_wake;
            b.images.end_frame();
            (got, wake)
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        // Pas de survol : l'image fixe, et rien d'autre.
        let still = loop {
            if let (Image::Ready(id), wake) = show(false) {
                assert_eq!(wake, None);
                break id;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        for _ in 0..30 {
            assert_eq!(show(false), (Image::Ready(still), None));
        }
        assert_eq!((b.source.fetches(), b.images.stats().textures), (1, 1), "le WebM n'est pas chargé au repos");
        assert_eq!(asked.load(SeqCst), 0, "aucun redessin demandé au repos");
        // Survol : l'image fixe tient la place pendant le chargement, puis l'animation joue.
        loop {
            let (got, wake) = show(true);
            assert!(matches!(got, Image::Ready(_)), "jamais de trou : {got:?}");
            if wake.is_some() {
                assert_ne!(got, Image::Ready(still), "la texture de l'animation");
                break;
            }
            assert_eq!(got, Image::Ready(still), "l'image fixe en attendant");
            assert!(Instant::now() < deadline, "animation jamais arrivée : {:?}", b.images.stats());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(b.source.fetches(), 2);
        assert!(asked.load(SeqCst) >= 1, "l'image suivante est demandée pendant le survol");
        let player = || {
            let inner = b.images.inner.borrow();
            let found = inner.entries.iter().find_map(|(k, e)| match e {
                Entry::Anim { player, frames, bytes, .. } if k.image == plate => Some((player.shown, frames.len(), *bytes, frames[0].size)),
                _ => None,
            });
            found.unwrap_or_else(|| panic!("animation absente"))
        };
        let (shown, count, bytes, size) = player();
        assert_eq!((shown, count), (0, webm::tests::FRAMES as usize));
        assert_eq!(size, [224, 42], "décodée à la taille d'affichage");
        assert!(bytes <= webm::MAX_BYTES && bytes <= b.images.memory.max_bytes, "{bytes}");
        std::thread::sleep(Duration::from_millis(70));
        let (got, wake) = show(true);
        assert!(wake.is_some() && got != Image::Ready(still));
        assert!(player().0 >= 1, "l'animation a avancé");
        // Le pointeur s'en va : image fixe, animation remise au début, plus aucun réveil.
        let before = asked.load(SeqCst);
        for _ in 0..30 {
            assert_eq!(show(false), (Image::Ready(still), None));
        }
        assert_eq!(player().0, 0);
        assert_eq!(asked.load(SeqCst), before, "aucun redessin demandé après le survol");
        // Il revient : l'animation en mémoire repart, sans rien recharger.
        assert!(show(true).1.is_some());
        assert_eq!(b.source.fetches(), 2);
    }

    /// Plaque dont le WebM est illisible (ou décodeur VP9 absent) : l'image
    /// fixe reste, sans erreur visible, et le fichier n'est demandé qu'une fois.
    #[test]
    fn unreadable_nameplate_keeps_the_still() {
        let b = bench(false, Config::default());
        let plate = plate("abimee");
        let show = |hovered: bool| {
            b.images.begin_frame();
            let got = b.images.get_fill_hover(plate, 224.0, 42.0, 16.0 / 3.0, hovered);
            let wake = b.images.inner.borrow().next_wake;
            b.images.end_frame();
            (got, wake)
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let still = loop {
            if let (Image::Ready(id), _) = show(false) {
                break id;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        while b.images.stats().failed == 0 {
            assert_eq!(show(true), (Image::Ready(still), None));
            assert!(Instant::now() < deadline, "échec jamais rapporté : {:?}", b.images.stats());
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..50 {
            assert_eq!(show(true), (Image::Ready(still), None), "image fixe, aucun réveil");
        }
        assert_eq!(b.source.fetches(), 2, "une seule tentative");
        assert_eq!(b.images.stats(), Stats { bytes: 224 * 42 * 4, textures: 1, pending: 0, failed: 1 });
    }

    #[test]
    fn same_image_is_fetched_once() {
        let b = bench(true, Config::default());
        // 40 et 48 points : même taille CDN (64), deux tailles de texture.
        let refs = [(avatar(1), 40.0), (avatar(1), 40.0), (avatar(1), 48.0)];
        frame(&b.images, &refs);
        // Réponse retenue : les trois demandes sont arrivées avant elle.
        until("téléchargement lancé", || b.source.fetches() == 1);
        b.source.release(10);
        frames(&b.images, &refs, all_ready);
        assert_eq!(b.source.fetches(), 1, "un seul téléchargement");
        assert_eq!(b.images.stats().textures, 2);
    }

    #[test]
    fn concurrency_is_bounded() {
        let cfg = Config { worker: WorkerConfig { concurrency: 3, ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(true, cfg);
        let refs: Vec<(ImageRef, f32)> = (0..30).map(|i| (avatar(i), 32.0)).collect();
        frame(&b.images, &refs);
        until("trois téléchargements", || b.source.fetches() == 3);
        b.source.release(100);
        frames(&b.images, &refs, all_ready);
        assert_eq!(b.source.fetches(), 30);
        assert_eq!(b.source.n.max_running.load(SeqCst), 3, "jamais plus de trois à la fois");
    }

    #[test]
    fn not_found_is_remembered() {
        let b = bench(false, Config::default());
        b.source.answer(Err(FetchError::NotFound));
        frames(&b.images, &[(avatar(1), 32.0)], |g| g[0] == Image::Failed);
        // Redemandé longtemps : jamais retéléchargé.
        for _ in 0..50 {
            frames(&b.images, &[(avatar(1), 32.0)], |g| g[0] == Image::Failed);
        }
        // Autre taille de texture, même adresse : refus immédiat, sans requête.
        frames(&b.images, &[(avatar(1), 31.0)], |g| g[0] == Image::Failed);
        assert_eq!(b.source.fetches(), 1);
    }

    /// Erreur réseau : aucune requête pendant l'attente, quel que soit le
    /// nombre d'images dessinées ni l'avis de l'interface. Sans délai réel :
    /// une attente d'une heure, que l'interface croit échue.
    #[test]
    fn network_errors_back_off() {
        let cfg = Config { worker: WorkerConfig { retry_base: Duration::from_secs(3600), ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(false, cfg);
        b.source.answer(Err(FetchError::Network("coupure".into())));
        frames(&b.images, &[(avatar(1), 32.0)], |g| g[0] == Image::Failed);
        for _ in 0..50 {
            assert_eq!(frame(&b.images, &[(avatar(1), 32.0)]), vec![Image::Failed]);
        }
        assert_eq!(b.source.fetches(), 1);
        // L'interface redemande (attente échue de son côté) : l'ordonnanceur
        // répond sans requête, son attente à lui court toujours.
        for e in b.images.inner.borrow_mut().entries.values_mut() {
            if let Entry::Failed { retry_at, .. } = e {
                *retry_at = Some(Instant::now());
            }
        }
        assert_eq!(frame(&b.images, &[(avatar(1), 32.0)]), vec![Image::Pending]);
        frames(&b.images, &[(avatar(1), 32.0)], |g| g[0] == Image::Failed);
        assert_eq!(b.source.fetches(), 1);
    }

    /// Le réseau revient pendant une attente d'une heure : l'image est
    /// redemandée tout de suite, côté interface comme côté ordonnanceur.
    #[test]
    fn the_network_coming_back_retries_failed_images_at_once() {
        let cfg = Config { worker: WorkerConfig { retry_base: Duration::from_secs(3600), ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(false, cfg);
        b.source.answer(Err(FetchError::Network("coupure".into())));
        frames(&b.images, &[(avatar(1), 32.0)], |g| g[0] == Image::Failed);
        assert_eq!(b.source.fetches(), 1);
        assert_eq!(frame(&b.images, &[(avatar(1), 32.0)]), vec![Image::Failed], "en attente");
        // Le signal du système, sans réveiller les autres bancs d'essai (il est global).
        if let Some(tx) = &b.images.tx {
            Images::network_back(tx, &b.images.net_back);
        }
        b.source.answer(Ok(()));
        frames(&b.images, &[(avatar(1), 32.0)], all_ready);
        assert_eq!(b.source.fetches(), 2);
    }

    /// Attente échue (ici nulle) : l'image est redemandée au dessin suivant,
    /// sans réveil programmé, et se charge.
    #[test]
    fn network_errors_are_retried_when_due() {
        let cfg = Config { worker: WorkerConfig { retry_base: Duration::ZERO, ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(true, cfg);
        b.source.answer(Err(FetchError::Network("coupure".into())));
        frame(&b.images, &[(avatar(1), 32.0)]);
        until("premier téléchargement", || b.source.fetches() == 1);
        b.source.release(1);
        // Échec rapporté, et aucune image dessinée depuis : rien n'est redemandé.
        until("échec rapporté", || b.images.worker_stats().replies == 1);
        assert_eq!(b.source.fetches(), 1);
        b.source.answer(Ok(()));
        b.source.release(10);
        frames(&b.images, &[(avatar(1), 32.0)], all_ready);
        assert_eq!(b.source.fetches(), 2);
    }

    /// L'attente double à chaque erreur, plafonnée, et s'efface à la réussite.
    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let (base, max) = (Duration::from_secs(5), Duration::from_secs(600));
        let mut m = worker::Memo::new(100, max);
        let t0 = tokio::time::Instant::now();
        let waits: Vec<u64> = (0..10).map(|_| m.failed("u".into(), t0, base, max).as_secs()).collect();
        assert_eq!(waits, vec![5, 10, 20, 40, 80, 160, 320, 600, 600, 600]);
        assert_eq!(m.waiting("u", t0), Some(max));
        assert_eq!(m.waiting("u", t0 + max), None, "échue");
        m.succeeded("u");
        assert_eq!(m.failed("u".into(), t0, base, max), base, "remise à zéro");
    }

    /// Retour du réseau : les attentes après erreur réseau sont oubliées, pas
    /// les adresses disparues.
    #[test]
    fn network_back_forgets_backoff_but_not_gone() {
        let (base, max) = (Duration::from_secs(5), Duration::from_secs(600));
        let mut m = worker::Memo::new(100, max);
        let t0 = tokio::time::Instant::now();
        m.failed("u".into(), t0, base, max);
        m.mark_gone("morte".into());
        assert_eq!(m.waiting("u", t0), Some(base));
        m.network_back();
        assert_eq!(m.waiting("u", t0), None);
        assert!(m.is_gone("morte"));
        assert_eq!(m.failed("u".into(), t0, base, max), base, "compteur d'échecs remis à zéro");
    }

    /// Mémoire des échecs bornée : au plafond, les attentes échues depuis
    /// longtemps partent d'abord ; au-delà, tout est vidé, comme les 404.
    #[test]
    fn failure_memo_is_bounded() {
        let (base, max) = (Duration::from_secs(1), Duration::from_secs(4));
        let mut m = worker::Memo::new(100, max);
        let t0 = tokio::time::Instant::now();
        for i in 0..100 {
            m.failed(format!("vieux{i}"), t0, base, max);
        }
        // Bien plus tard (attentes échues depuis plus de `max`) : les anciennes sont oubliées.
        let later = t0 + Duration::from_secs(60);
        for i in 0..50 {
            m.failed(format!("neuf{i}"), later, base, max);
        }
        assert_eq!(m.len().1, 50, "seules les récentes restent");
        assert_eq!(m.waiting("neuf0", later), Some(base));
        assert_eq!(m.waiting("vieux0", later), None);
        // Toutes récentes : jamais plus que le plafond.
        for i in 0..1000 {
            m.failed(format!("flot{i}"), later, base, max);
            assert!(m.len().1 <= 100);
        }
        // Lue après son échéance depuis longtemps : retirée.
        let much_later = later + Duration::from_secs(60);
        let before = m.len().1;
        assert_eq!(m.waiting("flot999", much_later), None);
        assert_eq!(m.len().1, before - 1);
        for i in 0..1000 {
            m.mark_gone(format!("absent{i}"));
            assert!(m.len().0 <= 100);
        }
    }

    #[test]
    fn memory_cap_holds_under_load() {
        let max_bytes = 1 << 20;
        let cfg = Config { memory: MemoryConfig { max_bytes, idle: Duration::from_secs(3600), ..MemoryConfig::default() }, ..Config::default() };
        let b = bench(false, cfg);
        let side = 64.0;
        let per = 64 * 64 * 4;
        for chunk in 0..100u64 {
            let refs: Vec<(ImageRef, f32)> = (chunk * 20..chunk * 20 + 20).map(|i| (avatar(i), side)).collect();
            frames(&b.images, &refs, all_ready);
            let s = b.images.stats();
            assert!(s.bytes <= max_bytes, "{} octets après {} images", s.bytes, (chunk + 1) * 20);
            assert_eq!(s.bytes, s.textures * per);
        }
        assert_eq!(b.source.fetches(), 2000);
        let s = b.images.stats();
        assert!(s.textures >= max_bytes / per - 20, "cache utilisé : {s:?}");
        assert!(!b.images.is_loaded(&b.images.key(avatar(0), side)), "la plus ancienne est évincée");
        assert!(b.images.is_loaded(&b.images.key(avatar(1999), side)), "la plus récente reste");
    }

    /// Sans délai réel : un délai d'inactivité nul libère une texture dès la
    /// première image où elle n'est plus affichée, et pas avant.
    #[test]
    fn idle_textures_are_released() {
        let cfg = Config { memory: MemoryConfig { idle: Duration::ZERO, ..MemoryConfig::default() }, ..Config::default() };
        let b = bench(false, cfg);
        frames(&b.images, &[(avatar(1), 32.0)], all_ready);
        for _ in 0..5 {
            assert!(all_ready(&frame(&b.images, &[(avatar(1), 32.0)])), "affichée : gardée");
        }
        frame(&b.images, &[]);
        assert_eq!(b.images.stats(), Stats::default());
    }

    /// Mémoire serrée : les textures des écrans quittés partent tout de
    /// suite, celles affichées restent.
    #[test]
    fn memory_warning_releases_hidden_textures() {
        let b = bench(false, Config::default());
        frames(&b.images, &[(avatar(1), 32.0), (avatar(2), 32.0)], all_ready);
        frame(&b.images, &[(avatar(1), 32.0)]);
        assert_eq!(b.images.stats().textures, 2, "sous le plafond et récente : gardée");
        memory_warning();
        frame(&b.images, &[(avatar(1), 32.0)]);
        assert_eq!(b.images.stats().textures, 1, "seule l'image affichée reste");
        assert!(all_ready(&frame(&b.images, &[(avatar(1), 32.0)])));
    }

    /// Fenêtre masquée : tout est libéré d'un coup, les octets retombent à
    /// zéro, et une demande suivante relit le disque (la texture revient).
    #[test]
    fn release_all_frees_every_texture_and_they_come_back() {
        let b = bench(false, Config::default());
        frames(&b.images, &[(avatar(1), 32.0), (avatar(2), 32.0)], all_ready);
        assert_eq!(b.images.stats().textures, 2);
        assert!(b.images.stats().bytes > 0);
        b.images.release_all();
        let s = b.images.stats();
        assert_eq!((s.textures, s.bytes), (0, 0));
        frames(&b.images, &[(avatar(1), 32.0), (avatar(2), 32.0)], all_ready);
        assert_eq!(b.images.stats().textures, 2);
    }

    #[test]
    fn off_screen_requests_are_cancelled() {
        let cfg = Config { worker: WorkerConfig { concurrency: 2, ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(true, cfg);
        let refs: Vec<(ImageRef, f32)> = (0..20).map(|i| (avatar(i), 32.0)).collect();
        frame(&b.images, &refs);
        until("deux téléchargements", || b.source.fetches() == 2);
        // Plus rien d'affiché : la file est vidée, les téléchargements en cours arrêtés.
        frames(&b.images, &[], |_| b.images.stats().pending == 0);
        until("téléchargements arrêtés", || b.source.n.running.load(SeqCst) == 0);
        // Les réponses libérées maintenant n'ont plus personne à servir.
        b.source.release(100);
        frame(&b.images, &[]);
        assert_eq!(b.source.fetches(), 2);
        assert_eq!(b.images.stats(), Stats::default());
        assert_eq!(b.images.worker_stats().decodes, 0, "rien de décodé pour personne");
    }

    #[test]
    fn one_wake_per_batch() {
        let b = bench(false, Config::default());
        let refs: Vec<(ImageRef, f32)> = (0..10).map(|i| (avatar(i), 32.0)).collect();
        assert!(frame(&b.images, &refs).iter().all(|i| *i == Image::Pending));
        // Aucune image dessinée pendant ce temps : un seul réveil pour tout le lot.
        until("dix images prêtes", || b.images.worker_stats().replies == 10);
        assert_eq!(b.wakes.load(SeqCst), 1);
        let got = frames(&b.images, &refs, all_ready);
        assert!(all_ready(&got), "{got:?}");
    }

    /// Au plus `uploads_per_frame` textures par image ; le reste à l'image
    /// suivante, avec un redessin demandé.
    #[test]
    fn uploads_are_spread_over_frames() {
        let b = bench(false, Config::default());
        let refs: Vec<(ImageRef, f32)> = (0..100).map(|i| (avatar(i), 32.0)).collect();
        frame(&b.images, &refs);
        until("cent images prêtes", || b.images.worker_stats().replies == 100);
        let per = MemoryConfig::default().uploads_per_frame;
        for n in 1..=3 {
            frame(&b.images, &refs);
            assert_eq!(b.images.stats().textures, n * per);
            assert!(b.images.ctx.has_requested_repaint(), "redessin demandé pour la suite");
        }
        let got = frame(&b.images, &refs);
        assert!(all_ready(&got));
        assert_eq!(b.source.fetches(), 100);
    }

    /// Rafales de demandes annulées pendant que l'interface ne reprend rien :
    /// jamais plus de `decoders` décodages simultanés, octets en attente
    /// plafonnés, et une demande annulée ne lance aucun décodage de plus.
    ///
    /// Déterministe : les réponses ne partent que libérées par le test, et
    /// chaque vérification se fait sur un état stable (compteurs exacts
    /// attendus), jamais après un délai.
    #[test]
    fn cancelled_bursts_keep_memory_bounded() {
        let queued = 64 << 10;
        let cfg = Config {
            // Aucune texture créée : tout ce qui est prêt reste en attente.
            memory: MemoryConfig { uploads_per_frame: 0, ..MemoryConfig::default() },
            worker: WorkerConfig { concurrency: 6, decoders: 2, queued_bytes: queued, ..WorkerConfig::default() },
        };
        let mut b = bench(true, cfg);
        let side = 64.0; // 16 Kio par image ajustée : quatre remplissent la file.
        let refs = |round: u64| -> Vec<(ImageRef, f32)> { (round * 30..round * 30 + 30).map(|i| (avatar(i), side)).collect() };
        let stats = |b: &Bench| b.images.worker_stats();
        let invariants = |b: &Bench| {
            let w = stats(b);
            assert!(w.peak_decoding <= 2, "{w:?}");
            assert!(w.peak_queued_bytes <= queued && w.queued_bytes <= queued, "{w:?}");
        };

        // Rafale 0 : six téléchargements, libérés ensemble. Quatre images
        // remplissent la file ; les deux autres attendent une place.
        frame(&b.images, &refs(0));
        until("six téléchargements", || b.source.fetches() == 6);
        b.source.release(6);
        until("file pleine", || {
            let w = stats(&b);
            w.replies == 4 && w.queued_bytes == queued && w.waiting_for_room == 2 && w.decoding == 0
        });
        // Les quatre chargements finis cèdent leur place à quatre autres (retenus).
        until("quatre suivants", || b.source.fetches() == 10 && b.source.n.running.load(SeqCst) == 4);
        assert_eq!(stats(&b).decodes, 6 + 4, "six images sources, quatre ajustées");
        invariants(&b);

        // Rafales suivantes : la précédente est annulée (attentes de place et
        // téléchargements retenus arrêtés), six nouveaux téléchargements
        // libérés ; leurs images sources sont décodées, puis attendent une
        // place qui ne vient jamais. Aucun ajustement.
        for round in 1..=5u64 {
            frame(&b.images, &refs(round));
            let fetched = 10 + 6 * round as usize;
            until("rafale précédente annulée", || {
                let w = stats(&b);
                b.source.fetches() == fetched && b.source.n.running.load(SeqCst) == 6 && w.waiting_for_room == 0
            });
            b.source.release(6);
            until("images sources décodées", || {
                let w = stats(&b);
                w.waiting_for_room == 6 && w.decoding == 0
            });
            let w = stats(&b);
            assert_eq!(w.decodes, 10 + 6 * round as usize, "un décodage par image source, aucun ajustement : {w:?}");
            assert_eq!(w.queued_bytes, queued);
            invariants(&b);
        }

        // Tout est annulé ; puis l'interface reprend les quatre images de la
        // file. Les places libérées ne servent à personne : les tâches qui
        // les attendaient sont arrêtées.
        frame(&b.images, &[]);
        until("tout annulé", || stats(&b).waiting_for_room == 0 && b.source.n.running.load(SeqCst) == 0);
        b.images.memory.uploads_per_frame = 32;
        frame(&b.images, &[]);
        let w = stats(&b);
        assert_eq!(w.queued_bytes, 0, "{w:?}");
        assert_eq!(b.images.stats().textures, 4);
        assert_eq!((w.decodes, w.discarded, b.source.fetches()), (40, 0, 40), "{w:?}");
        invariants(&b);
    }

    /// Panique du décodeur sur une image hostile : cette image échoue, le
    /// permis de décodage est rendu et les autres images se chargent.
    #[test]
    fn decoder_panic_fails_one_image_only() {
        let cfg = Config { worker: WorkerConfig { decoders: 1, ..WorkerConfig::default() }, ..Config::default() };
        let b = bench(false, cfg);
        let refs = [(avatar(HOSTILE), 32.0), (avatar(1), 32.0)];
        let got = frames(&b.images, &refs, |g| g.iter().all(|i| *i != Image::Pending));
        assert_eq!(got[0], Image::Failed);
        assert!(matches!(got[1], Image::Ready(_)));
        // Un seul permis de décodage : s'il n'avait pas été rendu, plus rien ne se chargerait.
        frames(&b.images, &[(avatar(2), 32.0), (avatar(3), 32.0)], all_ready);
        assert_eq!(b.images.worker_stats().decoding, 0);
        // Échec définitif : pas redemandé.
        let n = b.source.fetches();
        frames(&b.images, &refs, |g| g[0] == Image::Failed);
        assert_eq!(b.source.fetches(), n);
    }

    #[test]
    fn disabled_never_requests() {
        let images = Images::disabled(egui::Context::default());
        images.begin_frame();
        assert_eq!(images.get(avatar(1), 32.0), Image::Failed);
        images.end_frame();
        assert_eq!(images.stats(), Stats::default());
    }

    #[test]
    fn key_follows_screen_scale() {
        let images = Images::disabled(egui::Context::default());
        assert_eq!(images.key(avatar(1), 36.0).fit, Fit::Cover(36));
        images.ctx.set_pixels_per_point(1.5);
        images.ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        assert_eq!(images.key(avatar(1), 36.0).fit, Fit::Cover(54));
        assert_eq!(images.key(avatar(1), f32::NAN).fit, Fit::Cover(1));
    }
}
