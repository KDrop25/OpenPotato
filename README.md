# OpenPotato

Open-source virtual audio mixer: strips (inputs), buses (outputs), a routing matrix,
solo/mute/gain, meters, presets, and VBAN audio. Written in Rust with a Tauri UI.

See `docs/DESIGN.md` for the architecture and its known limits.

## Features

- 8 strips (5 hardware, 3 virtual) and 8 buses (A1-A5, B1-B3) with a full routing matrix,
  gain, mute, solo and peak meters.
- Strip noise gate and compressor; bus 4-band EQ and limiter.
- Network audio over VBAN (spec revision 13): incoming streams feed strips, buses go out as
  streams, with reordering, a jitter buffer, timeouts, live stats and discovery. See `docs/network.md`.
- Auto-assignment of installed virtual cables to the virtual strips and buses.
- Presets as JSON; older presets keep loading as features are added. The app autosaves the
  session and keeps named presets.
- UI: first-run setup, channel strips with segmented meters, one-click routing chips and a
  routing matrix, an effects drawer, a Network panel, dark and light themes, keyboard
  shortcuts (press `?` in the app).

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
