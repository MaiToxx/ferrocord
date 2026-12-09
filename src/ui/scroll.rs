//! Distance parcourue par un cran de molette.
//!
//! egui avance de 40 points par cran ; Discord (Chromium) de 100 pixels CSS
//! pour le réglage de Windows par défaut (3 lignes par cran), soit deux fois
//! et demie plus : la molette paraissait lente. Ici, un cran vaut
//! [`NOTCH_POINTS`] pour 3 lignes, suit le nombre de lignes réglé dans
//! Windows, et se règle (« Vitesse de défilement », `local.toml`).
//!
//! winit ne donne sous Windows que des crans (`MouseScrollDelta::LineDelta`,
//! 1.0 par cran, fractions pour un pavé tactile), jamais le nombre de lignes
//! de Windows : il est lu à part (`machine::windows_wheel_lines`).
//!
//! La distance est en points : avec le zoom de l'interface, elle grandit à
//! l'écran comme le texte, comme dans Chromium.
//!
//! Le défilement au clic du milieu (courbe de vitesse, zone morte, machine de session) est adapté de
//! Serein (crates/ui/src/scroll.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use eframe::egui;

/// Points parcourus par un cran, pour 3 lignes par cran et une vitesse de 100 %.
pub const NOTCH_POINTS: f32 = 100.0;
/// Lignes par cran de Windows par défaut (et quand le réglage est inconnu
/// ou vaut « un écran à la fois »).
pub const DEFAULT_LINES: u32 = 3;
/// Au-delà, un cran dépasserait la hauteur d'une petite fenêtre.
const MAX_LINES: u32 = 12;

/// Points par cran pour `lines` lignes par cran (Windows) et une vitesse de
/// `percent` % (réglage de l'utilisateur).
pub fn notch_points(lines: Option<u32>, percent: u16) -> f32 {
    let lines = lines.filter(|n| *n > 0).unwrap_or(DEFAULT_LINES).min(MAX_LINES);
    let percent = percent.clamp(crate::state::local::SCROLL_MIN, crate::state::local::SCROLL_MAX);
    NOTCH_POINTS * lines as f32 / DEFAULT_LINES as f32 * f32::from(percent) / 100.0
}

/// Règle la distance d'un cran pour toutes les listes (egui convertit lui-même
/// les crans en points, pour la liste des messages comme pour les autres).
pub fn apply(ctx: &egui::Context, lines: Option<u32>, percent: u16) {
    let points = notch_points(lines, percent);
    ctx.options_mut(|o| o.input_options.line_scroll_speed = points);
}

/// Distance de molette ramenée à l'échelle d'origine d'egui (40 points par
/// cran) : pour ce qui lit la molette autrement que pour défiler (zoom de la
/// visionneuse), et ne doit pas changer avec la vitesse de défilement.
pub fn in_egui_notches(ctx: &egui::Context, points: f32) -> f32 {
    const EGUI_NOTCH: f32 = 40.0;
    let speed = ctx.options(|o| o.input_options.line_scroll_speed);
    if speed > 0.0 { points * EGUI_NOTCH / speed } else { points }
}

// ------------------------------------------------------------------ défilement au clic du milieu

/// Distance (points) autour du repère où le pointeur ne fait pas défiler.
pub const DEAD_ZONE: f32 = 15.0;
/// Vitesse plafond, en points par seconde.
pub const MAX_SPEED: f32 = 48_000.0;

/// Vitesse de défilement (points par seconde, signée comme `offset`) pour un pointeur à `offset` points
/// du repère : rien dans la zone morte (qui ne fait que bloquer, sans être soustraite de la distance),
/// puis `0,11 · d^2,2`, plafonnée.
pub fn speed(offset: f32) -> f32 {
    let d = offset.abs();
    if d <= DEAD_ZONE {
        return 0.0;
    }
    offset.signum() * (0.11 * d.powf(2.2)).min(MAX_SPEED)
}

/// Session de défilement au clic du milieu : le repère posé à l'appui, la dernière position vue du
/// pointeur et si la session continue après le relâchement (clic simple) ou s'arrête à lui (appui
/// maintenu et glissé).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Auto {
    pub origin: egui::Pos2,
    pub cursor: egui::Pos2,
    pub latched: bool,
    /// Bouton encore enfoncé.
    pub held: bool,
}

/// Ce qu'une session fait de la liste visée : décalage vertical à ajouter pendant `dt` secondes, signé
/// comme la molette de la liste (positif : vers le haut).
pub fn wheel_delta(a: &Auto, dt: f32) -> f32 {
    -speed(a.cursor.y - a.origin.y) * dt.clamp(0.0, 0.05)
}

fn auto_id() -> egui::Id {
    egui::Id::unique("ferrocord.defilement-milieu")
}

fn feed_id() -> egui::Id {
    egui::Id::unique("ferrocord.defilement-milieu.fil")
}

/// Session en cours, s'il y en a une.
pub fn auto(ctx: &egui::Context) -> Option<Auto> {
    ctx.data(|d| d.get_temp::<Auto>(auto_id()))
}

fn set_auto(ctx: &egui::Context, a: Option<Auto>) {
    ctx.data_mut(|d| match a {
        Some(a) => {
            d.insert_temp(auto_id(), a);
        }
        None => {
            d.remove::<Auto>(auto_id());
        }
    });
}

/// La liste des messages dit où elle est et sur quelle couche (à chaque image qu'elle est dessinée) :
/// seuls les appuis du milieu qui tombent dessus, au sommet de la pile des couches, la font défiler.
pub fn note_feed(ctx: &egui::Context, rect: egui::Rect, layer: egui::LayerId) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        d.insert_temp(feed_id(), (rect, layer, pass));
        // Les zones de l'image d'avant ne valent plus : une image sans aucune zone ne laisse rien derrière elle.
        let hot = d.get_temp_mut_or_default::<Hot>(feed_id());
        if hot.pass != pass {
            hot.pass = pass;
            hot.rects.clear();
        }
    });
}

/// Zones cliquables du fil (liens, mentions, emojis...) de l'image en cours : un appui du milieu dessus
/// ne démarre pas de session. La liste est vidée à la première note d'une nouvelle passe.
#[derive(Clone, Default)]
struct Hot {
    pass: u64,
    rects: Vec<egui::Rect>,
}

/// Note les zones cliquables posées par une ligne du fil.
pub fn note_zones(ctx: &egui::Context, rects: impl Iterator<Item = egui::Rect>) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let hot = d.get_temp_mut_or_default::<Hot>(feed_id());
        if hot.pass != pass {
            hot.pass = pass;
            hot.rects.clear();
        }
        hot.rects.extend(rects);
    });
}

/// Zone et couche de la liste des messages, si elle a été dessinée à l'image qui vient de finir (ou celle d'avant).
fn feed(ctx: &egui::Context) -> Option<(egui::Rect, egui::LayerId)> {
    let (rect, layer, pass) = ctx.data(|d| d.get_temp::<(egui::Rect, egui::LayerId, u64)>(feed_id()))?;
    (ctx.cumulative_pass_nr().saturating_sub(pass) <= 2).then_some((rect, layer))
}

/// Vrai si `pos` est sur la liste, à découvert : ni une couche posée par-dessus (sélecteur, palette,
/// carte, barre d'actions), ni un lien, une mention ou un emoji.
fn starts_on_feed(ctx: &egui::Context, feed: Option<(egui::Rect, egui::LayerId)>, pos: egui::Pos2) -> bool {
    let Some((rect, layer)) = feed else { return false };
    // Un panneau n'est pas une zone de la pile : rien au point (`None`) ou la couche du fil, c'est la
    // liste à découvert ; toute autre couche (fenêtre, carte, sélecteur) est posée par-dessus.
    if !rect.contains(pos) || ctx.layer_id_at(pos).is_some_and(|top| top != layer) {
        return false;
    }
    let pass = ctx.cumulative_pass_nr();
    !ctx.data(|d| d.get_temp::<Hot>(feed_id()).is_some_and(|h| pass.saturating_sub(h.pass) <= 2 && h.rects.iter().any(|r| r.contains(pos))))
}

/// Passe les événements d'une image dans la session (avant que egui les voie). L'appui du milieu sur la
/// liste des messages est retiré des événements : egui y commencerait une sélection de texte. Ailleurs,
/// et quand le bouton du milieu sert d'appui-pour-parler (`keep_middle`), rien ne change.
///
/// La session s'arrête à Échap (retiré), à la molette, à un clic d'un autre bouton, à la perte du focus,
/// au relâchement d'un appui glissé, et quand la liste n'est plus dessinée.
pub fn filter_events(ctx: &egui::Context, events: &mut Vec<egui::Event>, keep_middle: bool) {
    let feed = feed(ctx);
    let mut cur = auto(ctx);
    let before = cur;
    if cur.is_some() && feed.is_none() {
        cur = None;
    }
    events.retain(|e| match e {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed, .. } if !keep_middle => {
            if *pressed {
                if cur.is_some() {
                    // Un nouvel appui arrête la session.
                    cur = None;
                    return false;
                }
                if starts_on_feed(ctx, feed, *pos) {
                    cur = Some(Auto { origin: *pos, cursor: *pos, latched: false, held: true });
                    return false;
                }
                true
            } else if let Some(a) = cur.as_mut().filter(|a| a.held) {
                a.held = false;
                a.latched = (a.cursor - a.origin).y.abs() <= DEAD_ZONE;
                if !a.latched {
                    cur = None;
                }
                false
            } else {
                true
            }
        }
        egui::Event::PointerMoved(p) => {
            if let Some(a) = cur.as_mut() {
                a.cursor = *p;
            }
            true
        }
        egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } if cur.is_some() => {
            cur = None;
            false
        }
        egui::Event::MouseWheel { .. } | egui::Event::WindowFocused(false) => {
            cur = None;
            true
        }
        egui::Event::PointerButton { button, pressed: true, .. } if *button != egui::PointerButton::Middle => {
            cur = None;
            true
        }
        _ => true,
    });
    if cur != before {
        set_auto(ctx, cur);
        ctx.request_repaint();
    }
}

/// Peint le repère rond au point d'appui et donne la forme du curseur, tant que la session dure.
pub fn paint_auto(ctx: &egui::Context, t: &crate::theme::Tokens) {
    let Some(a) = auto(ctx) else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("ferrocord.defilement-milieu.repere")));
    let (c, r) = (a.origin, 12.0);
    painter.circle_filled(c, r, t.colors.bg3);
    painter.circle_stroke(c, r, egui::Stroke::new(1.0, t.colors.muted));
    for dir in [-1.0, 1.0] {
        let tip = egui::pos2(c.x, c.y + dir * 7.0);
        let base = c.y + dir * 2.5;
        painter.add(egui::Shape::convex_polygon(vec![tip, egui::pos2(c.x - 4.0, base), egui::pos2(c.x + 4.0, base)], t.colors.text, egui::Stroke::NONE));
    }
    // Pas de demande d'image ici : les mouvements du pointeur réveillent l'interface, et la liste en
    // demande une quand elle peut encore bouger.
    ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notch_is_a_hundred_points_by_default_and_follows_the_settings() {
        assert_eq!(notch_points(None, 100), 100.0);
        assert_eq!(notch_points(Some(3), 100), 100.0);
        assert_eq!(notch_points(Some(6), 100), 200.0);
        assert_eq!(notch_points(Some(3), 50), 50.0);
        assert_eq!(notch_points(Some(1), 300), 100.0);
        // Réglage absurde ou « un écran à la fois » : bornes.
        assert_eq!(notch_points(Some(0), 100), 100.0);
        assert_eq!(notch_points(Some(1000), 100), 400.0);
        assert_eq!(notch_points(Some(3), 0), notch_points(Some(3), crate::state::local::SCROLL_MIN));
    }

    /// Un cran de `lines` dans une `ScrollArea` ordinaire, images jouées tant
    /// qu'egui en redemande : distance parcourue et nombre d'images.
    fn notch(ctx: &egui::Context, time: &mut f64, dt: f64, lines: f32) -> (f32, usize) {
        let offset = std::cell::Cell::new(0.0f32);
        let mut frames = 0;
        let before = {
            run(ctx, time, dt, Vec::new(), &offset);
            offset.get()
        };
        let mut events = vec![
            egui::Event::PointerMoved(egui::pos2(100.0, 100.0)),
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, lines), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: egui::Modifiers::NONE },
        ];
        loop {
            let again = run(ctx, time, dt, std::mem::take(&mut events), &offset);
            frames += 1;
            if !again || frames > 300 {
                break;
            }
        }
        (offset.get() - before, frames)
    }

    /// Une image ; vrai si egui en redemande une tout de suite.
    fn run(ctx: &egui::Context, time: &mut f64, dt: f64, events: Vec<egui::Event>, offset: &std::cell::Cell<f32>) -> bool {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), time: Some(*time), events, ..Default::default() };
        *time += dt;
        let mut out = ctx.run_ui(input, |ui| {
            let o = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.set_min_height(20_000.0);
            });
            offset.set(o.state.clamped_offset().y);
        });
        out.textures_delta.clear();
        out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.repaint_delay.is_zero())
    }

    fn middle(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed, modifiers: Default::default() }
    }

    /// Contexte avec une liste des messages posée sur (0,0)-(400,300).
    fn with_feed() -> egui::Context {
        let ctx = egui::Context::default();
        note_feed(&ctx, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), egui::LayerId::background());
        ctx
    }

    #[test]
    fn speed_has_a_dead_zone_a_curve_and_a_ceiling() {
        assert_eq!(speed(0.0), 0.0);
        assert_eq!(speed(DEAD_ZONE), 0.0);
        assert_eq!(speed(-DEAD_ZONE), 0.0);
        let (a, b, c) = (speed(60.0), speed(120.0), speed(240.0));
        assert!(0.0 < a && a < b && b < c, "{a} {b} {c}");
        // Plus que proportionnel à la distance, puis plafonné ; symétrique.
        assert!(b > 2.0 * a && c > 2.0 * b, "{a} {b} {c}");
        assert_eq!(speed(100_000.0), MAX_SPEED);
        // Courbe documentée : la zone morte ne fait que bloquer (rien n'est retiré de la distance).
        assert!((speed(100.0) - 0.11 * 100f32.powf(2.2)).abs() < 1.0 && (speed(100.0) - 2763.0).abs() < 5.0, "{}", speed(100.0));
        assert!((speed(DEAD_ZONE + 1.0) - 0.11 * 16f32.powf(2.2)).abs() < 0.1);
        assert_eq!(MAX_SPEED, 48_000.0);
        assert_eq!(speed(-40.0), -speed(40.0));
        // Pointeur sous le repère : la liste descend (décalage de molette négatif).
        let a = Auto { origin: egui::pos2(100.0, 100.0), cursor: egui::pos2(100.0, 200.0), latched: true, held: false };
        assert!(wheel_delta(&a, 0.016) < 0.0);
        assert!(wheel_delta(&Auto { cursor: egui::pos2(100.0, 20.0), ..a }, 0.016) > 0.0);
        assert_eq!(wheel_delta(&Auto { cursor: egui::pos2(100.0, 105.0), ..a }, 0.016), 0.0);
    }

    #[test]
    fn middle_press_on_the_feed_scrolls_and_elsewhere_does_nothing() {
        let ctx = with_feed();
        // Sur la liste : appui retiré (egui ne commence pas de sélection), session ouverte.
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), true)];
        filter_events(&ctx, &mut ev, false);
        assert!(ev.is_empty());
        assert_eq!(auto(&ctx).map(|a| (a.origin, a.latched, a.held)), Some((egui::pos2(100.0, 100.0), false, true)));
        // Relâché sans bouger : la session continue sans le bouton.
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), false)];
        filter_events(&ctx, &mut ev, false);
        assert!(ev.is_empty());
        assert_eq!(auto(&ctx).map(|a| (a.latched, a.held)), Some((true, false)));
        // Le pointeur suit.
        let mut ev = vec![egui::Event::PointerMoved(egui::pos2(100.0, 220.0))];
        filter_events(&ctx, &mut ev, false);
        assert_eq!(ev.len(), 1);
        assert_eq!(auto(&ctx).map(|a| a.cursor), Some(egui::pos2(100.0, 220.0)));
        // Échap l'arrête, et la touche est consommée.
        let mut ev = vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
        filter_events(&ctx, &mut ev, false);
        assert!(ev.is_empty() && auto(&ctx).is_none());
        // Hors de la liste (onglet, salon) : l'appui passe tel quel, pas de session.
        let mut ev = vec![middle(egui::pos2(700.0, 100.0), true)];
        filter_events(&ctx, &mut ev, false);
        assert_eq!(ev.len(), 1);
        assert!(auto(&ctx).is_none());
        // Bouton du milieu pris par l'appui-pour-parler : jamais touché.
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), true)];
        filter_events(&ctx, &mut ev, true);
        assert_eq!(ev.len(), 1);
        assert!(auto(&ctx).is_none());
    }

    /// Une couche posée par-dessus le fil (sélecteur, carte, palette) ou un passage cliquable : l'appui
    /// du milieu passe inchangé, sans session.
    #[test]
    fn middle_press_over_a_layer_or_a_link_starts_nothing() {
        let ctx = with_feed();
        let ui_frame = |ctx: &egui::Context| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                egui::Area::new(egui::Id::unique("par-dessus")).order(egui::Order::Foreground).fixed_pos(egui::pos2(50.0, 50.0)).show(ui.ctx(), |ui| {
                    ui.allocate_space(egui::vec2(150.0, 150.0));
                });
                note_feed(ui.ctx(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), egui::LayerId::background());
                note_zones(ui.ctx(), [egui::Rect::from_min_size(egui::pos2(250.0, 250.0), egui::vec2(60.0, 20.0))].into_iter());
            });
            out.textures_delta.clear();
        };
        ui_frame(&ctx);
        ui_frame(&ctx);
        // Sur la couche au premier plan : l'appui passe, rien ne démarre.
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), true)];
        filter_events(&ctx, &mut ev, false);
        assert_eq!(ev.len(), 1);
        assert!(auto(&ctx).is_none());
        // Sur un passage cliquable du fil : idem.
        let mut ev = vec![middle(egui::pos2(260.0, 260.0), true)];
        filter_events(&ctx, &mut ev, false);
        assert_eq!(ev.len(), 1);
        assert!(auto(&ctx).is_none());
        // Sur une zone libre du fil : la session démarre.
        let mut ev = vec![middle(egui::pos2(350.0, 100.0), true)];
        filter_events(&ctx, &mut ev, false);
        assert!(ev.is_empty());
        assert!(auto(&ctx).is_some());
    }

    #[test]
    fn a_dragged_press_stops_on_release_and_other_inputs_stop_a_session() {
        let ctx = with_feed();
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), true), egui::Event::PointerMoved(egui::pos2(100.0, 250.0)), middle(egui::pos2(100.0, 250.0), false)];
        filter_events(&ctx, &mut ev, false);
        assert!(auto(&ctx).is_none(), "appui glissé : relâcher arrête");
        for stop in [
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, 1.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() },
            egui::Event::PointerButton { pos: egui::pos2(5.0, 5.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
            egui::Event::WindowFocused(false),
            middle(egui::pos2(100.0, 100.0), true),
        ] {
            let mut ev = vec![middle(egui::pos2(100.0, 100.0), true), middle(egui::pos2(100.0, 100.0), false)];
            filter_events(&ctx, &mut ev, false);
            assert!(auto(&ctx).is_some_and(|a| a.latched));
            let mut ev = vec![stop];
            filter_events(&ctx, &mut ev, false);
            assert!(auto(&ctx).is_none());
        }
        // La liste n'est plus dessinée : la session tombe.
        let ctx = with_feed();
        let mut ev = vec![middle(egui::pos2(100.0, 100.0), true), middle(egui::pos2(100.0, 100.0), false)];
        filter_events(&ctx, &mut ev, false);
        for _ in 0..4 {
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        }
        filter_events(&ctx, &mut Vec::new(), false);
        assert!(auto(&ctx).is_none());
    }

    #[test]
    fn one_notch_travels_its_full_distance_in_a_plain_scroll_area() {
        for dt in [1.0 / 30.0, 1.0 / 60.0, 1.0 / 144.0] {
            let ctx = egui::Context::default();
            apply(&ctx, Some(3), 100);
            let mut time = 0.0;
            // Vers le bas d'abord (la zone part du haut), puis retour.
            for lines in [-1.0f32, -3.0, 2.0] {
                let (moved, frames) = notch(&ctx, &mut time, dt, lines);
                assert!((moved + lines * NOTCH_POINTS).abs() < 0.01, "{lines} cran(s) à {dt:.4} s par image : {moved} points");
                // Lissage d'egui : 90 % en 100 ms, fini en moins d'une demi-seconde,
                // puis plus aucune image demandée.
                assert!((frames as f64) * dt < 0.5, "{frames} images à {dt:.4} s");
            }
            // Vitesse doublée : distance doublée.
            apply(&ctx, Some(3), 200);
            let (moved, _) = notch(&ctx, &mut time, dt, -1.0);
            assert!((moved - 2.0 * NOTCH_POINTS).abs() < 0.01, "{moved}");
        }
    }
}
