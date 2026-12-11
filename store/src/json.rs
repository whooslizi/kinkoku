//! JSON exactly as Go's encoding/json writes it: HTML-safe escaping where Go applies it, U+2028
//! and U+2029 always escaped, float32 numbers in Go's shortest form, and `null` accepted
//! wherever Go would leave a zero value.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter};
use std::io::{self, Write};
use std::str::FromStr;

pub use serde_json::{Map, Number, Value};

pub struct GoFormatter<F> {
    inner: F,
    html: bool,
}

macro_rules! delegate {
    ($($name:ident($($arg:ident: $t:ty),*);)*) => {$(
        fn $name<W: ?Sized + Write>(&mut self, w: &mut W $(, $arg: $t)*) -> io::Result<()> {
            self.inner.$name(w $(, $arg)*)
        }
    )*};
}

impl<F: Formatter> Formatter for GoFormatter<F> {
    delegate! {
        begin_array();
        end_array();
        begin_array_value(first: bool);
        end_array_value();
        begin_object();
        end_object();
        begin_object_key(first: bool);
        end_object_key();
        begin_object_value();
        end_object_value();
        write_number_str(value: &str);
    }

    fn write_string_fragment<W: ?Sized + Write>(&mut self, w: &mut W, s: &str) -> io::Result<()> {
        let mut start = 0;
        for (i, c) in s.char_indices() {
            let esc = match c {
                '<' | '>' | '&' if self.html => c as u32,
                '\u{2028}' | '\u{2029}' => c as u32,
                _ => continue,
            };
            w.write_all(&s.as_bytes()[start..i])?;
            write!(w, "\\u{esc:04x}")?;
            start = i + c.len_utf8();
        }
        w.write_all(&s.as_bytes()[start..])
    }
}

fn write<T: Serialize + ?Sized, F: Formatter>(v: &T, f: F, html: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, GoFormatter { inner: f, html });
    v.serialize(&mut ser).map_err(io::Error::other)?;
    Ok(out)
}

/// json.Marshal.
pub fn to_vec<T: Serialize + ?Sized>(v: &T) -> io::Result<Vec<u8>> {
    write(v, CompactFormatter, true)
}

/// json.MarshalIndent(v, "", "  ").
pub fn to_vec_indent<T: Serialize + ?Sized>(v: &T) -> io::Result<Vec<u8>> {
    write(v, PrettyFormatter::with_indent(b"  "), true)
}

/// A json.Encoder with SetEscapeHTML(html): compact, newline-terminated.
pub fn to_line<T: Serialize + ?Sized>(v: &T, html: bool) -> io::Result<Vec<u8>> {
    let mut b = write(v, CompactFormatter, html)?;
    b.push(b'\n');
    Ok(b)
}

pub fn from_slice<T: DeserializeOwned>(b: &[u8]) -> serde_json::Result<T> {
    serde_json::from_slice(b)
}

/// Go's encoding of a float32 (strconv 'f' or 'e' with the shortest digits).
pub fn f32_text(f: f32) -> String {
    let abs = f.abs();
    if abs != 0.0 && (abs < 1e-6 || abs >= 1e21) {
        let s = format!("{f:e}");
        match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        }
    } else {
        format!("{f}")
    }
}

pub fn f32_number(f: f32) -> Number {
    Number::from_str(&f32_text(f)).expect("float text is a JSON number")
}

pub fn ser_f32<S: Serializer>(f: &f32, s: S) -> Result<S::Ok, S::Error> {
    f32_number(*f).serialize(s)
}

pub fn ser_opt_f32<S: Serializer>(f: &Option<f32>, s: S) -> Result<S::Ok, S::Error> {
    match f {
        Some(f) => ser_f32(f, s),
        None => s.serialize_none(),
    }
}

/// Deserializes `null` as the default value, as Go does for slices, strings and numbers.
pub fn null_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Go's omitempty for strings and slices.
pub fn is_empty<T: AsRef<[E]> + ?Sized, E>(v: &T) -> bool {
    v.as_ref().is_empty()
}

pub fn is_zero<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

pub fn is_false(v: &bool) -> bool {
    !*v
}

/// The message Go's json.Unmarshal gives for a syntax error in b, or None if b is valid JSON.
pub fn go_syntax_error(b: &[u8]) -> Option<String> {
    let mut s = Scan { b, i: 0 };
    s.ws();
    let r = s.value().and_then(|_| {
        s.ws();
        match s.peek() {
            None => Ok(()),
            Some(c) => Err(invalid(c, "after top-level value")),
        }
    });
    r.err()
}

fn quote_char(c: u8) -> String {
    match c {
        b'\'' => "'\\''".into(),
        b'"' => "'\"'".into(),
        // strconv.Quote of the byte as a rune
        0x20..=0x7e => format!("'{}'", c as char),
        b'\n' => "'\\n'".into(),
        b'\r' => "'\\r'".into(),
        b'\t' => "'\\t'".into(),
        0x07 => "'\\a'".into(),
        0x08 => "'\\b'".into(),
        0x0c => "'\\f'".into(),
        0x0b => "'\\v'".into(),
        0x00..=0x1f | 0x7f => format!("'\\x{c:02x}'"),
        _ => format!("'{}'", char::from(c)),
    }
}

fn invalid(c: u8, ctx: &str) -> String {
    format!("invalid character {} {ctx}", quote_char(c))
}

const EOF: &str = "unexpected end of JSON input";

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scan<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn next(&mut self) -> Result<u8, String> {
        let c = self.peek().ok_or_else(|| EOF.to_string())?;
        self.i += 1;
        Ok(c)
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<(), String> {
        let c = self.next()?;
        match c {
            b'{' => {
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    let c = self.next()?;
                    if c != b'"' {
                        return Err(invalid(c, "looking for beginning of object key string"));
                    }
                    self.string()?;
                    self.ws();
                    let c = self.next()?;
                    if c != b':' {
                        return Err(invalid(c, "after object key"));
                    }
                    self.ws();
                    self.value()?;
                    self.ws();
                    match self.next()? {
                        b',' => self.ws(),
                        b'}' => return Ok(()),
                        c => return Err(invalid(c, "after object key:value pair")),
                    }
                }
            }
            b'[' => {
                self.ws();
                if self.peek() == Some(b']') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    self.value()?;
                    self.ws();
                    match self.next()? {
                        b',' => self.ws(),
                        b']' => return Ok(()),
                        c => return Err(invalid(c, "after array element")),
                    }
                }
            }
            b'"' => self.string(),
            b'-' | b'0'..=b'9' => self.number(c),
            b't' => self.literal(b"rue", "true"),
            b'f' => self.literal(b"alse", "false"),
            b'n' => self.literal(b"ull", "null"),
            c => Err(invalid(c, "looking for beginning of value")),
        }
    }
    fn literal(&mut self, rest: &[u8], name: &str) -> Result<(), String> {
        for &want in rest {
            let c = self.next()?;
            if c != want {
                return Err(invalid(c, &format!("in literal {name} (expecting {})", quote_char(want))));
            }
        }
        Ok(())
    }
    fn string(&mut self) -> Result<(), String> {
        loop {
            match self.next()? {
                b'"' => return Ok(()),
                b'\\' => match self.next()? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                    b'u' => {
                        for _ in 0..4 {
                            let c = self.next()?;
                            if !c.is_ascii_hexdigit() {
                                return Err(invalid(c, "in \\u hexadecimal character escape"));
                            }
                        }
                    }
                    c => return Err(invalid(c, "in string escape code")),
                },
                c if c < 0x20 => return Err(invalid(c, "in string literal")),
                _ => {}
            }
        }
    }
    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
    }
    fn number(&mut self, first: u8) -> Result<(), String> {
        let mut c = first;
        if c == b'-' {
            c = self.next()?;
            if !c.is_ascii_digit() {
                return Err(invalid(c, "in numeric literal"));
            }
        }
        if c != b'0' {
            self.digits();
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            let c = self.next()?;
            if !c.is_ascii_digit() {
                return Err(invalid(c, "after decimal point in numeric literal"));
            }
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            let mut c = self.next()?;
            if c == b'+' || c == b'-' {
                c = self.next()?;
            }
            if !c.is_ascii_digit() {
                return Err(invalid(c, "in exponent of numeric literal"));
            }
            self.digits();
        }
        Ok(())
    }
}
