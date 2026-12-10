<#
 build-release.ps1 - builds the FossAi SDK for C# release into build\sdk-release\
 Собирает выпуск SDK FossAi для C# в build\sdk-release\

   FossAi-SDK-<ver>-win-x64.zip   installer (install.cmd / install.ps1 / uninstall.*, payload)
   FossAi-SDK-<ver>-setup.exe     only if Inno Setup (ISCC.exe) is installed and tools\fossai-sdk-installer\FossAi-SDK.iss exists
   FossAi.Sdk.<ver>.nupkg, FossAi.Templates.<ver>.nupkg
   SHA256SUMS.txt, RELEASE_NOTES.md (English + Russian)

 Parameters:
   -SkipCargo   use the existing target\release\cargo-fossai.exe instead of building it (needs Rust otherwise)
#>
param([switch]$SkipCargo)
$ErrorActionPreference = 'Stop'
$Tools = $PSScriptRoot
$Root = (Resolve-Path (Join-Path $Tools '..\..')).Path
$Out = Join-Path $Root 'build\sdk-release'
$Stage = Join-Path $Root 'build\sdk-release-stage'
$SdkProj = Join-Path $Root 'tools\fossai-sdk-dotnet\FossAi.Sdk\FossAi.Sdk.csproj'
$TplProj = Join-Path $Root 'tools\fossai-templates\FossAi.Templates.csproj'
$Python = 'C:\Python314\python.exe'
if (-not (Test-Path $Python)) { $Python = 'python' }
if (Test-Path "$env:USERPROFILE\.cargo\bin") { $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH" }

function Run([string]$what, [scriptblock]$b) {
    Write-Host "== $what"
    & $b
    if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" }
}

$version = ([xml](Get-Content $SdkProj -Raw)).Project.PropertyGroup.Version | Where-Object { $_ } | Select-Object -First 1
if (-not $version) { throw 'Version not found in FossAi.Sdk.csproj' }
Write-Host "FossAi SDK for C# $version"

if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
if (Test-Path $Out) { Remove-Item $Out -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Out, $Stage | Out-Null
$pkgDir = Join-Path $Stage 'pkgs'
New-Item -ItemType Directory -Force -Path $pkgDir | Out-Null

# 1. packer
if (-not $SkipCargo) {
    Push-Location $Root
    try { Run 'cargo build --release -p cargo-fossai' { cargo build --release -p cargo-fossai } } finally { Pop-Location }
}
$packer = Join-Path $Root 'target\release\cargo-fossai.exe'
if (-not (Test-Path $packer)) { throw "Packer not found: $packer" }

# 2. SDK package (builds the English XML), then the doc check
Run 'dotnet pack FossAi.Sdk' { dotnet pack $SdkProj -c Release -o $pkgDir --nologo -v q }
$enXml = Join-Path $Root 'tools\fossai-sdk-dotnet\FossAi.Sdk\bin\Release\net10.0\FossAi.Sdk.xml'
Run 'Check-DocXml' { & (Join-Path $Tools 'Check-DocXml.ps1') -English $enXml }

# 3. API docs from the XML, then the templates package
$ruXml = Join-Path $Root 'tools\fossai-sdk-dotnet\FossAi.Sdk\doc\ru\FossAi.Sdk.xml'
Run 'API docs' { & $Python -I (Join-Path $Tools 'docs_tool.py') api --en $enXml --ru $ruXml --out (Join-Path $Root 'docs\sdk') }
Run 'dotnet pack FossAi.Templates' { dotnet pack $TplProj -c Release -o $pkgDir --nologo -v q }

# 4. HTML docs
$html = Join-Path $Stage 'docs'
Run 'HTML docs' { & $Python -I (Join-Path $Tools 'docs_tool.py') html --src (Join-Path $Root 'docs\sdk') --out $html }

# 5. installer layout
$name = "FossAi-SDK-$version-win-x64"
$pack = Join-Path $Stage $name
$payload = Join-Path $pack 'payload'
New-Item -ItemType Directory -Force -Path (Join-Path $payload 'bin'), (Join-Path $payload 'nuget'), (Join-Path $payload 'templates') | Out-Null
Copy-Item (Join-Path $Tools 'zip\*') $pack -Force
Copy-Item $packer (Join-Path $payload 'bin') -Force
Copy-Item (Join-Path $pkgDir "FossAi.Sdk.$version.nupkg") (Join-Path $payload 'nuget') -Force
Copy-Item (Join-Path $pkgDir "FossAi.Templates.*.nupkg") (Join-Path $payload 'templates') -Force
Copy-Item $html (Join-Path $payload 'docs') -Recurse -Force
Set-Content (Join-Path $payload 'version.txt') $version -Encoding ASCII
if (Test-Path (Join-Path $Root 'LICENSE')) { Copy-Item (Join-Path $Root 'LICENSE') $pack -Force }
$readme = @"
FossAi SDK for C# $version
==========================
EN: Run install.cmd (asks the language of setup and IntelliSense tips). Silent: install.cmd -Language en -Quiet
    Needs .NET SDK 10+ (https://dotnet.microsoft.com/download). Uninstall: uninstall.cmd. Docs: payload\docs\en\index.html
RU: Запустите install.cmd (спросит язык установки и подсказок IntelliSense). Тихо: install.cmd -Language ru -Quiet
    Нужен .NET SDK 10+ (https://dotnet.microsoft.com/download). Удаление: uninstall.cmd. Документация: payload\docs\ru\index.html
"@
[System.IO.File]::WriteAllText((Join-Path $pack 'README.txt'), $readme, (New-Object System.Text.UTF8Encoding($true)))

# 6. outputs
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = Join-Path $Out "$name.zip"
# Entry names with "/" (Windows PowerShell's CreateFromDirectory would write "\").
$za = [System.IO.Compression.ZipFile]::Open($zip, 'Create')
try {
    $base = (Split-Path $pack -Parent).TrimEnd('\') + '\'
    Get-ChildItem $pack -Recurse -File | ForEach-Object {
        $rel = $_.FullName.Substring($base.Length).Replace('\', '/')
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($za, $_.FullName, $rel, [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally { $za.Dispose() }
Copy-Item (Join-Path $pkgDir "FossAi.Sdk.$version.nupkg") $Out
Copy-Item (Join-Path $pkgDir 'FossAi.Templates.*.nupkg') $Out

$iscc = $null
foreach ($p in "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") { if ((-not $iscc) -and (Test-Path $p)) { $iscc = $p } }
$iss = Join-Path $Tools 'FossAi-SDK.iss'
if ($iscc -and (Test-Path $iss)) {
    Run 'Inno Setup' { & $iscc "/DVersion=$version" "/DSource=$pack" "/O$Out" $iss }
} else {
    Write-Host 'Inno Setup (ISCC.exe) or FossAi-SDK.iss not available: zip edition only.'
}

$notes = @"
# FossAi SDK for C# $version

## English

Write FossAi programs in C# with Visual Studio or Rider - no FossAi source tree, no Rust.

- **FossAi-SDK-$version-setup.exe** - the installer (choose Russian or English; this is also the language of the IntelliSense tips). Needs .NET SDK 10+.
- **$name.zip** - the same without a wizard: unpack, run ``install.cmd`` (choose the language; ``-Language en|ru -Quiet`` for silent). Needs .NET SDK 10+.
- Installs: the packer ``cargo-fossai.exe`` (``%USERPROFILE%\.fossai\bin``), NuGet package ``FossAi.Sdk`` (local source ``FossAi``),
  templates ``FossAi Console`` / ``FossAi WinForms``, documentation (English and Russian) and a Start menu folder.
- IntelliSense tips in English and Russian: Visual Studio follows its UI language, the installer also sets the chosen language for Rider.
- ``FossAi.Sdk.$version.nupkg`` and ``FossAi.Templates.$version.nupkg`` are the same packages for manual use (``dotnet new install``, NuGet source).
- Uninstall: Start menu - FossAi SDK, or ``uninstall.cmd``. Checksums: ``SHA256SUMS.txt``.

## Русский

Пишите программы для FossAi на C# в Visual Studio или Rider - без дерева исходников FossAi и без Rust.

- **FossAi-SDK-$version-setup.exe** - установщик (выбор русского или английского; это же язык подсказок IntelliSense). Нужен .NET SDK 10+.
- **$name.zip** - то же без мастера: распакуйте, запустите ``install.cmd`` (выберите язык; тихо: ``-Language en|ru -Quiet``). Нужен .NET SDK 10+.
- Ставит: упаковщик ``cargo-fossai.exe`` (``%USERPROFILE%\.fossai\bin``), пакет NuGet ``FossAi.Sdk`` (локальный источник ``FossAi``),
  шаблоны ``FossAi Console`` / ``FossAi WinForms``, документацию (русскую и английскую) и папку в меню «Пуск».
- Подсказки IntelliSense на русском и английском: Visual Studio берёт язык интерфейса, для Rider установщик ставит выбранный язык.
- ``FossAi.Sdk.$version.nupkg`` и ``FossAi.Templates.$version.nupkg`` - те же пакеты для ручной установки (``dotnet new install``, источник NuGet).
- Удаление: «Пуск» - FossAi SDK, или ``uninstall.cmd``. Контрольные суммы: ``SHA256SUMS.txt``.
"@
[System.IO.File]::WriteAllText((Join-Path $Out 'RELEASE_NOTES.md'), $notes, (New-Object System.Text.UTF8Encoding($false)))

$sums = Get-ChildItem $Out -File | Where-Object { $_.Name -ne 'SHA256SUMS.txt' } | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name
}
Set-Content (Join-Path $Out 'SHA256SUMS.txt') $sums -Encoding ASCII
Remove-Item $Stage -Recurse -Force
Write-Host ''
Get-ChildItem $Out | ForEach-Object { '{0,10}  {1}' -f $_.Length, $_.Name }
Write-Host 'SHA256SUMS.txt:'; $sums
