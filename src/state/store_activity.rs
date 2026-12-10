//! Raccord du magasin avec le lot C3 : réglages synchronisés (statut,
//! `show_current_game`, statut personnalisé) → ma présence voulue, et clics
//! sur les boutons d'activité des autres. Module enfant de `store`.

use super::super::activity::{ActivityCmd, IdleCfg, OwnCustom, OwnPresence, AFK_DEFAULT_S};
use super::super::event::Cmd;
use super::super::notice::Status;
use super::super::usersettings::schema::{Key, SValue};
use super::{now_ms, Store};

/// Délai (ms) avant de réécrire un statut à durée échue dont l'écriture précédente n'a rien changé.
const EXPIRY_RETRY_MS: i64 = 60_000;

impl Store {
    /// Ma présence d'après les réglages synchronisés ; `None` tant qu'ils
    /// sont inconnus.
    pub fn own_presence(&self) -> Option<OwnPresence> {
        let status = match self.account.value(Key::Status) {
            Some(SValue::Str(s)) => Some(s.as_str()),
            _ => None,
        };
        let show = self.account.bool(Key::ShowCurrentGame).unwrap_or(false);
        let now = now_ms();
        let custom = self
            .account
            .snapshot()
            .custom_status
            .as_ref()
            .filter(|c| !c.is_empty() && !c.expired(now))
            .map(|c| OwnCustom { text: c.text.clone(), emoji_name: c.emoji_name.clone(), emoji_id: c.emoji_id });
        self.activity.wish(status, show, custom)
    }

    /// Statut à durée (lot L44) : l'échéance passée, le statut redevient « en ligne » (même si Ferrocord était
    /// fermé à l'échéance : le premier passage après la lecture des réglages l'écrit). Rend le délai (ms) avant
    /// l'échéance tant qu'elle n'est pas passée ; `None` : rien à attendre.
    pub fn status_expiry_tick(&mut self) -> Option<u64> {
        let at = self.account.status_expires_at_ms();
        if at == 0 {
            return None;
        }
        let now = self.now();
        if self.account.status_expired(now) {
            // Une tentative déjà faite n'est pas renvoyée avant la relecture des réglages ou le délai : un
            // échec de l'écriture remet l'ancien statut, et sans cette borne chaque retour la relancerait.
            if let Some(t) = self.expiry_tried {
                let wait = t.saturating_add(EXPIRY_RETRY_MS).saturating_sub(now);
                if wait > 0 {
                    return Some(u64::try_from(wait).unwrap_or(0));
                }
            }
            // Réglages occupés (écriture en cours) ou inconnus : la prochaine image réessaie.
            if self.account.set_status("online", 0, now).is_ok() {
                self.expiry_tried = Some(now);
            }
            return None;
        }
        Some(u64::try_from(i64::try_from(at).unwrap_or(i64::MAX).saturating_sub(now)).unwrap_or(0))
    }

    pub(super) fn activity_commands(&mut self) -> Vec<ActivityCmd> {
        #[cfg(test)]
        self.probes.activity_calls.set(self.probes.activity_calls.get() + 1);
        let connected = self.status == Status::Connected && self.me.is_some();
        let show = self.account.bool(Key::ShowCurrentGame);
        let presence = if connected { self.own_presence() } else { None };
        let mut out = self.activity.commands(connected, show, presence);
        if connected {
            out.extend(self.activity.idle_command(self.idle_cfg()));
        }
        out
    }

    /// Délai du compte avant `afk` (plafonné à l'inactivité automatique) et appel en cours.
    pub(super) fn idle_cfg(&self) -> IdleCfg {
        let afk_after_s = match self.account.value(Key::AfkTimeout) {
            Some(SValue::U32(s)) => (*s).min(AFK_DEFAULT_S),
            _ => AFK_DEFAULT_S,
        };
        // Un appel tenu par Ferrocord (serveur ou appel privé) : jamais absent ni inactif.
        // Un appel en cours sur un autre appareil du compte ne compte pas : ce PC n'y est pas.
        let in_call = self.voice.me.is_some();
        IdleCfg { afk_after_s, in_call }
    }

    /// « Charger les images » d'une application Rich Presence branchée.
    pub fn load_rpc_assets(&mut self, app_id: u64) {
        if let Some(c) = self.activity.load_assets(app_id) {
            self.outbox.push(Cmd::Activity(c));
        }
    }

    /// Clic sur le bouton `index` d'une activité de `user_id`.
    pub fn activity_button(&mut self, user_id: u64, session_id: &str, app_id: Option<u64>, index: usize) {
        if let Some(c) = self.activity.button(user_id, session_id, app_id, index) {
            self.outbox.push(Cmd::Activity(c));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::{Avatar, User};
    use crate::state::usersettings::proto::Msg;
    use crate::state::usersettings::{schema, AccountEvent};
    use crate::state::voice::{VoiceEvent, VoiceState};
    use crate::state::Event;

    const ME: u64 = 1;

    fn store() -> Store {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::default_for(ME) }, guilds: vec![], dms: vec![] });
        s
    }

    fn load_afk(s: &mut Store, seconds: u32) {
        let mut root = Msg::default();
        schema::write(&mut root, Key::AfkTimeout, &SValue::U32(seconds)).unwrap();
        s.account.apply(AccountEvent::Proto { bytes: Some(root.encode()), partial: false });
    }

    /// Délai du compte repris tel quel sous les dix minutes, plafonné au-delà ; par défaut dix minutes.
    #[test]
    fn the_account_delay_feeds_the_thresholds() {
        let mut s = store();
        assert_eq!(s.idle_cfg(), IdleCfg { afk_after_s: AFK_DEFAULT_S, in_call: false }, "réglages inconnus");
        load_afk(&mut s, 120);
        assert_eq!(s.idle_cfg().afk_after_s, 120);
        load_afk(&mut s, 7200);
        assert_eq!(s.idle_cfg().afk_after_s, AFK_DEFAULT_S, "plafonné à l'inactivité automatique");
    }

    /// En appel (un salon vocal tenu par ce Ferrocord), le magasin le dit à la tâche d'inactivité.
    #[test]
    fn a_call_held_by_this_client_is_a_call() {
        let mut s = store();
        assert!(!s.idle_cfg().in_call);
        let other = VoiceState { user_id: ME + 1, guild_id: Some(7), channel_id: 9, ..Default::default() };
        s.apply(Event::Voice(VoiceEvent::States(vec![other])));
        assert!(!s.idle_cfg().in_call, "la voix d'un autre ne compte pas");
        let mine = VoiceState { user_id: ME, guild_id: Some(7), channel_id: 9, ..Default::default() };
        s.apply(Event::Voice(VoiceEvent::States(vec![mine])));
        assert!(!s.idle_cfg().in_call, "un appel d'un autre appareil du compte ne retient pas ce PC");
        s.voice.me = Some(crate::state::voice::MyVoice { guild_id: Some(7), channel_id: 9 });
        assert!(s.idle_cfg().in_call);
    }
}
