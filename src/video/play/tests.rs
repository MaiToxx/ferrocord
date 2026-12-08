use super::*;
use crate::video::FrameData;
use std::sync::atomic::AtomicUsize;

/// Source factice : `frames` images grises à 50 i/s, et autant de son à 48 kHz.
struct Fake {
    frames: u64,
    next_video: u64,
    next_audio: u64,
    audio: bool,
    video: bool,
}

const STEP_US: u64 = 20_000;

impl Fake {
    fn new(frames: u64, video: bool, audio: bool) -> Self {
        Fake { frames, next_video: 0, next_audio: 0, audio, video }
    }
}

impl Source for Fake {
    fn info(&self) -> Info {
        Info { duration_us: self.frames * STEP_US, video: self.video.then_some((4, 2)), rotation: 0, audio: self.audio }
    }

    fn video(&mut self) -> Result<Option<Frame>, String> {
        if !self.video || self.next_video >= self.frames {
            return Ok(None);
        }
        let i = self.next_video;
        self.next_video += 1;
        // Le gris suit le numéro de l'image (modulo 200, de 16 à 215).
        Ok(Some(Frame { width: 4, height: 2, pts_us: i * STEP_US, data: FrameData::I420 { y: vec![16 + (i % 200) as u8; 8], u: vec![128; 2], v: vec![128; 2] } }))
    }

    fn audio(&mut self) -> Result<Option<Chunk>, String> {
        if !self.audio || self.next_audio >= self.frames {
            return Ok(None);
        }
        let i = self.next_audio;
        self.next_audio += 1;
        // 20 ms dont chaque échantillon vaut le numéro du morceau (+ 1) / 1000.
        Ok(Some(Chunk { pts_us: i * STEP_US, rate: RATE, channels: 1, samples: vec![(i + 1) as f32 / 1000.0; 960] }))
    }

    fn seek(&mut self, us: u64) -> Result<(), String> {
        // Comme un vrai fichier : la vidéo repart d'une image clé (toutes les 10 images).
        self.next_video = us / STEP_US / 10 * 10;
        self.next_audio = us / STEP_US;
        Ok(())
    }
}

fn counted() -> (Wake, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let wake: Wake = Arc::new(move || {
        c.fetch_add(1, Ordering::Relaxed);
    });
    (wake, n)
}

fn wait_for(h: &Handle, what: &str, ok: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let t0 = Instant::now();
    loop {
        let s = h.snapshot();
        if ok(&s) {
            return s;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "{what} : {s:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn fifo_mixes_in_order_and_drops_what_a_seek_made_stale() {
    let a = AudioOut::default();
    assert_eq!(a.push(&[0.1, 0.2, 0.3, 0.4]), 4);
    let mut out = [1.0f32; 2];
    a.mix(&mut out);
    assert_eq!(out, [1.1, 1.2]);
    // Saut : le reste est périmé, seule la suite sort.
    a.flush();
    assert_eq!(a.push(&[0.5, 0.6]), 2);
    let mut out = [0.0f32; 4];
    a.mix(&mut out);
    assert_eq!(out, [0.5, 0.6, 0.0, 0.0]);
    // Volume, puis pause : rien ne sort et rien n'est perdu.
    a.set_volume(0.5);
    a.push(&[1.0, 1.0]);
    a.set_paused(true);
    let mut out = [0.0f32; 2];
    a.mix(&mut out);
    assert_eq!(out, [0.0, 0.0]);
    a.set_paused(false);
    a.mix(&mut out);
    assert_eq!(out, [0.5, 0.5]);
    // Pleine : l'excédent est refusé, jamais écrasé.
    let big = vec![0.25f32; FIFO_SAMPLES + 10];
    assert_eq!(a.push(&big), FIFO_SAMPLES);
    assert_eq!(a.push(&big), 0);
    assert_eq!(a.buffered(), FIFO_SAMPLES);
}

#[test]
fn stereo_downmix_keeps_left_and_right() {
    assert_eq!(to_stereo(&[0.5, -0.5], 1), vec![0.5, 0.5, -0.5, -0.5]);
    assert_eq!(to_stereo(&[0.1, 0.2], 2), vec![0.1, 0.2]);
    assert_eq!(to_stereo(&[0.1, 0.2, 0.0, 9.0, 9.0, 9.0], 6), vec![0.1, 0.2]);
    assert!(to_stereo(&[1.0], 0).is_empty());
}

#[test]
fn video_plays_in_order_then_sleeps_at_the_end() {
    let (wake, wakes) = counted();
    let h = Handle::loading(wake);
    assert_eq!(h.snapshot().phase, Phase::Loading);
    h.start(|| Ok(Box::new(Fake::new(15, true, false))));
    let mut seen = 0;
    let mut last = None;
    let t0 = Instant::now();
    while h.snapshot().phase != Phase::Ended {
        if let Some((g, p)) = h.take_picture(seen) {
            assert!(g > seen);
            seen = g;
            assert_eq!((p.width, p.height, p.bytes().len()), (4, 2, 32));
            // Jamais de retour en arrière (le gris suit le numéro de l'image).
            assert!(last.is_none_or(|l| p.bytes()[0] >= l));
            last = Some(p.bytes()[0]);
        }
        assert!(t0.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    let s = h.snapshot();
    assert_eq!(s.info.video, Some((4, 2)));
    assert!((2..=15).contains(&s.generation), "{s:?}");
    assert_eq!(s.pos_us, 15 * STEP_US);
    // À la fin, plus aucun réveil : le fil dort (0 redessin au repos).
    let n = wakes.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(wakes.load(Ordering::Relaxed), n);
    // « Lecture » après la fin : tout repart du début.
    h.play();
    wait_for(&h, "reprise", |s| s.phase == Phase::Playing);
    wait_for(&h, "seconde fin", |s| s.phase == Phase::Ended);
    h.close();
}

#[test]
fn pause_freezes_position_and_wakes_nobody() {
    let (wake, wakes) = counted();
    let h = Handle::loading(wake);
    h.start(|| Ok(Box::new(Fake::new(500, true, false))));
    wait_for(&h, "première image", |s| s.generation > 0);
    h.pause();
    wait_for(&h, "pause", |s| s.phase == Phase::Paused);
    std::thread::sleep(Duration::from_millis(30));
    let (n, at) = (wakes.load(Ordering::Relaxed), h.snapshot());
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(wakes.load(Ordering::Relaxed), n, "réveil en pause");
    assert_eq!(h.snapshot(), at);
    assert!(at.pos_us < 2_000_000);
    // Saut en pause : l'image de la position voulue (pas l'image clé qui la
    // précède) est montrée, et la lecture ne repart pas.
    let before = at.generation;
    h.seek(1_100_000);
    let s = wait_for(&h, "saut", |s| s.generation > before);
    assert_eq!((s.phase.clone(), s.pos_us), (Phase::Paused, 1_100_000));
    let (_, p) = h.take_picture(before).unwrap_or_else(|| panic!("image absente"));
    let grey = |i: u8| {
        let mut px = Vec::new();
        let f = Frame { width: 4, height: 2, pts_us: 0, data: FrameData::I420 { y: vec![16 + i; 8], u: vec![128; 2], v: vec![128; 2] } };
        assert!(convert::frame_to_rgba(&f, &mut px).is_ok());
        px[0]
    };
    assert_eq!(p.bytes()[0], grey(55), "image 55 attendue (1,1 s à 50 i/s)");
    h.play();
    wait_for(&h, "reprise", |s| s.phase == Phase::Playing && s.pos_us > 1_100_000);
    h.close();
    assert!(h.is_closed());
}

#[test]
fn audio_reaches_the_output_in_time_and_only_when_it_listens() {
    let h = Handle::loading(Arc::new(|| {}));
    let out = h.audio();
    // Fil audio factice : puise 10 ms toutes les 10 ms environ.
    let stop = Arc::new(AtomicBool::new(false));
    let got = Arc::new(Mutex::new(Vec::<f32>::new()));
    let (stop2, got2, out2) = (stop.clone(), got.clone(), out.clone());
    let mixer = std::thread::spawn(move || {
        while !stop2.load(Ordering::Relaxed) {
            let mut buf = [0.0f32; 960];
            out2.mix(&mut buf);
            got2.lock().unwrap_or_else(PoisonError::into_inner).extend(buf.iter().step_by(2));
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    std::thread::sleep(Duration::from_millis(30));
    h.start(|| Ok(Box::new(Fake::new(25, false, true))));
    wait_for(&h, "fin", |s| s.phase == Phase::Ended);
    std::thread::sleep(Duration::from_millis(50));
    stop.store(true, Ordering::Relaxed);
    let _ = mixer.join();
    let got = got.lock().unwrap_or_else(PoisonError::into_inner);
    // Les morceaux sortent dans l'ordre, sans retour en arrière ni trou au début.
    let heard: Vec<f32> = got.iter().copied().filter(|s| *s != 0.0).collect();
    assert!(heard.len() > 48 * 200, "{} échantillons entendus", heard.len());
    assert!(heard.windows(2).all(|p| p[0] <= p[1]));
    assert!((heard[0] - 0.001).abs() < 1e-6, "début manqué : {}", heard[0]);
}

#[test]
fn audio_without_output_still_ends_on_the_clock() {
    let h = Handle::loading(Arc::new(|| {}));
    h.start(|| Ok(Box::new(Fake::new(10, false, true))));
    let s = wait_for(&h, "fin", |s| s.phase == Phase::Ended);
    assert_eq!(s.pos_us, 10 * STEP_US);
    assert_eq!(h.audio().buffered(), 0, "son poussé sans sortie");
}

#[test]
fn open_failure_is_reported() {
    let h = Handle::loading(Arc::new(|| {}));
    h.start(|| Err("illisible".into()));
    let s = wait_for(&h, "échec", |s| matches!(s.phase, Phase::Failed(_)));
    assert_eq!(s.phase, Phase::Failed("illisible".into()));
    assert!(matches!(open(b"ni son ni image".to_vec(), None).map(|_| ()), Err(OpenError::Unsupported | OpenError::NoDecoder)));
    assert!(matches!(open(b"OggS n'importe quoi".to_vec(), None).map(|_| ()), Err(OpenError::Unsupported)));
}

#[test]
fn pcm_source_cuts_and_seeks() {
    let pcm = crate::audio::clip::Pcm { channels: 1, data: (0..9600).map(|i| i as i16).collect::<Vec<_>>().into() };
    let mut s = PcmSource::new(pcm);
    assert_eq!(s.info(), Info { duration_us: 200_000, audio: true, ..Info::default() });
    let c = s.audio().ok().flatten().unwrap_or_else(|| panic!("vide"));
    assert_eq!((c.pts_us, c.channels, c.samples.len()), (0, 2, 9600));
    assert!(s.seek(150_000).is_ok());
    let c = s.audio().ok().flatten().unwrap_or_else(|| panic!("vide"));
    assert_eq!((c.pts_us, c.samples.len()), (150_000, 4800));
    assert_eq!(c.samples[0], 7200.0 / 32768.0);
    assert!(s.audio().is_ok_and(|c| c.is_none()));
}

#[test]
fn quiet_video_keeps_playing_but_publishes_nothing() {
    let (wake, wakes) = counted();
    let h = Handle::loading(wake);
    h.set_quiet(true);
    assert!(h.is_quiet());
    h.start(|| Ok(Box::new(Fake::new(15, true, true))));
    wait_for(&h, "fin sans image", |s| s.phase == Phase::Ended);
    let s = h.snapshot();
    assert_eq!(s.generation, 0, "aucune image convertie ni publiée");
    assert_eq!(s.pos_us, 15 * STEP_US, "la lecture a suivi son horloge");
    // Les réveils restants sont des changements d'état, pas des images.
    assert!(wakes.load(Ordering::Relaxed) <= 3, "{}", wakes.load(Ordering::Relaxed));
    // La fenêtre revient : les images repartent.
    h.set_quiet(false);
    h.play();
    wait_for(&h, "images de retour", |s| s.generation > 0);
    h.close();
}

#[test]
fn published_buffer_comes_back_and_is_reused() {
    let h = Handle::loading(Arc::new(|| {}));
    h.start(|| Ok(Box::new(Fake::new(500, true, false))));
    wait_for(&h, "première image", |s| s.generation > 0);
    h.pause();
    wait_for(&h, "pause", |s| s.phase == Phase::Paused);
    let before = h.snapshot().generation;
    let (_, first) = h.take_picture(0).unwrap_or_else(|| panic!("image absente"));
    // L'interface rend le tampon de l'image téléversée.
    let mut given = first.pixels;
    given.reserve(64);
    let ptr = given.as_ptr();
    h.give_back(given);
    assert!(h.spare_capacity() >= 64);
    h.seek(600_000);
    wait_for(&h, "saut", |s| s.generation > before);
    let (_, next) = h.take_picture(before).unwrap_or_else(|| panic!("image absente"));
    assert_eq!(next.pixels.as_ptr(), ptr, "la conversion a repris le tampon rendu");
    h.close();
}

#[test]
fn display_at_half_or_less_publishes_the_averaged_half_size() {
    // Source 4 × 2 : affichée en 3 × 2 (rapport > ½), l'image garde sa taille ;
    // affichée en 2 × 1 (rapport ½), elle est moyennée par 2 × 2.
    let h = Handle::loading(Arc::new(|| {}));
    h.set_shown(3, 2);
    h.start(|| Ok(Box::new(Fake::new(500, true, false))));
    wait_for(&h, "première image", |s| s.generation > 0);
    h.pause();
    wait_for(&h, "pause", |s| s.phase == Phase::Paused);
    let before = h.snapshot().generation;
    let (_, p) = h.take_picture(0).unwrap_or_else(|| panic!("image absente"));
    assert_eq!((p.width, p.height), (4, 2));
    h.set_shown(2, 1);
    h.seek(400_000);
    wait_for(&h, "saut", |s| s.generation > before);
    let (_, p) = h.take_picture(before).unwrap_or_else(|| panic!("image absente"));
    assert_eq!((p.width, p.height, p.pixels.len()), (2, 1, 2));
    h.close();
}

/// Une seule image 4 × 2 d'un rouge BT.709 (Y 63, U 102, V 240), et ses couleurs.
struct Red(convert::Color, bool);

impl Source for Red {
    fn info(&self) -> Info {
        Info { duration_us: 1_000_000, video: Some((4, 2)), rotation: 0, audio: false }
    }

    fn video(&mut self) -> Result<Option<Frame>, String> {
        if std::mem::replace(&mut self.1, true) {
            return Ok(None);
        }
        Ok(Some(Frame { width: 4, height: 2, pts_us: 0, data: FrameData::I420 { y: vec![63; 8], u: vec![102; 2], v: vec![240; 2] } }))
    }

    fn audio(&mut self) -> Result<Option<Chunk>, String> {
        Ok(None)
    }

    fn seek(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }

    fn color(&self) -> convert::Color {
        self.0
    }
}

#[test]
fn the_picture_follows_the_colors_of_the_source() {
    let shown = |color: convert::Color| {
        let h = Handle::loading(Arc::new(|| {}));
        h.set_shown(4, 2);
        h.start(move || Ok(Box::new(Red(color, false))));
        wait_for(&h, "première image", |s| s.generation > 0);
        let (_, p) = h.take_picture(0).unwrap_or_else(|| panic!("image absente"));
        h.close();
        [p.bytes()[0], p.bytes()[1], p.bytes()[2]]
    };
    let hd = shown(convert::Color { matrix: convert::Matrix::Bt709, full_range: false });
    assert!(hd[0] >= 254 && hd[1] <= 1 && hd[2] <= 1, "BT.709 : {hd:?}");
    let sd = shown(convert::Color::default());
    assert!(sd[0] < 250, "BT.601 : {sd:?}");
}

/// Source dont les couleurs changent après la première image (le décodeur
/// H.264 ne les connaît qu'une fois la VUI lue) : `color()` ne rend le
/// BT.709 qu'à partir du troisième appel de `video()`.
struct Late {
    calls: u64,
}

impl Source for Late {
    fn info(&self) -> Info {
        Info { duration_us: 100_000, video: Some((4, 2)), rotation: 0, audio: false }
    }

    fn video(&mut self) -> Result<Option<Frame>, String> {
        self.calls += 1;
        if self.calls > 5 {
            return Ok(None);
        }
        Ok(Some(Frame { width: 4, height: 2, pts_us: (self.calls - 1) * STEP_US, data: FrameData::I420 { y: vec![63; 8], u: vec![102; 2], v: vec![240; 2] } }))
    }

    fn audio(&mut self) -> Result<Option<Chunk>, String> {
        Ok(None)
    }

    fn seek(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }

    fn color(&self) -> convert::Color {
        if self.calls >= 3 { convert::Color { matrix: convert::Matrix::Bt709, full_range: false } } else { convert::Color::default() }
    }
}

#[test]
fn a_color_label_found_after_the_first_picture_reaches_the_conversion() {
    let h = Handle::loading(Arc::new(|| {}));
    h.set_shown(4, 2);
    h.start(|| Ok(Box::new(Late { calls: 0 })));
    wait_for(&h, "fin", |s| s.phase == Phase::Ended);
    // La dernière image publiée suit les couleurs annoncées entre-temps.
    let (_, p) = h.take_picture(0).unwrap_or_else(|| panic!("image absente"));
    let px = [p.bytes()[0], p.bytes()[1], p.bytes()[2]];
    h.close();
    assert!(px[0] >= 254 && px[1] <= 1 && px[2] <= 1, "BT.709 attendu : {px:?}");
}

/// 30 images à 50 i/s dont le cinquième appel de `video()` dort 300 ms (un bloc
/// que le réseau n'a pas encore rendu).
struct Stalls {
    calls: u64,
}

impl Source for Stalls {
    fn info(&self) -> Info {
        Info { duration_us: 30 * STEP_US, video: Some((4, 2)), rotation: 0, audio: false }
    }

    fn video(&mut self) -> Result<Option<Frame>, String> {
        if self.calls >= 30 {
            return Ok(None);
        }
        if self.calls == 4 {
            std::thread::sleep(Duration::from_millis(300));
        }
        self.calls += 1;
        Ok(Some(Frame { width: 4, height: 2, pts_us: (self.calls - 1) * STEP_US, data: FrameData::I420 { y: vec![100; 8], u: vec![128; 2], v: vec![128; 2] } }))
    }

    fn audio(&mut self) -> Result<Option<Chunk>, String> {
        Ok(None)
    }

    fn seek(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_slow_source_call_does_not_make_the_playback_jump() {
    let h = Handle::loading(Arc::new(|| {}));
    h.set_shown(4, 2);
    h.start(|| Ok(Box::new(Stalls { calls: 0 })));
    wait_for(&h, "fin", |s| s.phase == Phase::Ended);
    let s = h.snapshot();
    h.close();
    // Sans recalage, l'horloge aurait avancé de 300 ms pendant l'attente et une
    // quinzaine d'images auraient été jetées ; ici la plupart sont montrées.
    assert!(s.generation >= 20, "{} images montrées sur 30", s.generation);
}

/// `Fake` image et son dont le onzième appel de `video()` dort 300 ms.
struct SlowVideo(Fake);

impl Source for SlowVideo {
    fn info(&self) -> Info {
        self.0.info()
    }

    fn video(&mut self) -> Result<Option<Frame>, String> {
        if self.0.next_video == 10 {
            std::thread::sleep(Duration::from_millis(300));
        }
        self.0.video()
    }

    fn audio(&mut self) -> Result<Option<Chunk>, String> {
        self.0.audio()
    }

    fn seek(&mut self, us: u64) -> Result<(), String> {
        self.0.seek(us)
    }
}

#[test]
fn a_slow_source_call_keeps_the_sound_and_the_picture_together() {
    let h = Handle::loading(Arc::new(|| {}));
    let out = h.audio();
    let stop = Arc::new(AtomicBool::new(false));
    // Dernier morceau entendu (son numéro + 1).
    let heard = Arc::new(AtomicUsize::new(0));
    let (stop2, heard2) = (stop.clone(), heard.clone());
    // Fil audio factice à vitesse réelle : puise exactement ce que la durée écoulée
    // permet (48 kHz, stéréo), comme une vraie carte son.
    let mixer = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut pulled = 0usize;
        while !stop2.load(Ordering::Relaxed) {
            let due = (t0.elapsed().as_micros() as usize * RATE as usize / 1_000_000) * 2;
            while pulled + 960 <= due {
                let mut buf = [0.0f32; 960];
                out.mix(&mut buf);
                if let Some(v) = buf.iter().rev().find(|v| **v != 0.0) {
                    heard2.store((v * 1000.0).round() as usize, Ordering::Relaxed);
                }
                pulled += 960;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    h.start(|| Ok(Box::new(SlowVideo(Fake::new(60, true, true)))));
    wait_for(&h, "après l'attente", |s| s.pos_us >= 800_000);
    let s = h.snapshot();
    let n = heard.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    let _ = mixer.join();
    h.close();
    // Le morceau entendu et la position publiée ne s'écartent pas de plus de trois
    // morceaux (60 ms) ; sans correction, le son devance l'image de 150 ms.
    let pos = (s.pos_us / STEP_US) as i64;
    assert!((n as i64 - 1 - pos).abs() <= 3, "son {} contre image {pos}", n as i64 - 1);
}

#[test]
fn the_network_wait_of_a_ranged_file_is_shown_then_cleared() {
    use crate::video::play::ranges::{Fetch, Ranged, BLOCK};
    struct Slow;
    impl Fetch for Slow {
        fn fetch(&self, _: u64, len: usize) -> Result<Vec<u8>, String> {
            std::thread::sleep(Duration::from_millis(300));
            Ok(vec![0; len])
        }
    }
    let file = Ranged::new(Slow, 4 * BLOCK as u64, vec![0; BLOCK]);
    let h = Handle::loading(Arc::new(|| {}));
    h.watch_network(&file);
    assert!(!h.snapshot().buffering);
    // Un bloc absent : la lecture attend, l'interface le sait.
    let reader = file.clone();
    let t = std::thread::spawn(move || reader.read_at(2 * BLOCK as u64, &mut [0u8; 10]));
    wait_for(&h, "attente", |s| s.buffering);
    assert_eq!(t.join().unwrap_or_else(|_| panic!("fil")).unwrap_or(0), 10);
    wait_for(&h, "fin de l'attente", |s| !s.buffering);
    file.close();
}
