<#
 FossAi SDK for C# - uninstaller. Удаление SDK FossAi для C#.
 uninstall.ps1 [-Quiet]
#>
param([switch]$Quiet)
$ErrorActionPreference = 'Stop'
$Here = $PSScriptRoot
. (Join-Path $Here 'common.ps1')
$App = Join-Path $env:LOCALAPPDATA 'FossAi\SDK'
$langFile = Join-Path $App 'language.txt'
$Language = if (Test-Path $langFile) { (Get-Content $langFile -Raw).Trim() } else { 'en' }
$M = Get-Msg $Language
Set-Location $env:TEMP

$Bin = Join-Path $env:USERPROFILE '.fossai\bin'
$Feed = Join-Path $env:USERPROFILE '.fossai\nuget'

Write-Host ($M.RemStep -f 'dotnet new uninstall FossAi.Templates')
Invoke-Quiet { dotnet new uninstall FossAi.Templates } | Out-Null

Write-Host ($M.RemStep -f 'NuGet FossAi')
foreach ($p in 'FossAi.Sdk.*.nupkg', 'FossAi.Templates.*.nupkg') {
    Get-ChildItem $Feed -Filter $p -ErrorAction SilentlyContinue | Remove-Item -Force
}
if ((Test-Path $Feed) -and -not (Get-ChildItem $Feed -Force)) {
    Invoke-Quiet { dotnet nuget remove source FossAi } | Out-Null
    Remove-Item $Feed -Force
}
$cache = Join-Path (Get-NuGetCache) 'fossai.sdk'
if (Test-Path $cache) { Remove-Item $cache -Recurse -Force }

Write-Host ($M.RemStep -f 'cargo-fossai.exe')
Remove-Item (Join-Path $Bin 'cargo-fossai.exe') -Force -ErrorAction SilentlyContinue
if ((Test-Path $Bin) -and -not (Get-ChildItem $Bin -Force)) { Remove-Item $Bin -Force }

Write-Host ($M.RemStep -f 'shortcuts')
$menu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\FossAi SDK'
if (Test-Path $menu) { Remove-Item $menu -Recurse -Force }
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\FossAiSDK' -Recurse -Force -ErrorAction SilentlyContinue

Write-Host ($M.RemStep -f $App)
if (Test-Path $App) { Remove-Item $App -Recurse -Force -ErrorAction SilentlyContinue }
$parent = Split-Path $App -Parent
if ((Test-Path $parent) -and -not (Get-ChildItem $parent -Force)) { Remove-Item $parent -Force -ErrorAction SilentlyContinue }

Write-Host $M.Removed -ForegroundColor Green
Write-Host $M.Pkg
if (-not $Quiet) { Read-Host $M.Press | Out-Null }
