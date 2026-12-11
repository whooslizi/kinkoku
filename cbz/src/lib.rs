//! Writes chapters as CBZ archives with a ComicInfo.xml.

pub mod zip;

use std::fs;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

const MAX_NAME_BYTES: usize = 200;

fn pop_char(s: &mut String) {
    s.pop();
}

/// Makes a FAT32-safe file name of at most 200 bytes.
pub fn sanitize(name: &str) -> String {
    let mut b = String::with_capacity(name.len());
    for r in name.chars() {
        match r {
            '\u{0}'..='\u{1f}' | '\u{7f}' | '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => b.push('_'),
            // Go's range over a string yields RuneError for U+FFFD and for invalid bytes alike.
            '\u{fffd}' => {}
            _ => b.push(r),
        }
    }
    let mut s = b.trim_matches([' ', '.']).to_string();
    while s.len() > MAX_NAME_BYTES {
        pop_char(&mut s);
        s.truncate(s.trim_end_matches([' ', '.']).len());
    }
    if s.is_empty() { "_".into() } else { s }
}

fn trim_bytes(s: &str, n: usize) -> String {
    let mut s = s.to_string();
    while s.len() > n {
        pop_char(&mut s);
    }
    s.trim_end_matches([' ', '.']).to_string()
}

/// "<NNN.N> - <Title>" (either part may be missing), without the extension.
pub fn chapter_name(number: Option<f32>, title: &str, key: &str) -> String {
    let mut parts = Vec::new();
    if let Some(n) = number {
        parts.push(format!("{:05.1}", n as f64));
    }
    if !title.is_empty() {
        parts.push(title.to_string());
    }
    if parts.is_empty() {
        parts.push(key.to_string());
    }
    // leave room for a " [xxxxxx]" collision suffix and ".cbz"
    trim_bytes(&sanitize(&parts.join(" - ")), MAX_NAME_BYTES - 14)
}

/// chapter_name prefixed with the manga title, for downloads saved without manga folders. The
/// title is shortened first so the chapter part always survives.
pub fn flat_name(manga: &str, number: Option<f32>, title: &str, key: &str) -> String {
    let m = trim_bytes(&sanitize(manga), MAX_NAME_BYTES / 2);
    trim_bytes(&sanitize(&format!("{m} - {}", chapter_name(number, title, key))), MAX_NAME_BYTES - 14)
}

/// A chapter number without trailing zeros ("12", "12.5").
pub fn format_number(n: Option<f32>) -> String {
    n.map(|n| format!("{n}")).unwrap_or_default()
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct ComicInfo {
    pub series: String,
    pub number: String,
    pub title: String,
    pub page_count: usize,
    pub web: String,
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("&#34;"),
            '\'' => o.push_str("&#39;"),
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\t' => o.push_str("&#x9;"),
            '\n' => o.push_str("&#xA;"),
            '\r' => o.push_str("&#xD;"),
            '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}' => o.push(c),
            _ => o.push('\u{fffd}'),
        }
    }
    o
}

impl ComicInfo {
    /// The document Go's encoding/xml wrote (header, two-space indent, omitempty fields).
    pub fn xml(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ComicInfo>\n");
        s += &format!("  <Series>{}</Series>\n", xml_escape(&self.series));
        if !self.number.is_empty() {
            s += &format!("  <Number>{}</Number>\n", xml_escape(&self.number));
        }
        if !self.title.is_empty() {
            s += &format!("  <Title>{}</Title>\n", xml_escape(&self.title));
        }
        s += &format!("  <PageCount>{}</PageCount>\n", self.page_count);
        if !self.web.is_empty() {
            s += &format!("  <Web>{}</Web>\n", xml_escape(&self.web));
        }
        s + "</ComicInfo>"
    }
}

/// Builds path+".tmp" and renames it to path on close.
pub struct Writer {
    path: PathBuf,
    tmp: PathBuf,
    z: Option<zip::ZipWriter<BufWriter<fs::File>>>,
    pages: usize,
}

pub fn tmp_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".tmp");
    PathBuf::from(p)
}

impl Writer {
    pub fn create(path: &Path) -> io::Result<Writer> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = tmp_path(path);
        let f = fs::File::create(&tmp)?;
        Ok(Writer { path: path.to_path_buf(), tmp, z: Some(zip::ZipWriter::new(BufWriter::with_capacity(256 << 10, f))), pages: 0 })
    }

    pub fn tmp(&self) -> &Path {
        &self.tmp
    }

    pub fn add_page(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.pages += 1;
        self.z.as_mut().expect("writer is open").add(name, data, false)
    }

    pub fn pages(&self) -> usize {
        self.pages
    }

    /// Writes ComicInfo.xml, syncs and renames into place, returning the final size.
    pub fn close(mut self, mut info: ComicInfo) -> io::Result<u64> {
        info.page_count = self.pages;
        let mut z = self.z.take().expect("writer is open");
        let res = (|| {
            z.add("ComicInfo.xml", info.xml().as_bytes(), true)?;
            let f = z.finish()?.into_inner().map_err(|e| e.into_error())?;
            f.sync_all()
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&self.tmp);
            return Err(e);
        }
        let size = fs::metadata(&self.tmp)?.len();
        fs::rename(&self.tmp, &self.path)?;
        Ok(size)
    }

    pub fn abort(mut self) {
        self.z.take();
        let _ = fs::remove_file(&self.tmp);
    }
}

#[cfg(test)]
mod tests;
