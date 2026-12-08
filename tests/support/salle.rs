//! Salle vocale simulée : plusieurs clients sur le même serveur, chacun avec
//! son SSRC et sa propre session vocale, un relais UDP qui ne voit jamais le
//! clair, des pertes réglables (graine fixe) et la passerelle DAVE simulée
//! (`ferrocord::net::voice::dave::sim`, fonctionnalité `essais-dave`) pour les
//! ops 21 à 31. Tout reste sur 127.0.0.1.
//!
//! Le serveur numérote ce qu'il envoie et le garde : une reprise (op 7)
//! rejoue ce que le client n'a pas accusé, comme la vraie passerelle.

#![allow(dead_code)]

use super::voice::{CHANNEL, GUILD, KEY, VOICE_TOKEN};
use ferrocord::net::voice::{
    crypt::{Cipher, Mode},
    dave::sim::{encode_server, Gateway, Partagee, ToClient},
    e2ee::Outgoing,
    rtp, ConnKind, Secret, VoiceParams,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard,
    },
};
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
};
use tokio_tungstenite::tungstenite::Message as WsMsg;

/// Ce que le serveur écrit sur la WebSocket d'un client.
enum Frame {
    Text(String),
    Bin(Vec<u8>),
    /// Coupure brutale (sans trame de fermeture).
    Cut,
}

#[derive(Default)]
struct User {
    ssrc: u32,
    session_id: String,
    udp: Option<SocketAddr>,
    /// Dans la salle (entré, pas encore parti).
    present: bool,
    /// Connexion WebSocket en cours, et son numéro (pour ne détacher que la sienne).
    live: Option<(u64, mpsc::UnboundedSender<Frame>)>,
    generation: u64,
    next_seq: u16,
    /// Ce qui a été envoyé, rejoué à la reprise : (séquence, trame).
    sent: VecDeque<(u16, WsMsg)>,
    session: Option<Partagee>,
    /// Dernières ops 5 et 12 de ce membre, redites à ceux qui arrivent ensuite.
    last5: Option<Value>,
    last12: Option<Value>,
}

#[derive(Default)]
struct Cfg {
    /// Pertes en millièmes, par (expéditeur, destinataire), sur les paquets RTP.
    loss: HashMap<(u64, u64), u32>,
    /// Les exécutions de transition (op 22) sont retenues.
    hold_exec: bool,
    held: Vec<(u64, ToClient)>,
    /// Le prochain Commit (op 29) pour ce membre est abîmé.
    corrupt_commit: Option<u64>,
    needles: Vec<Vec<u8>>,
}

struct Inner {
    gw: Mutex<Gateway>,
    users: Mutex<HashMap<u64, User>>,
    cfg: Mutex<Cfg>,
    rng: Mutex<u64>,
    udp: UdpSocket,
    ws_port: u16,
    kind: ConnKind,
    leaks: AtomicUsize,
    relayed: AtomicUsize,
    dropped: AtomicUsize,
    ssrcs: AtomicUsize,
    /// Le transport chiffré, que le serveur défait pour voir ce qu'il relaie.
    transport: Cipher,
}

/// Compteurs du relais.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relais {
    pub relayed: usize,
    pub dropped: usize,
    pub leaks: usize,
}

pub struct Salle(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn text(v: Value) -> WsMsg {
    WsMsg::text(v.to_string())
}

impl Salle {
    pub async fn start(kind: ConnKind) -> Salle {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap_or_else(|e| panic!("bind : {e}"));
        let ws_port = listener.local_addr().map(|a| a.port()).unwrap_or_else(|e| panic!("adresse : {e}"));
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap_or_else(|e| panic!("bind UDP : {e}"));
        let probe = VoiceParams {
            guild_id: Some(GUILD),
            channel_id: CHANNEL,
            user_id: 0,
            session_id: String::new(),
            endpoint: String::new(),
            token: Secret::new(VOICE_TOKEN.into()),
            kind: kind.clone(),
        };
        let inner = Arc::new(Inner {
            gw: Mutex::new(Gateway::new(probe.dave_group_id())),
            users: Mutex::default(),
            cfg: Mutex::default(),
            rng: Mutex::new(0x9E37_79B9_7F4A_7C15),
            udp,
            ws_port,
            kind,
            leaks: AtomicUsize::new(0),
            relayed: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
            ssrcs: AtomicUsize::new(0),
            transport: Cipher::new(Mode::from_name("aead_aes256_gcm_rtpsize").unwrap_or_else(|| panic!("mode")), KEY).unwrap_or_else(|| panic!("clé")),
        });
        let i = inner.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(serve(i.clone(), tcp));
            }
        });
        let i = inner.clone();
        tokio::spawn(relay(i));
        Salle(inner)
    }

    /// Paramètres de connexion de ce membre (une session vocale par membre).
    pub fn params(&self, user_id: u64) -> VoiceParams {
        VoiceParams {
            guild_id: Some(GUILD),
            channel_id: CHANNEL,
            user_id,
            session_id: format!("session-{user_id}"),
            endpoint: format!("127.0.0.1:{}", self.0.ws_port),
            token: Secret::new(VOICE_TOKEN.into()),
            kind: self.0.kind.clone(),
        }
    }

    /// Branche la session DAVE d'un membre (la salle lit son indice de feuille).
    pub fn attach(&self, user_id: u64, session: &Partagee) {
        lock(&self.0.users).entry(user_id).or_default().session = Some(session.clone());
    }

    /// Pertes (en millièmes) des paquets RTP de `from` vers `to`.
    pub fn set_loss(&self, from: u64, to: u64, per_mille: u32) {
        lock(&self.0.cfg).loss.insert((from, to), per_mille);
    }

    /// Tout paquet relayé qui contiendrait ce motif est compté comme fuite.
    pub fn watch_plain(&self, needle: &[u8]) {
        lock(&self.0.cfg).needles.push(needle.to_vec());
    }

    pub fn relais(&self) -> Relais {
        Relais { relayed: self.0.relayed.load(Ordering::Relaxed), dropped: self.0.dropped.load(Ordering::Relaxed), leaks: self.0.leaks.load(Ordering::Relaxed) }
    }

    /// Coupe brutalement la WebSocket de ce membre (il doit reprendre).
    pub fn cut(&self, user_id: u64) {
        let live = lock(&self.0.users).get(&user_id).and_then(|u| u.live.as_ref().map(|(_, tx)| tx.clone()));
        if let Some(tx) = live {
            let _ = tx.send(Frame::Cut);
        }
    }

    /// Retient (ou relâche) les exécutions de transition.
    pub fn hold_transitions(&self, hold: bool) {
        let released = {
            let mut c = lock(&self.0.cfg);
            c.hold_exec = hold;
            if hold { Vec::new() } else { std::mem::take(&mut c.held) }
        };
        self.0.route(released);
    }

    /// Exécutions retenues en ce moment.
    pub fn held(&self) -> usize {
        lock(&self.0.cfg).held.len()
    }

    /// Le prochain Commit envoyé à ce membre arrive abîmé.
    pub fn corrupt_next_commit(&self, user_id: u64) {
        lock(&self.0.cfg).corrupt_commit = Some(user_id);
    }

    /// Retour au chiffrement de transport seul (op 21), puis à DAVE (op 24).
    pub fn downgrade(&self) {
        let out = self.0.gateway(|g| g.downgrade());
        self.0.route(out);
    }

    pub fn upgrade(&self) {
        let out = self.0.gateway(|g| g.upgrade());
        self.0.route(out);
    }

    /// Époque vue par la passerelle, signalements illisibles reçus, membres à attendre.
    pub fn epoch(&self) -> u64 {
        lock(&self.0.gw).epoch()
    }

    pub fn invalid_reports(&self) -> usize {
        lock(&self.0.gw).invalid_reports
    }

    pub fn waiting_for(&self) -> usize {
        lock(&self.0.gw).waiting_for()
    }
}

impl Inner {
    /// Exécute `f` sur la passerelle après avoir relevé les indices de feuille des sessions branchées.
    fn gateway<R>(&self, f: impl FnOnce(&mut Gateway) -> R) -> R {
        let sessions: Vec<(u64, Partagee)> = lock(&self.users).iter().filter_map(|(u, x)| x.session.clone().map(|s| (*u, s))).collect();
        let leaves: Vec<(u64, u32)> = sessions.iter().filter_map(|(u, s)| s.session().leaf_index().map(|l| (*u, l))).collect();
        let mut g = lock(&self.gw);
        for (u, l) in leaves {
            g.note_leaf(u, l);
        }
        f(&mut g)
    }

    /// Envoie (et garde pour la reprise) les messages de la passerelle.
    fn route(&self, msgs: Vec<(u64, ToClient)>) {
        for (uid, m) in msgs {
            // La Session Description porte déjà la version de DAVE : l'op 4 de la passerelle est de trop.
            if matches!(&m, ToClient::Json(v) if v["op"] == 4) {
                continue;
            }
            let mut cfg = lock(&self.cfg);
            if cfg.hold_exec && matches!(&m, ToClient::Json(v) if v["op"] == 22) {
                cfg.held.push((uid, m));
                continue;
            }
            let m = match m {
                ToClient::Bin(29, mut p) if cfg.corrupt_commit == Some(uid) => {
                    cfg.corrupt_commit = None;
                    // Après l'identifiant de transition : le Commit lui-même est abîmé.
                    let n = p.len();
                    for k in [n / 2, n / 2 + 1, n - 3] {
                        p[k] ^= 0xA5;
                    }
                    ToClient::Bin(29, p)
                }
                m => m,
            };
            drop(cfg);
            let mut users = lock(&self.users);
            let Some(u) = users.get_mut(&uid) else { continue };
            u.next_seq = u.next_seq.wrapping_add(1);
            let seq = u.next_seq;
            let frame = match m {
                ToClient::Json(mut v) => {
                    v["seq"] = json!(seq);
                    text(v)
                }
                ToClient::Bin(op, p) => WsMsg::binary(encode_server(seq, op, &p)),
            };
            u.sent.push_back((seq, frame.clone()));
            if let Some((_, tx)) = &u.live {
                let _ = tx.send(to_frame(frame));
            }
        }
    }

    /// Tirage pseudo-aléatoire (xorshift) à graine fixe, en millièmes.
    fn draw(&self) -> u32 {
        let mut s = lock(&self.rng);
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        (*s % 1000) as u32
    }
}

fn to_frame(m: WsMsg) -> Frame {
    match m {
        WsMsg::Binary(b) => Frame::Bin(b.to_vec()),
        WsMsg::Text(t) => Frame::Text(t.as_str().to_string()),
        _ => Frame::Cut,
    }
}

fn from_frame(f: Frame) -> Option<WsMsg> {
    match f {
        Frame::Text(t) => Some(WsMsg::text(t)),
        Frame::Bin(b) => Some(WsMsg::binary(b)),
        Frame::Cut => None,
    }
}

/// Découverte d'adresse et relais UDP : tout paquet d'un client part tel quel vers les autres.
async fn relay(inner: Arc<Inner>) {
    let mut buf = vec![0u8; 4096];
    loop {
        let Ok((n, from)) = inner.udp.recv_from(&mut buf).await else { return };
        let pkt = &buf[..n];
        if let Some(ssrc) = rtp::discovery_request_ssrc(pkt) {
            {
                let mut users = lock(&inner.users);
                if let Some(u) = users.values_mut().find(|u| u.ssrc == ssrc) {
                    u.udp = Some(from);
                }
            }
            let _ = inner.udp.send_to(&rtp::discovery_reply(ssrc, "203.0.113.9", from.port()), from).await;
            continue;
        }
        let (sender, targets): (Option<u64>, Vec<(u64, SocketAddr)>) = {
            let users = lock(&inner.users);
            let sender = users.iter().find(|(_, u)| u.present && u.udp == Some(from)).map(|(id, _)| *id);
            let targets = users.iter().filter(|(id, u)| u.present && Some(**id) != sender).filter_map(|(id, u)| u.udp.map(|a| (*id, a))).collect();
            (sender, targets)
        };
        let Some(sender) = sender else { continue };
        // Ce que voit le serveur : le transport est à lui (il le défait), la
        // charge de bout en bout reste scellée. Un motif lisible ici est une fuite.
        let seen = rtp::parse_any(pkt).and_then(|p| p.open(&inner.transport));
        let (loss, leaked) = {
            let cfg = lock(&inner.cfg);
            let leaked = seen.as_ref().is_some_and(|s| cfg.needles.iter().any(|needle| s.windows(needle.len()).any(|w| w == needle.as_slice())));
            (cfg.loss.clone(), leaked)
        };
        if leaked {
            inner.leaks.fetch_add(1, Ordering::Relaxed);
        }
        let rtcp = rtp::is_rtcp(pkt);
        for (to, addr) in targets {
            let per_mille = if rtcp { 0 } else { loss.get(&(sender, to)).copied().unwrap_or(0) };
            if per_mille > 0 && inner.draw() < per_mille {
                inner.dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            inner.relayed.fetch_add(1, Ordering::Relaxed);
            let _ = inner.udp.send_to(pkt, addr).await;
        }
    }
}

/// Une connexion WebSocket d'un client : Identify ou Resume, puis les ops.
async fn serve(inner: Arc<Inner>, tcp: TcpStream) {
    let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else { return };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();
    let _ = sink.send(text(json!({"op": 8, "d": {"heartbeat_interval": 2000.0}}))).await;
    let mut me: Option<(u64, u64)> = None; // (membre, numéro de cette connexion)
    let mut max_dave = 0u64;
    loop {
        tokio::select! {
            f = rx.recv() => {
                let Some(m) = f.and_then(from_frame) else { break };
                if sink.send(m).await.is_err() {
                    break;
                }
            }
            m = stream.next() => {
                let (op, v, bin) = match m {
                    Some(Ok(WsMsg::Text(t))) => {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap_or_default();
                        (v["op"].as_u64().unwrap_or(u64::MAX), v, None)
                    }
                    Some(Ok(WsMsg::Binary(b))) => (u64::from(b.first().copied().unwrap_or(0)), Value::Null, Some(b.to_vec())),
                    Some(Ok(WsMsg::Close(_))) => {
                        // Départ voulu : le membre quitte la salle.
                        if let Some((uid, _)) = me {
                            leave(&inner, uid);
                        }
                        return;
                    }
                    Some(Ok(_)) => continue,
                    _ => break,
                };
                if let Some(b) = bin {
                    if let Some((uid, _)) = me {
                        let out = inner.gateway(|g| g.handle_client(uid, &Outgoing::Binary(b[0], b[1..].to_vec())));
                        inner.route(out);
                    }
                    continue;
                }
                let d = &v["d"];
                match op {
                    0 => {
                        let Some(uid) = d["user_id"].as_str().and_then(|s| s.parse::<u64>().ok()) else { break };
                        max_dave = d["max_dave_protocol_version"].as_u64().unwrap_or(0);
                        let (generation, ssrc) = {
                            let mut users = lock(&inner.users);
                            let n = inner.ssrcs.fetch_add(1, Ordering::Relaxed) as u32;
                            let u = users.entry(uid).or_default();
                            if u.ssrc == 0 {
                                u.ssrc = 1000 + 10 * n;
                            }
                            u.generation += 1;
                            u.session_id = d["session_id"].as_str().unwrap_or_default().to_string();
                            u.live = Some((u.generation, tx.clone()));
                            u.present = true;
                            (u.generation, u.ssrc)
                        };
                        me = Some((uid, generation));
                        let ready = json!({"op": 2, "d": {"ssrc": ssrc, "ip": "127.0.0.1", "port": inner.udp.local_addr().map(|a| a.port()).unwrap_or(0), "modes": ["aead_aes256_gcm_rtpsize"], "heartbeat_interval": 1}});
                        let _ = sink.send(text(ready)).await;
                    }
                    1 => {
                        let Some((uid, _)) = me else { continue };
                        let mode = d["data"]["mode"].as_str().and_then(Mode::from_name).map_or("aead_aes256_gcm_rtpsize", |m| m.name());
                        let version = u64::from(max_dave > 0);
                        let session = json!({"op": 4, "d": {"mode": mode, "secret_key": KEY.to_vec(), "dave_protocol_version": version}});
                        let _ = sink.send(text(session)).await;
                        let out = inner.gateway(|g| g.connect(uid));
                        inner.route(out);
                        // Comme le vrai serveur, il dit au nouvel arrivant qui parle et qui filme déjà.
                        let known: Vec<(u64, ToClient)> = lock(&inner.users)
                            .iter()
                            .filter(|(id, u)| u.present && **id != uid)
                            .flat_map(|(_, u)| [(5, u.last5.clone()), (12, u.last12.clone())])
                            .filter_map(|(op, d)| d.map(|d| (uid, ToClient::Json(json!({"op": op, "d": d})))))
                            .collect();
                        inner.route(known);
                    }
                    3 => {
                        let _ = sink.send(text(json!({"op": 6, "d": {"t": d["t"].clone()}}))).await;
                    }
                    7 => {
                        // Reprise : on rejoue ce que le client n'a pas accusé.
                        let session = d["session_id"].as_str().unwrap_or_default();
                        let ack = d["seq_ack"].as_i64().unwrap_or(-1);
                        let replay = {
                            let mut users = lock(&inner.users);
                            let found = users.iter_mut().find(|(_, u)| u.session_id == session);
                            match found {
                                Some((uid, u)) => {
                                    u.generation += 1;
                                    u.live = Some((u.generation, tx.clone()));
                                    me = Some((*uid, u.generation));
                                    Some(u.sent.iter().filter(|(s, _)| i64::from(*s) > ack).map(|(_, m)| m.clone()).collect::<Vec<_>>())
                                }
                                None => None,
                            }
                        };
                        match replay {
                            Some(frames) => {
                                let _ = sink.send(text(json!({"op": 9, "d": null}))).await;
                                for f in frames {
                                    let _ = sink.send(f).await;
                                }
                            }
                            None => {
                                let _ = sink.send(text(json!({"op": 9, "d": null}))).await;
                            }
                        }
                    }
                    5 | 12 => {
                        let Some((uid, _)) = me else { continue };
                        let mut data = d.clone();
                        data["user_id"] = json!(uid.to_string());
                        if op == 5 {
                            data["ssrc"] = json!(lock(&inner.users).get(&uid).map_or(0, |u| u.ssrc));
                        }
                        let others: Vec<u64> = {
                            let mut users = lock(&inner.users);
                            if let Some(u) = users.get_mut(&uid) {
                                if op == 5 { u.last5 = Some(data.clone()) } else { u.last12 = Some(data.clone()) }
                            }
                            users.iter().filter(|(id, u)| u.present && **id != uid).map(|(id, _)| *id).collect()
                        };
                        inner.route(others.into_iter().map(|o| (o, ToClient::Json(json!({"op": op, "d": data.clone()})))).collect());
                    }
                    23 | 31 => {
                        let Some((uid, _)) = me else { continue };
                        let out = inner.gateway(|g| g.handle_client(uid, &Outgoing::Json(v.clone())));
                        inner.route(out);
                    }
                    _ => {}
                }
            }
        }
    }
    // Coupure sans fermeture : le membre reste dans la salle, il reprendra.
    if let Some((uid, generation)) = me {
        let mut users = lock(&inner.users);
        if let Some(u) = users.get_mut(&uid)
            && u.live.as_ref().is_some_and(|(g, _)| *g == generation)
        {
            u.live = None;
        }
    }
}

/// Départ d'un membre : retrait du groupe et annonce aux autres.
fn leave(inner: &Inner, uid: u64) {
    let leaf = lock(&inner.users).get(&uid).and_then(|u| u.session.as_ref().and_then(|s| s.session().leaf_index()));
    {
        let mut users = lock(&inner.users);
        if let Some(u) = users.get_mut(&uid) {
            u.present = false;
            u.live = None;
        }
    }
    let out = inner.gateway(|g| g.disconnect(uid, leaf.unwrap_or(0)));
    inner.route(out);
}
