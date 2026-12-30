pub mod cleanup;
use crate::stage::{Result, check};
use std::{
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Wav,
    Mp3,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    V2,
}

#[derive(serde::Serialize, serde::Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Options {
    #[serde(default)]
    pub format: Format,
    pub preset: Option<Preset>,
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
        let explicit_count = args.peek().is_some_and(|s| !s.starts_with("--"));
        let count = if explicit_count {
            args.next().unwrap().parse()?
        } else {
            6
        };
        let mut opts = Self {
            count,
            format: Format::Wav,
            preset: None,
            genre: None,
            import: false,
        };
        let mut format = None;
        while let Some(flag) = args.next() {
            match flag {
                "--preset"
                    if opts.preset.is_none() && !explicit_count && args.next() == Some("v2") =>
                {
                    opts.preset = Some(Preset::V2);
                    opts.count = 8;
                }
                "--format" if format.is_none() => {
                    format = Some(match args.next() {
                        Some("mp3") => Format::Mp3,
                        Some("wav") => Format::Wav,
                        _ => return Err("expected --format wav|mp3".into()),
                    });
                }
                "--genre" if opts.genre.is_none() => {
                    opts.genre = Some(args.next().ok_or("missing genre")?.to_owned())
                }
                "--import" if !opts.import => opts.import = true,
                _ => {
                    return Err(
                        "expected [count] [--format wav|mp3] [--genre NAME] or --preset v2, optionally with --import".into(),
                    );
                }
            }
        }
        opts.format = format.unwrap_or(if opts.preset.is_some() {
            Format::Mp3
        } else {
            Format::Wav
        });
        opts.validate()?;
        Ok(opts)
    }
    pub fn validate(&self) -> Result<()> {
        if self.preset.is_some()
            && (self.count != 8 || self.genre.is_some() || self.format != Format::Mp3)
        {
            return Err("v2 uses eight MP3 tracks with fixed genres".into());
        }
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

#[derive(serde::Serialize)]
struct Fixture<'a> {
    title: String,
    artist: &'static str,
    album: String,
    year: &'static str,
    genre: &'a str,
    track: String,
}

impl Options {
    fn fixture(&self, batch: &str, index: u32) -> Fixture<'_> {
        if self.preset.is_some() {
            let group = ((index - 1) / 2) as usize;
            Fixture {
                title: format!("{batch} Track {index:02}"),
                album: format!("{batch} {}", ["Amber", "Birch", "Cedar", "Dawn"][group]),
                artist: if group == 3 {
                    "MBRC Beta"
                } else {
                    "MBRC Alpha"
                },
                year: ["2020", "1998", "", "2020"][group],
                genre: [
                    "Jazz",
                    "Jazz; Fusion",
                    "Fusion",
                    "",
                    "Été",
                    "Rock",
                    "Rock; Jazz",
                    "",
                ][index as usize - 1],
                track: ((index - 1) % 2 + 1).to_string(),
            }
        } else {
            Fixture {
                title: format!("MBRC Synthetic {index:02}"),
                album: batch.to_owned(),
                artist: "MBRC Synthetic",
                year: "",
                genre: self.genre.as_deref().unwrap_or_default(),
                track: String::new(),
            }
        }
    }

    pub fn report(&self, batch: &str) -> serde_json::Value {
        let mut report = serde_json::json!({"batch":batch,"format":self.format,"count":self.count,"genre":self.genre,"imported":self.import});
        if self.preset.is_some() {
            report["preset"] = serde_json::json!(self.preset);
            report["fixtures"] = serde_json::json!(
                (1..=self.count)
                    .map(|i| self.fixture(batch, i))
                    .collect::<Vec<_>>()
            );
        }
        report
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

fn tags(format: Format, fixture: Fixture) -> Vec<u8> {
    let mut info = b"INFO".to_vec();
    let mut frames = Vec::new();

    for (field, frame, text) in [
        (b"INAM", b"TIT2", fixture.title.as_str()),
        (b"IPRD", b"TALB", fixture.album.as_str()),
        (b"IART", b"TPE1", fixture.artist),
        (b"IGNR", b"TCON", fixture.genre),
        (b"ICRD", b"TYER", fixture.year),
        (b"ITRK", b"TRCK", fixture.track.as_str()),
        (
            b"IAAR",
            b"TPE2",
            if fixture.track.is_empty() {
                ""
            } else {
                fixture.artist
            },
        ),
    ] {
        if text.is_empty() {
            continue;
        }
        if format == Format::Wav && text.is_ascii() {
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
    if format == Format::Mp3 {
        return id3;
    }
    let mut out = chunk(b"LIST", &info);
    out.extend(chunk(b"id3 ", &id3));
    out
}

fn mp3_silence(path: &Path, seconds: u32, metadata: &[u8]) -> Result<()> {
    const MONO_MPEG1_LAYER3_32K_48KHZ: [u8; 4] = [0xff, 0xfb, 0x14, 0xc0];
    const SAMPLES_PER_FRAME: u32 = 1152;
    const FRAME_BYTES: usize = 96;
    let mut frame = [0; FRAME_BYTES];
    frame[..4].copy_from_slice(&MONO_MPEG1_LAYER3_32K_48KHZ);
    let mut file = std::io::BufWriter::new(File::create_new(path)?);
    file.write_all(metadata)?;
    for _ in 0..(seconds * 48000).div_ceil(SAMPLES_PER_FRAME) {
        file.write_all(&frame)?;
    }
    file.flush()?;
    Ok(())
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

fn portable_data(root: &Path) -> Result<PathBuf> {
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
    Ok(root.join("TestData"))
}

fn generate_file(folder: &Path, album: &str, opts: &Options, i: u32) -> Result<PathBuf> {
    let seconds = i + 5;
    let stem = folder.join(format!("MBRC Synthetic {i:02} - Silence {seconds}s"));
    let metadata = if opts.format == Format::Mp3 || opts.genre.is_some() || opts.import {
        tags(opts.format, opts.fixture(album, i))
    } else {
        Vec::new()
    };
    let path = stem.with_extension(match opts.format {
        Format::Wav => "wav",
        Format::Mp3 => "mp3",
    });
    match opts.format {
        Format::Wav => silence(&path, seconds, &metadata)?,
        Format::Mp3 => mp3_silence(&path, seconds, &metadata)?,
    }
    Ok(path)
}

fn monitored_media(data: &Path) -> Result<PathBuf> {
    let library = data.join("TestLibrary");
    if crate::stage::present(&library)? {
        check(&library, true)?;
    }
    Ok(library.join("Media"))
}

pub fn create(root: &Path, opts: &Options, remote: bool) -> Result<PathBuf> {
    opts.validate()?;
    let data = portable_data(root)?;
    if !data.try_exists()? {
        fs::create_dir(&data)?
    }
    check(&data, true)?;
    let watched = monitored_media(&data)?;
    if opts.import {
        check(&watched, true)
            .map_err(|_| "prepare TestData/TestLibrary/Media in the disposable library first")?;
    }
    if remote {
        let mut batches = 0;
        for folder in [&data, &watched, &data.join("AutoImport")] {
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
        generate_file(batch.path(), album, opts, i)?;
    }
    cleanup::record(root, album, opts)?;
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
            let expected = opts.fixture(album, i);
            items.iter().any(|item| {
                item.album == expected.album
                    && item.title == expected.title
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
            format: Format::Wav,
            preset: None,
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
        fs::create_dir(root.join("TestData/AutoImport")).unwrap();
        assert!(create(root, &opts, true).is_err());
        let watched = root.join("TestData/TestLibrary/Media");
        fs::create_dir_all(&watched).unwrap();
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
    fn v2_preset_keeps_batch_identity_and_exposes_expected_tags() {
        let opts = Options::parse(&["--preset".into(), "v2".into(), "--import".into()]).unwrap();
        let report = opts.report("batch");
        assert_eq!(report["count"], 8);
        assert_eq!(report["format"], "mp3");
        let items = report["fixtures"].as_array().unwrap();
        assert_eq!(items[1]["genre"], "Jazz; Fusion");
        assert_eq!(items[2]["genre"], "Fusion");
        assert_eq!(items[3]["genre"], "");
        assert_eq!(items[4]["year"], "");
        assert_ne!(items[0]["artist"], items[7]["artist"]);
        let returned: Vec<_> = items
            .iter()
            .map(|t| serde_json::json!({"album":t["album"],"title":t["title"],"genre":[]}))
            .collect();
        let response = serde_json::to_string(&returned).unwrap();
        assert!(confirmed(&response, "batch", &opts));
        assert!(!confirmed(&response, "other", &opts));
        for invalid in [
            "1 --preset v2",
            "--preset v3",
            "--preset v2 --genre rock",
            "--format wav --preset v2",
        ] {
            assert!(
                Options::parse(
                    &invalid
                        .split_whitespace()
                        .map(Into::into)
                        .collect::<Vec<_>>()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn mp3_import_has_id3_and_complete_silent_frames() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        File::create(root.join("MusicBee.exe")).unwrap();
        fs::create_dir_all(root.join("TestData/TestLibrary/Media")).unwrap();
        let opts = Options::parse(&[
            "2".into(),
            "--format".into(),
            "mp3".into(),
            "--import".into(),
            "--genre".into(),
            "Été".into(),
        ])
        .unwrap();
        let batch = create(root, &opts, true).unwrap();
        for (index, frames) in [(1, 250), (2, 292)] {
            let path = batch.join(format!(
                "MBRC Synthetic {index:02} - Silence {}s.mp3",
                index + 5
            ));
            let bytes = fs::read(&path).unwrap();
            assert!(bytes.starts_with(b"ID3\x03"));
            let offset = 10
                + bytes[6..10]
                    .iter()
                    .fold(0usize, |size, &byte| (size << 7) + usize::from(byte));
            assert!(bytes[..offset].windows(4).any(|s| s == b"TCON"));
            assert!(
                bytes[..offset]
                    .windows(6)
                    .any(|s| s == [201, 0, 116, 0, 233, 0])
            );
            assert_eq!(bytes.len() - offset, frames * 96);
            for frame in bytes[offset..].as_chunks::<96>().0 {
                assert_eq!(&frame[..4], &[255, 251, 20, 192]);
                assert!(frame[4..].iter().all(|&b| b == 0));
            }
            assert!(mp3_silence(&path, 6, &[]).is_err());
        }
    }

    #[test]
    fn format_is_closed_and_defaults_to_wav() {
        assert_eq!(Options::parse(&[]).unwrap().format, Format::Wav);
        for flags in ["--format", "--format ../mp3", "--format wav --format mp3"] {
            assert!(
                Options::parse(&flags.split_whitespace().map(Into::into).collect::<Vec<_>>())
                    .is_err()
            );
        }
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
    fn rejects_redirected_library() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        File::create(root.path().join("MusicBee.exe")).unwrap();
        fs::create_dir(root.path().join("TestData")).unwrap();
        fs::create_dir(other.path().join("Media")).unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("TestData/TestLibrary")).unwrap();
        let opts = Options::parse(&["1".into(), "--import".into()]).unwrap();
        assert!(create(root.path(), &opts, true).is_err());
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
