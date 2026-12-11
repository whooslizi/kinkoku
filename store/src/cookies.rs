use crate::json::{is_false, is_zero, null_default};
use crate::url::Url;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cookie {
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(deserialize_with = "null_default")]
    pub value: String,
    /// Without leading dot; matches subdomains too.
    #[serde(deserialize_with = "null_default")]
    pub domain: String,
    #[serde(deserialize_with = "null_default")]
    pub path: String,
    /// Unix seconds, 0 = session.
    #[serde(skip_serializing_if = "is_zero", deserialize_with = "null_default")]
    pub expires: i64,
    #[serde(skip_serializing_if = "is_false", deserialize_with = "null_default")]
    pub secure: bool,
    #[serde(rename = "hostOnly", skip_serializing_if = "is_false", deserialize_with = "null_default")]
    pub host_only: bool,
}

/// A cookie from a Set-Cookie header, as Go's net/http parses it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// Unix seconds, 0 when absent.
    pub expires: i64,
    /// 0 = unset, <0 = delete now, >0 = seconds.
    pub max_age: i64,
    pub secure: bool,
}

struct State {
    cookies: Vec<Cookie>,
    dirty: bool,
}

/// A small persistent cookie jar backed by <data>/cookies.json.
pub struct Jar {
    path: PathBuf,
    state: Mutex<State>,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Jar {
    pub fn load(data_dir: &Path) -> crate::Result<Jar> {
        let path = data_dir.join("cookies.json");
        let mut cookies: Option<Vec<Cookie>> = None;
        crate::read_json(&path, &mut cookies)?;
        Ok(Jar { path, state: Mutex::new(State { cookies: cookies.unwrap_or_default(), dirty: false }) })
    }

    pub fn save(&self) -> io::Result<()> {
        let mut st = self.state.lock().unwrap();
        if !st.dirty {
            return Ok(());
        }
        st.dirty = false;
        let now = now();
        let live: Vec<&Cookie> = st.cookies.iter().filter(|c| c.expires == 0 || c.expires > now).collect();
        crate::write_json(&self.path, &live)
    }

    pub fn clear(&self) -> io::Result<()> {
        {
            let mut st = self.state.lock().unwrap();
            st.cookies.clear();
            st.dirty = true;
        }
        self.save()
    }

    pub fn add(&self, mut c: Cookie) {
        c.domain = c.domain.to_lowercase();
        if let Some(d) = c.domain.strip_prefix('.') {
            c.domain = d.to_string();
        }
        if c.path.is_empty() {
            c.path = "/".into();
        }
        let mut st = self.state.lock().unwrap();
        st.dirty = true;
        match st.cookies.iter_mut().find(|o| o.name == c.name && o.domain == c.domain && o.path == c.path) {
            Some(o) => *o = c,
            None => st.cookies.push(c),
        }
    }

    pub fn set_cookies(&self, u: &Url, cs: &[SetCookie]) {
        for c in cs {
            let mut nc =
                Cookie { name: c.name.clone(), value: c.value.clone(), domain: c.domain.clone(), path: c.path.clone(), secure: c.secure, ..Default::default() };
            if nc.domain.is_empty() {
                nc.domain = u.hostname().to_string();
                nc.host_only = true;
            }
            nc.expires = if c.max_age < 0 {
                1 // already expired; save drops it
            } else if c.max_age > 0 {
                now() + c.max_age
            } else {
                c.expires
            };
            self.add(nc);
        }
    }

    /// The name/value pairs to send to u.
    pub fn cookies(&self, u: &Url) -> Vec<(String, String)> {
        let st = self.state.lock().unwrap();
        // GO-COMPAT: Go lowercases with Unicode rules; hosts are ASCII in practice.
        let host = u.hostname().to_lowercase();
        let path = if u.path.is_empty() { "/" } else { &u.path };
        let now = now();
        st.cookies
            .iter()
            .filter(|c| {
                let domain_ok = host == c.domain || (!c.host_only && host.ends_with(&format!(".{}", c.domain)));
                domain_ok && path.starts_with(&c.path) && !(c.secure && u.scheme != "https") && !(c.expires != 0 && c.expires <= now)
            })
            .map(|c| (c.name.clone(), c.value.clone()))
            .collect()
    }

    /// Adds every cookie from a Netscape cookies.txt and returns how many it read.
    pub fn import_netscape(&self, r: impl BufRead) -> io::Result<usize> {
        let mut n = 0;
        for line in r.split(b'\n') {
            let mut line = line?;
            if line.len() > 1024 * 1024 {
                return Err(io::Error::other("bufio.Scanner: token too long"));
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 7 {
                continue;
            }
            self.add(Cookie {
                domain: f[0].into(),
                host_only: !f[1].eq_ignore_ascii_case("TRUE"),
                path: f[2].into(),
                secure: f[3].eq_ignore_ascii_case("TRUE"),
                expires: f[4].parse().unwrap_or(0),
                name: f[5].into(),
                value: f[6..].join("\t"),
            });
            n += 1;
        }
        Ok(n)
    }
}
