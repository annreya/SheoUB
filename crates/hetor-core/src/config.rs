use serde::{Deserialize, Serialize};

use crate::theme::ThemeConfig;
use crate::{CoreError, Result};

/// Global configuration stored in `config.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api_id: Option<i32>,
    pub api_hash: Option<String>,
    pub prefix: String,
    pub language: String,
    pub log_level: String,
    pub inline_bot: InlineBotConfig,
    pub plugins: PluginConfig,
    pub theme: ThemeConfig,
    /// Optional SOCKS5 proxy URL, e.g. `socks5://127.0.0.1:1080`.
    pub proxy_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct InlineBotConfig {
    /// Create an inline bot through BotFather automatically when no token is set.
    pub auto_create: bool,
    /// Bot token for inline buttons. Can also be supplied via `HETOR_INLINE_BOT_TOKEN`.
    pub token: Option<String>,
    /// Username of the inline bot, filled in after creation.
    pub username: Option<String>,
}

impl Default for InlineBotConfig {
    fn default() -> Self {
        Self {
            auto_create: true,
            token: None,
            username: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    pub enabled: bool,
    /// Permission granted to plugins unless a plugin overrides it.
    /// One of: `none`, `read_store`, `send_message`.
    pub default_grants: Vec<String>,
    /// Maximum amount of memory a plugin instance may allocate, in MiB.
    pub max_memory_mb: u32,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_grants: Vec::new(),
            max_memory_mb: 16,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_id: Some(17349),
            api_hash: Some("344583e45741c457fe1862106095a5eb".to_string()),
            prefix: ".".to_string(),
            language: "ru".to_string(),
            log_level: "info".to_string(),
            inline_bot: InlineBotConfig::default(),
            plugins: PluginConfig::default(),
            theme: ThemeConfig::default(),
            proxy_url: None,
        }
    }
}

impl Config {
    /// Loads the config, creating a default file when it does not exist yet.
    pub fn load_or_create(path: &std::path::Path) -> Result<Self> {
        if path.exists() {
            let raw = std::fs::read_to_string(path)?;
            let mut config: Config = toml::from_str(&raw)?;
            config.apply_env();
            config.normalize();
            Ok(config)
        } else {
            let mut config = Config::default();
            config.apply_env();
            config.normalize();
            config.save(path)?;
            Ok(config)
        }
    }

    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let raw = toml::to_string_pretty(self)?;
        crate::util::atomic_write(path, raw.as_bytes())?;
        Ok(())
    }

    /// Environment variables override the file contents (useful for Docker).
    pub fn apply_env(&mut self) {
        if let Ok(v) = std::env::var("HETOR_API_ID") {
            if let Ok(id) = v.trim().parse::<i32>() {
                self.api_id = Some(id);
            }
        }
        if let Ok(v) = std::env::var("HETOR_API_HASH") {
            let v = v.trim().to_string();
            if !v.is_empty() {
                self.api_hash = Some(v);
            }
        }
        if let Ok(v) = std::env::var("HETOR_PREFIX") {
            if !v.is_empty() {
                self.prefix = v;
            }
        }
        if let Ok(v) = std::env::var("HETOR_LANG") {
            if !v.is_empty() {
                self.language = v;
            }
        }
        if let Ok(v) = std::env::var("HETOR_LOG_LEVEL") {
            if !v.is_empty() {
                self.log_level = v;
            }
        }
        if let Ok(v) = std::env::var("HETOR_INLINE_BOT_TOKEN") {
            let v = v.trim().to_string();
            if !v.is_empty() {
                self.inline_bot.token = Some(v);
            }
        }
        if let Ok(v) = std::env::var("HETOR_PROXY_URL") {
            let v = v.trim().to_string();
            if v.is_empty() {
                self.proxy_url = None;
            } else {
                self.proxy_url = Some(v);
            }
        }
    }

    pub fn normalize(&mut self) {
        if self.prefix.is_empty() {
            self.prefix = ".".to_string();
        }
        if self.language.is_empty() {
            self.language = "ru".to_string();
        }
        self.language = self.language.to_lowercase();
        if self.language != "ru" && self.language != "en" {
            self.language = "ru".to_string();
        }
    }

    pub fn lang(&self) -> crate::Lang {
        crate::Lang::parse(&self.language)
    }

    /// API credentials are mandatory to talk to Telegram.
    pub fn credentials(&self) -> Result<(i32, String)> {
        match (&self.api_id, &self.api_hash) {
            (Some(id), Some(hash)) if !hash.is_empty() => Ok((*id, hash.clone())),
            _ => Err(CoreError::Other(
                "API credentials are not configured: set api_id/api_hash in config.toml or HETOR_API_ID/HETOR_API_HASH".to_string(),
            )),
        }
    }
}
