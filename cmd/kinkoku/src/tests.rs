use super::*;
use download::clean;
use kinkoku_store::Entry;

fn tempdir() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("kinkoku-cmd-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn app(data: &Path) -> App {
    let jar = Arc::new(Jar::load(data).unwrap());
    let client = Arc::new(HttpClient::new(data, jar.clone()));
    App { repos: Manager { data: data.into(), client: client.clone() }, data: data.into(), jar, client }
}

fn args(pos: &[&str], flags: &[(&str, &str)]) -> Args {
    Args { pos: pos.iter().map(|s| s.to_string()).collect(), flags: flags.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
}

#[test]
fn move_all() {
    let (from, to, data) = (tempdir(), tempdir().join("new"), tempdir());
    write(&from.join("A/001.0.cbz"), "chapter one");
    write(&from.join("A/cover.jpg"), "cover");
    write(&to.join("B/002.0.cbz"), "already moved"); // interrupted earlier run
    let mut ix = Index::load(&data).unwrap();
    for (m, k, rel) in [("a", "1", "A/001.0.cbz"), ("b", "2", "B/002.0.cbz"), ("c", "3", "C/missing.cbz"), ("d", "4", "../escape.cbz")] {
        ix.put(Entry { source: "s".into(), manga_key: m.into(), chapter_key: k.into(), rel_path: rel.into(), ..Default::default() });
    }
    ix.save().unwrap();
    let x = app(&data);
    let (f, t) = (from.to_str().unwrap(), to.to_str().unwrap());
    let res: Value = serde_json::from_str(x.index("move", &args(&["move", f, t], &[])).unwrap().get()).unwrap();
    assert_eq!((res["moved"].as_u64(), res["failed"].as_array().map(Vec::len)), (Some(2), Some(2)), "{res}");
    assert_eq!(std::fs::read_to_string(to.join("A/001.0.cbz")).unwrap(), "chapter one");
    assert!(to.join("A/cover.jpg").exists(), "cover not moved");
    assert!(!from.join("A").exists(), "empty source folder left behind");
    let same = format!("{t}/");
    assert!(x.index("move", &args(&["move", t, &same], &[])).is_err(), "same folder must be rejected");
}

#[test]
fn parse_args_flags() {
    let input: Vec<String> = ["download", "s", "m", "c1", "--out", "/x", "--eink", "c2", "--maxw=800"].iter().map(|s| s.to_string()).collect();
    let a = parse_args(&input).unwrap();
    assert_eq!(a.pos, ["download", "s", "m", "c1", "c2"]);
    assert_eq!((a.flag("out"), a.flag("eink"), a.flag("maxw")), ("/x", "true", "800"));
    assert_eq!(parse_args(&["search".into(), "--page".into()]).err().unwrap(), "--page needs a value");
    assert_eq!(args(&[], &[("page", "x")]).int("page", 1).unwrap_err(), "--page: strconv.Atoi: parsing \"x\": invalid syntax");
}

#[test]
fn index_rm_keeps_flat_folder() {
    let (data, folder) = (tempdir(), tempdir());
    write(&folder.join("A - 001.0.cbz"), "x");
    let mut ix = Index::load(&data).unwrap();
    ix.put(Entry { source: "s".into(), manga_key: "a".into(), chapter_key: "1".into(), rel_path: "A - 001.0.cbz".into(), ..Default::default() });
    ix.save().unwrap();
    app(&data).index("rm", &args(&["rm", "A - 001.0.cbz"], &[("out", folder.to_str().unwrap())])).unwrap();
    assert!(folder.exists(), "download folder was removed with its last chapter");
    assert!(!folder.join("A - 001.0.cbz").exists());
}

#[test]
fn install_plugin() {
    let mut z = kinkoku_cbz::zip::ZipWriter::new(Vec::new());
    z.add_with_mode("kinkoku.koplugin/main.lua", b"new lua", true, 0o644).unwrap();
    z.add_with_mode("kinkoku.koplugin/bin/armv7/kinkoku", b"bin", true, 0o755).unwrap();
    z.add_with_mode("kinkoku.koplugin/../evil", b"x", true, 0o644).unwrap();
    z.add_with_mode("other/file", b"x", true, 0o644).unwrap();
    let zip = z.finish().unwrap();
    let root = tempdir();
    let dir = root.join("kinkoku.koplugin");
    write(&dir.join("main.lua"), "old");
    update::install_plugin(&zip, &dir).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("main.lua")).unwrap(), "new lua");
    assert!(!dir.join("bin/armv7/kinkoku").exists(), "the running binary must not be replaced");
    use std::os::unix::fs::PermissionsExt;
    assert!(std::fs::metadata(dir.join("bin/armv7/kinkoku.new")).unwrap().permissions().mode() & 0o100 != 0);
    assert!(!root.join("evil").exists() && !dir.join("other").exists());
    assert!(update::install_plugin(b"not a zip", &dir).is_err(), "bad zip accepted");
}

#[test]
fn clean_matches_go() {
    for (in_, want) in [("", "."), ("a/../..", ".."), ("/../a", "/a"), ("a//b/./c/", "a/b/c"), ("../x.cbz", "../x.cbz"), ("/x/", "/x"), ("a/..", ".")] {
        assert_eq!(clean(in_), want, "{in_}");
    }
}

/// Live test against the Aidoku Community repo: cargo test -p kinkoku -- --ignored
/// Run it where these sites are reachable (some ISPs block manga hosts).
#[test]
#[ignore]
fn e2e() {
    let (data, folder) = (tempdir(), tempdir());
    let cli = |argv: &[&str]| -> Value {
        let mut a = vec!["--data".to_string(), data.to_string_lossy().into_owned()];
        a.extend(argv.iter().map(|s| s.to_string()));
        let out = run(&a).unwrap_or_else(|e| panic!("kinkoku {argv:?}: {e}")).unwrap();
        serde_json::from_str(out.get()).unwrap()
    };
    cli(&["repo", "add", "https://aidoku-community.github.io/sources/"]);
    for (id, query) in [("en.tcbscans", "one piece"), ("en.weebcentral", "berserk"), ("en.kingofshojo", "love")] {
        let r = cli(&["repo", "install", id]);
        assert_eq!(r["supported"], true, "install {id}: {r}");
        let res = cli(&["search", id, query]);
        let key = res["entries"][0]["key"].as_str().unwrap_or_else(|| panic!("no search results: {res}")).to_string();
        let m = cli(&["manga", id, &key]);
        let chapters = m["manga"]["chapters"].as_array().filter(|c| !c.is_empty()).unwrap_or_else(|| panic!("no chapters for {key}"));
        let ch_key = chapters.iter().find(|c| c["locked"] != true).and_then(|c| c["key"].as_str()).unwrap().to_string();
        let f = folder.to_str().unwrap();
        let dl = cli(&["download", id, &key, &ch_key, "--out", f, "--eink"]);
        let ch = &dl["chapters"][0];
        assert!(ch.get("error").is_none(), "download: {ch}");
        let cbz = std::fs::read(folder.join(ch["relPath"].as_str().unwrap())).unwrap();
        assert!(kinkoku_cbz::zip::ZipReader::new(&cbz).unwrap().files.len() >= 2);
        // resume: a second run skips the indexed chapter
        let again = cli(&["download", id, &key, &ch_key, "--out", f]);
        assert_eq!(again["chapters"][0]["skipped"], true, "second download was not skipped");
    }
    for d in std::fs::read_dir(&folder).unwrap().flatten() {
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            assert!(!f.file_name().to_string_lossy().ends_with(".tmp"), "temp file left: {:?}", f.path());
        }
    }
}
