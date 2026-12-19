//! Linux implementation: EWMH window handling through X11 (pure Rust, no libX11
//! build dependency) plus command line fallbacks.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use super::WindowInfo;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt, EventMask, InputFocus, MapState,
    Window, CURRENT_TIME,
};
use x11rb::rust_connection::RustConnection;

fn atom(conn: &RustConnection, name: &[u8]) -> Option<u32> {
    let value = conn
        .intern_atom(false, name)
        .ok()?
        .reply()
        .ok()
        .map(|reply| reply.atom)?;
    (value != 0).then_some(value)
}

fn client_list(conn: &RustConnection, root: Window) -> Vec<Window> {
    let property = atom(conn, b"_NET_CLIENT_LIST")
        .or_else(|| atom(conn, b"_NET_CLIENT_LIST_STACKING"))?;

    conn.get_property(false, root, property, AtomEnum::WINDOW, 0, u32::MAX)
        .ok()?
        .reply()
        .ok()?
        .value32()
        .unwrap_or_default()
}

fn window_pid(conn: &RustConnection, window: Window) -> Option<u32> {
    let property = atom(conn, b"_NET_WM_PID")?;
    conn.get_property(false, window, property, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?
        .value32()
        .and_then(|values| values.first().copied())
        .filter(|pid| *pid > 0)
}

/// Panel, desktop, tooltip and notification windows are not app windows.
fn is_skippable(conn: &RustConnection, window: Window) -> bool {
    let Ok(Some(values)) = atom(conn, b"_NET_WM_WINDOW_TYPE").map(|property| {
        conn.get_property(false, window, property, AtomEnum::ATOM, 0, 8)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32())
    }) else {
        return false;
    };

    for name in [
        b"_NET_WM_WINDOW_TYPE_DOCK".as_slice(),
        b"_NET_WM_WINDOW_TYPE_DESKTOP".as_slice(),
        b"_NET_WM_WINDOW_TYPE_TOOLTIP".as_slice(),
        b"_NET_WM_WINDOW_TYPE_NOTIFICATION".as_slice(),
    ] {
        if let Some(skip) = atom(conn, name) {
            if values.contains(&skip) {
                return true;
            }
        }
    }
    false
}

fn is_viewable(conn: &RustConnection, window: Window) -> bool {
    conn.get_window_attributes(window)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|attributes| attributes.map_state == MapState::VIEWABLE)
        .unwrap_or(false)
}

pub fn scan_windows() -> WindowInfo {
    let mut info = WindowInfo::default();

    // Wayland-only sessions cannot be handled here; the UI then simply has no
    // window to bring to front, matching the old build's behaviour without X11.
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return info;
    };
    let root = conn.setup().roots[screen].root;

    for window in client_list(&conn, root) {
        if is_skippable(&conn, window) {
            continue;
        }
        if !is_viewable(&conn, window) {
            continue;
        }
        if let Some(pid) = window_pid(&conn, window) {
            info.visible_pids.insert(pid);
        }
    }

    info
}

fn find_window_for_pid(conn: &RustConnection, root: Window, pid: u32) -> Option<Window> {
    let mut fallback = None;

    for window in client_list(conn, root) {
        if is_skippable(conn, window) {
            continue;
        }
        if window_pid(conn, window) != Some(pid) {
            continue;
        }
        if is_viewable(conn, window) {
            return Some(window);
        }
        // Minimised windows stay usable so the window manager can restore them.
        fallback = fallback.or(Some(window));
    }

    fallback
}

pub fn bring_to_front(pid: u32) -> Result<(), String> {
    if let Ok((conn, screen)) = x11rb::connect(None) {
        let root = conn.setup().roots[screen].root;
        if let Some(window) = find_window_for_pid(&conn, root, pid) {
            if let (Some(active), Ok(attributes)) =
                (atom(&conn, b"_NET_ACTIVE_WINDOW"), conn.get_window_attributes(window))
            {
                let attributes = attributes.ok();
                let mapped = attributes
                    .map(|value| value.map_state == MapState::VIEWABLE)
                    .unwrap_or(false);

                if !mapped {
                    let _ = conn.map_window(window);
                }

                let mut event = ClientMessageEvent::new(
                    32,
                    window,
                    active,
                    ClientMessageData::from([2u32, CURRENT_TIME, 0, 0, 0]),
                );
                event.response_type |= 0x80; // do not deliver to the window itself

                let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
                let sent = conn
                    .send_event(false, root, mask, event)
                    .and_then(|cookie| cookie.request_check());

                let _ = conn.set_input_focus(InputFocus::POINTER_ROOT, window, CURRENT_TIME);
                let _ = conn.flush();

                if sent.is_ok() {
                    return Ok(());
                }
            }
        }
    }

    // Fallback for Wayland or window managers without EWMH support.
    let status = Command::new("xdotool")
        .args([
            "search",
            "--pid",
            &pid.to_string(),
            "windowactivate",
            "--sync",
        ])
        .status();

    match status {
        Ok(value) if value.success() => Ok(()),
        Ok(_) => Err("the window manager refused the request".to_string()),
        Err(_) => Err("no window found for this process".to_string()),
    }
}

pub fn open_file_location(path: &str) -> Result<(), String> {
    let target = Path::new(path);
    let directory = target.parent().unwrap_or(Path::new("/"));
    let directory = if directory.as_os_str().is_empty() {
        Path::new("/")
    } else {
        directory
    };

    Command::new("xdg-open")
        .arg(directory)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}
