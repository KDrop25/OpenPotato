//! Adaptive resampling between a device's clock and the session clock.
//! Converts nominal rate differences (44.1 kHz device in a 48 kHz session) and tracks drift:
//! the step is nudged so the device's ring buffer stays near a target fill.
//! ponytail: 4-point Hermite interpolation (images/aliasing around -40..-60 dB near Nyquist on
//! rate conversion; transparent for pure drift). Swap in a windowed-sinc (rubato) if needed.

/// Largest correction applied for drift: ±0.5 % (real devices drift ~0.01 %).
const MAX_CORR: f64 = 0.005;
/// Correction per unit of relative fill error.
const GAIN: f64 = 0.002;
/// Smoothing of the measured fill, per callback.
const SMOOTH: f64 = 0.05;

/// Resamples frames of `C` channels.
pub struct Resampler<const C: usize> {
    nominal: f64,
    pos: f64,
    h: [[f32; 4]; C],
    fill: f64,
    target: f64,
    adaptive: bool,
}

fn hermite(h: &[f32; 4], t: f32) -> f32 {
    let c1 = 0.5 * (h[2] - h[0]);
    let c2 = h[0] - 2.5 * h[1] + 2.0 * h[2] - 0.5 * h[3];
    let c3 = 0.5 * (h[3] - h[0]) + 1.5 * (h[1] - h[2]);
    ((c3 * t + c2) * t + c1) * t + h[1]
}

impl<const C: usize> Resampler<C> {
    /// `nominal`: source samples per produced sample (source rate / produced rate).
    /// `target`: ring fill (samples) to hold when `adaptive`.
    pub fn new(nominal: f64, target: usize, adaptive: bool) -> Self {
        Resampler {
            nominal,
            pos: 0.0,
            h: [[0.0; 4]; C],
            fill: target as f64,
            target: target as f64,
            adaptive,
        }
    }

    /// Call once per callback with the ring's current fill. Too full means the ring's
    /// producer is ahead, so the step grows; the sign works for input and output rings alike
    /// (input: we produce into the ring, larger step = fewer samples; output: we consume
    /// from it, larger step = more samples taken).
    pub fn observe(&mut self, ring_fill: usize) {
        self.fill += (ring_fill as f64 - self.fill) * SMOOTH;
    }

    fn step(&self) -> f64 {
        if !self.adaptive {
            return self.nominal;
        }
        let err = (self.fill - self.target) / self.target;
        self.nominal * (1.0 + (err * GAIN).clamp(-MAX_CORR, MAX_CORR))
    }

    fn shift(&mut self, frame: [f32; C]) {
        for (h, x) in self.h.iter_mut().zip(frame) {
            *h = [h[1], h[2], h[3], x];
        }
    }

    fn at(&self, t: f32) -> [f32; C] {
        std::array::from_fn(|c| hermite(&self.h[c], t))
    }

    /// Push one source frame; `out` receives the produced frames now due (0 or more).
    pub fn push(&mut self, frame: [f32; C], mut out: impl FnMut([f32; C])) {
        self.shift(frame);
        let step = self.step();
        while self.pos < 1.0 {
            out(self.at(self.pos as f32));
            self.pos += step;
        }
        self.pos -= 1.0;
    }

    /// Produce one frame, pulling source frames as needed.
    pub fn pull(&mut self, mut src: impl FnMut() -> [f32; C]) -> [f32; C] {
        while self.pos >= 1.0 {
            self.shift(src());
            self.pos -= 1.0;
        }
        let y = self.at(self.pos as f32);
        self.pos += self.step();
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_is_passthrough() {
        let mut r = Resampler::<1>::new(1.0, 100, false);
        let mut got = vec![];
        for k in 0..10 {
            r.push([k as f32], |[y]| got.push(y));
        }
        assert_eq!(got, [0., 0., 0., 1., 2., 3., 4., 5., 6., 7.]); // 2-sample delay
    }

    #[test]
    fn converts_rate_and_keeps_a_sine() {
        // 1 kHz at 44.1 kHz -> 48 kHz: right count, same tone.
        let mut r = Resampler::<2>::new(44_100.0 / 48_000.0, 100, false);
        let mut got = vec![];
        for k in 0..44_100 {
            let x = (2.0 * std::f32::consts::PI * 1000.0 * k as f32 / 44_100.0).sin();
            r.push([x, -x], |[y, z]| {
                assert_eq!(y, -z); // channels stay independent
                got.push(y)
            });
        }
        assert!((got.len() as i64 - 48_000).abs() <= 2, "{}", got.len());
        let err = got[1000..47_000]
            .iter()
            .enumerate()
            .map(|(k, y)| {
                let t = (k + 1000) as f32 - 2.0 * 48_000.0 / 44_100.0; // the 2-sample delay
                (y - (2.0 * std::f32::consts::PI * 1000.0 * t / 48_000.0).sin()).abs()
            })
            .fold(0.0, f32::max);
        assert!(err < 0.01, "{err}");
    }

    /// A 44.1 kHz output device whose clock runs 300 ppm fast, fed by a 48 kHz session:
    /// over 10 minutes the ring neither runs dry nor grows.
    #[test]
    fn tracks_drift_on_an_output() {
        let target = 1440;
        let mut r = Resampler::<4>::new(48_000.0 / 44_100.0, target, true);
        let (mut ring, mut produced, mut consumed) = (target as f64, 0.0f64, 0.0f64);
        let (mut lo, mut hi) = (f64::MAX, 0.0f64);
        let period = 441; // device asks for 10 ms at a time
        let dev_rate = 44_100.0 * 1.0003;
        for cb in 0..(600.0 * dev_rate / period as f64) as usize {
            // session side produced since last callback
            let now = (cb + 1) as f64 * period as f64 / dev_rate;
            let due = now * 48_000.0 - produced;
            ring += due.floor();
            produced += due.floor();
            r.observe(ring as usize);
            for _ in 0..period {
                r.pull(|| {
                    ring -= 1.0;
                    consumed += 1.0;
                    [0.0; 4]
                });
            }
            if cb > 3000 {
                (lo, hi) = (lo.min(ring), hi.max(ring));
            }
        }
        assert!(lo > 0.0 && hi < 2.0 * target as f64, "ring {lo}..{hi}");
    }
}
