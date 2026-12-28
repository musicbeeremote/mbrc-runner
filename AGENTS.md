# Contributor guidance

## Scope

The runner verifies committed plugin code and manages a portable MusicBee
test environment. Keep application assertions in the client repositories.
For operating a prepared environment, read the local
[runner skill](skills/mbrc-runner/SKILL.md). Keep the skill agent-neutral
and limited to existing tools, paired profiles and prepared inputs.
Keep provisioning in the README and operator guides. Do not put remote
links, executable links, bootstrap commands or credentials in the skill.

## Implementation

Keep source code and tests free of comments and explanatory prose.
Use types, named functions and tests to encode behavior. Write rationale in
Markdown under `docs/`. Prefer safe Rust. Only required Rust safety contracts
may appear in source. Keep unsafe code forbidden in the portable core.

- Keep portable behavior in Rust. Isolate Windows API boundaries in
  `win32/` and the native tray. Use PowerShell for Windows integration
  where it is needed. Keep NSIS focused on installer behavior.
- Keep shared implementation in the libraries and role entry points small.
  The Linux package exposes one CLI. On Windows the broker, builder,
  desktop listener and worker have dedicated entry points. The tray
  launcher and limited-account agent have separate processes.
- Preserve the existing CLI for installations with legacy task actions
  and executable-specific firewall rules. Check process metadata, package
  contents, upgrade locks and uninstall behavior when changing binaries.

## Trust boundaries

Keep machine-specific paths, VM images, credentials, pairing material and
personal host information out of this repository. Use synthetic test inputs.
Keep build profiles under operator control. Never accept arbitrary shell
commands from a client.

- Preserve paired QUIC identities, role-specific requests and the
  loopback-only builder. Keep build and desktop access separate.
- A build runs project code. Verify only trusted commits. Check the
  requested revision and report any excluded working tree changes.
  Treat deployment as a separate operation requiring authorization.
- Keep credentials out of arguments, settings, logs and test output.
  Keep optional NAS login storage scoped to the limited account and share.
- Use only a disposable local library for destructive tests, with the
  real share disconnected. NAS write restrictions belong on the server.
  Preserve operator settings, unrelated plugins and pairing data.
- Protect archived plugin files and version-specific settings. Exercise
  rollback after partial changes and failed startup. Stop on ambiguous
  recovery state. Keep prepared version selection local and verify hashes
  and signatures on reuse. Keep plugin keys separate from runner keys.

See [isolation](docs/isolation.md), [worker behavior](docs/worker.md)
and [desktop testing](docs/setup.md#compare-plugin-versions).

## Validation

Run the workspace checks with the pinned toolchain.

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
```

QUIC tests require loopback access. Check workflow changes with
`actionlint` and `zizmor --offline .`.

- For Linux packaging or signing changes run `bash scripts/test-install-linux.sh`
  and `bash scripts/test-signing.sh`. Check the packaged skill against the
  source and exercise verification without changing the user's installation.
- Use native Windows CI for the installer, tray, credentials and scheduled
  tasks. Use disposable fixtures for installation and removal. Report
  interactive checks separately, including VM restarts, MusicBee readiness
  and NAS reconnection where relevant.
- Update operator docs and tests alongside changed behavior. Report what
  was tested, any remaining gaps and changes to a live environment.

## Releases

Keep package versions in the root, tray and win32 manifests aligned with
Cargo.lock. Check [release procedures](docs/release.md) for signing,
attestation, rotation and verification. Rehearse with disposable keys.
Tag only the reviewed, tested commit for the exact release version.
Keep publication, signing approval and machine upgrades separately authorized.
