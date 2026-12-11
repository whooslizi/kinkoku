//! net module (AidokuRunner Imports/Net.swift).

use crate::{Host, Obj, Registry, host_fn, read_bytes, read_str, write_mem};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const INVALID_DESCRIPTOR: i32 = -1;
pub const INVALID_STRING: i32 = -2;
pub const INVALID_METHOD: i32 = -3;
pub const INVALID_URL: i32 = -4;
pub const INVALID_HTML: i32 = -5;
pub const INVALID_BUFFER_SIZE: i32 = -6;
pub const MISSING_DATA: i32 = -7;
pub const MISSING_RESPONSE: i32 = -8;
pub const MISSING_URL: i32 = -9;
pub const REQUEST_ERROR: i32 = -10;
pub const FAILED_MEMORY_WRITE: i32 = -11;
pub const NOT_AN_IMAGE: i32 = -12;

const METHODS: [&str; 9] = ["GET", "POST", "PUT", "HEAD", "DELETE", "PATCH", "OPTIONS", "CONNECT", "TRACE"];

/// Go's http.CanonicalHeaderKey.
pub fn canonical(k: &str) -> String {
    let valid = k.bytes().all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c));
    if !valid || k.is_empty() {
        return k.to_string();
    }
    let mut upper = true;
    k.chars()
        .map(|c| {
            let o = if upper { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
            upper = c == '-';
            o
        })
        .collect()
}

/// An http.Header: canonical keys, values in arrival order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Headers(pub Vec<(String, Vec<String>)>);

impl Headers {
    pub fn get(&self, k: &str) -> Option<&str> {
        let k = canonical(k);
        self.0.iter().find(|(n, _)| *n == k).and_then(|(_, v)| v.first().map(String::as_str))
    }
    pub fn has(&self, k: &str) -> bool {
        let k = canonical(k);
        self.0.iter().any(|(n, _)| *n == k)
    }
    pub fn set(&mut self, k: &str, v: &str) {
        let k = canonical(k);
        match self.0.iter_mut().find(|(n, _)| *n == k) {
            Some((_, vals)) => *vals = vec![v.to_string()],
            None => self.0.push((k, vec![v.to_string()])),
        }
    }
    pub fn add(&mut self, k: &str, v: &str) {
        let k = canonical(k);
        match self.0.iter_mut().find(|(n, _)| *n == k) {
            Some((_, vals)) => vals.push(v.to_string()),
            None => self.0.push((k, vec![v.to_string()])),
        }
    }
    pub fn del(&mut self, k: &str) {
        let k = canonical(k);
        self.0.retain(|(n, _)| *n != k);
    }
    /// One value per key, joined as process_page_image receives them.
    pub fn flat(&self) -> Vec<(String, String)> {
        self.0.iter().map(|(k, v)| (k.clone(), v.join(", "))).collect()
    }
}

/// A net descriptor: the request a source builds, then its response.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: Option<Vec<u8>>,
    pub timeout: Option<Duration>,

    pub status: i32,
    /// The response's reason phrase ("Not Found").
    pub reason: String,
    pub final_url: String,
    pub resp_headers: Option<Headers>,
    pub data: Option<Vec<u8>>,
    pub err: Option<String>,
}

impl Request {
    pub fn get(url: &str) -> Request {
        Request { method: "GET".into(), url: url.into(), ..Default::default() }
    }
}

/// Performs requests; the real one is http::HttpClient, tests use fakes.
pub trait Client: Send + Sync {
    fn send(&self, r: &mut Request);
}

/// Allows `permits` requests per `period`; zero values disable it.
#[derive(Default)]
pub struct RateLimit {
    state: Mutex<(i64, Duration, Option<Instant>, i64)>,
}

impl RateLimit {
    pub fn set(&self, permits: i64, period: Duration) {
        let mut s = self.state.lock().unwrap();
        s.0 = permits;
        s.1 = period;
    }

    pub fn wait(&self) {
        loop {
            let d = {
                let mut s = self.state.lock().unwrap();
                let (permits, period) = (s.0, s.1);
                if permits <= 0 || period.is_zero() {
                    return;
                }
                let now = Instant::now();
                if s.2.is_none_or(|start| now.duration_since(start) >= period) {
                    s.2 = Some(now);
                    s.3 = 0;
                }
                if s.3 < permits {
                    s.3 += 1;
                    return;
                }
                (s.2.unwrap() + period).saturating_duration_since(now)
            };
            std::thread::sleep(d);
        }
    }
}

/// What every request of one source shares: the client and the source's rate limit.
pub struct Net {
    pub client: Arc<dyn Client>,
    pub rate: RateLimit,
}

impl Net {
    pub fn new(client: Arc<dyn Client>) -> Net {
        Net { client, rate: RateLimit::default() }
    }

    pub fn send(&self, r: &mut Request) {
        self.rate.wait();
        self.client.send(r);
    }
}

fn req(h: &mut Host, rid: i32) -> Option<&mut Request> {
    match h.get_mut(rid) {
        Some(Obj::Request(r)) => Some(r),
        _ => None,
    }
}

pub fn init(h: &mut Host, _: &mut [u8], method: i32) -> i32 {
    match usize::try_from(method).ok().and_then(|i| METHODS.get(i)) {
        Some(m) => h.put(Obj::Request(Box::new(Request { method: m.to_string(), ..Default::default() }))),
        None => INVALID_METHOD,
    }
}

pub fn send(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let net = h.net.clone();
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    if r.url.is_empty() {
        return MISSING_URL;
    }
    net.send(r);
    if let Some(e) = r.err.clone() {
        h.log(&format!("net: {e}"));
        return REQUEST_ERROR;
    }
    0
}

pub fn send_all(h: &mut Host, m: &mut [u8], ptr: i32, n: i32) -> i32 {
    if ptr < 0 || n <= 0 {
        return INVALID_DESCRIPTOR;
    }
    let Some(raw) = read_bytes(m, ptr, n.saturating_mul(4)) else { return INVALID_DESCRIPTOR };
    let rids: Vec<i32> = raw.chunks(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let mut codes = vec![0i32; rids.len()];
    // Take the requests out of the table so threads can own them, then put them back.
    let mut taken: Vec<(usize, i32, Box<Request>)> = Vec::new();
    for (i, &rid) in rids.iter().enumerate() {
        match h.get(rid) {
            Some(Obj::Request(r)) if r.url.is_empty() => codes[i] = MISSING_URL,
            Some(Obj::Request(_)) if !taken.iter().any(|t| t.1 == rid) => {
                let Some(Obj::Request(r)) = h.objs_take_keep(rid) else { unreachable!() };
                taken.push((i, rid, r));
            }
            Some(Obj::Request(_)) => {}
            _ => codes[i] = INVALID_DESCRIPTOR,
        }
    }
    let net = h.net.clone();
    std::thread::scope(|s| {
        for (_, _, r) in taken.iter_mut() {
            let net = &net;
            s.spawn(move || net.send(r));
        }
    });
    for (i, rid, r) in taken {
        if r.err.is_some() {
            codes[i] = REQUEST_ERROR;
        }
        h.objs_restore(rid, Obj::Request(r));
    }
    let out: Vec<u8> = codes.iter().flat_map(|c| c.to_le_bytes()).collect();
    write_mem(m, ptr, &out);
    if codes.iter().any(|&c| c != 0) { REQUEST_ERROR } else { 0 }
}

pub fn set_url(h: &mut Host, m: &mut [u8], rid: i32, p: i32, n: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    let s = match read_str(m, p, n) {
        Some(s) if n != 0 => s,
        _ => return INVALID_STRING,
    };
    if kinkoku_store::url::Url::parse(&s).is_err() {
        return INVALID_URL;
    }
    r.url = s;
    0
}

pub fn set_header(h: &mut Host, m: &mut [u8], rid: i32, kp: i32, kl: i32, vp: i32, vl: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    match (read_str(m, kp, kl), read_str(m, vp, vl)) {
        (Some(k), Some(v)) if kl != 0 && vl != 0 => {
            r.headers.set(&k, &v);
            0
        }
        _ => INVALID_STRING,
    }
}

pub fn set_body(h: &mut Host, m: &mut [u8], rid: i32, p: i32, n: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    match read_bytes(m, p, n) {
        Some(b) if n != 0 => {
            r.body = Some(b.to_vec());
            0
        }
        _ => INVALID_STRING,
    }
}

pub fn set_timeout(h: &mut Host, _: &mut [u8], rid: i32, secs: f64) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    // Go's time.Duration(secs * 1e9): a non-positive timeout means none.
    r.timeout = (secs > 0.0).then(|| Duration::from_secs_f64(secs.min(1e9)));
    0
}

pub fn data_len(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    r.data.as_ref().map_or(MISSING_DATA, |d| d.len() as i32)
}

pub fn read_data(h: &mut Host, m: &mut [u8], rid: i32, buf: i32, size: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(d) = &r.data else { return MISSING_DATA };
    if size < 0 || size as usize > d.len() {
        return INVALID_BUFFER_SIZE;
    }
    if !write_mem(m, buf, &d[..size as usize]) {
        return FAILED_MEMORY_WRITE;
    }
    0
}

pub fn get_image(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(d) = &r.data else { return MISSING_DATA };
    match crate::image::decode(d) {
        Ok(img) => h.put(Obj::Image(Arc::new(img))),
        Err(_) => NOT_AN_IMAGE,
    }
}

pub fn get_status_code(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    if r.resp_headers.is_none() { MISSING_RESPONSE } else { r.status }
}

pub fn get_url(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    if r.resp_headers.is_none() {
        return MISSING_RESPONSE;
    }
    let u = r.final_url.clone();
    h.put_str(u)
}

pub fn get_header(h: &mut Host, m: &mut [u8], rid: i32, kp: i32, kl: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(hdr) = &r.resp_headers else { return MISSING_RESPONSE };
    let k = match read_str(m, kp, kl) {
        Some(k) if kl != 0 => k,
        _ => return INVALID_STRING,
    };
    if !hdr.has(&k) {
        return MISSING_DATA;
    }
    let v = hdr.get(&k).unwrap_or("").to_string();
    h.put_str(v)
}

pub fn html(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(r) = req(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(d) = &r.data else { return MISSING_DATA };
    let base = if r.final_url.is_empty() { r.url.clone() } else { r.final_url.clone() };
    let doc = crate::html::parse_document(&String::from_utf8_lossy(d), &base, false);
    h.put(Obj::Node(doc))
}

pub fn set_rate_limit(h: &mut Host, _: &mut [u8], permits: i32, period: i32, unit: i32) {
    let mult = match unit {
        1 => 60,
        2 => 3600,
        _ => 1,
    };
    // Go multiplies in int32 before converting: keep its wrap-around.
    let secs = period.wrapping_mul(mult) as i64;
    h.net.rate.set(permits as i64, Duration::from_secs(secs.max(0) as u64));
}

pub fn link(r: &mut Registry) {
    host_fn!(r, "net", "init", init, (method: i32) -> i32);
    host_fn!(r, "net", "send", send, (rid: i32) -> i32);
    host_fn!(r, "net", "send_all", send_all, (p: i32, n: i32) -> i32);
    host_fn!(r, "net", "set_url", set_url, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "net", "set_header", set_header, (rid: i32, kp: i32, kl: i32, vp: i32, vl: i32) -> i32);
    host_fn!(r, "net", "set_body", set_body, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "net", "set_timeout", set_timeout, (rid: i32, secs: f64) -> i32);
    host_fn!(r, "net", "data_len", data_len, (rid: i32) -> i32);
    host_fn!(r, "net", "read_data", read_data, (rid: i32, buf: i32, size: i32) -> i32);
    host_fn!(r, "net", "get_image", get_image, (rid: i32) -> i32);
    host_fn!(r, "net", "get_status_code", get_status_code, (rid: i32) -> i32);
    host_fn!(r, "net", "get_url", get_url, (rid: i32) -> i32);
    host_fn!(r, "net", "get_header", get_header, (rid: i32, kp: i32, kl: i32) -> i32);
    host_fn!(r, "net", "html", html, (rid: i32) -> i32);
    host_fn!(r, "net", "set_rate_limit", set_rate_limit, (permits: i32, period: i32, unit: i32));
}
