use async_trait::async_trait;
use sheo_core::util::format_duration;
use sheo_core::{Permission, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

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
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let uptime = format_duration(ctx.account.uptime().as_secs());
        let page = Page::new()
            .h2(format!("{} Pong!", theme.icons.ok))
            .p(tf(lang, "ping.uptime", &[("uptime", &uptime)]))
            .footer("SheoUB");
        ctx.reply_page(page).await
    }
}

