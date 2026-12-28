use crate::{
    bundle::{self, FILES, Hashes},
    release,
    stage::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct State {
    original: Option<Hashes>,
    release: Option<String>,
    installed: Option<Hashes>,
}

pub enum Change<'a> {
    Archive,
    Restore,
    Install(&'a str, &'a Path, &'a Hashes),
}

fn store(root: &Path) -> PathBuf {
    root.join(".mbrc-plugin")
}

fn directory(path: &Path) -> Result<()> {
    if !stage::present(path)? {
        fs::create_dir(path)?;
    }
    stage::check(path, true)
}

fn hashes(dir: &Path) -> Result<Hashes> {
    stage::check(dir, true)?;
    bundle::write_files(dir, io::sink())
}

impl State {
    pub fn load(root: &Path) -> Result<Self> {
        let base = store(root);
        if !stage::present(&base)? {
            return Ok(Self::default());
        }
        stage::check(&base, true)?;
        if stage::present(&base.join("pending"))? {
            return Err(
                "interrupted plugin switch; keep MusicBee closed and inspect .mbrc-plugin".into(),
            );
        }
        let path = base.join("state.json");
        if !stage::present(&path)? {
            return Ok(Self::default());
        }
        stage::check(&path, false)?;
        if path.metadata()?.len() > 4096 {
            return Err("invalid plugin state".into());
        }
        let state: Self = serde_json::from_slice(&fs::read(path)?)?;
        if let Some(tag) = &state.release {
            release::version(tag)?;
        }
        if state.release.is_some() != state.installed.is_some()
            || (state.release.is_some() && state.original.is_none())
        {
            return Err("inconsistent plugin state".into());
        }
        Ok(state)
    }

    pub fn managed(&self) -> bool {
        self.original.is_some()
    }
    fn slot(&self) -> Option<&str> {
        if self.managed() {
            self.release.as_deref()
        } else {
            Some("original")
        }
    }
    pub fn mode(&self) -> &'static str {
        match self.slot() {
            None => "baseline",
            Some(tag) if tag.starts_with("v1.") => "legacy",
            _ => "api",
        }
    }
    pub fn validate(&self, root: &Path) -> Result<Option<Hashes>> {
        let live = root.join("Plugins");
        stage::check(&live, true)?;
        if let Some(expected) = &self.original
            && hashes(&store(root).join("original"))? != *expected
        {
            return Err("original plugin archive changed".into());
        }
        if self.slot().is_none() {
            for name in FILES {
                if stage::present(&live.join(name))? {
                    return Err("unexpected plugin in baseline".into());
                }
            }
            return Ok(None);
        }
        let current = hashes(&live)?;
        if let Some(expected) = &self.installed
            && expected != &current
        {
            return Err("installed release changed".into());
        }
        Ok(Some(current))
    }

    pub fn status(&self, root: &Path, player: String) -> Result<String> {
        let files = self.validate(root)?;
        let version = self.release.as_deref().map(|s| &s[1..]).or_else(|| {
            player
                .split_whitespace()
                .find_map(|s| s.strip_prefix("plugin="))
                .filter(|s| !s.is_empty() && *s != "none")
        });
        Ok(serde_json::json!({
            "state":self.slot().unwrap_or("baseline"),
            "version":version,
            "running":player!="stopped",
            "ready":player.starts_with("ready pid="),
            "mode":self.mode(),
            "archived":self.managed(),
            "sha256":files,
            "player":player
        })
        .to_string())
    }
}

#[derive(Default)]
struct Moves(Vec<(PathBuf, PathBuf)>);
impl Moves {
    fn transfer(&mut self, from: &Path, to: &Path, dir: bool) -> Result<()> {
        stage::check(from, dir)?;
        if stage::present(to)? {
            return Err(format!("occupied plugin destination {}", to.display()).into());
        }
        fs::rename(from, to)?;
        self.0.push((to.to_owned(), from.to_owned()));
        Ok(())
    }
    fn undo(self) -> Result<()> {
        for (from, to) in self.0.into_iter().rev() {
            if stage::present(&to)? {
                return Err("rollback destination occupied".into());
            }
            fs::rename(from, to)?;
        }
        Ok(())
    }
}

pub fn switch(
    root: &Path,
    old: &State,
    change: Change<'_>,
    mut player: impl FnMut(&str, &str) -> Result<String>,
) -> Result<String> {
    let live = root.join("Plugins");
    let app = root.join("AppData");
    stage::check(&app, true)?;
    let settings = app.join("mb_remote");
    if stage::present(&settings)? {
        stage::check(&settings, true)?;
    }
    let current = old.validate(root)?;
    let mut next = State {
        original: old.original.clone().or(current),
        ..Default::default()
    };
    let base = store(root);
    directory(&base)?;
    let original = base.join("original");
    directory(&original)?;
    let scratch = tempfile::tempdir_in(&base)?;
    let incoming = scratch.path().join("incoming");
    let outgoing = scratch.path().join("outgoing");
    fs::create_dir(&outgoing)?;
    match change {
        Change::Restore if old.managed() => next = State::default(),
        Change::Restore => return Err("no archived plugin".into()),
        Change::Archive => (),
        Change::Install(tag, dir, expected) => {
            release::version(tag)?;
            fs::create_dir(&incoming)?;
            if hashes(dir)? != *expected {
                return Err("release changed after verification".into());
            }
            for name in FILES {
                fs::copy(dir.join(name), incoming.join(name))?;
            }
            if hashes(&incoming)? != *expected {
                return Err("staged release changed".into());
            }
            next.release = Some(tag.to_owned());
            next.installed = Some(expected.clone());
        }
    }
    if old.slot() == next.slot() {
        return Err("plugin state already selected".into());
    }
    let config = base.join("settings");
    directory(&config)?;
    if let Some(slot) = old.slot()
        && stage::present(&config.join(slot))?
    {
        return Err("saved settings already exist for active plugin".into());
    }
    if old.slot().is_none() && stage::present(&settings)? {
        return Err("unexpected baseline plugin settings".into());
    }
    let mut receipt = tempfile::NamedTempFile::new_in(&base)?;
    serde_json::to_writer(&mut receipt, &next)?;
    receipt.as_file().sync_all()?;
    let pending = base.join("pending");
    let running = player("status", old.mode())? != "stopped";
    let mut marker = fs::File::create_new(&pending)?;
    writeln!(
        marker,
        "{} -> {} ({})",
        old.slot().unwrap_or("baseline"),
        next.slot().unwrap_or("baseline"),
        scratch.path().display()
    )?;
    drop(marker);
    if stage::present(&root.join(".mbrc-install.lock"))? {
        fs::remove_file(pending)?;
        return Err("manual installation in progress".into());
    }
    if let Err(error) = player("stop", old.mode()) {
        fs::remove_file(pending)?;
        return Err(error);
    }
    let mut moves = Moves::default();
    let mut starting = false;
    let mut fresh = false;
    let result = (|| -> Result<String> {
        old.validate(root)?;
        if let Some(slot) = old.slot() {
            let destination = if old.managed() { &outgoing } else { &original };
            for name in FILES {
                moves.transfer(&live.join(name), &destination.join(name), false)?;
            }
            if stage::present(&settings)? {
                moves.transfer(&settings, &config.join(slot), true)?;
            }
        }
        if let Some(slot) = next.slot() {
            let source = if next.managed() { &incoming } else { &original };
            for name in FILES {
                moves.transfer(&source.join(name), &live.join(name), false)?;
            }
            let saved = config.join(slot);
            if stage::present(&saved)? {
                moves.transfer(&saved, &settings, true)?;
            } else {
                fresh = true;
            }
        }
        next.validate(root)?;
        if !next.managed() && Some(hashes(&live)?) != old.original {
            return Err("restored archive mismatch".into());
        }
        starting = true;
        let ready = player("start", next.mode())?;
        let status = next.status(root, ready)?;
        receipt.persist(base.join("state.json"))?;
        Ok(status)
    })();
    match result {
        Ok(status) => {
            fs::remove_file(pending)?;
            Ok(status)
        }
        Err(error) => {
            let rollback = (|| -> Result<()> {
                if starting {
                    player("stop", next.mode())?;
                }
                if fresh && stage::present(&settings)? {
                    stage::check(&settings, true)?;
                    fs::rename(&settings, config.join(next.slot().unwrap()))?;
                }
                moves.undo()?;
                old.validate(root)?;
                fs::remove_file(&pending)?;
                if running {
                    player("start", old.mode())?;
                }
                Ok(())
            })();
            if let Err(reason) = rollback {
                let path = scratch.keep();
                return Err(format!(
                    "plugin switch failed ({error}), recovery failed ({reason}), inspect {}",
                    path.display()
                )
                .into());
            }
            Err(format!("previous plugin state restored after failed switch: {error}").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<tempfile::TempDir> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        for (dir, bytes) in [("Plugins", "dev"), ("build", "production")] {
            fs::create_dir(root.join(dir))?;
            for name in FILES {
                fs::write(root.join(dir).join(name), bytes)?;
            }
        }
        fs::create_dir_all(root.join("AppData/mb_remote"))?;
        fs::write(root.join("AppData/mb_remote/settings"), "original")?;
        fs::write(root.join("AppData/library"), "untouched")?;
        fs::write(root.join("Plugins/another.dll"), "other")?;
        Ok(temp)
    }
    fn player(action: &str, mode: &str) -> Result<String> {
        Ok(format!("{action} {mode}"))
    }

    #[test]
    fn round_trip_isolates_settings_and_keeps_original_across_versions() -> Result<()> {
        let temp = fixture()?;
        let root = temp.path();
        let config = root.join("AppData/mb_remote");
        let original = hashes(&root.join("Plugins"))?;
        let build = root.join("build");
        let expected = hashes(&build)?;
        let apply = |change| switch(root, &State::load(root)?, change, player);
        apply(Change::Archive)?;
        assert!(!config.exists());
        assert!(FILES.iter().all(|n| !root.join("Plugins").join(n).exists()));
        assert!(apply(Change::Archive).is_err());
        apply(Change::Install("v1.5.0", &build, &expected))?;
        assert_eq!(State::load(root)?.mode(), "legacy");
        assert!(!config.exists());
        fs::create_dir(&config)?;
        fs::write(config.join("settings"), "stable")?;
        apply(Change::Install("v2.0.0", &build, &expected))?;
        assert!(!config.exists());
        apply(Change::Archive)?;
        apply(Change::Install("v1.5.0", &build, &expected))?;
        assert_eq!(fs::read_to_string(config.join("settings"))?, "stable");
        apply(Change::Restore)?;
        assert_eq!(hashes(&root.join("Plugins"))?, original);
        assert_eq!(fs::read_to_string(config.join("settings"))?, "original");
        assert_eq!(
            fs::read_to_string(root.join("AppData/library"))?,
            "untouched"
        );
        assert_eq!(
            fs::read_to_string(root.join("Plugins/another.dll"))?,
            "other"
        );
        assert!(apply(Change::Restore).is_err());
        Ok(())
    }

    #[test]
    fn failed_launch_rolls_back_binaries_and_settings() -> Result<()> {
        let temp = fixture()?;
        let root = temp.path();
        let original = hashes(&root.join("Plugins"))?;
        let build = root.join("build");
        let expected = hashes(&build)?;
        let mut restarted = false;
        let config = root.join("AppData/mb_remote");
        let error = switch(
            root,
            &State::default(),
            Change::Install("v1.5.0", &build, &expected),
            |action, mode| {
                if action == "start" && mode == "legacy" {
                    fs::create_dir(&config)?;
                    fs::write(config.join("settings"), "new")?;
                    return Err("failed startup".into());
                }
                if action == "start" {
                    restarted = true;
                }
                player(action, mode)
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("failed startup") && restarted);
        assert_eq!(original, hashes(&root.join("Plugins"))?);
        assert_eq!(fs::read_to_string(config.join("settings"))?, "original");
        assert!(!State::load(root)?.managed());
        Ok(())
    }

    #[test]
    fn partial_move_and_tampered_archive_fail_closed() -> Result<()> {
        let temp = fixture()?;
        let root = temp.path();
        let original = hashes(&root.join("Plugins"))?;
        let saved = store(root).join("original/mbrc_core.dll");
        fs::create_dir_all(saved.parent().unwrap())?;
        fs::write(&saved, "conflict")?;
        assert!(switch(root, &State::default(), Change::Archive, player).is_err());
        assert_eq!(hashes(&root.join("Plugins"))?, original);
        fs::remove_file(&saved)?;
        switch(root, &State::default(), Change::Archive, player)?;
        fs::write(saved, "changed")?;
        assert!(switch(root, &State::load(root)?, Change::Restore, |_, _| panic!()).is_err());
        fs::write(store(root).join("pending"), "interrupted")?;
        assert!(State::load(root).is_err());
        Ok(())
    }
}
