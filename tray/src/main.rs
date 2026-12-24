#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod diagnostics;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod session;
#[cfg(any(windows, test))]
mod settings;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match session::run() {
        Ok(code) => code.into(),
        Err(e) => {
            if std::env::args().nth(1).as_deref() != Some("--self-test") {
                native::alert(&e.to_string());
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The MBRC desktop tray requires Windows.");
}
