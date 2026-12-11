use super::*;
use crate::defaults::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Answers every request with a 404; tests that need responses use a real local server.
struct NoNet;

impl Client for NoNet {
    fn send(&self, r: &mut Request) {
        r.err = Some("no network in tests".into());
    }
}

/// A guest memory plus a bump allocator.
pub struct Guest {
    pub m: Vec<u8>,
    next: usize,
}

impl Guest {
    pub fn str(&mut self, s: &str) -> (i32, i32) {
        (self.bytes(s.as_bytes()), s.len() as i32)
    }
    pub fn bytes(&mut self, b: &[u8]) -> i32 {
        let p = self.next;
        self.m[p..p + b.len()].copy_from_slice(b);
        self.next += (b.len() + 7) & !7;
        p as i32
    }
    /// An aidoku-rs encoded buffer ([len][cap][payload]).
    pub fn result(&mut self, payload: &[u8]) -> i32 {
        let n = (payload.len() + 8) as u32;
        let mut b = n.to_le_bytes().to_vec();
        b.extend_from_slice(&n.to_le_bytes());
        b.extend_from_slice(payload);
        self.bytes(&b)
    }
    pub fn read(&self, p: i32, n: usize) -> &[u8] {
        &self.m[p as usize..p as usize + n]
    }
}

pub fn guest_with(client: Arc<dyn Client>) -> (Host, Guest) {
    let mut h = Host::new("test", Defaults::default(), Arc::new(Net::new(client)));
    h.log = Arc::new(|_| {});
    (h, Guest { m: vec![0; 1 << 16], next: 1024 })
}

pub fn guest() -> (Host, Guest) {
    guest_with(Arc::new(NoNet))
}

#[track_caller]
pub fn str_of(h: &Host, rid: i32) -> String {
    assert!(rid >= 0, "expected a descriptor, got error {rid}");
    match h.get(rid) {
        Some(Obj::Str(s)) => s.clone(),
        _ => panic!("descriptor {rid} is not a string"),
    }
}

fn bytes_at(h: &Host, rid: i32) -> Vec<u8> {
    match h.get(rid) {
        Some(Obj::Bytes(b)) => b.clone(),
        _ => panic!("descriptor {rid} is not bytes"),
    }
}

pub fn tempdir() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("kinkoku-abi-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn postcard_vectors() {
    let mut e = Enc::default();
    e.uvarint(300);
    e.varint(-1);
    e.varint(63);
    e.str("hi");
    e.opt_str(None);
    e.f32(1.0);
    e.bool(true);
    assert_eq!(e.b, [0xac, 0x02, 0x01, 0x7e, 0x02, b'h', b'i', 0x00, 0x00, 0x00, 0x80, 0x3f, 0x01]);
    let mut d = Dec::new(&e.b);
    assert!(d.uvarint() == 300 && d.varint() == -1 && d.varint() == 63 && d.str() == "hi" && d.opt_str().is_none() && d.f32() == 1.0 && d.bool());
    assert!(d.err.is_none());
    d.u8();
    assert!(d.err.is_some(), "reading past the end must set err");
    let mut bad = Dec::new(&[0x05, b'a']);
    bad.str();
    assert!(bad.err.is_some(), "short string must set err");
}

#[test]
fn std_buffers() {
    use std_env::*;
    let (mut h, mut g) = guest();
    let s = h.put_str("héllo");
    let b = h.put_bytes(vec![1, 2, 3]);
    assert_eq!(buffer_len(&mut h, &mut g.m, s), 6);
    assert_eq!(buffer_len(&mut h, &mut g.m, b), 3);
    assert_eq!(buffer_len(&mut h, &mut g.m, 999), INVALID_DESCRIPTOR);
    let other = h.put(Obj::Other);
    assert_eq!(buffer_len(&mut h, &mut g.m, other), INVALID_DESCRIPTOR);

    let p = g.bytes(&[0; 16]);
    assert_eq!(read_buffer(&mut h, &mut g.m, s, p, 6), 0);
    assert_eq!(g.read(p, 6), "héllo".as_bytes());
    assert_eq!(read_buffer(&mut h, &mut g.m, b, p, 2), 0);
    assert_eq!(g.read(p, 2)[1], 2);
    assert_eq!(read_buffer(&mut h, &mut g.m, b, p, 4), INVALID_BUFFER_SIZE);
    assert_eq!(read_buffer(&mut h, &mut g.m, b, 1 << 20, 3), FAILED_MEMORY_WRITE);
}

#[test]
fn std_destroy_resets_descriptors() {
    let (mut h, mut g) = guest();
    let (a, b) = (h.put_str("a"), h.put_str("b"));
    assert_eq!((a, b), (1, 2));
    std_env::destroy(&mut h, &mut g.m, a);
    std_env::destroy(&mut h, &mut g.m, b);
    assert_eq!(h.put_str("c"), 1);
}

fn utc(y: i32, mo: u32, d: u32, hh: u32, mm: u32, ss: u32) -> f64 {
    chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(hh, mm, ss).unwrap().and_utc().timestamp() as f64
}

#[test]
fn std_dates() {
    let (mut h, mut g) = guest();
    let now = std_env::current_date(&mut h, &mut g.m);
    assert!((now - std_env::unix_now()).abs() < 5.0);
    use chrono::Offset;
    assert_eq!(std_env::utc_offset(&mut h, &mut g.m), -(chrono::Local::now().offset().fix().local_minus_utc() as i64));

    let mut call = |s: &str, f: &str, loc: &str, tz: &str| {
        let (sp, sl) = g.str(s);
        let (fp, fl) = g.str(f);
        let (lp, ll) = g.str(loc);
        let (tp, tl) = g.str(tz);
        std_env::parse_date(&mut h, &mut g.m, sp, sl, fp, fl, lp, ll, tp, tl)
    };
    let cases = [
        ("2024-03-05", "yyyy-MM-dd", "", "UTC", utc(2024, 3, 5, 0, 0, 0)),
        ("2024-03-05T10:20:30Z", "yyyy-MM-dd'T'HH:mm:ss'Z'", "en_US_POSIX", "UTC", utc(2024, 3, 5, 10, 20, 30)),
        ("2024-03-05T10:20:30.123Z", "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", "", "UTC", utc(2024, 3, 5, 10, 20, 30) + 0.123),
        ("2024-03-05T10:20:30", "yyyy-MM-ddTHH:mm:ss", "", "UTC", utc(2024, 3, 5, 10, 20, 30)),
        ("2024-03-05 10:20:30+0700", "yyyy-MM-dd HH:mm:ssZZZ", "", "", utc(2024, 3, 5, 3, 20, 30)),
        ("2024-03-05T10:20:30.123456+02:00", "yyyy-MM-dd'T'HH:mm:ss.SSSSSSXXX", "", "", utc(2024, 3, 5, 8, 20, 30) + 0.123456),
        ("July 17, 2025", "MMM d, yyyy", "en_US", "UTC", utc(2025, 7, 17, 0, 0, 0)),
        ("Jul 7, 2025", "MMM d, yyyy", "en_US", "UTC", utc(2025, 7, 7, 0, 0, 0)),
        ("July 17, 2025 12:00 pm", "MMMM d, yyyy h:mm a", "en_US", "UTC", utc(2025, 7, 17, 12, 0, 0)),
        ("5 de marzo de 2024", "d 'de' MMMM 'de' yyyy", "es_ES", "UTC", utc(2024, 3, 5, 0, 0, 0)),
        ("05 marzo 2024", "dd MMMM yyyy", "it", "UTC", utc(2024, 3, 5, 0, 0, 0)),
        ("24.03.05", "yy.MM.dd", "", "UTC", utc(2024, 3, 5, 0, 0, 0)),
        ("05.03.2024", "dd.MM.yyyy", "", "Asia/Taipei", utc(2024, 3, 4, 16, 0, 0)),
    ];
    for (s, f, loc, tz, want) in cases {
        let got = call(s, f, loc, tz);
        assert!((got - want).abs() <= 1e-3, "parse_date({s:?}, {f:?}) = {got}, want {want}");
    }
    assert_eq!(call("5 minutes ago", "yyyy-MM-dd", "", ""), std_env::INVALID_DATE_STRING as f64);
    assert_eq!(std_env::parse_date(&mut h, &mut g.m, -1, 3, 0, 1, 0, 0, 0, 0), std_env::INVALID_STRING as f64);
}

#[test]
fn env_print() {
    let (mut h, mut g) = guest();
    let got = Arc::new(Mutex::new(String::new()));
    let sink = got.clone();
    h.log = Arc::new(move |s| *sink.lock().unwrap() = s.to_string());
    let (p, n) = g.str("hi there");
    std_env::print(&mut h, &mut g.m, p, n);
    assert_eq!(*got.lock().unwrap(), "hi there");
}

#[test]
fn stub_values() {
    assert_eq!(stub_value(wasmi::ValType::I32).i32(), Some(-1));
    assert_eq!(stub_value(wasmi::ValType::F32).f32().map(f32::from), Some(-1.0));
}

#[test]
fn defaults_get_set() {
    let (mut h, mut g) = guest();
    let dir = tempdir();
    let path = dir.join("defaults.json");
    h.defaults = Defaults::load(Some(path.clone())).unwrap();
    h.defaults.register("lang", Value::Str("en".into()));
    let get_key = |h: &mut Host, g: &mut Guest, k: &str| {
        let (p, n) = g.str(k);
        defaults::get(h, &mut g.m, p, n)
    };
    assert_eq!(get_key(&mut h, &mut g, "missing"), defaults::INVALID_VALUE);
    let r = get_key(&mut h, &mut g, "lang");
    assert_eq!(bytes_at(&h, r), b"\x02en");

    let enc = |f: &dyn Fn(&mut Enc)| {
        let mut e = Enc::default();
        f(&mut e);
        e.b
    };
    let cases: Vec<(i32, Value, Vec<u8>)> = vec![
        (1, Value::Bool(true), enc(&|e| e.bool(true))),
        (2, Value::Int(-7), enc(&|e| e.varint(-7))),
        (3, Value::Float(2.0), enc(&|e| e.f32(2.0))),
        (4, Value::Str("vi".into()), enc(&|e| e.str("vi"))),
        (5, Value::Strs(vec!["a".into(), "b".into()]), enc(&|e| e.strs(&["a", "b"]))),
        (0, Value::Data(vec![9, 8]), vec![9, 8]),
    ];
    for (i, (kind, _, data)) in cases.iter().enumerate() {
        let key = ((b'a' + i as u8) as char).to_string();
        let (kp, kl) = g.str(&key);
        let vp = g.result(data);
        assert_eq!(defaults::set(&mut h, &mut g.m, kp, kl, *kind, vp), 0, "set kind {kind}");
        let r = get_key(&mut h, &mut g, &key);
        assert_eq!(&bytes_at(&h, r), data, "get kind {kind}");
    }
    // values survive a reload with their kinds (2.0 stays a float)
    let d2 = Defaults::load(Some(path)).unwrap();
    for (i, (_, val, _)) in cases.iter().enumerate() {
        assert_eq!(d2.get(&((b'a' + i as u8) as char).to_string()), Some(val));
    }
    let (kp, kl) = g.str("a");
    assert_eq!(defaults::set(&mut h, &mut g.m, kp, kl, 6, 0), 0);
    assert_eq!(get_key(&mut h, &mut g, "a"), defaults::INVALID_VALUE);
    let vp = g.result(&[1]);
    assert_eq!(defaults::set(&mut h, &mut g.m, kp, kl, 42, vp), defaults::INVALID_VALUE);
    assert_eq!(defaults::get(&mut h, &mut g.m, -1, 1), defaults::INVALID_KEY);
}

#[test]
fn defaults_set_string() {
    let mut d = Defaults::default();
    d.register("on", Value::Bool(false));
    d.register("n", Value::Int(1));
    d.register("langs", Value::Strs(vec!["en".into()]));
    d.register("url", Value::Str("x".into()));
    for (k, v) in [("on", "true"), ("n", "5"), ("langs", r#"["vi"]"#), ("url", "123"), ("new", "2.5")] {
        d.set_string(k, v).unwrap();
    }
    assert_eq!(d.get("on"), Some(&Value::Bool(true)));
    assert_eq!(d.get("n"), Some(&Value::Int(5)));
    assert_eq!(d.get("langs"), Some(&Value::Strs(vec!["vi".into()])));
    assert_eq!(d.get("url"), Some(&Value::Str("123".into())));
    assert_eq!(d.get("new"), Some(&Value::Float(2.5)));
    assert_eq!(d.set_string("on", "maybe").unwrap_err(), r#"strconv.ParseBool: parsing "maybe": invalid syntax"#);
}

/// A tiny HTTP/1.1 server for the net test; one response per connection.
fn serve() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
            let (mut len, mut key) = (0usize, String::new());
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                let (k, v) = h.split_once(':').unwrap();
                match k.to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap(),
                    "x-key" => key = v.trim().to_string(),
                    _ => {}
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let (status, extra, out) = match path.as_str() {
                "/redirect" => ("302 Found", "Location: /page\r\n".to_string(), String::new()),
                "/page" => ("200 OK", "X-Test: yes\r\n".into(), r#"<html><body><a href="/x">X</a></body></html>"#.into()),
                "/echo" => ("200 OK", String::new(), format!("{method} {key} {}", String::from_utf8_lossy(&body))),
                _ => ("404 Not Found", String::new(), String::new()),
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    addr
}

#[test]
fn net() {
    use net::*;
    let srv = serve();
    let dir = tempdir();
    let jar = Arc::new(kinkoku_store::cookies::Jar::load(&dir).unwrap());
    let (mut h, mut g) = guest_with(Arc::new(http::HttpClient::new(&dir, jar)));
    let new_req = |h: &mut Host, g: &mut Guest, method: i32, url: &str| {
        let r = init(h, &mut g.m, method);
        let (p, n) = g.str(url);
        assert_eq!(set_url(h, &mut g.m, r, p, n), 0);
        r
    };
    assert_eq!(init(&mut h, &mut g.m, 99), INVALID_METHOD);
    let r = init(&mut h, &mut g.m, 0);
    assert_eq!(send(&mut h, &mut g.m, r), MISSING_URL);
    assert_eq!(get_status_code(&mut h, &mut g.m, r), MISSING_RESPONSE);

    // GET with redirect: status, final URL, headers, body, html
    let r = new_req(&mut h, &mut g, 0, &format!("{srv}/redirect"));
    assert_eq!(send(&mut h, &mut g.m, r), 0);
    assert_eq!(get_status_code(&mut h, &mut g.m, r), 200);
    let u = get_url(&mut h, &mut g.m, r);
    assert_eq!(str_of(&h, u), format!("{srv}/page"));
    let (kp, kn) = g.str("x-test");
    let v = get_header(&mut h, &mut g.m, r, kp, kn);
    assert_eq!(str_of(&h, v), "yes");
    let (kp, kn) = g.str("X-Missing");
    assert_eq!(get_header(&mut h, &mut g.m, r, kp, kn), MISSING_DATA);
    let n = data_len(&mut h, &mut g.m, r);
    let buf = g.bytes(&vec![0; n as usize]);
    assert_eq!(read_data(&mut h, &mut g.m, r, buf, n), 0);
    assert_eq!(g.read(buf, 5), b"<html");
    assert_eq!(read_data(&mut h, &mut g.m, r, buf, n + 1), INVALID_BUFFER_SIZE);
    let doc = html(&mut h, &mut g.m, r);
    match h.get(doc) {
        Some(Obj::Node(n)) => assert_eq!(n.dom().base, format!("{srv}/page")),
        _ => panic!("html() did not return a document"),
    }

    // POST with header and body
    let r = new_req(&mut h, &mut g, 1, &format!("{srv}/echo"));
    let (kp, kn) = g.str("X-Key");
    let (vp, vn) = g.str("k1");
    assert_eq!(set_header(&mut h, &mut g.m, r, kp, kn, vp, vn), 0);
    let (bp, bn) = g.str("body!");
    assert_eq!(set_body(&mut h, &mut g.m, r, bp, bn), 0);
    set_timeout(&mut h, &mut g.m, r, 5.0);
    send(&mut h, &mut g.m, r);
    match h.get(r) {
        Some(Obj::Request(q)) => assert_eq!(q.data.as_deref(), Some(&b"POST k1 body!"[..])),
        _ => panic!("not a request"),
    }

    // send_all writes a per-request error array back into guest memory
    let a = new_req(&mut h, &mut g, 0, &format!("{srv}/page"));
    let b = new_req(&mut h, &mut g, 0, "http://127.0.0.1:1/unreachable");
    let arr: Vec<u8> = [a, b, 999].iter().flat_map(|x| x.to_le_bytes()).collect();
    let ptr = g.bytes(&arr);
    assert_eq!(send_all(&mut h, &mut g.m, ptr, 3), REQUEST_ERROR);
    let c = g.read(ptr, 12);
    let got: Vec<i32> = c.chunks(4).map(|x| i32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect();
    assert_eq!(got, [0, REQUEST_ERROR, INVALID_DESCRIPTOR]);
    assert_eq!(get_status_code(&mut h, &mut g.m, a), 200, "send_all did not store the response");
}

#[test]
fn rate_limit() {
    let r = net::RateLimit::default();
    r.set(2, Duration::from_millis(200));
    let start = Instant::now();
    for _ in 0..3 {
        r.wait();
    }
    assert!(start.elapsed() >= Duration::from_millis(150), "third request was not delayed");
}

const TEST_PAGE: &str = r#"<html><head><base href="/sub/"><script>var x = 1;</script></head><body>
<div id="main" class="box  wide">
  <h1>Title <b>bold</b></h1>
  <p>first   line<br>second line</p>
  <ul><li class="ch">One</li><li class="ch">Two</li><li class="ch">Three</li></ul>
  <a href="page/2">next</a>
  <!-- note -->
  <pre>  keep   spaces </pre>
</div></body></html>"#;

#[test]
fn html() {
    use crate::html::*;
    let (mut h, mut g) = guest();
    let (hp, hn) = g.str(TEST_PAGE);
    let (bp, bn) = g.str("https://example.com/a/b");
    let doc = parse(&mut h, &mut g.m, hp, hn, bp, bn);
    let h = &mut h;
    let g = &mut g;
    assert_eq!(kind(h, &mut g.m, doc), 7);
    let q = |h: &mut Host, g: &mut Guest, rid: i32, s: &str| {
        let (p, n) = g.str(s);
        select_fn(h, &mut g.m, rid, p, n)
    };
    let q1 = |h: &mut Host, g: &mut Guest, rid: i32, s: &str| {
        let (p, n) = g.str(s);
        select_first(h, &mut g.m, rid, p, n)
    };
    let at = |h: &mut Host, g: &mut Guest, rid: i32, s: &str| {
        let (p, n) = g.str(s);
        let r = attr_fn(h, &mut g.m, rid, p, n);
        str_of(h, r)
    };
    let text = |h: &mut Host, g: &mut Guest, rid: i32| {
        let r = text_fn(h, &mut g.m, rid);
        str_of(h, r)
    };
    macro_rules! call {
        ($f:ident, $rid:expr) => {{
            let r = $rid;
            $f(h, &mut g.m, r)
        }};
    }
    macro_rules! s {
        ($f:ident, $rid:expr) => {{
            let r = call!($f, $rid);
            str_of(h, r)
        }};
    }

    let lis = q(h, g, doc, "li.ch");
    assert_eq!((call!(kind, lis), call!(size, lis)), (6, 3));
    assert_eq!(text(h, g, lis), "One Two Three");
    let h1 = q1(h, g, doc, "h1");
    assert_eq!(text(h, g, h1), "Title bold");
    let p = q1(h, g, doc, "p");
    assert_eq!(text(h, g, p), "first line second line");
    assert_eq!(s!(untrimmed_text, p), "first   line second line ");
    assert_eq!(s!(own_text, h1), "Title");
    let pre = q1(h, g, doc, "pre");
    assert_eq!(text(h, g, pre), "keep   spaces");
    let a = q1(h, g, doc, "a");
    assert_eq!(at(h, g, a, "href"), "page/2");
    assert_eq!(at(h, g, a, "abs:href"), "https://example.com/sub/page/2");
    assert_eq!(at(h, g, a, "missing"), "");
    let al = q(h, g, doc, "a, li");
    assert_eq!(at(h, g, al, "href"), "page/2");
    assert_eq!(s!(base_uri, doc), "https://example.com/sub/");
    let head = q1(h, g, doc, "head");
    assert_eq!(s!(data, head), "var x = 1;");

    // jsoup selector extensions
    let r = q1(h, g, doc, "li:eq(1)");
    assert_eq!(text(h, g, r), "Two");
    let r = q(h, g, doc, "li:lt(2)");
    assert_eq!(call!(size, r), 2);
    let r = q(h, g, doc, "li:gt(0)");
    assert_eq!(text(h, g, r), "Two Three");
    let r = q1(h, g, doc, "li:contains(two)");
    assert_eq!(text(h, g, r), "Two");
    let r = q1(h, g, doc, "a[href^=page/]");
    assert_eq!(text(h, g, r), "next");
    let r = q(h, g, doc, "div:has(h1)");
    assert_eq!(call!(size, r), 1);
    // select includes the root element itself, like jsoup
    let div = q1(h, g, doc, "#main");
    let r = q(h, g, div, "div");
    assert_eq!(call!(size, r), 1);
    assert_eq!(q(h, g, doc, "li["), INVALID_QUERY);
    assert_eq!(q1(h, g, doc, "table"), NO_RESULT);

    // Elements accessors
    let r = call!(first, lis);
    assert_eq!(text(h, g, r), "One");
    let r = call!(last, lis);
    assert_eq!(text(h, g, r), "Three");
    let two = get(h, &mut g.m, lis, 1);
    assert_eq!(get(h, &mut g.m, lis, 9), NO_RESULT);

    // navigation
    let r = call!(next, two);
    assert_eq!(text(h, g, r), "Three");
    let r = call!(previous, two);
    assert_eq!(text(h, g, r), "One");
    let r = call!(siblings, two);
    assert_eq!(call!(size, r), 2);
    let r = call!(parent, two);
    assert_eq!(s!(tag_name, r), "ul");
    let ul = q1(h, g, doc, "ul");
    let r = call!(children, ul);
    assert_eq!(call!(size, r), 3);
    let nodes = call!(child_nodes, div);
    let n = call!(size, nodes);
    assert!(
        (0..n).any(|i| {
            let c = get(h, &mut g.m, nodes, i);
            kind(h, &mut g.m, c) == 4
        }),
        "child_nodes should include the comment node"
    );

    // classes and attributes
    let (cp, cn) = g.str("WIDE");
    assert_eq!(has_class_fn(h, &mut g.m, div, cp, cn), 1);
    assert_eq!(s!(class_name, div), "box  wide");
    let (np, nn) = g.str("new");
    add_class(h, &mut g.m, div, np, nn);
    let (bxp, bxn) = g.str("box");
    remove_class(h, &mut g.m, div, bxp, bxn);
    assert_eq!(s!(class_name, div), "wide new");
    assert_eq!(s!(id, div), "main");
    let (kp, kn) = g.str("data-x");
    let (vp, vn) = g.str("1");
    set_attr_fn(h, &mut g.m, a, kp, kn, vp, vn);
    assert_eq!(has_attr(h, &mut g.m, a, kp, kn), 1);
    remove_attr_fn(h, &mut g.m, a, kp, kn);
    assert_eq!(has_attr(h, &mut g.m, a, kp, kn), 0);

    // mutation and serialization
    let (tp, tn) = g.str("<i>new</i> text");
    set_html(h, &mut g.m, p, tp, tn);
    assert_eq!(s!(html_fn, p), "<i>new</i> text");
    let (xp, xn) = g.str("<b>!</b>");
    append(h, &mut g.m, p, xp, xn);
    prepend(h, &mut g.m, p, xp, xn);
    assert_eq!(s!(outer_html, p), "<p><b>!</b><i>new</i> text<b>!</b></p>");
    let (sp, sn) = g.str("a < b");
    set_text(h, &mut g.m, p, sp, sn);
    assert_eq!(s!(html_fn, p), "a &lt; b");
    call!(remove, lis);
    let r = q(h, g, doc, "li");
    assert_eq!(call!(size, r), 0);

    // escape / unescape / fragments
    let (ep, en) = g.str(r#"<a & "b">"#);
    let r = escape(h, &mut g.m, ep, en);
    assert_eq!(str_of(h, r), "&lt;a &amp; &#34;b&#34;&gt;");
    let (up, un) = g.str("&lt;&amp;&nbsp;&#39;");
    let r = unescape(h, &mut g.m, up, un);
    assert_eq!(str_of(h, r), "<&\u{a0}'");
    let (fp, fln) = g.str("<title>T</title><span>x</span>");
    let frag = parse_fragment(h, &mut g.m, fp, fln, 0, 0);
    let r = q(h, g, frag, "body > title, body > span");
    assert_eq!(call!(size, r), 2, "parse_fragment puts everything in body");
    assert_eq!(parse(h, &mut g.m, hp, 0, 0, 0), INVALID_STRING);
    assert_eq!(text_fn(h, &mut g.m, 9999), INVALID_DESCRIPTOR);
}

#[test]
fn unescape_matches_go() {
    use crate::html::text::unescape_string as u;
    assert_eq!(u("&amp &ampx &notin; &notit; &#x80; &#0; &#; &acE; &"), "& &x ∉ ¬it; € \u{fffd} &#; \u{223e}\u{333} &");
}

#[test]
fn render_matches_go() {
    let n =
        crate::html::parse_document("<!DOCTYPE html><p a='x\"y'>1<br>2<!-- a>b --></p><pre>\n\nx</pre><textarea>\nq</textarea><script>a<b</script>", "", false);
    let d = n.dom();
    assert_eq!(
        crate::html::text::outer_html(&d, 0),
        "<!DOCTYPE html><html><head></head><body><p a=\"x&#34;y\">1<br/>2<!-- a>b --></p><pre>\n\nx</pre><textarea>q</textarea><script>a<b</script></body></html>"
    );
}

fn png_of(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgba);
    let mut wr = e.write_header().unwrap();
    wr.write_image_data(rgba).unwrap();
    wr.finish().unwrap();
    out
}

#[test]
fn canvas_descramble() {
    use canvas::*;
    let (mut h, mut g) = guest();
    let (red, blue) = ([255u8, 0, 0, 255], [0u8, 0, 255, 255]);
    let mut px = Vec::new();
    for _ in 0..2 {
        for x in 0..4 {
            px.extend_from_slice(if x < 2 { &red } else { &blue });
        }
    }
    let data = png_of(4, 2, &px);
    let p = g.bytes(&data);
    let img = new_image(&mut h, &mut g.m, p, data.len() as i32);
    assert!(img >= 0, "new_image = {img}");
    assert_eq!(get_image_width(&mut h, &mut g.m, img), 4.0);
    assert_eq!(get_image_height(&mut h, &mut g.m, img), 2.0);
    assert_eq!(new_context(&mut h, &mut g.m, 0.0, 5.0), INVALID_BOUNDS);
    let ctx = new_context(&mut h, &mut g.m, 4.0, 2.0);
    // swap the halves, as a descrambler would
    assert_eq!(copy_image(&mut h, &mut g.m, ctx, img, 0.0, 0.0, 2.0, 2.0, 2.0, 0.0, 2.0, 2.0), 0);
    copy_image(&mut h, &mut g.m, ctx, img, 2.0, 0.0, 2.0, 2.0, 0.0, 0.0, 2.0, 2.0);
    assert_eq!(copy_image(&mut h, &mut g.m, ctx, img, 10.0, 10.0, 2.0, 2.0, 0.0, 0.0, 2.0, 2.0), INVALID_SRC_RECT);
    let out = get_image(&mut h, &mut g.m, ctx);
    let pix = |h: &Host, rid: i32, x: usize, y: usize| match h.get(rid) {
        Some(Obj::Image(i)) => i.pix[(y * i.w + x) * 4..][..4].to_vec(),
        _ => panic!("not an image"),
    };
    assert_eq!(pix(&h, out, 0, 0), blue);
    assert_eq!(pix(&h, out, 3, 1), red);

    // draw_image through a translate+scale transform
    let one = h.put(Obj::Image(Arc::new(image::Img { w: 1, h: 1, pix: red.to_vec() })));
    let ctx2 = new_context(&mut h, &mut g.m, 4.0, 4.0);
    set_transform(&mut h, &mut g.m, ctx2, 2.0, 2.0, 2.0, 2.0, 0.0);
    assert_eq!(draw_image(&mut h, &mut g.m, ctx2, one, 0.0, 0.0, 1.0, 1.0), 0);
    let got = get_image(&mut h, &mut g.m, ctx2);
    assert_eq!(pix(&h, got, 1, 1)[3], 0, "(1,1) should be empty");
    assert_eq!(pix(&h, got, 3, 3), red);

    // get_image_data encodes PNG; raw bytes are copied
    let enc = get_image_data(&mut h, &mut g.m, img);
    assert!(kinkoku_eink::decode::rgba(&bytes_at(&h, enc)).is_ok());
    let raw = h.put_bytes(vec![1, 2]);
    let r = get_image_data(&mut h, &mut g.m, raw);
    assert_eq!(bytes_at(&h, r).len(), 2);
    let gp = g.bytes(b"nope");
    assert_eq!(new_image(&mut h, &mut g.m, gp, 4), INVALID_IMAGE);
}
