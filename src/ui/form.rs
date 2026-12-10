//! Boutons et champs du gabarit (`widgets.rs`) sous la forme de widgets
//! d'egui, pour les pages de formulaire (paramètres du serveur, événements,
//! modération, invitations) : `ui.add(form::btn(..))` et
//! `ui.add_enabled(ok, form::primary(..))` remplacent les boutons d'egui sans
//! changer la mise en page autour.

use super::widgets::{self, Kind};
use crate::theme::Tokens;
use eframe::egui::{self, Margin, Response, RichText, Ui};

/// Bouton du gabarit, à poser avec `ui.add` ou `ui.add_enabled`.
pub(crate) struct Btn<'a> {
    t: &'a Tokens,
    kind: Kind,
    text: &'a str,
    /// Bouton de page de paramètres : ce que devient le bouton hors préréglages calqués.
    page: Page,
}

/// Ce que devient un bouton de page de paramètres hors préréglages calqués.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    /// Pas un bouton de page : toujours celui du gabarit.
    No,
    /// Le bouton d'egui, inchangé.
    Plain,
    /// Le bouton d'egui rempli de la couleur d'accent.
    Accent,
    /// Le bouton d'egui sans cadre (action discrète : « Réinitialiser »).
    Frameless,
}

impl egui::Widget for Btn<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        if !self.t.calque() {
            match self.page {
                Page::No => {}
                Page::Plain => return ui.add(egui::Button::new(self.text)),
                Page::Frameless => return ui.add(egui::Button::new(self.text).frame(false)),
                Page::Accent => return ui.add(egui::Button::new(RichText::new(self.text).color(self.t.colors.on_accent)).fill(self.t.colors.accent)),
            }
        }
        widgets::button(ui, self.t, self.kind, self.text)
    }
}

/// Action ordinaire : aplat neutre.
pub(crate) fn btn<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Secondary, text, page: Page::No }
}

/// Action principale : aplat d'accent.
pub(crate) fn primary<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Primary, text, page: Page::No }
}

/// Action destructrice : aplat rouge.
pub(crate) fn danger<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Danger, text, page: Page::No }
}

/// Action discrète (« Annuler » au pied d'une fenêtre) : texte seul.
pub(crate) fn link<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Link, text, page: Page::No }
}

/// Action ordinaire d'une page de paramètres : le bouton du gabarit dans les préréglages calqués,
/// le bouton d'egui, inchangé, dans les autres.
pub(crate) fn page<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Secondary, text, page: Page::Plain }
}

/// Action principale d'une page de paramètres (voir [`page`]).
pub(crate) fn page_primary<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Primary, text, page: Page::Plain }
}

/// Action principale d'une page de paramètres qui, hors préréglages calqués, garde son fond
/// d'accent.
pub(crate) fn page_accent<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Primary, text, page: Page::Accent }
}

/// Action discrète d'une page de paramètres : texte seul dans les préréglages calqués, bouton
/// d'egui sans cadre dans les autres.
pub(crate) fn page_link<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Link, text, page: Page::Frameless }
}

/// Action destructrice d'une page de paramètres (voir [`page`]).
pub(crate) fn page_danger<'a>(t: &'a Tokens, text: &'a str) -> Btn<'a> {
    Btn { t, kind: Kind::Danger, text, page: Page::Plain }
}

/// Champ sur une ligne au gabarit ([`widgets::field`]), borné à `max`
/// caractères (0 : sans borne).
pub(crate) fn field(ui: &mut Ui, t: &Tokens, text: &mut String, hint: &str, max: usize) -> Response {
    if max == 0 {
        return widgets::field(ui, t, text, hint);
    }
    let size = egui::vec2(ui.available_width(), t.field_height());
    let pad = (t.spacing.item_x + t.spacing.item_y).round().clamp(0.0, 127.0) as i8;
    let edit = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(t.colors.faint))
        .font(egui::FontId::proportional(t.typography.body))
        .margin(Margin::symmetric(pad, 0))
        .char_limit(max)
        .align(egui::Align2::LEFT_CENTER);
    ui.add_sized(size, edit)
}
