//! Raccourcis globaux (F22, lot L118) : « Couper le micro » et « Couper le
//! casque » depuis n'importe quelle application, avec les combinaisons de
//! `keys.toml`. Réglage de cet ordinateur (`[voix] raccourcis_globaux`),
//! coupé par défaut.
//!
//! Deux chemins, choisis par combinaison :
//! - avec Ctrl, Alt ou une touche de fonction : `RegisterHotKey`
//!   (`platform::hotkeys`) ; la combinaison n'arrive plus aux autres applications ;
//! - une touche seule, Maj + touche ou un bouton de souris : lecture passive
//!   par le crochet partagé de `voice::ptt_hook`, qui ne retient rien : la
//!   frappe continue vers les autres applications. Un bouton de souris n'agit
//!   que pendant un appel (la capture de l'appel le lit ; aucun sondage hors appel).

use super::App;
use crate::platform::hotkeys::{self, Binding, Hotkeys};
use crate::state::keys::Action;
use crate::state::voice_msg::PttKey;
use crate::voice::ptt_keys::{self, Target, Toggles};

/// Actions qui peuvent être globales, dans l'ordre de leurs numéros. Les
/// [`ALWAYS`] premières le sont en permanence ; les suivantes (appel entrant)
/// seulement pendant qu'un appel sonne, pour ne pas retirer leur combinaison
/// (Ctrl+Entrée par défaut) aux autres applications le reste du temps.
const ACTIONS: [Action; 4] = [Action::ToggleMute, Action::ToggleDeafen, Action::AnswerCall, Action::DeclineCall];
const ALWAYS: usize = 2;

#[derive(Default)]
pub(super) struct GlobalKeys {
    /// Combinaisons inscrites (ou tentées), et le fil qui les tient.
    held: Option<(Vec<Binding>, Option<Hotkeys>)>,
    /// Touches confiées au crochet partagé (micro, casque).
    hooked: Toggles,
}

/// Ce que la page des réglages dit d'une action globale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GlobalState {
    Active,
    /// Aucune touche valable réglée pour cette action.
    Unsuitable,
    /// Déjà prise par une autre application.
    Refused,
    /// Touche seule (ou Maj + touche) lue passivement : elle reste transmise aux autres applications.
    Passive,
    /// Bouton de souris : agit pendant un appel.
    Mouse,
}

/// Comment une action est rendue globale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    /// `RegisterHotKey`.
    Register(Binding),
    /// Lecture passive par le crochet.
    Passive(Target),
}

/// Chemin d'une combinaison (`id` : numéro de l'action) : `RegisterHotKey` si
/// elle comporte Ctrl, Alt ou une touche de fonction (comme avant), sinon la
/// lecture passive. `None` : touche inconnue.
pub(super) fn route(id: i32, key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Route> {
    let vk = ptt_keys::vk_of_ptt(key)?;
    if !ptt_keys::is_mouse(vk)
        && let Some(vk) = ptt_keys::vk_of(key)
    {
        let b = Binding { id, vk, ctrl, alt, shift };
        if b.safe() {
            return Some(Route::Register(b));
        }
    }
    ptt_keys::target(&PttKey { key, ctrl, alt, shift }).map(Route::Passive)
}

impl App {
    /// Chemin de chaque action globale d'après `keys.toml` (sans tenir compte de l'appel).
    fn global_routes(&self) -> impl Iterator<Item = (usize, Option<Route>)> + '_ {
        ACTIONS.iter().enumerate().map(|(i, a)| (i, self.nav.bindings.get(*a).and_then(|c| route(i as i32 + 1, &c.key, c.ctrl, c.alt, c.shift))))
    }

    /// Combinaisons à inscrire, et touches à confier au crochet, d'après le
    /// réglage et `keys.toml`.
    fn global_wanted(&self) -> (Vec<Binding>, Toggles) {
        let mut hook: Toggles = [None; 2];
        if !self.local.prefs.audio.global_keys {
            return (Vec::new(), hook);
        }
        let ringing = !self.store.incoming_calls().is_empty();
        let in_call = self.store.voice.me.is_some();
        let mut register = Vec::new();
        for (i, r) in self.global_routes() {
            if i >= ALWAYS && !ringing {
                continue;
            }
            match r {
                Some(Route::Register(b)) => register.push(b),
                // Seules les deux bascules passent par le crochet ; un bouton de souris seulement en appel.
                Some(Route::Passive(t)) if i < ALWAYS && (in_call || !ptt_keys::is_mouse(t.vk)) => hook[i] = Some(t),
                _ => {}
            }
        }
        (register, hook)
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
        // Repris à chaque passage (deux atomiques) : un front compté juste avant que la
        // case soit retirée (réglage coupé, fin d'appel pour un bouton de souris) est
        // jeté, il ne déclenche pas de bascule fantôme à la prochaine activation.
        let fronts = crate::voice::take_toggles();
        if self.global_keys.hooked.iter().any(Option::is_some) {
            for (i, n) in fronts.into_iter().enumerate() {
                if self.global_keys.hooked[i].is_some() {
                    for _ in 0..n {
                        self.run_action(ACTIONS[i]);
                    }
                }
            }
        }
    }

    /// État de chaque action globale, pour la page des réglages (réglage en service).
    pub(super) fn global_keys_states(&self) -> Vec<(Action, GlobalState)> {
        let held = self.global_keys.held.as_ref();
        self.global_routes()
            .take(ALWAYS)
            .map(|(i, r)| {
                let id = i as i32 + 1;
                let state = match r {
                    Some(Route::Register(_)) => match held {
                        Some((want, keys)) if want.iter().any(|b| b.id == id) => match keys {
                            Some(k) if !k.refused.contains(&id) => GlobalState::Active,
                            _ => GlobalState::Refused,
                        },
                        _ => GlobalState::Unsuitable,
                    },
                    Some(Route::Passive(t)) if ptt_keys::is_mouse(t.vk) => GlobalState::Mouse,
                    Some(Route::Passive(_)) => GlobalState::Passive,
                    None => GlobalState::Unsuitable,
                };
                (ACTIONS[i], state)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::keys::Chord;

    fn reg(id: i32, key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Route> {
        route(id, key, ctrl, alt, shift)
    }

    /// Ctrl+M reste inscrit comme avant ; M seul, Maj + M et un bouton de souris vont au crochet.
    #[test]
    fn routes_follow_the_old_rule_and_add_the_passive_path() {
        assert!(matches!(reg(1, "M", true, false, false), Some(Route::Register(b)) if b.vk == 0x4D && b.ctrl));
        assert!(matches!(reg(1, "F9", false, false, false), Some(Route::Register(_))), "touche de fonction : comme avant");
        assert!(matches!(reg(1, "M", false, true, false), Some(Route::Register(_))));
        assert_eq!(reg(1, "M", false, false, false), Some(Route::Passive(Target { vk: 0x4D, ctrl: false, alt: false, shift: false })));
        assert_eq!(reg(1, "M", false, false, true), Some(Route::Passive(Target { vk: 0x4D, ctrl: false, alt: false, shift: true })));
        // Un bouton de souris n'est jamais inscrit, même avec Ctrl (RegisterHotKey ne le sait pas).
        assert!(matches!(reg(1, "Mouse4", false, false, false), Some(Route::Passive(t)) if t.vk == 0x05));
        assert!(matches!(reg(1, "Mouse4", true, false, false), Some(Route::Passive(_))));
        assert_eq!(reg(1, "Copy", false, false, false), None, "touche inconnue");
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

    /// `global_wanted` : la bascule du micro sur Ctrl+M est inscrite, sur M seul elle va au
    /// crochet ; un bouton de souris n'est confié au crochet que pendant un appel ; le
    /// réglage coupé ne demande rien.
    #[test]
    fn wanted_splits_between_register_and_hook() {
        let mut app = app_with("Ctrl+M", "Mouse4");
        let (reg, hook) = app.global_wanted();
        assert_eq!(reg.len(), 1);
        assert_eq!(reg[0].id, 1);
        assert_eq!(hook, [None, None], "bouton de souris : pas de crochet hors appel");
        app.nav.bindings.set(Action::ToggleMute, Chord::parse("M"));
        let (reg, hook) = app.global_wanted();
        assert!(reg.is_empty());
        assert_eq!(hook[0].map(|t| t.vk), Some(0x4D));
        assert_eq!(hook[1], None);
        // En appel, le bouton de souris est lu (par la capture de l'appel).
        app.store.voice.me = Some(crate::state::voice::MyVoice { guild_id: None, channel_id: 5 });
        assert_eq!(app.global_wanted().1[1].map(|t| t.vk), Some(0x05));
        // Réglage coupé : rien du tout.
        app.local.prefs.audio.global_keys = false;
        assert_eq!(app.global_wanted(), (Vec::new(), [None, None]));
    }

    /// Un front vu par le crochet fait l'action une fois : deux fronts, deux bascules ; la
    /// répétition d'une touche tenue n'en fait qu'un (comptée côté crochet par `was`) ; jamais
    /// de front sans touche confiée au crochet. Aucun crochet réel n'est posé.
    #[test]
    fn a_front_runs_the_action_once_per_front() {
        let _lock = crate::voice::toggle_test_lock();
        let mut app = app_with("M", "Mouse5");
        // Hors appel : la touche M est au crochet, le bouton non.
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
        assert_eq!(app.global_keys.hooked, [None, None]);
        crate::voice::simulate_toggle(0);
        app.global_keys_tick();
        assert_eq!(mutes(&mut app), 0);
        let _ = crate::voice::take_toggles();
    }
}
