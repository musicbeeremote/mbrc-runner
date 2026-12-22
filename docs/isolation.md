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

As the test desktop account set `$portable` to the local portable folder
containing MusicBee.exe. Generate a fresh batch for each test run.

```powershell
& "$install\scripts\new-test-tracks.ps1" -PortableRoot $portable
```

Import the printed batch under `TestData` into the disposable database.
The script creates six silent WAV files by default. It never cleans an
existing batch. Keep destructive operations limited to these files.
