//! Choix du tag de serveur (lot ND) : `PUT /users/@me/clan`.
//!
//! Source : docs.discord.food, resources/user, « Set Guild Identity » :
//! `identity_guild_id` (identifiant ou nul) et `identity_enabled`. La
//! réponse (un objet `user`) n'est pas lue : le magasin connaît déjà le tag
//! du serveur choisi. Captcha : l'action s'arrête là.
//!
//! Tag du serveur lui-même (MANAGE_GUILD) : `PATCH /guilds/{id}/profile`, corps
//! `{ "tag": "<2 à 4 caractères>" }` ou `{ "tag": null }` pour le retirer
//! (docs.discord.food, resources/discovery, « Modify Guild Profile » : 2 à 4 caractères, fonction
//! `GUILD_TAGS` du serveur). Le badge et ses couleurs ne sont pas modifiés ici ; la source marque
//! `badge` comme non facultatif et son identifiant n'est pas connu du client : le corps ne l'envoie pas. La réponse n'est pas lue ; jeu synthétique
//! `tests/fixtures/rest_guild_profile_tag.json` (forme de l'objet renvoyé).

use super::ratelimit::Route;
use super::rest::{api, Ctx};
use super::Event;
use crate::state::quests::Refused;
use crate::state::tags::{Slot, StyleEdit, TagCmd, TagEvent};
use crate::state::Problem;
use reqwest::Method;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

const MAX_WAIT: Duration = Duration::from_secs(10);

/// Corps de la requête : un serveur choisi, ou plus aucun tag.
pub(super) fn body(guild: Option<u64>) -> Value {
    json!({ "identity_guild_id": guild.map(|g| g.to_string()), "identity_enabled": guild.is_some() })
}

/// Corps de `PATCH /guilds/{id}/profile` : le tag, ou nul pour le retirer.
pub(super) fn guild_body(tag: Option<&str>) -> Value {
    json!({ "tag": tag })
}

/// Tag lu dans la réponse de `PATCH /guilds/{id}/profile` (`tag` : texte ou nul). `None` : réponse
/// illisible (pas un objet, pas de `tag`, ou un type inattendu).
pub(super) fn read_guild_tag(body: &str) -> Option<Option<String>> {
    let v: Value = serde_json::from_str(body).ok()?;
    match v.as_object()?.get("tag")? {
        Value::Null => Some(None),
        Value::String(s) => Some(crate::state::cosmetics::GuildTag::new(0, s.trim(), None).map(|t| t.text().to_owned())),
        _ => None,
    }
}

/// Corps de `PATCH /users/@me` pour une parure : son produit, ou nul pour la retirer
/// (docs.discord.food, « Modify Current User » ; aucun mot de passe n'est demandé pour ces champs).
pub(super) fn wear_body(slot: Slot, sku: Option<u64>) -> Value {
    let key = match slot {
        Slot::Decoration => "avatar_decoration_sku_id",
        Slot::Nameplate => "nameplate_sku_id",
    };
    json!({ key: sku.map(|s| s.to_string()) })
}

/// Corps de `PATCH /users/@me` pour le style du nom (docs.discord.food,
/// « Modify Current User » : trois champs annulables ; nuls : style retiré).
pub(super) fn style_body(style: Option<&StyleEdit>) -> Value {
    match style {
        Some(s) => json!({ "display_name_font_id": s.font_id, "display_name_effect_id": s.effect_id, "display_name_colors": s.colors.iter().take(2).collect::<Vec<_>>() }),
        None => json!({ "display_name_font_id": null, "display_name_effect_id": null, "display_name_colors": null }),
    }
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: TagCmd) {
    type Done = Box<dyn Fn(Result<(), Refused>) -> Event + Send>;
    let guild_set = if let TagCmd::Guild { guild, tag } = &cmd { Some((*guild, tag.clone())) } else { None };
    let major = guild_set.as_ref().map_or(0, |(g, _)| *g);
    let (done, route, method, path, body): (Done, _, _, String, _) = match cmd {
        TagCmd::Set { guild } => (Box::new(move |result| Event::Tags(TagEvent::Set { guild, result })), "PUT /users/@me/clan", Method::PUT, "/users/@me/clan".into(), body(guild)),
        TagCmd::Wear { slot, sku } => (Box::new(move |result| Event::Tags(TagEvent::Worn { slot, sku, result })), "PATCH /users/@me", Method::PATCH, "/users/@me".into(), wear_body(slot, sku)),
        TagCmd::Style { style } => {
            let body = style_body(style.as_ref());
            (Box::new(move |result| Event::Tags(TagEvent::Styled { style: style.clone(), result })), "PATCH /users/@me", Method::PATCH, "/users/@me".into(), body)
        }
        TagCmd::Guild { guild, tag } => {
            let body = guild_body(tag.as_deref());
            (Box::new(move |result| Event::Tags(TagEvent::GuildSet { guild, tag: tag.clone(), result })), "PATCH /guilds/{}/profile", Method::PATCH, format!("/guilds/{guild}/profile"), body)
        }
    };
    if ctx.is_bot() {
        ctx.out.send(done(Err(Refused::Other(Problem::Forbidden))));
        return;
    }
    let url = format!("{}{path}", ctx.api_root);
    let route = Route { template: route, major };
    let ev = match api(&ctx, route, method, &url, Some(body), MAX_WAIT, std::future::pending()).await {
        // Tag du serveur : celui que Discord renvoie fait foi ; réponse illisible, celui qui est parti.
        Ok(body) => match guild_set {
            Some((guild, sent)) => Event::Tags(TagEvent::GuildSet { guild, tag: read_guild_tag(&body).unwrap_or(sent), result: Ok(()) }),
            None => done(Ok(())),
        },
        Err(e) => match super::quests::refused(e) {
            Ok(r) => done(Err(r)),
            Err(fatal) => *fatal,
        },
    };
    ctx.out.send(ev);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_names_the_guild_or_clears_the_tag() {
        assert_eq!(body(Some(9)), json!({ "identity_guild_id": "9", "identity_enabled": true }));
        assert_eq!(body(None), json!({ "identity_guild_id": null, "identity_enabled": false }));
        assert_eq!(guild_body(Some("RUST")), json!({ "tag": "RUST" }));
        assert_eq!(guild_body(None), json!({ "tag": null }));
        let fixture = include_str!("../../tests/fixtures/rest_guild_profile_tag.json");
        assert_eq!(read_guild_tag(fixture), Some(Some("RUST".to_owned())));
        assert_eq!(read_guild_tag(r#"{"tag":null}"#), Some(None));
        assert_eq!(read_guild_tag(r#"{"tag":"TROP LONG"}"#), Some(None), "tag illisible : pas de tag");
        assert_eq!((read_guild_tag("[]"), read_guild_tag("{}"), read_guild_tag(r#"{"tag":3}"#)), (None, None, None));
        assert_eq!(wear_body(Slot::Decoration, Some(7)), json!({ "avatar_decoration_sku_id": "7" }));
        assert_eq!(wear_body(Slot::Nameplate, None), json!({ "nameplate_sku_id": null }));
        let style = StyleEdit { font_id: 11, effect_id: 2, colors: vec![0xff0000, 0x0000ff, 0x00ff00] };
        assert_eq!(style_body(Some(&style)), json!({ "display_name_font_id": 11, "display_name_effect_id": 2, "display_name_colors": [0xff0000, 0x0000ff] }), "deux couleurs au plus");
        assert_eq!(style_body(None), json!({ "display_name_font_id": null, "display_name_effect_id": null, "display_name_colors": null }));
    }
}
