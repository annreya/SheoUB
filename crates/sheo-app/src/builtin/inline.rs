use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct InlineModule;

#[async_trait]
impl Module for InlineModule {
    fn name(&self) -> &'static str {
        "inline"
    }

    fn description_key(&self) -> &'static str {
        "module.inline.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("inline", "cmd.inline.desc").permission(Permission::Owner),
            CommandDef::new("bottoken", "cmd.bottoken.desc")
                .aliases(&["ch_bot_token"])
                .permission(Permission::Owner)
                .usage("<токен>"),
            CommandDef::new("botusername", "cmd.botusername.desc")
                .aliases(&["ch_bot_username"])
                .permission(Permission::Owner)
                .usage("[@username]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "bottoken" => self.set_token(ctx).await,
            "botusername" => self.set_username(ctx).await,
            _ => self.status(ctx).await,
        }
    }
}

impl InlineModule {
    async fn set_token(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(raw) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "inline.title")))
                .p(tf(lang, "inline.usage_bottoken", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let token = raw.trim().to_string();
        if !valid_token(&token) {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "inline.title")))
                .p(t(lang, "inline.token_invalid"));
            return ctx.reply_page(page).await;
        }
        let saved = {
            let mut cfg = ctx
                .account
                .config
                .write()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            cfg.inline_bot.token = Some(token);
            cfg.save(&ctx.account.paths.config())
        };
        let page = match saved {
            Ok(()) => Page::new()
                .h2(format!("{} {}", theme.icons.ok, t(lang, "inline.title")))
                .p(t(lang, "inline.token_saved")),
            Err(err) => Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "inline.title")))
                .p(tf(lang, "backup.failed", &[("error", &err.to_string())])),
        };
        ctx.reply_page(page).await
    }

    async fn set_username(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(raw) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.info, t(lang, "inline.title")))
                .p(tf(lang, "inline.usage_botusername", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let username = raw.trim().trim_start_matches('@').to_lowercase();
        let valid = (5..=32).contains(&username.len())
            && username.ends_with("bot")
            && username
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "inline.title")))
                .p(t(lang, "inline.username_invalid"));
            return ctx.reply_page(page).await;
        }
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("inline.custom_bot", &username)?;
            store.save()?;
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "inline.title")))
            .p(tf(lang, "inline.username_saved", &[("username", &username)]));
        ctx.reply_page(page).await
    }

    async fn status(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let (auto_create, token_present, username) = {
            let cfg = ctx
                .account
                .config
                .read()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            let token_present = cfg
                .inline_bot
                .token
                .as_deref()
                .map(|token| !token.is_empty())
                .unwrap_or(false);
            let username = cfg
                .inline_bot
                .username
                .as_deref()
                .map(|name| format!("@{name}"))
                .unwrap_or_else(|| "—".to_string());
            (cfg.inline_bot.auto_create, token_present, username)
        };

        let rows = vec![
            vec![
                t(lang, "inline.auto_create"),
                if auto_create {
                    t(lang, "common.enabled")
                } else {
                    t(lang, "common.disabled")
                },
            ],
            vec![
                t(lang, "inline.token"),
                if token_present {
                    format!("{} {}", theme.icons.ok, t(lang, "inline.token_present"))
                } else {
                    format!("{} {}", theme.icons.err, t(lang, "inline.token_missing"))
                },
            ],
            vec![t(lang, "inline.username"), username],
        ];

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "inline.title")))
            .table(
                vec![t(lang, "inline.field"), t(lang, "inline.value")],
                rows,
            )
            .divider()
            .p(t(lang, "inline.note"));
        ctx.reply_page(page).await
    }
}

/// Bot token format: 8–10 digits, a colon and 34–36 characters of `[A-Za-z0-9_-]`.
fn valid_token(token: &str) -> bool {
    let Some((left, right)) = token.split_once(':') else {
        return false;
    };
    (8..=10).contains(&left.len())
        && left.chars().all(|c| c.is_ascii_digit())
        && (34..=36).contains(&right.len())
        && right
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
