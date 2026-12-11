use super::*;
use kinkoku_abi::{Headers, Request};
use std::sync::Mutex;

struct Site {
    list: Mutex<String>,
    aix: Vec<u8>,
}

impl Client for Site {
    fn send(&self, r: &mut Request) {
        let path = Url::parse(&r.url).unwrap().path;
        let (status, reason, body) = match path.as_str() {
            "/index.min.json" => (200, "OK", self.list.lock().unwrap().clone().into_bytes()),
            "/tcb.aix" => (200, "OK", self.aix.clone()),
            _ => (404, "Not Found", b"404 page not found\n".to_vec()),
        };
        r.status = status;
        r.reason = reason.into();
        r.final_url = r.url.clone();
        r.resp_headers = Some(Headers::default());
        r.data = Some(body);
    }
}

fn list(v: i64, extra: bool) -> String {
    let mut s = format!(r#"{{"name":"test","sources":[{{"id":"en.tcbscans","name":"TCB Scans","version":{v},"downloadURL":"tcb.aix"}}"#);
    if extra {
        s += r#",{"id":"en.new","name":"New","version":1,"downloadURL":"new.aix"}"#;
    }
    s + "]}"
}

#[test]
fn refresh_and_update() {
    let aix = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../source/testdata/en.tcbscans.aix")).unwrap();
    let site = Arc::new(Site { list: Mutex::new(list(6, false)), aix });
    let data = std::env::temp_dir().join(format!("kinkoku-repo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let m = Manager { data, client: site.clone() };
    m.add("http://repo.test").unwrap();
    m.install("en.tcbscans").unwrap();
    let ls = m.list().unwrap();
    assert_eq!((ls.len(), ls[0].supported), (1, true));

    assert_eq!(m.install("nope").unwrap_err(), "source \"nope\" not found in any repo (run `repo add` first)");
    let e = m.add("http://repo.test/missing.json").unwrap_err();
    assert_eq!(e, "GET http://repo.test/missing.json: 404 Not Found");

    *site.list.lock().unwrap() = list(7, true);
    let (rs, errs) = m.refresh().unwrap();
    assert!(errs.is_empty(), "{errs:?}");
    assert_eq!((rs.len(), rs[0].sources.as_ref().unwrap().len()), (1, 2));

    let out = m.update().unwrap();
    assert_eq!(out.updated, ["en.tcbscans"], "errors = {:?}", out.errors);
    assert_eq!(read_installed(&m.source_dir("en.tcbscans")).version, 7);
}

#[test]
fn bad_source_list() {
    assert_eq!(parse_repo(b"[1]").unwrap_err(), "json: cannot unmarshal array into Go value of type repo.Repo");
    assert_eq!(parse_repo(b"{").unwrap_err(), "unexpected end of JSON input");
}
