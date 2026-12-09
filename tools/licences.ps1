# Textes complets des licences des dépendances de Ferrocord, pour
# Paramètres > À propos. Sans dépendance : `cargo metadata`, puis les fichiers
# de licence de chaque paquet (LICENSE*, COPYING*, NOTICE*…), plus ceux des
# bibliothèques C compilées dans l'exécutable (libopus, OpenH264, aws-lc).
# Les polices embarquées (assets\fonts) y sont ajoutées avec leur licence.
# Seules les dépendances normales pour Windows comptent (ni tests, ni outils
# de compilation : ils ne sont pas dans l'exécutable).
#
# Résultat : src/install/licences.json.gz (JSON compressé, textes identiques
# partagés). À relancer après tout changement de Cargo.lock :
#
#   powershell -ExecutionPolicy Bypass -File tools\licences.ps1
#
# Avec -Verifier, rien n'est écrit : le script refuse (code de sortie non nul)
# toute licence hors de la liste blanche de deny.toml (lue dans ce fichier, une
# seule liste à tenir), tout paquet sans licence, et toute licence d'un élément
# qui n'est pas une crate (polices embarquées, bibliothèques C liées) hors de
# la liste propre au script. Il couvre ce que `cargo deny` ne voit pas ;
# tools\publier.ps1 le lance toujours, avec ou sans `cargo deny`.
#
#   powershell -ExecutionPolicy Bypass -File tools\licences.ps1 -Verifier
param(
    [switch]$Verifier,
    # Essais seulement : sortie de `cargo metadata` déjà faite (fichier JSON), et deny.toml à lire.
    [string]$MetaJson = '',
    [string]$Deny = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'src\install\licences.json.gz'
if (-not $Deny) { $Deny = Join-Path $root 'deny.toml' }

# Licences acceptées pour ce qui n'est pas une crate : polices (OFL-1.1),
# bibliothèques C liées (opus : BSD-3-Clause, OpenH264 : BSD-2-Clause) et
# bibliothèques d'ANGLE. Les crates, elles, suivent deny.toml.
$horsCrates = @('OFL-1.1', 'BSD-2-Clause', 'BSD-3-Clause', 'MIT', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'Zlib')
# Licence de la bibliothèque C que porte chaque crate *-sys.
$bibliothequesC = @{ 'opusic-sys' = 'BSD-3-Clause'; 'openh264-sys2' = 'BSD-2-Clause' }

# Liste blanche et exceptions de deny.toml (lecture simple, ligne à ligne :
# `allow` de [licenses] et blocs [[licenses.exceptions]] avec name, version
# et allow sur une ligne).
function Read-Deny([string]$path) {
    $allow = New-Object System.Collections.Generic.List[string]
    $exceptions = New-Object System.Collections.Generic.List[object]
    $section = ''
    $current = $null
    $inAllow = $false
    foreach ($raw in [IO.File]::ReadAllLines($path, [Text.Encoding]::UTF8)) {
        $line = ($raw -replace '#.*$', '').Trim()
        if (-not $line) { continue }
        if ($line -match '^\[\[(.+)\]\]$') {
            $section = $Matches[1]
            $inAllow = $false
            if ($section -eq 'licenses.exceptions') {
                $current = @{ name = ''; version = ''; allow = @() }
                $exceptions.Add($current)
            }
            continue
        }
        if ($line -match '^\[(.+)\]$') { $section = $Matches[1]; $inAllow = $false; continue }
        if ($section -eq 'licenses' -and ($inAllow -or $line -match '^allow\s*=')) {
            $inAllow = $true
            foreach ($m in [regex]::Matches($line, '"([^"]+)"')) { $allow.Add($m.Groups[1].Value) }
            if ($line -match '\]') { $inAllow = $false }
            continue
        }
        if ($section -eq 'licenses.exceptions' -and $current) {
            if ($line -match '^name\s*=\s*"([^"]+)"') { $current.name = $Matches[1] }
            elseif ($line -match '^version\s*=\s*"([^"]+)"') { $current.version = $Matches[1] }
            elseif ($line -match '^allow\s*=') { $current.allow = @([regex]::Matches($line, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value }) }
        }
    }
    if ($allow.Count -eq 0) { throw "aucune licence acceptée lue dans $path" }
    return @{ allow = $allow.ToArray(); exceptions = $exceptions.ToArray() }
}

# Expression SPDX (OR, AND, WITH, parenthèses ; « / » vaut OR) : vraie si une
# façon de la satisfaire n'emploie que des licences de $ok.
$script:tk = @()
$script:ti = 0
function Parse-Atom($ok) {
    $t = $script:tk[$script:ti]
    $script:ti++
    if ($t -eq '(') {
        $r = Parse-Or $ok
        $script:ti++
        return $r
    }
    $id = $t.TrimEnd('+')
    if ($script:ti -lt $script:tk.Count -and $script:tk[$script:ti] -eq 'WITH') {
        $id = "$id WITH $($script:tk[$script:ti + 1])"
        $script:ti += 2
    }
    return [bool]($ok -contains $id)
}
function Parse-And($ok) {
    $r = Parse-Atom $ok
    while ($script:ti -lt $script:tk.Count -and $script:tk[$script:ti] -eq 'AND') {
        $script:ti++
        $b = Parse-Atom $ok
        $r = $r -and $b
    }
    return $r
}
function Parse-Or($ok) {
    $r = Parse-And $ok
    while ($script:ti -lt $script:tk.Count -and $script:tk[$script:ti] -eq 'OR') {
        $script:ti++
        $b = Parse-And $ok
        $r = $r -or $b
    }
    return $r
}
function Test-Licence([string]$expr, $ok) {
    $script:tk = @([regex]::Matches(($expr -replace '/', ' OR '), '\(|\)|[^\s()]+') | ForEach-Object { $_.Value })
    $script:ti = 0
    if ($script:tk.Count -eq 0) { return $false }
    return [bool](Parse-Or $ok)
}

# Refus des crates : licence hors liste (exceptions épinglées à la version
# exacte comprises) ou absente. Rend les lignes de refus.
function Test-Crates($packages, $rules) {
    $refus = @()
    foreach ($p in $packages) {
        $ok = @($rules.allow)
        foreach ($e in $rules.exceptions) {
            if ($e.name -ne $p.name) { continue }
            if ($e.version -and $e.version.TrimStart('=') -ne $p.version) { continue }
            $ok += $e.allow
        }
        $license = [string]$p.license
        if (-not $license.Trim()) { $refus += "$($p.name) $($p.version) : aucune licence déclarée"; continue }
        if (-not (Test-Licence $license $ok)) { $refus += "$($p.name) $($p.version) : licence « $license » hors de la liste de deny.toml (exception épinglée à la version exacte ?)" }
    }
    return $refus
}

Push-Location $root
try {
    if ($MetaJson) {
        $json = Get-Content -LiteralPath $MetaJson -Raw -Encoding UTF8
    } else {
        $json = cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
        if ($LASTEXITCODE -ne 0) { throw 'cargo metadata a échoué' }
    }
} finally {
    Pop-Location
}
$meta = ($json -join "`n") | ConvertFrom-Json

$byId = @{}
foreach ($p in $meta.packages) { $byId[$p.id] = $p }
$nodes = @{}
foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }

# Parcours depuis Ferrocord, par les dépendances normales seulement.
$seen = @{}
$queue = New-Object System.Collections.Queue
$queue.Enqueue($meta.resolve.root)
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    if ($seen.ContainsKey($id)) { continue }
    $seen[$id] = $true
    foreach ($d in $nodes[$id].deps) {
        $normal = $false
        foreach ($k in $d.dep_kinds) { if ($null -eq $k.kind) { $normal = $true } }
        if ($normal) { $queue.Enqueue($d.pkg) }
    }
}

# Vérification (-Verifier) : crates, d'après deny.toml.
$refus = @()
if ($Verifier) {
    $rules = Read-Deny $Deny
    $refus += Test-Crates @($seen.Keys | Where-Object { $_ -ne $meta.resolve.root } | ForEach-Object { $byId[$_] }) $rules
    # Bibliothèque C portée par une crate *-sys : sa licence doit être acceptée.
    foreach ($id in $seen.Keys) {
        $c = $bibliothequesC[$byId[$id].name]
        if ($c -and -not ($horsCrates -contains $c)) { $refus += "$($byId[$id].name) : bibliothèque C sous $c, hors de la liste du script" }
    }
}

# Fichiers de licence des bibliothèques C, dans les sources des paquets *-sys.
$extra = @{
    'opusic-sys'    = @('opus\COPYING')
    'openh264-sys2' = @('upstream\LICENSE')
}

# Paquets sans fichier de licence, qui prennent celui d'une autre crate du même projet :
# sonora-aec3 (0.3.0) n'en a pas ; sonora (BSD-3-Clause) a le sien.
$borrow = @{
    'sonora-aec3' = 'sonora'
}

function Read-Text([string]$path) {
    $t = [IO.File]::ReadAllText($path)
    return ($t -replace "`r`n", "`n").Trim()
}

# Textes types (paquet sans fichier) : MIT et Apache-2.0 pris dans un autre
# paquet, les autres dans tools/licences/<identifiant SPDX>.txt.
$generic = @{}
foreach ($f in Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'licences') -Filter '*.txt') { $generic[$f.BaseName] = Read-Text $f.FullName }
foreach ($id in $seen.Keys) {
    $dir = Split-Path -Parent $byId[$id].manifest_path
    foreach ($f in Get-ChildItem -LiteralPath $dir -File) {
        if ($f.Name -match '^LICEN[CS]E[-_]MIT(\.md|\.txt)?$' -and -not $generic['MIT']) { $generic['MIT'] = Read-Text $f.FullName }
        if ($f.Name -match '^LICEN[CS]E[-_]APACHE(2)?(\.md|\.txt)?$' -and -not $generic['Apache-2.0']) { $generic['Apache-2.0'] = Read-Text $f.FullName }
    }
}

$texts = New-Object System.Collections.Generic.List[string]
$index = @{}
function Add-Text([string]$t) {
    if (-not $index.ContainsKey($t)) {
        $index[$t] = $texts.Count
        $texts.Add($t)
    }
    return $index[$t]
}

$packages = New-Object System.Collections.Generic.List[object]
$missing = @()
foreach ($id in ($seen.Keys | Sort-Object { $byId[$_].name }, { $byId[$_].version })) {
    $p = $byId[$id]
    if ($id -eq $meta.resolve.root) { continue }
    $dir = Split-Path -Parent $p.manifest_path
    $ids = New-Object System.Collections.Generic.List[int]
    $files = Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)' } | Sort-Object Name
    foreach ($f in $files) { $ids.Add((Add-Text (Read-Text $f.FullName))) }
    foreach ($rel in $extra[$p.name]) {
        $path = Join-Path $dir $rel
        if (Test-Path -LiteralPath $path) { $ids.Add((Add-Text ("Bibliothèque C incluse ($rel) :`n`n" + (Read-Text $path)))) }
    }
    if ($files.Count -eq 0 -and $borrow.ContainsKey($p.name)) {
        # Paquet sans fichier de licence : le texte de la crate mère (mêmes auteurs, même licence déclarée).
        $srcName = $borrow[$p.name]
        $srcId = $seen.Keys | Where-Object { $byId[$_].name -eq $srcName } | Select-Object -First 1
        $srcFile = Join-Path (Split-Path -Parent $byId[$srcId].manifest_path) 'LICENSE'
        $ids.Add((Add-Text ("Texte de la licence de $srcName (le paquet n'en fournit pas de copie ; mêmes auteurs, licence $($p.license)) :`n`n" + (Read-Text $srcFile))))
    } elseif ($files.Count -eq 0) {
        $license = [string]$p.license
        $done = $false
        foreach ($spdx in @($generic.Keys | Sort-Object)) {
            if ($license -match [regex]::Escape($spdx) -and $generic[$spdx]) {
                $authors = ($p.authors -join ', ')
                $ids.Add((Add-Text ("Texte type de la licence $spdx (le paquet n'en fournit pas de copie) ; auteurs : $authors.`n`n" + $generic[$spdx])))
                $done = $true
            }
        }
        if (-not $done) { $missing += "$($p.name) $($p.version) ($license)" }
    }
    $packages.Add([ordered]@{ nom = $p.name; version = $p.version; licence = [string]$p.license; textes = [int[]]$ids.ToArray() })
}

# Polices embarquées (assets\fonts) : leur licence est montrée avec celles des paquets.
$fonts = @(
    @{ nom = 'Figtree (police)'; version = '2.002'; licence = 'OFL-1.1'; fichier = 'assets\fonts\OFL.txt' }
    # Polices des styles de nom (assets\fonts\noms) : nom, auteur d'après le fichier de licence.
    @{ nom = 'Bangers (police, The Bangers Project Authors)'; version = '2.100'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\bangers\OFL.txt' }
    @{ nom = 'BioRhyme (police, The BioRhyme Project Authors)'; version = '1.600'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\biorhyme\OFL.txt' }
    @{ nom = 'Cherry Bomb One (police, The Cherry Bomb Project Authors)'; version = '4.100'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\cherrybombone\OFL.txt' }
    @{ nom = 'Chicle (police, Angel Koziupa et Alejandro Paul)'; version = '1.000'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\chicle\OFL.txt' }
    @{ nom = 'Compagnon (police, Velvetyne Type Foundry)'; version = '1.000'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\compagnon\LICENSE.txt' }
    @{ nom = 'Kalam (police, Indian Type Foundry)'; version = '2.001'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\kalam\OFL.txt' }
    @{ nom = 'MuseoModerno (police, The MuseoModerno Project Authors)'; version = '1.003'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\museomoderno\OFL.txt' }
    @{ nom = 'New Rocker (police, Pablo Impallari, Brenda Gallo et Rodrigo Fuenzalida)'; version = '1.000'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\newrocker\OFL.txt' }
    @{ nom = 'Orbitron (police, The Orbitron Project Authors)'; version = '2.001'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\orbitron\OFL.txt' }
    @{ nom = 'Pixelify Sans (police, The Pixelify Sans Project Authors)'; version = '1.000'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\pixelifysans\OFL.txt' }
    @{ nom = 'Playpen Sans (police, The Playpen Sans Project Authors)'; version = '2.000'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\playpensans\OFL.txt' }
    @{ nom = 'Ribes (police, Collletttivo)'; version = '2.100'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\ribes\LICENSE.txt' }
    @{ nom = 'Sinistre (police, Collletttivo)'; version = '69.420'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\sinistre\LICENSE.txt' }
    @{ nom = 'Zilla Slab (police, The Mozilla Foundation)'; version = '1.1'; licence = 'OFL-1.1'; fichier = 'assets\fonts\noms\zillaslab\OFL.txt' }
    # Bibliothèques ANGLE embarquées (assets\angle, lot « gl ») : rendu par Direct3D 11.
    # Vue de vérification (lot L106) : chargeur du composant WebView2 de Microsoft, lié à l'exécutable.
    @{ nom = 'WebView2 (chargeur, Microsoft)'; version = '-'; licence = 'BSD-3-Clause'; fichier = 'assets\webview2\LICENSE.txt' }
    @{ nom = 'ANGLE (libEGL.dll et libGLESv2.dll, The ANGLE Project Authors)'; version = '2.1.28055'; licence = 'BSD-3-Clause'; fichier = 'assets\angle\LICENSE.txt' }
    # Bibliothèques tierces liées dans ces deux fichiers : mentions extraites de LICENSES.chromium.html,
    # dans l'archive Electron dont ils viennent (assets\angle\LISEZMOI.md).
    @{ nom = 'ANGLE, bibliothèque liée : Abseil'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\abseil.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : compiler-rt (LLVM)'; version = '2.1.28055'; licence = 'Apache-2.0 WITH LLVM-exception'; fichier = 'assets\angle\tiers\compiler-rt.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : EGL-Registry (Khronos)'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\egl-registry.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : en-têtes Khronos'; version = '2.1.28055'; licence = 'MIT'; fichier = 'assets\angle\tiers\khronos-header-files.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : libc++ (LLVM)'; version = '2.1.28055'; licence = 'Apache-2.0 WITH LLVM-exception'; fichier = 'assets\angle\tiers\libcxx.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : libc++abi (LLVM)'; version = '2.1.28055'; licence = 'Apache-2.0 WITH LLVM-exception'; fichier = 'assets\angle\tiers\libcxxabi.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : llvm-libc'; version = '2.1.28055'; licence = 'Apache-2.0 WITH LLVM-exception'; fichier = 'assets\angle\tiers\llvm-libc.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : murmur3'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\murmur3.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : OpenGL-Registry (Khronos)'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\opengl-registry.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : SMHasher'; version = '2.1.28055'; licence = 'MIT'; fichier = 'assets\angle\tiers\smhasher.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : SPIRV-Headers'; version = '2.1.28055'; licence = 'MIT'; fichier = 'assets\angle\tiers\spirv-headers.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : SPIRV-Tools'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\spirv-tools.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : The Chromium Project (base)'; version = '2.1.28055'; licence = 'BSD-3-Clause'; fichier = 'assets\angle\tiers\the-chromium-project.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : volk'; version = '2.1.28055'; licence = 'MIT'; fichier = 'assets\angle\tiers\volk-meta-loader-for-vulkan-api.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : Vulkan-Headers'; version = '2.1.28055'; licence = 'Apache-2.0'; fichier = 'assets\angle\tiers\vulkan-api-headers.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : Vulkan Deps'; version = '2.1.28055'; licence = 'BSD-3-Clause'; fichier = 'assets\angle\tiers\vulkan-deps.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : VulkanMemoryAllocator'; version = '2.1.28055'; licence = 'MIT'; fichier = 'assets\angle\tiers\vulkanmemoryallocator.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : xxHash'; version = '2.1.28055'; licence = 'BSD-2-Clause'; fichier = 'assets\angle\tiers\xxhash.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : zlib (portions de Chromium)'; version = '2.1.28055'; licence = 'Zlib'; fichier = 'assets\angle\tiers\zlib-2.txt' }
    @{ nom = 'ANGLE, bibliothèque liée : zlib'; version = '2.1.28055'; licence = 'Zlib'; fichier = 'assets\angle\tiers\zlib.txt' }
)
# Éléments repris de projets tiers (THIRD_PARTY_NOTICES.md) : montrés dans À propos.
$fonts += @{ nom = 'Éléments repris de Serein et de RustCord (crates/voice)'; version = '-'; licence = 'MIT'; fichier = 'THIRD_PARTY_NOTICES.md' }
if ($Verifier) {
    # Polices et bibliothèques embarquées : liste propre au script.
    foreach ($f in $fonts) {
        if (-not (Test-Licence $f.licence $horsCrates)) { $refus += "$($f.nom) : licence « $($f.licence) » hors de la liste du script" }
        if (-not (Test-Path -LiteralPath (Join-Path $root $f.fichier) -PathType Leaf)) { $refus += "$($f.nom) : texte de licence introuvable ($($f.fichier))" }
    }
    if ($refus.Count -gt 0) {
        $refus | ForEach-Object { Write-Host "LICENCE REFUSÉE : $_" -ForegroundColor Red }
        throw "$($refus.Count) licence(s) refusée(s) : voir ci-dessus. Relisez-les ; pour en accepter une, ajoutez-la à deny.toml (crates) ou à la liste du script (polices, bibliothèques C)."
    }
    Write-Output ("Licences vérifiées : {0} crates, {1} éléments embarqués, tous dans la liste blanche de deny.toml ou du script." -f ($seen.Count - 1), $fonts.Count)
    return
}
foreach ($f in $fonts) {
    $id = Add-Text (Read-Text (Join-Path $root $f.fichier))
    $packages.Add([ordered]@{ nom = $f.nom; version = $f.version; licence = $f.licence; textes = [int[]]@($id) })
}

$doc = [ordered]@{ paquets = $packages.ToArray(); textes = $texts.ToArray() }
$bytes = [Text.UTF8Encoding]::new($false).GetBytes(($doc | ConvertTo-Json -Depth 5 -Compress))
$ms = New-Object IO.MemoryStream
$gz = New-Object IO.Compression.GZipStream($ms, [IO.Compression.CompressionLevel]::Optimal)
$gz.Write($bytes, 0, $bytes.Length)
$gz.Close()
[IO.File]::WriteAllBytes($out, $ms.ToArray())

Write-Output ("{0} paquets, {1} textes distincts, {2:N0} octets ({3:N0} compressés) -> {4}" -f $packages.Count, $texts.Count, $bytes.Length, (Get-Item $out).Length, $out)
if ($missing.Count -gt 0) {
    Write-Output 'Sans texte de licence (à compléter à la main) :'
    $missing | ForEach-Object { Write-Output "  $_" }
}
