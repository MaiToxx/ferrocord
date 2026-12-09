//! Sons de Discord, téléchargés sur le poste de l'utilisateur (lot L115).
//!
//! Ces sons appartiennent à Discord : Ferrocord n'en embarque aucun, dans
//! l'exécutable, l'installateur, les essais ni les ressources. Il fait comme
//! le client officiel : il va les chercher à l'adresse publique des ressources
//! de Discord (`https://discord.com/assets/<empreinte>.mp3`), une fois connecté,
//! seulement ceux qui manquent ou dont l'empreinte SHA-256 est fausse, et les
//! range dans `sons-discord/`, à côté du cache d'images.
//!
//! Sûreté : hôte exactement `discord.com` et chemin `/assets/…mp3` (règle des
//! sons de [`crate::net::cdn::CdnHosts::check_sound`], jamais celle des
//! images), réponse bornée à [`TAILLE_MAX`], SHA-256 vérifié AVANT d'écrire
//! (et à chaque lecture par [`lire_verifie`]), écriture par fichier temporaire
//! puis renommage, une seule passe par lancement, jamais de nouvelle
//! tentative en boucle. En cas d'échec (hors ligne, 404, empreinte changée),
//! le son de Ferrocord reste : rien ne casse.
//!
//! Cadence réseau : la passe est SÉQUENTIELLE (une requête à la fois, une
//! seule passe par lancement) et s'arrête à la première erreur de réseau ou au
//! premier « trop de requêtes » (429). Elle ne partage aucun budget avec le
//! limiteur de l'ordonnanceur d'images : seize petits fichiers, une fois, ne le
//! justifient pas.
//!
//! Table et empreintes : notice de Serein (`assets/sounds/README.md`, © 2026
//! Serein contributors, MIT OR Apache-2.0) ; seuls les noms, adresses et
//! empreintes en viennent, jamais un fichier de son.

use super::perso::{self, Empreinte};
use crate::net::cdn::FetchError;
use crate::state::notify::Kind;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

/// Hôte des ressources de Discord.
pub const HOTE: &str = "https://discord.com";
/// Dossier, sous le dossier de données, où sont rangés les sons.
pub const DOSSIER: &str = "sons-discord";
/// Taille d'un son téléchargé, au plus (octets) : au-delà, la réponse est refusée.
pub const TAILLE_MAX: usize = 256 * 1024;

/// Un son de Discord : l'événement qu'il remplace, son nom symbolique chez
/// Discord, son fichier sur le disque, son adresse et son empreinte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entree {
    pub kind: Kind,
    /// Nom symbolique dans l'application de Discord (`message1`, `call_ringing`…).
    pub symbole: &'static str,
    /// Nom du fichier dans [`dossier`].
    pub fichier: &'static str,
    /// Empreinte dans l'adresse : `https://discord.com/assets/<id>.mp3`.
    pub id: &'static str,
    /// SHA-256 attendu du fichier (64 caractères hexadécimaux).
    pub sha256: &'static str,
}

impl Entree {
    /// Adresse du son sur `hote` (`https://discord.com` en production).
    pub fn url(&self, hote: &str) -> String {
        format!("{}/assets/{}.mp3", hote.trim_end_matches('/'), self.id)
    }
}

const fn e(kind: Kind, symbole: &'static str, fichier: &'static str, id: &'static str, sha256: &'static str) -> Entree {
    Entree { kind, symbole, fichier, id, sha256 }
}

/// Les seize sons repris, dans l'ordre de la notice de Serein.
pub const TABLE: [Entree; 16] = [
    e(Kind::Message, "message1", "message.mp3", "3ed22d14f3c30bc4", "31ad0482eee7770597b8aa723a80fd041ade0b076679b12293664f1f1777211b"),
    e(Kind::CurrentChannel, "message3", "current-channel.mp3", "4f53c2f31ea0cdd8", "295dccacbdb0728ffbb8b220a278a9f3384f5966fe9b1428f33518ffa2998505"),
    e(Kind::Ring, "call_ringing", "incoming-ring.mp3", "c2a7111bb44b8da0", "a2365a04f839099538271d06889147475ceef0845f8cc010425618f5dc412880"),
    e(Kind::CallOut, "call_calling", "outgoing-ring.mp3", "5146737af413d88e", "c3999dbbbea7fca113d6f396b81d6054dd2dd6df79f442b62dfb74afddd36934"),
    e(Kind::VoiceMute, "mute", "mute.mp3", "2d3b4ba32c34c862", "f6194168829b0701e8b40817d5173afed4b3b1e0b5074ab82ca31d97e4cb65c1"),
    e(Kind::VoiceUnmute, "unmute", "unmute.mp3", "e74c4a06134a20e4", "1572881f90703c1e0cd138fe7486d2e53c0ac5d8509cade32029fb31650b9304"),
    e(Kind::VoiceDeafen, "deafen", "deafen.mp3", "529ff198eac567af", "dee4468bbafb321b159dcab42f52d1fbfb1d01358437e0a3088c3345979211b8"),
    e(Kind::VoiceUndeafen, "undeafen", "undeafen.mp3", "b150f03c89944403", "690b64977594baa41c7978d76259224f67799ba337df2d1045dce970ef82b243"),
    e(Kind::CameraOn, "camera_on", "camera-on.mp3", "855607d0932ea396", "faeb721a072575c96d1e140aaecd469bf3f7278347596968dddf22fdb65005bf"),
    e(Kind::StreamStart, "stream_started", "screen-share-on.mp3", "abe52a3c92953edb", "b5cb29d5d5cc0e8e22fa014bac4a1c2d601f6890ae6db1c18d4b6310283a3271"),
    e(Kind::StreamStop, "stream_ended", "screen-share-off.mp3", "cbff07b5a83e0321", "a724e183167405783122b997def6b3e6f53020957031224b27c434d6df8ef75f"),
    e(Kind::VoiceJoin, "user_join", "user-join.mp3", "b135ff6c8e091b43", "d30746caf3e4675ae0d822d51461a9ad24832afa1e20179c3c2fc7b50b911a26"),
    e(Kind::VoiceLeave, "user_leave", "user-leave.mp3", "7b9a183742515fc2", "9fd71c2d8112c82a7fb316602bb1645bc65f5edfa260110bbaae80090fbe9df0"),
    e(Kind::ViewerJoin, "stream_user_joined", "viewer-join.mp3", "3d2af2764581bb2e", "3b51208e7559fc5b16a297cd8d882648fa7534adf706dfbd529c39266d132213"),
    e(Kind::PttStart, "ptt_start", "ptt-start.mp3", "f5c8ec31889c5317", "9a06714cbc4fffe5c181be5499d08a3de31bcd21bfd0678c1a42764c0db4c99a"),
    e(Kind::PttStop, "ptt_stop", "ptt-stop.mp3", "34b5969be3a063ba", "e470a8a450681b6ef92251c974fc295b598445faf1749697765a9b293f50c0e7"),
];

/// Entrée de `kind` dans [`TABLE`], s'il en a une.
pub fn entree(kind: Kind) -> Option<&'static Entree> {
    TABLE.iter().find(|e| e.kind == kind)
}

/// Dossier des sons de Discord : `<données locales>/ferrocord/sons-discord`,
/// frère du cache d'images (donné par la même fonction que lui).
pub fn dossier() -> Option<PathBuf> {
    Some(crate::images::default_dir()?.parent()?.join(DOSSIER))
}

/// Fichier de Discord de `kind` dans `dossier` d'après `table`, s'il y en a un
/// (et pas plus gros que [`TAILLE_MAX`]). Seul le disque est regardé : l'empreinte
/// du contenu est vérifiée à la lecture ([`lire_verifie`]).
pub fn chercher(dossier: &Path, table: &[Entree], kind: Kind) -> Option<Empreinte> {
    let chemin = dossier.join(table.iter().find(|e| e.kind == kind)?.fichier);
    perso::empreinte(chemin).filter(|e| e.taille <= TAILLE_MAX as u64)
}

/// Lit et décode le fichier de Discord `chemin`, SEULEMENT si son SHA-256 est
/// `sha256_attendu` : un fichier abîmé ou remplacé n'est jamais joué.
pub fn lire_verifie(chemin: &Path, sha256_attendu: &str) -> Result<Vec<i16>, perso::Refus> {
    use std::io::Read;
    let f = std::fs::File::open(chemin).map_err(|_| perso::Refus::Lecture)?;
    let mut octets = Vec::new();
    f.take(TAILLE_MAX as u64 + 1).read_to_end(&mut octets).map_err(|_| perso::Refus::Lecture)?;
    if octets.len() > TAILLE_MAX {
        return Err(perso::Refus::TropGros);
    }
    if sha256(&octets) != sha256_attendu {
        return Err(perso::Refus::Format);
    }
    perso::decoder(octets, "mp3")
}

/// Sons dont la lecture la plus récente est venue d'un fichier de Discord
/// (bits de [`Kind::bit`]). Posé par le fil du bureau qui joue le son, lu par
/// l'interface pour la cadence des sonneries : aucun accès au disque côté interface.
static JOUE_DISCORD: AtomicU32 = AtomicU32::new(0);

/// Le fil du bureau publie l'origine du son qu'il vient de jouer pour `kind`.
pub fn publier_origine(kind: Kind, discord: bool) {
    if discord {
        JOUE_DISCORD.fetch_or(kind.bit(), Relaxed);
    } else {
        JOUE_DISCORD.fetch_and(!kind.bit(), Relaxed);
    }
}

/// Le dernier son joué pour `kind` venait-il d'un fichier de Discord ?
pub fn joue_discord(kind: Kind) -> bool {
    JOUE_DISCORD.load(Relaxed) & kind.bit() != 0
}

/// SHA-256 de `octets`, en hexadécimal minuscule.
pub fn sha256(octets: &[u8]) -> String {
    use std::fmt::Write;
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, octets).as_ref().iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Le fichier `chemin` existe-t-il, avec la bonne empreinte ? (Lu au plus [`TAILLE_MAX`] + 1 octets.)
fn juste(chemin: &Path, sha256_attendu: &str) -> bool {
    use std::io::Read;
    let Ok(f) = std::fs::File::open(chemin) else { return false };
    let mut octets = Vec::new();
    f.take(TAILLE_MAX as u64 + 1).read_to_end(&mut octets).is_ok() && octets.len() <= TAILLE_MAX && sha256(&octets) == sha256_attendu
}

/// Écrit `octets` dans `chemin` par un fichier voisin puis un renommage : le
/// fichier n'est jamais lu à moitié écrit.
fn ecrire(chemin: &Path, octets: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = chemin.with_extension("mp3.tmp");
    let ecrit = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(octets)?;
        f.sync_all()
    })();
    let fin = ecrit.and_then(|()| std::fs::rename(&tmp, chemin));
    if fin.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    fin
}

/// Ce qu'une passe de téléchargement a fait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bilan {
    /// Fichiers écrits.
    pub ecrits: usize,
    /// Fichiers déjà là, avec la bonne empreinte : aucune requête.
    pub deja: usize,
    /// Fichiers refusés ou introuvables (404, empreinte fausse, réponse trop grosse…).
    pub refuses: usize,
    /// La passe s'est arrêtée avant la fin (hors ligne, trop de requêtes).
    pub interrompue: bool,
}

/// Une passe : télécharge dans `dossier` les fichiers de `table` qui manquent ou
/// dont l'empreinte est fausse (un fichier présent mais faux est SUPPRIMÉ avant
/// d'être redemandé, pour qu'aucun fichier abîmé ne reste). `fetch(url)` rend la
/// réponse, déjà bornée par l'appelant à [`TAILLE_MAX`] ; `hote` :
/// `https://discord.com`, ou le faux serveur des essais. Les requêtes se font
/// une par une ; la passe s'arrête à la première erreur de réseau ou au premier
/// « trop de requêtes » (jamais de nouvelle tentative : la suivante aura lieu au
/// prochain lancement). Lectures, hachages et écritures se font hors du fil
/// asynchrone (`spawn_blocking`).
pub async fn telecharger<F, Fut>(fetch: F, dossier: &Path, table: &[Entree], hote: &str) -> Bilan
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, FetchError>>,
{
    let mut bilan = Bilan::default();
    // Les fichiers déjà bons sont reconnus avant toute requête ; un fichier faux est retiré.
    let (dir, entrees) = (dossier.to_path_buf(), table.to_vec());
    let balayage = tokio::task::spawn_blocking(move || {
        entrees
            .into_iter()
            .filter(|e| {
                let chemin = dir.join(e.fichier);
                if juste(&chemin, e.sha256) {
                    return false;
                }
                if chemin.exists() {
                    let _ = std::fs::remove_file(&chemin);
                }
                true
            })
            .collect::<Vec<Entree>>()
    })
    .await;
    // Tâche de balayage perdue : on ne sait rien des fichiers, pas de faux « déjà là ».
    let Ok(manquants) = balayage else {
        bilan.interrompue = true;
        return bilan;
    };
    bilan.deja = table.len().saturating_sub(manquants.len());
    if manquants.is_empty() {
        return bilan;
    }
    if std::fs::create_dir_all(dossier).is_err() {
        bilan.interrompue = true;
        return bilan;
    }
    for e in manquants {
        match fetch(e.url(hote)).await {
            Ok(octets) => {
                let chemin = dossier.join(e.fichier);
                // Empreinte changée : ce n'est plus le son attendu, rien n'est écrit.
                let ecrit = tokio::task::spawn_blocking(move || sha256(&octets) == e.sha256 && ecrire(&chemin, &octets).is_ok()).await.unwrap_or(false);
                if ecrit {
                    bilan.ecrits += 1;
                } else {
                    bilan.refuses += 1;
                }
            }
            Err(FetchError::NotFound | FetchError::Refused(_)) => bilan.refuses += 1,
            Err(FetchError::Network(_) | FetchError::RateLimited(_)) => {
                bilan.interrompue = true;
                break;
            }
        }
    }
    // Une seule ligne, sans adresse ni donnée personnelle.
    eprintln!("[sons] Discord : {} écrit(s), {} déjà là, {} refusé(s){}", bilan.ecrits, bilan.deja, bilan.refuses, if bilan.interrompue { ", passe interrompue" } else { "" });
    bilan
}

/// Passe de production : le client du CDN (règle des sons, sans jeton),
/// réponses bornées à [`TAILLE_MAX`], dans [`dossier`].
pub async fn passe(source: Arc<dyn crate::images::Source>) -> Bilan {
    let Some(dossier) = dossier() else { return Bilan::default() };
    telecharger(|url| source.fetch_sound(url, TAILLE_MAX), &dossier, &TABLE, HOTE).await
}
