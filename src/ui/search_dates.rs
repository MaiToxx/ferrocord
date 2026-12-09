//! Calendrier des filtres de date de la recherche (`avant:`, `apres:`, `pendant:`) : une grille de
//! 7 colonnes sur 6 semaines sous les propositions, mois précédent et suivant, jour choisi au clic
//! ou à Entrée (qui insère `AAAA-MM-JJ `), flèches pour se déplacer.
//!
//! La partie calcul (grille, déplacements, texte inséré) est pure et essayée ; la partie dessin ne
//! tient que le mois montré et le jour du clavier. Les dates acceptées sont celles de
//! `state::search::date` : le calendrier n'ouvre aucune règle de plus.
//!
//! Adapté de Serein (crates/ui/src/search_date_picker.rs), © 2026 Serein contributors, MIT OR Apache-2.0,
//! repris sous MIT : la grille mensuelle et le recul d'un mois ; le dessin suit les jetons de Ferrocord.

use crate::i18n::{time as tm, Lang};
use crate::i18n::table::search::t;
use crate::theme::Tokens;
use chrono::{Datelike, Duration, NaiveDate};
use eframe::egui::{self, Key, Modifiers, RichText};

/// Premier jour proposé : le premier jour de l'histoire de Discord.
pub(super) fn earliest() -> NaiveDate {
    NaiveDate::from_ymd_opt(2015, 1, 1).expect("date valide")
}

/// État du calendrier : mois montré (un jour de ce mois) et jour pris au clavier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cal {
    pub(super) month: Option<NaiveDate>,
    pub(super) cursor: Option<NaiveDate>,
}

impl Cal {
    /// Une frappe : le calendrier repart de la date tapée (ou d'aujourd'hui).
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Mois à montrer : celui qu'on a choisi, sinon celui de la date tapée, sinon celui d'aujourd'hui.
    pub(super) fn shown(&self, typed: &str, today: NaiveDate) -> NaiveDate {
        let d = self.month.or_else(|| crate::state::search::date(typed)).unwrap_or(today);
        first_of_month(clamp(d, today))
    }

    /// Jour du clavier, ramené dans les bornes.
    pub(super) fn key_day(&self, typed: &str, today: NaiveDate) -> NaiveDate {
        clamp(self.cursor.or_else(|| crate::state::search::date(typed)).unwrap_or(today), today)
    }
}

/// Jour ramené entre le premier jour proposé et aujourd'hui.
pub(super) fn clamp(d: NaiveDate, today: NaiveDate) -> NaiveDate {
    d.clamp(earliest(), today.max(earliest()))
}

pub(super) fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

/// Mois décalé de `n` (négatif : avant), au premier du mois.
pub(super) fn shift_month(d: NaiveDate, n: i32) -> NaiveDate {
    let idx = d.year() * 12 + d.month0() as i32 + n;
    NaiveDate::from_ymd_opt(idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1, 1).unwrap_or(d)
}

/// Jour décalé de `n` mois, au même quantième si le mois d'arrivée l'a (sinon son dernier jour).
pub(super) fn shift_same_day(d: NaiveDate, n: i32) -> NaiveDate {
    let first = shift_month(first_of_month(d), n);
    let last = shift_month(first, 1) - Duration::days(1);
    first.with_day(d.day()).unwrap_or(last)
}

/// Grille de 6 semaines (42 jours) du mois de `month`, la première commençant un lundi (`monday_first`)
/// ou un dimanche.
pub(super) fn grid(month: NaiveDate, monday_first: bool) -> [NaiveDate; 42] {
    let first = first_of_month(month);
    let lead = if monday_first { first.weekday().num_days_from_monday() } else { first.weekday().num_days_from_sunday() };
    let start = first - Duration::days(i64::from(lead));
    std::array::from_fn(|i| start + Duration::days(i as i64))
}

/// Texte du champ une fois le jour choisi : `tete` est le début du texte avec la clé du filtre
/// (`rdv avant:`), la date est suivie d'une espace (le mot est fini).
pub(super) fn completion(head_with_key: &str, d: NaiveDate) -> String {
    format!("{head_with_key}{} ", d.format("%Y-%m-%d"))
}

/// Mouvement demandé au clavier : jours (flèches latérales avec Alt), semaines (flèches haut et bas),
/// mois (pages précédente et suivante).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Days(i64),
    Months(i32),
}

impl Step {
    pub(super) fn apply(self, d: NaiveDate) -> NaiveDate {
        match self {
            Self::Days(n) => d + Duration::days(n),
            Self::Months(n) => shift_same_day(d, n),
        }
    }
}

/// Touches de navigation du calendrier prises dans l'entrée (consommées).
pub(super) fn keys(i: &mut egui::InputState) -> Option<Step> {
    let alt = Modifiers::ALT;
    for (m, k, s) in [
        (Modifiers::NONE, Key::ArrowUp, Step::Days(-7)),
        (Modifiers::NONE, Key::ArrowDown, Step::Days(7)),
        (alt, Key::ArrowLeft, Step::Days(-1)),
        (alt, Key::ArrowRight, Step::Days(1)),
        (Modifiers::NONE, Key::PageUp, Step::Months(-1)),
        (Modifiers::NONE, Key::PageDown, Step::Months(1)),
    ] {
        if i.consume_key(m, k) {
            return Some(s);
        }
    }
    None
}

/// Dessine le calendrier du mois `month` ; renvoie le jour cliqué et si le mois a changé. Le mois
/// change aux boutons (`month` est alors mis à jour) : ce clic ôterait le clavier au champ de
/// recherche (egui le lui retire à tout clic ailleurs), l'appelant le lui rend.
pub(super) fn show(ui: &mut egui::Ui, tk: &Tokens, lang: Lang, month: &mut NaiveDate, key_day: Option<NaiveDate>, today: NaiveDate) -> (Option<NaiveDate>, bool) {
    let today = today.max(earliest());
    let monday_first = lang == Lang::Fr;
    let cell = 28.0;
    let mut picked = None;
    let mut moved = false;
    ui.add_space(4.0);
    ui.separator();
    ui.horizontal(|ui| {
        let can_prev = *month > first_of_month(earliest());
        let can_next = *month < first_of_month(today);
        if ui.add_enabled(can_prev, egui::Button::new("‹")).on_hover_text(t::PREVIOUS.get(lang)).clicked() {
            *month = shift_month(*month, -1);
            moved = true;
        }
        let title = format!("{} {}", tm::month(lang, month.month0() as usize), month.year());
        ui.add_sized([cell * 7.0 - 2.0 * 26.0 - 8.0, 22.0], egui::Label::new(RichText::new(title).strong().color(tk.colors.text_strong)));
        if ui.add_enabled(can_next, egui::Button::new("›")).on_hover_text(t::NEXT.get(lang)).clicked() {
            *month = shift_month(*month, 1);
            moved = true;
        }
    });
    let days = grid(*month, monday_first);
    egui::Grid::new("recherche-calendrier").spacing(egui::vec2(2.0, 2.0)).min_col_width(cell).show(ui, |ui| {
        for i in 0..7 {
            let name = tm::weekday(lang, if monday_first { i } else { (i + 6) % 7 });
            let short: String = name.chars().take(2).collect();
            ui.add_sized([cell, 18.0], egui::Label::new(RichText::new(short).small().color(tk.colors.muted)));
        }
        ui.end_row();
        for week in days.chunks(7) {
            for &d in week {
                let ok = (earliest()..=today).contains(&d);
                let in_month = d.month() == month.month();
                let sel = key_day == Some(d);
                let ink = if !ok { tk.colors.faint } else if in_month { tk.colors.text } else { tk.colors.muted };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(cell, cell - 4.0), if ok { egui::Sense::click() } else { egui::Sense::hover() });
                if sel {
                    ui.painter().rect_filled(rect, tk.r_row(), tk.colors.accent);
                } else if d == today {
                    ui.painter().rect_stroke(rect, tk.r_row(), egui::Stroke::new(1.0, tk.colors.accent), egui::StrokeKind::Inside);
                } else if resp.hovered() && ok {
                    ui.painter().rect_filled(rect, tk.r_row(), tk.colors.hover);
                }
                let ink = if sel { tk.colors.on_accent } else { ink };
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, d.day().to_string(), egui::FontId::proportional(tk.typography.small), ink);
                if ok && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    picked = Some(d);
                }
            }
            ui.end_row();
        }
    });
    (picked, moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn grid_has_six_weeks_starting_on_the_right_day() {
        for monday in [true, false] {
            for month in [d(2024, 2, 10), d(2026, 11, 1), d(2023, 10, 31), d(2015, 1, 5)] {
                let g = grid(month, monday);
                assert_eq!(g.len(), 42);
                let first = if monday { chrono::Weekday::Mon } else { chrono::Weekday::Sun };
                assert_eq!(g[0].weekday(), first);
                assert!(g.windows(2).all(|w| w[1] == w[0] + Duration::days(1)));
                assert!(g.contains(&first_of_month(month)));
                // Le premier du mois est dans la première semaine.
                assert!(g[..7].contains(&first_of_month(month)));
            }
        }
        // 1er février 2024 : un jeudi.
        assert_eq!(grid(d(2024, 2, 1), true)[0], d(2024, 1, 29));
        assert_eq!(grid(d(2024, 2, 1), false)[0], d(2024, 1, 28));
    }

    #[test]
    fn month_moves_cross_years_and_keep_valid_days() {
        assert_eq!(shift_month(d(2024, 1, 15), -1), d(2023, 12, 1));
        assert_eq!(shift_month(d(2024, 12, 15), 1), d(2025, 1, 1));
        assert_eq!(shift_month(d(2024, 3, 31), -13), d(2023, 2, 1));
        assert_eq!(shift_same_day(d(2024, 3, 31), -1), d(2024, 2, 29));
        assert_eq!(shift_same_day(d(2023, 3, 31), -1), d(2023, 2, 28));
        assert_eq!(shift_same_day(d(2024, 1, 31), 1), d(2024, 2, 29));
    }

    #[test]
    fn picked_day_is_inserted_as_a_finished_word() {
        let text = completion("rdv avant:", d(2024, 2, 29));
        assert_eq!(text, "rdv avant:2024-02-29 ");
        // Le texte s'analyse : bissextile accepté, 2023-02-29 refusé (règles existantes).
        assert!(crate::state::search::date("2024-02-29").is_some());
        assert!(crate::state::search::date("2023-02-29").is_none());
        let names = crate::state::search::Names::default();
        assert!(crate::state::search::parse("pendant:2024-02-29", &names, 0, crate::state::search::Sort::Newest).is_ok());
        assert!(crate::state::search::parse("pendant:2023-02-29", &names, 0, crate::state::search::Sort::Newest).is_err());
    }

    #[test]
    fn keyboard_day_is_bounded_and_starts_from_the_typed_date() {
        let today = d(2026, 12, 8);
        let mut cal = Cal::default();
        assert_eq!(cal.key_day("", today), today);
        assert_eq!(cal.key_day("2024-03-10", today), d(2024, 3, 10));
        assert_eq!(cal.shown("2024-03-10", today), d(2024, 3, 1));
        // Futur : ramené à aujourd'hui ; passé lointain : au premier jour proposé.
        assert_eq!(cal.key_day("2031-01-01", today), today);
        assert_eq!(cal.key_day("2001-01-01", today), earliest());
        cal.cursor = Some(Step::Days(7).apply(today));
        assert_eq!(cal.key_day("", today), today, "pas plus loin qu'aujourd'hui");
        cal.reset();
        assert_eq!(cal, Cal::default());
    }
}
