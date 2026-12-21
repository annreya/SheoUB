//! Port of Heroku `heroku_config.py`: interactive button configurator (`.cfg` / `.config`).

use std::sync::Arc;

use serde_json::{Value, json};
use hetor_core::util::{escape_html, fill_placeholders};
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

static DEFAULT_PING_MESSAGE: &str = " <b>𝙿𝚒𝚗𝚐: </b><code>{ping}</code><b> 𝚖𝚜 </b>\n<b> 𝚄𝚙𝚝𝚒𝚖𝚎: </b><code>{uptime}</code>";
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
        id: "settings",
        name: ("Settings", "Settings"),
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

fn store_key(module: &Mod, opt: &Opt) -> String {
    format!("{}.{}", module.id, opt.id)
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
                .map(|module| (module.name.clone(), format!("g:extmod:{}", module.stem)))
                .collect();
            html.push_str(&rich_button_row(&buttons));
            html.push('\n');
        }
    }
    html.push_str(&nav_html(lang, Some("g:home")));
    html
}

fn render_external_module(account: &AccountRuntime, stem: &str) -> Option<String> {
    let lang = account.lang();
    let modules = heroku_mods::scan(account);
    let module = modules.iter().find(|module| module.stem.eq_ignore_ascii_case(stem))?;
    let body = if module.description.trim().is_empty() {
        hk(lang, "no_options")
    } else {
        format!("<i> {}</i>", escape_html(module.description.trim()))
    };
    let mut html = fill_placeholders(
        &hk(lang, "configuring_mod"),
        &[&escape_html(&module.name), &body],
    );
    html.push('\n');
    html.push_str(&nav_html(lang, Some("g:ext")));
    Some(html)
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
        "extmod" => render_external_module(account, parts.get(2).copied().unwrap_or("")),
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
        let title = lines.next().unwrap_or("hetor").to_string();
        let description = lines.next().unwrap_or("hetor").to_string();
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
    fill_placeholders(
        &hk(lang, "no_option"),
        &[&escape_html(module_name(lang, module)), &escape_html(option), &options],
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
    let (panel_html, fallback_html) = build_pending_result(account, &payload, text);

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
    text: &str,
) -> bool {
    let Some(payload) = account.take_pending_input(chat_id) else {
        return false;
    };
    let panel_inline = payload
        .get("inline_message_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let panel_message = payload.get("message_id").and_then(|v| v.as_i64());
    let (panel_html, _) = build_pending_result(account, &payload, text);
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
