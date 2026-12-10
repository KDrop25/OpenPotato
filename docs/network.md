# Network audio (VBAN)

OpenPotato sends and receives audio over a LAN with VBAN (public spec, revision 13): UDP, a
28-byte header, uncompressed PCM. Any VBAN-capable app can be on the other end.

## Using it

In the app, open **Network**:

- **Incoming stream**: pick the strip it feeds, the UDP port (default 6980), and optionally the
  stream name and the sender's IP (empty = accept any). A stream can feed any strip that has no
  device assigned.
- **Every stream, each as its own input** (`auto: true` in `vban_in`; **Listen for all streams** in
  Advanced, **Everything arriving here** in Easy): one listener per port instead of one named
  stream. See "One input per source" below.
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

Windows blocks incoming network audio, discovery and the phone remote until OpenPotato is allowed.
The app shows an **Allow OpenPotato** button (Network view, phone remote dialog, first-run setup):
one Windows admin prompt adds an inbound rule for OpenPotato on Private networks, and removes any
old Block rule Windows created if its own prompt was dismissed. If the current network is marked
Public, the button offers to include it (tick it only on a network you trust, or mark the network
Private in Windows Settings).

### Finding streams and PCs

- **Find incoming streams** listens on the VBAN port for 1.5 s and lists every stream being sent
  to this PC; **Add** turns one into an input.
- **OpenPotato PCs on this network** broadcasts a question on UDP 6990; every OpenPotato with
  "Let other PCs find this one" on answers with its name and VBAN port. **Send my audio here**
  creates an outgoing stream to it; **Listen to this PC** listens for everything that PC sends,
  each source as its own input. The other PC adds the matching side the same way.
- **Network adapter** (`preset.bind_ip`): bind all network audio, scans and the phone remote to
  one adapter (for example the wired LAN, not a VPN). Empty = all adapters.

## One input per source

A stream's name (16 bytes) is how a receiver tells sources apart. So each outgoing stream is named
after its source ("Spotify", "Desktop audio"; " 2", " 3" if two share a name) and not after the PC.
Streams a mix is sent from (a bus) keep the PC's name. Presets saved by older versions, where
every stream carried the PC name, are renamed on load.

On the receiving PC an automatic listener gives each new (sender IP, stream name) a free input
with no restart (`net.rs`: free strips become slots; the first packet of a new stream claims one).
Each input then has its own meter, volume, mute, EQ, routing and jitter buffer. The app saves every
claim as an ordinary named `vban_in` entry (`name`, `from`) and labels the input with the stream
name (`name · sender-ip` when that label is taken), so a restart binds the same input again and its
settings stay. Named entries always win over the listener, and a plain VBAN sender (VoiceMeeter,
VBAN Talkie) just shows up as one input named after its stream. Inputs whose source goes quiet turn
grey ("No audio") but stay, with their settings; remove one to free the input. There are 8 inputs
in all; a stream that finds none free is listed under the inputs ("No free input for …") and
dropped until one is removed. Listening for everything from a PC replaces an older "any stream"
input from it, which would otherwise take every packet.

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
- **Jitter buffer**: `jitter_ms` (default 60) of audio is held before a stream starts playing,
  and again after each dropout. It adapts: every stall (the buffer ran dry after a gap) makes it
  20 ms deeper, up to 200 ms, and after 10 s without a stall it gives back 5 ms at a time, down
  to `jitter_ms`. The stream's stats show the buffer in force as "target". With an audio device in the session, that much stays queued and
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

## Phone remote: QR link and relay

The QR code holds `https://openpotato.vyskatech.com/rc#k=<key>&l=<lan ip:port>&t=<token>`.
- **Android app installed**: the link is a verified App Link (`site/.well-known/assetlinks.json`),
  so it opens the app. The app loads `http://<l>/?t=<t>` from the PC over the LAN, and falls back
  to the `/rc` page through the relay when the PC can't be reached (other network, mobile data).
- **No app**: the browser opens `/rc` (the same `crates/potato-ui/remote/index.html`, copied there
  by the Website workflow). An HTTPS page can't call `http://192.168…` (mixed content, Chrome's
  local network checks), so it talks to the PC through the relay (`relay/`, a Cloudflare Worker
  with one Durable Object per room at `openpotato-relay.vyskatech.com`).

Security of the relay path (`remote.rs`, `relay/src/index.js`):
- The PC keeps a 64-byte pairing secret. Phones get its first 32 bytes, `k`, in the link's
  `#fragment`, which browsers never send to a server. The room id is `SHA-256("op-room" ‖ k)`, so
  the relay can't recover `k`.
- Each request and reply is AES-256-GCM sealed under `k` with a random nonce and a direction tag
  (`req`/`res`). The relay only passes ciphertext on, so it can neither read nor forge commands.
- Requests carry an id and a timestamp. The PC drops anything more than 5 minutes off, or an id it
  has already answered (replays).
- The PC joins with a password derived from the whole secret, which phones never see. The room
  keeps a hash of it from first use, so a phone can't pose as the PC.
- "New link" in the Phone remote dialog makes a new token and secret, so every paired phone must
  scan again.
- The relay limits frames to 64 KiB and 8 phones per room, and caps the rate per room.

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
