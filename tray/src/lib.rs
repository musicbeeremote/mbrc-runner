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
pub fn entry(agent: bool) -> std::process::ExitCode {
    match session::run(agent) {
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
pub fn entry(_agent: bool) {
    eprintln!("The MBRC desktop tray requires Windows.");
}
