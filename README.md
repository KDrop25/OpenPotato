# OpenPotato

Open-source virtual audio mixer: strips (inputs), buses (outputs), a routing matrix,
solo/mute/gain, meters, presets, and VBAN audio. Written in Rust with a Tauri UI.

See `docs/DESIGN.md` for the architecture and its known limits.

![OpenPotato easy mode: inputs and outputs](site/assets/easy-mode.webp)

![OpenPotato advanced mixer](site/assets/advanced-mixer.webp)

## Download

- **Windows 10/11 (64-bit):** `OpenPotato-Setup-<version>.exe` on the [releases page](https://github.com/KDrop25/OpenPotato/releases/latest)
  (per-user install, no admin rights). The app updates itself: it tells you when a new release
  is out and installs it in one click.
- **Phone remote for Android:** `OpenPotato-Remote-*.apk` on the [releases page](https://github.com/KDrop25/OpenPotato/releases/latest).
  Scan the QR code shown under Phone remote; it remembers several PCs.
- **Virtual cable driver (optional, test-signed beta):** `OpenPotato-driver-*.zip` on the
  releases page. Needed only for per-app cables, Desktop audio and the OpenPotato Mic. It
  requires Windows test-signing mode (Secure Boot off): don't use it on PCs that run games with
  kernel anti-cheat. Everything else works without it. Steps are in the zip's README.

OpenPotato is an independent project, not affiliated with VB-Audio. VoiceMeeter is a trademark
of its owner.

## Features

- **Easy mode** (default): inputs on the left, outputs on the right. Add a microphone, an
  app (it gets its own virtual cable), all desktop audio or a network stream; play on one or
  several devices, to apps as a microphone, or over the network. Tone knobs per input and output. **Advanced mode**: the full console with 8 strips (5 hardware, 3 virtual),
  8 buses (A1-A5, B1-B3), routing matrix, gain, mute, solo and meters.
- Any number of input and output devices at once, at different sample rates: the first
  output is the clock master; every other device is resampled with drift tracking.
- Stereo strips; buses carry front and back pairs for quad, 5.1 and 7.1 outputs.
- Per channel: bass / mid / treble. Per input strip: Color, Modulation (chorus) and Position
  (pan, front/back) panels; noise gate and compressor. Per bus: 4-band EQ and limiter.
- Per-app audio (Windows): every app playing sound, with its own volume, mute, meter and output
  device. Music apps (Spotify and others) are recognised; now playing with play/pause/next/previous.
- Global keyboard shortcuts per input and output (off by default), optional takeover of the
  keyboard volume keys.
- Phone remote: a page served on your network, paired by scanning a QR code (random token).
- Room controls on the phone (Windows, off by default; Settings, Phone remote): switch monitors
  off and on over DDC/CI while chosen ones (the TV) stay on, set monitor brightness and input,
  system volume, Bluetooth on/off and paired devices (connect, disconnect, remove), and run a
  screen-off command on other PCs over SSH key login. With room controls on, the phone can also
  scan for and pair nearby Bluetooth devices, and add or remove inputs and outputs (devices, apps,
  desktop audio, network streams) from the Mixer page.
- Control other PCs: paste another PC's Phone remote link under Settings, Other PCs (LAN or
  Tailscale only) and control its levels, mutes and audio on/off from this PC.
- Network audio over VBAN (spec revision 13): scan for streams sent to this PC and add them in
  one click; find other OpenPotato PCs on the network and connect to them; choose the network
  adapter; one-click Windows Firewall permission. Each source another OpenPotato sends (Spotify,
  desktop audio) arrives as its own input. See `docs/network.md`.
- Auto-assignment of installed virtual cables; an own virtual cable driver (test build,
  `docs/virtual-devices.md`).
- Config export and import (setup, saved presets and settings in one JSON file). Import also
  reads VoiceMeeter Standard / Banana / Potato settings files (Menu > Save Settings): devices,
  labels, gains, routes, comp/gate, panels and VBAN streams; anything else is listed after import.
- Configs: save, switch, rename, duplicate, export; Move from VoiceMeeter wizard with a review
  step. System tray, start at sign-in, automatic updates. Android phone remote app
  (`remote-android/`).
- Presets as JSON; older presets keep loading as features are added. First-run setup wizard,
  dark and light themes, keyboard shortcuts in the app (press `?`).

- Copy settings between inputs and outputs, and per-output noise gate and hiss filter: see [docs/copy-and-noise.md](docs/copy-and-noise.md).

## Install (Windows)

Run the installer from `target/release/bundle/nsis/` (per-user install, no admin rights).
It needs the WebView2 runtime, which Windows 11 includes. Building it yourself:

    npx @tauri-apps/cli@2 build        # run inside crates/potato-ui

## Build

Requires Rust (stable) and, for the UI, the WebView2 runtime (included in Windows 11).

    cargo test --workspace --exclude potato-ui   # no audio hardware needed
    cargo build -p potato-ui                     # Tauri app
    cargo run -p potato-cli -- devices           # list audio devices
    cargo run -p potato-cli -- cables            # list virtual cables
    cargo run -p potato-cli -- preset-template > preset.json
    cargo run -p potato-cli -- run preset.json   # headless session, Ctrl+C to stop

Device names in a preset must match `devices` output exactly. Every input and output
must use the same sample rate.

## Virtual cables

OpenPotato has its own virtual cable driver for Windows as a test build (`driver/`); it
needs Windows test-signing mode until it is signed by Microsoft. Otherwise use VB-Cable (Windows), BlackHole
(macOS) or similar, then press **Auto-assign virtual cables** in the UI (or run
`potato-cli cables`). See `docs/virtual-devices.md`, including why our own drivers are blocked.

## Clean room

Built from public specs and our own design only. See `docs/clean-room.md` and `CONTRIBUTING.md`.

## License

The app (everything outside `driver/`) is licensed under either of
[Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
The Windows driver in `driver/` is a modified Microsoft sample under MS-PL; see `driver/NOTICE`.

"OpenPotato" is a working name; a trademark check is needed before any public release.
