# Remove the OpenPotato virtual cable driver and its test certificate. Safe to re-run.
# Opens an admin prompt if needed; writes tools\driver-test.log. Does not touch boot settings.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
$log = Join-Path $PSScriptRoot "driver-test.log"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    $p = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`""
    Get-Content $log -Tail 15
    exit $p.ExitCode
}
Start-Transcript -Path $log -Append | Out-Null
try {
    $hwid = "ROOT\OpenPotatoCable"
    $devcon = @(Get-ChildItem "$root\driver\packages\Microsoft.Windows.WDK.x64.*\c\tools\*\x64\devcon.exe", "$root\dist\driver\devcon.exe" -ErrorAction SilentlyContinue) | Select-Object -First 1
    foreach ($dev in Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }) {
        pnputil /remove-device $dev.InstanceId
    }
    if ($devcon) { & $devcon.FullName remove $hwid | Out-Null }
    # Driver-store packages published by "OpenPotato".
    foreach ($d in Get-CimInstance Win32_PnPSignedDriver -ErrorAction SilentlyContinue | Where-Object { $_.DriverProviderName -like "OpenPotato*" -and $_.InfName }) {
        pnputil /delete-driver $d.InfName /uninstall /force
    }
    $out = pnputil /enum-drivers | Out-String
    foreach ($block in $out -split "(\r?\n){2,}") {
        if ($block -match "OpenPotato" -and $block -match "(oem\d+\.inf)") { pnputil /delete-driver $Matches[1] /uninstall /force }
    }
    $cer = @("$root\driver\cable\x64\Release\package.cer", "$root\dist\driver\package.cer") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($cer) {
        $thumb = (New-Object Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
        foreach ($store in "Root", "TrustedPublisher") { Remove-Item "Cert:\LocalMachine\$store\$thumb" -ErrorAction SilentlyContinue }
        Write-Host "Test certificate removed from Root and TrustedPublisher."
    }
    Write-Host "RESULT: uninstalled"
} catch {
    Write-Host "RESULT: failed: $_"
    exit 1
} finally {
    Stop-Transcript | Out-Null
}
