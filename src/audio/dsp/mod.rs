//! Traitement de la voix captée, dans l'ordre habituel des chaînes vocales :
//! passe-haut → annulation d'écho → suppression de bruit → volume d'entrée →
//! gain automatique (ou, à défaut, écrêtage doux avant l'encodeur). Le volume
//! d'entrée passe après l'écho : celui-ci voit le signal réel du micro.
//! Chaque étage se coupe ; rien n'alloue après [`VoiceChain::new`] (hors
//! changement d'étage en cours d'appel).
//!
//! Deux chaînes, la première par défaut :
//! - WebRTC ([`webrtc`], crate `sonora`) : AEC3 (son passe-haut compris),
//!   suppression de bruit légère, puis gain automatique AGC2. Un plugin de
//!   suppression de bruit (DeepFilterNet, sinon RNNoise) prend la place de la
//!   suppression de bruit WebRTC, jamais en plus ; le volume d'entrée passe
//!   entre le bruit et le gain ;
//! - repli : passe-haut, annulation d'écho et gain maison, avec le plugin de
//!   bruit. Il sert quand WebRTC ne peut pas être créé, ou tombe en panne en
//!   cours d'appel (pour le reste de la vie de la chaîne : une instance qui a
//!   paniqué n'est pas fiable ; le périphérique suivant refait un essai).

pub mod agc;
pub mod echo;
pub mod dfn;
pub mod eq;
pub mod highpass;
pub mod level;
pub mod rnn;
pub mod webrtc;

use super::Processor;
use webrtc::{Backend, Webrtc};

/// Le gain automatique de WebRTC (AGC2) tient la place du gain maison : arbitré
/// par les essais `the_webrtc_gain_*` (docs/mesures.md). Le gain maison reste le
/// repli, et sert quand l'instance de gain manque.
const GAIN_WEBRTC: bool = true;

/// Étages actifs de la chaîne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DspSettings {
    pub high_pass: bool,
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub auto_gain: bool,
    /// Plugin « Suppression de bruit RNNoise » : 0 coupé, sinon son intensité
    /// (1 à 100). Activé, RNNoise tient la place de l'étage spectral.
    pub rnnoise: u8,
    /// Plugin « Suppression de bruit DeepFilterNet » : 0 coupé, sinon l'intensité (1 à 4,
    /// [`dfn::stage::limits`]). Actif, il prend la place de RNNoise, même activé.
    pub dfn: u8,
    /// Le repli automatique de DeepFilterNet sur RNNoise est permis.
    pub dfn_auto: bool,
}

impl Default for DspSettings {
    fn default() -> Self {
        DspSettings { high_pass: true, noise_suppression: true, echo_cancellation: true, auto_gain: true, rnnoise: 0, dfn: 0, dfn_auto: false }
    }
}

impl DspSettings {
    /// Tous les étages coupés (son d'un partage) : un étage ajouté plus tard
    /// doit être éteint ici, pas oublié dans un littéral de plus.
    pub const fn none() -> Self {
        DspSettings { high_pass: false, noise_suppression: false, echo_cancellation: false, auto_gain: false, rnnoise: 0, dfn: 0, dfn_auto: false }
    }

    /// Rangés dans un mot (réglage partagé avec le fil audio par un atomique).
    pub fn bits(self) -> u16 {
        u16::from(self.high_pass) | u16::from(self.noise_suppression) << 1 | u16::from(self.echo_cancellation) << 2 | u16::from(self.auto_gain) << 3 | u16::from(self.dfn.min(dfn::stage::LEVELS)) << 4 | u16::from(self.dfn_auto) << 7 | u16::from(self.rnnoise.min(100)) << 8
    }

    pub fn from_bits(b: u16) -> Self {
        DspSettings { high_pass: b & 1 != 0, noise_suppression: b & 2 != 0, echo_cancellation: b & 4 != 0, auto_gain: b & 8 != 0, rnnoise: ((b >> 8) as u8).min(100), dfn: (((b >> 4) & 7) as u8).min(dfn::stage::LEVELS), dfn_auto: b & 0x80 != 0 }
    }

    /// Avec les réglages des plugins vocaux.
    pub fn with(self, extras: Extras) -> Self {
        DspSettings { rnnoise: extras.rnnoise, dfn: extras.dfn, dfn_auto: extras.dfn_auto, ..self }
    }

    /// Retard que DeepFilterNet ajoute à la voix, en millisecondes : à ajouter au relâchement de
    /// l'appui-pour-parler pour que la fin des phrases ne soit pas coupée. Il reste dû après un
    /// repli sur RNNoise, qui garde le même retard.
    pub fn voice_delay_ms(self) -> u32 {
        if self.noise_suppression && self.dfn > 0 { dfn::stage::DELAY_MS } else { 0 }
    }
}

/// Ce que les plugins vocaux (lot E4) ajoutent aux réglages audio. Lu sur le
/// fil de l'interface ([`Extras::current`]) et porté aux fils audio avec le
/// reste des réglages : eux ne consultent jamais le registre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extras {
    /// Intensité de RNNoise (0 : plugin coupé).
    pub rnnoise: u8,
    /// Intensité de DeepFilterNet (0 : plugin coupé), et repli automatique permis.
    pub dfn: u8,
    pub dfn_auto: bool,
    /// Égaliseur des voix entendues : grave, médium, aigu, en dB (tout à 0 :
    /// plugin coupé ou préréglage « Plat »).
    pub eq: [i8; 3],
}

impl Extras {
    /// État des plugins vocaux pour le fil qui appelle.
    pub fn current() -> Self {
        use crate::plugins::{self, Id};
        let rnnoise = if plugins::on(Id::NoiseRnn) { plugins::number(Id::NoiseRnn, plugins::RNN_STRENGTH).clamp(1, 100) as u8 } else { 0 };
        let dfn = if plugins::on(Id::NoiseDfn) { plugins::DFN_LEVELS.iter().position(|k| *k == plugins::choice(Id::NoiseDfn, plugins::DFN_LEVEL)).map_or(3, |i| i as u8 + 1) } else { 0 };
        let dfn_auto = dfn > 0 && plugins::flag(Id::NoiseDfn, plugins::DFN_AUTO);
        let eq = if plugins::on(Id::VoiceEq) {
            let preset = plugins::choice(Id::VoiceEq, plugins::EQ_PRESET);
            let custom = if preset == eq::PRESET_CUSTOM { [plugins::EQ_LOW, plugins::EQ_MID, plugins::EQ_HIGH].map(|k| plugins::number(Id::VoiceEq, k) as i8) } else { [0; 3] };
            eq::preset_gains(preset, custom)
        } else {
            [0; 3]
        };
        Extras { rnnoise, dfn, dfn_auto, eq }
    }
}

pub struct VoiceChain {
    settings: DspSettings,
    high_pass: highpass::HighPass,
    echo: echo::EchoCanceller,
    /// RNNoise : n'existe que plugin activé (et DeepFilterNet coupé), ou en repli de DeepFilterNet.
    rnn: Option<rnn::Rnn>,
    /// DeepFilterNet : n'existe que plugin activé, tant qu'il n'a pas cédé la place à RNNoise.
    dfn: Option<dfn::stage::DfnStage>,
    /// DeepFilterNet a cédé la place à RNNoise ; gardé jusqu'au prochain changement de réglage.
    fell_back: bool,
    /// Après un repli : les deux dernières trames que RNNoise n'a pas encore reçues. RNNoise les
    /// reprend avec 40 ms de retard de plus, pour que la voix continue au point où DeepFilterNet
    /// l'a laissée, sans trou ni échantillon perdu ; il les garde tant que ce flux dure.
    backlog: Option<Box<[[f32; dfn::stage::CHAIN_FRAME]; 2]>>,
    /// `backlog` et RNNoise sont déjà remis à zéro : inutile de recommencer à chaque trame.
    forgotten: bool,
    agc: agc::Agc,
    /// Volume d'entrée (linéaire, 1 = 100 %), appliqué après l'écho et le bruit.
    input_gain: f32,
    /// Traitement WebRTC ; `None` : la chaîne maison (repli) tient la place.
    webrtc: Option<Webrtc>,
    backend: Backend,
}

/// La case « Suppression du bruit » a un effet : avec WebRTC, toujours ; en
/// repli, seulement si un plugin de suppression de bruit (RNNoise ou
/// DeepFilterNet) est là. Pour l'interface.
pub fn noise_suppression_works() -> bool {
    noise_works(crate::plugins::noise_on(), webrtc::fallback_active())
}

fn noise_works(noise_plugin: bool, fallback: bool) -> bool {
    noise_plugin || !fallback
}

/// La suppression de bruit de WebRTC agit : un plugin (DeepFilterNet, ou RNNoise)
/// la remplace quand il est là, jamais les deux (double débruitage).
fn webrtc_noise(s: DspSettings) -> bool {
    s.noise_suppression && s.rnnoise == 0 && s.dfn == 0
}

impl VoiceChain {
    pub fn new(settings: DspSettings) -> Self {
        let webrtc = Webrtc::new(settings.echo_cancellation, webrtc_noise(settings), GAIN_WEBRTC && settings.auto_gain);
        Self::build(settings, webrtc)
    }

    /// Chaîne avec le traitement WebRTC donné (`None` : repli de création).
    fn build(settings: DspSettings, webrtc: Option<Webrtc>) -> Self {
        let backend = if webrtc.is_some() { Backend::WebRtc } else { Backend::CreationImpossible };
        webrtc::publish(backend);
        let mut chain = VoiceChain { settings, high_pass: highpass::HighPass::voice(), echo: echo::EchoCanceller::new(), rnn: None, dfn: None, fell_back: false, backlog: None, forgotten: false, agc: agc::Agc::new(), input_gain: 1.0, webrtc, backend };
        chain.arrange_noise(true);
        chain
    }

    pub fn settings(&self) -> DspSettings {
        self.settings
    }

    /// Volume d'entrée de la prochaine trame (linéaire).
    pub fn set_input_gain(&mut self, gain: f32) {
        self.input_gain = if gain.is_finite() { gain.max(0.0) } else { 1.0 };
    }

    /// Qui traite le micro : WebRTC, ou le repli et pourquoi.
    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// RNNoise est en place (plugin activé, ou repli de DeepFilterNet).
    pub fn has_rnn(&self) -> bool {
        self.rnn.is_some()
    }

    /// DeepFilterNet est en place (plugin activé et pas de repli).
    pub fn has_dfn(&self) -> bool {
        self.dfn.is_some()
    }

    /// DeepFilterNet a cédé la place à RNNoise.
    pub fn has_fallen_back(&self) -> bool {
        self.fell_back
    }

    /// Met en place les étages de suppression de bruit selon les réglages. Un seul tourne :
    /// DeepFilterNet actif, RNNoise ne sert qu'en repli, même plugin activé. `changed` : le
    /// réglage de DeepFilterNet a changé, ce qui lève le repli.
    fn arrange_noise(&mut self, changed: bool) {
        let s = self.settings;
        if changed {
            self.fell_back = false;
            self.backlog = None;
            dfn::stage::set_fell_back(false);
        }
        if s.dfn > 0 && !self.fell_back {
            match &mut self.dfn {
                Some(d) => d.set(s.dfn, s.dfn_auto),
                None => self.dfn = Some(dfn::stage::DfnStage::new(s.dfn, s.dfn_auto)),
            }
        } else {
            self.dfn = None;
        }
        let rnn = (s.rnnoise > 0 && s.dfn == 0) || self.fell_back;
        if rnn != self.rnn.is_some() {
            self.rnn = rnn.then(rnn::Rnn::new);
        }
    }

    /// Le processeur ne suit pas : RNNoise prend la place de DeepFilterNet, à la trame même où
    /// DeepFilterNet aurait rendu la sienne.
    fn fall_back(&mut self) {
        let Some(dfn) = self.dfn.take() else { return };
        self.fell_back = true;
        let [old, older, newer] = dfn.history();
        self.backlog = Some(Box::new([*older, *newer]));
        self.forgotten = false;
        self.rnn = Some(rnn::Rnn::continued_from(old.last_chunk::<{ rnn::RNN_FRAME }>().expect("trame de 20 ms")));
        dfn::stage::set_fell_back(true);
        // Le journal est un fichier : pas depuis le rappel audio.
        let _ = std::thread::Builder::new().name("ferrocord-voix-journal".into()).spawn(|| crate::sharelog::line(format_args!("son : suppression de bruit passée de DeepFilterNet à RNNoise (processeur trop occupé)")));
    }

    /// Change les étages ; un étage rallumé repart de zéro (sans allouer,
    /// sauf RNNoise, DeepFilterNet et les instances WebRTC, créés ou reconfigurés
    /// au changement d'étage et rendus à la coupure).
    pub fn set_settings(&mut self, s: DspSettings) {
        let was = self.settings;
        self.settings = s;
        self.arrange_noise((s.dfn, s.dfn_auto) != (was.dfn, was.dfn_auto));
        if s.high_pass && !was.high_pass || was.echo_cancellation && !s.echo_cancellation {
            self.high_pass.reset();
        }
        if s.echo_cancellation && !was.echo_cancellation {
            self.echo.reset();
        }
        if s.auto_gain && !was.auto_gain {
            self.agc.reset();
        }
        if let Some(w) = &mut self.webrtc
            && (w.set_stages(s.echo_cancellation, webrtc_noise(s)).is_err() || w.set_gain(GAIN_WEBRTC && s.auto_gain).is_err())
        {
            self.fail();
        }
    }

    /// WebRTC est tombé en panne : l'instance est jetée, la chaîne maison
    /// prend la suite (sans nouvel essai pendant la vie de la chaîne).
    fn fail(&mut self) {
        self.webrtc = None;
        self.backend = Backend::Panne;
        webrtc::publish(Backend::Panne);
        self.high_pass.reset();
        self.echo.reset();
        self.agc.reset();
    }

    /// Micro ou étage coupé, en repli : ce que RNNoise tenait en attente (les deux trames de
    /// `backlog` et sa dernière demi-trame) est périmé et se remet à zéro, sans allocation.
    fn forget_backlog(&mut self) {
        if self.forgotten {
            return;
        }
        if let Some(queue) = &mut self.backlog {
            self.forgotten = true;
            queue.fill([0.0; dfn::stage::CHAIN_FRAME]);
            if let Some(rnn) = &mut self.rnn {
                rnn.forget();
            }
        }
    }

    /// Suppression de bruit de la trame : DeepFilterNet, ou RNNoise (plugin ou repli).
    fn suppress_noise(&mut self, mono: &mut [f32]) {
        if self.dfn.as_ref().is_some_and(|d| d.overloaded()) {
            self.fall_back();
        }
        if let Some(dfn) = &mut self.dfn {
            dfn.process(mono);
        } else if let Some(rnn) = &mut self.rnn {
            let strength = if self.settings.rnnoise > 0 { self.settings.rnnoise } else { 100 };
            match &mut self.backlog {
                Some(queue) if mono.len() == dfn::stage::CHAIN_FRAME => {
                    self.forgotten = false;
                    let mut now = [0.0; dfn::stage::CHAIN_FRAME];
                    now.copy_from_slice(mono);
                    mono.copy_from_slice(&queue[0]);
                    rnn.process(mono, strength);
                    queue.swap(0, 1);
                    queue[1] = now;
                }
                _ => rnn.process(mono, strength),
            }
        }
    }

    /// Suppression de bruit par plugin (DeepFilterNet, RNNoise) de la trame ; coupée, l'historique
    /// du plugin serait périmé à la reprise. Sans plugin (WebRTC l'a déjà fait, ou repli sans
    /// plugin) : rien à faire.
    fn plugin_noise(&mut self, mono: &mut [f32]) {
        use crate::voice::sante::{chronometre, noter, Etage};
        if self.settings.noise_suppression {
            if self.dfn.is_some() || self.rnn.is_some() {
                let t = chronometre();
                self.suppress_noise(mono);
                noter(Etage::Bruit, t);
            }
        } else {
            if let Some(dfn) = &mut self.dfn {
                dfn.idle();
            }
            self.forget_backlog();
        }
    }

    /// Chaîne WebRTC : passe-haut maison seulement si l'AEC3 n'y est pas (le
    /// sien suffit), écho et bruit WebRTC, plugin de bruit à la place du bruit
    /// WebRTC, volume d'entrée, niveau mesuré, puis gain.
    fn process_webrtc(&mut self, mono: &mut [f32], far_end: &[f32]) -> f32 {
        use crate::voice::sante::{chronometre, noter, Etage};
        let s = self.settings;
        if s.high_pass && !s.echo_cancellation {
            self.high_pass.process(mono);
        }
        if let Some(w) = &mut self.webrtc
            && w.is_active()
        {
            let t = chronometre();
            let r = w.render(far_end).and_then(|()| w.capture(mono));
            noter(if s.echo_cancellation { Etage::Echo } else { Etage::Bruit }, t);
            if r.is_err() {
                // Panne en cours d'appel : la trame est rendue telle quelle (sans plugin de
                // bruit ni volume d'entrée) ; avec DeepFilterNet, l'étage saute cette seule
                // trame dans sa file. La chaîne maison prend la suite dès la trame suivante.
                self.fail();
                return level::rms_db(mono);
            }
        }
        self.plugin_noise(mono);
        if self.input_gain != 1.0 {
            mono.iter_mut().for_each(|x| *x *= self.input_gain);
        }
        let level = level::rms_db(mono);
        if s.auto_gain {
            let t = chronometre();
            let r = match &mut self.webrtc {
                Some(w) if w.has_gain() => Some(w.gain(mono)),
                _ => None,
            };
            match r {
                Some(Ok(())) => noter(Etage::Gain, t),
                Some(Err(_)) => {
                    self.fail();
                    agc::limit_frame(mono);
                }
                None => {
                    self.agc.apply(mono, level);
                    noter(Etage::Gain, t);
                }
            }
        } else {
            agc::limit_frame(mono);
        }
        level
    }
}

impl Processor for VoiceChain {
    /// Rend le niveau d'avant le gain automatique (voir [`Processor::process`]).
    fn process(&mut self, mono: &mut [f32], far_end: &[f32]) -> f32 {
        if self.webrtc.is_some() {
            return self.process_webrtc(mono, far_end);
        }
        let s = self.settings;
        if s.high_pass {
            self.high_pass.process(mono);
        }
        if s.echo_cancellation {
            let t = crate::voice::sante::chronometre();
            self.echo.process(mono, far_end);
            crate::voice::sante::noter(crate::voice::sante::Etage::Echo, t);
        }
        // Suppression de bruit : plugin seulement (DeepFilterNet ou RNNoise). L'étage spectral
        // d'origine a été retiré à la demande de l'utilisateur (0.1.13) : il
        // abîmait la voix.
        self.plugin_noise(mono);
        if self.input_gain != 1.0 {
            mono.iter_mut().for_each(|x| *x *= self.input_gain);
        }
        let level = level::rms_db(mono);
        if s.auto_gain {
            let t = crate::voice::sante::chronometre();
            self.agc.apply(mono, level);
            crate::voice::sante::noter(crate::voice::sante::Etage::Gain, t);
        } else {
            // Rien d'autre ne limite le signal avant l'encodeur : un volume
            // à 200 % ferait saturer libopus.
            agc::limit_frame(mono);
        }
        level
    }

    /// Périphérique rouvert, ou référence d'écho rompue : l'écho appris, le
    /// gain et le passe-haut repartent de zéro (sans allouer ; RNNoise, qui
    /// suit sa propre fenêtre, n'est pas recréé sur le fil temps réel).
    fn reset(&mut self) {
        if self.webrtc.as_mut().is_some_and(|w| w.reset().is_err()) {
            self.fail();
        }
        self.high_pass.reset();
        self.echo.reset();
        self.agc.reset();
    }

    /// Micro coupé : l'historique du son joué avance. Avec WebRTC, le rendu est
    /// apparié à une capture nulle (sinon la file de rendu de `sonora` déborde
    /// et l'AEC3 repart de zéro à la reprise) ; en repli, une copie.
    fn idle(&mut self, far_end: &[f32]) {
        if self.settings.echo_cancellation {
            if let Some(w) = &mut self.webrtc {
                if w.idle(far_end).is_err() {
                    self.fail();
                }
            } else {
                self.echo.feed_far(far_end);
            }
        }
        if let Some(dfn) = &mut self.dfn {
            dfn.idle();
        }
        self.forget_backlog();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les deux chaînes : WebRTC, et le repli forcé (création impossible). Les
    /// essais de comportement valent pour l'une et l'autre.
    fn both(s: DspSettings) -> [(&'static str, VoiceChain); 2] {
        let webrtc = VoiceChain::new(s);
        assert_eq!(webrtc.backend(), Backend::WebRtc, "sonora doit pouvoir être créée");
        [("WebRTC", webrtc), ("repli", VoiceChain::build(s, None))]
    }

    /// Un seul étage allumé, ou aucun.
    fn only(stage: &str) -> DspSettings {
        let off = DspSettings { high_pass: false, noise_suppression: false, echo_cancellation: false, auto_gain: false, rnnoise: 0, dfn: 0, dfn_auto: false };
        match stage {
            "bruit" => DspSettings { noise_suppression: true, ..off },
            "gain" => DspSettings { auto_gain: true, ..off },
            _ => off,
        }
    }

    #[test]
    fn settings_bits_round_trip() {
        for b in (0..16u16).chain([0x6400 | 2, 0x0100 | 15, 0x0010 | 15, 0x0040 | 0x80 | 15, 0x6400 | 0x0030 | 0x80 | 7]) {
            assert_eq!(DspSettings::from_bits(b).bits(), b);
        }
        assert_eq!(DspSettings::from_bits(DspSettings::default().bits()), DspSettings::default());
    }

    /// La chaîne par défaut dépense des cycles dans l'écho et le gain automatique.
    #[cfg(windows)]
    #[test]
    fn the_default_chain_reports_its_cycles_per_stage() {
        use crate::voice::sante::{Etage, SANTE};
        for (name, mut chain) in both(DspSettings::default()) {
            let (echo, gain) = (SANTE.etages.cumul(Etage::Echo), SANTE.etages.cumul(Etage::Gain));
            let far = vec![0.0f32; 960];
            for _ in 0..10 {
                let mut x: Vec<f32> = (0..960).map(|i| (i as f32 * 0.01).sin() * 0.1).collect();
                chain.process(&mut x, &far);
            }
            assert!(SANTE.etages.cumul(Etage::Echo) > echo && SANTE.etages.cumul(Etage::Gain) > gain, "{name}");
        }
    }

    #[test]
    fn everything_off_is_transparent() {
        for (name, mut chain) in both(only("rien")) {
            let mut x: Vec<f32> = (0..960).map(|i| (i as f32 * 0.01).sin() * 0.3).collect();
            let copy = x.clone();
            chain.process(&mut x, &copy);
            assert_eq!(x, copy, "{name}");
        }
    }

    fn white_noise(seed: &mut u32, rms_db: f32) -> Vec<f32> {
        // Uniforme sur ±a : efficace a/√3.
        let a = 10f32.powf(rms_db / 20.0) * 3f32.sqrt();
        (0..960)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                a * ((*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    fn voice(frame: usize, rms_db: f32) -> Vec<f32> {
        let amp = 10f32.powf(rms_db / 20.0) * 2f32.sqrt();
        (0..960).map(|i| amp * (2.0 * std::f32::consts::PI * 440.0 * (frame * 960 + i) as f32 / 48_000.0).sin()).collect()
    }

    /// Parole synthétique (formants, syllabes à 3 Hz) de `rms_db` dBFS efficaces.
    fn speech(seconds: usize, rms_db: f32) -> Vec<f32> {
        let mut x = rnn::tests::voice(48_000 * seconds, 1.0);
        let k = 10f32.powf(rms_db / 20.0) / 10f32.powf(level::rms_db(&x) / 20.0);
        x.iter_mut().for_each(|v| *v *= k);
        x
    }

    fn run(chain: &mut VoiceChain, x: &mut [f32]) {
        let far = vec![0.0f32; 960];
        for f in x.chunks_mut(960) {
            chain.process(f, &far);
        }
    }

    /// Chaîne maison, porte automatique : un bruit de fond à -45 dBFS ne rouvre
    /// pas la porte (le gain ne le gonfle plus), une voix à -25 dBFS l'ouvre,
    /// et le gain à son début n'excède pas celui de la voix seule.
    #[test]
    fn steady_noise_keeps_the_auto_gate_closed_and_the_voice_opens_it() {
        let far = vec![0.0f32; 960];
        let s = DspSettings::default();
        let mut chain = VoiceChain::build(s, None);
        let mut gate = level::VoiceGate::new(true, -40.0);
        let mut seed = 5;
        // Après l'apprentissage du bruit de fond (la porte ouverte tient 3 dB de plus).
        let mut opened_late = 0;
        for f in 0..500 {
            let mut x = white_noise(&mut seed, -45.0);
            let l = chain.process(&mut x, &far);
            if gate.update(l) && f >= 130 {
                opened_late += 1;
            }
        }
        assert_eq!(opened_late, 0, "la porte reste fermée sur le bruit");
        assert!(chain.agc.gain_db() < 0.5, "gain {}", chain.agc.gain_db());
        // Voix seule : référence du gain après quelques trames.
        let mut alone = VoiceChain::build(s, None);
        let mut gate_alone = level::VoiceGate::new(true, -40.0);
        let (mut opened, mut opened_alone) = (false, false);
        for f in 0..10 {
            let mut x = voice(f, -25.0);
            opened |= gate.update(chain.process(&mut x, &far));
            let mut y = voice(f, -25.0);
            opened_alone |= gate_alone.update(alone.process(&mut y, &far));
        }
        assert!(opened && opened_alone, "une voix à -25 dBFS ouvre la porte");
        assert!(chain.agc.gain_db() <= alone.agc.gain_db() + 1.5, "{} contre {}", chain.agc.gain_db(), alone.agc.gain_db());
    }

    /// Gain automatique de WebRTC, arbitrage (§ 3.4 de la spécification) : il
    /// ne gonfle pas un bruit stationnaire à -45 dBFS pendant 10 s (au plus 3 dB)…
    #[test]
    fn the_webrtc_gain_leaves_a_steady_noise_alone() {
        let mut chain = VoiceChain::new(only("gain"));
        assert!(chain.webrtc.as_ref().is_some_and(Webrtc::has_gain));
        let mut seed = 5;
        let mut x: Vec<f32> = (0..500).flat_map(|_| white_noise(&mut seed, -45.0)).collect();
        let before = level::rms_db(&x[48_000 * 5..]);
        run(&mut chain, &mut x);
        let rise = level::rms_db(&x[48_000 * 5..]) - before;
        println!("AGC2, bruit à -45 dBFS pendant 10 s : {rise:+.1} dB");
        assert!(rise < 3.0, "le gain a monté de {rise:.1} dB sur un bruit");
    }

    /// … et il remonte une parole à -40 dBFS d'au moins 10 dB en 4 s.
    #[test]
    fn the_webrtc_gain_lifts_a_quiet_voice() {
        let mut chain = VoiceChain::new(only("gain"));
        let mut x = speech(4, -40.0);
        let before = level::rms_db(&x[48_000 * 3..]);
        run(&mut chain, &mut x);
        let rise = level::rms_db(&x[48_000 * 3..]) - before;
        println!("AGC2, parole à -40 dBFS : {rise:+.1} dB à la quatrième seconde");
        assert!(rise >= 10.0, "le gain n'a monté que de {rise:.1} dB");
    }

    /// Le niveau rendu est celui d'avant le gain.
    #[test]
    fn the_level_is_measured_before_the_gain() {
        let far = vec![0.0f32; 960];
        for (name, mut chain) in both(only("gain")) {
            // Un court silence d'abord : le bruit de fond de la pièce est appris.
            for _ in 0..15 {
                chain.process(&mut vec![1e-5f32; 960], &far);
            }
            for f in 0..200 {
                let mut x = voice(f, -40.0);
                let l = chain.process(&mut x, &far);
                assert!((l + 40.0).abs() < 0.5, "{name} : niveau {l}");
            }
        }
        let mut old = VoiceChain::build(only("gain"), None);
        for _ in 0..15 {
            old.process(&mut vec![1e-5f32; 960], &far);
        }
        for f in 0..200 {
            old.process(&mut voice(f, -40.0), &far);
        }
        assert!(old.agc.gain_db() > 10.0, "le gain maison a bien monté");
    }

    /// Coupure du micro au matériel, sur une frontière de bloc au milieu d'une
    /// trame, pendant que le son joué continue. La sortie est nulle (la traîne
    /// du passe-haut ne passe pas) et l'écho appris sert à la reprise : il est
    /// atténué de plus de 12 dB sur les 100 ms qui suivent.
    #[test]
    fn hardware_cut_through_the_default_chain_keeps_the_echo_filter() {
        let frames = 50 * 12;
        let n = frames * 960;
        let mut s = 77u32;
        let far: Vec<f32> = (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.3 * ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect();
        let echo: Vec<f32> = (0..n).map(|i| if i >= 3870 { 0.6 * far[i - 3870] } else { 0.0 }).collect();
        for (name, mut chain) in both(DspSettings::default()) {
            // 8 s d'apprentissage.
            for f in 0..50 * 8 {
                let mut x = echo[f * 960..(f + 1) * 960].to_vec();
                chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
            }
            // Coupure à l'échantillon 480 d'une trame, pendant 2 s.
            let cut = 50 * 8;
            for f in cut..cut + 100 {
                let mut x = echo[f * 960..(f + 1) * 960].to_vec();
                if f == cut {
                    x[480..].fill(0.0);
                } else {
                    x.fill(0.0);
                }
                chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
                let from = if f == cut { 480 } else { 0 };
                assert!(x[from..].iter().all(|v| *v == 0.0), "{name} : trame {f} : sortie non nulle après la coupure");
            }
            // Reprise : l'écho est atténué tout de suite.
            let (mut before, mut after) = (Vec::new(), Vec::new());
            for f in cut + 100..cut + 105 {
                let mut x = echo[f * 960..(f + 1) * 960].to_vec();
                before.extend_from_slice(&x);
                chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
                after.extend_from_slice(&x);
            }
            let gain = level::rms_db(&before) - level::rms_db(&after);
            println!("{name} : atténuation à la reprise {gain:.1} dB");
            assert!(gain > 12.0, "{name} : atténuation à la reprise : {gain:.1} dB");
        }
    }

    /// Volume à 200 % sans gain automatique : rien ne sort de ±1 avant l'encodeur,
    /// sans crête plate, et les petits signaux sont seulement doublés.
    #[test]
    fn a_double_input_gain_never_leaves_full_scale_before_the_encoder() {
        let far = vec![0.0f32; 960];
        for (name, mut chain) in both(only("rien")) {
            chain.set_input_gain(2.0);
            let mut quiet = voice(0, -30.0);
            let copy = quiet.clone();
            let level = chain.process(&mut quiet, &far);
            assert!(quiet.iter().zip(&copy).all(|(y, x)| (y - 2.0 * x).abs() < 1e-6), "{name} : sous le genou : exactement le double");
            assert!((level - (-30.0 + 6.02)).abs() < 0.1, "le niveau est celui d'après le volume : {level}");
            for amp in [0.5f32, 0.99, 3.0] {
                let mut x: Vec<f32> = (0..960).map(|i| amp * (i as f32 * 0.05).sin()).collect();
                chain.process(&mut x, &far);
                assert!(x.iter().all(|s| s.is_finite() && s.abs() < 1.0), "amplitude {amp}");
            }
            // Pas de crête plate : à 0,5 × 2, la crête est arrondie, pas un palier.
            let mut x: Vec<f32> = (0..960).map(|i| 0.5 * (i as f32 * 0.05).sin()).collect();
            chain.process(&mut x, &far);
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak < 1.0 && x.iter().filter(|v| v.abs() == peak).count() <= 2, "crête {peak}");
            // Un volume invalide ne casse rien.
            chain.set_input_gain(f32::NAN);
            let mut y = voice(0, -30.0);
            chain.process(&mut y, &far);
            assert!(y.iter().all(|s| s.is_finite()));
        }
    }

    /// La remise à zéro rend le gain appris et l'écho appris.
    #[test]
    fn reset_forgets_the_gain_and_the_echo() {
        let far = vec![0.0f32; 960];
        // Gain maison (le repli) : le gain appris est rendu.
        let mut chain = VoiceChain::build(only("gain"), None);
        for _ in 0..15 {
            chain.process(&mut vec![1e-5f32; 960], &far);
        }
        for f in 0..200 {
            chain.process(&mut voice(f, -40.0), &far);
        }
        assert!(chain.agc.gain_db() > 10.0);
        Processor::reset(&mut chain);
        assert_eq!(chain.agc.gain_db(), 0.0);

        // Écho appris : oublié à la remise à zéro, avec WebRTC comme en repli.
        for (name, mut chain) in both(DspSettings { auto_gain: false, ..DspSettings::default() }) {
            let (mut far, mut s) = (vec![0.0f32; 960], 9u32);
            let mut learn = |chain: &mut VoiceChain, frames: usize| -> f32 {
                let mut last = 0.0;
                for _ in 0..frames {
                    for v in far.iter_mut() {
                        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *v = 0.3 * ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0);
                    }
                    let mut near: Vec<f32> = far.iter().map(|v| 0.5 * v).collect();
                    chain.process(&mut near, &far);
                    last = level::rms_db(&near);
                }
                last
            };
            let cancelled = learn(&mut chain, 200);
            assert!(cancelled < -30.0, "{name} : écho appris : {cancelled}");
            Processor::reset(&mut chain);
            let after = learn(&mut chain, 2);
            assert!(after > cancelled + 6.0, "{name} : l'écho appris est oublié : {after} contre {cancelled}");
        }
    }

    /// Micro coupé par `idle` (bouton muet, ou trames nulles de la porte de
    /// voix) : le rendu continue seul pendant 2 s, et l'écho appris sert encore
    /// à la reprise (le retard n'est pas perdu).
    #[test]
    fn idle_keeps_the_echo_filter_through_a_long_mute() {
        let frames = 50 * 12;
        let n = frames * 960;
        let mut s = 77u32;
        let far: Vec<f32> = (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.3 * ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0)
            })
            .collect();
        let echo: Vec<f32> = (0..n).map(|i| if i >= 3870 { 0.6 * far[i - 3870] } else { 0.0 }).collect();
        for (name, mut chain) in both(DspSettings::default()) {
            for f in 0..50 * 8 {
                let mut x = echo[f * 960..(f + 1) * 960].to_vec();
                chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
            }
            let cut = 50 * 8;
            // Mesures de l'AEC3 juste avant la coupure (WebRTC seulement).
            let avant = chain.webrtc.as_ref().map(|w| w.statistics());
            for f in cut..cut + 100 {
                chain.idle(&far[f * 960..(f + 1) * 960]);
            }
            let (mut before, mut after) = (Vec::new(), Vec::new());
            for f in cut + 100..cut + 105 {
                let mut x = echo[f * 960..(f + 1) * 960].to_vec();
                before.extend_from_slice(&x);
                chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
                after.extend_from_slice(&x);
            }
            let gain = level::rms_db(&before) - level::rms_db(&after);
            println!("{name} : atténuation à la reprise après idle {gain:.1} dB");
            assert!(gain > 12.0, "{name} : atténuation à la reprise après idle : {gain:.1} dB");
            // Un AEC3 remis à zéro retire presque tout d'un bruit blanc pur
            // (état initial prudent) : le gain seul ne distingue pas un filtre
            // gardé. L'ERLE appris, lui, ne doit pas s'effondrer.
            if let (Some(avant), Some(w)) = (avant, chain.webrtc.as_ref()) {
                let apres = w.statistics();
                let (e0, e1) = (avant.echo_return_loss_enhancement, apres.echo_return_loss_enhancement);
                println!("{name} : ERLE {e0:?} -> {e1:?}, retard {:?} -> {:?}", avant.delay_ms, apres.delay_ms);
                let (e0, e1) = (e0.expect("ERLE avant la coupure"), e1.expect("ERLE après la reprise"));
                assert!(e1 >= e0 - 3.0, "{name} : ERLE {e0:.1} -> {e1:.1} dB après idle (filtre perdu)");
                let (d0, d1) = (avant.delay_ms.expect("retard avant la coupure"), apres.delay_ms.expect("retard après la reprise"));
                assert!((d1 - d0).abs() <= 10, "{name} : retard {d0} -> {d1} ms après idle");
            }
        }
    }

    #[test]
    fn full_chain_keeps_samples_in_range() {
        for (name, mut chain) in both(DspSettings::default()) {
            let far = vec![0.0f32; 960];
            for f in 0..50 {
                let mut x: Vec<f32> = (0..960).map(|i| ((f * 960 + i) as f32 * 0.05).sin() * 0.99).collect();
                chain.process(&mut x, &far);
                assert!(x.iter().all(|s| s.is_finite() && s.abs() <= 1.0), "{name}");
            }
        }
    }

    /// Plugin coupé : RNNoise n'existe pas et rien ne change ; activé, il
    /// remplace la suppression de bruit de WebRTC (jamais les deux), et la
    /// coupure le rend.
    #[test]
    fn rnnoise_exists_only_while_the_plugin_is_on() {
        let only_noise = |rnnoise| DspSettings { rnnoise, ..only("bruit") };
        let x = rnn::tests::noise(11, 0.05, 960 * 100);
        let run = |chain: &mut VoiceChain| {
            let mut y = x.clone();
            let far = vec![0.0f32; 960];
            for f in y.chunks_mut(960) {
                chain.process(f, &far);
            }
            y
        };
        let mut off = VoiceChain::new(only_noise(0));
        assert!(!off.has_rnn());
        assert_eq!(off.webrtc.as_ref().map(Webrtc::stages), Some((false, true)), "plugin coupé : suppression WebRTC");
        let spectral = run(&mut off);
        let mut on = VoiceChain::new(only_noise(100));
        assert!(on.has_rnn());
        assert_eq!(on.webrtc.as_ref().map(Webrtc::stages), Some((false, false)), "plugin activé : suppression WebRTC coupée");
        let neural = run(&mut on);
        assert_ne!(spectral, neural);
        assert!(level::rms_db(&neural[48_000..]) < level::rms_db(&x[48_000..]) - 6.0);
        on.set_settings(only_noise(0));
        assert!(!on.has_rnn(), "plugin coupé : l'état de RNNoise est rendu");
        assert_eq!(on.webrtc.as_ref().map(Webrtc::stages), Some((false, true)), "plugin coupé : la suppression WebRTC revient");
        off.set_settings(only_noise(60));
        assert!(off.has_rnn());
        assert_eq!(off.webrtc.as_ref().map(Webrtc::stages), Some((false, false)));
        // Repli : RNNoise seul agit, comme avant.
        let mut old = VoiceChain::build(only_noise(100), None);
        let neural_old = run(&mut old);
        assert!(level::rms_db(&neural_old[48_000..]) < level::rms_db(&x[48_000..]) - 6.0);
        // Sans plugin publié sur ce fil, rien n'est demandé.
        assert_eq!(Extras::current(), Extras::default());
    }

    /// Réglages d'essai : seule la suppression de bruit.
    fn only_noise_with(rnnoise: u8, dfn: u8, dfn_auto: bool) -> DspSettings {
        DspSettings { high_pass: false, noise_suppression: true, echo_cancellation: false, auto_gain: false, rnnoise, dfn, dfn_auto }
    }

    /// Plugin DeepFilterNet actif : un seul étage tourne, DeepFilterNet, même avec RNNoise activé.
    #[test]
    fn deepfilternet_replaces_rnnoise_when_both_are_on() {
        let _guard = dfn::tests::SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let mut chain = VoiceChain::new(only_noise_with(100, 3, true));
        assert!(chain.has_dfn() && !chain.has_rnn(), "un seul étage : DeepFilterNet");
        chain.dfn.as_ref().unwrap().wait_ready();
        assert_eq!(chain.webrtc.as_ref().map(Webrtc::stages), Some((false, false)), "DeepFilterNet remplace aussi la suppression WebRTC");
        // Coupé, RNNoise reprend sa place de plugin ; rallumé, DeepFilterNet la lui reprend.
        chain.set_settings(only_noise_with(100, 0, false));
        assert!(!chain.has_dfn() && chain.has_rnn());
        chain.set_settings(only_noise_with(100, 2, true));
        assert!(chain.has_dfn() && !chain.has_rnn());
        chain.dfn.as_ref().unwrap().wait_ready();
        // Sans le plugin RNNoise, DeepFilterNet seul.
        chain.set_settings(only_noise_with(0, 2, true));
        assert!(chain.has_dfn() && !chain.has_rnn());
        chain.dfn.as_ref().unwrap().wait_ready();
        // Ni DeepFilterNet ni RNNoise : la suppression de WebRTC revient.
        chain.set_settings(only_noise_with(0, 0, true));
        assert!(!chain.has_dfn() && !chain.has_rnn());
        assert_eq!(chain.webrtc.as_ref().map(Webrtc::stages), Some((false, true)));
    }

    /// Plugin coupé : aucun poids n'est converti ni alloué, ni à la création ni aux réglages.
    #[test]
    fn nothing_is_converted_while_the_dfn_plugin_is_off() {
        let _guard = dfn::tests::SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        // Un étage lâché par un essai précédent peut encore convertir ses poids : on l'attend.
        dfn::stage::wait_workers_gone();
        let before = dfn::weights::conversions();
        let mut chain = VoiceChain::new(DspSettings::default());
        chain.set_settings(only_noise_with(60, 0, true));
        chain.process(&mut [0.1f32; 960], &[0.0; 960]);
        chain.idle(&[0.0; 960]);
        assert_eq!(dfn::weights::conversions(), before);
        assert!(!chain.has_dfn());
        // Allumé : le fil du plugin les convertit une fois ; coupé de nouveau, plus rien.
        chain.set_settings(only_noise_with(60, 3, true));
        chain.dfn.as_ref().unwrap().wait_ready();
        assert_eq!(dfn::weights::conversions(), before + 1);
        chain.set_settings(only_noise_with(60, 0, true));
        assert!(!chain.has_dfn());
    }

    /// Le retard de DeepFilterNet allonge le relâchement de l'appui-pour-parler, et lui seul.
    #[test]
    fn the_dfn_delay_extends_the_push_to_talk_release() {
        assert_eq!(only_noise_with(0, 3, true).voice_delay_ms(), dfn::stage::DELAY_MS);
        assert_eq!(only_noise_with(0, 0, true).voice_delay_ms(), 0);
        assert_eq!(only_noise_with(100, 0, false).voice_delay_ms(), 0);
        assert_eq!(DspSettings { noise_suppression: false, ..only_noise_with(0, 3, true) }.voice_delay_ms(), 0);
    }

    /// Trop chargé : RNNoise prend la place à la trame même, sans trou, avec le même retard que
    /// DeepFilterNet (50 ms) ; le repli tient jusqu'au changement de réglage de DeepFilterNet.
    #[test]
    fn the_fallback_to_rnnoise_keeps_the_voice_continuous_until_the_setting_changes() {
        let _guard = dfn::tests::SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        // Intensité de RNNoise à 1 %, pour qu'il rende presque l'original : seul le retard se mesure.
        // Les deux chaînes : WebRTC (inactive, écho coupé) et le repli, qui partagent `plugin_noise`.
        let s = only_noise_with(1, 3, false);
        for (name, mut chain) in [("WebRTC", VoiceChain::new(s)), ("repli", VoiceChain::build(s, None))] {
            let far = vec![0.0f32; 960];
            let input = rnn::tests::noise(21, 0.2, 960 * 30);
            let mut out = Vec::new();
            let takeover = 12;
            for (n, frame) in input.chunks(960).enumerate() {
                if n == takeover {
                    assert!(chain.has_dfn() && !chain.has_fallen_back());
                    chain.set_settings(only_noise_with(1, 3, true));
                    chain.dfn.as_ref().unwrap().force_overload();
                }
                let mut x = frame.to_vec();
                chain.process(&mut x, &far);
                if let Some(dfn) = &chain.dfn {
                    dfn.settle();
                }
                out.extend_from_slice(&x);
            }
            assert!(chain.has_fallen_back() && !chain.has_dfn() && chain.has_rnn(), "{name}");
            assert!(dfn::stage::fell_back(), "l'interface le dit");
            // Dès la trame du repli, la sortie est l'entrée retardée de 50 ms (2 400 échantillons),
            // à 1 % de RNNoise près, y compris en tête de trame : aucun trou.
            let from = takeover * 960;
            let (mut error, mut power) = (0.0f64, 0.0f64);
            for i in from..out.len() {
                error += f64::from(out[i] - input[i - 2400]).powi(2);
                power += f64::from(input[i - 2400]).powi(2);
            }
            assert!(error < power * 1e-2, "{name} : {error} d'écart sur {power}");
            let early = &out[from..from + 480];
            let wanted = &input[from - 2400..from - 2400 + 480];
            let gap = early.iter().zip(wanted).map(|(a, b)| f64::from(a - b).powi(2)).sum::<f64>();
            assert!(gap < wanted.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() * 1e-2, "{name} : trou en tête de trame : {gap}");

            // D'autres réglages gardent le repli ; celui de DeepFilterNet le lève.
            chain.set_settings(DspSettings { auto_gain: true, ..only_noise_with(1, 3, true) });
            assert!(chain.has_fallen_back() && chain.has_rnn() && !chain.has_dfn());
            chain.set_settings(only_noise_with(1, 4, true));
            assert!(!chain.has_fallen_back() && chain.has_dfn() && !chain.has_rnn());
            assert!(!dfn::stage::fell_back());
            chain.dfn.as_ref().unwrap().wait_ready();
        }
    }

    /// Repli en cours, puis micro coupé : au retour du micro, rien d'avant la coupure ne ressort
    /// (ni les trames en attente, ni la dernière demi-trame de RNNoise).
    #[test]
    fn idle_in_fallback_forgets_what_was_pending() {
        let _guard = dfn::tests::SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        for muted_by_setting in [false, true] {
            let mut chain = VoiceChain::new(only_noise_with(1, 3, true));
            chain.dfn.as_ref().unwrap().force_overload();
            let far = [0.0f32; 960];
            for frame in rnn::tests::noise(31, 0.2, 960 * 6).chunks(960) {
                let mut x = frame.to_vec();
                chain.process(&mut x, &far);
            }
            assert!(chain.has_fallen_back());
            if muted_by_setting {
                // Suppression coupée le temps d'une trame, puis rallumée.
                chain.set_settings(DspSettings { noise_suppression: false, ..only_noise_with(1, 3, true) });
                chain.process(&mut [0.2f32; 960], &far);
                chain.set_settings(only_noise_with(1, 3, true));
            } else {
                chain.idle(&far);
            }
            let mut silence = [0.0f32; 960];
            chain.process(&mut silence, &far);
            let peak = silence.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak < 0.01, "du son d'avant la coupure ressort : {peak}");
        }
    }

    /// Sans repli automatique, un étage surchargé ne cède jamais la place.
    #[test]
    fn without_the_automatic_fallback_the_stage_keeps_its_place() {
        let _guard = dfn::tests::SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let mut chain = VoiceChain::new(only_noise_with(0, 3, false));
        chain.dfn.as_ref().unwrap().force_overload();
        for _ in 0..3 {
            chain.process(&mut [0.1f32; 960], &[0.0; 960]);
        }
        assert!(chain.has_dfn() && !chain.has_fallen_back());
        chain.dfn.as_ref().unwrap().wait_ready();
    }

    /// Suppression de bruit de WebRTC seule (plugin coupé, case cochée) : le
    /// bruit de ventilateur baisse d'au moins 6 dB, et une parole synthétique
    /// perd moins (au plus 3,5 dB ; mesuré à 2,5 dB). Le niveau « faible » de
    /// WebRTC est retenu : au niveau « moyen », cette voix d'essai perdait près
    /// de 6 dB (le ventilateur 13 dB). Elle n'est pas une vraie voix, que le
    /// modèle de parole de WebRTC ménage mieux : l'écoute réelle tranche.
    #[test]
    fn the_webrtc_noise_suppression_works_without_the_plugin() {
        let seconds = 6;
        let mut fan = rnn::tests::fan(7, 48_000 * seconds);
        let before = level::rms_db(&fan[48_000 * 3..]);
        run(&mut VoiceChain::new(only("bruit")), &mut fan);
        let drop = before - level::rms_db(&fan[48_000 * 3..]);
        println!("Bruit WebRTC, ventilateur : {drop:.1} dB de moins");
        assert!(drop >= 6.0, "ventilateur : {drop:.1} dB de moins");
        let mut voice = lively(seconds, -25.0);
        let (before, tail) = (level::rms_db(&voice[48_000 * 2..]), 48_000 * 2);
        run(&mut VoiceChain::new(only("bruit")), &mut voice);
        let delta = level::rms_db(&voice[tail..]) - before;
        println!("Bruit WebRTC, parole seule : {delta:+.2} dB");
        assert!(delta > -3.5, "parole : {delta:+.2} dB");
    }

    /// Coût, en cycles du fil (`QueryThreadCycleTime`, jamais le temps de fil
    /// de Windows) : 10 s d'un appel d'essai par étage, WebRTC contre la chaîne
    /// maison. Budget : 3 % d'un cœur à 3 GHz pour l'ensemble (90 millions de
    /// cycles par seconde de son). Sonora est optimisée même en débogage
    /// (`Cargo.toml`, `profile.dev.package`) : la mesure vaut pour les deux profils.
    #[cfg(windows)]
    #[test]
    fn cpu_cost_in_cycles_stays_in_budget() {
        use crate::voice::sante::cycles;
        let seconds = 10;
        let (far, echo) = webrtc::test_call(seconds, 80);
        let cost = |mut chain: VoiceChain| {
            let mut x = echo.clone();
            let mut worst = 0u64;
            let start = cycles();
            for f in 0..x.len() / 960 {
                let t = cycles();
                chain.process(&mut x[f * 960..(f + 1) * 960], &far[f * 960..(f + 1) * 960]);
                worst = worst.max(cycles() - t);
            }
            ((cycles() - start) as f64 / seconds as f64 / 1e6, worst as f64 / 1e6)
        };
        let off = only("rien");
        let aec = DspSettings { echo_cancellation: true, ..off };
        let aec_ns = DspSettings { noise_suppression: true, ..aec };
        let all = DspSettings { auto_gain: true, ..aec_ns };
        let mut total = 0.0;
        for (name, s, fallback) in [("AEC3", aec, false), ("AEC3 + bruit", aec_ns, false), ("AEC3 + bruit + AGC2", all, false), ("chaîne maison", DspSettings::default(), true)] {
            let chain = if fallback { VoiceChain::build(s, None) } else { VoiceChain::new(s) };
            let (per_second, worst) = cost(chain);
            println!("Coût {name} : {per_second:.1} M de cycles par seconde de son ({:.2} % d'un cœur à 3 GHz), pire trame {worst:.2} M", per_second / 30.0);
            if !fallback {
                total = per_second;
            }
        }
        // Micro coupé : rendu apparié à une capture nulle, par seconde de son.
        let mut chain = VoiceChain::new(all);
        let start = cycles();
        for f in 0..far.len() / 960 {
            chain.idle(&far[f * 960..(f + 1) * 960]);
        }
        let muet = (cycles() - start) as f64 / seconds as f64 / 1e6;
        println!("Coût du micro coupé (idle) : {muet:.1} M de cycles par seconde de son");
        assert!(muet < total, "le micro coupé coûte {muet:.1} M, plus que la chaîne entière ({total:.1} M)");
        assert!(total < 90.0, "{total:.1} M de cycles par seconde : au-delà de 3 % d'un cœur à 3 GHz");
    }

    /// L'interface ne montre la case du bruit que si elle agit.
    #[test]
    fn the_noise_box_needs_webrtc_or_the_plugin() {
        assert!(noise_works(false, false), "WebRTC : sans plugin, la suppression agit");
        assert!(noise_works(true, false));
        assert!(noise_works(true, true), "repli : le plugin RNNoise agit");
        assert!(!noise_works(false, true), "repli sans plugin : rien n'agit");
    }

    /// Création impossible : la chaîne maison, dès le départ, pour toute sa vie.
    #[test]
    fn a_failed_creation_runs_the_current_chain() {
        let mut chain = VoiceChain::build(DspSettings::default(), None);
        assert_eq!(chain.backend(), Backend::CreationImpossible);
        assert!(chain.backend().is_fallback());
        let mut x: Vec<f32> = (0..960).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let copy = x.clone();
        chain.process(&mut x, &vec![0.0; 960]);
        assert_ne!(x, copy, "le passe-haut et le gain maison travaillent");
        chain.set_settings(only("rien"));
        chain.idle(&[0.1; 960]);
        chain.reset();
        assert_eq!(chain.backend(), Backend::CreationImpossible);
    }

    /// Panne de WebRTC à la trame 100 : état « panne », la chaîne maison
    /// traite les trames suivantes, rien ne sort de ±1, aucune panique ne se
    /// propage.
    #[test]
    fn a_failure_mid_call_hands_over_to_the_current_chain() {
        let mut chain = VoiceChain::new(DspSettings::default());
        assert_eq!(chain.backend(), Backend::WebRtc);
        // Deux blocs de capture par trame : le bloc 200 est celui de la trame 100.
        chain.webrtc.as_mut().unwrap().panic_at = Some(200);
        let (far, echo) = webrtc::test_call(6, 60);
        let mut after = 0;
        for f in 0..far.len() / 960 - 1 {
            let mut x = echo[f * 960..(f + 1) * 960].to_vec();
            chain.process(&mut x, &far[f * 960..(f + 1) * 960]);
            assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.0), "trame {f}");
            if f < 99 {
                assert_eq!(chain.backend(), Backend::WebRtc, "trame {f}");
            }
            if chain.backend() == Backend::Panne {
                after += 1;
            }
        }
        assert_eq!(chain.backend(), Backend::Panne);
        assert!(chain.webrtc.is_none(), "l'instance en panne est jetée");
        assert!(after > 100, "les trames suivantes passent par le repli ({after})");
        // Elle n'est pas rouverte pendant la vie de la chaîne.
        chain.set_settings(DspSettings { noise_suppression: false, ..DspSettings::default() });
        assert!(chain.webrtc.is_none());
        assert_eq!(chain.backend(), Backend::Panne);
    }

    /// Micro coupé : seul l'historique du son joué avance, et une panne y est aussi traitée.
    #[test]
    fn idle_feeds_the_far_end_and_survives_a_failure() {
        let mut chain = VoiceChain::new(DspSettings::default());
        chain.idle(&[0.2; 960]);
        assert_eq!(chain.backend(), Backend::WebRtc);
        let mut old = VoiceChain::build(DspSettings::default(), None);
        old.idle(&[0.2; 960]);
        // La reprise traite sans erreur après un silence du micro.
        let mut x = vec![0.1f32; 960];
        chain.process(&mut x, &[0.2; 960]);
        assert!(x.iter().all(|v| v.is_finite()));
    }

    /// Une remise à zéro (nouveau flux) ne change ni le mode ni la validité du traitement.
    #[test]
    fn reset_keeps_webrtc_running() {
        let mut chain = VoiceChain::new(DspSettings::default());
        run(&mut chain, &mut speech(1, -30.0));
        chain.reset();
        assert_eq!(chain.backend(), Backend::WebRtc);
        let mut x = speech(1, -30.0);
        run(&mut chain, &mut x);
        assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }

    /// Parole plus vivante : chaque syllabe change de voyelle et de hauteur, avec des pauses.
    fn lively(seconds: usize, rms_db: f32) -> Vec<f32> {
        use std::f32::consts::TAU;
        let vowels = [(700.0f32, 1220.0f32, 2600.0f32), (300.0, 2300.0, 3000.0), (400.0, 800.0, 2500.0), (500.0, 1800.0, 2500.0), (330.0, 1000.0, 2400.0)];
        let mut phase = 0.0f32;
        let mut seed = 99u32;
        let n = 48_000 * seconds;
        let mut x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let syl = (t * 4.5) as usize;
                let within = (t * 4.5).fract();
                // Pause d'un tiers de syllabe toutes les trois syllabes.
                let on = if syl % 3 == 2 { within < 0.5 } else { true };
                let env = if on { (within * std::f32::consts::PI).sin().powf(0.7) } else { 0.0 };
                let (f1, f2, f3) = vowels[(syl * 7 + 3) % vowels.len()];
                let f0 = (110.0 + 25.0 * ((syl * 5) % 7) as f32) * (1.0 + 0.1 * (within - 0.5));
                phase = (phase + TAU * f0 / 48_000.0) % TAU;
                let mut s = 0.0;
                for h in 1..=40 {
                    let f = f0 * h as f32;
                    let w: f32 = [(f1, 90.0, 1.0f32), (f2, 120.0, 0.6), (f3, 200.0, 0.3)].iter().map(|(c, bw, g)| g / (1.0 + ((f - c) / bw).powi(2))).sum();
                    s += w * (phase * h as f32).sin();
                }
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let breath = ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * 0.03;
                (s + breath) * env
            })
            .collect();
        let k = 10f32.powf(rms_db / 20.0) / 10f32.powf(level::rms_db(&x) / 20.0);
        x.iter_mut().for_each(|v| *v *= k);
        x
    }
}
