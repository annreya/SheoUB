use serde::{Deserialize, Serialize};

/// Visual tokens used by every UI surface. All of them can be overridden in `config.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub icons: Icons,
    /// Prefix placed before module names in headings, e.g. `✦`.
    pub brand: String,
    /// Symbol used for nested list items.
    pub sub_bullet: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            icons: Icons::default(),
            brand: "✦".to_string(),
            sub_bullet: "◦".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Icons {
    pub ok: String,
    pub err: String,
    pub info: String,
    pub warn: String,
    pub bullet: String,
    pub arrow: String,
    pub command: String,
    pub module: String,
    pub star: String,
    pub clock: String,
    pub user: String,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            ok: "✅".to_string(),
            err: "❌".to_string(),
            info: "ℹ️".to_string(),
            warn: "⚠️".to_string(),
            bullet: "•".to_string(),
            arrow: "→".to_string(),
            command: "⌘".to_string(),
            module: "🧩".to_string(),
            star: "⭐".to_string(),
            clock: "🕒".to_string(),
            user: "👤".to_string(),
        }
    }
}
