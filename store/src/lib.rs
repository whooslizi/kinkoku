//! kinkoku's state as plain files written atomically (tmp + rename), plus the pieces of Go's
//! standard library whose exact output the on-disk and JSON formats depend on.

pub mod cookies;
pub mod index;
pub mod json;
pub mod url;

pub use cookies::{Cookie, Jar};
pub use index::{Entry, Index};

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

static TMP: AtomicU64 = AtomicU64::new(0);

/// Writes b to path via a temp file in the same directory, then renames it.
pub fn write_atomic(path: &Path, b: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let n = TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp{}{n}", std::process::id()));
    let res = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(b)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Writes v as indented JSON, byte for byte what Go's json.MarshalIndent(v, "", "  ") wrote.
pub fn write_json<T: serde::Serialize + ?Sized>(path: &Path, v: &T) -> io::Result<()> {
    write_atomic(path, &json::to_vec_indent(v)?)
}

/// Decodes path into v; a missing file leaves v untouched and is not an error.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path, v: &mut T) -> Result<()> {
    let b = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    *v = json::from_slice(&b)?;
    Ok(())
}

#[cfg(test)]
mod tests;
