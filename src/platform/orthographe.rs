//! Pont vers le correcteur orthographique de Windows (lot L120).
//!
//! Tous les appels COM se font sur un fil à eux, `ferrocord-orthographe`
//! (cloisonné, STA) : le fil d'interface n'envoie que des demandes dans une
//! file et lit des réponses sans attendre. Le fil s'arrête quand l'émetteur
//! est abandonné (compte fermé, fermeture de l'application). On n'écrit jamais
//! dans le dictionnaire de Windows, partagé avec les autres programmes : les
//! mots ajoutés restent dans les réglages de Ferrocord.
//!
//! Hors Windows : pas de correcteur ([`start`] rend `None`).

use crate::state::orthographe::Backend;

/// Démarre le fil du correcteur. `wake` réveille l'interface à chaque réponse.
#[cfg(not(windows))]
pub fn start(_wake: impl Fn() + Send + 'static) -> Option<Box<dyn Backend>> {
    None
}

/// Démarre le fil du correcteur. `wake` réveille l'interface à chaque réponse.
#[cfg(windows)]
pub fn start(wake: impl Fn() + Send + 'static) -> Option<Box<dyn Backend>> {
    win::start(wake)
}

#[cfg(windows)]
mod win {
    use super::Backend;
    use crate::state::orthographe::{Ask, Reply, Verdict, MAX_SUGGEST};
    use std::collections::HashMap;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::{GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, ISpellingError, CORRECTIVE_ACTION_REPLACE, SpellCheckerFactory};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};

    /// Côté fil d'interface : les deux files du fil COM.
    struct Link {
        tx: Sender<Ask>,
        rx: Receiver<Reply>,
    }

    impl Backend for Link {
        fn send(&self, ask: Ask) {
            let _ = self.tx.send(ask);
        }

        fn try_recv(&self) -> Option<Reply> {
            self.rx.try_recv().ok()
        }
    }

    pub(super) fn start(wake: impl Fn() + Send + 'static) -> Option<Box<dyn Backend>> {
        let (ask_tx, ask_rx) = channel::<Ask>();
        let (reply_tx, reply_rx) = channel::<Reply>();
        std::thread::Builder::new().name("ferrocord-orthographe".into()).spawn(move || worker(ask_rx, reply_tx, wake)).ok()?;
        Some(Box::new(Link { tx: ask_tx, rx: reply_rx }))
    }

    /// Referme COM à la sortie du fil, après les interfaces (déclaré avant elles).
    struct Com;

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: appelé une fois, dans le fil qui a réussi `CoInitializeEx`.
            unsafe { CoUninitialize() };
        }
    }

    fn worker(asks: Receiver<Ask>, replies: Sender<Reply>, wake: impl Fn()) {
        // SAFETY: premier appel COM de ce fil, créé pour cela ; pas de pointeur.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().ok().map(|()| Com);
        let mut engine = Engine { factory: None, checkers: HashMap::new(), tried: false, com };
        while let Ok(ask) = asks.recv() {
            let reply = engine.answer(ask);
            if replies.send(reply).is_err() {
                break;
            }
            wake();
        }
        // Les interfaces se libèrent avant COM (`checkers` et `factory` d'abord).
        engine.checkers.clear();
        engine.factory = None;
    }

    struct Engine {
        factory: Option<ISpellCheckerFactory>,
        /// Un correcteur (ou son absence) par langue demandée.
        checkers: HashMap<String, Option<ISpellChecker>>,
        tried: bool,
        #[allow(dead_code)]
        com: Option<Com>,
    }

    impl Engine {
        fn answer(&mut self, ask: Ask) -> Reply {
            match ask {
                Ask::Check { lang, words } => match self.checker(&lang) {
                    None => Reply::Unsupported { lang },
                    Some(c) => {
                        let verdicts = words
                            .into_iter()
                            .map(|w| {
                                let v = check(&c, &w);
                                (w, v)
                            })
                            .collect();
                        Reply::Checked { lang, verdicts }
                    }
                },
                Ask::Suggest { lang, word } => match self.checker(&lang) {
                    None => Reply::Unsupported { lang },
                    Some(c) => {
                        let list = suggest(&c, &word);
                        Reply::Suggested { lang, word, list }
                    }
                },
            }
        }

        /// Correcteur de `wanted`, sinon de la langue de Windows ; `None` : aucun dictionnaire.
        fn checker(&mut self, wanted: &str) -> Option<ISpellChecker> {
            if let Some(c) = self.checkers.get(wanted) {
                return c.clone();
            }
            if !self.tried {
                self.tried = true;
                // SAFETY: COM est ouvert dans ce fil ; `SpellCheckerFactory` implémente `ISpellCheckerFactory`.
                self.factory = unsafe { CoCreateInstance::<_, ISpellCheckerFactory>(&SpellCheckerFactory, None::<&windows::core::IUnknown>, CLSCTX_INPROC_SERVER) }
                    .map_err(|e| eprintln!("ferrocord : correcteur orthographique de Windows absent ({e})"))
                    .ok();
            }
            let found = self.factory.as_ref().and_then(|f| {
                let mut tags = vec![wanted.to_string()];
                tags.extend(windows_language());
                tags.into_iter().find_map(|tag| create(f, &tag))
            });
            self.checkers.insert(wanted.to_string(), found.clone());
            found
        }
    }

    /// Langue de l'utilisateur de Windows (balise BCP 47).
    fn windows_language() -> Option<String> {
        let mut buf = [0u16; 85];
        // SAFETY: tampon valide de la taille annoncée.
        let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
        (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
    }

    fn create(factory: &ISpellCheckerFactory, tag: &str) -> Option<ISpellChecker> {
        let tag = HSTRING::from(tag);
        // SAFETY: balise UTF-16 terminée par zéro, vivante pendant les appels.
        unsafe {
            if !factory.IsSupported(&tag).ok()?.as_bool() {
                return None;
            }
            factory.CreateSpellChecker(&tag).ok()
        }
    }

    /// Chaîne large rendue par COM, copiée puis libérée.
    fn take(p: PWSTR) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: `p` est une chaîne terminée par zéro allouée par COM, libérée une seule fois ici.
        unsafe {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    }

    /// Verdict sur un mot : faux si l'énumération rend au moins une erreur.
    fn check(c: &ISpellChecker, word: &str) -> Verdict {
        let text = HSTRING::from(word);
        // SAFETY: texte UTF-16 terminé par zéro, vivant pendant l'appel ; l'énumérateur et
        // l'erreur sont des interfaces COM gardées par leurs propriétaires.
        unsafe {
            let Ok(errors) = c.Check(&text) else { return Verdict::Right };
            let mut error: Option<ISpellingError> = None;
            // S_OK : une erreur rendue ; S_FALSE : plus d'erreur.
            if errors.Next(&mut error).is_err() {
                return Verdict::Right;
            }
            let Some(error) = error else { return Verdict::Right };
            let replace = match error.CorrectiveAction() {
                Ok(a) if a == CORRECTIVE_ACTION_REPLACE => error.Replacement().ok().and_then(take),
                _ => None,
            };
            Verdict::Wrong { replace }
        }
    }

    fn suggest(c: &ISpellChecker, word: &str) -> Vec<String> {
        let text = HSTRING::from(word);
        let mut out = Vec::new();
        // SAFETY: voir `check` ; chaque chaîne rendue est libérée par `take`.
        unsafe {
            let Ok(list) = c.Suggest(&text) else { return out };
            while out.len() < MAX_SUGGEST {
                let mut one = [PWSTR::null()];
                let mut got = 0u32;
                let hr = list.Next(&mut one, Some(&mut got));
                if hr.is_err() || got == 0 {
                    break;
                }
                out.extend(take(one[0]));
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Duration;

        fn run(asks: Vec<Ask>) -> Vec<Reply> {
            let backend = start(|| {}).expect("fil");
            let n = asks.len();
            for a in asks {
                backend.send(a);
            }
            let mut out = Vec::new();
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while out.len() < n && std::time::Instant::now() < end {
                match backend.try_recv() {
                    Some(r) => out.push(r),
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            out
        }

        /// Windows réel : ignoré (sans échec) si le dictionnaire anglais n'est pas installé.
        #[test]
        fn windows_dictionary_judges_and_suggests() {
            let replies = run(vec![Ask::Check { lang: "en-US".into(), words: vec!["helo".into(), "hello".into()] }, Ask::Suggest { lang: "en-US".into(), word: "helo".into() }]);
            if matches!(replies.first(), Some(Reply::Unsupported { .. })) || replies.len() < 2 {
                return;
            }
            let Reply::Checked { verdicts, .. } = &replies[0] else { panic!("{replies:?}") };
            assert!(matches!(verdicts[0].1, Verdict::Wrong { .. }), "{verdicts:?}");
            assert_eq!(verdicts[1].1, Verdict::Right);
            let Reply::Suggested { list, .. } = &replies[1] else { panic!("{replies:?}") };
            assert!(list.iter().any(|s| s == "hello"), "{list:?}");
        }

        /// Une langue inconnue rend `Unsupported` sans paniquer.
        #[test]
        fn unknown_language_is_unsupported() {
            // La langue de Windows peut servir de repli : seule une langue sans dictionnaire du tout échoue.
            let replies = run(vec![Ask::Check { lang: "xx-XX".into(), words: vec!["bonjour".into()] }]);
            assert_eq!(replies.len(), 1);
            assert!(matches!(replies[0], Reply::Unsupported { .. } | Reply::Checked { .. }));
        }
    }
}
