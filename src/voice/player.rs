//! Lecture d'un fichier vidéo ou audio joint à un message (phase 10, lot M) :
//! téléchargement (CDN de Discord seulement, proxy des médias externes
//! compris pour les vidéos des embeds ; borné), puis `video::play` sur
//! son propre fil. Le son sort par le fil de lecture en place : celui de
//! l'appel s'il y en a un, sinon la sortie seule des sons courts, ouverte
//! tant qu'un fichier est chargé, en lecture ou en pause.
//!
//! Au-delà de [`MAX_FILE`] (jusqu'à `play::MAX_RANGED`), le fichier n'est
//! pas téléchargé : le lecteur de Windows le lit par blocs d'1 Mio tirés par
//! requêtes `Range` (`net::cdn`), avec le même client et la même vérification
//! d'adresse ; un serveur qui ne sert pas les plages donne l'échec « trop gros ».
//!
//! Un seul fichier à la fois : en ouvrir un ferme le précédent.

use super::Voice;
use crate::i18n::table::messages::t as pt;
use crate::i18n::table::voice_msg::t as mt;
use crate::net::cdn::{self, FetchError, HttpRanges};
use crate::video::play::ranges::{self, Fetch, Ranged};
use crate::video::play::{self, AudioOut, Handle, OpenError, Phase};
use std::sync::{Arc, Mutex, PoisonError};

/// Fichier téléchargé, au plus (tenu en mémoire le temps de la lecture).
pub(super) const MAX_FILE: usize = play::MAX_BYTES;

/// Un fichier distant, lu par blocs pour [`Ranged`].
struct HttpFetch(HttpRanges);

impl Fetch for HttpFetch {
    fn fetch(&self, start: u64, len: usize) -> Result<Vec<u8>, String> {
        self.0.fetch_blocking(start, len).map(|p| p.data).map_err(|e| fetch_error(&e))
    }
}

fn fetch_error(e: &FetchError) -> String {
    match e {
        FetchError::NotFound => "HTTP 404".into(),
        FetchError::Refused(s) | FetchError::Network(s) => s.clone(),
        FetchError::RateLimited(_) => "HTTP 429".into(),
    }
}

/// Ce que le téléchargement d'un fichier donne.
enum Fetched {
    /// Le fichier entier, en mémoire.
    Whole(Vec<u8>),
    /// Un gros fichier : lu par plages.
    Ranged(Ranged),
}

/// Un fichier lu par plages : sa taille vient du premier bloc, `Content-Range`.
async fn open_ranges(client: reqwest::Client, url: &str, mime: Option<&str>, rt: tokio::runtime::Handle) -> Result<Ranged, String> {
    let lang = crate::i18n::language();
    let too_big = || pt::PLAYER_TOO_BIG.get(lang).to_string();
    if !mime.is_some_and(play::ranged_mime) {
        return Err(too_big());
    }
    let first = match cdn::fetch_range(&client, url, 0, ranges::BLOCK).await {
        Ok(p) => p,
        Err(FetchError::Refused(_)) => return Err(too_big()),
        Err(e) => return Err(fetch_error(&e)),
    };
    if first.total > play::MAX_RANGED || first.total <= MAX_FILE as u64 {
        // Trop gros pour le lecteur ; ou, plus petit qu'annoncé, rien à lire par plages.
        return Err(too_big());
    }
    Ok(Ranged::new(HttpFetch(HttpRanges::new(client, url.to_string(), rt)), first.total, first.data))
}

/// Télécharge `url` en entier jusqu'à [`MAX_FILE`] ; plus gros (annoncé par
/// `Content-Length`, ou constaté en route), le fichier se lit par plages.
async fn fetch_file(client: reqwest::Client, url: &str, mime: Option<&str>, rt: tokio::runtime::Handle) -> Result<Fetched, String> {
    let mut r = client.get(url).send().await.map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    if r.content_length().is_none_or(|n| n <= MAX_FILE as u64) {
        let mut out = Vec::new();
        let mut big = false;
        while let Some(c) = r.chunk().await.map_err(|e| e.without_url().to_string())? {
            out.extend_from_slice(&c);
            if out.len() > MAX_FILE {
                big = true;
                break;
            }
        }
        if !big {
            return Ok(Fetched::Whole(out));
        }
    }
    // Réponse abandonnée sans lire le corps : la connexion se ferme.
    drop(r);
    open_ranges(client, url, mime, rt).await.map(Fetched::Ranged)
}

/// Son du fichier en lecture, lu par le fil de lecture audio à chaque rappel.
static OUTPUT: Mutex<Option<Arc<AudioOut>>> = Mutex::new(None);

/// Fil de lecture audio : ajoute le son du fichier à `out`. Jamais d'attente
/// (verrou pris au vol ; il n'est tenu ailleurs que le temps d'un échange).
pub(super) fn mix(out: &mut [f32]) {
    if let Ok(g) = OUTPUT.try_lock()
        && let Some(a) = g.as_ref()
    {
        a.mix(out);
    }
}

fn set_output(a: Option<Arc<AudioOut>>) {
    *OUTPUT.lock().unwrap_or_else(PoisonError::into_inner) = a;
}

#[derive(Default)]
pub(super) struct Files {
    current: Option<Handle>,
    /// La sortie audio était voulue au dernier relevé.
    wanted: bool,
}

impl Files {
    /// Un fichier a besoin de la sortie audio (chargé, en lecture ou en pause).
    pub(super) fn wants_output(&self) -> bool {
        self.current.as_ref().is_some_and(|h| !h.is_closed() && !h.is_gif() && matches!(h.snapshot().phase, Phase::Loading | Phase::Playing | Phase::Paused))
    }
}

impl Voice {
    /// Télécharge et joue `url` ; l'état se lit dans la poignée rendue.
    /// `gif` : en boucle et sans son (la sortie audio n'est pas ouverte).
    pub(super) fn file_open(&mut self, url: &str, mime: Option<&str>, gif: bool) -> Handle {
        self.file_close();
        let lang = crate::i18n::language();
        let h = Handle::loading(self.wake.clone());
        if !super::clips::allowed(url) && !crate::net::cdn::served_by_discord(url) {
            h.fail(mt::BAD_ADDRESS.get(lang).into());
            return h;
        }
        if gif {
            h.set_gif();
        } else {
            set_output(Some(h.audio()));
        }
        self.files.current = Some(h.clone());
        let client = self.http();
        let (url, mime, task, rt) = (url.to_string(), mime.map(str::to_string), h.clone(), self.rt.clone());
        self.rt.spawn(async move {
            match fetch_file(client, &url, mime.as_deref(), rt).await {
                Ok(_) if task.is_closed() => {}
                Ok(Fetched::Whole(bytes)) => task.start(move || play::open(bytes, mime.as_deref()).map_err(open_message)),
                Ok(Fetched::Ranged(file)) => {
                    task.watch_network(&file);
                    task.start(move || play::open_ranged(file, mime.as_deref()).map_err(open_message));
                }
                Err(e) => task.fail(e),
            }
        });
        self.file_tick();
        h
    }

    pub(super) fn file_close(&mut self) {
        if let Some(h) = self.files.current.take() {
            h.close();
            set_output(None);
            self.file_tick();
        }
    }

    /// Une fois par passe : ouvre ou ferme la sortie seule selon l'état du fichier.
    pub(super) fn file_tick(&mut self) {
        let want = self.files.wants_output();
        if want != self.files.wanted {
            self.files.wanted = want;
            self.sync_output();
        }
    }
}

fn open_message(e: OpenError) -> String {
    let lang = crate::i18n::language();
    match e {
        OpenError::Unsupported => pt::PLAYER_UNSUPPORTED.get(lang).to_string(),
        OpenError::NoDecoder => pt::PLAYER_NO_DECODER.get(lang).to_string(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::net::cdn::tests::serve_file;

    /// Fichier de 65 Mio (juste au-dessus de la limite) : un motif qui change à chaque Mio.
    fn big() -> Vec<u8> {
        (0..65usize << 20).map(|i| ((i >> 20) as u8).wrapping_mul(7).wrapping_add(i as u8)).collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_big_file_is_read_by_ranges_without_being_downloaded() {
        let data = std::sync::Arc::new(big());
        let url = serve_file(data.clone(), true).await;
        let rt = tokio::runtime::Handle::current();
        let got = fetch_file(reqwest::Client::new(), &url, Some("video/mp4"), rt).await;
        let Ok(Fetched::Ranged(file)) = got else { panic!("lecture par plages attendue") };
        assert_eq!(file.len(), data.len() as u64);
        // Lecture au milieu, à cheval sur deux blocs, puis à la toute fin.
        let at = (40usize << 20) - 100;
        let tail = data.len() - 50;
        let (a, b) = tokio::task::spawn_blocking(move || {
            let (mut a, mut b) = (vec![0u8; 300], vec![0u8; 500]);
            let (na, nb) = (file.read_at(at as u64, &mut a).unwrap(), file.read_at(tail as u64, &mut b).unwrap());
            (a[..na].to_vec(), b[..nb].to_vec())
        })
        .await
        .unwrap();
        assert_eq!(a, data[at..at + 300]);
        assert_eq!(b, data[tail..]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_without_ranges_or_a_type_that_needs_memory_gives_a_clean_refusal() {
        let file = std::sync::Arc::new(big());
        let url = serve_file(file.clone(), false).await;
        let rt = tokio::runtime::Handle::current();
        let lang = crate::i18n::language();
        let want = pt::PLAYER_TOO_BIG.get(lang).to_string();
        assert!(matches!(fetch_file(reqwest::Client::new(), &url, Some("video/mp4"), rt.clone()).await, Err(e) if e == want));
        let url = serve_file(file, true).await;
        assert!(matches!(fetch_file(reqwest::Client::new(), &url, Some("video/webm"), rt).await, Err(e) if e == want));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_small_file_is_still_downloaded_whole() {
        let data = vec![9u8; 100_000];
        let url = serve_file(data.clone(), true).await;
        let got = fetch_file(reqwest::Client::new(), &url, Some("video/mp4"), tokio::runtime::Handle::current()).await;
        assert!(matches!(got, Ok(Fetched::Whole(b)) if b == data));
    }
}
