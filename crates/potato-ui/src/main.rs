//! OpenPotato desktop UI (Tauri). Thin shell: all audio state lives in potato-io.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use potato_core::{Graph, Preset, BUSES, STRIPS};
use potato_io::{list_devices, DeviceList, Engine, Heard, NetStat, Shared};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::State;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[cfg(windows)]
mod cables;
#[cfg(windows)]
mod quit;
#[cfg(windows)]
#[allow(non_snake_case)] // COM method names
mod defaults;
mod discover;
#[cfg(windows)]
mod driver;
#[cfg(windows)]
mod firewall;
#[cfg(windows)]
mod media;
mod pcs;
mod remote;
#[cfg(windows)]
mod pair;
#[cfg(windows)]
mod room;
mod update;
#[cfg(windows)]
#[allow(non_snake_case)] // COM method names
mod winaudio;

#[derive(Clone, Copy)]
struct Geometry {
    width: f64,
    height: f64,
    x: f64,
    y: f64,
    maximized: bool,
}

struct App {
    shared: Arc<Shared>,
    engine: Mutex<Option<Engine>>,
    /// Last session from the UI, so tray audio controls work without a WebView.
    session: Mutex<Option<Preset>>,
    geometry: Mutex<Option<Geometry>>,
    start_minimized: std::sync::atomic::AtomicBool,
    /// Phone remote or global hotkeys still need their frontend event handler.
    background_ui: std::sync::atomic::AtomicBool,
    /// Hotkey and remote events for the UI, which polls them.
    events: Arc<remote::Events>,
    /// Mixer state the UI publishes for the phone remote.
    published: Arc<Mutex<Value>>,
    remote: Mutex<Option<remote::Remote>>,
    /// Registered global shortcut id -> the accelerator string the UI asked for.
    hotkeys: Arc<Mutex<HashMap<u32, String>>>,
    /// Whether this PC answers other OpenPotato PCs' discovery scans.
    discoverable: Arc<std::sync::atomic::AtomicBool>,
    /// The close button keeps audio running in the tray instead of quitting.
    close_to_tray: Arc<std::sync::atomic::AtomicBool>,
}

/// Close button: keep running in the tray (default) or quit.
#[tauri::command]
fn set_close_to_tray(app: State<App>, on: bool) {
    app.close_to_tray
        .store(on, std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
fn set_background_ui(app: State<App>, on: bool) {
    app.background_ui
        .store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The window's minimum width: Easy mode fits a narrow window, the Advanced mixer needs more. A
/// window already narrower than that grows to fit.
#[tauri::command]
fn set_min_width(app: tauri::AppHandle, width: f64) {
    use tauri::{LogicalSize, Manager};
    let Some(w) = app.get_webview_window("main") else { return };
    let scale = w.scale_factor().unwrap_or(1.0);
    let _ = w.set_min_size(Some(LogicalSize::new(width, 520.0)));
    if let Ok(size) = w.inner_size() {
        let (cur_w, cur_h) = (size.width as f64 / scale, size.height as f64 / scale);
        if cur_w < width && !w.is_maximized().unwrap_or(false) {
            let _ = w.set_size(LogicalSize::new(width, cur_h));
        }
    }
}

fn show_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let mut builder =
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
            .title("OpenPotato")
            .inner_size(1180.0, 800.0)
            .min_inner_size(640.0, 520.0);
    if let Some(g) = *app.state::<App>().geometry.lock().unwrap() {
        builder = builder.inner_size(g.width, g.height).position(g.x, g.y);
    }
    if let Ok(w) = builder.build() {
        if app
            .state::<App>()
            .geometry
            .lock()
            .unwrap()
            .is_some_and(|g| g.maximized)
        {
            let _ = w.maximize();
        }
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// The first minimized launch initialises audio in the frontend, then closes it to the tray.
#[tauri::command]
fn ui_ready(app: tauri::AppHandle, state: State<App>) {
    use std::sync::atomic::Ordering;
    use tauri::Manager;
    if state.start_minimized.swap(false, Ordering::Relaxed)
        && state.close_to_tray.load(Ordering::Relaxed)
    {
        if let Some(w) = app.get_webview_window("main") {
            if state.background_ui.load(Ordering::Relaxed) {
                let _ = w.hide();
            } else {
                let _ = w.destroy();
            }
        }
    }
}

fn tray_audio(app: &tauri::AppHandle, restart: bool) {
    use tauri::Manager;
    let state = app.state::<App>();
    let running = state.engine.lock().map(|e| e.is_some()).unwrap_or(false);
    if running && !restart {
        let _ = stop(state.clone());
    } else if running || !restart {
        let preset = state.session.lock().ok().and_then(|p| p.clone());
        if let Some(preset) = preset {
            let _ = start(state.clone(), preset);
        }
    }
    let running = state.engine.lock().map(|e| e.is_some()).unwrap_or(false);
    if let Ok(mut published) = state.published.lock() {
        published["running"] = json!(running);
    };
}

/// Tray icon: click shows the window; the menu turns audio on/off, restarts it, or quits.
/// With a UI, audio actions go through it as before; without one, Rust handles them directly.
fn tray(app: &tauri::App, events: Arc<remote::Events>) -> tauri::Result<()> {
    use tauri::Manager;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("show", "Show OpenPotato")?,
            &PredefinedMenuItem::separator(app)?,
            &item("toggle", "Turn audio on / off")?,
            &item("restart", "Restart audio engine")?,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", "Quit OpenPotato")?,
        ],
    )?;
    let mut tb = TrayIconBuilder::with_id("main")
        .tooltip("OpenPotato")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, ev| match ev.id().as_ref() {
            "show" => show_main(app),
            "quit" => app.exit(0),
            action @ ("toggle" | "restart") => {
                if app.get_webview_window("main").is_some() {
                    events.push(json!({ "kind": "tray", "action": action }));
                } else {
                    tray_audio(app, action == "restart");
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|t, ev| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                show_main(t.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tb = tb.icon(icon.clone());
    }
    tb.build(app)?;
    Ok(())
}

type Cmd<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
fn devices() -> Cmd<DeviceList> {
    list_devices().map_err(err)
}

/// Live graph update (gains, mutes, routes). Takes effect on the next mixed block.
#[tauri::command]
fn set_graph(app: State<App>, graph: Graph) -> Cmd<()> {
    *app.shared.graph.lock().map_err(err)? = graph;
    if let Some(preset) = app.session.lock().map_err(err)?.as_mut() {
        preset.graph = graph;
    }
    Ok(())
}

/// Keep a backend copy so audio can be controlled while no WebView exists.
#[tauri::command]
fn sync_session(app: State<App>, preset: Preset) {
    *app.session.lock().unwrap() = Some(preset);
}

/// Start (or restart) the engine with this preset's devices and graph. Devices are looked up
/// afresh, so a restart also picks up ones plugged in since. Returns what was skipped.
#[tauri::command]
fn start(app: State<App>, preset: Preset) -> Cmd<Vec<String>> {
    *app.session.lock().map_err(err)? = Some(preset.clone());
    *app.shared.graph.lock().map_err(err)? = preset.graph;
    let mut eng = app.engine.lock().map_err(err)?;
    *eng = None; // stop the previous session first
    let e = Engine::start(app.shared.clone(), &preset).map_err(err)?;
    let warnings = e.warnings().to_vec();
    *eng = Some(e);
    Ok(warnings)
}

/// Assign unused virtual cables to empty virtual strips and buses. Returns [preset, filled].
#[tauri::command]
fn auto_assign_cables(mut preset: Preset) -> Cmd<(Preset, usize)> {
    let cables = potato_io::find_cables(&list_devices().map_err(err)?);
    let filled = potato_io::auto_assign(&mut preset, &cables);
    Ok((preset, filled))
}

/// Installed virtual cables (shown in first-run setup).
#[tauri::command]
fn cables() -> Cmd<Vec<potato_io::Cable>> {
    Ok(potato_io::find_cables(&list_devices().map_err(err)?))
}

/// Fill in defaults for a partial or older preset (serde defaults are the single source).
#[tauri::command]
fn normalize(preset: Preset) -> Preset {
    preset
}

/// Read a VoiceMeeter "Save Settings" XML into a preset, matching its devices to this PC's.
/// Returns [preset, notes on what was not carried over].
#[tauri::command]
fn import_voicemeeter(xml: String) -> Cmd<(Preset, Vec<String>)> {
    let d = list_devices().map_err(err)?;
    potato_core::voicemeeter::import(&xml, &d.inputs, &d.outputs)
}

#[derive(Serialize)]
struct VmFile {
    path: String,
    /// Seconds since 1970 of the last change (newest first in the list).
    modified: u64,
    xml: String,
}

/// VoiceMeeter settings files on this PC: VoiceMeeter's own autosaves in %APPDATA% and any
/// "Save Settings" export in Documents\Voicemeeter or on the Desktop.
#[tauri::command(async)]
fn voicemeeter_files() -> Vec<VmFile> {
    use std::path::PathBuf;
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let home = env("USERPROFILE");
    let dirs: Vec<PathBuf> = [
        env("APPDATA"),
        home.as_ref()
            .map(|h| h.join("Documents").join("Voicemeeter")),
        home.as_ref().map(|h| h.join("Desktop")),
        env("OneDrive").map(|o| o.join("Desktop")),
        env("OneDrive").map(|o| o.join("Documents").join("Voicemeeter")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut out: Vec<VmFile> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("xml"))
        })
        .filter(|e| e.metadata().is_ok_and(|m| m.len() < 4 << 20))
        .filter_map(|e| {
            let xml = std::fs::read_to_string(e.path()).ok()?;
            xml.contains("<VBAudioVoicemeeterSettings").then(|| VmFile {
                path: e.path().display().to_string(),
                modified: e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
                xml,
            })
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.modified));
    out.dedup_by(|a, b| a.path.eq_ignore_ascii_case(&b.path));
    out
}

/// Whether VoiceMeeter (any edition) is running; it holds devices OpenPotato needs.
#[tauri::command(async)]
fn voicemeeter_running() -> bool {
    let mut cmd = std::process::Command::new("tasklist");
    cmd.args(["/FO", "CSV", "/NH"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
    }
    cmd.output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.to_lowercase().starts_with("\"voicemeeter"))
        })
        .unwrap_or(false)
}

/// Save `text` where the user picks. Async so the dialog does not block the UI thread.
/// Returns the path, or None if the user cancelled.
#[tauri::command]
async fn save_file(app: tauri::AppHandle, name: String, text: String) -> Cmd<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(&name)
        .add_filter("OpenPotato config", &["json"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(err)?;
    std::fs::write(&path, text).map_err(err)?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
fn stop(app: State<App>) -> Cmd<()> {
    *app.engine.lock().map_err(err)? = None;
    Ok(())
}

#[derive(Serialize)]
struct Meters {
    strips: [f32; STRIPS],
    buses: [f32; BUSES],
}

#[tauri::command]
fn meters(app: State<App>) -> Meters {
    let (strips, buses) = app.shared.take_peaks();
    Meters { strips, buses }
}

#[derive(Serialize)]
struct Status {
    running: bool,
    rate: u32,
    /// This PC's LAN address, for other machines to send streams to.
    local_ip: Option<String>,
    /// This PC's name, used to name outgoing streams.
    host_name: String,
    net: Vec<NetStat>,
    heard: Vec<Heard>,
    /// Inputs that automatic listeners gave to new streams; the UI saves them in the preset.
    claims: Vec<potato_io::Claim>,
}

/// Engine state and live VBAN stream stats (the UI polls this a few times a second).
#[tauri::command]
fn status(app: State<App>) -> Cmd<Status> {
    let eng = app.engine.lock().map_err(err)?;
    let local_ip = remote::local_ip();
    Ok(Status {
        running: eng.is_some(),
        rate: eng.as_ref().map_or(0, Engine::rate),
        local_ip,
        host_name: discover::host_name(),
        net: eng.as_ref().map_or_else(Vec::new, Engine::net_stats),
        heard: eng.as_ref().map_or_else(Vec::new, Engine::heard),
        claims: eng.as_ref().map_or_else(Vec::new, Engine::claims),
    })
}

/// Listen on a UDP port for 1.5 s and list the VBAN streams heard (runs off the UI thread).
/// `bind`: adapter address to listen on ("" or absent = all).
#[tauri::command(async)]
fn vban_scan(port: u16, bind: Option<String>) -> Cmd<Vec<Heard>> {
    let ip = potato_io::bind_addr(bind.as_deref().unwrap_or("")).map_err(err)?;
    potato_io::scan(ip, port, std::time::Duration::from_millis(1500)).map_err(err)
}

/// This PC's IPv4 network adapters, for the adapter picker.
#[tauri::command]
fn adapters() -> Vec<discover::Adapter> {
    discover::adapters()
}

/// Other OpenPotato PCs on the network (1 s broadcast scan, on `bind`'s adapter if given).
#[tauri::command(async)]
fn peers(bind: Option<String>) -> Cmd<Vec<discover::Peer>> {
    let ip = potato_io::bind_addr(bind.as_deref().unwrap_or("")).map_err(err)?;
    discover::scan(ip, std::time::Duration::from_secs(1)).map_err(err)
}

#[tauri::command]
fn set_discoverable(app: State<App>, on: bool) {
    app.discoverable
        .store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Firewall: is OpenPotato allowed to receive, and is the current network marked Public?
#[cfg(windows)]
#[tauri::command(async)]
fn firewall_status() -> firewall::Status {
    firewall::status()
}

/// One click: a single Windows admin prompt adds the allow rule (and clears old block rules).
#[cfg(windows)]
#[tauri::command(async)]
fn allow_firewall(public: Option<bool>) -> Cmd<firewall::Status> {
    firewall::allow(public.unwrap_or(false))
}

// --- Per-app audio and media controls (Windows; empty elsewhere) ---

#[cfg(windows)]
use winaudio::AppAudio;
#[cfg(not(windows))]
type AppAudio = Value;

#[tauri::command(async)]
fn apps() -> Cmd<Vec<AppAudio>> {
    #[cfg(windows)]
    return winaudio::apps();
    #[cfg(not(windows))]
    Ok(Vec::new())
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_app_volume(pid: u32, volume: f32) -> Cmd<()> {
    winaudio::set_volume(pid, volume)
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_app_mute(pid: u32, muted: bool) -> Cmd<()> {
    winaudio::set_mute(pid, muted)
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_app_device(pid: u32, device: Option<String>) -> Cmd<()> {
    winaudio::set_device(pid, device.as_deref())
}

#[cfg(windows)]
#[tauri::command(async)]
fn media() -> Cmd<Vec<media::MediaItem>> {
    media::list()
}

#[cfg(windows)]
#[tauri::command(async)]
fn media_cmd(id: Option<String>, cmd: String) -> Cmd<()> {
    media::command(id.as_deref(), &cmd)
}

/// Room controls for the phone remote (opt-in): settings from the UI.
#[cfg(windows)]
#[tauri::command]
fn room_config(cfg: room::Config) {
    room::configure(cfg)
}

#[cfg(windows)]
#[tauri::command(async)]
fn room_monitors() -> Vec<room::Monitor> {
    room::monitors()
}

#[cfg(not(windows))]
#[tauri::command]
fn unsupported() -> Cmd<()> {
    Err("not supported on this system yet".into())
}

// --- OpenPotato cables and Windows default devices (Windows) ---

/// Create a cable named after `name` (one Windows admin prompt).
#[cfg(windows)]
#[tauri::command(async)]
fn create_cable(name: String) -> Cmd<cables::Cable> {
    cables::create(&[name])?
        .pop()
        .ok_or_else(|| "no cable was created".into())
}

/// Create several cables with one admin prompt.
#[cfg(windows)]
#[tauri::command(async)]
fn create_cables(names: Vec<String>) -> Cmd<Vec<cables::Cable>> {
    cables::create(&names)
}

/// Rename an OpenPotato cable's Windows device (one admin prompt). Returns its new endpoints.
#[cfg(windows)]
#[tauri::command(async)]
fn rename_cable(instance: String, name: String) -> Cmd<cables::Cable> {
    cables::rename(&instance, &name)
}

#[cfg(windows)]
#[tauri::command(async)]
fn remove_cable(instance: String) -> Cmd<()> {
    cables::remove(&[instance])
}

/// Whether the cable driver is installed and whether Windows can load it (no admin).
#[cfg(windows)]
#[tauri::command(async)]
fn driver_status(app: tauri::AppHandle) -> driver::Status {
    driver::status(&resources(&app))
}

/// Install the shipped cable driver (one admin prompt, then Windows' own driver prompt).
#[cfg(windows)]
#[tauri::command(async)]
fn install_driver(app: tauri::AppHandle) -> Cmd<()> {
    let inf = driver::bundled(&resources(&app))
        .ok_or("the cable driver files are missing; reinstall OpenPotato")?;
    cables::install_driver(&inf, &[]).map(drop)
}

/// Bundled resources (the `driver` folder), in dev builds too.
#[cfg(windows)]
fn resources(app: &tauri::AppHandle) -> std::path::PathBuf {
    use tauri::Manager;
    app.path()
        .resource_dir()
        .unwrap_or_else(|_| driver::exe_dir())
}

#[cfg(windows)]
#[tauri::command(async)]
fn list_op_cables() -> Vec<cables::Cable> {
    cables::list()
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_default_playback(device: String) -> Cmd<()> {
    defaults::set_default(defaults::PLAYBACK, &device)
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_default_recording(device: String) -> Cmd<()> {
    defaults::set_default(defaults::RECORDING, &device)
}

#[cfg(windows)]
#[tauri::command(async)]
fn restore_default_playback() -> Cmd<()> {
    defaults::restore(defaults::PLAYBACK)
}

#[cfg(windows)]
#[tauri::command(async)]
fn restore_default_recording() -> Cmd<()> {
    defaults::restore(defaults::RECORDING)
}

#[cfg(windows)]
#[tauri::command(async)]
fn default_status() -> defaults::Status {
    defaults::status()
}

/// Start OpenPotato when the user signs in (HKCU Run key; no admin).
#[cfg(windows)]
mod autostart {
    use std::{os::windows::process::CommandExt, process::Command};
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NO_WINDOW: u32 = 0x0800_0000;
    fn reg(args: &[&str]) -> bool {
        Command::new("reg")
            .args(args)
            .creation_flags(NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    pub fn get() -> bool {
        reg(&["query", KEY, "/v", "OpenPotato"])
    }
    pub fn set(on: bool) -> Result<(), String> {
        let ok = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" --minimized", exe.display()); // start in the tray
            reg(&[
                "add",
                KEY,
                "/v",
                "OpenPotato",
                "/t",
                "REG_SZ",
                "/d",
                &cmd,
                "/f",
            ])
        } else {
            !get() || reg(&["delete", KEY, "/v", "OpenPotato", "/f"])
        };
        ok.then_some(())
            .ok_or_else(|| "could not change the sign-in setting".into())
    }
}

#[cfg(windows)]
#[tauri::command(async)]
fn get_autostart() -> bool {
    autostart::get()
}

#[cfg(windows)]
#[tauri::command(async)]
fn set_autostart(on: bool) -> Cmd<()> {
    autostart::set(on)
}

// --- Global keyboard shortcuts ---

#[derive(Serialize)]
struct HotkeyResult {
    failed: Vec<Value>,
}

/// Replace all global shortcuts with `accels` (empty = shortcuts off).
#[tauri::command]
fn set_hotkeys(app: tauri::AppHandle, state: State<App>, accels: Vec<String>) -> Cmd<HotkeyResult> {
    let gs = app.global_shortcut();
    gs.unregister_all().map_err(err)?;
    let mut map = state.hotkeys.lock().map_err(err)?;
    map.clear();
    let mut failed = Vec::new();
    for accel in accels {
        let res = accel
            .parse::<Shortcut>()
            .map_err(err)
            .and_then(|sc| gs.register(sc).map(|_| sc).map_err(err));
        match res {
            Ok(sc) => {
                map.insert(sc.id(), accel);
            }
            Err(e) => failed.push(json!({ "accel": accel, "error": e })),
        }
    }
    Ok(HotkeyResult { failed })
}

#[tauri::command]
fn poll_events(app: State<App>) -> Vec<Value> {
    app.events.drain()
}

// --- Phone remote ---

#[derive(Serialize)]
#[derive(Default)]
struct RemoteStatus {
    running: bool,
    url: String,
    pair_url: String,
    key: String,
    qr_svg: String,
    clients: usize,
}

fn remote_status_of(r: &Option<remote::Remote>) -> RemoteStatus {
    match r {
        Some(r) => RemoteStatus {
            running: true,
            url: r.url.clone(),
            pair_url: r.pair_url.clone(),
            key: r.key.clone(),
            qr_svg: r.qr_svg.clone(),
            clients: r.clients(),
        },
        None => RemoteStatus::default(),
    }
}

#[tauri::command]
fn remote_start(
    app: State<App>,
    port: u16,
    bind: Option<String>,
    token: Option<String>,
    key: Option<String>,
) -> Cmd<RemoteStatus> {
    let ip = potato_io::bind_addr(bind.as_deref().unwrap_or("")).map_err(err)?;
    let mut r = app.remote.lock().map_err(err)?;
    *r = None; // free the old port first (a restart may reuse it)
    *r = Some(remote::start(
        ip,
        port,
        app.published.clone(),
        app.events.clone(),
        token.as_deref(),
        key.as_deref(),
        Some(remote::RELAY_HOST),
    )?);
    Ok(remote_status_of(&r))
}

#[tauri::command]
fn remote_stop(app: State<App>) -> Cmd<()> {
    *app.remote.lock().map_err(err)? = None;
    Ok(())
}

#[tauri::command]
fn remote_status(app: State<App>) -> Cmd<RemoteStatus> {
    Ok(remote_status_of(&*app.remote.lock().map_err(err)?))
}

#[tauri::command]
fn publish_state(app: State<App>, state: Value) -> Cmd<()> {
    *app.published.lock().map_err(err)? = state;
    Ok(())
}

fn main() {
    // Helper modes (no window): cable work runs elevated; the uninstaller restores defaults.
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            Some("--cable") => std::process::exit(cables::cli(&args[1..])),
            Some("--restore-defaults") => std::process::exit(defaults::restore_all()),
            Some("--defaults") => std::process::exit(defaults::report()),
            Some("--cables") => {
                // Read-only: OpenPotato cables and every endpoint with its device node.
                cables::report();
                std::process::exit(0);
            }
            Some("--apps") => {
                // Read-only: each app with sound and the device Windows sends it to.
                for a in winaudio::apps().unwrap_or_default() {
                    println!(
                        "{} ({}): {}",
                        a.name,
                        a.exe,
                        a.device.as_deref().unwrap_or("Windows default")
                    );
                }
                std::process::exit(0)
            }
            Some("--quit") => std::process::exit(quit::cli(&args[1..])),
            Some("--install-system") => std::process::exit(cables::install_system()),
            Some("--uninstall-system") => std::process::exit(cables::uninstall_system()),
            _ => {}
        }
    }
    let events = Arc::new(remote::Events::default());
    let hotkeys: Arc<Mutex<HashMap<u32, String>>> = Arc::default();
    let discoverable = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // Another OpenPotato instance may already hold the port; discovery is optional.
    let _ = discover::respond([0, 0, 0, 0].into(), discover::PORT, discoverable.clone());
    let shortcut_plugin = {
        let (events, hotkeys) = (events.clone(), hotkeys.clone());
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(move |_app, sc, ev| {
                if ev.state == ShortcutState::Pressed {
                    if let Some(accel) = hotkeys.lock().unwrap().get(&sc.id()) {
                        events.push(json!({ "kind": "hotkey", "accel": accel }));
                    }
                }
            })
            .build()
    };
    let close_to_tray = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let minimized = std::env::args().any(|a| a == "--minimized");
    let tray_events = events.clone();
    let tray_close = close_to_tray.clone();
    let app = tauri::Builder::default()
        // Opening OpenPotato again (Start menu, autostart) shows the running one.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app)
        }))
        .plugin(shortcut_plugin)
        .setup(move |app| {
            #[cfg(windows)]
            quit::watch(app.handle().clone());
            let has_tray = tray(app, tray_events)
                .inspect_err(|e| eprintln!("no tray icon: {e}"))
                .is_ok();
            if !has_tray {
                // Without a tray icon a closed window could never come back.
                tray_close.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            if !minimized || !has_tray {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, ev| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                use tauri::Manager;
                let state = w.app_handle().state::<App>();
                if state.close_to_tray.load(std::sync::atomic::Ordering::Relaxed)
                    && state.background_ui.load(std::sync::atomic::Ordering::Relaxed)
                {
                    api.prevent_close();
                    let _ = w.hide();
                    return;
                }
                if let (Ok(size), Ok(pos), Ok(scale)) =
                    (w.inner_size(), w.outer_position(), w.scale_factor())
                {
                    let size = size.to_logical::<f64>(scale);
                    let pos = pos.to_logical::<f64>(scale);
                    *w.app_handle().state::<App>().geometry.lock().unwrap() = Some(Geometry {
                        width: size.width,
                        height: size.height,
                        x: pos.x,
                        y: pos.y,
                        maximized: w.is_maximized().unwrap_or(false),
                    });
                }
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Progress::default())
        .manage(App {
            shared: Arc::new(Shared::new(Graph::default())),
            engine: Mutex::new(None),
            session: Mutex::new(None),
            geometry: Mutex::new(None),
            start_minimized: std::sync::atomic::AtomicBool::new(minimized),
            background_ui: std::sync::atomic::AtomicBool::new(false),
            events,
            published: Arc::new(Mutex::new(Value::Null)),
            remote: Mutex::new(None),
            hotkeys,
            discoverable,
            close_to_tray,
        })
        .invoke_handler(tauri::generate_handler![
            devices,
            set_graph,
            sync_session,
            start,
            stop,
            ui_ready,
            meters,
            normalize,
            import_voicemeeter,
            voicemeeter_files,
            voicemeeter_running,
            save_file,
            auto_assign_cables,
            cables,
            status,
            vban_scan,
            apps,
            set_hotkeys,
            poll_events,
            remote_start,
            remote_stop,
            remote_status,
            publish_state,
            pcs::pc_call,
            adapters,
            peers,
            set_discoverable,
            set_close_to_tray,
            set_background_ui,
            set_min_width,
            update::app_version,
            update::check_update,
            update::install_update,
            update::update_progress,
            #[cfg(windows)]
            room_config,
            #[cfg(windows)]
            room_monitors,
            #[cfg(windows)]
            create_cable,
            #[cfg(windows)]
            remove_cable,
            #[cfg(windows)]
            rename_cable,
            #[cfg(windows)]
            create_cables,
            #[cfg(windows)]
            list_op_cables,
            #[cfg(windows)]
            driver_status,
            #[cfg(windows)]
            install_driver,
            #[cfg(windows)]
            set_default_playback,
            #[cfg(windows)]
            set_default_recording,
            #[cfg(windows)]
            restore_default_playback,
            #[cfg(windows)]
            restore_default_recording,
            #[cfg(windows)]
            default_status,
            #[cfg(windows)]
            get_autostart,
            #[cfg(windows)]
            set_autostart,
            #[cfg(windows)]
            firewall_status,
            #[cfg(windows)]
            allow_firewall,
            #[cfg(windows)]
            set_app_volume,
            #[cfg(windows)]
            set_app_mute,
            #[cfg(windows)]
            set_app_device,
            #[cfg(windows)]
            media,
            #[cfg(windows)]
            media_cmd,
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenPotato");
    app.run(|app, ev| {
        if let tauri::RunEvent::ExitRequested { api, code, .. } = ev {
            use std::sync::atomic::Ordering;
            use tauri::Manager;
            if code.is_none() && app.state::<App>().close_to_tray.load(Ordering::Relaxed) {
                api.prevent_exit();
            }
        }
    });
}
