//! Profil public d'un serveur, pour la carte qui s'ouvre au clic sur un tag de serveur.
//!
//! Source : `GET /guilds/{id}/profile`, la route que le client appelle (non documentée
//! officiellement). Une seule demande par geste (le clic sur un tag), jamais au survol, jamais
//! à la mise en forme d'un message, jamais à la volée : une réponse en cache valide ne repart pas,
//! un échec reste affiché avec « Réessayer » (un clic, une demande). Cache borné et daté ; au plus
//! une demande en vol par serveur et deux en tout. Idée du cache de Serein
//! (crates/client-core/src/profile.rs), réécrite ici.

use super::cosmetics::GuildTag;
use super::event::Cmd;
use super::image::ImageHash;
use super::notice::Status;
use super::store::now_ms;
use super::{Problem, Store};
use std::collections::HashMap;

/// Entrées gardées au plus.
pub const MAX_ENTRIES: usize = 32;
/// Durée de validité d'une réponse (ms).
pub const VALID_MS: i64 = 5 * 60 * 1000;
/// Demandes en vol au plus, tous serveurs confondus.
pub const MAX_IN_FLIGHT: usize = 2;
/// Taille maximale d'une réponse lue.
pub const MAX_WIRE: usize = 64 * 1024;

/// Ce que la carte montre d'un serveur.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuildProfile {
    pub name: String,
    pub icon: Option<ImageHash>,
    pub tag: Option<GuildTag>,
    pub members: u64,
    pub online: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuildProfileCmd {
    Get { guild: u64 },
}

#[derive(Debug)]
pub enum GuildProfileEvent {
    Got { guild: u64, result: Result<GuildProfile, Problem> },
}

/// État d'un serveur dans le cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Loading,
    Ready(GuildProfile),
    Failed(Problem),
}

#[derive(Default)]
pub struct GuildProfiles {
    slots: HashMap<u64, (Entry, i64)>,
}

impl GuildProfiles {
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    pub fn get(&self, guild: u64) -> Option<&Entry> {
        self.slots.get(&guild).map(|(e, _)| e)
    }

    fn in_flight(&self) -> usize {
        self.slots.values().filter(|(e, _)| *e == Entry::Loading).count()
    }

    fn put(&mut self, guild: u64, entry: Entry, now: i64) {
        if !self.slots.contains_key(&guild)
            && self.slots.len() >= MAX_ENTRIES
            && let Some(old) = self.slots.iter().filter(|(_, (e, _))| *e != Entry::Loading).min_by_key(|(_, (_, at))| *at).map(|(g, _)| *g)
        {
            self.slots.remove(&old);
        }
        self.slots.insert(guild, (entry, now));
    }

    /// Un clic sur le tag de `guild` : vrai si une demande doit partir. Un cache valide, une
    /// demande déjà en vol ou un échec affiché (« Réessayer » le relance) n'envoient rien.
    fn open(&mut self, guild: u64, now: i64, offline: bool) -> bool {
        match self.slots.get(&guild) {
            Some((Entry::Loading | Entry::Failed(_), _)) => return false,
            Some((Entry::Ready(_), at)) if now.saturating_sub(*at) < VALID_MS => return false,
            _ => {}
        }
        self.ask(guild, now, offline)
    }

    /// Demande à (re)faire : l'entrée devient `Loading`, ou `Failed` si elle ne peut pas partir.
    fn ask(&mut self, guild: u64, now: i64, offline: bool) -> bool {
        if offline {
            self.put(guild, Entry::Failed(Problem::Network(String::new())), now);
            return false;
        }
        if self.in_flight() >= MAX_IN_FLIGHT {
            self.put(guild, Entry::Failed(Problem::TooManyRequests), now);
            return false;
        }
        self.put(guild, Entry::Loading, now);
        true
    }

    fn done(&mut self, guild: u64, result: Result<GuildProfile, Problem>, now: i64) {
        // Seule une demande en vol reçoit une réponse (une réponse tardive après un changement de compte est ignorée).
        if matches!(self.slots.get(&guild), Some((Entry::Loading, _))) {
            self.put(guild, result.map_or_else(Entry::Failed, Entry::Ready), now);
        }
    }
}

impl Store {
    fn offline_now(&self) -> bool {
        matches!(self.status, Status::Disconnected { .. } | Status::IdentifyCap { .. } | Status::PacketTooLarge)
    }

    /// Clic sur un tag de serveur : demande le profil si le cache ne l'a pas (ou plus).
    pub fn guild_profile_open(&mut self, guild: u64) {
        self.guild_profile_open_at(guild, now_ms());
    }

    pub(crate) fn guild_profile_open_at(&mut self, guild: u64, now: i64) {
        let offline = self.offline_now();
        if self.guild_profiles.open(guild, now, offline) {
            self.push_command(Cmd::GuildProfile(GuildProfileCmd::Get { guild }));
        }
    }

    /// « Réessayer » : une demande par clic.
    pub fn guild_profile_retry(&mut self, guild: u64) {
        let offline = self.offline_now();
        if matches!(self.guild_profiles.get(guild), Some(Entry::Failed(_))) && self.guild_profiles.ask(guild, now_ms(), offline) {
            self.push_command(Cmd::GuildProfile(GuildProfileCmd::Get { guild }));
        }
    }

    pub(super) fn apply_guild_profile(&mut self, e: GuildProfileEvent) {
        let GuildProfileEvent::Got { guild, result } = e;
        self.guild_profiles.done(guild, result, now_ms());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Event;

    fn profile(name: &str) -> GuildProfile {
        GuildProfile { name: name.into(), icon: None, tag: GuildTag::new(1, "ABCD", None), members: 120, online: 7 }
    }

    fn cmds(s: &mut Store) -> Vec<Cmd> {
        s.take_commands()
    }

    #[test]
    fn a_click_asks_once_then_the_cache_answers() {
        let mut s = Store::new();
        s.guild_profile_open_at(5, 1_000);
        assert_eq!(cmds(&mut s), vec![Cmd::GuildProfile(GuildProfileCmd::Get { guild: 5 })]);
        // En vol : un second clic n'envoie rien.
        s.guild_profile_open_at(5, 1_500);
        assert!(cmds(&mut s).is_empty());
        s.apply(Event::GuildProfile(GuildProfileEvent::Got { guild: 5, result: Ok(profile("Atelier")) }));
        assert_eq!(s.guild_profiles.get(5), Some(&Entry::Ready(profile("Atelier"))));
        // Dans les 5 minutes : rien ; après : une nouvelle demande.
        s.guild_profile_open_at(5, 1_000 + VALID_MS / 2);
        assert!(cmds(&mut s).is_empty());
    }

    #[test]
    fn an_expired_entry_is_asked_again() {
        let mut g = GuildProfiles::default();
        assert!(g.open(5, 0, false));
        g.done(5, Ok(profile("A")), 0);
        assert!(!g.open(5, VALID_MS - 1, false));
        assert!(g.open(5, VALID_MS, false));
    }

    #[test]
    fn at_most_two_requests_fly_and_a_failure_waits_for_a_click() {
        let mut g = GuildProfiles::default();
        assert!(g.open(1, 0, false) && g.open(2, 0, false));
        assert!(!g.open(3, 0, false), "troisième serveur : aucune commande");
        assert_eq!(g.get(3), Some(&Entry::Failed(Problem::TooManyRequests)));
        // Un échec n'est pas relancé par un nouveau clic sur le tag : seul « Réessayer » le fait.
        assert!(!g.open(3, 1, false));
        g.done(1, Err(Problem::Forbidden), 2);
        assert!(g.ask(3, 3, false));
        assert_eq!(g.get(3), Some(&Entry::Loading));
    }

    #[test]
    fn offline_sends_nothing() {
        let mut g = GuildProfiles::default();
        assert!(!g.open(1, 0, true));
        assert_eq!(g.get(1), Some(&Entry::Failed(Problem::Network(String::new()))));
    }

    #[test]
    fn the_cache_is_bounded_and_unsolicited_answers_are_ignored() {
        let mut g = GuildProfiles::default();
        for id in 0..(MAX_ENTRIES as u64 + 10) {
            assert!(g.open(id, id as i64, false));
            g.done(id, Ok(profile("x")), id as i64);
        }
        assert_eq!(g.slots.len(), MAX_ENTRIES);
        assert!(g.get(0).is_none() && g.get(MAX_ENTRIES as u64 + 9).is_some());
        g.done(9_999, Ok(profile("jamais demandé")), 0);
        assert!(g.get(9_999).is_none());
    }

    #[test]
    fn retry_sends_one_request_per_click_and_only_after_a_failure() {
        let mut s = Store::new();
        s.guild_profile_retry(5);
        assert!(cmds(&mut s).is_empty(), "rien à réessayer");
        s.guild_profile_open_at(5, 0);
        cmds(&mut s);
        s.apply(Event::GuildProfile(GuildProfileEvent::Got { guild: 5, result: Err(Problem::Http(404)) }));
        s.guild_profile_retry(5);
        assert_eq!(cmds(&mut s), vec![Cmd::GuildProfile(GuildProfileCmd::Get { guild: 5 })]);
        s.guild_profile_retry(5);
        assert!(cmds(&mut s).is_empty(), "déjà en vol");
    }
}
