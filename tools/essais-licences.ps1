# Essais de `tools\licences.ps1 -Verifier` sur de faux `cargo metadata` : une
# licence refusée arrête le script, une exception MPL-2.0 est épinglée à la
# version exacte, et la liste vient bien de deny.toml. Rien n'est écrit dans
# le dépôt ni envoyé.
#
#   powershell -ExecutionPolicy Bypass -File tools\essais-licences.ps1

$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'licences.ps1'
$racine = Split-Path -Parent $PSScriptRoot
$dossier = Join-Path ([IO.Path]::GetTempPath()) "ferrocord-essais-licences-$PID"
New-Item -ItemType Directory -Force -Path $dossier | Out-Null
$echecs = 0

function Paquet([string]$nom, [string]$version, $licence) {
    $dir = Join-Path $dossier "$nom-$version"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    [ordered]@{ id = "reg+$nom@$version"; name = $nom; version = $version; license = $licence; authors = @('essai'); manifest_path = (Join-Path $dir 'Cargo.toml') }
}

# Faux `cargo metadata` : la racine dépend normalement de chaque paquet.
function Metadonnees($paquets) {
    $racinePaquet = Paquet 'racine' '1.0.0' 'MIT'
    $noeuds = @([ordered]@{ id = $racinePaquet.id; deps = @($paquets | ForEach-Object { [ordered]@{ pkg = $_.id; dep_kinds = @(@{ kind = $null }) } }) })
    foreach ($p in $paquets) { $noeuds += [ordered]@{ id = $p.id; deps = @() } }
    $doc = [ordered]@{ packages = @($racinePaquet) + @($paquets); resolve = [ordered]@{ root = $racinePaquet.id; nodes = $noeuds } }
    $chemin = Join-Path $dossier ("meta-" + [guid]::NewGuid().ToString('N') + '.json')
    [IO.File]::WriteAllText($chemin, ($doc | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding $false))
    return $chemin
}

# Lance le script ; rend le code de sortie (0 : accepté) et son texte.
function Verifier($paquets, [string]$deny) {
    $meta = Metadonnees $paquets
    $ErrorActionPreference = 'Continue'
    $sortie = & powershell -NoProfile -ExecutionPolicy Bypass -File $script -Verifier -MetaJson $meta -Deny $deny 2>&1 | Out-String
    return @{ code = $LASTEXITCODE; texte = $sortie }
}

function Attendre([string]$nom, [bool]$condition, [string]$detail) {
    if ($condition) { Write-Host "  ok   $nom" }
    else { Write-Host "  ECHEC $nom`n$detail" -ForegroundColor Red; $script:echecs++ }
}

$deny = Join-Path $racine 'deny.toml'
try {
    $r = Verifier @((Paquet 'sage' '1.0.0' 'MIT OR Apache-2.0'), (Paquet 'double' '2.0.0' '(MIT AND Zlib) OR GPL-3.0-only')) $deny
    Attendre 'licences permises : accepté' ($r.code -eq 0) $r.texte

    $r = Verifier @((Paquet 'sage' '1.0.0' 'MIT'), (Paquet 'copyleft' '1.0.0' 'GPL-3.0-only')) $deny
    Attendre 'paquet sous GPL-3.0 : arrêt' ($r.code -ne 0 -and $r.texte -match 'copyleft') $r.texte

    $r = Verifier @((Paquet 'et' '1.0.0' 'MIT AND GPL-3.0-only')) $deny
    Attendre 'AND avec une licence refusée : arrêt' ($r.code -ne 0) $r.texte

    $r = Verifier @((Paquet 'sans' '1.0.0' $null)) $deny
    Attendre 'paquet sans licence : arrêt' ($r.code -ne 0 -and $r.texte -match 'sans') $r.texte

    # MPL-2.0 : accepté à la version épinglée de deny.toml, refusé à une autre.
    $r = Verifier @((Paquet 'symphonia' '0.5.5' 'MPL-2.0')) $deny
    Attendre 'MPL-2.0 à la version épinglée : accepté' ($r.code -eq 0) $r.texte
    $r = Verifier @((Paquet 'symphonia' '0.5.6' 'MPL-2.0')) $deny
    Attendre 'MPL-2.0 d''une autre version : arrêt' ($r.code -ne 0 -and $r.texte -match 'symphonia') $r.texte
    $r = Verifier @((Paquet 'inconnue' '1.0.0' 'MPL-2.0')) $deny
    Attendre 'MPL-2.0 d''une crate sans exception : arrêt' ($r.code -ne 0) $r.texte

    # La liste est lue dans deny.toml : y ajouter une licence la fait accepter.
    $copie = Join-Path $dossier 'deny.toml'
    $texte = [IO.File]::ReadAllText($deny)
    [IO.File]::WriteAllText($copie, $texte)
    $r = Verifier @((Paquet 'rare' '1.0.0' 'EUPL-1.2')) $copie
    Attendre 'licence absente de deny.toml : arrêt' ($r.code -ne 0) $r.texte
    [IO.File]::WriteAllText($copie, $texte.Replace('"Zlib",', '"Zlib",' + "`n" + '    "EUPL-1.2",'))
    $r = Verifier @((Paquet 'rare' '1.0.0' 'EUPL-1.2')) $copie
    Attendre 'licence ajoutée à deny.toml : acceptée' ($r.code -eq 0) $r.texte
} finally {
    Remove-Item -LiteralPath $dossier -Recurse -Force -ErrorAction SilentlyContinue
}
if ($echecs -gt 0) { Write-Host "$echecs essai(s) en échec." -ForegroundColor Red; exit 1 }
Write-Host 'Essais des licences : tous verts.' -ForegroundColor Green
