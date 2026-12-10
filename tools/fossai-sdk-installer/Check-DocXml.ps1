<#
 Check-DocXml.ps1 - verifies that the Russian IntelliSense file has exactly the same members
 as the English one built from the /// comments (no missing, no extra, none empty).
 Проверка: в русском XML те же члены, что в английском, без лишних и пустых.
 Usage: Check-DocXml.ps1 [-English <path>] [-Russian <path>]
#>
param(
    [string]$English = '',
    [string]$Russian = ''
)
$ErrorActionPreference = 'Stop'
$sdk = Join-Path $PSScriptRoot '..\fossai-sdk-dotnet\FossAi.Sdk'
if (-not $English) { $English = Join-Path $sdk 'bin\Release\net10.0\FossAi.Sdk.xml' }
if (-not $Russian) { $Russian = Join-Path $sdk 'doc\ru\FossAi.Sdk.xml' }

function Get-Members([string]$path) {
    if (-not (Test-Path $path)) { throw "File not found: $path" }
    $xml = New-Object System.Xml.XmlDocument
    $xml.Load($path)
    $map = @{}
    foreach ($m in $xml.SelectNodes('//member')) {
        $summary = $m.SelectSingleNode('summary')
        $map[$m.GetAttribute('name')] = if ($summary) { $summary.InnerText.Trim() } else { '' }
    }
    return $map
}

$en = Get-Members $English
$ru = Get-Members $Russian
$bad = 0
foreach ($k in ($en.Keys | Sort-Object)) {
    if (-not $ru.ContainsKey($k)) { Write-Host "MISSING in ru: $k"; $bad++ }
    elseif ($ru[$k] -eq '') { Write-Host "EMPTY summary in ru: $k"; $bad++ }
}
foreach ($k in ($ru.Keys | Sort-Object)) {
    if (-not $en.ContainsKey($k)) { Write-Host "EXTRA in ru (not in English): $k"; $bad++ }
}
foreach ($k in ($en.Keys | Sort-Object)) {
    if ($en[$k] -eq '') { Write-Host "EMPTY summary in en: $k"; $bad++ }
}
if ($bad -gt 0) { Write-Host "Check-DocXml: $bad problem(s)"; exit 1 }
Write-Host "Check-DocXml: OK, $($en.Count) members in both files"
