use super::{Options, generate_file, portable_data};
use crate::stage::{Result, check, present};
use std::{fs, io::Write, path::Path};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    batch: String,
    options: Options,
}

pub(super) fn record(root: &Path, batch: &str, options: &Options) -> Result<()> {
    let dir = root.join(".mbrc-track-batches");
    if !present(&dir)? {
        fs::create_dir(&dir)?;
    }
    check(&dir, true)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    file.write_all(&serde_json::to_vec(
        &serde_json::json!({"batch":batch,"options":options}),
    )?)?;
    file.persist_noclobber(dir.join(format!("{batch}.json")))?;
    Ok(())
}

pub fn clean(
    root: &Path,
    batch: &str,
    apply: bool,
    stopped: impl FnOnce() -> Result<bool>,
) -> Result<String> {
    if !batch
        .strip_prefix("MBRC-Synthetic-")
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err("invalid synthetic batch ID".into());
    }
    let data = portable_data(root)?;
    check(&data, true)?;
    let dir = root.join(".mbrc-track-batches");
    check(&dir, true)?;
    let receipt = dir.join(format!("{batch}.json"));
    check(&receipt, false)?;
    if receipt.metadata()?.len() > 4096 {
        return Err("invalid batch receipt".into());
    }
    let saved = fs::read(&receipt)?;
    let Receipt { batch: id, options } = serde_json::from_slice(&saved)?;
    if id != batch {
        return Err("batch receipt mismatch".into());
    }
    options.validate()?;
    let watched = super::monitored_media(&data)?;
    let legacy = data.join("AutoImport");
    let mut parent = None;
    for folder in [&data, &watched, &legacy] {
        if present(folder)? {
            check(folder, true)?;
            if present(&folder.join(batch))? {
                if options.import == (folder == &data) || parent.is_some() {
                    return Err("ambiguous batch location".into());
                }
                parent = Some(folder);
            }
        }
    }
    let parent = parent.ok_or("missing batch")?;
    let path = parent.join(batch);
    check(&path, true)?;
    if apply && options.import && !stopped()? {
        return Err("stop the disposable player before cleaning imported tracks".into());
    }
    if fs::read_dir(&path)?
        .take(options.count as usize + 1)
        .collect::<std::io::Result<Vec<_>>>()?
        .len()
        != options.count as usize
    {
        return Err("unexpected batch contents".into());
    }
    let temp = tempfile::tempdir()?;
    let mut files = Vec::new();
    let mut bytes = 0;
    for index in 1..=options.count {
        let expected = generate_file(temp.path(), batch, &options, index)?;
        let file = path.join(expected.file_name().unwrap());
        check(&file, false)?;
        let size = expected.metadata()?.len();
        if file.metadata()?.len() != size || fs::read(&file)? != fs::read(&expected)? {
            return Err("modified synthetic track, no files removed".into());
        }
        bytes += size;
        files.push((file, expected));
    }
    if apply {
        for (file, expected) in files {
            crate::stage::check_ancestors(&file)?;
            check(&file, false)?;
            if fs::read(&file)? != fs::read(expected)? {
                return Err("track changed during cleanup, inspect batch".into());
            }
            fs::remove_file(file)?;
        }
        fs::remove_dir(&path)?;
        check(&receipt, false)?;
        if fs::read(&receipt)? != saved {
            return Err("receipt changed during cleanup".into());
        }
        fs::remove_file(receipt)?;
    }
    Ok(serde_json::json!({"batch":batch,"dry_run":!apply,"count":options.count,"bytes":bytes,"monitored":options.import}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracks::create;

    #[test]
    fn refuses_changed_extra_and_unrecorded_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("MusicBee.exe"), []).unwrap();
        let path = create(root, &Options::parse(&["2".into()]).unwrap(), false).unwrap();
        let id = path.file_name().unwrap().to_str().unwrap();
        let remove = || clean(root, id, true, || panic!());
        let extra = path.join("keep.txt");
        fs::write(&extra, "keep").unwrap();
        assert!(remove().is_err());
        assert_eq!(fs::read(&extra).unwrap(), b"keep");
        fs::remove_file(extra).unwrap();
        let last = path.join("MBRC Synthetic 02 - Silence 7s.wav");
        fs::OpenOptions::new()
            .write(true)
            .open(&last)
            .unwrap()
            .write_all(b"edit")
            .unwrap();
        assert!(remove().is_err());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
        fs::remove_dir_all(root.join(".mbrc-track-batches")).unwrap();
        assert!(remove().is_err());
        assert!(clean(root, "../TestData", true, || panic!()).is_err());
    }

    #[test]
    fn legacy_cleanup_rejects_duplicate_batches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("MusicBee.exe"), []).unwrap();
        fs::create_dir_all(root.join("TestData/TestLibrary/Media")).unwrap();
        let opts = Options::parse(&["1".into(), "--import".into()]).unwrap();
        let path = create(root, &opts, true).unwrap();
        let id = path.file_name().unwrap().to_str().unwrap();
        let legacy = root.join("TestData/AutoImport").join(id);
        fs::create_dir_all(&legacy).unwrap();
        assert!(clean(root, id, true, || Ok(true)).is_err());
        fs::remove_dir(&legacy).unwrap();
        fs::rename(&path, &legacy).unwrap();
        clean(root, id, true, || Ok(true)).unwrap();
        assert!(!legacy.exists());
    }

    #[test]
    fn imported_cleanup_requires_stopped_player() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("MusicBee.exe"), []).unwrap();
        fs::create_dir_all(root.join("TestData/TestLibrary/Media")).unwrap();
        let opts = Options::parse(&["--preset".into(), "v2".into(), "--import".into()]).unwrap();
        let path = create(root, &opts, true).unwrap();
        let id = path.file_name().unwrap().to_str().unwrap();
        clean(root, id, false, || panic!()).unwrap();
        assert!(clean(root, id, true, || Ok(false)).is_err());
        assert!(path.exists());
        clean(root, id, true, || Ok(true)).unwrap();
        assert!(!path.exists());
        assert!(root.join("TestData/TestLibrary/Media").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("MusicBee.exe"), []).unwrap();
        let path = create(root, &Options::parse(&["1".into()]).unwrap(), false).unwrap();
        let id = path.file_name().unwrap().to_str().unwrap();
        let other = root.join("other");
        fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(clean(root, id, true, || panic!()).is_err());
        assert_eq!(fs::read_dir(other).unwrap().count(), 1);
    }
}
