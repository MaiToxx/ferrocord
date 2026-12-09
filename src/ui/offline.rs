//! Historique hors ligne côté interface (lot H) : quand demander
//! l'instantané du compte qui s'ouvre, quand l'afficher, quand
//! l'enregistrer et quand l'effacer. Le disque et le chiffrement sont
//! l'affaire de `crate::offline` (son fil) ; le modèle, de `state::offline`.
//!
//! - Ouverture d'un compte enregistré : son instantané est demandé tout de
//!   suite et affiché dès qu'il arrive, s'il arrive avant READY.
//! - Enregistrement : en session, au plus toutes les [`SAVE_EVERY`] quand
//!   quelque chose a changé, et à la fermeture de la fenêtre. Seulement pour
//!   un compte de la liste (pas `DISCORD_TOKEN`, pas un jeton non retenu).
//! - Effacement : compte retiré ou déconnecté (il quitte la liste), option
//!   coupée, ou « Effacer maintenant ».

use super::App;
use crate::i18n::table::offline::{f as of, t as ot};
use crate::offline::{OfflineDisk, OfflineEvent, Quiet};
use crate::state::offline::Capture;
use crate::theme::Tokens;
use eframe::egui;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// Écart minimal entre deux enregistrements.
pub const SAVE_EVERY: Duration = Duration::from_secs(180);
/// Premier instantané d'une session : quinze secondes après READY, pour qu'une
/// session tuée ou plantée tôt laisse quand même quelque chose à relire.
pub const FIRST_SAVE: Duration = Duration::from_secs(15);

/// Repère de dernier enregistrement posé au premier passage d'une session :
/// l'échéance (`SAVE_EVERY` plus tard) tombe `FIRST_SAVE` après `now`.
fn first_save_mark(now: Instant) -> Instant {
    now.checked_sub(SAVE_EVERY - FIRST_SAVE).unwrap_or(now)
}
/// Attente au plus, à la fermeture, de l'écriture du dernier instantané.
const EXIT_WAIT: Duration = Duration::from_secs(2);

pub(in crate::ui) struct OfflineUi {
    backend: Box<dyn OfflineDisk>,
    attached: bool,
    /// Compte dont l'instantané a été demandé pour la session en cours, et quand.
    asked: Option<(u64, Instant)>,
    /// Temps entre l'ouverture de la session et l'affichage de l'instantané.
    shown_after: Option<Duration>,
    /// Dernier enregistrement (ou début de la session), et ce qu'il contenait.
    last_save: Option<Instant>,
    saved: Option<u64>,
    /// Comptes de la liste, tels que transmis au fil (les autres sont effacés).
    known: Option<Vec<u64>>,
    /// Les fichiers des autres comptes ont pu être effacés ([`sweep`]).
    swept: bool,
    /// Option telle que lue dans `local.toml` à la dernière image.
    enabled: Option<bool>,
    /// Ce que les instantanés de la session ont en commun (serveurs, MP,
    /// salons inchangés) : pas refait d'un enregistrement à l'autre.
    capture: Capture,
    /// Compte dont la partie du cache d'images est ouverte (`Some(None)` : aucun).
    images_user: Option<Option<u64>>,
    /// Suivi du balayage des dossiers d'images, propre à elles : il ne dépend
    /// pas de l'historique hors ligne (absent hors Windows).
    images_known: Option<Vec<u64>>,
    images_swept: bool,
}

impl Default for OfflineUi {
    fn default() -> Self {
        OfflineUi { backend: Box::new(Quiet), attached: false, asked: None, shown_after: None, last_save: None, saved: None, known: None, swept: false, enabled: None, capture: Capture::default(), images_user: None, images_known: None, images_swept: false }
    }
}

/// Résumé de ce qu'un instantané contiendrait : pas d'enregistrement s'il n'a pas changé.
fn signature(store: &crate::state::Store) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    store.me.as_ref().map(|u| (u.id, &u.name)).hash(&mut h);
    (store.guild, store.channel, store.guilds.len(), store.dms.len()).hash(&mut h);
    for g in &store.guilds {
        (g.id, &g.name, g.channels.len()).hash(&mut h);
    }
    let mut chans: Vec<_> = store.chans.iter().map(|(id, cs)| (*id, cs.rev, cs.msgs.len())).collect();
    chans.sort_unstable();
    chans.hash(&mut h);
    // Non-lus, dossiers et derniers salons : gardés aussi dans l'instantané (lot L81).
    store.startup_signature().hash(&mut h);
    h.finish()
}

impl App {
    /// Branche le vrai disque de l'historique hors ligne.
    pub fn attach_offline(&mut self, backend: Box<dyn OfflineDisk>) {
        self.offline = OfflineUi { backend, attached: true, ..Default::default() };
    }

    /// Temps entre l'ouverture de la session et l'affichage de l'historique
    /// hors ligne (`None` : pas affiché) : mesure du lot H.
    pub fn offline_shown_after(&self) -> Option<Duration> {
        self.offline.shown_after
    }

    /// Compte enregistré de la session en cours, s'il est connu.
    fn offline_user(&self) -> Option<u64> {
        let key = self.current_account()?;
        self.prefs.now.account(key)?.user_id
    }

    fn session_ready(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.ready)
    }

    /// Le compte de la session ouverte (connu dès que `store.me` l'est, donc
    /// à READY) a sa partie du cache d'images ; sans session, il n'y en a pas. Rien n'est envoyé tant que
    /// le compte ne change pas.
    fn images_account_tick(&mut self) {
        let user = self.store.me.as_ref().map(|u| u.id).filter(|_| self.current.is_some());
        if self.offline.images_user != Some(user) {
            self.offline.images_user = Some(user);
            self.images.set_account(user);
            self.desk.set_account(user);
        }
    }

    /// À chaque image : réponses du fil, effacements, demandes, enregistrement.
    pub(in crate::ui) fn offline_tick(&mut self) {
        self.images_account_tick();
        // Les dossiers d'images des comptes retirés suivent la liste des comptes,
        // avec ou sans historique hors ligne.
        let kept = self.kept_users();
        if let Some(users) = sweep(&mut self.offline.images_known, &mut self.offline.images_swept, kept.clone()) {
            self.images.keep_only(users);
        }
        if !self.offline.attached {
            return;
        }
        let loaded = self.local.loaded;
        let enabled = crate::plugins::on(crate::plugins::Id::OfflineHistory);
        if loaded && self.offline.enabled != Some(enabled) {
            if !enabled {
                self.offline.backend.purge_all();
            }
            self.offline.enabled = Some(enabled);
        }
        // Comptes de la liste, hors ceux qu'on retire : les autres n'ont plus d'historique.
        if let Some(users) = sweep(&mut self.offline.known, &mut self.offline.swept, kept) {
            self.offline.backend.keep_only(users);
        }
        self.offline_receive();
        let user = self.offline_user();
        if self.current.is_none() {
            self.offline.asked = None;
            self.offline.last_save = None;
            self.offline.saved = None;
            self.offline.capture = Capture::default();
        }
        // Session qui s'ouvre (pas encore READY) : son instantané est demandé une fois.
        if let Some(u) = user
            && !self.session_ready()
            && self.store.me.is_none()
            && self.offline.asked.is_none_or(|(a, _)| a != u)
            && (!loaded || enabled)
        {
            self.offline.asked = Some((u, Instant::now()));
            self.offline.backend.load(u);
        }
        if loaded && enabled && self.session_ready() {
            match self.offline.last_save {
                // Début de la session : le premier instantané attend un peu d'usage.
                None => self.offline.last_save = Some(first_save_mark(Instant::now())),
                Some(at) if at.elapsed() >= SAVE_EVERY => self.offline_save(),
                Some(_) => {}
            }
        }
    }

    fn offline_receive(&mut self) {
        for e in self.offline.backend.poll() {
            let OfflineEvent::Loaded { user, snapshot, took } = e;
            let Some(snap) = snapshot else { continue };
            // Seulement pour la session qui l'a demandé, et avant READY.
            if self.offline_user() != Some(user) || self.session_ready() || !self.offline.asked.is_some_and(|(a, _)| a == user) {
                continue;
            }
            if self.store.apply_prepared(*snap) {
                // Le salon affiché est rafraîchi tout de suite (sans attendre READY).
                if let Some(c) = self.store.channel {
                    self.store.ensure_history(c);
                }
                self.scroll_to_bottom = true;
                let after = self.offline.asked.map_or(took, |(_, at)| at.elapsed());
                self.offline.shown_after = Some(after);
                let line = of::shown(self.lang, after.as_millis());
                self.local_log(&line);
                self.ctx.request_repaint();
            }
        }
    }

    /// Enregistre l'instantané de la session s'il a changé depuis le dernier.
    fn offline_save(&mut self) {
        self.offline.last_save = Some(Instant::now());
        let Some(user) = self.offline_user() else { return };
        if !self.offline.known.as_ref().is_some_and(|k| k.contains(&user)) || self.store.me.as_ref().map(|u| u.id) != Some(user) {
            return;
        }
        let sig = signature(&self.store);
        if self.offline.saved == Some(sig) {
            return;
        }
        if let Some(snap) = self.offline.capture.snapshot(&self.store) {
            self.offline.backend.save(user, snap);
            self.offline.saved = Some(sig);
        }
    }

    /// Fermeture de la fenêtre : dernier instantané écrit avant de partir.
    pub(in crate::ui) fn offline_exit(&mut self) {
        if !self.offline.attached {
            return;
        }
        if self.local.loaded && crate::plugins::on(crate::plugins::Id::OfflineHistory) && self.session_ready() {
            self.offline_save();
        }
        self.offline.backend.flush(EXIT_WAIT);
    }

    /// Section de la page « Données et confidentialité ».
    pub(in crate::ui) fn offline_settings(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        super::settings::section(ui, t, ot::SECTION.get(lang));
        if !crate::offline::AVAILABLE {
            super::settings::note(ui, t, ot::UNAVAILABLE.get(lang));
            self.journal_settings(ui, t);
            return;
        }
        // Le même interrupteur que la carte du plugin (Paramètres > Plugins).
        let on = self.local.prefs.plugins.on(crate::plugins::Id::OfflineHistory);
        if let Some(v) = super::settings::toggle(ui, ot::KEEP.get(lang), ot::KEEP_TIP.get(lang), Some(on), true) {
            self.set_plugin(crate::plugins::Id::OfflineHistory, v);
        }
        let mut clear = false;
        super::appearance::row(ui, ot::CLEAR.get(lang), ot::CLEAR_TIP.get(lang), |ui| {
            clear = ui.button(ot::CLEAR.get(lang)).clicked();
        });
        if clear {
            self.offline.backend.purge_all();
            // Rien n'est réécrit avant un nouveau changement.
            self.offline.saved = Some(signature(&self.store));
            self.offline.last_save = Some(Instant::now());
            // L'index de la recherche locale (plugin, lot E1) part avec l'historique.
            self.local_search_wipe(true);
            self.notify(ot::CLEARED);
        }
        // Journal des messages supprimés et modifiés (plugin, lot E1).
        self.journal_settings(ui, t);
    }
}

/// Suit la liste des comptes gardés par un fil de fichiers. `known` : la
/// liste telle qu'elle sert à charger et à enregistrer ; `swept` : les
/// fichiers des autres comptes ont pu être effacés. Renvoie la liste à
/// transmettre au fil pour qu'il efface ceux des autres, s'il y a lieu : elle
/// a changé, ou effacer vient de devenir possible ([`App::kept_users`]).
pub(in crate::ui) fn sweep(known: &mut Option<Vec<u64>>, swept: &mut bool, (now, erase): (Vec<u64>, bool)) -> Option<Vec<u64>> {
    if known.as_ref() == Some(&now) && (*swept || !erase) {
        return None;
    }
    *known = Some(now.clone());
    if !erase {
        return None;
    }
    *swept = true;
    Some(now)
}

impl App {
    /// Comptes dont les données locales sont gardées (identifiants triés) :
    /// ceux de la liste, hors ceux qu'on retire. Le booléen dit si les
    /// fichiers des autres comptes peuvent être effacés : pas tant que la
    /// liste n'est pas celle du disque. `settings.toml` refusé, ou verrouillé
    /// au démarrage, elle est vide sans que cela veuille dire « aucun
    /// compte » ; tout effacer, c'était perdre historique, brouillons,
    /// journal, index et messages programmés pour une faute de frappe dans un
    /// fichier (audit 0.1.53).
    pub(super) fn kept_users(&self) -> (Vec<u64>, bool) {
        let mut users: Vec<u64> = self.prefs.now.accounts.iter().filter(|a| !self.forgetting.contains(&a.key)).filter_map(|a| a.user_id).collect();
        users.sort_unstable();
        users.dedup();
        (users, self.prefs.accounts_listed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{AccountKey, MemoryVault, Token};
    use crate::settings::{Account, Settings, SettingsLink, SettingsUpdate};
    use crate::state::model::{Channel, ChannelKind, Guild, Message, User};
    use crate::state::offline::Snapshot;
    use crate::state::{Cmd, Event, Store};
    use std::sync::{Arc, Mutex};

    const ME: u64 = 1_000_000_000_000_000_001;
    const G: u64 = 2_000_000_000_000_000_001;
    const CHAN: u64 = 3_000_000_000_000_000_001;

    #[derive(Default)]
    struct Log {
        loads: Vec<u64>,
        saves: Vec<(u64, Snapshot)>,
        purged: Vec<u64>,
        kept: Vec<Vec<u64>>,
        purged_all: usize,
        flushed: usize,
        pending: Vec<OfflineEvent>,
    }

    #[derive(Clone, Default)]
    struct Disk(Arc<Mutex<Log>>);

    impl OfflineDisk for Disk {
        fn load(&mut self, user: u64) {
            self.0.lock().unwrap().loads.push(user);
        }
        fn save(&mut self, user: u64, s: Snapshot) {
            self.0.lock().unwrap().saves.push((user, s));
        }
        fn purge(&mut self, user: u64) {
            self.0.lock().unwrap().purged.push(user);
        }
        fn keep_only(&mut self, users: Vec<u64>) {
            self.0.lock().unwrap().kept.push(users);
        }
        fn purge_all(&mut self) {
            self.0.lock().unwrap().purged_all += 1;
        }
        fn flush(&mut self, _: Duration) {
            self.0.lock().unwrap().flushed += 1;
        }
        fn poll(&mut self) -> Vec<OfflineEvent> {
            std::mem::take(&mut self.0.lock().unwrap().pending)
        }
    }

    /// Réseau factice : connecté, READY seulement quand le test le pousse.
    #[derive(Clone, Default)]
    struct Net {
        events: Arc<Mutex<Vec<Event>>>,
        sent: Arc<Mutex<Vec<Cmd>>>,
    }

    impl crate::ui::Backend for Net {
        fn set_wake(&mut self, _: crate::ui::Wake) {}
        fn connect(&mut self, _: Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
        fn send(&mut self, cmds: Vec<Cmd>) {
            self.sent.lock().unwrap().extend(cmds);
        }
    }

    fn guild() -> Guild {
        Guild::new(G, "Alpha".into(), vec![Channel { id: CHAN, name: "général".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: Some(Vec::new()), slowmode: 0 }])
    }

    fn msg(id: u64, text: &str) -> Message {
        Message {
            id,
            channel_id: CHAN,
            guild_id: Some(G),
            author_id: 7,
            author: "Alice".into(),
            author_avatar: crate::state::model::Avatar::default_for(7),
            content: text.into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    fn cached() -> Snapshot {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        s.select_guild(G);
        s.apply(Event::History { channel_id: CHAN, before: None, messages: vec![msg(10, "gardé sur le disque")] });
        Snapshot::capture(&s).unwrap()
    }

    /// Réglages d'un compte enregistré, le dernier ouvert.
    fn settings() -> Settings {
        let key = AccountKey::of_user(ME);
        Settings { last_account: Some(key.clone()), accounts: vec![Account { user_id: Some(ME), name: Some("Moi".into()), ..Account::new(key) }], ..Settings::default() }
    }

    /// Application dont le compte enregistré s'ouvre au démarrage (coffre en mémoire).
    fn app(net: Net, disk: Disk) -> App {
        app_with(net, disk, Some(SettingsUpdate::Loaded(settings())))
    }

    /// `first` : ce que la première lecture de `settings.toml` a donné.
    fn app_with(net: Net, disk: Disk, first: Option<SettingsUpdate>) -> App {
        let ctx = egui::Context::default();
        let key = AccountKey::of_user(ME);
        let (link, _) = SettingsLink::open(None, false, crate::theme::WatchConfig::default());
        let boot = crate::ui::Boot {
            backend: Box::new(net),
            store: Store::new(),
            theme: crate::theme::ThemeLink::open(None, false, crate::theme::WatchConfig::default()),
            settings: (link, first),
            accounts: crate::account::AccountLink::start(Arc::new(MemoryVault::with([(key, Token::from("faux.jeton.historique"))]))),
            env_token: None,
            legacy: None,
            images: crate::images::Images::disabled(ctx.clone()),
        };
        let mut app = App::with_context(ctx, boot);
        app.attach_offline(Box::new(disk));
        // `local.toml` lu (option active par défaut).
        app.local.loaded = true;
        app
    }

    /// Images jusqu'à ce que la session soit ouverte (coffre lu sur son fil).
    fn until_session(app: &mut App) {
        for _ in 0..500 {
            app.logic_pass();
            if app.current.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("session jamais ouverte");
    }

    #[test]
    fn cache_shows_before_ready_and_ready_replaces_it() {
        let (net, disk) = (Net::default(), Disk::default());
        let mut app = app(net.clone(), disk.clone());
        until_session(&mut app);
        app.logic_pass();
        assert_eq!(disk.0.lock().unwrap().loads, vec![ME], "instantané demandé une fois, à l'ouverture");
        disk.0.lock().unwrap().pending.push(OfflineEvent::Loaded { user: ME, snapshot: Some(Box::new(cached().prepare())), took: Duration::from_millis(3) });
        app.logic_pass();
        assert!(app.offline_shown_after().is_some());
        assert_eq!(app.store.channel, Some(CHAN));
        assert_eq!(app.store.chans[&CHAN].msgs[0].content, "gardé sur le disque");
        app.flush_commands();
        assert!(net.sent.lock().unwrap().contains(&Cmd::History { channel_id: CHAN, before: None }), "page fraîche demandée sans attendre READY");
        // L'interface principale s'affiche (pas l'écran de connexion).
        let out = crate::ui::tests::frame(&mut app, Vec::new());
        assert!(crate::ui::tests::find(&out, "gardé sur le disque").is_some());

        // READY puis la page fraîche : le cache est remplacé.
        net.events.lock().unwrap().push(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        app.logic_pass();
        assert!(!app.store.chans[&CHAN].msgs.is_empty(), "rien ne disparaît à READY");
        net.events.lock().unwrap().push(Event::History { channel_id: CHAN, before: None, messages: vec![msg(11, "frais")] });
        app.logic_pass();
        assert_eq!(app.store.chans[&CHAN].msgs.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(), vec!["frais"]);

        // Fermeture : instantané écrit, puis attente du fil.
        app.offline_exit();
        let log = disk.0.lock().unwrap();
        assert_eq!(log.saves.len(), 1);
        assert_eq!(log.saves[0].0, ME);
        assert_eq!(log.saves[0].1.chans[0].msgs[0].content, "frais");
        assert_eq!(log.flushed, 1);
        // Aucun jeton dans ce qui part sur le disque.
        let text = log.saves[0].1.clone().encode();
        assert!(!text.windows(b"faux.jeton".len()).any(|w| w == b"faux.jeton"));
    }

    /// Deux enregistrements séparés par un seul message nouveau : les listes
    /// des serveurs et des MP ne sont ni refaites ni recopiées, et les
    /// enregistrements sont espacés de minutes, pas de secondes.
    #[test]
    fn successive_saves_share_the_lists_that_did_not_change() {
        assert!(SAVE_EVERY >= Duration::from_secs(120), "écritures espacées");
        // Premier enregistrement à 15 s, les suivants à SAVE_EVERY.
        let now = Instant::now() + Duration::from_secs(1000);
        let mark = first_save_mark(now);
        assert_eq!(mark + SAVE_EVERY, now + FIRST_SAVE);
        assert!(FIRST_SAVE < SAVE_EVERY);
        let (net, disk) = (Net::default(), Disk::default());
        let mut app = app(net.clone(), disk.clone());
        until_session(&mut app);
        net.events.lock().unwrap().push(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        net.events.lock().unwrap().push(Event::History { channel_id: CHAN, before: None, messages: vec![msg(10, "un")] });
        app.logic_pass();
        app.offline_save();
        net.events.lock().unwrap().push(Event::MessageCreate(msg(11, "deux")));
        app.logic_pass();
        app.offline_save();
        let log = disk.0.lock().unwrap();
        assert_eq!(log.saves.len(), 2, "le second message change la signature");
        let (a, b) = (&log.saves[0].1, &log.saves[1].1);
        assert!(Arc::ptr_eq(&a.guilds, &b.guilds) && Arc::ptr_eq(&a.dms, &b.dms), "serveurs et MP partagés");
        assert_eq!(b.chans[0].msgs.len(), 2);
    }

    #[test]
    fn late_cache_after_ready_is_ignored() {
        let (net, disk) = (Net::default(), Disk::default());
        let mut app = app(net.clone(), disk.clone());
        until_session(&mut app);
        net.events.lock().unwrap().push(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        app.logic_pass();
        disk.0.lock().unwrap().pending.push(OfflineEvent::Loaded { user: ME, snapshot: Some(Box::new(cached().prepare())), took: Duration::ZERO });
        app.logic_pass();
        assert!(app.offline_shown_after().is_none());
        assert!(app.store.chans.get(&CHAN).is_none_or(|cs| !cs.offline));
    }

    #[test]
    fn logout_option_and_clear_erase_the_history() {
        let (net, disk) = (Net::default(), Disk::default());
        let mut app = app(net.clone(), disk.clone());
        until_session(&mut app);
        assert_eq!(disk.0.lock().unwrap().kept.first(), Some(&vec![ME]), "fichiers des comptes inconnus effacés");
        // Déconnexion : le compte part de la liste des comptes gardés.
        app.forgetting.push(AccountKey::of_user(ME));
        app.logic_pass();
        assert_eq!(disk.0.lock().unwrap().kept.last(), Some(&Vec::new()));
        // Option coupée : tout est effacé, une fois.
        app.set_plugin(crate::plugins::Id::OfflineHistory, false);
        app.logic_pass();
        app.logic_pass();
        assert_eq!(disk.0.lock().unwrap().purged_all, 1);
        // Section de « Données et confidentialité » : dessinée, avec son option.
        app.show_settings(super::super::settings::Page::DataPrivacy);
        app.ctx.enable_accesskit();
        let mut out = None;
        // Écran très haut : toute la page tient sans défilement.
        for _ in 0..3 {
            app.logic_pass();
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 3000.0))), ..Default::default() };
            let mut o = app.ctx.clone().run_ui(raw, |ui| app.ui_pass(ui));
            o.textures_delta.clear();
            out = Some(o);
        }
        let out = out.unwrap();
        let label = ot::CLEAR.get(app.lang);
        assert!(crate::ui::tests::find(&out, label).is_some(), "« {label} » proposé, même sans session");
        // « Effacer maintenant » : tout est effacé.
        crate::ui::tests::click(&mut app, label);
        assert_eq!(disk.0.lock().unwrap().purged_all, 2);
    }

    /// `settings.toml` refusé, ou pas encore lu : la liste des comptes est
    /// vide sans que cela veuille dire « aucun compte ». Rien n'est effacé
    /// (audit 0.1.53 : tout l'historique partait au premier lancement avec un
    /// fichier abîmé). La liste lue, le tri reprend.
    #[test]
    fn nothing_is_erased_before_the_account_list_is_read() {
        for first in [Some(SettingsUpdate::FileError("ligne 3 : valeur attendue".into())), None] {
            let (net, disk) = (Net::default(), Disk::default());
            let mut app = app_with(net, disk.clone(), first);
            for _ in 0..5 {
                app.logic_pass();
            }
            assert_eq!(app.kept_users(), (Vec::new(), false));
            assert!(disk.0.lock().unwrap().kept.is_empty(), "liste inconnue : rien à effacer");
            // Un compte ouvert pendant cette session sert, sans rien effacer.
            app.prefs.now.accounts.push(Account { user_id: Some(7), ..Account::new(AccountKey::of_user(7)) });
            app.logic_pass();
            assert_eq!(app.offline.known, Some(vec![7]));
            assert!(disk.0.lock().unwrap().kept.is_empty());
            // Le fichier est enfin lu : seuls ses comptes, et celui qu'on vient
            // d'ajouter, gardent leur historique.
            app.prefs.read(settings());
            app.logic_pass();
            assert_eq!(disk.0.lock().unwrap().kept.last(), Some(&vec![7, ME]));
            assert_eq!(disk.0.lock().unwrap().kept.len(), 1, "une seule fois");
        }
    }

    /// La liste part au fil quand elle change, et une fois quand effacer
    /// devient possible sans qu'elle ait changé.
    #[test]
    fn the_sweep_waits_for_the_right_to_erase() {
        let (mut known, mut swept) = (None, false);
        assert_eq!(sweep(&mut known, &mut swept, (vec![1], false)), None);
        assert_eq!((known.clone(), swept), (Some(vec![1]), false));
        assert_eq!(sweep(&mut known, &mut swept, (vec![1], true)), Some(vec![1]), "même liste, enfin lue");
        assert_eq!(sweep(&mut known, &mut swept, (vec![1], true)), None);
        assert_eq!(sweep(&mut known, &mut swept, (Vec::new(), true)), Some(Vec::new()), "compte retiré");
        known = None;
        assert_eq!(sweep(&mut known, &mut swept, (Vec::new(), true)), Some(Vec::new()), "option rallumée");
    }

    #[test]
    fn no_save_without_a_listed_account_or_with_option_off() {
        let (net, disk) = (Net::default(), Disk::default());
        let mut app = app(net.clone(), disk.clone());
        until_session(&mut app);
        net.events.lock().unwrap().push(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild()], dms: Vec::new() });
        app.logic_pass();
        app.set_plugin(crate::plugins::Id::OfflineHistory, false);
        app.logic_pass();
        app.offline_exit();
        assert!(disk.0.lock().unwrap().saves.is_empty(), "option coupée : rien d'écrit");
    }
}
