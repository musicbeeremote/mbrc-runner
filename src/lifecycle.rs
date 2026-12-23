use crate::stage::{self, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn valid(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

pub fn validate_job(id: &str) -> Result<()> {
    if !valid(id, "job-") {
        return Err("invalid job ID".into());
    }
    Ok(())
}

pub struct Active {
    running: PathBuf,
    cancelled: PathBuf,
}

impl Active {
    pub fn start(root: &Path, id: &str) -> Result<Self> {
        validate_job(id)?;
        let running = root.join(format!("running-{id}"));
        let cancelled = root.join(format!("cancel-{id}"));
        fs::File::create_new(&running)?;
        let marker = Self { running, cancelled };
        eprintln!("Job {id}");
        Ok(marker)
    }

    pub fn finish(&self) -> Result<bool> {
        match fs::remove_file(&self.running) {
            Ok(()) => Ok(true),
            Err(_) if self.cancelled() => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.exists()
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.running);
        let _ = fs::remove_file(&self.cancelled);
    }
}

pub fn cancel(root: &Path, id: &str) -> Result<()> {
    validate_job(id)?;
    let running = root.join(format!("running-{id}"));
    let cancelled = root.join(format!("cancel-{id}"));
    fs::rename(running, cancelled).map_err(|_| "job is not running")?;
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    jobs: Vec<String>,
    snapshots: Vec<String>,
    successful: Option<String>,
}

pub fn latest_success(root: &Path, id: &str) -> Result<()> {
    validate_job(id)?;
    let path = root.join("history.json");
    stage::check(&path, false)?;
    let history: History = serde_json::from_reader(fs::File::open(path)?)?;
    if history.successful.as_deref() != Some(id) {
        return Err("job is not the latest successful verification".into());
    }
    Ok(())
}

fn trim(root: &Path, entries: &mut Vec<String>, prefix: &str, keep: Option<&str>) -> Result<()> {
    if entries.iter().any(|id| !valid(id, prefix)) {
        return Err("invalid retention entry".into());
    }
    stage::check(root, true)?;
    let mut index = 0;
    while index + 2 < entries.len() {
        let id = &entries[index];
        if Some(id.as_str()) == keep {
            index += 1;
            continue;
        }
        let path = root.join(id);
        if path.try_exists()? {
            stage::check(&path, true)?;
            fs::remove_dir_all(path)?;
        }
        entries.remove(index);
    }
    Ok(())
}

pub fn record(root: &Path, generation: &str, job: Option<(&str, bool)>) -> Result<()> {
    let path = root.join("history.json");
    let mut history: History = if path.try_exists()? {
        stage::check(&path, false)?;
        serde_json::from_reader(fs::File::open(&path)?)?
    } else {
        History::default()
    };
    history.snapshots.retain(|id| id != generation);
    history.snapshots.push(generation.into());
    if let Some((id, passed)) = job {
        history.jobs.retain(|entry| entry != id);
        history.jobs.push(id.into());
        if passed {
            history.successful = Some(id.into());
        }
    }
    trim(
        &root.join("snapshots"),
        &mut history.snapshots,
        "snapshot-",
        None,
    )?;
    trim(
        root,
        &mut history.jobs,
        "job-",
        history.successful.as_deref(),
    )?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temp, &history)?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_two_recent_generations_and_last_passed_job() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = root.join("snapshots");
        fs::create_dir(&store).unwrap();
        for other in ["cargo-cache", "job-legacy", "snapshots/snapshot-legacy"] {
            fs::create_dir(root.join(other)).unwrap();
        }
        for i in 1..=5 {
            let generation = format!("snapshot-{i:06}");
            let job = format!("job-{i:06}");
            fs::create_dir(root.join(&job)).unwrap();
            fs::create_dir(store.join(&generation)).unwrap();
            record(root, &generation, Some((&job, i == 1 || i == 5))).unwrap();
            assert!(root.join(&job).exists());
            assert!(store.join(&generation).exists());
            if i == 4 {
                assert!(root.join("job-000001").exists());
                assert!(!root.join("job-000002").exists());
            }
        }
        assert!(!root.join("job-000001").exists());
        assert!(!store.join("snapshot-000003").exists());
        for kept in [
            "job-000004",
            "snapshots/snapshot-000004",
            "job-legacy",
            "cargo-cache",
            "snapshots/snapshot-legacy",
        ] {
            assert!(root.join(kept).exists());
        }
    }

    #[test]
    fn refuses_invalid_history_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = vec!["../bad".into(), "job-123456".into(), "job-abcdef".into()];
        assert!(trim(dir.path(), &mut entries, "job-", None).is_err());
    }

    #[test]
    fn cancellation_targets_only_a_running_job() {
        let root = tempfile::tempdir().unwrap();
        let active = Active::start(root.path(), "job-ABC123").unwrap();
        for id in ["../bad", "job-ABC124", "job-abcdef/../../foo"] {
            assert!(cancel(root.path(), id).is_err());
        }
        assert!(!active.cancelled());
        cancel(root.path(), "job-ABC123").unwrap();
        assert!(!active.finish().unwrap());
        drop(active);
        assert!(cancel(root.path(), "job-ABC123").is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
