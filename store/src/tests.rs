use super::*;
use crate::cookies::SetCookie;
use crate::url::Url;

fn tmp() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("kinkoku-store-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn index_relative_paths() {
    let dir = tmp();
    let mut ix = Index::load(&dir).unwrap();
    let e = |rel: &str, pages| Entry { source: "s".into(), manga_key: "m".into(), chapter_key: "c1".into(), rel_path: rel.into(), pages, ..Default::default() };
    ix.put(e("Manga/001.0.cbz", 3));
    ix.put(e("Manga/001.0 - x.cbz", 4)); // replaces
    ix.save().unwrap();
    let mut ix2 = Index::load(&dir).unwrap();
    assert!(ix2.entries.len() == 1 && ix2.entries[0].pages == 4 && ix2.entries[0].ts != 0, "{:?}", ix2.entries);
    assert!(ix2.find("s", "m", "c1").is_some() && ix2.find("s", "m", "c2").is_none());
    assert!(ix2.remove("Manga/001.0 - x.cbz") && ix2.entries.is_empty());
}

#[test]
fn cookies() {
    let dir = tmp();
    let j = Jar::load(&dir).unwrap();
    let n = j
        .import_netscape(
            &b"# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t4102444800\tcf_clearance\tabc\n#HttpOnly_www.other.com\tFALSE\t/app\tFALSE\t0\tsid\tx\ty\nbad line\n"[..],
        )
        .unwrap();
    assert_eq!(n, 2);
    let u = |s: &str| Url::parse(s).unwrap();
    j.set_cookies(&u("https://example.com/"), &[SetCookie { name: "gone".into(), value: "1".into(), max_age: -1, ..Default::default() }]);
    j.save().unwrap();
    let j2 = Jar::load(&dir).unwrap();
    let names = |s: &str| j2.cookies(&u(s)).iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(";");
    assert_eq!(names("https://img.example.com/x"), "cf_clearance=abc", "subdomain");
    assert_eq!(names("http://example.com/"), "", "secure cookie sent over http");
    assert_eq!(names("http://www.other.com/app/1"), "sid=x\ty", "host-only path cookie");
    assert_eq!(names("http://sub.www.other.com/app"), "", "host-only cookie leaked to subdomain");
    j2.clear().unwrap();
    assert!(j2.cookies(&u("https://example.com/")).is_empty());
}

#[test]
fn atomic_write_and_go_json() {
    let dir = tmp();
    let p = dir.join("sub").join("x.json");
    let v = serde_json::json!({"b": [], "a": {"k": "<&>\u{2028}"}, "n": json::f32_number(2.0), "l": ["x"]});
    write_json(&p, &v).unwrap();
    // What Go's json.MarshalIndent wrote for the same value.
    let want = "{\n  \"a\": {\n    \"k\": \"\\u003c\\u0026\\u003e\\u2028\"\n  },\n  \"b\": [],\n  \"l\": [\n    \"x\"\n  ],\n  \"n\": 2\n}";
    assert_eq!(std::fs::read_to_string(&p).unwrap(), want);
    assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "temp file left behind");
    assert_eq!(json::to_line(&serde_json::json!({"e": "<a>"}), false).unwrap(), b"{\"e\":\"<a>\"}\n");
    for (f, s) in [(1100.0f32, "1100"), (12.5, "12.5"), (0.1, "0.1"), (1e-7, "1e-7"), (1e21, "1e+21"), (-0.0, "-0")] {
        assert_eq!(json::f32_text(f), s);
    }
    let mut missing: Option<Vec<Entry>> = None;
    read_json(&dir.join("nope.json"), &mut missing).unwrap();
    assert!(missing.is_none());
}

#[test]
fn go_syntax_errors() {
    use crate::json::go_syntax_error as e;
    assert_eq!(e(b"{"), Some("unexpected end of JSON input".into()));
    assert_eq!(e(b"[1,]"), Some("invalid character ']' looking for beginning of value".into()));
    assert_eq!(e(b"{\"a\" 1}"), Some("invalid character '1' after object key".into()));
    assert_eq!(e(b"[1 2]"), Some("invalid character '2' after array element".into()));
    assert_eq!(e(b"tru"), Some("unexpected end of JSON input".into()));
    assert_eq!(e(b"nul!"), Some("invalid character '!' in literal null (expecting 'l')".into()));
    assert_eq!(e(b"1 x"), Some("invalid character 'x' after top-level value".into()));
    assert_eq!(e(b" [{\"a\":-1.5e+3}] "), None);
}
