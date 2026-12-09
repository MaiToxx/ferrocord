//! Profil public d'un serveur (lot L117) : `GET /guilds/{id}/profile`, la route que le client
//! appelle pour la carte d'un tag de serveur (non documentée officiellement). Une demande par
//! clic sur un tag (la limite d'une route sans serveur connu : `major` à 0), délai de 10 s,
//! réponse refusée au-delà de 64 Kio ; on ne lit que le nom, l'icône, le tag, son badge et les
//! deux nombres. Jeu d'essai synthétique écrit dans les essais.

use super::ratelimit::Route;
use super::raw::de_lenient;
use super::rest::{api, ApiError, Ctx};
use crate::state::cosmetics::GuildTag;
use crate::state::guild_profile::{GuildProfile, GuildProfileCmd, GuildProfileEvent, MAX_WIRE};
use crate::state::model::ImageHash;
use crate::state::{Event, Problem};
use reqwest::Method;
use serde::Deserialize;
use std::{sync::Arc, time::Duration};

const MAX_WAIT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct Raw {
    #[serde(default, deserialize_with = "de_lenient")]
    name: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    icon_hash: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    tag: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    badge_hash: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    member_count: Option<u64>,
    #[serde(default, deserialize_with = "de_lenient")]
    online_count: Option<u64>,
}

/// Profil lu dans `body` ; `None` si la réponse dépasse 64 Kio, n'est pas un objet ou n'a pas de nom.
pub fn decode_guild_profile(guild: u64, body: &str) -> Option<GuildProfile> {
    if body.len() > MAX_WIRE {
        return None;
    }
    let raw: Raw = serde_json::from_str(body).ok()?;
    let name: String = raw.name.as_deref().unwrap_or_default().trim().chars().filter(|c| !c.is_control()).take(100).collect();
    if name.is_empty() {
        return None;
    }
    let badge = raw.badge_hash.as_deref().and_then(ImageHash::parse);
    Some(GuildProfile {
        name,
        icon: raw.icon_hash.as_deref().and_then(ImageHash::parse),
        tag: raw.tag.as_deref().and_then(|t| GuildTag::new(guild, t, badge)),
        members: raw.member_count.unwrap_or(0),
        online: raw.online_count.unwrap_or(0),
    })
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: GuildProfileCmd) {
    let GuildProfileCmd::Get { guild } = cmd;
    let done = |result| Event::GuildProfile(GuildProfileEvent::Got { guild, result });
    let ev = if ctx.is_bot() {
        done(Err(Problem::Forbidden))
    } else {
        let url = format!("{}/guilds/{guild}/profile", ctx.api_root);
        match api(&ctx, Route { template: "GET /guilds/{}/profile", major: 0 }, Method::GET, &url, None, MAX_WAIT, std::future::pending()).await {
            Ok(body) => match decode_guild_profile(guild, &body) {
                Some(p) => done(Ok(p)),
                None => done(Err(Problem::Api(String::new()))),
            },
            // Captcha : on s'arrête là, comme pour un refus.
            Err(ApiError::Captcha) => done(Err(Problem::Forbidden)),
            Err(e) => e.into_event(|p| done(Err(p))),
        }
    };
    ctx.out.send(ev);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "a11ce0000000000000000000000000b1";

    #[test]
    fn the_example_is_read() {
        let body = format!(r#"{{"id":"1000000000000000901","name":"Jardin Fictif","icon_hash":"{HASH}","tag":"JARD","badge_hash":"{HASH}","member_count":1284,"online_count":93,"description":"ignorée","traits":[]}}"#);
        let p = decode_guild_profile(1000000000000000901, &body).unwrap_or_else(|| panic!("profil attendu"));
        assert_eq!((p.name.as_str(), p.members, p.online), ("Jardin Fictif", 1284, 93));
        assert_eq!(p.icon, ImageHash::parse(HASH));
        let tag = p.tag.unwrap_or_else(|| panic!("tag attendu"));
        assert_eq!((tag.text(), tag.guild_id, tag.badge), ("JARD", 1000000000000000901, ImageHash::parse(HASH)));
    }

    #[test]
    fn bad_or_partial_answers_are_handled() {
        assert_eq!(decode_guild_profile(1, "[]"), None);
        assert_eq!(decode_guild_profile(1, "{}"), None, "sans nom : rien à montrer");
        let p = decode_guild_profile(1, r#"{"name":"Sans tag","tag":"TROPLONG","icon_hash":"zz","member_count":"beaucoup"}"#).unwrap_or_else(|| panic!("profil attendu"));
        assert_eq!((p.tag, p.icon, p.members, p.online), (None, None, 0, 0));
    }

    #[test]
    fn an_answer_over_64_kib_is_refused() {
        let body = format!(r#"{{"name":"Gros","description":"{}"}}"#, "x".repeat(70 * 1024));
        assert!(body.len() > MAX_WIRE);
        assert_eq!(decode_guild_profile(1, &body), None);
        let small = format!(r#"{{"name":"Petit","description":"{}"}}"#, "x".repeat(1024));
        assert!(decode_guild_profile(1, &small).is_some());
    }
}
