# Contributing

## Clean room first

Read `docs/clean-room.md` before writing code. In short: no code, binaries, drivers or
assets from VB-Audio or VoiceMeeter, and no disassembly of them. Public specs (VBAN), public
user documentation, and black-box observation are fine. If you have studied VoiceMeeter
internals, say so in your pull request and do not implement the matching part.

## Workflow

    cargo fmt --all
    cargo clippy --workspace          # must be warning-free
    cargo test --workspace --exclude potato-ui

- Keep `potato-core` free of I/O and threads; anything testable without hardware belongs there.
- Audio callbacks only move samples and wake the mixer: no locks, allocation or logging in them.
- DSP and protocol changes need a known-answer test (see `potato-core/src/dsp.rs` and
  `potato-vban`). Engine changes can be tested with rings and VBAN, no audio hardware needed
  (see the tests in `potato-io`).
- New preset fields need `#[serde(default)]`, so older presets keep loading.

## Testing with real audio, silently

With a virtual cable installed (VB-Cable on Windows), you can push real audio through real
devices without speakers. Send a tone into a strip over VBAN, play it into the cable, capture
the cable on a second strip, and send that out over VBAN:

    potato-cli cables                                   # find a cable and its rate
    potato-cli run preset.json                          # vban_in strip 1, A1 -> cable, cable -> strip 2, A2 -> vban_out
    potato-cli vban-tone 127.0.0.1:6990 tone 96000      # match the cable's sample rate

The stall messages (`strip N stalled`, `bus X not draining`) tell you when a device or
stream stops delivering.
