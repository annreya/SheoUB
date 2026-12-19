use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct LoaderModule;

#[async_trait]
impl Module for LoaderModule {
    fn name(&self) -> &'static str {
        "loader"
    }

    fn description_key(&self) -> &'static str {
        "module.loader.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("modules", "cmd.modules.desc")
                .aliases(&["modlist"])
                .permission(Permission::Owner),
            CommandDef::new("module", "cmd.module.desc")
                .permission(Permission::Owner)
                .usage("<модуль> <enable|disable>"),
            CommandDef::new("togglemod", "cmd.togglemod.desc")
                .permission(Permission::Owner)
                .usage("<модуль>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "modules" => self.list(ctx).await,
            "module" => self.toggle(ctx).await,
            "togglemod" => self.toggle_plain(ctx).await,
            _ => Ok(()),
        }
    }
}

impl LoaderModule {
    async fn list(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let mut rows = Vec::new();
        for module in ctx.registry.modules() {
            let enabled = !ctx.account.is_module_disabled(module.name());
            rows.push(vec![
                module.name().to_string(),
                ctx.registry.commands_of(module.name()).len().to_string(),
                if enabled {
                    format!("{} {}", theme.icons.ok, t(lang, "common.enabled"))
                } else {
                    format!("{} {}", theme.icons.err, t(lang, "common.disabled"))
                },
            ]);
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.module, t(lang, "loader.title")))
            .p(t(lang, "loader.intro"))
            .table(
                vec![
                    t(lang, "loader.module"),
                    t(lang, "loader.commands"),
                    t(lang, "loader.status"),
                ],
                rows,
            )
            .footer(tf(
                lang,
                "loader.footer",
                &[("prefix", &ctx.account.prefix())],
            ));
        ctx.reply_page(page).await
    }

    async fn toggle(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();
        if args.len() < 2 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }
        let name = args[0].to_lowercase();
        let action = args[1].to_lowercase();
        if ctx.registry.module_by_name(&name).is_none() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "loader.title")))
                .p(tf(lang, "loader.unknown_module", &[("name", &name)]));
            return ctx.reply_page(page).await;
        }
        if action != "enable" && action != "disable" {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }

        let disabled_now = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut disabled: Vec<String> = store.get("loader.disabled").unwrap_or_default();
            let currently_disabled = disabled.iter().any(|item| item == &name);
            if action == "disable" && !currently_disabled {
                disabled.push(name.clone());
            } else if action == "enable" && currently_disabled {
                disabled.retain(|item| item != &name);
            }
            store.set("loader.disabled", &disabled)?;
            store.save()?;
            action == "disable"
        };

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "loader.title")))
            .p(if disabled_now {
                tf(lang, "loader.disabled_now", &[("name", &name)])
            } else {
                tf(lang, "loader.enabled_now", &[("name", &name)])
            });
        ctx.reply_page(page).await
    }

    /// `togglemod <module>` flips the module state without an explicit action argument.
    async fn toggle_plain(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(raw) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage_togglemod", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let name = raw.to_lowercase();
        if name == "settings" {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(t(lang, "settings.cannot_clear_settings"));
            return ctx.reply_page(page).await;
        }
        if ctx.registry.module_by_name(&name).is_none() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "loader.title")))
                .p(tf(lang, "loader.unknown_module", &[("name", &name)]));
            return ctx.reply_page(page).await;
        }
        let disabled_now = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut disabled: Vec<String> = store.get("loader.disabled").unwrap_or_default();
            let was_disabled = disabled.iter().any(|item| item == &name);
            if was_disabled {
                disabled.retain(|item| item != &name);
            } else {
                disabled.push(name.clone());
            }
            store.set("loader.disabled", &disabled)?;
            store.save()?;
            !was_disabled
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "loader.title")))
            .p(if disabled_now {
                tf(lang, "loader.disabled_now", &[("name", &name)])
            } else {
                tf(lang, "loader.enabled_now", &[("name", &name)])
            });
        ctx.reply_page(page).await
    }
}
