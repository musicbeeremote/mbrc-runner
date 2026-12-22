#!/usr/bin/env bash
set -euo pipefail
umask 077
mode=$1
dist=$2
version=$3
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[[:alnum:]]+([.-][[:alnum:]]+)*)?$ ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
key="$work/signing.key"
pub="$work/signing.pub"
case "$mode" in
  rehearsal)
    minisign -G -W -p "$pub" -s "$key" >/dev/null
    ;;
  release)
    cp release/minisign.pub "$pub"
    printf '%s' "${MINISIGN_SECRET_KEY:?}" | base64 --decode > "$key"
    test -n "${MINISIGN_PASSWORD:?}"
    ;;
  *) exit 2 ;;
esac
cd "$dist"
assets=("mbrc-runner-$version-linux-x86_64.tar.gz" "mbrc-runner-$version-windows-x86_64-setup.exe" "mbrc-runner-$version-windows-x86_64.zip")
for file in "${assets[@]}"; do
  test -s "$file" && test ! -L "$file" || exit 1
done
sha256sum "${assets[@]}" > SHA256SUMS
printf '%s\n' "${MINISIGN_PASSWORD:-}" | minisign -S -s "$key" -m SHA256SUMS -x SHA256SUMS.minisig -t "mbrc-runner $version"
minisign -V -p "$pub" -m SHA256SUMS -x SHA256SUMS.minisig
sha256sum --strict --check SHA256SUMS
