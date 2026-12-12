//! download, index and the cover helpers.
//!
//! A download runs in two phases so Wi-Fi can go off early. The network phase fetches the
//! manga, every page list and every page of every requested chapter (at most --conc at a time)
//! and the cover; it ends with a `{"net":"done"}` progress line. The CPU phase then runs
//! process_page_image, the e-ink conversion and the CBZ writes, chapter by chapter.
//!
//! With --one-pass (the plugin's Wi-Fi-stays-on mode) there is no separate network phase: each
//! page is fetched and converted by the same worker, as the Go version did, so network and CPU
//! overlap and progress counts each page once.

use crate::{App, Args, Out, Res, out, quote, trace};
use kinkoku_abi::image::Img;
use kinkoku_abi::{Net, Request};
use kinkoku_cbz::ComicInfo;
use kinkoku_eink::Options;
use kinkoku_source::{Chapter, Manga, PAGE_IMAGE, PAGE_TEXT, PAGE_URL, PAGE_ZIP, PageImage, Source, io_err};
use kinkoku_store::json::Value;
use kinkoku_store::{Entry, Index};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const USE: &str = "download <src> <mangaKey> <chapterKey...> --out <folder> [--eink] [--dither] [--maxw N --maxh N] [--conc N] [--flat] [--source-tag]";

/// Fetched pages kept in memory before they go to a scratch file, so a many-chapter download
/// stays within the Kindle's memory.
const MEM_BUDGET: isize = 24 << 20;

#[derive(Clone, Copy)]
struct Opts {
    eink: bool,
    img: Options,
    conc: usize,
    one_pass: bool,
}

#[derive(Default, Serialize)]
struct ChapterResult {
    key: String,
    #[serde(rename = "relPath", skip_serializing_if = "String::is_empty")]
    rel_path: String,
    #[serde(skip_serializing_if = "kinkoku_store::json::is_zero")]
    pages: i64,
    #[serde(skip_serializing_if = "kinkoku_store::json::is_zero")]
    bytes: i64,
    /// already downloaded
    #[serde(skip_serializing_if = "kinkoku_store::json::is_false")]
    skipped: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
}

#[derive(Serialize)]
struct DownloadOut {
    chapters: Vec<ChapterResult>,
    folder: String,
    title: String,
}

/// What the network phase leaves for a page.
enum Got {
    Fetched(Box<Request>, Blob),
    Image(Arc<Img>),
}

struct PageIn {
    url: String,
    ctx: Option<Vec<(String, String)>>,
    got: Mutex<Option<Result<Got, String>>>,
}

/// One requested chapter: its result so far and, while it is still to be written, its pages.
struct Plan {
    res: ChapterResult,
    ch: Option<Chapter>,
    pages: Vec<PageIn>,
    failed: AtomicBool,
    fetched: AtomicUsize,
}

impl App {
    pub fn download(&self, a: &Args) -> Res<Out> {
        a.need(3, USE)?;
        let folder = PathBuf::from(a.flag("out"));
        if folder.as_os_str().is_empty() {
            return Err(format!("usage: {USE}"));
        }
        let max_w = a.int("maxw", 1072)?;
        let max_h = a.int("maxh", 1448)?;
        let conc = a.int("conc", 2)?.clamp(1, 4) as usize;
        if max_w < 1 || max_h < 1 {
            return Err("--maxw and --maxh must be positive".into());
        }
        let o = Opts {
            eink: a.flag("eink") == "true",
            img: Options { max_w: max_w as usize, max_h: max_h as usize, dither: a.flag("dither") == "true" },
            conc,
            one_pass: a.flag("one-pass") == "true",
        };
        cancel::install();

        let setup = trace::Phase::start("setup");
        let (src, manga_key, keys) = (&a.pos[0], &a.pos[1], &a.pos[2..]);
        let (s, net) = self.open(src)?;
        let flat = a.flag("flat") == "true";
        let tag = a.flag("source-tag") == "true";
        let mut ix = Index::load(&self.data).map_err(|e| e.to_string())?;
        if let Some(out) = all_indexed(&ix, &s, src, manga_key, keys, &folder, flat, tag) {
            setup.end();
            return Ok(out);
        }

        let m = s.manga_update(&Manga { key: manga_key.clone(), ..Default::default() }, true, true)?;
        let title = if m.title.is_empty() { m.key.clone() } else { m.title.clone() };
        let label = label(&s, &title, tag);
        let manga_dir = if flat { String::new() } else { kinkoku_cbz::sanitize(&label) };
        let dir = folder.join(&manga_dir);
        std::fs::create_dir_all(&dir).map_err(|e| io_err("mkdir", &dir, &e))?;
        remove_stale_temps(&dir);
        let cover_path = dir.join("cover.jpg");
        let want_cover = !flat && !exists(&cover_path) && !m.cover.is_empty();
        let mut plans: Vec<Plan> = keys.iter().map(|k| plan(&s, &ix, src, &m, k, &folder)).collect();
        setup.end();

        let t = trace::Phase::start("net");
        let spill = Spill::new(&self.data);
        let jobs: Vec<(usize, usize)> = plans
            .iter()
            .enumerate()
            .filter(|(_, p)| !o.one_pass && p.ch.is_some() && !p.failed.load(Relaxed))
            .flat_map(|(ci, p)| (0..p.pages.len()).filter(|&pi| p.pages[pi].got.lock().unwrap().is_none()).map(move |pi| (ci, pi)))
            .collect();
        let cover = Mutex::new(None);
        let next = AtomicUsize::new(0);
        std::thread::scope(|sc| {
            if want_cover {
                sc.spawn(|| *cover.lock().unwrap() = fetch(&s, &net, &m.cover, None).ok().and_then(|r| r.data));
            }
            for _ in 0..conc.min(jobs.len()) {
                sc.spawn(|| {
                    while let Some(&(ci, pi)) = jobs.get(next.fetch_add(1, Relaxed)) {
                        let p = &plans[ci];
                        if p.failed.load(Relaxed) {
                            continue;
                        }
                        let pg = &p.pages[pi];
                        let got = fetch(&s, &net, &pg.url, pg.ctx.as_deref()).and_then(|mut r| {
                            let data = r.data.take().unwrap_or_default();
                            Ok(Got::Fetched(Box::new(r), spill.put(data)?))
                        });
                        if got.is_err() {
                            p.failed.store(true, Relaxed);
                        }
                        *pg.got.lock().unwrap() = Some(got);
                        let n = p.fetched.fetch_add(1, Relaxed) + 1;
                        progress(json!({"ch": p.res.key, "n": p.pages.len(), "p": n}));
                    }
                });
            }
        });
        if !o.one_pass {
            progress(json!({"net": "done"}));
        }
        t.end();

        let t = trace::Phase::start("cpu");
        if let Some(b) = cover.into_inner().unwrap()
            && let Some(jpg) = cover_jpeg(&b, &o.img)
        {
            let _ = kinkoku_store::write_atomic(&cover_path, &jpg);
        }
        let mut results = Vec::with_capacity(plans.len());
        let mut ok = 0;
        for p in plans.iter_mut() {
            let mut r = std::mem::take(&mut p.res);
            if let Some(ch) = p.ch.take() {
                let name =
                    if flat { kinkoku_cbz::flat_name(&label, ch.number, &ch.title, &ch.key) } else { kinkoku_cbz::chapter_name(ch.number, &ch.title, &ch.key) };
                let file = unique_name(&ix, src, &m.key, &manga_dir, &name, &ch.key) + ".cbz";
                let rel = if manga_dir.is_empty() { file } else { format!("{manga_dir}/{file}") };
                match write_chapter(&s, &net, &m, &ch, p, &folder.join(&rel), o, &spill) {
                    Ok((pages, bytes)) => {
                        (r.rel_path, r.pages, r.bytes) = (rel.clone(), pages, bytes);
                        ix.put(Entry {
                            source: src.clone(),
                            manga_key: m.key.clone(),
                            chapter_key: r.key.clone(),
                            rel_path: rel,
                            title: title.clone(),
                            pages,
                            bytes,
                            ts: 0,
                        });
                        ix.save().map_err(|e| e.to_string())?;
                    }
                    Err(e) => r.error = e,
                }
            }
            if r.error.is_empty() {
                ok += 1;
            }
            results.push(r);
        }
        spill.close();
        t.end();
        if ok == 0 && !results.is_empty() {
            return Err(format!("no chapter downloaded: {}", results[0].error));
        }
        out(&DownloadOut { chapters: results, folder: manga_dir, title })
    }

    /// Saves the detail-screen cover to <data>/cache/cover.jpg; "" if it can't.
    pub fn cached_cover(&self, s: &Source, net: &Net, url: &str) -> String {
        if url.is_empty() {
            return String::new();
        }
        let o = Options { max_w: 600, max_h: 800, dither: false };
        let Some(jpg) = fetch(s, net, url, None).ok().and_then(|r| r.data).and_then(|b| cover_jpeg(&b, &o)) else {
            return String::new();
        };
        let p = self.data.join("cache").join("cover.jpg");
        if kinkoku_store::write_atomic(&p, &jpg).is_err() {
            return String::new();
        }
        p.to_string_lossy().into_owned()
    }
}

fn label(s: &Source, title: &str, tag: bool) -> String {
    if tag { format!("{title} [{}]", s.info.info.name) } else { title.to_string() }
}

/// Every requested chapter is indexed and on disk, and so is the cover: answer from the index
/// without starting the source or touching the network. Go asked the source for the manga
/// first, so a title that changed since the download is reported as it was then.
#[allow(clippy::too_many_arguments)]
fn all_indexed(ix: &Index, s: &Source, src: &str, manga_key: &str, keys: &[String], folder: &Path, flat: bool, tag: bool) -> Option<Out> {
    let mut title: Option<&str> = None;
    let mut rows = Vec::new();
    for k in keys {
        let e = ix.find(src, manga_key, k).filter(|e| exists(&folder.join(&e.rel_path)))?;
        if title.is_some_and(|t| t != e.title) {
            return None;
        }
        title = Some(&e.title);
        rows.push(ChapterResult { key: k.clone(), rel_path: e.rel_path.clone(), pages: e.pages, bytes: e.bytes, skipped: true, error: String::new() });
    }
    let title = title.filter(|t| !t.is_empty())?;
    let manga_dir = if flat { String::new() } else { kinkoku_cbz::sanitize(&label(s, title, tag)) };
    let dir = folder.join(&manga_dir);
    if !flat && !exists(&dir.join("cover.jpg")) {
        return None;
    }
    let prefix = format!("{manga_dir}/");
    if !rows.iter().all(|r| if flat { !r.rel_path.contains('/') } else { r.rel_path.starts_with(&prefix) }) {
        return None;
    }
    remove_stale_temps(&dir);
    out(&DownloadOut { chapters: rows, folder: manga_dir, title: title.to_string() }).ok()
}

fn plan(s: &Source, ix: &Index, src: &str, m: &Manga, key: &str, folder: &Path) -> Plan {
    let mut p = Plan {
        res: ChapterResult { key: key.into(), ..Default::default() },
        ch: None,
        pages: Vec::new(),
        failed: AtomicBool::new(false),
        fetched: AtomicUsize::new(0),
    };
    let Some(ch) = m.chapters.iter().flatten().find(|c| c.key == key) else {
        p.res.error = "chapter not found".into();
        return p;
    };
    if ch.locked {
        p.res.error = "chapter is locked".into();
        return p;
    }
    if let Some(e) = ix.find(src, &m.key, key)
        && exists(&folder.join(&e.rel_path))
    {
        (p.res.rel_path, p.res.pages, p.res.bytes, p.res.skipped) = (e.rel_path.clone(), e.pages, e.bytes, true);
        return p;
    }
    let pages = match s.page_list(m, ch) {
        Ok(ps) if ps.is_empty() => Err("chapter has no pages".to_string()),
        r => r,
    };
    let pages = match pages {
        Ok(ps) => ps,
        Err(e) => {
            p.res.error = e;
            return p;
        }
    };
    for pg in pages {
        let got = match pg.kind {
            PAGE_URL => None,
            // Images built by the source live in its store: take them out up front.
            PAGE_IMAGE => Some(match s.host(|h| h.take(pg.image)) {
                Ok(Some(kinkoku_abi::Obj::Image(i))) => Ok(Got::Image(i)),
                _ => Err("source returned an invalid image".to_string()),
            }),
            PAGE_TEXT => Some(Err("text pages (novels) are not supported".into())),
            PAGE_ZIP => Some(Err("zip pages are not supported".into())),
            _ => Some(Err("source returned an invalid image".into())),
        };
        if matches!(got, Some(Err(_))) {
            p.failed.store(true, Relaxed);
        }
        p.pages.push(PageIn { url: pg.url, ctx: pg.context, got: Mutex::new(got) });
    }
    p.ch = Some(ch.clone());
    p
}

/// The source's request for url, sent with up to three attempts (2 s, then 4 s apart).
fn fetch(s: &Source, net: &Net, url: &str, ctx: Option<&[(String, String)]>) -> Res<Request> {
    let mut last = String::new();
    for attempt in 0..3u64 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(attempt * 2));
        }
        let mut req = s.image_request(url, ctx)?;
        net.send(&mut req);
        if let Some(e) = req.err.take() {
            last = e;
            continue;
        }
        if req.status >= 400 {
            last = format!("HTTP {}", req.status);
            continue;
        }
        return Ok(req);
    }
    Err(last)
}

/// Writes the chapter's CBZ: pages are processed conc at a time and written in order. With
/// --one-pass, pages not fetched yet are fetched here by the worker that converts them.
#[allow(clippy::too_many_arguments)]
fn write_chapter(s: &Source, net: &Net, m: &Manga, ch: &Chapter, p: &mut Plan, path: &Path, o: Opts, spill: &Spill) -> Res<(i64, i64)> {
    let n = p.pages.len();
    if p.failed.load(Relaxed) {
        // Report what Go would have: the first page that failed.
        for (i, pg) in p.pages.iter_mut().enumerate() {
            if let Some(Err(e)) = pg.got.get_mut().unwrap().take() {
                return Err(format!("page {}: {e}", i + 1));
            }
        }
    }
    let mut w = kinkoku_cbz::Writer::create(path).map_err(|e| io_err("open", &kinkoku_cbz::tmp_path(path), &e))?;
    cancel::track(w.tmp());
    let done = (|| {
        for start in (0..n).step_by(o.conc) {
            let window = &mut p.pages[start..(start + o.conc).min(n)];
            let out: Vec<Res<(Vec<u8>, &str)>> = std::thread::scope(|sc| {
                let hs: Vec<_> = window
                    .iter_mut()
                    .map(|pg| {
                        let got = pg.got.get_mut().unwrap().take();
                        let (url, ctx) = (pg.url.as_str(), pg.ctx.as_deref());
                        sc.spawn(move || match got {
                            Some(Ok(g)) => cpu_page(s, g, ctx, o, spill),
                            Some(Err(e)) => Err(e),
                            None if o.one_pass => fetch(s, net, url, ctx).and_then(|mut r| {
                                let data = r.data.take().unwrap_or_default();
                                cpu_page(s, Got::Fetched(Box::new(r), spill.put(data)?), ctx, o, spill)
                            }),
                            None => Err("cancelled".into()),
                        })
                    })
                    .collect();
                hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("page processing panicked".into()))).collect()
            });
            for (k, page) in out.into_iter().enumerate() {
                let i = start + k;
                let (data, ext) = page.map_err(|e| format!("page {}: {e}", i + 1))?;
                w.add_page(&format!("{:03}.{ext}", i + 1), &data).map_err(|e| format!("page {}: {e}", i + 1))?;
                if o.one_pass {
                    progress(json!({"ch": ch.key, "n": n, "p": i + 1}));
                } else {
                    progress(json!({"ch": ch.key, "n": n, "net": "done", "p": i + 1}));
                }
            }
        }
        Ok(())
    })();
    let tmp = w.tmp().to_path_buf();
    if let Err(e) = done {
        w.abort();
        cancel::untrack(&tmp);
        return Err(e);
    }
    let pages = w.pages() as i64;
    let web = if ch.url.is_empty() { m.url.clone() } else { ch.url.clone() };
    let size = w.close(ComicInfo { series: m.title.clone(), number: kinkoku_cbz::format_number(ch.number), title: ch.title.clone(), web, page_count: 0 });
    cancel::untrack(&tmp);
    Ok((pages, size.map_err(|e| e.to_string())? as i64))
}

fn cpu_page(s: &Source, g: Got, ctx: Option<&[(String, String)]>, o: Opts, spill: &Spill) -> Res<(Vec<u8>, &'static str)> {
    match g {
        Got::Image(img) => Ok(finish(Some(&img), Vec::new(), o)),
        Got::Fetched(req, blob) => {
            let data = spill.take(blob)?;
            if !s.has("process_page_image") {
                return Ok(finish(None, data, o));
            }
            Ok(match s.process_page(&req, data, ctx)? {
                PageImage::Image(img) => finish(Some(&img), Vec::new(), o),
                PageImage::Bytes(b) => finish(None, b, o),
            })
        }
    }
}

/// Encodes a page: e-ink PNG when enabled, otherwise the original bytes (or a PNG for images
/// the source drew itself).
fn finish(img: Option<&Img>, raw: Vec<u8>, o: Opts) -> (Vec<u8>, &'static str) {
    match img {
        Some(img) if o.eink => return (kinkoku_eink::encode(&kinkoku_eink::process(img.to_gray(), &o.img)), "png"),
        Some(img) => return (kinkoku_abi::image::encode_png(img), "png"),
        None if o.eink => {
            if let Some(out) = kinkoku_eink::optimize(&raw, &o.img) {
                return (out, "png");
            }
        }
        None => {}
    }
    let ext = ext_of(&raw);
    (raw, ext)
}

/// http.DetectContentType, for the image types it knows.
fn ext_of(b: &[u8]) -> &'static str {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        "gif"
    } else if b.len() >= 14 && b.starts_with(b"RIFF") && &b[8..14] == b"WEBPVP" {
        "webp"
    } else {
        "jpg"
    }
}

/// A cover no larger than the box, as a q85 JPEG.
fn cover_jpeg(b: &[u8], o: &Options) -> Option<Vec<u8>> {
    let p = kinkoku_eink::process(kinkoku_eink::decode::gray(b).ok()?, o);
    let pix: Vec<u8> = p.pix.iter().map(|&i| i * 17).collect();
    kinkoku_eink::jpeg::encode_gray(&pix, p.w, p.h, 85)
}

/// name, suffixed with a key hash if another chapter (e.g. a different scanlation of the same
/// number) already uses it.
fn unique_name(ix: &Index, src: &str, manga_key: &str, dir: &str, name: &str, chapter_key: &str) -> String {
    let rel = if dir.is_empty() { format!("{name}.cbz") } else { format!("{dir}/{name}.cbz") };
    let taken = ix.entries.iter().any(|e| e.rel_path == rel && !(e.source == src && e.manga_key == manga_key && e.chapter_key == chapter_key));
    if !taken {
        return name.to_string();
    }
    let sum = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, chapter_key.as_bytes());
    let hex: String = sum.as_ref()[..3].iter().map(|b| format!("{b:02x}")).collect();
    format!("{name} [{hex}]")
}

fn exists(p: &Path) -> bool {
    std::fs::metadata(p).is_ok()
}

fn remove_stale_temps(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().ends_with(".cbz.tmp") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A progress line on stderr. KOReader cancels by closing our pipes, so a failed write cancels.
fn progress(v: Value) {
    let line = kinkoku_store::json::to_line(&v, true).unwrap_or_default();
    if std::io::stderr().lock().write_all(&line).is_err() {
        cancel::now();
    }
}

enum Blob {
    Mem(Vec<u8>),
    Disk(u64, usize),
}

/// Holds fetched pages between the phases: in memory up to MEM_BUDGET, then in a scratch file.
struct Spill {
    left: AtomicIsize,
    path: PathBuf,
    file: Mutex<Option<(File, u64)>>,
}

impl Spill {
    fn new(data: &Path) -> Spill {
        Spill { left: AtomicIsize::new(MEM_BUDGET), path: data.join("cache").join(format!("pages-{}.tmp", std::process::id())), file: Mutex::new(None) }
    }

    fn put(&self, b: Vec<u8>) -> Res<Blob> {
        let n = b.len() as isize;
        if self.left.fetch_sub(n, Relaxed) >= n {
            return Ok(Blob::Mem(b));
        }
        let mut f = self.file.lock().unwrap();
        if f.is_none() {
            let _ = std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")));
            let file = File::options().read(true).write(true).create(true).truncate(true).open(&self.path).map_err(|e| io_err("open", &self.path, &e))?;
            cancel::track(&self.path);
            *f = Some((file, 0));
        }
        let (file, end) = f.as_mut().unwrap();
        file.write_all_at(&b, *end).map_err(|e| e.to_string())?;
        let at = *end;
        *end += b.len() as u64;
        Ok(Blob::Disk(at, b.len()))
    }

    fn take(&self, b: Blob) -> Res<Vec<u8>> {
        match b {
            Blob::Mem(v) => Ok(v),
            Blob::Disk(at, n) => {
                let f = self.file.lock().unwrap();
                let mut v = vec![0; n];
                f.as_ref().ok_or("scratch file is gone")?.0.read_exact_at(&mut v, at).map_err(|e| e.to_string())?;
                Ok(v)
            }
        }
    }

    fn close(&self) {
        if self.file.lock().unwrap().take().is_some() {
            let _ = std::fs::remove_file(&self.path);
            cancel::untrack(&self.path);
        }
    }
}

/// SIGINT/SIGTERM/SIGHUP (KOReader's cancel) or a closed stderr: remove the partial files,
/// report "cancelled" and exit. Chapters already written stay in the index.
mod cancel {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static TEMPS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    /// Must run before any other thread starts, so they all inherit the blocked signals.
    pub fn install() {
        // SAFETY: plain signal-mask calls on a local set; sigwait runs on its own thread.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::sigaddset(&mut set, s);
            }
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            let set = set;
            std::thread::spawn(move || {
                let mut sig = 0;
                libc::sigwait(&set, &mut sig);
                now();
            });
        }
    }

    pub fn track(p: &Path) {
        TEMPS.lock().unwrap_or_else(|e| e.into_inner()).push(p.to_path_buf());
    }

    pub fn untrack(p: &Path) {
        TEMPS.lock().unwrap_or_else(|e| e.into_inner()).retain(|t| t != p);
    }

    pub fn now() -> ! {
        for p in TEMPS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ = std::fs::remove_file(p);
        }
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"{\"error\":\"cancelled\"}\n");
        let _ = out.flush();
        std::process::exit(1)
    }
}

/// Go's filepath.Clean on Unix.
pub fn clean(p: &str) -> String {
    let rooted = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." if out.last().is_some_and(|l| *l != "..") => {
                out.pop();
            }
            ".." if rooted => {}
            c => out.push(c),
        }
    }
    let s = out.join("/");
    match (rooted, s.is_empty()) {
        (true, _) => format!("/{s}"),
        (false, true) => ".".into(),
        _ => s,
    }
}

/// filepath.Dir
fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => clean(&p[..=i]),
        None => ".".into(),
    }
}

/// Rejects index paths that would escape the download folder.
fn safe_rel(rel: &str) -> Res<()> {
    if rel.is_empty() || rel.starts_with('/') || clean(rel).starts_with("..") {
        return Err(format!("invalid path {}", quote(rel)));
    }
    Ok(())
}

fn join(a: &str, b: &str) -> String {
    clean(&format!("{a}/{b}"))
}

impl App {
    pub fn index(&self, sub: &str, a: &Args) -> Res<Out> {
        let mut ix = Index::load(&self.data).map_err(|e| e.to_string())?;
        match sub {
            "list" => out(&ix.entries),
            "rm" => {
                a.need(2, "index rm <relPath> [--out <folder>]")?;
                let rel = &a.pos[1];
                safe_rel(rel)?;
                if !ix.remove(rel) {
                    return Err(format!("{} is not in the index", quote(rel)));
                }
                let folder = a.flag("out");
                if !folder.is_empty() {
                    let p = join(folder, rel);
                    match std::fs::remove_file(&p) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err("remove", Path::new(&p), &e)),
                        _ => {}
                    }
                    let dir = dir_of(&p);
                    if dir != clean(folder) {
                        remove_if_only_cover(Path::new(&dir));
                    }
                }
                ix.save().map_err(|e| e.to_string())?;
                out(&json!({ "removed": rel }))
            }
            "move" => {
                a.need(3, "index move <fromFolder> <toFolder>")?;
                move_all(&ix, &a.pos[1], &a.pos[2])
            }
            _ => Err("usage: index list | index rm <relPath> [--out <folder>] | index move <from> <to>".into()),
        }
    }
}

/// Deletes a manga folder once its last chapter is gone.
fn remove_if_only_cover(dir: &Path) {
    let any_cbz = std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".cbz"));
    if !any_cbz {
        let _ = std::fs::remove_file(dir.join("cover.jpg"));
        let _ = std::fs::remove_dir(dir); // only succeeds if empty
    }
}

#[derive(Serialize)]
struct MoveFailure {
    #[serde(rename = "relPath")]
    rel_path: String,
    error: String,
}

/// Moves every indexed chapter (and each manga's cover) from one folder to another: copy,
/// verify the size, then delete the original.
fn move_all(ix: &Index, from: &str, to: &str) -> Res<Out> {
    if clean(from) == clean(to) {
        return Err("source and destination are the same folder".into());
    }
    let mut moved = 0;
    let mut failed = Vec::new();
    let mut dirs = BTreeSet::new();
    for e in &ix.entries {
        if let Err(err) = safe_rel(&e.rel_path) {
            failed.push(MoveFailure { rel_path: e.rel_path.clone(), error: err });
            continue;
        }
        let dir = dir_of(&e.rel_path);
        if dir != "." && dirs.insert(dir.clone()) {
            let _ = move_file(&join(&join(from, &dir), "cover.jpg"), &join(&join(to, &dir), "cover.jpg")); // optional
        }
        if let Err(err) = move_file(&join(from, &e.rel_path), &join(to, &e.rel_path)) {
            failed.push(MoveFailure { rel_path: e.rel_path.clone(), error: err });
            continue;
        }
        moved += 1;
    }
    for dir in dirs {
        remove_if_only_cover(Path::new(&join(from, &dir)));
    }
    #[derive(Serialize)]
    struct MoveOut {
        failed: Vec<MoveFailure>,
        moved: usize,
    }
    out(&MoveOut { failed, moved })
}

pub fn move_file(src: &str, dst: &str) -> Res<()> {
    let (srcp, dstp) = (Path::new(src), Path::new(dst));
    let size = match std::fs::metadata(srcp) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // moved by an earlier, interrupted run
            return if exists(dstp) { Ok(()) } else { Err("file is missing".into()) };
        }
        Err(e) => return Err(io_err("stat", srcp, &e)),
    };
    let parent = Path::new(&dir_of(dst)).to_path_buf();
    std::fs::create_dir_all(&parent).map_err(|e| io_err("mkdir", &parent, &e))?;
    let tmp = PathBuf::from(format!("{dst}.tmp"));
    let res = (|| {
        let mut input = File::open(srcp).map_err(|e| io_err("open", srcp, &e))?;
        let mut out = File::create(&tmp).map_err(|e| io_err("open", &tmp, &e))?;
        let n = std::io::copy(&mut input, &mut out).map_err(|e| e.to_string())?;
        out.sync_all().map_err(|e| e.to_string())?;
        drop(out);
        if n != size {
            return Err(format!("size mismatch: copied {n} of {size} bytes"));
        }
        std::fs::rename(&tmp, dstp).map_err(|e| format!("rename {} {dst}: {}", tmp.display(), io_err("", dstp, &e).rsplit(": ").next().unwrap_or("")))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return res;
    }
    if std::fs::metadata(dstp).map(|m| m.len()).ok() != Some(size) {
        return Err("copy verification failed".into());
    }
    std::fs::remove_file(srcp).map_err(|e| io_err("remove", srcp, &e))
}
