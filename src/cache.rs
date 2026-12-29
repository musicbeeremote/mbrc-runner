use crate::{
    Tree,
    stage::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

const GIB: u64 = 1 << 30;

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub available_bytes: u64,
    pub cargo_bytes: u64,
    pub limit_bytes: u64,
    pub reserve_bytes: u64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Shortage {
    pub available_bytes: u64,
    pub required_bytes: u64,
}

fn available(root: &Path) -> Result<u64> {
    #[cfg(windows)]
    {
        Ok(mbrc_win32::available(root)?)
    }
    #[cfg(unix)]
    {
        let info = rustix::fs::statvfs(root)?;
        Ok(info.f_bavail.saturating_mul(info.f_frsize))
    }
}

fn size(path: &Path) -> Result<u64> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        other => other?,
    };
    let mut dirs = vec![path.to_owned()];
    let mut total = 0u64;
    while let Some(dir) = dirs.pop() {
        stage::check(&dir, true)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                dirs.push(path)
            } else if entry.file_type()?.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(total)
}

fn gib(name: &str, value: &str) -> Result<u64> {
    if name == "MBRC_CACHE_LIMIT_GIB" && value == "unlimited" {
        return Ok(u64::MAX);
    }
    if value.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = value.parse::<u64>()
        && n > 0
        && let Some(bytes) = n.checked_mul(GIB)
    {
        return Ok(bytes);
    }
    Err(format!("invalid {name}").into())
}

fn setting(name: &str, default: u64) -> Result<u64> {
    match std::env::var(name) {
        Ok(value) => gib(name, &value),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(e.into()),
    }
}

pub fn inspect(root: &Path) -> Result<Usage> {
    Ok(Usage {
        available_bytes: available(root)?,
        cargo_bytes: size(&root.join("cargo-cache"))?,
        limit_bytes: setting("MBRC_CACHE_LIMIT_GIB", 8 * GIB)?,
        reserve_bytes: setting(
            "MBRC_MIN_FREE_GIB",
            if cfg!(windows) { 4 * GIB } else { 64 << 20 },
        )?,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cleanup {
    pub before: Usage,
    pub after: Usage,
}

pub fn clean(root: &Path) -> Result<Cleanup> {
    let before = inspect(root)?;
    let dir = root.join("cargo-cache");
    if dir.try_exists()? {
        stage::check(&dir, true)?;
        fs::remove_dir_all(dir)?;
    }
    let after = inspect(root)?;
    Ok(Cleanup { before, after })
}

fn stale(dir: &Path, cutoff: std::time::SystemTime) -> Result<bool> {
    let mut dirs = vec![dir.to_owned()];
    while let Some(path) = dirs.pop() {
        stage::check(&path, true)?;
        if path.symlink_metadata()?.modified()? > cutoff {
            return Ok(false);
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path())
            } else if !entry.file_type()?.is_file() || entry.metadata()?.modified()? > cutoff {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn reclaim(root: &Path, usage: &Usage, required: u64) -> Result<()> {
    reclaim_at(root, usage, required, std::time::SystemTime::now())
}

fn reclaim_at(root: &Path, usage: &Usage, required: u64, now: std::time::SystemTime) -> Result<()> {
    if usage.cargo_bytes == 0
        || (usage.cargo_bytes <= usage.limit_bytes && usage.available_bytes >= required)
    {
        return Ok(());
    }
    let cache = root.join("cargo-cache");
    stage::check(&cache, true)?;
    let mut profiles = vec![cache.clone()];
    for entry in fs::read_dir(&cache)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            stage::check(&entry.path(), true)?;
            profiles.push(entry.path());
        }
    }
    let cutoff = now
        .checked_sub(std::time::Duration::from_secs(7 * 86400))
        .ok_or("invalid clock")?;
    let mut candidates = Vec::new();
    let mut fallback = Vec::new();
    let mut remaining = usage.cargo_bytes;
    for base in profiles {
        for profile in ["debug", "release", "plugin"] {
            let path = base.join(profile);
            let incremental = path.join("incremental");
            if stage::check(&path, true).is_err() || stage::check(&incremental, true).is_err() {
                continue;
            }
            for entry in fs::read_dir(&incremental)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() && stale(&entry.path(), cutoff)? {
                    candidates.push((entry.metadata()?.modified()?, entry.path()));
                }
            }
            fallback.push(incremental);
        }
    }
    candidates.sort();
    for incremental in candidates.into_iter().map(|(_, path)| path).chain(fallback) {
        let bytes = size(&incremental)?;
        if bytes > 0 {
            fs::remove_dir_all(&incremental)?;
            remaining = remaining.saturating_sub(bytes);
            eprintln!("Cleared {bytes} logical bytes of incremental build data");
            if remaining <= usage.limit_bytes && available(root)? >= required {
                return Ok(());
            }
        }
    }
    fs::remove_dir_all(cache)?;
    eprintln!("Cleared {remaining} logical bytes of Cargo intermediates");
    Ok(())
}

fn footprint(tree: &Tree) -> u64 {
    tree.values()
        .map(|file| file.bytes.next_multiple_of(4096) + 4096)
        .sum()
}

pub fn make_room(root: &Path, tree: &Tree) -> Result<u64> {
    let usage = inspect(root)?;
    let required = usage
        .reserve_bytes
        .checked_add(2 * footprint(tree))
        .ok_or("build reserve overflow")?;
    reclaim(root, &usage, required)?;
    Ok(required)
}

pub fn prepare(root: &Path, tree: &Tree, verify: bool) -> Result<Option<Shortage>> {
    let required_bytes = if verify {
        make_room(root, tree)?
    } else {
        footprint(tree) + (64 << 20)
    };
    let available_bytes = available(root)?;
    Ok((available_bytes < required_bytes).then_some(Shortage {
        available_bytes,
        required_bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_disk_settings() {
        for value in ["", "0", "-1", "+2", "2.5", "unlimited", "17179869184"] {
            assert!(gib("reserve", value).is_err());
        }
        assert_eq!(gib("MBRC_CACHE_LIMIT_GIB", "unlimited").unwrap(), u64::MAX);
        assert_eq!(gib("reserve", "4").unwrap(), 4 * GIB);
    }

    #[test]
    fn stale_incremental_groups_go_before_recent_work() {
        use std::time::{Duration, SystemTime};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let base = root.join("cargo-cache/debug/incremental");
        for group in ["old", "recent"] {
            fs::create_dir_all(base.join(group)).unwrap();
            fs::write(base.join(group).join("artifact"), "abc").unwrap();
        }
        let now = SystemTime::now() + Duration::from_secs(8 * 86400);
        fs::File::options()
            .write(true)
            .open(base.join("recent/artifact"))
            .unwrap()
            .set_modified(now)
            .unwrap();
        let mut usage = inspect(root).unwrap();
        usage.limit_bytes = 3;
        reclaim_at(root, &usage, 1, now).unwrap();
        assert!(!base.join("old").exists());
        assert_eq!(size(&base).unwrap(), 3);
    }

    #[test]
    fn budget_and_pressure_only_remove_intermediates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["job-abc123", "snapshots", "cargo-cache", "tools"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("data"), b"abc").unwrap();
        }
        let mut stats = inspect(root).unwrap();
        assert_eq!(stats.cargo_bytes, 3);
        stats.available_bytes = 10;
        stats.limit_bytes = 3;
        reclaim(root, &stats, 10).unwrap();
        assert_eq!(size(&root.join("cargo-cache")).unwrap(), 3);
        reclaim(root, &stats, 11).unwrap();
        assert!(!root.join("cargo-cache").exists());
        fs::create_dir(root.join("cargo-cache")).unwrap();
        fs::write(root.join("cargo-cache/data"), b"abc").unwrap();
        stats.limit_bytes = 2;
        reclaim(root, &stats, 1).unwrap();
        assert!(!root.join("cargo-cache").exists());
        for name in ["job-abc123", "snapshots", "tools"] {
            assert_eq!(size(&root.join(name)).unwrap(), 3);
        }
    }
    #[test]
    fn drops_incremental_state_before_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["debug", "release", "plugin"] {
            let profile = root.join("cargo-cache/i686-pc-windows-msvc").join(name);
            fs::create_dir_all(profile.join("incremental")).unwrap();
            fs::write(profile.join("incremental/partial"), b"abc").unwrap();
            fs::write(profile.join("dep"), b"keep").unwrap();
            let mut stats = inspect(root).unwrap();
            stats.limit_bytes = 4;
            reclaim(root, &stats, 1).unwrap();
            assert_eq!(fs::read(profile.join("dep")).unwrap(), b"keep");
            assert!(!profile.join("incremental").exists());
            fs::remove_dir_all(profile).unwrap();
        }
    }
    #[cfg(unix)]
    #[test]
    fn ignores_nested_links_without_following_them() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let cache = root.path().join("cargo-cache");
        fs::create_dir_all(cache.join("debug")).unwrap();
        fs::write(cache.join("data"), b"abc").unwrap();
        fs::write(external.path().join("keep"), "keep").unwrap();
        for link in ["linked", "release", "debug/incremental"] {
            symlink(external.path(), cache.join(link)).unwrap();
        }
        symlink("missing", cache.join("dangling")).unwrap();
        let mut stats = inspect(root.path()).unwrap();
        assert_eq!(stats.cargo_bytes, 3);
        stats.limit_bytes = 2;
        reclaim(root.path(), &stats, 1).unwrap();
        assert!(!cache.exists());
        assert!(external.path().join("keep").exists());
    }
    #[cfg(unix)]
    #[test]
    fn refuses_redirected_cache_root() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fs::write(external.path().join("keep"), "keep").unwrap();
        std::os::unix::fs::symlink(external.path(), root.path().join("cargo-cache")).unwrap();
        assert!(prepare(root.path(), &Tree::new(), true).is_err());
        assert!(clean(root.path()).is_err());
        assert_eq!(fs::read(external.path().join("keep")).unwrap(), b"keep");
        assert!(external.path().join("keep").exists());
    }
}
