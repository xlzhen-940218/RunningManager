//! Windows implementation: window scanning, elevation checks and icon extraction.

use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, OsStr};
use std::iter;
use std::slice;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use super::WindowInfo;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LUID};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, HDC, HGDIOBJ,
    ReleaseDC, SelectObject, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, TokenElevation,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, EnumWindows, GetWindowTextLengthW, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsHungAppWindow, IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, DestroyIcon,
    DI_NORMAL, GWL_EXSTYLE, HICON, SW_RESTORE,
};

const WS_EX_TOOLWINDOW: i64 = 0x0000_0200;

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(iter::once(0)).collect()
}

struct ScanState {
    visible: HashSet<u32>,
    hung: HashSet<u32>,
}

/// Best effort: lets us see system process details while running unelevated.
pub fn enable_debug_privilege() {
    unsafe {
        let mut token = Default::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
            &mut token,
        )
        .is_err()
        {
            return;
        }

        let mut luid = LUID::default();
        let name = wide("SeDebugPrivilege");
        if LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(name.as_ptr()), &mut luid).is_err() {
            let _ = CloseHandle(token);
            return;
        }

        let mut privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            ..Default::default()
        };
        privileges.Privileges[0].Luid = luid;
        privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;

        let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        let _ = CloseHandle(token);
    }
}

/// True when the process token is elevated.
pub fn is_admin(pid: u32) -> bool {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };

        let mut token = Default::default();
        let mut elevated = false;
        if OpenProcessToken(handle, TOKEN_QUERY, &mut token).is_ok() {
            let mut info = TOKEN_ELEVATION::default();
            let mut returned = 0u32;
            if GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut info as *mut TOKEN_ELEVATION as *mut c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
            .is_ok()
            {
                elevated = info.TokenIsElevated != 0;
            }
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(handle);
        elevated
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::Win32::Foundation::BOOL {
    if !is_app_window(hwnd) {
        return windows::Win32::Foundation::TRUE;
    }

    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return windows::Win32::Foundation::TRUE;
    }

    let state = &mut *(lparam.0 as *mut ScanState);
    state.visible.insert(pid);
    if IsHungAppWindow(hwnd).as_bool() {
        state.hung.insert(pid);
    }
    windows::Win32::Foundation::TRUE
}

/// Visible top-level windows with a title, excluding tool windows (tray
/// helpers, IME candidates and similar) which are not "the" app window.
unsafe fn is_app_window(hwnd: HWND) -> bool {
    IsWindow(Some(hwnd)).as_bool()
        && IsWindowVisible(hwnd).as_bool()
        && GetWindowTextLengthW(hwnd) > 0
        && ((GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as i64) & WS_EX_TOOLWINDOW) == 0
}

pub fn scan_windows() -> WindowInfo {
    let mut state = ScanState {
        visible: HashSet::new(),
        hung: HashSet::new(),
    };

    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut state as *mut ScanState as isize),
        );
    }

    WindowInfo {
        visible_pids: state.visible,
        hung_pids: state.hung,
        wm_classes: HashMap::new(),
    }
}

struct Finder {
    pid: u32,
    window: Option<HWND>,
}

unsafe extern "system" fn find_proc(hwnd: HWND, lparam: LPARAM) -> windows::Win32::Foundation::BOOL {
    if !is_app_window(hwnd) {
        return windows::Win32::Foundation::TRUE;
    }

    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));

    let finder = &mut *(lparam.0 as *mut Finder);
    if pid == finder.pid && finder.window.is_none() {
        finder.window = Some(hwnd);
    }
    windows::Win32::Foundation::TRUE
}

pub fn bring_to_front(pid: u32) -> Result<(), String> {
    let mut finder = Finder {
        pid,
        window: None,
    };

    unsafe {
        let _ = EnumWindows(
            Some(find_proc as unsafe extern "system" fn(HWND, LPARAM) -> windows::Win32::Foundation::BOOL),
            LPARAM(&mut finder as *mut Finder as isize),
        );
    }

    let Some(hwnd) = finder.window else {
        return Err("no window found for this process".to_string());
    };

    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        if !SetForegroundWindow(hwnd).as_bool() {
            return Err("the system refused the foreground request".to_string());
        }
    }
    Ok(())
}

pub fn open_file_location(path: &str) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg("/select,")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Extract a 32x32 RGBA icon for an executable.
pub fn extract_icon(path: &str) -> Option<Vec<u8>> {
    const SIZE: i32 = 32;
    const PIXELS: usize = (SIZE * SIZE) as usize;

    unsafe {
        let wide_path = wide(path);
        let mut icon: HICON = Default::default();
        let found = ExtractIconExW(
            PCWSTR(wide_path.as_ptr()),
            0,
            Some(&mut icon),
            None,
            1,
        );
        if found == 0 || icon.is_invalid() {
            return None;
        }

        let screen_dc: HDC = GetDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            Ok(bitmap) if !bits.is_null() => bitmap,
            _ => {
                let _ = ReleaseDC(None, screen_dc);
                let _ = DestroyIcon(icon);
                return None;
            }
        };

        let mem_dc: HDC = CreateCompatibleDC(Some(screen_dc));
        let previous: HGDIOBJ = SelectObject(mem_dc, bitmap.into());
        let drawn = DrawIconEx(
            mem_dc,
            0,
            0,
            icon,
            SIZE,
            SIZE,
            0,
            None,
            DI_NORMAL,
        )
        .is_ok();

        let mut rgba = Vec::new();
        if drawn {
            let source = std::slice::from_raw_parts(bits as *const u8, PIXELS * 4);
            rgba = vec![0u8; PIXELS * 4];
            for (index, pixel) in source.chunks_exact(4).enumerate() {
                let (blue, green, red, alpha) = (pixel[0], pixel[1], pixel[2], pixel[3]);
                let out = index * 4;
                rgba[out] = red;
                rgba[out + 1] = green;
                rgba[out + 2] = blue;
                // GDI compositing often leaves alpha at 0 for opaque pixels.
                rgba[out + 3] = if alpha == 0 && (red | green | blue) != 0 {
                    255
                } else {
                    alpha
                };
            }
        }

        SelectObject(mem_dc, previous);
        let _ = DeleteDC(mem_dc);
        let _ = DeleteObject(bitmap.into());
        let _ = ReleaseDC(None, screen_dc);
        let _ = DestroyIcon(icon);

        if rgba.is_empty() {
            None
        } else {
            Some(rgba)
        }
    }
}

#[derive(Default)]
pub struct SoftwareNames {
    cache: HashMap<String, String>,
}

impl SoftwareNames {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn refresh(&mut self) {}

    pub fn resolve(&mut self, full_path: &str, exe_name: &str, _wm_class: Option<&str>) -> String {
        if full_path.is_empty() {
            return exe_name.to_string();
        }
        if let Some(name) = self.cache.get(full_path) {
            return name.clone();
        }
        let name = version_software_name(full_path).unwrap_or_else(|| exe_name.to_string());
        self.cache.insert(full_path.to_string(), name.clone());
        name
    }
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(lptstr_filename: *const u16, lpdw_handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
        lptstr_filename: *const u16,
        dw_handle: u32,
        dw_len: u32,
        lp_data: *mut c_void,
    ) -> i32;
    fn VerQueryValueW(
        p_block: *const c_void,
        lp_sub_block: *const u16,
        lplp_buffer: *mut *mut c_void,
        pu_len: *mut u32,
    ) -> i32;
}

fn query_version_value(buffer: &[u8], sub_block: &str) -> Option<(*mut c_void, u32)> {
    let wide_key = wide(sub_block);
    let mut pointer: *mut c_void = ptr::null_mut();
    let mut length = 0u32;
    let ok = unsafe {
        VerQueryValueW(
            buffer.as_ptr() as *const c_void,
            wide_key.as_ptr(),
            &mut pointer,
            &mut length,
        )
    };
    if ok == 0 || pointer.is_null() || length == 0 {
        None
    } else {
        Some((pointer, length))
    }
}

fn query_version_string(buffer: &[u8], sub_block: &str) -> Option<String> {
    let (pointer, length) = query_version_value(buffer, sub_block)?;
    let units = unsafe { slice::from_raw_parts(pointer as *const u16, length as usize) };
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn version_software_name(path: &str) -> Option<String> {
    let wide_path = wide(path);
    let size = unsafe {
        let mut handle = 0u32;
        GetFileVersionInfoSizeW(wide_path.as_ptr(), &mut handle)
    };
    if size == 0 {
        return None;
    }

    let mut buffer = vec![0u8; size as usize];
    let loaded = unsafe {
        GetFileVersionInfoW(
            wide_path.as_ptr(),
            0,
            size,
            buffer.as_mut_ptr() as *mut c_void,
        )
    };
    if loaded == 0 {
        return None;
    }

    let (translation, translation_len) =
        query_version_value(&buffer, "\\VarFileInfo\\Translation")?;
    let pair_count = translation_len as usize / 4;
    let pairs = unsafe { slice::from_raw_parts(translation as *const u16, pair_count * 2) };
    let languages: Vec<(u16, u16)> = pairs
        .chunks_exact(2)
        .map(|pair| (pair[0], pair[1]))
        .collect();

    for key in ["ProductName", "FileDescription"] {
        for (language, codepage) in &languages {
            let sub_block = format!(
                "\\StringFileInfo\\{:04x}{:04x}\\{}",
                language, codepage, key
            );
            if let Some(name) = query_version_string(&buffer, &sub_block) {
                return Some(name);
            }
        }
    }
    None
}
