//! Pièces de la carte de profil (lot profil), partagées par la carte, le
//! panneau de profil d'un MP et le profil complet : rangée de badges et son
//! infobulle détaillée, bulle du statut personnalisé, boutons ronds de la
//! bannière, ligne des amis et serveurs en commun, comptes connectés en
//! pastilles rondes.
//!
//! Rien n'est inventé. L'infobulle d'un badge ne montre que ce que le profil
//! donne (description, dates de Nitro et de boost) ou ce qui s'en déduit
//! (ancienneté du compte, lue dans l'identifiant). Les paliers de Nitro
//! viennent de l'identifiant du badge (`premium_tenure_<mois>_month[_v2]`,
//! liste publique des badges, gist lié par docs.discord.food, « Profile Badge
//! Structure »). Le nom du palier d'ancienneté du compte (« Grand pin »…)
//! n'est décrit par aucune source publique : il n'est pas affiché.
//!
//! Rien ne bouge tout seul : une infobulle n'existe que sous le pointeur.

use super::cosmetics::mix;
use super::profile::Shown;
use super::profile_full::Tab;
use super::App;
use crate::i18n::table::profile::{f as pf, p as pp, service, t as pt};
use crate::i18n::{time, Lang, Text};
use crate::images::{self, Image, Images};
use crate::state::model::{snowflake_ms, Avatar, ImageRef};
use crate::state::people::{Activity, Presence, Status};
use crate::state::model::ContentHash;
use crate::state::profiles::{Connection, DirBadge, Profile, ProfileBadge};
use crate::state::relations::RelKind;
use crate::theme::icons::{self, Icon};
use crate::theme::Tokens;
use chrono::{Datelike, TimeZone};
use eframe::egui::{self, Color32, Id, Pos2, Rect, RichText, Sense, Stroke};

/// Part de la couleur du texte dans le fond d'un bloc (pastille de badges,
/// cartes) : translucide, il suit le fond de la carte, thème du profil compris.
const BLOCK_TINT: f32 = 0.07;
/// Lignes du statut personnalisé dans sa bulle, au plus.
const BUBBLE_ROWS: usize = 3;
/// Avatars empilés devant « N amis en commun », au plus.
const STACKED: usize = 3;
/// Badges montrés dans la capsule d'une carte avant « +N ».
const CAPSULE: usize = 6;

/// Côté d'un badge de la capsule dans les préréglages calqués (valeur relevée sur le client).
const CAPSULE_SIDE: f32 = 20.0;

/// Côté d'un badge, marge intérieure et écart de la capsule des badges. Calqués : badges de 20, marges
/// de 3 sur 1, écart de 2 (valeurs relevées sur le client) ; ailleurs, les cotes de la carte.
pub(super) fn capsule_metrics(t: &Tokens) -> (f32, egui::Margin, f32) {
    if t.calque() { (CAPSULE_SIDE, egui::Margin::symmetric(3, 1), 2.0) } else { (t.profile_badge(), t.profile_chip_margin(), t.spacing.item_y) }
}

/// Fond translucide d'un bloc posé sur la carte.
pub(super) fn tint(t: &Tokens) -> Color32 {
    t.colors.text_strong.gamma_multiply(BLOCK_TINT)
}

/// Petit titre d'une partie de la carte : demi-gras, sans capitales.
pub(super) fn heading(ui: &mut egui::Ui, t: &Tokens, title: &str) {
    ui.label(RichText::new(title).small().family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
}

/// Ancienneté entre `from_ms` et `now_ms` : « 8 ans, 8 mois », « 3 mois »,
/// « 12 jours » (années et mois pleins du calendrier, en UTC).
pub(super) fn tenure(lang: Lang, from_ms: i64, now_ms: i64) -> String {
    let day = |ms: i64| chrono::Utc.timestamp_millis_opt(ms).single().map(|d| d.date_naive());
    let (Some(a), Some(b)) = (day(from_ms), day(now_ms.max(from_ms))) else { return String::new() };
    let mut months = (b.year() - a.year()) * 12 + b.month() as i32 - a.month() as i32;
    if b.day() < a.day() {
        months -= 1;
    }
    let months = months.max(0) as u64;
    match (months / 12, months % 12) {
        (0, 0) => pp::days(lang, (b - a).num_days().max(0) as u64),
        (0, m) => pp::months(lang, m),
        (y, 0) => pp::years(lang, y),
        (y, m) => pf::tenure(lang, pp::years(lang, y), pp::months(lang, m)),
    }
}

/// Ce que montre l'infobulle d'un badge, sous sa grande image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BadgeTip {
    /// Ligne grise (« Ancienneté du compte », « Abonné depuis »…).
    pub(super) category: Option<String>,
    /// Nom du palier, affiché en gras et en capitales.
    pub(super) tier: Option<String>,
    /// Durée, date, ou description du badge.
    pub(super) detail: String,
    /// Lignes grises sous le détail : rang du palier, prochain palier et sa date.
    pub(super) more: Vec<String>,
}

/// Mois d'abonnement de chaque palier de Nitro (liste publique des badges).
const NITRO_LADDER: [u32; 8] = [1, 3, 6, 12, 24, 36, 60, 72];
/// Mois de boost de chaque niveau du badge de boost (`guild_booster_lvl1` à `9`).
const BOOST_LADDER: [u32; 9] = [1, 2, 3, 6, 9, 12, 15, 18, 24];

/// Rang du palier (`rank`, dès 1) dans son échelle, puis le palier suivant et
/// le jour où il sera atteint (`since` et les mois de l'échelle), s'il est à venir.
fn ladder_lines(lang: Lang, rank: usize, ladder: &[u32], since: Option<i64>, now_ms: i64, name: impl Fn(usize) -> Option<String>) -> Vec<String> {
    let mut out = vec![pf::tier_rank(lang, rank, ladder.len())];
    let at = since.zip(ladder.get(rank)).and_then(|(since, months)| chrono::Utc.timestamp_millis_opt(since).single()?.checked_add_months(chrono::Months::new(*months))).map(|d| d.timestamp_millis());
    if let Some(at) = at.filter(|at| *at > now_ms)
        && let Some(next) = name(rank)
    {
        out.push(pf::next_tier(lang, next, time::long_date(lang, at)));
    }
    out
}

/// Badge d'ancienneté du compte ? Son identifiant n'est dans aucune source
/// publique : reconnu à sa description (celle que Discord renvoie) ou à un
/// identifiant qui parle d'âge du compte.
pub(super) fn is_account_age(b: &ProfileBadge) -> bool {
    let id = b.id.to_ascii_lowercase();
    let d = b.description.trim().to_lowercase();
    (id.contains("account") && (id.contains("age") || id.contains("tenure") || id.contains("anniversary"))) || ["ancienneté du compte", "account age", "account tenure"].contains(&d.as_str())
}

/// Mois du palier d'un badge `premium_tenure_<mois>_month[_v2]`.
fn premium_months(id: &str) -> Option<u32> {
    let rest = id.strip_prefix("premium_tenure_")?;
    rest.split('_').next()?.parse().ok()
}

/// Nom du palier de Nitro (liste publique des badges : Bronze, Silver, Gold,
/// Platinum, Diamond, Emerald, Ruby, Opal).
fn premium_tier(months: u32) -> Option<Text> {
    Some(match months {
        1 => pt::TIER_BRONZE,
        3 => pt::TIER_SILVER,
        6 => pt::TIER_GOLD,
        12 => pt::TIER_PLATINUM,
        24 => pt::TIER_DIAMOND,
        36 => pt::TIER_EMERALD,
        60 => pt::TIER_RUBY,
        72 => pt::TIER_OPAL,
        _ => return None,
    })
}

/// Contenu de l'infobulle du badge `b` du profil `p` de `user_id`.
pub(super) fn badge_tip(lang: Lang, b: &ProfileBadge, user_id: u64, p: Option<&Profile>, now_ms: i64) -> BadgeTip {
    let date = |ms: Option<i64>| ms.map(|ms| time::long_date(lang, ms)).filter(|s| !s.is_empty());
    let plain = |tier: Option<String>| BadgeTip { category: None, tier, detail: b.description.clone(), more: Vec::new() };
    let id = b.id.as_str();
    if is_account_age(b) {
        return BadgeTip { category: Some(b.description.clone()), tier: None, detail: tenure(lang, snowflake_ms(user_id), now_ms), more: Vec::new() };
    }
    if let Some(months) = premium_months(id) {
        let tier = premium_tier(months).map(|t| t.get(lang).to_string());
        let since = p.and_then(|p| p.premium_since);
        let name = |i: usize| NITRO_LADDER.get(i).and_then(|m| premium_tier(*m)).map(|t| t.get(lang).to_string());
        let more = NITRO_LADDER.iter().position(|m| *m == months).map(|i| ladder_lines(lang, i + 1, &NITRO_LADDER, since, now_ms, name)).unwrap_or_default();
        return match date(since) {
            Some(detail) => BadgeTip { category: Some(pt::BADGE_SUBSCRIBER_SINCE.get(lang).to_string()), tier, detail, more },
            None => BadgeTip { more, ..plain(tier) },
        };
    }
    if id == "premium"
        && let Some(detail) = date(p.and_then(|p| p.premium_since))
    {
        return BadgeTip { category: Some(pt::BADGE_SUBSCRIBER_SINCE.get(lang).to_string()), tier: None, detail, more: Vec::new() };
    }
    if id.starts_with("guild_booster_lvl")
        && let Some(detail) = date(p.and_then(|p| p.premium_guild_since))
    {
        // Niveau du badge de boost : dans son identifiant.
        let level = id.strip_prefix("guild_booster_lvl").and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=BOOST_LADDER.len()).contains(n));
        let more = level.map(|n| ladder_lines(lang, n, &BOOST_LADDER, p.and_then(|p| p.premium_guild_since), now_ms, |i| Some(pf::boost_level(lang, i + 1)))).unwrap_or_default();
        return BadgeTip { category: Some(pt::BADGE_BOOST_SINCE.get(lang).to_string()), tier: level.map(|n| pf::boost_level(lang, n)), detail, more };
    }
    plain(None)
}

/// Badge du répertoire `list` qui correspond au badge `b` du profil. Les
/// deux listes n'ont pas de clé commune ; du plus sûr au moins sûr :
/// identifiants relevés dans le client (19/11/2026), puis la même petite
/// icône vectorielle, puis le même nom (mots dans n'importe quel ordre :
/// « HypeSquad Balance » dans le profil, « Balance HypeSquad » ici).
fn dir_find<'a>(list: &'a [DirBadge], b: &ProfileBadge) -> Option<&'a DirBadge> {
    let id = b.id.as_str();
    let known = if id.starts_with("premium") {
        Some(1)
    } else if id.starts_with("guild_booster") {
        Some(12)
    } else {
        match id {
            "hypesquad_house_3" => Some(7),
            "legacy_username" => Some(13),
            "account_age" => Some(18),
            "streaming" => Some(19),
            "game_time" => Some(20),
            "game_variety" => Some(21),
            _ => None,
        }
    };
    let words = |s: &str| {
        let mut w: Vec<String> = s.split_whitespace().map(str::to_lowercase).collect();
        w.sort();
        w
    };
    let mine = words(&b.description);
    known
        .and_then(|k| list.iter().find(|d| d.id == k))
        .or_else(|| b.simple.and_then(|h| list.iter().find(|d| d.has_simple(h))))
        .or_else(|| list.iter().find(|d| !mine.is_empty() && words(&d.name) == mine))
}

/// Fenêtre des badges ouverte : (utilisateur, badge choisi).
fn badge_window_id() -> Id {
    Id::unique("ferrocord.profils.fenêtre-badges")
}

/// Plus grand rectangle aux proportions de `size`, centré dans `rect`.
fn contained(rect: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 || !size.is_finite() {
        return rect;
    }
    let k = (rect.width() / size.x).min(rect.height() / size.y);
    Rect::from_center_size(rect.center(), size * k)
}

/// Illustration `art` d'un badge du répertoire, entière et centrée dans
/// `rect` (certaines sont plus larges que hautes : jamais recadrées ni
/// déformées) ; illisible : la petite icône `fallback` à sa place.
fn paint_dir_art(ui: &egui::Ui, images: &Images, rect: Rect, art: Option<(ContentHash, bool)>, fallback: Option<(ContentHash, bool)>) {
    let get = |(hash, svg): (ContentHash, bool)| images.get_within(ImageRef::BadgeArt { hash, svg }, rect.width(), rect.height());
    let shown = match art.map(get) {
        Some(Image::Failed) | None => fallback.map(get),
        other => other,
    };
    if let Some(Image::Ready(tex)) = shown {
        let size = ui.ctx().tex_manager().read().meta(tex).map(|m| egui::vec2(m.size[0] as f32, m.size[1] as f32));
        ui.painter().add(images::textured(contained(rect, size.unwrap_or(rect.size())), egui::CornerRadius::ZERO, tex));
    }
}

/// [`paint_dir_art`] dans un carré de côté `side` réservé ici.
fn dir_art(ui: &mut egui::Ui, images: &Images, art: Option<(ContentHash, bool)>, fallback: Option<(ContentHash, bool)>, side: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::hover());
    paint_dir_art(ui, images, rect, art, fallback);
    rect
}

/// Nom du badge en gris quand le titre est celui du palier, puis le titre
/// en gras et en capitales.
fn dir_title(ui: &mut egui::Ui, t: &Tokens, d: &DirBadge) {
    let title = d.title();
    if title != d.name {
        ui.label(RichText::new(&d.name).color(t.colors.muted));
    }
    ui.add(egui::Label::new(RichText::new(title.to_uppercase()).size(t.typography.title).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong)).wrap());
}

/// Infobulle d'un badge du répertoire : image du palier atteint, nom du
/// badge, palier, puis ce que Discord en dit (« 5 jeux joués »).
fn dir_tip_ui(ui: &mut egui::Ui, t: &Tokens, images: &Images, d: &DirBadge) {
    let side = t.layout.profile_avatar;
    ui.set_max_width(side * 2.5);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = t.spacing.item_y / 2.0;
        dir_art(ui, images, d.best_art(), d.small_icon(), side);
        ui.add_space(t.spacing.item_y);
        dir_title(ui, t, d);
        if !d.info.is_empty() {
            ui.add(egui::Label::new(RichText::new(&d.info).color(t.colors.text)).wrap());
        }
    });
}

/// Infobulle d'un badge : grande image, catégorie en gris, palier en gras et
/// en capitales, détail.
fn badge_tip_ui(ui: &mut egui::Ui, t: &Tokens, images: &Images, b: &ProfileBadge, tip: &BadgeTip) {
    let side = t.layout.profile_avatar;
    ui.set_max_width(side * 2.5);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = t.spacing.item_y / 2.0;
        if let Some(hash) = b.icon
            && let Image::Ready(tex) = images.get(ImageRef::BadgeIcon { hash }, side)
        {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::hover());
            ui.painter().add(images::textured(rect, egui::CornerRadius::ZERO, tex));
            ui.add_space(t.spacing.item_y);
        }
        if let Some(c) = &tip.category {
            ui.label(RichText::new(c).color(t.colors.muted));
        }
        if let Some(tier) = &tip.tier {
            ui.label(RichText::new(tier.to_uppercase()).size(t.typography.title).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
        }
        ui.add(egui::Label::new(RichText::new(&tip.detail).color(t.colors.text)).wrap());
        for line in &tip.more {
            ui.add(egui::Label::new(RichText::new(line).small().color(t.colors.muted)).wrap());
        }
    });
}

/// Téléphone (présence sur mobile) dans `rect`, de couleur `color`. `hole` :
/// couleur de l'écran quand le fond est connu ; sinon le contour seul.
pub(super) fn paint_phone(p: &egui::Painter, rect: Rect, color: Color32, hole: Option<Color32>) {
    let h = rect.height();
    let body = Rect::from_center_size(rect.center(), egui::vec2((h * 0.62).min(rect.width()), h));
    let r = (h * 0.14).max(1.0);
    match hole {
        Some(hole) => {
            p.rect_filled(body, r, color);
            let screen = Rect::from_min_max(body.min + egui::vec2(h * 0.1, h * 0.14), body.max - egui::vec2(h * 0.1, h * 0.26));
            p.rect_filled(screen, r * 0.4, hole);
            p.circle_filled(egui::pos2(body.center().x, body.bottom() - h * 0.13), (h * 0.06).max(0.6), hole);
        }
        None => {
            let w = (h * 0.11).max(1.0);
            p.rect_stroke(body, r, Stroke::new(w, color), egui::StrokeKind::Inside);
            p.circle_filled(egui::pos2(body.center().x, body.bottom() - h * 0.2), (h * 0.07).max(0.7), color);
        }
    }
}

/// La personne est-elle en ligne depuis un mobile ?
pub(super) fn on_mobile(p: &Presence) -> bool {
    p.status != Status::Offline && p.client.mobile.is_some_and(|s| s != Status::Offline)
}

/// En ligne depuis un mobile seulement : la pastille de l'avatar devient un téléphone.
pub(super) fn mobile_only(p: &Presence) -> bool {
    let off = |s: Option<Status>| s.is_none_or(|s| s == Status::Offline);
    on_mobile(p) && off(p.client.desktop) && off(p.client.web)
}

/// Plateformes d'où la personne est connectée, dans l'ordre ordinateur,
/// navigateur, mobile (`client_status` ; aucune si elle est hors ligne).
pub(super) fn platforms(p: &Presence) -> [bool; 3] {
    let on = |s: Option<Status>| p.status != Status::Offline && s.is_some_and(|s| s != Status::Offline);
    [on(p.client.desktop), on(p.client.web), on(p.client.mobile)]
}

/// Largeur des icônes de [`paint_platforms`] (0 sans plateforme).
pub(super) fn platforms_width(t: &Tokens, on: [bool; 3], side: f32) -> f32 {
    let n = on.iter().filter(|b| **b).count() as f32;
    if n == 0.0 { 0.0 } else { n * side + (n - 1.0) * t.spacing.item_y }
}

/// Globe (présence depuis un navigateur) dans `rect`, de couleur `color`.
fn paint_globe(p: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.height() * 0.44;
    let stroke = Stroke::new((rect.height() * 0.09).max(1.0), color);
    let c = rect.center();
    p.circle_stroke(c, r, stroke);
    p.add(egui::Shape::ellipse_stroke(c, egui::vec2(r * 0.45, r), stroke));
    p.line_segment([egui::pos2(c.x - r, c.y), egui::pos2(c.x + r, c.y)], stroke);
}

/// Icônes des plateformes `on` (écran : ordinateur, globe : navigateur,
/// téléphone : mobile), de côté `side`, à partir de `left` et centrées sur
/// `y` ; leurs noms au survol.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_platforms(ui: &egui::Ui, t: &Tokens, lang: Lang, on: [bool; 3], left: f32, y: f32, side: f32, color: Color32, id: egui::Id) {
    let w = platforms_width(t, on, side);
    if w == 0.0 {
        return;
    }
    let all = Rect::from_min_size(egui::pos2(left, y - side / 2.0), egui::vec2(w, side));
    if !ui.is_rect_visible(all) {
        return;
    }
    let mut x = left;
    let mut names = Vec::new();
    let texts = [crate::i18n::t::PLATFORM_DESKTOP, crate::i18n::t::PLATFORM_WEB, crate::i18n::t::PLATFORM_MOBILE];
    for (i, text) in texts.into_iter().enumerate() {
        if !on[i] {
            continue;
        }
        let r = crate::ui::util::pixel_square(ui, egui::pos2(x, all.top()), side);
        match i {
            0 => icons::paint(Icon::Screen, ui.painter(), r, color),
            1 => paint_globe(ui.painter(), r, color),
            _ => paint_phone(ui.painter(), r, color, None),
        }
        names.push(text.get(lang));
        x += side + t.spacing.item_y;
    }
    ui.interact(all, id, Sense::hover()).on_hover_text(names.join(", "));
}

/// Pastille de statut « mobile » sur l'avatar `avatar` : un téléphone de la
/// couleur du statut, cerclé de `ring` (le fond à cet endroit).
pub(super) fn paint_mobile_status(p: &egui::Painter, t: &Tokens, avatar: Rect, status: Status, ring: Color32) {
    let (c, r, w) = t.status_dot(avatar);
    let glyph = Rect::from_center_size(c, egui::vec2(r * 1.5, r * 2.3));
    p.rect_filled(glyph.expand(w), (r * 0.5).max(1.0), ring);
    paint_phone(p, glyph, t.status_color(status), Some(ring));
}

/// Où et comment poser la bulle du statut personnalisé.
#[derive(Clone, Copy, Debug)]
pub(super) struct BubbleSpot {
    /// Coin haut gauche de la bulle.
    pub(super) at: Pos2,
    /// Largeur au plus.
    pub(super) max_width: f32,
    /// Fond de la carte à cet endroit.
    pub(super) base: Color32,
    /// Profil à thème : le fond de la bulle est celui de la carte éclairci, son contour plus marqué.
    pub(super) themed: bool,
    /// Invitation à définir un statut (texte atténué) et non un statut défini.
    pub(super) hint: bool,
}

/// Largeur au plus de la bulle dans les préréglages calqués (valeur relevée sur le client).
pub(super) const BUBBLE_WIDTH: f32 = 181.0;
/// Lignes de la bulle dans les préréglages calqués : deux au plus.
const BUBBLE_ROWS_CALQUE: usize = 2;
/// Hauteur d'une ligne de la bulle dans les préréglages calqués (texte de 14).
const BUBBLE_LINE: f32 = 18.0;

/// Fond de la bulle : la surface la plus haute du client dans Sombre, Onyx et Clair ; sinon, et sur un
/// profil à thème, la couleur de la carte éclaircie vers le texte fort. Hors calque : plus sombre que
/// la carte sur un thème sombre, plus claire sur un thème clair.
pub(super) fn bubble_fill(t: &Tokens, base: Color32, themed: bool) -> Color32 {
    if t.calque() {
        let lifted = mix(base, t.colors.text_strong, BLOCK_TINT);
        return if themed { lifted } else { t.highest_fill(lifted) };
    }
    let dark = super::cosmetics::legible(Color32::WHITE, base, 3.0) == Color32::WHITE;
    mix(base, if dark { Color32::BLACK } else { Color32::WHITE }, 0.45)
}

/// Contour de la bulle : le filet du client (4 %, 16 % dans Onyx, 20 % dans Clair) ; 44 % sur un
/// profil à thème sombre. Hors calque : le filet fort ordinaire.
fn bubble_edge(t: &Tokens, base: Color32, themed: bool) -> Color32 {
    if !t.calque() {
        return t.hairline(true);
    }
    let dark = super::cosmetics::legible(Color32::WHITE, base, 3.0) == Color32::WHITE;
    if themed && dark { t.edge_strong() } else { t.edge_muted() }
}

/// Bulle de pensée du statut personnalisé `a`, posée selon `spot` ; emoji en
/// image, texte sur deux lignes au plus dans les préréglages calqués (trois
/// ailleurs). Rend son rectangle (rien si le statut est vide).
pub(super) fn status_bubble(ui: &egui::Ui, t: &Tokens, a: &Activity, spot: BubbleSpot) -> Option<Rect> {
    let BubbleSpot { at, max_width, base, themed, hint } = spot;
    let img = a.emoji.as_ref().and_then(|e| match (e.id, e.name.as_deref()) {
        (Some(id), _) => Some(super::emoji::Img::custom(id, e.animated)),
        (None, Some(n)) => crate::state::emoji::find(n).map(super::emoji::Img::Unicode),
        _ => None,
    });
    let text = a.state.as_deref().unwrap_or_default().trim();
    if img.is_none() && text.is_empty() {
        return None;
    }
    let calque = t.calque();
    // Calqués : texte de 14 sur 18, emoji de 16 devant le texte (4 de marge), de 32 s'il est seul.
    let font = egui::FontId::proportional(if calque { 14.0 } else { t.typography.body });
    let line = if calque { BUBBLE_LINE } else { super::emoji::row_height(ui, &font) };
    let side = match (calque, text.is_empty()) {
        (true, true) => 32.0,
        (true, false) => 16.0,
        (false, _) => line,
    };
    let pad = egui::vec2((t.spacing.item_x * 1.5).round(), t.spacing.item_x);
    let lead = match (img.is_some(), calque, text.is_empty()) {
        (false, ..) | (true, true, true) => 0.0,
        (true, true, false) => side + 4.0,
        (true, false, _) => side + t.spacing.item_y,
    };
    let ink = if hint { t.colors.muted } else { t.colors.text };
    let (mut job, spots) = super::emoji::job(ui, text, &font, ink);
    let (width, rows) = if calque { (max_width.min(BUBBLE_WIDTH) - 2.0 * pad.x - 2.0, BUBBLE_ROWS_CALQUE) } else { (max_width - 2.0 * pad.x, BUBBLE_ROWS) };
    job.wrap = egui::text::TextWrapping { max_width: width.max(side), max_rows: rows, break_anywhere: false, overflow_character: Some('…') };
    if calque {
        for sec in &mut job.sections {
            sec.format.line_height = Some(BUBBLE_LINE);
        }
    }
    match job.sections.first_mut() {
        Some(first) => first.leading_space += lead,
        // Emoji seul : une ligne vide de sa hauteur.
        None => job.append("", lead, egui::TextFormat { font_id: font.clone(), line_height: calque.then_some(BUBBLE_LINE), ..Default::default() }),
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let lone = if calque && img.is_some() && text.is_empty() { side } else { 0.0 };
    let size = egui::vec2(galley.size().x.max(lead).max(lone), galley.size().y.max(line).max(lone)) + 2.0 * pad;
    let rect = Rect::from_min_size(at, size);
    if !ui.is_rect_visible(rect.expand(3.0 * t.spacing.item_x)) {
        return Some(rect);
    }
    let fill = bubble_fill(t, base, themed);
    let stroke = Stroke::new(t.shapes.border.max(1.0), bubble_edge(t, base, themed));
    let p = ui.painter();
    let radius = bubble_radius(t);
    if calque {
        let shadow = t.shadow_low();
        if shadow.color.a() > 0 {
            p.add(shadow.as_shape(rect, radius));
        }
    }
    // Les deux petits ronds qui relient la bulle à l'avatar : calqués, de 20 en (10, -8) et de 10 en
    // (-3, -15) du coin de la bulle (valeurs relevées sur le client) ; ailleurs, les ronds d'avant.
    let u = t.spacing.item_x;
    let (big, small) = if calque {
        ((at + egui::vec2(20.0, 2.0), 10.0), (at + egui::vec2(2.0, -10.0), 5.0))
    } else {
        ((at + egui::vec2(2.2 * u, -0.1 * u), 1.05 * u), (at + egui::vec2(0.2 * u, -1.5 * u), 0.55 * u))
    };
    for (center, r) in [small, big] {
        p.circle(center, r, fill, stroke);
    }
    p.rect(rect, radius, fill, stroke, egui::StrokeKind::Inside);
    // Le grand rond se fond dans la bulle : son bord intérieur est recouvert.
    let cover = if calque { big.0 + egui::vec2(0.0, stroke.width) } else { at + egui::vec2(2.2 * u, 0.1 * u + stroke.width) };
    p.circle_filled(cover, big.1 - stroke.width, fill);
    let pos = rect.min + pad;
    if let Some(img) = img {
        // Devant le texte : centré sur la première ligne.
        let lift = ((line - side) / 2.0).max(0.0);
        super::emoji::paint(ui, Rect::from_min_size(pos + egui::vec2(0.0, lift), egui::Vec2::splat(side)), img);
    }
    super::emoji::paint_spots(ui, pos, &galley, &spots);
    p.galley(pos, galley, ink);
    Some(rect)
}

/// Rayon de la bulle de statut : 16 calqués, celui des cartes ailleurs ; le voile de survol de ma
/// bulle prend le même.
fn bubble_radius(t: &Tokens) -> egui::CornerRadius {
    if t.calque() { egui::CornerRadius::same(16) } else { t.r_card() }
}

/// Geste fait sur ma bulle de statut : la fenêtre du statut, ou l'effacement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum BubbleGesture {
    #[default]
    Edit,
    Clear,
}

fn bubble_gesture_id() -> Id {
    Id::unique("ferrocord.profils.bulle-geste")
}

/// Geste fait sur ma bulle à cette image ou à la précédente, une seule fois.
pub(super) fn take_bubble_gesture(ctx: &egui::Context) -> Option<BubbleGesture> {
    ctx.data_mut(|d| d.remove_temp::<BubbleGesture>(bubble_gesture_id()))
}

fn own_bubble_id() -> Id {
    Id::unique("ferrocord.profils.bulle-statut")
}

fn own_bubble_edit_id() -> Id {
    Id::unique("ferrocord.profils.bulle-statut.modifier")
}

/// Bouton « effacer » qui paraît sur ma bulle au survol.
pub(super) fn own_bubble_clear_id() -> Id {
    Id::unique("ferrocord.profils.bulle-statut.effacer")
}

/// Côté des deux boutons qui paraissent sur ma bulle au survol.
const BUBBLE_BUTTON: f32 = 24.0;

/// Rend ma bulle de statut `rect` interactive (carte du compte et ma propre
/// carte) : un clic ouvre la fenêtre du statut ; au survol, un voile léger et
/// deux boutons de 24 (modifier, effacer) posés sur son bord haut, nommés pour
/// les lecteurs d'écran. `set` : un statut est défini (sinon `rect` est
/// l'invitation et n'a ni bouton ni effacement) ; `can_write` : les réglages
/// sont prêts à recevoir une écriture. Le geste est repris par
/// [`take_bubble_gesture`].
pub(super) fn own_bubble_ui(ui: &mut egui::Ui, t: &Tokens, lang: Lang, rect: Rect, set: bool, can_write: bool) {
    use crate::i18n::table::quick::t as qt;
    let edit_tip = if set { qt::EDIT_CUSTOM_STATUS } else { qt::SET_CUSTOM_STATUS }.get(lang);
    let clear_tip = qt::CLEAR_CUSTOM_STATUS.get(lang);
    let (body_id, edit_id, clear_id) = (own_bubble_id(), own_bubble_edit_id(), own_bubble_clear_id());
    let bar = Rect::from_min_size(egui::pos2(rect.right() - 2.0 * BUBBLE_BUTTON - 2.0, rect.top() - BUBBLE_BUTTON / 2.0), egui::vec2(2.0 * BUBBLE_BUTTON + 2.0, BUBBLE_BUTTON));
    let focused = ui.memory(|m| m.has_focus(body_id) || m.has_focus(edit_id) || m.has_focus(clear_id));
    let hot = set && (ui.rect_contains_pointer(rect.union(bar)) || focused);
    let mut gesture = None;
    // La bulle d'abord : les boutons, posés après, passent devant et reçoivent leurs clics.
    let body = ui.interact(rect, body_id, Sense::click());
    body.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, edit_tip));
    if body.hovered() || body.has_focus() {
        // Voile de 4 % de l'encre sur la bulle survolée.
        ui.painter().rect_filled(rect, bubble_radius(t), t.colors.text_strong.gamma_multiply(0.04));
    }
    if body.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        gesture = Some(BubbleGesture::Edit);
    }
    if hot {
        let slot = |i: f32| Rect::from_min_size(bar.min + egui::vec2(i * (BUBBLE_BUTTON + 2.0), 0.0), egui::Vec2::splat(BUBBLE_BUTTON));
        let r = t.r_row();
        ui.painter().rect(bar.expand(1.0), r, t.highest_fill(t.colors.bg3), Stroke::new(1.0, t.edge_muted()), egui::StrokeKind::Inside);
        for (i, id, icon, tip, enabled, what) in [(0.0, edit_id, Icon::Pencil, edit_tip, true, BubbleGesture::Edit), (1.0, clear_id, Icon::Close, clear_tip, can_write, BubbleGesture::Clear)] {
            let rect = slot(i);
            let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
            let lit = enabled && (resp.hovered() || resp.has_focus());
            if lit {
                ui.painter().rect_filled(rect, r, t.tint_subtle());
            }
            let ink = if lit { t.colors.text_strong } else { t.colors.muted };
            icons::paint(icon, ui.painter(), Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)), ink.gamma_multiply(if enabled { 1.0 } else { 0.45 }));
            if enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                gesture = Some(what);
            }
        }
    }
    if let Some(g) = gesture {
        ui.ctx().data_mut(|d| d.insert_temp(bubble_gesture_id(), g));
        ui.ctx().request_repaint();
    }
}

/// Couleur de marque d'un service de comptes liés (fond de sa pastille).
fn service_color(kind: &str) -> Option<u32> {
    Some(match kind {
        "amazon-music" => 0x25d1da,
        "battlenet" => 0x148eff,
        "bluesky" => 0x0085ff,
        "bungie" => 0x0075bb,
        "crunchyroll" => 0xf47521,
        "ebay" => 0xe53238,
        "epicgames" => 0x2f2d2e,
        "facebook" => 0x1877f2,
        "github" => 0x24292f,
        "instagram" => 0xe4405f,
        "leagueoflegends" | "riotgames" => 0xd32936,
        "mastodon" => 0x6364ff,
        "paypal" => 0x003087,
        "playstation" | "playstation-stg" => 0x003791,
        "reddit" => 0xff4500,
        "roblox" => 0x393b3d,
        "samsung" => 0x1428a0,
        "skype" => 0x00aff0,
        "soundcloud" => 0xff5500,
        "spotify" => 0x1db954,
        "steam" => 0x1b2838,
        "tiktok" => 0x010101,
        "twitch" => 0x9146ff,
        "twitter" => 0x0f1419,
        "xbox" => 0x107c10,
        "youtube" => 0xff0000,
        _ => return None,
    })
}

/// Nom affiché du service d'un compte lié.
pub(super) fn service_name(lang: Lang, kind: &str) -> String {
    if kind == "domain" { pt::DOMAIN.get(lang).to_string() } else { service(kind).unwrap_or(kind).to_string() }
}

/// Pastille ronde d'un service dans `rect` : sa couleur de marque et son
/// initiale (aucun logo de marque n'est embarqué).
pub(super) fn paint_service(p: &egui::Painter, t: &Tokens, rect: Rect, lang: Lang, kind: &str) {
    let fill = service_color(kind).map_or(t.colors.bg3, super::cosmetics::rgb);
    let ink = if crate::theme::contrast_ratio(Color32::WHITE, fill) >= 3.0 { Color32::WHITE } else { Color32::from_rgb(6, 6, 7) };
    p.circle_filled(rect.center(), rect.width() / 2.0, fill);
    let letter: String = service_name(lang, kind).chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    p.text(rect.center(), egui::Align2::CENTER_CENTER, letter, crate::ui::fonts::demi_font((rect.height() * 0.5).round()), ink);
}

/// Comptes connectés en rangée de pastilles rondes : le service et le nom au
/// survol, la page publique au clic quand son adresse se déduit.
pub(super) fn connections_row(ui: &mut egui::Ui, t: &Tokens, lang: Lang, list: &[Connection]) {
    if list.is_empty() {
        return;
    }
    let side = t.layout.small_avatar;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(t.spacing.item_x, t.spacing.item_y);
        for c in list {
            let url = c.url();
            let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), if url.is_some() { Sense::click() } else { Sense::hover() });
            let label = pf::connection(lang, service_name(lang, &c.kind), &c.name);
            resp.widget_info(|| egui::WidgetInfo::labeled(if url.is_some() { egui::Role::Link } else { egui::Role::Label }, true, &label));
            if ui.is_rect_visible(rect) {
                paint_service(ui.painter(), t, rect, lang, &c.kind);
                if resp.hovered() && url.is_some() {
                    ui.painter().circle_stroke(rect.center(), side / 2.0, Stroke::new(t.border().width.max(1.0), t.colors.text_strong));
                }
            }
            let resp = resp.on_hover_text(label);
            if let Some(url) = url
                && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    });
}

/// Geste fait sur un bouton rond de la bannière.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum HeadPick {
    AddFriend,
    Accept,
    /// Annule ma demande, ou refuse celle reçue.
    Cancel,
    /// Retirer l'ami (demande « Oui »).
    Remove,
    /// « … » : le menu de l'utilisateur, au point donné.
    More(Pos2),
}

/// Bouton rond posé sur la bannière (disque sombre, lisible sur toute image).
fn round_button(ui: &mut egui::Ui, t: &Tokens, rect: Rect, id: Id, icon: Icon, tip: &str) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let p = ui.painter();
        if let Some(b) = t.banner_button() {
            // Calqués : noir à 56 % et liseré blanc ; le survol ne change ni le fond ni le liseré (relevé sur le client), le focus clavier est montré par a11y::focus_ring ; icône blanche de 16.
            let r = rect.width() / 2.0;
            p.circle_filled(rect.center(), r, b.fill);
            p.circle_stroke(rect.center(), r - b.stroke.width / 2.0, b.stroke);
            icons::paint(icon, p, Rect::from_center_size(rect.center(), egui::Vec2::splat(b.icon)), b.ink);
        } else {
            let veil = t.media_veil();
            p.circle_filled(rect.center(), rect.width() / 2.0, if hot { mix(veil, Color32::WHITE, 0.18).gamma_multiply(1.0) } else { veil });
            let side = Tokens::icon_side(t.typography.body);
            icons::paint(icon, p, Rect::from_center_size(rect.center(), egui::Vec2::splat(side)), if hot { t.on_media() } else { t.on_media_dim() });
        }
    }
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Côté d'un bouton rond de la bannière et son coin haut droit, pour un en-tête
/// dont le coin haut gauche est `head` et la largeur `width` : calqués, 32 à 8
/// du haut et 12 du bord droit (8 et 8 dans le panneau d'un MP) ; ailleurs, la
/// marge de la carte.
pub(super) fn header_button_place(t: &Tokens, head: Pos2, width: f32, panel: bool) -> (f32, Pos2) {
    match t.banner_button() {
        Some(b) => {
            let (top, right) = if panel { b.inset_panel } else { b.inset_card };
            (b.side, egui::pos2(head.x + width - right, head.y + top))
        }
        None => {
            let pad = t.profile_pad();
            (t.spacing.control_height.max(t.typography.icon), egui::pos2(head.x + width - pad, head.y + pad))
        }
    }
}

impl App {
    /// Relation avec `user_id` telle que le bouton de la bannière la montre ;
    /// `None` : pas de bouton (moi, bot, bloqué, ancien nom à discriminant).
    fn friend_state(&self, user_id: u64) -> Option<Option<RelKind>> {
        if self.store.me.as_ref().is_some_and(|m| m.id == user_id) {
            return None;
        }
        match self.store.relations.relation(user_id).map(|r| r.kind) {
            Some(RelKind::Blocked) => None,
            Some(k @ (RelKind::Friend | RelKind::Incoming | RelKind::Outgoing)) => Some(Some(k)),
            // Demande d'ami par nom : seulement pour le nouveau système de noms, jamais un bot.
            _ => self.store.people.lock().user(user_id).is_some_and(|u| u.discriminator.is_none() && !u.bot && !u.system).then_some(None),
        }
    }

    /// Les deux boutons ronds de la bannière, alignés à droite sous
    /// `top_right` : état d'amitié (avec son menu) et « … » (menu de
    /// l'utilisateur). Hors du flux : ils ne déplacent rien.
    pub(super) fn header_buttons(&self, ui: &mut egui::Ui, t: &Tokens, head: Pos2, width: f32, panel: bool, user_id: u64) -> Option<HeadPick> {
        let lang = self.lang;
        let (side, top_right) = header_button_place(t, head, width, panel);
        let gap = t.spacing.item_x;
        let slot = |n: f32| Rect::from_min_size(egui::pos2(top_right.x - (n + 1.0) * side - n * gap, top_right.y), egui::Vec2::splat(side));
        let mut pick = None;
        let more = round_button(ui, t, slot(0.0), Id::unique(("ferrocord.profils.plus", user_id)), Icon::More, pt::MORE.get(lang));
        if more.clicked() {
            pick = Some(HeadPick::More(more.rect.left_bottom()));
        }
        if let Some(kind) = self.friend_state(user_id) {
            let (icon, tip) = match kind {
                Some(RelKind::Friend) => (Icon::Check, pt::FRIEND_YES),
                Some(RelKind::Outgoing) => (Icon::Clock, pt::FRIEND_SENT),
                Some(RelKind::Incoming) => (Icon::FriendAdd, pt::FRIEND_RECEIVED),
                _ => (Icon::FriendAdd, pt::FRIEND_ADD),
            };
            let resp = round_button(ui, t, slot(1.0), Id::unique(("ferrocord.profils.ami", user_id)), icon, tip.get(lang));
            egui::Popup::menu(&resp).id(Id::unique(("ferrocord.profils.ami.menu", user_id))).show(|ui| {
                let mut line = |ui: &mut egui::Ui, text: Text, icon: Icon, danger: bool, p: HeadPick| {
                    if super::menu::item(ui, t_menu(self), text.get(lang), Some(icon), danger).clicked() {
                        pick = Some(p);
                    }
                };
                match kind {
                    Some(RelKind::Friend) => line(ui, pt::MENU_REMOVE, Icon::Close, true, HeadPick::Remove),
                    Some(RelKind::Outgoing) => line(ui, pt::MENU_CANCEL, Icon::Close, false, HeadPick::Cancel),
                    Some(RelKind::Incoming) => {
                        line(ui, pt::MENU_ACCEPT, Icon::FriendAdd, false, HeadPick::Accept);
                        line(ui, crate::i18n::table::social::t::DECLINE, Icon::Close, false, HeadPick::Cancel);
                    }
                    _ => line(ui, pt::MENU_ADD_FRIEND, Icon::FriendAdd, false, HeadPick::AddFriend),
                }
            });
        }
        pick
    }

    /// Applique un geste des boutons de la bannière : chaque écriture suit
    /// le clic sur la ligne du menu ; retirer un ami demande « Oui ».
    pub(super) fn head_pick(&mut self, ctx: &egui::Context, user_id: u64, seen: super::profile::Seen, name: &str, pick: HeadPick) {
        use crate::state::relations::RelationsCmd;
        match pick {
            HeadPick::More(at) => super::profile_full::open_menu(ctx, user_id, seen, name, at),
            HeadPick::Remove => super::profile_full::ask_relation(ctx, user_id, name, false),
            HeadPick::Accept => self.store.relations_write(RelationsCmd::Accept { user_id }),
            HeadPick::Cancel => self.store.relations_write(RelationsCmd::Remove { user_id }),
            HeadPick::AddFriend => {
                let username = self.store.people.lock().user(user_id).map(|u| u.username.clone());
                if let Some(username) = username {
                    self.store.relations_write(RelationsCmd::AddFriend { username, note: None });
                }
            }
        }
    }

    /// Rangée de badges dans sa pastille arrondie : le téléphone d'abord
    /// quand la personne est en ligne depuis un mobile, puis les badges du
    /// profil (icône ; leur description tant que l'icône n'est pas chargée).
    /// Au survol : l'infobulle détaillée ; au clic : le lien du badge.
    pub(super) fn badges_ui(&self, ui: &mut egui::Ui, t: &Tokens, user_id: u64, s: &Shown) {
        let lang = self.lang;
        let badges = s.profile.as_ref().map(|p| p.badges.as_slice()).unwrap_or_default();
        let mobile = s.presence.as_ref().filter(|p| on_mobile(p));
        if badges.is_empty() && mobile.is_none() {
            return;
        }
        let side = t.profile_badge();
        let m = t.profile_chip_margin();
        // Fond réservé avant le contenu, dessiné à sa taille une fois celle-ci connue.
        let bg = ui.painter().add(egui::Shape::Noop);
        let mut used = Rect::NOTHING;
        egui::Frame::new().inner_margin(m).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(t.spacing.item_y, t.spacing.item_y);
                if let Some(p) = mobile {
                    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::hover());
                    paint_phone(ui.painter(), rect.shrink(side * 0.08), t.status_color(p.status), None);
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, pt::ON_MOBILE.get(lang)));
                    used = used.union(resp.on_hover_text(pt::ON_MOBILE.get(lang)).rect);
                }
                for b in badges {
                    used = used.union(self.badge_ui(ui, t, user_id, s, b).rect);
                }
            });
        });
        if used.is_positive() {
            let rect = Rect::from_min_max(used.min - m.left_top(), used.max + m.right_bottom());
            ui.painter().set(bg, egui::Shape::Rect(egui::epaint::RectShape::new(rect, t.r_row(), tint(t), Stroke::new(t.shapes.border.max(1.0), t.hairline(false)), egui::StrokeKind::Inside)));
        }
    }

    /// La carte de `s` a-t-elle une capsule de badges à montrer ?
    pub(super) fn has_badges(&self, s: &Shown) -> bool {
        s.profile.as_ref().is_some_and(|p| !p.badges.is_empty()) || s.presence.as_ref().is_some_and(on_mobile)
    }

    /// Capsule des badges d'une carte, posée dans la ligne de l'identifiant
    /// comme dans le client : une seule rangée, [`CAPSULE`] badges au plus puis
    /// « +N », dont le clic les montre tous (sur plusieurs rangées au besoin).
    /// Elle passe à la ligne entière si elle ne tient pas au bout de celle-ci.
    pub(super) fn badges_capsule(&self, ui: &mut egui::Ui, t: &Tokens, user_id: u64, s: &Shown) {
        let lang = self.lang;
        let badges = s.profile.as_ref().map(|p| p.badges.as_slice()).unwrap_or_default();
        let mobile = s.presence.as_ref().filter(|p| on_mobile(p));
        let lead = usize::from(mobile.is_some());
        if badges.is_empty() && lead == 0 {
            return;
        }
        let open_id = Id::unique(("ferrocord.profils.badges-dépliés", user_id));
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        let shown = if open || badges.len() <= CAPSULE { badges.len() } else { CAPSULE };
        let more = badges.len() - shown;
        let (side, m, gap) = capsule_metrics(t);
        let calque = t.calque();
        // Calqués : « +N » dans une case de 20 au moins, texte de 14 en 400 ; ailleurs, demi-gras.
        let plus_font = if calque { egui::FontId::proportional(14.0) } else { crate::ui::fonts::demi_font(t.typography.small + 1.0) };
        let plus = (more > 0).then(|| ui.painter().layout_no_wrap(format!("+{more}"), plus_font, t.colors.text));
        let plus_w = plus.as_ref().map_or(0.0, |g| if calque { gap + g.size().x.max(CAPSULE_SIDE) } else { g.size().x + gap + t.spacing.item_y });
        // Calqués : 1 de marge au-dessus et au-dessous de la capsule (rangée de 24).
        let outer = if calque { 1.0 } else { 0.0 };
        let n = shown + lead;
        // Rangées : une seule tant que tout tient dans la carte.
        let room = (ui.max_rect().width() - m.sum().x - plus_w).max(side);
        let per_row = (((room + gap) / (side + gap)).floor() as usize).clamp(1, n.max(1));
        let rows = n.div_ceil(per_row).max(1);
        let cols = n.min(per_row);
        let size = egui::vec2(cols as f32 * side + cols.saturating_sub(1) as f32 * gap + plus_w + m.sum().x, rows as f32 * side + (rows - 1) as f32 * gap + m.sum().y + 2.0 * outer);
        if size.x > ui.available_size_before_wrap().x {
            ui.end_row();
        }
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let rect = rect.shrink2(egui::vec2(0.0, outer));
        let (fill, edge) = if calque { (t.tint_subtle(), t.edge_muted()) } else { (tint(t), t.hairline(false)) };
        ui.painter().rect(rect, t.r_row(), fill, Stroke::new(t.shapes.border.max(1.0), edge), egui::StrokeKind::Inside);
        let slot = |i: usize| Rect::from_min_size(rect.min + m.left_top() + egui::vec2((i % per_row) as f32 * (side + gap), (i / per_row) as f32 * (side + gap)), egui::Vec2::splat(side));
        if let Some(p) = mobile {
            let at = slot(0);
            paint_phone(ui.painter(), at.shrink(side * 0.08), t.status_color(p.status), None);
            let resp = ui.interact(at, ui.scope_id().with("badge-mobile"), Sense::hover());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, pt::ON_MOBILE.get(lang)));
            resp.on_hover_text(pt::ON_MOBILE.get(lang));
        }
        for (i, b) in badges.iter().take(shown).enumerate() {
            let at = slot(i + lead);
            let resp = ui.interact(at, ui.scope_id().with(("badge", i)), Sense::click());
            match b.icon.map(|hash| self.images.get(ImageRef::BadgeIcon { hash }, side)) {
                Some(Image::Ready(tex)) => {
                    ui.painter().add(images::textured(at, egui::CornerRadius::ZERO, tex));
                }
                // Icône pas encore là : sa place, la description reste dans l'infobulle.
                _ => {
                    ui.painter().rect_filled(at.shrink(side * 0.12), t.r_row().at_most(4), t.colors.bg3);
                }
            }
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &b.description));
            self.badge_hover(ui, t, user_id, s, b, resp);
        }
        if let Some(g) = plus {
            // « +N » : au bout de la rangée, centré sur sa hauteur.
            let last = slot(n - 1);
            let width = if calque { g.size().x.max(CAPSULE_SIDE) } else { g.size().x + t.spacing.item_y };
            let at = Rect::from_min_size(egui::pos2(last.right() + gap, last.top()), egui::vec2(width, side));
            let resp = ui.interact(at, ui.scope_id().with("badges-plus"), Sense::click());
            let tip = pt::BADGES_MORE.get(lang);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
            let ink = if resp.hovered() || resp.has_focus() { t.colors.text_strong } else { t.colors.text };
            let x = if calque { at.center().x - g.size().x / 2.0 } else { at.left() };
            ui.painter().galley(egui::pos2(x, at.center().y - g.size().y / 2.0), g, ink);
            if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                ui.data_mut(|d| d.insert_temp(open_id, true));
            }
        }
    }

    /// Fenêtre des badges d'une personne (clic sur un badge de sa carte) :
    /// à gauche ses badges puis ceux qu'elle peut encore obtenir, à droite le
    /// badge choisi, son avancement et ses paliers.
    pub(super) fn badge_window(&self, ctx: &egui::Context) {
        let Some((user_id, picked)) = ctx.data(|d| d.get_temp::<(u64, u64)>(badge_window_id())) else { return };
        let list: Vec<DirBadge> = self.store.people.lock().profiles().directory(user_id).iter().filter(|d| !d.hidden).cloned().collect();
        if list.is_empty() {
            ctx.data_mut(|d| d.remove_temp::<(u64, u64)>(badge_window_id()));
            return;
        }
        let t = self.theme.clone();
        let lang = self.lang;
        let mut pick = picked;
        let cell = (t.layout.profile_avatar * 0.5).round();
        let gap = t.spacing.item_y;
        let left = 4.0 * cell + 3.0 * gap;
        let width = (ctx.content_rect().width() - 4.0 * t.spacing.card_pad).clamp(left * 1.5, left * 3.6);
        let out = crate::ui::widgets::sheet(ctx, &t, badge_window_id().with("fenêtre"), width, pt::BADGES.get(lang), crate::i18n::t::CLOSE_TIP.get(lang), |ui| {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(left, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(left);
                    self.badge_grid(ui, &t, &list, true, cell, &mut pick);
                    if list.iter().any(|d| !d.owned) {
                        ui.add_space(t.spacing.item_x);
                        heading(ui, &t, pt::BADGES_UNLOCKABLE.get(lang));
                        ui.add_space(gap);
                        self.badge_grid(ui, &t, &list, false, cell, &mut pick);
                    }
                });
                ui.add_space(t.spacing.card_pad);
                ui.vertical(|ui| {
                    if let Some(d) = list.iter().find(|d| d.id == pick).or(list.first()) {
                        self.badge_detail(ui, &t, d);
                    }
                });
            });
        });
        if out.closed {
            ctx.data_mut(|d| d.remove_temp::<(u64, u64)>(badge_window_id()));
        } else if pick != picked {
            ctx.data_mut(|d| d.insert_temp(badge_window_id(), (user_id, pick)));
        }
    }

    /// Cases des badges obtenus (`owned`) ou à obtenir ; un clic choisit le badge.
    fn badge_grid(&self, ui: &mut egui::Ui, t: &Tokens, list: &[DirBadge], owned: bool, cell: f32, pick: &mut u64) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::splat(t.spacing.item_y);
            for d in list.iter().filter(|d| d.owned == owned) {
                let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(cell), Sense::click());
                let on = d.id == *pick;
                let fill = if on || resp.hovered() || resp.has_focus() { t.colors.selected } else { tint(t) };
                ui.painter().rect(rect, t.r_row(), fill, Stroke::new(t.shapes.border.max(1.0), if on { t.colors.accent } else { t.hairline(false) }), egui::StrokeKind::Inside);
                let inner = rect.shrink((cell * 0.2).round());
                paint_dir_art(ui, &self.images, inner, d.small_icon(), None);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &d.name));
                if resp.on_hover_text(&d.name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *pick = d.id;
                }
            }
        });
    }

    /// Détail d'un badge : image, nom et palier, ce que Discord en dit et la
    /// date d'obtention, puis l'avancement, la description et les paliers.
    fn badge_detail(&self, ui: &mut egui::Ui, t: &Tokens, d: &DirBadge) {
        let lang = self.lang;
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = t.spacing.item_y / 2.0;
            dir_art(ui, &self.images, d.best_art(), d.small_icon(), (t.layout.profile_avatar * 1.4).round());
            ui.add_space(t.spacing.item_y);
            dir_title(ui, t, d);
            let mut line = d.info.clone();
            if d.owned
                && let Some(ms) = d.unlocked_at()
            {
                let unlocked = pf::unlocked(lang, time::long_date(lang, ms));
                line = if line.is_empty() { unlocked } else { format!("{line} • {unlocked}") };
            }
            if !line.is_empty() {
                ui.add(egui::Label::new(RichText::new(line).small().color(t.colors.muted)).wrap());
            }
        });
        if d.progress.is_none() && d.description.is_empty() && d.tiers.is_empty() {
            return;
        }
        ui.add_space(t.spacing.item_x);
        egui::Frame::new().fill(tint(t)).corner_radius(t.r_row()).inner_margin(t.spacing.item_x).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = t.spacing.item_y;
            if let Some(p) = d.progress.as_ref().filter(|_| d.next.is_some()) {
                heading(ui, t, pt::BADGE_PROGRESS.get(lang));
                if !p.helper.is_empty() {
                    ui.label(RichText::new(&p.helper).color(t.colors.text));
                }
                let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (t.spacing.item_y * 0.75).max(4.0)), Sense::hover());
                let done = ((p.current - p.floor) as f32 / (p.threshold - p.floor).max(1) as f32).clamp(0.0, 1.0);
                let r = bar.height() / 2.0;
                ui.painter().rect_filled(bar, r, t.colors.bg3);
                ui.painter().rect_filled(Rect::from_min_size(bar.min, egui::vec2(bar.width() * done, bar.height())), r, t.colors.accent);
                ui.add_space(t.spacing.item_y);
            }
            if !d.description.is_empty() {
                ui.add(egui::Label::new(RichText::new(&d.description).color(t.colors.text)).wrap());
            }
            if d.tiers.is_empty() {
                return;
            }
            ui.add_space(t.spacing.item_y);
            let icon = (t.layout.profile_avatar * 0.45).round();
            let col = icon * 2.4;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(t.spacing.item_y, t.spacing.item_x);
                for tier in &d.tiers {
                    ui.allocate_ui_with_layout(egui::vec2(col, 0.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                        ui.set_width(col);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        dir_art(ui, &self.images, tier.small(), None, icon);
                        // Palier pas encore atteint : textes estompés.
                        let (name, sub) = if tier.owned { (t.colors.text_strong, t.colors.muted) } else { (t.colors.muted, t.colors.faint) };
                        if !tier.name.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&tier.name).small().family(crate::ui::fonts::demi()).strong().color(name)).wrap());
                        }
                        if !tier.milestone.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&tier.milestone).small().color(sub)).wrap());
                        }
                    });
                }
            });
        });
    }

    /// Infobulle détaillée d'un badge, et son lien au clic.
    fn badge_hover(&self, ui: &egui::Ui, t: &Tokens, user_id: u64, s: &Shown, b: &ProfileBadge, resp: egui::Response) -> egui::Response {
        // Badge connu du répertoire : son palier dans l'infobulle, la fenêtre des badges au clic.
        let dir = if resp.hovered() || resp.clicked() { dir_find(self.store.people.lock().profiles().directory(user_id), b).cloned() } else { None };
        let resp = resp.on_hover_ui(|ui| match &dir {
            Some(d) => dir_tip_ui(ui, t, &self.images, d),
            None => {
                let tip = badge_tip(self.lang, b, user_id, s.profile.as_deref(), self.store.now());
                badge_tip_ui(ui, t, &self.images, b, &tip);
            }
        });
        if let Some(d) = &dir {
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                ui.data_mut(|x| x.insert_temp(badge_window_id(), (user_id, d.id)));
            }
            return resp;
        }
        match &b.link {
            Some(link) => {
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                }
                resp
            }
            None => resp,
        }
    }

    fn badge_ui(&self, ui: &mut egui::Ui, t: &Tokens, user_id: u64, s: &Shown, b: &ProfileBadge) -> egui::Response {
        let side = t.profile_badge();
        let icon = b.icon.map(|hash| ImageRef::BadgeIcon { hash });
        let resp = match icon.map(|i| self.images.get(i, side)) {
            Some(Image::Ready(tex)) => {
                let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::click());
                ui.painter().add(images::textured(rect, egui::CornerRadius::ZERO, tex));
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &b.description));
                resp
            }
            _ => ui.add(egui::Label::new(RichText::new(&b.description).small().color(t.colors.text)).sense(Sense::click())),
        };
        self.badge_hover(ui, t, user_id, s, b, resp)
    }

    /// « avatars empilés + N amis en commun • N serveurs en commun », en
    /// gris : chaque partie ouvre l'onglet correspondant du profil complet.
    /// `lead` : écart posé avant, seulement s'il y a quelque chose à montrer.
    /// `panel` : le panneau de profil d'un MP, où le client garde un texte plus petit
    /// que sur la carte (calqués seulement).
    pub(super) fn mutuals_ui(&self, ui: &mut egui::Ui, t: &Tokens, s: &Shown, lead: f32, panel: bool) -> Option<Tab> {
        let lang = self.lang;
        let p = s.profile.as_ref()?;
        let servers = p.mutual_guilds.as_ref().map(Vec::len).filter(|n| *n > 0);
        let friends = p.friends_count().filter(|n| *n > 0);
        if servers.is_none() && friends.is_none() {
            return None;
        }
        ui.add_space(lead);
        // Calqués : texte de 14 sur 18 (12 sur 16 dans le panneau d'un MP), avatars de 16, 4 entre les
        // avatars et le texte, 6 entre les parties, 4 de marge en haut et en bas (valeurs relevées sur
        // le client).
        let calque = t.calque();
        let (text_size, text_line) = mutuals_text(t, panel);
        if calque {
            ui.add_space(4.0);
        }
        let faces: Vec<(Avatar, String)> = {
            let people = self.store.people.lock();
            let ids = p.mutual_friends.as_deref().unwrap_or_default();
            ids.iter().filter_map(|id| people.user(*id).map(|u| (u.avatar, u.display_name().to_string()))).take(STACKED).collect()
        };
        let mut out = None;
        let ink = |text: String| if calque { RichText::new(text).size(text_size).line_height(Some(text_line)) } else { RichText::new(text).small() };
        let mut link = |ui: &mut egui::Ui, text: String, tab: Tab| {
            let resp = ui.add(egui::Label::new(ink(text).color(t.colors.muted)).extend().sense(Sense::click()));
            if resp.hovered() {
                let y = resp.rect.bottom() - 1.0;
                ui.painter().hline(resp.rect.x_range(), y, Stroke::new(1.0, t.colors.muted));
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                out = Some(tab);
            }
        };
        // Les deux parties sur une ligne, séparées par un point ; si la carte est trop
        // étroite : deux lignes, le point au bout de la première.
        let (gap, after_faces) = if calque { (6.0, 4.0) } else { (t.spacing.item_y * 1.5, t.spacing.item_y * 1.5) };
        let side = if calque { 16.0 } else { Tokens::icon_side(t.typography.body) };
        let step = (side * 0.7).round();
        let stack = if friends.is_some() && t.avatars_shown() && !faces.is_empty() { side + step * (faces.len() - 1) as f32 + after_faces } else { 0.0 };
        let small = if calque { egui::FontId::proportional(text_size) } else { egui::TextStyle::Small.resolve(ui.style()) };
        let wide = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), small.clone(), t.colors.muted).size().x;
        let one_line = match (friends, servers) {
            (Some(f), Some(s)) => stack + wide(&pp::friends(lang, f as u64)) + gap + wide("•") + gap + wide(&pp::servers(lang, s as u64)) <= ui.available_width(),
            _ => true,
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if let Some(n) = friends {
                if stack > 0.0 {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(stack - after_faces, side), Sense::hover());
                    for (i, (avatar, name)) in faces.iter().enumerate() {
                        let slot = super::util::pixel_square(ui, rect.min + egui::vec2(step * i as f32, 0.0), side);
                        super::util::paint_avatar(ui, &self.images, t, slot, avatar, name);
                    }
                    // Les avatars sont plus près du texte que les parties entre elles.
                    ui.spacing_mut().item_spacing.x = after_faces;
                }
                link(ui, pp::friends(lang, n as u64), Tab::Friends);
                ui.spacing_mut().item_spacing.x = gap;
            }
            if let Some(n) = servers {
                if friends.is_some() {
                    // Le point reste au bout de la première ligne, comme dans le client.
                    ui.label(ink("•".into()).color(t.colors.faint));
                    if !one_line {
                        ui.end_row();
                    }
                }
                link(ui, pp::servers(lang, n as u64), Tab::Servers);
            }
        });
        if calque {
            ui.add_space(4.0);
        }
        out
    }
}

/// Corps et hauteur de ligne du texte « en commun » : calqués, 14 sur 18 sur la carte et 12 sur 16
/// dans le panneau d'un MP ; ailleurs, le petit texte du thème (hauteur de ligne laissée au texte).
pub(super) fn mutuals_text(t: &Tokens, panel: bool) -> (f32, f32) {
    match (t.calque(), panel) {
        (true, true) => (12.0, 16.0),
        (true, false) => (14.0, 18.0),
        (false, _) => (t.typography.small, 0.0),
    }
}

/// Jetons des lignes d'un menu ouvert depuis une carte à thème : ceux de
/// l'application (le menu n'est pas posé sur le dégradé du profil).
fn t_menu(app: &App) -> &Tokens {
    &app.theme
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::ImageHash;

    fn ms(y: i32, m: u32, d: u32) -> i64 {
        chrono::Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).single().map(|d| d.timestamp_millis()).unwrap_or_else(|| panic!("date"))
    }

    /// Boutons ronds de la bannière : 32 à 8 du haut et 12 du bord droit de la carte (8 et 8 dans
    /// le panneau d'un MP), calqués ; la marge de la carte ailleurs. Icône blanche sur un disque
    /// noir à 56 % : au moins 3:1 sur du blanc comme sur du noir.
    #[test]
    fn banner_buttons_sit_where_the_client_puts_them() {
        use crate::theme::Preset;
        let head = egui::pos2(100.0, 50.0);
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            let (side, right_top) = header_button_place(&t, head, 300.0, false);
            // Rectangle du bouton « ⋯ » : (300 − 12 − 32, 8) depuis le coin de la carte.
            let rect = Rect::from_min_size(egui::pos2(right_top.x - side, right_top.y), egui::Vec2::splat(side));
            assert_eq!((rect.min - head).to_pos2(), egui::pos2(256.0, 8.0), "{}", p.key());
            assert_eq!(side, 32.0);
            let (_, panel) = header_button_place(&t, head, 300.0, true);
            assert_eq!(panel - head, egui::vec2(292.0, 8.0), "{}", p.key());
            let b = t.banner_button().unwrap_or_else(|| panic!("{}", p.key()));
            let over = |bg: Color32| {
                let a = f32::from(b.fill.a()) / 255.0;
                let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
                Color32::from_rgb(mix(b.fill.r(), bg.r()), mix(b.fill.g(), bg.g()), mix(b.fill.b(), bg.b()))
            };
            for bg in [Color32::WHITE, Color32::BLACK] {
                let ratio = crate::theme::contrast_ratio(b.ink, over(bg));
                assert!(ratio >= 3.0, "{} : icône sur {bg:?} : {ratio:.2}", p.key());
            }
        }
        let rouille = Preset::Rouille.tokens();
        let (side, at) = header_button_place(&rouille, head, 300.0, false);
        assert_eq!(at - head, egui::vec2(300.0 - rouille.profile_pad(), rouille.profile_pad()));
        assert_eq!(side, rouille.spacing.control_height.max(rouille.typography.icon));
    }

    fn badge(id: &str, description: &str) -> ProfileBadge {
        ProfileBadge { id: id.into(), description: description.into(), icon: ImageHash::parse("0123456789abcdef0123456789abcdef"), simple: None, link: None }
    }

    #[test]
    fn profile_badges_find_their_directory_entry() {
        let hash = |c: char| ContentHash::parse(&c.to_string().repeat(64));
        let dir = |id: u64, name: &str, simple: Option<ContentHash>| DirBadge {
            id,
            name: name.into(),
            description: String::new(),
            info: String::new(),
            icon: None,
            simple,
            art: None,
            owned: true,
            hidden: false,
            obtained_at: None,
            current: None,
            next: None,
            tier_at: Vec::new(),
            tiers: Vec::new(),
            progress: None,
        };
        let list = [dir(21, "Variété de jeux", hash('a')), dir(7, "Balance HypeSquad", None), dir(30, "Inconnu", hash('b')), dir(5, "Bravoure HypeSquad", None)];
        let found = |b: &ProfileBadge| dir_find(&list, b).map(|d| d.id);
        // Identifiant relevé, puis la même icône vectorielle, puis les mêmes mots.
        assert_eq!(found(&badge("game_variety", "x")), Some(21));
        assert_eq!(found(&badge("hypesquad_house_3", "HypeSquad Balance")), Some(7));
        assert_eq!(found(&ProfileBadge { simple: hash('b'), ..badge("nouveau", "Autre nom") }), Some(30));
        assert_eq!(found(&badge("hypesquad_house_1", "hypesquad bravoure")), Some(5));
        assert_eq!(found(&badge("staff", "Équipe Discord")), None);
        assert_eq!(found(&badge("vide", "")), None);
        // Illustration plus large que haute : entière, centrée, jamais déformée.
        let square = Rect::from_min_size(egui::pos2(10.0, 10.0), egui::Vec2::splat(100.0));
        let wide = contained(square, egui::vec2(156.0, 100.0));
        assert!((wide.width() - 100.0).abs() < 0.01 && (wide.height() - 64.1).abs() < 0.1 && wide.center() == square.center());
        assert_eq!(contained(square, egui::vec2(72.0, 72.0)), square);
        assert_eq!(contained(square, egui::Vec2::ZERO), square);
    }

    /// Identifiant d'un compte créé à cet instant.
    fn born(at_ms: i64) -> u64 {
        ((at_ms - crate::state::model::DISCORD_EPOCH as i64) as u64) << 22
    }

    /// Texte de l'ancienneté : années et mois pleins, comme la capture
    /// (compte du 4 mars 2018 vu le 15 novembre 2026 : « 8 ans, 8 mois »).
    #[test]
    fn tenure_counts_full_years_and_months() {
        let from = ms(2018, 3, 4);
        assert_eq!(tenure(Lang::Fr, from, ms(2026, 11, 15)), "8 ans, 8 mois");
        assert_eq!(tenure(Lang::En, from, ms(2026, 11, 15)), "8 years, 8 months");
        assert_eq!(tenure(Lang::Fr, from, ms(2026, 11, 3)), "8 ans, 7 mois", "le mois n'est pas révolu");
        assert_eq!(tenure(Lang::Fr, from, ms(2019, 3, 4)), "1 an");
        assert_eq!(tenure(Lang::En, from, ms(2019, 4, 20)), "1 year, 1 month");
        assert_eq!(tenure(Lang::Fr, from, ms(2018, 6, 4)), "3 mois");
        assert_eq!(tenure(Lang::Fr, from, ms(2018, 3, 16)), "12 jours");
        assert_eq!(tenure(Lang::En, from, ms(2018, 3, 5)), "1 day");
        assert_eq!(tenure(Lang::Fr, from, from), "0 jour");
        // Horloge en retard sur l'identifiant : jamais négatif.
        assert_eq!(tenure(Lang::Fr, from, from - 86_400_000 * 40), "0 jour");
        assert_eq!(tenure(Lang::Fr, i64::MAX, 0), "");
    }

    /// Infobulle : catégorie, palier, détail, d'après le badge et le profil.
    #[test]
    fn badge_tip_follows_the_badge_kind() {
        let now = ms(2026, 11, 15);
        let user = born(ms(2018, 3, 4));
        let p = Profile { premium_since: Some(ms(2020, 2, 1)), premium_guild_since: Some(ms(2021, 6, 1)), ..Default::default() };
        let tip = |b: &ProfileBadge, p: Option<&Profile>| badge_tip(Lang::Fr, b, user, p, now);
        // Ancienneté du compte : la description de Discord en catégorie, la durée calculée.
        let age = tip(&badge("account_age_8", "Ancienneté du compte"), Some(&p));
        assert_eq!(age, BadgeTip { category: Some("Ancienneté du compte".into()), tier: None, detail: "8 ans, 8 mois".into(), more: Vec::new() });
        assert!(is_account_age(&badge("inconnu", " Account Age ")) && !is_account_age(&badge("premium_tenure_12_month_v2", "x")));
        // Nitro à paliers : le palier vient de l'identifiant, la date du profil.
        let nitro = tip(&badge("premium_tenure_24_month_v2", "Earned on 1 Feb 2022. 2 years: Diamond"), Some(&p));
        assert_eq!((nitro.category.as_deref(), nitro.tier.as_deref()), (Some("Abonné depuis"), Some("Diamant")));
        assert_eq!(nitro.detail, time::long_date(Lang::Fr, ms(2020, 2, 1)));
        assert_eq!(badge_tip(Lang::En, &badge("premium_tenure_72_month", "x"), user, Some(&p), now).tier.as_deref(), Some("Opal"));
        // Sans date dans le profil : la description de Discord, palier gardé.
        let bare = tip(&badge("premium_tenure_1_month_v2", "Gagné le 1 janv. 2024"), None);
        assert_eq!(bare, BadgeTip { category: None, tier: Some("Bronze".into()), detail: "Gagné le 1 janv. 2024".into(), more: vec!["Palier 1 sur 8".into()] });
        // Rang dans l'échelle ; le palier suivant seulement s'il est à venir.
        assert_eq!(nitro.more, ["Palier 5 sur 8"]);
        let recent = Profile { premium_since: Some(ms(2025, 1, 1)), premium_guild_since: Some(ms(2026, 9, 1)), ..Default::default() };
        let next = tip(&badge("premium_tenure_12_month_v2", "x"), Some(&recent));
        assert_eq!(next.more, ["Palier 4 sur 8".to_string(), format!("Prochain palier\u{a0}: Diamant, le {}", time::long_date(Lang::Fr, ms(2027, 1, 1)))]);
        let lvl = tip(&badge("guild_booster_lvl2", "x"), Some(&recent));
        assert_eq!(lvl.tier.as_deref(), Some("Niveau 2"));
        assert_eq!(lvl.more, ["Palier 2 sur 9".to_string(), format!("Prochain palier\u{a0}: Niveau 3, le {}", time::long_date(Lang::Fr, ms(2026, 12, 1)))]);
        assert_eq!(tip(&badge("guild_booster_lvl9", "x"), Some(&p)).more, ["Palier 9 sur 9"]);
        assert_eq!(tip(&badge("premium_tenure_7_month", "d"), None).tier, None, "palier inconnu : pas de nom inventé");
        // Nitro simple et boost : la catégorie et la date.
        let sub = tip(&badge("premium", "Abonné depuis le 1 févr. 2020"), Some(&p));
        assert_eq!((sub.category.as_deref(), sub.tier.as_deref()), (Some("Abonné depuis"), None));
        let boost = tip(&badge("guild_booster_lvl3", "Booste depuis…"), Some(&p));
        assert_eq!((boost.category.as_deref(), boost.detail.as_str()), (Some("Boost de serveur depuis"), time::long_date(Lang::Fr, ms(2021, 6, 1)).as_str()));
        assert_eq!(tip(&badge("guild_booster_lvl3", "Booste depuis…"), None), BadgeTip { category: None, tier: None, detail: "Booste depuis…".into(), more: Vec::new() });
        // Tout autre badge : sa description, telle que Discord la donne.
        assert_eq!(tip(&badge("hypesquad_house_2", "HypeSquad Brilliance"), Some(&p)), BadgeTip { category: None, tier: None, detail: "HypeSquad Brilliance".into(), more: Vec::new() });
    }

    /// L'infobulle peint la catégorie, le palier en capitales et le détail.
    #[test]
    fn badge_tooltip_paints_category_tier_and_detail() {
        let ctx = egui::Context::default();
        let images = Images::disabled(ctx.clone());
        let t = Tokens::default();
        let b = badge("premium_tenure_24_month_v2", "x");
        let tip = BadgeTip { category: Some("Abonné depuis".into()), tier: Some("Diamant".into()), detail: "1er février 2020".into(), more: Vec::new() };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| badge_tip_ui(ui, &t, &images, &b, &tip));
        out.textures_delta.clear();
        let mut texts = Vec::new();
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                texts.push(t.galley.job.text.clone());
            }
        }
        assert_eq!(texts, ["Abonné depuis", "DIAMANT", "1er février 2020"]);
    }

    #[test]
    fn mobile_presence_is_read_from_the_client_status() {
        use crate::state::people::ClientStatus;
        let p = |status, client| Presence { status, client, activities: Vec::new() };
        let mobile = ClientStatus { mobile: Some(Status::Dnd), ..Default::default() };
        assert!(on_mobile(&p(Status::Dnd, mobile)) && mobile_only(&p(Status::Dnd, mobile)));
        let both = ClientStatus { mobile: Some(Status::Online), desktop: Some(Status::Online), ..Default::default() };
        assert!(on_mobile(&p(Status::Online, both)) && !mobile_only(&p(Status::Online, both)));
        assert!(!on_mobile(&p(Status::Offline, mobile)) && !on_mobile(&p(Status::Online, ClientStatus::default())));
        // Plateformes : ordinateur, navigateur, mobile ; aucune hors ligne.
        assert_eq!(platforms(&p(Status::Online, both)), [true, false, true]);
        assert_eq!(platforms(&p(Status::Dnd, mobile)), [false, false, true]);
        let web = ClientStatus { web: Some(Status::Idle), desktop: Some(Status::Offline), ..Default::default() };
        assert_eq!(platforms(&p(Status::Idle, web)), [false, true, false]);
        assert_eq!(platforms(&p(Status::Offline, both)), [false; 3]);
    }

    fn custom(state: Option<&str>) -> Activity {
        use crate::state::people::ActivityKind;
        Activity { kind: ActivityKind::Custom, name: "Custom Status".into(), details: None, state: state.map(Into::into), emoji: None, start_ms: None, rich: None }
    }

    fn spot(max_width: f32, base: Color32) -> BubbleSpot {
        BubbleSpot { at: egui::pos2(100.0, 100.0), max_width, base, themed: false, hint: false }
    }

    /// Bulle : rien pour un statut vide ; dans les préréglages calqués, deux lignes de 18 au plus et 181
    /// de large au plus ; ailleurs, trois lignes dans la largeur donnée.
    #[test]
    fn bubble_is_clamped_to_two_rows_in_calque_and_three_elsewhere() {
        use crate::theme::Preset;
        let ctx = egui::Context::default();
        for (preset, rows, wide) in [(Preset::Sombre, 2.0, 181.0), (Preset::Clair, 2.0, 181.0), (Preset::Rouille, 3.0, 300.0)] {
            let t = preset.tokens();
            let mut rects = Vec::new();
            ctx.run_ui(egui::RawInput::default(), |ui| {
                for text in [None, Some("Court"), Some("mot ".repeat(200).as_str())] {
                    rects.push(status_bubble(ui, &t, &custom(text), spot(300.0, t.colors.bg1)));
                }
                let row = if t.calque() { BUBBLE_LINE } else { super::super::emoji::row_height(ui, &egui::FontId::proportional(t.typography.body)) };
                let long = rects[2].unwrap_or_else(|| panic!("bulle"));
                let want = rows * row + 2.0 * t.spacing.item_x;
                assert!(long.width() <= wide + 0.5 && long.height() <= want + 1.0, "{}: {long:?} pour {rows} lignes de {row}", preset.key());
                assert!(long.height() > (rows - 1.0) * row + 2.0 * t.spacing.item_x, "{} : le texte long remplit ses lignes", preset.key());
            })
            .textures_delta
            .clear();
            assert!(rects[0].is_none());
            assert!(rects[1].is_some_and(|r| r.width() < 120.0), "la bulle suit un texte court");
        }
    }

    /// Calqués : fond de la surface la plus haute du client dans Sombre, Onyx et Clair ; la couleur de la
    /// carte éclaircie dans Cendre et sur un profil à thème ; hors calque, les teintes d'avant.
    #[test]
    fn bubble_fill_follows_the_client() {
        use crate::theme::Preset;
        let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        for (preset, want) in [(Preset::Sombre, 0x2c2d32), (Preset::Onyx, 0x17181b), (Preset::Clair, 0xffffff)] {
            let t = preset.tokens();
            assert_eq!(bubble_fill(&t, t.colors.bg1, false), rgb(want), "{}", preset.key());
            assert_ne!(bubble_fill(&t, t.colors.bg1, true), rgb(want), "{} : profil à thème", preset.key());
        }
        let cendre = Preset::Cendre.tokens();
        assert_eq!(bubble_fill(&cendre, cendre.colors.bg1, false), mix(cendre.colors.bg1, cendre.colors.text_strong, BLOCK_TINT));
        let rouille = Preset::Rouille.tokens();
        assert_eq!(bubble_fill(&rouille, rouille.colors.bg1, false), mix(rouille.colors.bg1, Color32::BLACK, 0.45));
    }

    /// Le texte de la bulle (et son invitation, atténuée) se lit sur son fond réel : les quatre calqués,
    /// et les profils à thème sombres et clairs.
    #[test]
    fn bubble_text_is_readable_on_its_real_fill() {
        use crate::theme::{contrast_ratio, Preset, MIN_MUTED, MIN_TEXT};
        for preset in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = preset.tokens();
            let fill = bubble_fill(&t, t.profile_fill(), false);
            assert!(contrast_ratio(t.colors.text, fill) >= MIN_TEXT, "{} : texte {:.2}", preset.key(), contrast_ratio(t.colors.text, fill));
            assert!(contrast_ratio(t.colors.muted, fill) >= MIN_MUTED, "{} : invitation {:.2}", preset.key(), contrast_ratio(t.colors.muted, fill));
        }
        let base = Tokens::default();
        for colors in [[0x5b_6eef, 0x2b_2b2b], [0xff_ffff, 0xff_ffff], [0x00_0000, 0x00_0000], [0xff_ff00, 0x00_00ff], [0x1a_1a2e, 0x16_213e]] {
            let th = super::super::cosmetics::Themed::new(&base, colors);
            for y in [0.0, 80.0, 400.0] {
                let fill = bubble_fill(&th.tokens, th.at(0.0, y), true);
                let got = contrast_ratio(th.tokens.colors.text, fill);
                assert!(got >= MIN_TEXT, "{colors:06x?} à {y} : {got:.2}");
            }
        }
    }

    /// Capsule des badges : calqués, badges de 20, marges de 3 sur 1, écart de 2 ; ailleurs, les cotes de
    /// la carte.
    #[test]
    fn capsule_metrics_follow_the_client_in_calque() {
        use crate::theme::Preset;
        assert_eq!(capsule_metrics(&Preset::Onyx.tokens()), (20.0, egui::Margin::symmetric(3, 1), 2.0));
        let t = Preset::Rouille.tokens();
        assert_eq!(capsule_metrics(&t), (t.profile_badge(), t.profile_chip_margin(), t.spacing.item_y));
    }

    /// Tag de serveur de la carte : calqués, 24 de haut et marges de 8 ; ailleurs, la pastille d'avant.
    #[test]
    fn card_tag_is_24_high_in_calque() {
        use crate::state::cosmetics::GuildTag;
        use crate::theme::Preset;
        let ctx = egui::Context::default();
        let tag = GuildTag::new(1, "ABCD", None).unwrap_or_else(|| panic!("tag"));
        let mut sizes = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for p in [Preset::Sombre, Preset::Rouille] {
                let t = p.tokens();
                sizes.push((super::super::cosmetics::TagChip::new_card(ui, &t, &tag, t.colors.text).size, super::super::cosmetics::TagChip::new(ui, &t, &tag, t.colors.text).size));
            }
        })
        .textures_delta
        .clear();
        assert_eq!(sizes[0].0.y, 24.0);
        assert!(sizes[0].0.x > 16.0, "marges de 8 de chaque côté du texte");
        assert_eq!(sizes[1].0, sizes[1].1, "hors calque : la pastille d'avant");
    }

    /// Thèmes de profil clairs et sombres : le texte reste lisible sur les
    /// blocs translucides (pastille des badges, bulle de statut) posés sur
    /// le dégradé, à ses deux extrémités.
    #[test]
    fn text_stays_readable_on_tinted_blocks_of_any_profile_theme() {
        use crate::theme::{contrast_ratio, MIN_MUTED, MIN_TEXT};
        let base = Tokens::default();
        for colors in [[0x5b_6eef, 0x2b_2b2b], [0xff_ffff, 0xff_ffff], [0x00_0000, 0x00_0000], [0xff_ff00, 0x00_00ff], [0xff_c0cb, 0xf5_f5dc], [0x1a_1a2e, 0x16_213e], [0x9b_59b6, 0x3b_1d5e]] {
            let th = super::super::cosmetics::Themed::new(&base, colors);
            let t = &th.tokens;
            for y in [0.0, 80.0, 400.0] {
                let under = th.at(0.0, y);
                let block = mix(under, t.colors.text_strong, BLOCK_TINT);
                for (name, fg, min) in [("fort", t.colors.text_strong, MIN_TEXT), ("texte", t.colors.text, MIN_TEXT), ("atténué", t.colors.muted, MIN_MUTED)] {
                    let got = contrast_ratio(fg, block);
                    assert!(got >= min, "{colors:06x?} à {y} : {name} = {got:.2}");
                }
            }
        }
    }
}
