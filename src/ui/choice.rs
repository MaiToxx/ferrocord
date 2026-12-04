//! Cases à cocher et boutons radio : un seul dessin pour les réglages, les
//! fenêtres et les menus. Dans les préréglages calqués il suit le client
//! (`Tokens::choice_look`) ; ailleurs, le point d'entrée rend ce que rend egui.

use crate::theme::{icons, icons::Icon, ChoiceLook, Tokens, CHECK_EDGE, RADIO_EDGE};
use eframe::egui::{self, epaint, Atom, Atoms, Color32, IdSalt, IntoAtoms, Painter, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetAtom, WidgetInfo};

/// Fond sur lequel les cases des pages et des fenêtres sont posées (celui d'un menu est passé par les menus).
fn page_ground(t: &Tokens) -> Color32 {
    t.colors.bg2
}

/// Dessine une case (préréglages calqués) dans `rect`, au côté du client : non cochée, contour gris sur fond noir à 8 % ;
/// cochée, aplat d'accent et coche `on_accent`. `ground` : le fond qui la porte (un aplat qui s'y
/// détache mal est bordé du gris du contour). Sert aussi aux lignes de menu.
pub(crate) fn paint_check(p: &Painter, t: &Tokens, rect: Rect, on: bool, hot: bool, ground: Color32) {
    let Some(look) = t.choice_look() else { return };
    let r = Rect::from_center_size(rect.center(), Vec2::splat(look.side));
    let radius = look.radius.round().clamp(0.0, 255.0) as u8;
    if on {
        let stroke = t.choice_on_edge(ground).map_or(Stroke::NONE, |c| Stroke::new(CHECK_EDGE, c));
        p.add(epaint::RectShape::new(r, radius, look.on_fill, stroke, StrokeKind::Inside));
        icons::paint(Icon::Check, p, r.shrink(3.0), look.mark);
    } else {
        p.add(epaint::RectShape::new(r, radius, look.off_fill, Stroke::new(CHECK_EDGE, t.choice_edge(hot)), StrokeKind::Inside));
    }
}

/// Dessine un bouton radio (préréglages calqués) dans `rect`, au côté du client : non choisi, anneau gris de 2 ; choisi,
/// disque d'accent et point `on_accent` au centre.
pub(crate) fn paint_radio(p: &Painter, t: &Tokens, rect: Rect, on: bool, hot: bool, ground: Color32) {
    let Some(look) = t.choice_look() else { return };
    let (center, half) = (rect.center(), look.side / 2.0);
    if on {
        let stroke = t.choice_on_edge(ground).map_or(Stroke::NONE, |c| Stroke::new(CHECK_EDGE, c));
        p.add(epaint::CircleShape { center, radius: half - stroke.width, fill: look.on_fill, stroke });
        p.circle_filled(center, (look.side * 0.2).round(), look.mark);
    } else {
        p.circle_stroke(center, half - RADIO_EDGE, Stroke::new(RADIO_EDGE, t.choice_edge(hot)));
    }
}

/// Qui dessine : une case ou un bouton radio.
#[derive(Clone, Copy)]
enum Form {
    Check,
    Radio,
}

/// Contrôle des préréglages calqués : même mise en page que celui d'egui (case à gauche, écart
/// du thème, libellé cliquable, au moins la hauteur d'un contrôle), dessin du client.
fn drawn<'a>(ui: &mut Ui, t: &Tokens, look: &ChoiceLook, shape: Form, on: bool, mut atoms: Atoms<'a>) -> Response {
    let mut min_size = Vec2::splat(ui.spacing().interact_size.y);
    min_size.y = min_size.y.max(look.side);
    // Pour centrer la case sur `min_size`, son emplacement est au moins aussi haut.
    let icon_size = Vec2::new(look.side, min_size.y.max(look.side));
    let slot = IdSalt::new("case_ou_radio");
    atoms.push_left(Atom::custom(slot, icon_size));
    let text = atoms.text().map(String::from);
    let mut prepared = WidgetAtom::new(atoms).sense(Sense::click()).min_size(min_size).allocate(ui);
    let role = match shape {
        Form::Check => egui::Role::CheckBox,
        Form::Radio => egui::Role::RadioButton,
    };
    prepared.response.widget_info(|| WidgetInfo::selected(role, ui.is_enabled(), on, text.as_deref().unwrap_or("")));
    if !ui.is_rect_visible(prepared.response.rect) {
        return prepared.response;
    }
    prepared.fallback_text_color = ui.style().interact(&prepared.response).text_color();
    let hot = prepared.response.hovered();
    let out = prepared.paint(ui);
    if let Some(rect) = out.rect(slot) {
        let ground = page_ground(t);
        crate::sonde!(ui, if matches!(shape, Form::Check) { "case" } else { "radio" }, rect, choisi = on, survol = hot);
        match shape {
            Form::Check => paint_check(ui.painter(), t, rect, on, hot, ground),
            Form::Radio => paint_radio(ui.painter(), t, rect, on, hot, ground),
        }
    }
    out.response
}

/// Case à cocher suivie de son libellé (`()` : la case seule). Même rôle, même clavier et même cible
/// que celle d'egui, qui reste le rendu des préréglages non calqués.
pub(crate) fn check_box<'a>(ui: &mut Ui, t: &Tokens, checked: &'a mut bool, label: impl IntoAtoms<'a>) -> Response {
    let Some(look) = t.choice_look() else { return ui.checkbox(checked, label) };
    let mut r = drawn(ui, t, &look, Form::Check, *checked, label.into_atoms());
    if r.clicked() {
        *checked = !*checked;
        r.mark_changed();
    }
    r
}

/// Bouton radio suivi de son libellé.
pub(crate) fn radio<'a>(ui: &mut Ui, t: &Tokens, selected: bool, label: impl IntoAtoms<'a>) -> Response {
    let Some(look) = t.choice_look() else { return ui.radio(selected, label) };
    drawn(ui, t, &look, Form::Radio, selected, label.into_atoms())
}

/// Bouton radio qui donne `value` à `current` quand on le choisit.
pub(crate) fn radio_value<'a, V: PartialEq>(ui: &mut Ui, t: &Tokens, current: &mut V, value: V, label: impl IntoAtoms<'a>) -> Response {
    let mut r = radio(ui, t, *current == value, label);
    if r.clicked() && *current != value {
        *current = value;
        r.mark_changed();
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;
    use eframe::egui::{accesskit::{Role, Toggled}, epaint::Shape, Color32, Event, Key, Modifiers, PointerButton, RawInput};

    fn setup(p: Preset) -> (egui::Context, Tokens) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::fonts::install_quiet(&ctx);
        let t = p.tokens().scaled();
        t.apply(&ctx);
        (ctx, t)
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>, f: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let mut out = ctx.run_ui(RawInput { events, ..Default::default() }, f);
        out.textures_delta.clear();
        out
    }

    fn flat(out: &egui::FullOutput) -> Vec<Shape> {
        out.shapes.iter().map(|s| s.shape.clone()).collect()
    }

    /// Une case non cochée : carré de 20, rayon 4, fond noir à 8 %, contour de 1 ; cochée : aplat
    /// d'accent, sans contour, coche `on_accent` ; un bouton radio non choisi : anneau de 2 ; choisi :
    /// disque d'accent et point `on_accent` au centre.
    #[test]
    fn calque_boxes_follow_the_client() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let (ctx, t) = setup(p);
            let look = t.choice_look().unwrap();
            let run = |on: bool, radio_on: bool| {
                let mut c = on;
                let out = frame(&ctx, vec![], |ui| {
                    check_box(ui, &t, &mut c, "Case");
                    radio(ui, &t, radio_on, "Radio");
                });
                flat(&out)
            };
            let rects = |shapes: &[Shape]| shapes.iter().filter_map(|s| if let Shape::Rect(r) = s { Some(r.clone()) } else { None }).filter(|r| r.rect.width() == 20.0 && r.rect.height() == 20.0).collect::<Vec<_>>();
            let circles = |shapes: &[Shape]| shapes.iter().filter_map(|s| if let Shape::Circle(c) = s { Some(*c) } else { None }).collect::<Vec<_>>();
            let off = run(false, false);
            let r = rects(&off);
            assert_eq!(r.len(), 1, "{} case non cochée", p.key());
            assert_eq!((r[0].corner_radius.nw, r[0].fill, r[0].stroke.width), (4, look.off_fill, 1.0), "{}", p.key());
            assert_eq!(r[0].stroke.color, t.choice_edge(false), "{}", p.key());
            let c = circles(&off);
            assert_eq!(c.len(), 1, "{} radio non choisi", p.key());
            assert_eq!((c[0].fill, c[0].stroke.width, c[0].stroke.color), (Color32::TRANSPARENT, 2.0, t.choice_edge(false)), "{}", p.key());
            let on = run(true, true);
            let r = rects(&on);
            assert_eq!((r.len(), r[0].fill), (1, look.on_fill), "{} case cochée", p.key());
            assert!(r[0].stroke.width == 0.0 || t.choice_on_edge(t.colors.bg2).is_some(), "{} pas de contour sur l'aplat", p.key());
            let c = circles(&on);
            assert_eq!(c.len(), 2, "{} radio choisi : disque et point", p.key());
            assert_eq!((c[0].fill, c[1].fill), (look.on_fill, look.mark), "{}", p.key());
            assert_eq!(c[0].center, c[1].center, "{} point au centre", p.key());
        }
    }

    /// L'emprise extérieure d'un bouton radio est exactement son côté : epaint trace le contour d'un
    /// cercle à l'extérieur du rayon, donc rayon + épaisseur du trait = côté / 2, non choisi, choisi
    /// sans bord, et choisi bordé (Cendre sur le fond d'un menu). Le point central ne bouge pas.
    #[test]
    fn radio_outer_edge_is_exactly_the_side() {
        let circles = |t: &Tokens, on: bool, ground: Color32| {
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(RawInput::default(), |ui| {
                let rect = egui::Rect::from_center_size(egui::pos2(50.0, 50.0), egui::vec2(20.0, 20.0));
                paint_radio(ui.painter(), t, rect, on, false, ground);
            });
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|s| if let Shape::Circle(c) = &s.shape { Some(*c) } else { None }).collect::<Vec<_>>()
        };
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let half = t.choice_look().unwrap().side / 2.0;
            let off = circles(&t, false, t.colors.bg2);
            assert_eq!(off.len(), 1, "{}", p.key());
            assert_eq!(off[0].radius + off[0].stroke.width, half, "{} non choisi", p.key());
            let on = circles(&t, true, t.colors.bg2);
            assert_eq!(on.len(), 2, "{}", p.key());
            assert_eq!(on[0].radius + on[0].stroke.width, half, "{} choisi", p.key());
            assert_eq!(on[1].center, on[0].center, "{} point au centre", p.key());
        }
        // Choisi et bordé : Cendre dans un menu (l'accent n'y tient pas 3:1).
        let t = Preset::Cendre.tokens();
        let on = circles(&t, true, t.colors.menu_bg);
        assert!(on[0].stroke.width > 0.0, "bordé");
        assert_eq!(on[0].radius + on[0].stroke.width, t.choice_look().unwrap().side / 2.0);
    }

    /// Ailleurs que dans les préréglages calqués : exactement le rendu d'egui.
    #[test]
    fn other_presets_keep_the_egui_look() {
        let (ctx, t) = setup(Preset::Rouille);
        let ours = frame(&ctx, vec![], |ui| {
            check_box(ui, &t, &mut true, "Case");
            radio(ui, &t, true, "Radio");
        });
        let theirs = frame(&ctx, vec![], |ui| {
            ui.checkbox(&mut true, "Case");
            let _ = ui.radio(true, "Radio");
        });
        assert_eq!(flat(&ours).len(), flat(&theirs).len());
        for (a, b) in flat(&ours).iter().zip(flat(&theirs).iter()) {
            match (a, b) {
                (Shape::Rect(a), Shape::Rect(b)) => assert_eq!((a.rect, a.fill, a.stroke), (b.rect, b.fill, b.stroke)),
                (Shape::Circle(a), Shape::Circle(b)) => assert_eq!((a.center, a.radius, a.fill, a.stroke), (b.center, b.radius, b.fill, b.stroke)),
                _ => {}
            }
        }
    }

    /// Accessibilité : rôle, état coché, nom = libellé ; Tab y arrive, Espace bascule ; désactivé, il
    /// le dit ; la cible n'est pas plus petite qu'avec egui et le libellé est cliquable.
    #[test]
    fn boxes_stay_accessible() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let (ctx, t) = setup(p);
            let mut checked = false;
            let mut choice = 0;
            let run = |ctx: &egui::Context, events: Vec<Event>, enabled: bool, checked: &mut bool, choice: &mut i32| {
                let mut sizes = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
                let out = frame(ctx, events, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        sizes.0 = check_box(ui, &t, checked, "Notifier").rect.size();
                        sizes.1 = radio_value(ui, &t, choice, 1, "Tout").rect.size();
                    });
                    sizes.2 = ui.checkbox(&mut false, "Notifier").rect.size();
                });
                (out, sizes)
            };
            let (out, sizes) = run(&ctx, vec![], true, &mut checked, &mut choice);
            let nodes = crate::ui::a11y::tests::nodes(&out);
            let find = |role: Role, label: &str| nodes.iter().find(|n| n.role() == role && n.label() == Some(label)).cloned();
            let cb = find(Role::CheckBox, "Notifier").unwrap_or_else(|| panic!("{} : case sans rôle ou sans nom", p.key()));
            assert_eq!(cb.toggled(), Some(Toggled::False), "{}", p.key());
            assert!(!cb.is_disabled(), "{}", p.key());
            let rb = find(Role::RadioButton, "Tout").unwrap_or_else(|| panic!("{} : radio sans rôle ou sans nom", p.key()));
            assert_eq!(rb.toggled(), Some(Toggled::False), "{}", p.key());
            assert!((sizes.0.x - sizes.2.x).abs() < 0.5 && sizes.0.y >= sizes.2.y, "{} cible de la case : {:?} contre {:?}", p.key(), sizes.0, sizes.2);
            assert!(sizes.0.y >= 20.0 && sizes.1.y >= 20.0, "{}", p.key());
            // Tab : la case prend le clavier ; Espace la coche.
            let key = |k: Key| Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: Modifiers::NONE };
            run(&ctx, vec![key(Key::Tab)], true, &mut checked, &mut choice);
            run(&ctx, vec![], true, &mut checked, &mut choice);
            run(&ctx, vec![key(Key::Space)], true, &mut checked, &mut choice);
            assert!(checked, "{} : Tab puis Espace cochent la case", p.key());
            // Un clic sur le libellé (loin de la case) la bascule aussi.
            let (out, _) = run(&ctx, vec![], true, &mut checked, &mut choice);
            let label_at = crate::ui::a11y::tests::nodes(&out).iter().find(|n| n.role() == Role::CheckBox).and_then(|n| n.bounds()).map(|b| egui::pos2((b.x1 - 4.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).unwrap();
            let click = |pressed| Event::PointerButton { pos: label_at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            run(&ctx, vec![Event::PointerMoved(label_at)], true, &mut checked, &mut choice);
            run(&ctx, vec![click(true)], true, &mut checked, &mut choice);
            run(&ctx, vec![click(false)], true, &mut checked, &mut choice);
            assert!(!checked, "{} : le libellé est cliquable", p.key());
            // Désactivé : dit désactivé, ne bascule pas.
            let (out, _) = run(&ctx, vec![], false, &mut checked, &mut choice);
            let dis = crate::ui::a11y::tests::nodes(&out).iter().find(|n| n.role() == Role::CheckBox && n.label() == Some("Notifier") && n.is_disabled()).is_some();
            assert!(dis, "{} : état désactivé non dit", p.key());
        }
    }
}
