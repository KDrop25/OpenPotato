//! Host audio engine: cpal streams and VBAN streams <-> ring buffers <-> mixer thread.
//! Clocking: the first output device (else the first input) is the master and sets the
//! session rate. Every other device runs at its own rate through an adaptive resampler that
//! also tracks clock drift (resample.rs). Strips are stereo (mono devices fill both sides) and
//! buses carry front + back pairs, mapped to each device's layout by `map_out`.
//! Ceilings (see docs/DESIGN.md): f32 device formats only; inputs use their first two channels.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use potato_core::{
    fold, peak, Graph, Preset, Processor, BUSES, HW_BUSES, HW_STRIPS, IN_CH, OUT_CH, STRIPS,
};

mod loopback;
mod net;
mod resample;
pub use loopback::{loopback_test, LoopbackReport};
use net::{new_stat, Claims, RxStream, Stat, TxStream};
pub use net::{scan, Claim, Heard, NetStat};
use resample::Resampler;
use ringbuf::{traits::*, HeapCons, HeapProd, HeapRb};
use serde::Serialize;
use std::{
    array,
    collections::HashMap,
    error::Error,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub const BLOCK: usize = 256;
/// Ring capacity per device or stream, in samples (interleaved: IN_CH or OUT_CH per frame).
/// Latency is bounded by the mixer's gating and the resamplers' targets, not by this.
pub(crate) const RING: usize = 65_536;

/// One bus frame [front L, front R, back L, back R] onto a device frame of any width:
/// mono and stereo get front + back folded, quad gets all four, 5.1 / 7.1 put the back pair
/// on their back channels (FL FR C LFE BL BR [SL SR]); anything else gets stereo on 0 and 1.
fn map_out(q: [f32; OUT_CH], dev: &mut [f32]) {
    let (l, r) = (fold(q[0], q[2]), fold(q[1], q[3]));
    dev.fill(0.0);
    match dev.len() {
        0 => {}
        1 => dev[0] = (l + r) * 0.5,
        4 => dev.copy_from_slice(&q),
        6 | 8 => {
            (dev[0], dev[1], dev[4], dev[5]) = (q[0], q[1], q[2], q[3]);
        }
        _ => (dev[0], dev[1]) = (l, r),
    }
}

/// Frames to keep queued per output: 30 ms covers one WASAPI/CoreAudio period plus jitter.
fn out_target(rate: u32) -> usize {
    (rate as usize * 30 / 1000).max(1024)
}

/// Handle to the mixer thread, set once it exists. Audio callbacks and VBAN receivers unpark
/// it when they move data, so the mixer reacts at once instead of polling (a Windows sleep can
/// last several ms or more, enough to starve a 96 kHz output).
type Waker = Arc<OnceLock<thread::Thread>>;

fn wake(w: &Waker) {
    if let Some(t) = w.get() {
        t.unpark();
    }
}
const BUS_NAMES: [&str; BUSES] = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];

/// How long the mixer waits for a lagging input before playing it as silence.
const STALL: Duration = Duration::from_millis(20);
/// How long the mixer waits for a full output to drain before skipping it. Longer than
/// STALL: device periods (Bluetooth especially) can exceed 20 ms without being dead.
const OUT_STALL: Duration = Duration::from_millis(100);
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

/// A virtual audio cable: whatever is played into `playback` comes out of `capture`.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Cable {
    pub name: String,
    pub playback: String,
    pub capture: String,
}

/// Group key: the driver part in "Endpoint (Driver)" names, else the whole name
/// (macOS loopback drivers such as BlackHole use one name for both ends).
fn cable_key(dev: &str) -> &str {
    match (dev.rfind('('), dev.ends_with(')')) {
        (Some(i), true) => dev[i + 1..dev.len() - 1].trim(),
        _ => dev.trim(),
    }
}

/// Drivers may name the two ends "X Input" / "X Output" (OpenPotato's own cable does);
/// both ends pair as "x".
fn pair_key(key: &str) -> String {
    let k = key.to_lowercase();
    let k = k
        .strip_suffix(" input")
        .or_else(|| k.strip_suffix(" output"))
        .unwrap_or(&k);
    k.trim().to_string()
}

/// VoiceMeeter's own virtual I/O is excluded: it only passes audio while VoiceMeeter runs.
fn is_virtual(key: &str) -> bool {
    let k = key.to_lowercase();
    !k.contains("voicemeeter")
        && ["cable", "virtual", "blackhole", "loopback", "openpotato"]
            .iter()
            .any(|w| k.contains(w))
}

/// Virtual cables among the devices: a virtual-looking driver present as both an output and an input.
pub fn find_cables(devs: &DeviceList) -> Vec<Cable> {
    devs.outputs
        .iter()
        .filter_map(|out| {
            let key = cable_key(out);
            if !is_virtual(key) {
                return None;
            }
            let capture = devs
                .inputs
                .iter()
                .find(|i| pair_key(cable_key(i)) == pair_key(key))?;
            Some(Cable {
                name: key.to_string(),
                playback: out.clone(),
                capture: capture.clone(),
            })
        })
        .collect()
}

/// Fill empty virtual strips (In 6-8, which capture a cable's output) and empty virtual buses
/// (B1-B3, which play into a cable) from unused cables, alternating strip, bus, strip...
/// Never reuses a cable the preset already references. Returns how many slots were filled.
pub fn auto_assign(p: &mut Preset, cables: &[Cable]) -> usize {
    let in_use = |p: &Preset, c: &Cable| {
        p.inputs
            .iter()
            .chain(&p.outputs)
            .flatten()
            .any(|d| *d == c.capture || *d == c.playback)
    };
    let mut free = cables
        .iter()
        .filter(|c| !in_use(p, c))
        .cloned()
        .collect::<Vec<_>>()
        .into_iter();
    let mut filled = 0;
    for k in 0..(STRIPS - HW_STRIPS).max(BUSES - HW_BUSES) {
        let s = HW_STRIPS + k;
        if s < STRIPS && p.inputs[s].is_none() && !p.vban_in.iter().any(|v| v.strip == s) {
            if let Some(c) = free.next() {
                p.inputs[s] = Some(c.capture);
                filled += 1;
            }
        }
        let b = HW_BUSES + k;
        if b < BUSES && p.outputs[b].is_none() {
            if let Some(c) = free.next() {
                p.outputs[b] = Some(c.playback);
                filled += 1;
            }
        }
    }
    filled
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

/// "Speakers (2- OpenPotato Desktop)" -> "Speakers (OpenPotato Desktop)": Windows numbers devices
/// whose names clash, and the number changes when devices come and go.
fn unnumbered(name: &str) -> String {
    match name.split_once('(') {
        Some((head, tail)) => match tail.split_once("- ") {
            Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                format!("{head}({rest}")
            }
            _ => name.to_string(),
        },
        None => name.to_string(),
    }
}

/// The device called `name`, or else the same device under a different Windows number.
fn find(devs: impl Iterator<Item = cpal::Device>, name: &str) -> Res<cpal::Device> {
    let devs: Vec<_> = devs.collect();
    let want = unnumbered(name);
    let named = |d: &cpal::Device| dev_name(d);
    if let Some(i) = devs.iter().position(|d| named(d).as_deref() == Some(name)) {
        return Ok(devs.into_iter().nth(i).unwrap());
    }
    if let Some(i) = devs
        .iter()
        .position(|d| named(d).is_some_and(|n| unnumbered(&n) == want))
    {
        return Ok(devs.into_iter().nth(i).unwrap());
    }
    Err(match want.split_once("(OpenPotato ") {
        Some((_, cable)) => format!(
            "the OpenPotato {} cable no longer exists. Add that app again (Add input › App) or pick another device",
            cable.trim_end_matches(')')
        ),
        None => format!("no such device: {name}"),
    }
    .into())
}

/// Accept only f32 configs; returns the stream config.
/// A device that failed to open, in words a user can act on.
fn explain(name: &str, e: &(dyn Error + Send + Sync)) -> String {
    let msg = e.to_string();
    // AUDCLNT_E_DEVICE_IN_USE (0x8889000A) and AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED / BUSY.
    let why = if msg.contains("-2004287478")
        || msg.contains("8889000A")
        || msg.to_lowercase().contains("in use")
    {
        "another app is using it in exclusive mode (VoiceMeeter or an ASIO/WASAPI-exclusive app). Close that app or pick another device".to_string()
    } else if msg.contains("not found") || msg.contains("no device") || msg.contains("No device") {
        "it is not connected".to_string()
    } else if msg.contains("-2004287484") || msg.contains("88890004") {
        "it was unplugged or disabled".to_string()
    } else {
        msg
    };
    format!("{name} was skipped: {why}.")
}

fn f32_config(sc: cpal::SupportedStreamConfig) -> Res<cpal::StreamConfig> {
    if sc.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!(
            "device format {:?} unsupported (need F32)",
            sc.sample_format()
        )
        .into());
    }
    Ok(sc.into())
}

/// Fill a resampled input ring is held at: 20 ms, enough to always hold a mixer block.
fn in_target(rate: u32) -> usize {
    (rate as usize * 20 / 1000).max(2 * BLOCK)
}

/// The adapter address network audio binds to: "" = all adapters (0.0.0.0).
pub fn bind_addr(ip: &str) -> Res<IpAddr> {
    match ip.trim() {
        "" => Ok(IpAddr::from([0, 0, 0, 0])),
        ip => ip
            .parse()
            .map_err(|e| format!("network adapter address {ip:?} is not an IP: {e}").into()),
    }
}

/// A running session. Dropping it stops the mixer, the VBAN receivers and all device streams.
pub struct Engine {
    running: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    rate: u32,
    warnings: Vec<String>,
    net: Vec<Stat>,
    heard: Arc<Mutex<Vec<Heard>>>,
    claims: Claims,
    _streams: Vec<cpal::Stream>,
}

impl Engine {
    pub fn start(shared: Arc<Shared>, preset: &Preset) -> Res<Engine> {
        let host = cpal::default_host();
        let running = Arc::new(AtomicBool::new(true));
        let mut streams = Vec::new();
        let mut threads = Vec::new();
        let waker: Waker = Arc::new(OnceLock::new());
        let mut ins: [Option<HeapCons<f32>>; STRIPS] = array::from_fn(|_| None);
        let mut outs: [Option<HeapProd<f32>>; BUSES] = array::from_fn(|_| None);

        // A device that cannot be opened (unplugged, or held in exclusive mode by another app)
        // is skipped with a warning; the rest of the session still runs.
        let mut warnings = Vec::new();
        let mut in_devs = Vec::new();
        for (i, name) in preset.inputs.iter().enumerate() {
            let Some(name) = name else { continue };
            let opened = find(host.input_devices()?, name)
                .and_then(|d| Ok((f32_config(d.default_input_config()?)?, d)));
            match opened {
                Ok((cfg, dev)) => in_devs.push((i, name, dev, cfg)),
                Err(e) => warnings.push(explain(name, &*e)),
            }
        }
        let mut out_devs = Vec::new();
        for (b, name) in preset.outputs.iter().enumerate() {
            let Some(name) = name else { continue };
            let opened = find(host.output_devices()?, name)
                .and_then(|d| Ok((f32_config(d.default_output_config()?)?, d)));
            match opened {
                Ok((cfg, dev)) => out_devs.push((b, name, dev, cfg)),
                Err(e) => warnings.push(explain(name, &*e)),
            }
        }
        // Session rate: the user's Quality choice, else the first device's own rate. Each device
        // runs at the rate Windows gives it and is resampled to the session rate. The first
        // device that opens (output first) is the clock: fixed ratio, the others adaptive.
        let mut rate = (preset.sample_rate > 0).then_some(preset.sample_rate);
        let mut clock_taken = false;
        let mut out_limit = [out_target(DEFAULT_RATE); BUSES];

        for (b, name, dev, cfg) in out_devs {
            let r = *rate.get_or_insert(cfg.sample_rate);
            let master = !clock_taken;
            let ch = cfg.channels as usize;
            let (prod, mut cons) = HeapRb::<f32>::new(RING).split();
            let w = waker.clone();
            let mut rs =
                Resampler::<OUT_CH>::new(r as f64 / cfg.sample_rate as f64, out_target(r), !master);
            let opened = dev
                .build_output_stream(
                    cfg,
                    move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        rs.observe(cons.occupied_len() / OUT_CH);
                        for frame in data.chunks_exact_mut(ch) {
                            let q = rs.pull(|| {
                                let mut f = [0.0; OUT_CH];
                                if cons.occupied_len() >= OUT_CH {
                                    cons.pop_slice(&mut f);
                                }
                                f
                            });
                            map_out(q, frame);
                        }
                        wake(&w);
                    },
                    |e| eprintln!("output error: {e}"),
                    None,
                )
                .map_err(|e| -> Box<dyn Error + Send + Sync> { e.into() })
                .and_then(|st| st.play().map(|_| st).map_err(Into::into));
            match opened {
                Ok(st) => {
                    streams.push(st);
                    outs[b] = Some(prod);
                    // A non-clock output's resampler holds it near out_target; the mixer only
                    // waits on it if it is stuck.
                    out_limit[b] = if master {
                        out_target(r)
                    } else {
                        2 * out_target(r)
                    };
                    clock_taken = true;
                }
                Err(e) => warnings.push(explain(name, &*e)),
            }
        }

        for (i, name, dev, cfg) in in_devs {
            let r = *rate.get_or_insert(cfg.sample_rate);
            let master = !clock_taken;
            let ch = cfg.channels as usize;
            let (mut prod, cons) = HeapRb::<f32>::new(RING).split();
            let w = waker.clone();
            let mut rs =
                Resampler::<IN_CH>::new(cfg.sample_rate as f64 / r as f64, in_target(r), !master);
            let opened = dev
                .build_input_stream(
                    cfg,
                    move |data: &[f32], _: &cpal::InputCallbackInfo| {
                        rs.observe(prod.occupied_len() / IN_CH);
                        for frame in data.chunks_exact(ch) {
                            let l = frame[0];
                            rs.push([l, *frame.get(1).unwrap_or(&l)], |f| {
                                if prod.vacant_len() >= IN_CH {
                                    prod.push_slice(&f);
                                }
                            });
                        }
                        wake(&w);
                    },
                    |e| eprintln!("input error: {e}"),
                    None,
                )
                .map_err(|e| -> Box<dyn Error + Send + Sync> { e.into() })
                .and_then(|st| st.play().map(|_| st).map_err(Into::into));
            match opened {
                Ok(st) => {
                    streams.push(st);
                    ins[i] = Some(cons);
                    clock_taken = true;
                }
                Err(e) => warnings.push(explain(name, &*e)),
            }
        }
        let rate = rate.unwrap_or(DEFAULT_RATE);

        let bind = bind_addr(&preset.bind_ip)?;

        // VBAN in: one socket and thread per port, dispatching by stream name and sender.
        let mut net = Vec::new();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut by_port: HashMap<u16, Vec<RxStream>> = HashMap::new();
        let claims: Claims = Arc::new(Mutex::new(Vec::new()));
        for (k, v) in preset
            .vban_in
            .iter()
            .enumerate()
            .filter(|(_, v)| v.enabled && !v.auto)
        {
            if v.strip >= STRIPS {
                return Err(format!("VBAN in: strip {} out of range", v.strip + 1).into());
            }
            if ins[v.strip].is_some() {
                warnings.push(format!(
                    "Incoming stream {:?} skipped: In {} already has a device",
                    v.name,
                    v.strip + 1
                ));
                continue;
            }
            let from = match v.from.trim() {
                "" => None,
                ip => match ip.parse::<IpAddr>() {
                    Ok(a) => Some(a),
                    Err(_) => {
                        warnings.push(format!(
                            "Incoming stream {:?} skipped: bad sender IP {ip:?}",
                            v.name
                        ));
                        continue;
                    }
                },
            };
            let (prod, cons) = HeapRb::<f32>::new(RING).split();
            ins[v.strip] = Some(cons);
            let stat = new_stat("in", k, &v.name);
            stat.lock().unwrap().strip = v.strip;
            net.push(stat.clone());
            let prefill = (rate as usize * v.jitter_ms as usize / 1000).min(RING / 4) * IN_CH;
            by_port.entry(v.port).or_default().push(RxStream::new(
                v.name.clone(),
                from,
                prefill,
                prod,
                stat,
            ));
        }
        // Auto listeners: every strip still free becomes a slot for the next new stream.
        let mut auto_jitter: HashMap<u16, u32> = HashMap::new();
        for v in preset.vban_in.iter().filter(|v| v.enabled && v.auto) {
            if auto_jitter.contains_key(&v.port) {
                warnings.push(format!(
                    "Second automatic listener on port {} skipped: one is enough",
                    v.port
                ));
                continue;
            }
            let from = match v.from.trim() {
                "" => None,
                ip => match ip.parse::<IpAddr>() {
                    Ok(a) => Some(a),
                    Err(_) => {
                        warnings.push(format!("Automatic listener skipped: bad sender IP {ip:?}"));
                        continue;
                    }
                },
            };
            auto_jitter.insert(v.port, v.jitter_ms);
            let prefill = (rate as usize * v.jitter_ms as usize / 1000).min(RING / 4) * IN_CH;
            // Virtual inputs first, like the UI's own pick of a free input.
            for strip in [5, 6, 7, 0, 1, 2, 3, 4].into_iter().filter(|&s| s < STRIPS) {
                if ins[strip].is_some() {
                    continue;
                }
                let (prod, cons) = HeapRb::<f32>::new(RING).split();
                ins[strip] = Some(cons);
                let stat = new_stat("in", usize::MAX, "");
                net.push(stat.clone());
                by_port
                    .entry(v.port)
                    .or_default()
                    .push(RxStream::auto_slot(strip, from, prefill, prod, stat));
            }
        }
        for (port, streams) in by_port {
            let sock = match UdpSocket::bind((bind, port)) {
                Ok(s) => s,
                Err(e) => {
                    warnings.push(format!(
                        "Incoming streams on port {port} skipped: another app (VoiceMeeter?) is using that port ({e})"
                    ));
                    continue;
                }
            };
            sock.set_read_timeout(Some(Duration::from_millis(100)))?;
            let (running, w, heard, claims) =
                (running.clone(), waker.clone(), heard.clone(), claims.clone());
            let jit = auto_jitter.get(&port).copied().unwrap_or(0);
            threads.push(
                thread::Builder::new()
                    .name(format!("potato-vban-rx-{port}"))
                    .spawn(move || {
                        net::receive(&sock, &running, &w, rate, streams, &heard, &claims, jit)
                    })?,
            );
        }

        // VBAN out: sockets owned by the mixer thread, sent after each mixed block.
        let mut vban = Vec::new();
        for (k, v) in preset
            .vban_out
            .iter()
            .enumerate()
            .filter(|(_, v)| v.enabled)
        {
            if v.bus >= BUSES {
                return Err(format!("VBAN out: bus {} out of range", v.bus + 1).into());
            }
            if v.strip.is_some_and(|s| s >= STRIPS) {
                return Err("VBAN out: input out of range".into());
            }
            if v.name.len() > 16 {
                return Err(format!("VBAN out: stream name {:?} is over 16 bytes", v.name).into());
            }
            if !(1..=8).contains(&v.channels) {
                return Err(format!("VBAN out: {} channels (1 to 8 allowed)", v.channels).into());
            }
            let to: SocketAddr =
                v.to.parse()
                    .map_err(|e| format!("VBAN out: bad address {:?}: {e}", v.to))?;
            let src: IpAddr = match (bind, to.is_ipv4()) {
                (IpAddr::V4(b), true) => b.into(),
                (_, true) => IpAddr::from([0, 0, 0, 0]),
                (_, false) => IpAddr::from([0u16; 8]),
            };
            let sock = UdpSocket::bind((src, 0))
                .map_err(|e| format!("VBAN out: cannot use adapter {src}: {e}"))?;
            let stat = new_stat("out", k, &v.name);
            {
                let mut s = stat.lock().unwrap();
                (s.peer, s.rate, s.channels, s.format) = (v.to.clone(), rate, v.channels, v.format);
            }
            net.push(stat.clone());
            vban.push(TxStream {
                bus: v.bus,
                strip: v.strip,
                sock,
                to,
                name: v.name.clone(),
                format: v.format,
                channels: v.channels,
                rate,
                counter: 0,
                stat,
            });
        }

        {
            let (running, shared) = (running.clone(), shared.clone());
            let mixer = thread::Builder::new()
                .name("potato-mixer".into())
                .spawn(move || mix_loop(&shared, &running, rate, ins, outs, out_limit, vban))?;
            let _ = waker.set(mixer.thread().clone());
            threads.push(mixer);
        }
        Ok(Engine {
            running,
            threads,
            rate,
            warnings,
            net,
            heard,
            claims,
            _streams: streams,
        })
    }

    /// The session sample rate (from the devices, or 48 kHz for a VBAN-only session).
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// What could not be opened at start (the session runs without it), in plain words.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Live status of every VBAN stream, incoming then outgoing, in preset order.
    pub fn net_stats(&self) -> Vec<NetStat> {
        self.net
            .iter()
            .map(net::snapshot)
            .filter(|s| !s.auto || s.claimed)
            .collect()
    }

    /// Inputs that automatic listeners gave to new streams since the session started.
    pub fn claims(&self) -> Vec<Claim> {
        self.claims.lock().unwrap().clone()
    }

    /// Streams heard on this session's listening ports, matched or not.
    pub fn heard(&self) -> Vec<Heard> {
        net::heard_snapshot(&self.heard)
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

/// Pull one block per input, mix with the current graph, push one block per output.
/// Waits until every live input has a full block and every live output has room. An input
/// still short after STALL is marked stale and played as silence (not drained) until it holds
/// a full block again; an output still full after OUT_STALL is marked stale and skipped until
/// it drains. So one dead device or network stream, in or out, cannot freeze the mix.
/// Outputs never grow past `out_target`. Sleeps by parking; callbacks and receivers unpark it.
fn mix_loop(
    shared: &Shared,
    running: &AtomicBool,
    rate: u32,
    mut ins: [Option<HeapCons<f32>>; STRIPS],
    mut outs: [Option<HeapProd<f32>>; BUSES],
    out_limit: [usize; BUSES],
    mut vban: Vec<TxStream>,
) {
    let mut in_bufs = [[0.0f32; BLOCK]; STRIPS * IN_CH];
    let mut out_bufs = [[0.0f32; BLOCK]; BUSES * OUT_CH];
    let mut inter_in = [0.0f32; BLOCK * IN_CH];
    let mut inter_out = [0.0f32; BLOCK * OUT_CH];
    let mut stale = [false; STRIPS];
    let mut out_stale = [false; BUSES];
    let mut dsp = Processor::new(rate);
    let (mut waiting_in, mut waiting_out): (Option<Instant>, Option<Instant>) = (None, None);
    let ready = |c: &Option<HeapCons<f32>>| {
        c.as_ref()
            .is_some_and(|c| c.occupied_len() >= BLOCK * IN_CH)
    };
    let full = |b: usize, p: &Option<HeapProd<f32>>| {
        p.as_ref()
            .is_some_and(|p| p.occupied_len() >= out_limit[b] * OUT_CH)
    };
    // True while `lag` holds and its timer has not yet run past `limit`.
    let keep_waiting = |lag: bool, since: &mut Option<Instant>, limit: Duration| {
        if !lag {
            *since = None;
            return false;
        }
        since.get_or_insert_with(Instant::now).elapsed() < limit
    };

    while running.load(Ordering::Relaxed) {
        for (i, c) in ins.iter().enumerate() {
            if ready(c) {
                stale[i] = false;
            }
        }
        for (b, p) in outs.iter().enumerate() {
            if p.is_some() && !full(b, p) {
                out_stale[b] = false;
            }
        }
        if !ins.iter().any(ready) {
            thread::park_timeout(Duration::from_millis(2));
            continue;
        }
        let lag_in: [bool; STRIPS] =
            array::from_fn(|i| ins[i].is_some() && !stale[i] && !ready(&ins[i]));
        let lag_out: [bool; BUSES] = array::from_fn(|b| !out_stale[b] && full(b, &outs[b]));
        let wait_in = keep_waiting(lag_in.contains(&true), &mut waiting_in, STALL);
        let wait_out = keep_waiting(lag_out.contains(&true), &mut waiting_out, OUT_STALL);
        if wait_in || wait_out {
            thread::park_timeout(Duration::from_millis(2));
            continue;
        }
        for (i, l) in lag_in.into_iter().enumerate() {
            if l {
                stale[i] = true;
                eprintln!("strip {} stalled: playing silence until it recovers", i + 1);
            }
        }
        for (b, l) in lag_out.into_iter().enumerate() {
            if l {
                out_stale[b] = true;
                eprintln!(
                    "bus {} not draining: skipping it until it does",
                    BUS_NAMES[b]
                );
            }
        }
        (waiting_in, waiting_out) = (None, None);

        let graph = *shared.graph.lock().unwrap();
        for (i, c) in ins.iter_mut().enumerate() {
            let n = match c {
                Some(c) if !stale[i] => c.pop_slice(&mut inter_in) / IN_CH,
                _ => 0,
            };
            let mut pk = 0.0f32;
            for ch in 0..IN_CH {
                let buf = &mut in_bufs[i * IN_CH + ch];
                for (k, x) in buf.iter_mut().enumerate() {
                    *x = if k < n { inter_in[k * IN_CH + ch] } else { 0.0 };
                }
                pk = pk.max(peak(buf));
            }
            note_peak(&shared.strip_peak[i], pk);
        }
        {
            let mut in_refs: Vec<&mut [f32]> = in_bufs.iter_mut().map(|b| &mut b[..]).collect();
            let mut out_refs: Vec<&mut [f32]> = out_bufs.iter_mut().map(|b| &mut b[..]).collect();
            dsp.run(&graph, &mut in_refs, &mut out_refs);
        }
        for (b, p) in outs.iter_mut().enumerate() {
            let q = &out_bufs[b * OUT_CH..(b + 1) * OUT_CH];
            let pk = (0..BLOCK).fold(0.0f32, |m, k| {
                m.max(fold(q[0][k], q[2][k]).abs())
                    .max(fold(q[1][k], q[3][k]).abs())
            });
            note_peak(&shared.bus_peak[b], pk);
            if let Some(p) = p {
                if !out_stale[b] {
                    for k in 0..BLOCK {
                        for ch in 0..OUT_CH {
                            inter_out[k * OUT_CH + ch] = q[ch][k];
                        }
                    }
                    p.push_slice(&inter_out);
                }
            }
        }
        for v in vban.iter_mut() {
            match v.strip {
                None => v.send(&out_bufs[v.bus * OUT_CH..(v.bus + 1) * OUT_CH]),
                Some(i) => {
                    // An input on its own: its processed channels with its gain and mute,
                    // as a bus frame (front = the input, back silent).
                    let s = &graph.strips[i];
                    let g = if s.mute { 0.0 } else { s.gain };
                    let mut q = [[0.0f32; BLOCK]; OUT_CH];
                    for c in 0..IN_CH {
                        for (o, x) in q[c].iter_mut().zip(&in_bufs[i * IN_CH + c]) {
                            *o = x * g;
                        }
                    }
                    v.send(&q);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use potato_core::{VbanIn, VbanOut};

    #[allow(clippy::type_complexity)]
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
        let h = thread::spawn(move || {
            let limit = [out_target(DEFAULT_RATE); BUSES];
            mix_loop(&sh, &r, DEFAULT_RATE, ins, outs, limit, Vec::new())
        });
        let t0 = Instant::now();
        while out_c.occupied_len() < want && t0.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Relaxed);
        h.join().unwrap();
    }

    /// Device names as reported on the development machine (VB-Cable C/D, VoiceMeeter, webcam).
    fn dev_machine() -> DeviceList {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
        DeviceList {
            inputs: v(&[
                "Microphone (USB PnP Audio Device)",
                "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
                "CABLE-D Input (Brio 100)",
                "CABLE-D Output (VB-Audio Cable D)",
                "CABLE-C Output (VB-Audio Cable C)",
            ]),
            outputs: v(&[
                "Speakers (2- USB-UAC AP)",
                "CABLE-D Input (VB-Audio Cable D)",
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                "CABLE-C Input (VB-Audio Cable C)",
                "BlackHole 2ch",
            ]),
        }
    }

    #[test]
    fn finds_cables_and_skips_voicemeeter_and_lookalikes() {
        let cables = find_cables(&dev_machine());
        let names: Vec<&str> = cables.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["VB-Audio Cable D", "VB-Audio Cable C"]);
        assert_eq!(cables[0].playback, "CABLE-D Input (VB-Audio Cable D)");
        assert_eq!(cables[0].capture, "CABLE-D Output (VB-Audio Cable D)"); // not the renamed webcam
    }

    /// OpenPotato's own cable, under either naming Windows may use for its endpoints.
    #[test]
    fn pairs_openpotato_cable_ends() {
        for (play, cap) in [
            (
                "Speakers (OpenPotato Virtual Cable)",
                "Microphone (OpenPotato Virtual Cable)",
            ),
            (
                "Speakers (OpenPotato Cable Input)",
                "Microphone (OpenPotato Cable Output)",
            ),
            // per-app cables: "OpenPotato <app>"
            (
                "Speakers (OpenPotato Spotify)",
                "Microphone Array (OpenPotato Spotify)",
            ),
        ] {
            let mut devs = dev_machine();
            devs.outputs.push(play.into());
            devs.inputs.push(cap.into());
            let c = find_cables(&devs).pop().unwrap();
            assert_eq!((c.playback.as_str(), c.capture.as_str()), (play, cap));
        }
    }

    #[test]
    fn auto_assign_alternates_and_never_reuses() {
        let cables = find_cables(&dev_machine());
        let mut p = Preset::default();
        assert_eq!(auto_assign(&mut p, &cables), 2);
        assert_eq!(
            p.inputs[HW_STRIPS].as_deref(),
            Some("CABLE-D Output (VB-Audio Cable D)")
        );
        assert_eq!(
            p.outputs[HW_BUSES].as_deref(),
            Some("CABLE-C Input (VB-Audio Cable C)")
        );
        assert_eq!(auto_assign(&mut p, &cables), 0); // both cables now in use
        let mut q = Preset::default();
        q.inputs[HW_STRIPS] = Some("Microphone (USB PnP Audio Device)".into()); // user's choice is kept
        auto_assign(&mut q, &cables);
        assert_eq!(
            q.inputs[HW_STRIPS].as_deref(),
            Some("Microphone (USB PnP Audio Device)")
        );
        assert_eq!(
            q.outputs[HW_BUSES].as_deref(),
            Some("CABLE-D Input (VB-Audio Cable D)")
        );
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
        assert_eq!(in_p.push_slice(&[0.5f32; BLOCK * IN_CH]), BLOCK * IN_CH);
        run_until(&shared, ins, outs, &mut out_c, BLOCK * OUT_CH);

        let mut got = [0.0f32; BLOCK * OUT_CH];
        assert_eq!(out_c.pop_slice(&mut got), BLOCK * OUT_CH);
        // centred: front and back each carry half, so a stereo device hears 0.5 per side
        assert!(got.chunks(OUT_CH).all(
            |f| (fold(f[0], f[2]) - 0.5).abs() < 1e-6 && (fold(f[1], f[3]) - 0.5).abs() < 1e-6
        ));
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
        in_p.push_slice(&[0.5f32; BLOCK * 3 * IN_CH]);
        run_until(&shared, ins, outs, &mut out_c, BLOCK * 3 * OUT_CH);
        assert_eq!(out_c.occupied_len(), BLOCK * 3 * OUT_CH);
    }

    /// An output whose device stopped consuming must not starve the other outputs.
    #[test]
    fn dead_output_does_not_stall_other_outputs() {
        let shared = Arc::new(Shared::new(Graph::default()));
        {
            let mut g = shared.graph.lock().unwrap();
            g.strips[0].routes[0] = true;
            g.strips[0].routes[1] = true;
        }
        let (mut in_p, in_c) = HeapRb::<f32>::new(RING).split();
        let (dead_p, _dead_c) = HeapRb::<f32>::new(RING).split(); // never read
        let (live_p, mut live_c) = HeapRb::<f32>::new(RING).split();
        let (mut ins, mut outs) = rings();
        ins[0] = Some(in_c);
        outs[0] = Some(dead_p);
        outs[1] = Some(live_p);
        let blocks = out_target(DEFAULT_RATE) / BLOCK + 6; // more than the dead output can hold
        in_p.push_slice(&vec![0.5f32; BLOCK * blocks * IN_CH]);

        let running = Arc::new(AtomicBool::new(true));
        let (sh, r) = (shared.clone(), running.clone());
        let h = thread::spawn(move || {
            mix_loop(
                &sh,
                &r,
                DEFAULT_RATE,
                ins,
                outs,
                [out_target(DEFAULT_RATE); BUSES],
                Vec::new(),
            )
        });
        let mut got = 0;
        let t0 = Instant::now();
        let mut buf = [0.0f32; BLOCK * OUT_CH];
        while got < BLOCK * blocks * OUT_CH && t0.elapsed() < Duration::from_secs(3) {
            got += live_c.pop_slice(&mut buf); // the live device keeps consuming
            thread::sleep(Duration::from_millis(1));
        }
        running.store(false, Ordering::Relaxed);
        h.join().unwrap();
        assert_eq!(got, BLOCK * blocks * OUT_CH);
    }

    #[test]
    fn bus_frames_map_to_every_device_layout() {
        let q = [0.1, 0.2, 0.3, 0.4];
        let map = |n: usize| {
            let mut d = vec![9.0; n];
            map_out(q, &mut d);
            d
        };
        let r = |v: Vec<f32>| {
            v.iter()
                .map(|x| (x * 100.0).round() / 100.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(r(map(1)), [0.5]);
        assert_eq!(r(map(2)), [0.4, 0.6]);
        assert_eq!(map(4), q);
        assert_eq!(map(6), [0.1, 0.2, 0.0, 0.0, 0.3, 0.4]);
        assert_eq!(map(8), [0.1, 0.2, 0.0, 0.0, 0.3, 0.4, 0.0, 0.0]);
        assert_eq!(r(map(3)), [0.4, 0.6, 0.0]);
    }

    /// Full engine, no audio devices: VBAN stream in -> strip 1 -> bus A1 -> VBAN stream out.
    #[test]
    fn missing_devices_and_busy_streams_are_skipped_not_fatal() {
        let mut preset = Preset::default();
        preset.inputs[0] = Some("No Such Microphone (OpenPotato test)".into());
        preset.outputs[0] = Some("No Such Speakers (OpenPotato test)".into());
        preset.sample_rate = 96_000;
        preset.bind_ip = "127.0.0.1".into();
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();
        assert_eq!(engine.rate(), 96_000, "Quality sets the session rate");
        let w = engine.warnings();
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(
            w[0].starts_with("No Such Microphone") && w[0].contains("skipped"),
            "{w:?}"
        );
    }

    #[test]
    fn explains_exclusive_mode() {
        let e: Box<dyn Error + Send + Sync> =
            "Failed to initialize audio client: OS Error -2004287478".into();
        assert!(explain("Speakers (X)", &*e).contains("exclusive mode"));
    }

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
            jitter_ms: 0,
            ..Default::default()
        });
        preset.vban_out.push(VbanOut {
            bus: 0,
            to: rx.local_addr().unwrap().to_string(),
            name: "out".into(),
            ..Default::default()
        });
        preset.bind_ip = "127.0.0.1".into(); // loopback: no firewall prompt
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();
        assert_eq!(engine.rate(), DEFAULT_RATE);

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut buf = [0u8; 2048];
        let mut got = None;
        for counter in 0..40 {
            let pkt = potato_vban::Packet {
                sample_rate: DEFAULT_RATE,
                channels: 1,
                format: potato_core::Format::Float32,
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

    /// An input can be sent on its own (after its gain), and a disabled stream sends nothing.
    #[test]
    fn engine_sends_an_input_and_skips_disabled_streams() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let in_port = free_port();
        let mut preset = Preset::default();
        preset.graph.strips[0].gain = 0.5; // no routes: only the per-input send carries it
        preset.vban_in.push(VbanIn {
            strip: 0,
            port: in_port,
            name: "in".into(),
            jitter_ms: 0,
            ..Default::default()
        });
        let to = rx.local_addr().unwrap().to_string();
        preset.vban_out.push(VbanOut {
            strip: Some(0),
            to: to.clone(),
            name: "strip".into(),
            ..Default::default()
        });
        preset.vban_out.push(VbanOut {
            to,
            name: "off".into(),
            enabled: false,
            ..Default::default()
        });
        preset.bind_ip = "127.0.0.1".into(); // loopback: no firewall prompt
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut buf = [0u8; 2048];
        let mut names = Vec::new();
        let mut loud = None;
        for counter in 0..60 {
            let pkt = potato_vban::Packet {
                sample_rate: DEFAULT_RATE,
                channels: 1,
                format: potato_core::Format::Float32,
                name: "in".into(),
                counter,
                samples: vec![0.25; BLOCK],
            };
            potato_vban::send(&tx, SocketAddr::from(([127, 0, 0, 1], in_port)), &pkt).unwrap();
            while let Ok(n) = rx.recv(&mut buf) {
                let p = potato_vban::decode(&buf[..n]).unwrap();
                if p.samples.iter().any(|&s| s != 0.0) {
                    loud = Some(p.samples[0]);
                }
                names.push(p.name);
            }
        }
        drop(engine);
        assert!(names.iter().all(|n| n == "strip"), "{names:?}");
        assert!((loud.expect("the input was never sent") - 0.125).abs() < 1e-6);
    }

    fn free_port() -> u16 {
        UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// Overlapping named inputs: a stream goes to ONE input. An "everything from this PC" entry plus
    /// a single-stream entry (and an identical duplicate of it) must not play the stream twice.
    #[test]
    fn overlapping_inputs_never_play_a_stream_twice() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let in_port = free_port();
        let mut preset = Preset::default();
        let from = "127.0.0.1".to_string();
        for (strip, name) in [(0, ""), (1, "Spotify"), (2, "Spotify")] {
            preset.vban_in.push(VbanIn {
                strip,
                port: in_port,
                name: name.into(),
                from: from.clone(),
                jitter_ms: 0,
                ..Default::default()
            });
        }
        let to = rx.local_addr().unwrap().to_string();
        for strip in 0..3 {
            preset.vban_out.push(VbanOut { strip: Some(strip), to: to.clone(), name: format!("o{strip}"), ..Default::default() });
        }
        preset.bind_ip = "127.0.0.1".into();
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let dest = SocketAddr::from(([127, 0, 0, 1], in_port));
        let mut seen: std::collections::HashMap<String, std::collections::BTreeSet<u32>> = Default::default();
        let mut buf = [0u8; 2048];
        for counter in 0..80u32 {
            for (name, v) in [("Spotify", 0.1f32), ("Desktop audio", 0.2)] {
                let pkt = potato_vban::Packet {
                    sample_rate: DEFAULT_RATE,
                    channels: 1,
                    format: potato_core::Format::Float32,
                    name: name.into(),
                    counter,
                    samples: vec![v; BLOCK],
                };
                potato_vban::send(&a, dest, &pkt).unwrap();
            }
            while let Ok(n) = rx.recv(&mut buf) {
                let p = potato_vban::decode(&buf[..n]).unwrap();
                if let Some(x) = p.samples.iter().find(|&&x| x != 0.0) {
                    seen.entry(p.name).or_default().insert((x * 100.0).round() as u32);
                }
            }
        }
        drop(engine);
        let get = |o: &str| seen.get(o).map(|s| s.iter().copied().collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(get("o1"), [10], "the named entry plays only Spotify: {seen:?}");
        assert_eq!(get("o0"), [20], "the catch-all plays only what nothing else takes: {seen:?}");
        assert!(get("o2").is_empty(), "an identical duplicate plays nothing: {seen:?}");
    }

    /// One automatic listener: each new (sender, stream name) gets its own input, a second
    /// sender using the same name gets another, and a named entry still wins over the listener.
    #[test]
    fn auto_listener_gives_each_stream_its_own_input() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        let in_port = free_port();
        let mut preset = Preset::default();
        preset.vban_in.push(VbanIn {
            strip: STRIPS,
            port: in_port,
            jitter_ms: 0,
            auto: true,
            ..Default::default()
        });
        preset.vban_in.push(VbanIn {
            strip: 0,
            port: in_port,
            name: "Pinned".into(),
            jitter_ms: 0,
            ..Default::default()
        });
        let to = rx.local_addr().unwrap().to_string();
        for (strip, name) in [(0, "o0"), (5, "o5"), (6, "o6"), (7, "o7")] {
            preset.vban_out.push(VbanOut {
                strip: Some(strip),
                to: to.clone(),
                name: name.into(),
                ..Default::default()
            });
        }
        preset.bind_ip = "127.0.0.1".into();
        let engine = Engine::start(Arc::new(Shared::new(preset.graph)), &preset).unwrap();

        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = UdpSocket::bind("127.0.0.2:0").unwrap();
        let dest = SocketAddr::from(([127, 0, 0, 1], in_port));
        let mut level: std::collections::HashMap<String, f32> = Default::default();
        let mut buf = [0u8; 2048];
        for counter in 0..80u32 {
            // (socket, stream name, level): the last two share a name but not a sender.
            for (sock, name, v) in [
                (&a, "Spotify", 0.1f32),
                (&a, "Desktop audio", 0.2),
                (&b, "Spotify", 0.3),
                (&a, "Pinned", 0.4),
            ] {
                let pkt = potato_vban::Packet {
                    sample_rate: DEFAULT_RATE,
                    channels: 1,
                    format: potato_core::Format::Float32,
                    name: name.into(),
                    counter,
                    samples: vec![v; BLOCK],
                };
                potato_vban::send(sock, dest, &pkt).unwrap();
            }
            while let Ok(n) = rx.recv(&mut buf) {
                let p = potato_vban::decode(&buf[..n]).unwrap();
                if let Some(x) = p.samples.iter().find(|&&x| x != 0.0) {
                    level.insert(p.name, *x);
                }
            }
        }
        let claims = engine.claims();
        let stats = engine.net_stats();
        drop(engine);
        let got: Vec<_> = claims.iter().map(|c| (c.strip, c.name.as_str(), c.from.as_str())).collect();
        assert_eq!(
            got,
            [(5, "Spotify", "127.0.0.1"), (6, "Desktop audio", "127.0.0.1"), (7, "Spotify", "127.0.0.2")]
        );
        // Every input carries only its own stream, and the named entry took "Pinned".
        for (out, want) in [("o0", 0.4), ("o5", 0.1), ("o6", 0.2), ("o7", 0.3)] {
            let x = level.get(out).copied().unwrap_or(0.0);
            assert!((x - want).abs() < 1e-6, "{out}: {x} vs {want}; {level:?}");
        }
        // Slots nobody claimed stay out of the stats: 1 named + 3 claimed inputs.
        assert_eq!(stats.iter().filter(|s| s.dir == "in").count(), 4, "{stats:?}");
    }

    /// Two engines chained over UDP on localhost, paced in real time like a live stream:
    /// source -> engine A (strip 1 -> A1) -> VBAN int16 stereo -> engine B -> VBAN float32 -> listener.
    /// Each packet carries a marker level, so the listener measures loss and per-packet latency.
    #[test]
    fn two_engines_vban_chain_loopback() {
        use potato_core::Format;
        const N: u32 = 600; // 3.2 s at 48 kHz, 256 frames per packet
        let (port_a, port_b) = (free_port(), free_port());
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();

        let chain = |port: u16, to: String, format: Format, channels: usize| {
            let mut p = Preset::default();
            p.graph.strips[0].routes[0] = true;
            p.vban_in.push(VbanIn {
                strip: 0,
                port,
                name: "s".into(),
                ..Default::default()
            });
            p.vban_out.push(VbanOut {
                bus: 0,
                to,
                name: "s".into(),
                format,
                channels,
                ..Default::default()
            });
            p.bind_ip = "127.0.0.1".into(); // loopback: no firewall prompt
            Engine::start(Arc::new(Shared::new(p.graph)), &p).unwrap()
        };
        let b = chain(
            port_b,
            rx.local_addr().unwrap().to_string(),
            Format::Float32,
            1,
        );
        let a = chain(port_a, format!("127.0.0.1:{port_b}"), Format::Int16, 2);

        let listener = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let mut got = Vec::new(); // (arrival, marker, counter)
            while let Ok(n) = rx.recv(&mut buf) {
                let p = potato_vban::decode(&buf[..n]).unwrap();
                got.push((
                    Instant::now(),
                    (p.samples[0] * 1024.0).round() as u32,
                    p.counter,
                ));
            }
            got
        });

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = SocketAddr::from(([127, 0, 0, 1], port_a));
        let start = Instant::now();
        let mut sent_at = Vec::new();
        for k in 0..N {
            let due =
                start + Duration::from_secs_f64((k as usize * BLOCK) as f64 / DEFAULT_RATE as f64);
            if let Some(w) = due.checked_duration_since(Instant::now()) {
                thread::sleep(w);
            }
            let marker = k % 900 + 1; // level marker/1024, exact enough through int16
            let pkt = potato_vban::Packet {
                sample_rate: DEFAULT_RATE,
                channels: 1,
                format: Format::Float32,
                name: "s".into(),
                counter: k,
                samples: vec![marker as f32 / 1024.0; BLOCK],
            };
            sent_at.push(Instant::now());
            potato_vban::send(&tx, to, &pkt).unwrap();
        }
        let got = listener.join().unwrap();
        let (sa, sb) = (a.net_stats(), b.net_stats());
        drop((a, b));

        let gaps = got.windows(2).filter(|w| w[1].2 != w[0].2 + 1).count();
        let mut seen: Vec<u32> = got.iter().map(|g| g.1).filter(|&m| m > 0).collect();
        seen.dedup();
        let mut lat_ms: Vec<f64> = got
            .iter()
            .filter(|g| g.1 > 0)
            .map(|&(t, m, _)| (t - sent_at[(m - 1) as usize]).as_secs_f64() * 1000.0)
            .collect();
        lat_ms.sort_by(f64::total_cmp);
        let pct = |q: f64| lat_ms[((lat_ms.len() - 1) as f64 * q) as usize];
        eprintln!(
            "VBAN chain: sent {N}, received {} packets, {} distinct markers, {gaps} counter gaps; latency ms p50 {:.2} p99 {:.2} max {:.2}; A in {:?}; B in {:?}",
            got.len(), seen.len(), pct(0.5), pct(0.99), pct(1.0),
            (sa[0].packets, sa[0].lost, sa[0].late, sa[0].jitter_ms),
            (sb[0].packets, sb[0].lost, sb[0].late, sb[0].jitter_ms),
        );
        assert_eq!(seen, (1..=N).collect::<Vec<_>>(), "every packet, in order");
        assert_eq!(gaps, 0);
        assert_eq!((sa[0].lost, sb[0].lost, sb[0].late), (0, 0, 0));
        assert_eq!((sb[0].channels, sb[0].format), (2, Format::Int16));
        assert!(pct(0.5) < 30.0, "median latency {:.1} ms", pct(0.5));
    }
}

#[cfg(test)]
mod unnumbered_tests {
    use super::unnumbered;
    #[test]
    fn strips_windows_number() {
        assert_eq!(
            unnumbered("Microphone Array (3- OpenPotato Desktop)"),
            "Microphone Array (OpenPotato Desktop)"
        );
        assert_eq!(
            unnumbered("Speakers (OpenPotato Mic)"),
            "Speakers (OpenPotato Mic)"
        );
        assert_eq!(unnumbered("Speakers (USB-UAC AP)"), "Speakers (USB-UAC AP)");
        assert_eq!(
            unnumbered("Speakers (3- USB-UAC AP)"),
            "Speakers (USB-UAC AP)"
        );
        assert_eq!(unnumbered("Line In"), "Line In");
    }
}
