use std::path::{Path, PathBuf};

/// Locations of all files hetor works with.
#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    /// Resolves the data directory: `HETOR_DATA_DIR` > OS data dir > `./data`.
    pub fn resolve() -> Self {
        if let Ok(value) = std::env::var("HETOR_DATA_DIR") {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Self {
                    root: PathBuf::from(value),
                };
            }
        }
        if let Some(dirs) = directories::ProjectDirs::from("dev", "hetor", "hetor") {
            return Self {
                root: dirs.data_dir().to_path_buf(),
            };
        }
        Self {
            root: PathBuf::from("data"),
        }
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn accounts(&self) -> PathBuf {
        self.root.join("accounts")
    }

    pub fn account(&self, id: i64) -> PathBuf {
        self.accounts().join(id.to_string())
    }

    pub fn account_meta(&self, id: i64) -> PathBuf {
        self.account(id).join("account.toml")
    }

    pub fn session(&self, id: i64) -> PathBuf {
        self.account(id).join("session.session")
    }

    pub fn store(&self, id: i64) -> PathBuf {
        self.account(id).join("store.json")
    }

    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Creates the root and accounts directories.
    pub fn ensure(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.accounts())?;
        crate::util::tighten_dir(&self.root);
        Ok(())
    }

    /// Returns ids of accounts that have both a session and a metadata file.
    pub fn list_accounts(&self) -> Vec<i64> {
        let mut ids = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.accounts()) else {
            return ids;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(id) = name.parse::<i64>() else { continue };
            if self.session(id).exists() {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        ids
    }

    pub fn exists(path: &Path) -> bool {
        path.exists()
    }
}
