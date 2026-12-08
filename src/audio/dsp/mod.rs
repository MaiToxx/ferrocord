//! Traitement de la voix captée, dans l'ordre habituel des chaînes vocales :
//! passe-haut → annulation d'écho → suppression de bruit → gain automatique.
//! Chaque étage se coupe ; rien n'alloue après [`VoiceChain::new`].

pub mod agc;
pub mod echo;
pub mod dfn;
pub mod eq;
pub mod highpass;
pub mod level;
pub mod rnn;

use super::Processor;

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
}

impl VoiceChain {
    pub fn new(settings: DspSettings) -> Self {
        let mut chain = VoiceChain { settings, high_pass: highpass::HighPass::voice(), echo: echo::EchoCanceller::new(), rnn: None, dfn: None, fell_back: false, backlog: None, forgotten: false, agc: agc::Agc::new() };
        chain.arrange_noise(true);
        chain
    }

    pub fn settings(&self) -> DspSettings {
        self.settings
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
    /// sauf RNNoise et DeepFilterNet, créés à l'activation du plugin et rendus à sa coupure).
    pub fn set_settings(&mut self, s: DspSettings) {
        let was = self.settings;
        self.settings = s;
        self.arrange_noise((s.dfn, s.dfn_auto) != (was.dfn, was.dfn_auto));
        if s.high_pass && !was.high_pass {
            self.high_pass.reset();
        }
        if s.echo_cancellation && !was.echo_cancellation {
            self.echo.reset();
        }
        if s.auto_gain && !was.auto_gain {
            self.agc.reset();
        }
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
}

impl Processor for VoiceChain {
    /// Rend le niveau d'avant le gain automatique (voir [`Processor::process`]).
    fn process(&mut self, mono: &mut [f32], far_end: &[f32]) -> f32 {
        let s = self.settings;
        if s.high_pass {
            self.high_pass.process(mono);
        }
        if s.echo_cancellation {
            let t = crate::voice::sante::chronometre();
            self.echo.process(mono, far_end);
            crate::voice::sante::noter(crate::voice::sante::Etage::Echo, t);
        }
        // Suppression de bruit : RNNoise seulement (plugin). L'étage spectral
        // d'origine a été retiré à la demande de l'utilisateur (0.1.13) : il
        // abîmait la voix.
        if s.noise_suppression {
            let t = crate::voice::sante::chronometre();
            self.suppress_noise(mono);
            crate::voice::sante::noter(crate::voice::sante::Etage::Bruit, t);
        } else {
            // Étage coupé : son historique serait périmé à la reprise.
            if let Some(dfn) = &mut self.dfn {
                dfn.idle();
            }
            self.forget_backlog();
        }
        let level = level::rms_db(mono);
        if s.auto_gain {
            let t = crate::voice::sante::chronometre();
            self.agc.apply(mono, level);
            crate::voice::sante::noter(crate::voice::sante::Etage::Gain, t);
        }
        level
    }

    /// Micro coupé : seul l'historique du son joué avance (une copie).
    fn idle(&mut self, far_end: &[f32]) {
        if self.settings.echo_cancellation {
            self.echo.feed_far(far_end);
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
        let (echo, gain) = (SANTE.etages.cumul(Etage::Echo), SANTE.etages.cumul(Etage::Gain));
        let mut chain = VoiceChain::new(DspSettings::default());
        let far = vec![0.0f32; 960];
        for _ in 0..10 {
            let mut x: Vec<f32> = (0..960).map(|i| (i as f32 * 0.01).sin() * 0.1).collect();
            chain.process(&mut x, &far);
        }
        assert!(SANTE.etages.cumul(Etage::Echo) > echo && SANTE.etages.cumul(Etage::Gain) > gain);
    }

    #[test]
    fn everything_off_is_transparent() {
        let off = DspSettings { high_pass: false, noise_suppression: false, echo_cancellation: false, auto_gain: false, rnnoise: 0, dfn: 0, dfn_auto: false };
        let mut chain = VoiceChain::new(off);
        let mut x: Vec<f32> = (0..960).map(|i| (i as f32 * 0.01).sin() * 0.3).collect();
        let copy = x.clone();
        chain.process(&mut x, &copy);
        assert_eq!(x, copy);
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

    /// Chaîne par défaut et porte automatique : un bruit de fond à -45 dBFS
    /// ne rouvre pas la porte (le gain ne le gonfle plus), une voix à -25 dBFS
    /// l'ouvre, et le gain à son début n'excède pas celui de la voix seule.
    #[test]
    fn steady_noise_keeps_the_auto_gate_closed_and_the_voice_opens_it() {
        let far = vec![0.0f32; 960];
        let mut chain = VoiceChain::new(DspSettings::default());
        let mut gate = level::VoiceGate::new(true, -40.0);
        let mut seed = 5;
        let mut opened_late = 0;
        for f in 0..500 {
            let mut x = white_noise(&mut seed, -45.0);
            let l = chain.process(&mut x, &far);
            if gate.update(l) && f >= 100 {
                opened_late += 1;
            }
        }
        assert_eq!(opened_late, 0, "la porte reste fermée sur le bruit");
        assert!(chain.agc.gain_db() < 0.5, "gain {}", chain.agc.gain_db());
        // Voix seule : référence du gain après quelques trames.
        let mut alone = VoiceChain::new(DspSettings::default());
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

    /// Le niveau rendu est celui d'avant le gain.
    #[test]
    fn the_level_is_measured_before_the_gain() {
        let far = vec![0.0f32; 960];
        let mut chain = VoiceChain::new(DspSettings { high_pass: false, noise_suppression: false, echo_cancellation: false, auto_gain: true, rnnoise: 0, dfn: 0, dfn_auto: false });
        // Un court silence d'abord : le bruit de fond de la pièce est appris.
        for _ in 0..15 {
            chain.process(&mut vec![1e-5f32; 960], &far);
        }
        for f in 0..200 {
            let mut x = voice(f, -40.0);
            let l = chain.process(&mut x, &far);
            assert!((l + 40.0).abs() < 0.5, "niveau {l}");
        }
        assert!(chain.agc.gain_db() > 10.0, "le gain a bien monté");
    }

    /// Chaîne par défaut : coupure du micro au matériel, sur une frontière de
    /// bloc au milieu d'une trame, pendant que le son joué continue. La sortie
    /// est nulle (la traîne du passe-haut ne passe pas) et le filtre d'écho
    /// appris sert à la reprise : l'écho est atténué de plus de 12 dB sur les
    /// 100 ms qui suivent.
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
        let mut chain = VoiceChain::new(DspSettings::default());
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
            assert!(x[from..].iter().all(|v| *v == 0.0), "trame {f} : sortie non nulle après la coupure");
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
        assert!(gain > 12.0, "atténuation à la reprise : {gain:.1} dB");
    }

    #[test]
    fn full_chain_keeps_samples_in_range() {
        let mut chain = VoiceChain::new(DspSettings::default());
        let far = vec![0.0f32; 960];
        for f in 0..50 {
            let mut x: Vec<f32> = (0..960).map(|i| ((f * 960 + i) as f32 * 0.05).sin() * 0.99).collect();
            chain.process(&mut x, &far);
            assert!(x.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        }
    }

    /// Plugin coupé : RNNoise n'existe pas et rien ne change ; activé, il
    /// remplace l'étage spectral, et la coupure le rend.
    #[test]
    fn rnnoise_exists_only_while_the_plugin_is_on() {
        let only_noise = |rnnoise| DspSettings { high_pass: false, noise_suppression: true, echo_cancellation: false, auto_gain: false, rnnoise, dfn: 0, dfn_auto: false };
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
        let spectral = run(&mut off);
        let mut on = VoiceChain::new(only_noise(100));
        assert!(on.has_rnn());
        let neural = run(&mut on);
        assert_ne!(spectral, neural);
        assert!(level::rms_db(&neural[48_000..]) < level::rms_db(&x[48_000..]) - 6.0);
        on.set_settings(only_noise(0));
        assert!(!on.has_rnn(), "plugin coupé : l'état de RNNoise est rendu");
        off.set_settings(only_noise(60));
        assert!(off.has_rnn());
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
        let mut chain = VoiceChain::new(only_noise_with(1, 3, false));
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
        assert!(chain.has_fallen_back() && !chain.has_dfn() && chain.has_rnn());
        assert!(dfn::stage::fell_back(), "l'interface le dit");
        // Dès la trame du repli, la sortie est l'entrée retardée de 50 ms (2 400 échantillons),
        // à 1 % de RNNoise près, y compris en tête de trame : aucun trou.
        let from = takeover * 960;
        let (mut error, mut power) = (0.0f64, 0.0f64);
        for i in from..out.len() {
            error += f64::from(out[i] - input[i - 2400]).powi(2);
            power += f64::from(input[i - 2400]).powi(2);
        }
        assert!(error < power * 1e-2, "{error} d'écart sur {power}");
        let early = &out[from..from + 480];
        let wanted = &input[from - 2400..from - 2400 + 480];
        let gap = early.iter().zip(wanted).map(|(a, b)| f64::from(a - b).powi(2)).sum::<f64>();
        assert!(gap < wanted.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() * 1e-2, "trou en tête de trame : {gap}");

        // D'autres réglages gardent le repli ; celui de DeepFilterNet le lève.
        chain.set_settings(DspSettings { auto_gain: true, ..only_noise_with(1, 3, true) });
        assert!(chain.has_fallen_back() && chain.has_rnn() && !chain.has_dfn());
        chain.set_settings(only_noise_with(1, 4, true));
        assert!(!chain.has_fallen_back() && chain.has_dfn() && !chain.has_rnn());
        assert!(!dfn::stage::fell_back());
        chain.dfn.as_ref().unwrap().wait_ready();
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
}
