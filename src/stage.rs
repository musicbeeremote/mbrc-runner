use super::{File, Tree, files, resolve};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    target: String,
    pub generation: String,
    hashes: BTreeMap<String, [u8; 32]>,
}

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub target: String,
    pub generation: String,
    reused: usize,
    written: usize,
}

fn valid(name: &str) -> bool {
    let upper = name.to_uppercase();
    let stem = upper.split('.').next().unwrap().trim_end();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"<>:"\|?*~"#.contains(c))
        && upper != ".GIT"
        && !matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

pub fn validate(tree: &Tree) -> Result<()> {
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    for (path, file) in tree {
        total = total.checked_add(file.bytes).ok_or("size overflow")?;
        if tree.len() > 100_000 || total > 1 << 30 || file.bytes > 64 << 20 || path.len() > 1024 {
            return Err("snapshot limit exceeded".into());
        }
        let mut prefix = String::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if !valid(part) || part.encode_utf16().count() > 255 {
                return Err(format!("invalid Windows path {path:?}").into());
            }
            prefix.push('/');
            prefix.push_str(part);
            let entry = (prefix.clone(), parts.peek().is_some());
            if names
                .insert(prefix.to_uppercase(), entry.clone())
                .is_some_and(|old| old != entry)
            {
                return Err(format!("path collision {path:?}").into());
            }
        }
    }
    Ok(())
}

pub fn check(path: &Path, directory: bool) -> Result<()> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("reparse point".into());
        }
    }
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(format!("unexpected file type at {}", path.display()).into());
    }
    Ok(())
}

fn cached(store: &Path, manifest: &Manifest, path: &str, size: u64) -> Result<Vec<u8>> {
    let mut source = store.join(&manifest.generation);
    check(&source, true)?;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        source.push(part);
        check(&source, parts.peek().is_some())?;
    }
    let mut data = Vec::new();
    fs::File::open(source)?
        .take(size + 1)
        .read_to_end(&mut data)?;
    let digest: [u8; 32] = Sha256::digest(&data).into();
    if data.len() as u64 != size || manifest.hashes.get(path) != Some(&digest) {
        return Err("cached content mismatch".into());
    }
    Ok(data)
}

pub fn stage(repo: &Path, store: &Path, to: &str, from: Option<&str>) -> Result<Report> {
    let target = resolve(repo, to)?;
    let tree = files(repo, &target)?;
    validate(&tree)?;
    let base = from.map(|r| resolve(repo, r)).transpose()?;
    let current = current(store)?;
    let previous = current
        .as_ref()
        .filter(|m| base.as_ref() == Some(&m.target));
    let old = previous
        .map(|m| files(repo, &m.target))
        .transpose()?
        .unwrap_or_default();
    let mut blobs = Blobs::open(repo)?;
    publish(store, target, &tree, previous, None, |path, file| {
        if old.get(path) == Some(file) {
            Ok(None)
        } else {
            blobs.read(file).map(Some)
        }
    })
}

pub struct Blobs {
    child: Child,
    reader: BufReader<ChildStdout>,
}

impl Blobs {
    pub fn open(repo: &Path) -> Result<Self> {
        let mut child = Command::new("git")
            .current_dir(repo)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let reader = BufReader::new(child.stdout.take().unwrap());
        Ok(Self { child, reader })
    }

    pub fn read(&mut self, file: &File) -> Result<Vec<u8>> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{}", file.oid)?;
        let mut header = String::new();
        self.reader.read_line(&mut header)?;
        if header != format!("{} blob {}\n", file.oid, file.bytes) {
            return Err(format!("cannot read blob {}", file.oid).into());
        }
        let mut bytes = vec![0; file.bytes as usize + 1];
        self.reader.read_exact(&mut bytes)?;
        if bytes.pop() != Some(b'\n') {
            return Err("invalid blob separator".into());
        }
        Ok(bytes)
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Manifest {
    pub fn matches(&self, path: &str, digest: &[u8; 32]) -> bool {
        self.hashes.get(path) == Some(digest)
    }
}

pub(crate) fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn current(store: &Path) -> Result<Option<Manifest>> {
    load_current(store, false)
}

pub fn worker_current(store: &Path) -> Result<Option<Manifest>> {
    load_current(store, true)
}

pub fn check_ancestors(store: &Path) -> Result<()> {
    for ancestor in store.ancestors().skip(1).filter(|p| {
        !p.as_os_str().is_empty()
            && (p.has_root()
                || !matches!(p.components().next(), Some(std::path::Component::Prefix(_))))
    }) {
        check(ancestor, true)?;
    }
    Ok(())
}

fn load_current(store: &Path, worker: bool) -> Result<Option<Manifest>> {
    check_ancestors(store)?;
    let pointer = store.join("current.json");
    if !present(store)? {
        fs::create_dir(store)?;
        return Ok(None);
    }
    check(store, true)?;
    if !present(&pointer)? {
        for entry in fs::read_dir(store)? {
            let entry = entry?;
            let name = entry.file_name();
            if !worker
                || !name
                    .to_str()
                    .is_some_and(crate::lifecycle::valid_generation)
            {
                return Err("unrecognized contents in snapshot store without current.json".into());
            }
            check(&entry.path(), true)?;
        }
        return Ok(None);
    }
    check(&pointer, false)?;
    let manifest: Manifest = serde_json::from_reader(fs::File::open(&pointer)?)?;
    if !manifest
        .generation
        .strip_prefix("snapshot-")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err("invalid snapshot generation".into());
    }
    let generation = store.join(&manifest.generation);
    if worker && !present(&generation)? {
        return Ok(None);
    }
    check(&generation, true)?;
    Ok(Some(manifest))
}

pub fn publish(
    store: &Path,
    target: String,
    tree: &Tree,
    previous: Option<&Manifest>,
    worker: Option<&Path>,
    mut read: impl FnMut(&str, &File) -> Result<Option<Vec<u8>>>,
) -> Result<Report> {
    let pointer = store.join("current.json");
    let dir = tempfile::Builder::new()
        .prefix("snapshot-")
        .tempdir_in(store)?;
    let generation = dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    if let Some(root) = worker {
        crate::lifecycle::track(root, &generation, None)?;
    }
    let mut hashes = BTreeMap::new();
    let mut reused = 0;
    for (path, file) in tree {
        let data = match read(path, file)? {
            Some(data) => data,
            None => {
                reused += 1;
                cached(store, previous.ok_or("missing base")?, path, file.bytes)?
            }
        };
        let dest = dir.path().join(path);
        fs::create_dir_all(dest.parent().unwrap())?;
        let mut out = fs::File::create_new(&dest)?;
        out.write_all(&data)?;
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            out.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        drop(out);
        let digest: [u8; 32] = Sha256::digest(&data).into();
        if Sha256::digest(fs::read(dest)?)[..] != digest {
            return Err(format!("verification failed for {path:?}").into());
        }
        hashes.insert(path.clone(), digest);
    }
    let mut temp = tempfile::NamedTempFile::new_in(worker.unwrap_or(store))?;
    serde_json::to_writer(
        &mut temp,
        &Manifest {
            target: target.clone(),
            generation: generation.clone(),
            hashes,
        },
    )?;
    temp.as_file().sync_all()?;
    temp.persist(pointer)?;
    let _ = dir.keep();
    Ok(Report {
        target,
        generation,
        reused,
        written: tree.len() - reused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_tree;

    #[test]
    fn rejects_windows_aliases_and_unsafe_paths() {
        for path in [
            "../x",
            "/x",
            "a//b",
            "C:/x",
            "a\\b",
            "file:stream",
            "nul.txt",
            "com¹",
            "dir./x",
            "a ",
            ".Git/config",
            "a\nb",
            "PROGRA~1",
        ] {
            let tree = parse_tree(&format!("100644 blob abc 1\t{path}\0")).unwrap();
            assert!(validate(&tree).is_err(), "{path}");
        }
        for pair in [["A", "a"], ["a/b", "A/c"], ["A", "a/c"]] {
            let tree =
                parse_tree(&pair.map(|p| format!("100644 blob abc 1\t{p}\0")).concat()).unwrap();
            assert!(validate(&tree).is_err());
        }
    }

    #[test]
    fn rejects_oversized_blob() {
        assert!(validate(&parse_tree("100644 blob abc 67108865\tx\0").unwrap()).is_err());
    }
}
