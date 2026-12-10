# Copy settings and output noise control

## Copy settings
Open an input's or output's menu (⋮) and choose **Copy settings…**. Pick what to copy, tick the inputs and
outputs to copy to, check the preview line, and press Copy. A toast offers **Undo** for 12 seconds.

- Input to input, output to output: everything below that exists on both.
- Input to output (or back): only volume and mute, tone, loudness and shortcut groups.
- Parts: volume and mute, bass/mid/treble, loudness, gate and compressor, colour/modulation/position,
  outputs it feeds and the volume on each (per-output app volume), jitter buffer (network inputs only),
  network send quality and channels (where both send), EQ, noise gate and hiss filter, limiter, shortcut groups.
- Never copied: name, colour tag, device, stream name or address, solo, and routes that would echo.
- Windows' own per-app volume sliders are system state, not part of a preset, so they are not copied.
- Saved with the preset like any other change.

## White noise on an output
Open an output's details (sliders icon). Two controls help with hiss on speakers:

- **Silence when idle (noise gate).** While only noise is left on the output, it fades to digital silence
  (fade-out 20 ms to 2 s) and opens within 2 ms of real sound. **Learn noise floor** listens for 2 seconds
  with nothing playing and sets the threshold about 6 dB above it.
- **Reduce hiss.** A high-frequency cut (start 2 to 16 kHz, 0 to 40 dB) that turns the highs down.

Limit: OpenPotato only controls the digital signal. Hiss made by the speaker's own amplifier or DAC is
analog, so the gate helps only when the speaker goes quiet on digital silence (many USB ones do) or when the
noise comes from something routed to the output. If it does not, use the hiss filter.

## Rearranging inputs and outputs
Every input and output has a grab handle (six dots), in Easy and in Advanced mode.

- Drag it with the mouse, a finger or a pen. A dashed marker shows where the card will land, and the
  window scrolls when you drag near its edge.
- Keyboard: focus the handle, then Alt+Up/Down (Alt+Left/Right in Advanced) moves the card at once. Or press
  Space to pick it up, move it with the arrows, press Space to drop it, or Esc to put it back. A screen
  reader announces the new position.
- One order is shared by Easy and Advanced mode and saved with the preset. It is display only: input and
  output numbers (In 1, A2, B1), routing, shortcuts and the engine do not change, and the routing view stays
  in number order. The phone remote lists them in the same order. New inputs and outputs (including streams
  the network listener adds) go at the end.

## Other behaviour worth knowing
- **Audio on at launch.** Settings > General > "Turn audio on when OpenPotato opens" (on by default).
- **Advanced mode width.** The window is at least 1100 px wide in Advanced mode (640 px in Easy).
- **One stream, one input.** A network stream plays on exactly one input: the most specific entry wins (a
  stream name beats "every stream", a sender beats "any sender"). Adding a stream that is already taken reuses
  the existing input, and duplicate entries in older presets are merged when they load.
- **Removing an app input while audio plays** now stops the engine holding its virtual cable first and retries
  the removal; if Windows still refuses, the reason is shown and the input is removed anyway.
- **Installing or updating** while OpenPotato is open: the installer asks it to quit, then ends what is left.
  If something it cannot end is still running (usually an app started as administrator), it names it and offers
  to close it as administrator.
- Downloads carry the version: `OpenPotato-Setup-<version>.exe`, with `SHA256SUMS.txt` in the release.
