//! Images Rich Presence données par adresse : Discord les met en proxy et
//! rend un chemin `mp:` que l'op 3 sait porter. Ferrocord ne télécharge
//! JAMAIS l'adresse d'un client RPC : elle part à Discord seulement, dans le
//! corps de la requête.
//!
//! Requête réservée aux comptes utilisateur, non documentée par Discord ;
//! `POST /applications/{application}/external-assets`, corps
//! `{ "urls": [..] }` (deux adresses au plus), réponse
//! `[{ "url": .., "external_asset_path": .. }]`.
//!
//! Adapté de Serein (crates/discord-api/src/external_assets.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use super::ratelimit::Route;
use super::rest::{api, Ctx};
use crate::state::activity::ActivityEvent;
use crate::state::rpc::MAX_EXTERNAL_URLS;
use crate::state::Event;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// Réponse plus longue : refusée (octets).
const MAX_RESPONSE: usize = 8 << 10;
const MAX_WAIT: Duration = Duration::from_secs(10);

/// Chemins rendus pour les adresses demandées, dans l'ordre : `None` pour
/// une adresse absente de la réponse, sans chemin, ou une réponse illisible
/// ou trop longue.
pub(super) fn decode(body: &str, urls: &[String]) -> Vec<(String, Option<String>)> {
    let list: Option<Vec<Value>> = (body.len() <= MAX_RESPONSE).then(|| serde_json::from_str(body).ok()).flatten();
    urls.iter()
        .map(|u| {
            let path = list.as_ref().and_then(|l| l.iter().find(|i| i["url"].as_str() == Some(u.as_str()))).and_then(|i| i["external_asset_path"].as_str()).map(str::to_string);
            (u.clone(), path)
        })
        .collect()
}

/// Une requête, par le limiteur ; échec (réseau, refus, compte bot) : images
/// retirées, rien de plus.
pub(super) async fn resolve(ctx: Arc<Ctx>, app_id: u64, mut urls: Vec<String>) {
    urls.truncate(MAX_EXTERNAL_URLS);
    let results = if ctx.is_bot() || urls.is_empty() {
        decode("", &urls)
    } else {
        let url = format!("{}/applications/{app_id}/external-assets", ctx.api_root);
        let route = Route { template: "POST /applications/{}/external-assets", major: 0 };
        match api(&ctx, route, reqwest::Method::POST, &url, Some(json!({ "urls": urls })), MAX_WAIT, std::future::pending()).await {
            Ok(body) => decode(&body, &urls),
            Err(_) => decode("", &urls),
        }
    };
    ctx.out.send(Event::Activity(ActivityEvent::External { app_id, results }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls() -> Vec<String> {
        vec!["https://exemple.invalid/a.png".into(), "https://exemple.invalid/b.png".into()]
    }

    #[test]
    fn paths_follow_the_requested_urls() {
        let body = r#"[{"url":"https://exemple.invalid/b.png","external_asset_path":"external/zz/https/exemple.invalid/b.png"},{"url":"https://autre.invalid/x.png","external_asset_path":"external/yy"}]"#;
        let r = decode(body, &urls());
        assert_eq!(r[0], ("https://exemple.invalid/a.png".to_string(), None), "absente de la réponse");
        assert_eq!(r[1].1.as_deref(), Some("external/zz/https/exemple.invalid/b.png"));
    }

    #[test]
    fn long_or_unreadable_responses_remove_the_images() {
        let long = format!("[{{\"url\":\"https://exemple.invalid/a.png\",\"external_asset_path\":\"{}\"}}]", "x".repeat(MAX_RESPONSE));
        for body in [long.as_str(), "pas du json", "{\"url\":1}", ""] {
            assert!(decode(body, &urls()).iter().all(|(_, p)| p.is_none()), "{}", &body[..body.len().min(20)]);
        }
    }
}
