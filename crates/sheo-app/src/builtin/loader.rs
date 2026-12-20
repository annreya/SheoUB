use std::path::Path;

use async_trait::async_trait;
use sheo_core::util::{apply_template, escape_html, fill_placeholders, html_to_plain};
use sheo_core::{Lang, Permission, t, tf};
use sheo_ui::Page;

use crate::heroku_mods::{self, HModule};
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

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
            CommandDef::new("loadmod", "cmd.loadmod.desc")
                .aliases(&["lm"])
                .permission(Permission::Owner)
                .usage("<ответ на .py файл>"),
            CommandDef::new("unloadmod", "cmd.unloadmod.desc")
                .aliases(&["ulm"])
                .permission(Permission::Owner)
                .usage("[-f] <модуль>"),
            CommandDef::new("ml", "cmd.ml.desc")
                .aliases(&["mlcmd"])
                .permission(Permission::Owner)
                .usage("<модуль>"),
            CommandDef::new("clearmodules", "cmd.clearmodules.desc").permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "modules" => self.list(ctx).await,
            "module" => self.toggle(ctx).await,
            "togglemod" => self.toggle_plain(ctx).await,
            "loadmod" => self.load_mod(ctx).await,
            "unloadmod" => self.unload_mod(ctx).await,
            "ml" => self.ml(ctx).await,
            "clearmodules" => self.clear_modules(ctx).await,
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

    async fn load_mod(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let reply_file = if ctx.reply_to.is_some() {
            ctx.reply_file().await?
        } else {
            None
        };
        let Some((name, bytes)) = reply_file else {
            let html = apply_template(&hk_loader(lang, "provide_module"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };
        tracing::debug!("loadmod: file {name:?} bytes={}", bytes.len());
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
            let html = apply_template(&hk_loader(lang, "load_failed"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        }
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => return reply_html(ctx, &hk_loader(lang, "bad_unicode")).await,
        };
        let raw_name = name.rsplit(['/', '\\']).next().unwrap_or("module.py");
        let mut file_name: String = raw_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if !file_name.to_lowercase().ends_with(".py") {
            file_name.push_str(".py");
        }
        if file_name == ".py" {
            file_name = "module.py".to_string();
        }
        let dir = heroku_mods::modules_dir(&ctx.account.paths.root);
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(&file_name);
        let Some(meta) = heroku_mods::parse_module(&source, &target) else {
            tracing::warn!(
                "loadmod: parse failed for {file_name:?}, source head={:?}",
                source.chars().take(80).collect::<String>()
            );
            let html = apply_template(&hk_loader(lang, "load_failed"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };
        sheo_core::util::atomic_write(&target, source.as_bytes())?;
        let html = format!(
            "{} <b>Модуль</b> <code>{}</code> <b>загружен.</b>",
            ctx.account.theme().icons.ok,
            escape_html(&meta.class_name)
        );
        reply_html(ctx, &html).await
    }

    async fn unload_mod(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        let mut force = false;
        let mut names: Vec<String> = Vec::new();
        for arg in &args {
            if *arg == "-f" || *arg == "--force" {
                force = true;
                continue;
            }
            for part in arg.split(',') {
                let part = part.trim();
                if !part.is_empty() {
                    names.push(part.to_string());
                }
            }
        }
        if names.is_empty() && ctx.reply_to.is_some() {
            if let Ok(Some((file_name, bytes))) = ctx.reply_file().await {
                let stem = file_name.trim_end_matches(".py");
                if !stem.is_empty() {
                    names.push(stem.to_string());
                }
                if let Ok(source) = String::from_utf8(bytes) {
                    if let Some(meta) = heroku_mods::parse_module(&source, Path::new(&file_name)) {
                        names.push(meta.class_name);
                        names.push(meta.name);
                    }
                }
            }
        }
        if names.is_empty() {
            let html = apply_template(&hk_loader(lang, "no_class"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        }
        let modules = heroku_mods::scan(&ctx.account);
        let mut unloaded: Vec<HModule> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        for wanted in &names {
            let found = modules.iter().find(|module| {
                module.class_name.eq_ignore_ascii_case(wanted)
                    || module.name.eq_ignore_ascii_case(wanted)
                    || module.stem.eq_ignore_ascii_case(wanted)
            });
            let Some(module) = found else {
                continue;
            };
            if unloaded
                .iter()
                .any(|item| item.stem.eq_ignore_ascii_case(&module.stem))
            {
                continue;
            }
            match heroku_mods::unload_module(module) {
                Ok(()) => {
                    if force {
                        clear_heroku_db(&ctx.account, &module.stem)?;
                    }
                    unloaded.push(module.clone());
                }
                Err(err) => {
                    tracing::warn!("unload module {} failed: {err}", module.stem);
                    missing.push(wanted.clone());
                }
            }
        }
        if unloaded.is_empty() {
            let names_text = if names.is_empty() {
                missing.join(", ")
            } else {
                names.join(", ")
            };
            let html = apply_template(
                &fill_placeholders(
                    &hk_loader(lang, "not_unloaded"),
                    &[&escape_html(&names_text)],
                ),
                &[("prefix", &prefix)],
            );
            return reply_html(ctx, &html).await;
        }
        let ok_icon = ctx.account.theme().icons.ok.clone();
        let mut html = String::new();
        for module in &unloaded {
            html.push_str(&fill_placeholders(
                &hk_loader(lang, "unloaded"),
                &[&ok_icon, &escape_html(&module.class_name)],
            ));
            html.push('\n');
        }
        reply_html(ctx, &html).await
    }

    async fn ml(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let Some(raw) = ctx.first_arg() else {
            let html = apply_template(&hk_loader(lang, "args"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };
        let wanted = raw.trim();
        let modules = heroku_mods::scan(&ctx.account);
        if let Some(module) = modules.iter().find(|module| {
            module.class_name.eq_ignore_ascii_case(wanted)
                || module.name.eq_ignore_ascii_case(wanted)
                || module.stem.eq_ignore_ascii_case(wanted)
        }) {
            let caption = ctx
                .account
                .sanitize_text(format!("{} ({})", module.name, module.class_name));
            ctx.account
                .tg
                .send_document(
                    ctx.peer,
                    &module.file,
                    Some(caption).filter(|value| !value.is_empty()),
                    Some(ctx.message_id),
                )
                .await?;
            return Ok(());
        }
        if let Some(native) = ctx.registry.module_by_name(&wanted.to_lowercase()) {
            let html = apply_template(
                &hk_loader(lang, "file_core"),
                &[("class_name", native.name()), ("prefix", &prefix), ("not_exact", "")],
            );
            return reply_html(ctx, &html).await;
        }
        let html = apply_template(
            &fill_placeholders(&hk_loader(lang, "not_unloaded"), &[&escape_html(wanted)]),
            &[("prefix", &prefix)],
        );
        reply_html(ctx, &html).await
    }

    async fn clear_modules(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let modules = heroku_mods::scan(&ctx.account);
        let mut names = Vec::new();
        let mut count = 0usize;
        for module in modules {
            if heroku_mods::unload_module(&module).is_ok() {
                count += 1;
                names.push(escape_html(&module.class_name));
            }
        }
        let html = apply_template(
            &apply_template(
                &hk_loader(lang, "modules_unloaded"),
                &[("unloaded_num", &count.to_string())],
            ),
            &[("unloaded", &names.join("\n"))],
        );
        reply_html(ctx, &html).await
    }

}

fn hk_loader(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.loader.{key}"))
}

async fn reply_html(ctx: &CommandContext, html: &str) -> anyhow::Result<()> {
    let fallback = html_to_plain(html);
    ctx.reply_rich_html(html.to_string(), fallback).await
}

fn clear_heroku_db(account: &AccountRuntime, stem: &str) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let prefix = format!("hmod.{}.", stem.to_lowercase());
    let keys: Vec<String> = store
        .snapshot()
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    for key in keys {
        store.remove(&key);
    }
    store.save()?;
    Ok(())
}
