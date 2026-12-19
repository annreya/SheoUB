use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

const TEXT_KEYS: [&str; 4] = ["brand", "sub_bullet", "icon.ok", "icon.err"];

pub struct SettingsModule;

#[async_trait]
impl Module for SettingsModule {
    fn name(&self) -> &'static str {
        "settings"
    }

    fn description_key(&self) -> &'static str {
        "module.settings.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("settings", "cmd.settings.desc").permission(Permission::Owner),
            CommandDef::new("set", "cmd.set.desc")
                .permission(Permission::Owner)
                .usage("<ключ> <значение>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "settings" => self.show(ctx).await,
            "set" => self.set(ctx).await,
            _ => Ok(()),
        }
    }
}

impl SettingsModule {
    async fn show(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let plugins_enabled = ctx
            .account
            .config
            .read()
            .map(|cfg| cfg.plugins.enabled)
            .unwrap_or(false);

        let rows = vec![
            vec![t(lang, "settings.prefix"), prefix.clone()],
            vec![t(lang, "settings.lang"), format!("{} ({})", lang.label(), lang.code())],
            vec![t(lang, "settings.brand"), theme.brand.clone()],
            vec![t(lang, "settings.sub_bullet"), theme.sub_bullet.clone()],
            vec![t(lang, "settings.icon_ok"), theme.icons.ok.clone()],
            vec![t(lang, "settings.icon_err"), theme.icons.err.clone()],
            vec![t(lang, "settings.icon_info"), theme.icons.info.clone()],
            vec![t(lang, "settings.icon_warn"), theme.icons.warn.clone()],
            vec![t(lang, "settings.icon_bullet"), theme.icons.bullet.clone()],
            vec![t(lang, "settings.icon_arrow"), theme.icons.arrow.clone()],
            vec![t(lang, "settings.icon_command"), theme.icons.command.clone()],
            vec![t(lang, "settings.icon_module"), theme.icons.module.clone()],
            vec![t(lang, "settings.icon_star"), theme.icons.star.clone()],
            vec![t(lang, "settings.icon_clock"), theme.icons.clock.clone()],
            vec![t(lang, "settings.icon_user"), theme.icons.user.clone()],
            vec![t(lang, "settings.plugins"), if plugins_enabled { t(lang, "common.enabled") } else { t(lang, "common.disabled") }],
        ];

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.command, t(lang, "settings.title")))
            .p(tf(lang, "settings.intro", &[("prefix", &prefix)]))
            .table(
                vec![t(lang, "settings.field"), t(lang, "settings.value")],
                rows,
            )
            .divider()
            .details(
                t(lang, "settings.keys_title"),
                false,
                vec![sheo_ui::Block::Paragraph(format!(
                    "prefix, lang, brand, sub_bullet, icon.ok, icon.err, icon.info, icon.warn, icon.bullet, icon.arrow, icon.command, icon.module, icon.star, icon.clock, icon.user"
                ))],
            )
            .footer(tf(lang, "settings.footer", &[("prefix", &prefix)]));
        ctx.reply_page(page).await
    }

    async fn set(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();
        if args.len() < 2 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "settings.usage_title")))
                .p(tf(lang, "settings.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }
        let key = args[0].to_lowercase();
        let value = args[1..].join(" ");

        let lang_ok = matches!(value.to_lowercase().as_str(), "ru" | "en");

        let store_key = match key.as_str() {
            "prefix" => {
                if value.is_empty() || value.chars().count() > 5 {
                    return self.bad_value(ctx, "settings.prefix_limit").await;
                }
                "settings.prefix".to_string()
            }
            "lang" | "language" => {
                if !lang_ok {
                    return self.bad_value(ctx, "settings.lang_invalid").await;
                }
                "settings.lang".to_string()
            }
            "brand" => "theme.brand".to_string(),
            "sub_bullet" => "theme.sub_bullet".to_string(),
            other => {
                if let Some(icon) = other.strip_prefix("icon.") {
                    if matches!(
                        icon,
                        "ok" | "err" | "info" | "warn" | "bullet" | "arrow" | "command" | "module" | "star" | "clock" | "user"
                    ) {
                        format!("theme.icons.{icon}")
                    } else {
                        return self.bad_key(ctx).await;
                    }
                } else {
                    let _ = TEXT_KEYS;
                    return self.bad_key(ctx).await;
                }
            }
        };

        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set(&store_key, &value)?;
            store.save()?;
        }

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "settings.saved_title")))
            .p(tf(
                lang,
                "settings.saved",
                &[("key", &key), ("value", &value)],
            ));
        ctx.reply_page(page).await
    }

    async fn bad_key(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.err, t(lang, "settings.bad_key_title")))
            .p(t(lang, "settings.bad_key"));
        ctx.reply_page(page).await
    }

    async fn bad_value(&self, ctx: &CommandContext, key: &str) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.err, t(lang, "settings.bad_key_title")))
            .p(t(lang, key));
        ctx.reply_page(page).await
    }
}
