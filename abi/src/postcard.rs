//! Postcard wire format (https://postcard.jamesmunns.com/wire-format), as used by aidoku-rs:
//! unsigned ints are LEB128 varints, signed ints are zigzag varints, f32/f64 are little-endian,
//! strings/seqs/maps are varint length + items, Option is 0/1 + value, enums are varint tag +
//! fields.

#[derive(Default, Debug)]
pub struct Enc {
    pub b: Vec<u8>,
}

impl Enc {
    pub fn uvarint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.b.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.b.push(v as u8);
    }
    pub fn varint(&mut self, v: i64) {
        self.uvarint(((v << 1) ^ (v >> 63)) as u64)
    }
    pub fn bool(&mut self, v: bool) {
        self.b.push(v as u8)
    }
    pub fn u8(&mut self, v: u8) {
        self.b.push(v)
    }
    pub fn f32(&mut self, v: f32) {
        self.b.extend_from_slice(&v.to_le_bytes())
    }
    pub fn f64(&mut self, v: f64) {
        self.b.extend_from_slice(&v.to_le_bytes())
    }
    pub fn bytes(&mut self, v: &[u8]) {
        self.uvarint(v.len() as u64);
        self.b.extend_from_slice(v)
    }
    pub fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes())
    }
    pub fn strs<S: AsRef<str>>(&mut self, v: &[S]) {
        self.uvarint(v.len() as u64);
        for s in v {
            self.str(s.as_ref())
        }
    }
    pub fn opt_str(&mut self, v: Option<&str>) {
        self.bool(v.is_some());
        if let Some(s) = v {
            self.str(s)
        }
    }
    pub fn opt_strs<S: AsRef<str>>(&mut self, v: Option<&[S]>) {
        self.bool(v.is_some());
        if let Some(s) = v {
            self.strs(s)
        }
    }
    pub fn map<'a>(&mut self, m: impl ExactSizeIterator<Item = (&'a str, &'a str)>) {
        self.uvarint(m.len() as u64);
        for (k, v) in m {
            self.str(k);
            self.str(v);
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct DecodeError;

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("postcard: unexpected end of data")
    }
}

impl std::error::Error for DecodeError {}

/// Records the first error and returns zero values after it, so callers check err once.
pub struct Dec<'a> {
    pub b: &'a [u8],
    pub err: Option<String>,
}

impl<'a> Dec<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Dec { b, err: None }
    }

    fn fail(&mut self) {
        if self.err.is_none() {
            self.err = Some(DecodeError.to_string());
        }
        self.b = &[];
    }

    pub fn uvarint(&mut self) -> u64 {
        if self.err.is_some() {
            return 0;
        }
        // encoding/binary.Uvarint: at most 10 bytes, and the 10th may only hold one bit.
        let mut x = 0u64;
        for (i, &c) in self.b.iter().enumerate() {
            if i == 10 {
                break;
            }
            if c < 0x80 {
                if i == 9 && c > 1 {
                    break;
                }
                self.b = &self.b[i + 1..];
                return x | (c as u64) << (7 * i);
            }
            x |= ((c & 0x7f) as u64) << (7 * i);
        }
        self.fail();
        0
    }
    pub fn varint(&mut self) -> i64 {
        let u = self.uvarint();
        (u >> 1) as i64 ^ -((u & 1) as i64)
    }
    fn take(&mut self, n: usize) -> &'a [u8] {
        if self.err.is_some() || self.b.len() < n {
            self.fail();
            return &[];
        }
        let (h, t) = self.b.split_at(n);
        self.b = t;
        h
    }
    fn fixed<const N: usize>(&mut self) -> [u8; N] {
        self.take(N).try_into().unwrap_or([0; N])
    }
    pub fn u8(&mut self) -> u8 {
        self.fixed::<1>()[0]
    }
    pub fn bool(&mut self) -> bool {
        self.u8() != 0
    }
    pub fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.fixed())
    }
    pub fn f64(&mut self) -> f64 {
        f64::from_le_bytes(self.fixed())
    }
    /// A length prefix; every item takes at least one byte, so a longer count is corrupt.
    pub fn len(&mut self) -> usize {
        let n = self.uvarint();
        if n > self.b.len() as u64 {
            self.fail();
            return 0;
        }
        n as usize
    }
    pub fn is_empty(&self) -> bool {
        self.b.is_empty()
    }
    pub fn bytes(&mut self) -> Vec<u8> {
        let n = self.len();
        self.take(n).to_vec()
    }
    pub fn str(&mut self) -> String {
        let n = self.len();
        String::from_utf8_lossy(self.take(n)).into_owned()
    }
    pub fn strs(&mut self) -> Vec<String> {
        let n = self.len();
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            if self.err.is_some() {
                break;
            }
            out.push(self.str());
        }
        out
    }
    pub fn opt(&mut self) -> bool {
        self.bool()
    }
    pub fn opt_str(&mut self) -> Option<String> {
        if self.opt() { Some(self.str()) } else { None }
    }
    pub fn opt_strs(&mut self) -> Option<Vec<String>> {
        if self.opt() { Some(self.strs()) } else { None }
    }
    pub fn map(&mut self) -> Vec<(String, String)> {
        let n = self.len();
        let mut m = Vec::with_capacity(n);
        for _ in 0..n {
            if self.err.is_some() {
                break;
            }
            let k = self.str();
            let v = self.str();
            m.push((k, v));
        }
        m
    }
}
