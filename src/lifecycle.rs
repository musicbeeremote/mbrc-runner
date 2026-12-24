use crate::stage::{self, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn valid(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

pub fn valid_generation(id: &str) -> bool {
    valid(id, "snapshot-")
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

fn discard(root: &Path, id: &str) -> Result<()> {
    stage::check(root, true)?;
    let path = root.join(id);
    if path.try_exists()? {
        stage::check(&path, true)?;
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn trim(root: &Path, entries: &mut Vec<String>, keep: Option<&str>) {
    let mut index = 0;
    while index + 2 < entries.len() {
        let id = &entries[index];
        if Some(id.as_str()) == keep {
            index += 1;
            continue;
        }
        if let Err(error) = discard(root, id) {
            eprintln!("retention postponed for {id}: {error}");
            index += 1;
            continue;
        }
        entries.remove(index);
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    generation: String,
    job: Option<String>,
}

fn read_history(root: &Path) -> Result<History> {
    let path = root.join("history.json");
    if !path.try_exists()? {
        return Ok(History::default());
    }
    stage::check(&path, false)?;
    let history: History = serde_json::from_reader(fs::File::open(path)?)?;
    if history.snapshots.iter().any(|id| !valid_generation(id))
        || history.jobs.iter().any(|id| !valid(id, "job-"))
    {
        return Err("invalid retention entry".into());
    }
    Ok(history)
}

fn write_history(root: &Path, history: &History) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temp, history).map_err(std::io::Error::from)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join("history.json"))
        .map_err(|e| e.error)?;
    Ok(())
}

fn interrupted<'a>(root: &Path, job: Option<&'a str>) -> Result<Option<&'a str>> {
    let Some(id) = job else {
        return Ok(None);
    };
    for name in ["running", "cancel"] {
        let marker = root.join(format!("{name}-{id}"));
        if marker.try_exists()? {
            stage::check(&marker, false)?;
            fs::remove_file(marker)?;
        }
    }
    let dir = root.join(id);
    if !dir.try_exists()? {
        return Ok(None);
    }
    stage::check(&dir, true)?;
    Ok(Some(id))
}

pub fn track(root: &Path, generation: &str, job: Option<&str>) -> Result<()> {
    if !valid_generation(generation) {
        return Err("invalid snapshot ID".into());
    }
    if let Some(id) = job {
        validate_job(id)?;
    }
    let pending = Pending {
        generation: generation.into(),
        job: job.map(String::from),
    };
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temp, &pending)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join("pending.json"))?;
    Ok(())
}

pub fn complete(root: &Path) -> Result<()> {
    fs::remove_file(root.join("pending.json"))?;
    Ok(())
}

pub fn recover(root: &Path) -> Result<()> {
    let path = root.join("pending.json");
    if !path.try_exists()? {
        return Ok(());
    }
    stage::check(&path, false)?;
    let Pending { generation, job } = serde_json::from_reader(fs::File::open(path)?)?;
    if !valid_generation(&generation) {
        return Err("invalid pending generation".into());
    }
    if let Some(id) = &job {
        validate_job(id)?;
    }
    let store = root.join("snapshots");
    let pointer = store.join("current.json");
    let published = if pointer.try_exists()? {
        stage::worker_current(&store)?
            .is_some_and(|current| current.generation.eq_ignore_ascii_case(&generation))
    } else {
        false
    };
    let snapshot = store.join(&generation);
    if published {
        stage::check(&snapshot, true)?;
    } else if snapshot.try_exists()? {
        stage::check(&store, true)?;
        stage::check(&snapshot, true)?;
        if job.is_some()
            || read_history(root)?
                .snapshots
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&generation))
        {
            return Err("pending generation conflicts with worker history".into());
        }
        fs::remove_dir_all(snapshot)?;
    }
    let job = interrupted(root, job.as_deref())?;
    if published || job.is_some() {
        update(
            root,
            published.then_some(generation.as_str()),
            job.map(|id| (id, false)),
        )?;
    }
    complete(root)
}

pub fn record(root: &Path, generation: &str, job: Option<(&str, bool)>) -> Result<()> {
    update(root, Some(generation), job)
}

fn update(root: &Path, generation: Option<&str>, job: Option<(&str, bool)>) -> Result<()> {
    let mut history = read_history(root)?;
    if let Some(generation) = generation {
        history.snapshots.retain(|id| id != generation);
        history.snapshots.push(generation.into());
    }
    if let Some((id, passed)) = job {
        history.jobs.retain(|entry| entry != id);
        history.jobs.push(id.into());
        if passed {
            history.successful = Some(id.into());
        }
    }
    write_history(root, &history)?;
    let recorded = (history.snapshots.len(), history.jobs.len());
    if generation.is_some() {
        trim(&root.join("snapshots"), &mut history.snapshots, None);
    }
    trim(root, &mut history.jobs, history.successful.as_deref());
    if recorded != (history.snapshots.len(), history.jobs.len())
        && let Err(error) = write_history(root, &history)
    {
        eprintln!("retention history not updated: {error}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_only_tracked_partial_transfers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = root.join("snapshots");
        fs::create_dir(&store).unwrap();
        let dir = store.join("snapshot-test01");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("half"), b"partial").unwrap();
        track(root, "snapshot-test01", None).unwrap();
        recover(root).unwrap();
        assert!(stage::current(&store).unwrap().is_none());
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        recover(root).unwrap();
        assert!(dir.exists());
        fs::write(
            root.join("pending.json"),
            r#"{"generation":"../bad","job":null}"#,
        )
        .unwrap();
        assert!(recover(root).is_err());
        assert!(dir.exists());
    }

    #[test]
    fn recovers_published_generation_without_promoting_interrupted_jobs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = root.join("snapshots");
        fs::create_dir_all(store.join("snapshot-test01")).unwrap();
        fs::write(
            store.join("current.json"),
            r#"{"generation":"snapshot-test01","target":"sample","hashes":{}}"#,
        )
        .unwrap();
        let last = "job-pass01";
        fs::create_dir(root.join(last)).unwrap();
        record(root, "snapshot-test01", Some((last, true))).unwrap();
        for job in [None, Some("job-stop01"), Some(last)] {
            if let Some(id) = job {
                fs::create_dir_all(root.join(id)).unwrap();
                fs::write(root.join(format!("running-{id}")), b"").unwrap();
            }
            track(root, "snapshot-test01", job).unwrap();
            recover(root).unwrap();
            recover(root).unwrap();
            assert!(store.join("snapshot-test01").exists());
            latest_success(root, last).unwrap();
        }
        assert!(!root.join("running-job-stop01").exists());
        assert!(
            read_history(root)
                .unwrap()
                .jobs
                .contains(&"job-stop01".to_string())
        );
        assert!(latest_success(root, "job-stop01").is_err());
    }

    #[test]
    fn recovers_after_snapshots_are_moved_aside() {
        for (job, recreate) in [
            (None, false),
            (None, true),
            (Some("job-stop01"), false),
            (Some("job-stop01"), true),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let store = root.join("snapshots");
            fs::create_dir_all(store.join("snapshot-test01")).unwrap();
            record(root, "snapshot-test01", None).unwrap();
            if let Some(id) = job {
                fs::create_dir(root.join(id)).unwrap();
                fs::write(root.join(format!("running-{id}")), b"").unwrap();
            }
            track(root, "snapshot-test01", job).unwrap();
            fs::rename(&store, root.join("old")).unwrap();
            if recreate {
                fs::create_dir(&store).unwrap();
            }
            recover(root).unwrap();
            assert!(!root.join("pending.json").exists());
            assert!(!root.join("running-job-stop01").exists());
            assert!(stage::current(&store).unwrap().is_none());
            assert!(root.join("old/snapshot-test01").exists());
            let jobs = read_history(root).unwrap().jobs;
            assert_eq!(jobs, job.map(String::from).into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn preserves_recorded_generations_that_conflict_with_the_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("snapshots/snapshot-test01");
        fs::create_dir_all(&dir).unwrap();
        record(root, "snapshot-test01", None).unwrap();
        track(root, "snapshot-test01", None).unwrap();
        assert!(recover(root).is_err());
        assert!(dir.exists());
    }

    #[test]
    fn failed_deletion_keeps_success_and_is_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("snapshots")).unwrap();
        let blocked = root.join("job-test01");
        fs::write(&blocked, b"").unwrap();
        for id in ["job-test01", "job-test02"] {
            record(root, "snapshot-test01", Some((id, false))).unwrap();
        }
        record(root, "snapshot-test01", Some(("job-test03", true))).unwrap();
        latest_success(root, "job-test03").unwrap();
        assert_eq!(read_history(root).unwrap().jobs.len(), 3);
        assert!(blocked.exists());
        fs::remove_file(&blocked).unwrap();
        fs::create_dir(&blocked).unwrap();
        record(root, "snapshot-test01", None).unwrap();
        assert!(!blocked.exists());
        assert_eq!(
            read_history(root).unwrap().jobs,
            ["job-test02", "job-test03"]
        );
    }

    #[test]
    fn cancellation_and_completion_have_one_winner() {
        let tmp = tempfile::tempdir().unwrap();
        for _ in 0..32 {
            let active = Active::start(tmp.path(), "job-race01").unwrap();
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let cancel = scope.spawn(|| {
                    start.wait();
                    cancel(tmp.path(), "job-race01").is_ok()
                });
                start.wait();
                let completed = active.finish().unwrap();
                assert_ne!(completed, cancel.join().unwrap());
            });
        }
    }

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
        let root = dir.path();
        for history in [
            r#"{"jobs":["../bad","job-123456","job-abcdef"],"snapshots":[],"successful":null}"#,
            r#"{"jobs":[],"snapshots":["../bad"],"successful":null}"#,
        ] {
            fs::write(root.join("history.json"), history).unwrap();
            assert!(record(root, "snapshot-test01", None).is_err());
            assert_eq!(
                fs::read_to_string(root.join("history.json")).unwrap(),
                history
            );
        }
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
