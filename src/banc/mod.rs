//! Banc de comparaison d'interface : compare deux relevés JSON (client officiel
//! et Ferrocord) par une table d'ancres et sort les écarts par poids visuel.
//!
//! Ce module ne dépend d'aucune partie de l'interface (`ui`, `egui`) : il lit
//! des relevés, des tables d'ancres et des `modules.toml`, mesure, compare, écrit
//! des rapports et des images sans texte. La ligne de commande est
//! `examples/banc.rs`. Pour mesurer un relevé en mémoire, sans fichier, voir
//! [`mesurer`].

pub mod ancres;
pub mod couleur;
pub mod ecarts;
pub mod format;
pub mod image;
pub mod mesures;
pub mod selecteur;

pub use ancres::{Suggestion, Table, lire_modules, lire_modules_texte, suggerer, texte_suggestions};
pub use ecarts::{Rapport, comparer, comparer_etats};
pub use format::Releve;
pub use mesures::{MesureVariante, mesurer};
pub use selecteur::Modules;

use std::path::Path;

fn nom_de(chemin: &Path) -> String {
    chemin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Compare deux relevés d'après une table d'ancres et écrit tout dans `sortie` :
/// `ecarts.md`, `ecarts.json`, `resume.json`, `client.png`, `ferrocord.png`,
/// `superposition.png`, et une ligne dans `suivi` s'il est donné. `etats` : les états du
/// relevé (voir [`comparer_etats`]) ; vide, toutes les ancres de la table comptent.
pub fn comparer_fichiers(client: &Path, ferrocord: &Path, ancres: &Path, modules: Option<&Path>, sortie: &Path, suivi: Option<&Path>, etats: &[String]) -> Result<Rapport, String> {
    let (c, f) = (Releve::lire(client)?, Releve::lire(ferrocord)?);
    let table = Table::lire(ancres)?;
    let modules = match modules {
        Some(m) => lire_modules(m)?,
        None => Modules::default(),
    };
    let mut rapport = comparer_etats(&c, &f, &table, &modules, etats);
    rapport.fichier_client = nom_de(client);
    rapport.fichier_ferrocord = nom_de(ferrocord);
    rapport.ecrire(sortie)?;
    image::ecrire_images(sortie, &c, &f, &rapport)?;
    if let Some(s) = suivi {
        rapport.ajouter_au_suivi(s)?;
    }
    Ok(rapport)
}

/// Propose des ancres par recouvrement géométrique (texte prêt à relire).
pub fn suggerer_fichiers(client: &Path, ferrocord: &Path, ancres: Option<&Path>, modules: Option<&Path>) -> Result<String, String> {
    let (c, f) = (Releve::lire(client)?, Releve::lire(ferrocord)?);
    let table = ancres.map(Table::lire).transpose()?;
    let modules = match modules {
        Some(m) => lire_modules(m)?,
        None => Modules::default(),
    };
    Ok(texte_suggestions(&suggerer(&c, &f, table.as_ref(), &modules, 0.6), &c, &f))
}
