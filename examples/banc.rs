//! Banc de comparaison d'interface : client officiel contre Ferrocord.
//!
//! ```text
//! cargo run --example banc -- --comparer --client <releve-client.json> --ferrocord <releve-ferrocord.json>
//!                             --ancres <zone.toml> [--modules <modules.toml>] --sortie <dossier> [--suivi <suivi.tsv>]
//!                             [--etat <nom>]...
//! cargo run --example banc -- --suggerer --client <releve-client.json> --ferrocord <releve-ferrocord.json>
//!                             [--ancres <zone.toml>] [--modules <modules.toml>]
//! cargo run --example banc -- --help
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
//!   `superposition.png`). Avec `--suivi`, une ligne est ajoutée au fichier de suivi.
//!   `--etat nom` (répétable) dit dans quel état est le relevé du client : les ancres de la
//!   table qui déclarent `etat = ...` sans citer cet état sont laissées de côté ;
//! - `--suggerer` propose, pour chaque repère de Ferrocord, les nœuds du client qui le
//!   recouvrent (recouvrement d'au moins 0,6) avec une ébauche d'ancre à relire ;
//! - `--help` décrit la grammaire des tables et des sélecteurs (les nouveautés avec un exemple) ;
//!   elle est aussi dans `ferrocord::banc::ancres`, `ferrocord::banc::selecteur` et
//!   `ferrocord::banc::mesures`.

use ferrocord::banc;
use std::path::PathBuf;
use std::process::ExitCode;

/// Ce que `--help` écrit : la grammaire, avec un exemple par nouveauté.
const AIDE: &str = r#"banc : comparaison d'interface, client officiel contre Ferrocord

  banc --comparer --client <client.json> --ferrocord <ferrocord.json> --ancres <zone.toml>
       [--modules <modules.toml>] --sortie <dossier> [--suivi <suivi.tsv>] [--etat <nom>]...
  banc --suggerer --client <client.json> --ferrocord <ferrocord.json> [--ancres <zone.toml>] [--modules <modules.toml>]

SELECTEURS DU CLIENT (clé `client` d'une ancre, règles [[ignorer]])
  div.item@liste[aria-current=page]:2     balise.prefixe@module[attribut]:rang
  .entree@liste:dernier                   :dernier = le dernier parmi les frères qui vérifient l'étape
                                          (la dernière entrée de chaque liste, quel que soit leur nombre)
  [[ignorer]] client = ".carte@panneau"   si le module (@panneau) n'a pas sa classe signature dans le
                                          relevé, la règle n'ignore rien (jamais de correspondance
                                          souple) ; le rapport donne, par règle, les éléments trouvés
                                          et les nœuds écartés (zéro compris), et chaque ancre qui perd
                                          des nœuds à cause d'un [[ignorer]] le dit.

REPERES DE FERROCORD (clé `ferrocord` d'une ancre)
  sonde:salons.ligne#2                    le repère de ce nom, rang donné par le site
  sonde:salons.ligne[choisi]              filtre d'état : choisi, survol, non-lu, active, focus, ouvert,
                                          muet, danger ; plusieurs crochets se cumulent ; [cle=val],
                                          [cle^=debut], [cle*=milieu] lisent un attribut du repère
  sonde:salons.ligne[choisi]#-1           #-1 : la dernière instance (parmi celles qui passent les filtres),
                                          #-2 l'avant-dernière
  sonde:avatar@sonde:mp.ligne#3           un repère dans un repère, filtre et rang de chaque côté :
  sonde:icone#0@sonde:saisie.bouton[survol]   avec #-1 à l'intérieur, la dernière de chaque portée
  rect@sonde:avatar@sonde:mp.ligne        une forme (rect, texte, icone, image, cercle, trait, chemin,
                                          maillage) dans un repère, lui-même dans un repère
  a11y:button[nom^=Ajouter]#-1            nœud d'accessibilité (rang négatif accepté)

CLES D'UNE ANCRE
  nom, region ("coque"), parent, liste, client, ferrocord, mesures, largeur ("imposee" | "contenu")
  variantes = { survol = "survol", ouverte = "aria-expanded" }
        une chaîne : la clé (attribut du relevé) pour les deux côtés.
  variantes = { choisi = { client = "classe:choisie*", ferrocord = "choisi" } }
        une clé par côté ; un côté non dit prend le nom de la variante. "classe:nom" : la classe de ce
        nom (avant le hachage) ; "classe:debut*" : toute classe qui commence par "debut".
        Sans déclaration, ces états sont reconnus des deux côtés (noms de l'export de Ferrocord) :
        survol, choisi (aussi aria-selected), clavier (focus, focus-visible), non-lu, actif (active),
        ouvert, muet, danger.
  etat = "menu"   ou   etat = ["menu", "bulle"]
        l'état où l'ancre vit. Avec --etat menu, les ancres d'un autre état sont laissées de côté
        (ni mesurées, ni écart de présence) ; sans --etat, toutes les ancres comptent.
        Une table peut ainsi couvrir des menus sans relevé au repos : un lancement par relevé.
  voisine = "titre"
        l'ancre sœur de référence pour ecart-voisine-x et ecart-voisine-y (espace entre les deux
        boîtes sur l'axe ; négatif si elles se recouvrent) ; pour une liste, l'instance la plus proche.

MESURES (mesures = [...])
  x y w h               boîte entière (les formes rognées de Ferrocord : la boîte d'origine)
  vu-x vu-y vu-w vu-h   partie visible : `vu` du client, forme rognée de Ferrocord. Exemple : une pilule
                        de 8 de large dont 4 visibles donne w = 8 et vu-w = 4 des deux côtés.
  retrait-g retrait-d retrait-h retrait-b   distance au parent
  marge-g marge-d marges-h                  distance au contenu
  pas ecart             pas et écart verticaux entre les éléments d'une liste
  pas-x ecart-x         pas et écart horizontaux : chaque élément et son voisin de droite, sur la même rangée
  ecart-voisine-x ecart-voisine-y           écart à l'ancre `voisine` (voir plus haut)
  fond rayons bordure ombre opacite
        ombre : la première ombre portée visible ; les ombres transparentes et les ombres intérieures
        (inset) sont écartées (une intérieure visible laisse une note) ; rgb, rgba, hsl, oklab, hexadécimal.
  trait                 un filet : trait.epaisseur, trait.longueur, trait.couleur. Client : la bordure du
                        nœud (basse, haute, gauche, droite), ou son rectangle plein s'il n'a pas de
                        bordure. Ferrocord : le tracé `trait` du repère, ou son rectangle plein. Un filet
                        en bordure d'un côté et en rectangle de l'autre se compare donc.
  texte                 texte.taille, .graisse, .interligne, .couleur, .marge-g, .dy, .lignes
  texte-sans-couleur    les mêmes sans la couleur (nom coloré par le rôle, thème de profil)
  icone                 icone.w, .h, .retrait-g, .retrait-h, .couleur. Côté Ferrocord, la case est le
                        repère `icone` contenu dans l'ancre (sa boîte donnée), comme le dessin vectoriel
                        du client ; sans ce repère, la boîte de l'encre de la forme `icone`.
"#;

#[derive(Default)]
struct Args {
    comparer: bool,
    suggerer: bool,
    aide: bool,
    client: Option<PathBuf>,
    ferrocord: Option<PathBuf>,
    ancres: Option<PathBuf>,
    modules: Option<PathBuf>,
    sortie: Option<PathBuf>,
    suivi: Option<PathBuf>,
    etats: Vec<String>,
}

fn analyser() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut valeur = |nom: &str| it.next().map(PathBuf::from).ok_or_else(|| format!("{nom} attend un chemin"));
        match arg.as_str() {
            "--comparer" => a.comparer = true,
            "--suggerer" => a.suggerer = true,
            "--help" | "-h" | "--aide" => a.aide = true,
            "--client" => a.client = Some(valeur("--client")?),
            "--ferrocord" => a.ferrocord = Some(valeur("--ferrocord")?),
            "--ancres" => a.ancres = Some(valeur("--ancres")?),
            "--modules" => a.modules = Some(valeur("--modules")?),
            "--sortie" => a.sortie = Some(valeur("--sortie")?),
            "--suivi" => a.suivi = Some(valeur("--suivi")?),
            "--etat" => a.etats.push(valeur("--etat")?.to_string_lossy().into_owned()),
            "--figer" => return Err("--figer n'existe pas encore".into()),
            autre => return Err(format!("option inconnue : {autre}")),
        }
    }
    if a.aide {
        return Ok(a);
    }
    if a.comparer == a.suggerer {
        return Err("choisir exactement une action : --comparer ou --suggerer (ou --help)".into());
    }
    if a.suggerer && !a.etats.is_empty() {
        return Err("--etat ne sert qu'avec --comparer".into());
    }
    Ok(a)
}

fn lancer(a: Args) -> Result<(), String> {
    if a.aide {
        print!("{AIDE}");
        return Ok(());
    }
    let client = a.client.ok_or("--client manquant")?;
    let ferrocord = a.ferrocord.ok_or("--ferrocord manquant")?;
    if a.comparer {
        let ancres = a.ancres.ok_or("--ancres manquant")?;
        let sortie = a.sortie.ok_or("--sortie manquant")?;
        let r = banc::comparer_fichiers(&client, &ferrocord, &ancres, a.modules.as_deref(), &sortie, a.suivi.as_deref(), &a.etats)?;
        let s = r.resume();
        println!(
            "zone {} : {} ancres appariées sur {} (client) / {} (Ferrocord), {} mesures dont {} % dans la tolérance, somme des poids {}, écarts A {} / B {} / C {}",
            s.zone, s.ancres_appariees, s.ancres_client, s.ancres_ferrocord, s.mesures, s.pct_tolerance, s.somme_poids, s.a, s.b, s.c
        );
        if !a.etats.is_empty() {
            println!("  état(s) {} : {} ancre(s) d'un autre état laissée(s) de côté", a.etats.join(", "), r.autres_etats.len());
        }
        for i in &r.ignores {
            let effet = if i.ecartes == 0 { "aucun nœud écarté".to_string() } else { format!("{} nœud(s) écarté(s)", i.ecartes) };
            let reste = if i.remarque.is_empty() { String::new() } else { format!(" ({})", i.remarque) };
            println!("  ignorer « {} » : {} élément(s) trouvé(s), {effet}{reste}", i.regle, i.trouves);
        }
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
