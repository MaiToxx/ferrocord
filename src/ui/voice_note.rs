//! Carte d'un message vocal reçu (phase 6) : bouton lecture ou pause, onde
//! (`waveform`) qui se colore à mesure de la lecture, durée. Dessinée comme
//! les autres pièces jointes, sans accès à l'application : l'état de la
//! lecture arrive par la mémoire d'egui ([`NoteView`], posé à chaque image
//! par `ui::voice::notes`), le clic repart de même ([`NoteClick`]).

use super::attachments::{Action, Hot};
use crate::i18n::{table::voice_msg::t as mt, Lang};
use crate::state::model::Attachment;
use crate::state::voice_msg::VoiceNote;
use crate::theme::Tokens;
use eframe::egui::{self, pos2, Color32, Id, Rect, Sense, Shape, Stroke, Vec2};

/// Message vocal en cours (lecture ou pause), vu par les cartes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoteView {
    pub id: u64,
    pub pos_ms: u32,
    pub playing: bool,
}

/// Clic sur le bouton d'un message vocal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteClick {
    pub id: u64,
    pub url: String,
    pub duration_ms: u32,
}

fn view_id() -> Id {
    Id::unique("ferrocord-message-vocal-vue")
}

fn click_id() -> Id {
    Id::unique("ferrocord-message-vocal-clic")
}

pub fn set_view(ctx: &egui::Context, v: Option<NoteView>) {
    ctx.data_mut(|d| match v {
        Some(v) => {
            d.insert_temp(view_id(), v);
        }
        None => {
            d.remove::<NoteView>(view_id());
        }
    });
}

fn view(ctx: &egui::Context) -> Option<NoteView> {
    ctx.data(|d| d.get_temp::<NoteView>(view_id()))
}

pub(super) fn clicked(ctx: &egui::Context, a: &Attachment) {
    let duration_ms = a.voice.as_ref().map_or(0, |v| v.duration_ms);
    ctx.data_mut(|d| d.insert_temp(click_id(), NoteClick { id: a.id, url: a.url.clone(), duration_ms }));
}

pub fn take_click(ctx: &egui::Context) -> Option<NoteClick> {
    ctx.data_mut(|d| {
        let c = d.get_temp::<NoteClick>(click_id());
        d.remove::<NoteClick>(click_id());
        c
    })
}

/// « 1:05 ».
pub fn clock(ms: u32) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Hauteur de chaque barre (0 à 1) pour `bars` barres : le point le plus
/// fort de chaque tranche ; une onde vide donne des barres basses.
pub fn bars(wave: &[u8], bars: usize) -> Vec<f32> {
    (0..bars)
        .map(|i| {
            if wave.is_empty() {
                return 0.0;
            }
            let a = i * wave.len() / bars;
            let b = ((i + 1) * wave.len() / bars).max(a + 1).min(wave.len());
            f32::from(wave[a..b].iter().copied().max().unwrap_or(0)) / 255.0
        })
        .collect()
}

/// Pastille arrondie (valeurs relevées sur le client, calqués) : rayon, marge, écart entre le bouton et l'onde, bouton.
const PILL_RADIUS: u8 = 24;
const PILL_PAD: f32 = 12.0;
const PILL_GAP: f32 = 12.0;
const PILL_BUTTON: f32 = 32.0;

/// Fonds sur lesquels la pastille se pose : le fond du fil et la ligne survolée.
fn pill_grounds(t: &Tokens) -> [Color32; 2] {
    [crate::theme::over(t.tint_subtle(), t.colors.bg2), crate::theme::over(t.tint_subtle(), t.colors.row_hover)]
}

/// Fond de bouton le plus proche de `want` qui garde `MIN_MUTED` contre la pastille (au repos et sur
/// une ligne survolée), en éclaircissant vers le blanc ou en fonçant vers le noir selon le thème ;
/// avec une encre lisible dessus (`on_accent` si elle tient 4,5:1, sinon noir ou blanc).
fn reached_button(t: &Tokens, want: Color32) -> (Color32, Color32) {
    let grounds = pill_grounds(t);
    let toward = if t.is_light() { Color32::BLACK } else { Color32::WHITE };
    let ok = |c: Color32| grounds.iter().all(|g| crate::theme::contrast_ratio(c, *g) >= crate::theme::MIN_MUTED);
    let fill = (0..=64).map(|i| want.lerp_to_gamma(toward, i as f32 / 64.0)).find(|c| ok(*c)).unwrap_or(toward);
    let ratio = |a: Color32| crate::theme::contrast_ratio(a, fill);
    let ink = if ratio(t.colors.on_accent) >= crate::theme::MIN_TEXT {
        t.colors.on_accent
    } else if ratio(Color32::BLACK) >= ratio(Color32::WHITE) {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    (fill, ink)
}

/// Fond et icône du bouton rond : (fond, icône). Calqués : l'accent (ramené à 3:1 contre la pastille
/// au besoin) et son encre au repos, et aussi en thème clair pendant la lecture ; blanc et accent
/// pendant la lecture ailleurs (un aplat, egui n'a pas de dégradé), l'accent sur blanc étant ramené à
/// 3:1 au besoin. Hors calque : les couleurs des boutons.
fn button_ink(t: &Tokens, playing: bool) -> (Color32, Color32) {
    if !t.calque() {
        return (t.colors.button_bg, t.colors.button_text);
    }
    // Un bouton blanc ne se distingue pas de la pastille en thème clair : l'accent y reste aussi en lecture.
    if !playing || t.is_light() {
        return reached_button(t, t.colors.accent);
    }
    let glyph = if crate::theme::contrast_ratio(t.colors.accent, Color32::WHITE) >= crate::theme::MIN_MUTED { t.colors.accent } else { Color32::BLACK };
    (Color32::WHITE, glyph)
}

/// Bouton rond : triangle (lecture) ou deux barres (pause).
fn paint_button(p: &egui::Painter, rect: Rect, playing: bool, t: &Tokens) {
    let c = rect.center();
    let r = rect.width() / 2.0;
    let (fill, ink) = button_ink(t, playing);
    p.circle_filled(c, r, fill);
    let u = r * 0.4;
    if playing {
        let w = u * 0.55;
        for dx in [-u * 0.6, u * 0.6] {
            p.rect_filled(Rect::from_center_size(pos2(c.x + dx, c.y), Vec2::new(w, 2.0 * u)), 0.0, ink);
        }
    } else {
        let pts = vec![pos2(c.x - u * 0.7, c.y - u), pos2(c.x + u, c.y), pos2(c.x - u * 0.7, c.y + u)];
        p.add(Shape::convex_polygon(pts, ink, Stroke::NONE));
    }
}

/// Cadre de la carte : pastille de rayon 24 au fond gris du client à 12 %, contour discret et 12 de
/// marge dans les calqués ; la carte ordinaire ailleurs. Avec la marge intérieure : (cadre, marge).
fn card_shell(t: &Tokens) -> (egui::Frame, f32) {
    if t.calque() {
        (egui::Frame::new().fill(t.tint_subtle()).stroke(t.border()).corner_radius(egui::CornerRadius::same(PILL_RADIUS)).inner_margin(egui::Margin::same(PILL_PAD as i8)), PILL_PAD)
    } else {
        (t.card_frame(), t.embed_margin().sum().x / 2.0)
    }
}

/// Carte d'un message vocal (même hauteur avant et après chargement).
/// `live` : faux pendant la mesure (rien de cliquable).
pub(super) fn voice_card<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, live: bool, a: &'a Attachment, note: &VoiceNote, hot: &mut Hot<'a>) {
    let current = view(ui.ctx()).filter(|v| v.id == a.id);
    let playing = current.is_some_and(|v| v.playing);
    let width = ui.available_width().min(t.layout.embed_width);
    let (frame, pad) = card_shell(t);
    let gap = if t.calque() { PILL_GAP } else { t.spacing.item_x };
    frame.show(ui, |ui| {
        let inner = (width - 2.0 * pad - if t.calque() { 2.0 * t.shapes.border } else { 0.0 }).max(1.0);
        let side = if t.calque() { PILL_BUTTON } else { Tokens::icon_side(t.typography.body) * 2.0 };
        let (row, _) = ui.allocate_exact_size(Vec2::new(inner, side), Sense::hover());
        let button = Rect::from_min_size(row.min, Vec2::splat(side));
        paint_button(ui.painter(), button, playing, t);
        let shown = current.map_or(note.duration_ms, |v| v.pos_ms);
        let font = egui::FontId::proportional(t.typography.small);
        let time = ui.painter().layout_no_wrap(clock(shown), font, t.colors.muted);
        let time_at = pos2(row.right() - time.size().x, row.center().y - time.size().y / 2.0);
        let wave = Rect::from_min_max(pos2(button.right() + gap, row.top()), pos2(time_at.x - gap, row.bottom()));
        // Barres à l'échelle du texte : une barre et un vide de même largeur.
        let bar_w = (t.typography.small / 6.0).max(1.0);
        let n = ((wave.width() / (2.0 * bar_w)).floor() as usize).max(1);
        let done = match current {
            Some(v) if note.duration_ms > 0 => (v.pos_ms as f32 / note.duration_ms as f32).clamp(0.0, 1.0),
            _ => 0.0,
        };
        for (i, h) in bars(&note.waveform, n).into_iter().enumerate() {
            let x = wave.left() + i as f32 * 2.0 * bar_w;
            if x + bar_w > wave.right() {
                break;
            }
            let height = (h * wave.height() * 0.8).max(bar_w);
            let color = if (i as f32 + 0.5) / n as f32 <= done { t.colors.link } else { t.colors.faint };
            let bar = Rect::from_center_size(pos2(x + bar_w / 2.0, wave.center().y), Vec2::new(bar_w, height));
            ui.painter().rect_filled(bar, bar_w / 2.0, color);
        }
        ui.painter().galley(time_at, time, t.colors.muted);
        if live {
            let tip = if playing { mt::PAUSE.get(lang) } else { mt::PLAY.get(lang) };
            hot.add(button, Action::Note(a), Some(tip));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Le bouton garde 3:1 contre la pastille (au repos et sur une ligne survolée) et son encre 4,5:1 ;
    /// en lecture sur fond blanc, l'icône garde 3:1 sur le bouton.
    fn check_button(t: &Tokens, name: &str) {
        for playing in [false, true] {
            let (fill, ink) = button_ink(t, playing);
            if !playing || t.is_light() {
                for g in pill_grounds(t) {
                    assert!(crate::theme::contrast_ratio(fill, g) >= crate::theme::MIN_MUTED, "{name} {fill:?} sur {g:?}");
                }
                assert!(crate::theme::contrast_ratio(ink, fill) >= crate::theme::MIN_TEXT, "{name} encre");
            } else {
                assert!(crate::theme::contrast_ratio(ink, fill) >= crate::theme::MIN_MUTED, "{name} encre en lecture");
            }
        }
    }

    /// Calqués : pastille de rayon 24 au gris du client à 12 %, bouton de 32 rempli de l'accent au repos,
    /// blanc à l'icône d'accent en lecture (thèmes sombres) ; même hauteur dans tous les états.
    #[test]
    fn voice_card_is_a_pill_with_a_brand_button() {
        use crate::theme::Preset;
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair, Preset::Cendre] {
            let t = p.tokens();
            let (frame, pad) = card_shell(&t);
            assert_eq!(frame.corner_radius, egui::CornerRadius::same(24), "{}", p.key());
            assert_eq!((frame.fill, pad), (t.tint_subtle(), 12.0), "{}", p.key());
            check_button(&t, p.key());
            let (fill, ink) = button_ink(&t, true);
            assert!(t.is_light() || (fill == Color32::WHITE && ink != Color32::WHITE), "{}", p.key());
        }
        // Un accent personnalisé clair ou foncé tient aussi le contraste.
        for accent in [Color32::from_rgb(0xff, 0xe0, 0x66), Color32::from_rgb(0x20, 0x20, 0x60), Color32::from_rgb(0x59, 0x66, 0xf2)] {
            for p in [Preset::Sombre, Preset::Onyx, Preset::Clair, Preset::Cendre] {
                let mut t = p.tokens();
                t.colors.accent = accent;
                check_button(&t, "accent réglé");
            }
        }
        let rouille = Preset::Rouille.tokens();
        assert_eq!(button_ink(&rouille, false), (rouille.colors.button_bg, rouille.colors.button_text), "hors calque : inchangé");
        assert_ne!(card_shell(&rouille).0.corner_radius, egui::CornerRadius::same(24));

        // Le bouton fait 32 ; la hauteur ne dépend pas de la lecture.
        let t = Preset::Onyx.tokens();
        let a = Attachment { id: 5, name: "voice-message.ogg".into(), url: "https://cdn.discordapp.com/attachments/1/2/voice-message.ogg".into(), ..Attachment::default() };
        let note = VoiceNote { duration_ms: 5000, waveform: vec![10, 200, 100] };
        let ctx = egui::Context::default();
        let run = |playing: bool| {
            set_view(&ctx, playing.then_some(NoteView { id: 5, pos_ms: 1000, playing: true }));
            let (mut rect, mut zones) = (Rect::NOTHING, Vec::new());
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(700.0, 400.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut hot = Hot::default();
                rect = ui.scope(|ui| voice_card(ui, &t, Lang::Fr, true, &a, &note, &mut hot)).response.rect;
                zones = hot.rects();
            });
            out.textures_delta.clear();
            (rect, zones)
        };
        let (rest, zones) = run(false);
        let (playing, _) = run(true);
        assert_eq!(rest.height(), playing.height());
        assert_eq!(zones[0].size(), Vec2::splat(32.0), "{zones:?}");
        // 32 de bouton et 12 de marge de chaque côté, contour compris.
        assert!(rest.height() >= 56.0 && rest.height() < 60.0, "{rest:?}");
    }

    #[test]
    fn clock_and_bars() {
        assert_eq!(clock(65_400), "1:05");
        assert_eq!(clock(0), "0:00");
        assert_eq!(bars(&[0, 255, 51, 102], 2), vec![1.0, 0.4]);
        assert_eq!(bars(&[255], 3), vec![1.0, 1.0, 1.0]);
        assert_eq!(bars(&[], 2), vec![0.0, 0.0]);
    }
}
