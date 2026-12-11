#!/bin/sh
# Runs the Go and the Rust binary through tests/golden/scenario.sh against the offline fake
# site (tests/fakesite) in a Linux container, then diffs stdout JSON, exit codes, state files,
# CBZ contents (gray levels within ±1) and covers.
#
# usage: scripts/compare.sh [--record]
#   --record   also copy the normalized Go run into tests/golden/expected
# env: GO_BIN    a Linux Go kinkoku built with -X main.version=v0.0.1 -X main.arch=<arch>
#      GO_REF    git revision to build the Go binary from (default: the last one with go.mod)
# Needs docker, cargo-zigbuild, python3, and Go unless GO_BIN is given.
set -eu
cd "$(dirname "$0")/.."
root=$PWD
case "$(docker run --rm alpine uname -m)" in
x86_64) target=x86_64-unknown-linux-musl goarch=amd64 arch=x64 ;;
aarch64) target=aarch64-unknown-linux-musl goarch=arm64 arch=arm64 ;;
*) echo "unsupported docker architecture" >&2 && exit 2 ;;
esac
work=${WORK:-$root/target/compare}
rm -rf "$work/out" && mkdir -p "$work/bin" "$work/certs" "$work/out"

cargo zigbuild -q -p fakesite --target "$target"
cp "target/$target/debug/fakesite" "$work/bin/"
cargo run -q -p fakesite -- gen "$work/certs"
KINKOKU_VERSION=v0.0.1 KINKOKU_ARCH=$arch cargo zigbuild -q --release -p kinkoku --target "$target"
cp "target/$target/release/kinkoku" "$work/bin/kinkoku-rust"

if [ -n "${GO_BIN:-}" ]; then
	cp "$GO_BIN" "$work/bin/kinkoku-go"
else
	src=$root
	if [ -n "${GO_REF:-}" ] || [ ! -f go.mod ]; then
		ref=${GO_REF:-$(git rev-list -1 HEAD -- go.mod)^}
		src=$work/go-src && rm -rf "$src" && mkdir -p "$src"
		git archive "$ref" | tar -x -C "$src"
	fi
	(cd "$src" && CGO_ENABLED=0 GOOS=linux GOARCH=$goarch go build -trimpath \
		-ldflags="-s -w -X main.version=v0.0.1 -X main.arch=$arch" -o "$work/bin/kinkoku-go" ./cmd/kinkoku)
fi
cp tests/golden/scenario.sh source/testdata/en.tcbscans.aix "$work/bin/"

hosts=""
for h in tcbonepiecechapters.com cdn.test repo.test api.github.com cf.test flare.test; do
	hosts="$hosts --add-host $h:127.0.0.1"
done
for impl in go rust; do
	# shellcheck disable=SC2086
	docker run --rm $hosts -v "$work:/work" alpine sh -c "
		/work/bin/fakesite serve /work/certs /work/bin/en.tcbscans.aix > /tmp/site.log 2>&1 &
		until grep -q ready /tmp/site.log; do kill -0 \$! || { cat /tmp/site.log; exit 1; }; sleep 0.2; done
		/work/bin/scenario.sh /work/bin/kinkoku-$impl /work/out/$impl"
	python3 tests/golden/normalize.py "$work/out/$impl" "$work/out/$impl-norm"
done

status=0
diff -ru "$work/out/go-norm" "$work/out/rust-norm" || status=1
(cd "$work/out/go/files" && find . -name '*.cbz' | sort) >"$work/out/cbz.txt"
while IFS= read -r f; do
	printf '%s: ' "$f"
	if ! target/debug/fakesite cbzcmp "$work/out/go/files/$f" "$work/out/rust/files/$f" >"$work/out/cmp.txt" 2>&1; then
		status=1
		echo DIFFERENT
	else
		echo ok
	fi
	sed 's/^/    /' "$work/out/cmp.txt" | grep -v ' 0 of ' || true
done <"$work/out/cbz.txt"
(cd "$work/out/go/files" && find . -name '*.jpg' | sort) >"$work/out/jpg.txt"
while IFS= read -r f; do
	printf '%s: ' "$f"
	target/debug/fakesite imgcmp "$work/out/go/files/$f" "$work/out/rust/files/$f" || status=1
	echo
done <"$work/out/jpg.txt"
if [ "${1:-}" = --record ]; then
	rm -rf tests/golden/expected && cp -r "$work/out/go-norm" tests/golden/expected
fi
[ $status = 0 ] && echo "compare: Go and Rust outputs match"
exit $status
