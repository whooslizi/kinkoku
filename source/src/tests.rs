use super::*;
use kinkoku_abi::{Client, Headers};

/// Serves synthetic pages for the TCB Scans source, whatever the host.
struct FakeSite;

const PROJECTS: &str = r#"<div class="bg-card border border-border rounded p-3 mb-3">
		<img class="w-24 h-24 object-cover rounded-lg" src="https://cdn/op.png">
		<a class="mb-3 text-white text-lg font-bold" href="/mangas/5/one-piece">One Piece</a></div>
	<div class="bg-card border border-border rounded p-3 mb-3">
		<a class="mb-3 text-white text-lg font-bold" href="/mangas/6/jujutsu">Jujutsu Kaisen</a></div>"#;

const MANGA: &str = r#"<div class="order-1 bg-card border border-border rounded py-3">
		<div class="flex items-center justify-center"><img src="https://cdn/cover.png"></div>
		<h1 class="my-3 font-bold text-3xl">One Piece</h1><p class="leading-6 my-3">Pirates.</p></div>
	<a class="bg-card border border-border rounded p-3 mb-3" href="/chapters/2/op-2">
		<div class="text-lg font-bold">One Piece Chapter 1101.5</div><div class="text-gray-500">Two</div></a>
	<a class="bg-card border border-border rounded p-3 mb-3" href="/chapters/1/op-1">
		<div class="text-lg font-bold">One Piece Chapter 1100</div><div class="text-gray-500">One</div></a>"#;

const CHAPTER: &str = r#"<div class="flex flex-col items-center justify-center">
		<picture><img src="https://cdn/1.png"></picture><picture><img src="https://cdn/2.png"></picture></div>"#;

impl Client for FakeSite {
    fn send(&self, r: &mut Request) {
        let u = kinkoku_store::url::Url::parse(&r.url).unwrap();
        let (code, body) = match u.path.as_str() {
            "/projects" => (200, PROJECTS),
            "/mangas/5/one-piece" => (200, MANGA),
            "/chapters/1/op-1" => (200, CHAPTER),
            _ => (404, "not found"),
        };
        r.status = code;
        r.final_url = r.url.clone();
        r.resp_headers = Some(Headers::default());
        r.data = Some(body.as_bytes().to_vec());
    }
}

fn tempdir() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("kinkoku-src-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Unpacks the test .aix (Payload/*) into a fresh directory.
pub fn unpack_tcb() -> PathBuf {
    let aix = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/en.tcbscans.aix")).unwrap();
    let z = kinkoku_cbz::zip::ZipReader::new(&aix).unwrap();
    let dir = tempdir().join("en.tcbscans");
    std::fs::create_dir_all(&dir).unwrap();
    for f in &z.files {
        if let Some(name) = f.name.strip_prefix("Payload/")
            && !name.is_empty()
            && !f.is_dir()
        {
            std::fs::write(dir.join(name), z.read(f, 32 << 20).unwrap()).unwrap();
        }
    }
    dir
}

fn open_tcb() -> Source {
    let dir = unpack_tcb();
    assert!(unsupported(&dir).unwrap().is_empty());
    Source::open(&dir, Arc::new(Net::new(Arc::new(FakeSite)))).unwrap()
}

#[test]
fn load_source() {
    let s = open_tcb();
    assert_eq!((s.info.info.id.as_str(), s.info.info.name.as_str()), ("en.tcbscans", "TCB Scans"));
    assert!(s.has("get_search_manga_list") && !s.has("get_home"), "feature detection by exports is wrong");
}

#[test]
fn search_manga_pages() {
    let s = open_tcb();
    let res = s.search("piece", 1, &[]).unwrap();
    assert_eq!(res.entries.len(), 1);
    assert_eq!((res.entries[0].key.as_str(), res.entries[0].cover.as_str(), res.has_next_page), ("/mangas/5/one-piece", "https://cdn/op.png", false));
    let f = FilterValue { kind: "text".into(), id: "author".into(), value: "x".into(), ..Default::default() };
    assert_eq!(s.search("", 1, &[f]).unwrap().entries.len(), 2);

    let m = s.manga_update(&Manga { key: "/mangas/5/one-piece".into(), ..Default::default() }, true, true).unwrap();
    let chs = m.chapters.clone().unwrap();
    assert_eq!((m.title.as_str(), m.description.as_str(), m.viewer, chs.len()), ("One Piece", "Pirates.", 2, 2));
    let c = &chs[1];
    assert_eq!((c.key.as_str(), c.title.as_str(), c.number), ("/chapters/1/op-1", "One", Some(1100.0)));
    assert_eq!(c.scanlators.as_ref().unwrap()[0], "TCB Scans");
    assert_eq!(chs[0].number, Some(1101.5));

    let pages = s.page_list(&m, c).unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!((pages[0].kind, pages[1].url.as_str()), (PAGE_URL, "https://cdn/2.png"));
    assert_eq!(s.host(|h| h.len()).unwrap(), 0, "descriptors leaked");
}

#[test]
fn source_error_message() {
    let s = open_tcb();
    // the details selector is missing, so the source returns AidokuError::message
    let err = s.manga_update(&Manga { key: "/chapters/1/op-1".into(), ..Default::default() }, true, false).unwrap_err();
    assert_eq!(err, "Unable to find manga details");
    let err = s.manga_list(&Listing { id: "x".into(), ..Default::default() }, 1).unwrap_err();
    assert!(err.contains("does not implement"), "{err}");
}

/// Same case as AidokuRunner's ModelCodingTests.testMangaCoding, plus a chapter.
#[test]
fn manga_coding() {
    let m = Manga {
        key: "1".into(),
        title: "Manga 1".into(),
        authors: Some(vec!["Author".into()]),
        description: "Description".into(),
        tags: Some(vec!["Tag".into()]),
        status: 1,
        content_rating: 1,
        viewer: 4,
        chapters: Some(vec![Chapter {
            key: "c1".into(),
            title: "Ch".into(),
            number: Some(12.5),
            date: Some(1700000000),
            scanlators: Some(vec![]),
            locked: true,
            ..Default::default()
        }]),
        ..Default::default()
    };
    let mut e = Enc::default();
    m.encode(&mut e);
    let mut d = Dec::new(&e.b);
    let got = Manga::decode(&mut d);
    assert!(d.err.is_none() && d.b.is_empty());
    assert_eq!(got, m);
}

#[test]
fn filter_encoding() {
    let mut e = Enc::default();
    FilterValue { kind: "sort".into(), id: "s".into(), index: 2, ascending: true, ..Default::default() }.encode(&mut e).unwrap();
    assert_eq!(e.b, [1, 1, b's', 4, 1]);
    assert!(FilterValue { kind: "bogus".into(), ..Default::default() }.encode(&mut e).is_err());
}
