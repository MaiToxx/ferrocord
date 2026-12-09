//! Le bureau de Windows pour de vrai : toasts et sons (WinRT) dans le fil
//! « ferrocord-bureau », icône de la zone de notification dans le fil de
//! l'interface (Shell_NotifyIcon doit y être appelé : c'est lui qui reçoit
//! ses messages).
//!
//! Notifications d'une application non empaquetée : Windows les affiche sous
//! le nom et l'icône inscrits dans la clé du registre de l'utilisateur
//! `HKCU\Software\Classes\AppUserModelId\Ferrocord` (DisplayName, IconUri),
//! écrite une fois, au premier toast seulement.

use super::tray_menu::{menu_rows, tooltip, Row};
use super::{icon, xml, DeskEvent, Desktop, TrayState, STATUSES};
use crate::images::{decode, disk::Disk, DiskConfig, Source};
use crate::net::Wake;
use crate::state::model::ImageRef;
use crate::audio::clip::{Mixer, Pcm};
use crate::audio::sons::perso::Banque;
use crate::state::notify::{Alert, DeskPrefs, Kind};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerAudioCategory};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier};

/// Identifiant d'application des notifications (AppUserModelID).
const AUMID: &str = crate::state::notify::APP_USER_MODEL_ID;
/// Toasts gardés en vie (leur clic doit encore arriver), au plus.
const LIVE_TOASTS: usize = 8;
/// Fichiers d'avatar des toasts, réutilisés en rond : le dossier reste borné.
const AVATAR_SLOTS: u32 = 16;
/// Tailles CDN essayées dans le cache d'images pour l'avatar (puissances de deux).
const AVATAR_SIZES: [u32; 5] = [64, 128, 32, 256, 16];

enum Job {
    Load,
    Save(DeskPrefs),
    Toast(Alert, [u8; 3]),
    Sound(Kind, u8),
    Silence(Kind),
    Mixer(Arc<dyn Mixer>),
    Account(Option<u64>),
    /// Le salon est lu : ses toasts quittent le centre de notifications.
    Retire(u64),
    /// Lit le réglage de Windows sur les notifications de l'application.
    Status,
}

/// Bureau de Windows.
pub struct Desk {
    jobs: mpsc::Sender<Job>,
    events: mpsc::Receiver<DeskEvent>,
    tray: Option<Tray>,
    accent: [u8; 3],
}

impl Desk {
    /// Démarre le fil du bureau. `source` et `images` : adresses et dossier du
    /// cache d'images (avatars déjà téléchargés ; rien n'est téléchargé ici).
    pub fn start(wake: Wake, source: Arc<dyn Source>, images: Option<PathBuf>) -> Desk {
        let (jobs, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        install_handlers(tx.clone(), wake.clone());
        let worker = Worker { tx, wake, source, images, account: None, disk: None, notifier: None, registered: false, live: VecDeque::new(), players: Vec::new(), sons: Banque::new(crate::audio::sons::perso::dossier()).avec_discord(crate::audio::sons::discord::dossier(), false), slot: 0, mixer: None };
        // Sans fil, les demandes sont perdues sans bruit : l'application reste utilisable.
        let _ = std::thread::Builder::new().name("ferrocord-bureau".into()).spawn(move || worker.run(rx));
        Desk { jobs, events, tray: None, accent: [0, 0, 0] }
    }
}

impl Desktop for Desk {
    fn load_prefs(&mut self) {
        let _ = self.jobs.send(Job::Load);
    }

    fn save_prefs(&mut self, prefs: DeskPrefs) {
        let _ = self.jobs.send(Job::Save(prefs));
    }

    fn toast(&mut self, alert: &Alert) {
        let _ = self.jobs.send(Job::Toast(alert.clone(), self.accent));
    }

    fn sound(&mut self, kind: Kind, volume: u8) {
        let _ = self.jobs.send(Job::Sound(kind, volume));
    }

    fn silence(&mut self, kind: Kind) {
        let _ = self.jobs.send(Job::Silence(kind));
    }

    fn set_account(&mut self, user: Option<u64>) {
        let _ = self.jobs.send(Job::Account(user));
    }

    fn set_call_mixer(&mut self, mixer: Arc<dyn Mixer>) {
        let _ = self.jobs.send(Job::Mixer(mixer));
    }

    fn custom_sounds(&self) -> bool {
        true
    }

    fn retire(&mut self, channel: u64) {
        let _ = self.jobs.send(Job::Retire(channel));
    }

    fn check_blocked(&mut self) {
        let _ = self.jobs.send(Job::Status);
    }

    fn tray(&mut self, state: &TrayState) {
        self.accent = state.accent;
        if !state.visible {
            // Retirer l'objet retire l'icône.
            self.tray = None;
            return;
        }
        match &mut self.tray {
            Some(t) => t.update(state),
            None => self.tray = Tray::new(state),
        }
    }

    fn badge(&mut self, count: u32, color: [u8; 3], label: &str) {
        // Sur le fil de l'interface, celui qui a initialisé COM.
        crate::platform::badge::set_overlay(count, color, label);
    }

    fn poll(&mut self) -> Vec<DeskEvent> {
        self.events.try_iter().collect()
    }
}

/// Clics sur l'icône et son menu : envoyés à l'interface, qui est réveillée.
/// Le survol de l'icône (événements Enter/Move/Leave) ne réveille rien.
fn install_handlers(tx: mpsc::Sender<DeskEvent>, wake: Wake) {
    let (tx2, wake2) = (tx.clone(), wake.clone());
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            let _ = tx2.send(DeskEvent::TrayToggle);
            wake2();
        }
    }));
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let ev = match e.id.as_ref() {
            "show" => DeskEvent::TrayShow,
            "hide" => DeskEvent::TrayHide,
            "restart" => DeskEvent::TrayRestart,
            "quit" => DeskEvent::TrayQuit,
            // Commandes vocales : aucune ne montre la fenêtre.
            "voice:mute" => DeskEvent::TrayMute,
            "voice:deaf" => DeskEvent::TrayDeafen,
            "voice:leave" => DeskEvent::TrayLeave,
            id => match STATUSES.iter().find(|s| id.strip_prefix("status:") == Some(**s)) {
                Some(s) => DeskEvent::TrayStatus(s),
                None => return,
            },
        };
        let _ = tx.send(ev);
        wake();
    }));
}

/// Ce qui fait l'image de l'icône : repère vocal, mentions ou non, couleurs.
type IconKey = (icon::Look, bool, [u8; 3], [u8; 3], [u8; 3], [u8; 3]);

fn icon_key(state: &TrayState) -> IconKey {
    (state.look(), state.mentions > 0, state.accent, state.badge, state.online, state.danger)
}

/// Images d'icône déjà faites : changer d'état ne refait pas les pixels déjà
/// dessinés (les repères vocaux reviennent sans cesse).
#[derive(Default)]
struct Icons(Vec<(IconKey, tray_icon::Icon)>);

/// Images gardées, au plus : cinq repères, avec et sans mentions.
const ICONS_KEPT: usize = 10;

impl Icons {
    fn get(&mut self, key: IconKey) -> Option<tray_icon::Icon> {
        if let Some(i) = self.0.iter().position(|(k, _)| *k == key) {
            // Le plus récemment servi passe en dernier.
            let hit = self.0.remove(i);
            let icon = hit.1.clone();
            self.0.push(hit);
            return Some(icon);
        }
        let (look, mention, accent, badge, online, danger) = key;
        let pixels = icon::rgba_look(icon::TRAY_SIDE, accent, mention.then_some(badge), look, icon::Marks { online, danger });
        let made = tray_icon::Icon::from_rgba(pixels, icon::TRAY_SIDE, icon::TRAY_SIDE).ok()?;
        if self.0.len() >= ICONS_KEPT {
            self.0.remove(0);
        }
        self.0.push((key, made.clone()));
        Some(made)
    }
}

struct Tray {
    icon: TrayIcon,
    state: TrayState,
    icons: Icons,
}

fn menu(state: &TrayState) -> Option<Menu> {
    let menu = Menu::new();
    for row in menu_rows(state) {
        match &row {
            Row::Item { id, label, enabled } => menu.append(&MenuItem::with_id(*id, *label, *enabled, None)).ok()?,
            Row::Check { id, label, checked, enabled } => menu.append(&CheckMenuItem::with_id(id.as_str(), *label, *enabled, *checked, None)).ok()?,
            Row::Separator => menu.append(&PredefinedMenuItem::separator()).ok()?,
            Row::Status { label, enabled, items } => {
                let checks: Vec<CheckMenuItem> = items
                    .iter()
                    .filter_map(|r| match r {
                        Row::Check { id, label, checked, enabled } => Some(CheckMenuItem::with_id(id.as_str(), *label, *enabled, *checked, None)),
                        _ => None,
                    })
                    .collect();
                let refs: Vec<&dyn IsMenuItem> = checks.iter().map(|i| i as &dyn IsMenuItem).collect();
                menu.append(&Submenu::with_items(*label, *enabled, &refs).ok()?).ok()?;
            }
        }
    }
    Some(menu)
}

impl Tray {
    fn new(state: &TrayState) -> Option<Tray> {
        let mut icons = Icons::default();
        let mut b = TrayIconBuilder::new().with_tooltip(tooltip(state)).with_menu_on_left_click(false);
        if let Some(i) = icons.get(icon_key(state)) {
            b = b.with_icon(i);
        }
        if let Some(m) = menu(state) {
            b = b.with_menu(Box::new(m));
        }
        Some(Tray { icon: b.build().ok()?, state: state.clone(), icons })
    }

    /// Ne touche à l'icône, à l'infobulle et au menu que si ce qu'ils montrent change.
    fn update(&mut self, state: &TrayState) {
        let old = &self.state;
        if old == state {
            return;
        }
        if icon_key(old) != icon_key(state) {
            let _ = self.icon.set_icon(self.icons.get(icon_key(state)));
        }
        let new_tip = tooltip(state);
        if tooltip(old) != new_tip {
            let _ = self.icon.set_tooltip(Some(new_tip));
        }
        if super::tray_menu::menu_changed(old, state) {
            self.icon.set_menu(menu(state).map(|m| Box::new(m) as Box<dyn tray_icon::menu::ContextMenu>));
        }
        self.state = state.clone();
    }
}

struct Worker {
    tx: mpsc::Sender<DeskEvent>,
    wake: Wake,
    source: Arc<dyn Source>,
    images: Option<PathBuf>,
    /// Compte ouvert, et sa partie du cache d'images (ouverte à la première lecture).
    account: Option<u64>,
    disk: Option<Disk>,
    notifier: Option<ToastNotifier>,
    registered: bool,
    live: VecDeque<ToastNotification>,
    /// Lecteurs des sons, du moins récemment servi au plus récent.
    players: Vec<(Kind, MediaPlayer)>,
    /// Sons fabriqués à la demande (rien tant qu'aucun son n'est joué).
    sons: Banque,
    /// Sortie de l'appel en cours, si un vrai vocal est branché.
    mixer: Option<Arc<dyn Mixer>>,
    slot: u32,
}

impl Worker {
    /// Attend les demandes (bloqué sur la file : aucun réveil au repos).
    fn run(mut self, rx: mpsc::Receiver<Job>) {
        for job in rx {
            match job {
                Job::Load => {
                    let prefs = super::default_path().map(|p| super::read_prefs(&p)).unwrap_or_default();
                    self.sons.set_discord(prefs.discord_sounds);
                    self.send(DeskEvent::Prefs(prefs));
                }
                Job::Save(p) => {
                    self.sons.set_discord(p.discord_sounds);
                    if let Some(path) = super::default_path()
                        && let Err(e) = super::write_prefs(&path, &p)
                    {
                        self.send(DeskEvent::SaveFailed(e.to_string()));
                    }
                }
                Job::Toast(a, accent) => {
                    let _ = self.show(&a, accent);
                }
                Job::Sound(kind, volume) => {
                    let _ = self.play(kind, volume);
                }
                Job::Silence(kind) => self.silence(kind),
                Job::Mixer(m) => self.mixer = Some(m),
                Job::Account(u) => {
                    self.account = u;
                    self.disk = None;
                }
                Job::Retire(channel) => retire_toasts(&WinHistory, channel),
                Job::Status => {
                    let blocked = self.notifier().map(|n| blocked_by(n.Setting())).unwrap_or(false);
                    self.send(DeskEvent::Blocked(blocked));
                }
            }
        }
    }

    fn send(&self, e: DeskEvent) {
        let _ = self.tx.send(e);
        (self.wake)();
    }

    /// Nom et icône des notifications, inscrits une fois par lancement.
    fn register(&mut self, accent: [u8; 3]) {
        if self.registered {
            return;
        }
        self.registered = true;
        let logo = crate::platform::config_dir().map(|d| d.join("ferrocord").join("ferrocord.png"));
        let logo = logo.filter(|p| write_png(p, icon::LOGO_SIDE, icon::rgba(icon::LOGO_SIDE, accent, None)).is_ok());
        if let Ok(key) = windows_registry::CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{AUMID}")) {
            let _ = key.set_string("DisplayName", crate::state::notify::APP_NAME);
            if let Some(p) = logo {
                let _ = key.set_string("IconUri", p.to_string_lossy());
            }
        }
    }

    /// Émetteur de toasts de l'application, créé à la première demande.
    fn notifier(&mut self) -> windows::core::Result<&ToastNotifier> {
        if self.notifier.is_none() {
            self.notifier = Some(ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?);
        }
        self.notifier.as_ref().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }

    fn show(&mut self, a: &Alert, accent: [u8; 3]) -> windows::core::Result<()> {
        self.register(accent);
        self.notifier()?;
        let avatar = a.avatar.and_then(|r| self.avatar_file(&r)).map(|p| xml::file_uri(&p));
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml::toast(a, avatar.as_deref())))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        // Même étiquette par salon : la nouvelle remplace l'ancienne dans le centre de notifications.
        toast.SetTag(&HSTRING::from(toast_tag(a.channel)))?;
        toast.SetGroup(&HSTRING::from(AUMID))?;
        let (tx, wake, guild, channel) = (self.tx.clone(), self.wake.clone(), a.guild, a.channel);
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(DeskEvent::Open { guild, channel });
            wake();
            Ok(())
        }))?;
        if let Some(n) = &self.notifier {
            n.Show(&toast)?;
        }
        if self.live.len() >= LIVE_TOASTS {
            self.live.pop_front();
        }
        self.live.push_back(toast);
        Ok(())
    }

    /// Avatar déjà dans le cache d'images, converti en PNG (les toasts ne
    /// lisent pas le WebP du CDN). Rien n'est téléchargé.
    fn avatar_file(&mut self, image: &ImageRef) -> Option<PathBuf> {
        let dir = self.images.clone()?;
        // Les avatars sont dans la partie du compte ouvert : aucun sans compte.
        let account = self.account?;
        if self.disk.is_none() {
            self.disk = Disk::open(DiskConfig::new(crate::images::disk::account_dir(&dir, account))).ok();
        }
        let disk = self.disk.as_ref()?;
        let bytes = AVATAR_SIZES.iter().find_map(|s| disk.get(&crate::net::cdn::cache_key(&self.source.url(image, *s))))?;
        let img = decode::decode(&bytes, decode::MIN_ACCEPTED_SIDE).ok()?.thumbnail(64, 64).to_rgba8();
        let (w, h) = img.dimensions();
        self.slot = (self.slot + 1) % AVATAR_SLOTS;
        let path = dir.parent()?.join("toasts").join(format!("avatar-{}.png", self.slot));
        write_png(&path, w.max(h), img.into_raw()).ok().filter(|_| w == h).map(|_| path)
    }

    fn play(&mut self, kind: Kind, volume: u8) -> windows::core::Result<()> {
        // Fabriqué (ou lu dans le dossier de l'utilisateur) ici, hors du fil d'interface.
        let son = self.sons.son(kind);
        // L'interface règle la cadence des sonneries d'après l'origine du son réellement joué.
        crate::audio::sons::discord::publier_origine(kind, son.discord);
        let volume01 = f32::from(volume.min(100)) / 100.0;
        // Pendant un appel : mêlé à la sortie de l'appel. Un lecteur de Windows
        // à part coupait le son de l'appel le temps du son (constaté, 0.1.28).
        if let Some(m) = &self.mixer
            && m.play(mixer_id(kind), Pcm { channels: 2, data: son.pcm.clone() }, volume01)
        {
            return Ok(());
        }
        let source = media_source(&son.wav)?;
        let player = self.player(kind)?;
        player.SetSource(&source)?;
        player.SetVolume(f64::from(volume.min(100)) / 100.0)?;
        player.Play()
    }

    /// Lecteur pour `kind` : le sien s'il en a déjà un (le son repart du
    /// début), sinon un lecteur au repos, sinon un nouveau ; au-delà de
    /// [`PLAYERS`], le plus ancien est repris. Une arrivée dans le salon ne
    /// coupe donc pas la sonnerie.
    fn player(&mut self, kind: Kind) -> windows::core::Result<MediaPlayer> {
        let at = match self.players.iter().position(|(k, _)| *k == kind).or_else(|| self.players.iter().position(|(_, p)| !playing(p))) {
            Some(i) => i,
            None if self.players.len() < PLAYERS => {
                let player = MediaPlayer::new()?;
                // Son d'interface, pas un média : la catégorie par défaut (« Media »)
                // entre dans la gestion des médias de Windows, qui peut baisser ou
                // couper les autres flux.
                let _ = player.SetAudioCategory(MediaPlayerAudioCategory::SoundEffects);
                // Pas d'entrée dans les commandes multimédias de Windows (touches
                // lecture/pause, volet du volume) pour un simple son d'interface.
                let _ = player.CommandManager().and_then(|c| c.SetIsEnabled(false));
                self.players.push((kind, player));
                self.players.len() - 1
            }
            None => 0,
        };
        let (_, player) = self.players.remove(at);
        self.players.push((kind, player.clone()));
        Ok(player)
    }

    /// Arrête le son de `kind` s'il joue encore.
    fn silence(&mut self, kind: Kind) {
        for (_, p) in self.players.iter().filter(|(k, _)| *k == kind) {
            let _ = p.Pause();
        }
        if let Some(m) = &self.mixer {
            m.stop(mixer_id(kind));
        }
    }
}

/// Étiquette du toast d'un salon : un seul par salon dans le centre de notifications.
fn toast_tag(channel: u64) -> String {
    channel.to_string()
}

/// Historique du centre de notifications (double dans les essais).
trait History {
    /// Retire le toast `tag` du groupe `group` de l'application `app`.
    fn remove(&self, tag: &str, group: &str, app: &str);
}

/// Historique de Windows.
struct WinHistory;

impl History for WinHistory {
    fn remove(&self, tag: &str, group: &str, app: &str) {
        // Erreurs ignorées : sans entrée d'historique (déjà lue, déjà fermée), il n'y a rien à retirer.
        let _ = ToastNotificationManager::History().and_then(|h| h.RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(group), &HSTRING::from(app)));
    }
}

/// Retire du centre de notifications le toast du salon `channel`, lu.
fn retire_toasts(history: &dyn History, channel: u64) {
    history.remove(&toast_tag(channel), AUMID, AUMID);
}

/// Windows bloque-t-il les notifications de l'application (réglages du
/// système, stratégie de groupe, manifeste) ? Une erreur ne le dit pas : elle
/// compte comme « non bloqué ». Une application de bureau sans entrée dans
/// les réglages de Windows répond `0x80070490` (élément introuvable) : elle
/// peut encore envoyer des toasts, qui créent l'entrée.
fn blocked_by(setting: windows::core::Result<NotificationSetting>) -> bool {
    // Adapté de Serein (crates/platform/src/notifications.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
    matches!(setting, Ok(s) if s != NotificationSetting::Enabled)
}

/// Numéro du son de `kind` dans la sortie d'un appel : loin de ceux des
/// sons du tableau et des messages vocaux, qui comptent à partir de zéro.
fn mixer_id(kind: Kind) -> u64 {
    u64::MAX - kind as u64
}

/// Lecteurs gardés, au plus : sonnerie, son du vocal et notification peuvent se chevaucher.
const PLAYERS: usize = 3;

fn playing(p: &MediaPlayer) -> bool {
    let state = p.PlaybackSession().and_then(|s| s.PlaybackState());
    matches!(state, Ok(MediaPlaybackState::Playing | MediaPlaybackState::Opening | MediaPlaybackState::Buffering))
}

/// Source de lecture d'un fichier WAV tenu en mémoire (aucun fichier temporaire).
fn media_source(wav: &[u8]) -> windows::core::Result<MediaSource> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(wav)?;
    writer.StoreAsync()?.join()?;
    // Le flux reste ouvert quand l'écrivain est lâché.
    writer.DetachStream()?;
    stream.Seek(0)?;
    MediaSource::CreateFromStream(&stream, &HSTRING::from("audio/wav"))
}

/// Écrit une image carrée RGBA en PNG (fichier voisin puis renommage).
fn write_png(path: &Path, side: u32, rgba: Vec<u8>) -> image::ImageResult<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let img = image::RgbaImage::from_raw(side, side, rgba).ok_or_else(|| image::ImageError::Parameter(image::error::ParameterError::from_kind(image::error::ParameterErrorKind::DimensionMismatch)))?;
    let tmp = path.with_extension("png.tmp");
    img.save_with_format(&tmp, image::ImageFormat::Png)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Double de l'historique : note les retraits demandés.
    #[derive(Default)]
    struct Recorded(RefCell<Vec<(String, String, String)>>);

    impl History for Recorded {
        fn remove(&self, tag: &str, group: &str, app: &str) {
            self.0.borrow_mut().push((tag.into(), group.into(), app.into()));
        }
    }

    /// Le salon lu retire le toast posé avec la même étiquette et le même groupe.
    #[test]
    fn a_read_channel_retires_the_toast_it_was_tagged_with() {
        let h = Recorded::default();
        retire_toasts(&h, 1234567890123456789);
        assert_eq!(*h.0.borrow(), [("1234567890123456789".to_string(), AUMID.to_string(), AUMID.to_string())]);
        assert_eq!(toast_tag(1234567890123456789), "1234567890123456789");
    }

    /// Seul un refus explicite de Windows est « bloqué » ; une entrée absente
    /// (`0x80070490`) ou toute autre erreur ne l'est pas.
    #[test]
    fn only_an_explicit_refusal_is_blocked() {
        assert!(!blocked_by(Ok(NotificationSetting::Enabled)));
        for refused in [NotificationSetting::DisabledForApplication, NotificationSetting::DisabledForUser, NotificationSetting::DisabledByGroupPolicy, NotificationSetting::DisabledByManifest] {
            assert!(blocked_by(Ok(refused)), "{refused:?}");
        }
        assert!(!blocked_by(Err(windows::core::Error::from(windows::core::HRESULT(0x80070490_u32 as i32)))));
        assert!(!blocked_by(Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))));
    }

    /// Windows sait ouvrir nos WAV depuis la mémoire et y lit la bonne durée.
    /// La source est seulement ouverte : aucun lecteur, aucune sortie audio.
    #[test]
    fn windows_ouvre_les_sons_depuis_la_memoire() {
        for kind in [Kind::VoiceMute, Kind::Ring] {
            let pcm = crate::audio::sons::integre(kind);
            let source = media_source(&crate::audio::sons::synth::wav(&pcm)).unwrap();
            source.OpenAsync().unwrap().join().unwrap();
            let ticks = source.Duration().unwrap().Value().unwrap().Duration;
            let voulu = (pcm.len() / 2) as i64 * 10_000_000 / i64::from(crate::audio::sons::synth::FREQ);
            assert!((ticks - voulu).abs() < 100_000, "{kind:?} : {ticks} pour {voulu}");
        }
    }
}
