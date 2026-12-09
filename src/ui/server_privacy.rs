//! Fenêtre « Paramètres de confidentialité » d'un serveur : messages privés
//! des membres, demandes de messages, statut d'activité, rejoindre l'activité.
//! Chaque interrupteur envoie une seule écriture des réglages synchronisés
//! (`AccountState::set_guild_privacy`) : l'identifiant du serveur est ajouté à
//! sa liste ou retiré, rien d'autre ne change. Les listes viennent de
//! l'instantané des réglages, tenu à jour par la passerelle : aucune lecture
//! réseau à l'ouverture.

use super::widgets::{self, Kind};
use super::{settings, words, App};
use crate::i18n::table::lotn::t as xt;
use crate::i18n::table::s::t as st;
use crate::state::usersettings::schema::GuildList;
use eframe::egui::{self, Id, RichText};

impl App {
    pub(super) fn open_server_privacy(&mut self, guild: u64) {
        // Réglages jamais reçus : une lecture, comme les pages synchronisées.
        self.store.account.load_proto();
        self.nav.privacy_win = Some(guild);
        self.ctx.request_repaint();
    }

    /// Ouvre la fenêtre (aperçu, tests) ; `false` : serveur inconnu.
    pub fn show_server_privacy(&mut self, guild: u64) -> bool {
        if !self.store.guilds.iter().any(|g| g.id == guild) {
            return false;
        }
        self.open_server_privacy(guild);
        true
    }

    pub(super) fn server_privacy_window(&mut self, ui: &mut egui::Ui) {
        let Some(guild) = self.nav.privacy_win.take() else { return };
        // Serveur quitté entre-temps : la fenêtre se ferme.
        let Some(g) = self.store.guilds.iter().find(|g| g.id == guild) else { return };
        let t = self.theme.clone();
        let lang = self.lang;
        let name = words::guild_name(lang, &g.name).to_string();
        let state = self.store.account.guild_privacy(guild);
        let busy = self.store.account.proto_busy();
        let mut change: Option<(GuildList, bool)> = None;
        let mut done = false;
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.5);
        let out = widgets::modal(
            ui.ctx(),
            &t,
            Id::unique("confidentialite_du_serveur"),
            width,
            xt::GUILD_PRIVACY.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                settings::note(ui, &t, &name);
                if state.is_none() {
                    settings::note(ui, &t, xt::GUILD_PRIVACY_UNKNOWN.get(lang));
                }
                let enabled = !busy;
                // Messages privés : la liste dit « refusés », l'interrupteur « autorisés ».
                let dms = state.map(|s| s.dms);
                if let Some(v) = settings::toggle(ui, xt::GUILD_PRIVACY_DMS.get(lang), xt::GUILD_PRIVACY_DMS_TIP.get(lang), dms, enabled) {
                    change = Some((GuildList::DmsRestricted, !v));
                }
                // Demandes de messages : grisées tant que les messages privés du serveur sont refusés.
                let requests = state.map(|s| s.requests_restricted);
                let requests_on = enabled && state.is_some_and(|s| s.dms);
                if let Some(v) = settings::toggle(ui, st::MESSAGE_REQUESTS.get(lang), xt::GUILD_PRIVACY_REQUESTS_TIP.get(lang), requests, requests_on) {
                    // La liste est une exception au réglage global : elle contient le serveur quand il en diffère.
                    let global = self.store.account.bool(crate::state::usersettings::schema::Key::MessageRequestsRestricted).unwrap_or(false);
                    change = Some((GuildList::RequestsRestricted, v != global));
                }
                let activity = state.map(|s| s.activity);
                if let Some(v) = settings::toggle(ui, xt::GUILD_PRIVACY_ACTIVITY.get(lang), xt::GUILD_PRIVACY_ACTIVITY_TIP.get(lang), activity, enabled) {
                    change = Some((GuildList::ActivityRestricted, !v));
                }
                let joining = state.map(|s| s.joining);
                if let Some(v) = settings::toggle(ui, xt::GUILD_PRIVACY_JOINING.get(lang), xt::GUILD_PRIVACY_JOINING_TIP.get(lang), joining, enabled) {
                    change = Some((GuildList::JoiningRestricted, !v));
                }
                if busy {
                    ui.label(RichText::new(st::SAVING.get(lang)).small().color(t.colors.faint));
                }
            },
            |ui| {
                if widgets::button(ui, &t, Kind::Primary, xt::DONE.get(lang)).clicked() {
                    done = true;
                }
            },
        );
        if let Some((list, on)) = change
            && let Err(r) = self.store.account.set_guild_privacy(guild, list, on)
        {
            self.refused(r);
        }
        if !(out.closed || done) {
            self.nav.privacy_win = Some(guild);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::{app, SENT};
    use super::super::menu::BUILT;
    use super::super::tests::{click, find, frame, settle};
    use crate::state::model::{Channel, ChannelKind, Guild, User};
    use crate::state::usersettings::proto::{Msg, Value};
    use crate::state::usersettings::schema::{top, GuildList};
    use crate::state::usersettings::AccountEvent;
    use crate::state::Event;
    use eframe::egui;

    /// Réglages reçus : messages privés refusés pour les serveurs `dms_refused`.
    fn settings(dms_refused: &[u64]) -> Vec<u8> {
        let mut privacy = Msg::default();
        if !dms_refused.is_empty() {
            privacy.set(GuildList::DmsRestricted.field(), Value::Len(dms_refused.iter().flat_map(|g| g.to_le_bytes()).collect()));
        }
        let mut root = Msg::default();
        root.set(top::PRIVACY, Value::Len(privacy.encode()));
        root.encode()
    }

    /// Écritures des réglages parties vers le réseau depuis le dernier appel.
    fn patches(_: &mut super::super::App) -> Vec<Vec<u8>> {
        SENT.with_borrow_mut(std::mem::take)
    }

    /// Interrupteur de la fenêtre nommé exactement `name` : (centre, grisé ?).
    fn switch(out: &egui::FullOutput, name: &str) -> Option<(egui::Pos2, bool)> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        let (_, n) = update.nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::CheckBox && n.label() == Some(name))?;
        let b = n.bounds()?;
        Some((egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32), n.is_disabled()))
    }

    fn press(a: &mut super::super::App, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(a, vec![egui::Event::PointerMoved(at)]);
        frame(a, vec![button(true)]);
        frame(a, vec![button(false)]);
    }

    /// Quelques images de suite : la fenêtre est centrée d'après l'image d'avant.
    fn calm(a: &mut super::super::App) -> egui::FullOutput {
        for _ in 0..4 {
            frame(a, Vec::new());
        }
        frame(a, Vec::new())
    }

    /// Centre du nœud nommé exactement `name` (`find` cherche par sous-chaîne).
    fn exact(out: &egui::FullOutput, name: &str) -> Option<egui::Pos2> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        let (_, n) = update.nodes.iter().find(|(_, n)| n.label() == Some(name))?;
        let b = n.bounds()?;
        Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    const REQUESTS: &str = "Restreindre les demandes de message";

    #[test]
    fn unknown_settings_grey_the_switches_and_nothing_is_written() {
        let mut a = app();
        assert!(!a.show_server_privacy(77), "serveur inconnu");
        assert!(a.show_server_privacy(9));
        let out = calm(&mut a);
        assert!(a.nav.privacy_win.is_some());
        for name in ["Messages privés", REQUESTS, "Statut d'activité", "Rejoindre l'activité"] {
            let found = switch(&out, name);
            assert!(found.is_some_and(|(_, off)| off), "{name} : {found:?}");
        }
        assert!(patches(&mut a).is_empty());
        a.store.guilds.retain(|g| g.id != 9);
        frame(&mut a, Vec::new());
        assert!(a.nav.privacy_win.is_none(), "serveur quitté : fenêtre fermée");
    }

    #[test]
    fn switching_direct_messages_writes_once_then_greys_the_requests() {
        let mut a = app();
        a.store.account.apply(AccountEvent::Proto { bytes: Some(settings(&[])), partial: false });
        let _ = a.store.take_commands();
        a.show_server_privacy(9);
        let out = calm(&mut a);
        let (at, off) = switch(&out, "Messages privés").expect("interrupteur des messages privés");
        assert!(!off);
        assert!(switch(&out, REQUESTS).is_some_and(|(_, off)| !off), "messages privés permis : demandes actives");
        press(&mut a, at);
        let sent = patches(&mut a);
        assert_eq!(sent.len(), 1, "une écriture par interrupteur");
        let p = Msg::decode(&sent[0]).unwrap().message(top::PRIVACY).unwrap().unwrap();
        assert_eq!(p.repeated_fixed64(3), vec![9], "serveur 9 : messages privés refusés");
        assert!(a.store.account.guild_privacy(9).is_some_and(|p| !p.dms));
        // Pendant l'écriture : tout est grisé, et un deuxième clic n'envoie rien.
        let out = calm(&mut a);
        assert!(switch(&out, REQUESTS).is_some_and(|(_, off)| off));
        assert!(switch(&out, "Messages privés").is_some_and(|(_, off)| off), "grisé pendant l'écriture");
        press(&mut a, at);
        assert!(patches(&mut a).is_empty(), "rien de plus pendant l'écriture");
    }

    #[test]
    fn denied_direct_messages_keep_the_requests_greyed() {
        let mut a = app();
        a.store.account.apply(AccountEvent::Proto { bytes: Some(settings(&[9])), partial: false });
        a.show_server_privacy(9);
        let out = calm(&mut a);
        assert!(switch(&out, "Messages privés").is_some_and(|(_, off)| !off));
        assert!(switch(&out, REQUESTS).is_some_and(|(_, off)| off), "demandes grisées sans messages privés");
    }

    /// Le menu du serveur propose l'entrée, qui ouvre la fenêtre.
    #[test]
    fn the_server_menu_offers_the_window() {
        let mut a = app();
        let out = settle(&mut a);
        let at = find(&out, "Beta").expect("serveur Beta dans le rail").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        frame(&mut a, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(&mut a, vec![button(false)]);
        let out = frame(&mut a, Vec::new());
        assert!(find(&out, "Paramètres de confidentialité").is_some(), "entrée du menu");
        click(&mut a, "Paramètres de confidentialité");
        assert_eq!(a.nav.privacy_win, Some(8));
    }

    /// Cent serveurs et cinquante salons, menus fermés : aucun menu n'est construit ; le clic
    /// droit ouvre celui du serveur visé (construit à chaque image tant qu'il est ouvert) ;
    /// un clic ailleurs le ferme et la construction s'arrête.
    #[test]
    fn closed_context_menus_are_not_built() {
        let mut a = app();
        let chan = |id: u64, pos: i32| Channel { id, name: format!("salon-{id}"), kind: ChannelKind::Text, position: pos, parent: None, overwrites: None, slowmode: 0 };
        let guilds: Vec<Guild> = (1..=100u64).map(|i| Guild::new(i, format!("Serveur {i}"), if i == 1 { (0..50).map(|c| chan(1000 + c, c as i32)).collect() } else { Vec::new() })).collect();
        a.store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds, dms: vec![] });
        a.open(Some(1), 1000);
        let out = settle(&mut a);
        BUILT.with(|c| c.set(0));
        for _ in 0..5 {
            frame(&mut a, Vec::new());
        }
        assert_eq!(BUILT.with(|c| c.get()), 0, "aucun menu construit au repos");
        let at = exact(&out, "Serveur 2").expect("serveur visible dans le rail");
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        frame(&mut a, vec![egui::Event::PointerMoved(at), button(at, true)]);
        frame(&mut a, vec![button(at, false)]);
        assert!(egui::Popup::is_any_open(&a.ctx), "le clic droit ouvre le menu");
        BUILT.with(|c| c.set(0));
        frame(&mut a, Vec::new());
        assert_eq!(BUILT.with(|c| c.get()), 1, "ouvert : construit, lui seul");
        // Clic ailleurs : fermé.
        let away = egui::pos2(700.0, 400.0);
        let left = |pressed| egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut a, vec![egui::Event::PointerMoved(away), left(true)]);
        frame(&mut a, vec![left(false)]);
        frame(&mut a, Vec::new());
        assert!(!egui::Popup::is_any_open(&a.ctx), "clic ailleurs : fermé");
        BUILT.with(|c| c.set(0));
        frame(&mut a, Vec::new());
        assert_eq!(BUILT.with(|c| c.get()), 0, "fermé : plus rien de construit");
    }
}

