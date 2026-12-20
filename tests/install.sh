#!/bin/bash
# Checks install.sh against a release made up here.
#
#   cargo build --release && tests/install.sh
set -u

repo=$(cd "$(dirname "$0")/.." && pwd)
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
case "$(uname -s)" in Darwin) os=apple-darwin ;; *) os=unknown-linux-musl ;; esac
case "$(uname -m)" in arm64 | aarch64) arch=aarch64 ;; *) arch=x86_64 ;; esac
"$repo/package.sh" "$repo/target/release/boffin" "$arch-$os" "$dir/release" || exit 1
file=$dir/release/boffin-$arch-$os.tar.gz

path=/usr/bin:/bin
install() {
    env -i HOME="$dir" PATH="$path" BOFFIN_BASE_URL="file://$dir/release" \
        sh <"${1:-$repo/install.sh}" >"$dir/out" 2>&1
}
says() { grep -qF -- "$1" "$dir/out"; }

fails=0
check() {
    if eval "$2"; then echo "ok    $1"; else
        echo "FAIL  $1"
        sed 's/^/      |/' "$dir/out"
        fails=$((fails + 1))
    fi
}

# As if the download stopped halfway through.
head -c "$(($(wc -c <"$repo/install.sh") / 2))" "$repo/install.sh" >"$dir/half.sh"
check "half the script does nothing" '! install "$dir/half.sh" && [ ! -e "$dir/.local/bin" ] && ! says Downloading'
check "installs" 'install && "$dir/.local/bin/boffin" --version | grep -q "^boffin [0-9]"'
check "says when it isn't in PATH" 'says "in your PATH. Add this"'
path=$dir/.local/bin:$path
check "installs again over itself" 'install && says "Now run: boffin setup"'
mkdir "$dir/old" && cp "$repo/target/release/boffin" "$dir/old/boffin"
path=$dir/old:$path
check "points out another boffin" 'install && says "comes first in your PATH"'
rm "$dir/.local/bin/boffin"
echo tampered >>"$file"
check "refuses a file that doesn't match its checksum" \
    '! install && says "match its checksum" && [ ! -e "$dir/.local/bin/boffin" ]'
rm "$file"
check "says when there's nothing to download" '! install && says "download file://"'

echo
[ "$fails" = 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
