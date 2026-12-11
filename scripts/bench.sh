#!/bin/sh
# Benchmarks the Go and the Rust binary against the offline fake site (tests/fakesite) in Linux
# containers: x64, and armv7 under qemu. Each command runs 5 times; the table shows medians of
# wall time, user+sys CPU, peak RSS (busybox time -v), HTTP requests, and the network phase
# (first request to last byte, measured by the site: how long Wi-Fi has to stay on).
#
# usage: scripts/bench.sh [x64] [armv7]     (default: both)
# env:   GO_REF  git revision to build the Go binary from (default: the last one with go.mod)
# Needs docker (with qemu for linux/arm/v7), cargo-zigbuild, python3 and Go.
set -eu
cd "$(dirname "$0")/.."
root=$PWD
work=${WORK:-$root/target/bench}
runs=${RUNS:-5}
mkdir -p "$work/bin" "$work/certs" "$work/out"
archs=${*:-x64 armv7}

src=$root
if [ -n "${GO_REF:-}" ] || [ ! -f go.mod ]; then
	ref=${GO_REF:-$(git rev-list -1 HEAD -- go.mod)^}
	src=$work/go-src && rm -rf "$src" && mkdir -p "$src"
	git archive "$ref" | tar -x -C "$src"
fi
cargo run -q -p fakesite -- gen "$work/certs"
cp tests/golden/scenario.sh source/testdata/en.tcbscans.aix "$work/bin/"

for arch in $archs; do
	case $arch in
	x64) target=x86_64-unknown-linux-musl goarch=amd64 goarm= platform=linux/amd64 ;;
	armv7) target=armv7-unknown-linux-musleabihf goarch=arm goarm=7 platform=linux/arm/v7 ;;
	*) echo "unknown arch $arch" >&2 && exit 2 ;;
	esac
	KINKOKU_VERSION=v0.0.1 KINKOKU_ARCH=$arch cargo zigbuild -q --release -p kinkoku -p fakesite --target "$target"
	cp "target/$target/release/kinkoku" "$work/bin/kinkoku-rust-$arch"
	cp "target/$target/release/fakesite" "$work/bin/fakesite-$arch"
	(cd "$src" && CGO_ENABLED=0 GOOS=linux GOARCH=$goarch GOARM=$goarm go build -trimpath \
		-ldflags="-s -w -X main.version=v0.0.1 -X main.arch=$arch" -o "$work/bin/kinkoku-go-$arch" ./cmd/kinkoku)

	hosts=""
	for h in tcbonepiecechapters.com cdn.test repo.test api.github.com cf.test flare.test; do
		hosts="$hosts --add-host $h:127.0.0.1"
	done
	# shellcheck disable=SC2086,SC2016
	docker run --rm --platform "$platform" $hosts -v "$work:/work" -e ARCH="$arch" -e RUNS="$runs" alpine sh -c '
		/work/bin/fakesite-$ARCH serve /work/certs /work/bin/en.tcbscans.aix >/tmp/site.log 2>&1 &
		until grep -q ready /tmp/site.log 2>/dev/null; do sleep 0.2; done
		export SSL_CERT_FILE=/work/certs/ca.pem KINKOKU_DATA=/run/b/data
		out=/work/out/$ARCH.tsv
		: >"$out"
		for impl in go rust; do
			BIN=/work/bin/kinkoku-$impl-$ARCH
			rm -rf /run/b && mkdir -p /run/b
			$BIN repo add https://repo.test/ >/dev/null
			$BIN repo install en.tcbscans >/dev/null
			wget -qO /dev/null http://127.0.0.1/__stats
			bench() {
				name=$1
				shift
				i=0
				while [ $i -lt "$RUNS" ]; do
					rm -rf /run/b/out /run/b/data/index.json /run/b/data/cache
					busybox time -v -o /tmp/time $BIN "$@" >/tmp/stdout 2>/tmp/stderr
					grep -q "\"error\"" /tmp/stdout && { echo "$impl $name failed: $(cat /tmp/stdout)" >&2; exit 1; }
					printf "%s\t%s\t%s\t%s\n" "$impl" "$name" "$(tr "\t\n" " |" </tmp/time)" "$(wget -qO- http://127.0.0.1/__stats)" >>"$out"
					i=$((i + 1))
				done
			}
			bench list list
			bench search search en.tcbscans piece
			bench search-all search-all piece
			bench manga manga en.tcbscans /mangas/5/one-piece
			bench download-eink download en.tcbscans /mangas/5/one-piece /chapters/2/op-2 --out /run/b/out --eink
			bench download-dither download en.tcbscans /mangas/5/one-piece /chapters/2/op-2 --out /run/b/out --eink --dither
		done'
done

python3 - "$work/out" $archs <<'EOF'
import json, os, re, statistics, sys

out, archs = sys.argv[1], sys.argv[2:]
def field(t, name):
    m = re.search(re.escape(name) + r": ([^|]+)", t)
    return m.group(1).strip()
for arch in archs:
    rows = {}
    for line in open(os.path.join(out, arch + ".tsv")):
        impl, name, t, stats = line.rstrip("\n").split("\t")
        m = re.match(r"(?:(\d+):)?(\d+):([\d.]+)|(\d+)m ([\d.]+)s", field(t, "Elapsed (wall clock) time (h:mm:ss or m:ss)"))
        wall = float(m.group(5)) + 60 * float(m.group(4)) if m.group(4) else float(m.group(3)) + 60 * float(m.group(2)) + 3600 * float(m.group(1) or 0)
        cpu = float(field(t, "User time (seconds)")) + float(field(t, "System time (seconds)"))
        s = json.loads(stats)
        r = rows.setdefault((name, impl), [])
        r.append((wall * 1000, cpu * 1000, int(field(t, "Maximum resident set size (kbytes)")) / 1024, s["requests"], s["network_ms"]))
    print(f"\n### {arch}\n")
    print("| command | impl | wall ms | user+sys ms | peak RSS MiB | requests | network ms |")
    print("|---|---|--:|--:|--:|--:|--:|")
    for (name, impl), r in rows.items():
        med = [statistics.median(c) for c in zip(*r)]
        print(f"| {name} | {impl} | {med[0]:.0f} | {med[1]:.0f} | {med[2]:.1f} | {med[3]:.0f} | {med[4]:.0f} |")
    sizes = {impl: os.path.getsize(os.path.join(out, "..", "bin", f"kinkoku-{impl}-{arch}")) for impl in ("go", "rust")}
    print(f"\nbinary size: go {sizes['go']} bytes, rust {sizes['rust']} bytes")
EOF
