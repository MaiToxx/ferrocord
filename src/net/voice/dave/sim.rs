//! Passerelle vocale simulée pour DAVE : l'expéditeur externe (qui signe les
//! propositions), l'ordre des Commit, les transitions et le format du fil.
//! Elle sert aux essais internes (`dave/tests.rs`) et, par la fonctionnalité
//! `essais-dave`, aux essais de bout en bout de `tests/` (vraies sessions
//! DAVE dans de vraies connexions vocales). Rien de cela n'entre dans
//! l'exécutable livré : le module n'existe ni sans `test` ni sans la
//! fonctionnalité.
//!
//! Elle suit `protocol.md` tel que Ferrocord le comprend : elle prouve la
//! cohérence de Ferrocord avec lui-même, non l'accord avec Discord.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use super::codec::{self, Reader, build};
use super::crypto::SigKey;
use super::mls::msg::{CT_PROPOSAL, ExternalSender, KeyPackage, Proposal, SENDER_EXTERNAL, VERSION, WF_PUBLIC};
use super::{DaveSession, mls};
use crate::net::voice::e2ee::{EndToEnd, FrameCrypto, Outgoing};

/// Passerelle simulée : l'expéditeur externe qui signe les propositions.
pub struct ExtSim {
    key: SigKey,
    pub sender: ExternalSender,
}

impl Default for ExtSim {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtSim {
    pub fn new() -> Self {
        let key = SigKey::generate().unwrap();
        let sender = ExternalSender { sig: key.public().to_vec(), identity: b"voice-gateway".to_vec() };
        ExtSim { key, sender }
    }

    pub fn encoded_sender(&self) -> Vec<u8> {
        build(|w| self.sender.write(w))
    }

    /// MLSMessage d'une proposition externe.
    pub fn propose(&self, gid: &[u8], epoch: u64, p: &Proposal) -> Vec<u8> {
        let content = build(|w| {
            w.vec(gid).u64(epoch).u8(SENDER_EXTERNAL).u32(0).vec(&[]).u8(CT_PROPOSAL);
            p.write(w);
        });
        let tbs = build(|w| {
            w.u16(VERSION).u16(WF_PUBLIC).raw(&content);
        });
        let sig = self.key.sign_with_label("FramedContentTBS", &tbs).unwrap();
        build(|w| {
            w.u16(VERSION).u16(WF_PUBLIC).raw(&content).vec(&sig);
        })
    }
}

/// Message de la passerelle vers un client.
#[derive(Clone, Debug)]
pub enum ToClient {
    Json(Value),
    Bin(u8, Vec<u8>),
}

/// Proposition en vol : (ajouté, retiré).
type Pending = (Option<u64>, Option<u64>);

/// Passerelle vocale réduite à ce que DAVE lui demande (protocol.md).
pub struct Gateway {
    pub(crate) ext: ExtSim,
    pub(crate) gid: [u8; 8],
    connected: Vec<u64>,
    established: bool,
    epoch: u64,
    members: Vec<u64>,
    /// Paquets de clés reçus, en attente d'ajout.
    kps: HashMap<u64, Vec<u8>>,
    /// Propositions d'ajout en vol avant l'établissement : (auteur, message).
    initial: Vec<(u64, Vec<u8>)>,
    /// Propositions envoyées à chaque client pendant l'époque : (ajouté ?, message).
    queued: HashMap<u64, Vec<Pending>>,
    commit_taken: bool,
    tid: u16,
    waiting: HashSet<u64>,
    ready: HashSet<u64>,
    pub invalid_reports: usize,
    /// Indice de feuille de chaque membre, tel que la session le dit.
    leaves: HashMap<u64, u32>,
    /// Membres signalés illisibles (op 31) : retrait proposé, ajout à venir
    /// avec leur nouveau paquet de clés.
    reinstating: Vec<(u64, Vec<u8>)>,
    /// Dernier Commit reçu pendant une transition en cours, sur des
    /// propositions arrivées depuis : il passe à l'exécution de la transition.
    deferred: Option<(u64, Vec<u8>)>,
    /// La transition en cours est un retour au chiffrement de transport seul :
    /// l'exécution est dite à tous les connectés.
    downgrading: bool,
}

impl Gateway {
    pub fn new(channel: u64) -> Self {
        Gateway {
            ext: ExtSim::new(),
            gid: channel.to_be_bytes(),
            connected: Vec::new(),
            established: false,
            epoch: 0,
            members: Vec::new(),
            kps: HashMap::new(),
            initial: Vec::new(),
            queued: HashMap::new(),
            commit_taken: false,
            tid: 0,
            waiting: HashSet::new(),
            ready: HashSet::new(),
            invalid_reports: 0,
            leaves: HashMap::new(),
            reinstating: Vec::new(),
            deferred: None,
            downgrading: false,
        }
    }

    /// Époque du groupe vue par la passerelle.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Une transition attend encore l'accord de ces membres.
    pub fn waiting_for(&self) -> usize {
        self.waiting.difference(&self.ready).count()
    }

    /// Retient l'indice de feuille d'un membre (nécessaire pour le retirer).
    pub fn note_leaf(&mut self, uid: u64, leaf: u32) {
        self.leaves.insert(uid, leaf);
    }

    pub fn connect(&mut self, uid: u64) -> Vec<(u64, ToClient)> {
        self.connected.push(uid);
        let ids: Vec<String> = self.connected.iter().map(u64::to_string).collect();
        let mut out: Vec<(u64, ToClient)> =
            self.connected.iter().map(|&c| (c, ToClient::Json(json!({ "op": 11, "d": { "user_ids": ids } })))).collect();
        out.push((uid, ToClient::Json(json!({ "op": 4, "d": { "dave_protocol_version": 1, "mode": "aead_aes256_gcm_rtpsize" } }))));
        out.push((uid, ToClient::Bin(25, self.ext.encoded_sender())));
        out
    }

    /// Déconnexion : retrait proposé avec l'indice de feuille du partant.
    pub fn disconnect(&mut self, uid: u64, leaf: u32) -> Vec<(u64, ToClient)> {
        self.connected.retain(|&c| c != uid);
        self.members.retain(|&c| c != uid);
        let had = self.waiting.remove(&uid);
        let mut out: Vec<(u64, ToClient)> =
            self.connected.iter().map(|&c| (c, ToClient::Json(json!({ "op": 13, "d": { "user_id": uid.to_string() } })))).collect();
        let msg = self.ext.propose(&self.gid, self.epoch, &Proposal::Remove(leaf));
        for &m in &self.members {
            self.queued.entry(m).or_default().push((None, Some(uid)));
            out.push((m, proposals(std::slice::from_ref(&msg))));
        }
        if had {
            out.extend(self.execute_if_ready(self.tid));
        }
        out
    }

    /// Retour au chiffrement de transport seul (op 21, version 0) : annoncé à
    /// tous, exécuté quand tous ont répondu prêts.
    pub fn downgrade(&mut self) -> Vec<(u64, ToClient)> {
        self.tid += 1;
        self.downgrading = true;
        self.commit_taken = true;
        self.waiting = self.connected.iter().copied().collect();
        self.ready.clear();
        self.connected.iter().map(|&c| (c, ToClient::Json(json!({ "op": 21, "d": { "transition_id": self.tid, "protocol_version": 0 } })))).collect()
    }

    /// Retour à DAVE (op 24, nouvelle époque 1) : tout le monde repart d'un
    /// groupe vide et renvoie un paquet de clés.
    pub fn upgrade(&mut self) -> Vec<(u64, ToClient)> {
        self.established = false;
        self.epoch = 0;
        self.members.clear();
        self.kps.clear();
        self.initial.clear();
        self.queued.clear();
        self.commit_taken = false;
        self.waiting.clear();
        self.ready.clear();
        self.deferred = None;
        self.reinstating.clear();
        self.downgrading = false;
        self.connected.iter().map(|&c| (c, ToClient::Json(json!({ "op": 24, "d": { "protocol_version": 1, "epoch": 1 } })))).collect()
    }

    /// Exécute la transition si tous les membres attendus ont répondu prêts.
    fn execute_if_ready(&mut self, tid: u16) -> Vec<(u64, ToClient)> {
        if !self.waiting.is_subset(&self.ready) {
            return Vec::new();
        }
        self.waiting.clear();
        self.commit_taken = false;
        let to = if std::mem::take(&mut self.downgrading) { self.connected.clone() } else { self.members.clone() };
        let mut out: Vec<(u64, ToClient)> = to.into_iter().map(|m| (m, ToClient::Json(json!({ "op": 22, "d": { "transition_id": tid } })))).collect();
        if let Some((uid, payload)) = self.deferred.take() {
            out.extend(self.handle_client(uid, &Outgoing::Binary(28, payload)));
        }
        out
    }

    /// Op venu d'un client, déjà découpé comme sur le fil.
    pub fn handle_client(&mut self, uid: u64, msg: &Outgoing) -> Vec<(u64, ToClient)> {
        let mut out = Vec::new();
        match msg {
            Outgoing::Binary(26, kp) => {
                self.kps.insert(uid, kp.clone());
                let kp_parsed = KeyPackage::read(&mut Reader::new(kp)).expect("paquet de clés valide");
                let msg = self.ext.propose(&self.gid, self.epoch, &Proposal::Add(Box::new(kp_parsed)));
                if let Some(i) = self.reinstating.iter().position(|(u, _)| *u == uid) {
                    // Membre illisible : retrait et nouvel ajout dans le même Commit.
                    let (_, remove) = self.reinstating.remove(i);
                    for &m in &self.members {
                        let q = self.queued.entry(m).or_default();
                        q.push((None, Some(uid)));
                        q.push((Some(uid), None));
                        out.push((m, proposals(&[remove.clone(), msg.clone()])));
                    }
                } else if self.established {
                    for &m in &self.members {
                        self.queued.entry(m).or_default().push((Some(uid), None));
                        out.push((m, proposals(std::slice::from_ref(&msg))));
                    }
                } else {
                    for (author, m) in &self.initial {
                        self.queued.entry(uid).or_default().push((Some(*author), None));
                        out.push((uid, proposals(std::slice::from_ref(m))));
                    }
                    for (author, _) in self.initial.clone() {
                        self.queued.entry(author).or_default().push((Some(uid), None));
                        out.push((author, proposals(std::slice::from_ref(&msg))));
                    }
                    self.initial.push((uid, msg));
                }
            }
            Outgoing::Binary(28, payload) => {
                if self.commit_taken {
                    // Des propositions sont arrivées depuis le Commit retenu : celui-ci
                    // les couvre, il passera quand la transition en cours sera exécutée.
                    if self.queued.get(&uid).is_some_and(|q| !q.is_empty()) {
                        self.deferred = Some((uid, payload.clone()));
                    }
                    return out;
                }
                self.commit_taken = true;
                let n = mls::commit_len(payload).expect("Commit lisible");
                let (commit, welcome) = payload.split_at(n);
                self.tid += 1;
                let mut tid_commit = self.tid.to_be_bytes().to_vec();
                tid_commit.extend_from_slice(commit);
                let queue = self.queued.remove(&uid).unwrap_or_default();
                let added: Vec<u64> = queue.iter().filter_map(|(a, _)| *a).collect();
                let removed: Vec<u64> = queue.iter().filter_map(|(_, r)| *r).collect();
                let mut recipients = self.members.clone();
                if !recipients.contains(&uid) {
                    recipients.push(uid);
                }
                for &m in &recipients {
                    out.push((m, ToClient::Bin(29, tid_commit.clone())));
                }
                for &a in &added {
                    let mut w = self.tid.to_be_bytes().to_vec();
                    w.extend_from_slice(welcome);
                    out.push((a, ToClient::Bin(30, w)));
                    self.kps.remove(&a);
                }
                let mut members: Vec<u64> = recipients.into_iter().filter(|m| !removed.contains(m)).collect();
                members.extend(added);
                self.members = members;
                self.established = true;
                self.epoch += 1;
                self.queued.clear();
                self.initial.clear();
                self.waiting = self.members.iter().copied().collect();
                self.ready.clear();
            }
            Outgoing::Json(v) => match v["op"].as_u64() {
                Some(23) => {
                    self.ready.insert(uid);
                    if !self.waiting.is_empty() {
                        let tid = v["d"]["transition_id"].as_u64().and_then(|t| u16::try_from(t).ok()).unwrap_or(self.tid);
                        out.extend(self.execute_if_ready(tid));
                    }
                }
                Some(31) => {
                    self.invalid_reports += 1;
                    // Commit ou Welcome illisible : on retire le membre du groupe et on
                    // l'attend de nouveau avec son nouveau paquet de clés.
                    if self.established
                        && self.members.contains(&uid)
                        && let Some(&leaf) = self.leaves.get(&uid)
                    {
                        self.members.retain(|&m| m != uid);
                        let had = self.waiting.remove(&uid);
                        let remove = self.ext.propose(&self.gid, self.epoch, &Proposal::Remove(leaf));
                        self.reinstating.push((uid, remove));
                        if had {
                            out.extend(self.execute_if_ready(self.tid));
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        out
    }
}

pub fn proposals(msgs: &[Vec<u8>]) -> ToClient {
    let mut p = vec![0u8];
    let body: Vec<u8> = msgs.concat();
    p.extend(codec::build(|w| {
        w.vec(&body);
    }));
    ToClient::Bin(27, p)
}

/// Trame binaire serveur -> client : numéro de séquence, opcode, charge.
pub fn encode_server(seq: u16, op: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = seq.to_be_bytes().to_vec();
    v.push(op);
    v.extend_from_slice(payload);
    v
}

pub fn decode_server(frame: &[u8]) -> Option<(u16, u8, &[u8])> {
    let (head, payload) = frame.split_at_checked(3)?;
    Some((u16::from_be_bytes([head[0], head[1]]), head[2], payload))
}

/// Client -> serveur : opcode puis charge, sans séquence.
pub fn encode_client(op: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![op];
    v.extend_from_slice(payload);
    v
}

/// Image H.264 synthétique : SPS, PPS, IDR puis une tranche, corps sans code de début émulé.
pub fn h264_frame(seed: u8, idr_len: usize) -> Vec<u8> {
    let body = |len: usize, s: u8| (0..len).map(move |i| (i as u8).wrapping_mul(29).wrapping_add(s) | 1);
    let mut f = vec![0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f];
    f.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    // En-tête de tranche : first_mb 0, slice_type 7, pps 0 (1 0001000 1).
    f.extend_from_slice(&[0, 0, 1, 0x65, 0b1000_1000, 0b1000_0000 | 1]);
    f.extend(body(idr_len, seed));
    f.extend_from_slice(&[0, 0, 0, 1, 0x41, 0b1000_1000, 0b1000_0001]);
    f.extend(body(700, seed ^ 0x55));
    f
}

/// Session DAVE partagée : la connexion s'en sert comme chiffreur, l'essai
/// garde l'autre bout pour l'interroger (époque, état, feuille).
#[derive(Clone)]
pub struct Partagee(pub Arc<Mutex<DaveSession>>);

impl Partagee {
    pub fn new(user_id: u64, group_id: u64) -> Self {
        Partagee(Arc::new(Mutex::new(DaveSession::new(user_id, group_id).expect("session DAVE"))))
    }

    pub fn session(&self) -> MutexGuard<'_, DaveSession> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Transitions annoncées que la session n'a pas encore exécutées (l'op 22
    /// manque) : tant qu'il en reste, la clé d'envoi de la nouvelle époque
    /// n'est pas en service.
    pub fn transitions_en_attente(&self) -> usize {
        let s = self.session();
        s.send_bases.len() + s.transitions.len()
    }
}

impl FrameCrypto for Partagee {
    fn max_protocol_version(&self) -> u16 {
        self.session().max_protocol_version()
    }
    fn on_op(&mut self, op: u8, json: Option<&Value>, binary: Option<&[u8]>, out: &mut Vec<Outgoing>) {
        self.session().on_op(op, json, binary, out);
    }
    fn on_users(&mut self, connected: &[u64]) {
        self.session().on_users(connected);
    }
    fn encrypt(&mut self, opus: &[u8]) -> Option<Vec<u8>> {
        self.session().encrypt(opus)
    }
    fn decrypt(&mut self, user_id: u64, frame: &[u8]) -> Option<Vec<u8>> {
        self.session().decrypt(user_id, frame)
    }
    fn encrypt_video(&mut self, codec: crate::video::Codec, frame: &[u8]) -> Option<Vec<u8>> {
        self.session().encrypt_video(codec, frame)
    }
    fn decrypt_video(&mut self, user_id: u64, codec: crate::video::Codec, frame: &[u8]) -> Option<Vec<u8>> {
        self.session().decrypt_video(user_id, codec, frame)
    }
    fn media_keys_ready(&self, user_id: u64) -> bool {
        self.session().media_keys_ready(user_id)
    }
    fn verification_code(&self, user_id: u64) -> Option<String> {
        self.session().verification_code(user_id)
    }
    fn end_to_end(&self) -> EndToEnd {
        self.session().end_to_end()
    }
}
