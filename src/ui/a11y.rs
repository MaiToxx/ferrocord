//! Accessibilité (lot C5) : nom lu par les lecteurs d'écran pour un
//! message, contour du clavier commun à toute l'interface, Échap qui ferme
//! une fenêtre. L'arbre AccessKit est produit par egui (`accesskit` activé
//! dans eframe) ; les tests le lisent dans la sortie du contexte.

use crate::i18n::table::a11y::{f, t as tx};
use crate::i18n::{time, Lang};
use crate::state::markdown::{BlockKind, Doc};
use crate::state::model::Message;
use crate::theme::Tokens;
use eframe::egui::{self, Id, Key, Modifiers};

/// Texte du message tel qu'un lecteur d'écran le dit : spoilers non
/// révélés remplacés par « [spoiler] » (une fois par spoiler).
pub(super) fn spoken(lang: Lang, doc: &Doc) -> String {
    let hidden = tx::MSG_SPOILER.get(lang);
    let mut lines = Vec::new();
    for b in &doc.blocks {
        if let BlockKind::Code { spoiler: Some(_), .. } = b.kind {
            lines.push(hidden.to_string());
            continue;
        }
        let mut line = String::new();
        let mut last = None;
        for s in &b.spans {
            match s.style.spoiler {
                Some(n) if last == Some(n) => {}
                Some(n) => {
                    line.push_str(hidden);
                    last = Some(n);
                }
                None => {
                    line.push_str(&s.text);
                    last = None;
                }
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Nom d'un message : auteur, heure, texte, puis « modifié », « épinglé »,
/// pièces jointes et réactions.
pub(super) fn message_label(lang: Lang, m: &Message, doc: &Doc, ts: i64, h24: bool) -> String {
    let mut s = f::message(lang, &m.author, time::clock(lang, ts, true, h24), spoken(lang, doc));
    for (on, word) in [(m.edited, tx::MSG_EDITED), (m.meta.pinned, tx::MSG_PINNED)] {
        if on {
            s.push_str(" (");
            s.push_str(word.get(lang));
            s.push(')');
        }
    }
    if !m.attachments.is_empty() {
        let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
        s.push_str(". ");
        s.push_str(&f::attachments(lang, names.join(", ")));
    }
    if !m.meta.reactions.is_empty() {
        let list: Vec<String> = m.meta.reactions.iter().map(|r| f::reaction(lang, r.emoji.display(), crate::i18n::number(lang, u64::from(r.normal) + u64::from(r.burst)))).collect();
        s.push_str(". ");
        s.push_str(&f::reactions(lang, list.join(", ")));
    }
    s
}

/// Ce qu'une ligne (serveur, salon, conversation) ne fait que dessiner :
/// trait des non-lus, pastille des mentions, texte éteint d'un salon muet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RowState {
    pub unread: bool,
    pub mentions: u32,
    pub muted: bool,
}

/// Nom lu pour une ligne : son nom, puis son état.
pub(super) fn row_label(lang: Lang, name: &str, s: RowState) -> String {
    let mut out = name.to_string();
    let mut add = |word: &str| {
        out.push_str(", ");
        out.push_str(word);
    };
    if s.unread {
        add(tx::ROW_UNREAD.get(lang));
    }
    match s.mentions {
        0 => {}
        1 => add(tx::ROW_MENTION.get(lang)),
        n => add(&f::row_mentions(lang, crate::i18n::number(lang, u64::from(n)))),
    }
    if s.muted {
        add(tx::ROW_MUTED.get(lang));
    }
    out
}

/// Nom lu pour un MP non lu du rail : « nom, N messages non lus » (« 1 message non lu » au singulier).
pub(super) fn dm_rail_label(lang: Lang, name: &str, n: u32) -> String {
    match n {
        1 => f::dm_rail_one(lang, name),
        n => f::dm_rail(lang, name, crate::i18n::number(lang, u64::from(n))),
    }
}

/// Rôle, nom et état d'une ligne ; `open` : c'est l'endroit affiché (dit
/// comme un bouton enfoncé).
pub(super) fn row_info(lang: Lang, name: &str, s: RowState, open: bool) -> egui::WidgetInfo {
    egui::WidgetInfo::selected(egui::Role::Button, true, open, row_label(lang, name, s))
}

/// Rôle et nom d'une zone cliquable posée à la main (`ui.interact`) : sans
/// eux, elle prend le clavier et un lecteur d'écran n'en dit rien.
pub(super) fn button(resp: &egui::Response, label: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, resp.enabled(), label));
}

/// Donne un nom à l'élément `id` s'il n'en a pas (champ de saisie nommé par
/// son invite, que les lecteurs d'écran ne lisent pas toujours).
pub(super) fn name(ctx: &egui::Context, id: Id, label: &str) {
    ctx.accesskit_node_builder(id, |n| {
        if n.label().is_none_or(str::is_empty) {
            n.set_label(label);
        }
    });
}

/// Échap pressé (et pris : une seule fenêtre se ferme par appui).
pub(super) fn escape(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}

fn keyboard_id() -> Id {
    Id::unique("ferrocord.a11y.clavier")
}

/// Le clavier sert à naviguer (F6, menu ouvert à la touche Menu) : le
/// contour de l'élément qui l'a se montre.
pub(super) fn keyboard_in_use(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(keyboard_id(), true));
}

/// Contour de l'élément qui a le clavier, avec les jetons `focus` du thème,
/// pour tout widget (ceux d'egui comme les nôtres). Montré quand le clavier
/// sert à naviguer (Tab, flèches), retiré au premier clic, comme Discord.
pub(super) fn focus_ring(ctx: &egui::Context, t: &Tokens) {
    let (keys, click) = ctx.input(|i| {
        let keys = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight, pressed: true, .. }));
        (keys, i.pointer.any_pressed())
    });
    // Le clic droit que la touche Menu envoie à l'élément n'est pas la souris.
    let (keys, click) = if super::zones::keyboard_click(ctx) { (true, false) } else { (keys, click) };
    let mut on = ctx.data(|d| d.get_temp::<bool>(keyboard_id())).unwrap_or(false);
    if keys || click {
        on = keys && !click;
        ctx.data_mut(|d| d.insert_temp(keyboard_id(), on));
    }
    if !on {
        return;
    }
    let Some(id) = ctx.memory(|m| m.focused()) else { return };
    let Some(resp) = ctx.read_response(id) else { return };
    let stroke = egui::Stroke::new(t.shapes.focus, t.colors.focus);
    ctx.layer_painter(resp.layer_id).with_clip_rect(resp.interact_rect.expand(t.shapes.focus)).rect_stroke(resp.rect, t.r_row(), stroke, egui::StrokeKind::Inside);
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::state::social::{Emoji, Reaction};
    use eframe::egui::accesskit::{Node, Role};

    /// Nœuds de l'arbre AccessKit d'une image.
    pub(in crate::ui) fn nodes(out: &egui::FullOutput) -> Vec<Node> {
        out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter().map(|(_, n)| n.clone())).collect()
    }

    /// Nœuds qu'un lecteur d'écran atteint : l'arbre parcouru depuis sa
    /// racine, sans les sous-arbres cachés.
    pub(in crate::ui) fn exposed(out: &egui::FullOutput) -> Vec<(egui::accesskit::NodeId, Node)> {
        let Some(update) = out.platform_output.accesskit_update.as_ref() else { return Vec::new() };
        let Some(tree) = update.tree.as_ref() else { return Vec::new() };
        let by_id: std::collections::HashMap<_, _> = update.nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut seen = Vec::new();
        let mut todo = vec![tree.root];
        while let Some(id) = todo.pop() {
            let Some(n) = by_id.get(&id) else { continue };
            if n.is_hidden() {
                continue;
            }
            todo.extend(n.children().iter().copied());
            seen.push((id, (*n).clone()));
        }
        seen
    }

    /// Nœuds qu'on peut atteindre au clavier ou activer, sans nom lisible :
    /// rôle et rectangle (pour retrouver l'élément). Une zone cliquable
    /// posée à la main (`ui.interact`) sans rôle ni nom en fait partie : elle
    /// prend le clavier, et un lecteur d'écran n'en dit rien.
    pub(in crate::ui) fn unnamed(out: &egui::FullOutput) -> Vec<String> {
        exposed(out)
            .iter()
            .map(|(_, n)| n)
            .filter(|n| {
                matches!(n.role(), Role::Button | Role::CheckBox | Role::RadioButton | Role::Link | Role::TextInput | Role::MultilineTextInput | Role::ComboBox | Role::Slider | Role::Tab | Role::ListItem | Role::Article)
                    || (n.supports_action(egui::accesskit::Action::Click) && n.supports_action(egui::accesskit::Action::Focus))
            })
            .filter(|n| n.label().is_none_or(|l| l.trim().is_empty()) && n.value().is_none_or(|v| v.trim().is_empty()) && n.labelled_by().is_empty())
            .map(|n| format!("{:?} {:?}", n.role(), n.bounds()))
            .collect()
    }

    /// Libellés de rôle `role` présents dans l'image.
    pub(in crate::ui) fn labels(out: &egui::FullOutput, role: Role) -> Vec<String> {
        nodes(out).iter().filter(|n| n.role() == role).filter_map(|n| n.label().map(str::to_string)).collect()
    }

    /// Application principale avec deux messages, salon 10 du serveur 9 ouvert.
    fn main_app() -> crate::ui::App {
        use crate::ui::keys::tests::{app, test_message};
        let mut a = app();
        let mut messages = Vec::new();
        for (n, author) in [(1u64, 3u64), (2, 1)] {
            let mut m = Message { channel_id: 10, guild_id: Some(9), author_id: author, content: format!("bonjour {n}"), ..test_message(n << 22) };
            m.meta.reactions.push(Reaction { emoji: Emoji::Unicode("🔥".into()), normal: 1, burst: 0, me: false, me_burst: false, burst_colors: Vec::new() });
            messages.push(m);
        }
        a.store.apply(crate::state::Event::History { channel_id: 10, before: None, messages });
        a
    }

    fn settle(a: &mut crate::ui::App) -> egui::FullOutput {
        let mut out = crate::ui::tests::frame(a, Vec::new());
        for _ in 0..3 {
            out = crate::ui::tests::frame(a, Vec::new());
        }
        out
    }

    /// Écran principal : serveurs, salons, messages (auteur, heure, texte,
    /// réactions) ont un rôle et un nom ; aucun bouton à icône sans nom.
    #[test]
    fn main_screen_is_named_for_screen_readers() {
        let mut a = main_app();
        let out = settle(&mut a);
        assert_eq!(unnamed(&out), Vec::<String>::new(), "éléments sans nom");
        let buttons = labels(&out, Role::Button);
        assert!(buttons.iter().any(|l| l.contains("Alpha")), "serveur nommé : {buttons:?}");
        assert!(buttons.iter().any(|l| l.contains("général")), "salon nommé : {buttons:?}");
        let msgs = labels(&out, Role::Article);
        assert_eq!(msgs.len(), 2, "{msgs:?}");
        assert!(msgs.iter().any(|m| m.starts_with("Bob, ") && m.contains("bonjour 1") && m.contains("Réactions\u{a0}: 🔥 1")), "{msgs:?}");
    }

    /// Fenêtres : chacune est nommée, s'atteint au clavier, et Échap la ferme.
    #[test]
    fn windows_are_named_and_close_on_escape() {
        use crate::ui::keys::tests::key;
        let esc = || key(Key::Escape, Modifiers::NONE);
        let mut a = main_app();
        settle(&mut a);
        type Open = fn(&mut crate::ui::App);
        type Shown = fn(&crate::ui::App) -> bool;
        let cases: [(&str, Open, Shown); 7] = [
            ("suppression", |a| a.actions.confirm_delete = Some((10, 2 << 22)), |a| a.actions.confirm_delete.is_some()),
            ("tableau de sons", |a| a.show_soundboard(10), |a| a.calls_ui.soundboard.is_some()),
            ("raccourcis", |a| a.open_shortcuts(), |a| a.nav.shortcuts_open),
            ("paramètres", |a| a.show_settings(crate::ui::settings::Page::Appearance), |a| a.params.open),
            ("sélecteur rapide", |a| a.open_switcher(), |a| a.nav.switcher.open),
            ("boîte de réception", |a| a.toggle_inbox(), |a| a.nav.inbox.open),
            ("épingles", |a| a.actions.pins_open = true, |a| a.actions.pins_open),
        ];
        let mut missing = Vec::new();
        for (name, open, shown) in cases {
            open(&mut a);
            let out = settle(&mut a);
            assert!(shown(&a), "{name} ouvert");
            missing.extend(unnamed(&out).into_iter().map(|what| format!("{name} : {what}")));
            // Le clavier entre dans la fenêtre (Tab), puis Échap la ferme.
            crate::ui::tests::frame(&mut a, vec![key(Key::Tab, Modifiers::NONE)]);
            assert!(a.ctx.memory(|m| m.focused()).is_some(), "{name} : Tab donne le clavier à un élément");
            for _ in 0..2 {
                if shown(&a) {
                    crate::ui::tests::frame(&mut a, vec![esc()]);
                }
            }
            assert!(!shown(&a), "{name} : Échap ferme");
        }
        assert_eq!(missing, Vec::<String>::new(), "éléments sans nom");
    }

    /// Ce que l'écran ne fait que dessiner est dit : salon ouvert, non-lus et
    /// mentions d'un salon et d'un serveur.
    #[test]
    fn rows_say_what_the_screen_only_draws() {
        use egui::accesskit::Toggled;
        let mut a = main_app();
        let mention = |id: u64, channel: u64, guild: u64| {
            let mut m = Message { channel_id: channel, guild_id: Some(guild), author_id: 3, content: "<@1>".into(), ..crate::ui::keys::tests::test_message(id << 22) };
            m.mentions = vec![(1, "Moi".into())];
            crate::state::Event::MessageCreate(m)
        };
        // Deux mentions dans #hors-sujet (serveur ouvert), une dans le serveur Beta.
        a.store.apply(mention(5, 11, 9));
        a.store.apply(mention(6, 11, 9));
        a.store.apply(mention(7, 20, 8));
        let out = settle(&mut a);
        let rows: Vec<(String, Option<Toggled>)> = exposed(&out).iter().filter(|(_, n)| n.role() == Role::Button).filter_map(|(_, n)| Some((n.label()?.to_string(), n.toggled()))).collect();
        let said = |name: &str| rows.iter().filter(|(l, _)| l == name || l.starts_with(&format!("{name},"))).cloned().collect::<Vec<_>>();
        assert_eq!(said("général"), vec![("général".to_string(), Some(Toggled::True))], "salon ouvert : dit ouvert, sans rien d'autre");
        assert_eq!(said("hors-sujet"), vec![("hors-sujet, non lu, 2 mentions".to_string(), Some(Toggled::False))]);
        // Un serveur dit le chiffre de sa pastille : la somme des mentions de ses salons.
        assert_eq!(said("Alpha"), vec![("Alpha, non lu, 2 mentions".to_string(), Some(Toggled::True))], "serveur ouvert : {rows:?}");
        assert_eq!(said("Beta"), vec![("Beta, non lu, 1 mention".to_string(), Some(Toggled::False))]);
    }

    /// Nom et rectangle de l'élément qui a le clavier, d'après l'arbre d'accessibilité.
    fn focused(out: &egui::FullOutput) -> Option<(String, egui::Rect)> {
        let u = out.platform_output.accesskit_update.as_ref()?;
        let (_, n) = u.nodes.iter().find(|(id, _)| *id == u.focus)?;
        let b = n.bounds()?;
        Some((n.label()?.to_string(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
    }

    /// Une touche, puis l'élément qui a le clavier à l'image suivante.
    fn press(a: &mut crate::ui::App, k: Key, mods: Modifiers) -> Option<(String, egui::Rect)> {
        crate::ui::tests::frame(a, vec![crate::ui::keys::tests::key(k, mods)]);
        focused(&crate::ui::tests::frame(a, Vec::new()))
    }

    const AREAS: [&str; 4] = ["Serveurs", "Salons et conversations", "Contenu principal", "Membres"];

    /// F6 passe d'une zone de la fenêtre à la suivante et Maj+F6 revient ; la
    /// zone désignée prend le clavier sous son nom, puis Tab entre dedans.
    #[test]
    fn f6_walks_the_areas_of_the_window() {
        let mut a = main_app();
        settle(&mut a);
        let order = |name: &str| AREAS.iter().position(|x| *x == name);
        let seq: Vec<String> = (0..8).map(|i| press(&mut a, Key::F6, Modifiers::NONE).map(|(l, _)| l).unwrap_or_else(|| panic!("F6 n° {i} : rien n'a le clavier"))).collect();
        let mut present: Vec<usize> = seq.iter().map(|l| order(l).unwrap_or_else(|| panic!("F6 donne le clavier à « {l} », qui n'est pas une zone : {seq:?}"))).collect();
        present.sort_unstable();
        present.dedup();
        assert!(present.len() >= 3 && present.starts_with(&[0, 1, 2]), "serveurs, salons et contenu au moins : {seq:?}");
        let after = |i: usize, step: usize| present[(present.iter().position(|x| *x == i).unwrap_or(0) + step) % present.len()];
        for pair in seq.windows(2) {
            let (from, to) = (order(&pair[0]).unwrap_or(0), order(&pair[1]).unwrap_or(0));
            assert_eq!(to, after(from, 1), "F6 suit l'ordre des zones : {seq:?}");
        }
        // Maj+F6 : la zone d'avant.
        let here = order(seq.last().map_or("", String::as_str)).unwrap_or(0);
        let back = press(&mut a, Key::F6, Modifiers::SHIFT).map(|(l, _)| l).unwrap_or_default();
        assert_eq!(order(&back), Some(after(here, present.len() - 1)), "Maj+F6 revient : {back}");
        // Jusqu'aux salons, puis Tab : le clavier passe à un élément de cette zone.
        let mut at = None;
        for _ in 0..4 {
            at = press(&mut a, Key::F6, Modifiers::NONE);
            if at.as_ref().is_some_and(|(l, _)| l == AREAS[1]) {
                break;
            }
        }
        let (label, area) = at.unwrap_or_else(|| panic!("zone des salons"));
        assert_eq!(label, AREAS[1]);
        let (inside, rect) = press(&mut a, Key::Tab, Modifiers::NONE).unwrap_or_else(|| panic!("Tab dans la zone"));
        assert!(inside != AREAS[1] && area.expand(1.0).contains_rect(rect), "Tab entre dans la zone : « {inside} » {rect:?} hors de {area:?}");
    }

    /// Sous une page plein écran, F6 ne donne le clavier à aucune zone cachée.
    #[test]
    fn f6_does_nothing_under_a_full_page() {
        let mut a = main_app();
        settle(&mut a);
        a.show_settings(crate::ui::settings::Page::Appearance);
        settle(&mut a);
        for _ in 0..4 {
            let at = press(&mut a, Key::F6, Modifiers::NONE);
            assert!(!at.as_ref().is_some_and(|(l, _)| AREAS.contains(&l.as_str())), "zone cachée atteinte : {at:?}");
        }
    }

    /// La touche Menu, comme Maj+F10, ouvre le menu de l'élément qui a le
    /// clavier, comme un clic droit ; le clavier entre dans le menu, et Échap
    /// le ferme en rendant le clavier à l'élément.
    #[test]
    fn the_menu_key_opens_the_menu_of_the_focused_element() {
        for (key, mods) in [(Key::Menu, Modifiers::NONE), (Key::F10, Modifiers::SHIFT)] {
            let mut a = main_app();
            settle(&mut a);
            // Le clavier sur le salon « hors-sujet » : F6 jusqu'aux salons, puis Tab.
            for _ in 0..4 {
                if press(&mut a, Key::F6, Modifiers::NONE).is_some_and(|(l, _)| l == AREAS[1]) {
                    break;
                }
            }
            let mut row = None;
            for _ in 0..40 {
                row = press(&mut a, Key::Tab, Modifiers::NONE);
                if row.as_ref().is_some_and(|(l, _)| l.starts_with("hors-sujet")) {
                    break;
                }
            }
            let (row, _) = row.filter(|(l, _)| l.starts_with("hors-sujet")).unwrap_or_else(|| panic!("le clavier n'atteint pas le salon"));
            let menu_items = |out: &egui::FullOutput| labels(out, Role::Button).into_iter().filter(|l| l == "Marquer comme lu").count();
            assert_eq!(menu_items(&settle(&mut a)), 0, "menu fermé au départ");
            crate::ui::tests::frame(&mut a, vec![crate::ui::keys::tests::key(key, mods)]);
            let mut out = crate::ui::tests::frame(&mut a, Vec::new());
            for _ in 0..3 {
                out = crate::ui::tests::frame(&mut a, Vec::new());
            }
            assert_eq!(menu_items(&out), 1, "{key:?} ouvre le menu du salon : {:?}", labels(&out, Role::Button));
            let (inside, _) = focused(&out).unwrap_or_else(|| panic!("le clavier est dans le menu"));
            assert!(inside != row, "le clavier est entré dans le menu, il est resté sur « {inside} »");
            // Échap : menu fermé, clavier rendu au salon.
            crate::ui::tests::frame(&mut a, vec![crate::ui::keys::tests::key(Key::Escape, Modifiers::NONE)]);
            let mut out = crate::ui::tests::frame(&mut a, Vec::new());
            for _ in 0..3 {
                out = crate::ui::tests::frame(&mut a, Vec::new());
            }
            assert_eq!(menu_items(&out), 0, "Échap ferme le menu");
            assert_eq!(focused(&out).map(|(l, _)| l), Some(row), "le clavier revient au salon");
        }
    }

    /// MP non lu du rail : le nom, puis le nombre de messages (1 et N, deux langues, nombre mis en forme).
    #[test]
    fn dm_rail_label_says_the_name_and_the_count() {
        assert_eq!(dm_rail_label(Lang::Fr, "Alice", 1), "Alice, 1 message non lu");
        assert_eq!(dm_rail_label(Lang::Fr, "Alice", 2), "Alice, 2 messages non lus");
        assert_eq!(dm_rail_label(Lang::En, "Alice", 1), "Alice, 1 unread message");
        assert_eq!(dm_rail_label(Lang::En, "Alice", 12), "Alice, 12 unread messages");
        assert_eq!(dm_rail_label(Lang::En, "Alice", 1234), format!("Alice, {} unread messages", crate::i18n::number(Lang::En, 1234)));
        assert_ne!(dm_rail_label(Lang::Fr, "Alice", 1234), "Alice, 1234 messages non lus", "le nombre passe par le formateur");
    }

    #[test]
    fn row_label_says_unread_mentions_and_mute() {
        let s = |unread, mentions, muted| RowState { unread, mentions, muted };
        assert_eq!(row_label(Lang::Fr, "général", RowState::default()), "général");
        assert_eq!(row_label(Lang::Fr, "général", s(true, 0, false)), "général, non lu");
        assert_eq!(row_label(Lang::Fr, "général", s(true, 1, false)), "général, non lu, 1 mention");
        assert_eq!(row_label(Lang::Fr, "général", s(false, 12, true)), "général, 12 mentions, muet");
        assert_eq!(row_label(Lang::En, "general", s(true, 3, true)), "general, unread, 3 mentions, muted");
    }

    /// Vue d'appel : tuiles et commandes nommées (personne, caméra, partage).
    #[test]
    fn call_view_is_named() {
        use crate::state::voice::{VoiceEvent, VoiceState};
        let mut a = main_app();
        let joined = |user_id: u64, self_video: bool| crate::state::Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id, state: Some(VoiceState { user_id, channel_id: 50, self_video, ..Default::default() }), session_id: None });
        a.store.voice_join_call(50);
        a.store.apply(joined(1, false));
        a.store.apply(joined(7, true));
        a.show_call(None, 50);
        let out = settle(&mut a);
        assert_eq!(unnamed(&out), Vec::<String>::new(), "vue d'appel : éléments sans nom");
        assert!(labels(&out, Role::Button).len() >= 3, "{:?}", labels(&out, Role::Button));
    }

    /// Vue d'appel : un clic sur l'avatar d'une personne ouvre son volume et
    /// « muet pour moi », sans mettre sa tuile en avant ; tout y est nommé.
    #[test]
    fn a_tile_avatar_opens_the_persons_volume() {
        use crate::i18n::table::voice::t as vt;
        use crate::state::voice::{VoiceEvent, VoiceState};
        let mut a = main_app();
        let joined = |user_id: u64| crate::state::Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id, state: Some(VoiceState { user_id, channel_id: 50, ..Default::default() }), session_id: None });
        a.store.voice_join_call(50);
        a.store.apply(joined(1));
        a.store.apply(joined(7));
        a.show_call(None, 50);
        let out = settle(&mut a);
        let (volume, mute) = (vt::USER_VOLUME.get(a.lang), vt::LOCAL_MUTE.get(a.lang));
        // Un seul avatar réglable : celui de l'autre personne, pas le mien.
        let spots: Vec<String> = labels(&out, Role::Button).into_iter().filter(|l| l.starts_with(volume)).collect();
        assert_eq!(spots.len(), 1, "{spots:?}");
        assert!(labels(&out, Role::Slider).is_empty(), "volet fermé au repos");
        crate::ui::tests::click(&mut a, &spots[0]);
        let out = settle(&mut a);
        assert_eq!(labels(&out, Role::Slider), vec![volume.to_string()], "curseur nommé");
        assert_eq!(unnamed(&out), Vec::<String>::new(), "volet de volume : éléments sans nom");
        assert_eq!(a.store.video.focus, None, "le clic sur l'avatar ne met pas la tuile en avant");
        crate::ui::tests::click(&mut a, mute);
        assert!(a.local.prefs.voice.user(7).muted, "« muet pour moi » enregistré");
    }

    /// Le contour du clavier n'apparaît qu'en navigation au clavier, aux
    /// couleurs du jeton `focus`.
    #[test]
    fn focus_ring_follows_keyboard_and_theme() {
        use crate::ui::keys::tests::key;
        let mut a = main_app();
        settle(&mut a);
        let (focus, width) = (a.theme.colors.focus, a.theme.shapes.focus);
        let ringed = |out: &egui::FullOutput| {
            out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == focus && r.stroke.width == width))
        };
        let out = crate::ui::tests::frame(&mut a, vec![key(Key::Tab, Modifiers::NONE)]);
        let _ = out;
        let out = crate::ui::tests::frame(&mut a, Vec::new());
        assert!(a.ctx.memory(|m| m.focused()).is_some());
        assert!(ringed(&out), "contour après Tab");
        let at = egui::pos2(500.0, 300.0);
        crate::ui::tests::frame(&mut a, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        let out = crate::ui::tests::frame(&mut a, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        assert!(!ringed(&out), "pas de contour à la souris");
    }

    #[test]
    fn message_label_reads_everything_but_spoilers() {
        use crate::state::markdown::{parse, Resolve, TimeStyle};
        struct R;
        impl Resolve for R {
            fn user(&self, _: u64) -> String {
                String::new()
            }
            fn role(&self, _: u64) -> (String, u32) {
                (String::new(), 0)
            }
            fn channel(&self, _: u64) -> String {
                String::new()
            }
            fn time(&self, _: i64, _: TimeStyle) -> Option<String> {
                None
            }
        }
        let doc = parse("salut ||secret|| toi", &R);
        let mut m = crate::state::model::Message { author: "Alice".into(), edited: true, ..crate::ui::keys::tests::test_message(1 << 22) };
        m.attachments.push(crate::state::model::Attachment { name: "photo.png".into(), ..Default::default() });
        m.meta.reactions.push(Reaction { emoji: Emoji::Unicode("👍".into()), normal: 2, burst: 1, me: false, me_burst: false, burst_colors: Vec::new() });
        let s = message_label(Lang::Fr, &m, &doc, 0, true);
        assert!(s.starts_with("Alice, "), "{s}");
        assert!(s.contains("salut [spoiler] toi") && !s.contains("secret"), "{s}");
        assert!(s.contains("(modifié)") && s.contains("Pièces jointes\u{a0}: photo.png") && s.contains("Réactions\u{a0}: 👍 3"), "{s}");
    }
}
