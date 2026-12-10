//! Connexion vocale (lot V1) : passerelle vocale v8, découverte d'adresse,
//! transport RTP chiffré sur UDP. Documentation : Voice Connections.
//!
//! Une tâche par appel, lancée par [`spawn`] et arrêtée par
//! `VoiceCtl::Disconnect` ou l'abandon de l'émetteur : hors appel, rien ne
//! tourne. Le chiffrement de bout en bout (DAVE, lot V3) se branche par
//! [`e2ee::FrameCrypto`].

mod conn;
pub mod crypt;
pub mod dave;
pub mod e2ee;
pub mod rtp;
pub mod video;
#[cfg(test)]
mod robust;

pub use crate::state::admin::webhooks::Secret;

use crate::video::EncodedFrame;
use std::{net::IpAddr, time::Duration};
use tokio::sync::mpsc;

/// Ce que donnent VOICE_STATE_UPDATE (session) et VOICE_SERVER_UPDATE (point d'accès, jeton).
#[derive(Clone, Debug)]
pub struct VoiceParams {
    /// `None` pour un appel privé : le salon tient lieu de serveur. Pour un
    /// direct : `rtc_server_id` de STREAM_CREATE.
    pub guild_id: Option<u64>,
    /// Pour un direct : `rtc_channel_id` de STREAM_CREATE.
    pub channel_id: u64,
    pub user_id: u64,
    /// Session de la passerelle principale (la même pour un direct).
    pub session_id: String,
    /// `hôte[:port]`, tel que reçu dans VOICE_SERVER_UPDATE (STREAM_SERVER_UPDATE pour un direct).
    pub endpoint: String,
    /// Jamais affiché : `Debug` masqué.
    pub token: Secret,
    pub kind: ConnKind,
}

/// Connexion d'un salon vocal ou d'un direct (Go Live). Un direct est une
/// connexion à part, vers le serveur de STREAM_SERVER_UPDATE, la connexion
/// vocale restant ouverte (docs.discord.food, Voice Connections, « Go Live » ;
/// Gateway Events, « Stream Create » : `rtc_server_id` et `rtc_channel_id`
/// servent à l'Identify, que l'Identify d'un direct envoie avec
/// `channel_id` et un flux de type `screen`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnKind {
    #[default]
    Voice,
    /// `guild:<serveur>:<salon>:<auteur>` ou `call:<salon>:<auteur>`.
    Stream { stream_key: String },
}

impl VoiceParams {
    /// Identifiant du groupe MLS de DAVE : le salon, ou pour un direct
    /// `rtc_server_id - 1` (docs.discord.food, Voice Connections, « Go Live »).
    pub fn dave_group_id(&self) -> u64 {
        match self.kind {
            ConnKind::Voice => self.channel_id,
            ConnKind::Stream { .. } => self.guild_id.unwrap_or(self.channel_id).wrapping_sub(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceCtl {
    /// Une trame Opus de 20 ms.
    Opus(Vec<u8>),
    Speaking(bool),
    /// Voix prioritaire tenue (ou relâchée) : le drapeau 4 de l'op 5 que j'annonce.
    Priority(bool),
    Disconnect,
    /// Une image compressée à envoyer (ignorée tant que `VideoState` n'est pas actif).
    Video(EncodedFrame),
    /// Annonce (op 12) de notre vidéo : caméra ou partage allumé, ou coupé.
    VideoState { active: bool, width: u32, height: u32, fps: u32 },
    /// Demande une image clé au flux de cet utilisateur (décodeur perdu).
    RequestKeyframe(u64),
    /// Qualité voulue (0 à 100, 0 : rien) de la vidéo de ces personnes (op 15).
    SinkWants(Vec<(u64, u8)>),
}

/// Où en est la connexion vocale (affichage seul).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Passerelle vocale ouverte, identification (ou reprise) envoyée.
    Signaling,
    /// Demande de découverte UDP envoyée (`tries` : n° de l'envoi, 1 au premier).
    Network { tries: u8 },
    /// Session Description reçue : la clé de transport est là.
    Media,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    /// Étape de la connexion, pour l'affichage seul (jamais un état de l'appel).
    Step(Phase),
    /// Connexion prête à envoyer (clé de session reçue) ; mon SSRC.
    Ready { ssrc: u32 },
    Speaking { user_id: u64, speaking: bool },
    /// Cette personne parle en voix prioritaire (drapeau 4 de son op 5), ou plus.
    Priority { user_id: u64, on: bool },
    Audio { user_id: u64, seq: u16, timestamp: u32, opus: Vec<u8> },
    UserJoined(u64),
    UserLeft(u64),
    /// Aller-retour du dernier heartbeat, en ms.
    Ping(u32),
    /// Part de mes paquets de son perdue, selon le dernier rapport de réception reçu (dixièmes de %).
    AudioLoss(u16),
    /// Rapport d'émetteur du son (`video` faux) ou de l'image d'un direct
    /// regardé : l'instant NTP de l'émetteur et l'horodatage RTP du même
    /// instant (`voice::sync`). `valid` faux : la connexion l'a refusé (SSRC
    /// inconnue, NTP nul ou en arrière, saut RTP de plus de 10 s), seulement compté.
    SenderReport { user_id: u64, video: bool, ntp: u64, rtp: u32, valid: bool },
    /// Image complète d'un autre participant, déchiffrée.
    Video { user_id: u64, frame: EncodedFrame },
    /// Un participant allume ou coupe sa vidéo (op 12).
    VideoState { user_id: u64, active: bool },
    /// Un abonné demande une image clé (PLI ou FIR) : forcer la prochaine.
    KeyframeRequested,
    /// Une image clé tout de suite, sans attendre l'écart minimal entre deux
    /// images clés : l'envoi vient de redevenir possible après un trou.
    KeyframeNow,
    /// `true` : rien de ce qui est encodé ne peut partir (la clé de bout en
    /// bout manque), l'encodeur n'a plus à être nourri. `false` : la clé est
    /// là, l'envoi reprend sur une image clé.
    VideoHeld(bool),
    /// Paquets vidéo que les abonnés n'ont pas reçus et ont redemandés (NACK).
    VideoLoss(u32),
    /// Codec vidéo à envoyer (Session Description ou Update) : l'encodeur suit.
    SendCodec(crate::video::Codec),
    /// État du chiffrement de bout en bout de nos trames, à chaque changement
    /// (au départ : [`e2ee::EndToEnd::Off`], qui n'est donc pas annoncé).
    EndToEnd(e2ee::EndToEnd),
    /// Coupure d'une connexion qui avait abouti : une reprise est en cours
    /// (annoncé une fois par série de coupures). Jamais un retour à « se
    /// connecte » : l'appel reste ouvert.
    Reconnecting,
    /// La reprise a abouti (Resumed ou nouvelle session) après `Reconnecting`.
    Resumed,
    /// Dernier événement : la tâche s'arrête.
    Closed(CloseReason),
}

/// Pourquoi la connexion s'est arrêtée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// `VoiceCtl::Disconnect`, ou plus personne pour écouter.
    Requested,
    /// Retiré du salon (4014) ou appel terminé (4022) : ne pas se reconnecter.
    Disconnected(u16),
    /// Session expirée ou invalide (4006, 4009) : il faut une nouvelle
    /// session (nouvel op 4 sur la passerelle principale).
    SessionExpired(u16),
    /// Refus du serveur (authentification, protocole, chiffrement, DAVE
    /// exigé, limite de débit…) : réessayer à l'identique ne servirait à rien.
    Refused(u16),
    /// Aucun mode de chiffrement commun.
    Unsupported,
    /// Point d'accès ou adresse UDP refusés par [`VoiceHosts`].
    BadEndpoint,
    /// Serveur injoignable : connexion ou reprises épuisées (un appel jamais établi, ou un direct).
    Unreachable,
}

/// Que faire d'un code de fermeture de la passerelle vocale (documentation :
/// Voice Close Event Codes). `None` : reprendre la session (op 7).
pub fn close_action(code: Option<u16>) -> Option<CloseReason> {
    match code {
        // Coupure sans code, fermeture normale par le serveur, serveur vocal tombé : reprise.
        None | Some(1000 | 1001 | 1006 | 1011 | 1012 | 4015) => None,
        Some(c @ (4014 | 4022)) => Some(CloseReason::Disconnected(c)),
        Some(c @ (4006 | 4009)) => Some(CloseReason::SessionExpired(c)),
        // Codes du protocole WebSocket (1002, 1007, 1008, 1013, 1014…) : fermeture
        // par un intermédiaire, pas un refus de Discord (ses codes sont dès 4000).
        // La reprise reste bornée par la politique de reprise de la connexion.
        Some(c) if c < 4000 => None,
        Some(c) => Some(CloseReason::Refused(c)),
    }
}

/// Domaines de Discord où peut se trouver un serveur vocal (le domaine lui-même ou un sous-domaine).
const DISCORD_DOMAINS: [&str; 6] = ["discord.media", "discord.gg", "discord.com", "discordapp.com", "discordapp.net", "discord.net"];

/// Texte venu du réseau, rendu sûr pour le journal de partage : ASCII
/// imprimable sans danger (lettres, chiffres, `.-:[]`), le reste remplacé
/// par `?`, 100 caractères au plus.
pub fn log_safe(s: &str) -> String {
    s.chars().take(100).map(|c| if c.is_ascii_alphanumeric() || ".-:[]".contains(c) { c } else { '?' }).collect()
}

/// Règle des adresses où partent le jeton vocal et l'audio. Le point
/// d'accès vient du réseau (VOICE_SERVER_UPDATE), l'adresse UDP du serveur
/// vocal (Ready) : seuls ceux de Discord sont acceptés.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceHosts {
    /// `wss://` vers un domaine de Discord ([`DISCORD_DOMAINS`]) ou une adresse IP
    /// publique, port quelconque ; adresse UDP publique.
    Discord,
    /// Tests seulement : `ws://127.0.0.1:<port>` et UDP sur 127.0.0.1.
    Loopback,
}

impl VoiceHosts {
    /// Adresse de la passerelle vocale v8 pour `endpoint`, si elle est acceptée.
    pub fn url(self, endpoint: &str) -> Option<String> {
        let endpoint = endpoint.strip_prefix("wss://").unwrap_or(endpoint).trim_end_matches('/');
        if endpoint.len() > 256 || !endpoint.is_ascii() || endpoint.contains(['?', '#', '@', '\\', '%']) || endpoint.bytes().any(|b| b.is_ascii_control() || b == b' ') {
            return None;
        }
        // Le point d'accès d'un direct porte un chemin de routage après l'hôte
        // (« hôte:443/<identifiant> », vu en décembre 2026) : il est gardé tel
        // quel, seul l'hôte est vérifié. Pas de « . » ni de « .. » dans le chemin.
        let (authority, path) = endpoint.split_once('/').unwrap_or((endpoint, ""));
        if authority.is_empty() || path.split('/').any(|s| s == "." || s == "..") {
            return None;
        }
        let scheme = match self {
            VoiceHosts::Discord => "wss",
            VoiceHosts::Loopback => "ws",
        };
        let mut u = reqwest::Url::parse(&format!("{scheme}://{authority}/{path}")).ok()?;
        u.set_query(Some("v=8"));
        let ok = match self {
            VoiceHosts::Discord => {
                // Le port varie selon le serveur (443, 2087, 2096…) : seul l'hôte compte.
                if let Some(h) = u.domain() {
                    // Casse déjà ignorée par l'analyse ; un point final est toléré (et retiré).
                    let h = h.trim_end_matches('.').to_string();
                    let ok = DISCORD_DOMAINS.iter().any(|d| h == *d || h.strip_suffix(d).is_some_and(|r| r.ends_with('.')));
                    if ok {
                        u.set_host(Some(&h)).ok()?;
                    }
                    ok
                } else {
                    // Pas un nom de domaine : adresse IP littérale (v6 entre crochets), publique seulement.
                    let h = u.host_str()?;
                    let h = h.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(h);
                    h.parse::<IpAddr>().is_ok_and(|ip| self.udp_ok(ip))
                }
            }
            VoiceHosts::Loopback => u.host_str() == Some("127.0.0.1") && u.port().is_some(),
        };
        ok.then(|| u.as_str().to_string())
    }

    /// Adresse UDP du serveur vocal (Ready) acceptée : jamais le réseau local en production.
    pub fn udp_ok(self, ip: IpAddr) -> bool {
        match self {
            VoiceHosts::Loopback => ip.is_loopback(),
            VoiceHosts::Discord => match ip {
                IpAddr::V4(v) => !(v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified() || v.is_multicast() || v.is_broadcast()),
                IpAddr::V6(v) => {
                    let s = v.segments()[0];
                    // Une adresse IPv4 écrite en IPv6 (::ffff:a.b.c.d) suit les règles de l'IPv4.
                    let mapped = v.to_ipv4_mapped().is_some_and(|m| !self.udp_ok(IpAddr::V4(m)));
                    !(mapped || v.is_loopback() || v.is_unspecified() || v.is_multicast() || s & 0xFE00 == 0xFC00 || s & 0xFFC0 == 0xFE80)
                }
            },
        }
    }
}

/// Réglages de la connexion ; l'application n'utilise que `default()`.
#[derive(Clone, Debug)]
pub struct VoiceConfig {
    pub hosts: VoiceHosts,
    /// Attente avant une reprise ; doublée à chaque échec consécutif.
    pub reconnect_base: Duration,
    /// Reprises consécutives sans succès après lesquelles un appel jamais établi et le
    /// direct abandonnent ; un appel déjà établi continue avec une attente plafonnée.
    pub max_resumes: u32,
    /// Intervalle de battement le plus court accepté du serveur.
    pub min_heartbeat: Duration,
    /// Attente d'une réponse de découverte d'adresse, par essai (5 essais).
    pub discovery_timeout: Duration,
    /// Codecs vidéo proposés (Select Protocol) ; vide : pas de vidéo.
    pub video_codecs: Vec<video::CodecOffer>,
    /// En-têtes d'ouverture du WebSocket vocal (`net::identity`) ; aucun : comme Ferrocord.
    pub ws_headers: Vec<(&'static str, String)>,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        VoiceConfig {
            hosts: VoiceHosts::Discord,
            reconnect_base: Duration::from_millis(500),
            max_resumes: 5,
            min_heartbeat: Duration::from_secs(1),
            discovery_timeout: Duration::from_secs(1),
            video_codecs: video::default_offers(),
            ws_headers: Vec::new(),
        }
    }
}

/// Lance la connexion vocale sur `rt`.
pub fn spawn(rt: &tokio::runtime::Handle, p: VoiceParams, e2ee: Box<dyn e2ee::FrameCrypto>) -> (mpsc::Sender<VoiceCtl>, mpsc::Receiver<VoiceEvent>) {
    spawn_with(rt, p, e2ee, VoiceConfig::default())
}

/// Comme [`spawn`], avec d'autres réglages (tests : faux serveur local).
pub fn spawn_with(
    rt: &tokio::runtime::Handle,
    p: VoiceParams,
    e2ee: Box<dyn e2ee::FrameCrypto>,
    cfg: VoiceConfig,
) -> (mpsc::Sender<VoiceCtl>, mpsc::Receiver<VoiceEvent>) {
    // 64 trames = 1,3 s d'audio d'avance ; au-delà, l'envoyeur doit jeter.
    let (ctl_tx, ctl_rx) = mpsc::channel(64);
    let (ev_tx, ev_rx) = mpsc::channel(512);
    rt.spawn(conn::run(p, e2ee, cfg, ctl_rx, ev_tx));
    (ctl_tx, ev_rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_codes() {
        assert_eq!(close_action(None), None);
        assert_eq!(close_action(Some(4015)), None);
        assert_eq!(close_action(Some(1006)), None);
        assert_eq!(close_action(Some(4014)), Some(CloseReason::Disconnected(4014)));
        assert_eq!(close_action(Some(4022)), Some(CloseReason::Disconnected(4022)));
        assert_eq!(close_action(Some(4006)), Some(CloseReason::SessionExpired(4006)));
        assert_eq!(close_action(Some(4009)), Some(CloseReason::SessionExpired(4009)));
        // Codes du protocole WebSocket : reprise, pas un refus.
        for c in [1002, 1007, 1008, 1013, 1014, 3000] {
            assert_eq!(close_action(Some(c)), None, "code {c}");
        }
        for c in [4001, 4002, 4003, 4004, 4005, 4011, 4012, 4016, 4017, 4020, 4021, 4999] {
            assert_eq!(close_action(Some(c)), Some(CloseReason::Refused(c)));
        }
    }

    #[test]
    fn discord_endpoints() {
        let d = VoiceHosts::Discord;
        assert_eq!(d.url("c-cdg09-abcd.discord.media:443").as_deref(), Some("wss://c-cdg09-abcd.discord.media/?v=8"));
        assert_eq!(d.url("c-cdg09-abcd.discord.media").as_deref(), Some("wss://c-cdg09-abcd.discord.media/?v=8"));
        assert_eq!(d.url("wss://us-east1.discord.gg/").as_deref(), Some("wss://us-east1.discord.gg/?v=8"));
        assert_eq!(d.url("c-cdg08-1a2b3c4d.discord.media:2096").as_deref(), Some("wss://c-cdg08-1a2b3c4d.discord.media:2096/?v=8"));
        // Point d'accès d'un direct avec un chemin de routage : le chemin est gardé.
        assert_eq!(d.url("snam.discord.media:443/1580298025883013220").as_deref(), Some("wss://snam.discord.media/1580298025883013220?v=8"));
        assert_eq!(d.url("wss://snam.discord.media:443/1580298025883013220/").as_deref(), Some("wss://snam.discord.media/1580298025883013220?v=8"));
        assert_eq!(d.url("c.discord.media/a/b").as_deref(), Some("wss://c.discord.media/a/b?v=8"));
        assert_eq!(d.url("wss://c.discord.media/chemin").as_deref(), Some("wss://c.discord.media/chemin?v=8"));
        for bad in [
            "",
            "evil.tld",
            "evil.tld/c.discord.media",
            "discord.media.evil.tld",
            "c.discord.media/../x",
            "c.discord.media/./x",
            "c.discord.media/%2e%2e",
            "c.discord.media/a b",
            "/c.discord.media",
            "c.discord.media?x",
            "c.discord.media/x?y",
            "u@c.discord.media",
            "evil.tld#.discord.media",
            "127.0.0.1:443",
            "évil.discord.media",
            "localhost",
            "localhost:443",
            "evildiscord.media",
            "evildiscord.gg:443",
            "discord.media.evil.com",
            "discord.media.evil.com.",
            "x.discord.media.evil.com:443",
            "10.0.0.1",
            "192.168.1.1:443",
            "169.254.1.1",
            "[::1]:443",
            "[fe80::1]",
            "[fd00::1]:2096",
            "[::ffff:127.0.0.1]:443",
            "[::ffff:10.0.0.1]",
            "0.0.0.0",
            "127.1",
            "2130706433",
            "c.discord.media\\x",
            "c.discord.media#",
            "c.discord.media?x=1",
            "c.discord.media@evil.com",
            "c.discord.média",
        ] {
            assert_eq!(d.url(bad), None, "{bad} devrait être refusé");
        }
        assert_eq!(VoiceHosts::Loopback.url("127.0.0.1:5000").as_deref(), Some("ws://127.0.0.1:5000/?v=8"));
        assert_eq!(VoiceHosts::Loopback.url("localhost:5000"), None);
    }

    #[test]
    fn discord_domains_and_public_ips() {
        let d = VoiceHosts::Discord;
        for dom in ["discord.media", "discord.gg", "discord.com", "discordapp.com", "discordapp.net", "discord.net"] {
            assert_eq!(d.url(dom).as_deref(), Some(format!("wss://{dom}/?v=8").as_str()), "{dom} nu");
            let sub = format!("c-cdg09-abcd.{dom}:2087");
            assert_eq!(d.url(&sub).as_deref(), Some(format!("wss://c-cdg09-abcd.{dom}:2087/?v=8").as_str()), "{sub}");
            assert_eq!(d.url(&format!("a.b.{dom}")).as_deref(), Some(format!("wss://a.b.{dom}/?v=8").as_str()));
        }
        assert_eq!(d.url("hote.discord.media.").as_deref(), Some("wss://hote.discord.media/?v=8"));
        assert_eq!(d.url("hote.discord.media.:2096").as_deref(), Some("wss://hote.discord.media:2096/?v=8"));
        assert_eq!(d.url("C-CDG09.Discord.MEDIA:443").as_deref(), Some("wss://c-cdg09.discord.media/?v=8"));
        assert_eq!(d.url("DISCORD.GG").as_deref(), Some("wss://discord.gg/?v=8"));
        assert_eq!(d.url("162.159.130.234").as_deref(), Some("wss://162.159.130.234/?v=8"));
        assert_eq!(d.url("162.159.130.234:2087").as_deref(), Some("wss://162.159.130.234:2087/?v=8"));
        assert_eq!(d.url("[2606:4700::1]").as_deref(), Some("wss://[2606:4700::1]/?v=8"));
        assert_eq!(d.url("[2606:4700::1]:2096").as_deref(), Some("wss://[2606:4700::1]:2096/?v=8"));
        // Le mode des essais ne s'ouvre pas aux domaines de Discord.
        assert_eq!(VoiceHosts::Loopback.url("c.discord.media:443"), None);
    }

    #[test]
    fn log_text_is_clean() {
        assert_eq!(log_safe("c-cdg09.discord.media:443"), "c-cdg09.discord.media:443");
        assert_eq!(log_safe("[2606:4700::1]:2096"), "[2606:4700::1]:2096");
        assert_eq!(log_safe("a b/c?d@e\\f\n\u{e9}\"x"), "a?b?c?d?e?f???x");
        assert_eq!(log_safe(&"a".repeat(500)).len(), 100);
        assert_eq!(log_safe(&"é".repeat(500)).chars().count(), 100);
        assert_eq!(log_safe(""), "");
    }

    #[test]
    fn udp_addresses() {
        let ok = |s: &str| VoiceHosts::Discord.udp_ok(s.parse().unwrap_or(IpAddr::from([0, 0, 0, 0])));
        assert!(ok("162.159.130.234"));
        assert!(ok("2606:4700::1"));
        assert!(ok("::ffff:162.159.130.234"));
        for bad in ["::ffff:127.0.0.1", "::ffff:10.0.0.1","127.0.0.1", "10.0.0.1", "192.168.1.1", "169.254.1.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "224.0.0.1"] {
            assert!(!ok(bad), "{bad}");
        }
        assert!(VoiceHosts::Loopback.udp_ok(IpAddr::from([127, 0, 0, 1])));
        assert!(!VoiceHosts::Loopback.udp_ok(IpAddr::from([8, 8, 8, 8])));
    }

    #[test]
    fn token_never_shown() {
        let p = VoiceParams {
            guild_id: Some(1),
            channel_id: 2,
            user_id: 3,
            session_id: "s".into(),
            endpoint: "e".into(),
            token: Secret::new("jeton-vocal-secret".into()),
            kind: ConnKind::Stream { stream_key: "guild:1:2:3".into() },
        };
        assert!(!format!("{p:?}").contains("jeton-vocal-secret"));
        // Groupe MLS d'un direct : rtc_server_id - 1 ; d'un salon : le salon.
        assert_eq!(p.dave_group_id(), 0);
        let v = VoiceParams { kind: ConnKind::Voice, ..p };
        assert_eq!(v.dave_group_id(), 2);
    }
}
