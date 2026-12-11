#!/bin/sh
# Cross-compiles kinkoku into kinkoku.koplugin/bin/<arch>/kinkoku: static musl binaries, built
# with cargo-zigbuild (needs zig and `rustup target add` for the four targets).
# Usage: scripts/build.sh [version]
set -eu
cd "$(dirname "$0")/.."
version=${1:-$(git describe --tags --always --dirty 2>/dev/null || echo dev)}

build() { # arch rust-target
	KINKOKU_VERSION=$version KINKOKU_ARCH=$1 cargo zigbuild -q --release -p kinkoku --target "$2"
	out=kinkoku.koplugin/bin/$1/kinkoku
	mkdir -p "$(dirname "$out")"
	cp "target/$2/release/kinkoku" "$out"
	printf '%-6s %s bytes\n' "$1" "$(wc -c < "$out" | tr -d ' ')"
}

build armv6 arm-unknown-linux-musleabi
build armv7 armv7-unknown-linux-musleabihf
build arm64 aarch64-unknown-linux-musl
build x64 x86_64-unknown-linux-musl
