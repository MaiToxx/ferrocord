//! Comparaison des deux relevés : appariement par ancres, mesures, tolérances,
//! poids visuel, et sorties (`ecarts.md`, `ecarts.json`, `resume.json`, `suivi.tsv`).
//!
//! Poids = 100 × S × F × K × G (S : surface, F : fréquence, K : type de propriété,
//! G : gravité). Classe A ≥ 20, B de 5 à 20, C < 5.

use super::ancres::{Ancre, Largeur, Table};
use super::format::Releve;
use super::mesures::{Agr, Boite, Contexte, Cote, Genre, Mesure, Tolerances, Val, Vue, agreger, variante_de, variantes_effectives};
use super::selecteur::{Diagnostic, Hachages, Modules};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

// ---------------------------------------------------------------- poids

/// Classe d'un poids : A (≥ 20), B (5 à 20), C (< 5).
pub fn classe_de(poids: f64) -> char {
    if poids >= 20.0 {
        'A'
    } else if poids >= 5.0 {
        'B'
    } else {
        'C'
    }
}

/// Coefficient K du type de propriété.
pub fn k_de(mesure: &str, coque: bool) -> f64 {
    match mesure {
        "x" | "y" | "vu-x" | "vu-y" if coque => 1.0,
        "w" | "h" | "vu-w" | "vu-h" if coque => 1.0,
        "w" | "h" | "vu-w" | "vu-h" | "icone.w" | "icone.h" => 0.8,
        "fond" | "presence" | "texte.present" | "icone.present" => 1.0,
        "texte.taille" => 0.9,
        "texte.couleur" | "icone.couleur" | "trait.couleur" => 0.7,
        "texte.graisse" | "texte.lignes" => 0.6,
        "texte.interligne" | "opacite" => 0.5,
        "rayons" | "bordure" | "bordure.couleur" => 0.4,
        "ombre" | "ombre.couleur" => 0.25,
        _ => 0.6,
    }
}

/// Poids visuel d'un écart.
pub fn poids(aire: f64, aire_fenetre: f64, frequence: f64, k: f64, gravite: f64) -> f64 {
    let s = (4.0 * (aire / aire_fenetre.max(1.0)).max(0.0).sqrt()).clamp(0.05, 1.0);
    100.0 * s * frequence * k * gravite
}

/// Fréquence F d'un gabarit : `1 + log2(nombre d'instances)`.
pub fn frequence(instances: usize) -> f64 {
    1.0 + (instances.max(1) as f64).log2()
}

/// Résultat de la comparaison de deux valeurs.
#[derive(Clone, Debug)]
pub struct Comparaison {
    pub dans: bool,
    pub delta: f64,
    pub gravite: f64,
    pub delta_txt: String,
}

fn signe(v: f64) -> String {
    let s = format!("{v:+.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Compare une valeur du client et une de Ferrocord (tolérances C.1, gravité C.2).
/// `None` si les deux valeurs ne sont pas du même genre.
pub fn comparer_valeurs(genre: Genre, client: &Val, ferro: &Val, tol: &Tolerances) -> Option<Comparaison> {
    let t = tol.de(genre);
    let numerique = |d: f64| {
        let dans = if genre == Genre::Exact { d.abs() <= 1e-6 } else { d.abs() <= t + 1e-9 };
        let gravite = if genre == Genre::Exact { 1.0 } else if genre == Genre::Opacite { (d.abs() / 0.08).min(1.0) } else { (d.abs() / (4.0 * t)).min(1.0) };
        Comparaison { dans, delta: d, gravite: if dans { 0.0 } else { gravite }, delta_txt: signe(d) }
    };
    match (client, ferro) {
        (Val::Num(c), Val::Num(f)) => Some(numerique(f - c)),
        (Val::Nums(c), Val::Nums(f)) => {
            if c.len() != f.len() {
                return Some(Comparaison { dans: false, delta: 1.0, gravite: 1.0, delta_txt: if c.is_empty() || f.is_empty() { "présent d'un seul côté".into() } else { "forme différente".into() } });
            }
            let d = c.iter().zip(f).map(|(a, b)| b - a).fold(0.0f64, |m, d| if d.abs() > m.abs() { d } else { m });
            Some(numerique(d))
        }
        (Val::Coul(c), Val::Coul(f)) => {
            let de = c.delta_e(*f);
            let dans = c.proche(*f, tol.couleur);
            Some(Comparaison { dans, delta: de, gravite: if dans { 0.0 } else { (de / 0.08).min(1.0) }, delta_txt: format!("ΔE {de:.3}") })
        }
        (Val::Txt(c), Val::Txt(f)) => Some(Comparaison { dans: c == f, delta: 0.0, gravite: if c == f { 0.0 } else { 1.0 }, delta_txt: if c == f { "=".into() } else { "≠".into() } }),
        _ => None,
    }
}

// ------------------------------------------------------------- rapport

#[derive(Clone, Debug)]
pub struct Ecart {
    pub region: String,
    pub ancre: String,
    pub variante: String,
    pub mesure: String,
    pub client: String,
    pub ferrocord: String,
    pub delta: String,
    pub poids: f64,
    pub classe: char,
}

#[derive(Clone, Debug)]
pub struct Absent {
    pub ancre: String,
    pub region: String,
    /// `client`, `ferrocord` ou `les deux`.
    pub cote: String,
    pub poids: f64,
}

#[derive(Clone, Debug)]
pub struct Heterogene {
    pub ancre: String,
    pub variante: String,
    pub cote: String,
    pub mesure: String,
    pub min: String,
    pub max: String,
}

#[derive(Clone, Debug)]
pub struct Etat {
    pub ancre: String,
    pub variante: String,
    pub client_pct: f64,
    pub ferrocord_pct: f64,
}

/// Effet d'une règle `[[ignorer]]` sur le relevé du client.
#[derive(Clone, Debug)]
pub struct Ignore {
    pub regle: String,
    /// Éléments que la règle désigne.
    pub trouves: usize,
    /// Nœuds écartés (les éléments et leurs descendants, sans compter ceux déjà écartés par une règle précédente).
    pub ecartes: usize,
    pub remarque: String,
}

#[derive(Clone, Debug)]
pub struct Appariement {
    pub nom: String,
    pub region: String,
    pub client: Vec<Boite>,
    pub ferrocord: Vec<Boite>,
    /// Somme des poids des écarts de géométrie de l'ancre.
    pub poids_geo: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Rapport {
    pub zone: String,
    pub fichier_client: String,
    pub fichier_ferrocord: String,
    pub version_ferrocord: String,
    pub date: String,
    pub fenetre: (f64, f64),
    pub dpr_client: f64,
    pub dpr_ferrocord: f64,
    pub tolerance_geo: f64,
    pub ecarts: Vec<Ecart>,
    pub absents: Vec<Absent>,
    /// `(ancre, variante, côté qui l'a)`.
    pub variantes_sans_equivalent: Vec<(String, String, String)>,
    pub heterogenes: Vec<Heterogene>,
    /// `(ancre, côté, mesure)`.
    pub dependants: Vec<(String, String, String)>,
    pub etats: Vec<Etat>,
    /// `(ancre, côté, message)`.
    pub diagnostics: Vec<(String, String, String)>,
    /// `(ancre, côté, note)` : fonds non unis, couleurs non lues.
    pub notes: Vec<(String, String, String)>,
    /// `(ancre, transition du client)`.
    pub transitions: Vec<(String, String)>,
    /// Une entrée par règle `[[ignorer]]`, dans l'ordre de la table.
    pub ignores: Vec<Ignore>,
    /// `(ancre, états où elle vit)` : ancres laissées de côté parce que `--etat` ne les cite pas.
    pub autres_etats: Vec<(String, Vec<String>)>,
    pub appariements: Vec<Appariement>,
    pub ancres_client: usize,
    pub ancres_ferrocord: usize,
    pub ancres_appariees: usize,
    pub mesures_comparees: usize,
    pub mesures_dans_tolerance: usize,
}

/// Tri par poids décroissant, stable (à poids égal, l'ordre de la table).
pub fn trier(ecarts: &mut [Ecart]) {
    ecarts.sort_by(|a, b| b.poids.total_cmp(&a.poids));
}

struct Instance {
    pos: usize,
    variante: String,
    parent: Option<usize>,
    /// Instance la plus proche de l'ancre `voisine`.
    voisine: Option<usize>,
}

/// Le plus proche (centre à centre) des `candidats` par rapport à `pos`.
fn plus_proche(rel: &Releve, pos: usize, candidats: &[usize]) -> Option<usize> {
    let centre = |p: usize| {
        let n = &rel.noeuds[p];
        (n.x + n.w / 2.0, n.y + n.h / 2.0)
    };
    let (cx, cy) = centre(pos);
    candidats.iter().copied().filter(|&c| c != pos).min_by(|&a, &b| {
        let d = |p: usize| {
            let (x, y) = centre(p);
            (x - cx).powi(2) + (y - cy).powi(2)
        };
        d(a).total_cmp(&d(b))
    })
}

fn trouver_parent(rel: &Releve, pos: usize, candidats: &[usize]) -> Option<usize> {
    if let Some(a) = rel.ancetres(pos).into_iter().find(|a| candidats.contains(a)) {
        return Some(a);
    }
    let n = &rel.noeuds[pos];
    let (cx, cy) = (n.x + n.w / 2.0, n.y + n.h / 2.0);
    candidats
        .iter()
        .copied()
        .filter(|&c| {
            let m = &rel.noeuds[c];
            cx >= m.x && cx < m.droite() && cy >= m.y && cy < m.bas()
        })
        .min_by(|&a, &b| (rel.noeuds[a].w * rel.noeuds[a].h).total_cmp(&(rel.noeuds[b].w * rel.noeuds[b].h)))
}

fn visible(rel: &Releve, pos: usize) -> bool {
    rel.style(pos, "visibility").as_deref() != Some("hidden")
}

fn noms_effectifs(a: &Ancre) -> Vec<String> {
    if !a.mesures.is_empty() {
        return a.mesures.clone();
    }
    let mut v: Vec<&str> = vec!["w", "h", "retrait-g", "retrait-d", "retrait-h", "retrait-b", "fond", "rayons", "bordure", "ombre", "opacite"];
    if a.region == "coque" {
        v.splice(0..0, ["x", "y"]);
    }
    if a.liste {
        v.push("pas");
    }
    v.into_iter().map(str::to_string).collect()
}

/// Mesures d'une ancre sur un côté, regroupées par variante.
struct CoteMesure {
    groupes: BTreeMap<String, Vec<Agr>>,
    dependants: Vec<String>,
    notes: Vec<String>,
    boites: Vec<Boite>,
    n: usize,
}

fn mesurer_cote(vue: &Vue<'_>, a: &Ancre, instances: &[Instance], noms: &[String], contenu: bool, tol: &Tolerances) -> CoteMesure {
    let mut par_variante: BTreeMap<String, Vec<Vec<Mesure>>> = BTreeMap::new();
    let (mut dependants, mut notes) = (vec![], vec![]);
    let veut = |nom: &str| noms.iter().any(|n| n == nom);
    for i in instances {
        let mut s = vue.mesurer_noeud(i.pos, &Contexte { noms, parent: i.parent, contenu });
        if veut("ecart-voisine-x") || veut("ecart-voisine-y") {
            match i.voisine {
                Some(v) => {
                    let (b, vb) = (vue.boite(i.pos), vue.boite(v));
                    let mut p = |nom: &str, val: f64| s.valeurs.push(Mesure { nom: nom.to_string(), genre: Genre::Geometrie, val: Val::Num(val), aire: b.aire() });
                    if veut("ecart-voisine-x") {
                        p("ecart-voisine-x", (b.x - vb.droite()).max(vb.x - b.droite()));
                    }
                    if veut("ecart-voisine-y") {
                        p("ecart-voisine-y", (b.y - vb.bas()).max(vb.y - b.bas()));
                    }
                }
                None => s.notes.push(format!("voisine « {} » introuvable de ce côté : écart non mesuré", a.voisine.as_deref().unwrap_or(""))),
            }
        }
        for d in s.dependants {
            if !dependants.contains(&d) {
                dependants.push(d);
            }
        }
        for n in s.notes {
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
        par_variante.entry(i.variante.clone()).or_default().push(s.valeurs);
    }
    let mut groupes: BTreeMap<String, Vec<Agr>> = par_variante.iter().map(|(v, inst)| (v.clone(), agreger(inst, tol))).collect();
    if a.liste && (veut("pas") || veut("ecart") || veut("pas-x") || veut("ecart-x")) {
        let groupe = |i: &Instance| i.parent.or(vue.rel.parent(i.pos));
        // Verticaux : les instances triées de haut en bas, deux à deux.
        let mut paires: Vec<Vec<Mesure>> = vec![];
        if veut("pas") || veut("ecart") {
            let mut tries: Vec<&Instance> = instances.iter().collect();
            tries.sort_by(|p, q| {
                let (bp, bq) = (vue.boite(p.pos), vue.boite(q.pos));
                bp.y.total_cmp(&bq.y).then(bp.x.total_cmp(&bq.x))
            });
            for w in tries.windows(2) {
                if groupe(w[0]) != groupe(w[1]) {
                    continue;
                }
                let (b1, b2) = (vue.boite(w[0].pos), vue.boite(w[1].pos));
                let mut m = vec![];
                if veut("pas") {
                    m.push(Mesure { nom: "pas".into(), genre: Genre::Geometrie, val: Val::Num(b2.y - b1.y), aire: b1.aire() });
                }
                if veut("ecart") {
                    m.push(Mesure { nom: "ecart".into(), genre: Genre::Geometrie, val: Val::Num(b2.y - b1.bas()), aire: b1.aire() });
                }
                paires.push(m);
            }
        }
        // Horizontaux : chaque instance et son voisin de droite, sur la même rangée (boîtes qui se
        // recouvrent en hauteur) et dans le même groupe.
        if veut("pas-x") || veut("ecart-x") {
            let boites: Vec<Boite> = instances.iter().map(|i| vue.boite(i.pos)).collect();
            for (k, i) in instances.iter().enumerate() {
                let b1 = boites[k];
                let suivant = (0..instances.len())
                    .filter(|&j| j != k && groupe(&instances[j]) == groupe(i) && boites[j].x > b1.x + 1e-9 && boites[j].y < b1.bas() && b1.y < boites[j].bas())
                    .min_by(|&p, &q| boites[p].x.total_cmp(&boites[q].x));
                let Some(j) = suivant else { continue };
                let b2 = boites[j];
                let mut m = vec![];
                if veut("pas-x") {
                    m.push(Mesure { nom: "pas-x".into(), genre: Genre::Geometrie, val: Val::Num(b2.x - b1.x), aire: b1.aire() });
                }
                if veut("ecart-x") {
                    m.push(Mesure { nom: "ecart-x".into(), genre: Genre::Geometrie, val: Val::Num(b2.x - b1.droite()), aire: b1.aire() });
                }
                paires.push(m);
            }
        }
        if !paires.is_empty() {
            let mut agr = agreger(&paires, tol);
            for g in &mut agr {
                g.etendue = None;
            }
            groupes.insert("(toutes)".to_string(), agr);
        }
    }
    CoteMesure { groupes, dependants, notes, boites: instances.iter().map(|i| vue.boite(i.pos)).collect(), n: instances.len() }
}

fn luminosite_fond(g: &[Agr]) -> Option<f64> {
    g.iter().find(|a| a.nom == "fond").and_then(|a| if let Val::Coul(c) = &a.val { Some(c.oklab()[0]) } else { None })
}

fn est_geo(nom: &str) -> bool {
    matches!(nom, "x" | "y" | "w" | "h" | "pas" | "ecart" | "pas-x" | "ecart-x" | "trait.epaisseur" | "trait.longueur")
        || nom.starts_with("retrait")
        || nom.starts_with("marge")
        || nom.starts_with("icone.retrait")
        || nom.starts_with("texte.marge")
        || nom.starts_with("vu-")
        || nom.starts_with("ecart-voisine-")
        || nom == "texte.dy"
}

/// Compare deux relevés d'après une table d'ancres (toutes les ancres).
pub fn comparer(client: &Releve, ferro: &Releve, table: &Table, modules: &Modules) -> Rapport {
    comparer_etats(client, ferro, table, modules, &[])
}

/// Compare deux relevés d'après une table d'ancres, pour un ou des états : une ancre qui déclare
/// `etat = ...` sans citer l'un de ces états est laissée de côté (ni mesurée, ni écart de
/// présence ; elle est listée dans `autres_etats`). Sans état donné, toutes les ancres comptent.
pub fn comparer_etats(client: &Releve, ferro: &Releve, table: &Table, modules: &Modules, etats: &[String]) -> Rapport {
    let vit = |a: &Ancre| etats.is_empty() || a.vit_dans(etats);
    let hach = Hachages::retrouver(client, modules);
    let tol = Tolerances::pour(client.meta.dpr, ferro.meta.dpr);
    let aire_fenetre = client.aire_fenetre();
    let mut rap = Rapport {
        zone: if table.zone.is_empty() { client.meta.zone.clone() } else { table.zone.clone() },
        version_ferrocord: ferro.meta.ferrocord.clone(),
        date: if ferro.meta.date.is_empty() { date_du_jour() } else { ferro.meta.date.get(..10).unwrap_or(&ferro.meta.date).to_string() },
        fenetre: client.meta.fenetre,
        dpr_client: client.meta.dpr,
        dpr_ferrocord: ferro.meta.dpr,
        tolerance_geo: tol.geo,
        ..Rapport::default()
    };

    // Règles `[[ignorer]]` : jamais de repli souple si le module est absent, et un compte par règle.
    let mut ignores: HashSet<usize> = HashSet::new();
    for sel in &table.ignorer {
        let r = sel.resoudre_ignore(client, &hach);
        let mut ecartes = 0;
        for &p in &r.noeuds {
            for q in client.sous_arbre(p) {
                if ignores.insert(q) {
                    ecartes += 1;
                }
            }
        }
        let mut remarque = messages(&r.diagnostics);
        if r.diagnostics.iter().any(|d| matches!(d, Diagnostic::ModuleInconnu { .. } | Diagnostic::ModuleSansSignature { .. })) {
            remarque.push_str(" ; la règle n'ignore rien");
        } else if r.noeuds.is_empty() && remarque.is_empty() {
            remarque = "aucun nœud trouvé".to_string();
        }
        rap.ignores.push(Ignore { regle: sel.source().to_string(), trouves: r.noeuds.len(), ecartes, remarque });
    }

    // 1. Résolution de toutes les ancres.
    let mut trouves: Vec<(Vec<usize>, Vec<usize>)> = vec![];
    for a in &table.ancres {
        let (mut rc, mut rf) = (vec![], vec![]);
        if !vit(a) {
            rap.autres_etats.push((a.nom.clone(), a.etats.clone()));
            trouves.push((rc, rf));
            continue;
        }
        if let Some(s) = &a.client {
            let r = s.resoudre(client, &hach);
            for d in &r.diagnostics {
                rap.diagnostics.push((a.nom.clone(), "client".into(), d.message()));
            }
            let (avant, perdus) = (r.noeuds.len(), r.noeuds.iter().filter(|p| ignores.contains(p)).count());
            if perdus > 0 {
                rap.diagnostics.push((a.nom.clone(), "client".into(), format!("{perdus} nœud(s) sur {avant} écarté(s) par une règle [[ignorer]]")));
            }
            rc = r.noeuds.into_iter().filter(|p| !ignores.contains(p) && visible(client, *p)).collect();
        }
        if let Some(s) = &a.ferrocord {
            let r = s.resoudre(ferro);
            for d in &r.diagnostics {
                rap.diagnostics.push((a.nom.clone(), "ferrocord".into(), d.message()));
            }
            rf = r.noeuds;
        }
        trouves.push((rc, rf));
    }

    // 2. Origines des positions absolues.
    let origine_de = |rel: &Releve, cote: Cote, cote_client: bool, fixe: (f64, f64)| {
        let idx = table.origine.as_ref().and_then(|o| table.ancres.iter().position(|a| a.nom == *o));
        let pos = idx.and_then(|i| if cote_client { trouves[i].0.first() } else { trouves[i].1.first() });
        match pos {
            Some(p) => {
                let b = Vue { rel, cote, origine: (0.0, 0.0) }.boite(*p);
                (b.x, b.y)
            }
            None => fixe,
        }
    };
    let vue_c = Vue { rel: client, cote: Cote::Client, origine: origine_de(client, Cote::Client, true, table.origine_client) };
    let vue_f = Vue { rel: ferro, cote: Cote::Ferrocord, origine: origine_de(ferro, Cote::Ferrocord, false, table.origine_ferrocord) };
    if let Some(o) = &table.origine
        && let Some(i) = table.ancres.iter().position(|a| a.nom == *o)
    {
        for (cote, vide) in [("client", trouves[i].0.is_empty()), ("ferrocord", trouves[i].1.is_empty())] {
            if vide {
                rap.diagnostics.push((o.clone(), cote.into(), "ancre d'origine introuvable de ce côté : origine = coin de la fenêtre".into()));
            }
        }
    }

    // 3. Mesure et comparaison, ancre par ancre.
    for (idx, a) in table.ancres.iter().enumerate() {
        if !vit(a) {
            continue;
        }
        let (rc, rf) = &trouves[idx];
        let coque = a.region == "coque";
        if !rc.is_empty() {
            rap.ancres_client += 1;
        }
        if !rf.is_empty() {
            rap.ancres_ferrocord += 1;
        }
        let region = a.region.clone();
        // Ancre sans correspondant d'un côté.
        if rc.is_empty() || rf.is_empty() {
            let (cote, p) = match (rc.is_empty(), rf.is_empty()) {
                (true, true) => ("les deux", 0.0),
                (true, false) => ("client", {
                    let b = vue_f.boite(rf[0]);
                    poids(b.aire(), aire_fenetre, 1.0, 1.0, 1.0)
                }),
                _ => ("ferrocord", {
                    let b = vue_c.boite(rc[0]);
                    poids(b.aire(), aire_fenetre, if a.liste { frequence(rc.len()) } else { 1.0 }, 1.0, 1.0)
                }),
            };
            rap.absents.push(Absent { ancre: a.nom.clone(), region: region.clone(), cote: cote.into(), poids: p });
            if cote != "les deux" {
                rap.ecarts.push(Ecart {
                    region,
                    ancre: a.nom.clone(),
                    variante: "-".into(),
                    mesure: "presence".into(),
                    client: if rc.is_empty() { "absent".into() } else { format!("présent ({})", rc.len()) },
                    ferrocord: if rf.is_empty() { "absent".into() } else { format!("présent ({})", rf.len()) },
                    delta: "absent d'un côté".into(),
                    poids: p,
                    classe: classe_de(p),
                });
            }
            continue;
        }
        rap.ancres_appariees += 1;

        // Clés de variante de chaque côté (une classe côté client, un état côté Ferrocord).
        let (specs_c, specs_f) = (variantes_effectives(&a.variantes_pour(Cote::Client)), variantes_effectives(&a.variantes_pour(Cote::Ferrocord)));
        let parents = |p: &Option<String>, cote_client: bool| -> Vec<usize> {
            p.as_ref().and_then(|n| table.ancres.iter().position(|x| x.nom == *n)).map(|i| if cote_client { trouves[i].0.clone() } else { trouves[i].1.clone() }).unwrap_or_default()
        };
        let (pc, pf) = (parents(&a.parent, true), parents(&a.parent, false));
        let (vc, vf) = (parents(&a.voisine, true), parents(&a.voisine, false));
        let faire = |vue: &Vue<'_>, ids: &[usize], pars: &[usize], vois: &[usize], specs: &[(String, String)]| -> Vec<Instance> {
            let ids: &[usize] = if a.liste { ids } else { &ids[..1] };
            ids.iter()
                .map(|&pos| Instance { pos, variante: variante_de(vue.rel, pos, specs), parent: trouver_parent(vue.rel, pos, pars), voisine: plus_proche(vue.rel, pos, vois) })
                .collect()
        };
        let (ic, i_f) = (faire(&vue_c, rc, &pc, &vc, &specs_c), faire(&vue_f, rf, &pf, &vf, &specs_f));
        let contenu = match a.largeur {
            Largeur::Contenu => true,
            Largeur::Imposee => false,
            Largeur::Auto => ic.iter().filter(|i| vue_c.contenu_detecte(i.pos)).count() * 2 > ic.len(),
        };
        let noms = noms_effectifs(a);
        let mc = mesurer_cote(&vue_c, a, &ic, &noms, contenu, &tol);
        let mf = mesurer_cote(&vue_f, a, &i_f, &noms, contenu, &tol);
        for (cote, m) in [("client", &mc), ("ferrocord", &mf)] {
            for d in &m.dependants {
                let e = (a.nom.clone(), cote.to_string(), d.clone());
                if !rap.dependants.contains(&e) {
                    rap.dependants.push(e);
                }
            }
            for n in &m.notes {
                rap.notes.push((a.nom.clone(), cote.to_string(), n.clone()));
            }
            for (v, g) in &m.groupes {
                for agr in g.iter().filter(|g| g.etendue.is_some()) {
                    let (mn, mx) = agr.etendue.clone().unwrap_or_default();
                    rap.heterogenes.push(Heterogene { ancre: a.nom.clone(), variante: v.clone(), cote: cote.to_string(), mesure: agr.nom.clone(), min: mn, max: mx });
                }
            }
        }

        // Paires de variantes à comparer.
        let paires: Vec<(String, String, String)> = if a.liste {
            let mut p = vec![];
            for v in mc.groupes.keys() {
                if mf.groupes.contains_key(v) {
                    p.push((v.clone(), v.clone(), v.clone()));
                } else {
                    rap.variantes_sans_equivalent.push((a.nom.clone(), v.clone(), "client".into()));
                }
            }
            for v in mf.groupes.keys() {
                if !mc.groupes.contains_key(v) {
                    rap.variantes_sans_equivalent.push((a.nom.clone(), v.clone(), "ferrocord".into()));
                }
            }
            p
        } else {
            let vc = ic[0].variante.clone();
            let vf = i_f[0].variante.clone();
            let etiquette = if vc == vf { vc.clone() } else { format!("{vc} / {vf}") };
            vec![(etiquette, vc, vf)]
        };
        let freq = if a.liste { frequence(mc.n) } else { 1.0 };
        let mut poids_geo = 0.0;
        for (etiquette, vc, vf) in &paires {
            let (Some(gc), Some(gf)) = (mc.groupes.get(vc), mf.groupes.get(vf)) else { continue };
            for c in gc {
                let Some(f) = gf.iter().find(|f| f.nom == c.nom) else { continue };
                let Some(cmp) = comparer_valeurs(c.genre, &c.val, &f.val, &tol) else { continue };
                rap.mesures_comparees += 1;
                if cmp.dans {
                    rap.mesures_dans_tolerance += 1;
                    continue;
                }
                let aire = if c.aire > 0.0 { c.aire } else { f.aire };
                let p = poids(aire, aire_fenetre, freq, k_de(&c.nom, coque), cmp.gravite);
                if est_geo(&c.nom) {
                    poids_geo += p;
                }
                rap.ecarts.push(Ecart { region: region.clone(), ancre: a.nom.clone(), variante: etiquette.clone(), mesure: c.nom.clone(), client: c.val.afficher(), ferrocord: f.val.afficher(), delta: cmp.delta_txt, poids: p, classe: classe_de(p) });
            }
        }
        // Différences entre états : le survol éclaircit de x % d'un côté, de y % de l'autre.
        if a.liste {
            for v in mc.groupes.keys().filter(|v| v.as_str() != "repos" && v.as_str() != "(toutes)") {
                let l = |m: &CoteMesure, v: &str| m.groupes.get(v).and_then(|g| luminosite_fond(g));
                if let (Some(cr), Some(cv), Some(fr), Some(fv)) = (l(&mc, "repos"), l(&mc, v), l(&mf, "repos"), l(&mf, v)) {
                    rap.etats.push(Etat { ancre: a.nom.clone(), variante: v.clone(), client_pct: (cv - cr) * 100.0, ferrocord_pct: (fv - fr) * 100.0 });
                }
            }
        }
        if let Some(first) = ic.first() {
            let (d, pr) = (client.style(first.pos, "transition-duration").unwrap_or_default(), client.style(first.pos, "transition-property").unwrap_or_default());
            if d.split(',').any(|x| x.trim() != "0s" && !x.trim().is_empty()) {
                let courbe = client.style(first.pos, "transition-timing-function").unwrap_or_default();
                rap.transitions.push((a.nom.clone(), format!("{pr} : {d} ({courbe})")));
            }
        }
        rap.appariements.push(Appariement { nom: a.nom.clone(), region: a.region.clone(), client: mc.boites.clone(), ferrocord: mf.boites.clone(), poids_geo });
    }
    trier(&mut rap.ecarts);
    rap
}

// --------------------------------------------------------------- sorties

/// Date du jour (UTC) en `AAAA-MM-JJ`.
pub fn date_du_jour() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    date_depuis_jours((secs / 86_400) as i64)
}

fn date_depuis_jours(jours: i64) -> String {
    // Jours depuis 1970-01-01 → date civile (algorithme de Howard Hinnant).
    let z = jours + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let jour = doy - (153 * mp + 2) / 5 + 1;
    let mois = if mp < 10 { mp + 3 } else { mp - 9 };
    let an = yoe + era * 400 + i64::from(mois <= 2);
    format!("{an:04}-{mois:02}-{jour:02}")
}

#[derive(Clone, Debug)]
pub struct Resume {
    pub date: String,
    pub version: String,
    pub zone: String,
    pub fichier_client: String,
    pub ancres_client: usize,
    pub ancres_ferrocord: usize,
    pub ancres_appariees: usize,
    pub mesures: usize,
    pub pct_tolerance: f64,
    pub somme_poids: f64,
    pub a: usize,
    pub b: usize,
    pub c: usize,
}

const ENTETE_SUIVI: &str = "date\tversion\tzone\treleve_client\tancres_client\tancres_ferrocord\tancres_appariees\tmesures\tpct_dans_tolerance\tsomme_poids\tA\tB\tC";

impl Rapport {
    pub fn resume(&self) -> Resume {
        let n = |c: char| self.ecarts.iter().filter(|e| e.classe == c).count();
        Resume {
            date: self.date.clone(),
            version: self.version_ferrocord.clone(),
            zone: self.zone.clone(),
            fichier_client: self.fichier_client.clone(),
            ancres_client: self.ancres_client,
            ancres_ferrocord: self.ancres_ferrocord,
            ancres_appariees: self.ancres_appariees,
            mesures: self.mesures_comparees,
            pct_tolerance: if self.mesures_comparees == 0 { 0.0 } else { (self.mesures_dans_tolerance as f64 * 1000.0 / self.mesures_comparees as f64).round() / 10.0 },
            somme_poids: (self.ecarts.iter().map(|e| e.poids).sum::<f64>() * 10.0).round() / 10.0,
            a: n('A'),
            b: n('B'),
            c: n('C'),
        }
    }

    pub fn resume_json(&self) -> Value {
        let r = self.resume();
        json!({
            "date": r.date, "version_ferrocord": r.version, "zone": r.zone, "releve_client": r.fichier_client,
            "ancres": { "client": r.ancres_client, "ferrocord": r.ancres_ferrocord, "appariees": r.ancres_appariees },
            "mesures_comparees": r.mesures, "pct_dans_tolerance": r.pct_tolerance, "somme_poids": r.somme_poids,
            "ecarts": { "A": r.a, "B": r.b, "C": r.c },
        })
    }

    /// Ligne ajoutée à `suivi.tsv`.
    pub fn ligne_suivi(&self) -> String {
        let r = self.resume();
        format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", r.date, r.version, r.zone, r.fichier_client, r.ancres_client, r.ancres_ferrocord, r.ancres_appariees, r.mesures, r.pct_tolerance, r.somme_poids, r.a, r.b, r.c)
    }

    /// Ajoute la ligne à `suivi.tsv` (avec l'en-tête si le fichier est neuf).
    pub fn ajouter_au_suivi(&self, chemin: &Path) -> Result<(), String> {
        use std::io::Write;
        let neuf = std::fs::metadata(chemin).map(|m| m.len() == 0).unwrap_or(true);
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
        if neuf {
            writeln!(f, "{ENTETE_SUIVI}").map_err(|e| e.to_string())?;
        }
        writeln!(f, "{}", self.ligne_suivi()).map_err(|e| e.to_string())
    }

    pub fn json(&self) -> Value {
        json!({
            "zone": self.zone, "releve_client": self.fichier_client, "releve_ferrocord": self.fichier_ferrocord,
            "tolerance_geometrie": self.tolerance_geo, "resume": self.resume_json(),
            "ecarts": self.ecarts.iter().enumerate().map(|(i, e)| json!({
                "rang": i + 1, "classe": e.classe.to_string(), "poids": (e.poids * 10.0).round() / 10.0, "region": e.region, "ancre": e.ancre,
                "variante": e.variante, "mesure": e.mesure, "client": e.client, "ferrocord": e.ferrocord, "ecart": e.delta })).collect::<Vec<_>>(),
            "ancres_sans_correspondant": self.absents.iter().map(|a| json!({ "ancre": a.ancre, "region": a.region, "absent_cote": a.cote, "poids": (a.poids * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
            "variantes_sans_equivalent": self.variantes_sans_equivalent.iter().map(|(a, v, c)| json!({ "ancre": a, "variante": v, "present_cote": c })).collect::<Vec<_>>(),
            "lignes_heterogenes": self.heterogenes.iter().map(|h| json!({ "ancre": h.ancre, "variante": h.variante, "cote": h.cote, "mesure": h.mesure, "min": h.min, "max": h.max })).collect::<Vec<_>>(),
            "dependent_du_texte": self.dependants.iter().map(|(a, c, m)| json!({ "ancre": a, "cote": c, "mesure": m })).collect::<Vec<_>>(),
            "etats": self.etats.iter().map(|e| json!({ "ancre": e.ancre, "variante": e.variante, "client_pct": (e.client_pct * 10.0).round() / 10.0, "ferrocord_pct": (e.ferrocord_pct * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
            "diagnostics": self.diagnostics.iter().map(|(a, c, m)| json!({ "ancre": a, "cote": c, "message": m })).collect::<Vec<_>>(),
            "notes": self.notes.iter().map(|(a, c, m)| json!({ "ancre": a, "cote": c, "note": m })).collect::<Vec<_>>(),
            "transitions_client": self.transitions.iter().map(|(a, t)| json!({ "ancre": a, "transition": t })).collect::<Vec<_>>(),
            "ignorer": self.ignores.iter().map(|i| json!({ "regle": i.regle, "trouves": i.trouves, "ecartes": i.ecartes, "remarque": i.remarque })).collect::<Vec<_>>(),
            "ancres_autre_etat": self.autres_etats.iter().map(|(a, e)| json!({ "ancre": a, "etats": e })).collect::<Vec<_>>(),
        })
    }

    pub fn markdown(&self) -> String {
        let cel = |s: &str| s.replace('|', "\\|");
        let r = self.resume();
        let mut m = format!("# Écarts : {}\n\n", self.zone);
        m.push_str(&format!(
            "- relevé client : `{}` ; relevé Ferrocord : `{}` (version {})\n- fenêtre {}×{}, échelle client {}, échelle Ferrocord {} ; tolérance de géométrie {:.2} point\n- ancres : {} côté client, {} côté Ferrocord, {} appariées\n- mesures comparées : {} ({} % dans la tolérance) ; somme des poids {} ; écarts A {} / B {} / C {}\n\n",
            self.fichier_client, self.fichier_ferrocord, self.version_ferrocord, self.fenetre.0, self.fenetre.1, self.dpr_client, self.dpr_ferrocord, self.tolerance_geo,
            r.ancres_client, r.ancres_ferrocord, r.ancres_appariees, r.mesures, r.pct_tolerance, r.somme_poids, r.a, r.b, r.c
        ));
        m.push_str("## Écarts, du plus visible au moins visible\n\n");
        if self.ecarts.is_empty() {
            m.push_str("Aucun écart hors tolérance.\n\n");
        } else {
            m.push_str("| # | Classe | Poids | Région | Ancre | Variante | Mesure | Client | Ferrocord | Écart |\n|---|---|---|---|---|---|---|---|---|---|\n");
            for (i, e) in self.ecarts.iter().enumerate() {
                m.push_str(&format!("| {} | {} | {:.1} | {} | {} | {} | {} | {} | {} | {} |\n", i + 1, e.classe, e.poids, cel(&e.region), cel(&e.ancre), cel(&e.variante), cel(&e.mesure), cel(&e.client), cel(&e.ferrocord), cel(&e.delta)));
            }
            m.push('\n');
        }
        let mut section = |titre: &str, lignes: Vec<String>| {
            if !lignes.is_empty() {
                m.push_str(&format!("## {titre}\n\n"));
                for l in lignes {
                    m.push_str(&format!("- {l}\n"));
                }
                m.push('\n');
            }
        };
        section("Ancres sans correspondant", self.absents.iter().map(|a| {
            let region = if a.region.is_empty() { String::new() } else { format!(" ({})", a.region) };
            let ou = if a.cote == "les deux" { "des deux côtés".to_string() } else { format!("côté {}", a.cote) };
            format!("`{}`{region} : absente {ou} (poids {:.1})", a.ancre, a.poids)
        }).collect());
        section("Variantes sans équivalent", self.variantes_sans_equivalent.iter().map(|(a, v, c)| format!("`{a}` : la variante « {v} » n'existe que côté {c}")).collect());
        section(
            "Lignes hétérogènes",
            self.heterogenes.iter().map(|h| format!("`{}` / {} / {} : ligne hétérogène sur {}, de {} à {} ; proposer une sous-variante", h.ancre, h.variante, h.cote, h.mesure, h.min, h.max)).collect(),
        );
        section("Mesures qui dépendent du texte (non pesées)", self.dependants.iter().map(|(a, c, x)| format!("`{a}` ({c}) : {x} dépend du texte")).collect());
        section(
            "Différences entre états",
            self.etats.iter().map(|e| format!("`{}` : l'état « {} » change la luminosité du fond de {:+.1} % côté client, {:+.1} % côté Ferrocord", e.ancre, e.variante, e.client_pct, e.ferrocord_pct)).collect(),
        );
        section("Diagnostics d'ancres", self.diagnostics.iter().map(|(a, c, x)| format!("`{a}` ({c}) : {x}")).collect());
        section("Fonds et couleurs non comparés", self.notes.iter().map(|(a, c, x)| format!("`{a}` ({c}) : {x}")).collect());
        section("Transitions du client (non comparées)", self.transitions.iter().map(|(a, t)| format!("`{a}` : {t}")).collect());
        section(
            "Règles [[ignorer]]",
            self.ignores
                .iter()
                .map(|i| {
                    let effet = if i.ecartes == 0 { "aucun effet".to_string() } else { format!("{} nœud(s) écarté(s)", i.ecartes) };
                    let reste = if i.remarque.is_empty() { String::new() } else { format!(" ({})", i.remarque) };
                    format!("`{}` : {} élément(s) trouvé(s), {effet}{reste}", cel(&i.regle), i.trouves)
                })
                .collect(),
        );
        section("Ancres d'un autre état (laissées de côté)", self.autres_etats.iter().map(|(a, e)| format!("`{a}` : vit dans {}", e.join(", "))).collect());
        m.push_str("Les formes d'une lettre peuvent sembler décalées d'un pixel d'une police à l'autre : seules les boîtes de ligne sont comparées.\n");
        m
    }

    /// Écrit `ecarts.md`, `ecarts.json`, `resume.json` dans `dossier` (créé au besoin).
    pub fn ecrire(&self, dossier: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dossier).map_err(|e| format!("{} : {e}", dossier.display()))?;
        let ecrire = |nom: &str, contenu: String| std::fs::write(dossier.join(nom), contenu).map_err(|e| format!("{nom} : {e}"));
        ecrire("ecarts.md", self.markdown())?;
        ecrire("ecarts.json", serde_json::to_string_pretty(&self.json()).map_err(|e| e.to_string())?)?;
        ecrire("resume.json", serde_json::to_string_pretty(&self.resume_json()).map_err(|e| e.to_string())?)
    }
}

/// Texte des diagnostics d'une résolution (pour l'affichage en ligne de commande).
pub fn messages(d: &[Diagnostic]) -> String {
    d.iter().map(Diagnostic::message).collect::<Vec<_>>().join(" ; ")
}

/// Pour l'essai : un fond de la couleur donnée.
#[cfg(test)]
fn fond(c: &str) -> (&'static str, String) {
    ("background-color", c.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banc::couleur::Rgba;
    use crate::banc::format::{Meta, Noeud};

    fn meta(dpr: f64) -> Meta {
        Meta { dpr, fenetre: (1000.0, 800.0), ..Meta::default() }
    }

    fn noeud_fond(n: Noeud, c: &str) -> Noeud {
        let (k, v) = fond(c);
        n.style(k, &v)
    }

    #[test]
    fn tolerances_geometrie_couleur_rayon_police() {
        let t = Tolerances::pour(1.5, 1.5);
        let cmp = |g, a: Val, b: Val| comparer_valeurs(g, &a, &b, &t).unwrap();
        assert!(cmp(Genre::Geometrie, Val::Num(10.0), Val::Num(10.6)).dans, "0,6 ≤ 0,67");
        assert!(!cmp(Genre::Geometrie, Val::Num(10.0), Val::Num(10.7)).dans);
        assert!(cmp(Genre::Rayon, Val::Num(4.0), Val::Num(4.5)).dans);
        assert!(!cmp(Genre::Rayon, Val::Num(4.0), Val::Num(4.6)).dans);
        assert!(cmp(Genre::Opacite, Val::Num(1.0), Val::Num(0.98)).dans);
        assert!(!cmp(Genre::Opacite, Val::Num(1.0), Val::Num(0.97)).dans);
        assert!(cmp(Genre::Exact, Val::Num(16.0), Val::Num(16.0)).dans);
        assert!(!cmp(Genre::Exact, Val::Num(16.0), Val::Num(16.5)).dans, "taille de police exacte");
        let c = |r: f64| Val::Coul(Rgba::new(r, 100.0, 100.0, 1.0));
        assert!(cmp(Genre::Couleur, c(100.0), c(102.0)).dans, "2/255 près");
        assert!(!cmp(Genre::Couleur, c(100.0), c(103.0)).dans);
        assert!(!cmp(Genre::Discret, Val::Txt("1".into()), Val::Txt("2".into())).dans);
        assert!(!cmp(Genre::Rayon, Val::Nums(vec![4.0, 4.0]), Val::Nums(vec![4.0, 4.0, 4.0])).dans);
        assert!(comparer_valeurs(Genre::Geometrie, &Val::Num(1.0), &Val::Txt("x".into()), &t).is_none());
    }

    #[test]
    fn poids_classes_et_tri_stable() {
        // Fenêtre 1000 × 800 ; boîte 400 × 200 : S = 4·sqrt(80000/800000) = 1,265 → 1.
        assert!((poids(80_000.0, 800_000.0, 1.0, 1.0, 1.0) - 100.0).abs() < 1e-9);
        // Très petite boîte : S plancher à 0,05.
        assert!((poids(1.0, 800_000.0, 1.0, 1.0, 1.0) - 5.0).abs() < 1e-9);
        assert!((frequence(8) - 4.0).abs() < 1e-9 && frequence(1) == 1.0 && frequence(0) == 1.0);
        assert_eq!((classe_de(20.0), classe_de(19.9), classe_de(5.0), classe_de(4.9)), ('A', 'B', 'B', 'C'));
        assert_eq!(k_de("fond", false), 1.0);
        assert_eq!(k_de("w", false), 0.8);
        assert_eq!(k_de("w", true), 1.0);
        assert_eq!(k_de("ombre", false), 0.25);
        let e = |n: &str, p: f64| Ecart { region: String::new(), ancre: n.into(), variante: String::new(), mesure: String::new(), client: String::new(), ferrocord: String::new(), delta: String::new(), poids: p, classe: classe_de(p) };
        let mut l = vec![e("a", 3.0), e("b", 30.0), e("c", 3.0), e("d", 30.0), e("e", 10.0)];
        trier(&mut l);
        assert_eq!(l.iter().map(|x| x.ancre.as_str()).collect::<String>(), "bdeac", "à poids égal, l'ordre d'origine");
    }

    #[test]
    fn dates() {
        assert_eq!(date_depuis_jours(0), "1970-01-01");
        assert_eq!(date_depuis_jours(20_791), "2026-12-04");
        assert_eq!(date_depuis_jours(19_782), "2024-02-29");
    }

    /// Deux relevés inventés : une coque à trois colonnes, une liste de six lignes
    /// dont une survolée, un bouton au contenu.
    fn releves() -> (Releve, Releve) {
        let mut cn = vec![
            Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0).style("background-color", "rgb(20, 20, 20)"),
            noeud_fond(Noeud::nouveau(1, 0, "nav", 0.0, 0.0, 70.0, 800.0).classes(&["rail_ab12cd"]), "rgb(10, 10, 10)"),
            noeud_fond(Noeud::nouveau(2, 0, "nav", 70.0, 0.0, 240.0, 800.0).classes(&["salons_ab12cd"]), "rgb(30, 30, 30)"),
            noeud_fond(Noeud::nouveau(3, 0, "main", 310.0, 0.0, 690.0, 800.0).classes(&["centre_ab12cd"]), "rgb(40, 40, 40)"),
        ];
        let mut fr = vec![
            Noeud::nouveau(1, -1, "sonde", 0.0, 0.0, 72.0, 800.0).classes(&["zone.rail"]).style("background-color", "rgb(10, 10, 10)"),
            Noeud::nouveau(2, -1, "sonde", 72.0, 0.0, 268.0, 800.0).classes(&["zone.salons"]).style("background-color", "rgb(30, 30, 30)"),
            Noeud::nouveau(3, -1, "sonde", 340.0, 0.0, 660.0, 800.0).classes(&["zone.discussion"]).style("background-color", "rgb(40, 40, 40)"),
        ];
        for k in 0..6i64 {
            let y = 100.0 + 34.0 * k as f64;
            let mut c = Noeud::nouveau(10 + k, 2, "div", 78.0, y, 228.0, 32.0).classes(&["ligne_ab12cd"]).style("border-top-left-radius", "4px");
            let mut f = Noeud::nouveau(10 + k, 2, "sonde", 78.0, y, 228.0, 32.0).classes(&["salons.ligne"]).rang(k).style("border-top-left-radius", "4px");
            if k == 4 {
                c = c.attr("hover", "true").style("background-color", "rgba(120, 120, 130, 0.3)");
                f = f.attr("survol", "true").style("background-color", "rgba(120, 120, 130, 0.2)");
            }
            if k == 5 {
                // Une ligne qui n'a pas la même hauteur côté client : hétérogène.
                c.h = 40.0;
            }
            cn.push(c);
            fr.push(f);
        }
        // Bouton au contenu : le texte n'a pas la même largeur des deux côtés.
        cn.push(Noeud::nouveau(30, 3, "div", 340.0, 400.0, 96.0, 32.0).classes(&["bouton_ab12cd"]).style("padding-left", "8px").style("padding-right", "8px").texte(1, 80.0, 16.0));
        fr.push(Noeud::nouveau(30, -1, "sonde", 340.0, 400.0, 110.0, 32.0).classes(&["bouton"]));
        fr.push(Noeud::nouveau(31, 30, "texte", 348.0, 408.0, 94.0, 16.0));
        (Releve::nouveau(meta(1.0), cn), Releve::nouveau(meta(1.0), fr))
    }

    const TABLE: &str = r#"
zone = "essai"
[[ancre]]
nom = "rail"
region = "coque"
client = ".rail"
ferrocord = "sonde:zone.rail"
mesures = ["x", "w", "h", "fond"]
[[ancre]]
nom = "salons"
region = "coque"
client = ".salons"
ferrocord = "sonde:zone.salons"
mesures = ["x", "w", "h", "fond"]
[[ancre]]
nom = "ligne"
parent = "salons"
liste = true
client = ".ligne"
ferrocord = "sonde:salons.ligne"
mesures = ["h", "retrait-g", "fond", "rayons", "pas"]
[[ancre]]
nom = "bouton"
client = ".bouton"
ferrocord = "sonde:bouton"
mesures = ["h", "w", "marges-h"]
[[ancre]]
nom = "fantome"
client = ".fantome"
ferrocord = "sonde:fantome"
"#;

    #[test]
    fn comparaison_de_bout_en_bout_sur_releves_inventes() {
        let (c, f) = releves();
        let table = Table::lire_texte(TABLE).unwrap();
        let rap = comparer(&c, &f, &table, &Modules::default());
        // Coque : rail 70 contre 72 (2 > 0,5 de tolérance à l'échelle 1 : 1 point), colonne 240 contre 268.
        let ecart = |anc: &str, mes: &str| rap.ecarts.iter().find(|e| e.ancre == anc && e.mesure == mes);
        assert!(ecart("salons", "w").is_some_and(|e| e.client == "240" && e.ferrocord == "268"), "{:#?}", rap.ecarts);
        assert!(ecart("rail", "w").is_some_and(|e| e.classe != 'C' || e.poids > 0.0));
        assert!(ecart("salons", "fond").is_none(), "même fond : dans la tolérance");
        // Liste : médiane de h au repos = 32 des deux côtés ; la ligne haute est signalée.
        assert!(ecart("ligne", "h").is_none());
        assert!(rap.heterogenes.iter().any(|h| h.ancre == "ligne" && h.mesure == "h" && h.cote == "client" && h.max == "40"), "{:?}", rap.heterogenes);
        // Pas : 34 des deux côtés, sauf la dernière paire (36 côté client) : médiane 34.
        assert!(ecart("ligne", "pas").is_none());
        // Variante survol : fond 0,3 contre 0,2 d'alpha : écart de couleur.
        let survol = rap.ecarts.iter().find(|e| e.ancre == "ligne" && e.variante == "survol" && e.mesure == "fond").expect("fond du survol");
        assert!(survol.poids > 0.0);
        assert!(rap.etats.iter().any(|e| e.ancre == "ligne" && e.variante == "survol" && e.client_pct > e.ferrocord_pct), "{:?}", rap.etats);
        // Bouton au contenu : largeur non comparée, marges horizontales comparées (16 contre 16).
        assert!(ecart("bouton", "w").is_none() && ecart("bouton", "marges-h").is_none());
        assert!(rap.dependants.iter().any(|(a, c, m)| a == "bouton" && c == "client" && m == "w"));
        // Ancre sans correspondant des deux côtés.
        assert!(rap.absents.iter().any(|a| a.ancre == "fantome" && a.cote == "les deux"));
        assert!(rap.diagnostics.iter().any(|(a, c, m)| a == "fantome" && c == "client" && m.contains("nom disparu")));
        // Tri par poids décroissant.
        assert!(rap.ecarts.windows(2).all(|w| w[0].poids >= w[1].poids));
        assert_eq!((rap.ancres_client, rap.ancres_ferrocord, rap.ancres_appariees), (4, 4, 4));
        let r = rap.resume();
        assert_eq!(r.a + r.b + r.c, rap.ecarts.len());
        assert!(r.pct_tolerance > 0.0 && r.pct_tolerance < 100.0);
        // Sorties.
        let md = rap.markdown();
        assert!(md.contains("| # | Classe | Poids |") && md.contains("Lignes hétérogènes") && md.contains("nom disparu"));
        assert!(rap.json()["ecarts"].as_array().is_some_and(|l| !l.is_empty()));
        assert_eq!(rap.ligne_suivi().split('\t').count(), ENTETE_SUIVI.split('\t').count());
    }

    fn sans_modules() -> Modules {
        Modules { signatures: BTreeMap::from([("nav".to_string(), "foonav".to_string()), ("cadre".to_string(), "foocadre".to_string())]) }
    }

    #[test]
    fn ignores_diagnostiques_et_sans_repli_souple_si_le_module_est_absent() {
        // Le relevé n'a pas la classe signature du module `cadre` : sa règle n'ignore rien.
        let c = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0),
                Noeud::nouveau(1, 0, "div", 0.0, 0.0, 500.0, 800.0).classes(&["foonav_nav111"]),
                Noeud::nouveau(2, 1, "div", 0.0, 0.0, 500.0, 100.0).classes(&["cadre_zz9999"]),
                Noeud::nouveau(3, 2, "div", 0.0, 0.0, 20.0, 20.0).classes(&["pilule_nav111"]),
                Noeud::nouveau(4, 2, "div", 0.0, 30.0, 20.0, 20.0).classes(&["pilule_nav111"]),
                Noeud::nouveau(5, 2, "div", 0.0, 60.0, 20.0, 20.0).classes(&["pilule_nav111"]),
                Noeud::nouveau(6, 1, "div", 0.0, 200.0, 50.0, 50.0).classes(&["parasite_nav111"]),
                Noeud::nouveau(7, 6, "div", 0.0, 200.0, 10.0, 10.0).classes(&["autre_nav111"]),
            ],
        );
        let f = Releve::nouveau(meta(1.0), vec![]);
        let table = Table::lire_texte(
            "[[ancre]]\nnom = \"pilule\"\nliste = true\nclient = \".pilule@nav\"\nferrocord = \"sonde:pilule\"\n\
             [[ancre]]\nnom = \"autre\"\nclient = \".autre@nav\"\nferrocord = \"sonde:autre\"\n\
             [[ignorer]]\nclient = \".cadre@cadre\"\n[[ignorer]]\nclient = \".parasite@nav\"\n[[ignorer]]\nclient = \".rien@nav\"\n",
        )
        .unwrap();
        let rap = comparer(&c, &f, &table, &sans_modules());
        let presence = |a: &str| rap.ecarts.iter().find(|e| e.ancre == a && e.mesure == "presence").map(|e| e.client.clone());
        assert_eq!(presence("pilule").as_deref(), Some("présent (3)"), "le sous-arbre du cadre n'est plus effacé");
        assert_eq!(presence("autre"), None, "ce que la règle `.parasite@nav` écarte reste écarté");
        let j = rap.json();
        let ig = j["ignorer"].as_array().expect("une entrée par règle d'ignoré");
        assert_eq!(ig.len(), 3);
        assert_eq!((ig[0]["regle"].as_str(), ig[0]["trouves"].as_u64(), ig[0]["ecartes"].as_u64()), (Some(".cadre@cadre"), Some(0), Some(0)));
        assert!(ig[0]["remarque"].as_str().is_some_and(|m| m.contains("signature") && m.contains("n'ignore rien")), "{ig:?}");
        assert_eq!((ig[1]["trouves"].as_u64(), ig[1]["ecartes"].as_u64()), (Some(1), Some(2)), "le nœud et son enfant");
        assert_eq!((ig[2]["trouves"].as_u64(), ig[2]["ecartes"].as_u64()), (Some(0), Some(0)), "zéro compris");
        assert!(rap.markdown().contains("[[ignorer]]"));
        // Une ancre qui perd des nœuds à cause d'un ignoré le dit.
        assert!(rap.diagnostics.iter().any(|(a, c, m)| a == "autre" && c == "client" && m.contains("ignorer")), "{:?}", rap.diagnostics);
    }

    /// Une rangée de quatre boutons (écart de 8 côté client, de 12 côté Ferrocord), une seconde de deux.
    fn rangees(pas: f64) -> (Releve, Releve) {
        let (mut cn, mut fr) = (vec![Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0)], vec![]);
        let positions = [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (3.0, 0.0), (0.0, 100.0), (1.0, 104.0)];
        for (k, (col, y)) in positions.iter().enumerate() {
            cn.push(Noeud::nouveau(k as i64 + 1, 0, "div", col * 40.0, *y, 32.0, 32.0).classes(&["bouton_nav111"]));
            fr.push(Noeud::nouveau(k as i64 + 1, -1, "sonde", col * pas, *y, 32.0, 32.0).classes(&["bouton"]).rang(k as i64));
        }
        (Releve::nouveau(meta(1.0), cn), Releve::nouveau(meta(1.0), fr))
    }

    #[test]
    fn pas_et_ecart_horizontaux_d_une_liste() {
        let (c, f) = rangees(44.0);
        let table = Table::lire_texte("[[ancre]]\nnom = \"bouton\"\nliste = true\nclient = \".bouton@nav\"\nferrocord = \"sonde:bouton\"\nmesures = [\"pas-x\", \"ecart-x\"]\n").unwrap();
        let rap = comparer(&c, &f, &table, &sans_modules());
        let ecart = |m: &str| rap.ecarts.iter().find(|e| e.ancre == "bouton" && e.mesure == m).map(|e| (e.client.clone(), e.ferrocord.clone()));
        assert_eq!(ecart("pas-x"), Some(("40".into(), "44".into())), "pas horizontal, sans mêler les rangées : {:#?}", rap.ecarts);
        assert_eq!(ecart("ecart-x"), Some(("8".into(), "12".into())));
        let (c, f) = rangees(40.0);
        let rap = comparer(&c, &f, &table, &sans_modules());
        assert!(rap.ecarts.iter().all(|e| e.mesure != "pas-x" && e.mesure != "ecart-x"), "{:#?}", rap.ecarts);
        assert!(rap.mesures_comparees >= 2);
    }

    #[test]
    fn ecart_entre_deux_ancres_soeurs() {
        let c = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0),
                Noeud::nouveau(1, 0, "div", 0.0, 0.0, 100.0, 24.0).classes(&["titre_nav111"]),
                Noeud::nouveau(2, 0, "div", 108.0, 0.0, 80.0, 24.0).classes(&["recherche_nav111"]),
                Noeud::nouveau(3, 0, "div", 0.0, 40.0, 100.0, 24.0).classes(&["pied_nav111"]),
            ],
        );
        let f = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(1, -1, "sonde", 0.0, 0.0, 100.0, 24.0).classes(&["titre"]),
                Noeud::nouveau(2, -1, "sonde", 112.0, 0.0, 80.0, 24.0).classes(&["recherche"]),
                Noeud::nouveau(3, -1, "sonde", 0.0, 46.0, 100.0, 24.0).classes(&["pied"]),
            ],
        );
        let table = Table::lire_texte(
            "[[ancre]]\nnom = \"titre\"\nclient = \".titre@nav\"\nferrocord = \"sonde:titre\"\nmesures = [\"w\"]\n\
             [[ancre]]\nnom = \"recherche\"\nvoisine = \"titre\"\nclient = \".recherche@nav\"\nferrocord = \"sonde:recherche\"\nmesures = [\"ecart-voisine-x\", \"ecart-voisine-y\"]\n\
             [[ancre]]\nnom = \"pied\"\nvoisine = \"titre\"\nclient = \".pied@nav\"\nferrocord = \"sonde:pied\"\nmesures = [\"ecart-voisine-y\", \"ecart-voisine-x\"]\n",
        )
        .unwrap();
        let rap = comparer(&c, &f, &table, &sans_modules());
        let ecart = |a: &str, m: &str| rap.ecarts.iter().find(|e| e.ancre == a && e.mesure == m).map(|e| (e.client.clone(), e.ferrocord.clone()));
        assert_eq!(ecart("recherche", "ecart-voisine-x"), Some(("8".into(), "12".into())), "{:#?}", rap.ecarts);
        assert!(ecart("recherche", "ecart-voisine-y").is_none(), "même rangée : -24 des deux côtés, dans la tolérance");
        assert_eq!(ecart("pied", "ecart-voisine-y"), Some(("16".into(), "22".into())));
    }

    #[test]
    fn variante_choisie_par_une_classe_cote_client_et_un_etat_cote_ferrocord() {
        let (mut cn, mut fr) = (vec![Noeud::nouveau(0, -1, "body", 0.0, 0.0, 1000.0, 800.0)], vec![]);
        for k in 0..4i64 {
            let choisie = k == 2;
            let h = if choisie { 36.0 } else { 32.0 };
            let mut c = Noeud::nouveau(k + 1, 0, "div", 0.0, 40.0 * k as f64, 200.0, h).classes(&["entree_nav111"]);
            let mut s = Noeud::nouveau(k + 1, -1, "sonde", 0.0, 40.0 * k as f64, 200.0, h).classes(&["mp.entree"]).rang(k);
            if choisie {
                c = c.classes(&["entree_nav111", "choisie_ab12cd"]);
                s = s.attr("choisi", "true");
            }
            cn.push(c);
            fr.push(s);
        }
        let (c, f) = (Releve::nouveau(meta(1.0), cn), Releve::nouveau(meta(1.0), fr));
        let base = "[[ancre]]\nnom = \"entree\"\nliste = true\nclient = \".entree@nav\"\nferrocord = \"sonde:mp.entree\"\nmesures = [\"h\"]\n";
        // Sans déclaration : la ligne choisie par classe se mêle aux autres côté client.
        let rap = comparer(&c, &f, &Table::lire_texte(base).unwrap(), &sans_modules());
        assert!(rap.heterogenes.iter().any(|h| h.ancre == "entree" && h.cote == "client"), "{:?}", rap.heterogenes);
        assert!(rap.variantes_sans_equivalent.iter().any(|(_, v, c)| v == "choisi" && c == "ferrocord"));
        // Déclarée par côté : une variante `choisi` des deux côtés.
        let decl = format!("{base}variantes = {{ choisi = {{ client = \"classe:choisie*\", ferrocord = \"choisi\" }} }}\n");
        let rap = comparer(&c, &f, &Table::lire_texte(&decl).unwrap(), &sans_modules());
        assert!(rap.heterogenes.is_empty(), "{:?}", rap.heterogenes);
        assert!(rap.variantes_sans_equivalent.is_empty(), "{:?}", rap.variantes_sans_equivalent);
        assert!(rap.ecarts.is_empty(), "{:#?}", rap.ecarts);
    }

    #[test]
    fn une_table_pour_plusieurs_etats() {
        // Le relevé du client est celui du menu : la bulle n'y est pas, et Ferrocord a les deux.
        let c = Releve::nouveau(meta(1.0), vec![Noeud::nouveau(0, -1, "body", 0.0, 0.0, 500.0, 500.0), Noeud::nouveau(1, 0, "div", 10.0, 10.0, 100.0, 100.0).classes(&["menu_nav111"])]);
        let f = Releve::nouveau(
            meta(1.0),
            vec![Noeud::nouveau(1, -1, "sonde", 10.0, 10.0, 100.0, 100.0).classes(&["menu"]), Noeud::nouveau(2, -1, "sonde", 300.0, 10.0, 50.0, 30.0).classes(&["bulle"])],
        );
        let table = Table::lire_texte(
            "[[ancre]]\nnom = \"menu\"\netat = \"menu\"\nclient = \".menu@nav\"\nferrocord = \"sonde:menu\"\nmesures = [\"w\"]\n\
             [[ancre]]\nnom = \"bulle\"\netat = [\"bulle\", \"bulle-rail\"]\nclient = \".bulle@nav\"\nferrocord = \"sonde:bulle\"\nmesures = [\"w\"]\n\
             [[ancre]]\nnom = \"toujours\"\nclient = \".menu@nav\"\nferrocord = \"sonde:menu\"\nmesures = [\"w\"]\n",
        )
        .unwrap();
        // Sans état donné : comme avant, la bulle absente du client est un écart de présence.
        let rap = comparer(&c, &f, &table, &sans_modules());
        assert!(rap.ecarts.iter().any(|e| e.ancre == "bulle" && e.mesure == "presence"));
        // Avec l'état « menu » : la bulle vit dans un autre état, son absence n'est pas un écart.
        let rap = comparer_etats(&c, &f, &table, &sans_modules(), &["menu".to_string()]);
        assert!(rap.ecarts.iter().all(|e| e.ancre != "bulle"), "{:#?}", rap.ecarts);
        assert!(rap.absents.iter().all(|a| a.ancre != "bulle"));
        assert_eq!((rap.ancres_client, rap.ancres_appariees), (2, 2), "menu et toujours");
        let j = rap.json();
        assert_eq!(j["ancres_autre_etat"][0]["ancre"], "bulle");
        assert!(rap.markdown().contains("autre état"));
        // Avec l'état « bulle-rail » : c'est le menu qui est hors état.
        let rap = comparer_etats(&c, &f, &table, &sans_modules(), &["bulle-rail".to_string()]);
        assert!(rap.ecarts.iter().any(|e| e.ancre == "bulle" && e.mesure == "presence"));
        assert_eq!(rap.json()["ancres_autre_etat"][0]["ancre"], "menu");
    }

    #[test]
    fn origine_par_ancre_decale_les_positions_absolues() {
        // Le client a un bandeau de 36 en plus au-dessus du contenu.
        let c = Releve::nouveau(meta(1.0), vec![Noeud::nouveau(0, -1, "div", 0.0, 36.0, 500.0, 764.0).classes(&["contenu_ab12cd"]), Noeud::nouveau(1, 0, "div", 70.0, 50.0, 100.0, 100.0).classes(&["colonne_ab12cd"])]);
        let f = Releve::nouveau(meta(1.0), vec![Noeud::nouveau(0, -1, "sonde", 0.0, 0.0, 500.0, 764.0).classes(&["zone.contenu"]), Noeud::nouveau(1, 0, "sonde", 70.0, 14.0, 100.0, 100.0).classes(&["zone.colonne"])]);
        let avec = Table::lire_texte("origine = \"o\"\n[[ancre]]\nnom = \"o\"\nclient = \".contenu\"\nferrocord = \"sonde:zone.contenu\"\nmesures = [\"w\"]\n[[ancre]]\nnom = \"col\"\nregion = \"coque\"\nclient = \".colonne\"\nferrocord = \"sonde:zone.colonne\"\nmesures = [\"x\", \"y\"]\n").unwrap();
        let rap = comparer(&c, &f, &avec, &Modules::default());
        assert!(rap.ecarts.is_empty(), "{:#?}", rap.ecarts);
        let sans = Table::lire_texte("[[ancre]]\nnom = \"col\"\nregion = \"coque\"\nclient = \".colonne\"\nferrocord = \"sonde:zone.colonne\"\nmesures = [\"x\", \"y\"]\n").unwrap();
        let rap = comparer(&c, &f, &sans, &Modules::default());
        assert!(rap.ecarts.iter().any(|e| e.mesure == "y" && e.client == "50" && e.ferrocord == "14"));
    }

    #[test]
    fn ecriture_des_sorties_et_du_suivi() {
        let (c, f) = releves();
        let table = Table::lire_texte(TABLE).unwrap();
        let mut rap = comparer(&c, &f, &table, &Modules::default());
        rap.fichier_client = "client.json".into();
        let dossier = std::env::temp_dir().join(format!("banc-essai-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dossier);
        rap.ecrire(&dossier).unwrap();
        for n in ["ecarts.md", "ecarts.json", "resume.json"] {
            assert!(dossier.join(n).is_file(), "{n}");
        }
        let suivi = dossier.join("suivi.tsv");
        rap.ajouter_au_suivi(&suivi).unwrap();
        rap.ajouter_au_suivi(&suivi).unwrap();
        let t = std::fs::read_to_string(&suivi).unwrap();
        assert_eq!(t.lines().count(), 3, "un en-tête et deux lignes");
        assert!(t.starts_with("date\tversion"));
        let _ = std::fs::remove_dir_all(&dossier);
    }
}
