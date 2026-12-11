//! The real HTTP client: one keep-alive agent per process, a browser User-Agent, the cookie jar,
//! Go's redirect rules, and FlareSolverr for Cloudflare/DDoS-Guard challenges (403/503): solved
//! once per request, then retried with the clearance cookies.

use crate::net::{Client, Headers, Request};
use crate::trace;
use kinkoku_store::cookies::{Cookie, Jar, SetCookie};
use kinkoku_store::json::{self, Value as J};
use kinkoku_store::url::Url;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ureq::unversioned::transport::{Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport};

pub const DEFAULT_UA: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
const CLIENT_TIMEOUT: Duration = Duration::from_secs(90);

/// Counts new connections and the bytes read from them, for KINKOKU_TRACE.
#[derive(Debug)]
struct Counting;

impl Connector<Box<dyn Transport>> for Counting {
    type Out = CountingTransport;
    fn connect(&self, _: &ConnectionDetails, chained: Option<Box<dyn Transport>>) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(chained.map(|t| {
            trace::CONNECTIONS.fetch_add(1, Relaxed);
            CountingTransport(t)
        }))
    }
}

#[derive(Debug)]
struct CountingTransport(Box<dyn Transport>);

impl Transport for CountingTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.0.buffers()
    }
    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.0.transmit_output(amount, timeout)
    }
    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        let before = self.0.buffers().input().len();
        let r = self.0.await_input(timeout);
        let input = self.0.buffers().input();
        trace::BYTES.fetch_add(input.len().saturating_sub(before) as u64, Relaxed);
        // http::Response drops the reason phrase; Go reports it ("404 Not Found").
        if before == 0
            && input.starts_with(b"HTTP/1.")
            && let Some(end) = input.iter().position(|&b| b == b'\n')
        {
            let line = String::from_utf8_lossy(&input[..end]);
            let reason = line.trim_end_matches('\r').splitn(3, ' ').nth(2).unwrap_or("").to_string();
            REASON.with(|r| *r.borrow_mut() = reason);
        }
        r
    }
    fn is_open(&mut self) -> bool {
        self.0.is_open()
    }
    fn is_tls(&self) -> bool {
        self.0.is_tls()
    }
}

thread_local! {
    /// The reason phrase of the last response this thread read.
    static REASON: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

pub fn agent() -> ureq::Agent {
    #[allow(deprecated)] // ring has no post-quantum key exchange; it cross-compiles without cmake
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Like Go, SSL_CERT_FILE replaces the default roots when it's set; tests rely on that. The
    // default is the Mozilla roots built into the binary, where Go read the system's bundle.
    let roots = std::env::var("SSL_CERT_FILE")
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .map(|pem| {
            let certs: Vec<_> = ureq::tls::parse_pem(&pem)
                .filter_map(|i| match i {
                    Ok(ureq::tls::PemItem::Certificate(c)) => Some(c.to_owned()),
                    _ => None,
                })
                .collect();
            ureq::tls::RootCerts::new_with_certs(&certs)
        })
        .unwrap_or(ureq::tls::RootCerts::WebPki);
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .accept("")
        .user_agent("")
        .save_redirect_history(false)
        .max_idle_connections_per_host(4)
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new().chain(Counting), ureq::unversioned::resolver::DefaultResolver::default())
}

pub struct HttpClient {
    agent: ureq::Agent,
    jar: Arc<Jar>,
    flare: String,
    ua_path: PathBuf,
    uas: Mutex<BTreeMap<String, String>>,
}

/// Go's url.Error op: "Get", "Post", ...
fn op(method: &str) -> String {
    let mut c = method.chars();
    c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default()
}

/// The bytes http::Uri accepts: Go sends a raw query as-is, which http::Uri refuses.
fn wire_uri(u: &Url) -> String {
    let mut s = format!("{}://{}", u.scheme, u.host);
    for b in u.request_uri().bytes() {
        if b.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Go's http.ReadSetCookies for one header line; None when the cookie is invalid.
pub fn parse_set_cookie(line: &str) -> Option<SetCookie> {
    let mut parts = line.trim().split(';');
    let (name, value) = parts.next()?.trim().split_once('=')?;
    let name = name.trim();
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b)) {
        return None;
    }
    let mut value = value.trim();
    if value.len() > 1 && value.starts_with('"') && value.ends_with('"') {
        value = &value[1..value.len() - 1];
    }
    if !value.bytes().all(|b| (0x20..0x7f).contains(&b) && !b"\";\\".contains(&b)) {
        return None;
    }
    let mut c = SetCookie { name: name.into(), value: value.into(), ..Default::default() };
    for a in parts {
        let a = a.trim();
        if a.is_empty() {
            continue;
        }
        let (k, v) = a.split_once('=').unwrap_or((a, ""));
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "secure" => c.secure = true,
            "domain" => c.domain = v.to_string(),
            "path" => c.path = v.to_string(),
            "max-age" => {
                let Ok(secs) = v.parse::<i64>() else { continue };
                if secs != 0 && v.starts_with('0') {
                    continue;
                }
                c.max_age = if secs <= 0 { -1 } else { secs };
            }
            "expires" => {
                let t = chrono::DateTime::parse_from_rfc2822(v)
                    .ok()
                    .or_else(|| chrono::DateTime::parse_from_str(&v.replace("GMT", "+0000"), "%a, %d-%b-%Y %H:%M:%S %z").ok());
                if let Some(t) = t {
                    c.expires = t.timestamp();
                }
            }
            _ => {}
        }
    }
    Some(c)
}

struct Resp {
    status: u16,
    reason: String,
    headers: Headers,
    body: Vec<u8>,
}

impl HttpClient {
    pub fn new(data: &std::path::Path, jar: Arc<Jar>) -> HttpClient {
        let ua_path = data.join("flaresolverr.json");
        let mut uas: Option<BTreeMap<String, String>> = None;
        let _ = kinkoku_store::read_json(&ua_path, &mut uas);
        HttpClient {
            agent: agent(),
            jar,
            flare: std::env::var("KINKOKU_FLARESOLVERR").unwrap_or_default().trim_end_matches('/').to_string(),
            ua_path,
            uas: Mutex::new(uas.unwrap_or_default()),
        }
    }

    pub fn jar(&self) -> &Jar {
        &self.jar
    }

    fn round_trip(&self, method: &str, u: &Url, hdr: &Headers, body: Option<&[u8]>, deadline: Instant) -> Result<Resp, String> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("context deadline exceeded".into());
        }
        let mut b = ureq::http::Request::builder().method(ureq::http::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?).uri(wire_uri(u));
        for (k, vs) in &hdr.0 {
            for v in vs {
                b = b.header(k.as_str(), v.as_str());
            }
        }
        trace::REQUESTS.fetch_add(1, Relaxed);
        let req = b.body(body.unwrap_or(&[]).to_vec()).map_err(|e| e.to_string())?;
        let req = self.agent.configure_request(req).timeout_global(Some(left)).build();
        let mut res = self.agent.run(req).map_err(|e| e.to_string())?;
        let mut headers = Headers::default();
        for (k, v) in res.headers() {
            headers.add(k.as_str(), &String::from_utf8_lossy(v.as_bytes()));
        }
        let status = res.status().as_u16();
        let reason = REASON.with(|r| std::mem::take(&mut *r.borrow_mut()));
        let body = res.body_mut().with_config().limit(u64::MAX).read_to_vec().map_err(|e| e.to_string())?;
        Ok(Resp { status, reason, headers, body })
    }

    /// One request as Go's transport did it: User-Agent, then the FlareSolverr retry.
    fn transport(&self, method: &str, u: &Url, mut hdr: Headers, body: Option<&[u8]>, deadline: Instant) -> Result<Resp, String> {
        let host = u.hostname().to_string();
        let ua = self.uas.lock().unwrap().get(&host).cloned();
        match ua {
            Some(ua) if !ua.is_empty() => hdr.set("User-Agent", &ua), // a clearance cookie only works with the UA that earned it
            _ if !hdr.has("User-Agent") => hdr.set("User-Agent", DEFAULT_UA),
            _ => {}
        }
        let resp = self.round_trip(method, u, &hdr, body, deadline)?;
        if self.flare.is_empty() || !is_challenge(&resp) {
            return Ok(resp);
        }
        self.solve(&u.to_string(), &host).map_err(|e| format!("flaresolverr: {e}"))?;
        let ua = self.uas.lock().unwrap().get(&host).cloned().unwrap_or_default();
        hdr.set("User-Agent", &ua);
        hdr.del("Cookie");
        add_cookies(&mut hdr, &self.jar.cookies(u));
        self.round_trip(method, u, &hdr, body, deadline)
    }

    fn solve(&self, u: &str, host: &str) -> Result<(), String> {
        let body = json::to_vec(&serde_json::json!({"cmd": "request.get", "maxTimeout": 60000, "url": u})).map_err(|e| e.to_string())?;
        let mut res = self
            .agent
            .post(format!("{}/v1", self.flare))
            .config()
            .timeout_global(Some(CLIENT_TIMEOUT))
            .build()
            .header("Content-Type", "application/json")
            .header("User-Agent", "Go-http-client/1.1")
            .send(&body[..])
            .map_err(|e| format!("Post {:?}: {e}", format!("{}/v1", self.flare)))?;
        let b = res.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(|e| e.to_string())?;
        let out: J = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
        if out["status"].as_str() != Some("ok") {
            return Err(out["message"].as_str().unwrap_or("").to_string());
        }
        let sol = &out["solution"];
        for c in sol["cookies"].as_array().into_iter().flatten() {
            let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
            self.jar.add(Cookie {
                name: s("name"),
                value: s("value"),
                domain: s("domain"),
                path: s("path"),
                expires: (c["expires"].as_f64().unwrap_or(0.0) as i64).max(0),
                secure: c["secure"].as_bool().unwrap_or(false),
                host_only: false,
            });
        }
        self.jar.save().map_err(|e| e.to_string())?;
        let mut uas = self.uas.lock().unwrap();
        uas.insert(host.to_string(), sol["userAgent"].as_str().unwrap_or("").to_string());
        kinkoku_store::write_json(&self.ua_path, &*uas).map_err(|e| e.to_string())
    }

    /// Go's http.Client.Do: jar cookies on every hop, Set-Cookie recorded, up to 10 redirects.
    fn do_request(&self, r: &Request) -> Result<(Resp, Url), String> {
        let deadline = Instant::now() + r.timeout.map_or(CLIENT_TIMEOUT, |t| t.min(CLIENT_TIMEOUT));
        let opname = op(&r.method);
        let mut u = Url::parse(&r.url).map_err(|e| e.to_string())?;
        let err = |u: &Url, e: String| format!("{opname} {:?}: {e}", u.to_string());
        let (mut method, mut body) = (r.method.clone(), r.body.clone());
        let mut referer: Option<String> = None;
        let mut redirects = 0;
        loop {
            if u.scheme != "http" && u.scheme != "https" {
                return Err(err(&u, format!("unsupported protocol scheme {:?}", u.scheme)));
            }
            if u.host.is_empty() {
                return Err(err(&u, "http: no Host in request URL".into()));
            }
            let mut hdr = r.headers.clone();
            if redirects > 0 {
                let first = Url::parse(&r.url).unwrap_or_default();
                if !same_or_sub_domain(first.hostname(), u.hostname()) {
                    for k in ["Authorization", "Www-Authenticate", "Cookie", "Cookie2"] {
                        hdr.del(k);
                    }
                }
                if let Some(rf) = &referer {
                    hdr.set("Referer", rf);
                }
            }
            add_cookies(&mut hdr, &self.jar.cookies(&u));
            let resp = self.transport(&method, &u, hdr, body.as_deref(), deadline).map_err(|e| err(&u, e))?;
            let set: Vec<SetCookie> =
                resp.headers.0.iter().filter(|(k, _)| k == "Set-Cookie").flat_map(|(_, v)| v.iter().filter_map(|l| parse_set_cookie(l))).collect();
            if !set.is_empty() {
                self.jar.set_cookies(&u, &set);
            }
            let loc = resp.headers.get("Location").unwrap_or("").to_string();
            let redirect = match resp.status {
                301..=303 if !loc.is_empty() => {
                    if method != "GET" && method != "HEAD" {
                        method = "GET".into();
                    }
                    body = None;
                    true
                }
                307 | 308 if !loc.is_empty() => true,
                _ => false,
            };
            if !redirect {
                return Ok((resp, u));
            }
            let next = Url::parse(&loc).map_err(|e| err(&u, format!("failed to parse Location header {loc:?}: {e}")))?;
            let next = u.resolve_reference(&next);
            redirects += 1;
            if redirects > 10 {
                return Err(err(&next, "stopped after 10 redirects".into()));
            }
            referer = (!(u.scheme == "https" && next.scheme == "http")).then(|| {
                let mut ru = u.clone();
                ru.user = None;
                ru.to_string()
            });
            if r.headers.get("Referer").is_some() {
                referer = r.headers.get("Referer").map(str::to_string);
            }
            u = next;
        }
    }
}

fn same_or_sub_domain(parent: &str, sub: &str) -> bool {
    let (p, s) = (parent.to_ascii_lowercase(), sub.to_ascii_lowercase());
    s == p || s.ends_with(&format!(".{p}"))
}

/// http.Request.AddCookie for each jar cookie.
fn add_cookies(hdr: &mut Headers, cs: &[(String, String)]) {
    for (n, v) in cs {
        let v = if v.contains([' ', ',']) { format!("\"{v}\"") } else { v.clone() };
        let pair = format!("{n}={v}");
        match hdr.get("Cookie") {
            Some(old) if !old.is_empty() => {
                let joined = format!("{old}; {pair}");
                hdr.set("Cookie", &joined)
            }
            _ => hdr.set("Cookie", &pair),
        }
    }
}

fn is_challenge(r: &Resp) -> bool {
    if r.status != 403 && r.status != 503 {
        return false;
    }
    let server = r.headers.get("Server").unwrap_or("").to_lowercase();
    r.headers.get("Cf-Mitigated") == Some("challenge") || server.contains("cloudflare") || server.contains("ddos-guard")
}

impl Client for HttpClient {
    fn send(&self, r: &mut Request) {
        match self.do_request(r) {
            Ok((resp, u)) => {
                r.status = resp.status as i32;
                r.reason = resp.reason;
                r.final_url = u.to_string();
                r.resp_headers = Some(resp.headers);
                r.data = Some(resp.body);
                r.err = None;
            }
            Err(e) => r.err = Some(e),
        }
    }
}

/// A plain GET through the client, for source lists and updates (Go's client.Get).
pub fn get(c: &dyn Client, url: &str) -> Result<Request, String> {
    let mut r = Request::get(url);
    c.send(&mut r);
    match r.err.take() {
        Some(e) => Err(e),
        None => Ok(r),
    }
}

impl Request {
    /// Go's resp.Status: "404 Not Found".
    pub fn status_line(&self) -> String {
        format!("{} {}", self.status, self.reason)
    }
}
