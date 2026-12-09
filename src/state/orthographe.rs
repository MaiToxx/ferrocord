//! Correcteur orthographique de la saisie (lot L120) : découpage des mots à
//! vérifier, zones jamais vérifiées, cache des verdicts, mots ajoutés par
//! compte. Module pur : ni egui ni COM. Le dictionnaire de Windows vit dans
//! `platform::orthographe`, sur son propre fil ; ici on ne connaît que le
//! trait [`Backend`] (deux files de messages) et on ne bloque jamais.
//!
//! Idée de Serein (`crates/ui/src/spelling.rs`, © 2026 Serein contributors,
//! MIT OR Apache-2.0, repris sous MIT) : découpage des mots, liste de ce qui
//! n'est jamais vérifié. Code réécrit pour Ferrocord (marques combinantes
//! locales, plages à épargner fournies par l'interface, bornes), sans
//! Hunspell : le dictionnaire est celui de Windows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// Mots envoyés au dictionnaire en une seule demande.
pub const MAX_ASK: usize = 256;
/// Verdicts gardés ; plein, le cache est vidé.
pub const MAX_CACHE: usize = 8192;
/// Mots ajoutés au dictionnaire personnel d'un compte.
pub const MAX_ADDED: usize = 1000;
/// Longueur d'un mot vérifié ou ajouté, en octets.
pub const MAX_WORD: usize = 64;
/// Suggestions gardées par mot, et mots dont elles le sont.
pub const MAX_SUGGEST: usize = 5;
const SUGGEST_CACHE: usize = 32;

/// Verdict du dictionnaire sur un mot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Right,
    /// Mot inconnu ; `replace` : correction automatique proposée par le dictionnaire.
    Wrong { replace: Option<String> },
}

/// Demande au dictionnaire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Check { lang: String, words: Vec<String> },
    Suggest { lang: String, word: String },
}

/// Réponse du dictionnaire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Checked { lang: String, verdicts: Vec<(String, Verdict)> },
    Suggested { lang: String, word: String, list: Vec<String> },
    /// Aucun dictionnaire pour cette langue (ou pas de correcteur sur ce Windows).
    Unsupported { lang: String },
}

/// Le dictionnaire, vu du fil d'interface : envoyer une demande, lire sans attendre.
pub trait Backend: Send {
    fn send(&self, ask: Ask);
    fn try_recv(&self) -> Option<Reply>;
}

// ---------------------------------------------------------------- Découpage

/// Marque combinante (blocs principaux) : elle fait partie du mot qu'elle suit.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}')
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic() || is_mark(c)
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}')
}

/// Octets du texte à ne jamais vérifier : code, liens, mentions, `:emoji:`, `@nom`, `#nom`.
fn skipped(text: &str) -> Vec<bool> {
    let b = text.as_bytes();
    let mut skip = vec![false; b.len()];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'`' => {
                let mut n = 1;
                while i + n < b.len() && b[i + n] == b'`' {
                    n += 1;
                }
                // Clôture : la suite de la même longueur exactement.
                let mut j = i + n;
                let mut close = None;
                while j < b.len() {
                    if b[j] == b'`' {
                        let mut m = 1;
                        while j + m < b.len() && b[j + m] == b'`' {
                            m += 1;
                        }
                        if m == n {
                            close = Some(j + m);
                            break;
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                }
                let end = close.unwrap_or(i + n);
                skip[i..end].fill(true);
                i = end;
            }
            b'<' => {
                // `<…>` sans blanc : mention, horodatage, emoji personnalisé.
                let close = b[i + 1..].iter().take(100).position(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'<');
                match close {
                    Some(k) if b[i + 1 + k] == b'>' => {
                        skip[i..i + k + 2].fill(true);
                        i += k + 2;
                    }
                    _ => i += 1,
                }
            }
            b':' => {
                let before = text[..i].chars().next_back();
                let len = b[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
                if len > 0 && b.get(i + 1 + len) == Some(&b':') && !before.is_some_and(char::is_alphanumeric) {
                    skip[i..i + len + 2].fill(true);
                    i += len + 2;
                } else {
                    i += 1;
                }
            }
            b'@' | b'#' => {
                let attached = text[..i].chars().next_back().is_some_and(char::is_alphanumeric);
                let mut end = i + 1;
                while end < b.len() && !b[end].is_ascii_whitespace() && (attached || b[end] >= 0x80 || b[end].is_ascii_alphanumeric() || matches!(b[end], b'_' | b'-' | b'.')) {
                    end += 1;
                }
                // Adresse électronique : tout le mot qui précède l'arobase est écarté aussi.
                let mut start = i;
                if attached {
                    while start > 0 && !b[start - 1].is_ascii_whitespace() {
                        start -= 1;
                    }
                }
                skip[start..end].fill(true);
                i = end.max(i + 1);
            }
            b'h' | b'H' | b'w' | b'W' => {
                let rest = &text[i..];
                let at_start = !text[..i].chars().next_back().is_some_and(char::is_alphanumeric);
                let low = |p: &str| rest.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p));
                if at_start && (low("http://") || low("https://") || low("www.")) {
                    let end = rest.find(char::is_whitespace).map_or(b.len(), |k| i + k);
                    skip[i..end].fill(true);
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    skip
}

/// Plages (octets) des mots à vérifier. `extra_skip` : plages que l'interface sait à
/// épargner (mentions choisies, code).
pub fn words(text: &str, extra_skip: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut skip = skipped(text);
    for r in extra_skip {
        let (a, b) = (r.start.min(text.len()), r.end.min(text.len()));
        if a < b {
            skip[a..b].fill(true);
        }
    }
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut k = 0;
    while k < chars.len() {
        let (start, c) = chars[k];
        if !(is_letter(c) || c.is_ascii_digit() || c == '_' || c.is_numeric()) {
            k += 1;
            continue;
        }
        // Suite de « presque lettres » : chiffres et `_` rendent le mot à écarter.
        let mut m = k;
        let mut ident = false;
        let mut base = 0usize;
        while m < chars.len() {
            let ch = chars[m].1;
            if is_letter(ch) {
                if !is_mark(ch) {
                    base += 1;
                }
            } else if ch.is_numeric() || ch == '_' {
                ident = true;
            } else if is_apostrophe(ch) && m > k && is_letter(chars[m - 1].1) && chars.get(m + 1).is_some_and(|n| is_letter(n.1)) {
            } else {
                break;
            }
            m += 1;
        }
        let end = chars.get(m).map_or(text.len(), |x| x.0);
        let masked = skip[start] || skip[end - 1];
        if !ident && !masked && base >= 2 && end - start <= MAX_WORD {
            out.push(start..end);
        }
        k = m;
    }
    out
}

// ------------------------------------------------------------------ Réglages

/// Réglages de la section `[orthographe]` de `local.toml` : correcteur actif, et mots
/// ajoutés, gardés par compte (rien ne part chez Discord).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellPrefs {
    pub on: bool,
    pub words: BTreeMap<u64, Vec<String>>,
}

impl Default for SpellPrefs {
    fn default() -> Self {
        SpellPrefs { on: true, words: BTreeMap::new() }
    }
}

pub const SECTION: &str = "orthographe";
const K_ON: &str = "actif";
const S_WORDS: &str = "mots";

fn clean_word(w: &str) -> Option<String> {
    let w: String = w.trim().chars().filter(|c| !c.is_control()).collect();
    (!w.is_empty() && w.len() <= MAX_WORD).then(|| w.to_lowercase())
}

impl SpellPrefs {
    /// Section `[orthographe]` de `local.toml`.
    pub fn to_toml(&self) -> String {
        use std::fmt::Write as _;
        let mut s = format!("[{SECTION}]\n# Souligne les mots inconnus du dictionnaire de Windows.\n{K_ON} = {}\n", self.on);
        if self.words.values().any(|l| !l.is_empty()) {
            let _ = writeln!(s, "\n[{SECTION}.{S_WORDS}]\n# Mots ajoutés au dictionnaire personnel, par identifiant de compte.");
            for (id, list) in self.words.iter().filter(|(_, l)| !l.is_empty()) {
                let items: Vec<String> = list.iter().map(|w| toml_string(w)).collect();
                let _ = writeln!(s, "{id} = [{}]", items.join(", "));
            }
        }
        s
    }

    /// Lit la section ; valeur illisible ou hors bornes : ramenée ou ignorée.
    pub fn from_table(t: &toml::de::DeTable<'_>) -> SpellPrefs {
        let mut p = SpellPrefs::default();
        for (k, v) in t.iter() {
            let v = v.get_ref();
            match k.get_ref().as_ref() {
                K_ON => {
                    if let Some(b) = v.as_bool() {
                        p.on = b;
                    }
                }
                S_WORDS => {
                    let Some(t) = v.as_table() else { continue };
                    for (id, list) in t.iter() {
                        let (Ok(id), Some(list)) = (id.get_ref().parse::<u64>(), list.get_ref().as_array()) else { continue };
                        let mut set = BTreeSet::new();
                        for w in list.iter().filter_map(|w| w.get_ref().as_str()).filter_map(clean_word) {
                            if set.len() < MAX_ADDED {
                                set.insert(w);
                            }
                        }
                        p.words.insert(id, set.into_iter().collect());
                    }
                }
                _ => {}
            }
        }
        p
    }
}

fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

// ------------------------------------------------------------------- Checker

fn hash_of(text: &str, salt: u64) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    salt.hash(&mut h);
    h.finish()
}

/// Mots de `text` : (plage en octets, mot), sans le mot qui touche le curseur.
struct Split {
    key: u64,
    words: Vec<Range<usize>>,
}

/// Résultat gardé de [`Checker::marks`].
#[derive(Default)]
struct Marked {
    /// Découpe, génération du cache et curseur d'où viennent les plages.
    key: Option<(u64, u64, Option<usize>)>,
    ranges: Vec<Range<usize>>,
}

/// Correcteur de la saisie : cache des verdicts, mots ajoutés, demandes groupées.
#[derive(Default)]
pub struct Checker {
    pub enabled: bool,
    lang: String,
    backend: Option<Box<dyn Backend>>,
    /// Le démarrage du dictionnaire a été tenté (même sans succès).
    started: bool,
    unsupported: bool,
    owner: Option<u64>,
    added: BTreeSet<String>,
    cache: HashMap<String, Verdict>,
    pending: HashSet<String>,
    generation: u64,
    split: Option<Split>,
    marked: Marked,
    suggestions: Vec<(String, Vec<String>)>,
    suggest_pending: HashSet<String>,
    /// Découpes faites depuis le début (essais).
    #[cfg(test)]
    pub splits: usize,
}

impl Checker {
    pub fn new(enabled: bool, lang: &str) -> Checker {
        Checker { enabled, lang: lang.to_string(), ..Default::default() }
    }

    pub fn lang(&self) -> &str {
        &self.lang
    }

    /// Change la langue demandée : verdicts et suggestions oubliés.
    pub fn set_lang(&mut self, lang: &str) {
        if self.lang != lang {
            self.lang = lang.to_string();
            self.unsupported = false;
            self.reset_verdicts();
        }
    }

    fn reset_verdicts(&mut self) {
        self.cache.clear();
        self.pending.clear();
        self.suggestions.clear();
        self.suggest_pending.clear();
        self.generation += 1;
    }

    /// Branche le dictionnaire (`None` : pas de correcteur sur ce système).
    pub fn attach(&mut self, backend: Option<Box<dyn Backend>>) {
        self.started = true;
        self.backend = backend;
    }

    /// Le démarrage du dictionnaire a déjà été tenté.
    pub fn started(&self) -> bool {
        self.started
    }

    /// Un dictionnaire est branché.
    pub fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    /// Le dictionnaire n'a pas la langue demandée.
    pub fn unsupported(&self) -> bool {
        self.unsupported
    }

    /// Compte dont les mots ajoutés sont chargés.
    pub fn owner(&self) -> Option<u64> {
        self.owner
    }

    /// Charge les mots ajoutés du compte `owner`.
    pub fn load(&mut self, owner: Option<u64>, words: &[String]) {
        self.owner = owner;
        self.added = words.iter().filter_map(|w| clean_word(w)).take(MAX_ADDED).collect();
        self.generation += 1;
    }

    /// Mots ajoutés, en ordre stable (pour `local.toml`).
    pub fn added(&self) -> Vec<String> {
        self.added.iter().cloned().collect()
    }

    /// Ajoute `word` au dictionnaire du compte ; `false` : mot refusé (trop long) ou
    /// dictionnaire plein. Rien n'est demandé à Windows ni écrit dans son dictionnaire.
    pub fn add(&mut self, word: &str) -> bool {
        let Some(w) = clean_word(word) else { return false };
        if !self.added.contains(&w) && self.added.len() >= MAX_ADDED {
            return false;
        }
        self.added.insert(w);
        self.generation += 1;
        true
    }

    /// Le dictionnaire personnel est plein.
    pub fn full(&self) -> bool {
        self.added.len() >= MAX_ADDED
    }

    fn is_added(&self, word: &str) -> bool {
        !self.added.is_empty() && self.added.contains(&word.to_lowercase())
    }

    /// Vide la file des réponses (sans attendre) : verdicts et suggestions.
    pub fn receive(&mut self) {
        let mut changed = false;
        while let Some(reply) = self.backend.as_ref().and_then(|b| b.try_recv()) {
            match reply {
                Reply::Checked { lang, verdicts } if lang == self.lang => {
                    if self.cache.len() + verdicts.len() > MAX_CACHE {
                        self.cache.clear();
                    }
                    for (w, v) in verdicts {
                        self.pending.remove(&w);
                        self.cache.insert(w, v);
                    }
                    changed = true;
                }
                Reply::Suggested { lang, word, list } if lang == self.lang => {
                    self.suggest_pending.remove(&word);
                    self.suggestions.retain(|(w, _)| *w != word);
                    if self.suggestions.len() >= SUGGEST_CACHE {
                        self.suggestions.remove(0);
                    }
                    self.suggestions.push((word, list));
                }
                Reply::Unsupported { lang } if lang == self.lang => {
                    self.unsupported = true;
                    self.pending.clear();
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.generation += 1;
        }
    }

    /// Plages (octets) des mots faux de `text`. `salt` : empreinte de ce qui, hors du texte,
    /// change les zones épargnées ; `extra` : ces zones, calculées seulement si le texte ou
    /// `salt` a changé. `caret` : le mot qui le touche n'est ni jugé ni demandé (mot en cours
    /// de frappe). Verdicts inconnus : demandés en un seul lot, le mot n'est pas marqué en
    /// attendant la réponse.
    pub fn marks(&mut self, text: &str, salt: u64, caret: Option<usize>, extra: impl FnOnce() -> Vec<Range<usize>>) -> &[Range<usize>] {
        if !self.enabled || self.unsupported || self.backend.is_none() {
            self.marked = Marked::default();
            return &[];
        }
        let key = hash_of(text, salt);
        if self.split.as_ref().is_none_or(|s| s.key != key) {
            self.split = Some(Split { key, words: words(text, &extra()) });
            #[cfg(test)]
            {
                self.splits += 1;
            }
        }
        let want = (key, self.generation, caret);
        if self.marked.key == Some(want) {
            return &self.marked.ranges;
        }
        let split = self.split.take().unwrap_or(Split { key, words: Vec::new() });
        let touches = |r: &Range<usize>| caret.is_some_and(|c| r.start <= c && c <= r.end);
        let mut ranges = Vec::new();
        let mut ask: Vec<String> = Vec::new();
        for r in split.words.iter().filter(|r| !touches(r)) {
            let word = &text[r.clone()];
            if self.is_added(word) {
                continue;
            }
            match self.cache.get(word) {
                Some(Verdict::Wrong { .. }) => ranges.push(r.clone()),
                Some(Verdict::Right) => {}
                None => {
                    if ask.len() < MAX_ASK && !self.pending.contains(word) && !ask.iter().any(|w| w == word) {
                        ask.push(word.to_string());
                    }
                }
            }
        }
        self.split = Some(split);
        if !ask.is_empty()
            && let Some(b) = &self.backend
        {
            self.pending.extend(ask.iter().cloned());
            b.send(Ask::Check { lang: self.lang.clone(), words: ask });
        }
        self.marked = Marked { key: Some(want), ranges };
        &self.marked.ranges
    }

    /// Verdict gardé d'un mot (correction automatique comprise).
    pub fn verdict(&self, word: &str) -> Option<&Verdict> {
        self.cache.get(word)
    }

    /// Demande les suggestions de `word` (une seule fois tant qu'elles sont gardées).
    pub fn suggest(&mut self, word: &str) {
        if self.suggestions.iter().any(|(w, _)| w == word) || self.suggest_pending.contains(word) {
            return;
        }
        if let Some(b) = &self.backend {
            self.suggest_pending.insert(word.to_string());
            b.send(Ask::Suggest { lang: self.lang.clone(), word: word.to_string() });
        }
    }

    /// Suggestions connues de `word` ; `None` : réponse pas encore arrivée. La correction
    /// automatique de Windows passe en tête.
    pub fn suggestions(&self, word: &str) -> Option<Vec<String>> {
        let (_, list) = self.suggestions.iter().find(|(w, _)| w == word)?;
        let mut out: Vec<String> = Vec::new();
        if let Some(Verdict::Wrong { replace: Some(r) }) = self.cache.get(word) {
            out.push(r.clone());
        }
        for s in list {
            if !out.contains(s) {
                out.push(s.clone());
            }
        }
        out.truncate(MAX_SUGGEST);
        Some(out)
    }
}

/// Dictionnaire scripté de l'aperçu hors ligne : une liste de mots faux et de suggestions, sans Windows.
pub struct Scripted {
    wrong: Vec<String>,
    suggest: Vec<String>,
    replies: std::sync::Mutex<std::collections::VecDeque<Reply>>,
}

impl Scripted {
    pub fn new(wrong: &[&str], suggest: &[&str]) -> Scripted {
        Scripted { wrong: wrong.iter().map(|w| w.to_string()).collect(), suggest: suggest.iter().map(|w| w.to_string()).collect(), replies: Default::default() }
    }
}

impl Backend for Scripted {
    fn send(&self, ask: Ask) {
        let reply = match ask {
            Ask::Check { lang, words } => Reply::Checked { lang, verdicts: words.into_iter().map(|w| (w.clone(), if self.wrong.contains(&w) { Verdict::Wrong { replace: None } } else { Verdict::Right })).collect() },
            Ask::Suggest { lang, word } => Reply::Suggested { lang, word, list: self.suggest.clone() },
        };
        if let Ok(mut q) = self.replies.lock() {
            q.push_back(reply);
        }
    }

    fn try_recv(&self) -> Option<Reply> {
        self.replies.lock().ok()?.pop_front()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::single_range_in_vec_init)]
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    fn found(text: &str) -> Vec<&str> {
        words(text, &[]).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn words_skip_code_links_mentions_and_identifiers() {
        let text = "Helo <@123> :smile: `codde` ``a `codde` b`` https://exampel.com www.exampel.com @frend #chanel <t:1700000000:R> <:emo:1> <a:emo:2> don't aujourd'hui x2 a_b wordd 😀 @everyone @here";
        assert_eq!(found(text), ["Helo", "don't", "aujourd'hui", "wordd"]);
    }

    #[test]
    fn code_blocks_are_skipped_and_an_open_span_checks_the_rest() {
        assert_eq!(found("avant ```\nfaute dedans\nencore\n``` apres"), ["avant", "apres"]);
        assert_eq!(found("ouvert `jamais ferme et vrai"), ["ouvert", "jamais", "ferme", "et", "vrai"]);
        assert_eq!(found("mail bob@exampel.com fin"), ["mail", "fin"]);
    }

    #[test]
    fn combining_marks_apostrophes_and_hyphens() {
        assert_eq!(found("e\u{301}te"), ["e\u{301}te"]);
        assert_eq!(found("peut-être"), ["peut", "être"]);
        assert_eq!(found("l’orthographe"), ["l’orthographe"]);
        assert_eq!(found("rock'n'roll 'cite'"), ["rock'n'roll", "cite"]);
    }

    #[test]
    fn long_single_letter_and_extra_ranges_are_left_alone() {
        let long = "a".repeat(65);
        assert!(found(&long).is_empty());
        assert_eq!(found(&"a".repeat(64)).len(), 1);
        assert!(found("a b c").is_empty());
        let text = "Salut @Alice Martin voila";
        assert_eq!(found(text), ["Salut", "Martin", "voila"]);
        let at = text.find("@Alice").unwrap();
        let extra = [at..at + "@Alice Martin".len()];
        let kept: Vec<&str> = words(text, &extra).into_iter().map(|r| &text[r]).collect();
        assert_eq!(kept, ["Salut", "voila"]);
    }

    /// Dictionnaire factice : une liste de mots faux, les demandes comptées.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub wrong: Vec<&'static str>,
        pub asks: Vec<Ask>,
        pub replies: VecDeque<Reply>,
        pub silent: bool,
    }

    pub(crate) struct Handle(Arc<Mutex<Fake>>);

    impl Backend for Handle {
        fn send(&self, ask: Ask) {
            let mut f = self.0.lock().unwrap();
            f.asks.push(ask.clone());
            if f.silent {
                return;
            }
            let reply = match ask {
                Ask::Check { lang, words } => Reply::Checked { lang, verdicts: words.into_iter().map(|w| (w.clone(), if f.wrong.contains(&w.as_str()) { Verdict::Wrong { replace: None } } else { Verdict::Right })).collect() },
                Ask::Suggest { lang, word } => Reply::Suggested { lang, list: vec![word[..word.len() - 1].to_string()], word },
            };
            f.replies.push_back(reply);
        }

        fn try_recv(&self) -> Option<Reply> {
            self.0.lock().unwrap().replies.pop_front()
        }
    }

    pub(crate) fn checker(wrong: &[&'static str]) -> (Checker, Arc<Mutex<Fake>>) {
        let fake = Arc::new(Mutex::new(Fake { wrong: wrong.to_vec(), ..Default::default() }));
        let mut c = Checker::new(true, "fr-FR");
        c.attach(Some(Box::new(Handle(fake.clone()))));
        (c, fake)
    }

    fn marked(c: &mut Checker, text: &str, caret: Option<usize>) -> Vec<String> {
        c.receive();
        let m: Vec<Range<usize>> = c.marks(text, 0, caret, Vec::new).to_vec();
        c.receive();
        let m2: Vec<Range<usize>> = c.marks(text, 0, caret, Vec::new).to_vec();
        let _ = m;
        m2.into_iter().map(|r| text[r].to_string()).collect()
    }

    fn checked_words(f: &Arc<Mutex<Fake>>) -> Vec<String> {
        f.lock().unwrap().asks.iter().flat_map(|a| if let Ask::Check { words, .. } = a { words.clone() } else { Vec::new() }).collect()
    }

    #[test]
    fn wrong_words_are_marked_after_the_answer() {
        let (mut c, f) = checker(&["mondee"]);
        let text = "bonjour mondee ok";
        assert!(c.marks(text, 0, None, Vec::new).is_empty(), "rien avant la réponse");
        assert_eq!(marked(&mut c, text, None), ["mondee"]);
        assert_eq!(checked_words(&f), ["bonjour", "mondee", "ok"]);
    }

    #[test]
    fn same_text_twice_splits_and_asks_once() {
        let (mut c, f) = checker(&["mondee"]);
        for _ in 0..3 {
            marked(&mut c, "bonjour mondee", None);
        }
        assert_eq!(c.splits, 1);
        assert_eq!(f.lock().unwrap().asks.len(), 1);
    }

    #[test]
    fn typing_never_asks_for_the_word_under_the_caret() {
        let (mut c, f) = checker(&["mondee"]);
        let full = "bonjour mondee ";
        for n in 1..=full.len() {
            let text = &full[..n];
            marked(&mut c, text, Some(n));
        }
        let words = checked_words(&f);
        assert_eq!(words, ["bonjour", "mondee"], "chaque mot une fois, après son blanc");
        assert_eq!(f.lock().unwrap().asks.len(), 2);
    }

    #[test]
    fn a_huge_paste_is_asked_in_bounded_batches_without_repeats() {
        let (mut c, f) = checker(&[]);
        let word = |i: usize| {
            let (mut s, mut n) = ("qq".to_string(), i);
            for _ in 0..4 {
                s.push((b'a' + (n % 26) as u8) as char);
                n /= 26;
            }
            s
        };
        // Chaque mot est collé deux fois : une seule demande par mot.
        let text: String = (0..2000).flat_map(|i| [word(i), word(i)]).collect::<Vec<_>>().join(" ");
        c.marks(&text, 0, None, Vec::new);
        assert_eq!(f.lock().unwrap().asks.len(), 1, "un lot à la fois");
        for _ in 0..12 {
            c.receive();
            c.marks(&text, 0, None, Vec::new);
        }
        let all = checked_words(&f);
        assert!(f.lock().unwrap().asks.iter().all(|a| matches!(a, Ask::Check { words, .. } if words.len() <= MAX_ASK)));
        let uniq: HashSet<&String> = all.iter().collect();
        assert_eq!(uniq.len(), all.len(), "aucun mot demandé deux fois");
        assert_eq!(uniq.len(), 2000);
    }

    #[test]
    fn added_words_are_right_at_once_and_never_sent() {
        let (mut c, f) = checker(&["wordd", "autre"]);
        assert!(c.add("Wordd"));
        assert_eq!(marked(&mut c, "wordd autre", None), ["autre"]);
        assert!(!checked_words(&f).contains(&"wordd".to_string()));
        // Mot ajouté après avoir été jugé faux.
        assert!(c.add("autre"));
        assert!(marked(&mut c, "wordd autre", None).is_empty());
        assert_eq!(c.added(), ["autre", "wordd"]);
    }

    #[test]
    fn the_personal_dictionary_is_bounded() {
        let (mut c, _) = checker(&[]);
        for i in 0..MAX_ADDED {
            assert!(c.add(&format!("mot{}", i)));
        }
        assert!(c.full());
        assert!(!c.add("nouveau"));
        assert!(c.add("mot3"), "un mot déjà ajouté reste accepté");
        assert!(!c.add(&"a".repeat(MAX_WORD + 1)));
        assert_eq!(c.added().len(), MAX_ADDED);
    }

    #[test]
    fn a_full_cache_is_emptied_and_stays_right() {
        let (mut c, f) = checker(&["mondee"]);
        for i in 0..MAX_CACHE {
            c.cache.insert(format!("w{i}"), Verdict::Right);
        }
        assert_eq!(marked(&mut c, "bonjour mondee", None), ["mondee"]);
        assert!(c.cache.len() <= MAX_CACHE);
        assert!(!f.lock().unwrap().asks.is_empty());
    }

    #[test]
    fn a_language_change_forgets_the_verdicts() {
        let (mut c, f) = checker(&["mondee"]);
        marked(&mut c, "bonjour mondee", None);
        let before = f.lock().unwrap().asks.len();
        c.set_lang("en-US");
        assert!(c.cache.is_empty());
        marked(&mut c, "bonjour mondee", None);
        assert_eq!(f.lock().unwrap().asks.len(), before + 1, "redemandé dans la nouvelle langue");
        // Une réponse tardive de l'ancienne langue est ignorée.
        f.lock().unwrap().replies.push_back(Reply::Checked { lang: "fr-FR".into(), verdicts: vec![("zzz".into(), Verdict::Right)] });
        c.receive();
        assert!(c.verdict("zzz").is_none());
    }

    #[test]
    fn disabled_checker_sends_nothing() {
        let (mut c, f) = checker(&["mondee"]);
        c.enabled = false;
        assert!(marked(&mut c, "bonjour mondee", None).is_empty());
        assert!(f.lock().unwrap().asks.is_empty());
    }

    #[test]
    fn unsupported_language_stops_marking_and_asking() {
        let (mut c, f) = checker(&["mondee"]);
        c.marks("bonjour mondee", 0, None, Vec::new);
        f.lock().unwrap().replies.clear();
        f.lock().unwrap().replies.push_back(Reply::Unsupported { lang: "fr-FR".into() });
        c.receive();
        assert!(c.unsupported());
        let n = f.lock().unwrap().asks.len();
        assert!(c.marks("autre texte", 0, None, Vec::new).is_empty());
        assert_eq!(f.lock().unwrap().asks.len(), n);
    }

    #[test]
    fn suggestions_come_once_and_put_the_automatic_fix_first() {
        let (mut c, f) = checker(&["wordd"]);
        marked(&mut c, "un wordd ici", None);
        assert!(c.suggestions("wordd").is_none());
        c.suggest("wordd");
        c.suggest("wordd");
        c.receive();
        assert_eq!(c.suggestions("wordd"), Some(vec!["word".to_string()]));
        c.suggest("wordd");
        let n = f.lock().unwrap().asks.iter().filter(|a| matches!(a, Ask::Suggest { .. })).count();
        assert_eq!(n, 1);
        c.cache.insert("wordd".into(), Verdict::Wrong { replace: Some("mot".into()) });
        assert_eq!(c.suggestions("wordd"), Some(vec!["mot".to_string(), "word".to_string()]));
    }

    #[test]
    fn section_round_trips_and_clamps() {
        use crate::state::local::LocalPrefs;
        let mut p = LocalPrefs::default();
        assert_eq!(p.spelling, SpellPrefs::default(), "absente : actif, aucun mot");
        p.spelling = SpellPrefs { on: false, words: BTreeMap::from([(42, vec!["ferrocord".into(), "naïve \"x\"".into()]), (7, vec!["abc".into()])]) };
        assert_eq!(LocalPrefs::parse(&p.to_toml()), Ok(p.clone()));
        let many: Vec<String> = (0..MAX_ADDED + 50).map(|i| format!("\"m{i}\"")).chain([format!("\"{}\"", "a".repeat(MAX_WORD + 1)), "12".into()]).collect();
        let odd = LocalPrefs::parse(&format!("[orthographe]\nactif = \"non\"\n[orthographe.mots]\nx = [\"a\"]\n9 = [{}]\n", many.join(", "))).unwrap();
        assert!(odd.spelling.on);
        assert_eq!(odd.spelling.words.len(), 1);
        assert_eq!(odd.spelling.words[&9].len(), MAX_ADDED);
    }

    /// Garde d'architecture : seul `platform::orthographe` parle à Windows.
    #[test]
    fn only_the_platform_module_talks_to_the_dictionary() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let needle_a = ["Win32", "::", "Globalization"].concat();
        let needle_b = ["ISpell", "Checker"].concat();
        for f in files {
            let name = f.to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(&f).unwrap();
            let uses = text.contains(&needle_a) && text.contains(&needle_b) || text.contains("CoCreateInstance") && text.contains(&needle_b);
            if name.ends_with("src/platform/orthographe.rs") || name.ends_with("src/state/orthographe.rs") {
                continue;
            }
            assert!(!uses, "{name} parle au correcteur de Windows hors de platform/orthographe.rs");
        }
        let state = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state/orthographe.rs")).unwrap();
        let code = state.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains(&needle_a) && !code.contains("egui::"), "le module d'état reste pur");
    }
}
