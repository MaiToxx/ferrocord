//! Lecture d'un code cadeau (lot L47).
//!
//! Source : docs.discord.food, resources/entitlement, « Get Gift Code »
//! (`GET /entitlements/gift-codes/{code}`) et « Gift Code Object ». Lecture
//! seule : le code n'est jamais « utilisé » (`…/redeem`) par Ferrocord.

use super::ratelimit::Route;
use super::raw::{de_lenient, Item};
use super::rest::{api, ApiError, Ctx};
use crate::state::gifts::{valid_code, Gift, GiftCmd, GiftEvent};
use crate::state::{Event, Problem};
use reqwest::Method;
use serde::Deserialize;
use std::{sync::Arc, time::Duration};

const MAX_WAIT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct RawNamed {
    #[serde(default, deserialize_with = "de_lenient")]
    name: Option<String>,
}

#[derive(Deserialize)]
struct RawListing {
    #[serde(default, deserialize_with = "de_lenient")]
    sku: Option<RawNamed>,
}

#[derive(Deserialize)]
struct RawUser {
    #[serde(default, deserialize_with = "de_lenient")]
    username: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    global_name: Option<String>,
}

#[derive(Deserialize)]
struct RawGift {
    #[serde(default, deserialize_with = "de_lenient")]
    store_listing: Option<RawListing>,
    #[serde(default, deserialize_with = "de_lenient")]
    subscription_plan: Option<RawNamed>,
    #[serde(default, deserialize_with = "de_lenient")]
    user: Option<RawUser>,
    #[serde(default, deserialize_with = "de_lenient")]
    uses: Option<u64>,
    #[serde(default, deserialize_with = "de_lenient")]
    max_uses: Option<u64>,
    #[serde(default, deserialize_with = "de_lenient")]
    expires_at: Option<String>,
    #[serde(default, deserialize_with = "de_lenient")]
    redeemed: Option<bool>,
}

/// Texte venu de Discord : sans caractères de contrôle, borné.
fn clean(s: Option<&str>) -> String {
    s.map(str::trim).unwrap_or_default().chars().filter(|c| !c.is_control()).take(100).collect()
}

/// « Gift Code Object » ; `None` : pas un objet.
pub fn decode_gift(body: &str) -> Option<Gift> {
    // Un objet, rien d'autre (serde lirait aussi un tableau comme une structure).
    if !body.trim_start().starts_with('{') {
        return None;
    }
    let raw: Item<RawGift> = serde_json::from_str(body).ok()?;
    let g = raw.0?;
    let sku = g.store_listing.as_ref().and_then(|l| l.sku.as_ref()).and_then(|s| s.name.as_deref());
    let plan = g.subscription_plan.as_ref().and_then(|p| p.name.as_deref());
    let from = g.user.as_ref().and_then(|u| u.global_name.as_deref().filter(|n| !n.trim().is_empty()).or(u.username.as_deref()));
    Some(Gift {
        name: clean(sku.filter(|n| !n.trim().is_empty()).or(plan)),
        from: clean(from),
        uses: g.uses.unwrap_or(0),
        max_uses: g.max_uses.unwrap_or(0),
        expires_ms: super::quests::iso_ms(g.expires_at.as_deref()),
        redeemed: g.redeemed == Some(true),
    })
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: GiftCmd) {
    let GiftCmd::Lookup(code) = cmd;
    let done = |code: String, result| Event::Gift(GiftEvent::Looked { code, result });
    // Garde de dernier recours : le code entre dans le chemin de la requête.
    if ctx.is_bot() || !valid_code(&code) {
        ctx.out.send(done(code, Err(Problem::Forbidden)));
        return;
    }
    let url = format!("{}/entitlements/gift-codes/{code}?with_application=false&with_subscription_plan=true", ctx.api_root);
    let route = Route { template: "GET /entitlements/gift-codes/{code}", major: 0 };
    let ev = match api(&ctx, route, Method::GET, &url, None, MAX_WAIT, std::future::pending()).await {
        Ok(body) => match decode_gift(&body) {
            Some(g) => done(code, Ok(g)),
            None => done(code, Err(Problem::Api(String::new()))),
        },
        // Code inconnu ou expiré.
        Err(ApiError::NotFound(_)) => done(code, Err(Problem::Http(404))),
        // Captcha : on s'arrête là, comme pour un refus.
        Err(ApiError::Captcha) => done(code, Err(Problem::Forbidden)),
        Err(e) => e.into_event(|p| done(code, Err(p))),
    };
    ctx.out.send(ev);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gift_code_object_is_read_with_its_name_state_and_sender() {
        let body = r#"{"code":"AbC123","uses":0,"max_uses":1,"redeemed":false,"expires_at":"2099-01-01T00:00:00.000000+00:00",
            "store_listing":{"sku":{"name":"Offre fictive\u0007"}},"user":{"username":"alice","global_name":"Alice"},"inconnu":[1,2]}"#;
        let g = decode_gift(body).unwrap();
        assert_eq!((g.name.as_str(), g.from.as_str(), g.uses, g.max_uses, g.redeemed), ("Offre fictive", "Alice", 0, 1, false));
        assert!(g.expires_ms.is_some_and(|e| e > 4_000_000_000_000), "date lue");
    }

    #[test]
    fn missing_or_odd_fields_do_not_refuse_the_card() {
        let g = decode_gift(r#"{"subscription_plan":{"name":"Plan fictif"},"uses":"x","redeemed":true,"user":{"username":"bob"}}"#).unwrap();
        assert_eq!((g.name.as_str(), g.from.as_str(), g.uses, g.redeemed, g.expires_ms), ("Plan fictif", "bob", 0, true, None));
        assert_eq!(decode_gift("{}").unwrap(), Gift::default());
        assert!(decode_gift("[1]").is_none() && decode_gift("pas du json").is_none());
    }
}
