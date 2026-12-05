//! Index de la recherche locale (plugin, lot E1) : les messages que le
//! client a déjà reçus, cherchés sur place, sans rien demander à Discord.
//!
//! Borné : au plus [`MAX_ENTRIES`] messages et [`MAX_BYTES`] octets en
//! mémoire (les plus anciens partent d'abord), au plus [`MAX_FILE`] octets
//! par enregistrement (le journal entier peut monter plus haut, jusqu'à son
//! compactage, voir `offline::vault`). Chercher, c'est parcourir ces entrées : quelques
//! millisecondes au plus, pendant la frappe. Ni egui ni réseau ici.
//!
//! Sur le disque, l'index est un journal en ajout seul : chaque
//! enregistrement n'écrit que la différence ([`Delta`] : messages ajoutés ou
//! modifiés, identifiants retirés), rejouée à la lecture ; le fichier entier
//! n'est réécrit que rarement (compactage, par le fil des fichiers). Les
//! messages sont partagés (`Arc`) : la différence ne copie aucun texte sur
//! le fil d'interface.

use super::model::Message;
use super::offline::SMsg;
use super::search::{fold, Has, Query, Scope, Sort};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const VERSION: u32 = 1;
/// Messages gardés au plus.
pub const MAX_ENTRIES: usize = 20_000;
/// Octets gardés au plus en mémoire (textes, noms, adresses des fichiers).
pub const MAX_BYTES: usize = 4 << 20;
/// Taille d'un enregistrement entier au plus, avant chiffrement (le journal, lui, monte jusqu'à son compactage).
pub const MAX_FILE: usize = 6 << 20;
/// Coût fixe compté par message (identifiants, structures).
const BASE_COST: usize = 96;
/// Identifiants suivis au plus avant d'être ramenés aux messages présents :
/// quand rien n'est enregistré (compte inconnu, relecture jamais arrivée),
/// le suivi ne grandit pas sans fin.
const MAX_TOUCHED: usize = 2 * MAX_ENTRIES;

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    chan: u64,
    /// Partagé avec les différences à enregistrer : jamais copié.
    msg: Arc<SMsg>,
    /// Texte et noms des fichiers, en minuscules sans accents.
    folded: String,
}

impl Entry {
    fn new(chan: u64, msg: Arc<SMsg>) -> Entry {
        let mut folded = fold(&msg.content);
        for f in &msg.files {
            folded.push('\n');
            folded.push_str(&fold(&f.name));
        }
        Entry { chan, msg, folded }
    }

    fn cost(&self) -> usize {
        let files: usize = self.msg.files.iter().map(|f| f.name.len() + f.url.len() + f.proxy_url.len() + 48).sum();
        BASE_COST + self.msg.content.len() + self.folded.len() + self.msg.author.len() + files + self.msg.mentions.iter().map(|(_, n)| n.len() + 8).sum::<usize>()
    }

    fn has(&self, h: Has) -> bool {
        let kind = |prefix: &str, exts: &[&str]| {
            self.msg.files.iter().any(|f| {
                f.content_type.as_deref().is_some_and(|c| c.starts_with(prefix)) || f.name.rsplit_once('.').is_some_and(|(_, e)| exts.contains(&e.to_ascii_lowercase().as_str()))
            })
        };
        match h {
            Has::Link => self.msg.content.contains("https://") || self.msg.content.contains("http://"),
            Has::File => !self.msg.files.is_empty(),
            Has::Image => kind("image/", &["png", "jpg", "jpeg", "gif", "webp", "avif"]),
            Has::Video => kind("video/", &["mp4", "webm", "mov", "mkv"]),
            Has::Sound => kind("audio/", &["mp3", "ogg", "wav", "flac", "m4a", "opus"]),
            Has::Embed | Has::Sticker | Has::Poll => false,
        }
    }
}

#[derive(Serialize)]
struct EntryOut<'a> {
    chan: u64,
    msg: &'a SMsg,
}

#[derive(Serialize)]
struct RecordOut<'a> {
    version: u32,
    user: u64,
    entries: &'a [EntryOut<'a>],
    del: &'a [u64],
}

#[derive(Deserialize)]
struct EntryIn {
    chan: u64,
    msg: SMsg,
}

/// Même forme que l'ancien fichier entier (sans `del`) : il se relit tel quel.
#[derive(Deserialize)]
struct RecordIn {
    version: u32,
    user: u64,
    entries: Vec<EntryIn>,
    #[serde(default)]
    del: Vec<u64>,
}

/// Ce qui a changé dans l'index depuis le dernier enregistrement : messages
/// ajoutés ou modifiés (partagés, pas copiés) et identifiants retirés.
#[derive(Clone, Debug, Default)]
pub struct Delta {
    pub put: Vec<(u64, Arc<SMsg>)>,
    pub del: Vec<u64>,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.put.is_empty() && self.del.is_empty()
    }

    /// Cette différence, puis `later` : rejouer le résultat donne le même
    /// index que rejouer les deux l'une après l'autre.
    pub fn then(mut self, later: Delta) -> Delta {
        let replaced: std::collections::HashSet<u64> = later.put.iter().map(|(_, m)| m.id).chain(later.del.iter().copied()).collect();
        self.put.retain(|(_, m)| !replaced.contains(&m.id));
        self.put.extend(later.put);
        self.del.extend(later.del);
        self
    }

    /// Texte d'un enregistrement du journal, pour le compte `user`.
    pub fn encode(&self, user: u64) -> Vec<u8> {
        let entries: Vec<EntryOut> = self.put.iter().map(|(chan, msg)| EntryOut { chan: *chan, msg }).collect();
        serde_json::to_vec(&RecordOut { version: VERSION, user, entries: &entries, del: &self.del }).unwrap_or_default()
    }

    /// Relit un enregistrement ; abîmé, d'une autre version ou d'un autre compte : `None`.
    pub fn decode(bytes: &[u8], user: u64) -> Option<Delta> {
        let r: RecordIn = serde_json::from_slice(bytes).ok()?;
        if r.version != VERSION || r.user != user {
            return None;
        }
        Some(Delta { put: r.entries.into_iter().map(|e| (e.chan, Arc::new(e.msg))).collect(), del: r.del })
    }
}

/// La requête demande ce que l'index ne sait pas (épinglé, type d'auteur,
/// intégration, autocollant, sondage) : la recherche locale la refuse
/// plutôt que de répondre à côté.
pub fn unsupported(q: &Query) -> bool {
    q.pinned.is_some() || !q.author_types.is_empty() || q.has.iter().any(|h| matches!(h, Has::Embed | Has::Sticker | Has::Poll))
}

/// Mots d'une requête, repliés comme l'index.
pub fn fold_terms(terms: &[String]) -> Vec<String> {
    terms.iter().map(|t| fold(t)).collect()
}

#[derive(Clone, Debug, Default)]
pub struct LocalIndex {
    entries: BTreeMap<u64, Entry>,
    bytes: usize,
    /// Changé depuis le dernier enregistrement.
    pub dirty: bool,
    /// Identifiants ajoutés, modifiés ou retirés depuis le dernier
    /// enregistrement ([`Self::take_delta`]).
    touched: BTreeSet<u64>,
}

impl LocalIndex {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn clear(&mut self) {
        self.dirty |= !self.entries.is_empty();
        self.entries.clear();
        self.touched.clear();
        self.bytes = 0;
    }

    /// `track` : l'entrée est à enregistrer (pas celle qui vient du disque).
    /// Les plus anciens partis pour tenir les bornes sont toujours suivis.
    fn put(&mut self, e: Entry, track: bool) {
        let id = e.msg.id;
        self.bytes += e.cost();
        if let Some(old) = self.entries.insert(id, e) {
            self.bytes -= old.cost();
        }
        if track {
            self.touch(id);
        }
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let Some((id, old)) = self.entries.pop_first() else { break };
            self.bytes -= old.cost();
            self.touch(id);
        }
    }

    /// Suit `id` pour le prochain enregistrement. Au-delà de [`MAX_TOUCHED`]
    /// (rien n'est enregistré depuis longtemps), les retraits suivis sont
    /// abandonnés : seuls les messages présents restent à enregistrer.
    fn touch(&mut self, id: u64) {
        self.touched.insert(id);
        if self.touched.len() > MAX_TOUCHED {
            let entries = &self.entries;
            self.touched.retain(|i| entries.contains_key(i));
        }
    }

    /// Tout est à enregistrer (le fichier n'existe pas encore).
    pub fn mark_all(&mut self) {
        self.touched = self.entries.keys().copied().collect();
        self.dirty = !self.entries.is_empty();
    }

    /// Rien n'est enregistré : les changements suivis ne servent à rien.
    pub fn discard_changes(&mut self) {
        if !self.touched.is_empty() {
            self.touched.clear();
        }
    }

    /// Ce qui a changé depuis le dernier appel : seulement les messages
    /// touchés, partagés par `Arc` (aucun texte copié).
    pub fn take_delta(&mut self) -> Delta {
        self.dirty = false;
        let touched = std::mem::take(&mut self.touched);
        let mut delta = Delta::default();
        for id in touched {
            match self.entries.get(&id) {
                Some(e) => delta.put.push((e.chan, e.msg.clone())),
                None => delta.del.push(id),
            }
        }
        delta
    }

    /// Rejoue un enregistrement du journal (rien n'est suivi : c'est déjà sur le disque).
    pub fn apply(&mut self, delta: Delta) {
        for id in delta.del {
            if let Some(old) = self.entries.remove(&id) {
                self.bytes -= old.cost();
            }
        }
        for (chan, msg) in delta.put {
            self.put(Entry::new(chan, msg), false);
        }
    }

    /// Range `m` (ou sa nouvelle version) ; faux s'il y était déjà tel quel
    /// ou s'il n'a rien à chercher (message système, supprimé, vide).
    pub fn upsert(&mut self, m: &Message, raw: Option<&String>) -> bool {
        if m.system.is_some() || m.meta.is_gone() || (m.content.is_empty() && m.attachments.is_empty()) {
            return false;
        }
        let content = raw.unwrap_or(&m.content);
        if self.entries.get(&m.id).is_some_and(|e| e.msg.content == *content && e.msg.edited == m.edited && e.msg.files.len() == m.attachments.len()) {
            return false;
        }
        // Plus ancien que tout ce que l'index plein garde : il serait évincé
        // aussitôt. Rien n'est construit ni suivi (borne basse du coût).
        if let Some((oldest, _)) = self.entries.first_key_value()
            && m.id < *oldest
            && (self.entries.len() >= MAX_ENTRIES || self.bytes + BASE_COST + content.len() > MAX_BYTES)
        {
            return false;
        }
        self.put(Entry::new(m.channel_id, Arc::new(SMsg::of(m, raw))), true);
        self.dirty = true;
        true
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(old) = self.entries.remove(&id) {
            self.bytes -= old.cost();
            self.dirty = true;
            self.touch(id);
        }
    }

    /// Le message `id`, affichable.
    pub fn message(&self, id: u64) -> Option<Message> {
        self.entries.get(&id).map(|e| e.msg.message(e.chan))
    }

    /// Identifiants des messages qui répondent à la requête, dans l'ordre
    /// demandé (« pertinence » : les plus récents d'abord). Tous les mots
    /// doivent y être, n'importe où dans le texte, casse et accents ignorés.
    pub fn search(&self, scope: Scope, q: &Query, terms: &[String]) -> Vec<u64> {
        if unsupported(q) {
            return Vec::new();
        }
        let keep = |e: &Entry| {
            let here = match scope {
                Scope::Guild(g) => e.msg.guild == Some(g),
                Scope::Channel(c) => e.chan == c,
            };
            here && (q.channels.is_empty() || q.channels.contains(&e.chan))
                && (q.authors.is_empty() || q.authors.contains(&e.msg.author_id))
                && q.mentions.iter().all(|u| e.msg.mentions.iter().any(|(id, _)| id == u))
                && q.has.iter().all(|h| e.has(*h))
                && terms.iter().all(|t| e.folded.contains(t.as_str()))
        };
        let low = q.min_id.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        let high = q.max_id.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        if matches!((q.min_id, q.max_id), (Some(a), Some(b)) if a >= b) {
            return Vec::new();
        }
        let found = self.entries.range((low, high)).filter(|(_, e)| keep(e)).map(|(id, _)| *id);
        if q.sort == Sort::Oldest { found.collect() } else { found.rev().collect() }
    }

    /// Ajoute ce qui a été relu du disque ; ce que la session a déjà rangé
    /// (plus frais) n'est pas remplacé.
    pub fn merge(&mut self, other: LocalIndex) {
        for (id, e) in other.entries {
            if !self.entries.contains_key(&id) {
                self.put(e, false);
            }
        }
    }

    /// Texte à enregistrer pour le compte `user` ; au-delà de [`MAX_FILE`],
    /// les plus anciens n'y sont pas.
    pub fn encode(&self, user: u64) -> Vec<u8> {
        let mut entries: Vec<EntryOut> = self.entries.values().map(|e| EntryOut { chan: e.chan, msg: &e.msg }).collect();
        loop {
            let bytes = serde_json::to_vec(&RecordOut { version: VERSION, user, entries: &entries, del: &[] }).unwrap_or_default();
            if bytes.len() <= MAX_FILE || entries.is_empty() {
                return bytes;
            }
            let cut = (entries.len() / 4).max(1);
            entries.drain(..cut);
        }
    }

    /// Relit l'index du compte `user` ; abîmé, d'une autre version ou d'un
    /// autre compte : `None`.
    pub fn decode(bytes: &[u8], user: u64) -> Option<LocalIndex> {
        let mut delta = Delta::decode(bytes, user)?;
        // Les plus récents d'abord, bornés comme l'index.
        let skip = delta.put.len().saturating_sub(MAX_ENTRIES);
        delta.put.drain(..skip);
        let mut index = LocalIndex::default();
        index.apply(delta);
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::journal::tests_support::message;

    fn index() -> LocalIndex {
        let mut ix = LocalIndex::default();
        let mut a = message(10, 100, "Réunion demain à 10 h");
        a.guild_id = Some(1);
        let mut b = message(11, 100, "voir https://exemple.invalid/plan");
        b.guild_id = Some(1);
        b.author_id = 8;
        b.attachments.clear();
        let mut c = message(12, 200, "la reunion est annulée");
        c.guild_id = Some(1);
        let d = message(13, 300, "réunion en privé");
        for m in [&a, &b, &c, &d] {
            assert!(ix.upsert(m, None));
        }
        ix
    }

    fn q() -> Query {
        Query::default()
    }

    fn words(s: &str) -> Vec<String> {
        fold_terms(&s.split(' ').map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn finds_words_without_case_or_accents_within_the_scope() {
        let ix = index();
        assert_eq!(ix.search(Scope::Guild(1), &q(), &words("REUNION")), vec![12, 10]);
        assert_eq!(ix.search(Scope::Guild(1), &q(), &words("réu")), vec![12, 10], "pendant la frappe : un début de mot suffit");
        assert_eq!(ix.search(Scope::Channel(300), &q(), &words("réunion")), vec![13]);
        assert_eq!(ix.search(Scope::Guild(1), &q(), &words("réunion annulée")), vec![12]);
        assert_eq!(ix.search(Scope::Guild(1), &Query { sort: Sort::Oldest, ..q() }, &words("reunion")), vec![10, 12]);
        assert!(ix.search(Scope::Guild(2), &q(), &words("reunion")).is_empty());
    }

    #[test]
    fn filters_author_channel_date_file_and_link() {
        let ix = index();
        let all = |query: Query| ix.search(Scope::Guild(1), &query, &[]);
        assert_eq!(all(Query { authors: vec![8], ..q() }), vec![11]);
        assert_eq!(all(Query { channels: vec![200], ..q() }), vec![12]);
        assert_eq!(all(Query { has: vec![Has::Link], ..q() }), vec![11]);
        assert_eq!(all(Query { has: vec![Has::File], ..q() }), vec![12, 10]);
        assert_eq!(all(Query { has: vec![Has::Image], ..q() }), vec![12, 10], "plan.png");
        assert_eq!(all(Query { min_id: Some(10), max_id: Some(12), ..q() }), vec![11]);
        assert!(all(Query { min_id: Some(12), max_id: Some(10), ..q() }).is_empty());
        // Ce que l'index ne sait pas : refusé, jamais une réponse à côté.
        assert!(unsupported(&Query { pinned: Some(true), ..q() }));
        assert!(all(Query { has: vec![Has::Poll], ..q() }).is_empty());
    }

    #[test]
    fn edits_replace_deletes_remove_and_nothing_empty_is_kept() {
        let mut ix = index();
        ix.dirty = false;
        let mut a = message(10, 100, "Réunion demain à 10 h");
        a.guild_id = Some(1);
        assert!(!ix.upsert(&a, None), "déjà rangé tel quel");
        assert!(!ix.dirty);
        a.content = "Atelier demain".into();
        a.edited = true;
        assert!(ix.upsert(&a, None));
        assert_eq!(ix.search(Scope::Guild(1), &q(), &words("reunion")), vec![12]);
        assert_eq!(ix.search(Scope::Guild(1), &q(), &words("atelier")), vec![10]);
        assert_eq!(ix.message(10).map(|m| (m.channel_id, m.content)), Some((100, "Atelier demain".into())));
        ix.remove(12);
        assert!(ix.search(Scope::Guild(1), &q(), &words("annulee")).is_empty());
        let mut empty = message(20, 100, "");
        empty.attachments.clear();
        assert!(!ix.upsert(&empty, None));
        let mut gone = message(21, 100, "supprimé");
        gone.meta.trace = Some(Box::new(crate::state::journal::Trace { gone_ms: Some(1), ..Default::default() }));
        assert!(!ix.upsert(&gone, None), "un message supprimé gardé par le journal n'est pas indexé");
        assert_eq!(ix.len(), 3);
    }

    #[test]
    fn stays_bounded_and_round_trips() {
        let mut ix = LocalIndex::default();
        for id in 1..=(MAX_ENTRIES as u64 + 50) {
            let mut m = message(id, 100, "mot");
            m.attachments.clear();
            ix.upsert(&m, None);
        }
        assert_eq!(ix.len(), MAX_ENTRIES);
        assert!(ix.message(50).is_none() && ix.message(51).is_some(), "les plus anciens partent d'abord");
        assert!(ix.bytes() <= MAX_BYTES);
        // Gros messages : c'est la taille qui borne.
        let mut big = LocalIndex::default();
        let text = "é".repeat(2000);
        for id in 1..=2000 {
            let mut m = message(id, 100, &text);
            m.attachments.clear();
            big.upsert(&m, None);
        }
        assert!(big.bytes() <= MAX_BYTES && big.len() < 2000 && big.message(2000).is_some());
        let bytes = big.encode(7);
        assert!(bytes.len() <= MAX_FILE);
        let back = LocalIndex::decode(&bytes, 7).expect("relu");
        assert_eq!(back.len(), big.len());
        assert_eq!(back.search(Scope::Channel(100), &q(), &words("ee")).len(), big.len(), "le texte replié est refait à la lecture");
        assert!(LocalIndex::decode(&bytes, 8).is_none(), "autre compte");
        assert!(LocalIndex::decode(b"{", 7).is_none());
        // Relu du disque : ne remplace pas ce que la session a déjà.
        let mut session = LocalIndex::default();
        let mut fresh = message(2000, 100, "version fraîche");
        fresh.attachments.clear();
        session.upsert(&fresh, None);
        session.merge(back);
        assert_eq!(session.message(2000).unwrap().content, "version fraîche");
        assert_eq!(session.len(), big.len());
    }

    /// Un message plus ancien que tout ce que garde un index plein serait
    /// évincé aussitôt : rien n'est construit, rien n'est marqué ni suivi.
    #[test]
    fn a_message_older_than_a_full_index_is_left_alone() {
        let mut ix = LocalIndex::default();
        for id in 1000..(1000 + MAX_ENTRIES as u64) {
            let mut m = message(id, 100, "mot");
            m.attachments.clear();
            assert!(ix.upsert(&m, None));
        }
        assert_eq!(ix.len(), MAX_ENTRIES);
        assert!(!ix.take_delta().is_empty() && !ix.dirty);
        let mut old = message(5, 100, "plus ancien que tout");
        old.attachments.clear();
        assert!(!ix.upsert(&old, None), "évincé aussitôt : rien à ranger");
        assert!(!ix.dirty && ix.take_delta().is_empty());
        assert_eq!(ix.len(), MAX_ENTRIES);
        // Plus récent que la plus ancienne entrée : rangé comme avant.
        let mut newer = message(5000, 100, "récent");
        newer.attachments.clear();
        assert!(ix.upsert(&newer, None) && ix.dirty);
        // Plein par la taille : un gros message plus ancien n'entre pas non plus.
        let mut big = LocalIndex::default();
        let text = "é".repeat(2000);
        for id in 1000..3000 {
            let mut m = message(id, 100, &text);
            m.attachments.clear();
            big.upsert(&m, None);
        }
        big.take_delta();
        let mut huge = message(1, 100, &"x".repeat(20_000));
        huge.attachments.clear();
        assert!(!big.upsert(&huge, None) && !big.dirty && big.take_delta().is_empty());
        // Index qui a de la place : un message plus ancien y entre.
        let mut roomy = LocalIndex::default();
        roomy.upsert(&message(1000, 100, "un"), None);
        assert!(roomy.upsert(&message(5, 100, "deux"), None));
    }

    /// Rien n'est enregistré depuis longtemps : le suivi des changements ne
    /// grandit pas sans fin.
    #[test]
    fn the_tracked_changes_stay_bounded_when_nothing_is_saved() {
        let mut ix = LocalIndex::default();
        for id in 1..=(MAX_TOUCHED as u64 + 100) {
            let mut m = message(id, 100, "m");
            m.attachments.clear();
            ix.upsert(&m, None);
        }
        assert!(ix.touched.len() <= MAX_TOUCHED);
        // Les messages présents restent tous à enregistrer.
        assert_eq!(ix.take_delta().put.len(), ix.len());
    }

    /// Deux différences fusionnées rejouent comme les deux l'une après l'autre.
    #[test]
    fn merged_differences_replay_like_the_originals() {
        let mut ix = LocalIndex::default();
        for id in 1..=4 {
            assert!(ix.upsert(&message(id, 100, &format!("message {id}")), None));
        }
        let first = ix.take_delta();
        ix.remove(2);
        let mut edited = message(3, 100, "modifié");
        edited.edited = true;
        assert!(ix.upsert(&edited, None));
        assert!(ix.upsert(&message(5, 100, "cinq"), None));
        let second = ix.take_delta();
        let mut apart = LocalIndex::default();
        apart.apply(first.clone());
        apart.apply(second.clone());
        let mut merged = LocalIndex::default();
        merged.apply(first.then(second));
        assert_eq!(merged.encode(7), apart.encode(7));
        assert_eq!(merged.encode(7), ix.encode(7));
    }

    /// Chaque enregistrement n'emporte que ce qui a changé, sans copier un
    /// seul texte : les messages de la différence sont ceux de l'index.
    #[test]
    fn the_saved_difference_shares_messages_and_holds_only_what_changed() {
        let mut ix = index();
        let first = ix.take_delta();
        assert_eq!(first.put.len(), 4);
        assert!(first.del.is_empty() && !ix.dirty);
        assert!(ix.take_delta().is_empty(), "rien de changé : rien à écrire");
        // Un seul message nouveau, un autre retiré.
        let mut e = message(14, 100, "nouveau");
        e.guild_id = Some(1);
        assert!(ix.upsert(&e, None));
        ix.remove(12);
        let before = Arc::strong_count(&ix.entries[&14].msg);
        let delta = ix.take_delta();
        assert_eq!(delta.put.iter().map(|(_, m)| m.id).collect::<Vec<_>>(), vec![14]);
        assert_eq!(delta.del, vec![12]);
        assert!(Arc::ptr_eq(&delta.put[0].1, &ix.entries[&14].msg), "même message, pas une copie");
        assert_eq!(Arc::strong_count(&ix.entries[&14].msg), before + 1);
        // Reprise de ce qui vient du disque : rien à réenregistrer.
        let mut fresh = LocalIndex::default();
        fresh.merge(ix.clone());
        assert!(fresh.take_delta().is_empty());
        // Tout marquer (le fichier n'existe pas encore) : tout part.
        fresh.mark_all();
        assert_eq!(fresh.take_delta().put.len(), fresh.len());
    }

    /// Rejouer les différences, dans l'ordre, redonne l'index complet.
    #[test]
    fn replaying_the_differences_gives_the_full_index() {
        let mut ix = LocalIndex::default();
        let mut replayed = LocalIndex::default();
        let mut records = Vec::new();
        for round in 0..3u64 {
            for k in 0..4u64 {
                let id = 100 + round * 10 + k;
                assert!(ix.upsert(&message(id, 100, &format!("message {id}")), None));
            }
            if round == 1 {
                ix.remove(100);
                let mut edited = message(111, 100, "modifié");
                edited.edited = true;
                assert!(ix.upsert(&edited, None));
            }
            records.push(ix.take_delta().encode(7));
        }
        for r in &records {
            replayed.apply(Delta::decode(r, 7).expect("enregistrement"));
        }
        assert_eq!(replayed.len(), ix.len());
        assert_eq!(replayed.encode(7), ix.encode(7));
        assert!(replayed.message(100).is_none());
        assert_eq!(replayed.message(111).unwrap().content, "modifié");
        assert!(Delta::decode(&records[0], 8).is_none(), "autre compte");
        // L'ancien fichier entier se relit comme un enregistrement.
        assert_eq!(LocalIndex::decode(&ix.encode(7), 7).unwrap().len(), ix.len());
    }
}
