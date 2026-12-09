//! Emojis personnalisés et autocollants que le sélecteur propose dans un salon.

use crate::state::model::{Emoji, Guild};
use crate::state::perms::{Permissions, Verdict};
use crate::state::Store;
use std::hash::{Hash, Hasher};

use super::GuildSticker;

impl Store {
    /// Abonnement Nitro connu (profil chargé) : emojis des autres serveurs permis.
    pub fn has_nitro(&self) -> bool {
        self.account.profile.ready().is_some_and(|p| p.premium != 0)
    }

    /// Nitro complet (`premium_type` 2) : super réactions. Nitro Basic (3) et
    /// Classic (1) ont les emojis de partout, pas les super réactions.
    pub fn has_full_nitro(&self) -> bool {
        self.account.profile.ready().is_some_and(|p| p.premium == 2)
    }

    /// Emojis personnalisés utilisables dans `channel`, par serveur : ceux
    /// du serveur du salon (disponibles, rôles permis), puis, avec Nitro et
    /// la permission USE_EXTERNAL_EMOJIS, ceux des autres serveurs.
    pub fn picker_emojis(&self, channel: u64) -> Vec<(&Guild, Vec<&Emoji>)> {
        let here = self.guild_of(channel);
        let mut out = Vec::new();
        if let Some(g) = here.and_then(|id| self.guilds.iter().find(|g| g.id == id)) {
            let list = self.usable_emojis(channel);
            if !list.is_empty() {
                out.push((g, list));
            }
        }
        let external = self.has_nitro() && (here.is_none() || self.can(channel, Permissions::USE_EXTERNAL_EMOJIS) != Verdict::Refuse);
        if external {
            for g in self.guilds.iter().filter(|g| Some(g.id) != here) {
                let mine = g.me.as_ref().map(|m| &m.roles);
                let list: Vec<&Emoji> =
                    g.emojis.iter().filter(|e| e.available && (e.roles.is_empty() || mine.is_none_or(|r| e.roles.iter().any(|x| r.contains(x))))).collect();
                if !list.is_empty() {
                    out.push((g, list));
                }
            }
        }
        out
    }

    /// Emojis des autres serveurs que le compte ne peut pas utiliser dans
    /// `channel` faute de Nitro (F26) : le sélecteur les montre grisés, avec
    /// l'explication, au lieu de les taire. Vide avec Nitro.
    pub fn locked_emojis(&self, channel: u64) -> Vec<(&Guild, Vec<&Emoji>)> {
        if self.has_nitro() || self.account.profile.ready().is_none() {
            return Vec::new();
        }
        let here = self.guild_of(channel);
        self.guilds
            .iter()
            .filter(|g| Some(g.id) != here)
            .filter_map(|g| {
                let list: Vec<&Emoji> = g.emojis.iter().filter(|e| e.available).collect();
                (!list.is_empty()).then_some((g, list))
            })
            .collect()
    }

    /// Empreinte de tout ce dont dépend ce que le sélecteur propose dans `channel` : abonnement,
    /// permission des emojis d'ailleurs, et pour chaque serveur ses emojis (identifiant,
    /// disponibilité, rôles demandés) et mes rôles. Elle change quand [`Store::picker_emojis`] ou
    /// [`Store::locked_emojis`] changeraient ; un simple repliement d'entiers, sans allocation.
    pub fn picker_stamp(&self, channel: u64) -> u64 {
        if let Some((rev, chan, stamp)) = self.picker_memo.get()
            && rev == self.picker_rev
            && chan == channel
        {
            return stamp;
        }
        let stamp = self.picker_stamp_fresh(channel);
        self.picker_memo.set(Some((self.picker_rev, channel, stamp)));
        stamp
    }

    /// Le calcul de [`Store::picker_stamp`], sans la mémoire.
    fn picker_stamp_fresh(&self, channel: u64) -> u64 {
        fn mix(h: u64, v: u64) -> u64 {
            (h ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23)
        }
        let here = self.guild_of(channel);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        h = mix(h, u64::from(self.has_nitro()) | u64::from(self.account.profile.ready().is_some()) << 1);
        h = mix(h, here.unwrap_or(0));
        h = mix(h, u64::from(self.can(channel, Permissions::USE_EXTERNAL_EMOJIS) == Verdict::Refuse));
        h = mix(h, u64::from(self.can(channel, Permissions::USE_EXTERNAL_STICKERS) == Verdict::Refuse));
        for g in &self.guilds {
            h = mix(h, g.id);
            // Nom et icône : ils titrent la section du serveur.
            let mut named = std::collections::hash_map::DefaultHasher::new();
            (&g.name, g.icon).hash(&mut named);
            h = mix(h, named.finish());
            h = mix(h, g.emojis.len() as u64);
            for e in &g.emojis {
                h = mix(h, e.id ^ u64::from(e.available) << 63 ^ u64::from(e.animated) << 62 ^ (e.roles.len() as u64) << 56);
                // Le nom : un emoji renommé se cherche et s'inspecte sous son nouveau nom.
                for b in e.name.bytes() {
                    h = mix(h, u64::from(b));
                }
                for r in &e.roles {
                    h = mix(h, *r);
                }
            }
            if let Some(me) = &g.me {
                for r in &me.roles {
                    h = mix(h, *r);
                }
            }
            // Autocollants : identifiant, disponibilité et nom (cherché et montré).
            let stickers = self.stickers.guild(g.id);
            h = mix(h, stickers.len() as u64);
            for s in stickers {
                h = mix(h, s.id ^ u64::from(s.available) << 63);
                for b in s.name.bytes() {
                    h = mix(h, u64::from(b));
                }
            }
        }
        h
    }

    /// Autocollants disponibles d'un serveur (la liste est vide s'il n'en a pas).
    fn available_stickers(&self, guild: u64) -> Vec<&GuildSticker> {
        self.stickers.guild(guild).iter().filter(|s| s.available).collect()
    }

    /// Les autocollants des autres serveurs sont envoyables : Nitro, et dans un
    /// salon de serveur la permission USE_EXTERNAL_STICKERS (toujours permise en MP).
    fn external_stickers_ok(&self, channel: u64) -> bool {
        self.has_nitro() && (self.guild_of(channel).is_none() || self.can(channel, Permissions::USE_EXTERNAL_STICKERS) != Verdict::Refuse)
    }

    /// Autocollants envoyables dans `channel`, par serveur : d'abord ceux du
    /// serveur du salon (disponibles), puis, avec Nitro et la permission
    /// USE_EXTERNAL_STICKERS, ceux des autres serveurs. En MP : ceux des
    /// serveurs seulement, avec Nitro.
    pub fn picker_stickers(&self, channel: u64) -> Vec<(&Guild, Vec<&GuildSticker>)> {
        let here = self.guild_of(channel);
        let mut out = Vec::new();
        if let Some(g) = here.and_then(|id| self.guilds.iter().find(|g| g.id == id)) {
            let list = self.available_stickers(g.id);
            if !list.is_empty() {
                out.push((g, list));
            }
        }
        if self.external_stickers_ok(channel) {
            for g in self.guilds.iter().filter(|g| Some(g.id) != here) {
                let list = self.available_stickers(g.id);
                if !list.is_empty() {
                    out.push((g, list));
                }
            }
        }
        out
    }

    /// Autocollants des autres serveurs qu'on ne peut pas envoyer dans `channel`
    /// (sans Nitro, ou avec Nitro mais sans USE_EXTERNAL_STICKERS) : le sélecteur
    /// les montre grisés, avec l'explication. Profil pas encore lu : on ne sait pas
    /// s'il y a Nitro, rien n'est verrouillé (comme [`Store::locked_emojis`]).
    pub fn locked_stickers(&self, channel: u64) -> Vec<(&Guild, Vec<&GuildSticker>)> {
        if self.account.profile.ready().is_none() || self.external_stickers_ok(channel) {
            return Vec::new();
        }
        let here = self.guild_of(channel);
        self.guilds
            .iter()
            .filter(|g| Some(g.id) != here)
            .filter_map(|g| {
                let list = self.available_stickers(g.id);
                (!list.is_empty()).then_some((g, list))
            })
            .collect()
    }

    /// Autocollants à proposer pendant la frappe de `word` dans `channel` :
    /// ceux de [`Store::picker_stickers`] dont un mot du nom ou une étiquette
    /// commence par `word` (sans casse ni accents), [`STICKER_HINTS`] au plus.
    pub fn sticker_hints(&self, channel: u64, word: &str) -> Vec<&GuildSticker> {
        let q = crate::state::nav::fold(word);
        if q.is_empty() {
            return Vec::new();
        }
        self.picker_stickers(channel).into_iter().flat_map(|(_, list)| list).filter(|s| s.words().any(|w| crate::state::nav::fold(w).starts_with(&q))).take(STICKER_HINTS).collect()
    }
}

/// Autocollants proposés à la fois pendant la frappe.
pub const STICKER_HINTS: usize = 6;

#[cfg(test)]
mod tests {
    use crate::state::emoji::{GuildSticker, StickerEvent, StickerFormat};
    use crate::state::model::{Channel, ChannelKind, Emoji, Guild, User};
    use crate::state::perms::Permissions;
    use crate::state::{Event, Store};

    fn emoji(id: u64, roles: Vec<u64>) -> Emoji {
        Emoji { id, name: format!("e{id}"), animated: false, available: id != 3, roles }
    }

    /// L'empreinte ne bouge pas tant que rien de ce que le sélecteur montre ne change, et bouge sinon.
    #[test]
    fn picker_stamp_follows_what_the_picker_shows() {
        let mut s = Store::new();
        let chan = Channel { id: 100, name: "g".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 };
        let mut g = Guild::new(9, "Ici".into(), vec![chan]);
        g.emojis = vec![emoji(1, Vec::new())];
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds: vec![g], dms: Vec::new() });
        let first = s.picker_stamp(100);
        assert_eq!(first, s.picker_stamp(100), "rien n'a changé");
        assert_ne!(first, s.picker_stamp(101), "un autre salon");
        s.apply(Event::GuildEmojis { guild_id: 9, emojis: vec![emoji(1, Vec::new()), emoji(2, Vec::new())] });
        let added = s.picker_stamp(100);
        assert_ne!(first, added, "un emoji ajouté");
        s.apply(Event::GuildEmojis { guild_id: 9, emojis: vec![emoji(1, Vec::new()), emoji(3, Vec::new())] });
        assert_ne!(added, s.picker_stamp(100), "un emoji remplacé, même nombre");
        s.apply(Event::GuildEmojis { guild_id: 9, emojis: vec![emoji(1, vec![5]), emoji(3, Vec::new())] });
        let roles = s.picker_stamp(100);
        s.apply(Event::GuildEmojis { guild_id: 9, emojis: vec![emoji(1, vec![6]), emoji(3, Vec::new())] });
        assert_ne!(roles, s.picker_stamp(100), "un autre rôle demandé");
    }

    #[test]
    fn picker_stamp_is_kept_between_events() {
        let mut s = Store::new();
        let guilds: Vec<Guild> = (0..200u64)
            .map(|i| {
                let chan = Channel { id: 1000 + i, name: "g".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 };
                let mut g = Guild::new(9 + i, format!("Serveur {i}"), vec![chan]);
                g.emojis = (0..100).map(|k| emoji(i * 1000 + k + 10, Vec::new())).collect();
                g
            })
            .collect();
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds, dms: Vec::new() });
        assert!(s.picker_stamp(1000) == s.picker_stamp_fresh(1000));
        // Un événement de message ne refait pas l'empreinte ; un événement de serveur, si.
        let before = s.picker_rev;
        s.apply(Event::TypingStart { channel_id: 1000, user_id: 2, name: None });
        assert!(s.picker_rev == before);
        s.apply(Event::GuildEmojis { guild_id: 9, emojis: vec![emoji(5, Vec::new())] });
        assert!(s.picker_rev != before);
        assert!(s.picker_stamp(1000) == s.picker_stamp_fresh(1000));
    }

    #[test]
    fn current_guild_only_without_nitro() {
        let mut s = Store::new();
        let chan = Channel { id: 100, name: "g".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 };
        let mut g = Guild::new(9, "Ici".into(), vec![chan]);
        g.emojis = vec![emoji(1, Vec::new()), emoji(3, Vec::new())];
        let mut other = Guild::new(8, "Ailleurs".into(), Vec::new());
        other.emojis = vec![emoji(2, Vec::new())];
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds: vec![g, other], dms: Vec::new() });
        let got: Vec<(u64, Vec<u64>)> = s.picker_emojis(100).iter().map(|(g, l)| (g.id, l.iter().map(|e| e.id).collect())).collect();
        assert_eq!(got, [(9, vec![1])]);
        // Profil pas encore lu : on ne sait pas s'il y a Nitro, rien n'est montré verrouillé.
        assert!(s.locked_emojis(100).is_empty());
        let stickers = vec![
            GuildSticker { id: 5, name: "a".into(), format: StickerFormat::Png, available: true, tags: String::new() },
            GuildSticker { id: 6, name: "b".into(), format: StickerFormat::Png, available: false, tags: String::new() },
        ];
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: 9, stickers }));
        assert_eq!(s.picker_stickers(100).iter().flat_map(|(_, l)| l.iter().map(|s| s.id)).collect::<Vec<_>>(), [5]);
        assert!(s.picker_stickers(12345).is_empty());
        // Suggestions : début d'un mot du nom ou d'une étiquette, sans casse
        // ni accents ; jamais un autocollant indisponible, six au plus.
        let mut stickers: Vec<GuildSticker> = (10..20).map(|id| GuildSticker { id, name: format!("Chat n°{id}"), format: StickerFormat::Png, available: true, tags: String::new() }).collect();
        stickers.push(GuildSticker { id: 30, name: "Fête d'été".into(), format: StickerFormat::Png, available: true, tags: "tada, bravo".into() });
        stickers.push(GuildSticker { id: 31, name: "Été perdu".into(), format: StickerFormat::Png, available: false, tags: String::new() });
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: 9, stickers }));
        let hints = |s: &Store, w: &str| s.sticker_hints(100, w).iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(hints(&s, "ETE"), [30]);
        assert_eq!(hints(&s, "brav"), [30]);
        assert_eq!(hints(&s, "avo"), [] as [u64; 0], "le début d'un mot, pas son milieu");
        assert_eq!(hints(&s, "chat"), [10, 11, 12, 13, 14, 15]);
        assert!(hints(&s, "").is_empty() && s.sticker_hints(12345, "chat").is_empty());
        s.apply(Event::GuildDelete(9));
        assert!(s.stickers.guild(9).is_empty());
    }

    const SERVER_A: u64 = 9;
    const SERVER_B: u64 = 8;
    const CHAN_A: u64 = 100;
    const DM: u64 = 500;

    fn sticker(id: u64) -> GuildSticker {
        GuildSticker { id, name: format!("s{id}"), format: StickerFormat::Png, available: true, tags: String::new() }
    }

    /// Deux serveurs, un autocollant disponible chacun (A : 1, B : 2, et 3 indisponible), un MP.
    /// `external` : USE_EXTERNAL_STICKERS permise dans le salon de A.
    fn two_servers(premium: Option<u8>, external: bool) -> Store {
        use crate::state::model::{Member, Overwrite, OverwriteKind, Role};
        use crate::state::usersettings::{AccountEvent, Profile};
        let mut s = Store::new();
        let deny = if external { Permissions(0) } else { Permissions::USE_EXTERNAL_STICKERS };
        let overwrites = vec![Overwrite { id: SERVER_A, kind: OverwriteKind::Role, allow: Permissions(0), deny }];
        let chan = Channel { id: CHAN_A, name: "g".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(overwrites), slowmode: 0 };
        let mut a = Guild::new(SERVER_A, "A".into(), vec![chan]);
        a.roles = vec![Role { id: SERVER_A, name: "@everyone".into(), color: 0, position: 0, permissions: Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::USE_EXTERNAL_STICKERS, mentionable: false }];
        a.me = Some(Member::default());
        a.owner_id = Some(999);
        let mut b = Guild::new(SERVER_B, "B".into(), Vec::new());
        b.owner_id = Some(999);
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds: vec![a, b], dms: Vec::new() });
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: SERVER_A, stickers: vec![sticker(1)] }));
        let mut gone = sticker(3);
        gone.available = false;
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: SERVER_B, stickers: vec![sticker(2), gone] }));
        if let Some(premium) = premium {
            s.apply(Event::Account(AccountEvent::Profile(Ok(Profile { premium, ..Default::default() }))));
        }
        s
    }

    fn ids(list: Vec<(&Guild, Vec<&GuildSticker>)>) -> Vec<(u64, Vec<u64>)> {
        list.into_iter().map(|(g, l)| (g.id, l.iter().map(|s| s.id).collect())).collect()
    }

    /// MP sans Nitro : rien d'envoyable, tout est verrouillé (serveurs et ordre du magasin).
    #[test]
    fn direct_message_without_nitro_locks_every_server() {
        let s = two_servers(Some(0), true);
        assert!(s.picker_stickers(DM).is_empty());
        assert_eq!(ids(s.locked_stickers(DM)), [(SERVER_A, vec![1]), (SERVER_B, vec![2])]);
        assert!(s.sticker_hints(DM, "s1").is_empty(), "jamais un verrouillé dans les suggestions");
    }

    #[test]
    fn server_without_nitro_sends_its_own_and_locks_the_others() {
        let s = two_servers(Some(0), true);
        assert_eq!(ids(s.picker_stickers(CHAN_A)), [(SERVER_A, vec![1])]);
        assert_eq!(ids(s.locked_stickers(CHAN_A)), [(SERVER_B, vec![2])]);
        assert_eq!(s.sticker_hints(CHAN_A, "s").iter().map(|x| x.id).collect::<Vec<_>>(), [1], "seul l'envoyable est suggéré");
    }

    #[test]
    fn nitro_sends_its_own_then_the_others() {
        let s = two_servers(Some(2), true);
        assert_eq!(ids(s.picker_stickers(CHAN_A)), [(SERVER_A, vec![1]), (SERVER_B, vec![2])]);
        assert!(s.locked_stickers(CHAN_A).is_empty());
        // En MP avec Nitro : ceux de tous les serveurs.
        assert_eq!(ids(s.picker_stickers(DM)), [(SERVER_A, vec![1]), (SERVER_B, vec![2])]);
        assert!(s.locked_stickers(DM).is_empty());
    }

    /// Nitro mais USE_EXTERNAL_STICKERS refusée dans ce salon : les autres serveurs sont verrouillés.
    #[test]
    fn nitro_without_the_external_permission_locks_the_others() {
        let s = two_servers(Some(2), false);
        assert_eq!(ids(s.picker_stickers(CHAN_A)), [(SERVER_A, vec![1])]);
        assert_eq!(ids(s.locked_stickers(CHAN_A)), [(SERVER_B, vec![2])]);
        assert!(s.sticker_hints(CHAN_A, "s2").is_empty());
        // L'empreinte le sait : la grille mémorisée change avec la permission.
        assert_ne!(s.picker_stamp(CHAN_A), two_servers(Some(2), true).picker_stamp(CHAN_A));
    }

    /// Profil pas encore lu : on ne sait pas s'il y a Nitro, rien n'est verrouillé.
    #[test]
    fn unread_profile_locks_nothing() {
        let s = two_servers(None, true);
        assert!(s.locked_stickers(CHAN_A).is_empty() && s.locked_stickers(DM).is_empty());
        assert_eq!(ids(s.picker_stickers(CHAN_A)), [(SERVER_A, vec![1])]);
    }

    /// Un autocollant qui apparaît ou disparaît change l'empreinte du sélecteur.
    #[test]
    fn picker_stamp_follows_the_stickers() {
        let mut s = two_servers(Some(2), true);
        let first = s.picker_stamp(CHAN_A);
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: SERVER_A, stickers: vec![sticker(1), sticker(4)] }));
        let added = s.picker_stamp(CHAN_A);
        assert_ne!(first, added);
        let mut gone = sticker(4);
        gone.available = false;
        s.apply(Event::Stickers(StickerEvent::Guild { guild_id: SERVER_A, stickers: vec![sticker(1), gone] }));
        assert_ne!(added, s.picker_stamp(CHAN_A));
    }
}
