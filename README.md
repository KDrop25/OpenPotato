# OpenPotato

Open-source virtual audio mixer: strips (inputs), buses (outputs), a routing matrix,
solo/mute/gain, meters, presets, and VBAN audio. Written in Rust with a Tauri UI.

See `docs/DESIGN.md` for the architecture and its known limits.

## Build

Requires Rust (stable) and, for the UI, the WebView2 runtime (included in Windows 11).

    cargo test --workspace --exclude potato-ui   # no audio hardware needed
    cargo build -p potato-ui                     # Tauri app
    cargo run -p potato-cli -- devices           # list audio devices
    cargo run -p potato-cli -- preset-template > preset.json
    cargo run -p potato-cli -- run preset.json   # headless session, Ctrl+C to stop

Device names in a preset must match `devices` output exactly. Every input and output
must use the same sample rate.

## Virtual cables

OpenPotato does not install a virtual audio device yet. Use VB-Cable (Windows), BlackHole
(macOS) or similar, then press **Auto-assign virtual cables** in the UI (or run
`potato-cli cables`). See `docs/virtual-devices.md`, including why our own drivers are blocked.

## Clean room

Built from public specs and our own design only. See `docs/clean-room.md`.

## License

Undecided. The placeholder in `Cargo.toml` says `MIT OR Apache-2.0`. Confirm before the first public release.
