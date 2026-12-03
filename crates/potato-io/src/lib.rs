//! Host audio engine: cpal streams <-> ring buffers <-> mixer thread.
//! Ceilings (see docs/DESIGN.md): all devices must share one sample rate (no SRC),
//! f32 device formats only, mono capture (channel 0), mono fan-out on output,
//! no drift compensation (input overrun drops samples, output underrun plays silence).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use potato_core::{peak, Graph, Preset, BUSES, STRIPS};
use ringbuf::{traits::*, HeapCons, HeapProd, HeapRb};
use serde::Serialize;
use std::{
    array,
    error::Error,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub const BLOCK: usize = 256;
const RING: usize = 4096; // ~85 ms at 48 kHz per device
const OUT_TARGET: usize = 1024; // keep ~21 ms queued per output

/// State shared between the UI/CLI thread and the mixer thread.
pub struct Shared {
    pub graph: Mutex<Graph>,
    strip_peak: [AtomicU32; STRIPS],
    bus_peak: [AtomicU32; BUSES],
}

impl Shared {
    pub fn new(graph: Graph) -> Self {
        Shared {
            graph: Mutex::new(graph),
            strip_peak: array::from_fn(|_| AtomicU32::new(0)),
            bus_peak: array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    /// Peak levels since the previous call, linear 0..1 (above 1 means clipping upstream).
    pub fn take_peaks(&self) -> ([f32; STRIPS], [f32; BUSES]) {
        let take = |a: &AtomicU32| f32::from_bits(a.swap(0, Ordering::Relaxed));
        (
            array::from_fn(|i| take(&self.strip_peak[i])),
            array::from_fn(|i| take(&self.bus_peak[i])),
        )
    }
}

fn note_peak(a: &AtomicU32, v: f32) {
    // Non-negative f32 bit patterns order the same as their values, so fetch_max works.
    a.fetch_max(v.to_bits(), Ordering::Relaxed);
}

#[derive(Serialize)]
pub struct DeviceList {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// Human-readable device name (cpal 0.18 moved this under `description()`).
fn dev_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|desc| desc.name().to_string())
}

pub fn list_devices() -> Res<DeviceList> {
    let host = cpal::default_host();
    let inputs = host.input_devices()?.filter_map(|d| dev_name(&d)).collect();
    let outputs = host.output_devices()?.filter_map(|d| dev_name(&d)).collect();
    Ok(DeviceList { inputs, outputs })
}

fn find(mut devs: impl Iterator<Item = cpal::Device>, name: &str) -> Res<cpal::Device> {
    devs.find(|d| dev_name(d).as_deref() == Some(name))
        .ok_or_else(|| format!("no such device: {name}").into())
}

/// Accept only f32 configs at one shared rate; returns the stream config.
fn f32_config(sc: cpal::SupportedStreamConfig, rate: &mut Option<u32>) -> Res<cpal::StreamConfig> {
    if sc.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("device format {:?} unsupported (need F32)", sc.sample_format()).into());
    }
    let cfg: cpal::StreamConfig = sc.into();
    match *rate {
        None => *rate = Some(cfg.sample_rate),
        Some(r) if r != cfg.sample_rate => {
            return Err(format!("sample rate mismatch: {r} Hz vs {} Hz (no resampling yet)", cfg.sample_rate).into());
        }
        _ => {}
    }
    Ok(cfg)
}

/// A running session. Dropping it stops the mixer and all device streams.
pub struct Engine {
    running: Arc<AtomicBool>,
    mixer: Option<JoinHandle<()>>,
    _streams: Vec<cpal::Stream>,
}

impl Engine {
    pub fn start(shared: Arc<Shared>, preset: &Preset) -> Res<Engine> {
        let host = cpal::default_host();
        let mut rate: Option<u32> = None;
        let mut streams = Vec::new();
        let mut ins: [Option<HeapCons<f32>>; STRIPS] = array::from_fn(|_| None);
        let mut outs: [Option<HeapProd<f32>>; BUSES] = array::from_fn(|_| None);

        for (i, name) in preset.inputs.iter().enumerate() {
            let Some(name) = name else { continue };
            let dev = find(host.input_devices()?, name)?;
            let cfg = f32_config(dev.default_input_config()?, &mut rate)?;
            let ch = cfg.channels as usize;
            let (mut prod, cons) = HeapRb::<f32>::new(RING).split();
            ins[i] = Some(cons);
            let stream = dev.build_input_stream(
                cfg,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    for frame in data.chunks_exact(ch) {
                        let _ = prod.try_push(frame[0]);
                    }
                },
                |e| eprintln!("input error: {e}"),
                None,
            )?;
            stream.play()?;
            streams.push(stream);
        }

        for (b, name) in preset.outputs.iter().enumerate() {
            let Some(name) = name else { continue };
            let dev = find(host.output_devices()?, name)?;
            let cfg = f32_config(dev.default_output_config()?, &mut rate)?;
            let ch = cfg.channels as usize;
            let (prod, mut cons) = HeapRb::<f32>::new(RING).split();
            outs[b] = Some(prod);
            let stream = dev.build_output_stream(
                cfg,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    for frame in data.chunks_exact_mut(ch) {
                        frame.fill(cons.try_pop().unwrap_or(0.0));
                    }
                },
                |e| eprintln!("output error: {e}"),
                None,
            )?;
            stream.play()?;
            streams.push(stream);
        }

        let running = Arc::new(AtomicBool::new(true));
        let mixer = {
            let (running, shared) = (running.clone(), shared.clone());
            thread::Builder::new()
                .name("potato-mixer".into())
                .spawn(move || mix_loop(&shared, &running, ins, outs))?
        };
        Ok(Engine { running, mixer: Some(mixer), _streams: streams })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.mixer.take() {
            let _ = h.join();
        }
    }
}

/// Pull one block per active input, mix with the current graph, push one block per active output.
/// Gated so inputs are never read without a full block and outputs never grow past OUT_TARGET.
fn mix_loop(
    shared: &Shared,
    running: &AtomicBool,
    mut ins: [Option<HeapCons<f32>>; STRIPS],
    mut outs: [Option<HeapProd<f32>>; BUSES],
) {
    let mut in_bufs = [[0.0f32; BLOCK]; STRIPS];
    let mut out_bufs = [[0.0f32; BLOCK]; BUSES];
    while running.load(Ordering::Relaxed) {
        let has_input = ins.iter().any(Option::is_some);
        let inputs_ready = ins.iter().flatten().all(|c| c.occupied_len() >= BLOCK);
        let outputs_ready = outs.iter().flatten().all(|p| p.occupied_len() < OUT_TARGET);
        if !has_input || !inputs_ready || !outputs_ready {
            thread::sleep(Duration::from_micros(500));
            continue;
        }
        let graph = *shared.graph.lock().unwrap();
        for (i, c) in ins.iter_mut().enumerate() {
            let buf = &mut in_bufs[i];
            let n = match c {
                Some(c) => c.pop_slice(buf),
                None => 0,
            };
            buf[n..].fill(0.0);
            note_peak(&shared.strip_peak[i], peak(buf));
        }
        {
            let in_refs: [&[f32]; STRIPS] = array::from_fn(|i| &in_bufs[i][..]);
            let mut out_refs: Vec<&mut [f32]> = out_bufs.iter_mut().map(|b| &mut b[..]).collect();
            graph.mix(&in_refs, &mut out_refs);
        }
        for (b, p) in outs.iter_mut().enumerate() {
            note_peak(&shared.bus_peak[b], peak(&out_bufs[b]));
            if let Some(p) = p {
                p.push_slice(&out_bufs[b]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// No audio hardware needed: feed an input ring, read the bus ring the mixer fills.
    #[test]
    fn mixer_routes_input_ring_to_output_ring() {
        let shared = Arc::new(Shared::new(Graph::default()));
        shared.graph.lock().unwrap().strips[0].routes[0] = true;
        let (mut in_p, in_c) = HeapRb::<f32>::new(RING).split();
        let (out_p, mut out_c) = HeapRb::<f32>::new(RING).split();
        let mut ins: [Option<HeapCons<f32>>; STRIPS] = array::from_fn(|_| None);
        let mut outs: [Option<HeapProd<f32>>; BUSES] = array::from_fn(|_| None);
        ins[0] = Some(in_c);
        outs[0] = Some(out_p);
        assert_eq!(in_p.push_slice(&[0.5f32; BLOCK]), BLOCK);

        let running = Arc::new(AtomicBool::new(true));
        let (sh, r) = (shared.clone(), running.clone());
        let h = thread::spawn(move || mix_loop(&sh, &r, ins, outs));
        let t0 = Instant::now();
        while out_c.occupied_len() < BLOCK && t0.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Relaxed);
        h.join().unwrap();

        let mut got = [0.0f32; BLOCK];
        assert_eq!(out_c.pop_slice(&mut got), BLOCK);
        assert!(got.iter().all(|&s| (s - 0.5).abs() < 1e-6));
        assert!(shared.take_peaks().1[0] > 0.49);
    }
}
