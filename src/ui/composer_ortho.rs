//! Correcteur orthographique de la saisie, côté interface (lot L120) : vague
//! rouge sous les mots inconnus, mot visé par le clic droit, lignes du menu et
//! mots ajoutés au dictionnaire du compte. Le dictionnaire (Windows) est
//! interrogé sur son propre fil par `state::orthographe` : rien n'est attendu
//! ici, une image ne fait ni appel système ni découpe du texte si le texte n'a
//! pas changé.
//!
//! Idée de Serein (`crates/ui/src/spelling.rs`, © 2026 Serein contributors,
//! MIT OR Apache-2.0, repris sous MIT) : zigzag de pas 2 sous la ligne de base,
//! mot visé mémorisé au clic droit, forme du menu. Code réécrit.

use super::App;
use crate::i18n::Lang;
use crate::state::orthographe::Checker;
use eframe::egui::{self, epaint, Color32, Galley, Pos2};
use std::ops::Range;
use std::sync::Arc;

/// Balise de langue demandée au dictionnaire pour la langue de l'interface.
pub(super) fn lang_tag(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "fr-FR",
        Lang::En => "en-US",
    }
}

/// Plages (octets) que le correcteur épargne : code et mentions de la saisie
/// (même analyse que l'aperçu de la mise en forme).
pub(super) fn skip_ranges(text: &str, links: &[(String, String)]) -> Vec<Range<usize>> {
    let fmt = super::composer_fmt::scan(text, links);
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, f) in fmt.iter().enumerate() {
        if !(f.code || f.mention) {
            continue;
        }
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Empreinte de ce qui, hors du texte, change les zones épargnées.
pub(super) fn links_salt(links: &[(String, String)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    links.hash(&mut h);
    h.finish()
}

fn text_key(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Tronçon de vague : de `x0` à `x1`, sur la ligne de base `base` (relatifs à la mise en page).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seg {
    pub x0: f32,
    pub x1: f32,
    pub base: f32,
}

/// Mot faux visé par le clic droit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    /// Plage en caractères.
    pub range: Range<usize>,
    pub word: String,
    /// Empreinte du texte au clic : le menu ne vaut que pour ce texte.
    text: u64,
}

/// Ce que la saisie garde du correcteur d'une image à l'autre.
#[derive(Default)]
pub(super) struct Spell {
    pub checker: Checker,
    /// Plages (octets) et mise en page d'où viennent `segs` : tant qu'elles ne changent pas, rien n'est recalculé.
    ranges: Vec<Range<usize>>,
    galley: Option<Arc<Galley>>,
    pub(super) chars: Vec<Range<usize>>,
    pub(super) segs: Vec<Seg>,
    /// Origine de la mise en page à la dernière image (essais).
    pub(super) origin: Pos2,
    pub(super) target: Option<Target>,
    /// Recalculs des tronçons (essais).
    #[cfg(test)]
    pub(super) rebuilt: usize,
}

/// Plages en octets de `text` → plages en caractères (listes triées, sans recouvrement).
fn to_chars(text: &str, bytes: &[Range<usize>]) -> Vec<Range<usize>> {
    let (mut b0, mut c0) = (0, 0);
    let mut at = |b: usize| {
        c0 += text[b0..b].chars().count();
        b0 = b;
        c0
    };
    bytes
        .iter()
        .map(|r| {
            let s = at(r.start);
            s..at(r.end)
        })
        .collect()
}

/// Tronçons de vague des plages `ranges` (caractères) d'une mise en page : un par rangée et par
/// passage, coupé si deux glyphes voisins du texte ne le sont plus à l'écran (texte bidirectionnel).
pub(super) fn segments(galley: &Galley, ranges: &[Range<usize>]) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut c = 0;
    let mut k = 0;
    for row in &galley.rows {
        let mut run: Option<(usize, Seg)> = None;
        for g in &row.glyphs {
            while k < ranges.len() && ranges[k].end <= c {
                k += 1;
            }
            let hit = (k < ranges.len() && ranges[k].start <= c).then_some(k);
            let (x0, x1, base) = (row.pos.x + g.pos.x, row.pos.x + g.pos.x + g.advance_width, row.pos.y + g.pos.y);
            run = match (run, hit) {
                (Some((r, mut s)), Some(h)) if r == h && x0 >= s.x1 - 1.0 && x0 - s.x1 <= 4.0 && (base - s.base).abs() < 0.5 => {
                    s.x1 = s.x1.max(x1);
                    Some((r, s))
                }
                (prev, hit) => {
                    if let Some((_, s)) = prev {
                        out.push(s);
                    }
                    hit.map(|h| (h, Seg { x0, x1, base }))
                }
            };
            c += 1;
        }
        if let Some((_, s)) = run.take() {
            out.push(s);
        }
        if row.ends_with_newline {
            c += 1;
        }
    }
    out
}

/// Points de la ligne brisée d'un tronçon (pas de 2 points, amplitude de 1 point, 1 point sous la
/// ligne de base), calés sur les pixels de l'écran.
fn zigzag(pos: Pos2, s: Seg, ppp: f32) -> Vec<Pos2> {
    let snap = |v: f32| (v * ppp).round() / ppp;
    let (x0, x1) = (pos.x + s.x0, pos.x + s.x1);
    let top = pos.y + s.base + 1.0;
    let mut out = Vec::new();
    let mut x = x0;
    let mut up = false;
    while x < x1 {
        out.push(Pos2::new(snap(x), snap(top + if up { 0.0 } else { 1.0 })));
        x += 2.0;
        up = !up;
    }
    out.push(Pos2::new(snap(x1), snap(top + if up { 0.0 } else { 1.0 })));
    out
}

impl Spell {
    /// Vérifie le texte de `galley` et dessine la vague sous les mots faux. `caret` : octet du
    /// curseur si le champ a le clavier (le mot qu'il touche n'est pas jugé).
    pub(super) fn paint(&mut self, ui: &egui::Ui, pos: Pos2, galley: &Arc<Galley>, caret: Option<usize>, links: &[(String, String)], color: Color32) {
        self.origin = pos;
        let text = galley.text();
        let bytes = self.checker.marks(text, links_salt(links), caret, || skip_ranges(text, links));
        if bytes.is_empty() {
            if !self.segs.is_empty() || !self.ranges.is_empty() {
                self.segs.clear();
                self.chars.clear();
                self.ranges.clear();
                self.galley = None;
            }
            return;
        }
        let same = self.galley.as_ref().is_some_and(|g| Arc::ptr_eq(g, galley)) && self.ranges == bytes;
        if !same {
            self.chars = to_chars(text, bytes);
            self.segs = segments(galley, &self.chars);
            self.ranges = bytes.to_vec();
            self.galley = Some(galley.clone());
            #[cfg(test)]
            {
                self.rebuilt += 1;
            }
        }
        let ppp = ui.ctx().pixels_per_point();
        let stroke = epaint::Stroke::new(1.0, color);
        for s in &self.segs {
            ui.painter().add(epaint::Shape::line(zigzag(pos, *s, ppp), stroke));
        }
    }

    /// Mot faux sous `at` (position dans l'écran) : le mémorise pour le menu et demande ses suggestions.
    pub(super) fn aim(&mut self, galley: &Galley, pos: Pos2, at: Pos2) {
        self.target = None;
        if self.chars.is_empty() {
            return;
        }
        let i = galley.cursor_from_pos(at - pos).index.0;
        let Some(r) = self.chars.iter().find(|r| r.start <= i && i <= r.end).cloned() else { return };
        let text = galley.text();
        let word: String = text.chars().skip(r.start).take(r.end - r.start).collect();
        self.checker.suggest(&word);
        self.target = Some(Target { range: r, word, text: text_key(text) });
    }

    /// Cible du clic droit, si le texte est resté le même.
    pub(super) fn live_target(&self, text: &str) -> Option<&Target> {
        self.target.as_ref().filter(|t| t.text == text_key(text))
    }
}

/// Suggestions et ce qui rentre dans la limite du message ; `None` : réponse attendue.
pub(super) type Suggestions = Option<Vec<(String, bool)>>;

/// Ce que le menu du clic droit montre du correcteur.
pub(super) struct MenuView {
    /// Le correcteur est vérifiant (case cochée).
    pub on: bool,
    pub unsupported: bool,
    pub full: bool,
    /// Mot visé et suggestions (`None` : réponse attendue), avec ce qui rentre dans la limite.
    pub target: Option<(Target, Suggestions)>,
}

impl App {
    /// Vue du menu : `None` quand il n'y a pas de correcteur sur ce système (pas Windows, ou
    /// démarrage tenté sans dictionnaire). Vérification coupée avant le démarrage du fil : la
    /// case reste, pour pouvoir la remettre.
    pub(super) fn spell_menu_view(&self) -> Option<MenuView> {
        let spell = &self.input.spell;
        if !cfg!(windows) || (spell.checker.started() && !spell.checker.has_backend()) {
            return None;
        }
        let on = spell.checker.enabled;
        let text = self.composer_text();
        let room = self.composer_room();
        let target = if on {
            spell.live_target(text).map(|t| {
                let free = room + (t.range.end - t.range.start);
                let list = spell.checker.suggestions(&t.word).map(|l| l.into_iter().map(|s| { let ok = s.chars().count() <= free; (s, ok) }).collect());
                (t.clone(), list)
            })
        } else {
            None
        };
        Some(MenuView { on, unsupported: spell.checker.unsupported(), full: spell.checker.full(), target })
    }

    /// Ajoute un mot au dictionnaire du compte et le garde dans les réglages locaux.
    pub(super) fn spell_add(&mut self, word: &str) {
        if !self.input.spell.checker.add(word) {
            self.notify(crate::i18n::table::ff::t::SPELL_FULL.get(self.lang));
            return;
        }
        let Some(me) = self.store.me.as_ref().map(|u| u.id) else { return };
        let mut p = self.local.prefs.clone();
        p.spelling.words.insert(me, self.input.spell.checker.added());
        self.set_local_prefs(p);
        self.input.spell.target = None;
    }

    /// Aperçu hors ligne : un dictionnaire scripté (mots faux, suggestions), sans Windows.
    #[doc(hidden)]
    pub fn preview_spell(&mut self, wrong: &[&str], suggest: &[&str]) {
        let checker = &mut self.input.spell.checker;
        checker.attach(Some(Box::new(crate::state::orthographe::Scripted::new(wrong, suggest))));
    }

    /// Réglage « Vérifier l'orthographe » (page des réglages et menu de la saisie).
    pub(super) fn set_spell_enabled(&mut self, on: bool) {
        let mut p = self.local.prefs.clone();
        p.spelling.on = on;
        self.set_local_prefs(p);
        self.input.spell.checker.enabled = on;
        self.input.spell.target = None;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::single_range_in_vec_init)]
    use super::*;
    use crate::ui::composer_emoji::{input_layout, Kept};
    use eframe::egui::FontId;

    fn layout(text: &str, wrap: f32) -> Arc<Galley> {
        let ctx = egui::Context::default();
        let font = FontId::proportional(14.0);
        let mut kept = Kept::default();
        let mut out = None;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
        let mut run = ctx.run_ui(input, |ui| {
            out = Some(input_layout(ui, &mut kept, text, &[], &font, wrap, None).0);
        });
        run.textures_delta.clear();
        out.unwrap()
    }

    #[test]
    fn a_wrapped_word_gets_one_segment_per_row() {
        let text = "ab cdefghijklmnopqrstuvwxyzcdefghijklmnopqrstuvwxyzcdefghijklmnopqrstuvwxyz fin";
        let galley = layout(text, 120.0);
        assert!(galley.rows.len() >= 2, "le texte passe à la ligne");
        let start = 3;
        let end = text.chars().count() - 4;
        let segs = segments(&galley, &[start..end]);
        assert!(segs.len() >= 2, "{segs:?}");
        let bases: std::collections::BTreeSet<i32> = segs.iter().map(|s| s.base as i32).collect();
        assert_eq!(bases.len(), segs.len(), "un tronçon par rangée");
        assert!(segs.iter().all(|s| s.x1 > s.x0));
    }

    #[test]
    fn byte_ranges_become_char_ranges() {
        let text = "éé wordd ü";
        let b = text.find("wordd").unwrap();
        assert_eq!(to_chars(text, &[b..b + 5]), [3..8]);
        assert_eq!(to_chars(text, &[0..4, b..b + 5]), [0..2, 3..8]);
    }

    #[test]
    fn the_zigzag_steps_by_two_points_and_stays_under_the_baseline() {
        let pts = zigzag(Pos2::new(10.0, 20.0), Seg { x0: 0.0, x1: 9.0, base: 12.0 }, 1.0);
        assert!(pts.len() >= 5);
        assert!(pts.windows(2).all(|w| w[1].x > w[0].x && (w[1].y - w[0].y).abs() == 1.0));
        assert!(pts.iter().all(|p| p.y >= 33.0 && p.y <= 34.0));
        assert_eq!((pts[0].x, pts.last().unwrap().x), (10.0, 19.0));
    }

    #[test]
    fn skip_ranges_cover_code_and_mentions() {
        let text = "a `code` b <@1> c";
        let r = skip_ranges(text, &[]);
        assert!(r.iter().any(|r| text[r.clone()].contains("code")), "{r:?}");
    }
}
