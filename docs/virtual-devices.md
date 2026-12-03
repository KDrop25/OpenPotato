# Virtual devices

## What works today: existing virtual cables

OpenPotato does not ship a driver. It uses virtual cables that are already installed:

- `potato-cli cables` (and the UI's **Auto-assign virtual cables** button) find cables: a
  virtual-looking driver that appears as both an output and an input, paired by the driver
  name in `Endpoint (Driver)`, or by identical names (macOS BlackHole style).
- Auto-assign fills empty virtual strips (In 6-8, which capture a cable) and virtual buses
  (B1-B3, which play into a cable), alternating, never reusing a cable or overwriting a choice.
- VoiceMeeter's own VAIO devices are skipped: they only pass audio while VoiceMeeter runs.

Verified on Windows 11 with VB-Cable C (96 kHz): a VBAN tone played into `CABLE-C Input`
and captured from `CABLE-C Output` arrived intact (1126-1127 of ~1125 expected packets,
375 packets/s, no gaps, over 4 runs). WASAPI reports roughly one capture discontinuity per
second on that cable even with nothing writing to it; that is the cable, not the engine.

Do not route a cable's capture back into the same cable: that is a zero-slack feedback loop
and it glitches (it also howls in any mixer).

## Own drivers: blocked

| Platform | What it takes | Blocker |
|---|---|---|
| Windows | Kernel-mode WaveRT driver, e.g. adapted from Microsoft's SysVAD sample (MS-PL), built with the WDK. | Distribution needs Microsoft attestation signing through Partner Center, which requires an EV code-signing certificate (paid, yearly, tied to a verified company identity). Local testing needs test-signing mode (`bcdedit /set testsigning on`), which weakens the machine's security and needs a reboot. A kernel driver bug blue-screens the machine, so this belongs in a VM. |
| macOS | User-space AudioServerPlugIn (HAL plug-in), like BlackHole. | Needs a Mac to build and test, and an Apple Developer ID (paid, yearly) to sign and notarize it. |
| Linux | No driver needed: PipeWire/PulseAudio null sinks are virtual devices. | cpal's ALSA backend only sees ALSA PCMs (`default`, `pipewire`), not individual PipeWire sinks, so per-sink routing needs a PipeWire-native or JACK backend in `potato-io`. Not built, and not testable on the Windows dev machine. |

Until one of these lands, the recommended setup is VB-Cable (Windows), BlackHole (macOS),
or a PipeWire null sink selected as the system default (Linux).
