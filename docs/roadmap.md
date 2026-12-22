# Windows build runner roadmap

The `verify` operation syncs one committed snapshot and builds and tests
a separate copy under a worker lock. The Windows worker supports a
dedicated SSH key with a forced command. Cargo caches intermediates
across jobs in a private worker root. See the [worker guide](worker.md)
for installation, cache isolation and revocation.

## 1. Snapshot transfer

Local staging checks the requested base. SSH sync checks each path against
the published SHA-256 manifest and transfers only missing or changed content.
Both paths verify a fresh generation before publishing it.

- Recover abandoned transfers and unrecorded directories after hard interruption.
- Bound stalled sessions and test disconnection during live SSH transfers.
- Later, support local edits through an explicit preview and opt-in inclusion
  of new files. Review sensitive paths before any transfer.

## 2. Verify through a restricted Windows worker

Keep a fixed profile on the VM under operator control. Start with the
existing SSH workflow as a baseline. Permit only named actions and validated
arguments. Treat source builds as code execution. Use an isolated disposable
VM and an unprivileged account with no personal credentials.

- Exercise cancellation races when a stage finishes or the client disconnects.
- Expand the disk and tool preflight to check MSBuild and installed targets.
- Test retention under disk pressure and concurrent requests.
- Add automated SSH checks for shell and forwarding restrictions.

## 3. Compare SSH and QUIC

A synthetic Windows baseline used two regular files of 1 MiB and 4 KiB.
Each connection mode had one priming sync followed by 20 cycles. Each
cycle repeated the snapshot, changed only the small file, then changed
both files. Times cover client startup through publication and SSH exit.
Payload excludes framing and SSH overhead. The full transfer used an
existing store. It did not measure provisioning an empty store.

| File payload | Fresh SSH median / p95 | Multiplexed SSH median / p95 | QUIC median / p95 |
| --- | ---: | ---: | ---: |
| 0 B | 251.2 / 263.2 ms | 58.7 / 62.7 ms | 65.6 / 70.0 ms |
| 4 KiB | 256.0 / 262.4 ms | 58.2 / 63.2 ms | 65.4 / 72.2 ms |
| 1,052,672 B | 258.3 / 267.8 ms | 64.6 / 67.2 ms | 73.9 / 96.7 ms |

Each QUIC request used a new mutually authenticated connection. These
measurements used the same synthetic case definitions in separate runs.
They include process startup and storage overhead. Repeat on representative
projects, record actual wire bytes and measure empty stores before choosing
a default transport.

The opt-in QUIC listener accepts a single explicitly enrolled peer. It
runs the same worker over a bidirectional stream and forwards diagnostics
on a separate unidirectional stream. Operator enrollment is out of band.
There is no network pairing endpoint. Before broadening access, review
credential isolation, exercise interruption
during publication and design short-lived enrollment for multiple clients.
Keep SSH available for rollback.

## 4. Separate desktop operations

Use a Windows service for unattended jobs when needed. Keep interactive
MusicBee operations in a separate desktop companion. Use local IPC restricted
to the intended identities. Require an explicit deployment request for a
specific verified build. Test disconnected and stale companion states.
Provide preview, installation and removal procedures for both components.
