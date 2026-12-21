pub mod config;
pub mod i18n;
pub mod paths;
pub mod perms;
pub mod store;
pub mod theme;
pub mod util;

pub use config::Config;
pub use i18n::{t, tf, Lang};
pub use paths::AppPaths;
pub use perms::Permission;
pub use store::Store;
pub use theme::{Icons, ThemeConfig};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("toml error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("toml parse error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
