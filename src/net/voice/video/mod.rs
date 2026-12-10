//! Vidéo dans la connexion vocale (lot M1) : négociation des codecs,
//! op 12 Video, RTP vidéo, RTX, NACK, PLI et FIR. Pièce pure : la
//! connexion (`conn.rs`) lui passe les paquets déchiffrés et envoie ce
//! qu'elle rend.
//!
//! Formats non documentés par Discord, vérifiés sur docs.discord.food
//! (Topics > Voice Connections) :
//! - Identify : `video` (booléen) et `streams` (`type` `video` ou `screen`,
//!   `rid`, `quality`) ; Ready renvoie les `streams` avec `ssrc` et
//!   `rtx_ssrc` attribués (sans `rtx_ssrc` : `ssrc + 1`) ;
//! - Select Protocol : `codecs` (`name`, `type`, `priority` multiple de 1000
//!   unique par type, Opus à 1000, `payload_type`, `rtx_payload_type`,
//!   `encode`, `decode`) ; jamais le type de charge 96 (sondes) ;
//! - Session Description : `video_codec`, le codec à envoyer ;
//! - op 12 Video : à l'envoi `audio_ssrc`, `video_ssrc`, `rtx_ssrc`,
//!   `streams` (de type `video` même pour un direct : `screen` ne sert que
//!   dans l'Identify) ; à la réception `user_id`, `audio_ssrc`, `video_ssrc`,
//!   `streams` (avec `rtx_ssrc`) ; `video_ssrc` à 0 : vidéo coupée ;
//! - RTP vidéo : horloge à 90 kHz, marqueur sur le dernier paquet d'une
//!   image ; NACK servis par RTX (numéro d'origine en tête de charge).

pub mod av1;
pub mod feedback;
pub mod h264;
pub mod pacer;
pub mod recv;
pub mod rtcp;
pub mod send;
pub mod transport_feedback;
pub mod vp8;
pub mod vp9;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::rtp;
use crate::video::Codec;
use recv::{Assembled, Incoming, Receiver};
use send::{RtpOut, Sender};

/// Un codec vidéo proposé dans Select Protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecOffer {
    pub codec: Codec,
    pub payload_type: u8,
    pub rtx_payload_type: u8,
    pub encode: bool,
    pub decode: bool,
}

impl CodecOffer {
    /// Types de charge de l'exemple de docs.discord.food (AV1 101/102,
    /// H264 103/104), complétés pour VP8 et VP9.
    pub fn new(codec: Codec, encode: bool, decode: bool) -> Self {
        let (payload_type, rtx_payload_type) = match codec {
            Codec::Av1 => (101, 102),
            Codec::H264 => (103, 104),
            Codec::Vp8 => (105, 106),
            Codec::Vp9 => (107, 108),
        };
        CodecOffer { codec, payload_type, rtx_payload_type, encode, decode }
    }

    /// Codecs mis en paquets ici à l'envoi. VP9 et AV1 ne sont que reçus.
    pub fn packetizable(self) -> bool {
        matches!(self.codec, Codec::H264 | Codec::Vp8)
    }

    /// Ce que l'offre annonce vraiment : (encode, décode).
    pub fn usable(self) -> (bool, bool) {
        (self.encode && self.packetizable(), self.decode)
    }
}

/// Offre par défaut : H.264 seul, que toute machine encode et décode
/// (OpenH264) ; un appel la remplace par [`offers`] de son moteur vidéo.
pub fn default_offers() -> Vec<CodecOffer> {
    vec![CodecOffer::new(Codec::H264, true, true)]
}

/// Offre d'après ce que la machine sait encoder et décoder, H.264 d'abord
/// (encodeur matériel, et le choix de Discord), puis VP8, puis VP9 et AV1,
/// en réception seulement.
pub fn offers(encode: &[Codec], decode: &[Codec]) -> Vec<CodecOffer> {
    [Codec::H264, Codec::Vp8, Codec::Vp9, Codec::Av1]
        .into_iter()
        .map(|c| CodecOffer::new(c, encode.contains(&c), decode.contains(&c)))
        .map(|o| CodecOffer { encode: o.usable().0, ..o })
        .filter(|o| o.encode || o.decode)
        .collect()
}

/// `codecs` de Select Protocol : Opus, puis la vidéo dans l'ordre de préférence.
pub fn select_codecs(offers: &[CodecOffer]) -> Value {
    let mut list = vec![json!({"name": "opus", "type": "audio", "priority": 1000, "payload_type": rtp::PAYLOAD_TYPE})];
    for (k, o) in offers.iter().filter(|o| o.usable() != (false, false)).enumerate() {
        list.push(json!({
            "name": o.codec.name(),
            "type": "video",
            "priority": 1000 * (k + 1),
            "payload_type": o.payload_type,
            "rtx_payload_type": o.rtx_payload_type,
            "encode": o.usable().0,
            "decode": o.decode,
        }));
    }
    Value::Array(list)
}

/// `streams` de l'Identify : un seul flux (pas de diffusion multiple), de
/// type `screen` pour un direct.
pub fn identify_streams(screen: bool) -> Value {
    json!([{"type": if screen { "screen" } else { "video" }, "rid": "100", "quality": 100}])
}

/// Débit maximal annoncé : environ 0,1 bit par pixel, borné (au-dessus de
/// ce que vise l'encodeur, jusqu'à 18 Mb/s pour un partage en 4K).
fn max_bitrate(width: u32, height: u32, fps: u32) -> u64 {
    (u64::from(width) * u64::from(height) * u64::from(fps.max(1)) / 10).clamp(300_000, 20_000_000)
}

/// En-tête d'un paquet RTP reçu.
#[derive(Clone, Copy, Debug)]
pub struct RtpMeta {
    pub ssrc: u32,
    pub payload_type: u8,
    pub seq: u16,
    pub ts: u32,
    pub marker: bool,
}

/// Écart minimal d'horodatage (une période à 90 kHz, 30 images/s) entre la
/// dernière image envoyée et la première d'un nouvel émetteur sur la même SSRC.
const MIN_TS_STEP: u32 = 3_000;

/// Numéro de séquence de départ au hasard (RFC 3550 §5.1).
fn random_seq() -> u16 {
    let mut b = [0u8; 2];
    if aws_lc_rs::rand::fill(&mut b).is_err() {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(2);
        return h.finish() as u16;
    }
    u16::from_be_bytes(b)
}

/// Ce que l'émetteur suivant sur la même SSRC reprend de celui qu'on a
/// retiré (changement de codec, vidéo coupée puis rallumée) : sans cela, les
/// numéros et l'horodatage repartaient de zéro et le récepteur distant les
/// prenait pour de vieux paquets.
struct TxContinuity {
    ssrc: u32,
    seq: u16,
    rtx_seq: u16,
    /// Horodatage de sortie de la dernière image envoyée.
    last_ts: Option<u32>,
}

/// Flux vidéo d'un autre participant.
struct Remote {
    user: u64,
    rx: Option<Receiver>,
    /// Dernière image rendue par le récepteur (ou, à défaut, premier tic où
    /// la personne a été regardée) : sert au chien de garde.
    since: Option<Instant>,
    /// Dernière relance du chien de garde (au plus une par seconde).
    kicked: Option<Instant>,
    /// Numéro FIR de la demande en cours : inchangé tant que la même demande
    /// tient (jusqu'à l'image clé qui y répond), RFC 5104 §4.3.1.
    fir: Option<u8>,
    /// Compteurs du bilan de dix secondes.
    bilan: Bilan,
}

/// Compteurs d'un flux regardé entre deux lignes du bilan de `partage.log`.
#[derive(Default)]
struct Bilan {
    /// Début de la période ; `None` avant le premier tic.
    since: Option<Instant>,
    pli_rx: u32,
    pli_dec: u32,
    pli_dog: u32,
    fir: u32,
    dave_wait: u32,
    dave_fail: u32,
}

/// Intervalle entre deux bilans d'un flux regardé dans `partage.log`.
const BILAN_EVERY: Duration = Duration::from_secs(10);

impl Remote {
    fn new(user: u64) -> Self {
        Remote { user, rx: None, since: None, kicked: None, fir: None, bilan: Bilan::default() }
    }

    /// Ligne du bilan, si dix secondes se sont écoulées ; la SSRC suffit à
    /// identifier le flux, ni nom ni identifiant n'y entrent.
    fn log_bilan(&mut self, ssrc: u32, now: Instant) {
        let since = *self.bilan.since.get_or_insert(now);
        if now.saturating_duration_since(since) < BILAN_EVERY {
            return;
        }
        let b = std::mem::take(&mut self.bilan);
        self.bilan.since = Some(now);
        let s = self.rx.as_mut().map(Receiver::take_stats).unwrap_or_default();
        crate::sharelog::line(format_args!(
            "vidéo reçue (ssrc {ssrc}) : bilan de {} s : {} paquets, {} trous, {} NACK, {} réparés par RTX, {} abandonnés, réparation max {} ms ; {} images assemblées, {} jetées en attente d'image clé ; PLI {} récepteur / {} décodeur / {} chien de garde, FIR {} ; DAVE {} pas prêt, {} échec",
            now.saturating_duration_since(since).as_secs(),
            s.packets,
            s.gaps,
            s.nacks,
            s.repaired,
            s.abandoned,
            s.repair_max_ms,
            s.frames,
            s.dropped_for_key,
            b.pli_rx,
            b.pli_dec,
            b.pli_dog,
            b.fir,
            b.dave_wait,
            b.dave_fail,
        ));
    }
}

/// Sans image depuis une seconde alors que le flux est annoncé et regardé :
/// image clé redemandée et op 15 renvoyée, une fois par seconde au plus.
const STALL: Duration = Duration::from_secs(1);
/// Op 15 renvoyée à cette cadence tant qu'un flux est regardé : un abonnement
/// peut expirer côté serveur sans rien dire.
const WANTS_EVERY: Duration = Duration::from_secs(5);
/// Au plus une op 15 par seconde, même pendant un blocage.
const WANTS_MIN_GAP: Duration = Duration::from_secs(1);

/// Ce que la minuterie a produit.
#[derive(Default, Debug)]
pub struct Tick {
    /// Relances de NACK et de PLI par flux, et images rendues par l'abandon d'une image.
    pub received: Vec<Received>,
    /// RTCP du chien de garde (PLI et FIR), en clair.
    pub rtcp: Vec<Vec<u8>>,
    /// Op 15 à renvoyer.
    pub wants: Option<Value>,
}

/// Ce qu'a donné un paquet vidéo reçu.
#[derive(Default, Debug)]
pub struct Received {
    pub user_id: u64,
    pub codec: Option<Codec>,
    pub frames: Vec<Assembled>,
    /// RTCP en clair à envoyer (NACK, PLI).
    pub rtcp: Vec<Vec<u8>>,
}

/// Ce qu'a donné un RTCP reçu.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Feedback {
    pub retransmit: Vec<RtpOut>,
    pub keyframe: bool,
}

#[derive(Default)]
pub struct Link {
    offers: Vec<CodecOffer>,
    screen: bool,
    audio_ssrc: u32,
    video_ssrc: u32,
    rtx_ssrc: u32,
    /// Codec d'envoi (Session Description).
    send_codec: Option<Codec>,
    sender: Option<Sender>,
    /// Numéros à reprendre au prochain émetteur.
    tx: Option<TxContinuity>,
    /// Décalage ajouté aux horodatages des images (garde la suite croissante).
    ts_offset: u32,
    /// Instant de la dernière image envoyée (pas du nouvel horodatage après une coupure).
    last_frame_at: Option<Instant>,
    /// Vidéo annoncée par op 12 : (largeur, hauteur, images/s).
    active: Option<(u32, u32, u32)>,
    remotes: HashMap<u32, Remote>,
    rtx: HashMap<u32, u32>,
    fir_seq: u8,
    /// Qualité voulue par personne (op 15), renvoyée quand ses SSRC changent.
    wants: HashMap<u64, u8>,
    /// Dernier envoi d'une op 15 par la minuterie.
    wants_at: Option<Instant>,
    /// Retours du spectateur : rapports de réception et retour de transport.
    retours: feedback::Retours,
}

impl Link {
    pub fn new(offers: Vec<CodecOffer>, screen: bool) -> Self {
        Link { offers, screen, ..Link::default() }
    }

    /// Reprend les qualités demandées à `old` : elles sont réglées par
    /// personne, pas par SSRC, et valent encore après une identification
    /// neuve (l'op 15 repart à l'op 12 de chacun).
    pub fn inherit_wants(&mut self, old: &mut Link) {
        self.wants = std::mem::take(&mut old.wants);
    }

    /// La connexion propose la vidéo (Identify `video`).
    pub fn enabled(&self) -> bool {
        self.offers.iter().any(|o| o.usable() != (false, false))
    }

    pub fn offers(&self) -> &[CodecOffer] {
        &self.offers
    }

    /// Octets par seconde à ne pas dépasser en envoyant une image : quatre
    /// fois le débit annoncé. Une image clé en taille source part ainsi
    /// étalée sur un quart de seconde au lieu d'une seule rafale, que les
    /// routeurs et le serveur ne tiennent pas (paquets perdus, image figée).
    pub fn pace_rate(&self) -> u64 {
        let (w, h, fps) = self.active.unwrap_or((1280, 720, 30));
        max_bitrate(w, h, fps) / 2
    }

    /// Connexion d'un direct (Go Live).
    pub fn screen(&self) -> bool {
        self.screen
    }

    pub fn video_ssrc(&self) -> u32 {
        self.video_ssrc
    }

    /// SSRC de la retransmission de notre vidéo (0 : pas encore attribuée).
    pub fn rtx_ssrc(&self) -> u32 {
        self.rtx_ssrc
    }

    /// Ready : SSRC vidéo et RTX attribués.
    pub fn on_ready(&mut self, d: &Value, audio_ssrc: u32) {
        self.audio_ssrc = audio_ssrc;
        let s = &d["streams"][0];
        let ssrc = s["ssrc"].as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v != 0);
        self.video_ssrc = ssrc.unwrap_or(audio_ssrc.wrapping_add(1));
        let rtx = s["rtx_ssrc"].as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v != 0);
        self.rtx_ssrc = rtx.unwrap_or(self.video_ssrc.wrapping_add(1));
    }

    /// Session Description ou Session Update : codec vidéo à envoyer.
    pub fn on_session(&mut self, d: &Value) {
        let Some(name) = d["video_codec"].as_str() else { return };
        let wanted = Codec::from_name(name);
        let offer = self.offers.iter().find(|o| Some(o.codec) == wanted && o.encode && o.packetizable());
        let codec = offer.or_else(|| self.offers.iter().find(|o| o.encode && o.packetizable())).map(|o| o.codec);
        if codec != self.send_codec {
            self.send_codec = codec;
            self.retire_sender();
        }
    }

    /// Retire l'émetteur en gardant de quoi continuer ses numéros.
    fn retire_sender(&mut self) {
        let Some(s) = self.sender.take() else { return };
        let (seq, rtx_seq) = s.next_seqs();
        let last_ts = s.last_sent_ts().or_else(|| self.tx.as_ref().and_then(|t| t.last_ts));
        self.tx = Some(TxContinuity { ssrc: s.ssrc, seq, rtx_seq, last_ts });
    }

    /// Codec d'envoi : celui de la Session Description, à défaut le premier encodable.
    pub fn send_codec(&self) -> Option<Codec> {
        self.send_codec.or_else(|| self.offers.iter().find(|o| o.encode && o.packetizable()).map(|o| o.codec))
    }

    fn offer_for(&self, codec: Codec) -> Option<CodecOffer> {
        self.offers.iter().copied().find(|o| o.codec == codec)
    }

    /// op 12 à envoyer pour annoncer (ou couper) notre vidéo.
    pub fn set_state(&mut self, active: bool, width: u32, height: u32, fps: u32) -> Value {
        if !active {
            self.active = None;
            self.retire_sender();
            return json!({"op": 12, "d": {"audio_ssrc": self.audio_ssrc, "video_ssrc": 0, "rtx_ssrc": 0, "streams": []}});
        }
        self.active = Some((width, height, fps));
        json!({"op": 12, "d": {
            "audio_ssrc": self.audio_ssrc,
            "video_ssrc": self.video_ssrc,
            "rtx_ssrc": self.rtx_ssrc,
            "streams": [{
                "type": "video",
                "rid": "100",
                "ssrc": self.video_ssrc,
                "rtx_ssrc": self.rtx_ssrc,
                "active": true,
                "quality": 100,
                "max_bitrate": max_bitrate(width, height, fps),
                "max_framerate": fps,
                "max_resolution": {"type": "fixed", "width": width, "height": height},
            }],
        }})
    }

    /// op 12 reçu : `(utilisateur, vidéo active)`.
    pub fn on_video_op(&mut self, d: &Value, me: u64) -> Option<(u64, bool)> {
        let user = match &d["user_id"] {
            Value::String(s) => s.parse().ok()?,
            v => v.as_u64()?,
        };
        if user == me {
            return None;
        }
        let ssrc32 = |v: &Value| v.as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v != 0);
        let streams = d["streams"].as_array().map(Vec::as_slice).unwrap_or_default();
        let video = ssrc32(&d["video_ssrc"]).or_else(|| streams.iter().find_map(|s| ssrc32(&s["ssrc"])));
        let any_active = streams.is_empty() || streams.iter().any(|s| s["active"].as_bool().unwrap_or(true));
        let Some(video) = video.filter(|_| any_active) else {
            self.user_left(user);
            return Some((user, false));
        };
        // Même personne, même SSRC, flux toujours actif : on garde le récepteur
        // (un neuf jetterait l'image clé qui suit) et on ne refait que la table RTX.
        let kept = self.remotes.remove(&video).filter(|r| r.user == user);
        self.user_left(user);
        self.remotes.insert(video, kept.unwrap_or(Remote::new(user)));
        let rtx = streams.iter().find(|s| ssrc32(&s["ssrc"]) == Some(video)).and_then(|s| ssrc32(&s["rtx_ssrc"]));
        self.rtx.insert(rtx.unwrap_or(video.wrapping_add(1)), video);
        Some((user, true))
    }

    pub fn user_left(&mut self, user: u64) {
        self.remotes.retain(|_, r| r.user != user);
        let remotes = &self.remotes;
        self.rtx.retain(|_, v| remotes.contains_key(v));
    }

    /// Personne dont `ssrc` est le flux vidéo regardé (pas sa retransmission).
    pub fn user_of(&self, ssrc: u32) -> Option<u64> {
        self.remotes.get(&ssrc).map(|r| r.user)
    }

    /// Le paquet de cette SSRC est de la vidéo (ou son RTX).
    pub fn owns(&self, ssrc: u32) -> bool {
        self.remotes.contains_key(&ssrc) || self.rtx.contains_key(&ssrc)
    }

    fn codec_of(&self, payload_type: u8) -> Option<(Codec, bool)> {
        self.offers.iter().find_map(|o| {
            if o.payload_type == payload_type {
                Some((o.codec, false))
            } else if o.rtx_payload_type == payload_type {
                Some((o.codec, true))
            } else {
                None
            }
        })
    }

    fn feedback_ssrc(&self) -> u32 {
        if self.video_ssrc != 0 { self.video_ssrc } else { self.audio_ssrc }
    }

    /// Paquet vidéo reçu (charge utile déchiffrée par le transport).
    pub fn on_rtp(&mut self, m: RtpMeta, payload: &[u8], now: Instant) -> Option<Received> {
        let RtpMeta { ssrc, payload_type, seq, ts, marker } = m;
        let (codec, is_rtx) = self.codec_of(payload_type)?;
        if !self.offer_for(codec).is_some_and(|o| o.decode) {
            return None;
        }
        let (media, p) = if is_rtx {
            let media = *self.rtx.get(&ssrc)?;
            let (osn, original) = send::unwrap_rtx(payload)?;
            (media, Incoming { seq: osn, ts, marker, payload: original.to_vec() })
        } else {
            (ssrc, Incoming { seq, ts, marker, payload: payload.to_vec() })
        };
        let sender = self.feedback_ssrc();
        let remote = self.remotes.get_mut(&media)?;
        // Les renvois RTX ne comptent pas dans les rapports de réception du flux.
        if !is_rtx {
            self.retours.media(media, seq, ts, now);
        }
        if remote.rx.as_ref().is_none_or(|r| r.codec() != codec) {
            // Un RTX n'ouvre ni ne change le codec : celui d'un ancien codec
            // détruirait le récepteur du nouveau et son image clé en cours.
            if is_rtx {
                return None;
            }
            remote.rx = Some(Receiver::new(codec).with_ssrc(media));
        }
        let rx = remote.rx.as_mut()?;
        let mut out = recv::Output::default();
        if is_rtx {
            rx.push_rtx(p, now, &mut out);
        } else {
            rx.push(p, now, &mut out);
        }
        if !out.frames.is_empty() {
            remote.since = Some(now);
            if out.frames.iter().any(|f| f.keyframe) {
                remote.fir = None;
            }
        }
        remote.bilan.pli_rx += u32::from(out.pli);
        Some(Self::received(sender, media, remote.user, codec, out))
    }

    fn received(sender: u32, media: u32, user_id: u64, codec: Codec, out: recv::Output) -> Received {
        let mut rtcp_out = Vec::new();
        if !out.nack.is_empty() {
            rtcp_out.push(rtcp::nack(sender, media, &out.nack));
        }
        if out.pli {
            rtcp_out.push(rtcp::pli(sender, media));
        }
        Received { user_id, codec: Some(codec), frames: out.frames, rtcp: rtcp_out }
    }

    /// Paquet authentifié (vidéo, RTX ou son) portant un numéro d'extension 5 :
    /// tous les médias comptent, sans quoi les numéros des autres passeraient
    /// pour des pertes dans le retour de transport.
    pub fn on_transport(&mut self, sequence: u16, now: Instant) {
        self.retours.transport(sequence, now);
    }

    /// Au moins un flux vidéo à surveiller : la connexion arme alors sa minuterie.
    pub fn receiving(&self) -> bool {
        !self.remotes.is_empty()
    }

    /// Minuterie (appelée toutes les quelques dizaines de millisecondes quand
    /// [`Link::receiving`]) : relance des NACK et abandon des images bloquées
    /// sans attendre de paquet, chien de garde d'une seconde sur les flux
    /// regardés, op 15 renvoyée toutes les 5 s (idée de Serein, © 2026 Serein
    /// contributors, sans reprise de code).
    pub fn tick(&mut self, now: Instant) -> Tick {
        let mut tick = Tick::default();
        let sender = self.feedback_ssrc();
        let mut watched = false;
        let mut stalled = false;
        let mut dogs: Vec<(u32, u8)> = Vec::new();
        for (&media, r) in self.remotes.iter_mut() {
            let keep = self.wants.get(&r.user).is_some_and(|q| *q > 0);
            if !keep {
                r.since = None;
                r.kicked = None;
                r.fir = None;
                r.bilan.since = None;
            } else {
                watched = true;
                let since = *r.since.get_or_insert(now);
                // Clés de bout en bout pas encore là : une demande n'y changerait rien.
                let held = r.rx.as_ref().is_some_and(Receiver::held);
                if !held && now.saturating_duration_since(since) >= STALL && r.kicked.is_none_or(|k| now.saturating_duration_since(k) >= STALL) {
                    r.kicked = Some(now);
                    stalled = true;
                    // Le PLI du chien de garde vaut celui du récepteur, sans rien
                    // jeter : un écran immobile ne rend pas les images P illisibles.
                    if let Some(rx) = r.rx.as_mut() {
                        rx.note_pli(now);
                    }
                    let fir = *r.fir.get_or_insert_with(|| {
                        self.fir_seq = self.fir_seq.wrapping_add(1);
                        self.fir_seq
                    });
                    r.bilan.pli_dog += 1;
                    r.bilan.fir += 1;
                    crate::sharelog::line(format_args!("vidéo reçue (ssrc {media}) : chien de garde, aucune image depuis {} ms, PLI et FIR n° {fir}", now.saturating_duration_since(since).as_millis()));
                    dogs.push((media, fir));
                }
                r.log_bilan(media, now);
            }
            // Qualité voulue explicitement à 0 : flux non regardé, ni PLI ni NACK
            // (pas de préchargement). Une entrée absente reste traitée comme avant.
            let unwatched = self.wants.get(&r.user) == Some(&0);
            if !unwatched && let Some(rx) = r.rx.as_mut() {
                let mut out = recv::Output::default();
                rx.tick(now, &mut out);
                if !out.frames.is_empty() {
                    r.since = Some(now);
                    if out.frames.iter().any(|f| f.keyframe) {
                        r.fir = None;
                    }
                }
                r.bilan.pli_rx += u32::from(out.pli);
                if !out.frames.is_empty() || !out.nack.is_empty() || out.pli {
                    tick.received.push(Self::received(sender, media, r.user, rx.codec(), out));
                }
            }
        }
        for (media, fir) in dogs {
            let mut p = rtcp::pli(sender, media);
            p.extend(rtcp::fir(sender, media, fir));
            tick.rtcp.push(p);
        }
        // Retours du spectateur : seulement ce qui est arrivé depuis le dernier,
        // et pas pour un flux dont la qualité voulue est à 0 (non regardé).
        let (remotes, wants) = (&self.remotes, &self.wants);
        let live = |ssrc| remotes.get(&ssrc).is_some_and(|r| wants.get(&r.user) != Some(&0));
        tick.rtcp.extend(self.retours.due(sender, now, live));
        // Le premier tic d'un flux regardé arme seulement l'horloge : l'op 15
        // de la demande de qualité vient de partir, ou part à l'op 12.
        if !watched {
            self.wants_at = None;
        } else if self.wants_at.is_none() {
            self.wants_at = Some(now);
        }
        let due = watched
            && self.wants_at.is_some_and(|t| {
                let age = now.saturating_duration_since(t);
                age >= WANTS_EVERY || (stalled && age >= WANTS_MIN_GAP)
            });
        if due && let Some(op) = self.wants_op() {
            self.wants_at = Some(now);
            tick.wants = Some(op);
        }
        tick
    }

    /// Image perdue après réassemblage (DAVE, file pleine) : le récepteur
    /// jette jusqu'à la prochaine image clé et la demande (PLI, rythme borné).
    pub fn lost_frame(&mut self, user: u64) {
        for r in self.remotes.values_mut().filter(|r| r.user == user) {
            if let Some(rx) = r.rx.as_mut() {
                rx.want_keyframe();
            }
        }
    }

    /// Image clé demandée par le décodeur au flux de `user` : le récepteur jette
    /// jusqu'à elle. Une seule file de demandes avec celles du récepteur et du
    /// chien de garde : un PLI part s'il n'en est pas parti un il y a moins de
    /// 500 ms (sinon `None`, et le récepteur redemandera à son tour). Pas de FIR :
    /// seul le chien de garde en envoie.
    pub fn request_keyframe(&mut self, user: u64, now: Instant) -> Option<Vec<u8>> {
        let sender = self.feedback_ssrc();
        let (&media, remote) = self.remotes.iter_mut().find(|(_, r)| r.user == user)?;
        let send = match remote.rx.as_mut() {
            Some(rx) => rx.request_pli(now),
            None => true,
        };
        if !send {
            return None;
        }
        remote.bilan.pli_dec += 1;
        Some(rtcp::pli(sender, media))
    }

    /// Image perdue faute de clés de bout en bout (pas encore installées, ou
    /// pas dans le groupe) : une image clé reste voulue, mais n'est pas
    /// redemandée avant [`Link::keys_ready`].
    pub fn lost_frame_waiting_keys(&mut self, user: u64) {
        for r in self.remotes.values_mut().filter(|r| r.user == user) {
            r.bilan.dave_wait += 1;
            if let Some(rx) = r.rx.as_mut() {
                rx.hold();
            }
        }
    }

    /// Une image n'a pas pu être déchiffrée alors que les clés sont là (compté).
    pub fn note_decrypt_failure(&mut self, user: u64) {
        for r in self.remotes.values_mut().filter(|r| r.user == user) {
            r.bilan.dave_fail += 1;
        }
    }

    /// Les clés de bout en bout de ceux dont `ready` dit oui sont installées :
    /// leur image clé voulue est enfin redemandée (une demande, au rythme borné).
    pub fn keys_ready(&mut self, ready: impl Fn(u64) -> bool) {
        for r in self.remotes.values_mut() {
            if let Some(rx) = r.rx.as_mut()
                && rx.held()
                && ready(r.user)
            {
                rx.release();
            }
        }
    }

    /// RTCP reçu (en clair) : retransmissions et demande d'image clé.
    pub fn on_rtcp(&mut self, plain: &[u8]) -> Feedback {
        self.retours.on_rtcp(plain, Instant::now());
        let mut out = Feedback::default();
        let mine = self.video_ssrc;
        for f in rtcp::parse(plain) {
            match f {
                rtcp::Feedback::Nack { media, seqs } if media == mine => {
                    if let Some(s) = self.sender.as_mut() {
                        out.retransmit.extend(s.retransmit(&seqs));
                    }
                }
                rtcp::Feedback::Pli { media } if media == mine => out.keyframe = true,
                rtcp::Feedback::Fir { ssrcs } if ssrcs.contains(&mine) => out.keyframe = true,
                _ => {}
            }
        }
        out.keyframe &= self.active.is_some();
        out
    }

    /// Paquets d'une image à envoyer (`data` : l'image après DAVE) et, s'il
    /// est dû, le rapport d'émetteur. Rien tant que la vidéo n'est pas
    /// annoncée ou si le codec n'est pas celui négocié.
    pub fn send_frame(&mut self, codec: Codec, ts90k: u32, data: &[u8], now: Instant) -> (Vec<RtpOut>, Option<Vec<u8>>) {
        if self.active.is_none() || self.video_ssrc == 0 {
            return (Vec::new(), None);
        }
        if self.send_codec() != Some(codec) {
            return (Vec::new(), None);
        }
        if self.sender.as_ref().is_none_or(|s| s.codec != codec) {
            let Some(o) = self.offer_for(codec) else { return (Vec::new(), None) };
            self.retire_sender();
            let ssrc = self.video_ssrc;
            let (seq, rtx_seq) = match &self.tx {
                Some(t) if t.ssrc == ssrc => (t.seq, t.rtx_seq),
                _ => (random_seq(), random_seq()),
            };
            // La première image suit la dernière envoyée d'au moins une période,
            // ou du temps réellement écoulé (RTP et NTP des rapports restent d'accord).
            let step = self.last_frame_at.map_or(MIN_TS_STEP, |t| {
                let ticks = now.saturating_duration_since(t).as_millis().saturating_mul(90).min(1 << 30) as u32;
                ticks.max(MIN_TS_STEP)
            });
            if let Some(last) = self.tx.as_ref().filter(|t| t.ssrc == ssrc).and_then(|t| t.last_ts)
                && (ts90k.wrapping_add(self.ts_offset).wrapping_sub(last) as i32) < step as i32
            {
                self.ts_offset = last.wrapping_add(step).wrapping_sub(ts90k);
            }
            self.sender = Some(Sender::new(codec, ssrc, self.rtx_ssrc, o.payload_type, o.rtx_payload_type, seq, rtx_seq));
        }
        let ts90k = ts90k.wrapping_add(self.ts_offset);
        let Some(s) = self.sender.as_mut() else { return (Vec::new(), None) };
        let pkts = s.frame(ts90k, data).unwrap_or_default();
        let sr = s.sender_report(now);
        self.last_frame_at = Some(now);
        (pkts, sr)
    }

    /// Qualités voulues (0 à 100 ; 0 : ne plus rien envoyer) pour la vidéo
    /// de ces personnes ; rend l'op 15 si elle change quelque chose.
    pub fn set_wants(&mut self, wants: &[(u64, u8)]) -> Option<Value> {
        let mut changed = false;
        for &(user, q) in wants {
            let q = q.min(100);
            changed |= self.wants.insert(user, q) != Some(q);
        }
        if !changed {
            return None;
        }
        self.wants_op()
    }

    /// Op 15 Media Sink Wants (docs.discord.food, Voice Connections) : clés =
    /// SSRC vidéo principales (pas RTX), valeurs de 0 à 100. `None` si aucune
    /// personne réglée n'a encore de SSRC connue.
    pub fn wants_op(&self) -> Option<Value> {
        let mut d = serde_json::Map::new();
        for (ssrc, r) in &self.remotes {
            if let Some(q) = self.wants.get(&r.user) {
                d.insert(ssrc.to_string(), json!(q));
            }
        }
        (!d.is_empty()).then(|| json!({"op": 15, "d": d}))
    }

    /// Une qualité est réglée pour cette personne (à renvoyer après son op 12).
    pub fn wanted(&self, user: u64) -> bool {
        self.wants.contains_key(&user)
    }
}

#[cfg(test)]
mod tests;
