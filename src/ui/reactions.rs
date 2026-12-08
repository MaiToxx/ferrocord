//! Réactions (lot T5) : pastilles sous le message (clic = ajouter ou
//! retirer la sienne), liste de qui a réagi (survol ou clic droit, chargée
//! à la demande), sélecteur d'emojis (`emoji_picker`) pour une nouvelle
//! réaction. Les emojis sont des images (`emoji`).

use super::msg_actions::{Acts, Action, Hit};
use super::App;
use crate::i18n::{p, t as tx, Lang};
use crate::state::model::Message;
use crate::state::social::Emoji;
use crate::state::store::social::Reactors;
use crate::theme::{icons::Icon, Tokens};
use eframe::egui::{self, Id, RichText, Sense};

/// Nom court d'un emoji Unicode (sélecteur de variante ignoré).
pub(super) fn shortcode(text: &str) -> Option<String> {
    crate::state::emoji::shortcode(text)
}

/// Contenu d'une pastille : image de l'emoji (s'il en a une) ou icône, et compte.
struct Pill {
    img: Option<super::emoji::Img>,
    icon: Option<Icon>,
    text: String,
    /// Compte qui vient de changer : texte d'avant, avancement, et sens (vrai : il monte).
    slide: Option<(String, f32, bool)>,
}

/// Marge latérale d'une pastille, et écart entre l'emoji et le compte.
fn pill_pad(t: &Tokens) -> f32 {
    (t.spacing.item_x * 0.75).round()
}

fn pill_font(t: &Tokens) -> egui::FontId {
    crate::ui::fonts::demi_font(t.reaction_count_size())
}

/// Pastille aux mesures du client : haute de 24, emoji de 16, compte demi-gras.
fn pill_size(ui: &egui::Ui, t: &Tokens, p: &Pill) -> egui::Vec2 {
    let pad = pill_pad(t);
    let text = if p.text.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(p.text.clone(), pill_font(t), egui::Color32::PLACEHOLDER).size().x };
    if p.icon.is_some() && p.text.is_empty() {
        return egui::vec2(t.reaction_add_box(pad).1, t.reaction_height());
    }
    let img = if p.img.is_some() || p.icon.is_some() { t.reaction_emoji() + if p.text.is_empty() { 0.0 } else { pad } } else { 0.0 };
    egui::vec2((text + img + 2.0 * pad).round(), t.reaction_height())
}

fn paint_pill(ui: &egui::Ui, t: &Tokens, rect: egui::Rect, p: &Pill, mine: bool, burst: bool, burst_colors: &[[u8; 3]]) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    // Fond, contour et compte : au survol, fondu de 0,1 s dans le client calqué (ailleurs, d'un trait).
    let k = if t.calque() { super::motion::toward(ui.ctx(), egui::Id::unique(("réaction-survol", rect.min.x.to_bits(), rect.min.y.to_bits(), mine, burst)), ui.rect_contains_pointer(rect), crate::theme::REACTION_FADE) } else { 0.0 };
    // Le bouton d'ajout (`Pill::icon`) a son propre repère : il ne se compte pas parmi les réactions.
    if p.icon.is_some() {
        crate::sonde!(ui, "msg.reaction.ajout", rect);
    } else {
        crate::sonde!(ui, "msg.reaction", rect, choisi = mine, survol = ui.rect_contains_pointer(rect));
    }
    let (fill, stroke, color) = t.reaction_ink(mine, burst, k);
    // Sans contour visible : il reste dans la mesure, la pastille ne bouge pas quand elle devient la mienne.
    let stroke = if stroke == egui::Color32::TRANSPARENT { fill } else { stroke };
    // Super-réaction d'un autre : son contour prend la première couleur reçue (préréglages calqués seulement).
    let stroke = match burst_colors.first() {
        Some(c) if t.calque() && burst && !mine => egui::Color32::from_rgb(c[0], c[1], c[2]),
        _ => stroke,
    };
    let painter = ui.painter();
    painter.rect(rect, t.r_row(), fill, egui::Stroke::new(t.shapes.border.max(1.0), stroke), egui::StrokeKind::Inside);
    let (add_side, add_width) = t.reaction_add_box(pill_pad(t));
    let adding = p.icon.is_some() && p.text.is_empty();
    // Le « + » seul : icône centrée dans sa pastille, de ses propres mesures.
    let inner = if adding { rect.shrink2(egui::vec2((rect.width() - add_width).max(0.0) / 2.0 + (add_width - add_side) / 2.0, 0.0)) } else { rect.shrink2(egui::vec2(pill_pad(t), 0.0)) };
    let side = if adding { add_side } else { t.reaction_emoji() };
    let at = crate::ui::util::pixel_square(ui, egui::pos2(inner.left(), inner.center().y - side / 2.0), side);
    let mut x = inner.left();
    if let Some(img) = p.img {
        super::emoji::paint(ui, at, img);
        x = at.right() + pill_pad(t);
    } else if let Some(icon) = p.icon {
        crate::theme::icons::paint(icon, painter, at, color);
        x = at.right() + pill_pad(t);
    }
    if !p.text.is_empty() {
        let pos = egui::pos2(x, inner.center().y);
        match &p.slide {
            // Le compte glisse : l'ancien sort, le nouveau entre, sans quitter la pastille.
            Some((old, k, up)) => {
                let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
                let way = if *up { rect.height() } else { -rect.height() };
                clipped.text(pos + egui::vec2(0.0, (1.0 - k) * way), egui::Align2::LEFT_CENTER, &p.text, pill_font(t), color.gamma_multiply(*k));
                clipped.text(pos - egui::vec2(0.0, k * way), egui::Align2::LEFT_CENTER, old, pill_font(t), color.gamma_multiply(1.0 - k));
            }
            None => {
                painter.text(pos, egui::Align2::LEFT_CENTER, &p.text, pill_font(t), color);
            }
        }
    }
}

/// Éclats de l'animation d'une super-réaction : à l'avancement `k` (0 à 1), `SPARKS` points qui partent
/// du centre de la pastille vers l'extérieur, rapetissent et s'effacent. Renvoie (position, rayon,
/// opacité de 0 à 1, rang de la couleur) ; rien une fois l'animation finie.
const SPARKS: usize = 12;

fn burst_sparks(rect: egui::Rect, k: f32) -> Vec<(egui::Pos2, f32, f32, usize)> {
    if !(0.0..1.0).contains(&k) {
        return Vec::new();
    }
    let reach = rect.width().max(rect.height()) / 2.0 + 12.0;
    (0..SPARKS)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / SPARKS as f32;
            // Un point sur deux va un peu moins loin : l'éclat n'est pas un cercle parfait.
            let far = if i % 2 == 0 { 1.0 } else { 0.7 };
            let d = reach * far * k;
            (rect.center() + egui::vec2(angle.cos() * d * 1.4, angle.sin() * d), 3.0 * (1.0 - k), 1.0 - k, i)
        })
        .collect()
}

/// L'éclat part quand une super réaction vient de monter, dans les calqués et au niveau de mouvement « complet » seulement.
fn burst_flash_due(burst: bool, k: f32, count: u32, before: u32, calque: bool, level: super::motion::Level) -> bool {
    burst && k < 1.0 && count > before && calque && level == super::motion::Level::Full
}

/// Avancement de l'éclat : celui de la pastille qui monte, sinon celui d'une super réaction reçue en direct
/// (`fresh_age`, en secondes) pour sa toute première apparition, où la clé d'animation n'a rien à comparer.
fn burst_flash_k(rising: Option<f32>, burst: bool, fresh_age: Option<f32>, calque: bool, level: super::motion::Level) -> Option<f32> {
    if rising.is_some() {
        return rising;
    }
    let age = fresh_age?;
    (burst && calque && level == super::motion::Level::Full && age < super::motion::dur::MORPH).then(|| super::motion::ease_out(age / super::motion::dur::MORPH))
}

/// Dessine l'éclat d'une super-réaction autour de sa pastille. Couleurs reçues avec la réaction, à défaut
/// la couleur des liens du thème.
fn paint_burst(ui: &egui::Ui, t: &Tokens, rect: egui::Rect, k: f32, colors: &[[u8; 3]]) {
    let painter = ui.painter().with_clip_rect(rect.expand(24.0).intersect(ui.clip_rect()));
    for (pos, radius, alpha, i) in burst_sparks(rect, k) {
        let color = colors.get(i % colors.len().max(1)).map_or(t.colors.link, |c| egui::Color32::from_rgb(c[0], c[1], c[2]));
        painter.circle_filled(pos, radius, color.gamma_multiply(alpha));
    }
}

/// Pastilles des réactions, à la ligne si besoin, et « + » pour en ajouter
/// une. Mise en page identique à la mesure et au dessin.
pub(super) fn pills(ui: &mut egui::Ui, t: &Tokens, m: &Message, acts: &mut Acts) {
    // « Afficher les réactions » décoché (Texte et images) : aucune pastille.
    if m.meta.reactions.is_empty() || !super::attachments::shown(ui.ctx()).reactions {
        return;
    }
    let ctx = acts.ctx.clone();
    // « + » fantôme : toujours dans les préréglages calqués (comme le client) ; ailleurs, au survol du
    // message seulement (la barre d'actions le dit depuis l'image d'avant) ; au doigt, pas de survol,
    // il reste affiché.
    let ghost = t.reaction_add_visible(acts.st.bar.is_some_and(|(id, _)| id == m.id), super::mobile::is_active(ui.ctx()));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(t.spacing.item_y);
        for r in &m.meta.reactions {
            let img = super::emoji::Img::of(&r.emoji);
            // Sans image (emoji inconnu de la table) : son texte.
            let label = if img.is_some() { None } else { Some(acts.st.emoji_text(&ctx, &r.emoji)) };
            for (burst, count, mine) in [(false, r.normal, r.me), (true, r.burst, r.me_burst)] {
                if count == 0 {
                    continue;
                }
                let text = |n: u32| label.as_ref().map_or_else(|| n.to_string(), |l| format!("{l} {n}"));
                let mut pill = Pill { img, icon: None, text: text(count), slide: None };
                let (rect, _) = ui.allocate_exact_size(pill_size(ui, t, &pill), Sense::hover());
                // Compte qui change (réaction ajoutée ou retirée) : la pastille fait un « pop » et son compte glisse.
                let key = egui::Id::unique(("réaction", m.id, &r.emoji, burst));
                let (k, was) = if ui.is_rect_visible(rect) { super::motion::changed(ui.ctx(), key, u64::from(count) << 1 | u64::from(mine), super::motion::dur::MORPH) } else { (1.0, 0) };
                let before = (was >> 1) as u32;
                if k < 1.0 && before != count && super::motion::level(ui.ctx()) == super::motion::Level::Full {
                    pill.slide = Some((text(before), k, count > before));
                }
                let span = super::motion::Span::begin(ui);
                paint_pill(ui, t, rect, &pill, mine, burst, &r.burst_colors);
                span.end(ui, 1.0, super::motion::pop_scale(ui.ctx(), rect.center(), k));
                // Une super-réaction qui vient de monter : un court éclat, au cran « complet » seulement.
                let (calque, level) = (t.calque(), super::motion::level(ui.ctx()));
                let rising = burst_flash_due(burst, k, count, before, calque, level).then_some(k);
                let fresh = if burst && rising.is_none() { acts.store.fresh_burst_age(m.id, &r.emoji) } else { None };
                if let Some(fk) = burst_flash_k(rising, burst, fresh, calque, level) {
                    paint_burst(ui, t, rect, fk, &r.burst_colors);
                    if fresh.is_some() {
                        ui.ctx().request_repaint();
                    }
                }
                acts.hits.push((rect, Hit::Pill { emoji: r.emoji.clone(), burst }));
            }
        }
        if acts.rights.react {
            let plus = Pill { img: None, icon: Some(Icon::Smile), text: String::new(), slide: None };
            let (rect, _) = ui.allocate_exact_size(pill_size(ui, t, &plus), Sense::hover());
            if ghost {
                paint_pill(ui, t, rect, &plus, false, false, &[]);
            }
            acts.hits.push((rect, Hit::AddReaction));
        }
    });
}
/// Clic sur une pastille (sa réaction ordinaire : ajoutée ou retirée) ;
/// survol ou clic droit : qui a réagi.
#[allow(clippy::too_many_arguments)]
pub(super) fn pill_interact(ui: &mut egui::Ui, t: &Tokens, lang: Lang, m: &Message, acts: &mut Acts, r: egui::Response, emoji: Emoji, burst: bool) {
    // Une super-réaction ne s'ajoute pas ici (réservée à l'app officielle).
    let clickable = !burst && acts.rights.react_existing && !acts.store.reaction_pending(m.id, &emoji);
    let (total, mine) = m.meta.reactions.iter().find(|x| x.emoji.same(&emoji)).map_or((0, false), |x| if burst { (x.burst, x.me_burst) } else { (x.normal, x.me) });
    // Dessinée à part : la zone du clic dit l'emoji, le compte, et si ma réaction y est.
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, clickable, mine, crate::i18n::table::a11y::f::reaction_pill(lang, emoji.display(), crate::i18n::number(lang, u64::from(total)))));
    if clickable && r.hovered() {
        ui.painter().rect_filled(r.rect, t.r_row(), t.colors.hover);
    }
    let r = if clickable { r.on_hover_cursor(egui::CursorIcon::PointingHand) } else { r };
    if r.clicked() && clickable {
        acts.st.push(Action::React(m.id, emoji.clone()));
    }
    r.context_menu(|ui| reactors_list(ui, t, lang, m, acts, &emoji, burst, total));
    r.on_hover_ui(|ui| reactors_list(ui, t, lang, m, acts, &emoji, burst, total));
}

/// Liste de qui a réagi (une page, demandée la première fois qu'elle s'affiche).
#[allow(clippy::too_many_arguments)]
fn reactors_list(ui: &mut egui::Ui, t: &Tokens, lang: Lang, m: &Message, acts: &mut Acts, emoji: &Emoji, burst: bool, total: u32) {
    let ctx = acts.ctx.clone();
    crate::sonde!(ui, "msg.reaction.bulle", crate::ui::releve::sonde::carte(ui));
    // L'emoji en image et son nom court.
    let title = match emoji {
        Emoji::Unicode(s) => shortcode(s).map_or_else(|| acts.st.emoji_text(&ctx, emoji), |n| format!(":{n}:")),
        Emoji::Custom { .. } => emoji.display(),
    };
    ui.horizontal(|ui| {
        if let Some(img) = super::emoji::Img::of(emoji) {
            let side = super::emoji::row_height(ui, &egui::TextStyle::Body.resolve(ui.style()));
            super::emoji::icon(ui, img, side, Sense::hover());
        }
        ui.label(RichText::new(title).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong));
    });
    if burst {
        ui.label(RichText::new(tx::SUPER_REACTION.get(lang)).size(t.typography.small).color(t.colors.faint));
    }
    match acts.store.reactors(m.id, emoji, burst) {
        None => {
            acts.st.push(Action::Reactors(m.id, emoji.clone(), burst));
            ui.label(RichText::new(tx::LOADING.get(lang)).color(t.colors.muted));
        }
        Some(Reactors::Loading) => {
            ui.label(RichText::new(tx::LOADING.get(lang)).color(t.colors.muted));
        }
        Some(Reactors::Failed(e)) => {
            ui.label(RichText::new(super::words::problem(lang, e, t.layout.clock == crate::theme::Clock::H24)).color(t.colors.danger));
        }
        Some(Reactors::Loaded(users)) => {
            for u in users {
                ui.label(RichText::new(&u.name).color(t.colors.text));
            }
            let rest = u64::from(total).saturating_sub(users.len() as u64);
            if rest > 0 {
                ui.label(RichText::new(p::more_reactors(lang, rest)).color(t.colors.muted));
            }
        }
    }
}

impl App {
    /// Ouvre le sélecteur de réaction du message `message_id` du salon
    /// affiché, à `pos` (aperçu, tests) ; `super_mode` : interrupteur « Super
    /// réaction » actif.
    pub fn open_reaction_picker(&mut self, message_id: u64, pos: egui::Pos2, super_mode: bool) {
        let Some(channel_id) = self.store.channel else { return };
        self.emojis.super_mode = super_mode;
        // Compte déjà connu : la première image ne referme pas ce qui vient d'être ouvert.
        self.actions.me = self.store.me.as_ref().map(|u| u.id);
        self.actions.picker = Some(super::msg_actions::Picker { channel_id, message_id, pos, query: String::new() });
        self.ctx.request_repaint();
    }

    /// Sélecteur d'emojis pour une réaction, ouvert sous le bouton qui l'a demandé.
    pub(super) fn reaction_picker(&mut self, ui: &mut egui::Ui) {
        let Some(mut picker) = self.actions.picker.take() else { return };
        let t = self.theme.clone();
        let lang = self.lang;
        let area = egui::Area::new(Id::unique("sélecteur-réaction")).order(egui::Order::Foreground).fixed_pos(picker.pos).constrain(true);
        let mut chosen = None;
        let store = &self.store;
        let images = &self.images;
        let emojis = &mut self.emojis;
        // Emojis seuls ici : l'onglet du sélecteur de la saisie est gardé de côté.
        let tab = std::mem::replace(&mut emojis.tab, super::emoji_picker::Tab::Emojis);
        let shown = area.show(ui.ctx(), |ui| {
            crate::sonde!(ui, "emojis.carte", crate::ui::releve::sonde::carte(ui));
            t.picker_frame().show(ui, |ui| {
                ui.set_width(super::emoji_picker::width(ui.ctx(), &t));
                let src = super::emoji_picker::Sources::of(store, picker.channel_id, false);
                chosen = super::emoji_picker::body(ui, &t, lang, emojis, &mut picker.query, &src, images);
            });
        });
        self.emojis.tab = tab;
        self.apply_picker_acts();
        let outside = ui.input(|i| i.pointer.any_pressed()) && !shown.response.contains_pointer();
        let escape = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        match chosen {
            Some(super::emoji_picker::Choice { pick: super::emoji_picker::Pick::Emoji(e), keep_open, burst }) => {
                self.emoji_used(&e);
                if burst {
                    // Super réaction (Nitro) : ajoutée, ou la mienne retirée.
                    self.store.super_react(picker.channel_id, picker.message_id, e);
                } else {
                    self.store.add_reaction(picker.channel_id, picker.message_id, e);
                }
                if keep_open {
                    self.actions.picker = Some(picker);
                }
            }
            Some(_) => {}
            None if outside || escape => {}
            None => self.actions.picker = Some(picker),
        }
        if self.actions.picker.is_none() {
            self.emojis.closed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flash_needs_a_rising_burst_in_a_calque_preset_at_full_motion() {
        use super::super::motion::Level;
        assert!(burst_flash_due(true, 0.3, 4, 3, true, Level::Full));
        assert!(!burst_flash_due(false, 0.3, 4, 3, true, Level::Full), "pas une super réaction");
        assert!(!burst_flash_due(true, 1.0, 4, 3, true, Level::Full), "animation finie");
        assert!(!burst_flash_due(true, 0.3, 3, 4, true, Level::Full), "le compte baisse");
        assert!(!burst_flash_due(true, 0.3, 4, 3, false, Level::Full), "préréglage non calqué");
        assert!(!burst_flash_due(true, 0.3, 4, 3, true, Level::Subtle), "mouvement réduit");
    }

    #[test]
    fn a_fresh_burst_flashes_even_on_its_first_appearance() {
        use super::super::motion::Level;
        assert!(burst_flash_k(None, true, Some(0.05), true, Level::Full).is_some_and(|k| k > 0.0 && k < 1.0));
        assert_eq!(burst_flash_k(None, true, None, true, Level::Full), None, "pas fraîche");
        assert_eq!(burst_flash_k(None, true, Some(0.05), true, Level::Subtle), None, "mouvement réduit");
        assert_eq!(burst_flash_k(None, true, Some(0.05), false, Level::Full), None, "préréglage non calqué");
        assert_eq!(burst_flash_k(None, false, Some(0.05), true, Level::Full), None, "pas une super réaction");
        assert_eq!(burst_flash_k(None, true, Some(0.5), true, Level::Full), None, "trop ancienne");
        assert_eq!(burst_flash_k(Some(0.3), true, Some(0.05), true, Level::Full), Some(0.3), "la montée prime");
    }

    #[test]
    fn burst_sparks_leave_the_pill_and_fade() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(50.0, 30.0));
        assert!(burst_sparks(rect, 1.0).is_empty(), "rien une fois l'animation finie");
        let (early, late) = (burst_sparks(rect, 0.2), burst_sparks(rect, 0.8));
        assert_eq!((early.len(), late.len()), (SPARKS, SPARKS));
        let far = |v: &[(egui::Pos2, f32, f32, usize)]| v.iter().map(|s| (s.0 - rect.center()).length()).fold(0.0, f32::max);
        assert!(far(&late) > far(&early), "les éclats s'éloignent");
        assert!(late[0].1 < early[0].1 && late[0].2 < early[0].2, "ils rapetissent et s'effacent");
    }

    /// Calqué : le contour d'une super-réaction reçue prend sa première couleur ; sans couleur, celui du thème.
    #[test]
    fn burst_pill_outline_takes_the_received_colour() {
        use crate::theme::Preset;
        for (preset, tinted) in [(Preset::Onyx, true), (Preset::Rouille, false)] {
            let ctx = egui::Context::default();
            crate::ui::fonts::install_quiet(&ctx);
            let t = preset.tokens().scaled();
            t.apply(&ctx);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 100.0))), ..Default::default() };
            let mut seen = Vec::new();
            for colors in [vec![[255u8, 0, 0]], Vec::new()] {
                let mut out = ctx.run_ui(input.clone(), |ui| {
                    let pill = Pill { img: None, icon: None, text: "3".into(), slide: None };
                    let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(60.0, 30.0));
                    paint_pill(ui, &t, rect, &pill, false, true, &colors);
                });
                let red = egui::Color32::from_rgb(255, 0, 0);
                let has = out.shapes.iter().any(|s| matches!(&s.shape, egui::epaint::Shape::Rect(r) if r.stroke.color == red));
                out.textures_delta.clear();
                seen.push(has);
            }
            assert_eq!(seen, [tinted, false], "{preset:?}");
        }
    }

    #[test]
    fn shortcodes() {
        assert_eq!(shortcode("👍").as_deref(), Some("thumbsup"));
        assert_eq!(shortcode("❤\u{FE0F}").as_deref(), Some("heart"));
        assert_eq!(shortcode("🦀").as_deref(), Some("crab"));
        assert_eq!(shortcode("x"), None);
    }
}
