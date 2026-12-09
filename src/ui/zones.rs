//! Clavier sans souris (lot « accessibilité », audit de la 0.1.53) : F6
//! passe d'une zone de la fenêtre à la suivante (Maj+F6 : la précédente), et
//! la touche Menu, comme Maj+F10, ouvre le menu de l'élément qui a le
//! clavier, comme le ferait un clic droit.
//!
//! Une zone est un panneau de l'écran principal. Elle se déclare au début de
//! son dessin ([`mark`]). Désignée par F6, elle reçoit elle-même le clavier :
//! son nom est lu, son contour dessiné, et Tab entre dedans (ses éléments
//! suivent dans l'ordre du dessin). Elle ne s'ajoute pas à l'ordre de Tab :
//! hors de F6, elle n'existe pas pour le clavier.
//!
//! Le menu : la touche est remplacée, avant qu'egui lise l'entrée, par un clic
//! droit au milieu de l'élément ([`menu_key`]). Tous les menus s'ouvrent déjà
//! ainsi, aucun n'a donc besoin d'un second chemin. La première ligne du menu
//! prend ensuite le clavier ([`enter_menu`]), et à la fermeture il revient à
//! l'élément de départ.

use crate::i18n::table::a11y::t as tx;
use crate::i18n::Lang;
use eframe::egui::{self, Id, Key, Modifiers, Rect, Sense};

/// Zones de l'écran principal, dans l'ordre où F6 les parcourt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Zone {
    Guilds,
    Channels,
    Chat,
    Members,
}

impl Zone {
    fn name(self, lang: Lang) -> &'static str {
        match self {
            Zone::Guilds => tx::ZONE_GUILDS,
            Zone::Channels => tx::ZONE_CHANNELS,
            Zone::Chat => tx::ZONE_CHAT,
            Zone::Members => tx::ZONE_MEMBERS,
        }
        .get(lang)
    }

    fn id(self) -> Id {
        Id::unique(("ferrocord.zone", self))
    }
}

/// Images pendant lesquelles un menu demandé au clavier peut encore s'ouvrir
/// (certains sont dessinés après leur liste) ; passé ce délai, l'élément
/// n'avait pas de menu.
const MENU_WAIT: u8 = 3;

/// Menu demandé au clavier depuis l'élément `from`.
#[derive(Clone, Copy)]
struct KeyMenu {
    from: Id,
    opened: bool,
    wait: u8,
}

#[derive(Clone, Default)]
struct State {
    /// Zones dessinées à l'image précédente, dans l'ordre de F6.
    seen: Vec<(Zone, Rect)>,
    /// Zones dessinées à cette image.
    drawing: Vec<(Zone, Rect)>,
    /// Zone que F6 vient de désigner : elle prend le clavier à son dessin.
    target: Option<Zone>,
    /// Élément dont la touche Menu vient de demander le menu (posé avant l'image).
    asked: Option<Id>,
    menu: Option<KeyMenu>,
    /// La première ligne de menu dessinée prend le clavier.
    enter: bool,
    /// Le clic droit de cette image vient du clavier.
    key_click: bool,
    /// Le pointeur fictif de ce clic est encore là.
    ghost: bool,
}

fn with<R>(ctx: &egui::Context, f: impl FnOnce(&mut State) -> R) -> R {
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<State>(Id::unique("ferrocord.zones"))))
}

/// Touche Menu ou Maj+F10 : remplacée par un clic droit au milieu de
/// l'élément qui a le clavier. À appeler dans `raw_input_hook`, avant
/// qu'egui lise l'entrée de l'image.
pub(super) fn menu_key(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let pointer = raw.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::PointerGone));
    let ghost = with(ctx, |s| {
        s.key_click = false;
        std::mem::take(&mut s.ghost)
    });
    // Le pointeur fictif du clic précédent s'en va (sans lui, l'élément
    // resterait survolé), sauf si la vraie souris vient de bouger.
    if ghost && !pointer {
        raw.events.push(egui::Event::PointerGone);
    }
    let wanted = |e: &egui::Event| match e {
        egui::Event::Key { key: Key::Menu, pressed: true, repeat: false, modifiers, .. } => modifiers.is_none(),
        egui::Event::Key { key: Key::F10, pressed: true, repeat: false, modifiers, .. } => modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command,
        _ => false,
    };
    let Some(at) = raw.events.iter().position(wanted) else { return };
    let Some(id) = ctx.memory(|m| m.focused()) else { return };
    let Some(resp) = ctx.read_response(id) else { return };
    // La partie visible de l'élément (une ligne à moitié défilée hors de sa liste).
    let rect = if resp.interact_rect.is_positive() { resp.interact_rect } else { resp.rect };
    let pos = rect.center();
    let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    raw.events.splice(at..=at, [egui::Event::PointerMoved(pos), click(true), click(false)]);
    with(ctx, |s| {
        s.asked = Some(id);
        s.key_click = true;
        s.ghost = true;
    });
}

/// Le clic de cette image est celui de la touche Menu : le clavier sert
/// toujours à naviguer (le contour de l'élément reste).
pub(super) fn keyboard_click(ctx: &egui::Context) -> bool {
    with(ctx, |s| s.key_click)
}

/// Début d'une image : F6 et Maj+F6, suivi du menu ouvert au clavier.
/// `active` : l'écran principal est affiché, sans page plein écran dessus.
pub(super) fn begin_frame(ui: &egui::Ui, active: bool) {
    let ctx = ui.ctx();
    let back = ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F6));
    let forward = !back && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6));
    let focused = ctx.memory(|m| m.focused());
    // Lue seulement quand F6 la demande : `read_response` refait l'interaction du champ qui a le clavier,
    // et lors d'un relâchement de la souris ailleurs (une proposition ou un jour du calendrier de la
    // recherche, dessinés plus bas) egui lui retirait le clavier avant que ces éléments soient dessinés :
    // le clic ne leur arrivait jamais.
    let at = if back || forward { focused.and_then(|id| ctx.read_response(id)).map(|r| r.rect.center()) } else { None };
    let any_menu = egui::Popup::is_any_open(ctx);
    let refocus = with(ctx, |s| {
        s.seen = std::mem::take(&mut s.drawing);
        s.seen.sort_by_key(|(z, _)| *z);
        s.target = None;
        if (back || forward) && active && !s.seen.is_empty() {
            // Zone où est le clavier : elle-même, ou celle qui contient l'élément.
            let here = focused.and_then(|id| s.seen.iter().position(|(z, _)| z.id() == id)).or_else(|| at.and_then(|p| s.seen.iter().position(|(_, r)| r.contains(p))));
            let n = s.seen.len();
            let next = match (here, back) {
                (Some(i), false) => (i + 1) % n,
                (Some(i), true) => (i + n - 1) % n,
                (None, false) => 0,
                (None, true) => n - 1,
            };
            s.target = Some(s.seen[next].0);
        }
        if let Some(from) = s.asked.take() {
            s.menu = Some(KeyMenu { from, opened: false, wait: MENU_WAIT });
            s.enter = true;
        }
        let m = s.menu.as_mut()?;
        if any_menu {
            m.opened = true;
            return None;
        }
        let from = m.from;
        let done = m.opened;
        if !done && m.wait > 0 {
            m.wait -= 1;
            return None;
        }
        s.menu = None;
        s.enter = false;
        // Menu refermé (Échap, choix fait) : le clavier revient d'où il était parti.
        done.then_some(from)
    });
    if let Some(id) = refocus {
        ctx.memory_mut(|m| m.request_focus(id));
        super::a11y::keyboard_in_use(ctx);
    }
    if back || forward {
        super::a11y::keyboard_in_use(ctx);
    }
}

/// Boîte du panneau qui contient `ui`, appelée au début de son contenu : la place offerte au contenu
/// élargie des marges et du contour du cadre du panneau, sur toute la hauteur offerte.
pub(super) fn panel_box(ui: &egui::Ui) -> Rect {
    let f = ui.stack().frame();
    let grow = |m: i8| f32::from(m) + f.stroke.width;
    let r = ui.max_rect();
    Rect::from_min_max(
        r.min - egui::vec2(grow(f.inner_margin.left), grow(f.inner_margin.top)),
        r.max + egui::vec2(grow(f.inner_margin.right), grow(f.inner_margin.bottom)),
    )
}

/// `boite` (le cadre d'un en-tête) avec le filet que le panneau peint juste dessous : égui le réserve
/// sous le cadre, à la place de la marge extérieure.
pub(super) fn with_rule(ui: &egui::Ui, boite: Rect) -> Rect {
    let rule = ui.style().visuals.widgets.noninteractive.bg_stroke.width;
    Rect::from_min_max(boite.min, egui::pos2(boite.max.x, boite.max.y + rule))
}

/// Début du dessin d'une zone : note sa place et, si F6 vient de la
/// désigner, lui donne le clavier.
pub(super) fn mark(ui: &mut egui::Ui, zone: Zone, lang: Lang) {
    let rect = ui.max_rect();
    let id = zone.id();
    // Le repère du banc : le panneau entier pour le rail, la colonne des salons et les membres (marges
    // du cadre comprises) ; la discussion garde son rectangle, qui est aussi celui du clavier (F6 y
    // range les boutons de l'en-tête) et que la page Amis partage.
    crate::sonde!(ui, match zone { Zone::Guilds => "zone.rail", Zone::Channels => "zone.salons", Zone::Chat => "zone.discussion", Zone::Members => "zone.membres" }, if zone == Zone::Chat { rect } else { panel_box(ui) });
    let wanted = with(ui.ctx(), |s| {
        s.drawing.push((zone, rect));
        s.target == Some(zone)
    });
    // Dessous d'une page plein écran ou d'une fenêtre modale : rien n'y prend
    // le clavier (le demander l'ôterait à la fenêtre, pour rien).
    let reachable = ui.is_enabled() && ui.memory(|m| m.allows_interaction(ui.layer_id()));
    if !reachable || !(wanted || ui.memory(|m| m.has_focus(id))) {
        return;
    }
    let resp = ui.interact(rect, id, Sense::focusable_noninteractive());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, zone.name(lang)));
    if wanted {
        resp.request_focus();
        with(ui.ctx(), |s| s.target = None);
    }
}

/// Ligne d'un menu : la première dessinée après une ouverture au clavier
/// prend le clavier (flèches et Tab parcourent ensuite le menu, Entrée choisit).
pub(super) fn enter_menu(ui: &egui::Ui, resp: &egui::Response) {
    if !ui.is_enabled() || !with(ui.ctx(), |s| s.enter) {
        return;
    }
    let stack = ui.stack();
    if stack.contained_in(egui::UiKind::Menu) || stack.contained_in(egui::UiKind::Popup) {
        with(ui.ctx(), |s| s.enter = false);
        resp.request_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, Frame, Margin, Panel, Stroke};

    fn frames(mut f: impl FnMut(&mut egui::Ui)) {
        let ctx = egui::Context::default();
        let raw = || egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))), ..Default::default() };
        for _ in 0..2 {
            ctx.run_ui(raw(), |ui| f(ui)).textures_delta.clear();
        }
    }

    #[test]
    fn the_probe_box_is_the_whole_panel() {
        let seen = std::cell::Cell::new(Rect::NOTHING);
        frames(|ui| {
            Panel::right("p").exact_size(210.0).show_separator_line(false).frame(Frame::new().inner_margin(Margin::same(8)).stroke(Stroke::new(1.0, Color32::WHITE))).show(ui, |ui| {
                seen.set(panel_box(ui));
            });
        });
        assert_eq!(seen.get().width(), 210.0, "box {:?}", seen.get());
    }

    #[test]
    fn the_header_box_includes_its_rule() {
        let base = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 48.0));
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rule = ui.style().visuals.widgets.noninteractive.bg_stroke.width;
            assert_eq!(with_rule(ui, base).bottom(), 48.0 + rule);
            assert_eq!(with_rule(ui, base).top(), 0.0);
        });
        out.textures_delta.clear();
    }

    /// Un clic ailleurs, pendant que le clavier est dans un champ, ne lui retire pas le clavier avant
    /// l'image où les éléments cliqués sont dessinés (propositions et calendrier de la recherche).
    #[test]
    fn a_click_elsewhere_keeps_the_field_focused_while_the_frame_starts() {
        let ctx = egui::Context::default();
        let id = Id::unique("champ-essai");
        let mut text = String::new();
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let button = |pressed| egui::Event::PointerButton { pos: egui::pos2(400.0, 400.0), button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        ctx.memory_mut(|m| m.request_focus(id));
        let mut kept = None;
        for events in [vec![], vec![], vec![egui::Event::PointerMoved(egui::pos2(400.0, 400.0))], vec![button(true)], vec![button(false)]] {
            let release = events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. }));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                begin_frame(ui, true);
                if release {
                    kept = Some(ui.memory(|m| m.has_focus(id)));
                }
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
            })
            .textures_delta
            .clear();
        }
        assert_eq!(kept, Some(true), "le champ garde le clavier jusqu'à ce que les éléments cliqués soient dessinés");
    }
}
