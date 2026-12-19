//! Help: textual reference plus an interactive Bot API panel with module buttons.
//!
//! The interactive panel mirrors the reference userbot's inline forms: the account's inline
//! bot sends a message with inline-keyboard buttons, and the callback queries are handled
//! by [`handle_callback`]. Module card actions: send file (Heroku modules), hide/show in help,
//! enable/disable and unload (Heroku modules).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use sheo_core::util::truncate;
use sheo_core::{Permission, t, tf};
use sheo_ui::{Block, Button, Page};

use crate::botapi::{BotApi, esc, keyboard};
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
        "module.help.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("help", "cmd.help.desc")
                .aliases(&["h", "commands"])
                .permission(Permission::Everyone)
                .usage("<команда|модуль>"),
            CommandDef::new("helphide", "cmd.helphide.desc")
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
                let usage = command
                    .def
                    .usage
                    .map(|u| format!(" {u}"))
                    .unwrap_or_default();
                (
                    format!("{prefix}{}{usage}", command.def.name),
                    t(lang, command.def.description_key),
                )
            })
            .collect();
        out.push(ModEntry {
            key: format!("n:{}", module.name()),
            hidden_key: module.name().to_string(),
            name: module.name().to_string(),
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
            .map(|command| (format!("{prefix}{}", command.name), command.description.clone()))
            .collect();
        out.push(ModEntry {
            key: format!("py:{}", module.stem),
            hidden: hidden.iter().any(|item| item == &hidden_key),
            hidden_key,
            name: module.name.clone(),
            description: module.description.clone(),
            icon: "🐍".to_string(),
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

fn unloaded_count(account: &AccountRuntime) -> usize {
    let dir = heroku_mods::unloaded_dir(&account.paths.root);
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .path()
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map(str::to_lowercase)
                        .as_deref()
                        == Some("py")
                })
                .count()
        })
        .unwrap_or(0)
}

fn render_home(account: &AccountRuntime) -> (String, Value) {
    let lang = account.lang();
    let theme = account.theme();
    let entries = collect_modules(account);
    let hidden_count = entries.iter().filter(|entry| entry.hidden).count();
    let total_commands: usize = entries.iter().map(|entry| entry.commands.len()).sum();
    let mut text = format!(
        "{} <b>{}</b>\n<i>{}</i>\n\n{}",
        theme.icons.module,
        t(lang, "help.ui_title"),
        tf(
            lang,
            "help.ui_intro",
            &[
                ("modules", &entries.len().to_string()),
                ("hidden", &hidden_count.to_string()),
                ("commands", &total_commands.to_string()),
            ],
        ),
        t(lang, "help.ui_pick"),
    );
    let unloaded = unloaded_count(account);
    if unloaded > 0 {
        text.push_str(&format!(
            "\n\n<i>{}</i>",
            tf(lang, "help.ui_unloaded", &[("count", &unloaded.to_string())])
        ));
    }

    let columns: usize = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<u64>("help.columns"))
        .unwrap_or(2)
        .clamp(1, 3) as usize;
    let mut buttons: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            let mut marks = String::new();
            if entry.disabled {
                marks.push_str(" ⛔");
            }
            if entry.hidden {
                marks.push_str(" 👁");
            }
            (
                format!("{} {}{}", entry.icon, truncate(&entry.name, 24), marks),
                format!("h:m:{}", entry.key),
            )
        })
        .collect();
    let mut rows: Vec<Vec<(String, String)>> = Vec::new();
    while !buttons.is_empty() {
        let take = columns.min(buttons.len());
        rows.push(buttons.drain(..take).collect());
    }
    (text, keyboard(rows))
}

fn render_module(account: &AccountRuntime, key: &str) -> Option<(String, Value)> {
    let lang = account.lang();
    let entry = entry_by_key(account, key)?;
    let mut text = format!("{} <b>{}</b>\n", entry.icon, esc(&entry.name));
    if !entry.description.is_empty() {
        text.push_str(&format!("{}\n", esc(&entry.description)));
    }
    text.push('\n');
    text.push_str(&format!(
        "<i>{}:</i> {}\n",
        t(lang, "help.ui_type"),
        if entry.is_heroku() {
            t(lang, "help.ui_type_heroku")
        } else {
            t(lang, "help.ui_type_native")
        }
    ));
    let mut status = if entry.disabled {
        format!("⛔ {}", t(lang, "common.disabled"))
    } else {
        format!("✅ {}", t(lang, "common.enabled"))
    };
    if entry.hidden {
        status.push_str(&format!(" · 👁 {}", t(lang, "help.ui_hidden_mark")));
    }
    text.push_str(&format!("<i>{}:</i> {}\n\n", t(lang, "help.ui_status"), status));
    text.push_str(&format!("<b>{}:</b>\n", t(lang, "help.ui_commands")));
    if entry.commands.is_empty() {
        text.push_str(&format!("<i>{}</i>", t(lang, "help.ui_no_commands")));
    } else {
        for (command, description) in &entry.commands {
            let line = if description.is_empty() {
                format!("• <code>{}</code>", esc(command))
            } else {
                format!("• <code>{}</code> — {}", esc(command), esc(description))
            };
            if text.chars().count() + line.chars().count() > 3800 {
                text.push_str("\n<i>…</i>");
                break;
            }
            text.push_str(&line);
            text.push('\n');
        }
    }

    let key = entry.key.clone();
    let mut rows: Vec<Vec<(String, String)>> = Vec::new();
    rows.push(vec![
        (t(lang, "help.ui_back"), "h:home".to_string()),
        (t(lang, "help.ui_refresh"), format!("h:m:{key}")),
    ]);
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
    if entry.is_heroku() {
        rows.push(vec![
            (t(lang, "help.ui_file"), format!("h:f:{key}")),
            (hide_label, format!("h:h:{key}")),
        ]);
        rows.push(vec![
            (toggle_label, format!("h:t:{key}")),
            (t(lang, "help.ui_unload"), format!("h:u:{key}")),
        ]);
    } else {
        rows.push(vec![(hide_label, format!("h:h:{key}"))]);
        rows.push(vec![(toggle_label, format!("h:t:{key}"))]);
    }
    Some((text, keyboard(rows)))
}

async fn send_panel(account: &AccountRuntime, api: &BotApi) -> anyhow::Result<()> {
    let (text, markup) = render_home(account);
    api.send_message(account.id, &text, Some(markup)).await?;
    Ok(())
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

/// Handles a Bot API `callback_query` produced by the interactive help panel.
pub async fn handle_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    query: &Value,
) -> anyhow::Result<()> {
    let cb_id = query.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let data = query.get("data").and_then(Value::as_str).unwrap_or("").to_string();
    let from_id = query.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    let chat_id = query.pointer("/message/chat/id").and_then(Value::as_i64).unwrap_or(0);
    let message_id = query
        .pointer("/message/message_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let lang = account.lang();
    if from_id != account.id || chat_id == 0 || message_id == 0 {
        api.answer_callback(&cb_id, &t(lang, "help.toast_owner_only"), true)
            .await;
        return Ok(());
    }

    if data == "h:home" {
        let (text, markup) = render_home(account);
        api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }

    let mut parts = data.splitn(3, ':');
    let action = parts.next().unwrap_or("");
    let kind = parts.next().unwrap_or("");
    let key = parts.next().unwrap_or("");
    if action != "h" {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }

    match kind {
        "m" => {
            match render_module(account, key) {
                Some((text, markup)) => {
                    api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
                }
                None => {
                    let (text, markup) = render_home(account);
                    api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
                }
            }
            api.answer_callback(&cb_id, "", false).await;
        }
        "h" => {
            let Some(entry) = entry_by_key(account, key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            let hidden = toggle_hidden(account, &entry.hidden_key)?;
            let toast = t(
                lang,
                if hidden { "help.toast_hidden" } else { "help.toast_shown" },
            );
            if let Some((text, markup)) = render_module(account, key) {
                api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
            }
            api.answer_callback(&cb_id, &toast, false).await;
        }
        "t" => {
            let Some(entry) = entry_by_key(account, key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            let disabled = toggle_module_disabled(account, &entry)?;
            let toast = t(
                lang,
                if disabled { "help.toast_disabled" } else { "help.toast_enabled" },
            );
            if let Some((text, markup)) = render_module(account, key) {
                api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
            }
            api.answer_callback(&cb_id, &toast, false).await;
        }
        "f" => {
            let Some(entry) = entry_by_key(account, key) else {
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
                match std::fs::read(&module.file) {
                    Ok(bytes) => {
                        let caption =
                            tf(lang, "help.ui_file_caption", &[("name", &esc(&module.name))]);
                        match api.send_document(chat_id, &file_name, bytes, &caption).await {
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
                    }
                    Err(err) => {
                        let toast =
                            tf(lang, "help.toast_file_failed", &[("error", &err.to_string())]);
                        api.answer_callback(&cb_id, &toast, true).await;
                    }
                }
            } else {
                api.answer_callback(&cb_id, &t(lang, "help.toast_native_file"), true)
                    .await;
            }
        }
        "u" => {
            let Some(entry) = entry_by_key(account, key) else {
                api.answer_callback(&cb_id, "", false).await;
                return Ok(());
            };
            if let Some(module) = &entry.heroku {
                match unload_heroku_module(account, module) {
                    Ok(()) => {
                        let (text, markup) = render_home(account);
                        api.edit_message(chat_id, message_id, &text, Some(markup)).await?;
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

impl HelpModule {
    async fn support(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "help.support_title")))
            .p(t(lang, "help.support_text"))
            .buttons(vec![vec![
                Button::url("GitHub", "https://github.com/annreya/SheoUB"),
                Button::url(t(lang, "help.support_issues"), "https://github.com/annreya/SheoUB/issues"),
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
        let force = tokens
            .iter()
            .any(|token| matches!(*token, "-f" | "-c" | "-l"));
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
            // Interactive panel in the chat with the inline bot when it is running.
            if let Some(api) = ctx.account.bot_api() {
                if send_panel(&ctx.account, &api).await.is_ok() {
                    let bot = ctx
                        .account
                        .config
                        .read()
                        .ok()
                        .and_then(|cfg| cfg.inline_bot.username.clone())
                        .unwrap_or_default();
                    let hint = if bot.is_empty() {
                        t(lang, "help.panel_sent_plain")
                    } else {
                        tf(lang, "help.panel_sent", &[("bot", &format!("@{bot}"))])
                    };
                    let page = Page::new()
                        .h2(format!("{} {}", theme.icons.module, t(lang, "help.title")))
                        .p(hint);
                    return ctx.reply_page(page).await;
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
                        let usage = command
                            .def
                            .usage
                            .map(|u| format!(" {u}"))
                            .unwrap_or_default();
                        (
                            format!("{main_prefix}{}{usage}", command.def.name),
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
                module.name.eq_ignore_ascii_case(&query) || module.stem.eq_ignore_ascii_case(&query)
            }) {
                let commands: Vec<(String, String)> = module
                    .commands
                    .iter()
                    .map(|command| {
                        (format!("{main_prefix}{}", command.name), command.description.clone())
                    })
                    .collect();
                let mut page = Page::new()
                    .h2(format!("🐍 {} — Heroku-модуль", module.name))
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
                return ctx.reply_page(page).await;
            }

            let Some(command) = ctx.registry.find(&query) else {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.warn, t(lang, "help.not_found_title")))
                    .p(tf(lang, "help.not_found", &[("name", &query)]));
                return ctx.reply_page(page).await;
            };

            let rows = vec![
                vec![t(lang, "help.module"), command.module.name().to_string()],
                vec![
                    t(lang, "help.permission"),
                    t(lang, &format!("perm.{}", command.def.permission.label())),
                ],
            ];
            let mut details_html = format!(
                "<p><code>{main_prefix}{}{}</code></p>",
                esc(command.def.name),
                command
                    .def
                    .usage
                    .map(|usage| format!(" {}", esc(usage)))
                    .unwrap_or_default()
            );
            if !command.def.aliases.is_empty() {
                let aliases = command
                    .def
                    .aliases
                    .iter()
                    .map(|alias| format!("<code>{main_prefix}{}</code>", esc(alias)))
                    .collect::<Vec<_>>()
                    .join(", ");
                details_html.push_str(&format!(
                    "<p>{}: {aliases}</p>",
                    esc(&t(lang, "help.aliases"))
                ));
            }

            let mut page = Page::new()
                .h2(format!("{} {}", theme.icons.command, t(lang, command.def.description_key)))
                .p(t(lang, command.def.description_key))
                .table(vec![t(lang, "help.field"), t(lang, "help.value")], rows)
                .html(details_html);

            let module_commands = ctx.registry.commands_of(command.module.name());
            if module_commands.len() > 1 {
                let items: Vec<(String, String)> = module_commands
                    .into_iter()
                    .filter(|other| other.def.name != command.def.name)
                    .map(|other| {
                        (
                            format!("{main_prefix}{}", other.def.name),
                            t(lang, other.def.description_key),
                        )
                    })
                    .collect();
                if !items.is_empty() {
                    page = page.details(
                        format!("{} {}", theme.icons.module, command.module.name()),
                        false,
                        vec![Block::Html(commands_block_html(&items))],
                    );
                }
            }
            return ctx.reply_page(page).await;
        }

        let hidden = ctx.account.hidden_modules();
        let mut page = Page::new()
            .h1(format!("{} SheoUB — {}", theme.brand, t(lang, "help.title")))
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
                    let usage = command
                        .def
                        .usage
                        .map(|u| format!(" {u}"))
                        .unwrap_or_default();
                    (
                        format!("{main_prefix}{}{usage}", command.def.name),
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
                    "🐍 {} — Heroku-модуль{}",
                    module.name,
                    if module.disabled { " ⛔" } else { "" }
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
