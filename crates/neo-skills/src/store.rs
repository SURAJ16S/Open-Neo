//! Tiny JSON-file store used by the built-in tools until the SQLite memory store lands
//! (Sprint week 9). Writes are atomic (temp file + rename) so a crash can't corrupt data.

use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

use crate::{ToolError, ToolResult};

pub struct JsonStore<T> {
    path: PathBuf,
    _t: std::marker::PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned + Default> JsonStore<T> {
    pub fn new(dir: &Path, file: &str) -> Self {
        Self {
            path: dir.join(file),
            _t: std::marker::PhantomData,
        }
    }

    pub fn load(&self) -> ToolResult<T> {
        match std::fs::read_to_string(&self.path) {
            Ok(s) => serde_json::from_str(&s)
                .map_err(|e| ToolError::Failed(format!("{}: {e}", self.path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(ToolError::Failed(format!("{}: {e}", self.path.display()))),
        }
    }

    pub fn save(&self, value: &T) -> ToolResult<()> {
        let fail = |e: std::io::Error| ToolError::Failed(format!("{}: {e}", self.path.display()));
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let tmp = self.path.with_extension("tmp");
        let text =
            serde_json::to_string_pretty(value).map_err(|e| ToolError::Failed(e.to_string()))?;
        std::fs::write(&tmp, text).map_err(fail)?;
        std::fs::rename(&tmp, &self.path).map_err(fail)
    }

    /// Load, modify, save.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> ToolResult<R> {
        let mut v = self.load()?;
        let r = f(&mut v);
        self.save(&v)?;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_update() {
        let dir = tempfile::tempdir().unwrap();
        let s: JsonStore<Vec<String>> = JsonStore::new(dir.path(), "x.json");
        assert!(s.load().unwrap().is_empty());
        s.update(|v| v.push("a".into())).unwrap();
        s.update(|v| v.push("b".into())).unwrap();
        assert_eq!(s.load().unwrap(), vec!["a", "b"]);
    }
}
