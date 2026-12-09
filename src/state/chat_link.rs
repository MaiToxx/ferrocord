// Adapté de Serein (crates/ui/src/markdown.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT ;
// hôtes, refus et essais d'origine, noms et commentaires réécrits en français.

//! Adresses de salon ou de message du client web (`https://…/channels/…`),
//! reconnues sans rien décoder : la route est lue telle quelle, avant tout
//! décodage, pour qu'un segment `..` ou `%2e` ne détourne pas la destination.

/// Destination d'une adresse de salon ou de message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatLink {
    /// Serveur ; `None` pour les messages privés (`@me`).
    pub guild: Option<u64>,
    pub channel: u64,
    pub message: Option<u64>,
}

/// Hôtes admis, comparés sans tenir compte de la casse.
const HOSTS: [&str; 8] = ["discord.com", "www.discord.com", "ptb.discord.com", "canary.discord.com", "discordapp.com", "www.discordapp.com", "ptb.discordapp.com", "canary.discordapp.com"];

/// Longueur maximale d'une adresse examinée.
const MAX_LEN: usize = 2048;

/// Reconnaît une adresse de salon ou de message. Seul `https` est admis ; la
/// requête et le fragment sont tolérés mais sans effet sur la destination.
pub fn parse(input: &str) -> Option<ChatLink> {
    if input.len() > MAX_LEN || input.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let (scheme, rest) = input.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (authority, route) = rest.split_once('/')?;
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if !HOSTS.iter().any(|h| host.eq_ignore_ascii_case(h)) {
        return None;
    }
    let path_end = route.find(['?', '#']).unwrap_or(route.len());
    // Échappements mal formés refusés, sans rien décoder ; permis seulement après la route.
    let mut escapes = route[path_end..].bytes();
    while let Some(b) = escapes.next() {
        if b == b'%' && !(escapes.next()?.is_ascii_hexdigit() && escapes.next()?.is_ascii_hexdigit()) {
            return None;
        }
    }
    let route = &route[..path_end];
    let id = |v: &str| -> Option<u64> {
        if v.is_empty() || v.len() > 20 || v.starts_with('0') || !v.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        v.parse::<u64>().ok().filter(|n| *n != 0)
    };
    // Une seule barre finale, pas des composants vides à la suite.
    let mut path = route.strip_suffix('/').unwrap_or(route).split('/');
    if path.next()? != "channels" {
        return None;
    }
    let guild = match path.next()? {
        "@me" => None,
        v => Some(id(v)?),
    };
    let channel = id(path.next()?)?;
    let message = match path.next() {
        Some(v) => Some(id(v)?),
        None => None,
    };
    path.next().is_none().then_some(ChatLink { guild, channel, message })
}

/// Longueur maximale (en caractères) du texte d'une pastille.
pub const MAX_PILL: usize = 140;

/// Longueur maximale (en caractères) d'un nom de salon ou de serveur dans une pastille.
pub const MAX_NAME: usize = 100;

/// `text` sans caractère de contrôle ni de direction (un nom ne doit pas retourner le texte
/// qui le suit), borné à `max` caractères.
pub fn clean(text: &str, max: usize) -> String {
    let bidi = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars().filter(|c| !c.is_control() && !bidi(*c)).take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(guild: Option<u64>, channel: u64, message: Option<u64>) -> Option<ChatLink> {
        Some(ChatLink { guild, channel, message })
    }

    #[test]
    fn the_eight_hosts_are_accepted() {
        for host in HOSTS {
            assert_eq!(parse(&format!("https://{host}/channels/1/2/3?jump=true#message")), link(Some(1), 2, Some(3)), "{host}");
        }
    }

    #[test]
    fn routes_and_decorations() {
        assert_eq!(parse("https://discord.com/channels/@me/2/"), link(None, 2, None));
        assert_eq!(parse("HTTPS://DISCORD.COM:443/channels/1/2"), link(Some(1), 2, None));
        assert_eq!(parse("https://discord.com/channels/10/20/30?topic=café#メッセージ"), link(Some(10), 20, Some(30)));
        assert_eq!(parse("https://discord.com/channels/@me/20/30/?q=%2F%23#message"), link(None, 20, Some(30)));
        assert_eq!(parse("https://discord.com/channels/1/2/18446744073709551615"), link(Some(1), 2, Some(u64::MAX)));
    }

    #[test]
    fn names_lose_control_and_direction_characters() {
        assert_eq!(clean("a\u{202e}b\u{200f}c\nd\u{2066}", 10), "abcd");
        assert_eq!(clean(&"x".repeat(500), MAX_NAME).chars().count(), MAX_NAME);
    }

    #[test]
    fn spoofed_or_malformed_addresses_are_refused() {
        for bad in [
            "http://discord.com/channels/1/2",
            "https://discord.com.evil.test/channels/1/2",
            "https://evil.discord.com/channels/1/2",
            "https://discord.gg/channels/1/2",
            "https://discord.com@evil.test/channels/1/2",
            "https://user@discord.com/channels/1/2",
            "https://discord.com:444/channels/1/2",
            "https://discord.com/invite/example",
            "https://discord.com/channels/1",
            "https://discord.com/channels/1/2/3/4",
            "https://discord.com/channels/0/2",
            "https://discord.com/channels/1/0",
            "https://discord.com/channels/012/2",
            "https://discord.com/channels/1/2/3?x=%zz",
            "https://discord.com/channels/1/2\\3",
            "https://discord.com/channels/1/2//",
            "https://discord.com/channels/1/2/3//",
            "https://discord.com/channels/1/../2",
            "https://discord.com/channels/1/%32",
            "https://discord.com/channels/99999999999999999999/2",
            "https://discord.com/channels/1/2 3",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
