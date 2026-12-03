# Turn Windows test-signing back OFF (undoes "bcdedit /set testsigning on"). Safe to re-run.
# Run tools\uninstall-driver.ps1 first, or the driver simply stops loading after the reboot.
# Opens an admin prompt if needed; writes tools\driver-test.log. Does NOT reboot: reboot yourself
# afterwards, then you may turn Secure Boot back on in the BIOS/UEFI.
$ErrorActionPreference = "Stop"
$log = Join-Path $PSScriptRoot "driver-test.log"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    $p = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`""
    Get-Content $log -Tail 6
    exit $p.ExitCode
}
Start-Transcript -Path $log -Append | Out-Null
try {
    bcdedit /set "{current}" testsigning off
    if ($LASTEXITCODE -ne 0) { throw "bcdedit failed ($LASTEXITCODE)." }
    Write-Host "RESULT: test-signing will be OFF after the next reboot. Then turn Secure Boot back on in the BIOS (Del key at startup > Boot > Secure Boot)."
} catch {
    Write-Host "RESULT: failed: $_"
    exit 1
} finally {
    Stop-Transcript | Out-Null
}
