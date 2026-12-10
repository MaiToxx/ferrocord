//! MP non lus en haut du rail des serveurs : la liste, tirée des comptes de
//! messages non lus. Module enfant de `store` (déclaré par `#[path]`) pour
//! lire les non-lus privés sans les exposer.

use super::{Rev, Store};

/// MP montrés au plus en haut du rail (comportement relevé sur le client).
pub const RAIL_DMS_MAX: usize = 20;

impl Store {
    /// MP à montrer en haut du rail : (salon, nombre de messages non lus), du
    /// plus récent au plus ancien, `RAIL_DMS_MAX` au plus. Un MP à deux ou un
    /// groupe y est tant que son compte est supérieur à 0 ; une demande de
    /// message n'y est jamais. Le MP de mon appel (`voice.me` sans serveur) ouvre la liste, même
    /// sans non-lu (compte de 0), sans doublon. Un MP muet n'a de compte que sur une @mention
    /// directe (règle appliquée à la réception). Le MP ouvert n'est pas exclu :
    /// en mode discret il garde son compte.
    pub fn rail_dms(&self) -> Vec<(u64, u32)> {
        // Le MP de mon appel passe en tête, même sans non-lu (compte de 0), et quitte sa place.
        let call = self.voice.me.filter(|m| m.guild_id.is_none()).map(|m| m.channel_id).filter(|c| self.dms.iter().any(|d| d.id == *c));
        let counted = self.dms.iter().filter(|d| Some(d.id) != call && !self.relations.is_request(d.id)).filter_map(|d| {
            let n = self.mention_count(d.id);
            (n > 0).then_some((d.id, n))
        });
        call.map(|c| (c, self.mention_count(c))).into_iter().chain(counted).take(RAIL_DMS_MAX).collect()
    }

    /// Change à chaque modification de ce dont `rail_dms` se sert : non-lus,
    /// comptes, liste des MP (ordre, ajout, retrait, noms) ; le salon de mon appel
    /// n'en fait pas partie (`RailDms` le lit à part). Les demandes de
    /// message ont leur version dans `relations.rev()`.
    pub fn unread_rev(&self) -> Rev {
        self.unread_rev
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::event::Event;
    use super::super::super::model::{Dm, Guild, Message, User};
    use super::super::super::relations::{DmInfo, ReadState, RelationsEvent};
    use super::super::super::usersettings::notif::{ChannelNotif, GuildNotif, Level, Mute};
    use super::*;

    const ME: u64 = 1;
    const ALICE: u64 = 2;
    const BOB: u64 = 3;
    const G: u64 = 9;

    /// Identifiant du MP numéro `n` (croissant avec l'ancienneté de son dernier message).
    fn dm(n: u64) -> u64 {
        1000 + n
    }

    fn info(id: u64, group: bool, request: bool) -> DmInfo {
        DmInfo { id, group, owner: None, recipients: vec![ALICE, BOB], request, spam: false }
    }

    /// `n` MP, du plus récent (`dm(0)`) au plus ancien ; `groups` sont des groupes, `requests` des demandes.
    fn store(n: u64, groups: &[u64], requests: &[u64], reads: Option<Vec<ReadState>>) -> Store {
        let mut s = Store::new();
        let dms: Vec<Dm> = (0..n).map(|i| Dm::new(dm(i), format!("mp {i}"), 5000 - i)).collect();
        s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds: vec![Guild::new(G, "g".into(), vec![])], dms });
        let infos = (0..n).map(|i| info(dm(i), groups.contains(&dm(i)), requests.contains(&dm(i)))).collect();
        s.apply(Event::Relations(RelationsEvent::Ready { relations: vec![], people: vec![], dms: infos, reads, heads: (0..n).map(|i| (dm(i), 5000 - i)).collect() }));
        s
    }

    fn msg(id: u64, channel_id: u64, author_id: u64) -> Message {
        Message {
            id,
            channel_id,
            guild_id: None,
            author_id,
            author: String::new(),
            author_avatar: crate::state::model::Avatar::default_for(author_id),
            content: "x".into(),
            attachments: vec![],
            embeds: vec![],
            mentions: vec![],
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    /// `n` messages reçus d'Alice dans le MP `c`, à partir de l'identifiant `from`.
    fn receive(s: &mut Store, c: u64, from: u64, n: u64) {
        for i in 0..n {
            s.apply(Event::MessageCreate(msg(from + i, c, ALICE)));
        }
    }

    fn mute(s: &mut Store, c: u64) {
        let mut g = GuildNotif::new(None);
        g.channels.insert(c, ChannelNotif { mute: Mute { on: true, until_ms: None }, level: Level::Inherit, flags: 0 });
        s.account.notifs.by_guild.insert(None, g);
    }

    #[test]
    fn rail_dms_lists_counted_dms_newest_first() {
        let mut s = store(3, &[], &[], None);
        assert!(s.rail_dms().is_empty(), "rien de non lu : rien dans le rail");
        // Le plus ancien reçoit deux messages, puis le deuxième un : le dernier arrivé passe en tête.
        receive(&mut s, dm(2), 6000, 2);
        receive(&mut s, dm(1), 6100, 1);
        assert_eq!(s.rail_dms(), vec![(dm(1), 1), (dm(2), 2)]);
        // Un message de plus dans le premier : il repasse devant, son compte suit.
        receive(&mut s, dm(2), 6200, 1);
        assert_eq!(s.rail_dms(), vec![(dm(2), 3), (dm(1), 1)]);
        // Mes propres messages ne comptent pas.
        s.apply(Event::MessageCreate(msg(6300, dm(0), ME)));
        assert_eq!(s.rail_dms().len(), 2);
    }

    /// Un MP muet garde son non-lu dans le magasin, mais « non-lu suivant » ne s'y arrête pas.
    #[test]
    fn unread_step_skips_a_muted_dm() {
        let mut s = store(2, &[], &[], None);
        mute(&mut s, dm(0));
        receive(&mut s, dm(0), 6000, 1);
        assert!(s.unread().contains(&dm(0)));
        assert_eq!(crate::state::nav::unread_step(&s, true), None);
        receive(&mut s, dm(1), 6100, 1);
        assert_eq!(crate::state::nav::unread_step(&s, true).and_then(|p| p.channel), Some(dm(1)));
        assert_eq!(crate::state::nav::unread_step(&s, false).and_then(|p| p.channel), Some(dm(1)));
    }

    /// « Non lu avec mention suivant » ne s'arrête que sur un salon où l'on m'a mentionné, dans les deux sens.
    #[test]
    fn mention_step_stops_only_on_mentioned_channels() {
        use crate::state::nav::{mention_step, step_in};
        let mut s = store(3, &[], &[], None);
        // Rien à mentionner : rien.
        assert_eq!(mention_step(&s, true), None);
        let only = |c: u64| std::collections::HashSet::from([c]);
        receive(&mut s, dm(0), 6000, 1);
        receive(&mut s, dm(2), 6100, 1);
        assert_eq!(step_in(&s, true, &only(dm(2))).and_then(|p| p.channel), Some(dm(2)), "seul le salon de l'ensemble");
        assert_eq!(step_in(&s, false, &only(dm(0))).and_then(|p| p.channel), Some(dm(0)));
        // Dans les MP, un message est une mention : les deux parcours se rejoignent.
        assert!(mention_step(&s, true).is_some() && mention_step(&s, false).is_some());
    }

    #[test]
    fn rail_dms_skips_muted_dms_unless_mentioned() {
        let mut s = store(2, &[], &[], None);
        mute(&mut s, dm(0));
        receive(&mut s, dm(0), 6000, 2);
        assert!(s.rail_dms().is_empty(), "MP muet : pas de compte, donc rien dans le rail");
        assert!(s.unread().contains(&dm(0)), "MP muet : le non-lu est gardé, la liste l'atténue");
        assert_eq!(s.mention_count(dm(0)), 0);
        assert!(s.dm_muted(dm(0)) && !s.dm_muted(dm(1)));
        let mut m = msg(6100, dm(0), ALICE);
        m.mentions = vec![(ME, "moi".into())];
        s.apply(Event::MessageCreate(m));
        assert_eq!(s.rail_dms(), vec![(dm(0), 1)], "@mention directe : listé");
    }

    /// Le MP de mon appel est en tête du rail, avec un compte de 0 au besoin, et une seule fois.
    #[test]
    fn rail_dms_put_my_call_first() {
        use super::super::super::voice::MyVoice;
        let mut s = store(4, &[], &[], None);
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: dm(3) });
        assert_eq!(s.rail_dms(), vec![(dm(3), 0)], "aucun non-lu : le MP de l'appel seul");
        receive(&mut s, dm(1), 6000, 2);
        assert_eq!(s.rail_dms(), vec![(dm(3), 0), (dm(1), 2)]);
        // Non lu lui aussi : en tête, une seule fois, avec son compte.
        receive(&mut s, dm(3), 6100, 1);
        assert_eq!(s.rail_dms(), vec![(dm(3), 1), (dm(1), 2)]);
        // Appel de serveur : ce MP reste à sa place ; salon inconnu : rien d'ajouté.
        s.voice.me = Some(MyVoice { guild_id: Some(G), channel_id: dm(0) });
        assert_eq!(s.rail_dms(), vec![(dm(3), 1), (dm(1), 2)]);
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: 424242 });
        assert_eq!(s.rail_dms(), vec![(dm(3), 1), (dm(1), 2)]);
    }

    #[test]
    fn rail_dms_drop_a_read_dm() {
        let t = |s: &Store| s.rail_dms().iter().map(|(c, _)| *c).collect::<Vec<_>>();
        let mut s = store(4, &[], &[], Some(vec![]));
        for i in 0..4 {
            receive(&mut s, dm(i), 6000 + 10 * i, 2);
        }
        assert_eq!(t(&s), vec![dm(3), dm(2), dm(1), dm(0)]);
        // Ouvert : lu.
        s.select_dms();
        s.select_channel(dm(3));
        assert_eq!(t(&s), vec![dm(2), dm(1), dm(0)]);
        // « Marquer comme lu ».
        s.mark_read(dm(2));
        assert_eq!(t(&s), vec![dm(1), dm(0)]);
        // Accusé reçu d'un autre appareil.
        s.apply(Event::Relations(RelationsEvent::Ack { channel_id: dm(1), message_id: 6000 + 10 + 1, mentions: Some(0) }));
        assert_eq!(t(&s), vec![dm(0)]);
        // Tout marquer comme lu.
        receive(&mut s, dm(2), 7000, 1);
        s.mark_all_read();
        assert!(t(&s).is_empty());
    }

    #[test]
    fn rail_dms_include_groups_and_skip_requests() {
        let mut s = store(3, &[dm(1)], &[dm(2)], None);
        receive(&mut s, dm(0), 6000, 1);
        receive(&mut s, dm(1), 6100, 3);
        receive(&mut s, dm(2), 6200, 1);
        assert_eq!(s.rail_dms(), vec![(dm(1), 3), (dm(0), 1)]);
        assert!(s.rail_dms().iter().all(|(c, _)| *c != dm(2)), "demande de message : jamais listée");
        assert!(s.unread().contains(&dm(2)), "elle reste non lue pour le reste de l'interface");
    }

    #[test]
    fn rail_dms_are_capped_at_20() {
        let mut s = store(25, &[], &[], None);
        // Les 25 reçoivent un message, du plus ancien au plus récent.
        for i in (0..25).rev() {
            receive(&mut s, dm(i), 6000 + 10 * (24 - i), 1);
        }
        let list = s.rail_dms();
        assert_eq!(list.len(), RAIL_DMS_MAX);
        assert_eq!(list.first().map(|e| e.0), Some(dm(0)), "le plus récent en tête");
        assert_eq!(list.last().map(|e| e.0), Some(dm(19)));
    }

    #[test]
    fn rail_dms_ready_counts() {
        let reads = vec![ReadState { channel_id: dm(0), last_acked: 10, mentions: 3 }, ReadState { channel_id: dm(1), last_acked: 5000 - 1, mentions: 0 }];
        let s = store(2, &[], &[], Some(reads));
        assert_eq!(s.rail_dms(), vec![(dm(0), 3)]);
    }

    #[test]
    fn unread_rev_follows_every_change_the_list_reads() {
        let mut s = store(2, &[], &[], Some(vec![]));
        let mut last = s.unread_rev();
        let mut step = |s: &mut Store, what: &str| {
            let r = s.unread_rev();
            assert!(r != last, "{what} : la version doit changer");
            last = r;
        };
        receive(&mut s, dm(1), 6000, 1);
        step(&mut s, "message reçu");
        s.mark_read(dm(1));
        step(&mut s, "marqué lu");
        s.apply(Event::DmUpsert { dm: Dm::new(dm(1), "autre nom".into(), 6000), known: crate::state::event::DmKnown { name: true, avatar: false } });
        step(&mut s, "nom changé");
        s.apply(Event::DmUpsert { dm: Dm::new(dm(9), "neuf".into(), 6000), known: crate::state::event::DmKnown::ALL });
        step(&mut s, "MP créé");
        s.apply(Event::ChannelDelete { guild_id: None, id: dm(9) });
        step(&mut s, "MP supprimé");
        s.clear();
        step(&mut s, "déconnexion");
        // Rien ne change : la version non plus.
        let r = s.unread_rev();
        let _ = s.rail_dms();
        assert!(s.unread_rev() == r);
    }

    /// « Marquer comme non lu » dans un MP : chaque message d'un autre depuis le point choisi compte.
    #[test]
    fn mark_unread_in_a_dm_counts_every_message() {
        let mut s = store(1, &[], &[], Some(vec![ReadState { channel_id: dm(0), last_acked: 5000, mentions: 0 }]));
        s.select_dms();
        s.select_channel(dm(0));
        s.apply(Event::History { channel_id: dm(0), before: None, messages: vec![msg(10, dm(0), ALICE), msg(11, dm(0), ALICE), msg(12, dm(0), ME), msg(13, dm(0), ALICE)] });
        assert!(s.mark_message_unread(dm(0), 11));
        assert_eq!(s.rail_dms(), vec![(dm(0), 2)], "11 et 13 : les miens ne comptent pas");
        // Muet : seules les @mentions comptent, comme avant.
        let mut m = store(1, &[], &[], Some(vec![ReadState { channel_id: dm(0), last_acked: 5000, mentions: 0 }]));
        mute(&mut m, dm(0));
        m.select_dms();
        m.select_channel(dm(0));
        m.apply(Event::History { channel_id: dm(0), before: None, messages: vec![msg(10, dm(0), ALICE), msg(11, dm(0), ALICE)] });
        assert!(m.mark_message_unread(dm(0), 10));
        assert!(m.rail_dms().is_empty());
    }

    fn unacks(s: &mut Store) -> Vec<(u64, u64, u32)> {
        s.take_commands()
            .into_iter()
            .filter_map(|c| match c {
                crate::state::Cmd::Relations(crate::state::relations::RelationsCmd::Unack { channel_id, message_id, mentions }) => Some((channel_id, message_id, mentions)),
                _ => None,
            })
            .collect()
    }

    /// L'accusé envoyé à Discord porte le compte gardé ici (tous les messages d'un MP non muet), et
    /// son écho, MP non ouvert, laisse le MP dans le rail avec ce compte.
    #[test]
    fn unack_of_a_dm_sends_the_kept_count_and_its_echo_keeps_it() {
        let mut s = store(2, &[], &[], Some(vec![ReadState { channel_id: dm(0), last_acked: 5000, mentions: 0 }]));
        s.select_dms();
        s.select_channel(dm(0));
        s.apply(Event::History { channel_id: dm(0), before: None, messages: vec![msg(10, dm(0), ALICE), msg(11, dm(0), ALICE), msg(12, dm(0), ALICE)] });
        s.take_commands();
        assert!(s.mark_message_unread(dm(0), 11));
        assert_eq!(unacks(&mut s), vec![(dm(0), 11, 2)], "le compte envoyé est celui qui est gardé");
        // Un autre salon est ouvert : l'écho de Discord ne fait pas retomber le compte.
        s.select_channel(dm(1));
        s.apply(Event::Relations(RelationsEvent::Ack { channel_id: dm(0), message_id: 10, mentions: Some(2) }));
        assert_eq!(s.rail_dms(), vec![(dm(0), 2)]);
    }

    /// Muet : ce qui part reste le nombre de @mentions. (Un salon de serveur : voir `mark_unread_moves_the_ack_back_and_holds_it`.)
    #[test]
    fn unack_keeps_the_mention_count_for_muted_dms() {
        let mut s = store(1, &[], &[], Some(vec![ReadState { channel_id: dm(0), last_acked: 5000, mentions: 0 }]));
        mute(&mut s, dm(0));
        s.select_dms();
        s.select_channel(dm(0));
        s.apply(Event::History { channel_id: dm(0), before: None, messages: vec![msg(10, dm(0), ALICE), msg(11, dm(0), ALICE)] });
        s.take_commands();
        assert!(s.mark_message_unread(dm(0), 10));
        assert_eq!(unacks(&mut s), vec![(dm(0), 10, 0)], "MP muet : aucune mention");
    }

    /// Accusé d'un autre appareil avec un compte : le MP reparaît dans le rail avec ce nombre.
    #[test]
    fn ack_from_another_device_with_a_count_sets_it() {
        let mut s = store(2, &[], &[], Some(vec![ReadState { channel_id: dm(0), last_acked: 5000, mentions: 0 }]));
        s.select_dms();
        s.select_channel(dm(1));
        s.apply(Event::Relations(RelationsEvent::Ack { channel_id: dm(0), message_id: 4000, mentions: Some(3) }));
        assert_eq!(s.rail_dms(), vec![(dm(0), 3)]);
        // Sans compte : inchangé (1 au moins).
        s.apply(Event::Relations(RelationsEvent::Ack { channel_id: dm(0), message_id: 4001, mentions: None }));
        assert_eq!(s.rail_dms(), vec![(dm(0), 1)]);
    }
}
