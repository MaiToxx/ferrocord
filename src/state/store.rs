//! État non visuel de l'application : serveurs, MP, cache de messages,
//! non-lus, mentions, permissions, sélection. Les commandes à envoyer au
//! réseau sont accumulées dans une file que l'interface vide (`take_commands`).

use super::event::{Cmd, Event, HISTORY_PAGE};
use crate::i18n::Lang;
use super::model::{ChannelKind, Dm, Guild, Message, User};
use super::notice::{Notice, Problem, Status};
use super::perms::{base_permissions, with_base, Permissions, Verdict};
use super::usersettings::notif::unread_summary;

/// Réactions, réponses, transferts, épingles, modification, suppression (lots T5/T6).
pub mod social;
/// Envoi de fichiers (lot T8).
mod upload;
/// Taille en mémoire d'un message (lot L81).
mod bytes;
/// MP du compte système de Discord : lecture seule (lot « messages »).
pub mod official;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

// Relations et accusés de lecture : module enfant pour tenir les non-lus
// par les fonctions privées du magasin.
#[path = "store_relations.rs"]
mod relations_glue;
// Fils et forums (lot T10) : module enfant, pour les permissions et les non-lus.
#[path = "store_threads.rs"]
mod threads_glue;
// Recherche et saut vers un message (lot T12) : module enfant, pour la
// fenêtre de l'historique et le rendu des messages.
#[path = "store_search.rs"]
mod search_glue;
pub use search_glue::Jump;
// Commandes et composants des applications (lot T11).
#[path = "store_interactions.rs"]
mod interactions_glue;
pub use interactions_glue::CommandRef;
// Sondages, messages système, annonces, invitations (lot T13).
#[path = "store_polls.rs"]
mod polls_glue;
// Activité de jeu et ma présence (lot C3).
#[path = "store_activity.rs"]
mod activity_glue;
// Historique hors ligne affiché avant READY (lot H).
/// Lot FF : mentions de salon et de rôle, limite d'âge.
#[path = "store_ff.rs"]
mod ff_glue;
pub use ff_glue::Sensitive;
#[path = "store_offline.rs"]
mod offline_glue;
// Journal des messages supprimés et modifiés (plugin, lot E1).
#[path = "store_journal.rs"]
mod journal_glue;
// MP non lus en haut du rail des serveurs.
#[path = "store_rail.rs"]
mod rail_glue;
pub use rail_glue::RAIL_DMS_MAX;
// Traduction affichée sous un message (plugin, lot E3).
#[path = "store_translate.rs"]
mod translate_glue;

/// Messages gardés en mémoire par salon.
pub const MAX_CACHED_MESSAGES: usize = 500;
/// Nombre de salons dont l'historique reste en mémoire.
pub const MAX_CACHED_CHANNELS: usize = 20;
/// Octets de messages gardés au plus par salon ([`Message::heap_bytes`]) : un
/// salon de robots ou de longs messages ne tient pas des dizaines de Mo.
pub const MAX_CHAN_BYTES: usize = 4 << 20;
/// Octets de messages gardés au plus par tous les salons ensemble : les
/// salons les moins récemment consultés partent d'abord.
pub const MAX_CACHED_BYTES: usize = 24 << 20;
/// Serveurs dont le dernier salon consulté est retenu, au plus.
pub const MAX_LAST_IN_GUILD: usize = 1024;

/// Écart d'horloge avec Discord jugé absurde au-delà (ms) : un jour.
const CLOCK_OFFSET_MAX: u64 = 86_400_000;
/// Variation d'écart ignorée (ms) : l'en-tête `Date` est à la seconde près.
const CLOCK_OFFSET_STEP: u64 = 2_000;
/// Un refus d'envoi (403) moins de 5 min après la fin d'une exclusion est
/// encore attribué à l'exclusion.
const RECENT_TIMEOUT: i64 = 5 * 60_000;

/// Messages en direct comptés au plus pendant que la fenêtre est remontée
/// (au-delà, le compteur du bouton ne grandit plus).
const MAX_MISSED: usize = 10_000;

/// Version du cache d'un salon. Tirée d'un compteur commun à tout le
/// processus, strictement croissant et jamais réutilisé : un salon vidé puis
/// recréé (READY, éviction, reconnexion) ne retrouve jamais une version déjà
/// vue par l'interface, même si plusieurs événements passent sans image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rev(u64);

impl Rev {
    fn next() -> Rev {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Rev(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn bump(&mut self) {
        *self = Rev::next();
    }
}

impl Default for Rev {
    fn default() -> Self {
        Rev::next()
    }
}

/// Vrai pour les événements après lesquels une ligne « non-lus » est écrite dans le
/// journal : les réglages de serveurs du READY (après les drapeaux du compte) et
/// NOTIFICATION_SETTINGS_UPDATE. Rien sur USER_GUILD_SETTINGS_UPDATE.
fn logs_unread_summary(e: &super::usersettings::AccountEvent) -> bool {
    use super::usersettings::AccountEvent as A;
    matches!(e, A::GuildSettings { .. } | A::NotificationFlags { from_ready: false, .. })
}

/// Événements qui ne touchent ni les serveurs, ni leurs emojis, rôles ou salons, ni le profil : les plus
/// fréquents (messages, frappe, réactions, voix, historique) ne font pas refaire l'empreinte du sélecteur.
fn leaves_picker_alone(ev: &Event) -> bool {
    match ev {
        Event::Social(s) => !matches!(s, super::social::SocialEvent::GuildEmojis { .. }),
        Event::MessageCreate(_)
        | Event::MessageUpdate { .. }
        | Event::MessageDelete { .. }
        | Event::MessageMedia { .. }
        | Event::History { .. }
        | Event::HistoryAfter { .. }
        | Event::HistoryError { .. }
        | Event::HistoryCancelled { .. }
        | Event::SendError { .. }
        | Event::SendUnconfirmed { .. }
        | Event::SendConfirmed { .. }
        | Event::TypingStart { .. }
        | Event::MemberList(_)
        | Event::Voice(_)
        | Event::Calls(_)
        | Event::Upload(_)
        | Event::Search(_)
        | Event::GuildProfile(_)
        | Event::Inbox(_)
        | Event::Polls(_)
        | Event::Interactions(_)
        | Event::Stage(_) => true,
        _ => false,
    }
}

#[derive(Default)]
pub struct ChanState {
    pub msgs: VecDeque<Message>,
    pub loaded: bool,
    /// Dernière page (sans `before`) demandée : premier chargement ou retour au présent.
    pub loading: bool,
    pub more: bool,
    /// Échec du premier chargement ou d'une page plus ancienne (affiché en haut).
    pub error: Option<Problem>,
    /// Échec d'une page plus récente ou du retour au présent (affiché en bas).
    pub error_newer: Option<Problem>,
    pub last_view: Option<Instant>,
    /// Texte d'origine des messages (de la fenêtre et de `live`) dont le
    /// rendu dépend de la langue ou de l'horloge (heure `<t:…>`, mention
    /// rendue par un mot traduit, message système) : seuls ceux-là sont
    /// refaits, une fois, quand l'une ou l'autre change.
    pub stamped: HashMap<u64, String>,
    /// Historique non demandé faute de READ_MESSAGE_HISTORY : seuls les
    /// messages arrivés depuis l'ouverture sont affichés.
    pub history_denied: bool,
    /// Change à chaque modification de `msgs` (ajout, retrait, texte refait) :
    /// l'interface ne revoit ses hauteurs de messages que lorsqu'il change.
    pub rev: Rev,
    /// Les messages les plus récents ne sont plus en mémoire (fenêtre remontée
    /// loin dans l'historique) : ils sont rechargés en redescendant.
    pub newer: bool,
    /// Page plus ancienne demandée : `before` envoyé (le premier message d'alors).
    asked_older: Option<u64>,
    /// Page plus récente demandée : `after` envoyé (le dernier message d'alors).
    asked_newer: Option<u64>,
    /// Messages arrivés en direct pendant que `newer` est vrai, sans les
    /// miens ni les doublons ; un message supprimé en sort.
    missed: HashSet<u64>,
    /// Les derniers de ces messages, rendus au retour au présent (au plus une page).
    live: VecDeque<Message>,
    /// Octets tenus par `msgs` et `live` ([`Message::heap_bytes`]) : relevés
    /// à l'entrée et à la sortie de chaque message, jamais à l'image.
    bytes: usize,
    /// Premier message arrivé pendant l'absence, à l'ouverture du salon :
    /// la ligne « Nouveaux messages » le précède. Oublié quand on change de salon.
    pub new_marker: Option<u64>,
    /// (premier, dernier) message affiché, donné par l'interface : jamais évincés.
    viewing: Option<(u64, u64)>,
    /// Page autour d'un message demandée (saut, lot T12) : `around` envoyé.
    asked_around: Option<u64>,
    /// Une dernière page partie avant le saut est périmée : ignorée à son arrivée.
    skip_present: bool,
    /// Messages venus de l'historique hors ligne (ou d'avant READY) : affichés
    /// mais à recharger ; la dernière page les remplace (lot H).
    pub offline: bool,
    /// Ce que le direct a fait au salon depuis la demande de la dernière page
    /// (créations, suppressions, modifications) : la page, produite avant,
    /// ne doit ni le défaire ni le ressusciter. Ouvert à la demande, fermé à
    /// l'arrivée de la page.
    since_ask: Option<Pending>,
}

/// Plus de notes que cela : le journal ne répond plus de rien, la page est
/// gardée et redemandée une fois.
const MAX_PENDING_NOTES: usize = 1024;
/// Messages créés gardés dans le journal (les plus récents du direct).
const MAX_PENDING_CREATED: usize = 16;

/// Une modification notée pendant une demande.
struct PendingEdit {
    /// Texte rendu, et texte d'origine si le rendu en dépend (`stamped`).
    content: String,
    raw: Option<String>,
    at: i64,
}

/// Journal des changements du direct pendant une demande de dernière page.
/// Idée reprise de Serein (réconciliation d'une page avec les mutations
/// arrivées pendant sa requête) ; le modèle est celui du magasin : une fenêtre
/// triée, pas une table d'identifiants.
#[derive(Default)]
pub(super) struct Pending {
    created: Vec<(Message, Option<String>)>,
    deleted: HashSet<u64>,
    edits: HashMap<u64, PendingEdit>,
    notes: usize,
    /// Une note a été refusée : la page ne peut pas être réconciliée sûrement.
    overflow: bool,
    /// Demande refaite après un dépassement : pas de troisième tour.
    retry: bool,
    /// Ouvert pour une page autour d'un message ou plus ancienne (pas pour la
    /// dernière) : fermé à l'arrivée ou à l'échec de cette page.
    own_page: bool,
}

impl Pending {
    fn note(&mut self) -> bool {
        self.notes += 1;
        if self.notes > MAX_PENDING_NOTES {
            self.overflow = true;
        }
        !self.overflow
    }

    fn created(&mut self, m: Message, raw: Option<String>) {
        if self.created.iter().any(|(c, _)| c.id == m.id) || !self.note() {
            return;
        }
        if self.created.len() >= MAX_PENDING_CREATED {
            self.overflow = true;
            return;
        }
        self.created.push((m, raw));
    }

    fn deleted(&mut self, id: u64) {
        self.created.retain(|(m, _)| m.id != id);
        self.edits.remove(&id);
        if self.note() {
            self.deleted.insert(id);
        }
    }

    fn edited(&mut self, id: u64, e: PendingEdit) {
        if self.edits.get(&id).is_some_and(|old| old.at > e.at) || !self.note() {
            return;
        }
        if let Some((m, raw)) = self.created.iter_mut().find(|(m, _)| m.id == id) {
            m.content.clone_from(&e.content);
            m.edited = true;
            m.meta.edited_at = e.at;
            raw.clone_from(&e.raw);
        }
        self.edits.insert(id, e);
    }

    /// Met la page à jour de ce que le direct a fait pendant sa requête :
    /// retire les messages supprimés, applique les modifications plus récentes
    /// que celles de la page, et (`present`) ajoute les messages créés après
    /// le dernier de la page.
    fn reconcile(&self, page: &mut Vec<Message>, raws: &mut Vec<(u64, String)>, present: bool) {
        page.retain(|m| !self.deleted.contains(&m.id));
        raws.retain(|(id, _)| !self.deleted.contains(id));
        for m in page.iter_mut() {
            let Some(e) = self.edits.get(&m.id).filter(|e| e.at > m.meta.edited_at) else { continue };
            // Texte brut sans message en mémoire : il ne remplace pas la phrase d'un message système.
            if e.raw.is_none() && m.system.is_some() {
                continue;
            }
            m.content.clone_from(&e.content);
            m.edited = true;
            m.meta.edited_at = e.at;
            raws.retain(|(id, _)| *id != m.id);
            if let Some(raw) = &e.raw {
                raws.push((m.id, raw.clone()));
            }
        }
        if present {
            let last = page.last().map_or(0, |m| m.id);
            let mut fresh: Vec<&(Message, Option<String>)> = self.created.iter().filter(|(m, _)| m.id > last).collect();
            fresh.sort_by_key(|(m, _)| m.id);
            for (m, raw) in fresh {
                if let Some(raw) = raw {
                    raws.push((m.id, raw.clone()));
                }
                page.push(m.clone());
            }
        }
    }
}

/// Côté de la liste où une page d'historique manque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// En haut : premier chargement ou page plus ancienne.
    Top,
    /// En bas : page plus récente ou retour au présent.
    Bottom,
}

impl ChanState {
    /// Ouvre un journal pour une page autour d'un message ou plus ancienne,
    /// sauf s'il y en a déjà un (celui d'une dernière page en route reste).
    pub(super) fn open_own_journal(&mut self) {
        if self.since_ask.is_none() {
            self.since_ask = Some(Pending { own_page: true, ..Pending::default() });
        }
    }

    /// Ferme le journal ouvert pour une page autour ou plus ancienne ; celui
    /// d'une dernière page en route n'est pas touché.
    pub(super) fn close_own_journal(&mut self) -> Option<Pending> {
        self.since_ask.take_if(|p| p.own_page)
    }

    /// Termine la demande `before` / `after` si c'est bien celle en cours
    /// (sinon : réponse périmée, rien ne change) ; renvoie son côté.
    fn finish(&mut self, before: Option<u64>, after: Option<u64>) -> Option<Side> {
        match (before, after) {
            (_, Some(a)) => (self.asked_newer == Some(a)).then(|| {
                self.asked_newer = None;
                Side::Bottom
            }),
            (Some(b), None) => (self.asked_older == Some(b)).then(|| {
                self.asked_older = None;
                self.close_own_journal();
                Side::Top
            }),
            (None, None) => self.loading.then(|| {
                self.loading = false;
                self.since_ask = None;
                if self.loaded { Side::Bottom } else { Side::Top }
            }),
        }
    }

    pub fn contains(&self, id: u64) -> bool {
        self.msgs.binary_search_by_key(&id, |m| m.id).is_ok()
    }

    /// Page plus ancienne demandée, pas encore reçue.
    pub fn loading_older(&self) -> bool {
        self.asked_older.is_some()
    }

    /// Page plus récente demandée, pas encore reçue.
    pub fn loading_newer(&self) -> bool {
        self.asked_newer.is_some()
    }

    /// Octets tenus par les messages de ce salon (fenêtre et file `live`).
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Recompte les octets d'après les messages : après un remplacement de la
    /// fenêtre, ou pour rattraper une modification sur place (réaction,
    /// traduction) que le compteur n'a pas suivie.
    pub(super) fn recount(&mut self) {
        self.bytes = self.msgs.iter().chain(self.live.iter()).map(Message::heap_bytes).sum();
    }

    /// Remplace la fenêtre de messages (page fraîche, saut).
    pub(super) fn set_window(&mut self, msgs: VecDeque<Message>) {
        self.msgs = msgs;
        self.recount();
    }

    /// Messages arrivés en direct hors de la fenêtre (compteur du bouton).
    pub fn missed(&self) -> usize {
        self.missed.len()
    }

    /// (premier, dernier) message affiché à la dernière image.
    pub fn viewing(&self) -> Option<(u64, u64)> {
        self.viewing
    }

    /// Le bas du salon est à l'écran : le dernier message gardé est affiché et
    /// aucun plus récent n'attend d'être rechargé. Un salon chargé et encore
    /// vide compte aussi (son premier message arrive sous les yeux). Sert au
    /// son « message dans le salon ouvert » (lot L115).
    pub fn at_latest(&self) -> bool {
        if self.newer {
            return false;
        }
        match self.msgs.back() {
            Some(last) => self.viewing.is_some_and(|(_, shown)| shown >= last.id),
            None => self.loaded,
        }
    }

    /// Insère en gardant l'ordre croissant des identifiants (l'arrivée peut
    /// être légèrement désordonnée).
    fn insert_sorted(&mut self, m: Message) {
        let at = self.msgs.partition_point(|x| x.id < m.id);
        if self.msgs.get(at).is_some_and(|x| x.id == m.id) {
            return;
        }
        self.bytes += m.heap_bytes();
        self.msgs.insert(at, m);
        self.rev.bump();
    }

    /// Ajoute à la fin les messages plus récents que le dernier en mémoire.
    fn append_newer(&mut self, page: impl IntoIterator<Item = Message>) {
        let mut page: Vec<Message> = page.into_iter().collect();
        page.sort_by_key(|m| m.id);
        let mut back = self.msgs.back().map_or(0, |m| m.id);
        for m in page {
            if m.id > back {
                back = m.id;
                self.bytes += m.heap_bytes();
                self.msgs.push_back(m);
                self.rev.bump();
            }
        }
    }

    /// Retour au présent : les messages gardés pendant l'absence rejoignent la fenêtre.
    fn back_to_present(&mut self) {
        self.newer = false;
        self.missed.clear();
        let live = std::mem::take(&mut self.live);
        // Ils quittent la file : `append_newer` compte ceux qu'il garde dans la fenêtre.
        self.bytes = self.bytes.saturating_sub(live.iter().map(Message::heap_bytes).sum());
        self.append_newer(live);
    }

    /// Ramène le cache à `MAX_CACHED_MESSAGES` sans toucher aux messages
    /// affichés ni à `keep` (la page qui vient d'arriver : la jeter la ferait
    /// redemander sans fin). `old_first` : les plus anciens partent d'abord
    /// (on lit le présent) ; sinon les plus récents (on remonte
    /// l'historique), et il faudra les recharger en redescendant. Sans
    /// historique lisible, rien ne pourrait être rechargé : seuls les plus
    /// anciens partent, affichés ou non.
    fn trim(&mut self, old_first: bool, keep: Option<(u64, u64)>) {
        // Rien d'affiché : tout peut partir.
        let (lo, hi) = self.viewing.unwrap_or((u64::MAX, 0));
        let kept = |id: u64| keep.is_some_and(|(a, b)| (a..=b).contains(&id));
        if self.bytes > MAX_CHAN_BYTES {
            // Rare : le compteur peut avoir pris du retard sur des modifications sur place.
            self.recount();
        }
        self.shed_live();
        while self.msgs.len() > MAX_CACHED_MESSAGES || self.bytes > MAX_CHAN_BYTES {
            let front = self.msgs.front().map_or(0, |m| m.id);
            let back = self.msgs.back().map_or(0, |m| m.id);
            let front_free = !kept(front) && (front < lo || self.history_denied);
            let back_free = !kept(back) && back > hi && !self.history_denied;
            let take_front = if old_first { front_free } else { front_free && !back_free };
            let gone = if take_front {
                self.more = !self.history_denied;
                self.msgs.pop_front()
            } else if back_free {
                self.newer = true;
                self.msgs.pop_back()
            } else {
                // Tout ce qui reste est à l'écran ou vient d'arriver : on dépasse un peu.
                break;
            };
            if let Some(m) = gone {
                self.bytes = self.bytes.saturating_sub(m.heap_bytes());
                self.stamped.remove(&m.id);
                self.rev.bump();
            }
        }
    }

    /// Rend des octets en jetant, du plus ancien au plus récent, les messages
    /// gardés pour le retour au présent (`live`) : la page fraîche du retour les
    /// contient déjà, ils ne sont qu'une avance.
    fn shed_live(&mut self) {
        while self.bytes > MAX_CHAN_BYTES
            && let Some(gone) = self.live.pop_front()
        {
            self.bytes = self.bytes.saturating_sub(gone.heap_bytes());
            self.stamped.remove(&gone.id);
        }
    }

    /// Message arrivé en direct pendant que la fenêtre a quitté le présent :
    /// gardé pour le retour au présent, compté s'il n'est pas de moi.
    /// `raw` : son texte d'origine s'il dépend de la langue ou de l'horloge
    /// (gardé dans `stamped` pour le refaire, ici comme après le retour).
    fn miss(&mut self, m: Message, mine: bool, raw: Option<String>) {
        if !mine && self.missed.len() < MAX_MISSED {
            self.missed.insert(m.id);
        }
        if !self.live.iter().any(|x| x.id == m.id) {
            if let Some(raw) = raw {
                self.stamped.insert(m.id, raw);
            }
            self.bytes += m.heap_bytes();
            self.live.push_back(m);
            if self.live.len() > HISTORY_PAGE
                && let Some(gone) = self.live.pop_front()
            {
                self.bytes = self.bytes.saturating_sub(gone.heap_bytes());
                self.stamped.remove(&gone.id);
            }
            self.shed_live();
        }
    }
}

/// Conséquence d'un événement que seule l'interface sait traiter.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Toast(Notice),
    /// La connexion est perdue pour de bon : retour à l'écran de connexion.
    Fatal { problem: Problem, bad_token: bool },
    /// L'historique du salon affiché vient d'arriver.
    ScrollToBottom,
}

/// Pourquoi l'envoi est impossible dans un salon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendBlock {
    /// Exclusion temporaire jusqu'à cet instant (ms Unix).
    Timeout { until_ms: i64 },
    NoPermission,
    /// MP du compte système de Discord : réservé aux notifications officielles.
    Official,
}

/// Compteurs des essais : ce que le magasin a refait, sans rien changer à ce qu'il fait.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Probes {
    pub recomputes: std::cell::Cell<u32>,
    pub unread_rebuilds: std::cell::Cell<u32>,
    pub follow_scans: std::cell::Cell<u32>,
    pub activity_calls: std::cell::Cell<u32>,
    /// Salons examinés par les recherches de salon (`channel_of`).
    pub visited: std::cell::Cell<usize>,
}

/// Permissions calculées pour un serveur. Un salon absent de `perms` a des
/// permissions inconnues (et se comporte comme avant ce calcul).
#[derive(Default)]
struct GuildAccess {
    /// Tous les salons du serveur au moment du calcul (pour défaire `chan_guild`).
    chans: Vec<u64>,
    perms: HashMap<u64, Permissions>,
    /// Salons et catégories masqués.
    hidden: HashSet<u64>,
    /// Exclusion temporaire en cours au moment du calcul.
    timeout_until: Option<i64>,
}

#[derive(Default)]
pub struct Store {
    pub me: Option<User>,
    pub guilds: Vec<Guild>,
    pub dms: Vec<Dm>,
    /// `None` = messages privés
    pub guild: Option<u64>,
    pub channel: Option<u64>,
    pub chans: HashMap<u64, ChanState>,
    /// Salons non lus et mentionnés (MP compris). Privés : toute
    /// modification passe par `mark_unread` / `clear_unread`, qui tiennent
    /// `unread_index` à jour.
    unread: HashSet<u64>,
    mentioned: HashSet<u64>,
    /// Mentions non lues par salon mentionné (pastille chiffrée des lignes de
    /// salon) : compte de Discord au READY, puis une par message reçu.
    mention_counts: HashMap<u64, u32>,
    /// Version des non-lus, de leurs comptes et de la liste des MP : le rail en
    /// tire ses MP non lus sans reparcourir les MP à chaque image (`rail_dms`).
    unread_rev: Rev,
    /// Version de ce dont dépend [`Store::picker_stamp`] : bougée par tout événement qui peut toucher
    /// serveurs, emojis, rôles, salons ou profil, jamais par les messages, la frappe ou la voix.
    pub(crate) picker_rev: Rev,
    /// Dernière empreinte du sélecteur : (version, salon, empreinte), pour ne la refaire qu'après un tel événement.
    pub(crate) picker_memo: std::cell::Cell<Option<(Rev, u64, u64)>>,
    pub status: Status,
    /// Discord exige une vérification du compte : les écritures sont suspendues.
    pub account_restricted: bool,
    /// Heures des balises `<t:…>` en 12 h plutôt qu'en 24 h.
    clock12: bool,
    /// Langue des textes rendus à la réception (donnée par l'interface : le
    /// magasin ne lit pas la langue courante).
    lang: Lang,
    outbox: Vec<Cmd>,
    /// Permissions par serveur, recalculées seulement par les événements
    /// qui les changent (jamais à l'affichage).
    access: HashMap<u64, GuildAccess>,
    /// Serveur de chaque salon de serveur.
    chan_guild: HashMap<u64, u64>,
    /// Version des permissions : relevée à chaque recalcul d'un serveur, elle
    /// garde valables les résultats qui n'en dépendent que (`follow_memo`).
    perm_rev: u64,
    /// Salons où une publication peut être suivie, avec la version des permissions qui les a donnés.
    follow_memo: std::cell::RefCell<Option<(u64, Vec<u64>)>>,
    /// Passe de lecture des événements en cours : les `CHANNEL_CREATE`/`UPDATE` d'un même
    /// serveur ne recalculent ses permissions qu'une fois, à la fin de la passe.
    batching: bool,
    /// Serveurs dont un salon a changé pendant la passe, à recalculer.
    pending_channels: Vec<u64>,
    #[cfg(test)]
    pub(crate) probes: Probes,
    /// Fin de la plus proche exclusion temporaire en cours (tiré de `access`).
    timeout_end: Option<i64>,
    /// Par serveur : (salons non lus visibles, mentions non lues visibles : somme des comptes de leurs salons).
    /// Lu tel quel par le rail ; changé seulement quand un non-lu ou les
    /// permissions changent.
    unread_index: HashMap<u64, (u32, u32)>,
    /// Par salon non lu : premier message arrivé depuis la dernière visite
    /// (position de la ligne « Nouveaux messages » à la prochaine ouverture).
    unread_from: HashMap<u64, u64>,
    /// Écart (ms) entre l'horloge de Discord (en-tête `Date`) et la nôtre.
    pub(super) clock_offset: i64,
    /// Heure (ms) de la dernière réécriture du statut à durée échue : pas de nouvelle tentative avant la relecture
    /// des réglages ou avant [`EXPIRY_RETRY_MS`], quel que soit le sort de l'écriture (lot L44).
    pub(super) expiry_tried: Option<i64>,
    /// Dernière heure de Discord reçue, telle quelle (même absurde), avec
    /// l'instant monotone de sa réception : la seule horloge que la machine
    /// ne peut pas fausser (étape 2 de la migration du jeton, B1).
    discord_clock: Option<(i64, std::time::Instant)>,
    /// Messages non envoyés ou non confirmés, par salon : leur texte n'est
    /// jamais perdu (affichés au-dessus de la saisie, « Réessayer » / « Supprimer »).
    pub unsent: HashMap<u64, Vec<Unsent>>,
    /// Envois partis, pas encore confirmés (salon, nonce, texte) : montrés
    /// estompés sous le fil jusqu'à la réponse. Borné : `MAX_SENDING`.
    pub sending: Vec<(u64, u64, String)>,
    /// Dernier nonce donné : chaque envoi a le sien.
    last_nonce: u64,
    /// Réactions, épingles, emojis, réponses et transferts en attente (lots T5/T6).
    social: social::Social,
    /// Qui écrit en ce moment (TYPING_START).
    pub typing: super::typing::Typing,
    /// Instant de mon dernier envoi par salon (mode lent), voir `compose.rs`.
    pub(super) last_sent: HashMap<u64, i64>,
    /// Utilisateurs, membres et présences (partagé avec le réseau, voir `people`).
    pub people: super::people::PeopleHub,
    /// Liste des membres (panneau de droite) : `state::members`.
    pub members: super::members::Members,
    /// Réglages du compte (synchronisés, notifications par serveur, profil…).
    pub account: super::usersettings::AccountState,
    /// Amis, demandes, bloqués, membres des MP, présences des amis.
    pub relations: super::relations::Relations,
    /// États de lecture de Discord et accusés à envoyer.
    pub reads: super::reads::Reads,
    /// Envois de fichiers en cours ou en échec (lot T8).
    pub uploads: super::upload::Uploads,
    /// Fils de discussion et forums (`state::threads`).
    pub threads: super::threads::Threads,
    thread_failure: Option<(super::threads::ThreadAction, Problem)>,
    /// Autocollants des serveurs (sélecteur, `state::emoji`).
    pub stickers: super::emoji::Stickers,
    /// Rejoindre, quitter, créer un serveur, invitations (`state::servers`).
    pub servers: super::servers::Servers,
    /// Recherche de messages affichée (lot T12).
    pub search: super::search::Search,
    /// Boîte de réception : mentions récentes (`state::inbox`).
    pub inbox: super::inbox::Inbox,
    /// Commandes et composants des applications (`state::interactions`).
    pub interactions: super::interactions::Interactions,
    /// Sondages, invitations, annonces (lot T13, `store_polls.rs`).
    pub polls: super::polls::Polls,
    pub invites: super::invites::Invites,
    pub announce: super::announce::Announce,
    /// Fenêtre « Paramètres du serveur » : données du serveur ouvert (lot A8 + A9).
    pub guild_admin: super::admin::guild::GuildAdmin,
    /// Salons et catégories (lot A2, `state::admin::channels`).
    pub chan_admin: super::admin::channels::ChannelAdmin,
    /// Rôles et membres d'un serveur (lot A3, `state::admin::roles`).
    pub roles_admin: super::admin::roles::RolesAdmin,
    /// Modération, journal d'audit, AutoMod, sécurité (lots A4 et A5).
    pub moderation: super::admin::moderation::Moderation,
    /// Événements programmés, accueil des nouveaux membres (lot A7).
    pub events: super::admin::events::Events,
    pub community: super::admin::community::Community,
    /// Emojis, autocollants et sons du serveur (lot A6, `state::admin::expressions`).
    pub expressions: super::admin::expressions::Expressions,
    /// Vocal des serveurs (phase 4, `state::voice`).
    pub voice: super::voice::VoiceStates,
    /// Appels privés, états vocaux, tableau de sons (lot V6, `state::calls`).
    pub calls: super::calls::Calls,
    /// Salons de conférence et statut des salons vocaux (lot V6, `state::stage`).
    pub stage: super::stage::Stage,
    /// Caméras, partage, tuiles, images (phase 5, `state::video`).
    pub video: super::video::VideoStates,
    /// Directs en cours (phase 5, `state::stream`).
    pub stream: super::stream::Streams,
    /// Jeux détectés et ma présence (lot C3, `state::activity`).
    pub activity: super::activity::Activities,
    /// Sélecteur de GIF, favoris et fréquence du compte (lot G, `state::gifs`).
    pub gifs: super::gifs::Gifs,
    /// Effets de profil connus et possédés (lot ND, `state::effects`).
    pub effects: super::effects::Effects,
    /// Choix du tag de serveur (lot ND).
    pub tags: super::tags::Tags,
    /// Widgets de jeux du profil (éditeur de profil).
    pub widgets: super::widgets::Widgets,
    /// Boutique en consultation (lot ND).
    pub shop: super::shop::Shop,
    /// Inventaire du compte (lot ND).
    pub inventory: super::inventory::Inventory,
    /// Carte du code cadeau ouvert (lot L47).
    pub gift: super::gifts::Gifts,
    pub suggestions: super::suggestions::Suggestions,
    pub saved: super::saved::SavedMessages,
    pub safety_hub: super::usersettings::Remote<super::safety::SafetyHub>,
    pub appdir: super::appdir::AppDir,
    pub verification: super::verification::Verification,
    /// Guide du serveur (lot L45).
    pub home: super::home::Home,
    pub summaries: super::summaries::Summaries,
    pub discovery: super::discovery::Discovery,
    /// Profils de serveur de la carte d'un tag (lot L117).
    pub guild_profiles: super::guild_profile::GuildProfiles,
    /// Quêtes et solde d'Orbes (lot ND, `state::quests`).
    pub quests: super::quests::Quests,
    /// Défi de vérification en attente de la personne, un seul (lot L106).
    pub challenge: super::challenge::ChallengeSlot,
    /// Dernier salon consulté de chaque serveur : le clic sur le serveur y revient (lot L81).
    last_in_guild: LastInGuild,
    /// Historique hors ligne affiché avant READY (lot H, `state::offline`).
    offline: super::offline::Shown,
}

/// Dernier salon consulté de chaque serveur, au plus [`MAX_LAST_IN_GUILD`]
/// serveurs : le moins récemment mis à jour est oublié le premier.
#[derive(Default)]
struct LastInGuild {
    map: HashMap<u64, u64>,
    /// Serveurs du moins récent au plus récent.
    order: VecDeque<u64>,
}

impl LastInGuild {
    fn get(&self, guild: u64) -> Option<u64> {
        self.map.get(&guild).copied()
    }

    fn set(&mut self, guild: u64, channel: u64) {
        if self.map.insert(guild, channel).is_some() {
            if self.order.back() == Some(&guild) {
                return;
            }
            self.order.retain(|g| *g != guild);
        }
        self.order.push_back(guild);
        while self.order.len() > MAX_LAST_IN_GUILD {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn remove(&mut self, guild: u64) {
        if self.map.remove(&guild).is_some() {
            self.order.retain(|g| *g != guild);
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    /// Paires (serveur, salon), de la moins récente à la plus récente.
    fn pairs(&self) -> Vec<(u64, u64)> {
        self.order.iter().filter_map(|g| Some((*g, *self.map.get(g)?))).collect()
    }
}

/// Envois en attente de confirmation montrés à la fois.
const MAX_SENDING: usize = 16;
/// Messages non envoyés gardés par salon, et salons concernés, au plus :
/// au-delà, les plus anciens sont oubliés.
pub const MAX_UNSENT_PER_CHANNEL: usize = 20;
pub const MAX_UNSENT_CHANNELS: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsent {
    pub nonce: u64,
    pub content: String,
    pub state: UnsentState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnsentState {
    /// Pas parti : la raison est affichée.
    Failed(Problem),
    /// Peut-être parti (délai dépassé) : confirmé par MESSAGE_CREATE, ou à
    /// réessayer (même nonce, pas de doublon) ou à abandonner.
    Unconfirmed,
    /// Nouvel essai en cours.
    Retrying,
}

/// Instant présent (ms Unix), pour les exclusions temporaires.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    /// Relevé de mémoire (banc de l'aperçu, lot « ram ») : rend le magasin
    /// partie par partie ; `after` reçoit le nom de chacune une fois libérée,
    /// pour que l'appelant lise ce que le tas a rendu entre deux appels.
    pub fn release_by_part(mut self, mut after: impl FnMut(&'static str)) {
        macro_rules! part {
            ($($field:ident),* $(,)?) => {
                $(
                    drop(std::mem::take(&mut self.$field));
                    after(stringify!($field));
                )*
            };
        }
        part!(
            guilds, dms, chans, unread, mentioned, mention_counts, outbox, access, chan_guild, unread_index, unread_from, unsent, sending, social, typing, last_sent, people, members, account, relations, reads, uploads, threads,
            stickers, servers, search, inbox, interactions, polls, invites, announce, guild_admin, chan_admin, roles_admin, moderation, events, community, expressions, voice, calls, stage, video, stream, activity, gifs, effects,
            tags, widgets, shop, inventory, gift, suggestions, saved, safety_hub, appdir, verification, home, summaries, discovery, guild_profiles, quests,
        );
    }

    /// Oublie tout ce qui vient du compte (déconnexion). Le statut est gardé.
    pub fn clear(&mut self) {
        // Le défi en attente appartient à la session qui l'a vu naître.
        self.challenge.clear();
        self.me = None;
        self.account_restricted = false;
        self.guilds.clear();
        self.unread_rev.bump();
        self.picker_rev.bump();
        self.dms.clear();
        self.chans.clear();
        self.unread.clear();
        self.mentioned.clear();
        self.mention_counts.clear();
        self.last_in_guild.clear();
        self.guild = None;
        self.channel = None;
        self.outbox.clear();
        self.access.clear();
        self.chan_guild.clear();
        self.perm_rev = self.perm_rev.wrapping_add(1);
        self.pending_channels.clear();
        self.timeout_end = None;
        self.unread_index.clear();
        self.unread_from.clear();
        self.unsent.clear();
        self.sending.clear();
        self.social.reset();
        self.typing.clear();
        self.last_sent.clear();
        // Les tables de la connexion fermée sont oubliées ; la suivante apporte les siennes.
        self.people = super::people::PeopleHub::default();
        self.members.clear();
        self.account = Default::default();
        self.relations.clear();
        self.reads.clear();
        self.uploads.clear();
        self.threads.clear();
        self.thread_failure = None;
        self.stickers.clear();
        self.servers.clear();
        self.search.clear();
        self.inbox.clear();
        self.interactions.clear();
        self.polls.clear();
        self.invites.clear();
        self.announce.clear();
        self.guild_admin = Default::default();
        self.chan_admin.clear();
        self.roles_admin.clear();
        self.moderation.clear();
        self.events.clear();
        self.community.clear();
        self.expressions.clear();
        self.voice.clear();
        self.calls.clear();
        self.stage.clear();
        self.video.clear();
        self.stream.clear();
        self.activity.session_reset();
        self.gifs.clear();
        self.effects.clear();
        self.tags.clear();
        self.widgets.clear();
        self.shop.clear();
        self.inventory.clear();
        self.gift.clear();
        self.suggestions.clear();
        self.saved.clear();
        self.safety_hub = super::usersettings::Remote::Idle;
        self.appdir.clear();
        self.verification.clear();
        self.home.clear();
        self.summaries.clear();
        self.discovery.clear();
        self.guild_profiles.clear();
        self.quests.clear();
        self.offline = Default::default();
    }

    pub fn take_commands(&mut self) -> Vec<Cmd> {
        let mut cmds = std::mem::take(&mut self.outbox);
        cmds.extend(self.account.take_commands().into_iter().map(Cmd::Account));
        cmds.extend(self.activity_commands().into_iter().map(Cmd::Activity));
        // MP du compte système : aucune écriture ne sort, quel que soit le chemin pris.
        self.drop_official_writes(&mut cmds);
        cmds
    }

    pub fn push_command(&mut self, cmd: Cmd) {
        self.outbox.push(cmd);
    }

    pub fn apply(&mut self, ev: Event) -> Option<Effect> {
        if !leaves_picker_alone(&ev) {
            self.picker_rev.bump();
        }
        match ev {
            Event::Status(s) => {
                // Retour de la connexion (reprise ou session neuve) : ce que la
                // coupure a fait échouer repart, une fois.
                let back = s == Status::Connected && self.status != Status::Connected;
                self.status = s;
                if back {
                    self.retry_lost_acks();
                    self.retry_failed_history();
                }
            }
            Event::AccountRestricted(on) => self.account_restricted = on,
            Event::Garde { genre, n } => self.relations.notify(super::relations::RelationsNotice::Rafale { genre, n }),
            Event::PeopleHub(hub) => {
                // Instantané de démarrage affiché : ses présences et ses rôles passent dans la table de la connexion (lot L121).
                if self.offline.user.is_some() && !hub.same(&self.people) {
                    let seeds = self.people.lock().take_seeds();
                    hub.lock().absorb_seeds(seeds);
                }
                self.people = hub;
                self.keep_friend_presences();
            }
            Event::DmOpened { channel_id } => self.dm_opened(channel_id),
            Event::MeUpdate(u) => {
                if self.me.as_ref().is_some_and(|me| me.id == u.id) {
                    self.me = Some(u);
                }
            }
            Event::Ready { me, guilds, dms } => {
                self.activity.on_ready();
                // Session neuve : la liste des enregistrés et des rappels est à relire (`saved_prime`).
                self.saved.prime = super::saved::Prime::Due;
                self.unread_rev.bump();
                let previous = self.me.as_ref().map(|u| u.id);
                let same_account = previous == Some(me.id);
                self.me = Some(me);
                self.guilds = guilds;
                self.dms = dms;
                // Session neuve : plus rien n'est souscrit.
                self.members.clear();
                // Session neuve : l'historique en cache peut être périmé. Vidé
                // avant le calcul des permissions, qui sinon redemanderait
                // l'historique des salons devenus lisibles. Historique hors
                // ligne affiché : gardé à l'écran, à recharger (lot H).
                self.offline_ready(same_account);
                self.social.reset();
                // Les fils de la session arrivent juste après (`ThreadEvent::Sync`).
                self.threads.clear();
                self.stickers.clear();
                // Appels et états vocaux : ceux de la session neuve arrivent ensuite (lot V6).
                self.calls.session_reset();
                // Appels déjà en cours : Discord ne les dit que si on les demande.
                self.ask_recent_calls();
                let lost = self.refresh_permissions();
                match self.channel.filter(|c| self.channel_exists(*c) && !self.is_hidden(*c)) {
                    Some(c) => self.ensure_history(c),
                    None => {
                        self.channel = None;
                        if self.guild.is_some_and(|g| !self.guilds.iter().any(|x| x.id == g)) {
                            self.guild = None;
                        }
                    }
                }
                return lost;
            }
            Event::GuildCreate(g) => {
                let id = g.id;
                match self.guilds.iter_mut().find(|x| x.id == id) {
                    Some(slot) => *slot = g,
                    None => self.guilds.push(g),
                }
                let eff = self.guild_changed(id);
                self.guild_arrived(id);
                return eff;
            }
            Event::GuildUpdate { id, owner_id, icon } => {
                if let (Some(g), Some(icon)) = (self.guild_mut(id), icon) {
                    g.icon = icon;
                }
                if let (Some(g), Some(owner)) = (self.guild_mut(id), owner_id) {
                    g.owner_id = owner;
                    return self.guild_changed(id);
                }
            }
            Event::GuildNotifDefault { guild_id, level } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    g.default_level = level;
                }
            }
            Event::GuildRolesUnreadable { guild_id } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    g.roles_unreadable = true;
                    return self.guild_changed(guild_id);
                }
            }
            Event::ServerTime(server_ms) => {
                self.discord_clock = Some((server_ms, std::time::Instant::now()));
                return self.set_server_time(server_ms, now_ms());
            }
            Event::SendError { channel_id, nonce, content, error, forbidden } => {
                let reason = match self.recent_timeout(channel_id) {
                    Some(until_ms) if forbidden => Problem::Timeout { until_ms },
                    _ => error,
                };
                self.sending.retain(|s| s.1 != nonce);
                self.keep_unsent(channel_id, nonce, content, UnsentState::Failed(reason.clone()));
                self.forget_sent(channel_id);
                return Some(Effect::Toast(Notice::NotSent(reason)));
            }
            Event::SendUnconfirmed { channel_id, nonce, content } => {
                self.sending.retain(|s| s.1 != nonce);
                self.keep_unsent(channel_id, nonce, content, UnsentState::Unconfirmed);
                return Some(Effect::Toast(Notice::Unconfirmed));
            }
            Event::SendConfirmed { channel_id, nonce } => {
                self.sending.retain(|s| s.1 != nonce);
                self.uploads.confirmed(nonce);
                if let Some(list) = self.unsent.get_mut(&channel_id) {
                    list.retain(|u| u.nonce != nonce);
                    if list.is_empty() {
                        self.unsent.remove(&channel_id);
                    }
                }
            }
            Event::GuildDelete(id) => {
                self.guilds.retain(|g| g.id != id);
                self.threads.remove_guild(id);
                self.stickers.forget_guild(id);
                self.events.forget_guild(id);
                self.community.forget_guild(id);
                self.expressions.forget_guild(id);
                self.last_in_guild.remove(id);
                if self.guild == Some(id) {
                    self.guild = None;
                    self.channel = None;
                }
                return self.guild_changed(id);
            }
            Event::RoleUpsert { guild_id, role } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    match g.roles.iter_mut().find(|r| r.id == role.id) {
                        Some(slot) => *slot = role,
                        None => g.roles.push(role),
                    }
                    return self.guild_changed(guild_id);
                }
            }
            Event::RoleDelete { guild_id, role_id } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    g.roles.retain(|r| r.id != role_id);
                    // Discord retire aussi le rôle des membres : sans cela il
                    // manquerait et rendrait les permissions inconnues.
                    if let Some(m) = g.me.as_mut() {
                        m.roles.retain(|r| *r != role_id);
                    }
                    return self.guild_changed(guild_id);
                }
            }
            Event::RoleUnreadable { guild_id, role_id } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    g.roles.retain(|r| r.id != role_id);
                    return self.guild_changed(guild_id);
                }
            }
            Event::MemberUpdate { guild_id, user_id, member } => {
                if self.me.as_ref().is_some_and(|u| u.id == user_id)
                    && let Some(g) = self.guild_mut(guild_id)
                {
                    g.me = member;
                    return self.guild_changed(guild_id);
                }
            }
            Event::DmUpsert { dm, known } => {
                self.unread_rev.bump();
                match self.dms.iter_mut().find(|d| d.id == dm.id) {
                    // Seul ce que le paquet apporte remplace ce qui est connu.
                    Some(slot) => {
                        if known.name {
                            slot.name = dm.name;
                        }
                        if !dm.recipients.is_empty() {
                            slot.recipients = dm.recipients;
                        }
                        if known.avatar {
                            slot.avatar = dm.avatar;
                        }
                    }
                    None => self.dms.insert(0, dm),
                }
            }
            Event::ChannelUpsert { guild_id, channel } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    match g.channels.iter_mut().find(|c| c.id == channel.id) {
                        Some(slot) => *slot = channel,
                        None => g.channels.push(channel),
                    }
                    super::model::sort_channels(&mut g.channels);
                    return self.channels_changed(guild_id);
                }
            }
            Event::ChannelDelete { guild_id, id } => {
                self.clear_unread(id);
                self.relations_forget(id);
                self.threads.remove_parent(id);
                match guild_id {
                    Some(gid) => {
                        if let Some(g) = self.guild_mut(gid) {
                            g.channels.retain(|c| c.id != id);
                            self.channels_changed(gid);
                        }
                    }
                    None => {
                        self.dms.retain(|d| d.id != id);
                        self.unread_rev.bump();
                    }
                }
                self.chans.remove(&id);
                if self.channel == Some(id) {
                    self.channel = None;
                }
            }
            Event::MessageCreate(mut m) => {
                let (rendered, localized) = self.render(&m);
                let raw = std::mem::replace(&mut m.content, rendered);
                // Mon message arrive par la passerelle avant la réponse de l'envoi : sa ligne estompée s'en va.
                if self.me.as_ref().is_some_and(|u| u.id == m.author_id)
                    && let Some(i) = self.sending.iter().position(|s| s.0 == m.channel_id && s.2.trim() == raw.trim())
                {
                    self.sending.remove(i);
                }
                self.render_meta(&mut m);
                self.thread_on_message(&mut m);
                // `/tts` reçu (lot FF2, F27) : lu à voix haute seulement dans le salon
                // affiché, si le réglage du compte « Commande /tts » le demande, et
                // jamais pour quelqu'un de bloqué ni pour mes propres messages.
                if m.meta.tts
                    && self.channel == Some(m.channel_id)
                    && self.me.as_ref().is_some_and(|u| u.id != m.author_id)
                    && self.account.bool(super::usersettings::schema::Key::TtsCommand).unwrap_or(false)
                    && !self.relations.relation(m.author_id).is_some_and(|r| r.kind == super::relations::RelKind::Blocked)
                    && self.social.fresh_tts.len() < social::MAX_TTS
                {
                    let text: String = raw.chars().take(social::MAX_TTS_CHARS).collect();
                    self.social.fresh_tts.push(format!("{} : {text}", m.author));
                }
                let raw = localized.then_some(raw);
                if let Some(p) = self.chans.get_mut(&m.channel_id).and_then(|cs| cs.since_ask.as_mut()) {
                    p.created(m.clone(), raw.clone());
                }
                let me =self.me.as_ref().map(|u| u.id).unwrap_or(0);
                self.reads_on_message(m.channel_id, m.id, m.author_id == me);
                // Mode discret : mon message vaut lecture (Discord accuse à l'envoi), pastilles comprises.
                if m.author_id == me && self.reads.manual() {
                    self.clear_unread(m.channel_id);
                }
                if m.guild_id.is_none()
                    && let Some(pos) = self.dms.iter().position(|d| d.id == m.channel_id)
                {
                    let mut dm = self.dms.remove(pos);
                    self.unread_rev.bump();
                    dm.last_message = m.id;
                    self.dms.insert(0, dm);
                }
                if (self.channel != Some(m.channel_id) || self.reads.manual()) && m.author_id != me && self.thread_counts_unread(m.channel_id) {
                    // Salon, catégorie ou serveur muet : ni non-lu ni pastille, sauf
                    // mention directe (comme Discord) ; @everyone peut être ignoré. Un MP
                    // muet reste non lu, sans compte (la liste l'atténue, le rail l'ignore).
                    let parent = self.parent_of_channel(m.channel_id);
                    let muted = self.account.notifs.muted(m.guild_id, m.channel_id, parent, now_ms());
                    let everyone = m.mention_everyone && !self.account.notifs.suppresses_everyone(m.guild_id);
                    let pinged = (m.guild_id.is_none() && !muted) || everyone || m.mentions.iter().any(|(id, _)| *id == me) || super::notify::role_ping(self, &m);
                    if pinged || !muted || m.guild_id.is_none() {
                        self.mark_unread(m.channel_id, pinged);
                        self.unread_from.entry(m.channel_id).or_insert(m.id);
                    }
                }
                let mine = m.author_id == me;
                let cid = m.channel_id;
                self.typing.stop(m.channel_id, m.author_id);
                if let Some(cs) = self.chans.get_mut(&m.channel_id)
                    && cs.loaded
                    && !cs.contains(m.id)
                {
                    if cs.newer {
                        // Fenêtre remontée dans l'historique : le message n'est pas
                        // contigu à ceux en mémoire. Il est compté, et gardé pour le
                        // retour au présent (les derniers seulement), avec son
                        // texte d'origine.
                        cs.miss(m, mine, raw);
                    } else {
                        if let Some(raw) = &raw {
                            cs.stamped.insert(m.id, raw.clone());
                        }
                        let id = m.id;
                        // Fenêtre pleine dont le haut est affiché : c'est ce message
                        // (le plus récent) qui partira, et il sera compté comme manqué.
                        let size = m.heap_bytes();
                        let spare = (cs.msgs.len() >= MAX_CACHED_MESSAGES || cs.bytes + size > MAX_CHAN_BYTES).then(|| m.clone());
                        cs.insert_sorted(m);
                        cs.trim(true, None);
                        if let Some(m) = spare
                            && !cs.contains(id)
                        {
                            cs.miss(m, mine, raw);
                        }
                    }
                }
                self.evict_for_bytes(cid);
            }
            Event::MessageUpdate { channel_id, id, content, edited } => {
                // Le message peut être dans la fenêtre ou dans la file des messages
                // arrivés pendant qu'elle est remontée.
                let found = self.chans.get(&channel_id).and_then(|cs| cs.msgs.iter().chain(cs.live.iter()).find(|m| m.id == id).cloned());
                if let Some(mut m) = found {
                    // Modification plus ancienne que celle déjà connue : ignorée.
                    if edited.is_some_and(|at| at < m.meta.edited_at) {
                        return None;
                    }
                    m.content = content;
                    let (rendered, localized) = self.render(&m);
                    let raw = localized.then(|| m.content.clone());
                    if let Some(cs) = self.chans.get_mut(&channel_id) {
                        match &raw {
                            Some(raw) => cs.stamped.insert(id, raw.clone()),
                            None => cs.stamped.remove(&id),
                        };
                        // Texte rendu inchangé et pas d'étiquette « modifié » à poser
                        // (aperçu de lien ajouté par Discord) : rien à refaire à l'écran.
                        let touch = |slot: &mut Message, bytes: &mut usize| {
                            let changed = slot.content != rendered || (edited.is_some() && !slot.edited);
                            let before = slot.heap_bytes();
                            if slot.content != rendered {
                                slot.content.clone_from(&rendered);
                            }
                            if let Some(at) = edited {
                                slot.edited = true;
                                slot.meta.edited_at = at;
                            }
                            *bytes = (*bytes + slot.heap_bytes()).saturating_sub(before);
                            changed
                        };
                        let mut changed = false;
                        if let Some(slot) = cs.msgs.iter_mut().find(|m| m.id == id) {
                            changed = touch(slot, &mut cs.bytes);
                        }
                        if let Some(slot) = cs.live.iter_mut().find(|m| m.id == id) {
                            touch(slot, &mut cs.bytes);
                        }
                        if changed {
                            cs.rev.bump();
                        }
                        if cs.bytes > MAX_CHAN_BYTES {
                            cs.trim(true, None);
                        }
                        if let (Some(p), Some(at)) = (cs.since_ask.as_mut(), edited) {
                            p.edited(id, PendingEdit { content: rendered, raw, at });
                        }
                    }
                } else if let (Some(at), Some(p)) = (edited, self.chans.get_mut(&channel_id).and_then(|cs| cs.since_ask.as_mut())) {
                    // Message pas encore en mémoire (page en route, absent de
                    // l'instantané) : la modification est notée pour la page,
                    // avec le texte brut (jamais un message système).
                    p.edited(id, PendingEdit { content, raw: None, at });
                }
            }
            Event::MessageDelete { channel_id, id } => {
                self.social_deleted(id);
                if let Some(cs) = self.chans.get_mut(&channel_id) {
                    let mut freed = 0;
                    let mut dropped = false;
                    cs.msgs.retain(|m| {
                        let keep = m.id != id;
                        if !keep {
                            freed += m.heap_bytes();
                            dropped = true;
                        }
                        keep
                    });
                    cs.live.retain(|m| {
                        if m.id == id {
                            freed += m.heap_bytes();
                        }
                        m.id != id
                    });
                    cs.bytes = cs.bytes.saturating_sub(freed);
                    if dropped {
                        cs.rev.bump();
                    }
                    cs.missed.remove(&id);
                    cs.stamped.remove(&id);
                    if let Some(p) = cs.since_ask.as_mut() {
                        p.deleted(id);
                    }
                }
            }
            Event::MessageMedia { channel_id, id, attachments, embeds } => {
                if let Some(cs) = self.chans.get_mut(&channel_id) {
                    let mut changed = false;
                    let mut resized = 0isize;
                    for (window, slot) in cs.msgs.iter_mut().map(|m| (true, m)).chain(cs.live.iter_mut().map(|m| (false, m))) {
                        if slot.id != id {
                            continue;
                        }
                        let before = slot.heap_bytes();
                        if let Some(a) = &attachments {
                            slot.attachments.clone_from(a);
                        }
                        if let Some(e) = &embeds {
                            slot.embeds.clone_from(e);
                        }
                        resized = resized + slot.heap_bytes() as isize - before as isize;
                        changed |= window;
                    }
                    if changed {
                        cs.rev.bump();
                    }
                    cs.bytes = cs.bytes.saturating_add_signed(resized);
                    if cs.bytes > MAX_CHAN_BYTES {
                        cs.trim(true, None);
                    }
                }
            }
            Event::History { channel_id, before, messages } => {
                let (page, raws) = self.render_page(messages);
                match before {
                    // Dernière page (premier chargement ou retour au présent) :
                    // elle remplace la fenêtre, qui touche alors le présent.
                    None => {
                        if self.skip_present(channel_id) {
                            return None;
                        }
                        let cs = self.chans.entry(channel_id).or_default();
                        cs.loading = false;
                        cs.error = None;
                        cs.error_newer = None;
                        // Ce que le direct a fait pendant la requête s'ajoute à la page.
                        let mut page = page;
                        let mut raws = raws;
                        let more = page.len() == HISTORY_PAGE;
                        let pending = cs.since_ask.take();
                        if let Some(p) = &pending {
                            p.reconcile(&mut page, &mut raws, true);
                        }
                        // Les textes d'origine des messages gardés pour le
                        // retour au présent restent : ils rejoignent la fenêtre.
                        let live = &cs.live;
                        cs.stamped.retain(|id, _| live.iter().any(|m| m.id == *id));
                        cs.stamped.extend(raws);
                        cs.more = more;
                        cs.set_window(page.into());
                        cs.loaded = true;
                        cs.offline = false;
                        cs.rev.bump();
                        cs.back_to_present();
                        // Trop de changements pour les rejouer : la page est gardée,
                        // et redemandée une fois.
                        let overflow = pending.as_ref().is_some_and(|p| p.overflow);
                        if pending.is_some_and(|p| p.overflow && !p.retry) {
                            cs.loading = true;
                            cs.since_ask = Some(Pending { retry: true, ..Pending::default() });
                            self.outbox.push(Cmd::History { channel_id, before: None });
                        } else if overflow {
                            // Encore trop de changements au second tour : des
                            // messages peuvent manquer après la page, `load_newer`
                            // les comblera.
                            cs.newer = true;
                        }
                        // La fenêtre vient d'être remplacée : l'ancien affichage ne protège plus rien.
                        cs.viewing = None;
                        cs.trim(true, None);
                        self.evict_for_bytes(channel_id);
                        if self.channel == Some(channel_id) {
                            return Some(Effect::ScrollToBottom);
                        }
                    }
                    Some(b) => {
                        let cs = self.chans.get_mut(&channel_id)?;
                        // Réponse à une autre demande que la nôtre (session
                        // précédente, salon recréé) : ignorée.
                        if cs.asked_older != Some(b) {
                            return None;
                        }
                        cs.asked_older = None;
                        let own = cs.close_own_journal();
                        // La fenêtre a changé depuis la demande (retour au présent,
                        // suppression) : coller la page laisserait un trou invisible.
                        if cs.msgs.front().map(|m| m.id) != Some(b) {
                            return None;
                        }
                        cs.error = None;
                        cs.more = page.len() == HISTORY_PAGE;
                        let (mut page, mut raws) = (page, raws);
                        if let Some(p) = own.as_ref().or(cs.since_ask.as_ref()) {
                            p.reconcile(&mut page, &mut raws, false);
                        }
                        cs.stamped.extend(raws);
                        let keep = page.first().zip(page.last()).map(|(a, z)| (a.id, z.id));
                        for m in page.into_iter().rev().filter(|m| m.id < b) {
                            cs.bytes += m.heap_bytes();
                            cs.msgs.push_front(m);
                        }
                        cs.rev.bump();
                        cs.trim(false, keep);
                        self.evict_for_bytes(channel_id);
                    }
                }
            }
            Event::HistoryAfter { channel_id, after, messages } => {
                let (page, raws) = self.render_page(messages);
                let cs = self.chans.get_mut(&channel_id)?;
                if cs.asked_newer != Some(after) {
                    return None;
                }
                cs.asked_newer = None;
                // Fenêtre revenue au présent ou changée depuis la demande : page périmée.
                if !cs.newer || cs.msgs.back().map(|m| m.id) != Some(after) {
                    return None;
                }
                cs.error_newer = None;
                cs.stamped.extend(raws);
                let full = page.len() == HISTORY_PAGE;
                let keep = page.first().zip(page.last()).map(|(a, z)| (a.id, z.id));
                cs.append_newer(page);
                if !full {
                    // Plus rien après : retour au présent, avec ce qui est arrivé entre-temps.
                    cs.back_to_present();
                }
                cs.trim(true, keep);
            }
            Event::HistoryError { channel_id, before, after, error } => {
                // Seule la demande qui a échoué est terminée ; l'erreur s'affiche
                // du côté de la liste où la page manque.
                if before.is_none() && after.is_none() && self.skip_present(channel_id) {
                    return None;
                }
                let cs = self.chans.get_mut(&channel_id)?;
                match cs.finish(before, after) {
                    Some(Side::Top) => cs.error = Some(error),
                    Some(Side::Bottom) => cs.error_newer = Some(error),
                    None => {}
                }
            }
            Event::HistoryCancelled { channel_id, before, after } => {
                // Salon quitté avant le départ de la demande : son chargement
                // (passé ou présent) se termine, sans erreur ; elle sera refaite.
                if before.is_none() && after.is_none() && self.skip_present(channel_id) {
                    return None;
                }
                if let Some(cs) = self.chans.get_mut(&channel_id) {
                    cs.finish(before, after);
                }
            }
            Event::GuildEmojis { guild_id, emojis } => {
                if let Some(g) = self.guild_mut(guild_id) {
                    g.emojis = emojis;
                }
            }
            Event::TypingStart { channel_id, user_id, name } => {
                let name = name.or_else(|| self.typer_name(channel_id, user_id));
                let now = self.now();
                self.typing.start(channel_id, user_id, name, now);
            }
            Event::Relations(e) => return self.apply_relations(e),
            Event::Error(e) => return Some(Effect::Toast(Notice::Error(e))),
            Event::Fatal { problem, bad_token } => return Some(Effect::Fatal { problem, bad_token }),
            Event::Social(e) => return self.apply_social(e),
            Event::MemberList(u) => self.members.apply(u, &self.guilds, self.lang),
            Event::GroupRecipients { channel_id, users } => self.members.set_recipients(channel_id, users),
            Event::MemberListUnavailable => self.members.unavailable = true,
            Event::Account(e) => {
                // Une ligne de journal par READY et par NOTIFICATION_SETTINGS_UPDATE, jamais par image.
                let log = logs_unread_summary(&e);
                if matches!(e, super::usersettings::AccountEvent::Proto { .. }) {
                    self.expiry_tried = None;
                }
                let notice = self.account.apply(e);
                if log {
                    let summary = unread_summary(&self.account.notifs, self.account.notification_flags, self.guilds.iter().map(|g| (g.id, g.default_level)), self.now());
                    crate::sharelog::line(format_args!("{summary}"));
                }
                return notice.map(Effect::Toast);
            }
            Event::Upload(e) => self.apply_upload(e),
            Event::Threads(e) => return self.apply_threads(e),
            Event::Stickers(e) => self.stickers.apply(e),
            Event::Servers(e) => return self.apply_servers(e),
            Event::Roles(e) => return self.apply_roles(e),
            Event::Search(e) => return self.apply_search(e),
            Event::Inbox(e) => self.apply_inbox(e),
            Event::Interactions(e) => return self.apply_interactions(e),
            Event::Polls(e) => self.apply_polls(e),
            Event::Invites(e) => self.apply_invites(e),
            Event::Announce(e) => self.apply_announce(e),
            Event::GuildAdmin(e) => self.apply_guild_admin(e),
            Event::ChannelAdmin(e) => return self.apply_chan_admin(e),
            Event::Moderation(e) => self.apply_moderation(e),
            Event::GuildEvents(e) => self.apply_guild_events(e),
            Event::Community(e) => self.apply_community(e),
            Event::Expressions(e) => return self.apply_expressions(e),
            Event::Voice(e) => {
                self.apply_voice(e);
                self.video_follow_voice();
            }
            Event::Stream(e) => self.apply_stream(e),
            Event::Calls(e) => return self.apply_calls(e),
            Event::Stage(e) => return self.apply_stage(e),
            Event::Activity(e) => self.activity.apply(e),
            Event::Gifs(e) => return self.apply_gifs(e),
            Event::Effects(e) => self.apply_effects(e),
            Event::Tags(e) => self.apply_tags(e),
            Event::Widgets(e) => self.apply_widgets(e),
            Event::Shop(e) => self.apply_shop(e),
            Event::Inventory(e) => self.apply_inventory(e),
            Event::Gift(e) => self.apply_gift(e),
            Event::Suggestions(e) => self.apply_suggestions(e),
            Event::Saved(e) => self.apply_saved(e),
            Event::SafetyHub(e) => self.apply_safety_hub(e),
            Event::AppDir(e) => self.apply_appdir(e),
            Event::Verification(e) => self.apply_verification(e),
            Event::Home(e) => self.apply_home(e),
            Event::Summaries(e) => self.apply_summaries(e),
            Event::Discovery(e) => self.apply_discovery(e),
            Event::GuildProfile(e) => self.apply_guild_profile(e),
            Event::Quests(e) => self.apply_quests(e),
            Event::Challenge(e) => self.apply_challenge(e),
        }
        None
    }

    fn guild_mut(&mut self, id: u64) -> Option<&mut Guild> {
        self.guilds.iter_mut().find(|g| g.id == id)
    }

    /// Page d'historique rendue (balises remplacées) et remise en ordre
    /// croissant quel que soit l'ordre reçu, avec le texte d'origine des
    /// messages qui contiennent une heure.
    fn render_page(&self, messages: Vec<Message>) -> (Vec<Message>, Vec<(u64, String)>) {
        let mut raws = Vec::new();
        let mut page: Vec<Message> = messages
            .into_iter()
            .map(|mut m| {
                let (rendered, localized) = self.render(&m);
                let raw = std::mem::replace(&mut m.content, rendered);
                self.render_meta(&mut m);
                self.thread_stub(&mut m);
                if localized {
                    raws.push((m.id, raw));
                }
                m
            })
            .collect();
        page.sort_by_key(|m| m.id);
        page.dedup_by_key(|m| m.id);
        (page, raws)
    }

    pub fn channel_exists(&self, id: u64) -> bool {
        self.chan_guild.contains_key(&id) || self.dms.iter().any(|d| d.id == id) || self.threads.get(id).is_some()
    }

    /// Le salon de serveur `id` : son serveur par `chan_guild`, puis ses salons
    /// seulement (jamais ceux des autres serveurs).
    pub(super) fn channel_of(&self, id: u64) -> Option<&super::model::Channel> {
        let gid = *self.chan_guild.get(&id)?;
        let g = self.guilds.iter().find(|g| g.id == gid)?;
        let i = g.channels.iter().position(|c| c.id == id);
        #[cfg(test)]
        self.probes.visited.set(self.probes.visited.get() + i.map_or(g.channels.len(), |i| i + 1));
        i.map(|i| &g.channels[i])
    }

    pub fn channel_name(&self, id: u64) -> Option<&str> {
        self.channel_of(id).map(|c| c.name.as_str()).or_else(|| self.threads.get(id).map(|t| t.name.as_str()))
    }

    /// Salon d'annonces ? (choisit son symbole)
    pub fn is_announcement(&self, id: u64) -> bool {
        self.channel_of(id).is_some_and(|c| c.kind == ChannelKind::Announcement)
    }

    pub fn current_guild(&self) -> Option<&Guild> {
        let gid = self.guild?;
        self.guilds.iter().find(|g| g.id == gid)
    }

    // ------------------------------------------------------------------ permissions

    /// Ai-je la permission `p` dans ce salon ? Lecture d'un cache : aucun calcul.
    /// `Inconnu` pour les MP et pour tout salon dont les informations manquent.
    pub fn can(&self, channel: u64, p: Permissions) -> Verdict {
        match self.channel_perms(channel) {
            Some(perms) if perms.contains(p) => Verdict::Permis,
            Some(_) => Verdict::Refuse,
            None => Verdict::Inconnu,
        }
    }

    /// Permissions effectives en cache (`None` = inconnues).
    ///
    /// Pendant une passe (`begin_batch`), le recalcul d'un serveur dont les salons ont changé
    /// est différé : cette lecture ne le force pas. La justesse tient à `poll_events`, qui
    /// appelle `flush_batch` avant tout événement autre qu'un `ChannelUpsert`.
    pub fn channel_perms(&self, channel: u64) -> Option<Permissions> {
        let g = self.chan_guild.get(&channel)?;
        self.access.get(g)?.perms.get(&channel).copied()
    }

    /// Salon ou catégorie masqué (VIEW_CHANNEL refusé de façon certaine).
    pub fn is_hidden(&self, channel: u64) -> bool {
        self.chan_guild.get(&channel).and_then(|g| self.access.get(g)).is_some_and(|a| a.hidden.contains(&channel)) || self.voice.hidden(channel)
    }

    /// Serveur d'un salon, vocal compris (ceux-ci sont dans la table du vocal).
    pub(super) fn guild_id_of_channel(&self, channel: u64) -> Option<u64> {
        self.chan_guild.get(&channel).copied().or_else(|| self.voice.guild_of(channel))
    }

    /// Catégorie d'un salon, vocal compris.
    pub(super) fn parent_of_channel(&self, channel: u64) -> Option<u64> {
        if let Some(g) = self.chan_guild.get(&channel) {
            return self.guilds.iter().find(|x| x.id == *g).and_then(|g| g.channels.iter().find(|c| c.id == channel)).and_then(|c| c.parent);
        }
        self.voice.channel(channel).and_then(|c| c.parent)
    }

    /// Raison pour laquelle on ne peut pas écrire ici, s'il y en a une sûre.
    pub fn send_block(&self, channel: u64) -> Option<SendBlock> {
        if self.is_official_dm(channel) {
            return Some(SendBlock::Official);
        }
        if self.can(channel, Permissions::SEND_MESSAGES) != Verdict::Refuse {
            return None;
        }
        let timeout = self.chan_guild.get(&channel).and_then(|g| self.access.get(g)).and_then(|a| a.timeout_until);
        Some(match timeout {
            Some(until_ms) => SendBlock::Timeout { until_ms },
            None => SendBlock::NoPermission,
        })
    }

    /// Met un message dans la file d'envoi, sauf si l'envoi est refusé de
    /// façon certaine. Renvoie `true` si le message part.
    pub fn send_message(&mut self, channel_id: u64, content: String) -> bool {
        if self.send_block(channel_id).is_some() {
            return false;
        }
        let nonce = self.next_nonce();
        if self.sending.len() >= MAX_SENDING {
            self.sending.remove(0);
        }
        self.sending.push((channel_id, nonce, content.clone()));
        self.outbox.push(Cmd::Send { channel_id, content, nonce });
        self.note_sent(channel_id);
        // Envoi depuis une fenêtre remontée loin : le présent est rechargé pour
        // que le message envoyé apparaisse sous les yeux.
        self.return_to_present(channel_id);
        true
    }

    /// Nonce d'un nouvel envoi : un snowflake de l'instant présent (forme
    /// des nonces des clients de Discord, 19 chiffres au plus : sous la
    /// limite documentée de 25 caractères), strictement croissant.
    fn next_nonce(&mut self) -> u64 {
        let ms = u64::try_from(self.now()).unwrap_or(0).saturating_sub(super::model::DISCORD_EPOCH);
        self.last_nonce = (ms << 22).max(self.last_nonce + 1);
        self.last_nonce
    }

    /// Garde le texte d'un envoi non abouti (ou met à jour son état).
    fn keep_unsent(&mut self, channel_id: u64, nonce: u64, content: String, state: UnsentState) {
        if !self.unsent.contains_key(&channel_id) && self.unsent.len() >= MAX_UNSENT_CHANNELS {
            // Le salon dont le plus vieux message non envoyé est le plus ancien.
            if let Some(oldest) = self.unsent.iter().min_by_key(|(_, l)| l.first().map(|u| u.nonce)).map(|(c, _)| *c) {
                self.unsent.remove(&oldest);
            }
        }
        let list = self.unsent.entry(channel_id).or_default();
        match list.iter_mut().find(|u| u.nonce == nonce) {
            Some(u) => u.state = state,
            None => {
                if list.len() >= MAX_UNSENT_PER_CHANNEL {
                    list.remove(0);
                }
                list.push(Unsent { nonce, content, state });
            }
        }
    }

    /// Nouvel essai d'un message non envoyé, avec le même nonce (Discord ne
    /// le crée pas une seconde fois s'il était déjà parti). `false` si
    /// l'envoi est refusé de façon certaine.
    pub fn retry_unsent(&mut self, channel_id: u64, nonce: u64) -> bool {
        if self.send_block(channel_id).is_some() {
            return false;
        }
        let Some(u) = self.unsent.get_mut(&channel_id).and_then(|l| l.iter_mut().find(|u| u.nonce == nonce)) else { return false };
        if u.state == UnsentState::Retrying {
            return false;
        }
        u.state = UnsentState::Retrying;
        let content = u.content.clone();
        let cmd = self.resend(channel_id, content, nonce);
        self.outbox.push(cmd);
        true
    }

    /// Abandonne un message non envoyé (ou non confirmé).
    pub fn discard_unsent(&mut self, channel_id: u64, nonce: u64) {
        if let Some(list) = self.unsent.get_mut(&channel_id) {
            list.retain(|u| u.nonce != nonce);
            if list.is_empty() {
                self.unsent.remove(&channel_id);
            }
        }
    }

    /// Fin de la plus proche exclusion temporaire en cours (ms Unix), pour
    /// que l'interface se réveille à ce moment-là.
    pub fn next_timeout_end(&self) -> Option<i64> {
        self.timeout_end
    }

    /// Recalcule les serveurs dont l'exclusion temporaire est terminée à
    /// `now`. Ne fait rien (et ne parcourt rien) s'il n'y en a pas.
    pub fn expire_timeouts(&mut self, now: i64) -> Option<Effect> {
        if self.next_timeout_end().is_none_or(|t| t > now) {
            return None;
        }
        let ended: Vec<u64> = self.access.iter().filter(|(_, a)| a.timeout_until.is_some_and(|t| t <= now)).map(|(g, _)| *g).collect();
        for g in &ended {
            self.recompute_guild(*g);
        }
        self.after_permissions_change()
    }

    /// Recalcule toutes les permissions (READY, ou serveurs modifiés à la
    /// main dans les tests). Renvoie la notification de perte d'accès au
    /// salon ouvert, s'il y a lieu.
    pub fn refresh_permissions(&mut self) -> Option<Effect> {
        self.access.clear();
        self.chan_guild.clear();
        self.perm_rev = self.perm_rev.wrapping_add(1);
        self.pending_channels.clear();
        let ids: Vec<u64> = self.guilds.iter().map(|g| g.id).collect();
        for id in ids {
            self.recompute_guild(id);
        }
        self.after_permissions_change()
    }

    /// Instant présent selon Discord (ms Unix) : notre horloge corrigée de
    /// l'écart mesuré sur l'en-tête `Date` des réponses REST.
    /// Heure de Discord maintenant (ms Unix), d'après le dernier en-tête
    /// `Date` reçu, avancée par l'horloge monotone ; `None` avant toute
    /// réponse HTTP. Contrairement à [`Store::now`], aucun écart n'est jugé
    /// absurde : une horloge locale en avance de plusieurs jours n'y change rien.
    pub fn discord_now_ms(&self) -> Option<i64> {
        let (ms, at) = self.discord_clock?;
        Some(ms.saturating_add(i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX)))
    }

    pub fn now(&self) -> i64 {
        now_ms().saturating_add(self.clock_offset)
    }

    /// Heure de Discord reçue (`server_ms`) alors que notre horloge marquait
    /// `local_ms`. L'en-tête n'est précis qu'à la seconde : un écart qui varie
    /// de moins de 2 s est ignoré, et un écart de plus d'un jour est jugé
    /// absurde. Si l'écart change, les exclusions sont réévaluées.
    fn set_server_time(&mut self, server_ms: i64, local_ms: i64) -> Option<Effect> {
        let offset = server_ms.saturating_sub(local_ms);
        if offset.unsigned_abs() > CLOCK_OFFSET_MAX || offset.abs_diff(self.clock_offset) < CLOCK_OFFSET_STEP {
            return None;
        }
        self.clock_offset = offset;
        let timed: Vec<u64> = self.guilds.iter().filter(|g| g.me.as_ref().is_some_and(|m| m.timeout_until.is_some())).map(|g| g.id).collect();
        if timed.is_empty() {
            return None;
        }
        for g in timed {
            self.recompute_guild(g);
        }
        self.after_permissions_change()
    }

    /// Fin d'exclusion de mon membre dans le serveur de ce salon, si elle
    /// n'est pas passée depuis plus de `RECENT_TIMEOUT` (horloges imprécises).
    fn recent_timeout(&self, channel: u64) -> Option<i64> {
        let g = self.chan_guild.get(&channel)?;
        let until = self.guilds.iter().find(|x| x.id == *g)?.me.as_ref()?.timeout_until?;
        (until > self.now() - RECENT_TIMEOUT).then_some(until)
    }

    fn guild_changed(&mut self, id: u64) -> Option<Effect> {
        self.recompute_guild(id);
        // Rôles changés : noms des groupes et couleurs des listes de ce serveur.
        self.members.relabel_guild(&self.guilds, self.lang, id);
        self.after_permissions_change()
    }

    /// Salons d'un serveur changés (création, mise à jour, suppression) : ni
    /// rôles ni langue n'ont bougé, les listes de membres restent telles quelles.
    /// Pendant une passe ([`Store::begin_batch`]) le recalcul attend sa fin.
    fn channels_changed(&mut self, id: u64) -> Option<Effect> {
        if self.batching {
            if !self.pending_channels.contains(&id) {
                self.pending_channels.push(id);
            }
            return None;
        }
        self.recompute_guild(id);
        self.after_permissions_change()
    }

    /// Début d'une passe de lecture des événements : les changements de salons
    /// sont regroupés jusqu'à [`Store::flush_batch`].
    pub fn begin_batch(&mut self) {
        self.batching = true;
    }

    /// Recalcule, une fois, les serveurs dont des salons ont changé depuis le
    /// dernier appel. À appeler avant tout événement d'une autre sorte et à la
    /// fin de la passe : rien ne lit de permissions périmées entre-temps.
    pub fn flush_batch(&mut self) -> Option<Effect> {
        if self.pending_channels.is_empty() {
            return None;
        }
        for id in std::mem::take(&mut self.pending_channels) {
            self.recompute_guild(id);
        }
        self.after_permissions_change()
    }

    /// Fin de la passe : recalculs en attente faits, retour au calcul immédiat.
    pub fn end_batch(&mut self) -> Option<Effect> {
        let eff = self.flush_batch();
        self.batching = false;
        eff
    }

    /// Recalcule le cache d'un serveur (ou l'efface s'il n'existe plus).
    fn recompute_guild(&mut self, id: u64) {
        self.perm_rev = self.perm_rev.wrapping_add(1);
        #[cfg(test)]
        self.probes.recomputes.set(self.probes.recomputes.get() + 1);
        if let Some(old) = self.access.remove(&id) {
            for c in old.chans {
                if self.chan_guild.get(&c) == Some(&id) {
                    self.chan_guild.remove(&c);
                }
            }
        }
        let Some(g) = self.guilds.iter().find(|g| g.id == id) else { return };
        let mut a = GuildAccess { chans: g.channels.iter().map(|c| c.id).collect(), ..Default::default() };
        for c in &a.chans {
            self.chan_guild.insert(*c, id);
        }
        if let Some(me) = self.me.as_ref().map(|u| u.id)
            && let Some(base) = base_permissions(g, me)
        {
            let now = self.now();
            for c in &g.channels {
                if let Some(p) = with_base(g, me, base, c, now) {
                    a.perms.insert(c.id, p);
                }
            }
            let hidden = |c: u64| a.perms.get(&c).is_some_and(|p| !p.contains(Permissions::VIEW_CHANNEL));
            for c in &g.channels {
                let hide = if c.kind == ChannelKind::Category {
                    let mut children = g.channels.iter().filter(|x| x.parent == Some(c.id) && x.kind != ChannelKind::Category).peekable();
                    // Catégorie vide : elle suit sa propre permission.
                    if children.peek().is_none() { hidden(c.id) } else { children.all(|x| hidden(x.id)) }
                } else {
                    hidden(c.id)
                };
                if hide {
                    a.hidden.insert(c.id);
                }
            }
            let exempt = base == Permissions::ALL;
            a.timeout_until = g.me.as_ref().filter(|m| !exempt && m.timed_out(now)).and_then(|m| m.timeout_until);
        }
        // Fils : permissions tirées de leur salon parent (lot T10).
        for c in &g.channels {
            for th in self.threads.children(c.id).iter().filter_map(|t| self.threads.get(*t)) {
                a.chans.push(th.id);
                self.chan_guild.insert(th.id, id);
                if let Some(p) = a.perms.get(&c.id).map(|p| super::threads::thread_permissions(*p, th)) {
                    a.perms.insert(th.id, p);
                    if !p.contains(Permissions::VIEW_CHANNEL) {
                        a.hidden.insert(th.id);
                    }
                }
            }
        }
        self.access.insert(id, a);
        // Salons vocaux (phase 4, `state::voice`).
        self.recompute_voice(id);
    }

    /// Suites d'un changement de permissions : quitter le salon ouvert s'il
    /// est devenu invisible, charger l'historique devenu lisible.
    fn after_permissions_change(&mut self) -> Option<Effect> {
        self.timeout_end = self.access.values().filter_map(|a| a.timeout_until).min();
        self.rebuild_unread_index();
        let reopen: Vec<u64> = self
            .chans
            .iter()
            .filter(|(id, cs)| cs.history_denied && self.can(**id, Permissions::READ_MESSAGE_HISTORY) != Verdict::Refuse)
            .map(|(id, _)| *id)
            .collect();
        for id in reopen {
            self.chans.remove(&id);
            if self.channel == Some(id) {
                self.ensure_history(id);
            }
        }
        if let Some(c) = self.channel
            && self.is_hidden(c)
        {
            self.channel = None;
            return Some(Effect::Toast(Notice::LostAccess));
        }
        None
    }

    /// Texte gardé pour un message : sa source telle quelle, sauf pour un
    /// message système sans texte (phrase dans la langue du magasin).
    pub fn render_content(&self, m: &Message) -> String {
        self.render(m).0
    }

    /// Rendu et, en second, s'il dépend de la langue : message système.
    fn render(&self, m: &Message) -> (String, bool) {
        if let Some(kind) = m.system {
            // Phrase du lot T13 (`system_msgs`), faite une fois.
            return (self.system_text(kind, m), true);
        }
        // Le reste garde sa source : balises et markdown sont mis en forme
        // par `markdown::parse_message`, une fois, à la première mise en page.
        (m.content.clone(), false)
    }

    /// Option 12 h (`true`) ou 24 h. Les balises `<t:…>` restent dans la
    /// source et suivent l'option à la mise en forme (`markdown`).
    pub fn set_clock12(&mut self, on: bool) {
        if self.clock12 == on {
            return;
        }
        self.clock12 = on;
        self.rerender();
    }

    /// Langue des textes rendus à la réception (messages système, balises).
    /// Les messages concernés sont refaits une fois, à partir de leur texte d'origine.
    pub fn set_language(&mut self, lang: Lang) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        self.rerender();
        self.members.relabel(&self.guilds, lang);
    }

    pub fn language(&self) -> Lang {
        self.lang
    }

    /// Refait les messages dont le rendu dépend de la langue ou de l'horloge,
    /// dans la fenêtre comme parmi ceux gardés pour le retour au présent.
    fn rerender(&mut self) {
        let mut redo = Vec::new();
        for (cid, cs) in &self.chans {
            for (id, raw) in &cs.stamped {
                let m = match cs.msgs.binary_search_by_key(id, |m| m.id) {
                    Ok(i) => cs.msgs.get(i),
                    Err(_) => cs.live.iter().find(|m| m.id == *id),
                };
                if let Some(m) = m {
                    redo.push((*cid, Message { content: raw.clone(), ..m.clone() }));
                }
            }
        }
        for (cid, m) in redo {
            let rendered = self.render_content(&m);
            let Some(cs) = self.chans.get_mut(&cid) else { continue };
            if let Ok(i) = cs.msgs.binary_search_by_key(&m.id, |x| x.id)
                && let Some(slot) = cs.msgs.get_mut(i)
            {
                let before = slot.heap_bytes();
                slot.content = rendered;
                let after = slot.heap_bytes();
                cs.bytes = (cs.bytes + after).saturating_sub(before);
                cs.rev.bump();
            } else if let Some(slot) = cs.live.iter_mut().find(|x| x.id == m.id) {
                let before = slot.heap_bytes();
                slot.content = rendered;
                let after = slot.heap_bytes();
                cs.bytes = (cs.bytes + after).saturating_sub(before);
            }
        }
    }

    // ------------------------------------------------------------------ navigation

    pub fn select_channel(&mut self, id: u64) {
        // Salon marqué non lu à la main (lot M), quitté ou rouvert : il se relit.
        self.reads.release();
        if self.channel != Some(id) {
            // La ligne « Nouveaux messages » ne vaut que pour une visite.
            if let Some(cs) = self.channel.and_then(|c| self.chans.get_mut(&c)) {
                cs.new_marker = None;
            }
            let marker = self.unread_from.get(&id).copied();
            self.chans.entry(id).or_default().new_marker = marker;
        }
        self.channel = Some(id);
        // Le clic sur ce serveur y reviendra (salon de serveur seulement).
        if let Some(g) = self.chan_guild.get(&id).copied() {
            // Un fil retient son salon parent : seuls les salons du serveur sont rouverts.
            let parent = self.threads.get(id).map_or(id, |t| t.parent_id);
            self.last_in_guild.set(g, parent);
        }
        // Mode discret : le salon ouvert reste non lu jusqu'au clic sur « Marquer comme lu ».
        if !self.reads.manual() {
            self.clear_unread(id);
        }
        self.ensure_history(id);
        self.chans.entry(id).or_default().last_view = Some(Instant::now());
        self.evict_old_channels();
        // MP ou groupe : y a-t-il un appel déjà en cours ?
        self.ask_call(id);
    }

    /// Ouvre la liste des messages privés.
    pub fn select_dms(&mut self) {
        self.guild = None;
        self.channel = None;
    }

    /// Ouvre un serveur et son premier salon visible. Renvoie `true` si un salon a été sélectionné.
    pub fn select_guild(&mut self, id: u64) -> bool {
        if self.guild == Some(id) {
            return false;
        }
        self.guild = Some(id);
        self.channel = None;
        // Le dernier salon consulté dans ce serveur, s'il existe encore et
        // s'ouvre (ni caché, ni catégorie, ni forum) ; sinon le premier visible.
        let openable = |c: &&super::model::Channel| c.kind != ChannelKind::Category && !c.kind.is_forum() && !self.is_hidden(c.id);
        let guild = self.guilds.iter().find(|g| g.id == id);
        let first = guild
            .and_then(|g| self.last_in_guild.get(id).and_then(|last| g.channels.iter().filter(openable).find(|c| c.id == last)))
            .or_else(|| guild.and_then(|g| g.channels.iter().find(openable)))
            .map(|c| c.id);
        match first {
            Some(c) => {
                self.select_channel(c);
                true
            }
            None => false,
        }
    }

    /// Retour de la connexion : les pages d'historique que la coupure a fait
    /// échouer (erreur de transport, pas un refus du serveur) sont redemandées
    /// une fois, sans attendre un clic sur « Réessayer ». Quelques salons au
    /// plus (une ou deux commandes chacun), le salon affiché en dernier.
    fn retry_failed_history(&mut self) {
        /// Salons redemandés au plus par reconnexion.
        const MAX_RETRIED: usize = 8;
        let transport = |p: &Option<Problem>| p.as_ref().is_some_and(|p| matches!(p, Problem::Network(_) | Problem::TooManyRequests | Problem::Http(500..)));
        let mut ids: Vec<u64> = self.chans.iter().filter(|(_, cs)| transport(&cs.error) || transport(&cs.error_newer)).map(|(id, _)| *id).collect();
        ids.sort_unstable();
        // Le salon affiché est gardé d'abord (jamais écarté par la borne), mais
        // redemandé en dernier : `rest::left_channel` retient la dernière
        // demande d'historique comme salon affiché et annule les attentes des
        // autres, donc le dernier émis doit être celui qu'on regarde.
        let shown = ids.iter().position(|id| Some(*id) == self.channel);
        if let Some(i) = shown {
            ids.swap(0, i);
        }
        ids.truncate(MAX_RETRIED);
        if shown.is_some() {
            ids.rotate_left(1);
        }
        for id in ids {
            let Some(cs) = self.chans.get(&id) else { continue };
            let (top, bottom, loaded) = (transport(&cs.error), transport(&cs.error_newer), cs.loaded);
            if top {
                if loaded {
                    self.load_older(id);
                } else {
                    self.ensure_history(id);
                }
            }
            if bottom && !self.load_newer(id) {
                self.return_to_present(id);
            }
        }
    }

    /// Demande l'historique s'il n'est ni chargé ni en cours ; sans
    /// READ_MESSAGE_HISTORY, rien n'est demandé et le salon n'affichera que
    /// les nouveaux messages.
    pub fn ensure_history(&mut self, id: u64) {
        // Un forum n'a pas de messages : la vue forum liste ses publications.
        if self.is_forum(id) {
            return;
        }
        let denied = self.can(id, Permissions::READ_MESSAGE_HISTORY) == Verdict::Refuse;
        let cs = self.chans.entry(id).or_default();
        // Historique hors ligne : affiché, et la dernière page est demandée.
        if (cs.loaded && !cs.offline) || cs.loading {
            return;
        }
        if denied {
            if std::mem::take(&mut cs.offline) {
                cs.msgs.clear();
                cs.recount();
                cs.rev.bump();
            }
            cs.history_denied = true;
            cs.loaded = true;
            cs.more = false;
            return;
        }
        cs.loading = true;
        cs.error = None;
        cs.since_ask = Some(Pending::default());
        self.outbox.push(Cmd::History { channel_id: id, before: None });
    }

    /// L'historique de ce salon peut-il être demandé ? Sans
    /// READ_MESSAGE_HISTORY, aucune page n'est demandée, dans aucun sens.
    fn history_readable(&self, channel_id: u64) -> bool {
        self.can(channel_id, Permissions::READ_MESSAGE_HISTORY) != Verdict::Refuse
            && self.chans.get(&channel_id).is_some_and(|cs| cs.loaded && !cs.history_denied)
    }

    /// Demande la page qui précède le plus ancien message en mémoire. Une
    /// seule demande à la fois, et aucune quand le début du salon est atteint.
    /// Renvoie `true` si la demande part.
    pub fn load_older(&mut self, channel_id: u64) -> bool {
        if !self.history_readable(channel_id) {
            return false;
        }
        let Some(cs) = self.chans.get_mut(&channel_id) else { return false };
        if cs.loading || cs.asked_older.is_some() || !cs.more {
            return false;
        }
        let Some(before) = cs.msgs.front().map(|m| m.id) else { return false };
        cs.asked_older = Some(before);
        cs.error = None;
        // Les suppressions arrivées pendant la requête ne doivent pas revenir.
        cs.open_own_journal();
        self.outbox.push(Cmd::History { channel_id, before: Some(before) });
        true
    }

    /// Demande la page qui suit le plus récent message en mémoire, quand la
    /// fenêtre a quitté le présent. Une seule demande à la fois.
    pub fn load_newer(&mut self, channel_id: u64) -> bool {
        if !self.history_readable(channel_id) {
            return false;
        }
        let Some(cs) = self.chans.get_mut(&channel_id) else { return false };
        if !cs.newer || cs.asked_newer.is_some() || cs.loading {
            return false;
        }
        let Some(after) = cs.msgs.back().map(|m| m.id) else { return false };
        cs.asked_newer = Some(after);
        cs.error_newer = None;
        self.outbox.push(Cmd::HistoryAfter { channel_id, after });
        true
    }

    /// « Revenir au présent » : la dernière page remplace la fenêtre remontée.
    /// Sans effet si la fenêtre touche déjà le présent ; renvoie `true` si la
    /// demande part. Une page plus ancienne en cours sera ignorée à son arrivée.
    pub fn return_to_present(&mut self, channel_id: u64) -> bool {
        if !self.history_readable(channel_id) {
            return false;
        }
        let Some(cs) = self.chans.get_mut(&channel_id) else { return false };
        // Historique hors ligne dont le rafraîchissement a échoué : « Réessayer ».
        if (!cs.newer && !cs.offline) || cs.loading {
            return false;
        }
        cs.loading = true;
        cs.error_newer = None;
        cs.since_ask = Some(Pending::default());
        self.outbox.push(Cmd::History { channel_id, before: None });
        true
    }

    /// Messages affichés (premier et dernier) : l'éviction n'y touche pas.
    pub fn set_viewing(&mut self, channel_id: u64, range: Option<(u64, u64)>) {
        if let Some(cs) = self.chans.get_mut(&channel_id) {
            cs.viewing = range;
        }
    }

    /// Libère l'historique des salons consultés il y a longtemps.
    fn evict_old_channels(&mut self) {
        self.evict(0, true);
    }

    /// Une page vient d'arriver dans `fresh` : si tous les salons ensemble
    /// dépassent [`MAX_CACHED_BYTES`], les moins récents partent (pas `fresh`).
    /// Le nombre de salons n'est vérifié qu'à l'ouverture d'un salon.
    fn evict_for_bytes(&mut self, fresh: u64) {
        self.evict(fresh, false);
    }

    /// Les salons les moins récemment consultés partent tant qu'il y a trop
    /// d'octets (ou, avec `by_count`, trop de salons) ; jamais le salon
    /// affiché, ni un salon en chargement, ni `keep`.
    fn evict(&mut self, keep: u64, by_count: bool) {
        let mut total: usize = self.chans.values().map(|cs| cs.bytes).sum();
        let over = |n: usize, total: usize| (by_count && n > MAX_CACHED_CHANNELS) || total > MAX_CACHED_BYTES;
        if !over(self.chans.len(), total) {
            return;
        }
        let mut by_age: Vec<(u64, Option<Instant>)> = self
            .chans
            .iter()
            .filter(|(id, cs)| Some(**id) != self.channel && **id != keep && !cs.loading)
            .map(|(id, cs)| (*id, cs.last_view))
            .collect();
        by_age.sort_by_key(|(_, t)| *t);
        for (id, _) in by_age {
            if !over(self.chans.len(), total) {
                break;
            }
            if let Some(cs) = self.chans.remove(&id) {
                total = total.saturating_sub(cs.bytes);
            }
        }
    }

    /// Octets de messages tenus par tous les salons (compteurs du magasin).
    pub fn cached_bytes(&self) -> usize {
        self.chans.values().map(|cs| cs.bytes).sum()
    }

    /// Vérifie les bornes de la mémoire des messages (essais et banc, jamais
    /// à l'image) : nombre de salons, messages et octets par salon, octets
    /// de tous les salons, tailles de `live`, `stamped` et `missed`. Les
    /// compteurs d'octets sont recalculés et comparés. Renvoie la première
    /// borne non tenue.
    pub fn check_bounds(&self) -> Result<(), String> {
        let loading = self.chans.values().filter(|cs| cs.loading).count();
        if self.chans.len() > MAX_CACHED_CHANNELS + loading {
            return Err(format!("{} salons gardés (au plus {MAX_CACHED_CHANNELS} + {loading} en chargement)", self.chans.len()));
        }
        let mut total = 0;
        for (id, cs) in &self.chans {
            let real: usize = cs.msgs.iter().chain(cs.live.iter()).map(Message::heap_bytes).sum();
            if real != cs.bytes {
                return Err(format!("salon {id} : compteur de {} octets, messages de {real}", cs.bytes));
            }
            total += cs.bytes;
            // Au-delà de la borne, seuls restent les messages affichés et la page
            // qui vient d'arriver (au plus `HISTORY_PAGE`, d'un bout ou de l'autre).
            let (lo, hi) = cs.viewing.unwrap_or((u64::MAX, 0));
            let outside: Vec<usize> = cs.msgs.iter().filter(|m| !(lo..=hi).contains(&m.id)).map(Message::heap_bytes).collect();
            if outside.len() > MAX_CACHED_MESSAGES + 2 * HISTORY_PAGE {
                return Err(format!("salon {id} : {} messages hors de l'affichage", outside.len()));
            }
            let page = |it: &mut dyn Iterator<Item = &usize>| it.take(HISTORY_PAGE).sum::<usize>();
            let slack = page(&mut outside.iter()).max(page(&mut outside.iter().rev()));
            let live: usize = cs.live.iter().map(Message::heap_bytes).sum();
            let counted = outside.iter().sum::<usize>() + live;
            if counted > MAX_CHAN_BYTES + slack {
                return Err(format!("salon {id} : {counted} octets hors de l'affichage (au plus {MAX_CHAN_BYTES} + {slack})"));
            }
            if cs.live.len() > HISTORY_PAGE {
                return Err(format!("salon {id} : {} messages en file", cs.live.len()));
            }
            if cs.missed.len() > MAX_MISSED {
                return Err(format!("salon {id} : {} messages manqués", cs.missed.len()));
            }
            if cs.stamped.len() > cs.msgs.len() + cs.live.len() {
                return Err(format!("salon {id} : {} textes d'origine pour {} messages", cs.stamped.len(), cs.msgs.len() + cs.live.len()));
            }
        }
        let shown = self.channel.and_then(|c| self.chans.get(&c)).map_or(0, |cs| cs.bytes);
        if total - shown > MAX_CACHED_BYTES {
            return Err(format!("{total} octets gardés (au plus {MAX_CACHED_BYTES} hors salon affiché)"));
        }
        if self.last_in_guild.len() > MAX_LAST_IN_GUILD {
            return Err(format!("{} derniers salons retenus", self.last_in_guild.len()));
        }
        Ok(())
    }

    /// (non-lu, mention) d'un serveur, sans compter les salons masqués :
    /// une seule recherche dans `unread_index`.
    pub fn guild_has_unread(&self, g: &Guild) -> (bool, bool) {
        self.unread_index.get(&g.id).map_or((false, false), |(u, m)| (*u > 0, *m > 0))
    }

    /// Mentions non lues visibles d'un serveur, somme des comptes de ses salons (pastille du rail et des dossiers).
    pub fn guild_mentions(&self, id: u64) -> u32 {
        self.unread_index.get(&id).map_or(0, |(_, m)| *m)
    }

    /// Mentions non lues de tout le compte (titre de la fenêtre, icône, bouton de la barre des
    /// tâches) : somme des comptes des salons mentionnés, hors salons masqués. L'ensemble est
    /// court, rien n'est alloué.
    pub fn mention_total(&self) -> u32 {
        self.mentioned.iter().filter(|c| !self.is_hidden(**c)).map(|c| self.mention_count(*c)).fold(0, u32::saturating_add)
    }

    pub fn unread(&self) -> &HashSet<u64> {
        &self.unread
    }

    pub fn mentioned(&self) -> &HashSet<u64> {
        &self.mentioned
    }

    /// Mentions non lues de ce salon (0 s'il n'est pas mentionné, 1 au moins sinon).
    pub fn mention_count(&self, channel: u64) -> u32 {
        if self.mentioned.contains(&channel) { self.mention_counts.get(&channel).copied().unwrap_or(1).max(1) } else { 0 }
    }

    /// Compte de mentions annoncé par Discord pour un salon déjà marqué.
    pub(super) fn set_mention_count(&mut self, channel: u64, n: u32) {
        if n > 0 && self.mentioned.contains(&channel) {
            self.unread_rev.bump();
            let old = self.mention_count(channel);
            self.mention_counts.insert(channel, n);
            // La pastille du serveur suit : elle somme les comptes de ses salons.
            if let Some(g) = self.counted_in(channel)
                && let Some(e) = self.unread_index.get_mut(&g)
            {
                e.1 = e.1.saturating_sub(old).saturating_add(n);
            }
        }
    }

    /// Serveur dont les pastilles comptent ce salon (aucun s'il est masqué ou privé).
    fn counted_in(&self, c: u64) -> Option<u64> {
        let g = self.guild_id_of_channel(c)?;
        (!self.is_hidden(c)).then_some(g)
    }

    fn mark_unread(&mut self, c: u64, ping: bool) {
        let g = self.counted_in(c);
        let new_unread = self.unread.insert(c);
        if ping {
            self.mentioned.insert(c);
        }
        if new_unread || ping {
            self.unread_rev.bump();
        }
        if ping {
            let n = self.mention_counts.entry(c).or_insert(0);
            *n = n.saturating_add(1);
        }
        // La pastille d'un serveur compte les mentions : chaque ping en ajoute une.
        if let Some(g) = g
            && (new_unread || ping)
        {
            let e = self.unread_index.entry(g).or_default();
            e.0 += u32::from(new_unread);
            e.1 = e.1.saturating_add(u32::from(ping));
        }
    }

    pub(super) fn clear_unread(&mut self, c: u64) {
        self.unread_from.remove(&c);
        let g = self.counted_in(c);
        // Compte retiré de la pastille du serveur : lu avant d'oublier celui du salon.
        let mentions = self.mention_count(c);
        self.mention_counts.remove(&c);
        let (was_unread, was_ping) = (self.unread.remove(&c), self.mentioned.remove(&c));
        if was_unread || was_ping {
            self.unread_rev.bump();
        }
        if let Some(g) = g
            && let Some(e) = self.unread_index.get_mut(&g)
        {
            e.0 = e.0.saturating_sub(u32::from(was_unread));
            e.1 = e.1.saturating_sub(mentions);
            if *e == (0, 0) {
                self.unread_index.remove(&g);
            }
        }
    }

    /// Reconstruit `unread_index` (après un changement de permissions ou de
    /// salons) : parcourt les non-lus, pas les salons.
    pub(super) fn rebuild_unread_index(&mut self) {
        #[cfg(test)]
        self.probes.unread_rebuilds.set(self.probes.unread_rebuilds.get() + 1);
        let mut index: HashMap<u64, (u32, u32)> = HashMap::new();
        for c in &self.unread {
            if let Some(g) = self.counted_in(*c) {
                index.entry(g).or_default().0 += 1;
            }
        }
        for c in &self.mentioned {
            if let Some(g) = self.counted_in(*c) {
                let e = index.entry(g).or_default();
                e.1 = e.1.saturating_add(self.mention_count(*c));
            }
        }
        self.unread_index = index;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::notice::SystemKind;
    use crate::state::event::DmKnown;
    use crate::i18n;
    use crate::state::model::{Channel, ChannelKind};

    const CHAN: u64 = 100;
    const ME: u64 = 1;

    #[test]
    fn unread_summary_is_logged_once_per_ready_or_update() {
        use crate::state::usersettings::AccountEvent as A;
        use crate::state::usersettings::notif::GuildNotif;
        assert!(logs_unread_summary(&A::GuildSettings { all: Vec::new(), partial: false }));
        assert!(logs_unread_summary(&A::NotificationFlags { flags: 48, from_ready: false }));
        assert!(!logs_unread_summary(&A::NotificationFlags { flags: 16, from_ready: true }));
        assert!(!logs_unread_summary(&A::GuildSettingsUpdate(GuildNotif::new(Some(1)))));
        assert!(!logs_unread_summary(&A::Proto { bytes: None, partial: false }));
    }

    /// Heure rendue en français (langue du magasin par défaut).
    fn clock(ms: i64, full: bool, h24: bool) -> String {
        i18n::time::clock(Lang::Fr, ms, full, h24)
    }

    /// Ce qui est rendu à la réception suit la langue : refait une fois au
    /// changement (message système) ; la source des autres reste telle
    /// quelle (balises mises en mots par `markdown`, à l'affichage).
    #[test]
    fn language_change_rerenders_received_texts_once() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let mut joined = msg(13, CHAN, 2, "");
        joined.system = Some(SystemKind::Joined);
        s.apply(Event::History {
            channel_id: CHAN,
            before: None,
            messages: vec![msg(10, CHAN, 2, "rdv <t:1700000000> ok"), msg(11, CHAN, 2, "<@77> et <@&5> dans <#555>"), msg(12, CHAN, 2, "texte simple"), joined],
        });
        let content = |s: &Store, id: u64| s.chans[&CHAN].msgs.iter().find(|m| m.id == id).map(|m| m.content.clone()).unwrap_or_default();
        assert_eq!(content(&s, 11), "<@77> et <@&5> dans <#555>");
        assert_eq!(content(&s, 13), crate::state::system_msgs::text(Lang::Fr, SystemKind::Joined, &msg(13, CHAN, 2, ""), Default::default()));
        let rev = s.chans[&CHAN].rev;
        s.set_language(Lang::En);
        assert_eq!(content(&s, 10), "rdv <t:1700000000> ok");
        assert_eq!(content(&s, 11), "<@77> et <@&5> dans <#555>");
        assert_eq!(content(&s, 12), "texte simple");
        assert_eq!(content(&s, 13), crate::state::system_msgs::text(Lang::En, SystemKind::Joined, &msg(13, CHAN, 2, ""), Default::default()));
        assert_ne!(s.chans[&CHAN].rev, rev, "les hauteurs seront refaites");
        let rev = s.chans[&CHAN].rev;
        s.set_language(Lang::En);
        assert_eq!(s.chans[&CHAN].rev, rev, "même langue : rien n'est refait");
        // Arrivé après le changement : directement dans la nouvelle langue.
        let mut pinned = msg(14, CHAN, 2, "");
        pinned.system = Some(SystemKind::Pinned);
        s.apply(Event::MessageCreate(pinned));
        assert_eq!(content(&s, 14), crate::state::system_msgs::text(Lang::En, SystemKind::Pinned, &msg(14, CHAN, 2, ""), Default::default()));
        s.set_language(Lang::Fr);
        assert_eq!(content(&s, 14), crate::state::system_msgs::text(Lang::Fr, SystemKind::Pinned, &msg(14, CHAN, 2, ""), Default::default()));
        assert_eq!(content(&s, 10), "rdv <t:1700000000> ok");
        assert_eq!(content(&s, 11), "<@77> et <@&5> dans <#555>");
    }

    /// Commandes sans leur nonce (choisi d'après l'heure).
    fn no_nonce(cmds: Vec<Cmd>) -> Vec<Cmd> {
        cmds.into_iter()
            .map(|c| match c {
                Cmd::Send { channel_id, content, .. } => Cmd::Send { channel_id, content, nonce: 0 },
                other => other,
            })
            .collect()
    }

    fn sent_nonce(s: &mut Store) -> u64 {
        match s.take_commands().as_slice() {
            [Cmd::Send { nonce, .. }] => *nonce,
            other => panic!("un envoi attendu : {other:?}"),
        }
    }

    #[test]
    fn nonces_are_unique_increasing_and_short() {
        let mut s = Store::new();
        let mut last = 0;
        for _ in 0..100 {
            assert!(s.send_message(CHAN, "x".into()));
            let n = sent_nonce(&mut s);
            assert!(n > last && n.to_string().len() <= 25);
            last = n;
        }
    }

    #[test]
    fn failed_send_keeps_the_text_until_retried_or_discarded() {
        let mut s = Store::new();
        assert!(s.send_message(CHAN, "important".into()));
        let nonce = sent_nonce(&mut s);
        let eff = s.apply(Event::SendError { channel_id: CHAN, nonce, content: "important".into(), error: Problem::Api("Trop de requêtes".into()), forbidden: false });
        assert_eq!(eff, Some(Effect::Toast(Notice::NotSent(Problem::Api("Trop de requêtes".into())))));
        assert_eq!(s.unsent[&CHAN], vec![Unsent { nonce, content: "important".into(), state: UnsentState::Failed(Problem::Api("Trop de requêtes".into())) }]);
        // Réessayer : même texte, même nonce ; un second clic ne renvoie rien.
        assert!(s.retry_unsent(CHAN, nonce));
        assert!(!s.retry_unsent(CHAN, nonce));
        assert_eq!(s.take_commands(), vec![Cmd::Send { channel_id: CHAN, content: "important".into(), nonce }]);
        assert_eq!(s.unsent[&CHAN][0].state, UnsentState::Retrying);
        // Nouvel échec : la même entrée, pas de doublon.
        s.apply(Event::SendError { channel_id: CHAN, nonce, content: "important".into(), error: Problem::Api("Réseau".into()), forbidden: false });
        assert_eq!(s.unsent[&CHAN].len(), 1);
        // Confirmé : retiré.
        s.apply(Event::SendConfirmed { channel_id: CHAN, nonce });
        assert!(!s.unsent.contains_key(&CHAN));
        // Supprimer.
        s.apply(Event::SendUnconfirmed { channel_id: CHAN, nonce: 7, content: "peut-être".into() });
        assert_eq!(s.unsent[&CHAN][0].state, UnsentState::Unconfirmed);
        s.discard_unsent(CHAN, 7);
        assert!(s.unsent.is_empty());
    }

    #[test]
    fn unsent_messages_are_bounded() {
        let mut s = Store::new();
        for c in 0..MAX_UNSENT_CHANNELS as u64 + 5 {
            for n in 0..MAX_UNSENT_PER_CHANNEL as u64 + 5 {
                s.apply(Event::SendError { channel_id: c, nonce: c * 1000 + n, content: "x".into(), error: Problem::Api("e".into()), forbidden: false });
            }
        }
        assert!(s.unsent.len() <= MAX_UNSENT_CHANNELS);
        assert!(s.unsent.values().all(|l| l.len() <= MAX_UNSENT_PER_CHANNEL));
        // Les plus récents sont gardés.
        assert!(s.unsent.contains_key(&(MAX_UNSENT_CHANNELS as u64 + 4)));
    }

    #[test]
    fn cancelled_history_leaves_no_error() {
        let mut s = Store::new();
        s.ensure_history(CHAN);
        s.take_commands();
        s.apply(Event::HistoryCancelled { channel_id: CHAN, before: None, after: None });
        let cs = &s.chans[&CHAN];
        assert!(!cs.loading && cs.error.is_none() && !cs.loaded);
        // Rouvert : redemandé.
        s.ensure_history(CHAN);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
    }

    /// Lot L115 : « le bas du salon est à l'écran » (son du salon ouvert).
    #[test]
    fn at_latest_needs_the_bottom_on_screen() {
        let mut cs = ChanState::default();
        assert!(!cs.at_latest(), "salon pas encore chargé");
        cs.loaded = true;
        assert!(cs.at_latest(), "salon chargé et vide : son premier message arrive sous les yeux");
        cs.msgs.extend([msg(10, CHAN, 2, "a"), msg(11, CHAN, 2, "b"), msg(12, CHAN, 2, "c")]);
        assert!(!cs.at_latest(), "rien d'affiché");
        cs.viewing = Some((10, 12));
        assert!(cs.at_latest(), "le dernier message est affiché");
        cs.viewing = Some((10, 11));
        assert!(!cs.at_latest(), "on lit plus haut");
        cs.viewing = Some((10, 12));
        cs.newer = true;
        assert!(!cs.at_latest(), "des messages plus récents ne sont plus en mémoire");
    }

    fn msg(id: u64, channel_id: u64, author_id: u64, content: &str) -> Message {
        Message {
            id,
            channel_id,
            guild_id: Some(9),
            author_id,
            author: format!("u{author_id}"),
            author_avatar: crate::state::model::Avatar::default_for(author_id),
            content: content.into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    /// Les balises `<t:…>` restent dans la source : l'option 12 h ne refait
    /// rien dans le magasin, elle s'applique à la mise en forme.
    #[test]
    fn clock_option_leaves_sources_untouched() {
        let ms = 1_700_000_000_000;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        s.apply(Event::History { channel_id: CHAN, before: None, messages: vec![msg(10, CHAN, 2, "rdv <t:1700000000:t> ok"), msg(11, CHAN, 2, "sans heure")] });
        s.apply(Event::MessageCreate(msg(12, CHAN, 2, "<t:1700000000>")));
        let rev = s.chans[&CHAN].rev;
        s.set_clock12(true);
        assert_eq!(s.chans[&CHAN].rev, rev);
        assert!(s.chans[&CHAN].stamped.is_empty());
        let m = &s.chans[&CHAN].msgs[0];
        assert_eq!(m.content, "rdv <t:1700000000:t> ok");
        let shown = |h24: bool| -> String {
            let doc = crate::state::markdown::parse_message(&s, m, Lang::Fr, h24);
            doc.blocks.iter().flat_map(|b| b.spans.iter().map(|sp| sp.text.as_str())).collect()
        };
        assert_eq!(shown(false), format!("rdv {} ok", clock(ms, false, false)));
        assert_eq!(shown(true), format!("rdv {} ok", clock(ms, false, true)));
    }

    fn store() -> Store {
        let mut s = Store::new();
        s.me = Some(User::new(ME, "moi".into()));
        s.guilds.push(Guild {
            id: 9,
            name: "G".into(),
            channels: vec![Channel { id: CHAN, name: "général".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 }],
            owner_id: None,
            roles: Vec::new(),
            me: None,
            roles_unreadable: false,
            icon: None,
            emojis: Vec::new(),
            premium_tier: 0,
            boosts: 0,
            banner: None, tag: None,
            default_level: Default::default(),
        });
        s.refresh_permissions();
        s
    }

    fn ids(s: &Store, ch: u64) -> Vec<u64> {
        s.chans[&ch].msgs.iter().map(|m| m.id).collect()
    }

    fn history(s: &mut Store, before: Option<u64>, range: std::ops::Range<u64>) -> Option<Effect> {
        let messages = range.map(|i| msg(i, CHAN, 2, "x")).collect();
        s.apply(Event::History { channel_id: CHAN, before, messages })
    }

    // ------------------------------------------------------------ texte des messages

    /// Texte mis en forme d'un message reçu, mentions mises en mots par le magasin.
    fn render(s: &Store, content: &str, mentions: Vec<(u64, String)>) -> String {
        let mut m = msg(1, CHAN, 2, content);
        m.mentions = mentions;
        m.guild_id = Some(9);
        let doc = crate::state::markdown::parse_message(s, &m, Lang::Fr, true);
        doc.blocks.iter().flat_map(|b| b.spans.iter().map(|sp| sp.text.as_str())).collect()
    }

    /// Le magasin garde la source telle quelle (copie, modification) ; seule la mise en forme la remplace.
    #[test]
    fn source_is_kept_as_received() {
        let s = store();
        let m = msg(1, CHAN, 2, "**salut** <@42> <t:1700000000>");
        assert_eq!(s.render_content(&m), "**salut** <@42> <t:1700000000>");
    }

    #[test]
    fn render_user_mentions() {
        let s = store();
        let men = vec![(42, "Alice".to_string())];
        assert_eq!(render(&s, "salut <@42> !", men.clone()), "salut @Alice !");
        assert_eq!(render(&s, "<@!42>", men.clone()), "@Alice");
        assert_eq!(render(&s, "<@77>", men), "@utilisateur");
        assert_eq!(render(&s, "<@&5> go", vec![]), "@rôle go");
    }

    #[test]
    fn render_roles_with_their_color() {
        let mut s = store();
        s.guilds[0].roles.push(crate::state::model::Role { id: 5, name: "Modo".into(), color: 0x3498db, position: 1, permissions: Permissions::NONE, mentionable: false });
        let mut m = msg(1, CHAN, 2, "<@&5>");
        m.guild_id = Some(9);
        let doc = crate::state::markdown::parse_message(&s, &m, Lang::Fr, true);
        let span = &doc.blocks[0].spans[0];
        assert_eq!(span.text, "@Modo");
        assert_eq!(span.kind, crate::state::markdown::SpanKind::Mention(crate::state::markdown::Mention::Role { id: 5, color: 0x3498db }));
    }

    #[test]
    fn render_channels() {
        let s = store();
        assert_eq!(render(&s, "voir <#100>", vec![]), "voir #général");
        assert_eq!(render(&s, "voir <#555>", vec![]), "voir #salon");
    }

    #[test]
    fn render_custom_emojis() {
        let s = store();
        assert_eq!(render(&s, "<:rust:123> et <a:dance:456>", vec![]), ":rust: et :dance:");
    }

    #[test]
    fn render_timestamps() {
        let s = store();
        let ms = 1_700_000_000_000;
        let long = i18n::time::stamp(Lang::Fr, ms, now_ms(), 'f', true);
        assert_eq!(render(&s, "le <t:1700000000:f>", vec![]), format!("le {long}"));
        assert_eq!(render(&s, "<t:1700000000>", vec![]), long);
        assert_eq!(render(&s, "<t:1700000000:t>", vec![]), clock(ms, false, true));
        // Valeur qui déborderait en millisecondes : laissée telle quelle, sans paniquer.
        assert_eq!(render(&s, "<t:9223372036854775807>", vec![]), "<t:9223372036854775807>");
    }

    #[test]
    fn render_unknown_and_unclosed_tags() {
        let s = store();
        assert_eq!(render(&s, "a <b> c", vec![]), "a <b> c");
        assert_eq!(render(&s, "2 < 3 et <@42", vec![]), "2 < 3 et <@42");
        assert_eq!(render(&s, "<#100> puis <", vec![]), "#général puis <");
        assert_eq!(render(&s, "<>", vec![]), "<>");
    }

    // ------------------------------------------------------------ apply

    #[test]
    fn history_initial_loads_and_scrolls_when_selected() {
        let mut s = store();
        s.select_channel(CHAN);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        assert!(s.chans[&CHAN].loading);

        let eff = history(&mut s, None, 1..(HISTORY_PAGE as u64 + 1));
        assert_eq!(eff, Some(Effect::ScrollToBottom));
        let cs = &s.chans[&CHAN];
        assert!(cs.loaded && !cs.loading && cs.more);
        assert_eq!(cs.msgs.len(), HISTORY_PAGE);
    }

    #[test]
    fn history_initial_not_selected_no_scroll_and_short_page() {
        let mut s = store();
        let eff = history(&mut s, None, 1..4);
        assert_eq!(eff, None);
        assert!(!s.chans[&CHAN].more);
        assert_eq!(ids(&s, CHAN), vec![1, 2, 3]);
    }

    #[test]
    fn history_before_prepends_in_order() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        history(&mut s, None, 1000..1000 + page);
        assert!(s.load_older(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: Some(1000) }]);
        assert!(s.chans[&CHAN].loading_older());
        // Désordre et doublon reçus : remis en ordre, doublon ignoré.
        let messages = vec![msg(7, CHAN, 2, "x"), msg(5, CHAN, 2, "x"), msg(6, CHAN, 2, "x"), msg(1000, CHAN, 2, "x")];
        let eff = s.apply(Event::History { channel_id: CHAN, before: Some(1000), messages });
        assert_eq!(eff, None);
        assert_eq!(ids(&s, CHAN)[..5], [5, 6, 7, 1000, 1001]);
        assert_eq!(s.chans[&CHAN].msgs.len(), HISTORY_PAGE + 3);
        assert!(!s.chans[&CHAN].loading_older());
        assert!(!s.chans[&CHAN].more);
        // Début du salon atteint : plus aucune demande.
        assert!(!s.load_older(CHAN));
        assert!(s.take_commands().is_empty());
    }

    /// Page d'historique ratée pendant une coupure : redemandée une fois au
    /// retour de la connexion ; un refus du serveur, lui, n'est pas retenté.
    #[test]
    fn a_page_lost_to_a_cut_is_asked_again_when_the_connection_returns() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: Problem::Network("coupé".into()) });
        assert!(s.chans[&CHAN].error.is_some());
        s.apply(Event::Status(Status::Resuming));
        assert!(s.take_commands().is_empty());
        s.apply(Event::Status(Status::Connected));
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        assert!(s.chans[&CHAN].error.is_none() && s.chans[&CHAN].loading);
        // Encore ratée : pas de boucle, il faut une nouvelle coupure.
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: Problem::Network("coupé".into()) });
        s.apply(Event::Status(Status::Connected));
        assert!(s.take_commands().is_empty());
        // Refus du serveur : jamais redemandé.
        s.chans.entry(CHAN).or_default().error = Some(Problem::Forbidden);
        s.apply(Event::Status(Status::Resuming));
        s.apply(Event::Status(Status::Connected));
        assert!(s.take_commands().is_empty());
    }

    /// Deux salons en erreur de transport : le salon affiché est redemandé en
    /// dernier, car le réseau tient la dernière demande pour le salon affiché
    /// et annule les attentes des autres.
    #[test]
    fn the_shown_channel_is_asked_last_when_the_connection_returns() {
        let mut s = store();
        for id in [50, 200] {
            s.guilds[0].channels.push(Channel { id, name: id.to_string(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 });
        }
        s.select_channel(CHAN);
        s.take_commands();
        for id in [50, CHAN, 200] {
            let cs = s.chans.entry(id).or_default();
            cs.error = Some(Problem::Network("coupé".into()));
            cs.loading = false;
        }
        s.apply(Event::Status(Status::Resuming));
        s.apply(Event::Status(Status::Connected));
        let asked: Vec<u64> = s.take_commands().into_iter().filter_map(|c| if let Cmd::History { channel_id, .. } = c { Some(channel_id) } else { None }).collect();
        assert_eq!(asked, vec![50, 200, CHAN]);
    }

    /// Chargement de l'historique ancien : une seule demande à la fois, et
    /// aucune nouvelle tant que la précédente n'a pas abouti (même en échec).
    #[test]
    fn load_older_is_requested_once() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        history(&mut s, None, 1000..1000 + page);
        for _ in 0..5 {
            s.load_older(CHAN);
        }
        assert_eq!(s.take_commands().len(), 1);
        s.apply(Event::HistoryError { channel_id: CHAN, before: Some(1000), after: None, error: Problem::Api("oups".into()) });
        assert!(!s.chans[&CHAN].loading_older());
        assert_eq!(s.chans[&CHAN].error.as_ref(), Some(&Problem::Api("oups".into())));
        // « Réessayer » : une nouvelle demande, une seule.
        assert!(s.load_older(CHAN));
        assert!(!s.load_older(CHAN));
        assert_eq!(s.take_commands().len(), 1);
        assert!(s.chans[&CHAN].error.is_none());
        // Salon inconnu ou pas encore chargé : rien.
        assert!(!s.load_older(4242));
    }

    /// Fenêtre glissante : en remontant loin, les plus récents (non affichés)
    /// sont évincés et rechargés en redescendant ; la mémoire reste bornée.
    #[test]
    fn cache_window_slides_both_ways() {
        let page = HISTORY_PAGE as u64;
        let max = MAX_CACHED_MESSAGES;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let top = 1_000_000;
        history(&mut s, None, top..top + page);
        // Remonte 20 pages : jamais plus de `max` messages en mémoire.
        for k in 1..=20u64 {
            let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
            let first = s.chans[&CHAN].msgs.front().map(|m| m.id);
            s.set_viewing(CHAN, first.map(|f| (f, f + 3)));
            assert!(s.load_older(CHAN), "page {k}");
            let cmds = s.take_commands();
            assert_eq!(cmds, vec![Cmd::History { channel_id: CHAN, before: Some(front) }]);
            history(&mut s, Some(front), front - page..front);
            let cs = &s.chans[&CHAN];
            assert!(cs.msgs.len() <= max, "{}", cs.msgs.len());
            // Les messages affichés restent.
            assert!(first.is_some_and(|f| cs.contains(f)));
        }
        let cs = &s.chans[&CHAN];
        assert!(cs.newer, "les plus récents ont été évincés");
        assert_eq!(cs.msgs.len(), max);
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(top + page - 1 - (21 * page - max as u64)));
        // Un message en direct pendant ce temps : compté, pas ajouté au milieu.
        s.apply(Event::MessageCreate(msg(top + page + 5, CHAN, 2, "direct")));
        assert_eq!(s.chans[&CHAN].missed(), 1);
        assert!(!s.chans[&CHAN].contains(top + page + 5));
        // Redescente : page suivante demandée, une à la fois.
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        let last = s.chans[&CHAN].msgs.back().map(|m| m.id);
        s.set_viewing(CHAN, last.map(|l| (l - 3, l)));
        assert!(s.load_newer(CHAN));
        assert!(!s.load_newer(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::HistoryAfter { channel_id: CHAN, after: back }]);
        let next: Vec<Message> = (back + 1..back + 1 + page).rev().map(|i| msg(i, CHAN, 2, "x")).collect();
        s.apply(Event::HistoryAfter { channel_id: CHAN, after: back, messages: next });
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs.len(), max);
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(back + page));
        assert!(cs.more, "les plus anciens sont repartis");
        assert!(cs.newer);
        assert!(cs.msgs.iter().zip(cs.msgs.iter().skip(1)).all(|(a, b)| a.id < b.id));
        // Dernière page (incomplète) : retour au présent, message en direct compris.
        // Pages suivantes jusqu'à une page incomplète (ici vide).
        let mut pages = 0;
        while s.chans[&CHAN].newer {
            pages += 1;
            assert!(pages < 30);
            let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
            let last = s.chans[&CHAN].msgs.back().map(|m| m.id);
            s.set_viewing(CHAN, last.map(|l| (l - 3, l)));
            assert!(s.load_newer(CHAN));
            s.take_commands();
            let next: Vec<Message> = (back + 1..(back + 1 + page).min(top + page)).map(|i| msg(i, CHAN, 2, "x")).collect();
            s.apply(Event::HistoryAfter { channel_id: CHAN, after: back, messages: next });
            assert!(s.chans[&CHAN].msgs.len() <= max);
        }
        let cs = &s.chans[&CHAN];
        assert!(!cs.newer);
        assert_eq!(cs.missed(), 0);
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(top + page + 5));
        assert!(cs.msgs.len() <= max);
        assert!(!s.load_newer(CHAN));
    }

    /// « Revenir au présent » : la dernière page remplace la fenêtre.
    #[test]
    fn return_to_present_reloads_latest_page() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..4);
        assert!(!s.return_to_present(CHAN), "déjà au présent");
        if let Some(c) = s.chans.get_mut(&CHAN) {
            c.newer = true;
        }
        assert!(s.return_to_present(CHAN));
        assert!(!s.return_to_present(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        assert_eq!(history(&mut s, None, 50..53), Some(Effect::ScrollToBottom));
        assert!(!s.chans[&CHAN].newer);
        assert_eq!(ids(&s, CHAN), vec![50, 51, 52]);
    }

    /// Un message en direct affiché en haut de la fenêtre pleine n'est pas
    /// évincé : c'est le plus récent qui part, et la fenêtre quitte le présent.
    #[test]
    fn live_overflow_keeps_viewed_messages() {
        let mut s = store();
        history(&mut s, None, 1..(MAX_CACHED_MESSAGES as u64 + 1));
        s.set_viewing(CHAN, Some((1, 5)));
        s.apply(Event::MessageCreate(msg(10_000, CHAN, 2, "x")));
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs.front().map(|m| m.id), Some(1));
        assert_eq!(cs.msgs.len(), MAX_CACHED_MESSAGES);
        assert!(cs.newer);
        // Le message arrivé (sorti aussitôt de la fenêtre) est compté comme manqué.
        assert_eq!(cs.missed(), 1);
        // Rien d'affiché : le plus ancien part, comme avant.
        let mut s = store();
        history(&mut s, None, 1..(MAX_CACHED_MESSAGES as u64 + 1));
        s.apply(Event::MessageCreate(msg(10_000, CHAN, 2, "x")));
        assert_eq!(s.chans[&CHAN].msgs.front().map(|m| m.id), Some(2));
        assert!(!s.chans[&CHAN].newer);
    }

    /// Remonte la fenêtre de `pages` pages (vue en haut) : les plus récents sont évincés.
    fn climb(s: &mut Store, pages: usize) {
        let page = HISTORY_PAGE as u64;
        for _ in 0..pages {
            let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
            s.set_viewing(CHAN, Some((front, front + 3)));
            assert!(s.load_older(CHAN));
            s.take_commands();
            history(s, Some(front), front - page..front);
        }
    }

    /// Un message parti reste « en cours d'envoi » (montré estompé) jusqu'à
    /// sa confirmation, son refus, ou son retour par la passerelle ; borné.
    #[test]
    fn sending_messages_are_tracked_until_they_land() {
        let mut s = store();
        s.select_channel(CHAN);
        assert!(s.send_message(CHAN, "un".into()) && s.send_message(CHAN, "deux".into()) && s.send_message(CHAN, "trois".into()));
        let nonces: Vec<u64> = s.sending.iter().map(|x| x.1).collect();
        assert_eq!(s.sending.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["un", "deux", "trois"]);
        s.apply(Event::SendConfirmed { channel_id: CHAN, nonce: nonces[0] });
        s.apply(Event::MessageCreate(msg(9_000_001, CHAN, ME, "deux")));
        assert_eq!(s.sending.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), ["trois"], "confirmé, puis revenu par la passerelle");
        s.apply(Event::SendUnconfirmed { channel_id: CHAN, nonce: nonces[2], content: "trois".into() });
        assert!(s.sending.is_empty(), "non confirmé : il passe dans les messages non envoyés");
        for i in 0..(MAX_SENDING + 5) {
            s.send_message(CHAN, format!("m{i}"));
        }
        assert_eq!(s.sending.len(), MAX_SENDING);
    }

    /// Envoyer un message depuis une fenêtre remontée loin : le présent est
    /// rechargé et le message envoyé y apparaît.
    #[test]
    fn sending_from_far_up_returns_to_present() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let top = 1_000_000;
        history(&mut s, None, top..top + page);
        climb(&mut s, 12);
        assert!(s.chans[&CHAN].newer);
        assert!(s.send_message(CHAN, "coucou".into()));
        assert_eq!(no_nonce(s.take_commands()), vec![Cmd::Send { channel_id: CHAN, content: "coucou".into(), nonce: 0 }, Cmd::History { channel_id: CHAN, before: None }]);
        // Mon message arrive avant la page : gardé, sans compter comme manqué.
        s.apply(Event::MessageCreate(msg(top + page + 1, CHAN, ME, "coucou")));
        assert_eq!(s.chans[&CHAN].missed(), 0);
        assert_eq!(history(&mut s, None, top..top + page), Some(Effect::ScrollToBottom));
        let cs = &s.chans[&CHAN];
        assert!(!cs.newer);
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(top + page + 1));
        // Au présent, l'envoi ne recharge rien.
        assert!(s.send_message(CHAN, "encore".into()));
        assert_eq!(s.take_commands().len(), 1);
    }

    /// Chaque sens a son état : un échec vers le présent ne bloque pas le
    /// passé et s'affiche en bas ; chaque drapeau n'est levé que par la
    /// réponse de sa propre demande.
    /// Demandes annulées (salon quitté) : chacune ne termine que son propre
    /// chargement, passé ou présent, sans afficher d'erreur ; une annulation
    /// périmée ne change rien.
    #[test]
    fn cancelled_pages_end_only_their_own_loading() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let top = 1_000_000;
        history(&mut s, None, top..top + page);
        climb(&mut s, 12);
        let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        s.set_viewing(CHAN, Some((front + 100, front + 103)));
        assert!(s.load_older(CHAN) && s.load_newer(CHAN));
        s.take_commands();
        // Annulation d'une autre demande : rien ne change.
        s.apply(Event::HistoryCancelled { channel_id: CHAN, before: Some(front + 1), after: None });
        assert!(s.chans[&CHAN].loading_older() && s.chans[&CHAN].loading_newer());
        // Vers le présent : seul le bas se termine.
        s.apply(Event::HistoryCancelled { channel_id: CHAN, before: None, after: Some(back) });
        let cs = &s.chans[&CHAN];
        assert!(cs.loading_older() && !cs.loading_newer());
        // Vers le passé : le haut se termine.
        s.apply(Event::HistoryCancelled { channel_id: CHAN, before: Some(front), after: None });
        let cs = &s.chans[&CHAN];
        assert!(!cs.loading_older() && !cs.loading_newer() && !cs.loading);
        assert!(cs.error.is_none() && cs.error_newer.is_none());
        // Les deux sens sont redemandés au retour.
        assert!(s.load_older(CHAN) && s.load_newer(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: Some(front) }, Cmd::HistoryAfter { channel_id: CHAN, after: back }]);
        // Retour au présent annulé : terminé, sans erreur.
        assert!(s.return_to_present(CHAN));
        s.apply(Event::HistoryCancelled { channel_id: CHAN, before: None, after: None });
        let cs = &s.chans[&CHAN];
        assert!(!cs.loading && cs.error.is_none() && cs.error_newer.is_none());
    }

    #[test]
    fn history_errors_are_per_direction() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let top = 1_000_000;
        history(&mut s, None, top..top + page);
        climb(&mut s, 12);
        let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        s.set_viewing(CHAN, Some((front + 100, front + 103)));
        assert!(s.load_older(CHAN));
        assert!(s.load_newer(CHAN));
        assert!(!s.load_older(CHAN), "une à la fois vers le passé");
        s.take_commands();
        // L'échec de la page plus récente ne termine que celle-là.
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: Some(back), error: Problem::Api("réseau".into()) });
        let cs = &s.chans[&CHAN];
        assert!(cs.loading_older() && !cs.loading_newer());
        assert_eq!((cs.error.as_ref(), cs.error_newer.as_ref()), (None, Some(&Problem::Api("réseau".into()))));
        assert!(!s.load_older(CHAN), "toujours une seule vers le passé");
        // Un échec d'une autre demande (repère différent) ne change rien.
        s.apply(Event::HistoryError { channel_id: CHAN, before: Some(front + 1), after: None, error: Problem::Api("autre".into()) });
        assert!(s.chans[&CHAN].loading_older());
        // La page plus ancienne arrive : le passé continue malgré l'erreur du bas.
        history(&mut s, Some(front), front - page..front);
        assert!(!s.chans[&CHAN].loading_older());
        assert_eq!(s.chans[&CHAN].error_newer.as_ref(), Some(&Problem::Api("réseau".into())));
        // « Réessayer » du bas : la page plus récente, depuis le bord actuel.
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        assert!(s.load_newer(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::HistoryAfter { channel_id: CHAN, after: back }]);
        assert!(s.chans[&CHAN].error_newer.is_none());
        // Échec du retour au présent : affiché en bas aussi.
        s.apply(Event::HistoryAfter { channel_id: CHAN, after: back, messages: Vec::new() });
        assert!(!s.chans[&CHAN].newer);
        let mut s2 = store();
        s2.select_channel(CHAN);
        s2.take_commands();
        history(&mut s2, None, top..top + page);
        climb(&mut s2, 12);
        assert!(s2.return_to_present(CHAN));
        s2.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: Problem::Api("panne".into()) });
        let cs = &s2.chans[&CHAN];
        assert!(!cs.loading && cs.loaded);
        assert_eq!((cs.error.as_ref(), cs.error_newer.as_ref()), (None, Some(&Problem::Api("panne".into()))));
    }

    /// Une page qui arrive après un READY ou un retour au présent, ou dont le
    /// repère n'est plus le bord de la fenêtre, est ignorée : rien n'est collé
    /// au mauvais endroit.
    #[test]
    fn stale_pages_are_ignored() {
        let page = HISTORY_PAGE as u64;
        let top = 1_000_000;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, top..top + page);
        assert!(s.load_older(CHAN));
        s.take_commands();
        // READY : salon vidé puis rechargé.
        s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds: s.guilds.clone(), dms: Vec::new() });
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        history(&mut s, None, top + 10..top + 10 + page);
        let before = ids(&s, CHAN);
        // L'ancienne page arrive : ignorée (ni collée, ni comptée comme réponse).
        history(&mut s, Some(top), top - page..top);
        assert_eq!(ids(&s, CHAN), before);
        assert!(s.load_older(CHAN), "la nouvelle fenêtre peut demander sa page");
        s.take_commands();
        history(&mut s, Some(top + 10), top + 10 - page..top + 10);
        assert_eq!(s.chans[&CHAN].msgs.front().map(|m| m.id), Some(top + 10 - page));
        // Page plus ancienne demandée, puis retour au présent avant sa réponse.
        climb(&mut s, 11);
        assert!(s.chans[&CHAN].newer);
        let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
        s.set_viewing(CHAN, Some((front, front + 3)));
        assert!(s.load_older(CHAN));
        assert!(s.return_to_present(CHAN));
        s.take_commands();
        history(&mut s, None, top + 10..top + 10 + page);
        let present = ids(&s, CHAN);
        history(&mut s, Some(front), front - page..front);
        assert_eq!(ids(&s, CHAN), present, "page d'avant le retour au présent ignorée");
        assert!(!s.chans[&CHAN].loading_older(), "sa réponse termine bien sa demande");
        // Page plus récente dont le repère n'est plus le dernier message.
        climb(&mut s, 11);
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        s.set_viewing(CHAN, Some((back - 3, back)));
        assert!(s.load_newer(CHAN));
        s.take_commands();
        s.apply(Event::MessageDelete { channel_id: CHAN, id: back });
        let now = ids(&s, CHAN);
        s.apply(Event::HistoryAfter { channel_id: CHAN, after: back, messages: (back + 1..back + 1 + page).map(|i| msg(i, CHAN, 2, "x")).collect() });
        assert_eq!(ids(&s, CHAN), now);
        assert!(!s.chans[&CHAN].loading_newer());
    }

    /// Compteur du bouton : ni mes messages, ni les doublons ; un message
    /// supprimé en sort ; une modification d'un message en attente est gardée.
    #[test]
    fn missed_counter_and_live_queue() {
        let page = HISTORY_PAGE as u64;
        let top = 1_000_000;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, top..top + page);
        climb(&mut s, 12);
        let (a, b, c) = (top + page + 1, top + page + 2, top + page + 3);
        s.apply(Event::MessageCreate(msg(a, CHAN, 2, "a")));
        s.apply(Event::MessageCreate(msg(a, CHAN, 2, "a")));
        s.apply(Event::MessageCreate(msg(b, CHAN, ME, "moi")));
        s.apply(Event::MessageCreate(msg(c, CHAN, 3, "c")));
        assert_eq!(s.chans[&CHAN].missed(), 2);
        s.apply(Event::MessageDelete { channel_id: CHAN, id: c });
        assert_eq!(s.chans[&CHAN].missed(), 1);
        s.apply(Event::MessageUpdate { channel_id: CHAN, id: a, content: "a modifié".into(), edited: Some(1) });
        // Retour au présent : la page rendue ne contient pas encore les messages en direct.
        assert!(s.return_to_present(CHAN));
        history(&mut s, None, top..top + page);
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.missed(), 0);
        let last: Vec<(u64, &str, bool)> = cs.msgs.iter().rev().take(2).map(|m| (m.id, m.content.as_str(), m.edited)).collect();
        assert_eq!(last, vec![(b, "moi", false), (a, "a modifié", true)]);
        assert!(!cs.contains(c));
    }

    /// Messages arrivés pendant que la fenêtre est remontée : leur texte
    /// d'origine est gardé ; un changement de langue avant ou après le retour
    /// au présent les refait.
    #[test]
    fn missed_messages_follow_language_changes() {
        let page = HISTORY_PAGE as u64;
        let top = 1_000_000;
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, top..top + page);
        climb(&mut s, 12);
        let (a, b) = (top + page + 1, top + page + 2);
        let mut joined = msg(a, CHAN, 2, "");
        joined.system = Some(SystemKind::Joined);
        s.apply(Event::MessageCreate(joined));
        s.apply(Event::MessageCreate(msg(b, CHAN, 3, "vu <@77>")));
        // Changement pendant l'absence : refait dans la file.
        s.set_language(Lang::En);
        assert!(s.return_to_present(CHAN));
        history(&mut s, None, top..top + page);
        let content = |s: &Store, id: u64| s.chans[&CHAN].msgs.iter().find(|m| m.id == id).map(|m| m.content.clone()).unwrap_or_default();
        assert_eq!(content(&s, a), crate::state::system_msgs::text(Lang::En, SystemKind::Joined, &msg(a, CHAN, 2, ""), Default::default()));
        assert_eq!(content(&s, b), "vu <@77>");
        // Et encore après le rattachement.
        s.set_language(Lang::Fr);
        assert_eq!(content(&s, a), crate::state::system_msgs::text(Lang::Fr, SystemKind::Joined, &msg(a, CHAN, 2, ""), Default::default()));
        assert_eq!(content(&s, b), "vu <@77>");
    }

    /// Seuls les messages système gardent un texte d'origine à refaire :
    /// les balises restent dans la source, mises en mots à l'affichage.
    #[test]
    fn only_language_dependent_messages_are_kept_for_rerendering() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let mut known = msg(10, CHAN, 2, "salut <@77> dans <#100>");
        known.mentions = vec![(77, "Bob".into())];
        let mut joined = msg(16, CHAN, 2, "");
        joined.system = Some(SystemKind::Joined);
        s.apply(Event::History {
            channel_id: CHAN,
            before: None,
            messages: vec![known, msg(11, CHAN, 2, "<@78>"), msg(12, CHAN, 2, "<#555>"), msg(13, CHAN, 2, "<@&5>"), msg(14, CHAN, 2, "<t:1700000000>"), joined],
        });
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs[0].content, "salut <@77> dans <#100>");
        let kept: Vec<u64> = cs.stamped.keys().copied().collect();
        assert_eq!(kept, vec![16]);
        s.apply(Event::MessageUpdate { channel_id: CHAN, id: 14, content: "<#100>".into(), edited: Some(1) });
        assert_eq!(s.chans[&CHAN].stamped.len(), 1);
    }

    /// Page qui vient d'arriver jamais jetée par l'éviction (sinon elle serait
    /// redemandée sans fin) : vue en bas d'une fenêtre pleine, la page plus
    /// ancienne reste et la fenêtre dépasse un peu.
    #[test]
    fn trim_keeps_the_page_that_just_arrived() {
        let page = HISTORY_PAGE as u64;
        let mut s = store();
        history(&mut s, None, 10_000..10_000 + MAX_CACHED_MESSAGES as u64);
        if let Some(c) = s.chans.get_mut(&CHAN) {
            c.more = true;
        }
        let back = s.chans[&CHAN].msgs.back().map_or(0, |m| m.id);
        // Tout est affiché (fenêtre immense) : ni l'un ni l'autre bout n'est libre.
        s.set_viewing(CHAN, Some((10_000, back)));
        assert!(s.load_older(CHAN));
        s.take_commands();
        history(&mut s, Some(10_000), 10_000 - page..10_000);
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs.front().map(|m| m.id), Some(10_000 - page));
        assert_eq!(cs.msgs.len(), MAX_CACHED_MESSAGES + HISTORY_PAGE);
        // Vue au milieu : la page reste, ce sont les plus récents qui partent.
        let mut s = store();
        history(&mut s, None, 10_000..10_000 + MAX_CACHED_MESSAGES as u64);
        if let Some(c) = s.chans.get_mut(&CHAN) {
            c.more = true;
        }
        s.set_viewing(CHAN, Some((10_200, 10_203)));
        assert!(s.load_older(CHAN));
        s.take_commands();
        history(&mut s, Some(10_000), 10_000 - page..10_000);
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs.front().map(|m| m.id), Some(10_000 - page));
        assert_eq!(cs.msgs.len(), MAX_CACHED_MESSAGES);
        assert!(cs.newer && !cs.contains(back));
    }

    /// Ligne « Nouveaux messages » : premier message arrivé pendant
    /// l'absence, posée à l'ouverture, oubliée en quittant le salon.
    #[test]
    fn new_marker_is_set_on_open_and_cleared_on_leave() {
        let mut s = store();
        history(&mut s, None, 1..4);
        s.apply(Event::MessageCreate(msg(10, CHAN, 2, "a")));
        s.apply(Event::MessageCreate(msg(11, CHAN, 2, "b")));
        // Mes propres messages ne comptent pas.
        s.apply(Event::MessageCreate(msg(12, CHAN, ME, "moi")));
        s.select_channel(CHAN);
        assert_eq!(s.chans[&CHAN].new_marker, Some(10));
        // Rester dans le salon ne la change pas ; un message lu ici n'en pose pas.
        s.select_channel(CHAN);
        s.apply(Event::MessageCreate(msg(13, CHAN, 2, "c")));
        assert_eq!(s.chans[&CHAN].new_marker, Some(10));
        s.channel = None;
        s.select_channel(CHAN);
        assert_eq!(s.chans[&CHAN].new_marker, None);
        assert!(s.unread_from.is_empty());
    }

    /// Chaque modification du cache change sa version (hauteurs à revoir).
    #[test]
    fn rev_changes_with_cache() {
        let mut s = store();
        history(&mut s, None, 1..4);
        let mut last = s.chans[&CHAN].rev;
        let mut step = |s: &mut Store, e: Event| {
            s.apply(e);
            let r = s.chans[&CHAN].rev;
            assert!(r > last);
            last = r;
        };
        step(&mut s, Event::MessageCreate(msg(5, CHAN, 2, "x")));
        step(&mut s, Event::MessageUpdate { channel_id: CHAN, id: 2, content: "y".into(), edited: Some(1) });
        step(&mut s, Event::MessageDelete { channel_id: CHAN, id: 2 });
        // Arrivée légèrement désordonnée : insérée à sa place.
        step(&mut s, Event::MessageCreate(msg(4, CHAN, 2, "x")));
        assert_eq!(ids(&s, CHAN), vec![1, 3, 4, 5]);
    }

    #[test]
    fn message_create_appends_dedups_and_marks_unread() {
        let mut s = store();
        history(&mut s, None, 1..3);
        let mut m = msg(5, CHAN, 2, "<#100>");
        m.mentions = vec![(ME, "moi".into())];
        s.apply(Event::MessageCreate(m.clone()));
        s.apply(Event::MessageCreate(m));
        assert_eq!(ids(&s, CHAN), vec![1, 2, 5]);
        assert_eq!(s.chans[&CHAN].msgs[2].content, "<#100>");
        assert!(s.unread.contains(&CHAN));
        assert!(s.mentioned.contains(&CHAN));
    }

    #[test]
    fn message_create_own_or_selected_is_not_unread() {
        let mut s = store();
        s.apply(Event::MessageCreate(msg(5, CHAN, ME, "moi")));
        assert!(s.unread.is_empty());
        s.select_channel(CHAN);
        s.apply(Event::MessageCreate(msg(6, CHAN, 2, "autre")));
        assert!(s.unread.is_empty() && s.mentioned.is_empty());
    }

    #[test]
    fn message_create_ignored_when_history_not_loaded() {
        let mut s = store();
        s.apply(Event::MessageCreate(msg(5, CHAN, 2, "x")));
        assert!(!s.chans.contains_key(&CHAN));
    }

    #[test]
    fn message_create_caps_cache_at_500() {
        let mut s = store();
        history(&mut s, None, 1..4);
        assert!(!s.chans[&CHAN].more);
        for id in 4..=(MAX_CACHED_MESSAGES as u64) {
            s.apply(Event::MessageCreate(msg(id, CHAN, 2, "x")));
        }
        assert_eq!(s.chans[&CHAN].msgs.len(), MAX_CACHED_MESSAGES);
        assert!(!s.chans[&CHAN].more);

        s.apply(Event::MessageCreate(msg(1000, CHAN, 2, "x")));
        s.apply(Event::MessageCreate(msg(1001, CHAN, 2, "x")));
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.msgs.len(), MAX_CACHED_MESSAGES);
        assert!(cs.more);
        assert_eq!(cs.msgs.front().map(|m| m.id), Some(3));
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(1001));
    }

    #[test]
    fn message_create_dm_moves_conversation_to_top() {
        let mut s = store();
        s.dms = vec![
            Dm::new(50, "a".into(), 50),
            Dm::new(51, "b".into(), 51),
        ];
        let mut m = msg(900, 51, 2, "coucou");
        m.guild_id = None;
        s.apply(Event::MessageCreate(m));
        assert_eq!(s.dms[0].id, 51);
        assert_eq!(s.dms[0].last_message, 900);
        // Un MP compte toujours comme mention.
        assert!(s.mentioned.contains(&51));
    }

    #[test]
    fn message_delete_removes_only_target() {
        let mut s = store();
        history(&mut s, None, 1..4);
        s.apply(Event::MessageDelete { channel_id: CHAN, id: 2 });
        s.apply(Event::MessageDelete { channel_id: CHAN, id: 99 });
        s.apply(Event::MessageDelete { channel_id: 12345, id: 1 });
        assert_eq!(ids(&s, CHAN), vec![1, 3]);
    }

    #[test]
    fn message_update_rerenders_and_marks_edited() {
        let mut s = store();
        history(&mut s, None, 1..3);
        s.apply(Event::MessageUpdate { channel_id: CHAN, id: 2, content: "<:ok:1>".into(), edited: Some(1) });
        let m = &s.chans[&CHAN].msgs[1];
        assert_eq!(m.content, "<:ok:1>");
        assert!(m.edited);
    }

    #[test]
    fn error_and_fatal_become_effects() {
        let mut s = store();
        assert_eq!(s.apply(Event::Error(Problem::Api("oups".into()))), Some(Effect::Toast(Notice::Error(Problem::Api("oups".into())))));
        assert_eq!(
            s.apply(Event::Fatal { problem: Problem::BadToken, bad_token: true }),
            Some(Effect::Fatal { problem: Problem::BadToken, bad_token: true })
        );
    }

    /// `/tts` reçu (F27) : gardé pour la lecture seulement dans le salon affiché,
    /// quand le réglage du compte est connu et le demande.
    #[test]
    fn received_tts_is_queued_only_in_the_open_channel_when_the_setting_asks() {
        let mut s = store();
        s.channel = Some(CHAN);
        let tts = |id, channel, author| {
            let mut m = msg(id, channel, author, "bonjour");
            m.meta.tts = true;
            m
        };
        s.apply(Event::MessageCreate(tts(50, CHAN, 2)));
        assert!(s.take_tts().is_empty(), "réglages du compte inconnus");
        s.account.apply(crate::state::usersettings::AccountEvent::Proto { bytes: Some(crate::state::usersettings::proto::Msg::default().encode()), partial: false });
        s.apply(Event::MessageCreate(tts(51, CHAN, 2)));
        s.apply(Event::MessageCreate(tts(52, CHAN, ME)));
        s.apply(Event::MessageCreate(tts(53, CHAN + 1, 2)));
        s.apply(Event::MessageCreate(msg(54, CHAN, 2, "sans tts")));
        assert_eq!(s.take_tts(), ["u2 : bonjour".to_string()]);
        assert!(s.take_tts().is_empty());
    }

    #[test]
    fn ready_keeps_existing_channel_and_reloads_history() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..3);
        let guilds = s.guilds.clone();
        s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds, dms: Vec::new() });
        assert_eq!(s.channel, Some(CHAN));
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        // Même compte : les messages restent à l'écran (à recharger), sans écran vide.
        assert_eq!(ids(&s, CHAN), vec![1, 2]);
        assert!(s.chans[&CHAN].offline);

        s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds: Vec::new(), dms: Vec::new() });
        assert_eq!(s.channel, None);
        assert_eq!(s.guild, None);
    }

    /// Nouveau READY du même compte : tous les salons gardés restent, une seule
    /// demande de dernière page part (celle du salon ouvert), et la page
    /// fraîche remplace la vue. Un autre compte vide tout.
    #[test]
    fn a_second_ready_keeps_the_channels_of_the_same_account() {
        let mut s = store();
        s.guilds[0].channels.push(Channel { id: CHAN + 1, name: "autre".into(), kind: ChannelKind::Text, position: 1, parent: None, overwrites: Some(Vec::new()), slowmode: 0 });
        s.guild = Some(9);
        s.select_channel(CHAN + 1);
        s.apply(Event::History { channel_id: CHAN + 1, before: None, messages: vec![msg(50, CHAN + 1, 2, "autre salon")] });
        s.select_channel(CHAN);
        history(&mut s, None, 1..4);
        s.take_commands();
        let guilds = s.guilds.clone();
        s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds: guilds.clone(), dms: Vec::new() });
        assert_eq!(ids(&s, CHAN), vec![1, 2, 3], "salon ouvert gardé");
        assert_eq!(ids(&s, CHAN + 1), vec![50], "salon gardé, position comprise");
        let asked: Vec<Cmd> = s.take_commands().into_iter().filter(|c| matches!(c, Cmd::History { .. })).collect();
        assert_eq!(asked, vec![Cmd::History { channel_id: CHAN, before: None }]);
        history(&mut s, None, 2..6);
        assert_eq!(ids(&s, CHAN), vec![2, 3, 4, 5]);
        assert!(!s.chans[&CHAN].offline);

        // Autre compte : tout est vidé.
        s.apply(Event::Ready { me: User::new(ME + 1, "autre".into()), guilds, dms: Vec::new() });
        assert!(s.chans.get(&(CHAN + 1)).is_none_or(|cs| cs.msgs.is_empty()));
        assert!(s.chans.get(&CHAN).is_none_or(|cs| cs.msgs.is_empty()));
    }

    // ------------------------------------------------------------ modifications

    fn edit(s: &mut Store, id: u64, text: &str, edited: Option<i64>) {
        s.apply(Event::MessageUpdate { channel_id: CHAN, id, content: text.into(), edited });
    }

    /// Aperçu de lien ajouté par Discord : même texte, pas de date de
    /// modification. Ni « (modifié) », ni redessin.
    #[test]
    fn a_link_preview_update_is_not_an_edit() {
        let mut s = store();
        history(&mut s, None, 1..3);
        let before = s.chans[&CHAN].rev;
        edit(&mut s, 2, "x", None);
        let m = s.chans[&CHAN].msgs.back().unwrap();
        assert!(!m.edited);
        assert_eq!(s.chans[&CHAN].rev, before, "rien à redessiner");
        // Une vraie modification : étiquette et redessin.
        edit(&mut s, 2, "y", Some(1_000));
        let m = s.chans[&CHAN].msgs.back().unwrap();
        assert!(m.edited && m.content == "y" && m.meta.edited_at == 1_000);
        assert_ne!(s.chans[&CHAN].rev, before);
        // Même texte et même date rejoués : rien ne change.
        let after = s.chans[&CHAN].rev;
        edit(&mut s, 2, "y", Some(1_000));
        assert_eq!(s.chans[&CHAN].rev, after);
    }

    /// Deux modifications arrivées dans le désordre : la plus récente reste.
    #[test]
    fn an_older_edit_does_not_replace_a_newer_one() {
        let mut s = store();
        history(&mut s, None, 1..3);
        edit(&mut s, 2, "deuxième", Some(2_000));
        edit(&mut s, 2, "première", Some(1_000));
        assert_eq!(s.chans[&CHAN].msgs.back().unwrap().content, "deuxième");
    }

    // ------------------------------------------------------------ page et direct

    /// Course entre la dernière page et le direct : la page, produite avant,
    /// ne défait ni création, ni suppression, ni modification arrivées pendant
    /// la requête.
    #[test]
    fn the_last_page_keeps_what_the_live_feed_did_meanwhile() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..6);
        // Retour au présent demandé : le journal s'ouvre.
        s.chans.get_mut(&CHAN).unwrap().offline = true;
        s.ensure_history(CHAN);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        s.apply(Event::MessageCreate(msg(9, CHAN, 3, "créé")));
        s.apply(Event::MessageDelete { channel_id: CHAN, id: 2 });
        edit(&mut s, 4, "corrigé", Some(5_000));
        // Page produite avant tout cela.
        history(&mut s, None, 1..8);
        assert_eq!(ids(&s, CHAN), vec![1, 3, 4, 5, 6, 7, 9], "créé gardé, supprimé absent");
        let m = s.chans[&CHAN].msgs.iter().find(|m| m.id == 4).unwrap();
        assert!(m.edited && m.content == "corrigé");
        assert!(s.take_commands().is_empty(), "pas de nouvelle demande");
        // Journal fermé : une page suivante est prise telle quelle.
        history(&mut s, None, 1..4);
        assert_eq!(ids(&s, CHAN), vec![1, 2, 3]);
    }

    /// Plus de notes que le journal n'en porte : la page est gardée et
    /// redemandée une seule fois.
    #[test]
    fn an_overflowing_journal_asks_once_more() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..3);
        s.chans.get_mut(&CHAN).unwrap().offline = true;
        s.ensure_history(CHAN);
        s.take_commands();
        for i in 0..(MAX_PENDING_CREATED as u64 + 2) {
            s.apply(Event::MessageCreate(msg(100 + i, CHAN, 3, "direct")));
        }
        history(&mut s, None, 1..3);
        let asked: Vec<Cmd> = s.take_commands();
        assert_eq!(asked, vec![Cmd::History { channel_id: CHAN, before: None }]);
        assert!(s.chans[&CHAN].loading);
        // La deuxième page est prise telle quelle, même si le direct a débordé de nouveau.
        for i in 0..(MAX_PENDING_CREATED as u64 + 2) {
            s.apply(Event::MessageCreate(msg(200 + i, CHAN, 3, "direct")));
        }
        history(&mut s, None, 1..3);
        assert!(s.take_commands().is_empty());
    }

    /// Salon jamais chargé : une modification d'un message pas encore en
    /// mémoire (de la page, ou créé pendant la requête) est notée et rendue
    /// sur la page produite avant elle.
    #[test]
    fn an_edit_of_a_message_not_yet_in_memory_survives_the_page() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: CHAN, before: None }]);
        s.apply(Event::MessageCreate(msg(9, CHAN, 3, "créé")));
        edit(&mut s, 9, "créé, corrigé", Some(5_000));
        edit(&mut s, 4, "corrigé", Some(5_000));
        history(&mut s, None, 1..8);
        assert_eq!(ids(&s, CHAN), vec![1, 2, 3, 4, 5, 6, 7, 9]);
        let get = |s: &Store, id| s.chans[&CHAN].msgs.iter().find(|m| m.id == id).cloned().unwrap();
        let (a, b) = (get(&s, 4), get(&s, 9));
        assert!(a.edited && a.content == "corrigé");
        assert!(b.edited && b.content == "créé, corrigé");
    }

    #[test]
    fn select_guild_opens_first_text_channel() {
        let mut s = store();
        s.guilds[0].channels.insert(0, Channel { id: 7, name: "cat".into(), kind: ChannelKind::Category, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 });
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(CHAN));
        assert!(!s.select_guild(9));
    }

    #[test]
    fn eviction_keeps_at_most_max_channels() {
        let mut s = store();
        for id in 0..(MAX_CACHED_CHANNELS as u64 + 5) {
            history_for(&mut s, 1000 + id);
            s.select_channel(1000 + id);
        }
        assert!(s.chans.len() <= MAX_CACHED_CHANNELS);
        assert!(s.chans.contains_key(&s.channel.unwrap_or_default()));
    }

    fn history_for(s: &mut Store, ch: u64) {
        s.apply(Event::History { channel_id: ch, before: None, messages: vec![msg(1, ch, 2, "x")] });
    }

    // ------------------------------------------------------------ compléments

    fn chan(id: u64, kind: ChannelKind, position: i32, parent: Option<u64>) -> Channel {
        Channel { id, name: format!("c{id}"), kind, position, parent, overwrites: Some(Vec::new()), slowmode: 0 }
    }

    fn guild(id: u64) -> Guild {
        Guild::new(id, format!("g{id}"), Vec::new())
    }

    #[test]
    fn guild_delete_resets_selection_only_for_current() {
        let mut s = store();
        s.guilds.push(guild(8));
        s.guild = Some(9);
        s.channel = Some(CHAN);
        s.apply(Event::GuildDelete(8));
        assert_eq!((s.guild, s.channel), (Some(9), Some(CHAN)));
        assert_eq!(s.guilds.len(), 1);
        s.apply(Event::GuildDelete(9));
        assert_eq!((s.guild, s.channel), (None, None));
        assert!(s.guilds.is_empty());
    }

    #[test]
    fn channel_delete_guild_channel() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        history(&mut s, None, 1..3);
        s.apply(Event::ChannelDelete { guild_id: Some(9), id: CHAN });
        assert!(s.guilds[0].channels.is_empty());
        assert!(!s.chans.contains_key(&CHAN));
        assert_eq!(s.channel, None);
        assert_eq!(s.guild, Some(9));
    }

    #[test]
    fn channel_delete_other_keeps_selection_and_dm_removed_without_guild() {
        let mut s = store();
        s.dms = vec![Dm::new(50, "a".into(), 50), Dm::new(51, "b".into(), 51)];
        s.channel = Some(CHAN);
        s.apply(Event::ChannelDelete { guild_id: None, id: 50 });
        assert_eq!(s.dms.iter().map(|d| d.id).collect::<Vec<_>>(), vec![51]);
        assert_eq!(s.channel, Some(CHAN));
        assert_eq!(s.guilds[0].channels.len(), 1);
    }

    #[test]
    fn dm_upsert_renames_in_place_or_inserts_on_top() {
        let mut s = store();
        s.dms = vec![Dm::new(50, "a".into(), 50), Dm::new(51, "b".into(), 51)];
        s.apply(Event::DmUpsert { dm: Dm::new(51, "nouveau".into(), 999), known: DmKnown::ALL });
        let d: Vec<(u64, &str, u64)> = s.dms.iter().map(|d| (d.id, d.name.as_str(), d.last_message)).collect();
        // Seul le nom change : ni la position ni le dernier message.
        assert_eq!(d, vec![(50, "a", 50), (51, "nouveau", 51)]);
        s.apply(Event::DmUpsert { dm: Dm::new(52, "c".into(), 52), known: DmKnown::default() });
        assert_eq!(s.dms[0].id, 52);
        assert_eq!(s.dms.len(), 3);
    }

    /// Icône de serveur et avatar de MP suivent les mises à jour.
    #[test]
    fn guild_icon_and_dm_avatar_updates() {
        use crate::state::model::{Avatar, ImageHash, ImageRef};
        let hash = ImageHash::synthetic(1);
        let icon = ImageRef::GuildIcon { guild_id: 9, hash };
        let mut s = store();
        s.apply(Event::GuildUpdate { id: 9, owner_id: None, icon: Some(Some(icon)) });
        assert_eq!(s.guilds[0].icon, Some(icon));
        s.apply(Event::GuildUpdate { id: 9, owner_id: None, icon: None });
        assert_eq!(s.guilds[0].icon, Some(icon), "absente du paquet : inchangée");
        s.apply(Event::GuildUpdate { id: 9, owner_id: None, icon: Some(None) });
        assert_eq!(s.guilds[0].icon, None);

        s.dms = vec![Dm::new(50, "a".into(), 50)];
        let avatar = Avatar::of_user(7, Some(hash), None);
        s.apply(Event::DmUpsert { dm: Dm { avatar, ..Dm::new(50, "a".into(), 50) }, known: DmKnown::ALL });
        assert_eq!(s.dms[0].avatar, avatar);
        // Paquet partiel (ni destinataires ni icône) : avatar et nom connus gardés.
        s.apply(Event::DmUpsert { dm: Dm::new(50, "Conversation".into(), 50), known: DmKnown::default() });
        assert_eq!((s.dms[0].name.as_str(), s.dms[0].avatar), ("a", avatar));
        // Seule l'icône fournie (groupe) : l'avatar change, le nom reste.
        let other = Avatar::default_for(50);
        s.apply(Event::DmUpsert { dm: Dm { avatar: other, ..Dm::new(50, "x".into(), 50) }, known: DmKnown { name: false, avatar: true } });
        assert_eq!((s.dms[0].name.as_str(), s.dms[0].avatar), ("a", other));
    }

    #[test]
    fn channel_upsert_replaces_and_sorts() {
        let mut s = store();
        s.apply(Event::ChannelUpsert { guild_id: 9, channel: chan(5, ChannelKind::Category, 0, None) });
        s.apply(Event::ChannelUpsert { guild_id: 9, channel: chan(6, ChannelKind::Text, 0, Some(5)) });
        let ids = |s: &Store| s.guilds[0].channels.iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(&s), vec![CHAN, 5, 6]);
        // Le salon passe dans la catégorie : remplacé (pas dupliqué) et retrié.
        let mut moved = chan(CHAN, ChannelKind::Text, 1, Some(5));
        moved.name = "renommé".into();
        s.apply(Event::ChannelUpsert { guild_id: 9, channel: moved });
        assert_eq!(ids(&s), vec![5, 6, CHAN]);
        assert_eq!(s.channel_name(CHAN), Some("renommé"));
        // Serveur inconnu : ignoré.
        s.apply(Event::ChannelUpsert { guild_id: 777, channel: chan(1, ChannelKind::Text, 0, None) });
        assert_eq!(s.guilds.len(), 1);
        assert_eq!(ids(&s).len(), 3);
    }

    #[test]
    fn guild_create_replaces_or_appends() {
        let mut s = store();
        let mut g = guild(9);
        g.name = "remplacé".into();
        s.apply(Event::GuildCreate(g));
        assert_eq!(s.guilds.len(), 1);
        assert_eq!(s.guilds[0].name, "remplacé");
        assert!(s.guilds[0].channels.is_empty());
        s.apply(Event::GuildCreate(guild(10)));
        assert_eq!(s.guilds.iter().map(|g| g.id).collect::<Vec<_>>(), vec![9, 10]);
    }

    #[test]
    fn history_error_sets_error_and_stops_loading() {
        let mut s = store();
        s.select_channel(CHAN);
        assert!(s.chans[&CHAN].loading);
        s.apply(Event::HistoryError { channel_id: CHAN, before: None, after: None, error: Problem::Api("refusé".into()) });
        let cs = &s.chans[&CHAN];
        assert!(!cs.loading && !cs.loaded);
        assert_eq!(cs.error.as_ref(), Some(&Problem::Api("refusé".into())));
        // Une page reçue ensuite efface l'erreur.
        history(&mut s, None, 1..2);
        assert_eq!(s.chans[&CHAN].error, None);
    }

    /// Aperçu de lien ajouté par Discord : embeds remplacés, pièces jointes
    /// gardées (absentes du paquet), message pas marqué modifié, vue redessinée.
    #[test]
    fn message_media_replaces_embeds_only() {
        use crate::state::model::{Attachment, Embed};
        let mut s = store();
        history(&mut s, None, 1..3);
        let att = vec![Attachment::file("a.txt", "u")];
        s.apply(Event::MessageMedia { channel_id: CHAN, id: 2, attachments: Some(att.clone()), embeds: None });
        let rev = s.chans[&CHAN].rev;
        s.apply(Event::MessageMedia { channel_id: CHAN, id: 2, attachments: None, embeds: Some(vec![Embed::text(Some("T"), None)]) });
        let m = &s.chans[&CHAN].msgs[1];
        assert_eq!(m.attachments, att);
        assert_eq!(m.embeds.len(), 1);
        assert!(!m.edited);
        assert!(s.chans[&CHAN].rev > rev);
        // Message inconnu : rien ne change.
        let rev = s.chans[&CHAN].rev;
        s.apply(Event::MessageMedia { channel_id: CHAN, id: 99, attachments: Some(Vec::new()), embeds: None });
        assert_eq!(s.chans[&CHAN].rev, rev);
    }

    /// Réponse différée d'un robot : les composants v2 montrent la pièce jointe,
    /// qui n'est plus répétée sous le message ; le compteur d'octets reste exact.
    #[test]
    fn message_app_keeps_the_byte_count_exact() {
        use crate::state::interactions::{AppMeta, Component, InteractionEvent, FLAG_COMPONENTS_V2};
        use crate::state::model::Attachment;
        let mut s = store();
        history(&mut s, None, 1..3);
        let mut att = Attachment::file("grand-nom-de-fichier.txt", "https://exemple.invalide/a/b/c");
        att.id = 777;
        s.apply(Event::MessageMedia { channel_id: CHAN, id: 2, attachments: Some(vec![att.clone()]), embeds: None });
        assert_eq!(s.check_bounds(), Ok(()));
        let app = AppMeta { flags: FLAG_COMPONENTS_V2, components: vec![Component::File(Box::new(att))], ..AppMeta::default() };
        s.apply(Event::Interactions(InteractionEvent::MessageApp {
            channel_id: CHAN,
            id: 2,
            app: Some(Box::new(app)),
            edited: false,
        }));
        assert!(s.chans[&CHAN].msgs[1].attachments.is_empty());
        assert!(s.chans[&CHAN].msgs[1].meta.app.is_some());
        assert_eq!(s.check_bounds(), Ok(()));
    }

    #[test]
    fn message_update_absent_is_ignored() {
        let mut s = store();
        history(&mut s, None, 1..3);
        s.apply(Event::MessageUpdate { channel_id: CHAN, id: 99, content: "z".into(), edited: Some(1) });
        s.apply(Event::MessageUpdate { channel_id: 4242, id: 1, content: "z".into(), edited: Some(1) });
        assert!(s.chans[&CHAN].msgs.iter().all(|m| m.content == "x" && !m.edited));
        assert!(!s.chans.contains_key(&4242));
    }

    #[test]
    fn mentions_everyone_direct_or_none() {
        let mut s = store();
        s.apply(Event::MessageCreate(msg(1, 200, 2, "rien")));
        assert!(s.unread.contains(&200) && !s.mentioned.contains(&200));

        let mut m = msg(2, 201, 2, "@everyone");
        m.mention_everyone = true;
        s.apply(Event::MessageCreate(m));
        assert!(s.mentioned.contains(&201));

        let mut m = msg(3, 202, 2, "<@1>");
        m.mentions = vec![(ME, "moi".into())];
        s.apply(Event::MessageCreate(m));
        assert!(s.mentioned.contains(&202));

        let mut m = msg(4, 203, 2, "<@5>");
        m.mentions = vec![(5, "autre".into())];
        s.apply(Event::MessageCreate(m));
        assert!(s.unread.contains(&203) && !s.mentioned.contains(&203));

        // Ses propres messages, même en MP, ne comptent pas.
        let mut m = msg(5, 204, ME, "moi");
        m.guild_id = None;
        s.apply(Event::MessageCreate(m));
        assert!(!s.unread.contains(&204) && !s.mentioned.contains(&204));

        // Ouvrir le salon efface non-lu et mention.
        s.select_channel(202);
        assert!(!s.unread.contains(&202) && !s.mentioned.contains(&202));
    }

    #[test]
    fn ensure_history_only_once() {
        let mut s = store();
        s.ensure_history(CHAN);
        s.ensure_history(CHAN); // en cours de chargement
        assert_eq!(s.take_commands().len(), 1);
        history(&mut s, None, 1..2);
        s.ensure_history(CHAN); // déjà chargé
        s.select_channel(CHAN);
        assert!(s.take_commands().is_empty());
    }

    /// La bannière « compte à vérifier » d'un compte ne suit pas le suivant.
    #[test]
    fn clear_lifts_the_account_restriction_banner() {
        let mut s = store();
        s.apply(Event::AccountRestricted(true));
        assert!(s.account_restricted);
        s.clear();
        assert!(!s.account_restricted);
    }

    /// L'avis de la garde anti-rafale arrive à l'interface comme une notification, sans rien bloquer.
    #[test]
    fn the_spam_guard_notice_reaches_the_interface() {
        let mut s = store();
        s.apply(Event::Garde { genre: crate::state::Genre::MemeTexte, n: 4 });
        assert_eq!(s.relations.take_notice(), Some(crate::state::relations::RelationsNotice::Rafale { genre: crate::state::Genre::MemeTexte, n: 4 }));
        assert_eq!(s.relations.take_notice(), None);
    }

    #[test]
    fn clear_empties_command_queue_and_state() {
        let mut s = store();
        s.guild = Some(9);
        s.select_channel(CHAN);
        s.push_command(Cmd::Send { channel_id: CHAN, content: "x".into(), nonce: 1 });
        s.status = Status::Connected;
        s.clear();
        assert!(s.take_commands().is_empty());
        assert!(s.me.is_none() && s.guilds.is_empty() && s.chans.is_empty());
        assert_eq!((s.guild, s.channel), (None, None));
        assert_eq!(s.status, Status::Connected);
    }

    #[test]
    fn eviction_drops_oldest_and_spares_current_and_loading() {
        let mut s = store();
        // Horodatages dans le futur : tous plus récents que l'Instant::now() que
        // select_channel donne au salon courant, qui serait donc le premier
        // évincé s'il n'était pas épargné.
        let base = Instant::now() + std::time::Duration::from_secs(1000);
        let n = MAX_CACHED_CHANNELS as u64 + 2;
        for id in 1..=n {
            let cs = s.chans.entry(id).or_default();
            cs.loaded = true;
            cs.last_view = Some(base + std::time::Duration::from_secs(id));
        }
        // Le plus ancien est en cours de chargement : épargné.
        if let Some(cs) = s.chans.get_mut(&1) {
            cs.loaded = false;
            cs.loading = true;
        }
        s.select_channel(2);
        assert!(s.take_commands().is_empty());
        assert_eq!(s.chans.len(), MAX_CACHED_CHANNELS);
        assert!(s.chans.contains_key(&1) && s.chans.contains_key(&2));
        assert!(!s.chans.contains_key(&3) && !s.chans.contains_key(&4));
        assert!((5..=n).all(|id| s.chans.contains_key(&id)));
    }
    // ------------------------------------------------------------ permissions

    mod permissions {
        use super::*;
        use crate::state::model::{Member, Overwrite, OverwriteKind, Role};
        use crate::state::perms::{Permissions as P, Verdict};

        const G: u64 = 9;
        const CAT: u64 = 50;
        const SECRET: u64 = 51;
        const READONLY: u64 = 52;
        const NOHIST: u64 = 53;
        const EMPTY_CAT: u64 = 60;
        const DENIED_CAT: u64 = 61;
        const OPEN_IN_DENIED: u64 = 62;
        const R_MOD: u64 = 700;
        const BASE: P = P(P::VIEW_CHANNEL.0 | P::SEND_MESSAGES.0 | P::READ_MESSAGE_HISTORY.0);

        fn deny(id: u64, p: P) -> Overwrite {
            Overwrite { id, kind: OverwriteKind::Role, allow: P::NONE, deny: p }
        }

        fn ch(id: u64, kind: ChannelKind, parent: Option<u64>, ows: Vec<Overwrite>) -> Channel {
            Channel { id, name: format!("c{id}"), kind, position: id as i32, parent, overwrites: Some(ows), slowmode: 0 }
        }

        /// Serveur aux permissions connues : une catégorie secrète et son
        /// salon, un salon libre, un salon en lecture seule, un salon sans
        /// historique, une catégorie vide et une catégorie refusée contenant
        /// un salon ouvert.
        fn known() -> Store {
            let mut s = store();
            let g = &mut s.guilds[0];
            g.roles = vec![
                Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: BASE, mentionable: false },
                Role { id: R_MOD, name: "Mod".into(), color: 0, position: 1, permissions: P::NONE, mentionable: false },
            ];
            g.owner_id = Some(2);
            g.me = Some(Member::default());
            g.channels = vec![
                ch(CAT, ChannelKind::Category, None, vec![deny(G, P::VIEW_CHANNEL)]),
                ch(SECRET, ChannelKind::Text, Some(CAT), vec![deny(G, P::VIEW_CHANNEL), Overwrite { id: R_MOD, kind: OverwriteKind::Role, allow: P::VIEW_CHANNEL, deny: P::NONE }]),
                ch(CHAN, ChannelKind::Text, None, Vec::new()),
                ch(READONLY, ChannelKind::Announcement, None, vec![deny(G, P::SEND_MESSAGES)]),
                ch(NOHIST, ChannelKind::Text, None, vec![deny(G, P::READ_MESSAGE_HISTORY)]),
                ch(EMPTY_CAT, ChannelKind::Category, None, Vec::new()),
                ch(DENIED_CAT, ChannelKind::Category, None, vec![deny(G, P::VIEW_CHANNEL)]),
                ch(OPEN_IN_DENIED, ChannelKind::Text, Some(DENIED_CAT), Vec::new()),
            ];
            s.refresh_permissions();
            s
        }

        fn set_me(s: &mut Store, m: Member) -> Option<Effect> {
            s.apply(Event::MemberUpdate { guild_id: G, user_id: ME, member: Some(m) })
        }

        #[test]
        fn hidden_channels_and_categories() {
            let s = known();
            assert!(s.is_hidden(SECRET) && s.is_hidden(CAT));
            // Catégorie vide : seule sa propre permission compte.
            assert!(!s.is_hidden(EMPTY_CAT));
            // Catégorie refusée mais avec un salon visible : affichée.
            assert!(!s.is_hidden(DENIED_CAT) && !s.is_hidden(OPEN_IN_DENIED));
            assert!(!s.is_hidden(CHAN) && !s.is_hidden(READONLY) && !s.is_hidden(NOHIST));
            assert_eq!(s.can(READONLY, P::SEND_MESSAGES), Verdict::Refuse);
            assert_eq!(s.send_block(READONLY), Some(SendBlock::NoPermission));
            assert_eq!(s.can(CHAN, P::SEND_MESSAGES), Verdict::Permis);
            assert_eq!(s.can(424242, P::SEND_MESSAGES), Verdict::Inconnu);
        }

        #[test]
        fn unknown_member_changes_nothing() {
            let mut s = known();
            s.guilds[0].me = None;
            s.refresh_permissions();
            assert!(!s.is_hidden(SECRET) && !s.is_hidden(CAT));
            assert_eq!(s.can(READONLY, P::SEND_MESSAGES), Verdict::Inconnu);
            assert!(s.send_message(READONLY, "x".into()));
            s.select_channel(NOHIST);
            assert_eq!(no_nonce(s.take_commands()), vec![Cmd::Send { channel_id: READONLY, content: "x".into(), nonce: 0 }, Cmd::History { channel_id: NOHIST, before: None }]);
            // Sans moi (READY pas encore reçu), rien n'est calculé non plus.
            let mut s = known();
            s.me = None;
            s.refresh_permissions();
            assert_eq!(s.can(CHAN, P::VIEW_CHANNEL), Verdict::Inconnu);
        }

        #[test]
        fn send_refused_without_permission() {
            let mut s = known();
            assert!(!s.send_message(READONLY, "non".into()));
            assert!(s.send_message(CHAN, "oui".into()));
            assert_eq!(no_nonce(s.take_commands()), vec![Cmd::Send { channel_id: CHAN, content: "oui".into(), nonce: 0 }]);
        }

        #[test]
        fn history_denied_then_granted() {
            let mut s = known();
            s.select_channel(NOHIST);
            assert!(s.take_commands().is_empty());
            assert!(s.chans[&NOHIST].history_denied);
            // Les nouveaux messages s'affichent.
            s.apply(Event::MessageCreate(msg(5, NOHIST, 2, "direct")));
            assert_eq!(ids(&s, NOHIST), vec![5]);
            // Permission rendue (dérogation retirée) : l'historique est demandé.
            s.apply(Event::ChannelUpsert { guild_id: G, channel: ch(NOHIST, ChannelKind::Text, None, Vec::new()) });
            assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: NOHIST, before: None }]);
            assert!(!s.chans[&NOHIST].history_denied && s.chans[&NOHIST].loading);
        }

        /// Sans READ_MESSAGE_HISTORY : aucune page demandée, dans aucun sens,
        /// même après 600 messages reçus en direct avec la vue tout en haut
        /// (la fenêtre ne quitte jamais le présent : rien ne pourrait la recharger).
        #[test]
        fn no_history_request_in_any_direction_without_permission() {
            let mut s = known();
            s.select_channel(NOHIST);
            assert!(s.take_commands().is_empty());
            for i in 0..600u64 {
                s.apply(Event::MessageCreate(msg(10 + i, NOHIST, 2, "x")));
                let front = s.chans[&NOHIST].msgs.front().map_or(0, |m| m.id);
                s.set_viewing(NOHIST, Some((front, front + 3)));
                assert!(!s.load_older(NOHIST) && !s.load_newer(NOHIST) && !s.return_to_present(NOHIST), "message {i}");
                if i % 100 == 0 {
                    assert!(s.send_message(NOHIST, "x".into()));
                }
            }
            let cmds = s.take_commands();
            assert!(cmds.iter().all(|c| matches!(c, Cmd::Send { .. })), "{cmds:?}");
            let cs = &s.chans[&NOHIST];
            assert!(!cs.newer && !cs.more && cs.missed() == 0);
            assert_eq!(cs.msgs.len(), MAX_CACHED_MESSAGES);
            assert_eq!(cs.msgs.back().map(|m| m.id), Some(609));
        }

        #[test]
        fn hidden_unread_does_not_count_and_first_visible_is_opened() {
            let mut s = known();
            let mut m = msg(1, SECRET, 2, "<@1>");
            m.mentions = vec![(ME, "moi".into())];
            s.apply(Event::MessageCreate(m));
            assert_eq!(s.guild_has_unread(&s.guilds[0]), (false, false));
            // Le premier salon (SECRET) est masqué : c'est le suivant qui s'ouvre.
            assert!(s.select_guild(G));
            assert_eq!(s.channel, Some(CHAN));
            // Rôle accordé : le salon et ses marques réapparaissent.
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            assert!(!s.is_hidden(SECRET) && !s.is_hidden(CAT));
            assert_eq!(s.guild_has_unread(&s.guilds[0]), (true, true));
        }

        #[test]
        fn open_channel_lost_is_left() {
            let mut s = known();
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            s.guild = Some(G);
            s.select_channel(SECRET);
            let eff = set_me(&mut s, Member::default());
            assert_eq!(eff, Some(Effect::Toast(Notice::LostAccess)));
            assert_eq!((s.guild, s.channel), (Some(G), None));
            // Rôle supprimé : retiré de mon membre aussi, permissions toujours connues.
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            assert!(!s.is_hidden(SECRET));
            s.apply(Event::RoleDelete { guild_id: G, role_id: R_MOD });
            assert!(s.is_hidden(SECRET));
            assert_eq!(s.guilds[0].me.as_ref().map(|m| m.roles.len()), Some(0));
        }

        #[test]
        fn unreadable_role_makes_holders_unknown() {
            let mut s = known();
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            s.apply(Event::RoleUnreadable { guild_id: G, role_id: R_MOD });
            assert_eq!(s.can(CHAN, P::VIEW_CHANNEL), Verdict::Inconnu);
            assert!(!s.is_hidden(CAT));
            // Un rôle illisible que je n'ai pas ne change rien pour moi.
            let mut s = known();
            s.apply(Event::RoleUnreadable { guild_id: G, role_id: R_MOD });
            assert!(s.is_hidden(SECRET));
        }

        #[test]
        fn other_members_and_unknown_guilds_are_ignored() {
            let mut s = known();
            s.apply(Event::MemberUpdate { guild_id: G, user_id: 2, member: Some(Member { roles: vec![R_MOD], ..Default::default() }) });
            assert!(s.is_hidden(SECRET));
            s.apply(Event::MemberUpdate { guild_id: 777, user_id: ME, member: Some(Member::default()) });
            s.apply(Event::RoleUpsert { guild_id: 777, role: Role { id: 1, name: String::new(), color: 0, position: 0, permissions: P::ALL, mentionable: false } });
            s.apply(Event::GuildUpdate { id: 777, owner_id: Some(Some(ME)), icon: None });
            assert_eq!(s.guilds.len(), 1);
            // GUILD_UPDATE sans propriétaire : rien ne change.
            s.apply(Event::GuildUpdate { id: G, owner_id: None, icon: None });
            assert_eq!(s.guilds[0].owner_id, Some(2));
            // Rôle mis à jour : @everyone perd l'envoi.
            s.apply(Event::RoleUpsert { guild_id: G, role: Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: P::VIEW_CHANNEL, mentionable: false } });
            assert_eq!(s.send_block(CHAN), Some(SendBlock::NoPermission));
        }

        #[test]
        fn timeout_blocks_until_it_ends() {
            let mut s = known();
            let until = now_ms() + 3_600_000;
            set_me(&mut s, Member { timeout_until: Some(until), ..Default::default() });
            assert_eq!(s.send_block(CHAN), Some(SendBlock::Timeout { until_ms: until }));
            assert_eq!(s.can(CHAN, P::READ_MESSAGE_HISTORY), Verdict::Permis);
            assert_eq!(s.next_timeout_end(), Some(until));
            // Avant la fin : rien n'est recalculé.
            assert_eq!(s.expire_timeouts(until - 1), None);
            assert_eq!(s.send_block(CHAN), Some(SendBlock::Timeout { until_ms: until }));
            // Fin atteinte (simulée en avançant la date de fin dans le passé,
            // car le calcul lit l'horloge réelle).
            if let Some(m) = s.guilds[0].me.as_mut() {
                m.timeout_until = Some(now_ms() - 1);
            }
            assert_eq!(s.expire_timeouts(until), None);
            assert_eq!(s.send_block(CHAN), None);
            assert_eq!(s.next_timeout_end(), None);
        }

        #[test]
        fn guild_delete_and_clear_forget_permissions() {
            let mut s = known();
            s.apply(Event::GuildDelete(G));
            assert!(!s.is_hidden(SECRET));
            assert_eq!(s.can(CHAN, P::VIEW_CHANNEL), Verdict::Inconnu);
            let mut s = known();
            s.clear();
            assert!(!s.is_hidden(SECRET) && s.next_timeout_end().is_none());
        }

        #[test]
        fn ready_requests_history_once_when_it_becomes_readable() {
            let mut s = known();
            s.guild = Some(G);
            s.select_channel(NOHIST);
            assert!(s.take_commands().is_empty());
            let mut guilds = s.guilds.clone();
            if let Some(c) = guilds[0].channels.iter_mut().find(|c| c.id == NOHIST) {
                c.overwrites = Some(Vec::new());
            }
            s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds, dms: Vec::new() });
            assert_eq!(s.take_commands(), vec![Cmd::History { channel_id: NOHIST, before: None }]);
        }

        #[test]
        fn ready_drops_hidden_selection() {
            let mut s = known();
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            s.guild = Some(G);
            s.select_channel(SECRET);
            s.take_commands();
            let mut guilds = s.guilds.clone();
            guilds[0].me = Some(Member::default());
            let eff = s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds, dms: Vec::new() });
            // Même notification que pour une perte d'accès en cours de session.
            assert_eq!(eff, Some(Effect::Toast(Notice::LostAccess)));
            assert_eq!((s.guild, s.channel), (Some(G), None));
            assert!(s.take_commands().is_empty());
        }

        /// Index recalculé à partir de zéro : salons non lus et mentionnés
        /// visibles, par serveur.
        fn exhaustive(s: &Store) -> HashMap<u64, (u32, u32)> {
            let mut out: HashMap<u64, (u32, u32)> = HashMap::new();
            for g in &s.guilds {
                for c in g.channels.iter().filter(|c| !s.is_hidden(c.id)) {
                    let (u, m) = (s.unread.contains(&c.id), s.mention_count(c.id));
                    if u || m > 0 {
                        let e = out.entry(g.id).or_default();
                        e.0 += u32::from(u);
                        e.1 += m;
                    }
                }
            }
            out
        }

        #[test]
        fn unread_index_stays_consistent() {
            let mut s = known();
            let check = |s: &Store, step: &str| {
                assert_eq!(s.unread_index, exhaustive(s), "{step}");
                assert_eq!(s.guild_has_unread(&s.guilds[0]), exhaustive(s).get(&G).map_or((false, false), |(u, m)| (*u > 0, *m > 0)), "{step}");
            };
            let ping = |id, ch| {
                let mut m = msg(id, ch, 2, "<@1>");
                m.mentions = vec![(ME, "moi".into())];
                m
            };
            s.apply(Event::MessageCreate(msg(1, CHAN, 2, "a")));
            s.apply(Event::MessageCreate(msg(2, CHAN, 2, "b")));
            check(&s, "ajout");
            s.apply(Event::MessageCreate(ping(3, SECRET)));
            s.apply(Event::MessageCreate(ping(4, NOHIST)));
            check(&s, "ajout masqué");
            set_me(&mut s, Member { roles: vec![R_MOD], ..Default::default() });
            check(&s, "de nouveau visible");
            assert_eq!(s.unread_index.get(&G), Some(&(3, 2)));
            set_me(&mut s, Member::default());
            check(&s, "masqué");
            s.guild = Some(G);
            s.select_channel(CHAN);
            check(&s, "retrait");
            s.apply(Event::ChannelDelete { guild_id: Some(G), id: NOHIST });
            check(&s, "salon supprimé");
            assert!(!s.unread().contains(&NOHIST));
            let mut guilds = s.guilds.clone();
            guilds[0].me = Some(Member { roles: vec![R_MOD], ..Default::default() });
            s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds, dms: Vec::new() });
            check(&s, "READY");
            assert_eq!(s.unread_index.get(&G), Some(&(1, 1)));
            s.apply(Event::GuildDelete(G));
            assert_eq!(s.unread_index, exhaustive(&s));
            assert!(s.unread_index.is_empty());
        }

        /// Pastille d'un serveur : la somme des mentions de ses salons, pas leur nombre.
        #[test]
        fn guild_mentions_sum_the_mentions_of_its_channels() {
            let mut s = known();
            let ping = |id, ch| {
                let mut m = msg(id, ch, 2, "<@1>");
                m.mentions = vec![(ME, "moi".into())];
                m
            };
            for i in 0..3 {
                s.apply(Event::MessageCreate(ping(10 + i, CHAN)));
            }
            for i in 0..2 {
                s.apply(Event::MessageCreate(ping(20 + i, READONLY)));
            }
            assert_eq!(s.guild_mentions(G), 5);
            assert_eq!(s.unread_index, exhaustive(&s));
            assert_eq!(s.guild_has_unread(&s.guilds[0]), (true, true));
            // Compte annoncé par Discord (READY, « marquer comme non lu » ailleurs) : il remplace celui du salon.
            s.set_mention_count(CHAN, 4);
            assert_eq!(s.guild_mentions(G), 6);
            assert_eq!(s.unread_index, exhaustive(&s));
            // Un salon lu retire son compte, pas un seul.
            s.clear_unread(CHAN);
            assert_eq!(s.guild_mentions(G), 2);
            assert_eq!(s.unread_index, exhaustive(&s));
            s.clear_unread(READONLY);
            assert_eq!(s.guild_mentions(G), 0);
            assert_eq!(s.guild_has_unread(&s.guilds[0]), (false, false));
        }

        /// Le titre, la zone de notification et le bouton de la barre des tâches lisent le magasin :
        /// la somme des comptes (READY compris), sans les salons masqués.
        #[test]
        fn mention_total_reads_the_store_counts() {
            let mut s = known();
            let dms = vec![crate::state::model::Dm::new(900, "mp".into(), 1)];
            let mut guilds = s.guilds.clone();
            guilds[0].me = Some(Member { roles: vec![R_MOD], ..Default::default() });
            s.apply(Event::Ready { me: User::new(ME, "moi".into()), guilds, dms });
            let reads = vec![
                crate::state::relations::ReadState { channel_id: 900, last_acked: 1, mentions: 4 },
                crate::state::relations::ReadState { channel_id: CHAN, last_acked: 1, mentions: 2 },
                crate::state::relations::ReadState { channel_id: SECRET, last_acked: 1, mentions: 7 },
            ];
            s.apply(Event::Relations(crate::state::relations::RelationsEvent::Ready { relations: vec![], people: vec![], dms: vec![], reads: Some(reads), heads: vec![(900, 50), (CHAN, 50), (SECRET, 50)] }));
            assert_eq!(s.mention_total(), 13, "MP 4, salon 2, salon réservé 7 (visible avec le rôle)");
            assert_eq!(crate::state::notify::window_title(s.mention_total()), "(13) Ferrocord");
            set_me(&mut s, Member::default());
            assert_eq!(s.mention_total(), 6, "salon masqué : exclu");
        }

        #[test]
        fn server_clock_ends_timeout_early() {
            let mut s = known();
            let local = now_ms();
            let until = local + 30_000;
            set_me(&mut s, Member { timeout_until: Some(until), ..Default::default() });
            assert!(s.send_block(CHAN).is_some());
            // Variation de moins de 2 s ou écart de plus d'un jour : ignorés.
            assert_eq!(s.set_server_time(local + 1_000, local), None);
            assert_eq!(s.set_server_time(local + 2 * 86_400_000, local), None);
            assert_eq!(s.clock_offset, 0);
            assert!(s.send_block(CHAN).is_some());
            // Discord est une minute en avance sur nous : l'exclusion est finie.
            s.set_server_time(local + 60_000, local);
            assert_eq!(s.clock_offset, 60_000);
            assert_eq!(s.send_block(CHAN), None);
            assert!(s.now() >= local + 60_000);
            assert_eq!(s.next_timeout_end(), None);
        }

        /// L'heure de Discord est gardée telle quelle, même à plusieurs
        /// jours de la nôtre (horloge locale en avance, B1).
        #[test]
        fn discord_clock_is_kept_even_when_far_from_ours() {
            let mut s = Store::new();
            assert_eq!(s.discord_now_ms(), None, "aucune réponse HTTP");
            let server = now_ms() - 3 * 86_400_000;
            s.apply(Event::ServerTime(server));
            let seen = s.discord_now_ms().unwrap_or_default();
            assert!(seen >= server && seen < server + 60_000, "{seen} / {server}");
            assert_eq!(s.clock_offset, 0, "écart absurde : pas appliqué aux exclusions");
        }

        #[test]
        fn forbidden_send_during_timeout_shows_reason() {
            let mut s = known();
            let until = now_ms() + 3_600_000;
            set_me(&mut s, Member { timeout_until: Some(until), ..Default::default() });
            let reason = Notice::NotSent(Problem::Timeout { until_ms: until });
            let eff = s.apply(Event::SendError { channel_id: CHAN, nonce: 1, content: "x".into(), error: Problem::Api("refus".into()), forbidden: true });
            assert_eq!(eff, Some(Effect::Toast(reason)));
            // Autre erreur : son propre texte.
            let eff = s.apply(Event::SendError { channel_id: CHAN, nonce: 1, content: "x".into(), error: Problem::Api("délai".into()), forbidden: false });
            assert_eq!(eff, Some(Effect::Toast(Notice::NotSent(Problem::Api("délai".into())))));
            // Exclusion finie depuis longtemps : le refus n'est plus attribué.
            set_me(&mut s, Member { timeout_until: Some(now_ms() - RECENT_TIMEOUT - 60_000), ..Default::default() });
            let eff = s.apply(Event::SendError { channel_id: CHAN, nonce: 1, content: "x".into(), error: Problem::Api("refus".into()), forbidden: true });
            assert_eq!(eff, Some(Effect::Toast(Notice::NotSent(Problem::Api("refus".into())))));
        }

        #[test]
        fn unreadable_roles_or_owner_make_guild_unknown() {
            let mut s = known();
            s.apply(Event::GuildRolesUnreadable { guild_id: G });
            assert_eq!(s.can(CHAN, P::VIEW_CHANNEL), Verdict::Inconnu);
            assert!(!s.is_hidden(SECRET));
            let mut s = known();
            s.apply(Event::GuildUpdate { id: G, owner_id: Some(None), icon: None });
            assert_eq!(s.guilds[0].owner_id, None);
            assert!(!s.is_hidden(SECRET) && s.send_block(READONLY).is_none());
        }
    }
    /// Serveur dont je suis propriétaire : permissions complètes, calculées au READY.
    fn owned_guild(id: u64, channels: u64) -> Guild {
        let ch = |c: u64, kind| Channel { id: c, name: format!("c{c}"), kind, position: i32::try_from(c % 1000).unwrap_or(0), parent: None, overwrites: None, slowmode: 0 };
        let list = (0..channels).map(|i| ch(id * 1000 + i, if i == 1 { ChannelKind::Announcement } else { ChannelKind::Text })).collect();
        let mut g = Guild::new(id, format!("G{id}"), list);
        g.owner_id = Some(ME);
        g
    }

    /// Recherches de salon : le serveur du salon seulement, jamais tous les serveurs.
    #[test]
    fn channel_lookups_read_one_guild() {
        let mut s = Store::new();
        let guilds: Vec<Guild> = (1..=100).map(|g| owned_guild(g, 30)).collect();
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds, dms: vec![Dm::new(7, "Ami".into(), 0)] });
        let known = 77 * 1000 + 1;
        // Chaque recherche d'un salon connu passe par `channel_of`, donc par un seul
        // serveur : le compteur est remis à zéro avant chacune, puis doit avoir bougé
        // sans dépasser la taille d'un serveur. Un parcours de tous les serveurs
        // le ferait rester à 0 (non compté) ou dépasser 30.
        let one_guild = |s: &Store, what: &str| {
            let n = s.probes.visited.get();
            assert!((1..=30).contains(&n), "{what} : {n} salons examinés");
            s.probes.visited.set(0);
        };
        s.probes.visited.set(0);
        assert!(s.is_announcement(known));
        one_guild(&s, "is_announcement");
        assert!(!s.is_announcement(77 * 1000 + 2));
        one_guild(&s, "is_announcement (texte)");
        assert!(s.channel_exists(known));
        assert_eq!(s.channel_name(known), Some(format!("c{known}").as_str()));
        one_guild(&s, "channel_name");
        assert!(s.lists_threads(known));
        one_guild(&s, "lists_threads");
        assert!(!s.is_forum(known));
        one_guild(&s, "is_forum");
        // MP et identifiant inconnu : réponses justes, jamais plus d'un serveur lu.
        assert!(s.channel_exists(7) && !s.channel_exists(999_999_999) && !s.lists_threads(7));
        assert!(!s.is_announcement(7) && !s.is_announcement(999_999_999), "MP et identifiant inconnu");
        assert_eq!(s.channel_name(7), None);
        assert_eq!(s.channel_name(999_999_999), None);
        // Une dizaine d'appels sur un serveur de 30 salons : jamais les 3 000 salons.
        assert!(s.probes.visited.get() <= 10 * 30, "{} salons examinés", s.probes.visited.get());
    }

    /// Une rafale de CHANNEL_CREATE/UPDATE ne recalcule le serveur qu'une fois et donne les
    /// mêmes permissions qu'événement par événement.
    #[test]
    fn channel_burst_recomputes_once() {
        let burst = |batched: bool| {
            let mut s = Store::new();
            s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![owned_guild(1, 5), owned_guild(2, 5)], dms: Vec::new() });
            // Une liste de membres du serveur 1 : la rafale ne doit pas refaire ses libellés.
            use crate::state::members::{GroupId, ListItem, ListMember, ListOp, ListUpdate};
            let member = ListMember {
                user_id: 5,
                name: "a".into(),
                avatar: crate::state::model::Avatar::default_for(5),
                roles: Vec::new(),
                status: crate::state::members::MemberStatus::Online,
                activity: None,
                bot: false,
                color: 0,
                line: None,
            };
            s.apply(Event::MemberList(ListUpdate {
                guild_id: 1,
                id: "everyone".into(),
                member_count: 1,
                online_count: 1,
                groups: vec![(GroupId::Online, 1)],
                ops: vec![ListOp::Sync { range: (0, 99), items: vec![ListItem::Member(member)] }],
            }));
            let rev_before = s.members.list_for(1, 0).map(|l| l.rev);
            assert!(rev_before.is_some());
            s.probes.recomputes.set(0);
            s.probes.unread_rebuilds.set(0);
            if batched {
                s.begin_batch();
            }
            for i in 0..100u64 {
                let kind = if i % 2 == 0 { ChannelKind::Text } else { ChannelKind::Announcement };
                let channel = Channel { id: 1000 + i, name: format!("n{i}"), kind, position: 0, parent: None, overwrites: None, slowmode: 0 };
                s.apply(Event::ChannelUpsert { guild_id: 1, channel });
            }
            if batched {
                s.end_batch();
            }
            assert_eq!(s.members.list_for(1, 0).map(|l| l.rev), rev_before, "libellés des membres intacts (groupé : {batched})");
            s
        };
        let one_by_one = burst(false);
        assert_eq!(one_by_one.probes.recomputes.get(), 100);
        let s = burst(true);
        assert_eq!((s.probes.recomputes.get(), s.probes.unread_rebuilds.get()), (1, 1));
        let ids: Vec<u64> = s.guilds[0].channels.iter().map(|c| c.id).collect();
        assert_eq!(ids, one_by_one.guilds[0].channels.iter().map(|c| c.id).collect::<Vec<_>>());
        for id in ids {
            assert_eq!(s.channel_perms(id), one_by_one.channel_perms(id), "salon {id}");
            assert_eq!(s.is_hidden(id), one_by_one.is_hidden(id));
        }
        assert!(s.channel_perms(1050).is_some());
    }

    /// Un autre événement lit les permissions : celles en attente sont d'abord refaites.
    #[test]
    fn pending_channels_are_flushed_on_demand() {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![owned_guild(1, 3)], dms: Vec::new() });
        s.begin_batch();
        s.apply(Event::ChannelUpsert { guild_id: 1, channel: Channel { id: 1500, name: "x".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: None, slowmode: 0 } });
        assert!(s.channel_perms(1500).is_none(), "en attente");
        s.flush_batch();
        assert!(s.channel_perms(1500).is_some());
        assert!(s.flush_batch().is_none());
    }

    // ------------------------------------------------------------ mémoire en octets, dernier salon (lot L81)

    /// Message de `kib` Kio de texte.
    fn big(id: u64, channel: u64, kib: usize) -> Message {
        msg(id, channel, 2, &"m".repeat(kib << 10))
    }

    /// Ajoute des salons de texte au serveur 9 : `n` salons numérotés depuis 1000.
    fn with_channels(s: &mut Store, n: u64) {
        for i in 0..n {
            s.guilds[0].channels.push(chan(1000 + i, ChannelKind::Text, 1 + i as i32, None));
        }
        s.refresh_permissions();
    }

    #[test]
    fn a_channel_of_big_messages_stays_under_its_byte_bound() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..51);
        for i in 0..400 {
            s.apply(Event::MessageCreate(big(10_000 + i, CHAN, 16)));
            assert_eq!(s.check_bounds(), Ok(()), "message {i}");
        }
        let cs = &s.chans[&CHAN];
        assert!(cs.bytes() <= MAX_CHAN_BYTES, "{} octets", cs.bytes());
        assert!(cs.msgs.len() < MAX_CACHED_MESSAGES, "la borne en octets agit avant celle du nombre");
        // Le plus récent est gardé, les plus anciens sont partis, et un salon qui perd le haut le sait.
        assert_eq!(cs.msgs.back().map(|m| m.id), Some(10_399));
        assert!(cs.more);
    }

    /// Un message bien plus lourd que 16 Kio (robot aux dix embeds) qui arrive
    /// dans un salon proche de sa borne, haut affiché : il est retiré par la
    /// borne, mais compté comme manqué et gardé pour le retour au présent.
    #[test]
    fn a_heavy_message_at_the_bound_is_counted_as_missed() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..51);
        let mut i = 0;
        while s.chans[&CHAN].bytes() + (60 << 10) <= MAX_CHAN_BYTES {
            s.apply(Event::MessageCreate(big(10_000 + i, CHAN, 16)));
            i += 1;
        }
        let front = s.chans[&CHAN].msgs.front().map(|m| m.id).unwrap_or(0);
        s.set_viewing(CHAN, Some((front, front + 3)));
        assert_eq!(s.chans[&CHAN].missed(), 0);
        s.apply(Event::MessageCreate(big(50_000, CHAN, 60)));
        let cs = &s.chans[&CHAN];
        assert_eq!(cs.missed(), 1, "le gros message n'est pas perdu sans être compté");
        assert!(cs.newer && !cs.contains(50_000));
        assert!(cs.live.iter().any(|m| m.id == 50_000) || cs.bytes() <= MAX_CHAN_BYTES);
        assert_eq!(s.check_bounds(), Ok(()));
    }

    #[test]
    fn the_visible_part_is_never_evicted_by_bytes() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let messages = (0..60).map(|i| big(100 + i, CHAN, 100)).collect();
        s.apply(Event::History { channel_id: CHAN, before: None, messages });
        // 60 x 100 Kio = 6 Mio : les plus anciens sont partis, le bas est gardé.
        assert!(s.chans[&CHAN].bytes() <= MAX_CHAN_BYTES);
        let (first, last) = (s.chans[&CHAN].msgs.front().map(|m| m.id).unwrap(), s.chans[&CHAN].msgs.back().map(|m| m.id).unwrap());
        // L'interface affiche tout ce qui reste : une nouvelle page 100 Kio ne le fait pas partir.
        s.set_viewing(CHAN, Some((first, last)));
        s.apply(Event::MessageCreate(big(5_000, CHAN, 100)));
        let ids = ids(&s, CHAN);
        assert!(ids.contains(&first) && ids.contains(&last), "la partie affichée reste");
        assert_eq!(s.check_bounds(), Ok(()));
    }

    #[test]
    fn all_channels_together_stay_under_the_global_bound() {
        let mut s = store();
        with_channels(&mut s, 12);
        // 12 salons de 3 Mio chacun : 36 Mio, au-delà des 24 Mio permis.
        for i in 0..12u64 {
            let c = 1000 + i;
            s.select_channel(c);
            s.take_commands();
            let messages = (0..30).map(|j| big(100 + j, c, 100)).collect();
            s.apply(Event::History { channel_id: c, before: None, messages });
            assert_eq!(s.check_bounds(), Ok(()), "salon {i}");
        }
        assert!(s.cached_bytes() <= MAX_CACHED_BYTES + MAX_CHAN_BYTES, "{}", s.cached_bytes());
        // Le salon affiché est gardé, avec tous ses messages ; les plus anciens consultés sont partis.
        assert!(s.chans.contains_key(&1011) && s.chans[&1011].msgs.len() == 30);
        assert!(!s.chans.contains_key(&1000));
    }

    /// Les bornes tiennent après chaque événement d'un scénario mêlant pages,
    /// créations, suppressions, modifications et retour au présent.
    #[test]
    fn bounds_hold_after_every_event_of_a_mixed_scenario() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        let top = 1_000_000;
        let page = HISTORY_PAGE as u64;
        let ok = |s: &Store, step: &str| assert_eq!(s.check_bounds(), Ok(()), "{step}");
        let big_page = |range: std::ops::Range<u64>| -> Vec<Message> { range.map(|i| big(i, CHAN, 20)).collect() };
        s.apply(Event::History { channel_id: CHAN, before: None, messages: big_page(top..top + page) });
        ok(&s, "première page");
        for round in 0..6 {
            let front = s.chans[&CHAN].msgs.front().map_or(0, |m| m.id);
            s.set_viewing(CHAN, Some((front, front + 3)));
            assert!(s.load_older(CHAN));
            s.take_commands();
            s.apply(Event::History { channel_id: CHAN, before: Some(front), messages: big_page(front - page..front) });
            ok(&s, "page plus ancienne");
            s.apply(Event::MessageCreate(big(top + page + 10 + round, CHAN, 20)));
            ok(&s, "création hors fenêtre");
            s.apply(Event::MessageUpdate { channel_id: CHAN, id: front, content: "y".repeat(30 << 10), edited: None });
            ok(&s, "modification");
            s.apply(Event::MessageDelete { channel_id: CHAN, id: front + 1 });
            ok(&s, "suppression");
        }
        assert!(s.return_to_present(CHAN));
        s.apply(Event::History { channel_id: CHAN, before: None, messages: big_page(top..top + page) });
        ok(&s, "retour au présent");
        s.apply(Event::MessageDelete { channel_id: CHAN, id: top });
        ok(&s, "suppression au présent");
    }

    #[test]
    fn byte_counter_follows_media_and_edits() {
        let mut s = store();
        s.select_channel(CHAN);
        s.take_commands();
        history(&mut s, None, 1..6);
        let before = s.chans[&CHAN].bytes();
        s.apply(Event::MessageUpdate { channel_id: CHAN, id: 3, content: "z".repeat(10_000), edited: None });
        assert!(s.chans[&CHAN].bytes() >= before + 9_000);
        let embeds = (0..10).map(|_| crate::state::media::Embed::text(Some("t"), Some(&"d".repeat(1000)))).collect();
        s.apply(Event::MessageMedia { channel_id: CHAN, id: 3, attachments: None, embeds: Some(embeds) });
        assert!(s.chans[&CHAN].bytes() >= before + 19_000);
        assert_eq!(s.check_bounds(), Ok(()));
        s.apply(Event::MessageDelete { channel_id: CHAN, id: 3 });
        assert_eq!(s.check_bounds(), Ok(()));
    }

    #[test]
    fn a_guild_click_reopens_the_last_channel_seen_there() {
        let mut s = store();
        with_channels(&mut s, 2);
        let (a, b) = (1000, 1001);
        s.guilds.push(Guild::new(8, "H".into(), vec![chan(2000, ChannelKind::Text, 0, None)]));
        s.refresh_permissions();
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(CHAN), "sans historique : le premier salon");
        s.select_channel(a);
        s.select_channel(b);
        assert!(s.select_guild(8));
        assert_eq!(s.channel, Some(2000));
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(b));
        // Salon supprimé : le premier visible.
        assert!(s.select_guild(8));
        s.apply(Event::ChannelDelete { guild_id: Some(9), id: b });
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(CHAN));
    }

    #[test]
    fn the_last_channel_is_skipped_when_hidden_or_not_openable() {
        let mut s = store();
        with_channels(&mut s, 2);
        s.guilds.push(Guild::new(8, "H".into(), vec![chan(2000, ChannelKind::Text, 0, None)]));
        s.refresh_permissions();
        s.select_channel(1000);
        s.select_guild(8);
        s.access.get_mut(&9).unwrap().hidden.insert(1000);
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(CHAN), "salon caché : le premier visible");
        // Un forum retenu n'est pas rouvert.
        s.guilds[0].channels[1].kind = ChannelKind::Forum;
        s.access.get_mut(&9).unwrap().hidden.clear();
        s.last_in_guild.set(9, 1000);
        s.select_guild(8);
        assert!(s.select_guild(9));
        assert_eq!(s.channel, Some(CHAN));
    }

    #[test]
    fn last_channels_are_capped_and_the_oldest_forgotten() {
        let mut l = LastInGuild::default();
        for g in 0..(MAX_LAST_IN_GUILD as u64 + 10) {
            l.set(g, g + 5000);
        }
        assert_eq!(l.len(), MAX_LAST_IN_GUILD);
        assert_eq!(l.get(0), None);
        assert_eq!(l.get(10), Some(5010));
        // Remis à jour : il devient le plus récent.
        l.set(10, 7);
        l.set(9999, 1);
        assert_eq!(l.get(10), Some(7));
        assert_eq!(l.pairs().last(), Some(&(9999, 1)));
        assert_eq!(l.get(11), None, "le plus ancien part, pas celui qu'on vient de revoir");
        assert_eq!(l.pairs().len(), l.len());
    }
}
