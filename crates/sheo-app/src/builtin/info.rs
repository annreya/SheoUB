//! Port of Heroku `heroku_info.py`.

use std::time::Instant;

use async_trait::async_trait;
use sheo_core::util::{escape_attr, escape_html, heroku_uptime, html_to_plain};
use sheo_core::{Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

const DEFAULT_BANNER: &str = "https://raw.githubusercontent.com/annreya/SheoUB/main/assets/sheoub-banner.jpg";
const DEFAULT_BANNER_BYTES: &[u8] = include_bytes!("../../../../assets/sheoub-banner.jpg");

pub struct InfoModule;

#[async_trait]
impl Module for InfoModule {
    fn name(&self) -> &'static str {
        "info"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_info._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("info", "hk.heroku_info._cmd_doc_info")
                .permission(Permission::Everyone),
            CommandDef::new("ubinfo", "hk.heroku_info._cmd_doc_ubinfo")
                .permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ubinfo" => self.ubinfo(ctx).await,
            "info" => self.info(ctx).await,
            _ => Ok(()),
        }
    }
}

fn store_string(account: &crate::runtime::AccountRuntime, key: &str) -> Option<String> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(key))
}

fn store_bool(account: &crate::runtime::AccountRuntime, key: &str, default: bool) -> bool {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
        .unwrap_or(default)
}

fn os_name() -> String {
    match std::env::consts::OS {
        "windows" => "Windows".to_string(),
        "macos" => "macOS".to_string(),
        "linux" => "Linux".to_string(),
        other => other.to_string(),
    }
}

fn platform_emoji(platform: bool) -> String {
    match std::env::consts::OS {
        "windows" => {
            if platform {
                "<tg-emoji emoji-id=5469825590884310445>💻</tg-emoji>".to_string()
            } else {
                "💻".to_string()
            }
        }
        "linux" => "🐧".to_string(),
        "macos" => "🍏".to_string(),
        "android" => "📱".to_string(),
        "ios" => "📱".to_string(),
        _ => "🪐".to_string(),
    }
}

async fn fetch_banner_bytes(
    account: &crate::runtime::AccountRuntime,
    url: &str,
) -> Option<Vec<u8>> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    if url == DEFAULT_BANNER {
        return Some(DEFAULT_BANNER_BYTES.to_vec());
    }
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20));
    if let Ok(proxy) = account.config.read().map(|cfg| cfg.proxy_url.clone()) {
        if let Some(proxy) = proxy.filter(|value| !value.trim().is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy.trim()) {
                builder = builder.proxy(proxy);
            }
        }
    }
    let client = builder.build().ok()?;
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?.to_vec();
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return None;
    }
    Some(bytes)
}

/// Sends the info card as a rich message (with an attached banner photo when possible) or as
/// plain HTML; the outgoing message is always quoted through `reply_to`.
async fn send_info_html(
    ctx: &CommandContext,
    html: String,
    rich: bool,
    photo: Option<Vec<u8>>,
    banner_url: &str,
) -> anyhow::Result<()> {
    let account = &ctx.account;
    let html = account.sanitize_html(html);
    let fallback = account.sanitize_text(html_to_plain(&html));
    let reply_to = if ctx.message_id > 0 {
        Some(ctx.message_id)
    } else {
        None
    };
    let external = if html.contains("tg://photo?id=banner") {
        html.replace(
            "tg://photo?id=banner",
            &escape_attr(banner_url.trim()),
        )
    } else {
        html.clone()
    };
    if rich {
        if let Some(bytes) = photo {
            match account
                .tg
                .send_photo_html(ctx.peer, &bytes, external.clone(), reply_to)
                .await
            {
                Ok(_) => return Ok(()),
                Err(err) => tracing::warn!("info: photo send failed: {err:#}"),
            }
        }
        let has_media = external.contains("<img") || external.contains("<figure");
        if account.bot_api().is_some() {
            let rich_html = if has_media {
                sheo_tl::strip_media_tags(&external)
            } else {
                external.clone()
            };
            if !rich_html.trim().is_empty() {
                let plain = html_to_plain(&rich_html);
                let mut lines = plain.lines().filter(|line| !line.trim().is_empty());
                let title = lines.next().unwrap_or("SheoUB").to_string();
                let description = lines.next().unwrap_or("SheoUB").to_string();
                if crate::inline_panel::send_article(
                    account,
                    ctx.peer,
                    ctx.chat_id,
                    &sheo_core::util::truncate(&title, 80),
                    &sheo_core::util::truncate(&description, 120),
                    rich_html,
                )
                .await
                .is_ok()
                {
                    return Ok(());
                }
            }
        }
        match account
            .tg
            .send_rich(ctx.peer, external.clone(), fallback.clone(), reply_to, false)
            .await
        {
            Ok(_) => return Ok(()),
            Err(err) => tracing::warn!("info: rich send failed: {err:#}"),
        }
    }
    match account
        .tg
        .send_html(ctx.peer, external.clone(), reply_to, false)
        .await
    {
        Ok(_) => return Ok(()),
        Err(err) => tracing::warn!("info: html send failed: {err:#}"),
    }
    account
        .tg
        .send_text(ctx.peer, fallback, reply_to, false)
        .await?;
    Ok(())
}

impl InfoModule {
    async fn ubinfo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let account = &ctx.account;
        let rich_mode = store_bool(account, "info.rich_mode", true);
        let banner = store_string(account, "info.banner_url")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BANNER.to_string());
        let text = t(lang, "hk.heroku_info.desc");
        if !rich_mode {
            return send_info_html(ctx, text, false, None, &banner).await;
        }
        let mut html = String::new();
        if !banner.trim().is_empty() {
            html.push_str("<figure><img src=\"tg://photo?id=banner\"/></figure>\n");
        }
        let paragraphs: Vec<String> = text
            .split("\n\n")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| format!("<p>{}</p>", part.replace('\n', "<br>")))
            .collect();
        html.push_str(&paragraphs.join("\n"));
        let photo = if banner.trim().is_empty() {
            None
        } else {
            fetch_banner_bytes(account, &banner).await
        };
        send_info_html(ctx, html, true, photo, &banner).await
    }

    async fn info(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let start = Instant::now();
        let lang = ctx.lang;
        let account = &ctx.account;
        let rich_mode = store_bool(account, "info.rich_mode", true);
        let banner_url = store_string(account, "info.banner_url")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BANNER.to_string());
        let custom_message = store_string(account, "info.custom_message")
            .filter(|value| !value.trim().is_empty() && !value.trim().eq_ignore_ascii_case("none"));
        let template = custom_message.clone().unwrap_or_else(|| {
            t(
                lang,
                if rich_mode {
                    "hk.heroku_info.rich_info_message"
                } else {
                    "hk.heroku_info.info_message"
                },
            )
        });
        let ping_emoji = store_string(account, "info.ping_emoji").unwrap_or_else(|| "🪐".to_string());
        if custom_message
            .as_deref()
            .map(|value| value.contains("{ping}"))
            .unwrap_or(false)
        {
            let initial = {
                let cleaned = account.sanitize_text(ping_emoji);
                if cleaned.trim().is_empty() { "…".to_string() } else { cleaned }
            };
            if ctx.outgoing && ctx.message_id > 0 {
                let _ = account.tg.edit_text(ctx.peer, ctx.message_id, initial).await;
            }
        }
        let me_name = escape_html(&account.user.full_name()).replace('{', "").replace('}', "");
        let me = format!(
            "<b><a href=\"tg://user?id={}\">{}</a></b>",
            account.id, me_name
        );
        let version = format!("<i>{}</i>", env!("CARGO_PKG_VERSION"));
        let prefix = format!("«<code>{}</code>»", escape_html(&ctx.account.prefix()));
        let uptime = heroku_uptime(account.uptime().as_secs());
        let host_platform = os_name();
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "unknown".to_string());
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "unknown".to_string());
        let upd = t(lang, "hk.heroku_info.up-to-date");
        let banner_trimmed = banner_url.trim().to_string();
        let img = if rich_mode && !banner_trimmed.is_empty() {
            "<img src=\"tg://photo?id=banner\"/>".to_string()
        } else {
            String::new()
        };
        let ping = format!("{:.3}", start.elapsed().as_secs_f64() * 1000.0);
        let values: Vec<(&str, String)> = vec![
            ("banner_url", escape_html(&banner_trimmed)),
            ("me", me.clone()),
            ("version", version.clone()),
            ("build", "https://github.com/annreya/SheoUB".to_string()),
            ("prefix", prefix.clone()),
            ("platform", host_platform.clone()),
            ("platform_emoji", platform_emoji(true)),
            ("upd", upd.clone()),
            ("python_ver", "—".to_string()),
            ("uptime", uptime.clone()),
            ("cpu_usage", "0.00".to_string()),
            ("ram_usage", "—".to_string()),
            ("branch", "main".to_string()),
            ("hostname", hostname.clone()),
            ("user", user.clone()),
            ("os", host_platform.clone()),
            ("kernel", "—".to_string()),
            ("htl_ver", "—".to_string()),
            ("git_status", String::new()),
            ("cpu", "—".to_string()),
            ("ping", ping.clone()),
            ("img", img.clone()),
        ];
        let platform_prefix = if account.is_premium() {
            platform_emoji(true)
        } else {
            String::new()
        };
        let fill = |text: &str, report_missing: bool| -> String {
            let mut out = text.to_string();
            if out.contains("{}") {
                out = out.replacen("{}", &platform_prefix, 1);
            }
            for (key, value) in &values {
                out = out.replace(&format!("{{{key}}}"), value);
            }
            if report_missing {
                let mut rest: String = out.clone();
                let mut result = String::new();
                while let Some(pos) = rest.find('{') {
                    let after = rest[pos + 1..].to_string();
                    if let Some(end) = after.find('}') {
                        let name = &after[..end];
                        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                            result.push_str(&rest[..pos]);
                            let placeholder = format!("{{{name}}}");
                            let replacement = t(lang, "hk.heroku_info.missing_placeholder")
                                .replace("{placeholder}", &escape_html(&placeholder))
                                .replace("{prefix}", &escape_html(&ctx.account.prefix()));
                            result.push_str(&replacement);
                            rest = after[end + 1..].to_string();
                            continue;
                        }
                    }
                    let ch = rest.chars().next().unwrap();
                    result.push(ch);
                    rest = rest[ch.len_utf8()..].to_string();
                }
                result.push_str(&rest);
                out = result;
            }
            out
        };
        let mut html = fill(&template, custom_message.is_some());
        html = html.replace("<figure></figure>", "").replace("<figure>\n</figure>", "");
        if rich_mode && custom_message.is_some() {
            html = html.replace("\r\n", "<br>").replace('\n', "<br>");
        }
        if !rich_mode {
            let quote_media = store_bool(account, "info.quote_media", false);
            let invert_media = store_bool(account, "info.invert_media", false);
            if quote_media && !banner_trimmed.is_empty() {
                let link = format!("<a href=\"{}\"> </a>", escape_attr(&banner_trimmed));
                if invert_media {
                    html = format!("{link}\n{html}");
                } else {
                    html.push('\n');
                    html.push_str(&link);
                }
            }
            return send_info_html(ctx, html, false, None, &banner_trimmed).await;
        }
        let photo = if !banner_trimmed.is_empty() && html.contains("tg://photo?id=banner") {
            fetch_banner_bytes(account, &banner_trimmed).await
        } else {
            None
        };
        send_info_html(ctx, html, true, photo, &banner_trimmed).await
    }
}
