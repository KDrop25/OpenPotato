//! OpenPotato desktop UI (Tauri). Thin shell: all audio state lives in potato-io.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use potato_core::{Graph, Preset, BUSES, STRIPS};
use potato_io::{list_devices, DeviceList, Engine, Heard, NetStat, Shared};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::State;

struct App {
    shared: Arc<Shared>,
    engine: Mutex<Option<Engine>>,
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
    Ok(())
}

/// Start (or restart) the engine with this preset's devices and graph.
#[tauri::command]
fn start(app: State<App>, preset: Preset) -> Cmd<()> {
    *app.shared.graph.lock().map_err(err)? = preset.graph;
    let mut eng = app.engine.lock().map_err(err)?;
    *eng = None; // stop the previous session first
    *eng = Some(Engine::start(app.shared.clone(), &preset).map_err(err)?);
    Ok(())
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
    net: Vec<NetStat>,
    heard: Vec<Heard>,
}

/// Engine state and live VBAN stream stats (the UI polls this a few times a second).
#[tauri::command]
fn status(app: State<App>) -> Cmd<Status> {
    let eng = app.engine.lock().map_err(err)?;
    // Connecting a UDP socket sends nothing; it only picks the outgoing interface.
    let local_ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and(s.local_addr()))
        .ok()
        .map(|a| a.ip().to_string());
    Ok(Status {
        running: eng.is_some(),
        rate: eng.as_ref().map_or(0, Engine::rate),
        local_ip,
        net: eng.as_ref().map_or_else(Vec::new, Engine::net_stats),
        heard: eng.as_ref().map_or_else(Vec::new, Engine::heard),
    })
}

/// Listen on a UDP port for 1.5 s and list the VBAN streams heard (runs off the UI thread).
#[tauri::command(async)]
fn vban_scan(port: u16) -> Cmd<Vec<Heard>> {
    potato_io::scan(port, std::time::Duration::from_millis(1500)).map_err(err)
}

fn main() {
    tauri::Builder::default()
        .manage(App {
            shared: Arc::new(Shared::new(Graph::default())),
            engine: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            devices,
            set_graph,
            start,
            stop,
            meters,
            normalize,
            auto_assign_cables,
            cables,
            status,
            vban_scan
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenPotato");
}
