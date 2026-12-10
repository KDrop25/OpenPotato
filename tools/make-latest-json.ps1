# Writes latest.json (Tauri v2 updater static format) for a signed build and copies the setup exe
# to OpenPotato-Setup-<version>.exe (the name people download, with the version in it) and writes
# SHA256SUMS.txt for it. See tools/release.md.
#   .\tools\make-latest-json.ps1 -Version 0.2.0 -Notes "What changed"
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Notes = "",
    [string]$BundleDir = "$PSScriptRoot\..\target\release\bundle\nsis"
)
$ErrorActionPreference = "Stop"
$setup = Get-ChildItem $BundleDir -Filter "*_${Version}_x64-setup.exe" | Select-Object -First 1
if (-not $setup) { throw "No *_${Version}_x64-setup.exe in $BundleDir. Build with the signing key first." }
$sig = "$($setup.FullName).sig"
if (-not (Test-Path $sig)) { throw "Missing $sig. Set TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) and rebuild." }

# GitHub turns spaces in asset names into dots; the URL must match the uploaded name.
$asset = $setup.Name -replace ' ', '.'
$json = [ordered]@{
    version   = $Version
    notes     = $Notes
    pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = [ordered]@{
        "windows-x86_64" = [ordered]@{
            signature = (Get-Content $sig -Raw).Trim()
            url       = "https://github.com/KDrop25/OpenPotato/releases/download/v$Version/$asset"
        }
    }
} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText("$BundleDir\latest.json", $json) # UTF-8 without BOM
$named = "OpenPotato-Setup-$Version.exe"
Copy-Item $setup.FullName "$BundleDir\$named" -Force
$hash = (Get-FileHash "$BundleDir\$named" -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$BundleDir\SHA256SUMS.txt", "$hash  $named`n")
Write-Host "Wrote $BundleDir\latest.json, $named and SHA256SUMS.txt"
