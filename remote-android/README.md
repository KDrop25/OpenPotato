# OpenPotato Remote (Android)

A small native wrapper around the phone remote page that OpenPotato serves on your LAN
(`crates/potato-ui/remote/index.html`). It:

- adds PCs by scanning the QR code from OpenPotato's Phone remote panel (Google code scanner,
  no camera permission) or by typing the address;
- accepts only `http://` addresses on a private/LAN host (10/8, 172.16/12, 192.168/16,
  100.64/10 for Tailscale, `*.local`, `*.ts.net`) that carry a `?t=` token;
- keeps a list of PCs (rename / forget by long-press or the ⋮ button), opens the last-used one on
  launch, and switches between them from the app-bar menu;
- shows the page full-screen in a WebView (JS + DOM storage, no file access, no JS bridges);
  links to other hosts open in the browser; an unreachable PC gets a retry screen.

## Build

Needs JDK 17 or 21 and the Android SDK (`ANDROID_HOME` or `local.properties`).

```
gradlew assembleRelease
```

Output: `build/outputs/apk/release/OpenPotatoRemote-release.apk`. Unit tests for the address
check: `gradlew testDebugUnitTest`.

## Signing

`build.gradle.kts` reads `../../OpenPotato-private/remote-release.properties` (next to the repo,
never committed) with `storeFile` (relative to that file), `storePassword`, `keyAlias`,
`keyPassword`. If the file is missing the release APK is built unsigned.
