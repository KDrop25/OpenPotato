# OpenPotato design

Clean-room mixer inspired by the public feature set of VoiceMeeter Potato. Nothing here
is derived from VB-Audio binaries, drivers, or copied code.

## Layers

| Crate | Role |
|---|---|
| `potato-core` | Mixer model (`Graph`, `Strip`, `Bus`), routing matrix, solo/mute/gain, block mixing, `Preset` (serde JSON). No I/O, no threads. |
| `potato-io` | cpal device streams, one ring buffer per device, a mixer thread, peak meters. |
| `potato-vban` | VBAN audio packets (encode, decode, UDP send/recv). |
| `potato-cli` | Headless: `devices`, `preset-template`, `run <preset>`, `vban-tone <ip:port> <name>`. |
| `potato-ui` | Tauri shell + plain HTML/JS frontend in `crates/potato-ui/ui`. |

## Topology

- 8 strips (inputs): 5 hardware + 3 virtual. Each strip reads channel 0 of one input device.
- 8 buses (outputs): `A1..A5` (hardware) and `B1..B3` (virtual). Each bus writes mono to every channel of one output device.
- Routing matrix: `strip.routes[bus]`. Solo: if any strip is soloed, only soloed strips are audible.
- Bus output is clamped to [-1, 1].

## Threads and buffers

- Device callbacks only move samples between the device and a `ringbuf` (4096 frames).
- One `potato-mixer` thread pulls one `BLOCK` (256 frames) per active input, mixes with a copy of the graph, and pushes one block per active output.
- Mixing is gated: inputs are read only when a full block is queued, and outputs are filled only while they hold fewer than 1024 frames (about 21 ms). This bounds latency.

## Known ceilings (deliberate)

| Ceiling | Consequence | Upgrade path |
|---|---|---|
| All devices must share one sample rate | Mismatch is an error at start | Add `rubato` SRC per device |
| f32 device formats only | Other formats error at start | Convert in the callback |
| Mono capture (channel 0), mono fan-out | No stereo or pan | Stereo strips + pan law |
| No drift compensation | Slow overrun/underrun clicks over long runs | Adaptive resampling on fill level |
| Shared graph behind a `Mutex`, copied per block | Negligible for 8x8, but not lock-free | Triple-buffer or arc-swap |
