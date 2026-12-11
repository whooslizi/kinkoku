//! <data>/logs/crash.log (panics) and error.log (failed commands), each rotated past 1 MiB.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MAX_LOG: u64 = 1 << 20;

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn start(data: &Path) {
    let _ = DIR.set(data.join("logs"));
    drop(open("crash.log"));
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(mut f) = open("crash.log") {
            let _ = writeln!(f, "{} {} {}: {info}", now(), crate::VERSION, crate::ARCH);
        }
        default(info);
    }));
}

/// Appends a failed command to error.log.
pub fn error(argv: &[String], err: &str) {
    if DIR.get().is_none() || err == "cancelled" {
        return;
    }
    if let Some(mut f) = open("error.log") {
        let _ = writeln!(f, "{} {} {} kinkoku {}: {err}", now(), crate::VERSION, crate::ARCH, argv.join(" "));
    }
}

/// time.Now().Format(time.RFC3339)
fn now() -> String {
    let t = chrono::Local::now();
    if t.offset().local_minus_utc() == 0 { t.format("%Y-%m-%dT%H:%M:%SZ").to_string() } else { t.format("%Y-%m-%dT%H:%M:%S%:z").to_string() }
}

/// Opens a log for appending, starting over once it passes MAX_LOG (the old one is kept as .1).
fn open(name: &str) -> Option<std::fs::File> {
    let dir = DIR.get()?;
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(name);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let mut old = path.clone().into_os_string();
        old.push(".1");
        let _ = std::fs::rename(&path, old);
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
}
