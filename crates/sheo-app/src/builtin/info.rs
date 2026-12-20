use async_trait::async_trait;
use sheo_core::util::{escape_html, heroku_uptime, html_to_plain};
use sheo_core::{Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

pub struct InfoModule;

#[async_trait]
impl Module for InfoModule {
    fn name(&self) -> &'static str {
        "info"
    }

    fn description_key(&self) -> &'static str {
        "module.info.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("info", "cmd.info.desc")
                .aliases(&["about", "infocmd"])
                .permission(Permission::Everyone),
            CommandDef::new("id", "cmd.id.desc").permission(Permission::Everyone),
            CommandDef::new("ubinfo", "cmd.ubinfo.desc").permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ubinfo" => self.ubinfo(ctx).await,
            "info" => self.info(ctx).await,
            "id" => self.id(ctx).await,
            _ => Ok(()),
        }
    }
}

fn store_bool(ctx: &CommandContext, key: &str, default: bool) -> bool {
    ctx.account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
        .unwrap_or(default)
}

fn store_string(ctx: &CommandContext, key: &str) -> Option<String> {
    ctx.account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(key))
        .filter(|value| !value.trim().is_empty())
}

impl InfoModule {
    async fn answer_html(
        &self,
        ctx: &CommandContext,
        html: String,
        rich: bool,
    ) -> anyhow::Result<()> {
        let html = ctx.account.sanitize_html(html);
        let fallback = ctx.account.sanitize_text(html_to_plain(&html));
        if ctx.outgoing && ctx.message_id > 0 {
            if rich {
                if ctx
                    .account
                    .tg
                    .edit_rich(ctx.peer, ctx.message_id, html.clone(), Some(fallback.clone()))
                    .await
                    .is_ok()
                {
                    return Ok(());
                }
            }
            ctx.account
                .tg
                .edit_html(ctx.peer, ctx.message_id, html)
                .await?;
            return Ok(());
        }
        if rich {
            return ctx.account.reply_rich_html(ctx, html, fallback).await;
        }
        let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
        ctx.account.tg.send_html(ctx.peer, html, reply_to, false).await?;
        Ok(())
    }

    async fn ubinfo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let html = t(ctx.lang, "hk.heroku_info.desc");
        self.answer_html(ctx, html, false).await
    }

    async fn info(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let account = &ctx.account;
        let rich_mode = store_bool(ctx, "info.rich_mode", true);
        let banner_url = store_string(ctx, "info.banner_url").unwrap_or_default();
        let template_key = if rich_mode {
            "hk.heroku_info.rich_info_message"
        } else {
            "hk.heroku_info.info_message"
        };
        let template = store_string(ctx, "info.custom_message")
            .unwrap_or_else(|| t(lang, template_key));

        let me_name = escape_html(&account.user.full_name());
        let me = format!(
            "<b><a href=\"tg://user?id={}\">{}</a></b>",
            account.id, me_name
        );
        let version = format!("<i>{}</i>", env!("CARGO_PKG_VERSION"));
        let prefix = format!("«<code>{}</code>»", escape_html(&ctx.account.prefix()));
        let uptime = heroku_uptime(account.uptime().as_secs());
        let platform = std::env::consts::OS;
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "unknown".to_string());
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string());
        let upd = t(lang, "hk.heroku_info.up-to-date");
        let img = if rich_mode && !banner_url.is_empty() {
            format!("<img src=\"{}\"/>", escape_html(&banner_url))
        } else {
            String::new()
        };
        let mut html = template;
        if html.contains("{}") {
            html = html.replacen("{}", "", 1);
        }
        let pairs = [
            ("banner_url", banner_url.clone()),
            ("me", me),
            ("version", version),
            ("build", "—".to_string()),
            ("prefix", prefix),
            ("platform", platform.to_string()),
            ("platform_emoji", "🖥".to_string()),
            ("upd", upd),
            ("python_ver", "—".to_string()),
            ("uptime", uptime),
            ("cpu_usage", "0.00".to_string()),
            ("ram_usage", "—".to_string()),
            ("branch", "main".to_string()),
            ("hostname", hostname),
            ("user", user),
            ("os", platform.to_string()),
            ("kernel", "—".to_string()),
            ("htl_ver", "—".to_string()),
            ("git_status", String::new()),
            ("cpu", "—".to_string()),
            ("ping", "0.000".to_string()),
            ("img", img),
        ];
        for (key, value) in &pairs {
            html = html.replace(&format!("{{{key}}}"), value);
        }
        if rich_mode && banner_url.is_empty() {
            html = html.replace("<figure><img src=\"\"/></figure>", "");
        }
        if !rich_mode && html.contains("<figure>") {
            html = html.replace("<figure><img src=\"\"/></figure>", "");
        }
        self.answer_html(ctx, html, rich_mode).await
    }

    async fn id(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let chat_kind = if ctx.is_private {
            t(lang, "id.private")
        } else {
            t(lang, "id.group")
        };
        let mut rows = vec![
            format!("{}: <code>{}</code>", t(lang, "id.chat_id"), ctx.chat_id),
            format!("{}: {}", t(lang, "id.chat_type"), chat_kind),
            format!("{}: <code>{}</code>", t(lang, "id.sender_id"), ctx.sender_id),
        ];
        if ctx.message_id > 0 {
            rows.push(format!(
                "{}: <code>{}</code>",
                t(lang, "id.message_id"),
                ctx.message_id
            ));
        }
        if let Some(reply) = ctx.reply_to {
            rows.push(format!("{}: <code>{}</code>", t(lang, "id.reply_to"), reply));
        }
        let html = format!(
            "{} <b>{}</b>\n<blockquote>{}</blockquote>",
            theme.icons.info,
            escape_html(&t(lang, "id.title")),
            rows.join("\n")
        );
        self.answer_html(ctx, html, false).await
    }
}
