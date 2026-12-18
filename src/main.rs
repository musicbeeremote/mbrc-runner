use serde::Serialize;
use std::collections::BTreeMap;
use std::env;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};

const USAGE: &str = "mbrc-runner plan <repository> [target] [--from <base>]";

#[derive(Serialize, PartialEq, Eq)]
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

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [cmd, repo, rest @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if cmd != "plan" {
        return Err(USAGE.into());
    }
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
    let result = plan(Path::new(repo), to, from)?;
    serde_json::to_writer_pretty(io::stdout().lock(), &result).map_err(|e| e.to_string())?;
    println!();
    Ok(())
}

fn main() -> ExitCode {
    if matches!(
        env::args_os().nth(1).as_deref().and_then(|v| v.to_str()),
        Some("-h" | "--help")
    ) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mbrc-runner: {error}");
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
