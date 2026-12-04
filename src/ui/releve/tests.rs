//! Essais du relevé : formes peintes, éléments d'accessibilité, calques et coût nul.

use super::*;
use eframe::egui::accesskit::{Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use eframe::egui::emath::TSTransform;
use eframe::egui::epaint::{CircleShape, Mesh, RectShape, Shadow, TextureId, Vertex};
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Pos2, Shape, Stroke, StrokeKind};
use serde_json::json;

const ECRAN: [f32; 2] = [400.0, 300.0];

fn clipped(clip: Rect, shape: impl Into<Shape>) -> ClippedShape {
    ClippedShape { clip_rect: clip, shape: shape.into(), transform_after_tessellation: TSTransform::IDENTITY }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

/// Les nœuds de ces formes, peintes sur le calque 0, sans aucun élément.
fn noeuds(shapes: &[ClippedShape]) -> Vec<Value> {
    let mut z = 0;
    let formes = extraire(shapes, 0, &mut z);
    assembler(&Meta::default(), 1.0, ECRAN, &[], formes).noeuds
}

fn plein(r: Rect, rayon: u8, fill: Color32) -> ClippedShape {
    clipped(Rect::EVERYTHING, RectShape::filled(r, CornerRadius::same(rayon), fill))
}

fn contour(r: Rect, rayon: u8, largeur: f32, genre: StrokeKind) -> ClippedShape {
    clipped(Rect::EVERYTHING, RectShape::new(r, CornerRadius::same(rayon), Color32::TRANSPARENT, Stroke::new(largeur, Color32::from_rgb(255, 0, 0)), genre))
}

#[test]
fn a_painted_rect_comes_out_with_css_strings() {
    let n = noeuds(&[plein(rect(10.0, 20.0, 100.0, 40.0), 8, Color32::from_rgb(88, 101, 242))]);
    assert_eq!(n.len(), 1, "{n:?}");
    let n = &n[0];
    assert_eq!((&n["t"], &n["x"], &n["y"], &n["w"], &n["h"]), (&json!("rect"), &json!(10), &json!(20), &json!(100), &json!(40)));
    let s = &n["s"];
    assert_eq!(s["background-color"], "rgb(88, 101, 242)");
    for coin in ["top-left", "top-right", "bottom-right", "bottom-left"] {
        assert_eq!(s[format!("border-{coin}-radius")], "8px", "{coin}");
    }
    assert!(s.get("border-top-width").is_none(), "pas de contour, pas de bordure : {s}");
    assert_eq!((n["d"].clone(), n["p"].clone(), n["i"].clone()), (json!(1), json!(0), json!(1)));
}

#[test]
fn colors_are_written_unmultiplied() {
    // 20 % de rouge, stocké prémultiplié par Color32.
    let n = noeuds(&[plein(rect(0.0, 0.0, 10.0, 10.0), 0, Color32::from_rgba_premultiplied(51, 0, 0, 51))]);
    assert_eq!(n[0]["s"]["background-color"], "rgba(255, 0, 0, 0.2)");
}

#[test]
fn numbers_are_rounded_to_two_decimals() {
    let n = noeuds(&[plein(rect(10.123_456, 20.999_9, 100.004, 40.5), 0, Color32::WHITE)]);
    assert_eq!((&n[0]["x"], &n[0]["y"], &n[0]["w"], &n[0]["h"]), (&json!(10.12), &json!(21), &json!(100), &json!(40.5)));
}

#[test]
fn an_outside_stroke_grows_the_box() {
    let r = rect(10.0, 20.0, 100.0, 40.0);
    let boite = |n: &Value| [n["x"].as_f64(), n["y"].as_f64(), n["w"].as_f64(), n["h"].as_f64()].map(|v| v.unwrap_or(f64::NAN));
    let dehors = noeuds(&[contour(r, 6, 2.0, StrokeKind::Outside)]);
    assert_eq!(boite(&dehors[0]), [8.0, 18.0, 104.0, 44.0]);
    assert_eq!(dehors[0]["s"]["border-top-width"], "2px");
    assert_eq!(dehors[0]["s"]["border-left-color"], "rgb(255, 0, 0)");
    assert_eq!(dehors[0]["s"]["border-top-left-radius"], "8px", "le rayon extérieur grandit avec le trait");
    let milieu = noeuds(&[contour(r, 6, 2.0, StrokeKind::Middle)]);
    assert_eq!(boite(&milieu[0]), [9.0, 19.0, 102.0, 42.0]);
    let dedans = noeuds(&[contour(r, 6, 2.0, StrokeKind::Inside)]);
    assert_eq!(boite(&dedans[0]), [10.0, 20.0, 100.0, 40.0]);
    assert_eq!(dedans[0]["s"]["border-top-left-radius"], "6px");
    assert!(dedans[0]["s"].get("background-color").is_none(), "fond transparent : pas de couleur de fond");
}

#[test]
fn a_clipped_shape_carries_its_raw_box() {
    let grand = rect(0.0, 0.0, 200.0, 100.0);
    let n = noeuds(&[clipped(rect(50.0, 10.0, 100.0, 40.0), RectShape::filled(grand, 0, Color32::WHITE))]);
    assert_eq!(n.len(), 1);
    assert_eq!((&n[0]["x"], &n[0]["y"], &n[0]["w"], &n[0]["h"]), (&json!(50), &json!(10), &json!(100), &json!(40)));
    assert_eq!(n[0]["brut"], json!([0, 0, 200, 100]));
    let entier = noeuds(&[plein(grand, 0, Color32::WHITE)]);
    assert!(entier[0].get("brut").is_none(), "pas rognée : pas de brut");
}

#[test]
fn shapes_without_surface_are_ignored() {
    let tout_rogne = clipped(rect(300.0, 300.0, 10.0, 10.0), RectShape::filled(rect(0.0, 0.0, 50.0, 50.0), 0, Color32::WHITE));
    let transparent = plein(rect(0.0, 0.0, 50.0, 50.0), 0, Color32::TRANSPARENT);
    let sans_surface = plein(rect(5.0, 5.0, 0.0, 30.0), 0, Color32::WHITE);
    let rien = clipped(Rect::EVERYTHING, Shape::Noop);
    let n = noeuds(&[tout_rogne, transparent, sans_surface, rien]);
    assert!(n.is_empty(), "{n:?}");
}

#[test]
fn a_shadow_is_folded_into_the_rect_it_goes_with() {
    let boite = rect(20.0, 20.0, 100.0, 50.0);
    let ombre = Shadow { offset: [0, 4], blur: 8, spread: 0, color: Color32::from_black_alpha(100) };
    let n = noeuds(&[clipped(Rect::EVERYTHING, ombre.as_shape(boite, 6)), plein(boite, 6, Color32::WHITE)]);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0]["s"]["box-shadow"], "0px 4px 8px 0px rgba(0, 0, 0, 0.392)");
}

#[test]
fn meshes_become_icons_images_or_meshes() {
    fn quad(texture_id: TextureId, boite: Rect, color: Color32) -> Shape {
        let mut m = Mesh::with_texture(texture_id);
        for p in [boite.left_top(), boite.right_top(), boite.right_bottom(), boite.left_bottom()] {
            m.vertices.push(Vertex { pos: p, uv: pos2(0.0, 0.0), color });
        }
        m.indices = vec![0, 1, 2, 0, 2, 3];
        Shape::mesh(m)
    }
    let icone = quad(TextureId::default(), rect(10.0, 10.0, 20.0, 20.0), Color32::from_rgb(129, 130, 138));
    let image = quad(TextureId::User(7), rect(50.0, 10.0, 40.0, 40.0), Color32::WHITE);
    let n = noeuds(&[clipped(Rect::EVERYTHING, icone), clipped(Rect::EVERYTHING, image)]);
    assert_eq!((&n[0]["t"], &n[0]["w"], &n[0]["h"]), (&json!("icone"), &json!(20), &json!(20)));
    assert_eq!(n[0]["s"]["color"], "rgb(129, 130, 138)");
    assert_eq!((&n[1]["t"], &n[1]["x"], &n[1]["w"]), (&json!("image"), &json!(50), &json!(40)));
    let mut triangle = Mesh::default();
    for p in [pos2(0.0, 0.0), pos2(30.0, 0.0), pos2(0.0, 30.0)] {
        triangle.vertices.push(Vertex { pos: p, uv: pos2(0.0, 0.0), color: Color32::WHITE });
    }
    triangle.indices = vec![0, 1, 2];
    triangle.texture_id = TextureId::User(3);
    let n = noeuds(&[clipped(Rect::EVERYTHING, Shape::mesh(triangle))]);
    assert_eq!(n[0]["t"], "maillage");
    let invisible = {
        let mut m = Mesh::default();
        for p in [pos2(0.0, 0.0), pos2(30.0, 0.0), pos2(0.0, 30.0)] {
            m.vertices.push(Vertex { pos: p, uv: pos2(0.0, 0.0), color: Color32::TRANSPARENT });
        }
        m.indices = vec![0, 1, 2];
        Shape::mesh(m)
    };
    assert!(noeuds(&[clipped(Rect::EVERYTHING, invisible)]).is_empty());
}

#[test]
fn circles_and_lines_have_their_own_kinds() {
    let n = noeuds(&[
        clipped(Rect::EVERYTHING, CircleShape::filled(pos2(50.0, 50.0), 10.0, Color32::RED)),
        clipped(Rect::EVERYTHING, Shape::line_segment([pos2(10.0, 100.0), pos2(110.0, 100.0)], Stroke::new(2.0, Color32::WHITE))),
    ]);
    assert_eq!((&n[0]["t"], &n[0]["x"], &n[0]["w"]), (&json!("cercle"), &json!(40), &json!(20)));
    assert_eq!(n[0]["s"]["border-top-left-radius"], "10px");
    assert_eq!((&n[1]["t"], &n[1]["x"], &n[1]["y"], &n[1]["w"], &n[1]["h"]), (&json!("trait"), &json!(10), &json!(99), &json!(100), &json!(2)));
    assert_eq!(n[1]["s"]["stroke-width"], "2px");
}

// --- Arbre d'accessibilité ---------------------------------------------------------------

fn ak_rect(x: f64, y: f64, w: f64, h: f64) -> egui::accesskit::Rect {
    egui::accesskit::Rect { x0: x, y0: y, x1: x + w, y1: y + h }
}

fn arbre() -> TreeUpdate {
    let mut racine = Node::new(Role::Window);
    racine.set_children(vec![NodeId(2), NodeId(3)]);
    let mut bouton = Node::new(Role::Button);
    bouton.set_label("Valider");
    bouton.set_bounds(ak_rect(10.0, 20.0, 100.0, 32.0));
    bouton.set_selected(true);
    bouton.set_disabled();
    bouton.set_expanded(false);
    let mut case = Node::new(Role::CheckBox);
    case.set_label("Muet");
    case.set_bounds(ak_rect(10.0, 60.0, 20.0, 20.0));
    case.set_toggled(Toggled::True);
    TreeUpdate { nodes: vec![(NodeId(1), racine), (NodeId(2), bouton), (NodeId(3), case)], tree: Some(TreeInfo::new(NodeId(1))), tree_id: TreeId::ROOT, focus: NodeId(3) }
}

#[test]
fn an_accessibility_node_brings_role_and_states() {
    let els = elements_a11y(&arbre(), &|_| Some(Place { calque: 0, vers_global: None }));
    assert_eq!(els.len(), 2, "la racine (fenêtre) n'est pas un élément : {els:?}");
    let b = &els[0];
    assert_eq!((b.genre, b.role.as_deref(), b.nom.as_deref(), b.parent), (Genre::A11y, Some("button"), Some("Valider"), None));
    assert_eq!(b.rect, rect(10.0, 20.0, 100.0, 32.0));
    assert_eq!(b.etats.get("aria-selected").map(String::as_str), Some("true"));
    assert_eq!(b.etats.get("aria-disabled").map(String::as_str), Some("true"));
    assert_eq!(b.etats.get("aria-expanded").map(String::as_str), Some("false"));
    assert!(!b.etats.contains_key("focus"));
    let c = &els[1];
    assert_eq!((c.role.as_deref(), c.etats.get("aria-checked").map(String::as_str), c.etats.get("focus").map(String::as_str)), (Some("checkbox"), Some("true"), Some("true")));
    // Dans le fichier : rôle `r`, états `a`, nom `nom`.
    let n = assembler(&Meta::default(), 1.0, ECRAN, &els, Vec::new()).noeuds;
    assert_eq!((&n[0]["t"], &n[0]["r"], &n[0]["nom"], &n[0]["x"], &n[0]["w"]), (&json!("a11y"), &json!("button"), &json!("Valider"), &json!(10), &json!(100)));
    assert_eq!(n[0]["a"]["aria-selected"], "true");
    assert_eq!(n[1]["a"]["focus"], "true");
}

#[test]
fn a_layer_transform_moves_the_nodes_of_that_layer() {
    let vers = TSTransform::from_translation(vec2(5.0, 7.0));
    let els = elements_a11y(&arbre(), &|_| Some(Place { calque: 2, vers_global: Some(vers) }));
    assert_eq!((els[0].calque, els[0].rect), (2, rect(15.0, 27.0, 100.0, 32.0)));
}

fn element(calque: usize, parent: Option<usize>, r: Rect) -> Element {
    Element { genre: Genre::A11y, calque, rect: r, parent, classes: Vec::new(), rang: None, role: Some("button".into()), etats: BTreeMap::new(), nom: None }
}

#[test]
fn shapes_hang_from_the_deepest_element_of_their_layer() {
    let elements = [element(0, None, rect(0.0, 0.0, 200.0, 100.0)), element(0, Some(0), rect(10.0, 10.0, 80.0, 40.0)), element(1, None, rect(0.0, 0.0, 300.0, 300.0))];
    let mut z = 0;
    let mut formes = extraire(&[plein(rect(12.0, 12.0, 20.0, 10.0), 0, Color32::WHITE), plein(rect(100.0, 60.0, 20.0, 10.0), 0, Color32::WHITE), plein(rect(250.0, 250.0, 60.0, 60.0), 0, Color32::WHITE)], 0, &mut z);
    formes.extend(extraire(&[plein(rect(12.0, 12.0, 20.0, 10.0), 0, Color32::BLACK)], 1, &mut z));
    let n = assembler(&Meta::default(), 1.0, ECRAN, &elements, formes).noeuds;
    // Ordre d'écriture : les formes sous la racine, puis chaque élément, ses formes et ses enfants.
    let element_de = |x: u64, w: u64| n.iter().find(|v| v["t"] == "a11y" && v["x"] == x && v["w"] == w).unwrap_or_else(|| panic!("élément {x} {w} : {n:?}"));
    let (ext, int, flottant) = (element_de(0, 200), element_de(10, 80), element_de(0, 300));
    let interieure = n.iter().find(|v| v["t"] == "rect" && v["x"] == 12 && v["calque"] == 0).expect("forme du bouton");
    assert_eq!((interieure["p"].clone(), interieure["d"].clone()), (int["i"].clone(), json!(3)), "l'élément le plus profond du calque 0");
    let large = n.iter().find(|v| v["t"] == "rect" && v["x"] == 100).expect("forme du fond");
    assert_eq!(large["p"], ext["i"], "dans le grand élément, hors du petit");
    let loin = n.iter().find(|v| v["t"] == "rect" && v["x"] == 250).expect("forme hors de tout");
    assert_eq!((loin["p"].clone(), loin["d"].clone()), (json!(0), json!(1)), "hors des éléments de son calque : sous la racine");
    let flottante = n.iter().find(|v| v["t"] == "rect" && v["calque"] == 1).expect("forme du calque 1");
    assert_eq!(flottante["p"], flottant["i"], "le calque 1 a son propre élément, pas ceux du calque 0");
    let ids: Vec<_> = n.iter().map(|v| v["i"].as_u64().unwrap_or(0)).collect();
    assert_eq!(ids, (1..=n.len() as u64).collect::<Vec<_>>(), "numéros consécutifs dans l'ordre d'écriture");
}

// --- Greffon dans un contexte egui ------------------------------------------------------------

fn contexte() -> egui::Context {
    let ctx = egui::Context::default();
    crate::ui::fonts::install_quiet(&ctx);
    ctx
}

fn entree() -> egui::RawInput {
    egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(ECRAN[0], ECRAN[1]))), ..Default::default() }
}


/// Une image dans `ctx` ; les textures n'ont pas de destinataire dans un essai.
fn image(ctx: &egui::Context, contenu: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let mut out = ctx.run_ui(entree(), contenu);
    out.textures_delta.clear();
    out
}

/// Une image dans `ctx`, avec le greffon armé ; renvoie le fichier écrit et la sortie d'egui.
/// Une première image, greffon au repos, pose l'interface (une fenêtre flottante n'a sa taille
/// qu'à la deuxième) : comme dans l'aperçu, le relevé se fait sur une image stable.
fn releve(ctx: &egui::Context, mut contenu: impl FnMut(&mut egui::Ui)) -> (Value, egui::FullOutput) {
    ctx.enable_accesskit();
    ctx.add_plugin(Releve::new(None, Meta { zone: "essai".into(), ..Default::default() }));
    let _ = image(ctx, &mut contenu);
    assert!(ctx.with_plugin::<Releve, _>(|r| r.texte().is_none()).unwrap_or(false), "au repos, rien n'est relevé");
    ctx.with_plugin::<Releve, _>(Releve::armer);
    let out = image(ctx, &mut contenu);
    let texte = ctx.with_plugin::<Releve, _>(|r| r.texte().map(str::to_owned)).flatten().expect("relevé écrit");
    (serde_json::from_str(&texte).unwrap_or_else(|e| panic!("JSON invalide : {e}
{texte}")), out)
}

fn texte_peint(ui: &egui::Ui, job: egui::text::LayoutJob, pos: Pos2) -> std::sync::Arc<egui::Galley> {
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos, galley.clone(), Color32::WHITE);
    galley
}

#[test]
fn a_text_comes_out_with_its_style_but_never_its_content() {
    use egui::text::{LayoutJob, TextFormat, TextWrapping};
    let ctx = contexte();
    let mut rangees = 0;
    let (v, _) = releve(&ctx, |ui| {
        let mut job = LayoutJob::single_section(
            "Bonjour secret monde invisible".into(),
            TextFormat { font_id: egui::FontId::new(16.0, crate::ui::fonts::medium()), line_height: Some(22.0), color: Color32::from_rgb(251, 251, 251), ..Default::default() },
        );
        job.wrap = TextWrapping { max_width: 70.0, ..Default::default() };
        rangees = texte_peint(ui, job, pos2(30.0, 40.0)).rows.len();
    });
    assert!(rangees >= 2, "le texte doit passer à la ligne pour l'essai : {rangees}");
    let noeuds = v["noeuds"].as_array().expect("noeuds");
    let t = noeuds.iter().find(|n| n["t"] == "texte").unwrap_or_else(|| panic!("{noeuds:?}"));
    let s = &t["s"];
    assert_eq!((&s["font-size"], &s["line-height"], &s["font-weight"], &s["color"]), (&json!("16px"), &json!("22px"), &json!("500"), &json!("rgb(251, 251, 251)")));
    assert!(["figtree", "segoe"].contains(&s["font-family"].as_str().unwrap_or("")), "{s}");
    assert_eq!(t["txt"]["l"], rangees);
    assert_eq!(t["x"], 30);
    assert_eq!(t["y"], 40);
    assert_eq!(t["txt"]["h"], t["h"], "txt.h est la hauteur du galley");
    assert!(t.get("mixte").is_none());
    let fichier = v.to_string();
    for mot in ["Bonjour", "secret", "invisible"] {
        assert!(!fichier.contains(mot), "le texte affiché ne doit pas être écrit : {mot}");
    }
}

#[test]
fn the_longest_section_gives_the_style_of_a_mixed_text() {
    use egui::text::{LayoutJob, TextFormat};
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        let mut job = LayoutJob::default();
        job.append("ab", 0.0, TextFormat { font_id: egui::FontId::new(12.0, egui::FontFamily::Proportional), color: Color32::WHITE, ..Default::default() });
        job.append("cdefgh", 0.0, TextFormat { font_id: egui::FontId::new(18.0, crate::ui::fonts::demi()), color: Color32::RED, ..Default::default() });
        texte_peint(ui, job, pos2(0.0, 0.0));
    });
    let t = v["noeuds"].as_array().and_then(|n| n.iter().find(|n| n["t"] == "texte")).expect("texte");
    assert_eq!((&t["s"]["font-size"], &t["s"]["font-weight"], &t["s"]["color"], &t["mixte"]), (&json!("18px"), &json!("600"), &json!("rgb(255, 0, 0)"), &json!(true)));
}

#[test]
fn a_button_is_an_element_and_its_text_hangs_from_it() {
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        ui.add_space(30.0);
        let _ = ui.button("Valider");
    });
    let n = v["noeuds"].as_array().expect("noeuds");
    let b = n.iter().find(|n| n["t"] == "a11y" && n["nom"] == "Valider").unwrap_or_else(|| panic!("{n:?}"));
    assert_eq!(b["r"], "button");
    let enfants: Vec<_> = n.iter().filter(|f| f["p"] == b["i"]).map(|f| f["t"].clone()).collect();
    assert!(enfants.contains(&json!("texte")), "le texte du bouton est sous lui : {enfants:?}");
    assert_eq!(v["meta"]["zone"], "essai");
    assert_eq!(v["meta"]["version"], 1);
    assert_eq!(v["meta"]["fenetre"], json!([400, 300]));
    assert_eq!(v["meta"]["dpr"], 1);
}

#[test]
fn floating_layers_are_in_the_relevé_in_paint_order() {
    use egui::{Area, Id, Order};
    let ctx = contexte();
    let (v, out) = releve(&ctx, |ui| {
        ui.painter().rect_filled(rect(0.0, 0.0, 400.0, 300.0), 0.0, Color32::from_rgb(1, 1, 1));
        let ctx = ui.ctx().clone();
        Area::new(Id::unique("menu")).order(Order::Foreground).fixed_pos(pos2(200.0, 100.0)).show(&ctx, |ui| {
            ui.painter().rect_filled(rect(200.0, 100.0, 80.0, 60.0), 4.0, Color32::from_rgb(2, 2, 2));
            ui.label("ligne de menu");
        });
        Area::new(Id::unique("infobulle")).order(Order::Tooltip).fixed_pos(pos2(50.0, 200.0)).show(&ctx, |ui| {
            ui.painter().rect_filled(rect(50.0, 200.0, 70.0, 20.0), 4.0, Color32::from_rgb(3, 3, 3));
        });
    });
    let n = v["noeuds"].as_array().expect("noeuds");
    // Une fenêtre qui s'ouvre se fond (sa couleur change) : on les reconnaît à leur place.
    let rect_a = |x: u64| n.iter().find(|f| f["t"] == "rect" && f["x"] == x).unwrap_or_else(|| panic!("rect en x = {x} absent : {n:?}"));
    let (fond, menu, bulle) = (rect_a(0), rect_a(200), rect_a(50));
    let calque = |f: &Value| f["calque"].as_u64().unwrap_or(99);
    assert!(calque(fond) < calque(menu) && calque(menu) < calque(bulle), "calques {} < {} < {}", calque(fond), calque(menu), calque(bulle));
    let z = |f: &Value| f["z"].as_u64().unwrap_or(0);
    assert!(z(fond) < z(menu) && z(menu) < z(bulle), "z dans l'ordre de peinture");
    // Le libellé du menu est un élément du calque du menu (pas du fond), et son texte est dessous.
    let ligne = n.iter().find(|f| f["t"] == "a11y" && f["nom"] == "ligne de menu").unwrap_or_else(|| panic!("{n:?}"));
    assert_eq!(ligne["calque"], menu["calque"]);
    assert!(n.iter().any(|f| f["t"] == "texte" && f["p"] == ligne["i"]), "le texte du menu pend à son libellé");
    // Les formes lues par calque sont, dans l'ordre, celles qu'egui rend à son tour.
    assert_eq!(ctx.with_plugin::<Releve, _>(|r| r.ordre_ok).flatten(), Some(true), "{} formes rendues", out.shapes.len());
    assert_eq!(ctx.with_plugin::<Releve, _>(Releve::resultat).flatten().map(|r| r.map(|r| r.manquantes)), Some(Ok(0)), "aucune forme rendue n'a échappé au greffon");
    assert!(v["meta"].get("formes_non_lues").is_none());
}

#[test]
fn without_the_plugin_nothing_changes() {
    let peindre = |ui: &mut egui::Ui| {
        let _ = ui.button("Valider");
        ui.painter().rect_filled(rect(10.0, 100.0, 50.0, 20.0), 3.0, Color32::BLUE);
    };
    let nu = contexte();
    assert!(nu.with_plugin::<Releve, _>(|_| ()).is_none(), "aucun greffon enregistré");
    let sans = image(&nu, peindre);
    assert!(sans.platform_output.accesskit_update.is_none(), "AccessKit n'est pas activé");

    // Greffon enregistré mais jamais armé : il ne lit rien, n'écrit rien.
    let repos = contexte();
    repos.add_plugin(Releve::new(None, Meta::default()));
    let au_repos = image(&repos, peindre);
    assert_eq!(repos.with_plugin::<Releve, _>(|r| (r.texte().is_none(), r.resultat())), Some((true, None)));
    assert_eq!(sans.shapes, au_repos.shapes);

    // Armé : il lit, mais l'image rendue est la même.
    let arme = contexte();
    let (_, avec) = releve(&arme, peindre);
    assert_eq!(sans.shapes, avec.shapes);
}

#[test]
fn two_runs_give_the_same_file_but_for_the_date() {
    let image = || {
        let ctx = contexte();
        let (mut v, _) = releve(&ctx, |ui| {
            let _ = ui.button("Valider");
            ui.label("Texte");
            ui.painter().rect_stroke(rect(5.0, 150.0, 50.0, 20.0), 3.0, Stroke::new(1.0, Color32::GREEN), StrokeKind::Outside);
        });
        v["meta"]["date"] = Value::Null;
        v
    };
    assert_eq!(image(), image());
}

#[test]
fn the_file_is_written_and_counted() {
    let chemin = std::env::temp_dir().join(format!("ferrocord-releve-essai-{}", std::process::id())).join("sous").join("releve.json");
    let ctx = contexte();
    ctx.enable_accesskit();
    ctx.add_plugin(Releve::new(Some(chemin.clone()), Meta { zone: "ecriture".into(), ..Default::default() }));
    ctx.with_plugin::<Releve, _>(Releve::armer);
    let _ = image(&ctx, |ui| {
        let _ = ui.button("Valider");
    });
    let resume = ctx.with_plugin::<Releve, _>(Releve::resultat).flatten().expect("résultat").expect("écrit");
    let octets = std::fs::read(&chemin).unwrap_or_else(|e| panic!("{e}"));
    let _ = std::fs::remove_dir_all(chemin.parent().and_then(std::path::Path::parent).unwrap_or(&chemin));
    assert_eq!(resume.octets, octets.len());
    let v: Value = serde_json::from_slice(&octets).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(v["noeuds"].as_array().map(Vec::len), Some(resume.noeuds));
    assert_eq!(resume.noeuds, resume.elements + resume.formes);
    assert!(resume.elements >= 1 && resume.formes >= 1, "{resume:?}");
    // Une fois rendu, le résultat est repris une seule fois.
    assert!(ctx.with_plugin::<Releve, _>(Releve::resultat).flatten().is_none());
}

// --- Sondes nommées -----------------------------------------------------------------------------

/// La porte est globale : les essais qui l'ouvrent passent un par un, et la referment.
#[allow(dead_code)]
struct Porte(std::sync::MutexGuard<'static, ()>);

impl Porte {
    fn prendre(ouverte: bool) -> Self {
        static VERROU: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let garde = Porte(VERROU.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if ouverte {
            sonde::ouvrir();
        }
        garde
    }
}

impl Drop for Porte {
    fn drop(&mut self) {
        sonde::fermer();
    }
}

fn sondes(v: &Value, nom: &str) -> Vec<Value> {
    v["noeuds"].as_array().map(|n| n.iter().filter(|n| n["t"] == "sonde" && n["c"] == json!([nom])).cloned().collect()).unwrap_or_default()
}

#[test]
fn the_gate_is_closed_by_default_and_no_argument_is_evaluated() {
    let _porte = Porte::prendre(false);
    assert!(!sonde::actif(), "la porte est fermée par défaut");
    let ctx = contexte();
    let appels = std::cell::Cell::new(0);
    let _ = image(&ctx, |ui| {
        let r = rect(0.0, 0.0, 10.0, 10.0);
        crate::sonde!(ui, "essai.ferme", { appels.set(appels.get() + 1); r }, rang = { appels.set(appels.get() + 1); 3 }, survol = { appels.set(appels.get() + 1); true });
    });
    assert_eq!(appels.get(), 0, "porte fermée : aucun argument n'est évalué");
    let _ = image(&ctx, |ui| {
        let r = rect(0.0, 0.0, 10.0, 10.0);
        sonde::ouvrir();
        crate::sonde!(ui, "essai.ouvert", { appels.set(appels.get() + 1); r }, rang = { appels.set(appels.get() + 1); 3 }, survol = { appels.set(appels.get() + 1); true });
    });
    assert_eq!(appels.get(), 3, "porte ouverte : les arguments sont évalués");
}

#[test]
fn a_probe_is_written_with_its_name_rank_states_and_role() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        crate::sonde!(ui, "salons.ligne", rect(20.0, 30.0, 200.0, 32.0), rang = 2, survol = true, non_lu = true, muet = false, actif = true, role = "listitem");
        crate::sonde!(ui, "salons.ligne", rect(20.0, 62.0, 200.0, 32.0), rang = 3);
    });
    let s = sondes(&v, "salons.ligne");
    assert_eq!(s.len(), 2, "{v}");
    let a = &s[0];
    assert_eq!((&a["x"], &a["y"], &a["w"], &a["h"], &a["k"], &a["r"]), (&json!(20), &json!(30), &json!(200), &json!(32), &json!(2), &json!("listitem")));
    assert_eq!(a["a"], json!({ "survol": "true", "non-lu": "true", "active": "true" }), "seuls les états vrais, écrits comme le banc les lit");
    assert!(s[1].get("a").is_none() && s[1].get("r").is_none() && s[1]["k"] == 3, "{}", s[1]);
}

#[test]
fn probes_are_kept_for_the_pass_only() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    ctx.enable_accesskit();
    ctx.add_plugin(Releve::new(None, Meta::default()));
    // Le greffon n'a pas besoin d'être armé : l'aperçu l'arme pendant la passe qu'il relève.
    let _ = image(&ctx, |ui| crate::sonde!(ui, "essai.passe", rect(0.0, 0.0, 10.0, 10.0)));
    assert_eq!(ctx.with_plugin::<Releve, _>(|r| r.reperes_gardes()), Some(1), "la passe a posé son repère");
    let _ = image(&ctx, |_| {});
    assert_eq!(ctx.with_plugin::<Releve, _>(|r| r.reperes_gardes()), Some(0), "la passe suivante repart de zéro");
}

#[test]
fn a_probe_without_rank_gets_its_place_among_its_namesakes() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        crate::sonde!(ui, "liste.ligne", rect(0.0, 0.0, 100.0, 20.0));
        crate::sonde!(ui, "autre", rect(0.0, 20.0, 100.0, 20.0));
        crate::sonde!(ui, "liste.ligne", rect(0.0, 40.0, 100.0, 20.0));
        crate::sonde!(ui, "liste.ligne", rect(0.0, 60.0, 100.0, 20.0), rang = 9);
    });
    let rangs: Vec<_> = sondes(&v, "liste.ligne").iter().map(|s| s["k"].clone()).collect();
    assert_eq!(rangs, vec![json!(0), json!(1), json!(9)], "ordre de pose, sauf rang donné : {v}");
    assert_eq!(sondes(&v, "autre")[0]["k"], json!(0));
}

#[test]
fn probes_nest_by_containment_in_their_layer() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        // Posés dans le désordre : le petit d'abord.
        crate::sonde!(ui, "interieur", rect(30.0, 30.0, 40.0, 20.0));
        crate::sonde!(ui, "colonne", rect(0.0, 0.0, 100.0, 200.0));
        crate::sonde!(ui, "carte", rect(10.0, 10.0, 80.0, 100.0));
        crate::sonde!(ui, "ailleurs", rect(200.0, 0.0, 50.0, 50.0));
    });
    let un = |nom: &str| sondes(&v, nom).into_iter().next().unwrap_or_else(|| panic!("sonde {nom} : {v}"));
    let (col, carte, dedans, ailleurs) = (un("colonne"), un("carte"), un("interieur"), un("ailleurs"));
    assert_eq!((col["p"].clone(), col["d"].clone()), (json!(0), json!(1)));
    assert_eq!((carte["p"].clone(), carte["d"].clone()), (col["i"].clone(), json!(2)));
    assert_eq!((dedans["p"].clone(), dedans["d"].clone()), (carte["i"].clone(), json!(3)), "le plus profond qui le contient");
    assert_eq!(ailleurs["p"], json!(0));
}

#[test]
fn a_probe_wins_over_an_accessibility_node_of_the_same_box_and_hosts_the_shapes() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        ui.add_space(30.0);
        let reponse = ui.button("Valider");
        crate::sonde!(ui, "bouton", reponse.rect, role = "button");
    });
    let n = v["noeuds"].as_array().expect("noeuds");
    let b = &sondes(&v, "bouton")[0];
    let ak = n.iter().find(|n| n["t"] == "a11y" && n["nom"] == "Valider").unwrap_or_else(|| panic!("{n:?}"));
    assert_eq!(ak["p"], b["i"], "le nœud d'accessibilité est sous le repère qui le contient");
    let fond = n.iter().find(|f| f["t"] == "rect").unwrap_or_else(|| panic!("{n:?}"));
    assert_eq!(fond["p"], b["i"], "les formes pendent au repère, pas au nœud de même boîte");
    assert!(n.iter().any(|f| f["t"] == "texte" && f["p"] == b["i"]));
}

#[test]
fn the_same_probe_posed_twice_is_written_once_and_a_frame_gives_its_outline() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::same(6)).stroke(Stroke::new(2.0, Color32::RED)).show(ui, |ui| {
            ui.add_space(20.0);
            crate::sonde!(ui, "cadre", sonde::cadre(ui));
            crate::sonde!(ui, "cadre", sonde::cadre(ui));
        });
    });
    let c = sondes(&v, "cadre");
    assert_eq!(c.len(), 1, "{v}");
    // Marge de 6 et contour de 2 : 8 de chaque côté du contenu ; l'interface commence à 8, 8.
    assert_eq!((&c[0]["x"], &c[0]["y"], &c[0]["h"]), (&json!(0), &json!(0), &json!(36)), "{}", c[0]);
}

#[test]
fn only_the_last_pass_of_an_image_counts() {
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let (v, _) = releve(&ctx, |ui| {
        let premiere = ui.ctx().current_pass_index() == 0;
        if premiere {
            ui.ctx().request_discard("essai");
            crate::sonde!(ui, "passe.premiere", rect(0.0, 0.0, 10.0, 10.0));
        } else {
            crate::sonde!(ui, "passe.seconde", rect(0.0, 0.0, 10.0, 10.0));
        }
    });
    assert!(sondes(&v, "passe.premiere").is_empty(), "la passe refaite ne compte pas : {v}");
    assert_eq!(sondes(&v, "passe.seconde").len(), 1, "{v}");
}

#[test]
fn a_probe_outside_the_clip_is_dropped_and_one_in_a_moved_layer_is_in_window_coordinates() {
    use egui::{Area, Id, LayerId, Order};
    let _porte = Porte::prendre(true);
    let ctx = contexte();
    let id = Id::unique("sonde-deplacee");
    let (v, _) = releve(&ctx, |ui| {
        let ctx = ui.ctx().clone();
        ui.set_clip_rect(rect(0.0, 0.0, 100.0, 100.0));
        crate::sonde!(ui, "rognee", rect(150.0, 150.0, 20.0, 20.0));
        crate::sonde!(ui, "visible", rect(10.0, 10.0, 20.0, 20.0));
        ctx.set_transform_layer(LayerId::new(Order::Foreground, id), TSTransform::new(vec2(30.0, 20.0), 2.0));
        Area::new(id).order(Order::Foreground).fixed_pos(pos2(100.0, 50.0)).show(&ctx, |ui| {
            crate::sonde!(ui, "flottante", rect(100.0, 50.0, 40.0, 10.0));
        });
    });
    assert!(sondes(&v, "rognee").is_empty());
    let f = &sondes(&v, "flottante")[0];
    assert_eq!((&f["x"], &f["y"], &f["w"], &f["h"]), (&json!(230), &json!(120), &json!(80), &json!(20)), "{f}");
    assert!(f["calque"].as_u64() > sondes(&v, "visible")[0]["calque"].as_u64(), "la fenêtre flottante est au-dessus");
}

#[test]
fn the_image_is_the_same_with_probes_on() {
    let peindre = |ui: &mut egui::Ui| {
        let r = ui.button("Valider").rect;
        crate::sonde!(ui, "bouton", r, survol = true);
        ui.painter().rect_filled(rect(10.0, 100.0, 50.0, 20.0), 3.0, Color32::BLUE);
    };
    let ferme = {
        let _porte = Porte::prendre(false);
        image(&contexte(), peindre)
    };
    let _porte = Porte::prendre(true);
    let (_, ouvert) = releve(&contexte(), peindre);
    assert_eq!(ferme.shapes, ouvert.shapes, "une sonde ne peint rien");
}

#[test]
fn a_transformed_layer_is_written_in_window_coordinates() {
    use egui::{Area, Id, LayerId, Order};
    let ctx = contexte();
    let id = Id::unique("deplace");
    let (v, _) = releve(&ctx, |ui| {
        let ctx = ui.ctx().clone();
        // Décalé de (30, 20) et doublé, comme une fenêtre qu'on glisse ou qu'on agrandit.
        ctx.set_transform_layer(LayerId::new(Order::Foreground, id), TSTransform::new(vec2(30.0, 20.0), 2.0));
        Area::new(id).order(Order::Foreground).fixed_pos(pos2(100.0, 50.0)).show(&ctx, |ui| {
            ui.painter().rect_filled(rect(100.0, 50.0, 40.0, 10.0), 0.0, Color32::from_rgb(9, 9, 9));
        });
    });
    let n = v["noeuds"].as_array().expect("noeuds");
    assert_eq!(n.len(), 1, "{n:?}");
    let r = &n[0];
    assert_eq!((&r["t"], &r["x"], &r["y"], &r["w"], &r["h"]), (&json!("rect"), &json!(230), &json!(120), &json!(80), &json!(20)), "{r}");
    assert_eq!(ctx.with_plugin::<Releve, _>(|r| r.ordre_ok).flatten(), Some(true));
}
