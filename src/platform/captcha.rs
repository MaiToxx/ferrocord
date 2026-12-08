// Adapté de Serein (crates/platform/src/captcha.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Vue de vérification (lot L106) : le widget hCaptcha dans une vue WebView2
//! enfant de la fenêtre, TEMPORAIRE, tenue par la personne. Windows seulement ;
//! ailleurs (Android, aperçu hors ligne) il n'y a pas de vue et le repli est
//! dit à la personne.
//!
//! La vue ne reçoit jamais le jeton du compte ni aucune requête de Ferrocord :
//! la page est la nôtre, servie par un protocole propre (aucun document de
//! Discord n'est chargé), sous l'origine que le service de vérification
//! attend pour la clé de site. Navigation limitée à cette page et à hCaptcha,
//! nouvelles fenêtres et téléchargements refusés, navigation privée, outils de
//! développement coupés, dossier de données sous le cache (vidé à chaque
//! ouverture). Le seul message rendu est préfixé d'une capacité aléatoire de
//! 32 octets que seule la page locale connaît.
//!
//! Les parties pures (lecture du message, filtres d'origine, réponse du
//! protocole, page produite, détection du runtime) sont compilées partout et
//! essayées sans ouvrir de fenêtre.

use zeroize::Zeroizing;

/// Adresse sous laquelle la vue voit notre page (le service de vérification
/// n'accepte la clé de site que sous ce domaine). Page locale : aucun document
/// n'est chargé de ce serveur.
pub const PAGE: &str = "https://discord.com/channels/@me";
/// Adresse du protocole propre, servie sous [`PAGE`] par WebView2.
pub const PROTOCOL_URL: &str = "discord://com/channels/@me";
/// Plus gros message accepté de la page : une réponse de 8192 caractères et son préfixe.
pub const MAX_MESSAGE: usize = 8270;
/// Politique de sécurité de la page : hCaptcha seulement.
const CSP: &str = "default-src 'none'; script-src https://hcaptcha.com https://*.hcaptcha.com; frame-src https://hcaptcha.com https://*.hcaptcha.com; connect-src https://hcaptcha.com https://*.hcaptcha.com; style-src 'unsafe-inline' https://hcaptcha.com https://*.hcaptcha.com; img-src data: https://hcaptcha.com https://*.hcaptcha.com; base-uri 'none'; form-action 'none'";
const SCRIPT: &str = include_str!("captcha.js");
const HTML: &str = include_str!("captcha.html");

/// Couleurs de la page : celles du thème de Ferrocord (`#rrggbb`).
#[derive(Clone, Debug)]
pub struct Look {
    pub dark: bool,
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub on_accent: String,
    /// Langue de la page (`fr`, `en`).
    pub lang: &'static str,
}

/// Textes de la page, ceux de Ferrocord.
#[derive(Clone, Debug)]
pub struct Texts {
    pub loading: String,
    pub start: String,
    pub complete: String,
    pub verified: String,
    pub error: String,
}

/// Ce que la vue doit afficher.
pub struct Params {
    pub sitekey: String,
    pub rqdata: Option<Zeroizing<String>>,
    pub invisible: bool,
    pub look: Look,
    pub texts: Texts,
}

/// Le seul message que rend la page.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Réponse de la personne, ASCII visible, 8192 au plus.
    Verified(Zeroizing<String>),
    Cancelled,
    Expired,
    /// Widget impossible à charger ou en erreur.
    Failed,
}

/// Capacité aléatoire de la vue : 32 octets d'`aws_lc_rs::rand`, en
/// hexadécimal, suivis de `:`. `None` si le hasard du système manque.
pub fn new_capability() -> Option<String> {
    let mut random = [0u8; 32];
    aws_lc_rs::rand::fill(&mut random).ok()?;
    let mut out = String::with_capacity(65);
    for byte in random {
        out.push_str(&format!("{byte:02x}"));
    }
    out.push(':');
    Some(out)
}

/// Lit le message de la page. Capacité fausse ou absente, message trop long,
/// forme inconnue, réponse avec espace ou caractère non ASCII : ignoré.
pub fn parse_result(body: &str, capability: &str) -> Option<Outcome> {
    if body.len() > MAX_MESSAGE || capability.is_empty() {
        return None;
    }
    let payload = body.strip_prefix(capability)?;
    if let Some(value) = payload.strip_prefix("verified:") {
        let ok = !value.is_empty() && value.len() <= 8192 && value.bytes().all(|b| (0x21..=0x7e).contains(&b));
        return ok.then(|| Outcome::Verified(Zeroizing::new(value.to_owned())));
    }
    match payload {
        "cancelled:" => Some(Outcome::Cancelled),
        "expired:" => Some(Outcome::Expired),
        "error:" => Some(Outcome::Failed),
        _ => None,
    }
}

/// La page locale exacte : ni autre chemin, ni requête, ni identifiants, ni autre port.
pub fn own_origin(value: &str) -> bool {
    value == PAGE
}

/// hCaptcha : https, port 443, sans identifiants, hôte `hcaptcha.com` ou sous-domaine.
pub fn hcaptcha_origin(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port_or_known_default() == Some(443)
            && url.host_str().is_some_and(|host| host == "hcaptcha.com" || host.ends_with(".hcaptcha.com"))
    })
}

/// Réponse du protocole propre : 200 pour `GET` de la page exacte, 404 pour tout le reste.
pub struct Served {
    pub status: u16,
    pub body: Vec<u8>,
}

pub fn serve(method: &str, uri: &str, html: &str) -> Served {
    if method == "GET" && uri == PROTOCOL_URL {
        Served { status: 200, body: html.as_bytes().to_vec() }
    } else {
        Served { status: 404, body: Vec::new() }
    }
}

/// Le runtime WebView2 est-il installé ? Valeur `pv` sous la clé des mises à
/// jour d'Edge (machine d'abord, utilisateur ensuite) : absente, vide ou
/// `0.0.0.0` = absent.
pub fn runtime_installed(machine: Option<&str>, user: Option<&str>) -> bool {
    [machine, user].into_iter().flatten().any(|pv| {
        let pv = pv.trim();
        !pv.is_empty() && pv != "0.0.0.0"
    })
}

/// Le runtime est-il là ? Hors Windows : jamais de vue.
pub fn runtime_present() -> bool {
    #[cfg(windows)]
    {
        const KEY: &str = r"EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        let machine = windows_registry::LOCAL_MACHINE.open(format!(r"SOFTWARE\WOW6432Node\Microsoft\{KEY}")).ok().and_then(|k| k.get_string("pv").ok());
        let user = windows_registry::CURRENT_USER.open(format!(r"Software\Microsoft\{KEY}")).ok().and_then(|k| k.get_string("pv").ok());
        runtime_installed(machine.as_deref(), user.as_deref())
    }
    #[cfg(not(windows))]
    false
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Un `#rrggbb` : seule forme admise dans la feuille de style de la page.
fn color(value: &str) -> &str {
    let ok = value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok { value } else { "#808080" }
}

/// Le script d'amorce et la page, pour cette capacité.
pub fn page(params: &Params, capability: &str) -> (String, String) {
    let config = serde_json::json!({
        "capability": capability,
        "sitekey": params.sitekey,
        "rqdata": params.rqdata.as_deref().map(String::as_str),
        "invisible": params.invisible,
        "dark": params.look.dark,
        "text": {
            "complete": params.texts.complete,
            "verified": params.texts.verified,
            "error": params.texts.error,
        },
    });
    let script = SCRIPT.replace("__FERROCORD_CAPTCHA_CONFIG__", &config.to_string());
    let l = &params.look;
    let html = HTML
        .replace("__LANG__", l.lang)
        .replace("__THEME__", if l.dark { "dark" } else { "light" })
        .replace("__BACKGROUND__", color(&l.background))
        .replace("__FOREGROUND__", color(&l.foreground))
        .replace("__ACCENT__", color(&l.accent))
        .replace("__ON_ACCENT__", color(&l.on_accent))
        .replace("__LOADING__", &escape(&params.texts.loading))
        .replace("__START__", &escape(&params.texts.start));
    (script, html)
}

/// Pourquoi la vue n'a pas pu s'ouvrir : le repli est dit à la personne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewError {
    /// Pas de runtime WebView2, ou plateforme sans vue.
    Unavailable,
    /// Dossier de données refusé, hasard absent, création en échec.
    Create,
}

#[cfg(windows)]
pub use view::View;

#[cfg(windows)]
mod view {
    use super::{hcaptcha_origin, own_origin, page, parse_result, serve, Outcome, Params, ViewError, MAX_MESSAGE};
    use std::borrow::Cow;
    use std::sync::{mpsc, Arc};
    use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

    /// La vue enfant de la fenêtre. Lâchée : le widget disparaît.
    pub struct View {
        // Ordre des champs : la vue part avant son contexte.
        view: WebView,
        _context: WebContext,
        results: mpsc::Receiver<Outcome>,
    }

    impl View {
        /// Ouvre la vue, cachée, enfant de `parent`. Pompe les messages de
        /// Windows le temps de démarrer WebView2 (quelques centaines de ms).
        pub fn open(parent: &eframe::Frame, params: &Params, wake: Arc<dyn Fn() + Send + Sync>) -> Result<View, ViewError> {
            if !super::runtime_present() {
                return Err(ViewError::Unavailable);
            }
            let capability = super::new_capability().ok_or(ViewError::Create)?;
            let (script, html) = page(params, &capability);
            // Dossier de données : sous le cache, jamais à côté de l'exécutable ; vidé à chaque ouverture.
            let dir = crate::platform::cache_dir().ok_or(ViewError::Create)?.join("ferrocord").join("webview2");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|_| ViewError::Create)?;
            let mut context = WebContext::new(Some(dir));
            let (send, results) = mpsc::sync_channel(1);
            let builder = WebViewBuilder::new_with_web_context(&mut context)
                .with_visible(false)
                .with_incognito(true)
                .with_devtools(false)
                .with_initialization_script_for_main_only(script, true)
                .with_navigation_handler(|url| own_origin(&url) || hcaptcha_origin(&url))
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_ipc_handler(move |request| {
                    // Seule la page locale parle, et d'un message borné.
                    if !own_origin(&request.uri().to_string()) || request.body().len() > MAX_MESSAGE {
                        return;
                    }
                    let body = zeroize::Zeroizing::new(request.into_body());
                    let Some(outcome) = parse_result(&body, &capability) else { return };
                    if send.try_send(outcome).is_ok() {
                        wake();
                    }
                })
                // WebView2 sert le protocole `discord` sous https://discord.com/…, dans cette vue seulement.
                .with_https_scheme(true)
                .with_default_context_menus(false)
                .with_browser_accelerator_keys(false)
                .with_custom_protocol("discord".into(), move |_, request| {
                    let served = serve(request.method().as_str(), &request.uri().to_string(), &html);
                    wry::http::Response::builder()
                        .status(served.status)
                        .header("Content-Type", "text/html; charset=utf-8")
                        .header("Cache-Control", "no-store")
                        .header("Content-Security-Policy", super::CSP)
                        .body(Cow::Owned(served.body))
                        .unwrap_or_else(|_| wry::http::Response::new(Cow::Owned(Vec::new())))
                })
                .with_url(super::PROTOCOL_URL);
            let view = builder.build_as_child(parent).map_err(|_| ViewError::Create)?;
            Ok(View { view, _context: context, results })
        }

        /// Place la vue (pixels physiques, dans la fenêtre) ; cachée si la zone est vide.
        pub fn place(&self, x: i32, y: i32, width: u32, height: u32, visible: bool) {
            let rect = wry::Rect { position: wry::dpi::PhysicalPosition::new(x, y).into(), size: wry::dpi::PhysicalSize::new(width, height).into() };
            if self.view.set_bounds(rect).is_ok() {
                let _ = self.view.set_visible(visible && width > 0 && height > 0);
            }
        }

        pub fn hide(&self) {
            let _ = self.view.set_visible(false);
        }

        /// Le message de la page, une fois.
        pub fn poll(&self) -> Option<Outcome> {
            self.results.try_recv().ok()
        }
    }
}

/// Hors Windows : jamais de vue (le type existe pour que l'interface se compile partout).
#[cfg(not(windows))]
pub struct View(());

#[cfg(not(windows))]
impl View {
    pub fn open(_parent: &eframe::Frame, _params: &Params, _wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Result<View, ViewError> {
        Err(ViewError::Unavailable)
    }
    pub fn place(&self, _x: i32, _y: i32, _width: u32, _height: u32, _visible: bool) {}
    pub fn hide(&self) {}
    pub fn poll(&self) -> Option<Outcome> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: &str = "00ff:";

    fn verified(msg: &str) -> Option<String> {
        match parse_result(msg, CAP) {
            Some(Outcome::Verified(v)) => Some(v.to_string()),
            _ => None,
        }
    }

    #[test]
    fn the_four_messages_are_read() {
        assert_eq!(verified("00ff:verified:P1_eyJ0e.x"), Some("P1_eyJ0e.x".into()));
        assert_eq!(parse_result("00ff:cancelled:", CAP), Some(Outcome::Cancelled));
        assert_eq!(parse_result("00ff:expired:", CAP), Some(Outcome::Expired));
        assert_eq!(parse_result("00ff:error:", CAP), Some(Outcome::Failed));
    }

    #[test]
    fn a_wrong_or_missing_capability_is_ignored() {
        assert_eq!(parse_result("11ee:cancelled:", CAP), None);
        assert_eq!(parse_result("cancelled:", CAP), None);
        assert_eq!(parse_result("00ff:cancelled:", ""), None);
        assert_eq!(parse_result("00ff:inconnu:", CAP), None);
    }

    #[test]
    fn oversized_or_malformed_answers_are_ignored() {
        let long = format!("00ff:verified:{}", "a".repeat(MAX_MESSAGE));
        assert!(long.len() > MAX_MESSAGE);
        assert_eq!(verified(&long), None);
        assert_eq!(verified(&format!("00ff:verified:{}", "a".repeat(8192))).map(|v| v.len()), Some(8192));
        assert_eq!(verified("00ff:verified:avec espace"), None);
        assert_eq!(verified("00ff:verified:é"), None);
        assert_eq!(verified("00ff:verified:"), None);
    }

    #[test]
    fn only_the_exact_local_page_may_talk() {
        assert!(own_origin("https://discord.com/channels/@me"));
        for url in [
            "https://discord.com/",
            "https://discord.com.evil.test/channels/@me",
            "http://discord.com/channels/@me",
            "https://user@discord.com/channels/@me",
            "https://discord.com:444/channels/@me",
            "https://discord.com/channels/@me?next=1",
            "https://sous.discord.com/channels/@me",
        ] {
            assert!(!own_origin(url), "{url}");
        }
    }

    #[test]
    fn only_hcaptcha_is_reachable() {
        for url in ["https://hcaptcha.com/x", "https://newassets.hcaptcha.com/captcha/v1/a.js", "https://js.hcaptcha.com/1/api.js?render=explicit"] {
            assert!(hcaptcha_origin(url), "{url}");
        }
        for url in ["https://hcaptcha.com.evil.test/", "https://evilhcaptcha.com/", "http://hcaptcha.com/", "https://hcaptcha.com:444/", "https://u:p@hcaptcha.com/", "https://evil.test/hcaptcha.com", "pas une adresse"] {
            assert!(!hcaptcha_origin(url), "{url}");
        }
    }

    #[test]
    fn the_own_protocol_serves_the_page_and_nothing_else() {
        let page = serve("GET", PROTOCOL_URL, "<html>");
        assert_eq!((page.status, page.body.as_slice()), (200, &b"<html>"[..]));
        for (method, uri) in [("POST", PROTOCOL_URL), ("GET", "discord://com/channels/@me?x=1"), ("GET", "discord://com/autre"), ("GET", "discord://evil/channels/@me"), ("GET", "https://discord.com/api/v10/users/@me")] {
            let r = serve(method, uri, "<html>");
            assert_eq!((r.status, r.body.len()), (404, 0), "{method} {uri}");
        }
    }

    fn params() -> Params {
        Params {
            sitekey: "cle-de-site".into(),
            rqdata: Some(Zeroizing::new("donnees".into())),
            invisible: false,
            look: Look { dark: true, background: "#101112".into(), foreground: "#eeeeee".into(), accent: "#3366cc".into(), on_accent: "#ffffff".into(), lang: "fr" },
            texts: Texts { loading: "Chargement <b>".into(), start: "Lancer".into(), complete: "Terminez".into(), verified: "Fait".into(), error: "Échec".into() },
        }
    }

    #[test]
    fn the_page_uses_our_colours_and_texts_and_no_value_of_the_official_client() {
        let (script, html) = page(&params(), CAP);
        assert!(html.contains("#101112") && html.contains("#3366cc") && html.contains("Lancer"));
        assert!(html.contains("Chargement &lt;b&gt;"), "texte échappé");
        assert!(script.contains("\"capability\":\"00ff:\"") && script.contains("cle-de-site") && script.contains("donnees"));
        assert!(!html.contains("__") && !script.contains("__FERROCORD"), "aucun repère laissé");
        // Garde de source : ni la teinte d'accent du client officiel, ni une classe, dans la page et le script.
        for source in [include_str!("captcha.html"), include_str!("captcha.js")] {
            for forbidden in ["#5865f2", "#5865F2", "5865f2", "#8ea1ff", "blurple"] {
                assert!(!source.contains(forbidden), "{forbidden}");
            }
        }
    }

    #[test]
    fn a_colour_that_is_not_hex_never_reaches_the_style_sheet() {
        let mut p = params();
        p.look.accent = "red; } body { display:none".into();
        let (_, html) = page(&p, CAP);
        assert!(!html.contains("display:none"));
    }

    #[test]
    fn the_runtime_is_read_from_two_registry_values() {
        assert!(runtime_installed(Some("120.0.2210.91"), None));
        assert!(runtime_installed(None, Some("120.0.2210.91")));
        assert!(runtime_installed(Some("0.0.0.0"), Some("120.0.1")));
        assert!(!runtime_installed(None, None));
        assert!(!runtime_installed(Some(""), Some("  ")));
        assert!(!runtime_installed(Some("0.0.0.0"), Some("0.0.0.0")));
    }

    #[test]
    fn capabilities_are_32_random_bytes_in_hex() {
        let a = new_capability().unwrap();
        let b = new_capability().unwrap();
        assert_eq!(a.len(), 65);
        assert!(a.ends_with(':') && a[..64].bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
