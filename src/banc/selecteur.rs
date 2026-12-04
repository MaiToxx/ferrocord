//! Grammaires de sélection des deux côtés.
//!
//! **Côté client officiel** : des étapes `balise.prefixe@module[attr=val]:rang`,
//! reliées par un espace (descendant) ou ` > ` (enfant).
//! - `balise` : nom de balise (`div`, `svg`…), facultatif ;
//! - `.prefixe` : une classe dont la partie avant le hachage (`nom_hachage6`) vaut
//!   `prefixe` ; `.prefixe*` : la partie avant le hachage commence par `prefixe` ;
//!   `.#classe_complete` : la classe entière (échappatoire) ;
//! - `@module` : le hachage doit être celui du module, retrouvé dans le relevé par
//!   la classe signature de `modules.toml` ;
//! - `[cle=val]`, `[cle^=debut]`, `[cle*=milieu]`, `[cle]` : attribut ; `r` est le
//!   rôle, `t` la balise ;
//! - `:rang` : rang (à partir de 0) parmi les frères qui vérifient l'étape ;
//! - `:dernier` : le dernier parmi les frères qui vérifient l'étape (`li.entree:dernier` : la
//!   dernière entrée de chaque liste, quel que soit leur nombre) ;
//! - `:forme(type, n)` (dernière étape) : la `n`-ième forme interne `type` (à partir
//!   de 0, formes à boîte nulle exclues) du `svg` désigné.
//!
//! **Côté Ferrocord** : `sonde:nom`, `sonde:nom#rang`, `a11y:role[nom^=Amis]`,
//! `forme:rect@sonde:panneau.carte`, `texte@sonde:salons.ligne:1` (le `:N` final est
//! le rang, à partir de 0, de la forme parmi celles du même type dans la sonde).
//! - `sonde:nom[etat]` : seulement les repères dont l'état est vrai (`[choisi]`, `[survol]`,
//!   `[non-lu]`, `[active]`, `[focus]`, `[ouvert]`, `[muet]`, `[danger]`) ; plusieurs crochets
//!   se cumulent ; `[cle=valeur]`, `[cle^=debut]`, `[cle*=milieu]` lisent un attribut du repère ;
//! - `#rang` : le rang donné par le site (`k`) ; `#-1` : la dernière instance, `#-2` l'avant-dernière
//!   (parmi celles qui passent les filtres, dans l'ordre de l'export). Exemple :
//!   `sonde:mp.ligne[choisi]#-1` ;
//! - `repere@portee` : un repère dans un autre, de chaque côté avec son filtre et son rang :
//!   `sonde:avatar@sonde:mp.ligne[choisi]`, `sonde:icone#0@sonde:saisie.bouton#2`. Avec `#-1`
//!   sur le repère intérieur, la dernière instance de chaque portée.

use super::format::{Noeud, Releve};
use std::collections::BTreeMap;

/// `modules.toml` : surnom du module → préfixe de sa classe signature.
#[derive(Clone, Debug, Default)]
pub struct Modules {
    pub signatures: BTreeMap<String, String>,
}

/// Hachages retrouvés dans un relevé pour chaque module.
#[derive(Clone, Debug, Default)]
pub struct Hachages {
    par_module: BTreeMap<String, Vec<String>>,
}

impl Hachages {
    pub fn retrouver(rel: &Releve, modules: &Modules) -> Hachages {
        let mut par_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (surnom, signature) in &modules.signatures {
            let liste = par_module.entry(surnom.clone()).or_default();
            for n in &rel.noeuds {
                for c in &n.c {
                    if let (nom, Some(h)) = decouper_classe(c)
                        && nom == signature
                        && !liste.iter().any(|x| x == h)
                    {
                        liste.push(h.to_string());
                    }
                }
            }
        }
        Hachages { par_module }
    }

    /// Hachages du module ; `None` si le module n'existe pas dans `modules.toml`.
    pub fn de(&self, module: &str) -> Option<&[String]> {
        self.par_module.get(module).map(Vec::as_slice)
    }

    /// Surnom du module qui porte ce hachage.
    pub fn module_de(&self, hachage: &str) -> Option<&str> {
        self.par_module.iter().find(|(_, l)| l.iter().any(|h| h == hachage)).map(|(m, _)| m.as_str())
    }
}

/// Sépare `nom_hachage6` en `(nom, Some(hachage))` ; une classe sans hachage
/// (globale, `Bloc__element`) donne `(classe, None)`.
pub fn decouper_classe(c: &str) -> (&str, Option<&str>) {
    let n = c.len();
    if n > 7 && c.is_char_boundary(n - 7) && c.is_char_boundary(n - 6) && c.as_bytes()[n - 7] == b'_' && c[n - 6..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        (&c[..n - 7], Some(&c[n - 6..]))
    } else {
        (c, None)
    }
}

/// Ce qui est à dire de l'appariement d'une ancre.
#[derive(Clone, Debug, PartialEq)]
pub enum Diagnostic {
    Ambigu { prefixe: String, hachages: Vec<String> },
    HachageChange { selecteur: String },
    NomDisparu { selecteur: String },
    ModuleInconnu { module: String },
    ModuleSansSignature { module: String },
    Introuvable { repere: String },
}

impl Diagnostic {
    pub fn message(&self) -> String {
        match self {
            Diagnostic::Ambigu { prefixe, hachages } => format!("préfixe ambigu : « {prefixe} » porte {} hachages ({}) ; préciser avec @module", hachages.len(), hachages.join(", ")),
            Diagnostic::HachageChange { selecteur } => format!("hachage changé : « {selecteur} » ne trouve rien avec le hachage du module, mais le préfixe seul trouve ; mettre la table à jour"),
            Diagnostic::NomDisparu { selecteur } => format!("nom disparu : « {selecteur} » ne trouve plus rien, même sans hachage"),
            Diagnostic::ModuleInconnu { module } => format!("module « {module} » absent de modules.toml"),
            Diagnostic::ModuleSansSignature { module } => format!("module « {module} » : sa classe signature n'est pas dans ce relevé"),
            Diagnostic::Introuvable { repere } => format!("repère « {repere} » introuvable dans le relevé"),
        }
    }
}

/// Nœuds trouvés (positions dans le relevé, ordre du document) et remarques.
#[derive(Clone, Debug, Default)]
pub struct Resolution {
    pub noeuds: Vec<usize>,
    pub diagnostics: Vec<Diagnostic>,
}

// ---------------------------------------------------------------- attributs

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Present,
    Egal,
    Debut,
    Contient,
}

#[derive(Clone, Debug, PartialEq)]
struct Attr {
    cle: String,
    op: Op,
    val: String,
}

fn analyser_attr(src: &str) -> Result<Attr, String> {
    for (sep, op) in [("^=", Op::Debut), ("*=", Op::Contient), ("=", Op::Egal)] {
        if let Some((k, v)) = src.split_once(sep) {
            return Ok(Attr { cle: k.trim().to_string(), op, val: v.trim().trim_matches(['"', '\'']).to_string() });
        }
    }
    if src.trim().is_empty() {
        return Err("attribut vide entre crochets".into());
    }
    Ok(Attr { cle: src.trim().to_string(), op: Op::Present, val: String::new() })
}

/// Valeur d'un attribut de sélection : `r` rôle, `t` balise, `nom` libellé
/// d'un nœud d'accessibilité, sinon un attribut du relevé.
fn valeur_attr(n: &Noeud, cle: &str) -> Option<String> {
    match cle {
        "r" => n.r.clone(),
        "t" => Some(n.t.clone()),
        "nom" => n.nom_accessible().map(str::to_string),
        _ => n.a.get(cle).cloned(),
    }
}

fn attr_ok(n: &Noeud, a: &Attr) -> bool {
    match (valeur_attr(n, &a.cle), &a.op) {
        (None, _) => false,
        (Some(_), Op::Present) => true,
        (Some(v), Op::Egal) => v == a.val,
        (Some(v), Op::Debut) => v.starts_with(&a.val),
        (Some(v), Op::Contient) => v.contains(&a.val),
    }
}

/// Coupe sur les blancs hors crochets et hors parenthèses.
fn jetons(src: &str) -> Vec<String> {
    let (mut out, mut cur, mut prof) = (vec![], String::new(), 0i32);
    for ch in src.chars() {
        match ch {
            '[' | '(' => prof += 1,
            ']' | ')' => prof -= 1,
            _ => {}
        }
        if ch.is_whitespace() && prof <= 0 {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ------------------------------------------------------------ côté client

#[derive(Clone, Debug, PartialEq)]
enum ClasseSel {
    Prefixe(String),
    Joker(String),
    Complete(String),
}

#[derive(Clone, Debug, PartialEq)]
struct Etape {
    enfant_direct: bool,
    balise: Option<String>,
    classes: Vec<ClasseSel>,
    module: Option<String>,
    attrs: Vec<Attr>,
    rang: Option<usize>,
    /// `:dernier` : le dernier parmi les frères qui vérifient l'étape.
    dernier: bool,
    forme: Option<(String, usize)>,
}

/// Sélecteur côté client officiel.
#[derive(Clone, Debug, PartialEq)]
pub struct SelecteurClient {
    source: String,
    etapes: Vec<Etape>,
}

fn analyser_etape(jeton: &str, enfant_direct: bool) -> Result<Etape, String> {
    let mut e = Etape { enfant_direct, balise: None, classes: vec![], module: None, attrs: vec![], rang: None, dernier: false, forme: None };
    let cs: Vec<char> = jeton.chars().collect();
    let mut i = 0;
    let lire = |i: &mut usize| {
        let debut = *i;
        while *i < cs.len() && !matches!(cs[*i], '.' | '@' | '[' | ':') {
            *i += 1;
        }
        cs[debut..*i].iter().collect::<String>()
    };
    if i < cs.len() && !matches!(cs[i], '.' | '@' | '[' | ':') {
        e.balise = Some(lire(&mut i));
    }
    while i < cs.len() {
        let marque = cs[i];
        i += 1;
        match marque {
            '.' => {
                let t = lire(&mut i);
                if t.is_empty() {
                    return Err(format!("« {jeton} » : classe vide après le point"));
                }
                e.classes.push(if let Some(c) = t.strip_prefix('#') {
                    ClasseSel::Complete(c.to_string())
                } else if let Some(p) = t.strip_suffix('*') {
                    ClasseSel::Joker(p.to_string())
                } else {
                    ClasseSel::Prefixe(t)
                });
            }
            '@' => {
                let t = lire(&mut i);
                if t.is_empty() {
                    return Err(format!("« {jeton} » : module vide après @"));
                }
                e.module = Some(t);
            }
            '[' => {
                let debut = i;
                while i < cs.len() && cs[i] != ']' {
                    i += 1;
                }
                if i >= cs.len() {
                    return Err(format!("« {jeton} » : crochet non fermé"));
                }
                let src: String = cs[debut..i].iter().collect();
                i += 1;
                e.attrs.push(analyser_attr(&src).map_err(|m| format!("« {jeton} » : {m}"))?);
            }
            ':' => {
                let reste: String = cs[i..].iter().collect();
                if let Some(arg) = reste.strip_prefix("forme(") {
                    let (arg, _) = arg.split_once(')').ok_or_else(|| format!("« {jeton} » : parenthèse non fermée"))?;
                    let (t, n) = arg.split_once(',').ok_or_else(|| format!("« {jeton} » : forme(type, n) attendu"))?;
                    let n = n.trim().parse::<usize>().map_err(|_| format!("« {jeton} » : rang de forme illisible"))?;
                    e.forme = Some((t.trim().to_string(), n));
                    i = cs.len();
                } else {
                    let t = lire(&mut i);
                    if t.trim() == "dernier" {
                        e.dernier = true;
                    } else {
                        e.rang = Some(t.trim().parse::<usize>().map_err(|_| format!("« {jeton} » : rang illisible après « : » (attendu : un nombre ou « dernier »)"))?);
                    }
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(e)
}

impl SelecteurClient {
    pub fn analyser(src: &str) -> Result<SelecteurClient, String> {
        let mut etapes = vec![];
        let mut enfant = false;
        for j in jetons(src) {
            if j == ">" {
                if etapes.is_empty() || enfant {
                    return Err(format!("« {src} » : « > » mal placé"));
                }
                enfant = true;
                continue;
            }
            etapes.push(analyser_etape(&j, enfant)?);
            enfant = false;
        }
        if etapes.is_empty() || enfant {
            return Err(format!("« {src} » : sélecteur vide ou incomplet"));
        }
        if etapes.iter().any(|e| e.rang.is_some() && e.dernier) {
            return Err(format!("« {src} » : un rang et « :dernier » dans la même étape"));
        }
        if etapes[..etapes.len() - 1].iter().any(|e| e.forme.is_some()) {
            return Err(format!("« {src} » : :forme(...) n'est permis qu'à la dernière étape"));
        }
        Ok(SelecteurClient { source: src.trim().to_string(), etapes })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Le sélecteur dépend-il d'un hachage (module ou classe complète) ?
    fn utilise_hachage(&self) -> bool {
        self.etapes.iter().any(|e| e.module.is_some() || e.classes.iter().any(|c| matches!(c, ClasseSel::Complete(_))))
    }

    /// Nœuds d'une règle `[[ignorer]]`. Comme `resoudre`, sauf qu'une règle dont un module est
    /// absent du relevé (inconnu de `modules.toml`, ou sans sa classe signature ici) n'ignore rien :
    /// pas de correspondance souple, qui effacerait un sous-arbre sans le dire.
    pub fn resoudre_ignore(&self, rel: &Releve, hach: &Hachages) -> Resolution {
        for m in self.etapes.iter().filter_map(|e| e.module.as_deref()) {
            match hach.de(m) {
                None => return Resolution { noeuds: vec![], diagnostics: vec![Diagnostic::ModuleInconnu { module: m.to_string() }] },
                Some([]) => return Resolution { noeuds: vec![], diagnostics: vec![Diagnostic::ModuleSansSignature { module: m.to_string() }] },
                Some(_) => {}
            }
        }
        self.resoudre(rel, hach)
    }

    /// Trouve les nœuds, avec les diagnostics de hachage (voir `Diagnostic`).
    pub fn resoudre(&self, rel: &Releve, hach: &Hachages) -> Resolution {
        let mut diagnostics = vec![];
        for e in &self.etapes {
            if let Some(m) = &e.module {
                match hach.de(m) {
                    None => diagnostics.push(Diagnostic::ModuleInconnu { module: m.clone() }),
                    Some([]) => diagnostics.push(Diagnostic::ModuleSansSignature { module: m.clone() }),
                    Some(_) => {}
                }
            }
        }
        if diagnostics.iter().any(|d| matches!(d, Diagnostic::ModuleInconnu { .. })) {
            return Resolution { noeuds: vec![], diagnostics };
        }
        let strict = self.trouver(rel, hach, false);
        if !strict.is_empty() {
            if let Some(derniere) = self.etapes.last() {
                for c in &derniere.classes {
                    if let (ClasseSel::Prefixe(p), None) = (c, &derniere.module) {
                        let mut hs: Vec<String> = vec![];
                        for pos in &strict {
                            for cl in &rel.noeuds[*pos].c {
                                if let (nom, Some(h)) = decouper_classe(cl)
                                    && nom == p
                                    && !hs.iter().any(|x| x == h)
                                {
                                    hs.push(h.to_string());
                                }
                            }
                        }
                        if hs.len() > 1 {
                            diagnostics.push(Diagnostic::Ambigu { prefixe: p.clone(), hachages: hs });
                        }
                    }
                }
            }
            return Resolution { noeuds: strict, diagnostics };
        }
        if self.utilise_hachage() {
            let souple = self.trouver(rel, hach, true);
            if !souple.is_empty() {
                diagnostics.push(Diagnostic::HachageChange { selecteur: self.source.clone() });
                return Resolution { noeuds: souple, diagnostics };
            }
        }
        diagnostics.push(Diagnostic::NomDisparu { selecteur: self.source.clone() });
        Resolution { noeuds: vec![], diagnostics }
    }

    fn trouver(&self, rel: &Releve, hach: &Hachages, ignorer_hash: bool) -> Vec<usize> {
        let derniere = self.etapes.len() - 1;
        let base: Vec<usize> = (0..rel.noeuds.len()).filter(|&p| !rel.noeuds[p].virtuel && self.chaine_ok(rel, hach, p, derniere, ignorer_hash)).collect();
        match &self.etapes[derniere].forme {
            None => base,
            Some((t, n)) => {
                let mut out = vec![];
                for b in base {
                    out.extend(rel.enfants(b).iter().copied().filter(|&c| rel.noeuds[c].virtuel && rel.noeuds[c].t == *t && rel.noeuds[c].k == Some(*n as i64)));
                }
                out
            }
        }
    }

    fn chaine_ok(&self, rel: &Releve, hach: &Hachages, pos: usize, idx: usize, ig: bool) -> bool {
        if !self.etape_ok(rel, hach, idx, pos, ig) {
            return false;
        }
        if self.etapes[idx].rang.is_some() || self.etapes[idx].dernier {
            let freres: Vec<usize> = match rel.parent(pos) {
                Some(p) => rel.enfants(p).to_vec(),
                None => (0..rel.noeuds.len()).filter(|&q| rel.parent(q).is_none()).collect(),
            };
            let valides: Vec<usize> = freres.into_iter().filter(|&f| !rel.noeuds[f].virtuel && self.etape_ok(rel, hach, idx, f, ig)).collect();
            let rang = valides.iter().position(|&f| f == pos);
            if let Some(r) = self.etapes[idx].rang
                && rang != Some(r)
            {
                return false;
            }
            if self.etapes[idx].dernier && rang != valides.len().checked_sub(1) {
                return false;
            }
        }
        if idx == 0 {
            return true;
        }
        if self.etapes[idx].enfant_direct {
            return rel.parent(pos).is_some_and(|p| self.chaine_ok(rel, hach, p, idx - 1, ig));
        }
        rel.ancetres(pos).into_iter().any(|a| self.chaine_ok(rel, hach, a, idx - 1, ig))
    }

    /// Conditions de l'étape, sans le rang.
    fn etape_ok(&self, rel: &Releve, hach: &Hachages, idx: usize, pos: usize, ig: bool) -> bool {
        let e = &self.etapes[idx];
        let n = &rel.noeuds[pos];
        if e.balise.as_ref().is_some_and(|b| *b != n.t) {
            return false;
        }
        if !e.attrs.iter().all(|a| attr_ok(n, a)) {
            return false;
        }
        let hashes: Option<&[String]> = match (&e.module, ig) {
            (Some(m), false) => Some(hach.de(m).unwrap_or(&[])),
            _ => None,
        };
        // Sans le hachage du module, on écarte pourtant les classes qui portent celui d'un autre module connu.
        let autre_module = |h: Option<&str>| e.module.as_deref().zip(h).is_some_and(|(m, h)| hach.module_de(h).is_some_and(|mm| mm != m));
        let hash_ok = |h: Option<&str>| match (hashes, h) {
            (None, h) => !autre_module(h),
            (Some(l), Some(h)) => l.iter().any(|x| x == h),
            (Some(_), None) => false,
        };
        for c in &e.classes {
            let ok = n.c.iter().any(|cl| {
                let (nom, h) = decouper_classe(cl);
                match c {
                    ClasseSel::Prefixe(p) => nom == p && hash_ok(h),
                    ClasseSel::Joker(p) => nom.starts_with(p.as_str()) && hash_ok(h),
                    ClasseSel::Complete(full) => {
                        if ig {
                            nom == decouper_classe(full).0
                        } else {
                            cl == full
                        }
                    }
                }
            });
            if !ok {
                return false;
            }
        }
        if e.classes.is_empty()
            && let Some(l) = hashes
        {
            return n.c.iter().any(|cl| decouper_classe(cl).1.is_some_and(|h| l.iter().any(|x| x == h)));
        }
        true
    }
}

// ----------------------------------------------------------- côté Ferrocord

const FORMES: &[&str] = &["rect", "texte", "icone", "image", "cercle", "trait", "chemin", "maillage"];

/// Un test sur un attribut d'un repère : `(clé, opérateur, valeur)`, l'opérateur valant
/// `""` (présent), `"="`, `"^="` ou `"*="`.
pub type Test = (String, String, String);

/// Repère côté Ferrocord.
#[derive(Clone, Debug, PartialEq)]
pub enum Repere {
    /// `etats` : filtres entre crochets (`[choisi]`) ; `dans` : le repère qui le contient (`@portee`).
    Sonde { nom: String, rang: Option<i64>, etats: Vec<Test>, dans: Option<Box<Repere>> },
    A11y { attrs: Vec<(String, String)>, tests: Vec<Test>, rang: Option<i64>, role: String },
    Forme { type_forme: String, portee: Box<Repere>, n: usize },
}

/// Lit une suite de `[test]` collés ; `src` sert aux messages d'erreur.
fn lire_tests(mut reste: &str, src: &str) -> Result<Vec<Test>, String> {
    let mut tests = vec![];
    while let Some(r2) = reste.strip_prefix('[') {
        let (a, suite) = r2.split_once(']').ok_or_else(|| format!("« {src} » : crochet non fermé"))?;
        let at = analyser_attr(a).map_err(|m| format!("« {src} » : {m}"))?;
        tests.push((at.cle, texte_op(&at.op).to_string(), at.val));
        reste = suite;
    }
    if !reste.is_empty() {
        return Err(format!("« {src} » : reste illisible « {reste} »"));
    }
    Ok(tests)
}

fn texte_op(op: &Op) -> &'static str {
    match op {
        Op::Present => "",
        Op::Egal => "=",
        Op::Debut => "^=",
        Op::Contient => "*=",
    }
}

fn op_de_texte(o: &str) -> Op {
    match o {
        "" => Op::Present,
        "=" => Op::Egal,
        "^=" => Op::Debut,
        _ => Op::Contient,
    }
}

/// Sépare un rang final `#k` (négatif : depuis la fin) d'un début de repère.
fn rang_final<'a>(r: &'a str, src: &str) -> Result<(&'a str, Option<i64>), String> {
    match r.rsplit_once('#') {
        Some((t, k)) if !k.contains(']') => Ok((t, Some(k.trim().parse::<i64>().map_err(|_| format!("« {src} » : rang illisible"))?))),
        _ => Ok((r, None)),
    }
}

/// Un test d'état ou d'attribut sur un repère de Ferrocord. Un état seul (`[choisi]`) est vrai
/// quand le repère le porte avec une valeur autre que « false ».
fn test_repere_ok(n: &Noeud, (cle, op, val): &Test) -> bool {
    if op.is_empty() {
        return n.a.get(cle).is_some_and(|v| v != "false" && !v.is_empty());
    }
    attr_ok(n, &Attr { cle: cle.clone(), op: op_de_texte(op), val: val.clone() })
}

/// Choisit parmi des repères de même nom, dans l'ordre de l'export : `#k` lit le rang donné par
/// le site, `#-1` la dernière instance.
fn choisir_rang(rel: &Releve, mut m: Vec<usize>, rang: Option<i64>) -> Vec<usize> {
    match rang {
        None => m,
        Some(k) if k >= 0 => {
            m.retain(|&p| rel.noeuds[p].k == Some(k));
            m
        }
        Some(k) => {
            let i = m.len() as i64 + k;
            if i >= 0 { vec![m[i as usize]] } else { vec![] }
        }
    }
}

impl Repere {
    pub fn analyser(src: &str) -> Result<Repere, String> {
        let s = src.trim();
        if let Some(r) = s.strip_prefix("sonde:") {
            // `@portee` : le premier « @ » hors crochets sépare le repère de celui qui le contient.
            let mut prof = 0i32;
            let arobase = r.char_indices().find(|(_, c)| {
                match c {
                    '[' => prof += 1,
                    ']' => prof -= 1,
                    _ => {}
                }
                *c == '@' && prof <= 0
            });
            let (tete, portee) = match arobase {
                Some((i, _)) => (&r[..i], Some(&r[i + 1..])),
                None => (r, None),
            };
            let (tete, rang) = rang_final(tete, src)?;
            let (nom, reste) = match tete.find('[') {
                Some(i) => (&tete[..i], &tete[i..]),
                None => (tete, ""),
            };
            if nom.trim().is_empty() {
                return Err(format!("« {src} » : nom de sonde vide"));
            }
            let etats = lire_tests(reste, src)?;
            let dans = match portee {
                None => None,
                Some(p) => {
                    if p.trim().is_empty() {
                        return Err(format!("« {src} » : portée vide après « @ »"));
                    }
                    let p = Repere::analyser(p)?;
                    if matches!(p, Repere::Forme { .. }) {
                        return Err(format!("« {src} » : la portée d'un repère est une sonde ou un nœud a11y, pas une forme"));
                    }
                    Some(Box::new(p))
                }
            };
            return Ok(Repere::Sonde { nom: nom.trim().to_string(), rang, etats, dans });
        }
        if let Some(r) = s.strip_prefix("a11y:") {
            let (tete, rang) = rang_final(r, src)?;
            let (role, reste) = match tete.find('[') {
                Some(i) => (&tete[..i], &tete[i..]),
                None => (tete, ""),
            };
            let tests = lire_tests(reste, src)?;
            return Ok(Repere::A11y { attrs: vec![], tests, rang, role: role.trim().to_string() });
        }
        let s2 = s.strip_prefix("forme:").unwrap_or(s);
        if let Some((t, portee)) = s2.split_once('@') {
            let t = t.trim();
            if !FORMES.contains(&t) {
                return Err(format!("« {src} » : type de forme « {t} » inconnu (attendu : {})", FORMES.join(", ")));
            }
            let (portee, n) = match portee.rsplit_once(':') {
                Some((p, k)) if !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) => (p, k.parse::<usize>().unwrap_or(0)),
                _ => (portee, 0),
            };
            let portee = Repere::analyser(portee)?;
            if matches!(portee, Repere::Forme { .. }) {
                return Err(format!("« {src} » : la portée d'une forme est une sonde ou un nœud a11y"));
            }
            return Ok(Repere::Forme { type_forme: t.to_string(), portee: Box::new(portee), n });
        }
        Err(format!("« {src} » : repère illisible (attendu sonde:…, a11y:…, forme:type@… ou type@…)"))
    }

    pub fn resoudre(&self, rel: &Releve) -> Resolution {
        let noeuds = self.trouver(rel);
        let diagnostics = if noeuds.is_empty() { vec![Diagnostic::Introuvable { repere: self.texte() }] } else { vec![] };
        Resolution { noeuds, diagnostics }
    }

    pub fn texte(&self) -> String {
        let crochets = |tests: &[Test]| tests.iter().map(|(k, o, v)| format!("[{k}{o}{v}]")).collect::<String>();
        let rang_txt = |rang: &Option<i64>| rang.map(|k| format!("#{k}")).unwrap_or_default();
        match self {
            Repere::Sonde { nom, rang, etats, dans } => format!("sonde:{nom}{}{}{}", crochets(etats), rang_txt(rang), dans.as_ref().map(|p| format!("@{}", p.texte())).unwrap_or_default()),
            Repere::A11y { role, tests, rang, .. } => format!("a11y:{role}{}{}", crochets(tests), rang_txt(rang)),
            Repere::Forme { type_forme, portee, n } => format!("{type_forme}@{}:{n}", portee.texte()),
        }
    }

    fn trouver(&self, rel: &Releve) -> Vec<usize> {
        match self {
            Repere::Sonde { nom, rang, etats, dans } => {
                let ok = |p: usize| {
                    let n = &rel.noeuds[p];
                    n.t == "sonde" && n.c.iter().any(|c| c == nom) && etats.iter().all(|t| test_repere_ok(n, t))
                };
                match dans {
                    None => choisir_rang(rel, (0..rel.noeuds.len()).filter(|&p| ok(p)).collect(), *rang),
                    Some(portee) => {
                        // Le rang se lit dans chaque portée : `#-1` est la dernière instance de chacune.
                        let mut out: Vec<usize> = portee.trouver(rel).into_iter().flat_map(|scope| choisir_rang(rel, rel.descendants(scope).into_iter().filter(|&p| ok(p)).collect(), *rang)).collect();
                        out.sort_unstable();
                        out.dedup();
                        out
                    }
                }
            }
            Repere::A11y { role, tests, rang, .. } => {
                let m = (0..rel.noeuds.len())
                    .filter(|&p| {
                        let n = &rel.noeuds[p];
                        n.t == "a11y"
                            && (role.is_empty() || n.r.as_deref() == Some(role.as_str()))
                            && tests.iter().all(|(k, o, v)| attr_ok(n, &Attr { cle: k.clone(), op: op_de_texte(o), val: v.clone() }))
                    })
                    .collect();
                choisir_rang(rel, m, *rang)
            }
            Repere::Forme { type_forme, portee, n } => {
                let mut out = vec![];
                for scope in portee.trouver(rel) {
                    let formes: Vec<usize> = rel.descendants(scope).into_iter().filter(|&d| rel.noeuds[d].t == *type_forme).collect();
                    if let Some(f) = formes.get(*n) {
                        out.push(*f);
                    }
                }
                out.sort_unstable();
                out.dedup();
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banc::format::Meta;

    fn modules() -> Modules {
        Modules { signatures: BTreeMap::from([("msg".to_string(), "foomsg".to_string()), ("nav".to_string(), "foonav".to_string())]) }
    }

    /// Deux composants qui ont chacun une classe `item` avec un hachage différent.
    fn releve() -> Releve {
        Releve::nouveau(
            Meta::default(),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 100.0, 100.0),
                Noeud::nouveau(1, 0, "div", 0.0, 0.0, 50.0, 100.0).classes(&["foonav_nav111", "wrap_nav111"]),
                Noeud::nouveau(2, 1, "div", 0.0, 0.0, 50.0, 20.0).classes(&["item_nav111"]),
                Noeud::nouveau(3, 1, "div", 0.0, 20.0, 50.0, 20.0).classes(&["item_nav111"]),
                Noeud::nouveau(4, 0, "div", 50.0, 0.0, 50.0, 100.0).classes(&["foomsg_msg222"]),
                Noeud::nouveau(5, 4, "div", 50.0, 0.0, 50.0, 30.0).classes(&["item_msg222", "Bloc__element"]),
                Noeud::nouveau(6, 4, "svg", 50.0, 30.0, 10.0, 10.0).attr("viewBox", "0 0 1 1").classes(&["icone_msg222"]),
            ],
        )
    }

    #[test]
    fn classe_coupee_en_nom_et_hachage() {
        assert_eq!(decouper_classe("item_ab12cd"), ("item", Some("ab12cd")));
        assert_eq!(decouper_classe("a_b_ab-2c_"), ("a_b", Some("ab-2c_")));
        assert_eq!(decouper_classe("Bloc__element"), ("Bloc__element", None));
        assert_eq!(decouper_classe("theme-sombre"), ("theme-sombre", None));
    }

    #[test]
    fn prefixe_ambigu_signale_puis_leve_par_module() {
        let r = releve();
        let h = Hachages::retrouver(&r, &modules());
        let seul = SelecteurClient::analyser("div.item").unwrap().resoudre(&r, &h);
        assert_eq!(seul.noeuds, vec![2, 3, 5]);
        assert!(matches!(&seul.diagnostics[..], [Diagnostic::Ambigu { prefixe, hachages }] if prefixe == "item" && hachages.len() == 2), "{:?}", seul.diagnostics);
        let nav = SelecteurClient::analyser("div.item@nav").unwrap().resoudre(&r, &h);
        assert_eq!(nav.noeuds, vec![2, 3]);
        assert!(nav.diagnostics.is_empty());
        let msg = SelecteurClient::analyser(".item@msg").unwrap().resoudre(&r, &h);
        assert_eq!(msg.noeuds, vec![5]);
    }

    #[test]
    fn hachage_change_et_nom_disparu() {
        let mut r = releve();
        // Le composant a été re-haché, sauf la classe signature qui garde le sien.
        r.noeuds[5].c = vec!["item_zz9999".into()];
        let h = Hachages::retrouver(&r, &modules());
        let res = SelecteurClient::analyser(".item@msg").unwrap().resoudre(&r, &h);
        assert_eq!(res.noeuds, vec![5], "le préfixe seul retrouve le nœud");
        assert!(res.diagnostics.iter().any(|d| matches!(d, Diagnostic::HachageChange { .. })), "{:?}", res.diagnostics);
        assert!(res.diagnostics[0].message().contains("hachage changé"));
        let perdu = SelecteurClient::analyser(".disparu@msg").unwrap().resoudre(&r, &h);
        assert!(perdu.noeuds.is_empty());
        assert!(perdu.diagnostics.iter().any(|d| matches!(d, Diagnostic::NomDisparu { .. })));
        assert!(perdu.diagnostics.last().unwrap().message().contains("nom disparu"));
    }

    #[test]
    fn classe_complete_chaine_rang_et_attributs() {
        let r = releve();
        let h = Hachages::retrouver(&r, &modules());
        let complete = SelecteurClient::analyser(".#item_msg222").unwrap().resoudre(&r, &h);
        assert_eq!(complete.noeuds, vec![5]);
        let enfant = SelecteurClient::analyser("body > div.foonav@nav > .item:1").unwrap().resoudre(&r, &h);
        assert_eq!(enfant.noeuds, vec![3]);
        let desc = SelecteurClient::analyser("body .item@nav").unwrap().resoudre(&r, &h);
        assert_eq!(desc.noeuds, vec![2, 3]);
        let svg = SelecteurClient::analyser("[t=svg][viewBox^=0]").unwrap().resoudre(&r, &h);
        assert_eq!(svg.noeuds, vec![6]);
        let joker = SelecteurClient::analyser(".fooms*").unwrap().resoudre(&r, &h);
        assert_eq!(joker.noeuds, vec![4]);
        assert!(SelecteurClient::analyser("div > > x").is_err());
        assert!(SelecteurClient::analyser("div[").is_err());
    }

    #[test]
    fn module_inconnu_et_forme_interne() {
        let r = releve();
        let h = Hachages::retrouver(&r, &modules());
        let inconnu = SelecteurClient::analyser(".item@nulpart").unwrap().resoudre(&r, &h);
        assert!(inconnu.noeuds.is_empty());
        assert!(matches!(inconnu.diagnostics[0], Diagnostic::ModuleInconnu { .. }));

        let mut svg = Noeud::nouveau(1, 0, "svg", 0.0, 0.0, 32.0, 32.0).classes(&["av_ab12cd"]);
        svg.g = vec![
            crate::banc::format::Forme { t: "rect".into(), x: 0.0, y: 0.0, w: 0.0, h: 0.0, ..Default::default() },
            crate::banc::format::Forme { t: "rect".into(), x: 22.0, y: 22.0, w: 10.0, h: 10.0, ..Default::default() },
        ];
        let r = Releve::nouveau(Meta::default(), vec![Noeud::nouveau(0, -1, "body", 0.0, 0.0, 99.0, 99.0), svg]);
        let res = SelecteurClient::analyser("svg.av:forme(rect, 0)").unwrap().resoudre(&r, &Hachages::default());
        assert_eq!(res.noeuds.len(), 1);
        assert_eq!(r.noeuds[res.noeuds[0]].w, 10.0, "la forme 0 × 0 ne compte pas");
        assert!(SelecteurClient::analyser("svg:forme(rect,1) > div").is_err());
    }

    fn releve_ferrocord() -> Releve {
        Releve::nouveau(
            Meta::default(),
            vec![
                Noeud::nouveau(1, -1, "sonde", 0.0, 0.0, 100.0, 100.0).classes(&["panneau.carte"]),
                Noeud::nouveau(2, 1, "rect", 0.0, 0.0, 100.0, 100.0),
                Noeud::nouveau(3, 1, "sonde", 0.0, 0.0, 100.0, 20.0).classes(&["salons.ligne"]).rang(0),
                Noeud::nouveau(4, 3, "texte", 4.0, 2.0, 30.0, 16.0),
                Noeud::nouveau(5, 1, "sonde", 0.0, 20.0, 100.0, 20.0).classes(&["salons.ligne"]).rang(1),
                Noeud::nouveau(6, 5, "texte", 4.0, 22.0, 30.0, 16.0),
                Noeud::nouveau(7, 5, "texte", 40.0, 22.0, 30.0, 16.0),
                Noeud::nouveau(8, -1, "a11y", 0.0, 0.0, 10.0, 10.0).attr("nom", "Amis en ligne"),
            ],
        )
    }

    #[test]
    fn reperes_ferrocord() {
        let r = releve_ferrocord();
        let res = |s: &str| Repere::analyser(s).unwrap().resoudre(&r).noeuds;
        assert_eq!(res("sonde:salons.ligne"), vec![2, 4]);
        assert_eq!(res("sonde:salons.ligne#1"), vec![4]);
        assert_eq!(res("forme:rect@sonde:panneau.carte"), vec![1]);
        assert_eq!(res("texte@sonde:salons.ligne:1"), vec![6], "seconde forme texte de la seule ligne qui en a deux");
        assert_eq!(res("texte@sonde:salons.ligne"), vec![3, 5]);
        assert!(Repere::analyser("a11y:[nom^=Amis]").unwrap().resoudre(&r).noeuds == vec![7]);
        let absent = Repere::analyser("sonde:nulle.part").unwrap().resoudre(&r);
        assert!(absent.noeuds.is_empty() && matches!(absent.diagnostics[0], Diagnostic::Introuvable { .. }));
        assert!(Repere::analyser("machin:x").is_err());
        assert!(Repere::analyser("rond@sonde:x").is_err());
    }

    /// Une liste de trois lignes (la seconde choisie, la troisième en danger), chacune avec
    /// un avatar ; la première a aussi deux icônes ; un avatar traîne hors de toute ligne.
    fn releve_etats() -> Releve {
        let s = |i: i64, p: i64, nom: &str, k: i64| Noeud::nouveau(i, p, "sonde", 0.0, 0.0, 10.0, 10.0).classes(&[nom]).rang(k);
        Releve::nouveau(
            Meta::default(),
            vec![
                s(1, -1, "mp.liste", 0),
                s(2, 1, "mp.ligne", 0),
                s(3, 2, "avatar", 0),
                s(4, 2, "icone", 0),
                s(5, 1, "mp.ligne", 1).attr("choisi", "true"),
                s(6, 5, "avatar", 1),
                s(7, 1, "mp.ligne", 2).attr("danger", "true"),
                s(8, 7, "avatar", 2),
                s(9, 1, "avatar", 3),
                s(10, 2, "icone", 1),
                Noeud::nouveau(11, 3, "rect", 0.0, 0.0, 4.0, 4.0),
            ],
        )
    }

    #[test]
    fn reperes_ferrocord_filtre_d_etat_et_dernier() {
        let r = releve_etats();
        let res = |s: &str| Repere::analyser(s).unwrap_or_else(|e| panic!("{s} : {e}")).resoudre(&r).noeuds;
        // Positions : i - 1 (les nœuds sont dans l'ordre des identifiants).
        assert_eq!(res("sonde:mp.ligne"), vec![1, 4, 6]);
        assert_eq!(res("sonde:mp.ligne[choisi]"), vec![4]);
        assert_eq!(res("sonde:mp.ligne[choisi]#1"), vec![4], "filtre et rang se composent");
        assert!(res("sonde:mp.ligne[choisi]#0").is_empty());
        assert_eq!(res("sonde:mp.ligne[danger]"), vec![6]);
        assert!(res("sonde:mp.ligne[choisi][danger]").is_empty(), "tous les filtres doivent être vrais");
        assert_eq!(res("sonde:mp.ligne#-1"), vec![6], "dernière instance");
        assert_eq!(res("sonde:mp.ligne#-2"), vec![4]);
        assert_eq!(res("sonde:mp.ligne[choisi]#-1"), vec![4], "la dernière parmi les choisies");
        assert!(res("sonde:mp.ligne#-9").is_empty());
        let texte = Repere::analyser("sonde:avatar#1@sonde:mp.ligne[choisi]#2").unwrap().texte();
        assert_eq!(texte, "sonde:avatar#1@sonde:mp.ligne[choisi]#2");
        assert!(Repere::analyser("sonde:x[choisi").is_err());
        assert!(Repere::analyser("sonde:x[]").is_err());
    }

    #[test]
    fn reperes_ferrocord_dans_un_repere() {
        let r = releve_etats();
        let res = |s: &str| Repere::analyser(s).unwrap_or_else(|e| panic!("{s} : {e}")).resoudre(&r).noeuds;
        assert_eq!(res("sonde:avatar"), vec![2, 5, 7, 8]);
        assert_eq!(res("sonde:avatar@sonde:mp.ligne"), vec![2, 5, 7], "l'avatar hors de toute ligne n'en est pas");
        assert_eq!(res("sonde:avatar@sonde:mp.ligne[choisi]"), vec![5]);
        assert_eq!(res("sonde:avatar#2@sonde:mp.ligne"), vec![7], "rang du repère intérieur");
        assert_eq!(res("sonde:avatar#1@sonde:mp.ligne#1"), vec![5], "rang des deux côtés");
        assert!(res("sonde:avatar#0@sonde:mp.ligne#1").is_empty());
        assert_eq!(res("sonde:icone@sonde:mp.ligne#0"), vec![3, 9]);
        assert_eq!(res("sonde:icone#-1@sonde:mp.ligne#0"), vec![9], "la dernière icône de la ligne");
        assert_eq!(res("sonde:avatar#-1@sonde:mp.ligne"), vec![2, 5, 7], "la dernière de chaque ligne");
        assert_eq!(res("rect@sonde:avatar@sonde:mp.ligne"), vec![10], "une forme dans un repère dans un repère");
        assert!(Repere::analyser("sonde:x@").is_err());
        assert!(Repere::analyser("sonde:@sonde:y").is_err());
        assert!(Repere::analyser("sonde:x@rect@sonde:y").is_err(), "une forme n'est pas une portée");
    }

    #[test]
    fn dernier_frere_cote_client() {
        let r = releve();
        let h = Hachages::retrouver(&r, &modules());
        let res = |s: &str| SelecteurClient::analyser(s).unwrap_or_else(|e| panic!("{s} : {e}")).resoudre(&r, &h).noeuds;
        assert_eq!(res("div.item@nav:dernier"), vec![3]);
        assert_eq!(res("body > div.foonav@nav > .item:dernier"), vec![3]);
        assert_eq!(res(".item:dernier"), vec![3, 5], "le dernier de chaque parent");
        assert_eq!(res("div.item@nav:dernier"), res("div.item@nav:1"));
        assert!(SelecteurClient::analyser(".item:dernier:forme(rect, 0)").is_ok());
        assert!(SelecteurClient::analyser(".item:dernierr").is_err());
    }

    #[test]
    fn ignore_dont_le_module_est_absent_n_ignore_rien() {
        let r = releve();
        let h = Hachages::retrouver(&r, &Modules { signatures: BTreeMap::from([("nav".to_string(), "foonav".to_string()), ("fantome".to_string(), "foofantome".to_string())]) });
        // Même nom que la classe `item` du relevé, mais le module `fantome` n'a pas sa signature ici.
        let sel = SelecteurClient::analyser(".item@fantome").unwrap();
        let souple = sel.resoudre(&r, &h);
        assert_eq!(souple.noeuds, vec![5], "pour une ancre, le repli souple reste (hors classes d'un autre module connu)");
        let ignore = sel.resoudre_ignore(&r, &h);
        assert!(ignore.noeuds.is_empty(), "pour un ignoré, aucun repli souple : {:?}", ignore.noeuds);
        assert!(ignore.diagnostics.iter().any(|d| matches!(d, Diagnostic::ModuleSansSignature { .. })), "{:?}", ignore.diagnostics);
        // Un module présent se résout comme avant.
        let bon = SelecteurClient::analyser(".item@nav").unwrap().resoudre_ignore(&r, &h);
        assert_eq!(bon.noeuds, vec![2, 3]);
    }
}
