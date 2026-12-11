use crate::{App, Args, Out, Res, out};
use kinkoku_abi::Request;
use kinkoku_store::json::Value;
use serde_json::json;
use std::path::{Path, PathBuf};

const RELEASES_URL: &str = "https://api.github.com/repos/whooslizi/kinkoku/releases/latest";

impl App {
    /// Reports the latest release; with --plugin <dir> it also installs it over that plugin folder.
    pub fn update(&self, a: &Args) -> Res<Out> {
        let rel: Value = self
            .get(RELEASES_URL)
            .and_then(|b| kinkoku_store::json::from_slice(&b).map_err(|e| e.to_string()))
            .map_err(|e| format!("checking for updates: {e}"))?;
        let tag = rel.get("tag_name").and_then(Value::as_str).unwrap_or("").to_string();
        let available = !tag.is_empty() && tag != crate::VERSION;
        let mut res = json!({"available": available, "current": crate::VERSION, "latest": tag});
        let dir = a.flag("plugin");
        if dir.is_empty() || !available {
            return out(&res);
        }
        if crate::ARCH.is_empty() {
            return Err("this is a dev build; install a release zip by hand".into());
        }
        let name = format!("kinkoku-{}.koplugin.zip", crate::ARCH);
        let mut url = "";
        for asset in rel.get("assets").and_then(Value::as_array).into_iter().flatten() {
            if asset.get("name").and_then(Value::as_str) == Some(&name) {
                url = asset.get("browser_download_url").and_then(Value::as_str).unwrap_or("");
            }
        }
        if url.is_empty() {
            return Err(format!("release {tag} has no {name}"));
        }
        install_plugin(&self.get(url)?, Path::new(dir))?;
        res["installed"] = Value::String(tag);
        out(&res)
    }

    fn get(&self, url: &str) -> Res<Vec<u8>> {
        let mut r = Request::get(url);
        kinkoku_abi::Client::send(&*self.client, &mut r);
        if let Some(e) = r.err {
            return Err(e);
        }
        if r.status != 200 {
            return Err(format!("{url}: HTTP {}", r.status));
        }
        Ok(r.data.unwrap_or_default())
    }
}

/// filepath.IsLocal on Unix.
fn is_local(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && {
        let mut depth = 0i32;
        p.split('/').all(|c| {
            match c {
                "" | "." => {}
                ".." => depth -= 1,
                _ => depth += 1,
            }
            depth >= 0
        })
    }
}

/// Writes every kinkoku.koplugin/* file of the zip into dir, each via tmp + rename.
pub fn install_plugin(b: &[u8], dir: &Path) -> Res<()> {
    let z = kinkoku_cbz::zip::ZipReader::new(b).map_err(|e| e.to_string())?;
    let mut n = 0;
    for f in &z.files {
        let Some(rel) = f.name.strip_prefix("kinkoku.koplugin/") else { continue };
        if f.is_dir() || !is_local(rel) {
            continue;
        }
        // The running binary can't safely be replaced (on the Kindle it can crash mid-update):
        // leave it as kinkoku.new for the plugin to swap in before the next run.
        let data = z.read(f, u64::MAX).map_err(|e| e.to_string())?;
        extract(&data, f.mode, &dir.join(rel), rel.starts_with("bin/"))?;
        n += 1;
    }
    if n == 0 {
        return Err("update zip has no kinkoku.koplugin folder".into());
    }
    Ok(())
}

fn extract(data: &[u8], mode: u32, path: &Path, stage_only: bool) -> Res<()> {
    let io = |op: &str, p: &Path, e: std::io::Error| kinkoku_source::io_err(op, p, &e);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io("mkdir", parent, e))?;
    }
    let mut tmp: PathBuf = path.into();
    tmp.as_mut_os_string().push(".new");
    let res = std::fs::write(&tmp, data).map_err(|e| io("open", &tmp, e)).and_then(|_| {
        // Go's zip mode: Unix bits when the zip has them, else 0666; FAT32 refuses chmod.
        use std::os::unix::fs::PermissionsExt;
        let perm = if mode == 0 { 0o666 } else { mode & 0o777 };
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(perm | 0o644));
        if stage_only { Ok(()) } else { std::fs::rename(&tmp, path).map_err(|e| format!("rename {} {}: {e}", tmp.display(), path.display())) }
    });
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}
