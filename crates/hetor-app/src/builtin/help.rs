//! Help: textual reference plus an interactive Rich Message article with module buttons.
//!
//! The panel is a Bot API Rich Message (`sendRichMessage`): an article with headings,
//! paragraphs, `<details>` blocks and `<tg-button-row>` rich buttons. Callback queries
//! (URL-safe base64 `data`) are handled by [`handle_callback`], which edits the article
//! in place. Module card actions: send file (Heroku modules), hide/show in help,
//! enable/disable and unload (Heroku modules).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use hetor_core::util::truncate;
use hetor_core::{Permission, t, tf};
use hetor_tl::PeerRef;
use hetor_ui::{Block, Button, Page};

use crate::botapi::{BotApi, esc, rich_article_result, rich_button_row};
use crate::heroku_mods::{self, HModule};
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

pub struct HelpModule;

#[async_trait]
impl Module for HelpModule {
    fn name(&self) -> &'static str {
        "help"
    }

    fn description_key(&self) -> &'static str {
        "hk.help._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("help", "hk.help._cmd_doc_help")
                .aliases(&["h", "commands"])
                .permission(Permission::Everyone)
                .usage("<команда|модуль>"),
            CommandDef::new("helphide", "hk.help._cmd_doc_helphide")
                .permission(Permission::Owner)
                .usage("<модуль…>"),
            CommandDef::new("support", "cmd.support.desc").permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "helphide" => self.helphide(ctx).await,
            "support" => self.support(ctx).await,
            _ => self.help(ctx).await,
        }
    }
}

#[derive(Clone)]
struct ModEntry {
    key: String,
    hidden_key: String,
    name: String,
    description: String,
    icon: String,
    heroku: Option<HModule>,
    commands: Vec<(String, String)>,
    hidden: bool,
    disabled: bool,
}

impl ModEntry {
    fn is_heroku(&self) -> bool {
        self.heroku.is_some()
    }
}

/// Builds the list of all modules: built-in registry modules and Heroku (Python) modules.
fn collect_modules(account: &AccountRuntime) -> Vec<ModEntry> {
    let lang = account.lang();
    let theme = account.theme();
    let prefix = account.prefix();
    let hidden = account.hidden_modules();
    let mut out = Vec::new();
    for module in account.registry.modules() {
        let commands = account
            .registry
            .commands_of(module.name())
            .into_iter()
            .map(|command| {
                (
                    format!("{prefix}{}", command.def.name),
                    t(lang, command.def.description_key),
                )
            })
            .collect();
        out.push(ModEntry {
            key: format!("n:{}", module.name()),
            hidden_key: module.name().to_string(),
            name: if module.name() == "heroku_settings" {
                "extra_settings".to_string()
            } else {
                module.name().to_string()
            },
            description: t(lang, module.description_key()),
            icon: theme.icons.module.clone(),
            heroku: None,
            commands,
            hidden: hidden.iter().any(|item| item == module.name()),
            disabled: account.is_module_disabled(module.name()),
        });
    }
    for module in heroku_mods::scan(account) {
        let hidden_key = format!("py:{}", module.stem.to_lowercase());
        let commands = module
            .commands
            .iter()
            .map(|command| {
                (
                    format!("{prefix}{}", command.name),
                    command.description.clone(),
                )
            })
            .collect();
        out.push(ModEntry {
            key: format!("py:{}", module.stem),
            hidden: hidden.iter().any(|item| item == &hidden_key),
            hidden_key,
            name: module.name.clone(),
            description: module.description.clone(),
            icon: "".to_string(),
            disabled: module.disabled,
            commands,
            heroku: Some(module),
        });
    }
    out
}



fn entry_by_key(account: &AccountRuntime, key: &str) -> Option<ModEntry> {
    collect_modules(account).into_iter().find(|entry| entry.key == key)
}

/// Returns a string from the Heroku language pack (`hk.<section>.<key>`).
fn hk(lang: hetor_core::Lang, section: &str, key: &str) -> String {
    t(lang, &format!("hk.{section}.{key}"))
}

/// Replaces Heroku-style positional `{}` placeholders one by one.
fn fill(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    for arg in args {
        if let Some(index) = rest.find("{}") {
            out.push_str(&rest[..index]);
            out.push_str(arg);
            rest = &rest[index + 2..];
        } else {
            break;
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct HelpFilter {
    force: bool,
    only_core: bool,
    only_loaded: bool,
}

impl HelpFilter {
    fn code(&self) -> String {
        let mut code = String::new();
        if self.force || self.only_core || self.only_loaded {
            code.push('f');
        }
        if self.only_core {
            code.push('c');
        }
        if self.only_loaded {
            code.push('l');
        }
        code
    }

    fn parse(code: &str) -> Self {
        let mut filter = HelpFilter {
            force: code.contains('f') || code.contains('c') || code.contains('l'),
            only_core: code.contains('c'),
            only_loaded: code.contains('l'),
        };
        if filter.only_core && filter.only_loaded {
            filter.only_loaded = false;
        }
        filter
    }

    fn suffix(&self) -> String {
        let code = self.code();
        if code.is_empty() {
            String::new()
        } else {
            format!(":{code}")
        }
    }
}

fn is_service(entry: &ModEntry) -> bool {
    entry.heroku.is_none()
}

fn command_names(entry: &ModEntry, prefix: &str) -> Vec<String> {
    entry
        .commands
        .iter()
        .map(|(command, _)| {
            command
                .strip_prefix(prefix)
                .unwrap_or(command.as_str())
                .to_string()
        })
        .collect()
}

fn module_label(entry: &ModEntry, _prefix: &str) -> String {
    let mut marks = String::new();
    if entry.disabled {
        marks.push_str(" ");
    }
    if entry.hidden {
        marks.push_str(" ");
    }
    format!("{} {}{}", entry.icon, truncate(&entry.name, 30), marks)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommandsLayout {
    Inline,
    Compact,
    Expanded,
}

fn strip_cmd_suffix(name: &str) -> String {
    if name.len() > 3 && name.to_lowercase().ends_with("cmd") {
        name[..name.len() - 3].to_string()
    } else {
        name.to_string()
    }
}

fn commands_line_html(entry: &ModEntry, prefix: &str) -> String {
    let names: Vec<String> = command_names(entry, prefix);
    names
        .iter()
        .map(|name| format!("<code>{}</code>", esc(&strip_cmd_suffix(name))))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn commands_layout(entry: &ModEntry, prefix: &str) -> CommandsLayout {
    let names = command_names(entry, prefix);
    let count = names.len();
    if count == 0 {
        return CommandsLayout::Inline;
    }
    let longest = names.iter().map(|n| strip_cmd_suffix(n).chars().count()).max().unwrap_or(0);
    let total: usize = names.iter().map(|n| strip_cmd_suffix(n).chars().count() + 5).sum();
    if count <= 4 && longest <= 18 && total <= 60 {
        CommandsLayout::Inline
    } else if count <= 8 && total <= 150 {
        CommandsLayout::Compact
    } else {
        CommandsLayout::Expanded
    }
}

fn module_commands_quote(entry: &ModEntry, prefix: &str) -> Option<String> {
    let names = command_names(entry, prefix);
    if names.is_empty() {
        return None;
    }
    let layout = commands_layout(entry, prefix);
    let items = names
        .iter()
        .map(|n| format!("<code>{}</code>", esc(&strip_cmd_suffix(n))))
        .collect::<Vec<_>>();
    let mut lines = String::new();
    for chunk in items.chunks(4) {
        if !lines.is_empty() {
            lines.push_str("<br>");
        }
        lines.push_str(&chunk.join(" · "));
    }
    match layout {
        CommandsLayout::Inline => Some(format!("<blockquote>{lines}</blockquote>\n")),
        CommandsLayout::Compact => Some(format!("<blockquote>{lines}</blockquote>\n")),
        CommandsLayout::Expanded => Some(format!("<blockquote expandable>{lines}</blockquote>\n")),
    }
}

fn inline_module_button(entry: &ModEntry, prefix: &str, scope: i64, page: usize, filter: HelpFilter) -> String {
    let (label, data) = module_button(entry, prefix, scope, page, filter);
    format!(
        "<tg-button type=\"callback_data\" data=\"{}\">{}</tg-button>",
        crate::botapi::rich_button_data(&data),
        esc(&label)
    )
}

fn module_button(
    entry: &ModEntry,
    prefix: &str,
    scope: i64,
    page: usize,
    filter: HelpFilter,
) -> (String, String) {
    (
        module_label(entry, prefix),
        format!("h:m:{scope}:{page}{}:{}", filter.suffix(), entry.key),
    )
}

/// Renders the Rich Message help article for the chat `scope` and `page`.
///
/// Supports Heroku's `.help` flags: `-f` shows hidden modules, `-c` only built-in
/// modules, `-l` only loaded (Python) modules. `-c` and `-l` imply `-f`.
fn render_home(
    account: &AccountRuntime,
    scope: i64,
    page: usize,
    filter: HelpFilter,
) -> String {
    let lang = account.lang();
    let theme = account.theme();
    let prefix = account.prefix();
    let entries = collect_modules(account);
    let hidden_count = entries.iter().filter(|entry| entry.hidden).count();
    let modules_count = entries.len().to_string();
    let hidden_text = if filter.force {
        "0".to_string()
    } else {
        hidden_count.to_string()
    };
    let header = fill(&hk(lang, "help", "all_header"), &[&modules_count, &hidden_text]);
    let mut html = format!(
        "<h1>{} {}</h1>\n<p>{header}</p>\n",
        theme.icons.module,
        esc(&hk(lang, "help", "name")),
    );

    let filtered: Vec<&ModEntry> = entries
        .iter()
        .filter(|entry| {
            if entry.hidden && !filter.force {
                return false;
            }
            if filter.only_core {
                return is_service(entry);
            }
            if filter.only_loaded {
                return !is_service(entry);
            }
            true
        })
        .collect();
    let mut core: Vec<&ModEntry> = filtered.iter().copied().filter(|entry| is_service(entry)).collect();
    let mut loaded: Vec<&ModEntry> = filtered.iter().copied().filter(|entry| !is_service(entry)).collect();
    core.sort_by_key(|entry| entry.name.to_lowercase());
    loaded.sort_by_key(|entry| entry.name.to_lowercase());
    let core_total = core.len();
    let loaded_total = loaded.len();
    let _ = page;
    if !core.is_empty() {
        html.push_str(&format!(
            "<details><summary><b>{} ({})</b></summary>\n",
            esc(&hk(lang, "help", "rich_core")),
            core_total
        ));
        for entry in &core {
            if commands_layout(entry, &prefix) == CommandsLayout::Expanded {
                let button = module_button(entry, &prefix, scope, 0, filter);
                html.push_str(&rich_button_row(std::slice::from_ref(&button)));
                html.push('\n');
                if let Some(quote) = module_commands_quote(entry, &prefix) {
                    html.push_str(&quote);
                }
            } else {
                let btn = inline_module_button(entry, &prefix, scope, 0, filter);
                let cmds = commands_line_html(entry, &prefix);
                if cmds.is_empty() {
                    html.push_str(&format!("<p>{btn}</p>\n"));
                } else {
                    html.push_str(&format!("<p>{btn} — {cmds}</p>\n"));
                }
            }
        }
        html.push_str("</details>\n");
    }
    if !loaded.is_empty() {
        html.push_str(&format!(
            "<details><summary><b>{} ({})</b></summary>\n",
            esc(&hk(lang, "help", "rich_modules")),
            loaded_total
        ));
        for entry in &loaded {
            if commands_layout(entry, &prefix) == CommandsLayout::Expanded {
                let button = module_button(entry, &prefix, scope, 0, filter);
                html.push_str(&rich_button_row(std::slice::from_ref(&button)));
                html.push('\n');
                if let Some(quote) = module_commands_quote(entry, &prefix) {
                    html.push_str(&quote);
                }
            } else {
                let btn = inline_module_button(entry, &prefix, scope, 0, filter);
                let cmds = commands_line_html(entry, &prefix);
                if cmds.is_empty() {
                    html.push_str(&format!("<p>{btn}</p>\n"));
                } else {
                    html.push_str(&format!("<p>{btn} — {cmds}</p>\n"));
                }
            }
        }
        html.push_str("</details>\n");
    }
    if core.is_empty() && loaded.is_empty() {
        html.push_str(&format!(
            "<p><b>{}</b></p>\n",
            esc(&hk(lang, "help", "rich_modules"))
        ));
    }
    account.sanitize_html(html)
}

/// Renders a module card Rich Message article: quoted description and commands, meta info
/// (banner, developer, version, dependencies) and action buttons.
fn render_module(
    account: &AccountRuntime,
    key: &str,
    scope: i64,
    page: usize,
    filter: HelpFilter,
) -> Option<String> {
    let lang = account.lang();
    let entry = entry_by_key(account, key)?;
    let undoc = hk(lang, "help", "undoc");
    let commands_title = hk(lang, "help", "rich_commands");
    let heroku = entry.heroku.as_ref();

    let mut html = String::new();
    let preview_enabled = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>("help.show_preview_in_help"))
        .unwrap_or(true);
    if preview_enabled {
        if let Some(banner) = heroku.and_then(|module| module.banner.as_ref()) {
            html.push_str(&format!(
                "<blockquote><figure><img src=\"{}\"/></figure></blockquote>\n",
                hetor_core::util::escape_attr(banner)
            ));
        }
    }
    let version = heroku
        .and_then(|module| module.version.as_ref())
        .map(|version| format!(" <code>(v{})</code>", esc(version)))
        .unwrap_or_default();
    html.push_str(&format!("<h1>{} {}{version}</h1>\n", entry.icon, esc(&entry.name)));

    let description = if entry.description.trim().is_empty() {
        undoc.clone()
    } else {
        esc(entry.description.trim()).replace('\n', "<br>")
    };
    html.push_str(&format!("<blockquote>{description}</blockquote>\n"));

    html.push_str(&format!(
        "<details><summary><b>{}</b></summary>\n",
        esc(&commands_title)
    ));
    if entry.commands.is_empty() {
        html.push_str(&format!(
            "<blockquote>{}</blockquote>\n",
            esc(&t(lang, "help.ui_no_commands"))
        ));
    } else {
        let mut total_chars = 0usize;
        for (command, description) in &entry.commands {
            if total_chars > 24000 {
                html.push_str("<blockquote>…</blockquote>\n");
                break;
            }
            let desc = if description.is_empty() {
                undoc.clone()
            } else {
                esc(description)
            };
            let line = format!(
                "<blockquote><code>{}</code> — {desc}</blockquote>\n",
                esc(&strip_cmd_suffix(command))
            );
            total_chars += hetor_core::util::html_to_plain(&line).chars().count();
            html.push_str(&line);
        }
    }
    html.push_str("</details>\n");

    let status = if entry.disabled {
        format!(" {}", t(lang, "common.disabled"))
    } else {
        format!(" {}", t(lang, "common.enabled"))
    };
    let mut meta = format!("{}: {status}", esc(&t(lang, "help.ui_status")));
    if entry.hidden {
        meta.push_str(&format!(" ·  {}", t(lang, "help.ui_hidden_mark")));
    }
    html.push_str(&format!("<blockquote>{meta}</blockquote>\n"));

    if let Some(developer) = heroku.and_then(|module| module.developer.as_ref()) {
        let developer_line = hk(lang, "help", "developer");
        html.push_str(&format!(
            "<blockquote>{}</blockquote>\n",
            fill(&developer_line, &[&esc(developer.trim())])
        ));
    }
    if let Some(dependencies) = heroku.map(|module| &module.requires).filter(|deps| !deps.is_empty()) {
        let list = dependencies
            .iter()
            .map(|dependency| format!("<code>{}</code>", esc(dependency)))
            .collect::<Vec<_>>()
            .join(", ");
        let template = hk(lang, "loader", "depends_from");
        html.push_str(&format!("<blockquote>{}</blockquote>\n", fill(template.trim(), &[&list])));
    }

    let hide_label = if entry.hidden {
        t(lang, "help.ui_show")
    } else {
        t(lang, "help.ui_hide")
    };
    let toggle_label = if entry.disabled {
        t(lang, "help.ui_enable")
    } else {
        t(lang, "help.ui_disable")
    };
    let suffix = filter.suffix();
    html.push_str(&rich_button_row(&[(
        hk(lang, "heroku_config", "back_btn"),
        format!("h:home:{scope}:{page}{suffix}"),
    )]));
    html.push('\n');
    let action = |kind: &str| format!("h:{kind}:{scope}:{page}{suffix}:{key}");
    if entry.is_heroku() {
        html.push_str(&rich_button_row(&[
            (t(lang, "help.ui_file"), action("f")),
            (hide_label, action("h")),
        ]));
        html.push('\n');
        html.push_str(&rich_button_row(&[
            (toggle_label, action("t")),
            (t(lang, "help.ui_unload"), action("u")),
        ]));
        html.push('\n');
    } else {
        html.push_str(&rich_button_row(&[(hide_label, action("h"))]));
        html.push('\n');
    }
    Some(account.sanitize_html(html))
}

/// Sends the interactive Rich Message help panel into the chat where `.help` was typed.
pub(crate) async fn open_help_panel(
    account: &AccountRuntime,
    peer: PeerRef,
    chat_id: i64,
    filter: HelpFilter,
) -> anyhow::Result<()> {
    let lang = account.lang();
    let theme = account.theme();
    let title = format!("{} {}", theme.icons.module, hk(lang, "help", "name"));
    let html = render_home(account, chat_id, 0, filter);
    crate::inline_panel::send_article(account, peer, chat_id, &title, "hetor", html).await
}

/// Sends the Rich Message module card into the chat where `.help <module>` was typed.
pub(crate) async fn open_module_panel(
    account: &AccountRuntime,
    peer: PeerRef,
    chat_id: i64,
    key: &str,
    filter: HelpFilter,
) -> anyhow::Result<()> {
    let entry = entry_by_key(account, key).ok_or_else(|| anyhow::anyhow!("unknown module"))?;
    let html = render_module(account, key, chat_id, 0, filter)
        .ok_or_else(|| anyhow::anyhow!("cannot render module"))?;
    let title = format!("{} {}", entry.icon, entry.name);
    let description = truncate(&entry.description, 80);
    crate::inline_panel::send_article(account, peer, chat_id, &title, &description, html).await
}

fn toggle_hidden(account: &AccountRuntime, hidden_key: &str) -> anyhow::Result<bool> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let mut list: Vec<String> = store.get("help.hidden").unwrap_or_default();
    let now_hidden = if list.iter().any(|item| item == hidden_key) {
        list.retain(|item| item != hidden_key);
        false
    } else {
        list.push(hidden_key.to_string());
        true
    };
    store.set("help.hidden", &list)?;
    store.save()?;
    Ok(now_hidden)
}

fn toggle_module_disabled(account: &AccountRuntime, entry: &ModEntry) -> anyhow::Result<bool> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    if entry.heroku.is_none() {
        anyhow::bail!("core modules cannot be disabled");
    }
    if let Some(module) = &entry.heroku {
        let mut list: Vec<String> = store.get("heroku_modules.disabled").unwrap_or_default();
        let now_disabled = if list.iter().any(|item| item.eq_ignore_ascii_case(&module.stem)) {
            list.retain(|item| !item.eq_ignore_ascii_case(&module.stem));
            false
        } else {
            list.push(module.stem.clone());
            true
        };
        store.set("heroku_modules.disabled", &list)?;
        store.save()?;
        Ok(now_disabled)
    } else {
        let name = entry.hidden_key.clone();
        let mut list: Vec<String> = store.get("loader.disabled").unwrap_or_default();
        let now_disabled = if list.iter().any(|item| item == &name) {
            list.retain(|item| item != &name);
            false
        } else {
            list.push(name);
            true
        };
        store.set("loader.disabled", &list)?;
        store.save()?;
        Ok(now_disabled)
    }
}

fn unload_heroku_module(account: &AccountRuntime, module: &HModule) -> anyhow::Result<()> {
    let target_dir = heroku_mods::unloaded_dir(&account.paths.root);
    std::fs::create_dir_all(&target_dir)?;
    let file_name = module
        .file
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("invalid module file name"))?
        .to_os_string();
    let target = target_dir.join(file_name);
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&module.file, &target)?;
    Ok(())
}

/// Rich Message `<tg-button data="…">` values travel as URL-safe base64; decode them back.
fn decode_rich_callback(raw: &str) -> String {
    if raw.starts_with("h:") {
        return raw.to_string();
    }
    use base64::Engine;
    for engine in [
        &base64::engine::general_purpose::URL_SAFE,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        &base64::engine::general_purpose::STANDARD,
    ] {
        if let Ok(bytes) = engine.decode(raw) {
            if let Ok(text) = String::from_utf8(bytes) {
                if text.starts_with("h:")
                    || text.starts_with("c:")
                    || text.starts_with("g:")
                    || text.starts_with("a:")
                    || text.starts_with("l:")
                    || text.starts_with("m:")
                    || text.starts_with("onb:")
                    || text.starts_with("menu:")
                    || text.starts_with("set:")
                    || text.starts_with("bkr:")
                    || text.starts_with("log:")
                    || (text.len() == 32 && text.chars().all(|ch| ch.is_ascii_hexdigit()))
                    || text.starts_with('/')
                {
                    return text;
                }
            }
        }
    }
    raw.to_string()
}

/// Owners, co-owners and sudo users may use the shared rich/inline panel just like the account owner.
fn panel_user_allowed(account: &AccountRuntime, from_id: i64) -> bool {
    from_id == account.id || account.owners_list().contains(&from_id)
}

/// Handles a Bot API `inline_query` coming from the userbot's own inline panel request.
pub async fn handle_inline_query(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    query: &Value,
) -> anyhow::Result<()> {
    let query_id = query.get("id").and_then(Value::as_str).unwrap_or("");
    if query_id.is_empty() {
        return Ok(());
    }
    let from_id = query.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    let text = query.get("query").and_then(Value::as_str).unwrap_or("").trim();
    if !panel_user_allowed(account, from_id) {
        let _ = api.answer_inline_query(query_id, json!([]), 0).await;
        return Ok(());
    }
    let Some(unit) = account.take_inline_unit(text) else {
        let _ = api.answer_inline_query(query_id, json!([]), 0).await;
        return Ok(());
    };
    let result = rich_article_result(text, &unit.title, &unit.description, &unit.html);
    api.answer_inline_query(query_id, json!([result]), 0).await?;
    tracing::debug!("inline query answered: token={text} title={:?}", unit.title);
    Ok(())
}

/// Edits the panel message: inline messages use `inline_message_id`, direct bot messages use
/// `chat_id` + `message_id`.
pub(crate) async fn edit_panel(
    api: &BotApi,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    html: &str,
) -> anyhow::Result<()> {
    if let Some(inline_message_id) = inline_message_id {
        api.edit_rich_inline_message(inline_message_id, html).await?;
    } else if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
        api.edit_rich_message(chat_id, message_id, html).await?;
    } else {
        anyhow::bail!("callback query has no editable message");
    }
    Ok(())
}

/// Sends the one-time first-run onboarding flow into the private chat with the created bot.
pub async fn start_onboarding(account: &Arc<AccountRuntime>) {
    let (done, started) = account
        .store
        .lock()
        .ok()
        .map(|store| {
            (
                store.get::<bool>("onboarding.done").unwrap_or(false),
                store.get::<bool>("onboarding.started").unwrap_or(false),
            )
        })
        .unwrap_or((false, false));
    if done || started {
        return;
    }
    let Some(api) = account.bot_api() else {
        return;
    };
    let chat_id = account.id;
    let html = account.sanitize_html(onboarding_welcome_html());
    if let Ok(mut store) = account.store.lock() {
        let _ = store.set("onboarding.started", &true);
        let _ = store.save();
    }
    if let Err(err) = api.send_rich_message_topic_raw(chat_id, None, &html).await {
        tracing::warn!("onboarding: cannot send welcome to bot chat: {err:#}");
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set("onboarding.started", &false);
            let _ = store.save();
        }
    }
}

fn onboarding_welcome_html() -> String {
    let body = "Добро пожаловать в hetor!\n\nЮзербот установлен. Здесь, в этом боте, вы один раз настраиваете его под себя: язык, префикс, резервные копии и остальные модули. Доступ к боту есть только у владельца и его овнеров.";
    format!(
        "<h1>hetor</h1>\n<p>{}</p>\n{}",
        esc(body).replace('\n', "<br>"),
        rich_button_row(&[("Продолжить".to_string(), "onb:step:lang".to_string())])
    )
}

fn hub_html(account: &AccountRuntime) -> String {
    let prefix = esc(&account.prefix());
    format!(
        "<h1>hetor</h1>\n<p>Настройка юзербота. Текущий префикс: <code>{prefix}</code></p>\n{}\n{}\n{}",
        rich_button_row(&[
            ("Конфигурация".to_string(), "g:home".to_string()),
            ("Язык".to_string(), "menu:lang".to_string()),
        ]),
        rich_button_row(&[
            ("Префикс".to_string(), "menu:prefix".to_string()),
            ("Бэкапы".to_string(), "menu:backup".to_string()),
        ]),
        rich_button_row(&[
            ("Модули".to_string(), "menu:help".to_string()),
            ("Закрыть".to_string(), "menu:close".to_string()),
        ])
    )
}

fn language_panel_html() -> String {
    format!(
        "<h1>Язык</h1>\n<p>Выберите язык интерфейса юзербота:</p>\n{}\n{}",
        rich_button_row(&[
            ("Русский".to_string(), "set:lang:ru".to_string()),
            ("English".to_string(), "set:lang:en".to_string()),
        ]),
        rich_button_row(&[
            ("Українська".to_string(), "set:lang:uk".to_string()),
            ("Назад".to_string(), "menu:home".to_string()),
        ])
    )
}

fn prefix_panel_html(account: &AccountRuntime) -> String {
    let current = esc(&account.prefix());
    format!(
        "<h1>Префикс</h1>\n<p>Сейчас: <code>{current}</code>. Выберите новый префикс:</p>\n{}\n{}",
        rich_button_row(&[
            (".".to_string(), "set:prefix:.".to_string()),
            ("!".to_string(), "set:prefix:!".to_string()),
            ("/".to_string(), "set:prefix:/".to_string()),
            ("&".to_string(), "set:prefix:&".to_string()),
            (",".to_string(), "set:prefix:,".to_string()),
        ]),
        rich_button_row(&[
            ("Свой префикс".to_string(), "set:prefix:custom".to_string()),
            ("Назад".to_string(), "menu:home".to_string()),
        ])
    )
}

fn backup_panel_html(account: &AccountRuntime) -> String {
    let hours = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<u64>("backup.period_hours"))
        .unwrap_or(0);
    let current = if hours == 0 {
        "выключены".to_string()
    } else {
        format!("каждые {hours} ч.")
    };
    format!(
        "<h1>Резервные копии</h1>\n<p>Автобэкапы: {current}. Копии отправляются только в топик «Backups».</p>\n{}\n{}",
        rich_button_row(&[
            ("6 часов".to_string(), "set:backup:6".to_string()),
            ("12 часов".to_string(), "set:backup:12".to_string()),
            ("24 часа".to_string(), "set:backup:24".to_string()),
        ]),
        rich_button_row(&[
            ("Выключить".to_string(), "set:backup:0".to_string()),
            ("Назад".to_string(), "menu:home".to_string()),
        ])
    )
}

async fn send_bot_hub(account: &AccountRuntime, api: &BotApi, chat_id: i64) {
    let html = account.sanitize_html(hub_html(account));
    if let Err(err) = api.send_rich_message_topic_raw(chat_id, None, &html).await {
        tracing::warn!("bot hub: cannot send menu: {err:#}");
    }
}

/// Handles private messages addressed to the bot created for the userbot.
pub async fn handle_bot_message(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    message: &Value,
) -> anyhow::Result<()> {
    let chat_id = message.pointer("/chat/id").and_then(Value::as_i64).unwrap_or(0);
    let chat_type = message.pointer("/chat/type").and_then(Value::as_str).unwrap_or("");
    let from_id = message.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    if chat_type != "private" || chat_id == 0 || chat_id != from_id {
        return Ok(());
    }
    if !panel_user_allowed(account, from_id) {
        return Ok(());
    }
    let text = message
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Ok(());
    }
    if account.has_pending_input(chat_id) {
        if let Some(payload) = account.take_pending_input(chat_id) {
            if payload.get("kind").and_then(Value::as_str) == Some("bot_prefix") {
                let candidate = text.trim().to_string();
                let valid = !candidate.is_empty()
                    && !candidate.contains(char::is_whitespace)
                    && (candidate.chars().count() == 1 || account.allow_nonstandard_prefixes());
                if valid {
                    if let Ok(mut store) = account.store.lock() {
                        store.set("settings.prefix", &candidate)?;
                        store.remove("settings.prefixes");
                        store.save()?;
                    }
                    let html = account.sanitize_html(format!(
                        "<p>Префикс изменён на <code>{}</code>.</p>\n{}",
                        esc(&candidate),
                        rich_button_row(&[("Меню".to_string(), "menu:home".to_string())])
                    ));
                    let _ = api.send_rich_message_topic_raw(chat_id, None, &html).await;
                } else {
                    let html = "<p>Недопустимый префикс. Отправьте один символ без пробелов.</p>";
                    let _ = api.send_rich_message_topic_raw(chat_id, None, html).await;
                    account.set_pending_input(chat_id, json!({"kind": "bot_prefix"}));
                }
                return Ok(());
            }
            crate::builtin::cfg::consume_pending_input_bot(account, api, chat_id, &text).await;
            return Ok(());
        }
    }
    let lower = text.to_lowercase();
    if lower.starts_with("/start") || lower.starts_with("/menu") || lower.starts_with("/settings") {
        let done = account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("onboarding.done"))
            .unwrap_or(false);
        if !done {
            start_onboarding(account).await;
        } else {
            send_bot_hub(account, api, chat_id).await;
        }
    }
    Ok(())
}

/// Handles a Bot API `callback_query` produced by the interactive help panel.
pub async fn handle_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    query: &Value,
) -> anyhow::Result<()> {
    let cb_id = query.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let raw_data = query.get("data").and_then(Value::as_str).unwrap_or("").to_string();
    let data = decode_rich_callback(&raw_data);
    tracing::debug!("rich callback raw={raw_data:?} decoded={data:?}");
    let from_id = query.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    let inline_message_id = query
        .get("inline_message_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let chat_id = query.pointer("/message/chat/id").and_then(Value::as_i64);
    let message_id = query
        .pointer("/message/message_id")
        .and_then(Value::as_i64);
    let lang = account.lang();
    if !panel_user_allowed(account, from_id) {
        api.answer_callback(&cb_id, &t(lang, "help.toast_owner_only"), true)
            .await;
        return Ok(());
    }
    if inline_message_id.is_none() && (chat_id.is_none() || message_id.is_none()) {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }

    // Full traceback button on an error log message.
    let traceback_token = data
        .strip_prefix("log:")
        .or_else(|| {
            if data.len() == 32 && data.chars().all(|ch| ch.is_ascii_hexdigit()) {
                Some(data.as_str())
            } else {
                None
            }
        });
    if let Some(token) = traceback_token {
        let thread_id = query
            .pointer("/message/message_thread_id")
            .and_then(Value::as_i64);
        if crate::builtin::test_mod::handle_traceback_callback(
            account,
            api,
            &cb_id,
            token,
            chat_id,
            thread_id,
        )
        .await
        {
            return Ok(());
        }
    }

    // «Восстановить» button on a backup document.
    if let Some(kind) = data.strip_prefix("bkr:") {
        crate::builtin::backup::handle_restore_callback(account, api, &cb_id, kind, query).await;
        return Ok(());
    }

    // Repository picker from `.dlmall` (`l:r:<index>`).
    if data.starts_with("l:") {
        crate::builtin::loader::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }

    // Bot settings hub and its action callbacks.
    if data == "menu:home" {
        let html = account.sanitize_html(hub_html(account));
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data == "menu:lang" {
        let html = language_panel_html();
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data == "menu:prefix" {
        let html = prefix_panel_html(account);
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data == "menu:backup" {
        let html = backup_panel_html(account);
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data == "menu:help" {
        let scope = chat_id.unwrap_or(account.id);
        let html = render_home(account, scope, 0, HelpFilter::default());
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data == "menu:close" {
        let _ = edit_panel(
            api,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
            "<p>Меню закрыто. Напишите /start боту, чтобы открыть настройки снова.</p>",
        )
        .await;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if let Some(code) = data.strip_prefix("set:lang:") {
        let code = match code {
            "ru" | "en" | "uk" => code.to_string(),
            _ => account.lang().code().to_string(),
        };
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set("settings.lang", &code);
            let _ = store.save();
        }
        let html = account.sanitize_html(hub_html(account));
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "Язык сохранён", false).await;
        return Ok(());
    }
    if let Some(hours_raw) = data.strip_prefix("set:backup:") {
        let hours = hours_raw.parse::<u64>().unwrap_or(24).min(199);
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set("backup.period_hours", &hours);
            if hours > 0 {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = store.set("backup.last_ts", &now);
            }
            let _ = store.save();
        }
        let html = account.sanitize_html(hub_html(account));
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "Сохранено", false).await;
        return Ok(());
    }
    if let Some(prefix_raw) = data.strip_prefix("set:prefix:") {
        if prefix_raw == "custom" {
            let target_chat = chat_id.unwrap_or(account.id);
            account.set_pending_input(target_chat, json!({"kind": "bot_prefix"}));
            let html = "<p>Отправьте новый префикс одним сообщением (один символ, например <code>.</code>).</p>";
            let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, html).await;
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
        let candidate = prefix_raw.to_string();
        if !candidate.is_empty() && !candidate.contains(char::is_whitespace) {
            if let Ok(mut store) = account.store.lock() {
                let _ = store.set("settings.prefix", &candidate);
                store.remove("settings.prefixes");
                let _ = store.save();
            }
        }
        let html = account.sanitize_html(hub_html(account));
        let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
        api.answer_callback(&cb_id, "Префикс сохранён", false).await;
        return Ok(());
    }

    // First-run onboarding (`onb:...`).
    if data.starts_with("onb:") {
        if data == "onb:step:lang" {
            let rows = rich_button_row(&[("Русский".to_string(), "onb:lang:ru".to_string())])
                + "\n"
                + &rich_button_row(&[("English".to_string(), "onb:lang:en".to_string())])
                + "\n"
                + &rich_button_row(&[("Українська".to_string(), "onb:lang:uk".to_string())]);
            let html = format!(
                "<h1>Выберите язык</h1>\n<p>Язык можно будет сменить позже командой <code>.setlang</code>.</p>\n{rows}"
            );
            let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
        if let Some(code) = data.strip_prefix("onb:lang:") {
            if let Ok(mut store) = account.store.lock() {
                let _ = store.set("settings.lang", &code.to_string());
                let _ = store.save();
            }
            let rows = rich_button_row(&[("24 часа".to_string(), "onb:backup:24".to_string())])
                + "\n"
                + &rich_button_row(&[
                    ("12 часов".to_string(), "onb:backup:12".to_string()),
                    ("6 часов".to_string(), "onb:backup:6".to_string()),
                ])
                + "\n"
                + &rich_button_row(&[("Отключить".to_string(), "onb:backup:0".to_string())]);
            let html = format!(
                "<h1>Частота резервных копий</h1>\n<p>Бэкапы будут отправляться в топик «Backups» служебного форума. Периодичность можно изменить позже командой <code>.set_backup_period</code>.</p>\n{rows}"
            );
            let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await;
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
        if let Some(hours_raw) = data.strip_prefix("onb:backup:") {
            let hours = hours_raw.parse::<u64>().unwrap_or(24).min(199);
            if let Ok(mut store) = account.store.lock() {
                let _ = store.set("backup.period_hours", &hours);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                if hours > 0 {
                    let _ = store.set("backup.last_ts", &now);
                }
                let _ = store.set("onboarding.done", &true);
                let _ = store.save();
            }
            let _ = crate::forums::backups_topic(account).await;
            let details = if hours == 0 {
                "Автоматические бэкапы отключены. Юзербот настроен и готов к работе."
            } else {
                "Бэкапы будут создаваться автоматически. Юзербот настроен и готов к работе."
            };
            let text = format!(
                "<h1>Готово</h1>\n<p>{details}</p>\n{}",
                rich_button_row(&[("Настройки".to_string(), "menu:home".to_string())])
            );
            let _ = edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &text).await;
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }

    // Python module inline buttons (`m:<token>`).
    if data.starts_with("m:") {
        let token = data.trim_start_matches("m:").to_string();
        if token == "close" {
            if let Some(api_ref) = account.bot_api() {
                let _ = edit_panel(
                    api_ref.as_ref(),
                    inline_message_id.as_deref(),
                    chat_id,
                    message_id,
                    "<p>Сообщение закрыто</p>",
                )
                .await;
            }
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
        let Some(payload) = crate::heroku_mods::take_py_callback(account, &token) else {
            api.answer_callback(&cb_id, "Кнопка устарела", true).await;
            return Ok(());
        };
        let chat = chat_id.unwrap_or(0);
        let msg_id = message_id.unwrap_or(0) as i32;
        if let Err(err) = crate::heroku_mods::execute_callback(
            account,
            Arc::clone(api),
            payload,
            &cb_id,
            inline_message_id.as_deref(),
            chat,
            msg_id,
        )
        .await
        {
            tracing::warn!("module callback failed: {err:#}");
            api.answer_callback(&cb_id, "Ошибка модуля", true).await;
        }
        return Ok(());
    }

    // Confirmation / prompt callbacks (`c:<token>:<action>`).
    if data.starts_with("c:") {
        crate::builtin::security::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }

    // AI module guard prompts (`a:...`).
    if data.starts_with("a:") {
        crate::builtin::ai::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }

    // Configurator / settings menus (`g:...`).
    if data.starts_with("g:") {
        crate::builtin::cfg::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }

    if data == "h:home" || data.starts_with("h:home:") {
        let rest = data.strip_prefix("h:home:").unwrap_or("");
        let fields: Vec<&str> = rest.splitn(3, ':').collect();
        let scope = fields
            .first()
            .and_then(|value| value.parse::<i64>().ok())
            .or(chat_id)
            .unwrap_or(account.id);
        let page = fields
            .get(1)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let filter = fields.get(2).copied().map(HelpFilter::parse).unwrap_or_default();
        let html = render_home(account, scope, page, filter);
        edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await?;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }

    // Formats: `h:<kind>:<scope>:<page>:<key>` (old) and
    // `h:<kind>:<scope>:<page>:<filter>:<key>` (with `.help` flags).
    let Some(rest) = data.strip_prefix("h:") else {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    };
    let mut fields = rest.splitn(4, ':');
    let Some(action) = fields.next() else {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    };
    let Some(scope_raw) = fields.next() else {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    };
    let Some(page_raw) = fields.next() else {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    };
    let tail = fields.next().unwrap_or("");
    let (scope, page) = match (scope_raw.parse::<i64>(), page_raw.parse::<usize>()) {
        (Ok(scope), Ok(page)) => (scope, page),
        _ => {
            api.answer_callback(&cb_id, "", false).await;
            return Ok(());
        }
    };
    let is_filter = |value: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|ch| matches!(ch, 'f' | 'c' | 'l'))
    };
    let (filter, key) = match tail.split_once(':') {
        Some((head, after))
            if is_filter(head) && (after.starts_with("n:") || after.starts_with("py:")) =>
        {
            (HelpFilter::parse(head), after.to_string())
        }
        Some(_) => (HelpFilter::default(), tail.to_string()),
        None => (HelpFilter::default(), tail.to_string()),
    };

    match action {
        "m" => {
            let html = render_module(account, &key, scope, page, filter)
                .unwrap_or_else(|| render_home(account, scope, page, filter));
            edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await?;
            api.answer_callback(&cb_id, "", false).await;
        }
        "h" => {
            let Some(entry) = entry_by_key(account, &key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            let hidden = toggle_hidden(account, &entry.hidden_key)?;
            let toast = t(
                lang,
                if hidden { "help.toast_hidden" } else { "help.toast_shown" },
            );
            if let Some(html) = render_module(account, &key, scope, page, filter) {
                edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await?;
            }
            api.answer_callback(&cb_id, &toast, false).await;
        }
        "t" => {
            let Some(entry) = entry_by_key(account, &key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            if !entry.is_heroku() {
                api.answer_callback(&cb_id, "Основные модули нельзя выключать", true)
                    .await;
                return Ok(());
            }
            let disabled = toggle_module_disabled(account, &entry)?;
            let toast = t(
                lang,
                if disabled { "help.toast_disabled" } else { "help.toast_enabled" },
            );
            if let Some(html) = render_module(account, &key, scope, page, filter) {
                edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html).await?;
            }
            api.answer_callback(&cb_id, &toast, false).await;
        }
        "f" => {
            let Some(entry) = entry_by_key(account, &key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            if let Some(module) = &entry.heroku {
                let file_name = module
                    .file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("module.py")
                    .to_string();
                let caption = account.sanitize_text(
                    tf(lang, "help.ui_file_caption", &[("name", &esc(&module.name))]),
                );
                let result =
                    send_module_file(account, api, scope, &module.file, &file_name, &caption).await;
                match result {
                    Ok(()) => {
                        api.answer_callback(&cb_id, &t(lang, "help.toast_file_sent"), false)
                            .await;
                    }
                    Err(err) => {
                        let toast = tf(
                            lang,
                            "help.toast_file_failed",
                            &[("error", &err.to_string())],
                        );
                        api.answer_callback(&cb_id, &toast, true).await;
                    }
                }
            } else {
                api.answer_callback(&cb_id, &t(lang, "help.toast_native_file"), true)
                    .await;
            }
        }
        "u" => {
            let Some(entry) = entry_by_key(account, &key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            if let Some(module) = &entry.heroku {
                match unload_heroku_module(account, module) {
                    Ok(()) => {
                        let html = render_home(account, scope, page, filter);
                        edit_panel(api, inline_message_id.as_deref(), chat_id, message_id, &html)
                            .await?;
                        api.answer_callback(&cb_id, &t(lang, "help.toast_unloaded"), false)
                            .await;
                    }
                    Err(err) => {
                        let toast = tf(
                            lang,
                            "help.toast_unload_failed",
                            &[("error", &err.to_string())],
                        );
                        api.answer_callback(&cb_id, &toast, true).await;
                    }
                }
            } else {
                api.answer_callback(&cb_id, &t(lang, "help.toast_native_unload"), true)
                    .await;
            }
        }
        _ => api.answer_callback(&cb_id, "", false).await,
    }
    Ok(())
}

/// Sends a Heroku module file into the chat where the panel lives.
async fn send_module_file(
    account: &AccountRuntime,
    api: &BotApi,
    scope: i64,
    path: &std::path::Path,
    file_name: &str,
    caption: &str,
) -> anyhow::Result<()> {
    let mut peer = account.panel_peer(scope);
    if peer.is_none() && scope == account.id {
        peer = account.tg.self_peer().await.ok();
    }
    if let Some(peer) = peer {
        let plain_caption = caption.replace("<b>", "").replace("</b>", "");
        account
            .tg
            .send_document(peer, path, Some(plain_caption), None)
            .await?;
        return Ok(());
    }
    let bytes = std::fs::read(path)?;
    api.send_document(scope, file_name, bytes, caption).await
}

fn commands_block_html(items: &[(String, String)]) -> String {
    let mut html = String::from("<ul>");
    for (command, description) in items {
        if description.is_empty() {
            html.push_str(&format!("<li><code>{}</code></li>", esc(command)));
        } else {
            html.push_str(&format!(
                "<li><code>{}</code> — {}</li>",
                esc(command),
                esc(description)
            ));
        }
    }
    html.push_str("</ul>");
    html
}

fn modules_with_command(account: &AccountRuntime, query: &str) -> Vec<ModEntry> {
    let entries = collect_modules(account);
    let mut out: Vec<ModEntry> = Vec::new();
    if let Some(command) = account.registry.find(query) {
        let key = format!("n:{}", command.module.name());
        if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
            out.push(entry.clone());
        }
    }
    for module in heroku_mods::scan(account) {
        let matches = module.commands.iter().any(|command| {
            let name = command.name.to_lowercase();
            name == query
                || strip_cmd_suffix(&name).eq_ignore_ascii_case(query)
                || command.aliases.iter().any(|alias| alias.eq_ignore_ascii_case(query))
        });
        if !matches {
            continue;
        }
        let key = format!("py:{}", module.stem);
        if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
            if !out.iter().any(|existing| existing.key == entry.key) {
                out.push(entry.clone());
            }
        }
    }
    out
}

fn render_module_native(account: &AccountRuntime, entry: &ModEntry) -> Page {
    let lang = account.lang();
    let theme = account.theme();
    let prefix = account.prefix();
    let main_prefix = prefix.chars().next().unwrap_or('.');
    let description = if entry.description.trim().is_empty() {
        t(lang, "help.ui_no_description")
    } else {
        entry.description.clone()
    };
    let commands: Vec<(String, String)> = entry.commands.clone();
    let mut page = Page::new()
        .h2(format!("{} {} — {}", theme.icons.module, entry.name, description))
        .p(description);
    if commands.is_empty() {
        page = page.p(t(lang, "help.no_commands"));
    } else {
        let items: Vec<(String, String)> = commands
            .into_iter()
            .map(|(command, desc)| {
                let name = command.strip_prefix(&prefix).unwrap_or(command.as_str());
                (format!("{main_prefix}{}", strip_cmd_suffix(name)), desc)
            })
            .collect();
        page = page
            .p(t(lang, "help.module_commands"))
            .html(commands_block_html(&items));
    }
    let status_text = if entry.disabled {
        t(lang, "common.disabled")
    } else {
        t(lang, "common.enabled")
    };
    page = page.html(format!(
        "<blockquote>{}: {}</blockquote>",
        esc(&t(lang, "help.ui_status")),
        esc(&status_text)
    ));
    if let Some(developer) = entry.heroku.as_ref().and_then(|module| module.developer.as_ref()) {
        let developer = esc(developer.trim());
        let line = fill(&hk(lang, "help", "developer"), &[&developer]);
        page = page.html(format!("<blockquote>{line}</blockquote>"));
    }
    page
}

impl HelpModule {
    async fn support(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "help.support_title")))
            .p(t(lang, "help.support_text"))
            .buttons(vec![vec![
                Button::url("GitHub", "https://github.com/annreya/hetor"),
                Button::url(t(lang, "help.support_issues"), "https://github.com/annreya/hetor/issues"),
            ]]);
        ctx.reply_page(page).await
    }

    async fn helphide(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        if args.is_empty() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "help.hidden_title")))
                .p(tf(lang, "help.helphide_usage", &[("prefix", &prefix)]));
            return ctx.reply_page(page).await;
        }

        let heroku = heroku_mods::scan(&ctx.account);
        let mut hidden_list: Vec<String> = Vec::new();
        let mut shown_list: Vec<String> = Vec::new();
        let mut not_found: Vec<String> = Vec::new();
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut hidden: Vec<String> = store.get("help.hidden").unwrap_or_default();
            for arg in args {
                let name = arg.to_lowercase();
                let hidden_key = if let Some(module) = ctx.registry.module_by_name(&name) {
                    Some(module.name().to_string())
                } else {
                    heroku
                        .iter()
                        .find(|module| {
                            module.name.eq_ignore_ascii_case(&name) || module.stem.eq_ignore_ascii_case(&name)
                        })
                        .map(|module| format!("py:{}", module.stem.to_lowercase()))
                };
                match hidden_key {
                    Some(hidden_key) => {
                        if hidden.iter().any(|item| item == &hidden_key) {
                            hidden.retain(|item| item != &hidden_key);
                            shown_list.push(hidden_key);
                        } else {
                            hidden.push(hidden_key.clone());
                            hidden_list.push(hidden_key);
                        }
                    }
                    None => not_found.push(arg.to_string()),
                }
            }
            store.set("help.hidden", &hidden)?;
            store.save()?;
        }

        let mut lines = Vec::new();
        if !hidden_list.is_empty() {
            lines.push(tf(lang, "help.hidden_now", &[("list", &hidden_list.join(", "))]));
        }
        if !shown_list.is_empty() {
            lines.push(tf(lang, "help.shown_now", &[("list", &shown_list.join(", "))]));
        }
        if !not_found.is_empty() {
            lines.push(tf(lang, "help.unknown_modules", &[("list", &not_found.join(", "))]));
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "help.hidden_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn help(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let main_prefix = prefix.chars().next().unwrap_or('.');

        let tokens: Vec<&str> = ctx.args.split_whitespace().collect();
        let mut filter = HelpFilter {
            force: tokens.iter().any(|token| *token == "-f"),
            only_core: tokens.iter().any(|token| *token == "-c"),
            only_loaded: tokens.iter().any(|token| *token == "-l"),
        };
        if filter.only_core || filter.only_loaded {
            filter.force = true;
        }
        if filter.only_core && filter.only_loaded {
            filter.only_loaded = false;
        }
        let force = filter.force;
        let mut query = tokens
            .iter()
            .filter(|token| !matches!(**token, "-f" | "-c" | "-l"))
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        query = query
            .trim_start_matches(|c: char| c == '.' || c == '/')
            .to_string();
        let lower_prefix = prefix.to_lowercase();
        if !lower_prefix.is_empty() {
            if let Some(rest) = query.strip_prefix(&lower_prefix) {
                query = rest.trim_start().to_string();
            }
        }

        if query.is_empty() {
            // Rich article with rich buttons is posted into this very chat via the inline bot.
            if ctx.account.bot_api().is_some()
                && open_help_panel(&ctx.account, ctx.peer, ctx.chat_id, filter)
                    .await
                    .is_ok()
            {
                if ctx.message_id > 0 {
                    let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
                }
                return Ok(());
            }
            // Compact native fallback when the inline bot is unavailable or rate-limited.
            let entries = collect_modules(&ctx.account);
            let visible: Vec<&ModEntry> = entries
                .iter()
                .filter(|entry| (force || !entry.hidden))
                .collect();
            let hidden_text = if filter.force {
                "0".to_string()
            } else {
                entries.iter().filter(|entry| entry.hidden).count().to_string()
            };
            let mut page = Page::new()
                .h1(format!("{} {}", theme.icons.module, hk(lang, "help", "name")))
                .p(fill(
                    &hk(lang, "help", "all_header"),
                    &[&entries.len().to_string(), &hidden_text],
                ));
            for entry in visible {
                let next = page.p(format!("{} {}", entry.icon, entry.name));
                page = if let Some(quote) = module_commands_quote(entry, &prefix) {
                    next.html(quote)
                } else {
                    next
                };
            }
            return ctx.reply_page(page).await;
        }

        if !query.is_empty() && ctx.account.bot_api().is_some() {
            let module_key = if let Some(module) = ctx.registry.module_by_name(&query) {
                Some(format!("n:{}", module.name()))
            } else {
                heroku_mods::scan(&ctx.account)
                    .into_iter()
                    .find(|module| {
                        module.name.eq_ignore_ascii_case(&query)
                            || module.stem.eq_ignore_ascii_case(&query)
                            || module.class_name.eq_ignore_ascii_case(&query)
                    })
                    .map(|module| format!("py:{}", module.stem))
            };
            if let Some(key) = module_key {
                if open_module_panel(&ctx.account, ctx.peer, ctx.chat_id, &key, filter)
                    .await
                    .is_ok()
                {
                    if ctx.message_id > 0 {
                        let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
                    }
                    return Ok(());
                }
            }
        }

        if !query.is_empty() {
            // `help <module>` shows everything the module can do.
            if let Some(module) = ctx.registry.module_by_name(&query) {
                let commands: Vec<(String, String)> = ctx
                    .registry
                    .commands_of(module.name())
                    .into_iter()
                    .map(|command| {
                        (
                            format!("{main_prefix}{}", command.def.name),
                            t(lang, command.def.description_key),
                        )
                    })
                    .collect();
                let mut page = Page::new()
                    .h2(format!(
                        "{} {} — {}",
                        theme.icons.module,
                        module.name(),
                        t(lang, module.description_key())
                    ))
                    .p(t(lang, module.description_key()));
                if commands.is_empty() {
                    page = page.p(t(lang, "help.no_commands"));
                } else {
                    page = page
                        .p(t(lang, "help.module_commands"))
                        .html(commands_block_html(&commands));
                }
                return ctx.reply_page(page).await;
            }

            // Heroku (Python) module card.
            if let Some(module) = heroku_mods::scan(&ctx.account).into_iter().find(|module| {
                module.name.eq_ignore_ascii_case(&query)
                    || module.stem.eq_ignore_ascii_case(&query)
                    || module.class_name.eq_ignore_ascii_case(&query)
            }) {
                let commands: Vec<(String, String)> = module
                    .commands
                    .iter()
                    .map(|command| {
                        (
                            format!("{main_prefix}{}", command.name),
                            command.description.clone(),
                        )
                    })
                    .collect();
                let version = module
                    .version
                    .as_ref()
                    .map(|version| format!(" (v{version})"))
                    .unwrap_or_default();
                let mut page = Page::new()
                    .h2(format!(" {}{version}", module.name))
                    .p(if module.description.is_empty() {
                        t(lang, "help.ui_no_description")
                    } else {
                        module.description.clone()
                    });
                if commands.is_empty() {
                    page = page.p(t(lang, "help.no_commands"));
                } else {
                    page = page
                        .p(t(lang, "help.module_commands"))
                        .html(commands_block_html(&commands));
                }
                if module.banner.is_some() {
                    page = page.p(t(lang, "help.ui_banner"));
                }
                let status_text = if module.disabled {
                    format!(" {}", t(lang, "common.disabled"))
                } else {
                    format!(" {}", t(lang, "common.enabled"))
                };
                page = page.html(format!(
                    "<blockquote>{}: {}</blockquote>",
                    t(lang, "help.ui_status"),
                    status_text
                ));
                if let Some(developer) = module.developer.as_ref() {
                    let line = fill(&hk(lang, "help", "developer"), &[developer.trim()]);
                    page = page.html(format!(
                        "<blockquote>{line}</blockquote>"
                    ));
                }
                return ctx.reply_page(page).await;
            }

            // `.help <command>` opens the module card that owns the command. If several
            // modules provide such a command, offer rich buttons to choose the module.
            let owners = modules_with_command(&ctx.account, &query);
            if owners.is_empty() {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.warn, t(lang, "help.not_found_title")))
                    .p(tf(lang, "help.not_found", &[("name", &query)]));
                return ctx.reply_page(page).await;
            }
            if owners.len() == 1 {
                let entry = &owners[0];
                if ctx.account.bot_api().is_some()
                    && open_module_panel(&ctx.account, ctx.peer, ctx.chat_id, &entry.key, filter)
                        .await
                        .is_ok()
                {
                    if ctx.message_id > 0 {
                        let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
                    }
                    return Ok(());
                }
                let page = render_module_native(&ctx.account, entry);
                return ctx.reply_page(page).await;
            }
            if ctx.account.bot_api().is_some() {
                let buttons: Vec<(String, String)> = owners
                    .iter()
                    .map(|entry| {
                        (
                            entry.name.clone(),
                            format!("h:m:{}:0{}:{}", ctx.chat_id, filter.suffix(), entry.key),
                        )
                    })
                    .collect();
                let rows = rich_button_row(&buttons);
                let html = format!(
                    "<h1>Команда <code>{main_prefix}{}</code></h1>\n<p>Эта команда есть в нескольких модулях. Выберите модуль:</p>\n{rows}",
                    esc(&query)
                );
                if crate::inline_panel::send_article(
                    &ctx.account,
                    ctx.peer,
                    ctx.chat_id,
                    &format!("Команда {main_prefix}{}", query),
                    "Выберите модуль",
                    html,
                )
                .await
                .is_ok()
                {
                    if ctx.message_id > 0 {
                        let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
                    }
                    return Ok(());
                }
            }
            let mut page = Page::new()
                .h2(format!("{} {}", theme.icons.command, t(lang, "help.title")))
                .p(format!(
                    "Команда <code>{main_prefix}{}</code> есть в нескольких модулях:",
                    esc(&query)
                ));
            for entry in &owners {
                page = page.html(format!(
                    "<p><code>{}</code> — {}</p>",
                    esc(&entry.name),
                    esc(&entry.description)
                ));
            }
            return ctx.reply_page(page).await;
        }

        let hidden = ctx.account.hidden_modules();
        let mut page = Page::new()
            .h1(format!("{} hetor — {}", theme.brand, t(lang, "help.title")))
            .p(tf(lang, "help.intro", &[("prefix", &prefix)]));

        for module in ctx.registry.modules() {
            if !force && hidden.iter().any(|name| name == module.name()) {
                continue;
            }
            let commands: Vec<(String, String)> = ctx
                .registry
                .commands_of(module.name())
                .into_iter()
                .map(|command| {
                    (
                        format!("{main_prefix}{}", command.def.name),
                        t(lang, command.def.description_key),
                    )
                })
                .collect();
            if commands.is_empty() {
                continue;
            }
            page = page.details(
                format!(
                    "{} {} — {}",
                    theme.icons.module,
                    module.name(),
                    t(lang, module.description_key())
                ),
                false,
                vec![Block::Html(commands_block_html(&commands))],
            );
        }

        for module in heroku_mods::scan(&ctx.account) {
            let hidden_key = format!("py:{}", module.stem.to_lowercase());
            if !force && hidden.iter().any(|item| item == &hidden_key) {
                continue;
            }
            let commands: Vec<(String, String)> = module
                .commands
                .iter()
                .map(|command| (format!("{main_prefix}{}", command.name), command.description.clone()))
                .collect();
            if commands.is_empty() {
                continue;
            }
            page = page.details(
                format!(
                    " {} — Python-модуль{}",
                    module.name,
                    if module.disabled { " " } else { "" }
                ),
                false,
                vec![Block::Html(commands_block_html(&commands))],
            );
        }

        page = page
            .divider()
            .footer(tf(lang, "help.footer", &[("prefix", &prefix)]));

        ctx.reply_page(page).await
    }
}
