//! jsoup-style text extraction and Go x/net/html rendering, escaping and unescaping.

use super::dom::{Data, Dom, Id};

const BLOCK_TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "frameset",
    "script",
    "noscript",
    "style",
    "meta",
    "link",
    "title",
    "frame",
    "noframes",
    "section",
    "nav",
    "aside",
    "hgroup",
    "header",
    "footer",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "pre",
    "div",
    "blockquote",
    "hr",
    "address",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "ins",
    "del",
    "dl",
    "dt",
    "dd",
    "li",
    "table",
    "caption",
    "thead",
    "tfoot",
    "tbody",
    "colgroup",
    "col",
    "tr",
    "th",
    "td",
    "video",
    "audio",
    "canvas",
    "details",
    "menu",
    "plaintext",
    "template",
    "article",
    "main",
    "svg",
    "math",
    "center",
    "dir",
    "applet",
    "marquee",
    "listing",
];

fn is_block(tag: &str) -> bool {
    BLOCK_TAGS.contains(&tag)
}

pub fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{c}' | '\r' | '\u{a0}')
}

/// A text node holding script/style content (a jsoup DataNode).
pub fn is_data(d: &Dom, id: Id) -> bool {
    matches!(d.n(id).data, Data::Text(_)) && d.n(id).parent.is_some_and(|p| matches!(d.tag(p), "script" | "style"))
}

fn ends_with_space(b: &str) -> bool {
    // GO-COMPAT: Go tests the last byte as a rune, so any character whose UTF-8 ends in 0xA0
    // (U+00A0, but also 'à' and others) counts as trailing space.
    b.is_empty() || b.as_bytes().last().is_some_and(|&c| is_space(c as char)) || b.ends_with(' ')
}

/// Appends s with whitespace runs collapsed to one space (jsoup semantics).
pub fn append_normalized(b: &mut String, s: &str) {
    let mut prev = ends_with_space(b);
    for c in s.chars() {
        if is_space(c) {
            if !prev {
                b.push(' ');
                prev = true;
            }
            continue;
        }
        b.push(c);
        prev = false;
    }
}

fn in_pre(d: &Dom, id: Id) -> bool {
    let mut p = d.n(id).parent;
    while let Some(x) = p {
        if matches!(d.tag(x), "pre" | "textarea") {
            return true;
        }
        p = d.n(x).parent;
    }
    false
}

fn trim(s: &str) -> String {
    s.trim_matches(is_space).to_string()
}

/// jsoup Element.text(); normalize=false keeps whitespace as-is (untrimmed_text).
pub fn text_of(d: &Dom, id: Id, normalize: bool) -> String {
    fn walk(d: &Dom, n: Id, normalize: bool, b: &mut String) {
        match &d.n(n).data {
            Data::Text(t) if !is_data(d, n) => {
                if normalize && !in_pre(d, n) {
                    append_normalized(b, t)
                } else {
                    b.push_str(t)
                }
            }
            Data::Element { .. } => {
                let tag = d.tag(n);
                if !b.is_empty() && (is_block(tag) || tag == "br") && !ends_with_space(b) {
                    b.push(' ');
                }
                for c in d.children(n) {
                    walk(d, c, normalize, b);
                }
                let next_text = d.n(n).next.is_some_and(|s| matches!(d.n(s).data, Data::Text(_)));
                if is_block(tag) && next_text && !ends_with_space(b) {
                    b.push(' ');
                }
            }
            Data::Document => {
                for c in d.children(n) {
                    walk(d, c, normalize, b);
                }
            }
            _ => {}
        }
    }
    let mut b = String::new();
    walk(d, id, normalize, &mut b);
    if normalize { trim(&b) } else { b }
}

pub fn own_text(d: &Dom, id: Id) -> String {
    let mut b = String::new();
    for c in d.children(id) {
        match &d.n(c).data {
            Data::Text(t) if !is_data(d, c) => append_normalized(&mut b, t),
            Data::Element { .. } if d.tag(c) == "br" && !ends_with_space(&b) => b.push(' '),
            _ => {}
        }
    }
    trim(&b)
}

/// jsoup Element.data(): script/style contents and comments, recursively.
pub fn data_of(d: &Dom, id: Id) -> String {
    let mut b = String::new();
    for c in d.children(id) {
        match &d.n(c).data {
            Data::Text(t) if is_data(d, c) => b.push_str(t),
            Data::Comment(t) => b.push_str(t),
            Data::Element { .. } => b.push_str(&data_of(d, c)),
            _ => {}
        }
    }
    b
}

/// cascadia's nodeText: every descendant text node.
pub fn node_text(d: &Dom, id: Id, b: &mut String) {
    for c in d.children(id) {
        match &d.n(c).data {
            Data::Text(t) => b.push_str(t),
            Data::Element { .. } => node_text(d, c, b),
            _ => {}
        }
    }
}

pub fn node_own_text(d: &Dom, id: Id) -> String {
    d.children(id).filter_map(|c| d.text(c)).collect()
}

pub fn escape(b: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => b.push_str("&amp;"),
            '\'' => b.push_str("&#39;"),
            '<' => b.push_str("&lt;"),
            '>' => b.push_str("&gt;"),
            '"' => b.push_str("&#34;"),
            '\r' => b.push_str("&#13;"),
            _ => b.push(c),
        }
    }
}

pub fn escape_string(s: &str) -> String {
    let mut b = String::with_capacity(s.len());
    escape(&mut b, s);
    b
}

fn escape_comment(b: &mut String, s: &str) {
    let bytes = s.as_bytes();
    for (j, c) in s.char_indices() {
        match c {
            '&' => b.push_str("&amp;"),
            '>' if j == 0 || bytes[j - 1] == b'!' || bytes[j - 1] == b'-' => b.push_str("&gt;"),
            _ => b.push(c),
        }
    }
}

fn write_quoted(b: &mut String, s: &str) {
    let q = if s.contains('"') { '\'' } else { '"' };
    b.push(q);
    b.push_str(s);
    b.push(q);
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param", "source", "track", "wbr"];

/// Go's html.Render. Err means rendering stopped early (as Go's does on plaintext or a void
/// element with children); what was written so far stays in b.
#[allow(clippy::result_unit_err)]
pub fn render(d: &Dom, id: Id, b: &mut String) -> Result<(), ()> {
    let tag = match &d.n(id).data {
        Data::Text(t) => {
            escape(b, t);
            return Ok(());
        }
        Data::Document => {
            for c in d.children(id) {
                render(d, c, b)?;
            }
            return Ok(());
        }
        Data::Comment(t) => {
            b.push_str("<!--");
            escape_comment(b, t);
            b.push_str("-->");
            return Ok(());
        }
        Data::Doctype { name, public, system } => {
            b.push_str("<!DOCTYPE ");
            escape(b, name);
            if !public.is_empty() {
                b.push_str(" PUBLIC ");
                write_quoted(b, public);
                if !system.is_empty() {
                    b.push(' ');
                    write_quoted(b, system);
                }
            } else if !system.is_empty() {
                b.push_str(" SYSTEM ");
                write_quoted(b, system);
            }
            b.push('>');
            return Ok(());
        }
        Data::Element { .. } => d.tag(id),
    };
    b.push('<');
    b.push_str(tag);
    for a in d.attrs(id) {
        b.push(' ');
        if !a.ns.is_empty() {
            b.push_str(&a.ns);
            b.push(':');
        }
        b.push_str(&a.key);
        b.push_str("=\"");
        escape(b, &a.val);
        b.push('"');
    }
    if VOID.contains(&tag) {
        if d.n(id).first.is_some() {
            return Err(());
        }
        b.push_str("/>");
        return Ok(());
    }
    b.push('>');
    if let Some(c) = d.n(id).first
        && d.text(c).is_some_and(|t| t.starts_with('\n'))
        && matches!(tag, "pre" | "listing" | "textarea")
    {
        b.push('\n');
    }
    let literal = d.ns(id).is_empty() && matches!(tag, "iframe" | "noembed" | "noframes" | "noscript" | "plaintext" | "script" | "style" | "xmp");
    for c in d.children(id) {
        match d.text(c) {
            Some(t) if literal => b.push_str(t),
            _ => render(d, c, b)?,
        }
    }
    if literal && tag == "plaintext" {
        return Err(());
    }
    b.push_str("</");
    b.push_str(tag);
    b.push('>');
    Ok(())
}

pub fn outer_html(d: &Dom, id: Id) -> String {
    if matches!(d.n(id).data, Data::Document) {
        return inner_html(d, id);
    }
    let mut b = String::new();
    let _ = render(d, id, &mut b);
    b
}

pub fn inner_html(d: &Dom, id: Id) -> String {
    let mut b = String::new();
    for c in d.children(id) {
        let _ = render(d, c, &mut b);
    }
    b.trim_matches(|c: char| c.is_whitespace()).to_string()
}

const WIN1252: [u32; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019,
    0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

fn entity(name: &str) -> Option<(u32, u32)> {
    markup5ever::data::NAMED_ENTITIES.get(name).copied()
}

fn push_rune(out: &mut String, x: u32) {
    out.push(char::from_u32(x).unwrap_or('\u{FFFD}'))
}

/// Go's html.UnescapeString.
pub fn unescape_string(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut src = 0;
    let mut last = 0;
    while src < b.len() {
        if b[src] != b'&' {
            src += 1;
            continue;
        }
        out.push_str(&s[last..src]);
        let (n, text) = unescape_entity(&b[src..]);
        match text {
            Some(t) => out.push_str(&t),
            None => out.push_str(&s[src..src + n]),
        }
        src += n;
        last = src;
    }
    out.push_str(&s[last..]);
    out
}

/// One entity at the start of s (s[0] == '&'): bytes consumed and the replacement (None keeps
/// the consumed bytes as they are).
fn unescape_entity(s: &[u8]) -> (usize, Option<String>) {
    let mut i = 1;
    if s.len() <= 1 {
        return (1, None);
    }
    if s[i] == b'#' {
        if s.len() <= 3 {
            return (1, None);
        }
        i += 1;
        let mut c = s[i];
        let mut hex = false;
        if c == b'x' || c == b'X' {
            hex = true;
            i += 1;
        }
        let mut x: i32 = 0;
        while i < s.len() {
            c = s[i];
            i += 1;
            let digit = if hex {
                match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                }
            } else {
                c.is_ascii_digit().then(|| c - b'0')
            };
            if let Some(dg) = digit {
                x = x.wrapping_mul(if hex { 16 } else { 10 }).wrapping_add(dg as i32);
                continue;
            }
            if c != b';' {
                i -= 1;
            }
            break;
        }
        if i <= 3 {
            return (1, None);
        }
        let x = if (0x80..=0x9f).contains(&x) {
            WIN1252[(x - 0x80) as usize]
        } else if x == 0 || (0xd800..=0xdfff).contains(&x) || !(0..=0x10ffff).contains(&x) {
            0xfffd
        } else {
            x as u32
        };
        let mut o = String::new();
        push_rune(&mut o, x);
        return (i, Some(o));
    }
    while i < s.len() {
        let c = s[i];
        i += 1;
        if c.is_ascii_alphanumeric() {
            continue;
        }
        if c != b';' {
            i -= 1;
        }
        break;
    }
    let name = std::str::from_utf8(&s[1..i]).unwrap_or("");
    if !name.is_empty() {
        if let Some((a, b)) = entity(name)
            && a != 0
        {
            let mut o = String::new();
            push_rune(&mut o, a);
            if b != 0 {
                push_rune(&mut o, b);
            }
            return (i, Some(o));
        }
        // the longest prefix that is an entity without a semicolon
        let max = (name.len() - 1).min(6);
        for j in (2..=max).rev() {
            if let Some((a, 0)) = entity(&name[..j])
                && a != 0
                && !name[..j].ends_with(';')
            {
                let mut o = String::new();
                push_rune(&mut o, a);
                return (j + 1, Some(o));
            }
        }
    }
    (i, None)
}
