//! Self-update from GitHub releases (tauri-plugin-updater; endpoint and key in tauri.conf.json).
//! The UI calls `check_update`, then `install_update`, and polls `update_progress` meanwhile.
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_updater::UpdaterExt;

/// Bytes downloaded / expected (0 = unknown) for the update in progress.
#[derive(Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

#[derive(Serialize, Default)]
pub struct Check {
    current: String,
    available: bool,
    version: Option<String>,
    notes: Option<String>,
    date: Option<String>,
    /// Why the check failed (offline, no release yet...). `available` is false then.
    error: Option<String>,
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Check {
    let mut c = Check {
        current: app.package_info().version.to_string(),
        ..Default::default()
    };
    match async { app.updater()?.check().await }.await {
        Ok(Some(u)) => {
            c.available = true;
            c.version = Some(u.version);
            c.notes = u.body;
            c.date = u.date.map(|d| d.date().to_string());
        }
        Ok(None) => {}
        Err(e) => c.error = Some(e.to_string()),
    }
    c
}

/// Download, verify (the plugin checks the signature), stop audio, run the installer, restart.
#[tauri::command]
pub async fn install_update(app: AppHandle, progress: State<'_, Progress>) -> Result<(), String> {
    let e = |e: tauri_plugin_updater::Error| e.to_string();
    let u = app
        .updater()
        .map_err(e)?
        .check()
        .await
        .map_err(e)?
        .ok_or("No update available")?;
    progress.done.store(0, Relaxed);
    progress.total.store(0, Relaxed);
    let bytes = u
        .download(
            |n, total| {
                progress.done.fetch_add(n as u64, Relaxed);
                progress.total.store(total.unwrap_or(0), Relaxed);
            },
            || {},
        )
        .await
        .map_err(e)?;
    // Release the audio devices before the installer replaces the exe.
    if let Ok(mut eng) = app.state::<crate::App>().engine.lock() {
        *eng = None;
    }
    u.install(bytes).map_err(e)?; // on Windows this launches the installer and exits
    app.restart()
}

#[tauri::command]
pub fn update_progress(progress: State<Progress>) -> (u64, u64) {
    (progress.done.load(Relaxed), progress.total.load(Relaxed))
}

#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}
