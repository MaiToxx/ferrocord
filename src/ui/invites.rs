//! Carte d'une invitation sous son message (lot T13), et deux collectes
//! faites pendant le dessin de la liste, relevées après elle par
//! `App::lot13_frame` : les codes d'invitation à demander (cartes
//! visibles) et les adresses d'images en échec (rafraîchissement des
//! adresses expirées). L'interface ne fait ainsi ni réseau ni écriture dans
//! le magasin pendant le dessin.

use super::msg_actions::{Acts, Hit};
use super::polls::ExtraHit;
use crate::i18n::table::polls::{p, t as tx};
use crate::i18n::Lang;
use crate::images::Images;
use crate::state::invites::{InviteState, JoinState};
use crate::state::system_msgs::{GameInvite, GameInviteKind};
use crate::theme::Tokens;
use eframe::egui::{self, Id, Rect, RichText, Sense, Vec2};

/// Adresses en échec gardées au plus entre deux relevés (le reste attend
/// l'image suivante : la liste redessine les tuiles en échec).
const MAX_NOTED: usize = 64;

fn codes_id() -> Id {
    Id::unique("lot13-invitations-voulues")
}

fn urls_id() -> Id {
    Id::unique("lot13-adresses-en-echec")
}

fn note(ctx: &egui::Context, id: Id, s: &str) {
    ctx.data_mut(|d| {
        let v = d.get_temp_mut_or_default::<Vec<String>>(id);
        if v.len() < MAX_NOTED && !v.iter().any(|x| x == s) {
            v.push(s.to_string());
        }
    });
}

/// Image de pièce jointe en échec, sous cette adresse.
pub(super) fn note_failed_url(ctx: &egui::Context, url: &str) {
    note(ctx, urls_id(), url);
}

/// Relève les deux collectes : (codes, adresses).
pub(super) fn drain(ctx: &egui::Context) -> (Vec<String>, Vec<String>) {
    ctx.data_mut(|d| (d.remove_temp::<Vec<String>>(codes_id()).unwrap_or_default(), d.remove_temp::<Vec<String>>(urls_id()).unwrap_or_default()))
}

/// Marge intérieure, côté de l'icône, écart sous l'en-tête et entre les comptes, côté des pastilles :
/// valeurs relevées sur le client, préréglages calqués.
const CARD_PAD: f32 = 16.0;
const CARD_ICON: f32 = 48.0;
const HEAD_GAP: f32 = 12.0;
const COUNT_GAP: f32 = 12.0;
const DOT: f32 = 8.0;

/// Cadre d'une carte d'invitation et largeur de son contenu : dans les calqués, 432 au plus, 16 de
/// marge, sur la surface des embeds ; ailleurs, la carte de connexion et la marge des cartes.
fn shell(ui: &egui::Ui, t: &Tokens) -> (egui::Frame, f32) {
    if t.calque() {
        let width = ui.available_width().min(t.layout.embed_width);
        (t.content_card_frame().inner_margin(egui::Margin::same(CARD_PAD as i8)), width - 2.0 * (CARD_PAD + t.shapes.border))
    } else {
        (t.content_card_frame(), ui.available_width().min(t.layout.card_width) - t.embed_margin().sum().x)
    }
}

/// En-tête de la carte : en gras et en `muted` (couleur du texte interactif du client) avec 12 dessous
/// dans les calqués ; petit et discret ailleurs.
fn head_label(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    if t.calque() {
        ui.label(RichText::new(text).size(t.typography.small).family(crate::ui::fonts::demi()).strong().color(t.colors.muted));
        ui.add_space(HEAD_GAP - ui.spacing().item_spacing.y);
    } else {
        ui.label(RichText::new(text).size(t.typography.small).family(crate::ui::fonts::demi()).strong().color(t.colors.faint));
    }
}

/// Côté de l'icône de la carte.
fn icon_side(t: &Tokens) -> f32 {
    if t.calque() { CARD_ICON } else { t.layout.avatar_size }
}

/// Comptes d'un serveur (en ligne, membres) précédés chacun d'une pastille de 8, à 12 l'un de l'autre.
fn counts_row(ui: &mut egui::Ui, t: &Tokens, parts: &[(egui::Color32, &str)]) {
    ui.horizontal(|ui| {
        for (i, (color, text)) in parts.iter().enumerate() {
            if i > 0 {
                ui.add_space(COUNT_GAP - ui.spacing().item_spacing.x);
            }
            let line = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(t.typography.small)));
            let (dot, _) = ui.allocate_exact_size(Vec2::new(DOT, line), Sense::hover());
            ui.painter().circle_filled(dot.center(), DOT / 2.0, *color);
            ui.add(egui::Label::new(RichText::new(*text).size(t.typography.small).color(t.colors.muted)).truncate());
        }
    });
}

/// Carte d'une invitation. Sa hauteur ne dépend pas de son état (chargement,
/// prête, invalide) : la mesure du message reste juste quand elle arrive.
pub(super) fn invite_card(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, code: &str, acts: &mut Acts, first: bool) {
    let live = images.is_some();
    let state = acts.store.invites.get(code);
    if live && state.is_none() {
        note(ui.ctx(), codes_id(), code);
    }
    ui.add_space(super::attachments::lead_gap(ui, t, first));
    let (frame, inner) = shell(ui, t);
    frame.show(ui, |ui| {
        ui.set_width(inner);
        let head = match state {
            Some(InviteState::Ready(inv)) if inv.kind == 1 => tx::INVITE_GROUP,
            Some(InviteState::Ready(inv)) if inv.kind == 2 => tx::INVITE_FRIEND,
            _ => tx::INVITE_HEAD,
        };
        head_label(ui, t, head.get(lang));
        let side = icon_side(t);
        // Comptes à pastilles (calqués) : les deux textes, en ligne puis membres.
        let mut dots: [Option<String>; 2] = [None, None];
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
            let (name, line, color) = match state {
                Some(InviteState::Ready(inv)) => {
                    // Icône de serveur : carré arrondi, comme dans le rail.
                    let drawn = images.is_some_and(|im| super::util::paint_image(ui, im, icon, inv.icon, t.r_rail(true)));
                    if !drawn {
                        super::util::paint_initials(ui, t, icon, t.placeholder_avatar(), &inv.name);
                    }
                    let counts = if t.calque() {
                        dots = [inv.online.map(|o| p::online(lang, u64::from(o))), inv.members.map(|m| p::members(lang, u64::from(m)))];
                        String::new()
                    } else {
                        match (inv.online, inv.members) {
                            (Some(o), Some(m)) => format!("{} · {}", p::online(lang, u64::from(o)), p::members(lang, u64::from(m))),
                            (None, Some(m)) => p::members(lang, u64::from(m)),
                            _ => String::new(),
                        }
                    };
                    (inv.name.clone(), counts, t.colors.muted)
                }
                Some(InviteState::Invalid) => {
                    ui.painter().rect_filled(icon, t.r_avatar(side), t.colors.bg3);
                    (tx::INVITE_INVALID.get(lang).to_string(), String::new(), t.colors.faint)
                }
                Some(InviteState::Failed(problem)) => {
                    ui.painter().rect_filled(icon, t.r_avatar(side), t.colors.bg3);
                    let h24 = t.layout.clock == crate::theme::Clock::H24;
                    (code.to_string(), super::words::problem(lang, problem, h24), t.colors.danger)
                }
                None | Some(InviteState::Loading) => {
                    ui.painter().rect_filled(icon, t.r_avatar(side), t.colors.bg3);
                    (tx::INVITE_LOADING.get(lang).to_string(), String::new(), t.colors.faint)
                }
            };
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(name).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong)).truncate());
                if dots.iter().any(Option::is_some) {
                    let parts: Vec<(egui::Color32, &str)> = [t.colors.online, t.colors.faint].into_iter().zip(&dots).filter_map(|(c, s)| s.as_deref().map(|s| (c, s))).collect();
                    counts_row(ui, t, &parts);
                } else {
                    ui.add(egui::Label::new(RichText::new(if line.is_empty() { " ".to_string() } else { line }).size(t.typography.small).color(color)).truncate());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let Some(InviteState::Ready(inv)) = state else { return };
                if acts.store.invite_joined(inv) {
                    ui.label(RichText::new(tx::JOINED.get(lang)).color(t.colors.muted));
                    return;
                }
                if inv.kind != 0 {
                    return;
                }
                match acts.store.invites.join_state(code) {
                    Some(JoinState::Captcha) => {
                        ui.add(egui::Label::new(RichText::new(tx::INVITE_CAPTCHA.get(lang)).size(t.typography.small).color(t.colors.danger)).wrap());
                    }
                    Some(JoinState::Joining) => {
                        crate::ui::spinner::spinner(ui);
                    }
                    None => {
                        let r = button_rect(ui, t, tx::JOIN.get(lang));
                        acts.hits.push((r, Hit::Extra(ExtraHit::Join(code.to_string()))));
                    }
                }
            });
        });
    });
}

/// Carte d'une invitation de jeu (`activity` du message) : le nom du jeu et
/// « Rejoindre », qui ouvre le message dans le client web, seul endroit où
/// l'invitation peut aboutir (Ferrocord ne répond pas à ACTIVITY_JOIN).
pub(super) fn game_card(ui: &mut egui::Ui, t: &Tokens, lang: Lang, g: &GameInvite, url: String, acts: &mut Acts, first: bool) {
    ui.add_space(super::attachments::lead_gap(ui, t, first));
    let (frame, inner) = shell(ui, t);
    frame.show(ui, |ui| {
        ui.set_width(inner);
        let head = match g.kind {
            GameInviteKind::Join => tx::GAME_JOIN,
            GameInviteKind::Spectate => tx::GAME_SPECTATE,
            GameInviteKind::Listen => tx::GAME_LISTEN,
            GameInviteKind::JoinRequest => tx::GAME_JOIN_REQUEST,
        };
        head_label(ui, t, head.get(lang));
        let side = icon_side(t);
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
            ui.painter().rect_filled(icon, t.r_avatar(side), t.colors.bg3);
            let glyph = Rect::from_center_size(icon.center(), Vec2::splat(side * 0.5));
            crate::theme::icons::paint(crate::theme::icons::Icon::Gamepad, ui.painter(), glyph, t.colors.muted);
            ui.vertical(|ui| {
                let name = g.app_name.clone().unwrap_or_else(|| tx::GAME_ELSEWHERE.get(lang).to_string());
                ui.add(egui::Label::new(RichText::new(name).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong)).truncate());
                let line = if g.app_name.is_some() { tx::GAME_ELSEWHERE.get(lang) } else { " " };
                ui.add(egui::Label::new(RichText::new(line).size(t.typography.small).color(t.colors.muted)).truncate());
            });
            // Une demande pour rejoindre se règle dans le jeu, pas ici.
            if g.kind != GameInviteKind::JoinRequest {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = button_rect(ui, t, tx::JOIN.get(lang));
                    acts.hits.push((r, Hit::Extra(ExtraHit::OpenGame(url))));
                });
            }
        });
    });
}

/// Bouton « Rejoindre » dessiné (rendu cliquable après le message).
fn button_rect(ui: &mut egui::Ui, t: &Tokens, text: &str) -> Rect {
    // Vert, comme dans le client : rejoindre est l'action positive de la carte.
    let galley = ui.painter().layout_no_wrap(text.to_string(), crate::ui::fonts::medium_font(t.typography.button), t.colors.on_accent);
    let size = Vec2::new(galley.size().x + 2.0 * t.spacing.control_x, crate::ui::widgets::button_height(t));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, t.r_control(), t.success_fill());
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, t.colors.on_accent);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calqués : carte de 432 sur la surface des embeds, marge 16, icône de 48 ; ailleurs, la carte de connexion de 440.
    #[test]
    fn invite_card_follows_the_client() {
        use crate::theme::Preset;
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(900.0, 400.0))), ..Default::default() };
        let mut got = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            for p in [Preset::Sombre, Preset::Onyx, Preset::Clair, Preset::Rouille] {
                let t = p.tokens();
                let (frame, inner) = shell(ui, &t);
                got.push((p, frame.fill, frame.inner_margin, inner, icon_side(&t)));
            }
        });
        out.textures_delta.clear();
        for (p, fill, margin, inner, icon) in &got[..3] {
            let t = p.tokens();
            assert_eq!((*fill, *margin, *inner, *icon), (t.colors.window_bg, egui::Margin::same(16), 432.0 - 32.0 - 2.0 * t.shapes.border, 48.0), "{}", p.key());
        }
        let rouille = Preset::Rouille.tokens();
        assert_eq!((got[3].3, got[3].4), (rouille.layout.card_width - rouille.embed_margin().sum().x, rouille.layout.avatar_size), "hors calque : inchangé");
    }

    #[test]
    fn collections_are_bounded_and_drained_once() {
        let ctx = egui::Context::default();
        for i in 0..(MAX_NOTED + 10) {
            note_failed_url(&ctx, &format!("u{i}"));
        }
        note_failed_url(&ctx, "u0");
        note(&ctx, codes_id(), "ferro");
        let (codes, urls) = drain(&ctx);
        assert_eq!(codes, vec!["ferro".to_string()]);
        assert_eq!(urls.len(), MAX_NOTED);
        assert_eq!(drain(&ctx), (Vec::new(), Vec::new()));
    }
}
