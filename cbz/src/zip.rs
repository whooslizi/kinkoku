//! Just enough zip: stored and deflated entries, no zip64 (pages and sources are far below 4 GiB).

use chrono::{Datelike, Local, Timelike};
use std::io::{self, Write};

struct Central {
    name: String,
    method: u16,
    flags: u16,
    crc: u32,
    csize: u32,
    size: u32,
    offset: u32,
    dos_time: u16,
    dos_date: u16,
    mtime: u32,
    mode: u32,
}

pub struct ZipWriter<W: Write> {
    w: W,
    off: u64,
    entries: Vec<Central>,
}

pub fn crc32(b: &[u8]) -> u32 {
    crc32fast::hash(b)
}

/// Raw deflate, as stored in a zip entry or a gzip member.
pub fn deflate(b: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(b, 6)
}

fn le16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn le32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn too_big() -> io::Error {
    io::Error::other("zip: file too large")
}

impl<W: Write> ZipWriter<W> {
    pub fn new(w: W) -> Self {
        ZipWriter { w, off: 0, entries: Vec::new() }
    }

    /// Adds one entry, deflated or stored, stamped with the current time as Go's zip.Writer does.
    pub fn add(&mut self, name: &str, data: &[u8], deflate: bool) -> io::Result<()> {
        self.add_with_mode(name, data, deflate, 0)
    }

    /// add, recording Unix permission bits (0 = none, as Go's zip.Writer by default).
    pub fn add_with_mode(&mut self, name: &str, data: &[u8], deflate: bool, mode: u32) -> io::Result<()> {
        let now = Local::now();
        let dos_date = (now.day() + (now.month() << 5) + (((now.year() - 1980).max(0) as u32) << 9)) as u16;
        let dos_time = (now.second() / 2 + (now.minute() << 5) + (now.hour() << 11)) as u16;
        let packed;
        let body = if deflate {
            packed = self::deflate(data);
            &packed[..]
        } else {
            data
        };
        let offset = u32::try_from(self.off).map_err(|_| too_big())?;
        let c = Central {
            name: name.to_string(),
            method: if deflate { 8 } else { 0 },
            flags: if name.is_ascii() { 0 } else { 0x800 },
            crc: crc32fast::hash(data),
            csize: u32::try_from(body.len()).map_err(|_| too_big())?,
            size: u32::try_from(data.len()).map_err(|_| too_big())?,
            offset,
            dos_time,
            dos_date,
            mtime: now.timestamp() as u32,
            mode,
        };
        let mut h = Vec::with_capacity(30 + name.len() + 9);
        le32(&mut h, 0x04034b50);
        le16(&mut h, 20);
        le16(&mut h, c.flags);
        le16(&mut h, c.method);
        le16(&mut h, c.dos_time);
        le16(&mut h, c.dos_date);
        le32(&mut h, c.crc);
        le32(&mut h, c.csize);
        le32(&mut h, c.size);
        le16(&mut h, name.len() as u16);
        le16(&mut h, 9);
        h.extend_from_slice(name.as_bytes());
        extended_time(&mut h, c.mtime);
        self.w.write_all(&h)?;
        self.w.write_all(body)?;
        self.off += (h.len() + body.len()) as u64;
        self.entries.push(c);
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        let start = u32::try_from(self.off).map_err(|_| too_big())?;
        let mut b = Vec::new();
        for c in &self.entries {
            le32(&mut b, 0x02014b50);
            le16(&mut b, if c.mode != 0 { 0x0314 } else { 20 }); // creator: Unix or MS-DOS, 2.0
            le16(&mut b, 20);
            le16(&mut b, c.flags);
            le16(&mut b, c.method);
            le16(&mut b, c.dos_time);
            le16(&mut b, c.dos_date);
            le32(&mut b, c.crc);
            le32(&mut b, c.csize);
            le32(&mut b, c.size);
            le16(&mut b, c.name.len() as u16);
            le16(&mut b, 9);
            le16(&mut b, 0);
            le16(&mut b, 0);
            le16(&mut b, 0);
            le32(&mut b, c.mode << 16);
            le32(&mut b, c.offset);
            b.extend_from_slice(c.name.as_bytes());
            extended_time(&mut b, c.mtime);
        }
        let n = self.entries.len() as u16;
        let size = b.len() as u32;
        le32(&mut b, 0x06054b50);
        le16(&mut b, 0);
        le16(&mut b, 0);
        le16(&mut b, n);
        le16(&mut b, n);
        le32(&mut b, size);
        le32(&mut b, start);
        le16(&mut b, 0);
        self.w.write_all(&b)?;
        Ok(self.w)
    }
}

fn extended_time(b: &mut Vec<u8>, mtime: u32) {
    le16(b, 0x5455);
    le16(b, 5);
    b.push(1);
    le32(b, mtime);
}

pub struct File {
    pub name: String,
    pub method: u16,
    pub crc: u32,
    pub csize: u64,
    pub size: u64,
    pub offset: u64,
    /// Unix permission bits when the archive recorded them (creator OS 3), as Go's FileInfo.Mode.
    pub mode: u32,
}

impl File {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/') || self.mode & 0o40000 != 0
    }
}

pub struct ZipReader<'a> {
    data: &'a [u8],
    pub files: Vec<File>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("zip: {msg}"))
}

fn u16_at(b: &[u8], i: usize) -> io::Result<u16> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| bad("not a valid zip file"))
}
fn u32_at(b: &[u8], i: usize) -> io::Result<u32> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| bad("not a valid zip file"))
}

impl<'a> ZipReader<'a> {
    pub fn new(data: &'a [u8]) -> io::Result<Self> {
        let min = data.len().saturating_sub(22 + 65535);
        let eocd =
            (min..data.len().saturating_sub(21)).rev().find(|&i| data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or_else(|| bad("not a valid zip file"))?;
        let count = u16_at(data, eocd + 10)? as usize;
        let mut p = u32_at(data, eocd + 16)? as usize;
        let mut files = Vec::with_capacity(count);
        for _ in 0..count {
            if u32_at(data, p)? != 0x02014b50 {
                return Err(bad("not a valid zip file"));
            }
            let creator = u16_at(data, p + 4)?;
            let name_len = u16_at(data, p + 28)? as usize;
            let extra_len = u16_at(data, p + 30)? as usize;
            let comment_len = u16_at(data, p + 32)? as usize;
            let attrs = u32_at(data, p + 38)?;
            let name = data.get(p + 46..p + 46 + name_len).ok_or_else(|| bad("not a valid zip file"))?;
            files.push(File {
                name: String::from_utf8_lossy(name).into_owned(),
                method: u16_at(data, p + 10)?,
                crc: u32_at(data, p + 16)?,
                csize: u32_at(data, p + 20)? as u64,
                size: u32_at(data, p + 24)? as u64,
                offset: u32_at(data, p + 42)? as u64,
                mode: if creator >> 8 == 3 { attrs >> 16 } else { 0 },
            });
            p += 46 + name_len + extra_len + comment_len;
        }
        Ok(ZipReader { data, files })
    }

    /// The entry's contents, refusing anything that inflates past limit bytes.
    pub fn read(&self, f: &File, limit: u64) -> io::Result<Vec<u8>> {
        let lh = f.offset as usize;
        if u32_at(self.data, lh)? != 0x04034b50 {
            return Err(bad("not a valid zip file"));
        }
        let start = lh + 30 + u16_at(self.data, lh + 26)? as usize + u16_at(self.data, lh + 28)? as usize;
        let body = self.data.get(start..start + f.csize as usize).ok_or_else(|| bad("not a valid zip file"))?;
        let out = match f.method {
            0 => body.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(body, limit as usize).map_err(|e| bad(&format!("flate: {:?}", e.status)))?,
            _ => return Err(bad("unsupported compression algorithm")),
        };
        if out.len() as u64 > limit {
            return Err(bad("file too large"));
        }
        if crc32fast::hash(&out) != f.crc {
            return Err(bad("checksum error"));
        }
        Ok(out)
    }
}
