//! Essais : les brouillons du serveur et des rôles retiennent la fenêtre, Échap
//! ferme d'abord une liste ouverte.

use super::super::keys::tests::{frame, key};
use super::*;
use crate::state::admin::guild::{GuildProfile, Load};
use crate::state::model::{Member, Role};
use crate::state::perms::Permissions;
use crate::state::Event;

const G: u64 = 9;

/// Application d'essai dont je gère le serveur et ses rôles.
fn app() -> App {
    let mut app = super::super::keys::tests::app();
    let mut g = app.store.guilds.iter().find(|g| g.id == G).cloned().unwrap_or_else(|| panic!("serveur"));
    g.owner_id = Some(2);
    g.roles = vec![Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: Permissions::MANAGE_GUILD | Permissions::MANAGE_ROLES, mentionable: false }];
    g.me = Some(Member { roles: Vec::new(), ..Default::default() });
    app.store.apply(Event::GuildCreate(g));
    app.ctx.enable_accesskit();
    app
}

/// Une image, avec l'arbre d'accessibilité pour retrouver les éléments par leur nom.
fn shown(app: &mut App) -> egui::FullOutput {
    let ctx = app.ctx.clone();
    app.logic_pass();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| app.ui_pass(ui));
    out.textures_delta.clear();
    out
}

/// Clic de la souris en `at`, puis deux images pour laisser l'effet se produire.
fn click_at(app: &mut App, at: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(app, vec![egui::Event::PointerMoved(at), button(true)]);
    frame(app, vec![button(false)]);
    frame(app, Vec::new());
}

/// Clic sur l'élément dont le nom contient `label`.
fn click_label(app: &mut App, label: &str) {
    shown(app);
    shown(app);
    let out = shown(app);
    let at = super::super::tests::find(&out, label).unwrap_or_else(|| panic!("« {label} » introuvable")).center();
    click_at(app, at);
}

fn esc() -> Vec<egui::Event> {
    vec![key(egui::Key::Escape, egui::Modifiers::NONE)]
}

fn profile() -> GuildProfile {
    GuildProfile { name: "Club".into(), ..Default::default() }
}

/// Fenêtre ouverte sur les rôles, profil chargé et nom du serveur changé.
fn with_overview_draft() -> (App, GuildProfile) {
    let mut app = app();
    app.open_guild_settings(G, Some(Page::Roles));
    frame(&mut app, Vec::new());
    let p = profile();
    app.store.guild_admin.profile = Some(Load::Ready(p.clone()));
    app.guild_settings.overview.type_name(&p, "Autre nom");
    (app, p)
}

/// Brouillon de la vue d'ensemble : Échap refuse, revient à sa page et avertit ;
/// « Réinitialiser » (le brouillon redevient intact) libère la fenêtre.
#[test]
fn overview_draft_holds_the_window_back() {
    let (mut app, p) = with_overview_draft();
    frame(&mut app, esc());
    let win = app.guild_settings.win.expect("la fenêtre reste ouverte");
    assert_eq!(win.page, Page::Overview, "retour à la page du brouillon");
    assert!(app.guild_settings.guard.warned && !app.guild_settings.nav_shown);
    assert!(app.guild_settings.overview.dirty(&p, false), "brouillon intact");
    app.guild_settings.overview.type_name(&p, "Club");
    frame(&mut app, Vec::new());
    assert!(!app.guild_settings.guard.warned, "plus de brouillon : plus d'avertissement");
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win, None);
}

/// Un enregistrement en vol ne retient rien ; une fermeture forcée ferme toujours.
#[test]
fn saving_and_forced_closes_never_hold() {
    let (mut app, _) = with_overview_draft();
    app.store.guild_admin.saving = true;
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win, None, "enregistrement en vol : on ferme");
    let (mut app, _) = with_overview_draft();
    app.close_guild_settings();
    assert_eq!(app.guild_settings.win, None, "fermeture forcée");
    // Droit perdu avec un brouillon sale : la fenêtre se ferme.
    let (mut app, p) = with_overview_draft();
    let mut g = app.store.guilds.iter().find(|g| g.id == G).cloned().unwrap_or_else(|| panic!("serveur"));
    g.roles = vec![Role { id: G, name: "@everyone".into(), color: 0, position: 0, permissions: Permissions(0), mentionable: false }];
    app.store.apply(Event::GuildCreate(g));
    app.guild_settings.overview.type_name(&p, "Autre nom");
    frame(&mut app, Vec::new());
    assert_eq!(app.guild_settings.win, None, "droit perdu");
}

/// Rôle modifié : Échap et le retour mobile refusent ; intact, ils ferment.
#[test]
fn role_draft_holds_the_window_back() {
    let mut app = app();
    app.open_guild_settings(G, Some(Page::Roles));
    frame(&mut app, Vec::new());
    roles::open_role_for_test(&mut app, G, true);
    frame(&mut app, esc());
    assert!(app.guild_settings.win.is_some_and(|w| w.page == Page::Roles), "la fenêtre reste sur les rôles");
    assert!(app.guild_settings.guard.warned);
    assert!(app.role_draft_dirty(G), "brouillon intact");
    // Retour mobile depuis la liste des pages : refusé, la page du brouillon revient.
    app.guild_settings.guard.clear();
    app.guild_settings.nav_shown = true;
    assert!(app.guild_settings_back());
    assert!(app.guild_settings.win.is_some() && !app.guild_settings.nav_shown && app.guild_settings.guard.warned);
    roles::open_role_for_test(&mut app, G, false);
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win, None);
}

/// Rôle modifié : un clic sur une autre page de la colonne est refusé, le brouillon reste.
#[test]
fn role_draft_holds_the_page_change_back() {
    let mut app = app();
    app.open_guild_settings(G, Some(Page::Roles));
    frame(&mut app, Vec::new());
    roles::open_role_for_test(&mut app, G, true);
    click_label(&mut app, Page::Overview.title().get(Lang::Fr));
    assert_eq!(app.guild_settings.win.map(|w| w.page), Some(Page::Roles), "la page ne change pas");
    assert!(app.role_draft_dirty(G), "brouillon intact");
    assert!(app.guild_settings.guard.warned);
}

/// « Retour » de l'éditeur de rôle : refusé avec un brouillon sale, le rôle reste ouvert.
#[test]
fn role_back_is_refused_with_a_dirty_draft() {
    let mut app = app();
    app.open_guild_settings(G, Some(Page::Roles));
    frame(&mut app, Vec::new());
    roles::open_role_for_test(&mut app, G, true);
    click_label(&mut app, crate::i18n::table::roles::t::BACK.get(Lang::Fr));
    assert_eq!(roles::open_role_of_test(&app), Some(G), "l'éditeur reste ouvert");
    assert!(app.role_draft_dirty(G) && app.guild_settings.guard.warned);
    // Brouillon intact : « Retour » ramène à la liste.
    app.guild_settings.guard.clear();
    roles::open_role_for_test(&mut app, G, false);
    click_label(&mut app, crate::i18n::table::roles::t::BACK.get(Lang::Fr));
    assert_eq!(roles::open_role_of_test(&app), None);
}

/// La croix de la fenêtre est refusée avec un brouillon sale, puis ferme sans brouillon.
#[test]
fn close_button_is_refused_with_a_dirty_draft() {
    let (mut app, _) = with_overview_draft();
    click_label(&mut app, crate::i18n::table::t::CLOSE_TIP.get(Lang::Fr));
    assert!(app.guild_settings.win.is_some(), "la fenêtre reste ouverte");
    assert!(app.guild_settings.guard.warned);
    app.guild_settings.overview.type_name(&profile(), "Club");
    click_label(&mut app, crate::i18n::table::t::CLOSE_TIP.get(Lang::Fr));
    assert_eq!(app.guild_settings.win, None);
}

/// Après un Échap refusé depuis les rôles, la barre de la vue d'ensemble est dessinée et amenée en vue
/// (le drapeau est consommé) ; une image seule en encodage retient aussi la fenêtre et a sa barre.
#[test]
fn refused_close_brings_the_bar_into_view() {
    let (mut app, _) = with_overview_draft();
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win.map(|w| w.page), Some(Page::Overview));
    assert!(!app.guild_settings.guard.reveal, "la barre dessinée a consommé la demande");
    // Brouillon fait seulement d'une image en encodage : pas de modification de champ, mais une barre.
    let (mut app, p) = with_overview_draft();
    app.guild_settings.overview.type_name(&p, "Club");
    app.guild_settings.overview.encode_for_test();
    assert_eq!(app.guild_draft_page(), Some(Page::Overview));
    frame(&mut app, esc());
    assert!(app.guild_settings.win.is_some() && app.guild_settings.guard.warned);
    assert!(!app.guild_settings.guard.reveal, "la barre est dessinée même sans champ modifié");
}

/// « Réinitialiser » libère aussi la fenêtre quand le brouillon n'est fait que d'une image en encodage.
#[test]
fn reset_drops_an_image_only_draft() {
    let (mut app, p) = with_overview_draft();
    app.guild_settings.overview.type_name(&p, &p.name);
    app.guild_settings.overview.encode_for_test();
    assert_eq!(app.guild_draft_page(), Some(Page::Overview));
    frame(&mut app, esc()); // refusé : retour à la vue d'ensemble, barre visible
    assert!(app.guild_settings.win.is_some());
    // Écran très haut : la barre, au bas d'une longue page, est cliquable sans défilement.
    let tall = |app: &mut App, events: Vec<egui::Event>| {
        let ctx = app.ctx.clone();
        app.logic_pass();
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 3000.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| app.ui_pass(ui));
        out.textures_delta.clear();
        out
    };
    tall(&mut app, Vec::new());
    tall(&mut app, Vec::new());
    let out = tall(&mut app, Vec::new());
    let at = super::super::tests::find(&out, crate::i18n::table::admin::t::RESET.get(Lang::Fr)).expect("« Réinitialiser » introuvable").center();
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    tall(&mut app, vec![egui::Event::PointerMoved(at), button(true)]);
    tall(&mut app, vec![button(false)]);
    tall(&mut app, Vec::new());
    assert_eq!(app.guild_draft_page(), None);
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win, None);
}

/// Une liste déroulante ouverte prend Échap : le premier la ferme, le second ferme la fenêtre
/// (paramètres du serveur et paramètres de l'utilisateur).
#[test]
fn escape_closes_an_open_list_first() {
    let mut app = app();
    app.open_guild_settings(G, Some(Page::Roles));
    frame(&mut app, Vec::new());
    egui::Popup::open_id(&app.ctx, egui::Id::unique("liste-d-essai"));
    frame(&mut app, esc());
    assert!(app.guild_settings.win.is_some(), "la liste ouverte prend Échap");
    egui::Popup::close_all(&app.ctx);
    frame(&mut app, esc());
    assert_eq!(app.guild_settings.win, None);

    let mut app = app_settings();
    egui::Popup::open_id(&app.ctx, egui::Id::unique("liste-d-essai"));
    frame(&mut app, esc());
    assert!(app.params.open, "la liste ouverte prend Échap");
    egui::Popup::close_all(&app.ctx);
    frame(&mut app, esc());
    assert!(!app.params.open);
}

fn app_settings() -> App {
    let mut app = super::super::keys::tests::app();
    app.show_settings(super::super::settings::Page::Appearance);
    frame(&mut app, Vec::new());
    app
}

/// Quelques images de suite (la mise en page se pose), la dernière rendue.
fn settled(app: &mut App) -> egui::FullOutput {
    let mut out = shown(app);
    for _ in 0..3 {
        out = shown(app);
    }
    out
}

/// Vue d'ensemble du serveur, nom modifié : « Enregistrer » est dans l'écran sans défilement, dans les
/// préréglages calqués (barre flottante) comme dans les autres (panneau du bas). Les calqués montrent
/// le texte et les deux boutons communs.
#[test]
fn overview_save_button_is_visible_without_scrolling() {
    use crate::theme::Preset;
    let find = super::super::tests::find;
    for preset in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille, Preset::Minuit] {
        let (mut app, _) = with_overview_draft();
        app.theme = preset.tokens();
        let win = app.guild_settings.win.expect("fenêtre");
        app.guild_settings.win = Some(GuildSettings { page: Page::Overview, ..win });
        let out = settled(&mut app);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let save = find(&out, crate::i18n::table::admin::t::SAVE.get(Lang::Fr)).unwrap_or_else(|| panic!("{} : « Enregistrer » introuvable", preset.key()));
        let reset = find(&out, crate::i18n::table::admin::t::RESET.get(Lang::Fr)).unwrap_or_else(|| panic!("{} : « Réinitialiser » introuvable", preset.key()));
        assert!(screen.contains_rect(save) && screen.contains_rect(reset), "{} : boutons hors de l'écran ({save:?})", preset.key());
        if app.theme.calque() {
            use super::super::settings::shell::{notice_save, notice_text};
            assert!(super::super::tests::find_text(&out, notice_text(Lang::Fr)).is_some(), "{} : texte commun de la barre introuvable", preset.key());
            assert!(find(&out, notice_save(Lang::Fr, false)).is_some(), "{} : « Enregistrer les modifications » introuvable", preset.key());
            assert!(save.bottom() <= 700.0 - 20.0 && reset.bottom() <= 700.0 - 20.0, "{} : barre flottante à 20 du bas", preset.key());
        }
    }
}

/// Hors calqués, le panneau du bas est décidé avant la page : profil chargé sans aucune saisie, ou
/// mis à jour par la passerelle, la première image n'a pas de barre « Réinitialiser » (le brouillon
/// suit le profil avant le panneau).
#[test]
fn overview_bar_is_not_shown_without_edits_on_the_first_frame() {
    use crate::theme::Preset;
    let reset = crate::i18n::table::admin::t::RESET.get(Lang::Fr);
    for preset in [Preset::Minuit, Preset::Rouille, Preset::Sombre] {
        let mut app = app();
        app.theme = preset.tokens();
        app.open_guild_settings(G, Some(Page::Overview));
        // Fenêtre posée (profil pas encore chargé), puis le profil arrive : première image avec lui.
        settled(&mut app);
        app.store.guild_admin.profile = Some(Load::Ready(profile()));
        assert!(!app.overview_bar_shown(), "{} : brouillon pas encore parti du profil, pas de barre", preset.key());
        let first = shown(&mut app);
        assert!(super::super::tests::find(&first, reset).is_none(), "{} : barre à tort à la première image", preset.key());
        settled(&mut app);
        // Mise à jour du profil par la passerelle : aucune modification de ma part.
        app.store.guild_admin.profile = Some(Load::Ready(GuildProfile { name: "Autre".into(), ..profile() }));
        assert!(!app.overview_bar_shown(), "{} : base différente du profil, pas de barre", preset.key());
        let next = shown(&mut app);
        assert!(super::super::tests::find(&next, reset).is_none(), "{} : barre à tort après une mise à jour", preset.key());
    }
}

/// Éditeur de rôle : le brouillon qui devient modifié ne fait pas bouger l'éditeur (la barre n'est plus
/// dans le flux, qui descendait d'environ 84), dans aucun préréglage ; la barre apparaît, visible.
#[test]
fn role_editor_does_not_move_when_the_draft_turns_dirty() {
    use crate::theme::Preset;
    let find = super::super::tests::find;
    let tab = crate::i18n::table::roles::t::TAB_PERMISSIONS.get(Lang::Fr);
    let note = crate::i18n::table::roles::t::P_ADMINISTRATOR.get(Lang::Fr);
    let reset = crate::i18n::table::roles::t::RESET.get(Lang::Fr);
    for preset in [Preset::Sombre, Preset::Clair, Preset::Rouille, Preset::Compact] {
        let mut app = app();
        app.theme = preset.tokens();
        app.open_guild_settings(G, Some(Page::Roles));
        frame(&mut app, Vec::new());
        roles::open_role_for_test(&mut app, G, false);
        let before = settled(&mut app);
        assert!(find(&before, reset).is_none(), "{} : pas de barre sans brouillon", preset.key());
        let (tab0, note0) = (find(&before, tab).expect("onglet"), find(&before, note).expect("note"));
        roles::open_role_for_test(&mut app, G, true);
        let after = settled(&mut app);
        assert_eq!(find(&after, tab), Some(tab0), "{} : l'onglet ne bouge pas", preset.key());
        assert_eq!(find(&after, note), Some(note0), "{} : un interrupteur ne bouge pas", preset.key());
        let bar = find(&after, reset).unwrap_or_else(|| panic!("{} : barre absente", preset.key()));
        if app.theme.calque() {
            use super::super::settings::shell::{notice_save, notice_text};
            assert!(super::super::tests::find_text(&after, notice_text(Lang::Fr)).is_some(), "{} : texte commun de la barre introuvable", preset.key());
            assert!(find(&after, notice_save(Lang::Fr, false)).is_some(), "{} : « Enregistrer les modifications » introuvable", preset.key());
        }
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0)).contains_rect(bar), "{} : barre hors de l'écran", preset.key());
    }
}
