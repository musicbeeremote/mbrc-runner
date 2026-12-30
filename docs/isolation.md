# Separate builds from the MusicBee desktop

Run only trusted commits. A project can execute code as the builder. For
untrusted code, use a disposable VM without library access or credentials.
Local accounts on one Windows system share a kernel and network. A plugin
loaded by MusicBee runs with the desktop account's access. Never load an
unreviewed build into a desktop with access to real data.

## Protect the library first

Keep the live collection disconnected during destructive tests. Use the
desktop account to import only a local synthetic batch into a disposable
MusicBee database. Keep settings, databases, artwork caches, playlists and
plugin data local. Use a separate database for browsing a real collection.
A read-only audio share cannot protect a writable database from local edits.

If realistic browsing is necessary, prefer a read-only snapshot or a
separate export of the audio. Enforce access on the file server, including
effective group rights. Give a dedicated non-admin share user read access
only. Map it solely in the test desktop session. Remove writable connections
and saved credentials for that server from the test VM. Disable guest access.
Do not pass through physical media or expose writable host folders.
Test permissions with a disposable canary folder with matching inherited
rights. Confirm read succeeds and create, rename, modify and delete are
denied on canaries. Never probe writes on a real track. Keep an independent
restorable backup.

For Synology DSM check both users and groups in **Control Panel → Shared
Folder → Edit → Permissions**. A group can grant write access despite an
individual read-only entry. See [Synology permission precedence](https://kb.synology.com/en-sg/DSM/tutorial/no_access_after_granting_permission).

## Prepare the roles

Use a verified x64 installation under Program Files. Create two new local
standard users for the broker and builder. Keep the existing standard test
desktop user. Do not reuse a desktop login for unattended builds. Grant
the two new accounts batch logon rights as described in [setup](setup.md#start-quic-with-the-vm).
Remove any legacy build or shell authorization for the desktop account
before relying on isolation. Stop and disable legacy startup tasks before
cutover. Keep a rollback plan and restrict old identities until revoked.

| Account | Access |
| --- | --- |
| Broker | Read external server and loopback client identities. Accept the paired Linux client and forward to one loopback address. No build profile or store. |
| Builder | Read loopback server identity. Modify private workspace, tools and caches. No external pairing material or desktop files. |
| Desktop | Portable MusicBee, local database, synthetic tracks. No runner keys, job store or build tools. |

Check the ACLs of the portable installation, desktop request directory and
legacy tools separately. Grant access only to the intended accounts. The
initializer creates a new protected data tree. It does not change existing
accounts, library permissions, firewall rules, shares or desktop files.

From **elevated 64-bit PowerShell**, set the three local account names.
Preview first. Apply only on a fresh data root. A partial failure requires
operator inspection before retrying.

```powershell
$install = Join-Path $env:ProgramFiles 'MusicBee Remote Runner'
$data = Join-Path $env:ProgramData 'MBRC-Runner'
$runner = Join-Path $install 'mbrc-runner.exe'
$roles = @{ Broker='mbrc-broker'; Builder='mbrc-build'; Desktop='mbrc-desktop' }
& "$install\scripts\initialize-roles.ps1" @roles
& "$install\scripts\initialize-roles.ps1" @roles -Apply
& $runner pair "$data\broker\external" server
```

Pair with a **fresh** Linux client identity using the [two-screen procedure](setup.md#pair-linux-and-windows-over-quic).
Never reuse a server key that was accessible to builds. Initialization pins
a second, independent pair for the loopback connection. Only administrators
and SYSTEM can modify those identities. Plan rotation of both pairs before
their 90-day expiration.

Provision the [profile toolchain](worker.md#enable-verification) as the
builder in `$data\tools`. Set the absolute path in the administrator-owned
`$install\profiles\tools.txt`. Do not reuse desktop-owned tools or caches.
Test the following in separate PowerShell sessions under the indicated
accounts. Set the same path variables in each session. Set `$address` to
the intended VM interface IP and port, for example `192.0.2.10:44333`.

Builder:

```powershell
& $runner quic-listen 127.0.0.1:44334 "$data\builder\server" "$data\store" --profile "$install\profiles\plugin.ps1"
```

Broker:

```powershell
& $runner quic-broker $address "$data\broker\external" 127.0.0.1:44334 "$data\broker\client"
```

Allow inbound UDP only from the Linux host on the broker interface and
port. Never open the loopback port to the network. Test `check`, sync and
verification. Confirm each role is denied access to the other roles'
private files. Check that the broker and builder cannot access the NAS
or legacy desktop request directory. Account separation does not block
public network services. Restrict outbound access separately as needed.

Stop foreground processes before registering both startup tasks. Use
elevated PowerShell with the same variables. Inspect the preview for each
task before supplying credentials.

```powershell
$register = Join-Path $install 'scripts\register-quic.ps1'
$builder = @{
    Role='Builder'; Account="$env:COMPUTERNAME\$($roles.Builder)"
    Runner=$runner; Address='127.0.0.1:44334'; Identity="$data\builder\server"
    Store="$data\store"; BuildProfile="$install\profiles\plugin.ps1"
}
$broker = @{
    Role='Broker'; Account="$env:COMPUTERNAME\$($roles.Broker)"
    Runner=$runner; Address=$address; Identity="$data\broker\external"
    BrokerClient="$data\broker\client"
}
& $register @builder
& $register @broker
& $register @builder -Apply -Credential (Get-Credential -UserName $builder.Account -Message 'Builder')
& $register @broker -Apply -Credential (Get-Credential -UserName $broker.Account -Message 'Broker')
```

Check both tasks after reboot. A successful Linux `check` exercises both
authenticated connections. The broker never starts a local build if the
builder is unavailable.

## Disposable tracks

Use a disposable local MusicBee database with the NAS disconnected.
The runner cannot tell which database is open. Do not monitor all of
`TestData`. The unmonitored directory holds batches awaiting manual import.

For automatic import, open the disposable TestLibrary and prepare
`TestData\TestLibrary\Media` under the portable root as the test desktop
account. New imports require this directory. Earlier `TestData\AutoImport`
batches still count toward the limit and support cleanup. In MusicBee
library preferences, monitor only the Media folder recursively for new
files and add them to the music library
automatically. Disable file reorganization for this test. Start MusicBee
with the v6 plugin and permit local library browsing. Keep the companion
disconnected from network drives. The runner checks for mapped network
drives, which cannot detect every UNC connection.

From the paired client with matching updated runners on both machines, choose one command.

```sh
mbrc-runner test-tracks @desktop 3 --genre "Synth Pop"
mbrc-runner desktop @desktop test-tracks 3 --format mp3 --genre "Synth Pop" --import
```

The first command only generates files. The second publishes the finished
batch to the monitored directory and waits about 45 seconds for the
loopback library API to confirm the unique album, every title and the
requested genre. It returns JSON with `batch`, `format`, `count`, `genre` and
`imported`. If confirmation fails, inspect the named batch and library
before retrying. MusicBee may still finish importing. Each retry creates
another batch. Remote creation stops at 16 retained batches across both
directories. Cleanup is a separate, explicit operation.

For local generation without import, set `$portable` to the portable
folder containing MusicBee.exe and run as the test desktop account.

```powershell
& "$install\mbrc-runner.exe" test-tracks $portable 3 --genre "Synth Pop"
```

Import the printed batch manually if needed. The count defaults to six
silent WAV files and accepts 1–50. Both local and paired commands accept
`--format wav` (default) or `--format mp3`. MP3 uses 32 kbps mono silence
at 48 kHz with ID3v2.3 tags and rounds up to whole 24 ms frames. The optional genre is a single value
up to 128 UTF-8 bytes. Keep destructive operations limited to these files.

### Repeatable v2 library

With the same isolation and import prerequisites, run
`mbrc-runner test-tracks @desktop --preset v2 --import` once. Omit
`--import` for files only. Local generation also accepts `--preset v2`.
The preset fixes the count, format and genres. It produces eight MP3s,
two tracks per album. Each run prefixes titles and albums with a fresh
batch ID to distinguish repeated imports.

| Album | Album artist | Year | First genre tag | Second genre tag |
| --- | --- | --- | --- | --- |
| Amber | MBRC Alpha | 2020 | Jazz | Jazz; Fusion |
| Birch | MBRC Alpha | 1998 | Fusion | absent |
| Cedar | MBRC Alpha | absent | Été | Rock |
| Dawn | MBRC Beta | 2020 | Rock; Jazz | absent |

The paired reply includes the expected tags in `fixtures`. Import confirmation
matches all eight titles and albums by batch. Compare the observed genre
arrays, artist, years and ordering separately in the client. A semicolon
in a source tag may be interpreted differently by different player settings.
Keep a single batch across comparisons. Never rely on a filename to
identify a MusicBee library entry.

### Clean one generated batch

Use the exact batch ID from the generation report. Check the preview and
confirm that the files are no longer needed. For a monitored batch, stop
the disposable player before applying cleanup. Keep other programs from
editing the folder during removal.

```sh
mbrc-runner desktop @desktop clean-tracks "$batch" --dry-run
mbrc-runner desktop @desktop clean-tracks "$batch" --apply
```

The desktop uses its local generation record under `.mbrc-track-batches`
to recreate expected files in temporary storage. It checks every file
byte for byte before removing any. An absent record, changed tag, link,
extra file or ambiguous location blocks cleanup. There is no force option.
Older batches without records require local review. On success it removes
the matching files, empty batch directory and its record. Removal is
per file. Inspect any interrupted operation locally before continuing.

The runner does not remove MusicBee database entries. A monitored folder
may trigger MusicBee's own reconciliation on startup. Only use this in
a disposable database with the real library disconnected.

## Update an existing portable test plugin (unreleased)

Use the [verified bundle retrieval procedure](worker.md#retrieve-a-verified-plugin-bundle-protocol-v5-unreleased).
Review the exact commit before installing. On the trusted client run
`sha256sum verification.json` and keep the digest separately. Transfer the
unchanged report and the three fetched files to a private, local desktop
directory. Never grant the desktop access to the build store.

Run the installed script as the limited desktop user. Set `$install` to the
runner installation, `$portable` to the portable test application, `$bundle`
to the fetched directory, `$report` to the JSON file and `$pin` to the
digest from the client. Use absolute paths on a fixed local drive. All three
plugin files must already exist in the portable Plugins directory.

```powershell
$update = Join-Path $install 'scripts\install-plugin.ps1'
$options = @{
    PortableRoot = $portable
    Bundle = $bundle
    Report = $report
    ReportSha256 = $pin
}
& $update @options -WhatIf
```

Close the test instance and keep the desktop helper idle. Run the update
and save the backup path and restore digest separately before restarting.

```powershell
$saved = & $update @options
$saved | Format-List
```

The installer stages and verifies all bytes before replacing individual
files. A caught replacement error triggers rollback. A crash or power loss
can leave a partial update. Keep MusicBee closed if rollback fails. To
recover after an interruption use the printed backup path, its
`restore.json` and the printed restore digest. To undo a completed update
after closing MusicBee use the saved values.

```powershell
& $update -Restore -PortableRoot $portable -Bundle $saved.Backup -Report $saved.Report -ReportSha256 $saved.ReportSha256
```

The installer leaves backups under the portable root. Retain the last
working backup until startup and the plugin API have been checked.

## Tray trust boundary

The login launcher uses a local Windows account and passes only validated
settings to the installed tray agent. Its Windows
password stays out of command lines and settings files. The launcher can
store a generic credential for the interactive user, with local-machine
persistence. The limited account owns the QUIC identity and the music
library mapping. If you opt into remembering a NAS login, the agent stores
it as a separate generic credential for this account and UNC path. Code
running under the same account can read it even while disconnected.
Use a dedicated NAS account with server-enforced read-only access.
No deployment key is copied into the launcher profile.

Keep the installation administrator-owned. Account separation here protects
the build store and avoids running the player as the regular user. Sharing a
Windows desktop is not a sandbox for hostile code. Continue reviewing each
deployment. Store only a dedicated low-privilege credential and use a separate
VM for untrusted binaries.

The native Windows bindings are confined to the tray package. The portable
runner retains its unsafe-code ban. Local controls use the same fixed
desktop-worker messages and exclusive lock as QUIC. The tray launches no
user-supplied program or script.
