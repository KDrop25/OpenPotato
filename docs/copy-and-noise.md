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
