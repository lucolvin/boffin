#!/bin/sh
# Installs the latest boffin release, or updates to it:
#
#   curl -fsSL https://raw.githubusercontent.com/lucolvin/boffin/main/install.sh | sh
#
# BOFFIN_INSTALL_DIR  where to put it (default ~/.local/bin)
# BOFFIN_VERSION      a release other than the latest, such as v0.1.0
# BOFFIN_BASE_URL     where to download from instead of GitHub
set -eu

fail() {
    echo "boffin: $1" >&2
    exit 1
}

# Everything happens in here, so that if the download of this script is cut short, nothing runs.
main() {
    case "$(uname -s)" in
        Darwin) os=apple-darwin ;;
        Linux) os=unknown-linux-musl ;;
        *) fail "there are no builds for $(uname -s)" ;;
    esac
    case "$(uname -m)" in
        arm64 | aarch64) arch=aarch64 ;;
        x86_64 | amd64) arch=x86_64 ;;
        *) fail "there are no builds for $(uname -m)" ;;
    esac
    file=boffin-$arch-$os.tar.gz
    releases=https://github.com/lucolvin/boffin/releases
    if [ -n "${BOFFIN_VERSION:-}" ]; then
        base=$releases/download/$BOFFIN_VERSION
    else
        base=$releases/latest/download
    fi
    base=${BOFFIN_BASE_URL:-$base}
    dir=${BOFFIN_INSTALL_DIR:-$HOME/.local/bin}

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $file"
    curl -fsSL -o "$tmp/$file" "$base/$file" || fail "couldn't download $base/$file"
    curl -fsSL -o "$tmp/$file.sha256" "$base/$file.sha256" || fail "couldn't download the checksum"
    if command -v sha256sum >/dev/null; then sum=sha256sum; else sum='shasum -a 256'; fi
    (cd "$tmp" && $sum -c "$file.sha256" >/dev/null 2>&1) || fail "the download doesn't match its checksum"

    tar -xzf "$tmp/$file" -C "$tmp"
    mkdir -p "$dir"
    # Moved into place, so a boffin that's running isn't written over.
    cp "$tmp/boffin" "$dir/.boffin.new"
    chmod 755 "$dir/.boffin.new"
    mv -f "$dir/.boffin.new" "$dir/boffin"
    echo "Installed $("$dir/boffin" --version) in $dir"

    found=$(command -v boffin || true)
    if [ -z "$found" ]; then
        echo
        echo "$dir isn't in your PATH. Add this to ~/.zshrc, above any line that loads boffin:"
        echo
        echo "  export PATH=\"$dir:\$PATH\""
        echo
        echo "Then open a new terminal and run: boffin setup"
    elif [ "$found" != "$dir/boffin" ]; then
        echo "But $found comes first in your PATH. Remove that one to use this."
    else
        echo "Now run: boffin setup"
    fi
}

main
