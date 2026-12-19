use async_trait::async_trait;
use sheo_core::{Permission, t};
use sheo_ui::{Button, Page};

use crate::registry::{CommandContext, CommandDef, Module};

pub struct UpdaterModule;

#[async_trait]
impl Module for UpdaterModule {
    fn name(&self) -> &'static str {
        "updater"
    }

    fn description_key(&self) -> &'static str {
        "module.updater.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("update", "cmd.update.desc")
                .aliases(&["version"])
                .permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} SheoUB {}", theme.brand, env!("CARGO_PKG_VERSION")))
            .p(t(lang, "updater.note"))
            .quote(
                "git pull && docker compose up -d --build".to_string(),
                Some(t(lang, "updater.manual")),
            )
            .buttons(vec![vec![Button::url(
                "GitHub",
                "https://github.com/annreya/SheoUB",
            )]]);
        ctx.reply_page(page).await
    }
}

