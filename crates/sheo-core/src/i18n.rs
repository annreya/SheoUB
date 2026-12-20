use std::collections::HashMap;
use std::sync::OnceLock;

/// Interface language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_lowercase().as_str() {
            "en" | "eng" | "english" => Lang::En,
            _ => Lang::Ru,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Lang::Ru => "Русский",
            Lang::En => "English",
        }
    }

    pub fn all() -> [Lang; 2] {
        [Lang::Ru, Lang::En]
    }
}

static RU: OnceLock<HashMap<String, String>> = OnceLock::new();
static EN: OnceLock<HashMap<String, String>> = OnceLock::new();

fn catalogue(lang: Lang) -> &'static HashMap<String, String> {
    match lang {
        Lang::Ru => RU.get_or_init(|| {
            let mut map = load(include_str!("../lang/ru.toml"));
            merge_heroku(&mut map, include_str!("../lang/hk_ru.toml"));
            map
        }),
        Lang::En => EN.get_or_init(|| {
            let mut map = load(include_str!("../lang/en.toml"));
            merge_heroku(&mut map, include_str!("../lang/hk_en.toml"));
            map
        }),
    }
}

/// Merges the Heroku language pack under the `hk.<section>.<key>` namespace.
fn merge_heroku(out: &mut HashMap<String, String>, source: &str) {
    match toml::from_str::<toml::Value>(source) {
        Ok(value) => flatten("hk", &value, out),
        Err(err) => tracing::error!("failed to parse SheoUB language pack: {err}"),
    }
}

fn load(source: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    match toml::from_str::<toml::Value>(source) {
        Ok(value) => flatten("", &value, &mut out),
        Err(err) => {
            tracing::error!("failed to parse language pack: {err}");
        }
    }
    out
}

fn flatten(prefix: &str, value: &toml::Value, out: &mut HashMap<String, String>) {
    match value {
        toml::Value::Table(table) => {
            for (key, child) in table {
                let next = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(&next, child, out);
            }
        }
        toml::Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        other => {
            out.insert(prefix.to_string(), other.to_string());
        }
    }
}

/// Looks up a key and falls back to Russian, then to the key itself.
pub fn raw(lang: Lang, key: &str) -> &'static str {
    if let Some(value) = catalogue(lang).get(key) {
        return value.as_str();
    }
    if let Some(value) = catalogue(Lang::Ru).get(key) {
        return value.as_str();
    }
    // Leaking the key is acceptable: it is only done for unknown keys at runtime.
    Box::leak(key.to_string().into_boxed_str())
}

/// Translated string with `{name}` placeholders substituted.
pub fn t(lang: Lang, key: &str) -> String {
    raw(lang, key).to_string()
}

/// Translated string with placeholder substitution: `{name}` -> value.
pub fn tf(lang: Lang, key: &str, args: &[(&str, &str)]) -> String {
    let mut text = raw(lang, key).to_string();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_packs_have_identical_keys() {
        let ru = load(include_str!("../lang/ru.toml"));
        let en = load(include_str!("../lang/en.toml"));
        let missing_en: Vec<&String> = ru.keys().filter(|key| !en.contains_key(*key)).collect();
        let extra_en: Vec<&String> = en.keys().filter(|key| !ru.contains_key(*key)).collect();
        assert!(missing_en.is_empty(), "en pack misses keys: {missing_en:?}");
        assert!(extra_en.is_empty(), "en pack has extra keys: {extra_en:?}");
    }

    #[test]
    fn substitutes_placeholders() {
        let text = tf(Lang::En, "help.not_found", &[("name", ".foo")]);
        assert!(text.contains(".foo"));
        assert!(!text.contains("{name}"));
    }

    #[test]
    fn heroku_language_packs_are_available() {
        assert_eq!(t(Lang::Ru, "hk.help.rich_commands"), "Команды");
        assert_eq!(t(Lang::En, "hk.help.rich_commands"), "Commands");
        assert!(t(Lang::Ru, "hk.loader.unloaded").contains("выгружен"));
        for lang in [Lang::Ru, Lang::En] {
            for key in [
                "hk.$inline.invoke_failed",
                "hk.$inline.invoke_failed_logs",
                "error.grep_empty",
                "hk.heroku_config.menu_closed",
            ] {
                let text = t(lang, key);
                assert_ne!(text, key, "missing translation key {key}");
            }
            assert!(!t(lang, "hk.heroku_config.menu_closed").to_lowercase().contains("heroku"));
        }
    }
}
