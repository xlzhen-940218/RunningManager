//! Startup placement of the main window.
//!
//! The original Dear ImGui build opened the window in the centre of the
//! secondary monitor and kept it above every other window. The Tauri rewrite
//! dropped both behaviours, so they are restored here: the window is moved to
//! the first secondary display (or centred on the primary one when there is no
//! secondary display) and is kept always on top.

use tauri::window::Monitor;
use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

/// Identity of a physical display.
///
/// The `tauri` monitor descriptor cannot be compared directly, so the few
/// fields that identify a display are extracted into this type. The name is
/// the device name on Windows (`\\.\DISPLAY1`) and the XRandR output name on
/// Linux; when it is missing the origin of the display is used instead.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Display {
    name: Option<String>,
    origin: (i32, i32),
}

impl Display {
    fn of(monitor: &Monitor) -> Self {
        Display {
            name: monitor.name().cloned(),
            origin: (monitor.position().x, monitor.position().y),
        }
    }
}

/// Picks the index of the first display that is not `reference`.
///
/// `reference` is the display that must be avoided: the primary one, or - on
/// window managers that do not report a primary display - the one the window
/// currently sits on. Returns `None` when there is no such display.
fn pick_secondary(displays: &[Display], reference: Option<&Display>) -> Option<usize> {
    displays
        .iter()
        .position(|display| match reference {
            Some(reference) => *display != *reference,
            None => false,
        })
}

/// The display the window should live on: the first secondary display, or the
/// primary one when no secondary display is attached.
fn target_display(window: &WebviewWindow) -> Option<Monitor> {
    let monitors = window.available_monitors().ok()?;
    if monitors.is_empty() {
        return None;
    }

    let displays: Vec<Display> = monitors.iter().map(Display::of).collect();
    let primary = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| Display::of(&monitor));
    let reference = primary.or_else(|| {
        window
            .current_monitor()
            .ok()
            .flatten()
            .map(|monitor| Display::of(&monitor))
    });

    if let Some(index) = pick_secondary(&displays, reference.as_ref()) {
        return Some(monitors[index].clone());
    }
    // A single display is attached: stay on the primary one.
    window
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| monitors.first().cloned())
}

/// Centres the window on `monitor`, using physical pixels so the position is
/// correct on mixed-DPI setups.
fn center_on(window: &WebviewWindow, monitor: &Monitor) {
    let Ok(size) = window.outer_size() else {
        return;
    };
    let area = monitor.work_area();
    let width = i32::try_from(size.width).unwrap_or(0);
    let height = i32::try_from(size.height).unwrap_or(0);
    let x = area.position.x + (area.size.width as i32 - width) / 2;
    let y = area.position.y + (area.size.height as i32 - height) / 2;
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

/// The size of the window in logical pixels, independent of the scaling of
/// the display it currently sits on.
fn logical_size(window: &WebviewWindow) -> Option<(f64, f64)> {
    let scale = window.scale_factor().ok()?;
    if scale <= 0.0 {
        return None;
    }
    let size = window.inner_size().ok()?;
    Some((
        f64::from(size.width) / scale,
        f64::from(size.height) / scale,
    ))
}

/// Moves the window onto the secondary display and keeps it above the other
/// windows. The window itself is shown by the caller afterwards, so it never
/// flashes up on the primary display first.
pub fn apply_startup_placement(window: &WebviewWindow) {
    if let Some(monitor) = target_display(window) {
        // The logical size is kept constant across displays. A window created
        // on a 100% display and moved onto a 150% one keeps its pixel size
        // otherwise, which shrinks it to two thirds and lets the webview clip
        // its content.
        let logical = logical_size(window);
        let scale = monitor.scale_factor();

        // Move onto the target display first: only there is the scaling of the
        // window known.
        let _ = window.set_position(PhysicalPosition::new(
            monitor.position().x,
            monitor.position().y,
        ));
        if let Some((width, height)) = logical {
            let _ = window.set_size(PhysicalSize::new(
                (width * scale).round() as u32,
                (height * scale).round() as u32,
            ));
        }
        center_on(window, &monitor);
    }

    // The original application always keeps its window on top.
    let _ = window.set_always_on_top(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(name: &str, origin: (i32, i32)) -> Display {
        Display {
            name: Some(name.to_string()),
            origin,
        }
    }

    #[test]
    fn picks_the_display_that_is_not_the_primary_one() {
        let displays = vec![display("primary", (0, 0)), display("second", (1920, 0))];
        let primary = display("primary", (0, 0));

        let index = pick_secondary(&displays, Some(&primary)).expect("a secondary display");
        assert_eq!(displays[index].name.as_deref(), Some("second"));
    }

    #[test]
    fn returns_nothing_when_only_the_primary_display_is_attached() {
        let displays = vec![display("primary", (0, 0))];
        let primary = display("primary", (0, 0));

        assert!(pick_secondary(&displays, Some(&primary)).is_none());
    }

    #[test]
    fn falls_back_to_the_current_display_when_the_primary_is_unknown() {
        let displays = vec![display("first", (0, 0)), display("second", (1920, 0))];
        let current = display("first", (0, 0));

        let index = pick_secondary(&displays, Some(&current)).expect("a secondary display");
        assert_eq!(displays[index].name.as_deref(), Some("second"));
    }

    #[test]
    fn returns_nothing_without_a_reference_display() {
        let displays = vec![display("first", (0, 0)), display("second", (1920, 0))];

        assert!(pick_secondary(&displays, None).is_none());
    }

    #[test]
    fn displays_without_a_name_are_told_apart_by_their_origin() {
        let displays = vec![
            Display {
                name: None,
                origin: (0, 0),
            },
            Display {
                name: None,
                origin: (1920, 0),
            },
        ];
        let primary = Display {
            name: None,
            origin: (0, 0),
        };

        let index = pick_secondary(&displays, Some(&primary)).expect("a secondary display");
        assert_eq!(displays[index].origin, (1920, 0));
    }
}
