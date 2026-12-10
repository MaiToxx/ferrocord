//! Tâche d'une connexion vocale : passerelle (WebSocket) et transport UDP
//! dans une seule boucle, reprise (op 7) après une coupure.

use super::{
    close_action,
    crypt::{Cipher, Mode},
    e2ee::{EndToEnd, FrameCrypto, Outgoing},
    rtp, video, CloseReason, ConnKind, Phase, VoiceConfig, VoiceCtl, VoiceEvent, VoiceParams,
};
use crate::video::{Codec, EncodedFrame};
use crate::voice::sante::{self, Compteurs, Rapporteur, SANTE};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{TcpStream, UdpSocket},
    sync::mpsc,
    time::Instant,
};
use tokio_tungstenite::{
    tungstenite::{protocol::WebSocketConfig, Message as WsMsg},
    MaybeTlsStream, WebSocketStream,
};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Les paquets de la passerelle vocale sont petits ; les messages MLS (DAVE)
/// grossissent avec le nombre de participants, sans approcher cette limite.
const MAX_MESSAGE: usize = 1 << 20;
const DISCOVERY_TRIES: u32 = 5;
const SPEAKING_MICROPHONE: u64 = 1;
/// Voix prioritaire (drapeau 4 de l'op 5) : les autres voix sont baissées chez ceux qui écoutent.
const SPEAKING_PRIORITY: u64 = 4;
/// Son d'un direct (« soundshare ») : l'op 5 de la connexion d'un direct.
const SPEAKING_SOUNDSHARE: u64 = 2;
/// Extension RTP des paquets vidéo, préambule en clair (profil `0xBEDE`,
/// un mot) puis l'élément chiffré avec la charge : délai de lecture
/// (identifiant 6 sur UDP), de 0 à 400 ms (deux champs de 12 bits, en
/// centièmes de seconde). Discord l'attend sur les paquets vidéo
/// (docs.discord.food, « Native RTP Header Extensions »). Un maximum à
/// zéro interdisait tout tampon à ceux qui regardent : chaque image
/// s'affichait à son arrivée, et la moindre irrégularité du réseau ou de
/// l'envoi se voyait en saccades (constaté par l'utilisateur, 0.1.24).
const VIDEO_EXT_PREAMBLE: [u8; 4] = [0xBE, 0xDE, 0, 1];
const VIDEO_EXT_PLAYOUT: [u8; 4] = [0x62, 0x00, 0x00, 0x28];
/// Paquets renvoyés au plus pour une demande de retransmission (≈ 280 Ko) ;
/// ils partent étalés, sur le crédit de réparation de [`video::pacer::Pacer`].
const MAX_RTX: usize = 256;
/// Durée d'une trame audio.
const AUDIO_FRAME: Duration = Duration::from_millis(20);
/// Trames d'écart à partir desquelles l'horodatage audio saute le silence.
const AUDIO_GAP_FRAMES: u64 = 4;
/// Écart minimal avec le paquet audio précédent pour qu'un rapport d'émetteur
/// parte avec lui : en dessous, la trame sort en rafale de la file et son heure
/// d'envoi ne dit pas l'heure de son contenu.
const AUDIO_SR_MIN_GAP: Duration = Duration::from_millis(10);
/// Pas de la minuterie de réception vidéo (relance des NACK, abandon, chien de garde).
const VIDEO_TICK: Duration = Duration::from_millis(40);
/// Sans émission, une trame de silence part à ce rythme : sans trafic
/// sortant, les routeurs (NAT) oublient la correspondance UDP et plus rien
/// n'arrive pendant les silences.
const KEEPALIVE: Duration = Duration::from_secs(5);
/// Ouverture du WebSocket vocal (TCP, TLS, poignée de main) : au-delà, échec.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Attente du Hello (op 8) après l'ouverture : sans lui, aucun battement ne
/// part et une connexion muette ne serait jamais détectée.
const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// Envoi d'un message sur le WebSocket vocal : une connexion TCP à moitié
/// morte ne doit pas figer la boucle (et avec elle l'audio et la vidéo) ;
/// au-delà, la connexion est tenue pour perdue et reprise.
/// (Délai d'envoi : idée de RustCord, crates/voice/src/transport.rs, MIT, Copyright (c) 2026 Serein contributors, Copyright (c) 2026 VRonGitHub (RustCord).)
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Tampon de réception de la socket UDP : une image clé de direct arrive en
/// centaines de paquets d'un coup, et les 64 Kio par défaut de Windows
/// débordent (pertes lues comme de la congestion).
/// (Tailles de tampon : reprises de RustCord, crates/voice/src/stream.rs, MIT, même copyright.)
const UDP_RECV_BUFFER: usize = 4 << 20;
/// Tampon d'envoi de la socket UDP.
const UDP_SEND_BUFFER: usize = 1 << 20;

pub(super) async fn run(p: VoiceParams, mut e2ee: Box<dyn FrameCrypto>, cfg: VoiceConfig, mut ctl: mpsc::Receiver<VoiceCtl>, ev: mpsc::Sender<VoiceEvent>) {
    let reason = drive(&p, e2ee.as_mut(), &cfg, &mut ctl, &ev).await;
    // Les compteurs sont communs à l'appel et aux directs : seule la connexion
    // d'appel les vide, sous une étiquette qui ne les attribue à aucune.
    if matches!(p.kind, ConnKind::Voice) {
        sante::fin_d_appel(ETIQUETTE_SANTE);
    }
    let _ = ev.send(VoiceEvent::Closed(reason)).await;
}

/// Ce qui est arrivé au son reçu depuis la dernière ligne du journal.
/// « Par moments je n'entends plus les autres » (constaté par l'utilisateur,
/// 0.1.46) : une trame peut être écartée à quatre endroits, tous muets
/// jusqu'ici. Le journal dit lequel, et les silences de plus de deux
/// secondes au milieu d'une parole.
#[derive(Default)]
struct Heard {
    since: Option<Instant>,
    /// Trames passées au lecteur.
    played: u32,
    /// Émetteur (SSRC) que le serveur n'a pas présenté.
    unknown: u32,
    /// Refusées par la clé de transport.
    sealed: u32,
    /// Refusées par le chiffrement de bout en bout.
    e2ee: u32,
    /// Lecteur en retard : file pleine.
    full: u32,
    /// Dernier paquet audio arrivé, quel que soit son sort.
    last: Option<Instant>,
    /// Trous d'au moins [`HEARD_GAP`] entre deux paquets, depuis la dernière
    /// ligne, et le plus long : une ligne par trou remplissait le journal.
    gaps: u32,
    longest: Duration,
}

/// Intervalle entre deux lignes du journal de l'écoute (écrites seulement s'il y a eu un refus).
const HEARD_EVERY: Duration = Duration::from_secs(5);
/// Silence du réseau, entre deux paquets audio, noté au journal.
const HEARD_GAP: Duration = Duration::from_secs(2);

impl Heard {
    /// Un paquet audio vient d'arriver : note un trou, écrit la ligne due.
    fn tick(&mut self, now: Instant) {
        if let Some(gap) = self.last.map(|t| now.saturating_duration_since(t)).filter(|g| *g >= HEARD_GAP) {
            self.gaps += 1;
            self.longest = self.longest.max(gap);
        }
        self.last = Some(now);
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < HEARD_EVERY {
            return;
        }
        if self.unknown + self.sealed + self.e2ee + self.full + self.gaps > 0 {
            crate::sharelog::line(format_args!(
                "écoute : {} trames lues, écartées : émetteur inconnu {}, clé de transport {}, chiffrement de bout en bout {}, lecteur en retard {} ; trous de plus de 2 s : {} (le plus long {} ms)",
                self.played,
                self.unknown,
                self.sealed,
                self.e2ee,
                self.full,
                self.gaps,
                self.longest.as_millis()
            ));
        }
        *self = Heard { since: Some(now), last: self.last, ..Heard::default() };
    }
}

/// État qui survit aux reprises.
#[derive(Default)]
struct State {
    heard: Heard,
    /// Dernier numéro de séquence reçu (`seq_ack`), -1 avant le premier.
    seq_ack: i64,
    ssrc: u32,
    udp: Option<UdpSocket>,
    cipher: Option<Cipher>,
    rtp_seq: u16,
    rtp_ts: u32,
    nonce: u32,
    speaking: bool,
    /// Ma touche de voix prioritaire est tenue : l'op 5 porte le drapeau 4.
    priority: bool,
    /// Personnes dont l'op 5 porte le drapeau 4 (leur voix baisse les autres).
    priority_users: BTreeSet<u64>,
    ssrcs: HashMap<u32, u64>,
    users: BTreeSet<u64>,
    /// Clé de session reçue : une coupure se répare par une reprise.
    identified: bool,
    /// La dernière connexion a abouti (Session Description ou Resumed).
    live: bool,
    /// Dernier paquet RTP envoyé (maintien UDP).
    last_rtp: Option<Instant>,
    /// Paquets vidéo en attente d'envoi : l'étalement des images et des
    /// renvois se fait ici, entre deux tours de la boucle, sans la bloquer.
    pacer: video::pacer::Pacer,
    /// Dernier paquet audio parti : mesure les silences pour l'horodatage.
    last_audio: Option<Instant>,
    /// Paquets et octets de son partis depuis cette identification (rapport
    /// d'émetteur du son d'un direct) ; propres à la SSRC, donc remis à zéro
    /// avec elle, gardés par une reprise.
    audio_packets: u32,
    audio_octets: u32,
    /// Dernier rapport d'émetteur du son parti.
    audio_sr: Option<Instant>,
    /// La ligne du journal sur le rapport du son est écrite (une par identification).
    audio_sr_logged: bool,
    video: video::Link,
    /// Vidéo annoncée par `VoiceCtl::VideoState` : (largeur, hauteur, images/s).
    want_video: Option<(u32, u32, u32)>,
    /// Une image n'a pas pu partir (connexion ou DAVE pas prêts) : rien ne
    /// part plus avant une image clé, que les suivantes ne se décodent pas sans elle.
    video_gap: bool,
    /// `VideoHeld(true)` dit à l'encodeur de ne plus rien produire : la clé de
    /// bout en bout manque. Levé (`VideoHeld(false)`) quand elle arrive.
    video_held: bool,
    /// Image clé déjà demandée pour ce trou : une seule demande par trou, les
    /// images clés suivantes seraient jetées de la même façon.
    key_asked: bool,
    /// Dernier tic de la minuterie de réception vidéo (`None` : désarmée).
    video_tick: Option<Instant>,
    /// Mise en forme des images H.264 envoyées (SPS conforme, SPS et PPS aux images clés).
    h264: video::h264::Normalizer,
    /// Dernier état du chiffrement de bout en bout annoncé à l'appelant
    /// (gardé d'une identification à la suivante : la session DAVE aussi).
    told_e2ee: EndToEnd,
    /// « Je parle » a changé sans que le serveur l'ait appris (coupure) : à
    /// la reprise, les silences de fin partent avant l'annonce.
    speaking_moved: bool,
    /// Relevé des retours RTCP du serveur vocal (stab-video-09), pour le
    /// journal : observe sans agir. Remis à zéro à chaque ligne.
    rtcp: video::rtcp::Census,
    /// Validation des rapports d'émetteur d'un direct regardé (L112).
    sr: video::rtcp::SrFilter,
    rtcp_since: Option<Instant>,
    /// Plafond des lignes sur l'op 15 reçue (stab-video-03) ; remis à zéro
    /// avec l'identification, gardé par les reprises.
    server_wants: ServerWantsLog,
}

/// Intervalle entre deux lignes du relevé RTCP, par connexion.
const RTCP_EVERY: Duration = Duration::from_secs(60);

impl State {
    /// Ligne du relevé RTCP, si elle est due. `end` : fin de session, le
    /// relevé est toujours remis à zéro, et la ligne n'est rendue que si
    /// quelque chose est arrivé ou parti. Sinon : une par `RTCP_EVERY`, s'il
    /// est arrivé du RTCP ou parti de la vidéo (le son seul ne la déclenche pas).
    fn rtcp_due(&mut self, now: Instant, end: bool) -> Option<String> {
        let Some(since) = self.rtcp_since else {
            if end {
                self.rtcp = video::rtcp::Census::default();
            }
            return None;
        };
        let active = self.rtcp.received() || self.rtcp.video_sent > 0;
        let due = if end {
            active || self.rtcp.audio_sent > 0
        } else {
            now.saturating_duration_since(since) >= RTCP_EVERY && active
        };
        if !due && !end {
            return None;
        }
        let line = due.then(|| self.rtcp.text(now.saturating_duration_since(since).as_secs()));
        self.rtcp = video::rtcp::Census::default();
        self.rtcp_since = None;
        line
    }

    /// Rapport d'émetteur du son, s'il est dû : un par `rtcp::SR_EVERY` au
    /// plus, parti avec une trame à l'heure (`gap` : écart avec le paquet
    /// audio précédent). Juste après un envoi, `rtp_ts` est l'horodatage du
    /// paquet suivant, donc l'instant présent sur l'horloge du son (RFC 3550,
    /// 6.4.1) ; après un silence, il est déjà recalé par la règle d'écart.
    fn audio_report(&mut self, now: Instant, ntp: u64, gap: Duration) -> Option<Vec<u8>> {
        if self.audio_packets == 0 || gap < AUDIO_SR_MIN_GAP {
            return None;
        }
        if self.audio_sr.is_some_and(|t| now.saturating_duration_since(t) < video::rtcp::SR_EVERY) {
            return None;
        }
        self.audio_sr = Some(now);
        Some(video::rtcp::sender_report(self.ssrc, ntp, self.rtp_ts, self.audio_packets, self.audio_octets))
    }

    /// Message de contrôle reçu hors session (ouverture du WebSocket, attente
    /// avant une reprise) : le son et les images à envoyer sont jetés, le
    /// reste est retenu pour la session qui suit. Rend la raison de l'arrêt
    /// quand on raccroche.
    ///
    /// La file est lue en permanence : pendant l'ouverture d'une reprise
    /// (jusqu'à quinze secondes) elle ne l'était pas, ses 64 places se
    /// remplissaient de son, et « je me tais » ou « caméra coupée » étaient
    /// perdus (audit 0.1.53).
    fn idle(&mut self, c: Option<VoiceCtl>) -> Option<CloseReason> {
        match c {
            None | Some(VoiceCtl::Disconnect) => return Some(CloseReason::Requested),
            // Sur un direct, le Speaking « son partagé » reste posé (voir `set_speaking`).
            Some(VoiceCtl::Speaking(b)) => {
                if b != self.speaking && (b || !self.video.screen()) {
                    self.speaking = b;
                    self.speaking_moved = true;
                }
            }
            // Annoncée dans l'op 5 de la reprise (voir `send_speaking`).
            Some(VoiceCtl::Priority(b)) => self.priority = b,
            Some(VoiceCtl::VideoState { active, width, height, fps }) => self.want_video = active.then_some((width, height, fps)),
            // Retenues par personne ; l'op 15 part à l'op 12 de chacun.
            Some(VoiceCtl::SinkWants(w)) => {
                let _ = self.video.set_wants(&w);
            }
            // Une image jetée laisse un trou : la première à partir sera une
            // image clé (voir `send_video`).
            Some(VoiceCtl::Video(_)) => {
                crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.video_gap = true;
            }
            Some(VoiceCtl::Opus(_) | VoiceCtl::RequestKeyframe(_)) => {}
        }
        None
    }
}

/// Une session vocale est « stable » après ce multiple de l'attente de base
/// (15 s avec les réglages ordinaires).
const STABLE_FACTOR: u32 = 30;

enum End {
    /// Coupure à réparer par une reprise, et sa cause (pour le journal).
    Lost(Cause),
    Stop(CloseReason),
}

/// Pourquoi une connexion a été coupée : écrit dans la ligne « coupée » du
/// journal, que seul un mot par cause (jamais un texte venu du réseau) alimente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// Fermeture par le serveur, avec son code (absent : sans code).
    Close(Option<u16>),
    /// Erreur du WebSocket, ou flux terminé.
    Socket,
    /// Pas de Hello (op 8) après l'ouverture.
    NoHello,
    /// Battement envoyé, jamais accusé.
    NoAck,
    /// Ouverture du WebSocket expirée.
    OpenTimeout,
    /// Ouverture refusée par le serveur, avec son statut HTTP.
    OpenRefused(u16),
    /// Ouverture en échec (réseau, TLS, poignée de main).
    OpenFailed,
    /// Requête d'ouverture impossible à construire.
    BadRequest,
    /// Envoi impossible sur le WebSocket.
    SendFailed,
    /// Socket UDP impossible à lier ou à connecter.
    Udp,
    /// Adresse publique jamais découverte.
    Discovery,
}

impl Cause {
    fn text(self) -> String {
        match self {
            Cause::Close(Some(c)) => format!("fermeture par le serveur (code {c})"),
            Cause::Close(None) => "fermeture par le serveur (sans code)".into(),
            Cause::Socket => "erreur du WebSocket".into(),
            Cause::NoHello => "pas de Hello".into(),
            Cause::NoAck => "battement non accusé".into(),
            Cause::OpenTimeout => "ouverture expirée".into(),
            Cause::OpenRefused(s) => format!("ouverture refusée (statut HTTP {s})"),
            Cause::OpenFailed => "ouverture en échec".into(),
            Cause::BadRequest => "requête d'ouverture impossible".into(),
            Cause::SendFailed => "envoi impossible".into(),
            Cause::Udp => "socket UDP impossible".into(),
            Cause::Discovery => "adresse publique non découverte".into(),
        }
    }

    /// Refus HTTP à la poignée de main (4xx, dont 429) : réessayer vite ne servirait à rien.
    fn is_refusal(self) -> bool {
        matches!(self, Cause::OpenRefused(s) if (400..500).contains(&s))
    }

    /// Cause d'une ouverture de WebSocket en échec.
    fn of_open(e: &tokio_tungstenite::tungstenite::Error) -> Cause {
        match e {
            tokio_tungstenite::tungstenite::Error::Http(r) => Cause::OpenRefused(r.status().as_u16()),
            _ => Cause::OpenFailed,
        }
    }
}

/// Arrêt définitif, avec sa cause écrite au journal (un arrêt « injoignable »
/// ou « non pris en charge » a plusieurs origines).
fn stop(kind: &ConnKind, reason: CloseReason, why: &str) -> End {
    crate::sharelog::line(format_args!("{} : arrêt {reason:?} : {why}", label(kind)));
    End::Stop(reason)
}

/// Début des lignes du journal d'une connexion : l'appel et le direct passent
/// par la même tâche, rien d'autre ne les distinguerait.
/// Étiquette de la ligne de santé : les compteurs couvrent toutes les
/// connexions vocales ouvertes en même temps (appel et directs regardés).
const ETIQUETTE_SANTE: &str = "vocal (appel et directs)";

fn label(kind: &ConnKind) -> &'static str {
    match kind {
        ConnKind::Voice => "connexion (appel)",
        ConnKind::Stream { .. } => "connexion (direct)",
    }
}

/// L'op 15 reçue (Media Sink Wants, du serveur vers l'émetteur) a-t-elle sa
/// ligne générique « opération N reçue » ? Non : la parole (5), les battements
/// (6), l'accueil (8) et l'op 15, qui a son résumé en nombres.
fn generic_op_line(op: u8) -> bool {
    !matches!(op, 5 | 6 | 8 | 15)
}

/// Une valeur de l'op 15 : part de qualité voulue, de 0 à 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WantValue {
    Val(u8),
    /// Non entière, arrondie.
    Approx(u8),
    /// Au-dessus de 100.
    Over,
    /// Pas un nombre, non fini ou négatif.
    Bad,
}

fn read_want(v: &Value) -> WantValue {
    match v.as_f64() {
        Some(f) if f.is_finite() && f >= 0.0 => {
            if f > 100.0 {
                WantValue::Over
            } else if f.fract() != 0.0 {
                WantValue::Approx(f.round() as u8)
            } else {
                WantValue::Val(f as u8)
            }
        }
        _ => WantValue::Bad,
    }
}

/// Valeurs entières ou arrondies d'un groupe de clés.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WantGroup {
    n: u32,
    /// Sans sens si `n` vaut 0.
    min: u8,
    max: u8,
}

impl WantGroup {
    fn add(&mut self, v: WantValue) {
        let (WantValue::Val(x) | WantValue::Approx(x)) = v else { return };
        if self.n == 0 {
            (self.min, self.max) = (x, x);
        } else {
            self.min = self.min.min(x);
            self.max = self.max.max(x);
        }
        self.n = self.n.saturating_add(1);
    }
}

/// Résumé en nombres d'une op 15 reçue : jamais une SSRC ni un texte reçu.
#[derive(Debug, Default, PartialEq, Eq)]
struct ServerWants {
    ours: Option<WantValue>,
    audio: Option<WantValue>,
    any: Option<WantValue>,
    remote: WantGroup,
    other: WantGroup,
    over: u32,
    approx: u32,
    bad: u32,
    unknown: u32,
    pixels: u32,
    our_pixels: Option<u64>,
    not_object: bool,
}

/// Lit une op 15 (Media Sink Wants) sans rien en faire d'autre : un seul
/// passage, ni `unwrap` ni indexation.
fn read_server_wants(d: &Value, video_ssrc: u32, audio_ssrc: u32, is_remote: impl Fn(u32) -> bool) -> ServerWants {
    let mut w = ServerWants::default();
    let Some(obj) = d.as_object() else {
        w.not_object = true;
        return w;
    };
    for (key, v) in obj {
        if key == "pixelCounts" {
            match v.as_object() {
                Some(px) => {
                    w.pixels = u32::try_from(px.len()).unwrap_or(u32::MAX);
                    if video_ssrc != 0
                        && let Some(p) = px.get(&video_ssrc.to_string())
                    {
                        match p.as_f64() {
                            Some(f) if f.is_finite() && f >= 0.0 => w.our_pixels = Some(f.round() as u64),
                            _ => w.bad = w.bad.saturating_add(1),
                        }
                    }
                }
                None => w.unknown = w.unknown.saturating_add(1),
            }
            continue;
        }
        let val = read_want(v);
        if key == "any" {
            w.any = Some(val);
        } else if let Ok(s) = key.parse::<u32>() {
            if video_ssrc != 0 && s == video_ssrc {
                w.ours = Some(val);
            } else if audio_ssrc != 0 && s == audio_ssrc {
                w.audio = Some(val);
            } else if is_remote(s) {
                w.remote.add(val);
            } else {
                w.other.add(val);
            }
        } else {
            w.unknown = w.unknown.saturating_add(1);
            continue;
        }
        match val {
            WantValue::Over => w.over = w.over.saturating_add(1),
            WantValue::Approx(_) => w.approx = w.approx.saturating_add(1),
            WantValue::Bad => w.bad = w.bad.saturating_add(1),
            WantValue::Val(_) => {}
        }
    }
    w
}

/// Plafond des lignes de l'op 15 par identification.
const SERVER_WANTS_LINES: u32 = 60;

/// Lignes écrites pour l'op 15 reçue, et celles que le plafond a fait taire.
#[derive(Default)]
struct ServerWantsLog {
    written: u32,
    skipped: u32,
}

/// Drapeaux de l'op 5 que j'envoie : rien si je me tais ; le son d'un direct, ou le micro, auquel s'ajoute le drapeau 4 de la voix prioritaire (jamais sur un direct).
fn speaking_flags(on: bool, screen: bool, priority: bool) -> u64 {
    match (on, screen) {
        (false, _) => 0,
        (true, true) => SPEAKING_SOUNDSHARE,
        (true, false) if priority => SPEAKING_MICROPHONE | SPEAKING_PRIORITY,
        (true, false) => SPEAKING_MICROPHONE,
    }
}

fn want_text(v: Option<WantValue>, absent: &str) -> String {
    match v {
        None => absent.to_owned(),
        Some(WantValue::Val(n)) => n.to_string(),
        Some(WantValue::Approx(n)) => format!("≈ {n}"),
        Some(WantValue::Over) => "> 100".to_owned(),
        Some(WantValue::Bad) => "illisible".to_owned(),
    }
}

fn group_text(g: WantGroup) -> String {
    if g.n == 0 { "0".to_owned() } else { format!("{} ({} à {})", g.n, g.min, g.max) }
}

impl ServerWantsLog {
    /// Ligne du journal pour cette op 15, ou `None` au-delà du plafond.
    fn note(&mut self, w: &ServerWants, announced: Option<(u32, u32)>, others: usize) -> Option<String> {
        if self.written >= SERVER_WANTS_LINES {
            self.skipped = self.skipped.saturating_add(1);
            return None;
        }
        self.written += 1;
        let ann = announced.map_or_else(|| "non".to_owned(), |(w, h)| format!("{w}x{h}"));
        let mut s = if w.not_object {
            format!("op 15 reçue (n° {}) : forme inattendue (pas un objet) ; vidéo annoncée {ann} ; autres connectés {others}", self.written)
        } else {
            let px = w.our_pixels.map_or_else(|| "absente".to_owned(), |p| p.to_string());
            format!(
                "op 15 reçue (n° {}) : notre vidéo {} ; any {} ; notre son {} ; vidéos d'autres {} ; autres clés {} ; au-delà de 100 : {} ; non entières : {} ; illisibles : {} ; champs inconnus : {} ; pixels : {} entrées, notre vidéo {px} ; vidéo annoncée {ann} ; autres connectés {others}",
                self.written,
                want_text(w.ours, "absente"),
                want_text(w.any, "absent"),
                want_text(w.audio, "absent"),
                group_text(w.remote),
                group_text(w.other),
                w.over,
                w.approx,
                w.bad,
                w.unknown,
                w.pixels
            )
        };
        if self.written == SERVER_WANTS_LINES {
            s.push_str(" ; plafond atteint, les suivantes sont seulement comptées");
        }
        Some(s)
    }

    /// Ligne qui dit combien d'op 15 le plafond a fait taire, une seule fois.
    fn take_skipped(&mut self) -> Option<String> {
        (self.skipped > 0).then(|| format!("op 15 reçues sans ligne (plafond) : {}", std::mem::take(&mut self.skipped)))
    }
}

/// Attente avant l'essai suivant, `failures` échecs d'affilée : doublée à
/// chaque échec jusqu'à 32 fois la base. Après un refus HTTP d'un appel qui
/// a déjà été établi, bien plus longue (240 fois la base, 2 minutes avec les
/// réglages ordinaires) : le serveur dit non, inutile de l'importuner.
fn backoff(base: Duration, failures: u32, refused: bool) -> Duration {
    let step = base.saturating_mul(1 << failures.saturating_sub(1).min(5));
    if refused {
        step.max(base.saturating_mul(240))
    } else {
        step
    }
}

struct Ctx<'a> {
    p: &'a VoiceParams,
    cfg: &'a VoiceConfig,
    e2ee: &'a mut dyn FrameCrypto,
    ev: &'a mpsc::Sender<VoiceEvent>,
    st: State,
    /// Codec d'envoi annoncé à l'appelant (qui suppose H.264 tant qu'on ne lui dit rien).
    told_codec: Codec,
    /// `Reconnecting` a été annoncé, `Resumed` pas encore.
    reconnecting: bool,
    /// Ligne de santé du journal, toutes les 30 s (voir `voice::sante`).
    rapport: Rapporteur,
}

async fn drive(p: &VoiceParams, e2ee: &mut dyn FrameCrypto, cfg: &VoiceConfig, ctl: &mut mpsc::Receiver<VoiceCtl>, ev: &mpsc::Sender<VoiceEvent>) -> CloseReason {
    let Some(url) = cfg.hosts.url(&p.endpoint) else {
        crate::sharelog::line(format_args!("{} : point d'accès refusé par la vérification de l'adresse du serveur vocal (url) : {}", label(&p.kind), super::log_safe(&p.endpoint)));
        return CloseReason::BadEndpoint;
    };
    // Le lien vidéo sait dès l'ouverture si c'est un direct : la file de
    // contrôle est lue avant la première identification (voir `State::idle`).
    let video = video::Link::new(cfg.video_codecs.clone(), matches!(p.kind, ConnKind::Stream { .. }));
    let mut cx = Ctx { p, cfg, e2ee, ev, st: State { seq_ack: -1, video, ..State::default() }, told_codec: Codec::H264, reconnecting: false, rapport: Rapporteur::new(std::time::Instant::now()) };
    let lbl = label(&p.kind);
    // Les appels ne s'abandonnent pas : une fois établi, un appel se rouvre
    // tant que l'utilisateur ne raccroche pas (le direct garde sa limite).
    let call = matches!(p.kind, ConnKind::Voice);
    let mut established = false;
    let mut failures = 0u32;
    loop {
        // Réseau changé (Wi-Fi vers Ethernet, VPN) : la reprise garderait une
        // socket UDP liée à l'ancienne adresse, et l'appel paraîtrait connecté
        // en restant muet. On repart d'une identification neuve (audit 0.1.33).
        if cx.st.identified && cx.st.udp.as_ref().is_some_and(route_changed) {
            cx.st.identified = false;
        }
        let ws_cfg = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let began = Instant::now();
        let end = match crate::net::identity::ws_request(url.as_str(), &cfg.ws_headers) {
            Ok(req) => {
                // Ouverture plafonnée : une poignée de main qui ne répond plus ne
                // doit pas laisser l'appel « en cours de connexion » sans fin.
                let open = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async_with_config(req, Some(ws_cfg), false));
                tokio::pin!(open);
                // La file de contrôle reste lue pendant ce temps (voir `State::idle`).
                let opened = loop {
                    tokio::select! {
                        r = &mut open => break r,
                        c = ctl.recv() => {
                            if let Some(reason) = cx.st.idle(c) {
                                return reason;
                            }
                        }
                    }
                };
                match opened {
                    Ok(Ok((ws, _))) => session(ws, &mut cx, ctl).await,
                    Ok(Err(e)) => End::Lost(Cause::of_open(&e)),
                    Err(_) => End::Lost(Cause::OpenTimeout),
                }
            }
            Err(_) => End::Lost(Cause::BadRequest),
        };
        // Fin de session : le relevé des retours RTCP, puis les op 15 non écrites.
        if let Some(l) = cx.st.rtcp_due(Instant::now(), true) {
            crate::sharelog::line(format_args!("{lbl} : {l}"));
        }
        if let Some(l) = cx.st.server_wants.take_skipped() {
            crate::sharelog::line(format_args!("{lbl} : {l}"));
        }
        let cause = match end {
            End::Stop(reason) => {
                crate::sharelog::line(format_args!("{lbl} : arrêt ({reason:?}) après {} s", began.elapsed().as_secs()));
                return reason;
            }
            End::Lost(c) => c,
        };
        crate::sharelog::line(format_args!("{lbl} : coupée après {} s, échec n° {}, identifiée : {}, cause : {}", began.elapsed().as_secs(), failures + 1, cx.st.identified, cause.text()));
        // Une session ne remet le compteur à zéro que si elle a tenu : acceptée
        // puis refermée aussitôt par le serveur, elle se rouvrait deux à trois
        // fois par seconde, sans fin (audit 0.1.33 ; même garde que la
        // passerelle principale).
        let live = std::mem::take(&mut cx.st.live);
        established |= live;
        if live && began.elapsed() >= cfg.reconnect_base.saturating_mul(STABLE_FACTOR) {
            failures = 0;
        }
        failures = failures.saturating_add(1);
        // Le panneau cesse d'afficher « connecté » et la dernière latence.
        if established && !cx.reconnecting {
            cx.reconnecting = true;
            if cx.emit(VoiceEvent::Reconnecting).await.is_err() {
                return CloseReason::Requested;
            }
        }
        let beyond = failures > cfg.max_resumes;
        if beyond {
            if !(call && established) {
                crate::sharelog::line(format_args!("{lbl} : abandon après {failures} échecs"));
                return CloseReason::Unreachable;
            }
            // Reprises épuisées : nouvelle identification (op 0, nouvelle socket
            // et nouvelle découverte), qui peut avoir une route que la reprise n'a pas.
            cx.st.identified = false;
        }
        // Attente doublée à chaque échec, avec gigue (jamais à heure fixe).
        let wait = crate::net::backoff::equal_jitter(backoff(cfg.reconnect_base, failures, beyond && cause.is_refusal()), crate::net::backoff::unit());
        // Pendant l'attente, l'audio à envoyer est jeté ; une demande d'arrêt est servie.
        let deadline = Instant::now() + wait;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                c = ctl.recv() => {
                    if let Some(reason) = cx.st.idle(c) {
                        return reason;
                    }
                }
            }
        }
    }
}

/// L'adresse locale par laquelle on joint le serveur vocal n'est plus celle
/// de `sock`. Indéterminé (réseau coupé) : `false`, la reprise s'essaie.
fn route_changed(sock: &UdpSocket) -> bool {
    let (Ok(local), Ok(peer)) = (sock.local_addr(), sock.peer_addr()) else { return false };
    let any: SocketAddr = match peer {
        SocketAddr::V4(_) => (IpAddr::from([0, 0, 0, 0]), 0).into(),
        SocketAddr::V6(_) => (IpAddr::from([0u16; 8]), 0).into(),
    };
    // Rien n'est envoyé : « connecter » une socket UDP ne fait que choisir la route.
    let now = std::net::UdpSocket::bind(any).and_then(|p| p.connect(peer).and_then(|()| p.local_addr()));
    now.is_ok_and(|n| differs(local.ip(), n.ip()))
}

/// Deux adresses locales déterminées et différentes.
fn differs(old: IpAddr, now: IpAddr) -> bool {
    !old.is_unspecified() && !now.is_unspecified() && old != now
}

struct Heartbeat {
    interval: Duration,
    next: Instant,
    /// Nonce et départ du heartbeat sans accusé.
    pending: Option<(u64, Instant)>,
}

struct Discovery {
    mode: Mode,
    tries: u32,
    next: Instant,
}

async fn sleep_opt(at: Option<Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

/// Envoie un message sur le WebSocket vocal, au plus `limit` : un dépassement
/// est compté et vaut une perte de connexion (même suite qu'une erreur d'envoi).
async fn ws_send_within(ws: &mut Ws, m: WsMsg, limit: Duration, c: &Compteurs) -> Step {
    match tokio::time::timeout(limit, ws.send(m)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(End::Lost(Cause::SendFailed)),
        Err(_) => {
            Compteurs::incr(&c.envois_ws_hors_delai);
            Err(End::Lost(Cause::SendFailed))
        }
    }
}

async fn ws_send(ws: &mut Ws, m: WsMsg) -> Step {
    ws_send_within(ws, m, WS_SEND_TIMEOUT, &SANTE).await
}

/// Envoi UDP sans attente : si le système refuse (tampon d'envoi plein), le
/// paquet est jeté et compté. Rend vrai si le paquet est parti.
/// Tous les refus sont comptés (tampon plein, hôte injoignable, pas de
/// tampon système). Après un vrai `WouldBlock`, tokio efface la disponibilité
/// en écriture : le reste d'une rafale synchrone est alors jeté et compté sans
/// être essayé, jusqu'à ce que le pilote la redonne.
fn udp_try_send(sock: &UdpSocket, pkt: &[u8], c: &Compteurs) -> bool {
    match sock.try_send(pkt) {
        Ok(_) => true,
        Err(_) => {
            Compteurs::incr(&c.envois_refuses);
            false
        }
    }
}

/// Socket UDP vocale : tampons agrandis (le système peut plafonner ou refuser,
/// il garde alors sa valeur par défaut, sans erreur), non bloquante, liée à `local`.
fn bind_udp(local: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let domain = if local.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = sock.set_recv_buffer_size(UDP_RECV_BUFFER);
    let _ = sock.set_send_buffer_size(UDP_SEND_BUFFER);
    sock.set_nonblocking(true)?;
    sock.bind(&local.into())?;
    UdpSocket::from_std(sock.into())
}

async fn recv_udp(sock: Option<&UdpSocket>, buf: &mut [u8]) -> usize {
    match sock {
        // Une erreur (ICMP « port injoignable » sous Windows) n'arrête rien ;
        // une erreur qui dure (interface retirée) ne fait pas tourner la
        // boucle à vide pour autant.
        Some(s) => match s.recv(buf).await {
            Ok(n) => n,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                0
            }
        },
        None => std::future::pending().await,
    }
}

async fn session(mut ws: Ws, cx: &mut Ctx<'_>, ctl: &mut mpsc::Receiver<VoiceCtl>) -> End {
    let first = if cx.st.identified {
        json!({"op": 7, "d": {
            "server_id": cx.server_id(),
            "session_id": cx.p.session_id,
            "token": cx.p.token.expose(),
            "seq_ack": cx.st.seq_ack,
        }})
    } else {
        // Nouvelle identification : on repart de zéro (UDP, clé, participants).
        let screen = matches!(cx.p.kind, ConnKind::Stream { .. });
        let mut video = video::Link::new(cx.cfg.video_codecs.clone(), screen);
        // Ce qui a été demandé hors session vaut encore : les qualités voulues
        // (par personne) et le trou laissé par des images jetées. Lues pendant
        // l'ouverture, elles étaient oubliées ici : un direct regardé restait
        // sans image, et une caméra pouvait commencer par une image partielle.
        video.inherit_wants(&mut cx.st.video);
        cx.st = State { seq_ack: -1, speaking: cx.st.speaking, priority: cx.st.priority, want_video: cx.st.want_video, video, video_gap: cx.st.video_gap || !cx.st.pacer.is_empty(), video_held: cx.st.video_held, key_asked: cx.st.key_asked, told_e2ee: cx.st.told_e2ee, ..State::default() };
        let mut v = json!({"op": 0, "d": {
            "server_id": cx.server_id(),
            "user_id": cx.p.user_id.to_string(),
            "session_id": cx.p.session_id,
            "token": cx.p.token.expose(),
            "max_dave_protocol_version": cx.e2ee.max_protocol_version(),
        }});
        if cx.st.video.enabled() {
            v["d"]["video"] = json!(true);
            v["d"]["streams"] = video::identify_streams(screen);
        }
        if screen {
            v["d"]["channel_id"] = json!(cx.p.channel_id.to_string());
        }
        v
    };
    if let Err(end) = ws_send(&mut ws, WsMsg::text(first.to_string())).await {
        return end;
    }
    // Passerelle vocale ouverte, identification (ou reprise) partie : pur affichage.
    if let Err(end) = cx.emit(VoiceEvent::Step(Phase::Signaling)).await {
        return end;
    }
    let mut hb: Option<Heartbeat> = None;
    let mut disc: Option<Discovery> = None;
    let mut buf = vec![0u8; 2048];
    let hello_by = Instant::now() + HELLO_TIMEOUT;
    loop {
        let hb_at = hb.as_ref().map(|h| h.next);
        let disc_at = disc.as_ref().map(|d| d.next);
        // Le maintien part dès que plus rien n'est sorti depuis cinq secondes,
        // que l'on se croie en train de parler ou non : un « je me tais »
        // perdu laissait le routeur oublier la liaison, et l'on n'entendait
        // plus les autres pendant les silences (audit 0.1.53). Sur un direct,
        // où « son partagé » reste posé et où les images tiennent la liaison,
        // seulement hors émission, comme avant.
        let keeps = !cx.st.speaking || !cx.st.video.screen();
        let keep_at = if cx.st.cipher.is_some() && keeps { cx.st.last_rtp.map(|t| t + KEEPALIVE) } else { None };
        // Début du traitement du tour (après l'attente) : son retard est compté.
        let mut debut: Option<Instant> = None;
        // Minuterie de réception vidéo : armée seulement tant qu'un flux est reçu.
        let tick_at = if cx.st.video.receiving() { Some(*cx.st.video_tick.get_or_insert_with(Instant::now) + VIDEO_TICK) } else { cx.st.video_tick = None; None };
        let pace_at = cx.st.pacer.deadline();
        let step = tokio::select! {
            m = ws.next() => match m {
                Some(Ok(WsMsg::Text(t))) => {
                    debut = Some(Instant::now());
                    cx.on_json(&mut ws, t.as_str(), &mut hb, &mut disc).await
                }
                Some(Ok(WsMsg::Binary(b))) => {
                    debut = Some(Instant::now());
                    cx.on_binary(&mut ws, &b).await
                }
                Some(Ok(WsMsg::Close(f))) => {
                    let code = f.map(|f| u16::from(f.code));
                    match close_action(code) {
                        None => Err(End::Lost(Cause::Close(code))),
                        Some(r) => Err(End::Stop(r)),
                    }
                }
                Some(Ok(_)) => Ok(()),
                Some(Err(_)) | None => Err(End::Lost(Cause::Socket)),
            },
            _ = sleep_opt(hb_at) => {
                debut = Some(Instant::now());
                cx.heartbeat(&mut ws, &mut hb).await
            }
            // Pas de Hello : connexion muette, à reprendre.
            _ = tokio::time::sleep_until(hello_by), if hb.is_none() => Err(End::Lost(Cause::NoHello)),
            _ = sleep_opt(disc_at) => {
                debut = Some(Instant::now());
                cx.retry_discovery(&mut disc).await
            }
            _ = sleep_opt(tick_at) => {
                debut = Some(Instant::now());
                cx.st.video_tick = Some(Instant::now());
                cx.video_tick(&mut ws).await
            }
            // Suite d'une image étalée ou de renvois : l'UDP et le WebSocket restent lus entre-temps.
            _ = sleep_opt(pace_at) => {
                debut = Some(Instant::now());
                cx.pace_video()
            }
            // La trame de silence n'est jamais chiffrée de bout en bout.
            _ = sleep_opt(keep_at) => {
                debut = Some(Instant::now());
                cx.send_rtp(&rtp::SILENCE);
                Ok(())
            }
            c = ctl.recv() => match c {
                None | Some(VoiceCtl::Disconnect) => {
                    let _ = tokio::time::timeout(WS_SEND_TIMEOUT, ws.close(None)).await;
                    Err(End::Stop(CloseReason::Requested))
                }
                Some(VoiceCtl::Opus(f)) => {
                    debut = Some(Instant::now());
                    cx.send_audio(&mut ws, &f).await
                }
                Some(VoiceCtl::Speaking(b)) => {
                    debut = Some(Instant::now());
                    cx.set_speaking(&mut ws, b).await
                }
                Some(VoiceCtl::Priority(b)) => cx.set_priority(&mut ws, b).await,
                Some(VoiceCtl::Video(f)) => {
                    debut = Some(Instant::now());
                    cx.send_video(&f).await
                }
                Some(VoiceCtl::VideoState { active, width, height, fps }) => cx.set_video(&mut ws, active.then_some((width, height, fps))).await,
                Some(VoiceCtl::RequestKeyframe(user)) => {
                    if let Some(p) = cx.st.video.request_keyframe(user, std::time::Instant::now()) {
                        cx.send_rtcp(&p);
                    }
                    Ok(())
                }
                Some(VoiceCtl::SinkWants(w)) => match cx.st.video.set_wants(&w) {
                    Some(op) => Ctx::send(&mut ws, op).await,
                    None => Ok(()),
                },
            },
            n = recv_udp(cx.st.udp.as_ref(), &mut buf) => {
                if n > 0 {
                    Compteurs::incr(&SANTE.paquets_recus);
                }
                debut = Some(Instant::now());
                cx.on_udp(&mut ws, &buf[..n], &mut disc).await
            }
        };
        // Retard du tour : le traitement, sans l'attente des événements (les
        // images étalées attendent dans la file d'étalement, pas dans la boucle).
        if let Some(d) = debut {
            SANTE.retard_tour(d.elapsed());
        }
        if matches!(cx.p.kind, ConnKind::Voice) {
            cx.rapport.tick(std::time::Instant::now(), ETIQUETTE_SANTE);
        }
        if let Err(end) = step {
            return end;
        }
    }
}

type Step = Result<(), End>;

#[derive(Deserialize)]
struct Envelope {
    op: u8,
    #[serde(default)]
    d: Value,
    seq: Option<i64>,
}

fn snowflake(v: &Value) -> Option<u64> {
    match v {
        Value::String(s) => s.parse().ok(),
        v => v.as_u64(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Ctx<'_> {
    fn server_id(&self) -> String {
        self.p.guild_id.unwrap_or(self.p.channel_id).to_string()
    }

    async fn emit(&mut self, e: VoiceEvent) -> Step {
        self.ev.send(e).await.map_err(|_| End::Stop(CloseReason::Requested))
    }

    /// La connexion a abouti (Session Description ou Resumed) ; après une
    /// coupure annoncée, l'appelant apprend que c'est réparé.
    async fn mark_live(&mut self) -> Step {
        self.st.live = true;
        if std::mem::take(&mut self.reconnecting) {
            self.emit(VoiceEvent::Resumed).await?;
        }
        Ok(())
    }

    /// `video_codec` de la Session Description ou Update : l'encodeur est
    /// prévenu quand le codec d'envoi change (y compris d'une connexion à la
    /// suivante).
    async fn video_session(&mut self, d: &Value) -> Step {
        self.st.video.on_session(d);
        match self.st.video.send_codec() {
            Some(c) if c != self.told_codec => {
                self.told_codec = c;
                self.emit(VoiceEvent::SendCodec(c)).await
            }
            _ => Ok(()),
        }
    }

    async fn send(ws: &mut Ws, v: Value) -> Step {
        ws_send(ws, WsMsg::text(v.to_string())).await
    }

    async fn flush(ws: &mut Ws, out: Vec<Outgoing>) -> Step {
        for o in out {
            let m = match o {
                Outgoing::Json(v) => WsMsg::text(v.to_string()),
                Outgoing::Binary(op, data) => {
                    let mut b = Vec::with_capacity(1 + data.len());
                    b.push(op);
                    b.extend_from_slice(&data);
                    WsMsg::binary(b)
                }
            };
            ws_send(ws, m).await?;
        }
        Ok(())
    }

    async fn on_json(&mut self, ws: &mut Ws, text: &str, hb: &mut Option<Heartbeat>, disc: &mut Option<Discovery>) -> Step {
        let Ok(env) = serde_json::from_str::<Envelope>(text) else {
            return Ok(());
        };
        if let Some(s) = env.seq {
            self.st.seq_ack = s;
        }
        let d = &env.d;
        // Journal : tout sauf la parole (5), les battements (6), l'accueil (8)
        // et l'op 15, qui a sa ligne de résumé (plafonnée).
        if generic_op_line(env.op) {
            crate::sharelog::line(format_args!("{} : opération {} reçue", label(&self.p.kind), env.op));
        }
        match env.op {
            8 => {
                // Intervalle absent ou minuscule : jamais un battement par milliseconde.
                let ms = d["heartbeat_interval"].as_f64().unwrap_or(0.0).clamp(self.cfg.min_heartbeat.as_secs_f64() * 1000.0, 60_000.0);
                let interval = Duration::from_secs_f64(ms / 1000.0);
                *hb = Some(Heartbeat { interval, next: Instant::now() + interval, pending: None });
            }
            2 => return self.on_ready(d, disc).await,
            4 => {
                let mode = d["mode"].as_str().and_then(Mode::from_name).ok_or_else(|| stop(&self.p.kind, CloseReason::Unsupported, "mode de chiffrement inconnu"))?;
                let key: Option<Vec<u8>> = d["secret_key"].as_array().map(|a| a.iter().filter_map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect());
                let key: [u8; 32] = key.and_then(|k| k.try_into().ok()).ok_or_else(|| stop(&self.p.kind, CloseReason::Unsupported, "clé de session illisible"))?;
                self.st.cipher = Some(Cipher::new(mode, key).ok_or_else(|| stop(&self.p.kind, CloseReason::Unsupported, "clé de session refusée par le mode"))?);
                self.st.last_rtp = Some(Instant::now());
                let first = !self.st.identified;
                self.st.identified = true;
                self.mark_live().await?;
                let mut out = Vec::new();
                self.e2ee.on_op(4, Some(d), None, &mut out);
                Self::flush(ws, out).await?;
                // Avant « prêt » : l'appelant connaît l'état du chiffrement dès qu'il se dit connecté.
                self.tell_e2ee().await?;
                if self.st.speaking {
                    self.send_speaking(ws, true).await?;
                }
                self.video_session(d).await?;
                if let Some((w, h, fps)) = self.st.want_video
                    && self.st.video.enabled()
                {
                    self.announce_video(ws, w, h, fps).await?;
                }
                if first {
                    self.emit(VoiceEvent::Step(Phase::Media)).await?;
                    self.emit(VoiceEvent::Ready { ssrc: self.st.ssrc }).await?;
                }
            }
            5 => {
                if let (Some(user), Some(ssrc)) = (snowflake(&d["user_id"]), d["ssrc"].as_u64().and_then(|s| u32::try_from(s).ok())) {
                    self.st.ssrcs.insert(ssrc, user);
                    let flags = d["speaking"].as_u64().unwrap_or(0);
                    let speaking = flags != 0;
                    self.emit(VoiceEvent::Speaking { user_id: user, speaking }).await?;
                    // Drapeau 4 : la voix prioritaire d'un autre (jamais d'événement tant qu'aucune ne l'est).
                    let priority = flags & SPEAKING_PRIORITY != 0;
                    if priority != self.st.priority_users.contains(&user) {
                        if priority {
                            self.st.priority_users.insert(user);
                        } else {
                            self.st.priority_users.remove(&user);
                        }
                        self.emit(VoiceEvent::Priority { user_id: user, on: priority }).await?;
                    }
                }
            }
            6 => {
                if let Some(h) = hb.as_mut()
                    && let Some((nonce, at)) = h.pending
                    && d["t"].as_u64() == Some(nonce)
                {
                    h.pending = None;
                    let ms = u32::try_from(at.elapsed().as_millis()).unwrap_or(u32::MAX);
                    let now = Instant::now();
                    self.st.rtcp.beat(ms);
                    self.st.rtcp_since.get_or_insert(now);
                    self.rtcp_line(now);
                    self.emit(VoiceEvent::Ping(ms)).await?;
                }
            }
            15 => {
                // Media Sink Wants : lu pour le journal, sans aucun effet.
                let w = read_server_wants(d, self.st.video.video_ssrc(), self.st.ssrc, |s| self.st.video.owns(s));
                let announced = self.st.want_video.map(|(width, height, _)| (width, height));
                if let Some(l) = self.st.server_wants.note(&w, announced, self.st.users.len()) {
                    crate::sharelog::line(format_args!("{} : {l}", label(&self.p.kind)));
                }
            }
            9 => {
                self.mark_live().await?;
                // « Je parle » est redit à chaque reprise : un changement fait
                // pendant la coupure, ou parti sur la connexion mourante,
                // n'est pas arrivé au serveur. Sur un direct, « son partagé »
                // ne se retire pas (voir `set_speaking`).
                let moved = std::mem::take(&mut self.st.speaking_moved);
                if self.st.cipher.is_some() && (self.st.speaking || !self.st.video.screen()) {
                    if moved && !self.st.speaking {
                        for _ in 0..5 {
                            self.send_rtp(&rtp::SILENCE);
                        }
                    }
                    self.send_speaking(ws, self.st.speaking).await?;
                }
            }
            12 => {
                if let Some((user_id, active)) = self.st.video.on_video_op(d, self.p.user_id) {
                    // Nouvelle SSRC d'une personne dont la qualité est réglée : op 15 refaite.
                    if active
                        && self.st.video.wanted(user_id)
                        && let Some(op) = self.st.video.wants_op()
                    {
                        Self::send(ws, op).await?;
                    }
                    self.emit(VoiceEvent::VideoState { user_id, active }).await?;
                }
            }
            // Session Update : le codec vidéo à envoyer peut changer.
            14 => self.video_session(d).await?,
            11 => {
                let ids: Vec<u64> = d["user_ids"].as_array().map(|a| a.iter().filter_map(snowflake).collect()).unwrap_or_default();
                for id in ids {
                    if id != self.p.user_id && self.st.users.insert(id) {
                        self.emit(VoiceEvent::UserJoined(id)).await?;
                    }
                }
                self.users_changed();
            }
            13 => {
                if let Some(id) = snowflake(&d["user_id"]) {
                    self.st.ssrcs.retain(|_, u| *u != id);
                    // Parti en voix prioritaire : les autres voix remontent.
                    if self.st.priority_users.remove(&id) {
                        self.emit(VoiceEvent::Priority { user_id: id, on: false }).await?;
                    }
                    self.st.video.user_left(id);
                    if self.st.users.remove(&id) {
                        self.emit(VoiceEvent::UserLeft(id)).await?;
                    }
                    self.users_changed();
                }
            }
            op @ 21..=31 => {
                let mut out = Vec::new();
                self.e2ee.on_op(op, Some(d), None, &mut out);
                Self::flush(ws, out).await?;
                self.tell_e2ee().await?;
            }
            _ => {}
        }
        Ok(())
    }

    fn users_changed(&mut self) {
        let list: Vec<u64> = self.st.users.iter().copied().collect();
        self.e2ee.on_users(&list);
    }

    async fn on_ready(&mut self, d: &Value, disc: &mut Option<Discovery>) -> Step {
        let ssrc = d["ssrc"].as_u64().and_then(|s| u32::try_from(s).ok());
        let ip = d["ip"].as_str().and_then(|s| s.parse::<IpAddr>().ok());
        let port = d["port"].as_u64().and_then(|p| u16::try_from(p).ok());
        let (Some(ssrc), Some(ip), Some(port)) = (ssrc, ip, port) else {
            // Violation du protocole : l'arrêt reste, mais le champ manquant est dit.
            let missing = match (ssrc, ip, port) {
                (None, _, _) => "ssrc",
                (_, None, _) => "ip",
                _ => "port",
            };
            return Err(stop(&self.p.kind, CloseReason::Unreachable, &format!("Ready incomplet ({missing} absent ou illisible)")));
        };
        if !self.cfg.hosts.udp_ok(ip) {
            crate::sharelog::line(format_args!("{} : adresse UDP du Ready refusée par la vérification de l'adresse publique (udp_ok) : {}", label(&self.p.kind), super::log_safe(&ip.to_string())));
            return Err(End::Stop(CloseReason::BadEndpoint));
        }
        let modes: Vec<&str> = d["modes"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let mode = Mode::choose(&modes).ok_or_else(|| stop(&self.p.kind, CloseReason::Unsupported, "aucun mode de chiffrement commun"))?;
        let local: SocketAddr = match (self.cfg.hosts, ip) {
            // Tests : jamais d'écoute hors de la boucle locale.
            (super::VoiceHosts::Loopback, _) => (IpAddr::from([127, 0, 0, 1]), 0).into(),
            (_, IpAddr::V4(_)) => (IpAddr::from([0, 0, 0, 0]), 0).into(),
            (_, IpAddr::V6(_)) => (IpAddr::from([0u16; 8]), 0).into(),
        };
        let sock = bind_udp(local).map_err(|_| End::Lost(Cause::Udp))?;
        let sref = socket2::SockRef::from(&sock);
        crate::sharelog::line(format_args!("{} : tampons UDP relus : réception {} octets, envoi {} octets", label(&self.p.kind), sref.recv_buffer_size().unwrap_or(0), sref.send_buffer_size().unwrap_or(0)));
        // Socket « connectée » : seuls les paquets du serveur vocal sont lus.
        sock.connect((ip, port)).await.map_err(|_| End::Lost(Cause::Udp))?;
        let _ = sock.send(&rtp::discovery_request(ssrc)).await;
        self.st.ssrc = ssrc;
        self.st.video.on_ready(d, ssrc);
        self.st.udp = Some(sock);
        *disc = Some(Discovery { mode, tries: 1, next: Instant::now() + self.cfg.discovery_timeout });
        self.emit(VoiceEvent::Step(Phase::Network { tries: 1 })).await?;
        Ok(())
    }

    async fn retry_discovery(&mut self, disc: &mut Option<Discovery>) -> Step {
        let Some(d) = disc.as_mut() else { return Ok(()) };
        if d.tries >= DISCOVERY_TRIES {
            return Err(End::Lost(Cause::Discovery));
        }
        d.tries += 1;
        d.next = Instant::now() + self.cfg.discovery_timeout;
        if let Some(s) = &self.st.udp {
            let _ = s.send(&rtp::discovery_request(self.st.ssrc)).await;
        }
        let tries = u8::try_from(d.tries).unwrap_or(u8::MAX);
        self.emit(VoiceEvent::Step(Phase::Network { tries })).await?;
        Ok(())
    }

    async fn on_binary(&mut self, ws: &mut Ws, b: &[u8]) -> Step {
        // Serveur → client : séquence (16 bits), opcode, charge utile.
        if b.len() < 3 {
            return Ok(());
        }
        self.st.seq_ack = i64::from(u16::from_be_bytes([b[0], b[1]]));
        let op = b[2];
        crate::sharelog::line(format_args!("{} : opération binaire {op} reçue ({} octets)", label(&self.p.kind), b.len()));
        if (21..=31).contains(&op) {
            let mut out = Vec::new();
            self.e2ee.on_op(op, None, Some(&b[3..]), &mut out);
            Self::flush(ws, out).await?;
            self.tell_e2ee().await?;
        }
        Ok(())
    }

    /// Annonce l'état du chiffrement de bout en bout quand il a changé.
    async fn tell_e2ee(&mut self) -> Step {
        let now = self.e2ee.end_to_end();
        // La clé est arrivée : l'encodeur reprend, sur une image clé servie tout de suite.
        if self.st.video_held && now != EndToEnd::Pending {
            self.st.video_held = false;
            self.st.key_asked = false;
            crate::sharelog::line(format_args!("vidéo : la clé de bout en bout est là, l'envoi reprend"));
            self.emit(VoiceEvent::VideoHeld(false)).await?;
        }
        if now == self.st.told_e2ee {
            return Ok(());
        }
        self.st.told_e2ee = now;
        self.emit(VoiceEvent::EndToEnd(now)).await
    }

    async fn heartbeat(&mut self, ws: &mut Ws, hb: &mut Option<Heartbeat>) -> Step {
        let Some(h) = hb.as_mut() else { return Ok(()) };
        // Heartbeat précédent jamais accusé : connexion morte, on reprend.
        if h.pending.is_some() {
            return Err(End::Lost(Cause::NoAck));
        }
        let nonce = now_ms();
        h.pending = Some((nonce, Instant::now()));
        h.next = Instant::now() + h.interval;
        Self::send(ws, json!({"op": 3, "d": {"t": nonce, "seq_ack": self.st.seq_ack}})).await
    }

    async fn on_udp(&mut self, ws: &mut Ws, pkt: &[u8], disc: &mut Option<Discovery>) -> Step {
        if let Some(d) = disc.as_ref() {
            if let Some((address, port)) = rtp::discovery_response(pkt) {
                let mode = d.mode;
                *disc = None;
                let mut select = json!({"op": 1, "d": {"protocol": "udp", "data": {"address": address, "port": port, "mode": mode.name()}}});
                if self.st.video.enabled() {
                    select["d"]["codecs"] = video::select_codecs(self.st.video.offers());
                }
                return Self::send(ws, select).await;
            }
            return Ok(());
        }
        if rtp::is_rtcp(pkt) {
            return self.on_rtcp(pkt).await;
        }
        if let Some(p) = rtp::parse_any(pkt)
            && p.payload_type != rtp::PAYLOAD_TYPE
        {
            return self.on_video_rtp(&p).await;
        }
        let (Some(cipher), Some(p)) = (self.st.cipher.as_ref(), rtp::parse(pkt)) else {
            return Ok(());
        };
        self.st.heard.tick(Instant::now());
        let Some(&user_id) = self.st.ssrcs.get(&p.ssrc) else {
            self.st.heard.unknown += 1;
            return Ok(());
        };
        if self.st.video.screen() {
            self.st.sr.note_rtp(p.ssrc, p.timestamp, 48_000);
        }
        let Some((frame, transport)) = p.open_with_transport(cipher) else {
            self.st.heard.sealed += 1;
            return Ok(());
        };
        // Le son partage le numéro de transport de la vidéo (retour de transport).
        if let Some(seq) = transport
            && self.st.video.receiving()
        {
            self.st.video.on_transport(seq, std::time::Instant::now());
        }
        // La trame de silence n'est jamais chiffrée de bout en bout.
        let opus = if frame == rtp::SILENCE {
            frame
        } else {
            match self.e2ee.decrypt(user_id, &frame) {
                Some(f) => f,
                None => {
                    self.st.heard.e2ee += 1;
                    return Ok(());
                }
            }
        };
        // Lecteur en retard : la trame est perdue plutôt que de bloquer le réseau.
        match self.ev.try_send(VoiceEvent::Audio { user_id, seq: p.seq, timestamp: p.timestamp, opus }) {
            Err(mpsc::error::TrySendError::Closed(_)) => Err(End::Stop(CloseReason::Requested)),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.st.heard.full += 1;
                Ok(())
            }
            Ok(()) => {
                self.st.heard.played += 1;
                Ok(())
            }
        }
    }

    /// Op 12 qui annonce notre vidéo. Sur la connexion d'un direct, une op 5
    /// la précède toujours, même sans son partagé : le serveur veut un
    /// Speaking avant toute donnée, et sans lui ceux qui regardent
    /// n'obtiennent pas l'image.
    async fn announce_video(&mut self, ws: &mut Ws, w: u32, h: u32, fps: u32) -> Step {
        if self.st.video.screen() && !self.st.speaking {
            Self::send(ws, json!({"op": 5, "d": {"speaking": SPEAKING_SOUNDSHARE, "delay": 0, "ssrc": self.st.ssrc}})).await?;
        }
        Self::send(ws, self.st.video.set_state(true, w, h, fps)).await?;
        // Des images ont été jetées faute de vidéo annoncée : la première image
        // clé qui suit n'attend pas l'écart minimal entre deux images clés.
        if self.st.video_gap && !self.st.video_held {
            self.st.key_asked = false;
            self.emit(VoiceEvent::KeyframeNow).await?;
        }
        Ok(())
    }

    /// Paquet vidéo ou RTX : extension de délai de lecture ajoutée, puis scellé.
    fn send_video_pkt(&mut self, p: &video::send::RtpOut) {
        let mut header = [0u8; rtp::HEADER_LEN + 4];
        header[..rtp::HEADER_LEN].copy_from_slice(&p.header);
        header[0] |= 0x10;
        header[rtp::HEADER_LEN..].copy_from_slice(&VIDEO_EXT_PREAMBLE);
        let mut body = Vec::with_capacity(4 + p.payload.len());
        body.extend_from_slice(&VIDEO_EXT_PLAYOUT);
        body.extend_from_slice(&p.payload);
        self.send_sealed(&header, &body);
    }

    async fn send_speaking(&mut self, ws: &mut Ws, on: bool) -> Step {
        let flags = speaking_flags(on, self.st.video.screen(), self.st.priority);
        Self::send(ws, json!({"op": 5, "d": {"speaking": flags, "delay": 0, "ssrc": self.st.ssrc}})).await
    }

    /// La voix prioritaire change : si je parle, l'op 5 est redite avec (ou sans) le drapeau 4.
    async fn set_priority(&mut self, ws: &mut Ws, on: bool) -> Step {
        if on == self.st.priority {
            return Ok(());
        }
        self.st.priority = on;
        if self.st.speaking && self.st.cipher.is_some() && !self.st.video.screen() {
            self.send_speaking(ws, true).await?;
        }
        Ok(())
    }

    async fn set_speaking(&mut self, ws: &mut Ws, on: bool) -> Step {
        if on == self.st.speaking {
            return Ok(());
        }
        // Sur un direct, le Speaking « son partagé » reste posé quand le son
        // de l'écran se tait : le retirer (op 5 à zéro) laissait le direct
        // charger sans fin chez ceux qui regardent, dès que « Partager le
        // son » était activé (constaté par l'utilisateur, 0.1.29). Les
        // silences de fin partent quand même.
        if !on && self.st.video.screen() {
            if self.st.cipher.is_some() {
                for _ in 0..5 {
                    self.send_rtp(&rtp::SILENCE);
                }
            }
            return Ok(());
        }
        self.st.speaking = on;
        if self.st.cipher.is_none() {
            // Envoyé avec la clé de session (Session Description).
            return Ok(());
        }
        // Tant que l'annonce n'est pas partie, elle reste due (connexion qui tombe ici).
        self.st.speaking_moved = true;
        if !on {
            for _ in 0..5 {
                self.send_rtp(&rtp::SILENCE);
            }
        }
        self.send_speaking(ws, on).await?;
        self.st.speaking_moved = false;
        Ok(())
    }

    async fn send_audio(&mut self, ws: &mut Ws, opus: &[u8]) -> Step {
        if self.st.cipher.is_none() {
            return Ok(());
        }
        // Le serveur exige un Speaking avant tout audio.
        if !self.st.speaking {
            self.st.speaking = true;
            self.send_speaking(ws, true).await?;
        }
        if let Some(frame) = self.e2ee.encrypt(opus)
            && let Some(gap) = self.send_rtp(&frame)
            && self.st.video.screen()
            && let Some(sr) = self.st.audio_report(Instant::now(), video::rtcp::ntp_now(), gap)
        {
            self.send_rtcp(&sr);
            if !std::mem::replace(&mut self.st.audio_sr_logged, true) {
                crate::sharelog::line(format_args!("{} : rapport d'émetteur du son envoyé (toutes les 5 s)", label(&self.p.kind)));
            }
        }
        Ok(())
    }

    /// Envoie un paquet audio. Rend l'écart avec le paquet audio précédent
    /// (`Duration::MAX` pour le premier), ou `None` si rien n'est parti.
    fn send_rtp(&mut self, payload: &[u8]) -> Option<Duration> {
        let (Some(cipher), Some(sock)) = (self.st.cipher.as_ref(), self.st.udp.as_ref()) else { return None };
        // L'horodatage suit l'horloge du micro, silences compris : après un
        // silence (porte de voix fermée, DTX d'Opus), il saute la durée
        // écoulée. Sans ce saut, chaque reprise de parole paraît très en
        // retard à ceux qui écoutent, et leur tampon de lecture s'allonge :
        // ma voix leur arrivait avec un délai (constaté par l'utilisateur, 0.1.23).
        let now = Instant::now();
        let mut gap = Duration::MAX;
        if let Some(prev) = self.st.last_audio {
            gap = now.saturating_duration_since(prev);
            let frames = (gap.as_millis() as u64 + 10) / AUDIO_FRAME.as_millis() as u64;
            if frames >= AUDIO_GAP_FRAMES {
                let skipped = u32::try_from(frames - 1).unwrap_or(u32::MAX);
                self.st.rtp_ts = self.st.rtp_ts.wrapping_add(skipped.wrapping_mul(rtp::FRAME_SAMPLES));
            }
        }
        self.st.last_audio = Some(now);
        let header = rtp::header(self.st.rtp_seq, self.st.rtp_ts, self.st.ssrc);
        let mut sent = None;
        if let Some(pkt) = cipher.seal(&header, payload, self.st.nonce)
            && udp_try_send(sock, &pkt, &SANTE)
        {
            // Comptés pour le rapport d'émetteur : charge reçue, avant le chiffrement de transport.
            self.st.audio_packets = self.st.audio_packets.wrapping_add(1);
            self.st.audio_octets = self.st.audio_octets.wrapping_add(payload.len() as u32);
            self.st.rtcp.audio_sent = self.st.rtcp.audio_sent.saturating_add(1);
            self.st.rtcp_since.get_or_insert_with(Instant::now);
            sent = Some(gap);
        }
        self.st.last_rtp = Some(Instant::now());
        self.st.rtp_seq = self.st.rtp_seq.wrapping_add(1);
        self.st.rtp_ts = self.st.rtp_ts.wrapping_add(rtp::FRAME_SAMPLES);
        self.st.nonce = self.st.nonce.wrapping_add(1);
        sent
    }

    /// Paquet RTP vidéo ou RTX déjà construit : chiffrement de transport et envoi.
    fn send_sealed(&mut self, header: &[u8], payload: &[u8]) {
        let (Some(cipher), Some(sock)) = (self.st.cipher.as_ref(), self.st.udp.as_ref()) else { return };
        if let Some(pkt) = cipher.seal(header, payload, self.st.nonce) {
            udp_try_send(sock, &pkt, &SANTE);
        }
        self.st.nonce = self.st.nonce.wrapping_add(1);
    }

    fn send_rtcp(&mut self, plain: &[u8]) {
        let (Some(cipher), Some(sock)) = (self.st.cipher.as_ref(), self.st.udp.as_ref()) else { return };
        if let Some(pkt) = video::rtcp::seal(cipher, plain, self.st.nonce) {
            udp_try_send(sock, &pkt, &SANTE);
        }
        self.st.nonce = self.st.nonce.wrapping_add(1);
    }

    async fn set_video(&mut self, ws: &mut Ws, want: Option<(u32, u32, u32)>) -> Step {
        self.st.want_video = want;
        if self.st.cipher.is_none() || !self.st.video.enabled() {
            // Envoyé avec la clé de session (Session Description).
            return Ok(());
        }
        match want {
            Some((w, h, fps)) => self.announce_video(ws, w, h, fps).await,
            None => Self::send(ws, self.st.video.set_state(false, 0, 0, 0)).await,
        }
    }

    async fn send_video(&mut self, f: &EncodedFrame) -> Step {
        if self.st.cipher.is_none() || self.st.want_video.is_none() {
            if !self.st.video_gap {
                crate::sharelog::line(format_args!("vidéo : images jetées (clé de transport : {}, vidéo annoncée : {})", self.st.cipher.is_some(), self.st.want_video.is_some()));
            }
            crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.st.video_gap = true;
            return Ok(());
        }
        // Après une image perdue, la première à partir est une image clé : elle
        // est demandée à l'encodeur, et les images intermédiaires sont jetées.
        if self.st.video_gap && !f.keyframe {
            crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Une seule demande par trou : l'encodeur la garde, les suivantes
            // ne feraient que lui faire produire des images clés jetées aussi.
            if self.st.key_asked {
                return Ok(());
            }
            // Posée seulement si la demande est partie : file d'événements pleine, la suivante réessaie.
            return match self.ev.try_send(VoiceEvent::KeyframeRequested) {
                Err(mpsc::error::TrySendError::Closed(_)) => Err(End::Stop(CloseReason::Requested)),
                Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
                Ok(()) => {
                    self.st.key_asked = true;
                    Ok(())
                }
            };
        }
        // File bloquée : vidée avant la mise en file de la nouvelle image. Une
        // image clé repart d'une file neuve sans demande ; une delta, qui ne se
        // décode pas sans ce qui est jeté, est jetée aussi.
        if self.drop_stalled(Instant::now()) && !f.keyframe {
            self.st.video_gap = true;
            self.st.key_asked = false;
            return Ok(());
        }
        // DAVE pas encore prêt : l'image ne part pas (jamais en clair).
        // H.264 : mis en forme avant le chiffrement, que les clients
        // officiels n'aient pas à réécrire le SPS (ce qui casserait DAVE).
        let plain = match f.codec {
            Codec::H264 => std::borrow::Cow::Owned(self.st.h264.frame(&f.data)),
            _ => std::borrow::Cow::Borrowed(f.data.as_slice()),
        };
        let Some(data) = self.e2ee.encrypt_video(f.codec, &plain) else {
            if !self.st.video_gap {
                crate::sharelog::line(format_args!("vidéo : images jetées (chiffrement de bout en bout sans clé)"));
            }
            crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.st.video_gap = true;
            // L'encodeur cesse de produire des images que rien ne peut emporter,
            // mais seulement faute de clé : tout autre échec garde l'ancien trou.
            if self.e2ee.end_to_end() == EndToEnd::Pending && !std::mem::replace(&mut self.st.video_held, true) {
                return self.emit(VoiceEvent::VideoHeld(true)).await;
            }
            return Ok(());
        };
        self.st.key_asked = false;
        if self.st.video_gap {
            crate::sharelog::line(format_args!("vidéo : l'envoi reprend sur une image clé de {} octets", f.data.len()));
        }
        crate::sharelog::SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.st.video_gap = false;
        let (pkts, sr) = self.st.video.send_frame(f.codec, f.ts90k, &data, std::time::Instant::now());
        if !pkts.is_empty() {
            self.st.rtcp.video_sent = self.st.rtcp.video_sent.saturating_add(pkts.len() as u64);
            self.st.rtcp_since.get_or_insert_with(Instant::now);
        }
        // Envoi étalé hors de la boucle : l'avance initiale part tout de suite,
        // la suite à chaque échéance du `Pacer`.
        let now = Instant::now();
        let rate = self.st.video.pace_rate();
        if self.st.pacer.queue(pkts, now, rate, f.keyframe) {
            // Trop de retard : l'ancienne file est jetée, et la nouvelle image avec
            // si elle n'est pas une image clé (la suivante en demandera une).
            crate::sharelog::line(format_args!("vidéo : file d'envoi en retard de plus d'une seconde, abandonnée"));
            crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if !f.keyframe {
                self.st.video_gap = true;
                self.st.key_asked = false;
            }
        }
        self.pace_video()?;
        if let Some(sr) = sr {
            self.send_rtcp(&sr);
        }
        Ok(())
    }

    /// Vide la file d'envoi si elle n'avance plus depuis une demi-seconde.
    /// Rend `true` si des paquets d'image ont été jetés : le flux est alors
    /// coupé (l'appelant décide de la reprise) ; jeter seulement des renvois
    /// n'y change rien.
    fn drop_stalled(&mut self, now: Instant) -> bool {
        if !self.st.pacer.stalled(now) {
            return false;
        }
        crate::sharelog::line(format_args!("vidéo : file d'envoi bloquée plus de 500 ms, abandonnée"));
        crate::sharelog::GAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.st.pacer.clear()
    }

    /// Envoie ce que le crédit de l'étalement permet, et abandonne la file si
    /// elle n'avance plus depuis une demi-seconde (l'image clé qui suit est
    /// demandée par le chemin des images jetées).
    fn pace_video(&mut self) -> Step {
        let now = Instant::now();
        if self.st.pacer.stalled(now) {
            if self.drop_stalled(now) {
                self.st.video_gap = true;
                self.st.key_asked = false;
            }
            return Ok(());
        }
        let rate = self.st.video.pace_rate();
        for p in self.st.pacer.next_batch(now, rate) {
            self.send_video_pkt(&p);
        }
        Ok(())
    }

    /// Écrit la ligne du relevé RTCP si elle est due (au plus une par minute).
    fn rtcp_line(&mut self, now: Instant) {
        if let Some(l) = self.st.rtcp_due(now, false) {
            crate::sharelog::line(format_args!("{} : {l}", label(&self.p.kind)));
        }
    }

    /// RTCP : seuls les NACK, PLI et FIR visant notre vidéo agissent ; le reste
    /// (rapports de réception, REMB, RTCP non authentifié) n'agit sur rien,
    /// mais est compté pour le journal (`Census`). Les rapports d'émetteur
    /// des flux regardés servent aussi à nos propres rapports de réception.
    async fn on_rtcp(&mut self, pkt: &[u8]) -> Step {
        let now = Instant::now();
        self.st.rtcp_since.get_or_insert(now);
        let Some(plain) = self.st.cipher.as_ref().and_then(|c| video::rtcp::open(c, pkt)) else {
            self.st.rtcp.refused(pkt);
            self.rtcp_line(now);
            return Ok(());
        };
        let mine = video::rtcp::Mine { audio: self.st.ssrc, video: self.st.video.video_ssrc(), rtx: self.st.video.rtx_ssrc() };
        self.st.rtcp.opened(&plain, mine, video::rtcp::ntp_now());
        // Perte sur mon son (événement perdable : le suivant en dira autant).
        if let Some(loss) = self.st.rtcp.take_audio_loss() {
            let _ = self.ev.try_send(VoiceEvent::AudioLoss(loss));
        }
        if self.st.video.screen() {
            self.sender_reports(&plain);
        }
        let fb = self.st.video.on_rtcp(&plain);
        self.st.rtcp.nacked = self.st.rtcp.nacked.saturating_add(fb.retransmit.len() as u64);
        self.rtcp_line(now);
        // Plafond par demande : sous de fortes pertes, tout renvoyer d'un
        // trait (des milliers de paquets) ne fait qu'aggraver l'engorgement.
        // Les renvois partent étalés, sur la part de débit qui leur est réservée.
        let lost = fb.retransmit.len();
        let rate = self.st.video.pace_rate();
        self.st.pacer.queue_repairs(fb.retransmit.into_iter().take(MAX_RTX), now, rate);
        self.pace_video()?;
        // Pertes dites à l'encodeur, qui baisse son débit (événement perdable).
        if lost > 0 {
            let _ = self.ev.try_send(VoiceEvent::VideoLoss(lost as u32));
        }
        if fb.keyframe {
            crate::sharelog::PLI.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if fb.keyframe && let Err(mpsc::error::TrySendError::Closed(_)) = self.ev.try_send(VoiceEvent::KeyframeRequested) {
            return Err(End::Stop(CloseReason::Requested));
        }
        Ok(())
    }

    /// Rapports d'émetteur du son et de l'image d'un direct regardé, validés
    /// puis transmis à la synchronisation (événement perdable : un rapport
    /// manqué est remplacé cinq secondes plus tard).
    fn sender_reports(&mut self, plain: &[u8]) {
        for sr in video::rtcp::sender_infos(plain) {
            if sr.ssrc == self.st.ssrc {
                continue;
            }
            let (user_id, video) = match (self.st.ssrcs.get(&sr.ssrc), self.st.video.user_of(sr.ssrc)) {
                (Some(&u), _) => (u, false),
                (None, Some(u)) => (u, true),
                (None, None) => continue,
            };
            let valid = self.st.sr.accept(sr.ssrc, sr.ntp, sr.rtp);
            let _ = self.ev.try_send(VoiceEvent::SenderReport { user_id, video, ntp: sr.ntp, rtp: sr.rtp, valid });
        }
    }

    /// Tic de la minuterie vidéo : relances, images rendues par un abandon,
    /// chien de garde et op 15 périodique.
    async fn video_tick(&mut self, ws: &mut Ws) -> Step {
        if self.st.cipher.is_none() {
            return Ok(());
        }
        // Les clés de bout en bout sont arrivées : l'image clé attendue est redemandée.
        let e2ee = &self.e2ee;
        self.st.video.keys_ready(|user| e2ee.media_keys_ready(user));
        let t = self.st.video.tick(std::time::Instant::now());
        for c in &t.rtcp {
            self.send_rtcp(c);
        }
        for r in t.received {
            self.deliver_video(r)?;
        }
        match t.wants {
            Some(op) => Self::send(ws, op).await,
            None => Ok(()),
        }
    }

    async fn on_video_rtp(&mut self, p: &rtp::Packet<'_>) -> Step {
        let now = std::time::Instant::now();
        if !self.st.video.owns(p.ssrc) {
            // Pas un flux regardé, mais il porte un numéro du retour de
            // transport : sans lui, ce numéro passerait pour une perte.
            if self.st.video.receiving()
                && let Some((_, Some(seq))) = self.st.cipher.as_ref().and_then(|c| p.open_with_transport(c))
            {
                self.st.video.on_transport(seq, now);
            }
            return Ok(());
        }
        let Some((payload, transport)) = self.st.cipher.as_ref().and_then(|c| p.open_with_transport(c)) else { return Ok(()) };
        if let Some(seq) = transport {
            self.st.video.on_transport(seq, now);
        }
        if self.st.video.screen() && self.st.video.user_of(p.ssrc).is_some() {
            self.st.sr.note_rtp(p.ssrc, p.timestamp, 90_000);
        }
        let Some(r) = self.st.video.on_rtp(video::RtpMeta { ssrc: p.ssrc, payload_type: p.payload_type, seq: p.seq, ts: p.timestamp, marker: p.marker }, &payload, now) else { return Ok(()) };
        self.deliver_video(r)
    }

    /// Envoie les RTCP d'un flux et remet ses images au décodeur.
    fn deliver_video(&mut self, r: video::Received) -> Step {
        for c in &r.rtcp {
            self.send_rtcp(c);
        }
        let Some(codec) = r.codec else { return Ok(()) };
        for f in r.frames {
            // Image illisible ou perdue faute de place : le décodeur attendra une image clé.
            let Some(data) = self.e2ee.decrypt_video(r.user_id, codec, &f.data) else {
                if self.e2ee.media_keys_ready(r.user_id) {
                    // Les clés sont là et l'image ne passe pas : une vraie panne, comptée.
                    self.st.video.note_decrypt_failure(r.user_id);
                    self.st.video.lost_frame(r.user_id);
                } else {
                    // Transition de groupe ou personne hors du groupe : pas de PLI en boucle
                    // avant l'installation des clés.
                    self.st.video.lost_frame_waiting_keys(r.user_id);
                }
                continue;
            };
            let frame = EncodedFrame { codec, keyframe: f.keyframe, ts90k: f.ts, data };
            match self.ev.try_send(VoiceEvent::Video { user_id: r.user_id, frame }) {
                Err(mpsc::error::TrySendError::Closed(_)) => return Err(End::Stop(CloseReason::Requested)),
                Err(mpsc::error::TrySendError::Full(_)) => self.st.video.lost_frame(r.user_id),
                Ok(()) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    /// Drapeaux de l'op 5 : 0 si je me tais, 1 le micro, 5 le micro en voix prioritaire (4 | 1),
    /// 2 le son d'un direct, sans jamais le drapeau 4 (la voix prioritaire est celle du micro).
    #[test]
    fn speaking_flags_add_the_priority_bit_to_the_microphone_only() {
        assert_eq!(speaking_flags(false, false, false), 0);
        assert_eq!(speaking_flags(false, false, true), 0, "je me tais : pas de drapeau, prioritaire ou non");
        assert_eq!(speaking_flags(true, false, false), 1);
        assert_eq!(speaking_flags(true, false, true), 5);
        assert_eq!(speaking_flags(true, true, true), 2, "le son d'un direct reste « son partagé »");
        assert_eq!(speaking_flags(true, true, false), 2);
    }

    /// Hors session, la voix prioritaire demandée est retenue pour l'op 5 de la reprise.
    #[test]
    fn priority_asked_while_the_connection_is_down_is_kept() {
        let mut st = State::default();
        assert_eq!(st.idle(Some(VoiceCtl::Priority(true))), None);
        assert!(st.priority);
        assert_eq!(st.idle(Some(VoiceCtl::Priority(false))), None);
        assert!(!st.priority);
    }

    /// Hors session, rien n'est perdu de ce qui compte : « je me tais », la
    /// vidéo voulue, l'arrêt. Le son et les images à envoyer sont jetés.
    #[test]
    fn control_messages_are_kept_while_the_connection_is_down() {
        let mut st = State { speaking: true, ..State::default() };
        for c in [VoiceCtl::Opus(vec![1]), VoiceCtl::RequestKeyframe(7)] {
            assert_eq!(st.idle(Some(c)), None);
        }
        assert!(st.speaking && !st.speaking_moved && !st.video_gap);
        // Qualité d'image demandée hors session : retenue pour l'identification suivante.
        assert_eq!(st.idle(Some(VoiceCtl::SinkWants(vec![(7, 100)]))), None);
        let mut next = video::Link::new(Vec::new(), false);
        next.inherit_wants(&mut st.video);
        assert!(next.wanted(7) && !st.video.wanted(7));
        assert_eq!(st.idle(Some(VoiceCtl::Speaking(false))), None);
        assert!(!st.speaking && st.speaking_moved, "à dire au serveur à la reprise");
        assert_eq!(st.idle(Some(VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 })), None);
        assert_eq!(st.want_video, Some((1280, 720, 30)));
        assert_eq!(st.idle(Some(VoiceCtl::VideoState { active: false, width: 0, height: 0, fps: 0 })), None);
        assert_eq!(st.want_video, None, "caméra coupée pendant la coupure : pas réannoncée");
        // Image jetée : un trou, la prochaine à partir sera une image clé.
        let image = crate::video::EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 0, data: vec![0, 0, 0, 1, 0x65] };
        assert_eq!(st.idle(Some(VoiceCtl::Video(image))), None);
        assert!(st.video_gap);
        assert_eq!(st.idle(Some(VoiceCtl::Disconnect)), Some(CloseReason::Requested));
        assert_eq!(st.idle(None), Some(CloseReason::Requested));
        // Sur un direct, « son partagé » reste posé quand le son se tait.
        let mut st = State { speaking: true, video: video::Link::new(Vec::new(), true), ..State::default() };
        assert_eq!(st.idle(Some(VoiceCtl::Speaking(false))), None);
        assert!(st.speaking && !st.speaking_moved);
    }

    #[test]
    fn a_new_local_address_means_the_network_changed() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(differs(ip("192.168.1.20"), ip("10.0.0.5")));
        assert!(!differs(ip("192.168.1.20"), ip("192.168.1.20")));
        // Adresse indéterminée d'un côté : on ne conclut rien, la reprise s'essaie.
        assert!(!differs(ip("0.0.0.0"), ip("10.0.0.5")));
        assert!(!differs(ip("192.168.1.20"), ip("::")));
    }

    #[tokio::test]
    async fn a_socket_on_the_same_route_has_not_changed() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sock.connect(server.local_addr().unwrap()).await.unwrap();
        assert!(!route_changed(&sock));
    }

    /// Chaque cause a son mot dans la ligne « coupée », et les refus HTTP se distinguent.
    #[test]
    fn every_cut_says_its_cause() {
        assert!(Cause::Close(Some(1006)).text().contains("1006"));
        assert!(Cause::Close(None).text().contains("sans code"));
        assert!(Cause::OpenRefused(429).text().contains("429"));
        let all = [
            Cause::Socket,
            Cause::NoHello,
            Cause::NoAck,
            Cause::OpenTimeout,
            Cause::OpenFailed,
            Cause::BadRequest,
            Cause::SendFailed,
            Cause::Udp,
            Cause::Discovery,
            Cause::Close(Some(4015)),
            Cause::OpenRefused(403),
        ];
        let texts: std::collections::BTreeSet<String> = all.iter().map(|c| c.text()).collect();
        assert_eq!(texts.len(), all.len(), "une cause, un texte");
        let http = |s: u16| tokio_tungstenite::tungstenite::Error::Http(Box::new(tokio_tungstenite::tungstenite::http::Response::builder().status(s).body(None).unwrap()));
        assert_eq!(Cause::of_open(&http(429)), Cause::OpenRefused(429));
        assert!(Cause::of_open(&http(429)).is_refusal() && Cause::of_open(&http(403)).is_refusal());
        assert!(!Cause::of_open(&http(502)).is_refusal(), "une panne du serveur n'est pas un refus");
        assert_eq!(Cause::of_open(&tokio_tungstenite::tungstenite::Error::ConnectionClosed), Cause::OpenFailed);
        assert!(!Cause::NoAck.is_refusal());
    }

    #[test]
    fn lines_say_call_or_stream() {
        assert_eq!(label(&ConnKind::Voice), "connexion (appel)");
        assert_eq!(label(&ConnKind::Stream { stream_key: "call:1:2".into() }), "connexion (direct)");
    }

    /// Attente doublée jusqu'à 32 fois la base, et bien plus longue après un refus HTTP.
    #[test]
    fn backoff_doubles_then_caps_and_refusals_wait_longer() {
        let base = Duration::from_millis(500);
        let secs = |f, r| backoff(base, f, r).as_secs_f64();
        assert_eq!((secs(1, false), secs(2, false), secs(5, false)), (0.5, 1.0, 8.0));
        assert_eq!((secs(6, false), secs(50, false), secs(u32::MAX, false)), (16.0, 16.0, 16.0));
        assert_eq!((secs(1, true), secs(50, true)), (120.0, 120.0));
    }

    /// Les trous d'écoute sont comptés, pas écrits un à un.
    #[test]
    fn listening_gaps_are_counted() {
        let mut h = Heard::default();
        let t0 = Instant::now();
        h.tick(t0);
        h.tick(t0 + Duration::from_millis(2500));
        h.tick(t0 + Duration::from_millis(2600));
        h.tick(t0 + Duration::from_millis(4900));
        assert_eq!((h.gaps, h.longest), (2, Duration::from_millis(2500)));
        // Cinq secondes écoulées : la ligne est due, les compteurs repartent de zéro.
        h.tick(t0 + Duration::from_millis(5300));
        assert_eq!((h.gaps, h.longest), (0, Duration::ZERO));
    }

    #[test]
    fn rapport_du_son_toutes_les_5_s() {
        let (t, n) = (Instant::now(), 123u64);
        let mut st = State { ssrc: 7, rtp_ts: 4800, ..State::default() };
        assert_eq!(st.audio_report(t, n, Duration::MAX), None, "rien n'est parti");
        st.audio_packets = 5;
        st.audio_octets = 100;
        let sr = video::rtcp::sender_report(7, n, 4800, 5, 100);
        assert_eq!(st.audio_report(t, n, Duration::from_millis(20)), Some(sr));
        assert_eq!(st.audio_report(t + Duration::from_secs(1), n, Duration::from_millis(20)), None);
        assert_eq!(st.audio_report(t + Duration::from_secs(5), n, Duration::from_millis(2)), None, "trame en rafale");
        assert!(st.audio_report(t + Duration::from_secs(5), n, Duration::from_millis(20)).is_some());
    }

    /// Pose un événement du relevé RTCP à `t`.
    fn touch(st: &mut State, t: Instant) {
        st.rtcp_since.get_or_insert(t);
    }

    #[test]
    fn releve_rtcp_une_ligne_par_minute() {
        let t0 = Instant::now();
        let mut st = State::default();
        st.rtcp.beat(40);
        touch(&mut st, t0);
        st.rtcp.video_sent = 10;
        assert_eq!(st.rtcp_due(t0, false), None);
        assert_eq!(st.rtcp_due(t0 + Duration::from_secs(59), false), None);
        let line = st.rtcp_due(t0 + Duration::from_secs(60), false).expect("ligne due");
        assert!(line.starts_with("rtcp reçu en 60 s"), "{line}");
        assert!(st.rtcp_since.is_none() && !st.rtcp.received() && st.rtcp.video_sent == 0);
        // Un RTCP à 60 s donne aussi la ligne.
        let mut st = State::default();
        touch(&mut st, t0);
        st.rtcp.refused(&[0x80, 201, 0, 0]);
        assert!(st.rtcp_due(t0 + Duration::from_secs(60), false).is_some());
    }

    #[test]
    fn releve_rtcp_video_sans_retour_puis_son_seul() {
        let t0 = Instant::now();
        let mut st = State::default();
        touch(&mut st, t0);
        st.rtcp.video_sent = 3;
        st.rtcp.beat(30);
        assert!(st.rtcp_due(t0 + Duration::from_secs(61), false).is_some());
        // Du son seul : pas de ligne à la minute, une ligne « aucun » à la fin.
        let mut st = State::default();
        touch(&mut st, t0);
        st.rtcp.audio_sent = 100;
        st.rtcp.beat(30);
        assert_eq!(st.rtcp_due(t0 + Duration::from_secs(61), false), None);
        let end = st.rtcp_due(t0 + Duration::from_secs(62), true).expect("ligne de fin");
        assert!(end.contains(": aucun"), "{end}");
        assert!(st.rtcp_since.is_none());
        // Seulement des battements : rien, mais remis à zéro.
        let mut st = State::default();
        touch(&mut st, t0);
        st.rtcp.beat(30);
        assert_eq!(st.rtcp_due(t0 + Duration::from_secs(5), true), None);
        assert!(st.rtcp_since.is_none() && st.rtcp.text(0).contains("battement 0"));
    }

    const OURS: u32 = 3_735_928_559;
    const REMOTE: u32 = 2_882_400_001;

    fn wants_json() -> Value {
        json!({"3735928559": 0, "any": 50, "pixelCounts": {"3735928559": 921600.4, "2882400001": 1000.0}, "2882400001": 100, "77": 250, "78": "x", "79": 42.6, "99999999999": 5, "zarbi": 1})
    }

    #[test]
    fn op_15_lue_en_nombres() {
        let w = read_server_wants(&wants_json(), OURS, 10, |s| s == REMOTE);
        assert_eq!(w.ours, Some(WantValue::Val(0)));
        assert_eq!(w.any, Some(WantValue::Val(50)));
        assert_eq!(w.audio, None);
        assert_eq!(w.remote, WantGroup { n: 1, min: 100, max: 100 });
        assert_eq!(w.other, WantGroup { n: 1, min: 43, max: 43 });
        assert_eq!((w.over, w.approx, w.bad, w.unknown, w.pixels), (1, 1, 1, 2, 2));
        assert_eq!(w.our_pixels, Some(921_600));
        assert!(!w.not_object);
    }

    #[test]
    fn op_15_cas_limites() {
        let read = |d: Value, v: u32| read_server_wants(&d, v, 10, |_| false);
        assert!(read(json!([1, 2]), OURS).not_object);
        assert!(read(Value::Null, OURS).not_object);
        let w = read(json!({"3735928559": -1}), OURS);
        assert_eq!((w.ours, w.bad), (Some(WantValue::Bad), 1));
        let w = read(json!({"3735928559": 50.0}), OURS);
        assert_eq!((w.ours, w.approx), (Some(WantValue::Val(50)), 0));
        let w = read(json!({"3735928559": 0.4}), OURS);
        assert_eq!((w.ours, w.approx), (Some(WantValue::Approx(0)), 1));
        let w = read(json!({"pixelCounts": {"3735928559": 0.0}}), OURS);
        assert_eq!((w.our_pixels, w.bad, w.pixels), (Some(0), 0, 1));
        let w = read(json!({"pixelCounts": 5}), OURS);
        assert_eq!((w.unknown, w.pixels, w.our_pixels), (1, 0, None));
        let w = read(json!({"0": 100}), 0);
        assert_eq!((w.ours, w.other), (None, WantGroup { n: 1, min: 100, max: 100 }));
    }

    #[test]
    fn op_15_plafonnee_et_sans_identifiant() {
        let w = read_server_wants(&wants_json(), OURS, 10, |s| s == REMOTE);
        let mut log = ServerWantsLog::default();
        let first = log.note(&w, Some((1280, 720)), 1).expect("première ligne");
        for k in ["n° 1", "notre vidéo 0", "any 50", "au-delà de 100 : 1", "vidéo annoncée 1280x720", "autres connectés 1"] {
            assert!(first.contains(k), "{k} absent de {first}");
        }
        assert!(log.note(&w, None, 0).expect("deuxième").contains("vidéo annoncée non"));
        let mut lines = vec![first];
        for n in 3..=SERVER_WANTS_LINES {
            lines.push(log.note(&w, None, 0).unwrap_or_else(|| panic!("ligne {n}")));
        }
        assert!(lines.last().is_some_and(|l| l.contains("plafond atteint")));
        assert_eq!(log.note(&w, None, 0), None);
        assert_eq!(log.note(&w, None, 0), None);
        let skipped = log.take_skipped().expect("lignes tues");
        assert!(skipped.ends_with(": 2"), "{skipped}");
        assert_eq!(log.take_skipped(), None);
        assert!(ServerWantsLog::default().note(&w, None, 0).is_some_and(|l| l.contains("n° 1")));
        // Aucune valeur reçue n'est écrite.
        let odd = read_server_wants(&json!([1]), OURS, 10, |_| false);
        let mut fresh = ServerWantsLog::default();
        let mut all = lines;
        all.extend(fresh.note(&odd, None, 2));
        assert!(all.last().is_some_and(|l| l.contains("forme inattendue")));
        all.push(skipped);
        for l in &all {
            for bad in ["3735928559", "2882400001", "99999999999", "zarbi", "pixelCounts"] {
                assert!(!l.contains(bad), "{bad} dans {l}");
            }
        }
    }

    #[test]
    fn lignes_generiques_des_operations() {
        for op in [5, 6, 8, 15] {
            assert!(!generic_op_line(op), "op {op}");
        }
        for op in [4, 11, 12, 13] {
            assert!(generic_op_line(op), "op {op}");
        }
    }

    /// La socket vocale a des tampons agrandis (le système peut plafonner :
    /// toute valeur au-delà des 64 Kio par défaut convient).
    #[tokio::test]
    async fn the_voice_socket_has_enlarged_buffers() {
        let sock = bind_udp((IpAddr::from([127, 0, 0, 1]), 0).into()).unwrap();
        let sref = socket2::SockRef::from(&sock);
        assert!(sref.recv_buffer_size().unwrap() >= 1 << 20, "réception : {}", sref.recv_buffer_size().unwrap());
        assert!(sref.send_buffer_size().unwrap() > 64 << 10, "envoi : {}", sref.send_buffer_size().unwrap());
    }

    /// Un serveur qui ne lit plus : l'envoi finit par échouer au délai, sans bloquer.
    #[tokio::test]
    async fn a_websocket_send_that_stalls_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            // Garde la connexion ouverte sans jamais lire.
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(ws);
        });
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")).await.unwrap();
        let c = Compteurs::new();
        let t0 = std::time::Instant::now();
        let mut ended = None;
        for _ in 0..400 {
            if let Err(e) = ws_send_within(&mut ws, WsMsg::binary(vec![0u8; 1 << 20]), Duration::from_millis(300), &c).await {
                ended = Some(e);
                break;
            }
        }
        assert!(matches!(ended, Some(End::Lost(Cause::SendFailed))), "l'envoi doit finir en perte de connexion");
        assert!(t0.elapsed() < Duration::from_secs(20), "pas de blocage : {:?}", t0.elapsed());
        assert_eq!(c.envois_ws_hors_delai.load(std::sync::atomic::Ordering::Relaxed), 1);
        server.abort();
    }

    /// Un envoi UDP n'attend jamais : paquet parti ou jeté, chaque refus du système est compté.
    #[tokio::test]
    async fn a_refused_udp_send_is_dropped_and_counted() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sock.connect(server.local_addr().unwrap()).await.unwrap();
        // Tampon d'envoi réduit au minimum, pour que le système refuse.
        let _ = socket2::SockRef::from(&sock).set_send_buffer_size(1);
        let c = Compteurs::new();
        let t0 = std::time::Instant::now();
        let (mut sent, mut dropped) = (0u32, 0u32);
        for _ in 0..20_000 {
            if udp_try_send(&sock, &[0u8; 1200], &c) {
                sent += 1;
            } else {
                dropped += 1;
            }
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "aucune attente : {:?}", t0.elapsed());
        assert_eq!(sent + dropped, 20_000);
        // Chaque paquet jeté est compté, ni plus ni moins. Limite : sous Windows,
        // aucun refus n'est garanti sur la boucle locale (alors 0 == 0).
        assert_eq!(c.envois_refuses.load(std::sync::atomic::Ordering::Relaxed), dropped);
    }
}
