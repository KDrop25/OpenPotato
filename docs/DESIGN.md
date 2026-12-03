# OpenPotato design

Clean-room mixer inspired by the public feature set of VoiceMeeter Potato. Nothing here
is derived from VB-Audio binaries, drivers, or copied code.

## Layers

| Crate | Role |
|---|---|
| `potato-core` | Mixer model (`Graph`, `Strip`, `Bus`), routing matrix, solo/mute/gain, block mixing, `Preset` (serde JSON). No I/O, no threads. |
| `potato-io` | cpal device streams, one ring buffer per device, a mixer thread, peak meters. |
| `potato-vban` | VBAN audio packets (encode, decode, UDP send/recv). |
| `potato-cli` | Headless: `devices`, `cables`, `preset-template`, `run <preset>` (prints meters and stream stats), `vban-tone <ip:port> <name> [rate]`. |
| `potato-ui` | Tauri shell + plain HTML/JS frontend in `crates/potato-ui/ui`. |

## Topology

- 8 strips (inputs): 5 hardware + 3 virtual. Each strip reads channel 0 of one input device.
- 8 buses (outputs): `A1..A5` (hardware) and `B1..B3` (virtual). Each bus writes mono to every channel of one output device.
- Routing matrix: `strip.routes[bus]`. Solo: if any strip is soloed, only soloed strips are audible.
- Bus output is clamped to [-1, 1].

## Threads and buffers

- Device callbacks only move samples between the device and a `ringbuf` (16384 frames; latency is set by the gating, not the ring size).
- One `potato-mixer` thread pulls one `BLOCK` (256 frames) per active input, mixes with a copy of the graph, and pushes one block per active output.
- Mixing is gated: inputs are read only when a full block is queued, and outputs are filled only while they hold less than 30 ms. This bounds latency.
- An input still short of a full block 20 ms after the others is marked stale and played as silence (not drained) until it holds a full block again. An output still full after 100 ms is marked stale and skipped until it drains. One dead device or network stream, in or out, cannot freeze the mix. Stall transitions are logged.
- The mixer sleeps by parking; every audio callback and VBAN receiver unparks it when it moves data. (Polling with `sleep(500 us)` starved a 96 kHz output: a Windows sleep can last several milliseconds or more.) Outputs keep 30 ms queued (`out_target`), enough for one WASAPI or CoreAudio period plus jitter.

## DSP (`potato-core::dsp`)

Signal path per block: strip input -> gate -> compressor -> strip gain/mute/solo -> routing sum
-> bus EQ (4 bands) -> bus gain/mute -> limiter -> clamp [-1, 1].

- Strips: noise gate (peak follower, attack/release on the gain) and a feed-forward
  compressor (peak envelope, static curve `over * (1 - 1/ratio)`, makeup gain).
- Buses: 4-band EQ (low shelf, two peaks, high shelf) from the RBJ Audio EQ Cookbook, and a
  peak limiter with instant attack and 50 ms release (no look-ahead, so the ceiling is exact
  but fast transients are flattened rather than shaped).
- Config is plain data in `Graph` (live-editable from the UI); filter and envelope state lives in
  `Processor`, owned by the mixer thread. Coefficients are rebuilt only when a band changes.
- Tests check known answers: +6 dB peak at its centre (within 2%), shelf cut and pass bands,
  compressor static gain, gate open/close, limiter ceiling, and that all-disabled DSP equals the
  plain mix exactly.
- Presets saved before these fields existed load with everything disabled (serde defaults).

## VBAN (spec revision 13, checked against the PDF)

- `potato-vban`: PCM int16/24/32 and float32/64. Enforces the spec's 1436-byte data limit (`max_frames(ch, format)`), 16-byte stream names, PCM codec bits 4-7 = 0.
- `potato-io::net`: receivers (reorder window, jitter prefill, 500 ms timeout, RFC 3550 jitter, per-stream stats) and senders (bus -> packets, format and channel count per stream).
- `preset.vban_in` feeds a strip (downmixed to mono); `preset.vban_out` sends a bus. Details and test numbers: `docs/network.md`.
- Session rate is the devices' rate, or 48 kHz for a VBAN-only session.

## Known ceilings (deliberate)

| Ceiling | Consequence | Upgrade path |
|---|---|---|
| All devices must share one sample rate | Mismatch is an error at start | Add `rubato` SRC per device |
| f32 device formats only | Other formats error at start | Convert in the callback |
| Mono capture (channel 0), mono fan-out | No stereo or pan | Stereo strips + pan law |
| No drift compensation | Slow overrun/underrun clicks over long runs | Adaptive resampling on fill level |
| Shared graph behind a `Mutex`, copied per block | Negligible for 8x8, but not lock-free | Triple-buffer or arc-swap |
