//! Heroku-style interactive configurator (`.cfg`) and button settings menu.

use std::sync::Arc;

use serde_json::json;
use sheo_core::util::{escape_html, fill_placeholders, html_to_plain};
use sheo_core::{Lang, t};

use crate::botapi::{BotApi, rich_button_row};
use crate::heroku_mods;
use crate::registry::CommandContext;
use crate::runtime::AccountRuntime;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Bool { default: bool },
    Choice { default: &'static str, values: &'static [&'static str] },
    Text { default: &'static str, hidden: bool },
    Series { default: &'static [&'static str] },
}

struct Opt {
    id: &'static str,
    doc: &'static str,
    kind: Kind,
}

struct Mod {
    id: &'static str,
    name: &'static str,
    options: &'static [Opt],
}

static SETTINGS_VIEW: &[&str] = &["rich", "plain"];
static SETTINGS_LANG: &[&str] = &["ru", "en"];
static HELP_COLUMNS: &[&str] = &["1", "2", "3", "4"];

static MODULES: &[Mod] = &[
    Mod {
        id: "settings",
        name: "Settings",
        options: &[
            Opt {
                id: "view",
                doc: "Режим отображения интерфейса (rich — расширенные сообщения, plain — обычный текст)",
                kind: Kind::Choice { default: "rich", values: SETTINGS_VIEW },
            },
            Opt {
                id: "language",
                doc: "Язык интерфейса",
                kind: Kind::Choice { default: "ru", values: SETTINGS_LANG },
            },
            Opt {
                id: "help.columns",
                doc: "Количество колонок кнопок в меню помощи",
                kind: Kind::Choice { default: "2", values: HELP_COLUMNS },
            },
            Opt {
                id: "no_nickname",
                doc: "NoNick — разрешить вызов команд в группах без @упоминания",
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "allow_nonstandart_prefixes",
                doc: "Разрешить префиксы команд длиннее одного символа",
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "prefix",
                doc: "Основной префикс команд (до 5 символов)",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "prefixes",
                doc: "Список активных префиксов команд",
                kind: Kind::Series { default: &[] },
            },
            Opt {
                id: "brand",
                doc: "Символ бренда в оформлении",
                kind: Kind::Text { default: "✦", hidden: false },
            },
            Opt {
                id: "sub_bullet",
                doc: "Символ подпункта",
                kind: Kind::Text { default: "◦", hidden: false },
            },
        ],
    },
    Mod {
        id: "ping",
        name: "Ping",
        options: &[
            Opt {
                id: "custom_message",
                doc: "hk.test.configping",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "hint",
                doc: "hk.test.hint",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "ping_emoji",
                doc: "hk.test.ping_emoji",
                kind: Kind::Text { default: "🪐", hidden: false },
            },
            Opt {
                id: "banner_url",
                doc: "hk.test.banner_url",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "rich_mode",
                doc: "hk.test._cfg_rich_mode",
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "quote_media",
                doc: "hk.test._cfg_quote_media",
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "invert_media",
                doc: "hk.test._cfg_invert_media",
                kind: Kind::Bool { default: false },
            },
        ],
    },
    Mod {
        id: "info",
        name: "Info",
        options: &[
            Opt {
                id: "custom_message",
                doc: "hk.heroku_info._cfg_cst_msg",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "banner_url",
                doc: "hk.heroku_info._cfg_banner",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "rich_mode",
                doc: "hk.heroku_info._cfg_rich_mode",
                kind: Kind::Bool { default: true },
            },
        ],
    },
    Mod {
        id: "ai",
        name: "AI",
        options: &[
            Opt {
                id: "enabled",
                doc: "Проверять модули встроенным ИИ перед загрузкой",
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "check_malicious",
                doc: "Анализировать модуль на возможный вредоносный код",
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "fix_errors",
                doc: "Предлагать исправить ошибки в модуле",
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "model",
                doc: "Модель ИИ (OpenAI-совместимый API)",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "base_url",
                doc: "URL ИИ-сервиса (OpenAI-совместимый /chat/completions)",
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "api_key",
                doc: "API-ключ ИИ-сервиса",
                kind: Kind::Text { default: "", hidden: true },
            },
        ],
    },
];

fn module_def(id: &str) -> Option<&'static Mod> {
    MODULES
        .iter()
        .find(|module| module.id.eq_ignore_ascii_case(id) || module.name.eq_ignore_ascii_case(id))
}

fn option_def(module: &'static Mod, id: &str) -> Option<&'static Opt> {
    module.options.iter().find(|opt| opt.id.eq_ignore_ascii_case(id))
}

#[derive(Clone, Debug)]
pub enum Val {
    Bool(bool),
    Text(String),
    List(Vec<String>),
}

fn store_get<T: serde::de::DeserializeOwned>(account: &AccountRuntime, key: &str) -> Option<T> {
    account.store.lock().ok().and_then(|store| store.get(key))
}

fn store_set<T: serde::Serialize>(account: &AccountRuntime, key: &str, value: &T) -> Result<(), String> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| "хранилище недоступно".to_string())?;
    store.set(key, value).map_err(|err| err.to_string())?;
    store.save().map_err(|err| err.to_string())
}

fn store_remove(account: &AccountRuntime, keys: &[&str]) -> Result<(), String> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| "хранилище недоступно".to_string())?;
    for key in keys {
        store.remove(key);
    }
    store.save().map_err(|err| err.to_string())
}

fn config_prefix(account: &AccountRuntime) -> String {
    account
        .config
        .read()
        .map(|cfg| cfg.prefix.clone())
        .unwrap_or_else(|_| ".".to_string())
}

fn config_lang(account: &AccountRuntime) -> String {
    account
        .config
        .read()
        .map(|cfg| cfg.language.clone())
        .unwrap_or_else(|_| "ru".to_string())
}

fn config_theme(account: &AccountRuntime) -> sheo_core::ThemeConfig {
    account
        .config
        .read()
        .map(|cfg| cfg.theme.clone())
        .unwrap_or_default()
}

fn get_val(account: &AccountRuntime, module: &Mod, opt: &Opt) -> Val {
    match (module.id, opt.id) {
        ("settings", "view") => Val::Text(
            store_get::<String>(account, "settings.view").unwrap_or_else(|| "rich".to_string()),
        ),
        ("settings", "language") => Val::Text(
            store_get::<String>(account, "settings.lang").unwrap_or_else(|| config_lang(account)),
        ),
        ("settings", "help.columns") => {
            let value = store_get::<serde_json::Value>(account, "help.columns");
            let text = match value {
                Some(serde_json::Value::Number(number)) => number.to_string(),
                Some(serde_json::Value::String(text)) => text,
                _ => "2".to_string(),
            };
            Val::Text(text)
        }
        ("settings", "no_nickname") => Val::Bool(
            store_get::<bool>(account, "settings.no_nickname").unwrap_or(false),
        ),
        ("settings", "allow_nonstandart_prefixes") => Val::Bool(
            store_get::<bool>(account, "settings.allow_nonstandart_prefixes").unwrap_or(false),
        ),
        ("settings", "prefix") => Val::Text(
            store_get::<String>(account, "settings.prefix").unwrap_or_else(|| config_prefix(account)),
        ),
        ("settings", "prefixes") => Val::List(
            store_get::<Vec<String>>(account, "settings.prefixes")
                .filter(|list| !list.is_empty())
                .unwrap_or_else(|| vec![config_prefix(account)]),
        ),
        ("settings", "brand") => Val::Text(
            store_get::<String>(account, "theme.brand").unwrap_or_else(|| config_theme(account).brand),
        ),
        ("settings", "sub_bullet") => Val::Text(
            store_get::<String>(account, "theme.sub_bullet")
                .unwrap_or_else(|| config_theme(account).sub_bullet),
        ),
        ("ping", "custom_message") => Val::Text(
            store_get::<String>(account, "ping.custom_message")
                .unwrap_or_else(|| crate::builtin::ping::DEFAULT_TEMPLATE.to_string()),
        ),
        ("ping", "hint") => Val::Text(store_get::<String>(account, "ping.hint").unwrap_or_default()),
        ("ping", "ping_emoji") => Val::Text(
            store_get::<String>(account, "ping.ping_emoji").unwrap_or_else(|| "🪐".to_string()),
        ),
        ("ping", "banner_url") => {
            Val::Text(store_get::<String>(account, "ping.banner_url").unwrap_or_default())
        }
        ("ping", "rich_mode") => {
            Val::Bool(store_get::<bool>(account, "ping.rich_mode").unwrap_or(false))
        }
        ("ping", "quote_media") => {
            Val::Bool(store_get::<bool>(account, "ping.quote_media").unwrap_or(false))
        }
        ("ping", "invert_media") => {
            Val::Bool(store_get::<bool>(account, "ping.invert_media").unwrap_or(false))
        }
        ("info", "custom_message") => {
            Val::Text(store_get::<String>(account, "info.custom_message").unwrap_or_default())
        }
        ("info", "banner_url") => {
            Val::Text(store_get::<String>(account, "info.banner_url").unwrap_or_default())
        }
        ("info", "rich_mode") => {
            Val::Bool(store_get::<bool>(account, "info.rich_mode").unwrap_or(true))
        }
        ("ai", "enabled") => Val::Bool(store_get::<bool>(account, "ai.enabled").unwrap_or(true)),
        ("ai", "check_malicious") => {
            Val::Bool(store_get::<bool>(account, "ai.check_malicious").unwrap_or(true))
        }
        ("ai", "fix_errors") => {
            Val::Bool(store_get::<bool>(account, "ai.fix_errors").unwrap_or(true))
        }
        ("ai", "model") => Val::Text(store_get::<String>(account, "ai.model").unwrap_or_default()),
        ("ai", "base_url") => {
            Val::Text(store_get::<String>(account, "ai.base_url").unwrap_or_default())
        }
        ("ai", "api_key") => Val::Text(store_get::<String>(account, "ai.api_key").unwrap_or_default()),
        _ => match &opt.kind {
            Kind::Bool { default } => Val::Bool(*default),
            Kind::Choice { default, .. } => Val::Text((*default).to_string()),
            Kind::Text { default, .. } => Val::Text((*default).to_string()),
            Kind::Series { default } => {
                Val::List(default.iter().map(|item| (*item).to_string()).collect())
            }
        },
    }
}

fn default_val(account: &AccountRuntime, module: &Mod, opt: &Opt) -> Val {
    match (module.id, opt.id) {
        ("settings", "language") => Val::Text(config_lang(account)),
        ("settings", "prefix") => Val::Text(config_prefix(account)),
        ("settings", "prefixes") => Val::List(vec![config_prefix(account)]),
        ("settings", "brand") => Val::Text(config_theme(account).brand),
        ("settings", "sub_bullet") => Val::Text(config_theme(account).sub_bullet),
        ("ping", "custom_message") => {
            Val::Text(crate::builtin::ping::DEFAULT_TEMPLATE.to_string())
        }
        _ => match &opt.kind {
            Kind::Bool { default } => Val::Bool(*default),
            Kind::Choice { default, .. } => Val::Text((*default).to_string()),
            Kind::Text { default, .. } => Val::Text((*default).to_string()),
            Kind::Series { default } => {
                Val::List(default.iter().map(|item| (*item).to_string()).collect())
            }
        },
    }
}

fn bool_from_str(value: &str) -> Option<bool> {
    match value.trim().to_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "да" | "вкл" | "включить" => Some(true),
        "false" | "0" | "off" | "no" | "нет" | "выкл" | "выключить" => Some(false),
        _ => None,
    }
}

fn validate_prefixes(account: &AccountRuntime, values: &[String]) -> Result<Vec<String>, String> {
    let allow_nonstandard = account.allow_nonstandard_prefixes();
    let mut out: Vec<String> = Vec::new();
    for raw in values {
        let prefix = raw.trim();
        if prefix.is_empty()
            || prefix == "s"
            || prefix.chars().any(char::is_whitespace)
            || (prefix.chars().count() != 1 && !allow_nonstandard)
        {
            return Err("Некорректный префикс: нужен один символ без пробелов (длинные префиксы включаются опцией allow_nonstandart_prefixes)".to_string());
        }
        if !out.iter().any(|item| item == prefix) {
            out.push(prefix.to_string());
        }
    }
    if out.is_empty() {
        return Err("Список префиксов не может быть пустым".to_string());
    }
    Ok(out)
}

fn set_value(account: &AccountRuntime, module: &Mod, opt: &Opt, raw: &str) -> Result<String, String> {
    let value = raw.trim();
    match (module.id, opt.id) {
        ("settings", "view") => {
            let mode = match value.to_lowercase().as_str() {
                "rich" | "full" | "rich_mode" | "расширенный" => "rich",
                "plain" | "text" | "обычный" => "plain",
                _ => return Err("Допустимо: rich или plain".to_string()),
            };
            store_set(account, "settings.view", &mode)?;
            Ok(mode.to_string())
        }
        ("settings", "language") => {
            let lang = value.to_lowercase();
            if lang != "ru" && lang != "en" {
                return Err("Допустимо: ru или en".to_string());
            }
            store_set(account, "settings.lang", &lang)?;
            Ok(lang)
        }
        ("settings", "help.columns") => {
            if !matches!(value, "1" | "2" | "3" | "4") {
                return Err("Допустимо: 1, 2, 3 или 4".to_string());
            }
            store_set(account, "help.columns", &value.to_string())?;
            Ok(value.to_string())
        }
        ("settings", "no_nickname") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "settings.no_nickname", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("settings", "allow_nonstandart_prefixes") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "settings.allow_nonstandart_prefixes", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("settings", "prefix") => {
            if value.is_empty() || value.chars().count() > 5 || value.chars().any(char::is_whitespace) {
                return Err("Префикс должен быть непустым, без пробелов, до 5 символов".to_string());
            }
            let list = validate_prefixes(account, &[value.to_string()])?;
            store_set(account, "settings.prefix", &list[0])?;
            store_set(account, "settings.prefixes", &list)?;
            Ok(list[0].clone())
        }
        ("settings", "prefixes") => {
            let parts: Vec<String> = value
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect();
            let list = validate_prefixes(account, &parts)?;
            store_set(account, "settings.prefix", &list[0])?;
            store_set(account, "settings.prefixes", &list)?;
            Ok(list.join(" "))
        }
        ("settings", "brand") => {
            store_set(account, "theme.brand", &value.to_string())?;
            Ok(value.to_string())
        }
        ("settings", "sub_bullet") => {
            store_set(account, "theme.sub_bullet", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ping", "custom_message") => {
            store_set(account, "ping.custom_message", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ping", "hint") => {
            store_set(account, "ping.hint", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ping", "ping_emoji") => {
            if value.is_empty() {
                return Err("Эмодзи не может быть пустым".to_string());
            }
            store_set(account, "ping.ping_emoji", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ping", "banner_url") => {
            store_set(account, "ping.banner_url", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ping", "rich_mode") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ping.rich_mode", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ping", "quote_media") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ping.quote_media", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ping", "invert_media") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ping.invert_media", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("info", "custom_message") => {
            store_set(account, "info.custom_message", &value.to_string())?;
            Ok(value.to_string())
        }
        ("info", "banner_url") => {
            store_set(account, "info.banner_url", &value.to_string())?;
            Ok(value.to_string())
        }
        ("info", "rich_mode") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "info.rich_mode", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ai", "enabled") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ai.enabled", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ai", "check_malicious") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ai.check_malicious", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ai", "fix_errors") => {
            let flag = bool_from_str(value).ok_or_else(|| "Допустимо: True или False".to_string())?;
            store_set(account, "ai.fix_errors", &flag)?;
            Ok(if flag { "True" } else { "False" }.to_string())
        }
        ("ai", "model") => {
            store_set(account, "ai.model", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ai", "base_url") => {
            store_set(account, "ai.base_url", &value.to_string())?;
            Ok(value.to_string())
        }
        ("ai", "api_key") => {
            store_set(account, "ai.api_key", &value.to_string())?;
            Ok("*".repeat(value.chars().count().min(8)))
        }
        _ => Err("Параметр не поддерживается".to_string()),
    }
}

fn reset_value(account: &AccountRuntime, module: &Mod, opt: &Opt) -> Result<(), String> {
    let keys: &[&str] = match (module.id, opt.id) {
        ("settings", "view") => &["settings.view"],
        ("settings", "language") => &["settings.lang"],
        ("settings", "help.columns") => &["help.columns"],
        ("settings", "no_nickname") => &["settings.no_nickname"],
        ("settings", "allow_nonstandart_prefixes") => &["settings.allow_nonstandart_prefixes"],
        ("settings", "prefix") => &["settings.prefix", "settings.prefixes"],
        ("settings", "prefixes") => &["settings.prefixes"],
        ("settings", "brand") => &["theme.brand"],
        ("settings", "sub_bullet") => &["theme.sub_bullet"],
        ("ping", "custom_message") => &["ping.custom_message"],
        ("ping", "hint") => &["ping.hint"],
        ("ping", "ping_emoji") => &["ping.ping_emoji"],
        ("ping", "banner_url") => &["ping.banner_url"],
        ("ping", "rich_mode") => &["ping.rich_mode"],
        ("ping", "quote_media") => &["ping.quote_media"],
        ("ping", "invert_media") => &["ping.invert_media"],
        ("info", "custom_message") => &["info.custom_message"],
        ("info", "banner_url") => &["info.banner_url"],
        ("info", "rich_mode") => &["info.rich_mode"],
        ("ai", "enabled") => &["ai.enabled"],
        ("ai", "check_malicious") => &["ai.check_malicious"],
        ("ai", "fix_errors") => &["ai.fix_errors"],
        ("ai", "model") => &["ai.model"],
        ("ai", "base_url") => &["ai.base_url"],
        ("ai", "api_key") => &["ai.api_key"],
        _ => &[],
    };
    store_remove(account, keys)
}

fn prep_value(value: &Val, hidden: bool, reveal: bool) -> String {
    match value {
        Val::Bool(flag) => format!(
            "<b><code>{}</code></b>",
            if *flag { "True" } else { "False" }
        ),
        Val::Text(text) => {
            if hidden && !reveal {
                format!(
                    "<b><code>{}</code></b>",
                    "*".repeat(text.chars().count().min(16).max(4))
                )
            } else {
                format!("<b><code>{}</code></b>", escape_html(text))
            }
        }
        Val::List(items) => {
            if items.is_empty() {
                return "<b><code>[]</code></b>".to_string();
            }
            let lines = items
                .iter()
                .map(|item| format!("    <b><code>{}</code></b>", escape_html(item)))
                .collect::<Vec<_>>()
                .join("\n");
            format!("<b><code>[</code></b>\n{lines}\n<b><code>]</code></b>")
        }
    }
}

fn val_eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Text(x), Val::Text(y)) => x == y,
        (Val::List(x), Val::List(y)) => x == y,
        _ => false,
    }
}

fn doc_text(lang: Lang, doc: &str) -> String {
    if doc.starts_with("hk.") {
        t(lang, doc)
    } else {
        doc.to_string()
    }
}

fn kind_hint(kind: &Kind) -> String {
    match kind {
        Kind::Bool { .. } => "булево значение (True или False)".to_string(),
        Kind::Choice { values, .. } => format!("одно из значений: {}", values.join(", ")),
        Kind::Series { .. } => "список значений".to_string(),
        Kind::Text { .. } => "строка".to_string(),
    }
}

fn nav_rows_lang(lang: Lang, back: Option<&str>) -> String {
    match back {
        Some(back) => rich_button_row(&[
            (t(lang, "hk.heroku_config.back_btn"), back.to_string()),
            (t(lang, "hk.heroku_config.close_btn"), "g:close".to_string()),
        ]),
        None => rich_button_row(&[(
            t(lang, "hk.heroku_config.close_btn"),
            "g:close".to_string(),
        )]),
    }
}

fn button(label: &str, data: &str) -> String {
    rich_button_row(&[(label.to_string(), data.to_string())])
}

pub fn render_root(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let mut html = t(lang, "hk.heroku_config.choose_core");
    html.push('\n');
    html.push_str(&rich_button_row(&[
        (
            t(lang, "hk.heroku_config.builtin"),
            "g:core".to_string(),
        ),
        (
            t(lang, "hk.heroku_config.external"),
            "g:ext".to_string(),
        ),
    ]));
    html.push('\n');
    html.push_str(&nav_rows_lang(lang, None));
    html
}

pub fn render_core(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let mut html = t(lang, "hk.heroku_config.configure");
    html.push('\n');
    for chunk in MODULES.chunks(2) {
        let buttons: Vec<(String, String)> = chunk
            .iter()
            .map(|module| (module.name.to_string(), format!("g:mod:{}", module.id)))
            .collect();
        html.push_str(&rich_button_row(&buttons));
        html.push('\n');
    }
    html.push_str(&nav_rows_lang(lang, Some("g:home")));
    html
}

fn render_external(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let modules = heroku_mods::scan(account);
    let mut html = format!(
        "<tg-emoji emoji-id=5341715473882955310>⚙️</tg-emoji> <b>{}</b>",
        if lang == Lang::Ru {
            "Выберите внешний модуль"
        } else {
            "Choose an external module"
        }
    );
    html.push('\n');
    if modules.is_empty() {
        html.push_str("<i>Нет загруженных внешних модулей</i>\n");
    } else {
        for chunk in modules.chunks(2) {
            let buttons: Vec<(String, String)> = chunk
                .iter()
                .map(|module| {
                    (
                        module.name.clone(),
                        format!("g:extmod:{}", module.stem),
                    )
                })
                .collect();
            html.push_str(&rich_button_row(&buttons));
            html.push('\n');
        }
    }
    html.push_str(&nav_rows_lang(lang, Some("g:home")));
    html
}

fn render_external_module(account: &AccountRuntime, stem: &str) -> Option<String> {
    let lang = account.lang();
    let modules = heroku_mods::scan(account);
    let module = modules
        .iter()
        .find(|module| module.stem.eq_ignore_ascii_case(stem))?;
    let mut html = t(lang, "hk.heroku_config.configuring_mod");
    let description = if module.description.trim().is_empty() {
        t(lang, "hk.heroku_config.no_options")
    } else {
        format!("<i>ℹ️ {}</i>", escape_html(module.description.trim()))
    };
    html = fill_placeholders(&html, &[&escape_html(&module.name), &description]);
    html.push('\n');
    html.push_str(&nav_rows_lang(lang, Some("g:ext")));
    Some(html)
}

pub fn render_module(account: &AccountRuntime, module_id: &str) -> Option<String> {
    let lang = account.lang();
    let module = module_def(module_id)?;
    let mut lines: Vec<String> = Vec::new();
    for opt in module.options {
        let value = get_val(account, module, opt);
        let hidden = matches!(opt.kind, Kind::Text { hidden: true, .. });
        lines.push(format!(
            "<tg-emoji emoji-id=5253713110111365241>▫️</tg-emoji> <code>{}</code>: {}",
            escape_html(opt.id),
            prep_value(&value, hidden, false)
        ));
    }
    let body = if lines.is_empty() {
        t(lang, "hk.heroku_config.no_options")
    } else {
        lines.join("\n")
    };
    let mut html = fill_placeholders(
        &t(lang, "hk.heroku_config.configuring_mod"),
        &[&escape_html(module.name), &body],
    );
    html.push('\n');
    for chunk in module.options.chunks(2) {
        let buttons: Vec<(String, String)> = chunk
            .iter()
            .map(|opt| {
                (
                    opt.id.to_string(),
                    format!("g:opt:{}:{}", module.id, opt.id),
                )
            })
            .collect();
        html.push_str(&rich_button_row(&buttons));
        html.push('\n');
    }
    html.push_str(&nav_rows_lang(lang, Some("g:core")));
    Some(html)
}

pub fn render_option(
    account: &AccountRuntime,
    module_id: &str,
    opt_id: &str,
    reveal: bool,
) -> Option<String> {
    let lang = account.lang();
    let module = module_def(module_id)?;
    let opt = option_def(module, opt_id)?;
    let current = get_val(account, module, opt);
    let default = default_val(account, module, opt);
    let hidden = matches!(opt.kind, Kind::Text { hidden: true, .. });
    let doc = escape_html(&doc_text(lang, opt.doc));
    let typehint = fill_placeholders(&t(lang, "hk.heroku_config.typehint"), &[&escape_html(&kind_hint(&opt.kind))]);
    let mut html = fill_placeholders(
        &t(lang, "hk.heroku_config.configuring_option"),
        &[
            &escape_html(opt.id),
            &escape_html(module.name),
            &doc,
            &prep_value(&default, hidden && !reveal, reveal),
            &prep_value(&current, hidden, reveal),
            &typehint,
        ],
    );
    if hidden {
        html.push('\n');
        let label = t(
            lang,
            if reveal {
                "hk.heroku_config.hide_value"
            } else {
                "hk.heroku_config.show_hidden"
            },
        );
        html.push_str(&button(
            &label,
            &format!(
                "g:opt:{}:{}:{}",
                module.id,
                opt.id,
                if reveal { "hide" } else { "show" }
            ),
        ));
    }
    html.push('\n');
    let mut rows: Vec<String> = Vec::new();
    let changed = !val_eq(&current, &default);
    match &opt.kind {
        Kind::Bool { .. } => {
            let current_flag = matches!(current, Val::Bool(true));
            let label = if current_flag {
                format!("❌ {} False", t(lang, "hk.heroku_config.set"))
            } else {
                format!("✅ {} True", t(lang, "hk.heroku_config.set"))
            };
            rows.push(button(
                &label,
                &format!(
                    "g:set:{}:{}:{}",
                    module.id,
                    opt.id,
                    if current_flag { "false" } else { "true" }
                ),
            ));
        }
        Kind::Choice { values, .. } => {
            for chunk in values.chunks(3) {
                let buttons: Vec<(String, String)> = chunk
                    .iter()
                    .map(|value| {
                        let current_text = match &current {
                            Val::Text(text) => text.as_str(),
                            _ => "",
                        };
                        let label = if current_text.eq_ignore_ascii_case(value) {
                            format!("✅ {value}")
                        } else {
                            (*value).to_string()
                        };
                        (
                            label,
                            format!("g:set:{}:{}:{}", module.id, opt.id, value),
                        )
                    })
                    .collect();
                rows.push(rich_button_row(&buttons));
            }
        }
        Kind::Series { .. } => {
            rows.push(button(
                &t(lang, "hk.heroku_config.add_item_btn"),
                &format!("g:hint:{}:{}:add", module.id, opt.id),
            ));
            rows.push(button(
                &t(lang, "hk.heroku_config.remove_item_btn"),
                &format!("g:hint:{}:{}:remove", module.id, opt.id),
            ));
        }
        Kind::Text { .. } => {
            rows.push(button(
                &t(lang, "hk.heroku_config.enter_value_btn"),
                &format!("g:input:{}:{}", module.id, opt.id),
            ));
        }
    }
    if changed {
        rows.push(button(
            &t(lang, "hk.heroku_config.set_default_btn"),
            &format!("g:reset:{}:{}", module.id, opt.id),
        ));
    }
    for row in rows {
        if !row.is_empty() {
            html.push_str(&row);
            html.push('\n');
        }
    }
    html.push_str(&nav_rows_lang(lang, Some(&format!("g:mod:{}", module.id))));
    Some(html.trim_end().to_string())
}

fn render_saved(account: &AccountRuntime, module: &Mod, opt: &Opt, reset: bool) -> String {
    let lang = account.lang();
    let current = get_val(account, module, opt);
    let hidden = matches!(opt.kind, Kind::Text { hidden: true, .. });
    let template = if reset {
        t(lang, "hk.heroku_config.option_reset")
    } else {
        t(lang, "hk.heroku_config.option_saved")
    };
    let mut html = fill_placeholders(
        &template,
        &[
            &escape_html(opt.id),
            &escape_html(module.name),
            &prep_value(&current, hidden, false),
        ],
    );
    html.push('\n');
    html.push_str(&nav_rows_lang(lang, Some(&format!("g:mod:{}", module.id))));
    html
}

fn render_validation_error(account: &AccountRuntime, module_id: &str, opt_id: &str, error: &str) -> String {
    let lang = account.lang();
    let mut html = fill_placeholders(
        &t(lang, "hk.heroku_config.validation_error"),
        &[&escape_html(error)],
    );
    html.push('\n');
    html.push_str(&button(
        &t(lang, "hk.heroku_config.try_again"),
        &format!("g:opt:{module_id}:{opt_id}"),
    ));
    html
}

pub fn render_settings_menu(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let prefix = account.prefix();
    let no_nickname = account.no_nickname();
    let rich = account.rich_view();
    let columns = account.help_columns();
    let lang_code = lang.code();
    let mut html = t(lang, "hk.heroku_settings.inline_settings");
    html.push_str(&format!(
        "\n\n<b>Префикс:</b> <code>{}</code>\n<b>Rich-режим:</b> {}\n<b>Колонки помощи:</b> <code>{}</code>\n<b>Язык:</b> <code>{}</code>",
        escape_html(&prefix),
        if rich { "✅" } else { "🚫" },
        columns,
        lang_code
    ));
    html.push('\n');
    html.push_str(&rich_button_row(&[
        (
            format!("{} NoNick", if no_nickname { "✅" } else { "🚫" }),
            "g:menu:nonick".to_string(),
        ),
        (
            format!("{} Rich", if rich { "✅" } else { "🚫" }),
            "g:menu:view".to_string(),
        ),
    ]));
    html.push('\n');
    html.push_str(&rich_button_row(&[
        (
            format!("Колонки: {columns}"),
            "g:menu:cols".to_string(),
        ),
        (
            format!("Язык: {}", lang_code.to_uppercase()),
            "g:menu:lang".to_string(),
        ),
    ]));
    html.push('\n');
    html.push_str(&rich_button_row(&[
        (
            "Префикс команд".to_string(),
            "g:opt:settings:prefix".to_string(),
        ),
        ("Настройки модулей (.cfg)".to_string(), "g:home".to_string()),
    ]));
    html.push('\n');
    html.push_str(&button(
        &t(lang, "hk.heroku_settings.close_menu"),
        "g:close",
    ));
    html.trim_end().to_string()
}

async fn get_panel_html(account: &AccountRuntime, data: &str) -> Option<String> {
    let parts: Vec<&str> = data.split(':').collect();
    match parts.get(1).copied()? {
        "home" => Some(render_root(account)),
        "core" => Some(render_core(account)),
        "ext" => Some(render_external(account)),
        "extmod" => render_external_module(account, parts.get(2).copied().unwrap_or("")),
        "mod" => render_module(account, parts.get(2).copied().unwrap_or("")),
        "opt" => render_option(
            account,
            parts.get(2).copied().unwrap_or(""),
            parts.get(3).copied().unwrap_or(""),
            parts.get(4).copied() == Some("show"),
        ),
        "menu" => Some(render_settings_menu(account)),
        _ => None,
    }
}

pub async fn handle_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    cb_id: &str,
    data: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let lang = account.lang();
    let parts: Vec<&str> = data.split(':').collect();
    let action = parts.get(1).copied().unwrap_or("");
    match action {
        "close" => {
            let html = "<p>😌 Меню закрыто</p>";
            crate::builtin::help::edit_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                html,
            )
            .await?;
            api.answer_callback(cb_id, "", false).await;
            return Ok(());
        }
        "set" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let value = parts.get(4).copied().unwrap_or("");
            let Some(module) = module_def(mod_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            let Some(opt) = option_def(module, opt_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            match set_value(account, module, opt, value) {
                Ok(_) => {
                    let html = render_saved(account, module, opt, false);
                    crate::builtin::help::edit_panel(
                        api,
                        inline_message_id,
                        chat_id,
                        message_id,
                        &account.sanitize_html(html),
                    )
                    .await?;
                    api.answer_callback(cb_id, "", false).await;
                }
                Err(error) => {
                    let html = render_validation_error(account, module.id, opt.id, &error);
                    crate::builtin::help::edit_panel(
                        api,
                        inline_message_id,
                        chat_id,
                        message_id,
                        &account.sanitize_html(html),
                    )
                    .await?;
                    api.answer_callback(cb_id, "", false).await;
                }
            }
            return Ok(());
        }
        "reset" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let Some(module) = module_def(mod_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            let Some(opt) = option_def(module, opt_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            if let Err(error) = reset_value(account, module, opt) {
                let html = render_validation_error(account, module.id, opt.id, &error);
                crate::builtin::help::edit_panel(
                    api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    &account.sanitize_html(html),
                )
                .await?;
            } else {
                let html = render_saved(account, module, opt, true);
                crate::builtin::help::edit_panel(
                    api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    &account.sanitize_html(html),
                )
                .await?;
            }
            api.answer_callback(cb_id, "", false).await;
            return Ok(());
        }
        "input" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let Some(module) = module_def(mod_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            let Some(opt) = option_def(module, opt_id) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            let target_chat = chat_id.unwrap_or(account.id);
            account.set_pending_input(
                target_chat,
                json!({"mod": module.id, "opt": opt.id}),
            );
            let mut html = render_option(account, module.id, opt.id, false)
                .unwrap_or_else(|| render_root(account));
            html.push_str(&format!(
                "\n<blockquote>✍️ <b>Отправьте новое значение следующим сообщением в этот чат</b> (или командой <code>{}cfg {} {} значение</code>).</blockquote>",
                escape_html(&account.prefix()),
                module.id,
                opt.id
            ));
            crate::builtin::help::edit_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                &account.sanitize_html(html),
            )
            .await?;
            api.answer_callback(cb_id, "Жду новое значение…", false).await;
            return Ok(());
        }
        "hint" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let kind = parts.get(4).copied().unwrap_or("add");
            let prefix = account.prefix();
            let text = format!(
                "Используйте: {prefix}cfg {mod_id} {opt_id} {kind} <значение>\nНапример: {prefix}cfg {mod_id} {opt_id} {kind} {}",
                if kind == "remove" { "<элемент>" } else { "." }
            );
            api.answer_callback(cb_id, &text, true).await;
            return Ok(());
        }
        "menu" => {
            let sub = parts.get(2).copied().unwrap_or("");
            match sub {
                "nonick" => {
                    let now = !account.no_nickname();
                    if let Err(err) = store_set(account, "settings.no_nickname", &now) {
                        api.answer_callback(cb_id, &err, true).await;
                        return Ok(());
                    }
                    if now && account.prefix() == "." {
                        api.answer_callback(
                            cb_id,
                            &t(lang, "hk.heroku_settings.nonick_warning"),
                            true,
                        )
                        .await;
                    } else {
                        api.answer_callback(
                            cb_id,
                            &t(lang, "hk.heroku_settings.setting_saved"),
                            false,
                        )
                        .await;
                    }
                }
                "view" => {
                    let mode = if account.rich_view() { "plain" } else { "rich" };
                    if let Err(err) = store_set(account, "settings.view", &mode) {
                        api.answer_callback(cb_id, &err, true).await;
                        return Ok(());
                    }
                    api.answer_callback(
                        cb_id,
                        &t(lang, "hk.heroku_settings.setting_saved"),
                        false,
                    )
                    .await;
                }
                "cols" => {
                    let next = (account.help_columns() % 4) + 1;
                    if let Err(err) = store_set(account, "help.columns", &next.to_string()) {
                        api.answer_callback(cb_id, &err, true).await;
                        return Ok(());
                    }
                    api.answer_callback(
                        cb_id,
                        &t(lang, "hk.heroku_settings.setting_saved"),
                        false,
                    )
                    .await;
                }
                "lang" => {
                    let next = if lang == Lang::Ru { "en" } else { "ru" };
                    if let Err(err) = store_set(account, "settings.lang", &next) {
                        api.answer_callback(cb_id, &err, true).await;
                        return Ok(());
                    }
                    api.answer_callback(
                        cb_id,
                        &t(lang, "hk.heroku_settings.setting_saved"),
                        false,
                    )
                    .await;
                }
                _ => {
                    api.answer_callback(cb_id, "", false).await;
                    return Ok(());
                }
            }
            let html = render_settings_menu(account);
            crate::builtin::help::edit_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                &account.sanitize_html(html),
            )
            .await?;
            return Ok(());
        }
        _ => {}
    }

    let Some(html) = get_panel_html(account, data).await else {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    };
    crate::builtin::help::edit_panel(
        api,
        inline_message_id,
        chat_id,
        message_id,
        &account.sanitize_html(html),
    )
    .await?;
    api.answer_callback(cb_id, "", false).await;
    Ok(())
}

/// Sends a button menu as a rich article (preferred) or plain-text fallback.
pub async fn send_menu(
    account: &AccountRuntime,
    ctx: &CommandContext,
    html: String,
    fallback: String,
) -> anyhow::Result<()> {
    let html = account.sanitize_html(html);
    let fallback = account.sanitize_text(fallback);
    if account.bot_api().is_some() {
        let plain = html_to_plain(&html);
        let mut lines = plain.lines().filter(|line| !line.trim().is_empty());
        let title = lines.next().unwrap_or("SheoUB").to_string();
        let description = lines.next().unwrap_or("SheoUB").to_string();
        if crate::inline_panel::send_article(
            account,
            ctx.peer,
            ctx.chat_id,
            &sheo_core::util::truncate(&title, 80),
            &sheo_core::util::truncate(&description, 120),
            html.clone(),
        )
        .await
        .is_ok()
        {
            return Ok(());
        }
    }
    let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
    account.tg.send_text(ctx.peer, fallback, reply_to, false).await?;
    Ok(())
}

fn menu_fallback(html: &str) -> String {
    html_to_plain(html)
}

/// `.cfg` entry point.
pub async fn run_command(ctx: &CommandContext) -> anyhow::Result<()> {
    let account = &ctx.account;
    let lang = ctx.lang;
    let args = ctx.arg_list();
    if args.is_empty() {
        let html = render_root(account);
        return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
    }
    let module_id = args[0];
    let Some(module) = module_def(module_id) else {
        let html = format!(
            "🚫 <b>Модуль</b> <code>{}</code> <b>не найден.</b>",
            escape_html(module_id)
        );
        return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
    };
    if args.len() == 1 {
        let html = render_module(account, module.id).unwrap_or_else(|| render_root(account));
        return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
    }
    let opt_id = args[1];
    let Some(opt) = option_def(module, opt_id) else {
        let options = module
            .options
            .iter()
            .map(|opt| format!("<code>{}</code>", escape_html(opt.id)))
            .collect::<Vec<_>>()
            .join(", ");
        let html = fill_placeholders(
            &t(lang, "hk.heroku_config.no_option"),
            &[&escape_html(module.name), &escape_html(opt_id), &options],
        );
        return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
    };
    if args.len() == 2 {
        let html = render_option(account, module.id, opt.id, false)
            .unwrap_or_else(|| render_root(account));
        return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
    }
    // Series add/remove syntax: .cfg settings prefixes add . ; remove !
    if matches!(opt.kind, Kind::Series { .. }) && matches!(args[2], "add" | "remove") {
        if args.len() < 4 {
            let html = format!(
                "Используйте: <code>{prefix}cfg {mod_id} {opt_id} {op} &lt;значение&gt;</code>",
                prefix = escape_html(&account.prefix()),
                mod_id = module.id,
                opt_id = opt.id,
                op = args[2]
            );
            return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
        }
        let items: Vec<String> = args[3..]
            .join(" ")
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        let current = match get_val(account, module, opt) {
            Val::List(list) => list,
            _ => vec![config_prefix(account)],
        };
        let next: Vec<String> = if args[2] == "add" {
            let mut merged = current.clone();
            for item in items {
                if !merged.iter().any(|existing| existing == &item) {
                    merged.push(item);
                }
            }
            merged
        } else {
            let remaining: Vec<String> = current
                .into_iter()
                .filter(|existing| !items.iter().any(|item| item == existing))
                .collect();
            if remaining.is_empty() {
                let html = fill_placeholders(
                    &t(lang, "hk.heroku_config.validation_error"),
                    &["Список префиксов не может быть пустым"],
                );
                return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
            }
            remaining
        };
        match set_value(account, module, opt, &next.join(" ")) {
            Ok(_) => {
                let html = render_saved(account, module, opt, false);
                return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
            }
            Err(error) => {
                let html = render_validation_error(account, module.id, opt.id, &error);
                return send_menu(account, ctx, html.clone(), menu_fallback(&html)).await;
            }
        }
    }
    let raw_value = args[2..].join(" ");
    match set_value(account, module, opt, &raw_value) {
        Ok(_) => {
            let html = render_saved(account, module, opt, false);
            send_menu(account, ctx, html.clone(), menu_fallback(&html)).await
        }
        Err(error) => {
            let html = render_validation_error(account, module.id, opt.id, &error);
            send_menu(account, ctx, html.clone(), menu_fallback(&html)).await
        }
    }
}

/// Consumes a pending value input (`g:input`) from an outgoing message.
pub async fn consume_pending_input(
    account: &AccountRuntime,
    chat_id: i64,
    peer: sheo_tl::PeerRef,
    message_id: i32,
    text: &str,
) -> bool {
    let Some(payload) = account.take_pending_input(chat_id) else {
        return false;
    };
    let mod_id = payload.get("mod").and_then(|value| value.as_str()).unwrap_or("");
    let opt_id = payload.get("opt").and_then(|value| value.as_str()).unwrap_or("");
    let html = if text.trim().eq_ignore_ascii_case("отмена") || text.trim().eq_ignore_ascii_case("cancel") {
        "<p>Отменено</p>".to_string()
    } else if let Some(module) = module_def(mod_id) {
        if let Some(opt) = option_def(module, opt_id) {
            match set_value(account, module, opt, text) {
                Ok(_) => render_saved(account, module, opt, false),
                Err(error) => render_validation_error(account, module.id, opt.id, &error),
            }
        } else {
            format!("<p>{}</p>", escape_html("Параметр не найден"))
        }
    } else {
        format!("<p>{}</p>", escape_html("Модуль не найден"))
    };
    let html = account.sanitize_html(html);
    if account.tg.edit_html(peer, message_id, html).await.is_err() {
        let plain = account.sanitize_text("<p>Сохранено</p>".to_string());
        let _ = account.tg.edit_text(peer, message_id, plain).await;
    }
    true
}
