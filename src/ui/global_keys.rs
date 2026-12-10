//! Raccourcis globaux (F22, lots L118 et L35) : micro, casque, mode d'entrée,
//! mode streamer et tableau de sons depuis n'importe quelle application, avec
//! les combinaisons de `keys.toml`. Réglage de cet ordinateur
//! (`[voix] raccourcis_globaux`), actif par défaut.
//!
//! Deux chemins, selon l'action :
//! - les cinq bascules ([`HOOKED`]) passent par le crochet partagé de
//!   `voice::ptt_hook`, posé seulement pendant un appel comme l'appui-pour-parler.
//!   Le crochet ne retient rien : la frappe, combinaison avec Ctrl ou Alt
//!   comprise, continue vers les autres applications. Un bouton de souris est
//!   lu par la capture de l'appel (aucun sondage hors appel). L'appui-pour-parler,
//!   l'appui-pour-couper et la voix prioritaire, tenus, partagent ce crochet
//!   (`voice::Voice::sync_hook`) ;
//! - répondre à un appel et le refuser, seulement pendant qu'il sonne :
//!   `RegisterHotKey` (`platform::hotkeys`) quand la combinaison a Ctrl, Alt ou
//!   une touche de fonction (elle n'arrive alors plus aux autres applications le
//!   temps de la sonnerie).

use super::App;
use crate::platform::hotkeys::{self, Binding, Hotkeys};
use crate::state::keys::Action;
use crate::state::voice_msg::PttKey;
use crate::voice::ptt_keys::{self, Target, Toggles, TOGGLE_SLOTS};

/// Actions qui peuvent être globales, dans l'ordre de leurs numéros. Les
/// [`HOOKED`] premières passent par le crochet pendant un appel ; les
/// suivantes (appel entrant) seulement pendant qu'un appel sonne.
const ACTIONS: [Action; 7] = [Action::ToggleMute, Action::ToggleDeafen, Action::ToggleInputMode, Action::ToggleStreamer, Action::Soundboard, Action::AnswerCall, Action::DeclineCall];
const HOOKED: usize = TOGGLE_SLOTS;

#[derive(Default)]
pub(super) struct GlobalKeys {
    /// Combinaisons inscrites (ou tentées) pour un appel qui sonne, et le fil qui les tient.
    held: Option<(Vec<Binding>, Option<Hotkeys>)>,
    /// Touches confiées au crochet partagé (bascules, pendant un appel).
    hooked: Toggles,
}

/// Ce que la page des réglages dit d'une action globale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GlobalState {
    Active,
    /// Aucune touche valable réglée pour cette action.
    Unsuitable,
    /// Déjà prise par une autre application (appel qui sonne).
    Refused,
    /// Bouton de souris : agit pendant un appel.
    Mouse,
}

/// Comment une action est rendue globale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    /// `RegisterHotKey` (appel entrant).
    Register(Binding),
    /// Lecture passive par le crochet (pendant un appel).
    Passive(Target),
}

/// Chemin d'une combinaison (`id` : numéro de l'action) : l'action fait partie
/// des [`HOOKED`] (`hooked`), donc toujours le crochet, sans rien retirer aux
/// autres applications ; sinon (appel entrant) `RegisterHotKey` si elle
/// comporte Ctrl, Alt ou une touche de fonction. `None` : touche inconnue, ou
/// combinaison que ni l'un ni l'autre ne sait lire.
pub(super) fn route(id: i32, hooked: bool, key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Route> {
    if hooked {
        return ptt_keys::target(&PttKey { key, ctrl, alt, shift }).map(Route::Passive);
    }
    let vk = ptt_keys::vk_of_ptt(key)?;
    if !ptt_keys::is_mouse(vk)
        && let Some(vk) = ptt_keys::vk_of(key)
    {
        let b = Binding { id, vk, ctrl, alt, shift };
        if b.safe() {
            return Some(Route::Register(b));
        }
    }
    None
}

impl App {
    /// Chemin de chaque action globale d'après `keys.toml` (sans tenir compte de l'appel).
    fn global_routes(&self) -> impl Iterator<Item = (usize, Option<Route>)> + '_ {
        ACTIONS.iter().enumerate().map(|(i, a)| (i, self.nav.bindings.get(*a).and_then(|c| route(i as i32 + 1, i < HOOKED, &c.key, c.ctrl, c.alt, c.shift))))
    }

    /// Combinaisons à inscrire (appel qui sonne), et touches à confier au
    /// crochet (pendant un appel), d'après le réglage et `keys.toml`.
    fn global_wanted(&self) -> (Vec<Binding>, Toggles) {
        let mut hook: Toggles = [None; TOGGLE_SLOTS];
        if !self.local.prefs.audio.global_keys {
            return (Vec::new(), hook);
        }
        let ringing = !self.store.incoming_calls().is_empty();
        let in_call = self.store.voice.me.is_some();
        let mut register = Vec::new();
        for (i, r) in self.global_routes() {
            match r {
                // Le crochet n'est posé que pendant un appel, comme l'appui-pour-parler.
                Some(Route::Passive(t)) if i < HOOKED && in_call => hook[i] = Some(t),
                Some(Route::Register(b)) if i >= HOOKED && ringing => register.push(b),
                _ => {}
            }
        }
        (register, hook)
    }

    /// Action qui répond à une bascule du crochet (l'ordre des cases est celui d'[`ACTIONS`]).
    fn run_global(&mut self, a: Action) {
        // Le tableau de sons n'a de sens qu'en appel ; le crochet n'est posé qu'alors, mais un
        // front compté à l'instant où l'appel finit ne doit rien ouvrir.
        if a == Action::Soundboard && self.store.voice.me.is_none() {
            return;
        }
        self.run_action(a);
    }

    /// Inscrit, remplace ou retire les raccourcis globaux, puis exécute ceux
    /// qui ont été frappés. Réglage coupé : une comparaison par image.
    pub(super) fn global_keys_tick(&mut self) {
        let (want, hook) = self.global_wanted();
        if self.global_keys.held.as_ref().map(|h| h.0.as_slice()).unwrap_or_default() != want.as_slice() {
            // L'ancien fil rend ses combinaisons avant que le nouveau les demande.
            self.global_keys.held = None;
            if !want.is_empty() {
                let ctx = self.ctx.clone();
                let keys = Hotkeys::start(want.clone(), std::sync::Arc::new(move || ctx.request_repaint()));
                self.global_keys.held = Some((want, keys));
            }
        }
        if self.global_keys.hooked != hook {
            self.global_keys.hooked = hook;
            crate::voice::set_toggles(hook);
        }
        if self.global_keys.held.is_some() {
            for id in hotkeys::take() {
                if let Some(a) = usize::try_from(id - 1).ok().and_then(|i| ACTIONS.get(i)) {
                    self.run_action(*a);
                }
            }
        }
        // Fronts vus par le crochet : une action par front (les répétitions n'en font pas).
        // Repris à chaque passage (atomiques) : un front compté juste avant que la
        // case soit retirée (réglage coupé, fin d'appel) est jeté, il ne déclenche pas
        // de bascule fantôme à la prochaine activation.
        let fronts = crate::voice::take_toggles();
        if self.global_keys.hooked.iter().any(Option::is_some) {
            for (i, n) in fronts.into_iter().enumerate() {
                if self.global_keys.hooked[i].is_some() {
                    for _ in 0..n {
                        self.run_global(ACTIONS[i]);
                    }
                }
            }
        }
    }

    /// État de chaque action globale, pour la page des réglages (réglage en service) :
    /// les bascules du crochet qui ont une touche (le micro et le casque toujours),
    /// puis répondre et refuser.
    pub(super) fn global_keys_states(&self) -> Vec<(Action, GlobalState)> {
        let mut out: Vec<(Action, GlobalState)> = self
            .global_routes()
            .filter(|(i, r)| *i < HOOKED && (r.is_some() || *i < 2))
            .map(|(i, r)| {
                let state = match r {
                    Some(Route::Passive(t)) if ptt_keys::is_mouse(t.vk) => GlobalState::Mouse,
                    Some(Route::Passive(_)) => GlobalState::Active,
                    Some(Route::Register(_)) | None => GlobalState::Unsuitable,
                };
                (ACTIONS[i], state)
            })
            .collect();
        // Répondre et refuser, pendant qu'un appel sonne : seule une combinaison prise ailleurs se signale.
        if let Some((want, Some(keys))) = self.global_keys.held.as_ref() {
            out.extend(want.iter().filter(|b| keys.refused.contains(&b.id)).filter_map(|b| ACTIONS.get(usize::try_from(b.id - 1).ok()?)).map(|a| (*a, GlobalState::Refused)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::keys::Chord;

    fn reg(id: i32, hooked: bool, key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Route> {
        route(id, hooked, key, ctrl, alt, shift)
    }

    /// Les bascules passent toujours par le crochet, Ctrl et Alt compris : aucune combinaison
    /// n'est plus retirée aux autres applications. Seuls répondre et refuser, pendant la
    /// sonnerie, s'inscrivent encore.
    #[test]
    fn toggles_use_the_hook_even_with_ctrl_or_alt_and_only_ringing_registers() {
        for (ctrl, alt) in [(true, false), (false, true), (false, false)] {
            assert!(matches!(reg(1, true, "M", ctrl, alt, false), Some(Route::Passive(t)) if t.vk == 0x4D && t.ctrl == ctrl && t.alt == alt));
        }
        assert!(matches!(reg(1, true, "F9", false, false, false), Some(Route::Passive(_))));
        // Un bouton de souris : lu par la capture, avec ou sans Ctrl.
        assert!(matches!(reg(1, true, "Mouse4", true, false, false), Some(Route::Passive(t)) if t.vk == 0x05));
        assert_eq!(reg(1, true, "Copy", false, false, false), None, "touche inconnue");
        // Appel entrant : RegisterHotKey pour Ctrl+Entrée, rien pour une touche seule.
        assert!(matches!(reg(6, false, "Enter", true, false, false), Some(Route::Register(b)) if b.ctrl));
        assert_eq!(reg(6, false, "Escape", false, false, false), None, "Échap seul ne s'inscrit jamais");
        assert_eq!(reg(6, false, "Mouse4", false, false, false), None);
    }

    fn app_with(mute: &str, deaf: &str) -> App {
        let ctx = eframe::egui::Context::default();
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = App::with_context(ctx, super::super::tests::offline_boot(Box::new(Quiet), crate::state::Store::new(), images));
        app.local.prefs.audio.global_keys = true;
        app.nav.bindings.set(Action::ToggleMute, Chord::parse(mute));
        app.nav.bindings.set(Action::ToggleDeafen, Chord::parse(deaf));
        app
    }

    struct Quiet;

    impl super::super::Backend for Quiet {
        fn set_wake(&mut self, _: crate::net::Wake) {}
        fn connect(&mut self, _: crate::account::Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<crate::state::Event> {
            Vec::new()
        }
        fn send(&mut self, _: Vec<crate::state::Cmd>) {}
    }

    fn join(app: &mut App) {
        app.store.voice.me = Some(crate::state::voice::MyVoice { guild_id: None, channel_id: 5 });
    }

    /// `global_wanted` : le crochet n'est demandé que pendant un appel, quelle que soit la
    /// combinaison (Ctrl+M comme M seul, bouton de souris compris) ; hors appel rien ; réglage
    /// coupé, rien du tout. Les cinq bascules sont lues, dont mode d'entrée, streamer et tableau.
    #[test]
    fn wanted_gives_the_hook_only_during_a_call() {
        let mut app = app_with("Ctrl+M", "Mouse4");
        app.nav.bindings.set(Action::ToggleInputMode, Chord::parse("Ctrl+Alt+I"));
        app.nav.bindings.set(Action::ToggleStreamer, Chord::parse("F10"));
        app.nav.bindings.set(Action::Soundboard, Chord::parse("Ctrl+Shift+B"));
        let (reg, hook) = app.global_wanted();
        assert!(reg.is_empty(), "rien n'est plus inscrit hors sonnerie : {reg:?}");
        assert_eq!(hook, [None; TOGGLE_SLOTS], "hors appel, pas de crochet");
        join(&mut app);
        let (reg, hook) = app.global_wanted();
        assert!(reg.is_empty(), "Ctrl+M n'est plus inscrit : il reste aux autres applications");
        assert_eq!(hook[0].map(|t| (t.vk, t.ctrl)), Some((0x4D, true)));
        assert_eq!(hook[1].map(|t| t.vk), Some(0x05));
        assert_eq!(hook[2].map(|t| (t.vk, t.ctrl, t.alt)), Some((0x49, true, true)));
        assert_eq!(hook[3].map(|t| t.vk), Some(0x79), "F10");
        assert_eq!(hook[4].map(|t| (t.vk, t.ctrl, t.shift)), Some((0x42, true, true)));
        app.local.prefs.audio.global_keys = false;
        assert_eq!(app.global_wanted(), (Vec::new(), [None; TOGGLE_SLOTS]));
    }

    /// Une action sans combinaison ne demande aucune case, et la page ne s'en plaint pas.
    #[test]
    fn unset_actions_ask_for_nothing_and_stay_quiet() {
        let mut app = app_with("M", "Mouse5");
        join(&mut app);
        let (_, hook) = app.global_wanted();
        assert!(hook[2..].iter().all(Option::is_none), "mode d'entrée, streamer, tableau : sans touche par défaut");
        let states = app.global_keys_states();
        assert_eq!(states.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![Action::ToggleMute, Action::ToggleDeafen]);
        assert_eq!(states[0].1, GlobalState::Active);
        assert_eq!(states[1].1, GlobalState::Mouse);
    }

    /// Un front vu par le crochet fait l'action une fois : deux fronts, deux bascules ; la
    /// répétition d'une touche tenue n'en fait qu'un (comptée côté crochet par `was`) ; jamais
    /// de front sans touche confiée au crochet. Aucun crochet réel n'est posé.
    #[test]
    fn a_front_runs_the_action_once_per_front() {
        let _lock = crate::voice::toggle_test_lock();
        let mut app = app_with("M", "Mouse5");
        join(&mut app);
        app.global_keys_tick();
        assert_eq!(app.global_keys.hooked[0].map(|t| t.vk), Some(0x4D));
        let _ = crate::voice::take_toggles();
        let _ = app.store.take_commands();
        let mutes = |app: &mut App| app.store.take_commands().iter().filter(|c| matches!(c, crate::state::Cmd::Voice(crate::state::voice::VoiceCmd::SetMute(_)))).count();
        crate::voice::simulate_toggle(0);
        app.global_keys_tick();
        assert_eq!(mutes(&mut app), 1, "un front, une bascule");
        assert!(app.store.voice.self_mute);
        crate::voice::simulate_toggle(0);
        crate::voice::simulate_toggle(0);
        app.global_keys_tick();
        assert_eq!(mutes(&mut app), 2, "deux fronts, deux bascules");
        app.global_keys_tick();
        assert_eq!(mutes(&mut app), 0, "aucun front, aucune bascule");
        // Le micro s'inverse bien à chaque front.
        assert!(app.store.voice.self_mute);
        // Réglage coupé : ni crochet, ni bascule.
        app.local.prefs.audio.global_keys = false;
        app.global_keys_tick();
        assert_eq!(app.global_keys.hooked, [None; TOGGLE_SLOTS]);
        crate::voice::simulate_toggle(0);
        app.global_keys_tick();
        assert_eq!(mutes(&mut app), 0);
        let _ = crate::voice::take_toggles();
    }

    /// Les nouvelles bascules font leur action : mode d'entrée (appui-pour-parler et détection de
    /// la voix), mode streamer ; le tableau de sons ne s'ouvre qu'en appel.
    #[test]
    fn new_toggles_run_their_actions() {
        use crate::state::audio_prefs::InputMode;
        let _lock = crate::voice::toggle_test_lock();
        let mut app = app_with("M", "Mouse5");
        app.nav.bindings.set(Action::ToggleInputMode, Chord::parse("I"));
        app.nav.bindings.set(Action::ToggleStreamer, Chord::parse("S"));
        app.nav.bindings.set(Action::Soundboard, Chord::parse("B"));
        join(&mut app);
        app.global_keys_tick();
        let _ = crate::voice::take_toggles();
        let before = app.local.prefs.audio.mode;
        crate::voice::simulate_toggle(2);
        app.global_keys_tick();
        let after = app.local.prefs.audio.mode;
        assert_ne!(before, after, "le mode d'entrée bascule");
        assert!(matches!(after, InputMode::Voice | InputMode::PushToTalk));
        crate::voice::simulate_toggle(2);
        app.global_keys_tick();
        assert_eq!(app.local.prefs.audio.mode, before, "et revient");
        assert!(!app.local.prefs.streamer.on);
        crate::voice::simulate_toggle(3);
        app.global_keys_tick();
        assert!(app.local.prefs.streamer.on, "mode streamer activé");
        crate::voice::simulate_toggle(3);
        app.global_keys_tick();
        assert!(!app.local.prefs.streamer.on, "puis coupé");
        assert_eq!(app.calls_ui.soundboard, None);
        crate::voice::simulate_toggle(4);
        app.global_keys_tick();
        assert_eq!(app.calls_ui.soundboard, Some(5), "tableau de sons du salon de l'appel");
        crate::voice::simulate_toggle(4);
        app.global_keys_tick();
        assert_eq!(app.calls_ui.soundboard, None, "refermé par le même raccourci");
        // Appel fini entre-temps : le front d'un tableau de sons n'ouvre rien.
        app.store.voice.me = None;
        app.run_global(Action::Soundboard);
        assert_eq!(app.calls_ui.soundboard, None);
        let _ = crate::voice::take_toggles();
    }
}
