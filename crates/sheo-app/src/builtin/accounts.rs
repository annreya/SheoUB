use async_trait::async_trait;
use sheo_core::{Permission, t};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountMeta;

pub struct AccountsModule;

#[async_trait]
impl Module for AccountsModule {
    fn name(&self) -> &'static str {
        "accounts"
    }

    fn description_key(&self) -> &'static str {
        "module.accounts.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![CommandDef::new("accounts", "cmd.accounts.desc").permission(Permission::Owner)]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let ids = ctx.account.paths.list_accounts();
        let mut rows = Vec::new();
        for id in &ids {
            let meta = AccountMeta::load(&ctx.account.paths.account_meta(*id));
            let name = meta.first_name.unwrap_or_else(|| "—".to_string());
            let username = meta
                .username
                .map(|u| format!("@{u}"))
                .unwrap_or_else(|| "—".to_string());
            let marker = if *id == ctx.account.id {
                format!("{} {}", theme.icons.ok, t(lang, "accounts.current"))
            } else {
                String::new()
            };
            rows.push(vec![id.to_string(), name, username, marker]);
        }
        if rows.is_empty() {
            rows.push(vec!["—".to_string(), "—".to_string(), "—".to_string(), String::new()]);
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.user, t(lang, "accounts.title")))
            .table(
                vec![
                    "ID".to_string(),
                    t(lang, "accounts.name"),
                    t(lang, "accounts.username"),
                    t(lang, "accounts.status"),
                ],
                rows,
            )
            .footer(format!("{}: {}", t(lang, "accounts.total"), ids.len()));
        ctx.reply_page(page).await
    }
}
