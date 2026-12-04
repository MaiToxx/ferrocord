//! Sondes nommées : des repères posés dans le code de l'interface, à l'endroit où le
//! rectangle d'un élément est déjà connu, pour que le relevé sache dire « ceci est une ligne
//! de salon » plutôt que « un bouton anonyme ».
//!
//! Hors relevé, une sonde ne coûte qu'un `load` et un saut : la porte ([`actif`]) est fermée,
//! et la macro `crate::sonde!` n'évalue alors aucun de ses arguments. Seul
//! `examples/preview.rs --releve` ouvre la porte ([`ouvrir`]) ; l'application ne le fait
//! jamais.
//!
//! ```ignore
//! crate::sonde!(ui, "salons.ligne", rect, rang = i, survol = hover, choisi = selected, non_lu = unread);
//! ```
//!
//! Sans `rang`, le rang est l'ordre de pose parmi les sondes de même nom dans le même calque.
//! Champs facultatifs : `rang = n` (ligne d'une liste), `role = "…"`, et tout autre nom comme
//! état booléen (`survol`, `choisi`, `non_lu`, `muet`, `ouvert`, `actif`, `clavier`…). Seuls
//! les états vrais sont écrits dans le relevé.
//!
//! Les repères de la passe en cours sont rangés dans le greffon [`Releve`] (vidés à chaque
//! début de passe : seule la dernière passe d'une image compte). Ne jamais appeler
//! `with_plugin::<Releve>` depuis un crochet du greffon : son verrou est déjà pris.

use super::{ordre_aire, Element, Genre, Place, Releve};
use eframe::egui::{Context, LayerId, Order, Painter, Rect, Ui, ViewportId};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// La porte : fermée par défaut.
static ACTIF: AtomicBool = AtomicBool::new(false);

/// Le relevé est-il demandé ? Un seul `load`.
#[inline(always)]
pub fn actif() -> bool {
    ACTIF.load(Ordering::Relaxed)
}

/// Ouvre la porte : à l'aperçu hors ligne seulement, quand `--releve` est donné.
pub fn ouvrir() {
    ACTIF.store(true, Ordering::Relaxed);
}

#[cfg(test)]
pub(super) fn fermer() {
    ACTIF.store(false, Ordering::Relaxed);
}

/// Un champ d'une sonde, tel que la macro le range sur la pile.
#[derive(Clone, Copy, Debug)]
pub enum Champ {
    Rang(u32),
    Role(&'static str),
    Etat(&'static str, bool),
}

/// Un repère posé pendant la passe, dans les coordonnées de son calque.
#[derive(Clone, Debug)]
pub struct Repere {
    pub nom: &'static str,
    pub calque: LayerId,
    pub rect: Rect,
    pub rang: Option<u32>,
    pub role: Option<&'static str>,
    /// Noms des états vrais, écrits comme le banc les lit.
    pub etats: Vec<&'static str>,
}

/// Le nom d'un état comme le banc le lit (`non_lu` s'écrit `non-lu`, `actif` : `active`).
pub fn nom_d_etat(cle: &'static str) -> &'static str {
    match cle {
        "actif" => "active",
        "clavier" => "focus",
        "non_lu" => "non-lu",
        autre => autre,
    }
}

/// Où une sonde se pose : une interface ou un peintre (les icônes n'ont que le peintre).
pub trait Lieu {
    fn contexte(&self) -> &Context;
    fn calque(&self) -> LayerId;
    fn decoupe(&self) -> Rect;
}

impl Lieu for Ui {
    fn contexte(&self) -> &Context {
        self.ctx()
    }
    fn calque(&self) -> LayerId {
        self.layer_id()
    }
    fn decoupe(&self) -> Rect {
        self.clip_rect()
    }
}

impl Lieu for Painter {
    fn contexte(&self) -> &Context {
        self.ctx()
    }
    fn calque(&self) -> LayerId {
        self.layer_id()
    }
    fn decoupe(&self) -> Rect {
        self.clip_rect()
    }
}

/// Le cadre (contour compris) d'une interface ouverte par un `Frame` ou un panneau, une fois
/// son contenu posé : la boîte de contenu élargie des marges du cadre. À appeler à la fin du
/// contenu, quand `min_rect` a sa hauteur.
pub fn cadre(ui: &Ui) -> Rect {
    let f = ui.stack().frame();
    let marge = |m: i8| f32::from(m) + f.stroke.width;
    let (dedans, contenu) = (ui.max_rect(), ui.min_rect());
    Rect::from_min_max(
        dedans.min - eframe::egui::vec2(marge(f.inner_margin.left), marge(f.inner_margin.top)),
        eframe::egui::pos2(dedans.max.x + marge(f.inner_margin.right), contenu.max.y + marge(f.inner_margin.bottom)),
    )
}

/// La fenêtre flottante (menu, carte) qui contient `ui`, telle qu'egui l'a placée à l'image
/// d'avant ; rien (boîte vide, que la sonde écarte) hors d'une fenêtre flottante.
pub fn carte(ui: &Ui) -> Rect {
    let calque = ui.layer_id();
    if calque.order == Order::Background {
        return Rect::NOTHING;
    }
    ui.ctx().memory(|m| m.area_rect(calque.id)).unwrap_or(Rect::NOTHING)
}

/// Range un repère dans le greffon. N'est appelée que porte ouverte ; sans greffon enregistré
/// (ou hors de la fenêtre principale) elle ne garde rien. Le greffon n'a pas besoin d'être
/// armé : l'aperçu l'arme pendant la passe qu'il relève, après le dessin.
#[cold]
#[inline(never)]
pub fn poser<L: Lieu + ?Sized>(lieu: &L, nom: &'static str, rect: Rect, champs: &[Champ]) {
    let ctx = lieu.contexte();
    if ctx.viewport_id() != ViewportId::ROOT || !(rect.is_finite() && rect.width() > 0.0 && rect.height() > 0.0) || !rect.intersects(lieu.decoupe()) {
        return;
    }
    let calque = lieu.calque();
    ctx.with_plugin::<Releve, _>(|releve| {
        let mut repere = Repere { nom, calque, rect, rang: None, role: None, etats: Vec::new() };
        for champ in champs {
            match *champ {
                Champ::Rang(k) => repere.rang = Some(k),
                Champ::Role(r) => repere.role = Some(r),
                Champ::Etat(cle, vrai) => {
                    if vrai {
                        repere.etats.push(nom_d_etat(cle));
                    }
                }
            }
        }
        releve.poser(repere);
    });
}

#[doc(hidden)]
#[macro_export]
macro_rules! __sonde_champ {
    (rang, $v:expr) => {
        $crate::ui::releve::sonde::Champ::Rang($v as u32)
    };
    (role, $v:expr) => {
        $crate::ui::releve::sonde::Champ::Role($v)
    };
    ($cle:ident, $v:expr) => {
        $crate::ui::releve::sonde::Champ::Etat(stringify!($cle), $v)
    };
}

/// `crate::sonde!(ui, "nom", rect, rang = n, survol = b, role = "…")` : pose un repère nommé
/// si le relevé est demandé ; sinon rien, et aucun argument n'est évalué.
#[macro_export]
macro_rules! sonde {
    ($ui:expr, $nom:expr, $rect:expr $(, $cle:ident = $v:expr)* $(,)?) => {
        if $crate::ui::releve::sonde::actif() {
            $crate::ui::releve::sonde::poser(&*$ui, $nom, $rect, &[$($crate::__sonde_champ!($cle, $v)),*]);
        }
    };
}

/// Les repères comme éléments du relevé, dans les coordonnées de la fenêtre, parents avant
/// enfants (le rang `k` est celui que le site a donné, sinon l'ordre de pose parmi les repères
/// de même nom du calque) : le parent d'un repère est le plus profond des repères du même calque qui le
/// contiennent (à un demi-point près ; à boîte égale, le premier posé est le parent).
pub fn elements(reperes: &[Repere], place: &dyn Fn(LayerId) -> Option<Place>) -> Vec<Element> {
    // Dans l'ordre de pose : boîte dans la fenêtre, doublons écartés (une carte de menu est posée à
    // chaque ligne), rang donné ou, à défaut, place parmi les repères de même nom du calque.
    let mut deja = std::collections::HashSet::new();
    let mut vus: std::collections::HashMap<(&str, LayerId), u32> = std::collections::HashMap::new();
    let mut v: Vec<(usize, usize, Rect, Option<u32>)> = Vec::with_capacity(reperes.len());
    for (i, r) in reperes.iter().enumerate() {
        let Some(lieu) = place(r.calque) else { continue };
        let rect = lieu.vers_global.map_or(r.rect, |t| t * r.rect);
        if !deja.insert((r.nom, r.calque, [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::to_bits), r.rang)) {
            continue;
        }
        let rang = r.rang.or_else(|| {
            let n = vus.entry((r.nom, r.calque)).or_default();
            *n += 1;
            Some(*n - 1)
        });
        v.push((i, lieu.calque, rect, rang));
    }
    // Du plus grand au plus petit, puis dans l'ordre de pose : un parent précède toujours son enfant.
    v.sort_by_key(|&(i, _, rect, _)| (std::cmp::Reverse(ordre_aire(rect)), i));
    let mut sortie: Vec<Element> = Vec::with_capacity(v.len());
    for &(i, calque, rect, rang) in &v {
        let r = &reperes[i];
        let parent = (0..sortie.len()).rev().find(|&k| sortie[k].calque == calque && sortie[k].rect.expand(0.5).contains_rect(rect));
        let etats: BTreeMap<String, String> = r.etats.iter().map(|e| ((*e).to_string(), "true".to_string())).collect();
        sortie.push(Element { genre: Genre::Sonde, calque, rect, parent, classes: vec![r.nom.to_string()], rang, role: r.role.map(str::to_owned), etats, nom: None });
    }
    sortie
}

/// Réunit les repères et les nœuds d'accessibilité en un seul arbre. Les repères viennent
/// d'abord (leurs parents ne sont que des repères). Un nœud d'accessibilité garde son parent
/// d'accessibilité, sauf si un repère de son calque le contient et est au moins aussi profond :
/// il pend alors à ce repère, qui l'emporte à boîte égale.
pub fn fusionner(mut elements: Vec<Element>, a11y: Vec<Element>) -> Vec<Element> {
    let n = elements.len();
    if n == 0 {
        return a11y;
    }
    let mut prof: Vec<usize> = Vec::with_capacity(n + a11y.len());
    for e in &elements {
        let d = e.parent.map_or(1, |p| prof[p] + 1);
        prof.push(d);
    }
    for mut e in a11y {
        let dans = e.parent.map(|p| p + n);
        let repere = (0..n).filter(|&k| elements[k].calque == e.calque && elements[k].rect.expand(1.0).contains_rect(e.rect)).max_by_key(|&k| (prof[k], k));
        e.parent = match (dans, repere) {
            (Some(p), Some(r)) => Some(if prof[r] >= prof[p] { r } else { p }),
            (p, None) => p,
            (None, r) => r,
        };
        prof.push(e.parent.map_or(1, |p| prof[p] + 1));
        elements.push(e);
    }
    elements
}
