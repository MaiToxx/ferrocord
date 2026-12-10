//! Appels privés et de groupe, tableau de sons (lot V6). Qui est dans quel
//! salon vocal : `state::voice` (lot V4). Le réseau est dans `net::calls`.
//!
//! Appels : non documentés par Discord ; forme vérifiée sur docs.discord.food
//! (« Gateway Events » : CALL_CREATE / UPDATE / DELETE ; « Channels » : Ring
//! et Stop Ringing Channel Recipients) le 13 novembre 2026. Sonner exige un
//! appel en cours : « Appeler » rejoint d'abord le salon (connexion vocale,
//! hors de ce lot), puis fait sonner dès que l'appel existe (CALL_CREATE).
//!
//! Tableau de sons : documenté (ressource Soundboard). Envoyer un son exige
//! d'être connecté au salon, sans sourdine ni micro coupé.
//!
//! Rien ne part sans geste de l'utilisateur, sauf la question « un appel
//! est-il déjà en cours ? » (op 13), posée à l'ouverture de la session pour
//! les conversations privées récentes ([`Store::ask_call`]).

use super::admin::expressions::Sound;
use super::event::{Cmd, Event};
use super::model::DISCORD_EPOCH;
use super::notice::Problem;
use super::store::{Effect, Store};
use super::voice::VoiceState;
use std::collections::{HashMap, HashSet, VecDeque};

/// Sons joués par les autres gardés pour l'affichage, au plus (les plus anciens partent).
pub const MAX_EFFECTS: usize = 16;
/// Sons à jouer en attente du moteur audio (V7), au plus.
pub const MAX_PLAYS: usize = 16;
/// Durée d'affichage d'un son joué par quelqu'un (ms).
pub const EFFECT_SHOWN_MS: i64 = 5_000;
/// Durée de l'émoji flottant d'une réaction en vocal (ms).
pub const REACTION_SHOWN_MS: i64 = 3_000;
/// Réactions proposées en vocal (émoji Unicode, animation de base).
pub const REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "🎉", "👏"];
/// Serveurs dont on demande les sons d'un coup (« sons des autres serveurs »), au plus.
pub const MAX_OTHER_GUILDS: usize = 25;
/// Conversations privées interrogées à l'ouverture d'une session, au plus.
pub const ASK_AT_READY: usize = 15;
/// … et seulement celles dont le dernier message a moins d'un jour : un
/// appel en cours y a laissé le message de son début.
pub const ASK_RECENT_MS: i64 = 24 * 3600 * 1000;
/// Écart minimal entre deux demandes pour la même conversation (ms).
pub const ASK_AGAIN_MS: i64 = 30_000;
/// Avance tolérée de l'horloge de Discord sur la nôtre (ms) : un dernier
/// message daté plus loin dans le futur n'est pas « récent », il est faux.
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;

/// Appel en cours dans un MP ou un groupe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub channel_id: u64,
    /// Message système de l'appel : son identifiant date le début de l'appel.
    pub message_id: Option<u64>,
    pub region: Option<String>,
    /// Personnes qu'on fait sonner en ce moment.
    pub ringing: Vec<u64>,
    /// Appel indisponible (panne chez Discord).
    pub unavailable: bool,
}

impl Call {
    /// Début de l'appel (ms Unix), tiré de l'identifiant de son message.
    pub fn started_ms(&self) -> Option<i64> {
        self.message_id.map(snowflake_ms)
    }
}

pub fn snowflake_ms(id: u64) -> i64 {
    i64::try_from((id >> 22) + DISCORD_EPOCH).unwrap_or(i64::MAX)
}

/// Emoji d'un effet vocal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectEmoji {
    Unicode(String),
    Custom { id: u64, name: String },
}

/// VOICE_CHANNEL_EFFECT_SEND : quelqu'un a joué un son ou envoyé une réaction.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectSend {
    pub guild_id: Option<u64>,
    pub channel_id: u64,
    pub user_id: u64,
    pub sound_id: Option<u64>,
    /// 0 à 1.
    pub sound_volume: Option<f32>,
    pub emoji: Option<EffectEmoji>,
}

/// Son joué par quelqu'un, montré quelques secondes.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectSeen {
    pub effect: EffectSend,
    /// Arrivée (ms Unix, heure de Discord).
    pub at_ms: i64,
}

/// Son à jouer sur ce poste : la lecture est faite par le moteur audio (V7),
/// qui vide la file par [`Store::take_sound_plays`].
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlay {
    pub channel_id: u64,
    /// Qui l'a joué (pour couper les sons d'une personne).
    pub user_id: u64,
    pub sound_id: u64,
    /// 0 à 1.
    pub volume: f32,
}

/// Chargement d'une liste.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Loadable<T> {
    #[default]
    Absent,
    Loading,
    Ready(T),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallAction {
    Ring,
    StopRinging,
    DefaultSounds,
    GuildSounds,
    SendSound,
    SendReaction,
}

/// Interface -> réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallCmd {
    /// `POST /channels/{id}/call/ring` ; `None` : tout le monde.
    Ring { channel_id: u64, recipients: Option<Vec<u64>> },
    /// `POST /channels/{id}/call/stop-ringing`.
    StopRinging { channel_id: u64, recipients: Vec<u64> },
    /// `GET /soundboard-default-sounds`.
    DefaultSounds,
    /// `GET /guilds/{id}/soundboard-sounds` (la réponse va à `state::admin::expressions`).
    GuildSounds { guild_id: u64 },
    /// `POST /channels/{id}/send-soundboard-sound`.
    SendSound { channel_id: u64, sound_id: u64, source_guild_id: Option<u64> },
    /// `POST /channels/{id}/voice-channel-effects` : réaction émoji Unicode, animation de base.
    SendReaction { channel_id: u64, emoji: String },
}

impl CallCmd {
    pub fn action(&self) -> (CallAction, u64) {
        match self {
            CallCmd::Ring { channel_id, .. } => (CallAction::Ring, *channel_id),
            CallCmd::StopRinging { channel_id, .. } => (CallAction::StopRinging, *channel_id),
            CallCmd::DefaultSounds => (CallAction::DefaultSounds, 0),
            CallCmd::GuildSounds { guild_id } => (CallAction::GuildSounds, *guild_id),
            CallCmd::SendSound { channel_id, .. } => (CallAction::SendSound, *channel_id),
            CallCmd::SendReaction { channel_id, .. } => (CallAction::SendReaction, *channel_id),
        }
    }
}

/// Réseau -> magasin.
#[derive(Clone, Debug, PartialEq)]
pub enum CallEvent {
    /// CALL_CREATE (`voice_states` présent, rangés dans `state::voice`) ou CALL_UPDATE.
    Upsert { call: Call, voice_states: Option<Vec<VoiceState>> },
    /// CALL_DELETE.
    Delete { channel_id: u64, unavailable: bool },
    /// VOICE_CHANNEL_EFFECT_SEND.
    Effect(EffectSend),
    DefaultSounds(Vec<Sound>),
    Done { action: CallAction, key: u64 },
    /// `problem` : `None` pour un captcha (jamais contourné).
    Failed { action: CallAction, key: u64, problem: Option<Problem> },
}

/// Ce que l'interface annonce après un échec.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallNotice {
    pub action: CallAction,
    pub problem: Option<Problem>,
}

#[derive(Default)]
pub struct Calls {
    calls: HashMap<u64, Call>,
    /// Appels entrants refusés ou acceptés ici : plus de sonnerie locale.
    answered: HashSet<u64>,
    /// « Appeler » : faire sonner dès que l'appel existe.
    pending_ring: HashSet<u64>,
    /// Conversations où j'ai demandé s'il y a un appel, et quand (ms).
    asked: HashMap<u64, i64>,
    default_sounds: Loadable<Vec<Sound>>,
    guild_sounds_asked: HashSet<u64>,
    effects: VecDeque<EffectSeen>,
    plays: VecDeque<SoundPlay>,
    busy: HashSet<(CallAction, u64)>,
    notices: VecDeque<CallNotice>,
}

impl Calls {
    pub fn clear(&mut self) {
        *self = Calls::default();
    }

    /// « Appeler » est oublié pour ce salon (appel quitté, échoué, repris ailleurs) :
    /// la sonnerie ne partira pas au nom de Ferrocord dans un appel qu'il n'a pas rejoint.
    pub fn forget_ring(&mut self, channel: u64) {
        self.pending_ring.remove(&channel);
        self.answered.remove(&channel);
    }

    /// Session neuve (READY) : les appels et états connus peuvent être périmés.
    pub fn session_reset(&mut self) {
        self.calls.clear();
        self.answered.clear();
        self.pending_ring.clear();
        self.asked.clear();
        self.busy.clear();
        self.effects.clear();
    }

    pub fn call(&self, channel: u64) -> Option<&Call> {
        self.calls.get(&channel)
    }

    pub fn default_sounds(&self) -> &Loadable<Vec<Sound>> {
        &self.default_sounds
    }

    pub fn is_busy(&self, action: CallAction, key: u64) -> bool {
        self.busy.contains(&(action, key))
    }

    /// Une action de ce genre est en cours, quelle que soit sa clé.
    pub fn is_busy_any(&self, action: CallAction) -> bool {
        self.busy.iter().any(|(a, _)| *a == action)
    }

    /// « Appeler » demandé, sonnerie pas encore partie.
    pub fn calling(&self, channel: u64) -> bool {
        self.pending_ring.contains(&channel)
    }

    /// Sons joués par les autres dans ce salon depuis moins de [`EFFECT_SHOWN_MS`].
    pub fn recent_effects(&self, channel: u64, now_ms: i64) -> impl Iterator<Item = &EffectSeen> + '_ {
        self.effects.iter().filter(move |e| e.effect.channel_id == channel && now_ms - e.at_ms < EFFECT_SHOWN_MS)
    }

    /// Fin d'affichage du plus récent son montré (pour un réveil à ce moment-là).
    pub fn effects_until(&self, now_ms: i64) -> Option<i64> {
        self.effects.iter().map(|e| e.at_ms + EFFECT_SHOWN_MS).filter(|t| *t > now_ms).max()
    }

    /// Émoji flottant de cette personne dans ce salon : sa dernière réaction de moins de
    /// [`REACTION_SHOWN_MS`], avec son âge (ms). Aucune allocation : appelée par ligne et par image.
    pub fn floating_of(&self, channel: u64, user: u64, now_ms: i64) -> Option<(&EffectEmoji, i64)> {
        self.effects.iter().rev().filter(|e| e.effect.channel_id == channel && e.effect.user_id == user).find_map(|e| {
            let age = now_ms - e.at_ms;
            e.effect.emoji.as_ref().filter(|_| (0..REACTION_SHOWN_MS).contains(&age)).map(|emoji| (emoji, age))
        })
    }

    pub fn take_notice(&mut self) -> Option<CallNotice> {
        self.notices.pop_front()
    }
}

impl Store {
    fn my_id(&self) -> Option<u64> {
        self.me.as_ref().map(|u| u.id)
    }

    fn call_cmd(&mut self, cmd: CallCmd) -> bool {
        if !self.calls.busy.insert(cmd.action()) {
            return false;
        }
        self.push_command(Cmd::Calls(cmd));
        true
    }

    /// Salon vocal où je suis connecté (serveur, ou MP pour `None`).
    pub fn my_voice_channel(&self, guild: Option<u64>) -> Option<u64> {
        self.voice.where_is(guild, self.my_id()?)
    }

    /// Suis-je dans ce salon ?
    pub fn in_voice(&self, channel: u64) -> bool {
        self.my_id().is_some_and(|me| self.voice.in_channel(me, channel))
    }

    /// Appels qui me font sonner, auxquels je n'ai pas encore répondu.
    pub fn incoming_calls(&self) -> Vec<u64> {
        let Some(me) = self.my_id() else { return Vec::new() };
        let mut v: Vec<u64> = self
            .calls
            .calls
            .values()
            .filter(|c| c.ringing.contains(&me) && !self.calls.answered.contains(&c.channel_id) && !self.in_voice(c.channel_id))
            .map(|c| c.channel_id)
            .collect();
        v.sort_unstable();
        v
    }

    /// Demande à Discord s'il y a déjà un appel dans ce MP ou ce groupe
    /// (« Request Call Connect », op 13) : il répond par CALL_CREATE s'il y en
    /// a un, par rien sinon. Sans cette question, une session ouverte pendant
    /// un appel ne l'apprenait qu'à son prochain CALL_UPDATE : ni bandeau ni
    /// « Rejoindre l'appel », et « Démarrer un appel » faisait sonner tout le
    /// monde dans un appel déjà en cours (signalé par l'utilisateur, 0.1.51).
    /// Posée à l'ouverture de la conversation, et à l'ouverture de la session
    /// pour les plus récentes ([`Store::ask_recent_calls`]). Rend vrai si la
    /// question part.
    pub fn ask_call(&mut self, channel_id: u64) -> bool {
        if self.calls.calls.contains_key(&channel_id) || !self.dms.iter().any(|d| d.id == channel_id) || self.is_official_dm(channel_id) {
            return false;
        }
        let now = self.now();
        if self.calls.asked.get(&channel_id).is_some_and(|t| now.saturating_sub(*t).abs() < ASK_AGAIN_MS) {
            return false;
        }
        self.calls.asked.insert(channel_id, now);
        self.push_command(Cmd::CallConnect { channel_id });
        true
    }

    /// Session neuve : la conversation ouverte, puis les conversations privées
    /// les plus récentes ([`ASK_AT_READY`] au plus, [`ASK_RECENT_MS`]). Le
    /// client officiel reçoit ces appels sans rien demander (capacité
    /// AUTO_CALL_CONNECT, que Ferrocord n'annonce pas).
    pub(in crate::state) fn ask_recent_calls(&mut self) {
        let now = self.now();
        let fresh = |d: &super::model::Dm| (-CLOCK_SLACK_MS..ASK_RECENT_MS).contains(&now.saturating_sub(snowflake_ms(d.last_message)));
        let mut recent: Vec<(u64, u64)> = self.dms.iter().filter(|d| fresh(d)).map(|d| (d.last_message, d.id)).collect();
        recent.sort_unstable_by(|a, b| b.cmp(a));
        let ids: Vec<u64> = self.channel.into_iter().chain(recent.into_iter().take(ASK_AT_READY).map(|(_, id)| id)).collect();
        for id in ids {
            self.ask_call(id);
        }
    }

    /// « Appeler » depuis un MP ou un groupe : rejoindre, puis faire sonner les
    /// autres quand l'appel existe. Appel déjà en cours : on le rejoint seulement.
    pub fn start_call(&mut self, channel_id: u64) {
        // Jamais d'appel vers le compte système de Discord.
        if self.is_official_dm(channel_id) {
            return;
        }
        if !self.calls.calls.contains_key(&channel_id) {
            self.calls.pending_ring.insert(channel_id);
        }
        self.calls.answered.insert(channel_id);
        self.voice_join_call(channel_id);
    }

    /// « Accepter » un appel entrant : rejoindre.
    pub fn accept_call(&mut self, channel_id: u64) {
        self.calls.answered.insert(channel_id);
        self.voice_join_call(channel_id);
    }

    /// « Refuser » : ma sonnerie s'arrête, chez moi et chez Discord.
    pub fn decline_call(&mut self, channel_id: u64) -> bool {
        let Some(me) = self.my_id() else { return false };
        self.calls.answered.insert(channel_id);
        self.call_cmd(CallCmd::StopRinging { channel_id, recipients: vec![me] })
    }

    /// Faire sonner quelqu'un (ou tout le monde) pendant l'appel.
    pub fn ring(&mut self, channel_id: u64, user: Option<u64>) -> bool {
        if !self.calls.calls.contains_key(&channel_id) {
            return false;
        }
        self.call_cmd(CallCmd::Ring { channel_id, recipients: user.map(|u| vec![u]) })
    }

    /// Arrêter la sonnerie des autres.
    pub fn stop_ringing(&mut self, channel_id: u64) -> bool {
        let me = self.my_id();
        let Some(c) = self.calls.calls.get(&channel_id) else { return false };
        let recipients: Vec<u64> = c.ringing.iter().copied().filter(|u| Some(*u) != me).collect();
        if recipients.is_empty() {
            return false;
        }
        self.call_cmd(CallCmd::StopRinging { channel_id, recipients })
    }

    /// Arrêter la sonnerie d'une seule personne (les autres continuent de sonner).
    pub fn stop_ringing_user(&mut self, channel_id: u64, user: u64) -> bool {
        if !self.calls.calls.get(&channel_id).is_some_and(|c| c.ringing.contains(&user)) {
            return false;
        }
        self.call_cmd(CallCmd::StopRinging { channel_id, recipients: vec![user] })
    }

    /// Ouvre le tableau de sons : sons par défaut et sons du serveur, une
    /// fois par session (ensuite tenus à jour par la passerelle).
    pub fn load_soundboard(&mut self, guild: Option<u64>) {
        if matches!(self.calls.default_sounds, Loadable::Absent | Loadable::Failed) && self.call_cmd(CallCmd::DefaultSounds) {
            self.calls.default_sounds = Loadable::Loading;
        }
        if let Some(g) = guild
            && self.expressions.sounds(g).is_none()
            && self.calls.guild_sounds_asked.insert(g)
        {
            self.call_cmd(CallCmd::GuildSounds { guild_id: g });
        }
    }

    /// Demande les sons des serveurs que je n'ai pas encore chargés (un geste de
    /// l'utilisateur, [`MAX_OTHER_GUILDS`] au plus). Rend le nombre de demandes parties.
    pub fn load_other_sounds(&mut self) -> usize {
        let todo: Vec<u64> = self.guilds.iter().map(|g| g.id).filter(|g| self.expressions.sounds(*g).is_none() && !self.calls.guild_sounds_asked.contains(g)).take(MAX_OTHER_GUILDS).collect();
        let mut sent = 0;
        for g in todo {
            if self.calls.guild_sounds_asked.insert(g) {
                self.call_cmd(CallCmd::GuildSounds { guild_id: g });
                sent += 1;
            }
        }
        sent
    }

    /// Des serveurs attendent encore leurs sons.
    pub fn other_sounds_pending(&self) -> bool {
        self.guilds.iter().any(|g| self.expressions.sounds(g.id).is_none() && !self.calls.guild_sounds_asked.contains(&g.id))
    }

    /// Puis-je jouer un son d'un autre serveur dans ce salon ? Il faut le droit
    /// « sons externes » dans le serveur du salon. Les permissions d'un salon vocal sont tenues par
    /// `state::voice` (et non par la table des salons écrits) ; inconnues, Discord tranche.
    pub fn can_play_external_sounds(&self, channel: u64) -> bool {
        self.can_play_sounds(channel) && self.voice.perms(channel).is_none_or(|p| p.contains(crate::state::perms::Permissions::USE_EXTERNAL_SOUNDS))
    }

    /// Envoie une réaction émoji au salon où je suis (animation de base).
    pub fn send_reaction(&mut self, channel_id: u64, emoji: &str) -> bool {
        if !self.in_voice(channel_id) || emoji.is_empty() {
            return false;
        }
        self.call_cmd(CallCmd::SendReaction { channel_id, emoji: emoji.to_string() })
    }

    /// Puis-je jouer un son dans ce salon ? Connecté, sans micro coupé, sans
    /// sourdine, pas auditeur d'une conférence (règles de Send Soundboard Sound).
    pub fn can_play_sounds(&self, channel: u64) -> bool {
        let Some(me) = self.my_id() else { return false };
        self.voice.state(me).is_some_and(|s| s.channel_id == channel && !s.muted() && !s.deafened() && !s.suppress)
    }

    /// Joue un son dans le salon où je suis ; `sound_guild` : serveur du son
    /// (`None` : son par défaut).
    pub fn play_sound(&mut self, channel_id: u64, sound_id: u64, sound_guild: Option<u64>) -> bool {
        if !self.can_play_sounds(channel_id) {
            return false;
        }
        let here = self.my_id().and_then(|me| self.voice.where_is(sound_guild, me)) == Some(channel_id);
        let source_guild_id = sound_guild.filter(|_| !here);
        self.call_cmd(CallCmd::SendSound { channel_id, sound_id, source_guild_id })
    }

    /// Sons à jouer sur ce poste (moteur audio, V7).
    pub fn take_sound_plays(&mut self) -> Vec<SoundPlay> {
        self.calls.plays.drain(..).collect()
    }

    pub(in crate::state) fn apply_calls(&mut self, e: CallEvent) -> Option<Effect> {
        let me = self.my_id();
        let now = self.now();
        let c = &mut self.calls;
        match e {
            CallEvent::Upsert { call, voice_states } => {
                let channel_id = call.channel_id;
                if let Some(states) = voice_states {
                    self.voice.replace_call(channel_id, states);
                }
                let in_call = me.is_some_and(|m| self.voice.in_channel(m, channel_id));
                // Plus de sonnerie pour moi : une nouvelle sonnerie sonnera de nouveau.
                if me.is_some_and(|m| !call.ringing.contains(&m)) && !c.pending_ring.contains(&channel_id) && !in_call {
                    c.answered.remove(&channel_id);
                }
                c.calls.insert(channel_id, call);
                // Ne sonne que si je suis bien dans cet appel : « Appeler » oublié ne revient pas.
                let here = self.voice.me == Some(super::voice::MyVoice { guild_id: None, channel_id });
                if c.pending_ring.remove(&channel_id) && here {
                    self.call_cmd(CallCmd::Ring { channel_id, recipients: None });
                }
            }
            CallEvent::Delete { channel_id, unavailable } => {
                if unavailable {
                    if let Some(call) = c.calls.get_mut(&channel_id) {
                        call.unavailable = true;
                    }
                } else {
                    c.calls.remove(&channel_id);
                    c.answered.remove(&channel_id);
                    c.pending_ring.remove(&channel_id);
                    self.voice.clear_call(channel_id);
                }
            }
            CallEvent::Effect(effect) => {
                if let Some(sound_id) = effect.sound_id {
                    if c.plays.len() >= MAX_PLAYS {
                        c.plays.pop_front();
                    }
                    c.plays.push_back(SoundPlay { channel_id: effect.channel_id, user_id: effect.user_id, sound_id, volume: effect.sound_volume.unwrap_or(1.0).clamp(0.0, 1.0) });
                }
                if c.effects.len() >= MAX_EFFECTS {
                    c.effects.pop_front();
                }
                c.effects.push_back(EffectSeen { effect, at_ms: now });
            }
            CallEvent::DefaultSounds(list) => {
                c.busy.remove(&(CallAction::DefaultSounds, 0));
                c.default_sounds = Loadable::Ready(list);
            }
            CallEvent::Done { action, key } => {
                c.busy.remove(&(action, key));
            }
            CallEvent::Failed { action, key, problem } => {
                c.busy.remove(&(action, key));
                match action {
                    CallAction::DefaultSounds => c.default_sounds = Loadable::Failed,
                    // Une autre ouverture du tableau redemandera.
                    CallAction::GuildSounds => {
                        c.guild_sounds_asked.remove(&key);
                    }
                    _ => {}
                }
                if let Some(Problem::BadToken) = problem {
                    return Some(Effect::Fatal { problem: Problem::BadToken, bad_token: true });
                }
                c.notices.push_back(CallNotice { action, problem });
            }
        }
        None
    }
}

impl From<CallEvent> for Event {
    fn from(e: CallEvent) -> Self {
        Event::Calls(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::User;
    use crate::state::model::Avatar;
    use crate::state::voice::VoiceEvent;

    const ME: u64 = 1;
    const ALICE: u64 = 2;
    const BOB: u64 = 3;
    const DM: u64 = 40;
    const G: u64 = 500;
    const ROOM: u64 = 501;

    fn store() -> Store {
        let mut s = Store::new();
        s.me = Some(User { id: ME, name: "moi".into(), avatar: Avatar::of_user(ME, None, None) });
        s
    }

    fn vs(guild: Option<u64>, channel: u64, user: u64) -> VoiceState {
        VoiceState { guild_id: guild, channel_id: channel, user_id: user, ..Default::default() }
    }

    /// VOICE_STATE_UPDATE, tenu par `state::voice`.
    fn put(s: &mut Store, st: VoiceState) {
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: st.guild_id, user_id: st.user_id, state: Some(st), session_id: None }));
    }

    /// Commandes sans celles de la connexion vocale (op 4, testées dans `state::voice`).
    fn call_cmds(s: &mut Store) -> Vec<Cmd> {
        s.take_commands().into_iter().filter(|c| !matches!(c, Cmd::Voice(_))).collect()
    }

    fn call(ringing: Vec<u64>) -> Call {
        Call { channel_id: DM, message_id: Some(5 << 22), region: None, ringing, unavailable: false }
    }

    #[test]
    fn call_states_live_in_voice_states() {
        let mut s = store();
        put(&mut s, vs(Some(G), ROOM, BOB));
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![]), voice_states: Some(vec![vs(None, DM, ALICE), vs(None, 999, ME)]) }));
        assert_eq!(s.voice.members(DM).map(|v| v.user_id).collect::<Vec<_>>(), vec![ALICE]);
        assert_eq!(s.voice.where_is(Some(G), BOB), Some(ROOM), "le serveur n'est pas touché");
        assert_eq!(s.voice.where_is(None, ALICE), Some(DM));
        s.apply(Event::Calls(CallEvent::Delete { channel_id: DM, unavailable: false }));
        assert_eq!(s.voice.count(DM), 0);
        assert_eq!(s.voice.count(ROOM), 1);
    }
    #[test]
    fn a_running_call_is_asked_for_when_the_conversation_opens() {
        use crate::state::model::Dm;
        let ask = |id| Cmd::CallConnect { channel_id: id };
        let mut s = store();
        s.dms = vec![Dm::new(DM, "alice".into(), 0), Dm::new(DM + 1, "groupe".into(), 0)];
        // Ouvrir la conversation pose la question, une fois.
        s.select_channel(DM);
        assert_eq!(call_cmds(&mut s).into_iter().filter(|c| matches!(c, Cmd::CallConnect { .. })).collect::<Vec<_>>(), vec![ask(DM)]);
        s.select_channel(DM + 1);
        s.select_channel(DM);
        assert_eq!(call_cmds(&mut s).into_iter().filter(|c| matches!(c, Cmd::CallConnect { .. })).collect::<Vec<_>>(), vec![ask(DM + 1)], "pas redemandé avant trente secondes");
        // Un salon de serveur, une conversation inconnue : rien.
        assert!(!s.ask_call(ROOM) && !s.ask_call(999));
        // Appel connu : plus rien à demander ; terminé, la question peut repartir plus tard.
        s.calls.asked.clear();
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![]), voice_states: Some(vec![vs(None, DM, ALICE)]) }));
        assert!(!s.ask_call(DM));
        assert!(s.calls.call(DM).is_some() && s.incoming_calls().is_empty(), "appel connu, sans sonnerie : il ne me fait pas sonner");
        s.apply(Event::Calls(CallEvent::Delete { channel_id: DM, unavailable: false }));
        assert!(s.ask_call(DM));
        assert_eq!(call_cmds(&mut s), vec![ask(DM)]);
    }

    #[test]
    fn a_new_session_asks_the_recent_conversations() {
        use crate::state::model::Dm;
        let mut s = store();
        let now = s.now();
        // Identifiant d'un message vieux de `ago` millisecondes.
        let id_at = |ago: i64| ((now - ago - DISCORD_EPOCH as i64) as u64) << 22;
        let mut dms: Vec<Dm> = (0..20u64).map(|i| Dm::new(100 + i, format!("mp {i}"), id_at(60_000 * (i as i64 + 1)))).collect();
        dms.push(Dm::new(300, "ancien".into(), id_at(3 * ASK_RECENT_MS)));
        dms.push(Dm::new(301, "vide".into(), 0));
        dms.push(Dm::new(302, "daté dans le futur".into(), id_at(-ASK_RECENT_MS)));
        let me = s.me.clone().unwrap_or_else(|| panic!("moi"));
        // Conversation ancienne restée ouverte : interrogée quand même, en premier.
        s.channel = Some(300);
        s.apply(Event::Ready { me: me.clone(), guilds: Vec::new(), dms: dms.clone() });
        let asked: Vec<u64> = s.take_commands().into_iter().filter_map(|c| if let Cmd::CallConnect { channel_id } = c { Some(channel_id) } else { None }).collect();
        let mut want = vec![300];
        want.extend(100..100 + ASK_AT_READY as u64);
        assert_eq!(asked, want, "la conversation ouverte, puis les plus récentes d'abord");
        // Session suivante (READY après une coupure) : tout est redemandé.
        s.apply(Event::Ready { me, guilds: Vec::new(), dms });
        assert_eq!(s.take_commands().into_iter().filter(|c| matches!(c, Cmd::CallConnect { .. })).count(), 1 + ASK_AT_READY);
    }

    #[test]
    fn incoming_call_rings_until_answered() {
        let mut s = store();
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![ME]), voice_states: Some(vec![vs(None, DM, ALICE)]) }));
        assert_eq!(s.incoming_calls(), vec![DM]);
        assert!(s.decline_call(DM));
        assert_eq!(call_cmds(&mut s), vec![Cmd::Calls(CallCmd::StopRinging { channel_id: DM, recipients: vec![ME] })]);
        assert!(s.incoming_calls().is_empty());
        // Discord retire ma sonnerie, puis on me rappelle : ça sonne de nouveau.
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![]), voice_states: None }));
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![ME]), voice_states: None }));
        assert_eq!(s.incoming_calls(), vec![DM]);
        s.accept_call(DM);
        assert!(s.take_commands().contains(&Cmd::Voice(crate::state::voice::VoiceCmd::Join { guild_id: None, channel_id: DM })), "rejoint l'appel");
        assert!(s.incoming_calls().is_empty());
        s.apply(Event::Calls(CallEvent::Delete { channel_id: DM, unavailable: false }));
        assert!(s.calls.call(DM).is_none());
        assert_eq!(s.voice.count(DM), 0);
    }

    #[test]
    fn start_call_rings_once_the_call_exists() {
        let mut s = store();
        s.start_call(DM);
        assert!(s.take_commands().contains(&Cmd::Voice(crate::state::voice::VoiceCmd::Join { guild_id: None, channel_id: DM })), "rejoint l'appel");
        assert!(s.calls.calling(DM));
        assert!(call_cmds(&mut s).is_empty(), "rien ne sonne avant l'appel");
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![]), voice_states: Some(vec![vs(None, DM, ME)]) }));
        assert_eq!(call_cmds(&mut s), vec![Cmd::Calls(CallCmd::Ring { channel_id: DM, recipients: None })]);
        assert!(!s.calls.calling(DM));
        // Pas de doublon pendant que la sonnerie part.
        assert!(!s.ring(DM, None));
        s.apply(Event::Calls(CallEvent::Done { action: CallAction::Ring, key: DM }));
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![ALICE, BOB]), voice_states: None }));
        assert!(s.stop_ringing(DM));
        assert_eq!(s.take_commands(), vec![Cmd::Calls(CallCmd::StopRinging { channel_id: DM, recipients: vec![ALICE, BOB] })]);
        s.apply(Event::Calls(CallEvent::Failed { action: CallAction::StopRinging, key: DM, problem: Some(Problem::Forbidden) }));
        assert_eq!(s.calls.take_notice().map(|n| n.action), Some(CallAction::StopRinging));
        assert!(s.ring(DM, Some(BOB)));
        assert_eq!(s.take_commands(), vec![Cmd::Calls(CallCmd::Ring { channel_id: DM, recipients: Some(vec![BOB]) })]);
    }

    /// « Appeler » est oublié en raccrochant, en échouant ou en changeant d'appel :
    /// l'appel lancé plus tard par l'autre personne ne fait pas sonner en mon nom.
    #[test]
    fn a_forgotten_start_call_never_rings_later() {
        let ring_later = |s: &mut Store| {
            s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![ALICE]), voice_states: Some(vec![vs(None, DM, ALICE)]) }));
            call_cmds(s)
        };
        // Raccrocher.
        let mut s = store();
        s.start_call(DM);
        s.voice_leave();
        assert!(!s.calls.calling(DM));
        assert!(ring_later(&mut s).is_empty(), "raccroché : aucune sonnerie");
        // Échec de la connexion.
        let mut s = store();
        s.start_call(DM);
        s.apply(Event::Voice(VoiceEvent::Failed("non".into())));
        assert!(!s.calls.calling(DM));
        assert!(ring_later(&mut s).is_empty(), "échec : aucune sonnerie");
        // Autre appel rejoint.
        let mut s = store();
        s.start_call(DM);
        s.voice_join_call(DM + 1);
        assert!(!s.calls.calling(DM));
        assert!(ring_later(&mut s).is_empty(), "autre appel : aucune sonnerie");
        // Appel repris par un autre appareil.
        let mut s = store();
        s.start_call(DM);
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: None, endpoint: Some("v.example.invalid".into()), token: crate::state::voice::Secret::new("t".into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: Some(vs(None, DM, ME)), session_id: Some("a".into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: Some(vs(None, DM, ME)), session_id: Some("b".into()) }));
        assert!(s.voice.me.is_none() && !s.calls.calling(DM));
        assert!(ring_later(&mut s).is_empty(), "repris ailleurs : aucune sonnerie");
    }

    /// Hors de l'appel, un « Appeler » encore posé ne sonne pas.
    #[test]
    fn the_ring_needs_me_to_be_in_that_call() {
        let mut s = store();
        s.start_call(DM);
        s.voice.me = None;
        s.apply(Event::Calls(CallEvent::Upsert { call: call(vec![]), voice_states: None }));
        assert!(call_cmds(&mut s).is_empty());
        assert!(!s.calls.calling(DM));
    }

    #[test]
    fn soundboard_needs_an_unmuted_connection() {
        let mut s = store();
        assert!(!s.play_sound(ROOM, 7, Some(G)));
        put(&mut s, VoiceState { self_mute: true, ..vs(Some(G), ROOM, ME) });
        assert!(!s.play_sound(ROOM, 7, Some(G)), "micro coupé");
        put(&mut s, vs(Some(G), ROOM, ME));
        assert!(s.play_sound(ROOM, 7, Some(G)));
        assert_eq!(call_cmds(&mut s), vec![Cmd::Calls(CallCmd::SendSound { channel_id: ROOM, sound_id: 7, source_guild_id: None })]);
        s.apply(Event::Calls(CallEvent::Done { action: CallAction::SendSound, key: ROOM }));
        // Son d'un autre serveur, puis son par défaut.
        assert!(s.play_sound(ROOM, 8, Some(G + 9)));
        s.apply(Event::Calls(CallEvent::Done { action: CallAction::SendSound, key: ROOM }));
        assert!(s.play_sound(ROOM, 1, None));
        assert_eq!(
            s.take_commands(),
            vec![
                Cmd::Calls(CallCmd::SendSound { channel_id: ROOM, sound_id: 8, source_guild_id: Some(G + 9) }),
                Cmd::Calls(CallCmd::SendSound { channel_id: ROOM, sound_id: 1, source_guild_id: None })
            ]
        );
    }

    #[test]
    fn soundboard_lists_are_asked_once() {
        let mut s = store();
        s.load_soundboard(Some(G));
        s.load_soundboard(Some(G));
        assert_eq!(s.take_commands(), vec![Cmd::Calls(CallCmd::DefaultSounds), Cmd::Calls(CallCmd::GuildSounds { guild_id: G })]);
        assert_eq!(s.calls.default_sounds(), &Loadable::Loading);
        s.apply(Event::Calls(CallEvent::Failed { action: CallAction::DefaultSounds, key: 0, problem: None }));
        s.apply(Event::Calls(CallEvent::Failed { action: CallAction::GuildSounds, key: G, problem: None }));
        s.load_soundboard(Some(G));
        assert_eq!(s.take_commands().len(), 2, "redemandé après un échec");
    }

    #[test]
    fn effects_are_bounded_and_queued_for_playback() {
        let mut s = store();
        for i in 0..(MAX_EFFECTS as u64 + 4) {
            s.apply(Event::Calls(CallEvent::Effect(EffectSend { guild_id: Some(G), channel_id: ROOM, user_id: ALICE, sound_id: Some(i), sound_volume: Some(3.0), emoji: None })));
        }
        let now = s.now();
        assert_eq!(s.calls.recent_effects(ROOM, now).count(), MAX_EFFECTS);
        assert_eq!(s.calls.recent_effects(ROOM, now + EFFECT_SHOWN_MS + 1).count(), 0);
        let plays = s.take_sound_plays();
        assert_eq!(plays.len(), MAX_PLAYS);
        assert_eq!(plays[0].volume, 1.0);
        assert!(s.take_sound_plays().is_empty());
    }

    /// Un son reçu garde son auteur : l'interface coupe les sons d'une personne.
    #[test]
    fn a_played_sound_remembers_who_sent_it() {
        let mut s = store();
        s.apply(Event::Calls(CallEvent::Effect(EffectSend { guild_id: Some(G), channel_id: ROOM, user_id: ALICE, sound_id: Some(4), sound_volume: Some(0.5), emoji: None })));
        let plays = s.take_sound_plays();
        assert_eq!(plays, vec![SoundPlay { channel_id: ROOM, user_id: ALICE, sound_id: 4, volume: 0.5 }]);
    }

    /// Les sons des autres serveurs : une demande par serveur non chargé, une seule fois ;
    /// la liste en attente disparaît quand tout est demandé ; le droit « sons externes » se lit sur le salon.
    #[test]
    fn other_servers_sounds_are_asked_once_per_server() {
        use crate::state::model::Guild;
        let mut s = store();
        s.guilds = vec![Guild::new(G, "a".into(), vec![]), Guild::new(G + 1, "b".into(), vec![]), Guild::new(G + 2, "c".into(), vec![])];
        assert!(s.other_sounds_pending());
        s.load_soundboard(Some(G));
        let _ = s.take_commands();
        assert_eq!(s.load_other_sounds(), 2, "pas le serveur déjà demandé");
        let asked: Vec<u64> = s.take_commands().into_iter().filter_map(|c| match c {
            Cmd::Calls(CallCmd::GuildSounds { guild_id }) => Some(guild_id),
            _ => None,
        }).collect();
        assert_eq!(asked, vec![G + 1, G + 2]);
        assert!(!s.other_sounds_pending());
        assert_eq!(s.load_other_sounds(), 0);
        // Un échec rend la demande possible.
        s.apply(Event::Calls(CallEvent::Failed { action: CallAction::GuildSounds, key: G + 1, problem: None }));
        assert!(s.other_sounds_pending());
        // Sans micro ouvert, aucun son, d'ici ou d'ailleurs.
        assert!(!s.can_play_external_sounds(ROOM));
        put(&mut s, vs(Some(G), ROOM, ME));
        assert!(s.can_play_external_sounds(ROOM), "droits inconnus : Discord tranche");
    }

    /// Les droits d'un salon vocal viennent de `state::voice` : sans « sons externes », les sons d'un
    /// autre serveur sont refusés ; avec, ils passent.
    #[test]
    fn external_sounds_follow_the_voice_rooms_permissions() {
        use crate::state::model::{Guild, Member, Role};
        use crate::state::perms::Permissions;
        use crate::state::voice::VoiceChannel;
        for (extra, allowed) in [(0, false), (Permissions::USE_EXTERNAL_SOUNDS.0, true)] {
            let mut s = Store::new();
            let mut g = Guild::new(G, "g".into(), vec![]);
            g.roles = vec![Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: Permissions(Permissions::VIEW_CHANNEL.0 | Permissions::CONNECT.0 | Permissions::SPEAK.0 | extra), mentionable: false }];
            g.owner_id = Some(99);
            g.me = Some(Member { roles: vec![], nick: None, timeout_until: None });
            s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::of_user(ME, None, None) }, guilds: vec![g], dms: vec![] });
            let room = VoiceChannel { id: ROOM, guild_id: G, name: "v".into(), stage: false, position: 0, parent: None, overwrites: Some(vec![]), user_limit: 0, bitrate: 0 };
            s.apply(Event::Voice(VoiceEvent::Guild { guild_id: G, channels: vec![room], states: vec![] }));
            put(&mut s, vs(Some(G), ROOM, ME));
            assert!(s.can_play_sounds(ROOM));
            assert_eq!(s.can_play_external_sounds(ROOM), allowed);
        }
    }

    /// Réaction : envoyée seulement depuis le salon où l'on est, une à la fois ;
    /// reçue, elle flotte 3 s sur la personne, pas plus, et pas un son.
    #[test]
    fn a_reaction_is_sent_from_my_room_and_floats_for_three_seconds() {
        let mut s = store();
        assert!(!s.send_reaction(ROOM, "👍"), "pas dans le salon");
        put(&mut s, vs(Some(G), ROOM, ME));
        assert!(s.send_reaction(ROOM, "👍"));
        assert!(!s.send_reaction(ROOM, "❤️"), "une à la fois");
        assert_eq!(s.take_commands(), vec![Cmd::Calls(CallCmd::SendReaction { channel_id: ROOM, emoji: "👍".into() })]);
        s.apply(Event::Calls(CallEvent::Done { action: CallAction::SendReaction, key: ROOM }));
        assert!(s.send_reaction(ROOM, "❤️"));
        let at = s.now();
        s.apply(Event::Calls(CallEvent::Effect(EffectSend { guild_id: Some(G), channel_id: ROOM, user_id: ALICE, sound_id: None, sound_volume: None, emoji: Some(EffectEmoji::Unicode("🎉".into())) })));
        s.apply(Event::Calls(CallEvent::Effect(EffectSend { guild_id: Some(G), channel_id: ROOM, user_id: BOB, sound_id: Some(2), sound_volume: None, emoji: None })));
        let seen = s.calls.floating_of(ROOM, ALICE, at + 100).map(|(e, age)| (e.clone(), age < 1_000));
        assert_eq!(seen, Some((EffectEmoji::Unicode("🎉".into()), true)));
        assert!(s.calls.floating_of(ROOM, ALICE, at + REACTION_SHOWN_MS + 50).is_none(), "plus rien après 3 s");
        assert!(s.calls.floating_of(ROOM, BOB, at + 100).is_none(), "un son ne flotte pas");
        assert!(s.calls.floating_of(ROOM + 1, ALICE, at + 100).is_none(), "un autre salon");
        assert!(s.take_sound_plays().len() == 1 && s.calls.floating_of(ROOM, ALICE, at + 100).is_some());
    }

    #[test]
    fn call_start_comes_from_its_message() {
        assert_eq!(call(vec![]).started_ms(), Some(DISCORD_EPOCH as i64 + 5));
    }
}
