//! CSS selectors with cascadia's semantics (what the Go version used), on the selectors crate:
//! jsoup's :eq/:lt/:gt and unquoted attribute values are rewritten first, and :contains /
//! :containsOwn are case-insensitive substring tests. Regex :matches is not supported.

use super::dom::{Data, Dom, Id};
use super::text;
use cssparser::ToCss;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::context::{MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches};
use selectors::parser::{ParseRelative, SelectorParseErrorKind};
use selectors::{Element, OpaqueElement, SelectorList};
use std::fmt;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct S(pub String);

impl<'a> From<&'a str> for S {
    fn from(s: &'a str) -> S {
        S(s.to_string())
    }
}

impl AsRef<str> for S {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl ToCss for S {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(&self.0)
    }
}

impl precomputed_hash::PrecomputedHash for S {
    fn precomputed_hash(&self) -> u32 {
        self.0.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pseudo {
    Contains(String),
    ContainsOwn(String),
}

impl ToCss for Pseudo {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        match self {
            Pseudo::Contains(s) => write!(dest, ":contains({s:?})"),
            Pseudo::ContainsOwn(s) => write!(dest, ":containsOwn({s:?})"),
        }
    }
}

impl selectors::parser::NonTSPseudoClass for Pseudo {
    fn is_active_or_hover(&self) -> bool {
        false
    }
    fn is_user_action_state(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoPseudoElement {}

impl ToCss for NoPseudoElement {
    fn to_css<W: fmt::Write>(&self, _: &mut W) -> fmt::Result {
        match *self {}
    }
}

impl selectors::parser::PseudoElement for NoPseudoElement {}

#[derive(Clone, Debug)]
pub struct Impl;

impl selectors::SelectorImpl for Impl {
    type ExtraMatchingData<'a> = ();
    type AttrValue = S;
    type Identifier = S;
    type LocalName = S;
    type NamespaceUrl = S;
    type NamespacePrefix = S;
    type BorrowedNamespaceUrl = S;
    type BorrowedLocalName = S;
    type NonTSPseudoClass = Pseudo;
    type PseudoElement = NoPseudoElement;
}

struct P;

impl<'i> selectors::Parser<'i> for P {
    type Impl = Impl;
    type Error = SelectorParseErrorKind;

    fn parse_has(&self) -> bool {
        true
    }
    fn parse_is_and_where(&self) -> bool {
        true
    }
    fn parse_non_ts_functional_pseudo_class(
        &self,
        name: &str,
        p: &mut cssparser::Parser<'i>,
        _after_part: bool,
    ) -> Result<Pseudo, cssparser::ParseError<SelectorParseErrorKind>> {
        let own = name.eq_ignore_ascii_case("containsown");
        if !own && !name.eq_ignore_ascii_case("contains") {
            return Err(cssparser::ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement));
        }
        let v = p.expect_ident_or_string()?.to_lowercase();
        Ok(if own { Pseudo::ContainsOwn(v) } else { Pseudo::Contains(v) })
    }
}

#[derive(Clone, Copy)]
pub struct El<'a> {
    pub d: &'a Dom,
    pub id: Id,
}

impl fmt::Debug for El<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} #{}>", self.d.tag(self.id), self.id)
    }
}

impl<'a> El<'a> {
    fn sibling_el(&self, mut next: Option<Id>, forward: bool) -> Option<Self> {
        while let Some(s) = next {
            if self.d.is_element(s) {
                return Some(El { d: self.d, id: s });
            }
            next = if forward { self.d.n(s).next } else { self.d.n(s).prev };
        }
        None
    }
}

impl<'a> Element for El<'a> {
    type Impl = Impl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(self.d.n(self.id))
    }
    fn parent_element(&self) -> Option<Self> {
        let p = self.d.n(self.id).parent?;
        self.d.is_element(p).then_some(El { d: self.d, id: p })
    }
    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }
    fn is_pseudo_element(&self) -> bool {
        false
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.sibling_el(self.d.n(self.id).prev, false)
    }
    fn next_sibling_element(&self) -> Option<Self> {
        self.sibling_el(self.d.n(self.id).next, true)
    }
    fn first_element_child(&self) -> Option<Self> {
        self.sibling_el(self.d.n(self.id).first, true)
    }
    fn is_html_element_in_html_document(&self) -> bool {
        true
    }
    fn has_local_name(&self, name: &S) -> bool {
        self.d.tag(self.id) == name.0
    }
    fn has_namespace(&self, _: &S) -> bool {
        true
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.d.tag(self.id) == other.d.tag(other.id)
    }
    fn attr_matches(&self, _: &NamespaceConstraint<&S>, local_name: &S, op: &AttrSelectorOperation<&S>) -> bool {
        self.d.attrs(self.id).iter().any(|a| a.key == local_name.0 && op.eval_str(&a.val))
    }
    fn match_non_ts_pseudo_class(&self, pc: &Pseudo, _: &mut MatchingContext<Impl>) -> bool {
        match pc {
            Pseudo::Contains(v) => {
                let mut b = String::new();
                text::node_text(self.d, self.id, &mut b);
                b.to_lowercase().contains(v.as_str())
            }
            Pseudo::ContainsOwn(v) => text::node_own_text(self.d, self.id).to_lowercase().contains(v.as_str()),
        }
    }
    fn match_pseudo_element(&self, pe: &NoPseudoElement, _: &mut MatchingContext<Impl>) -> bool {
        match *pe {}
    }
    fn apply_selector_flags(&self, _: selectors::matching::ElementSelectorFlags) {}
    fn is_link(&self) -> bool {
        false
    }
    fn is_html_slot_element(&self) -> bool {
        false
    }
    fn has_id(&self, id: &S, cs: CaseSensitivity) -> bool {
        self.d.attrs(self.id).iter().any(|a| a.key == "id" && cs.eq(a.val.as_bytes(), id.0.as_bytes()))
    }
    fn has_class(&self, name: &S, cs: CaseSensitivity) -> bool {
        self.d
            .attrs(self.id)
            .iter()
            .filter(|a| a.key == "class")
            .any(|a| a.val.split([' ', '\t', '\n', '\r', '\u{c}']).any(|c| cs.eq(c.as_bytes(), name.0.as_bytes())))
    }
    fn has_custom_state(&self, _: &S) -> bool {
        false
    }
    fn imported_part(&self, _: &S) -> Option<S> {
        None
    }
    fn is_part(&self, _: &S) -> bool {
        false
    }
    /// cascadia's :empty: no element children and only whitespace text.
    fn is_empty(&self) -> bool {
        self.d.children(self.id).all(|c| match &self.d.n(c).data {
            Data::Element { .. } => false,
            Data::Text(t) => t.trim().is_empty(),
            _ => true,
        })
    }
    fn is_root(&self) -> bool {
        self.d.n(self.id).parent.is_none_or(|p| matches!(self.d.n(p).data, Data::Document))
    }
    fn add_element_unique_hashes(&self, _: &mut selectors::bloom::BloomFilter) -> bool {
        false
    }
}

pub type Selector = SelectorList<Impl>;

/// Rewrites jsoup-only syntax into CSS cascadia/selectors accept.
pub fn rewrite(q: &str) -> String {
    rewrite_index(&quote_attrs(q))
}

/// `[k=v w]` with an unquoted value becomes `[k="v w"]` (jsoup accepts any unquoted value).
fn quote_attrs(q: &str) -> String {
    let b = q.as_bytes();
    let mut out = String::with_capacity(q.len() + 8);
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'['
            && let Some((end, rep)) = quote_attr_at(q, i)
        {
            out.push_str(&q[last..i]);
            out.push_str(&rep);
            i = end;
            last = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&q[last..]);
    out
}

/// Matches `\[\s*([^\s~|^$*!=\]]+)\s*([~|^$*!]?=)\s*([^"'\]\s][^\]]*?)\s*\]` at q[i].
fn quote_attr_at(q: &str, i: usize) -> Option<(usize, String)> {
    let b = q.as_bytes();
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c');
    let mut j = i + 1;
    while j < b.len() && ws(b[j]) {
        j += 1;
    }
    let ks = j;
    while j < b.len() && !ws(b[j]) && !b"~|^$*!=]".contains(&b[j]) {
        j += 1;
    }
    if j == ks {
        return None;
    }
    let key = &q[ks..j];
    while j < b.len() && ws(b[j]) {
        j += 1;
    }
    let os = j;
    if j < b.len() && b"~|^$*!".contains(&b[j]) {
        j += 1;
    }
    if j >= b.len() || b[j] != b'=' {
        return None;
    }
    j += 1;
    let op = &q[os..j];
    while j < b.len() && ws(b[j]) {
        j += 1;
    }
    if j >= b.len() || b"\"']".contains(&b[j]) || ws(b[j]) {
        return None;
    }
    let vs = j;
    let close = vs + q[vs..].find(']')?;
    let val = q[vs..close].trim_end_matches(|c: char| c.is_ascii() && ws(c as u8));
    let mut quoted = String::from("\"");
    for c in val.chars() {
        if c == '"' || c == '\\' {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    Some((close + 1, format!("[{key}{op}{quoted}]")))
}

/// `:eq(n)`, `:lt(n)`, `:gt(n)` become nth-child equivalents.
fn rewrite_index(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    let mut rest = q;
    while let Some(p) = rest.find(':') {
        out.push_str(&rest[..p]);
        let tail = &rest[p..];
        if let Some((len, rep)) = index_at(tail) {
            out.push_str(&rep);
            rest = &tail[len..];
        } else {
            out.push(':');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn index_at(s: &str) -> Option<(usize, String)> {
    let kind = ["eq", "lt", "gt"].into_iter().find(|k| s[1..].starts_with(&format!("{k}(")))?;
    let b = s.as_bytes();
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c');
    let mut j = 4;
    while j < b.len() && ws(b[j]) {
        j += 1;
    }
    let ds = j;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    if j == ds {
        return None;
    }
    // Go's Atoi fails on overflow and yields 0
    let n: i64 = s[ds..j].parse().unwrap_or(0);
    while j < b.len() && ws(b[j]) {
        j += 1;
    }
    if j >= b.len() || b[j] != b')' {
        return None;
    }
    let rep = match kind {
        "eq" => format!(":nth-child({})", n + 1),
        "lt" => format!(":nth-child(-n+{n})"),
        _ => format!(":nth-child(n+{})", n + 2),
    };
    Some((j + 1, rep))
}

pub fn compile(q: &str) -> Result<Selector, String> {
    let q = rewrite(q);
    let mut p = cssparser::Parser::new(&q);
    SelectorList::parse(&P, &mut p, ParseRelative::No).map_err(|e| format!("{:?}", e.kind))
}

/// Matches roots and their descendants (jsoup includes the root), deduplicated, in order.
pub fn select_all(d: &Dom, sel: &Selector, roots: &[Id]) -> Vec<Id> {
    let mut caches = SelectorCaches::default();
    let mut ctx = MatchingContext::new(MatchingMode::Normal, None, &mut caches, QuirksMode::NoQuirks, NeedsSelectorFlags::No, MatchingForInvalidation::No);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut all = Vec::new();
    for &r in roots {
        all.clear();
        d.descendants(r, &mut all);
        for &n in &all {
            if d.is_element(n) && selectors::matching::matches_selector_list(sel, El { d, id: n }, &mut ctx) && (roots.len() == 1 || seen.insert(n)) {
                out.push(n);
            }
        }
    }
    out
}
