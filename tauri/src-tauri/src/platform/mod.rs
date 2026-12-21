//! Platform-specific helpers that `sysinfo` does not provide: window discovery,
//! hung-window detection, elevation checks, "bring to front", "open file
//! location" and executable icon extraction.

use std::collections::{HashMap, HashSet};
use sysinfo::Process;

#[cfg(windows)]
mod win;

#[cfg(target_os = "linux")]
mod linux;

/// Per-scan window bookkeeping.
#[derive(Default)]
pub struct WindowInfo {
    /// Processes owning at least one visible top-level window.
    pub visible_pids: HashSet<u32>,
    /// Processes with a window that stopped responding (Windows only).
    pub hung_pids: HashSet<u32>,
    /// X11 `WM_CLASS` per PID (Linux only), used to look up `.desktop` names.
    pub wm_classes: HashMap<u32, String>,
}

/// Windows: allow reading system process details while running unelevated.
pub fn enable_debug_privilege() {
    #[cfg(windows)]
    {
        win::enable_debug_privilege();
    }
}

/// Whether the process runs elevated (Windows) or as root (Linux).
pub fn is_admin(process: &Process) -> bool {
    #[cfg(windows)]
    {
        win::is_admin(process.pid().as_u32())
    }
    #[cfg(not(windows))]
    {
        let uid = process
            .effective_user_id()
            .or(process.user_id())
            .map(|uid| **uid == 0)
            .unwrap_or(false);
        uid
    }
}

/// Enumerate top-level windows once per refresh instead of per process.
pub fn scan_windows() -> WindowInfo {
    #[cfg(windows)]
    {
        win::scan_windows()
    }
    #[cfg(target_os = "linux")]
    {
        linux::scan_windows()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        WindowInfo::default()
    }
}

pub fn bring_to_front(pid: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::bring_to_front(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::bring_to_front(pid)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("unsupported platform".to_string())
    }
}

pub fn open_file_location(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::open_file_location(path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::open_file_location(path)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("unsupported platform".to_string())
    }
}

#[cfg(windows)]
pub use win::SoftwareNames;
#[cfg(target_os = "linux")]
pub use linux::SoftwareNames;

/// Resolves friendly software names from executable metadata (Windows) or
/// `.desktop` entries (Linux). The cache is owned by the monitor.
pub fn software_name_index() -> SoftwareNames {
    #[cfg(windows)]
    {
        win::SoftwareNames::new()
    }
    #[cfg(target_os = "linux")]
    {
        linux::SoftwareNames::load()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        SoftwareNames::default()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
#[derive(Default)]
pub struct SoftwareNames;

#[cfg(not(any(windows, target_os = "linux")))]
impl SoftwareNames {
    pub fn refresh(&mut self) {}

    pub fn resolve(&mut self, _full_path: &str, exe_name: &str, _wm_class: Option<&str>) -> String {
        exe_name.to_string()
    }
}

/// RGBA bytes of a 32x32 icon for the executable, when the platform can supply
/// one (Windows). Linux renders a coloured letter badge in the UI instead.
pub fn extract_icon(path: &str) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        win::extract_icon(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}
