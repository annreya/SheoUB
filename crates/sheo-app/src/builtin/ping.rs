use std::time::Instant;

use async_trait::async_trait;
use sheo_core::util::{escape_html, heroku_uptime};
use sheo_core::Permission;

use crate::registry::{CommandContext, CommandDef, Module};

pub(crate) const DEFAULT_TEMPLATE: &str = "<tg-emoji emoji-id=5920515922505765329>⚡️</tg-emoji> <b>Отклик: </b><code>{ping}</code><b> мс</b>\n<tg-emoji emoji-id=5900104897885376843>🕓</tg-emoji> <b>Аптайм: </b><code>{uptime}</code>";

pub struct PingModule;

#[async_trait]
impl Module for PingModule {
    fn name(&self) -> &'static str {
        "ping"
    }

    fn description_key(&self) -> &'static str {
        "module.ping.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![CommandDef::new("ping", "cmd.ping.desc").permission(Permission::Everyone)]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let started = Instant::now();
        let store_value = |key: &str| -> Option<serde_json::Value> {
            ctx.account
                .store
                .lock()
                .ok()
                .and_then(|store| store.get::<serde_json::Value>(key))
        };
        let config_string = |key: &str| -> Option<String> {
            store_value(key).and_then(|value| match value {
                serde_json::Value::String(text) if !text.is_empty() => Some(text),
                _ => None,
            })
        };
        let config_bool = |key: &str, default: bool| -> bool {
            store_value(key)
                .and_then(|value| value.as_bool())
                .unwrap_or(default)
        };

        let ping_emoji = config_string("ping.ping_emoji").unwrap_or_else(|| "🪐".to_string());
        let template = config_string("ping.custom_message").unwrap_or_else(|| DEFAULT_TEMPLATE.to_string());
        let hint = config_string("ping.hint").unwrap_or_default();
        let banner_url = config_string("ping.banner_url").unwrap_or_default();
        let rich_mode = config_bool("ping.rich_mode", false);

        let mut initial = ctx.account.sanitize_text(ping_emoji);
        if initial.trim().is_empty() {
            initial = "…".to_string();
        }
        let (peer, target_id) = if ctx.outgoing && ctx.message_id > 0 {
            ctx.account
                .tg
                .edit_text(ctx.peer, ctx.message_id, initial)
                .await?;
            (ctx.peer, ctx.message_id)
        } else {
            let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
            let sent = ctx.account.tg.send_text(ctx.peer, initial, reply_to, false).await?;
            (ctx.peer, sent.id())
        };

        let ping = started.elapsed().as_secs_f64() * 1000.0;
        let ping_text = format!("{ping:.3}");
        let uptime = heroku_uptime(ctx.account.uptime().as_secs());
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "unknown".to_string());
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string());
        let platform = std::env::consts::OS;
        let ping_hint = if hint.is_empty() || rand::random_range(0..3) != 0 {
            String::new()
        } else {
            hint.clone()
        };
        let img = if rich_mode && !banner_url.is_empty() {
            format!("<img src=\"{}\"/>", escape_html(&banner_url))
        } else {
            String::new()
        };

        let values = [
            ("ping", ping_text.clone()),
            ("uptime", uptime),
            ("ping_hint", ping_hint),
            ("hostname", hostname),
            ("user", user),
            ("platform", platform.to_string()),
            ("img", img),
        ];
        let mut message = template;
        for (key, value) in &values {
            message = message.replace(&format!("{{{key}}}"), value);
        }
        // Double braces escape a literal brace in custom_message.
        message = message.replace("{{", "{").replace("}}", "}");
        let unknown = find_unknown_placeholder(&message, &values);
        if let Some(name) = unknown {
            let error = format!(
                "Ошибка в custom_message: <code>{} </code>. Чтобы вывести фигурную скобку, напишите её дважды: {{{{ }}}}",
                escape_html(&name)
            );
            let _ = ctx.account.tg.edit_html(peer, target_id, error).await;
            return Ok(());
        }

        if rich_mode {
            let rich = ctx
                .account
                .sanitize_html(format!("<p>{}</p>", message.replace("\r\n", "<br>").replace('\n', "<br>")));
            let fallback = ctx
                .account
                .sanitize_text(sheo_core::util::html_to_plain(&message));
            if ctx
                .account
                .tg
                .edit_rich(peer, target_id, rich, Some(fallback.clone()))
                .await
                .is_ok()
            {
                return Ok(());
            }
            let _ = ctx.account.tg.edit_html(peer, target_id, fallback).await;
            return Ok(());
        }

        let html = ctx.account.sanitize_html(message);
        if ctx.account.tg.edit_html(peer, target_id, html.clone()).await.is_err() {
            let fallback = ctx.account.sanitize_text(sheo_core::util::html_to_plain(&html));
            let _ = ctx.account.tg.edit_html(peer, target_id, fallback).await;
        }
        Ok(())
    }
}

fn find_unknown_placeholder(message: &str, values: &[(&str, String)]) -> Option<String> {
    let mut rest = message;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let end = after.find('}')?;
        let name = &after[..end];
        if name.is_empty() || name.contains('{') {
            rest = after;
            continue;
        }
        if !values.iter().any(|(key, _)| *key == name) {
            return Some(name.to_string());
        }
        rest = &after[end + 1..];
    }
    None
}
