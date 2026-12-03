//! Virtual-cable self-test: play a quiet known signal into a cable's playback end, record its
//! capture end, and check the recording is the same signal. Refuses non-virtual playback
//! devices, so it can never play on real speakers.
use crate::{cable_key, f32_config, find, is_virtual, Res};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

/// Test signal level: -40 dBFS pseudo-noise.
const LEVEL: f32 = 0.01;

#[derive(Debug, Serialize)]
pub struct LoopbackReport {
    pub rate: u32,
    /// Delay from playback to capture (approximate: both streams start together).
    pub latency_ms: f32,
    /// Normalized correlation of the recording with the signal; 1.0 = identical.
    pub correlation: f32,
    /// Level of the recording relative to the signal.
    pub gain_db: f32,
    pub captured_frames: usize,
    /// Peak heard on the `other` capture device meanwhile (cross-talk check), if one was given.
    pub other_peak: Option<f32>,
}

/// Deterministic pseudo-noise (LCG), so the recording can be matched sample by sample.
fn noise(n: usize) -> Vec<f32> {
    let mut s = 0x1234_5678u32;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * LEVEL
        })
        .collect()
}

/// Find where `reference` sits in `captured` (searching lags `from..to`) and how well it
/// matches there. Returns (lag, correlation, gain_db).
fn align(reference: &[f32], captured: &[f32], from: usize, to: usize) -> Option<(usize, f32, f32)> {
    let probe = &reference[..reference.len() / 4];
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
    let last = captured.len().checked_sub(reference.len())?;
    let lag = (from..=to.min(last))
        .max_by(|&a, &b| dot(probe, &captured[a..]).total_cmp(&dot(probe, &captured[b..])))?;
    let got = &captured[lag..lag + reference.len()];
    let (rr, gg) = (dot(reference, reference), dot(got, got));
    let corr = dot(reference, got) / (rr * gg).sqrt().max(f32::MIN_POSITIVE);
    Some((lag, corr, 10.0 * (gg / rr).log10()))
}

/// `other`: another cable's capture end, recorded at the same time; it should stay silent.
pub fn loopback_test(playback: &str, capture: &str, other: Option<&str>) -> Res<LoopbackReport> {
    if !is_virtual(cable_key(playback)) {
        return Err(format!(
            "{playback:?} does not look like a virtual cable; refusing to play into it"
        )
        .into());
    }
    let host = cpal::default_host();
    let out_dev = find(host.output_devices()?, playback)?;
    let in_dev = find(host.input_devices()?, capture)?;
    let ocfg = f32_config(out_dev.default_output_config()?)?;
    let icfg = f32_config(in_dev.default_input_config()?)?;
    if ocfg.sample_rate != icfg.sample_rate {
        return Err(format!(
            "cable ends run at {} Hz and {} Hz; set both to the same rate",
            ocfg.sample_rate, icfg.sample_rate
        )
        .into());
    }
    let rate = ocfg.sample_rate;
    let (och, ich) = (ocfg.channels as usize, icfg.channels as usize);

    let lead = rate as usize / 2; // silence first, so capture is running when the signal starts
    let signal = Arc::new(noise(rate as usize));
    let pos = Arc::new(AtomicUsize::new(0));
    let rec = Arc::new(Mutex::new(Vec::<f32>::new()));

    let (sig, p) = (signal.clone(), pos.clone());
    let out = out_dev.build_output_stream(
        ocfg,
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            for frame in data.chunks_exact_mut(och) {
                let i = p.fetch_add(1, Ordering::Relaxed);
                frame.fill(
                    i.checked_sub(lead)
                        .and_then(|k| sig.get(k))
                        .copied()
                        .unwrap_or(0.0),
                );
            }
        },
        |e| eprintln!("playback error: {e}"),
        None,
    )?;
    let r = rec.clone();
    let inp = in_dev.build_input_stream(
        icfg,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            r.lock()
                .unwrap()
                .extend(data.chunks_exact(ich).map(|f| f[0])); // ponytail: lock in a test-only callback
        },
        |e| eprintln!("capture error: {e}"),
        None,
    )?;
    let other_peak = Arc::new(Mutex::new(0.0f32));
    let other_stream = match other {
        None => None,
        Some(name) => {
            let dev = find(host.input_devices()?, name)?;
            let cfg = f32_config(dev.default_input_config()?)?;
            let pk = other_peak.clone();
            let s = dev.build_input_stream(
                cfg,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let m = data.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                    let mut p = pk.lock().unwrap();
                    *p = p.max(m);
                },
                |e| eprintln!("other capture error: {e}"),
                None,
            )?;
            s.play()?;
            Some(s)
        }
    };
    inp.play()?;
    out.play()?;
    thread::sleep(Duration::from_millis(2500)); // lead 0.5 s + signal 1 s + 1 s for latency
    drop((out, inp, other_stream));

    let captured = rec.lock().unwrap().clone();
    let (lag, correlation, gain_db) = align(&signal, &captured, 0, captured.len())
        .ok_or("recording too short: the capture device delivered too little audio")?;
    Ok(LoopbackReport {
        rate,
        latency_ms: (lag as f32 - lead as f32) * 1000.0 / rate as f32,
        correlation,
        gain_db,
        captured_frames: captured.len(),
        other_peak: other.map(|_| *other_peak.lock().unwrap()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_finds_delay_and_match() {
        let sig = noise(4800);
        let mut cap = vec![0.0; 10_000];
        for (k, s) in sig.iter().enumerate() {
            cap[1234 + k] = s * 0.5; // delayed by 1234 frames, 6 dB quieter
        }
        let (lag, corr, gain) = align(&sig, &cap, 0, cap.len()).unwrap();
        assert_eq!(lag, 1234);
        assert!(corr > 0.999, "{corr}");
        assert!((gain + 6.02).abs() < 0.05, "{gain}");
        let other = noise(10_000)[5000..].to_vec(); // unrelated audio does not match
        let (_, corr, _) = align(&sig, &[other.clone(), other].concat(), 0, 10_000).unwrap();
        assert!(corr.abs() < 0.2, "{corr}");
    }

    #[test]
    fn refuses_real_speakers() {
        assert!(loopback_test("Speakers (2- USB-UAC AP)", "x", None).is_err());
    }
}
