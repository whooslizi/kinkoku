use crate::Info;
use kinkoku_abi::defaults::{Defaults, Value as DV};
use kinkoku_store::json::{Value, is_empty};
use serde::Serialize;
use std::path::Path;

/// The subset of a settings.json item needed to register defaults.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Setting {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(skip_serializing_if = "is_empty")]
    pub values: Vec<String>,
    #[serde(skip_serializing_if = "is_empty")]
    pub titles: Vec<String>,
    #[serde(skip_serializing_if = "is_empty")]
    pub items: Vec<Setting>,
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default()
}

/// Go's json.Unmarshal keeps whatever fields have the right type; so does this.
fn setting(v: &Value) -> Setting {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Setting {
        kind: s("type"),
        key: s("key"),
        title: s("title"),
        default: v.get("default").cloned(),
        values: strs(v.get("values")),
        titles: strs(v.get("titles")),
        items: v.get("items").and_then(Value::as_array).map(|a| a.iter().map(setting).collect()).unwrap_or_default(),
    }
}

/// Picks defaults for multi-language sources (KINKOKU_LANG, default "en").
pub fn preferred_language() -> String {
    std::env::var("KINKOKU_LANG").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| "en".into())
}

pub fn read_settings(dir: &Path) -> Vec<Setting> {
    let Ok(b) = std::fs::read(dir.join("settings.json")) else { return Vec::new() };
    match kinkoku_store::json::from_slice::<Value>(&b) {
        Ok(Value::Array(a)) => a.iter().map(setting).collect(),
        _ => Vec::new(),
    }
}

pub fn load_defaults(dir: &Path) -> Result<Defaults, String> {
    let info = crate::read_info(dir)?;
    let mut d = Defaults::load(Some(dir.join("defaults.json")))?;
    register_defaults(&mut d, dir, &info);
    Ok(d)
}

/// Mirrors Aidoku: settings.json defaults, plus the implicit language and base URL settings.
fn register_defaults(d: &mut Defaults, dir: &Path, info: &Info) {
    register_settings(d, &read_settings(dir));
    let langs = info.info.languages.as_deref().unwrap_or(&[]);
    if langs.len() > 1 {
        let pref = preferred_language();
        let pick = langs.iter().rfind(|l| **l == pref).unwrap_or(&langs[0]).clone();
        if info.config.language_select_type == "single" {
            d.register("language", DV::Str(pick));
        } else {
            d.register("languages", DV::Strs(vec![pick]));
        }
    }
    if info.config.allows_base_url_select && info.info.urls.len() > 1 {
        d.register("url", DV::Str(info.info.urls[0].clone()));
    }
}

fn register_settings(d: &mut Defaults, items: &[Setting]) {
    for s in items {
        let def = s.default.as_ref();
        let v = match s.kind.as_str() {
            "group" | "page" => {
                register_settings(d, &s.items);
                continue;
            }
            // null unmarshals to the zero value without an error, as in Go
            "select" => match def {
                Some(Value::String(x)) => Some(DV::Str(x.clone())),
                Some(Value::Null) => Some(DV::Str(String::new())),
                _ => s.values.first().map(|x| DV::Str(x.clone())),
            },
            "multi-select" | "editable-list" => match def {
                Some(Value::Array(a)) if a.iter().all(Value::is_string) => Some(DV::Strs(strs(def))),
                // GO-COMPAT: Go registers a nil slice here, which `settings get` prints as null
                Some(Value::Null) => Some(DV::Strs(Vec::new())),
                _ => None,
            },
            "switch" => match def {
                Some(Value::Bool(b)) => Some(DV::Bool(*b)),
                Some(Value::Null) => Some(DV::Bool(false)),
                _ => None,
            },
            "stepper" => match def {
                Some(Value::Number(n)) => n.as_f64().map(|f| DV::Float(f as f32)),
                Some(Value::Null) => Some(DV::Float(0.0)),
                _ => None,
            },
            "segment" => match def {
                Some(Value::Number(n)) => n.as_i64().and_then(|i| i32::try_from(i).ok()).map(DV::Int),
                Some(Value::Null) => Some(DV::Int(0)),
                _ => None,
            },
            "text" => match def {
                Some(Value::String(x)) => Some(DV::Str(x.clone())),
                Some(Value::Null) => Some(DV::Str(String::new())),
                _ => None,
            },
            _ => None,
        };
        if let Some(v) = v
            && !s.key.is_empty()
        {
            d.register(&s.key, v);
        }
    }
}
