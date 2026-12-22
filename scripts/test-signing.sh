#!/usr/bin/env bash
set -euo pipefail
umask 077
script="$PWD/scripts/sign-release.sh"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir -p release/keys dist
for file in linux-x86_64.tar.gz windows-x86_64-setup.exe windows-x86_64.zip; do
  printf '%s' "$file" > "dist/mbrc-runner-0.1.0-$file"
done
args=()
if minisign -h 2>&1 | grep 'use an Ed25519 key' >/dev/null; then args=(-E); fi
for n in 1 2 3; do
  minisign -G -W "${args[@]}" -p "release/keys/release-$n.pub" -s "$n.key" >/dev/null
done
export MINISIGN_PASSWORD=synthetic
for n in 1 2 3; do
  echo "release-$n" > release/keys/active
  if [[ "$n" != 1 ]] && bash "$script" release dist 0.1.0; then exit 1; fi
  MINISIGN_SECRET_KEY=$(base64 -w0 "$n.key")
  export MINISIGN_SECRET_KEY
  bash "$script" release dist 0.1.0
done
cp release/keys/release-{1,2}.pub
if bash "$script" release dist 0.1.0; then exit 1; fi
