//! Carte d'un emoji du fil, ouverte au clic : l'image en 48, son nom court (`:nom:`) et sa source (le
//! serveur propriétaire quand il est connu du catalogue déjà chargé, « Emoji par défaut » pour un emoji
//! standard, « Serveur inconnu » sinon). Aucune requête : tout vient de l'état local.
//!
//! La carte flotte sous l'emoji ; Échap et un clic ailleurs la ferment. L'idée du nom court et de la
//! recherche de la source dans les serveurs rejoints vient de Serein (crates/ui/src/emoji_details.rs,
//! © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT) ; le dessin suit les cartes de Ferrocord.

use super::emoji::Img;
use super::App;
use crate::i18n::table::emoji::t;
use crate::state::emoji::Unicode;
use crate::state::model::Guild;
use eframe::egui::{self, Id, RichText};

/// Côté de l'image de la carte.
const ART: f32 = 48.0;

fn card_id() -> Id {
    Id::unique("ferrocord.carte-emoji")
}

/// Emoji cliqué : son image et son nom tel qu'écrit dans le message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Info {
    /// Identifiant d'un emoji personnalisé ; `None` pour un emoji standard.
    pub id: Option<u64>,
    pub unicode: Option<Unicode>,
    pub animated: bool,
    /// Nom court sans les deux-points.
    pub name: String,
}

impl Info {
    fn img(&self) -> Option<Img> {
        match (self.id, self.unicode) {
            (Some(id), _) => Some(Img::custom(id, self.animated)),
            (None, Some(u)) => Some(Img::Unicode(u)),
            _ => None,
        }
    }
}

/// D'où vient l'emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// Serveur rejoint dont le catalogue le contient (son nom, le nom actuel de l'emoji).
    Guild { server: String, emoji: String },
    /// Emoji standard.
    Default,
    /// Emoji personnalisé d'un serveur que je n'ai pas rejoint (ou dont le catalogue n'est pas chargé).
    Unknown,
}

/// Source de `info` dans les serveurs rejoints `guilds`.
pub(super) fn source(info: &Info, guilds: &[Guild]) -> Source {
    let Some(id) = info.id else { return Source::Default };
    guilds.iter().find_map(|g| g.emojis.iter().find(|e| e.id == id).map(|e| Source::Guild { server: g.name.clone(), emoji: e.name.clone() })).unwrap_or(Source::Unknown)
}

/// Nom court affiché : celui du catalogue quand le serveur est rejoint (il a pu être renommé), sinon celui du message.
pub(super) fn shown_name(info: &Info, source: &Source) -> String {
    match source {
        Source::Guild { emoji, .. } => format!(":{emoji}:"),
        _ => format!(":{}:", info.name),
    }
}

/// La carte se ferme à Échap, ou à un clic ailleurs sauf à l'image même où elle s'ouvre (`fresh` : le
/// clic qui l'ouvre ne la referme pas).
pub(super) fn should_close(escape: bool, click_outside: bool, fresh: bool) -> bool {
    escape || (click_outside && !fresh)
}

/// Un emoji a été cliqué : sa carte s'ouvre sous `anchor` à l'image suivante.
pub(super) fn open(ctx: &egui::Context, info: Info, anchor: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp(card_id(), (info, anchor, true)));
    ctx.request_repaint();
}

/// Vrai si une carte d'emoji est ouverte (essais).
#[cfg(test)]
pub(super) fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<(Info, egui::Rect, bool)>(card_id())).is_some()
}

impl App {
    /// À chaque image : la carte de l'emoji ouverte, s'il y en a une.
    pub(super) fn emoji_card_ui(&mut self, ctx: &egui::Context) {
        let Some((info, anchor, fresh)) = ctx.data(|d| d.get_temp::<(Info, egui::Rect, bool)>(card_id())) else { return };
        let close = |ctx: &egui::Context| ctx.data_mut(|d| d.remove::<(Info, egui::Rect, bool)>(card_id()));
        if should_close(ctx.input(|i| i.key_pressed(egui::Key::Escape)), false, fresh) {
            return close(ctx);
        }
        let (t_, lang) = (self.theme.clone(), self.lang);
        let src = source(&info, &self.store.guilds);
        let name = shown_name(&info, &src);
        let pos = egui::pos2(anchor.left(), anchor.bottom() + t_.spacing.item_y);
        let area = egui::Area::new(card_id()).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(ctx, |ui| {
            t_.menu_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ART), egui::Sense::hover());
                    if let Some(img) = info.img() {
                        super::emoji::paint(ui, rect, img);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).strong().color(t_.colors.text_strong));
                        match &src {
                            Source::Default => {
                                ui.label(RichText::new(t::CARD_DEFAULT.get(lang)).small().color(t_.colors.muted));
                            }
                            Source::Guild { server, .. } => {
                                ui.label(RichText::new(t::CARD_FROM.get(lang)).small().color(t_.colors.muted));
                                ui.label(RichText::new(server).color(t_.colors.text));
                            }
                            Source::Unknown => {
                                ui.label(RichText::new(t::CARD_UNKNOWN.get(lang)).small().color(t_.colors.muted));
                            }
                        }
                    });
                });
            });
        });
        let outside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
        if should_close(false, outside, fresh) {
            return close(ctx);
        }
        if fresh {
            ctx.data_mut(|d| d.insert_temp(card_id(), (info, anchor, false)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::Emoji;

    fn guild(id: u64, name: &str, emojis: Vec<(u64, &str)>) -> Guild {
        let mut g = Guild::new(id, name.into(), Vec::new());
        g.emojis = emojis.into_iter().map(|(id, n)| Emoji { id, name: n.into(), animated: false, available: true, roles: Vec::new() }).collect();
        g
    }

    fn info(id: Option<u64>, name: &str) -> Info {
        Info { id, unicode: None, animated: false, name: name.into() }
    }

    #[test]
    fn source_is_the_joined_server_default_or_unknown() {
        let guilds = vec![guild(1, "Atelier", vec![(10, "chat_ok")]), guild(2, "Café", vec![(20, "tasse")])];
        assert_eq!(source(&info(Some(20), "ancien"), &guilds), Source::Guild { server: "Café".into(), emoji: "tasse".into() });
        assert_eq!(source(&info(Some(99), "x"), &guilds), Source::Unknown);
        assert_eq!(source(&info(None, "fire"), &guilds), Source::Default);
        assert_eq!(source(&info(Some(10), "x"), &[]), Source::Unknown);
    }

    #[test]
    fn name_follows_the_catalog_when_known() {
        let s = Source::Guild { server: "Café".into(), emoji: "tasse".into() };
        assert_eq!(shown_name(&info(Some(20), "ancien"), &s), ":tasse:");
        assert_eq!(shown_name(&info(Some(99), "inconnu"), &Source::Unknown), ":inconnu:");
        assert_eq!(shown_name(&info(None, "fire"), &Source::Default), ":fire:");
    }

    #[test]
    fn escape_and_outside_clicks_close_the_card() {
        assert!(should_close(true, false, false));
        assert!(should_close(true, false, true), "Échap ferme toujours");
        assert!(should_close(false, true, false));
        assert!(!should_close(false, true, true), "le clic qui l'ouvre ne la ferme pas");
        assert!(!should_close(false, false, false));
        let ctx = egui::Context::default();
        let a = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(20.0, 20.0));
        open(&ctx, info(None, "fire"), a);
        assert_eq!(ctx.data(|d| d.get_temp::<(Info, egui::Rect, bool)>(card_id())).map(|(i, r, f)| (i.name, r, f)), Some(("fire".to_string(), a, true)));
    }
}
