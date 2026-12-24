use crate::{Tree, bundle, lifecycle::Active, stage::Result};
use command_group::CommandGroup;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

const ARTIFACT: &str = "build/bin/plugin/Release/net48/mb_remote.dll";

#[derive(Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    stages: Vec<Stage>,
    artifact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_sha256: Option<bundle::Hashes>,
    pub passed: bool,
}

#[derive(Serialize, Deserialize)]
struct Stage {
    name: String,
    duration_ms: u64,
    exit_code: Option<i32>,
    timed_out: bool,
    #[serde(default)]
    cancelled: bool,
    tests: Option<Counts>,
}

#[derive(Default, Serialize, Deserialize)]
struct Counts {
    passed: u64,
    failed: u64,
    skipped: u64,
}

impl Counts {
    fn record(&mut self, stage: &str, line: &str) {
        let line = line.trim();
        if stage == "rust" && line.starts_with("test result: ") {
            let fields: Vec<_> = line.split_whitespace().collect();
            for pair in fields.windows(2) {
                let Ok(n) = pair[0].parse::<u64>() else {
                    continue;
                };
                match pair[1] {
                    "passed;" => self.passed = self.passed.saturating_add(n),
                    "failed;" => self.failed = self.failed.saturating_add(n),
                    "ignored;" => self.skipped = self.skipped.saturating_add(n),
                    _ => {}
                }
            }
        }
        if stage == "csharp"
            && let Some((key, value)) = line.split_once(':')
            && let Ok(n) = value.trim().parse()
        {
            match key {
                "succeeded" => self.passed = n,
                "failed" => self.failed = n,
                "skipped" => self.skipped = n,
                _ => {}
            }
        }
    }
}

fn logs(reader: impl Read, stage: &str) -> io::Result<Counts> {
    let mut reader = BufReader::new(reader);
    let mut counts = Counts::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.by_ref().take(65536).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let _ = io::stderr().write_all(&line);
        counts.record(stage, &String::from_utf8_lossy(&line));
    }
    Ok(counts)
}

fn execute(
    mut command: Command,
    name: &'static str,
    limit: Duration,
    active: Option<&Active>,
) -> Result<Stage> {
    let start = Instant::now();
    if active.is_some_and(Active::cancelled) {
        return Ok(Stage {
            name: name.into(),
            duration_ms: 0,
            exit_code: None,
            timed_out: false,
            cancelled: true,
            tests: None,
        });
    }
    eprintln!("Running {name}");
    let mut group = command.stdin(Stdio::null()).stdout(Stdio::piped()).group();
    #[cfg(windows)]
    group.kill_on_drop(true);
    let mut child = group
        .spawn()
        .map_err(|e| format!("cannot start {name}: {e}"))?;
    let stdout = child.inner().stdout.take().unwrap();
    let reader = thread::spawn(move || logs(stdout, name));
    let mut timed_out = false;
    let mut cancelled = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        cancelled = active.is_some_and(Active::cancelled);
        if cancelled || start.elapsed() >= limit {
            timed_out = !cancelled;
            child.kill()?;
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(100));
    };
    drop(child);
    let tests = if timed_out || cancelled {
        None
    } else {
        let counts = reader.join().map_err(|_| "log reader failed")??;
        (name != "build").then_some(counts)
    };
    Ok(Stage {
        name: name.into(),
        duration_ms: start.elapsed().as_millis() as u64,
        exit_code: status.code(),
        timed_out,
        cancelled,
        tests,
    })
}

pub fn run(root: &Path, profile: &Path, snapshot: &Path, tree: &Tree) -> Result<Job> {
    let dir = tempfile::Builder::new().prefix("job-").tempdir_in(root)?;
    let id = dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    crate::lifecycle::track(
        root,
        snapshot
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("missing generation")?,
        Some(&id),
    )?;
    for path in tree.keys() {
        let dest = dir.path().join(path);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(snapshot.join(path), dest)?;
    }
    for name in bundle::FILES {
        if dir.path().join(bundle::DIRECTORY).join(name).try_exists()? {
            return Err("pre-existing Release artifact".into());
        }
    }
    let path = dir.keep();
    let active = Active::start(root, &id)?;
    let mut job = Job {
        id,
        stages: vec![],
        artifact: None,
        plugin_sha256: None,
        passed: false,
    };
    let mut built = None;
    for name in ["build", "rust", "csharp"] {
        #[cfg(windows)]
        let mut command = {
            let system = std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?;
            let mut cmd = Command::new(
                Path::new(&system).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
            );
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(profile)
            .arg("-Stage");
            cmd
        };
        #[cfg(not(windows))]
        let mut command = Command::new(profile);
        command.arg(name).current_dir(&path).env(
            "CARGO_BUILD_BUILD_DIR",
            std::path::absolute(root)?.join("cargo-cache"),
        );
        let stage = execute(command, name, Duration::from_secs(1800), Some(&active))?;
        let ok = stage.exit_code == Some(0) && !stage.timed_out && !stage.cancelled;
        job.stages.push(stage);
        if !ok {
            return Ok(job);
        }
        if name == "build" {
            built = match bundle::export(&path, io::sink()) {
                Ok(hashes) => Some(hashes),
                Err(e) => {
                    eprintln!("missing Release artifact: {e}");
                    return Ok(job);
                }
            };
        }
    }
    if Some(bundle::export(&path, io::sink())?) != built {
        return Err("plugin changed during verification".into());
    }
    if active.finish()? {
        job.plugin_sha256 = built;
        job.artifact = Some(format!("{}/{ARTIFACT}", job.id));
        job.passed = true;
    } else if let Some(last) = job.stages.last_mut() {
        last.cancelled = true;
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_test_summaries() {
        let mut rust = Counts::default();
        rust.record("rust","test result: FAILED. 14 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.02s\r\n");
        assert_eq!((rust.passed, rust.failed, rust.skipped), (14, 1, 2));
        let mut managed = Counts::default();
        for line in ["  succeeded: 90\r\n", "  failed: 1", "  skipped: 3"] {
            managed.record("csharp", line);
        }
        assert_eq!(
            (managed.passed, managed.failed, managed.skipped),
            (90, 1, 3)
        );
    }

    #[test]
    fn cancellation_stops_process_tree() {
        let root = tempfile::tempdir().unwrap();
        let active = Active::start(root.path(), "job-test01").unwrap();
        #[cfg(windows)]
        let mut cmd = Command::new("powershell.exe");
        #[cfg(windows)]
        cmd.args(["-NoProfile","-NonInteractive","-Command","powershell -NoProfile -Command \"Set-Content ready ok; Start-Sleep -Seconds 2; Set-Content late bad\""]);
        #[cfg(unix)]
        let mut cmd = Command::new("sh");
        #[cfg(unix)]
        cmd.args(["-c", "(touch ready; sleep 2; touch late) & wait"]);
        cmd.current_dir(root.path());
        let path = root.path().to_owned();
        let cancel = thread::spawn(move || {
            for _ in 0..200 {
                if path.join("ready").exists() {
                    crate::lifecycle::cancel(&path, "job-test01").unwrap();
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!()
        });
        let result = execute(cmd, "build", Duration::from_secs(12), Some(&active)).unwrap();
        cancel.join().unwrap();
        assert!(result.cancelled);
        assert!(!result.timed_out);
        thread::sleep(Duration::from_millis(2200));
        assert!(!root.path().join("late").exists());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_stops_stage() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let stage = execute(cmd, "rust", Duration::from_millis(10), None).unwrap();
        assert!(stage.timed_out);
        assert!(stage.tests.is_none());
        assert_ne!(stage.exit_code, Some(0));
    }
}
