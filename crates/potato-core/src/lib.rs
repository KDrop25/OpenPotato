//! Mixer model and block mixing math. No I/O, no threads, so it is unit-testable.
//! Clean-room: written from the design in docs/DESIGN.md, not from VB-Audio code.
use serde::{Deserialize, Serialize};

pub mod dsp;
pub mod voicemeeter;
pub use dsp::{Band, BandKind, Comp, Eq, Gate, Limiter, Modulation, Processor, Tone, Xy};

/// 5 hardware + 3 virtual inputs.
pub const STRIPS: usize = 8;
/// 5 hardware + 3 virtual outputs.
pub const BUSES: usize = 8;
/// Strips `HW_STRIPS..STRIPS` and buses `HW_BUSES..BUSES` are the virtual ones (In 6-8, B1-B3).
pub const HW_STRIPS: usize = 5;
pub const HW_BUSES: usize = 5;
/// Channels per strip: left, right (mono devices fill both).
pub const IN_CH: usize = 2;
/// Channels per bus: front left, front right, back left, back right. Stereo devices get
/// front + back folded together, so the Position panel's front/back axis only changes the
/// sound on 4+ channel (quad, 5.1, 7.1) outputs.
pub const OUT_CH: usize = 4;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Strip {
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
    /// Routing matrix row: which buses this strip feeds.
    pub routes: [bool; BUSES],
    pub gate: Gate,
    pub comp: Comp,
    /// Bass / mid / treble.
    pub tone: Tone,
    /// Color panel: x dark..bright tilt, y thin..warm body.
    pub color: Xy,
    /// Modulation panel (chorus): x speed, y depth (-1 = off).
    pub modulation: Modulation,
    /// Position panel: x pan left..right, y front..back.
    pub position: Xy,
}

impl Default for Strip {
    fn default() -> Self {
        Strip {
            gain: 1.0,
            mute: false,
            solo: false,
            routes: [false; BUSES],
            gate: Gate::default(),
            comp: Comp::default(),
            tone: Tone::default(),
            color: Xy::default(),
            modulation: Modulation::default(),
            position: Xy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Bus {
    pub gain: f32,
    pub mute: bool,
    pub eq: Eq,
    pub limiter: Limiter,
    pub tone: Tone,
}

impl Default for Bus {
    fn default() -> Self {
        Bus {
            gain: 1.0,
            mute: false,
            eq: Eq::default(),
            limiter: Limiter::default(),
            tone: Tone::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Graph {
    pub strips: [Strip; STRIPS],
    pub buses: [Bus; BUSES],
}

/// Serialized session: the graph plus which device feeds each strip / receives each bus.
/// `None` = unused. Names are device names as reported by the host audio API.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub graph: Graph,
    pub inputs: [Option<String>; STRIPS],
    pub outputs: [Option<String>; BUSES],
    /// Incoming VBAN streams, each feeding one strip (instead of a device).
    pub vban_in: Vec<VbanIn>,
    /// Outgoing VBAN streams, each carrying one bus (in addition to any device).
    pub vban_out: Vec<VbanOut>,
    /// Network adapter address all network audio uses ("" = every adapter).
    pub bind_ip: String,
    /// Mixing and network rate in Hz (Quality); 0 = the first device's own rate. Devices
    /// keep the rate Windows runs them at and are resampled to this.
    pub sample_rate: u32,
    /// Easy mode's view of each strip and bus (what it is, its name). The engine ignores it.
    pub strip_meta: [Meta; STRIPS],
    pub bus_meta: [Meta; BUSES],
}

/// Easy mode metadata for a strip or bus: kind "device" | "app" | "desktop" | "network" |
/// "apps" ("" = unused), a display name, and for app inputs the app and its cable.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Meta {
    pub kind: String,
    pub name: String,
    pub app_exe: String,
    pub cable_instance: String,
    /// The user's colour for this input or output ("#rrggbb", "" = none).
    pub color: String,
}

pub use potato_vban::Format;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VbanIn {
    pub strip: usize,
    /// Local UDP port to listen on (VBAN default 6980).
    pub port: u16,
    /// Stream name to accept; empty accepts any stream on the port.
    pub name: String,
    /// Sender IP to accept; empty accepts any sender.
    pub from: String,
    /// Audio held back before playing (and after a dropout) to absorb network jitter.
    pub jitter_ms: u32,
    /// Off = kept in the preset but not received.
    pub enabled: bool,
}

impl Default for VbanIn {
    fn default() -> Self {
        VbanIn {
            strip: 0,
            port: potato_vban::PORT,
            name: String::new(),
            from: String::new(),
            jitter_ms: 20,
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VbanOut {
    pub bus: usize,
    /// Destination "ip:port".
    pub to: String,
    pub name: String,
    pub format: Format,
    /// 1 = mono fold-down; 2+ = stereo, repeated L, R, L, R... over the channels.
    pub channels: usize,
    /// Send this input strip (after its effects, gain and mute) instead of `bus`.
    pub strip: Option<usize>,
    /// Off = kept in the preset but not sent.
    pub enabled: bool,
}

impl Default for VbanOut {
    fn default() -> Self {
        VbanOut {
            bus: 0,
            to: format!("127.0.0.1:{}", potato_vban::PORT),
            name: "Stream1".into(),
            format: Format::Float32,
            channels: 1,
            strip: None,
            enabled: true,
        }
    }
}

/// A front and a back channel folded together for a stereo or mono device, clamped.
pub fn fold(front: f32, back: f32) -> f32 {
    (front + back).clamp(-1.0, 1.0)
}

/// Gains for one strip into a bus's [front L, front R, back L, back R], from its left and
/// right channels. Balance law for pan (centre = unity, so a centred strip keeps its level) and
/// a linear front/back crossfade (front + back = 1, so stereo fold-down never changes level).
pub fn position_gains(p: Xy) -> [[f32; IN_CH]; OUT_CH] {
    let (x, y) = (p.x.clamp(-1.0, 1.0), p.y.clamp(-1.0, 1.0));
    let (gl, gr) = ((1.0 - x).min(1.0), (1.0 + x).min(1.0));
    let back = (y + 1.0) / 2.0;
    let front = 1.0 - back;
    [
        [gl * front, 0.0],
        [0.0, gr * front],
        [gl * back, 0.0],
        [0.0, gr * back],
    ]
}

impl Graph {
    /// Mix one block. `inputs[i * IN_CH + c]` is strip i's channel c (missing = silence);
    /// `outputs[b * OUT_CH + c]` is bus b's channel c, fully overwritten.
    /// Clamps the bus output to [-1, 1] so a hot mix cannot wrap or blow up the device.
    pub fn mix(&self, inputs: &[&[f32]], outputs: &mut [&mut [f32]]) {
        self.sum_into(inputs, outputs);
        for (k, out) in outputs.iter_mut().enumerate() {
            let bus = self.buses[k / OUT_CH];
            let gain = if bus.mute { 0.0 } else { bus.gain };
            for s in out.iter_mut() {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }

    /// Sum audible strips into the buses they route to (strip gain, mute, solo and position
    /// applied). Bus gain, mute and clamping are left to the caller (`mix` or `dsp::Processor`).
    pub fn sum_into(&self, inputs: &[&[f32]], outputs: &mut [&mut [f32]]) {
        for out in outputs.iter_mut() {
            out.fill(0.0);
        }
        let any_solo = self.strips.iter().any(|s| s.solo);
        for (i, strip) in self.strips.iter().enumerate() {
            let audible = !strip.mute && (!any_solo || strip.solo);
            if !audible {
                continue;
            }
            let ch = |c: usize| inputs.get(i * IN_CH + c).copied().unwrap_or(&[]);
            let pg = position_gains(strip.position);
            for (k, out) in outputs.iter_mut().enumerate() {
                if !strip.routes[k / OUT_CH] {
                    continue;
                }
                for (c, g) in pg[k % OUT_CH].iter().enumerate() {
                    let g = g * strip.gain;
                    if g != 0.0 {
                        for (o, &x) in out.iter_mut().zip(ch(c)) {
                            *o += x * g;
                        }
                    }
                }
            }
        }
    }
}

/// Peak absolute level of a block.
pub fn peak(block: &[f32]) -> f32 {
    block.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mix one mono signal (both channels of strip 0, or strips 0 and 1 for two inputs);
    /// returns each bus folded to stereo-left (front L + back L).
    fn mix_strips(g: &Graph, sigs: &[&[f32]]) -> Vec<Vec<f32>> {
        let n = sigs[0].len();
        let inputs: Vec<&[f32]> = sigs.iter().flat_map(|s| [*s, *s]).collect();
        let mut bufs = vec![vec![0.0f32; n]; BUSES * OUT_CH];
        let mut outs: Vec<&mut [f32]> = bufs.iter_mut().map(|v| v.as_mut_slice()).collect();
        g.mix(&inputs, &mut outs);
        (0..BUSES)
            .map(|b| {
                (0..n)
                    .map(|k| fold(bufs[b * OUT_CH][k], bufs[b * OUT_CH + 2][k]))
                    .collect()
            })
            .collect()
    }

    fn mix_one(g: &Graph, input: &[f32]) -> Vec<Vec<f32>> {
        mix_strips(g, &[input])
    }

    #[test]
    fn routes_only_to_selected_bus() {
        let mut g = Graph::default();
        g.strips[0].routes[2] = true;
        g.strips[0].gain = 0.5;
        let out = mix_one(&g, &[1.0, -1.0]);
        assert_eq!(out[2], vec![0.5, -0.5]);
        assert!(out[0].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn mute_silences_strip() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g.strips[0].mute = true;
        assert!(mix_one(&g, &[1.0])[0].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn solo_excludes_unsoloed_strips() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g.strips[1].routes[0] = true;
        g.strips[1].solo = true;
        let out = mix_strips(&g, &[&[1.0], &[0.25]]);
        assert_eq!(out[0][0], 0.25); // strip 0 (1.0) is silenced by strip 1's solo
    }

    #[test]
    fn bus_output_is_clamped() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g.strips[0].gain = 4.0;
        assert_eq!(mix_one(&g, &[1.0])[0], vec![1.0]);
    }

    #[test]
    fn position_pans_and_keeps_stereo_level() {
        let at = |x, y| position_gains(Xy { x, y });
        // centre: unity on both sides once front and back are folded
        let c = at(0.0, 0.0);
        assert_eq!((c[0][0] + c[2][0], c[1][1] + c[3][1]), (1.0, 1.0));
        // hard left: right side silent, left untouched
        let l = at(-1.0, 0.0);
        assert_eq!((l[0][0] + l[2][0], l[1][1] + l[3][1]), (1.0, 0.0));
        // front / back: all in one pair, fold-down level unchanged
        let (f, b) = (at(0.0, -1.0), at(0.0, 1.0));
        assert_eq!((f[0][0], f[2][0], b[0][0], b[2][0]), (1.0, 0.0, 0.0, 1.0));
    }

    /// Presets saved before DSP and VBAN fields existed must still load, with defaults.
    #[test]
    fn old_preset_json_still_loads() {
        let mut v = serde_json::to_value(Preset::default()).unwrap();
        for s in v["graph"]["strips"].as_array_mut().unwrap() {
            let o = s.as_object_mut().unwrap();
            for k in ["gate", "comp", "tone", "color", "modulation", "position"] {
                o.remove(k);
            }
        }
        for b in v["graph"]["buses"].as_array_mut().unwrap() {
            let o = b.as_object_mut().unwrap();
            for k in ["eq", "limiter", "tone"] {
                o.remove(k);
            }
        }
        let o = v.as_object_mut().unwrap();
        o.remove("vban_in");
        o.remove("vban_out");
        let p: Preset = serde_json::from_value(v).unwrap();
        assert_eq!(p.graph, Graph::default());
        assert!(p.vban_in.is_empty() && p.vban_out.is_empty());
        // Streams saved before format/channels/jitter existed get the defaults.
        let p: Preset = serde_json::from_str(
            r#"{"vban_in":[{"strip":5,"port":6980,"name":"a"}],"vban_out":[{"bus":5,"to":"10.0.0.2:6980","name":"b"}]}"#,
        )
        .unwrap();
        assert_eq!((p.vban_in[0].strip, p.vban_in[0].jitter_ms), (5, 20));
        assert_eq!(
            (p.vban_out[0].format, p.vban_out[0].channels),
            (Format::Float32, 1)
        );
    }

    #[test]
    fn peak_is_max_abs() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
    }
}
