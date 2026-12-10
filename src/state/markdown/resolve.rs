//! Mise en mots des mentions et des horodatages d'un message, à partir du
//! magasin (noms de salons, rôles du serveur) et du message lui-même
//! (utilisateurs mentionnés).

use super::{parse, parse_from, ChannelMark, Doc, Guide, Resolve, TimeStyle};
use crate::i18n::{t, time, Lang};
use crate::state::chat_link::{self, ChatLink, MAX_NAME};
use crate::state::model::{ChannelKind, Message};
use crate::state::perms::{Permissions, Verdict};
use crate::state::store::{now_ms, Store};

/// Séparateur entre le salon et le message ou le fil d'une pastille de lien.
const SEP: char = '\u{203a}';
/// Symbole du message dans une pastille (l'emoji, dessiné comme les autres).
const BUBBLE: char = '\u{1f4ac}';

/// Ce qu'il faut pour mettre en mots un message.
pub struct MessageContext<'a> {
    pub store: &'a Store,
    pub message: &'a Message,
    pub lang: Lang,
    /// Heures sur 24 h (sinon 12 h).
    pub h24: bool,
}

impl Resolve for MessageContext<'_> {
    fn user(&self, id: u64) -> String {
        match self.message.mentions.iter().find(|(uid, _)| *uid == id) {
            Some((_, name)) => name.clone(),
            None => t::UNKNOWN_USER.get(self.lang).to_string(),
        }
    }

    fn role(&self, id: u64) -> (String, u32) {
        let role = self.message.guild_id.and_then(|g| self.store.guilds.iter().find(|x| x.id == g)).and_then(|g| g.roles.iter().find(|r| r.id == id));
        match role {
            Some(r) => (r.name.clone(), r.color),
            None => (t::UNKNOWN_ROLE.get(self.lang).to_string(), 0),
        }
    }

    fn channel(&self, id: u64) -> String {
        // Les salons vocaux et les conférences ne sont pas dans la liste des salons de texte.
        let name = self.store.channel_name(id).or_else(|| self.store.voice.channel(id).map(|v| v.name.as_str()));
        name.unwrap_or_else(|| t::UNKNOWN_CHANNEL.get(self.lang)).to_string()
    }

    fn channel_mark(&self, id: u64) -> Option<ChannelMark> {
        let store = self.store;
        if store.threads.get(id).is_some() {
            return Some(ChannelMark::Thread);
        }
        if let Some(v) = store.voice.channel(id) {
            return Some(if v.stage { ChannelMark::Stage } else { ChannelMark::Voice });
        }
        match store.channel_of(id)?.kind {
            ChannelKind::Announcement => Some(ChannelMark::Announcement),
            ChannelKind::Forum => Some(ChannelMark::Forum),
            ChannelKind::Media => Some(ChannelMark::Media),
            ChannelKind::Text | ChannelKind::Category => None,
        }
    }

    fn guide(&self, which: Guide) -> Option<String> {
        use crate::i18n::table::tagcard::t as g;
        Some(
            match which {
                Guide::Customize => g::GUIDE_CUSTOMIZE,
                Guide::Browse => g::GUIDE_BROWSE,
                Guide::Guide => g::GUIDE_GUIDE,
            }
            .get(self.lang)
            .to_string(),
        )
    }

    /// Pastille d'une adresse de salon ou de message (lot L117) : seulement ce que je peux déjà
    /// lire ici. Un salon caché, introuvable ou d'un serveur non rejoint reste neutre ; le salon
    /// d'un autre serveur n'est désigné que par le nom du serveur.
    fn chat_link(&self, link: &ChatLink) -> Option<String> {
        use crate::i18n::table::tagcard::t as pill;
        let store = self.store;
        let msg_mark = |name: String| if link.message.is_some() { format!("{name} {SEP} {BUBBLE}") } else { name };
        let unknown = || format!("#{}", pill::PILL_UNKNOWN_CHANNEL.get(self.lang));
        let Some(guild) = link.guild else {
            // Messages privés : le nom de la conversation si elle est connue.
            return Some(match store.dms.iter().find(|d| d.id == link.channel) {
                Some(dm) if !chat_link::clean(&dm.name, MAX_NAME).is_empty() => msg_mark(chat_link::clean(&dm.name, MAX_NAME)),
                _ => pill::PILL_UNKNOWN_DM.get(self.lang).to_string(),
            });
        };
        let Some(g) = store.guilds.iter().find(|g| g.id == guild) else { return Some(unknown()) };
        if self.message.guild_id != Some(guild) {
            return Some(msg_mark(chat_link::clean(&g.name, MAX_NAME)));
        }
        let readable = |id: u64| !store.is_hidden(id) && store.can(id, Permissions::VIEW_CHANNEL) != Verdict::Refuse && store.can(id, Permissions::READ_MESSAGE_HISTORY) != Verdict::Refuse;
        // Fil (publication de forum comprise) : le salon parent doit être lisible.
        if let Some(t) = store.threads.get(link.channel).filter(|t| t.guild_id == guild) {
            let Some(parent) = g.channels.iter().find(|c| c.id == t.parent_id).filter(|c| readable(c.id)) else { return Some(unknown()) };
            let (parent_name, name) = (chat_link::clean(&parent.name, MAX_NAME), chat_link::clean(&t.name, MAX_NAME));
            return Some(if parent.kind.is_forum() { format!("#{parent_name} {SEP} {name}") } else { msg_mark(format!("#{name}")) });
        }
        Some(match g.channels.iter().find(|c| c.id == link.channel).filter(|c| readable(c.id)) {
            Some(c) => msg_mark(format!("#{}", chat_link::clean(&c.name, MAX_NAME))),
            None => unknown(),
        })
    }

    fn time(&self, secs: i64, style: TimeStyle) -> Option<String> {
        let ms = secs.checked_mul(1000)?;
        let s = time::stamp(self.lang, ms, now_ms(), style.letter(), self.h24);
        (!s.is_empty()).then_some(s)
    }

    fn refresh_at(&self, secs: i64) -> Option<i64> {
        let now = now_ms();
        Some(now + time::relative_changes_in(secs.checked_mul(1000)?, now))
    }
}

/// Analyse le texte d'un message (à faire une fois, puis garder le résultat),
/// avec l'extrait de sa réponse, le message transféré et les textes de ses embeds.
///
/// Une panique de l'analyse est contenue : le message s'affiche en texte
/// brut. Sans cela, un seul message fautif fermait l'application à chaque
/// affichage du salon, y compris au redémarrage par l'historique hors ligne
/// (audit 0.1.33).
pub fn parse_message(store: &Store, message: &Message, lang: Lang, h24: bool) -> Doc {
    crate::panics::contain(|| parse_message_inner(store, message, lang, h24)).unwrap_or_else(|| plain_doc(&message.content))
}

/// `text` tel quel, une ligne par paragraphe, sans aucune mise en forme.
pub(crate) fn plain_doc(text: &str) -> Doc {
    let block = |line: &str| super::Block { kind: super::BlockKind::Paragraph, quote: false, spans: vec![super::Span { text: line.to_string(), style: super::Style::default(), kind: super::SpanKind::Text }] };
    Doc { blocks: text.lines().map(block).collect(), ..Doc::default() }
}

fn parse_message_inner(store: &Store, message: &Message, lang: Lang, h24: bool) -> Doc {
    let mut doc = parse(&message.content, &MessageContext { store, message, lang, h24 });
    // Mentions propres à l'extrait ou au transfert : résolues avec leur liste.
    let other = |content: &str, mentions: &[(u64, String)], first: u32| {
        let m = Message {
            id: message.id,
            channel_id: message.channel_id,
            guild_id: message.guild_id,
            author_id: 0,
            author: String::new(),
            author_avatar: message.author_avatar,
            content: String::new(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: mentions.to_vec(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        };
        parse_from(content, &MessageContext { store, message: &m, lang, h24 }, first)
    };
    if let Some((content, mentions)) = message.meta.reply_raw.as_deref() {
        let d = other(content, mentions, doc.spoilers);
        doc.spoilers = d.spoilers;
        doc.reply = Some(Box::new(d));
    }
    if let Some(f) = message.meta.forward.as_deref().filter(|f| !f.content.is_empty() || !f.embeds.is_empty()) {
        let mut d = other(&f.content, &f.mentions, doc.spoilers);
        doc.spoilers = d.spoilers;
        // Textes des embeds de l'instantané, mis en forme avec lui (mêmes emplacements que ceux d'un message).
        for (i, e) in f.embeds.iter().enumerate() {
            let texts = e.description.iter().map(|d| (0, d.as_str())).chain(e.fields.iter().enumerate().map(|(n, f)| (n + 1, f.value.as_str())));
            for (slot, text) in texts {
                let part = other(text, &f.mentions, doc.spoilers);
                doc.spoilers = part.spoilers;
                d.embeds.push((i, slot, part));
            }
        }
        d.spoilers = doc.spoilers;
        doc.forward = Some(Box::new(d));
    }
    let ctx = MessageContext { store, message, lang, h24 };
    for (i, e) in message.embeds.iter().enumerate() {
        let texts = e.description.iter().map(|d| (0, d.as_str())).chain(e.fields.iter().enumerate().map(|(n, f)| (n + 1, f.value.as_str())));
        for (slot, text) in texts {
            let d = parse_from(text, &ctx, doc.spoilers);
            doc.spoilers = d.spoilers;
            doc.embeds.push((i, slot, d));
        }
    }
    if let Some(app) = message.meta.app.as_deref() {
        let mut texts = Vec::new();
        crate::state::interactions::Component::texts(&app.components, &mut texts);
        for text in texts {
            let d = parse_from(text, &ctx, doc.spoilers);
            doc.spoilers = d.spoilers;
            doc.components.push(d);
        }
    }
    doc
}

#[cfg(test)]
mod pill_tests {
    use super::*;
    use crate::state::model::{Channel, ChannelKind, Dm, Guild, Member, Overwrite, OverwriteKind, Role, User};
    use crate::state::perms::Permissions as P;

    const G: u64 = 9;
    const OPEN: u64 = 20;
    const SECRET: u64 = 21;
    const FORUM: u64 = 23;

    fn channel(id: u64, name: &str, kind: ChannelKind, overwrites: Vec<Overwrite>) -> Channel {
        Channel { id, name: name.into(), kind, position: id as i32, parent: None, overwrites: Some(overwrites), slowmode: 0 }
    }

    /// Serveur 9 « Atelier » (salon lisible, salon caché, forum et sa publication) et serveur 8 « Ailleurs ».
    fn store() -> Store {
        let mut s = Store::new();
        s.me = Some(User::new(1, "moi".into()));
        let base = P(P::VIEW_CHANNEL.0 | P::SEND_MESSAGES.0 | P::READ_MESSAGE_HISTORY.0);
        let hidden = Overwrite { id: G, kind: OverwriteKind::Role, allow: P::NONE, deny: P::VIEW_CHANNEL };
        let mut atelier = Guild::new(
            G,
            "Atelier".into(),
            vec![channel(OPEN, "général", ChannelKind::Text, Vec::new()), channel(SECRET, "secret", ChannelKind::Text, vec![hidden]), channel(FORUM, "idées", ChannelKind::Forum, Vec::new())],
        );
        atelier.roles = vec![Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: base, mentionable: false }];
        atelier.owner_id = Some(2);
        atelier.me = Some(Member::default());
        s.guilds.push(atelier);
        s.guilds.push(Guild::new(8, "Ailleurs".into(), vec![channel(80, "coulisses", ChannelKind::Text, Vec::new())]));
        s.dms.push(Dm::new(50, "Alice\u{202e}".into(), 0));
        s.refresh_permissions();
        s
    }

    fn pill(s: &Store, guild: Option<u64>, channel: u64, message: Option<u64>) -> String {
        let m = tests_message(G);
        MessageContext { store: s, message: &m, lang: Lang::Fr, h24: true }.chat_link(&ChatLink { guild, channel, message }).unwrap_or_default()
    }

    #[test]
    fn pills_name_only_what_can_be_read() {
        let s = store();
        let unknown = format!("#{}", crate::i18n::table::tagcard::t::PILL_UNKNOWN_CHANNEL.get(Lang::Fr));
        assert_eq!(pill(&s, Some(G), OPEN, None), "#général");
        assert_eq!(pill(&s, Some(G), OPEN, Some(5)), "#général \u{203a} \u{1f4ac}");
        // Salon caché : jamais son nom.
        assert!(s.is_hidden(SECRET));
        assert_eq!(pill(&s, Some(G), SECRET, Some(5)), unknown);
        // Salon qui n'existe pas, ou serveur non rejoint.
        assert_eq!(pill(&s, Some(G), 999, None), unknown);
        assert_eq!(pill(&s, Some(77), 80, Some(1)), unknown);
        // Autre serveur rejoint : son nom, jamais celui du salon.
        assert_eq!(pill(&s, Some(8), 80, Some(1)), "Ailleurs \u{203a} \u{1f4ac}");
        assert_eq!(pill(&s, Some(8), 80, None), "Ailleurs");
        // MP : nom nettoyé de la conversation, ou texte neutre.
        assert_eq!(pill(&s, None, 50, None), "Alice");
        assert_eq!(pill(&s, None, 51, None), crate::i18n::table::tagcard::t::PILL_UNKNOWN_DM.get(Lang::Fr));
    }

    /// Le type du salon cité vient du magasin : forum, annonces, vocal ; le salon textuel garde son « # ».
    #[test]
    fn channel_mentions_know_their_kind() {
        let mut s = store();
        s.guilds[0].channels.push(channel(24, "infos", ChannelKind::Announcement, Vec::new()));
        s.refresh_permissions();
        let m = tests_message(G);
        // Un salon vocal n'est pas dans la liste des salons de texte : son nom vient du vocal.
        let vocal = crate::state::voice::VoiceChannel { id: 90, guild_id: G, name: "Veillée".into(), stage: false, position: 0, parent: None, overwrites: None, user_limit: 0, bitrate: 0 };
        s.apply(crate::state::Event::Voice(crate::state::voice::VoiceEvent::ChannelUpsert(vocal)));
        let cx = MessageContext { store: &s, message: &m, lang: Lang::Fr, h24: true };
        assert_eq!((cx.channel(90).as_str(), cx.channel_mark(90)), ("Veillée", Some(ChannelMark::Voice)));
        assert_eq!(cx.channel_mark(FORUM), Some(ChannelMark::Forum));
        assert_eq!(cx.channel_mark(24), Some(ChannelMark::Announcement));
        assert_eq!((cx.channel_mark(OPEN), cx.channel_mark(999)), (None, None));
        let d = parse("<#23> <#20>", &cx);
        let kinds: Vec<_> = d.blocks[0].spans.iter().filter_map(|x| if let crate::state::markdown::SpanKind::Mention(m) = &x.kind { Some(*m) } else { None }).collect();
        assert_eq!(kinds, vec![crate::state::markdown::Mention::Typed { id: FORUM, mark: ChannelMark::Forum }, crate::state::markdown::Mention::Channel(OPEN)]);
        // `<id:browse>` : texte traduit dans la langue du message.
        assert_eq!(cx.guide(Guide::Browse).as_deref(), Some("Parcourir les salons"));
    }
}

#[cfg(test)]
fn tests_message(guild: u64) -> Message {
    Message {
        id: 1,
        channel_id: 20,
        guild_id: Some(guild),
        author_id: 0,
        author: String::new(),
        author_avatar: crate::state::model::Avatar::default_for(0),
        content: String::new(),
        attachments: Vec::new(),
        embeds: Vec::new(),
        mentions: Vec::new(),
        mention_everyone: false,
        edited: false,
        system: None,
        meta: Default::default(),
    }
}

#[cfg(test)]
mod plain_tests {
    #[test]
    fn a_contained_failure_falls_back_to_plain_text() {
        let doc = super::plain_doc("**gras**
> citation");
        assert_eq!(doc.plain(), "**gras**
> citation");
        assert!(doc.links.is_empty() && doc.spoilers == 0);
        // Le repli lui-même : une panique contenue rend le texte brut.
        let got = crate::panics::contain(|| -> super::Doc { panic!("essai") }).unwrap_or_else(|| super::plain_doc("x"));
        assert_eq!(got.plain(), "x");
    }
}
