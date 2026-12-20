//! Port of Heroku `inline_stuff.py` commands (`ch_heroku_bot`, `ch_bot_token`).

use async_trait::async_trait;
use sheo_core::util::escape_html;
use sheo_core::{Lang, Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

pub struct InlineStuffModule;

#[async_trait]
impl Module for InlineStuffModule {
    fn name(&self) -> &'static str {
        "inline_stuff"
    }

    fn description_key(&self) -> &'static str {
        "hk.inline_stuff._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("ch_heroku_bot", "hk.inline_stuff._cmd_doc_ch_heroku_bot")
                .permission(Permission::Owner),
            CommandDef::new("ch_bot_token", "hk.inline_stuff._cmd_doc_ch_bot_token")
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ch_heroku_bot" => self.change_username(ctx).await,
            "ch_bot_token" => self.change_token(ctx).await,
            _ => Ok(()),
        }
    }
}

fn hk(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.inline_stuff.{key}"))
}

fn random_username() -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut name = String::new();
    for _ in 0..10 {
        name.push(LETTERS[rand::random_range(0..LETTERS.len())] as char);
    }
    name.push('_');
    let digits = rand::random_range(10_000_000..99_999_999);
    name.push_str(&digits.to_string());
    name.push_str("_bot");
    name
}

fn valid_username(username: &str) -> bool {
    let len = username.chars().count();
    (5..=32).contains(&len)
        && username.to_lowercase().ends_with("bot")
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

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

impl InlineStuffModule {
    async fn change_username(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let mut username = ctx.args.trim().trim_start_matches('@').to_string();
        if username.is_empty() {
            username = random_username();
        }
        if !valid_username(&username) {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "bot_username_invalid"), false)
                .await;
        }
        if let Ok(Some(_)) = ctx.account.tg.resolve_username(&username).await {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "bot_username_occupied"), false)
                .await;
        }
        {
            let mut cfg = ctx
                .account
                .config
                .write()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            cfg.inline_bot.username = Some(username.clone());
            cfg.inline_bot.token = None;
            cfg.save(&ctx.account.paths.config())?;
        }
        let html = hk(lang, "username_updated")
            .replace("{}", &escape_html(&username))
            .replace("{prefix}", &escape_html(&ctx.account.prefix()));
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn change_token(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let token = ctx.args.trim().to_string();
        if !valid_token(&token) {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "token_invalid"), false)
                .await;
        }
        {
            let mut cfg = ctx
                .account
                .config
                .write()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            cfg.inline_bot.token = Some(token);
            cfg.inline_bot.username = None;
            cfg.save(&ctx.account.paths.config())?;
        }
        let html = hk(lang, "bot_updated").replace("{prefix}", &escape_html(&ctx.account.prefix()));
        ctx.account.answer_html(ctx, html, false).await
    }
}
