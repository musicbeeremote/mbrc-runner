#!/usr/bin/env bash
set -euo pipefail
umask 077
export GH_HOST=github.com
repo=musicbeeremote/mbrc-runner
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
bin="${HOME:?}/.local/bin"
target="$bin/mbrc-runner"
backup="$HOME/.local/state/mbrc-runner"
mode=install
fail() { printf '%s\n' "$*" >&2; exit 1; }
usage() { printf '%s\n' 'Usage: bash scripts/install-linux.sh [--check] [vX.Y.Z]'; }
case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  --check) mode=check; shift ;;
esac
(( $# <= 1 )) || { usage >&2; exit 2; }
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'Requires x86-64 Linux.'
(( EUID != 0 )) || fail 'Run as your regular user without sudo.'
for tool in gh minisign sha256sum tar gzip cmp install mktemp; do
  command -v "$tool" >/dev/null || fail "Install $tool first."
done
tag=${1:-}
if [[ -z "$tag" ]]; then
  tag=$(gh release view --repo "$repo" --json tagName --jq .tagName)
fi
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Expected a stable vX.Y.Z tag.'
key=$(<"$root/release/keys/active")
[[ "$key" =~ ^release-[123]$ ]] || fail 'Unknown signing key.'
pub="$root/release/keys/$key.pub"
[[ -s "$pub" ]] || fail 'Missing pinned signing key.'
[[ ! -L "$target" && ( ! -e "$target" || -f "$target" ) ]] || fail "Refusing to replace $target."
work=$(mktemp -d)
stage=
cleanup() {
  if [[ -n "$stage" ]]; then rm -f -- "$stage"; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
cd "$work"
name="mbrc-runner-${tag#v}-linux-x86_64"
asset="$name.tar.gz"
commit=$(gh api "repos/$repo/commits/$tag" --jq .sha)
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || fail 'Release commit unavailable.'
printf 'Verifying %s at %s\n' "$tag" "$commit"
gh release download "$tag" --repo "$repo" -p "$asset" -p SHA256SUMS -p SHA256SUMS.minisig
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig -p "$pub"
grep -Fxq -- "$(sha256sum "$asset")" SHA256SUMS || fail 'Archive digest mismatch.'
for file in "$asset" SHA256SUMS SHA256SUMS.minisig; do
  gh attestation verify "$file" --repo "$repo" --signer-workflow "$repo/.github/workflows/ci.yml" \
    --source-ref "refs/tags/$tag" --source-digest "$commit" --deny-self-hosted-runners >/dev/null
done
tar -xOzf "$asset" -- "$name/mbrc-runner" > candidate
[[ -s candidate ]] || fail 'Empty release binary.'
if [[ -x "$target" ]] && cmp -s candidate "$target"; then
  printf 'Verified %s (%s)\n' "$target" "$tag"
else
  [[ "$mode" != check ]] || fail "Missing or different binary at $target."
  mkdir -p "$bin"
  stage=$(mktemp "$bin/.mbrc-runner.XXXXXXXX")
  install -m 755 candidate "$stage"
  [[ $("$stage" --version) == "mbrc-runner ${tag#v}" ]] || fail 'Unexpected binary version.'
  if [[ -f "$target" ]]; then
    mkdir -p "$backup"
    old=$(mktemp "$backup/previous.XXXXXXXX")
    install -m 700 "$target" "$old"
    printf 'Previous binary retained at %s\n' "$old"
  fi
  mv -fT -- "$stage" "$target"
  stage=
  printf 'Installed %s (%s)\n' "$target" "$tag"
fi
if [[ $(command -v mbrc-runner || true) != "$target" ]]; then
  printf '%s\n' "Add to your shell profile" "export PATH=\"\$HOME/.local/bin:\$PATH\"" >&2
fi
