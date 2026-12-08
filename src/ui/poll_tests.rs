//! Passe de lecture des événements (`App::poll_events`) : le travail par événement
//! est regroupé en fin de passe, sans changer ce qui part ni dans quel ordre.

use super::tests::offline_boot;
use super::App;
use crate::state::model::{Channel, ChannelKind, Guild, User};
use crate::state::{Cmd, Event, Store};
use std::sync::{Arc, Mutex};

/// Connexion factice : rend les événements donnés à la première lecture, garde ce qui part.
struct Scripted {
    events: Vec<Event>,
    sent: Arc<Mutex<Vec<Cmd>>>,
}

impl super::Backend for Scripted {
    fn set_wake(&mut self, _: crate::net::Wake) {}
    fn connect(&mut self, _: crate::account::Token) {}
    fn disconnect(&mut self) {}
    fn is_connected(&self) -> bool {
        true
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn send(&mut self, cmds: Vec<Cmd>) {
        if let Ok(mut v) = self.sent.lock() {
            v.extend(cmds);
        }
    }
}

const ME: u64 = 1;

fn app_with(events: Vec<Event>) -> (App, Arc<Mutex<Vec<Cmd>>>) {
    let ctx = egui::Context::default();
    let mut guild = Guild::new(5, "Alpha".into(), Vec::new());
    guild.owner_id = Some(ME);
    let mut store = Store::new();
    store.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild], dms: Vec::new() });
    let sent = Arc::new(Mutex::new(Vec::new()));
    let images = crate::images::Images::disabled(ctx.clone());
    let app = App::with_context(ctx, offline_boot(Box::new(Scripted { events, sent: sent.clone() }), store, images));
    (app, sent)
}

fn upsert(i: u64) -> Event {
    Event::ChannelUpsert { guild_id: 5, channel: Channel { id: 5000 + i, name: format!("n{i}"), kind: ChannelKind::Text, position: 0, parent: None, overwrites: None, slowmode: 0 } }
}

/// 1 000 événements : la présence voulue n'est recalculée qu'une fois, en fin de passe.
#[test]
fn commands_are_collected_once_per_pass() {
    let (mut app, sent) = app_with(Vec::new());
    app.backend = Box::new(Scripted { events: (0..1000).map(|_| Event::ServerTime(0)).collect(), sent: sent.clone() });
    app.store.take_commands();
    app.store.probes.activity_calls.set(0);
    app.poll_events();
    assert_eq!(app.store.probes.activity_calls.get(), 1);
}

/// Magasin dont l'historique du salon 50 vient d'échouer : au retour de la connexion,
/// il redemande ce salon, et sa demande part dans l'ordre des événements.
fn store_with_failed_history() -> Store {
    use crate::state::Problem;
    let chan = Channel { id: 50, name: "général".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: None, slowmode: 0 };
    let mut guild = Guild::new(5, "Alpha".into(), vec![chan]);
    guild.owner_id = Some(ME);
    let mut store = Store::new();
    store.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild], dms: Vec::new() });
    store.select_channel(50);
    store.take_commands();
    store.apply(Event::HistoryError { channel_id: 50, before: None, after: None, error: Problem::Network("coupé".into()) });
    store
}

/// Mêmes commandes, dans le même ordre : la passe vide la boîte une fois, après la boucle,
/// comme un magasin jumeau dont on la vide après chaque événement.
#[test]
fn pass_sends_the_same_commands_in_the_same_order() {
    use crate::state::Status;
    let events = || vec![Event::Status(Status::Resuming), Event::ServerTime(0), Event::Status(Status::Connected), Event::ServerTime(0)];
    let mut twin = store_with_failed_history();
    let mut expected = Vec::new();
    for e in events() {
        twin.apply(e);
        expected.extend(twin.take_commands());
    }
    assert!(expected.iter().any(|c| matches!(c, Cmd::History { channel_id: 50, before: None })), "{expected:?}");

    let ctx = egui::Context::default();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let images = crate::images::Images::disabled(ctx.clone());
    let mut app = App::with_context(ctx, offline_boot(Box::new(Scripted { events: events(), sent: sent.clone() }), store_with_failed_history(), images));
    app.poll_events();
    let got = std::mem::take(&mut *sent.lock().expect("verrou"));
    assert_eq!(got, expected);
}

/// 50 CHANNEL_UPDATE d'une même passe : un seul recalcul du serveur et du compte des non-lus ;
/// les salons sont tous connus ensuite.
#[test]
fn channel_burst_in_one_pass_recomputes_once() {
    let (mut app, _sent) = app_with((0..50).map(upsert).collect());
    app.store.probes.recomputes.set(0);
    app.store.probes.unread_rebuilds.set(0);
    app.poll_events();
    assert_eq!((app.store.probes.recomputes.get(), app.store.probes.unread_rebuilds.get()), (1, 1));
    assert!(app.store.channel_perms(5049).is_some());
    // Un autre événement au milieu lit les permissions : refaites avant lui.
    let (mut app, _sent) = app_with(vec![upsert(0), Event::ServerTime(0), upsert(1)]);
    app.store.probes.recomputes.set(0);
    app.poll_events();
    assert_eq!(app.store.probes.recomputes.get(), 2);
}
