use crate::{
    diagnostics, native,
    settings::{Result, Settings},
    ui,
};
use std::{
    env, fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const RECONFIGURE: u8 = 10;

fn installed(name: &str) -> Result<PathBuf> {
    let path = env::current_exe()?
        .parent()
        .ok_or("Missing application directory")?
        .join(name);
    if !path.is_file() {
        return Err(format!("Missing {}", path.display()).into());
    }
    Ok(path)
}

fn script(action: &str) -> Result<bool> {
    let output = Command::new(native::powershell()?)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(installed("scripts/tray-dialog.ps1")?)
        .arg(action)
        .output()?;
    if output.status.code() == Some(2) {
        return Ok(false);
    }
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()
            .into());
    }
    Ok(true)
}

fn available() -> Result<Option<String>> {
    let output = Command::new(installed("mbrc-runner.exe")?)
        .args(["update", "--check"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        return Err("Unable to verify the latest runner release.".into());
    }
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    Ok((report["update_available"] == true)
        .then(|| report["latest"].as_str().unwrap_or_default().to_owned()))
}

pub fn run(agent: bool) -> Result<u8> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] {
        println!("mbrc-tray {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if args == ["--self-test"] {
        installed("mbrc-runner.exe")?;
        installed("scripts/tray-dialog.ps1")?;
        return ui::smoke();
    }
    if agent != matches!(args.as_slice(), [mode,_] if mode=="--agent") {
        return Err("Invalid tray role".into());
    }
    let user = native::username()?;
    let private = native::private_dir()?;
    if let [mode, payload] = args.as_slice()
        && mode == "--agent"
    {
        let settings = Settings::decode(payload)?;
        if !settings.account.eq_ignore_ascii_case(&user) {
            return Err("Unexpected desktop account".into());
        }
        script("CheckAccount")?;
        let _lock = exclusive(&private, "tray-agent.lock")?;
        let mut tray = Companion::new(private, settings)?;
        if tray.identity().join("peer.der").is_file() {
            if let Err(e) = tray.listen() {
                native::alert(&e.to_string());
            }
        } else if native::confirm("Pair this desktop with a Linux client now?")
            && let Err(e) = tray.action(7)
        {
            native::alert(&e.to_string());
        }
        if tray.private.join("check-updates").is_file() {
            std::thread::spawn(|| {
                if let Ok(Some(version)) = available() {
                    native::alert(&format!(
                        "Runner {version} is available. Choose Check for updates in the tray menu."
                    ));
                }
            });
        }
        return ui::run(tray);
    }
    let path = private.join("tray.json");
    let stage = private.join("startup.txt");
    if args == ["--diagnose"] {
        native::alert(&diagnostics::report(&private));
        return Ok(0);
    }
    let _lock = exclusive(&private, "tray-launcher.lock").map_err(|error| {
        format!(
            "{error} Last startup step: {}",
            diagnostics::last_step(&private)
        )
    })?;
    let progress = |step: &str| {
        let _ = fs::write(&stage, step);
    };
    progress("Reading desktop settings");
    if args == ["--remove"] {
        if path.is_file() {
            let settings = Settings::parse(&fs::read(&path)?)?;
            native::forget(&settings.account)?;
        }
        script("Remove")?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        native::alert("Tray startup and the saved desktop login have been removed.");
        return Ok(0);
    }
    if !args.is_empty() && args != ["--setup"] {
        return Err("Unknown tray option".into());
    }
    let mut setup = args == ["--setup"] || !path.exists();
    loop {
        if setup {
            let previous = fs::read(&path).ok().and_then(|b| Settings::parse(&b).ok());
            progress("Waiting for Tray settings. Check Alt+Tab.");
            if !script("Settings")? || !path.exists() {
                progress("Settings cancelled");
                return Ok(0);
            }
            let next = Settings::parse(&fs::read(&path)?)?;
            if let Some(old) = previous
                && (!next.remember || !old.account.eq_ignore_ascii_case(&next.account))
            {
                native::forget(&old.account)?;
            }
        }
        let settings = Settings::parse(&fs::read(&path)?)?;
        match native::launch(&settings,&progress)? {
            code if code == u32::from(RECONFIGURE) => setup = true,
            code @ (13 | 14) => {
                setup=false;
                let operation=if code==14 {"roll back"}else{"update"};
                if native::confirm(&format!("Verify an installer to {operation} MusicBee Remote Runner?")) {
                    let mut cmd=Command::new(native::powershell()?);
                    cmd.args(["-NoProfile","-ExecutionPolicy","Bypass","-File"]).arg(installed("scripts/update-runner.ps1")?);
                    if code==14 {cmd.arg("-Rollback");}
                    cmd.spawn()?;
                    return Ok(0);
                }
            }
            0 => return Ok(0),
            code => return Err(format!("Desktop companion exited with code {code}. Check the limited account and desktop log.").into()),
        }
    }
}

fn exclusive(private: &Path, name: &str) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(private.join(name))?;
    lock.try_lock()
        .map_err(|_| "MusicBee Remote Runner Tray is already open. Use the tray menu.")?;
    Ok(lock)
}

pub struct Companion {
    settings: Settings,
    private: PathBuf,
    runner: PathBuf,
    listener: Option<Child>,
    mapped: bool,
}

impl Companion {
    fn new(private: PathBuf, settings: Settings) -> Result<Self> {
        if !Path::new(&settings.portable).join("MusicBee.exe").is_file() {
            return Err("MusicBee.exe missing. Open MusicBee Remote Runner Tray Settings.".into());
        }
        Ok(Self {
            settings,
            private,
            runner: installed("mbrc-runner.exe")?,
            listener: None,
            mapped: false,
        })
    }

    fn identity(&self) -> PathBuf {
        self.private.join("desktop")
    }

    fn log(&self) -> PathBuf {
        self.private.join("desktop.log")
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.runner);
        cmd.creation_flags(CREATE_NO_WINDOW)
            .current_dir(self.runner.parent().unwrap());
        cmd
    }

    pub fn running(&mut self) -> bool {
        if let Some(child) = self.listener.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            self.listener = None;
        }
        false
    }

    fn listen(&mut self) -> Result<()> {
        if self.running() {
            return Ok(());
        }
        if !self.identity().join("peer.der").is_file() {
            return Err("Choose Pair Linux client from the tray menu.".into());
        }
        let path = self.log();
        if path.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
            fs::rename(&path, path.with_extension("old"))?;
        }
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let program = if self
            .runner
            .with_file_name("desktop-listener.enabled")
            .try_exists()?
        {
            installed("mbrc-desktop.exe")?
        } else {
            self.runner.clone()
        };
        self.listener = Some(
            Command::new(&program)
                .creation_flags(CREATE_NO_WINDOW)
                .current_dir(program.parent().unwrap())
                .arg("quic-desktop")
                .arg(format!("{}:44335", self.settings.address))
                .arg(self.identity())
                .arg(&self.settings.portable)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()?,
        );
        std::thread::sleep(Duration::from_millis(450));
        if !self.running() {
            return Err(
                "Listener failed. Close any old companion and check the desktop log.".into(),
            );
        }
        Ok(())
    }

    fn disconnect(&mut self) -> Result<()> {
        let _idle = exclusive(Path::new(&self.settings.portable), ".mbrc-desktop.lock")
            .map_err(|_| "Desktop operation in progress or portable folder unavailable")?;
        self.terminate()
    }

    fn terminate(&mut self) -> Result<()> {
        if let Some(child) = self.listener.as_mut()
            && child.try_wait()?.is_none()
        {
            child.kill()?;
            child.wait()?;
        }
        self.listener = None;
        Ok(())
    }

    fn player(&self, action: &str) -> Result<String> {
        let mut process = self
            .command()
            .arg("desktop-worker")
            .arg(&self.settings.portable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let request = serde_json::to_vec(&serde_json::json!({"action":action}))?;
        let mut input = process.stdin.take().ok_or("Player input unavailable")?;
        input.write_all(&(request.len() as u32).to_be_bytes())?;
        input.write_all(&request)?;
        drop(input);
        let mut output = process.stdout.take().ok_or("Player result unavailable")?;
        let mut size = [0; 4];
        output.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size);
        if size > 65536 {
            return Err("Player result too large".into());
        }
        let mut bytes = vec![0; size as usize];
        output.read_exact(&mut bytes)?;
        let reply: serde_json::Value = serde_json::from_slice(&bytes)?;
        let message = reply["message"].as_str().ok_or("Invalid player result")?;
        if !process.wait()?.success() || reply["ok"] != true {
            return Err(message.to_owned().into());
        }
        Ok(message.to_owned())
    }

    pub fn mapped(&self) -> bool {
        self.mapped
    }

    pub fn action(&mut self, id: i32) -> Result<Option<u8>> {
        match id {
            1 => native::alert(&format!(
                "MusicBee {}\nDesktop {}:44335\nAccount {}",
                self.player("status")?,
                self.settings.address,
                self.settings.account
            )),
            2 => {
                self.player("start")?;
            }
            3 => {
                self.player("restart")?;
            }
            4 => {
                self.player("stop")?;
            }
            5 => {
                native::library(&self.settings, self.mapped)?;
                self.mapped = !self.mapped;
            }
            12 => {
                if native::confirm(
                    "Forget the saved NAS login for this share? An active mapping stays connected until you disconnect it.",
                ) {
                    native::forget_library(&self.settings)?;
                    native::alert("Saved NAS login removed.");
                }
            }
            6 => self.listen()?,
            7 => {
                if script("Pair")? {
                    self.listen()?;
                }
            }
            8 => {
                if native::confirm("Disconnect and revoke this desktop client?") {
                    self.disconnect()?;
                    if !self
                        .command()
                        .arg("quic-revoke")
                        .arg(self.identity())
                        .status()?
                        .success()
                    {
                        return Err("Revocation failed".into());
                    }
                }
            }
            9 => {
                script("Log")?;
            }
            15 => {
                let marker = self.private.join("check-updates");
                if native::confirm(
                    "Check for runner updates at tray startup? Choose No to disable.",
                ) {
                    fs::write(marker, [])?;
                } else if marker.try_exists()? {
                    fs::remove_file(marker)?;
                }
            }
            10 | 11 | 13 | 14 => {
                if id == 13 {
                    let Some(version) = available()? else {
                        native::alert("Runner is up to date.");
                        return Ok(None);
                    };
                    if !native::confirm(&format!("Exit the tray to update to {version}?")) {
                        return Ok(None);
                    }
                }
                if id == 14
                    && !native::confirm("Exit the tray to restore the previous runner release?")
                {
                    return Ok(None);
                }
                match self.player("status") {
                    Ok(state) if state == "stopped" => (),
                    Ok(_) if native::confirm("Close the test MusicBee and exit the companion?") => {
                        self.player("stop")?;
                    }
                    Err(_)
                        if native::confirm(
                            "Player status unavailable. Exit the companion without closing MusicBee?",
                        ) => {}
                    _ => return Ok(None),
                }
                self.disconnect()?;
                if self.mapped {
                    native::library(&self.settings, true)?;
                    self.mapped = false;
                }
                return Ok(Some(if id == 11 { 0 } else { id as u8 }));
            }
            _ => return Err("Unknown desktop operation".into()),
        }
        Ok(None)
    }
}
impl Drop for Companion {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}
