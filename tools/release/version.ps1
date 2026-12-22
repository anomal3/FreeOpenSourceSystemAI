# Prints the release version 0.9.<build>, the same rule as xtask/src/version.rs:
# major.minor from [workspace.package] version in Cargo.toml, build from build\build-number.
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$toml = Get-Content (Join-Path $root 'Cargo.toml')
$in = $false; $ver = $null
foreach ($l in $toml) {
    if ($l -match '^\s*\[') { $in = ($l -match '^\s*\[workspace\.package\]') ; continue }
    if ($in -and $l -match '^\s*version\s*=\s*"(\d+)\.(\d+)') { $ver = "$($Matches[1]).$($Matches[2])"; break }
}
if (-not $ver) { exit 1 }
$bn = Join-Path $root 'build\build-number'
if (-not (Test-Path $bn)) { exit 1 }
$b = (Get-Content $bn | Where-Object { $_ -match '^build=(\d+)' } | Select-Object -First 1)
if (-not $b) { exit 1 }
$b -match '^build=(\d+)' | Out-Null
"$ver.$($Matches[1])"
