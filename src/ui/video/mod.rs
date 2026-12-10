//! Vue d'appel (phase 5, lot M4) : dans la zone centrale quand on ouvre un
//! salon vocal, ou l'appel d'un MP mis en plein cadre (sinon l'appel d'un MP
//! est un bandeau au-dessus de la conversation, `call_band.rs`, qui reprend
//! les tuiles d'ici dès qu'une vidéo est là). Grille de tuiles
//! (caméra ou avatar), directs avec « Regarder », tuile mise en avant avec
//! une bande des autres, discussion du salon à côté de l'appel (volet
//! redimensionnable), plein écran (F11, double-clic), fenêtres détachées
//! (viewports immédiats, « toujours au-dessus »), barre de contrôle (micro,
//! sourdine, caméra, partage, quitter), bandeau du partage en cours, et
//! indicateur dans le panneau vocal tant que caméra ou partage sont actifs.
//!
//! Aucune capture ni réseau vidéo ici : les images arrivent par
//! `state::video::VideoSink` (lot M5 ; mires animées dans l'aperçu et les
//! tests). Rien ne se redessine au repos : seules les images reçues pour une
//! tuile affichée réveillent l'interface.

mod gpu;
mod icons;
mod tiles;

use super::App;
use crate::i18n::table::video::{f as vf, p as vp, t as vt};
use crate::state::stream::{EndReason, StreamConnState};
use crate::state::video::{Tile, TileInfo, TileKind, VideoSink};
use crate::state::voice::MyVoice;
use crate::theme::icons::Icon;
use crate::theme::Tokens;
use crate::ui::voice::icons::{self as vicons, VIcon};
use crate::video::Quality;
use eframe::egui::{self, pos2, vec2, Color32, Id, Rect, RichText, Sense, Vec2};
use icons::Glyph;
use std::collections::HashSet;
use tiles::{grid, pip_ui, tile_ui, Cx, PipAct, Screens, TileAct, TileView, RATIO};

#[derive(Default)]
pub(super) struct VideoUi {
    /// Salons dont la discussion est ouverte : à côté de l'appel, ou à sa place si la zone est étroite.
    pub(super) chat_open: HashSet<u64>,
    screens: Screens,
    /// Tuile en plein écran.
    fullscreen: Option<Tile>,
    /// Plein écran demandé à la fenêtre (pour ne l'envoyer qu'une fois).
    window_full: bool,
    /// Fenêtres détachées que l'utilisateur a sorties du « toujours au-dessus ».
    not_on_top: HashSet<Tile>,
    /// Sélecteur de partage relié (lot M3, par l'intégrateur) : sans lui,
    /// le bouton « Partager l'écran » n'est pas montré.
    picker_linked: bool,
    picker_requested: bool,
    /// Réveil donné à `VideoSink` (une fois).
    wake_set: bool,
    /// Salons dont les participants sans vidéo sont masqués (« … » de la rangée de commandes).
    hide_idle: HashSet<u64>,
    /// Personnes dont je ne reçois plus la vidéo (menu de leur tuile) : leur tuile reste, sans image
    /// demandée. Retenu pour la session seulement.
    no_video: HashSet<u64>,
    /// Instant (temps d'egui) du dernier geste dans la vue d'appel : l'en-tête et les commandes
    /// des préréglages calqués s'effacent après [`IDLE_HIDE`] sans geste.
    last_activity: Option<f64>,
    /// Tuiles dont j'ai fermé l'incrustation (croix), pour la durée de l'appel.
    pip_dismissed: HashSet<Tile>,
    /// La tuile incrustée est montrée à cette image (essais).
    pip_open: bool,
    /// Écart de la tuile incrustée au coin bas-droit de la fenêtre (`None` : la marge par défaut),
    /// mis à jour quand on la fait glisser ; elle suit ainsi le coin quand la fenêtre change de taille.
    pip_offset: Option<Vec2>,
}

/// Largeur de la tuile incrustée, en points : assez petite pour ne demander qu'une basse définition.
const PIP_WIDTH: f32 = 320.0;
/// Marge de la tuile incrustée au coin bas-droit de la fenêtre.
const PIP_MARGIN: f32 = 16.0;
/// Largeur minimale de la tuile incrustée dans une fenêtre étroite.
const PIP_MIN: f32 = 160.0;

/// Tuile à incruster hors de la vue d'appel : celle mise en avant si elle a de la vidéo, sinon le
/// premier direct regardé (pas le mien), sinon la première caméra d'une autre personne. Rien pour
/// les tuiles que `skip` écarte (détachées, croix, vidéo non reçue).
fn pip_pick(infos: &[TileInfo], me: Option<u64>, focus: Option<&Tile>, skip: impl Fn(&TileInfo) -> bool) -> Option<TileInfo> {
    let live = |i: &&TileInfo| {
        !skip(i)
            && match i.kind {
                TileKind::Stream { watching, mine } => watching && !mine,
                TileKind::Person { camera } => camera && Some(i.user_id) != me,
            }
    };
    let rank = |i: &&TileInfo| (Some(&i.tile) != focus, !matches!(i.kind, TileKind::Stream { .. }));
    infos.iter().filter(live).min_by_key(rank).cloned()
}

/// Secondes sans geste après lesquelles l'en-tête et les commandes de la vue d'appel s'effacent
/// (préréglages calqués). Valeur de Ferrocord, sans relevé du client.
const IDLE_HIDE: f64 = 3.0;

/// Les commandes sont-elles montrées ? Oui tant qu'un geste est récent ou que le focus est dedans
/// (le clavier les garde visibles, un menu ouvert aussi).
pub(super) fn controls_shown(last_activity: f64, now: f64, focus_inside: bool) -> bool {
    focus_inside || now - last_activity < IDLE_HIDE
}

/// Secondes avant l'effacement des commandes (0 : déjà effacées).
pub(super) fn controls_remaining(last_activity: f64, now: f64) -> f64 {
    (IDLE_HIDE - (now - last_activity)).max(0.0)
}

impl VideoUi {
    /// Les participants sans vidéo de ce salon sont masqués.
    pub(super) fn hides_idle(&self, cid: u64) -> bool {
        self.hide_idle.contains(&cid)
    }

    /// Masque ou montre les participants sans vidéo de ce salon.
    pub(super) fn toggle_hide_idle(&mut self, cid: u64) {
        if !self.hide_idle.remove(&cid) {
            self.hide_idle.insert(cid);
        }
    }

    /// Une tuile occupe toute la fenêtre : l'interface dessous n'est plus dessinée.
    pub(super) fn fullscreen_open(&self) -> bool {
        self.fullscreen.is_some()
    }

    /// Fenêtre principale réduite ou cachée (ou de nouveau vue).
    pub(super) fn set_main_hidden(&mut self, hidden: bool, sink: &VideoSink) {
        self.screens.set_main_hidden(hidden, sink);
    }

    /// Une tuile vidéo est affichée dans une fenêtre détachée.
    pub(super) fn detached_shown(&self) -> bool {
        self.screens.detached_shown()
    }

    /// Une vidéo de tuile est regardée (fenêtre principale vue, ou détachée).
    pub(super) fn watching(&self) -> bool {
        self.screens.watching()
    }

    /// Une page opaque couvre la fenêtre principale : les textures des tuiles
    /// non dessinées sont gardées pour le retour.
    pub(super) fn keep_textures(&mut self, keep: bool) {
        self.screens.keep = keep;
    }

    /// Un voile recouvre la fenêtre principale : ses tuiles gardent leur dernière image.
    pub(super) fn freeze_main(&mut self, frozen: bool) {
        self.screens.frozen = frozen;
    }

    /// Conversion YUV → RGB par la carte graphique pour les grandes tuiles
    /// (`FERROCORD_VIDEO_GPU`) : programmes créés au lancement, contexte courant.
    pub(super) fn attach_gpu(&mut self, gl: Option<&std::sync::Arc<eframe::glow::Context>>) {
        self.screens.attach_gpu(gl);
    }

    /// À chaque image : réserve inscrite dans egui, chemin carte ouvert ou fermé.
    pub(super) fn gpu_frame(&mut self, frame: &mut eframe::Frame, sink: &VideoSink) {
        self.screens.gpu_frame(frame, sink);
    }

    /// Fermeture de l'application.
    pub(super) fn gpu_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.screens.gpu_exit(gl);
    }
}

/// Croix de sortie du plein écran, en haut à droite de `screen`.
fn exit_rect(t: &Tokens, screen: Rect) -> Rect {
    let side = t.typography.title * 1.6;
    Rect::from_min_size(pos2(screen.right() - side - t.spacing.chat_pad, screen.top() + t.spacing.chat_pad), Vec2::splat(side))
}

/// Épingle « toujours au-dessus » de la fenêtre détachée, en bas à droite de `area`.
fn pin_rect(t: &Tokens, area: Rect) -> Rect {
    let side = t.typography.body + t.spacing.media_gap * 2.0;
    Rect::from_min_size(pos2(area.right() - side - t.spacing.media_gap, area.bottom() - side - t.spacing.media_gap), Vec2::splat(side))
}

/// Hauteur de la zone des tuiles du bandeau d'un MP sous laquelle seules les vidéos sont montrées.
const LEAD_ROOMY: f32 = 240.0;

/// Bouton-icône de l'en-tête de la vue d'appel (préréglages calqués) : l'icône sur la scène noire,
/// un voile au survol et au focus ; `name` est son nom accessible, `tip` son infobulle.
fn head_button(ui: &mut egui::Ui, t: &Tokens, icon: Icon, name: &str, tip: &str) -> bool {
    let side = Tokens::icon_side(t.typography.icon) + 2.0 * t.spacing.item_y;
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, t.r_row(), t.overlay_fill());
    }
    crate::ui::keys::focus_ring(ui, t, &r);
    crate::theme::icons::paint(icon, ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(Tokens::icon_side(t.typography.icon))), t.on_media());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    crate::ui::widgets::tip(r.on_hover_cursor(egui::CursorIcon::PointingHand), t, tip).clicked()
}

/// Dégradé du noir au transparent sur `rect` (haut ou bas de la scène), en un maillage de quatre
/// sommets colorés : rien à mettre en cache, une seule primitive. `alpha` : opacité des commandes.
fn fade_band(ui: &egui::Ui, rect: Rect, dark_at_top: bool, alpha: f32) {
    let a = (alpha.clamp(0.0, 1.0) * 160.0).round() as u8;
    if a == 0 || rect.height() <= 0.0 {
        return;
    }
    let (dark, clear) = (Color32::from_black_alpha(a), Color32::TRANSPARENT);
    let (top, bottom) = if dark_at_top { (dark, clear) } else { (clear, dark) };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Hauteur du dégradé de la scène d'appel (valeur relevée sur le client).
const FADE_HEIGHT: f32 = 160.0;

/// Largeur minimale de la vue d'appel à côté de la discussion.
const SPLIT_CALL_MIN: f32 = 360.0;
/// Largeur minimale de la discussion à côté de l'appel.
const SPLIT_CHAT_MIN: f32 = 340.0;
/// Part de la zone donnée à l'appel à l'ouverture de la discussion.
const SPLIT_SHARE: f32 = 0.6;
/// Rayon des coins droits de la scène d'appel quand la discussion est à côté (valeur relevée sur le client).
const SPLIT_RADIUS: u8 = 8;

/// La zone est assez large pour l'appel et la discussion côte à côte (jamais en disposition mobile).
pub(in crate::ui) fn split_fits(avail: f32, mobile: bool) -> bool {
    !mobile && avail >= SPLIT_CALL_MIN + SPLIT_CHAT_MIN
}

/// Largeurs extrêmes du volet de l'appel pour une zone de `avail`.
pub(in crate::ui) fn split_range(avail: f32) -> (f32, f32) {
    (SPLIT_CALL_MIN, (avail - SPLIT_CHAT_MIN).max(SPLIT_CALL_MIN))
}

impl App {
    /// Salon ouvert = salon vocal (pas une conférence), ou appel de MP où je
    /// suis, mis en plein cadre : sinon l'appel d'un MP est un bandeau
    /// au-dessus de la conversation (`call_band.rs`).
    fn is_call_place(&self, cid: u64) -> bool {
        let v = &self.store.voice;
        v.channel(cid).is_some_and(|c| !c.stage) || (v.me == Some(MyVoice { guild_id: None, channel_id: cid }) && self.calls_ui.band.wide == Some(cid))
    }

    /// Appelé au début de la zone du salon : dessine la vue d'appel et rend
    /// `true`, ou, discussion ouverte, rend `false` pour que la discussion
    /// vienne dans la place restante. Zone assez large : l'appel reste à
    /// gauche dans un volet redimensionnable (ses tuiles restent affichées,
    /// donc leurs vidéos continuent d'arriver) ; sinon (mobile, fenêtre
    /// étroite) une bande « Revenir à l'appel » remplace l'appel.
    pub(super) fn call_view_hook(&mut self, ui: &mut egui::Ui, cid: u64) -> bool {
        if !self.is_call_place(cid) {
            return false;
        }
        if self.video_ui.chat_open.contains(&cid) {
            let t = self.theme.clone();
            let avail = ui.available_width();
            if split_fits(avail, crate::ui::mobile::is_active(ui.ctx())) {
                let (min, max) = split_range(avail);
                let default = (avail * SPLIT_SHARE).clamp(min, max);
                egui::Panel::left("call_split").frame(egui::Frame::new()).show_separator_line(false).default_size(default).size_range(min..=max).show(ui, |ui| {
                    self.call_view(ui, cid, true);
                });
                return false;
            }
            let mut back = false;
            egui::Panel::top("call_back").frame(egui::Frame::new().fill(t.colors.bg1).inner_margin(crate::ui::chat_head::head_margin(&t, t.spacing.chat_head_x))).show(ui, |ui| {
                back = ui.button(vt::SHOW_CALL.get(self.lang)).clicked();
            });
            if back {
                self.video_ui.chat_open.remove(&cid);
            }
            return false;
        }
        self.call_view(ui, cid, false);
        true
    }

    /// Ce que montrent les tuiles d'un salon (lu avant de dessiner).
    fn tile_views(&self, cid: u64) -> Vec<TileView> {
        let hide_idle = self.video_ui.hides_idle(cid);
        self.store
            .call_tiles(cid)
            .into_iter()
            .filter(|i| !self.store.video.popped.contains(&i.tile))
            .map(|i| self.tile_view(i))
            .filter(|v| !hide_idle || !matches!(v.kind, TileKind::Person { camera: false }) || v.video_toggle.is_some_and(|(_, off)| off))
            .collect()
    }

    fn tile_view(&self, mut i: TileInfo) -> TileView {
        // Vidéo que je ne reçois plus : la tuile reste, sans caméra, donc sans image demandée.
        let video_off = matches!(i.kind, TileKind::Person { camera: true }) && self.video_ui.no_video.contains(&i.user_id);
        if video_off {
            i.kind = TileKind::Person { camera: false };
        }
        let others_video = matches!(i.kind, TileKind::Person { camera: true }) || video_off;
        let v = &self.store.voice;
        let st = v.state(i.user_id);
        let (name, avatar) = match st {
            Some(s) => self.voice_who(s),
            None => (crate::i18n::table::voice::t::UNKNOWN_USER.get(self.lang).to_string(), crate::state::model::Avatar::default_for(i.user_id)),
        };
        let conn = match &i.tile {
            Tile::Stream(k) => self.store.stream.get(k),
            Tile::Camera(_) => None,
        };
        let person = matches!(i.kind, TileKind::Person { .. });
        // Le son d'un direct que je regarde a ses propres réglages.
        let sound = matches!(i.kind, TileKind::Stream { watching: true, mine: false }).then(|| {
            let key = i.user_id | crate::voice::STREAM_AUDIO;
            (key, self.voice_user_prefs(key))
        });
        // Voix d'une autre personne connectée : réglable depuis sa tuile.
        let voice = (person && st.is_some() && self.store.me.as_ref().is_none_or(|m| m.id != i.user_id)).then(|| (i.user_id, self.voice_user_prefs(i.user_id)));
        let video_toggle = (others_video && self.store.me.as_ref().is_none_or(|m| m.id != i.user_id)).then_some((i.user_id, video_off));
        // Réaction émoji de la personne, dans son salon (celui de la tuile) : flotte 3 s sur sa tuile.
        let reaction = person
            .then(|| st.and_then(|s| self.store.calls.floating_of(s.channel_id, i.user_id, self.store.now())))
            .flatten()
            .map(|(e, age)| (e.clone(), age));
        TileView {
            sound,
            voice,
            video_toggle,
            reaction,
            who: name.clone(),
            name: if person { name } else { vf::screen_of(self.lang, name) },
            avatar,
            speaking: person && v.speaking.contains(&i.user_id),
            muted: person && st.is_some_and(|s| s.muted()),
            deafened: person && st.is_some_and(|s| s.deafened()),
            viewers: conn.map_or(0, |c| c.viewers.len()),
            viewer_names: conn.map_or_else(Vec::new, |c| {
                c.viewers
                    .iter()
                    .take(tiles::VIEWER_NAMES)
                    .map(|id| match v.state(*id) {
                        Some(s) => self.voice_who(s).0,
                        None => crate::i18n::table::voice::t::UNKNOWN_USER.get(self.lang).to_string(),
                    })
                    .collect()
            }),
            paused: conn.is_some_and(|c| c.paused),
            connecting: conn.is_some_and(|c| matches!(c.state, StreamConnState::Requested | StreamConnState::Connecting { .. })),
            gave_up: matches!(&i.tile, Tile::Stream(k) if self.store.video.gave_up(k)),
            tile: i.tile,
            kind: i.kind,
        }
    }

    /// Opacité de l'en-tête et des commandes de la vue d'appel (préréglages calqués) : pleine tant
    /// qu'un geste est récent, qu'un élément a le focus, qu'un menu est ouvert, que je n'ai pas
    /// rejoint l'appel ou que l'écran est tactile ; puis elles s'effacent en fondu. Un seul réveil
    /// programmé pour l'échéance, aucun redessin continu au repos.
    fn call_overlay_opacity(&mut self, ui: &egui::Ui, joined: bool, stage: Rect) -> f32 {
        let ctx = ui.ctx();
        let now = ui.input(|i| i.time);
        let moved = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::Key { .. } | egui::Event::Touch { .. })));
        let last = match self.video_ui.last_activity {
            Some(at) if !moved => at,
            _ => now,
        };
        self.video_ui.last_activity = Some(last);
        // Pointeur sur l'en-tête ou la barre : les commandes restent visibles (donc cliquables en connaissance de cause).
        let fade = FADE_HEIGHT.min(stage.height() / 2.0);
        let over_controls = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| stage.contains(p) && (p.y < stage.top() + fade || p.y > stage.bottom() - fade));
        let inside = !joined || over_controls || crate::ui::mobile::is_active(ctx) || ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(ctx);
        let shown = controls_shown(last, now, inside);
        if shown && !inside {
            ctx.request_repaint_after_secs(controls_remaining(last, now) as f32 + 0.02);
        }
        if !shown && ui.rect_contains_pointer(stage) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        crate::ui::motion::hover(ctx, Id::unique("ferrocord.appel.commandes"), shown)
    }

    fn call_view(&mut self, ui: &mut egui::Ui, cid: u64, split: bool) {
        let t = self.theme.clone();
        let lang = self.lang;
        let joined = self.store.voice.me.is_some_and(|m| m.channel_id == cid);
        let name = self.store.voice.channel(cid).map(|c| c.name.clone()).or_else(|| self.store.dms.iter().find(|d| d.id == cid).map(|d| crate::ui::words::dm_name(lang, &d.name).to_string())).unwrap_or_default();
        let count = self.store.voice.count(cid) as u64;
        // Appel d'un MP en plein cadre : la discussion est sous le bandeau, on y revient en réduisant l'appel.
        let dm = self.store.voice.channel(cid).is_none();
        // Discussion à côté de l'appel : le même bouton la referme.
        let (back, back_tip) = if dm {
            (vt::SHRINK, vt::SHRINK_TIP)
        } else if split {
            (vt::HIDE_CHAT, vt::HIDE_CHAT_TIP)
        } else {
            (vt::SHOW_CHAT, vt::SHOW_CHAT_TIP)
        };
        let (back_icon, back_name) = if dm {
            (Icon::ChevronDown, vt::SHRINK)
        } else if split {
            (Icon::Chat, vt::HIDE_CHAT)
        } else {
            (Icon::Chat, vt::SHOW_CHAT)
        };
        let calque = t.calque();
        let stage = ui.available_rect_before_wrap();
        // Préréglages calqués : scène noire sous tout, tuiles sur toute la scène, en-tête et commandes
        // en surimpression (dégradé derrière) qui s'effacent au repos.
        let k = if calque { self.call_overlay_opacity(ui, joined, stage) } else { 1.0 };
        if calque {
            let corners = if split { egui::CornerRadius { nw: 0, sw: 0, ne: SPLIT_RADIUS, se: SPLIT_RADIUS } } else { egui::CornerRadius::ZERO };
            ui.painter().rect_filled(stage, corners, t.call_stage_bg());
            // Dans un `Ui` à part : la bande des autres tuiles ne doit pas avancer le curseur des panneaux.
            let mut scene = ui.new_child(egui::UiBuilder::new().max_rect(stage));
            self.call_tiles_ui(&mut scene, cid, stage.shrink(t.spacing.chat_pad), false);
            let fade = FADE_HEIGHT.min(stage.height() / 2.0);
            fade_band(ui, Rect::from_min_size(stage.min, vec2(stage.width(), fade)), true, k);
            fade_band(ui, Rect::from_min_max(pos2(stage.left(), stage.bottom() - fade), stage.max), false, k);
        }
        let (head_fill, title_ink, faint_ink) = if calque { (Color32::TRANSPARENT, t.on_media(), t.on_media_dim()) } else { (t.colors.bg2, t.colors.text_strong, t.colors.faint) };
        let mut open_chat = false;
        egui::Panel::top("call_head").frame(egui::Frame::new().fill(head_fill).inner_margin(crate::ui::chat_head::head_margin(&t, t.spacing.chat_head_x))).show_separator_line(!calque).show(ui, |ui| {
            if calque {
                ui.set_opacity(k);
            }
            let back_button = |ui: &mut egui::Ui| {
                if calque {
                    head_button(ui, &t, back_icon, back_name.get(lang), back_tip.get(lang))
                } else {
                    ui.button(back.get(lang)).on_hover_text(back_tip.get(lang)).clicked()
                }
            };
            ui.horizontal(|ui| {
                ui.set_min_height(crate::ui::chat_head::head_row(&t));
                // Disposition mobile : retour à la liste (phase 7).
                self.mobile_back(ui);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(Tokens::icon_side(t.typography.icon)), Sense::hover());
                vicons::paint(VIcon::Speaker, ui.painter(), r, faint_ink);
                let title = || egui::Label::new(RichText::new(&name).family(crate::ui::fonts::demi()).strong().size(t.typography.title).color(title_ink)).truncate();
                if crate::ui::mobile::is_active(ui.ctx()) {
                    // Écran étroit : le bouton d'abord, le nom tronqué dans la place restante,
                    // sans le nombre de personnes qui le recouvrait.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open_chat = back_button(ui);
                        let size = ui.available_size();
                        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(title()));
                    });
                } else {
                    ui.add(title());
                    ui.label(RichText::new(vp::people(lang, count)).small().color(faint_ink));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open_chat = back_button(ui);
                    });
                }
            });
        });
        if open_chat && dm {
            self.calls_ui.band.wide = None;
        } else if open_chat && split {
            self.video_ui.chat_open.remove(&cid);
        } else if open_chat {
            self.video_ui.chat_open.insert(cid);
        }
        self.call_controls(ui, cid, joined, k);
        if !calque {
            // Fond de la vue d'appel : noir, comme dans le client.
            ui.painter().rect_filled(ui.available_rect_before_wrap(), 0.0, t.call_bg());
            let area = ui.available_rect_before_wrap().shrink(t.spacing.chat_pad);
            ui.allocate_rect(area, Sense::hover());
            self.call_tiles_ui(ui, cid, area, false);
        }
    }

    /// Une tuile au moins de cet appel montre une vidéo ou un direct (caméra
    /// allumée, partage d'écran, le mien compris) : le bandeau d'un MP s'agrandit.
    pub(in crate::ui) fn call_has_video(&self, cid: u64) -> bool {
        let off = |i: &TileInfo| matches!(i.kind, TileKind::Person { camera: false }) || (matches!(i.kind, TileKind::Person { camera: true }) && self.video_ui.no_video.contains(&i.user_id));
        self.store.call_tiles(cid).iter().any(|i| !off(i))
    }

    /// Tuiles d'un appel dans `area` (déjà réservée) : grille, ou tuile mise en
    /// avant et bande des autres ; F11 et double-clic passent en plein écran.
    pub(in crate::ui) fn call_tiles_ui(&mut self, ui: &mut egui::Ui, cid: u64, area: Rect, lead: bool) {
        let t = self.theme.clone();
        let lang = self.lang;
        let mut views = self.tile_views(cid);
        let has_video = |v: &TileView| !matches!(v.kind, TileKind::Person { camera: false });
        // Bandeau bas : seules les vidéos sont montrées, la place leur revient.
        if lead && area.height() < LEAD_ROOMY && views.iter().any(has_video) {
            views.retain(has_video);
        }
        if views.is_empty() {
            // Calqués : la scène est noire, on y écrit en encre de média (le gris du thème ne s'y lit pas en Clair).
            let ink = if t.calque() { t.on_media_dim() } else { t.colors.muted };
            let text = if self.video_ui.hides_idle(cid) { vt::NO_VIDEO_HERE } else { vt::EMPTY };
            ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, text.get(lang), egui::FontId::proportional(t.typography.body), ink);
            return;
        }
        // Plein écran : la grille n'est pas dessinée dessous.
        if self.video_ui.fullscreen.is_some() {
            return;
        }
        // `lead` (bandeau d'un MP) : sans tuile choisie, la vidéo passe devant (un direct d'abord).
        let auto = || views.iter().filter(|v| has_video(v)).max_by_key(|v| matches!(v.kind, TileKind::Stream { .. })).map(|v| v.tile.clone());
        let focus = self.store.video.focus.clone().filter(|f| views.iter().any(|v| &v.tile == f)).or_else(|| if lead { auto() } else { None });
        let gap = t.call_tile_gap();
        let mut acts = Vec::new();
        let mut cx = Cx { t: &t, lang, images: &self.images, sink: &self.store.video.sink, screens: &mut self.video_ui.screens, avoid: &[], compact: false };
        match focus {
            None => {
                for (r, v) in grid(area, views.len(), gap).into_iter().zip(&views) {
                    acts.extend(tile_ui(ui, r, v, false, &mut cx));
                }
            }
            Some(f) => {
                let others: Vec<&TileView> = views.iter().filter(|v| v.tile != f).collect();
                let strip_h = if others.is_empty() { 0.0 } else { (area.height() * 0.2).max(t.typography.body * 4.0) };
                let main = Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - if strip_h > 0.0 { strip_h + gap } else { 0.0 }));
                if let Some(v) = views.iter().find(|v| v.tile == f) {
                    let r = Rect::from_center_size(main.center(), {
                        let w = main.width().min(main.height() * RATIO);
                        vec2(w, w / RATIO)
                    });
                    acts.extend(tile_ui(ui, r, v, true, &mut cx));
                }
                if strip_h > 0.0 {
                    let strip = Rect::from_min_max(pos2(area.left(), area.bottom() - strip_h), area.max);
                    // Les vignettes rétrécissent pour tenir toutes dans la bande (aucune n'est
                    // tranchée par le bord) ; sous 60 % de leur taille, la bande défile.
                    let n = others.len().max(1) as f32;
                    let fit = (strip.width() - gap * (n - 1.0)) / n;
                    let w = (strip_h * RATIO).min(fit.floor()).max(strip_h * RATIO * 0.6);
                    let size = vec2(w, w / RATIO);
                    // Petites tuiles de la bande : marges réduites.
                    cx.compact = true;
                    ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| {
                        egui::ScrollArea::horizontal().id_salt("bande").show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for v in others {
                                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                                    acts.extend(tile_ui(ui, r, v, false, &mut cx));
                                }
                            });
                        });
                    });
                }
            }
        }
        // F11 : plein écran de la tuile en avant, sinon de la première vidéo.
        if ui.input(|i| i.key_pressed(egui::Key::F11)) {
            let pick = self.store.video.focus.clone().or_else(|| views.iter().find(|v| matches!(v.kind, TileKind::Person { camera: true } | TileKind::Stream { watching: true, .. })).map(|v| v.tile.clone()));
            if let Some(tile) = pick {
                acts.push(TileAct::Fullscreen(tile));
            }
        }
        self.tile_acts(acts);
    }

    fn tile_acts(&mut self, acts: Vec<TileAct>) {
        for a in acts {
            match a {
                TileAct::Focus(t) => self.store.video_focus(Some(t)),
                TileAct::Unfocus => self.store.video_focus(None),
                TileAct::Fullscreen(t) => self.video_ui.fullscreen = Some(t),
                TileAct::PopOut(t) => {
                    if self.video_ui.fullscreen.as_ref() == Some(&t) {
                        self.video_ui.fullscreen = None;
                    }
                    self.store.video_pop_out(t);
                }
                TileAct::Watch(k) => {
                    self.store.video_watch(&k);
                    // Les volumes de directs retenus sont redits au moteur audio.
                    self.voice_send_stream_prefs();
                }
                TileAct::Volume { user, volume, done } => self.voice_acts(vec![crate::ui::voice::VoiceAct::Volume { user, volume, done }]),
                TileAct::LocalMute(user, muted) => self.voice_acts(vec![crate::ui::voice::VoiceAct::LocalMute(user, muted)]),
                TileAct::StopWatching(k) => self.store.video_stop_watching(&k),
                TileAct::VideoOff(user, off) => {
                    if off {
                        self.video_ui.no_video.insert(user);
                    } else {
                        self.video_ui.no_video.remove(&user);
                    }
                }
            }
        }
    }

    /// Barre de contrôle en bas de la vue (la rangée de blocs du bandeau d'un MP, voir
    /// `call_band.rs`), et bandeau du partage en cours. `k` : opacité (préréglages calqués, où la
    /// barre est en surimpression et s'efface au repos).
    fn call_controls(&mut self, ui: &mut egui::Ui, cid: u64, joined: bool, k: f32) {
        let t = self.theme.clone();
        let lang = self.lang;
        let calque = t.calque();
        let share = self.store.video.share.as_ref().map(|s| s.name.clone());
        let stats = self.store.video.share.as_ref().and_then(|s| s.stats).map(|st| share_stats_text(lang, &st));
        let picker = self.video_ui.picker_linked;
        enum Act {
            Share,
            StopShare,
            Join,
        }
        let mut act = None;
        // Calqués : la scène est noire, on y écrit en encre de média ; ailleurs, les encres du thème.
        let (fill, strong, soft) = if calque { (Color32::TRANSPARENT, t.on_media(), t.on_media_dim()) } else { (t.call_bg(), t.colors.text_strong, t.colors.muted) };
        egui::Panel::bottom("call_controls").frame(egui::Frame::new().fill(fill).inner_margin(t.chat_head_margin())).show_separator_line(!calque).show(ui, |ui| {
            if calque {
                ui.set_opacity(k);
            }
            if let Some(what) = &share {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(Tokens::icon_side(t.typography.body)), Sense::hover());
                    icons::paint(Glyph::Screen, ui.painter(), r, t.colors.danger);
                    let label = || egui::Label::new(RichText::new(vf::sharing(lang, what)).family(crate::ui::fonts::demi()).strong().color(strong)).truncate();
                    // Disposition mobile : « Arrêter » d'abord, le texte raccourci dans la place qui reste.
                    let mobile = crate::ui::mobile::is_active(ui.ctx());
                    if !mobile {
                        ui.add(label());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let stop = if t.calque() { crate::ui::widgets::button(ui, &t, crate::ui::widgets::Kind::Danger, vt::STOP.get(lang)) } else { ui.add(egui::Button::new(RichText::new(vt::STOP.get(lang)).color(t.colors.on_accent)).fill(t.danger_fill())) };
                        if stop.clicked() {
                            act = Some(Act::StopShare);
                        }
                        // Une autre fenêtre ou un autre écran, sans arrêter le partage.
                        if picker && ui.button(vt::CHANGE_SOURCE.get(lang)).clicked() {
                            act = Some(Act::Share);
                        }
                        if mobile {
                            let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(label()));
                        }
                    });
                });
                // Ce qui part vraiment : définition, cadence, débit, encodeur.
                if let Some(text) = &stats {
                    ui.add(egui::Label::new(RichText::new(text).small().color(soft)).truncate());
                }
                ui.add_space(t.spacing.item_y);
            }
            if !joined {
                ui.vertical_centered(|ui| {
                    if crate::ui::call::success_button(ui, &t, vt::JOIN.get(lang)).clicked() {
                        act = Some(Act::Join);
                    }
                });
                return;
            }
            // Les mêmes blocs que le bandeau d'un MP : micro et caméra avec leurs menus, partage,
            // tableau de sons, « … » (sourdine, « masquer les participants sans vidéo »), raccrocher.
            self.view_controls(ui, &t, cid);
        });
        match act {
            Some(Act::Share) => self.request_share_picker(),
            Some(Act::StopShare) => self.store.video_stop_share(),
            Some(Act::Join) => self.voice_join(cid),
            None => {}
        }
    }

    /// Indicateur du panneau vocal : visible tant que caméra ou partage sont actifs.
    pub(in crate::ui) fn video_indicator(&mut self, ui: &mut egui::Ui) {
        let v = &self.store.video;
        if !v.sending() {
            return;
        }
        let t = &self.theme;
        let lang = self.lang;
        let side = Tokens::icon_side(t.typography.small);
        if v.camera {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                vicons::paint(VIcon::Camera, ui.painter(), r, t.colors.danger);
                ui.add(egui::Label::new(RichText::new(vt::CAMERA_ACTIVE.get(lang)).small().color(t.colors.danger)).truncate().selectable(false));
            });
        }
        if let Some(s) = &v.share {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
                icons::paint(Glyph::Screen, ui.painter(), r, t.colors.danger);
                ui.add(egui::Label::new(RichText::new(vf::sharing(lang, &s.name)).small().color(t.colors.danger)).truncate().selectable(false));
            });
        }
    }

    /// Une fois par image, après la zone centrale : fenêtres détachées, plein
    /// écran, fins de direct à annoncer, puis seules les tuiles dessinées
    /// gardent leur texture et reçoivent des images.
    pub(super) fn video_frame_end(&mut self, ui: &mut egui::Ui) {
        if !self.video_ui.wake_set {
            self.video_ui.wake_set = true;
            let ctx = ui.ctx().clone();
            self.store.video.sink.set_wake(std::sync::Arc::new(move || ctx.request_repaint()));
            // Les images des sources déphasées se regroupent : une passe par période de la plus rapide.
            let ctx = ui.ctx().clone();
            self.store.video.sink.set_wake_after(std::sync::Arc::new(move |d| ctx.request_repaint_after(d)));
        }
        if let Some((_, reason)) = self.store.stream.take_ended() {
            let text = match reason {
                EndReason::Full => vt::END_FULL.get(self.lang).to_string(),
                EndReason::Unauthorized => vt::END_UNAUTHORIZED.get(self.lang).to_string(),
                EndReason::RateLimited => vt::END_RATE.get(self.lang).to_string(),
                EndReason::Unavailable => vt::END_UNAVAILABLE.get(self.lang).to_string(),
                EndReason::Other(r) => vf::ended(self.lang, r),
                EndReason::UserRequested | EndReason::StreamEnded => String::new(),
            };
            if !text.is_empty() {
                self.notify(text);
            }
        }
        // Direct sans image depuis trop longtemps : abandonné (une seule fois), avis et
        // trace dans le journal ; sinon un réveil unique à la prochaine échéance.
        let now = std::time::Instant::now();
        for key in self.store.stream_give_up_overdue(now) {
            crate::sharelog::line(format_args!("direct regardé : aucune image après {} s, abandon ({key})", crate::state::stream::FIRST_PICTURE_WAIT.as_secs()));
            self.notify(vt::NO_PICTURE_NOTICE.get(self.lang).to_string());
        }
        if let Some(d) = self.store.stream_deadline(now) {
            ui.ctx().request_repaint_after(d);
        }
        self.video_pip(ui);
        self.video_popouts(ui);
        self.video_fullscreen(ui);
        self.video_ui.screens.end_frame(&self.store.video.sink);
    }

    /// Tuile incrustée : hors de la vue d'appel (aucune tuile dessinée dans la fenêtre principale,
    /// ni plein écran), un direct regardé ou une caméra flotte au coin bas-droit, déplaçable.
    /// Elle est dessinée à sa petite taille, donc `VideoSink` n'en demande qu'une basse définition ;
    /// un clic ramène à l'appel, la croix arrête de regarder. Aucun redessin de sa part : seules les
    /// images reçues réveillent l'interface.
    fn video_pip(&mut self, ui: &mut egui::Ui) {
        self.video_ui.pip_open = false;
        let Some(call) = self.store.voice.me else {
            self.video_ui.pip_dismissed.clear();
            return;
        };
        if self.video_ui.fullscreen.is_some() || self.video_ui.screens.main_busy() {
            return;
        }
        let me = self.store.me.as_ref().map(|m| m.id);
        let infos = self.store.call_tiles(call.channel_id);
        let skip = |i: &TileInfo| self.store.video.popped.contains(&i.tile) || self.video_ui.pip_dismissed.contains(&i.tile) || (matches!(i.kind, TileKind::Person { .. }) && self.video_ui.no_video.contains(&i.user_id));
        let Some(info) = pip_pick(&infos, me, self.store.video.focus.as_ref(), skip) else { return };
        let view = self.tile_view(info);
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let t = self.theme.clone();
        let lang = self.lang;
        let w = PIP_WIDTH.min((screen.width() - 2.0 * PIP_MARGIN).max(PIP_MIN));
        let size = vec2(w, w / RATIO);
        // Placée à chaque image d'après son écart au coin bas-droit : agrandir la fenêtre l'y suit.
        let offset = self.video_ui.pip_offset.unwrap_or(Vec2::splat(PIP_MARGIN));
        let at = screen.right_bottom() - offset - size;
        let mut act = None;
        let area = egui::Area::new(Id::unique("ferrocord.video-incrustee")).order(egui::Order::Foreground).current_pos(at).movable(true).constrain(true).show(&ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let mut cx = Cx { t: &t, lang, images: &self.images, sink: &self.store.video.sink, screens: &mut self.video_ui.screens, avoid: &[], compact: true };
            act = pip_ui(ui, rect, &view, &mut cx);
        });
        if area.response.dragged() {
            self.video_ui.pip_offset = Some(screen.right_bottom() - area.response.rect.right_bottom());
        }
        self.video_ui.pip_open = true;
        match act {
            Some(PipAct::Back) => {
                self.show_call(call.guild_id, call.channel_id);
                self.store.video_focus(Some(view.tile.clone()));
            }
            Some(PipAct::Close) => match &view.tile {
                Tile::Stream(key) => self.store.video_stop_watching(key),
                tile => {
                    self.video_ui.pip_dismissed.insert(tile.clone());
                }
            },
            None => {}
        }
    }

    /// Vue d'une seule tuile (plein écran, fenêtre détachée).
    fn solo_view(&mut self, tile: &Tile) -> Option<TileView> {
        let i = self.store.call_tiles(self.store.voice.me?.channel_id).into_iter().find(|i| &i.tile == tile)?;
        Some(self.tile_view(i))
    }

    fn video_fullscreen(&mut self, ui: &mut egui::Ui) {
        let view = self.video_ui.fullscreen.clone().and_then(|t| self.solo_view(&t));
        let want = view.is_some();
        if want != self.video_ui.window_full {
            self.video_ui.window_full = want;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(want));
        }
        let Some(view) = view else {
            self.video_ui.fullscreen = None;
            return;
        };
        let t = self.theme.clone();
        let lang = self.lang;
        let screen = ui.ctx().content_rect();
        let mut acts = Vec::new();
        let mut exit = ui.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::F11));
        egui::Area::new(Id::unique("video_plein_ecran")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ui.ctx(), |ui| {
            ui.painter().rect_filled(screen, 0.0, t.colors.bg0);
            ui.allocate_rect(screen, Sense::hover());
            let cross_rect = exit_rect(&t, screen);
            let mut cx = Cx { t: &t, lang, images: &self.images, sink: &self.store.video.sink, screens: &mut self.video_ui.screens, avoid: &[cross_rect], compact: false };
            if let Some(a) = tile_ui(ui, screen, &view, false, &mut cx) {
                match a {
                    // Double-clic ou bouton « plein écran » : on en sort.
                    TileAct::Fullscreen(_) => exit = true,
                    TileAct::Focus(_) | TileAct::Unfocus => {}
                    other => acts.push(other),
                }
            }
            let r = cross_rect;
            let cross = ui.put(r, egui::Button::new("").fill(t.media_veil())).on_hover_text(vt::EXIT_FULLSCREEN.get(lang));
            crate::theme::icons::paint(crate::theme::icons::Icon::Close, ui.painter(), egui::Rect::from_center_size(r.center(), Vec2::splat(r.height().min(r.width()) * 0.5)), t.on_media());
            if cross.clicked() {
                exit = true;
            }
        });
        if exit {
            self.video_ui.fullscreen = None;
        }
        self.tile_acts(acts);
    }

    /// Fenêtres détachées : une fenêtre système par tuile (viewport
    /// immédiat), « toujours au-dessus » par défaut ; la fermer rend la tuile
    /// à la vue d'appel.
    fn video_popouts(&mut self, ui: &mut egui::Ui) {
        let popped = self.store.video.popped.clone();
        for tile in popped {
            let Some(view) = self.solo_view(&tile) else {
                self.store.video_pop_in(&tile);
                continue;
            };
            let t = self.theme.clone();
            let lang = self.lang;
            let on_top = !self.video_ui.not_on_top.contains(&tile);
            let level = if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            let builder = egui::ViewportBuilder::default().with_title(view.name.clone()).with_inner_size([480.0, 270.0]).with_min_inner_size([160.0, 90.0]).with_window_level(level);
            let vid = egui::ViewportId::from_hash_of(("video_detachee", &tile));
            let images = &self.images;
            let sink = &self.store.video.sink;
            let screens = &mut self.video_ui.screens;
            let (closed, toggle_top, acts) = ui.ctx().show_viewport_immediate(vid, builder, |ui, _class| {
                let mut toggle = false;
                let mut acts = Vec::new();
                egui::CentralPanel::default().frame(egui::Frame::new().fill(t.colors.bg0)).show(ui, |ui| {
                    let area = ui.max_rect();
                    let r = pin_rect(&t, area);
                    let side = r.width();
                    let mut cx = Cx { t: &t, lang, images, sink, screens, avoid: &[r], compact: false };
                    acts.extend(tile_ui(ui, area, &view, false, &mut cx));
                    let resp = ui.interact(r, ui.scope_id().with("au_dessus"), Sense::click());
                    ui.painter().rect_filled(r, t.r_row(), if on_top { t.colors.accent } else { t.media_veil() });
                    icons::paint(Glyph::Pin, ui.painter(), r.shrink(side * 0.2), if on_top { t.colors.on_accent } else { t.on_media() });
                    toggle = resp.on_hover_text(vt::ON_TOP.get(lang)).clicked();
                });
                (ui.input(|i| i.viewport().close_requested()), toggle, acts)
            });
            if toggle_top && !self.video_ui.not_on_top.remove(&tile) {
                self.video_ui.not_on_top.insert(tile.clone());
            }
            let acts: Vec<TileAct> = acts.into_iter().filter(|a| matches!(a, TileAct::StopWatching(_) | TileAct::Volume { .. } | TileAct::LocalMute(..))).collect();
            self.tile_acts(acts);
            if closed {
                self.video_ui.not_on_top.remove(&tile);
                self.store.video_pop_in(&tile);
            }
        }
    }

    /// « Partager l'écran » : ouvre le sélecteur de partage (lot M3) quand il
    /// est relié, sinon garde la demande.
    /// Le sélecteur de source est branché : « Partager » peut être proposé.
    pub(in crate::ui) fn share_picker_ready(&self) -> bool {
        self.video_ui.picker_linked
    }

    pub fn request_share_picker(&mut self) {
        if self.video_ui.picker_linked {
            self.open_share_picker(crate::state::share::ShareTab::default());
        } else {
            self.video_ui.picker_requested = true;
        }
    }

    /// Demande en attente, rendue une fois (lue par le sélecteur du lot M3).
    pub fn take_share_picker_request(&mut self) -> bool {
        std::mem::take(&mut self.video_ui.picker_requested)
    }

    /// Le sélecteur de partage est relié : « Partager l'écran » apparaît.
    pub fn enable_share_picker(&mut self) {
        self.video_ui.picker_linked = true;
    }

    /// Démarre un partage choisi dans le sélecteur (lot M3).
    pub fn start_share(&mut self, source_id: &str, name: &str, quality: Quality, audio: bool) -> bool {
        self.store.video_start_share(source_id, name, quality, audio)
    }

    /// File d'images des tuiles (câblage M5, aperçu).
    pub fn video_sink(&self) -> VideoSink {
        self.store.video.sink.clone()
    }

    /// Met une tuile en avant (aperçu, tests).
    pub fn focus_tile(&mut self, tile: Option<Tile>) {
        self.store.video_focus(tile);
    }

    /// Ouvre un salon vocal ou un appel avec la vue d'appel (aperçu, tests).
    pub fn show_call(&mut self, guild: Option<u64>, channel: u64) {
        self.store.guild = guild;
        self.open_channel(channel);
        self.video_ui.chat_open.remove(&channel);
        // Appel d'un MP : en plein cadre (sinon c'est un bandeau au-dessus de la conversation).
        if guild.is_none() {
            self.calls_ui.band.wide = Some(channel);
        }
    }

    /// Ouvre un salon vocal avec sa discussion à côté de l'appel (aperçu, tests).
    pub fn show_call_chat(&mut self, guild: Option<u64>, channel: u64) {
        self.show_call(guild, channel);
        self.video_ui.chat_open.insert(channel);
    }

    /// Met une tuile en plein écran (tests).
    #[cfg(test)]
    pub(super) fn set_fullscreen(&mut self, tile: Option<Tile>) {
        self.video_ui.fullscreen = tile;
    }

    /// Nombre de textures vidéo vivantes (tests).
    #[cfg(test)]
    pub(super) fn video_textures(&self) -> usize {
        self.video_ui.screens.textures()
    }
}

/// Ligne « Envoyé : 3840×2160, 60 images/s, 17,2 Mb/s, … » du bandeau de partage.
pub(in crate::ui) fn share_stats_text(lang: crate::i18n::Lang, st: &crate::state::video_link::SendStats) -> String {
    let sep = if lang == crate::i18n::Lang::Fr { ',' } else { '.' };
    let rate = format!("{}{sep}{}", st.kbps / 1000, st.kbps % 1000 / 100);
    let kind = if st.software { vt::ENC_SOFT.get(lang) } else { vt::ENC_HARD.get(lang) };
    let encoder = if st.encoder.is_empty() { kind.to_string() } else { format!("{kind} ({})", st.encoder) };
    let mut text = vf::share_stats(lang, st.width, st.height, st.fps, rate, st.codec, encoder);
    if st.network_loss > 0 {
        text.push_str(", ");
        text.push_str(&vf::share_network_loss(lang, st.network_loss));
    }
    if st.reduced {
        text.push_str(", ");
        text.push_str(vt::SHARE_REDUCED.get(lang));
    }
    if st.lost > 0 {
        text.push_str(", ");
        text.push_str(&vf::share_lost(lang, st.lost));
    }
    text
}

#[cfg(test)]
mod stats_tests {
    use super::share_stats_text;
    use crate::i18n::Lang;
    use crate::state::video_link::SendStats;

    #[test]
    fn share_stats_line_says_what_is_really_sent() {
        let st = SendStats { width: 3840, height: 2160, fps: 58, kbps: 17_260, software: false, codec: "H264", encoder: "NVIDIA H.264 Encoder MFT", lost: 0, network_loss: 0, reduced: false };
        assert_eq!(share_stats_text(Lang::Fr, &st), "Envoyé\u{a0}: 3840×2160, 58 images/s, 17,2 Mb/s, H264, encodeur de la carte graphique (NVIDIA H.264 Encoder MFT)");
        let st = SendStats { width: 1280, height: 720, fps: 30, kbps: 950, software: true, codec: "VP8", encoder: "", lost: 4, network_loss: 12, reduced: true };
        assert_eq!(share_stats_text(Lang::En, &st), "Sending: 1280×720, 30 fps, 0.9 Mbps, VP8, software encoder (slow), 12% of packets lost on the viewers' side, bitrate reduced (network), 4 frames dropped (sending is behind)");
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use crate::state::stream::{stream_key, StreamEvent};
    use crate::state::voice::{Secret, VoiceEvent, VoiceState};
    use crate::state::Event;
    use crate::ui::tests::frame;

    const ME: u64 = 1;
    const ALICE: u64 = 77;
    const DM: u64 = 50;

    /// Moi et Alice, qui est en direct, dans l'appel du MP ; je regarde son direct.
    fn watching() -> (App, String) {
        let mut app = crate::ui::keys::tests::app();
        let st = |user_id, stream| VoiceState { user_id, guild_id: None, channel_id: DM, self_stream: stream, ..Default::default() };
        app.store.apply(Event::Voice(VoiceEvent::States(vec![st(ALICE, true)])));
        app.store.voice_join_call(DM);
        app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: Some(st(ME, false)), session_id: Some("session".into()) }));
        app.store.take_commands();
        let key = stream_key(None, DM, ALICE);
        assert!(app.store.video_watch(&key));
        (app, key)
    }

    /// Une image peinte contient-elle ce texte ? (message d'état de la tuile)
    fn painted(app: &mut App, text: &str) -> bool {
        fn has(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text() == text,
                egui::Shape::Vec(v) => v.iter().any(|s| has(s, text)),
                _ => false,
            }
        }
        frame(app, Vec::new()).shapes.iter().any(|s| has(&s.shape, text))
    }

    /// Une image reçue pour le direct, téléversée (deux envois : le tampon tourne).
    fn with_image(app: &mut App, key: &str) {
        app.show_call(None, DM);
        frame(app, Vec::new());
        let sink = app.video_sink();
        sink.push(Tile::Stream(key.to_string()), &crate::state::video::test_pattern(64, 36, 1, 7));
        frame(app, Vec::new());
        sink.push(Tile::Stream(key.to_string()), &crate::state::video::test_pattern(64, 36, 2, 7));
        frame(app, Vec::new());
        assert_eq!(app.video_textures(), 1, "l'image est téléversée");
    }

    fn create(app: &mut App, key: &str, paused: bool) {
        app.store.apply(Event::Stream(StreamEvent::Create { key: key.into(), rtc_server_id: Some(77), rtc_channel_id: Some(78), region: None, viewers: vec![], paused }));
    }

    #[test]
    fn a_watched_stream_with_an_image_still_says_paused_or_connecting() {
        let lang = crate::i18n::language();
        let (paused, connecting) = (vt::PAUSED.get(lang), vt::CONNECTING.get(lang));
        // En pause, avec une image : le message est peint par-dessus.
        let (mut app, key) = watching();
        create(&mut app, &key, true);
        with_image(&mut app, &key);
        assert!(painted(&mut app, paused), "« en pause » par-dessus l'image");
        // Connexion en cours, avec une image.
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        app.store.apply(Event::Stream(StreamEvent::Server { key: key.clone(), endpoint: Some("d.example.invalid".into()), token: Secret::new("jeton-direct".into()) }));
        with_image(&mut app, &key);
        assert!(painted(&mut app, connecting), "« connexion » par-dessus l'image");
        assert!(!painted(&mut app, paused));
        // Connecté et sans pause : ni l'un ni l'autre.
        app.store.apply(Event::Stream(StreamEvent::Connected { key: key.clone() }));
        assert!(!painted(&mut app, connecting) && !painted(&mut app, paused));
        // Échec rangé : ce n'est plus une connexion en cours.
        app.store.apply(Event::Stream(StreamEvent::Failed { key, why: "refusé".into() }));
        assert!(!painted(&mut app, connecting));
    }

    /// Deux images reçues pour le direct, sans passer par la vue d'appel.
    fn feed(app: &mut App, key: &str) {
        let sink = app.video_sink();
        for step in 1..=2 {
            frame(app, Vec::new());
            sink.push(Tile::Stream(key.to_string()), &crate::state::video::test_pattern(64, 36, step, 7));
        }
        frame(app, Vec::new());
        frame(app, Vec::new());
    }

    /// Hors de la vue d'appel, le direct regardé flotte à sa petite taille : une basse définition
    /// est demandée, plus petite que celle de la vue d'appel, où la tuile incrustée disparaît.
    #[test]
    fn a_watched_stream_floats_small_outside_the_call_view() {
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        let tile = Tile::Stream(key.clone());
        assert!(app.video_ui.pip_open, "tuile incrustée");
        assert_eq!(app.video_textures(), 1, "image téléversée");
        let small = app.store.video.sink.wanted_quality(&tile);
        assert_eq!(small, (320, 180), "tuile de 320 × 180 points : la plus basse définition");
        app.show_call(None, DM);
        feed(&mut app, &key);
        assert!(!app.video_ui.pip_open, "la vue d'appel reprend la tuile");
        let big = app.store.video.sink.wanted_quality(&tile);
        assert!(big.0 * big.1 > small.0 * small.1, "{big:?} contre {small:?}");
    }

    /// La croix arrête de regarder ; sans direct regardé ni caméra, aucune tuile ne flotte.
    #[test]
    fn the_floating_tile_cross_stops_watching() {
        let lang = crate::i18n::language();
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        assert!(app.video_ui.pip_open);
        crate::ui::tests::click(&mut app, vt::STOP_WATCHING.get(lang));
        assert!(!app.store.video.watching(&key), "plus regardé");
        frame(&mut app, Vec::new());
        assert!(!app.video_ui.pip_open, "plus de tuile");
        assert_eq!(app.store.video.sink.wanted_quality(&Tile::Stream(key)), (0, 0));
    }

    /// Un clic sur la tuile flottante ramène à l'appel, direct en avant.
    #[test]
    fn clicking_the_floating_tile_goes_back_to_the_call() {
        let lang = crate::i18n::language();
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        assert!(app.video_ui.pip_open);
        crate::ui::tests::click(&mut app, vt::SHOW_CALL.get(lang));
        frame(&mut app, Vec::new());
        assert!(!app.video_ui.pip_open, "retour à l'appel");
        assert_eq!(app.store.video.focus, Some(Tile::Stream(key)));
    }

    /// Le retour à l'appel ferme la discussion de l'appel (zone étroite : elle remplaçait la vue).
    #[test]
    fn going_back_to_the_call_closes_its_chat() {
        let lang = crate::i18n::language();
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        app.video_ui.chat_open.insert(DM);
        crate::ui::tests::click(&mut app, vt::SHOW_CALL.get(lang));
        assert!(!app.video_ui.chat_open.contains(&DM));
    }

    /// Rectangle de la tuile flottante après une image dans une fenêtre de `size`.
    fn pip_rect(app: &mut App, size: egui::Vec2) -> Rect {
        crate::ui::tests::frame_with(app, |raw| raw.screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, size)));
        app.ctx.memory(|m| m.area_rect(Id::unique("ferrocord.video-incrustee"))).expect("tuile flottante")
    }

    /// La tuile reste à `PIP_MARGIN` du coin bas-droit quand la fenêtre change de taille.
    #[test]
    fn the_floating_tile_follows_the_corner_when_the_window_resizes() {
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        for size in [vec2(1100.0, 720.0), vec2(1400.0, 900.0), vec2(900.0, 600.0)] {
            // Deux images : la position est celle de la dernière taille.
            pip_rect(&mut app, size);
            let r = pip_rect(&mut app, size);
            assert!((size.x - r.right() - PIP_MARGIN).abs() < 0.5 && (size.y - r.bottom() - PIP_MARGIN).abs() < 0.5, "{size:?} : {r:?}");
        }
    }

    /// Sous une page opaque, aucune tuile ne flotte (et la vidéo n'est plus demandée).
    #[test]
    fn no_floating_tile_under_an_opaque_page() {
        let (mut app, key) = watching();
        create(&mut app, &key, false);
        feed(&mut app, &key);
        assert!(app.video_ui.pip_open);
        assert!(app.open_settings("compte"));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.video_ui.pip_open && std::time::Instant::now() < end {
            frame(&mut app, Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!app.video_ui.pip_open, "page opaque : pas de tuile");
        assert_eq!(app.store.video.sink.wanted_quality(&Tile::Stream(key)), (0, 0));
    }

    /// La bulle du badge liste les spectateurs déjà connus (voix du salon), sans requête.
    #[test]
    fn the_viewers_badge_lists_the_known_viewers_without_a_request() {
        let (mut app, key) = watching();
        app.store.apply(Event::Stream(StreamEvent::Create { key: key.clone(), rtc_server_id: None, rtc_channel_id: None, region: None, viewers: vec![ME, ALICE, 4040], paused: false }));
        app.store.take_commands();
        let views = app.tile_views(DM);
        let v = views.iter().find(|v| v.tile == Tile::Stream(key.clone())).expect("tuile du direct");
        assert_eq!((v.viewers, v.viewer_names.len()), (3, 3));
        assert!(v.viewer_names.iter().all(|n| !n.is_empty()));
        assert!(app.store.take_commands().is_empty(), "aucune requête");
        let many: Vec<String> = (1..=12).map(|i| format!("n{i}")).collect();
        let lang = crate::i18n::language();
        assert_eq!(tiles::viewers_tip(&many[..2], 2, lang), "n1\nn2");
        assert_eq!(tiles::viewers_tip(&many, 15, lang), format!("{}\n{}", many.join("\n"), vf::viewers_more(lang, 3)));
    }

    #[test]
    fn the_floating_tile_prefers_the_focus_then_a_stream_then_a_camera_of_someone_else() {
        let info = |tile: Tile, user_id, kind| TileInfo { tile, user_id, kind };
        let cam = |u| info(Tile::Camera(u), u, TileKind::Person { camera: true });
        let stream = info(Tile::Stream("call:1:9".into()), 9, TileKind::Stream { watching: true, mine: false });
        let infos = vec![info(Tile::Camera(1), 1, TileKind::Person { camera: true }), cam(2), info(Tile::Camera(3), 3, TileKind::Person { camera: false }), stream.clone()];
        let none = |_: &TileInfo| false;
        assert_eq!(pip_pick(&infos, Some(1), None, none).map(|i| i.tile), Some(stream.tile.clone()), "un direct d'abord, jamais ma caméra");
        assert_eq!(pip_pick(&infos, Some(1), Some(&Tile::Camera(2)), none).map(|i| i.tile), Some(Tile::Camera(2)), "la tuile en avant");
        assert_eq!(pip_pick(&infos, Some(1), Some(&Tile::Camera(3)), none).map(|i| i.tile), Some(stream.tile.clone()), "la tuile en avant sans vidéo ne compte pas");
        assert_eq!(pip_pick(&infos, Some(1), None, |i| i.tile == stream.tile).map(|i| i.tile), Some(Tile::Camera(2)), "direct écarté : la caméra");
        assert_eq!(pip_pick(&infos, Some(1), None, |i| i.user_id != 3), None, "rien à montrer");
        let mine = info(Tile::Stream("call:1:1".into()), 1, TileKind::Stream { watching: true, mine: true });
        assert_eq!(pip_pick(&[mine], Some(1), None, none), None, "mon propre direct n'est pas incrusté");
    }

    /// Position des surimpressions d'une tuile mise en avant, au survol.
    fn overlay_spots(preset: crate::theme::Preset) -> (Rect, Rect, Vec<egui::Pos2>) {
        let lang = crate::i18n::language();
        let (mut app, key) = watching();
        app.look.edited = preset.tokens();
        create(&mut app, &key, false);
        with_image(&mut app, &key);
        app.focus_tile(Some(Tile::Stream(key.clone())));
        for _ in 0..3 {
            frame(&mut app, Vec::new());
        }
        let name = vf::screen_of(lang, "");
        let tile = crate::ui::tests::find(&frame(&mut app, Vec::new()), name.trim()).expect("la tuile");
        frame(&mut app, vec![egui::Event::PointerMoved(tile.center())]);
        let out = frame(&mut app, Vec::new());
        let button = crate::ui::tests::find(&out, vt::FULLSCREEN.get(lang)).expect("bouton plein écran");
        fn texts(shape: &egui::Shape, want: &str, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == want => out.push(t.pos),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, want, out)),
                _ => {}
            }
        }
        let mut lives = Vec::new();
        out.shapes.iter().for_each(|s| texts(&s.shape, vt::LIVE.get(lang), &mut lives));
        lives.retain(|p| tile.contains(*p));
        (tile, button, lives)
    }

    #[test]
    fn calque_preset_puts_live_top_right_and_buttons_bottom_right() {
        let (tile, button, lives) = overlay_spots(crate::theme::Preset::Sombre);
        assert!(button.bottom() > tile.center().y, "boutons en bas : {button:?} dans {tile:?}");
        assert!((tile.right() - button.right() - 12.0).abs() < 0.5, "à 12 du bord droit");
        assert_eq!(lives.len(), 1);
        assert!(lives[0].x > tile.center().x + tile.width() / 4.0 && lives[0].y < tile.top() + tile.height() / 4.0, "pastille en haut à droite");
    }

    #[test]
    fn other_presets_keep_live_top_left_and_buttons_on_top() {
        let (tile, button, lives) = overlay_spots(crate::theme::Preset::Rouille);
        assert!(button.bottom() < tile.center().y, "{button:?} dans {tile:?}");
        assert_eq!(lives.len(), 1);
        assert!(lives[0].x < tile.center().x - tile.width() / 4.0 && lives[0].y < tile.top() + tile.height() / 4.0);
    }

    /// Les commandes ne s'effacent qu'après une pause, et le focus les garde.
    #[test]
    fn controls_fade_only_after_a_pause_and_keep_the_focus() {
        assert!(controls_shown(10.0, 10.0, false));
        assert!(controls_shown(10.0, 10.0 + IDLE_HIDE - 0.01, false));
        assert!(!controls_shown(10.0, 10.0 + IDLE_HIDE, false));
        assert!(controls_shown(10.0, 1000.0, true), "le clavier garde les commandes visibles");
        assert_eq!(controls_remaining(10.0, 11.0), IDLE_HIDE - 1.0);
        assert_eq!(controls_remaining(10.0, 100.0), 0.0);
    }

    /// Vue d'appel : la rangée est celle du bandeau d'un MP, sans bouton de sourdine ; la sourdine
    /// est dans « … », avec « Masquer les participants sans vidéo » et sans « Agrandir ».
    #[test]
    fn the_call_view_bar_is_the_band_row_with_deafen_in_more() {
        use crate::i18n::table::calls::t as tx;
        use crate::i18n::table::voice::t as voice;
        use crate::ui::tests::{click, find};
        let lang = crate::i18n::language();
        for preset in [crate::theme::Preset::Sombre, crate::theme::Preset::Rouille] {
            let (mut app, _) = watching();
            app.set_theme(preset.tokens());
            app.show_call(None, DM);
            for _ in 0..4 {
                frame(&mut app, Vec::new());
            }
            let out = frame(&mut app, Vec::new());
            for want in [tx::CAMERA_MENU, tx::MORE, tx::SOUNDBOARD] {
                assert!(find(&out, want.get(lang)).is_some(), "{} : « {} » dans la rangée", preset.key(), want.get(lang));
            }
            // Le panneau utilisateur a son propre bouton de sourdine : on compte ceux de la rangée de la barre.
            let nodes = |out: &egui::FullOutput, label: &str| -> Vec<Rect> {
                let Some(u) = out.platform_output.accesskit_update.as_ref() else { return Vec::new() };
                u.nodes.iter().filter(|(_, n)| n.label().is_some_and(|l| l.contains(label))).filter_map(|(_, n)| n.bounds()).map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))).collect()
            };
            let more = find(&out, tx::MORE.get(lang)).expect("« … »");
            let deafen = voice::DEAFEN.get(lang);
            let before = nodes(&out, deafen).len();
            assert!(nodes(&out, deafen).iter().all(|r| (r.center().y - more.center().y).abs() > 1.0), "{} : pas de bouton de sourdine dans la rangée", preset.key());
            click(&mut app, tx::MORE.get(lang));
            let out = frame(&mut app, Vec::new());
            assert!(nodes(&out, deafen).len() > before, "{} : sourdine dans « … »", preset.key());
            assert!(find(&out, vt::HIDE_IDLE.get(lang)).is_some(), "{} : « masquer » dans « … »", preset.key());
            assert!(find(&out, vt::EXPAND.get(lang)).is_none(), "{} : pas d'« Agrandir » dans la vue d'appel", preset.key());
        }
    }

    /// Après un geste, un seul réveil est programmé pour l'échéance (jamais un redessin continu) ;
    /// une fois les commandes effacées, plus rien n'est demandé.
    #[test]
    fn the_call_view_asks_for_one_wake_then_rests() {
        use crate::ui::tests::frame_with;
        let (mut app, _) = watching();
        app.set_theme(crate::theme::Preset::Sombre.tokens());
        app.show_call(None, DM);
        let at = |app: &mut App, time: f64, events: Vec<egui::Event>| {
            let out = frame_with(app, |raw| {
                raw.time = Some(time);
                raw.events = events;
            });
            out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX)
        };
        let moved = || vec![egui::Event::PointerMoved(pos2(500.0, 400.0))];
        for (time, events) in [(1.0, moved()), (1.1, Vec::new()), (1.5, Vec::new()), (2.0, Vec::new())] {
            at(&mut app, time, events);
        }
        let wake = at(&mut app, 2.5, Vec::new());
        assert!(wake > std::time::Duration::from_millis(300) && wake <= std::time::Duration::from_secs_f64(IDLE_HIDE), "un réveil à l'échéance, pas de redessin continu : {wake:?}");
        // Bien après l'échéance : commandes effacées, rien n'est demandé.
        for time in [6.0, 6.3, 6.6, 7.0] {
            at(&mut app, time, Vec::new());
        }
        let rest = at(&mut app, 7.5, Vec::new());
        assert!(rest >= std::time::Duration::from_secs(1), "au repos : {rest:?}");
    }

    /// « Discussion » et « Réduire » : boutons-icônes nommés dans les calqués, sans texte peint.
    #[test]
    fn calque_head_buttons_are_named_icons() {
        use crate::ui::tests::find;
        let lang = crate::i18n::language();
        let (mut app, _) = watching();
        app.set_theme(crate::theme::Preset::Sombre.tokens());
        app.show_call(None, DM);
        for _ in 0..4 {
            frame(&mut app, Vec::new());
        }
        let out = frame(&mut app, Vec::new());
        assert!(find(&out, vt::SHRINK.get(lang)).is_some(), "bouton nommé");
        assert!(!painted(&mut app, vt::SHRINK.get(lang)), "aucun texte peint : une icône");
    }

    /// Participants sans vidéo masqués ; vidéo d'une personne coupée : sa tuile reste, sans caméra.
    #[test]
    fn hiding_idle_people_and_stopping_a_video_change_the_tiles() {
        use crate::state::voice::{VoiceEvent, VoiceState};
        let (mut app, _) = watching();
        let all = app.tile_views(DM);
        assert!(all.iter().any(|v| !v.has_video()) && all.iter().any(TileView::has_video));
        app.video_ui.toggle_hide_idle(DM);
        let shown = app.tile_views(DM);
        assert!(!shown.is_empty() && shown.iter().all(TileView::has_video) && shown.len() < all.len());
        app.video_ui.toggle_hide_idle(DM);
        assert_eq!(app.tile_views(DM).len(), all.len());
        // Un direct que je ne regarde pas encore reste affiché quand la case est cochée.
        let key = stream_key(None, DM, ALICE);
        app.store.video_stop_watching(&key);
        let unwatched = |app: &App| app.tile_views(DM).into_iter().any(|v| matches!(v.kind, TileKind::Stream { watching: false, .. }));
        assert!(unwatched(&app), "tuile « Regarder »");
        app.video_ui.toggle_hide_idle(DM);
        assert!(unwatched(&app), "un direct non regardé reste affiché");
        assert!(app.call_has_video(DM), "le direct compte comme une vidéo");
        app.video_ui.toggle_hide_idle(DM);
        assert!(app.store.video_watch(&key));
        // Alice allume sa caméra ; je ne reçois plus sa vidéo.
        let cam = VoiceState { user_id: ALICE, guild_id: None, channel_id: DM, self_video: true, ..Default::default() };
        app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ALICE, state: Some(cam), session_id: None }));
        let camera = |app: &App| app.tile_views(DM).into_iter().find(|v| v.tile == Tile::Camera(ALICE)).expect("tuile de sa caméra");
        assert!(camera(&app).has_video());
        assert_eq!(camera(&app).video_toggle, Some((ALICE, false)));
        app.tile_acts(vec![TileAct::VideoOff(ALICE, true)]);
        assert!(!camera(&app).has_video(), "plus de vidéo : aucune image demandée");
        assert_eq!(camera(&app).video_toggle, Some((ALICE, true)));
        // Masquer les sans-vidéo : la tuile reste, avec le menu qui rétablit la vidéo.
        app.video_ui.toggle_hide_idle(DM);
        assert_eq!(camera(&app).video_toggle, Some((ALICE, true)), "tuile gardée pour pouvoir la rétablir");
        app.video_ui.toggle_hide_idle(DM);
        app.tile_acts(vec![TileAct::VideoOff(ALICE, false)]);
        assert!(camera(&app).has_video());
    }

    /// Scène noire dans les calqués, Clair compris ; celle d'avant ailleurs.
    #[test]
    fn the_stage_is_black_in_traced_presets() {
        let big_fill = |out: &egui::FullOutput, color: Color32| {
            fn has(s: &egui::Shape, color: Color32) -> bool {
                match s {
                    egui::Shape::Rect(r) => r.fill == color && r.rect.width() > 500.0 && r.rect.height() > 300.0,
                    egui::Shape::Vec(v) => v.iter().any(|s| has(s, color)),
                    _ => false,
                }
            }
            out.shapes.iter().any(|c| has(&c.shape, color))
        };
        for preset in [crate::theme::Preset::Clair, crate::theme::Preset::Sombre, crate::theme::Preset::Rouille] {
            let (mut app, _) = watching();
            app.set_theme(preset.tokens());
            app.show_call(None, DM);
            frame(&mut app, Vec::new());
            let out = frame(&mut app, Vec::new());
            assert!(big_fill(&out, app.theme.call_stage_bg()), "{} : fond de scène", preset.key());
        }
    }
}
