use super::*;

fn tmp() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("kinkoku-cbz-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn test_sanitize() {
    for (i, want) in [
        (r#"Re:Zero / Part 1?"#, "Re_Zero _ Part 1_"),
        ("  .hidden.  ", "hidden"),
        ("tab\there", "tab_here"),
        (r#"a<b>c"d|e*f\g"#, "a_b_c_d_e_f_g"),
        ("", "_"),
        ("...", "_"),
        ("Tiếng Việt", "Tiếng Việt"),
    ] {
        assert_eq!(sanitize(i), want, "{i:?}");
    }
    let got = sanitize(&"あ".repeat(100)); // 300 bytes
    assert!(got.len() <= 200, "{} bytes", got.len());
}

#[test]
fn test_chapter_name() {
    assert_eq!(chapter_name(Some(12.5), "The End?", "k"), "012.5 - The End_");
    assert_eq!(chapter_name(None, "", "key/1"), "key_1");
    assert_eq!(chapter_name(Some(1100.0), "", "k"), "1100.0");
    assert_eq!(chapter_name(Some(-1.0), "", "k"), "-01.0");
    assert_eq!(format_number(Some(12.5)), "12.5");
    assert_eq!(format_number(Some(12.0)), "12");
}

#[test]
fn writer_atomic_with_comic_info() {
    let path = tmp().join("m").join("001.0 - x.cbz");
    let mut w = Writer::create(&path).unwrap();
    w.add_page("001.png", b"one").unwrap();
    assert!(!path.exists(), "final file must not exist before close");
    w.add_page("002.png", b"two").unwrap();
    let size = w.close(ComicInfo { series: "S & T".into(), number: "1".into(), title: "x".into(), web: "https://e/1".into(), ..Default::default() }).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), size);
    assert!(!tmp_path(&path).exists(), ".tmp left behind");
    let data = fs::read(&path).unwrap();
    let z = zip::ZipReader::new(&data).unwrap();
    let names: Vec<_> = z.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["001.png", "002.png", "ComicInfo.xml"]);
    assert_eq!(z.files[0].method, 0, "pages are stored");
    assert_eq!(z.read(&z.files[1], 1 << 20).unwrap(), b"two");
    let xml = String::from_utf8(z.read(&z.files[2], 1 << 20).unwrap()).unwrap();
    assert_eq!(
        xml,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ComicInfo>\n  <Series>S &amp; T</Series>\n  <Number>1</Number>\n  <Title>x</Title>\n  <PageCount>2</PageCount>\n  <Web>https://e/1</Web>\n</ComicInfo>"
    );
}

#[test]
fn abort_removes_temp() {
    let dir = tmp();
    let mut w = Writer::create(&dir.join("c.cbz")).unwrap();
    w.add_page("001.png", b"x").unwrap();
    w.abort();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn test_flat_name() {
    assert_eq!(flat_name("One: Piece", Some(12.5), "Romance Dawn", "k"), "One_ Piece - 012.5 - Romance Dawn");
    let got = flat_name(&"Long title ".repeat(40), Some(12.5), "", "k");
    assert!(got.ends_with(" - 012.5") && got.len() <= MAX_NAME_BYTES - 14, "{got:?}");
}

#[test]
fn dos_date_is_today() {
    use chrono::Datelike;
    let mut z = crate::zip::ZipWriter::new(Vec::new());
    z.add("a", b"x", false).unwrap();
    let b = z.finish().unwrap();
    let p = b.windows(4).position(|w| w == [0x50, 0x4b, 1, 2]).unwrap();
    let d = u16::from_le_bytes([b[p + 14], b[p + 15]]) as u32;
    let now = chrono::Local::now();
    assert_eq!((d & 31, (d >> 5) & 15, (d >> 9) + 1980), (now.day(), now.month(), now.year() as u32));
}
