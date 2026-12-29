# Windows build runner roadmap

The `verify` operation syncs one committed snapshot and builds and tests
a separate copy under a worker lock. The worker requires a pinned QUIC peer. Cargo caches intermediates
across jobs in a private worker root. See the [worker guide](worker.md)
for installation, cache isolation and revocation.

## v0.7.0 maintenance

[Runner updates](release.md#updating-an-installed-runner) use the signed
release checksums. [Build cache management](worker.md#build-cache) covers
disk reporting, limits, stale-first reclamation and manual cleanup.
For release qualification, rehearse cancellation at UAC, a busy worker,
tray restart, rollback and a subsequent clean start on a disposable VM.

## 1. Snapshot transfer

Local staging checks the requested base. QUIC sync checks each path against
the published SHA-256 manifest and transfers only missing or changed content.
Both paths verify a fresh generation before publishing it.

- Workers recover journaled transfers on the next sync. Untracked directories
  from older versions still need operator review.
- Both QUIC hops bound uploads to five minutes. Loopback tests reset a stream
  during upload and retry against the same worker store.
- Later, support local edits through an explicit preview and opt-in inclusion
  of new files. Review sensitive paths before any transfer.

## 2. Verify through a restricted Windows worker

Keep a fixed profile on the VM under operator control. Permit only named actions and validated
arguments. Treat source builds as code execution. Use an isolated disposable
VM and an unprivileged account with no personal credentials.

- Cancellation and completion race for one running marker. An accepted build
  may continue after a client disconnects.
- Verification checks disk space and the plugin profile checks MSBuild and
  the installed i686 Rust target.
- Rehearse disk exhaustion and concurrent requests on a disposable VM.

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

The QUIC listener accepts a single explicitly enrolled peer. It
runs the same worker over a bidirectional stream and forwards diagnostics
on a separate unidirectional stream. Operator enrollment is out of band.
There is no network pairing endpoint. Before broadening access, review
credential isolation, exercise interruption
during publication and design short-lived enrollment for multiple clients.


## 4. Separate desktop operations

Use a Windows service for unattended jobs when needed. Keep interactive
MusicBee operations in a separate desktop companion. Use local IPC restricted
to the intended identities. Require an explicit deployment request for a
specific verified build. Test disconnected and stale companion states.
Provide preview, installation and removal procedures for both components.

## Monitor MusicBee

Use matching runner versions (0.4.0 or later) on both machines and start the limited desktop companion.
Warm up the portable player and confirm one healthy sample before collecting
eight hours of observations at five-minute intervals.

```sh
mbrc-runner monitor @desktop &&
  mbrc-runner monitor @desktop 97 300 > musicbee.jsonl
```

The client flushes a JSON line for every attempt. A null sample means the
companion could not return usable metrics. A stopped player has its own state.
The final line reports peak private bytes, working set, handles and threads
and nearest-rank p50 and p95 for successful local capabilities probes in
milliseconds. CPU milliseconds are cumulative for the process. Compare deltas
within one PID and start time. TCP counts on port 3000 include other traffic
and cannot establish how many authenticated clients are exercising the plugin.

A missing summary means the run was interrupted. The command exits unsuccessfully
on lost samples, scheduling overruns, API failures, stopped players or changes
to process identity. Investigate restarts against Windows events before calling
them crashes. Compare warmed-up and final resource trends separately. A healthy
exit alone cannot rule out memory leaks or failures between samples.

### Compare saved runs

Use the same disposable library, warm-up, sample schedule and workload.
Save each monitor run to its own JSONL file. With v0.7.0 run
`mbrc-runner compare reference.jsonl candidate.jsonl` locally. The report
shows peaks, first-to-last changes, latency percentiles and signed
candidate minus reference differences. A missing baseline latency remains
null. Only interpret latency differences between identical probes. A
legacy handshake and a v6 capabilities request measure different work.

Both files must have 2–10,000 healthy samples and matching summaries.
Elapsed sample times must agree within 100 ms or 1%, whichever is larger.
The comparison rejects process changes and incomplete or overrun captures.
It cannot establish workload equivalence or assign a release verdict.

### Automate lifecycle checks

With matching versions (0.5.0 or later) on both machines, use a running portable player and a disposable
library. Close unrelated clients and attach the test clients first. Run
`mbrc-runner cycles @desktop 20 > cycles.jsonl` to request 20 graceful restarts.
The command accepts 1 through 100 cycles, checks API health before and after
each restart and stops on a failure or unchanged process identity. Expect one
baseline and one line per completed cycle. Inspect client recovery separately.
The player stays open after a successful run.

### Plugin release evidence

For [plugin robustness testing](https://github.com/musicbeeremote/mbrc-plugin/issues/366),
record the candidate commit, architecture, workload, baseline and final values.
Keep the NAS read-only. Use an isolated disposable library with synthetic tracks
and no NAS mapping for mutations, recovery and upgrade tests.

- Exercise two real clients during the soak with playback changes, paging and
  reconnects. Record client errors and latency independently of the local probe.
- Run 20 lifecycle cycles with clients attached. Check shutdown, restart,
  log growth and recovery from interrupted cache writes.
- Exercise network loss, legacy and v6 behavior, concurrent playlist and queue
  changes, virtual tracks and resync on the disposable library.
- Rehearse the [plugin release](https://github.com/musicbeeremote/mbrc-plugin/issues/367)
  including an upgrade and rollback. Review evidence for personal data before sharing.


### Plugin v2.0.0 checks

| Plugin issue | Evidence to collect |
| --- | --- |
| [#369](https://github.com/musicbeeremote/mbrc-plugin/issues/369) | Use the [v2 preset](isolation.md#repeatable-v2-library) to test chronological versus alphabetical order, missing years, artist filters, paging and ties. Test partial imports separately for date added. |
| [#365](https://github.com/musicbeeremote/mbrc-plugin/issues/365) and [#375](https://github.com/musicbeeremote/mbrc-plugin/issues/375) | Compare source tags with v6 genre arrays. Check unrated, bomb and star transitions on disposable tracks in Android and web. Keep client assertions in those repositories. |
| [#87](https://github.com/musicbeeremote/mbrc-plugin/issues/87) | Use the plugin project’s dedicated CUE inputs for segment identity, seeking and unavailable mutations. Ordinary MP3s cannot cover these cases. |
| [#366](https://github.com/musicbeeremote/mbrc-plugin/issues/366) and [#223](https://github.com/musicbeeremote/mbrc-plugin/issues/223) | Compare warmed baseline, production and candidate runs. Record two-client recovery, 20 restarts and the eight-hour soak. Use separate artwork stress fixtures. |
| [#367](https://github.com/musicbeeremote/mbrc-plugin/issues/367) | Verify the exact plugin candidate, version stamps, installer, upgrade and rollback on a disposable installation. Runner signing exercises cover runner artifacts only. |
