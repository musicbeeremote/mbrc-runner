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
