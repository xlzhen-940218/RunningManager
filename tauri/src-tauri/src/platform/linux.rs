//! Linux implementation: EWMH window handling through X11 (pure Rust, no libX11
//! build dependency) plus command line fallbacks.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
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
    wm_class: u32,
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
            wm_class: optional(b"WM_CLASS"),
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

fn window_class(conn: &RustConnection, window: Window, atoms: &Atoms) -> Option<String> {
    if atoms.wm_class == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, window, atoms.wm_class, AtomEnum::STRING, 0, 128)
        .ok()?
        .reply()
        .ok()?;
    let text = String::from_utf8_lossy(&reply.value);
    let parts: Vec<&str> = text
        .split('\0')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    // WM_CLASS holds instance then class; the class name is the stable one.
    parts.last().map(|part| part.to_string())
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
            if let Some(class) = window_class(&conn, window, &atoms) {
                info.wm_classes.entry(pid).or_insert(class);
            }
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

#[derive(Default)]
pub struct SoftwareNames {
    aliases: HashMap<String, String>,
    directories: HashMap<PathBuf, String>,
}

impl SoftwareNames {
    /// Scans XDG application directories once and maps executable / WM_CLASS
    /// names to the human-readable Name from their .desktop entry.
    pub fn load() -> Self {
        let mut aliases: HashMap<String, String> = HashMap::new();
        let mut directories: HashMap<PathBuf, String> = HashMap::new();
        for dir in desktop_dirs() {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let content = String::from_utf8_lossy(&bytes);
                register_desktop_entry(&path, &content, &mut aliases, &mut directories);
            }
        }
        SoftwareNames {
            aliases,
            directories,
        }
    }

    pub fn refresh(&mut self) {
        *self = Self::load();
    }

    pub fn resolve(&mut self, full_path: &str, exe_name: &str, wm_class: Option<&str>) -> String {
        let mut keys = Vec::new();
        if let Some(class) = wm_class {
            let lower = class.trim().to_lowercase();
            if !lower.is_empty() {
                keys.push(lower.clone());
                if let Some(last) = lower.rsplit('.').next() {
                    if last != lower {
                        keys.push(last.to_string());
                    }
                }
            }
        }
        keys.push(exe_name.trim().to_lowercase());

        for key in keys {
            if let Some(name) = self.aliases.get(&key) {
                return name.clone();
            }
        }
        // Helper processes (crash handlers, renderers, GPU processes) share the
        // application's install directory but not its main binary name.
        if !full_path.is_empty() {
            if let Some(parent) = Path::new(full_path).parent() {
                if let Some(name) = self.directories.get(parent) {
                    return name.clone();
                }
            }
        }
        exe_name.to_string()
    }
}

fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = env::var_os("HOME").map(PathBuf::from);

    match env::var_os("XDG_DATA_HOME") {
        Some(value) if !value.is_empty() => dirs.push(PathBuf::from(value).join("applications")),
        _ => {
            if let Some(home) = &home {
                dirs.push(home.join(".local/share/applications"));
            }
        }
    }

    if let Some(home) = &home {
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }

    match env::var_os("XDG_DATA_DIRS") {
        Some(value) if !value.is_empty() => {
            for part in env::split_paths(&value) {
                dirs.push(part.join("applications"));
            }
        }
        _ => {
            dirs.push(PathBuf::from("/usr/local/share/applications"));
            dirs.push(PathBuf::from("/usr/share/applications"));
        }
    }

    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs
}

fn register_desktop_entry(
    path: &Path,
    content: &str,
    aliases: &mut HashMap<String, String>,
    directories: &mut HashMap<PathBuf, String>,
) {
    let mut in_main = false;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut try_exec: Option<String> = None;
    let mut wm_class: Option<String> = None;
    let mut entry_type: Option<String> = None;
    let mut hidden = false;

    for raw in content.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" if name.is_none() && !value.is_empty() => name = Some(value.to_string()),
            "Exec" if exec.is_none() && !value.is_empty() => exec = Some(value.to_string()),
            "TryExec" if try_exec.is_none() && !value.is_empty() => {
                try_exec = Some(value.to_string())
            }
            "StartupWMClass" if wm_class.is_none() && !value.is_empty() => {
                wm_class = Some(value.to_string())
            }
            "Type" if !value.is_empty() => entry_type = Some(value.to_string()),
            "Hidden" if value.eq_ignore_ascii_case("true") => hidden = true,
            _ => {}
        }
    }

    if hidden {
        return;
    }
    if let Some(kind) = entry_type {
        if !kind.eq_ignore_ascii_case("Application") {
            return;
        }
    }
    let Some(name) = name else {
        return;
    };

    let mut keys = Vec::new();
    if let Some(stem) = path.file_stem().and_then(|value| value.to_str()) {
        keys.push(stem.to_string());
    }
    if let Some(class) = wm_class {
        keys.push(class);
    }
    if let Some(try_exec) = try_exec {
        if let Some(binary) = basename_of(&try_exec) {
            keys.push(binary);
        }
    }
    let mut install_dir = None;
    if let Some(exec) = exec {
        if let Some((binary, directory)) = exec_command(&exec) {
            keys.push(binary);
            install_dir = directory;
        }
    }

    for key in keys {
        let key = key.trim().to_lowercase();
        if !key.is_empty() {
            // User-level entries are scanned first and win over system entries.
            aliases.entry(key).or_insert_with(|| name.clone());
        }
    }

    if let Some(directory) = install_dir {
        if is_app_directory(&directory) {
            directories.entry(directory).or_insert_with(|| name.clone());
        }
    }
}

fn basename_of(value: &str) -> Option<String> {
    Path::new(value.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_string())
}

fn is_app_directory(directory: &Path) -> bool {
    const GENERIC: &[&str] = &[
        "/bin",
        "/sbin",
        "/usr/bin",
        "/usr/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
        "/usr/lib",
        "/usr/lib64",
        "/usr/libexec",
        "/usr/games",
    ];
    let text = directory.to_string_lossy();
    !text.is_empty() && !GENERIC.contains(&text.as_ref())
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Returns the executable basename plus the application directory it resolves to.
fn exec_command(exec: &str) -> Option<(String, Option<PathBuf>)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in exec.trim().chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        let binary = Path::new(token)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(token);
        if binary == "env" {
            index += 1;
            while index < tokens.len() && tokens[index].contains('=') {
                index += 1;
            }
            continue;
        }
        if binary == "sh" || binary == "bash" || binary == "flatpak" || binary == "snap" {
            // Wrapper commands do not identify the application binary directly.
            return None;
        }
        let executable = if token.contains('/') {
            Some(PathBuf::from(token))
        } else {
            find_in_path(binary)
        };
        let directory = executable
            .and_then(|path| fs::canonicalize(path).ok())
            .and_then(|path| path.parent().map(Path::to_path_buf));
        return Some((binary.to_string(), directory));
    }
    None
}
