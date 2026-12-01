# Reçu d'essais : la preuve que clippy et la suite complète sont verts pour un
# contenu précis du dépôt. À inclure par `. tools\recu.ps1` (essais.ps1 l'écrit,
# publier.ps1 l'exige).
#
# Le reçu nomme l'ARBRE git du contenu essayé (fichiers suivis et nouveaux,
# hors .gitignore), pas un commit. Le même contenu une fois commité, fusionné
# en un seul commit ou rebasé garde le même arbre : le reçu reste valable.
# Une ligne changée, dans les sources comme dans un essai, donne un autre
# arbre : le reçu ne vaut plus, et il faut une nouvelle suite complète.
#
# Pourquoi : sept versions sont parties juste après une suite rouge, sur la
# seule déclaration « les essais viennent de passer » (audit 0.1.53).

# Arbre git du contenu actuel de `racine`, sans toucher à l'index ni rien
# commiter : un index temporaire reçoit tout ce que `git add -A` prendrait.
function EmpreinteArbre([string]$racine) {
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('ferrocord-index-' + [Guid]::NewGuid().ToString('N'))
    $avant = $env:GIT_INDEX_FILE
    try {
        # L'index réel comme point de départ : ses dates évitent de relire chaque fichier.
        # (Pas de `Select-Object -First 1` derrière git : il arrête la commande
        # en route, et son code de retour devient -1.)
        $reel = @(& git -C $racine rev-parse --git-path index)[0]
        if ($LASTEXITCODE -ne 0 -or -not $reel) { throw "ce dossier n'est pas un dépôt git : $racine" }
        if (-not [IO.Path]::IsPathRooted($reel)) { $reel = Join-Path $racine $reel }
        $env:GIT_INDEX_FILE = $temp
        # Dépôt encore sans index (rien n'y a jamais été ajouté) : `git add` en
        # crée un, et relit alors chaque fichier.
        if (Test-Path -LiteralPath $reel -PathType Leaf) {
            Copy-Item -LiteralPath $reel -Destination $temp -Force
        }
        # Sans l'avertissement de fins de ligne, qui irait sur la sortie d'erreur.
        & git -C $racine -c core.safecrlf=false add -A . | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'git add (index temporaire) a échoué.' }
        $arbre = @(& git -C $racine write-tree)[0]
        if ($LASTEXITCODE -ne 0 -or $arbre -notmatch '^[0-9a-f]{40,64}$') { throw 'git write-tree a échoué.' }
        return $arbre.Trim()
    } finally {
        $env:GIT_INDEX_FILE = $avant
        Remove-Item -LiteralPath $temp -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath "$temp.lock" -ErrorAction SilentlyContinue
    }
}

# Fichier du reçu (dans target\, ignoré par git).
function CheminRecu([string]$racine) {
    return (Join-Path $racine 'target\essais-recu.json')
}

# Écrit le reçu d'une passe verte pour l'arbre `arbre`.
function EcrireRecu([string]$racine, [string]$arbre, [int]$fils, [int]$secondes) {
    $recu = [ordered]@{
        arbre    = $arbre
        date     = (Get-Date).ToString('yyyy-MM-ddTHH:mm:sszzz')
        fils     = $fils
        secondes = $secondes
    }
    $chemin = CheminRecu $racine
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $chemin) | Out-Null
    [IO.File]::WriteAllText($chemin, ($recu | ConvertTo-Json), (New-Object Text.UTF8Encoding $false))
}

# Le reçu, s'il existe et vaut pour l'arbre `arbre` ; sinon rien.
function RecuPour([string]$racine, [string]$arbre) {
    $chemin = CheminRecu $racine
    if (-not (Test-Path -LiteralPath $chemin -PathType Leaf)) { return $null }
    try {
        $recu = [IO.File]::ReadAllText($chemin, [Text.Encoding]::UTF8) | ConvertFrom-Json
    } catch {
        return $null
    }
    if ($recu -and $recu.arbre -and $recu.arbre -eq $arbre) { return $recu }
    return $null
}

# Rend la main quand clippy et la suite complète sont verts pour le contenu
# actuel : reçu valable, ou essais lancés ici même. Sinon, erreur.
function ExigerEssais([string]$racine) {
    $arbre = EmpreinteArbre $racine
    $court = $arbre.Substring(0, 12)
    $recu = RecuPour $racine $arbre
    if ($recu) {
        Write-Host "Clippy et essais déjà verts pour ce contenu (reçu du $($recu.date), arbre $court)."
        return
    }
    Write-Host "Aucun reçu d'essais pour ce contenu (arbre $court) : clippy et suite complète d'abord."
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'essais.ps1')
    if ($LASTEXITCODE -ne 0) { throw "clippy signale des défauts ou des essais échouent : rien n'est publié." }
    if (-not (RecuPour $racine (EmpreinteArbre $racine))) { throw "les essais n'ont pas laissé de reçu pour ce contenu : rien n'est publié." }
}
