# Manual check of FossAi's remote desktop with the real mstsc of this PC.
#
#   powershell -ExecutionPolicy Bypass -File tools\rdp-mstsc.ps1 -Server 192.168.1.50 -User roman -Password ... [-NoCredSsp] [-Seconds 60]
#
# Saves the account for TERMSRV/<server> (deleted afterwards), opens mstsc
# without the certificate warning, presses «Подключить», takes a shot of the
# session after 10 s (photos\tests\rdp-mstsc-manual-*.png), keeps the window
# open for -Seconds, then closes it and prints why mstsc disconnected (its
# event log). The driver is the one of the xtask scenario `rdp-mstsc`
# (xtask\src\harness\mstsc\drive.ps1). mstsc refuses 127.0.0.1:3389 (its own
# machine): test a guest in QEMU through a forward to another port.
param([string]$Server = '127.0.0.2', [int]$Port = 3389, [string]$User = 'test', [string]$Password = '',
      [switch]$NoCredSsp, [int]$Seconds = 60)
$repo = Split-Path -Parent $PSScriptRoot
$work = Join-Path $repo 'build\test\rdp-mstsc-manual'
New-Item -ItemType Directory -Force $work | Out-Null
New-Item -ItemType Directory -Force (Join-Path $repo 'photos\tests') | Out-Null
# Windows PowerShell 5 needs the BOM to read the Russian button names.
$drive = Join-Path $work 'drive.ps1'
$text = Get-Content -Raw -Encoding UTF8 (Join-Path $repo 'xtask\src\harness\mstsc\drive.ps1')
[IO.File]::WriteAllText($drive, $text, (New-Object Text.UTF8Encoding $true))
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$actions = Join-Path $work 'actions.txt'
Set-Content -Path $actions -Value @('sleep 10', "shot $stamp", "sleep $([Math]::Max(1, $Seconds - 10))")
& powershell -NoProfile -ExecutionPolicy Bypass -File $drive -Server $Server -Port $Port -User $User -Password $Password `
  -CredSsp $(if ($NoCredSsp) { 0 } else { 1 }) -ActionsFile $actions -Work $work `
  -ShotPrefix (Join-Path $repo 'photos\tests\rdp-mstsc-manual-') -Seconds ($Seconds + 60)
exit $LASTEXITCODE
