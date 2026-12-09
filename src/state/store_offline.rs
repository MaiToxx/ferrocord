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
        h.finish()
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
    use crate::state::model::{Channel, ChannelKind, Dm, Guild, Message, User};
    use crate::state::offline::{Capture, Snapshot};
    use crate::state::{Cmd, Event, Store, HISTORY_PAGE};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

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
        Guild::new(G, "Alpha".into(), vec![ch(CHAN, "général"), ch(OTHER, "hors-sujet")])
    }

    /// Session ouverte, deux salons lus, #général affiché.
    fn online() -> Store {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: vec![Dm::new(DM, "Bob".into(), 0)] });
        s.select_guild(G);
        s.select_channel(OTHER);
        s.apply(Event::History { channel_id: OTHER, before: None, messages: vec![msg(20, OTHER, "ailleurs")] });
        s.select_channel(CHAN);
        let page: Vec<Message> = (100..100 + HISTORY_PAGE as u64 + 5).map(|i| msg(i, CHAN, &format!("message {i}"))).collect();
        s.apply(Event::History { channel_id: CHAN, before: None, messages: page[5..].to_vec() });
        s.take_commands();
        s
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
        let v2 = Snapshot::capture(&online()).unwrap();
        assert_eq!(v2.version, crate::state::offline::VERSION);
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
