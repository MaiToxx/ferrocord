//! Messages épinglés du salon (lot T6), chargés à l'ouverture, page par page
//! (50 au plus par page, « Charger plus » pour la suite). Comme dans le client,
//! ils s'ouvrent dans une fenêtre flottante sous le bouton des épingles de
//! l'en-tête : elle se ferme par Échap, par un clic dehors ou par le bouton.

use super::msg_actions::{Action, Glyph};
use super::App;
use crate::i18n::t as tx;
use crate::theme::icons::Icon;
use crate::theme::Tokens;
use eframe::egui::{self, RichText};

/// Place où le bouton des épingles s'est dessiné à la dernière image : la fenêtre s'y accroche.
fn anchor_id() -> egui::Id {
    egui::Id::unique("ferrocord.epingles.bouton")
}

/// Hauteur du contenu défilant à la dernière image.
fn height_id() -> egui::Id {
    egui::Id::unique("ferrocord.epingles.hauteur")
}

/// Haut-gauche de la fenêtre : bord droit sur celui du bouton, 8 en dessous de lui.
pub(super) fn window_pos(anchor: egui::Rect) -> egui::Pos2 {
    egui::pos2(anchor.right() - Tokens::PINS_WIDTH, anchor.bottom() + Tokens::PINS_GAP)
}

impl App {
    /// Bouton de l'en-tête du salon qui ouvre ou ferme la fenêtre.
    pub(super) fn pins_button(&mut self, ui: &mut egui::Ui, cid: u64) {
        let t = self.theme.clone();
        let open = self.actions.pins_open;
        let resp = super::chat_head::head_icon(ui, &t, tx::PINS_TIP.get(self.lang), open, |p, r, c| super::msg_actions::paint_glyph(Glyph::Pin, p, r, c));
        ui.ctx().data_mut(|d| d.insert_temp(anchor_id(), resp.rect));
        if resp.clicked() {
            self.actions.pins_open = !self.actions.pins_open;
        }
        // Chargée à l'ouverture, et relue quand Discord signale un changement.
        if self.actions.pins_open && self.store.pins(cid).is_none_or(|l| !l.loaded && !l.loading) {
            self.store.load_pins(cid, false);
        }
    }

    /// Fenêtre flottante des épingles, si elle est ouverte.
    pub(super) fn pins_panel(&mut self, ui: &mut egui::Ui, cid: u64) {
        if !self.actions.pins_open {
            return;
        }
        let ctx = ui.ctx().clone();
        let t = self.theme.clone();
        let lang = self.lang;
        let rights = self.store.rights(cid);
        let mut close = false;
        let mut more = false;
        let mut retry = false;
        let anchor = ctx.data(|d| d.get_temp::<egui::Rect>(anchor_id()));
        let screen = ctx.content_rect();
        // Sans bouton connu (ouverture au clavier avant le premier dessin) : sous l'en-tête, à droite.
        let pos = window_pos(anchor.unwrap_or_else(|| egui::Rect::from_min_size(egui::pos2(screen.right() - 16.0, screen.top() + 16.0), egui::vec2(0.0, 32.0))));
        // Le plafond de 640 est un choix de Ferrocord (non relevé sur le client) : au-delà, la liste défile.
        let max_body = (screen.bottom() - pos.y - 16.0 - Tokens::PINS_HEAD).clamp(120.0, 640.0);
        let area = egui::Area::new(egui::Id::unique("ferrocord.epingles.fenetre")).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(&ctx, |ui| {
            t.pins_window_frame().show(ui, |ui| {
                ui.set_width(Tokens::PINS_WIDTH);
                ui.allocate_ui_with_layout(egui::vec2(Tokens::PINS_WIDTH, Tokens::PINS_HEAD), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new(tx::PINS_TITLE.get(lang)).family(crate::ui::fonts::demi()).strong().size(t.pins_title_size()).color(t.colors.text_strong));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        close = super::util::icon_button(ui, &t, Icon::Close, tx::CLOSE_TIP.get(lang)).clicked();
                    });
                });
                let Some(list) = self.store.pins(cid) else { return };
                // Hauteur du corps : celle du contenu à l'image précédente (au plus `max_body`), sans quoi le défileur
                // d'une fenêtre flottante reste à la hauteur de sa première image.
                let known = ui.ctx().data(|d| d.get_temp::<f32>(height_id())).unwrap_or(120.0);
                let scrolled = egui::ScrollArea::vertical().min_scrolled_height(known.min(max_body)).max_height(known.min(max_body)).auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 16 }).show(ui, |ui| {
                        ui.set_width(Tokens::PINS_WIDTH - 32.0);
                        if list.loaded && list.items.is_empty() && list.error.is_none() && !list.loading {
                            ui.label(RichText::new(tx::PINS_EMPTY.get(lang)).color(t.colors.muted));
                        }
                        for pin in &list.items {
                            let m = &pin.message;
                            egui::Frame::new().fill(t.pins_card_fill()).stroke(t.pins_card_stroke()).corner_radius(t.r_embed()).inner_margin(t.embed_margin()).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(&m.author).family(crate::ui::fonts::demi()).strong().color(t.author_color(m.author_id)));
                                if !m.content.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&m.content).color(t.colors.text)).wrap().selectable(true));
                                }
                                for a in &m.attachments {
                                    ui.hyperlink_to(&a.name, &a.url);
                                }
                                ui.horizontal(|ui| {
                                    // Hors de la mémoire : chargé autour du message (lot T12). Le message
                                    // est dans la discussion, sous la fenêtre : elle se referme.
                                    if crate::ui::widgets::compact(ui, tx::JUMP.get(lang)).clicked() {
                                        self.actions.push(Action::Jump(m.id));
                                        close = true;
                                    }
                                    if rights.pin && crate::ui::widgets::compact(ui, tx::UNPIN_MESSAGE.get(lang)).clicked() {
                                        self.actions.push(Action::Pin(m.id, false));
                                    }
                                });
                            });
                            ui.add_space(t.spacing.item_y);
                        }
                        if let Some(e) = &list.error {
                            ui.label(RichText::new(super::words::problem(lang, e, t.layout.clock == crate::theme::Clock::H24)).color(t.colors.danger));
                            retry = crate::ui::widgets::compact(ui, tx::RETRY.get(lang)).clicked();
                        }
                        if list.loading {
                            ui.vertical_centered(crate::ui::spinner::spinner);
                        } else if list.more && list.error.is_none() {
                            more = crate::ui::widgets::compact(ui, tx::LOAD_MORE.get(lang)).clicked();
                        }
                    });
                });
                // La hauteur suit le contenu de l'image précédente : une image de plus tant qu'elle diffère.
                if (known - scrolled.content_size.y).abs() > 0.5 {
                    ui.ctx().data_mut(|d| d.insert_temp(height_id(), scrolled.content_size.y));
                    // Image refaite sans être affichée : jamais de fenêtre tronquée (egui borne le nombre de passes).
                    ui.ctx().request_discard("hauteur des épingles");
                }
            });
        });
        // Échap, ou un appui hors de la fenêtre et de son bouton (qui, lui, bascule) : la fenêtre se ferme (lot C5).
        close |= super::a11y::escape(&ctx);
        close |= outside_press(&ctx, area.response.rect, anchor);
        if close {
            self.actions.pins_open = false;
        }
        if more || retry {
            let more = more || self.store.pins(cid).is_some_and(|l| !l.items.is_empty());
            self.store.load_pins(cid, more);
        }
    }
}

/// Un appui de la souris est-il tombé hors de la fenêtre `window` et de son bouton `button` ?
fn outside_press(ctx: &egui::Context, window: egui::Rect, button: Option<egui::Rect>) -> bool {
    ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !window.contains(p) && !button.is_some_and(|b| b.contains(p))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La fenêtre s'aligne sur le bord droit du bouton, 8 sous lui.
    #[test]
    fn window_hangs_under_the_button_by_the_right_edge() {
        let button = egui::Rect::from_min_size(egui::pos2(1000.0, 10.0), egui::vec2(32.0, 32.0));
        assert_eq!(window_pos(button), egui::pos2(1032.0 - 420.0, 42.0 + 8.0));
    }

    /// Un appui dehors ferme ; un appui dans la fenêtre ou sur le bouton non.
    #[test]
    fn press_outside_closes_but_not_on_the_window_or_the_button() {
        let window = egui::Rect::from_min_size(egui::pos2(600.0, 50.0), egui::vec2(420.0, 300.0));
        let button = egui::Rect::from_min_size(egui::pos2(990.0, 10.0), egui::vec2(32.0, 32.0));
        let press = |at: egui::Pos2| {
            let ctx = egui::Context::default();
            let mut closed = false;
            let ev = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE };
            let mut out = ctx.run_ui(egui::RawInput { events: vec![egui::Event::PointerMoved(at), ev], ..Default::default() }, |ui| {
                closed = outside_press(ui.ctx(), window, Some(button));
            });
            out.textures_delta.clear();
            closed
        };
        assert!(press(egui::pos2(100.0, 400.0)), "dehors");
        assert!(!press(egui::pos2(700.0, 100.0)), "dans la fenêtre");
        assert!(!press(egui::pos2(1000.0, 20.0)), "sur le bouton");
    }
}
