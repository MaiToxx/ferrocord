use super::*;
use crate::video::play::{Info, Picture};
use std::cell::RefCell;

fn file(id: u64, name: &str, mime: Option<&str>, size: u64, dims: (u32, u32)) -> Attachment {
    let mut a = Attachment::file(name, format!("https://cdn.discordapp.com/attachments/1/{id}/{name}"));
    a.id = id;
    a.content_type = mime.map(str::to_string);
    a.size = size;
    (a.width, a.height) = dims;
    a.analysed(0)
}

#[test]
fn only_known_formats_under_the_size_limit_play_here() {
    assert!(playable(&file(1, "clip.mp4", Some("video/mp4"), 1000, (640, 360))));
    assert!(playable(&file(1, "clip.MOV", None, 1000, (640, 360))), "d'après l'extension");
    assert!(playable(&file(1, "air.mp3", Some("audio/mpeg; charset=binary"), 1000, (0, 0))));
    assert!(playable(&file(1, "air.ogg", Some("audio/ogg"), 1000, (0, 0))));
    assert!(playable(&file(1, "clip.webm", Some("video/webm"), 1000, (640, 360))), "WebM : démultiplexeur maison");
    assert!(playable(&file(1, "clip.WEBM", None, 1000, (640, 360))));
    assert!(!playable(&file(1, "film.mkv", Some("video/x-matroska"), 1000, (640, 360))));
    // Au-delà de 64 Mio : lecture par plages (Media Foundation), jusqu'à 1 Gio.
    assert_eq!(playable(&file(1, "film.mp4", Some("video/mp4"), 200 << 20, (1920, 1080))), cfg!(windows), "200 Mio : lecteur proposé");
    assert_eq!(playable(&file(1, "film.mov", None, MAX_BYTES as u64 + 1, (640, 360))), cfg!(windows));
    assert!(!playable(&file(1, "film.mp4", Some("video/mp4"), 2 << 30, (1920, 1080))), "2 Gio : lien");
    assert!(!playable(&file(1, "film.webm", Some("video/webm"), 200 << 20, (1920, 1080))), "WebM : fichier entier en mémoire seulement");
    assert!(!playable(&file(1, "air.mp3", Some("audio/mpeg"), 100 << 20, (0, 0))));
    assert!(!playable(&file(1, "notes.txt", Some("text/plain"), 10, (0, 0))));
    assert!(!playable(&file(1, "photo.png", Some("image/png"), 10, (10, 10))));
    assert_eq!(mime_of(&file(1, "a.m4a", None, 1, (0, 0))), Some("audio/mp4"));
    assert_eq!(time_text(65_000_000, 0), "1:05");
    assert_eq!(time_text(5_000_000, 125_000_000), "0:05 / 2:05");
}

/// Orchestrateur factice : rend une lecture figée et compte les appels.
struct Link {
    handle: Handle,
    opened: Vec<(String, Option<String>)>,
    gifs: usize,
    closed: usize,
}

impl VoiceLink for Link {
    fn sync(&mut self, _: &crate::state::voice_link::VoiceWant<'_>) {}
    fn command(&mut self, _: &crate::state::voice::VoiceCmd) {}
    fn request_codes(&mut self) {}
    fn poll(&mut self) -> Vec<crate::state::voice::VoiceEvent> {
        Vec::new()
    }
    fn open_media(&mut self, url: &str, mime: Option<&str>, gif: bool) -> Option<Handle> {
        self.opened.push((url.to_string(), mime.map(str::to_string)));
        self.gifs += usize::from(gif);
        Some(self.handle.clone())
    }
    fn close_media(&mut self) {
        self.closed += 1;
    }
}

fn paused(video: bool) -> Handle {
    let info = Info { duration_us: 90_000_000, video: video.then_some((640, 360)), rotation: 0, audio: true };
    let picture = video.then(|| Picture { width: 4, height: 2, pixels: vec![u32::MAX; 8] });
    Handle::fixed(Phase::Paused, info, 30_000_000, picture)
}

/// Une passe sur 700 × 900 points ; rend la hauteur prise, les zones
/// sensibles (rectangle, infobulle) et le délai de redessin demandé.
fn pass(ctx: &egui::Context, a: &Attachment, live: bool, events: Vec<egui::Event>, link: Option<&mut Link>) -> (f32, Vec<Rect>, Duration) {
    let t = Tokens::default();
    let height = RefCell::new(0.0);
    let zones = RefCell::new(Vec::new());
    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(700.0, 900.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        show_full(ui, &t, Lang::Fr);
        let mut hot = Hot::default();
        let images = Images::disabled(ui.ctx().clone());
        let r = ui.scope(|ui| card(ui, &t, Lang::Fr, live.then_some(&images), a, &mut hot)).response.rect;
        *height.borrow_mut() = r.height();
        *zones.borrow_mut() = hot.rects();
        hot.interact(ui, &t, 1);
    });
    out.textures_delta.clear();
    if let Some(l) = link {
        tick(ctx, l);
    }
    let delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(Duration::MAX);
    (height.into_inner(), zones.into_inner(), delay)
}

fn click(at: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    vec![egui::Event::PointerMoved(at), button(true), button(false)]
}

#[test]
fn layout_is_the_same_measured_idle_and_playing() {
    for (a, video) in [(file(7, "clip.mp4", Some("video/mp4"), 5 << 20, (1280, 720)), true), (file(8, "air.mp3", Some("audio/mpeg"), 3 << 20, (0, 0)), false)] {
        let ctx = egui::Context::default();
        let measured = pass(&ctx, &a, false, vec![], None).0;
        let (idle, zones, _) = pass(&ctx, &a, true, vec![], None);
        assert_eq!(measured, idle);
        assert!(!zones.is_empty(), "au repos : au moins le bouton de lecture");
        preview(&ctx, a.id, paused(video), video, false);
        let mut link = Link { handle: paused(video), opened: vec![], gifs: 0, closed: 0 };
        pass(&ctx, &a, true, vec![], Some(&mut link));
        let (playing, zones, delay) = pass(&ctx, &a, true, vec![], Some(&mut link));
        assert_eq!(playing, idle, "même hauteur pendant la lecture");
        // Lecture/pause, position, son, (agrandir), fermer.
        assert!(zones.len() >= if video { 6 } else { 5 }, "{}", zones.len());
        assert_eq!(delay, Duration::MAX, "en pause : aucun redessin demandé");
    }
}

#[test]
fn nothing_is_fetched_before_the_click_and_close_stops_it() {
    let a = file(7, "clip.mp4", Some("video/mp4"), 5 << 20, (1280, 720));
    let ctx = egui::Context::default();
    let mut link = Link { handle: paused(true), opened: vec![], gifs: 0, closed: 0 };
    // Les deux premières passes d'un contexte neuf se redemandent d'elles-mêmes.
    pass(&ctx, &a, true, vec![], Some(&mut link));
    pass(&ctx, &a, true, vec![], Some(&mut link));
    let (_, zones, delay) = pass(&ctx, &a, true, vec![], Some(&mut link));
    assert!(link.opened.is_empty(), "rien avant le clic");
    assert_eq!(delay, Duration::MAX, "au repos : aucun redessin demandé");
    // Clic sur la vidéo : une seule ouverture, avec l'adresse et le type du fichier.
    pass(&ctx, &a, true, click(zones[0].center()), Some(&mut link));
    pass(&ctx, &a, true, vec![], Some(&mut link));
    assert_eq!(link.opened, vec![(a.url.clone(), Some("video/mp4".to_string()))]);
    assert!(active(&ctx).is_some_and(|x| x.id == 7 && x.video && x.tex.is_some()), "image reçue et montrée");
    // Agrandir, puis Échap : retour au fil, la lecture reste.
    update(&ctx, |x| x.full = true);
    pass(&ctx, &a, true, vec![], Some(&mut link));
    let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    pass(&ctx, &a, true, vec![esc], Some(&mut link));
    assert!(active(&ctx).is_some_and(|x| !x.full));
    // Fermer (dernière zone de la barre… la première à droite) : tout est lâché.
    let (_, zones, _) = pass(&ctx, &a, true, vec![], Some(&mut link));
    let close = zones.iter().copied().max_by(|l, r| l.center().x.total_cmp(&r.center().x)).unwrap_or(Rect::NOTHING);
    pass(&ctx, &a, true, click(close.center()), Some(&mut link));
    pass(&ctx, &a, true, vec![], Some(&mut link));
    assert_eq!(link.closed, 1);
    assert!(active(&ctx).is_none());
}

#[test]
fn a_video_left_unseen_is_paused() {
    let ctx = egui::Context::default();
    let a = file(7, "clip.mp4", Some("video/mp4"), 5 << 20, (1280, 720));
    // Lecture « en cours » qui n'est plus dessinée : `tick` demande la pause.
    let info = Info { duration_us: 1_000_000, video: Some((4, 2)), rotation: 0, audio: false };
    let h = Handle::fixed(Phase::Playing, info, 0, None);
    preview(&ctx, a.id, h.clone(), true, false);
    let mut link = Link { handle: h.clone(), opened: vec![], gifs: 0, closed: 0 };
    for _ in 0..6 {
        let t = Tokens::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show_full(ui, &t, Lang::Fr));
        out.textures_delta.clear();
        tick(&ctx, &mut link);
    }
    assert!(h.sent().contains(&"pause"));
}

/// Lecture figée en cours, avec ou sans image et son.
fn playing(video: bool, audio: bool) -> Handle {
    let info = Info { duration_us: 1_000_000, video: video.then_some((4, 2)), rotation: 0, audio };
    Handle::fixed(Phase::Playing, info, 0, None)
}

#[test]
fn a_hidden_window_pauses_a_silent_video_and_a_gif_then_resumes_them() {
    for gif in [false, true] {
        let ctx = egui::Context::default();
        // Un GIF se met en pause même si son fichier a une piste son.
        let h = playing(true, gif);
        preview(&ctx, 7, h.clone(), true, false);
        update(&ctx, |a| a.gif = gif);
        window_hidden(&ctx, true, false);
        assert_eq!(h.sent(), vec!["pause"], "gif : {gif}");
        assert!(!h.is_quiet());
        window_hidden(&ctx, false, false);
        assert_eq!(h.sent(), vec!["lecture"], "elle repart au retour");
        // Rien à relancer la fois suivante.
        window_hidden(&ctx, false, false);
        assert!(h.sent().is_empty());
    }
}

#[test]
fn a_hidden_window_keeps_the_sound_of_a_video_but_stops_its_pictures() {
    let ctx = egui::Context::default();
    let h = playing(true, true);
    preview(&ctx, 7, h.clone(), true, false);
    window_hidden(&ctx, true, false);
    assert!(h.sent().is_empty(), "le son continue : pas de pause");
    assert!(h.is_quiet(), "mais plus d'image publiée");
    window_hidden(&ctx, false, false);
    assert!(!h.is_quiet());
    assert!(h.sent().is_empty(), "rien n'était en pause : rien à relancer");
}

#[test]
fn a_hidden_window_does_not_resume_what_the_user_paused() {
    let ctx = egui::Context::default();
    let h = paused(true);
    preview(&ctx, 7, h.clone(), true, false);
    window_hidden(&ctx, true, false);
    window_hidden(&ctx, false, false);
    assert!(h.sent().is_empty(), "la pause de l'utilisateur reste");
}

/// Des passes de `tick` sans que le fil ait été dessiné.
fn idle_ticks(ctx: &egui::Context, link: &mut Link, n: usize) {
    for _ in 0..n {
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        tick(ctx, link);
    }
}

#[test]
fn a_video_with_sound_goes_on_under_a_page_and_a_gif_comes_back_after_it() {
    // Vidéo avec son : silencieuse pour les images, jamais mise en pause.
    let ctx = egui::Context::default();
    let h = playing(true, true);
    let mut link = Link { handle: h.clone(), opened: Vec::new(), gifs: 0, closed: 0 };
    preview(&ctx, 7, h.clone(), true, false);
    window_hidden(&ctx, true, true);
    assert!(is_quiet(&ctx));
    idle_ticks(&ctx, &mut link, 8);
    assert!(h.sent().is_empty(), "aucune pause envoyée : {:?}", h.sent());
    assert!(is_quiet(&ctx));
    window_hidden(&ctx, false, true);
    assert!(!is_quiet(&ctx));
    // Au retour, le fil n'a pas encore été redessiné : la pause « hors de vue » attend.
    idle_ticks(&ctx, &mut link, 2);
    assert!(h.sent().is_empty());
    // GIF : en pause sous la page, relancé à la fermeture.
    let ctx = egui::Context::default();
    let h = playing(true, false);
    preview(&ctx, 8, h.clone(), true, false);
    update(&ctx, |a| a.gif = true);
    window_hidden(&ctx, true, true);
    assert_eq!(h.sent(), vec!["pause"]);
    window_hidden(&ctx, false, true);
    assert_eq!(h.sent(), vec!["lecture"]);
}

#[test]
fn a_page_does_not_touch_an_enlarged_video() {
    let ctx = egui::Context::default();
    let h = playing(true, false);
    preview(&ctx, 7, h.clone(), true, true);
    window_hidden(&ctx, true, true);
    assert!(h.sent().is_empty() && !h.is_quiet(), "dessinée par-dessus la page");
    // Fenêtre réellement cachée : elle s'arrête comme le reste.
    window_hidden(&ctx, true, false);
    assert_eq!(h.sent(), vec!["pause"]);
}

#[test]
fn a_playback_drawn_in_a_detached_window_stays_seen_when_only_the_panels_are_skipped() {
    let ctx = egui::Context::default();
    let h = playing(true, true);
    preview(&ctx, 7, h.clone(), true, false);
    update(&ctx, |a| a.in_root = false);
    window_hidden(&ctx, true, true);
    assert!(h.sent().is_empty(), "aucune pause : {:?}", h.sent());
    assert!(!is_quiet(&ctx), "la fenêtre détachée se voit");
    // GIF : même chose.
    let gif = playing(true, false);
    preview(&ctx, 8, gif.clone(), true, false);
    update(&ctx, |a| {
        a.gif = true;
        a.in_root = false;
    });
    window_hidden(&ctx, true, true);
    assert!(gif.sent().is_empty());
    // Fenêtre principale réellement cachée : elle s'arrête comme le reste.
    window_hidden(&ctx, true, false);
    assert_eq!(gif.sent(), vec!["pause"]);
}

/// Un lecteur dessiné dans une fenêtre détachée se juge au compteur de passes
/// de cette fenêtre, pas à celui de la racine.
#[test]
fn a_playback_drawn_in_a_detached_window_is_watched_by_that_windows_pass_counter() {
    let ctx = egui::Context::default();
    for _ in 0..20 {
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    assert!(ctx.cumulative_pass_nr() >= 20);
    preview(&ctx, 7, playing(true, true), true, false);
    let vp = egui::ViewportId::from_hash_of("detache");
    update(&ctx, |a| {
        a.in_root = false;
        a.vp = vp;
        a.drawn = ctx.cumulative_pass_nr_for(vp);
    });
    assert!(video_watched(&ctx, true), "dessinée dans sa fenêtre à la passe courante : regardée");
}

/// Fenêtre détachée fermée : egui n'en tient plus de compteur (0). La lecture
/// retombe sur celui de la racine, n'est plus regardée et se met en pause.
#[test]
fn a_playback_in_a_closed_detached_window_is_no_longer_watched_and_gets_paused() {
    let ctx = egui::Context::default();
    for _ in 0..20 {
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    let h = playing(true, true);
    let mut link = Link { handle: h.clone(), opened: Vec::new(), gifs: 0, closed: 0 };
    preview(&ctx, 7, h.clone(), true, false);
    let closed = egui::ViewportId::from_hash_of("fermee");
    update(&ctx, |a| {
        a.in_root = false;
        a.vp = closed;
        a.drawn = 5;
    });
    // Une autre fenêtre qui se ferme ne touche pas cette lecture.
    window_closed(&ctx, egui::ViewportId::from_hash_of("autre"));
    assert!(active(&ctx).is_some_and(|a| a.vp == closed));
    window_closed(&ctx, closed);
    assert!(!video_watched(&ctx, false), "fenêtre fermée : plus regardée");
    idle_ticks(&ctx, &mut link, 1);
    assert!(h.sent().contains(&"pause"), "figée hors de vue : mise en pause");
}

/// Calqués : carte audio de 108 de haut hors contour (16 + feuille de 40 + 4 + barre de 32 + 16), sur le
/// fond de la discussion, commandes de 32 ; même hauteur mesurée, au repos et en lecture.
#[test]
fn the_audio_card_follows_the_client_in_the_client_presets() {
    use crate::theme::Preset;
    let a = file(8, "air.mp3", Some("audio/mpeg"), 3 << 20, (0, 0));
    let draw = |preset: Preset, ctx: &egui::Context, live: bool| {
        let t = preset.tokens();
        let (mut rect, mut zones) = (Rect::NOTHING, Vec::new());
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(700.0, 900.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut hot = Hot::default();
                let images = Images::disabled(ui.ctx().clone());
                rect = ui.scope(|ui| card(ui, &t, Lang::Fr, live.then_some(&images), &a, &mut hot)).response.rect;
                zones = hot.rects();
            });
            out.textures_delta.clear();
        }
        (rect, zones)
    };
    for p in [Preset::Sombre, Preset::Onyx, Preset::Clair] {
        let ctx = egui::Context::default();
        let t = p.tokens();
        let (measured, _) = draw(p, &ctx, false);
        let (rect, zones) = draw(p, &ctx, true);
        assert_eq!(measured.size(), rect.size(), "{} : mesure = dessin", p.key());
        assert_eq!(rect.width(), 432.0);
        let border = t.shapes.border;
        assert_eq!(rect.height(), 108.0 + 2.0 * border, "{}", p.key());
        assert!(zones.iter().any(|z| z.size() == Vec2::splat(32.0)), "{} : bouton de lecture de 32 : {zones:?}", p.key());
        // Texte lisible sur la barre : le blanc, ou le texte fort quand la barre reste trop claire.
        let bar = Color32::from_rgb(blend(t.colors.bg2.r(), AUDIO_VEIL_ALPHA), blend(t.colors.bg2.g(), AUDIO_VEIL_ALPHA), blend(t.colors.bg2.b(), AUDIO_VEIL_ALPHA));
        let ink = audio_bar_ink(&t, t.colors.bg2);
        assert!(crate::theme::contrast_ratio(ink.fore, bar) >= crate::theme::MIN_MUTED, "{}", p.key());
        // La piste des glissières se distingue de la barre (Clair : le gris pâle des médias s'y fondait).
        assert!(crate::theme::contrast_ratio(ink.track, bar) >= 1.5, "{} : piste invisible", p.key());
    }
    // Hors calque : la carte d'avant (cadre ordinaire, barre de 26).
    let (old, _) = draw(Preset::Rouille, &egui::Context::default(), true);
    assert!(old.height() < 100.0, "{old:?}");
}
