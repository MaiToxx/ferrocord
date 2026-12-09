//! Historique hors ligne (lot H) : ce qui est gardé sur le disque des salons
//! récemment ouverts, pour l'afficher au démarrage avant READY, et sans réseau.
//!
//! Ici, seulement le modèle et sa forme texte (JSON) : aucun disque, aucun
//! chiffrement (`crate::offline` s'en charge, dans son fil). Ce qui est
//! gardé suffit à l'affichage : moi, les serveurs et leurs salons visibles,
//! les MP, et au plus [`MAX_PER_CHANNEL`] messages de [`MAX_CHANNELS`]
//! salons (avec leur réponse citée, leurs embeds et leurs réactions), le
//! tout sous [`MAX_BYTES`]. S'y ajoutent ce qui rend l'écran de départ juste
//! avant READY (lot L121) : amis, demandes et bloqués, présences des amis et
//! des correspondants (statut et statut personnalisé, jamais une activité),
//! réglages de notification (muets, niveaux, catégories repliées), rôles
//! colorés et rôles des auteurs des messages gardés. Aucun jeton, aucune
//! permission : hors ligne, les permissions sont inconnues, et seuls les
//! salons visibles au moment de l'enregistrement y figurent. Les types `S…`
//! sont propres à ce fichier : le format ne dépend pas de ceux du modèle.

use super::media::{Embed, EmbedAuthor, EmbedField, EmbedFooter, EmbedKind, EmbedMedia, EmbedProvider};
use super::model::{Attachment, Avatar, Channel, ChannelKind, Dm, Guild, ImageHash, ImageRef, Message, Role, User};
use super::people::{Activity as PActivity, ActivityKind, ClientStatus, Presence, Status};
use super::perms::Permissions;
use super::relations::{Person, RelKind, Relation};
use super::social::{Emoji, MessageMeta, Reaction, ReplyRef, ReplyState};
use super::store::{ChanState, Rev, Store};
use super::usersettings::notif::{ChannelNotif, GuildNotif, Level, Mute};
use super::usersettings::schema::Folder;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Version du format (3 : relations, présences, réglages, rôles, messages
/// complets). Un instantané de la version 2 se lit encore (les nouvelles
/// parties y sont vides) ; toute autre version est ignorée (rien n'est affiché).
pub const VERSION: u32 = 3;
/// Plus ancienne version relue.
const OLDEST: u32 = 2;
/// Relations gardées au plus.
pub const MAX_RELATIONS: usize = super::relations::MAX_STARTUP;
/// Présences gardées au plus (amis et correspondants des MP).
pub const MAX_PRESENCES: usize = 3000;
/// Serveurs, et salons par serveur, dont les réglages de notification sont gardés.
pub const MAX_NOTIF_GUILDS: usize = 500;
pub const MAX_NOTIF_CHANNELS: usize = 200;
/// Rôles colorés gardés par serveur, et auteurs (avec leurs rôles) par serveur.
pub const MAX_ROLES: usize = 250;
pub const MAX_MEMBERS: usize = 500;
/// Bornes par message : embeds, champs d'un embed, réactions.
pub const MAX_EMBEDS: usize = 10;
pub const MAX_FIELDS: usize = 25;
pub const MAX_REACTIONS: usize = 40;
/// Longueurs (en caractères) : extrait d'une réponse, son texte brut, statut personnalisé.
const MAX_EXCERPT: usize = 300;
const MAX_RAW_EXCERPT: usize = 2000;
const MAX_CUSTOM: usize = 128;
/// Salons gardés au plus, les plus récemment ouverts d'abord : autant que
/// le magasin en garde en mémoire.
pub const MAX_CHANNELS: usize = super::store::MAX_CACHED_CHANNELS;
/// Messages gardés par salon au plus (les plus récents) : une page.
pub const MAX_PER_CHANNEL: usize = super::HISTORY_PAGE;
/// Taille du texte au plus : au-delà, les salons les moins récents partent.
pub const MAX_BYTES: usize = 4 << 20;
/// Salons non lus gardés au plus (ceux qui ont une mention d'abord).
pub const MAX_UNREAD: usize = 2048;

/// Non-lus (salon, mentions), dossiers et derniers salons d'un instantané.
pub type Startup = (Vec<(u64, u32)>, Vec<SFolder>, Vec<(u64, u64)>);

/// Instantané gardé pour un compte.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub version: u32,
    pub me: SUser,
    /// Partagés d'un instantané au suivant tant qu'ils n'ont pas changé
    /// ([`Capture`]) : ni recopiés, ni refaits.
    #[serde(with = "shared")]
    pub guilds: Arc<Vec<SGuild>>,
    #[serde(with = "shared")]
    pub dms: Arc<Vec<SDm>>,
    /// Serveur et salon affichés à l'enregistrement.
    pub guild: Option<u64>,
    pub channel: Option<u64>,
    /// Salons non lus avec leur nombre de mentions (0 : sans mention) : les
    /// pastilles du rail dès le démarrage, remplacées à READY.
    pub unread: Vec<(u64, u32)>,
    /// Dossiers du rail, tels que les réglages les avaient.
    pub folders: Vec<SFolder>,
    /// Dernier salon consulté de chaque serveur, du moins récent au plus récent.
    pub last_in_guild: Vec<(u64, u64)>,
    /// Amis, demandes et bloqués (lot L121) : la page Amis dès le démarrage.
    #[serde(with = "shared")]
    pub relations: Arc<Vec<SRelation>>,
    /// Statut des amis et des correspondants des MP en ligne à l'enregistrement.
    #[serde(with = "shared")]
    pub presences: Arc<Vec<SPresence>>,
    /// Muets, niveaux et catégories repliées, par serveur.
    #[serde(with = "shared")]
    pub notifs: Arc<Vec<SGuildNotif>>,
    /// Du plus récemment ouvert au moins récent ; un salon dont les messages
    /// n'ont pas changé est le même (`Arc`) qu'à l'instantané précédent.
    #[serde(with = "shared_each")]
    pub chans: Vec<Arc<SChan>>,
}

/// Valeur partagée écrite et relue comme si elle ne l'était pas.
mod shared {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<T: Serialize, S: Serializer>(v: &Arc<T>, s: S) -> Result<S::Ok, S::Error> {
        (**v).serialize(s)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Arc<T>, D::Error> {
        T::deserialize(d).map(Arc::new)
    }
}

/// Liste de valeurs partagées, idem.
mod shared_each {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<T: Serialize, S: Serializer>(v: &[Arc<T>], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter().map(|a| &**a))
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Vec<Arc<T>>, D::Error> {
        Ok(Vec::<T>::deserialize(d)?.into_iter().map(Arc::new).collect())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SUser {
    pub id: u64,
    pub name: String,
    pub avatar: SAvatar,
}

/// Avatar : empreinte de l'image (texte de Discord, relu par `ImageHash::parse`)
/// et numéro de l'avatar par défaut.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SAvatar {
    /// `u` : utilisateur, `g` : icône de groupe ; propriétaire de l'image.
    pub of: Option<(char, u64)>,
    pub hash: Option<String>,
    pub default: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SGuild {
    pub id: u64,
    pub name: String,
    pub icon: Option<String>,
    pub channels: Vec<SChannel>,
    /// Rôles colorés seulement (la couleur des noms), jamais de permissions.
    pub roles: Vec<SRole>,
    /// Auteurs des messages gardés de ce serveur et leurs rôles colorés.
    pub members: Vec<(u64, Vec<u64>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SRole {
    pub id: u64,
    pub name: String,
    pub position: i32,
    pub color: u32,
}

/// Relation : `kind` vaut 1 ami, 2 bloqué, 3 demande reçue, 4 demande envoyée.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SRelation {
    pub id: u64,
    pub kind: u8,
    pub nickname: Option<String>,
    pub user: Option<SPerson>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SPerson {
    pub id: u64,
    pub name: String,
    pub username: String,
    pub avatar: SAvatar,
}

/// Présence gardée : `status` vaut `online`, `idle` ou `dnd` (hors ligne : non gardé).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SPresence {
    pub id: u64,
    pub status: String,
    pub custom: Option<String>,
}

/// Réglages de notification d'un serveur (`guild` absent : messages privés).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SGuildNotif {
    pub guild: Option<u64>,
    pub muted: bool,
    pub until: Option<i64>,
    /// Code de `Level` (0 tous, 1 mentions, 2 rien, 3 hérité).
    pub level: u8,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    pub hide_muted: bool,
    pub collapsed: Vec<u64>,
    pub channels: Vec<SChanNotif>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SChanNotif {
    pub id: u64,
    pub muted: bool,
    pub until: Option<i64>,
    pub level: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SChannel {
    pub id: u64,
    pub name: String,
    /// 0 texte, 1 annonces, 2 catégorie, 3 forum, 4 média.
    pub kind: u8,
    pub position: i32,
    pub parent: Option<u64>,
}

/// Dossier de serveurs du rail ; un serveur hors dossier est un dossier anonyme d'un seul serveur.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SFolder {
    pub id: Option<i64>,
    pub name: Option<String>,
    pub color: Option<u64>,
    pub guilds: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SDm {
    pub id: u64,
    pub name: String,
    pub last_message: u64,
    pub avatar: SAvatar,
    pub recipients: Vec<(u64, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SChan {
    pub id: u64,
    /// Des messages plus anciens existent (chargés en remontant, une fois en ligne).
    pub more: bool,
    pub msgs: Vec<SMsg>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SMsg {
    pub id: u64,
    pub guild: Option<u64>,
    pub author_id: u64,
    pub author: String,
    pub avatar: SAvatar,
    pub content: String,
    pub mentions: Vec<(u64, String)>,
    pub everyone: bool,
    pub edited: bool,
    pub files: Vec<SFile>,
    /// Réponse citée (lot L121).
    pub reply: Option<SReply>,
    /// Texte brut de l'extrait de la réponse et ses mentions.
    pub reply_raw: Option<(String, Vec<(u64, String)>)>,
    pub embeds: Vec<SEmbed>,
    pub reactions: Vec<SReaction>,
    /// Indicateurs du message (`SUPPRESS_EMBEDS`…).
    pub flags: u64,
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SReply {
    pub message_id: Option<u64>,
    pub state: SReplyState,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum SReplyState {
    Loaded { author_id: u64, author: String, excerpt: String },
    Deleted,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SEmoji {
    Unicode(String),
    Custom { id: u64, name: String, animated: bool },
}

impl Default for SEmoji {
    fn default() -> Self {
        SEmoji::Unicode(String::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SReaction {
    pub emoji: SEmoji,
    pub normal: u32,
    pub burst: u32,
    pub me: bool,
    pub me_burst: bool,
    pub burst_colors: Vec<[u8; 3]>,
}

/// Image, vignette, vidéo ou icône d'un embed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SMedia {
    pub url: String,
    pub proxy_url: Option<String>,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    pub placeholder: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SEmbedAuthor {
    pub name: String,
    pub url: Option<String>,
    pub icon: Option<SMedia>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SEmbedFooter {
    pub text: String,
    pub icon: Option<SMedia>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SEmbedField {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

/// Embed gardé : miroir des champs de l'embed du modèle.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SEmbed {
    /// 0 riche, 1 image, 2 vidéo, 3 gifv, 4 article, 5 lien, 6 autre, 7 notification du système.
    pub kind: u8,
    pub title: Option<String>,
    pub url: Option<String>,
    pub description: Option<String>,
    pub color: Option<u32>,
    pub timestamp: Option<i64>,
    pub author: Option<SEmbedAuthor>,
    pub provider: Option<(String, Option<String>)>,
    pub fields: Vec<SEmbedField>,
    pub image: Option<SMedia>,
    pub thumbnail: Option<SMedia>,
    pub video: Option<SMedia>,
    pub footer: Option<SEmbedFooter>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SFile {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub proxy_url: String,
    pub size: u64,
    pub content_type: Option<String>,
    pub width: u32,
    pub height: u32,
    pub description: Option<String>,
    pub spoiler: bool,
    pub animated: bool,
}

impl SAvatar {
    fn of(a: &Avatar) -> SAvatar {
        let (of, hash) = match a.image {
            Some(ImageRef::Avatar { user_id, hash }) => (Some(('u', user_id)), Some(hash.to_string())),
            Some(ImageRef::GroupIcon { channel_id, hash }) => (Some(('g', channel_id)), Some(hash.to_string())),
            _ => (None, None),
        };
        SAvatar { of, hash, default: a.default }
    }

    fn avatar(&self) -> Avatar {
        let hash = self.hash.as_deref().and_then(ImageHash::parse);
        let image = match (self.of, hash) {
            (Some(('u', user_id)), Some(hash)) => Some(ImageRef::Avatar { user_id, hash }),
            (Some(('g', channel_id)), Some(hash)) => Some(ImageRef::GroupIcon { channel_id, hash }),
            _ => None,
        };
        Avatar { image, default: self.default % super::model::DEFAULT_AVATARS }
    }
}

fn kind_code(k: ChannelKind) -> u8 {
    match k {
        ChannelKind::Text => 0,
        ChannelKind::Announcement => 1,
        ChannelKind::Category => 2,
        ChannelKind::Forum => 3,
        ChannelKind::Media => 4,
    }
}

fn kind_of(code: u8) -> ChannelKind {
    match code {
        1 => ChannelKind::Announcement,
        2 => ChannelKind::Category,
        3 => ChannelKind::Forum,
        4 => ChannelKind::Media,
        _ => ChannelKind::Text,
    }
}

impl SFile {
    fn of(a: &Attachment) -> SFile {
        SFile {
            id: a.id,
            name: a.name.clone(),
            url: a.url.clone(),
            proxy_url: a.proxy_url.clone(),
            size: a.size,
            content_type: a.content_type.clone(),
            width: a.width,
            height: a.height,
            description: a.description.clone(),
            spoiler: a.spoiler,
            animated: a.animated,
        }
    }

    fn attachment(&self) -> Attachment {
        let a = Attachment {
            id: self.id,
            name: self.name.clone(),
            url: self.url.clone(),
            proxy_url: self.proxy_url.clone(),
            size: self.size,
            content_type: self.content_type.clone(),
            width: self.width,
            height: self.height,
            description: self.description.clone(),
            ..Attachment::default()
        }
        .analysed(0);
        Attachment { spoiler: a.spoiler || self.spoiler, animated: a.animated || self.animated, ..a }
    }
}

/// Au plus `n` caractères de `s`.
fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

fn cut_opt(s: &Option<String>, n: usize) -> Option<String> {
    s.as_ref().map(|s| cut(s, n))
}

impl SMedia {
    fn of(m: &EmbedMedia) -> SMedia {
        SMedia { url: m.url.clone(), proxy_url: m.proxy_url.clone(), width: m.width, height: m.height, animated: m.animated, placeholder: m.placeholder.as_ref().map(|p| p.to_vec()) }
    }

    fn media(&self) -> EmbedMedia {
        let mut m = EmbedMedia::new(self.url.clone(), self.proxy_url.clone(), self.width, self.height, 0);
        m.animated = self.animated;
        m.placeholder = self.placeholder.as_ref().filter(|p| p.len() <= 64).map(|p| p.clone().into_boxed_slice());
        m
    }
}

fn embed_kind_code(k: EmbedKind) -> u8 {
    match k {
        EmbedKind::Rich => 0,
        EmbedKind::Image => 1,
        EmbedKind::Video => 2,
        EmbedKind::Gifv => 3,
        EmbedKind::Article => 4,
        EmbedKind::Link => 5,
        EmbedKind::Other => 6,
        EmbedKind::SafetyNotification => 7,
    }
}

fn embed_kind_of(code: u8) -> EmbedKind {
    match code {
        1 => EmbedKind::Image,
        2 => EmbedKind::Video,
        3 => EmbedKind::Gifv,
        4 => EmbedKind::Article,
        5 => EmbedKind::Link,
        6 => EmbedKind::Other,
        7 => EmbedKind::SafetyNotification,
        _ => EmbedKind::Rich,
    }
}

impl SEmbed {
    /// Embed gardé, chaque texte ramené aux bornes de Discord.
    fn of(e: &Embed) -> SEmbed {
        SEmbed {
            kind: embed_kind_code(e.kind),
            title: cut_opt(&e.title, 256),
            url: e.url.clone(),
            description: cut_opt(&e.description, 4096),
            color: e.color,
            timestamp: e.timestamp,
            author: e.author.as_ref().map(|a| SEmbedAuthor { name: cut(&a.name, 256), url: a.url.clone(), icon: a.icon.as_ref().map(SMedia::of) }),
            provider: e.provider.as_ref().map(|p| (cut(&p.name, 256), p.url.clone())),
            fields: e.fields.iter().take(MAX_FIELDS).map(|f| SEmbedField { name: cut(&f.name, 256), value: cut(&f.value, 1024), inline: f.inline }).collect(),
            image: e.image.as_ref().map(SMedia::of),
            thumbnail: e.thumbnail.as_ref().map(SMedia::of),
            video: e.video.as_ref().map(SMedia::of),
            footer: e.footer.as_ref().map(|f| SEmbedFooter { text: cut(&f.text, 2048), icon: f.icon.as_ref().map(SMedia::of) }),
        }
    }

    fn embed(&self) -> Embed {
        Embed {
            kind: embed_kind_of(self.kind),
            title: self.title.clone(),
            url: self.url.clone(),
            description: self.description.clone(),
            color: self.color,
            timestamp: self.timestamp,
            author: self.author.as_ref().map(|a| EmbedAuthor { name: a.name.clone(), url: a.url.clone(), icon: a.icon.as_ref().map(SMedia::media) }),
            provider: self.provider.as_ref().map(|(name, url)| EmbedProvider { name: name.clone(), url: url.clone() }),
            fields: self.fields.iter().take(MAX_FIELDS).map(|f| EmbedField { name: f.name.clone(), value: f.value.clone(), inline: f.inline }).collect(),
            image: self.image.as_ref().map(SMedia::media),
            thumbnail: self.thumbnail.as_ref().map(SMedia::media),
            video: self.video.as_ref().map(SMedia::media),
            footer: self.footer.as_ref().map(|f| EmbedFooter { text: f.text.clone(), icon: f.icon.as_ref().map(SMedia::media) }),
        }
    }
}

impl SReaction {
    fn of(r: &Reaction) -> SReaction {
        let emoji = match &r.emoji {
            Emoji::Unicode(s) => SEmoji::Unicode(cut(s, 32)),
            Emoji::Custom { id, name, animated } => SEmoji::Custom { id: *id, name: cut(name, 32), animated: *animated },
        };
        SReaction { emoji, normal: r.normal, burst: r.burst, me: r.me, me_burst: r.me_burst, burst_colors: r.burst_colors.iter().take(8).copied().collect() }
    }

    fn reaction(&self) -> Reaction {
        let emoji = match &self.emoji {
            SEmoji::Unicode(s) => Emoji::Unicode(s.clone()),
            SEmoji::Custom { id, name, animated } => Emoji::Custom { id: *id, name: name.clone(), animated: *animated },
        };
        Reaction { emoji, normal: self.normal, burst: self.burst, me: self.me, me_burst: self.me_burst, burst_colors: self.burst_colors.clone() }
    }
}

impl SReply {
    fn of(r: &ReplyRef) -> SReply {
        let state = match &r.state {
            ReplyState::Loaded { author_id, author, excerpt } => SReplyState::Loaded { author_id: *author_id, author: cut(author, 100), excerpt: cut(excerpt, MAX_EXCERPT) },
            ReplyState::Deleted => SReplyState::Deleted,
            ReplyState::Unknown => SReplyState::Unknown,
        };
        SReply { message_id: r.message_id, state }
    }

    fn reply(&self) -> ReplyRef {
        let state = match &self.state {
            SReplyState::Loaded { author_id, author, excerpt } => ReplyState::Loaded { author_id: *author_id, author: author.clone(), excerpt: excerpt.clone() },
            SReplyState::Deleted => ReplyState::Deleted,
            SReplyState::Unknown => ReplyState::Unknown,
        };
        ReplyRef { message_id: self.message_id, state }
    }
}

impl SMsg {
    pub(crate) fn of(m: &Message, raw: Option<&String>) -> SMsg {
        SMsg {
            id: m.id,
            guild: m.guild_id,
            author_id: m.author_id,
            author: m.author.clone(),
            avatar: SAvatar::of(&m.author_avatar),
            content: raw.unwrap_or(&m.content).clone(),
            mentions: m.mentions.clone(),
            everyone: m.mention_everyone,
            edited: m.edited,
            files: m.attachments.iter().map(SFile::of).collect(),
            reply: m.meta.reply.as_deref().map(SReply::of),
            reply_raw: m.meta.reply_raw.as_deref().map(|(text, mentions)| (cut(text, MAX_RAW_EXCERPT), mentions.iter().take(25).map(|(id, name)| (*id, cut(name, 100))).collect())),
            embeds: m.embeds.iter().take(MAX_EMBEDS).map(SEmbed::of).collect(),
            reactions: m.meta.reactions.iter().take(MAX_REACTIONS).map(SReaction::of).collect(),
            flags: m.meta.flags,
            pinned: m.meta.pinned,
        }
    }

    /// Message affichable : sa réponse citée, ses embeds et ses réactions
    /// reviennent comme ils étaient ; la page fraîche les met à jour.
    pub fn message(&self, channel_id: u64) -> Message {
        let meta = MessageMeta {
            reactions: self.reactions.iter().take(MAX_REACTIONS).map(SReaction::reaction).collect(),
            reply: self.reply.as_ref().map(|r| Box::new(r.reply())),
            reply_raw: self.reply_raw.clone().map(Box::new),
            flags: self.flags,
            pinned: self.pinned,
            ..Default::default()
        };
        Message {
            id: self.id,
            channel_id,
            guild_id: self.guild,
            author_id: self.author_id,
            author: self.author.clone(),
            author_avatar: self.avatar.avatar(),
            content: self.content.clone(),
            attachments: self.files.iter().map(SFile::attachment).collect(),
            embeds: self.embeds.iter().take(MAX_EMBEDS).map(SEmbed::embed).collect(),
            mentions: self.mentions.clone(),
            mention_everyone: self.everyone,
            edited: self.edited,
            system: None,
            meta,
        }
    }
}

impl SPerson {
    fn of(p: &Person) -> SPerson {
        SPerson { id: p.id, name: cut(&p.name, 100), username: cut(&p.username, 100), avatar: SAvatar::of(&p.avatar) }
    }

    fn person(&self) -> Person {
        Person { id: self.id, name: self.name.clone(), username: self.username.clone(), avatar: self.avatar.avatar() }
    }
}

fn rel_code(k: RelKind) -> u8 {
    match k {
        RelKind::Friend => 1,
        RelKind::Blocked => 2,
        RelKind::Incoming => 3,
        RelKind::Outgoing => 4,
        RelKind::Other => 0,
    }
}

impl SRelation {
    fn of(r: &Relation) -> Option<SRelation> {
        let kind = rel_code(r.kind);
        (kind != 0).then(|| SRelation { id: r.id, kind, nickname: cut_opt(&r.nickname, 100), user: r.user.as_ref().map(SPerson::of) })
    }

    fn relation(&self) -> Option<Relation> {
        let kind = match self.kind {
            1 => RelKind::Friend,
            2 => RelKind::Blocked,
            3 => RelKind::Incoming,
            4 => RelKind::Outgoing,
            _ => return None,
        };
        Some(Relation { id: self.id, kind, nickname: self.nickname.clone(), ignored: false, stranger: false, user: self.user.as_ref().map(SPerson::person) })
    }
}

impl SPresence {
    fn presence(&self) -> Option<(u64, Presence)> {
        let status = match self.status.as_str() {
            "online" => Status::Online,
            "idle" => Status::Idle,
            "dnd" => Status::Dnd,
            _ => return None,
        };
        let activities = self
            .custom
            .iter()
            .filter(|t| !t.is_empty())
            .map(|t| PActivity { kind: ActivityKind::Custom, name: "Custom Status".into(), details: None, state: Some(cut(t, MAX_CUSTOM)), emoji: None, start_ms: None, rich: None })
            .collect();
        Some((self.id, Presence { status, client: ClientStatus::default(), activities }))
    }
}

fn status_word(s: Status) -> Option<&'static str> {
    match s {
        Status::Online => Some("online"),
        Status::Idle => Some("idle"),
        Status::Dnd => Some("dnd"),
        Status::Offline => None,
    }
}

fn mute_of(muted: bool, until: Option<i64>) -> Mute {
    Mute { on: muted, until_ms: until }
}

impl SGuildNotif {
    /// Réglages à garder, `None` s'il n'y a rien d'autre que les valeurs par défaut.
    /// Un muet déjà échu à `now_ms` n'est pas gardé.
    fn of(g: &GuildNotif, now_ms: i64) -> Option<SGuildNotif> {
        let default_level = GuildNotif::new(g.guild).level;
        let mut channels: Vec<SChanNotif> = g
            .channels
            .iter()
            .filter_map(|(id, c)| {
                let muted = c.mute.active(now_ms);
                (muted || c.level != Level::Inherit).then(|| SChanNotif { id: *id, muted, until: c.mute.until_ms.filter(|_| muted), level: c.level.code() })
            })
            .collect();
        channels.sort_unstable_by_key(|c| c.id);
        channels.truncate(MAX_NOTIF_CHANNELS);
        let mut collapsed: Vec<u64> = g.collapsed.iter().copied().collect();
        collapsed.sort_unstable();
        collapsed.truncate(MAX_NOTIF_CHANNELS);
        let muted = g.mute.active(now_ms);
        let s = SGuildNotif {
            guild: g.guild,
            muted,
            until: g.mute.until_ms.filter(|_| muted),
            level: g.level.code(),
            suppress_everyone: g.suppress_everyone,
            suppress_roles: g.suppress_roles,
            hide_muted: g.hide_muted,
            collapsed,
            channels,
        };
        let plain = !s.muted && g.level == default_level && !s.suppress_everyone && !s.suppress_roles && !s.hide_muted && s.collapsed.is_empty() && s.channels.is_empty();
        (!plain).then_some(s)
    }

    fn notif(&self) -> GuildNotif {
        let mut g = GuildNotif::new(self.guild);
        g.mute = mute_of(self.muted, self.until);
        g.level = Level::from_code(self.level);
        g.suppress_everyone = self.suppress_everyone;
        g.suppress_roles = self.suppress_roles;
        g.hide_muted = self.hide_muted;
        g.collapsed = self.collapsed.iter().copied().collect();
        g.channels = self
            .channels
            .iter()
            .take(MAX_NOTIF_CHANNELS)
            .map(|c| (c.id, ChannelNotif { mute: mute_of(c.muted, c.until), level: Level::from_code(c.level), flags: 0 }))
            .collect();
        g
    }
}

/// Ce que les instantanés successifs d'une session ont en commun : la liste
/// des serveurs et salons, celle des MP et chaque salon ne sont refaits que
/// si leur empreinte (ou la version du salon) a changé ; sinon l'instantané
/// reprend le même `Arc`. Un seul message nouveau ne recopie donc que son
/// salon, et plus les noms de tous les salons du compte. Les parties du lot
/// L121 suivent la même règle : relations (révision des relations),
/// présences et réglages (même contenu que la capture précédente).
#[derive(Default)]
pub struct Capture {
    guilds: Option<(u64, Arc<Vec<SGuild>>)>,
    dms: Option<(u64, Arc<Vec<SDm>>)>,
    relations: Option<(u64, Arc<Vec<SRelation>>)>,
    presences: Option<Arc<Vec<SPresence>>>,
    notifs: Option<Arc<Vec<SGuildNotif>>>,
    /// Version, nombre de messages et « plus anciens existent » du salon à l'instantané précédent.
    chans: HashMap<u64, (ChanKey, Arc<SChan>)>,
}

type ChanKey = (Rev, usize, bool);

/// Auteurs des messages gardés de chaque serveur, avec leurs rôles colorés.
type Members = BTreeMap<u64, Vec<(u64, Vec<u64>)>>;

/// Rôles colorés d'un serveur (la couleur des noms), les plus hauts d'abord.
fn colored_roles(g: &Guild) -> impl Iterator<Item = &Role> {
    g.roles.iter().filter(|r| r.color != 0).take(MAX_ROLES)
}

/// Empreinte des serveurs et salons tels qu'un instantané les garderait.
fn guilds_hash(store: &Store, members: &Members) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for g in &store.guilds {
        (g.id, &g.name, g.icon, g.channels.len()).hash(&mut h);
        for c in &g.channels {
            (c.id, &c.name, kind_code(c.kind), c.position, c.parent, store.is_hidden(c.id)).hash(&mut h);
        }
        for r in colored_roles(g) {
            (r.id, &r.name, r.color, r.position).hash(&mut h);
        }
    }
    members.hash(&mut h);
    h.finish()
}

fn dms_hash(store: &Store) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for d in &store.dms {
        (d.id, &d.name, d.last_message, d.avatar.image, d.avatar.default, &d.recipients).hash(&mut h);
    }
    h.finish()
}

/// Auteurs des messages gardés (les plus récents de chaque salon) et leurs
/// rôles colorés, serveur par serveur : au plus [`MAX_MEMBERS`] par serveur.
fn members_of(store: &Store, open: &[(u64, &ChanState)]) -> Members {
    let colored: HashMap<u64, HashSet<u64>> = store.guilds.iter().map(|g| (g.id, colored_roles(g).map(|r| r.id).collect::<HashSet<u64>>())).filter(|(_, c)| !c.is_empty()).collect();
    if colored.is_empty() {
        return Members::new();
    }
    let people = store.people.lock();
    let mut seen: BTreeMap<u64, BTreeMap<u64, Vec<u64>>> = BTreeMap::new();
    for (_, cs) in open {
        for m in cs.msgs.iter().rev().take(MAX_PER_CHANNEL) {
            let Some(g) = m.guild_id.filter(|g| colored.contains_key(g)) else { continue };
            let by = seen.entry(g).or_default();
            if by.len() >= MAX_MEMBERS || by.contains_key(&m.author_id) {
                continue;
            }
            let roles: Vec<u64> = people.roles_of(g, m.author_id).unwrap_or_default().iter().copied().filter(|r| colored[&g].contains(r)).collect();
            if !roles.is_empty() {
                by.insert(m.author_id, roles);
            }
        }
    }
    seen.into_iter().filter(|(_, by)| !by.is_empty()).map(|(g, by)| (g, by.into_iter().collect())).collect()
}

impl Capture {
    /// Instantané du magasin ; `None` avant toute session (rien à garder).
    pub fn snapshot(&mut self, store: &Store) -> Option<Snapshot> {
        let me = store.me.as_ref()?;
        let mut open: Vec<(u64, &ChanState)> = store
            .chans
            .iter()
            .filter(|(id, cs)| cs.loaded && !cs.history_denied && !cs.msgs.is_empty() && store.channel_exists(**id) && !store.is_hidden(**id))
            .map(|(id, cs)| (*id, cs))
            .collect();
        // Le salon affiché d'abord, puis du plus récemment ouvert au moins récent.
        open.sort_by_key(|(id, cs)| (Some(*id) != store.channel, std::cmp::Reverse(cs.last_view), *id));
        open.truncate(MAX_CHANNELS);
        let members = members_of(store, &open);
        let sig = guilds_hash(store, &members);
        let guilds = match &self.guilds {
            Some((s, v)) if *s == sig => v.clone(),
            _ => {
                let v = Arc::new(
                    store
                        .guilds
                        .iter()
                        .map(|g| SGuild {
                            id: g.id,
                            name: g.name.clone(),
                            icon: match g.icon {
                                Some(ImageRef::GuildIcon { hash, .. }) => Some(hash.to_string()),
                                _ => None,
                            },
                            channels: g
                                .channels
                                .iter()
                                .filter(|c| !store.is_hidden(c.id))
                                .map(|c| SChannel { id: c.id, name: c.name.clone(), kind: kind_code(c.kind), position: c.position, parent: c.parent })
                                .collect(),
                            roles: colored_roles(g).map(|r| SRole { id: r.id, name: cut(&r.name, 100), position: r.position, color: r.color }).collect(),
                            members: members.get(&g.id).cloned().unwrap_or_default(),
                        })
                        .collect::<Vec<_>>(),
                );
                self.guilds = Some((sig, v.clone()));
                v
            }
        };
        let sig = dms_hash(store);
        let dms = match &self.dms {
            Some((s, v)) if *s == sig => v.clone(),
            _ => {
                let v = Arc::new(
                    store
                        .dms
                        .iter()
                        .map(|d| SDm { id: d.id, name: d.name.clone(), last_message: d.last_message, avatar: SAvatar::of(&d.avatar), recipients: d.recipients.clone() })
                        .collect::<Vec<_>>(),
                );
                self.dms = Some((sig, v.clone()));
                v
            }
        };
        let rev = store.relations.rev();
        let relations = match &self.relations {
            Some((r, v)) if *r == rev => v.clone(),
            _ => {
                let v = Arc::new(store.relations.startup_list().iter().filter_map(SRelation::of).collect::<Vec<_>>());
                self.relations = Some((rev, v.clone()));
                v
            }
        };
        // Présences des amis et des correspondants des MP : en ligne seulement,
        // statut et statut personnalisé, jamais une activité.
        let mut ids: Vec<u64> = relations.iter().filter(|r| r.kind == 1).map(|r| r.id).chain(dms.iter().flat_map(|d| d.recipients.iter().map(|(id, _)| *id))).collect();
        ids.sort_unstable();
        ids.dedup();
        let presences: Vec<SPresence> = {
            let people = store.people.lock();
            ids.iter()
                .filter_map(|id| {
                    let (status, custom) = people.startup_presence(*id)?;
                    Some(SPresence { id: *id, status: status_word(status)?.to_string(), custom: custom.map(|t| cut(&t, MAX_CUSTOM)) })
                })
                .take(MAX_PRESENCES)
                .collect()
        };
        let presences = match self.presences.take() {
            Some(old) if *old == presences => old,
            _ => Arc::new(presences),
        };
        self.presences = Some(presences.clone());
        let now = super::store::now_ms();
        let mut notifs: Vec<SGuildNotif> = store.account.notifs.by_guild.values().filter_map(|g| SGuildNotif::of(g, now)).collect();
        notifs.sort_unstable_by_key(|g| g.guild);
        notifs.truncate(MAX_NOTIF_GUILDS);
        let notifs = match self.notifs.take() {
            Some(old) if *old == notifs => old,
            _ => Arc::new(notifs),
        };
        self.notifs = Some(notifs.clone());
        let mut cache = std::mem::take(&mut self.chans);
        let chans: Vec<Arc<SChan>> = open
            .into_iter()
            .map(|(id, cs)| {
                let key = (cs.rev, cs.msgs.len(), cs.more);
                if let Some((k, c)) = cache.remove(&id).filter(|(k, _)| *k == key) {
                    self.chans.insert(id, (k, c.clone()));
                    return c;
                }
                let keep: Vec<&Message> = cs.msgs.iter().filter(|m| m.system.is_none() && !m.meta.is_gone()).collect();
                let skip = keep.len().saturating_sub(MAX_PER_CHANNEL);
                let c = Arc::new(SChan { id, more: cs.more || skip > 0, msgs: keep[skip..].iter().map(|m| SMsg::of(m, cs.stamped.get(&m.id))).collect() });
                self.chans.insert(id, (key, c.clone()));
                c
            })
            .collect();
        let (unread, folders, last_in_guild) = store.startup_state();
        Some(Snapshot {
            version: VERSION,
            me: SUser { id: me.id, name: me.name.clone(), avatar: SAvatar::of(&me.avatar) },
            guilds,
            dms,
            guild: store.guild,
            channel: store.channel,
            unread,
            folders,
            last_in_guild,
            relations,
            presences,
            notifs,
            chans,
        })
    }
}

impl Snapshot {
    /// Instantané du magasin ; `None` avant toute session (rien à garder).
    pub fn capture(store: &Store) -> Option<Snapshot> {
        Capture::default().snapshot(store)
    }

    /// Texte à enregistrer, sous [`MAX_BYTES`]. Tant qu'il dépasse : les salons
    /// les moins récents partent d'abord, puis (cas extrême) les présences,
    /// les membres, les relations au-delà des amis, les amis, les réglages,
    /// les rôles, enfin les serveurs et les MP. Le résultat ne dépasse jamais
    /// [`MAX_BYTES`].
    pub fn encode(mut self) -> Vec<u8> {
        let mut stage = 0;
        loop {
            let bytes = serde_json::to_vec(&self).unwrap_or_default();
            if bytes.len() <= MAX_BYTES {
                return bytes;
            }
            if !self.chans.is_empty() {
                // Retrait par moitié de l'excédent estimé : pas de boucle quadratique.
                let over = bytes.len() - MAX_BYTES;
                let per = bytes.len() / self.chans.len().max(1);
                let drop = (over / per.max(1)).max(1).min(self.chans.len());
                self.chans.truncate(self.chans.len() - drop);
                continue;
            }
            match stage {
                0 => self.presences = Arc::default(),
                1 => Arc::make_mut(&mut self.guilds).iter_mut().for_each(|g| g.members.clear()),
                2 => Arc::make_mut(&mut self.relations).retain(|r| r.kind == 1),
                3 => self.relations = Arc::default(),
                4 => self.notifs = Arc::default(),
                5 => Arc::make_mut(&mut self.guilds).iter_mut().for_each(|g| g.roles.clear()),
                _ => {
                    self.guilds = Arc::default();
                    self.dms = Arc::default();
                    self.unread.clear();
                    self.last_in_guild.clear();
                    self.folders.clear();
                    return serde_json::to_vec(&self).unwrap_or_default();
                }
            }
            stage += 1;
        }
    }

    /// Relit un instantané ; abîmé ou d'une version inconnue : `None`. La
    /// version 2 (sans relations, présences, réglages ni rôles) est relue.
    pub fn decode(bytes: &[u8]) -> Option<Snapshot> {
        let s: Snapshot = serde_json::from_slice(bytes).ok()?;
        ((OLDEST..=VERSION).contains(&s.version) && s.me.id != 0).then_some(s)
    }

    pub fn user(&self) -> User {
        User { id: self.me.id, name: self.me.name.clone(), avatar: self.me.avatar.avatar() }
    }

    pub fn guild_models(&self) -> Vec<Guild> {
        self.guilds
            .iter()
            .map(|g| {
                let channels = g
                    .channels
                    .iter()
                    // Hors ligne, permissions inconnues : `None` garde le salon visible.
                    .map(|c| Channel { id: c.id, name: c.name.clone(), kind: kind_of(c.kind), position: c.position, parent: c.parent, overwrites: None, slowmode: 0 })
                    .collect();
                let mut model = Guild::new(g.id, g.name.clone(), channels);
                model.icon = g.icon.as_deref().and_then(ImageHash::parse).map(|hash| ImageRef::GuildIcon { guild_id: g.id, hash });
                // Rôles colorés sans permissions : ni propriétaire ni permissions ne sont
                // connus, `base_permissions` reste `None` et les salons restent visibles.
                model.roles = g.roles.iter().take(MAX_ROLES).map(|r| Role { id: r.id, name: r.name.clone(), color: r.color, position: r.position, permissions: Permissions::NONE, mentionable: false }).collect();
                model.roles_unreadable = true;
                model
            })
            .collect()
    }

    pub fn dm_models(&self) -> Vec<Dm> {
        self.dms
            .iter()
            .map(|d| Dm { id: d.id, name: d.name.clone(), last_message: d.last_message, avatar: d.avatar.avatar(), recipients: d.recipients.clone() })
            .collect()
    }
}

/// Auteurs des messages gardés d'un serveur et leurs rôles colorés (serveur, [(auteur, rôles)]).
pub type GuildMembers = (u64, Vec<(u64, Vec<u64>)>);

/// Instantané déjà converti en modèles (lot C9) : la conversion (un millier
/// de messages, tous les salons) se fait dans le fil de l'historique, et
/// l'image qui l'affiche ne fait plus que le ranger dans le magasin.
#[derive(Debug)]
pub struct Prepared {
    pub me: User,
    pub guilds: Vec<Guild>,
    pub dms: Vec<Dm>,
    pub guild: Option<u64>,
    pub channel: Option<u64>,
    pub unread: Vec<(u64, u32)>,
    pub folders: Vec<Folder>,
    pub last_in_guild: Vec<(u64, u64)>,
    /// Amis, demandes et bloqués (lot L121).
    pub relations: Vec<Relation>,
    /// Présences des amis et des correspondants des MP.
    pub presences: Vec<(u64, Presence)>,
    /// Réglages de notification de départ.
    pub notifs: Vec<GuildNotif>,
    /// Auteurs des messages gardés d'un serveur et leurs rôles colorés.
    pub members: Vec<GuildMembers>,
    /// Salon, reste-t-il plus ancien, messages triés sans doublon ; du plus
    /// récemment ouvert au moins récent.
    pub chans: Vec<(u64, bool, Vec<Message>)>,
}

impl Snapshot {
    pub fn prepare(&self) -> Prepared {
        let chans = self
            .chans
            .iter()
            .map(|c| {
                let mut msgs: Vec<Message> = c.msgs.iter().map(|m| m.message(c.id)).collect();
                msgs.sort_by_key(|m| m.id);
                msgs.dedup_by_key(|m| m.id);
                (c.id, c.more, msgs)
            })
            .collect();
        Prepared {
            me: self.user(),
            guilds: self.guild_models(),
            dms: self.dm_models(),
            guild: self.guild,
            channel: self.channel,
            unread: self.unread.iter().take(MAX_UNREAD).copied().collect(),
            folders: self.folders.iter().map(|f| Folder { id: f.id, name: f.name.clone(), color: f.color, guilds: f.guilds.clone() }).collect(),
            last_in_guild: self.last_in_guild.iter().take(super::store::MAX_LAST_IN_GUILD).copied().collect(),
            relations: self.relations.iter().take(MAX_RELATIONS).filter_map(SRelation::relation).collect(),
            presences: self.presences.iter().take(MAX_PRESENCES).filter_map(SPresence::presence).collect(),
            notifs: self.notifs.iter().take(MAX_NOTIF_GUILDS).map(SGuildNotif::notif).collect(),
            members: self.guilds.iter().filter(|g| !g.members.is_empty()).map(|g| (g.id, g.members.iter().take(MAX_MEMBERS).cloned().collect())).collect(),
            chans,
        }
    }
}

/// Instantané affiché avant READY, et pour quel compte (`Store::offline`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub user: Option<u64>,
}
