//! RTCP de la vidéo : NACK générique (RTPFB, FMT 1, RFC 4585 6.2.1), PLI
//! (PSFB, FMT 1, RFC 4585 6.3.1), FIR (PSFB, FMT 4, RFC 5104 4.3.1) et
//! rapport d'émetteur (SR, RFC 3550 6.4.1).
//!
//! Chiffrement de transport (docs.discord.food, Voice Connections : « RTCP
//! feedback packets keep the RTCP header clear as authenticated data and
//! encrypt the feedback body ») : l'en-tête en clair fait 8 octets (en-tête
//! commun et SSRC de l'expéditeur), le reste est chiffré, le compteur suit.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::super::crypt::{Cipher, NONCE_LEN, TAG_LEN};

/// En-tête RTCP laissé en clair (données authentifiées).
pub const AAD_LEN: usize = 8;
/// Cadence des rapports d'émetteur, pour chaque SSRC émise.
pub const SR_EVERY: Duration = Duration::from_secs(5);
const SR: u8 = 200;
const RTPFB: u8 = 205;
const PSFB: u8 = 206;

/// Heure NTP (secondes depuis 1900 en virgule fixe 32.32).
pub fn ntp_now() -> u64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() + 2_208_988_800;
    let frac = (u64::from(d.subsec_nanos()) << 32) / 1_000_000_000;
    secs << 32 | frac
}

/// Demande reçue d'un abonné.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Feedback {
    Nack { media: u32, seqs: Vec<u16> },
    Pli { media: u32 },
    /// SSRC dont une image complète est demandée.
    Fir { ssrcs: Vec<u32> },
}

fn packet(fmt: u8, pt: u8, sender: u32, body: &[u8]) -> Vec<u8> {
    let words = (4 + body.len()) / 4;
    let mut p = Vec::with_capacity(4 + 4 + body.len());
    p.push(0x80 | (fmt & 0x1F));
    p.push(pt);
    p.extend_from_slice(&(words as u16).to_be_bytes());
    p.extend_from_slice(&sender.to_be_bytes());
    p.extend_from_slice(body);
    p
}

/// NACK des numéros `seqs` (regroupés en PID + masque de 16 suivants).
pub fn nack(sender: u32, media: u32, seqs: &[u16]) -> Vec<u8> {
    let mut sorted = seqs.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut body = media.to_be_bytes().to_vec();
    let mut i = 0;
    while i < sorted.len() {
        let pid = sorted[i];
        let mut blp = 0u16;
        i += 1;
        while i < sorted.len() {
            let d = sorted[i].wrapping_sub(pid);
            if !(1..=16).contains(&d) {
                break;
            }
            blp |= 1 << (d - 1);
            i += 1;
        }
        body.extend_from_slice(&pid.to_be_bytes());
        body.extend_from_slice(&blp.to_be_bytes());
    }
    packet(1, RTPFB, sender, &body)
}

pub fn pli(sender: u32, media: u32) -> Vec<u8> {
    packet(1, PSFB, sender, &media.to_be_bytes())
}

/// FIR : la SSRC de média de l'en-tête vaut 0, la cible est dans le FCI.
pub fn fir(sender: u32, media: u32, seq_nr: u8) -> Vec<u8> {
    let mut body = vec![0u8; 4];
    body.extend_from_slice(&media.to_be_bytes());
    body.extend_from_slice(&[seq_nr, 0, 0, 0]);
    packet(4, PSFB, sender, &body)
}

/// Rapport d'émetteur sans bloc de réception.
pub fn sender_report(ssrc: u32, ntp: u64, rtp_ts: u32, packets: u32, octets: u32) -> Vec<u8> {
    let mut body = ntp.to_be_bytes().to_vec();
    body.extend_from_slice(&rtp_ts.to_be_bytes());
    body.extend_from_slice(&packets.to_be_bytes());
    body.extend_from_slice(&octets.to_be_bytes());
    packet(0, SR, ssrc, &body)
}

/// Demandes contenues dans un paquet RTCP composé (en clair). Les autres
/// types (rapports de réception…) n'agissent sur rien ici : `Census` les
/// compte pour le journal.
pub fn parse(mut b: &[u8]) -> Vec<Feedback> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let fmt = b[0] & 0x1F;
        let pt = b[1];
        let len = 4 * (usize::from(u16::from_be_bytes([b[2], b[3]])) + 1);
        if b[0] >> 6 != 2 || len > b.len() {
            break;
        }
        let p = &b[..len];
        b = &b[len..];
        if p.len() < 12 {
            continue;
        }
        let media = u32::from_be_bytes([p[8], p[9], p[10], p[11]]);
        let fci = &p[12..];
        match (pt, fmt) {
            (RTPFB, 1) => {
                let mut seqs = Vec::new();
                for c in fci.as_chunks::<4>().0 {
                    let pid = u16::from_be_bytes([c[0], c[1]]);
                    let blp = u16::from_be_bytes([c[2], c[3]]);
                    seqs.push(pid);
                    seqs.extend((0..16).filter(|k| blp & (1 << k) != 0).map(|k| pid.wrapping_add(k + 1)));
                }
                out.push(Feedback::Nack { media, seqs });
            }
            (PSFB, 1) => out.push(Feedback::Pli { media }),
            (PSFB, 4) => out.push(Feedback::Fir { ssrcs: fci.as_chunks::<8>().0.iter().map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect() }),
            _ => {}
        }
    }
    out
}

const RR: u8 = 201;
const SDES: u8 = 202;
const BYE: u8 = 203;

/// Bloc de rapport (24 octets) d'un SR ou d'un RR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub ssrc: u32,
    /// Part perdue, en 256es.
    pub lost: u8,
    /// Gigue, en unités d'horloge RTP.
    pub jitter: u32,
    pub lsr: u32,
    pub dlsr: u32,
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|s| <[u8; 4]>::try_from(s).ok()).map_or(0, u32::from_be_bytes)
}

/// Blocs de rapport d'une sous-trame (`p` en est une seule) ; rien si son
/// type n'est ni SR ni RR. Un RC mensonger ou une troncature bornent la lecture.
pub fn blocks(p: &[u8]) -> impl Iterator<Item = Block> + '_ {
    let start = match p.get(1) {
        Some(&SR) => 28,
        Some(&RR) => 8,
        _ => usize::MAX,
    };
    let rc = usize::from(p.first().map_or(0, |b| b & 0x1F));
    let n = if start == usize::MAX { 0 } else { rc.min(p.len().saturating_sub(start) / 24) };
    (0..n).map(move |i| {
        let o = start + i * 24;
        Block { ssrc: be32(p, o), lost: p.get(o + 4).copied().unwrap_or(0), jitter: be32(p, o + 12), lsr: be32(p, o + 16), dlsr: be32(p, o + 20) }
    })
}

/// Rapport d'émetteur lu dans un RTCP déchiffré : sa SSRC, l'heure NTP de
/// l'émetteur (32.32) et l'horodatage RTP du même instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderInfo {
    pub ssrc: u32,
    pub ntp: u64,
    pub rtp: u32,
}

/// Rapports d'émetteur d'un paquet RTCP composé (en clair). Un paquet
/// tronqué ou mal formé arrête la lecture ; les autres types sont ignorés.
pub fn sender_infos(mut b: &[u8]) -> Vec<SenderInfo> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let len = 4 * (usize::from(u16::from_be_bytes([b[2], b[3]])) + 1);
        if b[0] >> 6 != 2 || len > b.len() {
            break;
        }
        let (p, rest) = b.split_at(len);
        b = rest;
        if p[1] == SR && p.len() >= 28 {
            let ntp = u64::from_be_bytes([p[8], p[9], p[10], p[11], p[12], p[13], p[14], p[15]]);
            out.push(SenderInfo { ssrc: be32(p, 4), ntp, rtp: be32(p, 16) });
        }
    }
    out
}

/// Flux suivis au plus par [`SrFilter`] (le son et l'image d'un direct, avec de la marge).
const SR_STREAMS: usize = 8;
/// Écart RTP toléré entre un rapport et le dernier paquet reçu de la même SSRC : 10 s.
const SR_MAX_GAP_SECS: u64 = 10;

/// Validation des rapports d'émetteur d'un direct regardé : la SSRC doit être
/// connue (un paquet en est arrivé), l'heure NTP non nulle et croissante, et
/// l'horodatage RTP à moins de 10 s du dernier paquet reçu.
#[derive(Default)]
pub struct SrFilter {
    streams: [SrStream; SR_STREAMS],
    /// Emplacement repris quand tous sont pris (flux disparus, SSRC changées).
    cursor: usize,
}

#[derive(Clone, Copy, Default)]
struct SrStream {
    ssrc: u32,
    /// Dernier horodatage RTP reçu (`None` : emplacement libre).
    rtp: Option<u32>,
    /// Cadence du flux, en Hz (son 48 kHz, image 90 kHz).
    hz: u32,
    ntp: u64,
}

impl SrFilter {
    /// Un paquet RTP de la SSRC est arrivé (`hz` : 48 000 pour le son, 90 000 pour l'image).
    pub fn note_rtp(&mut self, ssrc: u32, rtp: u32, hz: u32) {
        let known = self.streams.iter().position(|s| s.rtp.is_some() && s.ssrc == ssrc);
        let at = known.or_else(|| self.streams.iter().position(|s| s.rtp.is_none())).unwrap_or_else(|| {
            // Tous pris : le plus ancien cède sa place.
            self.cursor = (self.cursor + 1) % SR_STREAMS;
            self.cursor
        });
        let s = &mut self.streams[at];
        if known.is_none() {
            *s = SrStream { ssrc, rtp: None, hz, ntp: 0 };
        }
        s.rtp = Some(rtp);
    }

    /// Le rapport est-il à retenir ? Refusé : SSRC inconnue, NTP nul ou qui
    /// ne croît pas, saut RTP de plus de 10 s.
    pub fn accept(&mut self, ssrc: u32, ntp: u64, rtp: u32) -> bool {
        let Some(s) = self.streams.iter_mut().find(|s| s.rtp.is_some() && s.ssrc == ssrc) else { return false };
        let Some(last) = s.rtp else { return false };
        let gap = i64::from(rtp.wrapping_sub(last) as i32).unsigned_abs();
        if ntp == 0 || ntp <= s.ntp || gap > u64::from(s.hz) * SR_MAX_GAP_SECS {
            return false;
        }
        s.ntp = ntp;
        true
    }

    /// Oublie tout (changement de session de transport).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// SSRC de mes flux (0 : ne désigne rien).
#[derive(Clone, Copy, Default)]
pub struct Mine {
    pub audio: u32,
    pub video: u32,
    pub rtx: u32,
}

/// Relevé des retours RTCP du serveur vocal, pour `partage.log` : des comptes
/// seulement, aucune SSRC n'est écrite. Observe sans agir.
#[derive(Default)]
pub struct Census {
    opened: u32,
    sr: u32,
    rr: u32,
    sdes: u32,
    bye: u32,
    nack: u32,
    twcc: u32,
    rtpfb_other: u32,
    pli: u32,
    fir: u32,
    remb: u32,
    psfb_other: u32,
    other: u32,
    refused: u32,
    refused_sr_rr: u32,
    vid_n: u32,
    vid_loss_sum: u64,
    vid_loss_max: u32,
    vid_jitter_max: u32,
    rtt_n: u32,
    rtt_min: u32,
    rtt_max: u32,
    senders: [u32; 4],
    n_senders: usize,
    rtx_n: u32,
    aud_n: u32,
    aud_loss_max: u32,
    /// Dernière part perdue sur mon son (dixièmes de %), pas encore remontée.
    aud_loss_last: Option<u16>,
    aud_jitter_max: u32,
    others_n: u32,
    remb_n: u32,
    remb_min: u64,
    remb_max: u64,
    beat_n: u32,
    beat_min: u32,
    beat_max: u32,
    /// Paquets vidéo partis (RTX exclus).
    pub video_sent: u64,
    /// Paquets de son partis.
    pub audio_sent: u64,
    /// Paquets redemandés par NACK.
    pub nacked: u64,
}

fn tenths(lost: u8) -> u32 {
    u32::from(lost) * 1000 / 256
}

/// Dixièmes de % écrits « 12.3 ».
fn pct(t: u64) -> String {
    format!("{}.{}", t / 10, t % 10)
}

impl Census {
    /// Un RTCP reçu qui n'a pas pu être déchiffré : son type se lit en clair.
    pub fn refused(&mut self, pkt: &[u8]) {
        self.refused = self.refused.saturating_add(1);
        if matches!(pkt.get(1), Some(&SR | &RR)) {
            self.refused_sr_rr = self.refused_sr_rr.saturating_add(1);
        }
    }

    /// Un RTCP déchiffré, parcouru comme `parse` ; `ntp` est l'heure des SR.
    pub fn opened(&mut self, plain: &[u8], mine: Mine, ntp: u64) {
        self.opened = self.opened.saturating_add(1);
        let mut b = plain;
        while b.len() >= 4 {
            let len = 4 * (usize::from(u16::from_be_bytes([b[2], b[3]])) + 1);
            if b[0] >> 6 != 2 || len > b.len() {
                break;
            }
            let (p, rest) = b.split_at(len);
            b = rest;
            self.sub(p, mine, ntp);
        }
    }

    /// Dernière part perdue sur mon son (dixièmes de %) d'un rapport reçu depuis le dernier appel.
    pub fn take_audio_loss(&mut self) -> Option<u16> {
        self.aud_loss_last.take()
    }

    fn sub(&mut self, p: &[u8], mine: Mine, ntp: u64) {
        let fmt = p[0] & 0x1F;
        let inc = |n: &mut u32| *n = n.saturating_add(1);
        match (p[1], fmt) {
            (SR, _) => inc(&mut self.sr),
            (RR, _) => inc(&mut self.rr),
            (SDES, _) => inc(&mut self.sdes),
            (BYE, _) => inc(&mut self.bye),
            (RTPFB, 1) => inc(&mut self.nack),
            (RTPFB, 15) => inc(&mut self.twcc),
            (RTPFB, _) => inc(&mut self.rtpfb_other),
            (PSFB, 1) => inc(&mut self.pli),
            (PSFB, 4) => inc(&mut self.fir),
            (PSFB, 15) if p.len() >= 16 && &p[12..16] == b"REMB" => {
                inc(&mut self.remb);
                self.remb_targets(p, mine);
            }
            (PSFB, _) => inc(&mut self.psfb_other),
            _ => inc(&mut self.other),
        }
        let mut video = false;
        for blk in blocks(p) {
            if mine.video != 0 && blk.ssrc == mine.video {
                video = true;
                self.video_block(&blk, ntp);
            } else if mine.rtx != 0 && blk.ssrc == mine.rtx {
                inc(&mut self.rtx_n);
            } else if mine.audio != 0 && blk.ssrc == mine.audio {
                inc(&mut self.aud_n);
                self.aud_loss_max = self.aud_loss_max.max(tenths(blk.lost));
                self.aud_loss_last = Some(tenths(blk.lost) as u16);
                self.aud_jitter_max = self.aud_jitter_max.max(blk.jitter / 48);
            } else {
                inc(&mut self.others_n);
            }
        }
        if video {
            let sender = be32(p, 4);
            if !self.senders[..self.n_senders].contains(&sender) && self.n_senders < self.senders.len() {
                self.senders[self.n_senders] = sender;
                self.n_senders += 1;
            }
        }
    }

    fn video_block(&mut self, blk: &Block, ntp: u64) {
        self.vid_n = self.vid_n.saturating_add(1);
        let t = tenths(blk.lost);
        self.vid_loss_sum += u64::from(t);
        self.vid_loss_max = self.vid_loss_max.max(t);
        self.vid_jitter_max = self.vid_jitter_max.max(blk.jitter / 90);
        if blk.lsr != 0 {
            let now = ((ntp >> 16) & 0xFFFF_FFFF) as u32;
            let rtt = now.wrapping_sub(blk.lsr).wrapping_sub(blk.dlsr) as i32;
            if (0..=10 * 65_536).contains(&rtt) {
                let ms = (rtt as u64 * 1000 / 65_536) as u32;
                self.rtt_min = if self.rtt_n == 0 { ms } else { self.rtt_min.min(ms) };
                self.rtt_max = self.rtt_max.max(ms);
                self.rtt_n = self.rtt_n.saturating_add(1);
            }
        }
    }

    /// Un REMB (au moins 16 octets, « REMB » reconnu) : débit annoncé s'il vise ma vidéo.
    fn remb_targets(&mut self, p: &[u8], mine: Mine) {
        if p.len() < 20 || mine.video == 0 {
            return;
        }
        let count = usize::from(p[16]);
        let exp = u32::from(p[17] >> 2);
        let mantissa = (u64::from(p[17] & 3) << 16) | (u64::from(p[18]) << 8) | u64::from(p[19]);
        let bps = if exp > 46 { u64::MAX } else { mantissa << exp };
        let listed = p.get(20..).unwrap_or_default().as_chunks::<4>().0;
        if listed.iter().take(count).any(|c| u32::from_be_bytes(*c) == mine.video) {
            let kbps = bps / 1000;
            self.remb_min = if self.remb_n == 0 { kbps } else { self.remb_min.min(kbps) };
            self.remb_max = self.remb_max.max(kbps);
            self.remb_n = self.remb_n.saturating_add(1);
        }
    }

    /// Battement accusé par la passerelle vocale, en ms.
    pub fn beat(&mut self, ms: u32) {
        self.beat_min = if self.beat_n == 0 { ms } else { self.beat_min.min(ms) };
        self.beat_max = self.beat_max.max(ms);
        self.beat_n = self.beat_n.saturating_add(1);
    }

    /// Au moins un RTCP a été ouvert ou refusé.
    pub fn received(&self) -> bool {
        self.opened > 0 || self.refused > 0
    }

    /// Une ligne à clés fixes, sans aucune SSRC.
    pub fn text(&self, secs: u64) -> String {
        use std::fmt::Write;
        let mut s = format!("rtcp reçu en {secs} s : ");
        if !self.received() {
            s.push_str("aucun");
        } else {
            let _ = write!(
                s,
                "SR {}, RR {}, SDES {}, BYE {}, NACK {}, TWCC {}, autre RTPFB {}, PLI {}, FIR {}, REMB {}, autre PSFB {}, autres {}, refusés {} (SR ou RR {}) ; rapports sur ma vidéo {}",
                self.sr, self.rr, self.sdes, self.bye, self.nack, self.twcc, self.rtpfb_other, self.pli, self.fir, self.remb, self.psfb_other, self.other, self.refused, self.refused_sr_rr, self.vid_n
            );
            if self.vid_n > 0 {
                let who = match self.n_senders {
                    0 | 1 => "de 1 émetteur".to_owned(),
                    n if n >= self.senders.len() => format!("de {n} émetteurs ou plus"),
                    n => format!("de {n} émetteurs"),
                };
                let _ = write!(s, " {who} (pertes moy {} %, max {} %, gigue max {} ms, ", pct(self.vid_loss_sum / u64::from(self.vid_n)), pct(u64::from(self.vid_loss_max)), self.vid_jitter_max);
                if self.rtt_n > 0 {
                    let _ = write!(s, "aller-retour {}-{} ms sur {})", self.rtt_min, self.rtt_max, self.rtt_n);
                } else {
                    s.push_str("aller-retour inconnu)");
                }
            }
            let _ = write!(s, ", sur mon RTX {}, sur mon son {}", self.rtx_n, self.aud_n);
            if self.aud_n > 0 {
                let _ = write!(s, " (pertes max {} %, gigue max {} ms)", pct(u64::from(self.aud_loss_max)), self.aud_jitter_max);
            }
            let _ = write!(s, ", autres {} ; REMB visant ma vidéo {}", self.others_n, self.remb_n);
            if self.remb_n > 0 {
                let _ = write!(s, " ({}-{} kb/s)", self.remb_min, self.remb_max);
            }
        }
        let _ = write!(s, " ; battement {}", self.beat_n);
        if self.beat_n > 0 {
            let _ = write!(s, " ({}-{} ms)", self.beat_min, self.beat_max);
        }
        let _ = write!(s, " ; partis : vidéo {} paquets, son {} ; redemandés par NACK {}", self.video_sent, self.audio_sent, self.nacked);
        s
    }
}

/// Paquet RTCP chiffré prêt à partir.
pub fn seal(cipher: &Cipher, plain: &[u8], counter: u32) -> Option<Vec<u8>> {
    if plain.len() < AAD_LEN {
        return None;
    }
    cipher.seal(&plain[..AAD_LEN], &plain[AAD_LEN..], counter)
}

/// RTCP reçu, en clair (en-tête compris). `None` : non authentifié.
pub fn open(cipher: &Cipher, pkt: &[u8]) -> Option<Vec<u8>> {
    if pkt.len() < AAD_LEN + TAG_LEN + NONCE_LEN {
        return None;
    }
    let end = pkt.len() - NONCE_LEN;
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&pkt[end..]);
    let body = cipher.open(&pkt[..AAD_LEN], &pkt[AAD_LEN..end], nonce)?;
    let mut out = pkt[..AAD_LEN].to_vec();
    out.extend_from_slice(&body);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::voice::crypt::Mode;

    #[test]
    fn nack_regroupe_et_relu() {
        let p = nack(1, 2, &[100, 101, 116, 117, 65535, 3]);
        assert_eq!(p.len() % 4, 0);
        assert_eq!(p[1], RTPFB);
        let parsed = parse(&p);
        let [Feedback::Nack { media: 2, seqs }] = parsed.as_slice() else { panic!("NACK attendu") };
        let mut s = seqs.clone();
        s.sort_unstable();
        assert_eq!(s, vec![3, 100, 101, 116, 117, 65535]);
    }

    #[test]
    fn pli_fir_et_rapports_composes() {
        let mut compound = sender_report(9, 1 << 32, 90_000, 10, 1000);
        compound.extend(pli(1, 7));
        compound.extend(fir(1, 8, 3));
        // Rapport de réception (ignoré).
        compound.extend([0x81, 201, 0, 1, 0, 0, 0, 5]);
        assert_eq!(parse(&compound), vec![Feedback::Pli { media: 7 }, Feedback::Fir { ssrcs: vec![8] }]);
        assert!(parse(&[0x81, 205, 0, 50, 0]).is_empty(), "longueur mensongère");
    }

    #[test]
    fn les_rapports_d_emetteur_se_lisent_dans_un_paquet_compose() {
        let mut compound = sender_report(9, 5 << 32 | 77, 90_000, 10, 1000);
        compound.extend(pli(1, 7));
        compound.extend(sender_report(10, 6 << 32, 48_000, 1, 1));
        assert_eq!(
            sender_infos(&compound),
            vec![SenderInfo { ssrc: 9, ntp: 5 << 32 | 77, rtp: 90_000 }, SenderInfo { ssrc: 10, ntp: 6 << 32, rtp: 48_000 }]
        );
        assert!(sender_infos(&compound[..20]).is_empty(), "paquet tronqué");
        assert!(sender_infos(&pli(1, 7)).is_empty());
    }

    #[test]
    fn un_rapport_d_emetteur_est_refuse_sans_paquet_vu_ni_ntp_croissant_ni_saut_rtp() {
        let mut f = SrFilter::default();
        // SSRC jamais vue : refusé.
        assert!(!f.accept(5, 1 << 32, 1000));
        f.note_rtp(5, 1000, 48_000);
        assert!(f.accept(5, 1 << 32, 1200));
        // NTP égal ou en arrière : refusé ; NTP nul : refusé.
        assert!(!f.accept(5, 1 << 32, 1200));
        assert!(!f.accept(5, (1 << 32) - 1, 1200));
        assert!(!f.accept(5, 0, 1200));
        // Saut RTP de 20 s : refusé (son à 48 kHz) ; 9 s : accepté.
        assert!(!f.accept(5, 3 << 32, 1000 + 20 * 48_000));
        assert!(f.accept(5, 3 << 32, 1000 + 9 * 48_000));
        // L'image à 90 kHz : 20 s refusées, bouclage à 32 bits sans saut.
        f.note_rtp(6, u32::MAX - 100, 90_000);
        assert!(f.accept(6, 4 << 32, 200));
        assert!(!f.accept(6, 5 << 32, 20 * 90_000));
        // Une autre SSRC n'est pas confondue.
        assert!(!f.accept(7, 9 << 32, 0));
    }

    #[test]
    fn le_filtre_des_rapports_reprend_la_place_du_plus_ancien_quand_il_est_plein() {
        let mut f = SrFilter::default();
        for s in 0..20u32 {
            f.note_rtp(s, 0, 48_000);
        }
        // Les dernières SSRC vues sont suivies ; la toute dernière l'est sûrement.
        assert!(f.accept(19, 1 << 32, 0));
    }

    #[test]
    fn chiffrement_aller_retour() {
        let c = Cipher::new(Mode::Aes256Gcm, [7; 32]).unwrap_or_else(|| panic!("clé"));
        let plain = pli(11, 22);
        let pkt = seal(&c, &plain, 5).unwrap_or_default();
        assert_eq!(&pkt[..8], &plain[..8], "en-tête en clair");
        assert_ne!(&pkt[8..12], &plain[8..12]);
        assert_eq!(open(&c, &pkt), Some(plain));
        let mut bad = pkt.clone();
        bad[1] ^= 1;
        assert_eq!(open(&c, &bad), None);
    }
}

#[cfg(test)]
mod releve_tests {
    use super::*;

    const VIDEO: u32 = 0x1234_5678;
    const AUDIO: u32 = 0x0ABC_DEF0;
    const RTX: u32 = 0x1234_5679;
    const MINE: Mine = Mine { audio: AUDIO, video: VIDEO, rtx: RTX };

    fn block(ssrc: u32, lost: u8, jitter: u32, lsr: u32, dlsr: u32) -> Vec<u8> {
        let mut b = ssrc.to_be_bytes().to_vec();
        b.push(lost);
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0]);
        b.extend_from_slice(&jitter.to_be_bytes());
        b.extend_from_slice(&lsr.to_be_bytes());
        b.extend_from_slice(&dlsr.to_be_bytes());
        b
    }

    fn rr(sender: u32, blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut p = vec![0x80 | blocks.len() as u8, RR, 0, 0];
        p.extend_from_slice(&sender.to_be_bytes());
        for b in blocks {
            p.extend_from_slice(b);
        }
        let words = (p.len() / 4 - 1) as u16;
        p[2..4].copy_from_slice(&words.to_be_bytes());
        p
    }

    fn sr(sender: u32, blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut p = sender_report(sender, 0, 0, 0, 0);
        p[0] |= blocks.len() as u8;
        for b in blocks {
            p.extend_from_slice(b);
        }
        let words = (p.len() / 4 - 1) as u16;
        p[2..4].copy_from_slice(&words.to_be_bytes());
        p
    }

    fn remb(ssrcs: &[u32], exp: u8, mantissa: u32) -> Vec<u8> {
        let mut body = 0u32.to_be_bytes().to_vec();
        body.extend_from_slice(b"REMB");
        body.push(ssrcs.len() as u8);
        body.push(exp << 2 | (mantissa >> 16) as u8);
        body.extend_from_slice(&(mantissa as u16).to_be_bytes());
        for s in ssrcs {
            body.extend_from_slice(&s.to_be_bytes());
        }
        packet(15, PSFB, 7, &body)
    }

    fn compact(ntp: u64) -> u32 {
        ((ntp >> 16) & 0xFFFF_FFFF) as u32
    }

    #[test]
    fn releve_compose_complet() {
        let ntp = ntp_now();
        let lsr = compact(ntp - (1 << 32) / 10);
        let mut c = sr(0xE1, &[block(VIDEO, 64, 1800, lsr, 1311)]);
        c.extend(rr(0xE2, &[block(AUDIO, 13, 480, 0, 0), block(RTX, 0, 0, 0, 0), block(0x55, 0, 0, 0, 0)]));
        c.extend([0x81, SDES, 0, 1, 0, 0, 0, 1]);
        c.extend([0x81, BYE, 0, 1, 0, 0, 0, 1]);
        c.extend(nack(1, VIDEO, &[5]));
        c.extend(packet(15, RTPFB, 1, &[0; 4]));
        c.extend(pli(1, VIDEO));
        c.extend(fir(1, VIDEO, 1));
        c.extend(remb(&[VIDEO], 3, 62_500));
        c.extend([0x80, 204, 0, 1, 0, 0, 0, 1]);
        let mut cen = Census::default();
        cen.opened(&c, MINE, ntp);
        assert_eq!((cen.sr, cen.rr, cen.sdes, cen.bye, cen.nack, cen.twcc, cen.pli, cen.fir, cen.remb, cen.other), (1, 1, 1, 1, 1, 1, 1, 1, 1, 1));
        assert_eq!((cen.vid_n, cen.aud_n, cen.rtx_n, cen.others_n), (1, 1, 1, 1));
        assert_eq!(cen.n_senders, 1);
        assert_eq!((cen.remb_n, cen.remb_min, cen.remb_max), (1, 500, 500));
        assert_eq!(cen.vid_loss_max, 250);
        assert_eq!(cen.vid_jitter_max, 20);
        assert_eq!(cen.aud_loss_max, 50);
        assert_eq!(cen.take_audio_loss(), Some(50));
        assert_eq!(cen.take_audio_loss(), None, "remontée une seule fois");
        assert_eq!(cen.aud_jitter_max, 10);
        assert_eq!(cen.rtt_n, 1);
        assert!(cen.rtt_min.abs_diff(80) <= 1, "aller-retour {} ms", cen.rtt_min);
        assert!(cen.received());
    }

    #[test]
    fn emetteurs_distincts() {
        let mut c = Census::default();
        for s in [1, 2] {
            c.opened(&rr(s, &[block(VIDEO, 0, 0, 0, 0)]), MINE, 0);
        }
        assert!(c.text(60).contains("de 2 émetteurs"));
        let mut c = Census::default();
        for s in [1, 2, 3, 4, 5, 1] {
            c.opened(&rr(s, &[block(VIDEO, 0, 0, 0, 0)]), MINE, 0);
        }
        assert!(c.text(60).contains("de 4 émetteurs ou plus"));
    }

    #[test]
    fn rc_menteur_et_troncature() {
        let mut p = rr(1, &[block(VIDEO, 0, 0, 0, 0)]);
        p[0] = 0x80 | 5;
        assert_eq!(blocks(&p).count(), 1);
        let mut s = sr(1, &[]);
        s[0] |= 1;
        assert_eq!(blocks(&s).count(), 0);
        let mut court = sr(1, &[]);
        court.truncate(20);
        court[0] |= 1;
        assert_eq!(blocks(&court).count(), 0);
        let mut c = Census::default();
        c.opened(&[0x80, RR, 0xFF, 0xFF, 0, 0, 0, 1], MINE, 0);
        assert_eq!(c.rr, 0);
    }

    #[test]
    fn aller_retour_ignore() {
        let ntp = ntp_now();
        let now = compact(ntp);
        let mut c = Census::default();
        c.opened(&rr(1, &[block(VIDEO, 0, 0, 0, 0)]), MINE, ntp);
        c.opened(&rr(1, &[block(VIDEO, 0, 0, now.wrapping_add(65_536), 0)]), MINE, ntp);
        c.opened(&rr(1, &[block(VIDEO, 0, 0, now.wrapping_sub(11 * 65_536), 0)]), MINE, ntp);
        c.opened(&rr(1, &[block(AUDIO, 0, 0, now.wrapping_sub(65_536), 0)]), MINE, ntp);
        assert_eq!(c.rtt_n, 0);
        assert!(c.text(60).contains("aller-retour inconnu"));
    }

    #[test]
    fn remb_sans_identifiant() {
        let mut c = Census::default();
        let mut p = remb(&[VIDEO], 3, 10);
        p[12..16].copy_from_slice(b"XXXX");
        c.opened(&p, MINE, 0);
        assert_eq!((c.remb, c.psfb_other), (0, 1));
        c.opened(&remb(&[VIDEO], 63, 1 << 17), MINE, 0);
        assert_eq!((c.remb, c.remb_n), (1, 1));
        assert_eq!(c.remb_max, u64::MAX / 1000);
    }

    #[test]
    fn refuses_par_type() {
        let mut c = Census::default();
        c.refused(&[0x80, RR, 0, 0]);
        c.refused(&[0x80, RTPFB, 0, 0]);
        c.refused(&[0x80]);
        assert_eq!((c.refused, c.refused_sr_rr), (3, 1));
        assert!(c.received());
    }

    #[test]
    fn ligne_sans_identifiant() {
        let mut c = Census::default();
        let (a, b) = (305_419_896u32, 3_405_691_582u32);
        let mine = Mine { audio: a, video: b, rtx: 0 };
        c.opened(&sr(0x1111_2222, &[block(b, 3, 90, 0, 0), block(a, 3, 48, 0, 0)]), mine, 0);
        c.opened(&remb(&[b], 2, 100), mine, 0);
        let t = c.text(60);
        for bad in ["305419896", "3405691582", &format!("{a:x}"), &format!("{a:X}"), &format!("{b:x}"), &format!("{b:X}"), "286331426"] {
            assert!(!t.contains(bad), "{bad} dans {t}");
        }
        for key in ["SR 1", "REMB visant ma vidéo 1", "battement 0", "partis : vidéo 0 paquets", "redemandés par NACK 0"] {
            assert!(t.contains(key), "{key} absent de {t}");
        }
        let mut v = Census { audio_sent: 5, ..Census::default() };
        assert!(v.text(30).starts_with("rtcp reçu en 30 s : aucun ; battement 0"));
        v.beat(40);
        v.beat(60);
        assert!(v.text(30).contains("battement 2 (40-60 ms)"));
    }
}
