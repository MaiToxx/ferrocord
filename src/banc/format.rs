//! Lecture des relevés d'interface (client officiel et Ferrocord).
//!
//! Les deux fichiers ont la même enveloppe : `meta` et `noeuds`. La lecture est
//! tolérante : toute clé inconnue est ignorée, une clé absente prend sa valeur
//! par défaut, une valeur de mauvais type est lue comme absente. Ajouts facultatifs
//! acceptés : `meta.pointeur`, les attributs `hover`, `active`, `focus`,
//! `focus-visible`, `focus-within`, et la clé `g` d'un `svg` (formes internes,
//! relevées ici comme des nœuds « virtuels » enfants du `svg`).

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Styles qui descendent aux enfants : le relevé ne les répète pas quand ils
/// valent ceux du parent.
const HERITES: &[&str] = &[
    "color", "caret-color", "fill", "stroke", "font-family", "font-size", "font-weight", "font-style", "line-height", "letter-spacing", "text-transform",
    "text-align", "white-space", "visibility", "cursor", "pointer-events",
];

/// Valeur par défaut d'un style non hérité absent du relevé.
fn defaut(prop: &str) -> Option<&'static str> {
    Some(match prop {
        "background-color" | "outline-color" => "rgba(0, 0, 0, 0)",
        "background-image" | "mask-image" | "box-shadow" | "transform" | "filter" | "backdrop-filter" => "none",
        "opacity" => "1",
        "display" => "inline",
        "position" => "static",
        "visibility" => "visible",
        "transition-duration" => "0s",
        "transition-property" => "all",
        "transition-timing-function" => "ease",
        "align-items" => "normal",
        p if p.starts_with("padding-") || p.starts_with("margin-") || (p.starts_with("border-") && (p.ends_with("-width") || p.ends_with("-radius"))) => "0px",
        p if p.starts_with("border-") && p.ends_with("-color") => "rgba(0, 0, 0, 0)",
        _ => return None,
    })
}

/// Taille du texte d'un nœud : nombre de lignes et boîte du texte.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Txt {
    pub l: u32,
    pub w: f64,
    pub h: f64,
}

/// Forme interne d'un `svg` (clé `g`), en coordonnées relatives au coin du `svg`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forme {
    pub t: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Autres clés (par exemple `fill`), lues comme du texte.
    pub extra: BTreeMap<String, String>,
}

/// Un élément du relevé.
#[derive(Clone, Debug, Default)]
pub struct Noeud {
    pub i: i64,
    pub p: i64,
    pub d: u32,
    pub t: String,
    pub c: Vec<String>,
    pub k: Option<i64>,
    pub r: Option<String>,
    pub a: BTreeMap<String, String>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub vu: Option<[f64; 4]>,
    /// Boîte entière d'une forme rognée (`x y w h` en est alors la partie visible).
    pub brut: Option<[f64; 4]>,
    /// Rang de peinture d'une forme de Ferrocord, du fond vers le dessus, tous calques confondus.
    pub z: Option<i64>,
    /// Nom accessible d'un élément de Ferrocord.
    pub nom: Option<String>,
    pub s: BTreeMap<String, String>,
    pub txt: Option<Txt>,
    pub av: BTreeMap<String, String>,
    pub ap: BTreeMap<String, String>,
    pub g: Vec<Forme>,
    pub calque: Option<i64>,
    /// Nœud fabriqué à la lecture depuis une forme interne `g`.
    pub virtuel: bool,
}

impl Noeud {
    /// Nœud en mémoire (essais, non-régression).
    pub fn nouveau(i: i64, p: i64, t: &str, x: f64, y: f64, w: f64, h: f64) -> Noeud {
        Noeud { i, p, t: t.to_string(), x, y, w, h, ..Noeud::default() }
    }
    pub fn classes(mut self, c: &[&str]) -> Noeud {
        self.c = c.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn style(mut self, k: &str, v: &str) -> Noeud {
        self.s.insert(k.to_string(), v.to_string());
        self
    }
    pub fn attr(mut self, k: &str, v: &str) -> Noeud {
        self.a.insert(k.to_string(), v.to_string());
        self
    }
    pub fn rang(mut self, k: i64) -> Noeud {
        self.k = Some(k);
        self
    }
    pub fn texte(mut self, l: u32, w: f64, h: f64) -> Noeud {
        self.txt = Some(Txt { l, w, h });
        self
    }
    /// Nom accessible : la clé `nom` du nœud, sinon `nom`, `name` ou `aria-label` dans `a`.
    pub fn nom_accessible(&self) -> Option<&str> {
        self.nom.as_deref().or_else(|| self.a.get("nom").or_else(|| self.a.get("name")).or_else(|| self.a.get("aria-label")).map(String::as_str))
    }
    pub fn droite(&self) -> f64 {
        self.x + self.w
    }
    pub fn bas(&self) -> f64 {
        self.y + self.h
    }
}

/// En-tête du relevé.
#[derive(Clone, Debug)]
pub struct Meta {
    pub source: String,
    pub zone: String,
    pub date: String,
    pub fenetre: (f64, f64),
    pub dpr: f64,
    pub classes_racine: Vec<String>,
    pub chemin: String,
    pub pointeur: Option<(f64, f64)>,
    pub ferrocord: String,
}

impl Default for Meta {
    fn default() -> Meta {
        Meta { source: String::new(), zone: String::new(), date: String::new(), fenetre: (1400.0, 860.0), dpr: 1.0, classes_racine: vec![], chemin: String::new(), pointeur: None, ferrocord: String::new() }
    }
}

/// Un relevé complet, avec ses index (parents, enfants).
#[derive(Clone, Debug)]
pub struct Releve {
    pub meta: Meta,
    pub noeuds: Vec<Noeud>,
    parents: Vec<Option<usize>>,
    enfants: Vec<Vec<usize>>,
    survol_explicite: bool,
}

fn nombre(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn texte_de(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn carte(v: &Value, k: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(Value::Object(m)) = v.get(k) {
        for (cle, x) in m {
            if let Some(t) = texte_de(x) {
                out.insert(cle.clone(), t);
            }
        }
    }
    out
}

fn rect4(v: &Value, k: &str) -> Option<[f64; 4]> {
    let a = v.get(k)?.as_array()?;
    if a.len() < 4 {
        return None;
    }
    Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?, a[3].as_f64()?])
}

impl Noeud {
    fn depuis_valeur(v: &Value) -> Noeud {
        let txt = v.get("txt").filter(|t| t.is_object()).map(|t| Txt { l: nombre(t, "l") as u32, w: nombre(t, "w"), h: nombre(t, "h") });
        let g = v
            .get("g")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter(|f| f.is_object())
                    .map(|f| {
                        let mut extra = carte(&Value::Object(serde_json::Map::from_iter([("e".to_string(), f.clone())])), "e");
                        for k in ["t", "x", "y", "w", "h"] {
                            extra.remove(k);
                        }
                        Forme { t: f.get("t").and_then(Value::as_str).unwrap_or("").to_string(), x: nombre(f, "x"), y: nombre(f, "y"), w: nombre(f, "w"), h: nombre(f, "h"), extra }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Noeud {
            i: v.get("i").and_then(Value::as_i64).unwrap_or(-1),
            p: v.get("p").and_then(Value::as_i64).unwrap_or(-1),
            d: v.get("d").and_then(Value::as_u64).unwrap_or(0) as u32,
            t: v.get("t").and_then(Value::as_str).unwrap_or("").to_string(),
            c: v.get("c").and_then(Value::as_array).map(|l| l.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            k: v.get("k").and_then(Value::as_i64),
            r: v.get("r").and_then(Value::as_str).map(str::to_string),
            a: carte(v, "a"),
            x: nombre(v, "x"),
            y: nombre(v, "y"),
            w: nombre(v, "w"),
            h: nombre(v, "h"),
            vu: rect4(v, "vu"),
            brut: rect4(v, "brut"),
            z: v.get("z").and_then(Value::as_i64),
            nom: v.get("nom").and_then(Value::as_str).map(str::to_string),
            s: carte(v, "s"),
            txt,
            av: carte(v, "av"),
            ap: carte(v, "ap"),
            g,
            calque: v.get("calque").and_then(Value::as_i64),
            virtuel: false,
        }
    }
}

impl Meta {
    fn depuis_valeur(v: &Value) -> Meta {
        let paire = |k: &str| v.get(k).and_then(Value::as_array).and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
        let texte = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let dpr = v.get("dpr").and_then(Value::as_f64).filter(|d| *d > 0.0).unwrap_or(1.0);
        Meta {
            source: texte("source"),
            zone: texte("zone"),
            date: texte("date"),
            fenetre: paire("fenetre").unwrap_or((1400.0, 860.0)),
            dpr,
            classes_racine: v.get("classes_racine").and_then(Value::as_array).map(|l| l.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            chemin: texte("chemin"),
            pointeur: paire("pointeur"),
            ferrocord: texte("ferrocord"),
        }
    }
}

impl Releve {
    /// Relevé en mémoire : fabrique les nœuds virtuels des formes `g` et les index.
    pub fn nouveau(meta: Meta, mut noeuds: Vec<Noeud>) -> Releve {
        let mut suivant = noeuds.iter().map(|n| n.i).max().unwrap_or(0) + 1;
        let mut virtuels = vec![];
        for n in &noeuds {
            let mut vus: HashMap<&str, i64> = HashMap::new();
            for f in &n.g {
                // Une forme à boîte nulle ne se voit pas et ne compte pas.
                if f.w <= 0.0 || f.h <= 0.0 {
                    continue;
                }
                let rang = vus.entry(f.t.as_str()).or_insert(0);
                let mut s = BTreeMap::new();
                if let Some(fill) = f.extra.get("fill").filter(|v| v.as_str() != "none") {
                    s.insert("fill".to_string(), fill.clone());
                    s.insert("background-color".to_string(), fill.clone());
                }
                virtuels.push(Noeud { i: suivant, p: n.i, d: n.d + 1, t: f.t.clone(), k: Some(*rang), x: n.x + f.x, y: n.y + f.y, w: f.w, h: f.h, s, virtuel: true, ..Noeud::default() });
                *rang += 1;
                suivant += 1;
            }
        }
        noeuds.extend(virtuels);
        let mut par_id = HashMap::new();
        for (pos, n) in noeuds.iter().enumerate() {
            par_id.insert(n.i, pos);
        }
        let parents: Vec<Option<usize>> = noeuds.iter().enumerate().map(|(pos, n)| par_id.get(&n.p).copied().filter(|p| *p != pos)).collect();
        let mut enfants = vec![Vec::new(); noeuds.len()];
        for (pos, p) in parents.iter().enumerate() {
            if let Some(p) = p {
                enfants[*p].push(pos);
            }
        }
        let survol_explicite = noeuds.iter().any(|n| n.a.get("hover").is_some_and(|v| v == "true") || n.a.get("survol").is_some_and(|v| v == "true"));
        Releve { meta, noeuds, parents, enfants, survol_explicite }
    }

    /// Lit un relevé depuis son texte JSON.
    pub fn depuis_json(texte: &str) -> Result<Releve, String> {
        let v: Value = serde_json::from_str(texte).map_err(|e| format!("JSON illisible : {e}"))?;
        let liste = v.get("noeuds").and_then(Value::as_array).ok_or("relevé sans liste « noeuds »")?;
        let meta = v.get("meta").map(Meta::depuis_valeur).unwrap_or_default();
        Ok(Releve::nouveau(meta, liste.iter().map(Noeud::depuis_valeur).collect()))
    }

    /// Lit un relevé depuis un fichier.
    pub fn lire(chemin: &Path) -> Result<Releve, String> {
        let texte = std::fs::read_to_string(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
        Releve::depuis_json(&texte).map_err(|e| format!("{} : {e}", chemin.display()))
    }

    pub fn parent(&self, pos: usize) -> Option<usize> {
        self.parents[pos]
    }

    pub fn enfants(&self, pos: usize) -> &[usize] {
        &self.enfants[pos]
    }

    /// Ancêtres du plus proche au plus lointain.
    pub fn ancetres(&self, pos: usize) -> Vec<usize> {
        std::iter::successors(self.parents[pos], |&p| self.parents[p]).take(self.noeuds.len()).collect()
    }

    /// Descendants dans l'ordre du document (sans `pos`).
    pub fn descendants(&self, pos: usize) -> Vec<usize> {
        let mut out = vec![];
        let mut pile: Vec<usize> = self.enfants[pos].iter().rev().copied().collect();
        while let Some(n) = pile.pop() {
            if out.len() > self.noeuds.len() {
                break;
            }
            out.push(n);
            pile.extend(self.enfants[n].iter().rev());
        }
        out
    }

    /// Nœud et ses descendants.
    pub fn sous_arbre(&self, pos: usize) -> Vec<usize> {
        let mut v = vec![pos];
        v.extend(self.descendants(pos));
        v
    }

    /// Style calculé : valeur propre, sinon héritée, sinon valeur par défaut.
    pub fn style(&self, pos: usize, prop: &str) -> Option<String> {
        if let Some(v) = self.noeuds[pos].s.get(prop) {
            return Some(v.clone());
        }
        if HERITES.contains(&prop) {
            for a in self.ancetres(pos) {
                if let Some(v) = self.noeuds[a].s.get(prop) {
                    return Some(v.clone());
                }
            }
        }
        defaut(prop).map(str::to_string)
    }

    /// Style en pixels (`"16px"`, `"0.666667px"`) ; `None` pour `normal`, `auto`, `none`.
    pub fn px(&self, pos: usize, prop: &str) -> Option<f64> {
        self.style(pos, prop).and_then(|v| nombre_px(&v))
    }

    /// Le pointeur du relevé est-il dans la boîte du nœud ?
    pub fn pointeur_dans(&self, pos: usize) -> bool {
        let n = &self.noeuds[pos];
        self.meta.pointeur.is_some_and(|(px, py)| px >= n.x && px < n.droite() && py >= n.y && py < n.bas())
    }

    /// Le relevé donne-t-il lui-même les états de survol (sinon on lit le pointeur) ?
    pub fn survol_explicite(&self) -> bool {
        self.survol_explicite
    }

    pub fn aire_fenetre(&self) -> f64 {
        let a = self.meta.fenetre.0 * self.meta.fenetre.1;
        if a > 0.0 { a } else { 1400.0 * 860.0 }
    }
}

/// `"16px"` ou `"16"` en nombre.
pub fn nombre_px(v: &str) -> Option<f64> {
    let v = v.trim();
    v.strip_suffix("px").unwrap_or(v).trim().parse::<f64>().ok().filter(|f| f.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXEMPLE: &str = r#"{"meta":{"zone":"z","dpr":1.5,"fenetre":[100,50],"pointeur":[5,6],"inconnu":{"x":1}},
      "noeuds":[
       {"i":0,"p":-1,"d":0,"t":"body","c":[],"x":0,"y":0,"w":100,"h":50,"s":{"color":"rgb(1, 2, 3)","background-color":"rgb(9, 9, 9)"},"nouveau":[1,2]},
       {"i":1,"p":0,"d":1,"t":"svg","c":["foo_ab12cd"],"x":10,"y":10,"w":32,"h":32,"a":{"hover":"true","viewBox":"0 0 1 1"},
        "g":[{"t":"foreignObject","x":0,"y":0,"w":32,"h":32},{"t":"rect","x":22,"y":22,"w":10,"h":10,"fill":"rgb(35, 165, 89)"},{"t":"rect","x":0,"y":0,"w":0,"h":0}]}
      ]}"#;

    #[test]
    fn cles_inconnues_ignorees_et_styles_herites() {
        let r = Releve::depuis_json(EXEMPLE).unwrap();
        assert_eq!(r.meta.dpr, 1.5);
        assert_eq!(r.meta.pointeur, Some((5.0, 6.0)));
        // Héritage de `color` ; défaut du fond transparent pour un nœud sans fond.
        assert_eq!(r.style(1, "color").as_deref(), Some("rgb(1, 2, 3)"));
        assert_eq!(r.style(1, "background-color").as_deref(), Some("rgba(0, 0, 0, 0)"));
        assert!(r.survol_explicite());
    }

    #[test]
    fn formes_internes_en_noeuds_virtuels_sans_boite_nulle() {
        let r = Releve::depuis_json(EXEMPLE).unwrap();
        let v: Vec<&Noeud> = r.noeuds.iter().filter(|n| n.virtuel).collect();
        assert_eq!(v.len(), 2, "la forme 0 × 0 est ignorée");
        let pastille = v.iter().find(|n| n.t == "rect").unwrap();
        assert_eq!((pastille.x, pastille.y, pastille.w, pastille.h), (32.0, 32.0, 10.0, 10.0));
        assert_eq!(pastille.k, Some(0));
        assert_eq!(pastille.s.get("background-color").map(String::as_str), Some("rgb(35, 165, 89)"));
        assert_eq!(r.parent(r.noeuds.len() - 1), Some(1));
    }

    #[test]
    fn releve_sans_noeuds_refuse() {
        assert!(Releve::depuis_json("{\"meta\":{}}").is_err());
        assert!(Releve::depuis_json("pas du json").is_err());
    }
}
