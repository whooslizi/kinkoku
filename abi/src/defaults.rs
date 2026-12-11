//! defaults module (AidokuRunner Imports/Defaults.swift): a source's key/value settings,
//! persisted as defaults.json. Registered values (from settings.json) are fallbacks that are
//! never written to disk.

use crate::{Enc, Host, Obj, Registry, host_fn, read_result, read_str};
use kinkoku_store::json::{self, Map, Number, Value as J};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::FromStr;

pub const INVALID_KEY: i32 = -1;
pub const INVALID_VALUE: i32 = -2;
pub const FAILED_DECODING: i32 = -4;

const KIND_DATA: i32 = 0;
const KIND_BOOL: i32 = 1;
const KIND_INT: i32 = 2;
const KIND_FLOAT: i32 = 3;
const KIND_STRING: i32 = 4;
const KIND_STRING_ARRAY: i32 = 5;
const KIND_NULL: i32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(String),
    Strs(Vec<String>),
    Data(Vec<u8>),
}

#[derive(Default)]
pub struct Defaults {
    path: Option<PathBuf>,
    vals: BTreeMap<String, Value>,
    regs: BTreeMap<String, Value>,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(b: &[u8]) -> String {
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                o.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

/// encoding/base64.StdEncoding.DecodeString: padded, strict.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.replace(['\r', '\n'], "");
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for (ci, c) in s.as_bytes().chunks(4).enumerate() {
        let last = ci == s.len() / 4 - 1;
        let pad = c.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (i, &b) in c.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { B64.iter().position(|&x| x == b)? as u32 };
            n |= v << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

/// Reads a value from its JSON form in defaults.json (or a CLI string that looks like JSON).
fn from_json(raw: &J) -> Option<Value> {
    Some(match raw {
        J::Bool(b) => Value::Bool(*b),
        J::String(s) => Value::Str(s.clone()),
        J::Number(n) => {
            let text = n.to_string();
            let f = n.as_f64().or_else(|| text.parse().ok())?;
            if text.contains(['.', 'e', 'E']) { Value::Float(f as f32) } else { Value::Int(f as i64 as i32) }
        }
        J::Array(a) => Value::Strs(a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect()),
        J::Object(o) => Value::Data(base64_decode(o.get("data")?.as_str()?)?),
        J::Null => return None,
    })
}

/// The value as Go's json.Marshal wrote it into defaults.json.
fn to_json(v: &Value) -> J {
    match v {
        Value::Float(f) => {
            let mut s = format!("{f}");
            if !s.contains('.') {
                s += ".0"; // keep the float kind across a reload
            }
            J::Number(Number::from_str(&s).unwrap_or_else(|_| Number::from(0)))
        }
        Value::Data(b) => serde_json::json!({ "data": base64_encode(b) }),
        _ => to_output(v),
    }
}

/// The value inside `settings get` output, as Go's encoding/json writes an `any`.
pub fn to_output(v: &Value) -> J {
    match v {
        Value::Bool(b) => J::Bool(*b),
        Value::Int(i) => J::Number((*i).into()),
        Value::Float(f) => J::Number(json::f32_number(*f)),
        Value::Str(s) => J::String(s.clone()),
        Value::Strs(a) => J::Array(a.iter().map(|s| J::String(s.clone())).collect()),
        Value::Data(b) => J::String(base64_encode(b)),
    }
}

fn parse_err(func: &str, s: &str, what: &str) -> String {
    format!("strconv.{func}: parsing {}: {what}", go_quote(s))
}

/// strconv.Quote for the ASCII-printable common case, \" and \\ escaped.
pub fn go_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn parse_bool(s: &str) -> Result<bool, String> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(false),
        _ => Err(parse_err("ParseBool", s, "invalid syntax")),
    }
}

fn parse_i32(s: &str) -> Result<i32, String> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(parse_err("ParseInt", s, "invalid syntax"));
    }
    s.parse::<i32>().map_err(|_| parse_err("ParseInt", s, "value out of range"))
}

fn parse_f32(s: &str) -> Result<f32, String> {
    let lower = s.to_ascii_lowercase();
    let body = lower.trim_start_matches(['+', '-']);
    if lower.contains('_') || body.is_empty() {
        return Err(parse_err("ParseFloat", s, "invalid syntax"));
    }
    let f: f32 = s.parse().map_err(|_| parse_err("ParseFloat", s, "invalid syntax"))?;
    if f.is_infinite() && body != "inf" && body != "infinity" {
        return Err(parse_err("ParseFloat", s, "value out of range"));
    }
    Ok(f)
}

impl Defaults {
    pub fn load(path: Option<PathBuf>) -> Result<Defaults, String> {
        let mut d = Defaults { path: path.clone(), ..Default::default() };
        let Some(path) = path else { return Ok(d) };
        let b = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(d),
            Err(e) => return Err(e.to_string()),
        };
        let raw: Option<Map<String, J>> = json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display()))?;
        for (k, v) in raw.unwrap_or_default() {
            if let Some(val) = from_json(&v) {
                d.vals.insert(k, val);
            }
        }
        Ok(d)
    }

    pub fn register(&mut self, key: &str, v: Value) {
        self.regs.insert(key.to_string(), v);
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.vals.get(key).or_else(|| self.regs.get(key))
    }

    pub fn set(&mut self, key: &str, v: Option<Value>) -> std::io::Result<()> {
        match v {
            Some(v) => self.vals.insert(key.to_string(), v),
            None => self.vals.remove(key),
        };
        let Some(path) = &self.path else { return Ok(()) };
        let out: Map<String, J> = self.vals.iter().map(|(k, v)| (k.clone(), to_json(v))).collect();
        kinkoku_store::write_atomic(path, &json::to_vec_indent(&J::Object(out))?)
    }

    /// Parses a CLI value, coercing it to the type of the existing or registered value.
    pub fn set_string(&mut self, key: &str, s: &str) -> Result<(), String> {
        let v = match self.get(key) {
            Some(Value::Bool(_)) => Value::Bool(parse_bool(s)?),
            Some(Value::Int(_)) => Value::Int(parse_i32(s)?),
            Some(Value::Float(_)) => Value::Float(parse_f32(s)?),
            Some(Value::Strs(_)) => {
                let arr: Option<Vec<String>> = json::from_slice(s.as_bytes()).map_err(|e| format!("expected a JSON string array: {e}"))?;
                Value::Strs(arr.unwrap_or_default())
            }
            Some(Value::Str(_)) => Value::Str(s.into()),
            // unknown key: take JSON scalars/arrays as typed, anything else as a string
            _ => json::from_slice::<J>(s.as_bytes()).ok().and_then(|j| from_json(&j)).unwrap_or_else(|| Value::Str(s.into())),
        };
        self.set(key, Some(v)).map_err(|e| e.to_string())
    }

    /// Registered values overlaid with stored ones, for `settings get`.
    pub fn json(&self) -> Map<String, J> {
        let mut out: Map<String, J> = self.regs.iter().map(|(k, v)| (k.clone(), to_output(v))).collect();
        for (k, v) in &self.vals {
            out.insert(k.clone(), to_output(v));
        }
        out
    }
}

pub fn get(h: &mut Host, m: &mut [u8], kp: i32, kl: i32) -> i32 {
    let Some(key) = read_str(m, kp, kl) else { return INVALID_KEY };
    let mut e = Enc::default();
    match h.defaults.get(&key) {
        Some(Value::Bool(v)) => e.bool(*v),
        Some(Value::Int(v)) => e.varint(*v as i64),
        Some(Value::Float(v)) => e.f32(*v),
        Some(Value::Str(v)) => e.str(v),
        Some(Value::Strs(v)) => e.strs(v),
        Some(Value::Data(v)) => {
            let b = v.clone();
            return h.put(Obj::Bytes(b));
        }
        None => return INVALID_VALUE,
    }
    h.put(Obj::Bytes(e.b))
}

pub fn set(h: &mut Host, m: &mut [u8], kp: i32, kl: i32, kind: i32, vp: i32) -> i32 {
    let Some(key) = read_str(m, kp, kl) else { return INVALID_KEY };
    let mut v = None;
    if kind != KIND_NULL {
        let Some(data) = read_result(m, vp) else { return FAILED_DECODING };
        let mut d = crate::Dec::new(&data);
        let val = match kind {
            KIND_DATA => Value::Data(data.clone()),
            KIND_BOOL => Value::Bool(d.bool()),
            KIND_INT => Value::Int(d.varint() as i32),
            KIND_FLOAT => Value::Float(d.f32()),
            KIND_STRING => Value::Str(d.str()),
            KIND_STRING_ARRAY => Value::Strs(d.strs()),
            _ => return INVALID_VALUE,
        };
        if d.err.is_some() {
            return FAILED_DECODING;
        }
        v = Some(val);
    }
    if let Err(e) = h.defaults.set(&key, v) {
        h.log(&format!("defaults: {e}"));
    }
    0
}

pub fn link(r: &mut Registry) {
    host_fn!(r, "defaults", "get", get, (kp: i32, kl: i32) -> i32);
    host_fn!(r, "defaults", "set", set, (kp: i32, kl: i32, kind: i32, vp: i32) -> i32);
}
