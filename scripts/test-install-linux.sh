#!/usr/bin/env bash
set -euo pipefail
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/home"
export PATH="$work/tools:$PATH"
export FIXTURE="$work/assets"
mkdir -p "$HOME/.local/bin" "$FIXTURE" "$work/tools" "$work/scripts" "$work/release/keys"
cp scripts/install-linux.sh "$work/scripts/"
cd "$work"
printf 'release-1\n' > release/keys/active
minisign -G -W -p release/keys/release-1.pub -s "$work/key" >/dev/null
name=mbrc-runner-1.2.3-linux-x86_64
mkdir -p "$name/skills/mbrc-runner"
printf 'sample skill\n' > "$name/skills/mbrc-runner/SKILL.md"
skill="$HOME/.local/share/mbrc-runner/v1.2.3/skills/mbrc-runner/SKILL.md"
cat > "$name/mbrc-runner" <<'BIN'
#!/bin/sh
echo mbrc-runner ${TEST_VERSION:-1.2.3}
BIN
tar -czf "$FIXTURE/$name.tar.gz" "$name"
(
    cd "$FIXTURE"
    sha256sum "$name.tar.gz" > SHA256SUMS
    minisign -S -s "$work/key" -m SHA256SUMS -x SHA256SUMS.minisig
)
cat > tools/gh <<'MOCK'
#!/usr/bin/env bash
set -eu
case "$1 $2" in
    "release view") echo v1.2.3 ;;
    "api repos/musicbeeremote/mbrc-runner/commits/v1.2.3") printf '%040d\n' 1 ;;
    "release download")
        cp "$FIXTURE"/* .
        case "${FAILURE:-}" in
            signature) echo x >> SHA256SUMS ;;
            payload) echo x >> mbrc-runner-1.2.3-linux-x86_64.tar.gz ;;
        esac ;;
    "attestation verify")
        [[ "$*" == *"--signer-workflow musicbeeremote/mbrc-runner/.github/workflows/ci.yml --source-ref refs/tags/v1.2.3 --source-digest 0000000000000000000000000000000000000001 --deny-self-hosted-runners" ]]
        [[ "${FAILURE:-}" != "$3" ]] ;;
    *) exit 2 ;;
esac
MOCK
chmod +x tools/gh
target="$HOME/.local/bin/mbrc-runner"
echo old > "$target"
if bash scripts/install-linux.sh --check; then exit 1; fi
for failure in signature payload "$name.tar.gz" SHA256SUMS SHA256SUMS.minisig; do
    if FAILURE="$failure" bash scripts/install-linux.sh; then exit 1; fi
    grep -Fxq old "$target"
    test ! -e "$skill"
done
if TEST_VERSION=0.0.0 bash scripts/install-linux.sh v1.2.3; then exit 1; fi
test ! -e "$skill"
grep -Fxq old "$target"
bash scripts/install-linux.sh v1.2.3
cmp "$name/mbrc-runner" "$target"
cmp "$name/skills/mbrc-runner/SKILL.md" "$skill"
test ! -x "$skill"
chmod +x "$skill"
if bash scripts/install-linux.sh --check; then exit 1; fi
bash scripts/install-linux.sh
test ! -x "$skill"
mv "${skill%/*}" "$work/linked"
ln -s "$work/linked" "${skill%/*}"
if bash scripts/install-linux.sh; then exit 1; fi
unlink "${skill%/*}"
mv "$work/linked" "${skill%/*}"
echo changed > "$skill"
if bash scripts/install-linux.sh --check; then exit 1; fi
grep -Fxq changed "$skill"
bash scripts/install-linux.sh
cmp "$name/skills/mbrc-runner/SKILL.md" "$skill"
grep -Fxq old "$HOME"/.local/state/mbrc-runner/previous.*
bash scripts/install-linux.sh --check
bash scripts/install-linux.sh
test "$(find "$HOME/.local/state/mbrc-runner" -type f | wc -l)" -eq 1
mv "$target" "$work/real"
ln -s "$work/real" "$target"
if bash scripts/install-linux.sh; then exit 1; fi
test -L "$target"
