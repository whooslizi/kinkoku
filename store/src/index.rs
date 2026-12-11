use crate::json::{is_empty, null_default};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One downloaded chapter. rel_path is relative to the download folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(deserialize_with = "null_default")]
    pub source: String,
    #[serde(rename = "mangaKey", deserialize_with = "null_default")]
    pub manga_key: String,
    #[serde(rename = "chapterKey", deserialize_with = "null_default")]
    pub chapter_key: String,
    #[serde(rename = "relPath", deserialize_with = "null_default")]
    pub rel_path: String,
    /// Manga title, for grouping when there are no manga folders.
    #[serde(skip_serializing_if = "is_empty", deserialize_with = "null_default")]
    pub title: String,
    #[serde(deserialize_with = "null_default")]
    pub pages: i64,
    #[serde(deserialize_with = "null_default")]
    pub bytes: i64,
    #[serde(deserialize_with = "null_default")]
    pub ts: i64,
}

pub struct Index {
    path: PathBuf,
    pub entries: Vec<Entry>,
}

impl Index {
    pub fn load(data_dir: &Path) -> crate::Result<Index> {
        let path = data_dir.join("index.json");
        let mut entries: Option<Vec<Entry>> = None;
        crate::read_json(&path, &mut entries)?;
        Ok(Index { path, entries: entries.unwrap_or_default() })
    }

    pub fn save(&self) -> std::io::Result<()> {
        crate::write_json(&self.path, &self.entries)
    }

    pub fn find(&self, source: &str, manga: &str, chapter: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.source == source && e.manga_key == manga && e.chapter_key == chapter)
    }

    pub fn put(&mut self, mut e: Entry) {
        if e.ts == 0 {
            e.ts = crate::cookies::now();
        }
        match self.entries.iter_mut().find(|o| o.source == e.source && o.manga_key == e.manga_key && o.chapter_key == e.chapter_key) {
            Some(o) => *o = e,
            None => self.entries.push(e),
        }
    }

    pub fn remove(&mut self, rel_path: &str) -> bool {
        match self.entries.iter().position(|e| e.rel_path == rel_path) {
            Some(i) => {
                self.entries.remove(i);
                true
            }
            None => false,
        }
    }
}
