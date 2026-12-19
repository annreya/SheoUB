use std::collections::{BTreeMap, HashMap};

use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub const KNOWN_PERMISSIONS: [&str; 3] = ["none", "read_store", "send_message"];

pub struct PluginsModule;

#[async_trait]
impl Module for PluginsModule {
    fn name(&self) -> &'static str {
        "plugins"
    }

    fn description_key(&self) -> &'static str {
        "module.plugins.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("plugins", "cmd.plugins.desc").permission(Permission::Owner),
            CommandDef::new("plugin", "cmd.plugin.desc")
                .permission(Permission::Owner)
                .usage("<grant|revoke> <плагин> <право>"),
            CommandDef::new("plug", "cmd.plug.desc")
                .permission(Permission::Owner)
                .usage("<плагин> [аргументы]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "plugins" => self.list(ctx).await,
            "plugin" => self.manage(ctx).await,
            "plug" => self.run(ctx).await,
            _ => Ok(()),
        }
    }
}

fn grants_from_store(ctx: &CommandContext) -> HashMap<String, Vec<String>> {
    ctx.account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<HashMap<String, Vec<String>>>("plugins.grants"))
        .unwrap_or_default()
}

fn plugins_enabled(ctx: &CommandContext) -> bool {
    ctx.account
        .config
        .read()
        .map(|cfg| cfg.plugins.enabled)
        .unwrap_or(false)
}

impl PluginsModule {
    async fn list(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let enabled = plugins_enabled(ctx);
        let dir = ctx.account.paths.plugins();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .filter(|name| name.ends_with(".wasm"))
                    .map(|name| name.trim_end_matches(".wasm").to_string())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();

        let grants = grants_from_store(ctx);
        let mut rows = Vec::new();
        for name in &names {
            let granted = grants
                .get(name)
                .map(|list| list.join(", "))
                .unwrap_or_else(|| "—".to_string());
            rows.push(vec![name.clone(), granted]);
        }

        let mut page = Page::new()
            .h2(format!("{} {}", theme.icons.module, t(lang, "plugins.title")))
            .p(if enabled {
                tf(lang, "plugins.enabled", &[("dir", &dir.display().to_string())])
            } else {
                tf(lang, "plugins.disabled", &[("dir", &dir.display().to_string())])
            });
        if rows.is_empty() {
            page = page.p(t(lang, "plugins.none"));
        } else {
            page = page.table(
                vec![t(lang, "plugins.plugin"), t(lang, "plugins.grants")],
                rows,
            );
        }
        page = page
            .divider()
            .p(tf(
                lang,
                "plugins.usage",
                &[("prefix", &ctx.account.prefix())],
            ));
        ctx.reply_page(page).await
    }

    async fn manage(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();
        if args.len() < 3 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "plugins.title")))
                .p(tf(
                    lang,
                    "plugins.usage",
                    &[("prefix", &ctx.account.prefix())],
                ));
            return ctx.reply_page(page).await;
        }
        let action = args[0].to_lowercase();
        let plugin = args[1].trim_end_matches(".wasm").to_lowercase();
        let permission = args[2].to_lowercase();
        if (action != "grant" && action != "revoke") || !KNOWN_PERMISSIONS.contains(&permission.as_str()) {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "plugins.title")))
                .p(tf(lang, "plugins.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }

        let key = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut grants: HashMap<String, Vec<String>> =
                store.get("plugins.grants").unwrap_or_default();
            let entry = grants.entry(plugin.clone()).or_default();
            let key = if action == "grant" {
                if entry.contains(&permission) {
                    "plugins.already"
                } else {
                    entry.push(permission.clone());
                    "plugins.granted"
                }
            } else if entry.contains(&permission) {
                entry.retain(|item| item != &permission);
                "plugins.revoked"
            } else {
                "plugins.not_granted"
            };
            if entry.is_empty() {
                grants.remove(&plugin);
            }
            store.set("plugins.grants", &grants)?;
            store.save()?;
            key
        };

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "plugins.title")))
            .p(tf(
                lang,
                key,
                &[("plugin", &plugin), ("permission", &permission)],
            ));
        ctx.reply_page(page).await
    }

    async fn run(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();

        if !plugins_enabled(ctx) {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "plugins.title")))
                .p(t(lang, "plugins.disabled_run"));
            return ctx.reply_page(page).await;
        }

        let Some(raw_name) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "plugins.title")))
                .p(tf(lang, "plugins.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let name = raw_name.trim_end_matches(".wasm").to_lowercase();
        if name.is_empty()
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "plugins.title")))
                .p(t(lang, "plugins.bad_name"));
            return ctx.reply_page(page).await;
        }

        let path = ctx.account.paths.plugins().join(format!("{name}.wasm"));
        if !path.is_file() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "plugins.title")))
                .p(tf(lang, "plugins.not_found", &[("name", &name)]));
            return ctx.reply_page(page).await;
        }

        let grants = grants_from_store(ctx).get(&name).cloned().unwrap_or_default();
        let args = ctx.rest_after_first().to_string();
        let store_snapshot: BTreeMap<String, String> = {
            match ctx.account.store.lock() {
                Ok(store) => store
                    .snapshot()
                    .iter()
                    .map(|(key, value)| {
                        let text = match value {
                            serde_json::Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        (key.clone(), text)
                    })
                    .collect(),
                Err(_) => BTreeMap::new(),
            }
        };

        let input = sheo_plugins::PluginInput {
            args,
            grants,
            store: store_snapshot,
        };
        let path_for_task = path.clone();
        let output = tokio::task::spawn_blocking(move || {
            sheo_plugins::run_plugin(&path_for_task, &input)
        })
        .await;

        match output {
            Ok(Ok(result)) => {
                let mut sent = 0u32;
                for message in &result.messages {
                    if ctx.reply_text(message.clone()).await.is_ok() {
                        sent += 1;
                    }
                }
                let mut page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "plugins.run_title")))
                    .p(tf(lang, "plugins.run_result", &[("code", &result.result.to_string())]))
                    .p(tf(lang, "plugins.run_sent", &[("count", &sent.to_string())]));
                if !result.logs.is_empty() {
                    page = page.details(
                        t(lang, "plugins.run_logs"),
                        false,
                        vec![sheo_ui::Block::Code {
                            language: None,
                            text: result.logs.join("\n"),
                        }],
                    );
                }
                ctx.reply_page(page).await
            }
            Ok(Err(err)) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "plugins.run_title")))
                    .p(tf(lang, "plugins.run_error", &[("error", &err.to_string())]));
                ctx.reply_page(page).await
            }
            Err(join_error) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "plugins.run_title")))
                    .p(tf(lang, "plugins.run_error", &[("error", &join_error.to_string())]));
                ctx.reply_page(page).await
            }
        }
    }
}
