#!/bin/sh
# Cross-compiles kinkoku into kinkoku.koplugin/bin/<arch>/kinkoku: static musl binaries, built
# with cargo-zigbuild (needs zig and `rustup target add` for the four targets).
# Usage: scripts/build.sh [version]
set -eu
cd "$(dirname "$0")/.."
version=${1:-$(git describe --tags --always --dirty 2>/dev/null || echo dev)}

# Each arch gets its own target dir so the four builds run in parallel instead of queueing on
# cargo's lock: the final fat-LTO step is single-threaded, so one build leaves cores idle.
build() { # arch rust-target
	dir=target/build-$1
	# own zigbuild cache: parallel runs race creating the same ar/ranlib symlinks ("File exists")
	KINKOKU_VERSION=$version KINKOKU_ARCH=$1 CARGO_TARGET_DIR=$dir CARGO_ZIGBUILD_CACHE_DIR=$PWD/$dir/zigbuild \
		cargo zigbuild -q --release -p kinkoku --target "$2"
	out=kinkoku.koplugin/bin/$1/kinkoku
	mkdir -p "$(dirname "$out")"
	cp "$dir/$2/release/kinkoku" "$out"
	printf '%-6s %s bytes\n' "$1" "$(wc -c < "$out" | tr -d ' ')"
}

build armv6 arm-unknown-linux-musleabi & p1=$!
build armv7 armv7-unknown-linux-musleabihf & p2=$!
build arm64 aarch64-unknown-linux-musl & p3=$!
build x64 x86_64-unknown-linux-musl & p4=$!
status=0
for p in $p1 $p2 $p3 $p4; do wait "$p" || status=1; done
exit $status
