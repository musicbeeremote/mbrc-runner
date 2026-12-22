# Snapshot worker

## Setup

For a new Linux machine or a direct UDP connection, start with the
[setup guide](setup.md). The following SSH instructions are optional
when the VM runs a QUIC listener.

Build the same revision on both machines with `cargo build --release --locked`.
On the disposable Windows VM, install the executable outside the snapshot
root. Create an empty, private root on a local disk for an unprivileged worker
account. Keep personal credentials, build profiles and other projects out of
that account. Use a separate root per project.

Configure SSH to force the following command for that account, substituting
absolute paths chosen by the operator.

```text
mbrc-runner.exe worker <root>
```

Disable shell access, forwarding and PTY allocation. The client sends the
fixed command name `mbrc-runner-sync`. The server must ignore the original
command and run the worker directly with binary stdin and stdout. Keep login
banners and diagnostic output off stdout. Check that the account cannot run
other commands before using it. Configure a local SSH alias with its identity
and verify the host key independently. The client requires an existing trusted
host key and noninteractive authentication.

## Enable verification

The default worker only syncs. To enable verification install a reviewed
copy of [plugin.ps1](../profiles/plugin.ps1) outside the worker root.
Use an operator-owned directory and restrict the worker to read and execute
access to the profile and executable. Set the worker environment variable
`MBRC_TOOLS` to an absolute tools directory containing the prepared Cargo,
rustup and fnm installations in `cargo`, `rustup` and `bin`. Install MSBuild,
.NET Framework 4.8 tooling, the .NET SDK, Git and the plugin's pinned Rust
toolchain including the i686 MSVC target. Provision the web toolchain and
dependency caches for the worker account.

Configure the SSH forced command with both absolute paths.

```text
mbrc-runner.exe worker <root> --profile <absolute-path-to-plugin.ps1>
```

Only enable builds for trusted sources on an isolated, disposable VM. Code
runs with the worker's privileges and has access to its writable caches, jobs
and snapshots. A fresh job directory isolates build outputs across runs.
It provides no security boundary against a malicious build.

## Add a dedicated key to an existing Windows agent

The [installer](../scripts/install-worker.ps1) supports an existing agent
with a protected `bin` directory, a writable `tools` directory and a separate
authorized keys file. Use a simple absolute agent path without spaces. Check
that the worker account can read but cannot change `bin` and the keys file.
The operator must retain write access to both. The existing account must
already accept key authentication. The restriction applies only to the new
key. Existing keys retain their original permissions.

1. Create a dedicated Ed25519 key on the client and configure the SSH alias
   with that identity, `IdentitiesOnly yes` and `ControlPath none`. Reusing
   an existing SSH master could select a session authenticated with a
   different key. Keep the private key on the client.
2. Stage `mbrc-runner.exe` and `plugin.ps1` in a bundle directory. Create
   `tools/runner/store` under the agent root. Verify the SHA-256 of both
   files against trusted build outputs.
3. From an operator-controlled copy of the installer, run the preview
   below in PowerShell. Supply the public key type and base64 data without
   its trailing comment. Check the displayed paths, then run the same
   command with `-Apply` as administrator.

```powershell
.\scripts\install-worker.ps1 -AgentRoot $root -AuthorizedKeys $keys -Bundle $bundle -Key $publicKey -BinaryHash $exeHash -ProfileHash $profileHash
```

The installer pins the tools directory in `bin/runner/tools.txt`, which
takes precedence over `MBRC_TOOLS`. It appends a restricted forced-command
entry without changing the SSH service configuration. Repeating an identical
install is safe. A differing binary or profile requires a reviewed upgrade.
Test the new alias with `sync` before using `verify`.

To revoke access, remove only the dedicated key's entry from the authorized
keys file and end any sessions authenticated with it. With the worker idle,
remove the dedicated `bin/runner` installation and `tools/runner` data only
after saving any required artifacts. Remove the dedicated client alias and
retire the key. Leave the legacy agent and its tools intact.

## Build cache

The worker sets `CARGO_BUILD_BUILD_DIR` to `cargo-cache` under its private
root. Cargo reuses intermediates across serialized jobs. Each job keeps a
fresh source directory, Cargo target directory and managed outputs. Use
separate worker roots for unrelated repositories or trust domains. Remove
the cache while the worker is idle to force recompilation. The plugin
profile checks for a minimum of 4 GiB free before starting a build. This
threshold is an operator default and cannot guarantee a build will fit.

## QUIC transport

Each command uses a new QUIC connection with TLS 1.3, ALPN `mbrc-runner/1`
and mutually authenticated, explicitly enrolled certificates. Both ends
check the exact peer certificate in addition to standard TLS validation.
A bidirectional stream carries the same worker protocol as SSH. A separate
server-initiated stream carries diagnostic output. The listener launches
its own executable with the locally selected worker arguments.

The listener binds only when explicitly launched, caps concurrent sessions
at eight, allows ten seconds for connection setup and five minutes for
request upload. The build lock applies across transports when both use
the same store. Only the operator chooses the executable, profile and
workspace. Revoking a peer prevents new requests. Stop the listener and
restart it when replacing a peer.

## Sync protocol v1

One SSH session carries one sync. JSON frames have a four-byte big-endian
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
Release DLL or a 30-minute stage timeout stops the sequence.

The final frame extends the sync report with `job`. Durations are in
milliseconds. Counts are parsed from English Rust and Microsoft.Testing.Platform
summaries and can be incomplete if the tools change output. Exit codes
determine test success. Retrying verification starts a fresh job.

## Cancellation protocol v3

A second SSH session sends one framed JSON object with `version` set to 3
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
job if older. Earlier installations, unrecorded directories, abandoned
transfers and the Cargo cache remain outside automatic cleanup. A retention
failure emits a warning and can leave files for manual cleanup.

Stop the worker before manual cleanup and preserve the generation named
by `snapshots/current.json`. If a cached file
fails verification, move the snapshots directory aside while idle and retry
a full sync. Never build in a published generation.

## Connection check

A framed request with only `version` set to 4 probes the worker without
taking the build lock. The response includes `version`, `worker` (the package
version) and `verification_enabled` (whether a profile was supplied).
