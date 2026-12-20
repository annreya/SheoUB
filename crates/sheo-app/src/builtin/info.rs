//! Port of Heroku `heroku_info.py`.

use std::time::Instant;

use async_trait::async_trait;
use sheo_core::util::{escape_html, heroku_uptime};
use sheo_core::{Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

const DEFAULT_BANNER: &str = "https://raw.githubusercontent.com/Heroku-userbot/assets/refs/heads/main/heroku_info.jpg";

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
            "ubinfo" => {
                let html = t(ctx.lang, "hk.heroku_info.desc");
                ctx.account.answer_html(ctx, html, false).await
            }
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

impl InfoModule {
    async fn info(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let start = Instant::now();
        let lang = ctx.lang;
        let account = &ctx.account;
        let rich_mode = store_bool(account, "info.rich_mode", false);
        let banner_url = store_string(account, "info.banner_url")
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
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string());
        let upd = t(lang, "hk.heroku_info.up-to-date");
        let img = if rich_mode && !banner_url.trim().is_empty() {
            format!("<img src=\"{}\"/>", escape_html(&banner_url))
        } else {
            String::new()
        };
        let ping = format!("{:.3}", start.elapsed().as_secs_f64() * 1000.0);
        let values: Vec<(&str, String)> = vec![
            ("banner_url", banner_url.clone()),
            ("me", me),
            ("version", version),
            ("build", "https://github.com/annreya/SheoUB".to_string()),
            ("prefix", prefix),
            ("platform", host_platform.clone()),
            ("platform_emoji", platform_emoji(true)),
            ("upd", upd),
            ("python_ver", "—".to_string()),
            ("uptime", uptime),
            ("cpu_usage", "0.00".to_string()),
            ("ram_usage", "—".to_string()),
            ("branch", "main".to_string()),
            ("hostname", hostname),
            ("user", user),
            ("os", host_platform),
            ("kernel", "—".to_string()),
            ("htl_ver", "—".to_string()),
            ("git_status", String::new()),
            ("cpu", "—".to_string()),
            ("ping", ping),
            ("img", img),
        ];
        let fill = |text: &str, report_missing: bool| -> String {
            let mut out = text.to_string();
            if out.contains("{}") {
                out = out.replacen("{}", "", 1);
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
        if rich_mode {
            html = html.replace("\r\n", "<br>").replace('\n', "<br>");
            return account.answer_html(ctx, html, true).await;
        }
        // Plain mode. Heroku passes the banner as media; our text transport keeps the same caption.
        let _ = banner_url;
        // If custom_message has no {ping}, the message is edited in place by answer_html.
        account.answer_html(ctx, html, false).await
    }
}
