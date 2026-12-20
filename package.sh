#!/bin/sh
# Packs a binary the way install.sh expects: package.sh BINARY TARGET OUTPUT_DIR
set -eu

root=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp "$1" "$tmp/boffin"
cp "$root/LICENSE" "$root/README.md" "$tmp/"
file=boffin-$2.tar.gz
mkdir -p "$3"
tar -czf "$3/$file" -C "$tmp" boffin LICENSE README.md
cd "$3"
if command -v sha256sum >/dev/null; then sum=sha256sum; else sum='shasum -a 256'; fi
$sum "$file" >"$file.sha256"
