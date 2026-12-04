//! Relevé de l'image : un fichier JSON qui décrit, élément par élément, ce que la fenêtre
//! vient de peindre (géométrie et styles), pour que le banc de comparaison le confronte à
//! des mesures relevées sur le client officiel.
//!
//! Seul l'aperçu hors ligne (`examples/preview.rs --releve`) enregistre le greffon
//! [`Releve`] : l'application ne l'enregistre jamais, et sans lui rien n'est lu, copié ni
//! activé (pas même AccessKit). Le greffon est armé une fois l'image stable ; il lit alors
//! une seule passe :
//! - `on_end_pass` : les formes de chaque calque (menus et infobulles compris), copiées
//!   avant qu'egui ne les mette bout à bout, et le calque de chaque widget ;
//! - `output_hook` (juste après) : l'ordre final des calques et l'arbre AccessKit, puis
//!   l'écriture du fichier.
//!
//! Deux sortes de nœuds, tenues séparées :
//! - les **éléments** ([`Element`]) : les sondes nommées posées dans le code ([`sonde`] : un
//!   nom, un calque, une boîte, des états) et les nœuds AccessKit (rôle, états, nom accessible) ;
//! - les **formes** ([`Forme`]) : ce qui est peint (rectangles, textes, icônes, images…),
//!   avec son style, rattachées à l'élément le plus profond du même calque qui les contient.
//!
//! Le texte affiché n'est jamais écrit : un texte donne sa boîte, son nombre de rangées et
//! son style. Seul le nom accessible des éléments (`nom`) est un libellé.
//!
//! Format : celui des relevés du client officiel (enveloppe `meta` et `noeuds`, champs
//! `i p d t c k r a x y w h s txt nom`), styles écrits comme dans un navigateur
//! (`rgb(r, g, b)`, `"16px"`), tout en points. Ajouts propres à Ferrocord : `calque`,
//! `z` (rang de peinture), `brut`, `mixte`, `pts`. Nombres arrondis à 2 décimales, ordre
//! stable : deux lancements donnent le même fichier, à la date près.

use eframe::egui::{
    self,
    accesskit::{self, Role, Toggled},
    emath::TSTransform,
    epaint::{ClippedShape, ColorMode, Mesh, RectShape, Shape, StrokeKind, TextShape, TextureId},
    Color32, Context, LayerId, Order, Pos2, Rect, ViewportId,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

pub mod sonde;
#[cfg(test)]
mod tests;

/// Ce que le fichier dit de lui-même (`meta`), fourni par l'appelant ; le reste (échelle,
/// taille de la fenêtre, date, version) vient du contexte.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    /// Nom de l'écran-état relevé (`amis`, `salon~survol-message`…).
    pub zone: String,
    /// Commande de l'aperçu qui a produit l'image, sans chemins de fichiers.
    pub chemin: String,
    /// Position simulée du pointeur, en points.
    pub pointeur: Option<[f32; 2]>,
    /// Thème (préréglage ou nom du fichier).
    pub theme: String,
    /// Classes de la racine (`theme:sombre`, `densite:defaut`, `langue:fr`).
    pub classes_racine: Vec<String>,
}

/// D'où vient un élément.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Genre {
    /// Repère nommé posé dans le code (voir [`sonde`]).
    Sonde,
    /// Nœud de l'arbre d'accessibilité.
    A11y,
}

impl Genre {
    fn nom(self) -> &'static str {
        match self {
            Genre::Sonde => "sonde",
            Genre::A11y => "a11y",
        }
    }
}

/// Un repère de l'interface : une boîte, un calque et ce qu'on sait de l'élément.
/// Les éléments sont donnés parents avant enfants ; `parent` est un rang de cette liste.
#[derive(Clone, Debug)]
pub struct Element {
    pub genre: Genre,
    /// Rang du calque (0 : le fond ; plus haut, peint plus tard).
    pub calque: usize,
    /// Boîte en points, coordonnées de la fenêtre.
    pub rect: Rect,
    pub parent: Option<usize>,
    /// Nom de sonde (`c`).
    pub classes: Vec<String>,
    /// Rang dans une liste de lignes (`k`).
    pub rang: Option<u32>,
    /// Rôle (`r`).
    pub role: Option<String>,
    /// États (`a`) : `aria-selected`, `aria-checked`, `focus`…
    pub etats: BTreeMap<String, String>,
    /// Nom accessible (`nom`) : libellé de l'interface.
    pub nom: Option<String>,
}

/// Une forme peinte, prête à écrire.
#[derive(Clone, Debug)]
pub struct Forme {
    pub calque: usize,
    /// Rang de peinture, du fond vers le dessus, tous calques confondus.
    pub z: usize,
    /// `rect`, `texte`, `icone`, `image`, `cercle`, `trait`, `chemin` ou `maillage`.
    pub genre: &'static str,
    /// Partie visible (rognée) de la boîte ; bord extérieur du contour.
    pub rect: Rect,
    /// Boîte entière, quand la forme est rognée.
    pub brut: Option<Rect>,
    pub styles: BTreeMap<String, String>,
    /// Texte : nombre de rangées, largeur et hauteur du galley.
    pub txt: Option<(usize, f32, f32)>,
    /// Clés propres à un genre (`mixte`, `pts`…).
    pub extras: Vec<(&'static str, Value)>,
}

/// Calque d'un widget, et comment ramener ses coordonnées dans la fenêtre.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub calque: usize,
    pub vers_global: Option<TSTransform>,
}

// --- Écriture des nombres et des styles ----------------------------------------------------

fn r2(v: f32) -> f64 {
    let x = (f64::from(v) * 100.0).round() / 100.0;
    if x == 0.0 { 0.0 } else { x }
}

/// Entier quand il est rond, sinon décimal à 2 chiffres au plus.
fn num(v: f32) -> Value {
    let x = r2(v);
    if x.fract() == 0.0 && x.abs() < 1e12 { Value::from(x as i64) } else { Value::from(x) }
}

fn px(v: f32) -> String {
    format!("{}px", r2(v))
}

/// Couleur comme un navigateur l'écrit : `rgb(r, g, b)`, ou `rgba(r, g, b, a)` quand elle
/// n'est pas opaque, non prémultipliée.
fn css(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {})", (f64::from(a) / 255.0 * 1000.0).round() / 1000.0)
    }
}

fn boite(r: Rect) -> Value {
    json!([num(r.min.x), num(r.min.y), num(r.width()), num(r.height())])
}

fn coins(styles: &mut BTreeMap<String, String>, nw: f32, ne: f32, se: f32, sw: f32) {
    for (cle, v) in [("top-left", nw), ("top-right", ne), ("bottom-right", se), ("bottom-left", sw)] {
        styles.insert(format!("border-{cle}-radius"), px(v));
    }
}

fn bordure(styles: &mut BTreeMap<String, String>, largeur: f32, couleur: Color32) {
    for cote in ["top", "right", "bottom", "left"] {
        styles.insert(format!("border-{cote}-width"), px(largeur));
        styles.insert(format!("border-{cote}-color"), css(couleur));
    }
}

fn visible(c: Color32) -> bool {
    c.a() > 0
}

// --- Des formes peintes aux formes du relevé ------------------------------------------------

/// Une forme et ce qu'il faut savoir d'elle pour l'assembler avec ses voisines.
struct Brute {
    forme: Forme,
    /// Boîte entière, sans rognage.
    entiere: Rect,
    /// Rectangle flou (ombre portée) : décalage, étalement et flou se déduisent de son voisin.
    ombre: Option<Ombre>,
}

#[derive(Clone, Copy)]
struct Ombre {
    rect: Rect,
    flou: f32,
    couleur: Color32,
}

fn rogner(entiere: Rect, clip: Rect) -> Option<(Rect, Option<Rect>)> {
    if !(entiere.is_finite() && entiere.width() > 0.0 && entiere.height() > 0.0) {
        return None;
    }
    let vue = entiere.intersect(clip);
    if !(vue.width() > 0.0 && vue.height() > 0.0) {
        return None;
    }
    let rogne = (vue.min - entiere.min).abs().max_elem() > 0.005 || (vue.max - entiere.max).abs().max_elem() > 0.005;
    Some((vue, rogne.then_some(entiere)))
}

fn brute(genre: &'static str, entiere: Rect, clip: Rect, styles: BTreeMap<String, String>) -> Option<Brute> {
    let (rect, brut) = rogner(entiere, clip)?;
    Some(Brute { forme: Forme { calque: 0, z: 0, genre, rect, brut, styles, txt: None, extras: Vec::new() }, entiere, ombre: None })
}

fn forme_rect(r: &RectShape, clip: Rect) -> Option<Brute> {
    let trait_visible = r.stroke.width > 0.0 && visible(r.stroke.color);
    if r.brush.is_none() && !visible(r.fill) && !trait_visible {
        return None;
    }
    let pousse = if !trait_visible {
        0.0
    } else {
        match r.stroke_kind {
            StrokeKind::Inside => 0.0,
            StrokeKind::Middle => r.stroke.width * 0.5,
            StrokeKind::Outside => r.stroke.width,
        }
    };
    let mut s = BTreeMap::new();
    if visible(r.fill) {
        s.insert(if r.brush.is_some() { "tint" } else { "background-color" }.to_string(), css(r.fill));
    }
    if trait_visible {
        bordure(&mut s, r.stroke.width, r.stroke.color);
    }
    // Rayon extérieur : celui du rect, plus ce dont le contour dépasse (un angle vif reste vif).
    let rayon = |c: u8| if c == 0 { 0.0 } else { f32::from(c) + pousse };
    let cr = r.corner_radius;
    coins(&mut s, rayon(cr.nw), rayon(cr.ne), rayon(cr.se), rayon(cr.sw));
    if r.angle != 0.0 {
        s.insert("transform".into(), format!("rotate({}rad)", (f64::from(r.angle) * 1000.0).round() / 1000.0));
    }
    let genre = if r.brush.is_some() { "image" } else { "rect" };
    let mut b = brute(genre, r.rect.expand(pousse), clip, s)?;
    if r.blur_width > 0.0 && r.brush.is_none() && visible(r.fill) && !trait_visible {
        b.ombre = Some(Ombre { rect: r.rect, flou: r.blur_width, couleur: r.fill });
    }
    Some(b)
}

fn forme_cercle(centre: Pos2, rayon: f32, fill: Color32, stroke: egui::Stroke, clip: Rect) -> Option<Brute> {
    let trait_visible = stroke.width > 0.0 && visible(stroke.color);
    if rayon.is_nan() || rayon <= 0.0 || (!visible(fill) && !trait_visible) {
        return None;
    }
    // Le contour d'un cercle est centré sur le rayon.
    let dehors = rayon + if trait_visible { stroke.width * 0.5 } else { 0.0 };
    let mut s = BTreeMap::new();
    if visible(fill) {
        s.insert("background-color".to_string(), css(fill));
    }
    if trait_visible {
        bordure(&mut s, stroke.width, stroke.color);
    }
    coins(&mut s, dehors, dehors, dehors, dehors);
    brute("cercle", Rect::from_center_size(centre, egui::vec2(2.0 * dehors, 2.0 * dehors)), clip, s)
}

fn forme_trait(points: &[Pos2], largeur: f32, couleur: Color32, remplissage: Color32, ferme: bool, clip: Rect, genre: &'static str) -> Option<Brute> {
    let trait_visible = largeur > 0.0 && visible(couleur);
    if points.len() < 2 || (!trait_visible && !visible(remplissage)) {
        return None;
    }
    let mut entiere = Rect::from_points(points);
    if trait_visible {
        // Un trait droit ne s'épaissit que de côté ; un tracé de tous les côtés.
        let droit = genre == "trait" && (entiere.width() < 1e-3 || entiere.height() < 1e-3);
        let demi = largeur * 0.5;
        entiere = if droit {
            if entiere.width() < 1e-3 { entiere.expand2(egui::vec2(demi, 0.0)) } else { entiere.expand2(egui::vec2(0.0, demi)) }
        } else {
            entiere.expand(demi)
        };
    }
    let mut s = BTreeMap::new();
    if visible(remplissage) {
        s.insert("background-color".to_string(), css(remplissage));
    }
    if trait_visible {
        s.insert("stroke".into(), css(couleur));
        s.insert("stroke-width".into(), px(largeur));
    }
    let mut b = brute(genre, entiere, clip, s)?;
    if genre == "trait" {
        b.forme.extras.push(("pts", Value::Array(points.iter().map(|p| json!([num(p.x), num(p.y)])).collect())));
    } else {
        b.forme.extras.push(("n", Value::from(points.len())));
        b.forme.extras.push(("ferme", Value::Bool(ferme)));
    }
    Some(b)
}

/// Couleur la plus fréquente parmi les sommets visibles d'un maillage.
fn couleur_du_maillage(m: &Mesh) -> Option<Color32> {
    let mut nb: BTreeMap<[u8; 4], usize> = BTreeMap::new();
    for v in m.vertices.iter().filter(|v| visible(v.color)) {
        *nb.entry(v.color.to_array()).or_default() += 1;
    }
    nb.into_iter().max_by_key(|(c, n)| (*n, std::cmp::Reverse(*c))).map(|(c, _)| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3]))
}

fn forme_maillage(m: &Mesh, clip: Rect) -> Option<Brute> {
    if m.is_empty() {
        return None;
    }
    let sans_texture = m.texture_id == TextureId::default();
    // Une icône ou un aplat : seuls comptent les sommets visibles (les bords adoucis sont transparents).
    let points: Vec<Pos2> = m.vertices.iter().filter(|v| !sans_texture || visible(v.color)).map(|v| v.pos).collect();
    if points.is_empty() || m.vertices.iter().all(|v| !visible(v.color)) {
        return None;
    }
    let entiere = Rect::from_points(&points);
    let mut s = BTreeMap::new();
    let genre = if sans_texture {
        "icone"
    } else if m.vertices.len() == 4 && m.indices.len() == 6 {
        "image"
    } else {
        "maillage"
    };
    if let Some(c) = couleur_du_maillage(m) {
        // Une image garde sa teinte (blanche : aucune) ; une icône sa couleur.
        if genre == "image" {
            if c != Color32::WHITE {
                s.insert("tint".into(), css(c));
            }
        } else {
            s.insert("color".into(), css(c));
        }
    }
    brute(genre, entiere, clip, s)
}

fn forme_texte(t: &TextShape, clip: Rect) -> Option<Brute> {
    let g = &t.galley;
    if g.rows.is_empty() || g.job.sections.is_empty() || !(g.rect.width() > 0.0 && g.rect.height() > 0.0) || t.opacity_factor <= 0.0 {
        return None;
    }
    // Style de la section la plus longue (la première à égalité) ; les autres : `mixte`.
    let longueur = |s: &egui::text::LayoutSection| s.byte_range.end.0.saturating_sub(s.byte_range.start.0);
    let mut section = &g.job.sections[0];
    for s in &g.job.sections[1..] {
        if longueur(s) > longueur(section) {
            section = s;
        }
    }
    let mixte = g.job.sections.iter().any(|s| s.format.font_id != section.format.font_id || s.format.color != section.format.color);
    let mut couleur = t.override_text_color.unwrap_or(section.format.color);
    if couleur == Color32::PLACEHOLDER {
        couleur = t.fallback_color;
    }
    if !visible(couleur) && !g.job.sections.iter().any(|s| visible(s.format.color)) {
        return None;
    }
    let f = &section.format;
    let hauteur_rangee = g.rows.first().map_or(g.rect.height(), |r| r.row.size.y);
    let mut s = BTreeMap::new();
    s.insert("color".to_string(), css(couleur));
    s.insert("font-size".into(), px(f.font_id.size));
    s.insert("line-height".into(), px(f.line_height.unwrap_or(hauteur_rangee)));
    s.insert("font-weight".into(), crate::ui::fonts::weight_of(&f.font_id.family).to_string());
    s.insert("font-family".into(), crate::ui::fonts::family_name(&f.font_id.family).to_string());
    if f.italics {
        s.insert("font-style".into(), "italic".into());
    }
    if f.extra_letter_spacing != 0.0 {
        s.insert("letter-spacing".into(), px(f.extra_letter_spacing));
    }
    if !f.underline.is_empty() || !t.underline.is_empty() {
        s.insert("text-decoration-line".into(), "underline".into());
    }
    if t.opacity_factor < 1.0 {
        s.insert("opacity".into(), format!("{}", (f64::from(t.opacity_factor) * 100.0).round() / 100.0));
    }
    if t.angle != 0.0 {
        s.insert("transform".into(), format!("rotate({}rad)", (f64::from(t.angle) * 1000.0).round() / 1000.0));
    }
    let entiere = g.rect.translate(t.pos.to_vec2());
    let mut b = brute("texte", entiere, clip, s)?;
    b.forme.txt = Some((g.rows.len(), g.rect.width(), g.rect.height()));
    if mixte {
        b.forme.extras.push(("mixte", Value::Bool(true)));
    }
    Some(b)
}

fn aplatir(shape: &Shape, clip: Rect, out: &mut Vec<Brute>) {
    let une = match shape {
        Shape::Noop | Shape::Callback(_) | Shape::Band(_) => None,
        Shape::Vec(v) => {
            for s in v {
                aplatir(s, clip, out);
            }
            None
        }
        Shape::Rect(r) => forme_rect(r, clip),
        Shape::Text(t) => forme_texte(t, clip),
        Shape::Mesh(m) => forme_maillage(m, clip),
        Shape::Circle(c) => forme_cercle(c.center, c.radius, c.fill, c.stroke, clip),
        Shape::Ellipse(e) => forme_trait(&[e.center - e.radius, e.center + e.radius], e.stroke.width, e.stroke.color, e.fill, true, clip, "chemin"),
        Shape::LineSegment { points, stroke } => forme_trait(points, stroke.width, stroke.color, Color32::TRANSPARENT, false, clip, "trait"),
        Shape::Path(p) => {
            let (largeur, couleur) = match &p.stroke.color {
                ColorMode::Solid(c) => (p.stroke.width, *c),
                // Couleur donnée par une fonction : on ne sait que l'épaisseur.
                ColorMode::UV(_) => (p.stroke.width, Color32::WHITE),
            };
            forme_trait(&p.points, largeur, couleur, p.fill, p.closed, clip, "chemin")
        }
        Shape::QuadraticBezier(q) => {
            let c = if let ColorMode::Solid(c) = &q.stroke.color { *c } else { Color32::WHITE };
            forme_trait(&q.points, q.stroke.width, c, q.fill, q.closed, clip, "chemin")
        }
        Shape::CubicBezier(q) => {
            let c = if let ColorMode::Solid(c) = &q.stroke.color { *c } else { Color32::WHITE };
            forme_trait(&q.points, q.stroke.width, c, q.fill, q.closed, clip, "chemin")
        }
    };
    out.extend(une);
}

/// Les formes d'un calque (coordonnées de la fenêtre), dans l'ordre de peinture, avec le
/// rang `z` qui continue de `*z`. Un rectangle flou suivi du rectangle qu'il ombre devient
/// le `box-shadow` de celui-ci.
pub fn extraire(shapes: &[ClippedShape], calque: usize, z: &mut usize) -> Vec<Forme> {
    let mut brutes = Vec::new();
    for c in shapes {
        aplatir(&c.shape, c.clip_rect, &mut brutes);
    }
    let mut formes: Vec<Forme> = Vec::with_capacity(brutes.len());
    let mut i = 0;
    while i < brutes.len() {
        let courante = &brutes[i];
        if let (Some(o), Some(suivante)) = (courante.ombre, brutes.get(i + 1)) {
            let cible = suivante.entiere;
            let (dl, dh) = (o.rect.width() - cible.width(), o.rect.height() - cible.height());
            if suivante.forme.genre == "rect" && suivante.ombre.is_none() && dl >= -0.01 && (dl - dh).abs() < 0.01 {
                let decalage = o.rect.center() - cible.center();
                let ombre = format!("{} {} {} {} {}", px(decalage.x), px(decalage.y), px(o.flou), px(dl * 0.5), css(o.couleur));
                let mut f = suivante.forme.clone();
                match f.styles.get_mut("box-shadow") {
                    Some(v) => *v = format!("{v}, {ombre}"),
                    None => {
                        f.styles.insert("box-shadow".into(), ombre);
                    }
                }
                f.calque = calque;
                f.z = *z;
                *z += 1;
                formes.push(f);
                i += 2;
                continue;
            }
        }
        let mut f = courante.forme.clone();
        if let Some(o) = courante.ombre {
            // Flou sans rectangle à ombrer : écrit tel quel.
            f.styles.insert("filter".into(), format!("blur({})", px(o.flou)));
        }
        f.calque = calque;
        f.z = *z;
        *z += 1;
        formes.push(f);
        i += 1;
    }
    formes
}

// --- Éléments : l'arbre d'accessibilité ---------------------------------------------------

fn bool_s(b: bool) -> String {
    b.to_string()
}

fn ak_rect(b: accesskit::Rect, vers: Option<TSTransform>) -> Rect {
    let r = Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32));
    vers.map_or(r, |t| t * r)
}

/// Les éléments de l'arbre d'accessibilité, parents avant enfants. La fenêtre (racine) n'en
/// est pas un ; un nœud sans boîte ne l'est pas non plus (ses enfants remontent d'un cran).
/// `place` donne le calque d'un nœud (par son numéro) et la transformation de ce calque.
pub fn elements_a11y(update: &accesskit::TreeUpdate, place: &dyn Fn(u64) -> Option<Place>) -> Vec<Element> {
    let Some(arbre) = update.tree.as_ref() else { return Vec::new() };
    let noeuds: HashMap<u64, &accesskit::Node> = update.nodes.iter().map(|(id, n)| (id.0, n)).collect();
    let mut elements: Vec<Element> = Vec::new();
    // Pile de (nœud, parent retenu, lieu du parent) ; les enfants sont empilés à l'envers pour
    // garder leur ordre. Un nœud qu'egui ne connaît pas comme widget (ligne de texte d'un
    // libellé) reste dans le calque de son parent.
    let mut pile: Vec<(u64, Option<usize>, Place)> = vec![(arbre.root.0, None, Place { calque: 0, vers_global: None })];
    let mut vus = std::collections::HashSet::new();
    while let Some((id, parent, lieu_parent)) = pile.pop() {
        if !vus.insert(id) {
            continue;
        }
        let Some(node) = noeuds.get(&id) else { continue };
        let lieu = if id == arbre.root.0 { lieu_parent } else { place(id).unwrap_or(lieu_parent) };
        let mut mon_rang = parent;
        // Une ligne de texte double la boîte de son libellé : le libellé suffit.
        if id != arbre.root.0
            && node.role() != Role::TextRun
            && let Some(b) = node.bounds()
        {
            let rect = ak_rect(b, lieu.vers_global);
            if rect.is_finite() && rect.width() > 0.0 && rect.height() > 0.0 {
                elements.push(element_a11y(node, id == update.focus.0, rect, lieu.calque, parent));
                mon_rang = Some(elements.len() - 1);
            }
        }
        for enfant in node.children().iter().rev() {
            pile.push((enfant.0, mon_rang, lieu));
        }
    }
    elements
}

fn element_a11y(node: &accesskit::Node, focus: bool, rect: Rect, calque: usize, parent: Option<usize>) -> Element {
    let role = node.role();
    let mut etats = BTreeMap::new();
    if let Some(s) = node.is_selected() {
        etats.insert("aria-selected".to_string(), bool_s(s));
    }
    if let Some(t) = node.toggled() {
        let valeur = match t {
            Toggled::False => "false",
            Toggled::True => "true",
            Toggled::Mixed => "mixed",
        };
        let coche = matches!(role, Role::CheckBox | Role::RadioButton | Role::Switch | Role::MenuItemCheckBox | Role::MenuItemRadio);
        etats.insert(if coche { "aria-checked" } else { "aria-pressed" }.to_string(), valeur.to_string());
    }
    if node.is_disabled() {
        etats.insert("aria-disabled".into(), "true".into());
    }
    if let Some(e) = node.is_expanded() {
        etats.insert("aria-expanded".into(), bool_s(e));
    }
    if let Some(v) = node.numeric_value() {
        etats.insert("aria-valuenow".into(), num(v as f32).to_string());
    }
    if focus {
        etats.insert("focus".into(), "true".into());
    }
    // Un libellé a son texte pour valeur ; un champ de saisie garde la sienne pour lui.
    let nom = node.label().map(str::to_owned).or_else(|| (role == Role::Label).then(|| node.value().map(str::to_owned)).flatten());
    Element { genre: Genre::A11y, calque, rect, parent, classes: Vec::new(), rang: None, role: Some(format!("{role:?}").to_lowercase()), etats, nom }
}

// --- Assemblage -------------------------------------------------------------------------------

/// Le fichier, avant d'être écrit.
pub struct Document {
    pub meta: Value,
    pub noeuds: Vec<Value>,
}

impl Document {
    /// Une ligne par nœud, pour qu'un diff les compare.
    pub fn ecrire(&self) -> String {
        let mut out = String::with_capacity(self.noeuds.len() * 160 + 512);
        out.push_str("{\"meta\":");
        out.push_str(&self.meta.to_string());
        out.push_str(",\n\"noeuds\":[\n");
        for (i, n) in self.noeuds.iter().enumerate() {
            out.push_str(&n.to_string());
            out.push_str(if i + 1 < self.noeuds.len() { ",\n" } else { "\n" });
        }
        out.push_str("]}\n");
        out
    }
}

/// Place les formes sous l'élément le plus profond de leur calque qui les contient (à un
/// point près ; à profondeur égale, le plus petit), numérote et écrit les nœuds : chaque
/// élément, ses formes dans l'ordre de peinture, puis ses enfants.
pub fn assembler(meta: &Meta, dpr: f32, fenetre: [f32; 2], elements: &[Element], formes: Vec<Forme>) -> Document {
    let profondeur: Vec<usize> = {
        let mut d = Vec::with_capacity(elements.len());
        for e in elements {
            d.push(e.parent.and_then(|p| d.get(p).copied()).map_or(1, |p| p + 1));
        }
        d
    };
    // Élément porteur de chaque forme : `None` = la racine.
    let mut portees: Vec<Vec<usize>> = vec![Vec::new(); elements.len() + 1];
    for (rang, f) in formes.iter().enumerate() {
        let mut choix: Option<usize> = None;
        for (k, e) in elements.iter().enumerate() {
            if e.calque != f.calque || !e.rect.expand(1.0).contains_rect(f.rect) {
                continue;
            }
            let meilleur = match choix {
                None => true,
                // Même boîte, genres différents : le repère nommé l'emporte sur le nœud d'accessibilité.
                Some(c) if e.genre != elements[c].genre && memes_boites(e.rect, elements[c].rect) => e.genre == Genre::Sonde,
                Some(c) => (profondeur[k], std::cmp::Reverse(ordre_aire(e.rect))) >= (profondeur[c], std::cmp::Reverse(ordre_aire(elements[c].rect))),
            };
            if meilleur {
                choix = Some(k);
            }
        }
        portees[choix.map_or(0, |k| k + 1)].push(rang);
    }
    let mut enfants: Vec<Vec<usize>> = vec![Vec::new(); elements.len() + 1];
    for (k, e) in elements.iter().enumerate() {
        enfants[e.parent.map_or(0, |p| p + 1)].push(k);
    }
    let mut noeuds: Vec<Value> = Vec::with_capacity(elements.len() + formes.len());
    // Les formes sous la racine d'abord, puis chaque élément de premier rang avec ses descendants.
    let mut pile: Vec<(Visite, usize, usize)> = Vec::new();
    pile.push((Visite::Racine, 0, 0));
    while let Some((pas, parent_i, d)) = pile.pop() {
        let (cle, i_parent, profondeur_fils) = match pas {
            Visite::Racine => (0, 0, 1),
            Visite::Element(k) => {
                let i = noeuds.len() + 1;
                noeuds.push(noeud_element(&elements[k], i, parent_i, d));
                (k + 1, i, d + 1)
            }
        };
        // Pile : dépilée à l'envers, donc empilée à l'envers (enfants, puis formes).
        for &k in enfants[cle].iter().rev() {
            pile.push((Visite::Element(k), i_parent, profondeur_fils));
        }
        for &rang in &portees[cle] {
            let i = noeuds.len() + 1;
            noeuds.push(noeud_forme(&formes[rang], i, i_parent, profondeur_fils));
        }
    }
    Document { meta: meta_json(meta, dpr, fenetre), noeuds }
}

enum Visite {
    Racine,
    Element(usize),
}

/// Deux boîtes qui ne diffèrent que de l'arrondi.
fn memes_boites(a: Rect, b: Rect) -> bool {
    (a.min - b.min).abs().max_elem() <= 0.01 && (a.max - b.max).abs().max_elem() <= 0.01
}

/// Aire en millièmes de point carré, pour un ordre total.
fn ordre_aire(r: Rect) -> u64 {
    (f64::from(r.width()) * f64::from(r.height()) * 1000.0).round().max(0.0) as u64
}

fn meta_json(m: &Meta, dpr: f32, fenetre: [f32; 2]) -> Value {
    let mut o = Map::new();
    o.insert("version".into(), 1.into());
    o.insert("source".into(), "ferrocord".into());
    o.insert("zone".into(), m.zone.clone().into());
    o.insert("date".into(), chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true).into());
    o.insert("fenetre".into(), json!([num(fenetre[0]), num(fenetre[1])]));
    o.insert("dpr".into(), num(dpr));
    o.insert("classes_racine".into(), json!(m.classes_racine));
    o.insert("chemin".into(), m.chemin.clone().into());
    if let Some(p) = m.pointeur {
        o.insert("pointeur".into(), json!([num(p[0]), num(p[1])]));
    }
    o.insert("ferrocord".into(), env!("CARGO_PKG_VERSION").into());
    o.insert("theme".into(), m.theme.clone().into());
    Value::Object(o)
}

fn noeud_commun(genre: &str, i: usize, p: usize, d: usize, r: Rect, calque: usize) -> Map<String, Value> {
    let mut o = Map::new();
    o.insert("i".into(), i.into());
    o.insert("p".into(), p.into());
    o.insert("d".into(), d.into());
    o.insert("t".into(), genre.into());
    o.insert("x".into(), num(r.min.x));
    o.insert("y".into(), num(r.min.y));
    o.insert("w".into(), num(r.width()));
    o.insert("h".into(), num(r.height()));
    o.insert("calque".into(), calque.into());
    o
}

fn noeud_element(e: &Element, i: usize, p: usize, d: usize) -> Value {
    let mut o = noeud_commun(e.genre.nom(), i, p, d, e.rect, e.calque);
    if !e.classes.is_empty() {
        o.insert("c".into(), json!(e.classes));
    }
    if let Some(k) = e.rang {
        o.insert("k".into(), k.into());
    }
    if let Some(r) = &e.role {
        o.insert("r".into(), r.clone().into());
    }
    if !e.etats.is_empty() {
        o.insert("a".into(), json!(e.etats));
    }
    if let Some(n) = &e.nom {
        o.insert("nom".into(), n.clone().into());
    }
    Value::Object(o)
}

fn noeud_forme(f: &Forme, i: usize, p: usize, d: usize) -> Value {
    let mut o = noeud_commun(f.genre, i, p, d, f.rect, f.calque);
    o.insert("s".into(), json!(f.styles));
    o.insert("z".into(), f.z.into());
    if let Some(b) = f.brut {
        o.insert("brut".into(), boite(b));
    }
    if let Some((l, w, h)) = f.txt {
        o.insert("txt".into(), json!({ "l": l, "w": num(w), "h": num(h) }));
    }
    for (cle, v) in &f.extras {
        o.insert((*cle).to_string(), v.clone());
    }
    Value::Object(o)
}

// --- Le greffon -----------------------------------------------------------------------------------

/// Ce que le fichier a pris, pour le dire à l'appelant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resume {
    pub noeuds: usize,
    pub elements: usize,
    pub formes: usize,
    pub octets: usize,
    /// Formes qu'egui a peintes sans que le greffon les ait lues (calque hors de l'ordre des
    /// fenêtres) : 0 quand le relevé est complet.
    pub manquantes: usize,
}

/// La passe lue par `on_end_pass`, en attendant `output_hook`.
struct Instantane {
    /// Formes de chaque calque, déjà ramenées dans la fenêtre.
    calques: Vec<(LayerId, Vec<ClippedShape>)>,
    transformations: HashMap<LayerId, TSTransform>,
    /// Calque de chaque widget, par numéro de nœud AccessKit.
    widgets: HashMap<u64, LayerId>,
    dpr: f32,
    fenetre: [f32; 2],
    /// Repères posés par les sondes pendant la passe.
    reperes: Vec<sonde::Repere>,
}

impl Instantane {
    fn prendre(ctx: &Context, reperes: Vec<sonde::Repere>) -> Self {
        let mut ids: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
        // Calques qu'egui peint sans les inscrire dans l'ordre des fenêtres.
        for extra in [LayerId::background(), LayerId::debug()] {
            if !ids.contains(&extra) {
                ids.push(extra);
            }
        }
        for r in &reperes {
            if !ids.contains(&r.calque) {
                ids.push(r.calque);
            }
        }
        let transformations: HashMap<LayerId, TSTransform> = ids.iter().filter_map(|id| ctx.layer_transform_to_global(*id).map(|t| (*id, t))).collect();
        let calques = ctx.graphics(|g| {
            ids.iter()
                .filter_map(|id| {
                    // Un calque sans forme n'est gardé que s'il porte un repère (une sonde sur un fond vide).
                    let liste = g.get(*id);
                    if liste.is_none() && !reperes.iter().any(|r| r.calque == *id) {
                        return None;
                    }
                    let mut formes: Vec<ClippedShape> = liste.map(|l| l.all_entries().cloned().collect()).unwrap_or_default();
                    if let Some(t) = transformations.get(id) {
                        formes.iter_mut().for_each(|c| c.transform(*t));
                    }
                    Some((*id, formes))
                })
                .collect()
        });
        let widgets = ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(layer, ws)| ws.iter().map(move |w| (w.id.accesskit_id().0, *layer))).collect());
        let ecran = ctx.viewport_rect();
        Self { calques, transformations, widgets, dpr: ctx.pixels_per_point(), fenetre: [ecran.width(), ecran.height()], reperes }
    }

    /// Met les calques dans l'ordre où egui les met bout à bout : par catégorie, puis dans
    /// l'ordre des fenêtres (`ordre`, celui de la fin de passe), puis ceux qui n'y sont pas.
    fn ordonner(&mut self, ordre: &[LayerId]) {
        let mut restants = std::mem::take(&mut self.calques);
        for categorie in [Order::Background, Order::Middle, Order::Foreground, Order::Tooltip, Order::Debug] {
            for id in ordre.iter().filter(|id| id.order == categorie) {
                if let Some(k) = restants.iter().position(|(c, _)| c == id) {
                    self.calques.push(restants.remove(k));
                }
            }
            let (mut hors_liste, autres): (Vec<_>, Vec<_>) = restants.into_iter().partition(|(id, _)| id.order == categorie);
            hors_liste.sort_by_key(|(id, _)| id.id.value());
            self.calques.extend(hors_liste);
            restants = autres;
        }
    }
}

/// Greffon d'egui qui écrit le relevé d'une image. Jamais enregistré par l'application.
pub struct Releve {
    sortie: Option<PathBuf>,
    meta: Meta,
    armee: bool,
    /// Repères de la passe en cours (vidés à chaque début de passe).
    reperes: Vec<sonde::Repere>,
    instantane: Option<Instantane>,
    resultat: Option<Result<Resume, String>>,
    texte: Option<String>,
    /// Essais : les formes lues par calque sont celles qu'egui rend à son tour, dans l'ordre.
    #[cfg(test)]
    ordre_ok: Option<bool>,
}

impl Releve {
    /// `sortie` : le fichier à écrire (`None` : gardé en mémoire seulement, pour les essais).
    pub fn new(sortie: Option<PathBuf>, meta: Meta) -> Self {
        Self {
            sortie,
            meta,
            armee: false,
            reperes: Vec::new(),
            instantane: None,
            resultat: None,
            texte: None,
            #[cfg(test)]
            ordre_ok: None,
        }
    }

    #[cfg(test)]
    fn reperes_gardes(&self) -> usize {
        self.reperes.len()
    }

    /// Range un repère de la passe en cours (voir [`sonde`]).
    pub(crate) fn poser(&mut self, repere: sonde::Repere) {
        self.reperes.push(repere);
    }

    /// Le relevé sera fait sur la prochaine passe complète de la fenêtre principale.
    pub fn armer(&mut self) {
        self.armee = true;
        self.resultat = None;
    }

    /// Le résultat du relevé, une seule fois : `None` tant qu'il n'est pas fait.
    pub fn resultat(&mut self) -> Option<Result<Resume, String>> {
        self.resultat.take()
    }

    /// Le fichier tel qu'écrit, gardé jusqu'au prochain relevé.
    pub fn texte(&self) -> Option<&str> {
        self.texte.as_deref()
    }

    fn faire(&mut self, mut instantane: Instantane, ordre: &[LayerId], accesskit: Option<&accesskit::TreeUpdate>, rendues: usize) {
        instantane.ordonner(ordre);
        let Instantane { calques, transformations, widgets, dpr, fenetre, reperes } = instantane;
        let rang_de: HashMap<LayerId, usize> = calques.iter().enumerate().map(|(k, (id, _))| (*id, k)).collect();
        let mut z = 0;
        let mut formes = Vec::new();
        for (k, (_, shapes)) in calques.iter().enumerate() {
            formes.extend(extraire(shapes, k, &mut z));
        }
        let place = |id: u64| -> Option<Place> {
            let layer = widgets.get(&id)?;
            Some(Place { calque: *rang_de.get(layer)?, vers_global: transformations.get(layer).copied() })
        };
        let place_calque = |layer: LayerId| Some(Place { calque: *rang_de.get(&layer)?, vers_global: transformations.get(&layer).copied() });
        let a11y = accesskit.map(|u| elements_a11y(u, &place)).unwrap_or_default();
        let elements = sonde::fusionner(sonde::elements(&reperes, &place_calque), a11y);
        let lues: usize = calques.iter().flat_map(|(_, f)| f).filter(|c| c.shape != Shape::Noop).count();
        let manquantes = rendues.saturating_sub(lues);
        let mut doc = assembler(&self.meta, dpr, fenetre, &elements, formes);
        if manquantes > 0
            && let Value::Object(meta) = &mut doc.meta
        {
            meta.insert("formes_non_lues".into(), manquantes.into());
        }
        let texte = doc.ecrire();
        let resume = Resume { noeuds: doc.noeuds.len(), elements: elements.len(), formes: doc.noeuds.len() - elements.len(), octets: texte.len(), manquantes };
        self.resultat = Some(match &self.sortie {
            None => Ok(resume),
            Some(chemin) => {
                let ecrit = chemin.parent().filter(|d| !d.as_os_str().is_empty()).map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(chemin, texte.as_bytes()));
                ecrit.map(|()| resume).map_err(|e| format!("{} : {e}", chemin.display()))
            }
        });
        self.texte = Some(texte);
    }
}

impl egui::Plugin for Releve {
    fn debug_name(&self) -> &'static str {
        "Releve"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        // Les repères sont ceux de la passe qui commence : une passe refaite repart de zéro.
        if ui.ctx().viewport_id() == ViewportId::ROOT {
            self.reperes.clear();
        }
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        // Armé seulement ; fenêtre principale seulement (les autres fenêtres ont leurs calques).
        if self.armee && ui.ctx().viewport_id() == ViewportId::ROOT {
            let reperes = std::mem::take(&mut self.reperes);
            self.instantane = Some(Instantane::prendre(ui.ctx(), reperes));
        }
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut egui::FullOutput) {
        let Some(instantane) = self.instantane.take() else { return };
        let ordre: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
        #[cfg(test)]
        let instantane = {
            let mut instantane = instantane;
            instantane.ordonner(&ordre);
            let lues: Vec<&ClippedShape> = instantane.calques.iter().flat_map(|(_, f)| f).filter(|c| c.shape != Shape::Noop).collect();
            let rendues: Vec<&ClippedShape> = output.shapes.iter().filter(|c| c.shape != Shape::Noop).collect();
            self.ordre_ok = Some(lues == rendues);
            instantane
        };
        let rendues = output.shapes.iter().filter(|c| c.shape != Shape::Noop).count();
        self.faire(instantane, &ordre, output.platform_output.accesskit_update.as_ref(), rendues);
        // Une passe refaite (`request_discard`) remplace celle-ci : on reste armé jusqu'à la dernière.
        if !output.platform_output.requested_discard() {
            self.armee = false;
        }
    }
}
