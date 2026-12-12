//! kinkoku runs Aidoku sources from the command line: one command, JSON on stdout, exit.

mod download;
mod logs;
mod trace;
mod update;

use kinkoku_abi::http::HttpClient;
use kinkoku_abi::{Client, Net};
use kinkoku_repo::Manager;
use kinkoku_source::{FilterValue, Listing, Manga, Source, io_err};
use kinkoku_store::json::{self, Value};
use kinkoku_store::{Index, Jar};
use serde::Serialize;
use serde_json::json;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const VERSION: &str = match option_env!("KINKOKU_VERSION") {
    Some(v) => v,
    None => "dev",
};
/// armv6, armv7, arm64 or x64: picks the release asset.
pub const ARCH: &str = match option_env!("KINKOKU_ARCH") {
    Some(a) => a,
    None => "",
};

const USAGE: &str = "  repo add <url> | repo refresh | repo list | repo install <id> | repo update
  list
  search <src> <query> [--page N] [--filters JSON]
  search-all <query>
  listing <src> <listingId> [--page N]
  manga <src> <mangaKey>
  download <src> <mangaKey> <chapterKey...> --out <folder> [--eink] [--dither] [--maxw 1072 --maxh 1448] [--conc 2] [--flat] [--source-tag]
  index list | index rm <relPath> [--out <folder>] | index move <fromFolder> <toFolder>
  settings get <src> [key] | settings set <src> <key> <value>
  cookies import <file> | cookies clear
  update [--plugin <dir>]   check for (and install) the latest release

Global: --data <dir> (or KINKOKU_DATA). Env: KINKOKU_FLARESOLVERR, KINKOKU_LANG.
";

pub type Res<T> = Result<T, String>;

/// A command's JSON, already encoded so struct fields keep their order.
pub type Out = Box<RawValue>;

pub fn quote(s: &str) -> String {
    kinkoku_abi::defaults::go_quote(s)
}

pub struct Args {
    pub pos: Vec<String>,
    pub flags: HashMap<String, String>,
}

fn parse_args(input: &[String]) -> Res<Args> {
    let mut a = Args { pos: Vec::new(), flags: HashMap::new() };
    let mut i = 0;
    while i < input.len() {
        let Some(name) = input[i].strip_prefix("--") else {
            a.pos.push(input[i].clone());
            i += 1;
            continue;
        };
        if let Some((k, v)) = name.split_once('=') {
            a.flags.insert(k.into(), v.into());
        } else if matches!(name, "eink" | "dither" | "flat" | "source-tag" | "one-pass") {
            a.flags.insert(name.into(), "true".into());
        } else if i + 1 < input.len() {
            a.flags.insert(name.into(), input[i + 1].clone());
            i += 1;
        } else {
            return Err(format!("--{name} needs a value"));
        }
        i += 1;
    }
    Ok(a)
}

impl Args {
    pub fn flag(&self, name: &str) -> &str {
        self.flags.get(name).map_or("", String::as_str)
    }

    /// strconv.Atoi: Go's int is the word size, so isize.
    pub fn int(&self, name: &str, def: isize) -> Res<isize> {
        let Some(v) = self.flags.get(name) else { return Ok(def) };
        v.parse::<isize>().map_err(|e| {
            let why = match e.kind() {
                std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => "value out of range",
                _ => "invalid syntax",
            };
            format!("--{name}: strconv.Atoi: parsing {}: {why}", quote(v))
        })
    }

    pub fn need(&self, n: usize, what: &str) -> Res<()> {
        if self.pos.len() < n { Err(format!("usage: {what}")) } else { Ok(()) }
    }
}

pub struct App {
    pub data: PathBuf,
    pub jar: Arc<Jar>,
    pub client: Arc<HttpClient>,
    pub repos: Manager,
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let t = trace::Phase::start("run");
    let res = run(&argv);
    t.end();
    let mut out = std::io::stdout().lock();
    let code = match res {
        Ok(None) => 0,
        Ok(Some(v)) => {
            let _ = out.write_all(v.get().as_bytes());
            let _ = out.write_all(b"\n");
            0
        }
        Err(e) => {
            logs::error(&argv, &e);
            let _ = out.write_all(&json::to_line(&json!({ "error": e }), true).unwrap_or_default());
            1
        }
    };
    let _ = out.flush();
    trace::total();
    // Nothing is left to do: skip the destructors (wasm store, HTTP pool).
    std::process::exit(code)
}

fn run(argv: &[String]) -> Res<Option<Out>> {
    let mut a = parse_args(argv)?;
    if a.pos.is_empty() || a.pos[0] == "help" {
        eprint!("kinkoku {VERSION} — Aidoku sources for KOReader\n\n{USAGE}");
        return Ok(None);
    }
    if a.pos[0] == "version" {
        return out(&json!({"arch": ARCH, "version": VERSION})).map(Some);
    }
    let mut data = a.flag("data").to_string();
    if data.is_empty() {
        data = std::env::var("KINKOKU_DATA").unwrap_or_default();
    }
    let data = if data.is_empty() { Path::new(&std::env::var("HOME").unwrap_or_default()).join(".kinkoku") } else { PathBuf::from(data) };
    std::fs::create_dir_all(&data).map_err(|e| io_err("mkdir", &data, &e))?;
    logs::start(&data);
    let jar = Arc::new(Jar::load(&data).map_err(|e| format!("cookies.json: {e}"))?);
    let client = Arc::new(HttpClient::new(&data, jar.clone()));
    let x = App { repos: Manager { data: data.clone(), client: client.clone() }, data, jar, client };

    let cmd = a.pos.remove(0);
    let sub = a.pos.first().cloned().unwrap_or_default();
    let out = match cmd.as_str() {
        "repo" => x.repo(&sub, &a),
        "list" => x.repos.list().and_then(|l| out(&l)),
        "search" => x.search(&a),
        "search-all" => x.search_all(&a),
        "listing" => x.listing(&a),
        "manga" => x.manga(&a),
        "download" => x.download(&a),
        "index" => x.index(&sub, &a),
        "settings" => x.settings(&sub, &a),
        "cookies" => x.cookies(&sub, &a),
        "update" => x.update(&a),
        _ => Err(format!("unknown command {} (try `kinkoku help`)", quote(&cmd))),
    };
    let _ = x.jar.save();
    out.map(Some)
}

/// Encodes v as Go's json.Encoder with SetEscapeHTML(false) did.
pub fn out<T: Serialize + ?Sized>(v: &T) -> Res<Out> {
    let mut b = json::to_line(v, false).map_err(|e| e.to_string())?;
    b.pop();
    RawValue::from_string(String::from_utf8(b).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

impl App {
    fn repo(&self, sub: &str, a: &Args) -> Res<Out> {
        match sub {
            "add" => {
                a.need(2, "repo add <url>")?;
                let r = self.repos.add(&a.pos[1])?;
                out(&json!({"name": r.name, "sources": r.sources.map_or(0, |s| s.len()), "url": r.url}))
            }
            "list" => {
                let rs = self.repos.repos()?;
                let have: HashMap<String, i64> = self.repos.list()?.into_iter().map(|s| (s.id, s.version)).collect();
                let mut rows = Vec::new();
                for r in rs {
                    for e in r.sources.into_iter().flatten() {
                        let installed = have.get(&e.id).copied().unwrap_or(0);
                        rows.push(kinkoku_repo::Row { entry: e, repo: r.name.clone(), installed });
                    }
                }
                out(&rows)
            }
            "install" => {
                a.need(2, "repo install <id>")?;
                let inst = self.repos.install(&a.pos[1])?;
                out(&json!({"id": a.pos[1], "supported": inst.unsupported().is_empty(), "unsupported": inst.unsupported, "version": inst.version}))
            }
            "refresh" => {
                let (rs, errs) = self.repos.refresh()?;
                out(&json!({"errors": errs, "repos": rs.len()}))
            }
            "update" => self.repos.update().and_then(|u| out(&u)),
            _ => Err("usage: repo add <url> | repo refresh | repo list | repo install <id> | repo update".into()),
        }
    }

    /// The source, with the network handle its requests share (client and rate limit).
    pub fn open(&self, id: &str) -> Res<(Source, Arc<Net>)> {
        let dir = self.repos.source_dir(id);
        if std::fs::metadata(&dir).is_err() {
            return Err(format!("source {} is not installed", quote(id)));
        }
        if !kinkoku_repo::read_installed(&dir).unsupported().is_empty() {
            return Err(format!("source {} needs JavaScript, which kinkoku does not support", quote(id)));
        }
        let net = Arc::new(Net::new(self.client.clone() as Arc<dyn Client>));
        Ok((Source::open(&dir, net.clone())?, net))
    }

    fn search(&self, a: &Args) -> Res<Out> {
        a.need(2, "search <src> <query> [--page N] [--filters JSON]")?;
        let page = a.int("page", 1)?;
        let filters = match a.flag("filters") {
            "" => Vec::new(),
            f => parse_filters(f.as_bytes()).map_err(|e| format!("--filters: {e}"))?,
        };
        let (s, _) = self.open(&a.pos[0])?;
        s.search(&a.pos[1], page as i32, &filters).and_then(|r| out(&r))
    }

    /// Searches page 1 of every installed, supported source, three at a time.
    fn search_all(&self, a: &Args) -> Res<Out> {
        a.need(1, "search-all <query>")?;
        #[derive(Serialize)]
        struct Row {
            source: String,
            name: String,
            entries: Vec<Manga>,
            #[serde(skip_serializing_if = "String::is_empty")]
            error: String,
        }
        let rows: Vec<std::sync::Mutex<Row>> = self
            .repos
            .list()?
            .into_iter()
            .filter(|s| s.supported)
            .map(|s| std::sync::Mutex::new(Row { source: s.id, name: s.name, entries: Vec::new(), error: String::new() }))
            .collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..3.min(rows.len()) {
                sc.spawn(|| {
                    while let Some(row) = rows.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let id = row.lock().unwrap().source.clone();
                        let res = self.open(&id).and_then(|(s, _)| s.search(&a.pos[0], 1, &[]));
                        let mut r = row.lock().unwrap();
                        match res {
                            Ok(res) => r.entries = res.entries,
                            Err(e) => r.error = e,
                        }
                    }
                });
            }
        });
        out(&rows.into_iter().map(|r| r.into_inner().unwrap()).collect::<Vec<_>>())
    }

    fn listing(&self, a: &Args) -> Res<Out> {
        a.need(2, "listing <src> <listingId> [--page N]")?;
        let page = a.int("page", 1)?;
        let (s, _) = self.open(&a.pos[0])?;
        let id = &a.pos[1];
        let mut l = Listing { id: id.clone(), name: id.clone(), kind: 0 };
        for o in s.listings()? {
            if o.id == *id {
                l = o;
            }
        }
        s.manga_list(&l, page as i32).and_then(|r| out(&r))
    }

    fn manga(&self, a: &Args) -> Res<Out> {
        a.need(2, "manga <src> <mangaKey>")?;
        let (s, net) = self.open(&a.pos[0])?;
        let m = s.manga_update(&Manga { key: a.pos[1].clone(), ..Default::default() }, true, true)?;
        let ix = Index::load(&self.data).map_err(|e| e.to_string())?;
        let downloaded: BTreeMap<&str, &str> =
            ix.entries.iter().filter(|e| e.source == a.pos[0] && e.manga_key == m.key).map(|e| (e.chapter_key.as_str(), e.rel_path.as_str())).collect();
        let cover = self.cached_cover(&s, &net, &m.cover);
        #[derive(Serialize)]
        struct MangaOut<'a> {
            #[serde(rename = "coverPath")]
            cover_path: String,
            downloaded: BTreeMap<&'a str, &'a str>,
            manga: &'a Manga,
        }
        out(&MangaOut { cover_path: cover, downloaded, manga: &m })
    }

    fn settings(&self, sub: &str, a: &Args) -> Res<Out> {
        if (sub != "get" && sub != "set") || a.pos.len() < 2 || (sub == "set" && a.pos.len() < 4) {
            return Err("usage: settings get <src> [key] | settings set <src> <key> <value>".into());
        }
        let id = &a.pos[1];
        let dir = self.repos.source_dir(id);
        if kinkoku_source::read_info(&dir).is_err() {
            return Err(format!("source {} is not installed", quote(id)));
        }
        let mut defs = kinkoku_source::load_defaults(&dir)?;
        if sub == "set" {
            defs.set_string(&a.pos[2], &a.pos[3]).map_err(|e| format!("{}: {e}", a.pos[2]))?;
        }
        let mut all = defs.json();
        if a.pos.len() >= 3 {
            let v = all.remove(&a.pos[2]).unwrap_or(Value::Null);
            return out(&json!({ a.pos[2].clone(): v }));
        }
        #[derive(Serialize)]
        struct SettingsOut {
            settings: Vec<kinkoku_source::Setting>,
            values: serde_json::Map<String, Value>,
        }
        out(&SettingsOut { settings: kinkoku_source::read_settings(&dir), values: all })
    }

    fn cookies(&self, sub: &str, a: &Args) -> Res<Out> {
        match sub {
            "import" => {
                a.need(2, "cookies import <file>")?;
                let p = Path::new(&a.pos[1]);
                let f = std::fs::File::open(p).map_err(|e| io_err("open", p, &e))?;
                let n = self.jar.import_netscape(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
                self.jar.save().map_err(|e| e.to_string())?;
                out(&json!({ "imported": n }))
            }
            "clear" => {
                self.jar.clear().map_err(|e| e.to_string())?;
                out(&json!({"cleared": true}))
            }
            _ => Err("usage: cookies import <file> | cookies clear".into()),
        }
    }
}

/// json.Unmarshal into []FilterValue, with Go's messages for the common mistakes.
fn parse_filters(b: &[u8]) -> Res<Vec<FilterValue>> {
    if let Some(e) = json::go_syntax_error(b) {
        return Err(e);
    }
    let v: Value = json::from_slice(b).map_err(|e| e.to_string())?;
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Array(_) => serde_json::from_value(v).map_err(|e| e.to_string()),
        Value::Object(_) => Err("json: cannot unmarshal object into Go value of type []source.FilterValue".into()),
        Value::String(_) => Err("json: cannot unmarshal string into Go value of type []source.FilterValue".into()),
        Value::Number(_) => Err("json: cannot unmarshal number into Go value of type []source.FilterValue".into()),
        Value::Bool(_) => Err("json: cannot unmarshal bool into Go value of type []source.FilterValue".into()),
    }
}

#[cfg(test)]
mod tests;
