//! Table d'ancres (`<zone>.toml`), `modules.toml` et suggestion d'ancres.
//!
//! ```toml
//! zone = "salon"
//! origine = "contenu"            # ancre d'origine des positions absolues (facultatif)
//! [[ancre]]
//! nom = "colonne-salons"
//! region = "coque"               # « coque » : positions absolues comparées
//! client = ".colonne@salons"     # sélecteur client (voir `selecteur`)
//! ferrocord = "sonde:salons.colonne"
//! mesures = ["x", "w", "h", "fond", "rayons"]
//! [[ancre]]
//! nom = "ligne-salon"
//! parent = "colonne-salons"
//! liste = true                   # gabarit : médiane par variante
//! client = ".item@salons"
//! ferrocord = "sonde:salons.ligne"
//! variantes = { survol = "survol", ouverte = "aria-selected" }
//! largeur = "imposee"            # ou « contenu » (boîte qui épouse son texte)
//! [[ignorer]]
//! client = ".emoji"
//! ```
//!
//! La clé `discord` est acceptée comme synonyme de `client` (anciennes tables).
//! `origine_client` et `origine_ferrocord` (`[x, y]`) donnent une origine fixe
//! quand aucune ancre d'origine n'est nommée.
//!
//! ## Clés d'ancre
//!
//! - `variantes` : comment reconnaître chaque variante. Une chaîne vaut pour les deux côtés
//!   (un attribut du relevé : `choisi = "aria-current"`). Une table dit chaque côté :
//!   `choisi = { client = "classe:choisie*", ferrocord = "choisi" }`. Un côté non dit prend
//!   le nom de la variante pour clé. Une clé `classe:nom` vise la classe de ce nom (avant le
//!   hachage) ; `classe:debut*` toute classe qui commence par `debut`. Sans déclaration, les états
//!   de l'export de Ferrocord sont reconnus : `survol`, `choisi` (aussi `aria-selected` côté client),
//!   `clavier` (`focus`), `non-lu`, `actif` (`active`), `ouvert`, `muet`, `danger`.
//! - `etat = "menu"` ou `etat = ["menu", "bulle"]` : le ou les états où l'ancre vit. Avec
//!   `banc --comparer --etat menu`, une ancre d'un autre état est laissée de côté (ni mesurée, ni
//!   écart de présence) ; sans `--etat`, toutes les ancres sont comparées.
//! - `voisine = "titre"` : l'ancre sœur dont les mesures `ecart-voisine-x` et `ecart-voisine-y`
//!   donnent l'écart (positif : l'espace entre les deux boîtes ; négatif : elles se recouvrent
//!   sur cet axe). Pour une liste, la voisine est l'instance la plus proche.
//! - `mesures` : voir `mesures` (`pas-x`, `ecart-x`, `vu-w`, `trait`, `texte-sans-couleur`…).

use super::format::{Noeud, Releve};
use super::mesures::{Cote, MESURES};
use super::selecteur::{Hachages, Modules, Repere, SelecteurClient, decouper_classe};
use std::path::Path;
use toml::de::{DeTable, DeValue};

/// Largeur d'une boîte : fixée, au contenu, ou à détecter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Largeur {
    Auto,
    Imposee,
    Contenu,
}

#[derive(Clone, Debug)]
pub struct Ancre {
    pub nom: String,
    pub region: String,
    pub parent: Option<String>,
    pub liste: bool,
    pub client: Option<SelecteurClient>,
    pub ferrocord: Option<Repere>,
    /// Vide : mesures par défaut selon la région.
    pub mesures: Vec<String>,
    /// Variantes déclarées, avec la clé de chaque côté.
    pub variantes: Vec<Variante>,
    pub largeur: Largeur,
    /// États où l'ancre vit (vide : tous).
    pub etats: Vec<String>,
    /// Ancre sœur dont on mesure l'écart.
    pub voisine: Option<String>,
}

/// Une variante déclarée : son nom, et la clé qui la reconnaît de chaque côté.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variante {
    pub nom: String,
    pub client: String,
    pub ferrocord: String,
}

impl Ancre {
    /// `(nom de variante, clé d'état)` pour un côté.
    pub fn variantes_pour(&self, cote: Cote) -> Vec<(String, String)> {
        self.variantes.iter().map(|v| (v.nom.clone(), if cote == Cote::Client { v.client.clone() } else { v.ferrocord.clone() })).collect()
    }

    /// L'ancre vit-elle dans l'un de ces états ? Une ancre sans état vit partout.
    pub fn vit_dans(&self, etats: &[String]) -> bool {
        self.etats.is_empty() || self.etats.iter().any(|e| etats.contains(e))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    pub zone: String,
    pub commande: String,
    pub origine: Option<String>,
    pub origine_client: (f64, f64),
    pub origine_ferrocord: (f64, f64),
    pub ancres: Vec<Ancre>,
    pub ignorer: Vec<SelecteurClient>,
}

fn nombre(v: &DeValue<'_>) -> Option<f64> {
    if let Some(i) = v.as_integer() {
        return i64::from_str_radix(i.as_str(), i.radix()).ok().map(|n| n as f64);
    }
    v.as_float().and_then(|f| f.as_str().replace('_', "").parse::<f64>().ok())
}

fn champ<'a, 'i>(t: &'a DeTable<'i>, nom: &str) -> Option<&'a DeValue<'i>> {
    t.iter().find(|(k, _)| k.get_ref().as_ref() == nom).map(|(_, v)| v.get_ref())
}

fn texte(t: &DeTable<'_>, noms: &[&str]) -> Option<String> {
    noms.iter().find_map(|n| champ(t, n).and_then(|v| v.as_str()).map(str::to_string))
}

fn paire(t: &DeTable<'_>, nom: &str) -> Result<(f64, f64), String> {
    match champ(t, nom) {
        None => Ok((0.0, 0.0)),
        Some(v) => {
            let a = v.as_array().ok_or_else(|| format!("« {nom} » : [x, y] attendu"))?;
            let n: Vec<f64> = a.iter().filter_map(|x| nombre(x.get_ref())).collect();
            if n.len() == 2 { Ok((n[0], n[1])) } else { Err(format!("« {nom} » : [x, y] attendu")) }
        }
    }
}

fn analyser_ancre(t: &DeTable<'_>, rang: usize) -> Result<Ancre, String> {
    let nom = texte(t, &["nom"]).ok_or_else(|| format!("ancre n° {} : « nom » manquant", rang + 1))?;
    let ctx = |m: String| format!("ancre « {nom} » : {m}");
    let client = texte(t, &["client", "discord"]).map(|s| SelecteurClient::analyser(&s)).transpose().map_err(&ctx)?;
    let ferrocord = texte(t, &["ferrocord"]).map(|s| Repere::analyser(&s)).transpose().map_err(&ctx)?;
    let mesures: Vec<String> = match champ(t, "mesures") {
        None => vec![],
        Some(v) => v.as_array().ok_or_else(|| ctx("« mesures » : liste attendue".into()))?.iter().filter_map(|x| x.get_ref().as_str().map(str::to_string)).collect(),
    };
    if let Some(m) = mesures.iter().find(|m| !MESURES.contains(&m.as_str())) {
        return Err(ctx(format!("mesure inconnue « {m} » (connues : {})", MESURES.join(", "))));
    }
    let mut variantes = vec![];
    if let Some(v) = champ(t, "variantes") {
        for (k, v) in v.as_table().ok_or_else(|| ctx("« variantes » : table attendue".into()))?.iter() {
            let nom_v = k.get_ref().as_ref().to_string();
            let (client, ferrocord) = if let Some(s) = v.get_ref().as_str() {
                (s.to_string(), s.to_string())
            } else if let Some(cotes) = v.get_ref().as_table() {
                if let Some((autre, _)) = cotes.iter().find(|(c, _)| !matches!(c.get_ref().as_ref(), "client" | "ferrocord")) {
                    return Err(ctx(format!("« variantes » : « {nom_v} » : côté « {} » inconnu (client, ferrocord)", autre.get_ref())));
                }
                let cote = |nom: &str| -> Result<Option<String>, String> {
                    match champ(cotes, nom) {
                        None => Ok(None),
                        Some(x) => x.as_str().map(|s| Some(s.to_string())).ok_or_else(|| ctx(format!("« variantes » : « {nom_v} » : « {nom} » doit être un texte"))),
                    }
                };
                let (c, f) = (cote("client")?, cote("ferrocord")?);
                if c.is_none() && f.is_none() {
                    return Err(ctx(format!("« variantes » : « {nom_v} » : dire au moins un côté (client, ferrocord)")));
                }
                (c.unwrap_or_else(|| nom_v.clone()), f.unwrap_or_else(|| nom_v.clone()))
            } else {
                return Err(ctx(format!("« variantes » : « {nom_v} » : un texte ou une table {{ client, ferrocord }} est attendu")));
            };
            variantes.push(Variante { nom: nom_v, client, ferrocord });
        }
    }
    let etats: Vec<String> = match champ(t, "etat") {
        None => vec![],
        Some(v) => {
            if let Some(s) = v.as_str() {
                vec![s.to_string()]
            } else {
                let liste = v.as_array().ok_or_else(|| ctx("« etat » : un texte ou une liste de textes attendu".into()))?;
                liste.iter().map(|x| x.get_ref().as_str().map(str::to_string).ok_or_else(|| ctx("« etat » : une liste de textes est attendue".into()))).collect::<Result<_, _>>()?
            }
        }
    };
    let voisine = texte(t, &["voisine"]);
    if voisine.is_none()
        && let Some(m) = mesures.iter().find(|m| m.starts_with("ecart-voisine-"))
    {
        return Err(ctx(format!("la mesure « {m} » demande « voisine = \"nom de l'ancre sœur\" »")));
    }
    let largeur = match texte(t, &["largeur"]).as_deref() {
        None | Some("auto") => Largeur::Auto,
        Some("imposee") | Some("imposée") => Largeur::Imposee,
        Some("contenu") => Largeur::Contenu,
        Some(autre) => return Err(ctx(format!("largeur « {autre} » inconnue (imposee, contenu)"))),
    };
    Ok(Ancre {
        region: texte(t, &["region"]).unwrap_or_default(),
        parent: texte(t, &["parent"]),
        liste: champ(t, "liste").and_then(DeValue::as_bool).unwrap_or(false),
        client,
        ferrocord,
        mesures,
        variantes,
        largeur,
        etats,
        voisine,
        nom,
    })
}

impl Table {
    pub fn lire_texte(src: &str) -> Result<Table, String> {
        let racine = DeTable::parse(src).map_err(|e| format!("table d'ancres illisible : {}", e.message()))?;
        let racine = racine.get_ref();
        let mut table = Table {
            zone: texte(racine, &["zone"]).unwrap_or_default(),
            commande: texte(racine, &["ferrocord"]).unwrap_or_default(),
            origine: texte(racine, &["origine"]),
            origine_client: paire(racine, "origine_client")?,
            origine_ferrocord: paire(racine, "origine_ferrocord")?,
            ..Table::default()
        };
        if let Some(v) = champ(racine, "ancre") {
            for (i, a) in v.as_array().ok_or("« ancre » doit être une liste de tables [[ancre]]")?.iter().enumerate() {
                let t = a.get_ref().as_table().ok_or("[[ancre]] attendue")?;
                let ancre = analyser_ancre(t, i)?;
                if table.ancres.iter().any(|x| x.nom == ancre.nom) {
                    return Err(format!("ancre « {} » en double", ancre.nom));
                }
                table.ancres.push(ancre);
            }
        }
        if let Some(v) = champ(racine, "ignorer") {
            for a in v.as_array().ok_or("« ignorer » doit être une liste de tables [[ignorer]]")?.iter() {
                let t = a.get_ref().as_table().ok_or("[[ignorer]] attendue")?;
                let s = texte(t, &["client", "discord"]).ok_or("[[ignorer]] sans « client »")?;
                table.ignorer.push(SelecteurClient::analyser(&s)?);
            }
        }
        for a in &table.ancres {
            if let Some(p) = &a.parent
                && !table.ancres.iter().any(|x| x.nom == *p)
            {
                return Err(format!("ancre « {} » : parent « {p} » inconnu", a.nom));
            }
        }
        for a in &table.ancres {
            if let Some(v) = &a.voisine
                && !table.ancres.iter().any(|x| x.nom == *v)
            {
                return Err(format!("ancre « {} » : voisine « {v} » inconnue", a.nom));
            }
        }
        if let Some(o) = &table.origine
            && !table.ancres.iter().any(|x| x.nom == *o)
        {
            return Err(format!("origine « {o} » : aucune ancre de ce nom"));
        }
        Ok(table)
    }

    pub fn lire(chemin: &Path) -> Result<Table, String> {
        let s = std::fs::read_to_string(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
        Table::lire_texte(&s).map_err(|e| format!("{} : {e}", chemin.display()))
    }

    pub fn ancre(&self, nom: &str) -> Option<&Ancre> {
        self.ancres.iter().find(|a| a.nom == nom)
    }
}

/// `modules.toml` : `surnom = "classe signature"`.
pub fn lire_modules_texte(src: &str) -> Result<Modules, String> {
    let racine = DeTable::parse(src).map_err(|e| format!("modules illisibles : {}", e.message()))?;
    let mut m = Modules::default();
    for (k, v) in racine.get_ref().iter() {
        let sig = v.get_ref().as_str().ok_or_else(|| format!("module « {} » : texte attendu", k.get_ref()))?;
        m.signatures.insert(k.get_ref().as_ref().to_string(), sig.to_string());
    }
    Ok(m)
}

pub fn lire_modules(chemin: &Path) -> Result<Modules, String> {
    let s = std::fs::read_to_string(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    lire_modules_texte(&s).map_err(|e| format!("{} : {e}", chemin.display()))
}

// ------------------------------------------------------------- suggestion

/// Un nœud du client qui recouvre une sonde de Ferrocord.
#[derive(Clone, Debug)]
pub struct Candidat {
    pub client: usize,
    pub iou: f64,
    pub selecteur: String,
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    /// Repère Ferrocord (`sonde:nom`, `a11y:role[nom=…]`).
    pub repere: String,
    pub ferrocord: usize,
    /// Nombre de nœuds Ferrocord de même repère.
    pub exemplaires: usize,
    pub candidats: Vec<Candidat>,
    /// Nom de l'ancre qui couvre déjà ce repère.
    pub deja: Option<String>,
}

fn iou(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let (ix, iy) = ((a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0), (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1));
    if ix <= 0.0 || iy <= 0.0 {
        return 0.0;
    }
    let inter = ix * iy;
    inter / (a.2 * a.3 + b.2 * b.3 - inter)
}

fn mediane(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Sélecteur proposé pour un nœud du client.
fn selecteur_propose(modules: &Modules, hach: &Hachages, n: &Noeud) -> String {
    let mut s = n.t.clone();
    let hachees = || n.c.iter().map(|c| decouper_classe(c)).filter(|(_, h)| h.is_some());
    // On préfère une classe qui n'est pas la signature d'un module : elle décrit mieux l'élément.
    let choisie = hachees().find(|(nom, _)| !modules.signatures.values().any(|s| s == nom)).or_else(|| hachees().next()).or_else(|| n.c.first().map(|c| decouper_classe(c)));
    match choisie {
        Some((nom, h)) => {
            s.push('.');
            s.push_str(nom);
            if let Some(m) = h.and_then(|h| hach.module_de(h)) {
                s.push('@');
                s.push_str(m);
            }
        }
        None => {
            if let Some(r) = &n.r {
                s.push_str(&format!("[r={r}]"));
            }
        }
    }
    s
}

/// Propose, pour chaque repère de Ferrocord, les nœuds du client qui le
/// recouvrent (recouvrement ≥ `seuil`, trois au plus, du meilleur au moins bon).
///
/// Le calage : les positions sont ramenées à l'origine de chaque côté (ancre
/// d'origine ou origines de la table), puis décalées de la médiane des écarts
/// des ancres de la coque déjà écrites (sinon, pas de décalage).
pub fn suggerer(client: &Releve, ferro: &Releve, table: Option<&Table>, modules: &Modules, seuil: f64) -> Vec<Suggestion> {
    let hach = Hachages::retrouver(client, modules);
    let (mut oc, mut of) = table.map(|t| (t.origine_client, t.origine_ferrocord)).unwrap_or_default();
    let mut decalage = (0.0, 0.0);
    if let Some(t) = table {
        let premier = |a: &str, rel: &Releve, cote_client: bool| {
            let a = t.ancre(a)?;
            let r = if cote_client { a.client.as_ref()?.resoudre(rel, &hach) } else { a.ferrocord.as_ref()?.resoudre(rel) };
            r.noeuds.first().copied()
        };
        if let Some(o) = &t.origine {
            if let Some(p) = premier(o, client, true) {
                oc = (client.noeuds[p].x, client.noeuds[p].y);
            }
            if let Some(p) = premier(o, ferro, false) {
                of = (ferro.noeuds[p].x, ferro.noeuds[p].y);
            }
        }
        let (mut dx, mut dy) = (vec![], vec![]);
        for a in t.ancres.iter().filter(|a| a.region == "coque") {
            if let (Some(c), Some(f)) = (premier(&a.nom, client, true), premier(&a.nom, ferro, false)) {
                dx.push((client.noeuds[c].x - oc.0) - (ferro.noeuds[f].x - of.0));
                dy.push((client.noeuds[c].y - oc.1) - (ferro.noeuds[f].y - of.1));
            }
        }
        decalage = (mediane(dx), mediane(dy));
    }
    // Ancres déjà écrites : repère Ferrocord → nom d'ancre.
    let deja = |repere: &str| table.and_then(|t| t.ancres.iter().find(|a| a.ferrocord.as_ref().is_some_and(|r| r.texte() == repere)).map(|a| a.nom.clone()));
    let mut vus: Vec<String> = vec![];
    let mut out = vec![];
    for (pos, n) in ferro.noeuds.iter().enumerate() {
        let repere = match n.t.as_str() {
            "sonde" => n.c.first().map(|c| format!("sonde:{c}")),
            "a11y" => n.r.as_ref().map(|r| {
                match n.nom_accessible() {
                    Some(nm) => format!("a11y:{r}[nom={nm}]"),
                    None => format!("a11y:{r}"),
                }
            }),
            _ => None,
        };
        let Some(repere) = repere else { continue };
        if n.w <= 0.0 || n.h <= 0.0 {
            continue;
        }
        if vus.contains(&repere) {
            if let Some(s) = out.iter_mut().find(|s: &&mut Suggestion| s.repere == repere) {
                s.exemplaires += 1;
            }
            continue;
        }
        vus.push(repere.clone());
        let boite = (n.x - of.0 + decalage.0, n.y - of.1 + decalage.1, n.w, n.h);
        let mut candidats: Vec<Candidat> = client
            .noeuds
            .iter()
            .enumerate()
            .filter(|(p, c)| c.w > 0.0 && c.h > 0.0 && !c.virtuel && client.style(*p, "visibility").as_deref() != Some("hidden"))
            .filter_map(|(p, c)| {
                let v = iou(boite, (c.x - oc.0, c.y - oc.1, c.w, c.h));
                (v >= seuil).then(|| Candidat { client: p, iou: v, selecteur: selecteur_propose(modules, &hach, c) })
            })
            .collect();
        candidats.sort_by(|a, b| b.iou.total_cmp(&a.iou));
        candidats.truncate(3);
        let d = deja(&repere);
        out.push(Suggestion { repere, ferrocord: pos, exemplaires: 1, candidats, deja: d });
    }
    out
}

/// Texte lisible des suggestions, avec une ébauche d'ancre à copier.
pub fn texte_suggestions(sugg: &[Suggestion], client: &Releve, ferro: &Releve) -> String {
    let mut s = String::new();
    let (mut avec, mut sans) = (0, 0);
    for g in sugg {
        let f = &ferro.noeuds[g.ferrocord];
        s.push_str(&format!("{}  ({}×{} en {},{}){}\n", g.repere, f.w, f.h, f.x, f.y, if g.exemplaires > 1 { format!(", {} exemplaires", g.exemplaires) } else { String::new() }));
        if let Some(a) = &g.deja {
            s.push_str(&format!("  déjà ancré par « {a} »\n"));
        }
        if g.candidats.is_empty() {
            sans += 1;
            s.push_str("  aucun nœud du client ne le recouvre\n");
            continue;
        }
        avec += 1;
        for c in &g.candidats {
            let n = &client.noeuds[c.client];
            s.push_str(&format!("  {:.2}  {}  ({} {}×{} en {},{})  classes : {}\n", c.iou, c.selecteur, n.t, n.w, n.h, n.x, n.y, n.c.join(" ")));
        }
        let nom = g.repere.trim_start_matches("sonde:").replace(['.', ':', '[', ']', '='], "-");
        s.push_str(&format!("  [[ancre]]  nom = \"{nom}\"  client = \"{}\"  ferrocord = \"{}\"\n", g.candidats[0].selecteur, g.repere));
    }
    s.push_str(&format!("\n{avec} repère(s) avec candidat, {sans} sans.\n"));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banc::format::Meta;

    #[test]
    fn table_complete_et_synonyme() {
        let t = Table::lire_texte(
            r#"
zone = "salon"
origine = "col"
[[ancre]]
nom = "col"
region = "coque"
client = ".colonne@nav"
ferrocord = "sonde:salons.colonne"
mesures = ["x", "w", "fond"]
[[ancre]]
nom = "ligne"
parent = "col"
liste = true
discord = ".item@nav"
ferrocord = "sonde:salons.ligne"
variantes = { survol = "survol", ouverte = "aria-selected" }
largeur = "contenu"
[[ignorer]]
client = ".emoji"
"#,
        )
        .unwrap();
        assert_eq!(t.ancres.len(), 2);
        assert!(t.ancres[1].liste && t.ancres[1].client.is_some());
        assert_eq!(t.ancres[1].largeur, Largeur::Contenu);
        assert_eq!(t.ancres[1].variantes.len(), 2);
        assert_eq!(t.ignorer.len(), 1);
    }

    #[test]
    fn table_erreurs_claires() {
        let e = |s: &str| Table::lire_texte(s).unwrap_err();
        assert!(e("[[ancre]]\nnom = \"a\"\nmesures = [\"couleurs\"]").contains("mesure inconnue"));
        assert!(e("[[ancre]]\nnom = \"a\"\nparent = \"z\"").contains("parent « z » inconnu"));
        assert!(e("[[ancre]]\nnom = \"a\"\n[[ancre]]\nnom = \"a\"").contains("en double"));
        assert!(e("[[ancre]]\nnom = \"a\"\nclient = \"div[\"").contains("crochet"));
        assert!(e("zone = ").contains("illisible"));
        assert!(e("origine = \"x\"").contains("origine"));
    }

    #[test]
    fn nouvelles_cles_d_ancre() {
        let t = Table::lire_texte(
            r#"
[[ancre]]
nom = "a"
etat = "menu"
[[ancre]]
nom = "b"
etat = ["menu", "bulle"]
voisine = "a"
mesures = ["ecart-voisine-x", "pas-x", "ecart-x", "vu-w", "trait", "texte-sans-couleur"]
variantes = { ouverte = "aria-expanded", choisi = { client = "classe:choisie*", ferrocord = "choisi" }, survol = { client = "hover" } }
"#,
        )
        .unwrap();
        assert_eq!(t.ancres[0].etats, vec!["menu"]);
        assert_eq!(t.ancres[1].etats, vec!["menu", "bulle"]);
        assert_eq!(t.ancres[1].voisine.as_deref(), Some("a"));
        use crate::banc::mesures::Cote;
        assert_eq!(t.ancres[1].variantes_pour(Cote::Client), vec![("choisi".into(), "classe:choisie*".into()), ("ouverte".into(), "aria-expanded".into()), ("survol".into(), "hover".into())]);
        assert_eq!(
            t.ancres[1].variantes_pour(Cote::Ferrocord),
            vec![("choisi".into(), "choisi".into()), ("ouverte".into(), "aria-expanded".into()), ("survol".into(), "survol".into())],
            "un côté non dit prend le nom de la variante pour clé"
        );
        let e = |s: &str| Table::lire_texte(s).unwrap_err();
        assert!(e("[[ancre]]\nnom = \"a\"\nvoisine = \"z\"").contains("voisine « z » inconnue"));
        assert!(e("[[ancre]]\nnom = \"a\"\nmesures = [\"ecart-voisine-x\"]").contains("voisine"));
        assert!(e("[[ancre]]\nnom = \"a\"\nvariantes = { choisi = 3 }").contains("variantes"));
        assert!(e("[[ancre]]\nnom = \"a\"\nvariantes = { choisi = { cote = \"x\" } }").contains("variantes"));
        assert!(e("[[ancre]]\nnom = \"a\"\netat = 3").contains("etat"));
    }

    #[test]
    fn modules_lus() {
        let m = lire_modules_texte("messages = \"foo\"\nsalons = \"bar\"").unwrap();
        assert_eq!(m.signatures["salons"], "bar");
        assert!(lire_modules_texte("a = 3").is_err());
    }

    #[test]
    fn suggestion_par_recouvrement() {
        let client = Releve::nouveau(
            Meta::default(),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0),
                Noeud::nouveau(1, 0, "nav", 0.0, 0.0, 200.0, 800.0).classes(&["foonav_nav111", "colonne_nav111"]),
                Noeud::nouveau(2, 1, "div", 0.0, 0.0, 200.0, 40.0).classes(&["ligne_nav111"]),
                Noeud::nouveau(3, 0, "main", 200.0, 0.0, 800.0, 800.0).classes(&["centre_zz9999"]),
            ],
        );
        // Ferrocord : la colonne, à 3 points près, et une sonde sans équivalent.
        let ferro = Releve::nouveau(
            Meta::default(),
            vec![
                Noeud::nouveau(1, -1, "sonde", 0.0, 3.0, 200.0, 797.0).classes(&["salons.colonne"]),
                Noeud::nouveau(2, 1, "sonde", 0.0, 3.0, 200.0, 40.0).classes(&["salons.ligne"]).rang(0),
                Noeud::nouveau(3, 1, "sonde", 0.0, 43.0, 200.0, 40.0).classes(&["salons.ligne"]).rang(1),
                Noeud::nouveau(4, -1, "sonde", 500.0, 790.0, 20.0, 10.0).classes(&["pied.minuscule"]),
            ],
        );
        let modules = Modules { signatures: [("nav".to_string(), "foonav".to_string())].into() };
        let s = suggerer(&client, &ferro, None, &modules, 0.6);
        assert_eq!(s.len(), 3, "une suggestion par repère distinct");
        let colonne = s.iter().find(|x| x.repere == "sonde:salons.colonne").unwrap();
        assert_eq!(colonne.candidats[0].client, 1);
        assert_eq!(colonne.candidats[0].selecteur, "nav.colonne@nav");
        assert!(colonne.candidats[0].iou > 0.95);
        let ligne = s.iter().find(|x| x.repere == "sonde:salons.ligne").unwrap();
        assert_eq!(ligne.exemplaires, 2);
        assert!(ligne.candidats.iter().all(|c| c.iou >= 0.6));
        assert!(s.iter().find(|x| x.repere == "sonde:pied.minuscule").unwrap().candidats.is_empty());
        let texte = texte_suggestions(&s, &client, &ferro);
        assert!(texte.contains("[[ancre]]") && texte.contains("aucun nœud du client"));

        // Avec une table de coque qui cale le décalage vertical de 3 : le recouvrement monte.
        let table = Table::lire_texte("[[ancre]]\nnom = \"col\"\nregion = \"coque\"\nclient = \"nav\"\nferrocord = \"sonde:salons.colonne\"\n").unwrap();
        let s2 = suggerer(&client, &ferro, Some(&table), &modules, 0.6);
        let c2 = s2.iter().find(|x| x.repere == "sonde:salons.colonne").unwrap();
        assert!(c2.candidats[0].iou > 0.99, "{}", c2.candidats[0].iou);
        assert_eq!(c2.deja.as_deref(), Some("col"));
    }
}
