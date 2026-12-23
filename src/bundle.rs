use crate::stage::{self, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

pub const DIRECTORY: &str = "build/bin/plugin/Release/net48";
pub const FILES: [&str; 3] = ["mb_remote.dll", "mbrc_core.dll", "mbrc-helper.exe"];
pub type Hashes = [String; 3];
const MAX: u64 = 64 << 20;

fn length(n: u64) -> Result<u64> {
    if !(1..=MAX).contains(&n) {
        return Err("invalid plugin file size".into());
    }
    Ok(n)
}

pub fn export(job: &Path, mut output: impl Write) -> Result<Hashes> {
    stage::check(job, true)?;
    let mut dir = job.to_owned();
    for component in DIRECTORY.split('/') {
        dir.push(component);
        stage::check(&dir, true)?;
    }
    write_files(&dir, &mut output)
}

pub fn write_files(dir: &Path, mut output: impl Write) -> Result<Hashes> {
    let mut hashes = Hashes::default();
    for (name, hash) in FILES.into_iter().zip(&mut hashes) {
        let path = dir.join(name);
        stage::check(&path, false)?;
        let file = fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX + 1).read_to_end(&mut bytes)?;
        output.write_all(&length(bytes.len() as u64)?.to_be_bytes())?;
        output.write_all(&bytes)?;
        *hash = format!("{:x}", Sha256::digest(&bytes));
    }
    Ok(hashes)
}

pub fn import(mut input: impl Read, expected: &Hashes, dir: &Path) -> Result<()> {
    for (name, hash) in FILES.into_iter().zip(expected) {
        let mut size = [0; 8];
        input.read_exact(&mut size)?;
        let mut bytes = vec![0; length(u64::from_be_bytes(size))? as usize];
        input.read_exact(&mut bytes)?;
        if format!("{:x}", Sha256::digest(&bytes)) != *hash {
            return Err("plugin digest mismatch".into());
        }
        fs::File::create_new(dir.join(name))?.write_all(&bytes)?;
    }
    Ok(())
}
