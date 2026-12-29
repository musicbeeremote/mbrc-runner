# Verify a download

Download your package, `SHA256SUMS` and `SHA256SUMS.minisig` from the same
release into an empty directory. Pin all three runner public keys from a trusted checkout
of `release/keys/` in advance. Verify them independently with the maintainer.
Copy the public keys alongside the downloads. Check the release tag’s
`release/keys/active` against the maintainer’s rotation announcements.
Use the corresponding previously pinned key below. Never accept a revoked
key. The examples use the initial signer, `release-1.pub`. Use GitHub CLI and Minisign. Stop on any
failure. These examples assume the repository is `musicbeeremote/mbrc-runner`
and version 0.6.0. Select the intended tag and file before running them.

## Linux

From a trusted checkout containing the installer and independently pinned
active key, run the following for the latest stable release.

```sh
bash scripts/install-linux.sh
bash scripts/install-linux.sh --check
```

Append a stable tag to either command to pin the version. The script verifies
the Minisign signature and exact package hash, then verifies GitHub attestations
for the archive, checksum file and signature against the repository, workflow,
tag and commit. GitHub CLI must support `--deny-self-hosted-runners` and
`--source-digest`. A key rotation requires updating the trusted checkout.
Never use a script and key taken solely from an unverified download.

The executable is installed using a same-directory rename under
`~/.local/bin`. Starting with v0.6.0 the installer also verifies and installs
the versioned Markdown skill described in the README. Earlier releases
remain usable without the skill. A different previous binary is retained under
`~/.local/state/mbrc-runner/`. An unchanged binary is left in place.
To roll back to a trusted release, run the installer with the older tag.
The installer does not change shell profiles or pairing material.

For a manual CLI-only installation use the commands below. Use the installer above for the matching skill.

```sh
set -eu
file=mbrc-runner-0.6.0-linux-x86_64.tar.gz
repo=musicbeeremote/mbrc-runner
gh attestation verify "$file" --repo "$repo" --signer-workflow "$repo/.github/workflows/ci.yml" --source-ref refs/tags/v0.6.0
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig -p release-1.pub
grep -Fx "$(sha256sum "$file")" SHA256SUMS
tar -xzf "$file"
install -Dm755 mbrc-runner-0.6.0-linux-x86_64/mbrc-runner "$HOME/.local/bin/mbrc-runner"
```

Include `$HOME/.local/bin` in PATH. Install Git and follow [setup](setup.md).

## Windows

```powershell
$ErrorActionPreference = 'Stop'
$file = 'mbrc-runner-0.6.0-windows-x86_64-setup.exe'
$repo = 'musicbeeremote/mbrc-runner'
gh attestation verify $file --repo $repo --signer-workflow "$repo/.github/workflows/ci.yml" --source-ref refs/tags/v0.6.0
if ($LASTEXITCODE) { throw 'Provenance verification failed' }
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig -p release-1.pub
if ($LASTEXITCODE) { throw 'Signature verification failed' }
$hash = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLowerInvariant()
if ((Get-Content SHA256SUMS) -cnotcontains "$hash  $file") { throw 'Checksum mismatch' }
```

After verification run setup as administrator. For the portable ZIP, substitute
its filename and extract it to an operator-controlled directory. These checks
are external to Windows Authenticode. Windows may show an unknown publisher.

## Maintainer checklist

1. Enable Actions and [GitHub artifact attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations).
   Protect the default branch and `v*` tags. Restrict the `release` environment
   to those tags and require reviewer approval. Keep `rehearsal` free of secrets.
2. Generate three independent password-protected Ed25519 keys on an offline
   machine in a private directory. Use distinct passwords and keep encrypted
   backups separately. With Minisign 0.11 omit `-E`. Never reuse plugin keys.

   ```sh
   set -eu
   umask 077
   for n in 1 2 3; do
     minisign -G -E -s "release-$n.key" -p "release-$n.pub"
   done
   ```

3. Transfer only the three public files into `release/keys/` and commit
   them via review before the first tag. Distribute them independently.
   Keep the private halves of keys 2 and 3 offline. Transfer the encrypted
   active key alone to a private location outside the checkout. On Linux
   from the runner checkout, set `key` to that file's path and run

   ```sh
   set -eo pipefail
   base64 -w0 "$key" | gh secret set MINISIGN_SECRET_KEY --env release
   gh secret set MINISIGN_PASSWORD --env release
   ```

   Only the tagged signing job can access these environment secrets after
   approval. Review the tagged workflow and signing script before approving.
   Run **CI and release** manually. It tests both platforms, packages the
   native builds, checks installation and removal on Windows and signs with
   a disposable key. This rehearsal skips production secrets and publication.
4. Update the root, tray and win32 package versions and Cargo.lock together. After review and green CI, tag
   the reviewed commit with `v` plus the exact package version and push the
   tag. CI verifies all three packages against the signed manifest, attests
   all five files and creates a release. Versions containing a hyphen are
   prereleases. Verify the published downloads using the instructions above.

## Rotate the signer

Pause releases and cancel pending signing jobs. If the active key may be
compromised, remove its environment secrets immediately, announce the
revocation through an independent trusted channel and have users remove
that key from their trusted set. Existing offline copies cannot learn of
revocation automatically. Investigate the exposure before promoting a spare.

Change `release/keys/active` by reviewed PR to `release-2` or `release-3`.
Replace both environment secrets with the promoted key and its password.
Keep unused private keys offline. CI checks the signature against the selected
public key and fails on a mismatched secret. Communicate the new signer before
publishing. Replenish a retired slot with a fresh offline key in a separate
review and distribute the new public key independently before relying on it.

## Updating an installed runner

Start with a manually verified v0.7.0 or later installation. Finish any
build or deployment first. Update each machine separately. No paired
client can request installation.

On Linux, use the regular account with curl and the prerequisites for
the Linux installer. Run `mbrc-runner update --check` for JSON without
installation. Run `mbrc-runner update` to replace the executable in
`~/.local/bin` and install the matching versioned skill. The installer
checks the archive, checksum list and signature against GitHub attestations.
It retains a backup in `~/.local/state/mbrc-runner`. After a successful
self-update, `mbrc-runner update --rollback` fetches and verifies the
recorded previous version again.

On Windows, use the standard Program Files installation with the tray,
system curl and an authenticated GitHub CLI in Program Files. Start the
tray as the regular desktop user. **Startup update checks** enables or
disables a best-effort notification at startup. **Check for updates**
checks immediately. Approving an update closes the companion and can
prompt to stop the player. The limited account sends only a request code.
The launcher asks the desktop user before starting verification. The
updater checks GitHub provenance against the release tag, commit and CI
workflow. Confirm the displayed version and approve UAC. The elevated
step downloads again into a fresh Program Files directory, verifies the
signature and exact approved digest and runs interactive setup. Keep the
tray component selected and skip first-time configuration. The regular
updater attempts to reopen the tray on completion or cancellation.

**Roll back runner** uses the previous version recorded in Program Files
by setup. Both platforms require network access, a strictly older recorded
version and a release signed by the active key pinned in the installed
binary. The signed version comes from the Minisign trusted comment on
SHA256SUMS. A stale release older than the installed version fails normal
discovery. A replay of the current release can hide a newer release.
Key rotation or a missing rollback record requires manual verification.
Rollback changes runner code only. Check version, pairing and readiness
afterwards. If setup is interrupted, verify and rerun the desired installer
before resuming work. Older versions can lack the update menu.
