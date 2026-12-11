# Go vs Rust benchmark

`scripts/bench.sh` runs the last Go build and the Rust build against the offline fake site
(`tests/fakesite`) in Linux containers. Each command runs 5 times; the tables show medians.

- **wall, user+sys, peak RSS**: busybox `time -v` around the binary.
- **requests**: HTTP requests the fake site served.
- **network ms**: from the first request to the last byte, measured by the site. This is how long
  Wi-Fi has to stay on.
- **x64** ran under Docker on an Apple Silicon Mac (emulated), **armv7** under qemu-user. Absolute
  numbers are slower than real hardware and RSS includes the emulator's own memory; both binaries
  pay the same overhead, so compare the columns, not the absolute values.
- The downloads are the 14-page bench chapter (1600x2400 JPEGs) at the default 1072x1448, `--conc 2`.

Run it again with `scripts/bench.sh` (needs docker with qemu, cargo-zigbuild, Go and python3).

## armv7 (the Kindle Basic 11's architecture)

| command | impl | wall ms | user+sys ms | peak RSS MiB | requests | network ms |
|---|---|--:|--:|--:|--:|--:|
| list | go | 110 | 110 | 24.6 | 0 | 0 |
| list | rust | 10 | 10 | 8.4 | 0 | 0 |
| search | go | 630 | 650 | 46.9 | 1 | 1 |
| search | rust | 280 | 220 | 20.6 | 1 | 1 |
| search-all | go | 620 | 640 | 47.0 | 1 | 1 |
| search-all | rust | 260 | 190 | 22.4 | 1 | 1 |
| manga | go | 1210 | 1210 | 55.4 | 2 | 186 |
| manga | rust | 550 | 460 | 29.0 | 2 | 196 |
| download --eink | go | 8830 | 16010 | 104.3 | 17 | 7145 |
| download --eink | rust | 5140 | 9630 | 79.0 | 17 | 746 |
| download --eink --dither | go | 9130 | 16860 | 102.1 | 17 | 7429 |
| download --eink --dither | rust | 5750 | 10690 | 78.9 | 17 | 829 |

Binary size: Go 10,027,168 bytes, Rust 5,804,436 bytes.

## x64

| command | impl | wall ms | user+sys ms | peak RSS MiB | requests | network ms |
|---|---|--:|--:|--:|--:|--:|
| list | go | 50 | 40 | 48.7 | 0 | 0 |
| list | rust | 10 | 10 | 6.9 | 0 | 0 |
| search | go | 260 | 230 | 65.1 | 1 | 0 |
| search | rust | 170 | 110 | 14.8 | 1 | 0 |
| search-all | go | 260 | 230 | 64.7 | 1 | 0 |
| search-all | rust | 160 | 110 | 14.8 | 1 | 0 |
| manga | go | 330 | 320 | 70.0 | 2 | 63 |
| manga | rust | 200 | 150 | 22.0 | 2 | 75 |
| download --eink | go | 1240 | 2080 | 121.2 | 17 | 898 |
| download --eink | rust | 1200 | 1610 | 66.3 | 17 | 168 |
| download --eink --dither | go | 1330 | 2270 | 131.0 | 17 | 975 |
| download --eink --dither | rust | 980 | 1440 | 67.4 | 17 | 164 |

Binary size: Go 11,350,176 bytes, Rust 6,911,704 bytes.

## Reading it

- Downloads: Wi-Fi can go off about 10x sooner, because every page is fetched first and the image
  work happens afterwards with the radio off (`{"net":"done"}`, see DOCS.md). CPU time drops by
  about 40%.
- Short commands: the Go binary prepared the whole source wasm up front on every run; the Rust
  one compiles only the functions a command actually runs, and starts in a few milliseconds.
- **Open item:** `manga` keeps the network open 10 ms longer than Go (196 vs 186 ms on armv7). The
  gap between the manga page and the cover request is the source parsing the page, and with lazy
  compilation that is also when its HTML functions get translated. Every other column is better.
- Not measured here: file size. E-ink CBZs come out a little smaller than Go's (deflate level 3 vs
  Go's level 6, same pixels).
