//! Tests de la carte de mon compte, et outils partagés avec ceux de
//! l'édition rapide (`profile_edit_tests.rs`) : application sans fenêtre ni
//! réseau, images dessinées en mémoire, clics simulés.

use super::*;
use crate::state::model::{Guild, Member, User};
use crate::state::people::UserInfo;
use crate::state::profiles::{ProfileState, ProfileText};
use crate::state::usersettings::proto::Msg;
use crate::state::usersettings::{AccountCmd, AccountEvent};
use crate::state::{Cmd, Event, Store};
use crate::i18n::Lang;

pub(in crate::ui) const ME: u64 = 1;
pub(in crate::ui) const GUILD: u64 = 9;
/// Panneau utilisateur fictif, en bas à gauche d'un écran de 1000 × 1600.
const PANEL: egui::Rect = egui::Rect { min: egui::pos2(72.0, 1548.0), max: egui::pos2(312.0, 1600.0) };

struct Offline;

impl super::super::Backend for Offline {
    fn set_wake(&mut self, _: super::super::Wake) {}
    fn connect(&mut self, _: crate::account::Token) {}
    fn disconnect(&mut self) {}
    fn is_connected(&self) -> bool {
        true
    }
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn send(&mut self, _: Vec<Cmd>) {}
}

/// Moi (« Moi Fictif », pseudo « Pseudo » sur le serveur affiché), réglages
/// synchronisés reçus (vides), profil complet connu.
pub(in crate::ui) fn app() -> App {
    let ctx = egui::Context::default();
    let mut store = Store::new();
    let mut guild = Guild::new(GUILD, "G".into(), Vec::new());
    guild.me = Some(Member { nick: Some("Pseudo".into()), ..Default::default() });
    store.apply(Event::Ready { me: User::new(ME, "moi.fictif".into()), guilds: vec![guild], dms: Vec::new() });
    store.guild = Some(GUILD);
    store.apply(Event::Account(AccountEvent::Proto { bytes: Some(Msg::default().encode()), partial: false }));
    {
        let mut people = store.people.lock();
        people.upsert_user(UserInfo {
            id: ME,
            username: "moi.fictif".into(),
            global_name: Some("Moi Fictif".into()),
            discriminator: None,
            avatar: crate::state::model::Avatar::default_for(ME),
            banner: None,
            accent: None,
            flags: None,
            bot: false,
            system: false,
            look: Default::default(),
        });
        people.upsert_member(GUILD, ME, crate::state::people::MemberInfo { nick: Some("Pseudo".into()), ..Default::default() });
        let full = crate::state::profiles::Profile {
            user: ProfileText { bio: Some("Bio du compte.".into()), pronouns: Some("iel".into()), theme: Some([0x112233, 0x445566]), ..Default::default() },
            guild: Some(ProfileText { bio: Some("Bio du serveur.".into()), ..Default::default() }),
            ..Default::default()
        };
        people.profiles_mut().set(ME, Some(GUILD), ProfileState::Ready(std::sync::Arc::new(full.clone())));
        people.profiles_mut().set(ME, None, ProfileState::Ready(std::sync::Arc::new(crate::state::profiles::Profile { guild: None, ..full })));
    }
    store.take_commands();
    let images = crate::images::Images::disabled(ctx.clone());
    let mut app = App::with_context(ctx, super::super::tests::offline_boot(Box::new(Offline), store, images));
    app.theme = Tokens::default();
    app.lang = Lang::Fr;
    app
}

fn walk(s: &egui::Shape, f: &mut impl FnMut(&egui::epaint::TextShape)) {
    match s {
        egui::Shape::Text(t) => f(t),
        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, f)),
        _ => {}
    }
}

/// Une image : la carte de mon compte et l'édition rapide ; rend les textes
/// peints et la position (centre) de chacun. `switch` : « Changer de compte » choisi.
pub(in crate::ui) fn frame_with(app: &mut App, events: Vec<egui::Event>, switch: &mut bool) -> Vec<(String, egui::Pos2)> {
    frame_at(app, events, switch, PANEL)
}

/// [`frame_with`], le panneau utilisateur étant en `panel`.
fn frame_at(app: &mut App, events: Vec<egui::Event>, switch: &mut bool, panel: egui::Rect) -> Vec<(String, egui::Pos2)> {
    let ctx = app.ctx.clone();
    // Le temps avance (une image, un dixième de seconde) : les fondus d'ouverture se terminent.
    let input = egui::RawInput { time: Some(ctx.cumulative_frame_nr() as f64 / 10.0), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        super::super::profile::install(ui.ctx(), &app.store.people);
        *switch |= app.account_card_ui(ui, panel);
        app.profile_editor_ui(ui);
        app.store.people.lock().end_frame();
    });
    out.textures_delta.clear();
    let mut texts = Vec::new();
    for c in &out.shapes {
        walk(&c.shape, &mut |t| texts.push((t.galley.job.text.clone(), t.pos + t.galley.mesh_bounds.center().to_vec2())));
    }
    texts
}

pub(in crate::ui) fn frame(app: &mut App, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
    frame_with(app, events, &mut false)
}

pub(in crate::ui) fn has(texts: &[(String, egui::Pos2)], want: &str) -> bool {
    texts.iter().any(|(t, _)| t.contains(want))
}

/// Clic sur le texte `want` (appui à une image, relâchement à la suivante) ;
/// vrai si « Changer de compte » en est sorti.
pub(in crate::ui) fn click(app: &mut App, want: &str) -> bool {
    // Un contenu qui vient de changer de taille est replacé à l'image suivante.
    frame(app, Vec::new());
    let texts = frame(app, Vec::new());
    let pos = texts.iter().find(|(t, _)| t == want).map(|(_, p)| *p).unwrap_or_else(|| panic!("« {want} » absent de {:?}", texts.iter().map(|(t, _)| t).collect::<Vec<_>>()));
    click_at(app, pos)
}

pub(in crate::ui) fn click_at(app: &mut App, pos: egui::Pos2) -> bool {
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let mut switch = false;
    frame_with(app, vec![egui::Event::PointerMoved(pos)], &mut switch);
    frame_with(app, vec![button(true)], &mut switch);
    frame_with(app, vec![button(false)], &mut switch);
    switch
}

pub(in crate::ui) fn escape() -> Vec<egui::Event> {
    vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]
}

/// Commandes du compte parties depuis la dernière lecture.
pub(in crate::ui) fn sent(app: &mut App) -> Vec<AccountCmd> {
    app.store
        .take_commands()
        .into_iter()
        .filter_map(|c| match c {
            Cmd::Account(a) => Some(a),
            _ => None,
        })
        .collect()
}

#[test]
fn card_shows_my_profile_and_its_actions() {
    let mut app = app();
    assert!(frame(&mut app, Vec::new()).is_empty(), "fermée : rien n'est dessiné");
    app.open_account_card();
    // Première image : mesure (rien n'est peint) ; la suivante montre la carte.
    frame(&mut app, Vec::new());
    let texts = frame(&mut app, Vec::new());
    // Pas de ligne de statut personnalisé : sa bulle d'invite tient sa place, au-dessus de l'en-tête.
    for want in ["Pseudo", "moi.fictif", "iel", "Bio du serveur.", "Modifier le profil", "Statut", "Définir un statut", "Changer de compte", "Copier l'identifiant"] {
        assert!(has(&texts, want), "« {want} » absent de {texts:?}");
    }
    // Des lignes de menu, plus de formulaire : ni titres de section, ni champ, ni boutons d'enregistrement.
    for gone in ["STATUT", "Effacer après", "Enregistrer", "Retirer le statut", "Quoi de neuf"] {
        assert!(!has(&texts, gone), "« {gone} » encore dans la carte : {texts:?}");
    }
    // Les statuts sont dans le sous-menu, avec leur description.
    assert!(!has(&texts, "Ne pas déranger"));
    click(&mut app, "Statut");
    frame(&mut app, Vec::new());
    let texts = frame(&mut app, Vec::new());
    for want in ["En ligne", "Inactif", "Ne pas déranger", "Invisible", "Vous ne recevrez pas de notifications sur le bureau"] {
        assert!(has(&texts, want), "« {want} » absent de {texts:?}");
    }
    // Anglais : mêmes actions, traduites.
    app.lang = Lang::En;
    let texts = frame(&mut app, Vec::new());
    for want in ["Edit Profile", "Set a status", "Do Not Disturb", "You will not receive desktop notifications", "Switch Accounts", "Copy user ID"] {
        assert!(has(&texts, want), "« {want} » absent de {texts:?}");
    }
}

#[test]
fn status_is_changed_from_its_submenu() {
    let mut app = app();
    app.open_account_card();
    frame(&mut app, Vec::new());
    assert!(sent(&mut app).is_empty(), "ouvrir la carte n'écrit rien");
    click(&mut app, "Statut");
    assert!(sent(&mut app).is_empty(), "ouvrir le sous-menu non plus");
    click(&mut app, "Ne pas déranger");
    let cmds = sent(&mut app);
    assert!(matches!(cmds.as_slice(), [AccountCmd::PatchProto { .. }]), "{cmds:?}");
    assert_eq!(app.own_status_code(), Some("dnd"), "optimiste");
    assert!(app.account_card_open(), "la carte reste ouverte");
    assert!(app.quick.sub.is_none(), "le sous-menu se referme sur le choix");
    // La ligne porte maintenant le statut choisi ; écriture en cours : un
    // deuxième statut n'est pas proposé (lignes du sous-menu inactives).
    click(&mut app, "Ne pas déranger");
    assert!(app.quick.sub.is_some(), "sous-menu rouvert par sa ligne");
    click(&mut app, "Invisible");
    assert!(sent(&mut app).is_empty());
}

#[test]
fn custom_status_is_set_in_its_window_and_cleared_from_the_card() {
    let mut app = app();
    app.open_account_card();
    frame(&mut app, Vec::new());
    frame(&mut app, Vec::new());
    // Sans statut : plus de ligne dans l'encart, une bulle d'invite à la place de la bulle.
    let texts = frame(&mut app, Vec::new());
    assert!(!has(&texts, "Définir un statut personnalisé"), "plus de ligne de statut dans la carte : {texts:?}");
    click(&mut app, "Définir un statut");
    assert!(!app.account_card_open() && app.custom_status_open(), "la fenêtre remplace la carte");
    frame(&mut app, Vec::new());
    let texts = frame(&mut app, Vec::new());
    for want in ["Définir un statut personnalisé", "Effacer après", "Annuler", "Enregistrer"] {
        assert!(has(&texts, want), "« {want} » absent de {texts:?}");
    }
    assert!(!has(&texts, "Retirer le statut"), "rien à retirer : {texts:?}");
    // Rien de saisi : « Enregistrer » est inactif.
    click(&mut app, "Enregistrer");
    assert!(sent(&mut app).is_empty() && app.custom_status_open());
    app.params.status.text = "  En pause ".into();
    app.params.status.emoji = "☕".into();
    app.params.status.expiry = 2;
    click(&mut app, "Enregistrer");
    assert!(!app.custom_status_open(), "enregistré : la fenêtre se ferme");
    let cmds = sent(&mut app);
    let [AccountCmd::PatchProto { id, .. }] = cmds.as_slice() else { panic!("{cmds:?}") };
    let saved = app.saved_custom_status().unwrap_or_default();
    assert_eq!((saved.text.as_str(), saved.emoji_name.as_str()), ("En pause", "☕"));
    assert!(saved.expires_at_ms > 0, "effacement dans une heure");
    // Ma présence montrée suit mes réglages.
    let mut p = None;
    app.own_presence_shown(&mut p);
    let custom = p.as_ref().and_then(Presence::custom).cloned().unwrap_or_else(|| panic!("{p:?}"));
    assert_eq!(custom.state.as_deref(), Some("En pause"));
    app.store.apply(Event::Account(AccountEvent::ProtoWritten { id: *id, result: Ok(crate::state::usersettings::ProtoReply { bytes: None, out_of_date: false }) }));
    // La carte montre le statut dans sa bulle ; au survol, un bouton l'efface d'un clic.
    app.open_account_card();
    frame(&mut app, Vec::new());
    frame(&mut app, Vec::new());
    let texts = frame(&mut app, Vec::new());
    assert!(has(&texts, "En pause"), "{texts:?}");
    let on_bubble = texts.iter().find(|(t, _)| t == "En pause").map(|(_, p)| *p).unwrap_or_else(|| panic!("bulle absente"));
    assert!(app.ctx.read_response(super::super::profile_parts::own_bubble_clear_id()).is_none(), "boutons cachés hors survol");
    frame_with(&mut app, vec![egui::Event::PointerMoved(on_bubble)], &mut false);
    frame(&mut app, Vec::new());
    let cross = app.ctx.read_response(super::super::profile_parts::own_bubble_clear_id()).map(|r| r.rect.center()).unwrap_or_else(|| panic!("bouton d'effacement absent"));
    click_at(&mut app, cross);
    assert!(matches!(sent(&mut app).as_slice(), [AccountCmd::PatchProto { .. }]));
    assert_eq!(app.saved_custom_status(), None);
    assert!(app.account_card_open() && !app.custom_status_open(), "le bouton n'ouvre pas la fenêtre");
}

/// « Annuler » ou Échap ferment la fenêtre sans rien écrire, et le brouillon
/// abandonné ne revient pas à l'ouverture suivante.
#[test]
fn cancelling_the_custom_status_window_writes_nothing() {
    let mut app = app();
    app.open_custom_status();
    frame(&mut app, Vec::new());
    frame(&mut app, Vec::new());
    app.params.status.text = "Brouillon".into();
    click(&mut app, "Annuler");
    assert!(!app.custom_status_open() && sent(&mut app).is_empty());
    app.open_custom_status();
    frame(&mut app, Vec::new());
    frame(&mut app, Vec::new());
    assert_eq!(app.params.status.text, "", "brouillon abandonné oublié");
    frame(&mut app, escape());
    assert!(!app.custom_status_open() && sent(&mut app).is_empty());
    // Fenêtre fermée au repos : rien ne tourne.
    for _ in 0..4 {
        frame(&mut app, Vec::new());
    }
    assert!(!app.ctx.has_requested_repaint());
}

#[test]
fn edit_switch_and_copy() {
    let mut app = app();
    app.open_account_card();
    frame(&mut app, Vec::new());
    // « Changer de compte » ouvre son sous-menu ; « Gérer les comptes » demande le sélecteur.
    assert!(!click(&mut app, "Changer de compte"));
    assert!(app.account_card_open());
    assert!(click(&mut app, "Gérer les comptes"), "le sélecteur de compte est demandé");
    assert!(!app.account_card_open());

    app.open_account_card();
    frame(&mut app, Vec::new());
    assert!(!click(&mut app, "Modifier le profil"));
    assert!(!app.account_card_open() && app.profile_editor_open(), "l'édition rapide remplace la carte");
    app.quick.editor = None;

    app.open_account_card();
    frame(&mut app, Vec::new());
    click(&mut app, "Copier l'identifiant");
    assert!(app.toast.is_some() && app.account_card_open());
}

#[test]
fn escape_or_a_click_outside_closes_the_card() {
    let mut app = app();
    app.open_account_card();
    frame(&mut app, Vec::new());
    frame(&mut app, escape());
    assert!(!app.account_card_open());
    // Sous-menu ouvert : Échap le ferme d'abord, la carte ensuite.
    app.open_account_card();
    frame(&mut app, Vec::new());
    click(&mut app, "Statut");
    assert!(app.quick.sub.is_some());
    frame(&mut app, escape());
    assert!(app.quick.sub.is_none() && app.account_card_open());
    frame(&mut app, escape());
    assert!(!app.account_card_open());
    app.open_account_card();
    frame(&mut app, Vec::new());
    click_at(&mut app, egui::pos2(900.0, 100.0));
    assert!(!app.account_card_open());
    // Rien ne tourne au repos : aucune image n'est redemandée.
    app.open_account_card();
    for _ in 0..4 {
        frame(&mut app, Vec::new());
    }
    assert!(!app.ctx.has_requested_repaint(), "carte ouverte au repos");
    // Sous-menu ouvert au repos (pointeur sur sa ligne) : rien non plus.
    click(&mut app, "Statut");
    for _ in 0..12 {
        frame(&mut app, Vec::new());
    }
    assert!(app.quick.sub.is_some());
    assert!(!app.ctx.has_requested_repaint(), "sous-menu ouvert au repos");
}

/// Le sous-menu part à droite de la carte ; sans place à droite, à gauche :
/// il reste entier dans la fenêtre, sans recouvrir la carte.
#[test]
fn submenu_stays_inside_the_window() {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1600.0));
    for panel_left in [72.0, 700.0] {
        let mut app = app();
        let panel = egui::Rect::from_min_max(egui::pos2(panel_left, 1548.0), egui::pos2(panel_left + 240.0, 1600.0));
        app.open_status_submenu();
        for _ in 0..4 {
            frame_at(&mut app, Vec::new(), &mut false, panel);
        }
        let rect = app.ctx.memory(|m| m.area_rect(sub_id(SubKind::Status))).unwrap_or_else(|| panic!("sous-menu absent"));
        assert!(screen.contains_rect(rect), "{rect:?} hors de {screen:?}");
        let card = app.ctx.memory(|m| m.area_rect(Id::unique("ferrocord.mon-compte"))).unwrap_or_else(|| panic!("carte absente"));
        // Calqués : le sous-menu chevauche la carte de 12 (valeur relevée sur le client), contour de la carte en plus.
        let overlap = rect.intersect(card);
        assert!(overlap.width() <= 13.5 || overlap.height() <= 0.0, "le sous-menu {rect:?} recouvre la carte {card:?} de plus de 12");
    }
}

fn over(bg: Color32, top: Color32) -> Color32 {
    let a = f32::from(top.a()) / 255.0;
    let f = |b: u8, t: u8| (f32::from(t) + f32::from(b) * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(bg.r(), top.r()), f(bg.g(), top.g()), f(bg.b(), top.b()))
}

/// Lignes de la carte lisibles sur le fond de leur bloc, au repos et
/// survolées : dans chaque préréglage, et sur un profil à thème foncé, clair
/// ou vif (en haut comme en bas du dégradé).
#[test]
fn rows_are_readable_on_every_card_background() {
    use crate::theme::{contrast_ratio, Preset, MIN_TEXT};
    // `bg` : le fond de la carte ; `themed` : profil à thème. L'encart est celui que la carte pose
    // vraiment (surface la plus haute du client, ou teinte translucide), le survol est composé dessus.
    let check = |what: &str, t: &Tokens, bg: Color32, themed: bool| {
        let block_over = if t.calque() && !themed { over(bg, t.highest_fill(block_fill(t))) } else { over(bg, block_fill(t)) };
        // Dans Clair, l'encart est blanc sur blanc : c'est son filet qui le détache.
        let outlined = t.calque() && !themed && t.exact() && t.is_light();
        assert!(block_over != bg || outlined, "{what} : le bloc ne se détache pas du fond");
        let (_, ink, _) = menu::line_colors(t, false, true, themed);
        assert!(contrast_ratio(ink, block_over) >= MIN_TEXT, "{what} : {:.2}", contrast_ratio(ink, block_over));
        let (fill, ink, _) = menu::line_colors(t, true, true, themed);
        let hovered = over(block_over, fill);
        assert!(contrast_ratio(ink, hovered) >= MIN_TEXT, "{what}, survol : {:.2}", contrast_ratio(ink, hovered));
    };
    for p in Preset::ALL {
        let t = p.tokens();
        check(p.key(), &t, t.profile_fill(), false);
        for pair in [[0x5b2a86, 0x2d1b4e], [0xf6e7ff, 0xffd9ec], [0x112233, 0x445566], [0xffffff, 0x000000], [0xff7a00, 0x00c2ff], [0x808080, 0x808080]] {
            let th = super::super::cosmetics::Themed::new(&t, pair);
            for y in [0.0, 100_000.0] {
                check(&format!("{} thème {pair:06x?} y={y}", p.key()), &th.tokens, th.at(0.0, y), true);
            }
        }
    }
}

/// L'avatar de la carte de mon compte n'ouvre pas le profil complet : aucun
/// bouton « Voir le profil complet » dans l'arbre AccessKit.
#[test]
fn account_card_has_no_full_profile_button() {
    use eframe::egui::accesskit::Role;
    let mut app = app();
    app.ctx.enable_accesskit();
    app.open_account_card();
    frame(&mut app, Vec::new());
    let ctx = app.ctx.clone();
    let input = egui::RawInput { time: Some(ctx.cumulative_frame_nr() as f64 / 10.0), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1600.0))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        super::super::profile::install(ui.ctx(), &app.store.people);
        app.account_card_ui(ui, PANEL);
        app.store.people.lock().end_frame();
    });
    out.textures_delta.clear();
    let nodes = crate::ui::a11y::tests::nodes(&out);
    assert!(!nodes.is_empty(), "arbre AccessKit vide");
    let full = crate::i18n::table::profile::t::FULL_PROFILE.get(Lang::Fr);
    assert!(!nodes.iter().any(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.contains(full))), "bouton « {full} » sur la carte de mon compte");
}

#[test]
fn own_presence_follows_my_settings() {
    let mut app = app();
    let mut p = None;
    app.own_presence_shown(&mut p);
    assert_eq!(p, None, "statut inconnu : rien n'est inventé");
    app.store.account.write(Key::Status, SValue::Str("invisible".into())).unwrap_or_else(|e| panic!("{e:?}"));
    app.own_presence_shown(&mut p);
    assert_eq!(p.map(|p| p.status), Some(Status::Offline));
}

/// Place du sous-menu : calqués, il chevauche la carte de 12 et son haut est celui de la ligne ; ailleurs, à
/// `item_y` de la carte, remonté de la marge du cadre ; à gauche (même écart) si la place manque à droite.
#[test]
fn submenu_placement_follows_the_client() {
    use crate::theme::Preset;
    let anchor = egui::Rect::from_min_max(egui::pos2(100.0, 400.0), egui::pos2(400.0, 436.0));
    let sombre = Preset::Sombre.tokens();
    assert_eq!(submenu_place(&sombre, anchor, 250.0, 8.0, 1000.0), (Align2::LEFT_TOP, egui::pos2(388.0, 400.0)));
    assert_eq!(submenu_place(&sombre, anchor, 250.0, 8.0, 600.0), (Align2::RIGHT_TOP, egui::pos2(112.0, 400.0)));
    let rouille = Preset::Rouille.tokens();
    let gap = rouille.spacing.item_y;
    assert_eq!(submenu_place(&rouille, anchor, 250.0, 8.0, 1000.0), (Align2::LEFT_TOP, egui::pos2(400.0 + gap, 392.0)));
    assert_eq!(submenu_place(&rouille, anchor, 250.0, 8.0, 600.0), (Align2::RIGHT_TOP, egui::pos2(100.0 - gap, 392.0)));
}

/// Encart de lignes : calqués, 8 de marge, trois lignes de 32 et deux filets de 17 (8, 1, 8) font 146 de
/// haut ; deux lignes 8 + 32 + 17 + 32 + 8 ; ailleurs, pas de filet.
#[test]
fn block_height_follows_the_client() {
    use crate::theme::Preset;
    let ctx = egui::Context::default();
    let heights = |t: &Tokens, lines: usize| {
        let mut h = 0.0;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0))), ..Default::default() }, |ui| {
            ui.set_width(300.0);
            let frame = ui.scope(|ui| block(ui, t, false, |ui| {
                for i in 0..lines {
                    if i > 0 {
                        rule(ui, t);
                    }
                    menu::line(ui, t, Line { on_card: true, ..Line::new(Lead::Icon(Icon::Pencil), "Ligne") });
                }
            }));
            h = frame.response.rect.height();
        });
        out.textures_delta.clear();
        h
    };
    for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx] {
        let t = p.tokens();
        assert_eq!(heights(&t, 3), 146.0, "{}", p.key());
        assert_eq!(heights(&t, 2), 8.0 + 32.0 + 17.0 + 32.0 + 8.0, "{}", p.key());
    }
    // Clair : le filet de 1 autour de l'encart garde la même hauteur totale (marge de 7 + 1).
    assert_eq!(heights(&Preset::Clair.tokens(), 3), 146.0);
    // Hors calque : aucun filet entre les lignes.
    let t = Preset::Rouille.tokens();
    assert_eq!(heights(&t, 3), heights(&t, 1) + 2.0 * menu::row_height(&t));
}

/// Ma bulle de statut est modifiable : sans statut, l'invitation est cliquable à la place de la bulle ;
/// les boutons de la bulle sont nommés pour les lecteurs d'écran.
#[test]
fn own_status_bubble_is_named_and_invites_without_status() {
    use eframe::egui::accesskit::Role;
    let mut app = app();
    app.ctx.enable_accesskit();
    app.open_account_card();
    frame(&mut app, Vec::new());
    let ctx = app.ctx.clone();
    let run = |app: &mut App| {
        let input = egui::RawInput { time: Some(ctx.cumulative_frame_nr() as f64 / 10.0), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            super::super::profile::install(ui.ctx(), &app.store.people);
            app.account_card_ui(ui, PANEL);
            app.store.people.lock().end_frame();
        });
        out.textures_delta.clear();
        crate::ui::a11y::tests::nodes(&out)
    };
    let names = |nodes: &[eframe::egui::accesskit::Node]| nodes.iter().filter(|n| n.role() == Role::Button).filter_map(|n| n.label().map(str::to_string)).collect::<Vec<_>>();
    let nodes = run(&mut app);
    assert!(names(&nodes).iter().any(|n| n == "Définir un statut personnalisé"), "invitation nommée : {:?}", names(&nodes));
    assert!(!names(&nodes).iter().any(|n| n == "Retirer le statut personnalisé"), "rien à effacer sans statut");
    // Avec un statut : la bulle porte « Modifier », et la barre du survol « Retirer ».
    app.open_custom_status();
    frame(&mut app, Vec::new());
    frame(&mut app, Vec::new());
    app.params.status.text = "En pause".into();
    app.params.status.emoji = "☕".into();
    click(&mut app, "Enregistrer");
    let cmds = sent(&mut app);
    let [AccountCmd::PatchProto { id, .. }] = cmds.as_slice() else { panic!("{cmds:?}") };
    app.store.apply(Event::Account(AccountEvent::ProtoWritten { id: *id, result: Ok(crate::state::usersettings::ProtoReply { bytes: None, out_of_date: false }) }));
    app.open_account_card();
    run(&mut app);
    let texts = frame(&mut app, Vec::new());
    let at = texts.iter().find(|(t, _)| t == "En pause").map(|(_, p)| *p).unwrap_or_else(|| panic!("bulle absente"));
    frame_with(&mut app, vec![egui::Event::PointerMoved(at)], &mut false);
    run(&mut app);
    let nodes = run(&mut app);
    let n = names(&nodes);
    assert!(n.iter().any(|n| n == "Modifier le statut personnalisé"), "{n:?}");
    assert!(n.iter().any(|n| n == "Retirer le statut personnalisé"), "{n:?}");
}

/// Le profil reçu est partagé : deux lectures à la suite pointent le même profil (un compteur, pas une
/// copie), et le même que celui de l'état gardé.
#[test]
fn shown_shares_the_profile_instead_of_copying_it() {
    let app = app();
    let (a, b) = (app.shown(ME, Some(GUILD)), app.shown(ME, Some(GUILD)));
    let (Some(pa), Some(pb)) = (&a.profile, &b.profile) else { panic!("profil absent") };
    assert!(std::sync::Arc::ptr_eq(pa, pb), "deux images : un seul profil en mémoire");
    let Some(ProfileState::Ready(state)) = &a.state else { panic!("état prêt") };
    assert!(std::sync::Arc::ptr_eq(pa, state), "l'état et le champ partagent le profil");
}

/// Échéance du statut dans la dernière écriture partie.
fn sent_expiry(cmds: &[AccountCmd]) -> u64 {
    let [AccountCmd::PatchProto { body, .. }] = cmds else { panic!("{cmds:?}") };
    crate::state::usersettings::schema::read_status_expiry(&Msg::decode(body).unwrap_or_else(|e| panic!("{e:?}")))
}

/// Survol du texte `want` (le pointeur y reste), sans clic.
fn hover(app: &mut App, want: &str) {
    frame(app, Vec::new());
    let texts = frame(app, Vec::new());
    let pos = texts.iter().find(|(t, _)| t == want).map(|(_, p)| *p).unwrap_or_else(|| panic!("« {want} » absent"));
    frame(app, vec![egui::Event::PointerMoved(pos)]);
    frame(app, Vec::new());
}

/// Lot L44 : Inactif, Ne pas déranger et Invisible ouvrent leurs durées au survol ; « En ligne » n'en a pas ;
/// choisir une durée écrit le statut avec son échéance (maintenant + durée), « Pour toujours » sans échéance.
#[test]
fn status_duration_is_written_with_the_status() {
    let mut app = app();
    app.open_account_card();
    frame(&mut app, Vec::new());
    click(&mut app, "Statut");
    let texts = frame(&mut app, Vec::new());
    assert!(!has(&texts, "Pendant 15\u{a0}minutes"), "durées fermées tant qu'aucune ligne n'est survolée");
    hover(&mut app, "En ligne");
    assert!(app.quick.dur.is_none(), "« En ligne » n'a pas de durée");
    hover(&mut app, "Ne pas déranger");
    let texts = frame(&mut app, Vec::new());
    for want in ["Pendant 15\u{a0}minutes", "Pendant 1\u{a0}heure", "Pendant 8\u{a0}heures", "Pendant 24\u{a0}heures", "Pendant 3\u{a0}jours", "Pour toujours"] {
        assert!(has(&texts, want), "« {want} » absent de {texts:?}");
    }
    assert!(sent(&mut app).is_empty(), "survoler n'écrit rien");
    let before = app.store.now();
    click(&mut app, "Pendant 1\u{a0}heure");
    let cmds = sent(&mut app);
    let at = i64::try_from(sent_expiry(&cmds)).unwrap_or(0);
    assert!((before + 3_600_000..=app.store.now() + 3_600_000).contains(&at), "échéance {at} pour {before}");
    assert_eq!(app.own_status_code(), Some("dnd"));
    assert!(app.quick.sub.is_none() && app.quick.dur.is_none(), "les sous-menus se referment sur le choix");
    // Écrit sans durée (réglages, palette, barre des tâches) : l'échéance d'un statut à durée disparaît.
    let mut app = self::app();
    let mut root = Msg::default();
    crate::state::usersettings::schema::write_status(&mut root, "dnd", u64::try_from(app.store.now() + 60_000).unwrap_or(1), Some(1)).unwrap_or_else(|e| panic!("{e:?}"));
    app.store.apply(Event::Account(AccountEvent::Proto { bytes: Some(root.encode()), partial: false }));
    assert_ne!(app.store.account.status_expires_at_ms(), 0);
    app.store.account.write(Key::Status, SValue::Str("invisible".into())).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(app.store.account.status_expires_at_ms(), 0);
    // Un clic sur la ligne d'un statut déjà choisi pour une durée le rend « pour toujours ».
    let mut app = self::app();
    let mut root = Msg::default();
    crate::state::usersettings::schema::write_status(&mut root, "dnd", u64::try_from(app.store.now() + 600_000).unwrap_or(1), Some(1)).unwrap_or_else(|e| panic!("{e:?}"));
    app.store.apply(Event::Account(AccountEvent::Proto { bytes: Some(root.encode()), partial: false }));
    app.store.take_commands();
    app.open_account_card();
    frame(&mut app, Vec::new());
    app.open_status_submenu();
    for _ in 0..5 {
        frame(&mut app, Vec::new());
    }
    let texts = frame(&mut app, Vec::new());
    let line = texts.iter().filter(|(t, _)| t == "Ne pas déranger").map(|(_, p)| *p).max_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or_else(|| panic!("{texts:?}"));
    click_at(&mut app, line);
    let cmds = sent(&mut app);
    assert_eq!(sent_expiry(&cmds), 0);
    assert_eq!(app.store.account.status_expires_at_ms(), 0);
    assert_eq!(app.own_status_code(), Some("dnd"));
}

/// L'échéance passée, le statut redevient « en ligne » (réglages lus à l'ouverture comprise) ; avant, le
/// réveil est demandé pour elle seule.
#[test]
fn expired_status_goes_back_online() {
    use crate::state::usersettings::schema::{top, write_status};
    let now = |app: &App| app.store.now();
    let mut app = app();
    let at = u64::try_from(now(&app) + 60_000).unwrap_or(0);
    let mut root = Msg::default();
    write_status(&mut root, "dnd", at, Some(1)).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(root.has(top::STATUS));
    app.store.apply(Event::Account(AccountEvent::Proto { bytes: Some(root.encode()), partial: false }));
    app.store.take_commands();
    assert_eq!(app.own_status_code(), Some("dnd"));
    let wait = app.store.status_expiry_tick().unwrap_or_else(|| panic!("échéance à attendre"));
    assert!((50_000..=60_000).contains(&wait), "{wait}");
    assert!(sent(&mut app).is_empty(), "avant l'échéance, rien n'est écrit");
    // Ferrocord rouvert après l'échéance.
    let mut root = Msg::default();
    write_status(&mut root, "dnd", u64::try_from(now(&app) - 1_000).unwrap_or(1), Some(1)).unwrap_or_else(|e| panic!("{e:?}"));
    app.store.apply(Event::Account(AccountEvent::Proto { bytes: Some(root.encode()), partial: false }));
    app.store.take_commands();
    assert_eq!(app.store.status_expiry_tick(), None);
    assert_eq!(app.own_status_code(), Some("online"));
    assert_eq!(app.store.account.status_expires_at_ms(), 0);
    let cmds = sent(&mut app);
    assert_eq!(sent_expiry(&cmds), 0);
    assert_eq!(app.store.status_expiry_tick(), None, "plus rien à écrire");
    assert!(sent(&mut app).is_empty());
}

/// Lot L44 : l'écriture du retour « en ligne » échoue, l'ancien statut revient : rien n'est renvoyé en boucle
/// (une seule requête), jusqu'à la relecture des réglages.
#[test]
fn a_failed_expiry_write_is_not_resent_in_a_loop() {
    use crate::state::usersettings::schema::write_status;
    let mut app = app();
    let at = u64::try_from(app.store.now() - 1_000).unwrap_or(1);
    let mut root = Msg::default();
    write_status(&mut root, "dnd", at, Some(1)).unwrap_or_else(|e| panic!("{e:?}"));
    let proto = |root: &Msg| Event::Account(AccountEvent::Proto { bytes: Some(root.encode()), partial: false });
    app.store.apply(proto(&root));
    app.store.take_commands();
    assert_eq!(app.store.status_expiry_tick(), None);
    let cmds = sent(&mut app);
    let [AccountCmd::PatchProto { id, .. }] = cmds.as_slice() else { panic!("{cmds:?}") };
    app.store.apply(Event::Account(AccountEvent::ProtoWritten { id: *id, result: Err(crate::state::Problem::Http(400)) }));
    for _ in 0..5 {
        let wait = app.store.status_expiry_tick().unwrap_or_else(|| panic!("réveil borné attendu"));
        assert!((1..=60_000).contains(&wait), "{wait}");
    }
    assert!(sent(&mut app).is_empty(), "pas de nouvelle écriture après l'échec");
    // Réglages relus : une nouvelle tentative est permise.
    app.store.apply(proto(&root));
    app.store.take_commands();
    assert_eq!(app.store.status_expiry_tick(), None);
    assert_eq!(sent(&mut app).len(), 1);
}

/// Lot L44 : dans les préréglages calqués, le sous-menu des statuts fait 300 de large, cadre compris (valeur
/// relevée sur le client) ; le sous-menu des durées en fait 188 et chevauche le premier de 5.
#[test]
fn status_menus_have_the_width_of_the_client() {
    let mut app = app();
    app.theme = crate::theme::Preset::Sombre.tokens();
    app.open_status_submenu();
    for _ in 0..4 {
        frame(&mut app, Vec::new());
    }
    let status = app.ctx.memory(|m| m.area_rect(sub_id(SubKind::Status))).unwrap_or_else(|| panic!("sous-menu absent"));
    let card = app.ctx.memory(|m| m.area_rect(Id::unique("ferrocord.mon-compte"))).unwrap_or(egui::Rect::NOTHING);
    assert!((status.width() - 300.0).abs() <= 1.0, "{status:?} carte {card:?} {}", app.theme.layout.profile_width);
    hover(&mut app, "Inactif");
    frame(&mut app, Vec::new());
    let durations = app.ctx.memory(|m| m.area_rect(Id::unique("ferrocord.mon-compte.durees"))).unwrap_or_else(|| panic!("durées absentes"));
    assert!((durations.width() - 188.0).abs() <= 1.0, "{durations:?}");
    assert!((status.right() - durations.left() - 5.0).abs() <= 1.0, "{status:?} {durations:?}");
}
