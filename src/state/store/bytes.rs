//! Taille en mémoire d'un message (lot L81) : de quoi borner l'historique
//! gardé par salon en octets, et non plus seulement en nombre de messages.
//!
//! L'idée (somme des capacités, calculée une fois à l'entrée d'un message et
//! une fois à sa sortie) vient de la politique de mémoire de Serein ; le code
//! est écrit pour les types de Ferrocord.

use crate::state::media::{Attachment, Embed, EmbedMedia};
use crate::state::model::Message;
use std::mem::size_of;

fn text(s: &String) -> usize {
    s.capacity()
}

fn opt(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, String::capacity)
}

fn media(m: &Option<EmbedMedia>) -> usize {
    m.as_ref().map_or(0, |m| m.url.capacity() + opt(&m.proxy_url))
}

fn attachments(list: &Vec<Attachment>) -> usize {
    list.capacity() * size_of::<Attachment>()
        + list
            .iter()
            .map(|a| {
                a.name.capacity()
                    + a.url.capacity()
                    + a.proxy_url.capacity()
                    + opt(&a.content_type)
                    + opt(&a.description)
                    + a.voice.as_ref().map_or(0, |v| v.waveform.capacity())
            })
            .sum::<usize>()
}

fn embeds(list: &Vec<Embed>) -> usize {
    list.capacity() * size_of::<Embed>()
        + list
            .iter()
            .map(|e| {
                opt(&e.title)
                    + opt(&e.url)
                    + opt(&e.description)
                    + e.author.as_ref().map_or(0, |a| a.name.capacity() + opt(&a.url) + media(&a.icon))
                    + e.provider.as_ref().map_or(0, |p| p.name.capacity() + opt(&p.url))
                    + e.fields.capacity() * size_of::<crate::state::media::EmbedField>()
                    + e.fields.iter().map(|f| f.name.capacity() + f.value.capacity()).sum::<usize>()
                    + media(&e.image)
                    + media(&e.thumbnail)
                    + media(&e.video)
                    + e.footer.as_ref().map_or(0, |f| f.text.capacity() + media(&f.icon))
            })
            .sum::<usize>()
}

fn mentions(list: &Vec<(u64, String)>) -> usize {
    list.capacity() * size_of::<(u64, String)>() + list.iter().map(|(_, n)| n.capacity()).sum::<usize>()
}

impl Message {
    /// Octets tenus sur le tas par ce message (texte, pièces jointes, embeds,
    /// mentions, réactions, réponse, transfert) plus sa propre taille. Les
    /// parties rares et petites (composants, sondage, autocollants, journal,
    /// traduction) comptent leur taille de base : une estimation, jamais un
    /// relevé exact. Appelée à l'entrée et à la sortie d'un message du cache,
    /// jamais à l'image.
    pub fn heap_bytes(&self) -> usize {
        use crate::state::social::{Reaction, ReplyState};
        let meta = &self.meta;
        let reactions = meta.reactions.capacity() * size_of::<Reaction>()
            + meta
                .reactions
                .iter()
                .map(|r| {
                    r.burst_colors.capacity() * size_of::<[u8; 3]>()
                        + match &r.emoji {
                            crate::state::social::Emoji::Unicode(s) => s.capacity(),
                            crate::state::social::Emoji::Custom { name, .. } => name.capacity(),
                        }
                })
                .sum::<usize>();
        let reply = meta.reply.as_ref().map_or(0, |r| {
            size_of::<crate::state::social::ReplyRef>()
                + match &r.state {
                    ReplyState::Loaded { author, excerpt, .. } => author.capacity() + excerpt.capacity(),
                    _ => 0,
                }
        });
        let reply_raw = meta.reply_raw.as_ref().map_or(0, |r| size_of::<crate::state::social::RawExcerpt>() + r.0.capacity() + mentions(&r.1));
        let forward = meta.forward.as_ref().map_or(0, |f| {
            size_of::<crate::state::social::Forward>()
                + f.content.capacity()
                + attachments(&f.attachments)
                + embeds(&f.embeds)
                + f.stickers.capacity() * size_of::<crate::state::emoji::StickerItem>()
                + f.stickers.iter().map(|s| s.name.capacity()).sum::<usize>()
                + mentions(&f.mentions)
        });
        let small = meta.thread.as_ref().map_or(0, |_| size_of::<crate::state::threads::ThreadStub>())
            + meta.app.as_ref().map_or(0, |_| size_of::<crate::state::interactions::AppMeta>())
            + meta.extra.as_ref().map_or(0, |_| size_of::<crate::state::system_msgs::Extra>())
            + meta.trace.as_ref().map_or(0, |_| size_of::<crate::state::journal::Trace>())
            + meta.translated.as_ref().map_or(0, |_| size_of::<crate::state::translate::Shown>())
            + meta.mention_roles.capacity() * size_of::<u64>()
            + meta.stickers.capacity() * size_of::<crate::state::emoji::StickerItem>()
            + meta.stickers.iter().map(|s| s.name.capacity()).sum::<usize>();
        size_of::<Message>() + text(&self.content) + text(&self.author) + attachments(&self.attachments) + embeds(&self.embeds) + mentions(&self.mentions) + reactions + reply + reply_raw + forward + small
    }
}

#[cfg(test)]
mod tests {
    use crate::state::media::Embed;
    use crate::state::model::Message;

    fn base() -> Message {
        Message {
            id: 1,
            channel_id: 2,
            guild_id: None,
            author_id: 3,
            author: "a".into(),
            author_avatar: crate::state::model::Avatar::default_for(3),
            content: "x".into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    #[test]
    fn grows_with_text_and_embeds() {
        let small = base().heap_bytes();
        let mut long = base();
        long.content = "y".repeat(16 * 1024);
        assert!(long.heap_bytes() >= small + 16 * 1024 - 8);
        let mut rich = base();
        rich.embeds = (0..10).map(|_| Embed::text(Some("titre"), Some(&"d".repeat(2000)))).collect();
        assert!(rich.heap_bytes() >= small + 10 * 2000);
    }

    #[test]
    fn clone_has_same_size_class() {
        let mut m = base();
        m.content = "z".repeat(1000);
        assert!(m.clone().heap_bytes() >= 1000);
    }
}
