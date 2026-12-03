//! Headless driver: list devices, run a preset, or send a VBAN test tone.
//!   potato-cli devices
//!   potato-cli preset-template > preset.json
//!   potato-cli run preset.json
//!   potato-cli vban-tone <ip:port> <stream-name>
use potato_core::Preset;
use potato_io::{list_devices, Engine, Shared};
use std::{error::Error, fs, net::UdpSocket, sync::Arc, thread, time::Duration};

type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("devices") => println!("{}", serde_json::to_string_pretty(&list_devices()?)?),
        Some("preset-template") => {
            println!("{}", serde_json::to_string_pretty(&Preset::default())?)
        }
        Some("run") => {
            let path = args.get(2).ok_or("usage: potato-cli run <preset.json>")?;
            let preset: Preset = serde_json::from_str(&fs::read_to_string(path)?)?;
            let shared = Arc::new(Shared::new(preset.graph));
            let _engine = Engine::start(shared.clone(), &preset)?;
            eprintln!("running; Ctrl+C to stop");
            loop {
                thread::sleep(Duration::from_millis(500));
                let (s, b) = shared.take_peaks();
                eprintln!("strip peaks {:?}\nbus peaks   {:?}", round(&s), round(&b));
            }
        }
        Some("vban-tone") => {
            let to = args
                .get(2)
                .ok_or("usage: potato-cli vban-tone <ip:port> <name>")?;
            let name = args
                .get(3)
                .ok_or("usage: potato-cli vban-tone <ip:port> <name>")?;
            vban_tone(to, name)?;
        }
        _ => eprintln!(
            "usage: potato-cli devices | preset-template | run <file> | vban-tone <ip:port> <name>"
        ),
    }
    Ok(())
}

fn round<const N: usize>(v: &[f32; N]) -> Vec<String> {
    v.iter().map(|x| format!("{x:.2}")).collect()
}

/// Send 3 s of a 1 kHz tone as VBAN float32 @ 48 kHz, mono, 256 frames per packet.
fn vban_tone(to: &str, name: &str) -> Res<()> {
    use potato_vban::{max_frames, send, Packet};
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let to = to.parse()?;
    let rate = 48_000u32;
    let total = rate as usize * 3;
    let mut counter = 0u32;
    let mut phase = 0usize;
    let mut sent = 0;
    while sent < total {
        let frames = max_frames(1).min(total - sent);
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
                name: name.into(),
                counter,
                samples,
            },
        )?;
        counter = counter.wrapping_add(1);
        phase += frames;
        sent += frames;
        thread::sleep(Duration::from_secs_f64(frames as f64 / rate as f64));
    }
    Ok(())
}
