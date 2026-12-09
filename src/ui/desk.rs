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
use crate::desk::{DeskEvent, Desktop, TrayState};
use crate::i18n::table::notify::{f as nf, t as nt};
use crate::state::model::Message;
use crate::state::notify::{self, DeskPrefs, Kind, Mentions, Throttle};
use crate::state::usersettings::schema::{Key, SValue};
use crate::theme::Tokens;
use eframe::egui::{self, ViewportCommand};
use std::time::Instant;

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
    mentions: Mentions,
    title: Option<String>,
    tray: Option<TrayState>,
    /// « Quitter » demandé : la fermeture n'est plus interceptée.
    quitting: bool,
    /// Fenêtre masquée dans la zone de notification.
    pub(super) hidden: bool,
    /// Depuis quand la fenêtre principale est masquée ou réduite, et si ses textures ont été rendues (lot L92).
    pub(super) away_since: Option<Instant>,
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

impl Default for DeskUi {
    fn default() -> Self {
        DeskUi {
            prefs: DeskPrefs::default(),
            touched: false,
            backend: Box::new(Quiet),
            throttle: Throttle::default(),
            mentions: Mentions::default(),
            title: None,
            tray: None,
            quitting: false,
            hidden: false,
            away_since: None,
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
    ping: bool,
    alert: Option<notify::Alert>,
    /// Son d'un message du salon ouvert, sans notification (lot L115).
    cue: Option<Kind>,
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

    /// Avant que le magasin range `m` : faut-il notifier, et me mentionne-t-il ?
    pub(super) fn desk_before(&self, m: &Message) -> Pending {
        let facts = notify::facts(&self.store, m, self.window_focused());
        let ping = facts.author != facts.me && (m.guild_id.is_none() || notify::pings(&self.store.account.notifs, &facts));
        let alert = notify::alert(&self.store, m, self.window_focused(), self.lang, self.h24());
        // Salon ouvert, fenêtre au premier plan, bas du salon à l'écran : pas de
        // notification, mais le son discret du client officiel.
        let latest = self.store.chans.get(&m.channel_id).is_some_and(|cs| cs.at_latest());
        let cue = notify::open_channel_cue(&self.store.account.notifs, &facts, latest);
        Pending { channel: m.channel_id, message: m.id, ping, alert, cue }
    }

    /// Après : mention comptée (si le magasin a marqué le salon), notification, son, clignotement.
    pub(super) fn desk_after(&mut self, p: Pending) {
        if p.ping && self.store.mentioned().contains(&p.channel) {
            self.desk.mentions.add(p.channel);
        }
        if let Some(kind) = p.cue
            && self.desk.throttle.allow(p.channel, Instant::now())
        {
            self.voice_sound(kind);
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
        if prefs.badge && (a.kind == Kind::Mention || a.guild.is_none()) && !self.window_focused() {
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
            if prefs.badge && !self.window_focused() {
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
        let count = if self.online() { self.desk.mentions.total(self.store.mentioned()) } else { 0 };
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
        let state = TrayState {
            visible: prefs.tray,
            mentions: count,
            window_shown: !self.desk.hidden,
            lang: self.lang,
            status,
            accent: rgb(self.theme.colors.accent),
            badge: rgb(self.theme.colors.danger),
        };
        if self.desk.tray.as_ref() != Some(&state) {
            self.desk.backend.tray(&state);
            self.desk.tray = Some(state);
        }
        // Demande d'ami, événement qui commence, appel sortant (lot FF).
        self.sounds_tick();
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
}
