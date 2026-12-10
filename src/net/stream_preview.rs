//! Aperçu d'un direct de serveur : `GET /streams/{clé}/preview`, demandé au
//! survol de la carte d'un direct (voir `state::stream`). Route REST
//! ordinaire : mêmes en-têtes, mêmes limites et même mémoire négative que
//! les autres (`net::rest`).
//!
//! L'aperçu de MON direct part dans l'autre sens : `POST /streams/{clé}/preview`
//! avec `{ "thumbnail": "data:image/jpeg;base64,…" }` (voir [`upload`]).
//!
//! La réponse est `{ "url": … }` ; l'adresse n'est gardée que si elle est
//! celle d'une image de ce direct sur le CDN de Discord (voir
//! [`preview_url`]). Sinon, aucune image : la carte reste sans aperçu.

// Validation de l'adresse adaptée de Serein (crates/discord-api/src/lib.rs, stream_preview_url),
// © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.

use super::rest::{api_req, Ctx};
use super::ratelimit::Route;
use crate::state::stream::{parse_key, StreamCmd, StreamEvent};
use crate::state::Event;
use reqwest::Method;
use serde::Deserialize;
use std::sync::Arc;

/// Taille maximale de la réponse acceptée.
pub(super) const MAX_RESPONSE: usize = 4096;
/// Taille maximale de l'adresse reçue.
const MAX_URL: usize = 2048;

/// Adresse de l'image d'aperçu de `key` lue dans la réponse `body`, ou `None`
/// si la réponse est trop grosse, illisible ou si l'adresse sort du cadre : hôte
/// du CDN de Discord, dossier de CETTE clé, empreinte hexadécimale de 16 à
/// 128 caractères (suffixe `.png` et paramètres permis), sans caractère de
/// contrôle ni barre oblique inverse, 2 048 octets au plus.
pub(super) fn preview_url(body: &str, key: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Preview {
        url: String,
    }
    if body.len() > MAX_RESPONSE {
        return None;
    }
    let url = serde_json::from_str::<Preview>(body).ok()?.url;
    let path = [format!("https://cdn.discordapp.com/streams/{key}/"), format!("https://media.discordapp.net/streams/{key}/")].into_iter().find_map(|prefix| url.strip_prefix(&prefix).map(str::to_string))?;
    let hash = path.split_once('?').map_or(path.as_str(), |(p, _)| p);
    let hash = hash.strip_suffix(".png").unwrap_or(hash);
    if url.len() > MAX_URL || url.bytes().any(|b| b.is_ascii_control() || b == b'\\') || !(16..=128).contains(&hash.len()) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(url)
}

pub(super) async fn run(ctx: Arc<Ctx>, cmd: StreamCmd) {
    match cmd {
        StreamCmd::Preview { key } => fetch(ctx, key).await,
        StreamCmd::UploadPreview { key, jpeg } => upload(ctx, key, jpeg).await,
    }
}

/// Corps de l'envoi : `{ "thumbnail": "data:image/jpeg;base64,…" }`.
pub(super) fn upload_body(jpeg: &[u8]) -> serde_json::Value {
    serde_json::json!({ "thumbnail": format!("data:image/jpeg;base64,{}", crate::theme::share::base64_encode(jpeg)) })
}

/// `POST /streams/{clé}/preview` : l'image d'aperçu de MON direct de serveur.
/// Même limiteur que les autres routes ; aucune réponse n'est attendue (un
/// échec n'est dit que dans le journal du partage, le suivant part 5 minutes plus tard).
async fn upload(ctx: Arc<Ctx>, key: String, jpeg: Vec<u8>) {
    let Some(parts) = parse_key(&key).filter(|p| p.guild_id.is_some()) else { return };
    if jpeg.is_empty() || jpeg.len() > crate::state::video::MAX_PREVIEW_JPEG {
        return;
    }
    let route = Route { template: "POST /streams/{}/preview", major: parts.channel_id };
    let target = format!("{}/streams/{key}/preview", ctx.api_root);
    let body = upload_body(&jpeg);
    match api_req(&ctx, route, Method::POST, &target, |rb| rb.json(&body), std::time::Duration::from_secs(20), std::future::pending()).await {
        Ok(_) => crate::sharelog::line(format_args!("aperçu du direct envoyé ({} octets)", jpeg.len())),
        Err(_) => crate::sharelog::line(format_args!("aperçu du direct : envoi refusé ou sans réponse")),
    }
}

async fn fetch(ctx: Arc<Ctx>, key: String) {
    // Seuls les directs de serveur ont un aperçu public.
    let url = match parse_key(&key).filter(|p| p.guild_id.is_some()) {
        Some(parts) => {
            let route = Route { template: "GET /streams/{}/preview", major: parts.channel_id };
            let target = format!("{}/streams/{key}/preview", ctx.api_root);
            match api_req(&ctx, route, Method::GET, &target, |rb| rb, std::time::Duration::from_secs(10), std::future::pending()).await {
                Ok(body) => preview_url(&body, &key),
                Err(_) => None,
            }
        }
        None => None,
    };
    ctx.out.send(Event::Stream(StreamEvent::Preview { key, url }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "guild:2000000000000000004:3000000000000000051:1000000000000000006";
    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn body(url: &str) -> String {
        serde_json::json!({ "url": url }).to_string()
    }

    #[test]
    fn l_envoi_est_une_image_jpeg_en_base64() {
        let body = upload_body(&[0xff, 0xd8, 0xff, 0xd9]);
        assert_eq!(body["thumbnail"], "data:image/jpeg;base64,/9j/2Q==");
        assert_eq!(body.as_object().map(|o| o.len()), Some(1));
    }

    #[test]
    fn une_adresse_du_cdn_pour_cette_cle_passe() {
        let ok = format!("https://cdn.discordapp.com/streams/{KEY}/{HASH}");
        assert_eq!(preview_url(&body(&ok), KEY).as_deref(), Some(ok.as_str()));
        let png = format!("https://media.discordapp.net/streams/{KEY}/{HASH}.png?width=320");
        assert_eq!(preview_url(&body(&png), KEY).as_deref(), Some(png.as_str()), "le « ? » et le suffixe sont gardés");
    }

    #[test]
    fn le_reste_est_refuse() {
        let url = |host: &str, key: &str, hash: &str| body(&format!("https://{host}/streams/{key}/{hash}"));
        assert_eq!(preview_url(&url("evil.example", KEY, HASH), KEY), None, "hôte étranger");
        assert_eq!(preview_url(&url("cdn.discordapp.com.evil.example", KEY, HASH), KEY), None, "hôte qui commence comme le CDN");
        assert_eq!(preview_url(&url("cdn.discordapp.com", "guild:1:2:3", HASH), KEY), None, "autre direct");
        assert_eq!(preview_url(&url("cdn.discordapp.com", KEY, "0123456789abcde"), KEY), None, "empreinte trop courte");
        assert_eq!(preview_url(&url("cdn.discordapp.com", KEY, &"a".repeat(129)), KEY), None, "empreinte trop longue");
        assert_eq!(preview_url(&url("cdn.discordapp.com", KEY, "0123456789abcdefzzzzzzzz"), KEY), None, "pas hexadécimale");
        assert_eq!(preview_url(&url("cdn.discordapp.com", KEY, &format!("{HASH}\u{7}")), KEY), None, "caractère de contrôle");
        assert_eq!(preview_url(&url("cdn.discordapp.com", KEY, &format!("{HASH}\\x")), KEY), None, "barre oblique inverse");
        assert_eq!(preview_url(&body(&format!("http://cdn.discordapp.com/streams/{KEY}/{HASH}")), KEY), None, "pas en https");
        assert_eq!(preview_url("pas du json", KEY), None);
        assert_eq!(preview_url(r#"{"url": 5}"#, KEY), None);
    }

    #[test]
    fn une_reponse_trop_grosse_est_refusee() {
        let long = format!("https://cdn.discordapp.com/streams/{KEY}/{HASH}?{}", "a".repeat(MAX_RESPONSE));
        assert_eq!(preview_url(&body(&long), KEY), None);
        let ok = format!("https://cdn.discordapp.com/streams/{KEY}/{HASH}");
        let padded = format!("{}{}", body(&ok), " ".repeat(MAX_RESPONSE));
        assert_eq!(preview_url(&padded, KEY), None, "corps de plus de 4 Kio");
    }
}
