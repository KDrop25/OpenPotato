//! Mixer model and block mixing math. No I/O, no threads, so it is unit-testable.
//! Clean-room: written from the design in docs/DESIGN.md, not from VB-Audio code.
use serde::{Deserialize, Serialize};

pub mod dsp;
pub use dsp::{Band, BandKind, Comp, Eq, Gate, Limiter, Processor};

/// 5 hardware + 3 virtual inputs.
pub const STRIPS: usize = 8;
/// 5 hardware + 3 virtual outputs.
pub const BUSES: usize = 8;
/// Strips `HW_STRIPS..STRIPS` and buses `HW_BUSES..BUSES` are the virtual ones (In 6-8, B1-B3).
pub const HW_STRIPS: usize = 5;
pub const HW_BUSES: usize = 5;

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
}

impl Default for Bus {
    fn default() -> Self {
        Bus {
            gain: 1.0,
            mute: false,
            eq: Eq::default(),
            limiter: Limiter::default(),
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct VbanIn {
    pub strip: usize,
    /// Local UDP port to listen on (VBAN default 6980).
    pub port: u16,
    /// Stream name to accept; empty accepts any stream on the port.
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct VbanOut {
    pub bus: usize,
    /// Destination "ip:port".
    pub to: String,
    pub name: String,
}

impl Graph {
    /// Mix one block. `inputs[i]` is strip i's mono samples (missing = silence);
    /// `outputs[b]` is bus b's buffer, fully overwritten.
    /// Clamps the bus output to [-1, 1] so a hot mix cannot wrap or blow up the device.
    pub fn mix(&self, inputs: &[&[f32]], outputs: &mut [&mut [f32]]) {
        self.sum_into(inputs, outputs);
        for (b, out) in outputs.iter_mut().enumerate() {
            let bus = self.buses[b];
            let gain = if bus.mute { 0.0 } else { bus.gain };
            for s in out.iter_mut() {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }

    /// Sum audible strips into the buses they route to (strip gain, mute and solo applied).
    /// Bus gain, mute and clamping are left to the caller (`mix` or `dsp::Processor`).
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
            let input = inputs.get(i).copied().unwrap_or(&[]);
            for (b, out) in outputs.iter_mut().enumerate() {
                if !strip.routes[b] {
                    continue;
                }
                for (o, &x) in out.iter_mut().zip(input) {
                    *o += x * strip.gain;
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

    fn mix_one(g: &Graph, input: &[f32]) -> Vec<Vec<f32>> {
        let inputs: Vec<&[f32]> = vec![input];
        let mut bufs = vec![vec![0.0f32; input.len()]; BUSES];
        let mut outs: Vec<&mut [f32]> = bufs.iter_mut().map(|v| v.as_mut_slice()).collect();
        g.mix(&inputs, &mut outs);
        bufs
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
        let (a, b): (&[f32], &[f32]) = (&[1.0], &[0.25]);
        let mut bufs = vec![vec![0.0f32; 1]; BUSES];
        let mut outs: Vec<&mut [f32]> = bufs.iter_mut().map(|v| v.as_mut_slice()).collect();
        g.mix(&[a, b], &mut outs);
        assert_eq!(outs[0][0], 0.25); // strip 0 (1.0) is silenced by strip 1's solo
    }

    #[test]
    fn bus_output_is_clamped() {
        let mut g = Graph::default();
        g.strips[0].routes[0] = true;
        g.strips[0].gain = 4.0;
        assert_eq!(mix_one(&g, &[1.0])[0], vec![1.0]);
    }

    /// Presets saved before DSP and VBAN fields existed must still load, with defaults.
    #[test]
    fn old_preset_json_still_loads() {
        let mut v = serde_json::to_value(Preset::default()).unwrap();
        for s in v["graph"]["strips"].as_array_mut().unwrap() {
            let o = s.as_object_mut().unwrap();
            o.remove("gate");
            o.remove("comp");
        }
        for b in v["graph"]["buses"].as_array_mut().unwrap() {
            let o = b.as_object_mut().unwrap();
            o.remove("eq");
            o.remove("limiter");
        }
        let o = v.as_object_mut().unwrap();
        o.remove("vban_in");
        o.remove("vban_out");
        let p: Preset = serde_json::from_value(v).unwrap();
        assert_eq!(p.graph, Graph::default());
        assert!(p.vban_in.is_empty() && p.vban_out.is_empty());
    }

    #[test]
    fn peak_is_max_abs() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
    }
}
