//! Mixer model and block mixing math. No I/O, no threads, so it is unit-testable.
//! Clean-room: written from the design in docs/DESIGN.md, not from VB-Audio code.
use serde::{Deserialize, Serialize};

pub mod dsp;
pub mod voicemeeter;
pub use dsp::{Band, BandKind, Comp, Eq, Gate, Hiss, Limiter, Loudness, Modulation, Processor, Tone, Xy};

/// Range of every volume a group or the UI sets, in dB. At the bottom a level is silent.
pub const DB_MIN: f32 = -60.0;
pub const DB_MAX: f32 = 12.0;

/// dB -> linear gain, with the bottom of the range meaning silence.
pub fn db_gain(db: f32) -> f32 {
    if db <= DB_MIN {
        0.0
    } else {
        10f32.powf(db.min(DB_MAX) / 20.0)
    }
}

/// Linear gain -> dB in the volume range (silence = DB_MIN).
pub fn gain_db(g: f32) -> f32 {
    if g <= 0.0 {
        DB_MIN
    } else {
        (20.0 * g.log10()).clamp(DB_MIN, DB_MAX)
    }
}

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
    /// Volume of each route in dB (DB_MIN..DB_MAX, 0 = unchanged): e.g. Spotify +12 dB on the
    /// speakers only. Applies only where `routes` is on.
    pub route_db: [f32; BUSES],
    pub loudness: Loudness,
}

impl Default for Strip {
    fn default() -> Self {
        Strip {
            gain: 1.0,
            mute: false,
            solo: false,
            routes: [false; BUSES],
            route_db: [0.0; BUSES],
            loudness: Loudness::default(),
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
    /// Turn the limiter on by itself while anything feeding this output is boosted above
    /// 0 dB, so a boost can't clip the speakers. The user can switch this off.
    pub auto_limit: bool,
    pub loudness: Loudness,
    /// Noise gate for idle hiss from this output's amplifier or DAC: silences the output while
    /// only noise is left.
    pub gate: Gate,
    /// Takes white noise down by cutting the highs.
    pub hiss: Hiss,
}

impl Default for Bus {
    fn default() -> Self {
        Bus {
            gain: 1.0,
            mute: false,
            eq: Eq::default(),
            limiter: Limiter::default(),
            tone: Tone::default(),
            auto_limit: true,
            loudness: Loudness::default(),
            // Longer fade-out than an input's gate, so the tails of notes are not chopped.
            gate: Gate {
                enabled: false,
                threshold_db: -60.0,
                attack_ms: 2.0,
                release_ms: 300.0,
            },
            hiss: Hiss::default(),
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
    /// Groups one shortcut or slider moves together (see `Graph::nudge`).
    pub groups: Vec<Group>,
    /// The order inputs and outputs are shown in (slot numbers, first to last). Display only:
    /// slots, routing and the engine ignore it. Empty = by slot number.
    pub order: Order,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Order {
    pub strips: Vec<usize>,
    pub buses: Vec<usize>,
}

/// Something a group moves: one input's volume on one output, or a whole input or output fader.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Member {
    Route { strip: usize, bus: usize },
    Strip { i: usize },
    Bus { i: usize },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
    /// The group's own slider position in dB; members keep their offsets from it.
    pub level_db: f32,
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
    /// A listener, not a stream: every stream heard on `port` (and from `from`, if set) that no
    /// named entry takes gets its own free input, which the UI then saves as a named entry.
    /// `strip` is unused (set to STRIPS).
    pub auto: bool,
}

impl Default for VbanIn {
    fn default() -> Self {
        VbanIn {
            strip: 0,
            port: potato_vban::PORT,
            name: String::new(),
            from: String::new(),
            jitter_ms: 60,
            enabled: true,
            auto: false,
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

    /// Something feeding bus `b` is turned up above 0 dB: the bus itself, or an audible input
    /// routed to it (its fader, its route volume or its loudness boost).
    pub fn boosted(&self, b: usize) -> bool {
        const UNITY: f32 = 1.0001;
        let bus = &self.buses[b];
        if bus.mute {
            return false;
        }
        let any_solo = self.strips.iter().any(|s| s.solo);
        bus.gain > UNITY
            || bus.loudness.enabled
            || self.strips.iter().any(|s| {
                s.routes[b]
                    && !s.mute
                    && (!any_solo || s.solo)
                    && (s.gain > UNITY || s.route_db[b] > 0.0 || s.loudness.enabled)
            })
    }

    /// Whether bus `b`'s limiter runs: switched on, protecting a boost (`auto_limit`), or
    /// loudness boost on the bus.
    pub fn limiting(&self, b: usize) -> bool {
        let bus = &self.buses[b];
        bus.limiter.enabled || bus.loudness.enabled || (bus.auto_limit && self.boosted(b))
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
            let route: [f32; BUSES] = std::array::from_fn(|b| db_gain(strip.route_db[b].min(DB_MAX)));
            for (k, out) in outputs.iter_mut().enumerate() {
                if !strip.routes[k / OUT_CH] {
                    continue;
                }
                for (c, g) in pg[k % OUT_CH].iter().enumerate() {
                    let g = g * strip.gain * route[k / OUT_CH];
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
        assert_eq!((p.vban_in[0].strip, p.vban_in[0].jitter_ms), (5, 60));
        assert_eq!(
            (p.vban_out[0].format, p.vban_out[0].channels),
            (Format::Float32, 1)
        );
    }

    #[test]
    fn route_volume_applies_per_output() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g.strips[0].routes[1] = true;
        g.strips[0].route_db[0] = 12.0;
        g.strips[0].route_db[1] = DB_MIN;
        let out = mix_one(&g, &[0.1]);
        assert!((out[0][0] - 0.1 * 3.981).abs() < 1e-3, "+12 dB on A1: {}", out[0][0]);
        assert_eq!(out[1][0], 0.0, "-60 dB is silent");
        g.strips[0].route_db[0] = 40.0; // out of range: clamped to +12
        assert!((mix_one(&g, &[0.1])[0][0] - 0.398).abs() < 1e-3);
        assert_eq!((db_gain(0.0), gain_db(0.0), gain_db(1.0)), (1.0, DB_MIN, 0.0));
    }

    #[test]
    fn auto_limit_follows_boosts_and_can_be_turned_off() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        assert!(!g.limiting(0), "nothing boosted");
        g.strips[0].route_db[0] = 6.0;
        assert!(g.boosted(0) && g.limiting(0) && !g.boosted(1));
        g.strips[0].mute = true;
        assert!(!g.limiting(0), "a muted boost doesn't count");
        g.strips[0].mute = false;
        g.buses[0].auto_limit = false;
        assert!(g.boosted(0) && !g.limiting(0), "switched off");
        g.buses[0].loudness.enabled = true;
        assert!(g.limiting(0), "loudness always limits");
    }

    #[test]
    fn groups_survive_a_save() {
        let mut p = Preset::default();
        p.graph.strips[2].route_db[0] = 12.0;
        p.groups.push(Group {
            id: "g1".into(),
            name: "Music".into(),
            members: vec![Member::Route { strip: 2, bus: 0 }, Member::Strip { i: 3 }, Member::Bus { i: 1 }],
            level_db: -3.0,
        });
        let back: Preset = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!((&back.groups, back.graph), (&p.groups, p.graph));
        // Saved before these fields existed: route volumes 0 dB, protection on, no groups.
        let mut v = serde_json::to_value(&p).unwrap();
        for s in v["graph"]["strips"].as_array_mut().unwrap() {
            s.as_object_mut().unwrap().retain(|k, _| k != "route_db" && k != "loudness");
        }
        for b in v["graph"]["buses"].as_array_mut().unwrap() {
            b.as_object_mut().unwrap().retain(|k, _| k != "auto_limit" && k != "loudness");
        }
        v.as_object_mut().unwrap().remove("groups");
        let old: Preset = serde_json::from_value(v).unwrap();
        assert!(old.groups.is_empty() && old.graph.buses.iter().all(|b| b.auto_limit));
        assert_eq!(old.graph.strips[2].route_db, [0.0; BUSES]);
    }

    #[test]
    fn peak_is_max_abs() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
    }
}
