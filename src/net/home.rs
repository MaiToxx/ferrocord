//! Guide du serveur (lot L45) : « Get Guild New Member Welcome » et « Modify
//! Guild New Member Welcome » (`GET` et `PATCH /guilds/{id}/new-member-welcome`).
//!
//! Source : docs.discord.food, resources/guild (« Guild Home Settings »). Le
//! corps de `PATCH` est construit par `state::home::Guide::body` : `{ enabled,
//! welcome_message?, new_member_actions, resource_channels }`. La réponse du
//! `PATCH` n'est pas prise telle quelle : le guide est relu (`GET`) après chaque
//! enregistrement. Jeu d'essai synthétique : `tests/fixtures/nd/rest_new_member_welcome.json`.

use super::ratelimit::Route;
use super::rest::{api, ApiError, Ctx};
use crate::state::home::{Entry, Guide, HomeCmd, HomeEvent, DESCRIPTION_MAX, MESSAGE_MAX, RESOURCES_MAX, TASKS_MAX, TITLE_MAX};
use crate::state::quests::Refused;
use crate::state::{Event, Problem};
use reqwest::Method;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

const MAX_WAIT: Duration = Duration::from_secs(10);

fn text(v: &Value, max: usize) -> String {
    v.as_str().map(str::trim).unwrap_or_default().chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
}

fn id(v: &Value) -> Option<u64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64())
}

fn entries(v: &Value, task: bool, max: usize) -> Option<Vec<Entry>> {
    let Some(list) = v.as_array() else { return Some(Vec::new()) };
    if list.len() > max {
        return None;
    }
    // Un objet illisible rendrait l'envoi incomplet : le guide entier est refusé.
    list.iter()
        .map(|e| {
            Some(Entry {
                channel_id: id(&e["channel_id"])?,
                title: text(&e["title"], TITLE_MAX),
                description: if task { text(&e["description"], DESCRIPTION_MAX) } else { String::new() },
                chat: task && e["action_type"].as_u64() == Some(1),
                raw: Value::Object(e.as_object()?.clone()).to_string(),
            })
        })
        .collect()
}

/// « Guild New Member Welcome Object ». `Some(None)` : pas de guide ;
/// `None` : forme inattendue.
pub fn decode_new_member_welcome(body: &str) -> Option<Option<Guide>> {
    if body.trim().is_empty() {
        return Some(None);
    }
    let v: Value = serde_json::from_str(body).ok()?;
    if v.is_null() {
        return Some(None);
    }
    let o = v.as_object()?;
    let m = &o.get("welcome_message").cloned().unwrap_or(Value::Null);
    let message = text(&m["message"], MESSAGE_MAX);
    Some(Some(Guide {
        enabled: o.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        authors: m["author_ids"].as_array().into_iter().flatten().filter_map(id).take(8).collect(),
        had_message: !message.is_empty(),
        message,
        tasks: entries(o.get("new_member_actions").unwrap_or(&Value::Null), true, TASKS_MAX)?,
        resources: entries(o.get("resource_channels").unwrap_or(&Value::Null), false, RESOURCES_MAX)?,
    }))
}

fn problem(r: Refused) -> Problem {
    match r {
        // Captcha sur une lecture : on s'arrête là, comme pour un refus.
        Refused::Captcha => Problem::Forbidden,
        Refused::Other(p) => p,
    }
}

async fn load(ctx: &Ctx, guild_id: u64) -> Event {
    let done = |result| Event::Home(HomeEvent::Loaded { guild_id, result });
    let url = format!("{}/guilds/{guild_id}/new-member-welcome", ctx.api_root);
    match api(ctx, Route { template: "GET /guilds/{}/new-member-welcome", major: guild_id }, Method::GET, &url, None, MAX_WAIT, std::future::pending()).await {
        Ok(body) => match decode_new_member_welcome(&body) {
            Some(g) => done(Ok(g)),
            None => done(Err(Problem::Api(String::new()))),
        },
        // Pas de guide sur ce serveur.
        Err(ApiError::NotFound(_)) => done(Ok(None)),
        Err(e) => match super::quests::refused(e) {
            Ok(r) => done(Err(problem(r))),
            Err(fatal) => *fatal,
        },
    }
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: HomeCmd) {
    let bot = ctx.is_bot();
    let ev = match cmd {
        HomeCmd::Load { guild_id } if bot => Event::Home(HomeEvent::Loaded { guild_id, result: Err(Problem::Forbidden) }),
        HomeCmd::Load { guild_id } => load(&ctx, guild_id).await,
        HomeCmd::Save { guild_id, body } => {
            let done = |result| Event::Home(HomeEvent::Saved { guild_id, result });
            match serde_json::from_str::<Value>(&body) {
                _ if bot => done(Err(Refused::Other(Problem::Forbidden))),
                Err(_) => done(Err(Refused::Other(Problem::Api(String::new())))),
                Ok(body) => {
                    let url = format!("{}/guilds/{guild_id}/new-member-welcome", ctx.api_root);
                    match api(&ctx, Route { template: "PATCH /guilds/{}/new-member-welcome", major: guild_id }, Method::PATCH, &url, Some(body), MAX_WAIT, std::future::pending()).await {
                        Ok(_) => {
                            // Le guide est relu : l'affichage vient de Discord, pas de ce qui a été envoyé.
                            ctx.out.send(done(Ok(())));
                            load(&ctx, guild_id).await
                        }
                        Err(e) => match super::quests::refused(e) {
                            Ok(r) => done(Err(r)),
                            Err(fatal) => *fatal,
                        },
                    }
                }
            }
        }
    };
    ctx.out.send(ev);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Guide {
        decode_new_member_welcome(include_str!("../../tests/fixtures/nd/rest_new_member_welcome.json")).flatten().unwrap_or_else(|| panic!("guide attendu"))
    }

    #[test]
    fn fixture_is_read_in_full() {
        let g = fixture();
        assert!(g.enabled && g.had_message);
        assert_eq!(g.authors, vec![1_000_000_000_000_000_001]);
        assert_eq!(g.message, "Bienvenue dans l'atelier imaginaire !\nCommence par les tâches ci-dessous.");
        assert_eq!(g.tasks.iter().map(|t| (t.channel_id, t.title.as_str(), t.chat)).collect::<Vec<_>>(), vec![(3_000_000_000_000_000_011, "Dis bonjour", true), (3_000_000_000_000_000_013, "Lis les annonces", false)]);
        assert_eq!(g.tasks[0].description, "Présente-toi en une phrase.");
        assert_eq!(g.resources.iter().map(|r| (r.channel_id, r.title.as_str())).collect::<Vec<_>>(), vec![(3_000_000_000_000_000_013, "Règles du serveur"), (3_000_000_000_000_000_012, "Idées et projets")]);
        assert!(g.valid());
    }

    #[test]
    fn what_is_read_is_written_back_unchanged() {
        // Lecture -> corps : mêmes objets, clés inconnues comprises, ids en texte.
        let g = fixture();
        let sent = g.body(None);
        let read: Value = serde_json::from_str(include_str!("../../tests/fixtures/nd/rest_new_member_welcome.json")).unwrap_or_default();
        assert_eq!(sent["enabled"], read["enabled"]);
        assert_eq!(sent["welcome_message"], read["welcome_message"]);
        assert_eq!(sent["new_member_actions"], read["new_member_actions"]);
        assert_eq!(sent["resource_channels"], read["resource_channels"]);
        // Édité : seuls les champs modifiés changent.
        let mut e = g.clone();
        e.enabled = false;
        e.tasks.remove(1);
        e.resources[1].title = "Projets".into();
        let b = e.body(None);
        assert_eq!((b["enabled"].as_bool(), b["new_member_actions"].as_array().map(Vec::len)), (Some(false), Some(1)));
        assert_eq!(b["resource_channels"][1], json!({ "channel_id": "3000000000000000012", "title": "Projets", "emoji_id": null, "emoji_name": "💡", "icon": null }));
    }

    #[test]
    fn odd_answers_are_told_apart() {
        assert_eq!(decode_new_member_welcome(""), Some(None));
        assert_eq!(decode_new_member_welcome("null"), Some(None));
        assert_eq!(decode_new_member_welcome("[]"), None);
        assert_eq!(decode_new_member_welcome("x"), None);
        // Un guide sans rien : lisible, désactivé, sans message.
        let g = decode_new_member_welcome("{}").flatten().unwrap_or_default();
        assert!(!g.enabled && !g.had_message && g.tasks.is_empty() && g.resources.is_empty());
        // Objet sans salon, ou liste trop longue : forme refusée.
        assert_eq!(decode_new_member_welcome(r#"{"new_member_actions":[{"title":"x"}]}"#), None);
        let many = vec![json!({ "channel_id": "1", "title": "x" }); RESOURCES_MAX + 1];
        assert_eq!(decode_new_member_welcome(&json!({ "resource_channels": many }).to_string()), None);
    }
}
