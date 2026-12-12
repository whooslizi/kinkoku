# Developer guide

Everything a person or a coding agent needs to change kinkoku safely: how to set up, where things
live, the rules the code follows, how to add the common kinds of change, and how to test and ship.

Read these alongside it:

- [DOCS.md](DOCS.md): architecture walkthrough (life of a command, downloads, state on disk).
- [docs/abi.md](docs/abi.md): every host function a source can import and its status.
- [README.md](README.md): what users see and do.

## 1. What kinkoku is

Two parts that talk only through a process boundary:

| part | language | where | job |
|---|---|---|---|
| `kinkoku` | Rust | `cmd/`, `abi/`, `source/`, `repo/`, `store/`, `cbz/`, `eink/` | runs Aidoku sources (wasm), downloads chapters, keeps state |
| `kinkoku.koplugin` | Lua | `kinkoku.koplugin/` | KOReader UI; starts the binary once per action and reads its JSON |

The target device is a jailbroken Kindle Basic 11: armv7, 512 MB RAM, e-ink, FAT32 storage at
`/mnt/us`. Every decision that looks odd (no daemon, one process per command, a custom image
resize, staged binary swaps) comes from that device.

## 2. Setup

Requirements:

- Rust stable (rustup), plus `rustup target add armv7-unknown-linux-musleabihf
  arm-unknown-linux-musleabi aarch64-unknown-linux-musl x86_64-unknown-linux-musl` and
  [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) with zig for release builds.
- Docker (with qemu for linux/arm/v7) and Go for `scripts/compare.sh` and `scripts/bench.sh`, which
  build the old Go binary from the `go` branch and run it next to the Rust one.
- `luacheck` for the plugin (`brew install luacheck` or `luarocks install luacheck`).
- Optional: KOReader on a desktop or device to try UI changes. There is no KOReader in CI.

```sh
cargo build --release -p kinkoku
cp target/release/kinkoku . && ./kinkoku help
```

Use a throwaway data folder while experimenting so you don't touch `~/.kinkoku`:

```sh
export KINKOKU_DATA=$PWD/.data
./kinkoku repo add https://aidoku-community.github.io/sources/
./kinkoku repo list | head -c 600
./kinkoku repo install en.tcbscans
./kinkoku search en.tcbscans "one piece"
./kinkoku manga en.tcbscans <mangaKey>
./kinkoku download en.tcbscans <mangaKey> <chapterKey> --out ./manga --eink
```

## 3. Repository map

```
cmd/kinkoku/src/
  main.rs        argument parsing, command dispatch, repo/search/listing/manga/settings/cookies
  download.rs    download (network phase, CPU phase), index (list, rm, move), cover cache, cancel
  update.rs      self-update from GitHub releases (RELEASES_URL)
  logs.rs        logs/error.log and logs/crash.log
  trace.rs       KINKOKU_TRACE output
  tests.rs       unit tests, plus the live e2e test (#[ignore])
repo/            source lists (repos.json) and installed sources (sources/<id>/)
source/          loads one source: lazy wasmi module, calls exports, postcard models, settings
abi/             host functions the wasm imports: std, net, html, defaults, canvas, postcard codec;
                 http.rs is the HTTP client (ureq + rustls, redirects, cookies, FlareSolverr)
store/           write_atomic/write_json/read_json, Go-compatible JSON and URLs, cookie jar, index
cbz/             .cbz writer and reader (zip), ComicInfo.xml, file-name sanitizing for FAT32
eink/            image decoding, float32 Catmull-Rom resize, 16-level 4-bit PNG, JPEG covers
tests/fakesite/  offline HTTPS fake of the sites, the repo, GitHub and FlareSolverr
tests/golden/    the scenario compare.sh runs, and the recorded Go output
kinkoku.koplugin/
  main.lua       the whole plugin
  kinkoku_l10n.lua  Vietnamese translations; English strings are the keys
  _meta.lua      plugin name and description
scripts/
  build.sh       cross-compiles the four architectures into kinkoku.koplugin/bin/<arch>/
  compare.sh     Go vs Rust output on the fake site
  bench.sh       Go vs Rust timings (BENCH.md)
  migrate-rakuyomi.py  one-off migration from Rakuyomi (see docs/migration.md)
.github/workflows/release.yml  clippy, test, luacheck, build, release
```

Crate dependencies point one way: `cmd/kinkoku` -> `repo`, `source`, `abi`, `store`, `cbz`,
`eink`; `repo` -> `source`, `cbz`, `store`; `source` -> `abi`; `abi` -> `eink`, `store`. `store`, `cbz`
and `eink` depend on no other kinkoku crate.

## 4. The binary's contract

Every command follows the same rules. The plugin depends on all of them.

- One command per run. The result is a single JSON value on stdout.
- Failure prints `{"error": "..."}` on stdout and exits 1. `main` also appends it to
  `logs/error.log`.
- Progress goes to stderr, never stdout: KOReader's popen blocks once stdout has data. The plugin
  polls the stderr file every 2 s and reads the last line that starts with `{`. `download` puts
  `"net":"done"` on every line once the network phase is over; the plugin turns Wi-Fi back off
  when it sees it (see the comment in `Kinkoku:download`).
- The process exits as soon as its output is written (`std::process::exit`, no destructors).
- Lists the plugin iterates are empty slices, not nil (`[]`, not `null`).
- Data folder: `--data <dir>`, else `KINKOKU_DATA`, else `~/.kinkoku`. On the device the plugin
  passes `koreader/settings/kinkoku`.
- Environment: `KINKOKU_FLARESOLVERR` (FlareSolverr base URL), `KINKOKU_LANG` (two-letter UI
  language, used for source language defaults).

### Commands

| command | returns |
|---|---|
| `repo add <url>` | `{url, name, sources}`; a URL without `.json` gets `/index.min.json` appended |
| `repo refresh` | `{repos, errors}`; downloads every saved list again (new sources, new versions) |
| `repo list` | `[{id, name, version, languages, downloadURL, ..., repo, installed}]` from the saved lists; `installed` is the installed version, absent if not installed |
| `repo install <id>` | `{id, version, supported, unsupported}` |
| `repo update` | `{updated, errors}`; refreshes the lists, then reinstalls every installed source that has a higher version |
| `list` | installed sources with listings and `supported` |
| `search <src> <query> [--page N] [--filters JSON]` | a manga page result |
| `search-all <query>` | results from every supported source |
| `listing <src> <listingId> [--page N]` | a manga page result |
| `manga <src> <mangaKey>` | manga details, chapters, and the local index entries |
| `download <src> <manga> <chapter...> --out <dir> [--eink] [--dither] [--maxw --maxh] [--conc N] [--flat] [--source-tag] [--one-pass]` | per-chapter results; progress `{"ch","p","n"}`, then `{"net":"done"}`, on stderr (`--one-pass`: one line per page, no `net`) |
| `index list` / `index rm <rel> [--out]` / `index move <from> <to>` | the download index |
| `settings get <src> [key]` / `settings set <src> <key> <value>` | source settings (`defaults.json`) |
| `cookies import <file>` / `cookies clear` | Netscape cookies.txt import |
| `update [--plugin <dir>]` | `{current, latest, available[, installed]}` |
| `version` | `{version, arch}` |

Flags are `--name value` or `--name=value`. Boolean flags must be listed in `parse_args` in
`cmd/kinkoku/src/main.rs`, otherwise the parser takes the next argument as their value.

### Keeping sources current

Source lists are cached in `repos.json`. They are downloaded again:

- by **Sources > Install sources** in the plugin, which runs `repo refresh` before `repo list` and
  marks installed sources that have a newer version as "update to vN" (tap to install it);
- by **Sources > Update sources**, which runs `repo update`: refresh, then install every newer
  version it found.

A list that fails to download keeps its cached copy and its error is reported; one broken list
never blocks the others. An update keeps the source's `defaults.json` (the user's settings) and
swaps the folder in only when the new copy is complete (`kinkoku_repo::install_aix`). If the new
`main.wasm` is byte-identical to the installed one, its JavaScript-import check is reused.

## 5. Rules

These come from `CLAUDE.md` and from bugs that already happened. Break one only with a reason
written in the commit.

General:

- No emoji anywhere: code, UI strings, docs, commit messages. The library star is the only symbol.
- Comments explain a why the code can't show. Don't restate the code.
- No new dependencies unless there is no reasonable alternative. The main ones are wasmi,
  html5ever/selectors, ureq/rustls, zune-jpeg, png, gif and image-webp.
- The Go binary's output is the contract. Don't "fix" an output format; where Go behaved oddly,
  keep it and mark it `GO-COMPAT: <why>` (DOCS.md lists them).
- Default branch is `eoleun`. Every push to it publishes a release, so keep it green.

Rust:

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` and `cargo test --workspace`
  must be clean.
- Write state with `kinkoku_store::write_atomic` / `write_json` (temp file + rename). A Kindle can
  lose power at any moment.
- Downloads go to FAT32: file names through `kinkoku_cbz::sanitize` (it also caps byte length),
  and chmod is best-effort, so ignore its error.
- Memory: a download peaks at about 70-80 MB RSS. Fetched pages are kept in memory up to 24 MB and
  spill to a scratch file after that; the CPU phase holds at most `--conc` pages. `eink` has its
  own float32 resize with bounds-check-free inner loops.
- Concurrency is `std::thread` and channels or atomics only: no async runtime, no busy-waiting, no
  polling loops.
- `source/src/models.rs` field order is the postcard wire order of aidoku-rs. Don't reorder, don't
  insert fields in the middle.
- The wasm store is limited to 128 MiB (`StoreLimits` in `Source::instantiate`).
- Wasm calls are not reentrant: `Source` holds a mutex around its instance.

Lua (plugin):

- `_` is the translation function. Throwaway loop variables are `__` (or `___` when nested);
  `.luacheckrc` ignores those.
- KOReader's `Menu` calls `close_callback` after every tap. Open screens with `Kinkoku:show` (one
  Menu per screen) and never close a screen through `close_callback`.
- Refresh an open screen with `Kinkoku:update(menu, items)`.
- JSON `null` can decode to a truthy sentinel. Wrap tables in `list()` and strings in `str()`
  before using them; check numbers with `type(x) == "number"`.
- Anything that runs the binary goes through `self:task(fn)` (offline) or `self:online(fn)`
  (turns Wi-Fi on first), and calls `self:run(args, text, on_progress)` inside. `fn` returns an
  error string to show, or nil.
- Every new UI string needs a Vietnamese entry in `kinkoku_l10n.lua`.
- Plugin settings live in KOReader's `settings/kinkoku.lua`: read with `self:setting(key, default)`,
  write with `self:save(key, value)`. Current keys: `folder`, `eink`, `dither`, `manga_folders`,
  `source_tag`, `wifi_off`, `show_logs`, `reading_direction`, `view_mode`, `concurrency`, `flaresolverr`, `library`,
  `chapter_order`.

## 6. How to make common changes

### Add a CLI command

1. Add a match arm in `run` (`cmd/kinkoku/src/main.rs`) that calls a method on `App`.
2. Validate positional arguments with `a.need(n, "usage text")`; read flags with `a.flag(name)` or
   `a.int(name, default)`. Add boolean flags to `parse_args`.
3. Return `out(&value)` (JSON as Go's encoder wrote it; struct fields keep their order, maps are
   sorted) with empty `Vec`s rather than `None` for lists, or an `Err(String)`.
4. Add the command to `USAGE`, the README's CLI block and the table above.
5. Test it in `cmd/kinkoku/src/tests.rs`, directly or through `run(&argv)` as the e2e test does,
   and add a step to `tests/golden/scenario.sh` if Go had the command.

### Add or fix a host function (source ABI)

1. Find the reference behavior in AidokuRunner (the Swift file is named in `docs/abi.md`). Match
   its return values and error codes exactly; sources depend on them.
2. Implement it in the module's file in `abi/src/` and register it in that module's `link` with
   `host_fn!`.
3. Add a test in `abi/src/tests.rs` (the `Guest` helper calls host functions without a real
   source).
4. Update the status table in `docs/abi.md`.

Imports that aren't implemented are linked to stubs that log `unimplemented: module.name` and
return -1. Sources importing the `js` module are marked unsupported at install time and never run.

### Change the source models

Check the struct in aidoku-rs first, then mirror its field order in `source/src/models.rs` in both
`encode` and `decode`. `source/src/tests.rs` round-trips them and runs a real source against a
fake site, which catches most wire mistakes.

### Add a plugin screen or menu item

1. Build an `items` table: `{ text, mandatory (right-hand text), callback, hold_callback, dim }`.
2. Show it with `self:show(title, items)`.
3. Run binary calls in `self:task` or `self:online`, as in `showInstall`.
4. Add every new string to `kinkoku_l10n.lua`.
5. Run `luacheck kinkoku.koplugin`. Try it in KOReader if you can, and say in the PR if you
   couldn't.

### Add a plugin setting

Add an item in `settingsItems()`, read it with `self:setting(key, default)`, store it with
`self:save`. If the binary needs it, pass it as a flag or environment variable in `Kinkoku:run`
or the specific call; the binary itself never reads KOReader's settings.

### Change downloads or images

`cmd/kinkoku/src/download.rs` drives the two phases; `eink` processes pages; `cbz` writes the
archive. Measure before and after with `KINKOKU_TRACE=1` (CPU, network phase, peak RSS) and
`scripts/bench.sh`, including a long webtoon chapter. Keep the network/CPU split and the
`{"net":"done"}` line, the `.cbz.tmp` + rename and the SIGTERM cleanup. Run `scripts/compare.sh`:
pages must stay identical to Go's (one gray level is allowed for JPEG sources only).

## 7. Testing

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets && cargo test --workspace   # offline
luacheck kinkoku.koplugin
scripts/build.sh                     # all four architectures must build
scripts/compare.sh                   # Go vs Rust on the fake site; needs docker and Go
cargo test -p kinkoku -- --ignored   # optional: live sites, may fail for reasons outside kinkoku
```

What the tests cover:

| test | covers |
|---|---|
| `abi/src/tests.rs` | each host module, postcard codec, date parsing, HTML rendering and entities checked against Go |
| `source/src/tests.rs` | a real source (`source/testdata/en.tcbscans.aix`) against a fake website, model coding |
| `repo/src/tests.rs` | adding a list, installing, `refresh` picking up list changes, `update` installing a newer version |
| `store/src/tests.rs` | atomic writes, cookies, index, Go's JSON error messages |
| `cbz/`, `eink/` | names, ComicInfo, zip dates, image sizes and palettes, gray conversion and JPEG encoding checked against Go |
| `cmd/kinkoku/src/tests.rs` | arguments, `index move` and `rm`, plugin zip install; `e2e` (ignored) uses live community sources |
| `scripts/compare.sh` | every command, Go and Rust side by side on `tests/fakesite` |

Tests must not use the network unless they are `#[ignore]`d. Use a local listener or a fake
`Client`, and a temporary directory for data folders.

## 8. Running on a device

1. `scripts/build.sh` puts binaries in `kinkoku.koplugin/bin/<arch>/kinkoku`.
2. Copy `kinkoku.koplugin` to `/mnt/us/koreader/plugins/` (Kindle) and restart KOReader.
3. The plugin picks the binary from `uname -m` (`ARCHES` in `main.lua`).

Debugging:

- `koreader/settings/kinkoku/run.log`: stderr of the last command.
- `koreader/settings/kinkoku/logs/error.log`: one line per failed command.
- `koreader/settings/kinkoku/logs/crash.log`: panics.
- `koreader/crash.log`: KOReader's own log, including Lua errors and `logger.warn` lines from the
  plugin.
- You can run the binary over SSH with the same data folder:
  `KINKOKU_DATA=/mnt/us/koreader/settings/kinkoku /mnt/us/koreader/plugins/kinkoku.koplugin/bin/armv7/kinkoku list`.

## 9. Releases and self-update

- `.github/workflows/release.yml` runs on every push: clippy, tests, luacheck, build.
- On `eoleun` it publishes `v0.1.<run_number>` with `kinkoku-<arch>.koplugin.zip` for armv6, armv7,
  arm64 and x64. Each zip holds `kinkoku.koplugin/` with only `bin/<arch>/kinkoku`. Both the
  plugin and the self-update depend on that layout.
- `kinkoku update --plugin <dir>` reads `RELEASES_URL` (`whooslizi/kinkoku`), downloads the zip for
  its own `ARCH` (baked in by `build.sh` through `KINKOKU_ARCH`, with `KINKOKU_VERSION`), and
  writes each file via `.new` +
  rename. The binary itself is left as `kinkoku.new`; the plugin swaps it in before the next run,
  because replacing a running binary on the Kindle can crash it.
- A dev build (`arch` empty) refuses to self-update.

## 10. Licensing

kinkoku follows AidokuRunner, which is source-available and asks that derivatives not be
redistributed. Releases should have the permission of its author (Skittyblock). The test fixture
`source/testdata/en.tcbscans.aix` has its own `NOTICE`.

## 11. Checklist before you finish

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` and
      `cargo test --workspace` are clean.
- [ ] `luacheck kinkoku.koplugin` passes.
- [ ] `scripts/build.sh` builds all four architectures.
- [ ] New UI strings have Vietnamese entries.
- [ ] New host functions have a test and a row in `docs/abi.md`.
- [ ] New commands or flags are in `USAGE`, the README and section 4 here.
- [ ] UI changes were tried in KOReader, or the PR says they weren't.
- [ ] No emoji, no restating comments, no new dependencies.
