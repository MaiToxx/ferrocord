//! Images sans texte : `client.png`, `ferrocord.png`, `superposition.png`.
//!
//! Chaque image est d'abord écrite en SVG puis rendue par `resvg` (compilé sans
//! gestion du texte : aucune forme de texte n'est jamais écrite). Les boîtes sont
//! reconstruites avec leur fond, leurs contours, leurs rayons et leurs ombres ;
//! les textes sont des barres grises de la taille de leur boîte de ligne ; les
//! icônes et images sont des cases barrées.

use super::ecarts::Rapport;
use super::format::Releve;
use super::mesures::{Cote, Vue, analyser_ombre};
use resvg::{tiny_skia, usvg};
use std::fmt::Write as _;
use std::path::Path;

/// Côté maximal d'une image, pour borner la mémoire.
const MAX: f64 = 8192.0;

/// Image rendue.
pub struct Image {
    pixmap: tiny_skia::Pixmap,
}

impl Image {
    pub fn largeur(&self) -> u32 {
        self.pixmap.width()
    }
    pub fn hauteur(&self) -> u32 {
        self.pixmap.height()
    }
    /// Pixel (alpha droit) ; `None` hors de l'image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        self.pixmap.pixel(x, y).map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
    }
    pub fn png(&self) -> Result<Vec<u8>, String> {
        self.pixmap.encode_png().map_err(|e| format!("encodage PNG : {e}"))
    }
}

/// Rend un SVG (sans image liée, sans police) en pixels.
pub fn rendre(svg: &str) -> Result<Image, String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| format!("SVG illisible : {e}"))?;
    let t = tree.size();
    let (w, h) = ((t.width().ceil() as u32).max(1), (t.height().ceil() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or_else(|| format!("image trop grande : {w}×{h}"))?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Ok(Image { pixmap })
}

fn f(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn taille(rel: &Releve) -> (f64, f64) {
    let (w, h) = rel.meta.fenetre;
    (w.clamp(1.0, MAX), h.clamp(1.0, MAX))
}

fn chemin_arrondi(x: f64, y: f64, w: f64, h: f64, r: &[f64]) -> String {
    let (tl, tr, br, bl) = (r[0], r[1], r[2], r[3]);
    format!(
        "M{},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} Z",
        f(x + tl),
        f(y),
        f(x + w - tr),
        f(y),
        f(tr),
        f(tr),
        f(x + w),
        f(y + tr),
        f(x + w),
        f(y + h - br),
        f(br),
        f(br),
        f(x + w - br),
        f(y + h),
        f(x + bl),
        f(y + h),
        f(bl),
        f(bl),
        f(x),
        f(y + h - bl),
        f(x),
        f(y + tl),
        f(tl),
        f(tl),
        f(x + tl),
        f(y)
    )
}

fn forme_boite(x: f64, y: f64, w: f64, h: f64, r: &[f64], attrs: &str) -> String {
    if r.iter().all(|v| *v < 0.01) {
        format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" {attrs}/>", f(x), f(y), f(w), f(h))
    } else {
        format!("<path d=\"{}\" {attrs}/>", chemin_arrondi(x, y, w, h, r))
    }
}

fn est_case(cote: Cote, t: &str) -> bool {
    match cote {
        Cote::Client => matches!(t, "svg" | "img" | "video" | "canvas" | "picture"),
        Cote::Ferrocord => matches!(t, "icone" | "image" | "maillage" | "chemin"),
    }
}

/// SVG d'un relevé : les boîtes reconstruites, sans aucun texte.
pub fn svg_releve(rel: &Releve, cote: Cote) -> String {
    let (largeur, hauteur) = taille(rel);
    let vue = Vue { rel, cote, origine: (0.0, 0.0) };
    let mut defs = String::new();
    let mut corps = String::new();
    let mut flous = 0;
    for (pos, n) in rel.noeuds.iter().enumerate() {
        if n.w <= 0.0 || n.h <= 0.0 || rel.style(pos, "visibility").as_deref() == Some("hidden") {
            continue;
        }
        let b = vue.boite(pos);
        let opacite = rel.style(pos, "opacity").and_then(|o| o.parse::<f64>().ok()).unwrap_or(1.0).clamp(0.0, 1.0);
        let mut s = String::new();
        if cote == Cote::Ferrocord && n.t == "texte" {
            let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1\" fill=\"#8a8a8a\" fill-opacity=\"0.6\"/>", f(b.x), f(b.y), f(b.w), f(b.h));
        } else if est_case(cote, &n.t) {
            let _ = write!(
                s,
                "<g fill=\"none\" stroke=\"#9a9a9a\" stroke-width=\"1\"><rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"/><path d=\"M{x},{y} L{r},{bas} M{r},{y} L{x},{bas}\"/></g>",
                x = f(b.x + 0.5),
                y = f(b.y + 0.5),
                w = f((b.w - 1.0).max(0.0)),
                h = f((b.h - 1.0).max(0.0)),
                r = f(b.droite() - 0.5),
                bas = f(b.bas() - 0.5)
            );
        } else if cote == Cote::Ferrocord && n.t == "trait" {
            if let Some(c) = rel.style(pos, "stroke").and_then(|c| super::couleur::Rgba::analyser(&c)) {
                let [r, g, bl] = c.octets();
                let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"rgb({r},{g},{bl})\" fill-opacity=\"{}\"/>", f(b.x), f(b.y), f(b.w), f(b.h), f(c.a));
            }
        } else if cote == Cote::Ferrocord && matches!(n.t.as_str(), "cercle") {
            let fill = rel.style(pos, "background-color").and_then(|c| super::couleur::Rgba::analyser(&c)).map(|c| (c.octets(), c.a));
            if let Some(([r, g, bl], a)) = fill {
                let _ = write!(s, "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" fill=\"rgb({r},{g},{bl})\" fill-opacity=\"{}\"/>", f(b.x + b.w / 2.0), f(b.y + b.h / 2.0), f(b.w / 2.0), f(b.h / 2.0), f(a));
            }
        } else {
            let r = vue.rayons(pos);
            // Ombre : une forme floutée sous la boîte.
            if let Some((o, c)) = analyser_ombre(&rel.style(pos, "box-shadow").unwrap_or_default()) {
                let [cr, cg, cb] = c.octets();
                let attrs = format!("fill=\"rgb({cr},{cg},{cb})\" fill-opacity=\"{}\"{}", f(c.a), if o[2] > 0.0 { format!(" filter=\"url(#fl{flous})\"") } else { String::new() });
                if o[2] > 0.0 {
                    let _ = write!(defs, "<filter id=\"fl{flous}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\"><feGaussianBlur stdDeviation=\"{}\"/></filter>", f(o[2] / 2.0));
                    flous += 1;
                }
                s.push_str(&forme_boite(b.x + o[0] - o[3], b.y + o[1] - o[3], b.w + 2.0 * o[3], b.h + 2.0 * o[3], &r, &attrs));
            }
            // Fond.
            let image = rel.style(pos, "background-image").is_some_and(|v| !matches!(v.trim(), "none" | ""));
            if image {
                s.push_str(&forme_boite(b.x, b.y, b.w, b.h, &r, "fill=\"#808080\" fill-opacity=\"0.35\""));
            } else if let Some(c) = rel.style(pos, "background-color").and_then(|c| super::couleur::Rgba::analyser(&c)).filter(|c| c.a > 0.0) {
                let [cr, cg, cb] = c.octets();
                s.push_str(&forme_boite(b.x, b.y, b.w, b.h, &r, &format!("fill=\"rgb({cr},{cg},{cb})\" fill-opacity=\"{}\"", f(c.a))));
            }
            // Contours.
            let (l, couleur) = vue.bordures(pos);
            if let Some(c) = couleur.filter(|c| c.a > 0.0 && l.iter().any(|w| *w > 0.0)) {
                let [cr, cg, cb] = c.octets();
                let attrs = format!("fill=\"none\" stroke=\"rgb({cr},{cg},{cb})\" stroke-opacity=\"{}\"", f(c.a));
                if l.iter().all(|w| (*w - l[0]).abs() < 0.01) {
                    let e = l[0] / 2.0;
                    let ri: Vec<f64> = r.iter().map(|v| (v - e).max(0.0)).collect();
                    s.push_str(&forme_boite(b.x + e, b.y + e, b.w - l[0], b.h - l[0], &ri, &format!("{attrs} stroke-width=\"{}\"", f(l[0]))));
                } else {
                    let (x, y, w, h) = (b.x, b.y, b.w, b.h);
                    let bandes = [(x, y, w, l[0]), (x + w - l[1], y, l[1], h), (x, y + h - l[2], w, l[2]), (x, y, l[3], h)];
                    for (bx, by, bw, bh) in bandes.into_iter().filter(|b| b.2 > 0.0 && b.3 > 0.0) {
                        let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"rgb({cr},{cg},{cb})\" fill-opacity=\"{}\"/>", f(bx), f(by), f(bw), f(bh), f(c.a));
                    }
                }
            }
            // Barre de texte : seulement pour le nœud qui porte lui-même le texte.
            if cote == Cote::Client
                && n.txt.is_some()
                && !rel.descendants(pos).iter().any(|&d| rel.noeuds[d].txt.is_some())
                && let Some(t) = vue.boite_texte(pos)
                && t.w > 0.0
                && t.h > 0.0
            {
                let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1\" fill=\"#8a8a8a\" fill-opacity=\"0.6\"/>", f(t.x), f(t.y), f(t.w), f(t.h));
            }
        }
        if s.is_empty() {
            continue;
        }
        if opacite < 0.999 {
            let _ = write!(corps, "<g opacity=\"{}\">{s}</g>", f(opacite));
        } else {
            corps.push_str(&s);
        }
    }
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><defs>{defs}</defs><rect width=\"{w}\" height=\"{h}\" fill=\"#000000\"/>{corps}</svg>", w = f(largeur), h = f(hauteur))
}

/// SVG de la superposition : contours du client en magenta, de Ferrocord en cyan,
/// et un trait entre les centres des ancres décalées de plus que la tolérance
/// (d'autant plus épais que le poids est grand).
pub fn svg_superposition(client: &Releve, rapport: &Rapport) -> String {
    let (w, h) = taille(client);
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><rect width=\"{w}\" height=\"{h}\" fill=\"#1b1b1f\"/>", w = f(w), h = f(h));
    // Contour décalé d'un demi-pixel vers l'intérieur : il couvre exactement les pixels du bord.
    // Celui de Ferrocord est en tirets : quand les deux boîtes coïncident, les deux couleurs se voient.
    let contour = |s: &mut String, b: &super::mesures::Boite, couleur: &str, tirets: bool| {
        let pointilles = if tirets { " stroke-dasharray=\"4 4\"" } else { "" };
        let _ = write!(s, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{couleur}\" stroke-width=\"1\"{pointilles}/>", f(b.x + 0.5), f(b.y + 0.5), f((b.w - 1.0).max(0.0)), f((b.h - 1.0).max(0.0)));
    };
    for a in &rapport.appariements {
        for b in &a.client {
            contour(&mut s, b, "#ff00ff", false);
        }
        for b in &a.ferrocord {
            contour(&mut s, b, "#00ffff", true);
        }
    }
    for a in &rapport.appariements {
        for (c, fb) in a.client.iter().zip(&a.ferrocord) {
            let ((cx, cy), (fx, fy)) = (c.centre(), fb.centre());
            if (cx - fx).hypot(cy - fy) > rapport.tolerance_geo {
                let epaisseur = 1.0 + (a.poids_geo / 10.0).min(7.0);
                let _ = write!(s, "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#ffd800\" stroke-width=\"{}\"/>", f(cx), f(cy), f(fx), f(fy), f(epaisseur));
            }
        }
    }
    s.push_str("</svg>");
    s
}

/// Écrit `client.png`, `ferrocord.png` et `superposition.png` dans `dossier`.
pub fn ecrire_images(dossier: &Path, client: &Releve, ferro: &Releve, rapport: &Rapport) -> Result<(), String> {
    std::fs::create_dir_all(dossier).map_err(|e| format!("{} : {e}", dossier.display()))?;
    for (nom, svg) in [("client.png", svg_releve(client, Cote::Client)), ("ferrocord.png", svg_releve(ferro, Cote::Ferrocord)), ("superposition.png", svg_superposition(client, rapport))] {
        std::fs::write(dossier.join(nom), rendre(&svg)?.png()?).map_err(|e| format!("{nom} : {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::banc::ecarts::{Appariement, Rapport};
    use crate::banc::format::{Meta, Noeud};
    use crate::banc::mesures::Boite;

    fn meta() -> Meta {
        Meta { fenetre: (200.0, 120.0), ..Meta::default() }
    }

    fn client() -> Releve {
        Releve::nouveau(
            meta(),
            vec![
                Noeud::nouveau(0, -1, "body", 0.0, 0.0, 200.0, 120.0).style("background-color", "rgb(20, 20, 20)"),
                Noeud::nouveau(1, 0, "div", 10.0, 10.0, 100.0, 50.0).style("background-color", "oklab(0.8 -0.1 0.1)").style("border-top-left-radius", "20px"),
                Noeud::nouveau(2, 0, "div", 120.0, 10.0, 60.0, 50.0).style("background-color", "rgba(255, 0, 0, 0.5)").style("box-shadow", "rgba(0, 0, 0, 0.4) 0px 2px 6px 0px"),
                Noeud::nouveau(3, 0, "div", 10.0, 70.0, 100.0, 20.0).texte(1, 50.0, 16.0).style("color", "rgb(255, 255, 255)"),
                Noeud::nouveau(4, 0, "svg", 120.0, 70.0, 24.0, 24.0),
                Noeud::nouveau(5, 0, "div", 150.0, 70.0, 20.0, 20.0).style("border-top-width", "2px").style("border-right-width", "2px").style("border-bottom-width", "2px").style("border-left-width", "2px").style("border-top-color", "rgb(0, 0, 255)"),
            ],
        )
    }

    #[test]
    fn pixel_au_centre_d_une_boite_et_aucun_texte() {
        let c = client();
        let svg = svg_releve(&c, Cote::Client);
        assert!(!svg.contains("<text") && !svg.contains("<tspan") && !svg.contains("font-family"), "aucune forme de texte");
        let img = rendre(&svg).unwrap();
        assert_eq!((img.largeur(), img.hauteur()), (200, 120));
        // Fond du corps.
        assert_eq!(img.pixel(190, 110), Some([20, 20, 20, 255]));
        // Centre de la boîte au fond oklab : même couleur que celle que lit `couleur`.
        let [r, g, b] = super::super::couleur::Rgba::analyser("oklab(0.8 -0.1 0.1)").unwrap().octets();
        assert_eq!(img.pixel(60, 35), Some([r, g, b, 255]));
        // Le coin arrondi (rayon 20) laisse voir le corps.
        assert_eq!(img.pixel(10, 10), Some([20, 20, 20, 255]));
        // Fond translucide composé sur l'ombre (noir à 40 % sur 20 = 12), elle-même sur le corps : 50 % de rouge.
        let p = img.pixel(150, 35).unwrap();
        assert!((i32::from(p[0]) - 134).abs() <= 2 && (i32::from(p[1]) - 6).abs() <= 2, "{p:?}");
        // Barre de texte : grise, de la taille de la boîte de ligne (50 × 16).
        let t = img.pixel(30, 78).unwrap();
        assert!(t[0] > 60 && t[0] < 140 && t[0] == t[1], "{t:?}");
        assert_eq!(img.pixel(80, 78), Some([20, 20, 20, 255]), "au-delà de la largeur du texte : rien");
        // Case barrée : centre de la croix grisée, coin vide.
        assert_ne!(img.pixel(132, 82), Some([20, 20, 20, 255]));
        assert_eq!(img.pixel(123, 80), Some([20, 20, 20, 255]));
        // Contour de 2 px bleu.
        let bord = img.pixel(151, 80).unwrap();
        assert!(bord[2] > 200 && bord[0] < 60, "{bord:?}");
        assert!(img.png().unwrap().starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn image_ferrocord_et_formes() {
        let f = Releve::nouveau(
            meta(),
            vec![
                Noeud::nouveau(1, -1, "sonde", 0.0, 0.0, 200.0, 120.0).classes(&["fenetre"]).style("background-color", "rgb(10, 20, 30)"),
                Noeud::nouveau(2, 1, "rect", 10.0, 10.0, 50.0, 50.0).style("background-color", "rgb(200, 100, 50)"),
                Noeud::nouveau(3, 1, "texte", 70.0, 10.0, 40.0, 16.0),
                Noeud::nouveau(4, 1, "icone", 70.0, 40.0, 20.0, 20.0),
                Noeud::nouveau(5, 1, "cercle", 120.0, 10.0, 40.0, 40.0).style("background-color", "rgb(0, 255, 0)"),
            ],
        );
        let svg = svg_releve(&f, Cote::Ferrocord);
        assert!(!svg.contains("<text"));
        let img = rendre(&svg).unwrap();
        assert_eq!(img.pixel(35, 35), Some([200, 100, 50, 255]));
        assert_eq!(img.pixel(100, 100), Some([10, 20, 30, 255]));
        assert_eq!(img.pixel(140, 30), Some([0, 255, 0, 255]), "centre du cercle");
        assert_eq!(img.pixel(121, 11), Some([10, 20, 30, 255]), "coin du cercle : vide");
        let barre = img.pixel(90, 18).unwrap();
        assert!(barre[0] > 60 && barre[0] < 120 && barre[2] > barre[0] - 10, "{barre:?}");
    }

    #[test]
    fn superposition_contours_et_traits() {
        let c = client();
        let rap = Rapport {
            tolerance_geo: 1.0,
            appariements: vec![Appariement {
                nom: "a".into(),
                region: String::new(),
                client: vec![Boite { x: 10.0, y: 10.0, w: 50.0, h: 40.0 }],
                ferrocord: vec![Boite { x: 10.0, y: 40.0, w: 50.0, h: 40.0 }],
                poids_geo: 70.0,
            }],
            ..Rapport::default()
        };
        let svg = svg_superposition(&c, &rap);
        assert!(!svg.contains("<text"));
        let img = rendre(&svg).unwrap();
        assert_eq!(img.pixel(10, 20), Some([255, 0, 255, 255]), "bord gauche du client en magenta");
        assert!((41..80).any(|y| img.pixel(10, y) == Some([0, 255, 255, 255])), "bord gauche de Ferrocord en cyan (tirets)");
        assert!((52..80).all(|y| img.pixel(10, y) != Some([255, 0, 255, 255])), "le magenta est resté à sa place");
        // Trait entre les centres (35,30) et (35,60) : au milieu, jaune.
        let t = img.pixel(35, 45).unwrap();
        assert!(t[0] > 200 && t[1] > 150 && t[2] < 80, "{t:?}");
        // Les épaisseurs croissent avec le poids : 1 + 70/10 = 8 pixels.
        assert!(img.pixel(38, 45).unwrap()[0] > 200 && img.pixel(32, 45).unwrap()[0] > 200);
        // Sans décalage, pas de trait.
        let mut rap2 = rap.clone();
        rap2.appariements[0].ferrocord = rap2.appariements[0].client.clone();
        assert!(!svg_superposition(&c, &rap2).contains("<line"));
    }
}
