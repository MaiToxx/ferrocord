# Fabrique une version publiable de Ferrocord dans dist\<version>\, SANS RIEN
# ENVOYER : ni `git push`, ni `gh`, ni aucune requête. La commande de
# publication est affichée à la fin ; c'est vous qui la lancez.
#
#   powershell -ExecutionPolicy Bypass -File tools\publier.ps1 -ClePrivee <fichier hors du dépôt>
#   powershell -ExecutionPolicy Bypass -File tools\publier.ps1 -CreerCle -ClePrivee <fichier hors du dépôt>
#
# La clé privée peut aussi être nommée par la variable FERROCORD_CLE_PRIVEE.
# Elle n'est jamais affichée, jamais copiée, et refusée si elle se trouve
# dans un dépôt git. Marche à suivre complète : docs\distribution.md.
#
# Ce que fait une fabrication :
#   1. vérifie que l'arbre git est propre, que la clé privée est bien celle
#      dont l'exécutable intègre la clé publique, que la version est nouvelle ;
#   2. exige clippy et la suite d'essais verts pour ce contenu exact : un reçu
#      de tools\essais.ps1 qui nomme cet arbre git, ou, sans reçu valable, les
#      essais lancés ici. Aucune option ne permet de s'en passer ;
#      Juste après, vérifie licences, sources et failles connues des
#      dépendances (cargo deny et cargo audit s'ils sont là, et toujours
#      tools\licences.ps1 -Verifier), sans rien envoyer ;
#   3. compile `cargo build --release` (bibliothèque C liée dedans) ;
#   4. écrit dans dist\<version>\ : Ferrocord-<version>-x64.exe, le même
#      compressé Ferrocord-<version>-x64.exe.deflate (ce que téléchargent les
#      mises à jour), le manifeste signé ferrocord-manifeste.json, SHA256SUMS,
#      NOTES.md (git log depuis la dernière étiquette) ;
#   5. affiche la commande `gh release create …`.
param(
    # Fichier de la clé privée (PKCS#8 Ed25519), hors de tout dépôt git.
    [string]$ClePrivee = $env:FERROCORD_CLE_PRIVEE,
    # Crée la paire de clés (une seule fois) au lieu de fabriquer une version.
    [switch]$CreerCle,
    # propriétaire/dépôt GitHub ; par défaut, celui de src\install\update\depot.txt.
    [string]$Depot = '',
    # Dossier de sortie ; par défaut dist\ à la racine du dépôt (ignoré par git).
    [string]$Sortie = '',
    # Essais de ce script seulement : exécutable déjà compilé (ni clippy, ni
    # essais, ni `cargo build --release`). Refusé avec la clé publique
    # intégrée : il faut une clé d'essai et sa clé publique (-ClePublique).
    [string]$Exe = '',
    # Essais seulement : fichier de clé publique à comparer et à écrire, à la
    # place de src\install\update\cle_publique.txt.
    [string]$ClePublique = '',
    # Essais seulement : ne pas exiger un arbre git propre.
    [switch]$ArbreNonPropre,
    # Notes de version rédigées (fichier Markdown, UTF-8, hors du dépôt ou ignoré
    # par git) : elles remplacent le `git log` dans NOTES.md et dans le manifeste
    # signé, donc dans le bandeau « nouveautés » de l'application.
    [string]$Notes = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$racine = Split-Path -Parent $PSScriptRoot
$sansBom = New-Object Text.UTF8Encoding $false
if (-not $ClePublique) { $ClePublique = Join-Path $racine 'src\install\update\cle_publique.txt' }
$manifesteSigner = Join-Path $PSScriptRoot 'signer\Cargo.toml'
. (Join-Path $PSScriptRoot 'recu.ps1')

function Echec([string]$message) {
    Write-Host "ERREUR : $message" -ForegroundColor Red
    exit 1
}

# Coupe un texte a `$max` unites UTF-16 au plus, sans separer une paire de substitution (emoji).
function Couper-Notes([string]$texte, [int]$max) {
    if ($texte.Length -le $max) { return $texte }
    $fin = $max
    if ([char]::IsHighSurrogate($texte[$fin - 1])) { $fin-- }
    return $texte.Substring(0, $fin)
}

# Lance l'outil de signature ; rend sa sortie standard (jamais la clé privée,
# que l'outil n'affiche pas).
function Signer {
    # --locked : les dépendances de l'outil qui signe sont celles de son Cargo.lock, pas d'autres.
    $sortie = & cargo run --quiet --release --locked --manifest-path $manifesteSigner -- @args
    if ($LASTEXITCODE -ne 0) { Echec "tools\signer a échoué (voir le message ci-dessus)." }
    return $sortie
}

# Licences, doublons, sources et failles connues des dépendances : RIEN n'est
# envoyé, aucune requête (`--frozen`, `--no-fetch`). Les outils sont facultatifs :
#   - `cargo deny` s'il répond : licences hors de deny.toml, jokers, sources
#     inconnues arrêtent la fabrication ;
#   - `cargo audit` s'il répond ET que la base RustSec est là (création et mise
#     à jour, en ligne et à la main : `cargo audit update-db`) : une faille
#     connue arrête la fabrication ; paquets non maintenus : affichés seulement ;
#   - `tools\licences.ps1 -Verifier` dans tous les cas : liste blanche lue dans
#     deny.toml, polices et bibliothèques C liées en plus.
function VerifierLicences {
    Write-Host 'Licences, sources et failles des dépendances…'
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        & cargo deny --frozen check licenses bans sources
        if ($LASTEXITCODE -ne 0) { Echec "cargo deny refuse une dépendance (licence hors de deny.toml, joker, source inconnue) : voir ci-dessus. Relisez-la ; pour l'accepter, modifiez deny.toml." }
    } else {
        Write-Host 'cargo-deny absent : vérification par la liste blanche seule (tools\licences.ps1 -Verifier).' -ForegroundColor Yellow
    }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $base = Join-Path $cargoHome 'advisory-db'
    if (-not (Get-Command cargo-audit -ErrorAction SilentlyContinue)) {
        Write-Host 'cargo-audit absent : failles connues non vérifiées.' -ForegroundColor Yellow
    } elseif (-not (Test-Path -LiteralPath $base -PathType Container)) {
        Write-Host "base RustSec absente ($base) : cargo audit sauté. Créez-la en ligne, à la main : cargo audit update-db" -ForegroundColor Yellow
    } else {
        # Date de la base : dernier avis enregistré (git), sinon date du dossier.
        $date = $null
        $iso = $null
        try {
            $iso = & git -C $base log -1 --format=%cI 2>$null
            if ($LASTEXITCODE -ne 0) { $iso = $null }
        } catch { $iso = $null }
        if ($iso) { $date = [DateTime]::Parse(($iso | Select-Object -First 1).Trim(), [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::RoundtripKind) }
        if (-not $date) { $date = (Get-Item -LiteralPath $base).LastWriteTime }
        $age = [int]((Get-Date) - $date).TotalDays
        Write-Host "Base RustSec du $($date.ToString('yyyy-MM-dd')) ($age jours)."
        if ($age -gt 30) { Write-Host 'Base de plus de 30 jours : mettez-la à jour (en ligne, à la main) par : cargo audit update-db' -ForegroundColor Yellow }
        # --no-yanked : la vérification des versions retirées interroge l'index en ligne.
        & cargo audit --db $base --no-fetch --stale --no-yanked --target-os windows --target-arch x86_64
        if ($LASTEXITCODE -ne 0) { Echec "cargo audit signale une faille connue : voir ci-dessus. Mettez la dépendance à jour, ou, sans remplaçant, ignorez l'avis dans .cargo\audit.toml, à la racine du dépôt : [advisories] puis ignore = [""RUSTSEC-AAAA-NNNN""], avec un commentaire qui donne la raison." }
    }
    try {
        & (Join-Path $PSScriptRoot 'licences.ps1') -Verifier
    } catch {
        Echec "tools\licences.ps1 -Verifier : $($_.Exception.Message)"
    }
}

# DLL de la bibliothèque C de Microsoft nommées dans un exécutable (les noms
# de la table des imports sont en ASCII). Vide : elle est liée dedans.
function DllBibliothequeC([string]$fichier) {
    $texte = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($fichier))
    $trouvees = @()
    foreach ($nom in 'VCRUNTIME140', 'MSVCP140', 'api-ms-win-crt-') {
        if ($texte.IndexOf($nom, [StringComparison]::OrdinalIgnoreCase) -ge 0) { $trouvees += $nom }
    }
    return $trouvees
}

# Première ligne utile d'un fichier dont les commentaires commencent par #.
function LigneUtile([string]$fichier) {
    if (-not (Test-Path -LiteralPath $fichier -PathType Leaf)) { return '' }
    $ligne = Get-Content -LiteralPath $fichier -Encoding UTF8 | ForEach-Object { $_.Trim() } | Where-Object { $_ -and -not $_.StartsWith('#') } | Select-Object -First 1
    if ($ligne) { return $ligne } else { return '' }
}

# --- -Exe : avec une clé d'essai seulement ----------------------------------
# Un manifeste que les installations accepteraient ne se signe que pour un
# exécutable compilé ici, à partir du contenu essayé. Sans cela, -Exe serait
# une autre façon de publier sans clippy ni essais.
if ($Exe -and -not $CreerCle) {
    $integree = LigneUtile (Join-Path $racine 'src\install\update\cle_publique.txt')
    if ($integree -and (LigneUtile $ClePublique).ToLower() -eq $integree.ToLower()) {
        Echec "-Exe sert à essayer ce script avec une clé d'essai (-ClePublique <sa clé publique>). Avec la clé des vraies mises à jour, l'exécutable est toujours compilé ici, après clippy et les essais."
    }
}

# --- La clé privée : nommée, et hors de tout dépôt git ----------------------
if (-not $ClePrivee) {
    Echec "nommez le fichier de la clé privée : -ClePrivee <fichier>, ou la variable FERROCORD_CLE_PRIVEE. Il doit être HORS du dépôt."
}
$ClePrivee = [IO.Path]::GetFullPath($ClePrivee)
$dossier = Split-Path -Parent $ClePrivee
while ($dossier) {
    if (Test-Path -LiteralPath (Join-Path $dossier '.git')) {
        Echec "la clé privée serait dans un dépôt git ($dossier). Gardez-la ailleurs (clé USB chiffrée, dossier personnel hors projet)."
    }
    $parent = Split-Path -Parent $dossier
    if ($parent -eq $dossier) { break }
    $dossier = $parent
}

# --- Création de la paire de clés (commande à part, explicite) ---------------
if ($CreerCle) {
    if (Test-Path -LiteralPath $ClePrivee) { Echec "ce fichier existe déjà : rien n'est remplacé. Pour renouveler la clé, voir docs\distribution.md." }
    $dossierCle = Split-Path -Parent $ClePrivee
    if (-not (Test-Path -LiteralPath $dossierCle -PathType Container)) { Echec "le dossier de la clé privée n'existe pas : $dossierCle" }
    Signer cle --privee $ClePrivee --publique $ClePublique | Out-Null
    Write-Host ''
    Write-Host 'Paire de clés créée.' -ForegroundColor Green
    Write-Host "  Clé privée  : $ClePrivee"
    Write-Host '                Sauvegardez-la sur un support à part. Qui la possède peut signer des mises à jour.'
    Write-Host "  Clé publique : $ClePublique"
    Write-Host '                À commiter : elle est intégrée à l''exécutable (git add, git commit).'
    exit 0
}

if (-not (Test-Path -LiteralPath $ClePrivee -PathType Leaf)) {
    Echec "clé privée introuvable : $ClePrivee. Pour en créer une : tools\publier.ps1 -CreerCle -ClePrivee <fichier>."
}

# --- Arbre git propre --------------------------------------------------------
Push-Location $racine
try {
    $sale = & git status --porcelain
    if ($LASTEXITCODE -ne 0) { Echec "git status a échoué : ce dossier n'est pas un dépôt git ?" }
    if ($sale -and -not $ArbreNonPropre) {
        Echec "l'arbre git n'est pas propre. Commitez ou retirez ces changements, puis recommencez :`n$($sale -join "`n")"
    }
    $commit = (& git rev-parse HEAD).Trim()

    # --- Version, dépôt, clé publique ---------------------------------------
    $m = Select-String -LiteralPath (Join-Path $racine 'Cargo.toml') -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' | Select-Object -First 1
    if (-not $m) { Echec "version introuvable dans Cargo.toml (attendue : majeur.mineur.correctif)." }
    $version = $m.Matches[0].Groups[1].Value
    $etiquette = "v$version"
    if (& git tag --list $etiquette) {
        Echec "l'étiquette $etiquette existe déjà : augmentez la version dans Cargo.toml (une version publiée ne se refait pas)."
    }

    $depotIntegre = LigneUtile (Join-Path $racine 'src\install\update\depot.txt')
    if (-not $Depot) { $Depot = $depotIntegre }
    if ($Depot -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$') {
        Echec "dépôt GitHub inconnu. Écrivez propriétaire/dépôt dans src\install\update\depot.txt (et commitez), ou passez -Depot."
    }
    if ($depotIntegre -ne $Depot) {
        Write-Host "ATTENTION : src\install\update\depot.txt ne nomme pas $Depot. L'exécutable fabriqué ne cherchera pas ses mises à jour dans ce dépôt." -ForegroundColor Yellow
    }

    $publiqueIntegree = LigneUtile $ClePublique
    if (-not $publiqueIntegree) {
        Echec "aucune clé publique dans $ClePublique : l'exécutable refuserait toute mise à jour. Créez la paire : tools\publier.ps1 -CreerCle -ClePrivee <fichier>, puis commitez la clé publique."
    }
    $publique = (Signer publique --privee $ClePrivee | Select-Object -Last 1).Trim()
    if ($publique -ne $publiqueIntegree.ToLower()) {
        Echec "cette clé privée n'est pas celle de la clé publique intégrée ($ClePublique). Les installations refuseraient le manifeste."
    }

    # --- Compilation ----------------------------------------------------------
    if (-not $Exe) {
        # Rien ne part chez les utilisateurs sans clippy ni essais verts (audit
        # 0.1.33), et verts pour ce contenu exact : un reçu le prouve, une
        # déclaration ne suffit plus (audit 0.1.53).
        try {
            ExigerEssais $racine
        } catch {
            Echec $_.Exception.Message
        }
        VerifierLicences
        Write-Host "Compilation de Ferrocord $version (cargo build --release --locked, crt-static)…"
        # La bibliothèque C de Microsoft est liée dans l'exécutable publié : il
        # démarre aussi sur un Windows sans le redistribuable Visual C++ (audit
        # 0.1.53, constat 13). Pour cette compilation seulement : en débogage,
        # elle fait dépasser la limite du fichier de symboles (LNK1140).
        $drapeauxAvant = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
        try {
            & cargo build --release --locked
        } finally {
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $drapeauxAvant
        }
        if ($LASTEXITCODE -ne 0) { Echec "la compilation a échoué." }
        $cible = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $racine 'target' }
        $Exe = Join-Path $cible 'release\ferrocord.exe'
    } else {
        # Essais du script (-Exe) : pas de compilation, mais la vérification des licences reste.
        VerifierLicences
    }
    if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { Echec "exécutable introuvable : $Exe" }
    # Rien ne part s'il faut encore une DLL de la bibliothèque C pour démarrer.
    $dllC = @(DllBibliothequeC $Exe)
    if ($dllC.Count -gt 0) {
        Echec "l'exécutable dépend encore de la bibliothèque C de Microsoft ($($dllC -join ', ')) : il ne démarrerait pas sur un Windows sans le redistribuable Visual C++. Compilez-le par ce script, sans RUSTFLAGS dans l'environnement."
    }

    # --- Dossier de la version -------------------------------------------------
    if (-not $Sortie) { $Sortie = Join-Path $racine 'dist' }
    $dist = Join-Path ([IO.Path]::GetFullPath($Sortie)) $version
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $nomExe = "Ferrocord-$version-x64.exe"
    $nomManifeste = 'ferrocord-manifeste.json'
    $cheminExe = Join-Path $dist $nomExe
    $cheminManifeste = Join-Path $dist $nomManifeste
    $cheminNotes = Join-Path $dist 'NOTES.md'
    $cheminSommes = Join-Path $dist 'SHA256SUMS'
    Copy-Item -LiteralPath $Exe -Destination $cheminExe -Force

    # --- Notes de version : git log depuis la dernière étiquette ---------------
    $derniere = & git tag --list 'v*' --sort=-v:refname --merged HEAD | Select-Object -First 1
    if (-not $derniere) { $derniere = '' }
    $plage = if ($derniere) { "$derniere..HEAD" } else { 'HEAD' }
    # Première version (aucune étiquette) : les derniers changements seulement.
    $lignes = if ($derniere) { @(& git -c i18n.logOutputEncoding=utf-8 log --no-merges --pretty=format:'- %s' $plage) } else { @(& git -c i18n.logOutputEncoding=utf-8 log --no-merges --pretty=format:'- %s' -n 30 $plage) }
    if (-not $lignes) { $lignes = @('- Corrections.') }
    $titre = if ($derniere) { "Ferrocord $version (depuis $derniere)" } else { "Ferrocord $version" }
    if ($Notes) {
        if (-not (Test-Path -LiteralPath $Notes -PathType Leaf)) { Echec "Fichier de notes introuvable : $Notes" }
        # Rédigées : reprises telles quelles ; le manifeste les reçoit sans leur titre.
        $lignes = @([IO.File]::ReadAllLines((Resolve-Path -LiteralPath $Notes).Path, [Text.Encoding]::UTF8) | ForEach-Object { $_.TrimEnd() })
        [IO.File]::WriteAllText($cheminNotes, ($lignes -join "`n").Trim() + "`n", $sansBom)
        $lignes = @($lignes | Where-Object { $_ -notmatch '^# ' })
        $court = (($lignes -join "`n") -replace '(?m)^## ', '').Trim()
    } else {
        [IO.File]::WriteAllText($cheminNotes, "# $titre`n`n" + ($lignes -join "`n") + "`n", $sansBom)
        # Dans le manifeste (affiché dans Paramètres > Ferrocord) : les premières lignes seulement.
        $court = ($lignes | Select-Object -First 12) -join "`n"
    }
    $court = Couper-Notes $court 1500
    $notesCourtes = Join-Path $dist 'notes-manifeste.tmp'
    [IO.File]::WriteAllText($notesCourtes, $court, $sansBom)

    # --- Historique des notes : les versions que l'utilisateur a pu sauter ----------
    # Du plus récent au plus ancien, 20 entrées de 1 500 caractères au plus. Source : le manifeste
    # de la version précédente s'il est sur le disque (ses notes, puis son historique), sinon les
    # étiquettes git (12 lignes au plus par version).
    $historique = New-Object System.Collections.ArrayList
    $precedente = if ($derniere) { $derniere.TrimStart('v') } else { '' }
    $manifestePrecedent = if ($precedente) { Join-Path (Split-Path -Parent $dist) "$precedente\ferrocord-manifeste.json" } else { '' }
    $lu = $false
    if ($manifestePrecedent -and (Test-Path -LiteralPath $manifestePrecedent -PathType Leaf)) {
        try {
            $enveloppe = [IO.File]::ReadAllText($manifestePrecedent, [Text.Encoding]::UTF8) | ConvertFrom-Json
            $avant = $enveloppe.manifeste | ConvertFrom-Json
            [void]$historique.Add(@{ version = [string]$avant.version; notes = [string]$avant.notes })
            foreach ($e in @($avant.historique)) {
                if ($e -and $e.version) { [void]$historique.Add(@{ version = [string]$e.version; notes = [string]$e.notes }) }
            }
            $lu = $true
        } catch { $historique.Clear(); $lu = $false }
    }
    if (-not $lu) {
        $etiquettes = @(& git tag --list 'v*' --sort=-v:refname --merged HEAD | Select-Object -First 21)
        for ($i = 0; $i -lt $etiquettes.Count; $i++) {
            $fin = $etiquettes[$i]
            $plageEtiquette = if ($i + 1 -lt $etiquettes.Count) { "$($etiquettes[$i + 1])..$fin" } else { $fin }
            $texte = (@(& git -c i18n.logOutputEncoding=utf-8 log --no-merges --pretty=format:'- %s' $plageEtiquette | Select-Object -First 12) -join "`n")
            [void]$historique.Add(@{ version = $fin.TrimStart('v'); notes = $texte })
        }
    }
    # Au plus 20 entrées, et 40 000 octets de notes en tout : les plus anciennes sont retirées d'abord
    # (le signataire refuse un manifeste de plus de 60 Kio, ce qui ferait échouer la publication tard).
    $historiqueFinal = New-Object System.Collections.ArrayList
    $octets = 0
    foreach ($e in @($historique | Select-Object -First 20)) {
        $n = Couper-Notes ([string]$e.notes) 1500
        $octets += [Text.Encoding]::UTF8.GetByteCount($n)
        if ($octets -gt 40000) { break }
        [void]$historiqueFinal.Add(@{ version = $e.version; notes = $n })
    }
    $cheminHistorique = Join-Path $dist 'historique-manifeste.tmp'
    [IO.File]::WriteAllText($cheminHistorique, (ConvertTo-Json -InputObject @($historiqueFinal) -Depth 4), $sansBom)

    # --- Manifeste signé ---------------------------------------------------------
    $url = "https://github.com/$Depot/releases/download/$etiquette/$nomExe"
    # Exécutable compressé (deflate brut, niveau 9) écrit par l'outil de signature,
    # nommé dans le manifeste ; l'exécutable brut reste publié pour les anciennes versions.
    $nomDeflate = "$nomExe.deflate"
    $cheminDeflate = Join-Path $dist $nomDeflate
    $urlDeflate = "https://github.com/$Depot/releases/download/$etiquette/$nomDeflate"
    try {
        Signer signe --privee $ClePrivee --exe $cheminExe --version $version --url $url --url-deflate $urlDeflate --sortie-deflate $cheminDeflate --notes-fichier $notesCourtes --historique-fichier $cheminHistorique --sortie $cheminManifeste | Out-Null
    } finally {
        Remove-Item -LiteralPath $notesCourtes, $cheminHistorique -ErrorAction SilentlyContinue
    }

    # --- SHA256SUMS (format de sha256sum : empreinte, deux espaces, nom) --------
    if (-not (Test-Path -LiteralPath $cheminDeflate -PathType Leaf)) { Echec "l'exécutable compressé n'a pas été écrit : $cheminDeflate" }
    $sommes = foreach ($f in @($cheminExe, $cheminDeflate, $cheminManifeste)) {
        '{0}  {1}' -f (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLower(), (Split-Path -Leaf $f)
    }
    [IO.File]::WriteAllText($cheminSommes, ($sommes -join "`n") + "`n", $sansBom)

    # --- Bilan, et la commande à lancer soi-même ---------------------------------
    $taille = [Math]::Round((Get-Item -LiteralPath $cheminExe).Length / 1MB, 1)
    Write-Host ''
    Write-Host "Ferrocord $version est prêt dans $dist" -ForegroundColor Green
    $tailleDeflate = [Math]::Round((Get-Item -LiteralPath $cheminDeflate).Length / 1MB, 1)
    Write-Host "  $nomExe  ($taille Mo)"
    Write-Host "  $nomDeflate  ($tailleDeflate Mo : ce que téléchargent les mises à jour)"
    Write-Host "  $nomManifeste  (signé ; clé publique $($publique.Substring(0, 16))…)"
    Write-Host '  SHA256SUMS'
    Write-Host '  NOTES.md  (relisez-les : elles seront publiques)'
    Write-Host ''
    Write-Host 'Rien n''a été envoyé. Pour publier (dépôt PUBLIC, version ni brouillon ni préversion) :' -ForegroundColor Cyan
    Write-Host ''
    Write-Host "  git push origin HEAD"
    Write-Host "  gh release create $etiquette --repo $Depot --target $commit --title `"Ferrocord $version`" --notes-file `"$cheminNotes`" `"$cheminExe`" `"$cheminDeflate`" `"$cheminManifeste`" `"$cheminSommes`""
    Write-Host ''
    Write-Host "Les installations verront la version à : https://github.com/$Depot/releases/latest/download/$nomManifeste"
} finally {
    Pop-Location
}
