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
| `kinkoku` | Go | `cmd/`, `abi/`, `source/`, `repo/`, `store/`, `cbz/`, `eink/` | runs Aidoku sources (wasm), downloads chapters, keeps state |
| `kinkoku.koplugin` | Lua | `kinkoku.koplugin/` | KOReader UI; starts the binary once per action and reads its JSON |

The target device is a jailbroken Kindle Basic 11: armv7, 512 MB RAM, e-ink, FAT32 storage at
`/mnt/us`. Every decision that looks odd (no daemon, one process per command, a custom image
resize, staged binary swaps) comes from that device.

## 2. Setup

Requirements:

- Go (the version in `go.mod`).
- `luacheck` for the plugin (`brew install luacheck` or `luarocks install luacheck`).
- Optional: KOReader on a desktop or device to try UI changes. There is no KOReader in CI.

```sh
go build ./cmd/kinkoku
./kinkoku help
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
cmd/kinkoku/
  main.go        argument parsing, command dispatch, repo/search/listing/manga/settings/cookies
  download.go    download, index (list, rm, move), cover cache
  http.go        HTTP client: browser User-Agent, FlareSolverr challenge solving
  update.go      self-update from GitHub releases (releasesURL)
  logs.go        logs/error.log and logs/crash.log
  e2e_test.go    live network test (build tag e2e)
repo/            source lists (repos.json) and installed sources (sources/<id>/)
source/          loads one source: compiles main.wasm, calls exports, postcard models
abi/             host functions the wasm imports: std, net, html, defaults, canvas, postcard codec
store/           WriteAtomic/WriteJSON/ReadJSON, cookie jar, download index
cbz/             .cbz writer, ComicInfo.xml, file-name sanitizing for FAT32
eink/            grayscale, float32 Catmull-Rom resize, 16-level 4-bit PNG
kinkoku.koplugin/
  main.lua       the whole plugin
  kinkoku_l10n.lua  Vietnamese translations; English strings are the keys
  _meta.lua      plugin name and description
scripts/
  build.sh       cross-compiles the four architectures into kinkoku.koplugin/bin/<arch>/
  migrate-rakuyomi.py  one-off migration from Rakuyomi (see docs/migration.md)
.github/workflows/release.yml  vet, test, luacheck, build, release
```

Package dependencies point one way: `cmd/kinkoku` -> `repo`, `source`, `store`, `cbz`, `eink`;
`repo` -> `source`, `store`; `source` -> `abi`. `abi`, `store`, `cbz` and `eink` import nothing from
the repo.

## 4. The binary's contract

Every command follows the same rules. The plugin depends on all of them.

- One command per run. The result is a single JSON value on stdout.
- Failure prints `{"error": "..."}` on stdout and exits 1. `main` also appends it to
  `logs/error.log`.
- Progress goes to stderr, never stdout: KOReader's popen blocks once stdout has data. The plugin
  polls the stderr file every 2 s and reads the last line that starts with `{`.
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
| `download <src> <manga> <chapter...> --out <dir> [--eink] [--dither] [--maxw --maxh] [--conc N] [--flat] [--source-tag]` | per-chapter results; progress `{"ch","p","n"}` on stderr |
| `index list` / `index rm <rel> [--out]` / `index move <from> <to>` | the download index |
| `settings get <src> [key]` / `settings set <src> <key> <value>` | source settings (`defaults.json`) |
| `cookies import <file>` / `cookies clear` | Netscape cookies.txt import |
| `update [--plugin <dir>]` | `{current, latest, available[, installed]}` |
| `version` | `{version, arch}` |

Flags are `--name value` or `--name=value`. Boolean flags must be listed in `boolFlags` in
`cmd/kinkoku/main.go`, otherwise the parser takes the next argument as their value.

### Keeping sources current

Source lists are cached in `repos.json`. They are downloaded again:

- by **Sources > Install sources** in the plugin, which runs `repo refresh` before `repo list` and
  marks installed sources that have a newer version as "update to vN" (tap to install it);
- by **Sources > Update sources**, which runs `repo update`: refresh, then install every newer
  version it found.

A list that fails to download keeps its cached copy and its error is reported; one broken list
never blocks the others. An update keeps the source's `defaults.json` (the user's settings) and
swaps the folder in only when the new copy is complete (`repo.InstallAix`).

## 5. Rules

These come from `CLAUDE.md` and from bugs that already happened. Break one only with a reason
written in the commit.

General:

- No emoji anywhere: code, UI strings, docs, commit messages. The library star is the only symbol.
- Comments explain a why the code can't show. Don't restate the code.
- No new dependencies unless there is no reasonable alternative. The current set is wazero,
  cascadia, x/net/html and x/image.
- Default branch is `eoleun`. Every push to it publishes a release, so keep it green.

Go:

- `gofmt`, `go vet`, `go test ./...` must be clean.
- Write state with `store.WriteAtomic` / `store.WriteJSON` (temp file + rename). A Kindle can lose
  power at any moment.
- Downloads go to FAT32: file names through `cbz.Sanitize` (it also caps byte length), and
  `os.Chmod` is best-effort, so ignore its error.
- Memory: a download peaks at about 70 MB RSS. Stream; don't hold a whole chapter. Pages are
  fetched up to `--conc` (1 to 4) at a time and written in order. `eink` has its own float32 resize
  because x/image's CatmullRom used four times the memory.
- `source/models.go` field order is the postcard wire order of aidoku-rs. Don't reorder, don't
  insert fields in the middle.
- The wasm runtime is limited to 128 MiB (`WithMemoryLimitPages(2048)` in `source.Open`).
- Wasm calls are not reentrant: `Source` holds a mutex around calls.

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
  `source_tag`, `wifi_off`, `reading_direction`, `view_mode`, `concurrency`, `flaresolverr`, `library`,
  `chapter_order`.

## 6. How to make common changes

### Add a CLI command

1. Add a `case` in `run` (`cmd/kinkoku/main.go`) that calls a method on `*app`.
2. Validate positional arguments with `a.need(n, "usage text")`; read flags from `a.flags` or
   `a.int(name, default)`. Add boolean flags to `boolFlags`.
3. Return a value that encodes to JSON with empty slices, or an error.
4. Add the command to the `usage` string, the README's CLI block and the table above.
5. Test the logic directly (as `move_test.go` tests `moveAll`), or the whole command with
   `run(ctx, []string{"--data", t.TempDir(), ...})` as `e2e_test.go` does.

### Add or fix a host function (source ABI)

1. Find the reference behavior in AidokuRunner (the Swift file is named in `docs/abi.md`). Match
   its return values and error codes exactly; sources depend on them.
2. Implement it in the module's file in `abi/` and register it in that module's map.
3. Add a test in `abi/` (see `helpers_test.go` for the harness that calls host functions without a
   real source).
4. Update the status table in `docs/abi.md`.

Imports that aren't implemented are linked to stubs that log `unimplemented: module.name` and
return -1. Sources importing the `js` module are marked unsupported at install time and never run.

### Change the source models

Check the struct in aidoku-rs first, then mirror its field order in `source/models.go` in both
`encode` and `decode*`. `source/models_test.go` round-trips them; `source/source_test.go` runs a
real source against a fake site, which catches most wire mistakes.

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

`cmd/kinkoku/download.go` drives a chapter; `eink` processes pages; `cbz` writes the archive.
Measure peak memory before and after (`/usr/bin/time -l` on macOS, `-v` on Linux) with a long
webtoon chapter. Keep the `.cbz.tmp` + rename and the SIGTERM cleanup.

## 7. Testing

```sh
gofmt -l .                      # must print nothing
go vet ./... && go test ./...   # offline
luacheck kinkoku.koplugin
scripts/build.sh                # all four architectures must build
go test -tags e2e ./cmd/kinkoku # optional: live sites, may fail for reasons outside kinkoku
```

What the tests cover:

| test | covers |
|---|---|
| `abi/*_test.go` | each host module against wazero, postcard codec, date parsing |
| `source/source_test.go` | a real source (`source/testdata/en.tcbscans.aix`) against a fake website |
| `repo/repo_test.go` | adding a list, installing, `Refresh` picking up list changes, `Update` installing a newer version |
| `store/store_test.go` | atomic writes, cookies, index |
| `cbz/`, `eink/` | names, ComicInfo, image sizes and palettes |
| `cmd/kinkoku/move_test.go`, `update_test.go` | `index move`, plugin zip install |
| `cmd/kinkoku/e2e_test.go` | install, search and download from live community sources |

Tests must not use the network unless they carry the `e2e` build tag. Use `httptest` servers and
`t.TempDir()` for data folders.

## 8. Running on a device

1. `scripts/build.sh` puts binaries in `kinkoku.koplugin/bin/<arch>/kinkoku`.
2. Copy `kinkoku.koplugin` to `/mnt/us/koreader/plugins/` (Kindle) and restart KOReader.
3. The plugin picks the binary from `uname -m` (`ARCHES` in `main.lua`).

Debugging:

- `koreader/settings/kinkoku/run.log`: stderr of the last command.
- `koreader/settings/kinkoku/logs/error.log`: one line per failed command.
- `koreader/settings/kinkoku/logs/crash.log`: Go panics.
- `koreader/crash.log`: KOReader's own log, including Lua errors and `logger.warn` lines from the
  plugin.
- You can run the binary over SSH with the same data folder:
  `KINKOKU_DATA=/mnt/us/koreader/settings/kinkoku /mnt/us/koreader/plugins/kinkoku.koplugin/bin/armv7/kinkoku list`.

## 9. Releases and self-update

- `.github/workflows/release.yml` runs on every push: vet, tests, luacheck, build.
- On `eoleun` it publishes `v0.1.<run_number>` with `kinkoku-<arch>.koplugin.zip` for armv6, armv7,
  arm64 and x64. Each zip holds `kinkoku.koplugin/` with only `bin/<arch>/kinkoku`. Both the
  plugin and the self-update depend on that layout.
- `kinkoku update --plugin <dir>` reads `releasesURL` (`whooslizi/kinkoku`), downloads the zip for
  its own `arch` (baked in by `build.sh` with `-X main.arch`), and writes each file via `.new` +
  rename. The binary itself is left as `kinkoku.new`; the plugin swaps it in before the next run,
  because replacing a running binary on the Kindle can crash it.
- A dev build (`arch` empty) refuses to self-update.

## 10. Licensing

kinkoku follows AidokuRunner, which is source-available and asks that derivatives not be
redistributed. Releases should have the permission of its author (Skittyblock). The test fixture
`source/testdata/en.tcbscans.aix` has its own `NOTICE`.

## 11. Checklist before you finish

- [ ] `gofmt -l .` prints nothing; `go vet ./...` and `go test ./...` pass.
- [ ] `luacheck kinkoku.koplugin` passes.
- [ ] `scripts/build.sh` builds all four architectures.
- [ ] New UI strings have Vietnamese entries.
- [ ] New host functions have a test and a row in `docs/abi.md`.
- [ ] New commands or flags are in `usage`, the README and section 4 here.
- [ ] UI changes were tried in KOReader, or the PR says they weren't.
- [ ] No emoji, no restating comments, no new dependencies.
