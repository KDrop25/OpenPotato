//! Bluetooth discovery and pairing for the phone remote: scans for nearby unpaired devices
//! (classic and BLE) for a while, and pairs one on request. The remote serves `state` and `act`.
use crate::room::{bt_radio, e, enabled};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows_collections::{IIterable, IMapView};
use windows::{
    core::HSTRING,
    Devices::{
        Bluetooth::{BluetoothDevice, BluetoothLEDevice, BluetoothMajorClass},
        Enumeration::{
            DeviceInformation, DeviceInformationCustomPairing, DeviceInformationKind,
            DeviceInformationUpdate, DevicePairingKinds, DevicePairingRequestedEventArgs, DevicePairingResultStatus,
            DeviceWatcher,
        },
        Radios::RadioState,
    },
    core::IInspectable,
    Foundation::{IReference, TypedEventHandler},
    Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
};

const SCAN_FOR: Duration = Duration::from_secs(12);
/// Pairing kinds we answer ourselves: confirm, or show the PIN for the user to match.
const CONFIRM: u32 = DevicePairingKinds::ConfirmOnly.0
    | DevicePairingKinds::DisplayPin.0
    | DevicePairingKinds::ConfirmPinMatch.0;

static RUNNING: AtomicBool = AtomicBool::new(false);
static FOUND: Mutex<Vec<Found>> = Mutex::new(Vec::new());
static PAIRING: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Ids being looked up right now (watchers fire Updated many times per device).
static RESOLVING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ERROR: Mutex<Option<(Instant, String)>> = Mutex::new(None);

#[derive(Serialize, Clone)]
struct Found {
    id: String,
    name: String,
    kind: &'static str,
}

/// Null while room controls are off: Bluetooth discovery and pairing are part of that opt-in.
pub fn state() -> Value {
    if !enabled() {
        return Value::Null;
    }
    snapshot()
}

fn snapshot() -> Value {
    json!({
        "running": RUNNING.load(SeqCst),
        "found": FOUND.lock().unwrap().clone(),
        "pairing": PAIRING.lock().unwrap().clone(),
        "error": ERROR.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(20)).map(|(_, m)| m.clone()),
    })
}

/// Pairing actions; None = not one of ours. `scan` returns None too, so the desktop UI hears about it.
pub fn act(a: &Value) -> Option<Result<(), String>> {
    match a["type"].as_str()? {
        "scan" => {
            if enabled() {
                scan();
            }
            None
        }
        "bt_pair" if !enabled() => Some(Err("Bluetooth pairing is off: turn on Room controls in OpenPotato's Phone remote settings".into())),
        "bt_pair" => Some(match a["id"].as_str() {
            Some(id) => pair(id.to_string()),
            None => Err("missing id".into()),
        }),
        _ => None,
    }
}

fn set_error(msg: String) {
    *ERROR.lock().unwrap() = Some((Instant::now(), msg));
}

// ---------- Discovery ----------

fn scan() {
    if RUNNING.swap(true, SeqCst) {
        return;
    }
    if bt_radio().and_then(|r| r.State().ok()) != Some(RadioState::On) {
        set_error("Bluetooth is off. Turn it on on the Room page.".into());
        RUNNING.store(false, SeqCst);
        return;
    }
    FOUND.lock().unwrap().clear();
    std::thread::spawn(|| {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        match watchers() {
            Ok(ws) => {
                std::thread::sleep(SCAN_FOR);
                for w in &ws {
                    let _ = w.Stop();
                }
            }
            Err(err) => set_error(format!("Bluetooth scan failed ({})", e(err))),
        }
        RUNNING.store(false, SeqCst);
    });
}

fn watchers() -> windows::core::Result<Vec<DeviceWatcher>> {
    let classic = watch(&BluetoothDevice::GetDeviceSelectorFromPairingState(false)?, false)?;
    let le = BluetoothLEDevice::GetDeviceSelectorFromPairingState(false).and_then(|s| watch(&s, true));
    match le {
        Ok(le) => Ok(vec![classic, le]),
        Err(err) => {
            let _ = classic.Stop();
            Err(err)
        }
    }
}

/// Device class, read from the scan itself: unpaired devices can't be opened as BluetoothDevice yet.
const COD_MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const LE_CATEGORY: &str = "System.Devices.Aep.Bluetooth.Le.Appearance.Category";

fn watch(selector: &HSTRING, le: bool) -> windows::core::Result<DeviceWatcher> {
    let props = IIterable::<HSTRING>::from(vec![HSTRING::from(COD_MAJOR), HSTRING::from(LE_CATEGORY)]);
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        selector,
        &props,
        DeviceInformationKind::AssociationEndpoint,
    )?;
    w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
        let info = info.ok()?;
        seen(&info.Id()?, le, info.Properties().ok().and_then(|p| prop_kind(&p, le)));
        Ok(())
    }))?;
    w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, info| {
        let info = info.ok()?;
        seen(&info.Id()?, le, info.Properties().ok().and_then(|p| prop_kind(&p, le)));
        Ok(())
    }))?;
    w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, info| {
        let id = info.ok()?.Id()?.to_string();
        FOUND.lock().unwrap().retain(|d| d.id != id);
        Ok(())
    }))?;
    w.Start()?;
    Ok(w)
}

/// Resolves a device off the watcher's thread. Its name can arrive late, so Updated retries until it has one.
fn seen(id: &HSTRING, le: bool, hint: Option<&'static str>) {
    let id = id.to_string();
    {
        let mut found = FOUND.lock().unwrap();
        if let Some(d) = found.iter_mut().find(|d| d.id == id) {
            // A later update can carry the class the first event lacked.
            if d.kind == "other" {
                if let Some(k) = hint.filter(|k| *k != "other") {
                    d.kind = k;
                }
            }
            return;
        }
    }
    {
        let mut busy = RESOLVING.lock().unwrap();
        if busy.contains(&id) {
            return;
        }
        busy.push(id.clone());
    }
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _ = resolve(&id, le, hint);
        RESOLVING.lock().unwrap().retain(|r| *r != id);
    });
}

fn resolve(id: &str, le: bool, hint: Option<&'static str>) -> windows::core::Result<()> {
    let hid = HSTRING::from(id);
    let name = DeviceInformation::CreateFromIdAsync(&hid)?.join()?.Name()?.to_string();
    if name.is_empty() {
        return Ok(());
    }
    // A device paired over classic Bluetooth also shows up unpaired under its BLE identity; skip it,
    // and list a name once (classic and BLE ids of one device).
    if crate::room::bluetooth().iter().any(|d| d.name == name) {
        return Ok(());
    }
    let kind = hint.filter(|k| *k != "other").or_else(|| kind_of(&hid, le).ok()).unwrap_or("other");
    let mut found = FOUND.lock().unwrap();
    if found.iter().any(|d| d.name == name && d.id != id) {
        return Ok(());
    }
    found.retain(|d| d.id != id);
    found.push(Found { id: id.into(), name, kind });
    Ok(())
}

fn kind_of(id: &HSTRING, le: bool) -> windows::core::Result<&'static str> {
    if le {
        let cat = BluetoothLEDevice::FromIdAsync(id)?.join()?.Appearance()?.Category()?;
        Ok(le_kind(cat))
    } else {
        let major = BluetoothDevice::FromIdAsync(id)?.join()?.ClassOfDevice()?.MajorClass()?;
        Ok(major_kind(major))
    }
}

/// The scan's class property: Cod.Major for classic, the appearance category for BLE.
fn prop_kind(p: &IMapView<HSTRING, IInspectable>, le: bool) -> Option<&'static str> {
    let v = p.Lookup(&HSTRING::from(if le { LE_CATEGORY } else { COD_MAJOR })).ok()?;
    let n = number(&v)?;
    Some(if le { le_kind(n as u16) } else { major_kind(BluetoothMajorClass(n as i32)) })
}

/// A boxed integer of whatever width the property uses.
fn number(v: &IInspectable) -> Option<u32> {
    use windows::core::Interface;
    v.cast::<IReference<u8>>().and_then(|r| r.Value()).map(u32::from)
        .or_else(|_| v.cast::<IReference<u16>>().and_then(|r| r.Value()).map(u32::from))
        .or_else(|_| v.cast::<IReference<u32>>().and_then(|r| r.Value()))
        .or_else(|_| v.cast::<IReference<i32>>().and_then(|r| r.Value()).map(|n| n as u32))
        .ok()
}

/// Classic devices: the class-of-device major class.
fn major_kind(m: BluetoothMajorClass) -> &'static str {
    match m {
        BluetoothMajorClass::AudioVideo => "audio",
        BluetoothMajorClass::Peripheral => "input",
        _ => "other",
    }
}

/// BLE devices: the GAP appearance category (appearance >> 6, as WinRT reports it). HID (gamepads
/// inside it), audio sink and source, wearable audio (headphones) and hearing aids.
fn le_kind(cat: u16) -> &'static str {
    match cat {
        0x0F => "input",
        0x21 | 0x22 | 0x25 | 0x29 => "audio",
        _ => "other",
    }
}

// ---------- Pairing (one background thread per device) ----------

fn pair(id: String) -> Result<(), String> {
    // Only devices this scan found: the id comes from the phone.
    let name = FOUND
        .lock()
        .unwrap()
        .iter()
        .find(|d| d.id == id)
        .map(|d| d.name.clone())
        .ok_or("That device is no longer nearby: scan again")?;
    {
        let mut pairing = PAIRING.lock().unwrap();
        if pairing.contains(&id) {
            return Ok(());
        }
        pairing.push(id.clone());
    }
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let needs_pin = Arc::new(AtomicBool::new(false));
        match pair_device(&HSTRING::from(id.as_str()), needs_pin.clone()) {
            Ok(s) if s == DevicePairingResultStatus::Paired || s == DevicePairingResultStatus::AlreadyPaired => {
                FOUND.lock().unwrap().retain(|d| d.id != id);
            }
            _ if needs_pin.load(SeqCst) => {
                set_error(format!("{name} needs a PIN: pair it in Windows Settings on the PC"))
            }
            Ok(s) => set_error(format!("Pairing {name} failed ({})", s.0)),
            Err(err) => set_error(format!("Pairing {name} failed ({})", e(err))),
        }
        PAIRING.lock().unwrap().retain(|p| *p != id);
    });
    Ok(())
}

fn pair_device(id: &HSTRING, needs_pin: Arc<AtomicBool>) -> windows::core::Result<DevicePairingResultStatus> {
    let custom = DeviceInformation::CreateFromIdAsync(id)?.join()?.Pairing()?.Custom()?;
    let token = custom.PairingRequested(&TypedEventHandler::<
        DeviceInformationCustomPairing,
        DevicePairingRequestedEventArgs,
    >::new(move |_, args| {
        let args = args.ok()?;
        if (args.PairingKind()?.0 & CONFIRM) != 0 {
            args.Accept()?;
        } else {
            needs_pin.store(true, SeqCst);
        }
        Ok(())
    }))?;
    let status = custom.PairAsync(DevicePairingKinds(CONFIRM))?.join()?.Status()?;
    let _ = custom.RemovePairingRequested(token);
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_only_devices_the_scan_found() {
        assert!(pair("BluetoothLE#BluetoothLE00:11:22:33:44:55-66:77:88:99:aa:bb".into()).is_err());
    }

    #[test]
    fn idle_state_has_the_contract_shape() {
        assert_eq!(state(), Value::Null, "off while room controls are off");
        assert_eq!(
            snapshot(),
            json!({ "running": false, "found": [], "pairing": [], "error": null })
        );
    }

    #[test]
    fn device_kinds_map_to_audio_input_or_other() {
        assert_eq!(major_kind(BluetoothMajorClass::AudioVideo), "audio");
        assert_eq!(major_kind(BluetoothMajorClass::Peripheral), "input");
        assert_eq!(major_kind(BluetoothMajorClass::Computer), "other");
        assert_eq!(le_kind(0x03C4 >> 6), "input");
        assert_eq!(le_kind(0x0941 >> 6), "audio");
        assert_eq!(le_kind(0x0080 >> 6), "other");
    }

    /// Live: scans for about 12 s and prints the state (needs Bluetooth on).
    #[test]
    #[ignore]
    fn live_scan() {
        scan();
        std::thread::sleep(SCAN_FOR + Duration::from_secs(3));
        println!("{:#?}", snapshot());
    }
}
