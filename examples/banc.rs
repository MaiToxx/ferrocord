//! Banc de comparaison d'interface : client officiel contre Ferrocord.
//!
//! ```text
//! cargo run --example banc -- --comparer --client <releve-client.json> --ferrocord <releve-ferrocord.json>
//!                             --ancres <zone.toml> [--modules <modules.toml>] --sortie <dossier> [--suivi <suivi.tsv>]
//! cargo run --example banc -- --suggerer --client <releve-client.json> --ferrocord <releve-ferrocord.json>
//!                             [--ancres <zone.toml>] [--modules <modules.toml>]
//! ```
//!
//! Exemple :
//!
//! ```text
//! cargo run --example banc -- --comparer --client releves/amis.json --ferrocord releves/amis-ferrocord.json \
//!     --ancres ancres/amis.toml --modules ancres/modules.toml --sortie resultats/amis --suivi resultats/suivi.tsv
//! ```
//!
//! - `--comparer` lit les deux relevés et la table d'ancres, puis écrit dans le dossier de
//!   sortie : `ecarts.md` (écarts triés par poids, classes A, B, C), `ecarts.json`,
//!   `resume.json`, et trois images sans texte (`client.png`, `ferrocord.png`,
//!   `superposition.png`). Avec `--suivi`, une ligne est ajoutée au fichier de suivi ;
//! - `--suggerer` propose, pour chaque repère de Ferrocord, les nœuds du client qui le
//!   recouvrent (recouvrement d'au moins 0,6) avec une ébauche d'ancre à relire ;
//! - la grammaire des ancres est décrite dans `ferrocord::banc::ancres` et
//!   `ferrocord::banc::selecteur`.

use ferrocord::banc;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Default)]
struct Args {
    comparer: bool,
    suggerer: bool,
    client: Option<PathBuf>,
    ferrocord: Option<PathBuf>,
    ancres: Option<PathBuf>,
    modules: Option<PathBuf>,
    sortie: Option<PathBuf>,
    suivi: Option<PathBuf>,
}

fn analyser() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut valeur = |nom: &str| it.next().map(PathBuf::from).ok_or_else(|| format!("{nom} attend un chemin"));
        match arg.as_str() {
            "--comparer" => a.comparer = true,
            "--suggerer" => a.suggerer = true,
            "--client" => a.client = Some(valeur("--client")?),
            "--ferrocord" => a.ferrocord = Some(valeur("--ferrocord")?),
            "--ancres" => a.ancres = Some(valeur("--ancres")?),
            "--modules" => a.modules = Some(valeur("--modules")?),
            "--sortie" => a.sortie = Some(valeur("--sortie")?),
            "--suivi" => a.suivi = Some(valeur("--suivi")?),
            "--figer" => return Err("--figer n'existe pas encore".into()),
            autre => return Err(format!("option inconnue : {autre}")),
        }
    }
    if a.comparer == a.suggerer {
        return Err("choisir exactement une action : --comparer ou --suggerer".into());
    }
    Ok(a)
}

fn lancer(a: Args) -> Result<(), String> {
    let client = a.client.ok_or("--client manquant")?;
    let ferrocord = a.ferrocord.ok_or("--ferrocord manquant")?;
    if a.comparer {
        let ancres = a.ancres.ok_or("--ancres manquant")?;
        let sortie = a.sortie.ok_or("--sortie manquant")?;
        let r = banc::comparer_fichiers(&client, &ferrocord, &ancres, a.modules.as_deref(), &sortie, a.suivi.as_deref())?;
        let s = r.resume();
        println!(
            "zone {} : {} ancres appariées sur {} (client) / {} (Ferrocord), {} mesures dont {} % dans la tolérance, somme des poids {}, écarts A {} / B {} / C {}",
            s.zone, s.ancres_appariees, s.ancres_client, s.ancres_ferrocord, s.mesures, s.pct_tolerance, s.somme_poids, s.a, s.b, s.c
        );
        for (a, c, m) in &r.diagnostics {
            println!("  ancre {a} ({c}) : {m}");
        }
        println!("résultats dans {}", sortie.display());
    } else {
        print!("{}", banc::suggerer_fichiers(&client, &ferrocord, a.ancres.as_deref(), a.modules.as_deref())?);
    }
    Ok(())
}

fn main() -> ExitCode {
    match analyser().and_then(lancer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("banc : {e}");
            ExitCode::from(2)
        }
    }
}
