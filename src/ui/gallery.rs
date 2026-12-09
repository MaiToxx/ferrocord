//! Planche des fondations visuelles (lot V1) : toutes les icônes, puis les
//! composants partagés (boutons, champ, réglages, menu, fenêtre modale).
//! Montrée par l'aperçu hors ligne à la place de l'interface, pour les
//! captures ; l'application ne l'ouvre jamais.

use super::settings::shell;
use super::{fonts, menu, widgets, widgets::Kind, App};
use crate::i18n::t as tx;
use crate::theme::{icons, icons::Icon};
use eframe::egui::{self, vec2, Id, RichText, Sense, Vec2};

/// Page de la planche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Icons,
    Components,
    Modal,
    /// Jeu d'essai des glyphes (`fonts::SAMPLES`).
    Glyphs,
    /// Polices de nom (`fonts::NAMES`).
    NameFonts,
    /// Icônes de la zone de notification par état vocal, et pastille de la barre des tâches (lot L118).
    TrayIcons,
}

/// État de la planche : ce que ses réglages d'essai valent.
#[derive(Clone, Debug)]
pub(super) struct Gallery {
    page: Page,
    text: String,
    /// Champ qui garde le clavier, pour montrer son anneau.
    active: String,
    on: bool,
    off: bool,
    check: bool,
    value: f32,
    choice: usize,
}

impl Gallery {
    fn new(page: Page) -> Self {
        Self { page, text: String::new(), active: String::new(), on: true, off: false, check: true, value: 40.0, choice: 0 }
    }
}

/// Les cinq repères de l'icône de la zone de notification, avec et sans mentions,
/// à 16, 24 et 32 pixels ; puis la pastille de la barre des tâches (1, 9, « 9+ »)
/// sur fond clair et sombre.
fn tray_board(ui: &mut egui::Ui, t: &crate::theme::Tokens) {
    use crate::desk::icon::{self, Look, Marks};
    let c = &t.colors;
    let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()];
    let marks = Marks { online: rgb(c.online), danger: rgb(t.danger_fill()) };
    let texture = |ui: &egui::Ui, name: String, side: u32, px: &[u8]| ui.ctx().load_texture(name, egui::ColorImage::from_rgba_unmultiplied([side as usize; 2], px), egui::TextureOptions::NEAREST);
    let sizes = [16u32, 24, 32];
    for (backdrop, name) in [(egui::Color32::from_gray(30), "sombre"), (egui::Color32::from_gray(238), "clair")] {
        ui.add_space(t.spacing.item_x);
        ui.label(RichText::new(format!("Zone de notification, fond {name}")).family(fonts::demi()).color(c.text_strong));
        egui::Grid::new(("zone", name)).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
            for look in [Look::Idle, Look::InCall, Look::Speaking, Look::Muted, Look::Deafened] {
                ui.label(format!("{look:?}"));
                for mention in [false, true] {
                    for side in sizes {
                        let px = icon::rgba_look(side, rgb(c.accent), mention.then_some(rgb(c.danger)), look, marks);
                        let tex = texture(ui, format!("zone-{name}-{look:?}-{mention}-{side}"), side, &px);
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(side as f32 + 8.0), Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, backdrop);
                        ui.painter().image(tex.id(), egui::Rect::from_center_size(rect.center(), Vec2::splat(side as f32)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                    }
                }
                ui.end_row();
            }
        });
        // Pastille du bouton de la barre des tâches : une icône de 16 pixels posée sur le bouton.
        ui.add_space(t.spacing.item_x);
        ui.horizontal(|ui| {
            ui.label("Pastille");
            for count in [1u32, 9, 10] {
                let px = icon::overlay_pixels(count, rgb(t.danger_fill()));
                let tex = texture(ui, format!("pastille-{name}-{count}"), icon::OVERLAY_SIDE, &px);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(icon::OVERLAY_SIDE as f32 + 16.0), Sense::hover());
                ui.painter().rect_filled(rect, 3.0, backdrop);
                ui.painter().image(tex.id(), egui::Rect::from_center_size(rect.center(), Vec2::splat(icon::OVERLAY_SIDE as f32)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
        });
    }
}

impl App {
    /// Ouvre la planche `page` (`icones`, `composants`, `fenetre`, `glyphes`, `polices-nom`) à la place
    /// de l'interface. `false` : page inconnue.
    pub fn open_gallery(&mut self, page: &str) -> bool {
        let page = match page {
            "icones" => Page::Icons,
            "composants" => Page::Components,
            "fenetre" => Page::Modal,
            "glyphes" => Page::Glyphs,
            "polices-nom" => Page::NameFonts,
            "icones-zone" => Page::TrayIcons,
            _ => return false,
        };
        self.gallery = Some(Gallery::new(page));
        true
    }

    /// Dessine la planche ; `false` : aucune planche ouverte.
    pub(super) fn gallery_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut g) = self.gallery.take() else { return false };
        let t = &self.theme;
        let lang = self.lang;
        let frame = egui::Frame::new().fill(t.colors.bg2).inner_margin(t.spacing.card_pad);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let title = |ui: &mut egui::Ui, text: &str| {
                ui.add_space(t.spacing.item_x);
                ui.label(RichText::new(text).family(fonts::demi()).size(t.typography.title).color(t.colors.text_strong));
            };
            match g.page {
                Page::Glyphs => fonts::samples_ui(ui, t),
                Page::NameFonts => super::cosmetics::fonts_board(ui, t),
                Page::TrayIcons => tray_board(ui, t),
                Page::Icons => {
                    // Chaque icône à la taille des jetons puis en grand, son nom de code dessous.
                    let big = (1.5 * t.typography.icon).round();
                    let cell = vec2(3.0 * big, big + t.typography.small + 3.0 * t.spacing.item_x);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(t.spacing.item_y);
                        for icon in Icon::ALL {
                            let (rect, _) = ui.allocate_exact_size(cell, Sense::hover());
                            let p = ui.painter();
                            let small = egui::Rect::from_center_size(rect.center_top() + vec2(-big / 2.0 - t.spacing.item_y, t.spacing.item_x + big / 2.0), Vec2::splat(t.typography.icon));
                            let large = egui::Rect::from_center_size(rect.center_top() + vec2(big / 2.0, t.spacing.item_x + big / 2.0), Vec2::splat(big));
                            icons::paint(*icon, p, small, t.colors.muted);
                            icons::paint(*icon, p, large, t.colors.text_strong);
                            widgets::centered(p, egui::Rect::from_min_max(egui::pos2(rect.left(), large.bottom()), rect.max), &format!("{icon:?}"), egui::FontId::proportional(t.typography.small), t.colors.faint);
                        }
                    });
                }
                Page::Components | Page::Modal => {
                    ui.columns(2, |cols| {
                        let ui = &mut cols[0];
                        title(ui, tx::GALLERY_BUTTONS.get(lang));
                        for enabled in [true, false] {
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.horizontal(|ui| {
                                    widgets::button(ui, t, Kind::Primary, tx::SAVE.get(lang));
                                    widgets::button(ui, t, Kind::Secondary, tx::CANCEL.get(lang));
                                    widgets::button(ui, t, Kind::Danger, tx::DELETE.get(lang));
                                    widgets::button(ui, t, Kind::Success, tx::REPLY.get(lang));
                                    widgets::button(ui, t, Kind::Link, tx::HELP.get(lang));
                                });
                            });
                        }
                        let wide = ui.available_width().min(t.layout.card_width);
                        widgets::button_wide(ui, t, Kind::Primary, tx::SAVE.get(lang), wide);
                        title(ui, tx::GALLERY_FIELD.get(lang));
                        widgets::field_label(ui, t, tx::GALLERY_FIELD.get(lang));
                        ui.allocate_ui(vec2(wide, t.field_height()), |ui| widgets::field(ui, t, &mut g.text, tx::GALLERY_FIELD_HINT.get(lang)));
                        // Un champ qui a le clavier (anneau du thème) : le focus est demandé à chaque image.
                        let active = ui.allocate_ui(vec2(wide, t.field_height()), |ui| widgets::field(ui, t, &mut g.active, tx::GALLERY_FIELD_HINT.get(lang))).inner;
                        ui.memory_mut(|m| m.request_focus(active.id));
                        title(ui, tx::GALLERY_CONTROLS.get(lang));
                        ui.horizontal(|ui| {
                            shell::switch(ui, &mut g.on);
                            shell::switch(ui, &mut g.off);
                        });
                        // Cases et boutons radio : cochée ou non, choisi ou non, puis les mêmes désactivés.
                        for enabled in [true, false] {
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.horizontal(|ui| {
                                    crate::ui::choice::check_box(ui, t, &mut true, tx::GALLERY_OPTION.get(lang));
                                    crate::ui::choice::check_box(ui, t, &mut false, tx::GALLERY_MORE.get(lang));
                                    crate::ui::choice::radio(ui, t, true, tx::GALLERY_OPTION.get(lang));
                                    crate::ui::choice::radio(ui, t, false, tx::GALLERY_MORE.get(lang));
                                });
                            });
                        }
                        ui.horizontal(|ui| {
                            crate::ui::choice::check_box(ui, t, &mut g.check, tx::GALLERY_OPTION.get(lang));
                            crate::ui::choice::radio_value(ui, t, &mut g.choice, 0, tx::GALLERY_OPTION.get(lang));
                            crate::ui::choice::radio_value(ui, t, &mut g.choice, 1, tx::GALLERY_MORE.get(lang));
                        });
                        ui.add(egui::Slider::new(&mut g.value, 0.0..=100.0));
                        egui::ComboBox::from_id_salt("planche_liste").selected_text(tx::GALLERY_OPTION.get(lang)).show_ui(ui, |ui| {
                            ui.selectable_value(&mut g.choice, 0, tx::GALLERY_OPTION.get(lang));
                            ui.selectable_value(&mut g.choice, 1, tx::GALLERY_MORE.get(lang));
                        });
                        ui.horizontal(|ui| {
                            let r = ui.button(tx::HELP.get(lang));
                            widgets::tip(r, t, tx::CLOSE_TIP.get(lang));
                            let (rect, r) = ui.allocate_exact_size(Vec2::splat(widgets::button_height(t)), Sense::hover());
                            icons::paint(Icon::Inbox, ui.painter(), rect.shrink(t.spacing.item_y), t.colors.muted);
                            widgets::tip_at(r, t, tx::HELP.get(lang), widgets::Side::Right);
                        });

                        let ui = &mut cols[1];
                        title(ui, tx::GALLERY_MENU.get(lang));
                        ui.allocate_ui(vec2(menu::MIN_WIDTH + t.menu_margin().sum().x, 0.0), |ui| {
                            t.menu_frame().show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.set_width(menu::MIN_WIDTH);
                                menu::item(ui, t, tx::REPLY.get(lang), Some(Icon::Reply), false);
                                menu::item(ui, t, tx::COPY_LINK.get(lang), Some(Icon::Link), false);
                                menu::separator(ui, t);
                                menu::check(ui, t, tx::GALLERY_OPTION.get(lang), &mut g.check);
                                for (i, text) in [tx::GALLERY_OPTION, tx::GALLERY_MORE].into_iter().enumerate() {
                                    if menu::radio(ui, t, text.get(lang), g.choice == i).clicked() {
                                        g.choice = i;
                                    }
                                }
                                menu::item(ui, t, tx::GALLERY_MORE.get(lang), Some(Icon::ChevronRight), false);
                                menu::separator(ui, t);
                                menu::item(ui, t, tx::DELETE.get(lang), Some(Icon::Trash), true);
                            });
                        });
                    });
                }
            }
        });
        if g.page == Page::Modal {
            let out = widgets::modal(
                ui.ctx(),
                t,
                Id::unique("planche_fenetre"),
                t.layout.card_width,
                tx::GALLERY_MODAL.get(lang),
                tx::CLOSE_TIP.get(lang),
                |ui| {
                    ui.label(RichText::new(tx::GALLERY_MODAL_BODY.get(lang)).color(t.colors.muted));
                    widgets::field_label(ui, t, tx::GALLERY_FIELD.get(lang));
                    widgets::field(ui, t, &mut g.text, tx::GALLERY_FIELD_HINT.get(lang));
                },
                |ui| {
                    widgets::button(ui, t, Kind::Primary, tx::SAVE.get(lang));
                    widgets::button(ui, t, Kind::Link, tx::CANCEL.get(lang));
                },
            );
            if out.closed {
                g.page = Page::Components;
            }
        }
        self.gallery = Some(g);
        true
    }
}
