mod bundle;
mod cache;
mod client;
mod cycles;
mod desktop;
mod lifecycle;
mod monitor;
mod plugin;
mod quic;
mod release;
mod stage;
mod tracks;
mod transport;
mod update;
mod verify;
use serde::Serialize;
use std::collections::BTreeMap;
use std::env;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};

const USAGE: &str = "mbrc-runner setup\nmbrc-runner update [--check|--rollback]\nmbrc-runner doctor\nmbrc-runner pair <identity> client|server\nmbrc-runner clean <destination> [--dry-run]\nmbrc-runner cache <destination> [--clean]\nmbrc-runner check <destination>\nmbrc-runner plan <repository> [target] [--from <base>]\nmbrc-runner stage <repository> <store> [target] [--from <base>]\nmbrc-runner sync <repository> <destination> [target]\nmbrc-runner verify <repository> <destination> [target]\nmbrc-runner fetch <report.json> <destination> <output-parent>\nmbrc-runner cancel <destination> <job-id>\nmbrc-runner worker <root> [--profile <absolute-path>]\nmbrc-runner quic-init <identity> server|client\nmbrc-runner quic-enroll <identity> <peer-certificate> <sha256>\nmbrc-runner quic-revoke <identity>\nmbrc-runner quic-broker <ip:port> <server-identity> <loopback:port> <client-identity>\nmbrc-runner quic-listen <ip:port> <identity> <root> [--profile <absolute-path>]\nmbrc-runner test-tracks <portable-root|@desktop> [count|--preset v2] [--format wav|mp3] [--genre NAME] [--import]\nmbrc-runner desktop <destination> clean-tracks <batch> --dry-run|--apply\nmbrc-runner desktop <destination> test-tracks [count|--preset v2] [--format wav|mp3] [--genre NAME] [--import]\nmbrc-runner cycles <destination> <count>\nmbrc-runner compare <reference.jsonl> <candidate.jsonl>\nmbrc-runner monitor <destination> [samples] [interval-seconds]\nmbrc-runner desktop <destination> status|start|stop|restart\nmbrc-runner desktop <destination> start|restart --library test|nas\nmbrc-runner plugin fetch <vX.Y.Z>\nmbrc-runner desktop <destination> plugin archive|restore|status\nmbrc-runner desktop <destination> plugin install <vX.Y.Z>\nmbrc-runner desktop <destination> plugin select <vX.Y.Z>\nmbrc-runner desktop <destination> deploy <report.json> <bundle>\nmbrc-runner quic-desktop <ip:port> <identity> <portable-root>\ndestination = quic://ip:port, @build or @desktop";

#[derive(Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct File {
    oid: String,
    executable: bool,
    bytes: u64,
}

type Tree = BTreeMap<String, File>;

#[derive(Serialize)]
struct Plan {
    version: u8,
    base: Option<String>,
    target: String,
    write: Tree,
    remove: Vec<String>,
    write_bytes: u64,
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args)
        .output()
        .map_err(|error| format!("git in {}: {error}", repo.display()))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout).map_err(|_| "non-UTF-8 Git path".into())
}

fn resolve(repo: &Path, revision: &str) -> Result<String, String> {
    if revision.is_empty() || revision.starts_with('-') {
        return Err("invalid revision".into());
    }
    let spec = format!("{revision}^{{commit}}");
    git(repo, &["rev-parse", "--verify", "--end-of-options", &spec]).map(|s| s.trim().to_owned())
}

fn parse_tree(output: &str) -> Result<Tree, String> {
    let mut tree = Tree::new();
    for record in output.split_terminator('\0') {
        let (header, path) = record.split_once('\t').ok_or("invalid tree entry")?;
        let fields: Vec<_> = header.split_whitespace().collect();
        let [mode @ ("100644" | "100755"), "blob", oid, size] = fields.as_slice() else {
            return Err(format!("unsupported tree entry {path:?}"));
        };
        let file = File {
            oid: (*oid).to_owned(),
            executable: *mode == "100755",
            bytes: size
                .parse()
                .map_err(|_| format!("invalid size for {path:?}"))?,
        };
        tree.insert(path.to_owned(), file);
    }
    Ok(tree)
}

fn files(repo: &Path, commit: &str) -> Result<Tree, String> {
    parse_tree(&git(repo, &["ls-tree", "-rlz", "--full-tree", commit])?)
}

fn plan(repo: &Path, revision: &str, from: Option<&str>) -> Result<Plan, String> {
    let target = resolve(repo, revision)?;
    let base = from.map(|r| resolve(repo, r)).transpose()?;
    let mut write = files(repo, &target)?;
    let previous = base
        .as_deref()
        .map(|id| files(repo, id))
        .transpose()?
        .unwrap_or_default();
    let remove = previous
        .keys()
        .filter(|path| !write.contains_key(*path))
        .cloned()
        .collect();
    write.retain(|path, file| previous.get(path) != Some(file));
    let write_bytes = write.values().map(|file| file.bytes).sum();
    Ok(Plan {
        version: 1,
        base,
        target,
        write,
        remove,
        write_bytes,
    })
}

fn run(args: &[std::ffi::OsString]) -> Result<(), String> {
    if let [op, action, tag] = args
        && op == "plugin"
        && action == "fetch"
    {
        let (_, path) = release::cached(tag.to_str().ok_or(USAGE)?).map_err(|e| e.to_string())?;
        println!("{}", path.display());
        return Ok(());
    }
    if args == ["update", "--check"] {
        return update::check().map_err(|e| e.to_string());
    }
    #[cfg(unix)]
    if args == ["update"] || args == ["update", "--rollback"] {
        return update::install(args.len() == 2).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    if args == ["update", "--stage"] || args == ["update", "--stage", "--rollback"] {
        return update::stage(args.len() == 3).map_err(|e| e.to_string());
    }
    if args == ["setup"] {
        return client::setup().map_err(|e| e.to_string());
    }
    if args == ["doctor"] {
        return client::doctor().map_err(|e| e.to_string());
    }
    let [cmd, repo, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    if cmd == "clean" {
        let destination = repo.to_str().ok_or(USAGE)?;
        return match rest {
            [] => transport::clean_cache(destination),
            [flag] if flag == "--dry-run" => transport::preview_clean(destination),
            _ => return Err(USAGE.into()),
        }
        .map_err(|e| e.to_string());
    }
    if cmd == "cache" {
        let destination = repo.to_str().ok_or(USAGE)?;
        return match rest {
            [] => transport::cache_status(destination),
            [flag] if flag == "--clean" => transport::clean_cache(destination),
            _ => return Err(USAGE.into()),
        }
        .map_err(|e| e.to_string());
    }
    if cmd == "test-tracks" {
        if repo == "@desktop" || repo.to_str().is_some_and(|s| s.starts_with("quic://")) {
            let mut action = vec!["test-tracks".into()];
            action.extend_from_slice(rest);
            return desktop::client(repo.to_str().ok_or(USAGE)?, &action)
                .map_err(|e| e.to_string());
        }
        let opts = tracks::Options::parse(rest).map_err(|e| e.to_string())?;
        if opts.import {
            return Err("use the paired desktop for verified import".into());
        }
        println!(
            "{}",
            tracks::create(Path::new(repo), &opts, false)
                .map_err(|e| e.to_string())?
                .display()
        );
        return Ok(());
    }
    if cmd == "cycles" {
        let [count] = rest else {
            return Err(USAGE.into());
        };
        return cycles::run(
            repo.to_str().ok_or(USAGE)?,
            count.to_str().and_then(|n| n.parse().ok()).ok_or(USAGE)?,
        )
        .map_err(|e| e.to_string());
    }
    if cmd == "compare" {
        let [candidate] = rest else {
            return Err(USAGE.into());
        };
        return monitor::compare::run(Path::new(repo), Path::new(candidate))
            .map_err(|e| e.to_string());
    }
    if cmd == "monitor" {
        return monitor::run(repo.to_str().ok_or(USAGE)?, rest).map_err(|e| e.to_string());
    }
    if cmd == "desktop" {
        return desktop::client(repo.to_str().ok_or(USAGE)?, rest).map_err(|e| e.to_string());
    }
    if cmd == "pair" {
        let [role] = rest else {
            return Err(USAGE.into());
        };
        return quic::pair(Path::new(repo), role.to_str().ok_or(USAGE)?).map_err(|e| e.to_string());
    }
    if cmd == "check" && rest.is_empty() {
        return transport::check(repo.to_str().ok_or(USAGE)?).map_err(|e| e.to_string());
    }
    if cmd.to_str().is_some_and(|s| s.starts_with("quic-")) {
        let dir = Path::new(repo);
        return match (cmd.to_str(), rest) {
            (Some("quic-init"), [role]) => quic::init(dir, role.to_str().ok_or(USAGE)?),
            (Some("quic-enroll"), [peer, hash]) => {
                quic::enroll(dir, Path::new(peer), hash.to_str().ok_or(USAGE)?)
            }
            (Some("quic-revoke"), []) => quic::revoke(dir),
            _ => return Err(USAGE.into()),
        }
        .map_err(|e| e.to_string());
    }
    if cmd == "fetch" {
        let [alias, parent] = rest else {
            return Err(USAGE.into());
        };
        return transport::fetch(
            Path::new(repo),
            alias.to_str().ok_or("invalid destination")?,
            Path::new(parent),
        )
        .map_err(|e| e.to_string());
    }
    if cmd == "cancel" {
        let [id] = rest else { return Err(USAGE.into()) };
        return transport::cancel(
            repo.to_str().ok_or("invalid destination")?,
            id.to_str().ok_or("invalid job ID")?,
        )
        .map_err(|e| e.to_string());
    }
    if cmd == "sync" || cmd == "verify" {
        let (host, to) = match rest {
            [host] => (host, "HEAD"),
            [host, to] => (host, to.to_str().ok_or("invalid revision")?),
            _ => return Err(USAGE.into()),
        };
        return transport::sync(
            Path::new(repo),
            host.to_str().ok_or("invalid destination")?,
            to,
            cmd == "verify",
        )
        .map_err(|e| e.to_string());
    }
    let (store, rest) = match (cmd.to_str(), rest) {
        (Some("stage"), [store, rest @ ..]) => (Some(Path::new(store)), rest),
        (Some("plan"), rest) => (None, rest),
        _ => return Err(USAGE.into()),
    };
    let revisions = rest
        .iter()
        .map(|v| v.to_str().ok_or("invalid revision"))
        .collect::<Result<Vec<_>, _>>()?;
    let (to, from) = match revisions.as_slice() {
        [] => ("HEAD", None),
        [to] => (*to, None),
        ["--from", base] => ("HEAD", Some(*base)),
        [to, "--from", base] => (*to, Some(*base)),
        _ => return Err(USAGE.into()),
    };
    let repo = Path::new(repo);
    let output = io::stdout().lock();
    if let Some(store) = store {
        let result = stage::stage(repo, store, to, from).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(output, &result)
    } else {
        serde_json::to_writer_pretty(output, &plan(repo, to, from)?)
    }
    .map_err(|e| e.to_string())?;
    println!();
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Cli,
    Broker,
    Builder,
    Desktop,
    Worker,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Cli => "mbrc-runner",
            Self::Broker => "mbrc-broker",
            Self::Builder => "mbrc-builder",
            Self::Desktop => "mbrc-desktop",
            Self::Worker => "mbrc-worker",
        }
    }
    fn for_command(cmd: &std::ffi::OsStr) -> Self {
        match cmd.to_str() {
            Some("quic-desktop") => Self::Desktop,
            Some("quic-broker") => Self::Broker,
            Some("quic-listen") => Self::Builder,
            Some("worker" | "desktop-worker") => Self::Worker,
            _ => Self::Cli,
        }
    }
    fn dispatch(self, args: &[std::ffi::OsString]) -> Result<(), String> {
        let Some(cmd) = args.first() else {
            return Err(USAGE.into());
        };
        let requested = Self::for_command(cmd);
        if self != Self::Cli && self != requested {
            return Err(format!("unsupported command for {}", self.name()));
        }
        if requested == Self::Cli {
            return run(args);
        }
        let [cmd, repo, rest @ ..] = args else {
            return Err(USAGE.into());
        };
        if cmd == "worker" {
            let profile = match rest {
                [] => None,
                [flag, path] if flag == "--profile" => Some(Path::new(path)),
                _ => return Err(USAGE.into()),
            };
            return transport::worker(Path::new(repo), profile).map_err(|e| e.to_string());
        }
        if cmd == "desktop-worker" && rest.is_empty() {
            return desktop::worker(Path::new(repo)).map_err(|e| e.to_string());
        }

        let mut executable = env::current_exe().map_err(|e| e.to_string())?;
        if self != Self::Cli {
            executable.set_file_name(format!("mbrc-worker{}", env::consts::EXE_SUFFIX));
        }
        match (cmd.to_str(), rest) {
            (Some("quic-desktop"), [identity, root]) => quic::desktop(
                repo.to_str()
                    .ok_or(USAGE)?
                    .parse()
                    .map_err(|_| "invalid listen address")?,
                Path::new(identity),
                Path::new(root),
                executable,
            ),
            (Some("quic-broker"), [identity, address, client]) => quic::broker(
                repo.to_str()
                    .ok_or(USAGE)?
                    .parse()
                    .map_err(|_| "invalid listen address")?,
                Path::new(identity),
                address
                    .to_str()
                    .ok_or(USAGE)?
                    .parse()
                    .map_err(|_| "invalid builder address")?,
                Path::new(client),
            ),
            (Some("quic-listen"), [identity, root, options @ ..]) => {
                let profile = match options {
                    [] => None,
                    [flag, path] if flag == "--profile" => Some(Path::new(path)),
                    _ => return Err(USAGE.into()),
                };
                quic::listen(
                    repo.to_str()
                        .ok_or(USAGE)?
                        .parse()
                        .map_err(|_| "invalid listen address")?,
                    Path::new(identity),
                    Path::new(root),
                    profile,
                    executable,
                )
            }

            _ => return Err(USAGE.into()),
        }
        .map_err(|e| e.to_string())
    }
}

pub fn entry(role: Role) -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let name = role.name();
    match args.first().and_then(|v| v.to_str()) {
        Some("-V" | "--version") => {
            println!("{name} {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("-h" | "--help") => {
            for line in USAGE.lines() {
                let cmd = line.split_whitespace().nth(1).unwrap();
                if role == Role::Cli || role == Role::for_command(cmd.as_ref()) {
                    println!("{}", line.replacen("mbrc-runner", name, 1));
                }
            }
            return ExitCode::SUCCESS;
        }
        _ => (),
    }
    match role.dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{name}: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_symlinks_submodules_and_missing_sizes() {
        for entry in [
            "120000 blob abc 4",
            "160000 commit abc -",
            "100644 blob abc -",
        ] {
            assert!(parse_tree(&format!("{entry}\tpath\0")).is_err());
        }
    }

    #[test]
    fn preserves_control_characters_in_git_paths() {
        let tree = parse_tree("100755 blob abc 2\ta\tb\nc\0").unwrap();
        assert!(tree["a\tb\nc"].executable);
    }
}
