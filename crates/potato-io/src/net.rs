//! VBAN network streams: receivers (reorder buffer, jitter prefill, timeouts) and senders,
//! with live per-stream stats for the UI.
use crate::{wake, Waker, BLOCK, RING};
use potato_core::{fold, IN_CH};
use potato_core::{peak, Format};
use potato_vban::{decode, max_frames, Packet, HEADER_LEN};
use ringbuf::{traits::*, HeapProd};
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
    time::{Duration, Instant},
};

/// No packet for this long: the stream is reported as timed out and re-primes on return.
const TIMEOUT: Duration = Duration::from_millis(500);
/// Packets held while waiting for a missing one before it is declared lost.
const REORDER_DEPTH: usize = 3;
/// Gaps up to this many packets are filled with silence (keeps timing); longer ones are skipped.
const FILL_MAX: u32 = 4;
/// A counter jump bigger than this means the sender restarted: resynchronise.
const RESYNC: u32 = 1024;
/// Adaptive jitter buffer: each stall grows the delay by GROW_MS (up to MAX_MS); after SHRINK_AFTER
/// without a stall it gives back SHRINK_MS at a time, down to the configured value.
const GROW_MS: usize = 20;
const MAX_MS: usize = 200;
const SHRINK_MS: usize = 5;
const SHRINK_AFTER: Duration = Duration::from_secs(10);

/// Live status of one stream, as shown in the UI's Network panel.
#[derive(Clone, Debug, Default, Serialize)]
pub struct NetStat {
    /// "in" or "out".
    pub dir: &'static str,
    /// Position in `preset.vban_in` or `preset.vban_out`.
    pub index: usize,
    pub name: String,
    /// "waiting" | "live" | "timeout" | "rate" (sample-rate mismatch) | "error".
    pub state: &'static str,
    /// Sender address (in) or destination (out).
    pub peer: String,
    pub rate: u32,
    pub channels: usize,
    pub format: Format,
    pub packets: u64,
    pub lost: u64,
    /// Arrived too late (after the reorder window) or duplicated, and dropped.
    pub late: u64,
    pub bytes: u64,
    /// RFC 3550-style interarrival jitter.
    pub jitter_ms: f32,
    /// Audio queued for the mixer (in only).
    pub buffer_ms: f32,
    /// Jitter buffer now in force: the configured value, grown after stalls (in only).
    pub target_ms: f32,
    /// Peak level since the previous snapshot.
    pub peak: f32,
    pub age_ms: u64,
    pub error: String,
    /// Incoming only: the input strip this stream plays on.
    pub strip: usize,
    /// Slot of an auto listener; shown only once `claimed` by a stream.
    pub auto: bool,
    pub claimed: bool,
    #[serde(skip)]
    last: Option<Instant>,
    #[serde(skip)]
    rate_bad: bool,
    #[serde(skip)]
    failing: bool,
}

pub(crate) type Stat = Arc<Mutex<NetStat>>;

pub(crate) fn new_stat(dir: &'static str, index: usize, name: &str) -> Stat {
    Arc::new(Mutex::new(NetStat {
        dir,
        index,
        name: name.to_string(),
        ..Default::default()
    }))
}

/// An input an auto listener gave to a stream it heard first (the UI saves it as a named entry).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Claim {
    pub strip: usize,
    pub port: u16,
    pub name: String,
    pub from: String,
    pub jitter_ms: u32,
}

pub(crate) type Claims = Arc<Mutex<Vec<Claim>>>;

/// Copy out a stream's stats with its state worked out, and restart its peak hold.
pub(crate) fn snapshot(stat: &Stat) -> NetStat {
    let mut s = stat.lock().unwrap();
    let mut out = s.clone();
    s.peak = 0.0;
    out.age_ms = s.last.map_or(0, |t| t.elapsed().as_millis() as u64);
    out.state = match (out.dir, s.last) {
        ("out", _) if s.failing => "error",
        ("out", _) => "live",
        (_, None) => "waiting",
        (_, Some(t)) if t.elapsed() > TIMEOUT => "timeout",
        _ if s.rate_bad => "rate",
        _ => "live",
    };
    out
}

/// A stream seen on a listening port (whether or not a strip takes it): one per
/// (sender, port, stream name), kept live while packets arrive.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Heard {
    pub name: String,
    pub from: String,
    pub port: u16,
    pub rate: u32,
    pub channels: usize,
    pub format: Format,
    /// Loudest sample since the previous read (0..1), for a level meter.
    pub peak: f32,
    pub packets: u64,
    /// Time since the last packet; a stream not heard for HEARD_KEEP is dropped from the list.
    pub age_ms: u64,
    #[serde(skip)]
    last: Option<Instant>,
}

/// How long a silent stream stays in the heard list.
const HEARD_KEEP: Duration = Duration::from_secs(10);

fn note_heard(list: &Mutex<Vec<Heard>>, p: &Packet, from: SocketAddr, port: u16) {
    let mut l = list.lock().unwrap();
    let ip = from.ip().to_string();
    let pk = p.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let now = Some(Instant::now());
    if let Some(h) = l
        .iter_mut()
        .find(|h| h.name == p.name && h.from == ip && h.port == port)
    {
        (h.peak, h.packets, h.last) = (h.peak.max(pk), h.packets + 1, now);
        (h.rate, h.channels, h.format) = (p.sample_rate, p.channels, p.format);
    } else {
        l.push(Heard {
            name: p.name.clone(),
            from: ip,
            port,
            rate: p.sample_rate,
            channels: p.channels,
            format: p.format,
            peak: pk,
            packets: 1,
            age_ms: 0,
            last: now,
        });
    }
}

/// The list as the UI sees it: streams silent for HEARD_KEEP dropped, ages filled in, peaks reset.
pub(crate) fn heard_snapshot(list: &Mutex<Vec<Heard>>) -> Vec<Heard> {
    let mut l = list.lock().unwrap();
    l.retain(|h| h.last.is_none_or(|t| t.elapsed() < HEARD_KEEP));
    l.iter_mut()
        .map(|h| {
            let mut o = h.clone();
            o.age_ms = h.last.map_or(0, |t| t.elapsed().as_millis() as u64);
            h.peak = 0.0;
            o
        })
        .collect()
}

/// Listen on `port` for `dur` and list the VBAN audio streams heard. Fails if the port is busy
/// (for example, a running session already listens there; its own list covers that case).
pub fn scan(bind: IpAddr, port: u16, dur: Duration) -> std::io::Result<Vec<Heard>> {
    let sock = UdpSocket::bind((bind, port))?;
    sock.set_read_timeout(Some(Duration::from_millis(50)))?;
    let heard = Mutex::new(Vec::new());
    let mut buf = [0u8; 2048];
    let t0 = Instant::now();
    while t0.elapsed() < dur {
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            if let Ok(p) = decode(&buf[..n]) {
                note_heard(&heard, &p, from, port);
            }
        }
    }
    Ok(heard.into_inner().unwrap())
}

/// Puts packets back in counter order. A packet missing while more than REORDER_DEPTH later
/// ones wait is declared lost; short gaps come out as silence so timing is kept.
#[derive(Default)]
pub(crate) struct Reorder {
    next: Option<u32>,
    pending: Vec<(u32, Vec<f32>)>,
    pub lost: u64,
    pub late: u64,
}

impl Reorder {
    pub fn push(&mut self, c: u32, block: Vec<f32>, out: &mut impl FnMut(&[f32])) {
        let next = *self.next.get_or_insert(c);
        let d = c.wrapping_sub(next) as i32;
        if d.unsigned_abs() > RESYNC {
            self.reset();
            self.next = Some(c);
        } else if d < 0 || self.pending.iter().any(|(k, _)| *k == c) {
            self.late += 1;
            return;
        }
        self.pending.push((c, block));
        loop {
            let next = self.next.unwrap();
            if let Some(i) = self.pending.iter().position(|(k, _)| *k == next) {
                out(&self.pending.swap_remove(i).1);
                self.next = Some(next.wrapping_add(1));
            } else if self.pending.len() > REORDER_DEPTH {
                let (first, len) = self
                    .pending
                    .iter()
                    .map(|(k, b)| (*k, b.len()))
                    .min_by_key(|(k, _)| k.wrapping_sub(next))
                    .unwrap();
                let gap = first.wrapping_sub(next);
                self.lost += gap as u64;
                if gap <= FILL_MAX {
                    for _ in 0..gap {
                        out(&vec![0.0; len]);
                    }
                }
                self.next = Some(first);
            } else {
                break;
            }
        }
    }

    pub fn reset(&mut self) {
        self.next = None;
        self.pending.clear();
    }
}

/// One incoming stream feeding one strip.
pub(crate) struct RxStream {
    pub name: String,
    pub from: Option<IpAddr>,
    /// Auto slot: a free strip waiting for a stream that no named entry takes. `from` and `name`
    /// are filled in by `claim`; until then the slot accepts nothing.
    pub auto: bool,
    pub claimed: bool,
    pub strip: usize,
    /// Samples (interleaved stereo) to hold before playing: the jitter buffer, as adapted.
    pub prefill: usize,
    /// The configured jitter buffer: the floor the adaptive one shrinks back to.
    base_prefill: usize,
    /// When the buffer last grew or shrank (or the stream started).
    adapted: Instant,
    pub prod: HeapProd<f32>,
    pub stat: Stat,
    reorder: Reorder,
    hold: Vec<f32>,
    primed: bool,
    /// (arrival, counter, frames) of the previous packet, for jitter.
    prev: Option<(Instant, u32, usize)>,
    last: Option<Instant>,
}

impl RxStream {
    pub fn new(
        name: String,
        from: Option<IpAddr>,
        prefill: usize,
        prod: HeapProd<f32>,
        stat: Stat,
    ) -> Self {
        RxStream {
            name,
            from,
            auto: false,
            claimed: false,
            strip: 0,
            prefill,
            base_prefill: prefill,
            adapted: Instant::now(),
            prod,
            stat,
            reorder: Reorder::default(),
            hold: Vec::new(),
            primed: false,
            prev: None,
            last: None,
        }
    }

    /// A free strip that an auto listener hands to the first new stream it hears. `from` is the
    /// listener's sender filter.
    pub fn auto_slot(
        strip: usize,
        from: Option<IpAddr>,
        prefill: usize,
        prod: HeapProd<f32>,
        stat: Stat,
    ) -> Self {
        {
            let mut st = stat.lock().unwrap();
            (st.auto, st.strip) = (true, strip);
        }
        let mut s = RxStream::new(String::new(), from, prefill, prod, stat);
        (s.auto, s.strip) = (true, strip);
        s
    }

    fn claim(&mut self, p: &Packet, from: SocketAddr, port: u16, jitter_ms: u32, claims: &Claims) {
        (self.claimed, self.name, self.from) = (true, p.name.clone(), Some(from.ip()));
        let mut st = self.stat.lock().unwrap();
        (st.claimed, st.name) = (true, p.name.clone());
        claims.lock().unwrap().push(Claim {
            strip: self.strip,
            port,
            name: p.name.clone(),
            from: from.ip().to_string(),
            jitter_ms,
        });
    }

    fn accepts(&self, p: &Packet, from: SocketAddr) -> bool {
        if self.auto {
            return self.claimed && self.name == p.name && self.from == Some(from.ip());
        }
        (self.name.is_empty() || self.name == p.name) && self.from.is_none_or(|ip| ip == from.ip())
    }

    /// After a dropout, start over: re-prime the jitter buffer and resync the counter.
    fn check_timeout(&mut self, now: Instant) {
        if self.last.is_some_and(|t| now - t > TIMEOUT) {
            self.last = None;
            self.primed = false;
            self.hold.clear();
            self.reorder.reset();
            self.prev = None;
        }
    }

    fn take(&mut self, p: &Packet, from: SocketAddr, bytes: usize, rate: u32) {
        let now = Instant::now();
        let gap = self.last.map_or(Duration::ZERO, |t| now - t);
        self.last = Some(now);
        let mut st = self.stat.lock().unwrap();
        st.last = Some(now);
        st.packets += 1;
        st.bytes += bytes as u64;
        st.peer = from.to_string();
        (st.rate, st.channels, st.format) = (p.sample_rate, p.channels, p.format);
        st.rate_bad = p.sample_rate != rate;
        if st.rate_bad {
            return; // ponytail: no resampling; add rubato SRC per stream to accept other rates
        }
        let ch = p.channels;
        let frames = p.samples.len() / ch;
        // Arrival spacing minus the audio the previous packet(s) carried: jitter (RFC 3550).
        if let Some((t, c, f)) = self.prev {
            let audio = p.counter.wrapping_sub(c) as f64 * f as f64 / rate as f64;
            let d = (((now - t).as_secs_f64() - audio).abs() * 1000.0) as f32;
            st.jitter_ms += (d - st.jitter_ms) / 16.0;
        }
        self.prev = Some((now, p.counter, frames));
        // Strips are stereo: first two channels, a mono stream on both sides.
        let mono: Vec<f32> = p
            .samples
            .chunks_exact(ch)
            .flat_map(|f| [f[0], *f.get(1).unwrap_or(&f[0])])
            .collect();
        st.peak = st.peak.max(peak(&mono));
        let (prod, hold, primed) = (&mut self.prod, &mut self.hold, &mut self.primed);
        // Ran dry (a gap longer than the jitter buffer, then the buffer found nearly empty): fill
        // it up again before playing, rather than feeding the mixer a trickle that crackles on
        // every late packet. A short gap with a low buffer is just a fast reader, not a stall.
        let held = Duration::from_secs_f64((self.prefill / IN_CH) as f64 / rate as f64);
        let step = |ms: usize| (rate as usize * ms / 1000 * IN_CH).min(RING / 4);
        if *primed
            && gap > held.max(Duration::from_millis(5))
            && prod.occupied_len() < BLOCK * IN_CH
        {
            *primed = false;
            // Stalled: the network (or the sender's CPU) needs a deeper buffer than set.
            self.prefill = (self.prefill + step(GROW_MS)).min(step(MAX_MS).max(self.base_prefill));
            self.adapted = now;
        } else if self.prefill > self.base_prefill && now - self.adapted > SHRINK_AFTER {
            self.prefill = self.prefill.saturating_sub(step(SHRINK_MS)).max(self.base_prefill);
            self.adapted = now;
        }
        let prefill = self.prefill;
        // Grown well past its target (the sender's clock runs a little fast, or a burst after
        // a stall): drop blocks until it is back, so the delay stays put instead of creeping up.
        let high = 2 * prefill.max(BLOCK * IN_CH) + 2 * BLOCK * IN_CH;
        self.reorder.push(p.counter, mono, &mut |b: &[f32]| {
            if *primed {
                if prod.occupied_len() + b.len() <= high {
                    prod.push_slice(b);
                }
            } else {
                hold.extend_from_slice(b);
                if hold.len() >= prefill {
                    prod.push_slice(hold);
                    hold.clear();
                    *primed = true;
                }
            }
        });
        (st.lost, st.late) = (self.reorder.lost, self.reorder.late);
        st.buffer_ms = (self.prod.occupied_len() / IN_CH) as f32 * 1000.0 / rate as f32;
        st.target_ms = (self.prefill / IN_CH) as f32 * 1000.0 / rate as f32;
    }
}

/// Receive on one socket and hand each packet to every named stream that accepts it. A packet
/// no named stream takes goes to the auto slot of its (sender, name), claiming a free one the
/// first time; with none left it is dropped (the UI lists it as heard, without an input).
pub(crate) fn receive(
    sock: &UdpSocket,
    running: &AtomicBool,
    waker: &Waker,
    rate: u32,
    mut streams: Vec<RxStream>,
    heard: &Mutex<Vec<Heard>>,
    claims: &Claims,
    jitter_ms: u32,
) {
    let port = sock.local_addr().map_or(0, |a| a.port());
    let mut buf = [0u8; 2048]; // max VBAN packet is 28 + 1436 bytes
    while running.load(Ordering::Relaxed) {
        let got = sock.recv_from(&mut buf);
        let now = Instant::now();
        for s in streams.iter_mut() {
            s.check_timeout(now);
        }
        let Ok((n, from)) = got else { continue }; // read timeout
        let Ok(p) = decode(&buf[..n]) else { continue };
        note_heard(heard, &p, from, port);
        // A packet goes to ONE input: the most specific named entry that accepts it (a stream
        // name beats "every stream", a sender beats "any sender", the first of equals wins), so a
        // stream is never heard twice because two entries overlap.
        let named = streams
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.auto && s.accepts(&p, from))
            .map(|(i, s)| (i, (!s.name.is_empty()) as u8 * 2 + s.from.is_some() as u8))
            .fold(None, |best: Option<(usize, u8)>, c| match best {
                Some(b) if b.1 >= c.1 => Some(b),
                _ => Some(c),
            });
        let taken = named.is_some();
        if let Some((i, _)) = named {
            streams[i].take(&p, from, n, rate);
        }
        if !taken {
            let i = streams
                .iter()
                .position(|s| s.auto && s.accepts(&p, from))
                .or_else(|| {
                    let i = streams.iter().position(|s| {
                        s.auto && !s.claimed && s.from.is_none_or(|ip| ip == from.ip())
                    })?;
                    streams[i].claim(&p, from, port, jitter_ms, claims);
                    Some(i)
                });
            if let Some(i) = i {
                streams[i].take(&p, from, n, rate);
            }
        }
        wake(waker);
    }
}

/// One outgoing stream carrying one bus, sent from the mixer thread.
pub(crate) struct TxStream {
    pub bus: usize,
    /// Some(i): carries input strip i instead of the bus (the mixer picks the source).
    pub strip: Option<usize>,
    pub sock: UdpSocket,
    pub to: SocketAddr,
    pub name: String,
    pub format: Format,
    pub channels: usize,
    pub rate: u32,
    pub counter: u32,
    pub stat: Stat,
}

impl TxStream {
    /// Send one mixed block (a bus's [front L, front R, back L, back R]), folded to stereo
    /// (or mono for 1 channel), split into as many packets as the 1436-byte limit needs.
    pub fn send(&mut self, bus: &[[f32; BLOCK]]) {
        let lr: Vec<[f32; 2]> = (0..BLOCK)
            .map(|k| [fold(bus[0][k], bus[2][k]), fold(bus[1][k], bus[3][k])])
            .collect();
        let mut st = self.stat.lock().unwrap();
        st.peak = st.peak.max(
            lr.iter()
                .fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs())),
        );
        let chans = self.channels;
        for chunk in lr.chunks(max_frames(chans, self.format)) {
            let pkt = Packet {
                sample_rate: self.rate,
                channels: self.channels,
                format: self.format,
                name: self.name.clone(),
                counter: self.counter,
                samples: chunk
                    .iter()
                    .flat_map(|f| {
                        let mono = (f[0] + f[1]) * 0.5;
                        (0..chans).map(move |c| if chans == 1 { mono } else { f[c % 2] })
                    })
                    .collect(),
            };
            self.counter = self.counter.wrapping_add(1);
            // A lost UDP packet is not fatal; the receiver plays silence for it.
            match potato_vban::send(&self.sock, self.to, &pkt) {
                Ok(()) => {
                    st.packets += 1;
                    st.bytes += (HEADER_LEN + pkt.samples.len() * self.format.bytes()) as u64;
                    st.last = Some(Instant::now());
                    st.failing = false;
                }
                Err(e) => {
                    st.lost += 1;
                    st.error = e.to_string();
                    st.failing = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(order: &[u32]) -> (Vec<f32>, Reorder) {
        let mut r = Reorder::default();
        let mut got = Vec::new();
        for &c in order {
            r.push(c, vec![c as f32 + 1.0], &mut |b: &[f32]| {
                got.extend_from_slice(b)
            });
        }
        (got, r)
    }

    #[test]
    fn reorders_swapped_packets() {
        let (got, r) = run(&[0, 2, 1, 3]);
        assert_eq!(got, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!((r.lost, r.late), (0, 0));
    }

    #[test]
    fn missing_packet_becomes_silence_after_window() {
        let (got, r) = run(&[0, 2, 3, 4, 5]);
        assert_eq!(got, [1.0, 0.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(r.lost, 1);
        let (_, r) = run(&[0, 2, 3, 4, 5, 1]); // arrives after being given up
        assert_eq!(r.late, 1);
    }

    #[test]
    fn duplicate_is_dropped_and_restart_resyncs() {
        let (got, r) = run(&[5, 5, 6]);
        assert_eq!(got, [6.0, 7.0]);
        assert_eq!(r.late, 1);
        let (got, _) = run(&[90_000, 90_001, 3, 4]); // sender restarted
        assert_eq!(got, [90_001.0, 90_002.0, 4.0, 5.0]);
    }

    #[test]
    fn counter_wraps() {
        let (got, r) = run(&[u32::MAX, 0, 1]);
        assert_eq!(got.len(), 3);
        assert_eq!(r.lost, 0);
    }

    /// Packets of 256 stereo frames, prefill 4 blocks: plays only once primed, re-primes after
    /// running dry, and drops blocks once well past the target.
    #[test]
    fn reprimes_after_running_dry_and_caps_growth() {
        use ringbuf::HeapRb;
        let (prod, mut cons) = HeapRb::<f32>::new(65_536).split();
        let blk = BLOCK * IN_CH;
        let from: SocketAddr = "192.0.2.1:6980".parse().unwrap();
        let mut rx = RxStream::new(String::new(), None, 4 * blk, prod, new_stat("in", 0, "t"));
        let mut c = 0;
        let mut send = |rx: &mut RxStream| {
            let p = Packet {
                sample_rate: 48_000,
                channels: 2,
                format: Format::Float32,
                name: "t".into(),
                counter: c,
                samples: vec![0.1; blk],
            };
            c += 1;
            rx.take(&p, from, 0, 48_000);
        };
        // Reorder holds REORDER_DEPTH packets back; nothing plays before the prefill is met.
        for _ in 0..3 {
            send(&mut rx);
        }
        assert_eq!(cons.occupied_len(), 0);
        for _ in 0..4 {
            send(&mut rx);
        }
        assert!(
            cons.occupied_len() >= 4 * blk,
            "primed: {}",
            cons.occupied_len()
        );
        // Drained while no packet came for a while (a network stall): refill before playing.
        cons.clear();
        rx.last = Some(Instant::now() - Duration::from_millis(200));
        send(&mut rx);
        assert_eq!(cons.occupied_len(), 0, "re-priming, not trickling");
        for _ in 0..8 {
            send(&mut rx); // the grown buffer (one step deeper) takes a few more packets to fill
        }
        assert!(cons.occupied_len() >= 4 * blk);
        // That stall grew the buffer by one step (and a calm 10 s later it gives it back).
        let grown = rx.prefill;
        assert_eq!(grown, 4 * blk + 48_000 * GROW_MS / 1000 * IN_CH, "grew after the stall");
        rx.adapted = Instant::now() - SHRINK_AFTER - Duration::from_secs(1);
        send(&mut rx);
        assert_eq!(rx.prefill, grown - 48_000 * SHRINK_MS / 1000 * IN_CH, "shrinks slowly");
        assert!(rx.prefill >= rx.base_prefill);
        // Drained by a fast reader with packets still arriving on time: keep playing.
        cons.clear();
        send(&mut rx);
        assert!(cons.occupied_len() > 0, "no re-prime without a stall");
        // A burst with nobody reading: capped at twice the target plus two blocks.
        for _ in 0..50 {
            send(&mut rx);
        }
        assert!(
            cons.occupied_len() <= 2 * rx.prefill + 2 * blk,
            "capped: {}",
            cons.occupied_len()
        );
    }
}
