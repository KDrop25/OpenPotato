//! Per-strip dynamics (gate, compressor), tone, color and modulation (chorus); per-bus tone,
//! EQ and limiter. Stereo strips and 4-channel buses; dynamics are linked across channels.
//! Textbook DSP: RBJ "Audio EQ Cookbook" biquads and feed-forward peak envelope followers.
//! Config types live in the `Graph` (Copy, serde); runtime state lives in `Processor`.
use crate::{Graph, BUSES, IN_CH, OUT_CH, STRIPS};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn lin_to_db(x: f32) -> f32 {
    20.0 * (x.abs() + 1e-9).log10()
}

/// One-pole smoothing coefficient for a time constant in ms (0 ms = instant).
fn coef(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * rate)).exp()
    }
}

/// Peak envelope follower step with separate attack and release coefficients.
fn follow(env: &mut f32, x: f32, att: f32, rel: f32) {
    let c = if x > *env { att } else { rel };
    *env = x + (*env - x) * c;
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Gate {
    pub enabled: bool,
    pub threshold_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for Gate {
    fn default() -> Self {
        Gate {
            enabled: false,
            threshold_db: -50.0,
            attack_ms: 1.0,
            release_ms: 100.0,
        }
    }
}

/// Per-output hiss filter: cuts everything above `cutoff_hz` by `cut_db` (a high shelf), which takes
/// the white noise of a cheap amplifier or DAC down without muting the sound.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hiss {
    pub enabled: bool,
    pub cutoff_hz: f32,
    pub cut_db: f32,
}

impl Default for Hiss {
    fn default() -> Self {
        Hiss {
            enabled: false,
            cutoff_hz: 8000.0,
            cut_db: 12.0,
        }
    }
}

impl Hiss {
    fn band(&self) -> Band {
        Band {
            kind: BandKind::HighShelf,
            freq: self.cutoff_hz,
            gain_db: -self.cut_db.clamp(0.0, 40.0),
            q: 0.707,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Comp {
    pub enabled: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Default for Comp {
    fn default() -> Self {
        Comp {
            enabled: false,
            threshold_db: -20.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            makeup_db: 0.0,
        }
    }
}

/// Bass / mid / treble in dB (-12..+12).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tone {
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
}

impl Tone {
    fn bands(&self) -> Option<[Band; 3]> {
        let t = |g: f32| g.clamp(-12.0, 12.0);
        (*self != Tone::default()).then(|| {
            [
                Band {
                    kind: BandKind::LowShelf,
                    freq: 120.0,
                    gain_db: t(self.bass),
                    q: 0.707,
                },
                Band {
                    kind: BandKind::Peak,
                    freq: 1000.0,
                    gain_db: t(self.mid),
                    q: 0.8,
                },
                Band {
                    kind: BandKind::HighShelf,
                    freq: 6000.0,
                    gain_db: t(self.treble),
                    q: 0.707,
                },
            ]
        })
    }
}

/// A point on a 2D panel; both axes -1..1, centre = neutral.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Xy {
    pub x: f32,
    pub y: f32,
}

impl Xy {
    /// Color panel as filters: x tilts dark..bright around 1 kHz, y thins/warms the low mids.
    fn color_bands(&self) -> Option<[Band; 3]> {
        let (x, y) = (self.x.clamp(-1.0, 1.0), self.y.clamp(-1.0, 1.0));
        (x != 0.0 || y != 0.0).then(|| {
            [
                Band {
                    kind: BandKind::LowShelf,
                    freq: 400.0,
                    gain_db: -6.0 * x,
                    q: 0.707,
                },
                Band {
                    kind: BandKind::HighShelf,
                    freq: 2500.0,
                    gain_db: 6.0 * x,
                    q: 0.707,
                },
                Band {
                    kind: BandKind::Peak,
                    freq: 250.0,
                    gain_db: 6.0 * y,
                    q: 0.7,
                },
            ]
        })
    }
}

/// Modulation panel (chorus): x speed slow..fast, y depth (-1 = off .. 1 = deep).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Modulation {
    pub x: f32,
    pub y: f32,
}

impl Default for Modulation {
    fn default() -> Self {
        Modulation { x: 0.0, y: -1.0 }
    }
}

/// Stereo chorus: a 12 ms delay swept by up to 6 ms, the two sides a quarter cycle apart.
struct Chorus {
    line: [Vec<f32>; IN_CH],
    w: usize,
    phase: f32,
}

impl Chorus {
    fn new(rate: f32) -> Self {
        let n = (0.05 * rate) as usize + 4;
        Chorus {
            line: [vec![0.0; n], vec![0.0; n]],
            w: 0,
            phase: 0.0,
        }
    }

    fn run(&mut self, m: Modulation, rate: f32, ch: [&mut [f32]; IN_CH]) {
        let depth = (m.y.clamp(-1.0, 1.0) + 1.0) / 2.0;
        if depth <= 0.0 {
            return;
        }
        let hz = 0.15 * 20f32.powf((m.x.clamp(-1.0, 1.0) + 1.0) / 2.0); // 0.15..3 Hz
        let (base, sweep, mix) = (0.012 * rate, 0.006 * rate * depth, 0.5 * depth);
        let n = self.line[0].len();
        let [l, r] = ch;
        for k in 0..l.len().min(r.len()) {
            for (c, x) in [(0usize, &mut l[k]), (1, &mut r[k])] {
                self.line[c][self.w] = *x;
                let lfo = (2.0 * PI * (self.phase + 0.25 * c as f32)).sin();
                let d = base + sweep * 0.5 * (1.0 + lfo);
                let pos = (self.w as f32 - d).rem_euclid(n as f32);
                let (i, f) = (pos as usize % n, pos.fract());
                let wet = self.line[c][i] * (1.0 - f) + self.line[c][(i + 1) % n] * f;
                *x = *x * (1.0 - mix) + wet * mix;
            }
            self.w = (self.w + 1) % n;
            self.phase = (self.phase + hz / rate).fract();
        }
    }
}

/// Run `bands` through one channel's filters, in series.
fn filter(fs: &mut [Biquad], bands: &[Band], rate: f32, buf: &mut [f32]) {
    for (f, band) in fs.iter_mut().zip(bands) {
        f.configure(band, rate);
        for x in buf.iter_mut() {
            *x = f.tick(*x);
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum BandKind {
    LowShelf,
    Peak,
    HighShelf,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Eq {
    pub enabled: bool,
    pub bands: [Band; 4],
}

impl Default for Eq {
    fn default() -> Self {
        let b = |kind, freq, q| Band {
            kind,
            freq,
            gain_db: 0.0,
            q,
        };
        Eq {
            enabled: false,
            bands: [
                b(BandKind::LowShelf, 100.0, 0.707),
                b(BandKind::Peak, 500.0, 1.0),
                b(BandKind::Peak, 2000.0, 1.0),
                b(BandKind::HighShelf, 8000.0, 0.707),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Limiter {
    pub enabled: bool,
    pub ceiling_db: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter {
            enabled: false,
            ceiling_db: -1.0,
        }
    }
}

/// Loudness boost: `db` of gain (0..+12) into a peak limiter at `LOUDNESS_CEILING_DB`, so the
/// input or output gets louder without clipping. Off by default.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Loudness {
    pub enabled: bool,
    pub db: f32,
}

impl Default for Loudness {
    fn default() -> Self {
        Loudness {
            enabled: false,
            db: 6.0,
        }
    }
}

impl Loudness {
    /// Linear drive gain when on, else None.
    pub fn drive(&self) -> Option<f32> {
        self.enabled.then(|| db_to_lin(self.db.clamp(0.0, 12.0)))
    }
}

pub const LOUDNESS_CEILING_DB: f32 = -1.0;
const LIMITER_RELEASE_MS: f32 = 50.0;

/// Peak limiter over linked channels: instant attack (the envelope is never below |x|, so
/// |x| * ceil / env <= ceil) and `rel` release. `fold` also keeps a 4-channel bus's stereo
/// fold-down (front + back) under the ceiling.
fn limit(env: &mut f32, chans: &mut [&mut [f32]], ceil: f32, rel: f32, fold: bool) {
    let n = chans.iter().map(|c| c.len()).min().unwrap_or(0);
    for k in 0..n {
        let mut level = chans.iter().fold(0.0f32, |m, c| m.max(c[k].abs()));
        if fold {
            level = level
                .max((chans[0][k] + chans[2][k]).abs())
                .max((chans[1][k] + chans[3][k]).abs());
        }
        follow(env, level, 0.0, rel);
        if *env > ceil {
            let g = ceil / *env;
            for c in chans.iter_mut() {
                c[k] *= g;
            }
        }
    }
}

/// Transposed direct form II biquad; coefficients rebuilt only when its band changes.
#[derive(Clone, Copy, Default)]
struct Biquad {
    band: Option<Band>,
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn configure(&mut self, band: &Band, rate: f32) {
        if self.band.as_ref() == Some(band) {
            return;
        }
        self.band = Some(*band);
        let a = 10f32.powf(band.gain_db / 40.0);
        let w0 = 2.0 * PI * band.freq.clamp(10.0, 0.45 * rate) / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * band.q.max(0.1));
        let sa = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match band.kind {
            BandKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            BandKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sa),
                (a + 1.0) + (a - 1.0) * cos + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sa,
            ),
            BandKind::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - sa),
                (a + 1.0) - (a - 1.0) * cos + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - sa,
            ),
        };
        (self.b0, self.b1, self.b2, self.a1, self.a2) =
            (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0);
    }

    fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// DSP runtime state for one session. Not thread-shared: owned by the mixer thread.
pub struct Processor {
    rate: f32,
    gate_env: [f32; STRIPS],
    gate_gain: [f32; STRIPS],
    comp_env: [f32; STRIPS],
    strip_tone: [[[Biquad; 3]; IN_CH]; STRIPS],
    strip_color: [[[Biquad; 3]; IN_CH]; STRIPS],
    chorus: Vec<Chorus>,
    bus_tone: [[[Biquad; 3]; OUT_CH]; BUSES],
    eq: [[[Biquad; 4]; OUT_CH]; BUSES],
    hiss: [[[Biquad; 1]; OUT_CH]; BUSES],
    bus_gate_env: [f32; BUSES],
    bus_gate_gain: [f32; BUSES],
    lim_env: [f32; BUSES],
    strip_lim_env: [f32; STRIPS],
}

impl Processor {
    pub fn new(rate: u32) -> Self {
        let r = rate as f32;
        Processor {
            rate: r,
            gate_env: [0.0; STRIPS],
            gate_gain: [0.0; STRIPS],
            comp_env: [0.0; STRIPS],
            strip_tone: Default::default(),
            strip_color: Default::default(),
            chorus: (0..STRIPS).map(|_| Chorus::new(r)).collect(),
            bus_tone: Default::default(),
            eq: Default::default(),
            hiss: Default::default(),
            bus_gate_env: [0.0; BUSES],
            bus_gate_gain: [0.0; BUSES],
            lim_env: [0.0; BUSES],
            strip_lim_env: [0.0; STRIPS],
        }
    }

    /// One block. `inputs[i * IN_CH + c]` / `outputs[b * OUT_CH + c]` as in `Graph::mix`.
    /// Strips: gate -> compressor -> tone -> color -> modulation, in place; then the mix
    /// (gain, routing, position); then per bus: tone -> EQ -> gain/mute -> limiter -> clamp.
    /// With every processor at its default this produces exactly what `Graph::mix` does.
    pub fn run(&mut self, g: &Graph, inputs: &mut [&mut [f32]], outputs: &mut [&mut [f32]]) {
        let r = self.rate;
        for (i, pair) in inputs.chunks_mut(IN_CH).enumerate().take(STRIPS) {
            let s = &g.strips[i];
            let [l, rr] = pair else { continue };
            let n = l.len().min(rr.len());
            if s.gate.enabled {
                let (att, rel) = (coef(s.gate.attack_ms, r), coef(s.gate.release_ms, r));
                let thr = db_to_lin(s.gate.threshold_db);
                for k in 0..n {
                    follow(&mut self.gate_env[i], l[k].abs().max(rr[k].abs()), 0.0, rel);
                    let target = if self.gate_env[i] >= thr { 1.0 } else { 0.0 };
                    follow(&mut self.gate_gain[i], target, att, rel);
                    l[k] *= self.gate_gain[i];
                    rr[k] *= self.gate_gain[i];
                }
            }
            if s.comp.enabled {
                let (att, rel) = (coef(s.comp.attack_ms, r), coef(s.comp.release_ms, r));
                let slope = 1.0 - 1.0 / s.comp.ratio.max(1.0);
                for k in 0..n {
                    follow(&mut self.comp_env[i], l[k].abs().max(rr[k].abs()), att, rel);
                    let over = lin_to_db(self.comp_env[i]) - s.comp.threshold_db;
                    let reduction = if over > 0.0 { over * slope } else { 0.0 };
                    let gain = db_to_lin(s.comp.makeup_db - reduction);
                    l[k] *= gain;
                    rr[k] *= gain;
                }
            }
            for (bands, state) in [
                (s.tone.bands(), &mut self.strip_tone[i]),
                (s.color.color_bands(), &mut self.strip_color[i]),
            ] {
                if let Some(bands) = bands {
                    filter(&mut state[0], &bands, r, l);
                    filter(&mut state[1], &bands, r, rr);
                }
            }
            self.chorus[i].run(s.modulation, r, [&mut l[..], &mut rr[..]]);
            if let Some(drive) = s.loudness.drive() {
                for x in l.iter_mut().chain(rr.iter_mut()) {
                    *x *= drive;
                }
                let ceil = db_to_lin(LOUDNESS_CEILING_DB);
                limit(&mut self.strip_lim_env[i], &mut [&mut l[..], &mut rr[..]], ceil, coef(LIMITER_RELEASE_MS, r), false);
            }
        }
        let views: Vec<&[f32]> = inputs.iter().map(|b| &**b).collect();
        g.sum_into(&views, outputs);
        for (b, chans) in outputs.chunks_mut(OUT_CH).enumerate().take(BUSES) {
            let bus = &g.buses[b];
            let gain = if bus.mute { 0.0 } else { bus.gain * bus.loudness.drive().unwrap_or(1.0) };
            let tone = bus.tone.bands();
            for (c, out) in chans.iter_mut().enumerate() {
                if let Some(bands) = &tone {
                    filter(&mut self.bus_tone[b][c], bands, r, out);
                }
                if bus.eq.enabled {
                    filter(&mut self.eq[b][c], &bus.eq.bands, r, out);
                }
                for x in out.iter_mut() {
                    *x *= gain;
                }
                if bus.hiss.enabled {
                    filter(&mut self.hiss[b][c], &[bus.hiss.band()], r, out);
                }
            }
            // Noise gate: while nothing but noise is left on this output it fades to silence,
            // and opens again within `attack_ms` of real sound.
            if bus.gate.enabled {
                let (att, rel) = (coef(bus.gate.attack_ms, r), coef(bus.gate.release_ms, r));
                let thr = db_to_lin(bus.gate.threshold_db);
                for k in 0..chans.first().map_or(0, |c| c.len()) {
                    let m = chans.iter().fold(0.0f32, |m, c| m.max(c[k].abs()));
                    follow(&mut self.bus_gate_env[b], m, 0.0, rel);
                    let target = if self.bus_gate_env[b] >= thr { 1.0 } else { 0.0 };
                    follow(&mut self.bus_gate_gain[b], target, att, rel);
                    for c in chans.iter_mut() {
                        c[k] *= self.bus_gate_gain[b];
                    }
                }
            }
            if g.limiting(b) {
                // Loudness alone promises no clipping, so it limits at its own ceiling at most.
                let ceil_db = match bus.limiter.enabled || bus.auto_limit {
                    true => bus.limiter.ceiling_db,
                    false => LOUDNESS_CEILING_DB,
                };
                let ceil_db = if bus.loudness.enabled { ceil_db.min(LOUDNESS_CEILING_DB) } else { ceil_db };
                limit(&mut self.lim_env[b], chans, db_to_lin(ceil_db), coef(LIMITER_RELEASE_MS, r), true);
            }
            for out in chans.iter_mut() {
                for x in out.iter_mut() {
                    *x = x.clamp(-1.0, 1.0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 256;

    fn sine(freq: f32, amp: f32, secs: f32) -> Vec<f32> {
        let n = (RATE as f32 * secs) as usize;
        (0..n)
            .map(|k| amp * (2.0 * PI * freq * k as f32 / RATE as f32).sin())
            .collect()
    }

    /// Feed `signal` into both channels of strip 1 (routed to bus A1) block by block; return
    /// bus A1's left output folded to stereo (front L + back L).
    fn process(g: &Graph, signal: &[f32]) -> Vec<f32> {
        process_lr(g, signal).0
    }

    fn process_lr(g: &Graph, signal: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut p = Processor::new(RATE);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for chunk in signal.chunks(BLOCK) {
            let mut ins: Vec<Vec<f32>> = vec![vec![0.0; chunk.len()]; STRIPS * IN_CH];
            ins[0].copy_from_slice(chunk);
            ins[1].copy_from_slice(chunk);
            let mut outs: Vec<Vec<f32>> = vec![vec![0.0; chunk.len()]; BUSES * OUT_CH];
            let mut in_refs: Vec<&mut [f32]> = ins.iter_mut().map(|v| v.as_mut_slice()).collect();
            let mut out_refs: Vec<&mut [f32]> = outs.iter_mut().map(|v| v.as_mut_slice()).collect();
            p.run(g, &mut in_refs, &mut out_refs);
            left.extend(
                outs[0]
                    .iter()
                    .zip(&outs[2])
                    .map(|(a, b)| crate::fold(*a, *b)),
            );
            right.extend(
                outs[1]
                    .iter()
                    .zip(&outs[3])
                    .map(|(a, b)| crate::fold(*a, *b)),
            );
        }
        (left, right)
    }

    fn routed() -> Graph {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g
    }

    /// Peak of the last 20 ms (steady state).
    fn tail_peak(v: &[f32]) -> f32 {
        crate::peak(&v[v.len() - (RATE as usize / 50)..])
    }

    #[test]
    fn disabled_dsp_matches_plain_mix() {
        let mut g = routed();
        g.strips[0].gain = 0.7;
        g.buses[0].gain = 1.3;
        let sig = sine(440.0, 0.5, 0.05);
        let got = process(&g, &sig);
        let want: Vec<f32> = sig
            .iter()
            .map(|x| (x * 0.7 * 1.3).clamp(-1.0, 1.0))
            .collect();
        assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn peaking_eq_boosts_centre_and_leaves_far_band() {
        let mut g = routed();
        g.buses[0].eq.enabled = true;
        g.buses[0].eq.bands[2] = Band {
            kind: BandKind::Peak,
            freq: 1000.0,
            gain_db: 6.0,
            q: 1.0,
        };
        let centre = tail_peak(&process(&g, &sine(1000.0, 0.25, 0.5)));
        assert!(
            (centre / 0.25 - db_to_lin(6.0)).abs() < 0.02,
            "centre gain {}",
            centre / 0.25
        );
        let far = tail_peak(&process(&g, &sine(50.0, 0.25, 0.5)));
        assert!((far / 0.25 - 1.0).abs() < 0.03, "far gain {}", far / 0.25);
    }

    #[test]
    fn low_shelf_cuts_lows_and_passes_highs() {
        let mut g = routed();
        g.buses[0].eq.enabled = true;
        g.buses[0].eq.bands[0] = Band {
            kind: BandKind::LowShelf,
            freq: 200.0,
            gain_db: -12.0,
            q: 0.707,
        };
        let low = tail_peak(&process(&g, &sine(30.0, 0.5, 0.5))) / 0.5;
        assert!(
            (lin_to_db(low) + 12.0).abs() < 1.0,
            "low {} dB",
            lin_to_db(low)
        );
        let high = tail_peak(&process(&g, &sine(5000.0, 0.5, 0.2))) / 0.5;
        assert!(lin_to_db(high).abs() < 0.3, "high {} dB", lin_to_db(high));
    }

    #[test]
    fn compressor_reaches_static_gain_curve() {
        // Threshold -20 dB, ratio 4: a 0 dBFS level is 20 dB over, reduced by 15 dB.
        let mut g = routed();
        g.strips[0].comp = Comp {
            enabled: true,
            ..Comp::default()
        };
        let out = process(&g, &vec![1.0; RATE as usize / 2]);
        let last = *out.last().unwrap();
        assert!((last - db_to_lin(-15.0)).abs() < 0.005, "got {last}");
    }

    /// Output gate: a noise floor under the threshold is silenced, real sound passes at full level,
    /// and the gate opens again right after the noise.
    #[test]
    fn output_gate_removes_idle_noise_and_passes_sound() {
        let mut g = routed();
        g.buses[0].gate = Gate {
            enabled: true,
            threshold_db: -50.0,
            attack_ms: 2.0,
            release_ms: 100.0,
        };
        let hiss: Vec<f32> = sine(7_000.0, 0.001, 1.0); // -60 dB: under the threshold
        assert!(tail_peak(&process(&g, &hiss)) < 1e-5, "idle noise gated");
        let mut sig = hiss.clone();
        sig.extend(sine(1_000.0, 0.5, 0.5));
        let out = process(&g, &sig);
        assert!(tail_peak(&out) > 0.45, "sound passes: {}", tail_peak(&out));
        // Sound, then silence with noise under it: the gate closes again.
        let mut sig = sine(1_000.0, 0.5, 0.3);
        sig.extend(sine(7_000.0, 0.001, 1.0));
        assert!(tail_peak(&process(&g, &sig)) < 1e-5, "closes after the sound");
        // Off by default: the same noise passes untouched.
        assert!(tail_peak(&process(&routed(), &hiss)) > 5e-4);
    }

    /// Hiss filter: highs go down by `cut_db`, the body of the sound stays.
    #[test]
    fn hiss_filter_cuts_highs_not_the_body() {
        let mut g = routed();
        g.buses[0].hiss = Hiss {
            enabled: true,
            cutoff_hz: 6_000.0,
            cut_db: 18.0,
        };
        let high = tail_peak(&process(&g, &sine(14_000.0, 0.5, 0.5)));
        let low = tail_peak(&process(&g, &sine(500.0, 0.5, 0.5)));
        assert!(high < 0.5 * db_to_lin(-14.0), "highs cut: {high}");
        assert!(low > 0.48, "body kept: {low}");
    }

    #[test]
    fn gate_mutes_below_threshold_and_opens_above() {
        let mut g = routed();
        g.strips[0].gate = Gate {
            enabled: true,
            threshold_db: -40.0,
            ..Gate::default()
        };
        let quiet = tail_peak(&process(&g, &sine(1000.0, db_to_lin(-60.0), 0.5)));
        assert!(quiet < 1e-6, "quiet passed {quiet}");
        let loud = tail_peak(&process(&g, &sine(1000.0, 0.3, 0.5)));
        assert!((loud - 0.3).abs() < 0.005, "loud {loud}");
    }

    #[test]
    fn tone_controls_shape_lows_mids_highs() {
        let mut g = routed();
        g.strips[0].tone = Tone {
            bass: 6.0,
            mid: -6.0,
            treble: 0.0,
        };
        let gain_db = |f: f32| lin_to_db(tail_peak(&process(&g, &sine(f, 0.1, 0.5))) / 0.1);
        assert!((gain_db(40.0) - 6.0).abs() < 0.7, "bass {}", gain_db(40.0));
        assert!(
            (gain_db(1000.0) + 6.0).abs() < 0.7,
            "mid {}",
            gain_db(1000.0)
        );
        g.strips[0].tone = Tone {
            treble: -9.0,
            ..Tone::default()
        };
        let gain_db = |f: f32| lin_to_db(tail_peak(&process(&g, &sine(f, 0.1, 0.5))) / 0.1);
        assert!(
            (gain_db(15000.0) + 9.0).abs() < 1.0,
            "treble {}",
            gain_db(15000.0)
        );
        assert!(
            gain_db(100.0).abs() < 0.3,
            "lows untouched {}",
            gain_db(100.0)
        );
    }

    #[test]
    fn color_tilts_and_bus_tone_works() {
        let mut g = routed();
        g.strips[0].color = Xy { x: 1.0, y: 0.0 }; // bright
        let db = |g: &Graph, f: f32| lin_to_db(tail_peak(&process(g, &sine(f, 0.1, 0.5))) / 0.1);
        assert!(db(&g, 8000.0) > 4.0 && db(&g, 60.0) < -4.0);
        let mut g = routed();
        g.buses[0].tone.bass = -12.0;
        assert!(db(&g, 40.0) < -10.0 && db(&g, 3000.0).abs() < 0.5);
    }

    #[test]
    fn modulation_off_is_bypass_and_on_changes_the_signal() {
        let sig = sine(440.0, 0.3, 0.3);
        let mut g = routed();
        assert_eq!(process(&g, &sig), sig); // default modulation = off
        g.strips[0].modulation = Modulation { x: 0.0, y: 1.0 };
        let (l, r) = process_lr(&g, &sig);
        assert!(l.iter().zip(&sig).any(|(a, b)| (a - b).abs() > 0.01));
        assert!(l.iter().zip(&r).any(|(a, b)| (a - b).abs() > 0.001)); // stereo, not mono
        assert!(crate::peak(&l) < 0.35);
    }

    #[test]
    fn position_pans_hard_left() {
        let mut g = routed();
        g.strips[0].position = Xy { x: -1.0, y: 0.0 };
        let (l, r) = process_lr(&g, &sine(440.0, 0.3, 0.05));
        assert!(crate::peak(&l) > 0.29 && crate::peak(&r) == 0.0);
    }

    #[test]
    fn limiter_holds_the_ceiling() {
        let mut g = routed();
        g.buses[0].limiter = Limiter {
            enabled: true,
            ceiling_db: -6.0,
        };
        let out = process(&g, &sine(200.0, 1.0, 0.3));
        let ceil = db_to_lin(-6.0);
        assert!(out.iter().all(|x| x.abs() <= ceil + 1e-6));
        assert!(crate::peak(&out) > ceil * 0.95); // limits, does not just mute
    }

    #[test]
    fn boosted_route_is_limited_unless_protection_is_off() {
        let mut g = routed();
        g.strips[0].route_db[0] = 12.0;
        let ceil = db_to_lin(-1.0);
        let out = process(&g, &sine(200.0, 0.5, 0.3)); // 0.5 * 3.98 would clip
        assert!(out.iter().all(|x| x.abs() <= ceil + 1e-6), "peak {}", crate::peak(&out));
        g.buses[0].auto_limit = false;
        assert!(crate::peak(&process(&g, &sine(200.0, 0.5, 0.3))) > 0.99, "unprotected clips");
    }

    #[test]
    fn loudness_is_louder_and_never_over_its_ceiling() {
        let mut g = routed();
        g.buses[0].auto_limit = false;
        g.strips[0].loudness = Loudness { enabled: true, db: 12.0 };
        let quiet = sine(200.0, 0.05, 0.3);
        assert!(crate::peak(&process(&g, &quiet)) > 0.18, "quiet input gets ~+12 dB");
        let out = process(&g, &sine(200.0, 0.9, 0.3));
        assert!(crate::peak(&out) <= db_to_lin(LOUDNESS_CEILING_DB) + 1e-6);
        let mut g = routed();
        g.buses[0].auto_limit = false;
        g.buses[0].loudness = Loudness { enabled: true, db: 12.0 };
        let out = process(&g, &sine(200.0, 0.9, 0.3));
        assert!(crate::peak(&out) <= db_to_lin(LOUDNESS_CEILING_DB) + 1e-6);
    }
}
