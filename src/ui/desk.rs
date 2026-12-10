//! Notifications de bureau côté interface : décision à la réception
//! (`state::notify`), pastille et titre de la fenêtre, icône de la zone de
//! notification, fermeture dans la zone, section « Bureau » de la page
//! Notifications. Le système est derrière `desk::Desktop`.
//!
//! Rien ne tourne en boucle : tout se fait quand un événement arrive
//! (message, clic sur l'icône ou une notification, réglage changé) ; le
//! titre et l'icône ne sont touchés que si leur contenu change.

use super::settings::{note, section, toggle};
use super::App;
use crate::desk::{tray_channel, DeskEvent, Desktop, TrayState, TrayVoice};
use crate::i18n::table::notify::{f as nf, t as nt};
use crate::state::model::Message;
use crate::state::notify::{self, DeskPrefs, Kind, Throttle};
use crate::state::usersettings::schema::{Key, SValue};
use crate::theme::Tokens;
use eframe::egui::{self, ViewportCommand};
use std::time::{Duration, Instant};

/// Après la dernière parole entendue, l'icône de la zone de notification garde
/// l'anneau « je parle » ce temps-là : « parle » bascule plusieurs fois par
/// seconde (silences entre les syllabes), l'icône ne doit pas clignoter.
pub(super) const SPEAK_HOLD: Duration = Duration::from_millis(300);
/// Écart minimal entre deux mises à jour de l'icône dues à la seule parole.
pub(super) const TRAY_SPEECH_EVERY: Duration = Duration::from_millis(150);

/// « Je parle », lissé pour l'icône : passe à vrai tout de suite, ne revient à
/// faux qu'après [`SPEAK_HOLD`] sans parole.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SpeakHold {
    shown: bool,
    heard: Option<Instant>,
}

impl SpeakHold {
    /// Valeur montrée à l'instant `now`, `speaking` étant l'état brut.
    pub(super) fn step(&mut self, speaking: bool, now: Instant) -> bool {
        if speaking {
            self.heard = Some(now);
            self.shown = true;
        } else if self.shown && self.heard.is_none_or(|h| now.saturating_duration_since(h) >= SPEAK_HOLD) {
            self.shown = false;
        }
        self.shown
    }

    /// Temps restant avant le retour à « en appel » (pour réveiller l'interface à ce moment-là).
    fn pending(&self, now: Instant) -> Option<Duration> {
        let heard = self.heard.filter(|_| self.shown)?;
        Some(SPEAK_HOLD.saturating_sub(now.saturating_duration_since(heard)))
    }
}

/// Fenêtre masquée depuis ce temps : textures d'images et mises en page rendues
/// (choix de Ferrocord, à mesurer : docs/mesures.md, § Arrière-plan).
pub(super) const AWAY_RELEASE: std::time::Duration = std::time::Duration::from_secs(30);

/// Bureau muet (tests, aperçu, avant `App::attach_desktop`).
struct Quiet;

impl Desktop for Quiet {
    fn load_prefs(&mut self) {}
    fn save_prefs(&mut self, _: DeskPrefs) {}
    fn toast(&mut self, _: &notify::Alert) {}
    fn sound(&mut self, _: Kind, _: u8) {}
    fn tray(&mut self, _: &TrayState) {}
    fn poll(&mut self) -> Vec<DeskEvent> {
        Vec::new()
    }
}

pub(super) struct DeskUi {
    pub(super) prefs: DeskPrefs,
    /// `notify.toml` lu : les réglages changés avant ne sont pas écrasés par la lecture.
    touched: bool,
    backend: Box<dyn Desktop>,
    pub(super) throttle: Throttle,
    title: Option<String>,
    tray: Option<TrayState>,
    /// « Je parle » lissé pour l'icône, et l'instant de la dernière mise à jour de l'icône.
    speak: SpeakHold,
    tray_pushed: Option<Instant>,
    /// Dernière pastille posée sur le bouton de la barre des tâches (compte, couleur) ;
    /// zéro au départ : rien n'est posé tant qu'il n'y a pas de mention.
    badge: Option<(u32, [u8; 3])>,
    /// Rouge des aplats déjà calculé, avec les jetons dont il vient.
    danger: Option<([egui::Color32; 3], [u8; 3])>,
    /// « Quitter » demandé : la fermeture n'est plus interceptée.
    quitting: bool,
    /// Fenêtre masquée dans la zone de notification.
    pub(super) hidden: bool,
    /// Depuis quand la fenêtre principale est masquée ou réduite, et si ses textures ont été rendues (lot L92).
    pub(super) away_since: Option<Instant>,
    /// Un jeu plein écran recouvre la fenêtre principale (relevé à chaque image : `App::presence`).
    pub(super) covered: bool,
    pub(super) away_released: bool,
    /// Fil de la mémoire de travail (Windows, branché avec le vrai bureau).
    memory: Option<crate::platform::memoire::Guard>,
    /// Un vrai bureau est branché : sans lui, pas d'icône, donc la croix ferme (aperçu, tests).
    attached: bool,
    /// Sons par événement (lot FF) : appel sortant qui sonne.
    pub(super) watch: super::sounds::Watch,
    /// Salons dont une notification de message est au centre de notifications,
    /// avec le message qu'elle montre (les plus anciens d'abord).
    toasted: Vec<(u64, u64)>,
    /// Windows bloque les notifications de l'application (dernière réponse du bureau).
    blocked: bool,
    /// Dernière demande au bureau sur ce blocage (la page Notifications ouverte les espace).
    blocked_asked: Option<Instant>,
}

/// Salons suivis pour retirer leur notification à la lecture, au plus.
const TOASTED_MAX: usize = 32;
/// Écart minimal entre deux lectures du réglage de Windows sur les notifications.
const BLOCKED_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// Fenêtre recouverte : écart entre deux relevés du premier plan, faute d'événement qui les provoque.
const COVER_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);

impl Default for DeskUi {
    fn default() -> Self {
        DeskUi {
            prefs: DeskPrefs::default(),
            touched: false,
            backend: Box::new(Quiet),
            throttle: Throttle::default(),
            title: None,
            tray: None,
            speak: SpeakHold::default(),
            tray_pushed: None,
            badge: Some((0, [0; 3])),
            danger: None,
            quitting: false,
            hidden: false,
            away_since: None,
            covered: false,
            away_released: false,
            memory: None,
            attached: false,
            watch: Default::default(),
            toasted: Vec::new(),
            blocked: false,
            blocked_asked: None,
        }
    }
}

/// Ce qu'un message reçu demande, calculé avant que le magasin ne le range.
pub(super) struct Pending {
    channel: u64,
    message: u64,
    alert: Option<notify::Alert>,
    /// Son d'un message du salon ouvert, sans notification (lot L115).
    cue: Option<Kind>,
    /// Texte à lire à voix haute (« Notifications lues à voix haute »).
    speech: Option<String>,
}

impl Pending {
    /// Une notification part déjà pour ce message.
    pub(super) fn alerts(&self) -> bool {
        self.alert.is_some()
    }
}

fn rgb(c: egui::Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

impl DeskUi {
    /// Compte ouvert : les avatars des notifications sont lus dans sa partie du cache d'images.
    pub(super) fn set_account(&mut self, user: Option<u64>) {
        self.backend.set_account(user);
    }

    /// Une notification montre le message `message` du salon `channel` : à
    /// retirer du centre de notifications quand le salon sera lu jusque-là.
    fn note_toast(&mut self, channel: u64, message: u64) {
        self.toasted.retain(|(c, _)| *c != channel);
        if self.toasted.len() >= TOASTED_MAX {
            self.toasted.remove(0);
        }
        self.toasted.push((channel, message));
    }

    /// Retire du centre de notifications celles des salons lus jusqu'à leur
    /// message (`acked` : dernier message lu d'un salon, s'il est connu).
    fn retire_read(&mut self, acked: impl Fn(u64) -> Option<u64>) {
        let backend = &mut self.backend;
        self.toasted.retain(|&(channel, message)| {
            let read = acked(channel) >= Some(message);
            if read {
                backend.retire(channel);
            }
            !read
        });
    }
}

impl App {
    /// Branche le vrai bureau (notifications, sons, icône) et lit `notify.toml`.
    pub fn attach_desktop(&mut self, mut d: Box<dyn Desktop>) {
        d.load_prefs();
        // Windows bloque-t-il les notifications ? (dit dans la page Notifications)
        d.check_blocked();
        self.desk.blocked_asked = Some(Instant::now());
        self.desk.backend = d;
        self.desk.tray = None;
        self.desk.attached = true;
        self.desk.memory = crate::platform::memoire::start();
        // Volumes laissés baissés par un arrêt brutal pendant une atténuation : rendus (rien sans journal).
        crate::platform::attenuation::recover();
        self.desk_link_mixer();
    }

    /// Donne au bureau la sortie des appels, pour que les sons s'y mêlent
    /// pendant un appel (dans un sens ou l'autre de branchement).
    pub(in crate::ui) fn desk_link_mixer(&mut self) {
        if let Some(m) = self.media_link().call_mixer() {
            self.desk.backend.set_call_mixer(m);
        }
    }

    /// Réglages de bureau en cours (aperçu, tests).
    pub fn desk_prefs(&self) -> DeskPrefs {
        self.desk.prefs
    }

    /// Fenêtre au premier plan (et pas masquée dans la zone de notification).
    pub(super) fn window_focused(&self) -> bool {
        !self.desk.hidden && self.ctx.input(|i| i.focused)
    }

    /// Une fenêtre de Ferrocord est au premier plan : la principale, ou une
    /// autre (discussion détachée, vidéo détachée). Ce qui s'anime de soi-même
    /// ne joue que dans ce cas ; les notifications, elles, ne regardent que la
    /// fenêtre principale ([`Self::window_focused`]).
    pub(super) fn any_window_focused(&self) -> bool {
        self.window_focused() || self.ctx.input(|i| i.raw.viewports.values().any(|v| v.focused == Some(true)))
    }

    /// Où est la fenêtre pour la cadence et les animations, relevé au début de chaque image :
    /// recouverte par un jeu plein écran d'un autre programme (animations coupées, cadence au plus
    /// bas), inactive (cadence bornée à 60), ou active. Recouverte, la décision est refaite chaque
    /// seconde même sans événement : un jeu fermé rend ses animations à la fenêtre.
    pub(super) fn presence(&mut self) -> crate::rendu::cadence::Presence {
        use crate::rendu::cadence::Presence;
        // Fenêtre réduite ou masquée : le relevé garderait le rectangle d'avant, donc un jeu
        // plein écran la dirait recouverte et le réveil d'une seconde ne s'arrêterait plus.
        // Invisible, elle ne dessine rien : inutile de relever, ni de redemander une image.
        if self.main_hidden || self.desk.hidden {
            self.desk.covered = false;
            return Presence::Inactive;
        }
        let covered = crate::platform::couverture::covered();
        if covered {
            self.ctx.request_repaint_after(COVER_RECHECK);
        }
        if std::mem::replace(&mut self.desk.covered, covered) != covered {
            self.ctx.request_repaint();
        }
        if covered {
            Presence::Covered
        } else if self.any_window_focused() {
            Presence::Active
        } else {
            Presence::Inactive
        }
    }

    /// Avant que le magasin range `m` : faut-il notifier ?
    pub(super) fn desk_before(&self, m: &Message) -> Pending {
        let facts = notify::facts(&self.store, m, self.window_focused());
        let alert = notify::alert(&self.store, m, self.window_focused(), self.lang, self.h24());
        // Salon ouvert, fenêtre au premier plan, bas du salon à l'écran : pas de
        // notification, mais le son discret du client officiel.
        let latest = self.store.chans.get(&m.channel_id).is_some_and(|cs| cs.at_latest());
        let cue = notify::open_channel_cue(&self.store.account.notifs, &facts, latest);
        // Lecture à voix haute : seulement fenêtre au premier plan, et sans rien calculer si le réglage est coupé.
        let speech = (crate::platform::speech::AVAILABLE && self.window_focused()).then(|| notify::spoken(&self.store, m, self.local.prefs.tts_notifs, self.lang, self.h24())).flatten();
        Pending { channel: m.channel_id, message: m.id, alert, cue, speech }
    }

    /// Après : notification, son, clignotement.
    pub(super) fn desk_after(&mut self, p: Pending) {
        if let Some(kind) = p.cue
            && self.desk.throttle.allow(p.channel, Instant::now())
        {
            self.voice_sound(kind);
        }
        if let Some(text) = &p.speech {
            crate::platform::speech::speak(text);
        }
        let Some(a) = p.alert else { return };
        self.desk.note_toast(p.channel, p.message);
        self.desk_alert(a);
    }

    /// Montre une notification (fenêtre, son, clignotement) selon les réglages
    /// de bureau, au plus une par salon toutes les cinq secondes.
    pub(super) fn desk_alert(&mut self, a: notify::Alert) {
        if !self.desk.throttle.allow(a.channel, Instant::now()) {
            return;
        }
        let prefs = self.desk.prefs;
        // Mode streamer : notifications et sons coupés (`state::local`).
        if prefs.toasts && !self.local.prefs.toasts_muted() {
            if prefs.preview {
                self.desk.backend.toast(&a);
            } else {
                self.desk.backend.toast(&a.clone().without_preview(self.lang));
            }
        }
        if prefs.sound_on(a.kind) && !self.local.prefs.sounds_muted() {
            self.desk.backend.sound(a.kind, prefs.volume);
        }
        if prefs.flash && (a.kind == Kind::Mention || a.guild.is_none()) && !self.window_focused() {
            self.ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
    }

    /// Son du vocal (arrivée, départ, micro, sonnerie), selon les mêmes
    /// réglages que les notifications.
    pub(super) fn voice_sound(&mut self, kind: Kind) {
        let prefs = self.desk.prefs;
        if prefs.sound_on(kind) && !self.local.prefs.sounds_muted() {
            self.desk.backend.sound(kind, prefs.volume);
        }
    }

    /// Notification d'un événement qui n'est pas un message (lot FF).
    pub(super) fn desk_toast(&mut self, alert: &notify::Alert) {
        self.desk.backend.toast(alert);
    }

    /// Enregistre des réglages de bureau changés dans une autre section (lot FF).
    pub(super) fn desk_save_prefs(&mut self, p: DeskPrefs) {
        self.desk.prefs = p;
        self.desk.touched = true;
        self.desk.backend.save_prefs(p);
    }

    /// « Écouter » d'un son de la section « Sons ».
    pub(super) fn desk_test_sound(&mut self, kind: Kind, volume: u8) {
        self.desk.backend.sound(kind, volume);
    }

    /// Fait taire un son encore en cours (sonnerie d'un appel décroché ou fini).
    pub(super) fn desk_silence(&mut self, kind: Kind) {
        self.desk.backend.silence(kind);
    }

    /// Le bureau branché lit le dossier des sons personnels (ni aperçu, ni test).
    pub(super) fn desk_custom_sounds(&self) -> bool {
        self.desk.backend.custom_sounds()
    }

    /// Appel entrant (lot V6) : notification (`alert`, à la première
    /// sonnerie) et son de sonnerie, selon les mêmes réglages qu'un message.
    pub(super) fn desk_ring(&mut self, alert: Option<&notify::Alert>) {
        let prefs = self.desk.prefs;
        if let Some(a) = alert {
            if prefs.toasts && !self.local.prefs.toasts_muted() {
                self.desk.backend.toast(a);
            }
            if prefs.flash && !self.window_focused() {
                self.ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
            }
        }
        self.voice_sound(Kind::Ring);
    }

    pub(super) fn show_window(&mut self) {
        self.desk.hidden = false;
        self.ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Ferme vraiment la fenêtre (pas dans la zone de notification) :
    /// redémarrage après une mise à jour (lot C6).
    pub(super) fn quit_app(&mut self) {
        self.desk.quitting = true;
        self.ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    pub(super) fn hide_window(&mut self) {
        self.desk.hidden = true;
        self.ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    /// Ferrocord vient de passer en arrière-plan ou d'en revenir (lot L92) :
    /// « arrière-plan » veut dire fenêtre principale masquée ou réduite, et
    /// aucune autre fenêtre de Ferrocord à voir (tuile détachée, salon détaché).
    pub(super) fn away_changed(&mut self, away: bool, now: Instant) {
        crate::platform::memoire::set_hidden(away);
        self.desk.away_since = away.then_some(now);
        self.desk.away_released = false;
    }

    /// Une autre fenêtre de Ferrocord reste ouverte et vue : tuile vidéo
    /// détachée ou salon détaché (l'incrustation « qui parle » est tolérée).
    fn other_windows_shown(&self) -> bool {
        self.video_ui.detached_shown() || self.has_detached_windows()
    }

    /// À chaque passage de logique (lot L92) : publie au fil de la mémoire
    /// de travail l'entrée, la vidéo regardée et l'appel (atomiques, aucun
    /// réveil), et, en arrière-plan depuis [`AWAY_RELEASE`], rend les textures
    /// d'images et les mises en page gardées : une fenêtre masquée ne dessine
    /// plus, la politique des textures n'y tournerait jamais. Tout revient à
    /// la demande, du cache disque, au retour. Les textures des vidéos
    /// (tuiles, image dans l'image) n'en font pas partie : elles ne se
    /// rechargent pas.
    ///
    /// Le réveil de l'échéance est reposé à chaque passage tant que la
    /// libération n'a pas eu lieu : une demande de repeinte plus proche
    /// (événement de la passerelle) efface la précédente, et egui remet le
    /// délai à zéro à chaque passe. On ne réarme que jusqu'à l'échéance : pas
    /// de boucle.
    pub(super) fn away_tick(&mut self, now: Instant) {
        use crate::platform::memoire;
        let away = self.main_hidden && !self.other_windows_shown();
        if away != self.desk.away_since.is_some() {
            self.away_changed(away, now);
        }
        // Les entrées ne se lisent que fenêtre vue : dans une passe de logique
        // seule, egui rend les événements de la dernière passe complète.
        if !self.main_hidden && self.ctx.input(has_user_input) {
            memoire::note_input();
        }
        // Regarder une vidéo (direct, tuile, lecteur du fil) est une activité.
        if (!self.main_hidden && self.video_ui.watching()) || self.video_ui.detached_shown() || super::player::video_watched(&self.ctx, self.main_hidden) {
            memoire::note_input();
        }
        memoire::set_call(matches!(self.store.voice.conn, crate::state::voice::VoiceConnState::Connected { .. }));
        if let Some(since) = self.desk.away_since.filter(|_| !self.desk.away_released) {
            let elapsed = now.saturating_duration_since(since);
            if elapsed >= AWAY_RELEASE {
                self.desk.away_released = true;
                self.images.release_all();
                super::text_cache::release(&self.ctx);
            } else {
                self.ctx.request_repaint_after(AWAY_RELEASE - elapsed + std::time::Duration::from_millis(100));
            }
        }
    }

    /// À chaque passage de logique : nouvelles du bureau, fermeture, titre, icône.
    pub(super) fn desk_tick(&mut self) {
        self.desk_tick_at(Instant::now());
    }

    /// [`Self::desk_tick`] à l'instant `now` (temps simulé des essais).
    fn desk_tick_at(&mut self, now: Instant) {
        for e in self.desk.backend.poll() {
            match e {
                DeskEvent::Prefs(p) => {
                    if !self.desk.touched {
                        self.desk.prefs = p;
                    }
                }
                DeskEvent::SaveFailed(reason) => {
                    let text = nf::save_failed(self.lang, reason);
                    self.notify(text);
                }
                DeskEvent::Open { guild, channel } => {
                    self.show_window();
                    if self.store.channel_exists(channel) {
                        match guild {
                            Some(g) => self.store.guild = Some(g),
                            None => self.store.select_dms(),
                        }
                        self.open_channel(channel);
                        self.flush_commands();
                    }
                }
                DeskEvent::TrayToggle if self.desk.hidden => self.show_window(),
                DeskEvent::TrayToggle | DeskEvent::TrayHide => self.hide_window(),
                DeskEvent::TrayShow => self.show_window(),
                DeskEvent::TrayStatus(s) => {
                    if let Err(r) = self.store.account.write(Key::Status, SValue::Str(s.to_string())) {
                        self.refused(r);
                    }
                    self.flush_commands();
                }
                // Même fermeture que « Quitter » ; la sortie du programme relance
                // l'exécutable en cours (mécanisme de « Redémarrer pour mettre à jour »).
                DeskEvent::TrayRestart => {
                    crate::install::request_restart();
                    self.desk.quitting = true;
                    self.ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                DeskEvent::TrayQuit => {
                    self.desk.quitting = true;
                    self.ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                // Commandes vocales du menu de l'icône : les mêmes gestes que le panneau
                // de l'appel, sans jamais montrer la fenêtre.
                DeskEvent::TrayMute => self.voice_toggle_mute(),
                DeskEvent::TrayDeafen => self.voice_toggle_deaf(),
                DeskEvent::TrayLeave => self.store.voice_leave(),
                DeskEvent::Blocked(b) => self.desk.blocked = b,
            }
        }
        // Salons lus (ici ou ailleurs) : leurs notifications quittent le centre de notifications.
        let reads = &self.store.reads;
        self.desk.retire_read(|c| reads.acked(c));
        let prefs = self.desk.prefs;
        if self.desk.attached && prefs.tray && prefs.close_to_tray && !self.desk.quitting && self.ctx.input(|i| i.viewport().close_requested()) {
            self.ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_window();
        }
        // Sans icône, une fenêtre masquée ne pourrait plus revenir.
        if self.desk.hidden && !prefs.tray {
            self.show_window();
        }
        let count = if self.online() { self.store.mention_total() } else { 0 };
        let count = if prefs.badge { count } else { 0 };
        let title = notify::window_title(count);
        if self.desk.title.as_ref() != Some(&title) {
            self.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.desk.title = Some(title);
        }
        let status = match self.store.account.value(Key::Status) {
            Some(SValue::Str(s)) if self.online() => Some(s.clone()),
            _ => None,
        };
        let danger = self.desk_badge(count);
        let voice = self.tray_voice(now);
        let state = TrayState {
            visible: prefs.tray,
            mentions: count,
            window_shown: !self.desk.hidden,
            lang: self.lang,
            status,
            accent: rgb(self.theme.colors.accent),
            badge: danger,
            voice,
            self_mute: self.store.voice.self_mute,
            self_deaf: self.store.voice.self_deaf,
            online: rgb(self.theme.colors.online),
            danger,
        };
        if let Some(prev) = self.desk.tray.as_ref()
            && prev != &state
            && let Some(wait) = self.speech_only_wait(prev, &state, now)
        {
            // Seule la parole a changé, trop tôt après la dernière mise à jour : plus tard.
            self.ctx.request_repaint_after(wait);
        } else if self.desk.tray.as_ref() != Some(&state) {
            self.desk.tray_pushed = Some(now);
            self.desk.backend.tray(&state);
            self.desk.tray = Some(state);
        }
        // Retour à « en appel » après le silence : réveil à l'échéance (rien au repos, hors parole).
        if let Some(wait) = self.desk.speak.pending(now) {
            self.ctx.request_repaint_after(wait);
        }
        // Demande d'ami, événement qui commence, appel sortant (lot FF).
        self.sounds_tick();
    }

    /// L'appel en cours tel que l'icône le montre (`None` hors appel) : sourdine
    /// (par moi ou par le serveur), micro coupé (moi, serveur, auditeur de
    /// conférence), « je parle » lissé par [`SpeakHold`].
    fn tray_voice(&mut self, now: Instant) -> Option<TrayVoice> {
        let v = &self.store.voice;
        let Some(my) = v.me else {
            self.desk.speak = SpeakHold::default();
            return None;
        };
        let me = self.store.me.as_ref().map(|m| m.id);
        let state = me.and_then(|m| v.state(m));
        let deafened = v.self_deaf || state.is_some_and(|s| s.deaf);
        let muted = deafened || v.self_mute || state.is_some_and(|s| s.mute) || me.is_some_and(|m| v.listen_only(m));
        let raw = me.is_some_and(|m| v.speaking.contains(&m));
        let name = match my.guild_id {
            Some(_) => v.channel(my.channel_id).map_or("", |c| c.name.as_str()),
            None => self.store.dms.iter().find(|d| d.id == my.channel_id).map_or("", |d| super::words::dm_name(self.lang, &d.name)),
        };
        // Le nom n'est refait que s'il change : par image, seul un compte de références est pris
        // (`Arc<str>`), aucune chaîne n'est allouée.
        let channel = match self.desk.tray.as_ref().and_then(|t| t.voice.as_ref()) {
            Some(prev) if name.chars().filter(|c| !c.is_control()).take(64).eq(prev.channel.chars()) => prev.channel.clone(),
            _ => tray_channel(name),
        };
        let speaking = self.desk.speak.step(raw && !muted, now);
        Some(TrayVoice { muted, deafened, speaking, channel })
    }

    /// Pastille du bouton de la barre des tâches : posée seulement quand le compte
    /// affiché change (ou que l'Explorateur a refait le bouton), jamais à chaque
    /// image. Rend le rouge des aplats, que le repère « micro coupé » reprend.
    fn desk_badge(&mut self, count: u32) -> [u8; 3] {
        let danger = self.desk_danger();
        let last = if crate::platform::badge::take_recreated() { None } else { self.desk.badge };
        // Une pastille vide n'est pas reposée pour une autre couleur ni après un bouton refait.
        let same = match last {
            Some((n, c)) => n == count && (count == 0 || c == danger),
            None => count == 0,
        };
        if !same {
            let label = if count == 0 { String::new() } else { crate::i18n::table::notify::p::unread_mentions(self.lang, u64::from(count)) };
            self.desk.backend.badge(count, danger, &label);
        }
        self.desk.badge = Some((count, danger));
        danger
    }

    /// Rouge des aplats (`danger_fill`) pour la pastille et le repère « micro coupé » :
    /// le calcul assombrit le jeton par paliers, il n'est refait que si ses jetons changent.
    fn desk_danger(&mut self) -> [u8; 3] {
        let c = &self.theme.colors;
        let key = [c.danger, c.danger_bg, c.on_accent];
        match self.desk.danger {
            Some((k, fill)) if k == key => fill,
            _ => {
                let fill = rgb(self.theme.danger_fill());
                self.desk.danger = Some((key, fill));
                fill
            }
        }
    }

    /// Si `new` ne diffère de `prev` que par « je parle » et que la dernière mise à
    /// jour de l'icône est trop récente : le temps à attendre.
    fn speech_only_wait(&self, prev: &TrayState, new: &TrayState, now: Instant) -> Option<Duration> {
        let (a, b) = (prev.voice.as_ref()?, new.voice.as_ref()?);
        if a.speaking == b.speaking || (TrayState { voice: Some(TrayVoice { speaking: a.speaking, ..b.clone() }), ..new.clone() }) != *prev {
            return None;
        }
        let since = now.saturating_duration_since(self.desk.tray_pushed?);
        TRAY_SPEECH_EVERY.checked_sub(since).filter(|d| !d.is_zero())
    }

    /// Section « Bureau » de la page Notifications (sans session aussi).
    pub(super) fn desk_settings(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        section(ui, t, nt::SECTION_DESKTOP.get(lang));
        note(ui, t, nt::DESKTOP_TIP.get(lang));
        // Le réglage de Windows peut changer pendant que la page est ouverte : relu, au plus toutes les quelques secondes.
        if self.desk.attached && self.desk.blocked_asked.is_none_or(|at| at.elapsed() >= BLOCKED_EVERY) {
            self.desk.backend.check_blocked();
            self.desk.blocked_asked = Some(Instant::now());
        }
        if self.desk.blocked {
            ui.add(egui::Label::new(egui::RichText::new(nt::BLOCKED.get(lang)).color(t.colors.danger)).wrap());
        }
        let mut p = self.desk.prefs;
        if let Some(v) = toggle(ui, nt::TOASTS.get(lang), nt::TOASTS_TIP.get(lang), Some(p.toasts), true) {
            p.toasts = v;
        }
        {
            use crate::i18n::table::lotn::t as xt;
            if let Some(v) = toggle(ui, xt::TOAST_PREVIEW.get(lang), xt::TOAST_PREVIEW_TIP.get(lang), Some(p.preview), p.toasts) {
                p.preview = v;
            }
        }
        if let Some(v) = toggle(ui, nt::SOUNDS.get(lang), nt::SOUNDS_TIP.get(lang), Some(p.sounds), true) {
            p.sounds = v;
        }
        let mut test = false;
        let mut volume = p.volume;
        let mut save_volume = false;
        super::appearance::row(ui, nt::VOLUME.get(lang), nt::VOLUME_TIP.get(lang), |ui| {
            let r = ui.add_enabled(p.sounds, egui::Slider::new(&mut volume, 0..=100));
            // Enregistré au lâcher du curseur, pas à chaque pixel.
            save_volume = r.drag_stopped() || (r.changed() && !r.dragged());
            test = ui.add_enabled(p.sounds && volume > 0, egui::Button::new(nt::TEST_SOUND.get(lang))).clicked();
        });
        if let Some(v) = toggle(ui, nt::BADGE.get(lang), nt::BADGE_TIP.get(lang), Some(p.badge), true) {
            p.badge = v;
        }
        if let Some(v) = toggle(ui, nt::FLASH.get(lang), nt::FLASH_TIP.get(lang), Some(p.flash), true) {
            p.flash = v;
        }
        if let Some(v) = toggle(ui, nt::TRAY.get(lang), nt::TRAY_TIP.get(lang), Some(p.tray), true) {
            p.tray = v;
        }
        if let Some(v) = toggle(ui, nt::CLOSE_TO_TRAY.get(lang), nt::CLOSE_TO_TRAY_TIP.get(lang), Some(p.close_to_tray), p.tray) {
            p.close_to_tray = v;
        }
        p.volume = volume;
        let others = DeskPrefs { volume: self.desk.prefs.volume, ..p } != self.desk.prefs;
        if others || save_volume {
            self.desk.prefs = p;
            self.desk.touched = true;
            self.desk.backend.save_prefs(p);
        } else if volume != self.desk.prefs.volume {
            // Suivi pendant le glissement, écrit au lâcher.
            self.desk.prefs.volume = volume;
            self.desk.touched = true;
        }
        if test {
            self.desk.backend.sound(Kind::Mention, volume);
        }
        self.tts_notifs_row(ui);
        // Un interrupteur par son, comme la page « Sons » de Discord (lot FF).
        self.sounds_settings(ui, t);
    }
}

/// Les événements de cette passe contiennent une entrée de l'utilisateur
/// (clavier, souris, texte). Commune à la fenêtre principale (`away_tick`) et
/// aux fenêtres détachées, dont les événements sont rangés dans leur propre
/// état d'entrée et que la passe de logique de la racine ne lit pas.
pub(super) fn has_user_input(i: &egui::InputState) -> bool {
    i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::PointerButton { .. } | egui::Event::PointerMoved(_) | egui::Event::MouseWheel { .. } | egui::Event::Text(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Call, Recorder};

    fn desk_with(r: &Recorder) -> DeskUi {
        DeskUi { backend: Box::new(r.clone()), ..DeskUi::default() }
    }

    fn retired(r: &Recorder) -> Vec<u64> {
        r.calls().into_iter().filter_map(|c| if let Call::Retire(ch) = c { Some(ch) } else { None }).collect()
    }

    /// Un salon lu jusqu'au message de sa notification la retire, une seule fois ; un salon pas
    /// encore lu ou de lecture inconnue la garde.
    #[test]
    fn a_channel_read_up_to_its_toast_retires_it_once() {
        let r = Recorder::default();
        let mut d = desk_with(&r);
        d.note_toast(5, 100);
        d.note_toast(6, 200);
        d.retire_read(|c| if c == 5 { Some(99) } else { None });
        assert!(retired(&r).is_empty(), "pas encore lu jusque-là");
        d.retire_read(|c| if c == 5 { Some(100) } else { None });
        assert_eq!(retired(&r), [5]);
        d.retire_read(|_| Some(1000));
        assert_eq!(retired(&r), [5, 6]);
        d.retire_read(|_| Some(1000));
        assert_eq!(retired(&r), [5, 6], "une fois seulement");
    }

    /// Une nouvelle notification du même salon remplace l'ancienne : lue jusqu'à l'ancien
    /// message seulement, elle reste.
    #[test]
    fn a_newer_toast_of_the_channel_replaces_the_older_one() {
        let r = Recorder::default();
        let mut d = desk_with(&r);
        d.note_toast(5, 100);
        d.note_toast(5, 150);
        d.retire_read(|_| Some(120));
        assert!(retired(&r).is_empty());
        d.retire_read(|_| Some(150));
        assert_eq!(retired(&r), [5]);
    }

    /// Le suivi est borné : au-delà, le plus ancien est oublié.
    #[test]
    fn the_followed_channels_are_bounded() {
        let r = Recorder::default();
        let mut d = desk_with(&r);
        for c in 0..(TOASTED_MAX as u64 + 5) {
            d.note_toast(c + 1, 10);
        }
        assert_eq!(d.toasted.len(), TOASTED_MAX);
        assert_eq!(d.toasted[0].0, 6, "les plus anciens sont partis");
    }

    // --- Menu, icône et pastille pendant un appel (lot L118) ---

    use crate::desk::icon::Look;
    use crate::state::model::{Dm, User};
    use crate::state::voice::{MyVoice, VoiceCmd, VoiceEvent, VoiceState};
    use crate::state::{Cmd, Event, Store};
    use std::sync::{Arc, Mutex};

    /// Fond de l'application : note les commandes envoyées.
    struct Log(Arc<Mutex<Vec<Cmd>>>);

    impl super::super::Backend for Log {
        fn set_wake(&mut self, _: crate::net::Wake) {}
        fn connect(&mut self, _: crate::account::Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn send(&mut self, cmds: Vec<Cmd>) {
            if let Ok(mut v) = self.0.lock() {
                v.extend(cmds);
            }
        }
    }

    const ME: u64 = 1;
    const MP: u64 = 50;

    /// Application sans fenêtre, bureau enregistré, un MP de « Alice Fictive ».
    fn app(r: &Recorder) -> (super::App, Arc<Mutex<Vec<Cmd>>>) {
        let ctx = egui::Context::default();
        let images = crate::images::Images::disabled(ctx.clone());
        let mut store = Store::new();
        store.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: Vec::new(), dms: vec![Dm::new(MP, "Alice Fictive".into(), 5)] });
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut app = super::super::App::with_context(ctx, super::super::tests::offline_boot(Box::new(Log(log.clone())), store, images));
        app.attach_desktop(Box::new(r.clone()));
        super::super::tests::frame(&mut app, Vec::new());
        (app, log)
    }

    fn last_tray(r: &Recorder) -> TrayState {
        r.calls().into_iter().rev().find_map(|c| if let Call::Tray(s) = c { Some(s) } else { None }).expect("état de l'icône posé")
    }

    fn frame(app: &mut super::super::App) {
        super::super::tests::frame(app, Vec::new());
    }

    fn call(app: &mut super::super::App) {
        app.store.voice.me = Some(MyVoice { guild_id: None, channel_id: MP });
    }

    fn state_of(app: &mut super::super::App, f: impl FnOnce(&mut VoiceState)) {
        let mut s = VoiceState { user_id: ME, guild_id: None, channel_id: MP, ..Default::default() };
        f(&mut s);
        app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: Some(s), session_id: None }));
    }

    /// L'état de l'icône suit l'appel : hors appel, rien ; en appel, le salon ; muet par le
    /// serveur, auditeur de conférence, sourdine : le bon repère, par priorité.
    #[test]
    fn the_tray_state_follows_the_call() {
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        let out = last_tray(&r);
        assert_eq!((out.voice.clone(), out.look()), (None, Look::Idle), "hors appel : l'icône d'avant");
        call(&mut app);
        frame(&mut app);
        let s = last_tray(&r);
        assert_eq!(s.look(), Look::InCall);
        assert_eq!(s.voice.as_ref().map(|v| &*v.channel), Some("Alice Fictive"));
        // Le serveur me rend muet.
        state_of(&mut app, |s| s.mute = true);
        frame(&mut app);
        assert_eq!(last_tray(&r).look(), Look::Muted);
        // Auditeur de conférence : compté muet.
        state_of(&mut app, |s| s.suppress = true);
        frame(&mut app);
        assert_eq!(last_tray(&r).look(), Look::Muted);
        // Rien de tout cela : en appel.
        state_of(&mut app, |_| {});
        frame(&mut app);
        assert_eq!(last_tray(&r).look(), Look::InCall);
        // Sourdine et muet : sourdine l'emporte.
        app.store.voice_set_mute(true);
        app.store.voice_set_deaf(true);
        frame(&mut app);
        let s = last_tray(&r);
        assert_eq!(s.look(), Look::Deafened);
        assert!(s.self_mute && s.self_deaf, "cases du menu");
        // Sourdine du serveur.
        app.store.voice_set_deaf(false);
        app.store.voice_set_mute(false);
        state_of(&mut app, |s| s.deaf = true);
        frame(&mut app);
        assert_eq!(last_tray(&r).look(), Look::Deafened);
        // Appel fini : l'icône d'avant.
        app.store.voice.me = None;
        frame(&mut app);
        assert_eq!(last_tray(&r).voice, None);
    }

    /// « Je parle » : tout de suite, puis l'anneau reste 300 ms après la dernière parole.
    #[test]
    fn speech_is_smoothed_for_the_icon() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut h = SpeakHold::default();
        assert!(!h.step(false, at(0)));
        assert!(h.step(true, at(0)), "tout de suite");
        assert!(h.step(false, at(100)), "100 ms de silence : encore « parle »");
        assert!(h.step(true, at(150)));
        assert!(h.step(false, at(400)), "250 ms après la dernière parole");
        assert!(!h.step(false, at(450)), "300 ms de silence : retour à « en appel »");
        // Le réveil est demandé à l'échéance, pas avant ni après.
        assert!(h.step(true, at(500)));
        assert_eq!(h.pending(at(500)), Some(SPEAK_HOLD));
        assert_eq!(h.pending(at(700)), Some(Duration::from_millis(100)));
        assert!(!h.step(false, at(800)));
        assert_eq!(h.pending(at(900)), None);
    }

    /// Au plus une mise à jour de l'icône toutes les 150 ms pour la seule parole ; tout autre
    /// changement passe tout de suite.
    #[test]
    fn speech_only_updates_are_spaced() {
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        call(&mut app);
        frame(&mut app);
        let quiet = last_tray(&r);
        let talking = TrayState { voice: quiet.voice.clone().map(|v| TrayVoice { speaking: true, ..v }), ..quiet.clone() };
        let now = Instant::now();
        app.desk.tray_pushed = Some(now);
        let wait = app.speech_only_wait(&quiet, &talking, now + Duration::from_millis(50));
        assert_eq!(wait, Some(Duration::from_millis(100)));
        assert_eq!(app.speech_only_wait(&quiet, &talking, now + Duration::from_millis(150)), None, "150 ms écoulées");
        // Un autre changement en même temps (micro coupé) : aucun délai.
        let muted = TrayState { voice: talking.voice.clone().map(|v| TrayVoice { muted: true, ..v }), ..quiet.clone() };
        assert_eq!(app.speech_only_wait(&quiet, &muted, now + Duration::from_millis(50)), None);
        let mentions = TrayState { mentions: 2, ..talking };
        assert_eq!(app.speech_only_wait(&quiet, &mentions, now + Duration::from_millis(50)), None);
    }

    /// Les commandes du menu : micro et sourdine s'inversent, quitter l'appel part comme le bouton du
    /// panneau, et aucune ne montre la fenêtre.
    #[test]
    fn the_icon_menu_commands_never_show_the_window() {
        let r = Recorder::default();
        let (mut app, log) = app(&r);
        app.desk.hidden = true;
        assert!(!app.store.voice.self_mute);
        r.push(DeskEvent::TrayMute);
        frame(&mut app);
        assert!(app.store.voice.self_mute, "micro coupé");
        assert!(app.desk.hidden, "la fenêtre reste masquée");
        r.push(DeskEvent::TrayMute);
        frame(&mut app);
        assert!(!app.store.voice.self_mute, "micro rétabli");
        r.push(DeskEvent::TrayDeafen);
        frame(&mut app);
        assert!(app.store.voice.self_deaf && app.store.voice.self_mute, "la sourdine rend muet");
        assert!(app.desk.hidden);
        // Hors appel, « Se déconnecter » ne fait rien.
        log.lock().unwrap().clear();
        r.push(DeskEvent::TrayLeave);
        frame(&mut app);
        assert!(!log.lock().unwrap().iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::Leave))));
        // En appel : la commande de départ part.
        call(&mut app);
        r.push(DeskEvent::TrayLeave);
        frame(&mut app);
        assert!(log.lock().unwrap().iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::Leave))), "commande de départ");
        assert!(app.store.voice.me.is_none());
        assert!(app.desk.hidden, "la fenêtre est restée masquée");
    }

    /// Fenêtre masquée : ni relevé de recouvrement, ni réveil d'une seconde, même si l'état
    /// d'avant disait « recouverte ».
    #[test]
    fn a_hidden_window_never_asks_for_the_cover_recheck() {
        use crate::rendu::cadence::Presence;
        let r = Recorder::default();
        let (mut app, _log) = app(&r);
        // Sans la garde, covered() resterait vrai et le relevé d'une seconde serait demandé à chaque passe.
        crate::platform::couverture::force_covered(true);
        for (main, tray) in [(true, false), (false, true)] {
            app.main_hidden = main;
            app.desk.hidden = tray;
            app.desk.covered = true;
            let ctx = app.ctx.clone();
            let mut seen = None;
            let mut delay = Duration::ZERO;
            for i in 0..4 {
                let input = egui::RawInput { time: Some(f64::from(i)), ..Default::default() };
                let out = ctx.run_ui(input, |_ui| {
                    seen = Some(app.presence());
                });
                delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).expect("fenêtre principale");
            }
            assert_eq!(seen, Some(Presence::Inactive));
            assert!(!app.desk.covered, "recouvrement remis à faux");
            assert!(delay > Duration::from_secs(1), "aucune image demandée dans la seconde : {delay:?}");
        }
        crate::platform::couverture::force_covered(false);
    }

    fn badges(r: &Recorder) -> Vec<u32> {
        r.calls().into_iter().filter_map(|c| if let Call::Badge(n) = c { Some(n) } else { None }).collect()
    }

    /// 60 images au même compte : un seul appel à la pastille ; un compte qui change : un appel ;
    /// compte nul : l'icône est retirée une fois, pas à chaque image.
    /// Mesure du lot (sans fenêtre, temps simulé) : 60 s d'appel, parole par rafales
    /// (0,2 s à 1,2 s, silences de 0,1 s à 1 s), une image toutes les 16 ms. Les appels à
    /// `tray` ne passent jamais 7 par seconde. À la main : `cargo test --lib
    /// ui::desk::tests::measure_tray_updates -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_tray_updates() {
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        call(&mut app);
        let t0 = Instant::now();
        let before = r.calls().iter().filter(|c| matches!(c, Call::Tray(_))).count();
        // Congruentiel linéaire : mêmes rafales à chaque lancement.
        let mut seed = 12345u64;
        let mut rnd = |lo: u64, hi: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (seed >> 33) % (hi - lo + 1)
        };
        let (mut speaking, mut flip_at) = (false, 0u64);
        let mut per_second = [0usize; 60];
        let mut frames = 0;
        let mut ms = 0u64;
        while ms < 60_000 {
            if ms >= flip_at {
                speaking = !speaking;
                flip_at = ms + if speaking { rnd(200, 1200) } else { rnd(100, 1000) };
                if speaking {
                    app.store.voice.speaking.insert(ME);
                } else {
                    app.store.voice.speaking.remove(&ME);
                }
            }
            let n = r.calls().iter().filter(|c| matches!(c, Call::Tray(_))).count();
            app.desk_tick_at(t0 + Duration::from_millis(ms));
            per_second[(ms / 1000) as usize] += r.calls().iter().filter(|c| matches!(c, Call::Tray(_))).count() - n;
            frames += 1;
            ms += 16;
        }
        let total = r.calls().iter().filter(|c| matches!(c, Call::Tray(_))).count() - before;
        let worst = per_second.iter().max().copied().unwrap_or(0);
        println!("{frames} images, {total} appels à tray en 60 s, au plus {worst} par seconde");
        assert!(worst <= 7, "{worst} appels dans une seconde");
    }

    #[test]
    fn the_taskbar_badge_is_posed_only_when_the_count_changes() {
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        for _ in 0..60 {
            app.desk_badge(0);
        }
        assert!(badges(&r).is_empty(), "rien à retirer au départ");
        for _ in 0..60 {
            app.desk_badge(3);
        }
        assert_eq!(badges(&r), [3], "un seul appel pour soixante images");
        app.desk_badge(4);
        assert_eq!(badges(&r), [3, 4]);
        // Réglage « Pastille » coupé : le compte affiché est 0, posé une fois.
        for _ in 0..60 {
            app.desk_badge(0);
        }
        assert_eq!(badges(&r), [3, 4, 0]);
    }

    /// Titre, icône de la zone de notification et pastille lisent le magasin : juste après un
    /// redémarrage (comptes du READY, aucun message reçu ici), le compte est déjà le bon ; le point
    /// de la zone de notification est au rouge des aplats.
    #[test]
    fn the_count_comes_from_the_store_after_a_restart() {
        use crate::state::relations::{ReadState, RelationsEvent};
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        let reads = vec![ReadState { channel_id: MP, last_acked: 1, mentions: 4 }];
        app.store.apply(Event::Relations(RelationsEvent::Ready { relations: vec![], people: vec![], dms: vec![], reads: Some(reads), heads: vec![(MP, 50)] }));
        frame(&mut app);
        assert_eq!(app.desk.title.as_deref(), Some("(4) Ferrocord"));
        let tray = last_tray(&r);
        assert_eq!(tray.mentions, 4);
        assert_eq!(tray.badge, rgb(app.theme.danger_fill()), "point de la zone de notification : le rouge des aplats");
        assert_eq!(badges(&r).last(), Some(&4));
    }

    fn attention_requests(app: &mut super::super::App) -> usize {
        let out = app.ctx.clone().run_ui(egui::RawInput::default(), |_ui| {});
        out.viewport_output.get(&egui::ViewportId::ROOT).map_or(0, |v| v.commands.iter().filter(|c| matches!(c, ViewportCommand::RequestUserAttention(_))).count())
    }

    /// « Clignotement » est un réglage à part de « Pastille » : coupé, la fenêtre ne clignote pas
    /// mais le titre garde son compte ; la pastille coupée laisse le clignotement.
    #[test]
    fn flashing_is_separate_from_the_badge() {
        use crate::state::notify::Alert;
        let alert = || Alert { guild: None, channel: MP, kind: Kind::Message, title: "Alice".into(), place: None, body: "salut".into(), avatar: None, header: None };
        let r = Recorder::default();
        let (mut app, _) = app(&r);
        app.desk.hidden = true;
        let _ = attention_requests(&mut app);
        app.desk.prefs = DeskPrefs { flash: false, ..DeskPrefs::default() };
        app.desk_alert(alert());
        assert_eq!(attention_requests(&mut app), 0, "clignotement coupé");
        app.desk.throttle = Throttle::default();
        app.desk.prefs = DeskPrefs { badge: false, flash: true, ..DeskPrefs::default() };
        app.desk_alert(alert());
        assert_eq!(attention_requests(&mut app), 1, "pastille coupée : la fenêtre clignote");
        // Pastille coupée : titre sans compte ; pastille posée : le titre le dit.
        app.store.apply(Event::Relations(crate::state::relations::RelationsEvent::Ready { relations: vec![], people: vec![], dms: vec![], reads: Some(vec![crate::state::relations::ReadState { channel_id: MP, last_acked: 1, mentions: 2 }]), heads: vec![(MP, 50)] }));
        app.desk.hidden = false;
        frame(&mut app);
        assert_eq!(app.desk.title.as_deref(), Some("Ferrocord"));
        app.desk.prefs = DeskPrefs { flash: false, ..DeskPrefs::default() };
        frame(&mut app);
        assert_eq!(app.desk.title.as_deref(), Some("(2) Ferrocord"), "clignotement coupé : le titre compte quand même");
    }
}
