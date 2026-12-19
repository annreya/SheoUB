use async_trait::async_trait;
use sheo_core::{Permission, t};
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
        vec![CommandDef::new("inline", "cmd.inline.desc").permission(Permission::Owner)]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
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
