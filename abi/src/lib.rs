//! The host side of the Aidoku source ABI (the imports declared by aidoku-rs), modeled on
//! AidokuRunner's behavior. See docs/abi.md.

pub mod canvas;
pub mod date;
pub mod defaults;
pub mod html;
pub mod http;
pub mod image;
pub mod net;
pub mod postcard;
mod std_env;
pub mod trace;

pub use defaults::{Defaults, Value};
pub use net::{Client, Headers, Net, Request};
pub use postcard::{Dec, Enc};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use wasmi::{Caller, Linker, Memory, Module, Val, ValType};

/// Everything the source can hold a descriptor to.
pub enum Obj {
    Bytes(Vec<u8>),
    Str(String),
    Request(Box<Request>),
    Node(html::Node),
    Elements(html::List),
    Nodes(html::List),
    Image(Arc<image::Img>),
    Canvas(Box<canvas::Canvas>),
    /// Anything else (tests use it for "not a buffer").
    Other,
}

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Host {
    pub source_id: String,
    pub defaults: Defaults,
    pub net: Arc<Net>,
    pub log: Log,
    /// The 128 MiB memory cap the store enforces.
    pub limits: wasmi::StoreLimits,
    objs: HashMap<i32, Obj>,
    next: i32,
    memory: Option<Memory>,
}

impl Host {
    pub fn new(source_id: &str, defaults: Defaults, net: Arc<Net>) -> Host {
        let id = source_id.to_string();
        Host {
            source_id: id.clone(),
            defaults,
            net,
            log: Arc::new(move |s| eprintln!("[{id}] {s}")),
            limits: wasmi::StoreLimits::default(),
            objs: HashMap::new(),
            next: 1,
            memory: None,
        }
    }

    pub fn put(&mut self, v: Obj) -> i32 {
        let d = self.next;
        self.objs.insert(d, v);
        self.next += 1;
        d
    }

    pub fn get(&self, d: i32) -> Option<&Obj> {
        self.objs.get(&d)
    }

    pub fn get_mut(&mut self, d: i32) -> Option<&mut Obj> {
        self.objs.get_mut(&d)
    }

    pub fn take(&mut self, d: i32) -> Option<Obj> {
        let v = self.objs.remove(&d);
        if self.objs.is_empty() {
            self.next = 1;
        }
        v
    }

    /// Takes a value out for a moment (send_all); objs_restore puts it back at the same descriptor.
    pub fn objs_take_keep(&mut self, d: i32) -> Option<Obj> {
        self.objs.remove(&d)
    }

    pub fn objs_restore(&mut self, d: i32, v: Obj) {
        self.objs.insert(d, v);
    }

    pub fn set(&mut self, d: i32, v: Obj) {
        self.objs.insert(d, v);
    }

    pub fn remove(&mut self, d: i32) {
        self.take(d);
    }

    /// Live descriptors (tests use it to catch leaks).
    pub fn len(&self) -> usize {
        self.objs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objs.is_empty()
    }

    pub fn put_str(&mut self, s: impl Into<String>) -> i32 {
        self.put(Obj::Str(s.into()))
    }

    pub fn put_bytes(&mut self, b: Vec<u8>) -> i32 {
        self.put(Obj::Bytes(b))
    }

    pub fn set_memory(&mut self, m: Memory) {
        self.memory = Some(m);
    }

    pub fn log(&self, s: &str) {
        (self.log)(s)
    }
}

/// Reads a guest byte range; None for a negative pointer/length or an out-of-range read.
pub fn read_bytes(m: &[u8], ptr: i32, n: i32) -> Option<&[u8]> {
    if ptr < 0 || n < 0 {
        return None;
    }
    m.get(ptr as usize..ptr as usize + n as usize)
}

pub fn read_str(m: &[u8], ptr: i32, n: i32) -> Option<String> {
    read_bytes(m, ptr, n).map(|b| String::from_utf8_lossy(b).into_owned())
}

/// Writes at a guest pointer (taken as u32, as Go's Memory.Write does); false if out of range.
pub fn write_mem(m: &mut [u8], ptr: i32, b: &[u8]) -> bool {
    let p = ptr as u32 as usize;
    match m.get_mut(p..p + b.len()) {
        Some(dst) => {
            dst.copy_from_slice(b);
            true
        }
        None => false,
    }
}

/// Reads an aidoku-rs encoded buffer: [len u32][cap u32][payload], len includes the header.
pub fn read_result(m: &[u8], ptr: i32) -> Option<Vec<u8>> {
    let p = ptr as u32 as usize;
    let hdr = m.get(p..p + 8)?;
    let n = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if n < 8 {
        return None;
    }
    read_bytes(m, ptr.checked_add(8)?, (n - 8) as i32).map(<[u8]>::to_vec)
}

/// Splits a caller into guest memory and host state.
pub fn parts<'a>(c: &'a mut Caller<'_, Host>) -> (&'a mut [u8], &'a mut Host) {
    let mem = match c.data().memory {
        Some(m) => m,
        None => match c.get_export("memory").and_then(|e| e.into_memory()) {
            Some(m) => {
                c.data_mut().memory = Some(m);
                m
            }
            None => return (&mut [], c.data_mut()),
        },
    };
    mem.data_and_store_mut(c)
}

/// Defines host functions and remembers their names, so imports we don't provide can be
/// linked to stubs.
pub struct Registry<'a> {
    pub linker: &'a mut Linker<Host>,
    names: HashSet<(String, String)>,
}

impl Registry<'_> {
    pub fn wrap<P, A>(&mut self, module: &str, name: &str, f: impl wasmi::IntoFunc<Host, P, A>) {
        self.names.insert((module.into(), name.into()));
        self.linker.func_wrap(module, name, f).expect("host function names are unique");
    }
}

/// Defines a host function whose body gets (memory, host, args...).
#[macro_export]
macro_rules! host_fn {
    ($r:expr, $module:literal, $name:literal, $f:path, ($($a:ident: $t:ty),*) $(-> $ret:ty)?) => {
        $r.wrap($module, $name, |mut c: ::wasmi::Caller<'_, $crate::Host>, $($a: $t),*| $(-> $ret)? {
            let (m, h) = $crate::parts(&mut c);
            $f(h, m, $($a),*)
        })
    };
}

/// Links every host module. Imports we don't provide become stubs that log
/// "unimplemented: module.name" and return -1, so the source fails loudly instead of failing to
/// instantiate.
pub fn link(linker: &mut Linker<Host>, guest: &Module) {
    let mut r = Registry { linker, names: HashSet::new() };
    std_env::link(&mut r);
    net::link(&mut r);
    html::link(&mut r);
    defaults::link(&mut r);
    canvas::link(&mut r);
    for imp in guest.imports() {
        let (module, name) = (imp.module().to_string(), imp.name().to_string());
        let Some(ty) = imp.ty().func() else { continue };
        if r.names.contains(&(module.clone(), name.clone())) {
            continue;
        }
        let full = format!("{module}.{name}");
        let results: Vec<ValType> = ty.results().to_vec();
        r.linker
            .func_new(&module, &name, ty.clone(), move |c: Caller<'_, Host>, _: &[Val], out: &mut [Val]| {
                c.data().log(&format!("unimplemented: {full}"));
                for (o, t) in out.iter_mut().zip(&results) {
                    *o = stub_value(*t);
                }
                Ok(())
            })
            .expect("stub names are unique");
        r.names.insert((module, name));
    }
}

pub fn stub_value(t: ValType) -> Val {
    match t {
        ValType::F32 => Val::F32((-1.0f32).into()),
        ValType::F64 => Val::F64((-1.0f64).into()),
        ValType::I64 => Val::I64(-1),
        _ => Val::I32(-1),
    }
}

/// Imports from modules we deliberately don't run (JavaScript / WebView).
pub fn unsupported(guest: &Module) -> Vec<String> {
    guest.imports().filter(|i| i.module() == "js").map(|i| format!("js.{}", i.name())).collect()
}

#[cfg(test)]
mod tests;
