//! `.logs` and `.clearlogs` ported from the reference userbot's test module.

use async_trait::async_trait;
use hetor_core::util::{apply_template, escape_html, fill_placeholders};
use hetor_core::{Lang, Permission, t};

use crate::heroku_mods;
use crate::log_buffer;
use crate::registry::{CommandContext, CommandDef, Module};

const LEVEL_NAMES: [&str; 7] = [
    "critical",
    "error",
    "warning",
    "info",
    "debug",
    "all",
    "notset",
];

pub struct TestModule;

#[async_trait]
impl Module for TestModule {
    fn name(&self) -> &'static str {
        "test"
    }

    fn description_key(&self) -> &'static str {
        "hk.test._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("ping", "hk.test._cmd_doc_ping").permission(Permission::Owner).usage(""),
            CommandDef::new("uptime", "hk.test._cmd_doc_uptime").permission(Permission::Owner).usage(""),
            CommandDef::new("logs", "hk.test._cmd_doc_logs")
                .permission(Permission::Owner)
                .usage("[уровень] [модуль ...] [-f]"),
            CommandDef::new("clearlogs", "hk.test._cmd_doc_clearlogs").permission(Permission::Owner),
            CommandDef::new("suspend", "hk.test._cmd_doc_suspend")
                .permission(Permission::Owner)
                .usage("<секунды>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ping" => crate::builtin::ping::run(ctx).await,
            "uptime" => crate::builtin::ping::run_uptime(ctx).await,
            "logs" => self.logs(ctx).await,
            "clearlogs" => self.clear_logs(ctx).await,
            "suspend" => self.suspend(ctx).await,
            _ => Ok(()),
        }
    }
}

fn hk_test(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.test.{key}"))
}

fn is_numeric(token: &str) -> bool {
    !token.is_empty()
        && token
            .trim_start_matches('-')
            .chars()
            .all(|c| c.is_ascii_digit())
        && token.trim_start_matches('-').chars().count() > 0
}

fn level_display_name(level: i64) -> String {
    match level {
        50 => "CRITICAL".to_string(),
        40 => "ERROR".to_string(),
        30 => "WARNING".to_string(),
        20 => "INFO".to_string(),
        10 => "DEBUG".to_string(),
        0 | 5 => "NOTSET".to_string(),
        other => other.to_string(),
    }
}


fn split_error_message(message: &str) -> (String, String) {
    let cleaned = message.trim();
    if cleaned.is_empty() {
        return (String::new(), String::new());
    }
    if let Some((head, tail)) = cleaned.split_once('\n') {
        if head.contains("Traceback") {
            let last = tail.lines().last().unwrap_or(head).trim().to_string();
            return (last, cleaned.to_string());
        }
        return (head.trim().to_string(), tail.trim().to_string());
    }
    if let Some((head, tail)) = cleaned.split_once(": ") {
        return (head.trim().to_string(), tail.trim().to_string());
    }
    (cleaned.to_string(), cleaned.to_string())
}

fn error_log_html(entry: &log_buffer::LogEntry) -> (String, String) {
    let target = entry.target.as_str();
    let function = target.rsplit("::").next().unwrap_or(target);
    let file = entry.file.replace('\\', "/");
    let file = file
        .rsplitn(3, '/')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("/");
    let source = if entry.line > 0 && !file.is_empty() {
        format!("{file}:{}", entry.line)
    } else if !file.is_empty() {
        file
    } else {
        target.to_string()
    };
    let (message_text, error_text) = split_error_message(&entry.message);
    let token = format!("{:032x}", rand::random::<u128>());
    let buttons = crate::botapi::rich_button_row(&[(
        "Full traceback".to_string(),
        format!("log:{token}"),
    )]);
    let html = format!(
        "<blockquote expandable><b>Source:</b> <code>{}</code> in <code>{}</code>\n<b>Error:</b>\n<pre><code class=\"language-python\">{}</code></pre>\n<b>Message:</b> <code>{}</code></blockquote>\n{}",
        escape_html(&source),
        escape_html(function),
        escape_html(&error_text),
        escape_html(&message_text),
        buttons,
    );
    (html, token)
}

async fn send_log_entries(
    account: &crate::runtime::AccountRuntime,
    peer: hetor_tl::PeerRef,
    reply_to: Option<i32>,
    topic_id: Option<i32>,
    header: &str,
    entries: &[log_buffer::LogEntry],
) -> anyhow::Result<()> {
    let bot_ctx = if topic_id.is_some() {
        match (account.bot_api(), topic_id) {
            (Some(api), Some(topic_id)) => match crate::forums::ensure_bot_member(account).await {
                Ok(channel_id) => Some((api, crate::forums::bot_chat_id(channel_id), i64::from(topic_id))),
                Err(err) => {
                    tracing::warn!("logs: cannot invite inline bot to service channel: {err:#}");
                    None
                }
            },
            _ => None,
        }
    } else {
        None
    };
    let mut pending = String::new();
    let mut header_sent = false;
    let mut last_group: Option<(String, String)> = None;
    for entry in entries {
        let is_error = entry.weight >= 40 || entry.message.contains("Traceback");
        if is_error {
            if !pending.is_empty() {
                send_code_chunks(account, peer, reply_to, &bot_ctx, &pending, header, &mut header_sent).await?;
                pending.clear();
                last_group = None;
            }
            let (html, token) = error_log_html(entry);
            if let Ok(mut store) = account.store.lock() {
                let _ = store.set(&format!("logs.traceback.{token}"), &entry.message);
                let _ = store.save();
            }
            let mut sent = false;
            if let Some((api, chat_id, tid)) = &bot_ctx {
                match api
                    .send_rich_message_topic_raw(*chat_id, Some(*tid), &html)
                    .await
                {
                    Ok(_) => sent = true,
                    Err(err) => tracing::warn!("logs: Bot API error message failed: {err:#}"),
                }
            }
            if !sent {
                account
                    .tg
                    .send_html(peer, account.sanitize_html(html), reply_to, true)
                    .await?;
            }
        } else {
            pending.push_str(&entry.format_grouped(&mut last_group));
        }
    }
    if !pending.is_empty() {
        send_code_chunks(account, peer, reply_to, &bot_ctx, &pending, header, &mut header_sent).await?;
    }
    Ok(())
}

async fn send_code_chunks(
    account: &crate::runtime::AccountRuntime,
    peer: hetor_tl::PeerRef,
    reply_to: Option<i32>,
    bot_ctx: &Option<(std::sync::Arc<crate::botapi::BotApi>, i64, i64)>,
    logs: &str,
    header: &str,
    header_sent: &mut bool,
) -> anyhow::Result<()> {
    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in logs.lines() {
        if !current.is_empty() && current.chars().count() + line.chars().count() + 1 > 3300 {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    for chunk in chunks {
        let prefix = if !*header_sent && !header.trim().is_empty() {
            *header_sent = true;
            format!("{header}\n")
        } else {
            String::new()
        };
        let html = format!(
            "{prefix}<pre><code class=\"language-log\">{}</code></pre>",
            escape_html(&chunk)
        );
        if let Some((api, chat_id, tid)) = bot_ctx {
            if api
                .send_rich_message_topic_raw(*chat_id, Some(*tid), &html)
                .await
                .is_ok()
            {
                continue;
            }
        }
        let fallback = format!("<pre>{}</pre>", escape_html(&chunk));
        account
            .tg
            .send_html(peer, account.sanitize_html(fallback), reply_to, true)
            .await?;
    }
    Ok(())
}

pub async fn handle_traceback_callback(
    account: &crate::runtime::AccountRuntime,
    api: &std::sync::Arc<crate::botapi::BotApi>,
    cb_id: &str,
    token: &str,
    chat_id: Option<i64>,
    thread_id: Option<i64>,
) -> bool {
    let key = format!("logs.traceback.{token}");
    let text = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(&key));
    let Some(text) = text else {
        return false;
    };
    if let Some(chat_id) = chat_id {
        let html = format!(
            "<blockquote expandable><pre><code class=\"language-python\">{}</code></pre></blockquote>",
            escape_html(&text)
        );
        let _ = api
            .send_rich_message_topic_raw(chat_id, thread_id, &html)
            .await;
        api.answer_callback(cb_id, "", false).await;
    } else {
        api.answer_callback(cb_id, "Full traceback", true).await;
    }
    true
}

impl TestModule {
    async fn logs(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let tokens: Vec<&str> = ctx.args.split_whitespace().collect();
        let mut force = false;
        let mut rest: Vec<&str> = Vec::new();
        for token in tokens {
            if token == "-f" || token == "--force" {
                force = true;
            } else {
                rest.push(token);
            }
        }

        let mut level_tokens: Vec<&str> = Vec::new();
        let mut raw_modules: Vec<&str> = Vec::new();
        for token in rest {
            let lower = token.to_lowercase();
            if is_numeric(token) || LEVEL_NAMES.contains(&lower.as_str()) {
                level_tokens.push(token);
            } else {
                raw_modules.push(token);
            }
        }

        let level = level_tokens.first().and_then(|token| {
            token.parse::<i64>().ok().or_else(|| {
                match token.to_lowercase().as_str() {
                    "critical" => Some(50),
                    "error" => Some(40),
                    "warning" => Some(30),
                    "info" => Some(20),
                    "debug" => Some(10),
                    "all" | "notset" => Some(0),
                    _ => None,
                }
            })
        });

        let mut needles: Vec<String> = Vec::new();
        let mut mod_names: Vec<String> = Vec::new();
        for raw_name in &raw_modules {
            let lower = raw_name.to_lowercase();
            let found = if let Some(module) = ctx.registry.module_by_name(&lower) {
                Some((
                    module.name().to_string(),
                    vec![module.name().to_string()],
                ))
            } else {
                heroku_mods::scan(&ctx.account)
                    .into_iter()
                    .find(|module| {
                        module.name.eq_ignore_ascii_case(&lower)
                            || module.stem.eq_ignore_ascii_case(&lower)
                            || module.class_name.eq_ignore_ascii_case(&lower)
                    })
                    .map(|module| {
                        (
                            module.name.clone(),
                            vec![
                                module.name.clone(),
                                module.stem.clone(),
                                module.class_name.clone(),
                            ],
                        )
                    })
            };
            match found {
                Some((canonical, names)) => {
                    mod_names.push(canonical);
                    for name in names {
                        let needle = name.to_lowercase();
                        if !needle.is_empty() && !needles.contains(&needle) {
                            needles.push(needle);
                        }
                    }
                }
                None => {
                    let html = fill_placeholders(
                        &hk_test(lang, "bad_module"),
                        &[&escape_html(raw_name)],
                    );
                    return ctx.account.answer_html(ctx, html, true).await;
                }
            }
        }

        let Some(level) = level else {
            let html = apply_template(
                &hk_test(lang, "set_loglevel"),
                &[("prefix", &escape_html(&prefix))],
            );
            return ctx.account.answer_html(ctx, html, true).await;
        };
        let named_level = level_display_name(level);
        let mods_suffix: String = raw_modules
            .iter()
            .map(|name| format!(" {name}"))
            .collect();

        if level < 30 && !force {
            let template = hk_test(lang, "confidential_text").replace("{0}", &named_level);
            let html = apply_template(
                &template,
                &[
                    ("prefix", &escape_html(&prefix)),
                    ("mods", &escape_html(&mods_suffix)),
                ],
            );
            return ctx.account.answer_html(ctx, html, true).await;
        }

        let threshold = level;
        let entries: Vec<log_buffer::LogEntry> = log_buffer::snapshot()
            .into_iter()
            .filter(|entry| {
                if i64::from(entry.weight) < threshold {
                    return false;
                }
                if needles.is_empty() {
                    return true;
                }
                let target = entry.target.to_lowercase();
                let message = entry.message.to_lowercase();
                needles
                    .iter()
                    .any(|needle| target.contains(needle) || message.contains(needle))
            })
            .collect();

        if entries.is_empty() {
            let html = fill_placeholders(
                &hk_test(lang, "no_logs"),
                &[&escape_html(&named_level)],
            );
            return ctx.account.answer_html(ctx, html, true).await;
        }

        let version = env!("CARGO_PKG_VERSION");
        let mut version_parts = version.split('.');
        let v0 = version_parts.next().unwrap_or("0");
        let v1 = version_parts.next().unwrap_or("0");
        let v2 = version_parts.next().unwrap_or("0");
        let mut header = hk_test(lang, "logs_caption");
        for value in [&named_level, &v0.to_string(), &v1.to_string(), &v2.to_string(), &mods_suffix] {
            header = header.replacen("{}", value, 1);
        }
        match crate::forums::logs_topic(&ctx.account).await {
            Ok((topic_peer, topic_id)) => {
                send_log_entries(&ctx.account, topic_peer, Some(topic_id), Some(topic_id), &header, &entries).await?;
                let confirmation = ctx.account.sanitize_text(hk_test(lang, "logs_sent_topic"));
                let html = format!("<p>{}</p>", escape_html(&confirmation));
                ctx.account.answer_html(ctx, html, true).await?;
            }
            Err(err) => {
                tracing::warn!("logs: cannot use service forum topic, falling back to chat: {err:#}");
                let reply_to = ctx.reply_target();
                send_log_entries(&ctx.account, ctx.peer, reply_to, None, &header, &entries).await?;
            }
        }
        Ok(())
    }

    async fn clear_logs(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        log_buffer::clear();
        let html = hk_test(ctx.lang, "logs_cleared");
        ctx.account.answer_html(ctx, html, true).await
    }

    async fn suspend(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let invalid = apply_template(
            &hk_test(lang, "suspend_invalid_time"),
            &[("prefix", &escape_html(&ctx.account.prefix()))],
        );
        let raw = ctx.args.trim();
        let Ok(seconds) = raw.parse::<f64>() else {
            return ctx.account.answer_html(ctx, invalid, true).await;
        };
        if !(0.0..=3_153_600_000.0).contains(&seconds) {
            return ctx.account.answer_html(ctx, invalid, true).await;
        }
        let formatted = if seconds.fract() == 0.0 {
            format!("{}", seconds as i64)
        } else {
            format!("{seconds}")
        };
        let html = fill_placeholders(&hk_test(lang, "suspended"), &[&escape_html(&formatted)]);
        ctx.account.answer_html(ctx, html, true).await?;
        if seconds > 0.0 {
            tokio::time::sleep(std::time::Duration::from_secs_f64(seconds)).await;
        }
        let html = hk_test(lang, "unsuspended");
        ctx.account.answer_html(ctx, html, true).await
    }
}
