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

- 8 strips (inputs): 5 hardware + 3 virtual. Strips are stereo (`IN_CH` = 2): channels 0 and 1 of the device, a mono device on both sides.
- 8 buses (outputs): `A1..A5` (hardware) and `B1..B3` (virtual). Buses carry `OUT_CH` = 4 channels: front L/R and back L/R. `map_out` folds front + back for mono and stereo devices, and fills quad, 5.1 (FL FR C LFE BL BR) and 7.1 layouts.
- Position: balance-law pan (centre = unity) and a linear front/back crossfade (front + back = 1, so a stereo fold-down keeps its level).
- Routing matrix: `strip.routes[bus]`. Solo: if any strip is soloed, only soloed strips are audible.
- Bus output is clamped to [-1, 1].

## Threads and buffers

- Device callbacks move samples between the device and an interleaved `ringbuf` (65536 samples; latency is set by the gating and resampler targets, not the ring size).
- Clocking: the first output device (else the first input) is the master and sets the session rate. Every other device goes through `resample.rs`: a 4-point Hermite resampler converting its native rate, whose step is nudged (±0.5 % max) to hold its ring near a fill target (inputs 20 ms, outputs 30 ms). This absorbs both rate differences and clock drift. The mixer waits only on the master output; other outputs are skipped only if they are stuck at twice their target.
- One `potato-mixer` thread pulls one `BLOCK` (256 frames) per active input, mixes with a copy of the graph, and pushes one block per active output.
- Mixing is gated: inputs are read only when a full block is queued, and outputs are filled only while they hold less than 30 ms. This bounds latency.
- An input still short of a full block 20 ms after the others is marked stale and played as silence (not drained) until it holds a full block again. An output still full after 100 ms is marked stale and skipped until it drains. One dead device or network stream, in or out, cannot freeze the mix. Stall transitions are logged.
- The mixer sleeps by parking; every audio callback and VBAN receiver unparks it when it moves data. (Polling with `sleep(500 us)` starved a 96 kHz output: a Windows sleep can last several milliseconds or more.) Outputs keep 30 ms queued (`out_target`), enough for one WASAPI or CoreAudio period plus jitter.

## DSP (`potato-core::dsp`)

Signal path per block: strip input -> gate -> compressor -> tone (bass/mid/treble) -> color ->
modulation (chorus) -> strip gain/mute/solo/position -> routing sum -> bus tone -> bus EQ (4 bands)
-> bus gain/mute -> limiter -> clamp [-1, 1]. Dynamics are linked across channels; the limiter also
keeps the stereo fold-down (front + back) under its ceiling.

- Tone: low shelf 120 Hz, peak 1 kHz (Q 0.8), high shelf 6 kHz, ±12 dB.
- Color panel (x, y in -1..1): x tilts the spectrum (low shelf 400 Hz -6x dB, high shelf
  2.5 kHz +6x dB); y adds or removes body (peak 250 Hz, 6y dB).
- Modulation panel: a stereo chorus, 12 ms delay swept by up to 6 ms; x sets the rate
  (0.15-3 Hz), y the depth and mix (-1 = off, the default); the sides run a quarter cycle apart.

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
- `preset.vban_in` feeds a strip (first two channels, mono on both sides); `preset.vban_out` sends a bus folded to stereo (or mono for 1 channel). `preset.bind_ip` picks the network adapter. Details and test numbers: `docs/network.md`.
- Session rate is the devices' rate, or 48 kHz for a VBAN-only session.

## Known ceilings (deliberate)

| Ceiling | Consequence | Upgrade path |
|---|---|---|
| Hermite resampling | Images/aliasing around -40..-60 dB near Nyquist when converting rates (pure drift is transparent) | Windowed-sinc (`rubato`) |
| VBAN streams must match the session rate | Other rates are flagged and ignored | Resample per stream like devices |
| f32 device formats only | Other formats error at start | Convert in the callback |
| Inputs use their first two channels | Multichannel inputs are not mixed down | Per-device channel map |
| Shared graph behind a `Mutex`, copied per block | Negligible for 8x8, but not lock-free | Triple-buffer or arc-swap |

## Desktop integration (`potato-ui`, Windows)

- `winaudio.rs`: apps playing sound from WASAPI session managers on every output (volume, mute,
  peak), per-app output device through Windows' `AudioPolicyConfig` factory (undocumented; the
  interface IID pins the method layout, so a mismatch fails the cast rather than calling the
  wrong method).
- `media.rs`: now playing and transport via `GlobalSystemMediaTransportControlsSessionManager`.
- Global shortcuts: `tauri-plugin-global-shortcut`; presses are queued as events the UI polls.
- `remote.rs`: phone remote over HTTP on the LAN (tiny_http). A random 128-bit token travels in
  the QR code and is checked in constant time on every API call; bodies are capped at 64 KB.
  Media and per-app actions run in Rust; mixer actions are forwarded to the UI, which owns the session.
- `room.rs`: opt-in room controls for the remote. Monitor power (VCP 0xD6 = 4, never 5: hard-off
  drops the monitor from Windows), brightness (0x10) and input (0x60) through dxva2; system volume
  through the default endpoint; Bluetooth through the Win32 Bluetooth API (connect/disconnect switch
  the device's audio/HID services) and WinRT Radios; other PCs through `ssh -o BatchMode=yes <alias> <command>`
  with the alias checked and the command set on the PC (the phone only sends an index).
- `discover.rs`: UDP 6990 question/answer between OpenPotato PCs (name, VBAN port).
- `firewall.rs`: one inbound program rule; adding it raises one UAC prompt.
