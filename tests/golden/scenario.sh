#!/bin/sh
# Runs every CLI command against the fake site and records stdout, exit code and the files
# each run leaves behind. Inside the container: scenario.sh <binary> <outdir>.
set -u
BIN=$1
OUT=$2
W=/run/kinkoku
rm -rf "$W" "$OUT" && mkdir -p "$W" "$OUT/steps"
export KINKOKU_DATA=$W/data SSL_CERT_FILE=/work/certs/ca.pem
M=$W/manga

step() {
	name=$1
	shift
	"$BIN" "$@" >"$OUT/steps/$name.json" 2>"$OUT/steps/$name.stderr"
	echo $? >"$OUT/steps/$name.code"
	wget -qO "$OUT/steps/$name.net" http://127.0.0.1/__stats
}

step version version
step help help
step unknown frobnicate
step flag-missing search --page
step list-empty list
step repo-list-empty repo list
step repo-usage repo
step repo-add repo add https://repo.test/
step repo-add-404 repo add https://repo.test/missing.json
step repo-list repo list
step repo-install repo install en.tcbscans
step repo-install-missing repo install nope
step repo-install-404 repo install en.other
step list list
wget -qO /dev/null http://127.0.0.1/__bump
step repo-refresh repo refresh
step repo-list-refreshed repo list
step repo-update repo update
step search search en.tcbscans piece
step search-filters search en.tcbscans "" --filters '[{"type":"text","id":"author","value":"x"}]'
step search-bad-filter search en.tcbscans x --filters '[{"type":"bogus","id":"a"}]'
step search-bad-json search en.tcbscans x --filters '{'
step search-page search en.tcbscans piece --page=2
step search-not-installed search nope x
step search-all search-all piece
step listing listing en.tcbscans latest
step manga manga en.tcbscans /mangas/5/one-piece
step manga-error manga en.tcbscans /chapters/1/op-1
step settings-get settings get en.tcbscans
step settings-set-float settings set en.tcbscans speed 2.5
step settings-set-list settings set en.tcbscans langs '["vi","en"]'
step settings-set-bool settings set en.tcbscans on true
step settings-get-key settings get en.tcbscans speed
step settings-usage settings get
step download-eink download en.tcbscans /mangas/5/one-piece /chapters/1/op-1 --out "$M" --eink
step download-skip download en.tcbscans /mangas/5/one-piece /chapters/1/op-1 --out "$M" --eink
step download-raw download en.tcbscans /mangas/5/one-piece /chapters/1/op-1 --out "$W/raw"
step download-dither download en.tcbscans /mangas/5/one-piece /chapters/1/op-1 /chapters/2/op-2 --out "$W/flat" --eink --dither --flat --source-tag --conc 4
step download-missing download en.tcbscans /mangas/5/one-piece /nope --out "$M"
step download-usage download en.tcbscans /mangas/5/one-piece /chapters/1/op-1
step download-cf-nosolver download en.tcbscans /mangas/5/one-piece /chapters/3/op-3 --out "$M" --eink
KINKOKU_FLARESOLVERR=http://flare.test:8191/ step download-cf download en.tcbscans /mangas/5/one-piece /chapters/3/op-3 --out "$M" --eink
step download-bench download en.tcbscans /mangas/5/one-piece /chapters/2/op-2 --out "$M" --eink --maxw 758 --maxh 1024 --conc 2
# Go ignores the flag, so this checks that one pass writes what two passes (and Go) write.
step download-one-pass download en.tcbscans /mangas/5/one-piece /chapters/1/op-1 /chapters/2/op-2 --out "$W/one-pass" --eink --conc 2 --one-pass=true
step index-list index list
step index-rm index rm "One Piece & Friends/1102.0 - Behind _Cloudflare_.cbz" --out "$M"
step index-rm-missing index rm nope.cbz
step index-rm-escape index rm ../x.cbz
step index-move index move "$M" "$W/moved"
step index-move-same index move "$W/moved" "$W/moved/"
printf '# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t4102444800\tcf\tabc\n#HttpOnly_www.other.com\tFALSE\t/app\tFALSE\t0\tsid\tx\ty\nbad\n' >"$W/cookies.txt"
step cookies-import cookies import "$W/cookies.txt"
cp "$W/data/cookies.json" "$OUT/cookies-imported.json"
step cookies-clear cookies clear
step cookies-usage cookies
mkdir -p "$W/plugin" && echo old >"$W/plugin/main.lua"
step update update
step update-plugin update --plugin "$W/plugin"

# Files left behind: every JSON state file, the download tree, and the CBZs and covers to
# compare by content.
cd "$W" && find . -type f | sort >"$OUT/files.txt"
mkdir -p "$OUT/files"
find . -type f \( -name '*.json' -o -name '*.log' -o -name '*.cbz' -o -name '*.jpg' -o -name '*.lua' -o -name 'kinkoku.new' \) |
	while read -r f; do
		mkdir -p "$OUT/files/$(dirname "$f")" && cp "$f" "$OUT/files/$f"
	done
