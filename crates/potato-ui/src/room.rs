//! Room controls for the phone remote (opt-in, off by default): system volume, monitor power
//! over DDC/CI, paired Bluetooth devices, and a configured command on other PCs over SSH.
//! The desktop UI pushes the settings with `configure`; the remote serves `state` and `act`.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, mem::size_of, sync::Mutex, time::{Duration, Instant}};
use windows::{
    core::{BOOL, GUID},
    Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    Win32::{
        Devices::{
            Bluetooth::{
                BluetoothEnumerateInstalledServices, BluetoothFindDeviceClose,
                BluetoothFindFirstDevice, BluetoothFindNextDevice, BluetoothRemoveDevice,
                BluetoothSetServiceState, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
                BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE,
            },
            Display::{
                DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
                CapabilitiesRequestAndCapabilitiesReply, GetCapabilitiesStringLength,
                GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetVCPFeature,
                PHYSICAL_MONITOR,
            },
        },
        Foundation::{HANDLE, LPARAM, RECT},
        Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
        },
        Media::Audio::{
            eConsole, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
    },
};

type Res<T> = Result<T, String>;

pub(crate) fn e(err: windows::core::Error) -> String {
    err.message()
}

/// Another PC reached with `ssh <ssh> <off>` (key login; `ssh` is a host or ~/.ssh/config alias).
#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct Host {
    pub name: String,
    pub ssh: String,
    pub off: String,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct Config {
    pub enabled: bool,
    /// Monitors (`\\.\DISPLAYn`) that stay on when the others are switched off.
    #[serde(default)]
    pub keep_on: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<Host>,
}

static CFG: Mutex<Config> = Mutex::new(Config {
    enabled: false,
    keep_on: Vec::new(),
    hosts: Vec::new(),
});

pub fn configure(c: Config) {
    *CFG.lock().unwrap() = c;
}

/// Room controls (and Bluetooth pairing) are opt-in.
pub(crate) fn enabled() -> bool {
    CFG.lock().unwrap().enabled
}

fn cfg() -> Config {
    CFG.lock().unwrap().clone()
}

/// What the phone sees; null while room controls are off.
pub fn state() -> Value {
    let c = cfg();
    if !c.enabled {
        return Value::Null;
    }
    let mons = monitors();
    json!({
        "volume": volume().ok().map(|(level, muted)| json!({ "level": level, "muted": muted })),
        "screens": mons.iter().filter(|m| !c.keep_on.contains(&m.id)).count(),
        "monitors": mons.iter().map(|m| {
            let i = info(m);
            json!({
                "id": m.id, "name": m.name, "keep": c.keep_on.contains(&m.id),
                "brightness": i.brightness.map(|(v, max)| json!({ "value": v, "max": max })),
                "input": i.input,
                "inputs": i.inputs.iter().map(|&v| json!({ "value": v, "name": input_name(v) })).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
        "keep_on": mons.iter().filter(|m| c.keep_on.contains(&m.id)).map(|m| &m.name).collect::<Vec<_>>(),
        "bt_on": bt_radio().and_then(|r| r.State().ok()).map(|s| s == RadioState::On),
        "bluetooth": bluetooth(),
        "busy": JOBS.lock().unwrap().clone(),
        "error": FAILED.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(20)).map(|(_, m)| m.clone()),
        "hosts": c.hosts.iter().enumerate().map(|(i, h)| json!({ "id": i, "name": h.name })).collect::<Vec<_>>(),
    })
}

/// Room actions; None = not a room action.
pub fn act(a: &Value) -> Option<Res<()>> {
    let kind = a["type"].as_str()?;
    if !matches!(kind, "sys_volume" | "sys_mute" | "screens" | "monitor" | "bt" | "host") {
        return None;
    }
    let c = cfg();
    if !c.enabled {
        return Some(Err(
            "Room controls are off in OpenPotato's Phone remote settings".into(),
        ));
    }
    Some(match kind {
        "sys_volume" => match a["volume"].as_f64() {
            Some(v) => set_volume(v.clamp(0.0, 1.0) as f32),
            None => Err("missing volume".into()),
        },
        "sys_mute" => set_mute(a["muted"].as_bool().unwrap_or(false)),
        "monitor" => monitor_set(a),
        "screens" => screens(&c.keep_on, a["on"].as_bool().unwrap_or(true)),
        "bt" if a["op"] == "radio" => {
            let on = a["on"].as_bool().unwrap_or(true);
            background("radio".into(), move || set_bt_radio(on))
        }
        "bt" => match (a["id"].as_str(), a["op"].as_str()) {
            (Some(id), Some("remove")) => bt(id, "remove"),
            (Some(id), Some(op)) => {
                let (id, op) = (id.to_string(), op.to_string());
                background(format!("bt:{id}"), move || bt(&id, &op))
            }
            _ => Err("missing id or op".into()),
        },
        _ => match a["id"].as_u64().and_then(|i| c.hosts.get(i as usize).map(|h| (i, h.clone()))) {
            Some((i, h)) => background(format!("host:{i}"), move || run_host(&h)),
            None => Err("unknown PC".into()),
        },
    })
}

// ---------- Slow actions (Bluetooth, SSH) run off the HTTP thread ----------

/// Keys of running jobs (`radio`, `bt:<id>`, `host:<i>`), and the last failure with its time.
static JOBS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FAILED: Mutex<Option<(Instant, String)>> = Mutex::new(None);

fn background(key: String, f: impl FnOnce() -> Res<()> + Send + 'static) -> Res<()> {
    {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.contains(&key) {
            return Err("Still working on the last request".into());
        }
        jobs.push(key.clone());
    }
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let r = f();
        JOBS.lock().unwrap().retain(|k| *k != key);
        if let Err(msg) = r {
            *FAILED.lock().unwrap() = Some((Instant::now(), msg));
        }
    });
    Ok(())
}

// ---------- System volume (default playback device) ----------

fn endpoint() -> Res<IAudioEndpointVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(e)?;
        let d = en.GetDefaultAudioEndpoint(eRender, eConsole).map_err(e)?;
        d.Activate(CLSCTX_ALL, None).map_err(e)
    }
}

fn volume() -> Res<(f32, bool)> {
    let v = endpoint()?;
    unsafe {
        Ok((
            v.GetMasterVolumeLevelScalar().map_err(e)?,
            v.GetMute().map_err(e)?.as_bool(),
        ))
    }
}

fn set_volume(level: f32) -> Res<()> {
    unsafe {
        endpoint()?
            .SetMasterVolumeLevelScalar(level, std::ptr::null())
            .map_err(e)
    }
}

fn set_mute(muted: bool) -> Res<()> {
    unsafe { endpoint()?.SetMute(muted, std::ptr::null()).map_err(e) }
}

// ---------- Monitors (DDC/CI power; the desktop layout is untouched) ----------

#[derive(Serialize, Clone, Debug)]
pub struct Monitor {
    /// GDI device name, e.g. `\\.\DISPLAY3` (the key in `Config::keep_on`).
    pub id: String,
    pub name: String,
    #[serde(skip)]
    handle: isize,
}

unsafe extern "system" fn each_monitor(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let out = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO) }.as_bool() {
        let n = mi
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(mi.szDevice.len());
        let id = String::from_utf16_lossy(&mi.szDevice[..n]);
        let r = mi.monitorInfo.rcMonitor;
        let primary = if mi.monitorInfo.dwFlags & 1 != 0 {
            ", primary"
        } else {
            ""
        };
        let name = format!(
            "{} ({}x{}{primary})",
            id.trim_start_matches(r"\\.\"),
            r.right - r.left,
            r.bottom - r.top
        );
        out.push(Monitor {
            id,
            name,
            handle: h.0 as isize,
        });
    }
    true.into()
}

pub fn monitors() -> Vec<Monitor> {
    let mut v: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(each_monitor),
            LPARAM(&mut v as *mut _ as isize),
        );
    }
    v
}

/// VCP 0xD6 power mode: 1 = on, 4 = off (DPM; the monitor still wakes on DDC/CI).
fn power(m: &Monitor, on: bool) -> Res<()> {
    let h = HMONITOR(m.handle as *mut _);
    let mut n = 0u32;
    unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) }.map_err(e)?;
    let mut phys = vec![PHYSICAL_MONITOR::default(); n as usize];
    unsafe { GetPhysicalMonitorsFromHMONITOR(h, &mut phys) }.map_err(e)?;
    let ok = phys
        .iter()
        .all(|p| unsafe { SetVCPFeature(p.hPhysicalMonitor, 0xD6, if on { 1 } else { 4 }) } != 0);
    let _ = unsafe { DestroyPhysicalMonitors(&phys) };
    if ok && n > 0 {
        Ok(())
    } else {
        Err(format!(
            "{} did not accept DDC/CI (turn DDC/CI on in its menu)",
            m.name
        ))
    }
}

fn screens(keep_on: &[String], on: bool) -> Res<()> {
    let mons = monitors();
    if !on && !mons.iter().any(|m| keep_on.contains(&m.id)) {
        return Err(
            "Choose the monitor that stays on in OpenPotato's Phone remote settings first".into(),
        );
    }
    let errs: Vec<String> = mons
        .iter()
        .filter(|m| !keep_on.contains(&m.id))
        .filter_map(|m| power(m, on).err())
        .collect();
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

// ---------- Monitor brightness and input (DDC/CI VCP 0x10 and 0x60) ----------

#[derive(Clone, Default)]
struct Info {
    at: Option<Instant>,
    caps_at: Option<Instant>,
    brightness: Option<(u32, u32)>,
    input: Option<u32>,
    inputs: Vec<u32>,
}

/// DDC/CI is slow (tens of ms per read), so readings are cached; capabilities are read once.
static INFO: Mutex<Option<HashMap<String, Info>>> = Mutex::new(None);

/// Runs `f` on the monitor's first physical monitor.
fn with_phys<T>(m: &Monitor, f: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    let h = HMONITOR(m.handle as *mut _);
    let mut n = 0u32;
    unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) }.ok()?;
    let mut phys = vec![PHYSICAL_MONITOR::default(); n as usize];
    unsafe { GetPhysicalMonitorsFromHMONITOR(h, &mut phys) }.ok()?;
    let out = phys.first().and_then(|p| f(p.hPhysicalMonitor));
    let _ = unsafe { DestroyPhysicalMonitors(&phys) };
    out
}

fn vcp(h: HANDLE, code: u8) -> Option<(u32, u32)> {
    let (mut cur, mut max) = (0u32, 0u32);
    (unsafe { GetVCPFeatureAndVCPFeatureReply(h, code, None, &mut cur, Some(&mut max)) } != 0).then_some((cur, max))
}

/// The input-source values a capabilities string lists, e.g. `... 60(0F 11 12) ...`.
fn inputs_of(caps: &str) -> Vec<u32> {
    let b = caps.as_bytes();
    let Some(at) = (0..b.len().saturating_sub(2)).find(|&i| &b[i..i + 3] == b"60(" && (i == 0 || b" (".contains(&b[i - 1]))) else {
        return Vec::new();
    };
    let rest = &caps[at + 3..];
    rest[..rest.find(')').unwrap_or(0)].split_whitespace().filter_map(|x| u32::from_str_radix(x, 16).ok()).collect()
}

fn caps(h: HANDLE) -> Option<String> {
    let mut n = 0u32;
    if unsafe { GetCapabilitiesStringLength(h, &mut n) } == 0 || n == 0 {
        return None;
    }
    let mut buf = vec![0u8; n as usize];
    if unsafe { CapabilitiesRequestAndCapabilitiesReply(h, &mut buf) } == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string())
}

pub fn input_name(v: u32) -> String {
    match v {
        0x01 => "VGA".into(),
        0x02 => "VGA 2".into(),
        0x03 => "DVI".into(),
        0x04 => "DVI 2".into(),
        0x0F => "DisplayPort".into(),
        0x10 => "DisplayPort 2".into(),
        0x11 => "HDMI".into(),
        0x12 => "HDMI 2".into(),
        0x1B => "USB-C".into(),
        _ => format!("Input {v:#04x}"),
    }
}

fn info(m: &Monitor) -> Info {
    let mut all = INFO.lock().unwrap();
    let all = all.get_or_insert_with(HashMap::new);
    let old = all.get(&m.id).cloned().unwrap_or_default();
    if old.at.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) {
        return old;
    }
    let new = with_phys(m, |h| {
        // Capabilities are read once; again a minute later if the monitor did not answer (asleep).
        let retry = old.inputs.is_empty() && old.caps_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60));
        let inputs = if retry { caps(h).map(|c| inputs_of(&c)).unwrap_or_default() } else { old.inputs.clone() };
        Some(Info {
            at: Some(Instant::now()),
            caps_at: if retry { Some(Instant::now()) } else { old.caps_at },
            brightness: vcp(h, 0x10).or(old.brightness),
            input: vcp(h, 0x60).map(|(v, _)| v & 0xFF).or(old.input),
            inputs,
        })
    })
    .unwrap_or(Info { at: Some(Instant::now()), ..old });
    all.insert(m.id.clone(), new.clone());
    new
}

fn monitor_set(a: &Value) -> Res<()> {
    let m = monitors().into_iter().find(|m| a["id"] == m.id.as_str()).ok_or("that monitor is gone")?;
    let (code, v) = match (a["brightness"].as_u64(), a["input"].as_u64()) {
        (Some(b), _) => (0x10u8, b as u32),
        (_, Some(i)) => (0x60u8, i as u32),
        _ => return Err("missing brightness or input".into()),
    };
    let known = info(&m);
    let valid = match code {
        0x10 => known.brightness.is_some_and(|(_, max)| v <= max),
        _ => known.inputs.contains(&v),
    };
    if !valid {
        return Err(format!("{} does not offer that setting", m.name));
    }
    let ok = with_phys(&m, |h| (unsafe { SetVCPFeature(h, code, v) } != 0).then_some(()));
    ok.ok_or(format!("{} did not accept the change over DDC/CI", m.name))?;
    if let Some(i) = INFO.lock().unwrap().as_mut().and_then(|all| all.get_mut(&m.id)) {
        match code {
            0x10 => i.brightness = i.brightness.map(|(_, max)| (v, max)),
            _ => i.input = Some(v),
        }
    }
    Ok(())
}

// ---------- Bluetooth (paired classic devices) ----------

#[derive(Serialize, Clone, Debug)]
pub struct BtDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub kind: &'static str,
}

fn kind_of(cod: u32) -> &'static str {
    match (cod >> 8) & 0x1f {
        1 => "computer",
        2 => "phone",
        4 => "audio",
        5 => "input",
        7 => "wearable",
        _ => "other",
    }
}

fn addr(d: &BLUETOOTH_DEVICE_INFO) -> u64 {
    unsafe { d.Address.Anonymous.ullLong }
}

fn paired() -> Vec<BLUETOOTH_DEVICE_INFO> {
    let p = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnConnected: true.into(),
        ..Default::default()
    };
    let fresh = || BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut d = fresh();
    if let Ok(h) = unsafe { BluetoothFindFirstDevice(&p, &mut d) } {
        loop {
            if d.fRemembered.as_bool() || d.fAuthenticated.as_bool() {
                out.push(d);
            }
            d = fresh();
            if unsafe { BluetoothFindNextDevice(h, &mut d) }.is_err() {
                break;
            }
        }
        let _ = unsafe { BluetoothFindDeviceClose(h) };
    }
    out
}

pub fn bluetooth() -> Vec<BtDevice> {
    paired()
        .iter()
        .map(|d| {
            let n = d
                .szName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(d.szName.len());
            BtDevice {
                id: format!("{:012x}", addr(d)),
                name: String::from_utf16_lossy(&d.szName[..n]),
                connected: d.fConnected.as_bool(),
                kind: kind_of(d.ulClassofDevice),
            }
        })
        .collect()
}

pub(crate) fn bt_radio() -> Option<Radio> {
    let all = Radio::GetRadiosAsync().ok()?.join().ok()?;
    all.into_iter()
        .find(|r| r.Kind().ok() == Some(RadioKind::Bluetooth))
}

/// The Bluetooth on/off switch in Windows' quick settings.
fn set_bt_radio(on: bool) -> Res<()> {
    let r = bt_radio().ok_or("this PC has no Bluetooth radio")?;
    let st = if on { RadioState::On } else { RadioState::Off };
    match r.SetStateAsync(st).map_err(e)?.join().map_err(e)? {
        RadioAccessStatus::Allowed => Ok(()),
        s => Err(format!("Windows did not allow switching Bluetooth ({s:?})")),
    }
}

/// Bluetooth SIG base UUID with a 16-bit service id.
const fn svc(id: u32) -> GUID {
    GUID::from_values(
        id,
        0x0000,
        0x1000,
        [0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB],
    )
}

/// Services switched off by `disconnect`, so `connect` can switch the same ones back on.
static OFF: Mutex<Option<HashMap<u64, Vec<GUID>>>> = Mutex::new(None);

fn installed(d: &BLUETOOTH_DEVICE_INFO) -> Vec<GUID> {
    let mut n = 16u32;
    let mut g = vec![GUID::zeroed(); n as usize];
    let mut ret = unsafe { BluetoothEnumerateInstalledServices(None, d, &mut n, Some(g.as_mut_ptr())) };
    if ret == 234 {
        // ERROR_MORE_DATA: n now holds the count needed.
        g = vec![GUID::zeroed(); n as usize];
        ret = unsafe { BluetoothEnumerateInstalledServices(None, d, &mut n, Some(g.as_mut_ptr())) };
    }
    if ret != 0 {
        return Vec::new();
    }
    g.truncate(n as usize);
    // Only the profiles that make up "connected" (switching every service takes a minute).
    let main: Vec<GUID> = g
        .iter()
        .copied()
        .filter(|x| PROFILES.iter().any(|&p| svc(p) == *x))
        .collect();
    if main.is_empty() {
        g
    } else {
        main
    }
}

/// A2DP sink, AVRCP, headset, hands-free, HID.
const PROFILES: [u32; 5] = [0x110B, 0x110E, 0x1108, 0x111E, 0x1124];

fn set_services(d: &BLUETOOTH_DEVICE_INFO, svcs: &[GUID], on: bool) -> Res<()> {
    let flag = if on {
        BLUETOOTH_SERVICE_ENABLE
    } else {
        BLUETOOTH_SERVICE_DISABLE
    };
    let failed = svcs
        .iter()
        .filter(|g| unsafe { BluetoothSetServiceState(None, d, *g, flag) } != 0)
        .count();
    if failed == svcs.len() && !svcs.is_empty() {
        Err("Windows refused the Bluetooth change".into())
    } else {
        Ok(())
    }
}

fn bt(id: &str, op: &str) -> Res<()> {
    let d = paired()
        .into_iter()
        .find(|d| format!("{:012x}", addr(d)) == id)
        .ok_or("that Bluetooth device is no longer paired")?;
    let mut off = OFF.lock().unwrap();
    let off = off.get_or_insert_with(HashMap::new);
    match op {
        "remove" => match unsafe { BluetoothRemoveDevice(&d.Address) } {
            0 => {
                off.remove(&addr(&d));
                Ok(())
            }
            c => Err(format!("Windows could not remove the device (error {c})")),
        },
        "disconnect" => {
            let s = installed(&d);
            if s.is_empty() {
                return Err("Windows lists no services to switch off for that device".into());
            }
            set_services(&d, &s, false)?;
            off.insert(addr(&d), s);
            Ok(())
        }
        "connect" => {
            // Re-enabling services makes Windows connect; toggle them if they are already on.
            let s = match off.remove(&addr(&d)) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let s = installed(&d);
                    if !s.is_empty() {
                        set_services(&d, &s, false)?;
                        s
                    } else if kind_of(d.ulClassofDevice) == "input" {
                        vec![svc(0x1124)] // HID
                    } else {
                        vec![svc(0x110B), svc(0x110E), svc(0x111E)] // A2DP sink, AVRCP, hands-free
                    }
                }
            };
            set_services(&d, &s, true)
        }
        _ => Err("unknown Bluetooth action".into()),
    }
}

// ---------- Other PCs over SSH ----------

/// A host or ssh-config alias: no options, spaces or shell characters.
fn safe_alias(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._@-".contains(c))
}

fn run_host(h: &Host) -> Res<()> {
    use std::os::windows::process::CommandExt;
    if !safe_alias(&h.ssh) || h.off.trim().is_empty() {
        return Err(format!(
            "{}: check its SSH host and command in settings",
            h.name
        ));
    }
    let out = std::process::Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            &h.ssh,
            &h.off,
        ])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map_err(|err| format!("ssh: {err}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "{}: {}",
            h.name,
            msg.lines().last().unwrap_or("ssh failed")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_refuses_unsafe_hosts() {
        assert!(
            act(&json!({ "type": "media" })).is_none(),
            "not a room action"
        );
        assert!(
            act(&json!({ "type": "screens", "on": false }))
                .unwrap()
                .is_err(),
            "off by default"
        );
        assert_eq!(state(), Value::Null);
        assert!(safe_alias("acer") && safe_alias("me@pc-2.lan"));
        assert!(
            !safe_alias("-oProxyCommand=x")
                && !safe_alias("a b")
                && !safe_alias("a;b")
                && !safe_alias("")
        );
        assert_eq!(kind_of(0x240404), "audio");
        assert_eq!(inputs_of("(prot(monitor)vcp(02 10 12 60(0F 11 12) D6(01 04))"), vec![0x0F, 0x11, 0x12]);
        assert_eq!(inputs_of("vcp(10 12)"), Vec::<u32>::new());
        assert_eq!(
            format!("{:?}", svc(0x110B)),
            "0000110B-0000-1000-8000-00805F9B34FB"
        );
    }

    #[test]
    fn refuses_to_blank_every_screen() {
        assert!(screens(&[], false).is_err());
        assert!(screens(&[r"\\.\DISPLAY99".to_string()], false).is_err(), "a kept monitor that is gone");
    }

    /// Live, read-only: lists monitors, paired Bluetooth devices and the volume.
    #[test]
    #[ignore]
    fn lists_room() {
        for m in monitors() {
            let i = info(&m);
            println!("{} brightness {:?} input {:?} inputs {:?}", m.name, i.brightness, i.input, i.inputs);
        }
        let on = bt_radio().and_then(|r| r.State().ok());
        println!(
            "{:#?}\nradio {on:?}\n{:#?}\n{:?}",
            monitors(),
            bluetooth(),
            volume()
        );
    }

    /// Live: volume (set back to itself) and the Bluetooth radio (switched on, listed, put back).
    #[test]
    #[ignore]
    fn live_volume_and_bluetooth() {
        configure(Config {
            enabled: true,
            ..Default::default()
        });
        let (level, muted) = volume().unwrap();
        act(&json!({ "type": "sys_volume", "volume": level }))
            .unwrap()
            .unwrap();
        act(&json!({ "type": "sys_mute", "muted": muted }))
            .unwrap()
            .unwrap();
        assert_eq!(volume().unwrap(), (level, muted));
        let was_on = bt_radio().unwrap().State().unwrap() == RadioState::On;
        act(&json!({ "type": "bt", "op": "radio", "on": true }))
            .unwrap()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        println!("{:#}", state());
        if !was_on {
            act(&json!({ "type": "bt", "op": "radio", "on": false }))
                .unwrap()
                .unwrap();
        }
        configure(Config::default());
    }

    /// Live: disconnect then connect the device in OP_TEST_BT (radio restored afterwards).
    #[test]
    #[ignore]
    fn live_bt_disconnect_connect() {
        let id = std::env::var("OP_TEST_BT").unwrap();
        let conn = || {
            bluetooth()
                .into_iter()
                .find(|d| d.id == id)
                .map(|d| d.connected)
        };
        let wait = |want: bool| {
            (0..20).any(|_| {
                std::thread::sleep(std::time::Duration::from_secs(1));
                conn() == Some(want)
            })
        };
        configure(Config {
            enabled: true,
            ..Default::default()
        });
        let was_on = bt_radio().unwrap().State().unwrap() == RadioState::On;
        act(&json!({ "type": "bt", "op": "radio", "on": true }))
            .unwrap()
            .unwrap();
        let first = wait(true);
        println!(
            "connected after radio on: {first}, services {:?}",
            paired()
                .iter()
                .find(|d| format!("{:012x}", addr(d)) == id)
                .map(installed)
        );
        act(&json!({ "type": "bt", "id": id, "op": "disconnect" }))
            .unwrap()
            .unwrap();
        let off = wait(false);
        println!("disconnected: {off}");
        act(&json!({ "type": "bt", "id": id, "op": "connect" }))
            .unwrap()
            .unwrap();
        let on = wait(true);
        println!("reconnected: {on}");
        if !was_on {
            act(&json!({ "type": "bt", "op": "radio", "on": false }))
                .unwrap()
                .unwrap();
        }
        configure(Config::default());
        assert!(off && on);
    }

    /// Live: switch every monitor but OP_TEST_KEEP off for 20 s, then back on.
    #[test]
    #[ignore]
    fn live_screens() {
        let keep = vec![std::env::var("OP_TEST_KEEP").unwrap()];
        let before: Vec<String> = monitors().into_iter().map(|m| m.id).collect();
        configure(Config {
            enabled: true,
            keep_on: keep,
            ..Default::default()
        });
        let off = act(&json!({ "type": "screens", "on": false })).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(20));
        let still: Vec<String> = monitors().into_iter().map(|m| m.id).collect();
        let on = act(&json!({ "type": "screens", "on": true })).unwrap();
        configure(Config::default());
        println!("off {off:?} on {on:?}");
        assert_eq!(
            before, still,
            "the desktop keeps every monitor while they are off"
        );
        assert!(off.is_ok() && on.is_ok());
    }

    /// Live: run OP_TEST_OFF on OP_TEST_SSH the way the phone's "Screen off" does.
    #[test]
    #[ignore]
    fn live_host() {
        let h = Host { name: "test".into(), ssh: std::env::var("OP_TEST_SSH").unwrap(), off: std::env::var("OP_TEST_OFF").unwrap() };
        configure(Config { enabled: true, hosts: vec![h], ..Default::default() });
        let r = act(&json!({ "type": "host", "id": 0 })).unwrap();
        configure(Config::default());
        r.unwrap();
    }

    /// Live: brightness of OP_TEST_MON to 60 for 4 s, then back.
    #[test]
    #[ignore]
    fn live_brightness() {
        let id = std::env::var("OP_TEST_MON").unwrap();
        let m = monitors().into_iter().find(|m| m.id == id).unwrap();
        let (was, _) = info(&m).brightness.unwrap();
        configure(Config { enabled: true, ..Default::default() });
        act(&json!({ "type": "monitor", "id": id, "brightness": 60 })).unwrap().unwrap();
        std::thread::sleep(Duration::from_secs(4));
        act(&json!({ "type": "monitor", "id": id, "brightness": was })).unwrap().unwrap();
        configure(Config::default());
    }
}
