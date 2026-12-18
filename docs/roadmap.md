# Windows build runner roadmap

The first end-to-end milestone is a single `verify` operation. It should
build and test exactly one source snapshot on a Windows VM, even if the Linux
checkout changes while the build runs. The current CLI implements only
the read-only plan for committed snapshots.

## 1. Stage one snapshot

- Start with a local, disposable staging directory. Apply deltas only when
  the receiver confirms the base. Fall back to a full snapshot on mismatch.
- Check every destination before mutation. Reject absolute paths, parent
  traversal, case collisions, device names, alternate streams and reparse
  points. Keep metadata, credentials and build outputs outside source roots.
- Bound file counts and bytes. Verify transferred content independently of
  Git object IDs. Publish a snapshot only after validating the complete tree.
- Compare a delta with a clean materialization in tests. Interrupt a transfer
  and confirm the last successful snapshot stays usable.
- Later, support local edits through an explicit preview and opt-in inclusion
  of new files. Review sensitive paths before any transfer.

## 2. Verify through a restricted Windows worker

Keep a fixed profile on the VM under operator control. Start with the
existing SSH workflow as a baseline. Permit only named actions and validated
arguments. Treat source builds as code execution. Use an isolated disposable
VM and an unprivileged account with no personal credentials.

Sync once, acquire a job lock, build the release, then run Rust and C# tests
against that build. Return a job ID, source identity, stage durations, exit
status, test counts and artifact paths. Stream logs separately. Test timeouts,
cancellation, stale outputs and simultaneous requests. Report missing tools
and unavailable disk information explicitly.

## 3. Separate desktop operations

Use a Windows service for unattended jobs when needed. Keep interactive
MusicBee operations in a separate desktop companion. Use local IPC restricted
to the intended identities. Require an explicit deployment request for a
specific verified build. Test disconnected and stale companion states.
Provide preview, installation and removal procedures for both components.

## 4. Measure transport alternatives

Measure persistent SSH first. Compare QUIC only after the same transfer and
job contract works over SSH. Record cold and warm timings for a no-op, one
changed file and a clean sync. Report median and p95 latency, bytes sent and
build duration separately.

A QUIC experiment needs explicit enrollment, short-lived pairing through
a reviewed protocol, mutual identity verification, revocation and tests for
rejected or expired clients. Keep the listener off by default. Review the
design before enabling network access.
