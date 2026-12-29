#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "macos")]
    moss_agent::maybe_run_macos_supervisor_and_exit();
    moss_desktop_lib::run();
}
