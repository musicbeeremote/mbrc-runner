#![cfg_attr(windows, windows_subsystem = "windows")]
fn main() -> impl std::process::Termination {
    mbrc_tray::entry(false)
}
