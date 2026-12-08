//! Appels chiffrés de bout en bout essayés en entier (lot L114) : de vraies
//! sessions DAVE dans de vraies connexions vocales (WebSocket, UDP, reprise),
//! face à une salle simulée qui relaie les paquets tels quels (elle ne voit
//! jamais le clair) avec des pertes à graine fixe, sans périphérique ni
//! réseau. Le simulateur de passerelle DAVE est celui des essais internes
//! (fonctionnalité `essais-dave`). Il prouve la cohérence de Ferrocord avec
//! lui-même sur toute la chaîne, pas l'accord avec Discord.
//!
//! Chaque essai a une limite de temps de 30 s et aucune horloge murale
//! n'est lue : on attend des événements, pas des durées.

use crate::support::salle::*;
use crate::support::voice::config;
use crate::support::within;
use ferrocord::net::voice::{
    self,
    dave::sim::{h264_frame, Partagee},
    e2ee::EndToEnd,
    rtp, CloseReason, ConnKind, VoiceCtl, VoiceEvent,
};
use ferrocord::video::{Codec, EncodedFrame};
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

const A: u64 = 41_771_983_423_143_937;
const B: u64 = 41_771_983_423_143_938;
const C: u64 = 41_771_983_423_143_939;

/// Début de chaque trame Opus d'essai : motif reconnaissable dans un paquet relayé.
const MARQUE: &[u8] = b"OPUS-EN-CLAIR-L114-";

/// Trame Opus d'essai numéro `id` : motif, numéro, puis un corps qui en dépend.
fn trame(id: u32) -> Vec<u8> {
    let mut t = MARQUE.to_vec();
    t.extend_from_slice(&id.to_be_bytes());
    t.extend((0..40u32).map(|i| (i.wrapping_mul(7).wrapping_add(id) & 0xFF) as u8));
    t
}

fn id_de(opus: &[u8]) -> Option<u32> {
    let rest = opus.strip_prefix(MARQUE)?;
    let id = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
    (opus == trame(id).as_slice()).then_some(id)
}

/// Ce qu'un membre a vu passer, rempli par la tâche qui vide ses événements.
#[derive(Default)]
struct Vu {
    /// Trames Opus reçues, par expéditeur (numéros, dans l'ordre d'arrivée).
    audio: HashMap<u64, Vec<u32>>,
    /// Trames Opus reçues qui ne sont pas celles d'origine.
    audio_alteree: usize,
    videos: Vec<(u64, EncodedFrame)>,
    resumed: usize,
    reconnecting: usize,
    loss: u32,
    closed: Option<CloseReason>,
    e2e: Option<EndToEnd>,
}

struct Membre {
    uid: u64,
    tx: mpsc::Sender<VoiceCtl>,
    dave: Partagee,
    vu: Arc<Mutex<Vu>>,
    changed: watch::Sender<u64>,
}

async fn collecte(mut rx: mpsc::Receiver<VoiceEvent>, vu: Arc<Mutex<Vu>>, changed: watch::Sender<u64>) {
    while let Some(e) = rx.recv().await {
        {
            let Ok(mut v) = vu.lock() else { return };
            match e {
                VoiceEvent::Audio { user_id, opus, .. } => {
                    if opus.as_slice() != rtp::SILENCE.as_slice() {
                        match id_de(&opus) {
                            Some(id) => v.audio.entry(user_id).or_default().push(id),
                            None => v.audio_alteree += 1,
                        }
                    }
                }
                VoiceEvent::Video { user_id, frame } => v.videos.push((user_id, frame)),
                VoiceEvent::Resumed => v.resumed += 1,
                VoiceEvent::Reconnecting => v.reconnecting += 1,
                VoiceEvent::VideoLoss(n) => v.loss += n,
                VoiceEvent::Closed(r) => v.closed = Some(r),
                VoiceEvent::EndToEnd(s) => v.e2e = Some(s),
                _ => {}
            }
        }
        changed.send_modify(|n| *n += 1);
    }
}

/// Un membre entre dans la salle : vraie session DAVE, vraie connexion vocale.
fn entrer(salle: &Salle, uid: u64) -> Membre {
    let dave = Partagee::new(uid, salle.params(uid).dave_group_id());
    salle.attach(uid, &dave);
    let (tx, rx) = voice::spawn_with(&tokio::runtime::Handle::current(), salle.params(uid), Box::new(dave.clone()), config());
    let vu = Arc::new(Mutex::new(Vu::default()));
    let (changed, _) = watch::channel(0u64);
    tokio::spawn(collecte(rx, vu.clone(), changed.clone()));
    Membre { uid, tx, dave, vu, changed }
}

impl Membre {
    fn vu(&self) -> std::sync::MutexGuard<'_, Vu> {
        self.vu.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Attend que la condition soit vraie ; elle est réévaluée à chaque événement du membre.
    async fn attendre(&self, quoi: &str, cond: impl Fn(&Membre) -> bool) {
        let mut rx = self.changed.subscribe();
        within(quoi, async {
            while !cond(self) {
                if rx.changed().await.is_err() {
                    panic!("connexion arrêtée en attendant : {quoi}");
                }
            }
        })
        .await;
    }

    async fn dire(&self, id: u32) {
        let _ = self.tx.send(VoiceCtl::Opus(trame(id))).await;
    }

    fn entendu(&self, de: u64) -> BTreeSet<u32> {
        self.vu().audio.get(&de).map(|v| v.iter().copied().collect()).unwrap_or_default()
    }

    fn epoque(&self) -> u64 {
        self.dave.session().epoch()
    }

    /// Clé d'envoi en place : le chiffrement de bout en bout est en vigueur.
    fn chiffre(&self) -> bool {
        self.dave.session().is_encrypting()
    }

    async fn partir(&self) {
        let _ = self.tx.send(VoiceCtl::Disconnect).await;
        self.attendre("fin de la connexion", |m| m.vu().closed.is_some()).await;
    }
}

/// `de` parle (numéros à partir de `base`) jusqu'à ce que chacun des `vers` ait entendu au moins `n` de ces trames.
async fn sonde(de: &Membre, vers: &[&Membre], base: u32, n: usize) {
    let fin = base + 100_000;
    let mut id = base;
    within("la parole n'arrive pas", async {
        loop {
            if vers.iter().all(|m| m.entendu(de.uid).range(base..fin).count() >= n) {
                return;
            }
            de.dire(id).await;
            id += 1;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// Parole continue : une trame toutes les 10 ms, jusqu'à l'arrêt. Rend le dernier numéro envoyé.
struct Parleur {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<u32>,
}

fn parler(de: &Membre) -> Parleur {
    let (stop, mut done) = watch::channel(false);
    let tx = de.tx.clone();
    let task = tokio::spawn(async move {
        let mut id = 0u32;
        loop {
            if tx.send(VoiceCtl::Opus(trame(id))).await.is_err() {
                return id;
            }
            id += 1;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                _ = done.changed() => return id,
            }
        }
    });
    Parleur { stop, task }
}

impl Parleur {
    async fn arreter(self) -> u32 {
        let _ = self.stop.send(true);
        self.task.await.unwrap_or(0)
    }
}

/// Trames perdues entre la première et la dernière reçues (les premières, avant
/// la clé, et les dernières, encore en vol à l'arrêt, ne comptent pas).
fn perdues(m: &Membre, de: u64, jusqu_a: u32) -> usize {
    let got: BTreeSet<u32> = m.entendu(de).into_iter().filter(|i| *i < 50_000).collect();
    let (Some(&first), Some(&last)) = (got.first(), got.last()) else { return usize::MAX };
    let last = last.min(jusqu_a.saturating_sub(3));
    (first..=last).filter(|i| !got.contains(i)).count()
}

/// Attend que tous soient dans la même époque, chiffrés, que chacun ait exécuté
/// la transition (sa clé d'envoi est en place) et que la salle n'attende plus personne.
/// Sondé à courts intervalles : l'exécution d'une transition ne produit pas d'événement.
async fn groupe_etabli(salle: &Salle, membres: &[&Membre], epoque: u64) {
    within("groupe établi", async {
        loop {
            let prets = membres.iter().all(|m| m.epoque() == epoque && m.chiffre() && m.dave.transitions_en_attente() == 0);
            if prets && salle.waiting_for() == 0 && salle.held() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}


/// Essai borné à 30 s, quoi qu'il arrive.
async fn borne(fut: impl Future<Output = ()>) {
    if tokio::time::timeout(Duration::from_secs(30), fut).await.is_err() {
        panic!("essai trop long (30 s)");
    }
}

#[tokio::test]
async fn appel_a_deux_chiffre_de_bout_en_bout() {
    borne(async {
        let salle = Salle::start(ConnKind::Voice).await;
        salle.watch_plain(MARQUE);
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        assert_eq!(a.dave.session().call_code(), b.dave.session().call_code(), "même code d'appel");
        assert!(a.dave.session().call_code().is_some());

        // A parle : B reçoit la trame d'origine, déchiffrée ; A reçoit celle de B.
        sonde(&a, &[&b], 0, 20).await;
        sonde(&b, &[&a], 50_000, 20).await;
        assert_eq!(b.vu().audio_alteree + a.vu().audio_alteree, 0, "trame altérée");
        assert_eq!(b.dave.session().end_to_end(), EndToEnd::On(1));

        // Le serveur n'a rien vu en clair, et il a bien relayé (le détecteur n'est pas aveugle).
        let r = salle.relais();
        assert!(r.relayed >= 40, "paquets relayés : {r:?}");
        assert_eq!(r.leaks, 0, "une trame Opus est passée en clair par le relais : {r:?}");
        assert_eq!(salle.invalid_reports(), 0);
        a.partir().await;
        b.partir().await;
    })
    .await;
}

#[tokio::test]
async fn arrivee_et_depart_en_cours_de_parole() {
    borne(async {
        let salle = Salle::start(ConnKind::Voice).await;
        salle.watch_plain(MARQUE);
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        let parleur = parler(&a);
        sonde(&a, &[&b], 900_000, 10).await;

        // C arrive pendant que A parle : nouvelle époque pour tous.
        let c = entrer(&salle, C);
        groupe_etabli(&salle, &[&a, &b, &c], 2).await;
        c.attendre("C entend A", |c| !c.entendu(A).is_empty()).await;
        sonde(&c, &[&a, &b], 100_000, 10).await;

        // B part : A et C passent à l'époque 3 et s'entendent encore.
        b.partir().await;
        groupe_etabli(&salle, &[&a, &c], 3).await;
        sonde(&c, &[&a], 200_000, 10).await;
        sonde(&a, &[&c], 300_000, 10).await;

        let dernier = parleur.arreter().await;
        // Au plus 10 trames perdues chez chacun à chaque transition (deux ici).
        assert!(perdues(&b, A, dernier) <= 10, "B a perdu {} trames", perdues(&b, A, dernier));
        assert!(perdues(&c, A, dernier) <= 10, "C a perdu {} trames", perdues(&c, A, dernier));
        assert_eq!(salle.relais().leaks, 0);
        assert_eq!(salle.invalid_reports(), 0);
        for m in [&a, &b, &c] {
            assert_eq!(m.vu().audio_alteree, 0);
        }
        a.partir().await;
        c.partir().await;
    })
    .await;
}

#[tokio::test]
async fn passage_au_transport_seul_puis_retour_a_dave() {
    borne(async {
        let salle = Salle::start(ConnKind::Voice).await;
        salle.watch_plain(MARQUE);
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        let parleur = parler(&a);
        sonde(&a, &[&b], 900_000, 10).await;
        assert_eq!(salle.relais().leaks, 0);

        // Retour au chiffrement de transport seul : le son continue, et le relais le voit en clair.
        salle.downgrade();
        for m in [&a, &b] {
            m.attendre("transport seul", |m| m.dave.session().end_to_end() == EndToEnd::Off).await;
        }
        sonde(&a, &[&b], 100_000, 10).await;
        sonde(&b, &[&a], 200_000, 10).await;
        assert!(salle.relais().leaks > 0, "en transport seul, le relais devrait voir le clair");

        // Retour à DAVE : un groupe neuf, le son continue.
        salle.upgrade();
        groupe_etabli(&salle, &[&a, &b], 1).await;
        sonde(&a, &[&b], 300_000, 10).await;
        sonde(&b, &[&a], 400_000, 10).await;
        let dernier = parleur.arreter().await;
        // La parole continue de A ne s'interrompt pas plus que les transitions annoncées.
        assert!(perdues(&b, A, dernier) <= 10, "B a perdu {} trames", perdues(&b, A, dernier));
        assert_eq!(salle.invalid_reports(), 0);
        assert_eq!(b.vu().audio_alteree + a.vu().audio_alteree, 0);
        a.partir().await;
        b.partir().await;
    })
    .await;
}

#[tokio::test]
async fn commit_illisible_signale_et_membre_reintegre() {
    borne(async {
        let salle = Salle::start(ConnKind::Voice).await;
        salle.watch_plain(MARQUE);
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        sonde(&a, &[&b], 0, 5).await;

        // Le serveur abîme le Commit que reçoit B quand C arrive.
        salle.corrupt_next_commit(B);
        let c = entrer(&salle, C);
        within("B signale le Commit illisible", async {
            while salle.invalid_reports() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert_eq!(salle.invalid_reports(), 1, "un seul signalement (op 31)");

        // B est retiré puis réintégré par Welcome : tous dans la même époque, chiffrés.
        let epoque = 3;
        groupe_etabli(&salle, &[&a, &b, &c], epoque).await;
        assert_eq!(a.dave.session().call_code(), b.dave.session().call_code(), "même groupe");
        assert_eq!(a.dave.session().call_code(), c.dave.session().call_code());

        // Le son revient chez B, et chez tous.
        sonde(&a, &[&b, &c], 100_000, 10).await;
        sonde(&b, &[&a, &c], 200_000, 10).await;
        sonde(&c, &[&a, &b], 300_000, 10).await;
        assert_eq!(salle.relais().leaks, 0);
        for m in [&a, &b, &c] {
            assert_eq!(m.vu().audio_alteree, 0);
        }
        a.partir().await;
        b.partir().await;
        c.partir().await;
    })
    .await;
}

/// Image d'essai, avec ses codes de début tels qu'ils ressortent du chiffrement.
fn image(i: u32) -> Vec<u8> {
    let mut f = h264_frame(i as u8, 12_000 + (i as usize) * 61);
    f.splice(16..19, [0, 0, 0, 1]);
    f
}

#[tokio::test]
async fn direct_regarde_avec_des_pertes() {
    borne(async {
        let salle = Salle::start(ConnKind::Stream { stream_key: format!("guild:{}:{}:{A}", crate::support::voice::GUILD, crate::support::voice::CHANNEL) }).await;
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        let _ = a.tx.send(VoiceCtl::VideoState { active: true, width: 1280, height: 720, fps: 30 }).await;
        let n = 44u32;
        let envoyer = |i: u32| {
            let tx = a.tx.clone();
            async move {
                let frame = EncodedFrame { codec: Codec::H264, keyframe: true, ts90k: 90_000 + i * 3000, data: image(i) };
                let _ = tx.send(VoiceCtl::Video(frame)).await;
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
        };
        // Le récepteur se cale sur la fin d'une image : les toutes premières, sans perte, servent à cela
        // (elles sont abandonnées volontairement, et comptées).
        for i in 0..4 {
            envoyer(i).await;
        }
        b.attendre("B reçoit des images", |b| !b.vu().videos.is_empty()).await;
        // 5 % de pertes de A vers B : les NACK de B font renvoyer les paquets.
        salle.set_loss(A, B, 50);
        for i in 4..n {
            envoyer(i).await;
        }
        // Attend la fin des renvois : plus d'image nouvelle depuis un moment.
        let mut rx = b.changed.subscribe();
        loop {
            let avant = b.vu().videos.len();
            if avant >= n as usize {
                break;
            }
            if tokio::time::timeout(Duration::from_millis(1500), rx.changed()).await.is_err() && b.vu().videos.len() == avant {
                break;
            }
        }
        let recues = b.vu().videos.clone();
        let mut vues = BTreeSet::new();
        for (user, frame) in &recues {
            assert_eq!(*user, A);
            let i = (frame.ts90k - 90_000) / 3000;
            assert_eq!(frame.data, image(i), "image {i} différente de l'original");
            assert!(vues.insert(i), "image {i} reçue deux fois");
        }
        let r = salle.relais();
        let premiere = *vues.first().unwrap_or(&n);
        let manquantes: Vec<u32> = (premiere..n).filter(|i| !vues.contains(i)).collect();
        assert!(premiere <= 3, "trop d'images abandonnées au calage : {premiere}");
        assert!(r.dropped > 0, "aucune perte simulée : {r:?}");
        assert!(a.vu().loss > 0, "A n'a reçu aucun NACK de B malgré {} pertes", r.dropped);
        assert!(manquantes.is_empty(), "images jamais reçues après le calage : {manquantes:?} ({r:?})");
        a.partir().await;
        b.partir().await;
    })
    .await;
}

#[tokio::test]
async fn reprise_pendant_une_transition() {
    borne(async {
        let salle = Salle::start(ConnKind::Voice).await;
        salle.watch_plain(MARQUE);
        let (a, b) = (entrer(&salle, A), entrer(&salle, B));
        groupe_etabli(&salle, &[&a, &b], 1).await;
        let parleur = parler(&a);
        sonde(&a, &[&b], 900_000, 10).await;

        // C arrive : la transition est annoncée (Commit, Welcome) mais son exécution est retenue.
        salle.hold_transitions(true);
        let c = entrer(&salle, C);
        within("transition annoncée à tous", async {
            while salle.held() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        // La WebSocket de B tombe entre l'annonce et l'exécution ; l'exécution part pendant la coupure.
        salle.cut(B);
        b.attendre("coupure vue par B", |m| m.vu().reconnecting > 0).await;
        salle.hold_transitions(false);
        b.attendre("reprise de B", |m| m.vu().resumed > 0).await;

        groupe_etabli(&salle, &[&a, &b, &c], 2).await;
        // Après la reprise, B déchiffre de nouveau, et chacun entend les autres.
        sonde(&a, &[&b, &c], 100_000, 10).await;
        sonde(&b, &[&a, &c], 200_000, 10).await;
        sonde(&c, &[&a, &b], 300_000, 10).await;
        parleur.arreter().await;
        assert_eq!(salle.relais().leaks, 0);
        assert_eq!(salle.invalid_reports(), 0);
        for m in [&a, &b, &c] {
            assert_eq!(m.vu().audio_alteree, 0);
        }
        a.partir().await;
        b.partir().await;
        c.partir().await;
    })
    .await;
}
