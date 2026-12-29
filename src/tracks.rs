use crate::stage::{Result, check};
use std::{
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
};

#[derive(serde::Serialize, serde::Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub count: u32,
    pub genre: Option<String>,
    pub import: bool,
}

impl Options {
    pub fn parse(args: &[std::ffi::OsString]) -> Result<Self> {
        let mut args = args
            .iter()
            .map(|arg| arg.to_str().ok_or("invalid track option"))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .peekable();
        let count = if args.peek().is_some_and(|s| !s.starts_with("--")) {
            args.next().unwrap().parse()?
        } else {
            6
        };
        let mut opts = Self {
            count,
            genre: None,
            import: false,
        };
        while let Some(flag) = args.next() {
            match flag {
                "--genre" if opts.genre.is_none() => {
                    opts.genre = Some(args.next().ok_or("missing genre")?.to_owned())
                }
                "--import" if !opts.import => opts.import = true,
                _ => return Err("expected [count] [--genre NAME] [--import]".into()),
            }
        }
        opts.validate()?;
        Ok(opts)
    }
    pub fn validate(&self) -> Result<()> {
        if !(1..=50).contains(&self.count) {
            return Err("expected 1..50 tracks".into());
        }
        if let Some(value) = &self.genre
            && (value.is_empty()
                || value.len() > 128
                || value.trim() != value
                || value.starts_with("--")
                || value.contains(';')
                || value.chars().any(char::is_control))
        {
            return Err("expected one nonempty genre up to 128 UTF-8 bytes".into());
        }
        Ok(())
    }
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = id.to_vec();
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    if data.len() % 2 == 1 {
        bytes.push(0);
    }
    bytes
}

fn tags(album: &str, index: u32, genre: Option<&str>) -> Vec<u8> {
    let mut info = b"INFO".to_vec();
    let mut frames = Vec::new();
    let title = format!("MBRC Synthetic {index:02}");
    for (field, frame, text) in [
        (b"INAM", b"TIT2", title.as_str()),
        (b"IPRD", b"TALB", album),
        (b"IART", b"TPE1", "MBRC Synthetic"),
        (b"IGNR", b"TCON", genre.unwrap_or_default()),
    ] {
        if text.is_empty() {
            continue;
        }
        if text.is_ascii() {
            info.extend(chunk(field, format!("{text}\0").as_bytes()));
        }
        let mut value = vec![1, 255, 254];
        value.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        frames.extend(frame);
        frames.extend((value.len() as u32).to_be_bytes());
        frames.extend([0, 0]);
        frames.extend(value);
    }
    let mut id3 = b"ID3\x03\x00\x00".to_vec();
    for shift in [21, 14, 7, 0] {
        id3.push(((frames.len() >> shift) & 127) as u8);
    }
    id3.extend(frames);
    let mut out = chunk(b"LIST", &info);
    out.extend(chunk(b"id3 ", &id3));
    out
}

fn silence(path: &Path, seconds: u32, metadata: &[u8]) -> Result<()> {
    let bytes = 88200 * seconds;
    let mut file = File::create_new(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + bytes + metadata.len() as u32).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&44100u32.to_le_bytes())?;
    file.write_all(&88200u32.to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(metadata)?;
    file.write_all(b"data")?;
    file.write_all(&bytes.to_le_bytes())?;
    file.set_len(44 + metadata.len() as u64 + u64::from(bytes))?;
    Ok(())
}

pub fn create(root: &Path, opts: &Options, remote: bool) -> Result<PathBuf> {
    opts.validate()?;
    if !root.is_absolute() || root.components().any(|c| c == Component::ParentDir) {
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
    let watched = data.join("AutoImport");
    if opts.import {
        check(&watched, true)
            .map_err(|_| "prepare TestData/AutoImport in the disposable library first")?;
    }
    if remote {
        let mut batches = 0;
        for folder in [&data, &watched] {
            if !folder.try_exists()? {
                continue;
            }
            check(folder, true)?;
            for item in fs::read_dir(folder)? {
                if item?
                    .file_name()
                    .to_string_lossy()
                    .starts_with("MBRC-Synthetic-")
                {
                    batches += 1;
                    if batches >= 16 {
                        return Err("remote batch limit reached, review TestData locally".into());
                    }
                }
            }
        }
    }
    let batch = tempfile::Builder::new()
        .prefix("MBRC-Synthetic-")
        .rand_bytes(16)
        .tempdir_in(&data)?;
    let album = batch
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .ok_or("invalid batch name")?;
    for i in 1..=opts.count {
        let seconds = i + 5;
        let metadata = if opts.genre.is_some() || opts.import {
            tags(album, i, opts.genre.as_deref())
        } else {
            Vec::new()
        };
        silence(
            &batch
                .path()
                .join(format!("MBRC Synthetic {i:02} - Silence {seconds}s.wav")),
            seconds,
            &metadata,
        )?;
    }
    if opts.import {
        let dest = watched.join(album);
        if dest.try_exists()? {
            return Err("batch exists".into());
        }
        fs::rename(batch.path(), &dest)?;
        let _ = batch.keep();
        Ok(dest)
    } else {
        Ok(batch.keep())
    }
}

pub fn confirmed(text: &str, album: &str, opts: &Options) -> bool {
    #[derive(serde::Deserialize)]
    struct Track {
        title: String,
        album: String,
        genre: Vec<String>,
    }
    let Ok(items) = serde_json::from_str::<Vec<Track>>(text) else {
        return false;
    };
    items.len() == opts.count as usize
        && (1..=opts.count).all(|i| {
            let title = format!("MBRC Synthetic {i:02}");
            items.iter().any(|item| {
                item.album == album
                    && item.title == title
                    && opts
                        .genre
                        .as_ref()
                        .is_none_or(|genre| item.genre.contains(genre))
            })
        })
}

#[cfg(test)]
fn generate(root: &Path, count: u32) -> Result<PathBuf> {
    create(
        root,
        &Options {
            count,
            genre: None,
            import: false,
        },
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_requires_prepared_directory_and_matching_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        File::create(root.join("MusicBee.exe")).unwrap();
        let opts = Options::parse(&[
            "2".into(),
            "--import".into(),
            "--genre".into(),
            "Été".into(),
        ])
        .unwrap();
        assert!(create(root, &opts, true).is_err());
        let watched = root.join("TestData/AutoImport");
        fs::create_dir(&watched).unwrap();
        let batch = create(root, &opts, true).unwrap();
        assert_eq!(batch.parent(), Some(watched.as_path()));
        let album = batch.file_name().unwrap().to_str().unwrap();
        let wav = fs::read(batch.join("MBRC Synthetic 01 - Silence 6s.wav")).unwrap();
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize + 8,
            wav.len()
        );
        assert!(wav.windows(6).any(|s| s == [201, 0, 116, 0, 233, 0]));
        let items:Vec<_>=(1..=2).map(|i|serde_json::json!({"title":format!("MBRC Synthetic {i:02}"),"album":album,"genre":["Été"]})).collect();
        let text = serde_json::to_string(&items).unwrap();
        assert!(confirmed(&text, album, &opts));
        for wrong in [
            text.replace("02", "01"),
            text.replace("Été", "Jazz"),
            text.replace(album, "old"),
            "[]".into(),
            "{}".into(),
        ] {
            assert!(!confirmed(&wrong, album, &opts));
        }
    }

    #[test]
    fn refuses_invalid_genres_and_excess_batches() {
        for genre in ["", "\n", "a;b", " jazz", "--import", &"a".repeat(129)] {
            assert!(Options::parse(&["--genre".into(), genre.into()]).is_err());
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        File::create(root.join("MusicBee.exe")).unwrap();
        for n in 0..16 {
            fs::create_dir_all(root.join(format!("TestData/MBRC-Synthetic-{n}"))).unwrap();
        }
        assert!(create(root, &Options::parse(&[]).unwrap(), true).is_err());
    }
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
        assert!(silence(&file, 2, &[]).is_err());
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
