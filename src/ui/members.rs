//! Liste des membres, à droite de la discussion : groupes (rôles affichés à
//! part, en ligne, hors ligne) avec leur compteur, puis une ligne par membre
//! (avatar, pastille de statut, nom coloré par son rôle le plus haut,
//! activité). Pour un MP de groupe : ses destinataires.
//!
//! Liste virtualisée (règle 1.3.2) : positions tirées de `vlist::Geometry`,
//! refaites seulement quand la forme de la liste change ; seules les lignes
//! visibles sont dessinées. Les lignes visibles décident des plages souscrites
//! (`Store::want_members`) et de ce qui réveille l'interface (`ListWatch`).

use super::{
    util::{paint_avatar, pixel_square},
    vlist::Geometry,
    App,
};
use crate::images::Images;
use crate::i18n::{f, t as tx, Lang};
use crate::state::members::{ListMember, MemberList, MemberStatus, Row};
use crate::state::people::Status;
use crate::state::model::{Avatar, User};
use crate::theme::{icons::Icon, MembersPanel, Tokens, MEMBERS_WIDTH};
use eframe::egui::{self, Color32, Rect, RichText, Sense, TextStyle, TextWrapMode, WidgetText};
use std::ops::Range;

/// Écart entre deux lignes de membre : le fond de survol ne le couvre pas.
const ROW_GAP: f32 = 2.0;
/// Part du fond qui couvre une ligne hors ligne (elle garde 30 % d'opacité).
const OFFLINE_VEIL: f32 = 0.7;

/// Quelle liste le salon ouvert peut montrer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Guild { guild: u64, channel: u64 },
    Group { channel: u64 },
}

/// Ce qui détermine les positions des lignes : liste, forme, hauteurs.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    list: (u64, String),
    shape: u64,
    len: u32,
    /// Pas d'une ligne sans sous-texte, d'une ligne avec, et hauteur d'un titre de groupe.
    heights: (f32, f32, f32),
}

/// Géométrie de la liste affichée, gardée d'une image à l'autre.
#[derive(Default)]
pub(super) struct MembersView {
    geometry: Geometry,
    key: Option<Key>,
    /// Version de la liste pour laquelle les lignes à sous-texte ont été relevées.
    rev: u64,
    /// Lignes à sous-texte au pas haut, en ordre croissant.
    tall: Vec<u32>,
}

impl MembersView {
    /// Positions refaites seulement si la liste, sa forme ou les hauteurs changent. Quand le pas d'une
    /// ligne à sous-texte diffère de l'autre, la version `rev` de la liste en décide aussi : `lined` (appelée
    /// alors seulement) donne les lignes à sous-texte, et seules celles qui changent de pas sont refaites.
    fn sync(&mut self, key: Key, rev: u64, is_header: impl Fn(u32) -> bool, lined: impl FnOnce() -> Vec<u32>) {
        let (row, tall, header) = key.heights;
        let same_key = self.key.as_ref() == Some(&key);
        if same_key && (row == tall || self.rev == rev) {
            return;
        }
        let now = if row == tall { Vec::new() } else { lined() };
        if same_key {
            // Même forme, autre version : les lignes qui gagnent ou perdent leur sous-texte.
            let gained = now.iter().filter(|i| self.tall.binary_search(i).is_err()).map(|&i| (i as usize, tall));
            let lost = self.tall.iter().filter(|i| now.binary_search(i).is_err()).map(|&i| (i as usize, row));
            let changes: Vec<(usize, f32)> = gained.chain(lost).collect();
            self.geometry.set_heights(&changes);
        } else {
            let ids: Vec<u64> = (0..u64::from(key.len)).collect();
            let mut heights: Vec<f32> = (0..key.len).map(|i| if is_header(i) { header } else { row }).collect();
            for &i in &now {
                if let Some(h) = heights.get_mut(i as usize).filter(|_| !is_header(i)) {
                    *h = tall;
                }
            }
            self.geometry.set(ids, heights);
            self.key = Some(key);
        }
        self.tall = now;
        self.rev = rev;
    }

    /// Lignes qui coupent `[from, to)`.
    fn visible(&self, from: f32, to: f32) -> Range<u32> {
        let r = self.geometry.range(from, to);
        let c = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        c(r.start)..c(r.end)
    }
}

/// Ligne de membre à dessiner (liste de serveur ou destinataire d'un groupe).
struct Line<'a> {
    user_id: u64,
    name: &'a str,
    avatar: &'a Avatar,
    /// `None` : statut inconnu (MP de groupe), pas de pastille.
    status: Option<MemberStatus>,
    color: u32,
    /// Rôles du membre (lot P : dégradé du rôle le plus haut).
    roles: &'a [u64],
    line: Option<&'a str>,
    bot: bool,
}

impl<'a> From<&'a ListMember> for Line<'a> {
    fn from(m: &'a ListMember) -> Self {
        Line { user_id: m.user_id, name: &m.name, avatar: &m.avatar, status: Some(m.status), color: m.color, roles: &m.roles, line: m.line.as_deref(), bot: m.bot }
    }
}

impl<'a> From<&'a User> for Line<'a> {
    fn from(u: &'a User) -> Self {
        Line { user_id: u.id, name: &u.name, avatar: &u.avatar, status: None, color: 0, roles: &[], line: None, bot: false }
    }
}

impl App {
    fn members_target(&self) -> Option<Target> {
        // MP à deux : son panneau est le profil du correspondant (`dm_profile.rs`).
        if self.dm_profile_user().is_some() {
            return None;
        }
        match (self.store.guild, self.store.channel) {
            (Some(guild), Some(channel)) => Some(Target::Guild { guild, channel }),
            // Groupe connu des relations : son panneau (`ui/groups.rs`) est le seul, avec la gestion du groupe.
            (None, Some(channel)) if self.store.members.recipients(channel).is_some() && !self.is_group(channel) => Some(Target::Group { channel }),
            _ => None,
        }
    }

    /// Bouton de l'en-tête de la discussion : affiche ou masque la liste
    /// (le même réglage que le panneau Apparence).
    pub(super) fn members_toggle(&mut self, ui: &mut egui::Ui) {
        let group = self.store.guild.is_none() && self.store.channel.is_some_and(|c| self.is_group(c));
        if self.members_target().is_none() && !group {
            return;
        }
        let shown = self.theme.members_shown();
        let tip = if shown { tx::MEMBERS_HIDE_TIP } else { tx::MEMBERS_SHOW_TIP }.get(self.lang);
        if super::chat_head::head_icon_drawn(ui, &self.theme, Icon::Members, tip, shown).clicked() {
            self.look.edited.layout.members = if shown { MembersPanel::Hidden } else { MembersPanel::Shown };
        }
    }

    /// Le salon ouvert a une liste de membres (disposition mobile, phase 7).
    pub(super) fn has_member_list(&self) -> bool {
        self.members_target().is_some() || (self.store.guild.is_none() && self.store.channel.is_some_and(|c| self.is_group(c)))
    }

    /// Clic sur un membre : carte de profil (`ui/profile.rs`), à côté du pointeur.
    pub(super) fn open_member_profile(&mut self, user_id: u64, guild_id: Option<u64>) {
        let at = self.ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default();
        self.open_profile(user_id, guild_id, at);
    }

    /// Panneau de droite, à appeler avant la zone centrale. Masqué, hors
    /// d'un salon, ou pour un MP à deux : rien n'est dessiné ni souscrit.
    pub(super) fn members_ui(&mut self, ui: &mut egui::Ui) {
        let watch = self.store.members.watch();
        // Fenêtre étroite : la liste s'efface sans que le réglage change (`layout.rs`).
        let desk = !self.mobile_active();
        let target = self.members_target().filter(|_| self.theme.members_shown() && !(desk && self.place.fit.members_hidden));
        let Some(target) = target else {
            watch.show(None);
            self.store.want_members(false, None);
            return;
        };
        let t = &self.theme;
        let frame = egui::Frame::new().fill(t.members_bg()).inner_margin(t.channels_margin());
        // Dans les calqués, le thème trace son propre filet : celui d'egui s'y ajouterait.
        let own_line = t.members_border(egui::Rect::ZERO).is_some();
        let mut clicked = None;
        let mut seen = None;
        let App { store, images, theme, member_view, lang, look, .. } = self;
        // Comme la colonne des salons : largeur imposée une image quand le
        // réglage change, sinon redimensionnable à la souris et retenue.
        let width = theme.layout.members_width;
        let mut panel = egui::Panel::right("members").frame(frame).show_separator_line(!own_line);
        panel = if !desk {
            panel.exact_size(width).resizable(false)
        } else if look.members_shown != width {
            look.members_shown = width;
            panel.exact_size(width)
        } else {
            panel.default_size(width).size_range(MEMBERS_WIDTH.min..=MEMBERS_WIDTH.max)
        };
        let handle = ui.scope_id().with("members").with("__resize");
        let shown = panel.show(ui, |ui| {
            super::look::backdrop(ui, super::look::Zone::Side);
            super::zones::mark(ui, super::zones::Zone::Members, *lang);
            // Préréglages calqués seulement : les autres gardent leur rendu d'avant.
            if theme.calque() {
                hold_width(ui);
            }
            let t = &*theme;
            // Pas de 44 : la ligne de 42 et 2 d'écart ; dans les préréglages calqués, 42 sans sous-texte.
            let heights = (t.member_pitch(false, ROW_GAP), t.member_pitch(true, ROW_GAP), t.spacing.member_header);
            match target {
                Target::Guild { guild, channel } => {
                    if store.members.unavailable {
                        return note(ui, t, tx::MEMBERS_BOT.get(*lang));
                    }
                    let Some(list) = store.members.list_for(guild, channel) else {
                        seen = Some(0..0);
                        // Calqués : lignes fantômes qui battent ; la phrase reste pour les lecteurs d'écran.
                        if t.calque() {
                            let rows = (ui.available_height() / heights.0).ceil().clamp(4.0, 12.0) as usize;
                            return super::motion::ghost_rows(ui, t.colors.row_hover, rows, heights.0, true, tx::MEMBERS_LOADING.get(*lang), |r| t.member_row_parts(r));
                        }
                        return note(ui, t, tx::MEMBERS_LOADING.get(*lang));
                    };
                    let key = Key { list: (guild, list.id.clone()), shape: list.shape, len: list.len(), heights };
                    member_view.sync(key, list.rev, |i| list.is_header(i), || list.lined_rows());
                    let (range, click) = guild_rows(ui, t, *lang, images, member_view, list);
                    seen = Some(range);
                    clicked = click.map(|u| (u, Some(guild)));
                }
                Target::Group { channel } => {
                    let me = store.me.as_ref();
                    let mut people: Vec<&User> = me.into_iter().chain(store.members.recipients(channel).unwrap_or_default()).collect();
                    people.sort_by_cached_key(|u| crate::state::nav::sort_key(&u.name));
                    let len = u32::try_from(people.len() + 1).unwrap_or(u32::MAX);
                    member_view.sync(Key { list: (0, channel.to_string()), shape: 0, len, heights }, 0, |i| i == 0, Vec::new);
                    let label = f::member_group(*lang, tx::MEMBERS.get(*lang).to_string(), people.len());
                    clicked = group_rows(ui, t, *lang, images, member_view, &label, &people).map(|u| (u, None));
                }
            }
        }).response.rect;
        // Filet à gauche : la liste a le fond de la discussion dans les calqués.
        if let Some((x, y, stroke)) = theme.members_border(shown) {
            ui.painter().vline(x, y, stroke);
        }
        let shown = shown.width();
        if desk && ui.ctx().is_being_dragged(handle) {
            self.look.adopt_members_width(shown);
        }
        if let Target::Guild { guild, .. } = target {
            watch.show(seen.clone().map(|r| (guild, r)));
            self.store.want_members(true, seen);
        } else {
            watch.show(None);
            self.store.want_members(false, None);
        }
        if let Some((user, guild)) = clicked {
            self.open_member_profile(user, guild);
        }
    }
}

/// Le panneau garde la largeur offerte. Sans cela, tant que la liste n'est pas arrivée (une simple note
/// de chargement), egui ramène le panneau à la largeur de son contenu et la retient : il s'ouvrait à 210
/// au lieu de la largeur du réglage (264).
fn hold_width(ui: &mut egui::Ui) {
    ui.set_min_width(ui.available_width());
}

fn note(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.add_space(t.spacing.category_gap);
    ui.add(egui::Label::new(RichText::new(text).color(t.colors.muted)).wrap());
}

/// Lignes visibles d'une liste de serveur ; renvoie les index visibles et le membre cliqué.
fn guild_rows(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: &Images, view: &MembersView, list: &MemberList) -> (Range<u32>, Option<u64>) {
    let mut out = (0..0, None);
    let bars = super::scroll_look::begin(ui, crate::theme::ScrollKind::Thin);
    egui::ScrollArea::vertical().id_salt("members_scroll").auto_shrink(false).show_viewport(ui, |ui, viewport| {
        super::scroll_look::inside(ui, &bars);
        let g = &view.geometry;
        ui.set_height(g.total());
        let origin = ui.min_rect().top();
        let range = view.visible(viewport.min.y, viewport.max.y);
        for i in range.clone() {
            let rect = row_rect(ui, g, origin, i);
            match list.row(i) {
                Row::Header(h) => header(ui, t, rect, &h.label),
                Row::Member(m) => {
                    if member(ui, t, lang, images, rect, Line::from(m)) {
                        out.1 = Some(m.user_id);
                    }
                }
                Row::Pending => pending(ui, t, rect),
            }
        }
        out.0 = range;
    });
    super::scroll_look::end(ui, bars);
    out
}

/// Destinataires d'un MP de groupe, sous un titre (index 0).
fn group_rows(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: &Images, view: &MembersView, label: &str, people: &[&User]) -> Option<u64> {
    let mut clicked = None;
    let bars = super::scroll_look::begin(ui, crate::theme::ScrollKind::Thin);
    egui::ScrollArea::vertical().id_salt("members_scroll").auto_shrink(false).show_viewport(ui, |ui, viewport| {
        super::scroll_look::inside(ui, &bars);
        let g = &view.geometry;
        ui.set_height(g.total());
        let origin = ui.min_rect().top();
        for i in view.visible(viewport.min.y, viewport.max.y) {
            let rect = row_rect(ui, g, origin, i);
            match i.checked_sub(1).and_then(|k| people.get(k as usize)) {
                None => header(ui, t, rect, label),
                Some(u) => {
                    if member(ui, t, lang, images, rect, Line::from(*u)) {
                        clicked = Some(u.id);
                    }
                }
            }
        }
    });
    super::scroll_look::end(ui, bars);
    clicked
}

fn row_rect(ui: &egui::Ui, g: &Geometry, origin: f32, i: u32) -> Rect {
    let i = i as usize;
    let x = ui.max_rect().x_range();
    Rect::from_x_y_ranges(x, origin + g.top(i)..=origin + g.top(i) + g.height(i))
}

fn header(ui: &egui::Ui, t: &Tokens, rect: Rect, label: &str) {
    crate::sonde!(ui, "membres.titre", rect);
    let (font, color) = header_look(t);
    let galley = WidgetText::from(RichText::new(header_text(t, label)).font(font).color(color)).into_galley(ui, Some(TextWrapMode::Truncate), (rect.width() - 2.0 * t.spacing.item_x).max(1.0), TextStyle::Small);
    // Calé en bas de sa ligne : l'espace au-dessus sépare les groupes.
    let pos = egui::pos2(rect.left() + t.spacing.item_x, rect.bottom() - galley.size().y - t.spacing.item_y);
    ui.painter().galley(pos, galley, color);
}

/// Titre d'un groupe : casse d'origine dans les préréglages calqués, capitales ailleurs.
fn header_text(t: &Tokens, label: &str) -> String {
    if t.calque() { label.to_owned() } else { label.to_uppercase() }
}

/// Police et couleur d'un titre de groupe : 14 en graisse moyenne, couleur des
/// salons au repos dans les préréglages calqués ; petit texte demi-gras atténué ailleurs.
fn header_look(t: &Tokens) -> (egui::FontId, Color32) {
    if t.calque() { (crate::ui::fonts::medium_font(t.typography.button), t.colors.channel_idle) } else { (crate::ui::fonts::demi_font(t.typography.small), t.colors.muted) }
}

/// Police du nom d'un membre (graisse moyenne dans les préréglages calqués).
fn name_font(ui: &egui::Ui, t: &Tokens) -> egui::FontId {
    if t.calque() { crate::ui::fonts::medium_font(t.typography.body) } else { TextStyle::Body.resolve(ui.style()) }
}

/// Police de la ligne d'activité (graisse moyenne dans les préréglages calqués).
fn activity_font(ui: &egui::Ui, t: &Tokens) -> egui::FontId {
    if t.calque() { crate::ui::fonts::medium_font(t.typography.small) } else { TextStyle::Small.resolve(ui.style()) }
}

/// Écart entre le nom et l'étiquette « BOT » : 4 dans les préréglages calqués, 8 ailleurs.
fn bot_gap(t: &Tokens) -> f32 {
    if t.calque() { t.spacing.item_y } else { t.spacing.item_x }
}

/// Pastille de l'étiquette « BOT » pour un texte de taille `text`, posée à `x` et
/// centrée sur la ligne du nom (`top`, `name_h`) : 16 de haut dans les préréglages calqués.
fn bot_pill(t: &Tokens, text: egui::Vec2, x: f32, top: f32, name_h: f32) -> Rect {
    let pad = t.spacing.item_y;
    if t.calque() {
        Rect::from_center_size(egui::pos2(x + (text.x + 2.0 * pad) / 2.0, top + name_h / 2.0), egui::vec2(text.x + 2.0 * pad, 16.0))
    } else {
        Rect::from_min_size(egui::pos2(x, top + (name_h - text.y) / 2.0 - pad / 2.0), text + egui::vec2(2.0 * pad, pad))
    }
}

/// Statut de la liste, dans le type du magasin de présences (`state::people`).
fn person_status(s: MemberStatus) -> Status {
    match s {
        MemberStatus::Online => Status::Online,
        MemberStatus::Idle => Status::Idle,
        MemberStatus::Dnd => Status::Dnd,
        MemberStatus::Offline => Status::Offline,
    }
}

/// Fond réellement peint derrière une ligne : celui de la liste au repos, `row_hover` au survol.
fn row_bg(t: &Tokens, hovered: bool) -> Color32 {
    if hovered { t.colors.row_hover } else { t.members_bg() }
}

/// Une ligne de membre ; `true` si elle est cliquée.
fn member(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: &Images, rect: Rect, m: Line<'_>) -> bool {
    let c = &t.colors;
    let rect = rect.shrink2(egui::vec2(0.0, ROW_GAP / 2.0));
    let resp = ui.interact(rect, ui.scope_id().with(("member", m.user_id)), Sense::click());
    crate::sonde!(ui, "membres.ligne", rect, survol = resp.hovered());
    super::keys::focus_ring(ui, t, &resp);
    if resp.hovered() {
        ui.painter().rect_filled(rect, t.r_row(), c.row_hover);
    }
    // Parures (lot P) : plaque derrière la ligne, décoration fixe sur l'avatar.
    let look = super::cosmetics::row_look(ui, images, t, rect, m.user_id, m.roles, row_bg(t, resp.hovered()));
    let (slot, text_left) = t.member_row_parts(rect);
    let slot = pixel_square(ui, slot.min, slot.width());
    if t.avatars_shown() {
        paint_avatar(ui, images, t, slot, m.avatar, m.name);
        look.decoration(ui, images, slot);
    }
    // Présence connue du magasin (`state::people`), sinon le statut reçu avec la liste.
    let status = super::profile::known_status(ui.ctx(), m.user_id).or(m.status.map(person_status));
    if let Some(s) = status {
        let bg = row_bg(t, resp.hovered());
        if t.avatars_shown() {
            t.paint_status(ui.painter(), slot, s, bg);
            super::motion::typing_pill(ui, egui::Id::unique(("membre-écrit", m.user_id)), super::motion::typists(ui.ctx()).here(m.user_id), t.status_dot(slot), t.status_color(s), bg);
        } else {
            ui.painter().circle_filled(slot.center(), t.shapes.status_dot, t.status_color(s));
        }
    }
    let offline = status == Some(Status::Offline);
    let base = if m.color != 0 && !super::settings::local::display(ui.ctx()).role_colors_off { Color32::from_rgb((m.color >> 16) as u8, (m.color >> 8) as u8, m.color as u8) } else { c.text };
    let name_color = if offline { t.readable(c.text, t.members_bg()) } else { t.readable(base, t.members_bg()) };

    let width = (rect.right() - t.spacing.item_x - text_left).max(1.0);
    let tag = m.bot.then(|| tx::BOT_TAG.get(lang));
    let tag_galley = tag.map(|s| WidgetText::from(RichText::new(s).small().family(crate::ui::fonts::demi()).strong().color(c.on_accent)).into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Small));
    let tag_gap = bot_gap(t);
    let tag_w = tag_galley.as_ref().map_or(0.0, |g| g.size().x + 2.0 * t.spacing.item_y + tag_gap);
    // Tag de serveur et nom en dégradé (lot P).
    let chip = look.tag(ui, t);
    let chip_w = chip.as_ref().map_or(0.0, |c| c.size.x + t.spacing.item_x);
    // Couronne du propriétaire et icône du rôle le plus haut qui en a une, après le nom (lot R).
    let crown = m.status.is_some() && super::cosmetics::is_owner(ui.ctx(), m.user_id);
    let badge = if m.roles.is_empty() { None } else { super::cosmetics::role_badge(ui.ctx(), m.roles) };
    let mark = Tokens::icon_side(t.typography.small);
    let marks_w = (f32::from(u8::from(crown)) + f32::from(u8::from(badge.is_some()))) * (mark + t.spacing.item_y);
    // Emojis du nom en image Twemoji, comme dans les messages.
    let (name, name_spots) = super::emoji::name_galley(ui, look.name(ui, m.name, name_font(ui, t), name_color, offline), (width - tag_w - chip_w - marks_w).max(1.0));
    // Statut personnalisé : ses emojis en image (lot T4).
    // Sur une plaque (rayures claires), le gris du sous-texte ne se lisait plus : encre du texte.
    let sub_color = if look.plated() { c.text } else { c.muted };
    let sub = m.line.map(|l| super::emoji::truncated(ui, l, &activity_font(ui, t), sub_color, width));
    let total = name.size().y + sub.as_ref().map_or(0.0, |(s, _)| s.size().y);
    let top = rect.top() + Tokens::centered_top(rect.height(), total);
    let name_pos = egui::pos2(text_left, top);
    let name_w = name.size().x;
    let name_h = name.size().y;
    super::emoji::paint_spots(ui, name_pos, &name, &name_spots);
    ui.painter().galley(name_pos, name, name_color);
    if let Some(g) = tag_galley {
        let pill = bot_pill(t, g.size(), name_pos.x + name_w + tag_gap, top, name_h);
        // 4 de rayon dans les préréglages calqués (celui des lignes ailleurs).
        ui.painter().rect_filled(pill, if t.calque() { egui::CornerRadius::same(4) } else { t.r_row() }, c.accent);
        ui.painter().galley(pill.center() - g.size() / 2.0, g, c.on_accent);
    }
    if let Some(chip) = chip {
        let at = egui::pos2(name_pos.x + name_w + t.spacing.item_x + tag_w, top + (name_h - chip.size.y) / 2.0);
        let size = chip.size;
        chip.paint(ui, images, t, Rect::from_min_size(at, size), c.bg3);
    }
    let mut mark_x = name_pos.x + name_w + tag_w + chip_w + t.spacing.item_y;
    let mut mark_slot = || {
        let slot = pixel_square(ui, egui::pos2(mark_x, top + (name_h - mark) / 2.0), mark);
        mark_x += mark + t.spacing.item_y;
        slot
    };
    if let Some(b) = badge {
        let slot = mark_slot();
        match b {
            super::cosmetics::RoleBadge::Image(image) => {
                super::util::paint_image(ui, images, slot, Some(image), egui::CornerRadius::ZERO);
            }
            super::cosmetics::RoleBadge::Emoji(u) => super::emoji::paint(ui, slot, super::emoji::Img::Unicode(u)),
        }
    }
    if crown {
        let slot = mark_slot();
        crate::theme::icons::paint(Icon::Crown, ui.painter(), slot, t.status_color(Status::Idle));
        ui.interact(slot, resp.id.with("couronne"), Sense::hover()).on_hover_text(crate::i18n::table::restes::t::OWNER.get(lang));
    }
    if let Some((s, spots)) = sub {
        let pos = egui::pos2(text_left, top + name_h);
        super::emoji::paint_spots(ui, pos, &s, &spots);
        ui.painter().galley(pos, s, sub_color);
    }
    // Hors ligne : la ligne entière s'efface (avatar compris), sauf au survol.
    if offline && !resp.hovered() && !resp.has_focus() {
        ui.painter().rect_filled(rect, t.r_row(), t.members_bg().gamma_multiply(OFFLINE_VEIL));
    }
    // Nommée pour les lecteurs d'écran : nom, statut, activité.
    let status = status.map(|s| super::profile::status_text(s).get(lang));
    resp.widget_info(|| {
        let mut label = m.name.to_string();
        for part in [status, m.line].into_iter().flatten() {
            label.push_str(", ");
            label.push_str(part);
        }
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    // Clic droit : menu de l'utilisateur (`ui/profile.rs`).
    if resp.secondary_clicked() {
        super::profile::open_menu(ui.ctx(), m.user_id, super::profile::Seen::Here, m.name, rect);
    }
    resp.clicked()
}

/// Ligne pas encore reçue : silhouette discrète, sans texte.
fn pending(ui: &egui::Ui, t: &Tokens, rect: Rect) {
    let (slot, text_left) = t.member_row_parts(rect);
    let p = ui.painter();
    let fill = t.colors.row_hover;
    if t.avatars_shown() {
        p.rect_filled(slot, t.r_avatar(slot.width()), fill);
    }
    let h = (t.typography.body * 0.6).round();
    let bar = Rect::from_min_size(egui::pos2(text_left, rect.center().y - h / 2.0), egui::vec2(((rect.right() - text_left) * 0.6).max(0.0), h));
    p.rect_filled(bar, t.r_row(), fill);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Preset;

    /// Fond d'une ligne : celui de la liste (`bg2` dans les calqués, `bg1` ailleurs), `row_hover` au survol.
    #[test]
    fn row_background_is_the_list_background() {
        let s = Preset::Sombre.tokens();
        assert_eq!((row_bg(&s, false), row_bg(&s, true)), (s.colors.bg2, s.colors.row_hover));
        let r = Preset::Rouille.tokens();
        assert_eq!((row_bg(&r, false), row_bg(&r, true)), (r.colors.bg1, r.colors.row_hover));
    }

    /// Pas de la liste dans les préréglages calqués : 42 sans sous-texte, 44 avec, 42 pour un titre ;
    /// un changement de sous-texte (même longueur, autre version) ne touche que les lignes concernées,
    /// et une liste sans écart de hauteur ignore la version.
    #[test]
    fn rows_with_a_line_are_two_taller() {
        let key = |heights| Key { list: (1, "tous".into()), shape: 0, len: 6, heights };
        let header = |i: u32| i == 0 || i == 4;
        let mut view = MembersView::default();
        view.sync(key((42.0, 44.0, 42.0)), 1, header, || vec![2, 5]);
        let tops: Vec<f32> = (0..=5).map(|i| view.geometry.top(i)).collect();
        // titre 42, ligne 42, ligne avec sous-texte 44, ligne 42, titre 42, ligne avec sous-texte 44.
        assert_eq!(tops, [0.0, 42.0, 84.0, 128.0, 170.0, 212.0]);
        assert_eq!(view.geometry.total(), 256.0);
        // Même version : rien n'est relu.
        view.sync(key((42.0, 44.0, 42.0)), 1, header, || panic!("la liste n'a pas changé"));
        // Autre version : le sous-texte passe de la ligne 2 à la ligne 3, et la ligne 5 le perd.
        view.sync(key((42.0, 44.0, 42.0)), 2, header, || vec![3]);
        let heights: Vec<f32> = (0..6).map(|i| view.geometry.height(i)).collect();
        assert_eq!(heights, [42.0, 42.0, 42.0, 44.0, 42.0, 42.0]);
        assert_eq!(view.geometry.total(), 254.0);
        // Pas de 44 partout : la version est ignorée.
        let mut flat = MembersView::default();
        flat.sync(key((44.0, 44.0, 40.0)), 1, header, || vec![2]);
        flat.sync(key((44.0, 44.0, 40.0)), 2, header, || panic!("les hauteurs sont égales"));
        assert_eq!(flat.geometry.total(), 4.0 * 44.0 + 2.0 * 40.0);
    }

    /// Le serveur peut numéroter une ligne au-delà de la longueur tirée des groupes : elle ne fait pas
    /// paniquer, et les hauteurs des lignes valides restent justes (construction puis mise à jour).
    #[test]
    fn a_row_index_past_the_list_is_ignored() {
        use crate::state::members::{Activity, ActivityKind, GroupId, ListItem, ListOp, ListUpdate, Members, Subscription};
        let who = |id: u64, line: bool| {
            ListItem::Member(ListMember {
                user_id: id,
                name: format!("m{id}"),
                avatar: Avatar::default_for(id),
                roles: Vec::new(),
                status: MemberStatus::Online,
                activity: line.then(|| Activity { kind: ActivityKind::Playing, name: "Jeu".into(), state: None }),
                bot: false,
                color: 0,
                line: None,
            })
        };
        let up = |ops| ListUpdate { guild_id: 1, id: "everyone".into(), member_count: 2, online_count: 2, groups: vec![(GroupId::Online, 2)], ops };
        let mut m = Members::default();
        m.want(Subscription { guild_id: 1, channel: Some((9, vec![(0, 99)])) });
        // Longueur 3 (un titre, deux membres) ; les index 3 et 4 sont hors liste.
        let items = vec![ListItem::Group(GroupId::Online), who(1, true), who(2, false), who(3, true), who(4, false)];
        m.apply(up(vec![ListOp::Sync { range: (0, 99), items }]), &[], Lang::Fr);
        let key = |list: &MemberList| Key { list: (1, list.id.clone()), shape: list.shape, len: list.len(), heights: (42.0, 44.0, 42.0) };
        let mut view = MembersView::default();
        {
            let list = m.list_for(1, 9).unwrap_or_else(|| panic!("liste"));
            assert_eq!(list.len(), 3);
            view.sync(key(list), list.rev, |i| list.is_header(i), || list.lined_rows());
            let tops: Vec<f32> = (0..3).map(|i| view.geometry.top(i)).collect();
            assert_eq!(tops, [0.0, 42.0, 86.0]);
        }
        // Même forme, autre version : la ligne 2 gagne un sous-texte, la ligne 1 le perd, et l'index 4, hors liste, en gagne un.
        m.apply(up(vec![ListOp::Update { index: 1, item: who(1, false) }, ListOp::Update { index: 2, item: who(2, true) }, ListOp::Update { index: 4, item: who(4, true) }]), &[], Lang::Fr);
        let list = m.list_for(1, 9).unwrap_or_else(|| panic!("liste"));
        view.sync(key(list), list.rev, |i| list.is_header(i), || list.lined_rows());
        let heights: Vec<f32> = (0..3).map(|i| view.geometry.height(i)).collect();
        assert_eq!(heights, [42.0, 42.0, 44.0]);
    }

    /// Titre de groupe : casse d'origine, 14 en graisse moyenne, couleur des salons au repos
    /// dans les préréglages calqués ; capitales, petit texte atténué ailleurs.
    #[test]
    fn group_title_follows_the_client() {
        let sombre = Preset::Sombre.tokens();
        assert_eq!(header_text(&sombre, "Modérateurs — 3"), "Modérateurs — 3");
        let (font, color) = header_look(&sombre);
        assert_eq!((font.size, color), (14.0, sombre.colors.channel_idle));
        assert_eq!(font.family, crate::ui::fonts::medium());
        let rouille = Preset::Rouille.tokens();
        assert_eq!(header_text(&rouille, "Modérateurs — 3"), "MODÉRATEURS — 3");
        let (font, color) = header_look(&rouille);
        assert_eq!((font.size, color), (rouille.typography.small, rouille.colors.muted));
        assert_eq!(font.family, crate::ui::fonts::demi());
    }

    /// Largeur du panneau des membres : un contenu étroit (la note de chargement) la ramène à sa propre
    /// largeur, qu'egui retient ; `hold_width` la garde à celle du réglage.
    #[test]
    fn the_panel_keeps_its_width_while_its_content_is_narrow() {
        let width_after_three_frames = |hold: bool| {
            let ctx = egui::Context::default();
            let mut width = 0.0;
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let panel = egui::Panel::right("membres_essai").frame(egui::Frame::new().inner_margin(8)).show_separator_line(false).default_size(264.0).size_range(160.0..=420.0);
                    width = panel
                        .show(ui, |ui| {
                            if hold {
                                hold_width(ui);
                            }
                            ui.label("Chargement des membres");
                        })
                        .response
                        .rect
                        .width();
                });
                out.textures_delta.clear();
            }
            width
        };
        assert_eq!(width_after_three_frames(true), 264.0);
        assert!(width_after_three_frames(false) < 264.0, "sans lui, le panneau se resserre sur sa note");
    }

    /// Étiquette « BOT » : 16 de haut, à 4 du nom, dans les préréglages calqués.
    #[test]
    fn bot_tag_is_sixteen_high_and_four_from_the_name() {
        let t = Preset::Sombre.tokens();
        let text = egui::vec2(20.0, 15.0);
        assert_eq!(bot_gap(&t), 4.0);
        let pill = bot_pill(&t, text, 100.0, 10.0, 22.0);
        assert_eq!((pill.height(), pill.left(), pill.center().y), (16.0, 100.0, 21.0));
        let r = Preset::Rouille.tokens();
        assert_eq!(bot_gap(&r), r.spacing.item_x);
        assert_eq!(bot_pill(&r, text, 100.0, 10.0, 22.0).height(), text.y + r.spacing.item_y);
    }
}
