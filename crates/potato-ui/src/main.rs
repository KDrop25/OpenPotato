//! OpenPotato desktop UI (Tauri). Thin shell: all audio state lives in potato-io.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use potato_core::{Graph, Preset, BUSES, STRIPS};
use potato_io::{list_devices, DeviceList, Engine, Shared};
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
            auto_assign_cables
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenPotato");
}
