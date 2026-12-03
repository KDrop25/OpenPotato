# Network audio (VBAN)

OpenPotato sends and receives audio over a LAN with VBAN (public spec, revision 13): UDP, a
28-byte header, uncompressed PCM. Any VBAN-capable app can be on the other end.

## Using it

In the app, open **Network**:

- **Incoming stream**: pick the strip it feeds, the UDP port (default 6980), and optionally the
  stream name and the sender's IP (empty = accept any). A stream can feed any strip that has no
  device assigned.
- **Outgoing stream**: pick the bus to send, the destination `ip:port`, a stream name (16 bytes
  max), the format (int16 halves the bandwidth; float32 is lossless), and channels (the bus is mono
  and is copied to every channel; 2 suits stereo receivers).
- **Discover**: listens on a port for 1.5 s and lists the streams heard there, with one click to add
  one. While a session runs, streams arriving on its ports are listed too.
- Streams are saved in presets (`vban_in`, `vban_out`). Presets from older versions load with the
  defaults below.

Each stream shows its state (waiting, live, timeout, wrong sample rate, send error), packets,
lost and late packets, jitter, buffered audio, bitrate and a level meter.

### Windows firewall

Windows blocks unsolicited incoming UDP by default. The first time OpenPotato listens, Windows
may ask whether to allow it on private networks; allow it. To add the rule by hand (admin
PowerShell):

    New-NetFirewallRule -DisplayName "OpenPotato VBAN" -Direction Inbound -Protocol UDP -LocalPort 6980 -Action Allow -Profile Private

Sending needs no rule.

## How receiving works

- One socket and thread per local port; each packet goes to every stream whose name and sender
  match. Multichannel streams are downmixed to mono (strips are mono).
- **Formats**: int16, int24, int32, float32 and float64 PCM are decoded. 8-bit, 10/12-bit packed and
  the compressed codecs are rejected.
- **Reordering**: packets are put back in counter order. While a packet is missing, up to 3 later
  ones wait for it; past that it is counted as lost. Gaps of up to 4 packets are filled with
  silence so timing is kept; longer gaps are skipped. A packet that arrives after its slot was given
  up, or a duplicate, is counted as late and dropped. A counter jump of more than 1024 means the
  sender restarted, and the stream resyncs.
- **Jitter buffer**: `jitter_ms` (default 20) of audio is held before a stream starts playing,
  and again after each dropout. With an audio device in the session, that much stays queued and
  absorbs network jitter. A network-only session has no device clock: the mixer runs as packets
  arrive, so the buffer only delays the start.
- **Timeouts**: no packet for 500 ms marks the stream timed out; the strip plays silence (the
  mixer's stall handling) and the stream re-primes when packets return.
- **Jitter** is the RFC 3550 interarrival estimate: arrival spacing minus the audio the packets
  carried, smoothed over 16 packets.
- **Sample rate**: a stream must match the session rate (the devices' rate, or 48 kHz). Other
  rates are shown as "wrong sample rate" and dropped. No resampling yet.

## How sending works

After each mixed block (256 frames), the bus is sent from the mixer thread, split into as many
packets as the 1436-byte data limit needs (float32 stereo: 179 frames per packet). A failed send
is counted and shown; it never stops the mix.

## Verification

- `potato-io` test `two_engines_vban_chain_loopback`: a 600-packet stream paced in real time goes
  source -> engine A -> int16 stereo VBAN -> engine B -> float32 VBAN -> listener, on localhost.
  Typical result: 600 of 600 packets, 0 lost, 0 late, 0 counter gaps, per-packet latency p50 0.3 ms,
  p99 0.5 ms (the first packets wait for the 20 ms prefill), jitter about 0.25 ms.
- Unit tests for reordering, loss, duplicates, restart and counter wrap, and for each format.
- Manual three-process test: `potato-cli vban-tone` -> `potato-cli run`
  (A) -> `potato-cli run` (B) -> a Python listener: 563 packets sent, 562 out (the final half block
  cannot fill a mix block), 0 lost, 0 late, 0 gaps, the 1 kHz tone intact.
- Not tested: interop with VoiceMeeter or other VBAN apps (needs a stream set up in that app), and
  a real network between two PCs.

## Not done (cheap to add later)

- No mDNS. VBAN itself has no discovery; the port scan above covers the common case.
- No resampling or clock-drift correction between machines (see the known ceilings in DESIGN.md).
- Per-stream sample rate and VBAN text/serial sub-protocols are not supported.
