use crate::{
    Tree, bundle, cache, files, lifecycle, resolve,
    stage::{self, Report, Result},
    verify,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sync {
    version: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    verify: bool,
    target: String,
    tree: Tree,
}

#[derive(Serialize, Deserialize)]
struct Response {
    #[serde(flatten)]
    sync: Report,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<verify::Job>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancellation {
    version: u8,
    cancel: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    version: u8,
    check: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    version: u8,
    worker: String,
    verification_enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fetch {
    version: u8,
    fetch: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheQuery {
    version: u8,
    cache: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanCache {
    version: u8,
    clean_cache: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TransferReply {
    Needed(Vec<bool>),
    Shortage(cache::Shortage),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Cache(CacheQuery),
    CleanCache(CleanCache),
    Fetch(Fetch),
    Probe(Probe),
    Sync(Sync),
    Cancel(Cancellation),
}

const LIMIT: usize = 16 << 20;

pub(crate) fn send(w: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > LIMIT {
        return Err("message too large".into());
    }
    w.write_all(&(bytes.len() as u32).to_be_bytes())?;
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(())
}

pub(crate) fn receive<T: DeserializeOwned>(r: &mut impl Read) -> Result<T> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > LIMIT {
        return Err("message too large".into());
    }
    let mut bytes = vec![0; len];
    r.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

struct WorkerLock(std::fs::File);

impl Drop for WorkerLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lock_worker(root: &Path) -> Result<WorkerLock> {
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("worker.lock"))?;
    lock.try_lock().map_err(|_| "worker busy")?;
    Ok(WorkerLock(lock))
}

pub fn verified(report: &Path) -> Result<verify::Job> {
    let response: Response =
        serde_json::from_reader(std::fs::File::open(report)?.take(LIMIT as u64))?;
    let job = response
        .job
        .filter(|job| job.passed)
        .ok_or("successful verification required")?;
    lifecycle::validate_job(&job.id)?;
    Ok(job)
}

pub fn fetch(report: &Path, alias: &str, parent: &Path) -> Result<()> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    let job = verified(report)?;
    let hashes = job.plugin_sha256.ok_or("missing plugin hashes")?;
    let dir = tempfile::Builder::new()
        .prefix("plugin-")
        .tempdir_in(parent)?;
    exchange(endpoint, |input, mut output| {
        send(
            &mut output,
            &Fetch {
                version: 5,
                fetch: job.id,
            },
        )?;
        drop(output);
        bundle::import(input, &hashes, dir.path())
    })?;
    println!("{}", dir.keep().display());
    Ok(())
}

fn recover_with_room(
    recover: impl Fn() -> Result<()>,
    make_room: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    let Err(error) = recover() else {
        return Ok(());
    };
    let disk_full = error.downcast_ref::<io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
        )
    });
    if disk_full && make_room()? {
        recover()
    } else {
        Err(error)
    }
}

pub(crate) fn serve(
    root: &Path,
    profile: Option<&Path>,
    mut input: impl Read,
    mut output: impl Write,
) -> Result<()> {
    let request = match receive(&mut input)? {
        Request::Probe(Probe {
            version: 4,
            check: true,
        }) => {
            stage::check(root, true)?;
            return send(
                &mut output,
                &Status {
                    version: 4,
                    worker: env!("CARGO_PKG_VERSION").into(),
                    verification_enabled: profile.is_some(),
                },
            );
        }
        Request::Probe(_) => return Err("invalid check".into()),
        Request::Cache(CacheQuery {
            version: 6,
            cache: true,
        }) => {
            stage::check(root, true)?;
            let _guard = if root.join("worker.lock").try_exists()? {
                Some(lock_worker(root)?)
            } else {
                None
            };
            return send(&mut output, &cache::inspect(root)?);
        }
        Request::Cache(_) => return Err("invalid cache query".into()),
        Request::CleanCache(CleanCache {
            version: 7,
            clean_cache: true,
        }) if profile.is_some() => {
            if input.read(&mut [0])? != 0 {
                return Err("unexpected cleanup payload".into());
            }
            stage::check_ancestors(root)?;
            stage::check(root, true)?;
            let _guard = lock_worker(root)?;
            let report = cache::clean(root)?;
            return send(&mut output, &report);
        }
        Request::CleanCache(_) => {
            return Err("cache cleanup requires a verification worker and protocol 7".into());
        }
        Request::Fetch(request) => {
            if request.version != 5 || profile.is_none() {
                return Err("fetch unavailable".into());
            }
            stage::check(root, true)?;
            let _guard = lock_worker(root)?;
            lifecycle::latest_success(root, &request.fetch)?;
            bundle::export(&root.join(request.fetch), &mut output)?;
            return Ok(output.flush()?);
        }
        Request::Sync(request) => request,
        Request::Cancel(cancel) => {
            if cancel.version != 3 || profile.is_none() {
                return Err("cancellation unavailable".into());
            }
            stage::check(root, true)?;
            lifecycle::cancel(root, &cancel.cancel)?;
            return send(&mut output, &cancel);
        }
    };
    let id = &request.target;
    if request.version != if request.verify { 2 } else { 1 }
        || !matches!(id.len(), 40 | 64)
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid sync request".into());
    }
    if request.verify && profile.is_none() {
        return Err("verification disabled".into());
    }
    stage::validate(&request.tree)?;
    stage::check(root, true)?;
    let _guard = lock_worker(root)?;
    recover_with_room(
        || lifecycle::recover(root),
        || {
            if request.verify {
                cache::make_room(root, &request.tree)?;
            }
            Ok(request.verify)
        },
    )?;
    let store = root.join("snapshots");
    let current = stage::worker_current(&store)?;
    let mut hashes = Vec::with_capacity(request.tree.len());
    let mut needed = Vec::with_capacity(request.tree.len());
    for name in request.tree.keys() {
        let mut digest = [0; 32];
        input.read_exact(&mut digest)?;
        needed.push(!current.as_ref().is_some_and(|m| m.matches(name, &digest)));
        hashes.push(digest);
    }
    if let Some(shortage) = cache::prepare(root, &request.tree, request.verify)? {
        return send(&mut output, &shortage);
    }
    send(&mut output, &needed)?;
    let mut entries = needed.into_iter().zip(hashes);
    let report = stage::publish(
        &store,
        request.target,
        &request.tree,
        current.as_ref(),
        Some(root),
        |_, file| {
            let (required, expected) = entries.next().ok_or("missing digest")?;
            if !required {
                return Ok(None);
            }
            let mut data = vec![0; file.bytes as usize];
            input.read_exact(&mut data)?;
            if Sha256::digest(&data)[..] != expected {
                return Err("transfer digest mismatch".into());
            }
            Ok(Some(data))
        },
    )?;
    let job = if request.verify {
        Some(verify::run(
            root,
            profile.ok_or("verification disabled")?,
            &store.join(&report.generation),
            &request.tree,
        )?)
    } else {
        None
    };
    lifecycle::record(
        root,
        &report.generation,
        job.as_ref().map(|j| (j.id.as_str(), j.passed)),
    )?;
    lifecycle::complete(root)?;
    send(&mut output, &Response { sync: report, job })
}

pub fn worker(root: &Path, profile: Option<&Path>) -> Result<()> {
    if let Some(path) = profile {
        if !path.is_absolute() || path.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err("profile must be absolute and outside worker root".into());
        }
        stage::check(path, false)?;
    }
    serve(root, profile, io::stdin().lock(), io::stdout().lock())
}

fn transfer(
    repo: &Path,
    request: &Sync,
    mut input: impl Read,
    mut output: impl Write,
) -> Result<Response> {
    let mut blobs = stage::Blobs::open(repo)?;
    send(&mut output, request)?;
    for file in request.tree.values() {
        output.write_all(&Sha256::digest(blobs.read(file)?))?;
    }
    output.flush()?;
    let needed = match receive(&mut input)? {
        TransferReply::Needed(needed) => needed,
        TransferReply::Shortage(s) => {
            return Err(format!(
                "worker disk space insufficient ({} bytes available, {} required)",
                s.available_bytes, s.required_bytes
            )
            .into());
        }
    };
    if needed.len() != request.tree.len() {
        return Err("invalid worker response".into());
    }
    for (file, required) in request.tree.values().zip(needed) {
        if required {
            output.write_all(&blobs.read(file)?)?;
        }
    }
    output.flush()?;
    drop(output);
    let report: Response = receive(&mut input)?;
    if report.job.is_some() != request.verify || report.sync.target != request.target {
        return Err("unexpected worker target".into());
    }
    Ok(report)
}

fn exchange<T>(
    endpoint: crate::client::Endpoint,
    request: impl FnOnce(Box<dyn Read>, Box<dyn Write>) -> Result<T>,
) -> Result<T> {
    crate::quic::exchange(endpoint.addr, &endpoint.identity, request)
}

pub fn probe(alias: &str) -> Result<Status> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    let status: Status = exchange(endpoint, |mut input, mut output| {
        send(
            &mut output,
            &Probe {
                version: 4,
                check: true,
            },
        )?;
        drop(output);
        receive(&mut input)
    })?;
    if status.version != 4 {
        return Err("unsupported check protocol".into());
    }
    Ok(status)
}

fn usage(alias: &str) -> Result<cache::Usage> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    let usage: cache::Usage = exchange(endpoint, |mut input, mut output| {
        send(
            &mut output,
            &CacheQuery {
                version: 6,
                cache: true,
            },
        )?;
        drop(output);
        receive(&mut input)
    })?;
    Ok(usage)
}
pub fn cache_status(alias: &str) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&usage(alias)?)?);
    Ok(())
}

pub fn preview_clean(alias: &str) -> Result<()> {
    let before = usage(alias)?;
    println!(
        "{}",
        serde_json::json!({"dry_run":true,"logical_bytes_to_remove":before.cargo_bytes,"before":before})
    );
    Ok(())
}

pub fn clean_cache(alias: &str) -> Result<()> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    let report: cache::Cleanup = exchange(endpoint, |mut input, mut output| {
        send(
            &mut output,
            &CleanCache {
                version: 7,
                clean_cache: true,
            },
        )?;
        drop(output);
        receive(&mut input)
    })?;
    println!(
        "{}",
        serde_json::json!({"before":report.before,"after":report.after,"dry_run":false,
        "reclaimed_bytes":report.after.available_bytes.saturating_sub(report.before.available_bytes),
        "logical_bytes_removed":report.before.cargo_bytes.saturating_sub(report.after.cargo_bytes)})
    );
    Ok(())
}

pub fn check(alias: &str) -> Result<()> {
    let status = probe(alias)?;
    let mut data = serde_json::to_value(&status)?;
    if let Ok(usage) = usage(alias) {
        data["available_bytes"] = usage.available_bytes.into();
        data["cargo_bytes"] = usage.cargo_bytes.into();
    }
    println!("{}", serde_json::to_string_pretty(&data)?);
    Ok(())
}

pub fn cancel(alias: &str, id: &str) -> Result<()> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    lifecycle::validate_job(id)?;
    let response: Cancellation = exchange(endpoint, |mut input, mut output| {
        send(
            &mut output,
            &Cancellation {
                version: 3,
                cancel: id.into(),
            },
        )?;
        drop(output);
        receive(&mut input)
    })?;
    if response.cancel != id || response.version != 3 {
        return Err("cancellation rejected".into());
    }
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

pub fn sync(repo: &Path, alias: &str, to: &str, verify: bool) -> Result<()> {
    let endpoint = crate::client::Role::Build.resolve(alias)?;
    let target = resolve(repo, to)?;
    let tree = files(repo, &target)?;
    stage::validate(&tree)?;
    let request = Sync {
        version: if verify { 2 } else { 1 },
        verify,
        target,
        tree,
    };
    let report = exchange(endpoint, |input, output| {
        transfer(repo, &request, input, output)
    })?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report.job.is_some_and(|job| !job.passed) {
        return Err("verification failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> serde_json::Value {
        json!({"version":1,"target":"a".repeat(40),"tree":{"data":{"oid":"b".repeat(40),"bytes":3,"executable":false}}})
    }

    #[test]
    fn recovery_retries_only_after_making_room() {
        for (starts_full, reclaims, succeeds, attempts) in [
            (false, true, true, 1),
            (true, true, true, 2),
            (true, false, false, 1),
        ] {
            let full = std::cell::Cell::new(starts_full);
            let calls = std::cell::Cell::new(0);
            let result = recover_with_room(
                || {
                    calls.set(calls.get() + 1);
                    if full.get() {
                        return Err(io::Error::from(io::ErrorKind::StorageFull).into());
                    }
                    Ok(())
                },
                || {
                    full.set(!reclaims);
                    Ok(reclaims)
                },
            );
            assert_eq!(result.is_ok(), succeeds);
            assert_eq!(calls.get(), attempts);
        }
    }

    #[test]
    fn recovery_never_reclaims_cache_for_invalid_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let pending = dir.path().join("pending.json");
        std::fs::write(&pending, b"{").unwrap();
        let error = recover_with_room(
            || lifecycle::recover(dir.path()),
            || panic!("unexpected cache reclamation"),
        )
        .unwrap_err();
        assert!(error.is::<serde_json::Error>());
        assert_eq!(std::fs::read(pending).unwrap(), b"{");
        let err = recover_with_room(
            || Err(io::Error::from(io::ErrorKind::PermissionDenied).into()),
            || panic!(),
        )
        .unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    fn upload_fixture(root: &Path) -> String {
        let mut bytes = frame(request());
        bytes.extend(Sha256::digest(b"abc"));
        bytes.extend(b"abc");
        let mut output = vec![];
        serve(root, None, bytes.as_slice(), &mut output).unwrap();
        let mut response = output.as_slice();
        assert_eq!(receive::<Vec<bool>>(&mut response).unwrap(), [true]);
        let report: Response = receive(&mut response).unwrap();
        let generation = report.sync.generation;
        assert_eq!(
            std::fs::read(root.join("snapshots").join(&generation).join("data")).unwrap(),
            b"abc"
        );
        generation
    }

    #[test]
    fn untracked_first_snapshot_is_preserved_and_does_not_block_sync() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("snapshots");
        let abandoned = store.join("snapshot-test01");
        std::fs::create_dir_all(&abandoned).unwrap();
        std::fs::write(abandoned.join("partial"), b"keep").unwrap();
        assert!(stage::current(&store).is_err());
        assert_ne!(upload_fixture(tmp.path()), "snapshot-test01");
        assert_eq!(std::fs::read(abandoned.join("partial")).unwrap(), b"keep");
    }

    #[test]
    fn stale_pointer_triggers_full_upload_with_or_without_pending_job() {
        for pending in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let first = upload_fixture(root);
            let store = root.join("snapshots");
            std::fs::remove_dir_all(store.join(&first)).unwrap();
            if pending {
                std::fs::create_dir(root.join("job-test01")).unwrap();
                lifecycle::track(root, &first, Some("job-test01")).unwrap();
            }
            let next = upload_fixture(root);
            assert_ne!(first, next);
            assert_eq!(stage::current(&store).unwrap().unwrap().generation, next);
            assert!(!root.join("pending.json").exists());
            if pending {
                let history: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(root.join("history.json")).unwrap())
                        .unwrap();
                assert_eq!(history["jobs"], json!(["job-test01"]));
                assert!(history["successful"].is_null());
            }
        }
    }

    #[test]
    fn damaged_snapshot_metadata_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("snapshots");
        std::fs::create_dir(&store).unwrap();
        std::fs::write(store.join("unrelated"), b"keep").unwrap();
        assert!(stage::worker_current(&store).is_err());
        std::fs::write(store.join("current.json"), b"{").unwrap();
        assert!(stage::worker_current(&store).is_err());
        assert_eq!(std::fs::read(store.join("unrelated")).unwrap(), b"keep");
    }

    #[test]
    fn cleanup_requires_exclusive_verification_access_and_an_exact_request() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cache = root.join("cargo-cache");
        std::fs::create_dir_all(cache.join("debug")).unwrap();
        std::fs::write(cache.join("debug/object"), b"abc").unwrap();
        let preserved = [
            "history.json",
            "pending.json",
            "job-abc123/file",
            "snapshots/current.json",
            "tools/file",
        ];
        for path in preserved {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"keep").unwrap();
        }
        let profile = Some(Path::new("profile"));
        let clean = frame(json!({"version":7,"clean_cache":true}));
        assert!(serve(root, None, clean.as_slice(), io::sink()).is_err());
        for invalid in [
            frame(json!({"version":6,"clean_cache":true})),
            frame(json!({"version":7,"clean_cache":false})),
            frame(json!({"version":7,"clean_cache":true,"path":"tools"})),
            [clean.as_slice(), b"extra"].concat(),
        ] {
            assert!(serve(root, profile, invalid.as_slice(), io::sink()).is_err());
        }
        let guard = lock_worker(root).unwrap();
        assert!(serve(root, profile, clean.as_slice(), io::sink()).is_err());
        assert_eq!(std::fs::read(cache.join("debug/object")).unwrap(), b"abc");
        drop(guard);
        for expected in [3, 0] {
            let mut output = vec![];
            serve(root, profile, clean.as_slice(), &mut output).unwrap();
            let report: cache::Cleanup = receive(&mut output.as_slice()).unwrap();
            assert_eq!(report.before.cargo_bytes, expected);
            assert_eq!(report.after.cargo_bytes, 0);
            assert!(!cache.exists());
        }
        for path in preserved {
            assert_eq!(std::fs::read(root.join(path)).unwrap(), b"keep");
        }
    }

    #[test]
    fn cache_queries_are_read_only() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cargo-cache");
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("data"), "test").unwrap();
        let mut reply = vec![];
        serve(
            root.path(),
            None,
            frame(json!({"version":6,"cache":true})).as_slice(),
            &mut reply,
        )
        .unwrap();
        let usage: cache::Usage = receive(&mut reply.as_slice()).unwrap();
        assert_eq!(usage.cargo_bytes, 4);
        for query in [
            json!({"version":6,"cache":true,"delete":true}),
            json!({"version":5,"cache":true}),
        ] {
            assert!(serve(root.path(), None, frame(query).as_slice(), io::sink()).is_err());
        }
        assert!(cache.join("data").exists());
    }
    fn frame(value: serde_json::Value) -> Vec<u8> {
        let mut bytes = Vec::new();
        send(&mut bytes, &value).unwrap();
        bytes
    }

    #[test]
    fn rejects_unknown_actions_and_unsafe_paths_before_writes() {
        let root = tempfile::tempdir().unwrap();
        let mut command = request();
        command["command"] = json!("unsupported");
        let mut traversal = request();
        traversal["tree"] = json!({"../x":traversal["tree"]["data"]});
        let mut version = request();
        version["version"] = json!(2);
        for bytes in [
            frame(command),
            frame(traversal),
            frame(version),
            u32::MAX.to_be_bytes().to_vec(),
        ] {
            assert!(serve(root.path(), None, bytes.as_slice(), io::sink()).is_err());
        }
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn cancellation_bypasses_job_lock_but_requires_profile() {
        let root = tempfile::tempdir().unwrap();
        let lock = std::fs::File::create(root.path().join("worker.lock")).unwrap();
        lock.lock().unwrap();
        let active = lifecycle::Active::start(root.path(), "job-test01").unwrap();
        let bytes = frame(json!({"version":3,"cancel":"job-test01"}));
        assert!(serve(root.path(), None, bytes.as_slice(), io::sink()).is_err());
        assert!(!active.cancelled());
        let mut reply = vec![];
        serve(
            root.path(),
            Some(Path::new("profile")),
            bytes.as_slice(),
            &mut reply,
        )
        .unwrap();
        assert_eq!(
            receive::<serde_json::Value>(&mut reply.as_slice()).unwrap(),
            json!({"version":3,"cancel":"job-test01"})
        );
        assert!(active.cancelled());
    }

    #[test]
    fn interrupted_and_corrupt_payloads_can_be_retried() {
        let root = tempfile::tempdir().unwrap();
        let mut bytes = frame(request());
        let data = [0, 255, 1];
        bytes.extend(Sha256::digest(data));
        let pointer = root.path().join("snapshots/current.json");
        for payload in [&data[..2], &[0, 255, 0][..]] {
            let input = [bytes.as_slice(), payload].concat();
            assert!(serve(root.path(), None, input.as_slice(), io::sink()).is_err());
            assert!(!pointer.exists());
        }
        bytes.extend(data);
        serve(root.path(), None, bytes.as_slice(), io::sink()).unwrap();
        assert!(pointer.exists());
        let lock = std::fs::File::options()
            .write(true)
            .open(root.path().join("worker.lock"))
            .unwrap();
        lock.lock().unwrap();
        assert!(serve(root.path(), None, bytes.as_slice(), io::sink()).is_err());
    }
}
