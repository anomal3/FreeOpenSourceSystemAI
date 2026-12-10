<#
 FossAi SDK for C# - installer (zip edition).
 Установщик SDK FossAi для C# (вариант из zip).

 install.ps1 [-Language ru|en] [-Quiet]
   -Language  language of messages AND of IntelliSense tips in the installed FossAi.Sdk package
              (язык сообщений и подсказок IntelliSense). Without it the installer asks.
   -Quiet     no questions, no pause at the end.
#>
param(
    [ValidateSet('ru', 'en', '')][string]$Language = '',
    [switch]$Quiet,
    [switch]$FromSetup   # started by the Inno Setup wrapper: it owns the uninstaller and the Apps entry
)
$ErrorActionPreference = 'Stop'
$Here = $PSScriptRoot
. (Join-Path $Here 'common.ps1')

if (-not $Language) {
    $default = if ((Get-UICulture).TwoLetterISOLanguageName -eq 'ru') { 'ru' } else { 'en' }
    if ($Quiet) { $Language = $default }
    else {
        Write-Host (Get-Msg 'ru').UiPrompt
        Write-Host (Get-Msg 'en').UiPrompt
        $a = Read-Host ("[{0}]" -f $(if ($default -eq 'ru') { '1' } else { '2' }))
        $Language = if ($a -eq '1') { 'ru' } elseif ($a -eq '2') { 'en' } else { $default }
    }
}
$M = Get-Msg $Language
$Total = 4

# --- .NET SDK 10+ ---
$ok = $false
try {
    foreach ($line in (Invoke-Quiet { dotnet --list-sdks })) {
        if ($line -match '^(\d+)\.') { if ([int]$Matches[1] -ge 10) { $ok = $true } }
    }
} catch { }
if (-not $ok) {
    Write-Host $M.NoDotnet -ForegroundColor Red
    if (-not $Quiet) { Read-Host $M.Press | Out-Null }
    exit 2
}

$App = Join-Path $env:LOCALAPPDATA 'FossAi\SDK'
$Bin = Join-Path $env:USERPROFILE '.fossai\bin'
$Feed = Join-Path $env:USERPROFILE '.fossai\nuget'
$Payload = Join-Path $Here 'payload'
New-Item -ItemType Directory -Force -Path $App, $Bin, $Feed | Out-Null
Set-Location $env:TEMP

# --- 1. packer ---
Write-Host ($M.Step -f 1, $Total, $M.Packer)
Copy-Item (Join-Path $Payload 'bin\cargo-fossai.exe') (Join-Path $Bin 'cargo-fossai.exe') -Force

# --- 2. NuGet package with the chosen tips language ---
Write-Host ($M.Step -f 2, $Total, $M.Sdk)
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$sdkPkg = Get-ChildItem (Join-Path $Payload 'nuget') -Filter 'FossAi.Sdk.*.nupkg' | Select-Object -First 1
$target = Join-Path $Feed $sdkPkg.Name
Copy-Item $sdkPkg.FullName $target -Force
if ($Language -eq 'ru') {
    # Rider does not read culture folders: make Russian the main FossAi.Sdk.xml of the local copy.
    $zip = [System.IO.Compression.ZipFile]::Open($target, 'Update')
    try {
        $main = $zip.GetEntry('lib/net10.0/FossAi.Sdk.xml')
        $ru = $zip.GetEntry('lib/net10.0/ru/FossAi.Sdk.xml')
        if ($main -and $ru) {
            $sr = New-Object System.IO.StreamReader($ru.Open(), [System.Text.Encoding]::UTF8)
            $text = $sr.ReadToEnd(); $sr.Close()
            $main.Delete()
            $new = $zip.CreateEntry('lib/net10.0/FossAi.Sdk.xml')
            $sw = New-Object System.IO.StreamWriter($new.Open(), (New-Object System.Text.UTF8Encoding($false)))
            $sw.Write($text); $sw.Close()
        }
    } finally { $zip.Dispose() }
}
$cache = Join-Path (Get-NuGetCache) 'fossai.sdk'
if (Test-Path $cache) { Remove-Item $cache -Recurse -Force }
Invoke-Quiet { dotnet nuget remove source FossAi } | Out-Null
Invoke-Quiet { dotnet nuget add source $Feed -n FossAi } | Out-Null

# --- 3. templates ---
Write-Host ($M.Step -f 3, $Total, $M.Templates)
# Folder installs from the FossAi tree (dev install.cmd) would clash with the package.
foreach ($line in (Invoke-Quiet { dotnet new uninstall })) {
    $t = $line.Trim()
    if ($t -match 'fossai-templates\\content\\(winforms|console)$') {
        Invoke-Quiet { dotnet new uninstall $t } | Out-Null
    }
}
Invoke-Quiet { dotnet new uninstall FossAi.Templates } | Out-Null
$tpl = Get-ChildItem (Join-Path $Payload 'templates') -Filter 'FossAi.Templates.*.nupkg' | Select-Object -First 1
$res = Invoke-Quiet { dotnet new install $tpl.FullName --force }
if ($LASTEXITCODE -ne 0) { $res | ForEach-Object { Write-Host $_ }; throw 'dotnet new install failed' }

# --- 4. docs, uninstaller, shortcuts ---
Write-Host ($M.Step -f 4, $Total, $M.Docs)
foreach ($d in 'docs') {
    $dst = Join-Path $App $d
    if (Test-Path $dst) { Remove-Item $dst -Recurse -Force }
    Copy-Item (Join-Path $Payload $d) $dst -Recurse -Force
}
if (-not $FromSetup) { foreach ($f in 'uninstall.ps1', 'common.ps1', 'uninstall.cmd') { Copy-Item (Join-Path $Here $f) $App -Force } }
$verFile = Join-Path $Payload 'version.txt'
$version = if (Test-Path $verFile) { (Get-Content $verFile -Raw).Trim() } else { '1.0.0' }
Set-Content (Join-Path $App 'language.txt') $Language -Encoding ASCII
Set-Content (Join-Path $App 'version.txt') $version -Encoding ASCII
$index = Join-Path $App "docs\$Language\index.html"

$menu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\FossAi SDK'
New-Item -ItemType Directory -Force -Path $menu | Out-Null
$sh = New-Object -ComObject WScript.Shell
$docName = if ($Language -eq 'ru') { 'Документация FossAi SDK' } else { 'FossAi SDK Documentation' }
$unName = if ($Language -eq 'ru') { 'Удалить FossAi SDK' } else { 'Uninstall FossAi SDK' }
$lnk = $sh.CreateShortcut((Join-Path $menu "$docName.lnk")); $lnk.TargetPath = $index; $lnk.Save()
$lnk = $sh.CreateShortcut((Join-Path $menu "$unName.lnk"))
$lnk.TargetPath = 'powershell.exe'
$lnk.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + (Join-Path $App 'uninstall.ps1') + '"'
$lnk.Save()

if (-not $FromSetup) {
$reg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\FossAiSDK'
New-Item -Path $reg -Force | Out-Null
Set-ItemProperty $reg DisplayName "FossAi SDK for C# $version"
Set-ItemProperty $reg DisplayVersion $version
Set-ItemProperty $reg Publisher 'FossAi'
Set-ItemProperty $reg InstallLocation $App
Set-ItemProperty $reg UninstallString ('powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + (Join-Path $App 'uninstall.ps1') + '"')
Set-ItemProperty $reg NoModify 1 -Type DWord
}

Write-Host $M.Done -ForegroundColor Green
Write-Host $M.DoneNote
if (-not $Quiet) { Read-Host $M.Press | Out-Null }
