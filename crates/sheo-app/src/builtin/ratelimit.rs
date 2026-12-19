use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct RateLimitModule;

#[async_trait]
impl Module for RateLimitModule {
    fn name(&self) -> &'static str {
        "ratelimit"
    }

    fn description_key(&self) -> &'static str {
        "module.ratelimit.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("ratelimit", "cmd.ratelimit.desc")
                .aliases(&["flood"])
                .permission(Permission::Owner)
                .usage("[мс]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let current: u64 = ctx
            .account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get("ratelimit.delay_ms"))
            .unwrap_or(0);

        let Some(raw) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.clock, t(lang, "ratelimit.title")))
                .p(tf(lang, "ratelimit.current", &[("ms", &current.to_string())]))
                .p(t(lang, "ratelimit.note"))
                .footer(tf(lang, "ratelimit.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };

        let Ok(value) = raw.parse::<u64>() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "ratelimit.title")))
                .p(t(lang, "ratelimit.invalid"));
            return ctx.reply_page(page).await;
        };
        let value = value.min(60_000);
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("ratelimit.delay_ms", &value)?;
            store.save()?;
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "ratelimit.title")))
            .p(tf(lang, "ratelimit.set", &[("ms", &value.to_string())]));
        ctx.reply_page(page).await
    }
}
