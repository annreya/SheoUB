//! `.logs` and `.clearlogs` ported from the reference userbot's test module.

use async_trait::async_trait;
use sheo_core::util::{apply_template, escape_html, fill_placeholders};
use sheo_core::{Lang, Permission, t};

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


async fn send_log_entries(
    account: &crate::runtime::AccountRuntime,
    peer: sheo_tl::PeerRef,
    reply_to: Option<i32>,
    entries: &[log_buffer::LogEntry],
) -> anyhow::Result<()> {
    let mut pending = String::new();
    for entry in entries {
        let is_error = entry.weight >= 40 || entry.message.contains("Traceback");
        if is_error {
            if !pending.is_empty() {
                send_code_chunks(account, peer, reply_to, &pending).await?;
                pending.clear();
            }
            let target = escape_html(&entry.target);
            let message = escape_html(&entry.message).replace('\n', "\n");
            let html = format!(
                "<p><b>{target}</b></p>\n<p><b>Source:</b> <code>{target}</code></p>\n<p><b>Error:</b></p>\n<pre><code class=\"language-python\">{message}</code></pre>\n<blockquote expandable><b>Full traceback</b>\n<pre><code class=\"language-python\">{message}</code></pre></blockquote>"
            );
            account.tg.send_html(peer, account.sanitize_html(html), reply_to, true).await?;
        } else {
            pending.push_str(&entry.format_line());
            pending.push('\n');
        }
    }
    if !pending.is_empty() {
        send_code_chunks(account, peer, reply_to, &pending).await?;
    }
    Ok(())
}

async fn send_code_chunks(
    account: &crate::runtime::AccountRuntime,
    peer: sheo_tl::PeerRef,
    reply_to: Option<i32>,
    logs: &str,
) -> anyhow::Result<()> {
    let chunks: Vec<String> = logs
        .chars()
        .collect::<Vec<_>>()
        .chunks(3500)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect();
    for chunk in chunks {
        let html = format!("<code>{}</code>", escape_html(&chunk));
        account.tg.send_html(peer, account.sanitize_html(html), reply_to, true).await?;
    }
    Ok(())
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

        match crate::forums::logs_topic(&ctx.account).await {
            Ok((topic_peer, topic_id)) => {
                send_log_entries(&ctx.account, topic_peer, Some(topic_id), &entries).await?;
                let confirmation = ctx.account.sanitize_text(hk_test(lang, "logs_sent_topic"));
                let html = format!("<p>{}</p>", escape_html(&confirmation));
                ctx.account.answer_html(ctx, html, true).await?;
            }
            Err(err) => {
                tracing::warn!("logs: cannot use service forum topic, falling back to chat: {err:#}");
                let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
                send_log_entries(&ctx.account, ctx.peer, reply_to, &entries).await?;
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
