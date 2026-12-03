//! Per-strip dynamics (gate, compressor) and per-bus EQ and limiter.
//! Textbook DSP: RBJ "Audio EQ Cookbook" biquads and feed-forward peak envelope followers.
//! Config types live in the `Graph` (Copy, serde); runtime state lives in `Processor`.
use crate::{Graph, BUSES, STRIPS};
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

const LIMITER_RELEASE_MS: f32 = 50.0;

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
    eq: [[Biquad; 4]; BUSES],
    lim_env: [f32; BUSES],
}

impl Processor {
    pub fn new(rate: u32) -> Self {
        Processor {
            rate: rate as f32,
            gate_env: [0.0; STRIPS],
            gate_gain: [0.0; STRIPS],
            comp_env: [0.0; STRIPS],
            eq: [[Biquad::default(); 4]; BUSES],
            lim_env: [0.0; BUSES],
        }
    }

    /// One block: strip dynamics in place on `inputs`, then mix, then per-bus
    /// EQ -> gain/mute -> limiter -> clamp into `outputs`. With every processor disabled
    /// this produces exactly what `Graph::mix` does.
    pub fn run(&mut self, g: &Graph, inputs: &mut [&mut [f32]], outputs: &mut [&mut [f32]]) {
        let r = self.rate;
        for (i, buf) in inputs.iter_mut().enumerate().take(STRIPS) {
            let s = &g.strips[i];
            if s.gate.enabled {
                let (att, rel) = (coef(s.gate.attack_ms, r), coef(s.gate.release_ms, r));
                let thr = db_to_lin(s.gate.threshold_db);
                for x in buf.iter_mut() {
                    follow(&mut self.gate_env[i], x.abs(), 0.0, rel);
                    let target = if self.gate_env[i] >= thr { 1.0 } else { 0.0 };
                    follow(&mut self.gate_gain[i], target, att, rel);
                    *x *= self.gate_gain[i];
                }
            }
            if s.comp.enabled {
                let (att, rel) = (coef(s.comp.attack_ms, r), coef(s.comp.release_ms, r));
                let slope = 1.0 - 1.0 / s.comp.ratio.max(1.0);
                for x in buf.iter_mut() {
                    follow(&mut self.comp_env[i], x.abs(), att, rel);
                    let over = lin_to_db(self.comp_env[i]) - s.comp.threshold_db;
                    let reduction = if over > 0.0 { over * slope } else { 0.0 };
                    *x *= db_to_lin(s.comp.makeup_db - reduction);
                }
            }
        }
        let views: Vec<&[f32]> = inputs.iter().map(|b| &**b).collect();
        g.sum_into(&views, outputs);
        for (b, out) in outputs.iter_mut().enumerate().take(BUSES) {
            let bus = &g.buses[b];
            if bus.eq.enabled {
                for (f, band) in self.eq[b].iter_mut().zip(&bus.eq.bands) {
                    f.configure(band, r);
                    for x in out.iter_mut() {
                        *x = f.tick(*x);
                    }
                }
            }
            let gain = if bus.mute { 0.0 } else { bus.gain };
            for x in out.iter_mut() {
                *x *= gain;
            }
            if bus.limiter.enabled {
                let ceil = db_to_lin(bus.limiter.ceiling_db);
                let rel = coef(LIMITER_RELEASE_MS, r);
                for x in out.iter_mut() {
                    // Instant attack: the envelope is never below |x|, so |x| * ceil / env <= ceil.
                    follow(&mut self.lim_env[b], x.abs(), 0.0, rel);
                    if self.lim_env[b] > ceil {
                        *x *= ceil / self.lim_env[b];
                    }
                }
            }
            for x in out.iter_mut() {
                *x = x.clamp(-1.0, 1.0);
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

    /// Feed `signal` into strip 1 (routed to bus A1) block by block; return bus A1's output.
    fn process(g: &Graph, signal: &[f32]) -> Vec<f32> {
        let mut p = Processor::new(RATE);
        let mut out_all = Vec::with_capacity(signal.len());
        for chunk in signal.chunks(BLOCK) {
            let mut ins: Vec<Vec<f32>> = vec![vec![0.0; chunk.len()]; STRIPS];
            ins[0].copy_from_slice(chunk);
            let mut outs: Vec<Vec<f32>> = vec![vec![0.0; chunk.len()]; BUSES];
            let mut in_refs: Vec<&mut [f32]> = ins.iter_mut().map(|v| v.as_mut_slice()).collect();
            let mut out_refs: Vec<&mut [f32]> = outs.iter_mut().map(|v| v.as_mut_slice()).collect();
            p.run(g, &mut in_refs, &mut out_refs);
            out_all.extend_from_slice(&outs[0]);
        }
        out_all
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
}
