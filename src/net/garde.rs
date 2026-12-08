//! Garde anti-rafale : regarde le rythme des écritures sur la durée et
//! prévient l'utilisateur, une fois, quand il ressemble à du spam. Les
//! compartiments de `ratelimit` ne voient que les limites que Discord
//! annonce ; des rafales qu'aucun compartiment ne signale (le même texte
//! dans plusieurs salons, des acceptations d'amis à la chaîne) peuvent
//! pourtant faire sanctionner un compte.
//!
//! Cœur pur : l'heure est toujours passée en paramètre (tests instantanés et
//! déterministes, comme `gwlimit`). La garde n'empêche rien et n'envoie rien
//! à personne : elle publie au plus un avis par genre toutes les 3 minutes
//! (`Event::Garde`), que l'interface montre sans bloquer.
//!
//! Les seuils sont ceux de Ferrocord, choisis à la mesure d'un usage humain
//! courant (rafale de messages, copier-coller dans quelques salons) : un
//! avis trop fréquent ne servirait à rien, un avis trop tardif non plus.

use crate::state::Genre;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

/// Écart minimal entre deux avis du même genre.
pub const AVIS_ECART: Duration = Duration::from_secs(180);
/// Textes plus courts que cela (« ok », « merci ») : jamais comptés comme « même texte ».
const TEXTE_MIN: usize = 12;
/// Empreintes de texte gardées au plus (mémoire bornée ; au-delà, la table est vidée).
const EMPREINTES_MAX: usize = 128;

/// Règle d'un genre : au moins `seuil` événements dans `fenetre` donnent un avis.
struct Regle {
    genre: Genre,
    fenetre: Duration,
    seuil: usize,
}

const fn secondes(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// Table des règles, une par genre (même ordre que `Genre::ALL`).
/// - Messages : 15 en 30 s, soit un toutes les 2 s sans pause, au-delà de la
///   frappe d'une conversation vive.
/// - Même texte : 4 salons différents en 2 min (un copier-coller dans trois
///   salons reste un usage courant).
/// - Invitations : 4 salons différents en 15 min (annoncer son serveur dans
///   trois salons de suite reste un geste courant ; le quatrième en un quart
///   d'heure ressemble déjà à de la publicité).
/// - Mentions de masse : 3 messages en 10 min.
/// - Ouvertures de MP : 7 en 15 min (lancer quelques conversations à la suite
///   est normal, une dizaine en un quart d'heure ne l'est plus).
/// - Amis : 8 changements en 10 min (la file de `relations_rest` les espace déjà).
/// - Limites : 5 refus de débit en 2 min.
const REGLES: [Regle; 7] = [
    Regle { genre: Genre::Messages, fenetre: secondes(30), seuil: 15 },
    Regle { genre: Genre::MemeTexte, fenetre: secondes(120), seuil: 4 },
    Regle { genre: Genre::Invitations, fenetre: secondes(900), seuil: 4 },
    Regle { genre: Genre::Mentions, fenetre: secondes(600), seuil: 3 },
    Regle { genre: Genre::Ouvertures, fenetre: secondes(900), seuil: 7 },
    Regle { genre: Genre::Amis, fenetre: secondes(600), seuil: 8 },
    Regle { genre: Genre::Limites, fenetre: secondes(120), seuil: 5 },
];

fn regle(genre: Genre) -> &'static Regle {
    let r = &REGLES[genre.index()];
    debug_assert_eq!(r.genre, genre, "REGLES suit l'ordre de Genre");
    r
}

/// Genre d'une requête d'après son modèle de route (`Route::template`), s'il
/// en est un : message envoyé, MP ouvert, changement d'ami.
pub fn genre_de_route(template: &str) -> Option<Genre> {
    match template {
        "POST /channels/{}/messages" => Some(Genre::Messages),
        "POST /users/@me/channels" => Some(Genre::Ouvertures),
        "POST /users/@me/relationships" | "PUT /users/@me/relationships/{}" | "DELETE /users/@me/relationships/{}" | "PUT /users/@me/relationships/{}/ignore" | "DELETE /users/@me/relationships/{}/ignore" => Some(Genre::Amis),
        _ => None,
    }
}

/// Texte réduit à l'essentiel : minuscules, blancs repliés, bords retirés.
fn normaliser(texte: &str) -> String {
    texte.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn empreinte(normalise: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    normalise.hash(&mut h);
    h.finish()
}

/// Le texte (normalisé) porte-t-il une invitation à un serveur ?
fn invite(normalise: &str) -> bool {
    ["discord.gg/", "discord.com/invite/", "discordapp.com/invite/"].iter().any(|m| normalise.contains(m))
}

/// Le texte (normalisé) mentionne-t-il tout le monde ?
fn mention_de_masse(normalise: &str) -> bool {
    normalise.contains("@everyone") || normalise.contains("@here")
}

#[derive(Default)]
pub struct Garde {
    /// Instants récents de chaque genre (élagués à chaque note).
    files: [VecDeque<Instant>; 7],
    /// Dernier avis publié de chaque genre.
    avis: [Option<Instant>; 7],
    /// Même texte : (instant, salon) récents, par empreinte du texte.
    textes: HashMap<u64, VecDeque<(Instant, u64)>>,
    /// Invitations : (instant, salon) récents.
    invitations: VecDeque<(Instant, u64)>,
}

fn elaguer<T>(file: &mut VecDeque<T>, now: Instant, fenetre: Duration, instant: impl Fn(&T) -> Instant) {
    while file.front().is_some_and(|t| now.saturating_duration_since(instant(t)) >= fenetre) {
        file.pop_front();
    }
}

impl Garde {
    /// `Some(n)` si `n` événements du genre sont dans la fenêtre et qu'un avis
    /// est dû (seuil atteint, dernier avis du genre vieux de plus de 3 minutes).
    fn avis(&mut self, genre: Genre, n: usize, now: Instant) -> Option<(Genre, u32)> {
        if n < regle(genre).seuil {
            return None;
        }
        let dernier = &mut self.avis[genre.index()];
        if dernier.is_some_and(|t| now.saturating_duration_since(t) < AVIS_ECART) {
            return None;
        }
        *dernier = Some(now);
        Some((genre, u32::try_from(n).unwrap_or(u32::MAX)))
    }

    /// Note un événement du genre ; rend l'avis à publier, s'il y en a un.
    /// Les files sont élaguées ici, donc bornées par la fenêtre.
    pub fn note(&mut self, genre: Genre, now: Instant) -> Option<(Genre, u32)> {
        let fenetre = regle(genre).fenetre;
        let file = &mut self.files[genre.index()];
        elaguer(file, now, fenetre, |t| *t);
        file.push_back(now);
        let n = file.len();
        self.avis(genre, n, now)
    }

    /// Note un message envoyé dans `salon` : selon son texte, il compte pour
    /// « même texte », invitation ou mention de masse. Les avis dus, au plus un par genre.
    pub fn note_texte(&mut self, salon: u64, texte: &str, now: Instant) -> Vec<(Genre, u32)> {
        let norm = normaliser(texte);
        let mut dus = Vec::new();
        if norm.chars().count() >= TEXTE_MIN {
            let fenetre = regle(Genre::MemeTexte).fenetre;
            self.textes.retain(|_, f| {
                elaguer(f, now, fenetre, |(t, _)| *t);
                !f.is_empty()
            });
            if self.textes.len() >= EMPREINTES_MAX {
                // Plus d'empreintes que de place : la table repart de zéro (borne simple).
                self.textes.clear();
            }
            let f = self.textes.entry(empreinte(&norm)).or_default();
            f.push_back((now, salon));
            let salons = f.iter().map(|(_, s)| *s).collect::<HashSet<_>>().len();
            dus.extend(self.avis(Genre::MemeTexte, salons, now));
        }
        if invite(&norm) {
            elaguer(&mut self.invitations, now, regle(Genre::Invitations).fenetre, |(t, _)| *t);
            self.invitations.push_back((now, salon));
            let salons = self.invitations.iter().map(|(_, s)| *s).collect::<HashSet<_>>().len();
            dus.extend(self.avis(Genre::Invitations, salons, now));
        }
        if mention_de_masse(&norm) {
            dus.extend(self.note(Genre::Mentions, now));
        }
        dus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn same_text_in_four_rooms_warns_once_then_waits_three_minutes() {
        let (mut g, t) = (Garde::default(), t0());
        let texte = "Venez voir mon super serveur de jeu";
        for (i, salon) in [1u64, 2, 3].into_iter().enumerate() {
            assert!(g.note_texte(salon, texte, t + s(i as u64 * 10)).is_empty(), "salon {salon}");
        }
        // Mise en forme différente, même texte : une seule empreinte.
        let avis = g.note_texte(4, "  venez VOIR   mon super serveur de jeu ", t + s(30));
        assert_eq!(avis, vec![(Genre::MemeTexte, 4)]);
        // Un cinquième salon avant 3 minutes : rien.
        assert!(g.note_texte(5, texte, t + s(40)).is_empty());
        // Après 3 minutes, la fenêtre (2 min) est vide : il faut de nouveau 4 salons.
        assert!(g.note_texte(6, texte, t + s(40 + 181)).is_empty());
    }

    #[test]
    fn a_second_notice_of_the_same_kind_waits_three_minutes() {
        let (mut g, t) = (Garde::default(), t0());
        let mut avis = Vec::new();
        // 15 messages en 15 s : avis ; la rafale continue : pas d'autre avis.
        for i in 0..40u64 {
            avis.extend(g.note(Genre::Messages, t + Duration::from_millis(i * 500)));
        }
        assert_eq!(avis, vec![(Genre::Messages, 15)]);
        // Rafale après les 3 minutes : nouvel avis.
        let apres = t + s(200);
        let mut dus = Vec::new();
        for i in 0..15u64 {
            dus.extend(g.note(Genre::Messages, apres + Duration::from_millis(i * 100)));
        }
        assert_eq!(dus, vec![(Genre::Messages, 15)]);
    }

    #[test]
    fn the_window_slides_and_is_pruned() {
        let (mut g, t) = (Garde::default(), t0());
        // 14 messages, puis une longue pause : les anciens sortent de la fenêtre.
        for i in 0..14u64 {
            assert!(g.note(Genre::Messages, t + Duration::from_millis(i * 100)).is_none());
        }
        assert!(g.note(Genre::Messages, t + s(60)).is_none());
        assert_eq!(g.files[Genre::Messages.index()].len(), 1, "files élaguées");
    }

    #[test]
    fn short_texts_and_the_same_room_do_not_count() {
        let (mut g, t) = (Garde::default(), t0());
        for salon in 1..=10u64 {
            assert!(g.note_texte(salon, "merci !", t).is_empty());
        }
        // Le même long texte dix fois dans un seul salon : un seul salon.
        for i in 0..10u64 {
            assert!(g.note_texte(1, "Un texte assez long pour compter", t + s(i)).is_empty());
        }
    }

    #[test]
    fn invitations_and_mass_mentions_are_recognised() {
        let (mut g, t) = (Garde::default(), t0());
        let mut avis = Vec::new();
        for salon in 1..=4u64 {
            avis.extend(g.note_texte(salon, &format!("rejoins discord.gg/abc{salon} vite"), t + s(salon)));
        }
        assert_eq!(avis, vec![(Genre::Invitations, 4)]);
        let mut avis = Vec::new();
        for i in 0..3u64 {
            avis.extend(g.note_texte(1, "@everyone venez", t + s(i)));
        }
        assert_eq!(avis, vec![(Genre::Mentions, 3)]);
    }

    #[test]
    fn routes_are_classified() {
        assert_eq!(genre_de_route("POST /channels/{}/messages"), Some(Genre::Messages));
        assert_eq!(genre_de_route("POST /users/@me/channels"), Some(Genre::Ouvertures));
        assert_eq!(genre_de_route("PUT /users/@me/relationships/{}"), Some(Genre::Amis));
        assert_eq!(genre_de_route("PATCH /users/@me/relationships/{}"), None);
        assert_eq!(genre_de_route("GET /channels/{}/messages"), None);
    }

    #[test]
    fn memory_stays_bounded() {
        let (mut g, t) = (Garde::default(), t0());
        for i in 0..1000u64 {
            g.note_texte(i, &format!("un texte différent numéro {i} assez long"), t);
        }
        assert!(g.textes.len() <= EMPREINTES_MAX);
    }
}
