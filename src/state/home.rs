//! Guide du serveur (« Guild Home Settings », lot L45).
//!
//! Source : docs.discord.food, resources/guild, « Get Guild New Member Welcome »
//! et « Modify Guild New Member Welcome » (`GET` et `PATCH
//! /guilds/{id}/new-member-welcome`, MANAGE_GUILD pour modifier) : activation,
//! message de bienvenue (auteurs et texte), tâches des nouveaux membres
//! (`new_member_actions`) et salons ressources (`resource_channels`).
//!
//! Tout part de la page « Guide du serveur » des paramètres du serveur : elle
//! lit le guide à l'ouverture ; « Enregistrer » envoie le brouillon en entier,
//! une requête à la fois, puis le guide est relu (l'affichage vient de
//! Discord, pas de ce qui a été envoyé). Les clés qu'on ne modifie pas ici
//! (emoji, icône, …) repartent telles que reçues.

use super::event::Cmd;
use super::quests::Refused;
use super::usersettings::Remote;
use super::{Problem, Store};
use serde_json::{json, Map, Value};

/// Longueurs et nombres maximaux (valeurs de la source).
pub const MESSAGE_MAX: usize = 300;
pub const TITLE_MAX: usize = 50;
pub const DESCRIPTION_MAX: usize = 50;
pub const TASKS_MAX: usize = 5;
pub const RESOURCES_MAX: usize = 7;

/// Une tâche des nouveaux membres ou un salon ressource.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub channel_id: u64,
    pub title: String,
    /// Tâches seulement : précision affichée sous le titre.
    pub description: String,
    /// Tâches seulement : « écrire » plutôt que « voir » le salon (`action_type`).
    pub chat: bool,
    /// L'objet tel que Discord l'a envoyé (emoji, icône, clés inconnues) : repart avec les champs modifiés.
    pub raw: String,
}

/// Le guide d'un serveur.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guide {
    pub enabled: bool,
    /// Auteurs du message de bienvenue (identifiants).
    pub authors: Vec<u64>,
    /// Le serveur avait un message de bienvenue à la lecture.
    pub had_message: bool,
    pub message: String,
    pub tasks: Vec<Entry>,
    pub resources: Vec<Entry>,
}

fn chars(s: &str) -> usize {
    s.trim().chars().count()
}

impl Entry {
    fn valid(&self, task: bool) -> bool {
        self.channel_id != 0 && (1..=TITLE_MAX).contains(&chars(&self.title)) && (!task || (1..=DESCRIPTION_MAX).contains(&chars(&self.description)))
    }

    fn json(&self, task: bool) -> Value {
        let mut o: Map<String, Value> = serde_json::from_str(&self.raw).unwrap_or_default();
        o.insert("channel_id".into(), self.channel_id.to_string().into());
        o.insert("title".into(), self.title.trim().into());
        if task {
            o.insert("description".into(), self.description.trim().into());
            o.insert("action_type".into(), u8::from(self.chat).into());
        }
        Value::Object(o)
    }
}

impl Guide {
    /// Tailles de la source respectées, tâches et ressources vers un salon choisi.
    pub fn valid(&self) -> bool {
        self.message.trim().chars().count() <= MESSAGE_MAX
            && self.tasks.len() <= TASKS_MAX
            && self.resources.len() <= RESOURCES_MAX
            && self.tasks.iter().all(|e| e.valid(true))
            && self.resources.iter().all(|e| e.valid(false))
    }

    /// Corps de « Modify Guild New Member Welcome ». `me` signe un message neuf (sans auteur lu).
    pub fn body(&self, me: Option<u64>) -> Value {
        let message = self.message.trim();
        let mut o = Map::new();
        o.insert("enabled".into(), self.enabled.into());
        if !message.is_empty() {
            let mut authors = self.authors.clone();
            if authors.is_empty() {
                authors.extend(me);
            }
            o.insert("welcome_message".into(), json!({ "author_ids": authors.iter().map(u64::to_string).collect::<Vec<_>>(), "message": message }));
        } else if self.had_message {
            // Message vidé : retiré. Jamais envoyé quand il n'y en avait pas.
            o.insert("welcome_message".into(), Value::Null);
        }
        o.insert("new_member_actions".into(), self.tasks.iter().map(|e| e.json(true)).collect::<Vec<_>>().into());
        o.insert("resource_channels".into(), self.resources.iter().map(|e| e.json(false)).collect::<Vec<_>>().into());
        Value::Object(o)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeCmd {
    Load { guild_id: u64 },
    /// `body` : le corps JSON de `Guide::body`.
    Save { guild_id: u64, body: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeEvent {
    /// `Ok(None)` : le serveur n'a pas de guide.
    Loaded { guild_id: u64, result: Result<Option<Guide>, Problem> },
    Saved { guild_id: u64, result: Result<(), Refused> },
}

#[derive(Default)]
pub struct Home {
    /// Serveur dont la page est ouverte.
    pub guild: Option<u64>,
    pub guide: Remote<Option<Guide>>,
    /// L'enregistrement est en cours d'envoi.
    pub saving: bool,
    /// Le guide vient d'être enregistré (lu une fois par la page).
    saved: bool,
    pub refused: Option<Refused>,
}

impl Home {
    pub fn clear(&mut self) {
        *self = Home::default();
    }
}

impl Store {
    /// Ouverture de la page « Guide du serveur » : le guide est lu à chaque fois.
    pub fn home_open(&mut self, guild_id: u64) {
        self.home = Home { guild: Some(guild_id), guide: Remote::Loading, ..Home::default() };
        self.push_command(Cmd::Home(HomeCmd::Load { guild_id }));
    }

    /// Puis-je modifier le guide ? (MANAGE_GUILD, source.)
    pub fn can_edit_home(&self, guild_id: u64) -> bool {
        self.guild_can(guild_id, super::perms::Permissions::MANAGE_GUILD)
    }

    /// « Enregistrer » : un envoi à la fois, tailles de la source respectées, droit requis.
    pub fn home_save(&mut self, guide: &Guide) -> bool {
        let Some(guild_id) = self.home.guild else { return false };
        if self.home.saving || !matches!(self.home.guide, Remote::Ready(_)) || !self.can_edit_home(guild_id) || !guide.valid() {
            return false;
        }
        let body = guide.body(self.me.as_ref().map(|m| m.id)).to_string();
        self.home.saving = true;
        self.home.saved = false;
        self.home.refused = None;
        self.push_command(Cmd::Home(HomeCmd::Save { guild_id, body }));
        true
    }

    /// Le guide a-t-il été enregistré depuis le dernier appel ? (Une seule fois par enregistrement.)
    pub fn home_take_saved(&mut self) -> bool {
        std::mem::take(&mut self.home.saved)
    }

    pub(super) fn apply_home(&mut self, e: HomeEvent) {
        let h = &mut self.home;
        match e {
            // Réponse pour une page fermée ou rouverte sur un autre serveur : ignorée.
            HomeEvent::Loaded { guild_id, .. } | HomeEvent::Saved { guild_id, .. } if h.guild != Some(guild_id) => {}
            HomeEvent::Loaded { result, .. } => h.guide = result.map_or_else(Remote::Failed, Remote::Ready),
            HomeEvent::Saved { result, .. } => {
                h.saving = false;
                match result {
                    // Le guide est relu juste après : en attendant, l'ancien ne s'affiche pas.
                    Ok(()) => {
                        h.saved = true;
                        h.guide = Remote::Loading;
                    }
                    Err(r) => h.refused = Some(r),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Event;

    fn entry(channel_id: u64, title: &str, description: &str) -> Entry {
        Entry { channel_id, title: title.into(), description: description.into(), chat: false, raw: r#"{"emoji_name":"x","icon":"i","inconnu":1}"#.into() }
    }

    fn guide() -> Guide {
        Guide { enabled: true, authors: vec![7], had_message: true, message: "  Bienvenue !  ".into(), tasks: vec![entry(11, "Se présenter", "Dire bonjour")], resources: vec![entry(12, "Règles", "")] }
    }

    #[test]
    fn body_rewrites_edited_keys_and_keeps_the_others() {
        let mut g = guide();
        g.tasks[0].chat = true;
        let b = g.body(Some(1));
        assert_eq!(b["enabled"], true);
        assert_eq!(b["welcome_message"], json!({ "author_ids": ["7"], "message": "Bienvenue !" }));
        assert_eq!(b["new_member_actions"][0], json!({ "channel_id": "11", "title": "Se présenter", "description": "Dire bonjour", "action_type": 1, "emoji_name": "x", "icon": "i", "inconnu": 1 }));
        assert_eq!(b["resource_channels"][0], json!({ "channel_id": "12", "title": "Règles", "emoji_name": "x", "icon": "i", "inconnu": 1 }));
        // Message neuf : signé par le compte ; vidé : retiré ; absent et vide : pas envoyé.
        g.authors.clear();
        assert_eq!(g.body(Some(1))["welcome_message"]["author_ids"], json!(["1"]));
        g.message = "  ".into();
        assert_eq!(g.body(Some(1))["welcome_message"], Value::Null);
        g.had_message = false;
        assert!(g.body(Some(1)).get("welcome_message").is_none());
    }

    #[test]
    fn sizes_follow_the_source() {
        assert!(guide().valid());
        let mut g = guide();
        g.message = "a".repeat(MESSAGE_MAX + 1);
        assert!(!g.valid());
        let mut g = guide();
        g.tasks[0].description.clear();
        assert!(!g.valid(), "une tâche a une précision");
        g.tasks[0].description = "a".repeat(DESCRIPTION_MAX + 1);
        assert!(!g.valid());
        let mut g = guide();
        g.resources[0].title = "x".repeat(TITLE_MAX + 1);
        assert!(!g.valid());
        let mut g = guide();
        g.resources[0].channel_id = 0;
        assert!(!g.valid(), "salon à choisir");
        let mut g = guide();
        g.tasks = vec![entry(1, "a", "b"); TASKS_MAX + 1];
        assert!(!g.valid());
        let mut g = guide();
        g.resources = vec![entry(1, "a", ""); RESOURCES_MAX + 1];
        assert!(!g.valid());
    }

    fn store_with(perms: crate::state::Permissions) -> Store {
        use crate::state::model::{Guild, Member, Role, User};
        let mut s = Store::new();
        let mut g = Guild::new(9, "g".into(), Vec::new());
        g.owner_id = Some(999);
        g.roles = vec![
            Role { id: 9, name: "@everyone".into(), color: 0, position: 0, permissions: crate::state::Permissions::VIEW_CHANNEL, mentionable: false },
            Role { id: 50, name: "r".into(), color: 0, position: 1, permissions: perms, mentionable: false },
        ];
        g.me = Some(Member { roles: vec![50], ..Default::default() });
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds: vec![g], dms: Vec::new() });
        s
    }

    #[test]
    fn the_guide_is_saved_once_and_only_with_manage_guild() {
        let mut s = store_with(crate::state::Permissions::MANAGE_GUILD);
        assert!(!s.home_save(&guide()), "page fermée");
        s.home_open(9);
        assert_eq!(s.take_commands(), vec![Cmd::Home(HomeCmd::Load { guild_id: 9 })]);
        assert!(!s.home_save(&guide()), "pas encore lu");
        s.apply(Event::Home(HomeEvent::Loaded { guild_id: 8, result: Err(Problem::Forbidden) }));
        assert_eq!(s.home.guide, Remote::Loading, "réponse d'un autre serveur ignorée");
        s.apply(Event::Home(HomeEvent::Loaded { guild_id: 9, result: Ok(Some(guide())) }));
        let mut bad = guide();
        bad.message = "a".repeat(MESSAGE_MAX + 1);
        assert!(!s.home_save(&bad), "trop long");
        assert!(s.home_save(&guide()));
        assert!(!s.home_save(&guide()), "un envoi à la fois");
        let cmds = s.take_commands();
        let [Cmd::Home(HomeCmd::Save { guild_id: 9, body })] = cmds.as_slice() else { panic!("envoi attendu : {cmds:?}") };
        let v: Value = serde_json::from_str(body).unwrap_or_default();
        assert_eq!((v["enabled"].as_bool(), v["new_member_actions"].as_array().map(Vec::len), v["resource_channels"].as_array().map(Vec::len)), (Some(true), Some(1), Some(1)));
        // Refus : le motif est gardé, un nouvel essai est permis ; succès : la page le sait une fois.
        s.apply(Event::Home(HomeEvent::Saved { guild_id: 9, result: Err(Refused::Captcha) }));
        assert_eq!((s.home.saving, s.home.refused.clone(), s.home_take_saved()), (false, Some(Refused::Captcha), false));
        assert!(s.home_save(&guide()));
        s.apply(Event::Home(HomeEvent::Saved { guild_id: 9, result: Ok(()) }));
        assert!(s.home_take_saved() && !s.home_take_saved());
        // Sans « Gérer le serveur » : rien ne part.
        let mut other = store_with(crate::state::Permissions::KICK_MEMBERS);
        other.home_open(9);
        other.apply(Event::Home(HomeEvent::Loaded { guild_id: 9, result: Ok(Some(guide())) }));
        other.take_commands();
        assert!(!other.home_save(&guide()) && other.take_commands().is_empty());
    }
}
