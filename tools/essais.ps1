# Vérification complète avant une publication : clippy (avertissements
# refusés), puis toute la suite d'essais. Quand tout est vert, écrit un reçu
# (target\essais-recu.json) qui nomme le contenu essayé ; `tools\publier.ps1`
# ne saute clippy et les essais que sur ce reçu (voir tools\recu.ps1).
#
#   powershell -ExecutionPolicy Bypass -File tools\essais.ps1
#
# À lancer sur le contenu final, version de Cargo.toml comprise : une ligne
# changée ensuite, même dans un essai, périme le reçu. Ne rien modifier dans
# le dépôt pendant la passe : elle le constate, et n'écrit alors pas de reçu.
#
# Durée : 2 minutes de clippy, 5 minutes d'essais environ (compilation à part).
#
# La passe commence par retirer les caches de compilation périmés
# (tools\purge.ps1) : Cargo ne supprime jamais rien, et target\ avait atteint
# 670 Go en cinquante-cinq versions.
param(
    # Essais menés de front. Par défaut 10 au plus : au-delà, sur une machine
    # chargée (jeu, OBS, autre compilation), les essais chronométrés et ceux
    # qui ouvrent un encodeur matériel décrochent sans défaut dans le code.
    [int]$Fils = 0
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$racine = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'recu.ps1')

function Echec([string]$message) {
    Write-Host "ERREUR : $message" -ForegroundColor Red
    exit 1
}

if ($Fils -le 0) { $Fils = [Math]::Min(10, [Environment]::ProcessorCount) }

Push-Location $racine
$cibleAvant = $env:CARGO_TARGET_DIR
try {
    # Un reçu d'avant ne survit pas à une passe qui échoue.
    Remove-Item -LiteralPath (CheminRecu $racine) -ErrorAction SilentlyContinue
    # Caches de compilation périmés : ils partent avant de compiler. Une purge
    # qui échoue n'empêche pas la passe (elle ne touche que target\).
    try {
        & (Join-Path $PSScriptRoot 'purge.ps1') -Bref
    } catch {
        Write-Host "Purge des caches de compilation impossible : $($_.Exception.Message)" -ForegroundColor Yellow
    }
    $arbre = EmpreinteArbre $racine
    $debut = Get-Date
    Write-Host "Contenu essayé : arbre $($arbre.Substring(0, 12))."

    Write-Host 'Clippy (avertissements refusés)…'
    $env:CARGO_TARGET_DIR = Join-Path $racine 'target\clippy'
    & cargo clippy --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { Echec 'clippy signale des défauts : pas de reçu.' }

    Write-Host "Essais ($Fils de front)…"
    $env:CARGO_TARGET_DIR = Join-Path $racine 'target\tests'
    & cargo test --locked --no-fail-fast -- "--test-threads=$Fils"
    if ($LASTEXITCODE -ne 0) { Echec 'des essais échouent : pas de reçu.' }

    Write-Host 'Essais de la vérification des licences…'
    & (Join-Path $PSScriptRoot 'essais-licences.ps1')
    if ($LASTEXITCODE -ne 0) { Echec 'les essais de licences échouent : pas de reçu.' }

    if ((EmpreinteArbre $racine) -ne $arbre) {
        Echec 'le contenu du dépôt a changé pendant la passe : pas de reçu. Relancez sans rien modifier.'
    }
    $secondes = [int]((Get-Date) - $debut).TotalSeconds
    EcrireRecu $racine $arbre $Fils $secondes
    Write-Host ''
    Write-Host "Clippy et essais verts en $secondes s. Reçu écrit : $(CheminRecu $racine)" -ForegroundColor Green
} catch {
    # Git absent, dossier qui n'est pas un dépôt, reçu impossible à écrire.
    Echec "$($_.Exception.Message) Pas de reçu."
} finally {
    $env:CARGO_TARGET_DIR = $cibleAvant
    Pop-Location
}
