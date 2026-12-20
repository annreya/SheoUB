//! Port of Heroku `heroku_info.py`.

use std::time::Instant;

use async_trait::async_trait;
use sheo_core::util::{escape_html, heroku_uptime, html_to_plain};
use sheo_core::{Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

const DEFAULT_BANNER: &str =
    "https://raw.githubusercontent.com/annreya/SheoUB/main/assets/sheoub-banner.jpg";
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

/// Sends the `.info` card: outgoing messages are edited in place (photo caption or HTML),
/// incoming commands get a new reply.
async fn send_info_html(
    ctx: &CommandContext,
    html: String,
    photo: Option<Vec<u8>>,
) -> anyhow::Result<()> {
    let account = &ctx.account;
    let html = account.sanitize_html(html);
    let fallback = account.sanitize_text(html_to_plain(&html));
    let reply_to = if ctx.message_id > 0 {
        Some(ctx.message_id)
    } else {
        None
    };
    if ctx.outgoing && ctx.message_id > 0 {
        if let Some(bytes) = photo.as_ref() {
            if account
                .tg
                .edit_photo_html(ctx.peer, ctx.message_id, bytes, html.clone())
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        if account
            .tg
            .edit_html(ctx.peer, ctx.message_id, html.clone())
            .await
            .is_ok()
        {
            return Ok(());
        }
    }
    if let Some(bytes) = photo.as_ref() {
        if account
            .tg
            .send_photo_html(ctx.peer, bytes, html.clone(), reply_to)
            .await
            .is_ok()
        {
            return Ok(());
        }
    }
    if account
        .tg
        .send_html(ctx.peer, html.clone(), reply_to, false)
        .await
        .is_ok()
    {
        return Ok(());
    }
    account
        .tg
        .send_text(ctx.peer, fallback, reply_to, false)
        .await?;
    Ok(())
}

impl InfoModule {
    async fn ubinfo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let html = t(ctx.lang, "hk.heroku_info.desc");
        ctx.account.answer_html(ctx, html, true).await
    }

    async fn info(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let start = Instant::now();
        let lang = ctx.lang;
        let account = &ctx.account;
        let banner_url = store_string(account, "info.banner_url")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BANNER.to_string());
        let custom_message = store_string(account, "info.custom_message")
            .filter(|value| !value.trim().is_empty() && !value.trim().eq_ignore_ascii_case("none"));
        let template = custom_message
            .clone()
            .unwrap_or_else(|| t(lang, "hk.heroku_info.info_message"));
        let ping_emoji = store_string(account, "info.ping_emoji").unwrap_or_else(|| "🪐".to_string());
        if custom_message
            .as_deref()
            .map(|value| value.contains("{ping}"))
            .unwrap_or(false)
        {
            let initial = {
                let cleaned = account.sanitize_text(ping_emoji);
                if cleaned.trim().is_empty() {
                    "…".to_string()
                } else {
                    cleaned
                }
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
        let prefix = format!("«<code>{}</code>»", escape_html(&account.prefix()));
        let uptime = heroku_uptime(account.uptime().as_secs());
        let host_platform = os_name();
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "unknown".to_string());
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string());
        let upd = t(lang, "hk.heroku_info.up-to-date");
        let banner_trimmed = banner_url.trim().to_string();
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
            ("img", String::new()),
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
        if custom_message.is_some() {
            html = html.replace("\r\n", "<br>").replace('\n', "<br>");
        }
        let photo = if banner_trimmed.is_empty() {
            None
        } else {
            fetch_banner_bytes(account, &banner_trimmed).await
        };
        send_info_html(ctx, html, photo).await
    }
}
