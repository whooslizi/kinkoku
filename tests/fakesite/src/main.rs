//! Offline stand-in for every site kinkoku talks to, so scripts/compare.sh and scripts/bench.sh
//! run the Go and Rust binaries against identical, deterministic responses.
//!
//!   fakesite gen <dir>                      CA + server certificate for the fake hosts
//!   fakesite serve <dir> <source.aix>       HTTPS :443, HTTP :80 (stats) and :8191 (FlareSolverr)
//!   fakesite time <out.json> -- <cmd...>    wall, user, sys and peak RSS of one command
//!   fakesite cbzcmp <a.cbz> <b.cbz>         same entries, ComicInfo and pages (gray levels ±1)
//!   fakesite imgcmp <a> <b>                 decoded images close enough (re-encoded JPEG covers)

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

const HOSTS: &[&str] = &["tcbonepiecechapters.com", "cdn.test", "repo.test", "api.github.com", "cf.test", "flare.test"];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("gen") => gen_certs(&args[2]),
        Some("serve") => serve(&args[2], &args[3]),
        Some("time") => time(&args[2], &args[4..]),
        Some("cbzcmp") => std::process::exit(cbzcmp(&args[2], &args[3])),
        Some("imgcmp") => std::process::exit(imgcmp(&args[2], &args[3])),
        _ => {
            eprintln!("usage: fakesite gen|serve|time|cbzcmp|imgcmp ...");
            std::process::exit(2)
        }
    }
}

fn gen_certs(dir: &str) {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    std::fs::create_dir_all(dir).unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(HOSTS.iter().map(|h| h.to_string()).collect::<Vec<_>>()).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca, &ca_key);
    let cert = leaf.signed_by(&key, &issuer).unwrap();
    std::fs::write(format!("{dir}/ca.pem"), ca_cert.pem()).unwrap();
    std::fs::write(format!("{dir}/cert.pem"), cert.pem() + &ca_cert.pem()).unwrap();
    std::fs::write(format!("{dir}/key.pem"), key.serialize_pem()).unwrap();
}

// ---- deterministic fixture images ----

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n.max(1)
    }
}

/// A manga-like RGB page: panels, screentone gradients, ink blobs, speech bubbles, light noise.
fn page_rgb(w: u32, h: u32, seed: u64, color: bool) -> Vec<u8> {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut px = vec![255u8; (w * h * 3) as usize];
    let (cols, rows) = (2, (h / (w / 2)).clamp(2, 8));
    let (pw, ph) = (w / cols, h / rows);
    let tint = [r.below(60) as i32, r.below(60) as i32, r.below(60) as i32];
    for py in 0..rows {
        for pxn in 0..cols {
            let (x0, y0) = (pxn * pw, py * ph);
            let tone = 120 + r.below(120);
            let mut blobs = Vec::new();
            for _ in 0..6 {
                blobs.push((x0 + r.below(pw), y0 + r.below(ph), 10 + r.below(pw / 6), r.below(2) == 0));
            }
            for y in y0..(y0 + ph).min(h) {
                for x in x0..(x0 + pw).min(w) {
                    let border = x - x0 < 8 || y - y0 < 8 || x0 + pw - x <= 8 || y0 + ph - y <= 8;
                    let mut v = if border {
                        0
                    } else {
                        let g = tone as i32 - ((y - y0) * 90 / ph) as i32;
                        if (x + y) % 6 < 2 { g - 40 } else { g }
                    };
                    for &(bx, by, br, ink) in &blobs {
                        let (dx, dy) = (x as i32 - bx as i32, y as i32 - by as i32);
                        if dx * dx + dy * dy < (br * br) as i32 {
                            v = if ink {
                                20
                            } else if (dy / 6) % 3 == 0 && dx.abs() < br as i32 * 2 / 3 {
                                30
                            } else {
                                250
                            };
                        }
                    }
                    v += (r.below(17) as i32) - 8;
                    let i = ((y * w + x) * 3) as usize;
                    for c in 0..3 {
                        let t = if color { tint[c] } else { 0 };
                        px[i + c] = (v - t).clamp(0, 255) as u8;
                    }
                }
            }
        }
    }
    px
}

fn jpeg(w: u32, h: u32, rgb: &[u8], gray: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, 90);
    if gray {
        let g: Vec<u8> = rgb.chunks(3).map(|p| p[1]).collect();
        e.encode(&g, w as u16, h as u16, jpeg_encoder::ColorType::Luma).unwrap();
    } else {
        e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
        e.encode(rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    }
    out
}

fn png_bytes(w: u32, h: u32, color: png::ColorType, data: &[u8], palette: Option<(Vec<u8>, Vec<u8>)>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    if let Some((p, t)) = palette {
        e.set_palette(p);
        e.set_trns(t);
    }
    e.write_header().unwrap().write_image_data(data).unwrap();
    out
}

fn fixtures() -> &'static HashMap<String, (&'static str, Vec<u8>)> {
    static F: OnceLock<HashMap<String, (&'static str, Vec<u8>)>> = OnceLock::new();
    F.get_or_init(|| {
        let mut m = HashMap::new();
        let (w, h) = (800, 1200);
        let rgb = page_rgb(w, h, 1, true);
        m.insert("/p/1.jpg".into(), ("image/jpeg", jpeg(w, h, &rgb, false)));
        m.insert("/p/2.jpg".into(), ("image/jpeg", jpeg(w, h, &page_rgb(w, h, 2, false), true)));
        let src = page_rgb(w, h, 3, true);
        let idx: Vec<u8> = src.chunks(3).map(|p| p[0] / 16).collect();
        let pal: Vec<u8> = (0..16u8).flat_map(|i| [i * 17, i * 15, 255 - i * 13]).collect();
        let mut trns = vec![255u8; 16];
        trns[15] = 0;
        m.insert("/p/3.png".into(), ("image/png", png_bytes(w, h, png::ColorType::Indexed, &idx, Some((pal.clone(), trns)))));
        let src = page_rgb(w, h, 4, true);
        let rgba: Vec<u8> = src.chunks(3).enumerate().flat_map(|(i, p)| [p[0], p[1], p[2], if i % 7 == 0 { 128 } else { 255 }]).collect();
        m.insert("/p/4.png".into(), ("image/png", png_bytes(w, h, png::ColorType::Rgba, &rgba, None)));
        let src = page_rgb(w, h, 5, false);
        let mut g = Vec::new();
        {
            let mut e = gif::Encoder::new(&mut g, w as u16, h as u16, &pal).unwrap();
            let mut f = gif::Frame::default();
            (f.width, f.height) = (w as u16, h as u16);
            f.buffer = std::borrow::Cow::Owned(src.chunks(3).map(|p| p[0] / 16).collect());
            f.transparent = Some(15);
            e.write_frame(&f).unwrap();
        }
        m.insert("/p/5.gif".into(), ("image/gif", g));
        let src = page_rgb(w, h, 6, true);
        let rgba: Vec<u8> = src.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        let mut wp = Vec::new();
        image_webp::WebPEncoder::new(&mut wp).encode(&rgba, w, h, image_webp::ColorType::Rgba8).unwrap();
        m.insert("/p/6.webp".into(), ("image/webp", wp));
        m.insert("/p/7.jpg".into(), ("image/jpeg", jpeg(1200, 5000, &page_rgb(1200, 5000, 7, true), false)));
        for i in 1..=14 {
            m.insert(format!("/bench/{i}.jpg"), ("image/jpeg", jpeg(1600, 2400, &page_rgb(1600, 2400, 100 + i, i % 3 == 0), false)));
        }
        m.insert("/cf/1.jpg".into(), ("image/jpeg", jpeg(w, h, &page_rgb(w, h, 8, true), false)));
        let cover = page_rgb(600, 900, 9, true);
        m.insert("/cover.png".into(), ("image/png", png_bytes(600, 900, png::ColorType::Rgb, &cover, None)));
        m
    })
}

// ---- pages ----

fn card(href: &str, title: &str, img: &str) -> String {
    format!(
        r#"<div class="bg-card border border-border rounded p-3 mb-3">
		<img class="w-24 h-24 object-cover rounded-lg" src="{img}">
		<a class="mb-3 text-white text-lg font-bold" href="{href}">{title}</a></div>"#
    )
}

fn chapter_link(href: &str, title: &str, sub: &str) -> String {
    format!(
        r#"<a class="bg-card border border-border rounded p-3 mb-3" href="{href}">
		<div class="text-lg font-bold">{title}</div><div class="text-gray-500">{sub}</div></a>"#
    )
}

fn reader(imgs: &[String]) -> String {
    let pics: String = imgs.iter().map(|s| format!("<picture><img src=\"{s}\"></picture>")).collect();
    format!("<html><body><div class=\"flex flex-col items-center justify-center\">{pics}</div></body></html>")
}

fn site(path: &str) -> Option<String> {
    Some(match path {
        "/projects" => format!(
            "<html><body>{}{}</body></html>",
            card("/mangas/5/one-piece", "One Piece &amp; Friends", "https://cdn.test/cover.png"),
            card("/mangas/6/jujutsu", "Jujutsu Kaisen", "https://cdn.test/cover.png")
        ),
        "/mangas/5/one-piece" => format!(
            r#"<html><body><div class="order-1 bg-card border border-border rounded py-3">
		<div class="flex items-center justify-center"><img src="https://cdn.test/cover.png"></div>
		<h1 class="my-3 font-bold text-3xl">One Piece &amp; Friends</h1><p class="leading-6 my-3">Pirates   &lt;3
		 and <b>more</b>.</p></div>{}{}{}</body></html>"#,
            chapter_link("/chapters/3/op-3", "One Piece Chapter 1102", "Behind &quot;Cloudflare&quot;"),
            chapter_link("/chapters/2/op-2", "One Piece Chapter 1101.5", "Fourteen pages"),
            chapter_link("/chapters/1/op-1", "One Piece Chapter 1100", "Every format: what?")
        ),
        "/chapters/1/op-1" => reader(&[
            "https://cdn.test/r/1".into(),
            "https://cdn.test/p/2.jpg".into(),
            "https://cdn.test/p/3.png".into(),
            "https://cdn.test/p/4.png".into(),
            "https://cdn.test/p/5.gif".into(),
            "https://cdn.test/p/6.webp".into(),
            "https://cdn.test/p/7.jpg".into(),
        ]),
        "/chapters/2/op-2" => reader(&(1..=14).map(|i| format!("https://cdn.test/bench/{i}.jpg")).collect::<Vec<_>>()),
        "/chapters/3/op-3" => reader(&["https://cf.test/cf/1.jpg".into()]),
        _ => return None,
    })
}

// ---- server ----

#[derive(Default)]
struct Stats {
    requests: AtomicU64,
    connections: AtomicU64,
    bytes: AtomicU64,
    first: AtomicU64,
    last: AtomicU64,
}

static STATS: OnceLock<Stats> = OnceLock::new();
static BUMPED: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();

fn now_us() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_req(r: &mut impl BufRead) -> Option<Req> {
    let mut line = String::new();
    if r.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut it = line.split_whitespace();
    let (method, path) = (it.next()?.to_string(), it.next()?.to_string());
    let mut headers = HashMap::new();
    loop {
        let mut l = String::new();
        r.read_line(&mut l).ok()?;
        let l = l.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let n: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; n];
    r.read_exact(&mut body).ok()?;
    Some(Req { method, path, headers, body })
}

struct Resp {
    status: u16,
    ctype: &'static str,
    body: Vec<u8>,
    extra: Vec<(String, String)>,
}

fn resp(status: u16, ctype: &'static str, body: impl Into<Vec<u8>>) -> Resp {
    Resp { status, ctype, body: body.into(), extra: Vec::new() }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    out.extend(kinkoku_cbz::zip::deflate(data));
    out.extend(kinkoku_cbz::zip::crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

fn aix_list(aix_version: u32) -> String {
    serde_json::json!({
        "name": "Fake <Test> & Co",
        "sources": [
            {"id": "en.tcbscans", "name": "TCB Scans", "version": aix_version, "iconURL": "icon.png", "downloadURL": "tcb.aix",
             "languages": ["en"], "contentRating": 0, "baseURL": "https://tcbonepiecechapters.com", "altNames": ["x"]},
            {"id": "en.other", "name": "Another", "version": 1, "downloadURL": "missing.aix", "languages": null, "contentRating": 1}
        ]
    })
    .to_string()
}

fn plugin_zip(arch: &str) -> Vec<u8> {
    let mut z = kinkoku_cbz::zip::ZipWriter::new(Vec::new());
    z.add_with_mode("kinkoku.koplugin/main.lua", b"-- new plugin\n", true, 0o100644).unwrap();
    z.add_with_mode(&format!("kinkoku.koplugin/bin/{arch}/kinkoku"), b"#!/bin/sh\necho new\n", true, 0o100755).unwrap();
    z.add_with_mode("kinkoku.koplugin/../evil", b"x", false, 0o100644).unwrap();
    z.finish().unwrap()
}

fn route(host: &str, q: &Req, aix: &[u8]) -> Resp {
    let path = q.path.split('?').next().unwrap_or("");
    match host {
        "tcbonepiecechapters.com" => match site(path) {
            Some(html) => {
                let mut r = resp(200, "text/html; charset=utf-8", html);
                if path == "/projects" {
                    r.extra.push(("Set-Cookie".into(), "session=abc; Path=/".into()));
                }
                r
            }
            None => resp(404, "text/plain", "not found"),
        },
        "cdn.test" if path == "/r/1" => {
            let mut r = resp(302, "text/plain", "");
            r.extra.push(("Location".into(), "/p/1.jpg".into()));
            r
        }
        "cdn.test" => match fixtures().get(path) {
            Some((ct, b)) => resp(200, ct, b.clone()),
            None => resp(404, "text/plain", "not found"),
        },
        "cf.test" => {
            let ok = q.headers.get("cookie").is_some_and(|c| c.contains("cf_clearance=ok")) && q.headers.get("user-agent").is_some_and(|u| u == "FlareUA/1.0");
            if !ok {
                let mut r = resp(403, "text/html", "<html>Just a moment...</html>");
                r.extra.push(("Server".into(), "cloudflare".into()));
                return r;
            }
            match fixtures().get(path) {
                Some((ct, b)) => resp(200, ct, b.clone()),
                None => resp(404, "text/plain", "not found"),
            }
        }
        "flare.test" if path == "/v1" => {
            let body = serde_json::json!({"status": "ok", "message": "", "solution": {"userAgent": "FlareUA/1.0", "cookies": [
                {"name": "cf_clearance", "value": "ok", "domain": ".cf.test", "path": "/", "expires": 4102444800.0, "secure": true}]}});
            let _ = &q.body;
            resp(200, "application/json", body.to_string())
        }
        "repo.test" => match path {
            "/index.min.json" => resp(200, "application/json", aix_list(if BUMPED.load(Relaxed) { 7 } else { 6 })),
            "/tcb.aix" => resp(200, "application/octet-stream", aix.to_vec()),
            p if p.starts_with("/kinkoku-") && p.ends_with(".koplugin.zip") => {
                let arch = &p["/kinkoku-".len()..p.len() - ".koplugin.zip".len()];
                resp(200, "application/zip", plugin_zip(arch))
            }
            _ => resp(404, "text/plain", "404 page not found"),
        },
        "api.github.com" if path == "/repos/whooslizi/kinkoku/releases/latest" => {
            let assets: Vec<_> = ["armv6", "armv7", "arm64", "x64"]
                .iter()
                .map(|a| serde_json::json!({"name": format!("kinkoku-{a}.koplugin.zip"), "browser_download_url": format!("https://repo.test/kinkoku-{a}.koplugin.zip")}))
                .collect();
            resp(200, "application/json", serde_json::json!({"tag_name": "v9.9.9", "assets": assets}).to_string())
        }
        _ => resp(404, "text/plain", "not found"),
    }
}

fn handle<S: Read + Write>(s: S, aix: &[u8], counted: bool) {
    let st = STATS.get_or_init(Stats::default);
    let mut r = BufReader::new(s);
    while let Some(q) = read_req(&mut r) {
        let host = q.headers.get("host").map(|h| h.split(':').next().unwrap_or("").to_string()).unwrap_or_default();
        if q.path == "/__stats" {
            let body = serde_json::json!({
                "requests": st.requests.swap(0, Relaxed), "connections": st.connections.swap(0, Relaxed),
                "bytes": st.bytes.swap(0, Relaxed),
                "network_ms": (st.last.swap(0, Relaxed).saturating_sub(st.first.swap(0, Relaxed))) as f64 / 1000.0,
            });
            let _ = write_resp(r.get_mut(), &q, resp(200, "application/json", body.to_string()));
            continue;
        }
        if q.path == "/__bump" {
            BUMPED.store(true, Relaxed);
            let _ = write_resp(r.get_mut(), &q, resp(200, "text/plain", "ok"));
            continue;
        }
        if counted {
            st.requests.fetch_add(1, Relaxed);
            let _ = st.first.compare_exchange(0, now_us(), Relaxed, Relaxed);
        }
        let mut p = route(&host, &q, aix);
        let gz = p.ctype.starts_with("text/html") && q.headers.get("accept-encoding").is_some_and(|a| a.contains("gzip"));
        if gz {
            p.body = gzip(&p.body);
            p.extra.push(("Content-Encoding".into(), "gzip".into()));
        }
        let Ok(n) = write_resp(r.get_mut(), &q, p) else { return };
        if counted {
            st.bytes.fetch_add(n, Relaxed);
            st.last.store(now_us(), Relaxed);
        }
        if q.headers.get("connection").is_some_and(|c| c.eq_ignore_ascii_case("close")) {
            return;
        }
    }
}

fn write_resp(w: &mut impl Write, q: &Req, p: Resp) -> std::io::Result<u64> {
    let mut head = format!("HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Test: yes\r\n", p.status, p.ctype, p.body.len());
    for (k, v) in &p.extra {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    w.write_all(head.as_bytes())?;
    if q.method != "HEAD" {
        w.write_all(&p.body)?;
    }
    w.flush()?;
    Ok((head.len() + p.body.len()) as u64)
}

#[allow(deprecated)] // ring lacks post-quantum key exchange; irrelevant for a local test server
fn serve(dir: &str, aix_path: &str) {
    START.get_or_init(Instant::now);
    fixtures();
    let aix: Arc<Vec<u8>> = Arc::new(std::fs::read(aix_path).unwrap());
    let certs = rustls_pemfile(&std::fs::read(format!("{dir}/cert.pem")).unwrap());
    let key = rustls::pki_types::PrivateKeyDer::try_from(pem_body(&std::fs::read_to_string(format!("{dir}/key.pem")).unwrap())).unwrap();
    let cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    for (port, counted) in [(80u16, false), (8191, true)] {
        let aix = aix.clone();
        let l = TcpListener::bind(("0.0.0.0", port)).unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                if counted {
                    STATS.get_or_init(Stats::default).connections.fetch_add(1, Relaxed);
                }
                let aix = aix.clone();
                std::thread::spawn(move || handle(s, &aix, counted));
            }
        });
    }
    let l = TcpListener::bind(("0.0.0.0", 443)).unwrap();
    println!("ready");
    std::io::stdout().flush().unwrap();
    for s in l.incoming().flatten() {
        STATS.get_or_init(Stats::default).connections.fetch_add(1, Relaxed);
        let (cfg, aix) = (cfg.clone(), aix.clone());
        std::thread::spawn(move || {
            let Ok(conn) = rustls::ServerConnection::new(cfg) else { return };
            handle(rustls::StreamOwned::new(conn, s), &aix, true);
        });
    }
}

fn pem_body(pem: &str) -> Vec<u8> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    b64_decode(&b64)
}

fn rustls_pemfile(pem: &[u8]) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    let s = String::from_utf8_lossy(pem);
    s.split("-----END CERTIFICATE-----").filter(|c| c.contains("BEGIN CERTIFICATE")).map(|c| rustls::pki_types::CertificateDer::from(pem_body(c))).collect()
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let b: Vec<u8> = s.bytes().filter(|&c| c != b'=' && !c.is_ascii_whitespace()).map(val).collect();
    b.chunks(4)
        .flat_map(|c| {
            let n = c.iter().enumerate().fold(0u32, |a, (i, &v)| a | (v as u32) << (18 - 6 * i));
            let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
            bytes[..c.len() - 1].to_vec()
        })
        .collect()
}

// ---- measurement ----

fn time(out: &str, cmd: &[String]) {
    let start = Instant::now();
    let child = std::process::Command::new(&cmd[0]).args(&cmd[1..]).spawn().expect("spawn");
    let mut status = 0;
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::wait4(child.id() as i32, &mut status, 0, &mut ru) };
    let wall = start.elapsed().as_secs_f64() * 1000.0;
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
    let j = serde_json::json!({"wall_ms": wall, "user_ms": ms(ru.ru_utime), "sys_ms": ms(ru.ru_stime),
        "maxrss_kb": ru.ru_maxrss, "exit": libc::WEXITSTATUS(status)});
    std::fs::write(out, j.to_string()).unwrap();
    std::process::exit(libc::WEXITSTATUS(status));
}

/// Gray value per pixel of a decoded page, for comparing outputs across encoders.
fn gray(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if b.starts_with(b"\x89PNG") {
        let mut d = png::Decoder::new(std::io::Cursor::new(b));
        d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = d.read_info().ok()?;
        let mut buf = vec![0; r.output_buffer_size()?];
        let info = r.next_frame(&mut buf).ok()?;
        let ch = info.color_type.samples();
        let g = buf[..info.buffer_size()]
            .chunks(ch)
            .map(|p| if ch >= 3 { ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8 } else { p[0] })
            .collect();
        return Some((info.width, info.height, g));
    }
    if b.starts_with(&[0xff, 0xd8]) {
        let opts = zune_jpeg::zune_core::options::DecoderOptions::default().jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::Luma);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(b), opts);
        let px = d.decode().ok()?;
        let (w, h) = d.dimensions()?;
        return Some((w as u32, h as u32, px));
    }
    None
}

fn cbzcmp(a: &str, b: &str) -> i32 {
    let (da, db) = (std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    let (za, zb) = (kinkoku_cbz::zip::ZipReader::new(&da).unwrap(), kinkoku_cbz::zip::ZipReader::new(&db).unwrap());
    let names = |z: &kinkoku_cbz::zip::ZipReader| z.files.iter().map(|f| format!("{} m{}", f.name, f.method)).collect::<Vec<_>>();
    if names(&za) != names(&zb) {
        println!("entries differ: {:?} vs {:?}", names(&za), names(&zb));
        return 1;
    }
    let mut bad = 0;
    for (fa, fb) in za.files.iter().zip(&zb.files) {
        let (ca, cb) = (za.read(fa, 1 << 30).unwrap(), zb.read(fb, 1 << 30).unwrap());
        if ca == cb {
            continue;
        }
        bad += compare_images(&fa.name, &ca, &cb, 1);
    }
    bad
}

fn compare_images(name: &str, a: &[u8], b: &[u8], tol: i32) -> i32 {
    let (Some((wa, ha, ga)), Some((wb, hb, gb))) = (gray(a), gray(b)) else {
        println!("{name}: bytes differ and not comparable images");
        return 1;
    };
    if (wa, ha) != (wb, hb) {
        println!("{name}: size {wa}x{ha} vs {wb}x{hb}");
        return 1;
    }
    // 16-level pages: compare levels; anything else: raw gray values.
    let level = |v: u8| if a.starts_with(b"\x89PNG") { (v as i32 + 8) / 17 } else { v as i32 };
    let (mut max, mut diff, mut sum) = (0, 0usize, 0i64);
    for (x, y) in ga.iter().zip(&gb) {
        let d = (level(*x) - level(*y)).abs();
        max = max.max(d);
        sum += d as i64;
        diff += (d != 0) as usize;
    }
    let mean = sum as f64 / ga.len() as f64;
    println!("{name}: {wa}x{ha}, {diff} of {} pixels differ, max {max}, mean {mean:.4}", ga.len());
    (max > tol) as i32
}

fn imgcmp(a: &str, b: &str) -> i32 {
    let (da, db) = (std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    if da == db {
        return 0;
    }
    // Two JPEG encoders: allow small per-pixel drift, as long as the picture is the same.
    compare_images(a, &da, &db, 8)
}
