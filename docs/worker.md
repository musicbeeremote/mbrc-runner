# Snapshot worker

Use the [guided setup](setup.md#guided-windows-setup) and [role isolation](isolation.md) instructions.

## Enable verification

The default worker only syncs. To enable verification install a reviewed
copy of [plugin.ps1](../profiles/plugin.ps1) outside the worker root.
Use an operator-owned directory and restrict the worker to read and execute
access to the profile and executable. Set the worker environment variable
`MBRC_TOOLS` to an absolute tools directory containing the prepared Cargo,
rustup and fnm installations in `cargo`, `rustup` and `bin`. Install MSBuild,
.NET Framework 4.8 tooling, the .NET SDK, Git and the plugin's pinned Rust
toolchain including the i686 MSVC target. Provision the web toolchain and
dependency caches for the worker account. The supplied profile checks the
active Rust target list and searches for MSBuild with Visual Studio Installer
and the standard edition paths before running the web setup.

Only enable builds for trusted sources on an isolated, disposable VM. Code
runs with the worker's privileges and has access to its writable caches, jobs
and snapshots. A fresh job directory isolates build outputs across runs.
It provides no security boundary against a malicious build.

## Build cache

The worker sets `CARGO_BUILD_BUILD_DIR` to `cargo-cache` under its private
root. Cargo reuses intermediates across serialized jobs. Each job keeps a
fresh source directory, Cargo target directory and managed outputs. Use
separate worker roots for unrelated repositories or trust domains.

From v0.7.0, `mbrc-runner check @build` also reports `available_bytes` and
`cargo_bytes` when the worker answers the optional usage query. Missing
fields mean unavailable statistics. A missing cache reports zero bytes.

With 0.5.0 or later at both ends, run `mbrc-runner cache @build` while idle for
available disk bytes, logical Cargo cache size, the cleanup threshold and
the build reserve. This command never requests deletion. Logical file lengths
can differ from allocated disk space, especially for hard links.

Preview the logical size with `mbrc-runner clean @build --dry-run`. The
preview holds no reservation. To free space, run `mbrc-runner clean @build`
(also available as `mbrc-runner cache @build --clean`) once the
builder is idle. This explicitly deletes all intermediates in the worker's
`cargo-cache`, even below the configured limit. The next verification rebuilds
them. The command returns `before` and `after` reports. The report separates
`logical_bytes_removed` from `reclaimed_bytes`, the observed increase in
free space, which can include unrelated disk activity. A missing cache is harmless.

Only the paired build client can request cleanup on a verification worker.
The worker uses the same exclusive lock as sync, fetch and verification.
If busy, it rejects the request. Retry after the operation completes.
The request uses protocol 7 and accepts no paths. The read-only query uses
protocol 6. If a connection drops during cleanup, check the cache again.

Before accepting file content the worker estimates the full snapshot size,
rounding each file to 4 KiB and allowing another 4 KiB per entry. Sync reserves
64 MiB more. Verification allows two copies plus 4 GiB on Windows or 64 MiB
on Unix. The plugin profile checks the Windows reserve again before building.

Verification checks `cargo-cache` under the worker lock. Above 8 GiB or
when available space falls short, it first removes incremental groups
unchanged for seven days, oldest directory first. It rechecks space after
each removal before considering whole incremental directories in debug,
release and plugin profiles, including target-specific builds. If necessary it clears
the remaining Cargo intermediates. It checks free space again and refuses
the transfer if the estimate still does not fit. Links inside the cache count
as zero bytes and are never followed. A redirected `cargo-cache` root fails
inspection. The worker does not prune external tool stores, job bundles,
MusicBee data or snapshots to meet this threshold.

Set `MBRC_CACHE_LIMIT_GIB` (default 8) and `MBRC_MIN_FREE_GIB` (default
4 on Windows) to positive whole GiB in the builder environment and restart
the builder. Use `MBRC_CACHE_LIMIT_GIB=unlimited` to disable the size
threshold while keeping the free-space check. Protocol 6 represents this
as the maximum unsigned 64-bit value. Invalid settings fail inspection. This is a
pre-build check. A running build can exceed it. Allow headroom for the largest
build and check the volume before a long test run.

## QUIC transport

Each command uses a new QUIC connection with TLS 1.3, ALPN `mbrc-runner/1`
and mutually authenticated, explicitly enrolled certificates. Both ends
check the exact peer certificate in addition to standard TLS validation.
A bidirectional stream carries the worker protocol. A separate
server-initiated stream carries diagnostic output. The listener launches
its own executable with the locally selected worker arguments.

The listener binds only when explicitly launched, caps concurrent sessions
at eight, allows ten seconds for connection setup and five minutes for
request upload. The build lock applies across listeners using
the same store. Only the operator chooses the executable, profile and
workspace. Revoking a peer prevents new requests. Stop the listener and
restart it when replacing a peer.

## Sync protocol v1

One QUIC connection carries one sync. JSON frames have a four-byte big-endian
length followed by at most 16 MiB of UTF-8 JSON. Both ends order paths by
their UTF-8 bytes.

1. The client sends a frame containing `version` (1), `target` (commit ID)
   and `tree` (the complete plan write map for a full snapshot).
2. The client sends one raw 32-byte SHA-256 digest per path.
3. The worker responds with a framed array of booleans. Each true entry
   requests that file's bytes. The client sends those bodies in order, at
   the exact sizes in the tree.
4. The worker validates incoming and reused data, publishes a fresh generation
   under `snapshots` and sends a framed report. Errors go to stderr and
   produce a nonzero exit. If the connection drops after publication, retry
   the same commit to confirm the result.

The commit ID is a client claim. Content hashes check transfer integrity.
Only allow trusted clients. The worker accepts no build command, profile or
destination argument over the protocol.

## Verify protocol v2

The request uses the same framing as sync with `version` set to 2 and
`verify` set to true. A sync-only worker rejects it before receiving files.
The worker holds its lock through publication and all build stages. It copies
the published tree to a new job directory and invokes the operator profile
with `-Stage build`, `-Stage rust` and `-Stage csharp` in order. C# tests
use the Release assemblies with `--no-build`. Stage failure, a missing
Release bundle file or a 30-minute stage timeout stops the sequence.

The final frame extends the sync report with `job`. Durations are in
milliseconds. Counts are parsed from English Rust and Microsoft.Testing.Platform
summaries and can be incomplete if the tools change output. Exit codes
determine test success. Retrying verification starts a fresh job.

## Cancellation protocol v3

A second QUIC connection sends one framed JSON object with `version` set to 3
and `cancel` set to the job ID from the log. This request is available only
on workers with verification enabled. It bypasses the build lock and
atomically renames that job's running marker. The returned frame echoes
the accepted request. An unknown, completed or previously cancelled job
fails the request. A disconnected client may leave a build running.

The worker checks for cancellation between stages and every 100 ms while
running a stage. Cancellation and timeout stop the stage's process group
on Unix or Job Object on Windows. The original request reports separate
`cancelled` and `timed_out` flags. A job that fails before its first stage
may return only an error. Cancellation does not roll back snapshot publication.

## Operations

An exclusive file lock serializes worker updates. A stalled client can hold
the lock until disconnected. Set session limits on the server and bound disk
usage externally. After sync or verification, the worker updates
`history.json` while holding the lock. It retains the two newest recorded
generations and two newest recorded jobs, plus the latest recorded successful
job if older.

Starting in 0.5.0 the worker records the snapshot and optional build directory
in `pending.json` before writing their contents. The next sync or verification
recovers under the same lock. It removes only the tracked unpublished snapshot,
keeps the generation named by `current.json` and records interrupted builds
without granting them successful status. An already recorded success remains
available for fetch. If recovery encounters a full disk or exhausted quota during
verification, the worker applies cache limits and retries once. Malformed
journals and permission errors fail without reclaiming the cache. If the tracked snapshot no longer exists, the worker clears the journal
and records any interrupted build. A journal that conflicts with a recorded
snapshot still on disk fails the request. Inspect the worker store before
retrying.

A missing generation named by a valid pointer triggers a full upload. If
the first transfer stopped before writing a pointer or journal, the worker
can also start fresh when only plain snapshot directories with generated
names remain. It leaves those untracked directories for manual review.
Malformed pointers and unexpected entries in a pointerless store fail closed.

History is saved before old directories are deleted. A directory that cannot
be deleted emits a warning, stays in the history and is retried after the next
sync or verification. Older, untracked directories require manual review.

Stop the worker before manual cleanup and preserve the generation named
by `snapshots/current.json`. If a cached file
fails verification, move the snapshots directory aside while idle and retry
a full sync. Never build in a published generation.

## Connection check

A framed request with `version` set to 4 and `check` set to true probes the worker without
taking the build lock. The response includes `version`, `worker` (the package
version) and `verification_enabled` (whether a profile was supplied).

## Retrieve a verified plugin bundle (protocol v5)

Upgrade both the client and the verification worker before using this command.
Version 0.1.0 does not produce the required hashes. Save the original report
on the trusted client and review the target commit before using its output.

```sh
mbrc-runner verify "$repo" "$MBRC_DESTINATION" "$commit" > verification.json &&
  mbrc-runner fetch verification.json "$MBRC_DESTINATION" .
```

The worker requires three nonempty Release files in the net48 output directory,
each at most 64 MiB. It compares SHA-256 hashes after the build and again after
tests. A passing report includes `job.plugin_sha256` in the fixed order
`mb_remote.dll`, `mbrc_core.dll`, `mbrc-helper.exe`. Profiles producing only
one DLL must be updated before upgrading.

The framed request contains `version` 5 and `fetch` with the job ID. Only
the latest successful job can be retrieved. A busy worker rejects the request.
The response contains the three files in order, each preceded by an unsigned
64-bit big-endian byte count. The client checks each digest against the saved
report and prints a fresh directory under the selected parent on success.
Failed transfers discard the temporary directory.

This checks consistency with the trusted report. A compromised builder can
supply malicious files and matching hashes. Keep unreviewed code away from
the desktop. Fetch never installs or executes the files.
