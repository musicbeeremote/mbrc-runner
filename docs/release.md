# Verify a download

Download your package, `SHA256SUMS` and `SHA256SUMS.minisig` from the same
release into an empty directory. Obtain `minisign.pub` from a trusted checkout
under `release/` and confirm the key independently with the maintainer.
Keep that key for future updates. Use GitHub CLI and Minisign. Stop on any
failure. These examples assume the repository is `musicbeeremote/mbrc-runner`
and version 0.1.0. Select the intended tag and file before running them.

## Linux

```sh
set -eu
file=mbrc-runner-0.1.0-linux-x86_64.tar.gz
repo=musicbeeremote/mbrc-runner
gh attestation verify "$file" --repo "$repo" --signer-workflow "$repo/.github/workflows/ci.yml" --source-ref refs/tags/v0.1.0
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig -p minisign.pub
grep -Fx "$(sha256sum "$file")" SHA256SUMS
tar -xzf "$file"
install -Dm755 mbrc-runner-0.1.0-linux-x86_64/mbrc-runner "$HOME/.local/bin/mbrc-runner"
```

Include `$HOME/.local/bin` in PATH. Install Git and follow [setup](setup.md).

## Windows

```powershell
$ErrorActionPreference = 'Stop'
$file = 'mbrc-runner-0.1.0-windows-x86_64-setup.exe'
$repo = 'musicbeeremote/mbrc-runner'
gh attestation verify $file --repo $repo --signer-workflow "$repo/.github/workflows/ci.yml" --source-ref refs/tags/v0.1.0
if ($LASTEXITCODE) { throw 'Provenance verification failed' }
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig -p minisign.pub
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
2. Generate a dedicated password-protected Minisign key on a trusted machine.
   With Minisign 2 use `-E` for Ed25519 compatibility with older verifiers.
   With Minisign 0.11 omit `-E`. Keep the encrypted key outside the checkout
   and back it up securely. From the repository root on Linux run

   ```sh
   mkdir -p release
   minisign -G -E -s "$HOME/mbrc-runner.key" -p release/minisign.pub
   base64 -w0 "$HOME/mbrc-runner.key" | gh secret set MINISIGN_SECRET_KEY --env release
   gh secret set MINISIGN_PASSWORD --env release
   ```

3. Commit only the public key and communicate it independently to users.
   Run **CI and release** manually. It tests both platforms, packages the
   native builds, checks installation and removal on Windows and signs with
   a disposable key. This rehearsal skips production secrets and publication.
4. Update Cargo.toml and Cargo.lock together. After review and green CI, tag
   the reviewed commit with `v` plus the exact package version and push the
   tag. CI verifies all three packages against the signed manifest, attests
   all five files and creates a release. Versions containing a hyphen are
   prereleases. Verify the published downloads using the instructions above.
