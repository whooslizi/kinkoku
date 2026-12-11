//! Models mirror aidoku-rs structs; field order is the postcard wire order. Empty strings and
//! None slices encode as None.

use kinkoku_abi::{Dec, Enc};
use kinkoku_store::json::{Value, is_empty, is_false, ser_f32};
use serde::{Deserialize, Serialize, Serializer};

fn opt_vec_empty<T>(v: &Option<Vec<T>>) -> bool {
    v.as_ref().is_none_or(Vec::is_empty)
}

fn ser_opt_f32<S: Serializer>(v: &Option<f32>, s: S) -> Result<S::Ok, S::Error> {
    ser_f32(&v.unwrap_or(0.0), s)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Manga {
    pub key: String,
    pub title: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub cover: String,
    #[serde(skip_serializing_if = "opt_vec_empty")]
    pub artists: Option<Vec<String>>,
    #[serde(skip_serializing_if = "opt_vec_empty")]
    pub authors: Option<Vec<String>>,
    #[serde(skip_serializing_if = "is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "opt_vec_empty")]
    pub tags: Option<Vec<String>>,
    /// 0 unknown, 1 ongoing, 2 completed, 3 cancelled, 4 hiatus
    pub status: u8,
    /// 0 unknown, 1 safe, 2 suggestive, 3 nsfw
    #[serde(rename = "contentRating")]
    pub content_rating: u8,
    /// 0 unknown, 1 ltr, 2 rtl, 3 vertical, 4 webtoon
    pub viewer: u8,
    #[serde(skip)]
    pub update_strategy: u8,
    #[serde(skip)]
    pub next_update_time: Option<i64>,
    #[serde(skip_serializing_if = "opt_vec_empty")]
    pub chapters: Option<Vec<Chapter>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Chapter {
    pub key: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser_opt_f32")]
    pub number: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser_opt_f32")]
    pub volume: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<i64>,
    #[serde(skip_serializing_if = "opt_vec_empty")]
    pub scanlators: Option<Vec<String>>,
    #[serde(skip_serializing_if = "is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub language: String,
    #[serde(skip)]
    pub thumbnail: String,
    #[serde(skip_serializing_if = "is_false")]
    pub locked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MangaPageResult {
    pub entries: Vec<Manga>,
    #[serde(rename = "hasNextPage")]
    pub has_next_page: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Listing {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "kinkoku_store::json::is_zero")]
    pub kind: u8,
}

impl<'de> Deserialize<'de> for Listing {
    /// Accepts source.json's short form, a bare listing name.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let l = match &v {
            Value::String(name) => Listing { id: name.clone(), name: name.clone(), kind: 0 },
            Value::Object(_) => {
                let id = s("id");
                let name = s("name");
                let kind = v.get("kind").and_then(Value::as_f64).map_or(0, |k| k as u8);
                Listing { name: if name.is_empty() { id.clone() } else { name }, id, kind }
            }
            Value::Null => Listing::default(),
            _ => return Err(serde::de::Error::custom("json: cannot unmarshal into Go value of type source.Listing")),
        };
        Ok(l)
    }
}

pub const PAGE_URL: u64 = 0;
pub const PAGE_TEXT: u64 = 1;
pub const PAGE_IMAGE: u64 = 2;
pub const PAGE_ZIP: u64 = 3;

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub kind: u64,
    /// PAGE_URL, or zip URL
    pub url: String,
    /// PAGE_URL only, None = None
    pub context: Option<Vec<(String, String)>>,
    /// PAGE_TEXT, or zip file path
    pub text: String,
    /// PAGE_IMAGE descriptor
    pub image: i32,
}

/// What a search sends; JSON form: {"type":"text|sort|check|select|multiselect|range","id":...}.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FilterValue {
    #[serde(rename = "type", deserialize_with = "kinkoku_store::json::null_default")]
    pub kind: String,
    #[serde(deserialize_with = "kinkoku_store::json::null_default")]
    pub id: String,
    /// text/select: string, check: number
    pub value: Value,
    #[serde(deserialize_with = "kinkoku_store::json::null_default")]
    pub index: i32,
    #[serde(deserialize_with = "kinkoku_store::json::null_default")]
    pub ascending: bool,
    #[serde(deserialize_with = "kinkoku_store::json::null_default")]
    pub included: Vec<String>,
    #[serde(deserialize_with = "kinkoku_store::json::null_default")]
    pub excluded: Vec<String>,
    pub from: Option<f32>,
    pub to: Option<f32>,
}

fn opt_str(e: &mut Enc, s: &str) {
    e.bool(!s.is_empty());
    if !s.is_empty() {
        e.str(s)
    }
}

fn opt_f32(e: &mut Enc, f: Option<f32>) {
    e.bool(f.is_some());
    if let Some(f) = f {
        e.f32(f)
    }
}

impl Manga {
    pub fn encode(&self, e: &mut Enc) {
        e.str(&self.key);
        e.str(&self.title);
        opt_str(e, &self.cover);
        e.opt_strs(self.artists.as_deref());
        e.opt_strs(self.authors.as_deref());
        opt_str(e, &self.description);
        opt_str(e, &self.url);
        e.opt_strs(self.tags.as_deref());
        e.uvarint(self.status as u64);
        e.uvarint(self.content_rating as u64);
        e.uvarint(self.viewer as u64);
        e.uvarint(self.update_strategy as u64);
        e.bool(self.next_update_time.is_some());
        if let Some(t) = self.next_update_time {
            e.varint(t);
        }
        e.bool(self.chapters.is_some());
        if let Some(cs) = &self.chapters {
            e.uvarint(cs.len() as u64);
            for c in cs {
                c.encode(e);
            }
        }
    }

    pub fn decode(d: &mut Dec) -> Manga {
        let mut m = Manga { key: d.str(), title: d.str(), ..Default::default() };
        m.cover = d.opt_str().unwrap_or_default();
        m.artists = d.opt_strs();
        m.authors = d.opt_strs();
        m.description = d.opt_str().unwrap_or_default();
        m.url = d.opt_str().unwrap_or_default();
        m.tags = d.opt_strs();
        m.status = d.uvarint() as u8;
        m.content_rating = d.uvarint() as u8;
        m.viewer = d.uvarint() as u8;
        m.update_strategy = d.uvarint() as u8;
        if d.opt() {
            m.next_update_time = Some(d.varint());
        }
        if d.opt() {
            let n = d.len();
            let mut cs = Vec::with_capacity(n);
            for _ in 0..n {
                if d.err.is_some() {
                    break;
                }
                cs.push(Chapter::decode(d));
            }
            m.chapters = Some(cs);
        }
        m
    }
}

impl Chapter {
    pub fn encode(&self, e: &mut Enc) {
        e.str(&self.key);
        opt_str(e, &self.title);
        opt_f32(e, self.number);
        opt_f32(e, self.volume);
        e.bool(self.date.is_some());
        if let Some(t) = self.date {
            e.varint(t);
        }
        e.opt_strs(self.scanlators.as_deref());
        opt_str(e, &self.url);
        opt_str(e, &self.language);
        opt_str(e, &self.thumbnail);
        e.bool(self.locked);
    }

    pub fn decode(d: &mut Dec) -> Chapter {
        let mut c = Chapter { key: d.str(), title: d.opt_str().unwrap_or_default(), ..Default::default() };
        if d.opt() {
            c.number = Some(d.f32());
        }
        if d.opt() {
            c.volume = Some(d.f32());
        }
        if d.opt() {
            c.date = Some(d.varint());
        }
        c.scanlators = d.opt_strs();
        c.url = d.opt_str().unwrap_or_default();
        c.language = d.opt_str().unwrap_or_default();
        c.thumbnail = d.opt_str().unwrap_or_default();
        c.locked = d.bool();
        c
    }
}

impl MangaPageResult {
    pub fn decode(d: &mut Dec) -> MangaPageResult {
        let n = d.len();
        let mut r = MangaPageResult { entries: Vec::with_capacity(n), has_next_page: false };
        for _ in 0..n {
            if d.err.is_some() {
                break;
            }
            r.entries.push(Manga::decode(d));
        }
        r.has_next_page = d.bool();
        r
    }
}

impl Listing {
    pub fn encode(&self, e: &mut Enc) {
        e.str(&self.id);
        e.str(&self.name);
        e.uvarint(self.kind as u64);
    }

    pub fn decode(d: &mut Dec) -> Listing {
        Listing { id: d.str(), name: d.str(), kind: d.uvarint() as u8 }
    }
}

impl Page {
    pub fn decode(d: &mut Dec) -> Page {
        let mut p = Page { kind: d.uvarint(), ..Default::default() };
        match p.kind {
            PAGE_URL => {
                p.url = d.str();
                if d.opt() {
                    p.context = Some(d.map());
                }
            }
            PAGE_TEXT => p.text = d.str(),
            PAGE_IMAGE => p.image = d.varint() as i32,
            PAGE_ZIP => {
                p.url = d.str();
                p.text = d.str();
            }
            k => {
                if d.err.is_none() {
                    d.err = Some(format!("unknown page content {k}"));
                }
            }
        }
        d.opt_str(); // thumbnail
        d.bool(); // has_description
        d.opt_str(); // description
        p
    }
}

impl FilterValue {
    pub fn encode(&self, e: &mut Enc) -> Result<(), String> {
        let s = || self.value.as_str().unwrap_or("").to_string();
        match self.kind.as_str() {
            "text" => {
                e.uvarint(0);
                e.str(&self.id);
                e.str(&s());
            }
            "sort" => {
                e.uvarint(1);
                e.str(&self.id);
                e.varint(self.index as i64);
                e.bool(self.ascending);
            }
            "check" => {
                e.uvarint(2);
                e.str(&self.id);
                e.varint(self.value.as_f64().unwrap_or(0.0) as i64);
            }
            "select" => {
                e.uvarint(3);
                e.str(&self.id);
                e.str(&s());
            }
            "multiselect" => {
                e.uvarint(4);
                e.str(&self.id);
                e.strs(&self.included);
                e.strs(&self.excluded);
            }
            "range" => {
                e.uvarint(5);
                e.str(&self.id);
                opt_f32(e, self.from);
                opt_f32(e, self.to);
            }
            t => return Err(format!("unknown filter type {}", kinkoku_abi::defaults::go_quote(t))),
        }
        Ok(())
    }
}
