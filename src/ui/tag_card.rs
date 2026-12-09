//! Carte du tag de serveur, ouverte au clic sur un tag à côté d'un nom : l'icône du serveur, son nom,
//! son tag, le nombre de membres et de personnes en ligne ; « Aller au serveur » si j'en suis membre.
//!
//! Le profil vient de `state::guild_profile` : une demande par clic, mise en cache cinq minutes, aucune
//! au survol ni à la mise en forme d'un message. Pas de bouton « Rejoindre » : le client l'offre selon
//! des conditions que Ferrocord ne connaît pas. La carte flotte sous le tag ; Échap et un clic ailleurs
//! la ferment (comme celle d'un emoji), une seule est ouverte à la fois.

use super::App;
use crate::i18n::table::nd::p as np;
use crate::i18n::table::tagcard::t;
use crate::images::{self, Image};
use crate::state::cosmetics::GuildTag;
use crate::state::guild_profile::Entry;
use crate::state::model::ImageRef;
use crate::state::Problem;
use eframe::egui::{self, Id, RichText};

/// Côté de l'icône du serveur.
const ART: f32 = 48.0;

fn card_id() -> Id {
    Id::unique("ferrocord.carte-tag")
}

/// Carte ouverte : le tag cliqué, l'endroit où elle s'ancre, et « tout juste ouverte » (le clic qui
/// l'ouvre ne la referme pas ; la demande du profil part à cette première image).
type Open = (GuildTag, egui::Rect, bool);

/// Un tag a été cliqué : sa carte s'ouvre sous `anchor` à l'image suivante.
pub(super) fn open(ctx: &egui::Context, tag: GuildTag, anchor: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp::<Open>(card_id(), (tag, anchor, true)));
    ctx.request_repaint();
}

impl App {
    /// Aperçu hors ligne : la carte du tag `text` du serveur `guild`, comme après un clic sur un tag.
    pub fn preview_tag_card(&self, guild: u64, text: &str) {
        if let Some(tag) = GuildTag::new(guild, text, None) {
            let at = self.ctx.content_rect().center();
            open(&self.ctx, tag, egui::Rect::from_min_size(at, egui::vec2(40.0, 18.0)));
        }
    }
}

/// Vrai si une carte de tag est ouverte (essais).
#[cfg(test)]
pub(super) fn is_open(ctx: &egui::Context) -> Option<GuildTag> {
    ctx.data(|d| d.get_temp::<Open>(card_id())).map(|(tag, _, _)| tag)
}

/// Ce que dit la carte quand le profil n'a pas pu être lu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Offline,
    TryLater,
    Unavailable,
}

/// Raison d'un échec, en trois cas lisibles : hors ligne, limite de débit, informations indisponibles.
pub(super) fn failure(p: &Problem) -> Failure {
    match p {
        Problem::Network(_) => Failure::Offline,
        Problem::TooManyRequests | Problem::Blocked { .. } => Failure::TryLater,
        _ => Failure::Unavailable,
    }
}

impl App {
    /// À chaque image : la carte du tag ouverte, s'il y en a une (une lecture de `data` au repos).
    pub(super) fn tag_card_ui(&mut self, ctx: &egui::Context) {
        let Some((tag, anchor, fresh)) = ctx.data(|d| d.get_temp::<Open>(card_id())) else { return };
        let close = |ctx: &egui::Context| ctx.data_mut(|d| d.remove::<Open>(card_id()));
        if super::emoji_card::should_close(ctx.input(|i| i.key_pressed(egui::Key::Escape)), false, fresh) {
            return close(ctx);
        }
        if fresh {
            // Une demande par geste : le cache valide, une demande en vol ou un échec affiché n'en envoient pas.
            self.store.guild_profile_open(tag.guild_id);
            self.flush_commands();
            ctx.data_mut(|d| d.insert_temp::<Open>(card_id(), (tag, anchor, false)));
        }
        let (t_, lang) = (self.theme.clone(), self.lang);
        let entry = self.store.guild_profiles.get(tag.guild_id).cloned();
        let member = self.store.guilds.iter().any(|g| g.id == tag.guild_id);
        let mut act = Act::None;
        let pos = egui::pos2(anchor.left(), anchor.bottom() + t_.spacing.item_y);
        let area = egui::Area::new(card_id()).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(ctx, |ui| {
            t_.menu_frame().show(ui, |ui| {
                ui.set_max_width(280.0);
                let profile = match &entry {
                    Some(Entry::Ready(p)) => Some(p),
                    _ => None,
                };
                ui.horizontal(|ui| {
                    let (slot, _) = ui.allocate_exact_size(egui::Vec2::splat(ART), egui::Sense::hover());
                    if ui.is_rect_visible(slot) {
                        ui.painter().rect_filled(slot, t_.r_row(), t_.colors.bg0);
                        let icon = profile.and_then(|p| p.icon).map(|hash| self.images.get(ImageRef::GuildIcon { guild_id: tag.guild_id, hash }, ART));
                        match icon {
                            Some(Image::Ready(tex)) => {
                                ui.painter().add(images::textured(slot, t_.r_row(), tex));
                            }
                            _ => {
                                let initial: String = profile.and_then(|p| p.name.chars().find(|c| c.is_alphanumeric())).map(|c| c.to_uppercase().collect()).unwrap_or_default();
                                ui.painter().text(slot.center(), egui::Align2::CENTER_CENTER, initial, crate::ui::fonts::demi_font(t_.typography.title), t_.colors.muted);
                            }
                        }
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        // Le nom connu par le tag tient lieu de nom pendant le chargement.
                        let name = profile.map_or_else(|| tag.text().to_string(), |p| p.name.clone());
                        ui.add(egui::Label::new(RichText::new(name).family(crate::ui::fonts::demi()).color(t_.colors.text_strong)).truncate());
                        let shown = profile.and_then(|p| p.tag).unwrap_or(tag);
                        let chip = super::cosmetics::TagChip::new(ui, &t_, &shown, t_.colors.text);
                        let (rect, resp) = ui.allocate_exact_size(chip.size, egui::Sense::hover());
                        chip.paint(ui, &self.images, &t_, rect, t_.colors.bg3);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, t::SERVER_TAG.get(lang)));
                    });
                });
                ui.add_space(t_.spacing.item_y);
                match &entry {
                    Some(Entry::Ready(p)) => {
                        ui.label(RichText::new(np::server_members(lang, p.members)).color(t_.colors.text));
                        ui.label(RichText::new(np::online(lang, p.online)).small().color(t_.colors.muted));
                        if member && ui.add(super::form::btn(&t_, t::GO_TO_SERVER.get(lang))).clicked() {
                            act = Act::Go;
                        }
                    }
                    Some(Entry::Failed(p)) => {
                        let text = match failure(p) {
                            Failure::Offline => t::OFFLINE,
                            Failure::TryLater => t::TRY_LATER,
                            Failure::Unavailable => t::UNAVAILABLE,
                        };
                        ui.label(RichText::new(text.get(lang)).small().color(t_.colors.muted));
                        if ui.add(super::form::btn(&t_, t::RETRY.get(lang))).clicked() {
                            act = Act::Retry;
                        }
                        if member && ui.add(super::form::btn(&t_, t::GO_TO_SERVER.get(lang))).clicked() {
                            act = Act::Go;
                        }
                    }
                    // En chargement (ou pas encore demandée) : un texte discret, rien qui s'anime.
                    _ => {
                        ui.label(RichText::new(t::LOADING.get(lang)).small().color(t_.colors.muted));
                    }
                }
            });
        });
        match act {
            Act::Retry => self.store.guild_profile_retry(tag.guild_id),
            Act::Go => {
                if self.store.select_guild(tag.guild_id) {
                    self.scroll_to_bottom = true;
                }
                return close(ctx);
            }
            Act::None => {}
        }
        self.flush_commands();
        let outside = ctx.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
        if super::emoji_card::should_close(false, outside, fresh) {
            close(ctx);
        }
    }
}

enum Act {
    None,
    Retry,
    Go,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_worded_in_three_ways() {
        assert_eq!(failure(&Problem::Network(String::new())), Failure::Offline);
        assert_eq!(failure(&Problem::TooManyRequests), Failure::TryLater);
        assert_eq!(failure(&Problem::Forbidden), Failure::Unavailable);
        assert_eq!(failure(&Problem::Http(404)), Failure::Unavailable);
        assert_eq!(failure(&Problem::Api(String::new())), Failure::Unavailable);
    }

    /// Un tag de la ligne d'auteur s'ouvre au clic ; celui de l'extrait d'une réponse reste inerte.
    #[test]
    fn only_clickable_tags_open_the_card() {
        let tag = GuildTag::new(7, "AB", None).unwrap_or_else(|| panic!("tag"));
        let t = crate::theme::Tokens::default();
        for clickable in [false, true] {
            let ctx = egui::Context::default();
            let images = crate::images::Images::disabled(ctx.clone());
            let rect = std::cell::Cell::new(egui::Rect::NOTHING);
            let frame = |events: Vec<egui::Event>| {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let before = ui.cursor().min;
                    super::super::cosmetics::tag_ui(ui, &images, &t, &tag, clickable);
                    rect.set(egui::Rect::from_min_max(before, ui.min_rect().max));
                });
                out.textures_delta.clear();
            };
            frame(Vec::new());
            frame(Vec::new());
            let at = rect.get().center();
            frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
            ]);
            assert_eq!(is_open(&ctx).is_some(), clickable, "clickable = {clickable}");
        }
    }

    /// Ouvrir la carte demande le profil une fois ; la rouvrir pendant la demande, ou dans les cinq
    /// minutes après la réponse, n'en envoie aucune autre.
    #[test]
    fn opening_the_card_asks_once() {
        use super::super::App;
        let mut app = crate::ui::quick_profile::tests::app();
        let ctx = app.ctx.clone();
        let tag = GuildTag::new(7, "AB", None).unwrap_or_else(|| panic!("tag"));
        let a = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(20.0, 20.0));
        let frame = |app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.tag_card_ui(ui.ctx()));
            out.textures_delta.clear();
        };
        open(&ctx, tag, a);
        frame(&mut app);
        assert_eq!(app.store.guild_profiles.get(7), Some(&Entry::Loading));
        // Un second clic pendant la demande : aucune seconde demande, l'entrée reste en vol.
        open(&ctx, tag, a);
        frame(&mut app);
        assert_eq!(app.store.guild_profiles.get(7), Some(&Entry::Loading));
        // Réponse reçue : la réouverture lit le cache et ne redemande rien (l'entrée reste prête).
        let profile = crate::state::guild_profile::GuildProfile { name: "Atelier".into(), icon: None, tag: None, members: 3, online: 1 };
        app.store.apply(crate::state::Event::GuildProfile(crate::state::guild_profile::GuildProfileEvent::Got { guild: 7, result: Ok(profile.clone()) }));
        open(&ctx, tag, a);
        frame(&mut app);
        assert_eq!(app.store.guild_profiles.get(7), Some(&Entry::Ready(profile)));
    }

    #[test]
    fn opening_keeps_a_single_card() {
        let ctx = egui::Context::default();
        let a = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(20.0, 20.0));
        assert_eq!(is_open(&ctx), None);
        open(&ctx, GuildTag::new(1, "AB", None).unwrap_or_else(|| panic!("tag")), a);
        open(&ctx, GuildTag::new(2, "CD", None).unwrap_or_else(|| panic!("tag")), a);
        assert_eq!(is_open(&ctx).map(|t| t.guild_id), Some(2));
    }
}
