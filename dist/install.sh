#!/bin/sh
# Install Caravan: download the prebuilt binary for this machine from the GitHub release,
# check its SHA-256 and put it in ~/.local/bin.
#
#   curl -fsSL https://caravan.cpanmin.us/install.sh | sh
#   curl -fsSL https://caravan.cpanmin.us/install.sh | sh -s -- --dir /usr/local/bin --version 0.1.0
#
# Options:
#   --dir DIR          where the binary goes (default: ~/.local/bin)
#   --version VERSION  the release to install, such as 0.1.0 (default: the latest)
#   --from URL         where the release's files are (default: the GitHub release); for
#                      trying this script against a local build, such as file://$PWD/target/dist
#
# Runs on macOS (Apple silicon and Intel) and Linux (x86_64 and aarch64; the binary is
# static, so any distribution). It needs curl (or GNU wget), tar, and sha256sum or shasum.
set -eu

repo=https://github.com/miyagawa/caravan
dir=$HOME/.local/bin
version=
base=

say() { printf '%s\n' "$*" >&2; }
die() { say "caravan install: $*"; exit 1; }
usage() {
    say "usage: install.sh [--dir DIR] [--version VERSION] [--from URL]"
    say "  --dir DIR          where the binary goes (default: ~/.local/bin)"
    say "  --version VERSION  the release to install, such as 0.1.0 (default: the latest)"
    say "  --from URL         where the release's files are (default: the GitHub release)"
}

while [ $# -gt 0 ]; do
    case $1 in
        --dir) [ $# -ge 2 ] || die "--dir needs a directory"; dir=$2; shift 2 ;;
        --dir=*) dir=${1#*=}; shift ;;
        --version) [ $# -ge 2 ] || die "--version needs a version"; version=$2; shift 2 ;;
        --version=*) version=${1#*=}; shift ;;
        --from) [ $# -ge 2 ] || die "--from needs a URL"; base=${2%/}; shift 2 ;;
        --from=*) base=${1#*=}; base=${base%/}; shift ;;
        -h | --help) usage; exit 0 ;;
        *) usage; die "unknown option $1" ;;
    esac
done

case $(uname -s) in
    Darwin) os=apple-darwin ;;
    Linux) os=unknown-linux-musl ;;
    *) die "no prebuilt caravan for $(uname -s); build it with: cargo install caravan-perl" ;;
esac
case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) die "no prebuilt caravan for $(uname -m); build it with: cargo install caravan-perl" ;;
esac
# a shell under Rosetta 2 reports x86_64 on Apple silicon: take the native binary
if [ "$os" = apple-darwin ] && [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
    arch=aarch64
fi
target=$arch-$os
name=caravan-$target

if [ -z "$base" ]; then
    case $version in
        "") base=$repo/releases/latest/download ;;
        v*) base=$repo/releases/download/$version ;;
        *) base=$repo/releases/download/v$version ;;
    esac
fi

if command -v curl >/dev/null; then
    fetch() { curl --proto '=https,file' --tlsv1.2 -fsSL -o "$2" "$1"; }
elif command -v wget >/dev/null; then
    # BusyBox's wget can be built to skip certificate checks
    wget --help 2>&1 | grep -q BusyBox && die "needs curl or GNU wget (BusyBox wget may not verify certificates)"
    fetch() { wget -q --https-only -O "$2" "$1"; }
else
    die "needs curl or GNU wget"
fi
if command -v sha256sum >/dev/null; then
    sha256() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null; then
    sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    die "needs sha256sum or shasum"
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/caravan-install.XXXXXX")
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading $name.tar.gz from $base"
fetch "$base/$name.tar.gz" "$tmp/$name.tar.gz" || die "download failed: $base/$name.tar.gz"
fetch "$base/$name.tar.gz.sha256" "$tmp/$name.tar.gz.sha256" || die "download failed: $base/$name.tar.gz.sha256"
want=$(cut -d' ' -f1 < "$tmp/$name.tar.gz.sha256")
got=$(sha256 "$tmp/$name.tar.gz")
[ -n "$want" ] && [ "$want" = "$got" ] || die "checksum mismatch for $name.tar.gz: expected $want, got $got"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
[ -f "$tmp/$name/caravan" ] || die "$name.tar.gz has no $name/caravan"
mkdir -p "$dir"
# a new file renamed over the old one, so a running caravan keeps its binary
# (mktemp makes the new file itself, so no one else's file or link can stand in for it)
new=$(mktemp "$dir/.caravan.XXXXXX") || die "can't write to $dir"
cp "$tmp/$name/caravan" "$new" && chmod 755 "$new" && mv -f "$new" "$dir/caravan" || { rm -f "$new"; die "can't install into $dir"; }

installed=$("$dir/caravan" --version) || die "$dir/caravan doesn't run (is $dir on a noexec file system?)"
say "Installed $installed to $dir/caravan"
case :$PATH: in
    *:"$dir":*) ;;
    *) say "$dir is not on your PATH. Add it in your shell's profile:"
       say "  export PATH=\"$dir:\$PATH\"" ;;
esac
say "Man pages: caravan generate man ~/.local/share/man"
