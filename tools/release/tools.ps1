# Загружаемые программы FossAi (23.12): постоянный выпуск GitHub с тегом `tools`
# и каталог tools/ зеркала. Выгружается только то, чего там ещё нет: имя файла
# несёт начало его SHA-256, а содержимое сверяется с подписанным каталогом
# `components` и с SHA-256, который GitHub хранит у каждого файла.
#
#   tools.ps1 -Dry                 что было бы выгружено (GitHub только читается)
#   tools.ps1                      выгрузить на GitHub, потом на зеркало
#   tools.ps1 -Local <каталог>     то же в каталог вместо GitHub (проверка на стенде)
#
# Порядок: сначала файлы, каталог последним - машина, спросившая посередине,
# видит прежний каталог и прежние файлы. Лишнее не удаляется, а называется.
# Код возврата: 0 - всё на месте или выгружено, 10 - с -Dry: есть что
# выгружать, 1 - ошибка.
param(
    [string]$Source = (Join-Path $PSScriptRoot '..\..\build\repo\tools'),
    [string]$Repo = 'anomal3/FreeOpenSourceSystemAI',
    [string]$Tag = 'tools',
    [string]$Local = '',
    [string]$Mirror = 'root@update.fossai.blueboxproduction.ru',
    [string]$MirrorDir = '/var/www/fossai/freeos',
    [switch]$NoMirror,
    [switch]$Dry
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

function Sha([string]$path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLower() }
function Mb([long]$bytes) { '{0:N1} МБ' -f ($bytes / 1MB) }
function Stop-With([string]$text) { Write-Host "СТОП: $text"; exit 1 }

$catalogue = Join-Path $Source 'components'
if (-not (Test-Path -LiteralPath $catalogue)) { Stop-With "нет $catalogue - сначала release.cmd build (или cargo xtask repo -r --components)" }
if (-not (Test-Path -LiteralPath "$catalogue.sig")) { Stop-With "нет $catalogue.sig" }

# Что называет каталог - и сходится ли с ним то, что лежит рядом.
$wanted = @()
$record = $null
foreach ($line in [IO.File]::ReadAllLines($catalogue)) {
    if ($line -eq '[component]') { $record = @{}; $wanted += , $record; continue }
    if ($record -ne $null -and $line -match '^(\w+)=(.*)$') { $record[$Matches[1]] = $Matches[2] }
}
if ($wanted.Count -eq 0) { Stop-With 'в каталоге нет ни одной записи' }
foreach ($item in $wanted) {
    $path = Join-Path $Source $item.file
    if (-not (Test-Path -LiteralPath $path)) { Stop-With "$($item.id): нет файла $($item.file)" }
    if ((Get-Item -LiteralPath $path).Length -ne [long]$item.size) { Stop-With "$($item.file): размер не тот, что в каталоге" }
    if ((Sha $path) -ne $item.sha256) { Stop-With "$($item.file): SHA-256 не сходится с каталогом" }
    if ([long]$item.size -ge 2GB) { Stop-With "$($item.file): больше предела GitHub 2 ГиБ" }
}

# Что уже там: имя -> SHA-256 (пусто - GitHub его не назвал, тогда размер).
$there = @{}
$exists = $true
if ($Local) {
    if (Test-Path -LiteralPath $Local) {
        foreach ($file in Get-ChildItem -LiteralPath $Local -File) { $there[$file.Name] = @{ sha = Sha $file.FullName; size = $file.Length } }
    } else { $exists = $false }
} else {
    $ErrorActionPreference = 'Continue'
    $answer = & gh api "repos/$Repo/releases/tags/$Tag" 2>&1 | Out-String
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($code -ne 0) {
        if ($answer -notmatch '404|Not Found') { Stop-With "GitHub не ответил: $answer" }
        $exists = $false
    } else {
        foreach ($asset in ($answer | ConvertFrom-Json).assets) {
            $digest = ''
            if ($asset.PSObject.Properties['digest'] -and $asset.digest) { $digest = ($asset.digest -replace '^sha256:', '') }
            $there[$asset.name] = @{ sha = $digest; size = [long]$asset.size }
        }
    }
}
$where = if ($Local) { $Local } else { "выпуск '$Tag' на GitHub ($Repo)" }
Write-Host "$where$(if (-not $exists) { ' - ещё нет, будет создан' })"

$upload = @(); $bytes = [long]0
foreach ($item in $wanted) {
    $have = $there[$item.file]
    $same = $have -and $have.size -eq [long]$item.size -and ($have.sha -eq '' -or $have.sha -eq $item.sha256)
    Write-Host ('  {0,-10} {1,-14} {2,-18} {3,10}  {4}' -f $(if ($same) { 'есть' } else { 'ВЫГРУЗИТЬ' }), $item.id, $item.version, (Mb $item.size), $item.file)
    if (-not $same) { $upload += $item.file; $bytes += [long]$item.size }
}
$have = $there['components']
$newCatalogue = -not ($have -and $have.sha -eq (Sha $catalogue))
if ($newCatalogue) { Write-Host '  ВЫГРУЗИТЬ  components, components.sig (подписанный каталог, последними)' } else { Write-Host '  есть       components, components.sig' }
$extra = @($there.Keys | Where-Object { $_ -like '*.fzc' -and $wanted.file -notcontains $_ } | Sort-Object)
if ($extra.Count) { Write-Host "  больше не названы каталогом (не удаляю): $($extra -join ', ')" }
Write-Host "Итого: файлов $($upload.Count) из $($wanted.Count), $(Mb $bytes)$(if ($newCatalogue) { ' и каталог' })"

if ($Dry) {
    Write-Host 'Сухой прогон: ничего не выгружено.'
    if ($upload.Count -or $newCatalogue) { exit 10 } else { exit 0 }
}

if ($Local) {
    New-Item -ItemType Directory -Force -Path $Local | Out-Null
    foreach ($name in $upload) { Copy-Item -LiteralPath (Join-Path $Source $name) -Destination $Local }
    if ($newCatalogue) { foreach ($name in 'components.sig', 'components') { Copy-Item -LiteralPath (Join-Path $Source $name) -Destination $Local -Force } }
    Write-Host 'Готово.'
    exit 0
}

if (-not $exists) {
    # Не «последний» выпуск: releases/latest остаётся за системой.
    & gh release create $Tag --repo $Repo --latest=false --title 'Загружаемые программы' --notes 'Proton, Chromium, OBS, VLC, .NET, DDK, OBSOS, Craft - их скачивает сама FossAi («Параметры › Приложения › Загружаемые программы»). Качать руками не нужно.'
    if ($LASTEXITCODE) { Stop-With 'выпуск не создан' }
}
foreach ($name in $upload) {
    Write-Host "выгружаю $name"
    & gh release upload $Tag (Join-Path $Source $name) --repo $Repo --clobber
    if ($LASTEXITCODE) { Stop-With "$name не выгружен - запустите ещё раз, выгруженное останется" }
}
if ($newCatalogue) {
    & gh release upload $Tag "$catalogue.sig" $catalogue --repo $Repo --clobber
    if ($LASTEXITCODE) { Stop-With 'каталог не выгружен' }
}

if (-not $NoMirror) {
    Write-Host "зеркало $Mirror"
    $live = @(& ssh -o BatchMode=yes $Mirror "mkdir -p $MirrorDir/tools /var/www/freeos-incoming && rm -rf /var/www/freeos-incoming/* && ls $MirrorDir/tools")
    if ($LASTEXITCODE) { Stop-With 'зеркало не отвечает (GitHub уже обновлён; повторите позже)' }
    foreach ($item in $wanted | Where-Object { $live -notcontains $_.file }) {
        Write-Host "  $($item.file)"
        & scp -q -o BatchMode=yes (Join-Path $Source $item.file) "${Mirror}:/var/www/freeos-incoming/"
        if ($LASTEXITCODE) { Stop-With "$($item.file) не выгружен на зеркало" }
    }
    & scp -q -o BatchMode=yes $catalogue "$catalogue.sig" "${Mirror}:/var/www/freeos-incoming/"
    if ($LASTEXITCODE) { Stop-With 'каталог не выгружен на зеркало' }
    # publish-swap.sh сверяет размер и SHA-256 каждого файла и только потом
    # меняет каталог; файлы видны и рядом с индексом (жёсткие ссылки) - оттуда
    # их берут машины до 23.12.
    $swap = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\update-server\publish-swap.sh')).Replace("`r", '')
    $swap | & ssh -o BatchMode=yes $Mirror "tr -d '\r' | FREEOS_LIVE=$MirrorDir/tools FREEOS_LINK=$MirrorDir bash -s"
    if ($LASTEXITCODE) { Stop-With 'зеркало не обновлено' }
}
Write-Host 'Готово.'
exit 0
