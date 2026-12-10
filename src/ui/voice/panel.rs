//! Bas de la colonne des salons : panneau de connexion vocale (état, ping,
//! salon et serveur, suppression du bruit, « Se déconnecter », puis la rangée
//! caméra, partage, tableau de sons), et boutons muet et sourdine du panneau
//! utilisateur. Le panneau est le haut de la carte du panneau utilisateur :
//! comme elle, il passe sous le rail.

use super::icons::{self, VIcon};
use super::App;
use crate::i18n::table::lotv::t as lt;
use crate::i18n::table::video::t as xt;
use crate::i18n::table::voice::{f as vf, t as vt};
use crate::state::voice::VoiceConnState;
use crate::theme::{Tokens, VoiceStatus};
use crate::theme::icons::Icon;
use eframe::egui::{self, Align, Layout, Rect, RichText, Sense, Vec2};

/// Bouton-icône du jeu plein ; `ink` : couleur forcée (état actif).
fn tool(ui: &mut egui::Ui, t: &Tokens, icon: Icon, tip: &str, ink: Option<egui::Color32>) -> egui::Response {
    let pad = ui.spacing().button_padding.y;
    let side = t.voice_button_side(pad);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    // Fonction active (calqués) : fond vert translucide et icône verte, comme les boutons larges.
    let active = if t.calque() { ink.map(|_| t.voice_tool_active(hot)) } else { None };
    if let Some((fill, stroke, _)) = active {
        ui.painter().rect(rect, t.r_row(), fill, stroke, egui::StrokeKind::Inside);
    } else if hot {
        ui.painter().rect_filled(rect, t.r_row(), t.voice_button_hover());
    }
    let ink = active.map(|a| a.2).or(ink).unwrap_or(if hot { t.colors.text_strong } else { t.colors.muted });
    crate::theme::icons::paint(icon, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.voice_button_icon(pad))), ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    crate::ui::widgets::tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip)
}

/// Ligne « salon / serveur » du panneau : un lien, main au survol, soulignée au survol dans
/// les préréglages calqués. Rend sa réponse ; le clic ouvre l'appel (`voice_open_place`).
fn place_link(ui: &mut egui::Ui, t: &Tokens, place: &str) -> egui::Response {
    let r = ui.add(egui::Label::new(RichText::new(place).small().color(t.colors.muted)).truncate().sense(Sense::click()).selectable(false));
    if t.calque() && r.hovered() {
        let y = r.rect.bottom() - 1.0;
        ui.painter().hline(r.rect.x_range(), y, egui::Stroke::new(1.0, t.colors.muted));
    }
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, place));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Bouton d'enregistrement : un disque, rouge plein pendant l'enregistrement.
fn record_tool(ui: &mut egui::Ui, t: &Tokens, tip: &str, recording: bool) -> egui::Response {
    let pad = ui.spacing().button_padding.y;
    let side = t.voice_button_side(pad);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    if hot {
        ui.painter().rect_filled(rect, t.r_row(), t.voice_button_hover());
    }
    let r = (t.voice_button_icon(pad) / 2.0).max(2.0);
    if recording {
        ui.painter().circle_filled(rect.center(), r * 0.8, t.colors.danger);
    } else {
        let ink = if hot { t.colors.text_strong } else { t.colors.muted };
        ui.painter().circle_stroke(rect.center(), r * 0.8, egui::Stroke::new(1.5, ink));
        ui.painter().circle_filled(rect.center(), r * 0.4, t.colors.danger);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    crate::ui::widgets::tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip)
}

/// Bouton large de la rangée du bas ; `on` : fonction active, en vert translucide à
/// bord vert dans les préréglages calqués (aplat d'accent ailleurs).
fn wide(ui: &mut egui::Ui, t: &Tokens, width: f32, icon: Icon, tip: &str, on: bool) -> egui::Response {
    // Hauteur d'un bouton, pas celle des contrôles : à 24 de haut (Minuit), l'icône était minuscule.
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, crate::ui::widgets::button_height(t)), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    let (fill, stroke, ink) = match (on, hot) {
        (true, _) => t.voice_tool_active(hot),
        (false, true) => (t.colors.control_bg, egui::Stroke::NONE, t.colors.text_strong),
        (false, false) => (t.colors.button_bg, egui::Stroke::NONE, t.colors.button_text),
    };
    ui.painter().rect(rect, t.r_control(), fill, stroke, egui::StrokeKind::Inside);
    let side = t.voice_tool_icon(Tokens::icon_side(t.typography.icon)).min(rect.height() - 2.0 * t.spacing.item_y);
    crate::theme::icons::paint(icon, ui.painter(), egui::Rect::from_center_size(rect.center(), Vec2::splat(side)), ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, tip));
    crate::ui::widgets::tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip)
}

/// Ce que la rangée du bas propose, selon le système et le salon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Tools {
    pub camera: bool,
    pub share: bool,
    pub sounds: bool,
}

impl Tools {
    pub(in crate::ui) fn count(self) -> usize {
        usize::from(self.camera) + usize::from(self.share) + usize::from(self.sounds)
    }
}

/// Largeur de chacun des `n` boutons d'une rangée large de `width`, séparés de `gap`.
pub(in crate::ui) fn tool_width(width: f32, n: usize, gap: f32) -> f32 {
    if n == 0 {
        return 0.0;
    }
    ((width - gap * (n as f32 - 1.0)) / n as f32).floor().max(1.0)
}

/// Bouton-icône du vocal ; `on` : état actif (micro coupé, sourdine), en rouge.
fn button(ui: &mut egui::Ui, t: &Tokens, icon: VIcon, tip: &str, on: bool) -> egui::Response {
    let pad = ui.spacing().button_padding.y;
    let side = t.voice_button_side(pad);
    // Disposition mobile : la cible a la taille du doigt, l'icône garde la sienne.
    let hit = if crate::ui::mobile::is_active(ui.ctx()) { side.max(crate::ui::mobile::TOUCH) } else { side };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(hit), Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    if hot {
        ui.painter().rect_filled(rect, t.r_row(), t.voice_button_hover());
    }
    let color = if on { t.colors.danger } else if hot { t.colors.text_strong } else { t.colors.muted };
    icons::paint(icon, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.voice_button_icon(pad))), color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    if t.calque() { crate::ui::widgets::tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip) } else { resp.on_hover_text(tip) }
}

/// Texte et couleur de l'état du panneau (sans la latence), selon l'étape de
/// la connexion, la présence des autres et le chiffrement.
pub(in crate::ui) fn status_text(store: &crate::state::Store, lang: crate::i18n::Lang) -> (String, VoiceStatus) {
    use crate::state::voice::{ConnStep, E2ee};
    let v = &store.voice;
    let connecting = |s: &str| (s.to_string(), VoiceStatus::Connecting);
    match &v.conn {
        VoiceConnState::Failed(why) => (vf::failed(lang, why), VoiceStatus::Failed),
        // Coupure en cours de reprise : « Connexion au vocal… », sans la dernière latence.
        VoiceConnState::Connected { .. } if v.link_down => connecting(vt::JOINING.get(lang)),
        VoiceConnState::Connected { .. } => {
            if v.step == Some(ConnStep::Devices) {
                return connecting(vt::STEP_DEVICES.get(lang));
            }
            let me = store.me.as_ref().map(|m| m.id);
            let channel = v.me.map(|m| m.channel_id);
            let others = channel.is_some_and(|c| v.members(c).any(|s| Some(s.user_id) != me));
            if !others {
                // Seul dans l'appel : un appel privé qui sonne encore le dit autrement.
                let ringing = channel.and_then(|c| store.calls.call(c)).is_some_and(|c| c.ringing.iter().any(|u| Some(*u) != me));
                let text = if ringing { vt::RINGING_OTHERS } else { vt::ALONE };
                return (text.get(lang).to_string(), VoiceStatus::Connected);
            }
            if v.e2ee == E2ee::Pending {
                return connecting(vt::STEP_E2EE.get(lang));
            }
            (vt::CONNECTED.get(lang).to_string(), VoiceStatus::Connected)
        }
        VoiceConnState::Idle => connecting(vt::JOINING.get(lang)),
        VoiceConnState::Joining | VoiceConnState::Connecting { .. } => match v.conn_step() {
            Some(ConnStep::Gateway) => connecting(vt::STEP_DISCORD.get(lang)),
            Some(ConnStep::Server) => connecting(vt::STEP_ASSIGN.get(lang)),
            Some(ConnStep::Network(tries)) if tries > 2 => (vf::step_network(lang, tries), VoiceStatus::Connecting),
            Some(ConnStep::Network(_) | ConnStep::Media) => connecting(vt::STEP_NETWORK.get(lang)),
            Some(ConnStep::Devices) => connecting(vt::STEP_DEVICES.get(lang)),
            Some(ConnStep::Signaling) | None => connecting(vt::STEP_SERVER.get(lang)),
        },
    }
}

impl App {
    /// Muet et sourdine, dans le panneau utilisateur (de droite à gauche).
    pub(in crate::ui) fn voice_buttons(&mut self, ui: &mut egui::Ui) {
        let t = self.theme.clone();
        let lang = self.lang;
        let v = &self.store.voice;
        let (mute, deaf) = (v.self_mute, v.self_deaf);
        let deaf_tip = crate::ui::keys::with_chord(lang, &self.nav.bindings, crate::state::keys::Action::ToggleDeafen, if deaf { vt::UNDEAFEN.get(lang) } else { vt::DEAFEN.get(lang) });
        if button(ui, &t, if deaf { VIcon::HeadphonesOff } else { VIcon::Headphones }, &deaf_tip, deaf).clicked() {
            self.voice_toggle_deaf();
        }
        let mute_tip = crate::ui::keys::with_chord(lang, &self.nav.bindings, crate::state::keys::Action::ToggleMute, if mute { vt::UNMUTE.get(lang) } else { vt::MUTE.get(lang) });
        if button(ui, &t, if mute { VIcon::MicOff } else { VIcon::Mic }, &mute_tip, mute).clicked() {
            self.voice_toggle_mute();
        }
    }

    /// Clic sur la ligne « salon / serveur » : ouvre la vue de l'appel, le salon vocal dans
    /// son serveur ou la conversation privée de l'appel.
    pub(in crate::ui) fn voice_open_place(&mut self, my: crate::state::voice::MyVoice) {
        // Le serveur de l'appel (aucun pour un MP), puis son salon.
        self.store.guild = my.guild_id;
        self.store.select_channel(my.channel_id);
        // La vue d'appel, pas la discussion du salon vocal si elle était ouverte.
        self.video_ui.chat_open.remove(&my.channel_id);
        self.scroll_to_bottom = true;
    }

    /// Ce que la rangée du bas du panneau propose.
    pub(in crate::ui) fn voice_tools(&self) -> Tools {
        let sharing = self.store.video.share.is_some();
        Tools { camera: crate::video::capture::AVAILABLE, share: sharing || self.share_picker_ready(), sounds: true }
    }

    /// Panneau de connexion, au-dessus du panneau utilisateur, quand je suis
    /// dans un salon vocal ; confirmation d'une modération. Rend le rectangle
    /// de sa carte, qui passe sous le rail (`reach` : largeur à gagner à gauche).
    pub(in crate::ui) fn voice_panel(&mut self, ui: &mut egui::Ui, reach: f32) -> Option<egui::Rect> {
        self.voice_confirm_ui(ui);
        self.voice_codes_window(ui);
        let my = self.store.voice.me?;
        let t = self.theme.clone();
        let lang = self.lang;
        let v = &self.store.voice;
        let (status, kind) = status_text(&self.store, lang);
        let color = t.voice_status_ink(kind);
        let ping = match &v.conn {
            VoiceConnState::Connected { ping_ms } if !v.link_down => ping_ms.map(|p| vf::ping(lang, p)),
            _ => None,
        };
        let pings = v.pings;
        let details = super::ping::Details { host: v.host.clone(), loss: v.audio_loss, e2ee: v.e2ee };
        let mic_silent = v.mic_silent;
        let channel = v.channel(my.channel_id).map(|c| c.name.clone()).unwrap_or_default();
        let guild = my.guild_id.and_then(|g| self.store.guilds.iter().find(|x| x.id == g)).map(|g| crate::ui::words::guild_name(lang, &g.name).to_string()).unwrap_or_default();
        // Appel d'un MP : le nom de la conversation (ni salon ni serveur).
        let place = match my.guild_id {
            Some(_) => vf::place(lang, channel, guild),
            None => self.store.dms.iter().find(|d| d.id == my.channel_id).map(|d| crate::ui::words::dm_name(lang, &d.name).to_string()).unwrap_or_default(),
        };
        let mute_forced = !self.store.me.as_ref().is_some_and(|m| v.can_speak(m.id));
        // Salon sans détection de la voix : appui-pour-parler exigé (et lien vers les raccourcis si aucune touche).
        let need_ptt = !mute_forced && self.voice_force_ptt();
        let no_ptt_key = need_ptt && self.nav.bindings.get(crate::state::keys::Action::PushToTalk).is_none() && self.nav.bindings.get(crate::state::keys::Action::PushToTalk2).is_none();
        let audio_problem = v.audio_problem.clone();
        let noise = self.local.prefs.audio.noise_suppression;
        let (camera, sharing) = (self.store.video.camera, self.store.video.share.is_some());
        let tools = self.voice_tools();
        // Plugin « Enregistrement local d'un appel » (lot E4).
        let (rec_shown, recording) = (self.voice_rec_shown(), self.voice_recording());
        #[derive(Clone, Copy)]
        enum Act {
            Leave,
            Place,
            Noise,
            Record,
            Camera,
            Share,
            Sounds,
            React(usize),
            Keys,
            VoiceSettings,
        }
        let mut act = None;
        let gap = t.spacing.item_x;
        let frame = egui::Frame::new().fill(t.colors.bg1).inner_margin(egui::Margin { left: gap as i8, right: gap as i8, top: gap as i8, bottom: 0 });
        let panel = egui::Panel::bottom("vocal")
            .frame(frame)
            // Haut de la carte du panneau utilisateur : pas de filet d'egui,
            // le contour de la carte suffit.
            .show_separator_line(false)
            .show(ui, |ui| {
                crate::ui::look::backdrop(ui, crate::ui::look::Zone::Side);
                let pad = t.user_bar_margin();
                // Le panneau des salons découpe à son bord : élargi jusque sous le rail.
                let clip = ui.clip_rect();
                let clip = egui::Rect::from_min_max(egui::pos2(clip.left() - reach, clip.top()), clip.max);
                // Découpe élargie posée telle quelle (`with_clip_rect` la croiserait avec celle du panneau).
                let mut painter = ui.painter().clone();
                painter.set_clip_rect(clip);
                // Fond posé avant le contenu, dimensionné après lui.
                let bg = painter.add(egui::Shape::Noop);
                let avail = ui.available_rect_before_wrap();
                let outer = egui::Rect::from_min_max(egui::pos2(avail.left() - reach, avail.top()), egui::pos2(avail.right(), avail.top()));
                let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(outer.min + pad.left_top(), egui::pos2(outer.right() - f32::from(pad.right), avail.bottom()))).layout(Layout::top_down(Align::Min)));
                inner.set_clip_rect(clip);
                {
                    let ui = &mut inner;
                    // Enregistrement en cours : bandeau rouge, toujours visible.
                    self.voice_rec_banner(ui);
                    // DeepFilterNet a cédé la place à RNNoise : processeur trop occupé.
                    if crate::audio::dsp::dfn::stage::fell_back() && crate::plugins::on(crate::plugins::Id::NoiseDfn) {
                        crate::ui::settings::note(ui, &t, crate::i18n::table::e4::t::DFN_FELL_BACK.get(lang));
                        ui.add_space(t.spacing.item_y);
                    }
                    ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = t.voice_button_gap();
                        if button(ui, &t, VIcon::Hangup, vt::LEAVE.get(lang), false).clicked() {
                            act = Some(Act::Leave);
                        }
                        // Suppression de bruit : WebRTC agit toujours ; en repli, seulement avec un plugin RNNoise ou DeepFilterNet (0.1.13).
                        let tip = if noise { lt::NOISE_ON } else { lt::NOISE_OFF }.get(lang);
                        if crate::audio::dsp::noise_suppression_works() && tool(ui, &t, Icon::Signal, tip, noise.then_some(t.colors.online)).clicked() {
                            act = Some(Act::Noise);
                        }
                        // Réagir : une réaction émoji que tout le salon voit 3 s.
                        let react_tip = crate::i18n::table::calls::t::REACT.get(lang);
                        let react = tool(ui, &t, Icon::Smile, react_tip, None);
                        egui::Popup::menu(&react).id(react.id.with("reactions")).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                            if let Some(i) = super::reactions::picker(ui, &t, lang, !self.store.calls.is_busy_any(crate::state::calls::CallAction::SendReaction)) {
                                act = Some(Act::React(i));
                                ui.close();
                            }
                        });
                        if rec_shown {
                            let tip = if recording { crate::i18n::table::e4::t::REC_STOP } else { crate::i18n::table::e4::t::REC_BUTTON }.get(lang);
                            if record_tool(ui, &t, tip, recording).clicked() {
                                act = Some(Act::Record);
                            }
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.x = t.spacing.item_x;
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(status).family(crate::ui::fonts::demi()).strong().color(color)).truncate().selectable(false));
                                if let Some(p) = ping {
                                    super::ping::label(ui, &t, lang, p, &pings, &details);
                                }
                            });
                            if place_link(ui, &t, &place).clicked() {
                                act = Some(Act::Place);
                            }
                            if mute_forced {
                                ui.add(egui::Label::new(RichText::new(vt::CANT_SPEAK.get(lang)).small().color(t.colors.danger)).truncate().selectable(false));
                            }
                            if need_ptt {
                                ui.add(egui::Label::new(RichText::new(vt::PTT_REQUIRED.get(lang)).small().color(t.colors.muted)).truncate().selectable(false));
                                if no_ptt_key && place_link(ui, &t, vt::PTT_SET_KEY.get(lang)).clicked() {
                                    act = Some(Act::Keys);
                                }
                            }
                            if let Some(p) = &audio_problem {
                                ui.add(egui::Label::new(RichText::new(p).small().color(t.colors.danger)).truncate().selectable(false));
                            }
                            // Micro ouvert qui n'envoie que du silence : bandeau et lien vers Voix et vidéo.
                            if mic_silent {
                                ui.add(egui::Label::new(RichText::new(vt::MIC_SILENT.get(lang)).small().color(t.colors.danger)).truncate().selectable(false));
                                if place_link(ui, &t, vt::MIC_SILENT_FIX.get(lang)).clicked() {
                                    act = Some(Act::VoiceSettings);
                                }
                            }
                            self.voice_codes_link(ui);
                            // Caméra ou partage actifs (phase 5).
                            self.video_indicator(ui);
                        });
                    });
                    });
                    // Rangée du bas : caméra, partage, tableau de sons, à largeurs égales.
                    let n = tools.count();
                    if n > 0 {
                        ui.add_space(t.voice_rows_space(ui.spacing().item_spacing.y));
                        let w = tool_width(ui.available_width(), n, gap);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            if tools.camera && wide(ui, &t, w, if camera { Icon::Camera } else { Icon::CameraOff }, if camera { xt::CAMERA_OFF } else { xt::CAMERA_ON }.get(lang), camera).clicked() {
                                act = Some(Act::Camera);
                            }
                            if tools.share && wide(ui, &t, w, if sharing { Icon::ScreenOff } else { Icon::Screen }, if sharing { xt::STOP_SHARE } else { xt::SHARE }.get(lang), sharing).clicked() {
                                act = Some(Act::Share);
                            }
                            if tools.sounds && wide(ui, &t, w, Icon::Audio, crate::i18n::table::calls::t::SOUNDBOARD.get(lang), false).clicked() {
                                act = Some(Act::Sounds);
                            }
                        });
                    }
                }
                let bottom = inner.min_rect().bottom() + f32::from(pad.bottom);
                let card = egui::Rect::from_min_max(outer.min, egui::pos2(outer.right(), bottom));
                ui.allocate_rect(egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), bottom)), Sense::hover());
                // Coins du haut seulement : la carte du panneau utilisateur la prolonge.
                let r = t.r_panel();
                let round = egui::CornerRadius { nw: r.nw, ne: r.ne, sw: 0, se: 0 };
                painter.set(bg, egui::epaint::RectShape::new(card, round, t.panel_bg(), t.panel_stroke(), egui::StrokeKind::Inside));
                card
            });
        match act {
            Some(Act::Leave) => self.store.voice_leave(),
            Some(Act::Place) => self.voice_open_place(my),
            Some(Act::Keys) => self.show_settings(crate::ui::settings::Page::Keybinds),
            Some(Act::VoiceSettings) => self.show_settings(crate::ui::settings::Page::Voice),
            Some(Act::Record) => self.voice_rec_request(),
            Some(Act::Noise) => {
                let mut p = self.local.prefs.clone();
                p.audio.noise_suppression = !noise;
                self.set_local_prefs(p);
            }
            Some(Act::Camera) => {
                self.toggle_camera();
            }
            Some(Act::Share) if sharing => self.store.video_stop_share(),
            Some(Act::Share) => self.request_share_picker(),
            Some(Act::React(i)) => self.voice_react(my.channel_id, i),
            Some(Act::Sounds) => {
                if self.calls_ui.soundboard == Some(my.channel_id) {
                    self.calls_ui.soundboard = None;
                } else {
                    self.open_soundboard(my.channel_id);
                }
            }
            None => {}
        }
        Some(panel.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_rangee_partage_la_largeur() {
        assert_eq!(tool_width(200.0, 3, 8.0), 61.0);
        assert_eq!(tool_width(200.0, 1, 8.0), 200.0);
        assert_eq!(tool_width(200.0, 0, 8.0), 0.0);
        assert_eq!(Tools { camera: true, share: false, sounds: true }.count(), 2);
    }

    /// Chaque étape de la connexion donne son libellé ; seul dans l'appel, ou
    /// pendant que ça sonne, le dit ; `link_down` garde son libellé.
    #[test]
    fn each_connection_step_has_its_text() {
        use crate::i18n::Lang;
        use crate::state::calls::{Call, CallEvent};
        use crate::state::model::{Avatar, User};
        use crate::state::voice::{ConnStep, E2ee, MyVoice, Secret, VoiceState};
        use crate::state::{Event, Store};
        const MP: u64 = 50;
        const ALICE: u64 = 7;
        let fr = Lang::Fr;
        let mut s = Store::new();
        let dm = crate::state::model::Dm { id: MP, name: "Alice".into(), last_message: 0, avatar: Avatar::default_for(ALICE), recipients: vec![(ALICE, "Alice".into())] };
        s.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![], dms: vec![dm] });
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: MP });
        let text = |s: &Store| status_text(s, fr);
        let conn = || VoiceConnState::Connecting { endpoint: "v.example.invalid".into(), token: Secret::new("t".into()), session_id: "s".into() };
        let connecting = |t: &str| (t.to_string(), VoiceStatus::Connecting);

        s.voice.conn = VoiceConnState::Idle;
        assert_eq!(text(&s), connecting(vt::JOINING.get(fr)));
        s.voice.conn = VoiceConnState::Joining;
        assert_eq!(text(&s), connecting(vt::STEP_DISCORD.get(fr)));
        s.voice.awaiting_server = true;
        assert_eq!(text(&s), connecting(vt::STEP_ASSIGN.get(fr)));
        s.voice.awaiting_server = false;
        s.voice.conn = conn();
        assert_eq!(text(&s), connecting(vt::STEP_SERVER.get(fr)), "avant toute étape reçue");
        s.voice.step = Some(ConnStep::Signaling);
        assert_eq!(text(&s), connecting(vt::STEP_SERVER.get(fr)));
        s.voice.step = Some(ConnStep::Media);
        assert_eq!(text(&s), connecting(vt::STEP_NETWORK.get(fr)), "pas de retour en arrière");
        s.voice.step = Some(ConnStep::Network(1));
        assert_eq!(text(&s), connecting(vt::STEP_NETWORK.get(fr)));
        s.voice.step = Some(ConnStep::Network(2));
        assert_eq!(text(&s), connecting(vt::STEP_NETWORK.get(fr)), "pas de compte avant le troisième essai");
        s.voice.step = Some(ConnStep::Network(3));
        let (t3, kind) = text(&s);
        assert!(t3.contains(vt::STEP_NETWORK.get(fr)) && t3.contains('3') && kind == VoiceStatus::Connecting, "{t3}");

        // Connecté : seul, puis avec Alice.
        s.voice.step = None;
        s.voice.conn = VoiceConnState::Connected { ping_ms: None };
        assert_eq!(text(&s), (vt::ALONE.get(fr).to_string(), VoiceStatus::Connected));
        s.voice.e2ee = E2ee::Pending;
        assert_eq!(text(&s).0, vt::ALONE.get(fr), "seul, le chiffrement en attente ne change rien");
        s.apply(Event::Calls(CallEvent::Upsert { call: Call { channel_id: MP, message_id: Some(1 << 30), ringing: vec![ALICE], ..Default::default() }, voice_states: Some(vec![VoiceState { user_id: 1, channel_id: MP, ..Default::default() }]) }));
        assert_eq!(text(&s), (vt::RINGING_OTHERS.get(fr).to_string(), VoiceStatus::Connected), "l'appel sonne encore chez Alice");
        s.apply(Event::Calls(CallEvent::Upsert { call: Call { channel_id: MP, message_id: Some(1 << 30), ringing: vec![], ..Default::default() }, voice_states: Some(vec![VoiceState { user_id: 1, channel_id: MP, ..Default::default() }, VoiceState { user_id: ALICE, channel_id: MP, ..Default::default() }]) }));
        assert_eq!(text(&s), connecting(vt::STEP_E2EE.get(fr)), "Alice est là, le chiffrement se met en place");
        s.voice.e2ee = E2ee::On;
        assert_eq!(text(&s), (vt::CONNECTED.get(fr).to_string(), VoiceStatus::Connected));
        s.voice.step = Some(ConnStep::Devices);
        assert_eq!(text(&s), connecting(vt::STEP_DEVICES.get(fr)));
        s.voice.step = None;
        s.voice.link_down = true;
        assert_eq!(text(&s), connecting(vt::JOINING.get(fr)), "coupure en reprise : libellé d'avant");
        s.voice.link_down = false;
        s.voice.conn = VoiceConnState::Failed("nope".into());
        assert_eq!(text(&s).1, VoiceStatus::Failed);
    }
}
