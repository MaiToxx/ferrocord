//! Pages du compte : Mon compte, Profil, Applications autorisées, Appareils,
//! Comptes liés, Facturation, et la page Ferrocord.

use crate::ui::{form, widgets};
use super::{in_discord, note, section, value_row, Confirm, App};
use crate::i18n::table::s::{f as sf, t as st};
use crate::i18n::{time, Lang};
use crate::state::usersettings::{Profile, ProfileEdit, Remote};
use crate::theme::Tokens;
use eframe::egui::{self, RichText};

/// Carte d'une connexion (préréglages calqués) : marge de 16, rayon de 8, 24 entre deux cartes,
/// icône ronde de 32 (valeurs relevées sur le client).
pub(super) const CARD_MARGIN: i8 = 16;
pub(super) const CARD_RADIUS: u8 = 8;
pub(super) const CARD_GAP: f32 = 24.0;
pub(super) const CARD_ICON: f32 = 32.0;
/// Épaisseur du filet d'une carte (valeur relevée sur le client).
const CARD_EDGE: f32 = 0.667;

/// Une connexion en carte : pastille ronde (l'initiale du service), nom en 16 demi-gras et, dessous,
/// le service et l'état en 12. Une carte seule, sans croix ni options. `after` : une carte la précède.
fn connection_card(ui: &mut egui::Ui, t: &Tokens, after: bool, kind: &str, name: &str, state: &str) {
    // L'écart d'egui suit déjà chaque widget : il est retiré de l'écart entre deux cartes.
    if after {
        ui.add_space(CARD_GAP - ui.spacing().item_spacing.y);
    }
    let stroke = egui::Stroke::new(CARD_EDGE, t.edge_subtle());
    egui::Frame::new().fill(t.tint_subtle()).stroke(stroke).corner_radius(CARD_RADIUS).inner_margin(CARD_MARGIN).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (disk, _) = ui.allocate_exact_size(egui::vec2(CARD_ICON, CARD_ICON), egui::Sense::hover());
            let initial = kind.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
            ui.painter().circle_filled(disk.center(), CARD_ICON / 2.0, t.tint_strong());
            ui.painter().text(disk.center(), egui::Align2::CENTER_CENTER, initial, crate::ui::fonts::demi_font(t.typography.body), t.colors.text_strong);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(egui::Label::new(RichText::new(name).family(crate::ui::fonts::demi()).size(t.typography.body).color(t.colors.text_strong)).truncate());
                let line = if state.is_empty() { kind.to_string() } else { format!("{kind} · {state}") };
                ui.add(egui::Label::new(RichText::new(line).size(12.0).color(t.colors.muted)).truncate());
            });
        });
    });
}

/// Brouillons des pages du compte (rien n'est envoyé avant « Enregistrer »).
#[derive(Default)]
pub(in crate::ui) struct Drafts {
    /// Profil en cours de modification, et celui dont il part.
    profile: Option<(Profile, ProfileDraft)>,
    nick_guild: Option<u64>,
    nick: String,
    show_email: bool,
    show_phone: bool,
    /// Aperçu : texte ajouté à la bio dès que le brouillon du profil existe (la barre s'affiche).
    preview_bio: Option<String>,
}

/// Brouillon du profil du compte, partagé par la page Profils et par
/// l'édition rapide (`ui/profile_edit.rs`).
#[derive(Clone, Default, PartialEq)]
pub(in crate::ui) struct ProfileDraft {
    pub(in crate::ui) global_name: String,
    pub(in crate::ui) pronouns: String,
    pub(in crate::ui) bio: String,
    pub(in crate::ui) accent: Option<[u8; 3]>,
    /// Couleurs du thème du profil (principale, secondaire).
    pub(in crate::ui) theme: Option<[[u8; 3]; 2]>,
}

/// 0xRRGGBB -> octets du sélecteur de couleur.
pub(in crate::ui) fn rgb_bytes(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

pub(in crate::ui) fn rgb_code([r, g, b]: [u8; 3]) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

impl ProfileDraft {
    /// `theme` : couleurs du thème connues (elles viennent du profil
    /// complet, pas de `GET /users/@me`) ; `None` : aucune, ou inconnues.
    pub(in crate::ui) fn of(p: &Profile, theme: Option<[u32; 2]>) -> Self {
        ProfileDraft {
            global_name: p.global_name.clone().unwrap_or_default(),
            pronouns: p.pronouns.clone(),
            bio: p.bio.clone(),
            accent: p.accent.map(rgb_bytes),
            theme: theme.map(|t| t.map(rgb_bytes)),
        }
    }

    /// Ce qui a changé par rapport à `base` : seuls ces champs partent.
    pub(in crate::ui) fn edit(&self, base: &Profile, theme: Option<[u32; 2]>) -> ProfileEdit {
        let b = ProfileDraft::of(base, theme);
        let name = self.global_name.trim();
        ProfileEdit {
            global_name: (name != b.global_name).then(|| (!name.is_empty()).then(|| name.to_string())),
            pronouns: (self.pronouns != b.pronouns).then(|| self.pronouns.clone()),
            bio: (self.bio != b.bio).then(|| self.bio.clone()),
            accent: (self.accent != b.accent).then(|| self.accent.map(rgb_code)),
            theme: (self.theme != b.theme).then(|| self.theme.map(|t| t.map(rgb_code))),
            effect: None,
        }
    }
}

/// Adresse masquée : seul le domaine reste visible.
pub(super) fn mask_email(e: &str) -> String {
    match e.rsplit_once('@') {
        Some((_, domain)) => format!("••••••••@{domain}"),
        None => "••••••••".into(),
    }
}

/// Numéro masqué : les quatre derniers chiffres restent visibles.
pub(super) fn mask_phone(p: &str) -> String {
    let digits: Vec<char> = p.chars().filter(char::is_ascii_digit).collect();
    let tail: String = digits[digits.len().saturating_sub(4)..].iter().collect();
    format!("••••••{tail}")
}

/// État d'une donnée chargée à la demande, en une ligne ; `true` si prête.
pub(in crate::ui) fn remote_line<T>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, r: &Remote<T>, h24: bool) -> bool {
    match r {
        Remote::Ready(_) => true,
        Remote::Idle | Remote::Loading => {
            ui.label(RichText::new(st::LOADING.get(lang)).color(t.colors.muted));
            false
        }
        Remote::Failed(p) => {
            ui.add(egui::Label::new(RichText::new(sf::load_failed(lang, super::super::words::problem(lang, p, h24))).color(t.colors.danger)).wrap());
            false
        }
    }
}

impl App {
    pub(super) fn page_my_account(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        if self.store.account.profile == Remote::Idle {
            self.store.account.load_profile();
        }
        let h24 = self.h24();
        if remote_line(ui, t, lang, &self.store.account.profile, h24)
            && let Some(p) = self.store.account.profile.ready().cloned()
        {
            // Mode streamer : adresse et téléphone masqués, sans bouton pour les montrer.
            let streaming = super::local::display(ui.ctx()).hide_personal;
            let mut edit = false;
            if t.calque() {
                edit = self.account_page_rows(ui, t, &p, streaming);
            } else {
            // Autres préréglages : carte de profil en tête de page (bannière, avatar
            // à cheval, nom, « Modifier le profil ») ; les lignes du compte sont dans son encart.
            let me = self.store.me.clone();
            let inset = t.card_frame().inner_margin(t.profile_margin());
            let outer = egui::Frame::new().fill(t.colors.bg1).stroke(t.border()).corner_radius(t.r_card());
            outer.show(ui, |ui| {
            let width = ui.available_width();
            ui.set_width(width);
            if let Some(me) = &me {
                let shown = self.shown(me.id, None);
                let name = super::super::profile::name_of(&me.name, &shown);
                self.profile_header(ui, t, width, me.id, None, &shown, me.avatar, &name, super::super::profile::Header::default());
                // Nom et bouton à droite de l'avatar, sur la moitié basse de celui-ci.
                let side = t.layout.profile_avatar;
                let row = egui::Rect::from_min_max(
                    egui::pos2(ui.cursor().left() + 2.0 * t.profile_pad() + side, ui.cursor().top() - side / 2.0),
                    egui::pos2(ui.cursor().left() + width - t.profile_pad(), ui.cursor().top()),
                );
                let mut over = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
                edit = crate::ui::widgets::button(&mut over, t, crate::ui::widgets::Kind::Primary, crate::i18n::table::quick::t::EDIT_PROFILE.get(lang)).clicked();
                over.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(name).size((t.typography.title * 1.25).round()).family(crate::ui::fonts::demi()).color(t.colors.text_strong)).truncate());
                });
            }
            egui::Frame::new().inner_margin(t.profile_margin()).show(ui, |ui| inset.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let d = &mut self.params.drafts;
            value_row(ui, st::USERNAME.get(lang), st::USERNAME_TIP.get(lang), &p.username);
            value_row(ui, st::DISPLAY_NAME.get(lang), st::DISPLAY_NAME_TIP.get(lang), p.global_name.as_deref().unwrap_or(st::NONE.get(lang)));
            for (label, tip, value, shown, mask) in [
                (st::EMAIL, st::EMAIL_TIP, p.email.as_deref(), &mut d.show_email, mask_email as fn(&str) -> String),
                (st::PHONE, st::PHONE_TIP, p.phone.as_deref(), &mut d.show_phone, mask_phone),
            ] {
                super::super::appearance::row(ui, label.get(lang), tip.get(lang), |ui| match value {
                    None => {
                        ui.label(st::NONE.get(lang));
                    }
                    Some(v) if streaming => {
                        ui.add(egui::Label::new(mask(v)).truncate()).on_hover_text(crate::i18n::table::s2::t::HIDDEN_STREAMER.get(lang));
                    }
                    Some(v) => {
                        let text = if *shown { v.to_string() } else { mask(v) };
                        let toggle = if *shown { st::HIDE } else { st::REVEAL };
                        if crate::ui::widgets::compact(ui, toggle.get(lang)).clicked() {
                            *shown = !*shown;
                        }
                        ui.add(egui::Label::new(text).truncate());
                    }
                });
            }
            let yes_no = |b: bool| if b { st::YES.get(lang) } else { st::NO.get(lang) };
            value_row(ui, st::VERIFIED.get(lang), st::VERIFIED_TIP.get(lang), yes_no(p.verified));
            value_row(ui, st::MFA.get(lang), st::MFA_TIP.get(lang), if p.mfa { st::MFA_ON.get(lang) } else { st::MFA_OFF.get(lang) });
            let nitro = match p.premium {
                0 => st::NITRO_NONE,
                1 => st::NITRO_CLASSIC,
                3 => st::NITRO_BASIC,
                _ => st::NITRO_FULL,
            };
            value_row(ui, st::NITRO.get(lang), st::NITRO_TIP.get(lang), nitro.get(lang));
            }));
            });
            }
            if edit {
                self.params.show(super::Page::Profile);
            }
        }

        section(ui, t, st::IN_DISCORD_ONLY.get(lang));
        note(ui, t, st::IN_DISCORD_ONLY_TIP.get(lang));
        // Même écart entre rangées que dans le premier bloc, mais seulement dans
        // les préréglages calqués : les autres gardent leur écart d'avant.
        ui.scope(|ui| {
            if t.calque() {
                ui.spacing_mut().item_spacing.y = ROW_GAP;
            }
            for (label, tip) in [
                (st::CHANGE_USERNAME, st::NEEDS_PASSWORD),
                (st::CHANGE_EMAIL, st::NEEDS_PASSWORD),
                (st::CHANGE_PASSWORD, st::NEEDS_PASSWORD),
                (st::MFA_MANAGE, st::NEEDS_CODE),
                (st::DELETE_ACCOUNT, st::NEEDS_PASSWORD),
            ] {
                if t.calque() {
                    // Comme le client : titre, explication, bouton moyen à droite.
                    let open = account_row(ui, t, label.get(lang), Line::Note(tip.get(lang)), "", |ui| row_button(ui, t, st::OPEN_IN_DISCORD.get(lang)).clicked());
                    if open {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(super::DISCORD_WEB));
                    }
                } else {
                    in_discord(ui, t, lang, label.get(lang), tip.get(lang));
                }
            }
        });

        section(ui, t, st::SAVED_ACCOUNTS.get(lang));
        note(ui, t, st::SAVED_ACCOUNTS_TIP.get(lang));
        let open = if t.calque() { row_button(ui, t, st::OPEN_ACCOUNT_SWITCHER.get(lang)).clicked() } else { ui.add(form::page(t, st::OPEN_ACCOUNT_SWITCHER.get(lang))).clicked() };
        if open {
            self.params.open = false;
            self.menu_open = true;
        }
    }

    /// Page Compte des préréglages calqués : des rangées (titre, valeur, bouton
    /// moyen à droite), sans carte de profil, comme le client. Renvoie `true` si
    /// « Modifier le profil » a été cliqué. Mêmes actions que la carte d'avant.
    fn account_page_rows(&mut self, ui: &mut egui::Ui, t: &Tokens, p: &Profile, streaming: bool) -> bool {
        let lang = self.lang;
        let d = &mut self.params.drafts;
        let mut edit = false;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            let name = p.global_name.as_deref().unwrap_or(st::NONE.get(lang));
            edit = account_row(ui, t, st::DISPLAY_NAME.get(lang), Line::Value(name), st::DISPLAY_NAME_TIP.get(lang), |ui| row_button(ui, t, crate::i18n::table::quick::t::EDIT_PROFILE.get(lang)).clicked());
            account_row(ui, t, st::USERNAME.get(lang), Line::Value(&p.username), st::USERNAME_TIP.get(lang), |_| ());
            for (label, tip, value, shown, mask) in [
                (st::EMAIL, st::EMAIL_TIP, p.email.as_deref(), &mut d.show_email, mask_email as fn(&str) -> String),
                (st::PHONE, st::PHONE_TIP, p.phone.as_deref(), &mut d.show_phone, mask_phone),
            ] {
                let (text, button) = match value {
                    None => (st::NONE.get(lang).to_string(), None),
                    // Mode streamer : masqués, sans bouton pour les montrer.
                    Some(v) if streaming => (mask(v), None),
                    Some(v) => (if *shown { v.to_string() } else { mask(v) }, Some(if *shown { st::HIDE } else { st::REVEAL })),
                };
                let tip = if streaming && value.is_some() { crate::i18n::table::s2::t::HIDDEN_STREAMER.get(lang) } else { tip.get(lang) };
                let toggled = account_row(ui, t, label.get(lang), Line::Value(&text), tip, |ui| button.is_some_and(|b| row_button(ui, t, b.get(lang)).clicked()));
                if toggled {
                    *shown = !*shown;
                }
            }
            let yes_no = |b: bool| if b { st::YES.get(lang) } else { st::NO.get(lang) };
            account_row(ui, t, st::VERIFIED.get(lang), Line::Value(yes_no(p.verified)), st::VERIFIED_TIP.get(lang), |_| ());
            account_row(ui, t, st::MFA.get(lang), Line::Value(if p.mfa { st::MFA_ON.get(lang) } else { st::MFA_OFF.get(lang) }), st::MFA_TIP.get(lang), |_| ());
            let nitro = match p.premium {
                0 => st::NITRO_NONE,
                1 => st::NITRO_CLASSIC,
                3 => st::NITRO_BASIC,
                _ => st::NITRO_FULL,
            };
            account_row(ui, t, st::NITRO.get(lang), Line::Value(nitro.get(lang)), st::NITRO_TIP.get(lang), |_| ());
        });
        edit
    }

    /// Envoie les modifications du profil ; le brouillon devient la nouvelle base, ou, refusé, la page
    /// repart du profil rétabli.
    fn send_profile(&mut self, edit: Option<ProfileEdit>) {
        if let Some(edit) = edit {
            match self.store.account.save_profile(edit) {
                Ok(()) => self.params.drafts.profile = None,
                Err(r) => self.refused(r),
            }
        }
    }

    /// Barre commune des modifications non enregistrées du profil, flottante au bas de la page
    /// (préréglages calqués) : « Réinitialiser » reprend le profil reçu, « Enregistrer » l'envoie.
    fn profile_bar(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let busy = self.store.account.profile_busy();
        let Some((base, draft)) = &mut self.params.drafts.profile else { return };
        let edit = draft.edit(base, None);
        if edit.is_empty() && !busy {
            return;
        }
        let notice = super::shell::Notice {
            text: super::shell::notice_text(lang),
            ink: None,
            reset: super::shell::notice_reset(lang),
            save: super::shell::notice_save(lang, busy),
            busy,
            can_save: !edit.is_empty(),
            guard: super::shell::Guard::default(),
        };
        let (reset, save) = super::shell::unsaved_notice(ui, t, super::shell::notice_view(ui), &notice);
        if reset {
            *draft = ProfileDraft::of(base, None);
        }
        self.send_profile(save.then_some(edit));
    }

    /// Aperçu : le brouillon du profil reçoit un texte de plus dans la bio (la barre des modifications s'affiche).
    pub fn preview_profile_draft(&mut self, text: &str) {
        self.params.drafts.preview_bio = Some(text.to_string());
    }

    pub(super) fn page_profile(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        if self.store.account.profile == Remote::Idle {
            self.store.account.load_profile();
        }
        let h24 = self.h24();
        if remote_line(ui, t, lang, &self.store.account.profile, h24)
            && let Some(p) = self.store.account.profile.ready().cloned()
        {
            let busy = self.store.account.profile_busy();
            let d = &mut self.params.drafts;
            // Nouveau profil reçu (ou enregistré) : le brouillon repart de lui
            // s'il n'avait pas été modifié.
            let reset = match &d.profile {
                Some((base, draft)) => *base != p && *draft == ProfileDraft::of(base, None),
                None => true,
            };
            if reset {
                d.profile = Some((p.clone(), ProfileDraft::of(&p, None)));
            }
            if let Some(text) = d.preview_bio.take()
                && let Some((_, draft)) = &mut d.profile
            {
                draft.bio.push_str(&text);
            }
            let mut save = None;
            if let Some((base, draft)) = &mut d.profile {
                super::super::appearance::row(ui, st::DISPLAY_NAME.get(lang), st::DISPLAY_NAME_TIP.get(lang), |ui| {
                    ui.add(widgets::field_edit(t, egui::TextEdit::singleline(&mut draft.global_name).char_limit(32).desired_width(f32::INFINITY)));
                });
                super::super::appearance::row(ui, st::PRONOUNS.get(lang), st::PRONOUNS_TIP.get(lang), |ui| {
                    ui.add(widgets::field_edit(t, egui::TextEdit::singleline(&mut draft.pronouns).char_limit(40).desired_width(f32::INFINITY)));
                });
                // Même encre que les libellés des lignes voisines (il restait gris).
                ui.label(RichText::new(st::BIO.get(lang)).color(ui.visuals().strong_text_color())).on_hover_text(st::BIO_TIP.get(lang));
                ui.add(widgets::field_area(t, egui::TextEdit::multiline(&mut draft.bio).char_limit(190).desired_rows(3).desired_width(f32::INFINITY)));
                super::super::appearance::row(ui, st::ACCENT.get(lang), st::ACCENT_TIP.get(lang), |ui| {
                    let mut on = draft.accent.is_some();
                    if crate::ui::choice::check_box(ui, t, &mut on, ()).changed() {
                        draft.accent = on.then_some(draft.accent.unwrap_or_default());
                    }
                    if let Some(c) = &mut draft.accent {
                        ui.color_edit_button_srgb(c);
                    }
                });
                // Calqués : la barre commune flotte au bas de la page (dessinée en fin de page).
                if !t.calque() {
                    let edit = draft.edit(base, None);
                    ui.add_space(t.spacing.item_y);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy && !edit.is_empty(), form::page_primary(t, st::SAVE.get(lang))).clicked() {
                            save = Some(edit.clone());
                        }
                        if ui.add_enabled(!busy && !edit.is_empty(), form::page(t, st::CANCEL.get(lang))).clicked() {
                            *draft = ProfileDraft::of(base, None);
                        }
                        if busy {
                            ui.label(RichText::new(st::SAVING.get(lang)).color(t.colors.muted));
                        }
                    });
                }
            }
            self.send_profile(save);
        }
        self.avatar_editor(ui, t);

        section(ui, t, st::SERVER_NICK.get(lang));
        note(ui, t, st::SERVER_NICK_TIP.get(lang));
        let guilds: Vec<(u64, String, Option<String>)> =
            self.store.guilds.iter().map(|g| (g.id, super::super::words::guild_name(lang, &g.name).to_string(), g.me.as_ref().and_then(|m| m.nick.clone()))).collect();
        let d = &mut self.params.drafts;
        let current = d.nick_guild.and_then(|id| guilds.iter().find(|g| g.0 == id));
        let mut pick = None;
        crate::ui::widgets::combo(ui, "pseudo_serveur", current.map(|g| g.1.as_str()).unwrap_or(st::CHOOSE_SERVER.get(lang)))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for g in &guilds {
                    if crate::ui::widgets::option(ui, d.nick_guild == Some(g.0), &g.1).clicked() {
                        pick = Some(g);
                    }
                }
            });
        if let Some(g) = pick {
            d.nick_guild = Some(g.0);
            d.nick = g.2.clone().unwrap_or_default();
        }
        if let Some(guild) = d.nick_guild {
            let saving = self.store.account.nick_saving.is_some();
            let mut send = false;
            ui.horizontal(|ui| {
                ui.add(widgets::field_edit(t, egui::TextEdit::singleline(&mut d.nick).char_limit(32).hint_text(st::NICK_HINT.get(lang))));
                send = ui.add_enabled(!saving, form::page_primary(t, st::SAVE.get(lang))).clicked();
                if saving {
                    ui.label(RichText::new(st::SAVING.get(lang)).color(t.colors.muted));
                }
            });
            if send {
                let nick = Some(d.nick.trim().to_string());
                if let Err(r) = self.store.account.set_nick(guild, nick) {
                    self.refused(r);
                }
            }
        }
        if t.calque() {
            self.profile_bar(ui, t);
        }
    }

    pub(super) fn page_devices(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let h24 = self.h24();
        if self.store.account.sessions == Remote::Idle {
            self.store.account.load_sessions();
        }
        note(ui, t, st::DEVICES_TIP.get(lang));
        if crate::ui::widgets::compact(ui, st::REFRESH.get(lang)).clicked() {
            self.store.account.load_sessions();
        }
        if !remote_line(ui, t, lang, &self.store.account.sessions, h24) {
            return;
        }
        let list = self.store.account.sessions.ready().cloned().unwrap_or_default();
        if list.is_empty() {
            ui.label(RichText::new(st::NOTHING.get(lang)).color(t.colors.muted));
        }
        let mut action = None;
        for s in &list {
            ui.add_space(t.spacing.item_y);
            egui::Frame::new().fill(t.colors.bg1).corner_radius(t.r_embed()).inner_margin(t.embed_margin()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let unknown = st::UNKNOWN.get(lang);
                let what = format!("{} · {}", s.platform.as_deref().unwrap_or(unknown), s.os.as_deref().unwrap_or(unknown));
                ui.label(RichText::new(what).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
                let place = s.location.as_deref().unwrap_or(unknown);
                let when = s.last_used_ms.map(|ms| time::clock(lang, ms, true, h24)).unwrap_or_else(|| unknown.to_string());
                ui.label(RichText::new(sf::session_seen(lang, place, when)).color(t.colors.muted));
                let asking = self.params.confirm == Some(Confirm::Logout(s.id_hash.clone()));
                ui.horizontal(|ui| {
                    if asking {
                        ui.label(RichText::new(st::LOGOUT_SESSION_CONFIRM.get(lang)).color(t.colors.danger));
                        if ui.add(form::page_danger(t, st::LOGOUT_SESSION.get(lang))).clicked() {
                            action = Some((s.id_hash.clone(), true));
                        }
                        if ui.add(form::page(t, st::CANCEL.get(lang))).clicked() {
                            action = Some((s.id_hash.clone(), false));
                        }
                    } else if ui.add(form::page(t, st::LOGOUT_SESSION.get(lang))).clicked() {
                        self.params.confirm = Some(Confirm::Logout(s.id_hash.clone()));
                    }
                });
            });
        }
        if let Some((hash, go)) = action {
            self.params.confirm = None;
            if go && let Err(r) = self.store.account.logout_session(&hash) {
                self.refused(r);
            }
        }
    }

    pub(super) fn page_connections(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let h24 = self.h24();
        if self.store.account.connections == Remote::Idle {
            self.store.account.load_connections();
        }
        note(ui, t, st::CONNECTIONS_TIP.get(lang));
        if remote_line(ui, t, lang, &self.store.account.connections, h24) {
            let list = self.store.account.connections.ready().cloned().unwrap_or_default();
            if list.is_empty() {
                ui.label(RichText::new(st::NOTHING.get(lang)).color(t.colors.muted));
            }
            for (i, c) in list.iter().enumerate() {
                let mut flags = Vec::new();
                if c.verified {
                    flags.push(st::VERIFIED.get(lang));
                }
                flags.push(if c.visible { st::ON_PROFILE.get(lang) } else { st::HIDDEN_FROM_PROFILE.get(lang) });
                if c.revoked {
                    flags.push(st::REVOKED.get(lang));
                }
                if t.calque() {
                    connection_card(ui, t, i > 0, &c.kind, &c.name, &flags.join(", "));
                } else {
                    // Le détail de la ligne dit déjà l'état : la valeur n'est que le nom (répété avec lui, il était tronqué).
                    value_row(ui, &c.kind, &flags.join(", "), &c.name);
                }
            }
        }
        in_discord(ui, t, lang, st::MANAGE_CONNECTIONS.get(lang), st::MANAGE_CONNECTIONS_TIP.get(lang));
    }

    pub(super) fn page_apps(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let h24 = self.h24();
        if self.store.account.apps == Remote::Idle {
            self.store.account.load_apps();
        }
        note(ui, t, st::APPS_TIP.get(lang));
        if !remote_line(ui, t, lang, &self.store.account.apps, h24) {
            return;
        }
        let list = self.store.account.apps.ready().cloned().unwrap_or_default();
        if list.is_empty() {
            ui.label(RichText::new(st::NOTHING.get(lang)).color(t.colors.muted));
        }
        let mut action = None;
        for a in &list {
            ui.add_space(t.spacing.item_y);
            egui::Frame::new().fill(t.colors.bg1).corner_radius(t.r_embed()).inner_margin(t.embed_margin()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let name = if a.name.is_empty() { st::UNKNOWN.get(lang) } else { &a.name };
                ui.label(RichText::new(name).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
                ui.label(RichText::new(sf::scopes(lang, a.scopes.join(", "))).small().color(t.colors.muted));
                ui.horizontal(|ui| {
                    if self.params.confirm == Some(Confirm::Revoke(a.id)) {
                        ui.label(RichText::new(sf::revoke_confirm(lang, name)).color(t.colors.danger));
                        if ui.add(form::page_danger(t, st::REVOKE.get(lang))).clicked() {
                            action = Some((a.id, true));
                        }
                        if ui.add(form::page(t, st::CANCEL.get(lang))).clicked() {
                            action = Some((a.id, false));
                        }
                    } else if ui.add(form::page(t, st::REVOKE.get(lang))).clicked() {
                        self.params.confirm = Some(Confirm::Revoke(a.id));
                    }
                });
            });
        }
        if let Some((id, go)) = action {
            self.params.confirm = None;
            if go && let Err(r) = self.store.account.revoke_app(id) {
                self.refused(r);
            }
        }
    }

    pub(super) fn page_billing(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        note(ui, t, st::BILLING_TIP.get(lang));
        // État de l'abonnement : celui que le profil du compte porte déjà
        // (`premium_type`), sans rien demander de plus.
        let state = match self.store.account.profile.ready().map(|p| p.premium) {
            Some(0) => st::NITRO_NONE,
            Some(1) => st::NITRO_CLASSIC,
            Some(2) => st::NITRO_FULL,
            Some(3) => st::NITRO_BASIC,
            _ => st::NITRO_UNKNOWN,
        };
        value_row(ui, st::NITRO_STATE.get(lang), st::NITRO_STATE_TIP.get(lang), state.get(lang));
        for (label, tip) in [(st::NITRO, st::NITRO_MANAGE_TIP), (st::BILLING, st::BILLING_MANAGE_TIP), (st::GIFTS, st::GIFTS_TIP)] {
            in_discord(ui, t, lang, label.get(lang), tip.get(lang));
        }
    }

    pub(super) fn page_ferrocord(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        value_row(ui, st::VERSION.get(lang), st::VERSION_TIP.get(lang), env!("CARGO_PKG_VERSION"));
        section(ui, t, st::SAVED_ACCOUNTS.get(lang));
        note(ui, t, st::SAVED_ACCOUNTS_TIP.get(lang));
        if ui.add(form::page(t, st::OPEN_ACCOUNT_SWITCHER.get(lang))).clicked() {
            self.params.open = false;
            self.menu_open = true;
        }
        section(ui, t, st::UNOFFICIAL.get(lang));
        note(ui, t, st::UNOFFICIAL_TIP.get(lang));
        section(ui, t, crate::i18n::table::emoji::t::ATTRIBUTION.get(lang));
        note(ui, t, crate::i18n::table::emoji::t::ATTRIBUTION_TIP.get(lang));
        self.install_settings(ui, t);
    }
}

/// Mesures d'une rangée de la page Compte (valeurs relevées sur le client).
const ROW_BUTTON_H: f32 = 39.33;
const ROW_BUTTON_MIN_W: f32 = 100.0;
const ROW_BUTTON_PAD: f32 = 15.0;
const ROW_PAD_Y: f32 = 12.0;
/// Écart entre deux rangées.
const ROW_GAP: f32 = 8.0;
/// Écart entre le texte et le bouton.
const ROW_TEXT_GAP: f32 = 16.0;

/// Seconde ligne d'une rangée : la valeur (16, graisse moyenne) ou une
/// explication discrète (14).
enum Line<'a> {
    Value(&'a str),
    Note(&'a str),
}

/// Bouton secondaire moyen du client : 39,33 de haut, 100 de large au moins, texte 16 en graisse
/// moyenne, fond et contour du gris du client, rayon 8. À n'employer que dans un préréglage calqué.
pub(super) fn row_button(ui: &mut egui::Ui, t: &Tokens, text: &str) -> egui::Response {
    let (hover, active, edge) = match t.button_states(crate::theme::ButtonTone::Secondary) {
        Some(s) => (s.hover, s.active, s.edge),
        None => (t.colors.control_bg, t.colors.control_bg, egui::Stroke::NONE),
    };
    let rest = t.colors.button_bg;
    let ink = if ui.is_enabled() { t.colors.button_text } else { t.colors.muted };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), crate::ui::fonts::medium_font(t.typography.body), ink);
    let size = egui::vec2((galley.size().x + 2.0 * ROW_BUTTON_PAD).max(ROW_BUTTON_MIN_W), ROW_BUTTON_H);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let k = crate::ui::motion::hover(ui.ctx(), resp.id, hot);
        let fill = if resp.is_pointer_button_down_on() { active } else { crate::ui::motion::mix(rest, hover, k) };
        let p = ui.painter();
        p.rect(rect, 8.0, fill, edge, egui::StrokeKind::Inside);
        p.galley(rect.center() - galley.size() / 2.0, galley, ink);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rangée de la page Compte : titre (16, graisse moyenne) et valeur dessous à gauche, boutons à
/// droite (`buttons` renvoie ce qu'ils ont décidé). 63,33 de haut (marge de 12 autour d'un bouton de
/// 39,33) ; pas de marge sur les côtés, le texte et le bouton touchent les bords de la page.
fn account_row<R>(ui: &mut egui::Ui, t: &Tokens, title: &str, line: Line<'_>, tip: &str, buttons: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let full = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(full, ROW_BUTTON_H + 2.0 * ROW_PAD_Y), egui::Sense::hover());
    let inner = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() + ROW_PAD_Y), egui::pos2(rect.right(), rect.bottom() - ROW_PAD_Y));
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let out = buttons(&mut right);
    let used = right.min_rect().width();
    let text_w = (full - if used > 0.0 { used + ROW_TEXT_GAP } else { 0.0 }).max(1.0);
    let strong = t.colors.text_strong;
    let name = egui::WidgetText::from(RichText::new(title).family(crate::ui::fonts::medium()).color(strong)).into_galley(ui, Some(egui::TextWrapMode::Truncate), text_w, egui::TextStyle::Body);
    let (second, ink) = match line {
        Line::Value(v) => (RichText::new(v).family(crate::ui::fonts::medium()).color(t.colors.text), t.colors.text),
        Line::Note(v) => (RichText::new(v).size((t.typography.body - 2.0).max(1.0)).color(t.colors.muted), t.colors.muted),
    };
    let more = egui::WidgetText::from(second).into_galley(ui, Some(egui::TextWrapMode::Truncate), text_w, egui::TextStyle::Body);
    if ui.is_rect_visible(rect) {
        let h = name.size().y + more.size().y;
        let top = inner.top() + ((inner.height() - h) / 2.0).max(0.0);
        let below = egui::pos2(inner.left(), top + name.size().y);
        ui.painter().galley(egui::pos2(inner.left(), top), name, strong);
        ui.painter().galley(below, more, ink);
    }
    if !tip.is_empty() {
        resp.on_hover_text(tip);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_hide_all_but_domain_or_last_digits() {
        assert_eq!(mask_email("prenom.nom@example.invalid"), "••••••••@example.invalid");
        assert_eq!(mask_email("sans-arobase"), "••••••••");
        assert_eq!(mask_phone("+33 1 23 45 67 89"), "••••••6789");
        assert_eq!(mask_phone("12"), "••••••12");
    }

    /// Pose une rangée de la page Compte dans un cadre de `width` points : hauteur occupée et
    /// largeur du bouton.
    fn lay_out_row(preset: crate::theme::Preset, width: f32, with_button: bool) -> (f32, Option<egui::Vec2>) {
        let t = preset.tokens();
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        let mut out = (0.0, None);
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width + 100.0, 400.0))), ..Default::default() };
        // Deux images : la première pose les polices et les repères.
        for _ in 0..2 {
            let mut done = ctx.run_ui(raw.clone(), |ui| {
                ui.set_max_width(width);
                let before = ui.cursor().top();
                let mut size = None;
                account_row(ui, &t, "Titre", Line::Value("valeur"), "info", |ui| {
                    if with_button {
                        size = Some(row_button(ui, &t, "Modifier").rect.size());
                    }
                });
                out = (ui.cursor().top() - before - ui.spacing().item_spacing.y, size);
            });
            done.textures_delta.clear();
        }
        out
    }

    /// Rangée du client : 63,33 de haut (marge de 12 autour d'un bouton de 39,33) ; bouton de
    /// 100 de large au moins.
    #[test]
    fn account_row_follows_the_client() {
        for p in [crate::theme::Preset::Sombre, crate::theme::Preset::Onyx, crate::theme::Preset::Clair] {
            let (h, size) = lay_out_row(p, 600.0, true);
            assert!((h - 63.33).abs() < 0.02, "{p:?} : hauteur {h}");
            let size = size.expect("bouton");
            assert!((size.y - 39.33).abs() < 0.05 && size.x >= 100.0, "{p:?} : bouton {size:?}");
            // Sans bouton, la rangée garde la même hauteur (les valeurs s'alignent d'une rangée à l'autre).
            assert!((lay_out_row(p, 600.0, false).0 - 63.33).abs() < 0.02);
        }
    }

    /// Le pas entre deux rangées successives vaut la rangée plus l'écart de 8 (71,33).
    /// Le scope d'écart est recopié ici : l'essai vérifie la hauteur d'une rangée,
    /// pas le pas réel de la page (la page entière a besoin d'un `App`).
    #[test]
    fn account_rows_step_matches_the_client() {
        for p in [crate::theme::Preset::Sombre, crate::theme::Preset::Onyx, crate::theme::Preset::Clair] {
            let t = p.tokens();
            let ctx = egui::Context::default();
            crate::ui::fonts::install_quiet(&ctx);
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 400.0))), ..Default::default() };
            let mut tops = Vec::new();
            for _ in 0..2 {
                tops.clear();
                let mut done = ctx.run_ui(raw.clone(), |ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = ROW_GAP;
                        for _ in 0..3 {
                            tops.push(ui.cursor().top());
                            account_row(ui, &t, "Titre", Line::Note("note"), "", |_| ());
                        }
                    });
                });
                done.textures_delta.clear();
            }
            assert!((tops[1] - tops[0] - 71.33).abs() < 0.02 && (tops[2] - tops[1] - 71.33).abs() < 0.02, "{p:?} : {tops:?}");
        }
    }

    /// Une connexion en carte (préréglages calqués) : fond gris 12 %, filet de 0,667, rayon 8, marge 16,
    /// 24 entre deux cartes, icône ronde de 32.
    #[test]
    fn connection_card_follows_the_client() {
        assert_eq!((CARD_MARGIN, CARD_RADIUS, CARD_GAP, CARD_ICON), (16, 8, 24.0, 32.0));
        for p in [crate::theme::Preset::Sombre, crate::theme::Preset::Cendre, crate::theme::Preset::Onyx, crate::theme::Preset::Clair] {
            let t = p.tokens();
            let ctx = egui::Context::default();
            crate::ui::fonts::install_quiet(&ctx);
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 500.0))), ..Default::default() };
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut done = ctx.run_ui(raw.clone(), |ui| {
                    ui.set_max_width(600.0);
                    connection_card(ui, &t, false, "github", "fictif", "vérifié");
                    connection_card(ui, &t, true, "steam", "autre", "");
                });
                done.textures_delta.clear();
                shapes = done.shapes.iter().map(|s| s.shape.clone()).collect();
            }
            let cards: Vec<_> = shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = s { Some(r.clone()) } else { None }).filter(|r| r.fill == t.tint_subtle()).collect();
            assert_eq!(cards.len(), 2, "{p:?} : deux cartes");
            assert_eq!((cards[0].corner_radius.nw, cards[0].stroke.width, cards[0].stroke.color), (8, 0.667, t.edge_subtle()), "{p:?}");
            assert!((cards[1].rect.top() - cards[0].rect.bottom() - 24.0).abs() < 0.05, "{p:?} : écart {}", cards[1].rect.top() - cards[0].rect.bottom());
            assert!((cards[0].rect.width() - 600.0).abs() < 0.01, "{p:?} : pleine largeur");
            let disks: Vec<_> = shapes.iter().filter_map(|s| if let egui::Shape::Circle(c) = s { Some(*c) } else { None }).collect();
            assert_eq!(disks.len(), 2, "{p:?}");
            assert_eq!(disks[0].radius, 16.0, "{p:?} : icône de 32");
            assert!((disks[0].center.x - 16.0 - cards[0].rect.left() - 16.0).abs() < 1.0, "{p:?} : marge de 16 (et le filet) à gauche");
            assert!((disks[0].center.y - 16.0 - cards[0].rect.top() - 16.0).abs() < 1.0, "{p:?} : marge de 16 en haut");
        }
    }

    #[test]
    fn profile_edit_sends_only_what_changed() {
        let base = Profile { global_name: Some("Nom".into()), bio: "bio".into(), accent: Some(0x112233), ..Default::default() };
        let mut d = ProfileDraft::of(&base, None);
        assert!(d.edit(&base, None).is_empty());
        d.bio = "nouvelle".into();
        d.global_name = "  ".into();
        let e = d.edit(&base, None);
        assert_eq!(e.bio.as_deref(), Some("nouvelle"));
        assert_eq!(e.global_name, Some(None), "nom vidé : retiré");
        assert_eq!((e.pronouns, e.accent, e.theme), (None, None, None));
        d.accent = Some([0xff, 0, 0]);
        assert_eq!(d.edit(&base, None).accent, Some(Some(0xff0000)));
    }

    /// Page Profils, brouillon modifié : dans les préréglages calqués, la barre commune flotte au bas
    /// de la page (mêmes textes que le salon, le serveur et le rôle), « Réinitialiser » reprend le profil.
    #[test]
    fn profile_page_shows_the_common_bar_in_calque_presets() {
        use crate::ui::tests::{find, frame};
        let (reset_text, save_text, notice) = (super::super::shell::notice_reset(Lang::Fr), super::super::shell::notice_save(Lang::Fr, false), super::super::shell::notice_text(Lang::Fr));
        for preset in [crate::theme::Preset::Sombre, crate::theme::Preset::Clair, crate::theme::Preset::Rouille] {
            let mut app = crate::ui::keys::tests::app();
            app.theme = preset.tokens();
            let base = Profile { global_name: Some("Nom".into()), ..Default::default() };
            app.store.account.profile = Remote::Ready(base.clone());
            app.show_settings(super::super::Page::Profile);
            frame(&mut app, Vec::new());
            app.params.drafts.profile = Some((base.clone(), ProfileDraft { global_name: "Autre".into(), ..ProfileDraft::of(&base, None) }));
            let mut out = frame(&mut app, Vec::new());
            for _ in 0..3 {
                out = frame(&mut app, Vec::new());
            }
            if preset.tokens().calque() {
                let reset = find(&out, reset_text).unwrap_or_else(|| panic!("{preset:?} : « Réinitialiser » introuvable"));
                let save = find(&out, save_text).unwrap_or_else(|| panic!("{preset:?} : « Enregistrer » introuvable"));
                assert!(crate::ui::tests::find_text(&out, notice).is_some(), "{preset:?} : texte commun de la barre introuvable");
                assert!(reset.bottom() <= 720.0 - 20.0 && save.bottom() <= 720.0 - 20.0, "{preset:?} : barre flottante en bas ({save:?})");
            }
        }

    }
}
