use crate::{
    bundle, lifecycle, plugin, quic, release,
    stage::{self, Result},
    transport::{self, receive, send},
    verify::Job,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Library {
    Test,
    Nas,
}

impl Library {
    fn parse(value: &std::ffi::OsStr) -> Result<Self> {
        match value.to_str() {
            Some("test") => Ok(Self::Test),
            Some("nas") => Ok(Self::Nas),
            _ => Err("expected --library test or --library nas".into()),
        }
    }

    fn directory(self, root: &Path) -> Result<std::path::PathBuf> {
        let directory = root.join(match self {
            Self::Test => "TestData/TestLibrary",
            Self::Nas => "Library",
        });
        let database = directory.join("MusicBeeLibrary.mbl");
        stage::check_ancestors(&database)?;
        stage::check(&database, false)
            .map_err(|_| "expected a local MusicBeeLibrary.mbl in the selected library")?;
        Ok(directory)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    CleanTracks {
        batch: String,
        apply: bool,
    },
    Tracks {
        options: crate::tracks::Options,
    },
    Status {},
    Metrics {},
    Start {},
    Library {
        library: Library,
    },
    Stop {},
    Restart {},
    Deploy {
        job: Job,
    },
    PluginStatus {},
    Archive {},
    Restore {},
    Install {
        signed: release::Signed,
        hashes: bundle::Hashes,
    },
}

impl Request {
    fn name(&self) -> &'static str {
        match self {
            Self::CleanTracks { .. } => "clean-tracks",
            Self::Tracks { .. } => "test-tracks",
            Self::Status {} => "status",
            Self::Metrics {} => "metrics",
            Self::Start {} => "start",
            Self::Library {
                library: Library::Test,
            } => "starttest",
            Self::Library {
                library: Library::Nas,
            } => "startnas",
            Self::Stop {} => "stop",
            Self::Restart {} => "restart",
            Self::Deploy { .. } => "deploy",
            Self::PluginStatus {} | Self::Archive {} | Self::Restore {} | Self::Install { .. } => {
                "status"
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    ok: bool,
    message: String,
}

fn perform(destination: &str, args: &[OsString]) -> Result<Reply> {
    let endpoint = crate::client::Role::Desktop.resolve(destination)?;
    let (request, bundle) = match args {
        [op, batch, mode] if op == "clean-tracks" && (mode == "--dry-run" || mode == "--apply") => {
            (
                Request::CleanTracks {
                    batch: batch.to_str().ok_or("invalid batch")?.into(),
                    apply: mode == "--apply",
                },
                None,
            )
        }
        [op, rest @ ..] if op == "test-tracks" => (
            Request::Tracks {
                options: crate::tracks::Options::parse(rest)?,
            },
            None,
        ),
        [op] if op == "metrics" => (Request::Metrics {}, None),
        [op] if op == "status" => (Request::Status {}, None),
        [op, flag, value] if (op == "start" || op == "restart") && flag == "--library" => (
            Request::Library {
                library: Library::parse(value)?,
            },
            None,
        ),
        [op] if op == "start" => (Request::Start {}, None),
        [op] if op == "stop" => (Request::Stop {}, None),
        [op] if op == "restart" => (Request::Restart {}, None),
        [op, action] if op == "plugin" && action == "status" => (Request::PluginStatus {}, None),
        [op, action] if op == "plugin" && action == "archive" => (Request::Archive {}, None),
        [op, action] if op == "plugin" && action == "restore" => (Request::Restore {}, None),
        [op, action, version] if op == "plugin" && (action == "install" || action == "select") => {
            let tag = version.to_str().ok_or("invalid version")?;
            let (signed, dir) = if action == "select" {
                release::prepared(tag)?
            } else {
                release::cached(tag)?
            };
            let hashes = bundle::write_files(&dir, io::sink())?;
            (Request::Install { signed, hashes }, Some(dir))
        }
        [op, report, path] if op == "deploy" => {
            let job = transport::verified(Path::new(report))?;
            let dir = Path::new(path);
            stage::check(dir, true)?;
            if job.plugin_sha256.as_ref() != Some(&bundle::write_files(dir, io::sink())?) {
                return Err("unverified desktop bundle".into());
            }
            (Request::Deploy { job }, Some(dir.to_owned()))
        }
        _ => return Err("invalid desktop action".into()),
    };
    let reply: Reply = quic::exchange(
        endpoint.addr,
        &endpoint.identity,
        |mut input, mut output| {
            send(&mut output, &request)?;
            if let Some(dir) = bundle {
                bundle::write_files(&dir, &mut output)?;
            }
            drop(output);
            receive(&mut input)
        },
    )?;
    if !reply.ok {
        return Err(reply.message.into());
    }
    Ok(reply)
}

pub fn restart(destination: &str) -> Result<()> {
    perform(destination, &["restart".into()])?;
    Ok(())
}

pub fn metrics(destination: &str) -> Result<crate::monitor::Sample> {
    let reply = perform(destination, &["metrics".into()])?;
    Ok(serde_json::from_str(&reply.message)?)
}

pub fn status(destination: &str) -> Result<Reply> {
    perform(destination, &["status".into()])
}

pub fn client(destination: &str, args: &[OsString]) -> Result<()> {
    let reply = perform(destination, args)?;
    if args
        .first()
        .is_some_and(|op| op == "plugin" || op == "test-tracks" || op == "clean-tracks")
    {
        println!(
            "{}",
            serde_json::from_str::<serde_json::Value>(&reply.message)?
        );
    } else {
        println!("{}", serde_json::to_string(&reply)?);
    }
    Ok(())
}

pub fn worker(root: &Path) -> Result<()> {
    let reply = match execute(root, io::stdin().lock()) {
        Ok(message) => Reply { ok: true, message },
        Err(e) => Reply {
            ok: false,
            message: e.to_string(),
        },
    };
    send(&mut io::stdout().lock(), &reply)
}

fn execute(root: &Path, mut input: impl Read) -> Result<String> {
    let request: Request = receive(&mut input)?;
    stage::check_ancestors(root)?;
    stage::check(root, true)?;
    stage::check(&root.join("MusicBee.exe"), false)?;
    let staging = tempfile::tempdir()?;
    let pin = if let Request::Deploy { job } = &request {
        lifecycle::validate_job(&job.id)?;
        if !job.passed {
            return Err("failed verification".into());
        }
        let hashes = job.plugin_sha256.as_ref().ok_or("missing plugin hashes")?;
        bundle::import(&mut input, hashes, staging.path())?;
        let report = serde_json::to_vec(&request)?;
        fs::write(staging.path().join("report.json"), &report)?;
        Some(format!("{:x}", Sha256::digest(report)))
    } else {
        None
    };
    if let Request::Install { signed, hashes } = &request {
        bundle::import(&mut input, hashes, staging.path())?;
        signed.check(staging.path())?;
    }
    if input.read(&mut [0])? != 0 {
        return Err("unexpected desktop payload".into());
    }
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".mbrc-desktop.lock"))?;
    lock.try_lock().map_err(|_| "desktop busy")?;
    if let Request::CleanTracks { batch, apply } = &request {
        return crate::tracks::cleanup::clean(root, batch, *apply, || {
            Ok(run_player(root, "status", "api", staging.path(), None)? == "stopped")
        });
    }
    if let Request::Tracks { options } = &request {
        options.validate()?;
        if options.import
            && (plugin::State::load(root)?.mode() != "api"
                || run_player(root, "checktracks", "api", staging.path(), None)? != "ready")
        {
            return Err("import requires a running v6 player".into());
        }
        let batch = crate::tracks::create(root, options, true)?;
        let album = batch
            .file_name()
            .unwrap()
            .to_str()
            .ok_or("invalid batch name")?;
        if options.import {
            let action = if options.preset.is_some() {
                "waitpreset"
            } else {
                "waittracks"
            };
            let reply = run_player(root, action, "api", &batch, None);
            if !reply.is_ok_and(|text| crate::tracks::confirmed(&text, album, options)) {
                return Err(format!("batch {album} created, import or genre not confirmed. Check the monitored folder before retrying").into());
            }
        }
        return Ok(options.report(album).to_string());
    }
    if matches!(request, Request::Stop {}) {
        return run_player(root, "stop", "api", staging.path(), None);
    }
    let state = plugin::State::load(root)?;
    let player =
        |action: &str, mode: &str| run_player(root, action, mode, staging.path(), pin.as_deref());
    match &request {
        Request::PluginStatus {} => {
            let mut status = player("status", state.mode())?;
            if state.mode() == "legacy"
                && status.starts_with("ready pid=")
                && !legacy_ready(&player("metrics", state.mode())?)?
            {
                status = status.replacen("ready ", "unresponsive ", 1);
            }
            state.status(root, status)
        }
        Request::Archive {} => plugin::switch(root, &state, plugin::Change::Archive, player),
        Request::Restore {} => plugin::switch(root, &state, plugin::Change::Restore, player),
        Request::Install { signed, hashes } => plugin::switch(
            root,
            &state,
            plugin::Change::Install(&signed.tag, staging.path(), hashes),
            player,
        ),
        Request::Deploy { .. } if state.managed() => {
            Err("restore the archived plugin before deploying a development build".into())
        }
        Request::Library { library } => {
            if state.managed() {
                state.validate(root)?;
            }
            let directory = library.directory(root)?;
            run_player(root, request.name(), state.mode(), &directory, None)
        }
        Request::Start {} | Request::Restart {} if state.managed() => {
            state.validate(root)?;
            player(request.name(), state.mode())
        }
        _ => player(request.name(), state.mode()),
    }
}

fn legacy_ready(reply: &str) -> Result<bool> {
    Ok(matches!(
        serde_json::from_str::<crate::monitor::Sample>(reply)?,
        crate::monitor::Sample::Running {
            api_ms: Some(_),
            ..
        }
    ))
}

fn run_player(
    root: &Path,
    action: &str,
    mode: &str,
    directory: &Path,
    pin: Option<&str>,
) -> Result<String> {
    let exe = env::current_exe()?;
    let script = exe
        .parent()
        .ok_or("missing installation directory")?
        .join("scripts/desktop-action.ps1");
    stage::check(&script, false)?;
    let system = env::var_os("SystemRoot").ok_or("Windows desktop required")?;
    let mut command =
        Command::new(Path::new(&system).join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .arg("-PortableRoot")
        .arg(root)
        .arg("-Action")
        .arg(action)
        .arg("-Mode")
        .arg(mode);
    if matches!(action, "starttest" | "startnas") {
        command.arg("-LibraryDirectory").arg(directory);
    }
    if matches!(action, "waittracks" | "waitpreset") {
        command.arg("-Bundle").arg(directory);
    }
    if let Some(pin) = pin {
        command
            .arg("-Bundle")
            .arg(directory)
            .arg("-ReportSha256")
            .arg(pin);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.stdin(Stdio::null()).output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(format!("{}{}", stdout, String::from_utf8_lossy(&output.stderr)).into());
    }
    if action == "metrics" {
        return crate::monitor::probe(stdout.trim(), mode);
    }
    if matches!(action, "start" | "restart" | "starttest" | "startnas") {
        if !stdout.trim().starts_with("ready pid=") {
            return Err("MusicBee stopped during startup".into());
        }
        if mode == "legacy" {
            let reply = run_player(root, "metrics", mode, directory, None)?;
            if !legacy_ready(&reply)? {
                return Err("legacy handshake failed".into());
            }
        }
    }
    Ok(stdout.trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_only_prepared_libraries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Portable MusicBee");
        fs::create_dir(&root).unwrap();
        for (alias, folder, action) in [
            ("test", "TestData/TestLibrary", "starttest"),
            ("nas", "Library", "startnas"),
        ] {
            let library = Library::parse(alias.as_ref()).unwrap();
            let request = Request::Library { library };
            let json = serde_json::to_string(&request).unwrap();
            assert_eq!(
                serde_json::from_str::<Request>(&json).unwrap().name(),
                action
            );
            let dir = root.join(folder);
            fs::create_dir_all(&dir).unwrap();
            assert!(library.directory(&root).is_err());
            fs::write(dir.join("MusicBeeLibrary.mbl"), b"fixture").unwrap();
            assert_eq!(library.directory(&root).unwrap(), dir);
        }
        assert!(Library::parse("../Library".as_ref()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_library_database() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("Library")).unwrap();
        fs::write(root.join("other"), b"fixture").unwrap();
        std::os::unix::fs::symlink(root.join("other"), root.join("Library/MusicBeeLibrary.mbl"))
            .unwrap();
        assert!(Library::Nas.directory(root).is_err());
    }

    #[test]
    fn rejects_commands_paths_and_build_operations() {
        for value in [
            r#"{"action":"tracks","options":{"count":1,"import":false,"path":"other"}}"#,
            r#"{"action":"shell"}"#,
            r#"{"action":"library","library":"../Library"}"#,
            r#"{"action":"library","library":"test","path":"other"}"#,
            r#"{"action":"starttest"}"#,
            r#"{"action":"start","path":"other"}"#,
            r#"{"version":4,"check":true}"#,
            r#"{"action":"deploy"}"#,
            r#"{"action":"restore","path":"other"}"#,
            r#"{"action":"archive","files":[]}"#,
            r#"{"action":"install","url":"https://example.org"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(value).is_err());
        }
    }
}
