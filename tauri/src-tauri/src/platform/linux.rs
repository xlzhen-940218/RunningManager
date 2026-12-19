//! Linux implementation: EWMH window handling through X11 (pure Rust, no libX11
//! build dependency) plus command line fallbacks.

use std::path::Path;
use std::process::Command;

use super::WindowInfo;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt, EventMask, InputFocus, MapState,
    Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::CURRENT_TIME;

fn intern_atom(conn: &RustConnection, name: &[u8]) -> Option<u32> {
    let value = conn
        .intern_atom(false, name)
        .ok()?
        .reply()
        .ok()
        .map(|reply| reply.atom)?;
    (value != 0).then_some(value)
}

/// EWMH atoms resolved once per X11 connection instead of once per window.
struct Atoms {
    client_list: u32,
    active_window: u32,
    wm_pid: u32,
    window_type: u32,
    skippable_types: [u32; 4],
}

impl Atoms {
    fn load(conn: &RustConnection) -> Option<Self> {
        let client_list = intern_atom(conn, b"_NET_CLIENT_LIST")
            .or_else(|| intern_atom(conn, b"_NET_CLIENT_LIST_STACKING"))?;
        let optional = |name: &[u8]| intern_atom(conn, name).unwrap_or(0);
        Some(Atoms {
            client_list,
            active_window: optional(b"_NET_ACTIVE_WINDOW"),
            wm_pid: optional(b"_NET_WM_PID"),
            window_type: optional(b"_NET_WM_WINDOW_TYPE"),
            skippable_types: [
                optional(b"_NET_WM_WINDOW_TYPE_DOCK"),
                optional(b"_NET_WM_WINDOW_TYPE_DESKTOP"),
                optional(b"_NET_WM_WINDOW_TYPE_TOOLTIP"),
                optional(b"_NET_WM_WINDOW_TYPE_NOTIFICATION"),
            ],
        })
    }
}

fn client_list(conn: &RustConnection, root: Window, atoms: &Atoms) -> Vec<Window> {
    conn.get_property(false, root, atoms.client_list, AtomEnum::WINDOW, 0, u32::MAX)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().map(|values| values.collect::<Vec<u32>>()))
        .unwrap_or_default()
}

fn window_pid(conn: &RustConnection, window: Window, atoms: &Atoms) -> Option<u32> {
    if atoms.wm_pid == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, window, atoms.wm_pid, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let mut values = reply.value32()?;
    values.next().filter(|pid| *pid > 0)
}

/// Panel, desktop, tooltip and notification windows are not app windows.
fn is_skippable(conn: &RustConnection, window: Window, atoms: &Atoms) -> bool {
    if atoms.window_type == 0 {
        return false;
    }
    let Some(values) = conn
        .get_property(false, window, atoms.window_type, AtomEnum::ATOM, 0, 8)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().map(|values| values.collect::<Vec<u32>>()))
    else {
        return false;
    };
    atoms
        .skippable_types
        .iter()
        .any(|skip| *skip != 0 && values.contains(skip))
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
    let Some(atoms) = Atoms::load(&conn) else {
        return info;
    };
    let root = conn.setup().roots[screen].root;

    for window in client_list(&conn, root, &atoms) {
        if is_skippable(&conn, window, &atoms) {
            continue;
        }
        if !is_viewable(&conn, window) {
            continue;
        }
        if let Some(pid) = window_pid(&conn, window, &atoms) {
            info.visible_pids.insert(pid);
        }
    }

    info
}

fn find_window_for_pid(
    conn: &RustConnection,
    root: Window,
    atoms: &Atoms,
    pid: u32,
) -> Option<Window> {
    let mut fallback = None;

    for window in client_list(conn, root, atoms) {
        if is_skippable(conn, window, atoms) {
            continue;
        }
        if window_pid(conn, window, atoms) != Some(pid) {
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
        if let Some(atoms) = Atoms::load(&conn) {
            if let Some(window) = find_window_for_pid(&conn, root, &atoms, pid) {
                let mapped = conn
                    .get_window_attributes(window)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .map(|attributes| attributes.map_state == MapState::VIEWABLE)
                    .unwrap_or(false);

                if !mapped {
                    let _ = conn.map_window(window);
                }

                if atoms.active_window != 0 {
                    let mut event = ClientMessageEvent::new(
                        32,
                        window,
                        atoms.active_window,
                        ClientMessageData::from([2u32, CURRENT_TIME, 0, 0, 0]),
                    );
                    event.response_type |= 0x80; // do not deliver to the window itself

                    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
                    let sent = match conn.send_event(false, root, mask, event) {
                        Ok(cookie) => cookie.check().is_ok(),
                        Err(_) => false,
                    };

                    let _ = conn.set_input_focus(InputFocus::POINTER_ROOT, window, CURRENT_TIME);
                    let _ = conn.flush();

                    if sent {
                        return Ok(());
                    }
                }
            }
        }
    }

    // Fallback for Wayland or window managers without EWMH support.
    let status = Command::new("xdotool")
        .args([
            "search",
            "--onlyvisible",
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
