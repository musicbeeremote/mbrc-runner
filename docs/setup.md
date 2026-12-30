# Build the plugin from Linux

This guide connects a new Linux checkout to a Windows build VM. The client
sends only committed Git blobs. A verified build stays on Windows and does
not install the plugin or restart MusicBee.

## Install the client

For x86-64 Linux, use a trusted checkout of this repository with
[verified release keys](release.md). Install Git, GitHub CLI, Minisign,
GNU coreutils, tar and gzip. Authenticate GitHub CLI with `gh auth login`
if needed. No Rust toolchain or administrator access is required to install
the published binary.

```sh
bash scripts/install-linux.sh
mbrc-runner --version
```

The installer selects the latest stable GitHub release. Pass a tag to
choose a specific release, for example `bash scripts/install-linux.sh v0.2.0`.
Use `bash scripts/install-linux.sh --check` to compare the installed binary
with the latest verified release without modifying it. Both commands need
network access. Prefer an explicit tag when matching an existing Windows VM.
If needed, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile.

For development builds, install rustup, a C compiler, CMake and make and
run `cargo install --locked --path . --root "$HOME/.local"` from the runner
checkout. Keep development builds separate from the verified release when
you need both. Keep identity files outside the checkout.

## Guided Linux setup

With version 0.3.0 or later, start [guided Windows setup](#guided-windows-setup)
first. When Windows asks you to pair the broker, run the Linux wizard.

```sh
mbrc-runner setup
```

Enter the Windows VM address once. Exchange only the public certificate
lines and confirm both fingerprints as described below. Answer no to
desktop pairing until the tray is ready. Rerun setup later to add it.
Finish Windows task registration and firewall setup, then check both ends.

```sh
mbrc-runner doctor
mbrc-runner check @build
mbrc-runner desktop @desktop status
```

The desktop check is optional. When configured, a closed tray causes a
desktop failure while the build result remains visible. Diagnostics never
start MusicBee or submit a build. Setup stores private settings in
`~/.config/mbrc-runner` and reuses the standard two-line `quic.env`
and `desktop.env` profiles. It parses the files as data without running
shell commands. It never replaces an existing profile or peer. Use
`@build` for sync, verify, fetch and cancel, and `@desktop` for player
controls. Explicit destinations still use the corresponding environment
variable. The manual steps below are an alternative to the wizard.

## Use QUIC

Both ends need the same runner revision. Complete pairing before running
sync and verification. Use the destination and identity from the next section.
In a second terminal, set the same destination and identity and run
`mbrc-runner cancel "$destination" job-Ab12Cd` with the ID from the log.
JSON goes to stdout and logs to stderr. Check the exit status and
`job.passed`. The artifact path is relative to the worker root.

## Pair Linux and Windows over QUIC

Prepare the [Windows worker](#prepare-a-windows-quic-worker) first. Open both
terminals at once. On Windows run the following as the limited worker account.

```powershell
& $runner pair $identity server
```

On Linux run the following as your regular user.

```sh
export MBRC_QUIC_IDENTITY="$HOME/.config/mbrc-runner/client"
mkdir -p "$(dirname "$MBRC_QUIC_IDENTITY")"
mbrc-runner pair "$MBRC_QUIC_IDENTITY" client
```

Copy each public certificate line into the other terminal. Never transfer
`identity.key`. Compare **both full SHA-256 lines** directly on the two screens
or with the operator over an independent trusted channel. If either differs,
cancel both prompts. Only when both match, type `trust` on each machine
within five minutes. Each side saves its own pin. If only one completed,
[revoke](#revoke-or-rotate) that pin before retrying. An existing pairing
cannot be overwritten. Skip pairing on subsequent starts.

Start the Windows listener below. Set `worker_ip` to its IPv4 address on Linux.
Check connectivity before sending source. A successful check authenticates
the paired worker and reports its version and whether a profile is configured.
It does not run the build or test the toolchain. Use matching runner versions.

```sh
destination="quic://$worker_ip:44333"
mbrc-runner check "$destination"
mbrc-runner sync . "$destination"
mbrc-runner verify . "$destination"
```

Use brackets around an IPv6 address. The port must match the listener.
The CLI never silently retries over SSH.

To save the two settings for later shells, create a private file outside
the checkout. The following example assumes the default client directory
and an IPv4 destination set above.

```sh
umask 077
printf 'export MBRC_QUIC_IDENTITY="$HOME/.config/mbrc-runner/client"\nexport MBRC_DESTINATION="%s"\n' "$destination" > "$HOME/.config/mbrc-runner/quic.env"
```

From another shell in the plugin repository, run the following.

```sh
. "$HOME/.config/mbrc-runner/quic.env"
mbrc-runner verify . "$MBRC_DESTINATION"
```

## Prepare a Windows QUIC worker

For a VM that also runs MusicBee, use [separate accounts](isolation.md).
The single-account instructions below give build scripts access to the
listener identity and are intended only for isolated development VMs.

Use a disposable VM, a dedicated standard account and a private local disk.
Only accept trusted project code. A build runs with the worker's privileges,
including access to its writable caches and identity. Use a separate VM for
a different trust domain.

[Verify the Windows download](release.md) before running setup. Exit any
foreground companion. For a tray installed by v0.5.0 or earlier, choose
**Exit** from the tray menu before upgrading. The v0.6.0 installer asks before closing the tray. Interactive
installers starting with v0.7.0 automatically request a graceful exit from the current session’s
MusicBee Remote Runner Tray. Silent setup never requests an exit.
Confirm the MusicBee prompt if shown. If the tray is busy, wait for the
operation to finish, exit manually and select **Retry**.

### Windows processes

New guided installations use these executables in the installation directory.
Keep them together when using the portable ZIP. Linux still uses one CLI.

| Process | Purpose |
| --- | --- |
| `mbrc-runner.exe` | CLI, pairing, and compatibility with existing tasks |
| `mbrc-broker.exe` | Broker on UDP 44333 |
| `mbrc-builder.exe` | Builder on loopback UDP 44334 |
| `mbrc-desktop.exe` | Desktop listener on UDP 44335 |
| `mbrc-worker.exe` | Processes a build or desktop request under its listener's account |
| `mbrc-tray.exe` | Tray launcher in your regular Windows session |
| `mbrc-tray-agent.exe` | Tray icon and controls under the limited test account |

The installer leaves existing task actions and firewall rules intact. A legacy
task can continue using `mbrc-runner.exe` and will spawn that same executable
for requests. The two tray processes switch automatically on the next launch.

To migrate a standard installation after upgrading, exit the tray and stop
idle tasks as described below. In Task Scheduler edit only the program path
of each Builder and Broker action to use the corresponding executable above.
Preserve arguments, account, working directory and limited privileges.
In Windows Firewall change only the program path of the existing
`MBRC-Runner-Broker` and `MBRC-Runner-Desktop` rules to the new broker and
desktop listener respectively. Keep the port, Private profile and peer
address restrictions. No inbound rule is needed for the loopback builder.

Once the desktop rule targets `mbrc-desktop.exe`, create an empty file named
`desktop-listener.enabled` in the installation directory as administrator.
Guided desktop setup does this at rule creation. The marker stays with the
operator configuration across reinstalls. Restart both tasks and the tray,
then check `mbrc-runner doctor`. To roll back, stop the same processes,
restore the old task and firewall paths and remove the marker.

### Pausing workers during upgrades

From 0.5.0 interactive setup can offer to pause the
standard isolated Broker and Builder tasks. Both must be running with the
expected limited roles and command lines. Setup requires exclusive access
to the worker lock, which an active job holds, and ignores markers
left by interrupted builds.
It attempts to restart the Builder and then the Broker after replacement or
when leaving the installer. Setup checks both tasks and their UDP listeners
at one-second intervals. It requires five consecutive healthy observations
with the same runner processes. Check `mbrc-runner doctor` after the upgrade.
Silent upgrades, custom tasks and older installers need manual shutdown.

Wait for builds to finish. For an isolated installation, run the following in
elevated PowerShell, choose Retry and restart the tasks after setup completes.

```powershell
Stop-ScheduledTask -TaskName MBRC-Runner-Broker
Stop-ScheduledTask -TaskName MBRC-Runner-Builder
```

After setup run

```powershell
Start-ScheduledTask -TaskName MBRC-Runner-Builder
Start-ScheduledTask -TaskName MBRC-Runner-Broker
```

Silent setup exits with code 32 if the files are busy. The installer leaves accounts, startup tasks,
identities and firewall rules under operator control. In PowerShell set

```powershell
$root = Join-Path $env:ProgramFiles 'MusicBee Remote Runner'
$runner = Join-Path $root 'mbrc-runner.exe'
$profilePath = Join-Path $root 'profiles\plugin.ps1'
```

Alternatively build from the runner checkout with the Rust MSVC toolchain, Visual Studio
C++ build tools, Windows SDK, CMake and NASM available. If NASM is absent,
the non-FIPS AWS-LC build supports `$env:AWS_LC_SYS_PREBUILT_NASM = '1'`.
Run `cargo test --workspace --locked` and `cargo build --release --locked`.
Place the release executable and reviewed `profiles/plugin.ps1` in a
directory that the worker can read and execute but cannot modify. Prepare the
[profile toolchain](worker.md#enable-verification) and set `MBRC_TOOLS`.
An existing operator-installed profile can use its adjacent `tools.txt`.

Choose an existing private worker root (`$store`), a new identity directory
(`$identity`) outside it under a private parent, and absolute executable
and profile paths (`$runner` and `$profilePath`). Set `$ip` to the VM's
specific interface address. Run as the worker account. Complete [pairing](#pair-linux-and-windows-over-quic) once, then start the listener.

```powershell
& $runner quic-listen "${ip}:44333" $identity $store --profile $profilePath
```

Omit `--profile` for a sync-only worker. The listener runs in the foreground.
Test with loopback
first. For a live VM, restrict inbound UDP to the specific executable, VM
address, port and Linux host. Have an administrator review the rule before
enabling access. Keep the listener unprivileged.

## Revoke or rotate

Run `mbrc-runner quic-revoke <identity-directory>` on the side removing
trust. The listener checks the enrolled peer again on each new request.
Already running work can continue. For immediate shutdown stop the listener,
close the firewall rule and check for running jobs. To replace a peer,
revoke it, enroll the new certificate and restart the listener. Certificates
expire after 90 days. Rotate before expiry using a new identity directory.
A fingerprint mismatch, untrusted peer, expired certificate or wrong role
must be resolved before retrying. Keep the clocks synchronized.

## Start QUIC with the VM

This is optional. Verify the foreground listener first. Stop it before
starting the task. Use a standard local account with batch logon rights.
Keep the binary and profile in a directory that account can read but cannot
change. The identity, store and tool directories must be accessible without
mapped drives. Configure the profile's adjacent `tools.txt` with the
absolute tools directory for unattended startup.

Before registration, open `secpol.msc` as administrator on the VM. Under
**Local Policies → User Rights Assignment**, check the worker account and
its groups against [Deny log on as a batch job](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-10/security/threat-protection/security-policy-settings/deny-log-on-as-a-batch-job).
A deny assignment overrides the allow right. Resolve any conflict with
the policy owner instead of removing a group restriction. In
[Log on as a batch job](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-10/security/threat-protection/security-policy-settings/log-on-as-a-batch-job),
add the worker account if needed, preserving existing entries. This right
does not require administrator membership or a reboot.

In administrator PowerShell, set `$runner`, `$identity`, `$store`,
`$profilePath` and `$ip` as above. Set `$account` to the VM-qualified
standard user and `$linuxIp` to the Linux host's address as seen by the VM.
Use stable addresses. Skip rule creation if the matching trial rule exists.

```powershell
$ErrorActionPreference = 'Stop'
$name = 'MBRC-Runner-QUIC'
New-NetFirewallRule -Name $name -DisplayName $name -Direction Inbound -Action Allow -Protocol UDP -LocalAddress $ip -LocalPort 44333 -RemoteAddress $linuxIp -Program $runner
$params = @{
    Runner = $runner
    Identity = $identity
    Store = $store
    BuildProfile = $profilePath
    Account = $account
    Address = "${ip}:44333"
}
.\scripts\register-quic.ps1 @params
$credential = Get-Credential -UserName $account -Message 'Worker account for task registration'
.\scripts\register-quic.ps1 @params -Apply -Credential $credential
Remove-Variable credential
```

Use a reviewed, administrator-controlled copy of the
[registration script](../scripts/register-quic.ps1). The first invocation
previews the action. The second requires elevation, creates a new task
and starts it. An existing task is never overwritten. State 4 means
running. For an IPv6 listener set Address to `"[${ip}]:44333"`.

For startup failures inspect `schtasks /Query /TN MBRC-Runner-QUIC /V /FO LIST`.
A result of [0x41303](https://learn.microsoft.com/en-us/windows/win32/taskschd/task-scheduler-error-and-success-constants)
means the task has never run. Check the Task Scheduler Operational log
for the startup error. If history is disabled, enable it for a retry with
`schtasks /Run /TN MBRC-Runner-QUIC` and restore the previous logging
setting afterward.

Events 101 and 104 with `2147943785` (`0x80070569`) indicate
[Windows error 1385](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1300-1699-).
Windows denied the requested logon type before launching the worker.
Check the batch logon assignments above and retry the existing task with
`schtasks /Run /TN MBRC-Runner-QUIC`. Confirm that the state becomes
Running and the Linux client can sync. If the task starts and exits,
confirm the VM owns the address and check the profile, identity and store
permissions.

An administrator registering S4U for another account
[must supply that account’s credential at registration](https://learn.microsoft.com/en-us/windows/win32/taskschd/security-contexts-for-running-tasks).
S4U runs without a saved password. An operator with an existing encrypted
PowerShell credential for this account can use `Import-Clixml` locally in
place of the prompt. Never send that file or its contents to the client.
Do not depend on network shares or credentials from an interactive login.
From Linux run a sync, then verify a trusted commit. After replacing a
client, update the firewall rule for the new host and remove the old host's
access. Restart the task after changing enrollment.

To remove the task and its dedicated rule, first let active builds finish.
Run the following in administrator PowerShell.

```powershell
$name = 'MBRC-Runner-QUIC'
Stop-ScheduledTask -TaskName $name
Unregister-ScheduledTask -TaskName $name -Confirm
Remove-NetFirewallRule -Name $name
```

Revocation, deleting an identity, and removing stored builds are separate
operator actions.

## Guided Windows setup

Install the matching Windows release. Select **Open guided QUIC setup**
on the NSIS finish page or open 64-bit administrator PowerShell and run

```powershell
$install = Join-Path $env:ProgramFiles 'MusicBee Remote Runner'
& "$install\scripts\setup.ps1"
```

Setup suggests the next step from installed identities, tools, tasks and rules. Press Enter to select the suggestion.

- **initialize** creates or selects three limited local accounts. Save the
  passwords in your vault. Review the [permissions](isolation.md) before
  confirming. Skip initialization on an existing isolated installation.
- Prepare the [toolchain](worker.md#enable-verification) as the builder.
  Grant both worker accounts batch logon rights. Keep the desktop account
  separate and use a disposable portable MusicBee installation.
- **workers** pairs the broker, registers the two startup tasks and offers a
  firewall rule restricted to the Linux client on the private VM network.
  Existing tasks are preserved. Inspect incomplete registrations before retrying.
- **desktop** offers a separate rule for UDP 44335. Use this option alone
  when adding desktop control to a working isolated installation.
- Run `& "$install\scripts\setup.ps1" -Doctor` to inspect installed tools,
  identities, task states and logon types, listeners and firewall scopes.

Before upgrading, finish active jobs and close the companion. Use the
interactive worker pause option for standard isolated installations or stop
and restart the tasks manually. Keep your paired
identities outside the installation. To remove desktop access, close the
companion, revoke its peer and remove only the MBRC-Runner-Desktop rule.

### Use the optional Windows tray

Select **Runner tray** in the Windows installer. Starting with 0.4.0 you can
choose **Open Tray settings** on the Finish page to open the shortcut
through the signed-in Explorer shell. If the dialog does not appear, use
the Start menu as described below. It installs the executable
and Start menu entries for the machine. Only the interactive user who opts in
gets a sign-in entry. No administrator console or desktop shortcut is needed
for normal use.

1. Stop the old foreground companion and close the test MusicBee. Keep the
   existing desktop account, pairing directory and scoped UDP 44335 rule.
   The tray uses the same runner executable and the same desktop identity.
2. As your usual desktop user, open **Start > MusicBee Remote Runner > Tray settings**
   without elevation. Enter the separate limited Windows account, the VM
   IPv4 address and the local portable folder containing MusicBee.exe. Use
   a writable test folder accessible to that account.
3. Choose **Start when I sign in** for per-user startup. **Save the Windows
   login in Credential Manager** is optional. Leave it off to enter the test
   account password on each launch. Saving the login lets programs running
   as your usual user retrieve that credential. Use a dedicated test password.
4. Save the settings and enter the limited account's Windows password.
   The launcher stays under your usual account. The tray process, listener
   and test player run in the interactive session under the limited account.
   Open the notification area overflow if the icon is hidden.
5. For a new desktop identity use **Pair Linux client** with the Linux
   command below. Exchange only public certificates and verify both full
   fingerprints on both machines. Confirm the connection with
   `mbrc-runner desktop "$desktop" status`. An existing paired desktop
   can skip this step.

The icon opens a menu with player controls, listener state, pairing,
revocation, logs, settings and exit. **Connect read-only library** uses
the optional UNC path and drive letter configured in settings. Starting with
0.5.0, `\\server\share\folder` maps the selected subfolder as the drive root.
Use `\\server\share` to keep the original paths in an existing database.
The network provider must accept the requested mapping.
Enter a NAS account restricted to read-only by the file server. The
**Save the Windows login** option only covers the local test account.
To reuse the NAS login, check the save box in the separate NAS prompt.
After a successful mapping the tray stores that login in Windows Credential
Manager under the limited account for the configured UNC path. Processes
running as that account, including plugins, can access saved credentials.
Leave the box unchecked for prompt-only use.

After restarting, choose **Connect read-only library** again. The mapping
is temporary and the tray never reconnects automatically. A rejected
password triggers a fresh prompt. A network outage keeps the saved login.
To remove it, choose **Forget saved NAS login** before changing the share,
switching test accounts or uninstalling. Disconnect separately to end an
active mapping. Removing launcher settings only clears the launcher login.
Disconnect the library before destructive tests and use a disposable
local library containing only synthetic tracks.

If the icon is missing, open **Start > MusicBee Remote Runner > Tray diagnostics**
from the normal Windows session. This checks the launcher lock, saved settings
and visibility of the portable player without starting the companion or asking
for credentials. A running launcher can still be waiting for a password.
The launcher also records that step in `%LOCALAPPDATA%\MBRC-Runner\startup.txt`
without passwords, account names or paths. It describes the latest launch
attempt. Use `mbrc-runner doctor` for live listener status. If Windows rejects
a saved login the launcher removes that credential and prompts once for a
replacement.

See [tray updates and rollback](release.md#updating-an-installed-runner) for installed v0.7.0 and later.

**Settings** closes the current companion before editing the profile. Cancel
leaves it stopped and preserves the previous settings.
**Exit** offers to stop the player and closes the managed listener.
Finish deployments first. If the listener fails to bind, check the selected
address and close any duplicate companion, then choose **Start listener**.
The limited user's log is under `%LOCALAPPDATA%\MBRC-Runner\desktop.log`.

Before uninstalling, exit the tray and use **Remove my tray settings**
under each participating sign-in to clear the saved Windows login,
per-user startup entry and settings. The machine uninstaller cannot clear
other users' credentials. Revoke the desktop client separately when retiring
that pairing. Uninstalling the tray preserves the portable player and its data.

### Pair the interactive desktop

For the foreground alternative, sign into the limited test desktop. In ordinary PowerShell set `$portable` to
the absolute portable folder and `$ip` to the VM IPv4 address. Run

```powershell
$install = Join-Path $env:ProgramFiles 'MusicBee Remote Runner'
& "$install\scripts\start-desktop.ps1" -PortableRoot $portable -Address $ip
```

An optional `-Share` takes a direct UNC share. Supply a read-only NAS account
when prompted. The default drive is Z. Use `-Drive M` to change it. The
mapping is temporary. Keep the companion open for the duration of a test.
For destructive tests use only a disposable local library without a share.

On Linux use a fresh identity, compare both fingerprints as above and
keep the desktop private key away from build automation. Pair only once.

```sh
export MBRC_DESKTOP_IDENTITY="$HOME/.config/mbrc-runner/desktop"
desktop="quic://$worker_ip:44335"
mbrc-runner pair "$MBRC_DESKTOP_IDENTITY" client
mbrc-runner desktop "$desktop" status
mbrc-runner desktop "$desktop" start
mbrc-runner desktop "$desktop" restart
mbrc-runner desktop "$desktop" stop
```

### Select a prepared MusicBee library

Update both runners and the Windows desktop script together. Each folder
below is relative to the portable MusicBee root and must contain its own
local `MusicBeeLibrary.mbl`. The client accepts only these two names.

| Name | Database folder | Media |
| --- | --- | --- |
| `test` | `TestData\TestLibrary` | Monitored `TestData\TestLibrary\Media` |
| `nas` | `Library` | Operator-managed read-only share |

Disconnect the real share before selecting the disposable library.
The test selection rejects mapped network drives. Direct UNC access
can still exist. Confirm isolation separately.

```sh
mbrc-runner desktop @desktop start --library test
```

Check the active library and monitored folders in MusicBee before importing
or changing tracks. Readiness only confirms that the player is responding.
After testing, stop the player, reconnect the share in the tray and run

```sh
mbrc-runner desktop @desktop start --library nas
```

Both `start --library` and `restart --library` check the requested database,
gracefully close any running portable player and launch MusicBee with
`/Library="<folder>"`. This also restarts a player already using that
library. Neither command changes drive mappings. Without the option,
MusicBee chooses its usual startup library. If startup fails, inspect the
desktop before retrying. There is no automatic switch back.

### Deploy a reviewed plugin

The paired desktop operator can run code as the desktop user. Treat the
desktop identity as a deployment credential. A report binds the files to
the operator's selected build. It does not prove a trusted build origin.
Review the commit and the report before the separate deploy command.

```sh
mbrc-runner verify "$repo" "$destination" "$commit" > verification.json &&
  bundle=$(mbrc-runner fetch verification.json "$destination" .)
```

```sh
mbrc-runner desktop "$desktop" deploy verification.json "$bundle"
```

The companion accepts only predefined actions. It checks all three
digests before stopping MusicBee, installs the files, starts MusicBee and
checks the local API. Save the printed backup path and digest. A failed
startup triggers a restoration attempt. If MusicBee cannot exit gracefully,
close it manually and use the [recovery instructions](isolation.md#update-an-existing-portable-test-plugin-unreleased).
After a disconnect, inspect status and backups before retrying.

### Manage deployment backups

Desktop deployments store the previous plugin files in
`.mbrc-backups\MBRC-Backup-<id>` under the portable root. After MusicBee
passes readiness, the runner removes duplicate staging files and keeps
the three most recent confirmed backups. Copy any backup you need longer
to separate storage and keep its printed restore digest. Failed, interrupted
and unconfirmed manual updates stay outside rotation. A cleanup warning
does not undo a successful deployment. Inspect the backups before retrying.
The plugin archive and version settings remain separate.

Older top-level `MBRC-Backup-*` folders have no readiness record. Close
MusicBee and keep the desktop helper idle. As the limited desktop user,
set `$install` and `$portable` to the runner and portable directories.
Review the list and enter one exact folder name you no longer need.

```powershell
Get-ChildItem -LiteralPath $portable -Directory -Filter 'MBRC-Backup-*'
$name = Read-Host 'Backup folder name'
& "$install\scripts\install-plugin.ps1" -PortableRoot $portable -RemoveLegacy $name -WhatIf
```

Check the preview path before repeating without `-WhatIf`. Removal checks
the receipt, all three plugin hashes and matching staging copies. Leave
incomplete or unexpected folders for manual recovery.

### Compare plugin versions

Use a portable **test** installation with a working development build,
`Plugins` containing all three Remote binaries and local `AppData`.
Back up the portable installation before the first run. Disconnect the NAS
and use a disposable library for queue, rating, tag and deletion tests.
Keep the MusicBee build, library snapshot, workload and app configuration
constant across measurements. Use a matched runner client and desktop.

```sh
mbrc-runner plugin fetch v1.5.0
mbrc-runner desktop @desktop plugin status
mbrc-runner monitor @desktop 30 5 > development.jsonl
mbrc-runner desktop @desktop plugin archive
mbrc-runner monitor @desktop 30 5 > baseline.jsonl
mbrc-runner desktop @desktop plugin install v1.5.0
mbrc-runner monitor @desktop 30 5 > production.jsonl
mbrc-runner desktop @desktop plugin restore
mbrc-runner desktop @desktop plugin status
```

For an app test agent, check `desktop @desktop plugin status` before
switching. Read the JSON fields `state` (original, baseline or a release tag),
`running` and `ready`. Skip a switch if the requested state is already selected.
Switches start the player. Use `mbrc-runner desktop @desktop stop` and
`mbrc-runner desktop @desktop start` to take the same instance down and up
without changing versions. Use `restart` to exercise reconnection. Serialize
these operations for one VM. After a timeout, query status again before
deciding whether to retry. Restore the original in test teardown.

Run each line separately and check its result. Allow the same warm-up
period after each startup. Run `mbrc-runner cycles @desktop 5` in each
state for restart timings, which include shutdown and runner overhead.
Compare private bytes, working set, handles, threads and CPU time deltas
within one PID. A baseline has no plugin latency. The v1 handshake and
v2 HTTP timings measure different operations.

- **Archive** stops MusicBee gracefully, moves only the three Remote
  binaries and `AppData/mb_remote` out of service, then starts MusicBee.
  The baseline expects a responsive window without a player listener on
  port 3000. MusicBee's database and other plugins stay in place.
- **Install** also works directly from the original build. It preserves
  that original across later switches. Each stable version gets its own
  settings directory and may need first-run setup or client pairing.
  Use the default port 3000. Version 1 uses the legacy TCP protocol
  handshake. The original development build and v2 use HTTP capabilities.
- **Restore** returns to the original binaries and settings, including
  after several version switches. Compare the three SHA-256 values with
  the first status result. Restore before deploying another reviewed build.
  A status result names the selected state, version when available,
  file hashes in bundle order and the observed player status.

The optional fetch step primes the Linux cache without contacting the VM.
On a miss the runner uses `curl` over HTTPS to fetch the official plugin
release manifest, signature and ZIP. Only stable `vX.Y.Z` tags with the
supported signed manifest and three required files work. The runner checks
the Minisign signature against the plugin keys compiled into both peers,
checks the ZIP length and SHA-512 digest, and extracts only the named files.
It stores the verified binaries and signed metadata in
`${XDG_CACHE_HOME:-$HOME/.cache}/mbrc-runner/releases/<tag>`, discarding the
ZIP. Each reuse verifies the cached files without GitHub access. Installation
still transfers the bundle over QUIC and verifies it again on Windows.
A bad cache entry fails closed. Remove just that version directory to
refetch it or reclaim space. This cache is independent of the build cache.

The portable `.mbrc-plugin` directory holds the original, version settings
and switch state. Treat it as private. On a startup failure the runner
attempts to restore the previous state. If interrupted, inspect status
before retrying. A remaining `pending` marker blocks new switches. Keep
MusicBee closed, preserve the entire directory and recover the original
files and matching settings from backup before clearing an interrupted
state. Do not delete the archive as part of cache cleanup.

### App compatibility matrix

Repeat the matrix on Android and iOS. Record the app build, OS, MusicBee
build, plugin status JSON and test library revision with each result.

| Plugin state | Published app | Development app |
| --- | --- | --- |
| Signed v1.5.0 | Establish expected behavior | Verify legacy negotiation and fallback for missing features |
| Development build | Check existing clients still connect and control playback | Check new capabilities and supported protocol versions |
| Archived | Confirm offline state and bounded reconnect attempts | Confirm no stale success, crash or unbounded retry |
| Restored while connected | Verify reconnect and state refresh | Verify renegotiation and removal of stale capabilities |

For each connected combination, check allowed and rejected connections,
browse and search, artwork, playback, position, queue edits and event
delivery. Confirm unsupported actions are hidden or fail clearly. Switch
from production to development and back with a client open, check for
duplicate subscriptions and verify the queue matches MusicBee. Keep
app assertions in the client repositories. Runner readiness alone does
not prove app compatibility.

### Retire legacy access

After confirming a reboot, verification, desktop control and deployment,
remove only the dedicated runner public key from the Windows authorized
keys file. Keep unrelated entries. Confirm the old key fails and check
both QUIC endpoints again before archiving the legacy helper and client
scripts. Remove obsolete shortcuts and any saved launcher credentials.
The runner no longer accepts aliases or starts SSH.
