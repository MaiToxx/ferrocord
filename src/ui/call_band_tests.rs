//! Tests du bandeau d'appel d'un MP (`call_band.rs`) sur une application sans
//! fenêtre ni réseau : la conversation reste à l'écran pendant l'appel, la
//! sonnerie montre ses points d'attente et ses boutons, la vidéo agrandit le
//! bandeau.

use super::super::tests::{click, find, frame, offline_boot};
use super::*;
use crate::i18n::Lang;
use crate::state::calls::{Call, CallEvent};
use crate::state::model::{Avatar, Dm, Message, User};
use crate::state::voice::{VoiceEvent, VoiceState};
use crate::state::Event;

const MP: u64 = 50;
const ALICE: u64 = 7;

struct Quiet;

/// Garde les commandes envoyées à la passerelle, pour les relire.
struct Spy(std::sync::Arc<std::sync::Mutex<Vec<crate::state::Cmd>>>);

impl super::super::Backend for Spy {
    fn set_wake(&mut self, _: crate::net::Wake) {}
    fn connect(&mut self, _: crate::account::Token) {}
    fn disconnect(&mut self) {}
    fn is_connected(&self) -> bool {
        true
    }
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn send(&mut self, cmds: Vec<crate::state::Cmd>) {
        self.0.lock().unwrap().extend(cmds);
    }
}

impl super::super::Backend for Quiet {
    fn set_wake(&mut self, _: crate::net::Wake) {}
    fn connect(&mut self, _: crate::account::Token) {}
    fn disconnect(&mut self) {}
    fn is_connected(&self) -> bool {
        true
    }
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
    fn send(&mut self, _: Vec<crate::state::Cmd>) {}
}

/// MP avec Alice ouvert, un message dans l'historique.
fn app_in_dm() -> App {
    app_in_dm_with(Box::new(Quiet))
}

fn app_in_dm_with(backend: Box<dyn super::super::Backend>) -> App {
    let ctx = egui::Context::default();
    let mut store = Store::new();
    let dm = Dm { id: MP, name: "Alice".into(), last_message: 0, avatar: Avatar::default_for(ALICE), recipients: vec![(ALICE, "Alice".into())] };
    store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![], dms: vec![dm] });
    store.select_dms();
    store.select_channel(MP);
    let said = Message { channel_id: MP, author_id: ALICE, author: "Alice".into(), content: "Bonjour du MP".into(), ..crate::ui::keys::tests::test_message(1 << 22) };
    store.apply(Event::History { channel_id: MP, before: None, messages: vec![said] });
    let images = crate::images::Images::disabled(ctx.clone());
    let mut app = App::with_context(ctx, offline_boot(backend, store, images));
    app.lang = Lang::Fr;
    app
}

fn state(user_id: u64) -> VoiceState {
    VoiceState { user_id, channel_id: MP, ..Default::default() }
}

fn call(ringing: Vec<u64>, states: Vec<VoiceState>) -> Event {
    Event::Calls(CallEvent::Upsert { call: Call { channel_id: MP, message_id: Some(1 << 30), ringing, ..Default::default() }, voice_states: Some(states) })
}

fn settle(app: &mut App) -> egui::FullOutput {
    for _ in 0..3 {
        frame(app, Vec::new());
    }
    frame(app, Vec::new())
}

fn count(out: &egui::FullOutput, label: &str) -> usize {
    out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter()).filter(|(_, n)| n.label().is_some_and(|l| l.contains(label))).count()
}

/// Délai avant le prochain redessin demandé.
fn idle(out: &egui::FullOutput) -> std::time::Duration {
    out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX)
}

fn must(out: &egui::FullOutput, label: &str) -> Rect {
    find(out, label).unwrap_or_else(|| panic!("« {label} » introuvable"))
}

/// Appel en cours dans un MP : la conversation reste là (en-tête, message,
/// saisie), l'appel est un bandeau au-dessus avec ses commandes.
#[test]
fn a_dm_call_keeps_the_conversation_on_screen() {
    let fr = Lang::Fr;
    let mut app = app_in_dm();
    let out = settle(&mut app);
    assert!(find(&out, "Raccrocher").is_none() && find(&out, tx::MORE.get(fr)).is_none(), "pas d'appel : pas de bandeau");
    app.store.voice_join_call(MP);
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
    let out = settle(&mut app);
    let hang = must(&out, "Raccrocher");
    let said = must(&out, "Bonjour du MP");
    let composer = must(&out, &crate::i18n::f::message_dm(fr, "Alice"));
    assert!(hang.bottom() < said.top() && said.bottom() <= composer.top() + 1.0, "bandeau, messages, saisie : {hang:?} {said:?} {composer:?}");
    // Personne ne sonne, personne ne change d'état : rien ne se redessine.
    // (La barre de défilement finit d'abord d'apparaître : une fraction de seconde.)
    let mut out = frame(&mut app, Vec::new());
    for _ in 0..100 {
        if idle(&out) >= std::time::Duration::from_secs(1) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        out = frame(&mut app, Vec::new());
    }
    assert!(idle(&out) >= std::time::Duration::from_secs(1), "redessin au repos pendant l'appel : {:?} {:?}", idle(&out), app.ctx.repaint_causes());
    // En-tête normal du MP : pas de bouton « Discussion », pas de « Revenir à l'appel ».
    assert!(find(&out, xt::SHOW_CHAT.get(fr)).is_none() && find(&out, xt::SHOW_CALL.get(fr)).is_none());
    // Commandes : options de la caméra, « … », sur la ligne de « Raccrocher », dans la fenêtre.
    for want in [tx::CAMERA_MENU.get(fr), tx::MORE.get(fr)] {
        let r = must(&out, want);
        assert!(r.left() >= 0.0 && r.right() <= hang.left() && (r.center().y - hang.center().y).abs() < 1.0, "{want} : {r:?}");
    }
    // Plein cadre et retour.
    app.calls_ui.band.wide = Some(MP);
    let out = settle(&mut app);
    assert!(find(&out, "Bonjour du MP").is_none(), "plein cadre : la vue d'appel remplace la conversation");
    click(&mut app, xt::SHRINK.get(fr));
    let out = settle(&mut app);
    assert!(app.calls_ui.band.wide.is_none() && find(&out, "Bonjour du MP").is_some());
    click(&mut app, "Raccrocher");
    assert!(app.store.voice.me.is_none(), "« Raccrocher » quitte l'appel");
}

/// Sonnerie : celui qui n'a pas décroché a ses points d'attente ; un appel
/// entrant se décroche ou se refuse dans le bandeau, sans doublon de la
/// fenêtre d'appel entrant, qui reste quand le MP n'est pas affiché.
#[test]
fn ringing_shows_waiting_dots_and_answer_buttons() {
    let fr = Lang::Fr;
    let mut app = app_in_dm();
    app.store.apply(call(vec![1], vec![state(ALICE)]));
    let out = settle(&mut app);
    let (accept, decline) = (tx::ACCEPT.get(fr), tx::DECLINE.get(fr));
    assert_eq!((count(&out, accept), count(&out, decline)), (1, 1), "un seul jeu de boutons, dans le bandeau");
    must(&out, "Moi, sonnerie…");
    must(&out, "Bonjour du MP");
    let people = band_people(&app.store, MP);
    assert_eq!(people.iter().map(|p| (p.id, p.ringing)).collect::<Vec<_>>(), [(ALICE, false), (1, true)]);
    // MP fermé : la fenêtre d'appel entrant prend le relais.
    app.store.channel = None;
    let out = settle(&mut app);
    assert_eq!(count(&out, accept), 1, "fenêtre d'appel entrant hors du MP");
    app.store.select_channel(MP);
    settle(&mut app);
    click(&mut app, accept);
    assert_eq!(app.store.voice.me, Some(MyVoice { guild_id: None, channel_id: MP }), "« Accepter » rejoint l'appel");
    let out = settle(&mut app);
    assert!(find(&out, "Raccrocher").is_some() && count(&out, accept) == 0);
    // Appel sortant : le correspondant sonne.
    app.store.apply(call(vec![ALICE], vec![state(1)]));
    let out = settle(&mut app);
    assert_eq!(count(&out, "sonnerie…"), 1, "Alice n'a pas encore décroché");
    assert!(idle(&out) < std::time::Duration::from_secs(1), "les points d'attente battent pendant la sonnerie");
    // Les points ne battent que pendant la sonnerie.
    app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ALICE, state: Some(state(ALICE)), session_id: None }));
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
    let out = settle(&mut app);
    assert_eq!(count(&out, "sonnerie…"), 0);
}

/// Clic sur l'avatar d'une personne de l'appel : son volume et « muet pour
/// moi » (demande de l'utilisateur, 0.1.51 ; jusque-là, au clic droit seulement).
#[test]
fn clicking_an_avatar_opens_that_persons_volume() {
    use crate::i18n::table::voice::t as vt;
    let fr = Lang::Fr;
    let mut app = app_in_dm();
    app.store.voice_join_call(MP);
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
    let out = settle(&mut app);
    let (volume, mute) = (vt::USER_VOLUME.get(fr), vt::LOCAL_MUTE.get(fr));
    assert_eq!((count(&out, volume), count(&out, mute)), (0, 0), "volet fermé au repos");
    let said = must(&out, "Bonjour du MP");
    // Avatars du bandeau : les grands carrés au-dessus des messages. Le mien
    // est une image ; celui d'une autre personne, un bouton.
    let avatar = |role: egui::accesskit::Role| {
        out.platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| u.nodes.iter())
            .filter(|(_, n)| n.role() == role)
            .filter_map(|(_, n)| n.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
            .find(|r| (r.width() - r.height()).abs() < 1.0 && r.width() >= 64.0 && r.bottom() < said.top())
            .unwrap_or_else(|| panic!("avatar ({role:?}) introuvable dans le bandeau"))
            .center()
    };
    let click_at = |app: &mut App, at: egui::Pos2| {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(app, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(app, vec![button(false)]);
        frame(app, Vec::new());
    };
    // Mon propre avatar n'ouvre rien : je ne règle pas ma voix.
    click_at(&mut app, avatar(egui::accesskit::Role::Image));
    assert_eq!(count(&settle(&mut app), mute), 0);
    click_at(&mut app, avatar(egui::accesskit::Role::Button));
    let out = settle(&mut app);
    assert!(count(&out, volume) >= 1 && count(&out, mute) == 1, "volume et « muet pour moi » d'Alice");
    click(&mut app, mute);
    assert!(app.local.prefs.voice.user(ALICE).muted, "« muet pour moi » enregistré");
    // Un geste dans le volet ne le ferme pas ; un clic ailleurs, si.
    assert_eq!(count(&settle(&mut app), mute), 1);
    click(&mut app, &crate::i18n::f::message_dm(fr, "Alice"));
    assert_eq!(count(&settle(&mut app), mute), 0);
}

/// Caméra d'un participant : le bandeau s'agrandit, la conversation reste dessous.
#[test]
fn video_makes_the_band_taller() {
    let mut app = app_in_dm();
    app.store.voice_join_call(MP);
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
    let out = settle(&mut app);
    let before = must(&out, "Raccrocher");
    app.store.apply(call(Vec::new(), vec![state(1), VoiceState { self_video: true, ..state(ALICE) }]));
    assert!(app.call_has_video(MP));
    let out = settle(&mut app);
    let after = must(&out, "Raccrocher");
    assert!(after.top() > before.top() + 60.0, "bandeau agrandi : {before:?} puis {after:?}");
    let said = must(&out, "Bonjour du MP");
    assert!(said.top() > after.bottom());
    assert!(app.store.video.sink.is_visible(&crate::state::video::Tile::Camera(ALICE)), "la tuile vidéo d'Alice est montrée");
    assert_eq!(app.call_band_height(), None, "hauteur par défaut tant qu'on ne tire pas la bordure");
}

/// Groupe de trois : un présent, un qui sonne, un absent. Chacun est montré
/// avec son état, et « arrêter » ou « faire sonner » ne vise que la personne choisie.
#[test]
fn group_band_shows_present_ringing_and_absent_people() {
    use crate::state::calls::CallCmd;
    use crate::state::Cmd;
    const BOB: u64 = 8;
    const CAROL: u64 = 9;
    let mut store = Store::new();
    let dm = Dm { id: MP, name: "Groupe".into(), last_message: 0, avatar: Avatar::default_for(ALICE), recipients: vec![(ALICE, "Alice".into()), (BOB, "Bob".into()), (CAROL, "Carol".into())] };
    store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![], dms: vec![dm] });
    store.voice_join_call(MP);
    store.apply(call(vec![BOB], vec![state(1), state(ALICE)]));
    store.take_commands();
    let people = band_people(&store, MP);
    assert_eq!(people.iter().map(|p| (p.id, p.ringing, p.absent)).collect::<Vec<_>>(), [(1, false, false), (ALICE, false, false), (BOB, true, false), (CAROL, false, true)]);
    // Arrêter la sonnerie de Bob : lui seul ; Carol ne sonne pas, rien à arrêter.
    assert!(!store.stop_ringing_user(MP, CAROL));
    assert!(store.stop_ringing_user(MP, BOB));
    assert_eq!(store.take_commands().into_iter().filter(|c| matches!(c, Cmd::Calls(_))).collect::<Vec<_>>(), [Cmd::Calls(CallCmd::StopRinging { channel_id: MP, recipients: vec![BOB] })]);
    // Faire sonner Carol seule.
    store.apply(Event::Calls(CallEvent::Done { action: crate::state::calls::CallAction::StopRinging, key: MP }));
    assert!(store.ring(MP, Some(CAROL)));
    assert_eq!(store.take_commands().into_iter().filter(|c| matches!(c, Cmd::Calls(_))).collect::<Vec<_>>(), [Cmd::Calls(CallCmd::Ring { channel_id: MP, recipients: Some(vec![CAROL]) })]);
}

/// Centre du premier texte peint qui contient `text` (les étiquettes simples
/// n'ont pas de nœud d'accessibilité).
fn painted(out: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
    fn walk(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.job.text.contains(text) => Some(t.pos + t.galley.rect.center().to_vec2()),
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, text)),
            _ => None,
        }
    }
    out.shapes.iter().find_map(|c| walk(&c.shape, text))
}

/// Le panneau vocal dessine chaque étape de la connexion et sa latence en
/// menu graphique ; le bandeau d'un groupe, le menu de sonnerie d'une personne.
#[test]
fn the_voice_panel_and_the_ring_menu_are_drawn() {
    use crate::i18n::table::calls::f as cf;
    use crate::i18n::table::voice::{f as vf, t as vt};
    use crate::state::calls::CallCmd;
    use crate::state::voice::{ConnStep, E2ee, Secret, VoiceConnState};
    use crate::state::Cmd;
    const BOB: u64 = 8;
    const CAROL: u64 = 9;
    let fr = Lang::Fr;
    // Les noms ne sont pas connus des personnes : le bandeau écrit « utilisateur ».
    let unknown = crate::i18n::t::UNKNOWN_USER.get(fr);
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut app = app_in_dm_with(Box::new(Spy(sent.clone())));
    let dm = Dm { id: MP, name: "Groupe".into(), last_message: 0, avatar: Avatar::default_for(ALICE), recipients: vec![(ALICE, "Alice".into()), (BOB, "Bob".into()), (CAROL, "Carol".into())] };
    app.store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![], dms: vec![dm] });
    app.store.select_dms();
    app.store.select_channel(MP);
    app.store.voice_join_call(MP);
    // (a) Chaque étape : son libellé est à l'écran.
    let shows = |app: &mut App, text: &str| {
        let out = settle(app);
        assert!(painted(&out, text).is_some(), "« {text} » absent de l'écran");
    };
    app.store.voice.conn = VoiceConnState::Joining;
    shows(&mut app, vt::STEP_DISCORD.get(fr));
    app.store.voice.awaiting_server = true;
    shows(&mut app, vt::STEP_ASSIGN.get(fr));
    app.store.voice.awaiting_server = false;
    app.store.voice.conn = VoiceConnState::Connecting { endpoint: "v.example.invalid".into(), token: Secret::new("t".into()), session_id: "s".into() };
    app.store.voice.step = Some(ConnStep::Network(3));
    shows(&mut app, &vf::step_network(fr, 3));
    app.store.voice.conn = VoiceConnState::Connected { ping_ms: None };
    app.store.voice.step = Some(ConnStep::Devices);
    shows(&mut app, vt::STEP_DEVICES.get(fr));
    app.store.voice.step = None;
    app.store.apply(call(vec![BOB], vec![state(1)]));
    shows(&mut app, vt::RINGING_OTHERS.get(fr));
    app.store.apply(call(Vec::new(), vec![state(1)]));
    shows(&mut app, vt::ALONE.get(fr));
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
    app.store.voice.e2ee = E2ee::Pending;
    shows(&mut app, vt::STEP_E2EE.get(fr));
    app.store.voice.e2ee = E2ee::Off;
    shows(&mut app, vt::CONNECTED.get(fr));
    // (b) La latence : un clic ouvre la moyenne et la dernière mesure.
    for ms in [20, 40, 30] {
        app.store.apply(Event::Voice(VoiceEvent::Ping(ms)));
    }
    let label = vf::ping(fr, 30);
    shows(&mut app, &label);
    let at = painted(&settle(&mut app), &label).unwrap();
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut app, vec![egui::Event::PointerMoved(at), button(true)]);
    frame(&mut app, vec![button(false)]);
    let out = settle(&mut app);
    assert!(painted(&out, &vf::ping_average(fr, 30)).is_some() && painted(&out, &vf::ping_last(fr, 30)).is_some(), "moyenne et dernière mesure");
    click(&mut app, &crate::i18n::f::message_dm(fr, "Groupe"));
    // (c) Sonnerie par personne : cliquer sur l'avatar de Carol, absente, propose de la faire sonner.
    app.store.apply(call(Vec::new(), vec![state(1), state(ALICE), state(BOB)]));
    app.store.take_commands();
    sent.lock().unwrap().clear();
    let absent = cf::person_absent(fr, unknown);
    assert!(find(&settle(&mut app), &absent).is_some(), "avatar de la personne absente");
    click(&mut app, &absent);
    let out = settle(&mut app);
    let ring = cf::ring_user(fr, unknown);
    assert!(find(&out, &ring).is_some(), "menu « {ring} »");
    click(&mut app, &ring);
    let cmds: Vec<Cmd> = sent.lock().unwrap().drain(..).filter(|c| matches!(c, Cmd::Calls(_))).collect();
    assert_eq!(cmds, [Cmd::Calls(CallCmd::Ring { channel_id: MP, recipients: Some(vec![CAROL]) })]);
    // Hors de cet appel, rien n'est proposé : pas de menu au clic.
    app.store.voice_leave();
    app.store.take_commands();
    settle(&mut app);
    click(&mut app, &absent);
    assert!(find(&settle(&mut app), &ring).is_none(), "pas de menu hors de l'appel");
}

/// Plus petit aplat opaque qui contient `inside` et couvre la largeur de `wide` : le fond de la bande.
fn band_fill(out: &egui::FullOutput, inside: Rect, wide: Rect) -> Color32 {
    fn walk(shape: &egui::Shape, f: &mut dyn FnMut(&egui::epaint::RectShape)) {
        match shape {
            egui::Shape::Rect(r) => f(r),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, f)),
            _ => {}
        }
    }
    let mut best: Option<(f32, Color32)> = None;
    for clipped in &out.shapes {
        walk(&clipped.shape, &mut |r| {
            let area = r.rect.width() * r.rect.height();
            if r.fill.a() == 255 && r.rect.contains_rect(inside) && r.rect.x_range().contains(wide.left()) && r.rect.x_range().contains(wide.right()) && best.is_none_or(|(a, _)| area < a) {
                best = Some((area, r.fill));
            }
        });
    }
    best.expect("fond de la bande introuvable").1
}

/// Sans vidéo, la bande prend la surface haute du thème ; avec vidéo, elle reste noire (calqués).
#[test]
fn the_band_takes_the_theme_surface_without_video() {
    use crate::theme::Preset;
    let rgb = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
    for (preset, plain, video) in [(Preset::Sombre, rgb(0x242429), Color32::BLACK), (Preset::Clair, rgb(0xffffff), Color32::BLACK), (Preset::Rouille, rgb(0x1a1b1e), rgb(0x1a1b1e))] {
        let mut app = app_in_dm();
        app.set_theme(preset.tokens());
        app.store.voice_join_call(MP);
        app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
        let out = settle(&mut app);
        assert_eq!(band_fill(&out, must(&out, "Raccrocher"), must(&out, "Bonjour du MP")), plain, "{} sans vidéo", preset.key());
        app.store.apply(call(Vec::new(), vec![state(1), VoiceState { self_video: true, ..state(ALICE) }]));
        let out = settle(&mut app);
        assert_eq!(band_fill(&out, must(&out, "Raccrocher"), must(&out, "Bonjour du MP")), video, "{} avec vidéo", preset.key());
    }
}

/// Le bandeau ne peint plus rien avec `call_bg()` : tout passe par le fond de la bande.
#[test]
fn the_band_source_never_paints_with_call_bg() {
    let src = include_str!("call_band.rs");
    let code = src.split("mod tests {").next().unwrap();
    assert!(!code.contains("call_bg()"), "call_band.rs doit utiliser call_band_bg");
}

/// Formes peintes d'une image, à plat.
fn flat(out: &egui::FullOutput) -> Vec<egui::Shape> {
    fn walk(s: &egui::Shape, into: &mut Vec<egui::Shape>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
            other => into.push(other.clone()),
        }
    }
    let mut all = Vec::new();
    out.shapes.iter().for_each(|c| walk(&c.shape, &mut all));
    all
}

/// Filet sous le bandeau : Onyx seul en porte un parmi les calqués ; Rouille garde le contour d'avant.
#[test]
fn only_onyx_draws_a_rule_under_the_band() {
    use crate::theme::Preset;
    for preset in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille] {
        let mut app = app_in_dm();
        app.set_theme(preset.tokens());
        let rules = |out: &egui::FullOutput, color: Color32| {
            flat(out)
                .iter()
                .filter(|s| matches!(s, egui::Shape::LineSegment { points, stroke } if stroke.color == color && (points[0].y - points[1].y).abs() < 0.01 && (points[1].x - points[0].x) > 300.0))
                .count()
        };
        let want = app.theme.band_rule();
        let color = want.map_or(app.theme.colors.border, |s| s.color);
        // Sans appel : les filets de la conversation ; avec l'appel, le filet du bandeau en plus (ou rien).
        let before = rules(&settle(&mut app), color);
        app.store.voice_join_call(MP);
        app.store.apply(call(Vec::new(), vec![state(1), state(ALICE)]));
        let after = rules(&settle(&mut app), color);
        assert_eq!(after - before.min(after), usize::from(want.is_some()), "{} : filet du bandeau", preset.key());
        assert_eq!(want.is_some(), matches!(preset, Preset::Onyx | Preset::Rouille), "{}", preset.key());
    }
}

/// Pastille « micro coupé » : rouge du client à glyphe blanc dans les calqués, disque `bg3` ailleurs.
#[test]
fn the_muted_badge_is_red_in_traced_presets() {
    use crate::theme::{contrast_ratio, Preset, MIN_MUTED};
    for preset in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille] {
        let mut app = app_in_dm();
        app.set_theme(preset.tokens());
        app.store.voice_join_call(MP);
        app.store.apply(call(Vec::new(), vec![state(1), VoiceState { self_mute: true, ..state(ALICE) }]));
        let out = settle(&mut app);
        let red = flat(&out).iter().any(|s| matches!(s, egui::Shape::Circle(c) if c.fill == BADGE_RED));
        assert_eq!(red, app.theme.calque(), "{}", preset.key());
        let (disc, glyph) = state_badge(&app.theme);
        if app.theme.calque() {
            assert_eq!((disc, glyph), (BADGE_RED, app.theme.on_media()), "{}", preset.key());
            assert!(contrast_ratio(glyph, disc) >= MIN_MUTED, "{} glyphe sur pastille", preset.key());
        } else {
            assert_eq!((disc, glyph), (app.theme.colors.bg3, app.theme.colors.danger), "{}", preset.key());
        }
    }
}

/// Sonnerie : anneau de 3 qui pulse dans les calqués (l'interface se redessine au rythme des points) ; points ailleurs.
#[test]
fn ringing_pulses_a_ring_in_traced_presets_and_dots_elsewhere() {
    use crate::theme::Preset;
    for preset in [Preset::Sombre, Preset::Onyx, Preset::Rouille] {
        let mut app = app_in_dm();
        app.set_theme(preset.tokens());
        app.store.apply(call(vec![ALICE], vec![state(1)]));
        app.store.voice_join_call(MP);
        let out = settle(&mut app);
        let ring = flat(&out).iter().any(|s| match s {
            // L'anneau est un simple trait (fond transparent) : une pastille pleine bordée de 3 n'en est pas un.
            // Le rond d'une icône du panneau vocal (« Réagir ») n'est pas l'anneau d'un avatar.
            egui::Shape::Circle(c) => c.stroke.width == 3.0 && c.fill == egui::Color32::TRANSPARENT && c.radius > 14.0,
            egui::Shape::Rect(r) => r.stroke.width == 3.0 && r.fill == egui::Color32::TRANSPARENT,
            _ => false,
        });
        assert_eq!(ring, app.theme.calque(), "{}", preset.key());
        assert!(idle(&out) < std::time::Duration::from_secs(1), "{} : la sonnerie bat", preset.key());
    }
}

/// Salon vocal d'un serveur, Alice y a sa caméra ; discussion du salon ouverte.
fn app_in_voice_room() -> App {
    use crate::state::voice::{VoiceChannel, VoiceEvent};
    const G: u64 = 9;
    const VC: u64 = 60;
    let ctx = egui::Context::default();
    let mut store = Store::new();
    store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![crate::state::model::Guild::new(G, "Alpha".into(), Vec::new())], dms: vec![] });
    store.select_guild(G);
    store.apply(Event::Voice(VoiceEvent::ChannelUpsert(VoiceChannel { id: VC, guild_id: G, name: "salon".into(), stage: false, position: 0, parent: None, overwrites: Some(Vec::new()), user_limit: 0, bitrate: 0 })));
    for (user_id, self_video) in [(1, false), (ALICE, true)] {
        let st = VoiceState { user_id, channel_id: VC, guild_id: Some(G), self_video, ..Default::default() };
        store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id, state: Some(st), session_id: None }));
    }
    store.select_channel(VC);
    store.apply(Event::History { channel_id: VC, before: None, messages: Vec::new() });
    let images = crate::images::Images::disabled(ctx.clone());
    let mut app = App::with_context(ctx, offline_boot(Box::new(Quiet), store, images));
    app.lang = Lang::Fr;
    app.show_call_chat(Some(G), VC);
    app
}

/// Une image dans une fenêtre de `width` points de large.
fn frame_wide(app: &mut App, width: f32, events: Vec<egui::Event>) -> egui::FullOutput {
    let mut events = Some(events);
    crate::ui::tests::frame_with(app, |raw| {
        raw.screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 720.0)));
        raw.events = events.take().unwrap_or_default();
    })
}

fn settle_wide(app: &mut App, width: f32) -> egui::FullOutput {
    for _ in 0..4 {
        frame_wide(app, width, Vec::new());
    }
    frame_wide(app, width, Vec::new())
}

/// Discussion du salon vocal ouverte, fenêtre large : l'appel reste à gauche (ses tuiles restent
/// affichées, la caméra d'Alice reste demandée) et la saisie du salon est à droite ; fenêtre
/// étroite : la bande « Revenir à l'appel » remplace l'appel ; le bouton de l'en-tête referme la discussion.
#[test]
fn the_room_chat_opens_beside_the_call() {
    use crate::i18n::table::video::t as vt;
    use crate::state::video::Tile;
    let fr = Lang::Fr;
    let mut app = app_in_voice_room();
    let out = settle_wide(&mut app, 2000.0);
    let hint = crate::i18n::f::message_channel(fr, "salon");
    let composer = must(&out, &hint);
    let hide = must(&out, vt::HIDE_CHAT.get(fr));
    assert!(hide.right() < composer.left(), "l'appel à gauche, la saisie à droite : {hide:?} {composer:?}");
    assert!(find(&out, vt::SHOW_CALL.get(fr)).is_none(), "pas de bande : l'appel est là");
    let sink = app.video_sink();
    assert!(sink.is_visible(&Tile::Camera(ALICE)), "la tuile de la caméra reste affichée");
    assert_ne!(sink.wanted_quality(&Tile::Camera(ALICE)), (0, 0), "la vidéo continue d'être demandée");
    // Fenêtre étroite : la bande remplace l'appel.
    let out = settle_wide(&mut app, 700.0);
    assert!(find(&out, vt::SHOW_CALL.get(fr)).is_some() && find(&out, vt::HIDE_CHAT.get(fr)).is_none());
    assert!(find(&out, &hint).is_some());
    // Large de nouveau, puis « Masquer la discussion » : l'appel seul.
    let out = settle_wide(&mut app, 2000.0);
    let at = must(&out, vt::HIDE_CHAT.get(fr)).center();
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame_wide(&mut app, 2000.0, vec![egui::Event::PointerMoved(at), button(true)]);
    frame_wide(&mut app, 2000.0, vec![button(false)]);
    let out = settle_wide(&mut app, 2000.0);
    assert!(app.video_ui.chat_open.is_empty(), "discussion refermée");
    assert!(find(&out, &hint).is_none() && find(&out, vt::SHOW_CHAT.get(fr)).is_some());
}

/// Largeurs du partage de la zone : jamais en disposition mobile, jamais sous les minimales.
#[test]
fn the_split_needs_room_for_both_sides() {
    use crate::ui::video::{split_fits, split_range};
    assert!(!split_fits(2000.0, true), "mobile : bande");
    assert!(!split_fits(600.0, false) && split_fits(900.0, false));
    let (min, max) = split_range(900.0);
    assert!(min >= 360.0 && max >= min && 900.0 - max >= 340.0, "{min} {max}");
}
