//! Directs (partage d'écran « en direct », phase 5, lot M4) : clés des
//! directs, état de chaque connexion de direct (le mien, ceux que je
//! regarde), spectateurs. Aucune connexion vidéo ici : le lot de câblage
//! (M5) lit [`StreamConnState::Connecting`] pour ouvrir la connexion vocale
//! du direct, et remplit `Connected`, `Failed`, `Closed`.
//!
//! Formes non documentées par Discord, vérifiées le 13 novembre 2026 sur
//! docs.discord.food (Topics › Gateway Events) : clé de direct
//! `guild:<serveur>:<salon>:<propriétaire>` ou `call:<salon>:<propriétaire>` ;
//! STREAM_CREATE et STREAM_UPDATE (`stream_key`, `rtc_server_id` et
//! `rtc_channel_id` à la création seulement, `region`, `viewer_ids`,
//! `paused`) ; STREAM_SERVER_UPDATE (`stream_key`, `endpoint` nul quand le
//! serveur est réattribué, `token`) ; STREAM_DELETE (`stream_key`,
//! `reason`, `unavailable`).

use super::voice::Secret;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Attente de la première image d'un direct regardé avant d'abandonner (idée
/// de Serein, © 2026 Serein contributors) : au-delà, la tuile propose de
/// réessayer plutôt que d'attendre sans fin.
pub const FIRST_PICTURE_WAIT: Duration = Duration::from_secs(30);

/// Clé d'un direct, comme Discord la forme.
pub fn stream_key(guild_id: Option<u64>, channel_id: u64, owner: u64) -> String {
    match guild_id {
        Some(g) => format!("guild:{g}:{channel_id}:{owner}"),
        None => format!("call:{channel_id}:{owner}"),
    }
}

/// Parties d'une clé de direct ; `None` si elle est illisible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyParts {
    pub guild_id: Option<u64>,
    pub channel_id: u64,
    pub owner: u64,
}

pub fn parse_key(key: &str) -> Option<KeyParts> {
    let mut it = key.split(':');
    let kind = it.next()?;
    let mut num = || it.next()?.parse::<u64>().ok();
    let parts = match kind {
        "guild" => KeyParts { guild_id: Some(num()?), channel_id: num()?, owner: num()? },
        "call" => KeyParts { guild_id: None, channel_id: num()?, owner: num()? },
        _ => return None,
    };
    it.next().is_none().then_some(parts)
}

/// Pourquoi Discord a fermé un direct (`reason` de STREAM_DELETE).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// Arrêté par son propriétaire (ou par moi).
    UserRequested,
    StreamEnded,
    Full,
    Unauthorized,
    RateLimited,
    /// Panne de Discord (`unavailable`).
    Unavailable,
    Other(String),
}

impl EndReason {
    pub fn from_wire(reason: Option<&str>, unavailable: bool) -> Self {
        if unavailable {
            return EndReason::Unavailable;
        }
        match reason.unwrap_or_default() {
            "user_requested" => EndReason::UserRequested,
            "stream_ended" | "" => EndReason::StreamEnded,
            "stream_full" => EndReason::Full,
            "unauthorized" => EndReason::Unauthorized,
            "safety_guild_rate_limited" => EndReason::RateLimited,
            other => EndReason::Other(other.to_string()),
        }
    }

    /// Fin normale : rien à annoncer.
    pub fn quiet(&self) -> bool {
        matches!(self, EndReason::UserRequested | EndReason::StreamEnded)
    }
}

/// Où en est la connexion à un direct.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StreamConnState {
    /// Op 18 ou 20 envoyée ; on attend STREAM_CREATE et STREAM_SERVER_UPDATE.
    #[default]
    Requested,
    /// Tout est connu pour ouvrir la connexion du direct (lot M5).
    Connecting { endpoint: String, token: Secret, rtc_server_id: u64 },
    Connected,
    /// Message à afficher (venu de la connexion du direct).
    Failed(String),
}

/// Un direct que je diffuse ou que je regarde.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamConn {
    pub state: StreamConnState,
    /// Mon propre direct.
    pub mine: bool,
    pub rtc_server_id: Option<u64>,
    pub rtc_channel_id: Option<u64>,
    pub region: Option<String>,
    /// Spectateurs (STREAM_CREATE, STREAM_UPDATE).
    pub viewers: Vec<u64>,
    pub paused: bool,
    /// Début de l'attente de la première image (direct regardé) ; `None` : pas
    /// en attente (mon direct, direct en pause, ou déjà abandonné).
    pub since: Option<Instant>,
    /// Une image de ce direct a été montrée.
    pub pictured: bool,
    server: Option<(String, Secret)>,
    /// Le nouvel essai avec le même jeton, après une fermeture en `Connected`, est
    /// parti ; remis à zéro par un serveur neuf.
    retried: bool,
}

impl StreamConn {
    /// Attend encore sa première image (donc sujet à l'abandon).
    fn waits(&self) -> bool {
        !self.mine && !self.pictured && !self.paused && !matches!(self.state, StreamConnState::Failed(_))
    }

    /// Pause annoncée par l'émetteur : l'attente est suspendue, puis repart de
    /// zéro à la reprise (l'émetteur n'envoie rien pendant la pause).
    fn set_paused(&mut self, paused: bool, now: Instant) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if self.mine || self.pictured {
            return;
        }
        self.since = (!paused).then_some(now);
    }

    fn try_connecting(&mut self) {
        if !matches!(self.state, StreamConnState::Requested) {
            return;
        }
        if let (Some(rtc_server_id), Some((endpoint, token))) = (self.rtc_server_id, &self.server) {
            self.state = StreamConnState::Connecting { endpoint: endpoint.clone(), token: token.clone(), rtc_server_id };
        }
    }
}

/// Interface -> réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamCmd {
    /// `GET /streams/{clé}/preview` : image d'aperçu d'un direct de serveur.
    Preview { key: String },
    /// `POST /streams/{clé}/preview` : image JPEG de mon propre direct de serveur
    /// (voir `voice::video`, une toutes les 5 minutes).
    UploadPreview { key: String, jpeg: Vec<u8> },
}

/// Durée pendant laquelle l'aperçu d'un direct (ou son échec) est gardé : pas de nouvelle requête avant.
pub const PREVIEW_KEEP_MS: i64 = 300_000;
/// Une demande sans réponse depuis ce temps ne retient plus les autres.
const PREVIEW_LOST_MS: i64 = 30_000;
/// Aperçus gardés au plus.
const PREVIEW_MAX: usize = 32;

/// Aperçu d'un direct : adresse reçue (`None` : refusée ou en échec), instant de la demande.
#[derive(Debug, Default)]
struct PreviewSlot {
    url: Option<String>,
    asked: i64,
    loading: bool,
}

/// Réseau (et connexion du direct, lot M5) -> magasin.
#[derive(Debug)]
pub enum StreamEvent {
    /// Nouvelle session (READY) : aucun direct ne survit.
    Reset,
    /// Réponse à [`StreamCmd::Preview`] : l'adresse de l'image, ou `None`.
    Preview { key: String, url: Option<String> },
    Create { key: String, rtc_server_id: Option<u64>, rtc_channel_id: Option<u64>, region: Option<String>, viewers: Vec<u64>, paused: bool },
    /// STREAM_UPDATE : `None` = absent du paquet, rien ne change.
    Update { key: String, region: Option<String>, viewers: Option<Vec<u64>>, paused: Option<bool> },
    /// STREAM_SERVER_UPDATE ; `endpoint` : `None` quand le serveur est réattribué.
    Server { key: String, endpoint: Option<String>, token: Secret },
    Delete { key: String, reason: EndReason },
    // Remplis par la connexion du direct (lot M5).
    Connected { key: String },
    Failed { key: String, why: String },
    Closed { key: String },
    /// Première image décodée d'un direct regardé (une seule fois par direct).
    FirstPicture { key: String },
}

/// Directs en cours de cette session, par clé.
#[derive(Default)]
pub struct Streams {
    conns: HashMap<String, StreamConn>,
    /// Dernière fin annoncée par Discord (lue une fois par l'interface).
    ended: Option<(String, EndReason)>,
    /// Aperçus des directs de serveur vus au survol, par clé.
    previews: HashMap<String, PreviewSlot>,
}

impl Streams {
    /// Adresse de l'image d'aperçu d'un direct, si Discord en a donné une valable.
    pub fn preview(&self, key: &str) -> Option<&str> {
        self.previews.get(key)?.url.as_deref()
    }

    /// Une demande d'aperçu a déjà été faite pour ce direct (réponse ou attente).
    pub fn preview_known(&self, key: &str) -> bool {
        self.previews.contains_key(key)
    }

    /// L'adresse de l'aperçu de ce direct est attendue (demande partie, sans réponse).
    pub fn preview_waiting(&self, key: &str) -> bool {
        self.previews.get(key).is_some_and(|s| s.loading)
    }

    /// Une demande d'aperçu est-elle à envoyer maintenant pour `key` ? Oui si
    /// aucune autre n'est en vol et si la précédente (réponse ou échec) a plus
    /// de [`PREVIEW_KEEP_MS`] ; la demande est alors notée comme partie.
    pub(super) fn want_preview(&mut self, key: &str, now: i64) -> bool {
        let lost = |s: &PreviewSlot| now.saturating_sub(s.asked) >= PREVIEW_LOST_MS;
        if self.previews.values().any(|s| s.loading && !lost(s)) {
            return false;
        }
        if self.previews.get(key).is_some_and(|s| !s.loading && now.saturating_sub(s.asked).abs() < PREVIEW_KEEP_MS) {
            return false;
        }
        if self.previews.len() >= PREVIEW_MAX && !self.previews.contains_key(key) {
            self.previews.retain(|_, s| now.saturating_sub(s.asked).abs() < PREVIEW_KEEP_MS);
        }
        if self.previews.len() >= PREVIEW_MAX && !self.previews.contains_key(key) {
            return false;
        }
        // L'adresse d'avant reste affichée pendant le rafraîchissement.
        let url = self.previews.get_mut(key).and_then(|s| s.url.take());
        self.previews.insert(key.to_string(), PreviewSlot { url, asked: now, loading: true });
        true
    }

    pub fn clear(&mut self) {
        *self = Streams::default();
    }

    pub fn get(&self, key: &str) -> Option<&StreamConn> {
        self.conns.get(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.conns.keys().map(String::as_str)
    }

    /// Spectateurs d'un direct (vide si inconnu).
    pub fn viewers(&self, key: &str) -> &[u64] {
        self.conns.get(key).map(|c| c.viewers.as_slice()).unwrap_or(&[])
    }

    /// Dernière fin d'un direct, rendue une seule fois.
    pub fn take_ended(&mut self) -> Option<(String, EndReason)> {
        self.ended.take()
    }

    /// Op 18 ou 20 partie : le direct attend Discord.
    pub(super) fn request(&mut self, key: &str, mine: bool) {
        self.conns.insert(key.to_string(), StreamConn { mine, since: (!mine).then(Instant::now), ..Default::default() });
    }

    /// Directs regardés dont la première image se fait attendre depuis
    /// `FIRST_PICTURE_WAIT` : sans image, pas en pause, pas le mien.
    pub(super) fn overdue(&self, now: Instant) -> Vec<String> {
        let mut keys: Vec<String> = self.conns.iter().filter(|(_, c)| c.waits() && c.since.is_some_and(|t| now.saturating_duration_since(t) >= FIRST_PICTURE_WAIT)).map(|(k, _)| k.clone()).collect();
        keys.sort();
        keys
    }

    /// Temps restant avant l'échéance la plus proche (nul si déjà passée) ;
    /// `None` quand aucun direct n'attend d'image.
    pub(super) fn deadline(&self, now: Instant, watched: impl Fn(&str) -> bool) -> Option<Duration> {
        self.conns.iter().filter(|(k, c)| c.waits() && watched(k)).filter_map(|(_, c)| c.since).map(|t| (t + FIRST_PICTURE_WAIT).saturating_duration_since(now)).min()
    }

    pub(super) fn forget(&mut self, key: &str) -> Option<StreamConn> {
        self.conns.remove(key)
    }

    /// Applique un événement ; rend la clé d'un direct que Discord a fermé.
    pub(super) fn apply(&mut self, e: StreamEvent) -> Option<(String, bool)> {
        self.apply_at(e, Instant::now())
    }

    /// Comme [`Streams::apply`], à l'instant `now` (essais).
    pub(super) fn apply_at(&mut self, e: StreamEvent, now: Instant) -> Option<(String, bool)> {
        match e {
            StreamEvent::Reset => self.clear(),
            StreamEvent::Preview { key, url } => {
                if let Some(s) = self.previews.get_mut(&key) {
                    s.url = url;
                    s.loading = false;
                }
            }
            StreamEvent::Create { key, rtc_server_id, rtc_channel_id, region, viewers, paused } => {
                // Direct que je n'ai ni créé ni demandé : ignoré.
                let c = self.conns.get_mut(&key)?;
                c.rtc_server_id = rtc_server_id.or(c.rtc_server_id);
                c.rtc_channel_id = rtc_channel_id.or(c.rtc_channel_id);
                c.region = region;
                c.viewers = viewers;
                c.set_paused(paused, now);
                c.try_connecting();
            }
            StreamEvent::Update { key, region, viewers, paused } => {
                let c = self.conns.get_mut(&key)?;
                if region.is_some() {
                    c.region = region;
                }
                if let Some(v) = viewers {
                    c.viewers = v;
                }
                if let Some(p) = paused {
                    c.set_paused(p, now);
                }
            }
            StreamEvent::Server { key, endpoint, token } => {
                let c = self.conns.get_mut(&key)?;
                match endpoint {
                    Some(e) => {
                        c.server = Some((e, token));
                        c.retried = false;
                        // Nouveau serveur : la connexion est à refaire.
                        c.state = StreamConnState::Requested;
                        c.try_connecting();
                    }
                    None => {
                        c.server = None;
                        c.state = StreamConnState::Requested;
                    }
                }
            }
            StreamEvent::Delete { key, reason } => {
                let c = self.conns.remove(&key)?;
                if !reason.quiet() {
                    self.ended = Some((key.clone(), reason));
                }
                return Some((key, c.mine));
            }
            StreamEvent::Connected { key } => {
                let c = self.conns.get_mut(&key)?;
                c.state = StreamConnState::Connected;
            }
            StreamEvent::Failed { key, why } => {
                let c = self.conns.get_mut(&key)?;
                c.state = StreamConnState::Failed(why);
            }
            StreamEvent::Closed { key } => {
                let c = self.conns.get_mut(&key)?;
                match c.state {
                    // Fermé après avoir tenu : un seul nouvel essai avec le même jeton. Si
                    // cet essai atteint « prêt » puis se fait refermer, la boucle serait
                    // sans limite : on attend alors un serveur neuf.
                    StreamConnState::Connected if !c.retried => {
                        c.retried = true;
                        // Nouvel essai : l'attente de la première image repart.
                        if c.since.is_some() {
                            c.since = Some(now);
                        }
                        c.state = StreamConnState::Requested;
                        c.try_connecting();
                    }
                    // Fermé avant d'avoir abouti (4006, 4009, 4014, 4022) : ce jeton ne
                    // vaut plus. Garder `Connecting` relançait la tâche aussitôt, sans
                    // délai ni limite ; on attend un STREAM_SERVER_UPDATE neuf.
                    StreamConnState::Connecting { .. } | StreamConnState::Connected => {
                        c.server = None;
                        c.state = StreamConnState::Requested;
                    }
                    StreamConnState::Requested | StreamConnState::Failed(_) => {}
                }
            }
            StreamEvent::FirstPicture { key } => {
                let c = self.conns.get_mut(&key)?;
                c.pictured = true;
                c.since = None;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_reject_garbage() {
        let k = stream_key(Some(5), 6, 7);
        assert_eq!(k, "guild:5:6:7");
        assert_eq!(parse_key(&k), Some(KeyParts { guild_id: Some(5), channel_id: 6, owner: 7 }));
        assert_eq!(stream_key(None, 6, 7), "call:6:7");
        assert_eq!(parse_key("call:1110739331624210483:852892297661906993"), Some(KeyParts { guild_id: None, channel_id: 1110739331624210483, owner: 852892297661906993 }));
        for bad in ["", "guild:1:2", "call:1:2:3", "test:1:2", "guild:a:2:3", "guild:1:2:3:4"] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn create_and_server_in_any_order_give_connecting() {
        let mut s = Streams::default();
        s.request("call:1:2", false);
        s.apply(StreamEvent::Server { key: "call:1:2".into(), endpoint: Some("e.example.invalid".into()), token: Secret::new("jeton-direct".into()) });
        assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested));
        s.apply(StreamEvent::Create { key: "call:1:2".into(), rtc_server_id: Some(9), rtc_channel_id: Some(8), region: Some("rotterdam".into()), viewers: vec![3], paused: false });
        let c = s.get("call:1:2").cloned().unwrap_or_default();
        let StreamConnState::Connecting { endpoint, token, rtc_server_id } = &c.state else { panic!("{c:?}") };
        assert_eq!((endpoint.as_str(), token.expose(), *rtc_server_id), ("e.example.invalid", "jeton-direct", 9));
        assert!(!format!("{c:?}").contains("jeton-direct"), "jeton masqué");
        s.apply(StreamEvent::Update { key: "call:1:2".into(), region: None, viewers: Some(vec![3, 4]), paused: Some(true) });
        assert_eq!(s.viewers("call:1:2"), &[3, 4]);
        // Serveur réattribué : on attend le suivant.
        s.apply(StreamEvent::Server { key: "call:1:2".into(), endpoint: None, token: Secret::new(String::new()) });
        assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested));
        // Un direct inconnu n'est pas créé par un événement.
        s.apply(StreamEvent::Create { key: "call:7:7".into(), rtc_server_id: Some(1), rtc_channel_id: None, region: None, viewers: vec![], paused: false });
        assert!(s.get("call:7:7").is_none());
    }

    /// Fermeture avant « prêt » : plus de relance avec le même jeton ; le serveur
    /// suivant (STREAM_SERVER_UPDATE) rouvre. Après « prêt » : un seul nouvel essai.
    #[test]
    fn a_stream_closed_before_ready_waits_for_a_new_server() {
        let mut s = Streams::default();
        s.request("call:1:2", false);
        let server = |s: &mut Streams, e: &str, t: &str| {
            s.apply(StreamEvent::Server { key: "call:1:2".into(), endpoint: Some(e.into()), token: Secret::new(t.into()) });
        };
        server(&mut s, "e.example.invalid", "ancien");
        s.apply(StreamEvent::Create { key: "call:1:2".into(), rtc_server_id: Some(9), rtc_channel_id: Some(8), region: None, viewers: vec![], paused: false });
        assert!(matches!(s.get("call:1:2").map(|c| &c.state), Some(StreamConnState::Connecting { .. })));
        for _ in 0..3 {
            s.apply(StreamEvent::Closed { key: "call:1:2".into() });
            assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested), "plus Connecting : la tâche n'est pas relancée");
        }
        server(&mut s, "f.example.invalid", "neuf");
        let c = s.get("call:1:2").cloned().unwrap_or_default();
        let StreamConnState::Connecting { endpoint, token, .. } = &c.state else { panic!("{c:?}") };
        assert_eq!((endpoint.as_str(), token.expose()), ("f.example.invalid", "neuf"));
        // Après « prêt » : un essai, puis (s'il est refusé avant « prêt ») l'attente.
        s.apply(StreamEvent::Connected { key: "call:1:2".into() });
        s.apply(StreamEvent::Closed { key: "call:1:2".into() });
        assert!(matches!(s.get("call:1:2").map(|c| &c.state), Some(StreamConnState::Connecting { .. })));
        s.apply(StreamEvent::Closed { key: "call:1:2".into() });
        assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested));
        // Le nouvel essai atteint « prêt » puis se fait refermer : plus de relance
        // sans serveur neuf (sinon la boucle tourne sans fin).
        server(&mut s, "g.example.invalid", "troisieme");
        s.apply(StreamEvent::Connected { key: "call:1:2".into() });
        s.apply(StreamEvent::Closed { key: "call:1:2".into() });
        assert!(matches!(s.get("call:1:2").map(|c| &c.state), Some(StreamConnState::Connecting { .. })));
        s.apply(StreamEvent::Connected { key: "call:1:2".into() });
        s.apply(StreamEvent::Closed { key: "call:1:2".into() });
        assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested), "sans serveur : pas de relance");
        s.apply(StreamEvent::Closed { key: "call:1:2".into() });
        assert_eq!(s.get("call:1:2").map(|c| &c.state), Some(&StreamConnState::Requested));
        server(&mut s, "h.example.invalid", "quatrieme");
        assert!(matches!(s.get("call:1:2").map(|c| &c.state), Some(StreamConnState::Connecting { .. })));
    }

    #[test]
    fn delete_reports_only_unexpected_ends() {
        let mut s = Streams::default();
        s.request("call:1:2", true);
        assert_eq!(s.apply(StreamEvent::Delete { key: "call:1:2".into(), reason: EndReason::from_wire(Some("user_requested"), false) }), Some(("call:1:2".into(), true)));
        assert!(s.take_ended().is_none());
        s.request("call:1:3", false);
        s.apply(StreamEvent::Delete { key: "call:1:3".into(), reason: EndReason::from_wire(Some("stream_full"), false) });
        assert_eq!(s.take_ended(), Some(("call:1:3".into(), EndReason::Full)));
        assert_eq!(EndReason::from_wire(Some("x"), true), EndReason::Unavailable);
        assert_eq!(EndReason::from_wire(Some("nouveau"), false), EndReason::Other("nouveau".into()));
    }

    /// Direct en pause de +10 s à +50 s : l'attente est suspendue puis repart de
    /// zéro à la reprise, l'abandon n'a lieu qu'à +80 s.
    #[test]
    fn a_pause_suspends_the_wait_for_the_first_picture() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut s = Streams::default();
        s.request("call:1:2", false);
        if let Some(c) = s.conns.get_mut("call:1:2") {
            c.since = Some(t0);
        }
        let update = |s: &mut Streams, paused, now| {
            s.apply_at(StreamEvent::Update { key: "call:1:2".into(), region: None, viewers: None, paused: Some(paused) }, now);
        };
        update(&mut s, true, at(10));
        assert!(s.overdue(at(200)).is_empty(), "en pause : jamais d'abandon");
        assert_eq!(s.deadline(at(200), |_| true), None);
        update(&mut s, false, at(50));
        assert!(s.overdue(at(79)).is_empty(), "l'attente est repartie à +50 s");
        assert_eq!(s.overdue(at(80)), vec!["call:1:2".to_string()]);
        assert_eq!(s.deadline(at(60), |_| true), Some(Duration::from_secs(20)));
    }

    #[test]
    fn a_retry_after_a_close_restarts_the_wait() {
        let t0 = Instant::now();
        let mut s = Streams::default();
        s.request("call:1:2", false);
        if let Some(c) = s.conns.get_mut("call:1:2") {
            c.since = Some(t0);
        }
        s.apply_at(StreamEvent::Server { key: "call:1:2".into(), endpoint: Some("e.example.invalid".into()), token: Secret::new("t".into()) }, t0);
        s.apply_at(StreamEvent::Create { key: "call:1:2".into(), rtc_server_id: Some(9), rtc_channel_id: Some(8), region: None, viewers: vec![], paused: false }, t0);
        s.apply_at(StreamEvent::Connected { key: "call:1:2".into() }, t0);
        let later = t0 + Duration::from_secs(20);
        s.apply_at(StreamEvent::Closed { key: "call:1:2".into() }, later);
        assert!(s.overdue(t0 + FIRST_PICTURE_WAIT).is_empty());
        assert_eq!(s.overdue(later + FIRST_PICTURE_WAIT), vec!["call:1:2".to_string()]);
    }
}
