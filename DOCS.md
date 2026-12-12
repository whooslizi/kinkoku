# How kinkoku works

A map of the repo for people who want to understand it without reading every file. For install
and usage, see [README.md](README.md). For the host functions a source can call, see
[docs/abi.md](docs/abi.md).

## The big picture

```
KOReader
  kinkoku.koplugin/main.lua      menus, settings, library, "next chapter"
        |  runs once per action:  kinkoku <command> <args>   (JSON on stdout, progress on stderr)
        v
kinkoku (Rust binary, one crate per folder)
  cmd/kinkoku      CLI commands, downloads, index, self-update, logs, KINKOKU_TRACE
  repo/            source lists and installed sources
  source/          loads one Aidoku source (.wasm) and calls its exports
  abi/             host functions the source imports (net, html, std, defaults, canvas), HTTP client
  eink/            page images -> 16-gray PNGs sized for the screen
  cbz/             writes chapters as .cbz with ComicInfo.xml
  store/           plain JSON state files, written atomically; cookie jar
```

The plugin keeps no connection to the binary. Every action starts the binary, reads the JSON it
prints, and the binary exits. This keeps memory low on a 512 MB Kindle and means there is no
daemon to manage.

## What an Aidoku source is

A source is an `.aix` file: a zip with `Payload/main.wasm`, `source.json` (name, languages,
listings) and an optional `settings.json`. The wasm is built with
[aidoku-rs](https://github.com/Aidoku/aidoku-rs). It exports functions such as
`get_search_manga_list` and `get_page_list`, and imports host functions to make HTTP requests,
parse HTML, read settings and draw on a canvas. kinkoku is the host: it runs the wasm with
[wasmi](https://github.com/wasmi-labs/wasmi) and provides those imports, following
[AidokuRunner](https://github.com/Aidoku/AidokuRunner).

## Life of a command

Take `kinkoku search en.tcbscans "one piece"`:

1. `cmd/kinkoku/src/main.rs` parses the arguments, opens the data folder (`KINKOKU_DATA`), loads
   the cookie jar and builds the HTTP client (`abi/src/http.rs`: one keep-alive ureq agent, browser
   User-Agent, Go's redirect rules, optional FlareSolverr).
2. `App::open` checks that the source is installed and doesn't need JavaScript, then
   `Source::open` reads `source.json`, registers the settings defaults and parses `main.wasm`
   lazily. Nothing runs yet.
3. `Source::search` instantiates the module on first use (linking the host modules with
   `abi::link` and calling the source's `start` export), encodes the arguments with postcard
   (`abi/src/postcard.rs`), puts them in the host object table, and calls the export. The source
   makes requests through `abi/src/net.rs` and parses HTML through `abi/src/html/`. It returns a
   pointer to a `[len][cap][payload]` buffer.
4. `source/src/models.rs` decodes the payload, the export's buffer is freed with `free_result`,
   and `main` prints the result as JSON and exits right away, without running destructors.

Errors come back as `{"error": "..."}` with a non-zero exit code.

## Host objects and encoding

- The host keeps a table of objects (requests, HTML nodes, images, byte buffers). The source only
  sees integer descriptors (`rid`). `std.destroy` frees one. See `Host` in `abi/src/lib.rs`.
- Structured data crosses the boundary in [postcard](https://postcard.jamesmunns.com/wire-format)
  format. Field order in `source/src/models.rs` matches the aidoku-rs structs exactly; changing the
  order breaks decoding.
- Imports kinkoku doesn't implement are linked to stubs that log `unimplemented: module.name` and
  return -1, so a source fails with a clear message instead of refusing to load.
- Sources importing the `js` module (WebView, JavaScript) are marked unsupported and never run.

## Downloads

`kinkoku download <src> <manga> <chapters...> --out <folder>` (`cmd/kinkoku/src/download.rs`)
works in two phases, so the radio is on only as long as it has to be:

0. If every requested chapter is already in the index, on disk, and the manga has its cover, the
   command answers from the index without starting the source or the network.
1. **Network.** Fetches the manga and its chapters, every requested chapter's page list, the
   cover (once per manga folder), and every page, with 1 to 4 (`--conc`) requests at a time across
   all chapters. A failed page is retried twice (2 s, then 4 s later); a failed page stops the
   rest of its chapter. Fetched pages stay in memory up to 24 MB, then go to a scratch file in
   `cache/`. Then it prints `{"net":"done"}`.
2. **CPU.** For each chapter in order: each page goes through the source's `process_page_image`
   (for sources that descramble images), then the e-ink conversion when `--eink` is set:
   grayscale, Catmull-Rom downscale to the screen, 16 gray levels (optionally Floyd-Steinberg
   dithered), 4-bit PNG. Strips taller than 2:1 (webtoons) are fitted to the screen width only.
   Pages are processed `--conc` at a time and written in order.
3. The file goes to `<Manga>/<Chapter>.cbz`, or `<Manga> - <Chapter>.cbz` in the folder itself with
   `--flat` (the "Save each manga in its own folder" setting turned off).
   `cbz::Writer` writes `<Chapter>.cbz.tmp` (pages stored, not deflated), adds `ComicInfo.xml`, and
   renames it into place. On failure, SIGTERM or a closed stderr the `.tmp` is deleted.
4. The chapter is added to `index.json`, which maps source, manga and chapter keys to the file's
   path relative to the download folder.

Progress lines such as `{"ch":"<key>","p":3,"n":20}` go to stderr: first one per page fetched,
then one per page written. The plugin reads them to show "Downloading chapter 1/3, page 3/20",
then "Saving chapter 1/3, page 3/20". The line
`{"net":"done"}`, and the `"net":"done"` field on every line after it, tells the plugin the last
byte has arrived; it then switches Wi-Fi back off (if it was off before), while the CPU phase
runs.

With `--one-pass` (passed by the plugin when **Turn Wi-Fi off when done** is off, since Wi-Fi
stays on anyway) there is no separate network phase: each worker fetches a page and converts it
right away, as the Go version did, so the two overlap and progress counts each page once.

With `KINKOKU_TRACE=1`, every command also prints `trace phase=<setup|net|cpu|run> wall_ms= user_ms=
sys_ms= requests= connections= bytes=` lines and a final `trace total ... maxrss_kb=` on stderr.

## State on disk

Everything is plain JSON in the data folder, written with `store.WriteAtomic` (temp file + rename):

| file | contents |
|---|---|
| `repos.json` | source lists you added and their sources |
| `sources/<id>/` | the unpacked source, `kinkoku.json` (version, unsupported imports), `defaults.json` (its settings) |
| `cookies.json` | the cookie jar |
| `index.json` | downloaded chapters |
| `flaresolverr.json` | User-Agent per host, saved after a FlareSolverr solve |
| `cache/cover.jpg` | the cover shown on the manga details screen |
| `logs/error.log` | one line per failed command: time, version, arch, arguments, error |
| `logs/crash.log` | panics, from any thread |
| `cache/pages-<pid>.tmp` | fetched pages past the 24 MB memory budget, only during a download |

The plugin keeps its own settings (download folder, library, toggles, chapter order for "next
chapter") in KOReader's `settings/kinkoku.lua`.

## The plugin

`kinkoku.koplugin/main.lua` is one file:

- `Kinkoku:run` starts the binary with `Trapper:dismissablePopen`, shows a cancellable message,
  and kills the process (its pid is written to `run.pid`) if the user cancels.
- `Kinkoku:show` opens one full-screen `Menu` per screen. Back closes only that screen.
- Library is the home screen. The top-left menu opens Search all sources, Sources, Downloads and
  Settings.
- After a chapter's last page, `hookEndOfBook` opens the next chapter, downloading it (and
  refreshing the chapter list from the source) when needed.
- Settings that take a value (download folder, pages downloaded at once, FlareSolverr host) open a
  dialog to choose or type it; on/off settings toggle on tap.
- `kinkoku_l10n.lua` holds Vietnamese translations; English strings are the keys.

## Builds and releases

- `scripts/build.sh` cross-compiles static binaries into `kinkoku.koplugin/bin/<arch>/kinkoku`
  and bakes in the version and architecture.
- `.github/workflows/release.yml` runs clippy, tests and luacheck on every push. On the default
  branch it publishes a release with one `kinkoku-<arch>.koplugin.zip` per architecture.
- `kinkoku update --plugin <dir>` (Settings > Check for updates) downloads the zip for its own
  architecture from the latest release and replaces the plugin files.

## Tests

- `cargo test --workspace` is offline. `source/src/tests.rs` runs a real source
  (`source/testdata/en.tcbscans.aix`) against a fake website.
- `cargo test -p kinkoku -- --ignored` uses the network: installs three community sources,
  searches, and downloads a chapter from each. Sites change, so failures here may not be kinkoku
  bugs.
- `scripts/compare.sh` runs every command of the Go and the Rust binary against `tests/fakesite`
  (an offline HTTPS fake of the sites, the repo, GitHub and FlareSolverr) and diffs stdout, exit
  codes, state files, CBZ pages and covers. `scripts/bench.sh` times the same (BENCH.md).
- `luacheck kinkoku.koplugin` lints the plugin.

## Go compatibility

The binary was ported from Go (kept on the `go` branch), and the Go version's output is the
contract (`tests/golden/`).
Where Go behaved oddly, the Rust code does the same on purpose and says so with a `GO-COMPAT`
comment:

- `source/src/settings.rs`: a multi-select setting whose default is `null` registers as an empty
  list (Go printed `null` for it in `settings get`).
- `repo/src/lib.rs`: installed sources with the same name keep folder order (Go's sort was not
  stable); `repo refresh` with no `repos.json` writes `null`, as Go did.
- `abi/src/html/text.rs`: text that ends in any character whose UTF-8 ends in byte 0xA0 counts
  as ending in a space, as Go's byte test did.
- `abi/src/canvas.rs`: an integer-translation draw uses the source rect's X for its Y origin, as
  x/image's `Copy` path does.
- `store/src/url.rs`: invalid UTF-8 after percent-unescaping becomes U+FFFD (Go kept the bytes).
- `store/src/cookies.rs`: cookie hosts are lowercased as ASCII (Go used Unicode rules).
- `eink/src/decode.rs`: JPEG pages may differ by one gray level, because zune-jpeg's inverse DCT
  is not Go's, and canvas images from color JPEGs use upsampled chroma where Go used nearest.

Deliberate differences: the indexed-download shortcut above (it reports the title saved at
download time), CBZ sizes (deflate level 3 instead of Go's level 6; the `bytes` fields differ, the
pixels don't), the Mozilla roots built in instead of the system's, wording of errors that come from
the network stack or the OS, and, when a chapter fails, the error reported is the first page that
failed to download even if an earlier page would also have failed to process.
