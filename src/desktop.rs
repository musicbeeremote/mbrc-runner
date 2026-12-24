use crate::{
    bundle, lifecycle, quic,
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

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Status {},
    Metrics {},
    Start {},
    Stop {},
    Restart {},
    Deploy { job: Job },
}

impl Request {
    fn name(&self) -> &'static str {
        match self {
            Self::Status {} => "status",
            Self::Metrics {} => "metrics",
            Self::Start {} => "start",
            Self::Stop {} => "stop",
            Self::Restart {} => "restart",
            Self::Deploy { .. } => "deploy",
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
        [op] if op == "metrics" => (Request::Metrics {}, None),
        [op] if op == "status" => (Request::Status {}, None),
        [op] if op == "start" => (Request::Start {}, None),
        [op] if op == "stop" => (Request::Stop {}, None),
        [op] if op == "restart" => (Request::Restart {}, None),
        [op, report, path] if op == "deploy" => {
            let job = transport::verified(Path::new(report))?;
            let dir = Path::new(path);
            stage::check(dir, true)?;
            if job.plugin_sha256.as_ref() != Some(&bundle::write_files(dir, io::sink())?) {
                return Err("unverified desktop bundle".into());
            }
            (Request::Deploy { job }, Some(dir))
        }
        _ => return Err("invalid desktop action".into()),
    };
    let reply: Reply = quic::exchange(
        endpoint.addr,
        &endpoint.identity,
        |mut input, mut output| {
            send(&mut output, &request)?;
            if let Some(dir) = bundle {
                bundle::write_files(dir, &mut output)?;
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
    println!("{}", serde_json::to_string(&perform(destination, args)?)?);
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
    if input.read(&mut [0])? != 0 {
        return Err("unexpected desktop payload".into());
    }
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".mbrc-desktop.lock"))?;
    lock.try_lock().map_err(|_| "desktop busy")?;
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
        .arg(request.name());
    if let Some(pin) = pin {
        command
            .arg("-Bundle")
            .arg(staging.path())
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
    if matches!(request, Request::Metrics {}) {
        return crate::monitor::probe(stdout.trim());
    }
    Ok(stdout.trim().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_commands_paths_and_build_operations() {
        for value in [
            r#"{"action":"shell"}"#,
            r#"{"action":"start","path":"other"}"#,
            r#"{"version":4,"check":true}"#,
            r#"{"action":"deploy"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(value).is_err());
        }
    }
}
