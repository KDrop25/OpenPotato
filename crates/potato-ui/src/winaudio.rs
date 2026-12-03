//! Per-app audio on Windows: list the apps playing sound, set their volume and mute (documented
//! WASAPI session API), and pin an app to an output device (Windows' per-app "Output device"
//! setting, reached through the undocumented AudioPolicyConfig factory, as tools such as
//! EarTrumpet do; the factory's interface IID pins the method layout, so a Windows build with a
//! different layout fails the cast instead of calling the wrong method).
use serde::Serialize;
use std::{collections::BTreeMap, ffi::c_void};
use windows::{
    core::{Interface, GUID, HRESULT, HSTRING, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::CloseHandle,
        Media::Audio::{
            eConsole, eMultimedia, eRender, EDataFlow, ERole, Endpoints::IAudioMeterInformation,
            IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
            ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                StructuredStorage::PropVariantToStringAlloc, CLSCTX_ALL, COINIT_MULTITHREADED,
                STGM_READ,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
            WinRT::RoGetActivationFactory,
        },
    },
};

pub type Res<T> = Result<T, String>;

fn e(err: windows::core::Error) -> String {
    err.message()
}

#[derive(Serialize, Clone, Debug)]
pub struct AppAudio {
    pub pid: u32,
    pub name: String,
    pub exe: String,
    pub volume: f32,
    pub muted: bool,
    pub peak: f32,
    /// Output device this app is pinned to; None = the Windows default.
    pub device: Option<String>,
    pub music: bool,
}

/// Apps whose main job is playing music or video, listed first in the UI.
const MUSIC: &[&str] = &[
    "spotify",
    "applemusic",
    "itunes",
    "music.ui",
    "musicbee",
    "foobar2000",
    "aimp",
    "vlc",
    "tidal",
    "deezer",
    "amazon music",
    "youtube music",
    "winamp",
    "mediamonkey",
    "potplayer",
    "mpv",
    "groove",
    "audacious",
    "qobuz",
    "soundcloud",
    "plexamp",
];

pub fn is_music(exe_stem: &str) -> bool {
    let s = exe_stem.to_lowercase();
    MUSIC
        .iter()
        .any(|m| s.contains(m) || s.replace(' ', "").contains(&m.replace(' ', "")))
}

/// "spotify" -> "Spotify", "msedge" -> "Microsoft Edge" for a few well-known names.
pub fn pretty(exe_stem: &str) -> String {
    match exe_stem.to_lowercase().as_str() {
        "msedge" => "Microsoft Edge".into(),
        "chrome" => "Google Chrome".into(),
        "firefox" => "Firefox".into(),
        "discord" => "Discord".into(),
        "applemusic" => "Apple Music".into(),
        "steamwebhelper" => "Steam".into(),
        _ => {
            let mut c = exe_stem.chars();
            c.next().map_or_else(String::new, |f| {
                f.to_uppercase().collect::<String>() + c.as_str()
            })
        }
    }
}

fn com() {
    // S_FALSE / RPC_E_CHANGED_MODE are fine: COM is usable on this thread either way.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn enumerator() -> Res<IMMDeviceEnumerator> {
    com();
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(e)
}

fn pwstr_take(p: PWSTR) -> String {
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const c_void)) };
    s
}

pub(crate) fn friendly_name(dev: &IMMDevice) -> Option<String> {
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        PropVariantToStringAlloc(&v).ok().map(pwstr_take)
    }
}

/// Active output endpoints: (MMDevice id, friendly name, device).
fn outputs() -> Res<Vec<(String, String, IMMDevice)>> {
    let en = enumerator()?;
    let col = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.map_err(e)?;
    let n = unsafe { col.GetCount() }.map_err(e)?;
    Ok((0..n)
        .filter_map(|i| {
            let d = unsafe { col.Item(i) }.ok()?;
            let id = pwstr_take(unsafe { d.GetId() }.ok()?);
            Some((id, friendly_name(&d)?, d))
        })
        .collect())
}

fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Every audio session of every app (across all output devices), as (pid, session volume, meter).
fn sessions() -> Res<Vec<(u32, ISimpleAudioVolume, Option<IAudioMeterInformation>)>> {
    let mut out = Vec::new();
    for (_, _, dev) in outputs()? {
        let Ok(mgr) = (unsafe { dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
            continue;
        };
        let Ok(list) = (unsafe { mgr.GetSessionEnumerator() }) else {
            continue;
        };
        for k in 0..unsafe { list.GetCount() }.unwrap_or(0) {
            let Ok(ctl) = (unsafe { list.GetSession(k) }) else {
                continue;
            };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            // S_OK means "this is the system sounds session"; skip it and pid 0.
            if unsafe { ctl2.IsSystemSoundsSession() } == HRESULT(0) {
                continue;
            }
            let pid = unsafe { ctl2.GetProcessId() }.unwrap_or(0);
            if pid == 0 {
                continue;
            }
            let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            out.push((pid, vol, ctl.cast::<IAudioMeterInformation>().ok()));
        }
    }
    Ok(out)
}

pub fn apps() -> Res<Vec<AppAudio>> {
    let names: BTreeMap<String, String> =
        outputs()?.into_iter().map(|(id, n, _)| (id, n)).collect();
    let policy = Policy::open().ok();
    let mut by_pid: BTreeMap<u32, AppAudio> = BTreeMap::new();
    for (pid, vol, meter) in sessions()? {
        let peak = meter
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0);
        if let Some(a) = by_pid.get_mut(&pid) {
            a.peak = a.peak.max(peak);
            continue;
        }
        let path = exe_path(pid).unwrap_or_default();
        let file = path.rsplit('\\').next().unwrap_or("").to_string();
        let stem = file
            .strip_suffix(".exe")
            .or(file.strip_suffix(".EXE"))
            .unwrap_or(&file)
            .to_string();
        if stem.is_empty() {
            continue; // process already gone
        }
        let device = policy
            .as_ref()
            .and_then(|p| p.get(pid).ok().flatten())
            .and_then(|id| names.get(&id).cloned());
        by_pid.insert(
            pid,
            AppAudio {
                pid,
                name: pretty(&stem),
                music: is_music(&stem),
                exe: file,
                volume: unsafe { vol.GetMasterVolume() }.unwrap_or(1.0),
                muted: unsafe { vol.GetMute() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false),
                peak,
                device,
            },
        );
    }
    let mut v: Vec<AppAudio> = by_pid.into_values().collect();
    v.sort_by(|a, b| {
        b.music
            .cmp(&a.music)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(v)
}

fn each_session(pid: u32, f: impl Fn(&ISimpleAudioVolume) -> windows::core::Result<()>) -> Res<()> {
    let mut found = false;
    for (p, vol, _) in sessions()? {
        if p == pid {
            f(&vol).map_err(e)?;
            found = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(format!("no audio session for process {pid}"))
    }
}

pub fn set_volume(pid: u32, volume: f32) -> Res<()> {
    let v = volume.clamp(0.0, 1.0);
    each_session(pid, |s| unsafe { s.SetMasterVolume(v, &GUID::zeroed()) })
}

pub fn set_mute(pid: u32, muted: bool) -> Res<()> {
    each_session(pid, |s| unsafe { s.SetMute(muted, &GUID::zeroed()) })
}

/// Pin `pid` to the output device named `device`, or back to the Windows default (None).
pub fn set_device(pid: u32, device: Option<&str>) -> Res<()> {
    let id = match device {
        None => None,
        Some(name) => Some(
            outputs()?
                .into_iter()
                .find(|(_, n, _)| n == name)
                .map(|(id, ..)| id)
                .ok_or_else(|| format!("no output device named {name:?}"))?,
        ),
    };
    let p = Policy::open()?;
    for role in [eConsole, eMultimedia] {
        p.set(pid, role, id.as_deref())?;
    }
    Ok(())
}

// --- Windows.Media.Internal.AudioPolicyConfig (undocumented) ---

/// Method layout of IAudioPolicyConfigFactory (Windows 10 21H2 and later, incl. Windows 11).
#[windows::core::interface("ab3d4648-e242-459f-b02f-541c70306324")]
unsafe trait IAudioPolicyConfigFactory: windows::core::IUnknown {
    // IInspectable (the macro takes IUnknown parents only, so its methods are spelled out)
    fn __get_iids(&self) -> HRESULT;
    fn __get_runtime_class_name(&self) -> HRESULT;
    fn __get_trust_level(&self) -> HRESULT;
    fn __add_ctx_volume_change(&self) -> HRESULT;
    fn __remove_ctx_volume_changed(&self) -> HRESULT;
    fn __add_ringer_vibrate_state_changed(&self) -> HRESULT;
    fn __remove_ringer_vibrate_state_change(&self) -> HRESULT;
    fn __set_volume_group_gain_for_id(&self) -> HRESULT;
    fn __get_volume_group_gain_for_id(&self) -> HRESULT;
    fn __get_active_volume_group_for_endpoint_id(&self) -> HRESULT;
    fn __get_volume_groups_for_endpoint(&self) -> HRESULT;
    fn __get_current_volume_context(&self) -> HRESULT;
    fn __set_volume_group_mute_for_id(&self) -> HRESULT;
    fn __get_volume_group_mute_for_id(&self) -> HRESULT;
    fn __set_ringer_vibrate_state(&self) -> HRESULT;
    fn __get_ringer_vibrate_state(&self) -> HRESULT;
    fn __set_preferred_chat_application(&self) -> HRESULT;
    fn __reset_preferred_chat_application(&self) -> HRESULT;
    fn __get_preferred_chat_application(&self) -> HRESULT;
    fn __get_current_chat_applications(&self) -> HRESULT;
    fn __add_chat_context_changed(&self) -> HRESULT;
    fn __remove_chat_context_changed(&self) -> HRESULT;
    fn SetPersistedDefaultAudioEndpoint(
        &self,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device: *mut c_void, // HSTRING (borrowed)
    ) -> HRESULT;
    fn GetPersistedDefaultAudioEndpoint(
        &self,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device: *mut *mut c_void, // HSTRING (returned, owned by caller)
    ) -> HRESULT;
}

/// Interface id that render endpoints carry in their persisted device-path form.
const RENDER_IF: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";

struct Policy(IAudioPolicyConfigFactory);

impl Policy {
    fn open() -> Res<Policy> {
        com();
        unsafe {
            RoGetActivationFactory(&HSTRING::from("Windows.Media.Internal.AudioPolicyConfig"))
        }
        .map(Policy)
        .map_err(|err| {
            format!(
                "per-app output device is not available on this Windows version ({})",
                err.message()
            )
        })
    }

    fn set(&self, pid: u32, role: ERole, mmdevice_id: Option<&str>) -> Res<()> {
        let path = mmdevice_id
            .map(|id| HSTRING::from(format!(r"\\?\SWD#MMDEVAPI#{id}#{RENDER_IF}")))
            .unwrap_or_default();
        let raw: *mut c_void = unsafe { std::mem::transmute_copy(&path) };
        unsafe {
            self.0
                .SetPersistedDefaultAudioEndpoint(pid, eRender, role, raw)
        }
        .ok()
        .map_err(e)
    }

    /// The MMDevice id `pid` is pinned to (multimedia role), if any.
    fn get(&self, pid: u32) -> Res<Option<String>> {
        let mut raw: *mut c_void = std::ptr::null_mut();
        unsafe {
            self.0
                .GetPersistedDefaultAudioEndpoint(pid, eRender, eMultimedia, &mut raw)
        }
        .ok()
        .map_err(e)?;
        if raw.is_null() {
            return Ok(None);
        }
        let s: HSTRING = unsafe { std::mem::transmute(raw) };
        Ok(device_id_from_path(&s.to_string()))
    }
}

/// `\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{guid}#{iface}` -> `{0.0.0.00000000}.{guid}`.
fn device_id_from_path(path: &str) -> Option<String> {
    let rest = path.split("MMDEVAPI#").nth(1)?;
    let id = rest.rsplit_once('#').map_or(rest, |(id, _)| id);
    (!id.is_empty()).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_path_roundtrip_and_names() {
        let id = "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}";
        let path = format!(r"\\?\SWD#MMDEVAPI#{id}#{RENDER_IF}");
        assert_eq!(device_id_from_path(&path).as_deref(), Some(id));
        assert_eq!(device_id_from_path(""), None);
        assert!(is_music("Spotify") && is_music("AppleMusic") && !is_music("chrome"));
        assert_eq!(pretty("spotify"), "Spotify");
        assert_eq!(pretty("msedge"), "Microsoft Edge");
    }

    /// Live: route a throwaway process (pid in OP_TEST_PID, playing silence) to OP_TEST_DEVICE,
    /// set its volume and mute, read everything back, then restore. Run with --ignored.
    #[test]
    #[ignore]
    fn routes_and_controls_a_test_process() {
        let pid: u32 = std::env::var("OP_TEST_PID").unwrap().parse().unwrap();
        let dev = std::env::var("OP_TEST_DEVICE").unwrap();
        let find = || {
            apps()
                .unwrap()
                .into_iter()
                .find(|a| a.pid == pid)
                .expect("test app has a session")
        };
        set_volume(pid, 0.25).unwrap();
        set_mute(pid, true).unwrap();
        set_device(pid, Some(&dev)).unwrap();
        let a = find();
        eprintln!("{a:?}");
        assert!((a.volume - 0.25).abs() < 0.01 && a.muted);
        assert_eq!(a.device.as_deref(), Some(dev.as_str()));
        set_device(pid, None).unwrap();
        set_mute(pid, false).unwrap();
        set_volume(pid, 1.0).unwrap();
        let a = find();
        assert_eq!(a.device, None);
        assert!(!a.muted && (a.volume - 1.0).abs() < 0.01);
    }

    /// Read-only on the live system: enumerating apps and the policy factory must work.
    #[test]
    fn lists_apps_and_reaches_policy_factory() {
        apps().unwrap();
        Policy::open().unwrap();
    }
}
