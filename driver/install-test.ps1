# Install the OpenPotato virtual cable (TEST BUILD) on this PC. Run in an admin PowerShell.
# Requires Windows test-signing mode, which this script does NOT turn on (see docs/virtual-devices.md).
#   .\install-test.ps1            install
#   .\install-test.ps1 -Remove    uninstall (then turn test-signing off again)
param([switch]$Remove)
$ErrorActionPreference = "Stop"
$here = $PSScriptRoot
$hwid = "ROOT\OpenPotatoCable"
$pkg = @("$here\cable\x64\Release\package", "$here\package") | Where-Object { Test-Path "$_\SimpleAudioSample.inf" } | Select-Object -First 1
$cer = @("$here\cable\x64\Release\package.cer", "$here\package.cer") | Where-Object { Test-Path $_ } | Select-Object -First 1
$devcon = @(Get-ChildItem "$here\packages\Microsoft.Windows.WDK.x64.*\c\tools\*\x64\devcon.exe", "$here\devcon.exe" -ErrorAction SilentlyContinue) | Select-Object -First 1

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Run this from an admin PowerShell."
}
if (-not $devcon) { throw "devcon.exe not found (restore driver\packages with nuget, or put devcon.exe next to this script)." }

if ($Remove) {
    & $devcon.FullName remove $hwid
    $infs = pnputil /enum-drivers | Out-String
    foreach ($block in $infs -split "(\r?\n){2,}") {
        if ($block -match "OpenPotato" -and $block -match "(oem\d+\.inf)") { pnputil /delete-driver $Matches[1] /uninstall /force }
    }
    if ($cer) {
        $thumb = (New-Object Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
        foreach ($store in "Root", "TrustedPublisher") { Remove-Item "Cert:\LocalMachine\$store\$thumb" -ErrorAction SilentlyContinue }
    }
    Write-Host "Removed. To turn test-signing off again (needed for anti-cheat games):"
    Write-Host "  bcdedit /set testsigning off   then reboot"
    return
}

if (-not ((bcdedit /enum "{current}" | Out-String) -match "testsigning\s+Yes")) {
    throw "Test-signing is off, so Windows will refuse this unsigned driver. See docs/virtual-devices.md."
}
if (-not $pkg -or -not $cer) { throw "Build the driver first (see docs/virtual-devices.md)." }
foreach ($store in "Root", "TrustedPublisher") { Import-Certificate -FilePath $cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null }
& $devcon.FullName install "$pkg\SimpleAudioSample.inf" $hwid
if ($LASTEXITCODE -ne 0) { throw "devcon install failed ($LASTEXITCODE)." }
Write-Host "Installed. Sound settings now list 'OpenPotato Virtual Cable' as a speaker and a microphone."
