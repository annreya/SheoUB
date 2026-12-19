use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct SecurityModule;

#[async_trait]
impl Module for SecurityModule {
    fn name(&self) -> &'static str {
        "security"
    }

    fn description_key(&self) -> &'static str {
        "module.security.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("sudo", "cmd.sudo.desc")
                .aliases(&["security"])
                .permission(Permission::Owner)
                .usage("[add|del] <id>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();

        if args.is_empty() {
            let sudo = ctx.account.sudo_list();
            let mut page = Page::new()
                .h2(format!("{} {}", theme.icons.info, t(lang, "security.title")))
                .p(tf(
                    lang,
                    "security.owner",
                    &[
                        ("name", &ctx.account.user.full_name()),
                        ("id", &ctx.account.id.to_string()),
                    ],
                ));
            if sudo.is_empty() {
                page = page.p(t(lang, "security.sudo_empty"));
            } else {
                page = page.list(sudo.iter().map(|id| id.to_string()).collect());
            }
            page = page
                .divider()
                .p(t(lang, "security.note"))
                .footer(tf(lang, "security.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }

        let action = args[0].to_lowercase();
        if action != "add" && action != "del" {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "security.title")))
                .p(tf(lang, "security.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }
        let Some(raw_id) = args.get(1) else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "security.title")))
                .p(tf(lang, "security.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let Ok(target) = raw_id.parse::<i64>() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "security.title")))
                .p(t(lang, "security.invalid_id"));
            return ctx.reply_page(page).await;
        };
        if target == ctx.account.id {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.info, t(lang, "security.title")))
                .p(t(lang, "security.owner_self"));
            return ctx.reply_page(page).await;
        }

        let changed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut sudo: Vec<i64> = store.get("security.sudo").unwrap_or_default();
            let changed = if action == "add" {
                if sudo.contains(&target) {
                    false
                } else {
                    sudo.push(target);
                    true
                }
            } else if sudo.contains(&target) {
                sudo.retain(|id| *id != target);
                true
            } else {
                false
            };
            store.set("security.sudo", &sudo)?;
            store.save()?;
            changed
        };

        let key = if action == "add" {
            if changed { "security.added" } else { "security.already" }
        } else if changed {
            "security.removed"
        } else {
            "security.not_found"
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "security.title")))
            .p(tf(lang, key, &[("id", &target.to_string())]));
        ctx.reply_page(page).await
    }
}
