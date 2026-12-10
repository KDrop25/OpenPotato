//! OpenPotato virtual cables: one driver device (ROOT\OpenPotatoCable) per cable, created and
//! removed on demand, each named "OpenPotato <name>". Creating and removing devices needs admin,
//! so the app re-runs itself elevated (`--cable ...`, one Windows prompt) and reads the JSON
//! result; listing needs no admin.
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, time::Duration};
use windows::{
    core::{HSTRING, PCWSTR, PWSTR},
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DiInstallDevice, DiUninstallDevice, SetupDiCallClassInstaller,
                SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
                SetupDiDestroyDeviceInfoList, SetupDiGetDeviceInstanceIdW, SetupDiOpenDeviceInfoW,
                SetupDiSetClassInstallParamsW, SetupDiSetDeviceRegistryPropertyW, DICD_GENERATE_ID,
                DICS_FLAG_GLOBAL, DICS_PROPCHANGE, DIF_PROPERTYCHANGE, DIF_REGISTERDEVICE,
                DIINSTALLDEVICE_FLAGS, GUID_DEVCLASS_MEDIA, HDEVINFO, SPDRP_FRIENDLYNAME,
                SPDRP_HARDWAREID, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA, SP_PROPCHANGE_PARAMS,
            },
            FunctionDiscovery::PKEY_Device_FriendlyName,
        },
        Foundation::{CloseHandle, HWND},
        Media::Audio::{
            eCapture, eRender, EDataFlow, IDeviceTopology, IMMDevice, IMMDeviceEnumerator,
            MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                StructuredStorage::PropVariantToStringAlloc, CLSCTX_ALL, COINIT_MULTITHREADED,
                STGM_READ,
            },
            Threading::{GetExitCodeProcess, WaitForSingleObject},
        },
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
};

pub const HWID: &str = r"ROOT\OpenPotatoCable";
const PREFIX: &str = "OpenPotato ";

type Res<T> = Result<T, String>;

fn e(err: windows::core::Error) -> String {
    err.message()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Cable {
    /// What the user called it (an app name, "Desktop", "Mic").
    pub name: String,
    /// Endpoint apps play into.
    pub playback: String,
    /// Endpoint OpenPotato records from.
    pub capture: String,
    /// Device instance id, for removal.
    pub instance: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn as_bytes(w: &[u16]) -> &[u8] {
    // SAFETY: u16 slice reinterpreted as bytes (registry properties are byte buffers).
    unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) }
}

/// Device friendly name for a cable: "OpenPotato <name>", without characters that would
/// confuse the "Endpoint (Device)" parsing elsewhere.
pub fn friendly(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !matches!(c, '(' | ')' | '\\' | '/' | '"'))
        .take(40)
        .collect();
    let clean = clean.trim();
    match clean.strip_prefix(PREFIX) {
        Some(_) => clean.to_string(), // already "OpenPotato X": don't double the prefix
        None => format!("{PREFIX}{clean}"),
    }
}

/// The cable for a system role ("Desktop" / "Mic"), also under the older doubled name.
pub fn system(cables: &[Cable], role: &str) -> Option<Cable> {
    cables
        .iter()
        .find(|c| c.name == role || c.name == format!("{PREFIX}{role}"))
        .cloned()
}

/// `OpenPotato.exe --install-system` (the installer runs it): install the bundled cable driver
/// if needed, create the Desktop and Mic cables if missing (one admin prompt for both) and make
/// them Windows' default playback and recording. With test mode off this stops quietly; the
/// app explains what to do.
pub fn install_system() -> i32 {
    let have = list();
    let missing: Vec<String> = ["Desktop", "Mic"]
        .into_iter()
        .filter(|r| system(&have, r).is_none())
        .map(String::from)
        .collect();
    if !missing.is_empty() {
        let inf = crate::driver::bundled(&crate::driver::exe_dir());
        let made = match inf {
            Some(inf) if crate::driver::test_mode() && !crate::driver::installed() => {
                install_driver(&inf, &missing).map(drop)
            }
            _ => create(&missing).map(drop),
        };
        if let Err(m) = made {
            eprintln!("OpenPotato devices not created: {m}");
            return 0; // not fatal for the install
        }
    }
    let now = list();
    let (Some(desk), Some(mic)) = (system(&now, "Desktop"), system(&now, "Mic")) else {
        eprintln!("OpenPotato devices are missing after creation");
        return 0;
    };
    let r = crate::defaults::set_default(crate::defaults::PLAYBACK, &desk.playback).and(
        crate::defaults::set_default(crate::defaults::RECORDING, &mic.capture),
    );
    if let Err(m) = &r {
        eprintln!("could not set the default devices: {m}");
    }
    i32::from(r.is_err())
}

/// `OpenPotato.exe --uninstall-system` (the uninstaller runs it): put the user's previous
/// defaults back and remove every OpenPotato cable and the cable driver (one admin prompt).
pub fn uninstall_system() -> i32 {
    let restored = crate::defaults::restore_all();
    let ids: Vec<String> = list().into_iter().map(|c| c.instance).collect();
    let removed = if crate::driver::installed() {
        let mut args = vec!["remove-driver".to_string()];
        args.extend(ids);
        elevated(&args).is_ok()
    } else {
        ids.is_empty() || remove(&ids).is_ok()
    };
    i32::from(restored != 0 || !removed)
}

struct DevInfo(HDEVINFO);
impl Drop for DevInfo {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// (Elevated) create one cable device and install the OpenPotato driver on it.
fn create_device(name: &str) -> Res<String> {
    unsafe {
        let set =
            DevInfo(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None).map_err(e)?);
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiCreateDeviceInfoW(
            set.0,
            &HSTRING::from("MEDIA"),
            &GUID_DEVCLASS_MEDIA,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut info),
        )
        .map_err(e)?;
        let hwid: Vec<u16> = HWID.encode_utf16().chain([0, 0]).collect(); // REG_MULTI_SZ
        SetupDiSetDeviceRegistryPropertyW(
            set.0,
            &mut info,
            SPDRP_HARDWAREID,
            Some(as_bytes(&hwid)),
        )
        .map_err(e)?;
        SetupDiSetDeviceRegistryPropertyW(
            set.0,
            &mut info,
            SPDRP_FRIENDLYNAME,
            Some(as_bytes(&wide(&friendly(name)))),
        )
        .map_err(e)?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&info)).map_err(e)?;
        let mut buf = [0u16; 256];
        let mut len = 0u32;
        SetupDiGetDeviceInstanceIdW(set.0, &info, Some(&mut buf), Some(&mut len)).map_err(e)?;
        let instance = String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]);
        // Best driver from the driver store (the installer or Settings put it there).
        if let Err(err) = DiInstallDevice(None, set.0, &info, None, DIINSTALLDEVICE_FLAGS(0), None)
        {
            let _ = DiUninstallDevice(HWND::default(), set.0, &info, 0, None);
            return Err(format!(
                "the OpenPotato cable driver is not installed or not allowed ({})",
                err.message()
            ));
        }
        // Installing the driver resets the name from the INF; set ours again.
        name_and_restart(&set, &mut info, name)?;
        Ok(instance)
    }
}

/// Set a cable's device name and restart it, so Windows names its speaker and microphone
/// "Speakers (OpenPotato <name>)" / "Microphone (OpenPotato <name>)".
unsafe fn name_and_restart(set: &DevInfo, info: &mut SP_DEVINFO_DATA, name: &str) -> Res<()> {
    let fname = wide(&friendly(name));
    SetupDiSetDeviceRegistryPropertyW(set.0, info, SPDRP_FRIENDLYNAME, Some(as_bytes(&fname)))
        .map_err(e)?;
    let params = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: DICS_PROPCHANGE,
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    SetupDiSetClassInstallParamsW(
        set.0,
        Some(info),
        Some(&params.ClassInstallHeader),
        std::mem::size_of::<SP_PROPCHANGE_PARAMS>() as u32,
    )
    .map_err(e)?;
    SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, set.0, Some(info)).map_err(e)
}

/// (Elevated) rename an OpenPotato cable: its device and both endpoints follow.
fn rename_device(instance: &str, name: &str) -> Res<Cable> {
    if !instance.to_uppercase().starts_with(r"ROOT\MEDIA\")
        || !list()
            .iter()
            .any(|c| c.instance.eq_ignore_ascii_case(instance))
    {
        return Err(format!("{instance} is not an OpenPotato cable"));
    }
    unsafe {
        let set =
            DevInfo(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None).map_err(e)?);
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiOpenDeviceInfoW(set.0, &HSTRING::from(instance), None, 0, Some(&mut info))
            .map_err(e)?;
        name_and_restart(&set, &mut info, name)?;
    }
    wait_endpoints(instance, name)
}

/// (Elevated) remove a cable device by instance id. Only OpenPotato cables (ROOT\MEDIA\...).
fn remove_device(instance: &str) -> Res<()> {
    if !instance.to_uppercase().starts_with(r"ROOT\MEDIA\") {
        return Err(format!("{instance} is not an OpenPotato cable"));
    }
    unsafe {
        let set =
            DevInfo(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None).map_err(e)?);
        let mut info = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiOpenDeviceInfoW(set.0, &HSTRING::from(instance), None, 0, Some(&mut info))
            .map_err(e)?;
        DiUninstallDevice(HWND::default(), set.0, &info, 0, None).map_err(e)
    }
}

fn com() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn take(p: PWSTR) -> String {
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const c_void)) };
    s
}

/// The driver device an endpoint belongs to, as "root#media#0008" style text (lowercase).
fn endpoint_devnode(d: &IMMDevice) -> Option<String> {
    unsafe {
        let topo: IDeviceTopology = d.Activate(CLSCTX_ALL, None).ok()?;
        let conn = topo.GetConnector(0).ok()?;
        Some(take(conn.GetDeviceIdConnectedTo().ok()?).to_lowercase())
    }
}

fn name_of(d: &IMMDevice) -> Option<String> {
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        PropVariantToStringAlloc(&v).ok().map(take)
    }
}

/// Active endpoints of one direction: (name, devnode, device).
fn endpoints(flow: EDataFlow) -> Vec<(String, String, IMMDevice)> {
    com();
    let Ok(en) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }) else {
        return Vec::new();
    };
    let Ok(col) = (unsafe { en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    (0..unsafe { col.GetCount() }.unwrap_or(0))
        .filter_map(|i| {
            let d = unsafe { col.Item(i) }.ok()?;
            Some((name_of(&d)?, endpoint_devnode(&d).unwrap_or_default(), d))
        })
        .collect()
}

fn devnode_key(instance: &str) -> String {
    instance.replace('\\', "#").to_lowercase()
}

/// The cable name in an endpoint name: "Speakers (OpenPotato Spotify)" -> "Spotify". Windows
/// numbers clashing names ("Speakers (2- OpenPotato Spotify)"), so the "2- " is skipped.
fn cable_name(endpoint: &str) -> String {
    let dev = endpoint
        .rsplit_once('(')
        .map(|(_, d)| d.trim_end_matches(')').trim())
        .unwrap_or(endpoint);
    let dev = match dev.split_once("- ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => dev,
    };
    dev.strip_prefix(PREFIX).unwrap_or("").to_string()
}

/// `OpenPotato.exe --cables`: the cables found, then every active endpoint and its device node.
pub fn report() {
    use std::io::Write;
    com();
    let Ok(en) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }) else {
        return;
    };
    for flow in [eRender, eCapture] {
        let Ok(col) = (unsafe { en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
            continue;
        };
        for i in 0..unsafe { col.GetCount() }.unwrap_or(0) {
            let Ok(d) = (unsafe { col.Item(i) }) else {
                continue;
            };
            print!("endpoint {} -> ", name_of(&d).unwrap_or_default());
            let _ = std::io::stdout().flush();
            println!("{}", endpoint_devnode(&d).unwrap_or_default());
        }
    }
    for c in list() {
        println!(
            "cable {:?}: {} | {} [{}]",
            c.name, c.playback, c.capture, c.instance
        );
    }
}

/// Every OpenPotato cable present, with its endpoints.
pub fn list() -> Vec<Cable> {
    let (outs, ins) = (endpoints(eRender), endpoints(eCapture));
    let mut v: Vec<Cable> = outs
        .iter()
        .filter_map(|(play, node, _)| {
            // The two sides sit on different topology filters of the same device
            // ("...root#media#0008#{...}	opologyspeaker" / "...	opologymicarray1"),
            // so pair them by device instance, not by the full node text.
            let id = instance_of(node)?;
            let (cap, ..) = ins
                .iter()
                .find(|(_, n, _)| instance_of(n).as_ref() == Some(&id))?;
            let name = cable_name(play);
            (!name.is_empty() || play.contains("OpenPotato")).then(|| Cable {
                name: if name.is_empty() {
                    "Cable".into()
                } else {
                    name
                },
                playback: play.clone(),
                capture: cap.clone(),
                instance: id,
            })
        })
        .collect();
    v.sort_by(|a, b| a.instance.cmp(&b.instance));
    v
}

/// Device instance of an endpoint's devnode text: `{2}.\?\root#media#0008#{...}\topologyspeaker`
/// -> `ROOT\MEDIA\0008`. None for devices that aren't OpenPotato's root-enumerated cables.
fn instance_of(node: &str) -> Option<String> {
    let start = node.find("root#media#")?;
    let id: Vec<&str> = node[start..].split('#').take(3).collect();
    (id.len() == 3).then(|| id.join("\\").to_uppercase())
}

/// (Elevated) after creating `instance`, wait for its two endpoints (they are named from the
/// device's friendly name, "Speakers (OpenPotato <name>)"; Windows does not let apps rename
/// endpoints, so whatever it chose is returned).
fn wait_endpoints(instance: &str, name: &str) -> Res<Cable> {
    let key = devnode_key(instance);
    let want = friendly(name);
    let mut last = None;
    for k in 0..60 {
        let find = |flow| {
            endpoints(flow)
                .into_iter()
                .find(|(_, n, _)| n.contains(&key))
        };
        if let (Some(play), Some(cap)) = (find(eRender), find(eCapture)) {
            let named = play.0.contains(&want) && cap.0.contains(&want);
            last = Some((play.0, cap.0));
            if named || k >= 40 {
                break; // renamed after the restart, or give up waiting for the new names
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let (playback, capture) =
        last.ok_or("the cable was created but its speaker and microphone did not appear")?;
    Ok(Cable {
        name: name.into(),
        playback,
        capture,
        instance: instance.into(),
    })
}

// --- Elevation ---

/// Entry point for `OpenPotato.exe --cable <verb> --out <file> <args...>` (run
/// elevated). Writes `{"ok": [...]}` or `{"error": "..."}` to the out file.
pub fn cli(args: &[String]) -> i32 {
    // This helper runs as administrator, which a normal-user installer cannot close: never let it linger.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(180));
        std::process::exit(3);
    });
    let out = args
        .iter()
        .position(|a| a == "--out")
        .and_then(|i| args.get(i + 1).cloned());
    let rest: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| *a != "--out" && args.get(i.wrapping_sub(1)).is_none_or(|p| p != "--out"))
        .map(|(_, a)| a)
        .collect();
    com();
    let result: Res<serde_json::Value> = match rest.first().map(|s| s.as_str()) {
        Some("create") => create_all(&rest[1..]),
        // Install the driver package, then create any cables named after it (same prompt).
        Some("install-driver") if rest.len() >= 2 => {
            crate::driver::install(rest[1]).and_then(|_| create_all(&rest[2..]))
        }
        Some("rename") if rest.len() == 3 => {
            rename_device(rest[1], rest[2]).map(|c| serde_json::json!([c]))
        }
        Some("remove") => rest[1..]
            .iter()
            .map(|id| remove_device(id))
            .collect::<Res<Vec<()>>>()
            .map(|_| serde_json::json!([])),
        // Remove these cables, then the driver package.
        Some("remove-driver") => rest[1..]
            .iter()
            .try_for_each(|id| remove_device(id))
            .and_then(|_| crate::driver::remove())
            .map(|_| serde_json::json!([])),
        _ => Err(
            "usage: --cable create <name>... | rename <instance> <name> | \
             remove <instance>... | install-driver <inf> [<name>...] | remove-driver <instance>..."
                .into(),
        ),
    };
    let body = match &result {
        Ok(v) => serde_json::json!({ "ok": v }),
        Err(m) => serde_json::json!({ "error": m }),
    };
    if let Some(path) = out {
        let _ = std::fs::write(path, body.to_string());
    }
    i32::from(result.is_err())
}

/// (Elevated) create cables named `names`.
fn create_all(names: &[&String]) -> Res<serde_json::Value> {
    if names.is_empty() {
        return Ok(serde_json::json!([]));
    }
    // Windows makes a new audio device the default by itself; a cable must never take over PC
    // sound, so whatever the defaults were is put back afterwards.
    let before = crate::defaults::snapshot();
    let made = names
        .iter()
        .map(|n| create_device(n).and_then(|id| wait_endpoints(&id, n)))
        .collect::<Res<Vec<Cable>>>();
    std::thread::sleep(Duration::from_millis(500)); // Windows switches a moment later
    let _ = crate::defaults::put_back(&before);
    made.map(|v| serde_json::json!(v))
}

/// Run this exe elevated with `args` (one Windows admin prompt) and return its JSON result.
fn elevated(args: &[String]) -> Res<serde_json::Value> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::env::temp_dir().join(format!("openpotato-cable-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let quote = |s: &str| format!("\"{}\"", s.replace('"', ""));
    let params: Vec<String> = ["--cable".to_string()]
        .into_iter()
        .chain(args.iter().map(|a| quote(a)))
        .chain(["--out".into(), quote(&out.to_string_lossy())])
        .collect();
    let (file, params) = (
        HSTRING::from(exe.as_os_str()),
        HSTRING::from(params.join(" ")),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: windows::core::w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info)
            .map_err(|_| "Windows did not allow it (the admin prompt was declined)".to_string())?;
        // Never wait forever: a stuck elevated helper must not keep this app (or the installer) hostage.
        WaitForSingleObject(info.hProcess, 240_000);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    let text = std::fs::read_to_string(&out)
        .map_err(|_| "the cable helper did not report back".to_string())?;
    let _ = std::fs::remove_file(&out);
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    match v.get("error").and_then(|m| m.as_str()) {
        Some(m) => Err(m.to_string()),
        None => Ok(v["ok"].clone()),
    }
}

/// Cables with these names, in order: an existing cable of the same name is reused (setup and
/// imports run more than once); only the missing ones are created, with one admin prompt.
pub fn create(names: &[String]) -> Res<Vec<Cable>> {
    let mut have = list();
    let key = |n: &str| friendly(n).to_lowercase();
    let mut out: Vec<Option<Cable>> = names
        .iter()
        .map(|n| {
            let i = have.iter().position(|c| key(&c.name) == key(n))?;
            Some(have.swap_remove(i)) // each existing cable is handed out once
        })
        .collect();
    let missing: Vec<String> = names
        .iter()
        .zip(&out)
        .filter(|(_, c)| c.is_none())
        .map(|(n, _)| n.clone())
        .collect();
    if !missing.is_empty() {
        // Without a loadable driver the prompt would be for nothing; the UI guides instead.
        if !crate::driver::installed() {
            return Err("the OpenPotato cable driver is not installed".into());
        }
        if !crate::driver::test_mode() {
            return Err(crate::driver::TEST_MODE_OFF.into());
        }
        let mut args = vec!["create".to_string()];
        args.extend(missing);
        let made: Vec<Cable> =
            serde_json::from_value(elevated(&args)?).map_err(|e| e.to_string())?;
        let mut made = made.into_iter();
        for slot in out.iter_mut().filter(|c| c.is_none()) {
            *slot = made.next();
        }
    }
    out.into_iter()
        .map(|c| c.ok_or_else(|| "a cable was not created".to_string()))
        .collect()
}

/// Install the driver package from `inf` and create cables named `names` (one admin prompt).
pub fn install_driver(inf: &std::path::Path, names: &[String]) -> Res<Vec<Cable>> {
    let mut args = vec!["install-driver".to_string(), inf.to_string_lossy().into()];
    args.extend(names.iter().cloned());
    serde_json::from_value(elevated(&args)?).map_err(|e| e.to_string())
}

pub fn rename(instance: &str, name: &str) -> Res<Cable> {
    let v: Vec<Cable> =
        serde_json::from_value(elevated(&["rename".into(), instance.into(), name.into()])?)
            .map_err(|e| e.to_string())?;
    v.into_iter()
        .next()
        .ok_or_else(|| "the cable was not renamed".into())
}

pub fn remove(instances: &[String]) -> Res<()> {
    let mut args = vec!["remove".to_string()];
    args.extend(instances.iter().cloned());
    elevated(&args).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_keys() {
        assert_eq!(friendly("Spotify"), "OpenPotato Spotify");
        assert_eq!(friendly("A (b) / \"c\""), "OpenPotato A b  c");
        assert_eq!(friendly("OpenPotato Desktop"), "OpenPotato Desktop");
        let c = |n: &str| Cable {
            name: n.into(),
            playback: String::new(),
            capture: String::new(),
            instance: n.into(),
        };
        assert_eq!(
            system(&[c("Spotify"), c("OpenPotato Desktop")], "Desktop")
                .unwrap()
                .name,
            "OpenPotato Desktop"
        );
        assert_eq!(system(&[c("Mic")], "Mic").unwrap().name, "Mic");
        assert!(system(&[c("Spotify")], "Desktop").is_none());
        assert_eq!(devnode_key(r"ROOT\MEDIA\0008"), "root#media#0008");
        assert_eq!(cable_name("Speakers (OpenPotato Spotify)"), "Spotify");
        assert_eq!(cable_name("Speakers (2- OpenPotato Spotify)"), "Spotify");
        assert_eq!(
            cable_name("Microphone Array (OpenPotato OpenPotato Desktop)"),
            "OpenPotato Desktop"
        );
        assert_eq!(cable_name("Speakers (Realtek(R) Audio)"), "");
        assert!(remove_device(r"USB\VID_1234\5").is_err()); // never touches other devices
    }

    /// Read-only on the live system.
    #[test]
    fn lists_cables() {
        eprintln!("{:?}", list());
    }

    #[test]
    fn instance_of_pairs_both_topology_filters() {
        let play = r"{2}.\?\root#media#0007#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\topologyspeaker";
        let cap =
            r"{2}.\?\root#media#0007#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\topologymicarray1";
        assert_eq!(instance_of(play).as_deref(), Some(r"ROOT\MEDIA\0007"));
        assert_eq!(instance_of(play), instance_of(cap));
        assert_eq!(instance_of(r"{2}.\?\hdaudio#func_01&ven_10ec"), None);
    }
}
