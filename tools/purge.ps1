# Purge des caches de compilation de Cargo (target\).
#
#   powershell -ExecutionPolicy Bypass -File tools\purge.ps1 [-Garder 6] [-Simuler]
#
# Cargo ne supprime jamais rien. Chaque changement de version (ou d'options)
# donne à tout ce qui est compilé ici une nouvelle empreinte, donc de nouveaux
# fichiers, et ceux d'avant restent : en cinquante-cinq versions, target\
# pesait 670 Go, dont 373 Go de compilation incrémentale et 197 Go d'anciens
# exécutables d'essais.
#
# Dans chaque dossier de compilation sous target\ (target\debug,
# target\tests\debug, target\clippy\debug…), pour chaque crate du dépôt
# (celles que Cargo compile de façon incrémentale) :
#   - incremental\<crate>-<empreinte> : les -Garder plus récents restent ;
#   - deps\ et examples\ : les fichiers d'une même unité
#     (<crate>-<empreinte>.exe, .pdb, .d, lib<crate>-<empreinte>.rlib…)
#     restent pour les -Garder unités les plus récentes.
# Les dépendances extérieures ne sont jamais touchées : elles ne changent pas
# d'empreinte à chaque version. Tout ce qui est supprimé se recompile seul.
#
# -Garder vaut 6 : une crate a au plus quatre unités vivantes à la fois
# (bibliothèque, exécutable, et leurs variantes d'essai). En garder moins
# ferait recompiler à chaque passe ce que la purge vient d'enlever.
#
# Un dossier où une compilation est en cours (verrou de Cargo pris) est
# laissé ; un fichier ouvert (exécutable lancé) aussi. `tools\essais.ps1`
# lance cette purge avant chaque passe.
param(
    [int]$Garder = 6,
    # Montre ce qui serait supprimé, sans rien supprimer. Mesure les tailles
    # (plus long) nom par nom : un fichier à plusieurs liens matériels compte
    # à chaque nom, le total est donc un plafond. Sans -Simuler, le chiffre
    # annoncé est l'espace réellement libéré sur le disque.
    [switch]$Simuler,
    # Ne dit rien quand il n'y a rien à purger.
    [switch]$Bref,
    # Dossier à purger ; par défaut target\ du dépôt.
    [string]$Cible = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if (-not $Cible) { $Cible = Join-Path (Split-Path -Parent $PSScriptRoot) 'target' }
if ($Garder -lt 4) { throw "-Garder doit valoir 4 au moins : une crate a jusqu'à quatre unités vivantes." }
if (-not [IO.Directory]::Exists($Cible)) {
    if (-not $Bref) { Write-Host "Rien à purger : $Cible n'existe pas." }
    return
}
$Cible = (Resolve-Path -LiteralPath $Cible).Path.TrimEnd('\')

# Dossiers de profil (debug, release) : ceux qui ont un .fingerprint, jusqu'à
# trois niveaux sous la cible (target\tests\<triplet>\debug). Les liens ne
# sont pas suivis.
function Profils([string]$dossier, [int]$niveau) {
    foreach ($d in [IO.Directory]::GetDirectories($dossier)) {
        if (([IO.File]::GetAttributes($d) -band [IO.FileAttributes]::ReparsePoint) -ne 0) { continue }
        if ([IO.Directory]::Exists((Join-Path $d '.fingerprint'))) { $d }
        elseif ($niveau -lt 3) { Profils $d ($niveau + 1) }
    }
}

# Prend les verrous de Cargo d'un dossier de profil. `$null` : une compilation
# y est en cours. Tant qu'ils sont tenus, un Cargo lancé entre-temps attend.
function Verrous([string]$profil) {
    $pris = New-Object System.Collections.Generic.List[IO.FileStream]
    foreach ($nom in '.cargo-lock', '.cargo-build-lock', '.cargo-artifact-lock') {
        $f = Join-Path $profil $nom
        if (-not [IO.File]::Exists($f)) { continue }
        $flux = $null
        try {
            $flux = [IO.File]::Open($f, 'Open', 'ReadWrite', 'ReadWrite')
            $flux.Lock(0, 1)
            $pris.Add($flux)
        } catch {
            if ($flux) { $flux.Dispose() }
            foreach ($p in $pris) { $p.Dispose() }
            return $null
        }
    }
    return [pscustomobject]@{ Flux = $pris }
}

function Taille([string]$dossier) {
    $octets = [long]0
    try {
        foreach ($f in (New-Object IO.DirectoryInfo $dossier).EnumerateFiles('*', 'AllDirectories')) { $octets += $f.Length }
    } catch { }
    return $octets
}

# Les plus anciens d'une liste d'objets datés, au-delà des $Garder plus récents.
function Perimes($liste) {
    return @($liste | Sort-Object -Property Date -Descending | Select-Object -Skip $Garder)
}

$profils = @(Profils $Cible 1)

# Crates du dépôt : celles qui ont un dossier de compilation incrémentale.
$noms = @{}
foreach ($p in $profils) {
    $inc = Join-Path $p 'incremental'
    if (-not [IO.Directory]::Exists($inc)) { continue }
    foreach ($d in [IO.Directory]::GetDirectories($inc)) {
        if ([IO.Path]::GetFileName($d) -cmatch '^(?<nom>.+)-[0-9a-z]+$') { $noms[$Matches.nom] = $true }
    }
}
if ($noms.Count -eq 0) {
    if (-not $Bref) { Write-Host "Rien à purger dans $Cible." }
    return
}
$motif = '^(?:lib)?(?<nom>' + (@($noms.Keys | ForEach-Object { [regex]::Escape($_) }) -join '|') + ')-(?<empreinte>[0-9a-f]{16})\.'

$racineDisque = [IO.Path]::GetPathRoot($Cible)
$libreAvant = (New-Object IO.DriveInfo $racineDisque).AvailableFreeSpace
$dossiers = 0
$fichiers = 0
$octets = [long]0
$rates = 0
$occupes = @()
$lignes = @()

foreach ($p in $profils) {
    $verrous = Verrous $p
    if ($null -eq $verrous) {
        $occupes += $p
        continue
    }
    try {
        $dProfil = 0
        $fProfil = 0

        # Compilation incrémentale : un dossier par crate et par empreinte.
        $inc = Join-Path $p 'incremental'
        if ([IO.Directory]::Exists($inc)) {
            $groupes = @{}
            foreach ($d in [IO.Directory]::GetDirectories($inc)) {
                if ([IO.Path]::GetFileName($d) -cnotmatch '^(?<nom>.+)-[0-9a-z]+$') { continue }
                $nom = $Matches.nom
                if (-not $groupes.ContainsKey($nom)) { $groupes[$nom] = New-Object System.Collections.Generic.List[object] }
                $groupes[$nom].Add([pscustomobject]@{ Chemin = $d; Date = [IO.Directory]::GetLastWriteTimeUtc($d) })
            }
            foreach ($g in $groupes.Values) {
                foreach ($vieux in (Perimes $g)) {
                    # Garde-fou : rien hors de <cible>\…\incremental\.
                    if (-not $vieux.Chemin.StartsWith($inc + '\', [StringComparison]::OrdinalIgnoreCase)) { continue }
                    if ($Simuler) {
                        $octets += Taille $vieux.Chemin
                        $dProfil++
                        continue
                    }
                    try {
                        [IO.Directory]::Delete($vieux.Chemin, $true)
                        $dProfil++
                    } catch { $rates++ }
                }
            }
        }

        # Unités compilées : tous les fichiers d'une même empreinte vont ensemble.
        foreach ($sous in 'deps', 'examples') {
            $dir = Join-Path $p $sous
            if (-not [IO.Directory]::Exists($dir)) { continue }
            $unites = @{}
            foreach ($f in (New-Object IO.DirectoryInfo $dir).GetFiles()) {
                if ($f.Name -cnotmatch $motif) { continue }
                $cle = $Matches.nom + '|' + $Matches.empreinte
                if (-not $unites.ContainsKey($cle)) {
                    $unites[$cle] = [pscustomobject]@{ Nom = $Matches.nom; Date = [DateTime]::MinValue; Fichiers = New-Object System.Collections.Generic.List[IO.FileInfo] }
                }
                $u = $unites[$cle]
                $u.Fichiers.Add($f)
                if ($f.LastWriteTimeUtc -gt $u.Date) { $u.Date = $f.LastWriteTimeUtc }
            }
            foreach ($g in ($unites.Values | Group-Object -Property Nom)) {
                foreach ($vieille in (Perimes $g.Group)) {
                    foreach ($f in $vieille.Fichiers) {
                        if ($Simuler) {
                            $octets += $f.Length
                            $fProfil++
                            continue
                        }
                        try {
                            [IO.File]::Delete($f.FullName)
                            $fProfil++
                        } catch { $rates++ }
                    }
                }
            }
        }

        $dossiers += $dProfil
        $fichiers += $fProfil
        if ($dProfil + $fProfil -gt 0) {
            $lignes += "  $($p.Substring($Cible.Length + 1)) : $dProfil dossiers de compilation incrémentale, $fProfil fichiers d'anciennes unités"
        }
    } finally {
        foreach ($flux in $verrous.Flux) { $flux.Dispose() }
    }
}

if (-not $Simuler) {
    $octets = [Math]::Max([long]0, (New-Object IO.DriveInfo $racineDisque).AvailableFreeSpace - $libreAvant)
}
$go = [Math]::Round($octets / 1GB, 1)

if ($dossiers + $fichiers -eq 0 -and $occupes.Count -eq 0 -and $rates -eq 0) {
    if (-not $Bref) { Write-Host "Rien à purger dans $Cible (les $Garder unités les plus récentes de chaque crate sont gardées)." }
    return
}
if ($Simuler) {
    Write-Host "Purge des caches de compilation, à blanc : $dossiers dossiers et $fichiers fichiers seraient supprimés, $go Go."
} else {
    Write-Host "Purge des caches de compilation : $dossiers dossiers et $fichiers fichiers supprimés, $go Go libérés."
}
if (-not $Bref) { $lignes | ForEach-Object { Write-Host $_ } }
foreach ($o in $occupes) { Write-Host "  $($o.Substring($Cible.Length + 1)) : laissé, une compilation y est en cours." }
if ($rates -gt 0) { Write-Host "  $rates éléments n'ont pas pu être supprimés (fichiers ouverts) : ils le seront à la prochaine purge." }
