use crate::settings::Settings;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub fn last_step(private: &Path) -> String {
    let mut line = String::new();
    if let Ok(file) = fs::File::open(private.join("startup.txt"))
        && file.take(160).read_to_string(&mut line).is_ok()
        && !line.trim().is_empty()
    {
        return line;
    }
    "No launch recorded".into()
}

fn launcher(private: &Path) -> &'static str {
    let file = match fs::File::open(private.join("tray-launcher.lock")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return "Stopped",
        Err(_) => return "Unknown",
    };
    match file.try_lock_shared() {
        Ok(()) => "Stopped",
        Err(fs::TryLockError::WouldBlock) => "Running",
        Err(_) => "Unknown",
    }
}

pub fn report(private: &Path) -> String {
    let settings = match fs::read(private.join("tray.json")) {
        Ok(bytes) => match Settings::parse(&bytes) {
            Ok(settings) => {
                let player = Path::new(&settings.portable).join("MusicBee.exe").is_file();
                format!(
                    "Settings saved\nPlayer visible to this user: {player}\nStart at sign-in requested: {}\nSave Windows login requested: {}",
                    settings.startup, settings.remember
                )
            }
            Err(_) => "Invalid settings. Open Tray settings.".into(),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            "No settings saved. Open Tray settings.".into()
        }
        Err(_) => "Cannot read desktop settings.".into(),
    };
    format!(
        "MusicBee Remote Runner Tray {}\nLauncher: {}\n{}\nLast startup step: {}\n\nRun mbrc-runner doctor on Linux to check the listener.",
        env!("CARGO_PKG_VERSION"),
        launcher(private),
        settings,
        last_step(private)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_saved_settings_from_a_running_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(report(root).contains("No settings saved"));
        assert!(!root.join("tray-launcher.lock").exists());
        fs::write(root.join("tray.json"),br#"{"account":"example","address":"192.0.2.1","portable":"C:\\Private","share":"\\\\server\\media","drive":"Z","remember":true,"startup":true}"#).unwrap();
        fs::write(root.join("startup.txt"), "Waiting for Windows password").unwrap();
        let lock = fs::File::create(root.join("tray-launcher.lock")).unwrap();
        lock.lock().unwrap();
        let text = report(root);
        assert!(text.contains("Launcher: Running"));
        assert!(text.contains("Settings saved"));
        assert!(text.contains("Waiting for Windows password"));
        for value in ["example", "Private", "server", "192.0.2.1"] {
            assert!(!text.contains(value))
        }
        drop(lock);
        assert!(report(root).contains("Launcher: Stopped"));
    }
}
