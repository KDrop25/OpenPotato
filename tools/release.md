# Releasing OpenPotato

Installed apps check `https://github.com/KDrop25/OpenPotato/releases/latest/download/latest.json`
and offer the update. Updates must be signed with the updater key, or the apps refuse them.
The key and its password are outside the repo, in `D:\04 Coding\Repos\OpenPotato-private\`
(backup: `D:\02 Work\Work\key-backups\OpenPotato-private\`, which also holds the Android key)
(`updater.key`, `updater.key.password`). If you lose the key, the installed apps can no longer update.

1. Bump the version in **both** `Cargo.toml` (`[workspace.package] version`) and
   `crates/potato-ui/tauri.conf.json` (`version`). Commit.
2. Signed build, from `crates/potato-ui`:
   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = "D:\04 Coding\Repos\OpenPotato-private\updater.key"
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Get-Content "D:\04 Coding\Repos\OpenPotato-private\updater.key.password"
   npx --yes @tauri-apps/cli@2 build
   Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
   ```
   `target\release\bundle\nsis\` then holds `OpenPotato_X.Y.Z_x64-setup.exe` and its `.sig`.
3. `.\tools\make-latest-json.ps1 -Version X.Y.Z -Notes "What changed"` writes `latest.json` and
   `OpenPotato-Setup-X.Y.Z.exe` (the versioned name people download) and `SHA256SUMS.txt` next to the setup exe.
4. Publish (the tag must be `vX.Y.Z`; latest.json points at that tag's setup exe):
   ```powershell
   cd target\release\bundle\nsis
   gh release create vX.Y.Z OpenPotato_X.Y.Z_x64-setup.exe OpenPotato-Setup-X.Y.Z.exe SHA256SUMS.txt latest.json --title "OpenPotato X.Y.Z" --notes "What changed"
   ```
   Don't mark it as a pre-release or draft: `releases/latest` skips those, so nobody would be told.

5. Publishing starts "Refresh website downloads", which runs the Website workflow on main (Pages
   only deploys from main; run `gh workflow run pages.yml` by hand if needed). It copies the new setup exe, APK and
   driver zip to openpotato.vyskatech.com/download/ under their versioned names and fills the version into the page (the site's buttons link there). Include the
   APK (`OpenPotato-Remote-X.Y.Z.apk`) and driver zip (`OpenPotato-driver-X.Y.Z.zip`) in the release.
