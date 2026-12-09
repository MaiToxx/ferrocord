//! Décodeurs d'événements de la passerelle mis à l'épreuve : chaque paquet
//! de `tests/fixtures/` est déformé de mille façons (troncature, type d'une
//! valeur changé, clé en double, nombre hors bornes, identifiant non
//! numérique), puis passé à `Decoder::decode`. Aucune forme inattendue ne doit
//! faire paniquer un décodeur : hors de `panics::contain`, une panique
//! fermerait l'application.
//!
//! Déterministe (graine fixe, rejouable) et borné en durée. Un échec nomme le
//! fichier, la déformation et le chemin JSON touché.

use ferrocord::net::Decoder;
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Déformations essayées par fichier.
const MUTATIONS: usize = 2000;
/// Durée au plus par fichier.
const PER_FILE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
enum Seg {
    Key(String),
    Idx(usize),
}

fn show(path: &[Seg]) -> String {
    let mut out = String::from("$");
    for s in path {
        match s {
            Seg::Key(k) => {
                out.push('.');
                out.push_str(k);
            }
            Seg::Idx(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// Tous les chemins du document (la racine comprise).
fn paths(v: &Value, here: &mut Vec<Seg>, out: &mut Vec<Vec<Seg>>) {
    out.push(here.clone());
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                here.push(Seg::Key(k.clone()));
                paths(x, here, out);
                here.pop();
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                here.push(Seg::Idx(i));
                paths(x, here, out);
                here.pop();
            }
        }
        _ => {}
    }
}

fn at<'a>(v: &'a mut Value, path: &[Seg]) -> Option<&'a mut Value> {
    let mut cur = v;
    for s in path {
        cur = match s {
            Seg::Key(k) => cur.get_mut(k.as_str())?,
            Seg::Idx(i) => cur.get_mut(*i)?,
        };
    }
    Some(cur)
}

fn get<'a>(v: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    let mut cur = v;
    for s in path {
        cur = match s {
            Seg::Key(k) => cur.get(k.as_str())?,
            Seg::Idx(i) => cur.get(*i)?,
        };
    }
    Some(cur)
}

/// xorshift64* : rien de plus qu'un générateur rejouable.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn seed_of(name: &str) -> u64 {
    name.bytes().fold(0x9E37_79B9_7F4A_7C15u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)) | 1
}

/// Valeurs de remplacement : un type différent à chaque fois.
fn replacement(rng: &mut Rng) -> (&'static str, Value) {
    match rng.below(8) {
        0 => ("chaîne", json!("texte")),
        1 => ("chaîne vide", json!("")),
        2 => ("nombre", json!(42)),
        3 => ("null", Value::Null),
        4 => ("tableau", json!([1, "a", null])),
        5 => ("tableau vide", json!([])),
        6 => ("objet", json!({"x": 1})),
        _ => ("booléen", json!(true)),
    }
}

fn big_number(rng: &mut Rng) -> Value {
    match rng.below(7) {
        0 => json!(u64::MAX),
        1 => json!(i64::MIN),
        2 => json!(-1),
        3 => json!(1e300),
        4 => json!(f64::MAX),
        5 => json!(9_007_199_254_740_993u64),
        _ => json!(0),
    }
}

fn bad_id(rng: &mut Rng) -> Value {
    match rng.below(7) {
        0 => json!("abc"),
        1 => json!(""),
        2 => json!("-1"),
        3 => json!("99999999999999999999999999"),
        4 => json!(" 12"),
        5 => json!("0x10"),
        _ => json!("１２３"),
    }
}

fn is_id_key(path: &[Seg]) -> bool {
    matches!(path.last(), Some(Seg::Key(k)) if k == "id" || k.ends_with("_id") || k.ends_with("_ids") || k == "user" || k == "guild")
}

/// Une déformation : sa description et le texte JSON obtenu pour `d`.
fn mutate(d: &Value, all: &[Vec<Seg>], rng: &mut Rng) -> (String, String) {
    let kind = rng.below(100);
    // Troncature du texte, à n'importe quel octet (frontière de caractère).
    if kind < 15 {
        let text = d.to_string();
        let mut cut = rng.below(text.len().max(1));
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        return (format!("troncature à l'octet {cut}"), text[..cut].to_string());
    }
    let mut doc = d.clone();
    let idx = rng.below(all.len());
    let path = &all[idx];
    // Clé en double : la même clé écrite deux fois, avec une autre valeur.
    if (15..30).contains(&kind) {
        let objects: Vec<&Vec<Seg>> = all.iter().filter(|p| matches!(get(d, p), Some(Value::Object(m)) if !m.is_empty())).collect();
        if !objects.is_empty() {
            let p = objects[rng.below(objects.len())];
            if let Some(Value::Object(m)) = at(&mut doc, p) {
                let keys: Vec<String> = m.keys().cloned().collect();
                let key = keys[rng.below(keys.len())].clone();
                let (what, value) = replacement(rng);
                m.insert(format!("{key}\u{1}double"), value);
                let text = doc.to_string().replace("\\u0001double\"", "\"");
                return (format!("clé en double ({what}) en {}.{key}", show(p)), text);
            }
        }
    }
    // Nombre hors bornes.
    if (30..42).contains(&kind) {
        let numbers: Vec<&Vec<Seg>> = all.iter().filter(|p| matches!(get(d, p), Some(Value::Number(_)))).collect();
        if !numbers.is_empty() {
            let p = numbers[rng.below(numbers.len())];
            let value = big_number(rng);
            *at(&mut doc, p).unwrap() = value.clone();
            return (format!("nombre hors bornes {value} en {}", show(p)), doc.to_string());
        }
    }
    // Identifiant non numérique.
    if (42..55).contains(&kind) {
        let ids: Vec<&Vec<Seg>> = all
            .iter()
            .filter(|p| match get(d, p) {
                Some(Value::String(s)) => s.bytes().all(|b| b.is_ascii_digit()) && !s.is_empty() || is_id_key(p),
                Some(Value::Number(_)) => is_id_key(p),
                _ => false,
            })
            .collect();
        if !ids.is_empty() {
            let p = ids[rng.below(ids.len())];
            let value = bad_id(rng);
            *at(&mut doc, p).unwrap() = value.clone();
            return (format!("identifiant {value} en {}", show(p)), doc.to_string());
        }
    }
    // Type d'une valeur remplacé (la racine comprise).
    let (what, value) = replacement(rng);
    match at(&mut doc, path) {
        Some(slot) => *slot = value,
        None => doc = value,
    }
    (format!("valeur remplacée par {what} en {}", show(path)), doc.to_string())
}

/// Déforme le paquet `fixture` (type d'événement `kind`, charge `d`) ;
/// rend une ligne par déformation qui fait paniquer `decode`.
fn shake(fixture: &str, kind: &str, d: &Value, decode: &dyn Fn(&str, &str)) -> (usize, Vec<String>) {
    let mut all = Vec::new();
    paths(d, &mut Vec::new(), &mut all);
    let mut rng = Rng(seed_of(fixture));
    let (start, mut done, mut failures) = (Instant::now(), 0, Vec::new());
    // Le paquet intact d'abord : il doit passer.
    let text = d.to_string();
    if catch_unwind(AssertUnwindSafe(|| decode(kind, &text))).is_err() {
        failures.push(format!("{fixture} : paquet intact, panique"));
    }
    while done < MUTATIONS && start.elapsed() < PER_FILE {
        let (what, text) = mutate(d, &all, &mut rng);
        if catch_unwind(AssertUnwindSafe(|| decode(kind, &text))).is_err() {
            failures.push(format!("{fixture} : {what} : panique\n    paquet : {}", text.chars().take(300).collect::<String>()));
        }
        done += 1;
    }
    (done, failures)
}

fn packets() -> Vec<(String, String, Value)> {
    let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{dir} : {e}")).flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?} : {e}"));
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path:?} : {e}"));
        // Les paquets de passerelle seulement (op 0 avec un type) ; les réponses REST sont ailleurs.
        if let (Some(kind), Some(d)) = (v["t"].as_str(), v.get("d")) {
            out.push((path.file_name().unwrap().to_string_lossy().into_owned(), kind.to_string(), d.clone()));
        }
    }
    out
}

#[test]
fn gateway_decoders_survive_mutated_packets() {
    let all = packets();
    assert!(all.len() >= 60, "paquets de passerelle trouvés : {}", all.len());
    // Le banc ne vaut que si les paquets intacts sont bien compris : sinon il
    // secouerait des décodeurs qui ne lisent rien.
    let understood = all.iter().filter(|(_, kind, d)| !Decoder::default().decode(kind, &d.to_string()).is_empty()).count();
    assert!(understood * 10 >= all.len() * 8, "paquets intacts qui donnent des événements : {understood} sur {}", all.len());
    let start = Instant::now();
    let mut failures = Vec::new();
    let mut total = 0;
    for (file, kind, d) in &all {
        let (done, mut f) = shake(file, kind, d, &|k, text| {
            let _ = Decoder::default().decode(k, text);
        });
        assert!(done >= 100, "{file} : {done} déformations seulement dans le délai (machine trop chargée ?)");
        total += done;
        failures.append(&mut f);
    }
    eprintln!("{} paquets, {total} déformations, {:?}", all.len(), start.elapsed());
    assert!(failures.is_empty(), "{} panique(s) :\n{}", failures.len(), failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
}

/// Le banc attrape bien un décodeur fautif, et nomme fichier, déformation et chemin.
#[test]
fn a_faulty_decoder_is_caught_and_named() {
    let d = json!({"id": "5000000000000000300", "content": "salut", "author": {"id": "1000000000000000002"}});
    let faulty = |_: &str, text: &str| {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        if let Some(c) = v.get("content") {
            // Fautif exprès : suppose une chaîne.
            let _ = c.as_str().unwrap();
        }
    };
    let (done, failures) = shake("message_essai.json", "MESSAGE_CREATE", &d, &faulty);
    assert!(done > 0);
    let first = failures.first().expect("le décodeur fautif doit être pris");
    assert!(first.contains("message_essai.json") && first.contains("$.content"), "{first}");
    // Un décodeur sain ne produit rien, et la suite est rejouable à l'identique.
    let sain = |_: &str, _: &str| {};
    assert!(shake("message_essai.json", "MESSAGE_CREATE", &d, &sain).1.is_empty());
    assert_eq!(shake("message_essai.json", "MESSAGE_CREATE", &d, &faulty).1, failures);
}

// ============================================================ octets bruts

/// Déformations d'un texte ou d'octets reçus : troncature, octets au hasard, UTF-8 invalide,
/// morceau retiré. Même graine fixe (rejouable) et mêmes bornes de durée que les paquets de la passerelle.
fn raw_mutation(base: &[u8], rng: &mut Rng) -> (String, Vec<u8>) {
    let mut b = base.to_vec();
    match rng.below(5) {
        0 => {
            let cut = rng.below(b.len().max(1));
            b.truncate(cut);
            (format!("troncature à l'octet {cut}"), b)
        }
        1 => {
            for _ in 0..=rng.below(4) {
                if !b.is_empty() {
                    let i = rng.below(b.len());
                    b[i] = rng.next() as u8;
                }
            }
            ("octets au hasard".into(), b)
        }
        2 => {
            let at = rng.below(b.len() + 1);
            let junk: Vec<u8> = (0..=rng.below(8)).map(|_| rng.next() as u8).collect();
            b.splice(at..at, junk);
            (format!("octets insérés en {at}"), b)
        }
        3 => {
            // UTF-8 invalide : octets qui ne commencent aucune séquence, ou séquence coupée.
            let at = rng.below(b.len() + 1);
            let bad = [[0xFFu8, 0xFE], [0xC0, 0x80], [0xE2, 0x82], [0xF8, 0x88]][rng.below(4)];
            b.splice(at..at, bad);
            (format!("UTF-8 invalide en {at}"), b)
        }
        _ => {
            let from = rng.below(b.len().max(1));
            let to = (from + rng.below(12)).min(b.len());
            b.drain(from..to);
            (format!("octets {from}..{to} retirés"), b)
        }
    }
}

/// Déforme `bases` (texte ou octets) puis passe chaque résultat à `run` sous `catch_unwind` ;
/// une ligne par déformation qui panique. Les originaux intacts passent d'abord.
fn shake_raw(label: &str, bases: &[Vec<u8>], run: &dyn Fn(&[u8])) -> (usize, Vec<String>) {
    let mut rng = Rng(seed_of(label));
    let (start, mut done, mut failures) = (Instant::now(), 0, Vec::new());
    for base in bases {
        if catch_unwind(AssertUnwindSafe(|| run(base))).is_err() {
            failures.push(format!("{label} : original intact, panique"));
        }
    }
    while done < MUTATIONS && start.elapsed() < PER_FILE {
        let base = &bases[rng.below(bases.len())];
        let (what, bytes) = raw_mutation(base, &mut rng);
        if catch_unwind(AssertUnwindSafe(|| run(&bytes))).is_err() {
            failures.push(format!("{label} : {what} : panique\n    octets : {:?}", bytes.iter().take(120).collect::<Vec<_>>()));
        }
        done += 1;
    }
    (done, failures)
}

fn assert_no_panic(label: &str, done: usize, failures: Vec<String>) {
    assert!(done >= 100, "{label} : {done} déformations seulement dans le délai (machine trop chargée ?)");
    assert!(failures.is_empty(), "{label} : {} panique(s) :\n{}", failures.len(), failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
}

/// Trame RPC (tube local) : n'importe quel programme de l'ordinateur peut l'écrire.
fn rpc_frame(op: u32, body: &[u8]) -> ferrocord::rpc::Frame {
    ferrocord::rpc::Frame { op, body: body.to_vec() }
}

#[test]
fn rpc_frames_survive_mutations() {
    use ferrocord::rpc::{Proto, OP_FRAME, OP_HANDSHAKE, OP_PING};
    let handshake = json!({ "v": 1, "client_id": "1234567890123456" });
    let activity = json!({
        "cmd": "SET_ACTIVITY", "nonce": "n-1",
        "args": { "pid": 4242, "activity": {
            "type": 0, "details": "En partie", "state": "Niveau 3",
            "timestamps": { "start": 1_700_000_000, "end": 1_700_003_600 },
            "assets": { "large_image": "grande", "large_text": "Texte", "small_image": "petite" },
            "party": { "id": "p-1", "size": [1, 4] },
            "buttons": [{ "label": "Site", "url": "https://exemple.invalid" }],
            "instance": true } }
    });
    let ready = || {
        let mut p = Proto::default();
        let first = p.handle(&rpc_frame(OP_HANDSHAKE, handshake.to_string().as_bytes()));
        assert!(p.ready() && !first.replies.is_empty(), "la poignée de main intacte doit être comprise");
        p
    };
    // Le banc ne vaut que si la commande intacte est comprise.
    assert!(ready().handle(&rpc_frame(OP_FRAME, activity.to_string().as_bytes())).activity.is_some());

    // Poignée de main déformée (JSON structuré, puis octets bruts), sur un Proto neuf.
    let (done, mut failures) = shake("poignee.json", "RPC", &handshake, &|_, text| {
        let _ = Proto::default().handle(&rpc_frame(OP_HANDSHAKE, text.as_bytes()));
    });
    assert!(done >= 100, "poignée de main : {done} déformations");
    let bases = vec![handshake.to_string().into_bytes(), b"{\"v\":\"1\",\"client_id\":12}".to_vec(), Vec::new()];
    let (n, f) = shake_raw("poignee-octets", &bases, &|b| {
        let _ = Proto::default().handle(&rpc_frame(OP_HANDSHAKE, b));
    });
    assert!(n >= 100);
    failures.extend(f);
    // SET_ACTIVITY déformée, après une poignée de main valide.
    let (done, f) = shake("activite.json", "RPC", &activity, &|_, text| {
        let _ = ready().handle(&rpc_frame(OP_FRAME, text.as_bytes()));
    });
    assert!(done >= 100, "SET_ACTIVITY : {done} déformations");
    failures.extend(f);
    let bases = vec![activity.to_string().into_bytes()];
    let (n, f) = shake_raw("activite-octets", &bases, &|b| {
        let mut p = ready();
        let _ = p.handle(&rpc_frame(OP_FRAME, b));
        let _ = p.handle(&rpc_frame(OP_PING, b));
    });
    assert!(n >= 100);
    failures.extend(f);
    assert!(failures.is_empty(), "{} panique(s) :\n{}", failures.len(), failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn theme_files_survive_mutations() {
    use ferrocord::state::look_prefs::LookPrefs;
    use ferrocord::theme::share::{export, parse, Image, Package};
    let png = {
        let img = image::RgbaImage::from_fn(24, 16, |x, y| image::Rgba([(x * 9) as u8, (y * 13) as u8, 80, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
        out.into_inner()
    };
    let lang = ferrocord::i18n::Lang::Fr;
    let pkg = Package { name: "Braise d hiver".into(), author: "Camille Fictive".into(), tokens: ferrocord::theme::Preset::Sombre.tokens(), look: LookPrefs::default(), image: Some(Image { bytes: Arc::new(png), kind: "png" }) };
    let text = export(&pkg, lang);
    assert!(parse(text.as_bytes(), lang).is_ok(), "le fichier intact doit être lu");
    assert!(text.contains("[image]"), "le fichier d'essai porte une image");
    // Déformé en octets bruts (UTF-8 invalide, troncature…).
    let bases = vec![text.clone().into_bytes(), export(&Package { image: None, ..pkg.clone() }, ferrocord::i18n::Lang::En).into_bytes()];
    let (done, f) = shake_raw("theme-octets", &bases, &|b| {
        let _ = parse(b, lang);
    });
    assert_no_panic("thème (octets)", done, f);
    // Le texte du thème seul, sans l'image (que le décodeur d'image reste hors du banc).
    let text_only = vec![text.lines().take(40).collect::<Vec<_>>().join("\n").into_bytes()];
    let (done, f) = shake_raw("theme-texte", &text_only, &|b| {
        let _ = parse(b, lang);
        let _ = parse(String::from_utf8_lossy(b).as_bytes(), ferrocord::i18n::Lang::En);
    });
    assert_no_panic("thème (texte)", done, f);
}

#[test]
fn signed_manifests_survive_mutations() {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use ferrocord::install::update::manifest::{envelope_json, payload_json_history, verify};
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap_or_else(|_| panic!("clé d'essai"));
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap_or_else(|_| panic!("clé d'essai"));
    let public: [u8; 32] = key.public_key().as_ref().try_into().unwrap_or_else(|_| panic!("clé publique"));
    let intact = payload_json_history("stable", "0.2.0", "https://exemple.invalid/f.exe", &[7; 32], 1234, "Corrections", &[("0.1.9", "notes 0.1.9"), ("0.1.8", "notes 0.1.8")]);
    let signed = |payload: &str| envelope_json(payload, key.sign(payload.as_bytes()).as_ref()).into_bytes();
    assert!(verify(&signed(&intact), &public).is_ok(), "le manifeste intact doit être lu");
    // Charges déformées puis signées : seule la lecture du contenu est mise à l'épreuve.
    let value: Value = serde_json::from_str(&intact).unwrap_or(Value::Null);
    let (done, f) = shake("manifeste.json", "MANIFESTE", &value, &|_, text| {
        let _ = verify(&signed(text), &public);
    });
    assert_no_panic("manifeste (JSON)", done, f);
    // Enveloppes entières déformées (signature fausse, UTF-8 invalide, tronquées).
    let (done, f) = shake_raw("manifeste-octets", &[signed(&intact)], &|b| {
        let _ = verify(b, &public);
    });
    assert_no_panic("manifeste (octets)", done, f);
    // Charges déformées en octets, signées telles quelles quand elles sont du texte.
    let (done, f) = shake_raw("manifeste-charge", &[intact.clone().into_bytes()], &|b| {
        if let Ok(text) = std::str::from_utf8(b) {
            let _ = verify(&signed(text), &public);
        }
    });
    assert_no_panic("manifeste (charge)", done, f);
}
