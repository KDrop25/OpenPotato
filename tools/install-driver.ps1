# Install the OpenPotato virtual cable driver (test build). Safe to re-run.
# Needs Windows test-signing mode ON (this script never changes boot settings).
# Opens an admin prompt if needed; writes tools\driver-test.log.
# -StoreOnly: only trust the certificate and add the driver to the driver store (what the app
# needs to create its cables); skip the "OpenPotato Virtual Cable" test device.
param([switch]$StoreOnly)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
$log = Join-Path $PSScriptRoot "driver-test.log"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    $argv = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"")
    if ($StoreOnly) { $argv += "-StoreOnly" }
    $p = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList $argv
    Get-Content $log -Tail 20
    exit $p.ExitCode
}
Start-Transcript -Path $log -Append | Out-Null
try {
    $hwid = "ROOT\OpenPotatoCable"
    $pkg = @("$root\driver\cable\x64\Release\package", "$root\dist\driver\package") | Where-Object { Test-Path "$_\SimpleAudioSample.inf" } | Select-Object -First 1
    $cer = @("$root\driver\cable\x64\Release\package.cer", "$root\dist\driver\package.cer") | Where-Object { Test-Path $_ } | Select-Object -First 1
    $devcon = @(Get-ChildItem "$root\driver\packages\Microsoft.Windows.WDK.x64.*\c\tools\*\x64\devcon.exe", "$root\dist\driver\devcon.exe" -ErrorAction SilentlyContinue) | Select-Object -First 1
    if (-not $pkg -or -not $cer -or (-not $devcon -and -not $StoreOnly)) { throw "Driver package, certificate or devcon.exe missing: build the driver first (docs/virtual-devices.md)." }
    if (-not ((bcdedit /enum "{current}" | Out-String) -match "testsigning\s+Yes")) { throw "Test-signing is OFF; Windows would refuse this driver. Nothing changed." }

    foreach ($store in "Root", "TrustedPublisher") { Import-Certificate -FilePath $cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null }
    Write-Host "Certificate trusted (Root, TrustedPublisher)."
    pnputil /add-driver "$pkg\SimpleAudioSample.inf" /install
    if ($StoreOnly) { Write-Host "RESULT: installed (driver store only)"; return }
    $dev = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }
    if ($dev) {
        Write-Host "Device already present: $($dev.InstanceId) ($($dev.Status))."
    } else {
        & $devcon.FullName install "$pkg\SimpleAudioSample.inf" $hwid
        if ($LASTEXITCODE -ne 0) { throw "devcon install failed ($LASTEXITCODE)." }
    }
    Get-PnpDevice | Where-Object { $_.HardwareID -contains $hwid } | Format-Table Status, Class, FriendlyName, InstanceId -AutoSize | Out-String | Write-Host
    Write-Host "RESULT: installed"
} catch {
    Write-Host "RESULT: failed: $_"
    exit 1
} finally {
    Stop-Transcript | Out-Null
}
