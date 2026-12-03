//! Mixer model and block mixing math. No I/O, no threads, so it is unit-testable.
//! Clean-room: written from the design in docs/DESIGN.md, not from VB-Audio code.
use serde::{Deserialize, Serialize};

/// 5 hardware + 3 virtual inputs.
pub const STRIPS: usize = 8;
/// 5 hardware + 3 virtual outputs.
pub const BUSES: usize = 8;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Strip {
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
    /// Routing matrix row: which buses this strip feeds.
    pub routes: [bool; BUSES],
}

impl Default for Strip {
    fn default() -> Self {
        Strip { gain: 1.0, mute: false, solo: false, routes: [false; BUSES] }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Bus {
    pub gain: f32,
    pub mute: bool,
}

impl Default for Bus {
    fn default() -> Self {
        Bus { gain: 1.0, mute: false }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Graph {
    pub strips: [Strip; STRIPS],
    pub buses: [Bus; BUSES],
}

/// Serialized session: the graph plus which device feeds each strip / receives each bus.
/// `None` = unused. Names are device names as reported by the host audio API.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Preset {
    pub graph: Graph,
    pub inputs: [Option<String>; STRIPS],
    pub outputs: [Option<String>; BUSES],
    /// Incoming VBAN streams, each feeding one strip (instead of a device).
    #[serde(default)]
    pub vban_in: Vec<VbanIn>,
    /// Outgoing VBAN streams, each carrying one bus (in addition to any device).
    #[serde(default)]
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
        for (b, out) in outputs.iter_mut().enumerate() {
            let bus = self.buses[b];
            if bus.mute {
                out.fill(0.0);
                continue;
            }
            for s in out.iter_mut() {
                *s = (*s * bus.gain).clamp(-1.0, 1.0);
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

    #[test]
    fn peak_is_max_abs() {
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
    }
}
