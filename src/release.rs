use crate::{
    bundle,
    stage::{self, Result},
};
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

const KEYS: [&str; 3] = [
    include_str!("../plugin-keys/release-1.pub"),
    include_str!("../plugin-keys/release-2.pub"),
    include_str!("../plugin-keys/release-3.pub"),
];
const MAX: u64 = 64 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub tag: String,
    manifest: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    channel: String,
    version: String,
    artifacts: Artifacts,
    files: Vec<Entry>,
}
#[derive(Deserialize)]
struct Artifacts {
    zip: Archive,
}
#[derive(Deserialize)]
struct Archive {
    name: String,
    size: u64,
    sha512: String,
}
#[derive(Deserialize)]
struct Entry {
    path: String,
    sha512: String,
}

pub fn version(tag: &str) -> Result<&str> {
    let version = tag.strip_prefix('v').ok_or("expected vX.Y.Z")?;
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|n| n.parse::<u32>().is_ok_and(|v| v.to_string() == n))
    {
        return Err("expected vX.Y.Z".into());
    }
    Ok(version)
}

fn digest(reader: impl Read) -> Result<String> {
    let mut hash = Sha512::new();
    let size = std::io::copy(&mut reader.take(MAX + 1), &mut hash)?;
    if !(1..=MAX).contains(&size) {
        return Err("invalid release file size".into());
    }
    Ok(format!("{:x}", hash.finalize()))
}

impl Signed {
    fn verify(&self) -> Result<Manifest> {
        let expected = version(&self.tag)?;
        if self.manifest.len() > 65536 || self.signature.len() > 4096 {
            return Err("oversized release metadata".into());
        }
        let signature = Signature::decode(&self.signature)?;
        if !KEYS.iter().any(|key| {
            PublicKey::decode(key).is_ok_and(|k| {
                k.verify(self.manifest.as_bytes(), &signature, false)
                    .is_ok()
            })
        }) {
            return Err("untrusted plugin signature".into());
        }
        let meta: Manifest = serde_json::from_str(&self.manifest)?;
        let zip = &meta.artifacts.zip;
        if meta.schema != 1
            || meta.channel != "stable"
            || meta.version != expected
            || zip.name != format!("musicbee_remote_{expected}.zip")
            || !(1..=MAX).contains(&zip.size)
            || meta.files.len() != 3
        {
            return Err("unsupported or mismatched plugin release".into());
        }
        Ok(meta)
    }

    pub fn check(&self, dir: &Path) -> Result<()> {
        let meta = self.verify()?;
        for name in bundle::FILES {
            let path = dir.join(name);
            stage::check(&path, false)?;
            let sha = digest(fs::File::open(path)?)?;
            if !meta.files.iter().any(|e| e.path == name && e.sha512 == sha) {
                return Err(format!("invalid signed file {name}").into());
            }
        }
        Ok(())
    }
}

fn download(tag: &str, name: &str, dir: &Path, limit: u64) -> Result<()> {
    let url =
        format!("https://github.com/musicbeeremote/mbrc-plugin/releases/download/{tag}/{name}");
    let status = Command::new("curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "120",
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .arg("--output")
        .arg(dir.join(name))
        .arg(url)
        .status()?;
    if !status.success() {
        return Err(format!("download failed for {name}").into());
    }
    Ok(())
}

fn read(dir: &Path, name: &str, max: u64) -> Result<String> {
    let path = dir.join(name);
    stage::check(&path, false)?;
    let mut s = String::new();
    fs::File::open(path)?.take(max + 1).read_to_string(&mut s)?;
    if s.len() as u64 > max {
        return Err("oversized release metadata".into());
    }
    Ok(s)
}

fn load(tag: &str, dir: &Path) -> Result<Signed> {
    stage::check(dir, true)?;
    let signed = Signed {
        tag: tag.into(),
        manifest: read(dir, "manifest.json", 65536)?,
        signature: read(dir, "manifest.json.minisig", 4096)?,
    };
    signed.check(dir)?;
    Ok(signed)
}

fn populate(
    tag: &str,
    dir: &Path,
    fetch: impl Fn(&str, &str, &Path, u64) -> Result<()>,
) -> Result<Signed> {
    fetch(tag, "manifest.json", dir, 65536)?;
    fetch(tag, "manifest.json.minisig", dir, 4096)?;
    let signed = Signed {
        tag: tag.into(),
        manifest: read(dir, "manifest.json", 65536)?,
        signature: read(dir, "manifest.json.minisig", 4096)?,
    };
    let spec = signed.verify()?.artifacts.zip;
    fetch(tag, &spec.name, dir, spec.size)?;
    let path = dir.join(&spec.name);
    let mut file = fs::File::open(&path)?;
    if file.metadata()?.len() != spec.size || digest(&mut file)? != spec.sha512 {
        return Err("release archive mismatch".into());
    }
    drop(file);
    let mut zip = zip::ZipArchive::new(fs::File::open(&path)?)?;
    for name in bundle::FILES {
        let entry = zip.by_name(name)?;
        if !entry.is_file() || !(1..=MAX).contains(&entry.size()) {
            return Err("invalid plugin entry".into());
        }
        let mut output = fs::File::create_new(dir.join(name))?;
        if std::io::copy(&mut entry.take(MAX + 1), &mut output)? > MAX {
            return Err("oversized plugin entry".into());
        }
        output.flush()?;
    }
    drop(zip);
    fs::remove_file(path)?;
    signed.check(dir)?;
    Ok(signed)
}

fn cache_root() -> Result<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .ok_or("missing cache home")?;
    Ok(base.join("mbrc-runner/releases"))
}

pub fn prepared(tag: &str) -> Result<(Signed, PathBuf)> {
    local_release(&cache_root()?, tag)
}

fn local_release(root: &Path, tag: &str) -> Result<(Signed, PathBuf)> {
    version(tag)?;
    let dir = root.join(tag);
    if !stage::present(&dir)? {
        return Err(format!("plugin {tag} is not prepared locally").into());
    }
    stage::check(root, true)?;
    let signed = load(tag, &dir).map_err(|_| format!("local plugin {tag} failed verification"))?;
    Ok((signed, dir))
}

pub fn cached(tag: &str) -> Result<(Signed, PathBuf)> {
    version(tag)?;
    let root = cache_root()?;
    fs::create_dir_all(&root)?;
    stage::check(&root, true)?;
    let dir = root.join(tag);
    if stage::present(&dir)? {
        let signed = load(tag, &dir).map_err(|e| {
            format!(
                "cached release rejected ({e}), remove {} and retry",
                dir.display()
            )
        })?;
        return Ok((signed, dir));
    }
    let temp = tempfile::tempdir_in(&root)?;
    let signed = populate(tag, temp.path(), download)?;
    if let Err(err) = fs::rename(temp.path(), &dir) {
        if !dir.try_exists()? {
            return Err(err.into());
        }
        return Ok((load(tag, &dir)?, dir));
    }
    Ok((signed, dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_canonical_versions() {
        assert_eq!(version("v1.5.0").unwrap(), "1.5.0");
        for tag in [
            "v1.5",
            "v../test",
            "1.5.0",
            "v1.5.0-beta",
            "v01.5.0",
            "v1.+5.0",
            "v1.5.0/..",
        ] {
            assert!(version(tag).is_err());
        }
    }
    #[test]
    fn local_selection_rejects_missing_or_invalid_files_without_populating() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("releases");
        assert!(local_release(&root, "v1.5.0").is_err());
        assert!(!root.exists());
        let dir = root.join("v1.5.0");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), "invalid").unwrap();
        assert!(local_release(&root, "v1.5.0").is_err());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert!(local_release(&root, "../other").is_err());
    }

    #[test]
    fn unsigned_metadata_cannot_request_a_zip() {
        let dir = tempfile::tempdir().unwrap();
        let result = populate("v1.5.0", dir.path(), |_, name, path, _| {
            assert!(name.starts_with("manifest."));
            fs::write(path.join(name), b"invalid")?;
            Ok(())
        });
        assert!(result.is_err());
    }
}
