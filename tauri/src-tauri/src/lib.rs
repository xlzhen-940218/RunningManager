mod gpu;
mod model;
mod monitor;
mod platform;
mod settings;
mod state;
mod window;

use std::io::Cursor;

use base64::Engine;
use tauri::{Manager, State};

use model::Snapshot;
use settings::Settings;
use state::AppState;

#[tauri::command]
async fn get_snapshot(state: State<'_, AppState>) -> Result<Snapshot, String> {
    let gpu = state
        .gpu
        .lock()
        .map(|sample| sample.clone())
        .unwrap_or_default();
    let mut monitor = state
        .monitor
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    Ok(monitor.snapshot(&gpu))
}


#[tauri::command]
async fn kill_process(state: State<'_, AppState>, pid: u32) -> Result<(), String> {
    if pid <= 1 {
        return Err("this system process cannot be terminated".to_string());
    }

    let mut monitor = state
        .monitor
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    monitor.kill(pid)
}

#[tauri::command]
fn bring_to_front(pid: u32) -> Result<(), String> {
    platform::bring_to_front(pid)
}

#[tauri::command]
fn open_file_location(path: String) -> Result<(), String> {
    platform::open_file_location(&path)
}

#[tauri::command]
async fn get_process_icon(state: State<'_, AppState>, path: String) -> Result<Option<String>, String> {
    if path.is_empty() {
        return Ok(None);
    }

    if let Some(cached) = state
        .icons
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&path)
        .cloned()
    {
        return Ok(cached);
    }

    // Decoded outside the lock: extraction talks to the shell and can be slow.
    let icon = platform::extract_icon(&path).and_then(|rgba| encode_png(&rgba));
    let url = icon.map(|png| {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        )
    });

    state
        .icons
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path, url.clone());
    Ok(url)
}


#[tauri::command]
fn get_settings() -> Settings {
    settings::load()
}

#[tauri::command]
fn save_settings(settings: Settings) -> Result<(), String> {
    settings::save(&settings)
}

fn encode_png(rgba: &[u8]) -> Option<Vec<u8>> {
    const SIZE: u32 = 32;
    if rgba.len() != (SIZE * SIZE * 4) as usize {
        return None;
    }

    let output = Vec::new();
    let mut cursor = Cursor::new(output);
    {
        let mut encoder = png::Encoder::new(&mut cursor, SIZE, SIZE);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(cursor.into_inner())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    platform::enable_debug_privilege();

    tauri::Builder::default()
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            kill_process,
            bring_to_front,
            open_file_location,
            get_process_icon,
            get_settings,
            save_settings
        ])
        .setup(|app| {
            // The window is created hidden (see tauri.conf.json) so it can be
            // moved onto the secondary display and marked as always on top
            // before it becomes visible on the primary display first.
            if let Some(main_window) = app.get_webview_window("main") {
                window::apply_startup_placement(&main_window);
                let _ = main_window.show();
                let _ = main_window.set_focus();
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running RunningManager");
}


