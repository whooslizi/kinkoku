//! html module (AidokuRunner Imports/Html.swift, which wraps SwiftSoup/jsoup).

pub mod dom;
pub mod select;
pub mod text;

use crate::{Host, Obj, Registry, host_fn, read_str};
use dom::{Data, Dom, Id};
use std::sync::{Arc, Mutex, MutexGuard};

pub const INVALID_DESCRIPTOR: i32 = -1;
pub const INVALID_STRING: i32 = -2;
pub const INVALID_HTML: i32 = -3;
pub const INVALID_QUERY: i32 = -4;
pub const NO_RESULT: i32 = -5;
pub const PARSE_ERROR: i32 = -6;

const KIND_UNKNOWN: i32 = 0;
const KIND_NODE: i32 = 1;
const KIND_TEXT_NODE: i32 = 2;
const KIND_DATA_NODE: i32 = 3;
const KIND_COMMENT: i32 = 4;
const KIND_ELEMENT: i32 = 5;
const KIND_ELEMENT_LIST: i32 = 6;
const KIND_DOCUMENT: i32 = 7;

pub type Doc = Arc<Mutex<Dom>>;

/// Any html descriptor: document, element, text, data (script/style text) or comment.
#[derive(Clone)]
pub struct Node {
    pub doc: Doc,
    pub id: Id,
}

/// An element list (Elements) or a plain node list (Nodes); which one is the Obj variant.
#[derive(Clone)]
pub struct List {
    pub doc: Doc,
    pub ids: Vec<Id>,
}

pub fn lock(d: &Doc) -> MutexGuard<'_, Dom> {
    d.lock().unwrap_or_else(|e| e.into_inner())
}

impl Node {
    pub fn dom(&self) -> MutexGuard<'_, Dom> {
        lock(&self.doc)
    }
}

/// Go's resolve: ref against base, "" when either can't be used.
pub fn resolve(base: &str, r: &str) -> String {
    use kinkoku_store::url::Url;
    let Ok(r) = Url::parse(r.trim()) else { return String::new() };
    if r.is_abs() {
        return r.to_string();
    }
    match Url::parse(base) {
        Ok(b) if b.is_abs() => b.resolve_reference(&r).to_string(),
        _ => String::new(),
    }
}

pub fn parse_document(s: &str, base: &str, fragment: bool) -> Node {
    let mut d;
    if fragment {
        // jsoup parseBodyFragment: everything goes into <body>
        d = dom::parse("");
        let body = d.find_tag(0, "body").unwrap_or(0);
        for n in dom::parse_fragment(&mut d, s, dom::body()) {
            d.append(body, n);
        }
    } else {
        d = dom::parse(s);
    }
    let mut base = base.to_string();
    // <base href> overrides the request URL
    if let Some(b) = d.find_tag(0, "base")
        && let Some(href) = lookup_attr(&d, b, "href")
        && !href.is_empty()
    {
        base = resolve(&base, href);
    }
    d.base = base;
    Node { doc: Arc::new(Mutex::new(d)), id: 0 }
}

pub fn lookup_attr<'a>(d: &'a Dom, id: Id, key: &str) -> Option<&'a str> {
    let key = key.to_lowercase();
    d.attrs(id).iter().find(|a| a.ns.is_empty() && a.key.to_lowercase() == key).map(|a| a.val.as_str())
}

pub fn attr<'a>(d: &'a Dom, id: Id, key: &str) -> &'a str {
    lookup_attr(d, id, key).unwrap_or("")
}

/// jsoup attr(), including the "abs:" prefix.
fn node_attr(d: &Dom, id: Id, key: &str) -> Option<String> {
    let lower = key.to_lowercase();
    if let Some(k) = lower.strip_prefix("abs:") {
        let v = lookup_attr(d, id, k)?;
        let abs = resolve(&d.base, v);
        return (!abs.is_empty()).then_some(abs);
    }
    lookup_attr(d, id, key).map(str::to_string)
}

fn set_attr(d: &mut Dom, id: Id, key: &str, val: &str) {
    remove_attr(d, id, key);
    if let Some(a) = d.attrs_mut(id) {
        a.push(dom::Attr { ns: String::new(), key: key.to_lowercase(), val: val.to_string() });
    }
}

fn remove_attr(d: &mut Dom, id: Id, key: &str) {
    let key = key.to_lowercase();
    if let Some(a) = d.attrs_mut(id) {
        a.retain(|x| x.key.to_lowercase() != key);
    }
}

fn classes(d: &Dom, id: Id) -> Vec<String> {
    attr(d, id, "class").split_whitespace().map(str::to_string).collect()
}

fn has_class(d: &Dom, id: Id, c: &str) -> bool {
    // strings.EqualFold: Unicode simple case folding
    classes(d, id).iter().any(|x| x.to_lowercase() == c.to_lowercase())
}

fn node_kind(d: &Dom, id: Id) -> i32 {
    match &d.n(id).data {
        Data::Document => KIND_DOCUMENT,
        Data::Element { .. } => KIND_ELEMENT,
        Data::Comment(_) => KIND_COMMENT,
        Data::Text(_) if text::is_data(d, id) => KIND_DATA_NODE,
        Data::Text(_) => KIND_TEXT_NODE,
        Data::Doctype { .. } => KIND_NODE,
    }
}

/// Parses s with n as the context element (the body for a document).
fn parse_into(d: &mut Dom, n: Id, s: &str) -> Vec<Id> {
    let ctx = if matches!(d.n(n).data, Data::Document) { dom::body() } else { dom::qual(d, n) };
    dom::parse_fragment(d, s, ctx)
}

fn node(h: &Host, rid: i32) -> Option<Node> {
    match h.get(rid) {
        Some(Obj::Node(n)) => Some(n.clone()),
        _ => None,
    }
}

fn elem(h: &Host, rid: i32) -> Option<Node> {
    node(h, rid).filter(|n| n.dom().is_elem_or_doc(n.id))
}

/// A string argument; Go's str() refuses empty ones.
fn arg(m: &[u8], p: i32, n: i32) -> Option<String> {
    if n <= 0 { None } else { read_str(m, p, n) }
}

fn put_node(h: &mut Host, doc: &Doc, id: Option<Id>) -> i32 {
    match id {
        Some(id) => h.put(Obj::Node(Node { doc: doc.clone(), id })),
        None => NO_RESULT,
    }
}

fn do_parse(h: &mut Host, m: &[u8], p: i32, n: i32, bp: i32, bn: i32, fragment: bool) -> i32 {
    let Some(s) = arg(m, p, n) else { return INVALID_STRING };
    let base = arg(m, bp, bn).unwrap_or_default();
    let doc = parse_document(&s, &base, fragment);
    h.put(Obj::Node(doc))
}

pub fn parse(h: &mut Host, m: &mut [u8], p: i32, n: i32, bp: i32, bn: i32) -> i32 {
    do_parse(h, m, p, n, bp, bn, false)
}

pub fn parse_fragment(h: &mut Host, m: &mut [u8], p: i32, n: i32, bp: i32, bn: i32) -> i32 {
    do_parse(h, m, p, n, bp, bn, true)
}

pub fn escape(h: &mut Host, m: &mut [u8], p: i32, n: i32) -> i32 {
    let Some(s) = arg(m, p, n) else { return INVALID_STRING };
    h.put_str(text::escape_string(&s))
}

pub fn unescape(h: &mut Host, m: &mut [u8], p: i32, n: i32) -> i32 {
    let Some(s) = arg(m, p, n) else { return INVALID_STRING };
    h.put_str(text::unescape_string(&s))
}

pub fn kind(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    match h.get(rid) {
        Some(Obj::Node(n)) => node_kind(&n.dom(), n.id),
        Some(Obj::Elements(_)) => KIND_ELEMENT_LIST,
        None => INVALID_DESCRIPTOR,
        _ => KIND_UNKNOWN,
    }
}

pub fn child_nodes(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let ids = n.dom().children(n.id).collect();
    h.put(Obj::Nodes(List { doc: n.doc, ids }))
}

pub fn has_attr(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(k) = arg(m, p, len) else { return INVALID_STRING };
    node_attr(&n.dom(), n.id, &k).is_some() as i32
}

pub fn set_attr_fn(h: &mut Host, m: &mut [u8], rid: i32, kp: i32, kn: i32, vp: i32, vn: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(k) = arg(m, kp, kn) else { return INVALID_STRING };
    let Some(v) = read_str(m, vp, vn) else { return INVALID_STRING };
    let mut d = n.dom();
    if v.is_empty() {
        remove_attr(&mut d, n.id, &k)
    } else {
        set_attr(&mut d, n.id, &k, &v)
    }
    0
}

pub fn remove_attr_fn(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(k) = arg(m, p, len) else { return INVALID_STRING };
    remove_attr(&mut n.dom(), n.id, &k);
    0
}

/// Element functions taking a string argument and returning a status.
fn elem_string(h: &mut Host, m: &[u8], rid: i32, p: i32, len: i32, f: impl FnOnce(&mut Dom, Id, &str)) -> i32 {
    let Some(e) = elem(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(s) = read_str(m, p, len) else { return INVALID_STRING };
    f(&mut e.dom(), e.id, &s);
    0
}

pub fn set_text(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, s| {
        d.remove_children(n);
        let t = d.add(Data::Text(s.to_string()));
        d.append(n, t);
    })
}

pub fn set_html(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, s| {
        let nodes = parse_into(d, n, s);
        d.remove_children(n);
        for c in nodes {
            d.append(n, c);
        }
    })
}

pub fn prepend(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, s| {
        let nodes = parse_into(d, n, s);
        let first = d.n(n).first;
        for c in nodes {
            d.insert_before(n, c, first);
        }
    })
}

pub fn append(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, s| {
        for c in parse_into(d, n, s) {
            d.append(n, c);
        }
    })
}

pub fn children(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(e) = elem(h, rid) else { return INVALID_DESCRIPTOR };
    let ids = {
        let d = e.dom();
        d.children(e.id).filter(|&c| d.is_element(c)).collect()
    };
    h.put(Obj::Elements(List { doc: e.doc, ids }))
}

fn elem_value(h: &mut Host, rid: i32, f: impl FnOnce(&Dom, Id) -> String) -> i32 {
    let Some(e) = elem(h, rid) else { return INVALID_DESCRIPTOR };
    let v = f(&e.dom(), e.id);
    h.put_str(v)
}

pub fn base_uri(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    elem_value(h, rid, |d, _| d.base.clone())
}

pub fn own_text(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    elem_value(h, rid, text::own_text)
}

pub fn data(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let v = {
        let d = n.dom();
        match &d.n(n.id).data {
            Data::Element { .. } | Data::Document => text::data_of(&d, n.id),
            Data::Text(t) if text::is_data(&d, n.id) => t.clone(),
            Data::Comment(t) => t.clone(),
            _ => return INVALID_DESCRIPTOR,
        }
    };
    h.put_str(v)
}

pub fn id(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    elem_value(h, rid, |d, n| attr(d, n, "id").to_string())
}

pub fn tag_name(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    elem_value(h, rid, |d, n| d.tag(n).to_string())
}

pub fn class_name(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    elem_value(h, rid, |d, n| attr(d, n, "class").trim().to_string())
}

pub fn has_class_fn(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let Some(e) = elem(h, rid) else { return INVALID_DESCRIPTOR };
    let Some(c) = arg(m, p, len) else { return INVALID_STRING };
    has_class(&e.dom(), e.id, &c) as i32
}

pub fn add_class(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, c| {
        if !has_class(d, n, c) {
            let mut cl = classes(d, n);
            cl.push(c.to_string());
            set_attr(d, n, "class", &cl.join(" "));
        }
    })
}

pub fn remove_class(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    elem_string(h, m, rid, p, len, |d, n, c| {
        let keep: Vec<String> = classes(d, n).into_iter().filter(|x| x.to_lowercase() != c.to_lowercase()).collect();
        set_attr(d, n, "class", &keep.join(" "));
    })
}

fn elements(h: &Host, rid: i32) -> Option<List> {
    match h.get(rid) {
        Some(Obj::Elements(l)) => Some(l.clone()),
        _ => None,
    }
}

pub fn first(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(l) = elements(h, rid) else { return INVALID_DESCRIPTOR };
    put_node(h, &l.doc, l.ids.first().copied())
}

pub fn last(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(l) = elements(h, rid) else { return INVALID_DESCRIPTOR };
    put_node(h, &l.doc, l.ids.last().copied())
}

pub fn get(h: &mut Host, _: &mut [u8], rid: i32, i: i32) -> i32 {
    let l = match h.get(rid) {
        Some(Obj::Elements(l) | Obj::Nodes(l)) => l.clone(),
        _ => return INVALID_DESCRIPTOR,
    };
    put_node(h, &l.doc, usize::try_from(i).ok().and_then(|i| l.ids.get(i).copied()))
}

pub fn size(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    match h.get(rid) {
        Some(Obj::Elements(l) | Obj::Nodes(l)) => l.ids.len() as i32,
        _ => INVALID_DESCRIPTOR,
    }
}

pub fn parent(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let p = n.dom().n(n.id).parent;
    put_node(h, &n.doc, p)
}

pub fn siblings(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let (ids, is_el) = {
        let d = n.dom();
        let is_el = d.is_element(n.id);
        let ids = match d.n(n.id).parent {
            Some(p) => d.children(p).filter(|&c| c != n.id && (d.is_element(c) || !is_el)).collect(),
            None => Vec::new(),
        };
        (ids, is_el)
    };
    let l = List { doc: n.doc, ids };
    h.put(if is_el { Obj::Elements(l) } else { Obj::Nodes(l) })
}

fn step(h: &mut Host, rid: i32, forward: bool) -> i32 {
    let Some(n) = node(h, rid) else { return INVALID_DESCRIPTOR };
    let s = {
        let d = n.dom();
        let go = |x: Id| if forward { d.n(x).next } else { d.n(x).prev };
        let mut s = go(n.id);
        while d.is_element(n.id)
            && let Some(x) = s
            && !d.is_element(x)
        {
            s = go(x);
        }
        s
    };
    put_node(h, &n.doc, s)
}

pub fn next(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    step(h, rid, true)
}

pub fn previous(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    step(h, rid, false)
}

pub fn attr_fn(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let Some(k) = arg(m, p, len) else { return INVALID_STRING };
    let v = match h.get(rid) {
        Some(Obj::Elements(l)) => {
            let d = lock(&l.doc);
            l.ids.iter().find_map(|&e| node_attr(&d, e, &k)).unwrap_or_default()
        }
        Some(Obj::Node(n)) => node_attr(&n.dom(), n.id, &k).unwrap_or_default(),
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    h.put_str(v)
}

pub fn outer_html(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let v = match h.get(rid) {
        Some(Obj::Elements(l)) => {
            let d = lock(&l.doc);
            l.ids.iter().map(|&e| text::outer_html(&d, e)).collect::<Vec<_>>().join("\n")
        }
        Some(Obj::Node(n)) => text::outer_html(&n.dom(), n.id),
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    h.put_str(v)
}

pub fn remove(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let (doc, ids) = match h.get(rid) {
        Some(Obj::Elements(l)) => (l.doc.clone(), l.ids.clone()),
        Some(Obj::Node(n)) => (n.doc.clone(), vec![n.id]),
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    let mut d = lock(&doc);
    for n in ids {
        d.detach(n);
    }
    0
}

pub fn select_fn(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let Some(q) = arg(m, p, len) else { return INVALID_STRING };
    let (doc, roots) = match h.get(rid) {
        Some(Obj::Elements(l)) => (l.doc.clone(), l.ids.clone()),
        Some(Obj::Node(n)) => {
            if !n.dom().is_elem_or_doc(n.id) {
                return NO_RESULT;
            }
            (n.doc.clone(), vec![n.id])
        }
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    let sel = match select::compile(&q) {
        Ok(s) => s,
        Err(e) => {
            h.log(&format!("html: invalid selector {}: {e}", crate::defaults::go_quote(&q)));
            return INVALID_QUERY;
        }
    };
    let ids = select::select_all(&lock(&doc), &sel, &roots);
    h.put(Obj::Elements(List { doc, ids }))
}

pub fn select_first(h: &mut Host, m: &mut [u8], rid: i32, p: i32, len: i32) -> i32 {
    let r = select_fn(h, m, rid, p, len);
    if r < 0 {
        return r;
    }
    let Some(Obj::Elements(l)) = h.take(r) else { return NO_RESULT };
    put_node(h, &l.doc, l.ids.first().copied())
}

pub fn text_fn(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let v = match h.get(rid) {
        Some(Obj::Elements(l)) => {
            let d = lock(&l.doc);
            l.ids.iter().map(|&e| text::text_of(&d, e, true)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ")
        }
        Some(Obj::Node(n)) => {
            let d = n.dom();
            match &d.n(n.id).data {
                Data::Element { .. } | Data::Document => text::text_of(&d, n.id, true),
                Data::Text(t) if !text::is_data(&d, n.id) => {
                    let mut b = String::new();
                    text::append_normalized(&mut b, t);
                    b
                }
                _ => return NO_RESULT,
            }
        }
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    h.put_str(v)
}

pub fn untrimmed_text(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let v = match h.get(rid) {
        Some(Obj::Elements(l)) => {
            let d = lock(&l.doc);
            l.ids.iter().map(|&e| text::text_of(&d, e, false)).collect::<Vec<_>>().join(" ")
        }
        Some(Obj::Node(n)) => {
            let d = n.dom();
            match &d.n(n.id).data {
                Data::Element { .. } | Data::Document => text::text_of(&d, n.id, false),
                Data::Text(t) => t.clone(),
                _ => return NO_RESULT,
            }
        }
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    h.put_str(v)
}

pub fn html_fn(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let v = match h.get(rid) {
        Some(Obj::Elements(l)) => {
            let d = lock(&l.doc);
            l.ids.iter().map(|&e| text::inner_html(&d, e)).collect::<Vec<_>>().join("\n")
        }
        Some(Obj::Node(n)) => {
            let d = n.dom();
            if !d.is_elem_or_doc(n.id) {
                return NO_RESULT;
            }
            text::inner_html(&d, n.id)
        }
        None => return INVALID_DESCRIPTOR,
        _ => return NO_RESULT,
    };
    h.put_str(v)
}

pub fn link(r: &mut Registry) {
    host_fn!(r, "html", "parse", parse, (p: i32, n: i32, bp: i32, bn: i32) -> i32);
    host_fn!(r, "html", "parse_fragment", parse_fragment, (p: i32, n: i32, bp: i32, bn: i32) -> i32);
    host_fn!(r, "html", "escape", escape, (p: i32, n: i32) -> i32);
    host_fn!(r, "html", "unescape", unescape, (p: i32, n: i32) -> i32);
    host_fn!(r, "html", "kind", kind, (rid: i32) -> i32);
    host_fn!(r, "html", "child_nodes", child_nodes, (rid: i32) -> i32);
    host_fn!(r, "html", "has_attr", has_attr, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "set_attr", set_attr_fn, (rid: i32, kp: i32, kn: i32, vp: i32, vn: i32) -> i32);
    host_fn!(r, "html", "remove_attr", remove_attr_fn, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "set_text", set_text, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "set_html", set_html, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "prepend", prepend, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "append", append, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "children", children, (rid: i32) -> i32);
    host_fn!(r, "html", "base_uri", base_uri, (rid: i32) -> i32);
    host_fn!(r, "html", "own_text", own_text, (rid: i32) -> i32);
    host_fn!(r, "html", "data", data, (rid: i32) -> i32);
    host_fn!(r, "html", "id", id, (rid: i32) -> i32);
    host_fn!(r, "html", "tag_name", tag_name, (rid: i32) -> i32);
    host_fn!(r, "html", "class_name", class_name, (rid: i32) -> i32);
    host_fn!(r, "html", "has_class", has_class_fn, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "add_class", add_class, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "remove_class", remove_class, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "first", first, (rid: i32) -> i32);
    host_fn!(r, "html", "last", last, (rid: i32) -> i32);
    host_fn!(r, "html", "get", get, (rid: i32, i: i32) -> i32);
    host_fn!(r, "html", "size", size, (rid: i32) -> i32);
    host_fn!(r, "html", "parent", parent, (rid: i32) -> i32);
    host_fn!(r, "html", "siblings", siblings, (rid: i32) -> i32);
    host_fn!(r, "html", "next", next, (rid: i32) -> i32);
    host_fn!(r, "html", "previous", previous, (rid: i32) -> i32);
    host_fn!(r, "html", "attr", attr_fn, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "outer_html", outer_html, (rid: i32) -> i32);
    host_fn!(r, "html", "remove", remove, (rid: i32) -> i32);
    host_fn!(r, "html", "select", select_fn, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "select_first", select_first, (rid: i32, p: i32, n: i32) -> i32);
    host_fn!(r, "html", "text", text_fn, (rid: i32) -> i32);
    host_fn!(r, "html", "untrimmed_text", untrimmed_text, (rid: i32) -> i32);
    host_fn!(r, "html", "html", html_fn, (rid: i32) -> i32);
}
