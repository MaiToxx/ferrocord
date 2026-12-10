//! Appels privés et de groupe (lot V6) : bouton « Démarrer un appel » dans
//! l'en-tête d'un MP, fenêtre d'appel entrant (accepter, refuser) avec
//! sonnerie et notification de bureau, messages d'échec du lot. Le bandeau de
//! l'appel au-dessus de la conversation est dans `call_band.rs`.
//!
//! La connexion vocale n'est pas ici : « Rejoindre », « Accepter » et
//! « Raccrocher » déposent une demande dans `state::calls` (câblée par V7).
//! Les icônes du lot sont dessinées ici pour ne pas toucher au thème.
//!
//! Réveils : la sonnerie (toutes les quatre secondes, une minute au plus),
//! seulement pendant un appel entrant.

use super::util::{paint_avatar, pixel_square};
use super::App;
use crate::i18n::table::calls::{f, t as tx};
use crate::i18n::{Lang, Text};
use crate::state::calls::CallAction;
use crate::state::model::Avatar;
use crate::state::notify::{Alert, Kind};
use crate::state::stage::StageAction;
use crate::theme::{icons::Icon, Tokens};
use eframe::egui::{self, pos2, Color32, Id, Painter, Rect, RichText, Sense, Shape, Stroke, Vec2};
use std::time::{Duration, Instant};

/// Durée maximale de la sonnerie locale ; l'écart entre deux sonneries vient de `ring_every`.
const RING_MAX: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct CallsUi {
    /// Appels qui sonnaient à l'image précédente.
    ringing: Vec<u64>,
    ring_started: Option<Instant>,
    last_ring: Option<Instant>,
    /// Tableau de sons ouvert pour ce salon (`soundboard.rs`).
    pub(super) soundboard: Option<u64>,
    /// Recherche dans le tableau de sons.
    pub(super) sound_query: String,
    /// Statut du salon vocal en cours de saisie : (salon, texte).
    pub(super) status_edit: Option<(u64, String)>,
    /// Sujet de conférence en cours de saisie : (salon, texte, prévenir @everyone).
    pub(super) topic_edit: Option<(u64, String, bool)>,
    /// Bandeau de l'appel d'un MP (`call_band.rs`).
    pub(super) band: super::call_band::BandUi,
}

/// Icônes du lot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Glyph {
    Speaker,
    Stage,
    Hand,
}

/// Dessine `g` dans `rect` (carré conseillé).
pub(super) fn paint_glyph(g: Glyph, painter: &Painter, rect: Rect, color: Color32) {
    // Jeu plein du thème ; la main levée n'y est pas.
    let full = match g {
        Glyph::Speaker => Some(Icon::Speaker),
        Glyph::Stage => Some(Icon::Stage),
        Glyph::Hand => None,
    };
    if let Some(icon) = full {
        return crate::theme::icons::paint(icon, painter, rect, color);
    }
    let side = rect.width().min(rect.height());
    let c = rect.center();
    let u = side * 0.5;
    let p = |x: f32, y: f32| pos2(c.x + x * u, c.y + y * u);
    painter.add(Shape::convex_polygon(vec![p(-0.55, -0.05), p(0.55, -0.05), p(0.5, 0.55), p(0.2, 0.85), p(-0.3, 0.85), p(-0.55, 0.45)], color, Stroke::NONE));
    for (i, x) in [-0.45_f32, -0.15, 0.15, 0.45].into_iter().enumerate() {
        let top = if i == 1 || i == 2 { -0.85 } else { -0.65 };
        painter.add(Shape::convex_polygon(vec![p(x - 0.11, top), p(x + 0.11, top), p(x + 0.11, 0.0), p(x - 0.11, 0.0)], color, Stroke::NONE));
    }
}

/// Bouton plein (accent ou danger).
pub(super) fn filled_button(ui: &mut egui::Ui, t: &Tokens, text: &str, fill: Color32) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(t.colors.on_accent)).fill(fill))
}

/// Bouton vert (« Accepter », « Rejoindre ») : l'aplat de `Kind::Success`, dont le texte blanc
/// se lit partout (4,5:1 au moins). Calqués : le bouton commun, avec son survol et son appui ;
/// ailleurs, le bouton d'egui sur ce même aplat.
pub(super) fn success_button(ui: &mut egui::Ui, t: &Tokens, text: &str) -> egui::Response {
    if t.calque() { super::widgets::button(ui, t, super::widgets::Kind::Success, text) } else { filled_button(ui, t, text, t.success_fill()) }
}

/// Durée d'un appel, « 3:07 » ou « 1:02:09 ».
pub(super) fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn call_action(a: CallAction) -> Text {
    match a {
        CallAction::Ring => tx::A_RING,
        CallAction::StopRinging => tx::A_STOP_RINGING,
        CallAction::DefaultSounds | CallAction::GuildSounds => tx::A_SOUNDS,
        CallAction::SendSound => tx::A_PLAY,
        CallAction::SendReaction => tx::A_REACT,
    }
}

fn stage_action(a: StageAction) -> Text {
    match a {
        StageAction::Start => tx::A_START,
        StageAction::Topic => tx::A_TOPIC,
        StageAction::End => tx::A_END,
        StageAction::Hand => tx::A_HAND,
        StageAction::Speaker => tx::A_SPEAKER,
        StageAction::Status => tx::A_STATUS,
    }
}

fn failure(lang: Lang, action: Text, problem: Option<&crate::state::Problem>, h24: bool) -> String {
    match problem {
        None => tx::CAPTCHA.get(lang).to_string(),
        Some(crate::state::Problem::MfaRequired) => crate::i18n::table::admin::t::MFA_REQUIRED.get(lang).to_string(),
        Some(p) => f::failed(lang, action.get(lang), super::words::problem(lang, p, h24)),
    }
}

impl App {
    /// Nom affiché et avatar d'une personne (moi compris).
    pub(super) fn voice_person(&self, id: u64) -> (String, Avatar) {
        if let Some(me) = self.store.me.as_ref().filter(|u| u.id == id) {
            return (me.name.clone(), me.avatar);
        }
        match self.store.people.lock().user(id) {
            Some(u) => (u.display_name().to_string(), u.avatar),
            None => (crate::i18n::t::UNKNOWN_USER.get(self.lang).to_string(), Avatar::of_user(id, None, None)),
        }
    }

    /// Une personne : avatar et nom, puis une précision discrète.
    pub(super) fn person_row(&self, ui: &mut egui::Ui, id: u64, note: Option<&str>) -> egui::Response {
        let t = &self.theme;
        let (name, avatar) = self.voice_person(id);
        ui.horizontal(|ui| {
            // La ligne a d'emblée la hauteur de l'avatar : le nom se centre sur lui.
            ui.set_min_height(t.layout.small_avatar.max(ui.spacing().interact_size.y));
            if t.avatars_shown() {
                let side = t.layout.small_avatar;
                let (slot, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                paint_avatar(ui, &self.images, t, pixel_square(ui, slot.min, side), &avatar, &name);
            }
            ui.add(egui::Label::new(RichText::new(&name).color(t.colors.text)).truncate());
            if let Some(n) = note {
                ui.label(RichText::new(n).small().color(t.colors.faint));
            }
        })
        .response
    }

    /// À chaque image : sonnerie des appels entrants, messages d'échec du lot.
    pub(super) fn calls_tick(&mut self) {
        let now = Instant::now();
        let rings = self.store.incoming_calls();
        let fresh = rings.iter().copied().find(|c| !self.calls_ui.ringing.contains(c));
        if rings.is_empty() {
            self.calls_ui.ring_started = None;
        } else if let Some(c) = fresh {
            self.calls_ui.ring_started = Some(now);
            self.calls_ui.last_ring = Some(now);
            let alert = self.ring_alert(c);
            self.desk_ring(Some(&alert));
        } else if let (Some(start), Some(last)) = (self.calls_ui.ring_started, self.calls_ui.last_ring)
            && now.duration_since(start) < RING_MAX
            && now.duration_since(last) >= self.ring_every(Kind::Ring)
        {
            self.calls_ui.last_ring = Some(now);
            self.desk_ring(None);
        }
        if let (Some(start), Some(last)) = (self.calls_ui.ring_started, self.calls_ui.last_ring)
            && now.duration_since(start) < RING_MAX
        {
            let every = self.ring_every(Kind::Ring);
            self.ctx.request_repaint_after(every.saturating_sub(now.duration_since(last)));
        }
        self.calls_ui.ringing = rings;
        let h24 = self.h24();
        while let Some(n) = self.store.calls.take_notice() {
            let text = failure(self.lang, call_action(n.action), n.problem.as_ref(), h24);
            self.notify(text);
        }
        while let Some(n) = self.store.stage.take_notice() {
            let text = failure(self.lang, stage_action(n.action), n.problem.as_ref(), h24);
            self.notify(text);
        }
    }

    /// Qui appelle : la première personne déjà dans l'appel, sinon le nom du MP.
    fn caller(&self, channel: u64) -> (String, Avatar) {
        let me = self.store.me.as_ref().map(|u| u.id);
        match self.store.voice.members(channel).map(|s| s.user_id).find(|u| Some(*u) != me) {
            Some(u) => self.voice_person(u),
            None => {
                let dm = self.store.dms.iter().find(|d| d.id == channel);
                (dm.map(|d| super::words::dm_name(self.lang, &d.name).to_string()).unwrap_or_default(), dm.map_or(Avatar::of_user(channel, None, None), |d| d.avatar))
            }
        }
    }

    fn ring_alert(&self, channel: u64) -> Alert {
        let (title, avatar) = self.caller(channel);
        let group = self.is_group(channel);
        let place = group.then(|| self.store.dms.iter().find(|d| d.id == channel).map(|d| super::words::dm_name(self.lang, &d.name).to_string())).flatten();
        Alert { guild: None, channel, kind: Kind::Ring, title, place, body: tx::INCOMING.get(self.lang).to_string(), avatar: avatar.image, header: crate::state::notify::header(&self.store, None, self.lang) }
    }

    /// Fenêtres d'appel entrant, en haut au centre, par-dessus le reste.
    pub(super) fn incoming_calls_ui(&mut self, ui: &mut egui::Ui) {
        let t = self.theme.clone();
        let lang = self.lang;
        let mut act = None;
        let step = t.layout.avatar_size + 3.0 * t.spacing.card_pad;
        let area = self.chat_rect.unwrap_or_else(|| ui.ctx().content_rect());
        // Le MP affiché montre déjà « Accepter / Refuser » dans son bandeau : pas de doublon.
        let frame = ui.ctx().cumulative_frame_nr();
        let rings: Vec<u64> = self.calls_ui.ringing.iter().copied().filter(|c| !self.calls_ui.band.answers(*c, frame)).collect();
        for (i, c) in rings.into_iter().enumerate() {
            let (name, avatar) = self.caller(c);
            let at = incoming_slot(area, i, step);
            egui::Area::new(Id::unique(("appel_entrant", c))).pivot(egui::Align2::CENTER_CENTER).fixed_pos(at).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                egui::Frame::new().fill(t.colors.bg3).stroke(t.border()).corner_radius(t.r_card()).inner_margin(t.toast_margin()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if t.avatars_shown() {
                            let side = t.layout.avatar_size;
                            let (slot, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                            paint_avatar(ui, &self.images, &t, pixel_square(ui, slot.min, side), &avatar, &name);
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new(tx::INCOMING.get(lang)).small().color(t.colors.muted));
                            ui.label(RichText::new(f::calling_you(lang, &name)).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
                        });
                        ui.add_space(t.spacing.card_pad);
                        if success_button(ui, &t, tx::ACCEPT.get(lang)).clicked() {
                            act = Some((c, true));
                        }
                        if filled_button(ui, &t, tx::DECLINE.get(lang), t.danger_fill()).clicked() {
                            act = Some((c, false));
                        }
                    });
                });
            });
        }
        match act {
            Some((c, true)) => {
                self.store.accept_call(c);
                self.store.select_dms();
                self.open_channel(c);
            }
            Some((c, false)) => {
                self.store.decline_call(c);
            }
            None => {}
        }
        if act.is_some() {
            self.flush_commands();
        }
    }

    /// En-tête d'un MP : « Démarrer un appel » tant qu'aucun appel n'y est en cours.
    pub(super) fn call_button(&mut self, ui: &mut egui::Ui, cid: u64) {
        if self.store.calls.call(cid).is_some() || self.store.calls.calling(cid) {
            return;
        }
        let t = self.theme.clone();
        if super::chat_head::head_icon(ui, &t, tx::START_CALL.get(self.lang), false, |p, r, c| crate::theme::icons::paint(crate::theme::icons::Icon::PhoneCall, p, r, c)).clicked() {
            self.store.start_call(cid);
            self.flush_commands();
        }
    }

    /// Fenêtres du lot, par-dessus le reste (appel entrant, tableau de sons).
    pub(super) fn calls_overlay(&mut self, ui: &mut egui::Ui) {
        self.calls_tick();
        self.incoming_calls_ui(ui);
        self.soundboard_ui(ui);
    }

    /// Appel entrant affiché (aperçu, tests).
    pub fn ringing_calls(&self) -> &[u64] {
        &self.calls_ui.ringing
    }
}

/// Centre de la `i`-ième fenêtre d'appel entrant : au milieu de la zone de
/// discussion, pas en haut, où elle cachait l'en-tête du salon et le bandeau
/// de l'appel (« Rejoindre », « Raccrocher »). Les suivantes s'empilent
/// dessous, sans sortir de la zone.
fn incoming_slot(area: Rect, i: usize, step: f32) -> egui::Pos2 {
    let y = area.center().y + i as f32 * step;
    pos2(area.center().x, y.min(area.bottom() - step / 2.0).max(area.top() + step / 2.0))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Aucun aplat vert brut sous un texte : `Kind::Success` (`success_fill`) partout, dont le
    /// blanc se lit à 4,5:1 au moins dans tous les préréglages.
    #[test]
    fn green_buttons_carry_their_text_everywhere() {
        use crate::theme::{contrast_ratio, Preset, MIN_TEXT};
        for p in Preset::ALL {
            let t = p.tokens();
            assert!(contrast_ratio(t.colors.on_accent, t.success_fill()) >= MIN_TEXT, "{}", p.key());
        }
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("dossier des sources").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).expect("source lisible");
                    let raw = ["colors", ".online"].concat();
                    for (n, line) in text.lines().enumerate() {
                        if line.contains(&raw) && (line.contains("filled_button(") || line.contains(".fill(")) && !line.contains("let raw") {
                            found.push(format!("{}:{}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("ui"), &mut found);
        assert!(found.is_empty(), "aplat vert brut sous un texte (utiliser `success_fill`) : {found:#?}");
    }

    #[test]
    fn call_clock() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(187_000), "3:07");
        assert_eq!(clock(3_729_000), "1:02:09");
        assert_eq!(clock(-5), "0:00");
    }

    #[test]
    fn incoming_call_leaves_the_header_and_banner_visible() {
        let chat = Rect::from_min_max(pos2(300.0, 0.0), pos2(1100.0, 800.0));
        let step = 70.0;
        let first = incoming_slot(chat, 0, step);
        assert_eq!(first, pos2(700.0, 400.0));
        // Bien en dessous de l'en-tête et du bandeau (moins de 2 hauteurs de carte).
        assert!(first.y - step / 2.0 > chat.top() + 2.0 * step);
        assert!(incoming_slot(chat, 1, step).y > first.y);
        assert!(incoming_slot(chat, 50, step).y <= chat.bottom() - step / 2.0);
    }
}
