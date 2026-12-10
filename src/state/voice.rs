//! Vocal des serveurs (phase 4, lot V4) : salons vocaux et de conférence,
//! qui y est connecté et dans quel état, ma propre connexion, réglages par
//! personne. Aucun son ni connexion vocale ici : le lot de câblage (V7)
//! remplit `speaking`, le ping et les échecs par [`VoiceEvent`], et lit
//! [`VoiceConnState::Connecting`] pour ouvrir la passerelle vocale.
//!
//! Formes documentées par Discord (vérifiées le 13 novembre 2026,
//! discord.com/developers/docs : Resources › Voice, Topics › Gateway
//! Events, Resources › Guild) : Voice State (`channel_id`, `user_id`,
//! `member`, `session_id`, `deaf`, `mute`, `self_deaf`, `self_mute`,
//! `self_stream`, `self_video`, `suppress`, `request_to_speak_timestamp`),
//! VOICE_STATE_UPDATE, VOICE_SERVER_UPDATE (`token`, `guild_id`,
//! `endpoint` nul quand le serveur vocal tombe), Update Voice State (op 4 :
//! `guild_id`, `channel_id` nul pour quitter, `self_mute`, `self_deaf`),
//! Modify Guild Member (`mute`, `deaf`, `channel_id` nul pour déconnecter ;
//! en-tête `X-Audit-Log-Reason`), salons de type 2 (vocal) et 13
//! (conférence) avec `user_limit`.

use super::model::{Avatar, Guild, Overwrite};
use super::notice::Problem;
use super::perms::{apply_overwrites, base_permissions, Permissions};
use super::{Cmd, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Jeton du serveur vocal : même enveloppe que les adresses de webhooks
/// (`Debug` masqué), partagée avec `net::voice`.
pub use super::admin::webhooks::Secret;

/// Salon vocal (2) ou de conférence (13). Le magasin principal ne garde que
/// les salons écrits : les salons vocaux vivent ici.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceChannel {
    pub id: u64,
    pub guild_id: u64,
    pub name: String,
    pub stage: bool,
    pub position: i32,
    pub parent: Option<u64>,
    /// `None` si illisibles : permissions inconnues (le salon reste visible).
    pub overwrites: Option<Vec<Overwrite>>,
    /// 0 : pas de limite.
    pub user_limit: u32,
    /// Débit du salon en bits par seconde (0 : inconnu).
    pub bitrate: u32,
}

/// État vocal d'une personne (Voice State).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceState {
    pub user_id: u64,
    pub guild_id: Option<u64>,
    pub channel_id: u64,
    pub self_mute: bool,
    pub self_deaf: bool,
    /// Rendu muet ou sourd par un modérateur.
    pub mute: bool,
    pub deaf: bool,
    /// Auditeur d'une conférence (ou sans droit de parole).
    pub suppress: bool,
    pub self_video: bool,
    /// Partage d'écran (« en direct »).
    pub self_stream: bool,
    /// Demande de parole dans une conférence (ms Unix).
    pub request_to_speak: Option<i64>,
    /// Nom et avatar si le paquet les donne (`member.user`).
    pub name: Option<String>,
    pub avatar: Option<Avatar>,
}

impl VoiceState {
    /// Muet pour les autres, quelle qu'en soit la cause.
    pub fn muted(&self) -> bool {
        self.self_mute || self.mute || self.self_deaf || self.deaf
    }

    pub fn deafened(&self) -> bool {
        self.self_deaf || self.deaf
    }
}

/// Où en est ma connexion vocale.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum VoiceConnState {
    #[default]
    Idle,
    /// Op 4 envoyée ; on attend la session et le serveur vocal de Discord.
    Joining,
    /// Tout est connu pour ouvrir la passerelle vocale (lot V7).
    Connecting { endpoint: String, token: Secret, session_id: String },
    Connected { ping_ms: Option<u32> },
    /// Message à afficher (venu de la connexion vocale).
    Failed(String),
}

/// Où en est une connexion vocale qui n'a pas encore abouti (affichage seul :
/// jamais un état de l'appel, `VoiceConnState` ne change pas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnStep {
    /// Op 4 envoyée : on attend la session de Discord.
    Gateway,
    /// Serveur vocal retiré : on attend qu'il en donne un autre.
    Server,
    /// Passerelle vocale ouverte, identification partie.
    Signaling,
    /// Découverte UDP : n° de l'envoi de la demande (1 au premier).
    Network(u8),
    /// Clé de transport reçue.
    Media,
    /// Connecté, périphériques audio en cours d'ouverture.
    Devices,
}

/// Nombre de mesures de latence gardées (anneau de taille fixe : aucune allocation).
pub const PING_SAMPLES: usize = 60;

/// Dernières mesures de latence de la connexion vocale (ms), plus anciennes d'abord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PingHistory {
    ms: [u16; PING_SAMPLES],
    len: usize,
}

impl Default for PingHistory {
    fn default() -> Self {
        PingHistory { ms: [0; PING_SAMPLES], len: 0 }
    }
}

impl PingHistory {
    /// Ajoute une mesure ; la plus ancienne sort quand la place manque.
    pub fn push(&mut self, ms: u32) {
        if self.len == PING_SAMPLES {
            self.ms.copy_within(1.., 0);
        } else {
            self.len += 1;
        }
        self.ms[self.len - 1] = u16::try_from(ms).unwrap_or(u16::MAX);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn samples(&self) -> &[u16] {
        &self.ms[..self.len]
    }

    pub fn last(&self) -> Option<u16> {
        self.samples().last().copied()
    }

    /// Moyenne arrondie à l'entier le plus proche.
    pub fn average(&self) -> Option<u32> {
        let n = u32::try_from(self.len).ok().filter(|n| *n > 0)?;
        let sum: u32 = self.samples().iter().map(|m| u32::from(*m)).sum();
        Some((sum + n / 2) / n)
    }
}

/// Hôte d'un point d'accès vocal : sans protocole, chemin ni port.
pub fn host_of(endpoint: &str) -> String {
    let rest = endpoint.split_once("://").map_or(endpoint, |(_, r)| r);
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h).to_string()
}

/// Salon où je suis (ou que je rejoins).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MyVoice {
    pub guild_id: Option<u64>,
    pub channel_id: u64,
}

/// Avis du vocal à montrer une fois.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceNotice {
    /// Un autre appareil du compte a repris l'appel : celui-ci est coupé, sans rien renvoyer.
    TakenOver,
}

/// Geste de modération sur une personne connectée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceMod {
    /// Muet côté serveur (`mute`), ou le retirer.
    Mute(bool),
    /// Sourdine côté serveur (`deaf`), ou la retirer.
    Deafen(bool),
    /// Déplacer vers ce salon (`channel_id`).
    Move(u64),
    /// Déconnecter (`channel_id` nul).
    Disconnect,
}

impl VoiceMod {
    /// Permission demandée par Discord pour ce geste.
    pub fn permission(self) -> Permissions {
        match self {
            VoiceMod::Mute(_) => Permissions::MUTE_MEMBERS,
            VoiceMod::Deafen(_) => Permissions::DEAFEN_MEMBERS,
            VoiceMod::Move(_) | VoiceMod::Disconnect => Permissions::MOVE_MEMBERS,
        }
    }
}

/// Interface -> réseau (et moteur audio, lot V7).
#[derive(Clone, Debug, PartialEq)]
pub enum VoiceCmd {
    /// `guild_id` : `None` pour un appel privé (lot V6).
    Join { guild_id: Option<u64>, channel_id: u64 },
    Leave,
    SetMute(bool),
    SetDeaf(bool),
    /// Volume d'une personne, de 0 à 2 (1 : normal).
    SetUserVolume(u64, f32),
    /// Muet pour moi seulement.
    SetUserMuted(u64, bool),
    /// Touche d'appui-pour-parler enfoncée ou relâchée.
    SetPtt(bool),
    /// Touche d'appui-pour-couper enfoncée ou relâchée (rien à envoyer à Discord).
    SetPtm(bool),
    /// Modération : `PATCH /guilds/{g}/members/{u}`.
    Moderate { guild_id: u64, user_id: u64, action: VoiceMod, reason: Option<String> },
}

// Les volumes sont bornés et finis (`clamp_volume` pour les réglages généraux,
// `volume_gain` pour `SetUserVolume`, dans [0 ; 2]) : l'égalité est réflexive.
impl Eq for VoiceCmd {}

/// Volume borné à [0, 2] ; une valeur non finie vaut 1.
pub fn clamp_volume(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 2.0) } else { 1.0 }
}

// Adapté de Serein (crates/discord-voice/src/limiter.rs, `gain`), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
/// Facteur d'amplitude d'un volume de 0 à 200 % : de 0 à 100 %, de -50 dB à
/// 0 dB ; de 100 à 200 %, jusqu'à +6 dB. 0 coupe ; 100 vaut exactement 1
/// (le moteur oublie alors la préférence, sans dépendre d'un arrondi).
pub fn volume_gain(percent: u16) -> f32 {
    if percent == 0 {
        return 0.0;
    }
    if percent == 100 {
        return 1.0;
    }
    let p = f32::from(percent.min(200));
    let db = if p > 100.0 { (p - 100.0) / 100.0 * 6.0 } else { p / 100.0 * 50.0 - 50.0 };
    10f32.powf(db / 20.0)
}

/// Réseau (et connexion vocale, lot V7) -> magasin.
#[derive(Debug)]
pub enum VoiceEvent {
    /// Nouvelle session (READY) : rien de l'ancienne ne vaut.
    Reset,
    /// Fin des parts du READY (salons et états de chaque serveur appliqués) :
    /// un appel interrompu par la nouvelle session est rejoint, ou signalé.
    Settled,
    /// Salons vocaux et états d'un serveur (READY, GUILD_CREATE) : remplacent l'existant.
    Guild { guild_id: u64, channels: Vec<VoiceChannel>, states: Vec<VoiceState> },
    ChannelUpsert(VoiceChannel),
    ChannelDelete { guild_id: u64, id: u64 },
    GuildGone(u64),
    /// États ajoutés sans rien remplacer (READY_SUPPLEMENTAL, lu par `net::calls`).
    States(Vec<VoiceState>),
    /// VOICE_STATE_UPDATE : `state` vaut `None` quand la personne quitte le vocal.
    StateUpdate { guild_id: Option<u64>, user_id: u64, state: Option<VoiceState>, session_id: Option<String> },
    /// VOICE_SERVER_UPDATE ; `endpoint` : `None` quand le serveur vocal est tombé.
    Server { guild_id: Option<u64>, endpoint: Option<String>, token: Secret },
    // Remplis par la connexion vocale (lot V7).
    Connected,
    /// Étape de la connexion en cours (`None` : plus rien à signaler) ; affichage seul.
    Step(Option<ConnStep>),
    Ping(u32),
    /// Part de mes paquets de son perdue, selon le dernier rapport du serveur (dixièmes de %).
    AudioLoss(u16),
    Speaking { user_id: u64, speaking: bool },
    Failed(String),
    Closed,
    /// La connexion vocale a été coupée et se reprend (reprise ou nouvelle session) :
    /// l'appel reste ouvert, seul l'affichage change.
    Reconnecting,
    /// La reprise a abouti.
    Resumed,
    /// Session vocale expirée (4006, 4009) : l'op 4 repart pour en obtenir une neuve.
    Expired,
    /// Périphérique audio en panne pendant l'appel (`None` : réparé).
    AudioProblem(Option<String>),
    /// Le micro ouvert n'envoie aucun son (`true`, une fois par appel), ou le son est revenu.
    MicSilent(bool),
    /// Codes de vérification DAVE demandés.
    Codes(VoiceCodes),
    /// État du chiffrement de bout en bout de l'appel, à chaque changement
    /// (une arrivée ou un départ en est un : les codes changent).
    EndToEnd(E2ee),
    /// Réponse d'une modération.
    Moderated { guild_id: u64, user_id: u64, action: VoiceMod },
    ModFailed { guild_id: u64, user_id: u64, action: VoiceMod, problem: Problem },
}

/// Codes de vérification du chiffrement de bout en bout (DAVE), à comparer
/// de vive voix avec ceux que montrent les autres clients.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceCodes {
    /// Code de l'appel (le même chez tous) ; `None` : pas de chiffrement de bout en bout.
    pub call: Option<String>,
    /// Code de paire avec chaque participant.
    pub users: Vec<(u64, Option<String>)>,
}

/// Chiffrement de bout en bout (DAVE) de l'appel où je suis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum E2ee {
    /// Chiffrement de transport seul : Discord peut lire l'appel.
    #[default]
    Off,
    /// Négocié, pas encore en vigueur (seul dans l'appel, arrivée en cours).
    Pending,
    /// En vigueur : les codes de vérification valent.
    On,
}

/// Corps de l'op 4 (Update Voice State).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Op4 {
    pub guild_id: Option<u64>,
    pub channel_id: Option<u64>,
    pub self_mute: bool,
    pub self_deaf: bool,
}

/// État vocal tenu par la passerelle : chaque commande qui le change donne
/// l'op 4 à envoyer (état complet : la dernière envoyée fait foi).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Op4State {
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    self_mute: bool,
    self_deaf: bool,
}

impl Op4State {
    pub fn on_cmd(&mut self, c: &VoiceCmd) -> Option<Op4> {
        match *c {
            VoiceCmd::Join { guild_id, channel_id } => {
                self.guild_id = guild_id;
                self.channel_id = Some(channel_id);
            }
            VoiceCmd::Leave => {
                self.channel_id?;
                self.channel_id = None;
                // Le serveur quitté reste nommé : c'est sa connexion qui se ferme.
                return Some(self.payload());
            }
            VoiceCmd::SetMute(b) => {
                self.self_mute = b;
                self.channel_id?;
            }
            VoiceCmd::SetDeaf(b) => {
                self.self_deaf = b;
                self.channel_id?;
            }
            _ => return None,
        }
        Some(self.payload())
    }

    /// Nouvelle session : Discord a oublié mon salon vocal.
    pub fn forget_channel(&mut self) {
        self.channel_id = None;
    }

    /// Op 4 de l'état actuel, si je suis dans un salon (caméra, directs : phase 5).
    pub fn current(&self) -> Option<Op4> {
        self.channel_id?;
        Some(self.payload())
    }

    fn payload(&self) -> Op4 {
        // Sourdine = muet aussi, comme Discord.
        Op4 { guild_id: self.guild_id, channel_id: self.channel_id, self_mute: self.self_mute || self.self_deaf, self_deaf: self.self_deaf }
    }
}

/// Réglages d'une personne, retenus dans `local.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserVoice {
    /// Pour cent, de 0 à 200.
    pub volume: u16,
    pub muted: bool,
}

impl Default for UserVoice {
    fn default() -> Self {
        UserVoice { volume: 100, muted: false }
    }
}

/// Personnes retenues au plus dans `local.toml` : au-delà, les plus petits
/// identifiants (les comptes les plus anciens) sont oubliés.
pub const MAX_USER_PREFS: usize = 2000;

/// Sons favoris gardés au plus.
pub const MAX_FAVORITE_SOUNDS: usize = 50;
/// Personnes dont les sons sont coupés, au plus.
pub const MAX_SOUNDS_MUTED: usize = 500;

/// Réglages vocaux de cet ordinateur (section `[vocal]` de `local.toml`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoicePrefs {
    pub mute: bool,
    pub deaf: bool,
    pub users: BTreeMap<u64, UserVoice>,
    /// Volume des sons du tableau reçus, en pour cent (0 à 100).
    pub sound_volume: u8,
    /// Sons favoris du tableau (gardés ici : aucun champ de Discord n'est relevé pour eux).
    pub favorite_sounds: Vec<u64>,
    /// Personnes dont on n'entend plus les sons du tableau.
    pub sounds_muted: BTreeSet<u64>,
}

impl Default for VoicePrefs {
    fn default() -> Self {
        VoicePrefs { mute: false, deaf: false, users: BTreeMap::new(), sound_volume: 100, favorite_sounds: Vec::new(), sounds_muted: BTreeSet::new() }
    }
}

impl VoicePrefs {
    pub fn user(&self, id: u64) -> UserVoice {
        self.users.get(&id).copied().unwrap_or_default()
    }

    /// Change les réglages d'une personne ; ceux par défaut ne sont pas gardés.
    pub fn set_user(&mut self, id: u64, u: UserVoice) {
        let u = UserVoice { volume: u.volume.min(200), ..u };
        if u == UserVoice::default() {
            self.users.remove(&id);
            return;
        }
        self.users.insert(id, u);
        while self.users.len() > MAX_USER_PREFS {
            self.users.pop_first();
        }
    }

    pub fn is_favorite_sound(&self, id: u64) -> bool {
        self.favorite_sounds.contains(&id)
    }

    /// Ajoute ou retire un son des favoris (les plus anciens partent au-delà de [`MAX_FAVORITE_SOUNDS`]).
    pub fn set_favorite_sound(&mut self, id: u64, on: bool) {
        self.favorite_sounds.retain(|s| *s != id);
        if on {
            self.favorite_sounds.push(id);
            if self.favorite_sounds.len() > MAX_FAVORITE_SOUNDS {
                self.favorite_sounds.remove(0);
            }
        }
    }

    /// Coupe (ou rend) les sons du tableau d'une personne.
    pub fn set_sounds_muted(&mut self, id: u64, on: bool) {
        if !on {
            self.sounds_muted.remove(&id);
        } else if self.sounds_muted.len() < MAX_SOUNDS_MUTED || self.sounds_muted.contains(&id) {
            self.sounds_muted.insert(id);
        }
    }

    /// Un son reçu de `user` s'entend-il ? Non quand ses sons sont coupés, ou
    /// quand sa voix est muette pour moi : couper une personne la coupe tout entière.
    pub fn hears_sounds_of(&self, user: u64) -> bool {
        !self.sounds_muted.contains(&user) && !self.user(user).muted
    }

    /// Volume d'un son reçu : celui de l'émetteur (0 à 1) fois le volume du tableau.
    pub fn sound_gain(&self, sent: f32) -> f32 {
        (sent.clamp(0.0, 1.0) * f32::from(self.sound_volume.min(100)) / 100.0).clamp(0.0, 1.0)
    }
}

/// Pourquoi rejoindre ce salon est impossible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinBlock {
    NoConnect,
    Full,
    Unknown,
}

/// Issue d'une modération, à annoncer une fois.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModOutcome {
    Done(VoiceMod),
    Failed(VoiceMod, Problem),
}

#[derive(Default)]
pub struct VoiceStates {
    /// Salons vocaux par serveur, triés par position.
    channels: HashMap<u64, Vec<VoiceChannel>>,
    /// Serveur de chaque salon vocal.
    chan_guild: HashMap<u64, u64>,
    /// États par personne (une personne n'est que dans un salon à la fois).
    states: HashMap<u64, VoiceState>,
    /// Personnes de chaque salon, dans l'ordre d'arrivée.
    by_channel: HashMap<u64, Vec<u64>>,
    /// Mes permissions dans chaque salon vocal (absent : inconnues),
    /// recalculées seulement quand rôles, membre ou salons changent.
    perms: HashMap<u64, Permissions>,
    /// Qui parle en ce moment (lot V7).
    pub speaking: HashSet<u64>,
    pub conn: VoiceConnState,
    pub me: Option<MyVoice>,
    /// Muet et sourdine choisis (gardés hors connexion, envoyés en rejoignant).
    pub self_mute: bool,
    pub self_deaf: bool,
    /// Muet choisi, hors celui qu'impose la sourdine (`self_mute` = choix ou sourdine).
    mute_choice: bool,
    /// Ma session et mon serveur vocal, reçus dans un ordre quelconque.
    session_id: Option<String>,
    server: Option<(String, Secret)>,
    /// Session de la connexion établie (celle de `Connecting`) : un état à moi
    /// qui en porte une autre vient d'un autre appareil, qui a pris l'appel.
    connected_session: Option<String>,
    /// Mon compte est en appel sur un autre appareil (téléphone, autre PC) :
    /// ce n'est pas mon appel, il n'ouvre ni panneau ni connexion ici.
    pub elsewhere: Option<MyVoice>,
    /// Avis à montrer une fois (lu par l'interface).
    notice: Option<VoiceNotice>,
    /// La session de l'état vocal a déjà été comparée à celle de la passerelle (journal, une fois par session).
    session_checked: bool,
    /// Dernière modération terminée (lue une fois par l'interface).
    outcome: Option<ModOutcome>,
    /// Derniers codes de vérification reçus (lot V7) ; vidés dès que l'état
    /// du chiffrement change : ils ne valent que pour lui.
    pub codes: Option<VoiceCodes>,
    /// Chiffrement de bout en bout de l'appel, à lire une fois connecté.
    pub e2ee: E2ee,
    /// Micro ou sortie en panne pendant l'appel (message affiché).
    pub audio_problem: Option<String>,
    /// Le micro ouvert n'envoie aucun son depuis 5 s : bandeau du panneau vocal.
    pub mic_silent: bool,
    /// Instants des dernières op 4 renvoyées d'elles-mêmes après une session
    /// vocale expirée (lot « fiable » : jamais en boucle).
    auto_rejoins: Vec<std::time::Instant>,
    /// La connexion vocale est coupée et se reprend : l'appel reste ouvert
    /// (`conn` ne change pas : un retour à `Connecting` rouvrirait la tâche), le
    /// panneau dit « connexion » sans la dernière latence.
    pub link_down: bool,
    /// Serveur vocal réattribué (point d'accès nul) : Discord met plus de
    /// 15 s à en donner un autre sans que ce soit une panne.
    pub awaiting_server: bool,
    /// Étape de la connexion venue de la connexion vocale (affichage seul) ;
    /// effacée par `leave_locally`, `Connected` et une connexion neuve.
    pub step: Option<ConnStep>,
    /// Dernières mesures de latence ; vidées à chaque connexion neuve.
    pub pings: PingHistory,
    /// Part de mes paquets de son perdue au dernier rapport de réception (dixièmes de %) ;
    /// `None` tant qu'aucun rapport n'est arrivé. Vidée avec les mesures de latence.
    pub audio_loss: Option<u16>,
    /// Hôte du serveur vocal de la connexion (sans protocole ni port), pour la bulle de détails.
    /// (`Arc<str>` : l'interface le copie à chaque image sans allouer.)
    pub host: Option<std::sync::Arc<str>>,
    /// Salon où j'étais quand une nouvelle session (READY) a tout effacé ;
    /// rejoint ou signalé une fois les parts du READY appliquées.
    rejoin: Option<MyVoice>,
    /// Compteur des changements de présence vocale (qui est où, qui partage) :
    /// les listes qui en dépendent ne se refont qu'à son changement.
    rev: u64,
}

/// Op 4 renvoyées sans geste après une session vocale expirée (codes 4006,
/// 4009) : au plus [`AUTO_REJOIN_MAX`] par [`AUTO_REJOIN_WINDOW`] ; au-delà,
/// l'appel s'arrête sur un message et c'est à l'utilisateur de rejoindre.
pub const AUTO_REJOIN_MAX: usize = 3;
pub const AUTO_REJOIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(300);

impl VoiceStates {
    /// Session vocale de la passerelle principale (aussi celle des directs).
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn clear(&mut self) {
        let (mute, deaf) = (self.self_mute, self.self_deaf);
        *self = VoiceStates { self_mute: mute, self_deaf: deaf, mute_choice: self.mute_choice, rev: self.rev.wrapping_add(1), ..Default::default() };
    }

    /// Révision des présences vocales : change à chaque arrivée, départ,
    /// déplacement ou changement d'état (muet, caméra, partage).
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Salons vocaux d'un serveur, par position.
    pub fn channels(&self, guild_id: u64) -> &[VoiceChannel] {
        self.channels.get(&guild_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Serveur d'un salon vocal (`None` si ce n'en est pas un).
    pub fn guild_of(&self, id: u64) -> Option<u64> {
        self.chan_guild.get(&id).copied()
    }

    pub fn channel(&self, id: u64) -> Option<&VoiceChannel> {
        let g = self.chan_guild.get(&id)?;
        self.channels.get(g)?.iter().find(|c| c.id == id)
    }

    /// Personnes connectées à ce salon, dans l'ordre d'arrivée.
    pub fn members(&self, channel_id: u64) -> impl Iterator<Item = &VoiceState> {
        self.by_channel.get(&channel_id).into_iter().flatten().filter_map(|u| self.states.get(u))
    }

    pub fn count(&self, channel_id: u64) -> usize {
        self.by_channel.get(&channel_id).map_or(0, Vec::len)
    }

    pub fn state(&self, user_id: u64) -> Option<&VoiceState> {
        self.states.get(&user_id)
    }

    /// Mes permissions dans ce salon vocal (`None` : inconnues).
    pub fn perms(&self, channel_id: u64) -> Option<Permissions> {
        self.perms.get(&channel_id).copied()
    }

    /// Salon masqué (pas de VIEW_CHANNEL connu).
    pub fn hidden(&self, channel_id: u64) -> bool {
        self.perms(channel_id).is_some_and(|p| !p.contains(Permissions::VIEW_CHANNEL))
    }

    /// Permission connue et accordée.
    pub fn can(&self, channel_id: u64, p: Permissions) -> bool {
        self.perms(channel_id).is_some_and(|x| x.contains(p))
    }

    pub fn is_full(&self, channel_id: u64) -> bool {
        self.channel(channel_id).is_some_and(|c| !c.stage && c.user_limit > 0 && self.count(channel_id) >= c.user_limit as usize)
    }

    /// Je peux parler dans mon salon (permission SPEAK, sans muet ni
    /// suppression imposés par le serveur). Lu par le moteur audio (lot V7).
    pub fn can_speak(&self, me: u64) -> bool {
        let Some(my) = self.me else { return false };
        let allowed = my.guild_id.is_none() || self.perms(my.channel_id).is_none_or(|p| p.contains(Permissions::SPEAK));
        allowed && self.states.get(&me).is_none_or(|s| !s.mute && !s.suppress)
    }

    /// La détection de la voix est permise dans mon salon : appel privé, permissions
    /// inconnues (Discord tranche) ou permission « Utiliser la détection de la voix ».
    /// Sinon le salon exige l'appui-pour-parler.
    pub fn vad_allowed(&self) -> bool {
        let Some(my) = self.me else { return true };
        my.guild_id.is_none() || self.perms(my.channel_id).is_none_or(|p| p.contains(Permissions::USE_VAD))
    }

    /// La permission « Voix prioritaire » est connue et présente dans mon salon de serveur
    /// (jamais en appel privé) : seule la voix prioritaire peut alors annoncer le drapeau 4.
    pub fn priority_allowed(&self) -> bool {
        let Some(my) = self.me else { return false };
        my.guild_id.is_some() && self.perms(my.channel_id).is_some_and(|p| p.contains(Permissions::PRIORITY_SPEAKER))
    }

    /// Écoute seule : permission SPEAK connue et absente, ou auditeur de
    /// conférence (`suppress`). Le muet du serveur n'en fait pas partie : il
    /// change souvent et doit rester instantané (le micro reste ouvert).
    pub fn listen_only(&self, me: u64) -> bool {
        let Some(my) = self.me else { return false };
        let no_speak = my.guild_id.is_some() && self.perms(my.channel_id).is_some_and(|p| !p.contains(Permissions::SPEAK));
        no_speak || self.states.get(&me).is_some_and(|s| s.suppress)
    }

    /// Débit voulu pour l'encodeur : celui du salon de serveur (8 à 510 kb/s),
    /// 64 kb/s en appel privé ou s'il est inconnu.
    pub fn target_bitrate(&self) -> u32 {
        const DEFAULT: u32 = 64_000;
        let Some(my) = self.me else { return DEFAULT };
        if my.guild_id.is_none() {
            return DEFAULT;
        }
        match self.channel(my.channel_id) {
            Some(c) if c.bitrate > 0 => c.bitrate.clamp(8_000, 510_000),
            _ => DEFAULT,
        }
    }

    /// Muet choisi par l'utilisateur, hors celui qu'impose la sourdine.
    pub fn mute_choice(&self) -> bool {
        self.mute_choice
    }

    /// Avis à montrer, rendu une seule fois.
    pub fn take_notice(&mut self) -> Option<VoiceNotice> {
        self.notice.take()
    }

    /// Dernière modération terminée, rendue une seule fois.
    pub fn take_outcome(&mut self) -> Option<ModOutcome> {
        self.outcome.take()
    }

    /// Salon de `user` (dans ce serveur, ou en appel privé pour `None`).
    pub fn where_is(&self, guild: Option<u64>, user: u64) -> Option<u64> {
        self.states.get(&user).filter(|s| s.guild_id == guild).map(|s| s.channel_id)
    }

    /// `user` est-il connecté à ce salon ?
    pub fn in_channel(&self, user: u64, channel_id: u64) -> bool {
        self.states.get(&user).is_some_and(|s| s.channel_id == channel_id)
    }

    /// Liste complète d'un appel privé (CALL_CREATE, lot V6) : remplace l'ancienne.
    pub(super) fn replace_call(&mut self, channel_id: u64, states: Vec<VoiceState>) {
        self.clear_call(channel_id);
        for s in states.into_iter().filter(|s| s.channel_id == channel_id) {
            self.put_user(VoiceState { guild_id: None, ..s });
        }
    }

    /// Fin d'un appel privé (CALL_DELETE) : plus personne dedans.
    pub(super) fn clear_call(&mut self, channel_id: u64) {
        let gone: Vec<u64> = self.members(channel_id).filter(|s| s.guild_id.is_none()).map(|s| s.user_id).collect();
        for u in gone {
            self.remove_user(u);
        }
    }

    fn remove_user(&mut self, user_id: u64) {
        self.rev = self.rev.wrapping_add(1);
        if let Some(old) = self.states.remove(&user_id)
            && let Some(list) = self.by_channel.get_mut(&old.channel_id)
        {
            list.retain(|u| *u != user_id);
            if list.is_empty() {
                self.by_channel.remove(&old.channel_id);
            }
        }
        self.speaking.remove(&user_id);
    }

    fn put_user(&mut self, s: VoiceState) {
        let moved = self.states.get(&s.user_id).is_none_or(|old| old.channel_id != s.channel_id);
        if moved {
            self.remove_user(s.user_id);
            self.by_channel.entry(s.channel_id).or_default().push(s.user_id);
        }
        self.rev = self.rev.wrapping_add(1);
        self.states.insert(s.user_id, s);
    }

    fn forget_guild(&mut self, guild_id: u64) {
        if let Some(old) = self.channels.remove(&guild_id) {
            for c in old {
                self.chan_guild.remove(&c.id);
                self.perms.remove(&c.id);
            }
        }
        let gone: Vec<u64> = self.states.values().filter(|s| s.guild_id == Some(guild_id)).map(|s| s.user_id).collect();
        for u in gone {
            self.remove_user(u);
        }
    }

    fn leave_locally(&mut self) {
        self.me = None;
        self.conn = VoiceConnState::Idle;
        self.session_id = None;
        self.connected_session = None;
        self.server = None;
        self.speaking.clear();
        self.codes = None;
        self.e2ee = E2ee::Off;
        self.audio_problem = None;
        self.mic_silent = false;
        self.link_down = false;
        self.awaiting_server = false;
        self.step = None;
        self.pings.clear();
        self.audio_loss = None;
        self.host = None;
        self.rejoin = None;
    }

    /// Étape à dire tant que la connexion n'a pas abouti (ou que les
    /// périphériques s'ouvrent) : celle de la connexion vocale, sinon celle
    /// que l'état de l'appel donne (attente de Discord, d'un serveur vocal).
    pub fn conn_step(&self) -> Option<ConnStep> {
        match &self.conn {
            VoiceConnState::Idle => None,
            VoiceConnState::Joining if self.awaiting_server => Some(ConnStep::Server),
            VoiceConnState::Joining => Some(ConnStep::Gateway),
            VoiceConnState::Connecting { .. } => Some(self.step.unwrap_or(ConnStep::Signaling)),
            VoiceConnState::Connected { .. } => self.step,
            VoiceConnState::Failed(_) => None,
        }
    }

    /// Session et serveur connus : la passerelle vocale peut s'ouvrir.
    fn try_connecting(&mut self) {
        if self.me.is_none() || !matches!(self.conn, VoiceConnState::Joining) {
            return;
        }
        if let (Some(session_id), Some((endpoint, token))) = (&self.session_id, &self.server) {
            self.connected_session = Some(session_id.clone());
            self.host = Some(host_of(endpoint)).filter(|h| !h.is_empty()).map(Into::into);
            self.conn = VoiceConnState::Connecting { endpoint: endpoint.clone(), token: token.clone(), session_id: session_id.clone() };
            // Connexion neuve : rien n'est encore chiffré de bout en bout.
            self.link_down = false;
            self.awaiting_server = false;
            self.step = None;
            self.pings.clear();
            self.audio_loss = None;
            self.codes = None;
            self.e2ee = E2ee::Off;
        }
    }

    fn upsert_channel(&mut self, c: VoiceChannel) {
        self.rev = self.rev.wrapping_add(1);
        self.chan_guild.insert(c.id, c.guild_id);
        let list = self.channels.entry(c.guild_id).or_default();
        match list.iter_mut().find(|x| x.id == c.id) {
            Some(slot) => *slot = c,
            None => list.push(c),
        }
        list.sort_by_key(|c| (c.position, c.id));
    }
}

/// Mes permissions dans un salon vocal ; `None` si une information manque.
pub fn voice_permissions(guild: &Guild, me: u64, channel: &VoiceChannel, now_ms: i64) -> Option<Permissions> {
    let base = base_permissions(guild, me)?;
    if base == Permissions::ALL {
        return Some(Permissions::ALL);
    }
    let member = guild.me.as_ref()?;
    let mut perms = apply_overwrites(base, guild.id, me, member, channel.overwrites.as_deref()?);
    if perms.contains(Permissions::ADMINISTRATOR) {
        return Some(Permissions::ALL);
    }
    // Exclusion temporaire : on voit encore le salon, on ne s'y connecte plus.
    if member.timed_out(now_ms) {
        perms = perms & Permissions::VIEW_CHANNEL;
    }
    if !perms.contains(Permissions::VIEW_CHANNEL) {
        return Some(Permissions::NONE);
    }
    Some(perms)
}

impl Store {
    /// Recalcule mes permissions dans les salons vocaux d'un serveur (appelé
    /// avec celles des salons écrits, et quand les salons vocaux changent).
    pub(super) fn recompute_voice(&mut self, guild_id: u64) {
        let me = self.me.as_ref().map(|u| u.id);
        let now = self.now();
        let guild = self.guilds.iter().find(|g| g.id == guild_id);
        let v = &mut self.voice;
        for c in v.channels.get(&guild_id).into_iter().flatten() {
            match guild.zip(me).and_then(|(g, me)| voice_permissions(g, me, c, now)) {
                Some(p) => v.perms.insert(c.id, p),
                None => v.perms.remove(&c.id),
            };
        }
    }

    pub(super) fn apply_voice(&mut self, e: VoiceEvent) {
        let was = self.voice.me.filter(|m| m.guild_id.is_none());
        let closing = matches!(e, VoiceEvent::Failed(_) | VoiceEvent::Closed);
        // Les salons vocaux comptent dans l'index des non-lus : il suit leurs changements.
        let channels_change = matches!(e, VoiceEvent::Reset | VoiceEvent::Guild { .. } | VoiceEvent::ChannelUpsert(_) | VoiceEvent::ChannelDelete { .. } | VoiceEvent::GuildGone(_));
        // Session neuve : mon salon est retenu pour être rejoint (`Settled`), ce n'est pas un départ.
        let renewed = matches!(e, VoiceEvent::Reset);
        // Un salon vocal supprimé n'est plus ni non lu ni mentionné (compté tant que sa table le sait encore).
        if let VoiceEvent::ChannelDelete { id, .. } = &e {
            self.clear_unread(*id);
        }
        let learns_voice = matches!(e, VoiceEvent::Reset | VoiceEvent::Guild { .. } | VoiceEvent::ChannelUpsert(_));
        self.apply_voice_event(e);
        // Au READY, les relations passent avant le vocal : un salon vocal muet (ou de catégorie ou de
        // serveur muets) a été pris pour un MP et marqué non lu. Maintenant qu'on le sait, on l'oublie
        // (sauf mention), comme pour un salon de texte muet.
        if learns_voice {
            let muted_voice: Vec<u64> = self.unread().iter().copied().filter(|c| !self.mentioned().contains(c) && self.voice.guild_of(*c).is_some() && self.channel_muted(*c)).collect();
            for c in muted_voice {
                self.clear_unread(c);
            }
        }
        if channels_change && !(self.unread().is_empty() && self.mentioned().is_empty()) {
            self.rebuild_unread_index();
        }
        // « Appeler » ne survit pas à l'appel qu'il visait : parti, repris ailleurs, échoué ou coupé.
        if let Some(was) = was
            && !renewed
            && (self.voice.me != Some(was) || closing || matches!(self.voice.conn, VoiceConnState::Failed(_)))
        {
            self.calls.forget_ring(was.channel_id);
        }
    }

    fn apply_voice_event(&mut self, e: VoiceEvent) {
        let me = self.me.as_ref().map(|u| u.id);
        let v = &mut self.voice;
        match e {
            VoiceEvent::Reset => {
                // Nouvelle session : tout est effacé, mon appel compris. Le salon où
                // j'étais est retenu pour le rejoindre quand les serveurs seront là.
                let was = v.me;
                // Les reprises automatiques se comptent d'une session à l'autre : sinon
                // une session qui s'invalide sans cesse rejoindrait sans fin. Un vidage
                // complet du magasin (autre compte, déconnexion) les efface.
                let auto_rejoins = std::mem::take(&mut v.auto_rejoins);
                v.clear();
                v.rejoin = was;
                v.auto_rejoins = auto_rejoins;
            }
            VoiceEvent::Settled => {
                let Some(was) = v.rejoin.take() else { return };
                if v.me.is_some() {
                    return;
                }
                // Salon de serveur disparu : rien à rejoindre. Appel privé : on ne
                // peut pas le vérifier, l'op 4 dira à Discord où je suis.
                if was.guild_id.is_some() && v.channel(was.channel_id).is_none() {
                    v.me = Some(was);
                    crate::sharelog::line(format_args!("appel : nouvelle session, salon disparu, appel signalé interrompu"));
                    v.conn = VoiceConnState::Failed(crate::i18n::tr(crate::i18n::table::voice::t::INTERRUPTED).to_string());
                    return;
                }
                let now = std::time::Instant::now();
                v.auto_rejoins.retain(|t| now.duration_since(*t) < AUTO_REJOIN_WINDOW);
                v.me = Some(was);
                if v.auto_rejoins.len() >= AUTO_REJOIN_MAX {
                    crate::sharelog::line(format_args!("appel : reprises automatiques épuisées ({AUTO_REJOIN_MAX} en 5 min), arrêt"));
                    v.conn = VoiceConnState::Failed(crate::i18n::tr(crate::i18n::table::voice::t::EXPIRED_LOOP).to_string());
                    return;
                }
                v.auto_rejoins.push(now);
                crate::sharelog::line(format_args!("appel : nouvelle session, salon rejoint de nouveau ({} sur {AUTO_REJOIN_MAX})", v.auto_rejoins.len()));
                v.conn = VoiceConnState::Joining;
                self.push_command(Cmd::Voice(VoiceCmd::Join { guild_id: was.guild_id, channel_id: was.channel_id }));
            }
            VoiceEvent::Guild { guild_id, channels, states } => {
                v.forget_guild(guild_id);
                for c in channels {
                    v.upsert_channel(c);
                }
                let mut mine = false;
                for s in states {
                    mine |= Some(s.user_id) == me;
                    v.put_user(s);
                }
                // Mon salon n'y est plus (session neuve, serveur rechargé) : je n'y suis plus.
                if !mine && v.me.is_some_and(|m| m.guild_id == Some(guild_id)) && v.conn != VoiceConnState::Joining {
                    v.leave_locally();
                }
                self.recompute_voice(guild_id);
            }
            VoiceEvent::ChannelUpsert(c) => {
                let g = c.guild_id;
                v.upsert_channel(c);
                self.recompute_voice(g);
            }
            VoiceEvent::ChannelDelete { guild_id, id } => {
                if let Some(list) = v.channels.get_mut(&guild_id) {
                    list.retain(|c| c.id != id);
                }
                v.chan_guild.remove(&id);
                v.perms.remove(&id);
                let gone: Vec<u64> = v.members(id).map(|s| s.user_id).collect();
                for u in gone {
                    v.remove_user(u);
                }
                if v.me.is_some_and(|m| m.channel_id == id) {
                    v.leave_locally();
                }
            }
            VoiceEvent::GuildGone(guild_id) => {
                v.forget_guild(guild_id);
                if v.me.is_some_and(|m| m.guild_id == Some(guild_id)) {
                    v.leave_locally();
                }
            }
            VoiceEvent::States(states) => {
                for s in states {
                    v.put_user(s);
                }
            }
            VoiceEvent::StateUpdate { guild_id, user_id, state, session_id } => {
                let is_me = Some(user_id) == me;
                match state {
                    Some(s) => {
                        if is_me {
                            let here = MyVoice { guild_id: s.guild_id, channel_id: s.channel_id };
                            // Aucun appel ici : cet état vient d'un autre appareil du compte
                            // (téléphone, autre PC). Le serveur vocal ne viendra jamais à cette
                            // session : il est noté pour la liste, sans rien ouvrir ni envoyer.
                            if v.me.is_none() {
                                v.elsewhere = Some(here);
                                v.put_user(s);
                                return;
                            }
                            let connected = matches!(v.conn, VoiceConnState::Connecting { .. } | VoiceConnState::Connected { .. });
                            // Un autre appareil a pris l'appel : sa session n'est pas celle de la
                            // connexion établie. Rien ne se renvoie (une op 4 le lui reprendrait).
                            // Pendant `Joining` avec une session encore retenue (après `Closed`), aucune
                            // op 4 n'est partie depuis : `voice_join_at` et `Expired` la vident.
                            let held = connected || matches!(v.conn, VoiceConnState::Joining);
                            if held && session_id.as_deref().is_some_and(|sid| v.connected_session.as_deref().is_some_and(|cs| cs != sid)) {
                                v.put_user(s);
                                v.leave_locally();
                                v.elsewhere = Some(here);
                                v.notice = Some(VoiceNotice::TakenOver);
                                crate::sharelog::line(format_args!("appel : repris par un autre appareil"));
                                return;
                            }
                            // Mon op 4 est partie vers un autre salon et rien n'a encore répondu :
                            // cet état n'est pas le mien (autre appareil, ou réponse à un salon abandonné).
                            if matches!(v.conn, VoiceConnState::Joining) && v.connected_session.is_none() && v.me != Some(here) {
                                v.put_user(s);
                                return;
                            }
                            // Appel en échec affiché : aucune op 4 n'est en attente, un état d'un
                            // autre salon vient d'un autre appareil. Rien ne se rouvre.
                            if matches!(v.conn, VoiceConnState::Failed(_)) && v.me != Some(here) {
                                v.put_user(s);
                                v.elsewhere = Some(here);
                                return;
                            }
                            // Session de l'état vocal et session de la passerelle : un fait à
                            // vérifier en réel, noté une fois par session (jamais l'identifiant).
                            // Seul un état retenu comme le mien compte, après les règles ci-dessus.
                            if !v.session_checked
                                && let Some(sid) = &session_id
                                && let Some(gateway) = self.interactions.session()
                            {
                                v.session_checked = true;
                                let same = if gateway.0 == *sid { "oui" } else { "non" };
                                crate::sharelog::line(format_args!("appel : session de l'état vocal = session de la passerelle : {same}"));
                            }
                            // Déplacé par un modérateur, ou confirmation de mon op 4.
                            if v.me != Some(here) {
                                v.me = Some(here);
                                if !connected {
                                    v.conn = VoiceConnState::Joining;
                                }
                            }
                            v.elsewhere = None;
                            if session_id.is_some() {
                                v.session_id = session_id;
                            }
                        }
                        v.put_user(s);
                        if is_me {
                            v.try_connecting();
                        }
                    }
                    None => {
                        // Seul l'état de ce serveur est retiré : en changeant de
                        // serveur, l'arrivée peut précéder le départ.
                        if v.states.get(&user_id).is_none_or(|s| s.guild_id == guild_id) {
                            v.remove_user(user_id);
                        }
                        if is_me && v.elsewhere.is_some_and(|e| e.guild_id == guild_id) {
                            v.elsewhere = None;
                        }
                        if is_me && v.me.is_some_and(|m| m.guild_id == guild_id) {
                            v.leave_locally();
                        }
                    }
                }
            }
            VoiceEvent::Server { guild_id, endpoint, token } => {
                if v.me.is_some_and(|m| m.guild_id == guild_id) {
                    match endpoint {
                        Some(e) => {
                            v.awaiting_server = false;
                            v.server = Some((e, token));
                            // Nouveau serveur vocal : la connexion est à refaire.
                            if !matches!(v.conn, VoiceConnState::Idle) {
                                v.conn = VoiceConnState::Joining;
                            }
                            v.try_connecting();
                        }
                        None => {
                            v.server = None;
                            v.awaiting_server = true;
                            crate::sharelog::line(format_args!("appel : serveur vocal retiré par Discord, attente d'un autre"));
                            v.link_down = false;
                            v.conn = VoiceConnState::Joining;
                        }
                    }
                }
            }
            VoiceEvent::Connected => {
                if v.me.is_some() {
                    v.conn = VoiceConnState::Connected { ping_ms: None };
                    v.link_down = false;
                    v.step = None;
                }
            }
            // Pendant la connexion ou l'ouverture des périphériques seulement :
            // une reprise après coupure rejoue ces étapes sans toucher à l'affichage.
            VoiceEvent::Step(step) => {
                let wanted = match step {
                    None | Some(ConnStep::Devices) => matches!(v.conn, VoiceConnState::Connected { .. }),
                    Some(_) => matches!(v.conn, VoiceConnState::Connecting { .. }),
                };
                if v.me.is_some() && wanted {
                    v.step = step;
                }
            }
            VoiceEvent::Ping(ms) => {
                if let VoiceConnState::Connected { ping_ms } = &mut v.conn {
                    *ping_ms = Some(ms);
                    v.pings.push(ms);
                }
            }
            VoiceEvent::AudioLoss(tenths) => {
                if matches!(v.conn, VoiceConnState::Connected { .. }) {
                    v.audio_loss = Some(tenths);
                }
            }
            VoiceEvent::Speaking { user_id, speaking } => {
                if speaking {
                    v.speaking.insert(user_id);
                } else {
                    v.speaking.remove(&user_id);
                }
            }
            VoiceEvent::Failed(why) => {
                if v.me.is_some() {
                    v.link_down = false;
                    v.conn = VoiceConnState::Failed(why);
                }
            }
            // Coupure en cours de reprise : `conn` reste `Connected` (un retour à
            // `Connecting` ferait rouvrir l'appel par `voice_want`), le panneau
            // lit `link_down`.
            VoiceEvent::Reconnecting => {
                if let (Some(_), VoiceConnState::Connected { ping_ms }) = (v.me, &mut v.conn) {
                    v.link_down = true;
                    // Pas d'ancienne latence après la reprise, ni texte sans courbe.
                    *ping_ms = None;
                    v.pings.clear();
                    v.audio_loss = None;
                }
            }
            VoiceEvent::Resumed => v.link_down = false,
            VoiceEvent::Closed => {
                v.speaking.clear();
                v.codes = None;
                v.e2ee = E2ee::Off;
                v.link_down = false;
                // Retiré du salon ou appel terminé (4014, 4022) avant ou après l'op 4 :
                // le jeton ne vaut plus. Sans le serveur oublié, la tâche se relançait
                // aussitôt avec lui (état `Connecting` inchangé), et un VOICE_STATE_UPDATE
                // me concernant le rétablissait. On attend un VOICE_SERVER_UPDATE neuf.
                if matches!(v.conn, VoiceConnState::Connected { .. } | VoiceConnState::Connecting { .. }) {
                    v.conn = VoiceConnState::Joining;
                    v.server = None;
                }
            }
            VoiceEvent::Expired => {
                let Some(my) = v.me else { return };
                v.link_down = false;
                v.speaking.clear();
                v.codes = None;
                v.e2ee = E2ee::Off;
                // Une session qui expire sans cesse ne doit pas faire partir
                // une op 4 à chaque fois : après quelques reprises, on s'arrête.
                let now = std::time::Instant::now();
                v.auto_rejoins.retain(|t| now.duration_since(*t) < AUTO_REJOIN_WINDOW);
                if v.auto_rejoins.len() >= AUTO_REJOIN_MAX {
                    crate::sharelog::line(format_args!("appel : reprises automatiques épuisées ({AUTO_REJOIN_MAX} en 5 min), arrêt"));
                    v.server = None;
                    v.conn = VoiceConnState::Failed(crate::i18n::tr(crate::i18n::table::voice::t::EXPIRED_LOOP).to_string());
                    return;
                }
                v.auto_rejoins.push(now);
                crate::sharelog::line(format_args!("appel : session vocale expirée, op 4 renvoyée ({} sur {AUTO_REJOIN_MAX})", v.auto_rejoins.len()));
                // Discord répond à l'op 4 par une session et un serveur neufs.
                v.server = None;
                v.connected_session = None;
                v.conn = VoiceConnState::Joining;
                self.push_command(Cmd::Voice(VoiceCmd::Join { guild_id: my.guild_id, channel_id: my.channel_id }));
            }
            VoiceEvent::AudioProblem(p) => {
                if v.me.is_some() {
                    v.audio_problem = p;
                }
            }
            VoiceEvent::MicSilent(b) => {
                if v.me.is_some() {
                    v.mic_silent = b;
                }
            }
            VoiceEvent::Codes(c) => {
                if v.me.is_some() {
                    v.codes = Some(c);
                }
            }
            VoiceEvent::EndToEnd(e) => {
                if v.me.is_some() {
                    v.e2ee = e;
                    // Les codes affichés valaient pour l'état d'avant.
                    v.codes = None;
                }
            }
            VoiceEvent::Moderated { action, .. } => v.outcome = Some(ModOutcome::Done(action)),
            VoiceEvent::ModFailed { action, problem, .. } => v.outcome = Some(ModOutcome::Failed(action, problem)),
        }
    }

    /// Pourquoi je ne peux pas rejoindre ce salon (`None` : possible).
    /// Permissions inconnues : on laisse Discord trancher.
    pub fn voice_join_block(&self, channel_id: u64) -> Option<JoinBlock> {
        let v = &self.voice;
        v.channel(channel_id)?;
        match v.perms(channel_id) {
            Some(p) if !p.contains(Permissions::CONNECT) => Some(JoinBlock::NoConnect),
            // Salon plein : seuls ceux qui peuvent déplacer des membres y entrent.
            p if v.is_full(channel_id) && !p.is_some_and(|p| p.contains(Permissions::MOVE_MEMBERS)) => Some(JoinBlock::Full),
            _ => None,
        }
    }

    /// Rejoint un salon vocal de serveur (ou y change de salon).
    pub fn voice_join(&mut self, channel_id: u64) -> Result<(), JoinBlock> {
        let Some(guild_id) = self.voice.channel(channel_id).map(|c| c.guild_id) else { return Err(JoinBlock::Unknown) };
        if let Some(b) = self.voice_join_block(channel_id) {
            return Err(b);
        }
        self.voice_join_at(MyVoice { guild_id: Some(guild_id), channel_id });
        Ok(())
    }

    /// Rejoint l'appel d'un MP ou d'un groupe (lot V6 : « Appeler », « Accepter »).
    pub fn voice_join_call(&mut self, channel_id: u64) {
        self.voice_join_at(MyVoice { guild_id: None, channel_id });
    }

    fn voice_join_at(&mut self, here: MyVoice) {
        let MyVoice { guild_id, channel_id } = here;
        if self.voice.me == Some(here) && !matches!(self.voice.conn, VoiceConnState::Failed(_)) {
            return;
        }
        let v = &mut self.voice;
        // Hors de tout salon, la passerelle apprend d'abord mon muet et ma sourdine.
        if v.me.is_none() {
            let (mute, deaf) = (v.mute_choice, v.self_deaf);
            self.push_command(Cmd::Voice(VoiceCmd::SetMute(mute)));
            self.push_command(Cmd::Voice(VoiceCmd::SetDeaf(deaf)));
        }
        // Un autre appel que celui où je suis : « Appeler » ne vaut plus pour l'ancien.
        if let Some(old) = self.voice.me.filter(|m| m.guild_id.is_none() && *m != here) {
            self.calls.forget_ring(old.channel_id);
        }
        let v = &mut self.voice;
        // Changement de serveur : session et serveur vocal seront nouveaux.
        if v.me.is_some_and(|m| m.guild_id != here.guild_id) {
            v.session_id = None;
        }
        v.server = None;
        v.connected_session = None;
        v.elsewhere = None;
        v.awaiting_server = false;
        v.link_down = false;
        v.rejoin = None;
        v.speaking.clear();
        v.me = Some(here);
        v.conn = VoiceConnState::Joining;
        self.push_command(Cmd::Voice(VoiceCmd::Join { guild_id, channel_id }));
    }

    pub fn voice_leave(&mut self) {
        let Some(was) = self.voice.me else { return };
        self.voice.leave_locally();
        // Raccrocher oublie « Appeler » : un appel lancé plus tard par l'autre personne ne sonne pas en mon nom.
        self.calls.forget_ring(was.channel_id);
        self.push_command(Cmd::Voice(VoiceCmd::Leave));
        // Caméra, partage et directs s'arrêtent avec l'appel (phase 5).
        self.video_follow_voice();
    }

    /// Muet : comme Discord, retirer le muet pendant la sourdine retire aussi
    /// la sourdine. `SetMute` porte le choix ; la sourdine rend muet d'elle-même.
    pub fn voice_set_mute(&mut self, on: bool) {
        let v = &mut self.voice;
        if !on && v.self_deaf {
            let was = v.mute_choice;
            v.self_deaf = false;
            v.self_mute = false;
            v.mute_choice = false;
            self.push_command(Cmd::Voice(VoiceCmd::SetDeaf(false)));
            if was {
                self.push_command(Cmd::Voice(VoiceCmd::SetMute(false)));
            }
            return;
        }
        if v.mute_choice == on && v.self_mute == on {
            return;
        }
        v.mute_choice = on;
        v.self_mute = on || v.self_deaf;
        self.push_command(Cmd::Voice(VoiceCmd::SetMute(on)));
    }

    /// Sourdine : elle rend muet ; la retirer rend le muet choisi.
    pub fn voice_set_deaf(&mut self, on: bool) {
        let v = &mut self.voice;
        if v.self_deaf == on {
            return;
        }
        v.self_deaf = on;
        v.self_mute = v.mute_choice || on;
        self.push_command(Cmd::Voice(VoiceCmd::SetDeaf(on)));
    }

    /// Muet et sourdine relus de `local.toml` (rien n'est envoyé : ils le
    /// seront en rejoignant un salon).
    pub fn voice_restore(&mut self, mute: bool, deaf: bool) {
        let v = &mut self.voice;
        if v.me.is_some() {
            return;
        }
        v.self_deaf = deaf;
        v.self_mute = mute || deaf;
        v.mute_choice = mute;
    }

    pub fn voice_set_ptm(&mut self, pressed: bool) {
        self.push_command(Cmd::Voice(VoiceCmd::SetPtm(pressed)));
    }

    pub fn voice_set_ptt(&mut self, pressed: bool) {
        self.push_command(Cmd::Voice(VoiceCmd::SetPtt(pressed)));
    }

    pub fn voice_user(&mut self, user_id: u64, u: UserVoice) {
        self.push_command(Cmd::Voice(VoiceCmd::SetUserVolume(user_id, volume_gain(u.volume))));
        self.push_command(Cmd::Voice(VoiceCmd::SetUserMuted(user_id, u.muted)));
    }

    /// Ce geste de modération m'est permis sur cette personne (permission
    /// connue dans son salon ; pour un déplacement, CONNECT dans la destination).
    pub fn voice_can_moderate(&self, user_id: u64, action: VoiceMod) -> bool {
        let v = &self.voice;
        let Some(s) = v.state(user_id) else { return false };
        if s.guild_id.is_none() || !v.can(s.channel_id, action.permission()) {
            return false;
        }
        match action {
            VoiceMod::Move(to) => to != s.channel_id && v.channel(to).is_some_and(|c| Some(c.guild_id) == s.guild_id) && v.can(to, Permissions::CONNECT),
            _ => true,
        }
    }

    pub fn voice_moderate(&mut self, user_id: u64, action: VoiceMod, reason: Option<String>) -> bool {
        let Some(guild_id) = self.voice.state(user_id).and_then(|s| s.guild_id) else { return false };
        if !self.voice_can_moderate(user_id, action) {
            return false;
        }
        let reason = reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        self.push_command(Cmd::Voice(VoiceCmd::Moderate { guild_id, user_id, action, reason }));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::{Channel, ChannelKind, Member, OverwriteKind, Role, User};
    use crate::state::Event;

    const G: u64 = 100;
    const ME: u64 = 1;
    const BOB: u64 = 2;
    const CAROL: u64 = 3;
    const VOC: u64 = 501;
    const LOCKED: u64 = 502;
    const SMALL: u64 = 503;
    const R_MOD: u64 = 201;

    fn chan(id: u64, limit: u32, overwrites: Vec<Overwrite>) -> VoiceChannel {
        VoiceChannel { id, guild_id: G, name: format!("v{id}"), stage: false, position: id as i32, parent: None, overwrites: Some(overwrites), user_limit: limit, bitrate: 0 }
    }

    fn state(user_id: u64, channel_id: u64) -> VoiceState {
        VoiceState { user_id, guild_id: Some(G), channel_id, ..Default::default() }
    }

    fn deny_connect() -> Overwrite {
        Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: Permissions::CONNECT }
    }

    /// Serveur où @everyone voit, se connecte et parle ; le rôle R_MOD modère.
    fn store(my_roles: Vec<u64>) -> Store {
        let mut s = Store::new();
        let everyone = Permissions(Permissions::VIEW_CHANNEL.0 | Permissions::CONNECT.0 | Permissions::SPEAK.0 | Permissions::SEND_MESSAGES.0);
        let modp = Permissions(Permissions::MUTE_MEMBERS.0 | Permissions::DEAFEN_MEMBERS.0 | Permissions::MOVE_MEMBERS.0);
        let mut g = Guild::new(G, "g".into(), vec![Channel { id: 9, name: "t".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(vec![]), slowmode: 0 }]);
        g.owner_id = Some(99);
        g.roles = vec![
            Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: everyone, mentionable: false },
            Role { id: R_MOD, name: "mod".into(), color: 0, position: 1, permissions: modp, mentionable: false },
        ];
        g.me = Some(Member { roles: my_roles, nick: None, timeout_until: None });
        s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::default_for(ME) }, guilds: vec![g], dms: vec![] });
        s.apply(Event::Voice(VoiceEvent::Guild {
            guild_id: G,
            channels: vec![chan(VOC, 0, vec![]), chan(LOCKED, 0, vec![deny_connect()]), chan(SMALL, 1, vec![])],
            states: vec![state(BOB, VOC), state(CAROL, SMALL)],
        }));
        s.take_commands();
        s
    }

    /// Message de BOB dans `channel` qui mentionne ME.
    fn ping_in(id: u64, channel: u64) -> crate::state::model::Message {
        crate::state::model::Message {
            id,
            channel_id: channel,
            guild_id: Some(G),
            author_id: BOB,
            author: "bob".into(),
            author_avatar: Avatar::default_for(BOB),
            content: "<@1>".into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: vec![(ME, "moi".into())],
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    /// La discussion d'un salon vocal compte comme celle d'un salon écrit : non-lu et mention
    /// dans l'index du serveur (rail, ligne), au titre ; lue, tout retombe ; masqué, rien ne compte.
    #[test]
    fn a_voice_channel_chat_counts_in_the_unread_index() {
        let mut s = store(vec![]);
        s.apply(Event::MessageCreate(ping_in(10, VOC)));
        s.apply(Event::MessageCreate(ping_in(11, VOC)));
        assert_eq!(s.guild_mentions(G), 2);
        assert_eq!(s.guild_has_unread(&s.guilds[0]), (true, true));
        assert_eq!(s.mention_total(), 2, "le titre compte les mentions du vocal");
        s.clear_unread(VOC);
        assert_eq!(s.guild_has_unread(&s.guilds[0]), (false, false));
        assert_eq!((s.guild_mentions(G), s.mention_total()), (0, 0));
        // Salon vocal masqué : ni pastille ni titre.
        let hidden = Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: Permissions::VIEW_CHANNEL };
        s.apply(Event::Voice(VoiceEvent::ChannelUpsert(chan(LOCKED, 0, vec![hidden]))));
        s.apply(Event::MessageCreate(ping_in(12, LOCKED)));
        assert_eq!((s.guild_has_unread(&s.guilds[0]), s.mention_total()), ((false, false), 0));
    }

    /// READY : les relations passent avant le vocal. Un salon vocal muet, non lu et sans mention, pris
    /// pour un MP quand le vocal est encore inconnu, est oublié dès que le vocal arrive.
    #[test]
    fn a_muted_voice_channel_unread_at_ready_is_forgotten_when_voice_arrives() {
        use crate::state::relations::{ReadState, RelationsEvent};
        use crate::state::usersettings::notif::{Change, Mute};
        let mut s = Store::new();
        let g = Guild::new(G, "g".into(), vec![Channel { id: 9, name: "t".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(vec![]), slowmode: 0 }]);
        s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::default_for(ME) }, guilds: vec![g], dms: vec![] });
        s.account.change_notif(Some(G), None, Change::Mute(Mute { on: true, until_ms: None }), -1).unwrap_or_else(|e| panic!("{e:?}"));
        s.apply(Event::Relations(RelationsEvent::Ready {
            relations: vec![],
            people: vec![],
            dms: vec![],
            reads: Some(vec![ReadState { channel_id: VOC, last_acked: 10, mentions: 0 }]),
            heads: vec![(VOC, 30)],
        }));
        s.apply(Event::Voice(VoiceEvent::Guild { guild_id: G, channels: vec![chan(VOC, 0, vec![])], states: vec![] }));
        assert!(!s.unread().contains(&VOC));
        assert_eq!(s.guild_has_unread(&s.guilds[0]), (false, false));
    }

    /// Un non-lu connu avant les salons vocaux (READY dans l'autre ordre) est compté dès qu'ils arrivent,
    /// et ne l'est plus quand le salon disparaît.
    #[test]
    fn a_voice_channel_known_after_its_unread_is_counted_then_forgotten() {
        let mut s = store(vec![]);
        s.apply(Event::MessageCreate(ping_in(10, 777)));
        assert_eq!(s.guild_mentions(G), 0, "salon encore inconnu");
        s.apply(Event::Voice(VoiceEvent::ChannelUpsert(chan(777, 0, vec![]))));
        assert_eq!(s.guild_mentions(G), 1);
        s.apply(Event::Voice(VoiceEvent::ChannelDelete { guild_id: G, id: 777 }));
        assert_eq!((s.guild_has_unread(&s.guilds[0]), s.mention_total()), ((false, false), 0));
        assert!(!s.unread().contains(&777));
    }

    fn voice_cmds(s: &mut Store) -> Vec<VoiceCmd> {
        s.take_commands().into_iter().filter_map(|c| if let Cmd::Voice(v) = c { Some(v) } else { None }).collect()
    }

    #[test]
    fn op4_carries_the_whole_state_and_leave_names_the_guild() {
        let mut o = Op4State::default();
        assert_eq!(o.on_cmd(&VoiceCmd::SetMute(true)), None, "hors salon : rien à envoyer");
        assert_eq!(o.on_cmd(&VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }), Some(Op4 { guild_id: Some(G), channel_id: Some(VOC), self_mute: true, self_deaf: false }));
        assert_eq!(o.on_cmd(&VoiceCmd::SetDeaf(true)), Some(Op4 { guild_id: Some(G), channel_id: Some(VOC), self_mute: true, self_deaf: true }));
        assert_eq!(o.on_cmd(&VoiceCmd::SetPtt(true)), None);
        assert_eq!(o.on_cmd(&VoiceCmd::Leave), Some(Op4 { guild_id: Some(G), channel_id: None, self_mute: true, self_deaf: true }));
        assert_eq!(o.on_cmd(&VoiceCmd::Leave), None, "déjà parti");
        o.on_cmd(&VoiceCmd::Join { guild_id: Some(G), channel_id: VOC });
        o.forget_channel();
        assert_eq!(o.on_cmd(&VoiceCmd::SetMute(false)), None);
    }

    #[test]
    fn states_follow_updates_and_moves() {
        let mut s = store(vec![]);
        assert_eq!(s.voice.members(VOC).map(|x| x.user_id).collect::<Vec<_>>(), vec![BOB]);
        // Carol passe dans VOC : elle arrive après Bob.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: CAROL, state: Some(VoiceState { self_video: true, ..state(CAROL, VOC) }), session_id: None }));
        assert_eq!(s.voice.members(VOC).map(|x| x.user_id).collect::<Vec<_>>(), vec![BOB, CAROL]);
        assert_eq!(s.voice.count(SMALL), 0);
        assert!(s.voice.state(CAROL).is_some_and(|x| x.self_video));
        s.apply(Event::Voice(VoiceEvent::Speaking { user_id: BOB, speaking: true }));
        assert!(s.voice.speaking.contains(&BOB));
        // Bob part : retiré, et ne parle plus.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: BOB, state: None, session_id: None }));
        assert_eq!(s.voice.members(VOC).map(|x| x.user_id).collect::<Vec<_>>(), vec![CAROL]);
        assert!(!s.voice.speaking.contains(&BOB));
        // Salon supprimé : ses occupants avec.
        s.apply(Event::Voice(VoiceEvent::ChannelDelete { guild_id: G, id: VOC }));
        assert_eq!(s.voice.count(VOC), 0);
        assert!(s.voice.state(CAROL).is_none());
        s.apply(Event::Voice(VoiceEvent::GuildGone(G)));
        assert!(s.voice.channels(G).is_empty());
    }

    #[test]
    fn joining_sends_mute_first_then_connects_when_session_and_server_are_known() {
        let mut s = store(vec![]);
        s.voice_set_deaf(true);
        assert!(s.voice.self_mute && s.voice.self_deaf, "la sourdine rend muet");
        voice_cmds(&mut s);
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::SetMute(false), VoiceCmd::SetDeaf(true), VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
        assert_eq!(s.voice.conn, VoiceConnState::Joining);
        // Serveur d'abord, session ensuite : l'ordre n'importe pas.
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("voix.example.invalid:443".into()), token: Secret::new("secret-vocal".into()) }));
        assert_eq!(s.voice.conn, VoiceConnState::Joining);
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(VoiceState { self_mute: true, self_deaf: true, ..state(ME, VOC) }), session_id: Some("sess".into()) }));
        let VoiceConnState::Connecting { endpoint, token, session_id } = &s.voice.conn else { panic!("{:?}", s.voice.conn) };
        assert_eq!((endpoint.as_str(), token.expose(), session_id.as_str()), ("voix.example.invalid:443", "secret-vocal", "sess"));
        assert!(!format!("{:?}", s.voice.conn).contains("secret-vocal"), "jeton masqué");
        s.apply(Event::Voice(VoiceEvent::Connected));
        s.apply(Event::Voice(VoiceEvent::Ping(42)));
        assert_eq!(s.voice.conn, VoiceConnState::Connected { ping_ms: Some(42) });
        // Même salon : rien ne part ; un autre : une seule op 4.
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert!(voice_cmds(&mut s).is_empty());
        assert_eq!(s.voice_join(SMALL), Err(JoinBlock::Full));
        s.voice_leave();
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Leave]);
        assert_eq!((s.voice.me, &s.voice.conn), (None, &VoiceConnState::Idle));
    }

    #[test]
    fn mute_and_deafen_follow_discord() {
        let mut s = store(vec![]);
        s.voice_set_mute(true);
        s.voice_set_deaf(true);
        s.voice_set_deaf(false);
        assert!(s.voice.self_mute && !s.voice.self_deaf, "muet d'avant rendu");
        s.voice_set_mute(false);
        s.voice_set_deaf(true);
        voice_cmds(&mut s);
        // Retirer le muet pendant la sourdine retire les deux.
        s.voice_set_mute(false);
        assert!(!s.voice.self_mute && !s.voice.self_deaf);
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::SetDeaf(false)]);
        // Muet choisi puis sourdine : une seule commande chacun, le muet choisi revient.
        s.voice_set_mute(true);
        s.voice_set_deaf(true);
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::SetMute(true), VoiceCmd::SetDeaf(true)]);
        assert!(s.voice.mute_choice());
    }

    #[test]
    fn permissions_gate_join_and_moderation() {
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(LOCKED), Err(JoinBlock::NoConnect));
        assert!(!s.voice.hidden(LOCKED));
        assert!(s.voice.can(VOC, Permissions::SPEAK));
        assert!(!s.voice_can_moderate(BOB, VoiceMod::Mute(true)));
        assert!(!s.voice_moderate(BOB, VoiceMod::Disconnect, None));
        // Rôle de modération reçu : les gestes deviennent permis, sauf vers un salon fermé.
        let mut s = store(vec![R_MOD]);
        assert!(s.voice_can_moderate(BOB, VoiceMod::Mute(true)));
        assert!(s.voice_can_moderate(BOB, VoiceMod::Move(SMALL)));
        assert!(!s.voice_can_moderate(BOB, VoiceMod::Move(LOCKED)));
        assert!(!s.voice_can_moderate(BOB, VoiceMod::Move(VOC)), "déjà là");
        assert_eq!(s.voice_join(SMALL), Ok(()), "salon plein, mais je peux déplacer des membres");
        voice_cmds(&mut s);
        assert!(s.voice_moderate(BOB, VoiceMod::Deafen(true), Some("  bruit  ".into())));
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Moderate { guild_id: G, user_id: BOB, action: VoiceMod::Deafen(true), reason: Some("bruit".into()) }]);
        s.apply(Event::Voice(VoiceEvent::Moderated { guild_id: G, user_id: BOB, action: VoiceMod::Deafen(true) }));
        assert_eq!(s.voice.take_outcome(), Some(ModOutcome::Done(VoiceMod::Deafen(true))));
        assert_eq!(s.voice.take_outcome(), None);
    }

    #[test]
    fn hidden_channels_and_timeout() {
        let mut s = store(vec![]);
        let hide = Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: Permissions::VIEW_CHANNEL };
        s.apply(Event::Voice(VoiceEvent::ChannelUpsert(chan(504, 0, vec![hide]))));
        assert!(s.voice.hidden(504));
        // Exclusion temporaire : plus de CONNECT nulle part.
        let until = crate::state::store::now_ms() + 60_000;
        s.apply(Event::MemberUpdate { guild_id: G, user_id: ME, member: Some(Member { roles: vec![], nick: None, timeout_until: Some(until) }) });
        assert_eq!(s.voice_join(VOC), Err(JoinBlock::NoConnect));
    }

    #[test]
    fn being_moved_or_dropped_by_discord_is_followed() {
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        // Déplacé par un modérateur : même session, autre salon, appel établi.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, SMALL)), session_id: Some("sess".into()) }));
        assert_eq!(s.voice.me, Some(MyVoice { guild_id: Some(G), channel_id: SMALL }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: None, session_id: None }));
        assert_eq!((s.voice.me, &s.voice.conn), (None, &VoiceConnState::Idle));
        // Nouvelle session : tout est oublié, sauf mon muet.
        s.voice_set_mute(true);
        s.apply(Event::Voice(VoiceEvent::Reset));
        assert!(s.voice.channels(G).is_empty() && s.voice.self_mute);
    }

    #[test]
    fn a_voice_session_that_keeps_expiring_stops_rejoining() {
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(VOC), Ok(()));
        voice_cmds(&mut s);
        for _ in 0..AUTO_REJOIN_MAX {
            s.apply(Event::Voice(VoiceEvent::Expired));
            assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
        }
        // Une de plus dans la même fenêtre : plus aucune op 4, un message à la place.
        s.apply(Event::Voice(VoiceEvent::Expired));
        assert!(voice_cmds(&mut s).is_empty(), "pas de boucle d'op 4");
        assert!(matches!(s.voice.conn, VoiceConnState::Failed(_)));
        s.apply(Event::Voice(VoiceEvent::Expired));
        assert!(voice_cmds(&mut s).is_empty());
        // Le geste de l'utilisateur reste possible.
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
    }

    fn allow(p: Permissions) -> Overwrite {
        Overwrite { id: G, kind: OverwriteKind::Role, allow: p, deny: Permissions::NONE }
    }

    fn deny(p: Permissions) -> Overwrite {
        Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: p }
    }

    fn upsert(s: &mut Store, c: VoiceChannel) {
        s.apply(Event::Voice(VoiceEvent::ChannelUpsert(c)));
    }

    #[test]
    fn vad_is_refused_without_use_vad_and_the_want_forces_push_to_talk() {
        use crate::state::audio_prefs::AudioPrefs;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(VOC), Ok(()));
        // @everyone de l'essai n'a pas USE_VAD : le salon exige l'appui-pour-parler.
        assert!(!s.voice.vad_allowed());
        assert!(s.voice_want(&audio).force_ptt);
        // Une dérogation qui l'accorde : détection de la voix permise.
        upsert(&mut s, chan(VOC, 0, vec![allow(Permissions::USE_VAD)]));
        assert!(s.voice.vad_allowed());
        assert!(!s.voice_want(&audio).force_ptt);
        // Permissions inconnues (dérogations illisibles) : Discord tranche, rien n'est forcé.
        let mut unknown = chan(VOC, 0, vec![]);
        unknown.overwrites = None;
        upsert(&mut s, unknown);
        assert!(s.voice.vad_allowed());
        // Appel privé : toujours permis.
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: 77 });
        assert!(s.voice.vad_allowed() && !s.voice_want(&audio).force_ptt);
    }

    #[test]
    fn listen_only_follows_speak_and_suppress_but_not_the_server_mute() {
        use crate::state::audio_prefs::AudioPrefs;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert!(!s.voice.listen_only(ME) && !s.voice_want(&audio).listen_only);
        // SPEAK retiré : écoute seule, micro coupé.
        upsert(&mut s, chan(VOC, 0, vec![deny(Permissions::SPEAK)]));
        assert!(s.voice.listen_only(ME));
        let w = s.voice_want(&audio);
        assert!(w.listen_only && w.muted);
        // SPEAK rendu.
        upsert(&mut s, chan(VOC, 0, vec![]));
        assert!(!s.voice.listen_only(ME));
        // Muet du serveur : le micro est coupé mais reste ouvert (instantané).
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(VoiceState { mute: true, ..state(ME, VOC) }), session_id: None }));
        let w = s.voice_want(&audio);
        assert!(w.muted && !w.listen_only);
        // Auditeur de conférence.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(VoiceState { suppress: true, ..state(ME, VOC) }), session_id: None }));
        assert!(s.voice_want(&audio).listen_only);
        // Permissions inconnues : le micro reste ouvert.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC)), session_id: None }));
        let mut unknown = chan(VOC, 0, vec![]);
        unknown.overwrites = None;
        upsert(&mut s, unknown);
        assert!(!s.voice.listen_only(ME));
    }

    #[test]
    fn the_wanted_bitrate_is_the_rooms_clamped_or_64k_in_private_calls() {
        use crate::state::audio_prefs::AudioPrefs;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(s.voice_want(&audio).bitrate, 64_000, "débit inconnu");
        for (given, wanted) in [(96_000, 96_000), (1, 8_000), (384_000, 384_000), (900_000, 510_000)] {
            upsert(&mut s, VoiceChannel { bitrate: given, ..chan(VOC, 0, vec![]) });
            assert_eq!(s.voice_want(&audio).bitrate, wanted, "{given}");
        }
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: 77 });
        assert_eq!(s.voice_want(&audio).bitrate, 64_000, "appel privé");
    }

    #[test]
    fn orchestrator_want_follows_the_connection_and_expiry_rejoins() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        assert_eq!(s.voice_want(&audio).call, CallWant::Stop);
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(s.voice_want(&audio).call, CallWant::Wait);
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("v.example.invalid".into()), token: Secret::new("t".into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC)), session_id: Some("sess".into()) }));
        let CallWant::Open(t) = s.voice_want(&audio).call else { panic!("{:?}", s.voice_want(&audio).call) };
        assert_eq!((t.channel_id, t.user_id, t.endpoint, t.session_id), (VOC, ME, "v.example.invalid", "sess"));
        let w = s.voice_want(&audio);
        assert!(!w.muted && !w.deafened);
        s.apply(Event::Voice(VoiceEvent::Connected));
        assert_eq!(s.voice_want(&audio).call, CallWant::Keep);
        // Muet imposé par le serveur : le micro est coupé aussi.
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(VoiceState { mute: true, ..state(ME, VOC) }), session_id: None }));
        assert!(s.voice_want(&audio).muted);
        s.voice_set_deaf(true);
        let w = s.voice_want(&audio);
        assert!(w.muted && w.deafened);
        voice_cmds(&mut s);
        // Session expirée : nouvelle op 4 pour le même salon, en attente de Discord.
        s.apply(Event::Voice(VoiceEvent::Expired));
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
        assert_eq!(s.voice_want(&audio).call, CallWant::Wait);
        s.apply(Event::Voice(VoiceEvent::Codes(VoiceCodes { call: Some("1".into()), users: vec![] })));
        assert!(s.voice.codes.is_some());
        // Le chiffrement change (arrivée, départ, retour au transport seul) : ces codes ne valent plus.
        s.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::On)));
        assert_eq!((s.voice.e2ee, s.voice.codes.is_none()), (E2ee::On, true));
        s.apply(Event::Voice(VoiceEvent::Codes(VoiceCodes { call: Some("2".into()), users: vec![] })));
        s.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::Off)));
        assert_eq!((s.voice.e2ee, s.voice.codes.is_none()), (E2ee::Off, true));
        s.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::On)));
        s.apply(Event::Voice(VoiceEvent::Codes(VoiceCodes { call: Some("3".into()), users: vec![] })));
        s.voice_leave();
        assert!(s.voice.codes.is_none());
        assert_eq!(s.voice.e2ee, E2ee::Off, "plus dans l'appel : plus rien de chiffré");
    }

    /// Rejoint VOC, serveur et session connus, ouverture demandée (`Connecting`).
    fn connecting(s: &mut Store, token: &str) {
        assert_eq!(s.voice_join(VOC), Ok(()));
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("v.example.invalid".into()), token: Secret::new(token.into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC)), session_id: Some("sess".into()) }));
        assert!(matches!(s.voice.conn, VoiceConnState::Connecting { .. }));
        voice_cmds(s);
    }

    /// Une coupure en cours de reprise ne ferme ni ne rouvre l'appel : `conn`
    /// reste `Connected` (un retour à `Connecting` le rouvrirait), seul le drapeau
    /// d'affichage change, et la latence d'avant la coupure ne s'affiche plus.
    #[test]
    fn a_cut_in_progress_keeps_the_call_open_and_only_flags_the_link() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Connected));
        s.apply(Event::Voice(VoiceEvent::Ping(31)));
        assert!(!s.voice.link_down);
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        assert!(s.voice.link_down);
        assert!(matches!(s.voice.conn, VoiceConnState::Connected { ping_ms: None }), "l'ancienne latence est oubliée");
        assert_eq!(s.voice_want(&audio).call, CallWant::Keep, "la tâche d'appel n'est pas rouverte");
        s.apply(Event::Voice(VoiceEvent::Resumed));
        assert!(!s.voice.link_down);
        // Nouvelle session après une coupure : « connecté » de nouveau.
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        s.apply(Event::Voice(VoiceEvent::Connected));
        assert!(!s.voice.link_down);
        // Un arrêt définitif efface le drapeau avec le reste.
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        s.apply(Event::Voice(VoiceEvent::Failed("x".into())));
        assert!(!s.voice.link_down);
        // Hors connexion établie, une coupure n'allume rien.
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        assert!(!s.voice.link_down);
    }

    /// 4014 ou 4022 avant ou après l'op 4 : le jeton ne vaut plus, la tâche ne
    /// repart pas avec lui (avant : relance immédiate en boucle).
    #[test]
    fn a_closed_connection_forgets_its_token_until_a_new_server_arrives() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        let audio = AudioPrefs::default();
        for connected in [false, true] {
            let mut s = store(vec![]);
            connecting(&mut s, "ancien");
            if connected {
                s.apply(Event::Voice(VoiceEvent::Connected));
            }
            s.apply(Event::Voice(VoiceEvent::Closed));
            assert_eq!(s.voice.conn, VoiceConnState::Joining, "connecté : {connected}");
            assert_eq!(s.voice_want(&audio).call, CallWant::Wait);
            // Un VOICE_STATE_UPDATE à moi, même salon : toujours en attente.
            s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC)), session_id: Some("sess".into()) }));
            assert_eq!(s.voice.conn, VoiceConnState::Joining);
            assert_eq!(s.voice_want(&audio).call, CallWant::Wait);
            // Le serveur suivant ouvre avec le jeton neuf.
            s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("w.example.invalid".into()), token: Secret::new("neuf".into()) }));
            let CallWant::Open(t) = s.voice_want(&audio).call else { panic!("{:?}", s.voice_want(&audio).call) };
            assert_eq!((t.endpoint, t.token.expose()), ("w.example.invalid", "neuf"));
        }
    }

    /// Serveur vocal retiré (point d'accès nul) : attente plus longue que celle de l'op 4.
    #[test]
    fn a_withdrawn_voice_server_waits_longer_than_an_op4_answer() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        let audio = AudioPrefs::default();
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: None, token: Secret::new(String::new()) }));
        assert_eq!(s.voice_want(&audio).call, CallWant::WaitServer);
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("w.example.invalid".into()), token: Secret::new("neuf".into()) }));
        assert!(matches!(s.voice_want(&audio).call, CallWant::Open(_)));
        assert!(!s.voice.awaiting_server);
        // Rejoindre ensuite un salon : l'attente ordinaire.
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: None, token: Secret::new(String::new()) }));
        s.voice_leave();
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(s.voice_want(&audio).call, CallWant::Wait);
    }

    /// Nouvelle session (READY) pendant un appel : le salon est rejoint, une
    /// seule op 4 part, et pas plus de [`AUTO_REJOIN_MAX`] fois par fenêtre.
    #[test]
    fn a_new_session_rejoins_the_call_it_erased() {
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Connected));
        let ready = |s: &mut Store| {
            s.apply(Event::Voice(VoiceEvent::Reset));
            s.apply(Event::Voice(VoiceEvent::Guild { guild_id: G, channels: vec![chan(VOC, 0, vec![])], states: vec![state(BOB, VOC)] }));
            assert_eq!(s.voice.me, None, "avant la fin du READY, rien n'est rejoint");
            s.apply(Event::Voice(VoiceEvent::Settled));
        };
        ready(&mut s);
        assert_eq!(s.voice.me, Some(MyVoice { guild_id: Some(G), channel_id: VOC }));
        assert_eq!(s.voice.conn, VoiceConnState::Joining);
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
        // Un Settled sans nouvelle session ne renvoie rien.
        s.apply(Event::Voice(VoiceEvent::Settled));
        assert!(voice_cmds(&mut s).is_empty());
        // Trois en tout dans la fenêtre, puis le message de boucle.
        for _ in 1..AUTO_REJOIN_MAX {
            ready(&mut s);
            assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: Some(G), channel_id: VOC }]);
        }
        ready(&mut s);
        assert!(voice_cmds(&mut s).is_empty(), "pas de boucle d'op 4");
        assert!(matches!(s.voice.conn, VoiceConnState::Failed(_)));
    }

    /// Hors de tout appel, un READY ne rejoint rien ; salon disparu : un message ;
    /// appel privé : rejoint sans pouvoir vérifier.
    #[test]
    fn a_new_session_outside_a_call_joins_nothing_and_a_vanished_channel_is_reported() {
        let mut idle = store(vec![]);
        idle.apply(Event::Voice(VoiceEvent::Reset));
        idle.apply(Event::Voice(VoiceEvent::Settled));
        assert!(idle.voice.me.is_none() && voice_cmds(&mut idle).is_empty());
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Reset));
        s.apply(Event::Voice(VoiceEvent::Guild { guild_id: G, channels: vec![chan(SMALL, 0, vec![])], states: vec![] }));
        s.apply(Event::Voice(VoiceEvent::Settled));
        assert!(voice_cmds(&mut s).is_empty());
        assert!(matches!(&s.voice.conn, VoiceConnState::Failed(m) if !m.is_empty()));
        s.voice_leave();
        voice_cmds(&mut s);
        s.voice_join_call(77);
        voice_cmds(&mut s);
        s.apply(Event::Voice(VoiceEvent::Reset));
        s.apply(Event::Voice(VoiceEvent::Settled));
        assert_eq!(voice_cmds(&mut s), vec![VoiceCmd::Join { guild_id: None, channel_id: 77 }]);
    }

    fn update(s: &mut Store, st: Option<VoiceState>, session: Option<&str>) {
        let guild_id = st.as_ref().map_or(Some(G), |x| x.guild_id);
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id, user_id: ME, state: st, session_id: session.map(Into::into) }));
    }

    /// Mon compte en appel sur un téléphone, rien ici : ce n'est pas mon appel.
    #[test]
    fn a_state_of_mine_from_another_device_opens_nothing_here() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        let mut s = store(vec![]);
        update(&mut s, Some(state(ME, VOC)), Some("telephone"));
        assert_eq!((s.voice.me, &s.voice.conn), (None, &VoiceConnState::Idle));
        assert!(voice_cmds(&mut s).is_empty(), "aucune op 4");
        assert_eq!(s.voice.elsewhere, Some(MyVoice { guild_id: Some(G), channel_id: VOC }));
        assert!(s.voice.members(VOC).any(|m| m.user_id == ME), "la liste du salon me montre");
        assert_eq!(s.voice_want(&AudioPrefs::default()).call, CallWant::Stop);
        // Un appel privé de l'autre appareil : pareil.
        update(&mut s, Some(VoiceState { user_id: ME, guild_id: None, channel_id: 9001, ..Default::default() }), Some("telephone"));
        assert_eq!((s.voice.me, s.voice.elsewhere), (None, Some(MyVoice { guild_id: None, channel_id: 9001 })));
        assert!(voice_cmds(&mut s).is_empty());
        // Il raccroche : plus ailleurs.
        update(&mut s, None, None);
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: None, session_id: None }));
        assert_eq!(s.voice.elsewhere, None);
        assert!(s.voice.members(VOC).all(|m| m.user_id != ME));
        // Rejoindre ici efface l'autre appareil des yeux.
        update(&mut s, Some(state(ME, SMALL)), Some("telephone"));
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(s.voice.elsewhere, None);
    }

    /// Un autre appareil prend l'appel : coupé sans op 4, avis, rien ne reprend.
    #[test]
    fn an_other_device_taking_over_the_call_cuts_it_without_an_op4() {
        use crate::state::audio_prefs::AudioPrefs;
        use crate::state::voice_link::CallWant;
        for (taken_in, label) in [(VOC, "même salon"), (SMALL, "autre salon")] {
            let mut s = store(vec![]);
            connecting(&mut s, "t");
            s.apply(Event::Voice(VoiceEvent::Connected));
            update(&mut s, Some(state(ME, taken_in)), Some("b"));
            assert_eq!((s.voice.me, &s.voice.conn), (None, &VoiceConnState::Idle), "{label}");
            assert!(voice_cmds(&mut s).is_empty(), "{label} : aucune op 4");
            assert_eq!(s.voice.take_notice(), Some(VoiceNotice::TakenOver), "{label}");
            assert_eq!(s.voice.take_notice(), None, "une seule fois");
            assert_eq!(s.voice.elsewhere, Some(MyVoice { guild_id: Some(G), channel_id: taken_in }), "{label}");
            assert_eq!(s.voice_want(&AudioPrefs::default()).call, CallWant::Stop, "{label}");
            // La fermeture de l'ancienne connexion, annoncée après coup : rien ne repart.
            s.apply(Event::Voice(VoiceEvent::Expired));
            s.apply(Event::Voice(VoiceEvent::Closed));
            assert!(voice_cmds(&mut s).is_empty(), "{label} : Expired sans effet");
            assert_eq!(s.voice.me, None);
        }
    }

    /// Réglages du tableau de sons : favoris bornés et sans doublon, sons coupés par personne
    /// (la voix coupée pour moi coupe aussi ses sons), volume du tableau appliqué à celui de l'émetteur.
    #[test]
    fn soundboard_prefs_filter_and_scale_received_sounds() {
        let mut p = VoicePrefs::default();
        assert!(p.hears_sounds_of(5));
        assert_eq!(p.sound_gain(0.8), 0.8);
        p.set_sounds_muted(5, true);
        assert!(!p.hears_sounds_of(5) && p.hears_sounds_of(6));
        p.set_sounds_muted(5, false);
        p.set_user(6, UserVoice { volume: 100, muted: true });
        assert!(!p.hears_sounds_of(6), "voix muette : sons coupés aussi");
        p.sound_volume = 50;
        assert_eq!(p.sound_gain(0.8), 0.4);
        assert_eq!(p.sound_gain(3.0), 0.5, "le volume de l'émetteur est borné à 1");
        p.sound_volume = 0;
        assert_eq!(p.sound_gain(1.0), 0.0);
        for i in 0..(MAX_FAVORITE_SOUNDS as u64 + 5) {
            p.set_favorite_sound(i, true);
        }
        p.set_favorite_sound(MAX_FAVORITE_SOUNDS as u64 + 4, true);
        assert_eq!(p.favorite_sounds.len(), MAX_FAVORITE_SOUNDS);
        assert!(!p.is_favorite_sound(0) && p.is_favorite_sound(MAX_FAVORITE_SOUNDS as u64 + 4));
        p.set_favorite_sound(MAX_FAVORITE_SOUNDS as u64 + 4, false);
        assert!(!p.is_favorite_sound(MAX_FAVORITE_SOUNDS as u64 + 4));
    }

    /// Discord ferme d'abord la connexion vocale (4014), puis donne l'état de l'autre
    /// appareil : `Joining` avec la session retenue, c'est aussi une prise de relais.
    #[test]
    fn an_other_device_state_after_the_close_is_a_takeover() {
        for (taken_in, label) in [(VOC, "même salon"), (SMALL, "autre salon")] {
            let mut s = store(vec![]);
            connecting(&mut s, "t");
            s.apply(Event::Voice(VoiceEvent::Connected));
            s.apply(Event::Voice(VoiceEvent::Closed));
            assert_eq!(s.voice.conn, VoiceConnState::Joining, "{label}");
            update(&mut s, Some(state(ME, taken_in)), Some("b"));
            assert_eq!((s.voice.me, &s.voice.conn), (None, &VoiceConnState::Idle), "{label}");
            assert!(voice_cmds(&mut s).is_empty(), "{label} : aucune op 4");
            assert_eq!(s.voice.take_notice(), Some(VoiceNotice::TakenOver), "{label}");
        }
    }

    /// Appel en échec affiché : l'état d'un autre salon, venu d'un autre appareil,
    /// ne ramène ni le panneau ni l'attente d'un serveur.
    #[test]
    fn a_failed_call_ignores_a_state_from_another_channel() {
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Failed("x".into())));
        update(&mut s, Some(state(ME, SMALL)), Some("b"));
        assert_eq!(s.voice.me, Some(MyVoice { guild_id: Some(G), channel_id: VOC }));
        assert!(matches!(s.voice.conn, VoiceConnState::Failed(_)));
        assert_eq!(s.voice.elsewhere, Some(MyVoice { guild_id: Some(G), channel_id: SMALL }));
        assert!(voice_cmds(&mut s).is_empty());
    }

    /// Op 4 partie vers un salon : l'état d'un autre salon n'est pas le mien.
    #[test]
    fn while_joining_a_state_in_another_channel_is_not_mine() {
        let mut s = store(vec![]);
        assert_eq!(s.voice_join(VOC), Ok(()));
        voice_cmds(&mut s);
        update(&mut s, Some(state(ME, SMALL)), Some("telephone"));
        assert_eq!((s.voice.me, &s.voice.conn), (Some(MyVoice { guild_id: Some(G), channel_id: VOC }), &VoiceConnState::Joining));
        assert!(voice_cmds(&mut s).is_empty());
        // Dans le salon demandé : la confirmation de mon op 4.
        update(&mut s, Some(state(ME, VOC)), Some("sess"));
        assert_eq!(s.voice.session_id(), Some("sess"));
    }

    /// Même session, autre salon, appel établi : déplacement, pas une prise de relais.
    #[test]
    fn the_same_session_in_another_channel_is_a_move() {
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        update(&mut s, Some(state(ME, SMALL)), Some("sess"));
        assert_eq!(s.voice.me, Some(MyVoice { guild_id: Some(G), channel_id: SMALL }));
        assert_eq!(s.voice.take_notice(), None);
        assert_eq!(s.voice.elsewhere, None);
    }

    #[test]
    fn user_prefs_drop_defaults_and_stay_bounded() {
        let mut p = VoicePrefs::default();
        p.set_user(5, UserVoice { volume: 150, muted: false });
        p.set_user(6, UserVoice { volume: 900, muted: true });
        assert_eq!(p.user(6).volume, 200);
        p.set_user(5, UserVoice::default());
        assert!(!p.users.contains_key(&5));
        for i in 0..(MAX_USER_PREFS as u64 + 10) {
            p.set_user(1000 + i, UserVoice { volume: 50, muted: false });
        }
        assert_eq!(p.users.len(), MAX_USER_PREFS);
        assert_eq!(clamp_volume(f32::NAN), 1.0);
        assert_eq!(clamp_volume(3.0), 2.0);
    }

    #[test]
    fn volume_curve_follows_decibels() {
        assert_eq!(volume_gain(0), 0.0);
        assert_eq!(volume_gain(100), 1.0);
        assert!((volume_gain(200) - 1.995).abs() < 0.001);
        assert!((volume_gain(50) - 0.0562).abs() < 0.0001);
        assert_eq!(volume_gain(u16::MAX), volume_gain(200));
        let mut prev = 0.0;
        for p in 1..=200 {
            let g = volume_gain(p);
            assert!(g > prev && g <= 2.0, "{p}");
            prev = g;
        }
    }

    #[test]
    fn the_ping_history_keeps_the_last_60_and_averages() {
        let mut h = PingHistory::default();
        assert_eq!((h.last(), h.average()), (None, None));
        assert_eq!(PING_SAMPLES, 60);
        for ms in 1..=61u32 {
            h.push(ms);
        }
        assert_eq!(h.samples().len(), PING_SAMPLES);
        assert_eq!((h.samples()[0], h.last()), (2, Some(61)), "les plus anciennes sortent");
        // 2 + … + 61 = 1 890, sur 60 mesures : 31,5, arrondi à 32.
        assert_eq!(h.average(), Some(32));
        h.push(70_000);
        assert_eq!(h.last(), Some(u16::MAX), "borné");
        h.clear();
        assert!(h.samples().is_empty());
    }

    /// Hôte du serveur vocal : sans protocole, chemin ni port ; gardé après la connexion, oublié à la sortie.
    #[test]
    fn the_voice_host_is_kept_for_the_details_bubble() {
        assert_eq!(host_of("c-ams-1234.example.invalid:443"), "c-ams-1234.example.invalid");
        assert_eq!(host_of("wss://v.example.invalid:2096/?v=8"), "v.example.invalid");
        assert_eq!(host_of("v.example.invalid"), "v.example.invalid");
        let mut s = store(vec![]);
        connecting(&mut s, "t");
        assert_eq!(s.voice.host.as_deref(), Some("v.example.invalid"));
        s.apply(Event::Voice(VoiceEvent::Connected));
        assert_eq!(s.voice.host.as_deref(), Some("v.example.invalid"), "gardé une fois connecté");
        s.voice_leave();
        assert_eq!(s.voice.host, None);
    }

    /// « Micro silencieux » : levé par l'événement, effacé au retour du son et à la sortie ; sans appel, ignoré.
    #[test]
    fn the_silent_mic_banner_follows_the_event() {
        let mut s = store(vec![]);
        s.apply(Event::Voice(VoiceEvent::MicSilent(true)));
        assert!(!s.voice.mic_silent, "hors appel : ignoré");
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Connected));
        s.apply(Event::Voice(VoiceEvent::MicSilent(true)));
        assert!(s.voice.mic_silent);
        s.apply(Event::Voice(VoiceEvent::MicSilent(false)));
        assert!(!s.voice.mic_silent);
        s.apply(Event::Voice(VoiceEvent::MicSilent(true)));
        s.voice_leave();
        assert!(!s.voice.mic_silent, "quitter l'appel efface le bandeau");
    }

    /// Les étapes sont de l'affichage seul : `conn` ne change pas, et les
    /// mesures de latence repartent de zéro à chaque connexion neuve.
    #[test]
    fn steps_follow_the_connection_and_pings_start_again() {
        let mut s = store(vec![]);
        assert_eq!(s.voice.conn_step(), None);
        assert_eq!(s.voice_join(VOC), Ok(()));
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Gateway));
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: None, token: Secret::new("t".into()) }));
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Server), "serveur vocal réattribué");
        connecting_again(&mut s);
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Signaling), "avant toute étape reçue");
        s.apply(Event::Voice(VoiceEvent::Step(Some(ConnStep::Network(3)))));
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Network(3)));
        s.apply(Event::Voice(VoiceEvent::Step(Some(ConnStep::Devices))));
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Network(3)), "les périphériques ne se disent qu'une fois connecté");
        s.apply(Event::Voice(VoiceEvent::Connected));
        assert_eq!(s.voice.conn_step(), None);
        s.apply(Event::Voice(VoiceEvent::Step(Some(ConnStep::Devices))));
        assert_eq!(s.voice.conn_step(), Some(ConnStep::Devices));
        s.apply(Event::Voice(VoiceEvent::Step(None)));
        assert_eq!(s.voice.conn_step(), None);
        // Une reprise rejoue les étapes de la connexion : l'affichage les ignore.
        s.apply(Event::Voice(VoiceEvent::Step(Some(ConnStep::Signaling))));
        assert_eq!(s.voice.conn_step(), None);
        for ms in [10, 20] {
            s.apply(Event::Voice(VoiceEvent::Ping(ms)));
        }
        assert_eq!(s.voice.pings.samples(), &[10, 20]);
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        assert!(s.voice.pings.samples().is_empty(), "coupure : la courbe repart");
        s.apply(Event::Voice(VoiceEvent::Resumed));
        s.apply(Event::Voice(VoiceEvent::Ping(30)));
        // Connexion neuve (`Connecting`) : vidée aussi.
        s.apply(Event::Voice(VoiceEvent::Closed));
        connecting_again(&mut s);
        assert!(s.voice.pings.samples().is_empty());
        s.voice_leave();
        assert_eq!(s.voice.conn_step(), None);
    }

    /// La perte de paquets de mon son vient des rapports du serveur, repart à zéro
    /// à chaque coupure et à chaque connexion neuve, et n'existe qu'en appel connecté.
    #[test]
    fn the_audio_loss_follows_the_reports() {
        let mut s = store(vec![]);
        s.apply(Event::Voice(VoiceEvent::AudioLoss(5)));
        assert_eq!(s.voice.audio_loss, None, "hors appel : ignoré");
        connecting(&mut s, "t");
        s.apply(Event::Voice(VoiceEvent::Connected));
        assert_eq!(s.voice.audio_loss, None, "aucun rapport reçu");
        s.apply(Event::Voice(VoiceEvent::AudioLoss(0)));
        assert_eq!(s.voice.audio_loss, Some(0));
        s.apply(Event::Voice(VoiceEvent::AudioLoss(25)));
        assert_eq!(s.voice.audio_loss, Some(25));
        s.apply(Event::Voice(VoiceEvent::Reconnecting));
        assert_eq!(s.voice.audio_loss, None, "coupure : repart de zéro");
        s.apply(Event::Voice(VoiceEvent::Resumed));
        s.apply(Event::Voice(VoiceEvent::AudioLoss(7)));
        s.voice_leave();
        assert_eq!(s.voice.audio_loss, None);
    }

    /// Aperçu d'un direct : une seule requête en vol, gardée 5 min par clé ;
    /// rien pour un appel privé, un salon sans CONNECT, ni hors ligne.
    #[test]
    fn a_stream_preview_is_asked_once_per_five_minutes() {
        use crate::state::stream::{stream_key, StreamEvent, PREVIEW_KEEP_MS};
        let asked = |s: &mut Store| s.take_commands().into_iter().filter(|c| matches!(c, Cmd::Stream(_))).count();
        let mut s = store(vec![]);
        let key = stream_key(Some(G), VOC, BOB);
        assert!(s.stream_preview_ask(&key));
        assert!(!s.stream_preview_ask(&key), "demande déjà en vol");
        assert!(!s.stream_preview_ask(&stream_key(Some(G), SMALL, BOB)), "une autre demande attend la réponse");
        assert_eq!(asked(&mut s), 1);
        assert!(s.stream.preview_waiting(&key));
        let url = format!("https://cdn.discordapp.com/streams/{key}/0123456789abcdef0123456789abcdef");
        s.apply(Event::Stream(StreamEvent::Preview { key: key.clone(), url: Some(url.clone()) }));
        assert_eq!((s.stream.preview(&key), s.stream.preview_waiting(&key)), (Some(url.as_str()), false));
        assert!(!s.stream_preview_ask(&key), "gardée 5 min");
        assert_eq!(asked(&mut s), 0);
        // Cinq minutes plus tard, la demande repart (l'image d'avant reste montrée en attendant).
        let later = s.now() + PREVIEW_KEEP_MS + 1;
        assert!(s.stream.want_preview(&key, later));
        assert_eq!(s.stream.preview(&key), Some(url.as_str()));
        // Appel privé, salon fermé aux connexions, clé illisible : rien ne part.
        let mut s = store(vec![]);
        assert!(!s.stream_preview_ask(&stream_key(None, VOC, BOB)));
        assert!(!s.stream_preview_ask(&stream_key(Some(G), LOCKED, BOB)));
        assert!(!s.stream_preview_ask("n'importe quoi"));
        // Sans compte chargé (ou avec l'historique hors ligne affiché), rien ne part non plus.
        let mut s = store(vec![]);
        s.me = None;
        assert!(!s.stream_preview_possible(&key) && !s.stream_preview_ask(&key));
        assert_eq!(asked(&mut s), 0);
    }

    /// Nouveau serveur vocal pour l'appel en cours (après une fermeture).
    fn connecting_again(s: &mut Store) {
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("v2.example.invalid".into()), token: Secret::new("t2".into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC)), session_id: Some("sess2".into()) }));
        assert!(matches!(s.voice.conn, VoiceConnState::Connecting { .. }));
    }
}
