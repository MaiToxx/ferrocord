//! Historique hors ligne côté magasin (lot H) : un instantané relu du disque
//! est affiché avant READY, puis la session neuve le remplace sans vider
//! l'écran. Module enfant de `store` (salons et permissions sont privés).

use super::{ChanState, Store, MAX_LAST_IN_GUILD};
use crate::state::offline::{Prepared, SFolder, Shown, Snapshot, Startup, MAX_UNREAD};
use std::collections::HashMap;
use std::time::{Duration, Instant};

impl Store {
    /// Affiche un instantané relu du disque. Refusé (`false`) une fois la
    /// session ouverte (READY arrivé) ou pour un autre compte que celui-ci :
    /// les données fraîches priment toujours.
    pub fn apply_offline(&mut self, snap: Snapshot) -> bool {
        self.apply_prepared(snap.prepare())
    }

    /// Comme [`Store::apply_offline`], l'instantané déjà converti (dans le
    /// fil de l'historique, lot C9).
    pub fn apply_prepared(&mut self, snap: Prepared) -> bool {
        if self.me.is_some() || snap.me.id == 0 {
            return false;
        }
        let me_id = snap.me.id;
        self.me = Some(snap.me);
        self.guilds = snap.guilds;
        self.dms = snap.dms;
        self.unread_rev.bump();
        self.offline = Shown { user: Some(me_id) };
        self.refresh_permissions();
        // Parties du lot L121, posées avant tout le reste : réglages de notification
        // (muets), relations, présences et rôles des auteurs. Rien n'en part au
        // réseau et READY remplace tout (`offline_ready`).
        self.account.show_startup_notifs(snap.notifs);
        self.relations.show_startup(snap.relations);
        self.keep_friend_presences();
        {
            let mut people = self.people.lock();
            people.seed_presences(snap.presences);
            for (g, list) in snap.members {
                people.seed_members(g, list);
            }
        }
        let now = Instant::now();
        for (i, (id, more, msgs)) in snap.chans.into_iter().enumerate() {
            if !self.channel_exists(id) {
                continue;
            }
            let mut cs = ChanState {
                msgs: msgs.into(),
                loaded: true,
                more,
                offline: true,
                // Ordre d'origine gardé pour l'éviction et le prochain instantané.
                last_view: now.checked_sub(Duration::from_micros(i as u64 + 1)),
                ..Default::default()
            };
            cs.recount();
            self.chans.insert(id, cs);
        }
        let place = snap.channel.filter(|c| self.channel_exists(*c) && !self.is_hidden(*c));
        match (snap.guild, place) {
            (Some(g), Some(c)) if self.guilds.iter().any(|x| x.id == g && x.channels.iter().any(|ch| ch.id == c)) => {
                self.guild = Some(g);
                self.channel = Some(c);
            }
            (None, Some(c)) if self.dms.iter().any(|d| d.id == c) => {
                self.guild = None;
                self.channel = Some(c);
            }
            (g, _) => {
                self.guild = g.filter(|g| self.guilds.iter().any(|x| x.id == *g));
                self.channel = None;
            }
        }
        // Pastilles, dossiers et derniers salons dès le démarrage (lot L81) : lus
        // seulement, remplacés à READY. Le salon affiché n'est pas non lu.
        for (c, n) in snap.unread {
            if self.channel_exists(c) && self.channel != Some(c) {
                self.mark_unread(c, n > 0);
                self.set_mention_count(c, n);
            }
        }
        self.account.show_startup_folders(snap.folders);
        self.last_in_guild.clear();
        for (g, c) in snap.last_in_guild.into_iter().take(MAX_LAST_IN_GUILD) {
            self.last_in_guild.set(g, c);
        }
        true
    }

    /// Ce que l'instantané garde en plus des messages (lot L81) : salons non lus et
    /// leurs mentions (ceux qui en ont d'abord, au plus `MAX_UNREAD`), dossiers de
    /// serveurs du rail, dernier salon consulté de chaque serveur.
    pub(crate) fn startup_state(&self) -> Startup {
        let mut unread: Vec<(u64, u32)> = self.unread.iter().map(|c| (*c, self.mention_count(*c))).collect();
        unread.sort_unstable_by_key(|(c, n)| (*n == 0, *c));
        unread.truncate(MAX_UNREAD);
        let folders = self.account.snapshot().folders.iter().map(|f| SFolder { id: f.id, name: f.name.clone(), color: f.color, guilds: f.guilds.clone() }).collect();
        (unread, folders, self.last_in_guild.pairs())
    }

    /// Empreinte de ce que `startup_state` garderait : l'instantané est refait quand elle change.
    pub(crate) fn startup_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.unread_rev.hash(&mut h);
        self.last_in_guild.pairs().hash(&mut h);
        for f in &self.account.snapshot().folders {
            (f.id, &f.name, f.color, &f.guilds).hash(&mut h);
        }
        // Amis, demandes, bloqués et réglages de notification (lot L121) ; pas les
        // présences, qui changent sans cesse : elles partent avec le prochain
        // enregistrement dû.
        self.relations.rev().hash(&mut h);
        self.notifs_signature().hash(&mut h);
        h.finish()
    }

    /// Empreinte des réglages de notification que l'instantané garde, sans ordre
    /// et sans allocation ; un muet qui s'achève la fait changer.
    fn notifs_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let now = super::now_ms();
        let mix = |v: &dyn Fn(&mut std::collections::hash_map::DefaultHasher)| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            v(&mut h);
            h.finish()
        };
        self.account
            .notifs
            .by_guild
            .values()
            .map(|g| {
                let chans = g.channels.iter().fold(0u64, |a, (id, c)| a.wrapping_add(mix(&|h| (*id, c.mute.active(now), c.mute.until_ms, c.level.code()).hash(h))));
                let collapsed = g.collapsed.iter().fold(0u64, |a, c| a.wrapping_add(*c));
                mix(&|h| (g.guild, g.mute.active(now), g.mute.until_ms, g.level.code(), g.suppress_everyone, g.suppress_roles, g.hide_muted, collapsed, g.collapsed.len(), chans).hash(h))
            })
            .fold(0u64, u64::wrapping_add)
    }

    /// Instantané affiché, et pour quel compte (avant READY seulement).
    pub fn offline_shown(&self) -> Option<u64> {
        self.offline.user
    }

    /// À READY : pour un autre compte, les salons sont vidés. Pour le même
    /// compte (instantané affiché, ou session précédente qui se rouvre :
    /// veille, reprise refusée), ils restent à l'écran, marqués à recharger :
    /// la page fraîche les remplace à son arrivée, sans écran vide, et les
    /// autres salons gardés gardent leurs messages et leur position.
    /// `same_account` : le compte de ce READY est celui d'avant.
    pub(super) fn offline_ready(&mut self, same_account: bool) {
        // Les pastilles de l'instantané n'étaient qu'une avance : celles de Discord les remplacent.
        if self.offline.user.is_some() {
            self.unread.clear();
            self.mentioned.clear();
            self.mention_counts.clear();
            self.unread_index.clear();
            self.unread_from.clear();
            self.unread_rev.bump();
        }
        let shown = self.offline.user.is_some();
        let same = same_account;
        self.offline = Shown::default();
        if shown {
            // Amis, réglages de notification et rôles de l'instantané ne sont qu'une avance (lot
            // L121), pour le même compte comme pour un autre : ceux de Discord suivent dans le
            // même passage de paquets (réglages, puis relations). Les rôles partent avec les
            // serveurs ; les présences non réécrites, avec la purge de la session neuve.
            self.relations.clear_startup();
            self.account.clear_startup_notifs();
            self.people.lock().drop_seeded(!same);
        }
        if !same {
            if shown {
                // Instantané d'un autre compte : ni ses derniers salons ni ses dossiers ne restent.
                self.last_in_guild.clear();
                self.account.clear_startup_folders();
            }
            self.chans.clear();
            return;
        }
        let kept: HashMap<u64, ChanState> = std::mem::take(&mut self.chans)
            .into_iter()
            .filter(|(_, cs)| !cs.history_denied && !cs.msgs.is_empty())
            .map(|(id, mut cs)| {
                cs.offline = true;
                // Les requêtes d'historique ne dépendent pas de la session de la
                // passerelle : une dernière page déjà en route arrivera encore, et
                // garde son journal. Sinon (aucune demande, ou un saut dont la page
                // est abandonnée ici), le salon ouvert redemande sa dernière page
                // (`ensure_history`).
                let latest_in_flight = cs.loading && cs.asked_around.is_none();
                if !latest_in_flight {
                    cs.loading = false;
                    cs.since_ask = None;
                }
                cs.asked_older = None;
                cs.asked_newer = None;
                cs.asked_around = None;
                cs.skip_present = false;
                (id, cs)
            })
            .collect();
        self.chans = kept;
    }
}

#[cfg(test)]
mod tests {
    use crate::state::model::{Channel, ChannelKind, Dm, Embed, EmbedField, EmbedMedia, Guild, Message, Role, User};
    use crate::state::offline::{Capture, Snapshot};
    use crate::state::people::{Activity, ActivityKind, ClientStatus, MemberInfo, Presence, Status};
    use crate::state::perms::Permissions;
    use crate::state::relations::{FriendTab, Person, RelKind, Relation, RelationsCmd, RelationsEvent, RelationsNotice};
    use crate::state::social::{Emoji, Reaction, ReplyRef, ReplyState, SocialEvent};
    use crate::state::usersettings::notif::{Change, ChannelNotif, GuildNotif, Level, Mute};
    use crate::state::usersettings::{AccountEvent, Refusal};
    use crate::state::{Cmd, Event, Store, HISTORY_PAGE};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const FRIEND: u64 = 5_000_000_000_000_000_001;
    const PENDING: u64 = 5_000_000_000_000_000_002;
    const ROLE: u64 = 6_000_000_000_000_000_001;
    /// Auteur des messages de `msg`.
    const AUTHOR: u64 = 7;
    const G2: u64 = 2_000_000_000_000_000_002;
    const CH2: u64 = 3_000_000_000_000_000_003;
    const ME: u64 = 1_000_000_000_000_000_001;
    const G: u64 = 2_000_000_000_000_000_001;
    const CHAN: u64 = 3_000_000_000_000_000_001;
    const OTHER: u64 = 3_000_000_000_000_000_002;
    const DM: u64 = 4_000_000_000_000_000_001;

    fn msg(id: u64, ch: u64, text: &str) -> Message {
        Message {
            id,
            channel_id: ch,
            guild_id: Some(G),
            author_id: 7,
            author: "Alice".into(),
            author_avatar: crate::state::model::Avatar::default_for(7),
            content: text.into(),
            attachments: vec![crate::state::model::Attachment::file("photo.png", "https://cdn.discordapp.com/attachments/1/2/photo.png")],
            embeds: Vec::new(),
            mentions: vec![(ME, "Moi".into())],
            mention_everyone: false,
            edited: true,
            system: None,
            meta: Default::default(),
        }
    }

    fn guild() -> Guild {
        let ch = |id, name: &str| Channel { id, name: name.into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 };
        let mut g = Guild::new(G, "Alpha".into(), vec![ch(CHAN, "général"), ch(OTHER, "hors-sujet")]);
        g.roles = vec![Role { id: ROLE, name: "Rouge".into(), color: 0xFF0000, position: 3, permissions: Permissions::ALL, mentionable: true }, Role { id: 4, name: "Sans couleur".into(), color: 0, position: 1, permissions: Permissions::NONE, mentionable: false }];
        g
    }

    fn guild2() -> Guild {
        Guild::new(G2, "Beta".into(), vec![Channel { id: CH2, name: "salon".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 }])
    }

    /// Message 150 de #général : une réponse, deux embeds et une réaction.
    fn enriched(m: &mut Message) {
        m.meta.reply = Some(Box::new(ReplyRef { message_id: Some(120), state: ReplyState::Loaded { author_id: 8, author: "Bob".into(), excerpt: "salut toi".into() } }));
        m.meta.reply_raw = Some(Box::new(("salut **toi**".into(), vec![(8, "Bob".into())])));
        m.meta.pinned = true;
        m.embeds = vec![
            Embed {
                title: Some("Un titre".into()),
                url: Some("https://exemple.org/page".into()),
                description: Some("Une description".into()),
                color: Some(0x336699),
                timestamp: Some(1_700_000_000_000),
                fields: vec![EmbedField { name: "a".into(), value: "b".into(), inline: true }],
                image: Some(EmbedMedia { placeholder: Some(vec![1u8, 2, 3].into_boxed_slice()), ..EmbedMedia::new("https://exemple.org/i.png".into(), Some("https://media.discordapp.net/i.png".into()), 640, 480, 0) }),
                ..Embed::default()
            },
            Embed::text(Some("Deux"), Some("Le second")),
        ];
        m.meta.reactions = vec![Reaction { emoji: Emoji::Unicode("👍".into()), normal: 3, burst: 1, me: true, me_burst: false, burst_colors: vec![[1, 2, 3]] }];
    }

    /// Session ouverte, deux salons lus, #général affiché ; un ami en ligne
    /// avec un statut personnalisé, une demande reçue, un serveur muet
    /// jusqu'à une échéance future, un salon muet, un rôle coloré porté par
    /// l'auteur des messages, un message avec réponse, deux embeds et une réaction.
    fn online() -> Store {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild(), guild2()], dms: vec![Dm::new(DM, "Bob".into(), 0)] });
        let person = |id, name: &str| Person { id, name: name.into(), username: name.to_lowercase(), avatar: crate::state::model::Avatar::default_for(id) };
        s.apply(Event::Relations(RelationsEvent::Ready {
            relations: vec![
                Relation { id: FRIEND, kind: RelKind::Friend, nickname: Some("Mon ami".into()), ignored: false, stranger: false, user: Some(person(FRIEND, "Zoé")) },
                Relation { id: PENDING, kind: RelKind::Incoming, nickname: None, ignored: false, stranger: false, user: Some(person(PENDING, "Inconnu")) },
            ],
            people: vec![],
            dms: vec![],
            reads: None,
            heads: vec![],
        }));
        {
            let custom = Activity { kind: ActivityKind::Custom, name: "Custom Status".into(), details: None, state: Some("En vacances".into()), emoji: None, start_ms: None, rich: None };
            let game = Activity { kind: ActivityKind::Playing, name: "Un jeu".into(), details: None, state: None, emoji: None, start_ms: None, rich: None };
            let mut p = s.people.lock();
            p.set_presence(FRIEND, Presence { status: Status::Online, client: ClientStatus::default(), activities: vec![game, custom] });
            p.upsert_member(G, AUTHOR, MemberInfo { roles: Some(vec![ROLE, 999]), ..Default::default() });
        }
        let mut g2 = GuildNotif::new(Some(G2));
        g2.mute = Mute { on: true, until_ms: Some(crate::state::store::now_ms() + 3_600_000) };
        let mut g1 = GuildNotif::new(Some(G));
        g1.channels.insert(OTHER, ChannelNotif { mute: Mute { on: true, until_ms: None }, level: Level::Inherit, flags: 0 });
        s.apply(Event::Account(AccountEvent::GuildSettings { all: vec![g1, g2], partial: false }));
        s.select_guild(G);
        s.select_channel(OTHER);
        s.apply(Event::History { channel_id: OTHER, before: None, messages: vec![msg(20, OTHER, "ailleurs")] });
        s.select_channel(CHAN);
        let mut page: Vec<Message> = (100..100 + HISTORY_PAGE as u64 + 5).map(|i| msg(i, CHAN, &format!("message {i}"))).collect();
        enriched(page.iter_mut().find(|m| m.id == 150).unwrap());
        s.apply(Event::History { channel_id: CHAN, before: None, messages: page[5..].to_vec() });
        s.take_commands();
        s
    }

    fn message_150(s: &Store) -> Message {
        s.chans[&CHAN].msgs.iter().find(|m| m.id == 150).cloned().unwrap()
    }

    #[test]
    fn snapshot_round_trips_and_is_bounded() {
        let s = online();
        let snap = Snapshot::capture(&s).unwrap();
        assert_eq!(snap.chans.first().map(|c| c.id), Some(CHAN), "le salon affiché d'abord");
        assert_eq!(snap.chans.len(), 2);
        assert!(snap.chans[0].msgs.len() <= HISTORY_PAGE);
        let bytes = snap.clone().encode();
        assert_eq!(Snapshot::decode(&bytes), Some(snap));
        assert_eq!(Snapshot::decode(b"{abime"), None);
        assert_eq!(Snapshot::decode(br#"{"version":99,"me":{"id":1}}"#), None, "autre version : ignorée");
        // Champs inconnus ou absents : sans effet.
        assert!(Snapshot::decode(br#"{"version":2,"me":{"id":5,"plus":1},"inconnu":[1]}"#).is_some());
    }

    /// Deux instantanés séparés par un seul message nouveau ne recopient ni
    /// la liste des serveurs et salons, ni celle des MP, ni les salons qui
    /// n'ont pas bougé ; seul le salon touché est refait. Le fichier écrit
    /// est le même qu'avec une capture à neuf.
    #[test]
    fn a_new_message_only_recaptures_its_own_channel() {
        let mut s = online();
        let mut cap = Capture::default();
        let first = cap.snapshot(&s).unwrap();
        let again = cap.snapshot(&s).unwrap();
        assert!(Arc::ptr_eq(&first.guilds, &again.guilds) && Arc::ptr_eq(&first.dms, &again.dms));
        assert!(first.chans.iter().zip(&again.chans).all(|(a, b)| Arc::ptr_eq(a, b)), "rien n'a changé : rien n'est refait");
        s.apply(Event::MessageCreate(msg(5_000, CHAN, "un seul de plus")));
        let next = cap.snapshot(&s).unwrap();
        assert!(Arc::ptr_eq(&first.guilds, &next.guilds) && Arc::ptr_eq(&first.dms, &next.dms), "serveurs et MP partagés");
        let by_id = |snap: &Snapshot, id: u64| snap.chans.iter().find(|c| c.id == id).cloned().unwrap();
        assert!(!Arc::ptr_eq(&by_id(&first, CHAN), &by_id(&next, CHAN)), "le salon touché est refait");
        assert!(by_id(&next, CHAN).msgs.iter().any(|m| m.content == "un seul de plus"));
        assert!(Arc::ptr_eq(&by_id(&first, OTHER), &by_id(&next, OTHER)), "l'autre salon est le même");
        assert_eq!(next.clone().encode(), Snapshot::capture(&s).unwrap().encode(), "même fichier qu'une capture à neuf");
        // Un nom de salon qui change : la liste des serveurs est refaite.
        s.guilds[0].channels[0].name = "renommé".into();
        let renamed = cap.snapshot(&s).unwrap();
        assert!(!Arc::ptr_eq(&first.guilds, &renamed.guilds) && renamed.guilds[0].channels[0].name == "renommé");
        assert!(Arc::ptr_eq(&first.dms, &renamed.dms));
    }

    #[test]
    fn oversized_snapshot_drops_oldest_channels() {
        let mut snap = Snapshot::capture(&online()).unwrap();
        let big = "x".repeat(4000);
        for c in &mut snap.chans {
            for m in &mut Arc::make_mut(c).msgs {
                m.content = big.clone();
            }
        }
        let template = snap.chans[0].clone();
        for i in 0..40 {
            snap.chans.push(Arc::new(crate::state::offline::SChan { id: 9_000 + i, ..(*template).clone() }));
        }
        let bytes = snap.encode();
        assert!(bytes.len() <= crate::state::offline::MAX_BYTES, "{}", bytes.len());
        let back = Snapshot::decode(&bytes).unwrap();
        assert_eq!(back.chans.first().map(|c| c.id), Some(CHAN), "le plus récent reste");
    }

    #[test]
    fn the_saved_list_is_not_read_while_the_snapshot_is_shown() {
        use crate::state::saved::SavedCmd;
        let snap = Snapshot::capture(&online()).unwrap();
        let mut s = Store::new();
        assert!(s.apply_offline(snap));
        s.saved_prime();
        assert!(s.take_commands().iter().all(|c| *c != Cmd::Saved(SavedCmd::List)), "rien au réseau avant READY");
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        s.take_commands();
        s.saved.list = crate::state::usersettings::Remote::Failed(crate::state::Problem::Api("réseau".into()));
        s.saved_prime();
        assert_eq!(s.take_commands().iter().filter(|c| **c == Cmd::Saved(SavedCmd::List)).count(), 1, "READY arme la lecture, même après un échec");
    }

    #[test]
    fn cache_is_shown_before_ready_then_replaced_without_blank() {
        let snap = Snapshot::capture(&online()).unwrap();
        let mut s = Store::new();
        assert!(s.apply_offline(snap.clone()));
        assert_eq!((s.guild, s.channel), (Some(G), Some(CHAN)));
        let cs = &s.chans[&CHAN];
        assert!(cs.loaded && cs.offline && !cs.msgs.is_empty());
        assert_eq!(cs.msgs.back().map(|m| m.content.as_str()), Some("message 154"));
        assert_eq!(cs.msgs[0].attachments[0].kind, crate::state::model::MediaKind::Image);
        assert!(s.take_commands().is_empty(), "rien demandé tant qu'aucun salon n'est ouvert");

        // Ouvrir un salon gardé avant READY : affiché tout de suite, rafraîchi en même temps.
        s.select_channel(OTHER);
        assert_eq!(s.chans[&OTHER].msgs.len(), 1);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: OTHER, before: None }]);
        s.apply(Event::History { channel_id: OTHER, before: None, messages: vec![msg(21, OTHER, "frais avant READY")] });
        assert!(!s.chans[&OTHER].offline);
        // Retour sur #général : la page fraîche échoue (pas de réseau), le cache reste.
        s.select_channel(CHAN);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: crate::state::Problem::Api("réseau".into()) });

        // READY du même compte : rien n'est vidé, la page fraîche est demandée.
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        assert_eq!(s.offline_shown(), None);
        assert!(!s.chans[&CHAN].msgs.is_empty(), "pas d'écran vide entre le cache et la page fraîche");
        let cmds = s.take_commands();
        assert!(cmds.contains(&Cmd::History { channel_id: CHAN, before: None }), "{cmds:?}");
        s.apply(Event::History { channel_id: CHAN, before: None, messages: vec![msg(500, CHAN, "frais")] });
        let cs = &s.chans[&CHAN];
        assert!(!cs.offline && cs.loaded);
        assert_eq!(cs.msgs.iter().map(|m| m.id).collect::<Vec<_>>(), vec![500]);
        // Une fois en ligne, apply_offline ne touche plus à rien.
        assert!(!s.apply_offline(snap));
    }

    #[test]
    fn ready_of_another_account_clears_the_cache() {
        let mut s = Store::new();
        assert!(s.apply_offline(Snapshot::capture(&online()).unwrap()));
        s.apply(Event::Ready { me: User::new(ME + 1, "Autre".into()), guilds: vec![guild()], dms: Vec::new() });
        assert!(s.chans.values().all(|cs| !cs.offline), "aucun message de l'autre compte");
    }

    #[test]
    fn failed_refresh_keeps_cache_and_can_retry() {
        let mut s = Store::new();
        s.apply_offline(Snapshot::capture(&online()).unwrap());
        s.select_channel(CHAN);
        s.take_commands();
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: crate::state::Problem::Api("réseau".into()) });
        let cs = &s.chans[&CHAN];
        assert!(cs.error_newer.is_some() && !cs.msgs.is_empty(), "sans réseau, l'historique reste lisible");
        assert!(s.return_to_present(CHAN), "« Réessayer » redemande la page");
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
    }

    #[test]
    fn clear_forgets_the_cache() {
        let mut s = Store::new();
        s.apply_offline(Snapshot::capture(&online()).unwrap());
        s.clear();
        assert!(s.me.is_none() && s.chans.is_empty() && s.offline_shown().is_none());
    }

    /// Un instantané de la version 1 n'est pas lu (rien n'est affiché, aucune erreur).
    #[test]
    fn a_version_1_snapshot_is_ignored() {
        assert_eq!(Snapshot::decode(br#"{"version":1,"me":{"id":5}}"#), None);
        let s = Store::new();
        assert!(s.offline_shown().is_none() && s.me.is_none());
        let v3 = Snapshot::capture(&online()).unwrap();
        assert_eq!(v3.version, crate::state::offline::VERSION);
    }

    /// Le JSON d'un instantané de la version 2 (sans les parties du lot L121, fabriqué
    /// en les retirant) se lit et s'affiche : messages sans réactions, ni relations.
    #[test]
    fn a_version_2_snapshot_is_still_shown() {
        let snap = Snapshot::capture(&online()).unwrap();
        let mut v: serde_json::Value = serde_json::to_value(&snap).unwrap();
        let root = v.as_object_mut().unwrap();
        root.insert("version".into(), 2.into());
        for k in ["relations", "presences", "notifs"] {
            assert!(root.remove(k).is_some());
        }
        for g in root["guilds"].as_array_mut().unwrap() {
            let g = g.as_object_mut().unwrap();
            g.remove("roles");
            g.remove("members");
        }
        for c in root["chans"].as_array_mut().unwrap() {
            for m in c["msgs"].as_array_mut().unwrap() {
                let m = m.as_object_mut().unwrap();
                for k in ["reply", "reply_raw", "embeds", "reactions", "flags", "pinned"] {
                    m.remove(k);
                }
            }
        }
        let old = Snapshot::decode(&serde_json::to_vec(&v).unwrap()).expect("une version 2 se lit");
        assert_eq!(old.version, 2);
        assert!(old.relations.is_empty() && old.presences.is_empty() && old.notifs.is_empty());
        let mut t = Store::new();
        assert!(t.apply_offline(old));
        assert_eq!((t.guild, t.channel), (Some(G), Some(CHAN)));
        let m = message_150(&t);
        assert!(m.embeds.is_empty() && m.meta.reactions.is_empty() && m.meta.reply.is_none());
        assert_eq!(t.relations.friends().count(), 0);
        // Le prochain enregistrement écrit du v3.
        assert_eq!(Snapshot::capture(&t).map(|s| s.version), Some(crate::state::offline::VERSION));
    }

    /// Capture, texte, relecture : égal, et les nouvelles parties y sont.
    #[test]
    fn full_startup_snapshot_round_trips() {
        let snap = Snapshot::capture(&online()).unwrap();
        assert_eq!(snap.relations.iter().map(|r| (r.id, r.kind)).collect::<Vec<_>>(), vec![(FRIEND, 1), (PENDING, 3)]);
        assert_eq!(snap.relations[0].nickname.as_deref(), Some("Mon ami"));
        assert_eq!(snap.presences.iter().map(|p| (p.id, p.status.as_str(), p.custom.as_deref())).collect::<Vec<_>>(), vec![(FRIEND, "online", Some("En vacances"))]);
        assert_eq!(snap.notifs.len(), 2);
        let g1 = snap.guilds.iter().find(|g| g.id == G).unwrap();
        assert_eq!(g1.roles.iter().map(|r| (r.id, r.color)).collect::<Vec<_>>(), vec![(ROLE, 0xFF0000)], "seuls les rôles colorés, sans permissions");
        assert_eq!(g1.members, vec![(AUTHOR, vec![ROLE])], "les rôles colorés de l'auteur seulement");
        let m = snap.chans[0].msgs.iter().find(|m| m.id == 150).unwrap();
        assert!(m.reply.is_some() && m.embeds.len() == 2 && m.reactions.len() == 1 && m.pinned);
        let back = Snapshot::decode(&snap.clone().encode()).unwrap();
        assert_eq!(back, snap);
    }

    /// Amis, présences, muets et couleurs des rôles sont là avant READY.
    #[test]
    fn startup_shows_friends_presence_mutes_and_role_colors_before_ready() {
        let snap = Snapshot::capture(&online()).unwrap();
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::decode(&snap.encode()).unwrap()));
        assert_eq!(t.friend_list(FriendTab::Online, ""), vec![FRIEND]);
        assert_eq!(t.relations.incoming(), 1);
        assert_eq!(t.relations.display_name(FRIEND), "Mon ami");
        {
            let mut p = t.people.lock();
            let presence = p.presence(FRIEND).cloned().unwrap();
            assert_eq!(presence.status, Status::Online);
            assert_eq!(presence.custom().and_then(|a| a.state.clone()).as_deref(), Some("En vacances"));
            assert!(presence.activities.iter().all(|a| a.kind == ActivityKind::Custom), "aucune activité de jeu gardée");
            assert_eq!(p.roles_of(G, AUTHOR), Some(&[ROLE][..]));
        }
        let now = crate::state::store::now_ms();
        assert!(t.account.notifs.muted(Some(G), OTHER, None, now), "salon muet");
        assert!(!t.account.notifs.muted(Some(G), CHAN, None, now));
        assert!(t.account.notifs.muted(Some(G2), CH2, None, now), "serveur muet jusqu'à son échéance");
        assert!(!t.account.notifs.muted(Some(G2), CH2, None, now + 7_200_000), "puis plus");
        assert!(t.channel_muted(OTHER));
        let g = &t.guilds[0];
        assert_eq!(g.roles.iter().map(|r| (r.id, r.color)).collect::<Vec<_>>(), vec![(ROLE, 0xFF0000)]);
        assert_eq!(g.roles[0].permissions, Permissions::NONE);
        assert_eq!(crate::state::perms::base_permissions(g, ME), None, "permissions inconnues : salons visibles");
        assert!(t.channel_exists(OTHER) && !t.is_hidden(OTHER));
    }

    /// La réponse citée, les embeds et les réactions reviennent comme ils étaient.
    #[test]
    fn restored_messages_keep_reply_embeds_and_reactions() {
        let s = online();
        let original = message_150(&s);
        assert_eq!(original.embeds.len(), 2);
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::decode(&Snapshot::capture(&s).unwrap().encode()).unwrap()));
        let back = message_150(&t);
        assert_eq!(back.meta.reply, original.meta.reply);
        assert!(matches!(back.meta.reply.as_deref(), Some(ReplyRef { state: ReplyState::Loaded { excerpt, .. }, .. }) if excerpt.as_str() == "salut toi"));
        assert_eq!(back.meta.reply_raw, original.meta.reply_raw);
        assert_eq!(back.embeds, original.embeds, "embeds identiques champ à champ");
        assert_eq!(back.meta.reactions, original.meta.reactions);
        assert!(back.meta.reactions[0].me && back.meta.reactions[0].normal == 3 && back.meta.reactions[0].burst == 1);
        assert!(back.meta.pinned);
    }

    /// Une réaction reçue refait le salon capturé (et lui seul).
    #[test]
    fn a_new_reaction_recaptures_its_channel() {
        let mut s = online();
        let mut cap = Capture::default();
        let first = cap.snapshot(&s).unwrap();
        s.apply(Event::Social(SocialEvent::Reaction { channel_id: CHAN, message_id: 151, user_id: 9, emoji: Emoji::Unicode("🎉".into()), burst: false, add: true, colors: Vec::new() }));
        let next = cap.snapshot(&s).unwrap();
        let by_id = |snap: &Snapshot, id: u64| snap.chans.iter().find(|c| c.id == id).cloned().unwrap();
        assert!(!Arc::ptr_eq(&by_id(&first, CHAN), &by_id(&next, CHAN)));
        assert!(by_id(&next, CHAN).msgs.iter().find(|m| m.id == 151).is_some_and(|m| m.reactions.len() == 1));
        assert!(Arc::ptr_eq(&by_id(&first, OTHER), &by_id(&next, OTHER)));
    }

    /// Avant READY, rien ne part : ni écriture de réglage, ni action sur une relation.
    #[test]
    fn nothing_goes_out_before_ready() {
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::capture(&online()).unwrap()));
        assert!(t.take_commands().is_empty(), "l'instantané ne demande rien");
        let mute = Change::Mute(Mute { on: true, until_ms: None });
        assert_eq!(t.account.change_notif(Some(G), None, mute, -1), Err(Refusal::Unknown));
        t.account.set_collapsed(Some(G), vec![(CHAN, true)]);
        t.relations_write(RelationsCmd::AddFriend { username: "quelquun".into(), note: None });
        t.relations_write(RelationsCmd::Remove { user_id: FRIEND });
        t.relations_write(RelationsCmd::Accept { user_id: PENDING });
        assert!(!t.open_dm_with(FRIEND + 1));
        assert!(t.take_commands().is_empty(), "aucune commande de réglage ni de relation");
        assert!(!t.account.notifs.by_guild.get(&Some(G)).is_some_and(|g| g.collapsed.contains(&CHAN)), "le repli n'est pas posé non plus");
        assert!(matches!(t.relations.take_notice(), Some(RelationsNotice::NotConnected)));
        // Ouvrir un salon garde son rafraîchissement.
        t.select_channel(OTHER);
        assert_eq!(t.take_commands(), vec![Cmd::History { channel_id: OTHER, before: None }]);
    }

    /// READY remplace tout ce que l'instantané avait posé, pour le même compte et pour un autre.
    #[test]
    fn ready_replaces_every_restored_part() {
        let snap = Snapshot::capture(&online()).unwrap();
        for same in [true, false] {
            let mut t = Store::new();
            assert!(t.apply_offline(snap.clone()));
            assert!(t.relations.is_startup() && t.account.startup_notifs());
            let me = if same { ME } else { ME + 1 };
            t.apply(Event::Ready { me: User::new(me, "Moi".into()), guilds: vec![guild(), guild2()], dms: Vec::new() });
            // Paquets frais : réglages sans le muet, relations sans l'ami.
            t.apply(Event::Account(AccountEvent::GuildSettings { all: vec![], partial: false }));
            t.apply(Event::Relations(RelationsEvent::Ready { relations: vec![], people: vec![], dms: vec![], reads: None, heads: vec![] }));
            let now = crate::state::store::now_ms();
            assert!(!t.account.notifs.muted(Some(G), OTHER, None, now), "le muet a disparu (même compte : {same})");
            assert!(!t.account.notifs.muted(Some(G2), CH2, None, now));
            assert_eq!(t.relations.friends().count() + t.relations.incoming(), 0, "plus d'ami (même compte : {same})");
            assert!(t.friend_list(FriendTab::All, "").is_empty());
            assert!(!t.relations.is_startup() && !t.account.startup_notifs());
            assert_eq!(t.people.lock().roles_of(G, AUTHOR), None, "le membre posé a disparu (même compte : {same})");
            if !same {
                assert_eq!(t.people.lock().peek_status(FRIEND), None, "présence de l'autre compte");
            }
            // Les écritures sont de nouveau possibles.
            assert_eq!(t.account.change_notif(Some(G), None, Change::Mute(Mute { on: true, until_ms: None }), -1), Ok(()));
        }
    }

    /// Un membre réécrit par Discord n'est pas retiré à READY.
    #[test]
    fn a_member_rewritten_before_ready_stays() {
        let snap = Snapshot::capture(&online()).unwrap();
        let mut t = Store::new();
        assert!(t.apply_offline(snap));
        t.people.lock().upsert_member(G, AUTHOR, MemberInfo { roles: Some(vec![ROLE]), ..Default::default() });
        t.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        assert_eq!(t.people.lock().roles_of(G, AUTHOR), Some(&[ROLE][..]));
    }

    /// La table des présences de la connexion reprend ce que l'instantané avait posé.
    #[test]
    fn seeds_follow_the_connection_hub() {
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::capture(&online()).unwrap()));
        let hub = crate::state::PeopleHub::default();
        t.apply(Event::PeopleHub(hub.clone()));
        assert!(t.people.same(&hub));
        assert_eq!(hub.lock().peek_status(FRIEND), Some(Status::Online));
        assert_eq!(hub.lock().roles_of(G, AUTHOR), Some(&[ROLE][..]));
        // Une présence déjà écrite par la connexion n'est pas écrasée.
        let mut t = Store::new();
        let hub = crate::state::PeopleHub::default();
        t.apply(Event::PeopleHub(hub.clone()));
        hub.lock().set_presence(FRIEND, Presence { status: Status::Dnd, client: ClientStatus::default(), activities: Vec::new() });
        assert!(t.apply_offline(Snapshot::capture(&online()).unwrap()));
        assert_eq!(hub.lock().peek_status(FRIEND), Some(Status::Dnd));
    }

    /// Graines arrivées après la purge de la session neuve : READY les retire quand même.
    #[test]
    fn seeds_landing_after_the_purge_are_dropped_at_ready() {
        let mut t = Store::new();
        let hub = crate::state::PeopleHub::default();
        t.apply(Event::PeopleHub(hub.clone()));
        // La passerelle a fini : début puis purge sur son propre fil.
        hub.lock().begin_presences(std::time::Instant::now());
        hub.lock().purge_stale_presences();
        assert!(t.apply_offline(Snapshot::capture(&online()).unwrap()));
        assert_eq!(hub.lock().peek_status(FRIEND), Some(Status::Online));
        t.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        assert_eq!(hub.lock().peek_status(FRIEND), None);
    }

    /// Même en cas extrême, le texte ne dépasse pas la borne, et les retraits se font dans l'ordre.
    #[test]
    fn oversized_extras_never_break_the_byte_limit() {
        use crate::state::offline::{SChanNotif, SGuild, SGuildNotif, SPerson, SPresence, SRelation, MAX_BYTES};
        let mut snap = Snapshot::capture(&online()).unwrap();
        snap.relations = Arc::new((0..2000u64).map(|i| SRelation { id: 10_000 + i, kind: if i < 1000 { 1 } else { 3 }, nickname: Some("n".repeat(100)), user: Some(SPerson { id: 10_000 + i, name: "x".repeat(100), username: "y".repeat(100), ..Default::default() }) }).collect());
        snap.presences = Arc::new((0..2000u64).map(|i| SPresence { id: 10_000 + i, status: "online".into(), custom: Some("c".repeat(128)) }).collect());
        snap.notifs = Arc::new((0..500u64).map(|i| SGuildNotif { guild: Some(i), channels: (0..10u64).map(|c| SChanNotif { id: c, muted: true, until: None, level: 1 }).collect(), muted: true, ..Default::default() }).collect());
        // 400 serveurs de 500 auteurs : à eux seuls plus que la borne une fois les salons partis.
        let mut guilds: Vec<SGuild> = snap.guilds.iter().cloned().collect();
        guilds.extend((0..400u64).map(|i| SGuild { id: 90_000 + i, members: (0..500u64).map(|u| (1_000_000_000_000_000 + u, vec![6_000_000_000_000_000_001, 6_000_000_000_000_000_002])).collect(), ..Default::default() }));
        snap.guilds = Arc::new(guilds);
        // Messages à embeds maximaux.
        let big = Embed { title: Some("t".repeat(300)), description: Some("d".repeat(5000)), fields: (0..30).map(|_| EmbedField { name: "n".repeat(300), value: "v".repeat(2000), inline: false }).collect(), ..Embed::default() };
        let mut m = message_150(&online());
        m.embeds = vec![big; 12];
        for c in &mut snap.chans {
            for sm in &mut Arc::make_mut(c).msgs {
                *sm = crate::state::offline::SMsg::of(&m, None);
            }
        }
        let sm = &snap.chans[0].msgs[0];
        assert_eq!(sm.embeds.len(), 10, "dix embeds au plus");
        assert_eq!(sm.embeds[0].fields.len(), 25);
        assert_eq!(sm.embeds[0].title.as_deref().map(|t| t.chars().count()), Some(256));
        assert_eq!(sm.embeds[0].description.as_deref().map(|t| t.chars().count()), Some(4096));
        let bytes = snap.encode();
        assert!(bytes.len() <= MAX_BYTES, "{}", bytes.len());
        let back = Snapshot::decode(&bytes).unwrap();
        assert!(back.presences.is_empty(), "les présences partent d'abord");
        assert!(back.guilds.iter().all(|g| g.members.is_empty()), "puis les membres");
        assert_eq!(back.relations.len(), 2000, "les relations restent");
        assert_eq!(back.notifs.len(), 500);
    }

    /// Deux captures sans changement partagent les mêmes parties ; un changement de
    /// relation ne refait que les relations.
    #[test]
    fn capture_reuses_unchanged_extras() {
        let mut s = online();
        let mut cap = Capture::default();
        let a = cap.snapshot(&s).unwrap();
        let b = cap.snapshot(&s).unwrap();
        assert!(Arc::ptr_eq(&a.relations, &b.relations) && Arc::ptr_eq(&a.notifs, &b.notifs) && Arc::ptr_eq(&a.presences, &b.presences) && Arc::ptr_eq(&a.guilds, &b.guilds), "rien n'a changé : rien n'est refait");
        s.apply(Event::Relations(RelationsEvent::RelationAdd(Relation { id: 77, kind: RelKind::Friend, nickname: None, ignored: false, stranger: false, user: None })));
        let c = cap.snapshot(&s).unwrap();
        assert!(!Arc::ptr_eq(&a.relations, &c.relations) && c.relations.iter().any(|r| r.id == 77));
        assert!(Arc::ptr_eq(&a.notifs, &c.notifs) && Arc::ptr_eq(&a.guilds, &c.guilds) && Arc::ptr_eq(&a.presences, &c.presences));
        // Un réglage qui change : seuls les réglages sont refaits.
        s.apply(Event::Account(AccountEvent::GuildSettingsUpdate(GuildNotif::new(Some(G)))));
        let d = cap.snapshot(&s).unwrap();
        assert!(!Arc::ptr_eq(&c.notifs, &d.notifs));
        assert!(Arc::ptr_eq(&c.relations, &d.relations) && Arc::ptr_eq(&c.guilds, &d.guilds));
    }

    /// Non-lus, mentions, dossiers et dernier salon survivent au redémarrage, sont
    /// montrés avant READY, puis remplacés à READY.
    #[test]
    fn startup_snapshot_keeps_badges_folders_and_last_channel() {
        use crate::state::usersettings::schema::Folder;
        let mut s = online();
        s.mark_unread(OTHER, true);
        s.mark_unread(OTHER, true);
        s.mark_unread(DM, false);
        s.mark_unread(CHAN, false);
        let folder = Folder { id: Some(77), name: Some("Mon dossier".into()), color: Some(5), guilds: vec![G] };
        s.account.show_startup_folders(vec![folder.clone()]);
        let snap = Snapshot::capture(&s).unwrap();
        assert_eq!(snap.unread.iter().find(|(c, _)| *c == OTHER), Some(&(OTHER, 2)));
        assert_eq!(snap.last_in_guild, vec![(G, CHAN)]);
        let back = Snapshot::decode(&snap.clone().encode()).unwrap();
        assert_eq!(back, snap);

        let mut t = Store::new();
        assert!(t.apply_offline(back));
        assert!(t.unread().contains(&OTHER) && t.unread().contains(&DM));
        assert!(!t.unread().contains(&CHAN), "le salon affiché n'est pas non lu");
        assert_eq!(t.mention_count(OTHER), 2);
        assert_eq!(t.guild_has_unread(&t.guilds[0].clone()), (true, true));
        assert_eq!(t.account.snapshot().folders, vec![folder]);
        assert_eq!(t.last_in_guild.get(G), Some(CHAN));
        // READY : les pastilles de Discord remplacent celles de l'instantané.
        t.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: vec![Dm::new(DM, "Bob".into(), 0)] });
        assert!(t.unread().is_empty() && t.mentioned().is_empty());
        assert_eq!(t.guild_has_unread(&t.guilds[0].clone()), (false, false));
        assert_eq!(t.last_in_guild.get(G), Some(CHAN), "le dernier salon reste");
    }

    /// READY d'un autre compte que celui de l'instantané : ni ses derniers
    /// salons ni ses dossiers de départ ne restent.
    #[test]
    fn another_account_ready_clears_last_channels_and_startup_folders() {
        use crate::state::usersettings::schema::Folder;
        let mut s = online();
        s.account.show_startup_folders(vec![Folder { id: Some(77), name: Some("Mon dossier".into()), color: Some(5), guilds: vec![G] }]);
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::capture(&s).unwrap()));
        assert_eq!(t.last_in_guild.get(G), Some(CHAN));
        assert_eq!(t.account.snapshot().folders.len(), 1);
        t.apply(Event::Ready { me: User::new(ME + 1, "Autre".into()), guilds: vec![guild()], dms: Vec::new() });
        assert_eq!(t.last_in_guild.get(G), None);
        assert!(t.account.snapshot().folders.is_empty());
    }

    /// Tant que l'instantané est affiché, rien n'est accusé ni écrit.
    #[test]
    fn no_ack_while_the_startup_snapshot_is_shown() {
        let mut s = online();
        s.mark_unread(OTHER, true);
        let mut t = Store::new();
        assert!(t.apply_offline(Snapshot::capture(&s).unwrap()));
        t.select_channel(OTHER);
        // États de lecture synchronisés pendant que l'instantané est affiché : seules les gardes retiennent l'accusé.
        let head = 5 << 22;
        t.reads.reset(Some(Vec::new()), vec![(OTHER, head), (CHAN, head)]);
        assert!(t.reads.synced && t.offline_shown().is_some());
        let now = Instant::now();
        t.note_reading(OTHER, now);
        t.note_reading(CHAN, now);
        assert_eq!(t.flush_acks(now + Duration::from_secs(60)), None);
        t.mark_read(OTHER);
        let cmds = t.take_commands();
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Relations(_))), "{cmds:?}");
    }
}
