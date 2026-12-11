//! env and std modules (AidokuRunner Imports/Env.swift, Imports/Std.swift).

use crate::{Host, Obj, Registry, host_fn, read_str, write_mem};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const INVALID_DESCRIPTOR: i32 = -1;
pub const INVALID_BUFFER_SIZE: i32 = -2;
pub const FAILED_MEMORY_WRITE: i32 = -3;
pub const INVALID_STRING: i32 = -4;
pub const INVALID_DATE_STRING: i32 = -5;

pub fn abort(_: &mut Host, _: &mut [u8]) {}

pub fn print(h: &mut Host, m: &mut [u8], ptr: i32, n: i32) {
    h.log(&read_str(m, ptr, n).unwrap_or_default())
}

pub fn sleep(_: &mut Host, _: &mut [u8], secs: i32) {
    if secs > 0 {
        std::thread::sleep(Duration::from_secs(secs as u64))
    }
}

/// Partial results only speed up Aidoku's UI; the final result carries the same data.
pub fn send_partial_result(_: &mut Host, _: &mut [u8], _: i32) {}

pub fn bytes_of(h: &Host, rid: i32) -> Option<&[u8]> {
    match h.get(rid)? {
        Obj::Bytes(b) => Some(b),
        Obj::Str(s) => Some(s.as_bytes()),
        _ => None,
    }
}

pub fn destroy(h: &mut Host, _: &mut [u8], rid: i32) {
    h.remove(rid)
}

pub fn buffer_len(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    bytes_of(h, rid).map_or(INVALID_DESCRIPTOR, |b| b.len() as i32)
}

pub fn read_buffer(h: &mut Host, m: &mut [u8], rid: i32, buf: i32, size: i32) -> i32 {
    let Some(b) = bytes_of(h, rid) else { return INVALID_DESCRIPTOR };
    if size < 0 || size as usize > b.len() {
        return INVALID_BUFFER_SIZE;
    }
    if !write_mem(m, buf, &b[..size as usize]) {
        return FAILED_MEMORY_WRITE;
    }
    0
}

pub fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_nanos() as f64 / 1e9)
}

pub fn current_date(_: &mut Host, _: &mut [u8]) -> f64 {
    unix_now()
}

/// Seconds, with the sign Swift uses (-secondsFromGMT).
pub fn utc_offset(_: &mut Host, _: &mut [u8]) -> i64 {
    use chrono::Offset;
    -(chrono::Local::now().offset().fix().local_minus_utc() as i64)
}

#[allow(clippy::too_many_arguments)]
pub fn parse_date(_: &mut Host, m: &mut [u8], sp: i32, sl: i32, fp: i32, fl: i32, lp: i32, ll: i32, tp: i32, tl: i32) -> f64 {
    let (Some(s), Some(f)) = (read_str(m, sp, sl), read_str(m, fp, fl)) else {
        return INVALID_STRING as f64;
    };
    let locale = if ll > 0 { read_str(m, lp, ll).unwrap_or_default() } else { String::new() };
    let tz = if tl > 0 { read_str(m, tp, tl).unwrap_or_default() } else { String::new() };
    match crate::date::parse_date(&s, &f, &locale, &tz) {
        Ok(t) => t,
        Err(_) => INVALID_DATE_STRING as f64,
    }
}

pub fn link(r: &mut Registry) {
    host_fn!(r, "env", "abort", abort, ());
    host_fn!(r, "env", "print", print, (p: i32, n: i32));
    host_fn!(r, "env", "sleep", sleep, (s: i32));
    host_fn!(r, "env", "send_partial_result", send_partial_result, (p: i32));
    host_fn!(r, "std", "destroy", destroy, (rid: i32));
    host_fn!(r, "std", "buffer_len", buffer_len, (rid: i32) -> i32);
    host_fn!(r, "std", "read_buffer", read_buffer, (rid: i32, buf: i32, size: i32) -> i32);
    host_fn!(r, "std", "current_date", current_date, () -> f64);
    host_fn!(r, "std", "utc_offset", utc_offset, () -> i64);
    host_fn!(r, "std", "parse_date", parse_date, (sp: i32, sl: i32, fp: i32, fl: i32, lp: i32, ll: i32, tp: i32, tl: i32) -> f64);
}
