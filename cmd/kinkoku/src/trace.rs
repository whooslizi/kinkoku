//! KINKOKU_TRACE=1: per-phase wall and CPU time, HTTP requests, connections and bytes, and peak
//! RSS on stderr. Lines start with "trace " so the plugin's progress reader skips them.

use kinkoku_abi::trace::{BYTES, CONNECTIONS, REQUESTS};
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KINKOKU_TRACE").is_ok_and(|v| !v.is_empty() && v != "0"))
}

fn rusage() -> libc::rusage {
    // SAFETY: getrusage only writes the struct it is given.
    unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        u
    }
}

fn cpu() -> (Duration, Duration) {
    let u = rusage();
    let d = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    (d(u.ru_utime), d(u.ru_stime))
}

fn counters() -> [u64; 3] {
    [REQUESTS.load(Relaxed), CONNECTIONS.load(Relaxed), BYTES.load(Relaxed)]
}

pub struct Phase {
    name: &'static str,
    wall: Instant,
    cpu: (Duration, Duration),
    net: [u64; 3],
}

impl Phase {
    pub fn start(name: &'static str) -> Phase {
        Phase { name, wall: Instant::now(), cpu: if enabled() { cpu() } else { Default::default() }, net: counters() }
    }

    pub fn end(self) {
        if !enabled() {
            return;
        }
        let (u, s) = cpu();
        let n = counters();
        eprintln!(
            "trace phase={} wall_ms={} user_ms={} sys_ms={} requests={} connections={} bytes={}",
            self.name,
            self.wall.elapsed().as_millis(),
            (u - self.cpu.0).as_millis(),
            (s - self.cpu.1).as_millis(),
            n[0] - self.net[0],
            n[1] - self.net[1],
            n[2] - self.net[2],
        );
    }
}

/// The whole process: CPU since exec and the peak resident set.
pub fn total() {
    if !enabled() {
        return;
    }
    let (u, s) = cpu();
    let n = counters();
    // ru_maxrss is in KiB on Linux, bytes on macOS
    let rss = rusage().ru_maxrss as u64;
    let rss_kb = if cfg!(target_os = "macos") { rss / 1024 } else { rss };
    eprintln!("trace total user_ms={} sys_ms={} requests={} connections={} bytes={} maxrss_kb={rss_kb}", u.as_millis(), s.as_millis(), n[0], n[1], n[2]);
}
