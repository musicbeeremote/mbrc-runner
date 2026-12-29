use crate::{release, stage::Result};
use minisign_verify::{PublicKey, Signature};
use std::process::Command;

const ACTIVE: &str = include_str!("../release/keys/active");
const KEYS: [(&str, &str); 3] = [
    ("release-1", include_str!("../release/keys/release-1.pub")),
    ("release-2", include_str!("../release/keys/release-2.pub")),
    ("release-3", include_str!("../release/keys/release-3.pub")),
];

fn download(route: &str, name: &str, limit: usize) -> Result<Vec<u8>> {
    #[cfg(windows)]
    let curl =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("missing system root")?)
            .join("System32/curl.exe");
    #[cfg(not(windows))]
    let curl = "curl";
    let output = Command::new(curl)
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-filesize",
            &limit.to_string(),
            "--max-time",
            "120",
        ])
        .arg(format!(
            "https://github.com/musicbeeremote/mbrc-runner/releases/{route}/{name}"
        ))
        .output()?;
    if !output.status.success() || output.stdout.len() > limit {
        return Err(format!("cannot retrieve runner {name}").into());
    }
    Ok(output.stdout)
}

fn number(version: &str) -> Result<Vec<u32>> {
    let tag = format!("v{version}");
    Ok(release::version(&tag)?
        .split('.')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?)
}

fn validate(current: &str, candidate: &str, checksums: &str) -> Result<bool> {
    let new = number(candidate)?;
    let installed = number(current)?;
    if new < installed {
        return Err("signed runner release is older than the installed version".into());
    }
    let mut lines = checksums.lines();
    for suffix in [
        "linux-x86_64.tar.gz",
        "windows-x86_64-setup.exe",
        "windows-x86_64.zip",
    ] {
        let (hash, file) = lines
            .next()
            .and_then(|line| line.split_once("  "))
            .ok_or("missing runner checksum")?;
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || file != format!("mbrc-runner-{candidate}-{suffix}")
        {
            return Err("unexpected runner checksum entry".into());
        }
    }
    if lines.next().is_some() {
        return Err("extra runner checksum entry".into());
    }
    Ok(new > installed)
}

fn verified(sums: &[u8], signature: &[u8]) -> Result<String> {
    let (_, key) = KEYS
        .iter()
        .find(|(name, _)| *name == ACTIVE.trim())
        .ok_or("unknown runner signer")?;
    let signature = Signature::decode(std::str::from_utf8(signature)?)?;
    PublicKey::decode(key)?.verify(sums, &signature, false)?;
    Ok(signature
        .trusted_comment()
        .strip_prefix("mbrc-runner ")
        .ok_or("invalid runner signing context")?
        .to_owned())
}

const CURRENT: &str = env!("CARGO_PKG_VERSION");

fn previous(path: &std::path::Path, current: &str) -> Result<String> {
    let old = std::fs::read_to_string(path).map_err(|_| "no previous runner release recorded")?;
    let old = old.trim();
    if number(old)? >= number(current)? {
        return Err("invalid rollback version".into());
    }
    Ok(old.to_owned())
}

fn discover(rollback: Option<&str>) -> Result<(String, String)> {
    let route = rollback.map_or_else(
        || "latest/download".to_string(),
        |v| format!("download/v{v}"),
    );
    let sums = download(&route, "SHA256SUMS", 16384)?;
    let candidate = verified(&sums, &download(&route, "SHA256SUMS.minisig", 16384)?)?;
    let text = std::str::from_utf8(&sums)?;
    validate(rollback.unwrap_or(CURRENT), &candidate, text)?;
    if rollback.is_some_and(|v| v != candidate) {
        return Err("rollback release mismatch".into());
    }
    Ok((candidate, text.to_owned()))
}

pub fn check() -> Result<()> {
    let (candidate, _) = discover(None)?;
    println!(
        "{}",
        serde_json::json!({"current":CURRENT,"latest":candidate,"update_available":candidate!=CURRENT,"signer":ACTIVE.trim()})
    );
    Ok(())
}

#[cfg(unix)]
pub fn install(rollback: bool) -> Result<()> {
    use std::{fs, io::Write, path::PathBuf};
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("missing HOME")?);
    let target = home.join(".local/bin/mbrc-runner");
    if std::env::current_exe()? != target {
        return Err("updates require the ~/.local/bin installation".into());
    }
    let state = home.join(".local/state/mbrc-runner");
    fs::create_dir_all(&state)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.join("update.lock"))?;
    lock.try_lock().map_err(|_| "another update is running")?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let running = fs::metadata("/proc/self/exe")?;
        let installed = fs::symlink_metadata(&target)?;
        if (running.dev(), running.ino()) != (installed.dev(), installed.ino()) {
            return Err("installation changed".into());
        }
    }
    let receipt = state.join("previous-version");
    let old = rollback.then(|| previous(&receipt, CURRENT)).transpose()?;
    let (candidate, sums) = discover(old.as_deref())?;
    if candidate == CURRENT {
        println!("Already running {CURRENT}");
        return Ok(());
    }
    let work = tempfile::tempdir()?;
    fs::write(work.path().join("expected-sums"), sums)?;
    let keys = work.path().join("release/keys");
    fs::create_dir_all(&keys)?;
    fs::write(keys.join("active"), ACTIVE)?;
    for (name, key) in KEYS {
        fs::write(keys.join(format!("{name}.pub")), key)?;
    }
    let script = work.path().join("scripts/install-linux.sh");
    fs::create_dir(work.path().join("scripts"))?;
    fs::write(&script, include_bytes!("../scripts/install-linux.sh"))?;
    let mut record = tempfile::NamedTempFile::new_in(&state)?;
    writeln!(record, "{CURRENT}")?;
    if !Command::new("bash")
        .env("MBRC_EXPECTED_SUMS", work.path().join("expected-sums"))
        .arg(script)
        .arg(format!("v{candidate}"))
        .status()?
        .success()
    {
        return Err("verified installation failed".into());
    }
    record.persist(receipt)?;
    Ok(())
}

#[cfg(any(windows, test))]
fn verify_installer(sums: &str, bytes: &[u8]) -> Result<String> {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(bytes));
    if sums
        .lines()
        .nth(1)
        .and_then(|line| line.split_once("  "))
        .map(|pair| pair.0)
        != Some(&digest)
    {
        return Err("installer checksum mismatch".into());
    }
    Ok(digest)
}

#[cfg(windows)]
pub fn stage(rollback: bool) -> Result<()> {
    use std::{fs, io::Write};
    let exe = std::env::current_exe()?;
    let receipt = exe
        .parent()
        .ok_or("missing installation directory")?
        .join("previous-version");
    let old = rollback.then(|| previous(&receipt, CURRENT)).transpose()?;
    let (version, sums) = discover(old.as_deref())?;
    if version == CURRENT {
        return Err("already up to date".into());
    }
    let name = format!("mbrc-runner-{version}-windows-x86_64-setup.exe");
    let bytes = download(&format!("download/v{version}"), &name, 128 * 1024 * 1024)?;
    let digest = verify_installer(&sums, &bytes)?;
    fs::File::create_new("runner-setup.exe")?.write_all(&bytes)?;
    println!(
        "{}",
        serde_json::json!({"version":version,"sha256":digest,"current":CURRENT})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_and_installer_require_exact_inputs() {
        use sha2::{Digest, Sha256};
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("receipt");
        assert!(previous(&path, "1.0.0").is_err());
        for v in ["1.0.0", "1.1.0", "../evil", "0.1.0 extra"] {
            std::fs::write(&path, v).unwrap();
            assert!(previous(&path, "1.0.0").is_err());
        }
        std::fs::write(&path, "0.9.9\n").unwrap();
        assert_eq!(previous(&path, "1.0.0").unwrap(), "0.9.9");
        let sums = format!("linux\n{:x}  setup", Sha256::digest(b"installer"));
        assert!(verify_installer(&sums, b"installer").is_ok());
        assert!(verify_installer(&sums, b"changed").is_err());
    }
    #[test]
    fn compares_numeric_versions_and_rejects_mixed_packages() {
        let hash = "a".repeat(64);
        let sums = format!(
            "{hash}  mbrc-runner-0.10.0-linux-x86_64.tar.gz\n{hash}  mbrc-runner-0.10.0-windows-x86_64-setup.exe\n{hash}  mbrc-runner-0.10.0-windows-x86_64.zip\n"
        );
        assert!(validate("0.9.9", "0.10.0", &sums).unwrap());
        assert!(!validate("0.10.0", "0.10.0", &sums).unwrap());
        assert!(validate("1.0.0", "0.10.0", &sums).is_err());
        assert!(validate("0.6.0", "0.10.0", &sums.replacen("0.10.0", "0.7.0", 1)).is_err());
        assert!(validate("0.6.0", "0.10.0", &sums.repeat(2)).is_err());
        assert!(validate("0.6.0", "0.10.0-beta", &sums).is_err());
        assert!(verified(sums.as_bytes(), b"unsigned").is_err());
    }
}
