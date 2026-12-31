# mbrc-runner

Stage, build and test committed source on a Windows VM. The included profile
targets the [MusicBee Remote plugin](https://github.com/musicbeeremote/mbrc-plugin).

The CLI reads Git objects and leaves the checkout unchanged. You can inspect
a plan, stage a local snapshot, sync over QUIC, or run a full verification.

For a VM with a media library, [separate the broker, builder and test desktop](docs/isolation.md) before running builds.

[Set up a Linux client and Windows worker](docs/setup.md) for a new machine.
[Verify downloads](docs/release.md), then [pair the two machines](docs/setup.md#pair-linux-and-windows-over-quic) and run `mbrc-runner check "$destination"` before sending source.

[Set up the desktop companion](docs/setup.md#guided-windows-setup) to control the portable test player and deploy reviewed builds.

## What's new in v0.8.0

- [Select a prepared library](docs/setup.md#select-a-prepared-musicbee-library)
  with `mbrc-runner desktop @desktop start --library test` or `--library nas`.
  Selection restarts a running player. Disconnect the NAS before testing
  and confirm the active library before making changes.
- Update both runners and change the disposable library's monitored folder
  from `TestData/AutoImport` to `TestData/TestLibrary/Media` before using
  [automatic import](docs/isolation.md#disposable-tracks).
- [Manage deployment backups](docs/setup.md#manage-deployment-backups).
  The runner keeps the three most recent confirmed backups and preserves
  failed or interrupted deployments for recovery.

## Added in v0.7.0

- [Verify runner updates](docs/release.md#updating-an-installed-runner) from
  the Windows tray or run `mbrc-runner update --check` on Linux.
- Inspect disk usage with `mbrc-runner check @build`. Preview a full
  [Cargo cache cleanup](docs/worker.md#build-cache) with
  `mbrc-runner clean @build --dry-run`. Workers now prefer stale
  incremental builds when space runs low.
- [Generate disposable tracks](docs/isolation.md#disposable-tracks) on the
  paired desktop in WAV or 32 kbps MP3 format with custom genres and optional monitored-folder import.
  [Preview cleanup](docs/isolation.md#clean-one-generated-batch) before removing one unchanged batch.
- Use the [v2 test library](docs/isolation.md#repeatable-v2-library) for genre
  and sorting checks. [Compare saved runs](docs/roadmap.md#compare-saved-runs)
  to measure resource changes across plugin versions.

## Added in v0.6.0

- [Compare plugin versions](docs/setup.md#compare-plugin-versions) using a
  signed production release, your development build or a plugin-free baseline.
  Each release keeps separate settings. Restore the original when finished.
- [Prepare an agent session](#set-up-the-environment-for-agents) with the
  versioned Linux skill, local-only version selection and JSON readiness.
- [Identify Windows processes](docs/setup.md#windows-processes) by role.
  Existing scheduled tasks and firewall rules keep working with their
  original paths. Migration to dedicated executables is optional.
- [Save a read-only NAS login](docs/setup.md#use-the-optional-windows-tray)
  separately from the launcher login. Connecting the drive remains manual.

**Upgrading from v0.5.0** — finish active builds and choose **Exit** from the
old tray before running Windows setup. See [pausing workers](docs/setup.md#pausing-workers-during-upgrades).
Upgrade both ends before switching plugins. Reopen **MusicBee Remote Runner
Tray** and run `mbrc-runner doctor` to check the paired environment.

See also [monitoring](docs/roadmap.md#monitor-musicbee),
[restart cycles](docs/roadmap.md#automate-lifecycle-checks),
[build cache management](docs/worker.md#build-cache) and the
[app test matrix](docs/setup.md#app-compatibility-matrix).

## Install on Linux

From a trusted checkout with the [release keys](docs/release.md) pinned,
run `bash scripts/install-linux.sh` to verify the latest stable release and
install it in `~/.local/bin`. Use `bash scripts/install-linux.sh --check`
to verify an existing installation. See [prerequisites and pairing](docs/setup.md).

On 0.3.0 or later, run `mbrc-runner setup` to pair or reuse existing profiles,
then `mbrc-runner doctor` to check the connections. See the [guided Linux setup](docs/setup.md#guided-linux-setup).

## Set up the environment for agents

The operator prepares the runner and pairs the required profiles before
handing off a test. Use `@build` for trusted committed builds and a separate
`@desktop` for portable player control. Check both with `mbrc-runner doctor`.
Use a disposable local library for tests that change media or library state.

Starting with v0.6.0 the Linux installer places the agent-neutral Markdown
skill from the verified package at
`~/.local/share/mbrc-runner/v<version>/skills/mbrc-runner/SKILL.md`.
Use the numeric CLI version in the path. The installer's `--check` mode
compares both the CLI and the matching skill. The skill needs no sibling
checkout or agent-specific integration.

For version switching, the operator can prepare each approved release
before the session, for example with `mbrc-runner plugin fetch v1.5.0`.
Agents use `plugin select` with the paired desktop. It accepts only a
verified version already present in that user's local cache. The operator
and agent must share the same cache location.

## Try it

Install Git and Rust through rustup. Run from this repository with a local
checkout containing the commits of interest.

```sh
cargo build --locked
cargo run --locked -- plan ../mbrc-plugin
cargo run --locked -- plan ../mbrc-plugin HEAD --from HEAD~1
```

The syntax is `mbrc-runner plan <repository> [target] [--from <base>]`.
The target defaults to HEAD. Omit the base to request a full snapshot.
Use the commit last synchronized successfully as the base for a delta.

## Read the plan

Each successful command emits one JSON object. A failed command exits
nonzero and reports the error on standard error.

| Field | Meaning |
| --- | --- |
| `version` | Output format version, currently 1 |
| `base`, `target` | Resolved Git commit IDs. A full snapshot has a null base. |
| `write` | Sorted path map with blob ID (`oid`), byte count and executable flag |
| `remove` | Sorted paths present only in the base |
| `write_bytes` | Sum of written blob sizes before compression or deduplication |

The planner includes mode changes. It represents renames as removals and writes.
It uses Git blob contents, so checkout filters, Git LFS downloads, staged edits,
uncommitted edits and untracked files are excluded. Both snapshots must contain
only regular files with UTF-8 paths. Submodules and symlinks fail the plan.

Inspect plans before sharing them. Paths may reveal private information.
A plan is a description of Git trees. It does not validate destination paths
or authorize writes on Windows.

## Stage a local snapshot

Choose a private, disposable store outside the checkout. Its parent must exist.
Start with an empty or new directory and use one writer at a time.

```sh
cargo run --locked -- stage ../mbrc-plugin ../runner-store HEAD~1
cargo run --locked -- stage ../mbrc-plugin ../runner-store HEAD --from HEAD~1
```

The target defaults to HEAD. Each run creates a complete directory under the
store. The JSON result names that directory in `generation`. The runner replaces
`current.json` only after verifying the files with SHA-256. Keep the store and
manifest trusted and never run builds inside the store.

When the published commit matches `--from`, unchanged files are copied from
the previous generation and checked against its manifest. Otherwise all files
come from Git. A cache integrity error stops publication. Retry without
`--from` to rebuild from Git.

Older and interrupted generations consume disk space until removed manually.
If the first run was interrupted before publication, retry in an empty store.
Staging rejects unsafe Windows names, case collisions and names containing
`~`. Limits are 100,000 files, 64 MiB per file, 1 GiB total, 1,024 UTF-8 bytes
per relative path and 255 UTF-16 code units per component.

## Sync to a worker

Pair a dedicated QUIC client and a restricted worker using the
[worker setup and protocol](docs/worker.md). Review the committed content and
confirm the destination before transferring source.

```sh
cargo run --locked -- sync ../mbrc-plugin "$destination" HEAD
```

The target defaults to HEAD. The worker requests file bodies whose SHA-256
digest differs from the last published file at the same path. The result
reports the commit, generation, files transferred (`written`) and files
copied from the previous snapshot (`reused`).

## Verify a commit

Enable the [operator profile](docs/worker.md#enable-verification) on a
disposable Windows VM. Only submit trusted source. Builds execute project code.

```sh
cargo run --locked -- verify ../mbrc-plugin "$destination" HEAD
```

With the same arguments as `sync`, `verify` syncs once and runs the Release
build, Rust workspace tests and C# tests in a separate job directory. Logs
stream to stderr. JSON on stdout includes the source commit, sync counts,
job ID, stage durations and exit codes, test counts and worker-relative
artifact path. The CLI exits nonzero on failure. Check `job.passed` before
using an artifact. Verification leaves MusicBee untouched.

## Cancel verification

Once the worker starts the job, stderr shows a line like `Job job-Ab12Cd`.
From a second terminal, pass that ID and the same QUIC destination.

```sh
mbrc-runner cancel "$destination" job-Ab12Cd
```

The response acknowledges the request. The original verification exits
nonzero and reports `cancelled: true` on the interrupted stage. Disconnecting
alone may leave a build running.

The remote worker keeps its two newest recorded snapshots and jobs, plus
the last successful job if older. Save artifacts you need to keep longer.
See [worker operations](docs/worker.md#operations) for exceptions.

## Contributing

See the [roadmap](docs/roadmap.md) and [contributor checks](AGENTS.md).
Use synthetic repositories for tests. Keep private machine settings and
artifacts outside this repository.

Released under the [MIT license](LICENSE).
