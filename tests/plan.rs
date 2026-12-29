use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::{TempDir, tempdir};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("stable"), "1").unwrap();
    fs::write(root.join("removed"), "2").unwrap();
    fs::write(root.join("changed"), "3").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    fs::remove_file(root.join("removed")).unwrap();
    fs::write(root.join("new file"), "44").unwrap();
    fs::write(root.join("changed"), "5").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "target"]);
    fs::write(root.join("stable"), "dirty").unwrap();
    fs::write(root.join("untracked"), "6").unwrap();
    dir
}

fn runner(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
        .arg("plan")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}

fn plan(root: &Path, args: &[&str]) -> Value {
    let output = runner(root, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn full_snapshot_excludes_working_tree_edits() {
    let dir = fixture();
    let result = plan(dir.path(), &[]);
    assert_eq!(result["write_bytes"], 4);
    assert_eq!(result["write"].as_object().unwrap().len(), 3);
    assert_eq!(result["write"]["stable"]["bytes"], 1);
    assert!(result["base"].is_null());
}

#[test]
fn delta_is_deterministic_and_lists_removals() {
    let dir = fixture();
    let args = ["--from", "HEAD~1"];
    let result = plan(dir.path(), &args);
    assert_eq!(result["remove"], json!(["removed"]));
    assert_eq!(result["write_bytes"], 3);
    assert_eq!(result["write"]["new file"]["bytes"], 2);
    assert_eq!(result["write"]["changed"]["bytes"], 1);
    assert_eq!(result, plan(dir.path(), &["HEAD", "--from", "HEAD~1"]));
}

#[test]
fn identical_commits_produce_empty_delta() {
    let dir = fixture();
    let result = plan(dir.path(), &["HEAD~1", "--from", "HEAD~1"]);
    assert_eq!(result["write"], json!({}));
    assert_eq!(result["remove"], json!([]));
}

#[test]
fn invalid_requests_emit_no_plan() {
    let dir = fixture();
    for arg in ["missing", "--from", "--help", "HEAD:stable"] {
        let output = runner(dir.path(), &[arg]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}

fn stage(repo: &Path, store: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
        .arg("stage")
        .arg(repo)
        .arg(store)
        .args(args)
        .output()
        .unwrap()
}

fn staged(repo: &Path, store: &Path, args: &[&str]) -> (std::path::PathBuf, Value) {
    let output = stage(repo, store, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let pointer: Value =
        serde_json::from_slice(&fs::read(store.join("current.json")).unwrap()).unwrap();
    assert_eq!(report["generation"], pointer["generation"]);
    (store.join(report["generation"].as_str().unwrap()), report)
}

#[test]
fn incremental_matches_clean_and_preserves_base() {
    let repo = fixture();
    let store = tempdir().unwrap();
    let clean = tempdir().unwrap();
    let (base, _) = staged(repo.path(), store.path(), &["HEAD~1"]);
    let (delta, report) = staged(repo.path(), store.path(), &["--from", "HEAD~1"]);
    assert_eq!(report["reused"], 1);
    assert_eq!(report["written"], 2);
    let (full, _) = staged(repo.path(), clean.path(), &[]);
    assert_eq!(fs::read(delta.join("stable")).unwrap(), b"1");
    assert_eq!(fs::read_dir(&delta).unwrap().count(), 3);
    for entry in fs::read_dir(full).unwrap() {
        let entry = entry.unwrap();
        assert_eq!(
            fs::read(entry.path()).unwrap(),
            fs::read(delta.join(entry.file_name())).unwrap()
        );
    }
    assert!(base.join("removed").exists());
    let (_, fallback) = staged(repo.path(), store.path(), &["--from", "HEAD~1"]);
    assert_eq!(fallback["reused"], 0);
}

#[test]
fn failed_delta_does_not_publish_partial_tree() {
    let repo = fixture();
    let store = tempdir().unwrap();
    let (base, _) = staged(repo.path(), store.path(), &["HEAD~1"]);
    let pointer = store.path().join("current.json");
    let before = fs::read(&pointer).unwrap();
    fs::write(base.join("stable"), "X").unwrap();
    let output = stage(repo.path(), store.path(), &["--from", "HEAD~1"]);
    assert!(!output.status.success());
    assert_eq!(before, fs::read(pointer).unwrap());
    assert_eq!(fs::read(base.join("changed")).unwrap(), b"3");
    staged(repo.path(), store.path(), &[]);
}

#[cfg(unix)]
fn remote(repo: &Path, root: &Path, action: &str, target: &str, profile: Option<&Path>) -> Output {
    let dir = tempdir().unwrap();
    let server = dir.path().join("server");
    let client = dir.path().join("client");
    let sh = identity(&server, "server");
    let ch = identity(&client, "client");
    assert!(enroll(&server, &client, &ch));
    assert!(enroll(&client, &server, &sh));
    let runner = env!("CARGO_BIN_EXE_mbrc-runner");
    let mut cmd = Command::new(runner);
    cmd.env("STORE", root)
        .args(["quic-listen", "127.0.0.1:0"])
        .arg(server)
        .arg(root);
    if let Some(script) = profile {
        cmd.arg("--profile").arg(script);
    }
    let (_listener, addr) = listen(&mut cmd);
    Command::new(runner)
        .env("MBRC_QUIC_IDENTITY", client)
        .arg(action)
        .arg(repo)
        .args([&addr, target])
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn sync_over_quic_reuses_only_verified_content() {
    let repo = fixture();
    let root = tempdir().unwrap();
    let run = |target: &str| remote(repo.path(), root.path(), "sync", target, None);
    let sync = |target: &str| {
        let output = run(target);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(sync("HEAD~1")["written"], 3);
    let delta = sync("HEAD");
    assert_eq!(delta["written"], 2);
    assert_eq!(delta["reused"], 1);
    let snapshots = root.path().join("snapshots");
    let path = snapshots.join(delta["generation"].as_str().unwrap());
    assert_eq!(fs::read(path.join("stable")).unwrap(), b"1");
    assert!(!path.join("removed").exists());
    let pointer = snapshots.join("current.json");
    let before = fs::read(&pointer).unwrap();
    fs::write(path.join("stable"), "X").unwrap();
    assert!(!run("HEAD").status.success());
    assert_eq!(before, fs::read(pointer).unwrap());
    fs::write(path.join("stable"), "1").unwrap();
    assert_eq!(sync("HEAD")["written"], 0);
}

#[test]
fn rejects_non_quic_destinations() {
    let output = Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
        .args(["sync", "nonexistent-repository", "old-worker"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected quic://ip:port"));
}

#[cfg(unix)]
#[test]
fn verify_requires_operator_profile_and_isolates_jobs() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture();
    let root = tempdir().unwrap();
    let operator = tempdir().unwrap();
    let profile = operator.path().join("profile");
    let run = |profile: Option<&Path>| remote(repo.path(), root.path(), "verify", "HEAD", profile);
    assert!(!run(None).status.success());
    assert!(!root.path().join("snapshots").exists());
    fs::write(
        &profile,
        r#"#!/bin/sh
set -eu
case "$1" in
build)
    test "$CARGO_BUILD_BUILD_DIR" = "$STORE/cargo-cache"
    test "$(cat stable)" = 1
    echo dirty > stable
    mkdir -p build/bin/plugin/Release/net48
    echo core > build/bin/plugin/Release/net48/mbrc_core.dll
    echo helper > build/bin/plugin/Release/net48/mbrc-helper.exe
    echo plugin > build/bin/plugin/Release/net48/mb_remote.dll ;;
rust)
    test "$(cat stable)" = dirty
    echo 'test result: ok. 4 passed; 0 failed; 1 ignored;'
    echo 'test result: ok. 2 passed; 0 failed; 0 ignored;' ;;
csharp)
    echo '  succeeded: 12'
    echo '  skipped: 3' ;;
*) exit 7 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o700)).unwrap();
    let output = run(Some(&profile));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let job = &report["job"];
    assert_eq!(job["passed"], true);
    assert_eq!(
        job["stages"][1]["tests"],
        json!({"passed":6,"failed":0,"skipped":1})
    );
    assert_eq!(job["stages"][2]["tests"]["passed"], 12);
    assert!(
        root.path()
            .join(job["artifact"].as_str().unwrap())
            .is_file()
    );
    assert_eq!(
        fs::read(
            root.path()
                .join("snapshots")
                .join(report["generation"].as_str().unwrap())
                .join("stable")
        )
        .unwrap(),
        b"1"
    );
    let report_path = operator.path().join("report.json");
    fs::write(&report_path, &output.stdout).unwrap();
    let downloads = tempdir().unwrap();
    let fetch = |profile: Option<&Path>| {
        remote(
            &report_path,
            root.path(),
            "fetch",
            downloads.path().to_str().unwrap(),
            profile,
        )
    };
    assert!(!fetch(None).status.success());
    let fetched = fetch(Some(&profile));
    assert!(
        fetched.status.success(),
        "{}",
        String::from_utf8_lossy(&fetched.stderr)
    );
    let dir = String::from_utf8(fetched.stdout).unwrap();
    let path = Path::new(dir.trim());
    assert_eq!(
        fs::read_to_string(path.join("mbrc-helper.exe")).unwrap(),
        "helper\n"
    );
    assert_eq!(
        fs::read_to_string(path.join("mbrc_core.dll")).unwrap(),
        "core\n"
    );
    assert_eq!(
        fs::read_to_string(path.join("mb_remote.dll")).unwrap(),
        "plugin\n"
    );
    let helper = root
        .path()
        .join(job["artifact"].as_str().unwrap())
        .with_file_name("mbrc-helper.exe");
    fs::write(&helper, "changed").unwrap();
    assert!(!fetch(Some(&profile)).status.success());
    fs::write(&helper, "helper\n").unwrap();
    assert!(run(Some(&profile)).status.success());
    assert!(!fetch(Some(&profile)).status.success());
    assert_eq!(fs::read_dir(downloads.path()).unwrap().count(), 1);
    fs::write(&profile, "#!/bin/sh\nexit 9\n").unwrap();
    let output = run(Some(&profile));
    assert!(!output.status.success());
    let fail: Value = serde_json::from_slice(&output.stdout).unwrap();
    fs::write(&report_path, &output.stdout).unwrap();
    assert!(!fetch(Some(&profile)).status.success());
    assert_ne!(fail["job"]["id"], job["id"]);
    assert_eq!(fail["job"]["stages"].as_array().unwrap().len(), 1);
    assert_eq!(fail["job"]["stages"][0]["exit_code"], 9);
    fs::write(&profile, "#!/bin/sh\nexit 0\n").unwrap();
    let output = run(Some(&profile));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing Release artifact"));
}

struct Listener(std::process::Child);

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn identity(root: &Path, role: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
        .arg("quic-init")
        .arg(root)
        .arg(role)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn enroll(root: &Path, peer: &Path, hash: &str) -> bool {
    Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
        .arg("quic-enroll")
        .arg(root)
        .arg(peer.join("identity.der"))
        .arg(hash)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn quic_requires_mutual_enrollment_and_honors_revocation() {
    exercise_quic(false);
}

#[test]
fn broker_requires_distinct_pairs_and_forwards_worker_operations() {
    exercise_quic(true);
}

fn exercise_quic(brokered: bool) {
    #[cfg(unix)]
    use std::io::{BufRead, BufReader};
    #[cfg(unix)]
    use std::process::Stdio;
    let runner = env!("CARGO_BIN_EXE_mbrc-runner");
    let repo = fixture();
    let dir = tempdir().unwrap();
    let server = dir.path().join("server");
    let client = dir.path().join("client");
    let outsider = dir.path().join("outsider");
    let store = tempdir().unwrap();
    let server_hash = identity(&server, "server");
    let client_hash = identity(&client, "client");
    identity(&outsider, "client");
    assert!(!enroll(&server, &outsider, &client_hash));
    assert!(enroll(&server, &client, &client_hash));
    assert!(enroll(&client, &server, &server_hash));
    assert!(enroll(&outsider, &server, &server_hash));
    let mut start = Command::new(if brokered {
        env!("CARGO_BIN_EXE_mbrc-builder")
    } else {
        runner
    });
    start
        .args(["quic-listen", "127.0.0.1:0"])
        .arg(if brokered {
            dir.path().join("builder")
        } else {
            server.clone()
        })
        .arg(store.path());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.path().join("profile");
        fs::write(&script, "#!/bin/sh\necho stage-started\nsleep 30\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        start.arg("--profile").arg(script);
    }
    let mut broker = None;
    if brokered {
        let local = dir.path().join("local");
        let builder = dir.path().join("builder");
        let local_hash = identity(&local, "client");
        let builder_hash = identity(&builder, "server");
        assert!(enroll(&local, &builder, &builder_hash));
        assert!(enroll(&builder, &local, &local_hash));
    }
    let (_listener, mut addr) = listen(&mut start);
    if brokered {
        let local = dir.path().join("local");
        let backend = addr.strip_prefix("quic://").unwrap();
        let launch = |target: &str, id: &Path| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_mbrc-broker"));
            cmd.args(["quic-broker", "127.0.0.1:0"])
                .arg(&server)
                .arg(target)
                .arg(id);
            cmd
        };
        assert!(
            !launch("192.0.2.1:44334", &local)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!launch(backend, &client).output().unwrap().status.success());
        let (process, broker_addr) = listen(&mut launch(backend, &local));
        broker = Some(process);
        assert!(
            !Command::new(runner)
                .env("MBRC_QUIC_IDENTITY", &client)
                .args(["check", &addr])
                .output()
                .unwrap()
                .status
                .success()
        );
        addr = broker_addr;
    }
    let _broker = broker;
    let sync = |dir: &Path, to: &str| {
        Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", dir)
            .arg("sync")
            .arg(repo.path())
            .args([&addr, to])
            .output()
            .unwrap()
    };
    let check = |dir: &Path| {
        Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", dir)
            .args(["check", &addr])
            .output()
            .unwrap()
    };
    assert!(!check(&outsider).status.success());
    let result = check(&client);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let usage = Command::new(runner)
        .env("MBRC_QUIC_IDENTITY", &client)
        .args(["cache", &addr])
        .output()
        .unwrap();
    assert!(
        usage.status.success(),
        "{}",
        String::from_utf8_lossy(&usage.stderr)
    );
    let bytes: Value = serde_json::from_slice(&usage.stdout).unwrap();
    assert_eq!(bytes["cargo_bytes"], 0);
    assert!(bytes["available_bytes"].as_u64().unwrap() > 0);
    let mut status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["worker"], env!("CARGO_PKG_VERSION"));
    assert_eq!(status["verification_enabled"], cfg!(unix));
    assert!(status["available_bytes"].is_u64());
    assert_eq!(status["cargo_bytes"], 0);
    status.as_object_mut().unwrap().remove("available_bytes");
    status.as_object_mut().unwrap().remove("cargo_bytes");
    let home = tempdir().unwrap();
    let config = home.path().join(".config/mbrc-runner");
    let saved = config.join("client");
    fs::create_dir_all(&saved).unwrap();
    for file in ["identity.der", "identity.key", "peer.der"] {
        fs::copy(client.join(file), saved.join(file)).unwrap();
    }
    let settings = format!(
        "export MBRC_QUIC_IDENTITY=\"$HOME/.config/mbrc-runner/client\"\nexport MBRC_DESTINATION=\"{addr}\"\n"
    );
    fs::write(config.join("quic.env"), &settings).unwrap();
    let diagnose = || {
        Command::new(runner)
            .env("HOME", home.path())
            .env_remove("MBRC_QUIC_IDENTITY")
            .arg("doctor")
            .output()
            .unwrap()
    };
    let diagnosis = diagnose();
    assert!(
        diagnosis.status.success(),
        "{}",
        String::from_utf8_lossy(&diagnosis.stderr)
    );
    let report: Value = serde_json::from_slice(&diagnosis.stdout).unwrap();
    assert_eq!(report["build"], status);
    assert!(report["desktop"].is_null());
    fs::write(config.join("desktop.env"), "invalid").unwrap();
    let invalid = diagnose();
    assert!(!invalid.status.success());
    let report: Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(report["build"], status);
    assert!(report["desktop"]["error"].is_string());
    assert_eq!(
        fs::read_to_string(config.join("quic.env")).unwrap(),
        settings
    );
    assert!(!sync(&outsider, "HEAD").status.success());
    assert_eq!(store.path().read_dir().unwrap().count(), 0);
    for (to, count) in [("HEAD~1", 3), ("HEAD", 2), ("HEAD", 0)] {
        let output = sync(&client, to);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["written"],
            count
        );
    }
    let clean = |identity: &Path| {
        Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", identity)
            .args(["cache", &addr, "--clean"])
            .output()
            .unwrap()
    };
    let cache = store.path().join("cargo-cache");
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("object"), b"cached").unwrap();
    let preview = Command::new(runner)
        .env("MBRC_QUIC_IDENTITY", &client)
        .args(["clean", &addr, "--dry-run"])
        .output()
        .unwrap();
    assert!(preview.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&preview.stdout).unwrap()["logical_bytes_to_remove"],
        6
    );
    assert_eq!(fs::read(cache.join("object")).unwrap(), b"cached");
    assert!(!clean(&outsider).status.success());
    assert!(cache.exists());
    #[cfg(windows)]
    assert!(!clean(&client).status.success());
    #[cfg(unix)]
    {
        let mut job = Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", &client)
            .arg("verify")
            .arg(repo.path())
            .arg(&addr)
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut events = BufReader::new(job.stderr.take().unwrap()).lines();
        let event = events.next().unwrap().unwrap();
        let id = event.strip_prefix("Job ").unwrap();
        assert_eq!(events.next().unwrap().unwrap(), "Running build");
        assert_eq!(events.next().unwrap().unwrap(), "stage-started");
        assert!(!clean(&client).status.success());
        assert!(cache.join("object").is_file());
        let cancel = Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", &client)
            .arg("cancel")
            .arg(&addr)
            .arg(id)
            .output()
            .unwrap();
        assert!(
            cancel.status.success(),
            "{}",
            String::from_utf8_lossy(&cancel.stderr)
        );
        let result = job.wait_with_output().unwrap();
        assert!(!result.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stdout).unwrap()["job"]["stages"][0]["cancelled"],
            true
        );
        fs::write(
            dir.path().join("profile"),
            r#"#!/bin/sh
set -eu
if test "$1" = build; then
    out=build/bin/plugin/Release/net48
    mkdir -p "$out"
    echo plugin > "$out/mb_remote.dll"
    echo core > "$out/mbrc_core.dll"
    head -c 262144 /dev/zero > "$out/mbrc-helper.exe"
fi
"#,
        )
        .unwrap();
        let cleaned = Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", &client)
            .args(["clean", &addr])
            .output()
            .unwrap();
        assert!(
            cleaned.status.success(),
            "{}",
            String::from_utf8_lossy(&cleaned.stderr)
        );
        let report: Value = serde_json::from_slice(&cleaned.stdout).unwrap();
        assert_eq!(report["logical_bytes_removed"], 6);
        assert!(report["reclaimed_bytes"].is_u64());
        assert_eq!(report["before"]["cargo_bytes"], 6);
        assert_eq!(report["after"]["cargo_bytes"], 0);
        assert!(!cache.exists());
        let verified = Command::new(runner)
            .env("MBRC_QUIC_IDENTITY", &client)
            .arg("verify")
            .arg(repo.path())
            .arg(&addr)
            .output()
            .unwrap();
        assert!(
            verified.status.success(),
            "{}",
            String::from_utf8_lossy(&verified.stderr)
        );
        let report = dir.path().join("report.json");
        fs::write(&report, verified.stdout).unwrap();
        let fetch = |identity: &Path| {
            Command::new(runner)
                .env("MBRC_QUIC_IDENTITY", identity)
                .arg("fetch")
                .arg(&report)
                .arg(&addr)
                .arg(dir.path())
                .output()
                .unwrap()
        };
        assert!(!fetch(&outsider).status.success());
        let fetched = fetch(&client);
        assert!(
            fetched.status.success(),
            "{}",
            String::from_utf8_lossy(&fetched.stderr)
        );
        assert_eq!(
            Path::new(String::from_utf8(fetched.stdout).unwrap().trim())
                .join("mbrc-helper.exe")
                .metadata()
                .unwrap()
                .len(),
            262144
        );
    }
    assert!(
        Command::new(runner)
            .arg("quic-revoke")
            .arg(&server)
            .status()
            .unwrap()
            .success()
    );
    assert!(!check(&client).status.success());
    assert!(!sync(&client, "HEAD").status.success());
}

fn listen(start: &mut Command) -> (Listener, String) {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut listener = Listener(start.stderr(Stdio::piped()).spawn().unwrap());
    let mut logs = BufReader::new(listener.0.stderr.as_mut().unwrap());
    let mut line = String::new();
    logs.read_line(&mut line).unwrap();
    let addr = format!(
        "quic://{}",
        line.trim()
            .strip_prefix("Listening on ")
            .unwrap_or_else(|| panic!("{line}"))
    );
    (listener, addr)
}

#[test]
fn expired_client_cannot_publish_even_when_enrolled() {
    use sha2::{Digest, Sha256};
    let dir = tempdir().unwrap();
    let server = dir.path().join("server");
    let client = dir.path().join("client");
    let server_hash = identity(&server, "server");
    fs::create_dir(&client).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(vec!["client.mbrc.invalid".into()]).unwrap();
    params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(2);
    params.not_after = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
    let cert = params.self_signed(&key).unwrap();
    fs::write(client.join("identity.key"), key.serialize_der()).unwrap();
    fs::write(client.join("identity.der"), cert.der()).unwrap();
    let hash = format!("{:x}", Sha256::digest(cert.der()));
    assert!(enroll(&client, &server, &server_hash));
    assert!(enroll(&server, &client, &hash));
    let store = tempdir().unwrap();
    let repo = fixture();
    let runner = env!("CARGO_BIN_EXE_mbrc-runner");
    let (_listener, addr) = listen(
        Command::new(runner)
            .args(["quic-listen", "127.0.0.1:0"])
            .arg(&server)
            .arg(store.path()),
    );
    let output = Command::new(runner)
        .env("MBRC_QUIC_IDENTITY", &client)
        .arg("sync")
        .arg(repo.path())
        .arg(addr)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(store.path().read_dir().unwrap().count(), 0);
}

#[test]
fn version_matches_package() {
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            concat!("mbrc-runner ", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn pairing_requires_confirmed_matching_roles_and_preserves_existing_trust() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Write;
    use std::process::Stdio;
    let root = tempdir().unwrap();
    let client = root.path().join("client");
    let server = root.path().join("server");
    let other = root.path().join("other");
    identity(&server, "server");
    identity(&client, "client");
    identity(&other, "client");
    let pair = |local: &Path, role: &str, peer: &Path, answer: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mbrc-runner"))
            .arg("pair")
            .arg(local)
            .arg(role)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let data = STANDARD.encode(fs::read(peer.join("identity.der")).unwrap());
        let _ = writeln!(child.stdin.take().unwrap(), "{data}\n{answer}");
        child.wait_with_output().unwrap()
    };
    assert!(!pair(&client, "client", &server, "no").status.success());
    assert!(!pair(&client, "client", &other, "trust").status.success());
    assert!(!client.join("peer.der").exists());
    let a = pair(&client, "client", &server, "trust");
    let b = pair(&server, "server", &client, "trust");
    assert!(a.status.success(), "{}", String::from_utf8_lossy(&a.stderr));
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert_eq!(a.stderr, b.stderr);
    assert_eq!(
        STANDARD
            .decode(String::from_utf8(a.stdout).unwrap().trim())
            .unwrap(),
        fs::read(client.join("identity.der")).unwrap()
    );
    assert!(!pair(&server, "server", &other, "trust").status.success());
    assert_eq!(
        fs::read(server.join("peer.der")).unwrap(),
        fs::read(client.join("identity.der")).unwrap()
    );
}

#[test]
fn desktop_rejects_build_clients_and_worker_requests() {
    let dir = tempdir().unwrap();
    let root = tempdir().unwrap();
    fs::write(root.path().join("MusicBee.exe"), "synthetic").unwrap();
    let server = dir.path().join("server");
    let client = dir.path().join("desktop");
    let builder = dir.path().join("builder");
    let sh = identity(&server, "server");
    let ch = identity(&client, "client");
    identity(&builder, "client");
    assert!(enroll(&server, &client, &ch));
    assert!(enroll(&client, &server, &sh));
    assert!(enroll(&builder, &server, &sh));
    let runner = env!("CARGO_BIN_EXE_mbrc-runner");
    let (_listener, addr) = listen(
        Command::new(env!("CARGO_BIN_EXE_mbrc-desktop"))
            .args(["quic-desktop", "127.0.0.1:0"])
            .arg(&server)
            .arg(root.path()),
    );
    let status = |id: &Path| {
        Command::new(runner)
            .env("MBRC_DESKTOP_IDENTITY", id)
            .args(["desktop", &addr, "status"])
            .output()
            .unwrap()
    };
    assert!(!status(&builder).status.success());
    assert!(!root.path().join(".mbrc-desktop.lock").exists());
    let check = Command::new(runner)
        .env("MBRC_QUIC_IDENTITY", &client)
        .args(["check", &addr])
        .output()
        .unwrap();
    assert!(!check.status.success());
    assert!(!root.path().join(".mbrc-desktop.lock").exists());
    assert!(!status(&client).status.success());
    assert!(root.path().join(".mbrc-desktop.lock").is_file());
    let config = dir.path().join(".config/mbrc-runner");
    let saved = config.join("client");
    fs::create_dir_all(&saved).unwrap();
    for file in ["identity.der", "identity.key", "peer.der"] {
        fs::copy(client.join(file), saved.join(file)).unwrap();
    }
    fs::write(config.join("desktop.env"),format!("export MBRC_DESKTOP_IDENTITY=\"$HOME/.config/mbrc-runner/client\"\nexport MBRC_DESKTOP_DESTINATION=\"{addr}\"\n")).unwrap();
    let result = Command::new(runner)
        .env("HOME", dir.path())
        .args(["test-tracks", "@desktop", "2", "--genre", "Synth Pop"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["imported"], false);
    assert_eq!(report["count"], 2);
    let batch = root
        .path()
        .join("TestData")
        .join(report["batch"].as_str().unwrap());
    assert_eq!(batch.read_dir().unwrap().count(), 2);
    let bytes = fs::read(batch.join("MBRC Synthetic 01 - Silence 6s.wav")).unwrap();
    assert!(bytes.windows(9).any(|s| s == b"Synth Pop"));
    let mp3 = Command::new(runner)
        .env("HOME", dir.path())
        .args(["desktop", "@desktop", "test-tracks", "1", "--format", "mp3"])
        .output()
        .unwrap();
    assert!(
        mp3.status.success(),
        "{}",
        String::from_utf8_lossy(&mp3.stderr)
    );
    let tagged: Value = serde_json::from_slice(&mp3.stdout).unwrap();
    assert_eq!(tagged["format"], "mp3");
    assert_eq!(report["format"], "wav");
    assert!(
        root.path()
            .join("TestData")
            .join(tagged["batch"].as_str().unwrap())
            .join("MBRC Synthetic 01 - Silence 6s.mp3")
            .is_file()
    );
    let preset = Command::new(runner)
        .env("HOME", dir.path())
        .args(["test-tracks", "@desktop", "--preset", "v2"])
        .output()
        .unwrap();
    assert!(
        preset.status.success(),
        "{}",
        String::from_utf8_lossy(&preset.stderr)
    );
    let matrix: Value = serde_json::from_slice(&preset.stdout).unwrap();
    assert_eq!(matrix["fixtures"].as_array().unwrap().len(), 8);
    let tracks = root
        .path()
        .join("TestData")
        .join(matrix["batch"].as_str().unwrap());
    assert_eq!(tracks.read_dir().unwrap().count(), 8);
    let request = |identity: &Path, flag: &str| {
        Command::new(runner)
            .env("MBRC_DESKTOP_IDENTITY", identity)
            .args(["desktop", &addr, "test-tracks", flag])
            .output()
            .unwrap()
    };
    assert!(!request(&builder, "1").status.success());
    assert!(!request(&client, "--import").status.success());
    assert_eq!(root.path().join("TestData").read_dir().unwrap().count(), 3);
    let clean = |identity: &Path, id: &str, flag: &str| {
        Command::new(runner)
            .env("MBRC_DESKTOP_IDENTITY", identity)
            .args(["desktop", &addr, "clean-tracks", id, flag])
            .output()
            .unwrap()
    };
    let id = matrix["batch"].as_str().unwrap();
    assert!(!clean(&builder, id, "--apply").status.success());
    assert!(!clean(&client, "../TestData", "--apply").status.success());
    assert!(!clean(&client, id, "--all").status.success());
    let preview = clean(&client, id, "--dry-run");
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["count"], 8);
    assert_eq!(tracks.read_dir().unwrap().count(), 8);
    let applied = clean(&client, id, "--apply");
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert!(!tracks.exists());
    assert!(batch.exists());
    assert_eq!(root.path().join("TestData").read_dir().unwrap().count(), 2);
    assert!(!clean(&client, id, "--apply").status.success());
}

#[test]
fn dedicated_roles_reject_unrelated_commands() {
    for exe in [
        env!("CARGO_BIN_EXE_mbrc-broker"),
        env!("CARGO_BIN_EXE_mbrc-builder"),
        env!("CARGO_BIN_EXE_mbrc-desktop"),
        env!("CARGO_BIN_EXE_mbrc-worker"),
    ] {
        let out = Command::new(exe).arg("doctor").output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("unsupported command"));
    }
}
