//! MP non lus en haut du rail des serveurs : la liste montrée (avec le titre
//! de chaque entrée et son avatar), gardée d'une image à l'autre et refaite
//! seulement quand les non-lus, les comptes ou la liste des MP changent
//! (`Store::unread_rev`, `Relations::rev`, la langue, le salon vocal où je suis). Les entrées qui partent
//! restent le temps de leur sortie animée (`Entry::leaving`).

use crate::i18n::Lang;
use crate::state::model::Avatar;
use crate::state::voice::MyVoice;
use crate::state::{Rev, Store};

/// Durée de l'apparition et de la disparition d'une entrée (courbe de sortie douce).
pub(super) const SECS: f32 = 0.2;
/// Échelle de départ d'une entrée qui apparaît, et d'arrivée de celle qui part.
pub(super) const SCALE0: f32 = 0.5;

/// Comment une entrée neuve commence : par son apparition, ou d'un coup
/// (premier affichage, fenêtre sans le focus, animations réduites).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Intro {
    #[default]
    Done,
    Grow,
    Snap,
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub channel: u64,
    pub count: u32,
    /// Nom du MP (infobulle, nom accessible, initiales).
    pub title: String,
    pub avatar: Avatar,
    /// Sortante : plus cliquable ni annoncée, retirée une fois sa sortie finie.
    pub leaving: bool,
    pub intro: Intro,
    /// C'est le MP de mon appel : pastille d'appel au coin, entrée gardée même sans non-lu.
    pub call: bool,
}

#[derive(Default)]
pub(super) struct RailDms {
    key: Option<(Rev, u64, Lang, Option<MyVoice>)>,
    /// Vrai une fois le premier affichage passé : avant, rien ne s'anime.
    primed: bool,
    pub entries: Vec<Entry>,
    /// Un MP non lu n'est pas dans la liste (non-lu sans compte, ou au-delà de
    /// `RAIL_DMS_MAX`) : le bouton d'accueil garde sa marque « non lu ».
    pub unlisted_unread: bool,
}

impl RailDms {
    /// Refait la liste si quelque chose a changé ; sinon ne fait rien (ni
    /// parcours ni allocation). `animate` : la fenêtre a le focus et les
    /// animations ne sont pas réduites. `title` : nom d'un MP.
    pub(super) fn refresh(&mut self, store: &Store, lang: Lang, animate: bool, title: impl Fn(u64) -> String) {
        let key = (store.unread_rev(), store.relations.rev(), lang, store.voice.me);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        let animate = animate && self.primed;
        // Les entrées présentes au premier affichage (READY compris) ne s'animent pas.
        self.primed |= store.me.is_some();
        let list = store.rail_dms();
        let call = store.voice.me.filter(|m| m.guild_id.is_none()).map(|m| m.channel_id);
        let old = std::mem::take(&mut self.entries);
        let avatar = |c: u64| store.dms.iter().find(|d| d.id == c).map_or_else(|| Avatar::default_for(c), |d| d.avatar);
        let mut next: Vec<Entry> = list
            .iter()
            .map(|&(channel, count)| {
                let intro = match old.iter().find(|e| e.channel == channel) {
                    // Déjà là (ou en train de partir : elle reprend d'où elle en est).
                    Some(_) => Intro::Done,
                    None if animate => Intro::Grow,
                    None => Intro::Snap,
                };
                Entry { channel, count, title: title(channel), avatar: avatar(channel), leaving: false, intro, call: call == Some(channel) }
            })
            .collect();
        if animate {
            // Les entrées retirées sortent à leur ancienne place, tant que leur MP existe.
            for (i, e) in old.iter().enumerate() {
                if next.iter().all(|n| n.channel != e.channel) && store.dms.iter().any(|d| d.id == e.channel) {
                    next.insert(i.min(next.len()), Entry { leaving: true, intro: Intro::Done, ..e.clone() });
                }
            }
        }
        self.entries = next;
        self.unlisted_unread = store.dms.iter().any(|d| store.unread().contains(&d.id) && !list.iter().any(|(c, _)| *c == d.id) && !store.dm_muted(d.id));
    }

    /// Retire les entrées sortantes dont la sortie est finie.
    pub(super) fn forget(&mut self, gone: &[u64]) {
        if !gone.is_empty() {
            self.entries.retain(|e| !(e.leaving && gone.contains(&e.channel)));
        }
    }
}
