# Virtual devices

## What works today: existing virtual cables

Besides its own cable driver (below), OpenPotato uses virtual cables that are already installed:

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

## Own driver (Windows, test build)

`driver/cable` is a virtual cable driver: one speaker endpoint and one microphone endpoint,
both 48 kHz 16-bit stereo. Whatever apps play into the speaker ("OpenPotato Virtual Cable")
comes out of the microphone. Auto-assign picks it up like any other cable.

- Based on Microsoft's `SimpleAudioSample` from Windows-driver-samples (MS-PL, see
  `driver/cable/LICENSE-MS-PL.txt`; those files stay under MS-PL). Not derived from VB-Audio.
- Changes: device names and hardware ID `ROOT\OpenPotatoCable`, a 16-bit microphone format,
  and a loopback ring in `Source/Main/minwavertstream.cpp` (`LoopPut`, `LoopTake`): render
  writes into it, capture reads from it, 20 ms prime, 60 ms cap (older audio dropped), silence
  and re-prime on underrun. Nonpaged, spin-locked.
- Ceilings: one cable per driver, one fixed format, no drift correction (both streams run off
  the same clock, so drift is near zero).

### Build

Needs Visual Studio 2022 Build Tools with the "Windows Driver Kit" component
(`Component.Microsoft.Windows.DriverKit.BuildTools`). The WDK itself comes from NuGet:

    cd driver
    nuget restore packages.config -PackagesDirectory packages
    msbuild cable\SimpleAudioSample.sln -p:Configuration=Release -p:Platform=x64 -p:SpectreMitigation=false

Output: `driver/cable/x64/Release/package/` (`.sys`, `.inf`, `.cat`), signed with the WDK's
self-made test certificate (`driver/cable/x64/Release/package.cer`).

The app ships a copy of that package in `crates/potato-ui/driver/` (tracked, bundled as a
Tauri resource next to `OpenPotato.exe`). **After rebuilding the driver, copy the three files
there again** (`copy driver\cable\x64\Release\package\* crates\potato-ui\driver\`) or the
installer keeps shipping the old build.

### What the installer and the app do

- The installer runs `OpenPotato.exe --install-system`: if Windows is in test mode and the
  driver is not in the driver store yet, it adds the bundled package (`pnputil /add-driver
  ... /install`) and creates the Desktop and Mic cables in the same elevated run (one admin
  prompt, plus Windows' own "install this driver software?" prompt, because the test
  certificate is not trusted). With test mode off it skips the driver and cables quietly.
- No certificate is imported anywhere: a shipped test root would be trusted on every PC.
- Settings › PC sound (and the first-run setup's PC sound step) shows the driver status:
  Installed, Not installed (with **Install driver**), or Can't load because test mode is off
  (with the steps to turn it on and the anti-cheat warning). Making a cable without the
  driver opens the same guide, and retries after installing.
- The uninstaller removes the cables and the OpenPotato driver package. A test certificate
  that `tools\install-driver.ps1` trusted on a development PC stays; `tools\uninstall-driver.ps1`
  removes it.

### Install for testing (changes boot settings, read first)

Windows loads this driver only in test-signing mode, because it is not signed by Microsoft.
The staged procedure, with its current state, is in `docs/driver-test-state.md`. In short:

1. Turn Secure Boot off in the UEFI/BIOS setup (test-signing cannot be enabled while it is on).
   If BitLocker is on, have the recovery key ready first.
2. Admin PowerShell: `bcdedit /set testsigning on`, then reboot. A "Test Mode" watermark appears.
3. `tools\install-driver.ps1` (asks for admin; trusts the test certificate and installs).
4. Check it: `potato-cli loopback-test "<cable speaker>" "<cable microphone>"` plays 1 s of
   -40 dBFS noise into the cable and checks the recording matches (it refuses non-virtual devices).

Anti-cheat software (for example Call of Duty's Ricochet, Valorant's Vanguard) may refuse to
run, or flag the PC, while test-signing is on. To go back:

    tools\uninstall-driver.ps1        # removes the driver and the test certificate
    tools\revert-testsigning.ps1      # bcdedit /set testsigning off; then reboot
    # then turn Secure Boot back on in the BIOS

A kernel driver bug can crash Windows; a VM is the safer place to test.

### Cables per app, Desktop audio and default devices

The driver supports any number of cables: each is its own device (`ROOT\OpenPotatoCable`) with
its own loopback buffer, so cables never hear each other (tested: -40 dBFS noise into one cable,
peak 0.0 on another).

- **Add input > App** creates a cable named after the app ("Speakers (OpenPotato Spotify)",
  one Windows admin prompt), points the app's output at it (Windows remembers this per app) and
  records the cable on an input. Removing the input removes the cable.
- **Desktop audio** and **To apps** use two cables, "OpenPotato Desktop" and "OpenPotato Mic".
  With the user's consent (first-run setup or adding Desktop audio), OpenPotato makes the
  Desktop cable the Windows default playback device and the Mic cable the default recording
  device, for the Default and Communications roles. The previous devices are saved
  (`%APPDATA%\OpenPotato\previous-defaults.json`) and put back by Settings > Restore, by removing
  those inputs, and by the uninstaller.
- While Desktop audio is the default, PC sound only plays while OpenPotato runs; setup offers
  "Start OpenPotato when I sign in" for that reason.
- Cable helpers: `OpenPotato.exe --cable create <name>... | remove <instance>...` (run elevated
  by the app itself) and `OpenPotato.exe --restore-defaults`.

## System devices and per-app cables

- **At install** (`OpenPotato.exe --install-system`, run by the NSIS post-install hook, one
  admin prompt) two cables are created: **OpenPotato Desktop** becomes Windows' default playback
  device for all roles, so everything the PC plays arrives as the *Desktop audio* input (In 6);
  **OpenPotato Mic** becomes the default recording device, fed by the *To apps* output (B1). The
  previous defaults are saved; uninstall (`--uninstall-system`) puts them back and removes every
  OpenPotato cable. Without the driver the step does nothing and the app's setup explains.
- **Per-app cables**: adding an app as an input creates "OpenPotato <app>" and moves the app onto
  it (what VoiceMeeter users do by hand with VB-Cable C/D and the volume mixer). Windows makes a
  newly added audio device the default by itself; the elevated helper snapshots every default
  (playback and recording, three roles) before creating and puts back any that changed.
- If Windows' default later stops being OpenPotato's (a new headset, a manual change), the Desktop
  audio / To apps card shows where sound goes now, with a **Fix** button.
- `OpenPotato.exe --defaults` (debug build, console) prints the current defaults.
- A cable's Windows name can be changed from its card (Name and colour, "Also rename its Windows
  device"): `--cable rename <instance> <name>`, one admin prompt; only OpenPotato cables.

## Own drivers: shipping


| Platform | What it takes | Blocker |
|---|---|---|
| Windows | Done as a test build (above). | Distribution needs Microsoft attestation signing through Partner Center, which requires an EV code-signing certificate (paid, yearly, tied to a verified company identity). Local testing needs test-signing mode (`bcdedit /set testsigning on`), which weakens the machine's security and needs a reboot. A kernel driver bug blue-screens the machine, so this belongs in a VM. |
| macOS | User-space AudioServerPlugIn (HAL plug-in), like BlackHole. | Needs a Mac to build and test, and an Apple Developer ID (paid, yearly) to sign and notarize it. |
| Linux | No driver needed: PipeWire/PulseAudio null sinks are virtual devices. | cpal's ALSA backend only sees ALSA PCMs (`default`, `pipewire`), not individual PipeWire sinks, so per-sink routing needs a PipeWire-native or JACK backend in `potato-io`. Not built, and not testable on the Windows dev machine. |

Until one of these lands, the recommended setup is VB-Cable (Windows), BlackHole (macOS),
or a PipeWire null sink selected as the system default (Linux).
