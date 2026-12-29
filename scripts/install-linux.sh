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
for tool in gh minisign sha256sum tar gzip cmp install mktemp stat; do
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
skill_stage=
cleanup() {
  if [[ -n "$stage" ]]; then rm -f -- "$stage"; fi
  if [[ -n "$skill_stage" ]]; then rm -f -- "$skill_stage"; fi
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
if [[ -n "${MBRC_EXPECTED_SUMS:-}" ]]; then
  cmp -s -- "$MBRC_EXPECTED_SUMS" SHA256SUMS || fail 'Release changed during update.'
fi
grep -Fxq -- "$(sha256sum "$asset")" SHA256SUMS || fail 'Archive digest mismatch.'
for file in "$asset" SHA256SUMS SHA256SUMS.minisig; do
  gh attestation verify "$file" --repo "$repo" --signer-workflow "$repo/.github/workflows/ci.yml" \
    --source-ref "refs/tags/$tag" --source-digest "$commit" --deny-self-hosted-runners >/dev/null
done
tar -xOzf "$asset" -- "$name/mbrc-runner" > candidate
[[ -s candidate ]] || fail 'Empty release binary.'
skill_path="skills/mbrc-runner/SKILL.md"
skill="$HOME/.local/share/mbrc-runner/$tag/$skill_path"
tar -tzf "$asset" > members
if grep -Fxq "$name/$skill_path" members; then
  tar -xOzf "$asset" -- "$name/$skill_path" > skill.md
  [[ -s skill.md ]] || fail 'Empty runner skill.'
  parent="${skill%/*}"
  while [[ "$parent" != "$HOME/.local/share" ]]; do
    [[ ! -L "$parent" ]] || fail "Refusing linked skill directory $parent."
    parent="${parent%/*}"
  done
  [[ ! -L "$skill" && ( ! -e "$skill" || -f "$skill" ) ]] || fail "Refusing to replace $skill."
  if [[ ! -f "$skill" || ! -O "$skill" || $(stat -c %a -- "$skill") != 600 ]] || ! cmp -s skill.md "$skill"; then
    [[ "$mode" != check ]] || fail "Missing or different skill at $skill."
    mkdir -p "${skill%/*}"
    skill_stage=$(mktemp "${skill%/*}/.skill.XXXXXXXX")
    install -m 600 skill.md "$skill_stage"
  fi
elif [[ ! "$tag" =~ ^v0\.[0-5]\.[0-9]+$ ]]; then
  fail 'Missing runner skill.'
fi
if [[ ! -x "$target" ]] || ! cmp -s candidate "$target"; then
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
fi
if [[ -n "$skill_stage" ]]; then
  mv -fT -- "$skill_stage" "$skill"
  skill_stage=
  printf 'Installed %s (%s)\n' "$skill" "$tag"
fi
if [[ -n "$stage" ]]; then
  mv -fT -- "$stage" "$target"
  stage=
  printf 'Installed %s (%s)\n' "$target" "$tag"
else
  printf 'Verified %s (%s)\n' "$target" "$tag"
fi
if [[ $(command -v mbrc-runner || true) != "$target" ]]; then
  printf '%s\n' "Add to your shell profile" "export PATH=\"\$HOME/.local/bin:\$PATH\"" >&2
fi
