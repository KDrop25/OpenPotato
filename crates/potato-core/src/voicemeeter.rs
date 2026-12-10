//! Import a VoiceMeeter settings file (Standard, Banana or Potato "Save Settings" XML) into an
//! OpenPotato preset. Clean-room: written from the attributes visible in a user's own exported
//! file, not from VB-Audio code. Only what OpenPotato has an equivalent for is carried over;
//! everything else is listed in the returned notes.
use crate::{Format, Preset, VbanIn, VbanOut, BUSES, HW_BUSES, HW_STRIPS, STRIPS};

/// One `<Tag a='1' b="2">text` from the file.
struct Tag<'a> {
    name: &'a str,
    attrs: Vec<(&'a str, String)>,
    text: String,
}

impl Tag<'_> {
    fn get(&self, k: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(a, _)| *a == k)
            .map(|(_, v)| v.as_str())
    }
    fn num(&self, k: &str) -> Option<f32> {
        self.get(k)?
            .trim()
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite())
    }
    fn on(&self, k: &str) -> Option<bool> {
        self.get(k).map(|v| v.trim() == "1")
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Opening tags in order. Enough XML for these flat files; never panics on bad input.
fn tags(xml: &str) -> Vec<Tag<'_>> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        if rest.starts_with(['/', '?', '!']) {
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let name = &rest[..end];
        rest = &rest[end..];
        let mut attrs = Vec::new();
        loop {
            rest = rest.trim_start();
            if rest.is_empty() || rest.starts_with(['>', '/']) {
                break;
            }
            let Some(eq) = rest.find('=') else { break };
            let key = rest[..eq].trim();
            rest = rest[eq + 1..].trim_start();
            let Some(q) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') else {
                break;
            };
            let Some(close) = rest[1..].find(q) else {
                break;
            };
            attrs.push((key, unescape(&rest[1..1 + close])));
            rest = &rest[close + 2..];
        }
        let text = match rest.strip_prefix('>') {
            Some(t) => unescape(t[..t.find('<').unwrap_or(t.len())].trim()),
            None => String::new(),
        };
        out.push(Tag { name, attrs, text });
    }
    out
}

/// The part of the file between `<name>` and `</name>` ("" if missing).
fn section<'a>(xml: &'a str, name: &str) -> &'a str {
    let open = format!("<{name}>");
    let Some(a) = xml.find(&open) else { return "" };
    let body = &xml[a + open.len()..];
    &body[..body.find(&format!("</{name}>")).unwrap_or(body.len())]
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db.clamp(-60.0, 12.0) / 20.0)
}

/// A device name from the file, matched to one on this PC. VoiceMeeter's MME names are cut to
/// 31 characters, so a unique prefix match also counts.
fn match_device(name: &str, have: &[String]) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name == "-" {
        return None;
    }
    if let Some(d) = have.iter().find(|d| d.eq_ignore_ascii_case(name)) {
        return Some(d.clone());
    }
    let mut by_prefix = have.iter().filter(|d| d.starts_with(name));
    match (by_prefix.next(), by_prefix.next()) {
        (Some(d), None) => Some(d.clone()),
        _ => None,
    }
}

/// A colour from the UI palette for a channel, by its label, device and kind ("" = none).
fn color_for(name: &str, dev: &str, kind: &str) -> &'static str {
    let t = format!("{name} {dev} {kind}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["mic", "vocal", "voice"]) && !has(&["apps"]) {
        "#e5484d"
    } else if has(&["spotify", "music", "song"]) {
        "#46a758"
    } else if has(&["discord", "chat", "call", "teams", "zoom", "skype"]) {
        "#8e4ec6"
    } else if has(&["desktop", "game", "system"]) {
        "#0090ff"
    } else if has(&["apps"]) {
        "#d6409f"
    } else if has(&["headphone", "headset"]) {
        "#ffc53d"
    } else if has(&["speaker"]) {
        "#f76b15"
    } else {
        ""
    }
}

/// `inputs` / `outputs`: the device names this PC has now. Returns the preset and notes on
/// what could not be carried over.
pub fn import(
    xml: &str,
    inputs: &[String],
    outputs: &[String],
) -> Result<(Preset, Vec<String>), String> {
    if !xml.contains("<VBAudioVoicemeeterSettings") {
        return Err(
            "this is not a VoiceMeeter settings file (use VoiceMeeter's Menu > Save Settings)"
                .into(),
        );
    }
    let mut p = Preset::default();
    let mut notes = Vec::new();
    let config = tags(section(xml, "VoiceMeeterDeviceConfiguration"));
    let params = tags(section(xml, "VoiceMeeterParameters"));
    // Hardware slot counts differ by edition: Standard 2/1, Banana 3/3, Potato 5/5.
    let hw_in = config.iter().filter(|t| t.name == "InputDev").count();
    let hw_out = config.iter().filter(|t| t.name == "OutputDev").count();
    if hw_in == 0 || hw_out == 0 {
        return Err("the file has no device section; is it a complete VoiceMeeter export?".into());
    }
    // VoiceMeeter numbers hardware then virtual slots; OpenPotato keeps virtual ones at the end.
    let strip_at = |k: usize| match k {
        0 => None,
        k if k <= hw_in => Some(k - 1).filter(|&i| i < HW_STRIPS),
        k => Some(HW_STRIPS + k - hw_in - 1).filter(|&i| i < STRIPS),
    };
    let bus_at = |k: usize| match k {
        0 => None,
        k if k <= hw_out => Some(k - 1).filter(|&i| i < HW_BUSES),
        k => Some(HW_BUSES + k - hw_out - 1).filter(|&i| i < BUSES),
    };
    let index = |t: &Tag| t.get("index")?.trim().parse::<usize>().ok();

    for t in &config {
        let (Some(k), Some(name)) = (index(t), t.get("name")) else {
            continue;
        };
        let (slot, have, list) = match t.name {
            "InputDev" => (strip_at(k), inputs, &mut p.inputs[..]),
            "OutputDev" => (bus_at(k), outputs, &mut p.outputs[..]),
            _ => continue,
        };
        let Some(i) = slot else { continue };
        match match_device(name, have) {
            Some(d) => list[i] = Some(d),
            None if name.trim() != "-" && !name.trim().is_empty() => notes.push(format!(
                "\"{}\" is not on this PC; pick a device for that slot.",
                name.trim()
            )),
            None => {}
        }
    }

    // Route attributes: busa (A1), busa2..busaN, busb (B1), busb2, busb3.
    let route_key = |b: usize| match b {
        b if b < HW_BUSES => (b < hw_out).then(|| match b {
            0 => "busa".to_string(),
            b => format!("busa{}", b + 1),
        }),
        b => Some(match b - HW_BUSES {
            0 => "busb".to_string(),
            v => format!("busb{}", v + 1),
        }),
    };
    let mut fx_skipped = false;
    for t in &params {
        let label = |prefix: &str| t.name.strip_prefix(prefix)?.parse::<usize>().ok();
        if let Some(k) = label("LabelStrip").and_then(strip_at) {
            p.strip_meta[k].name = t.text.clone();
        } else if let Some(k) = label("LabelVirtualStrip").and_then(|v| strip_at(hw_in + v)) {
            p.strip_meta[k].name = t.text.clone();
        } else if let Some(k) = label("LabelBus").and_then(bus_at) {
            p.bus_meta[k].name = t.text.clone();
        } else if let Some(k) = label("LabelVirtualBus").and_then(|v| bus_at(hw_out + v)) {
            p.bus_meta[k].name = t.text.clone();
        }
        let Some(k) = index(t) else { continue };
        if t.get("cell").is_some() {
            continue; // an EQ band cell (VoiceMeeterStripEQ / BUSEQ live inside this section)
        }
        match t.name {
            "Strip" => {
                let Some(i) = strip_at(k) else { continue };
                let s = &mut p.graph.strips[i];
                if let Some(v) = t.on("mute") {
                    s.mute = v;
                }
                if let Some(v) = t.on("solo") {
                    s.solo = v;
                }
                if let Some(db) = t.num("dblevel") {
                    s.gain = db_to_gain(db);
                }
                for b in 0..BUSES {
                    if let Some(on) = route_key(b).and_then(|key| t.on(&key)) {
                        s.routes[b] = on;
                    }
                }
                if let Some(v) = t.num("prg_c") {
                    s.comp.enabled = v > 0.0;
                }
                if let Some(v) = t.num("prg_g") {
                    s.gate.enabled = v > 0.0;
                }
                let xy = |k: &str| t.num(k).map(|v| v.clamp(-1.0, 1.0));
                if let (Some(x), Some(y)) = (xy("Panel3Dx"), xy("Panel3Dy")) {
                    s.position = crate::Xy { x, y };
                }
                if let (Some(x), Some(y)) = (xy("ColorPanelx"), xy("ColorPanely")) {
                    s.color = crate::Xy { x, y };
                }
                if t.num("EQon").is_some_and(|v| v > 0.0)
                    || t.num("karaoke").is_some_and(|v| v > 0.0)
                {
                    fx_skipped = true;
                }
            }
            "StripComp" => {
                let Some(i) = strip_at(k) else { continue };
                let c = &mut p.graph.strips[i].comp;
                if let Some(v) = t.num("threshold") {
                    c.threshold_db = v.clamp(-60.0, 0.0);
                }
                if let Some(v) = t.num("comprate") {
                    c.ratio = v.clamp(1.0, 20.0);
                }
                if let Some(v) = t.num("attack") {
                    c.attack_ms = v.clamp(0.1, 500.0);
                }
                if let Some(v) = t.num("release") {
                    c.release_ms = v.clamp(1.0, 5000.0);
                }
                if let Some(v) = t.num("gainout") {
                    c.makeup_db = v.clamp(-24.0, 24.0);
                }
            }
            "StripGate" => {
                let Some(i) = strip_at(k) else { continue };
                let g = &mut p.graph.strips[i].gate;
                if let Some(v) = t.num("thresin") {
                    g.threshold_db = v.clamp(-90.0, 0.0);
                }
                if let Some(v) = t.num("attack") {
                    g.attack_ms = v.clamp(0.1, 500.0);
                }
                if let Some(v) = t.num("release") {
                    g.release_ms = v.clamp(1.0, 5000.0);
                }
            }
            "Bus" => {
                let Some(b) = bus_at(k) else { continue };
                let bus = &mut p.graph.buses[b];
                if let Some(v) = t.on("mute") {
                    bus.mute = v;
                }
                if let Some(db) = t.num("dblevel") {
                    bus.gain = db_to_gain(db);
                }
                if t.num("EQon").is_some_and(|v| v > 0.0) {
                    fx_skipped = true;
                }
            }
            _ => {}
        }
    }

    // VoiceMeeter's first virtual input is the Windows default playback device, i.e. desktop
    // audio; its B1 is the default recording device. OpenPotato's own Desktop and Mic devices
    // play those parts (the app fills in the device names).
    if let Some(i) = strip_at(hw_in + 1) {
        let m = &mut p.strip_meta[i];
        m.kind = "desktop".into();
        if m.name.is_empty() {
            m.name = "Desktop audio".into();
        }
    }
    if let Some(b) = bus_at(hw_out + 1) {
        let m = &mut p.bus_meta[b];
        m.kind = "apps".into();
        if m.name.is_empty() {
            m.name = "To apps".into();
        }
    }
    for d in p.inputs.iter().flatten() {
        if d.to_lowercase().contains("cable") {
            notes.push(format!(
                "\"{d}\" is a virtual cable an app plays into. OpenPotato can give that app its own cable instead: add it as an App input."
            ));
        }
    }

    // Colours by what each channel is, so the imported desk reads at a glance.
    for (m, dev) in p.strip_meta.iter_mut().zip(&p.inputs) {
        m.color = color_for(&m.name, dev.as_deref().unwrap_or(""), &m.kind).into();
    }
    for (m, dev) in p.bus_meta.iter_mut().zip(&p.outputs) {
        m.color = color_for(&m.name, dev.as_deref().unwrap_or(""), &m.kind).into();
    }

    let vban = tags(section(xml, "VBANConfiguration"));
    let master_on = vban
        .iter()
        .find(|t| t.name == "VBAN")
        .and_then(|t| t.on("status"))
        .unwrap_or(false);
    // VBAN stream slots number strips and buses from 0 in VoiceMeeter's own order.
    for t in &vban {
        let name = t
            .get("name")
            .unwrap_or("")
            .chars()
            .take(16)
            .collect::<String>();
        let ip = t.get("ip").unwrap_or("").trim().to_string();
        let port = t
            .get("port")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(potato_vban::PORT);
        let enabled = master_on && t.on("status").unwrap_or(false);
        match t.name {
            "VBANStreamIn" => {
                let Some(strip) = t
                    .get("in")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .and_then(|v| strip_at(v + 1))
                else {
                    continue;
                };
                if ip.is_empty() && !enabled {
                    continue; // an unused slot ("Stream6", no sender, off)
                }
                // VoiceMeeter mixes a stream into a strip with a device; OpenPotato gives each
                // stream its own strip, so a busy one moves to a free strip with the same routing.
                let busy = |p: &Preset, s: usize| {
                    p.inputs[s].is_some()
                        || !p.strip_meta[s].kind.is_empty()
                        || p.vban_in.iter().any(|v| v.strip == s)
                };
                let first = strip;
                let strip = match busy(&p, strip) {
                    false => Some(strip),
                    true => (0..STRIPS).rev().find(|&s| !busy(&p, s)).inspect(|&free| {
                        p.graph.strips[free] = p.graph.strips[strip];
                        p.strip_meta[free].name = name.clone();
                        notes.push(format!(
                            "Stream \"{name}\" moved to In {} because In {} already has an input.",
                            free + 1,
                            strip + 1
                        ));
                    }),
                };
                let (strip, enabled) = match strip {
                    Some(s) => (s, enabled),
                    None => {
                        notes.push(format!(
                            "Stream \"{name}\" is kept turned off on In {}: every input is in use. Turn it on there to use it instead.",
                            first + 1
                        ));
                        (first, false)
                    }
                };
                p.vban_in.push(VbanIn {
                    strip,
                    port,
                    name,
                    from: ip,
                    enabled,
                    ..VbanIn::default()
                });
            }
            "VBANStreamOut" => {
                let Some(bus) = t
                    .get("bus")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .and_then(|v| bus_at(v + 1))
                else {
                    continue;
                };
                if ip.is_empty() || ip == "0.0.0.0" {
                    continue;
                }
                // VBAN format codes: 1 = 16-bit, 2 = 24-bit, 3 = 32-bit, 4 = float, 5 = double.
                let format = match t.get("format").map(str::trim) {
                    Some("1") => Format::Int16,
                    Some("2") => Format::Int24,
                    Some("3") => Format::Int32,
                    Some("5") => Format::Float64,
                    _ => Format::Float32,
                };
                let channels = t
                    .get("ch")
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(2usize)
                    .clamp(1, 8);
                p.vban_out.push(VbanOut {
                    bus,
                    to: format!("{ip}:{port}"),
                    name: if name.is_empty() {
                        "Stream1".into()
                    } else {
                        name
                    },
                    format,
                    channels,
                    strip: None,
                    enabled,
                });
            }
            _ => {}
        }
    }
    // Unlabelled channels fed only by the network take the stream's name.
    for v in p.vban_in.iter().filter(|v| v.enabled && !v.auto) {
        let m = &mut p.strip_meta[v.strip];
        if m.name.is_empty() && p.inputs[v.strip].is_none() && !v.name.is_empty() {
            m.name = v.name.clone();
        }
    }
    for v in &p.vban_out {
        let m = &mut p.bus_meta[v.bus];
        if m.name.is_empty() && p.outputs[v.bus].is_none() && !v.name.is_empty() {
            m.name = v.name.clone();
        }
    }
    if fx_skipped {
        notes.push("VoiceMeeter's EQ and karaoke settings were not imported; use Tone and the bus EQ here.".into());
    }
    notes.push("VoiceMeeter's virtual input is now Desktop audio and its B1 is To apps. Not imported: its other virtual inputs/outputs, Modulation, reverb, delay, recorder and MIDI.".into());
    Ok((p, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<VBAudioVoicemeeterSettings>
<VoiceMeeterDeviceConfiguration>
	<InputDev index='1' type='4' name="Microphone (3- USB-UAC AP)" />
	<InputDev index='2' type='1' name="CABLE-C Output (VB-Audio Cabl" />
	<InputDev index='3' name="-" />
	<InputDev index='4' type='4' name="Gone &amp; Missing" />
	<InputDev index='5' name="-" />
	<OutputDev index='1' type='4' name="Speakers (Realtek(R) Audio)" />
	<OutputDev index='2' name="-" />
	<OutputDev index='3' name="-" />
	<OutputDev index='4' name="-" />
	<OutputDev index='5' name="-" />
</VoiceMeeterDeviceConfiguration>
<VoiceMeeterParameters>
	<LabelStrip1>MIC</LabelStrip1>
	<LabelVirtualStrip2>Music</LabelVirtualStrip2>
	<LabelVirtualBus3>Stream</LabelVirtualBus3>
	<Strip index='1' mute='1' solo='0' prg_c='3' prg_g='0' busa='1' busa2='0' busa3='0' busa4='0' busa5='1' busb='0' busb2='1' busb3='0' karaoke='0' dblevel='-6.00' />
	<StripComp index='1' gainin='0.00' attack='10.0' release='60.0' comprate='3.000' threshold='-30.00' gainout='2.00' />
	<Strip index='1' paneltype='1' Panel3Dx='0.500' Panel3Dy='-0.250' ColorPanelx='-0.239' ColorPanely='0.273' />
	<Strip index='7' mute='0' busa='0' busb3='1' dblevel='0.00' />
	<Bus index='1' mute='0' EQon='1' dblevel='-8.00' />
	<Bus index='8' mute='1' dblevel='0.00' />
<VoiceMeeterBUSEQ>
	<Bus index='1' channel='1' cell='1' EQon='1' EQtype='6' dblevel='12.00' freq='90.00' Q='3.00' />
</VoiceMeeterBUSEQ>
<VoiceMeeterStripEQ>
	<Strip index='1' channel='1' cell='1' EQon='1' dblevel='9.00' freq='50.00' Q='3.00' />
</VoiceMeeterStripEQ>
</VoiceMeeterParameters>
<VBANConfiguration>
	<VBAN status="1" username="" />
	<VBANStreamIn index='1' in='3' status='1' name='Discord (Laptop)' ip='192.0.2.29' port='6980' />
	<VBANStreamIn index='3' in='0' status='1' name='OnMic' ip='192.0.2.30' port='6980' />
	<VBANStreamIn index='2' in='0' status='0' name='' ip='' port='6980' />
	<VBANStreamIn index='6' in='0' status='0' name='Stream6' ip='' port='6980' />
	<VBANStreamOut index='1' bus='7' status='1' name='Desktop (Studio)' ip='192.0.2.27' port='6980' SR='48000' ch='2' format='1' />
</VBANConfiguration>
</VBAudioVoicemeeterSettings>"#;

    #[test]
    fn imports_a_potato_file() {
        let ins = [
            "Microphone (3- USB-UAC AP)",
            "CABLE-C Output (VB-Audio Cable C)",
        ]
        .map(String::from);
        let outs = ["Speakers (Realtek(R) Audio)".to_string()];
        let (p, notes) = import(XML, &ins, &outs).unwrap();
        assert_eq!(p.inputs[0].as_deref(), Some("Microphone (3- USB-UAC AP)"));
        assert_eq!(
            p.inputs[1].as_deref(),
            Some("CABLE-C Output (VB-Audio Cable C)"),
            "MME prefix"
        );
        assert_eq!(p.inputs[3], None);
        assert!(notes.iter().any(|n| n.contains("Gone & Missing")));
        assert_eq!(p.outputs[0].as_deref(), Some("Speakers (Realtek(R) Audio)"));

        let s = &p.graph.strips[0];
        assert!(s.mute && s.comp.enabled && !s.gate.enabled);
        assert!(
            (s.gain - 0.501).abs() < 0.01,
            "-6 dB, not the EQ cell's +9 dB"
        );
        assert_eq!(
            s.routes,
            [true, false, false, false, true, false, true, false]
        );
        assert_eq!(
            (s.comp.ratio, s.comp.threshold_db, s.comp.makeup_db),
            (3.0, -30.0, 2.0)
        );
        assert_eq!((s.position.x, s.position.y), (0.5, -0.25));
        assert!(p.graph.strips[6].routes[7], "virtual strip 2 -> In 7, B3");
        assert_eq!(p.strip_meta[0].name, "MIC");
        assert_eq!(p.strip_meta[6].name, "Music");
        assert_eq!(
            (p.strip_meta[5].kind.as_str(), p.strip_meta[5].name.as_str()),
            ("desktop", "Desktop audio")
        );
        assert_eq!(p.bus_meta[5].kind, "apps");
        assert_eq!(p.strip_meta[0].color, "#e5484d", "MIC is red");
        assert_eq!(p.strip_meta[5].color, "#0090ff", "Desktop audio is blue");
        assert_eq!(p.bus_meta[5].color, "#d6409f", "To apps");
        assert!(notes
            .iter()
            .any(|n| n.contains("CABLE-C") && n.contains("App input")));
        assert_eq!(p.bus_meta[7].name, "Stream");
        assert!((p.graph.buses[0].gain - 0.398).abs() < 0.01);
        assert!(p.graph.buses[7].mute);

        assert_eq!(p.vban_in.len(), 2, "empty slots skipped");
        let moved = &p.vban_in[1];
        assert_eq!(
            (moved.name.as_str(), moved.strip),
            ("OnMic", 7),
            "In 1 has the mic"
        );
        assert_eq!(p.graph.strips[7].routes, p.graph.strips[0].routes);
        assert_eq!(p.strip_meta[7].name, "OnMic");
        assert_eq!(
            (p.vban_in[0].strip, p.vban_in[0].from.as_str()),
            (3, "192.0.2.29")
        );
        let o = &p.vban_out[0];
        assert_eq!(
            (o.bus, o.to.as_str(), o.format, o.channels, o.enabled),
            (7, "192.0.2.27:6980", Format::Int16, 2, true)
        );
        assert!(notes.iter().any(|n| n.contains("EQ")));
    }

    #[test]
    fn rejects_other_files() {
        assert!(import("{\"graph\":{}}", &[], &[]).is_err());
        assert!(import("<VBAudioVoicemeeterSettings>", &[], &[]).is_err());
        for junk in ["<", "<a b='", "<a b=x>", "<a\u{e9}='1'>"] {
            let _ = import(&format!("<VBAudioVoicemeeterSettings>{junk}"), &[], &[]);
        }
    }
}
