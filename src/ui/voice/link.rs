//! Lien avec l'orchestrateur du vocal (lot V7) : ce que l'interface veut,
//! ce qui revient, et la fenêtre des codes de vérification DAVE.

use super::App;
use crate::i18n::table::voice::t as vt;
use crate::state::voice::{E2ee, VoiceCmd, VoiceConnState};
use crate::state::voice_link::VoiceLink;
use crate::state::Event;
use eframe::egui::{self, RichText};

/// Attente maximale, à la sortie, de l'envoi du départ par le réseau.
const EXIT_LEAVE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
/// Pas de la boucle d'attente.
const EXIT_LEAVE_STEP: std::time::Duration = std::time::Duration::from_millis(10);

/// Attend que `done` soit vrai, au plus `limit`, en le relevant tous les `step`.
/// Rend vrai si la condition s'est réalisée. Sert à la fermeture seulement
/// (rien ne tourne plus à l'écran à ce moment-là).
fn wait_until(limit: std::time::Duration, step: std::time::Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= end {
            return false;
        }
        std::thread::sleep(step.min(end - now));
    }
}

/// Code de l'appel, puis (nom, code) de chaque participant.
type CodeRows = (Option<String>, Vec<(String, Option<String>)>);

impl App {
    /// Branche le vrai orchestrateur (réseau et périphériques).
    pub fn attach_voice(&mut self, link: Box<dyn VoiceLink>) {
        self.voice.link = link;
        self.desk_link_mixer();
    }

    /// Fermeture de l'application en plein appel : le départ est annoncé (op 4
    /// nulle) avant que la connexion tombe, sinon les autres voient mon compte
    /// dans le salon jusqu'à ce que Discord constate la perte. L'attente du réseau
    /// est bornée ([`EXIT_LEAVE_WAIT`]) : sans connexion, on sort quand même.
    pub(in crate::ui) fn voice_exit(&mut self) {
        if self.store.voice.me.is_none() {
            return;
        }
        let before = crate::net::leaves_handled();
        self.store.voice_leave();
        self.flush_commands();
        wait_until(EXIT_LEAVE_WAIT, EXIT_LEAVE_STEP, || crate::net::leaves_handled() > before);
    }

    /// L'orchestrateur, pour le lecteur de fichiers du fil (lot M).
    pub(in crate::ui) fn media_link(&mut self) -> &mut dyn VoiceLink {
        &mut *self.voice.link
    }

    /// Ouvre la fenêtre des codes sans les redemander (aperçu).
    pub fn show_voice_codes(&mut self) {
        self.voice.codes_open = true;
    }

    /// Ce que l'interface veut, puis ce qui est revenu (deux fois si l'état
    /// a changé, pour que l'orchestrateur suive sans attendre une autre image).
    pub(in crate::ui) fn voice_link_tick(&mut self) {
        self.video_link_tick();
        for _ in 0..2 {
            let want = self.store.voice_want(&self.local.prefs.audio);
            self.voice.link.sync(&want);
            let events = self.voice.link.poll();
            if events.is_empty() {
                break;
            }
            for e in events {
                self.store.apply(Event::Voice(e));
            }
        }
    }

    /// Vidéo (lot M5) : choix validé dans le sélecteur de partage, puis ce
    /// que l'interface veut (caméra, partage, directs, qualités), puis ce qui
    /// est revenu (connexions des directs, pannes à afficher). Bon marché
    /// quand rien ne change : des comparaisons, aucun réveil.
    fn video_link_tick(&mut self) {
        if let Some(c) = self.take_share_choice() {
            if c.source.kind == crate::video::capture::SourceKind::Camera {
                // La caméra choisie remplace celle en cours, ou s'allume.
                self.store.video.camera_source = Some(c.source.id);
                self.store.video_set_camera(true);
            } else {
                self.store.video_start_share(&c.source.id, &c.source.name, c.quality, c.audio);
            }
        }
        let mut want = self.store.video_want();
        // Aucune caméra choisie dans le sélecteur : celle de la page « Voix et vidéo ».
        if want.camera == Some(None) {
            want.camera = Some(self.local.prefs.video.camera.as_deref());
        }
        self.voice.link.sync_video(&want);
        for u in self.voice.link.poll_video() {
            // Journal local : ce que le partage envoie, quand la définition ou
            // l'encodeur change (pas toutes les deux secondes).
            if let crate::state::video_link::VideoUp::ShareStats(st) = &u {
                let before = self.store.video.share.as_ref().and_then(|s| s.stats);
                if before.map(|b| (b.width, b.height, b.software)) != Some((st.width, st.height, st.software)) {
                    self.local_log(&format!("partage : {}", crate::ui::video::share_stats_text(crate::i18n::Lang::Fr, st)));
                }
            }
            if let Some(text) = self.store.apply_video_up(u) {
                self.notify(text);
            }
        }
    }

    /// Commandes vocales qui partent aussi vers l'audio (volume, muet par personne, appui-pour-parler).
    pub(in crate::ui) fn voice_link_command(&mut self, c: &VoiceCmd) {
        self.voice.link.command(c);
    }

    /// État du chiffrement de bout en bout, dans le panneau de connexion : le
    /// lien « Codes de vérification » quand il est en vigueur, un
    /// avertissement quand l'appel n'a que le chiffrement de transport
    /// (audit 0.1.53 : rien ne le disait). Rien tant que le groupe n'est pas
    /// établi (seul dans l'appel) : personne avec qui vérifier, et rien ne
    /// part en clair.
    pub(super) fn voice_codes_link(&mut self, ui: &mut egui::Ui) {
        if !matches!(self.store.voice.conn, VoiceConnState::Connected { .. }) {
            return;
        }
        let t = &self.theme;
        match self.store.voice.e2ee {
            E2ee::On => {
                let r = ui.add(egui::Label::new(RichText::new(vt::CODES.get(self.lang)).small().color(t.colors.link)).sense(egui::Sense::click()).selectable(false));
                if r.on_hover_text(vt::CODES_TIP.get(self.lang)).clicked() {
                    self.voice.codes_open = true;
                    self.voice.codes_asked = true;
                    self.store.voice.codes = None;
                    self.voice.link.request_codes();
                }
            }
            E2ee::Pending => {}
            E2ee::Off => {
                let r = ui.add(egui::Label::new(RichText::new(vt::E2EE_OFF.get(self.lang)).small().color(t.voice_status_ink(crate::theme::VoiceStatus::EncryptionOff))).truncate().sense(egui::Sense::hover()).selectable(false));
                r.on_hover_text(vt::E2EE_OFF_TIP.get(self.lang));
            }
        }
    }

    /// Fenêtre des codes : celui de l'appel, puis un par participant.
    pub(super) fn voice_codes_window(&mut self, ui: &mut egui::Ui) {
        if !self.voice.codes_open {
            return;
        }
        if self.store.voice.me.is_none() {
            self.voice.codes_open = false;
            self.voice.codes_asked = false;
            return;
        }
        let lang = self.lang;
        // Les codes ne valent que sous le chiffrement de bout en bout en
        // vigueur, et pour l'état pour lequel ils ont été calculés : le
        // magasin les vide à chaque changement (arrivée, départ, retour au
        // chiffrement de transport seul). Ils sont redemandés ici tant que la
        // fenêtre est ouverte ; hors chiffrement de bout en bout, aucun code
        // n'est montré (audit 0.1.53 : ceux de l'ancien groupe restaient).
        let on = self.store.voice.e2ee == E2ee::On;
        if on && self.store.voice.codes.as_ref().is_some_and(|c| c.call.is_none()) {
            // Calculés à un instant sans chiffrement de bout en bout : périmés.
            self.store.voice.codes = None;
        }
        if !on || self.store.voice.codes.is_some() {
            self.voice.codes_asked = false;
        } else if !self.voice.codes_asked {
            self.voice.codes_asked = true;
            self.voice.link.request_codes();
        }
        let rows: Option<CodeRows> = self.store.voice.codes.clone().filter(|_| on).map(|c| {
            let users = c
                .users
                .iter()
                .map(|(u, code)| {
                    let name = self.store.voice.state(*u).map(|s| self.voice_who(s).0).unwrap_or_else(|| vt::UNKNOWN_USER.get(lang).to_string());
                    (name, code.clone())
                })
                .collect();
            (c.call, users)
        });
        let t = self.theme.clone();
        // Gabarit commun des fenêtres : titre et croix, codes qui défilent, pas de pied.
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.0);
        let modal = crate::ui::widgets::sheet(ui.ctx(), &t, egui::Id::unique("codes-vocal"), width, vt::CODES.get(lang), crate::i18n::t::CLOSE_TIP.get(lang), |ui| {
            crate::ui::settings::shell::page_style(ui, &t);
            if !on {
                ui.add(egui::Label::new(vt::NO_E2EE.get(lang)).wrap());
                return;
            }
            ui.add(egui::Label::new(RichText::new(vt::CODES_TIP.get(lang)).small().color(t.colors.muted)).wrap());
            ui.add_space(t.spacing.item_y);
            match &rows {
                None | Some((None, _)) => {
                    ui.label(vt::CODES_LOADING.get(lang));
                }
                Some((Some(call), users)) => {
                    ui.label(RichText::new(vt::CALL_CODE.get(lang)).family(crate::ui::fonts::demi()).strong());
                    ui.label(RichText::new(call).monospace());
                    for (name, code) in users {
                        ui.add_space(t.spacing.item_y);
                        ui.label(RichText::new(name).family(crate::ui::fonts::demi()).strong());
                        ui.label(RichText::new(code.as_deref().unwrap_or(vt::CODE_UNKNOWN.get(lang))).monospace());
                    }
                }
            }
        });
        if modal.closed {
            self.voice.codes_open = false;
            self.voice.codes_asked = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::voice::{VoiceCodes, VoiceEvent, VoiceState};
    use crate::ui::tests::frame;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const ME: u64 = 1;
    const ALICE: u64 = 77;
    /// MP « Alice » du jeu d'essai (`keys::tests::app`).
    const DM: u64 = 50;

    /// Orchestrateur factice : compte les demandes de codes.
    #[derive(Clone, Default)]
    struct Asked(Arc<AtomicUsize>);

    impl VoiceLink for Asked {
        fn sync(&mut self, _: &crate::state::voice_link::VoiceWant<'_>) {}
        fn command(&mut self, _: &VoiceCmd) {}
        fn request_codes(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn poll(&mut self) -> Vec<VoiceEvent> {
            Vec::new()
        }
    }

    /// Moi et Alice dans l'appel du MP, connexion établie.
    fn in_call() -> (App, Asked) {
        let mut app = crate::ui::keys::tests::app();
        let st = |user_id| VoiceState { user_id, guild_id: None, channel_id: DM, name: Some(format!("personne {user_id}")), ..Default::default() };
        app.store.apply(Event::Voice(VoiceEvent::States(vec![st(ALICE)])));
        app.store.voice_join_call(DM);
        app.store.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: None, user_id: ME, state: Some(st(ME)), session_id: Some("session".into()) }));
        app.store.apply(Event::Voice(VoiceEvent::Connected));
        app.store.take_commands();
        assert!(matches!(app.store.voice.conn, VoiceConnState::Connected { .. }));
        let asked = Asked::default();
        app.attach_voice(Box::new(asked.clone()));
        (app, asked)
    }

    /// Textes à l'écran : noms accessibles et valeurs (un libellé simple est la valeur de son nœud).
    fn texts(app: &mut App) -> Vec<(String, egui::Rect)> {
        frame(app, Vec::new());
        let out = frame(app, Vec::new());
        let mut found = Vec::new();
        for (_, n) in out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter()) {
            let rect = n.bounds().map_or(egui::Rect::NOTHING, |b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)));
            found.extend(n.label().into_iter().chain(n.value()).map(|t| (t.to_string(), rect)));
        }
        found
    }

    fn shown(app: &mut App, text: &str) -> bool {
        texts(app).iter().any(|(t, _)| t == text)
    }

    fn click(app: &mut App, text: &str) {
        let at = texts(app).into_iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("« {text} » introuvable")).1.center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(app, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(app, vec![button(false)]);
        frame(app, Vec::new());
    }

    /// Nœud d'accessibilité de ce rôle et de ce nom : son rectangle.
    fn node_rect(app: &mut App, role: egui::accesskit::Role, name: &str) -> Option<egui::Rect> {
        frame(app, Vec::new());
        let out = frame(app, Vec::new());
        out.platform_output.accesskit_update.iter().flat_map(|u| u.nodes.iter()).find(|(_, n)| n.role() == role && n.label() == Some(name)).and_then(|(_, n)| n.bounds()).map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
    }

    fn click_at(app: &mut App, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(app, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(app, vec![button(false)]);
        frame(app, Vec::new());
    }

    /// Le bouton « Se déconnecter du vocal » du panneau câble le bouton du thème : 32 de côté
    /// dans un préréglage calqué, 27 dans Rouille.
    #[test]
    fn the_leave_button_follows_the_theme() {
        use crate::theme::Preset;
        for (preset, side) in [(Preset::Sombre, 32.0), (Preset::Rouille, 27.0)] {
            let (mut app, _) = in_call();
            app.look.edited = preset.tokens();
            let r = node_rect(&mut app, egui::accesskit::Role::Button, vt::LEAVE.get(crate::i18n::Lang::Fr)).unwrap_or_else(|| panic!("bouton introuvable ({preset:?})"));
            assert_eq!((r.width(), r.height()), (side, side), "{preset:?}");
        }
    }

    /// Les deux rangées de boutons du panneau sont à 12 l'une de l'autre dans un préréglage
    /// calqué, même si l'écart vertical de la disposition est réglé autrement.
    #[test]
    fn the_two_button_rows_are_12_apart() {
        use crate::theme::Preset;
        for item_y in [4.0, 8.0] {
            let (mut app, _) = in_call();
            let mut t = Preset::Sombre.tokens();
            t.spacing.item_y = item_y;
            app.look.edited = t;
            let leave = node_rect(&mut app, egui::accesskit::Role::Button, vt::LEAVE.get(crate::i18n::Lang::Fr)).expect("raccrocher");
            let tools = node_rect(&mut app, egui::accesskit::Role::Button, "Tableau de sons").expect("rangée du bas");
            // Bas de la rangée du haut : le plus bas de ses textes (état, lieu, chiffrement) ou de son bouton.
            let top_row = texts(&mut app).into_iter().map(|(_, r)| r).filter(|r| r.is_positive() && r.top() >= leave.top() && r.bottom() <= tools.top() && r.left() < leave.right()).map(|r| r.bottom()).fold(leave.bottom(), f32::max);
            assert_eq!(tools.top() - top_row, 12.0, "item_y = {item_y}");
        }
    }

    /// La ligne du lieu est un lien nommé d'après le MP ; un clic ouvre l'appel : le MP, hors
    /// du serveur où l'on regardait.
    #[test]
    fn the_place_is_a_link_that_opens_the_call() {
        let (mut app, _) = in_call();
        assert_eq!((app.store.guild, app.store.channel), (Some(9), Some(10)), "départ : un salon de serveur");
        let r = node_rect(&mut app, egui::accesskit::Role::Link, "Alice").expect("le lieu est un lien nommé « Alice »");
        click_at(&mut app, r.center());
        assert_eq!((app.store.guild, app.store.channel), (None, Some(DM)));
    }

    const CODES: &str = "Codes de vérification";
    const OFF: &str = "Pas chiffré de bout en bout";
    const NOT_E2EE: &str = "Cet appel n'est pas chiffré de bout en bout.";
    const LOADING: &str = "Calcul des codes…";

    /// Le panneau d'appel dit l'état réel du chiffrement : un avertissement
    /// sous le chiffrement de transport seul, le lien des codes seulement
    /// quand le bout en bout est en vigueur.
    #[test]
    fn the_call_panel_tells_the_real_encryption_state() {
        let (mut app, _) = in_call();
        assert!(shown(&mut app, OFF) && !shown(&mut app, CODES), "transport seul : dit, et pas de codes à comparer");
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::Pending)));
        assert!(!shown(&mut app, OFF) && !shown(&mut app, CODES), "groupe pas encore établi : ni l'un ni l'autre");
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::On)));
        assert!(shown(&mut app, CODES) && !shown(&mut app, OFF));
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::Off)));
        assert!(shown(&mut app, OFF) && !shown(&mut app, CODES), "retour au transport seul");
    }

    /// Fenêtre des codes ouverte : ils sont redemandés quand le groupe change,
    /// et disparaissent dès que l'appel n'est plus chiffré de bout en bout.
    #[test]
    fn the_codes_window_never_shows_codes_of_another_state() {
        let (mut app, asked) = in_call();
        let n = |a: &Asked| a.0.load(Ordering::SeqCst);
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::On)));
        click(&mut app, CODES);
        assert_eq!(n(&asked), 1);
        assert!(shown(&mut app, LOADING));
        let codes = |call: &str| Event::Voice(VoiceEvent::Codes(VoiceCodes { call: Some(call.into()), users: vec![(ALICE, Some("11111 22222".into()))] }));
        app.store.apply(codes("33333 44444"));
        assert!(shown(&mut app, "33333 44444") && shown(&mut app, "11111 22222"));
        assert_eq!(n(&asked), 1, "codes reçus : rien n'est redemandé");
        // Quelqu'un arrive ou part : nouvelle époque, les codes d'avant ne valent plus.
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::On)));
        assert!(shown(&mut app, LOADING) && !shown(&mut app, "33333 44444"));
        assert_eq!(n(&asked), 2, "redemandés une fois");
        app.store.apply(codes("55555 66666"));
        assert!(shown(&mut app, "55555 66666"));
        // L'appel repasse au chiffrement de transport seul : plus aucun code.
        app.store.apply(Event::Voice(VoiceEvent::EndToEnd(E2ee::Off)));
        assert!(shown(&mut app, NOT_E2EE));
        assert!(!shown(&mut app, "55555 66666") && !shown(&mut app, "11111 22222") && !shown(&mut app, LOADING));
        assert_eq!(n(&asked), 2, "rien à demander hors du bout en bout");
        // Des codes calculés juste avant le changement arrivent en retard : ils ne s'affichent pas.
        app.store.apply(codes("77777 88888"));
        assert!(shown(&mut app, NOT_E2EE) && !shown(&mut app, "77777 88888"));
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Rien ne confirme le départ : la sortie rend la main à la limite, pas plus tard.
    #[test]
    fn the_exit_wait_gives_up_at_its_limit() {
        let t = Instant::now();
        assert!(!wait_until(Duration::from_millis(60), Duration::from_millis(10), || false));
        let took = t.elapsed();
        assert!(took >= Duration::from_millis(60) && took < Duration::from_millis(1_000), "{took:?}");
    }

    /// Le départ confirmé au troisième relevé : la sortie n'attend pas davantage.
    #[test]
    fn the_exit_wait_returns_as_soon_as_the_leave_is_confirmed() {
        let mut polls = 0;
        let t = Instant::now();
        assert!(wait_until(Duration::from_secs(5), Duration::from_millis(5), || {
            polls += 1;
            polls == 3
        }));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    /// Le départ est émis une seule fois, et rien si je ne suis pas en appel.
    #[test]
    fn leaving_at_exit_emits_one_leave() {
        use crate::state::voice::{MyVoice, VoiceCmd, VoiceConnState};
        use crate::state::{Cmd, Store};
        let mut s = Store::new();
        s.voice_leave();
        assert!(s.take_commands().is_empty(), "hors appel : rien à annoncer");
        s.voice.me = Some(MyVoice { guild_id: None, channel_id: 9 });
        s.voice.conn = VoiceConnState::Joining;
        s.voice_leave();
        s.voice_leave();
        let cmds: Vec<_> = s.take_commands().into_iter().filter_map(|c| if let Cmd::Voice(v) = c { Some(v) } else { None }).collect();
        assert_eq!(cmds, vec![VoiceCmd::Leave]);
    }
}
