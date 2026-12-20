//! Account settings and the core management commands ported from the reference userbot:
//! prefixes, aliases, command/module toggles, blacklists, database cleanup, installation guide.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{Value, json};
use sheo_core::util::{apply_template, escape_html, fill_placeholders, html_to_plain};
use sheo_core::{Lang, Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};
use crate::security_state::{load_sgroups, load_tsec_users, now_ts};
use crate::targets::resolve_user_target;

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
            CommandDef::new("setprefix", "cmd.setprefix.desc")
                .permission(Permission::Owner)
                .usage("<префикс>"),
            CommandDef::new("setprefixes", "cmd.setprefixes.desc")
                .permission(Permission::Owner)
                .usage("<префикс… | reset>"),
            CommandDef::new("addalias", "cmd.addalias.desc")
                .permission(Permission::Owner)
                .usage("<алиас> <команда> [аргументы]"),
            CommandDef::new("delalias", "cmd.delalias.desc")
                .permission(Permission::Owner)
                .usage("<алиас[,алиас…] | -c>"),
            CommandDef::new("aliases", "cmd.aliases.desc").permission(Permission::Owner),
            CommandDef::new("loadaliases", "cmd.loadaliases.desc")
                .aliases(&["la"])
                .permission(Permission::Owner)
                .usage("<файл.json>"),
            CommandDef::new("aliasload", "cmd.aliasload.desc")
                .aliases(&["al"])
                .permission(Permission::Owner),
            CommandDef::new("togglecmd", "cmd.togglecmd.desc")
                .aliases(&["togglecmdcmd"])
                .permission(Permission::Owner)
                .usage("<команда>"),
            CommandDef::new("clearmodule", "cmd.clearmodule.desc")
                .permission(Permission::Owner)
                .usage("<модуль>"),
            CommandDef::new("blacklist", "cmd.blacklist.desc")
                .permission(Permission::Owner)
                .usage("[chat_id] [модуль]"),
            CommandDef::new("unblacklist", "cmd.unblacklist.desc")
                .permission(Permission::Owner)
                .usage("[chat_id] [модуль]"),
            CommandDef::new("blacklistuser", "cmd.blacklistuser.desc")
                .permission(Permission::Owner)
                .usage("[id|@username]"),
            CommandDef::new("unblacklistuser", "cmd.unblacklistuser.desc")
                .permission(Permission::Owner)
                .usage("[id|@username]"),
            CommandDef::new("cleardb", "cmd.cleardb.desc").permission(Permission::Owner),
            CommandDef::new("installation", "cmd.installation.desc").permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "settings" => self.show(ctx).await,
            "set" => self.set(ctx).await,
            "setprefix" => self.set_prefix(ctx).await,
            "setprefixes" => self.set_prefixes(ctx).await,
            "addalias" => self.add_alias(ctx).await,
            "delalias" => self.del_alias(ctx).await,
            "aliases" => self.list_aliases(ctx).await,
            "loadaliases" => self.load_aliases(ctx).await,
            "aliasload" => self.alias_load(ctx).await,
            "togglecmd" => self.toggle_cmd(ctx).await,
            "clearmodule" => self.clear_module(ctx).await,
            "blacklist" => self.blacklist(ctx, true).await,
            "unblacklist" => self.blacklist(ctx, false).await,
            "blacklistuser" => self.blacklist_user(ctx, true).await,
            "unblacklistuser" => self.blacklist_user(ctx, false).await,
            "cleardb" => self.clear_db(ctx).await,
            "installation" => self.installation(ctx).await,
            _ => Ok(()),
        }
    }
}

impl SettingsModule {
    async fn show(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let prefixes = ctx.account.prefixes().join(" ");
        let plugins_enabled = ctx
            .account
            .config
            .read()
            .map(|cfg| cfg.plugins.enabled)
            .unwrap_or(false);

        let view_label = if ctx.account.rich_view() {
            t(lang, "settings.view_rich")
        } else {
            t(lang, "settings.view_plain")
        };
        let columns = ctx.account.help_columns().to_string();
        let rows = vec![
            vec![t(lang, "settings.prefix"), prefix.clone()],
            vec![t(lang, "settings.prefixes"), prefixes],
            vec![t(lang, "settings.lang"), format!("{} ({})", lang.label(), lang.code())],
            vec![t(lang, "settings.view"), view_label],
            vec![t(lang, "settings.columns"), columns],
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
                    "prefix, lang, view, help.columns, brand, sub_bullet, allow_nonstandart_prefixes, icon.ok, icon.err, icon.info, icon.warn, icon.bullet, icon.arrow, icon.command, icon.module, icon.star, icon.clock, icon.user"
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
        let mut value = args[1..].join(" ");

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
            "view" | "menu.view" => {
                let mode = match value.trim().to_lowercase().as_str() {
                    "rich" | "full" | "rich_mode" | "расширенный" => "rich",
                    "plain" | "text" | "обычный" => "plain",
                    _ => return self.bad_value(ctx, "settings.view_invalid").await,
                };
                value = mode.to_string();
                "settings.view".to_string()
            }
            "help.columns" => {
                if matches!(value.trim(), "1" | "2" | "3" | "4") {
                    value = value.trim().to_string();
                    "help.columns".to_string()
                } else {
                    return self.bad_value(ctx, "settings.help_columns_invalid").await;
                }
            }
            "allow_nonstandart_prefixes" => {
                let parsed = match value.to_lowercase().as_str() {
                    "true" | "yes" | "1" | "on" | "да" => true,
                    "false" | "no" | "0" | "off" | "нет" => false,
                    _ => return self.bad_value(ctx, "settings.bad_value_bool").await,
                };
                {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    store.set("settings.allow_nonstandart_prefixes", &parsed)?;
                    store.save()?;
                }
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "settings.saved_title")))
                    .p(tf(
                        lang,
                        "settings.saved",
                        &[("key", &key), ("value", &value)],
                    ));
                return ctx.reply_page(page).await;
            }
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

    async fn reply_tf(
        &self,
        ctx: &CommandContext,
        ok: bool,
        key: &str,
        args: &[(&str, &str)],
    ) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let icon = if ok { &theme.icons.ok } else { &theme.icons.warn };
        let page = Page::new()
            .h2(format!("{icon} {}", t(lang, "settings.title")))
            .p(tf(lang, key, args));
        ctx.reply_page(page).await
    }

    async fn set_prefix(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let mut args: Vec<String> = ctx.arg_list().into_iter().map(str::to_string).collect();
        let mut explicit_target: Option<String> = None;
        if let Some(index) = args.iter().position(|arg| arg == "--user") {
            if index + 1 >= args.len() {
                return self
                    .prefix_notice(ctx, &hk_prefix(ctx.lang, "what_prefix"))
                    .await;
            }
            explicit_target = Some(args.remove(index + 1));
            args.remove(index);
        } else if args.len() == 2 {
            explicit_target = args.pop();
        }
        if args.len() != 1 {
            return self
                .prefix_notice(ctx, &hk_prefix(ctx.lang, "what_prefix"))
                .await;
        }
        self.apply_prefixes(ctx, &args, explicit_target).await
    }

    async fn set_prefixes(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let mut args: Vec<String> = ctx.arg_list().into_iter().map(str::to_string).collect();
        if args.len() == 1
            && !args.iter().any(|arg| arg == "--user")
            && matches!(args[0].as_str(), "-" | "reset" | "off")
        {
            {
                let mut store = ctx
                    .account
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                store.remove("settings.prefixes");
                store.save()?;
            }
            let prefix = ctx.account.prefix();
            return self
                .reply_tf(ctx, true, "settings.prefixes_reset", &[("prefix", &prefix)])
                .await;
        }
        let mut explicit_target: Option<String> = None;
        if let Some(index) = args.iter().position(|arg| arg == "--user") {
            if index + 1 >= args.len() {
                return self
                    .prefix_notice(ctx, &hk_prefix(ctx.lang, "what_prefixes"))
                    .await;
            }
            explicit_target = Some(args.remove(index + 1));
            args.remove(index);
        }
        if args.is_empty() {
            return self
                .prefix_notice(ctx, &hk_prefix(ctx.lang, "what_prefixes"))
                .await;
        }
        self.apply_prefixes(ctx, &args, explicit_target).await
    }

    async fn prefix_notice(&self, ctx: &CommandContext, html: &str) -> anyhow::Result<()> {
        let fallback = html_to_plain(html);
        ctx.reply_rich_html(html.to_string(), fallback).await
    }

    async fn apply_prefixes(
        &self,
        ctx: &CommandContext,
        prefixes_raw: &[String],
        explicit_target: Option<String>,
    ) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let allow_nonstandard = ctx.account.allow_nonstandard_prefixes();
        if prefixes_raw.iter().any(|prefix| {
            prefix.is_empty()
                || prefix == "s"
                || prefix.chars().any(char::is_whitespace)
                || (prefix.chars().count() != 1 && !allow_nonstandard)
        }) {
            return self
                .prefix_notice(ctx, &hk_prefix(lang, "prefix_incorrect"))
                .await;
        }
        let mut prefixes: Vec<String> = Vec::new();
        for prefix in prefixes_raw {
            if !prefixes.contains(prefix) {
                prefixes.push(prefix.clone());
            }
        }
        let mut target_name = ctx.account.user.full_name();
        let target_id = if let Some(raw) = explicit_target {
            match resolve_user_target(ctx, Some(&raw)).await {
                Ok(user) => {
                    target_name = user.display_name();
                    user.id
                }
                Err(_) => {
                    let html = fill_placeholders(
                        &hk_prefix(lang, "invalid_id_or_username"),
                        &[&escape_html(&raw)],
                    );
                    return self.prefix_notice(ctx, &html).await;
                }
            }
        } else if ctx.reply_to.is_some() {
            match ctx.reply_sender_info().await {
                Some(user) if user.id != ctx.account.id && user_has_access(ctx, user.id) => {
                    target_name = user.display_name();
                    user.id
                }
                _ => ctx.sender_id,
            }
        } else {
            ctx.sender_id
        };
        if target_id != ctx.account.id && !user_has_access(ctx, target_id) {
            return self
                .prefix_notice(ctx, &hk_prefix(lang, "id_not_found_scgroup"))
                .await;
        }
        let old_prefixes = ctx.account.prefixes_for(target_id);
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            if target_id == ctx.account.id {
                store.set("settings.prefix", &prefixes[0])?;
                store.set("settings.prefixes", &prefixes)?;
            } else {
                let mut personal: HashMap<String, Vec<String>> = store
                    .get("settings.command_prefixes")
                    .unwrap_or_default();
                personal.insert(target_id.to_string(), prefixes.clone());
                store.set("settings.command_prefixes", &personal)?;
            }
            store.save()?;
        }
        let new_prefix = ctx.account.prefix_for(target_id);
        let template_key = match (target_id == ctx.account.id, old_prefixes.len() > 1) {
            (true, false) => "prefix_set",
            (true, true) => "prefixes_set",
            (false, false) => "entity_prefix_set",
            (false, true) => "entity_prefixes_set",
        };
        let template = hk_prefix(lang, template_key);
        let html = fill_placeholders(&template, &["👍"]);
        let html = apply_template(
            &html,
            &[
                ("newprefix", &escape_html(&new_prefix)),
                ("oldprefix", &escape_html(&old_prefixes.join(" "))),
                ("entity_name", &escape_html(&target_name)),
                ("entity_id", &target_id.to_string()),
            ],
        );
        self.prefix_notice(ctx, &html).await
    }

    async fn add_alias(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let raw = ctx.args.trim();
        if raw.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.usage_addalias", &[("prefix", &prefix)])
                .await;
        }
        let mut split = raw.splitn(2, char::is_whitespace);
        let alias_part = split.next().unwrap_or("").trim();
        let rest = split.next().unwrap_or("").trim();
        if rest.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.usage_addalias", &[("prefix", &prefix)])
                .await;
        }
        let mut rest_split = rest.splitn(2, char::is_whitespace);
        let target_raw = rest_split.next().unwrap_or("").trim().to_lowercase();
        let preset = rest_split.next().unwrap_or("").trim();
        let Some(command) = ctx.registry.find(&target_raw) else {
            return self
                .reply_tf(
                    ctx,
                    false,
                    "settings.alias_unknown_target",
                    &[("target", &target_raw)],
                )
                .await;
        };
        let target_value = if preset.is_empty() {
            command.def.name.to_string()
        } else {
            format!("{} {}", command.def.name, preset)
        };

        let mut added = Vec::new();
        let mut skipped = Vec::new();
        let mut invalid = Vec::new();
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut map: BTreeMap<String, String> =
                store.get("settings.aliases").unwrap_or_default();
            for alias in alias_part
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
            {
                if !valid_alias_name(&alias) {
                    invalid.push(alias);
                    continue;
                }
                if ctx.registry.find(&alias).is_some() || map.contains_key(&alias) {
                    skipped.push(alias);
                    continue;
                }
                map.insert(alias.clone(), target_value.clone());
                added.push(alias);
            }
            if !added.is_empty() {
                store.set("settings.aliases", &map)?;
                store.save()?;
            }
        }

        if added.is_empty() && skipped.is_empty() && invalid.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.usage_addalias", &[("prefix", &prefix)])
                .await;
        }
        let mut lines = Vec::new();
        for alias in &added {
            lines.push(tf(
                ctx.lang,
                "settings.alias_created",
                &[("alias", alias), ("target", &target_value)],
            ));
        }
        for alias in &skipped {
            lines.push(tf(ctx.lang, "settings.alias_skipped", &[("alias", alias)]));
        }
        for alias in &invalid {
            lines.push(tf(ctx.lang, "settings.alias_invalid", &[("alias", alias)]));
        }
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let icon = if added.is_empty() { &theme.icons.warn } else { &theme.icons.ok };
        let page = Page::new()
            .h2(format!("{icon} {}", t(lang, "settings.aliases_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn del_alias(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let raw = ctx.args.trim();
        if raw.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.usage_delalias", &[("prefix", &prefix)])
                .await;
        }
        if raw == "-c" || raw == "--clear" {
            {
                let mut store = ctx
                    .account
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                store.remove("settings.aliases");
                store.save()?;
            }
            return self.reply_tf(ctx, true, "settings.aliases_cleared", &[]).await;
        }

        let mut removed = Vec::new();
        let mut missed = Vec::new();
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut map: BTreeMap<String, String> =
                store.get("settings.aliases").unwrap_or_default();
            let mut seen: Vec<String> = Vec::new();
            for alias in raw
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
            {
                if seen.contains(&alias) {
                    continue;
                }
                seen.push(alias.clone());
                if map.remove(&alias).is_some() {
                    removed.push(alias);
                } else {
                    missed.push(alias);
                }
            }
            if !removed.is_empty() {
                store.set("settings.aliases", &map)?;
                store.save()?;
            }
        }
        if removed.is_empty() && missed.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.usage_delalias", &[("prefix", &prefix)])
                .await;
        }
        let mut lines = Vec::new();
        for alias in &removed {
            lines.push(tf(ctx.lang, "settings.alias_removed", &[("alias", alias)]));
        }
        for alias in &missed {
            lines.push(tf(ctx.lang, "settings.alias_not_found", &[("alias", alias)]));
        }
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let icon = if removed.is_empty() { &theme.icons.warn } else { &theme.icons.ok };
        let page = Page::new()
            .h2(format!("{icon} {}", t(lang, "settings.aliases_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn list_aliases(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let map = ctx.account.aliases();
        if map.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.no_aliases", &[("prefix", &prefix)])
                .await;
        }
        let items: Vec<String> = map
            .iter()
            .map(|(alias, target)| format!("{alias} → {target}"))
            .collect();
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "settings.aliases_title")))
            .list(items)
            .footer(tf(lang, "settings.footer", &[("prefix", &prefix)]));
        ctx.reply_page(page).await
    }

    async fn load_aliases(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let (raw, path_text): (String, String) = if let Some(raw_path) = ctx.first_arg() {
            let path = PathBuf::from(raw_path);
            match std::fs::read_to_string(&path) {
                Ok(raw) => (raw, path.display().to_string()),
                Err(err) => {
                    return self
                        .reply_tf(ctx, false, "settings.load_failed", &[("error", &err.to_string())])
                        .await;
                }
            }
        } else if ctx.reply_to.is_some() {
            match ctx.reply_file().await {
                Ok(Some((name, bytes))) => match String::from_utf8(bytes) {
                    Ok(raw) => (raw, name),
                    Err(err) => {
                        return self
                            .reply_tf(ctx, false, "settings.load_failed", &[("error", &err.to_string())])
                            .await;
                    }
                },
                Ok(None) => {
                    return self
                        .reply_tf(ctx, false, "settings.usage_loadaliases", &[("prefix", &prefix)])
                        .await;
                }
                Err(err) => {
                    return self
                        .reply_tf(ctx, false, "settings.load_failed", &[("error", &err.to_string())])
                        .await;
                }
            }
        } else {
            return self
                .reply_tf(ctx, false, "settings.usage_loadaliases", &[("prefix", &prefix)])
                .await;
        };
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(err) => {
                return self
                    .reply_tf(ctx, false, "settings.load_failed", &[("error", &err.to_string())])
                    .await;
            }
        };
        let mut pairs: Vec<(String, String)> = Vec::new();
        match &value {
            Value::Array(items) => {
                for item in items {
                    let alias = item.get("alias").and_then(Value::as_str);
                    let command = item.get("command").and_then(Value::as_str);
                    if let (Some(alias), Some(command)) = (alias, command) {
                        pairs.push((alias.to_string(), command.to_string()));
                    }
                }
            }
            Value::Object(map) => {
                for (alias, command) in map {
                    if let Some(command) = command.as_str() {
                        pairs.push((alias.clone(), command.to_string()));
                    }
                }
            }
            _ => {}
        }
        let mut loaded = Vec::new();
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut aliases: BTreeMap<String, String> =
                store.get("settings.aliases").unwrap_or_default();
            for (alias, command) in pairs {
                let alias = alias.trim().to_lowercase();
                if !valid_alias_name(&alias)
                    || ctx.registry.find(&alias).is_some()
                    || aliases.contains_key(&alias)
                {
                    continue;
                }
                let mut parts = command.trim().splitn(2, char::is_whitespace);
                let target = parts.next().unwrap_or("").to_lowercase();
                let preset = parts.next().unwrap_or("").trim();
                let Some(found) = ctx.registry.find(&target) else {
                    continue;
                };
                let value = if preset.is_empty() {
                    found.def.name.to_string()
                } else {
                    format!("{} {}", found.def.name, preset)
                };
                aliases.insert(alias.clone(), value);
                loaded.push(alias);
            }
            store.set("settings.aliases", &aliases)?;
            store.save()?;
        }
        let count = loaded.len().to_string();
        let page = {
            let lang = ctx.lang;
            let theme = ctx.account.theme();
            let mut page = Page::new()
                .h2(format!("{} {}", theme.icons.ok, t(lang, "settings.aliases_title")))
                .p(tf(
                    lang,
                    "settings.aliases_loaded",
                    &[("path", &path_text), ("count", &count)],
                ));
            if !loaded.is_empty() {
                page = page.list(loaded);
            }
            page
        };
        ctx.reply_page(page).await
    }

    async fn alias_load(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let map = ctx.account.aliases();
        if map.is_empty() {
            return self
                .reply_tf(ctx, false, "settings.no_aliases", &[("prefix", &prefix)])
                .await;
        }
        let dir = ctx.account.paths.root.join("backups");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("aliases.json");
        let items: Vec<Value> = map
            .iter()
            .map(|(alias, command)| json!({ "alias": alias, "command": command }))
            .collect();
        let bytes = serde_json::to_vec_pretty(&items)?;
        sheo_core::util::atomic_write(&path, &bytes)?;
        let path_text = path.display().to_string();
        let count = map.len().to_string();
        self.reply_tf(
            ctx,
            true,
            "settings.aliasload_saved",
            &[("path", &path_text), ("count", &count)],
        )
        .await
    }

    async fn toggle_cmd(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        if args.is_empty() || args.len() > 2 {
            return self
                .reply_tf(ctx, false, "settings.usage_togglecmd", &[("prefix", &prefix)])
                .await;
        }
        let (module_hint, cmd_raw) = if args.len() == 2 {
            (Some(args[0].to_lowercase()), args[1].to_lowercase())
        } else {
            (None, args[0].to_lowercase())
        };
        let Some(command) = ctx.registry.find(&cmd_raw) else {
            return self
                .reply_tf(ctx, false, "settings.cmd404", &[("name", &cmd_raw)])
                .await;
        };
        if let Some(hint) = &module_hint {
            if command.module.name() != hint {
                return self
                    .reply_tf(ctx, false, "settings.cmd404", &[("name", &cmd_raw)])
                    .await;
            }
        }
        let cmd_name = command.def.name;
        let module_name = command.module.name();
        let now_disabled = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut disabled: Vec<String> =
                store.get("settings.disabled_commands").unwrap_or_default();
            let was = disabled.iter().any(|name| name == cmd_name);
            if was {
                disabled.retain(|name| name != cmd_name);
            } else {
                disabled.push(cmd_name.to_string());
            }
            store.set("settings.disabled_commands", &disabled)?;
            store.save()?;
            !was
        };
        let key = if now_disabled {
            "settings.cmd_disabled"
        } else {
            "settings.cmd_enabled"
        };
        self.reply_tf(ctx, true, key, &[("name", cmd_name), ("module", module_name)])
            .await
    }

    async fn clear_module(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let Some(raw) = ctx.first_arg() else {
            return self
                .reply_tf(ctx, false, "settings.usage_clearmodule", &[("prefix", &prefix)])
                .await;
        };
        let name = raw.to_lowercase();
        if name == "settings" {
            return self
                .reply_tf(ctx, false, "settings.cannot_clear_settings", &[])
                .await;
        }
        let Some(module) = ctx.registry.module_by_name(&name) else {
            return self
                .reply_tf(ctx, false, "settings.mod404", &[("name", &name)])
                .await;
        };
        let canonical = module.name().to_string();
        let removed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut removed = store.remove_with_prefix(&format!("{canonical}."));

            let mut disabled_modules: Vec<String> =
                store.get("loader.disabled").unwrap_or_default();
            if disabled_modules.iter().any(|item| item == &canonical) {
                disabled_modules.retain(|item| item != &canonical);
                store.set("loader.disabled", &disabled_modules)?;
                removed += 1;
            }

            let mut disabled_cmds: Vec<String> = store
                .get("settings.disabled_commands")
                .unwrap_or_default();
            let before = disabled_cmds.len();
            disabled_cmds.retain(|cmd| {
                ctx.registry
                    .find(cmd)
                    .map(|registered| registered.module.name() != canonical)
                    .unwrap_or(true)
            });
            if disabled_cmds.len() != before {
                removed += before - disabled_cmds.len();
                store.set("settings.disabled_commands", &disabled_cmds)?;
            }

            let mut hidden: Vec<String> = store.get("help.hidden").unwrap_or_default();
            if hidden.iter().any(|item| item == &canonical) {
                hidden.retain(|item| item != &canonical);
                store.set("help.hidden", &hidden)?;
                removed += 1;
            }
            store.save()?;
            removed
        };
        if removed > 0 {
            self.reply_tf(
                ctx,
                true,
                "settings.cmcleared",
                &[("name", &canonical), ("count", &removed.to_string())],
            )
            .await
        } else {
            self.reply_tf(ctx, false, "settings.cmnothing", &[("name", &canonical)])
                .await
        }
    }

    async fn blacklist(&self, ctx: &CommandContext, add: bool) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        if args.len() > 2 {
            return self
                .reply_tf(ctx, false, "settings.usage_blacklist", &[("prefix", &prefix)])
                .await;
        }
        let mut chat = ctx.chat_id;
        let mut module: Option<&str> = None;
        match args.len() {
            1 => match args[0].parse::<i64>() {
                Ok(id) => chat = id,
                Err(_) => module = Some(args[0]),
            },
            2 => match args[0].parse::<i64>() {
                Ok(id) => {
                    chat = id;
                    module = Some(args[1]);
                }
                Err(_) => {
                    return self
                        .reply_tf(ctx, false, "settings.usage_blacklist", &[("prefix", &prefix)])
                        .await;
                }
            },
            _ => {}
        }

        if let Some(module_name) = module {
            let lower = module_name.to_lowercase();
            let Some(module_ref) = ctx.registry.module_by_name(&lower) else {
                return self
                    .reply_tf(ctx, false, "settings.mod404", &[("name", &lower)])
                    .await;
            };
            let canonical = module_ref.name();
            let key = format!("{chat}:{canonical}");
            let changed = {
                let mut store = ctx
                    .account
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                let mut list: Vec<String> = store
                    .get("settings.blacklist_modules")
                    .unwrap_or_default();
                let changed = if add {
                    if list.contains(&key) {
                        false
                    } else {
                        list.push(key.clone());
                        true
                    }
                } else if list.contains(&key) {
                    list.retain(|item| item != &key);
                    true
                } else {
                    false
                };
                if changed {
                    store.set("settings.blacklist_modules", &list)?;
                    store.save()?;
                }
                changed
            };
            let msg_key = match (add, changed) {
                (true, true) => "settings.module_blacklisted",
                (true, false) => "settings.module_already_blacklisted",
                (false, true) => "settings.module_unblacklisted",
                (false, false) => "settings.module_not_blacklisted",
            };
            let chat_text = chat.to_string();
            return self
                .reply_tf(
                    ctx,
                    changed || !add,
                    msg_key,
                    &[("module", canonical), ("chat", &chat_text)],
                )
                .await;
        }

        let changed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut list: Vec<i64> = store.get("settings.blacklist_chats").unwrap_or_default();
            let changed = if add {
                if list.contains(&chat) {
                    false
                } else {
                    list.push(chat);
                    true
                }
            } else if list.contains(&chat) {
                list.retain(|item| *item != chat);
                true
            } else {
                false
            };
            if changed {
                store.set("settings.blacklist_chats", &list)?;
                store.save()?;
            }
            changed
        };
        let msg_key = match (add, changed) {
            (true, true) => "settings.chat_blacklisted",
            (true, false) => "settings.chat_already_blacklisted",
            (false, true) => "settings.chat_unblacklisted",
            (false, false) => "settings.chat_not_blacklisted",
        };
        let chat_text = chat.to_string();
        self.reply_tf(ctx, changed || !add, msg_key, &[("chat", &chat_text)])
            .await
    }

    async fn blacklist_user(&self, ctx: &CommandContext, add: bool) -> anyhow::Result<()> {
        let prefix = ctx.account.prefix();
        let raw_opt = ctx.first_arg().map(str::to_string);
        let target: i64 = if let Some(raw) = raw_opt {
            match resolve_user_target(ctx, Some(&raw)).await {
                Ok(user) => user.id,
                Err(_) => {
                    return self
                        .reply_tf(ctx, false, "settings.target_not_found", &[("target", &raw)])
                        .await;
                }
            }
        } else if let Ok(user) = resolve_user_target(ctx, None).await {
            user.id
        } else if ctx.is_private {
            ctx.chat_id
        } else {
            let key = if add {
                "settings.who_to_blacklist"
            } else {
                "settings.who_to_unblacklist"
            };
            return self.reply_tf(ctx, false, key, &[("prefix", &prefix)]).await;
        };
        if target == 0 {
            return self
                .reply_tf(ctx, false, "settings.target_not_found", &[("target", "0")])
                .await;
        }
        if add && (target == ctx.account.id || ctx.account.owners_list().contains(&target)) {
            return self
                .reply_tf(ctx, false, "settings.owner_blacklist", &[])
                .await;
        }
        let changed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut list: Vec<i64> = store.get("settings.blacklist_users").unwrap_or_default();
            let changed = if add {
                if list.contains(&target) {
                    false
                } else {
                    list.push(target);
                    true
                }
            } else if list.contains(&target) {
                list.retain(|item| *item != target);
                true
            } else {
                false
            };
            if changed {
                store.set("settings.blacklist_users", &list)?;
                store.save()?;
            }
            changed
        };
        let msg_key = match (add, changed) {
            (true, true) => "settings.user_blacklisted",
            (true, false) => "settings.user_already_blacklisted",
            (false, true) => "settings.user_unblacklisted",
            (false, false) => "settings.user_not_blacklisted",
        };
        let id_text = target.to_string();
        self.reply_tf(ctx, changed || !add, msg_key, &[("id", &id_text)])
            .await
    }

    async fn clear_db(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let confirm = ctx
            .first_arg()
            .map(|arg| matches!(arg.to_lowercase().as_str(), "yes" | "да" | "confirm"))
            .unwrap_or(false);
        if !confirm {
            return self
                .reply_tf(
                    ctx,
                    false,
                    "settings.db_confirm",
                    &[("prefix", &ctx.account.prefix())],
                )
                .await;
        }
        let count = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let count = store.clear();
            store.save()?;
            count
        };
        self.reply_tf(ctx, true, "settings.db_cleared", &[("count", &count.to_string())])
            .await
    }

    async fn installation(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "settings.installation_title")))
            .list(vec![
                t(lang, "settings.install_docker"),
                t(lang, "settings.install_source"),
                t(lang, "settings.install_env"),
                t(lang, "settings.install_login"),
            ])
            .footer(tf(lang, "settings.installation_footer", &[("prefix", &ctx.account.prefix())]));
        ctx.reply_page(page).await
    }
}

fn hk_prefix(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.settings.{key}"))
}

fn user_has_access(ctx: &CommandContext, user_id: i64) -> bool {
    if user_id == ctx.account.id || ctx.account.owners_list().contains(&user_id) {
        return true;
    }
    let Ok(store) = ctx.account.store.lock() else {
        return false;
    };
    if load_sgroups(&store)
        .values()
        .any(|group| group.users.contains(&user_id))
    {
        return true;
    }
    let now = now_ts();
    load_tsec_users(&store)
        .iter()
        .any(|rule| rule.target == user_id && rule.rule.is_active(now))
}

fn valid_alias_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
