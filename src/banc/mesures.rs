//! Mesures d'un nœud (taille, retraits, marges, fond effectif, styles, texte,
//! icône), regroupement par variante et médiane, tolérances.
//!
//! Les deux côtés sont mesurés par le même code (`Vue`), seule la lecture des
//! nœuds change : un nœud du client est un élément HTML (styles calculés,
//! `txt`), un nœud de Ferrocord est une sonde ou une forme peinte.

use super::couleur::{NOIR, Rgba};
use super::format::{Releve, nombre_px};
#[cfg(test)]
use super::format::Noeud;
use super::selecteur::Repere;
use std::collections::BTreeMap;

/// Noms de mesures acceptés dans une table d'ancres.
pub const MESURES: &[&str] = &[
    "x", "y", "w", "h", "retrait-g", "retrait-d", "retrait-h", "retrait-b", "marge-g", "marge-d", "marges-h", "pas", "ecart", "fond", "rayons", "bordure", "ombre", "opacite", "texte", "icone",
];

/// États reconnus quand l'ancre n'en déclare pas : `(variante, clé d'état)`.
pub const VARIANTES_PAR_DEFAUT: &[(&str, &str)] = &[("survol", "survol"), ("choisi", "choisi"), ("clavier", "clavier"), ("non-lu", "non-lu"), ("muet", "muet")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cote {
    Client,
    Ferrocord,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boite {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Boite {
    pub fn droite(&self) -> f64 {
        self.x + self.w
    }
    pub fn bas(&self) -> f64 {
        self.y + self.h
    }
    pub fn aire(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }
    pub fn centre(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// Arrondi à la grille de pixels d'un côté : `round(v · dpr) / dpr`.
pub fn arrondir(v: f64, dpr: f64) -> f64 {
    if dpr > 0.0 { (v * dpr).round() / dpr } else { v }
}

/// Valeur mesurée.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num(f64),
    Nums(Vec<f64>),
    Coul(Rgba),
    Txt(String),
}

fn court(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Val {
    pub fn afficher(&self) -> String {
        match self {
            Val::Num(v) => court(*v),
            Val::Nums(l) if l.is_empty() => "aucune".to_string(),
            Val::Nums(l) => l.iter().map(|v| court(*v)).collect::<Vec<_>>().join("/"),
            Val::Coul(c) => c.css(),
            Val::Txt(t) => t.clone(),
        }
    }
}

/// Nature d'une mesure, qui fixe sa tolérance et sa gravité.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Genre {
    Geometrie,
    Rayon,
    Couleur,
    Opacite,
    Exact,
    Discret,
}

#[derive(Clone, Debug)]
pub struct Mesure {
    pub nom: String,
    pub genre: Genre,
    pub val: Val,
    /// Aire de la boîte mesurée (ou de la boîte du texte) : sert à la surface du poids.
    pub aire: f64,
}

/// Tolérances (C.1).
#[derive(Clone, Copy, Debug)]
pub struct Tolerances {
    pub geo: f64,
    pub rayon: f64,
    pub couleur: f64,
    pub opacite: f64,
}

impl Tolerances {
    /// Géométrie : `max(0,5 ; 1/dpr_min)` point.
    pub fn pour(dpr_a: f64, dpr_b: f64) -> Tolerances {
        let d = dpr_a.min(dpr_b).max(0.01);
        Tolerances { geo: (1.0 / d).max(0.5), rayon: 0.5, couleur: 2.0, opacite: 0.02 }
    }
    pub fn de(&self, g: Genre) -> f64 {
        match g {
            Genre::Geometrie => self.geo,
            Genre::Rayon => self.rayon,
            Genre::Couleur => self.couleur,
            Genre::Opacite => self.opacite,
            Genre::Exact | Genre::Discret => 0.0,
        }
    }
}

/// Fond effectif d'un nœud.
#[derive(Clone, Debug, PartialEq)]
pub enum Fond {
    Uni(Rgba),
    /// Dégradé, image, masque : le fond n'est pas comparé.
    NonUni(String),
    NonLu(String),
}

#[derive(Clone, Debug, Default)]
pub struct Sortie {
    pub valeurs: Vec<Mesure>,
    /// Mesures non comparées parce qu'elles dépendent de la largeur du texte.
    pub dependants: Vec<String>,
    pub notes: Vec<String>,
}

pub struct Contexte<'a> {
    pub noms: &'a [String],
    pub parent: Option<usize>,
    /// Boîte au contenu : sa largeur dépend du texte.
    pub contenu: bool,
}

/// Un côté : relevé, rôle des nœuds, origine des positions absolues.
pub struct Vue<'a> {
    pub rel: &'a Releve,
    pub cote: Cote,
    pub origine: (f64, f64),
}

impl<'a> Vue<'a> {
    pub fn dpr(&self) -> f64 {
        self.rel.meta.dpr
    }

    /// Boîte du nœud : chaque valeur arrondie à la grille de ce côté, puis origine retirée.
    pub fn boite(&self, pos: usize) -> Boite {
        let n = &self.rel.noeuds[pos];
        let d = self.dpr();
        // Forme rognée de Ferrocord : la boîte entière, comme l'élément entier du client.
        let (x, y, w, h) = match (self.cote, n.brut) {
            (Cote::Ferrocord, Some([bx, by, bw, bh])) => (bx, by, bw, bh),
            _ => (n.x, n.y, n.w, n.h),
        };
        Boite { x: arrondir(x, d) - self.origine.0, y: arrondir(y, d) - self.origine.1, w: arrondir(w, d), h: arrondir(h, d) }
    }

    fn couleur_de(&self, pos: usize, prop: &str) -> Option<Option<Rgba>> {
        let s = self.rel.style(pos, prop)?;
        Some(Rgba::analyser(&s))
    }

    /// Fond effectif : le fond propre composé sur les fonds dessous.
    pub fn fond(&self, pos: usize) -> Fond {
        match self.cote {
            Cote::Client => self.fond_client(pos),
            Cote::Ferrocord => self.fond_ferrocord(pos),
        }
    }

    fn fond_client(&self, pos: usize) -> Fond {
        let rel = self.rel;
        let mut couches = vec![];
        let chaine = std::iter::once(pos).chain(rel.ancetres(pos));
        for p in chaine {
            for prop in ["background-image", "mask-image"] {
                if let Some(v) = rel.style(p, prop)
                    && !matches!(v.trim(), "none" | "")
                {
                    return Fond::NonUni(if v.contains("gradient") { "dégradé".into() } else { format!("{prop} {}", v.chars().take(12).collect::<String>()) });
                }
            }
            match self.couleur_de(p, "background-color") {
                Some(Some(c)) if c.a > 0.0 => {
                    couches.push(c);
                    if c.a >= 0.999 {
                        break;
                    }
                }
                Some(None) => return Fond::NonLu(rel.style(p, "background-color").unwrap_or_default()),
                _ => {}
            }
        }
        Fond::Uni(couches.iter().rev().fold(NOIR, |acc, c| c.sur(acc)))
    }

    /// Fond d'un nœud de Ferrocord : les formes qui contiennent son centre et sont peintes avant lui.
    ///
    /// Dans l'export, tout est rattaché à la racine : le fond d'une colonne n'est pas un ancêtre.
    /// « Avant » se lit par `z` (formes) ; un élément (sans `z`) est au-dessus des formes de son
    /// calque et des calques inférieurs. Sans `z` ni calque, c'est l'ordre du fichier.
    fn fond_ferrocord(&self, pos: usize) -> Fond {
        let rel = self.rel;
        let n = &rel.noeuds[pos];
        let (cx, cy) = (n.x + n.w / 2.0, n.y + n.h / 2.0);
        let mut couches: Vec<(f64, Rgba)> = vec![];
        // Une forme qui recouvre sa sonde et porte la même couleur est la même couche.
        let double_sonde = |q: usize| {
            let m = &rel.noeuds[q];
            m.t == "rect"
                && rel.parent(q).is_some_and(|p| {
                    let sp = &rel.noeuds[p];
                    sp.t == "sonde" && sp.s.get("background-color") == m.s.get("background-color") && (sp.x - m.x).abs() <= 1.0 && (sp.y - m.y).abs() <= 1.0 && (sp.w - m.w).abs() <= 1.0 && (sp.h - m.h).abs() <= 1.0
                })
        };
        for q in 0..rel.noeuds.len() {
            let m = &rel.noeuds[q];
            if q == pos {
                continue;
            }
            let dessous = match (m.z, n.z) {
                (Some(mz), Some(nz)) => mz < nz,
                // Un élément n'a pas de `z` : les calques inférieurs sont dessous ; dans son propre
                // calque, seules les formes qui le contiennent en entier (son fond, celui de sa colonne).
                (Some(_), None) => match (m.calque, n.calque) {
                    (Some(mc), Some(nc)) if mc < nc => true,
                    (Some(mc), Some(nc)) if mc == nc => m.x - 1.0 <= n.x && m.y - 1.0 <= n.y && m.droite() + 1.0 >= n.droite() && m.bas() + 1.0 >= n.bas(),
                    (Some(_), Some(_)) => false,
                    _ => q < pos,
                },
                (None, _) => q < pos,
            };
            if !dessous {
                continue;
            }
            let contient = match m.t.as_str() {
                "cercle" => {
                    let (rx, ry) = (m.w / 2.0, m.h / 2.0);
                    rx > 0.0 && ry > 0.0 && ((cx - (m.x + rx)) / rx).powi(2) + ((cy - (m.y + ry)) / ry).powi(2) <= 1.0
                }
                _ => cx >= m.x && cx < m.droite() && cy >= m.y && cy < m.bas(),
            };
            if !contient {
                continue;
            }
            if matches!(m.t.as_str(), "image" | "maillage") {
                return Fond::NonUni("image".into());
            }
            if !matches!(m.t.as_str(), "sonde" | "rect" | "a11y" | "cercle") {
                continue;
            }
            let Some(brut) = m.s.get("background-color") else { continue };
            let Some(c) = Rgba::analyser(brut) else { return Fond::NonLu(brut.clone()) };
            if c.a <= 0.0 {
                continue;
            }
            if double_sonde(q) {
                continue;
            }
            couches.push((m.z.map_or(q as f64 - 1e9, |z| z as f64), c));
        }
        couches.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut acc = couches.iter().fold(NOIR, |acc, (_, c)| c.sur(acc));
        // Le fond propre du nœud, par-dessus.
        if let Some(brut) = n.s.get("background-color").filter(|_| !double_sonde(pos)) {
            match Rgba::analyser(brut) {
                Some(c) if c.a > 0.0 => acc = c.sur(acc),
                Some(_) => {}
                None => return Fond::NonLu(brut.clone()),
            }
        }
        Fond::Uni(acc)
    }

    /// Nœud qui porte le texte : le nœud lui-même ou son premier descendant.
    pub fn noeud_texte(&self, pos: usize) -> Option<usize> {
        let rel = self.rel;
        rel.sous_arbre(pos).into_iter().find(|&q| match self.cote {
            Cote::Client => rel.noeuds[q].txt.is_some() && rel.style(q, "visibility").as_deref() != Some("hidden"),
            Cote::Ferrocord => rel.noeuds[q].t == "texte",
        })
    }

    pub fn noeud_icone(&self, pos: usize) -> Option<usize> {
        let rel = self.rel;
        rel.sous_arbre(pos).into_iter().find(|&q| {
            let t = rel.noeuds[q].t.as_str();
            match self.cote {
                Cote::Client => matches!(t, "svg" | "img") && !rel.noeuds[q].virtuel,
                Cote::Ferrocord => t == "icone",
            }
        })
    }

    /// Boîte du texte d'un nœud texte. Côté client, la boîte est estimée :
    /// à l'intérieur des marges, en haut, ou centrée si le nœud est un flex centré.
    pub fn boite_texte(&self, tpos: usize) -> Option<Boite> {
        let rel = self.rel;
        match self.cote {
            Cote::Ferrocord => Some(self.boite(tpos)),
            Cote::Client => {
                let n = &rel.noeuds[tpos];
                let t = n.txt.as_ref()?;
                let b = self.boite(tpos);
                let p = |prop: &str| rel.px(tpos, prop).unwrap_or(0.0);
                let (pl, pr, pt, pb) = (p("padding-left"), p("padding-right"), p("padding-top"), p("padding-bottom"));
                let flex_centre = rel.style(tpos, "display").is_some_and(|d| d.contains("flex")) && rel.style(tpos, "align-items").as_deref() == Some("center");
                let h = arrondir(t.h, self.dpr());
                let y = if flex_centre { b.y + pt + (b.h - pt - pb - h) / 2.0 } else { b.y + pt };
                Some(Boite { x: b.x + pl, y, w: arrondir(t.w, self.dpr()).min((b.w - pl - pr).max(0.0)), h })
            }
        }
    }

    /// La boîte du client épouse-t-elle son texte (`w ≈ txt.w + paddings`, ±1) ?
    pub fn contenu_detecte(&self, pos: usize) -> bool {
        let n = &self.rel.noeuds[pos];
        let Some(t) = &n.txt else { return false };
        let p = |prop: &str| self.rel.px(pos, prop).unwrap_or(0.0);
        (n.w - (t.w + p("padding-left") + p("padding-right"))).abs() <= 1.0
    }

    /// Boîte du premier contenu (texte, icône, avatar) dans le nœud.
    pub fn premier_contenu(&self, pos: usize) -> Option<Boite> {
        let rel = self.rel;
        for q in rel.sous_arbre(pos) {
            let n = &rel.noeuds[q];
            match self.cote {
                Cote::Client => {
                    if matches!(n.t.as_str(), "svg" | "img") && n.w > 0.0 && !n.virtuel {
                        return Some(self.boite(q));
                    }
                    if n.txt.is_some() && !rel.descendants(q).iter().any(|&d| rel.noeuds[d].txt.is_some()) {
                        return self.boite_texte(q);
                    }
                }
                Cote::Ferrocord => {
                    if matches!(n.t.as_str(), "texte" | "icone" | "image" | "cercle") && n.w > 0.0 {
                        return Some(self.boite(q));
                    }
                }
            }
        }
        None
    }

    pub(crate) fn rayons(&self, pos: usize) -> Vec<f64> {
        let b = self.boite(pos);
        let max = b.w.min(b.h) / 2.0;
        ["top-left", "top-right", "bottom-right", "bottom-left"]
            .iter()
            .map(|c| {
                let v = self.rel.style(pos, &format!("border-{c}-radius")).unwrap_or_default();
                let v = v.split_whitespace().next().unwrap_or("0");
                let r = match v.strip_suffix('%') {
                    Some(p) => p.parse::<f64>().unwrap_or(0.0) / 100.0 * b.w.min(b.h),
                    None => nombre_px(v).unwrap_or(0.0),
                };
                r.min(max).max(0.0)
            })
            .collect()
    }

    pub(crate) fn bordures(&self, pos: usize) -> (Vec<f64>, Option<Rgba>) {
        let d = self.dpr();
        let cotes = ["top", "right", "bottom", "left"];
        let largeurs: Vec<f64> = cotes
            .iter()
            .map(|c| {
                if self.rel.style(pos, &format!("border-{c}-style")).as_deref() == Some("none") {
                    return 0.0;
                }
                arrondir(self.rel.px(pos, &format!("border-{c}-width")).unwrap_or(0.0), d)
            })
            .collect();
        let couleur = cotes.iter().zip(&largeurs).find(|(_, w)| **w > 0.0).and_then(|(c, _)| self.couleur_de(pos, &format!("border-{c}-color")).flatten());
        (largeurs, couleur)
    }

    /// Mesures demandées pour un nœud.
    pub fn mesurer_noeud(&self, pos: usize, ctx: &Contexte<'_>) -> Sortie {
        let mut s = Sortie::default();
        let b = self.boite(pos);
        let aire = b.aire();
        let pb = ctx.parent.map(|p| self.boite(p));
        let mut noms: Vec<&str> = ctx.noms.iter().map(String::as_str).collect();
        if ctx.contenu && !noms.contains(&"marges-h") {
            noms.push("marges-h");
        }
        macro_rules! push {
            ($nom:expr, $genre:expr, $val:expr, $aire:expr) => {
                s.valeurs.push(Mesure { nom: $nom.to_string(), genre: $genre, val: $val, aire: $aire })
            };
        }
        for nom in noms {
            match nom {
                "x" => push!("x", Genre::Geometrie, Val::Num(b.x), aire),
                "y" => push!("y", Genre::Geometrie, Val::Num(b.y), aire),
                "w" if ctx.contenu => s.dependants.push("w".into()),
                "w" => push!("w", Genre::Geometrie, Val::Num(b.w), aire),
                "h" => push!("h", Genre::Geometrie, Val::Num(b.h), aire),
                "retrait-g" => {
                    if let Some(p) = pb {
                        push!("retrait-g", Genre::Geometrie, Val::Num(b.x - p.x), aire);
                    }
                }
                "retrait-d" if ctx.contenu => s.dependants.push("retrait-d".into()),
                "retrait-d" => {
                    if let Some(p) = pb {
                        push!("retrait-d", Genre::Geometrie, Val::Num(p.droite() - b.droite()), aire);
                    }
                }
                "retrait-h" => {
                    if let Some(p) = pb {
                        push!("retrait-h", Genre::Geometrie, Val::Num(b.y - p.y), aire);
                    }
                }
                "retrait-b" => {
                    if let Some(p) = pb {
                        push!("retrait-b", Genre::Geometrie, Val::Num(p.bas() - b.bas()), aire);
                    }
                }
                "marge-g" => {
                    if let Some(c) = self.premier_contenu(pos) {
                        push!("marge-g", Genre::Geometrie, Val::Num(c.x - b.x), aire);
                    }
                }
                "marge-d" if ctx.contenu => s.dependants.push("marge-d".into()),
                "marge-d" => {
                    if let Some(c) = self.premier_contenu(pos) {
                        push!("marge-d", Genre::Geometrie, Val::Num(b.droite() - c.droite()), aire);
                    }
                }
                "marges-h" => {
                    if let Some(t) = self.noeud_texte(pos).and_then(|t| self.boite_texte(t)) {
                        push!("marges-h", Genre::Geometrie, Val::Num(b.w - t.w), aire);
                    }
                }
                "fond" => match self.fond(pos) {
                    Fond::Uni(c) => push!("fond", Genre::Couleur, Val::Coul(c), aire),
                    Fond::NonUni(m) => s.notes.push(format!("fond non uni ({m})")),
                    Fond::NonLu(m) => s.notes.push(format!("couleur non lue ({m})")),
                },
                "rayons" => push!("rayons", Genre::Rayon, Val::Nums(self.rayons(pos)), aire),
                "bordure" => {
                    let (l, c) = self.bordures(pos);
                    push!("bordure", Genre::Geometrie, Val::Nums(l), aire);
                    if let (Some(c), Fond::Uni(f)) = (c, self.fond(pos)) {
                        push!("bordure.couleur", Genre::Couleur, Val::Coul(c.sur(f)), aire);
                    }
                }
                "ombre" => {
                    let brut = self.rel.style(pos, "box-shadow").unwrap_or_default();
                    match analyser_ombre(&brut) {
                        Some((g, c)) => {
                            push!("ombre", Genre::Rayon, Val::Nums(g.to_vec()), aire);
                            push!("ombre.couleur", Genre::Couleur, Val::Coul(c), aire);
                        }
                        None if brut.trim() == "none" || brut.trim().is_empty() => push!("ombre", Genre::Rayon, Val::Nums(vec![]), aire),
                        None => s.notes.push(format!("ombre non lue ({})", brut.chars().take(40).collect::<String>())),
                    }
                }
                "opacite" => push!("opacite", Genre::Opacite, Val::Num(self.rel.style(pos, "opacity").and_then(|v| v.parse().ok()).unwrap_or(1.0)), aire),
                "texte" => self.mesures_texte(pos, &b, &mut s, ctx),
                "icone" => self.mesures_icone(pos, &b, &mut s),
                _ => {}
            }
        }
        s
    }

    fn mesures_texte(&self, pos: usize, b: &Boite, s: &mut Sortie, ctx: &Contexte<'_>) {
        let rel = self.rel;
        let Some(t) = self.noeud_texte(pos) else {
            s.valeurs.push(Mesure { nom: "texte.present".into(), genre: Genre::Discret, val: Val::Txt("non".into()), aire: b.aire() });
            return;
        };
        let Some(tb) = self.boite_texte(t) else { return };
        let aire = tb.aire();
        let mut p = |nom: &str, genre, val| s.valeurs.push(Mesure { nom: nom.to_string(), genre, val, aire });
        p("texte.present", Genre::Discret, Val::Txt("oui".into()));
        if let Some(v) = rel.px(t, "font-size") {
            p("texte.taille", Genre::Exact, Val::Num(v));
        }
        if let Some(v) = rel.px(t, "line-height") {
            p("texte.interligne", Genre::Rayon, Val::Num(v));
        }
        if let Some(w) = rel.style(t, "font-weight") {
            let n = match w.as_str() {
                "normal" => Some(400.0),
                "bold" => Some(700.0),
                autre => autre.parse::<f64>().ok(),
            };
            if let Some(n) = n {
                p("texte.graisse", Genre::Exact, Val::Num((n / 100.0).round() * 100.0));
            }
        }
        if let (Some(Some(c)), Fond::Uni(f)) = (self.couleur_de(t, "color"), self.fond(t)) {
            p("texte.couleur", Genre::Couleur, Val::Coul(c.sur(f)));
        }
        p("texte.marge-g", Genre::Geometrie, Val::Num(tb.x - b.x));
        p("texte.dy", Genre::Geometrie, Val::Num(tb.centre().1 - b.centre().1));
        if !ctx.contenu
            && let Some(l) = rel.noeuds[t].txt.as_ref().map(|x| x.l)
        {
            p("texte.lignes", Genre::Discret, Val::Txt(l.to_string()));
        }
    }

    fn mesures_icone(&self, pos: usize, b: &Boite, s: &mut Sortie) {
        let Some(i) = self.noeud_icone(pos) else {
            s.valeurs.push(Mesure { nom: "icone.present".into(), genre: Genre::Discret, val: Val::Txt("non".into()), aire: b.aire() });
            return;
        };
        let ib = self.boite(i);
        let aire = ib.aire();
        let mut p = |nom: &str, genre, val| s.valeurs.push(Mesure { nom: nom.to_string(), genre, val, aire });
        p("icone.present", Genre::Discret, Val::Txt("oui".into()));
        p("icone.w", Genre::Geometrie, Val::Num(ib.w));
        p("icone.h", Genre::Geometrie, Val::Num(ib.h));
        p("icone.retrait-g", Genre::Geometrie, Val::Num(ib.x - b.x));
        p("icone.retrait-h", Genre::Geometrie, Val::Num(ib.y - b.y));
        let prop = match self.cote {
            Cote::Client if self.rel.style(i, "fill").is_some_and(|f| f != "none") => "fill",
            _ => "color",
        };
        if let (Some(Some(c)), Fond::Uni(f)) = (self.couleur_de(i, prop), self.fond(i)) {
            p("icone.couleur", Genre::Couleur, Val::Coul(c.sur(f)));
        }
    }
}

/// Première ombre : `([dx, dy, flou, étalement], couleur)`, la couleur pouvant
/// venir avant ou après les longueurs. `None` : « none », « inset » ou illisible.
pub fn analyser_ombre(brut: &str) -> Option<([f64; 4], Rgba)> {
    // Première ombre : coupe à la première virgule hors parenthèses.
    let (mut prof, mut fin) = (0i32, brut.len());
    for (i, ch) in brut.char_indices() {
        match ch {
            '(' => prof += 1,
            ')' => prof -= 1,
            ',' if prof == 0 => {
                fin = i;
                break;
            }
            _ => {}
        }
    }
    let premiere = &brut[..fin];
    let (mut jetons, mut cur, mut prof) = (vec![], String::new(), 0i32);
    for ch in premiere.chars() {
        match ch {
            '(' => prof += 1,
            ')' => prof -= 1,
            _ => {}
        }
        if ch.is_whitespace() && prof == 0 {
            if !cur.is_empty() {
                jetons.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        jetons.push(cur);
    }
    let (mut couleur, mut longueurs) = (None, vec![]);
    for j in &jetons {
        if j == "inset" {
            return None;
        } else if let Some(v) = nombre_px(j) {
            longueurs.push(v);
        } else if let Some(c) = Rgba::analyser(j) {
            couleur = Some(c);
        } else if j != "none" {
            return None;
        }
    }
    if longueurs.len() < 2 {
        return None;
    }
    let l = |i: usize| longueurs.get(i).copied().unwrap_or(0.0);
    Some(([l(0), l(1), l(2), l(3)], couleur.unwrap_or(Rgba::new(0.0, 0.0, 0.0, 1.0))))
}

// -------------------------------------------------------------- variantes

/// L'état `cle` est-il actif sur ce nœud ?
pub fn cle_active(rel: &Releve, pos: usize, cle: &str) -> bool {
    let a = &rel.noeuds[pos].a;
    let vrai = |k: &str| a.get(k).is_some_and(|v| v != "false" && !v.is_empty());
    match cle {
        "survol" | "hover" => vrai("hover") || vrai("survol") || (!rel.survol_explicite() && rel.pointeur_dans(pos)),
        "clavier" | "focus-visible" | "focus" => vrai("focus-visible") || vrai("focus"),
        "actif" | "active" => vrai("active"),
        "choisi" => vrai("choisi") || vrai("aria-selected"),
        k => vrai(k),
    }
}

/// Variante d'un nœud : les états actifs réunis par `+`, sinon `repos`.
pub fn variante_de(rel: &Releve, pos: usize, specs: &[(String, String)]) -> String {
    let mut noms: Vec<&str> = specs.iter().filter(|(_, k)| cle_active(rel, pos, k)).map(|(n, _)| n.as_str()).collect();
    noms.sort_unstable();
    noms.dedup();
    if noms.is_empty() { "repos".to_string() } else { noms.join("+") }
}

pub fn variantes_effectives(declarees: &[(String, String)]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = declarees.to_vec();
    for (n, k) in VARIANTES_PAR_DEFAUT {
        if !v.iter().any(|(x, _)| x == n) {
            v.push(((*n).to_string(), (*k).to_string()));
        }
    }
    v
}

// ------------------------------------------------------------ agrégation

/// Mesure agrégée (médiane) d'un groupe d'instances.
#[derive(Clone, Debug)]
pub struct Agr {
    pub nom: String,
    pub genre: Genre,
    pub val: Val,
    pub aire: f64,
    pub n: usize,
    /// Plus petite et plus grande valeur affichées, si le groupe est hétérogène.
    pub etendue: Option<(String, String)>,
}

fn med(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

fn mediane_val(vals: &[&Val]) -> Val {
    match vals[0] {
        Val::Num(_) => Val::Num(med(vals.iter().filter_map(|v| if let Val::Num(x) = v { Some(*x) } else { None }).collect())),
        Val::Nums(first) => {
            let longueur = first.len();
            let l: Vec<&Vec<f64>> = vals.iter().filter_map(|v| if let Val::Nums(x) = v { Some(x).filter(|x| x.len() == longueur) } else { None }).collect();
            Val::Nums((0..longueur).map(|i| med(l.iter().map(|x| x[i]).collect())).collect())
        }
        Val::Coul(_) => {
            let c: Vec<Rgba> = vals.iter().filter_map(|v| if let Val::Coul(x) = v { Some(*x) } else { None }).collect();
            let ch = |f: fn(&Rgba) -> f64| med(c.iter().map(f).collect());
            Val::Coul(Rgba::new(ch(|c| c.r), ch(|c| c.g), ch(|c| c.b), ch(|c| c.a)))
        }
        Val::Txt(_) => {
            let mut freq: Vec<(&String, usize)> = vec![];
            for v in vals {
                if let Val::Txt(t) = v {
                    match freq.iter_mut().find(|(x, _)| *x == t) {
                        Some((_, n)) => *n += 1,
                        None => freq.push((t, 1)),
                    }
                }
            }
            let meilleur = freq.iter().fold(None::<&(&String, usize)>, |m, f| if m.is_none_or(|m| f.1 > m.1) { Some(f) } else { m });
            Val::Txt(meilleur.map(|(t, _)| (*t).clone()).unwrap_or_default())
        }
    }
}

fn etendue(genre: Genre, vals: &[&Val], tol: &Tolerances) -> Option<(String, String)> {
    let t = tol.de(genre);
    match vals[0] {
        Val::Num(_) => {
            let v: Vec<f64> = vals.iter().filter_map(|v| if let Val::Num(x) = v { Some(*x) } else { None }).collect();
            let (mn, mx) = (v.iter().copied().fold(f64::INFINITY, f64::min), v.iter().copied().fold(f64::NEG_INFINITY, f64::max));
            (mx - mn > t + 1e-9).then(|| (court(mn), court(mx)))
        }
        Val::Nums(first) => {
            let l: Vec<&Vec<f64>> = vals.iter().filter_map(|v| if let Val::Nums(x) = v { Some(x).filter(|x| x.len() == first.len()) } else { None }).collect();
            let col = |j: usize, f: fn(f64, f64) -> f64, init: f64| l.iter().map(|x| x[j]).fold(init, f);
            let hetero = (0..first.len()).any(|j| col(j, f64::max, f64::NEG_INFINITY) - col(j, f64::min, f64::INFINITY) > t + 1e-9);
            hetero.then(|| {
                (
                    Val::Nums((0..first.len()).map(|j| col(j, f64::min, f64::INFINITY)).collect()).afficher(),
                    Val::Nums((0..first.len()).map(|j| col(j, f64::max, f64::NEG_INFINITY)).collect()).afficher(),
                )
            })
        }
        Val::Coul(_) => {
            let c: Vec<Rgba> = vals.iter().filter_map(|v| if let Val::Coul(x) = v { Some(*x) } else { None }).collect();
            let (mn, mx) = c.iter().fold((c[0], c[0]), |(mn, mx), x| (if x.oklab()[0] < mn.oklab()[0] { *x } else { mn }, if x.oklab()[0] > mx.oklab()[0] { *x } else { mx }));
            (!mn.proche(mx, t)).then(|| (mn.css(), mx.css()))
        }
        Val::Txt(_) => {
            let d: Vec<String> = vals.iter().filter_map(|v| if let Val::Txt(x) = v { Some(x.clone()) } else { None }).collect();
            let premier = d.first()?.clone();
            d.iter().find(|x| **x != premier).map(|autre| (premier, autre.clone()))
        }
    }
}

/// Médiane de chaque mesure sur les instances d'un groupe, avec contrôle d'homogénéité.
pub fn agreger(instances: &[Vec<Mesure>], tol: &Tolerances) -> Vec<Agr> {
    let mut noms: Vec<(&str, Genre)> = vec![];
    for i in instances {
        for m in i {
            if !noms.iter().any(|(n, _)| *n == m.nom) {
                noms.push((&m.nom, m.genre));
            }
        }
    }
    noms.into_iter()
        .map(|(nom, genre)| {
            let groupe: Vec<&Mesure> = instances.iter().filter_map(|i| i.iter().find(|m| m.nom == nom)).collect();
            let vals: Vec<&Val> = groupe.iter().map(|m| &m.val).collect();
            Agr { nom: nom.to_string(), genre, val: mediane_val(&vals), aire: med(groupe.iter().map(|m| m.aire).collect()), n: groupe.len(), etendue: etendue(genre, &vals, tol) }
        })
        .collect()
}

/// Résultat de [`mesurer`] pour une variante.
#[derive(Clone, Debug)]
pub struct MesureVariante {
    pub variante: String,
    pub instances: usize,
    pub valeurs: Vec<Agr>,
}

/// Mesure un relevé de Ferrocord en mémoire, sans fichier ni table d'ancres :
/// `repere` suit la grammaire des repères (`sonde:salons.ligne`), `mesures` sont
/// des noms de [`MESURES`]. Les nœuds trouvés sont regroupés par variante
/// (survol, choisi…) et chaque mesure est la médiane du groupe.
/// Les positions absolues sont celles du relevé (origine : coin de la fenêtre).
pub fn mesurer(rel: &Releve, repere: &str, mesures: &[&str]) -> Result<Vec<MesureVariante>, String> {
    let repere = Repere::analyser(repere)?;
    let res = repere.resoudre(rel);
    if res.noeuds.is_empty() {
        return Err(res.diagnostics.iter().map(|d| d.message()).collect::<Vec<_>>().join(" ; "));
    }
    if let Some(m) = mesures.iter().find(|m| !MESURES.contains(m)) {
        return Err(format!("mesure inconnue « {m} »"));
    }
    let noms: Vec<String> = mesures.iter().map(|m| (*m).to_string()).collect();
    let vue = Vue { rel, cote: Cote::Ferrocord, origine: (0.0, 0.0) };
    let specs = variantes_effectives(&[]);
    let tol = Tolerances::pour(rel.meta.dpr, rel.meta.dpr);
    let mut groupes: BTreeMap<String, Vec<Vec<Mesure>>> = BTreeMap::new();
    for pos in res.noeuds {
        let s = vue.mesurer_noeud(pos, &Contexte { noms: &noms, parent: None, contenu: false });
        groupes.entry(variante_de(rel, pos, &specs)).or_default().push(s.valeurs);
    }
    Ok(groupes.into_iter().map(|(variante, inst)| MesureVariante { variante, instances: inst.len(), valeurs: agreger(&inst, &tol) }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banc::format::Meta;

    fn meta(dpr: f64) -> Meta {
        Meta { dpr, ..Meta::default() }
    }

    fn noms(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arrondi_a_la_grille_de_chaque_cote() {
        // Client à l'échelle 1,5 : 10,2 → 15,3 pixels → 15 → 10,0. Ferrocord à l'échelle 1 : 10,4 → 10.
        let c = Releve::nouveau(meta(1.5), vec![Noeud::nouveau(0, -1, "div", 10.2, 0.0, 374.67, 68.67)]);
        let f = Releve::nouveau(meta(1.0), vec![Noeud::nouveau(0, -1, "sonde", 10.4, 0.0, 375.0, 69.0)]);
        let (vc, vf) = (Vue { rel: &c, cote: Cote::Client, origine: (0.0, 0.0) }, Vue { rel: &f, cote: Cote::Ferrocord, origine: (0.0, 0.0) });
        assert_eq!(vc.boite(0).x, 10.0);
        assert_eq!(vf.boite(0).x, 10.0);
        assert!((vc.boite(0).w - 374.6667).abs() < 1e-3);
        assert_eq!(vf.boite(0).w, 375.0);
        let tol = Tolerances::pour(1.5, 1.0);
        assert_eq!(tol.geo, 1.0, "la grille la plus grossière fixe la tolérance");
        assert!((Tolerances::pour(1.5, 1.5).geo - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(Tolerances::pour(4.0, 4.0).geo, 0.5);
        // Un filet d'un pixel à 1,5 : 0,666667 → 1 pixel → 0,6667.
        assert!((arrondir(0.666667, 1.5) - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn fond_effectif_client_compose_sur_les_ancetres() {
        let r = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 100.0, 100.0).style("background-color", "rgb(0, 0, 100)"),
                Noeud::nouveau(1, 0, "div", 0.0, 0.0, 50.0, 50.0).style("background-color", "rgba(255, 0, 0, 0.5)"),
                Noeud::nouveau(2, 1, "div", 0.0, 0.0, 20.0, 20.0),
                Noeud::nouveau(3, 1, "div", 0.0, 0.0, 20.0, 20.0).style("background-image", "linear-gradient(90deg, red, blue)"),
                Noeud::nouveau(4, 1, "div", 0.0, 0.0, 20.0, 20.0).style("background-color", "color-mix(in srgb, red, blue)"),
                Noeud::nouveau(5, 0, "div", 0.0, 0.0, 20.0, 20.0).style("background-color", "oklab(1 0 0)"),
            ],
        );
        let v = Vue { rel: &r, cote: Cote::Client, origine: (0.0, 0.0) };
        assert_eq!(v.fond(0), Fond::Uni(Rgba::new(0.0, 0.0, 100.0, 1.0)));
        match v.fond(2) {
            Fond::Uni(c) => assert_eq!(c.octets(), [128, 0, 50], "rouge à moitié sur le bleu du corps"),
            autre => panic!("{autre:?}"),
        }
        assert!(matches!(v.fond(3), Fond::NonUni(m) if m == "dégradé"));
        assert!(matches!(v.fond(4), Fond::NonLu(_)));
        assert_eq!(v.fond(5), Fond::Uni(Rgba::new(255.0, 255.0, 255.0, 1.0)), "un fond opaque coupe la chaîne");
    }

    #[test]
    fn fond_effectif_ferrocord_compose_les_formes_dessous_sans_doubler_la_sonde() {
        // Positions : 0 sonde translucide, 1 sa forme (même couleur, même boîte), 2 forme rouge, 3 sonde dans la forme rouge, 4 sonde translucide hors de la forme rouge.
        let r = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(1, -1, "sonde", 0.0, 0.0, 100.0, 100.0).classes(&["fenetre"]).style("background-color", "rgba(0, 0, 100, 0.5)"),
                Noeud::nouveau(2, 1, "rect", 0.0, 0.0, 100.0, 100.0).style("background-color", "rgba(0, 0, 100, 0.5)"),
                Noeud::nouveau(3, 1, "rect", 0.0, 0.0, 50.0, 50.0).style("background-color", "rgba(255, 0, 0, 0.5)"),
                Noeud::nouveau(4, 1, "sonde", 10.0, 10.0, 20.0, 20.0).classes(&["ligne"]),
                Noeud::nouveau(5, 1, "sonde", 80.0, 80.0, 10.0, 10.0).classes(&["coin"]).style("background-color", "rgba(0, 255, 0, 0.5)"),
            ],
        );
        let v = Vue { rel: &r, cote: Cote::Ferrocord, origine: (0.0, 0.0) };
        let octets = |pos: usize| match v.fond(pos) {
            Fond::Uni(c) => c.octets(),
            autre => panic!("{autre:?}"),
        };
        assert_eq!(octets(1), [0, 0, 50], "la forme qui double la sonde ne compte qu'une fois (deux fois : 75)");
        assert_eq!(octets(2), [128, 0, 25], "rouge à moitié sur le bleu à moitié sur le noir");
        assert_eq!(octets(3), [128, 0, 25]);
        assert_eq!(octets(4), [0, 128, 25], "vert à moitié sur la sonde de fenêtre, hors de la forme rouge");
    }

    /// Nœuds écrits comme l'export réel : tout est rattaché à la racine (`p` : 0, absente),
    /// les formes portent `z` et `calque`, le nom accessible est une clé du nœud.
    const EXPORT_REEL: &str = r#"{"meta":{"source":"ferrocord","dpr":1.5,"fenetre":[400,300],"theme":"x","formes_non_lues":0,"ferrocord":"0"},
      "noeuds":[
       {"i":1,"p":0,"d":1,"t":"rect","x":0,"y":0,"w":400,"h":300,"z":0,"calque":0,"s":{"background-color":"rgb(0, 0, 100)"}},
       {"i":2,"p":0,"d":1,"t":"rect","x":10,"y":10,"w":100,"h":100,"z":1,"calque":0,"s":{"background-color":"rgba(255, 0, 0, 0.5)"}},
       {"i":4,"p":0,"d":1,"t":"texte","x":24,"y":24,"w":30,"h":16,"z":2,"calque":0,"txt":{"l":1,"w":30,"h":16},"mixte":true,"s":{"color":"rgb(255, 255, 255)","font-size":"16px"}},
       {"i":5,"p":0,"d":1,"t":"rect","x":0,"y":0,"w":60,"h":60,"z":3,"calque":0,"s":{"background-color":"rgb(9, 9, 9)"}},
       {"i":6,"p":0,"d":1,"t":"rect","x":15,"y":15,"w":200,"h":200,"z":4,"calque":1,"s":{"background-color":"rgb(0, 200, 0)"}},
       {"i":7,"p":0,"d":1,"t":"texte","x":30,"y":30,"w":30,"h":16,"z":5,"calque":1,"txt":{"l":1,"w":30,"h":16},"s":{"color":"rgb(255, 255, 255)"}},
       {"i":8,"p":0,"d":1,"t":"rect","x":300,"y":200,"w":50,"h":50,"z":6,"calque":0,"brut":[300,200,50,80],"s":{"box-shadow":"0px 12px 24px 0px rgba(0, 0, 0, 0.239), 0px 1px 2px 0px rgba(0, 0, 0, 0.1)","tint":"rgb(1, 2, 3)"},"pts":[[0,0]],"n":3,"ferme":true},
       {"i":3,"p":0,"d":1,"t":"a11y","r":"button","nom":"Amis en ligne","x":20,"y":20,"w":50,"h":30,"calque":0,"a":{"aria-selected":"true"}}
      ]}"#;

    #[test]
    fn nom_accessible_au_niveau_du_noeud() {
        let r = Releve::depuis_json(EXPORT_REEL).unwrap();
        let trouve = |s: &str| Repere::analyser(s).unwrap().resoudre(&r).noeuds;
        assert_eq!(trouve("a11y:button[nom^=Amis]").len(), 1, "le nom est lu sur le nœud, pas dans `a`");
        assert_eq!(trouve("a11y:button[nom=Amis en ligne]").len(), 1);
        assert!(trouve("a11y:button[nom^=Zzz]").is_empty());
    }

    #[test]
    fn fond_ferrocord_par_rang_de_peinture_et_calque() {
        let r = Releve::depuis_json(EXPORT_REEL).unwrap();
        let v = Vue { rel: &r, cote: Cote::Ferrocord, origine: (0.0, 0.0) };
        let octets = |pos: usize| match v.fond(pos) {
            Fond::Uni(c) => c.octets(),
            autre => panic!("{autre:?}"),
        };
        // Les éléments viennent après les formes dans le fichier, comme dans l'export réel.
        // Élément (sans `z`) du calque 0 : le fond bleu et le rouge dessous, pas le rect peint plus haut
        // (z = 3, qui ne le contient pas en entier) ni celui du calque 1.
        assert_eq!(octets(7), [128, 0, 50], "rouge à moitié sur bleu : les rect sont sous la racine, pas des ancêtres");
        // Texte z = 2 : les rect de z plus petit seulement.
        assert_eq!(octets(2), [128, 0, 50]);
        // Texte z = 5 du calque 1 : le rect vert du calque 1 est dessous, et il est opaque.
        assert_eq!(octets(5), [0, 200, 0]);
        // Le rect z = 3 se lit sur lui-même : son propre fond par-dessus ce qui est dessous.
        assert_eq!(octets(3), [9, 9, 9]);
    }

    #[test]
    fn ombre_ferrocord_couleur_en_dernier_et_lignes_inconnues_ignorees() {
        let r = Releve::depuis_json(EXPORT_REEL).unwrap();
        let v = Vue { rel: &r, cote: Cote::Ferrocord, origine: (0.0, 0.0) };
        let n = noms(&["ombre", "h"]);
        let s = v.mesurer_noeud(6, &Contexte { noms: &n, parent: None, contenu: false });
        let get = |nom: &str| s.valeurs.iter().find(|m| m.nom == nom).map(|m| m.val.clone()).unwrap();
        assert_eq!(get("ombre"), Val::Nums(vec![0.0, 12.0, 24.0, 0.0]), "première des deux ombres");
        match get("ombre.couleur") {
            Val::Coul(c) => assert!((c.a - 0.239).abs() < 1e-9),
            autre => panic!("{autre:?}"),
        }
        // Forme rognée : la boîte entière (`brut`) donne la géométrie.
        assert_eq!(get("h"), Val::Num(80.0));
    }

    #[test]
    fn boite_au_contenu_detectee_et_largeur_non_comparee() {
        // 8 + 80 + 8 = 96 : la boîte épouse son texte. 200 de large pour 80 de texte : imposée.
        let r = Releve::nouveau(
            meta(1.0),
            vec![
                Noeud::nouveau(0, -1, "div", 0.0, 0.0, 96.0, 24.0).texte(1, 80.0, 16.0).style("padding-left", "8px").style("padding-right", "8px"),
                Noeud::nouveau(1, -1, "div", 0.0, 30.0, 200.0, 24.0).texte(1, 80.0, 16.0).style("padding-left", "8px").style("padding-right", "8px"),
            ],
        );
        let v = Vue { rel: &r, cote: Cote::Client, origine: (0.0, 0.0) };
        assert!(v.contenu_detecte(0));
        assert!(!v.contenu_detecte(1));
        let n = noms(&["w", "h", "retrait-d"]);
        let s = v.mesurer_noeud(0, &Contexte { noms: &n, parent: None, contenu: true });
        assert!(s.valeurs.iter().all(|m| m.nom != "w"), "la largeur n'est pas mesurée");
        assert_eq!(s.dependants, vec!["w", "retrait-d"]);
        let marges = s.valeurs.iter().find(|m| m.nom == "marges-h").expect("marges-h ajoutée d'office");
        assert_eq!(marges.val, Val::Num(16.0));
        let s2 = v.mesurer_noeud(1, &Contexte { noms: &n, parent: None, contenu: false });
        assert!(s2.valeurs.iter().any(|m| m.nom == "w") && s2.dependants.is_empty());
    }

    #[test]
    fn styles_rayons_bordures_ombres_texte() {
        let r = Releve::nouveau(
            meta(1.5),
            vec![
                Noeud::nouveau(0, -1, "div", 0.0, 0.0, 40.0, 40.0)
                    .style("border-top-left-radius", "50%")
                    .style("border-top-right-radius", "4px")
                    .style("border-top-width", "0.666667px")
                    .style("border-top-style", "solid")
                    .style("border-top-color", "oklab(1 0 0)")
                    .style("box-shadow", "hsl(none 0% 0% / 0.24) 0px 12px 24px 0px")
                    .style("opacity", "0.5")
                    .style("color", "rgb(255, 255, 255)")
                    .style("font-size", "16px")
                    .style("line-height", "22px")
                    .style("font-weight", "600")
                    .texte(1, 30.0, 22.0)
                    .style("padding-left", "8px"),
            ],
        );
        let v = Vue { rel: &r, cote: Cote::Client, origine: (0.0, 0.0) };
        let n = noms(&["rayons", "bordure", "ombre", "opacite", "texte"]);
        let s = v.mesurer_noeud(0, &Contexte { noms: &n, parent: None, contenu: false });
        let get = |nom: &str| s.valeurs.iter().find(|m| m.nom == nom).map(|m| m.val.clone()).unwrap_or_else(|| panic!("{nom} manque : {:?}", s.valeurs));
        assert_eq!(get("rayons"), Val::Nums(vec![20.0, 4.0, 0.0, 0.0]));
        match get("bordure") {
            Val::Nums(l) => assert!((l[0] - 2.0 / 3.0).abs() < 1e-9 && l[1] == 0.0),
            v => panic!("{v:?}"),
        }
        assert_eq!(get("ombre"), Val::Nums(vec![0.0, 12.0, 24.0, 0.0]));
        assert_eq!(get("opacite"), Val::Num(0.5));
        assert_eq!(get("texte.taille"), Val::Num(16.0));
        assert_eq!(get("texte.graisse"), Val::Num(600.0));
        assert_eq!(get("texte.marge-g"), Val::Num(8.0));
        assert!(analyser_ombre("0px 2px 8px 0px rgba(0, 0, 0, 0.3)").is_some(), "couleur après les longueurs");
        assert!(analyser_ombre("none").is_none());
        assert!(analyser_ombre("inset 0 0 1px red").is_none());
    }

    #[test]
    fn variantes_par_etat_et_pointeur() {
        let mut m = meta(1.0);
        m.pointeur = Some((5.0, 25.0));
        let r = Releve::nouveau(
            m,
            vec![
                Noeud::nouveau(0, -1, "div", 0.0, 0.0, 100.0, 20.0),
                Noeud::nouveau(1, -1, "div", 0.0, 20.0, 100.0, 20.0),
                Noeud::nouveau(2, -1, "div", 0.0, 40.0, 100.0, 20.0).attr("aria-selected", "true").attr("non-lu", "true"),
            ],
        );
        let specs = variantes_effectives(&[("ouverte".into(), "aria-selected".into())]);
        assert_eq!(variante_de(&r, 0, &specs), "repos");
        assert_eq!(variante_de(&r, 1, &specs), "survol", "pointeur dans la boîte, relevé sans état explicite");
        assert_eq!(variante_de(&r, 2, &specs), "choisi+non-lu+ouverte");
    }

    #[test]
    fn liste_regroupee_par_variante_mediane_et_ligne_heterogene() {
        // Six lignes dont une survolée ; une ligne au repos plus haute que les autres.
        let mut noeuds = vec![];
        for k in 0..6i64 {
            let h = if k == 3 { 40.0 } else { 32.0 };
            let mut n = Noeud::nouveau(k + 1, -1, "sonde", 0.0, 40.0 * k as f64, 200.0, h).classes(&["salons.ligne"]).rang(k);
            if k == 5 {
                n = n.attr("survol", "true").style("background-color", "rgb(60, 60, 70)");
            } else {
                n = n.style("background-color", "rgb(30, 30, 35)");
            }
            noeuds.push(n);
        }
        let r = Releve::nouveau(meta(1.0), noeuds);
        let res = mesurer(&r, "sonde:salons.ligne", &["h", "fond"]).unwrap();
        assert_eq!(res.iter().map(|v| (v.variante.as_str(), v.instances)).collect::<Vec<_>>(), vec![("repos", 5), ("survol", 1)]);
        let repos = &res[0];
        let h = repos.valeurs.iter().find(|a| a.nom == "h").unwrap();
        assert_eq!(h.val, Val::Num(32.0), "médiane : la ligne haute ne tire pas la valeur");
        assert_eq!(h.etendue, Some(("32".into(), "40".into())), "ligne hétérogène signalée");
        let fond = res[1].valeurs.iter().find(|a| a.nom == "fond").unwrap();
        assert_eq!(fond.val, Val::Coul(Rgba::new(60.0, 60.0, 70.0, 1.0)));
        assert!(fond.etendue.is_none());
        assert!(mesurer(&r, "sonde:absente", &["h"]).is_err());
        assert!(mesurer(&r, "sonde:salons.ligne", &["zzz"]).is_err());
    }
}
