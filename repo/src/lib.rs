//! Aidoku source lists (index.min.json) and installed sources.

use kinkoku_abi::Client;
use kinkoku_source::{Listing, io_err};
use kinkoku_store::json::{Value, is_empty, is_zero};
use kinkoku_store::url::Url;
use serde::{Serialize, Serializer};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: i64,
    #[serde(rename = "iconURL", skip_serializing_if = "is_empty")]
    pub icon_url: String,
    #[serde(rename = "downloadURL")]
    pub download_url: String,
    #[serde(skip_serializing_if = "opt_empty")]
    pub languages: Option<Vec<String>>,
    #[serde(rename = "contentRating")]
    pub rating: i64,
    #[serde(rename = "baseURL", skip_serializing_if = "is_empty")]
    pub base_url: String,
}

fn opt_empty(v: &Option<Vec<String>>) -> bool {
    v.as_ref().is_none_or(Vec::is_empty)
}

/// Go's nil slice: null when None.
fn ser_opt_vec<S: Serializer, T: Serialize>(v: &Option<Vec<T>>, s: S) -> Result<S::Ok, S::Error> {
    v.serialize(s)
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Repo {
    pub url: String,
    pub name: String,
    #[serde(serialize_with = "ser_opt_vec")]
    pub sources: Option<Vec<Entry>>,
}

/// What kinkoku records next to an unpacked source.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Installed {
    #[serde(skip_serializing_if = "is_empty")]
    pub repo: String,
    pub version: i64,
    #[serde(skip_serializing_if = "opt_empty")]
    pub unsupported: Option<Vec<String>>,
}

impl Installed {
    pub fn unsupported(&self) -> &[String] {
        self.unsupported.as_deref().unwrap_or(&[])
    }
}

/// Go's json.Unmarshal matches field names case-insensitively; so does this.
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let o = v.as_object()?;
    o.get(key).or_else(|| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v))
}

fn s(v: &Value, key: &str) -> String {
    field(v, key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn int(v: &Value, key: &str) -> i64 {
    field(v, key).and_then(Value::as_i64).unwrap_or(0)
}

fn strs(v: &Value, key: &str) -> Option<Vec<String>> {
    field(v, key).and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
}

fn entry(v: &Value) -> Entry {
    Entry {
        id: s(v, "id"),
        name: s(v, "name"),
        version: int(v, "version"),
        icon_url: s(v, "iconURL"),
        download_url: s(v, "downloadURL"),
        languages: strs(v, "languages"),
        rating: int(v, "contentRating"),
        base_url: s(v, "baseURL"),
    }
}

/// Decodes a source list the way Go's json.Unmarshal into Repo did, with its error messages.
fn parse_repo(b: &[u8]) -> Result<Repo, String> {
    if let Some(e) = kinkoku_store::json::go_syntax_error(b) {
        return Err(e);
    }
    let v: Value = kinkoku_store::json::from_slice(b).map_err(|e| e.to_string())?;
    match &v {
        Value::Object(_) => {}
        Value::Null => return Ok(Repo::default()),
        other => return Err(format!("json: cannot unmarshal {} into Go value of type repo.Repo", go_kind(other))),
    }
    if let Some(src) = field(&v, "sources")
        && !src.is_array()
        && !src.is_null()
    {
        return Err(format!("json: cannot unmarshal {} into Go struct field Repo.sources of type []repo.Entry", go_kind(src)));
    }
    Ok(Repo { url: s(&v, "url"), name: s(&v, "name"), sources: field(&v, "sources").and_then(Value::as_array).map(|a| a.iter().map(entry).collect()) })
}

fn go_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn repos_from(v: Value) -> Vec<Repo> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|r| Repo {
                url: s(r, "url"),
                name: s(r, "name"),
                sources: field(r, "sources").and_then(Value::as_array).map(|a| a.iter().map(entry).collect()),
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub struct Manager {
    pub data: PathBuf,
    pub client: Arc<dyn Client>,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstalledSource {
    pub id: String,
    pub name: String,
    pub version: i64,
    pub languages: Option<Vec<String>>,
    pub listings: Vec<Listing>,
    #[serde(skip_serializing_if = "opt_empty")]
    pub unsupported: Option<Vec<String>>,
    pub supported: bool,
}

/// Reads kinkoku.json; a missing or unreadable file is an empty record, as in Go.
pub fn read_installed(dir: &Path) -> Installed {
    let mut v = Value::Null;
    let _ = kinkoku_store::read_json(&dir.join("kinkoku.json"), &mut v);
    Installed { repo: s(&v, "repo"), version: int(&v, "version"), unsupported: strs(&v, "unsupported") }
}

#[derive(Serialize)]
pub struct UpdateResult {
    pub errors: Vec<String>,
    pub updated: Vec<String>,
}

impl Manager {
    fn repos_path(&self) -> PathBuf {
        self.data.join("repos.json")
    }

    pub fn source_dir(&self, id: &str) -> PathBuf {
        self.data.join("sources").join(id)
    }

    pub fn repos(&self) -> Result<Vec<Repo>, String> {
        let mut v = Value::Null;
        kinkoku_store::read_json(&self.repos_path(), &mut v).map_err(|e| e.to_string())?;
        Ok(repos_from(v))
    }

    fn get(&self, u: &str, limit: usize) -> Result<Vec<u8>, String> {
        let r = kinkoku_abi::http::get(&*self.client, u)?;
        if r.status != 200 {
            return Err(format!("GET {u}: {}", r.status_line()));
        }
        let b = r.data.unwrap_or_default();
        if b.len() > limit {
            return Err(format!("GET {u}: response too large"));
        }
        Ok(b)
    }

    fn fetch(&self, u: &str) -> Result<Repo, String> {
        let b = self.get(u, 16 << 20)?;
        let mut r = parse_repo(&b).map_err(|e| format!("{u}: not an Aidoku source list: {e}"))?;
        r.url = u.to_string();
        Ok(r)
    }

    pub fn add(&self, u: &str) -> Result<Repo, String> {
        let r = self.fetch(&normalize(u))?;
        let rs = self.repos()?;
        let mut out = vec![r.clone()];
        out.extend(rs.into_iter().filter(|o| o.url != r.url));
        kinkoku_store::write_json(&self.repos_path(), &out).map_err(|e| e.to_string())?;
        Ok(r)
    }

    pub fn install(&self, id: &str) -> Result<Installed, String> {
        for r in self.repos()? {
            for e in r.sources.iter().flatten() {
                if e.id == id {
                    return self.install_entry(&r, e);
                }
            }
        }
        Err(format!("source {} not found in any repo (run `repo add` first)", kinkoku_abi::defaults::go_quote(id)))
    }

    fn install_entry(&self, r: &Repo, e: &Entry) -> Result<Installed, String> {
        let base = Url::parse(&r.url)?;
        let rf = Url::parse(&e.download_url)?;
        let aix = self.get(&base.resolve_reference(&rf).to_string(), 64 << 20)?;
        let mut inst = Installed { repo: r.url.clone(), version: e.version, unsupported: None };
        install_aix(&aix, &self.source_dir(&e.id), &mut inst)?;
        Ok(inst)
    }

    pub fn list(&self) -> Result<Vec<InstalledSource>, String> {
        let root = self.data.join("sources");
        let rd = match std::fs::read_dir(&root) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err("open", &root, &e)),
        };
        let mut names: Vec<(String, bool)> =
            rd.filter_map(Result::ok).map(|d| (d.file_name().to_string_lossy().into_owned(), d.file_type().is_ok_and(|t| t.is_dir()))).collect();
        names.sort();
        let mut out = Vec::new();
        for (name, is_dir) in names {
            if !is_dir || name.ends_with(".tmp") || name.ends_with(".old") {
                continue;
            }
            let dir = root.join(&name);
            let Ok(info) = kinkoku_source::read_info(&dir) else { continue };
            let inst = read_installed(&dir);
            out.push(InstalledSource {
                id: info.info.id,
                name: info.info.name,
                version: info.info.version,
                languages: info.info.languages,
                listings: info.listings.unwrap_or_default(),
                supported: inst.unsupported().is_empty(),
                unsupported: inst.unsupported,
            });
        }
        // GO-COMPAT: Go's sort.Slice is not stable; equal names keep directory order here.
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Downloads every source list again. A list that fails keeps its cached copy; its error
    /// is returned in errs.
    pub fn refresh(&self) -> Result<(Vec<Repo>, Vec<String>), String> {
        let mut rs = self.repos()?;
        let mut errs = Vec::new();
        for r in rs.iter_mut() {
            match self.fetch(&r.url) {
                Ok(nr) => *r = nr,
                Err(e) => errs.push(e),
            }
        }
        // GO-COMPAT: Go writes a nil list (no repos.json yet) as null.
        let out: Option<&Vec<Repo>> = if rs.is_empty() && !self.repos_path().exists() { None } else { Some(&rs) };
        kinkoku_store::write_json(&self.repos_path(), &out).map_err(|e| e.to_string())?;
        Ok((rs, errs))
    }

    pub fn update(&self) -> Result<UpdateResult, String> {
        let (rs, mut errors) = self.refresh()?;
        let installed = self.list()?;
        let mut updated = Vec::new();
        for s in installed {
            let mut best: Option<(&Repo, &Entry)> = None;
            let mut best_v = s.version;
            for r in &rs {
                for e in r.sources.iter().flatten() {
                    if e.id == s.id && e.version > best_v {
                        best = Some((r, e));
                        best_v = e.version;
                    }
                }
            }
            let Some((r, e)) = best else { continue };
            if r.url.is_empty() {
                continue;
            }
            match self.install_entry(r, e) {
                Ok(_) => updated.push(s.id),
                Err(err) => errors.push(format!("{}: {err}", s.id)),
            }
        }
        Ok(UpdateResult { errors, updated })
    }
}

fn normalize(u: &str) -> String {
    if u.ends_with(".json") { u.to_string() } else { format!("{}/index.min.json", u.strip_suffix('/').unwrap_or(u)) }
}

/// Unpacks an .aix (zip with Payload/*) into dir, replacing it only once the new copy is
/// complete, and records inst (with the JS imports found) as kinkoku.json.
pub fn install_aix(aix: &[u8], dir: &Path, inst: &mut Installed) -> Result<(), String> {
    let z = kinkoku_cbz::zip::ZipReader::new(aix).map_err(|e| format!("bad .aix: {e}"))?;
    let tmp = PathBuf::from(format!("{}.tmp", dir.display()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| io_err("mkdir", &tmp, &e))?;
    let res = (|| {
        for f in &z.files {
            let Some(name) = f.name.strip_prefix("Payload/") else { continue };
            if name.is_empty() || name.ends_with('/') {
                continue;
            }
            if name.contains('/') || name.contains('\\') || name == ".." {
                return Err(format!("bad .aix: unexpected path {}", kinkoku_abi::defaults::go_quote(&f.name)));
            }
            if f.size > 32 << 20 {
                return Err(format!("bad .aix: {name} too large"));
            }
            let b = z.read(f, 32 << 20).map_err(|e| e.to_string())?;
            let p = tmp.join(name);
            std::fs::write(&p, b).map_err(|e| io_err("open", &p, &e))?;
        }
        kinkoku_source::read_info(&tmp).map_err(|e| format!("bad .aix: {e}"))?;
        // An update that ships the same main.wasm keeps the installed copy's import check.
        let same = std::fs::read(dir.join("main.wasm")).ok().is_some_and(|old| std::fs::read(tmp.join("main.wasm")).is_ok_and(|new| new == old));
        let unsupported = if same {
            read_installed(dir).unsupported.unwrap_or_default()
        } else {
            kinkoku_source::unsupported(&tmp).map_err(|e| format!("bad .aix: main.wasm: {e}"))?
        };
        inst.unsupported = (!unsupported.is_empty()).then_some(unsupported);
        kinkoku_store::write_json(&tmp.join("kinkoku.json"), inst).map_err(|e| e.to_string())?;
        // keep the user's settings across updates
        if let Ok(b) = std::fs::read(dir.join("defaults.json")) {
            let _ = std::fs::write(tmp.join("defaults.json"), b);
        }
        let old = PathBuf::from(format!("{}.old", dir.display()));
        let _ = std::fs::remove_dir_all(&old);
        match std::fs::rename(dir, &old) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
        if let Err(e) = std::fs::rename(&tmp, dir) {
            let _ = std::fs::rename(&old, dir);
            return Err(e.to_string());
        }
        std::fs::remove_dir_all(&old).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e.to_string()) })
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// A repo list row: the entry, its repo's name and the installed version.
#[derive(Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub entry: Entry,
    pub repo: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub installed: i64,
}

#[cfg(test)]
mod tests;
