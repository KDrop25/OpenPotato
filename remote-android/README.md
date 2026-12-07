# OpenPotato Remote (Android)

A small native wrapper around the phone remote page that OpenPotato serves on your LAN
(`crates/potato-ui/remote/index.html`). It:

- opens when the phone's camera scans OpenPotato's QR code: the link
  `https://openpotato.vyskatech.com/rc#k=…&l=…&t=…` is a verified App Link. The app can also scan
  it itself (Google code scanner, no camera permission), or you can type an address;
- connects over the LAN first (`http://` on a private/LAN host: 10/8, 172.16/12, 192.168/16,
  100.64/10 for Tailscale, `*.local`, `*.ts.net`, with a `?t=` token). Off the LAN it loads the
  `/rc` page, which reaches the PC through the encrypted relay (see `docs/network.md`);
- keeps a list of PCs (rename / forget by long-press or the ⋮ button), opens the last-used one on
  launch, and switches between them from the app-bar menu;
- shows the page full-screen in a WebView (JS + DOM storage, no file access, no JS bridges);
  links to other hosts open in the browser; an unreachable PC gets a retry screen.

## Build

Needs JDK 17 or 21 and the Android SDK (`ANDROID_HOME` or `local.properties`).

```
gradlew assembleRelease   # APK for the GitHub release and website
gradlew bundleRelease     # AAB for Google Play
```

Output: `build/outputs/apk/release/OpenPotatoRemote-release.apk` and
`build/outputs/bundle/release/*.aab`. Raise `versionCode` (major·10000 + minor·100 + patch) for
every Play upload. Unit tests for the address
check: `gradlew testDebugUnitTest`.

## Signing

`build.gradle.kts` reads `../../OpenPotato-private/remote-release.properties` (next to the repo,
never committed) with `storeFile` (relative to that file), `storePassword`, `keyAlias`,
`keyPassword`. If the file is missing the release APK is built unsigned. A backup is at
`D:\02 Work\Work\key-backups\OpenPotato-private`. Google Play uses this same key as the app signing
key, so Play and sideloaded installs update each other, and its SHA-256 fingerprint is the one in
`site/.well-known/assetlinks.json`.
