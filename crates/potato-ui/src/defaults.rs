//! Windows default sound devices: read them, set an OpenPotato cable as the default for all three
//! roles (Default, Multimedia, Communications), and put the user's previous choice back. Setting
//! uses the undocumented IPolicyConfig (as EarTrumpet and SoundSwitch do); the IID pins the
//! method layout, so a mismatched Windows build fails the cast instead of calling the wrong
//! method. No admin needed. The previous defaults are saved before the first change.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use windows::{
    core::{HRESULT, HSTRING, PCWSTR},
    Win32::{
        Media::Audio::{
            eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole,
            IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
        },
    },
};

type Res<T> = Result<T, String>;

const ROLES: [(ERole, &str); 3] = [
    (eConsole, "console"),
    (eMultimedia, "multimedia"),
    (eCommunications, "communications"),
];

#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: windows::core::IUnknown {
    fn __get_mix_format(&self) -> HRESULT;
    fn __get_device_format(&self) -> HRESULT;
    fn __reset_device_format(&self) -> HRESULT;
    fn __set_device_format(&self) -> HRESULT;
    fn __get_processing_period(&self) -> HRESULT;
    fn __set_processing_period(&self) -> HRESULT;
    fn __get_share_mode(&self) -> HRESULT;
    fn __set_share_mode(&self) -> HRESULT;
    fn __get_property_value(&self) -> HRESULT;
    fn __set_property_value(&self) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

const CLSID_POLICY_CONFIG: windows::core::GUID =
    windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn com() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn enumerator() -> Res<IMMDeviceEnumerator> {
    com();
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(|e| e.message())
}

/// (id, friendly name) of every active endpoint in one direction.
fn endpoints(flow: EDataFlow) -> Res<Vec<(String, String)>> {
    let en = enumerator()?;
    unsafe {
        let col = en
            .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
            .map_err(|e| e.message())?;
        let mut v = Vec::new();
        for i in 0..col.GetCount().unwrap_or(0) {
            let Ok(d) = col.Item(i) else { continue };
            let Ok(p) = d.GetId() else { continue };
            let id = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(name) = crate::winaudio::friendly_name(&d) {
                v.push((id, name));
            }
        }
        Ok(v)
    }
}

fn default_id(flow: EDataFlow, role: ERole) -> Option<String> {
    let en = enumerator().ok()?;
    unsafe {
        let d = en.GetDefaultAudioEndpoint(flow, role).ok()?;
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn set_all_roles(id: &str) -> Res<()> {
    com();
    let pc: IPolicyConfig = unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) }
        .map_err(|e| {
            format!(
                "this Windows version does not allow changing the default device ({})",
                e.message()
            )
        })?;
    let h = HSTRING::from(id);
    for (role, _) in ROLES {
        unsafe { pc.SetDefaultEndpoint(PCWSTR(h.as_ptr()), role) }
            .ok()
            .map_err(|e| e.message())?;
    }
    Ok(())
}

/// Saved previous defaults: direction ("playback" / "recording") -> role -> endpoint id.
type Saved = BTreeMap<String, BTreeMap<String, String>>;

fn saved_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("OpenPotato")
        .join("previous-defaults.json")
}

fn load() -> Saved {
    std::fs::read_to_string(saved_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(s: &Saved) -> Res<()> {
    let p = saved_path();
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(p, serde_json::to_string_pretty(s).unwrap()).map_err(|e| e.to_string())
}

fn dir(flow: EDataFlow) -> &'static str {
    if flow == eRender {
        "playback"
    } else {
        "recording"
    }
}

/// Make the endpoint named `device` the default for all roles, remembering the old defaults
/// (only the first time, so repeated changes still restore to the user's own choice).
pub fn set_default(flow: EDataFlow, device: &str) -> Res<()> {
    let id = endpoints(flow)?
        .into_iter()
        .find(|(_, n)| n == device)
        .map(|(id, _)| id)
        .ok_or_else(|| format!("no sound device named {device:?}"))?;
    let mut s = load();
    if !s.contains_key(dir(flow)) {
        let before: BTreeMap<String, String> = ROLES
            .iter()
            .filter_map(|(r, name)| default_id(flow, *r).map(|id| (name.to_string(), id)))
            .collect();
        s.insert(dir(flow).into(), before);
        save(&s)?;
    }
    set_all_roles(&id)
}

/// Put back the defaults saved before OpenPotato changed them (no-op if nothing was saved).
pub fn restore(flow: EDataFlow) -> Res<()> {
    let mut s = load();
    let Some(before) = s.remove(dir(flow)) else {
        return Ok(());
    };
    let present: Vec<String> = endpoints(flow)?.into_iter().map(|(id, _)| id).collect();
    com();
    let pc: IPolicyConfig = unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) }
        .map_err(|e| e.message())?;
    for (role, name) in ROLES {
        if let Some(id) = before.get(name).filter(|id| present.contains(id)) {
            let h = HSTRING::from(id.as_str());
            let _ = unsafe { pc.SetDefaultEndpoint(PCWSTR(h.as_ptr()), role) };
        }
    }
    save(&s)
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Status {
    pub playback: Option<String>,
    pub recording: Option<String>,
    pub saved_playback: bool,
    pub saved_recording: bool,
}

pub fn status() -> Status {
    let name = |flow| {
        let id = default_id(flow, eConsole)?;
        endpoints(flow)
            .ok()?
            .into_iter()
            .find(|(i, _)| *i == id)
            .map(|(_, n)| n)
    };
    let s = load();
    Status {
        playback: name(eRender),
        recording: name(eCapture),
        saved_playback: s.contains_key("playback"),
        saved_recording: s.contains_key("recording"),
    }
}

/// `OpenPotato.exe --restore-defaults` (the uninstaller runs it).
pub fn restore_all() -> i32 {
    i32::from(restore(eRender).is_err() | restore(eCapture).is_err())
}

pub use windows::Win32::Media::Audio::{eCapture as RECORDING, eRender as PLAYBACK};

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only on the live system: the policy object casts to the pinned IID.
    #[test]
    fn reads_defaults_and_reaches_policy_config() {
        com();
        let pc: Result<IPolicyConfig, _> =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) };
        assert!(pc.is_ok(), "IPolicyConfig not available");
        eprintln!("{:?}", status());
    }
}
