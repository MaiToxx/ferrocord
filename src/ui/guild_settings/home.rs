//! Page « Guide du serveur » (lot L45) : activé ou non, message de bienvenue,
//! tâches des nouveaux membres (jusqu'à cinq, chacune menant à un salon) et
//! salons ressources (jusqu'à sept). Lecture pour tous ceux qui ouvrent les
//! paramètres, modification avec « Gérer le serveur » seulement. Rien ne part
//! avant « Enregistrer » ; ce que Discord a gardé est relu.

use super::welcome::text_channels;
use crate::i18n::table::nd::t as nt;
use crate::state::home::{Entry, DESCRIPTION_MAX, MESSAGE_MAX, RESOURCES_MAX, TASKS_MAX, TITLE_MAX};
use crate::state::quests::Refused;
use crate::state::usersettings::Remote;
use crate::theme::Tokens;
use crate::ui::App;
use eframe::egui::{self, RichText};

/// Ouverture de la page : le guide est relu, le brouillon oublié.
pub(in crate::ui) fn open(app: &mut App, guild: u64) {
    app.guild_settings.home = None;
    app.store.home_open(guild);
}

/// Choix d'un salon dans une liste déroulante.
fn channel_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, channels: &[(u64, String)], value: &mut u64) {
    let current = channels.iter().find(|x| x.0 == *value).map(|x| format!("#{}", x.1)).unwrap_or_default();
    crate::ui::widgets::combo(ui, id, current).show_ui(ui, |ui| {
        for (cid, name) in channels {
            crate::ui::widgets::option_value(ui, value, *cid, format!("#{name}"));
        }
    });
}

/// Une carte de tâche ou de ressource ; rend `true` quand on demande à la retirer.
fn entry_card(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, i: usize, task: bool, channels: &[(u64, String)], e: &mut Entry) -> bool {
    let mut remove = false;
    egui::Frame::new().fill(t.colors.bg1).corner_radius(t.r_row()).inner_margin(t.card_margin()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new(("guide-entree", task, i)).num_columns(2).show(ui, |ui| {
            ui.label(nt::HOME_CHANNEL.get(lang));
            channel_combo(ui, ("guide-salon", task, i), channels, &mut e.channel_id);
            ui.end_row();
            if task {
                ui.label(nt::HOME_ACTION.get(lang));
                let current = if e.chat { nt::HOME_ACTION_CHAT } else { nt::HOME_ACTION_VIEW };
                crate::ui::widgets::combo(ui, ("guide-action", i), current.get(lang)).show_ui(ui, |ui| {
                    crate::ui::widgets::option_value(ui, &mut e.chat, false, nt::HOME_ACTION_VIEW.get(lang));
                    crate::ui::widgets::option_value(ui, &mut e.chat, true, nt::HOME_ACTION_CHAT.get(lang));
                });
                ui.end_row();
            }
            ui.label(nt::HOME_TITLE.get(lang));
            crate::ui::form::field(ui, t, &mut e.title, "", TITLE_MAX);
            ui.end_row();
            if task {
                ui.label(nt::HOME_DESCRIPTION.get(lang));
                crate::ui::form::field(ui, t, &mut e.description, "", DESCRIPTION_MAX);
                ui.end_row();
            }
        });
        if ui.add(crate::ui::form::btn(t, nt::HOME_REMOVE.get(lang))).clicked() {
            remove = true;
        }
    });
    remove
}

/// Premier salon pas encore pris par la liste, à défaut le premier salon.
fn free_channel(channels: &[(u64, String)], used: &[Entry]) -> u64 {
    channels.iter().find(|c| used.iter().all(|e| e.channel_id != c.0)).or(channels.first()).map_or(0, |c| c.0)
}

pub(in crate::ui) fn show(app: &mut App, ui: &mut egui::Ui, t: &Tokens, guild: u64) {
    let lang = app.lang;
    let h24 = app.h24();
    if app.store.home_take_saved() {
        app.guild_settings.home = None;
        app.notify(nt::HOME_SAVED);
    }
    let none;
    match &app.store.home.guide {
        Remote::Idle | Remote::Loading => {
            ui.horizontal(|ui| {
                crate::ui::spinner::spinner(ui);
                ui.label(crate::i18n::table::events::t::LOADING.get(lang));
            });
            return;
        }
        Remote::Failed(p) => {
            ui.label(RichText::new(crate::ui::words::problem(lang, p, h24)).color(t.colors.danger));
            return;
        }
        Remote::Ready(g) => {
            none = g.is_none();
            if app.guild_settings.home.as_ref().is_none_or(|(id, _)| *id != guild) {
                app.guild_settings.home = Some((guild, g.clone().unwrap_or_default()));
            }
        }
    }
    let can = app.store.can_edit_home(guild);
    let saving = app.store.home.saving;
    let refused = app.store.home.refused.clone();
    let channels = text_channels(app, guild);
    let Some((_, d)) = app.guild_settings.home.as_mut() else { return };
    let mut save = false;
    ui.label(RichText::new(nt::HOME_INTRO.get(lang)).color(t.colors.muted));
    if none {
        ui.label(RichText::new(nt::HOME_EMPTY.get(lang)).color(t.colors.muted));
    }
    if !can {
        ui.label(RichText::new(nt::HOME_READ_ONLY.get(lang)).color(t.colors.muted));
    }
    ui.add_space(t.spacing.item_y);
    ui.add_enabled_ui(can, |ui| {
        crate::ui::settings::shell::switch_label(ui, &mut d.enabled, nt::HOME_ENABLED.get(lang));
        ui.add_space(t.spacing.item_y);
        ui.label(RichText::new(nt::HOME_MESSAGE.get(lang)).family(crate::ui::fonts::demi()).strong());
        ui.add(crate::ui::widgets::field_area(t, egui::TextEdit::multiline(&mut d.message).char_limit(MESSAGE_MAX).desired_rows(3).desired_width(f32::INFINITY)));
        ui.label(RichText::new(nt::HOME_MESSAGE_HINT.get(lang)).small().color(t.colors.muted));
        ui.add_space(t.spacing.category_gap);

        ui.label(RichText::new(nt::HOME_TASKS.get(lang)).family(crate::ui::fonts::demi()).strong());
        ui.label(RichText::new(nt::HOME_TASKS_HINT.get(lang)).small().color(t.colors.muted));
        let mut remove = None;
        for (i, e) in d.tasks.iter_mut().enumerate() {
            if entry_card(ui, t, lang, i, true, &channels, e) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            d.tasks.remove(i);
        }
        if d.tasks.len() < TASKS_MAX && ui.add(crate::ui::form::btn(t, nt::HOME_ADD_TASK.get(lang))).clicked() {
            let channel_id = free_channel(&channels, &d.tasks);
            d.tasks.push(Entry { channel_id, ..Entry::default() });
        }
        ui.add_space(t.spacing.category_gap);

        ui.label(RichText::new(nt::HOME_RESOURCES.get(lang)).family(crate::ui::fonts::demi()).strong());
        ui.label(RichText::new(nt::HOME_RESOURCES_HINT.get(lang)).small().color(t.colors.muted));
        let mut remove = None;
        for (i, e) in d.resources.iter_mut().enumerate() {
            if entry_card(ui, t, lang, i, false, &channels, e) {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            d.resources.remove(i);
        }
        if d.resources.len() < RESOURCES_MAX && ui.add(crate::ui::form::btn(t, nt::HOME_ADD_RESOURCE.get(lang))).clicked() {
            let channel_id = free_channel(&channels, &d.resources);
            d.resources.push(Entry { channel_id, ..Entry::default() });
        }
    });
    let valid = d.valid();
    if can && !valid {
        ui.add_space(t.spacing.item_y);
        ui.label(RichText::new(nt::HOME_INVALID.get(lang)).color(t.colors.danger));
    }
    match &refused {
        Some(Refused::Captcha) => {
            ui.label(RichText::new(nt::CAPTCHA.get(lang)).color(t.colors.danger));
        }
        Some(Refused::Other(p)) => {
            ui.label(RichText::new(format!("{} {}", nt::HOME_REFUSED.get(lang), crate::ui::words::problem(lang, p, h24))).color(t.colors.danger));
        }
        None => {}
    }
    if can {
        ui.add_space(t.spacing.category_gap);
        ui.horizontal(|ui| {
            save = ui.add_enabled(valid && !saving, crate::ui::form::primary(t, nt::HOME_SAVE.get(lang))).clicked();
            if saving {
                crate::ui::spinner::spinner(ui);
            }
        });
    }
    if save {
        let g = d.clone();
        app.store.home_save(&g);
    }
}

impl App {
    /// Aperçu : la page « Guide du serveur » du serveur.
    pub fn show_server_guide(&mut self, guild: u64) {
        self.show_guild_settings(guild, super::Page::Home);
    }
}
