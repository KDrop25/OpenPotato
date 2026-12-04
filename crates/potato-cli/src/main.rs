//! Headless driver: list devices, run a preset, or send a VBAN test tone.
//!   potato-cli devices
//!   potato-cli cables
//!   potato-cli preset-template > preset.json
//!   potato-cli run preset.json
//!   potato-cli import-voicemeeter VoiceMeeterSettings.xml > preset.json
//!   potato-cli vban-tone <ip:port> <stream-name> [sample-rate]
//!   potato-cli loopback-test <cable-playback-device> <cable-capture-device> [other-capture]
use potato_core::Preset;
use potato_io::{find_cables, list_devices, Engine, Shared};
use std::{error::Error, fs, net::UdpSocket, sync::Arc, thread, time::Duration};

type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("devices") => println!("{}", serde_json::to_string_pretty(&list_devices()?)?),
        Some("cables") => println!("{}", serde_json::to_string_pretty(&find_cables(&list_devices()?))?),
        Some("preset-template") => {
            println!("{}", serde_json::to_string_pretty(&Preset::default())?)
        }
        Some("import-voicemeeter") => {
            let path = args.get(2).ok_or("usage: potato-cli import-voicemeeter <settings.xml>")?;
            let d = list_devices()?;
            let (p, notes) = potato_core::voicemeeter::import(&fs::read_to_string(path)?, &d.inputs, &d.outputs)?;
            notes.iter().for_each(|n| eprintln!("note: {n}"));
            println!("{}", serde_json::to_string_pretty(&p)?);
        }
        Some("run") => {
            let path = args.get(2).ok_or("usage: potato-cli run <preset.json>")?;
            let preset: Preset = serde_json::from_str(&fs::read_to_string(path)?)?;
            let shared = Arc::new(Shared::new(preset.graph));
            let engine = Engine::start(shared.clone(), &preset)?;
            eprintln!("running at {} Hz; Ctrl+C to stop", engine.rate());
            loop {
                thread::sleep(Duration::from_millis(500));
                let (s, b) = shared.take_peaks();
                eprintln!("strip peaks {:?}\nbus peaks   {:?}", round(&s), round(&b));
                for n in engine.net_stats() {
                    eprintln!(
                        "vban {} {:?} {} {}: {} pkts, {} lost, {} late, jitter {:.2} ms",
                        n.dir, n.name, n.state, n.peer, n.packets, n.lost, n.late, n.jitter_ms
                    );
                }
            }
        }
        Some("vban-tone") => {
            let to = args
                .get(2)
                .ok_or("usage: potato-cli vban-tone <ip:port> <name> [rate]")?;
            let name = args
                .get(3)
                .ok_or("usage: potato-cli vban-tone <ip:port> <name> [rate]")?;
            let rate = args.get(4).map(|r| r.parse()).transpose()?.unwrap_or(48_000);
            vban_tone(to, name, rate)?;
        }
        Some("loopback-test") => {
            let usage = "usage: potato-cli loopback-test <cable playback device> <cable capture device>";
            let (play, cap) = (args.get(2).ok_or(usage)?, args.get(3).ok_or(usage)?);
            let r = potato_io::loopback_test(play, cap, args.get(4).map(String::as_str))?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            if r.correlation < 0.95 {
                return Err(format!("FAIL: recording does not match the signal (correlation {:.3})", r.correlation).into());
            }
            if r.other_peak.is_some_and(|p| p > 1e-4) {
                return Err("FAIL: the other cable heard the signal (cross-talk)".into());
            }
            println!("PASS");
        }
        _ => eprintln!(
            "usage: potato-cli devices | cables | preset-template | run <file> | import-voicemeeter <xml> | vban-tone <ip:port> <name> [rate] | loopback-test <play> <capture>"
        ),
    }
    Ok(())
}

fn round<const N: usize>(v: &[f32; N]) -> Vec<String> {
    v.iter().map(|x| format!("{x:.2}")).collect()
}

/// Send 3 s of a 1 kHz tone as VBAN float32, mono, 256 frames per packet.
/// The rate must match the receiving session's rate (it does not resample).
fn vban_tone(to: &str, name: &str, rate: u32) -> Res<()> {
    use potato_vban::{max_frames, send, Format, Packet};
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let to = to.parse()?;
    let total = rate as usize * 3;
    let mut counter = 0u32;
    let mut phase = 0usize;
    let mut sent = 0;
    let start = std::time::Instant::now();
    while sent < total {
        let frames = max_frames(1, Format::Float32).min(total - sent);
        let samples: Vec<f32> = (0..frames)
            .map(|k| {
                let t = (phase + k) as f32 / rate as f32;
                0.3 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
            })
            .collect();
        send(
            &sock,
            to,
            &Packet {
                sample_rate: rate,
                channels: 1,
                format: Format::Float32,
                name: name.into(),
                counter,
                samples,
            },
        )?;
        counter = counter.wrapping_add(1);
        phase += frames;
        sent += frames;
        // Pace against an absolute deadline: an oversleep (Windows timers are coarse) is made up
        // on the next packet instead of slowing the whole stream down.
        let due = start + Duration::from_secs_f64(sent as f64 / rate as f64);
        if let Some(wait) = due.checked_duration_since(std::time::Instant::now()) {
            thread::sleep(wait);
        }
    }
    Ok(())
}
