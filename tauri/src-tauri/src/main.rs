// A GUI application: never let Windows allocate a console window for it, in
// debug builds as well, so it does not flash a terminal before the main window.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    runningmanager_lib::run();
}
