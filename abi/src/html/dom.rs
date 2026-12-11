//! A small arena DOM shaped like Go's x/net/html tree (templates hold their contents as
//! children, attributes keep the namespace prefix), filled by html5ever.

use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, LocalName, Namespace, QualName, local_name, namespace_url, ns};
use std::borrow::Cow;
use std::cell::{Ref, RefCell};

pub type Id = u32;

#[derive(Clone, Debug)]
pub struct Attr {
    /// Go's Attribute.Namespace: "" for plain attributes, "xlink"/"xml"/"xmlns" for foreign ones.
    pub ns: String,
    pub key: String,
    pub val: String,
}

#[derive(Debug)]
pub enum Data {
    Document,
    Doctype { name: String, public: String, system: String },
    Element { name: QualName, attrs: Vec<Attr> },
    Text(String),
    Comment(String),
}

#[derive(Debug)]
pub struct Node {
    pub parent: Option<Id>,
    pub prev: Option<Id>,
    pub next: Option<Id>,
    pub first: Option<Id>,
    pub last: Option<Id>,
    pub data: Data,
}

#[derive(Debug, Default)]
pub struct Dom {
    pub nodes: Vec<Node>,
    /// The document's base URL, shared by all its nodes.
    pub base: String,
}

impl Dom {
    pub fn add(&mut self, data: Data) -> Id {
        self.nodes.push(Node { parent: None, prev: None, next: None, first: None, last: None, data });
        (self.nodes.len() - 1) as Id
    }

    pub fn n(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn is_element(&self, id: Id) -> bool {
        matches!(self.n(id).data, Data::Element { .. })
    }

    /// Go's isElement: elements and the document.
    pub fn is_elem_or_doc(&self, id: Id) -> bool {
        matches!(self.n(id).data, Data::Element { .. } | Data::Document)
    }

    /// Go's Node.Data for an element: its local name.
    pub fn tag(&self, id: Id) -> &str {
        match &self.n(id).data {
            Data::Element { name, .. } => &name.local,
            _ => "",
        }
    }

    /// Go's Node.Namespace.
    pub fn ns(&self, id: Id) -> &'static str {
        match &self.n(id).data {
            Data::Element { name, .. } if name.ns == ns!(svg) => "svg",
            Data::Element { name, .. } if name.ns == ns!(mathml) => "math",
            _ => "",
        }
    }

    pub fn attrs(&self, id: Id) -> &[Attr] {
        match &self.n(id).data {
            Data::Element { attrs, .. } => attrs,
            _ => &[],
        }
    }

    pub fn attrs_mut(&mut self, id: Id) -> Option<&mut Vec<Attr>> {
        match &mut self.nodes[id as usize].data {
            Data::Element { attrs, .. } => Some(attrs),
            _ => None,
        }
    }

    pub fn text(&self, id: Id) -> Option<&str> {
        match &self.n(id).data {
            Data::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn children(&self, id: Id) -> Children<'_> {
        Children { dom: self, next: self.n(id).first }
    }

    pub fn append(&mut self, parent: Id, child: Id) {
        let last = self.n(parent).last;
        {
            let c = &mut self.nodes[child as usize];
            c.parent = Some(parent);
            c.prev = last;
            c.next = None;
        }
        match last {
            Some(l) => self.nodes[l as usize].next = Some(child),
            None => self.nodes[parent as usize].first = Some(child),
        }
        self.nodes[parent as usize].last = Some(child);
    }

    pub fn insert_before(&mut self, parent: Id, child: Id, before: Option<Id>) {
        let Some(b) = before else { return self.append(parent, child) };
        let prev = self.n(b).prev;
        {
            let c = &mut self.nodes[child as usize];
            c.parent = Some(parent);
            c.prev = prev;
            c.next = Some(b);
        }
        self.nodes[b as usize].prev = Some(child);
        match prev {
            Some(p) => self.nodes[p as usize].next = Some(child),
            None => self.nodes[parent as usize].first = Some(child),
        }
    }

    pub fn detach(&mut self, id: Id) {
        let (parent, prev, next) = {
            let n = self.n(id);
            (n.parent, n.prev, n.next)
        };
        let Some(p) = parent else { return };
        match prev {
            Some(x) => self.nodes[x as usize].next = next,
            None => self.nodes[p as usize].first = next,
        }
        match next {
            Some(x) => self.nodes[x as usize].prev = prev,
            None => self.nodes[p as usize].last = prev,
        }
        let n = &mut self.nodes[id as usize];
        n.parent = None;
        n.prev = None;
        n.next = None;
    }

    pub fn remove_children(&mut self, id: Id) {
        while let Some(c) = self.n(id).first {
            self.detach(c);
        }
    }

    /// Appends text, merging with a preceding text node as the parser does.
    fn append_text(&mut self, parent: Id, before: Option<Id>, s: &str) {
        let prev = match before {
            Some(b) => self.n(b).prev,
            None => self.n(parent).last,
        };
        if let Some(p) = prev
            && let Data::Text(t) = &mut self.nodes[p as usize].data
        {
            t.push_str(s);
            return;
        }
        let t = self.add(Data::Text(s.to_string()));
        self.insert_before(parent, t, before);
    }

    /// The first element with this local name, in document order.
    pub fn find_tag(&self, id: Id, tag: &str) -> Option<Id> {
        if self.is_element(id) && self.tag(id) == tag {
            return Some(id);
        }
        self.children(id).find_map(|c| self.find_tag(c, tag))
    }

    /// Document order from id, id included.
    pub fn descendants(&self, id: Id, out: &mut Vec<Id>) {
        out.push(id);
        for c in self.children(id) {
            self.descendants(c, out);
        }
    }
}

pub struct Children<'a> {
    dom: &'a Dom,
    next: Option<Id>,
}

impl Iterator for Children<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        let c = self.next?;
        self.next = self.dom.n(c).next;
        Some(c)
    }
}

fn attr_of(a: Attribute) -> Attr {
    let ns = match a.name.prefix {
        Some(p) => p.to_string(),
        None => String::new(),
    };
    Attr { ns, key: a.name.local.to_string(), val: a.value.to_string() }
}

struct Sink<'a> {
    dom: RefCell<&'a mut Dom>,
    doc: Id,
}

impl<'a> TreeSink for Sink<'a> {
    type Handle = Id;
    type Output = ();
    type ElemName<'b>
        = Ref<'b, QualName>
    where
        Self: 'b;

    fn finish(self) {}
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> Id {
        self.doc
    }
    fn elem_name<'b>(&'b self, target: &'b Id) -> Ref<'b, QualName> {
        Ref::map(self.dom.borrow(), |d| match &d.n(*target).data {
            Data::Element { name, .. } => name,
            _ => panic!("not an element"),
        })
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _: ElementFlags) -> Id {
        self.dom.borrow_mut().add(Data::Element { name, attrs: attrs.into_iter().map(attr_of).collect() })
    }
    fn create_comment(&self, text: StrTendril) -> Id {
        self.dom.borrow_mut().add(Data::Comment(text.to_string()))
    }
    fn create_pi(&self, _: StrTendril, data: StrTendril) -> Id {
        // HTML has no processing instructions; Go's tokenizer turns them into comments.
        self.dom.borrow_mut().add(Data::Comment(data.to_string()))
    }
    fn append(&self, parent: &Id, child: NodeOrText<Id>) {
        let mut d = self.dom.borrow_mut();
        match child {
            NodeOrText::AppendNode(n) => d.append(*parent, n),
            NodeOrText::AppendText(t) => d.append_text(*parent, None, &t),
        }
    }
    fn append_based_on_parent_node(&self, element: &Id, prev: &Id, child: NodeOrText<Id>) {
        if self.dom.borrow().n(*element).parent.is_some() { self.append_before_sibling(element, child) } else { self.append(prev, child) }
    }
    fn append_doctype_to_document(&self, name: StrTendril, public: StrTendril, system: StrTendril) {
        let mut d = self.dom.borrow_mut();
        let n = d.add(Data::Doctype { name: name.to_string(), public: public.to_string(), system: system.to_string() });
        d.append(self.doc, n);
    }
    fn get_template_contents(&self, target: &Id) -> Id {
        *target
    }
    fn same_node(&self, x: &Id, y: &Id) -> bool {
        x == y
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, sibling: &Id, child: NodeOrText<Id>) {
        let mut d = self.dom.borrow_mut();
        let Some(parent) = d.n(*sibling).parent else { return };
        match child {
            NodeOrText::AppendNode(n) => {
                d.detach(n);
                d.insert_before(parent, n, Some(*sibling))
            }
            NodeOrText::AppendText(t) => d.append_text(parent, Some(*sibling), &t),
        }
    }
    fn add_attrs_if_missing(&self, target: &Id, attrs: Vec<Attribute>) {
        let mut d = self.dom.borrow_mut();
        let Some(list) = d.attrs_mut(*target) else { return };
        for a in attrs {
            let a = attr_of(a);
            if !list.iter().any(|x| x.key == a.key && x.ns == a.ns) {
                list.push(a);
            }
        }
    }
    fn remove_from_parent(&self, target: &Id) {
        self.dom.borrow_mut().detach(*target)
    }
    fn reparent_children(&self, node: &Id, new_parent: &Id) {
        let mut d = self.dom.borrow_mut();
        while let Some(c) = d.n(*node).first {
            d.detach(c);
            d.append(*new_parent, c);
        }
    }
}

/// Parses a whole document into a fresh arena; returns it with the document node (id 0).
pub fn parse(s: &str) -> Dom {
    let mut dom = Dom::default();
    let doc = dom.add(Data::Document);
    let sink = Sink { dom: RefCell::new(&mut dom), doc };
    html5ever::parse_document(sink, Default::default()).one(StrTendril::from(s));
    dom
}

/// Go's html.ParseFragment with a context element: returns the new top-level nodes, detached.
pub fn parse_fragment(dom: &mut Dom, s: &str, ctx: QualName) -> Vec<Id> {
    let doc = dom.add(Data::Document);
    {
        let sink = Sink { dom: RefCell::new(&mut *dom), doc };
        html5ever::parse_fragment(sink, Default::default(), ctx, Vec::new(), true).one(StrTendril::from(s));
    }
    // html5ever puts the fragment under an <html> root element
    let root = dom.n(doc).first.unwrap_or(doc);
    let nodes: Vec<Id> = dom.children(root).collect();
    for &n in &nodes {
        dom.detach(n);
    }
    nodes
}

pub fn qual(dom: &Dom, id: Id) -> QualName {
    match &dom.n(id).data {
        Data::Element { name, .. } => name.clone(),
        _ => body(),
    }
}

pub fn body() -> QualName {
    QualName::new(None, ns!(html), local_name!("body"))
}

#[allow(dead_code)]
fn _types(_: LocalName, _: Namespace) {}
#[allow(unused_imports)]
use namespace_url as _;
