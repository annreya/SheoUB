use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct ConfigModule;

#[async_trait]
impl Module for ConfigModule {
    fn name(&self) -> &'static str {
        "config"
    }

    fn description_key(&self) -> &'static str {
        "module.config.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("config", "cmd.config.desc")
                .aliases(&["cfg", "fcfg", "configcmd"])
                .permission(Permission::Owner)
                .usage("[set <ключ> <значение>]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();

        if args.is_empty() {
            let page = {
            let cfg = ctx
                .account
                .config
                .read()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            let has_api = cfg.api_id.is_some() && cfg.api_hash.as_deref().map(|h| !h.is_empty()).unwrap_or(false);
            let rows = vec![
                vec![
                    t(lang, "config.api"),
                    if has_api {
                        format!("{} {}", theme.icons.ok, cfg.api_id.map(|id| id.to_string()).unwrap_or_default())
                    } else {
                        format!("{} {}", theme.icons.err, "—")
                    },
                ],
                vec![t(lang, "config.prefix"), cfg.prefix.clone()],
                vec![t(lang, "config.language"), cfg.language.clone()],
                vec![t(lang, "config.log_level"), cfg.log_level.clone()],
                vec![
                    t(lang, "config.inline_auto"),
                    if cfg.inline_bot.auto_create { t(lang, "common.enabled") } else { t(lang, "common.disabled") },
                ],
                vec![
                    t(lang, "config.inline_token"),
                    if cfg.inline_bot.token.as_deref().map(|v| !v.is_empty()).unwrap_or(false) {
                        t(lang, "config.present")
                    } else {
                        t(lang, "config.missing")
                    },
                ],
                vec![
                    t(lang, "config.plugins"),
                    if cfg.plugins.enabled { t(lang, "common.enabled") } else { t(lang, "common.disabled") },
                ],
                vec![t(lang, "config.brand"), cfg.theme.brand.clone()],
                vec![
                    t(lang, "config.proxy_url"),
                    cfg.proxy_url.clone().unwrap_or_else(|| "—".to_string()),
                ],
                vec![
                    t(lang, "config.file"),
                    ctx.account.paths.config().display().to_string(),
                ],
            ];
            Page::new()
                .h2(format!("{} {}", theme.icons.command, t(lang, "config.title")))
                .table(vec![t(lang, "config.field"), t(lang, "config.value")], rows)
                .footer(tf(lang, "config.footer", &[("prefix", &ctx.account.prefix())]))
            };
            return ctx.reply_page(page).await;
        }

        if args[0] != "set" || args.len() < 3 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "config.title")))
                .p(tf(lang, "config.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }
        let key = args[1].to_lowercase();
        let value = args[2..].join(" ");

        let applied: Result<(), String> = {
            let mut cfg = ctx
                .account
                .config
                .write()
                .map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
            let outcome = match key.as_str() {
                "prefix" => {
                    if value.is_empty() || value.chars().count() > 5 {
                        Err(t(lang, "settings.prefix_limit"))
                    } else {
                        cfg.prefix = value.clone();
                        Ok(())
                    }
                }
                "language" | "lang" => match value.to_lowercase().as_str() {
                    "ru" | "en" => {
                        cfg.language = value.to_lowercase();
                        Ok(())
                    }
                    _ => Err(t(lang, "settings.lang_invalid")),
                },
                "log_level" => match value.to_lowercase().as_str() {
                    "error" | "warn" | "info" | "debug" | "trace" => {
                        cfg.log_level = value.to_lowercase();
                        Ok(())
                    }
                    _ => Err(t(lang, "config.bad_log_level")),
                },
                "plugins.enabled" => match parse_bool(&value) {
                    Some(flag) => {
                        cfg.plugins.enabled = flag;
                        Ok(())
                    }
                    None => Err(t(lang, "config.bad_bool")),
                },
                "inline_bot.auto_create" => match parse_bool(&value) {
                    Some(flag) => {
                        cfg.inline_bot.auto_create = flag;
                        Ok(())
                    }
                    None => Err(t(lang, "config.bad_bool")),
                },
                "theme.brand" => {
                    cfg.theme.brand = value.clone();
                    Ok(())
                }
                "proxy_url" => {
                    if value == "-" || value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("off") {
                        cfg.proxy_url = None;
                        Ok(())
                    } else if value.starts_with("socks5://") {
                        cfg.proxy_url = Some(value.clone());
                        Ok(())
                    } else {
                        Err(t(lang, "config.bad_proxy"))
                    }
                }
                _ => Err(t(lang, "config.bad_key")),
            };
            if outcome.is_ok() {
                if let Err(err) = cfg.save(&ctx.account.paths.config()) {
                    Err(err.to_string())
                } else {
                    Ok(())
                }
            } else {
                outcome
            }
        };

        match applied {
            Ok(()) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "config.title")))
                    .p(tf(lang, "config.saved", &[("key", &key), ("value", &value)]));
                ctx.reply_page(page).await
            }
            Err(message) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "config.title")))
                    .p(message);
                ctx.reply_page(page).await
            }
        }
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "да" | "вкл" => Some(true),
        "false" | "0" | "off" | "no" | "нет" | "выкл" => Some(false),
        _ => None,
    }
}
