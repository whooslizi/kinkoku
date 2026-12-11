//! Loads an unpacked Aidoku source and calls its exports.
//!
//! The wasm module is parsed lazily (wasmi's lazy compilation) and instantiated, with its
//! `start` export run, only before the first export call. Commands that never call an export
//! (list, settings, repo, index, a download whose chapters are all indexed) never pay for it.

pub mod models;
pub mod settings;

pub use models::*;
pub use settings::{Setting, load_defaults, preferred_language, read_settings};

use kinkoku_abi::image::Img;
use kinkoku_abi::{Dec, Enc, Host, Net, Obj, Request};
use kinkoku_store::json::null_default;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use wasmi::{Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Val};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct InfoInner {
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(rename = "altNames", deserialize_with = "null_default")]
    pub alt_names: Vec<String>,
    #[serde(deserialize_with = "null_default")]
    pub version: i64,
    #[serde(deserialize_with = "null_default")]
    pub url: String,
    #[serde(deserialize_with = "null_default")]
    pub urls: Vec<String>,
    #[serde(rename = "contentRating", deserialize_with = "null_default")]
    pub content_rating: i64,
    pub languages: Option<Vec<String>>,
    #[serde(rename = "minAppVersion", deserialize_with = "null_default")]
    pub min_app_version: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(rename = "languageSelectType", deserialize_with = "null_default")]
    pub language_select_type: String,
    #[serde(rename = "allowsBaseUrlSelect", deserialize_with = "null_default")]
    pub allows_base_url_select: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Info {
    #[serde(deserialize_with = "null_default")]
    pub info: InfoInner,
    pub listings: Option<Vec<Listing>>,
    #[serde(deserialize_with = "null_default")]
    pub config: Config,
}

pub fn read_info(dir: &Path) -> Result<Info, String> {
    let b = std::fs::read(dir.join("source.json")).map_err(|e| io_err("open", &dir.join("source.json"), &e))?;
    let info: Info = kinkoku_store::json::from_slice(&b).map_err(|e| format!("source.json: {e}"))?;
    if info.info.id.is_empty() {
        return Err("source.json: missing info.id".into());
    }
    Ok(info)
}

/// Go's *PathError text: "open <path>: no such file or directory".
pub fn io_err(op: &str, p: &Path, e: &std::io::Error) -> String {
    let msg = match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        _ => {
            let s = e.to_string();
            s.split(" (os error").next().unwrap_or(&s).to_lowercase()
        }
    };
    format!("{op} {}: {msg}", p.display())
}

pub const ERR_MISSING_RESULT: &str = "source returned no result";
pub const ERR_UNIMPLEMENTED: &str = "source does not implement this";

/// Source errors, by the negative codes aidoku-rs returns.
fn source_error(code: i32) -> &'static str {
    match code {
        -2 => ERR_UNIMPLEMENTED,
        -3 => "source network error",
        -4 => "source html error",
        -5 => "source javascript error",
        -6 => "source canvas error",
        -7 => "source utf-8 error",
        -8 => "source json parse error",
        -9 => "source deserialize error",
        _ => ERR_MISSING_RESULT,
    }
}

/// What process_page_image returned.
pub enum PageImage {
    Image(Arc<Img>),
    Bytes(Vec<u8>),
}

struct Live {
    store: Store<Host>,
    inst: Instance,
}

enum State {
    Pending(Option<Box<Host>>),
    Live(Box<Live>),
    Failed(String),
}

pub struct Source {
    pub info: Info,
    pub dir: PathBuf,
    module: Module,
    engine: Engine,
    state: Mutex<State>,
}

fn engine() -> Engine {
    let mut c = wasmi::Config::default();
    c.compilation_mode(wasmi::CompilationMode::Lazy);
    Engine::new(&c)
}

const MEMORY_LIMIT: usize = 128 << 20;

/// The JS/WebView imports of the wasm in dir (empty = runnable). Parsing is lazy, so this
/// reads the module's sections without compiling any function body.
pub fn unsupported(dir: &Path) -> Result<Vec<String>, String> {
    let p = dir.join("main.wasm");
    let wasm = std::fs::read(&p).map_err(|e| io_err("open", &p, &e))?;
    let m = Module::new(&engine(), &wasm[..]).map_err(|e| e.to_string())?;
    Ok(kinkoku_abi::unsupported(&m))
}

impl Source {
    /// Reads source.json, defaults and main.wasm. Instantiation waits for the first call.
    pub fn open(dir: &Path, net: Arc<Net>) -> Result<Source, String> {
        let info = read_info(dir)?;
        let defs = load_defaults(dir)?;
        let p = dir.join("main.wasm");
        let wasm = std::fs::read(&p).map_err(|e| io_err("open", &p, &e))?;
        let engine = engine();
        let module = Module::new(&engine, &wasm[..]).map_err(|e| e.to_string())?;
        let host = Host::new(&info.info.id, defs, net);
        Ok(Source { info, dir: dir.to_path_buf(), module, engine, state: Mutex::new(State::Pending(Some(Box::new(host)))) })
    }

    pub fn has(&self, export: &str) -> bool {
        self.module.get_export(export).is_some_and(|e| e.func().is_some())
    }

    fn live(&self) -> Result<MutexGuard<'_, State>, String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let State::Pending(h) = &mut *st {
            let host = h.take().expect("pending source has its host");
            *st = match self.instantiate(*host) {
                Ok(l) => State::Live(Box::new(l)),
                Err(e) => State::Failed(e),
            };
        }
        match &*st {
            State::Failed(e) => Err(e.clone()),
            _ => Ok(st),
        }
    }

    fn instantiate(&self, mut host: Host) -> Result<Live, String> {
        host.limits = StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build();
        let mut store = Store::new(&self.engine, host);
        store.limiter(|h| &mut h.limits as &mut StoreLimits);
        let mut linker = Linker::new(&self.engine);
        kinkoku_abi::link(&mut linker, &self.module);
        let inst = linker.instantiate_and_start(&mut store, &self.module).map_err(|e| e.to_string())?;
        if let Some(m) = inst.get_memory(&store, "memory") {
            store.data_mut().set_memory(m);
        }
        if let Some(f) = inst.get_func(&store, "start") {
            f.call(&mut store, &[], &mut []).map_err(|e| format!("start: {e}"))?;
        }
        Ok(Live { store, inst })
    }

    /// Runs f with the instantiated source.
    fn with<T>(&self, f: impl FnOnce(&mut Live) -> Result<T, String>) -> Result<T, String> {
        let mut st = self.live()?;
        let State::Live(l) = &mut *st else { unreachable!() };
        f(l)
    }

    /// Host access outside an export call (descriptors of images a page list returned).
    pub fn host<T>(&self, f: impl FnOnce(&mut Host) -> T) -> Result<T, String> {
        self.with(|l| Ok(f(l.store.data_mut())))
    }

    pub fn search(&self, query: &str, page: i32, filters: &[FilterValue]) -> Result<MangaPageResult, String> {
        self.with(|l| {
            let q = l.store.data_mut().put_str(query);
            let mut e = Enc::default();
            e.uvarint(filters.len() as u64);
            for f in filters {
                if let Err(err) = f.encode(&mut e) {
                    l.remove(q);
                    return Err(err);
                }
            }
            let f = l.store.data_mut().put_bytes(e.b);
            let data = l.call("get_search_manga_list", &[q, page, f]);
            l.remove(f);
            l.remove(q);
            decode(data, MangaPageResult::decode)
        })
    }

    pub fn manga_list(&self, listing: &Listing, page: i32) -> Result<MangaPageResult, String> {
        self.with(|l| {
            let p = l.put_encoded(|e| listing.encode(e));
            let data = l.call("get_manga_list", &[p, page]);
            l.remove(p);
            decode(data, MangaPageResult::decode)
        })
    }

    pub fn listings(&self) -> Result<Vec<Listing>, String> {
        let mut out = self.info.listings.clone().unwrap_or_default();
        if !self.has("get_listings") {
            return Ok(out);
        }
        let dynamic = self.with(|l| {
            let data = l.call("get_listings", &[]);
            decode(data, |d| {
                let n = d.len();
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    if d.err.is_some() {
                        break;
                    }
                    v.push(Listing::decode(d));
                }
                v
            })
        })?;
        out.extend(dynamic);
        Ok(out)
    }

    pub fn manga_update(&self, m: &Manga, details: bool, chapters: bool) -> Result<Manga, String> {
        self.with(|l| {
            let p = l.put_encoded(|e| m.encode(e));
            let data = l.call("get_manga_update", &[p, details as i32, chapters as i32]);
            l.remove(p);
            decode(data, Manga::decode)
        })
    }

    pub fn page_list(&self, m: &Manga, c: &Chapter) -> Result<Vec<Page>, String> {
        self.with(|l| {
            let mut m = m.clone();
            m.chapters = None;
            let mp = l.put_encoded(|e| m.encode(e));
            let cp = l.put_encoded(|e| c.encode(e));
            let data = l.call("get_page_list", &[mp, cp]);
            l.remove(cp);
            l.remove(mp);
            decode(data, |d| {
                let n = d.len();
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    if d.err.is_some() {
                        break;
                    }
                    v.push(Page::decode(d));
                }
                v
            })
        })
    }

    /// The request for a page image: the source's own if it provides one.
    pub fn image_request(&self, url: &str, ctx: Option<&[(String, String)]>) -> Result<Request, String> {
        if !self.has("get_image_request") {
            return Ok(Request::get(url));
        }
        self.with(|l| {
            let u = l.put_encoded(|e| e.str(url));
            let c = l.put_context(ctx);
            let data = l.call("get_image_request", &[u, c]);
            if c >= 0 {
                l.remove(c);
            }
            l.remove(u);
            let rid = decode(data, |d| d.varint() as i32)?;
            match l.store.data_mut().take(rid) {
                Some(Obj::Request(r)) if !r.url.is_empty() => Ok(*r),
                _ => Err(ERR_MISSING_RESULT.to_string()),
            }
        })
    }

    /// Runs process_page_image on a downloaded image: either the original bytes (passed
    /// through) or a new image.
    pub fn process_page(&self, req: &Request, data: Vec<u8>, ctx: Option<&[(String, String)]>) -> Result<PageImage, String> {
        self.with(|l| {
            let img = l.store.data_mut().put_bytes(data);
            let empty = kinkoku_abi::Headers::default();
            let hdr = req.resp_headers.as_ref().unwrap_or(&empty);
            let resp = l.put_encoded(|e| {
                e.uvarint(req.status as u64);
                let flat = hdr.flat();
                e.map(flat.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>().into_iter());
                e.bool(!req.url.is_empty());
                if !req.url.is_empty() {
                    e.str(&req.url);
                }
                let rf = req.headers.flat();
                e.map(rf.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>().into_iter());
                e.varint(img as i64);
            });
            let c = l.put_context(ctx);
            let out = l.call("process_page_image", &[resp, c]);
            if c >= 0 {
                l.remove(c);
            }
            l.remove(resp);
            let r = decode(out, |d| d.varint() as i32);
            let h = l.store.data_mut();
            let r = match r {
                Ok(r) => r,
                Err(e) => {
                    h.remove(img);
                    return Err(e);
                }
            };
            let got = h.take(r);
            if r != img {
                h.remove(img);
            }
            match got {
                Some(Obj::Image(i)) => Ok(PageImage::Image(i)),
                Some(Obj::Bytes(b)) => Ok(PageImage::Bytes(b)),
                _ => Err(ERR_MISSING_RESULT.to_string()),
            }
        })
    }
}

impl Live {
    fn remove(&mut self, d: i32) {
        self.store.data_mut().remove(d)
    }

    fn put_encoded(&mut self, f: impl FnOnce(&mut Enc)) -> i32 {
        let mut e = Enc::default();
        f(&mut e);
        self.store.data_mut().put_bytes(e.b)
    }

    fn put_context(&mut self, ctx: Option<&[(String, String)]>) -> i32 {
        match ctx {
            None => -1,
            Some(c) => self.put_encoded(|e| e.map(c.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>().into_iter())),
        }
    }

    /// Runs an export and returns its decoded result payload.
    fn call(&mut self, name: &str, args: &[i32]) -> Result<Vec<u8>, String> {
        let Some(f) = self.inst.get_func(&self.store, name) else {
            return Err(format!("{name}: {ERR_UNIMPLEMENTED}"));
        };
        let params: Vec<Val> = args.iter().map(|&a| Val::I32(a)).collect();
        let mut res = [Val::I32(0)];
        f.call(&mut self.store, &params, &mut res).map_err(|e| format!("{name}: {e}"))?;
        let ptr = res[0].i32().unwrap_or(-1);
        if ptr < 0 {
            return Err(source_error(ptr).to_string());
        }
        let Some(mem) = self.inst.get_memory(&self.store, "memory") else { return Err(ERR_MISSING_RESULT.into()) };
        let m = mem.data(&self.store);
        let p = ptr as usize;
        let Some(hdr) = m.get(p..p + 12) else { return Err(ERR_MISSING_RESULT.into()) };
        let word = |i: usize| u32::from_le_bytes([hdr[i], hdr[i + 1], hdr[i + 2], hdr[i + 3]]);
        let out = if word(0) == 0xFFFF_FFFF {
            // error message: [-1][cap][len][utf8...]
            let n = word(8).wrapping_sub(12) as usize;
            let msg = m.get(p + 12..p.saturating_add(12).saturating_add(n)).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            Err(msg)
        } else {
            kinkoku_abi::read_result(m, ptr).ok_or_else(|| ERR_MISSING_RESULT.to_string())
        };
        if let Some(free) = self.inst.get_func(&self.store, "free_result") {
            let mut res: Vec<Val> = free.ty(&self.store).results().iter().map(|t| Val::default_for_ty(*t)).collect();
            let _ = free.call(&mut self.store, &[Val::I32(ptr)], &mut res);
        }
        out
    }
}

fn decode<T>(data: Result<Vec<u8>, String>, f: impl FnOnce(&mut Dec) -> T) -> Result<T, String> {
    let data = data?;
    let mut d = Dec::new(&data);
    let v = f(&mut d);
    match d.err {
        Some(e) => Err(e),
        None => Ok(v),
    }
}

#[cfg(test)]
mod tests;
