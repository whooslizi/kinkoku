//! The subset of Go's net/url that kinkoku's output depends on: Parse, String, ResolveReference,
//! Hostname. Resolved links end up in JSON (manga keys, covers), so they must match Go's form.

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Path,
    PathSegment,
    Host,
    Zone,
    UserPassword,
    QueryComponent,
    Fragment,
}

fn should_escape(c: u8, mode: Mode) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    if (mode == Mode::Host || mode == Mode::Zone)
        && matches!(c, b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'[' | b']' | b'<' | b'>' | b'"')
    {
        return false;
    }
    match c {
        b'-' | b'_' | b'.' | b'~' => return false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => match mode {
            Mode::Path => return c == b'?',
            Mode::PathSegment => return matches!(c, b'/' | b';' | b',' | b'?'),
            Mode::UserPassword => return matches!(c, b'@' | b'/' | b'?' | b':'),
            Mode::QueryComponent => return true,
            Mode::Fragment => return false,
            _ => {}
        },
        _ => {}
    }
    if mode == Mode::Fragment && matches!(c, b'!' | b'(' | b')' | b'*') {
        return false;
    }
    true
}

fn unhex(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => c - b'A' + 10,
    }
}

fn unescape(s: &str, mode: Mode) -> Result<String, String> {
    let b = s.as_bytes();
    let mut n = 0;
    let mut has_plus = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                n += 1;
                if i + 2 >= b.len() || !b[i + 1].is_ascii_hexdigit() || !b[i + 2].is_ascii_hexdigit() {
                    let end = (i + 3).min(b.len());
                    return Err(format!("invalid URL escape {:?}", String::from_utf8_lossy(&b[i..end])));
                }
                let esc = &s[i..i + 3];
                if mode == Mode::Host && unhex(b[i + 1]) < 8 && esc != "%25" {
                    return Err(format!("invalid URL escape {esc:?}"));
                }
                if mode == Mode::Zone {
                    let v = unhex(b[i + 1]) << 4 | unhex(b[i + 2]);
                    if esc != "%25" && v != b' ' && should_escape(v, Mode::Host) {
                        return Err(format!("invalid URL escape {esc:?}"));
                    }
                }
                i += 3;
            }
            b'+' => {
                has_plus = mode == Mode::QueryComponent;
                i += 1;
            }
            c => {
                if (mode == Mode::Host || mode == Mode::Zone) && c < 0x80 && should_escape(c, mode) {
                    return Err(format!("invalid character {:?} in host name", c as char));
                }
                i += 1;
            }
        }
    }
    if n == 0 && !has_plus {
        return Ok(s.to_string());
    }
    let mut t = Vec::with_capacity(b.len() - 2 * n);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                t.push(unhex(b[i + 1]) << 4 | unhex(b[i + 2]));
                i += 2;
            }
            b'+' if mode == Mode::QueryComponent => t.push(b' '),
            c => t.push(c),
        }
        i += 1;
    }
    // GO-COMPAT: Go strings may hold invalid UTF-8 after unescaping; Rust strings can't, so
    // such bytes become U+FFFD here.
    Ok(String::from_utf8_lossy(&t).into_owned())
}

fn escape(s: &str, mode: Mode) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut t = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c == b' ' && mode == Mode::QueryComponent {
            t.push('+');
        } else if should_escape(c, mode) {
            t.push('%');
            t.push(HEX[(c >> 4) as usize] as char);
            t.push(HEX[(c & 15) as usize] as char);
        } else {
            t.push(c as char);
        }
    }
    t
}

pub fn query_escape(s: &str) -> String {
    escape(s, Mode::QueryComponent)
}

pub fn path_escape(s: &str) -> String {
    escape(s, Mode::PathSegment)
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Url {
    pub scheme: String,
    pub opaque: String,
    pub user: Option<(String, Option<String>)>,
    pub host: String,
    pub path: String,
    pub raw_path: String,
    pub omit_host: bool,
    pub force_query: bool,
    pub raw_query: String,
    pub fragment: String,
    pub raw_fragment: String,
}

fn get_scheme(raw: &str) -> Result<(&str, &str), String> {
    for (i, c) in raw.bytes().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return Ok(("", raw));
                }
            }
            b':' => {
                if i == 0 {
                    return Err("missing protocol scheme".into());
                }
                return Ok((&raw[..i], &raw[i + 1..]));
            }
            _ => return Ok(("", raw)),
        }
    }
    Ok(("", raw))
}

fn valid_optional_port(port: &str) -> bool {
    port.is_empty() || (port.starts_with(':') && port[1..].bytes().all(|b| b.is_ascii_digit()))
}

fn valid_userinfo(s: &str) -> bool {
    s.chars().all(|r| {
        r.is_ascii_alphanumeric() || matches!(r, '-' | '.' | '_' | ':' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '=' | '%' | '@')
    })
}

fn parse_host(scheme: &str, host: &str) -> Result<String, String> {
    if let Some(open) = host.rfind('[') {
        if open > 0 {
            return Err("invalid IP-literal".into());
        }
        let close = host.rfind(']').ok_or("missing ']' in host")?;
        let colon_port = &host[close + 1..];
        if !valid_optional_port(colon_port) {
            return Err(format!("invalid port {colon_port:?} after host"));
        }
        let colon_port = unescape(colon_port, Mode::Host)?;
        let name = &host[1..close];
        let name = match name.find("%25") {
            Some(z) => unescape(&name[..z], Mode::Host)? + &unescape(&name[z..], Mode::Zone)?,
            None => unescape(name, Mode::Host)?,
        };
        let addr = name.split('%').next().unwrap_or("");
        if addr.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(format!("invalid host: ParseAddr({name:?})"));
        }
        return Ok(format!("[{name}]{colon_port}"));
    }
    if let Some(mut i) = host.find(':') {
        let last = host.rfind(':').unwrap_or(i);
        if last != i && scheme != "http" && scheme != "https" {
            i = last;
        }
        let colon_port = &host[i..];
        if !valid_optional_port(colon_port) {
            return Err(format!("invalid port {colon_port:?} after host"));
        }
    }
    unescape(host, Mode::Host)
}

impl Url {
    pub fn parse(raw: &str) -> Result<Url, String> {
        let (u, frag) = raw.split_once('#').unwrap_or((raw, ""));
        let mut url = parse(u).map_err(|e| format!("parse {u:?}: {e}"))?;
        if !frag.is_empty() {
            url.set_fragment(frag).map_err(|e| format!("parse {raw:?}: {e}"))?;
        }
        Ok(url)
    }

    fn set_path(&mut self, p: &str) -> Result<(), String> {
        self.path = unescape(p, Mode::Path)?;
        self.raw_path = if escape(&self.path, Mode::Path) == p { String::new() } else { p.to_string() };
        Ok(())
    }

    fn set_fragment(&mut self, f: &str) -> Result<(), String> {
        self.fragment = unescape(f, Mode::Fragment)?;
        self.raw_fragment = if escape(&self.fragment, Mode::Fragment) == f { String::new() } else { f.to_string() };
        Ok(())
    }

    pub fn escaped_path(&self) -> String {
        if !self.raw_path.is_empty() && valid_encoded(&self.raw_path, Mode::Path) && unescape(&self.raw_path, Mode::Path).as_deref() == Ok(self.path.as_str()) {
            return self.raw_path.clone();
        }
        if self.path == "*" {
            return "*".into();
        }
        escape(&self.path, Mode::Path)
    }

    fn escaped_fragment(&self) -> String {
        if !self.raw_fragment.is_empty()
            && valid_encoded(&self.raw_fragment, Mode::Fragment)
            && unescape(&self.raw_fragment, Mode::Fragment).as_deref() == Ok(self.fragment.as_str())
        {
            return self.raw_fragment.clone();
        }
        escape(&self.fragment, Mode::Fragment)
    }

    pub fn is_abs(&self) -> bool {
        !self.scheme.is_empty()
    }

    pub fn hostname(&self) -> &str {
        split_host_port(&self.host).0
    }

    pub fn port(&self) -> &str {
        split_host_port(&self.host).1
    }

    pub fn request_uri(&self) -> String {
        let mut r = self.opaque.clone();
        if r.is_empty() {
            r = self.escaped_path();
            if r.is_empty() {
                r = "/".into();
            }
        } else if r.starts_with("//") {
            r = format!("{}:{r}", self.scheme);
        }
        if self.force_query || !self.raw_query.is_empty() {
            r.push('?');
            r.push_str(&self.raw_query);
        }
        r
    }

    pub fn resolve_reference(&self, r: &Url) -> Url {
        let mut url = r.clone();
        if r.scheme.is_empty() {
            url.scheme = self.scheme.clone();
        }
        if !r.scheme.is_empty() || !r.host.is_empty() || r.user.is_some() {
            let _ = url.set_path(&resolve_path(&r.escaped_path(), ""));
            return url;
        }
        if !r.opaque.is_empty() {
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        if r.path.is_empty() && !r.force_query && r.raw_query.is_empty() {
            url.raw_query = self.raw_query.clone();
            if r.fragment.is_empty() {
                url.fragment = self.fragment.clone();
                url.raw_fragment = self.raw_fragment.clone();
            }
        }
        if r.path.is_empty() && !self.opaque.is_empty() {
            url.opaque = self.opaque.clone();
            url.user = None;
            url.host.clear();
            url.path.clear();
            return url;
        }
        url.host = self.host.clone();
        url.user = self.user.clone();
        let _ = url.set_path(&resolve_path(&self.escaped_path(), &r.escaped_path()));
        url
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut b = String::new();
        if !self.scheme.is_empty() {
            b.push_str(&self.scheme);
            b.push(':');
        }
        if !self.opaque.is_empty() {
            b.push_str(&self.opaque);
        } else {
            if (!self.scheme.is_empty() || !self.host.is_empty() || self.user.is_some()) && !(self.omit_host && self.host.is_empty() && self.user.is_none()) {
                if !self.host.is_empty() || !self.path.is_empty() || self.user.is_some() {
                    b.push_str("//");
                }
                if let Some((name, pass)) = &self.user {
                    b.push_str(&escape(name, Mode::UserPassword));
                    if let Some(p) = pass {
                        b.push(':');
                        b.push_str(&escape(p, Mode::UserPassword));
                    }
                    b.push('@');
                }
                if !self.host.is_empty() {
                    b.push_str(&escape(&self.host, Mode::Host));
                }
            }
            let mut path = self.escaped_path();
            if self.omit_host && self.host.is_empty() && self.user.is_none() && path.starts_with("//") {
                b.push_str("%2F");
                path.remove(0);
            }
            if !path.is_empty() && !path.starts_with('/') && !self.host.is_empty() {
                b.push('/');
            }
            if b.is_empty() && path.split('/').next().unwrap_or("").contains(':') {
                b.push_str("./");
            }
            b.push_str(&path);
        }
        if self.force_query || !self.raw_query.is_empty() {
            b.push('?');
            b.push_str(&self.raw_query);
        }
        if !self.fragment.is_empty() {
            b.push('#');
            b.push_str(&self.escaped_fragment());
        }
        f.write_str(&b)
    }
}

fn valid_encoded(s: &str, mode: Mode) -> bool {
    s.bytes().all(|c| {
        matches!(c, b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' | b'[' | b']' | b'%') || !should_escape(c, mode)
    })
}

fn split_host_port(hp: &str) -> (&str, &str) {
    let (mut host, mut port) = (hp, "");
    if let Some(c) = hp.rfind(':')
        && valid_optional_port(&hp[c..])
    {
        (host, port) = (&hp[..c], &hp[c + 1..]);
    }
    if host.starts_with('[') && host.ends_with(']') && host.len() >= 2 {
        host = &host[1..host.len() - 1];
    }
    (host, port)
}

fn parse(raw: &str) -> Result<Url, String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("net/url: invalid control character in URL".into());
    }
    let mut url = Url::default();
    if raw == "*" {
        url.path = "*".into();
        return Ok(url);
    }
    let (scheme, rest) = get_scheme(raw)?;
    url.scheme = scheme.to_ascii_lowercase();
    let mut rest = rest.to_string();
    if rest.ends_with('?') && rest.matches('?').count() == 1 {
        url.force_query = true;
        rest.pop();
    } else if let Some((r, q)) = rest.split_once('?') {
        url.raw_query = q.to_string();
        rest = r.to_string();
    }
    if !rest.starts_with('/') {
        if !url.scheme.is_empty() {
            url.opaque = rest;
            return Ok(url);
        }
        if rest.split('/').next().unwrap_or("").contains(':') {
            return Err("first path segment in URL cannot contain colon".into());
        }
    }
    if (!url.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
        let (authority, r) = match rest[2..].find('/') {
            Some(i) => (rest[2..2 + i].to_string(), rest[2 + i..].to_string()),
            None => (rest[2..].to_string(), String::new()),
        };
        rest = r;
        let host_part = match authority.rfind('@') {
            Some(i) => &authority[i + 1..],
            None => &authority[..],
        };
        url.host = parse_host(&url.scheme, host_part)?;
        if let Some(i) = authority.rfind('@') {
            let info = &authority[..i];
            if !valid_userinfo(info) {
                return Err("net/url: invalid userinfo".into());
            }
            url.user = Some(match info.split_once(':') {
                None => (unescape(info, Mode::UserPassword)?, None),
                Some((u, p)) => (unescape(u, Mode::UserPassword)?, Some(unescape(p, Mode::UserPassword)?)),
            });
        }
    } else if !url.scheme.is_empty() && rest.starts_with('/') {
        url.omit_host = true;
    }
    url.set_path(&rest)?;
    Ok(url)
}

fn resolve_path(base: &str, r: &str) -> String {
    let full = if r.is_empty() {
        base.to_string()
    } else if !r.starts_with('/') {
        let i = base.rfind('/').map_or(0, |i| i + 1);
        format!("{}{r}", &base[..i])
    } else {
        r.to_string()
    };
    if full.is_empty() {
        return String::new();
    }
    let mut dst = String::with_capacity(full.len() + 1);
    dst.push('/');
    let mut first = true;
    let mut elem = "";
    for e in full.split('/') {
        elem = e;
        match e {
            "." => first = false,
            ".." => {
                match dst[1..].rfind('/') {
                    Some(i) => dst.truncate(i + 1),
                    None => dst.truncate(1),
                }
                first = dst.len() == 1;
            }
            _ => {
                if !first {
                    dst.push('/');
                }
                dst.push_str(e);
                first = false;
            }
        }
    }
    if elem == "." || elem == ".." {
        dst.push('/');
    }
    if dst.len() > 1 && dst.as_bytes()[1] == b'/' {
        return dst[1..].to_string();
    }
    dst
}

/// What Go's html helpers do with a link: url.Parse, then ResolveReference against base unless
/// it's already absolute; "" when either fails or base isn't absolute.
pub fn resolve(base: &str, r: &str) -> String {
    let Ok(r) = Url::parse(r.trim_matches(|c: char| c.is_whitespace())) else {
        return String::new();
    };
    if r.is_abs() {
        return r.to_string();
    }
    match Url::parse(base) {
        Ok(b) if b.is_abs() => b.resolve_reference(&r).to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_vectors() {
        let cases = [
            ("https://example.com/sub/", "page/2", "https://example.com/sub/page/2"),
            ("https://a.com/b/c", "../d", "https://a.com/d"),
            ("https://a.com/b/c", "../../../d", "https://a.com/d"),
            ("https://a.com/b/c?q=1", "?x=2", "https://a.com/b/c?x=2"),
            ("https://a.com/b/c", "//cdn.x/y", "https://cdn.x/y"),
            ("https://a.com/b/c", "/x y", "https://a.com/x%20y"),
            ("https://a.com/b/c", "/caf\u{e9}", "https://a.com/caf%C3%A9"),
            ("https://a.com/b/c", "/a%2Fb", "https://a.com/a%2Fb"),
            ("https://a.com/b/c", "#frag", "https://a.com/b/c#frag"),
            ("https://a.com/b/", ".", "https://a.com/b/"),
            ("https://a.com", "x", "https://a.com/x"),
            ("https://a.com/b/c", "mailto:x@y", "mailto:x@y"),
            ("https://a.com/b/c", "/q?a b", "https://a.com/q?a b"),
        ];
        for (base, r, want) in cases {
            assert_eq!(resolve(base, r), want, "{base} + {r}");
        }
        assert_eq!(resolve("not absolute", "x"), "");
        assert_eq!(resolve("https://a.com/", "http://[::1"), "");
        let u = Url::parse("https://user:pw@Example.com:8080/p?q").unwrap();
        assert_eq!((u.hostname(), u.port(), u.request_uri().as_str()), ("Example.com", "8080", "/p?q"));
        assert!(Url::parse("ht tp://x").is_err());
        assert!(Url::parse("a:b/c").unwrap().opaque == "b/c");
        assert!(Url::parse("x\ny").is_err());
    }
}
