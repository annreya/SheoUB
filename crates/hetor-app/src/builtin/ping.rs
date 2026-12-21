use std::time::Instant;

use hetor_core::util::{escape_html, fill_placeholders, heroku_uptime};
use hetor_core::t;

use crate::registry::CommandContext;

pub(crate) const DEFAULT_TEMPLATE: &str = "<blockquote>┌\n├ <b>𝙿𝚒𝚗𝚐:</b> <code>{ping}</code> мс\n└</blockquote>\n<blockquote>┌\n├ <b>𝚄𝚙𝚝𝚒𝚖𝚎:</b> <code>{uptime}</code>\n└</blockquote>";

async fn prepare_placeholder(
    ctx: &CommandContext,
    initial: &str,
) -> anyhow::Result<(hetor_tl::PeerRef, i32)> {
    if ctx.outgoing && ctx.message_id > 0 {
        ctx.account
            .tg
            .edit_text(ctx.peer, ctx.message_id, initial.to_string())
            .await?;
        Ok((ctx.peer, ctx.message_id))
    } else {
        let reply_to = ctx.reply_target();
        let sent = ctx.account.tg.send_text(ctx.peer, initial.to_string(), reply_to, false).await?;
        Ok((ctx.peer, sent.id()))
    }
}

fn is_block_markup(message: &str) -> bool {
    ["<blockquote", "<pre", "<table", "<figure", "<h1", "<h2", "<h3", "<ul", "<ol"]
        .iter()
        .any(|tag| message.contains(tag))
}

async fn finish(
    ctx: &CommandContext,
    peer: hetor_tl::PeerRef,
    target_id: i32,
    message: String,
    title: &str,
) -> anyhow::Result<()> {
    let body = message.replace("\r\n", "<br>").replace('\n', "<br>");
    let block = if is_block_markup(&message) {
        body
    } else {
        format!("<p>{body}</p>")
    };
    let rich = ctx.account.sanitize_html(block);
    let fallback = ctx
        .account
        .sanitize_text(hetor_core::util::html_to_plain(&message));
    let (rich, fallback) = ctx.account.filter_grep(ctx, rich, fallback);
    let has_media = rich.contains("<img") || rich.contains("<figure");
    if !has_media {
        if ctx.account.tg.edit_html(peer, target_id, rich.clone()).await.is_ok() {
            return Ok(());
        }
    }
    if ctx.account.is_premium()
        && ctx
            .account
            .tg
            .edit_rich(peer, target_id, rich.clone(), Some(fallback.clone()))
            .await
            .is_ok()
    {
        return Ok(());
    }
    if ctx.account.bot_api().is_some() {
        let plain = hetor_core::util::html_to_plain(&rich);
        let desc = plain.lines().next().unwrap_or(title).to_string();
        if crate::inline_panel::send_article(
            &ctx.account,
            ctx.peer,
            ctx.chat_id,
            title,
            &hetor_core::util::truncate(&desc, 120),
            rich.clone(),
            ctx.reply_target(),
            ctx.topic_id,
        )
        .await
        .is_ok()
        {
            let _ = ctx.account.tg.delete_message(peer, target_id).await;
            return Ok(());
        }
    }
    let html = ctx.account.sanitize_html(message);
    if ctx.account.tg.edit_html(peer, target_id, html.clone()).await.is_err() {
        let fallback = ctx.account.sanitize_text(hetor_core::util::html_to_plain(&html));
        let _ = ctx.account.tg.edit_html(peer, target_id, fallback).await;
    }
    Ok(())
}

/// Port of Heroku `test.py::ping`.
pub async fn run(ctx: &CommandContext) -> anyhow::Result<()> {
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
    let ping_emoji = config_string("test.ping_emoji").unwrap_or_else(|| "".to_string());
    let template = config_string("test.custom_message").unwrap_or_else(|| DEFAULT_TEMPLATE.to_string());
    let hint = config_string("test.hint").unwrap_or_default();
    let banner_url = config_string("test.banner_url").unwrap_or_default();

    let mut initial = ctx.account.sanitize_text(ping_emoji);
    if initial.trim().is_empty() {
        initial = "…".to_string();
    }
    let (peer, target_id) = prepare_placeholder(ctx, &initial).await?;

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
    let img = if !banner_url.is_empty() {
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
    message = message.replace("{{", "{").replace("}}", "}");
    let unknown = find_unknown_placeholder(&message, &values);
    if let Some(name) = unknown {
        let error = fill_placeholders(
            &t(ctx.lang, "hk.test.custom_message_error"),
            &[&escape_html(&name)],
        );
        let _ = ctx.account.tg.edit_html(peer, target_id, ctx.account.sanitize_html(error)).await;
        return Ok(());
    }
    finish(ctx, peer, target_id, message, "Ping").await
}

/// `.uptime`: shows how long the userbot has been running.
pub async fn run_uptime(ctx: &CommandContext) -> anyhow::Result<()> {
    let (peer, target_id) = prepare_placeholder(ctx, "…").await?;
    let uptime = heroku_uptime(ctx.account.uptime().as_secs());
    let message = format!(
        "<blockquote>┌\n├ <b>𝚄𝚙𝚝𝚒𝚖𝚎:</b> <code>{}</code>\n└</blockquote>",
        escape_html(&uptime)
    );
    finish(ctx, peer, target_id, message, "Uptime").await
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
