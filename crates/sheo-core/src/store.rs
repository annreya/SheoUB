use serde::{de::DeserializeOwned, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::{CoreError, Result};

/// Small persistent key-value storage backed by a JSON file.
///
/// Keys are namespaced strings like `settings.lang` or `module_name.some_key`.
/// Writes are atomic (temp file + rename) and files are created with tight permissions.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    data: BTreeMap<String, serde_json::Value>,
    dirty: bool,
}

impl Store {
    /// Builds a detached in-memory view over a snapshot; it is never written to disk.
    pub fn from_snapshot(data: BTreeMap<String, serde_json::Value>) -> Self {
        Self {
            path: PathBuf::new(),
            data,
            dirty: false,
        }
    }

    pub fn load(path: PathBuf) -> Self {
        let data = match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw) {
                Ok(map) => map,
                Err(err) => {
                    tracing::error!("store {} is corrupted: {err}", path.display());
                    BTreeMap::new()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => {
                tracing::error!("cannot read store {}: {err}", path.display());
                BTreeMap::new()
            }
        };
        Self {
            path,
            data,
            dirty: false,
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.data
            .get(key)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }

    pub fn get_or<T: DeserializeOwned>(&self, key: &str, default: T) -> T {
        self.get(key).unwrap_or(default)
    }

    /// Returns a value or inserts `default` when missing.
    pub fn get_or_insert<T: DeserializeOwned + Serialize>(&mut self, key: &str, default: T) -> T {
        if let Some(value) = self.get(key) {
            return value;
        }
        let _ = self.set(key, &default);
        default
    }

    pub fn set<T: Serialize>(&mut self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_value(value)?;
        if self.data.get(key) != Some(&json) {
            self.data.insert(key.to_string(), json);
            self.dirty = true;
        }
        Ok(())
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let removed = self.data.remove(key).is_some();
        self.dirty |= removed;
        removed
    }

    /// Removes every key starting with `prefix`, returning how many were removed.
    pub fn remove_with_prefix(&mut self, prefix: &str) -> usize {
        let keys: Vec<String> = self
            .data
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect();
        for key in &keys {
            self.data.remove(key);
        }
        if !keys.is_empty() {
            self.dirty = true;
        }
        keys.len()
    }

    /// Removes all stored values.
    pub fn clear(&mut self) -> usize {
        let count = self.data.len();
        self.data.clear();
        if count > 0 {
            self.dirty = true;
        }
        count
    }

    /// Replaces all stored values (used by backup restore).
    pub fn replace_all(&mut self, data: BTreeMap<String, serde_json::Value>) {
        self.data = data;
        self.dirty = true;
    }

    pub fn contains(&self, key: &str) -> bool {
        self.data.contains_key(key)
    }

    /// Keys starting with `prefix` (useful for module namespaces).
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.data
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Read-only view of all stored values (used by backups and plugins).
    pub fn snapshot(&self) -> &BTreeMap<String, serde_json::Value> {
        &self.data
    }

    /// Persists the store if it has unsaved changes.
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let raw = serde_json::to_vec_pretty(&self.data)?;
        crate::util::atomic_write(&self.path, &raw)?;
        self.dirty = false;
        Ok(())
    }

    pub fn save_force(&mut self) -> Result<()> {
        self.dirty = true;
        self.save()
    }
}

impl From<CoreError> for std::io::Error {
    fn from(value: CoreError) -> Self {
        std::io::Error::other(value.to_string())
    }
}
