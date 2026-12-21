//! Port of Heroku `heroku_config.py`: interactive button configurator (`.cfg` / `.config`).

use std::sync::Arc;

use serde_json::{Value, json};
use hetor_core::util::{apply_template, escape_html, fill_placeholders, html_to_plain};
use hetor_core::{Lang, t};

use crate::botapi::{BotApi, rich_button_row};
use crate::heroku_mods;
use crate::registry::CommandContext;
use crate::runtime::AccountRuntime;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Bool { default: bool },
    Choice { default: &'static str, values: &'static [&'static str] },
    Text { default: &'static str, hidden: bool },
    OptionalText,
    Series { default: &'static [&'static str] },
}

struct Opt {
    id: &'static str,
    label: (&'static str, &'static str),
    doc: (&'static str, &'static str),
    kind: Kind,
}

struct Mod {
    id: &'static str,
    name: (&'static str, &'static str),
    options: &'static [Opt],
}

static TRANSLATE_PROVIDERS: &[&str] = &["telegram", "google"];

static DEFAULT_PING_MESSAGE: &str = "<blockquote><b>𝙿𝚒𝚗𝚐:</b> <code>{ping}</code> мс</blockquote><blockquote><b>𝚄𝚙𝚝𝚒𝚖𝚎:</b> <code>{uptime}</code></blockquote>";
pub(crate) const DEFAULT_INFO_BANNER: &str = "https://raw.githubusercontent.com/annreya/hetor/main/assets/hetor-banner.jpg";

fn pick(lang: Lang, pair: &(&'static str, &'static str)) -> &'static str {
    if lang == Lang::En { pair.1 } else { pair.0 }
}

static MODULES: &[Mod] = &[
    Mod {
        id: "ai",
        name: ("AI", "AI"),
        options: &[
            Opt {
                id: "enabled",
                label: ("ИИ-помощник", "AI assistant"),
                doc: ("Включает .ai и проверку модулей через ИИ", "Turns on .ai and AI module checks"),
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "check_malicious",
                label: ("Проверка модулей", "Module safety check"),
                doc: ("Смотреть, нет ли в коде загружаемого модуля чего-то опасного", "Check new modules for malicious code"),
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "fix_errors",
                label: ("Исправление ошибок", "Fix errors"),
                doc: ("Предлагать ИИ починить ошибки, найденные в модуле", "Let AI offer fixes for errors found in a module"),
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "memory",
                label: ("Память диалога", "Dialogue memory"),
                doc: ("Помнить последние сообщения .ai в каждом чате и учитывать их в следующих ответах", "Remember recent .ai messages per chat and use them in follow-up answers"),
                kind: Kind::Bool { default: true },
            },
            Opt {
                id: "model",
                label: ("Модель", "Model"),
                doc: ("Название модели. Например: qwen2.5-1.5b-instruct или gpt-4o-mini", "Model name, e.g. qwen2.5-1.5b-instruct or gpt-4o-mini"),
                kind: Kind::OptionalText,
            },
            Opt {
                id: "base_url",
                label: ("Адрес API", "API address"),
                doc: ("Адрес API. Локальный ИИ: http://127.0.0.1:11434/v1. Бесплатно: OpenRouter, Groq, Google AI Studio", "API address. Local AI: http://127.0.0.1:11434/v1. Free: OpenRouter, Groq, Google AI Studio"),
                kind: Kind::OptionalText,
            },
            Opt {
                id: "api_key",
                label: ("Ключ API", "API key"),
                doc: ("Ключ выбранного сервиса. Для локального ИИ можно оставить пустым", "Service key. Can be empty for local AI"),
                kind: Kind::Text { default: "", hidden: true },
            },
        ],
    },
    Mod {
        id: "help",
        name: ("Help", "Help"),
        options: &[
            Opt {
                id: "show_preview_in_help",
                label: ("Баннеры модулей", "Module banners"),
                doc: ("Показывать ссылку на баннер в карточке модуля", "Show a banner link on module cards"),
                kind: Kind::Bool { default: true },
            },
        ],
    },
    Mod {
        id: "info",
        name: ("Info", "Info"),
        options: &[
            Opt {
                id: "custom_message",
                label: ("Свой текст .info", "Custom .info text"),
                doc: ("Заменить текст .info своим. Можно вставить {me}, {uptime}, {ping} и другие поля", "Replace .info with your own text. Use {me}, {uptime}, {ping} and other fields"),
                kind: Kind::OptionalText,
            },
            Opt {
                id: "banner_url",
                label: ("Баннер", "Banner"),
                doc: ("Ссылка на картинку для .info и .ubinfo", "Image URL for .info and .ubinfo"),
                kind: Kind::Text { default: DEFAULT_INFO_BANNER, hidden: false },
            },
            Opt {
                id: "ping_emoji",
                label: ("Эмодзи пинга", "Ping emoji"),
                doc: ("Показывается, пока считается задержка ответа", "Shown while the reply delay is measured"),
                kind: Kind::Text { default: "", hidden: false },
            },
        ],
    },
    Mod {
        id: "loader",
        name: ("Loader", "Loader"),
        options: &[
            Opt {
                id: "modules_repo",
                label: ("Основной репозиторий", "Main repository"),
                doc: ("Ссылка на корень репозитория с full.txt для загрузки модулей", "Repository root URL with full.txt for module downloads"),
                kind: Kind::Text { default: "https://raw.githubusercontent.com/coddrago/modules/main", hidden: false },
            },
            Opt {
                id: "additional_repos",
                label: ("Дополнительные репозитории", "Additional repositories"),
                doc: ("Дополнительные репозитории с full.txt, по одному в строке или через пробел", "Additional repositories with full.txt, separated by spaces"),
                kind: Kind::Series { default: &[] },
            },
            Opt {
                id: "basic_auth",
                label: ("Авторизация репозитория", "Repository auth"),
                doc: ("Логин:пароль для приватного репозитория. Оставьте пустым, если не нужно", "user:password for a private repository. Leave empty if not needed"),
                kind: Kind::OptionalText,
            },
        ],
    },
    Mod {
        id: "security",
        name: ("Security", "Security"),
        options: &[
            Opt {
                id: "allow_nonstandart_prefixes",
                label: ("Необычные префиксы", "Custom prefixes"),
                doc: ("Разрешить префиксы из нескольких символов и эмодзи", "Allow multi-character and emoji prefixes"),
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "alias_emoji",
                label: ("Значок алиасов", "Alias bullet"),
                doc: ("Чем помечать алиасы в списке .aliases", "Bullet used for aliases in .aliases"),
                kind: Kind::Text { default: "", hidden: false },
            },
        ],
    },
    Mod {
        id: "test",
        name: ("Test", "Test"),
        options: &[
            Opt {
                id: "custom_message",
                label: ("Текст .ping", "Ping text"),
                doc: ("Шаблон ответа .ping. Доступны {ping}, {uptime}, {hostname}, {user}, {platform}", "Ping reply template. Fields: {ping}, {uptime}, {hostname}, {user}, {platform}"),
                kind: Kind::Text { default: DEFAULT_PING_MESSAGE, hidden: false },
            },
            Opt {
                id: "hint",
                label: ("Подсказка", "Hint"),
                doc: ("Иногда добавляется к .ping. Оставь пустым, чтобы убрать", "Sometimes appended to .ping. Leave empty to disable"),
                kind: Kind::OptionalText,
            },
            Opt {
                id: "ping_emoji",
                label: ("Эмодзи пинга", "Ping emoji"),
                doc: ("Показывается, пока считается задержка ответа", "Shown while the reply delay is measured"),
                kind: Kind::Text { default: "", hidden: false },
            },
            Opt {
                id: "banner_url",
                label: ("Баннер", "Banner"),
                doc: ("Картинка для .ping, если в шаблоне есть {img}", "Image for .ping when the template uses {img}"),
                kind: Kind::OptionalText,
            },
        ],
    },
    Mod {
        id: "translate",
        name: ("Translator", "Translator"),
        options: &[
            Opt {
                id: "only_text",
                label: ("Только перевод", "Translation only"),
                doc: ("Присылать только переведённый текст, без подписи", "Send only the translated text without a caption"),
                kind: Kind::Bool { default: false },
            },
            Opt {
                id: "provider",
                label: ("Сервис перевода", "Translation service"),
                doc: ("Кто переводит: Telegram или Google", "Translation provider: Telegram or Google"),
                kind: Kind::Choice { default: "telegram", values: TRANSLATE_PROVIDERS },
            },
        ],
    },
];
fn module_def(query: &str) -> Option<&'static Mod> {
    let clean = query.trim();
    MODULES.iter().find(|module| {
        module.id.eq_ignore_ascii_case(clean)
            || module.name.0.eq_ignore_ascii_case(clean)
            || module.name.1.eq_ignore_ascii_case(clean)
    })
}

fn option_def(module: &'static Mod, id: &str) -> Option<&'static Opt> {
    let clean = id.trim();
    module.options.iter().find(|opt| {
        opt.id.eq_ignore_ascii_case(clean)
            || opt.label.0.eq_ignore_ascii_case(clean)
            || opt.label.1.eq_ignore_ascii_case(clean)
    })
}

fn hk(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.heroku_config.{key}"))
}

fn module_name(lang: Lang, module: &Mod) -> &'static str {
    pick(lang, &module.name)
}

fn opt_label(lang: Lang, opt: &Opt) -> &'static str {
    pick(lang, &opt.label)
}

fn opt_doc(lang: Lang, opt: &Opt) -> &'static str {
    pick(lang, &opt.doc)
}

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Bool(bool),
    Text(String),
    None,
    List(Vec<String>),
}

fn store_get<T: serde::de::DeserializeOwned>(account: &AccountRuntime, key: &str) -> Option<T> {
    account.store.lock().ok().and_then(|store| store.get(key))
}

fn store_set<T: serde::Serialize>(account: &AccountRuntime, key: &str, value: &T) -> Result<(), String> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| "store lock poisoned".to_string())?;
    store.set(key, value).map_err(|err| err.to_string())?;
    store.save().map_err(|err| err.to_string())
}

fn store_remove(account: &AccountRuntime, keys: &[String]) -> Result<(), String> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| "store lock poisoned".to_string())?;
    for key in keys {
        store.remove(key);
    }
    store.save().map_err(|err| err.to_string())
}

fn key_prefix(module: &Mod) -> &'static str {
    match module.id {
        "security" => "settings",
        other => other,
    }
}

fn store_key(module: &Mod, opt: &Opt) -> String {
    format!("{}.{}", key_prefix(module), opt.id)
}

fn get_val(account: &AccountRuntime, module: &Mod, opt: &Opt) -> Val {
    let key = store_key(module, opt);
    match &opt.kind {
        Kind::Bool { default } => Val::Bool(store_get::<bool>(account, &key).unwrap_or(*default)),
        Kind::Choice { default, .. } => {
            Val::Text(store_get::<String>(account, &key).unwrap_or_else(|| (*default).to_string()))
        }
        Kind::Text { default, .. } => {
            Val::Text(store_get::<String>(account, &key).unwrap_or_else(|| (*default).to_string()))
        }
        Kind::OptionalText => match store_get::<String>(account, &key) {
            Some(value) => Val::Text(value),
            None => Val::None,
        },
        Kind::Series { default } => Val::List(
            store_get::<Vec<String>>(account, &key)
                .unwrap_or_else(|| default.iter().map(|value| (*value).to_string()).collect()),
        ),
    }
}

fn default_val(opt: &Opt) -> Val {
    match &opt.kind {
        Kind::Bool { default } => Val::Bool(*default),
        Kind::Choice { default, .. } => Val::Text((*default).to_string()),
        Kind::Text { default, .. } => Val::Text((*default).to_string()),
        Kind::OptionalText => Val::None,
        Kind::Series { default } => {
            Val::List(default.iter().map(|value| (*value).to_string()).collect())
        }
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "да" | "вкл" | "включить" => Some(true),
        "false" | "0" | "off" | "no" | "нет" | "выкл" | "выключить" => Some(false),
        _ => None,
    }
}

fn parse_series(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = Vec::new();
        for part in inner.split(',') {
            let item = part.trim().trim_matches(|c| c == '\'' || c == '"').trim();
            if !item.is_empty() {
                out.push(item.to_string());
            }
        }
        return out;
    }
    trimmed
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn validator_text(lang: Lang, opt: &Opt) -> String {
    match &opt.kind {
        Kind::Bool { .. } => t(lang, "hk.$validators.boolean"),
        Kind::Choice { values, .. } => {
            t(lang, "hk.$validators.choice").replace("{possible}", &values.join(", "))
        }
        Kind::Series { .. } => t(lang, "hk.$validators.series")
            .replace("{len}", "")
            .replace("{each}", ""),
        Kind::Text { .. } | Kind::OptionalText => t(lang, "hk.$validators.string"),
    }
}

fn validation_error(lang: Lang, template_key: &str, args: &[(&str, &str)]) -> String {
    let raw = t(lang, &format!("hk.$validators.{template_key}"));
    let mut out = raw;
    for (key, value) in args {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

fn set_val(account: &AccountRuntime, module: &Mod, opt: &Opt, raw: &str) -> Result<Val, String> {
    let lang = account.lang();
    let key = store_key(module, opt);
    match &opt.kind {
        Kind::Bool { .. } => {
            let value = parse_bool(raw).ok_or_else(|| {
                validation_error(lang, "err_boolean", &[("value", raw.trim())])
            })?;
            store_set(account, &key, &value)?;
            Ok(Val::Bool(value))
        }
        Kind::Choice { values, .. } => {
            let matched = values
                .iter()
                .find(|value| value.eq_ignore_ascii_case(raw.trim()))
                .ok_or_else(|| {
                    validation_error(
                        lang,
                        "err_choice",
                        &[("value", raw.trim()), ("possible", &values.join(", "))],
                    )
                })?;
            store_set(account, &key, &matched.to_string())?;
            Ok(Val::Text((*matched).to_string()))
        }
        Kind::Text { .. } => {
            store_set(account, &key, &raw.to_string())?;
            Ok(Val::Text(raw.to_string()))
        }
        Kind::OptionalText => {
            store_set(account, &key, &raw.to_string())?;
            Ok(Val::Text(raw.to_string()))
        }
        Kind::Series { .. } => {
            let list = parse_series(raw);
            store_set(account, &key, &list)?;
            Ok(Val::List(list))
        }
    }
}

fn set_series(account: &AccountRuntime, module: &Mod, opt: &Opt, list: &[String]) -> Result<Val, String> {
    let key = store_key(module, opt);
    store_set(account, &key, &list.to_vec())?;
    Ok(Val::List(list.to_vec()))
}

fn reset_val(account: &AccountRuntime, module: &Mod, opt: &Opt) -> Result<(), String> {
    store_remove(account, &[store_key(module, opt)])
}

fn prep_value(value: &Val, hidden: bool, reveal: bool) -> String {
    match value {
        Val::None => "<b><code>None</code></b>".to_string(),
        Val::Bool(flag) => format!("<b><code>{}</code></b>", if *flag { "True" } else { "False" }),
        Val::Text(text) => {
            if hidden && !reveal {
                format!("<b><code>{}</code></b>", "*".repeat(text.chars().count().max(1)))
            } else {
                format!("<b><code>{}</code></b>", escape_html(text.trim()))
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

fn button(label: &str, data: &str) -> String {
    rich_button_row(&[(label.to_string(), data.to_string())])
}

fn nav_html(lang: Lang, back: Option<&str>) -> String {
    let buttons: Vec<(String, String)> = match back {
        Some(back) => vec![
            (hk(lang, "back_btn"), back.to_string()),
            (hk(lang, "close_btn"), "g:close".to_string()),
        ],
        None => vec![(hk(lang, "close_btn"), "g:close".to_string())],
    };
    rich_button_row(&buttons)
}

fn is_hidden_opt(opt: &Opt) -> bool {
    matches!(opt.kind, Kind::Text { hidden: true, .. })
}

pub fn render_root(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let mut html = hk(lang, "choose_core");
    html.push('\n');
    html.push_str(&rich_button_row(&[
        (hk(lang, "builtin"), "g:core".to_string()),
        (hk(lang, "external"), "g:ext".to_string()),
    ]));
    html.push('\n');
    html.push_str(&nav_html(lang, None));
    html
}

pub fn render_core(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let mut html = hk(lang, "configure");
    html.push('\n');
    let mut names: Vec<&'static Mod> = MODULES.iter().collect();
    names.sort_by_key(|module| module_name(lang, module).to_lowercase());
    for chunk in names.chunks(3) {
        let buttons: Vec<(String, String)> = chunk
            .iter()
            .map(|module| (module_name(lang, module).to_string(), format!("g:mod:{}", module.id)))
            .collect();
        html.push_str(&rich_button_row(&buttons));
        html.push('\n');
    }
    html.push_str(&nav_html(lang, Some("g:home")));
    html
}

fn render_external(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let modules = heroku_mods::scan(account);
    let mut html = hk(lang, "configure");
    html.push('\n');
    if modules.is_empty() {
        html.push_str(&format!("{}\n", hk(lang, "no_options")));
    } else {
        for chunk in modules.chunks(3) {
            let buttons: Vec<(String, String)> = chunk
                .iter()
                .map(|module| {
                    ext_button_pair(
                        account,
                        &module.name,
                        json!({"a": "mod", "stem": module.stem}),
                    )
                })
                .collect();
            html.push_str(&rich_button_row(&buttons));
            html.push('\n');
        }
    }
    html.push_str(&nav_html(lang, Some("g:home")));
    html
}

pub fn render_module(account: &AccountRuntime, module_id: &str) -> Option<String> {
    let lang = account.lang();
    let module = module_def(module_id)?;
    let mut lines = Vec::new();
    for opt in module.options {
        let value = get_val(account, module, opt);
        let hidden = is_hidden_opt(opt);
        lines.push(format!(
            " <b>{}</b>: {}",
            escape_html(opt_label(lang, opt)),
            prep_value(&value, hidden, false)
        ));
    }
    let body = if lines.is_empty() {
        hk(lang, "no_options")
    } else {
        lines.join("\n")
    };
    let mut html = fill_placeholders(
        &hk(lang, "configuring_mod"),
        &[&escape_html(module_name(lang, module)), &body],
    );
    html.push('\n');
    for chunk in module.options.chunks(2) {
        let buttons: Vec<(String, String)> = chunk
            .iter()
            .map(|opt| (opt_label(lang, opt).to_string(), format!("g:opt:{}:{}", module.id, opt.id)))
            .collect();
        html.push_str(&rich_button_row(&buttons));
        html.push('\n');
    }
    html.push_str(&nav_html(lang, Some("g:core")));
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
    let default = default_val(opt);
    let hidden = is_hidden_opt(opt);
    let doc = escape_html(opt_doc(lang, opt));
    let typehint = hk(lang, "typehint").replace("{}", &escape_html(&validator_text(lang, opt)));
    let mut html = fill_placeholders(
        &hk(lang, "configuring_option"),
        &[
            &escape_html(opt_label(lang, opt)),
            &escape_html(module_name(lang, module)),
            &doc,
            &prep_value(&default, hidden && !reveal, reveal),
            &prep_value(&current, hidden, reveal),
            &typehint,
        ],
    );
    html.push('\n');
    if hidden {
        html.push_str(&button(
            &hk(lang, if reveal { "hide_value" } else { "show_hidden" }),
            &format!(
                "g:opt:{}:{}:{}",
                module.id,
                opt.id,
                if reveal { "hide" } else { "show" }
            ),
        ));
        html.push('\n');
    }
    let changed = current != default;
    let mut rows: Vec<String> = Vec::new();
    match &opt.kind {
        Kind::Bool { .. } => {
            let flag = matches!(current, Val::Bool(true));
            let label = if flag {
                if lang == Lang::En { " Turn off".to_string() } else { " Выключить".to_string() }
            } else {
                if lang == Lang::En { " Turn on".to_string() } else { " Включить".to_string() }
            };
            rows.push(button(
                &label,
                &format!("g:set:{}:{}:{}", module.id, opt.id, if flag { "false" } else { "true" }),
            ));
            if changed {
                rows.push(button(
                    &hk(lang, "set_default_btn"),
                    &format!("g:reset:{}:{}", module.id, opt.id),
                ));
            }
        }
        Kind::Choice { values, .. } => {
            rows.push(button(
                &hk(lang, "enter_value_btn"),
                &format!("g:input:{}:{}", module.id, opt.id),
            ));
            let current_text = match &current {
                Val::Text(text) => text.clone(),
                _ => String::new(),
            };
            let max_rows = if changed { 6 } else { 7 };
            let chunks: Vec<&[&str]> = values.chunks(2).take(max_rows).collect();
            for chunk in chunks {
                let buttons: Vec<(String, String)> = chunk
                    .iter()
                    .map(|value| {
                        let icon = if current_text.eq_ignore_ascii_case(value) { "[x]" } else { "[ ]" };
                        let shown = if value.chars().count() < 20 {
                            value.to_string()
                        } else {
                            format!("{}…", value.chars().take(20).collect::<String>())
                        };
                        (
                            format!("{icon} {shown}"),
                            format!("g:set:{}:{}:{}", module.id, opt.id, value),
                        )
                    })
                    .collect();
                rows.push(rich_button_row(&buttons));
            }
            if changed {
                rows.push(button(
                    &hk(lang, "set_default_btn"),
                    &format!("g:reset:{}:{}", module.id, opt.id),
                ));
            }
        }
        Kind::Series { .. } => {
            rows.push(button(
                &hk(lang, "enter_value_btn"),
                &format!("g:input:{}:{}", module.id, opt.id),
            ));
            let mut row = Vec::new();
            if !matches!(&current, Val::List(items) if items.is_empty()) {
                row.push((
                    hk(lang, "remove_item_btn"),
                    format!("g:remove:{}:{}", module.id, opt.id),
                ));
            }
            row.push((
                hk(lang, "add_item_btn"),
                format!("g:add:{}:{}", module.id, opt.id),
            ));
            rows.push(rich_button_row(&row));
            if changed {
                rows.push(button(
                    &hk(lang, "set_default_btn"),
                    &format!("g:reset:{}:{}", module.id, opt.id),
                ));
            }
        }
        Kind::Text { .. } | Kind::OptionalText => {
            rows.push(button(
                &hk(lang, "enter_value_btn"),
                &format!("g:input:{}:{}", module.id, opt.id),
            ));
            rows.push(button(
                &hk(lang, "set_default_btn"),
                &format!("g:reset:{}:{}", module.id, opt.id),
            ));
        }
    }
    for row in rows {
        html.push_str(&row);
        html.push('\n');
    }
    html.push_str(&nav_html(lang, Some(&format!("g:mod:{}", module.id))));
    Some(html.trim_end().to_string())
}

fn render_saved(account: &AccountRuntime, module: &Mod, opt: &Opt, reset: bool, reveal: bool) -> String {
    let lang = account.lang();
    let current = get_val(account, module, opt);
    let hidden = is_hidden_opt(opt);
    let template = hk(lang, if reset { "option_reset" } else { "option_saved" });
    let mut html = fill_placeholders(
        &template,
        &[
            &escape_html(opt_label(lang, opt)),
            &escape_html(module_name(lang, module)),
            &prep_value(&current, hidden, reveal),
        ],
    );
    html.push('\n');
    html.push_str(&nav_html(lang, Some(&format!("g:mod:{}", module.id))));
    html
}

fn render_validation_error(account: &AccountRuntime, module_id: &str, opt_id: &str, error: &str) -> String {
    let lang = account.lang();
    let mut html = fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(error)]);
    html.push('\n');
    html.push_str(&button(
        &hk(lang, "try_again"),
        &format!("g:opt:{module_id}:{opt_id}"),
    ));
    html
}

async fn get_panel_html(account: &AccountRuntime, data: &str) -> Option<String> {
    let parts: Vec<&str> = data.split(':').collect();
    match parts.get(1).copied()? {
        "home" => Some(render_root(account)),
        "core" => Some(render_core(account)),
        "ext" => Some(render_external(account)),
        "mod" => render_module(account, parts.get(2).copied().unwrap_or("")),
        "opt" => render_option(
            account,
            parts.get(2).copied().unwrap_or(""),
            parts.get(3).copied().unwrap_or(""),
            parts.get(4).copied() == Some("show"),
        ),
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
    if action == "x" {
        return handle_ext_callback(
            account,
            api,
            cb_id,
            parts.get(2).copied().unwrap_or(""),
            inline_message_id,
            chat_id,
            message_id,
        )
        .await;
    }
    if action == "extmod" {
        let stem = parts.get(2).copied().unwrap_or("");
        let html = render_ext_module_panel(account, stem)
            .await
            .unwrap_or_else(|| render_external(account));
        crate::builtin::help::edit_panel(
            api,
            inline_message_id,
            chat_id,
            message_id,
            &account.sanitize_html(html),
        )
        .await?;
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    }
    if action == "menu" {
        let sub = parts.get(2).copied().unwrap_or("");
        return crate::builtin::nonick::handle_menu_callback(
            account,
            api,
            cb_id,
            sub,
            inline_message_id,
            chat_id,
            message_id,
        )
        .await;
    }
    if action == "lang" {
        let code = parts.get(2).copied().unwrap_or("");
        let html = match code {
            "menu" => crate::builtin::lang::language_menu(account.lang()),
            "meme" => crate::builtin::lang::meme_menu(account.lang()),
            "downloaded" => t(account.lang(), "hk.translations.no_downloaded"),
            "en" | "ru" => {
                let _ = crate::builtin::lang::set_language(account, code);
                crate::builtin::lang::saved_html(account.lang(), code)
            }
            "de" | "ja" | "jp" | "leet" | "uwu" | "tiktok" | "neofit" => {
                api.answer_callback(
                    cb_id,
                    &t(account.lang(), "hk.translations.incorrect_language"),
                    true,
                )
                .await;
                return Ok(());
            }
            _ => t(account.lang(), "hk.translations.no_downloaded"),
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
        return Ok(());
    }
    match action {
        "close" => {
            api.answer_callback(cb_id, "", false).await;
            let _ = crate::builtin::help::edit_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                &format!("<p>{}</p>", hk(lang, "menu_closed")),
            )
            .await;
            return Ok(());
        }
        "set" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let value = parts.get(4).copied().unwrap_or("");
            let (Some(module), Some(opt)) = (module_def(mod_id), module_def(mod_id).and_then(|m| option_def(m, opt_id))) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            match set_val(account, module, opt, value) {
                Ok(_) => {
                    // MultiChoice / Choice preserve force_hidden in Heroku; irrelevant for our types.
                    let html = render_saved(account, module, opt, false, false);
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
            let (Some(module), Some(opt)) = (module_def(mod_id), module_def(mod_id).and_then(|m| option_def(m, opt_id))) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            if let Err(error) = reset_val(account, module, opt) {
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
                let html = render_saved(account, module, opt, true, false);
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
        "input" | "add" | "remove" => {
            let mod_id = parts.get(2).copied().unwrap_or("");
            let opt_id = parts.get(3).copied().unwrap_or("");
            let (Some(module), Some(opt)) = (module_def(mod_id), module_def(mod_id).and_then(|m| option_def(m, opt_id))) else {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            };
            let mode = match action {
                "add" => "add",
                "remove" => "remove",
                _ => "set",
            };
            if mode != "set" && !matches!(opt.kind, Kind::Series { .. }) {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            }
            let target_chat = chat_id.unwrap_or(account.id);
            account.set_pending_input(
                target_chat,
                json!({
                    "mod": module.id,
                    "opt": opt.id,
                    "mode": mode,
                    "inline_message_id": inline_message_id,
                    "chat_id": chat_id,
                    "message_id": message_id,
                }),
            );
            let instruction = match mode {
                "add" => hk(lang, "add_item_desc"),
                "remove" => hk(lang, "remove_item_desc"),
                _ => hk(lang, "enter_value_desc"),
            };
            let mut html = render_option(account, module.id, opt.id, false)
                .unwrap_or_else(|| render_root(account));
            html.push_str(&format!("\n<blockquote>{}</blockquote>", escape_html(&instruction)));
            crate::builtin::help::edit_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                &account.sanitize_html(html),
            )
            .await?;
            api.answer_callback(cb_id, "", false).await;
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
    let (html, fallback) = account.filter_grep(ctx, html, fallback);
    if account.bot_api().is_some() {
        let plain = hetor_core::util::html_to_plain(&html);
        let mut lines = plain.lines().filter(|line| !line.trim().is_empty());
        let title = lines.next().unwrap_or("nexors").to_string();
        let description = lines.next().unwrap_or("nexors").to_string();
        if crate::inline_panel::send_article(
            account,
            ctx.peer,
            ctx.chat_id,
            &hetor_core::util::truncate(&title, 80),
            &hetor_core::util::truncate(&description, 120),
            html.clone(),
            ctx.reply_target(),
            ctx.topic_id,
        )
        .await
        .is_ok()
        {
            return Ok(());
        }
    }
    let reply_to = ctx.reply_target();
    account.tg.send_text(ctx.peer, fallback, reply_to, false).await?;
    Ok(())
}

fn no_option_text(account: &AccountRuntime, module: &Mod, option: &str) -> String {
    let lang = account.lang();
    let options = module
        .options
        .iter()
        .map(|opt| format!("<code>{}</code>", escape_html(opt_label(lang, opt))))
        .collect::<Vec<_>>()
        .join(", ");
    let module_html = escape_html(module_name(lang, module));
    let option_html = escape_html(option);
    apply_template(
        &hk(lang, "no_option"),
        &[("mod", &module_html), ("opt", &option_html), ("options", &options)],
    )
}

fn parse_update(
    module: &'static Mod,
    raw: &str,
    reply_text: Option<&str>,
    first_part: bool,
) -> Option<(String, String)> {
    if first_part {
        let split: Vec<&str> = raw.splitn(3, char::is_whitespace).collect();
        if split.len() == 3 && option_def(module, split[1]).is_some() {
            return Some((split[1].to_string(), split[2].trim().to_string()));
        }
        let split2: Vec<&str> = raw.splitn(2, char::is_whitespace).collect();
        if split2.len() == 2 {
            if let Some(reply) = reply_text {
                if option_def(module, split2[1]).is_some() {
                    return Some((split2[1].trim().to_string(), reply.to_string()));
                }
            }
        }
        return None;
    }
    let split: Vec<&str> = raw.splitn(2, char::is_whitespace).collect();
    if split.len() == 2 {
        return Some((split[0].to_string(), split[1].trim().to_string()));
    }
    None
}

async fn reply_text_for(ctx: &CommandContext) -> Option<String> {
    ctx.reply_to?;
    let message = ctx.reply_message().await?;
    let text = hetor_tl::message_text(&message);
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// `.cfg` entry point (port of `HerokuConfigMod._configcmd_impl`).
pub async fn run_command(ctx: &CommandContext) -> anyhow::Result<()> {
    let account = &ctx.account;
    let lang = ctx.lang;
    let raw = ctx.args.trim();
    if raw.is_empty() {
        let html = render_root(account);
        let fallback = hetor_core::util::html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    let args_s: Vec<&str> = raw.split_whitespace().collect();
    let Some(module) = module_def(args_s[0]) else {
        if find_ext_module(account, args_s[0]).is_some() {
            return run_ext_command(ctx, raw, &args_s).await;
        }
        let html = render_root(account);
        let fallback = hetor_core::util::html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    };
    let parts: Vec<&str> = raw.split("&&").map(str::trim).filter(|part| !part.is_empty()).collect();
    let reply_text = reply_text_for(ctx).await;
    if let Some(first_update) = parse_update(module, parts[0], reply_text.as_deref(), true) {
        let mut lines = Vec::new();
        let updates = std::iter::once(first_update).chain(
            parts[1..]
                .iter()
                .filter_map(|part| parse_update(module, part, None, false)),
        );
        let mut last_opt: Option<&Opt> = None;
        for (option, value) in updates {
            let Some(opt) = option_def(module, &option) else {
                let mut html = lines.join("\n");
                if !html.is_empty() {
                    html.push_str("\n\n");
                }
                html.push_str(&no_option_text(account, module, &option));
                return send_menu(
                    account,
                    ctx,
                    html.clone(),
                    hetor_core::util::html_to_plain(&account.sanitize_html(html)),
                )
                .await;
            };
            let reset_requested = matches!(
                value.trim().to_lowercase().as_str(),
                "reset" | "сброс" | "default" | "по умолчанию"
            );
            let result = if reset_requested {
                reset_val(account, module, opt).map(|_| get_val(account, module, opt))
            } else {
                set_val(account, module, opt, &value)
            };
            match result {
                Ok(current) => {
                    let saved = fill_placeholders(
                        &hk(lang, if reset_requested { "option_reset" } else { "option_saved" }),
                        &[
                            &escape_html(opt_label(lang, opt)),
                            &escape_html(module_name(lang, module)),
                            &prep_value(&current, is_hidden_opt(opt), false),
                        ],
                    );
                    lines.push(saved);
                    last_opt = Some(opt);
                }
                Err(error) => {
                    let mut html = lines.join("\n");
                    if !html.is_empty() {
                        html.push_str("\n\n");
                    }
                    html.push_str(&fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(&error)]));
                    html.push('\n');
                    html.push_str(&button(
                        &hk(lang, "back_btn"),
                        &format!("g:opt:{}:{}", module.id, opt.id),
                    ));
                    return send_menu(
                        account,
                        ctx,
                        html.clone(),
                        hetor_core::util::html_to_plain(&account.sanitize_html(html)),
                    )
                    .await;
                }
            }
        }
        let mut html = lines.join("\n");
        if last_opt.is_some() {
            html.push('\n');
            html.push_str(&nav_html(lang, Some(&format!("g:mod:{}", module.id))));
        }
        let fallback = hetor_core::util::html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    if args_s.len() == 1 {
        let html = render_module(account, module.id).unwrap_or_else(|| render_root(account));
        let fallback = hetor_core::util::html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    if let Some(opt) = option_def(module, args_s[1]) {
        let html = render_option(account, module.id, opt.id, false)
            .unwrap_or_else(|| render_root(account));
        let fallback = hetor_core::util::html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    let html = no_option_text(account, module, args_s[1]);
    account.answer_html(ctx, html, false).await
}

fn build_pending_result(account: &AccountRuntime, payload: &Value, text: &str) -> (String, String) {
    let mod_id = payload.get("mod").and_then(|v| v.as_str()).unwrap_or("");
    let opt_id = payload.get("opt").and_then(|v| v.as_str()).unwrap_or("");
    let mode = payload.get("mode").and_then(|v| v.as_str()).unwrap_or("set");
    let lang = account.lang();
    let trimmed = text.trim();
    let cancelled = trimmed.eq_ignore_ascii_case("отмена") || trimmed.eq_ignore_ascii_case("cancel");
    if cancelled {
        let html = format!("<b>{}</b>", escape_html("Действие отменено"));
        return (html.clone(), html);
    }
    if let (Some(module), Some(opt)) = (
        module_def(mod_id),
        module_def(mod_id).and_then(|m| option_def(m, opt_id)),
    ) {
        let result: Result<Val, String> = match mode {
            "add" => {
                let mut items = match get_val(account, module, opt) {
                    Val::List(items) => items,
                    _ => Vec::new(),
                };
                for item in parse_series(trimmed) {
                    if !items.iter().any(|existing| existing == &item) {
                        items.push(item);
                    }
                }
                set_series(account, module, opt, &items)
            }
            "remove" => {
                let current = match get_val(account, module, opt) {
                    Val::List(items) => items,
                    _ => Vec::new(),
                };
                let wanted = parse_series(trimmed);
                let remaining: Vec<String> = current
                    .iter()
                    .filter(|existing| !wanted.iter().any(|item| item == *existing))
                    .cloned()
                    .collect();
                if remaining.len() == current.len() {
                    let msg = t(lang, "hk.heroku_config.remove_not_found")
                        .replace("{}", &escape_html(&wanted.join(", ")));
                    Err(msg)
                } else {
                    set_series(account, module, opt, &remaining)
                }
            }
            _ => set_val(account, module, opt, trimmed),
        };
        return match result {
            Ok(_) => (render_saved(account, module, opt, false, false), String::new()),
            Err(error) => {
                let html = render_validation_error(account, module.id, opt.id, &error);
                (html.clone(), html)
            }
        };
    }
    let html = format!("<b>{}</b>", escape_html("Модуль или параметр не найден"));
    (html.clone(), html)
}

/// Consumes a pending value input from `.cfg` (value is sent as the next plain message).
pub async fn consume_pending_input(
    account: &AccountRuntime,
    chat_id: i64,
    peer: hetor_tl::PeerRef,
    message_id: i32,
    text: &str,
) -> bool {
    let Some(payload) = account.take_pending_input(chat_id) else {
        return false;
    };
    let panel_inline = payload
        .get("inline_message_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let panel_chat = payload.get("chat_id").and_then(|v| v.as_i64());
    let panel_message = payload.get("message_id").and_then(|v| v.as_i64());
    let (panel_html, fallback_html) = if payload.get("ext").and_then(Value::as_bool).unwrap_or(false) {
        build_ext_pending_result(account, &payload, text).await
    } else {
        build_pending_result(account, &payload, text)
    };

    let mut edited_panel = false;
    if let Some(api) = account.bot_api() {
        let sanitized = account.sanitize_html(panel_html.clone());
        if crate::builtin::help::edit_panel(
            api.as_ref(),
            panel_inline.as_deref(),
            panel_chat,
            panel_message,
            &sanitized,
        )
        .await
        .is_ok()
        {
            edited_panel = true;
        }
    }
    if edited_panel {
        // Heroku's inline input deletes/reuses the input message; emulate by removing our value.
        let _ = account.tg.delete_message(peer, message_id).await;
    } else {
        let sanitized = account.sanitize_html(fallback_html);
        if account.tg.edit_html(peer, message_id, sanitized.clone()).await.is_err() {
            let plain = account.sanitize_text("<b>Сохранено</b>".to_string());
            let _ = account.tg.edit_html(peer, message_id, plain).await;
        }
    }
    true
}

/// Same as `consume_pending_input`, but for input sent in the private chat with the bot.
pub async fn consume_pending_input_bot(
    account: &AccountRuntime,
    api: &std::sync::Arc<crate::botapi::BotApi>,
    chat_id: i64,
    payload: &Value,
    text: &str,
) -> bool {
    let panel_inline = payload
        .get("inline_message_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let panel_message = payload.get("message_id").and_then(|v| v.as_i64());
    let (panel_html, _) = if payload.get("ext").and_then(Value::as_bool).unwrap_or(false) {
        build_ext_pending_result(account, payload, text).await
    } else {
        build_pending_result(account, payload, text)
    };
    let sanitized = account.sanitize_html(panel_html);
    if let Some(message_id) = panel_message {
        let _ = crate::builtin::help::edit_panel(
            api.as_ref(),
            panel_inline.as_deref(),
            Some(chat_id),
            Some(message_id),
            &sanitized,
        )
        .await;
    } else {
        let _ = api.send_message(chat_id, &sanitized, None).await;
    }
    true
}

// ---------------------------------------------------------------------------
// External (Python) module configurator
// ---------------------------------------------------------------------------

const EXT_CALLBACK_PREFIX: &str = "cfgcb.";

fn save_ext_callback(account: &AccountRuntime, payload: &Value) -> String {
    let token = hetor_core::util::random_token(10);
    if let Ok(mut store) = account.store.lock() {
        let existing = store.keys_with_prefix(EXT_CALLBACK_PREFIX);
        if existing.len() > 400 {
            for key in existing {
                store.remove(&key);
            }
        }
        let _ = store.set(&format!("{EXT_CALLBACK_PREFIX}{token}"), payload);
        let _ = store.save();
    }
    token
}

fn ext_callback_payload(account: &AccountRuntime, token: &str) -> Option<Value> {
    let store = account.store.lock().ok()?;
    store.get::<Value>(&format!("{EXT_CALLBACK_PREFIX}{token}"))
}

fn ext_button_pair(account: &AccountRuntime, label: &str, payload: Value) -> (String, String) {
    let token = save_ext_callback(account, &payload);
    (label.to_string(), format!("g:x:{token}"))
}

fn ext_button(account: &AccountRuntime, label: &str, payload: Value) -> String {
    let (label, data) = ext_button_pair(account, label, payload);
    button(&label, &data)
}

fn ext_nav(account: &AccountRuntime, lang: Lang, back: Value) -> String {
    let (back_label, back_data) = ext_button_pair(account, &hk(lang, "back_btn"), back);
    rich_button_row(&[
        (back_label, back_data),
        (hk(lang, "close_btn"), "g:close".to_string()),
    ])
}

#[derive(Clone, Debug)]
struct ExtOption {
    key: String,
    kind: String,
    hidden: bool,
    default: Value,
    value: Value,
    doc: String,
    validator_doc: String,
    choices: Vec<Value>,
}

fn ext_option_from_value(raw: &Value) -> Option<ExtOption> {
    let key = raw.get("key").and_then(Value::as_str)?.to_string();
    let default = raw.get("default").cloned().unwrap_or(Value::Null);
    let value = raw.get("value").cloned().unwrap_or_else(|| default.clone());
    Some(ExtOption {
        key,
        kind: raw
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("String")
            .to_string(),
        hidden: raw.get("hidden").and_then(Value::as_bool).unwrap_or(false),
        default,
        value,
        doc: raw.get("doc").and_then(Value::as_str).unwrap_or("").to_string(),
        validator_doc: raw
            .get("validator_doc")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        choices: raw
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    })
}

fn value_text(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => (if *flag { "True" } else { "False" }).to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn value_preview_ext(value: &Value, hidden: bool, reveal: bool) -> String {
    if hidden && !reveal {
        return match value {
            Value::String(text) => format!(
                "<b><code>{}</code></b>",
                "*".repeat(text.chars().count().max(1))
            ),
            _ => "<b><code>*****</code></b>".to_string(),
        };
    }
    match value {
        Value::Null => "<b><code>None</code></b>".to_string(),
        Value::Bool(flag) => format!(
            "<b><code>{}</code></b>",
            if *flag { "True" } else { "False" }
        ),
        Value::Number(number) => format!("<b><code>{number}</code></b>"),
        Value::String(text) => format!("<b><code>{}</code></b>", escape_html(text.trim())),
        Value::Array(items) => {
            if items.is_empty() {
                return "<b><code>[]</code></b>".to_string();
            }
            let lines = items
                .iter()
                .map(|item| format!("    <b><code>{}</code></b>", escape_html(&value_text(item))))
                .collect::<Vec<_>>()
                .join("\n");
            format!("<b><code>[</code></b>\n{lines}\n<b><code>]</code></b>")
        }
        Value::Object(_) => format!("<b><code>{}</code></b>", escape_html(&value.to_string())),
    }
}

fn find_ext_module(account: &AccountRuntime, query: &str) -> Option<heroku_mods::HModule> {
    let clean = query.trim();
    if clean.is_empty() {
        return None;
    }
    heroku_mods::scan(account).into_iter().find(|module| {
        module.stem.eq_ignore_ascii_case(clean)
            || module.name.eq_ignore_ascii_case(clean)
            || module.class_name.eq_ignore_ascii_case(clean)
    })
}

async fn ext_options(
    account: &AccountRuntime,
    stem: &str,
) -> Result<(heroku_mods::HModule, Vec<ExtOption>), String> {
    let module = heroku_mods::scan(account)
        .into_iter()
        .find(|module| module.stem.eq_ignore_ascii_case(stem))
        .ok_or_else(|| "модуль не найден".to_string())?;
    let raw = heroku_mods::module_config_info(account, &module).await?;
    let options = raw.iter().filter_map(ext_option_from_value).collect();
    Ok((module, options))
}

fn ext_find_option<'a>(options: &'a [ExtOption], key: &str) -> Option<&'a ExtOption> {
    let key = key.trim();
    options
        .iter()
        .find(|opt| opt.key == key)
        .or_else(|| options.iter().find(|opt| opt.key.eq_ignore_ascii_case(key)))
}

fn parse_list_input(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return parse_series(trimmed);
    }
    trimmed
        .split(',')
        .map(|part| part.trim().trim_matches(|c| c == '\'' || c == '"').trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn no_option_text_ext(
    account: &AccountRuntime,
    module_name: &str,
    option: &str,
    options: &[ExtOption],
) -> String {
    let lang = account.lang();
    let names = options
        .iter()
        .map(|opt| format!("<code>{}</code>", escape_html(&opt.key)))
        .collect::<Vec<_>>()
        .join(", ");
    let module_html = escape_html(module_name);
    let option_html = escape_html(option);
    apply_template(
        &hk(lang, "no_option"),
        &[("mod", &module_html), ("opt", &option_html), ("options", &names)],
    )
}

async fn render_ext_module_panel(account: &AccountRuntime, stem: &str) -> Option<String> {
    let lang = account.lang();
    let (module, options) = match ext_options(account, stem).await {
        Ok(result) => result,
        Err(err) => {
            tracing::warn!("cfg: cannot read config of {stem}: {err}");
            let mut html = fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(&err)]);
            html.push('\n');
            html.push_str(&ext_nav(account, lang, json!({"a": "external"})));
            return Some(html);
        }
    };
    let mut lines = Vec::new();
    for opt in &options {
        lines.push(format!(
            " <b><code>{}</code></b>: {}",
            escape_html(&opt.key),
            value_preview_ext(&opt.value, opt.hidden, false)
        ));
    }
    let body = if lines.is_empty() {
        hk(lang, "no_options")
    } else {
        lines.join("\n")
    };
    let mut html = fill_placeholders(
        &hk(lang, "configuring_mod"),
        &[&escape_html(&module.name), &body],
    );
    html.push('\n');
    for chunk in options.chunks(2) {
        let pairs: Vec<(String, String)> = chunk
            .iter()
            .map(|opt| {
                ext_button_pair(
                    account,
                    &opt.key,
                    json!({"a": "opt", "stem": module.stem.as_str(), "key": opt.key.as_str()}),
                )
            })
            .collect();
        html.push_str(&rich_button_row(&pairs));
        html.push('\n');
    }
    html.push_str(&ext_nav(account, lang, json!({"a": "external"})));
    Some(html.trim_end().to_string())
}

fn render_ext_option_html(
    account: &AccountRuntime,
    module: &heroku_mods::HModule,
    opt: &ExtOption,
    reveal: bool,
) -> String {
    let lang = account.lang();
    let stem = module.stem.as_str();
    let typehint = if opt.validator_doc.trim().is_empty() {
        String::new()
    } else {
        hk(lang, "typehint").replace("{}", &escape_html(opt.validator_doc.trim()))
    };
    let default_html = value_preview_ext(&opt.default, false, true);
    let current_html = value_preview_ext(&opt.value, opt.hidden, reveal);
    let mut html = fill_placeholders(
        &hk(lang, "configuring_option"),
        &[
            &escape_html(&opt.key),
            &escape_html(&module.name),
            &escape_html(opt.doc.trim()),
            &default_html,
            &current_html,
            &typehint,
        ],
    );
    html.push('\n');
    if opt.hidden {
        let label = hk(lang, if reveal { "hide_value" } else { "show_hidden" });
        html.push_str(&ext_button(
            account,
            &label,
            json!({"a": "opt", "stem": stem, "key": opt.key.as_str(), "reveal": !reveal}),
        ));
        html.push('\n');
    }
    let changed = opt.value != opt.default;
    let mut rows: Vec<String> = Vec::new();
    match opt.kind.as_str() {
        "Boolean" => {
            let flag = opt.value.as_bool().unwrap_or(false);
            let label = if flag {
                if lang == Lang::En {
                    " Turn off".to_string()
                } else {
                    " Выключить".to_string()
                }
            } else if lang == Lang::En {
                " Turn on".to_string()
            } else {
                " Включить".to_string()
            };
            rows.push(ext_button(
                account,
                &label,
                json!({"a": "set", "stem": stem, "key": opt.key.as_str(), "value": !flag}),
            ));
            if changed {
                rows.push(ext_button(
                    account,
                    &hk(lang, "set_default_btn"),
                    json!({"a": "reset", "stem": stem, "key": opt.key.as_str()}),
                ));
            }
        }
        "Choice" => {
            rows.push(ext_button(
                account,
                &hk(lang, "enter_value_btn"),
                json!({"a": "input", "stem": stem, "key": opt.key.as_str()}),
            ));
            let current_text = value_text(&opt.value);
            let max_rows = if changed { 6 } else { 7 };
            for chunk in opt.choices.chunks(2).take(max_rows) {
                let pairs: Vec<(String, String)> = chunk
                    .iter()
                    .map(|value| {
                        let text = value_text(value);
                        let icon = if current_text.eq_ignore_ascii_case(&text) {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        let shown = if text.chars().count() < 20 {
                            text.clone()
                        } else {
                            format!("{}…", text.chars().take(20).collect::<String>())
                        };
                        ext_button_pair(
                            account,
                            &format!("{icon} {shown}"),
                            json!({
                                "a": "set",
                                "stem": stem,
                                "key": opt.key.as_str(),
                                "value": value,
                            }),
                        )
                    })
                    .collect();
                rows.push(rich_button_row(&pairs));
            }
            if changed {
                rows.push(ext_button(
                    account,
                    &hk(lang, "set_default_btn"),
                    json!({"a": "reset", "stem": stem, "key": opt.key.as_str()}),
                ));
            }
        }
        "MultiChoice" => {
            rows.push(ext_button(
                account,
                &hk(lang, "enter_value_btn"),
                json!({"a": "input", "stem": stem, "key": opt.key.as_str()}),
            ));
            let current = opt.value.as_array().cloned().unwrap_or_default();
            let max_rows = if changed { 6 } else { 7 };
            for chunk in opt.choices.chunks(2).take(max_rows) {
                let pairs: Vec<(String, String)> = chunk
                    .iter()
                    .map(|value| {
                        let text = value_text(value);
                        let selected = current
                            .iter()
                            .any(|item| item == value || value_text(item) == text);
                        let mut next = current.clone();
                        if selected {
                            next.retain(|item| item != value && value_text(item) != text);
                        } else {
                            next.push(value.clone());
                        }
                        let icon = if selected { "[x]" } else { "[ ]" };
                        let shown = if text.chars().count() < 20 {
                            text.clone()
                        } else {
                            format!("{}…", text.chars().take(20).collect::<String>())
                        };
                        ext_button_pair(
                            account,
                            &format!("{icon} {shown}"),
                            json!({
                                "a": "set",
                                "stem": stem,
                                "key": opt.key.as_str(),
                                "value": Value::Array(next),
                            }),
                        )
                    })
                    .collect();
                rows.push(rich_button_row(&pairs));
            }
            if changed {
                rows.push(ext_button(
                    account,
                    &hk(lang, "set_default_btn"),
                    json!({"a": "reset", "stem": stem, "key": opt.key.as_str()}),
                ));
            }
        }
        "Series" => {
            rows.push(ext_button(
                account,
                &hk(lang, "enter_value_btn"),
                json!({"a": "input", "stem": stem, "key": opt.key.as_str()}),
            ));
            let empty = matches!(&opt.value, Value::Array(items) if items.is_empty());
            let mut row: Vec<(String, String)> = Vec::new();
            if !empty {
                row.push(ext_button_pair(
                    account,
                    &hk(lang, "remove_item_btn"),
                    json!({"a": "input", "stem": stem, "key": opt.key.as_str(), "mode": "remove"}),
                ));
            }
            row.push(ext_button_pair(
                account,
                &hk(lang, "add_item_btn"),
                json!({"a": "input", "stem": stem, "key": opt.key.as_str(), "mode": "add"}),
            ));
            rows.push(rich_button_row(&row));
            if changed {
                rows.push(ext_button(
                    account,
                    &hk(lang, "set_default_btn"),
                    json!({"a": "reset", "stem": stem, "key": opt.key.as_str()}),
                ));
            }
        }
        _ => {
            rows.push(ext_button(
                account,
                &hk(lang, "enter_value_btn"),
                json!({"a": "input", "stem": stem, "key": opt.key.as_str()}),
            ));
            rows.push(ext_button(
                account,
                &hk(lang, "set_default_btn"),
                json!({"a": "reset", "stem": stem, "key": opt.key.as_str()}),
            ));
        }
    }
    for row in rows {
        html.push_str(&row);
        html.push('\n');
    }
    html.push_str(&ext_nav(account, lang, json!({"a": "mod", "stem": stem})));
    html.trim_end().to_string()
}

async fn build_ext_option_panel(
    account: &AccountRuntime,
    stem: &str,
    key: &str,
    reveal: bool,
) -> Option<String> {
    let (module, options) = ext_options(account, stem).await.ok()?;
    let opt = ext_find_option(&options, key)?;
    Some(render_ext_option_html(account, &module, opt, reveal))
}

fn render_ext_saved(
    account: &AccountRuntime,
    module_name: &str,
    stem: &str,
    key: &str,
    value: &Value,
    reset: bool,
    hidden: bool,
) -> String {
    let lang = account.lang();
    let template = hk(lang, if reset { "option_reset" } else { "option_saved" });
    let mut html = fill_placeholders(
        &template,
        &[
            &escape_html(key),
            &escape_html(module_name),
            &value_preview_ext(value, hidden, false),
        ],
    );
    html.push('\n');
    html.push_str(&ext_nav(account, lang, json!({"a": "mod", "stem": stem})));
    html
}

fn render_ext_error(account: &AccountRuntime, stem: &str, key: &str, error: &str) -> String {
    let lang = account.lang();
    let mut html = fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(error)]);
    html.push('\n');
    html.push_str(&ext_button(
        account,
        &hk(lang, "try_again"),
        json!({"a": "opt", "stem": stem, "key": key}),
    ));
    html
}

async fn apply_ext_set(
    account: &AccountRuntime,
    stem: &str,
    key: &str,
    value: Value,
    reveal: bool,
) -> String {
    let (module, options) = match ext_options(account, stem).await {
        Ok(result) => result,
        Err(err) => return render_ext_error(account, stem, key, &err),
    };
    let Some(opt) = ext_find_option(&options, key) else {
        return render_ext_error(account, stem, key, "параметр не найден");
    };
    let outcome = heroku_mods::module_config_set(account, &module, &opt.key, &value).await;
    if let Some(error) = outcome.error {
        return render_ext_error(account, &module.stem, &opt.key, &error);
    }
    render_ext_saved(
        account,
        &module.name,
        &module.stem,
        &opt.key,
        &outcome.value,
        false,
        opt.hidden && !reveal,
    )
}

async fn apply_ext_reset(account: &AccountRuntime, stem: &str, key: &str) -> String {
    let (module, options) = match ext_options(account, stem).await {
        Ok(result) => result,
        Err(err) => return render_ext_error(account, stem, key, &err),
    };
    let Some(opt) = ext_find_option(&options, key) else {
        return render_ext_error(account, stem, key, "параметр не найден");
    };
    let outcome = heroku_mods::module_config_set(account, &module, &opt.key, &opt.default).await;
    if let Some(error) = outcome.error {
        return render_ext_error(account, &module.stem, &opt.key, &error);
    }
    render_ext_saved(
        account,
        &module.name,
        &module.stem,
        &opt.key,
        &outcome.value,
        true,
        opt.hidden,
    )
}

async fn handle_ext_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    cb_id: &str,
    token: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let lang = account.lang();
    let Some(payload) = ext_callback_payload(account, token) else {
        api.answer_callback(cb_id, "Кнопка устарела", true).await;
        return Ok(());
    };
    let action = payload.get("a").and_then(Value::as_str).unwrap_or("");
    let stem = payload
        .get("stem")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let key = payload
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let html = match action {
        "external" => Some(render_external(account)),
        "home" => Some(render_root(account)),
        "mod" => render_ext_module_panel(account, &stem).await,
        "opt" => {
            let reveal = payload.get("reveal").and_then(Value::as_bool).unwrap_or(false);
            build_ext_option_panel(account, &stem, &key, reveal).await
        }
        "set" => {
            let value = payload.get("value").cloned().unwrap_or(Value::Null);
            let reveal = payload.get("reveal").and_then(Value::as_bool).unwrap_or(false);
            Some(apply_ext_set(account, &stem, &key, value, reveal).await)
        }
        "reset" => Some(apply_ext_reset(account, &stem, &key).await),
        "input" => {
            let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("set");
            let target_chat = chat_id.unwrap_or(account.id);
            account.set_pending_input(
                target_chat,
                json!({
                    "ext": true,
                    "stem": stem,
                    "key": key,
                    "mode": mode,
                    "inline_message_id": inline_message_id,
                    "chat_id": chat_id,
                    "message_id": message_id,
                }),
            );
            let instruction = match mode {
                "add" => hk(lang, "add_item_desc"),
                "remove" => hk(lang, "remove_item_desc"),
                _ => hk(lang, "enter_value_desc"),
            };
            let option_html = build_ext_option_panel(account, &stem, &key, false)
                .await
                .unwrap_or_else(|| render_external(account));
            let mut html = option_html;
            html.push_str(&format!(
                "\n<blockquote>{}</blockquote>",
                escape_html(&instruction)
            ));
            Some(html)
        }
        _ => None,
    };
    let Some(html) = html else {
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

async fn build_ext_pending_result(
    account: &AccountRuntime,
    payload: &Value,
    text: &str,
) -> (String, String) {
    let lang = account.lang();
    let stem = payload.get("stem").and_then(Value::as_str).unwrap_or("");
    let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("set");
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("отмена") || trimmed.eq_ignore_ascii_case("cancel") {
        let html = format!(
            "<b>{}</b>",
            escape_html(if lang == Lang::En {
                "Action cancelled"
            } else {
                "Действие отменено"
            })
        );
        return (html.clone(), html);
    }
    let (module, options) = match ext_options(account, stem).await {
        Ok(result) => result,
        Err(err) => {
            let html = fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(&err)]);
            return (html.clone(), html);
        }
    };
    let Some(opt) = ext_find_option(&options, key) else {
        let html = no_option_text_ext(account, &module.name, key, &options);
        return (html.clone(), html);
    };
    let value: Value = match mode {
        "add" => {
            let mut items = opt.value.as_array().cloned().unwrap_or_default();
            for item in parse_list_input(trimmed) {
                let candidate = Value::String(item);
                if !items
                    .iter()
                    .any(|existing| value_text(existing) == value_text(&candidate))
                {
                    items.push(candidate);
                }
            }
            Value::Array(items)
        }
        "remove" => {
            let current = opt.value.as_array().cloned().unwrap_or_default();
            let wanted = parse_list_input(trimmed);
            let remaining: Vec<Value> = current
                .iter()
                .filter(|existing| !wanted.iter().any(|item| value_text(existing) == *item))
                .cloned()
                .collect();
            if remaining.len() == current.len() {
                let msg = t(lang, "hk.heroku_config.remove_not_found")
                    .replace("{}", &escape_html(&wanted.join(", ")));
                let error = msg
                    .trim_start_matches("<b>")
                    .trim_end_matches("</b>")
                    .to_string();
                let mut html =
                    fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(&error)]);
                html.push('\n');
                html.push_str(&ext_button(
                    account,
                    &hk(lang, "back_btn"),
                    json!({"a": "opt", "stem": module.stem.as_str(), "key": opt.key.as_str()}),
                ));
                return (html.clone(), html);
            }
            Value::Array(remaining)
        }
        _ => {
            if opt.kind == "MultiChoice" {
                Value::Array(
                    parse_list_input(trimmed)
                        .into_iter()
                        .map(Value::String)
                        .collect(),
                )
            } else {
                Value::String(trimmed.to_string())
            }
        }
    };
    let outcome = heroku_mods::module_config_set(account, &module, &opt.key, &value).await;
    if let Some(error) = outcome.error {
        let html = render_ext_error(account, &module.stem, &opt.key, &error);
        return (html.clone(), html);
    }
    let saved = render_ext_saved(
        account,
        &module.name,
        &module.stem,
        &opt.key,
        &outcome.value,
        false,
        opt.hidden,
    );
    let fallback = html_to_plain(&account.sanitize_html(saved.clone()));
    (saved, fallback)
}

fn parse_ext_update_first(
    raw: &str,
    options: &[ExtOption],
    reply_text: Option<&str>,
) -> Option<(String, String)> {
    let split: Vec<&str> = raw.splitn(3, char::is_whitespace).collect();
    if split.len() >= 3 {
        let opt = ext_find_option(options, split[1])?;
        return Some((opt.key.clone(), split[2].trim().to_string()));
    }
    if split.len() == 2 {
        let opt = ext_find_option(options, split[1])?;
        let reply = reply_text?;
        return Some((opt.key.clone(), reply.to_string()));
    }
    None
}

fn parse_ext_update_follow(part: &str, options: &[ExtOption]) -> Option<(String, String)> {
    let split: Vec<&str> = part.splitn(2, char::is_whitespace).collect();
    if split.len() == 2 {
        let opt = ext_find_option(options, split[0])?;
        return Some((opt.key.clone(), split[1].trim().to_string()));
    }
    None
}

async fn run_ext_command(ctx: &CommandContext, raw: &str, args_s: &[&str]) -> anyhow::Result<()> {
    let account = &ctx.account;
    let lang = ctx.lang;
    let Some(found) = find_ext_module(account, args_s[0]) else {
        let html = render_root(account);
        let fallback = html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    };
    let (module, options) = match ext_options(account, &found.stem).await {
        Ok(result) => result,
        Err(err) => {
            let mut html = fill_placeholders(&hk(lang, "validation_error"), &[&escape_html(&err)]);
            html.push('\n');
            html.push_str(&nav_html(lang, Some("g:home")));
            let fallback = html_to_plain(&account.sanitize_html(html.clone()));
            return send_menu(account, ctx, html, fallback).await;
        }
    };
    let parts: Vec<&str> = raw
        .split("&&")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let reply_text = reply_text_for(ctx).await;
    if let Some(first_update) = parse_ext_update_first(&parts[0], &options, reply_text.as_deref()) {
        let updates = std::iter::once(first_update).chain(
            parts[1..]
                .iter()
                .filter_map(|part| parse_ext_update_follow(part, &options)),
        );
        let mut lines: Vec<String> = Vec::new();
        let mut last_key: Option<String> = None;
        for (key, value) in updates {
            let Some(opt) = ext_find_option(&options, &key) else {
                let mut html = lines.join("\n");
                if !html.is_empty() {
                    html.push_str("\n\n");
                }
                html.push_str(&no_option_text_ext(account, &module.name, &key, &options));
                let fallback = html_to_plain(&account.sanitize_html(html.clone()));
                return send_menu(account, ctx, html, fallback).await;
            };
            let reset_requested = matches!(
                value.trim().to_lowercase().as_str(),
                "reset" | "сброс" | "default" | "по умолчанию"
            );
            let payload_value = if reset_requested {
                opt.default.clone()
            } else if opt.kind == "MultiChoice" {
                Value::Array(
                    parse_list_input(&value)
                        .into_iter()
                        .map(Value::String)
                        .collect(),
                )
            } else {
                Value::String(value.clone())
            };
            let outcome =
                heroku_mods::module_config_set(account, &module, &opt.key, &payload_value).await;
            if let Some(error) = outcome.error {
                let mut html = lines.join("\n");
                if !html.is_empty() {
                    html.push_str("\n\n");
                }
                html.push_str(&fill_placeholders(
                    &hk(lang, "validation_error"),
                    &[&escape_html(&error)],
                ));
                html.push('\n');
                html.push_str(&ext_button(
                    account,
                    &hk(lang, "back_btn"),
                    json!({"a": "opt", "stem": module.stem.as_str(), "key": opt.key.as_str()}),
                ));
                let fallback = html_to_plain(&account.sanitize_html(html.clone()));
                return send_menu(account, ctx, html, fallback).await;
            }
            let saved = fill_placeholders(
                &hk(
                    lang,
                    if reset_requested {
                        "option_reset"
                    } else {
                        "option_saved"
                    },
                ),
                &[
                    &escape_html(&opt.key),
                    &escape_html(&module.name),
                    &value_preview_ext(&outcome.value, opt.hidden, false),
                ],
            );
            lines.push(saved);
            last_key = Some(opt.key.clone());
        }
        let mut html = lines.join("\n");
        if last_key.is_some() {
            html.push('\n');
            html.push_str(&ext_nav(
                account,
                lang,
                json!({"a": "mod", "stem": module.stem.as_str()}),
            ));
        }
        let fallback = html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    if args_s.len() == 1 {
        let html = render_ext_module_panel(account, &module.stem)
            .await
            .unwrap_or_else(|| render_external(account));
        let fallback = html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    if let Some(opt) = ext_find_option(&options, args_s[1]) {
        let html = render_ext_option_html(account, &module, opt, false);
        let fallback = html_to_plain(&account.sanitize_html(html.clone()));
        return send_menu(account, ctx, html, fallback).await;
    }
    let html = no_option_text_ext(account, &module.name, args_s[1], &options);
    account.answer_html(ctx, html, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_option(key: &str) -> ExtOption {
        ExtOption {
            key: key.to_string(),
            kind: "Series".to_string(),
            hidden: false,
            default: json!([]),
            value: json!([]),
            doc: String::new(),
            validator_doc: String::new(),
            choices: Vec::new(),
        }
    }

    #[test]
    fn parses_ext_option_metadata() {
        let raw = json!({
            "key": "nicks",
            "kind": "Series",
            "hidden": false,
            "default": [],
            "value": ["1"],
            "doc": "Список",
            "validator_doc": "List of values"
        });
        let opt = ext_option_from_value(&raw).unwrap();
        assert_eq!(opt.key, "nicks");
        assert_eq!(opt.kind, "Series");
        assert_eq!(opt.value, json!(["1"]));
        assert!(opt.choices.is_empty());
    }

    #[test]
    fn parses_ext_update_commands() {
        let options = vec![sample_option("nicks")];
        let first = parse_ext_update_first("Nick nicks a, b", &options, None).unwrap();
        assert_eq!(first, ("nicks".to_string(), "a, b".to_string()));
        let follow = parse_ext_update_follow("nicks x", &options).unwrap();
        assert_eq!(follow, ("nicks".to_string(), "x".to_string()));
        assert!(parse_ext_update_first("Nick nicks", &options, None).is_none());
        assert_eq!(
            parse_ext_update_first("Nick nicks", &options, Some("reply"))
                .unwrap()
                .1,
            "reply"
        );
    }

    #[test]
    fn list_input_splits_csv_and_lists() {
        assert_eq!(parse_list_input("a, b ,c"), vec!["a", "b", "c"]);
        assert_eq!(parse_list_input("['x', 'y']"), vec!["x", "y"]);
    }
}
