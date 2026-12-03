//! Host audio engine: cpal streams and VBAN streams <-> ring buffers <-> mixer thread.
//! Ceilings (see docs/DESIGN.md): all devices must share one sample rate (no SRC),
//! f32 device formats only, mono capture (channel 0), mono fan-out on output,
//! no drift compensation (input overrun drops samples, output underrun plays silence).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use potato_core::{peak, Graph, Preset, Processor, BUSES, STRIPS};
use ringbuf::{traits::*, HeapCons, HeapProd, HeapRb};
use serde::Serialize;
use std::{
    array,
    collections::HashMap,
    error::Error,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub const BLOCK: usize = 256;
const RING: usize = 4096; // ~85 ms at 48 kHz per device
const OUT_TARGET: usize = 1024; // keep ~21 ms queued per output
/// How long the mixer waits for a lagging input before playing it as silence.
const STALL: Duration = Duration::from_millis(20);
/// Session rate when no device fixes one (VBAN-only sessions).
const DEFAULT_RATE: u32 = 48_000;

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
    let outputs = host
        .output_devices()?
        .filter_map(|d| dev_name(&d))
        .collect();
    Ok(DeviceList { inputs, outputs })
}

fn find(mut devs: impl Iterator<Item = cpal::Device>, name: &str) -> Res<cpal::Device> {
    devs.find(|d| dev_name(d).as_deref() == Some(name))
        .ok_or_else(|| format!("no such device: {name}").into())
}

/// Accept only f32 configs at one shared rate; returns the stream config.
fn f32_config(sc: cpal::SupportedStreamConfig, rate: &mut Option<u32>) -> Res<cpal::StreamConfig> {
    if sc.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!(
            "device format {:?} unsupported (need F32)",
            sc.sample_format()
        )
        .into());
    }
    let cfg: cpal::StreamConfig = sc.into();
    match *rate {
        None => *rate = Some(cfg.sample_rate),
        Some(r) if r != cfg.sample_rate => {
            return Err(format!(
                "sample rate mismatch: {r} Hz vs {} Hz (no resampling yet)",
                cfg.sample_rate
            )
            .into());
        }
        _ => {}
    }
    Ok(cfg)
}

/// One outgoing VBAN stream, fed by a bus from the mixer thread.
struct VbanSink {
    bus: usize,
    sock: UdpSocket,
    to: SocketAddr,
    name: String,
    rate: u32,
    counter: u32,
}

/// A running session. Dropping it stops the mixer, the VBAN receivers and all device streams.
pub struct Engine {
    running: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    rate: u32,
    _streams: Vec<cpal::Stream>,
}

impl Engine {
    pub fn start(shared: Arc<Shared>, preset: &Preset) -> Res<Engine> {
        let host = cpal::default_host();
        let running = Arc::new(AtomicBool::new(true));
        let mut rate: Option<u32> = None;
        let mut streams = Vec::new();
        let mut threads = Vec::new();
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

        let rate = rate.unwrap_or(DEFAULT_RATE);

        // VBAN in: one socket and thread per port, dispatching by stream name to strips.
        let mut by_port: HashMap<u16, Vec<(String, HeapProd<f32>)>> = HashMap::new();
        for v in &preset.vban_in {
            if v.strip >= STRIPS {
                return Err(format!("VBAN in: strip {} out of range", v.strip + 1).into());
            }
            if ins[v.strip].is_some() {
                return Err(format!("VBAN in: strip {} already has an input", v.strip + 1).into());
            }
            let (prod, cons) = HeapRb::<f32>::new(RING).split();
            ins[v.strip] = Some(cons);
            by_port
                .entry(v.port)
                .or_default()
                .push((v.name.clone(), prod));
        }
        for (port, sinks) in by_port {
            let sock = UdpSocket::bind(("0.0.0.0", port))
                .map_err(|e| format!("VBAN in: cannot listen on UDP {port}: {e}"))?;
            sock.set_read_timeout(Some(Duration::from_millis(100)))?;
            let running = running.clone();
            threads.push(
                thread::Builder::new()
                    .name(format!("potato-vban-rx-{port}"))
                    .spawn(move || vban_receive(&sock, &running, rate, sinks))?,
            );
        }

        // VBAN out: sockets owned by the mixer thread, one packet per mixed block.
        let mut vban = Vec::new();
        for v in &preset.vban_out {
            if v.bus >= BUSES {
                return Err(format!("VBAN out: bus {} out of range", v.bus + 1).into());
            }
            if v.name.len() > 16 {
                return Err(format!("VBAN out: stream name {:?} is over 16 bytes", v.name).into());
            }
            let to: SocketAddr =
                v.to.parse()
                    .map_err(|e| format!("VBAN out: bad address {:?}: {e}", v.to))?;
            let sock = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
            vban.push(VbanSink {
                bus: v.bus,
                sock,
                to,
                name: v.name.clone(),
                rate,
                counter: 0,
            });
        }

        {
            let (running, shared) = (running.clone(), shared.clone());
            threads.push(
                thread::Builder::new()
                    .name("potato-mixer".into())
                    .spawn(move || mix_loop(&shared, &running, rate, ins, outs, vban))?,
            );
        }
        Ok(Engine {
            running,
            threads,
            rate,
            _streams: streams,
        })
    }

    /// The session sample rate (from the devices, or 48 kHz for a VBAN-only session).
    pub fn rate(&self) -> u32 {
        self.rate
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
    }
}

/// Receive VBAN audio on one socket; push channel 0 of each matching stream into its strip ring.
/// Packets at another sample rate are dropped (no resampling yet), with one warning.
fn vban_receive(
    sock: &UdpSocket,
    running: &AtomicBool,
    rate: u32,
    mut sinks: Vec<(String, HeapProd<f32>)>,
) {
    let mut buf = [0u8; 2048]; // max VBAN packet is 1464 bytes
    let mut warned = false;
    while running.load(Ordering::Relaxed) {
        let Ok(n) = sock.recv(&mut buf) else { continue }; // timeout or oversized datagram
        let Ok(p) = potato_vban::decode(&buf[..n]) else {
            continue;
        };
        if p.sample_rate != rate {
            if !warned {
                eprintln!(
                    "VBAN in: stream {:?} is {} Hz, session is {rate} Hz; dropping",
                    p.name, p.sample_rate
                );
                warned = true;
            }
            continue;
        }
        for (name, prod) in sinks.iter_mut() {
            if name.is_empty() || *name == p.name {
                for &s in p.samples.iter().step_by(p.channels) {
                    let _ = prod.try_push(s);
                }
            }
        }
    }
}

/// Pull one block per input, mix with the current graph, push one block per output.
/// Waits until every live input has a full block; an input still short after STALL is marked
/// stale and played as silence (not drained) until it holds a full block again, so one dead
/// device or network stream cannot freeze the mix. Outputs never grow past OUT_TARGET.
fn mix_loop(
    shared: &Shared,
    running: &AtomicBool,
    rate: u32,
    mut ins: [Option<HeapCons<f32>>; STRIPS],
    mut outs: [Option<HeapProd<f32>>; BUSES],
    mut vban: Vec<VbanSink>,
) {
    let mut in_bufs = [[0.0f32; BLOCK]; STRIPS];
    let mut out_bufs = [[0.0f32; BLOCK]; BUSES];
    let mut stale = [false; STRIPS];
    let mut dsp = Processor::new(rate);
    let mut waiting: Option<Instant> = None;
    let ready = |c: &Option<HeapCons<f32>>| c.as_ref().is_some_and(|c| c.occupied_len() >= BLOCK);

    while running.load(Ordering::Relaxed) {
        for (i, c) in ins.iter().enumerate() {
            if ready(c) {
                stale[i] = false;
            }
        }
        let any_ready = ins.iter().any(ready);
        let outputs_ready = outs.iter().flatten().all(|p| p.occupied_len() < OUT_TARGET);
        if !any_ready || !outputs_ready {
            thread::sleep(Duration::from_micros(500));
            continue;
        }
        let lagging: [bool; STRIPS] =
            array::from_fn(|i| ins[i].is_some() && !stale[i] && !ready(&ins[i]));
        if lagging.contains(&true) {
            let since = *waiting.get_or_insert_with(Instant::now);
            if since.elapsed() < STALL {
                thread::sleep(Duration::from_micros(500));
                continue;
            }
            for (s, l) in stale.iter_mut().zip(lagging) {
                *s |= l;
            }
        }
        waiting = None;

        let graph = *shared.graph.lock().unwrap();
        for (i, c) in ins.iter_mut().enumerate() {
            let buf = &mut in_bufs[i];
            let n = match c {
                Some(c) if !stale[i] => c.pop_slice(buf),
                _ => 0,
            };
            buf[n..].fill(0.0);
            note_peak(&shared.strip_peak[i], peak(buf));
        }
        {
            let mut in_refs: Vec<&mut [f32]> = in_bufs.iter_mut().map(|b| &mut b[..]).collect();
            let mut out_refs: Vec<&mut [f32]> = out_bufs.iter_mut().map(|b| &mut b[..]).collect();
            dsp.run(&graph, &mut in_refs, &mut out_refs);
        }
        for (b, p) in outs.iter_mut().enumerate() {
            note_peak(&shared.bus_peak[b], peak(&out_bufs[b]));
            if let Some(p) = p {
                p.push_slice(&out_bufs[b]);
            }
        }
        for v in vban.iter_mut() {
            let pkt = potato_vban::Packet {
                sample_rate: v.rate,
                channels: 1,
                name: v.name.clone(),
                counter: v.counter,
                samples: out_bufs[v.bus].to_vec(),
            };
            // A lost UDP packet is not fatal; the receiver plays silence for it.
            let _ = potato_vban::send(&v.sock, v.to, &pkt);
            v.counter = v.counter.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use potato_core::{VbanIn, VbanOut};

    fn rings() -> (
        [Option<HeapCons<f32>>; STRIPS],
        [Option<HeapProd<f32>>; BUSES],
    ) {
        (array::from_fn(|_| None), array::from_fn(|_| None))
    }

    /// Run the mixer on the given rings until bus 0's ring holds `want` samples (or 2 s pass).
    fn run_until(
        shared: &Arc<Shared>,
        ins: [Option<HeapCons<f32>>; STRIPS],
        outs: [Option<HeapProd<f32>>; BUSES],
        out_c: &mut HeapCons<f32>,
        want: usize,
    ) {
        let running = Arc::new(AtomicBool::new(true));
        let (sh, r) = (shared.clone(), running.clone());
        let h = thread::spawn(move || mix_loop(&sh, &r, DEFAULT_RATE, ins, outs, Vec::new()));
        let t0 = Instant::now();
        while out_c.occupied_len() < want && t0.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Relaxed);
        h.join().unwrap();
    }

    /// No audio hardware needed: feed an input ring, read the bus ring the mixer fills.
    #[test]
    fn mixer_routes_input_ring_to_output_ring() {
        let shared = Arc::new(Shared::new(Graph::default()));
        shared.graph.lock().unwrap().strips[0].routes[0] = true;
        let (mut in_p, in_c) = HeapRb::<f32>::new(RING).split();
        let (out_p, mut out_c) = HeapRb::<f32>::new(RING).split();
        let (mut ins, mut outs) = rings();
        ins[0] = Some(in_c);
        outs[0] = Some(out_p);
        assert_eq!(in_p.push_slice(&[0.5f32; BLOCK]), BLOCK);
        run_until(&shared, ins, outs, &mut out_c, BLOCK);

        let mut got = [0.0f32; BLOCK];
        assert_eq!(out_c.pop_slice(&mut got), BLOCK);
        assert!(got.iter().all(|&s| (s - 0.5).abs() < 1e-6));
        assert!(shared.take_peaks().1[0] > 0.49);
    }

    /// A second input that never delivers must not freeze the mix.
    #[test]
    fn dead_input_does_not_stall_mix() {
        let shared = Arc::new(Shared::new(Graph::default()));
        shared.graph.lock().unwrap().strips[0].routes[0] = true;
        let (mut in_p, in_c) = HeapRb::<f32>::new(RING).split();
        let (_dead_p, dead_c) = HeapRb::<f32>::new(RING).split();
        let (out_p, mut out_c) = HeapRb::<f32>::new(RING).split();
        let (mut ins, mut outs) = rings();
        ins[0] = Some(in_c);
        ins[1] = Some(dead_c);
        outs[0] = Some(out_p);
        in_p.push_slice(&[0.5f32; BLOCK * 3]);
        run_until(&shared, ins, outs, &mut out_c, BLOCK * 3);
        assert_eq!(out_c.occupied_len(), BLOCK * 3);
    }

    /// Full engine, no audio devices: VBAN stream in -> strip 1 -> bus A1 -> VBAN stream out.
    #[test]
    fn engine_vban_in_to_vban_out() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let in_port = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        let mut preset = Preset::default();
        preset.graph.strips[0].routes[0] = true;
        preset.vban_in.push(VbanIn {
            strip: 0,
            port: in_port,
            name: "in".into(),
        });
        preset.vban_out.push(VbanOut {
            bus: 0,
            to: rx.local_addr().unwrap().to_string(),
            name: "out".into(),
        });
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();
        assert_eq!(engine.rate(), DEFAULT_RATE);

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut buf = [0u8; 2048];
        let mut got = None;
        for counter in 0..40 {
            let pkt = potato_vban::Packet {
                sample_rate: DEFAULT_RATE,
                channels: 1,
                name: "in".into(),
                counter,
                samples: vec![0.25; BLOCK],
            };
            potato_vban::send(&tx, SocketAddr::from(([127, 0, 0, 1], in_port)), &pkt).unwrap();
            thread::sleep(Duration::from_millis(5));
            rx.set_nonblocking(true).unwrap();
            if let Ok(n) = rx.recv(&mut buf) {
                got = Some(potato_vban::decode(&buf[..n]).unwrap());
                break;
            }
        }
        drop(engine);
        let got = got.expect("no VBAN packet came out of the engine");
        assert_eq!(got.name, "out");
        assert_eq!(got.sample_rate, DEFAULT_RATE);
        assert!(got.samples.iter().all(|&s| (s - 0.25).abs() < 1e-6));
    }
}
