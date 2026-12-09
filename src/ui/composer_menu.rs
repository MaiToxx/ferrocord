//! Menus contextuels de la zone de saisie et d'un lien (F7), et texte collé
//! trop long changé en fichier `message.txt` (F6), comme le client officiel.
//!
//! Le correcteur orthographique (lot L120) ajoute ses lignes en tête du menu
//! de la saisie : suggestions, « Ajouter au dictionnaire », case « Vérifier l'orthographe »
//! (`composer_ortho`).

use super::{menu, App};
use crate::i18n::table::ff::t as ft;
use crate::theme::{icons::Icon, Tokens};
use eframe::egui::{self, Id};

/// Nom du fichier fait d'un texte collé trop long (celui de Discord).
pub(super) const PASTE_FILE: &str = "message.txt";

/// Retire de `events` les textes collés qui feraient dépasser la limite
/// (`room` : caractères encore libres dans le message) et les rend : ils
/// partent en pièce jointe au lieu d'entrer dans le champ.
pub(super) fn take_long_pastes(events: &mut Vec<egui::Event>, room: usize) -> Vec<String> {
    let mut out = Vec::new();
    events.retain(|e| match e {
        egui::Event::Paste(s) if s.chars().count() > room => {
            out.push(s.clone());
            false
        }
        _ => true,
    });
    out
}

/// Ce que le geste de collage de cette image demande ([`paste_plan`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct PastePlan {
    /// Lire la liste de fichiers du presse-papiers maintenant.
    pub read: bool,
    /// Un collage de ce geste est déjà traité (valeur à garder pour l'image suivante).
    pub handled: bool,
}

/// Quand lire les fichiers du presse-papiers : à chaque événement de collage
/// (texte ou image), et au relâchement de Ctrl+V si l'enfoncement n'a produit
/// aucun événement (un fichier copié dans l'Explorateur n'en produit pas).
/// Une seule lecture par geste : `handled` (collage vu à l'enfoncement) empêche
/// la lecture du relâchement. Il retombe au relâchement et dès que Ctrl est levé,
/// pour qu'un « Coller » du menu ne bloque pas le geste suivant. `focus` : la
/// saisie (ou rien) a le clavier ; sinon aucune lecture.
pub(super) fn paste_plan(events: &[egui::Event], focus: bool, handled: bool, ctrl: bool) -> PastePlan {
    if !focus {
        return PastePlan::default();
    }
    let pasted = events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_)));
    let released = events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::V, pressed: false, modifiers, .. } if modifiers.command && !modifiers.shift && !modifiers.alt));
    PastePlan { read: pasted || (released && !handled), handled: (handled || pasted) && ctrl && !released }
}

/// Sélection de la saisie (caractères, début ≤ fin), gardée d'une image à
/// l'autre : le clic droit qui ouvre le menu peut déplacer le curseur.
#[derive(Clone, Copy, Default)]
struct Kept(Option<(usize, usize)>);

fn kept_id() -> Id {
    Id::unique("ferrocord.saisie.sélection")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Cut,
    Copy,
    Paste,
    SelectAll,
    /// Suggestion de la liste du correcteur (rang).
    Replace(usize),
    AddWord,
    ToggleSpell,
    /// Ligne inactive.
    Nothing,
}

fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

/// Retire `a..b` (caractères) de `text` et rend le passage retiré.
pub(super) fn cut_range(text: &mut String, a: usize, b: usize) -> String {
    let (a, b) = (byte_at(text, a.min(b)), byte_at(text, a.max(b)));
    text.drain(a..b).collect()
}

impl App {
    /// Clic droit dans la zone de saisie : couper, copier, coller, tout sélectionner.
    pub(super) fn composer_context_menu(&mut self, ui: &egui::Ui, id: Id, resp: &egui::Response) {
        let ctx = ui.ctx().clone();
        let t = self.theme.clone();
        let lang = self.lang;
        let opened = resp.context_menu_opened();
        let right = ctx.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released() || i.pointer.secondary_clicked());
        let state = egui::TextEdit::load_state(&ctx, id);
        // Sélection d'avant le clic droit.
        if !opened && !right {
            let now = state.as_ref().and_then(|s| s.cursor.char_range()).map(|r| (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0)));
            ctx.data_mut(|d| d.insert_temp(kept_id(), Kept(now)));
        }
        let kept = ctx.data(|d| d.get_temp::<Kept>(kept_id())).unwrap_or_default().0;
        let len = self.input_chars();
        let sel = kept.filter(|(a, b)| a != b && *b <= len);
        // Correcteur orthographique : mot visé, suggestions, case (lot L120).
        let spell = self.spell_menu_view();
        let mut act: Option<Edit> = None;
        resp.context_menu(|ui| {
            let line = |ui: &mut egui::Ui, act: &mut Option<Edit>, on: bool, text: &str, icon: Option<Icon>, e: Edit| {
                if ui.add_enabled_ui(on, |ui| menu::item(ui, &t, text, icon, false)).inner.clicked() {
                    *act = Some(e);
                }
            };
            if let Some(view) = &spell {
                if let Some((_, list)) = &view.target {
                    match list {
                        None => line(ui, &mut act, false, ft::SPELL_LOOKING.get(lang), None, Edit::Nothing),
                        Some(list) if list.is_empty() => line(ui, &mut act, false, ft::SPELL_NONE.get(lang), None, Edit::Nothing),
                        Some(list) => {
                            for (i, (s, fits)) in list.iter().enumerate() {
                                line(ui, &mut act, *fits, s, None, Edit::Replace(i));
                            }
                        }
                    }
                    menu::separator(ui, &t);
                    let (text, on) = if view.full { (ft::SPELL_FULL.get(lang), false) } else { (ft::SPELL_ADD.get(lang), true) };
                    line(ui, &mut act, on, text, None, Edit::AddWord);
                    menu::separator(ui, &t);
                }
                if view.unsupported && view.on {
                    line(ui, &mut act, false, ft::SPELL_NO_DICT.get(lang), None, Edit::Nothing);
                }
                let mut on = view.on;
                if menu::check(ui, &t, ft::SPELL_CHECK.get(lang), &mut on) {
                    act = Some(Edit::ToggleSpell);
                    ui.close();
                }
                menu::separator(ui, &t);
            }
            line(ui, &mut act, sel.is_some(), ft::CUT.get(lang), None, Edit::Cut);
            line(ui, &mut act, sel.is_some(), ft::COPY.get(lang), None, Edit::Copy);
            line(ui, &mut act, true, ft::PASTE.get(lang), None, Edit::Paste);
            menu::separator(ui, &t);
            line(ui, &mut act, len > 0, ft::SELECT_ALL.get(lang), None, Edit::SelectAll);
        });
        let Some(act) = act else { return };
        let mut state = state.unwrap_or_default();
        let set = |state: &mut egui::text_edit::TextEditState, a: usize, b: usize| {
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        };
        match (act, sel) {
            (Edit::Cut, Some((a, b))) => {
                let cut = self.cut_composer(a, b);
                ctx.copy_text(cut);
                set(&mut state, a, a);
            }
            (Edit::Copy, Some((a, b))) => {
                ctx.copy_text(self.composer_text().chars().skip(a).take(b - a).collect());
                set(&mut state, a, b);
            }
            (Edit::Paste, _) => {
                // Le système rend le presse-papiers par un événement « coller »,
                // que le champ (ou la conversion en fichier) reçoit à l'image suivante.
                let (a, b) = kept.filter(|(_, b)| *b <= len).unwrap_or((len, len));
                set(&mut state, a, b);
                // Fichiers copiés dans l'Explorateur : joints, rien n'est collé dans le champ.
                let files = self.store.channel.is_some_and(|cid| self.paste_clipboard_files(cid));
                if !files {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
            }
            (Edit::SelectAll, _) => set(&mut state, 0, len),
            (Edit::Replace(i), _) => {
                let picked = spell.as_ref().and_then(|v| v.target.as_ref()).and_then(|(t, list)| Some((t.range.clone(), list.as_ref()?.get(i)?.0.clone())));
                if let Some((r, new)) = picked
                    && self.replace_composer(r.start, r.end, &new)
                {
                    let end = r.start + new.chars().count();
                    set(&mut state, end, end);
                    self.input.spell.target = None;
                }
            }
            (Edit::AddWord, _) => {
                if let Some((t, _)) = spell.as_ref().and_then(|v| v.target.as_ref()) {
                    self.spell_add(&t.word);
                }
            }
            (Edit::ToggleSpell, _) => {
                let on = spell.as_ref().is_some_and(|v| v.on);
                self.set_spell_enabled(!on);
            }
            _ => {}
        }
        egui::TextEdit::store_state(&ctx, id, state);
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
    }
}

/// Menu du clic droit sur un lien d'un message : ouvrir, copier.
pub(super) fn link_menu(ui: &mut egui::Ui, t: &Tokens, url: &str) {
    let lang = crate::i18n::language();
    if menu::item(ui, t, ft::OPEN_LINK.get(lang), Some(Icon::ArrowRight), false).clicked() && !super::search::follow_link(ui.ctx(), url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    if menu::item(ui, t, ft::COPY_LINK.get(lang), None, false).clicked() {
        ui.ctx().copy_text(url.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_pastes_leave_the_field() {
        let mut events = vec![egui::Event::Paste("court".into()), egui::Event::Paste("é".repeat(11)), egui::Event::Copy];
        assert_eq!(take_long_pastes(&mut events, 10), vec!["é".repeat(11)]);
        assert_eq!(events, vec![egui::Event::Paste("court".into()), egui::Event::Copy]);
        assert!(take_long_pastes(&mut events, 5).is_empty(), "juste à la limite : reste du texte");
    }

    fn v_up(modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers }
    }

    #[test]
    fn release_of_ctrl_v_without_a_paste_event_reads_once() {
        let plan = paste_plan(&[v_up(egui::Modifiers::COMMAND)], true, false, true);
        assert_eq!(plan, PastePlan { read: true, handled: false });
        // Sans Ctrl, avec Maj ou avec Alt : pas un collage.
        for m in [egui::Modifiers::NONE, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Modifiers::COMMAND | egui::Modifiers::ALT] {
            assert!(!paste_plan(&[v_up(m)], true, false, true).read, "{m:?}");
        }
    }

    #[test]
    fn a_paste_then_the_release_of_the_same_gesture_read_once() {
        let down = paste_plan(&[egui::Event::Paste("x".into())], true, false, true);
        assert_eq!(down, PastePlan { read: true, handled: true });
        let up = paste_plan(&[v_up(egui::Modifiers::COMMAND)], true, down.handled, true);
        assert_eq!(up, PastePlan { read: false, handled: false }, "le relâchement ne relit pas, le geste est fini");
        // Collage d'une image : même chose.
        let image = egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::example()));
        assert!(paste_plan(&[image], true, false, true).read);
        // Collage et relâchement dans la même image : une lecture.
        assert_eq!(paste_plan(&[egui::Event::Paste("x".into()), v_up(egui::Modifiers::COMMAND)], true, false, true), PastePlan { read: true, handled: false });
    }

    /// Un « Coller » du menu (sans Ctrl tenu) ne laisse pas de drapeau qui bloquerait le geste suivant.
    #[test]
    fn a_menu_paste_leaves_no_stale_flag() {
        let menu = paste_plan(&[egui::Event::Paste("x".into())], true, false, false);
        assert_eq!(menu, PastePlan { read: true, handled: false });
        assert!(paste_plan(&[v_up(egui::Modifiers::COMMAND)], true, menu.handled, true).read);
    }

    /// Un autre champ a le clavier : rien n'est lu.
    #[test]
    fn nothing_is_read_when_another_field_has_the_keyboard() {
        assert_eq!(paste_plan(&[egui::Event::Paste("x".into()), v_up(egui::Modifiers::COMMAND)], false, false, true), PastePlan::default());
    }

    #[test]
    fn cut_works_on_characters() {
        let mut s = "été à Noël".to_string();
        assert_eq!(cut_range(&mut s, 6, 4), "à ");
        assert_eq!(s, "été Noël");
        assert_eq!(cut_range(&mut s, 3, 99), " Noël");
    }
}
