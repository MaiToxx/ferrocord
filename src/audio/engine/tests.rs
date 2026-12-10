//! Tests du moteur entier (le codec, le tampon et le limiteur ont les leurs).

use super::*;
use std::sync::{Arc, Mutex};

pub(crate) fn sine(freq: f32, amp: f32, start: usize, n: usize) -> Vec<f32> {
    (start..start + n)
        .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SAMPLE_RATE as f32).sin())
        .collect()
}

fn corr_at(a: &[f32], b: &[f32], lag: usize) -> f32 {
    let n = a.len().min(b.len().saturating_sub(lag));
    let (mut ab, mut aa, mut bb) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..n {
        let (x, y) = (a[i] as f64, b[i + lag] as f64);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa > 0.0 && bb > 0.0 { (ab / (aa * bb).sqrt()) as f32 } else { 0.0 }
}

/// Meilleure corrélation normalisée de `b` décalé de 0..max_lag par rapport à
/// `a` (recherche grossière par pas de 8, puis fine autour du meilleur).
pub(crate) fn best_corr(a: &[f32], b: &[f32], max_lag: usize) -> f32 {
    let lags = (0..max_lag).filter(|l| b.len() >= l + a.len());
    let coarse = lags.step_by(8).map(|l| (l, corr_at(a, b, l))).fold((0, f32::MIN), |m, x| if x.1 > m.1 { x } else { m });
    (coarse.0.saturating_sub(8)..coarse.0 + 8)
        .filter(|l| b.len() >= l + a.len())
        .map(|l| corr_at(a, b, l))
        .fold(coarse.1, f32::max)
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// Paquets Opus d'un sinus, une trame chacun.
fn packets(freq: f32, amp: f32, frames: usize) -> Vec<Vec<u8>> {
    let mut enc = VoiceEncoder::new().unwrap();
    (0..frames).map(|i| enc.encode(&sine(freq, amp, i * FRAME, FRAME)).unwrap()).collect()
}

/// Reçoit un paquet par trame jouée (comme en vrai) et rend toute la sortie stéréo.
fn play(e: &mut Engine, streams: &[(u64, &[Vec<u8>])], frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * FRAME * 2];
    for (i, chunk) in out.chunks_mut(FRAME * 2).enumerate() {
        for (user, pk) in streams {
            if let Some(p) = pk.get(i) {
                e.receive(*user, i as u16, (i * FRAME) as u32, p);
            }
        }
        e.pull_playback(chunk);
    }
    out
}

fn left(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks(2).map(|s| s[0]).collect()
}

#[test]
fn aller_retour_par_le_moteur() {
    let mut tx = Engine::new();
    tx.set_gate(Gate::Voice { auto: false, threshold_db: -60.0 });
    let src = sine(440.0, 0.5, 0, FRAME * 80);
    // Morceaux de taille quelconque, comme un périphérique.
    let frames: Vec<Vec<u8>> = src.chunks(441).flat_map(|c| tx.push_capture(c)).collect();
    assert_eq!(frames.len(), 80);
    assert!(tx.speaking_now());

    let mut rx = Engine::new();
    let out = left(&play(&mut rx, &[(7, &frames)], 80));
    let c = best_corr(&src[FRAME * 10..FRAME * 30], &out[FRAME * 10..], FRAME * 14);
    assert!(c > 0.95, "corrélation {c}");
}

#[test]
fn volume_muet_et_sourdine() {
    let pk = packets(300.0, 0.3, 60);
    let base = play(&mut Engine::new(), &[(1, &pk)], 60);
    assert!(rms(&base[FRAME * 2 * 20..]) > 0.1);

    for v in [0.0f32, 0.5, 2.0] {
        let mut e = Engine::new();
        e.set_user_volume(1, v);
        let out = play(&mut e, &[(1, &pk)], 60);
        let worst = out.iter().zip(&base).map(|(o, b)| (o - b * v).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-4, "volume {v} : écart {worst}");
    }
    // Hors bornes : ramené à 0..=2.
    let mut e = Engine::new();
    e.set_user_volume(1, 9.0);
    let out = play(&mut e, &[(1, &pk)], 60);
    assert!((rms(&out) / rms(&base) - 2.0).abs() < 1e-3);

    let mut e = Engine::new();
    e.set_user_muted(1, true);
    assert!(play(&mut e, &[(1, &pk)], 60).iter().all(|x| *x == 0.0));

    let mut e = Engine::new();
    e.set_deafened(true);
    assert!(play(&mut e, &[(1, &pk)], 60).iter().all(|x| *x == 0.0));
}

/// Voix prioritaire : tant qu'une personne parle avec le drapeau 4, les autres voix sont baissées du
/// facteur fixe, la sienne reste intacte ; le drapeau retiré (ou la personne partie), tout revient.
/// Une personne rendue muette pour moi ne baisse personne.
#[test]
fn voix_prioritaire_baisse_les_autres() {
    let a = packets(300.0, 0.2, 60);
    let b = packets(500.0, 0.2, 60);
    let alone_a = play(&mut Engine::new(), &[(1, &a)], 60);
    let alone_b = play(&mut Engine::new(), &[(2, &b)], 60);
    let both = |e: &mut Engine| play(e, &[(1, &a), (2, &b)], 60);

    // Personne n'est prioritaire : la somme habituelle.
    let plain = both(&mut Engine::new());
    // 2 est prioritaire : 1 est baissée, 2 reste telle quelle (au bout du glissement de 20 ms).
    let mut e = Engine::new();
    e.play.set_user_priority(2, true);
    let out = both(&mut e);
    let tail = FRAME * 2 * 20..;
    let worst = out[tail.clone()].iter().zip(alone_a[tail.clone()].iter().zip(&alone_b[tail.clone()])).map(|(m, (x, y))| (m - x * PRIORITY_DUCK - y).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-3, "écart {worst}");
    assert!(rms(&out[tail.clone()]) < rms(&plain[tail.clone()]), "plus bas qu'à l'ordinaire");

    // Drapeau retiré : comme avant.
    let mut e = Engine::new();
    e.play.set_user_priority(2, true);
    e.play.set_user_priority(2, false);
    assert_eq!(both(&mut e), plain);
    // Retiré par la remise à zéro d'une connexion reprise.
    let mut e = Engine::new();
    e.play.set_user_priority(2, true);
    e.play.clear_priority();
    assert_eq!(both(&mut e), plain);
    // Prioritaire mais muet pour moi : personne n'est baissé.
    let mut e = Engine::new();
    e.play.set_user_priority(2, true);
    e.set_user_muted(2, true);
    assert!(!e.play.priority_active());
    let out = both(&mut e);
    let worst = out.iter().zip(&alone_a).map(|(m, x)| (m - x).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-4, "la voix 1 reste entière : {worst}");
    // Borné : au-delà du plafond, la liste ne grossit plus.
    let mut e = Engine::new();
    for u in 0..64 {
        e.play.set_user_priority(u, true);
    }
    assert!(e.play.priority.len() <= MAX_PRIORITY);
}

/// Volume à 200 % et égaliseur poussé à fond : le limiteur, placé après
/// eux, garde la sortie sous la saturation.
#[test]
fn amplification_et_egaliseur_ne_saturent_pas() {
    let pk = packets(300.0, 0.8, 60);
    let mut e = Engine::new();
    e.set_user_volume(1, 2.0);
    e.play.set_eq([12, 12, 12]);
    let out = play(&mut e, &[(1, &pk)], 60);
    assert!(rms(&out[FRAME * 2 * 20..]) > 0.2);
    assert!(out.iter().all(|x| x.abs() < 1.0), "crête {}", out.iter().fold(0.0f32, |m, x| m.max(x.abs())));
    // À plat, l'égaliseur ne touche à rien.
    let base = play(&mut Engine::new(), &[(1, &pk)], 60);
    let mut flat = Engine::new();
    flat.play.set_eq([0; 3]);
    assert_eq!(play(&mut flat, &[(1, &pk)], 60), base);
}

#[test]
fn mixage_somme_les_voix_et_limite() {
    let a = packets(300.0, 0.2, 40);
    let b = packets(500.0, 0.2, 40);
    let oa = play(&mut Engine::new(), &[(1, &a)], 40);
    let ob = play(&mut Engine::new(), &[(2, &b)], 40);
    let both = play(&mut Engine::new(), &[(1, &a), (2, &b)], 40);
    let worst = both.iter().zip(oa.iter().zip(&ob)).map(|(m, (x, y))| (m - x - y).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-4, "écart {worst}");

    // Quatre voix fortes à 200 % : jamais d'écrêtage.
    let loud = packets(300.0, 0.9, 40);
    let mut e = Engine::new();
    for u in 1..=4 {
        e.set_user_volume(u, 2.0);
    }
    let streams: Vec<(u64, &[Vec<u8>])> = (1..=4).map(|u| (u, loud.as_slice())).collect();
    let out = play(&mut e, &streams, 40);
    assert!(out.iter().all(|x| x.abs() < 1.0));
    assert!(rms(&out) > 0.3);
}

#[test]
fn pertes_et_desordre_sans_trou() {
    let pk = packets(440.0, 0.4, 60);
    let mut e = Engine::new();
    let mut out = vec![0.0; 70 * FRAME * 2];
    // Paquets échangés deux à deux, un sur dix perdu.
    let order: Vec<usize> = (0..60).map(|i| i ^ 1).collect();
    for (i, chunk) in out.chunks_mut(FRAME * 2).enumerate() {
        if let Some(&k) = order.get(i)
            && k % 10 != 5
        {
            e.receive(3, 1000u16.wrapping_add(k as u16), 0, &pk[k]);
        }
        e.pull_playback(chunk);
    }
    let frames: Vec<f32> = out.chunks(FRAME * 2).map(rms).collect();
    let first = frames.iter().position(|r| *r > 0.05).unwrap();
    assert!(first <= 6, "délai {first} trames");
    // Du premier au dernier paquet : chaque trame a du son (FEC ou PLC aux trous).
    assert!(frames[first..first + 55].iter().all(|r| *r > 0.05), "{frames:?}");
}

#[test]
fn porte_vocale_avec_maintien() {
    let mut e = Engine::new();
    e.set_gate(Gate::Voice { auto: false, threshold_db: -30.0 });
    let loud = sine(200.0, 0.5, 0, FRAME * 5);
    assert_eq!(e.push_capture(&loud).len(), 5);
    assert!(e.speaking_now());
    assert!((e.input_level_db() + 9.03).abs() < 0.1, "{}", e.input_level_db());

    let quiet = sine(200.0, 0.001, 0, FRAME * 30);
    let out = e.push_capture(&quiet);
    // 15 trames de maintien (300 ms ; la DTX peut en taire la fin),
    // la trame de fermeture qui s'éteint, puis 5 trames de silence.
    let held = out.iter().filter(|f| f.as_slice() != SILENCE).count();
    assert!((8..=16).contains(&held), "{held}");
    assert_eq!(out.len(), held + 5);
    assert!(out[held..].iter().all(|f| f.as_slice() == SILENCE));
    assert!(!e.speaking_now());
    assert!(e.input_level_db() < -50.0);
    assert!(e.push_capture(&quiet).is_empty());
    // Un bout de trame ne produit rien tant que la trame n'est pas complète.
    assert!(e.push_capture(&loud[..500]).is_empty());
    assert_eq!(e.push_capture(&loud[500..960]).len(), 1);
}

#[test]
fn appui_pour_parler() {
    let mut e = Engine::new();
    let loud = sine(200.0, 0.5, 0, FRAME * 3);
    let quiet = vec![0.0; FRAME * 3];
    e.set_gate(Gate::PushToTalk { pressed: false });
    assert!(e.push_capture(&loud).is_empty());
    assert!(!e.speaking_now());
    e.set_gate(Gate::PushToTalk { pressed: true });
    assert_eq!(e.push_capture(&quiet).len(), 3);
    assert!(e.speaking_now());
    e.set_gate(Gate::PushToTalk { pressed: false });
    let out = e.push_capture(&loud);
    // Une dernière trame qui s'éteint, puis les silences de fin.
    assert_eq!(out.len(), 6);
    assert!(out[0].len() > 2 && out[0].as_slice() != SILENCE);
    assert!(out[1..].iter().all(|f| f.as_slice() == SILENCE));
}

/// Ce que reçoit la prise d'enregistrement : la porte s'ouvre et se ferme en
/// fondu de 240 échantillons, sans marche.
#[test]
fn the_gate_fades_in_and_out() {
    let mut cap = Capture::new();
    let taps: Arc<Mutex<Vec<Vec<f32>>>> = Arc::default();
    let t = taps.clone();
    cap.set_tap(Some(Box::new(move |pcm: &[f32]| t.lock().unwrap().push(pcm.to_vec()))));
    let loud = vec![0.5f32; FRAME];
    cap.set_gate(Gate::PushToTalk { pressed: true });
    cap.push_with(&loud, |f| f.fill(0.0));
    cap.push_with(&loud, |f| f.fill(0.0));
    cap.set_gate(Gate::PushToTalk { pressed: false });
    cap.push_with(&loud, |f| f.fill(0.0));
    cap.push_with(&loud, |f| f.fill(0.0));
    let taps = taps.lock().unwrap();
    let (opening, steady, closing, closed) = (&taps[0], &taps[1], &taps[2], &taps[3]);
    assert_eq!(opening[0], 0.0);
    assert!(opening[..240].windows(2).all(|w| w[1] > w[0] && w[1] - w[0] < 0.5 / 240.0 + 1e-6));
    assert!(opening[240..].iter().all(|v| *v == 0.5));
    assert!(steady.iter().all(|v| *v == 0.5), "fondu seulement à l'ouverture");
    assert_eq!(closing[0], 0.5);
    assert!(closing[..240].windows(2).all(|w| w[1] < w[0]));
    assert!(closing[239] < 0.01 && closing[240..].iter().all(|v| *v == 0.0), "le silence suit sans marche");
    assert!(closed.is_empty(), "porte fermée : rien n'est enregistré");
}

struct ResetCount(Arc<Mutex<u32>>);

impl crate::audio::Processor for ResetCount {
    fn process(&mut self, _mono: &mut [f32], _far_end: &[f32]) -> f32 {
        -20.0
    }
    fn reset(&mut self) {
        *self.0.lock().unwrap() += 1;
    }
}

/// La réouverture d'un périphérique remet le traitement et la porte à zéro ;
/// la rupture de la référence d'écho, le seul traitement.
#[test]
fn reset_reaches_the_processor() {
    let n = Arc::new(Mutex::new(0));
    let mut cap = Capture::new();
    cap.set_processor(Some(Box::new(ResetCount(n.clone()))));
    cap.set_gate(Gate::Voice { auto: true, threshold_db: -40.0 });
    for _ in 0..10 {
        cap.push_with(&vec![0.01f32; FRAME], |f| f.fill(0.0));
    }
    assert_eq!(*n.lock().unwrap(), 0, "aucune remise à zéro sans réouverture");
    cap.reset_processing();
    assert_eq!(*n.lock().unwrap(), 1);
    cap.reset();
    assert_eq!(*n.lock().unwrap(), 2);
}

#[test]
fn muet_ne_produit_rien() {
    let mut e = Engine::new();
    let loud = sine(200.0, 0.5, 0, FRAME * 10);
    e.push_capture(&loud[..FRAME]);
    e.set_muted(true);
    assert!(e.push_capture(&loud).is_empty());
    assert!(!e.speaking_now());
    // Le niveau reste mesuré (vumètre des paramètres).
    assert!(e.input_level_db() > -20.0);
    e.set_muted(false);
    assert_eq!(e.push_capture(&loud).len(), 10);
}

struct Probe {
    far_energy: Arc<Mutex<f32>>,
}

impl crate::audio::Processor for Probe {
    fn process(&mut self, mono: &mut [f32], far_end: &[f32]) -> f32 {
        assert_eq!(mono.len(), FRAME);
        if let Ok(mut g) = self.far_energy.lock() {
            *g = rms(far_end);
        }
        mono.fill(0.0);
        FLOOR_DB
    }
}

/// Compte les appels de la chaîne : traitée, ou seulement tenue à l'heure.
#[derive(Default)]
struct Counter {
    processed: Arc<Mutex<(u32, u32)>>,
}

impl crate::audio::Processor for Counter {
    fn process(&mut self, mono: &mut [f32], _far_end: &[f32]) -> f32 {
        self.processed.lock().unwrap().0 += 1;
        rms_db(mono)
    }

    fn idle(&mut self, _far_end: &[f32]) {
        self.processed.lock().unwrap().1 += 1;
    }
}

/// Micro coupé : la chaîne ne tourne pas (elle ne fait qu'avancer l'historique
/// du son joué), rien ne part, le niveau reste mesuré, et à la reprise tout
/// repart.
#[test]
fn micro_coupe_n_appelle_pas_la_chaine() {
    let counts = Arc::new(Mutex::new((0, 0)));
    let mut e = Engine::new();
    e.set_processor(Some(Box::new(Counter { processed: counts.clone() })));
    let loud = sine(200.0, 0.5, 0, FRAME * 10);
    e.push_capture(&loud[..FRAME]);
    assert_eq!(*counts.lock().unwrap(), (1, 0));
    e.set_muted(true);
    assert!(e.push_capture(&loud).is_empty());
    assert_eq!(*counts.lock().unwrap(), (1, 10), "dix trames tenues à l'heure, aucune traitée");
    assert!(e.input_level_db() > -20.0, "le niveau reste mesuré");
    e.set_muted(false);
    assert_eq!(e.push_capture(&loud).len(), 10);
    assert_eq!(*counts.lock().unwrap(), (11, 10));
}

/// Trames brutes entièrement nulles (coupure au matériel, volume d'entrée à 0) :
/// traitées comme un micro coupé, sans chaîne ni porte, et rien ne part.
#[test]
fn trames_nulles_sont_un_micro_coupe() {
    let counts = Arc::new(Mutex::new((0, 0)));
    let mut e = Engine::new();
    e.set_processor(Some(Box::new(Counter { processed: counts.clone() })));
    assert!(e.push_capture(&vec![0.0; FRAME * 10]).is_empty());
    assert_eq!(*counts.lock().unwrap(), (0, 10), "un idle par trame, aucun traitement");
    assert_eq!(e.input_level_db(), FLOOR_DB);
    // Le micro revient : la chaîne reprend.
    let loud = sine(200.0, 0.5, 0, FRAME * 5);
    assert_eq!(e.push_capture(&loud).len(), 5);
    assert_eq!(*counts.lock().unwrap(), (5, 10));
}

/// Sourdine aussitôt après un mot : le maintien de la porte ne survit pas à la
/// coupure, et un bruit faible au retour n'ouvre rien.
#[test]
fn sourdine_apres_un_mot_n_arme_pas_la_porte() {
    use crate::audio::dsp::level::HOLD_FRAMES;
    let mut e = Engine::new();
    e.set_gate(Gate::Voice { auto: false, threshold_db: -40.0 });
    assert_eq!(e.push_capture(&sine(200.0, 0.5, 0, FRAME)).len(), 1);
    assert!(e.speaking_now());
    e.set_muted(true);
    assert!(e.push_capture(&vec![0.0005; FRAME * 50]).is_empty());
    assert!(!e.speaking_now());
    e.set_muted(false);
    let quiet = sine(200.0, 0.001, 0, FRAME);
    for _ in 0..HOLD_FRAMES + 2 {
        assert!(e.push_capture(&quiet).is_empty(), "le bruit de pièce ne part pas");
        assert!(!e.speaking_now());
    }
}

/// Trames nulles après un mot (micro virtuel à porte) : la porte reste ouverte
/// le temps du maintien, sans chaîne ni apprentissage du seuil.
#[test]
fn trames_nulles_gardent_le_maintien_sans_apprendre() {
    use crate::audio::dsp::level::HOLD_FRAMES;
    let counts = Arc::new(Mutex::new((0, 0)));
    let mut e = Engine::new();
    e.set_gate(Gate::Voice { auto: true, threshold_db: -40.0 });
    e.set_processor(Some(Box::new(Counter { processed: counts.clone() })));
    e.push_capture(&sine(200.0, 0.5, 0, FRAME));
    assert!(e.speaking_now());
    let seuil = e.cap.threshold_db();
    let zero = vec![0.0; FRAME];
    for i in 0..HOLD_FRAMES {
        e.push_capture(&zero);
        assert!(e.speaking_now(), "maintien à la trame nulle {i}");
    }
    e.push_capture(&zero);
    assert!(!e.speaking_now(), "le maintien est épuisé");
    assert_eq!(counts.lock().unwrap().0, 1, "la chaîne n'a traité que le mot");
    assert_eq!(e.cap.threshold_db(), seuil, "le seuil n'a pas bougé");
}

/// Sourdine : le tampon de gigue avance sans que rien ne soit décodé ; à la
/// reprise, le son revient au paquet suivant, sans valeur non finie.
#[test]
fn sourdine_n_decode_pas_et_la_reprise_est_propre() {
    let pk = packets(300.0, 0.3, 200);
    let mut e = Engine::new();
    let mut out = vec![0.0; FRAME * 2];
    let feed = |e: &mut Engine, i: usize, out: &mut [f32]| {
        e.receive(1, i as u16, 0, &pk[i]);
        e.pull_playback(out);
    };
    for i in 0..20 {
        feed(&mut e, i, &mut out);
    }
    assert!(rms(&out) > 0.05);
    e.set_deafened(true);
    for i in 20..120 {
        feed(&mut e, i, &mut out);
        assert!(out.iter().all(|s| *s == 0.0));
    }
    // Le tampon est resté à l'heure : une personne qui parle n'accumule rien.
    let peer = &e.play.peers[&1];
    assert!(peer.stale, "rien n'a été décodé pendant la sourdine");
    assert!(peer.jitter.len() <= 4, "gigue à l'heure : {}", peer.jitter.len());
    e.set_deafened(false);
    let mut back = Vec::new();
    for i in 120..140 {
        feed(&mut e, i, &mut out);
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        back.push(rms(&out));
    }
    assert!(!e.play.peers[&1].stale);
    assert!(back[..2].iter().any(|r| *r > 0.05), "le son revient dès les deux premières trames : {back:?}");
}

#[test]
fn traitement_avant_la_porte_avec_reference_d_echo() {
    let far = Arc::new(Mutex::new(-1.0));
    let mut e = Engine::new();
    e.set_gate(Gate::Voice { auto: false, threshold_db: -60.0 });
    e.set_processor(Some(Box::new(Probe { far_energy: far.clone() })));
    let pk = packets(300.0, 0.3, 30);
    play(&mut e, &[(1, &pk)], 20);
    // Le traitement rend du silence : la porte reste fermée malgré le signal fort.
    assert!(e.push_capture(&sine(200.0, 0.5, 0, FRAME)).is_empty());
    assert_eq!(e.input_level_db(), -100.0);
    assert!(*far.lock().unwrap() > 0.1);
    e.set_processor(None);
    assert_eq!(e.push_capture(&sine(200.0, 0.5, 0, FRAME)).len(), 1);
}

#[test]
fn personne_reprise_rend_comme_une_neuve() {
    let pk = packets(300.0, 0.3, 100);
    let mut a = Peer::new().unwrap();
    let mut out = vec![0.0; FRAME * 2];
    let mut held = None;
    for (i, packet) in pk.iter().enumerate().take(40) {
        // Le paquet 10 est retenu, puis inséré à la trame 13 : en retard.
        if i == 10 {
            held = Some(packet);
        } else {
            a.jitter.insert(i as u16, packet);
        }
        if i == 13 {
            a.jitter.insert(10, held.unwrap());
        }
        a.render(&mut out);
    }
    while a.idle < PURGE_FRAMES {
        a.render(&mut out);
    }
    assert!(a.jitter.delay() > jitter::MIN_DELAY + 1, "le délai a grandi");
    let mut a = a.renew().unwrap();
    let mut b = Peer::new().unwrap();
    let (mut oa, mut ob) = (vec![0.0; FRAME * 2], vec![0.0; FRAME * 2]);
    for (i, packet) in pk.iter().enumerate().take(60) {
        a.jitter.insert(5000 + i as u16, packet);
        b.jitter.insert(5000 + i as u16, packet);
        a.render(&mut oa);
        b.render(&mut ob);
        assert_eq!(oa.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), ob.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), "trame {i}");
    }
}

#[test]
fn retour_apres_purge_sans_allocation() {
    let pk = packets(300.0, 0.3, 40);
    let mut e = Engine::new();
    play(&mut e, &[(1, &pk[..30])], 30);
    let mut buf = vec![0.0; FRAME * 2];
    for _ in 0..PURGE_FRAMES + 20 {
        e.pull_playback(&mut buf);
    }
    assert!(e.play.peers.is_empty());
    assert_eq!(e.play.spare.len(), 1);
    let ptr = e.play.spare[0].pend.as_ptr();
    e.receive(2, 0, 0, &pk[0]);
    assert!(e.play.spare.is_empty(), "la personne est reprise du réservoir");
    assert_eq!(e.play.peers[&2].pend.as_ptr(), ptr);
}

#[test]
fn reservoir_borne_a_16() {
    let pk = packets(300.0, 0.3, 2);
    let mut e = Engine::new();
    for id in 0..20u64 {
        e.receive(id, 0, 0, &pk[0]);
    }
    let mut buf = vec![0.0; FRAME * 2];
    for _ in 0..PURGE_FRAMES + 20 {
        e.pull_playback(&mut buf);
    }
    assert!(e.play.peers.is_empty());
    assert_eq!(e.play.spare.len(), MAX_SPARE);
    for id in 0..20u64 {
        e.receive(id, 0, 0, &pk[0]);
    }
    assert!(e.play.spare.is_empty());
    assert_eq!(e.play.peers.len(), 20);
}

#[test]
fn qui_parle_et_purge() {
    let pk = packets(300.0, 0.3, 5);
    let mut e = Engine::new();
    // Sourdine : la voix n'est pas décodée, seule la taille du paquet renseigne.
    e.set_deafened(true);
    let t0 = Instant::now();
    e.receive_at(1, 0, 0, &pk[0], t0);
    e.receive_at(2, 0, 0, &SILENCE, t0);
    e.pull_playback(&mut vec![0.0; FRAME * 2]);
    assert_eq!(e.speaking_users_at(t0 + Duration::from_millis(100)), vec![1]);
    assert!(e.speaking_users_at(t0 + Duration::from_millis(400)).is_empty());

    e.set_user_volume(1, 1.5);
    let mut buf = vec![0.0; FRAME * 2];
    for _ in 0..PURGE_FRAMES + 20 {
        e.pull_playback(&mut buf);
    }
    assert!(e.play.peers.is_empty());
    // Les réglages de la personne survivent à la purge.
    assert_eq!(e.play.prefs.get(&1).map(|p| p.volume), Some(1.5));
    e.set_user_volume(1, 1.0);
    assert!(e.play.prefs.is_empty());
}

#[test]
fn lecture_par_morceaux_quelconques() {
    let pk = packets(300.0, 0.3, 30);
    let whole = play(&mut Engine::new(), &[(1, &pk)], 30);
    let mut e = Engine::new();
    let mut out = vec![0.0; 30 * FRAME * 2];
    let mut pos = 0;
    let mut next_pkt = 0;
    while pos < out.len() {
        let n = 882.min(out.len() - pos);
        // On fournit le paquet d'une trame avant que la lecture n'en ait besoin.
        while next_pkt < pk.len() && next_pkt * FRAME * 2 < pos + n {
            e.receive(1, next_pkt as u16, 0, &pk[next_pkt]);
            next_pkt += 1;
        }
        e.pull_playback(&mut out[pos..pos + n]);
        pos += n;
    }
    assert_eq!(out, whole);
}

#[test]
fn moteur_envoyable_entre_fils() {
    fn send<T: Send>() {}
    send::<Engine>();
}

/// Petit banc : capture + 10 personnes reçues et mixées, par trame de 20 ms.
/// `cargo test --release bench_temps_par_trame -- --nocapture` pour le chiffre réel.
#[test]
fn bench_temps_par_trame() {
    const USERS: u64 = 10;
    const FRAMES: usize = 200;
    let pk = packets(300.0, 0.3, FRAMES);
    let mic = sine(200.0, 0.5, 0, FRAME * FRAMES);
    let mut e = Engine::new();
    let mut out = vec![0.0; FRAME * 2];
    let t = Instant::now();
    for i in 0..FRAMES {
        let sent = e.push_capture(&mic[i * FRAME..(i + 1) * FRAME]);
        assert_eq!(sent.len(), 1);
        for u in 0..USERS {
            e.receive(u, i as u16, 0, &pk[i]);
        }
        e.pull_playback(&mut out);
    }
    let per = t.elapsed() / FRAMES as u32;
    println!("moteur : {per:?} par trame de 20 ms (capture + {USERS} personnes)");
    assert!(per < Duration::from_millis(10), "{per:?}");
}

/// Paquets Opus d'un bruit pseudo-aléatoire de niveau efficace `db` (dBFS).
fn noise_packets(db: f32, frames: usize) -> Vec<Vec<u8>> {
    let amp = 10f32.powf(db / 20.0) * 3f32.sqrt();
    let mut seed = 12345u32;
    let mut enc = VoiceEncoder::new().unwrap();
    (0..frames)
        .map(|_| {
            let pcm: Vec<f32> = (0..FRAME)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    amp * ((seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0)
                })
                .collect();
            enc.encode(&pcm).unwrap()
        })
        .collect()
}

/// Joue `pk` à raison d'un paquet par trame, puis `after` trames sans paquet ;
/// rend, par trame, si la personne 1 « parle ».
fn speaking_per_frame(pk: &[Vec<u8>], after: usize) -> Vec<bool> {
    let mut e = Engine::new();
    let mut buf = vec![0.0; FRAME * 2];
    (0..pk.len() + after)
        .map(|i| {
            if let Some(p) = pk.get(i) {
                e.receive(1, i as u16, 0, p);
            }
            e.pull_playback(&mut buf);
            e.speaking_users() == vec![1]
        })
        .collect()
}

/// L'anneau « parle » suit l'énergie du son décodé : un paquet de bruit à
/// -60 dBFS (plus de 3 octets) n'allume rien ; une voix à -20 dBFS oui, et le
/// maintien dure 200 ms au-delà de la dernière trame sonore.
#[test]
fn parle_suit_le_son_decode_pas_la_taille_du_paquet() {
    let quiet = noise_packets(-60.0, 40);
    assert!(quiet.iter().all(|p| p.len() > SILENCE.len()), "le test veut des paquets de plus de 3 octets");
    assert!(speaking_per_frame(&quiet, 5).iter().all(|s| !s), "un souffle à -60 dBFS ne fait pas parler");

    let voice: Vec<Vec<u8>> = {
        let mut enc = VoiceEncoder::new().unwrap();
        (0..30).map(|i| enc.encode(&sine(300.0, 0.14, i * FRAME, FRAME)).unwrap()).collect()
    };
    let flags = speaking_per_frame(&voice, 40);
    assert!(flags[10..30].iter().all(|s| *s), "la voix à -20 dBFS fait parler");
    // La dernière trame décodée est la 30e (plus la gigue) : le maintien s'éteint ensuite.
    let off = flags[30..].iter().position(|s| !s).expect("le maintien s'éteint");
    assert!((3..=22).contains(&off), "extinction {off} trames après le dernier paquet");
    assert!(flags[30 + off..].iter().all(|s| !s));
}

/// Un volume changé en cours de route glisse sur 20 ms : pas de marche.
#[test]
fn le_volume_d_une_personne_glisse_sans_marche() {
    let pk = packets(300.0, 0.3, 40);
    let mut e = Engine::new();
    let mut out = Vec::new();
    let mut buf = vec![0.0; FRAME * 2];
    for (i, p) in pk.iter().enumerate() {
        if i == 20 {
            e.set_user_volume(1, 0.0);
        }
        e.receive(1, i as u16, 0, p);
        e.pull_playback(&mut buf);
        out.extend(buf.chunks(2).map(|s| s[0]));
    }
    let around = &out[FRAME * 20 - 40..FRAME * 21 + 40];
    let step = around.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max);
    // Un sinus de 300 Hz à 0,3 varie d'au plus 0,012 par échantillon ; une marche ferait 0,3.
    assert!(step < 0.02, "marche de {step}");
    assert!(out[FRAME * 21..FRAME * 22].iter().all(|x| x.abs() < 1e-6), "la voix est coupée après la rampe");
    assert!(rms(&out[FRAME * 20..FRAME * 20 + 480]) > rms(&out[FRAME * 20 + 480..FRAME * 21]), "la rampe descend");
}

/// Voix pleine, son court plein et volume de sortie 200 % : tout passe par un
/// seul limiteur, sans valeur hors de ±1 ni crête aplatie.
#[test]
fn le_limiteur_final_tient_voix_sons_et_volume_de_sortie() {
    let pk = packets(300.0, 0.95, 60);
    let mut e = Engine::new();
    let mut all = Vec::new();
    let mut buf = vec![0.0; FRAME * 2];
    for (i, p) in pk.iter().enumerate() {
        e.receive(1, i as u16, 0, p);
        e.play.pull_playback(&mut buf);
        // Un son court plein échelle tombe sur la voix.
        for (k, lr) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let v = 0.95 * ((i * FRAME + k) as f32 * 0.09).sin();
            lr[0] += v;
            lr[1] += v;
        }
        e.play.finish(&mut buf, 2.0);
        all.extend_from_slice(&buf);
    }
    assert!(all.iter().all(|x| x.abs() < 1.0), "crête {}", all.iter().fold(0.0f32, |m, x| m.max(x.abs())));
    assert!(rms(&all[FRAME * 2 * 20..]) > 0.3, "le son n'est pas écrasé");
    let top = all[FRAME * 2 * 20..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let flat = all[FRAME * 2 * 20..].windows(3).filter(|w| w.iter().all(|x| x.abs() >= top - 1e-6)).count();
    assert_eq!(flat, 0, "crête plate sur {flat} échantillons");
}

/// Une voix à -6 dBFS, volume 100 % : ni limiteur ni rampe, le son passe tel quel.
#[test]
fn a_cent_pour_cent_une_voix_moyenne_n_est_pas_touchee() {
    let pk = packets(300.0, 0.5, 40);
    let mut a = Engine::new();
    let direct = play(&mut a, &[(1, &pk)], 40);
    // Le même décodage, sans passer par `finish` : le mixage seul.
    let mut b = Engine::new();
    let mut raw = vec![0.0; 40 * FRAME * 2];
    for (i, chunk) in raw.chunks_mut(FRAME * 2).enumerate() {
        b.receive(1, i as u16, 0, &pk[i]);
        b.play.pull_playback(chunk);
    }
    assert_eq!(direct, raw);
}

/// Un paquet perdu au milieu du flux est compté comme masqué ou reconstruit.
#[test]
fn les_pertes_masquees_sont_comptees() {
    let pk = packets(300.0, 0.3, 30);
    let mut e = Engine::new();
    let mut buf = vec![0.0; FRAME * 2];
    for (i, p) in pk.iter().enumerate() {
        if i != 12 {
            e.receive(1, i as u16, 0, p);
        }
        e.pull_playback(&mut buf);
    }
    let st = e.take_stats();
    assert!(st.concealed >= 1, "{st:?}");
    assert_eq!(e.take_stats(), PlayStats::default(), "relevé vidé");
}

/// Un flux propre joué jusqu'à la file vide (fin de prise de parole) ne
/// compte aucune perte : les masquages de fin de flux n'en sont pas.
#[test]
fn un_flux_propre_et_sa_fin_ne_comptent_aucune_perte() {
    let pk = packets(300.0, 0.3, 30);
    let mut e = Engine::new();
    let mut buf = vec![0.0; FRAME * 2];
    for (i, p) in pk.iter().enumerate() {
        e.receive(1, i as u16, 0, p);
        e.pull_playback(&mut buf);
    }
    for _ in 0..40 {
        e.pull_playback(&mut buf);
    }
    assert_eq!(e.take_stats().concealed, 0);
}

/// En retard, des trames presque muettes sont jetées après décodage ; la
/// parole, non.
#[test]
fn le_rattrapage_jette_le_presque_muet_et_garde_la_parole() {
    let burst = |pk: &[Vec<u8>]| {
        let mut e = Engine::new();
        for (i, p) in pk.iter().take(8).enumerate() {
            e.receive(1, i as u16, 0, p);
        }
        e.pull_playback(&mut vec![0.0; FRAME * 2]);
        e.take_stats().trimmed
    };
    assert!(burst(&noise_packets(-60.0, 8)) >= 1, "un souffle en retard est rogné");
    let voice: Vec<Vec<u8>> = {
        let mut enc = VoiceEncoder::new().unwrap();
        (0..8).map(|i| enc.encode(&sine(300.0, 0.3, i * FRAME, FRAME)).unwrap()).collect()
    };
    assert_eq!(burst(&voice), 0, "la parole en retard est gardée");
}

/// Le son d'un direct regardé publie son horloge : l'horodatage RTP du paquet joué et son heure de sortie
/// (instant du tirage plus la position du paquet dans la sortie), sans que la voix d'un appel en publie.
#[test]
fn le_son_d_un_direct_publie_l_heure_de_sortie_de_ses_paquets() {
    use crate::voice::sync::Clock;
    let pk = packets(300.0, 0.3, 40);
    let clock = Arc::new(Clock::new());
    let mut e = Engine::new();
    let base = 5_000_000u64;
    for (i, p) in pk.iter().enumerate() {
        e.receive(1, i as u16, 1_000_000 + (i * FRAME) as u32, p);
        e.watch(1, &clock);
        // Une voix d'appel qui n'a pas d'horloge n'en publie pas.
        e.receive(2, i as u16, 0, p);
        // Tirages de 10 ms, comme le périphérique : l'heure du premier échantillon de chacun.
        for half in 0..2u64 {
            e.set_output_time(base + (i as u64 * 2 + half) * 10_000);
            e.pull_playback(&mut vec![0.0; FRAME]);
        }
    }
    // Le tampon de gigue retient les premiers paquets : le son joué sort après son horodatage,
    // à raison de 20 ms par trame, et l'horloge relie les deux sans écart d'une trame à l'autre.
    let rtp = 1_000_000 + 30 * FRAME as u32;
    let a = clock.out_time_us(rtp, base + 1_000_000).expect("horloge publiée");
    let b = clock.out_time_us(rtp + FRAME as u32, base + 1_000_000).unwrap();
    assert_eq!(b - a, 20_000, "une trame de 20 ms de plus");
    // Le paquet 30 sort en retard sur son arrivée de la longueur de la mémoire de gigue, pas avant.
    let arrival = base as i64 + 30 * 20_000;
    assert!(a >= arrival, "sortie {a} avant l'arrivée {arrival}");
    assert!(a <= arrival + 220_000, "sortie {a} trop tard ({arrival})");
}

/// Un appel simulé fait travailler les étages du mixage, du décodage et de l'encodage.
#[cfg(windows)]
#[test]
fn les_etages_du_son_coutent_des_cycles() {
    use crate::voice::sante::{Etage, SANTE};
    let stages = [Etage::Encodage, Etage::Decodage, Etage::Mixage];
    let before: Vec<u64> = stages.iter().map(|e| SANTE.etages.cumul(*e)).collect();
    let mut e = Engine::new();
    e.set_gate(Gate::PushToTalk { pressed: true });
    let sent = e.push_capture(&sine(300.0, 0.3, 0, FRAME * 30));
    assert_eq!(sent.len(), 30);
    play(&mut e, &[(1, &sent)], 30);
    for (stage, was) in stages.iter().zip(before) {
        assert!(SANTE.etages.cumul(*stage) > was, "{stage:?} n'a rien coûté");
    }
}

/// Le débit voulu atteint l'encodeur de la capture, sans le recréer, et ne le
/// retouche pas tant qu'il ne change pas.
#[test]
fn le_debit_de_la_capture_suit_la_demande() {
    let mut cap = Capture::new();
    assert_eq!(cap.bitrate_in_codec(), Some(DEFAULT_BITRATE as i32));
    cap.set_bitrate(128_000);
    assert_eq!(cap.bitrate_in_codec(), Some(128_000));
    cap.set_bitrate(128_000);
    cap.set_bitrate(8_000);
    assert_eq!(cap.bitrate_in_codec(), Some(8_000));
}

/// Énergie moyenne (RMS) d'une voie d'un signal stéréo entrelacé, après `skip` trames.
fn rms_voie(stereo: &[f32], voie: usize, skip: usize) -> f32 {
    let v: Vec<f32> = stereo.as_chunks::<2>().0.iter().skip(skip).map(|p| p[voie]).collect();
    (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

/// Le son d'un partage passe sans passe-haut ni filtre de la voix : un sinus
/// à 40 Hz ressort du décodeur à 1 dB près, chaque voie à sa place, et les
/// paquets sont en stéréo, en mode CELT (musique), au débit du partage.
#[test]
fn le_son_du_partage_garde_les_graves_et_la_stereo() {
    let mut cap = ShareCapture::new();
    assert_eq!(cap.bitrate_in_codec(), Some(SHARE_BITRATE as i32));
    // Gauche : 40 Hz à 0,5 ; droite : 1 kHz à 0,25. 2 s entrelacées.
    let n = SAMPLE_RATE as usize * 2;
    let (g, d) = (sine(40.0, 0.5, 0, n), sine(1000.0, 0.25, 0, n));
    let stereo: Vec<f32> = g.iter().zip(&d).flat_map(|(a, b)| [*a, *b]).collect();
    // Par morceaux irréguliers, comme les rappels du périphérique.
    let mut packets = Vec::new();
    for chunk in stereo.chunks(1000) {
        packets.extend(cap.push(chunk));
    }
    assert!(packets.len() >= 95, "{} paquets", packets.len());
    for p in &packets {
        assert!(p[0] & 0x04 != 0, "bit stéréo absent (TOC {:#04x})", p[0]);
        assert!(p[0] >> 3 >= 16, "pas en mode CELT (TOC {:#04x})", p[0]);
    }
    let mut dec = VoiceDecoder::new().expect("décodeur");
    let mut out = Vec::new();
    let mut buf = vec![0.0f32; MAX_DECODED * 2];
    for p in &packets {
        let k = dec.decode(p, &mut buf);
        out.extend_from_slice(&buf[..k * 2]);
    }
    let db = 20.0 * (rms_voie(&out, 0, 4800) / rms_voie(&stereo, 0, 4800)).log10();
    assert!(db.abs() < 1.0, "40 Hz : {db:.2} dB d'écart");
    let db_d = 20.0 * (rms_voie(&out, 1, 4800) / rms_voie(&stereo, 1, 4800)).log10();
    assert!(db_d.abs() < 1.0, "1 kHz à droite : {db_d:.2} dB d'écart");
}

/// Le débit du partage se règle entre deux trames, sans recréer l'encodeur.
#[test]
fn le_debit_du_partage_suit_la_demande() {
    let mut cap = ShareCapture::new();
    cap.set_bitrate(96_000);
    assert_eq!(cap.bitrate_in_codec(), Some(96_000));
    cap.set_bitrate(1);
    assert_eq!(cap.bitrate_in_codec(), Some(8_000));
}

/// Micro silencieux : cinq secondes de silence numérique d'un micro ouvert, une fois.
#[test]
fn micro_silencieux_apres_cinq_secondes_une_seule_fois() {
    let mut d = SilentMic::default();
    let rappel = SAMPLE_RATE as usize / 100;
    // 5 s moins un rappel : rien.
    for _ in 0..(SILENT_MIC_SAMPLES / rappel - 1) {
        assert_eq!(d.update(FLOOR_DB, rappel, true), None);
    }
    assert_eq!(d.update(FLOOR_DB, rappel, true), Some(SilentMicChange::Silent));
    assert_eq!(d.update(FLOOR_DB, rappel, true), None, "une seule fois");
    // Le son revient : dit une fois ; un nouveau silence ne se redit pas (une fois par appel).
    assert_eq!(d.update(-60.0, rappel, true), Some(SilentMicChange::Heard));
    assert_eq!(d.update(-60.0, rappel, true), None);
    for _ in 0..(2 * SILENT_MIC_SAMPLES / rappel) {
        assert_eq!(d.update(FLOOR_DB, rappel, true), None);
    }
}

/// Micro coupé (ou casque, volume à zéro, réglage coupé) : le silence ne compte pas, et un silence
/// interrompu repart de zéro.
#[test]
fn micro_silencieux_jamais_micro_coupe_ni_bruit_de_fond() {
    let mut d = SilentMic::default();
    assert_eq!(d.update(FLOOR_DB, 10 * SILENT_MIC_SAMPLES, false), None, "micro coupé");
    // Un bruit de fond de pièce calme (-70 dBFS) n'est pas du silence numérique.
    assert_eq!(d.update(-70.0, 10 * SILENT_MIC_SAMPLES, true), None);
    // 4 s de silence, un souffle, 4 s de silence : jamais 5 s de suite.
    assert_eq!(d.update(FLOOR_DB, 4 * SAMPLE_RATE as usize, true), None);
    assert_eq!(d.update(-70.0, 480, true), None);
    assert_eq!(d.update(FLOOR_DB, 4 * SAMPLE_RATE as usize, true), None);
    // Coupé en plein silence : le compte repart de zéro au retour.
    assert_eq!(d.update(FLOOR_DB, SAMPLE_RATE as usize, false), None);
    assert_eq!(d.update(FLOOR_DB, 4 * SAMPLE_RATE as usize, true), None);
}

/// Le bandeau affiché se lève quand le micro est coupé, et ne revient pas au retour du son.
#[test]
fn micro_silencieux_leve_quand_le_micro_est_coupe() {
    let mut d = SilentMic::default();
    let rappel = SAMPLE_RATE as usize / 100;
    assert_eq!(d.update(FLOOR_DB, SILENT_MIC_SAMPLES, true), Some(SilentMicChange::Silent));
    // Micro coupé : le bandeau est retiré tout de suite, une seule fois.
    assert_eq!(d.update(FLOOR_DB, rappel, false), Some(SilentMicChange::Heard));
    assert_eq!(d.update(FLOOR_DB, rappel, false), None);
    // Rétabli, avec du son : rien de plus à lever ; et pas de second avertissement.
    assert_eq!(d.update(-60.0, rappel, true), None);
    assert_eq!(d.update(FLOOR_DB, 2 * SILENT_MIC_SAMPLES, true), None);
}

/// Le niveau brut est celui d'avant tout traitement, y compris micro coupé (silence au matériel).
#[test]
fn le_niveau_brut_suit_la_trame_capturee() {
    let mut c = Capture::new();
    let _ = c.push_with(&vec![0.0; FRAME], |_| {});
    assert_eq!(c.raw_level_db(), FLOOR_DB);
    let _ = c.push_with(&sine(440.0, 0.1, 0, FRAME), |_| {});
    assert!(c.raw_level_db() > -30.0, "{}", c.raw_level_db());
    c.set_muted(true);
    let _ = c.push_with(&vec![0.0; FRAME], |_| {});
    assert_eq!(c.raw_level_db(), FLOOR_DB);
}
