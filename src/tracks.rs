use crate::stage::{Result, check};
use std::{
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
};

fn silence(path: &Path, seconds: u32) -> Result<()> {
    let bytes = 88200 * seconds;
    let mut file = File::create_new(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + bytes).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&44100u32.to_le_bytes())?;
    file.write_all(&88200u32.to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&bytes.to_le_bytes())?;
    file.set_len(44 + u64::from(bytes))?;
    Ok(())
}

pub fn generate(root: &Path, count: u32) -> Result<PathBuf> {
    if !(1..=50).contains(&count)
        || !root.is_absolute()
        || root.components().any(|c| c == Component::ParentDir)
    {
        return Err("expected an absolute portable directory and 1..50 tracks".into());
    }
    #[cfg(windows)]
    if !mbrc_win32::fixed_disk(root) {
        return Err("expected a local fixed drive".into());
    }
    for dir in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        check(dir, true)?
    }
    check(&root.join("MusicBee.exe"), false)?;
    let data = root.join("TestData");
    if !data.try_exists()? {
        fs::create_dir(&data)?
    }
    check(&data, true)?;
    let batch = tempfile::Builder::new()
        .prefix("MBRC-Synthetic-")
        .rand_bytes(16)
        .tempdir_in(&data)?
        .keep();
    for i in 1..=count {
        let seconds = i + 5;
        silence(
            &batch.join(format!("MBRC Synthetic {i:02} - Silence {seconds}s.wav")),
            seconds,
        )?;
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn creates_independent_silent_pcm_batches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(generate(root, 1).is_err());
        File::create(root.join("MusicBee.exe")).unwrap();
        for count in [0, 51] {
            assert!(generate(root, count).is_err())
        }
        assert!(!root.join("TestData").exists());
        let a = generate(root, 2).unwrap();
        let b = generate(root, 1).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.read_dir().unwrap().count(), 2);
        let file = b.join("MBRC Synthetic 01 - Silence 6s.wav");
        assert!(silence(&file, 2).is_err());
        let wav = fs::read(file).unwrap();
        assert_eq!(wav.len(), 529244);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[40..44], &529200u32.to_le_bytes());
        assert!(wav[44..].iter().all(|b| *b == 0));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_redirected_test_data() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        File::create(root.path().join("MusicBee.exe")).unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("TestData")).unwrap();
        assert!(generate(root.path(), 1).is_err());
        assert_eq!(other.path().read_dir().unwrap().count(), 0);
    }
}
