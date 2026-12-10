//! Vocal des serveurs côté interface (phase 4, lot V4) : salons vocaux et
//! personnes connectées dans la liste des salons, panneau de connexion,
//! boutons muet et sourdine, menu d'une personne (volume, muet pour moi,
//! modération), appui-pour-parler, sons d'arrivée, de départ et de muet.
//!
//! Tout est piloté par `state::voice` : aucun son de conversation ni
//! connexion vocale ici (lot V7). Les sons courts passent par `desk`.

pub(super) mod icons;
mod link;
mod list;
mod menu;
pub(in crate::ui) use menu::volume_block;
mod notes;
mod panel;
pub(in crate::ui) mod reactions;
mod ping;
mod overlay;
mod record;

use super::App;
use crate::i18n::table::voice::{f as vf, t as vt};
use crate::state::model::Avatar;
use crate::state::notify::Kind;
use crate::state::voice::{JoinBlock, ModOutcome, MyVoice, UserVoice, VoiceMod, VoiceState};
use eframe::egui;

/// Proportions de la bannière d'un serveur (16:9, celles de l'image envoyée).
pub(super) const GUILD_BANNER_ASPECT: f32 = 16.0 / 9.0;
/// Hauteur maximale de la bannière en tête de la colonne des salons (135 pour 240 de large).
const GUILD_BANNER_MAX: f32 = 135.0;

/// Bande de la bannière d'un serveur en tête de la colonne : toute la
/// largeur, en 16:9, jamais plus haute que dans le client.
pub(super) fn banner_band(top_left: egui::Pos2, width: f32) -> egui::Rect {
    egui::Rect::from_min_size(top_left, egui::vec2(width, (width / GUILD_BANNER_ASPECT).min(GUILD_BANNER_MAX)))
}

/// Ce que l'interface retient du vocal d'une image à l'autre.
pub(super) struct VoiceUi {
    /// Orchestrateur du vocal (lot V7) ; aucun hors de l'application.
    link: Box<dyn crate::state::voice_link::VoiceLink>,
    /// Fenêtre des codes de vérification ouverte.
    codes_open: bool,
    /// Codes demandés pour cette fenêtre, pas encore revenus.
    codes_asked: bool,
    /// Modération en attente de confirmation.
    confirm: Option<menu::Confirm>,
    /// Appui-pour-parler enfoncé à l'image précédente.
    ptt: bool,
    /// Sons de début et de fin d'appui (lot L115).
    ptt_cues: crate::state::notify::PttCues,
    /// Appui-pour-couper enfoncé à l'image précédente.
    ptm: bool,
    /// Boutons de souris tenus d'après les événements (milieu, latéral 1, latéral 2) : jamais lus
    /// dans l'état du pointeur d'egui, que la perte du focus ne vide pas.
    mouse_held: [bool; 3],
    /// Ce qui a été vu à l'image précédente (sons d'arrivée, de départ, de muet).
    heard: Option<Heard>,
    /// Muet ou sourdine changés à la main : `local.toml` ne les remplace plus.
    touched: bool,
    /// Volume en cours de réglage (curseur tenu) : enregistré au relâché.
    volume_edit: Option<(u64, UserVoice)>,
    /// Sons courts et messages vocaux (phase 6).
    notes: notes::Notes,
    /// Enregistrement local d'un appel (plugin, lot E4).
    rec: record::RecUi,
    /// Incrustation « qui parle » (plugin, lot E4).
    overlay: overlay::OverlayUi,
}

/// Couleur d'effacement voulue par l'incrustation « qui parle » quand sa
/// fenêtre existe (transparente), sinon `None`.
pub(in crate::ui) fn overlay_clear_color() -> Option<[f32; 4]> {
    overlay::clear_color()
}

impl Default for VoiceUi {
    fn default() -> Self {
        VoiceUi {
            link: Box::new(crate::state::voice_link::NoVoice),
            codes_open: false,
            codes_asked: false,
            confirm: None,
            ptt: false,
            ptt_cues: Default::default(),
            ptm: false,
            mouse_held: [false; 3],
            heard: None,
            touched: false,
            volume_edit: None,
            notes: notes::Notes::default(),
            rec: record::RecUi::default(),
            overlay: overlay::OverlayUi::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Heard {
    me: Option<MyVoice>,
    /// Personnes de mon salon, moi exclu.
    people: Vec<u64>,
    mute: bool,
    deaf: bool,
    /// Personnes de mon salon qui diffusent un direct (moi compris).
    streams: Vec<u64>,
    /// Ma caméra est allumée.
    camera: bool,
    /// Mon propre direct (sa clé) et ses spectateurs, s'il y en a un.
    viewers: Option<(String, Vec<u64>)>,
    /// Auditeur d'une conférence (la parole m'est refusée par le salon) : l'invitation à parler le fait cesser.
    listener: bool,
}

/// Geste fait dans la liste ou un menu, appliqué après le dessin.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum VoiceAct {
    Join(u64),
    /// Volume (pour cent) ; `done` : curseur relâché, à enregistrer.
    Volume { user: u64, volume: u16, done: bool },
    LocalMute(u64, bool),
    /// Couper (vrai) ou rendre les sons du tableau d'une personne.
    SoundsMute(u64, bool),
    /// Ouvre la confirmation d'une modération.
    Moderate { user: u64, action: VoiceMod },
    /// « Regarder le stream » : rejoint le salon de `user` et regarde son direct.
    Watch { channel: u64, user: u64 },
    /// Carte d'un direct ouverte : demande son image d'aperçu (clé du direct).
    Preview(String),
}

impl App {
    /// Une fois par image, quel que soit l'écran : plugins vocaux qui vivent
    /// hors de la liste des salons (enregistrement, lot E4).
    pub(in crate::ui) fn voice_plugins_tick(&mut self, ctx: &egui::Context) {
        self.voice_rec_tick(ctx);
        self.voice_overlay_tick(ctx);
    }

    /// Aperçu hors ligne des plugins vocaux (lot E4) : 0 enregistrement en
    /// cours, 1 fenêtre de démarrage d'un enregistrement, 2 incrustation
    /// « qui parle », 3 ligne RNNoise de la page Voix et vidéo, 4 ligne DeepFilterNet, 5 mention
    /// du repli sur RNNoise dans le panneau vocal, 6 page des plugins.
    #[doc(hidden)]
    pub fn voice_e4_preview(&mut self, scene: u8) {
        use crate::plugins::{Id, Value, REC_FOLDER};
        match scene {
            0 | 1 => {
                let mut p = self.local.prefs.clone();
                p.plugins.set(Id::CallRecorder, true);
                p.plugins.put(Id::CallRecorder, REC_FOLDER, Value::Str("C:\\Users\\moi\\Music\\Appels".into()));
                self.set_local_prefs(p);
                if scene == 0 { self.voice_rec_preview_active(83) } else { self.voice_rec_preview_ask() }
            }
            2 => {
                // Dans la fenêtre principale, pour la capture : l'incrustation
                // réelle est une fenêtre à part, que la capture ne voit pas.
                self.ctx.set_embed_viewports(true);
                let mut p = self.local.prefs.clone();
                p.plugins.set(Id::SpeakerOverlay, true);
                p.plugins.put(Id::SpeakerOverlay, crate::plugins::OVERLAY_X, Value::Int(620));
                p.plugins.put(Id::SpeakerOverlay, crate::plugins::OVERLAY_Y, Value::Int(240));
                self.set_local_prefs(p);
                let other = self.store.voice.me.and_then(|my| self.store.voice.members(my.channel_id).map(|s| s.user_id).find(|u| Some(*u) != self.store.me.as_ref().map(|m| m.id)));
                if let Some(user_id) = other {
                    self.store.apply(crate::state::Event::Voice(crate::state::voice::VoiceEvent::Speaking { user_id, speaking: true }));
                }
            }
            3 => {
                self.set_plugin(Id::NoiseRnn, true);
                self.show_settings(crate::ui::settings::Page::Voice);
            }
            // DeepFilterNet (lot L113) : sa ligne de la page Voix et vidéo, RNNoise activé aussi.
            4 => {
                self.set_plugin(Id::NoiseRnn, true);
                self.set_plugin(Id::NoiseDfn, true);
                self.show_settings(crate::ui::settings::Page::Voice);
            }
            // Repli de DeepFilterNet sur RNNoise : la mention du panneau vocal.
            5 => {
                self.set_plugin(Id::NoiseDfn, true);
                crate::audio::dsp::dfn::stage::set_fell_back(true);
            }
            // Page des plugins, filtrée sur la voix : les deux suppressions de bruit.
            6 => {
                self.set_plugin(Id::NoiseDfn, true);
                self.show_settings(crate::ui::settings::Page::Plugins);
            }
            _ => {}
        }
    }

    /// Nom et avatar d'une personne connectée : ceux du paquet, sinon ceux connus.
    pub(super) fn voice_who(&self, s: &VoiceState) -> (String, Avatar) {
        let people = self.store.people.lock();
        let user = people.user(s.user_id);
        let nick = s.guild_id.and_then(|g| people.member(g, s.user_id)).and_then(|m| m.nick.clone()).filter(|n| !n.is_empty());
        let me = self.store.me.as_ref().filter(|m| m.id == s.user_id);
        let name = s
            .name
            .clone()
            .or(nick)
            .or_else(|| user.map(|u| u.display_name().to_string()))
            .or_else(|| me.map(|m| m.name.clone()))
            .unwrap_or_else(|| vt::UNKNOWN_USER.get(self.lang).to_string());
        let avatar = s.avatar.or_else(|| user.map(|u| u.avatar)).or_else(|| me.map(|m| m.avatar)).unwrap_or_else(|| Avatar::default_for(s.user_id));
        (name, avatar)
    }

    /// Réglages de cette personne (le curseur tenu l'emporte).
    pub(super) fn voice_user_prefs(&self, user: u64) -> UserVoice {
        match self.voice.volume_edit {
            Some((u, v)) if u == user => v,
            _ => self.local.prefs.voice.user(user),
        }
    }

    pub(super) fn voice_toggle_mute(&mut self) {
        let on = !self.store.voice.self_mute;
        self.store.voice_set_mute(on);
        self.voice_keep_self();
    }

    pub(super) fn voice_toggle_deaf(&mut self) {
        let on = !self.store.voice.self_deaf;
        self.store.voice_set_deaf(on);
        self.voice_keep_self();
    }

    /// Muet et sourdine retenus dans `local.toml`.
    fn voice_keep_self(&mut self) {
        self.voice.touched = true;
        let mut p = self.local.prefs.clone();
        p.voice.mute = self.store.voice.mute_choice();
        p.voice.deaf = self.store.voice.self_deaf;
        self.set_local_prefs(p);
    }

    /// Rejoint un salon vocal ; un refus est expliqué.
    pub(super) fn voice_join(&mut self, channel: u64) {
        match self.store.voice_join(channel) {
            Ok(()) => {
                // Le moteur audio (lot V7) reçoit les réglages des personnes déjà là.
                let people: Vec<u64> = self.store.voice.members(channel).map(|s| s.user_id).collect();
                self.voice_send_prefs(&people);
            }
            Err(b) => {
                let text = match b {
                    JoinBlock::NoConnect => vt::NO_CONNECT,
                    JoinBlock::Full => vt::FULL,
                    JoinBlock::Unknown => vt::GONE,
                };
                self.notify(text);
            }
        }
    }

    /// Volumes et muets réglés de ces personnes (seulement ceux qui ne sont pas par défaut).
    fn voice_send_prefs(&mut self, people: &[u64]) {
        for u in people {
            if let Some(p) = self.local.prefs.voice.users.get(u).copied() {
                self.store.voice_user(*u, p);
            }
        }
    }

    /// Volumes et muets retenus pour le son des directs (clés au bit
    /// `STREAM_AUDIO`) : le moteur audio les garde pour l'appel en cours et
    /// les suivants.
    pub(super) fn voice_send_stream_prefs(&mut self) {
        let kept: Vec<(u64, UserVoice)> = self.local.prefs.voice.users.range(crate::voice::STREAM_AUDIO..).map(|(k, v)| (*k, *v)).collect();
        for (k, v) in kept {
            self.store.voice_user(k, v);
        }
    }

    pub(super) fn voice_acts(&mut self, acts: Vec<VoiceAct>) {
        for a in acts {
            match a {
                VoiceAct::Join(c) => self.voice_join(c),
                VoiceAct::Volume { user, volume, done } => {
                    let u = UserVoice { volume, ..self.voice_user_prefs(user) };
                    self.store.voice_user(user, u);
                    if done {
                        self.voice.volume_edit = None;
                        let mut p = self.local.prefs.clone();
                        p.voice.set_user(user, u);
                        self.set_local_prefs(p);
                    } else {
                        self.voice.volume_edit = Some((user, u));
                    }
                }
                VoiceAct::LocalMute(user, muted) => {
                    let u = UserVoice { muted, ..self.voice_user_prefs(user) };
                    self.store.voice_user(user, u);
                    let mut p = self.local.prefs.clone();
                    p.voice.set_user(user, u);
                    self.set_local_prefs(p);
                }
                VoiceAct::SoundsMute(user, on) => {
                    let mut p = self.local.prefs.clone();
                    p.voice.set_sounds_muted(user, on);
                    self.set_local_prefs(p);
                }
                VoiceAct::Moderate { user, action } => self.voice_ask(user, action),
                VoiceAct::Preview(key) => {
                    self.store.stream_preview_ask(&key);
                }
                VoiceAct::Watch { channel, user } => {
                    // Fonctions existantes : rejoindre le salon, regarder le direct, ouvrir la vue du salon.
                    self.voice_join(channel);
                    if self.store.voice.me.is_some_and(|m| m.channel_id == channel) {
                        let guild = self.store.voice.channel(channel).map(|c| c.guild_id);
                        self.store.video_watch(&crate::state::stream::stream_key(guild, channel, user));
                        self.open_channel(channel);
                    }
                }
            }
        }
    }

    /// Une fois par image (liste des salons) : `local.toml` relu, appui-pour-parler, sons, issue d'une modération.
    pub(super) fn voice_tick(&mut self, ui: &egui::Ui) {
        let p = &self.local.prefs.voice;
        if !self.voice.touched && (self.store.voice.mute_choice(), self.store.voice.self_deaf) != (p.mute, p.deaf) {
            let (mute, deaf) = (p.mute, p.deaf);
            self.store.voice_restore(mute, deaf);
        }
        self.voice_ptt(ui);
        self.voice_sounds();
        if let Some(o) = self.store.voice.take_outcome() {
            let text = match o {
                ModOutcome::Done(_) => vt::DONE.get(self.lang).to_string(),
                ModOutcome::Failed(_, why) => vf::mod_failed(self.lang, super::words::problem(self.lang, &why, self.h24())),
            };
            self.notify(text);
        }
        // Appel pris par un autre appareil : dit une fois, l'appel continue là-bas.
        if let Some(crate::state::voice::VoiceNotice::TakenOver) = self.store.voice.take_notice() {
            self.notify(vt::TAKEN_OVER.get(self.lang).to_string());
        }
    }

    /// Appui-pour-parler : touche ou bouton de souris tenu dans la fenêtre
    /// (l'un des deux raccourcis) ; seuls les modificateurs du raccourci sont
    /// exigés, et seulement à l'enfoncement. Hors de la fenêtre, le crochet
    /// global de l'orchestrateur prend le relais.
    fn voice_ptt(&mut self, ui: &egui::Ui) {
        use crate::state::keys::Action;
        self.voice_ptt_key();
        let held = self.voice.ptt;
        // Les touches lues par leur code (GetAsyncKeyState) ne le sont qu'en mode appui-pour-parler.
        // Un salon sans « détection de la voix » exige l'appui-pour-parler, quel que soit le réglage.
        let ptt_mode = self.local.prefs.audio.mode == crate::state::audio_prefs::InputMode::PushToTalk || self.voice_force_ptt();
        // Les boutons de souris se suivent par leurs événements : egui ne
        // vide pas l'état du pointeur quand la fenêtre perd le focus, et un
        // bouton relâché dans le jeu resterait « tenu ».
        let mut mouse = self.voice.mouse_held;
        ui.input(|i| track_mouse(&mut mouse, &i.events));
        self.voice.mouse_held = mouse;
        let down = [Action::PushToTalk, Action::PushToTalk2].into_iter().any(|a| {
            self.nav.bindings.get(a).is_some_and(|c| {
                ui.input(|i| {
                    let pressed = key_or_button_held(&c.key, mouse, i.focused && ptt_mode, crate::voice::key_down, |k| i.key_down(k));
                    chord_held(c, pressed, held, i.modifiers)
                })
            })
        });
        // Touche du Stream Deck tenue (plugin « Stream Deck ») : même effet.
        let down = down || self.deck.talk;
        if down != self.voice.ptt {
            self.voice.ptt = down;
            self.store.voice_set_ptt(down);
        }
        // Appui-pour-couper : lu dans tous les modes ; sans touche réglée, jamais tenu.
        let cut = self.nav.bindings.get(Action::PushToMute).is_some_and(|c| {
            ui.input(|i| {
                let pressed = key_or_button_held(&c.key, mouse, i.focused, crate::voice::key_down, |k| i.key_down(k));
                chord_held(c, pressed, self.voice.ptm, i.modifiers)
            })
        });
        if cut != self.voice.ptm {
            self.voice.ptm = cut;
            self.store.voice_set_ptm(cut);
        }
        self.ptt_cue(ptt_mode, crate::voice::ptt_pressed());
    }

    /// Son d'appui lu à chaque passe de logique, qui tourne aussi fenêtre
    /// réduite ou cachée dans la zone de notification (le dessin, lui, non).
    /// L'état est celui de [`PttCues`] : si le dessin passe aussi, le second
    /// appel ne voit aucun changement, donc pas de doublon.
    pub(super) fn ptt_cue_tick(&mut self) {
        let ptt_mode = self.local.prefs.audio.mode == crate::state::audio_prefs::InputMode::PushToTalk || self.voice_force_ptt();
        self.ptt_cue(ptt_mode, crate::voice::ptt_pressed());
    }

    /// Un son à l'appui, un au relâchement : rien quand l'appel finit ou que le
    /// mode change pendant l'appui. `hook` : le crochet clavier global (ou un
    /// bouton de souris sondé) dit que la touche est tenue ; il compte même
    /// fenêtre sans focus (en jeu), où `self.voice.ptt` reste faux.
    pub(super) fn ptt_cue(&mut self, ptt_mode: bool, hook: bool) {
        let in_call = self.store.voice.me.is_some();
        let held = self.voice.ptt || (ptt_mode && in_call && hook);
        if let Some(cue) = self.voice.ptt_cues.update(ptt_mode, in_call, held) {
            self.voice_sound(cue);
        }
    }

    /// Le salon de mon appel refuse la détection de la voix.
    pub(in crate::ui) fn voice_force_ptt(&self) -> bool {
        self.store.me.is_some() && self.store.voice.me.is_some() && !self.store.voice.vad_allowed()
    }

    /// Arrivée dans un salon ou déplacement : le moteur reçoit les réglages
    /// (volume, muet pour moi) des personnes déjà là, comme à `voice_join`.
    fn voice_sounds(&mut self) {
        let v = &self.store.voice;
        let my_id = self.store.me.as_ref().map(|m| m.id);
        let people: Vec<u64> = v.me.map(|m| v.members(m.channel_id).map(|s| s.user_id).filter(|u| Some(*u) != my_id).collect()).unwrap_or_default();
        let streams: Vec<u64> = v.me.map(|m| v.members(m.channel_id).filter(|s| s.self_stream).map(|s| s.user_id).collect()).unwrap_or_default();
        let camera = self.store.video.camera;
        let viewers = self.store.video.share.as_ref().map(|sh| (sh.key.clone(), self.store.stream.viewers(&sh.key).iter().copied().filter(|u| Some(*u) != my_id).collect::<Vec<u64>>()));
        let listener = my_id.is_some_and(|id| v.me.is_some() && v.state(id).is_some_and(|s| s.suppress));
        let now = Heard { me: v.me, people, mute: v.self_mute, deaf: v.self_deaf, streams, camera, viewers, listener };
        let Some(before) = self.voice.heard.replace(now.clone()) else { return };
        if before == now {
            return;
        }
        let mut sound = None;
        if before.me != now.me {
            // Appel privé accepté, salon où l'on me déplace : jamais passés par `voice_join`.
            if now.me.is_some() {
                self.voice_send_prefs(&now.people);
            }
            sound = Some(if now.me.is_some() { Kind::VoiceConnect } else { Kind::VoiceDisconnect });
        } else if now.me.is_some() {
            let came: Vec<u64> = now.people.iter().filter(|u| !before.people.contains(u)).copied().collect();
            if !came.is_empty() {
                self.voice_send_prefs(&came);
                sound = Some(Kind::VoiceJoin);
            } else if before.people.iter().any(|u| !now.people.contains(u)) {
                sound = Some(Kind::VoiceLeave);
            }
        }
        // Direct commencé ou arrêté dans mon salon (pas à mon arrivée ni à mon départ).
        if before.me == now.me && now.me.is_some() {
            if now.streams.iter().any(|u| !before.streams.contains(u)) {
                sound = Some(Kind::StreamStart);
            } else if before.streams.iter().any(|u| !now.streams.contains(u) && (now.people.contains(u) || Some(*u) == my_id)) {
                sound = Some(Kind::StreamStop);
            }
        }
        // Ma caméra s'allume ; quelqu'un se met à regarder mon direct (lot L115).
        if before.me == now.me && now.me.is_some() {
            if !before.camera && now.camera {
                sound = Some(Kind::CameraOn);
            }
            if let (Some((key_before, seen)), Some((key_now, watching))) = (&before.viewers, &now.viewers)
                && key_before == key_now
                && watching.iter().any(|u| !seen.contains(u))
            {
                sound = Some(Kind::ViewerJoin);
            }
        }
        // Invité à parler (ou main levée acceptée) : je n'étais qu'auditeur, je ne le suis plus, dans le même salon.
        if before.me == now.me && now.me.is_some() && before.listener && !now.listener {
            sound = Some(Kind::StageInvite);
        }
        if before.deaf != now.deaf {
            sound = Some(if now.deaf { Kind::VoiceDeafen } else { Kind::VoiceUndeafen });
        } else if before.mute != now.mute {
            sound = Some(if now.mute { Kind::VoiceMute } else { Kind::VoiceUnmute });
        }
        if let Some(k) = sound {
            self.voice_sound(k);
        }
    }
}

/// La touche ou le bouton d'un raccourci est tenu. Les boutons de souris
/// viennent de leur suivi ; une touche de ponctuation (« Oem222 ») ou du pavé
/// (« Numpad2 ») se lit par son code, fenêtre au premier plan : egui confond
/// le pavé avec la rangée du haut, et donne aussi « Num2 » pour « é » en AZERTY.
/// Les autres touches se lisent par l'état d'egui.
fn key_or_button_held(name: &str, mouse: [bool; 3], focused: bool, key_down: impl Fn(u32) -> bool, egui_down: impl Fn(egui::Key) -> bool) -> bool {
    match name {
        "Mouse3" => mouse[0],
        "Mouse4" => mouse[1],
        "Mouse5" => mouse[2],
        n if n.starts_with("Numpad") || crate::voice::ptt_keys::oem_code(n).is_some() => focused && crate::voice::ptt_keys::vk_of_ptt(n).is_some_and(key_down),
        n => egui::Key::from_name(n).is_some_and(egui_down),
    }
}

/// Met à jour les boutons de souris tenus (milieu, latéral 1, latéral 2) d'après
/// les événements d'une image : vrai à l'enfoncement, faux au relâchement et
/// quand la fenêtre perd le focus (le relâchement a lieu ailleurs).
fn track_mouse(held: &mut [bool; 3], events: &[egui::Event]) {
    for e in events {
        match e {
            egui::Event::PointerButton { button, pressed, .. } => {
                let slot = match button {
                    egui::PointerButton::Middle => 0,
                    egui::PointerButton::Extra1 => 1,
                    egui::PointerButton::Extra2 => 2,
                    _ => continue,
                };
                held[slot] = *pressed;
            }
            egui::Event::WindowFocused(false) => *held = [false; 3],
            _ => {}
        }
    }
}

/// Le raccourci est tenu : sa touche ou son bouton est enfoncé, avec les
/// modificateurs qu'il demande à l'enfoncement (ceux en plus, courir ou
/// s'accroupir, ne gênent pas) ; une fois l'appui commencé (`held`), seule la
/// touche compte. Une touche de modification choisie ne se compare pas à elle-même.
fn chord_held(c: &crate::state::keys::Chord, pressed: bool, held: bool, m: egui::Modifiers) -> bool {
    let (ctrl, alt, shift) = crate::voice::ptt_keys::strip_own(&c.key, c.ctrl, c.alt, c.shift);
    pressed && (held || ((!ctrl || m.ctrl || m.command) && (!alt || m.alt) && (!shift || m.shift)))
}

#[cfg(test)]
mod ptt_tests {
    use super::*;
    use crate::state::keys::Chord;

    fn chord(key: &str, shift: bool) -> Chord {
        Chord { ctrl: false, alt: false, shift, key: key.into() }
    }

    #[test]
    fn extra_modifiers_do_not_refuse_the_press_in_the_window() {
        let shift = egui::Modifiers { shift: true, ..Default::default() };
        assert!(chord_held(&chord("V", false), true, false, shift));
        assert!(!chord_held(&chord("V", false), false, false, shift));
        // Maj voulue et absente : refus à l'enfoncement, mais l'appui commencé tient.
        assert!(!chord_held(&chord("V", true), true, false, egui::Modifiers::NONE));
        assert!(chord_held(&chord("V", true), true, true, egui::Modifiers::NONE));
    }

    /// Le son d'un direct retenu à 50 % suit la même courbe que les voix.
    #[test]
    fn stream_audio_prefs_use_the_volume_curve() {
        use crate::state::voice::{volume_gain, VoiceCmd};
        use crate::state::Cmd;
        let key = 77 | crate::voice::STREAM_AUDIO;
        let mut app = crate::ui::keys::tests::app();
        app.local.prefs.voice.users.insert(key, UserVoice { volume: 50, muted: false });
        let _ = app.store.take_commands();
        app.voice_send_stream_prefs();
        let cmds = app.store.take_commands();
        assert!(cmds.contains(&Cmd::Voice(VoiceCmd::SetUserVolume(key, volume_gain(50)))), "{cmds:?}");
    }

    /// Préférence enregistrée pour X, X déjà dans l'appel d'un MP : après
    /// « Accepter » et une passe, le moteur reçoit son volume et son muet.
    #[test]
    fn saved_user_prefs_reach_the_engine_when_a_private_call_is_accepted() {
        use crate::state::voice::{VoiceCmd, VoiceEvent, VoiceState};
        use crate::state::{Cmd, Event};
        const X: u64 = 77;
        let mut app = crate::ui::keys::tests::app();
        app.local.prefs.voice.users.insert(X, UserVoice { volume: 40, muted: true });
        app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: X, state: Some(VoiceState { user_id: X, guild_id: None, channel_id: 50, ..Default::default() }), session_id: None }));
        // Première passe : l'état de départ est retenu, sans rien envoyer.
        app.voice_sounds();
        let _ = app.store.take_commands();
        app.store.accept_call(50);
        app.voice_sounds();
        let cmds = app.store.take_commands();
        assert!(cmds.contains(&Cmd::Voice(VoiceCmd::SetUserVolume(X, crate::state::voice::volume_gain(40)))), "{cmds:?}");
        assert!(cmds.contains(&Cmd::Voice(VoiceCmd::SetUserMuted(X, true))), "{cmds:?}");
    }

    /// Conférence : l'invitation à parler (ou la main levée acceptée) joue son son, une fois ;
    /// ni à l'arrivée dans le salon ni quand on redevient auditeur.
    #[test]
    fn the_stage_invitation_plays_its_sound() {
        use crate::desk::{Call, Recorder};
        use crate::state::voice::{MyVoice, VoiceEvent, VoiceState};
        use crate::state::Event;
        const ME: u64 = 1;
        const STAGE: u64 = 60;
        let mut app = crate::ui::keys::tests::app();
        let desk = Recorder::default();
        app.attach_desktop(Box::new(desk.clone()));
        let sounds = |d: &Recorder| d.calls().into_iter().filter_map(|c| if let Call::Sound(k, _) = c { Some(k) } else { None }).collect::<Vec<_>>();
        let me = app.store.me.as_ref().map(|m| m.id).unwrap_or(ME);
        let put = |app: &mut crate::ui::App, suppress: bool| {
            let state = VoiceState { user_id: me, guild_id: Some(9), channel_id: STAGE, suppress, ..Default::default() };
            app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(9), user_id: me, state: Some(state), session_id: None }));
        };
        app.store.voice.me = Some(MyVoice { guild_id: Some(9), channel_id: STAGE });
        put(&mut app, true);
        app.voice_sounds();
        app.voice_sounds();
        assert!(sounds(&desk).is_empty(), "arrivée en auditeur : rien");
        put(&mut app, false);
        app.voice_sounds();
        assert_eq!(sounds(&desk), [Kind::StageInvite]);
        app.voice_sounds();
        put(&mut app, true);
        app.voice_sounds();
        assert_eq!(sounds(&desk), [Kind::StageInvite], "redevenir auditeur : pas de son");
    }

    /// Lot L115 : en jeu, la fenêtre n'a pas le focus (`voice.ptt` reste faux) ;
    /// le crochet global tient la touche, et les sons d'appui partent quand même.
    #[test]
    fn ptt_cues_follow_the_global_hook_when_the_window_has_no_focus() {
        use crate::desk::{Call, Recorder};
        use crate::state::notify::Kind;
        let mut app = crate::ui::keys::tests::app();
        let desk = Recorder::default();
        app.attach_desktop(Box::new(desk.clone()));
        let sounds = |d: &Recorder| d.calls().into_iter().filter_map(|c| if let Call::Sound(k, _) = c { Some(k) } else { None }).collect::<Vec<_>>();
        app.store.voice.me = Some(crate::state::voice::MyVoice { guild_id: None, channel_id: 5 });
        assert!(!app.voice.ptt, "fenêtre sans focus : la touche n'est pas lue par l'interface");
        app.ptt_cue(true, false);
        assert!(sounds(&desk).is_empty());
        app.ptt_cue(true, true);
        assert_eq!(sounds(&desk), [Kind::PttStart]);
        app.ptt_cue(true, true);
        assert_eq!(sounds(&desk), [Kind::PttStart], "appui tenu : pas de répétition");
        app.ptt_cue(true, false);
        assert_eq!(sounds(&desk), [Kind::PttStart, Kind::PttStop]);
        // Hors du mode appuyer-pour-parler, ou hors appel : le crochet ne compte pas.
        app.ptt_cue(false, true);
        app.store.voice.me = None;
        app.ptt_cue(true, true);
        assert_eq!(sounds(&desk).len(), 2);
    }

    fn side_button(pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: egui::Pos2::ZERO, button: egui::PointerButton::Extra1, pressed, modifiers: egui::Modifiers::NONE }
    }

    #[test]
    fn mouse_buttons_are_tracked_by_events_and_cleared_when_the_window_loses_focus() {
        let mut held = [false; 3];
        track_mouse(&mut held, &[side_button(true)]);
        assert_eq!(held, [false, true, false]);
        track_mouse(&mut held, &[egui::Event::WindowFocused(false)]);
        assert_eq!(held, [false; 3]);
        track_mouse(&mut held, &[side_button(true), side_button(false)]);
        assert_eq!(held, [false; 3]);
    }

    /// Bouton latéral tenu dans la fenêtre, Alt+Tab, bouton relâché dans le
    /// jeu : le micro ne reste pas ouvert.
    #[test]
    fn a_side_button_released_elsewhere_does_not_leave_the_mic_open() {
        use crate::state::keys::Action;
        use crate::state::voice::VoiceCmd;
        use crate::state::Cmd;
        use crate::ui::keys::tests::{app, frame};
        let mut app = app();
        app.set_shortcut(Action::PushToTalk, Chord::parse("Mouse4"));
        frame(&mut app, Vec::new());
        frame(&mut app, vec![side_button(true)]);
        assert!(app.voice.ptt);
        let _ = app.store.take_commands();
        // Une seule passe du suivi, pour lire la file avant que l'image ne la vide.
        let ctx = app.ctx.clone();
        let raw = egui::RawInput { events: vec![egui::Event::WindowFocused(false)], ..Default::default() };
        let _ = ctx.run_ui(raw, |ui| app.voice_ptt(ui));
        assert!(!app.voice.ptt);
        assert!(app.store.take_commands().contains(&Cmd::Voice(VoiceCmd::SetPtt(false))));
        // Les passes suivantes ne le rouvrent pas.
        frame(&mut app, Vec::new());
        assert!(!app.voice.ptt);
    }

    /// Appui-pour-couper : tenu, la commande part ; relâché, elle repart ; hors
    /// du mode appui-pour-parler (ici le mode voix), sans réglage rien ne bouge.
    #[test]
    fn push_to_mute_is_read_in_every_mode_and_only_when_bound() {
        use crate::state::keys::{Action, Chord};
        use crate::state::voice::VoiceCmd;
        use crate::state::Cmd;
        use crate::ui::keys::tests::{app, frame};
        let mut app = app();
        assert_eq!(app.local.prefs.audio.mode, crate::state::audio_prefs::InputMode::Voice);
        frame(&mut app, vec![side_button(true)]);
        assert!(!app.voice.ptm, "aucune touche réglée : jamais tenu");
        frame(&mut app, vec![side_button(false)]);
        app.set_shortcut(Action::PushToMute, Chord::parse("Mouse4"));
        frame(&mut app, Vec::new());
        let _ = app.store.take_commands();
        // Une seule passe du suivi, pour lire la file avant que l'image ne la vide.
        let ctx = app.ctx.clone();
        let pass = |app: &mut crate::ui::App, e: egui::Event| {
            let raw = egui::RawInput { events: vec![e], ..Default::default() };
            let _ = ctx.clone().run_ui(raw, |ui| app.voice_ptt(ui));
        };
        pass(&mut app, side_button(true));
        assert!(app.voice.ptm);
        assert!(!app.voice.ptt, "ce n'est pas l'appui-pour-parler");
        assert!(app.store.take_commands().contains(&Cmd::Voice(VoiceCmd::SetPtm(true))));
        pass(&mut app, side_button(false));
        assert!(!app.voice.ptm);
        assert!(app.store.take_commands().contains(&Cmd::Voice(VoiceCmd::SetPtm(false))));
    }

    /// « Pavé 2 » n'est pas tenu quand seule la rangée du haut (ou « é » en
    /// AZERTY, que egui voit comme Num2) est enfoncée ; il l'est quand le code 0x62 l'est.
    #[test]
    fn numpad_target_is_read_by_code_not_by_egui_digit() {
        let only_egui_num2 = |k: egui::Key| k == egui::Key::Num2;
        assert!(!key_or_button_held("Numpad2", [false; 3], true, |vk| vk == 0x32, only_egui_num2));
        assert!(key_or_button_held("Numpad2", [false; 3], true, |vk| vk == 0x62, |_| false));
        assert!(!key_or_button_held("Numpad2", [false; 3], false, |vk| vk == 0x62, |_| false), "fenêtre sans le clavier");
        // La rangée du haut garde son nom d'egui.
        assert!(key_or_button_held("2", [false; 3], true, |_| false, only_egui_num2));
        // Opérateur du pavé : tenu par son code (0x6B), pas par le « Plus » d'egui.
        assert!(key_or_button_held("NumpadAdd", [false; 3], true, |vk| vk == 0x6B, |_| false));
        assert!(!key_or_button_held("NumpadAdd", [false; 3], true, |_| false, |k| k == egui::Key::Plus));
        assert!(key_or_button_held("Oem222", [false; 3], true, |vk| vk == 0xDE, |_| false));
        assert!(key_or_button_held("Mouse4", [false, true, false], false, |_| false, |_| false));
    }

    #[test]
    fn a_modifier_key_target_ignores_itself() {
        let shift = egui::Modifiers { shift: true, ..Default::default() };
        assert!(chord_held(&chord("ShiftLeft", true), true, false, shift));
    }
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn la_banniere_tient_la_largeur_sans_depasser_sa_hauteur() {
        let at = egui::pos2(72.0, 0.0);
        assert_eq!(banner_band(at, 240.0).size(), egui::vec2(240.0, 135.0));
        // Colonne élargie : la hauteur reste celle du client.
        assert_eq!(banner_band(at, 320.0).size(), egui::vec2(320.0, 135.0));
        assert_eq!(banner_band(at, 160.0).size(), egui::vec2(160.0, 90.0));
    }
}
