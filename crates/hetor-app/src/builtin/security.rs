//! Security: sudo list, additional owners, security groups (`sgroup`), temporary rules (`tsec`)
//! and inline query policy.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use hetor_core::util::{apply_template, escape_html, fill_placeholders, html_to_plain};
use hetor_core::{Lang, Permission, Store, t, tf};
use hetor_ui::Page;

use crate::botapi::{BotApi, rich_button_row};
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;
use crate::targets::{TargetError, resolve_user_target};
use crate::security_state::{
    KEY_ALLOW_INLINE_QUERY, KEY_SGROUPS, KEY_TSEC_CHAT, KEY_TSEC_USER, Rule, SGroup, TRule,
    load_sgroups, load_tsec_chats, load_tsec_users, now_ts,
};

pub struct SecurityModule;

#[async_trait]
impl Module for SecurityModule {
    fn name(&self) -> &'static str {
        "security"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_security._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("owneradd", "hk.heroku_security._cmd_doc_owneradd")
                .permission(Permission::Owner)
                .usage("[-f] [-n] [-p префикс]... <@юзернейм|ID|ответ>"),
            CommandDef::new("ownerrm", "hk.heroku_security._cmd_doc_ownerrm")
                .permission(Permission::Owner)
                .usage("<@юзернейм|ID|ответ>"),
            CommandDef::new("ownerlist", "hk.heroku_security._cmd_doc_ownerlist")
                .permission(Permission::Owner),
            CommandDef::new("newsgroup", "hk.heroku_security._cmd_doc_newsgroup")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("sgroups", "hk.heroku_security._cmd_doc_sgroups").permission(Permission::Owner),
            CommandDef::new("sgroup", "hk.heroku_security._cmd_doc_sgroup")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("delsgroup", "hk.heroku_security._cmd_doc_delsgroup")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("sgroupadd", "hk.heroku_security._cmd_doc_sgroupadd")
                .permission(Permission::Owner)
                .usage("<группа> <id|@username>"),
            CommandDef::new("sgroupdel", "hk.heroku_security._cmd_doc_sgroupdel")
                .permission(Permission::Owner)
                .usage("<группа> <id|@username>"),
            CommandDef::new("tsec", "hk.heroku_security._cmd_doc_tsec")
                .permission(Permission::Owner)
                .usage("[user|chat|sgroup …]"),
            CommandDef::new("tsecrm", "hk.heroku_security._cmd_doc_tsecrm")
                .permission(Permission::Owner)
                .usage("<user|chat|sgroup> …"),
            CommandDef::new("tsecclr", "hk.heroku_security._cmd_doc_tsecclr")
                .permission(Permission::Owner)
                .usage("<user|chat|sgroup> …"),
            CommandDef::new("security", "hk.heroku_security._cmd_doc_security")
                .permission(Permission::Owner)
                .usage("[команда]"),
            CommandDef::new("querysec", "hk.heroku_security._cmd_doc_querysec")
                .permission(Permission::Owner)
                .usage("[on|off]"),
            CommandDef::new("inlinesec", "hk.heroku_security._cmd_doc_inlinesec")
                .permission(Permission::Owner)
                .usage("[on|off]"),
            CommandDef::new("blacklistuser", "hk.settings._cmd_doc_blacklistuser")
                .permission(Permission::Owner)
                .usage("[ID|реплай]"),
            CommandDef::new("unblacklistuser", "hk.settings._cmd_doc_unblacklistuser")
                .permission(Permission::Owner)
                .usage("[ID|реплай]"),
        ]
        .into_iter()
        .chain(crate::builtin::settings::SettingsModule.commands())
        .collect()
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "owneradd" | "ownerrm" | "ownerlist" => self.manage_owners(ctx).await,
            "newsgroup" => self.new_sgroup(ctx).await,
            "sgroups" => self.list_sgroups(ctx).await,
            "sgroup" => self.show_sgroup(ctx).await,
            "delsgroup" => self.del_sgroup(ctx).await,
            "sgroupadd" | "sgroupdel" => self.sgroup_user(ctx).await,
            "tsec" => self.tsec(ctx).await,
            "tsecrm" => self.tsec_rm(ctx).await,
            "tsecclr" => self.tsec_clr(ctx).await,
            "security" => self.overview(ctx).await,
            "querysec" | "inlinesec" => self.query_sec(ctx).await,
            "blacklistuser" => self.blacklist_user(ctx, true).await,
            "unblacklistuser" => self.blacklist_user(ctx, false).await,
            _ => {
                return crate::builtin::settings::SettingsModule
                    .on_command(ctx)
                    .await
            }
        }
    }
}

/// Result of parsing rule arguments.
enum ArgError {
    BadTime(String),
    NoRule,
}

#[derive(Clone, Debug)]
struct ParsedRule {
    rule_type: String,
    rule: String,
}

impl SecurityModule {
    async fn reply(
        &self,
        ctx: &CommandContext,
        ok: bool,
        title_key: &str,
        text: String,
    ) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let icon = if ok { &theme.icons.ok } else { &theme.icons.warn };
        let page = Page::new()
            .h2(format!("{icon} {}", t(lang, title_key)))
            .p(text);
        ctx.reply_page(page).await
    }

    async fn warn(&self, ctx: &CommandContext, key: &str, args: &[(&str, &str)]) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.warn, t(lang, "security.title")))
            .p(tf(lang, key, args));
        ctx.reply_page(page).await
    }

    async fn respond_html(&self, ctx: &CommandContext, html: &str) -> anyhow::Result<()> {
        let fallback = html_to_plain(html);
        ctx.reply_rich_html(html.to_string(), fallback).await
    }

    async fn target_error(&self, ctx: &CommandContext, err: TargetError) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let html = match err {
            TargetError::NoUser => hk_security(lang, "no_user"),
            TargetError::NotAUser => hk_security(lang, "not_a_user"),
            TargetError::NotFound(raw) => {
                fill_s(&hk_security(lang, "target_not_found"), &[&escape_html(&raw)])
            }
        };
        self.respond_html(ctx, &html).await
    }

    async fn manage_owners(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ownerlist" => self.owner_list(ctx).await,
            "owneradd" => self.owner_add(ctx).await,
            _ => self.owner_remove(ctx).await,
        }
    }

    async fn owner_list(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let mut ids = vec![ctx.account.id];
        for id in ctx.account.owners_list() {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let meta: HashMap<String, String> = ctx
            .account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get("security.owners_meta"))
            .unwrap_or_default();
        let mut lines = Vec::new();
        for id in ids {
            let name = if id == ctx.account.id {
                ctx.account.user.full_name()
            } else {
                meta.get(&id.to_string())
                    .cloned()
                    .unwrap_or_else(|| id.to_string())
            };
            let url = format!("tg://user?id={id}");
            let mut line = fill_s(&hk_security(lang, "li"), &[&url, &escape_html(&name)]);
            let prefixes = ctx.account.prefixes_for(id);
            if !prefixes.is_empty() {
                let formatted = format!("<code>{}</code>", escape_html(&format_prefixes(&prefixes)));
                line.push_str(&format!(
                    " ({})",
                    fill_s(&hk_security(lang, "list_prefix"), &[&formatted])
                ));
            }
            lines.push(line);
        }
        let html = fill_s(&hk_security(lang, "owner_list"), &[&lines.join("\n")]);
        self.respond_html(ctx, &html).await
    }

    async fn owner_add(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let args = ctx.arg_list();
        let mut force = false;
        let mut nonick = false;
        let mut prefixes: Vec<String> = Vec::new();
        let mut targets: Vec<String> = Vec::new();
        let mut index = 0;
        while index < args.len() {
            let arg = args[index];
            match arg {
                "-f" | "--force" => force = true,
                "-n" | "--nonick" => nonick = true,
                "-p" | "--prefix" => {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        return self.respond_html(ctx, &hk_security(lang, "owneradd_usage")).await;
                    };
                    if matches!(
                        *value,
                        "-f" | "--force" | "-n" | "--nonick" | "-p" | "--prefix"
                    ) {
                        return self.respond_html(ctx, &hk_security(lang, "owneradd_usage")).await;
                    }
                    if !prefixes.iter().any(|item| item == value) {
                        prefixes.push((*value).to_string());
                    }
                }
                other => targets.push(other.to_string()),
            }
            index += 1;
        }
        if targets.len() > 1 {
            return self.respond_html(ctx, &hk_security(lang, "owneradd_usage")).await;
        }
        let target_raw = targets.first().map(String::as_str);
        let user = match resolve_user_target(ctx, target_raw).await {
            Ok(user) => user,
            Err(err) => return self.target_error(ctx, err).await,
        };
        if user.id == ctx.account.id {
            return self.respond_html(ctx, &hk_security(lang, "self")).await;
        }
        let allow_long = ctx.account.allow_nonstandard_prefixes();
        if prefixes.iter().any(|prefix| {
            prefix.is_empty()
                || prefix == "s"
                || prefix.chars().any(char::is_whitespace)
                || (prefix.chars().count() != 1 && !allow_long)
        }) {
            return self
                .respond_html(ctx, &hk_security(lang, "owner_prefix_invalid"))
                .await;
        }
        if ctx.account.owners_list().contains(&user.id) {
            let html = apply_template(
                &hk_security(lang, "owner_exists"),
                &[
                    ("0", &user.id.to_string()),
                    ("1", &escape_html(&user.display_name())),
                    ("prefix", &ctx.account.prefix()),
                ],
            );
            return self.respond_html(ctx, &html).await;
        }
        let name = user.display_name();
        if !force {
            let mut warning = fill_s(
                &hk_security(lang, "warning"),
                &[&user.id.to_string(), &escape_html(&name), "owner"],
            );
            if !prefixes.is_empty() {
                warning.push_str("<br><br>");
                warning.push_str(&fill_s(
                    &hk_security(lang, "owner_prefix"),
                    &[&escape_html(&format_prefixes(&prefixes))],
                ));
            }
            let token = crate::inline_panel::new_token("c");
            ctx.account.register_callback(
                token.clone(),
                json!({
                    "act": "owner_add",
                    "target": user.id,
                    "name": name,
                    "nonick": nonick,
                    "prefixes": prefixes,
                }),
            );
            let html = format!(
                "<p>{warning}</p>\n{}\n",
                rich_button_row(&[
                    (hk_security(lang, "cancel"), format!("c:{token}:cancel")),
                    (hk_security(lang, "confirm"), format!("c:{token}:ok")),
                ])
            );
            let title = hk_security(lang, "name");
            if crate::inline_panel::send_article(
                &ctx.account,
                ctx.peer,
                ctx.chat_id,
                &title,
                "hetor",
                html,
                ctx.reply_target(),
                ctx.topic_id,
            )
            .await
            .is_ok()
            {
                return Ok(());
            }
            let _ = ctx.account.take_callback(&token);
            let manual = format!(
                "{warning}<br><br>{}",
                hk_security(lang, "owneradd_usage")
            );
            return self.respond_html(ctx, &manual).await;
        }
        add_owner(ctx.account.as_ref(), user.id, &name, nonick, &prefixes)?;
        let body = owner_added_body(ctx.account.as_ref(), user.id, &name, &prefixes);
        if nonick {
            let nn = fill_s(
                &hk_security(lang, "user_nn"),
                &[&user.id.to_string(), &escape_html(&name)],
            );
            let html = format!("<p>{body}</p>\n<p>{nn}</p>\n");
            return self.respond_html(ctx, &html).await;
        }
        let mut html = format!(
            "<p>{body}</p>\n<p>{}</p>\n",
            hk_security(lang, "suggest_nonick")
        );
        let token = crate::inline_panel::new_token("c");
        ctx.account.register_callback(
            token.clone(),
            json!({ "act": "nonick_prompt", "target": user.id, "name": name, "base_html": body }),
        );
        html.push_str(&rich_button_row(&[
            (
                hk_security(lang, "nonick_skip_btn"),
                format!("c:{token}:skip"),
            ),
            (
                hk_security(lang, "enable_nonick_btn"),
                format!("c:{token}:nn"),
            ),
        ]));
        html.push('\n');
        let title = hk_security(lang, "name");
        if crate::inline_panel::send_article(
            &ctx.account,
            ctx.peer,
            ctx.chat_id,
            &title,
            "hetor",
            html.clone(),
            ctx.reply_target(),
            ctx.topic_id,
        )
        .await
        .is_err()
        {
            let _ = ctx.account.take_callback(&token);
            return self.respond_html(ctx, &html_without_buttons(&html)).await;
        }
        Ok(())
    }

    async fn owner_remove(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let raw = ctx.first_arg().map(str::to_string);
        let user = match resolve_user_target(ctx, raw.as_deref()).await {
            Ok(user) => user,
            Err(err) => return self.target_error(ctx, err).await,
        };
        if user.id == ctx.account.id {
            return self.respond_html(ctx, &hk_security(lang, "self")).await;
        }
        let name = user.display_name();
        if !ctx.account.owners_list().contains(&user.id) {
            let html = fill_s(
                &hk_security(lang, "not_owner"),
                &[&user.id.to_string(), &escape_html(&name)],
            );
            return self.respond_html(ctx, &html).await;
        }
        remove_owner(ctx.account.as_ref(), user.id)?;
        let html = fill_s(
            &hk_security(lang, "owner_removed"),
            &[&user.id.to_string(), &escape_html(&name)],
        );
        self.respond_html(ctx, &html).await
    }

    async fn new_sgroup(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let Some(raw) = ctx.first_arg() else {
            let text = t(lang, "security.sgroup_usage");
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        };
        let name = raw.trim().to_lowercase();
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric()) {
            let text = t(lang, "security.sgroup_invalid");
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        }
        let created = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut groups = load_sgroups(&store);
            if groups.contains_key(&name) {
                false
            } else {
                groups.insert(name.clone(), SGroup::default());
                store.set(KEY_SGROUPS, &groups)?;
                store.save()?;
                true
            }
        };
        let key = if created {
            "security.sgroup_created"
        } else {
            "security.sgroup_exists"
        };
        let text = tf(lang, key, &[("name", &name)]);
        self.reply(ctx, created, "security.sgroup_title", text).await
    }

    async fn list_sgroups(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let groups = load_sgroups(&store_of(ctx)?);
        if groups.is_empty() {
            let text = tf(lang, "security.no_sgroups", &[("prefix", &ctx.account.prefix())]);
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        }
        let lines: Vec<String> = groups
            .iter()
            .map(|(name, group)| {
                tf(
                    lang,
                    "security.sgroup_line",
                    &[
                        ("name", name),
                        ("users", &group.users.len().to_string()),
                        ("rules", &group.rules.len().to_string()),
                    ],
                )
            })
            .collect();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.user, t(lang, "security.sgroup_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn show_sgroup(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let Some(raw) = ctx.first_arg() else {
            let text = t(lang, "security.sgroup_usage");
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        };
        let name = raw.trim().to_lowercase();
        let groups = load_sgroups(&store_of(ctx)?);
        let Some(group) = groups.get(&name) else {
            let text = tf(lang, "security.sgroup_not_found", &[("name", &name)]);
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        };
        let theme = ctx.account.theme();
        let users = if group.users.is_empty() {
            t(lang, "security.sgroup_no_users")
        } else {
            group
                .users
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let rules = if group.rules.is_empty() {
            t(lang, "security.sgroup_no_rules")
        } else {
            group
                .rules
                .iter()
                .map(|rule| format_rule(lang, rule))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.user, tf(lang, "security.sgroup_heading", &[("name", &name)])))
            .p(format!("{}: {}", t(lang, "security.sgroup_users"), users))
            .p(format!("{}: {}", t(lang, "security.sgroup_rules"), rules));
        ctx.reply_page(page).await
    }

    async fn del_sgroup(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let Some(raw) = ctx.first_arg() else {
            let text = t(lang, "security.sgroup_usage");
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        };
        let name = raw.trim().to_lowercase();
        let removed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut groups = load_sgroups(&store);
            let removed = groups.remove(&name).is_some();
            if removed {
                store.set(KEY_SGROUPS, &groups)?;
                store.save()?;
            }
            removed
        };
        let (key, ok) = if removed {
            ("security.sgroup_deleted", true)
        } else {
            ("security.sgroup_not_found", false)
        };
        let text = tf(lang, key, &[("name", &name)]);
        self.reply(ctx, ok, "security.sgroup_title", text).await
    }

    async fn sgroup_user(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let args = ctx.arg_list();
        let has_target = args.len() >= 2 || (args.len() == 1 && ctx.reply_to.is_some());
        if args.is_empty() || args.len() > 2 || !has_target {
            let usage = apply_template(
                &hk_security(lang, "sgroup_user_usage"),
                &[("prefix", &ctx.account.prefix()), ("cmd", ctx.command)],
            );
            return self.respond_html(ctx, &usage).await;
        }
        let name = args[0].to_lowercase();
        let groups = load_sgroups(&store_of(ctx)?);
        if !groups.contains_key(&name) {
            let text = apply_template(
                &hk_security(lang, "sgroup_not_found"),
                &[("name", &escape_html(&name)), ("prefix", &ctx.account.prefix())],
            );
            return self.respond_html(ctx, &text).await;
        }
        let user = match resolve_user_target(ctx, args.get(1).copied()).await {
            Ok(user) => user,
            Err(err) => return self.target_error(ctx, err).await,
        };
        let user_id = user.id;
        let display = escape_html(&user.display_name());
        let add = ctx.command == "sgroupadd";
        let changed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut groups = load_sgroups(&store);
            let Some(group) = groups.get_mut(&name) else {
                return Ok(());
            };
            let changed = if add {
                if group.users.contains(&user_id) {
                    false
                } else {
                    group.users.push(user_id);
                    true
                }
            } else if group.users.contains(&user_id) {
                group.users.retain(|id| *id != user_id);
                true
            } else {
                false
            };
            if changed {
                store.set(KEY_SGROUPS, &groups)?;
                store.save()?;
            }
            changed
        };
        let key = match (add, changed) {
            (true, true) => "user_added_to_sgroup",
            (true, false) => "user_already_in_sgroup",
            (false, true) => "user_removed_from_sgroup",
            (false, false) => "user_not_in_sgroup",
        };
        let html = fill_s(&hk_security(lang, key), &[&display, &escape_html(&name)]);
        self.respond_html(ctx, &html).await
    }

    async fn tsec(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let args = ctx.arg_list();
        if args.is_empty() {
            return self.list_rules(ctx).await;
        }
        match args[0] {
            "user" => {
                let rest = &args[1..];
                let first_is_target = rest
                    .first()
                    .map(|token| token.parse::<i64>().is_ok() || token.starts_with('@'))
                    .unwrap_or(false);
                let (target_arg, rule_tokens): (Option<&str>, &[&str]) = if first_is_target {
                    (rest.first().copied(), &rest[1..])
                } else if ctx.is_private || ctx.reply_to.is_some() {
                    (None, rest)
                } else {
                    return self.warn(ctx, "security.no_target", &[]).await;
                };
                let user = match resolve_user_target(ctx, target_arg).await {
                    Ok(user) => user,
                    Err(err) => return self.target_error(ctx, err).await,
                };
                let target = user.id;
                if target == ctx.account.id || ctx.account.owners_list().contains(&target) {
                    return self.respond_html(ctx, &hk_security(lang, "owner_target")).await;
                }
                if rule_tokens.is_empty() {
                    return self
                        .respond_html(ctx, &hk_security(lang, "no_rule"))
                        .await;
                }
                let (duration, rules) = match parse_rules(ctx, rule_tokens) {
                    Ok(parsed) => parsed,
                    Err(ArgError::BadTime(token)) => {
                        return self.warn(ctx, "security.invalid_time", &[("time", &token)]).await;
                    }
                    Err(ArgError::NoRule) => return self.warn(ctx, "security.no_rule", &[]).await,
                };
                if rules.is_empty() {
                    return self.warn(ctx, "security.no_rule", &[]).await;
                }
                let expires = if duration > 0 { now_ts() + duration } else { 0 };
                let count = rules.len();
                {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_users(&store);
                    for rule in &rules {
                        entries.push(TRule {
                            target,
                            rule: Rule {
                                rule_type: rule.rule_type.clone(),
                                rule: rule.rule.clone(),
                                expires,
                            },
                        });
                    }
                    store.set(KEY_TSEC_USER, &entries)?;
                    store.save()?;
                }
                let text = tf(
                    lang,
                    "security.tsec_added",
                    &[
                        ("target", &format!("пользователь {target}")),
                        ("count", &count.to_string()),
                    ],
                );
                self.reply(ctx, true, "security.tsec_title", text).await
            }
            "chat" => {
                let rest = &args[1..];
                let (target, rule_tokens): (i64, &[&str]) = if !rest.is_empty() && rest[0].parse::<i64>().is_ok() {
                    (rest[0].parse::<i64>().unwrap_or_default(), &rest[1..])
                } else if !ctx.is_private {
                    (ctx.chat_id, rest)
                } else {
                    return self.warn(ctx, "security.no_target", &[]).await;
                };
                if rule_tokens.is_empty() {
                    return self.warn(ctx, "security.no_rule", &[]).await;
                }
                let (duration, rules) = match parse_rules(ctx, rule_tokens) {
                    Ok(parsed) => parsed,
                    Err(ArgError::BadTime(token)) => {
                        return self.warn(ctx, "security.invalid_time", &[("time", &token)]).await;
                    }
                    Err(ArgError::NoRule) => return self.warn(ctx, "security.no_rule", &[]).await,
                };
                if rules.is_empty() {
                    return self.warn(ctx, "security.no_rule", &[]).await;
                }
                let expires = if duration > 0 { now_ts() + duration } else { 0 };
                let count = rules.len();
                {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_chats(&store);
                    for rule in &rules {
                        entries.push(TRule {
                            target,
                            rule: Rule {
                                rule_type: rule.rule_type.clone(),
                                rule: rule.rule.clone(),
                                expires,
                            },
                        });
                    }
                    store.set(KEY_TSEC_CHAT, &entries)?;
                    store.save()?;
                }
                let text = tf(
                    lang,
                    "security.tsec_added",
                    &[
                        ("target", &format!("чат {target}")),
                        ("count", &count.to_string()),
                    ],
                );
                self.reply(ctx, true, "security.tsec_title", text).await
            }
            "sgroup" => {
                let Some(name) = args.get(1).map(|s| s.to_lowercase()) else {
                    return self.warn(ctx, "security.no_sgroup_name", &[]).await;
                };
                let rule_tokens = &args[2..];
                if rule_tokens.is_empty() {
                    return self.warn(ctx, "security.no_rule", &[]).await;
                }
                {
                    let store = store_of(ctx)?;
                    if !load_sgroups(&store).contains_key(&name) {
                        return self.warn(ctx, "security.sgroup_not_found", &[("name", &name)]).await;
                    }
                }
                let (duration, rules) = match parse_rules(ctx, rule_tokens) {
                    Ok(parsed) => parsed,
                    Err(ArgError::BadTime(token)) => {
                        return self.warn(ctx, "security.invalid_time", &[("time", &token)]).await;
                    }
                    Err(ArgError::NoRule) => return self.warn(ctx, "security.no_rule", &[]).await,
                };
                if rules.is_empty() {
                    return self.warn(ctx, "security.no_rule", &[]).await;
                }
                let expires = if duration > 0 { now_ts() + duration } else { 0 };
                let count = rules.len();
                {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut groups = load_sgroups(&store);
                    if let Some(group) = groups.get_mut(&name) {
                        for rule in &rules {
                            group.rules.push(Rule {
                                rule_type: rule.rule_type.clone(),
                                rule: rule.rule.clone(),
                                expires,
                            });
                        }
                        store.set(KEY_SGROUPS, &groups)?;
                        store.save()?;
                    }
                }
                let text = tf(
                    lang,
                    "security.tsec_added",
                    &[
                        ("target", &format!("группа {name}")),
                        ("count", &count.to_string()),
                    ],
                );
                self.reply(ctx, true, "security.tsec_title", text).await
            }
            _ => self.warn(ctx, "security.tsec_what", &[]).await,
        }
    }

    async fn list_rules(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let now = now_ts();
        let mut lines: Vec<String> = Vec::new();
        {
            let store = store_of(ctx)?;
            for entry in load_tsec_users(&store) {
                if entry.rule.is_active(now) {
                    lines.push(format!(
                        "{} · {}",
                        format_rule(lang, &entry.rule),
                        tf(lang, "security.rule_target_user", &[("target", &entry.target.to_string())])
                    ));
                }
            }
            for entry in load_tsec_chats(&store) {
                if entry.rule.is_active(now) {
                    lines.push(format!(
                        "{} · {}",
                        format_rule(lang, &entry.rule),
                        tf(lang, "security.rule_target_chat", &[("target", &entry.target.to_string())])
                    ));
                }
            }
            for (name, group) in load_sgroups(&store) {
                for rule in group.rules {
                    if rule.is_active(now) {
                        lines.push(format!(
                            "{} · {}",
                            format_rule(lang, &rule),
                            tf(lang, "security.rule_target_sgroup", &[("name", &name)])
                        ));
                    }
                }
            }
        }
        if lines.is_empty() {
            let text = t(lang, "security.no_rules");
            return self.reply(ctx, false, "security.tsec_title", text).await;
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.star, t(lang, "security.tsec_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn tsec_rm(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let args = ctx.arg_list();
        if args.is_empty() || !matches!(args[0], "user" | "chat" | "sgroup") {
            return self.warn(ctx, "security.tsec_what", &[]).await;
        }
        match args[0] {
            "user" => {
                let first_is_target = args
                    .get(1)
                    .map(|token| token.parse::<i64>().is_ok() || token.starts_with('@'))
                    .unwrap_or(false);
                let (target_arg, rule_arg): (Option<&str>, Option<&str>) = if first_is_target {
                    (args.get(1).copied(), args.get(2).copied())
                } else if args.len() >= 2 && (ctx.reply_to.is_some() || ctx.is_private) {
                    (None, args.get(1).copied())
                } else {
                    return self.warn(ctx, "security.tsec_usage_rm", &[]).await;
                };
                let Some(rule_arg) = rule_arg else {
                    return self.warn(ctx, "security.tsec_usage_rm", &[]).await;
                };
                let target = match resolve_user_target(ctx, target_arg).await {
                    Ok(user) => user.id,
                    Err(err) => return self.target_error(ctx, err).await,
                };
                let Some(rule) = resolve_rule(ctx, rule_arg) else {
                    return self.warn(ctx, "security.rule_not_found", &[("rule", rule_arg)]).await;
                };
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_users(&store);
                    let before = entries.len();
                    entries.retain(|entry| {
                        !(entry.target == target
                            && entry.rule.rule_type == rule.rule_type
                            && entry.rule.rule == rule.rule)
                    });
                    let removed = entries.len() != before;
                    if removed {
                        store.set(KEY_TSEC_USER, &entries)?;
                        store.save()?;
                    }
                    removed
                };
                if removed {
                    let text = tf(
                        lang,
                        "security.rule_removed",
                        &[("rule", &format!("{}:{}", rule.rule_type, rule.rule)), ("target", &target.to_string())],
                    );
                    self.reply(ctx, true, "security.tsec_title", text).await
                } else {
                    self.warn(ctx, "security.rule_not_found", &[("rule", rule_arg)]).await
                }
            }
            "sgroup" => {
                if args.len() < 3 {
                    return self.warn(ctx, "security.tsec_usage_rm", &[]).await;
                }
                let name = args[1].to_lowercase();
                let Some(rule) = resolve_rule(ctx, args[2]) else {
                    return self.warn(ctx, "security.rule_not_found", &[("rule", args[2])]).await;
                };
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut groups = load_sgroups(&store);
                    let removed = match groups.get_mut(&name) {
                        Some(group) => {
                            let before = group.rules.len();
                            group.rules.retain(|entry| {
                                !(entry.rule_type == rule.rule_type && entry.rule == rule.rule)
                            });
                            group.rules.len() != before
                        }
                        None => false,
                    };
                    if removed {
                        store.set(KEY_SGROUPS, &groups)?;
                        store.save()?;
                    }
                    removed
                };
                if removed {
                    let text = tf(
                        lang,
                        "security.rule_removed",
                        &[("rule", &format!("{}:{}", rule.rule_type, rule.rule)), ("target", &name)],
                    );
                    self.reply(ctx, true, "security.sgroup_title", text).await
                } else {
                    self.warn(ctx, "security.rule_not_found", &[("rule", args[1])]).await
                }
            }
            _ => {
                if args.len() < 2 {
                    return self.warn(ctx, "security.tsec_usage_rm", &[]).await;
                }
                if ctx.is_private {
                    return self.warn(ctx, "security.no_target", &[]).await;
                }
                let Some(rule) = resolve_rule(ctx, args[1]) else {
                    return self.warn(ctx, "security.rule_not_found", &[("rule", args[1])]).await;
                };
                let target = ctx.chat_id;
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_chats(&store);
                    let before = entries.len();
                    entries.retain(|entry| {
                        !(entry.target == target
                            && entry.rule.rule_type == rule.rule_type
                            && entry.rule.rule == rule.rule)
                    });
                    let removed = entries.len() != before;
                    if removed {
                        store.set(KEY_TSEC_CHAT, &entries)?;
                        store.save()?;
                    }
                    removed
                };
                if removed {
                    let text = tf(
                        lang,
                        "security.rule_removed",
                        &[("rule", &format!("{}:{}", rule.rule_type, rule.rule)), ("target", &target.to_string())],
                    );
                    self.reply(ctx, true, "security.tsec_title", text).await
                } else {
                    self.warn(ctx, "security.rule_not_found", &[("rule", args[1])]).await
                }
            }
        }
    }

    async fn tsec_clr(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let args = ctx.arg_list();
        if args.is_empty() || !matches!(args[0], "user" | "chat" | "sgroup") {
            return self.warn(ctx, "security.tsec_what", &[]).await;
        }
        match args[0] {
            "user" => {
                let target_arg = if args.len() >= 2 {
                    Some(args[1])
                } else if ctx.reply_to.is_some() || ctx.is_private {
                    None
                } else {
                    return self.warn(ctx, "security.no_target", &[]).await;
                };
                let target = match resolve_user_target(ctx, target_arg).await {
                    Ok(user) => user.id,
                    Err(err) => return self.target_error(ctx, err).await,
                };
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_users(&store);
                    let before = entries.len();
                    entries.retain(|entry| entry.target != target);
                    let removed = before - entries.len();
                    if removed > 0 {
                        store.set(KEY_TSEC_USER, &entries)?;
                        store.save()?;
                    }
                    removed
                };
                if removed > 0 {
                    let text = tf(lang, "security.rules_removed", &[("target", &target.to_string()), ("count", &removed.to_string())]);
                    self.reply(ctx, true, "security.tsec_title", text).await
                } else {
                    self.warn(ctx, "security.no_rules", &[]).await
                }
            }
            "sgroup" => {
                let Some(name) = args.get(1).map(|s| s.to_lowercase()) else {
                    return self.warn(ctx, "security.no_sgroup_name", &[]).await;
                };
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut groups = load_sgroups(&store);
                    let removed = match groups.get_mut(&name) {
                        Some(group) => {
                            let count = group.rules.len();
                            group.rules.clear();
                            count
                        }
                        None => 0,
                    };
                    if removed > 0 {
                        store.set(KEY_SGROUPS, &groups)?;
                        store.save()?;
                    }
                    removed
                };
                if removed > 0 {
                    let text = tf(lang, "security.rules_removed", &[("target", &name), ("count", &removed.to_string())]);
                    self.reply(ctx, true, "security.sgroup_title", text).await
                } else {
                    self.warn(ctx, "security.no_rules", &[]).await
                }
            }
            _ => {
                if ctx.is_private {
                    return self.warn(ctx, "security.no_target", &[]).await;
                }
                let target = ctx.chat_id;
                let removed = {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    let mut entries = load_tsec_chats(&store);
                    let before = entries.len();
                    entries.retain(|entry| entry.target != target);
                    let removed = before - entries.len();
                    if removed > 0 {
                        store.set(KEY_TSEC_CHAT, &entries)?;
                        store.save()?;
                    }
                    removed
                };
                if removed > 0 {
                    let text = tf(lang, "security.rules_removed", &[("target", &target.to_string()), ("count", &removed.to_string())]);
                    self.reply(ctx, true, "security.tsec_title", text).await
                } else {
                    self.warn(ctx, "security.no_rules", &[]).await
                }
            }
        }
    }

    async fn overview(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        if let Some(raw) = ctx.first_arg() {
            let needle = raw.to_lowercase();
            let Some(command) = ctx.registry.find(&needle) else {
                return self.warn(ctx, "settings.cmd404", &[("name", &needle)]).await;
            };
            let rows = vec![
                vec![t(lang, "help.module"), command.module.name().to_string()],
                vec![
                    t(lang, "help.permission"),
                    t(lang, &format!("perm.{}", command.def.permission.label())),
                ],
                vec![
                    t(lang, "security.field_disabled"),
                    if ctx.account.disabled_commands().iter().any(|name| name == command.def.name) {
                        t(lang, "security.yes")
                    } else {
                        t(lang, "security.no")
                    },
                ],
                vec![
                    t(lang, "security.field_module_status"),
                    if ctx.account.is_module_disabled(command.module.name()) {
                        t(lang, "common.disabled")
                    } else {
                        t(lang, "common.enabled")
                    },
                ],
            ];
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.star, t(lang, "security.title")))
                .table(vec![t(lang, "help.field"), t(lang, "help.value")], rows);
            return ctx.reply_page(page).await;
        }

        let store = store_of(ctx)?;
        let now = now_ts();
        let tsec_count = load_tsec_users(&store).iter().filter(|entry| entry.rule.is_active(now)).count()
            + load_tsec_chats(&store).iter().filter(|entry| entry.rule.is_active(now)).count()
            + load_sgroups(&store)
                .values()
                .flat_map(|group| group.rules.iter())
                .filter(|rule| rule.is_active(now))
                .count();
        let sgroup_count = load_sgroups(&store).len();
        let inline_allowed: bool = store.get(KEY_ALLOW_INLINE_QUERY).unwrap_or(false);
        drop(store);

        let rows = vec![
            vec![
                t(lang, "security.field_owner"),
                format!("{} ({})", ctx.account.user.full_name(), ctx.account.id),
            ],
            vec![
                t(lang, "security.field_owners"),
                format_list(&ctx.account.owners_list()),
            ],
            vec![
                t(lang, "security.field_sudo"),
                format_list(&ctx.account.sudo_list()),
            ],
            vec![t(lang, "security.field_blacklist_chats"), ctx.account.blacklist_chats().len().to_string()],
            vec![t(lang, "security.field_blacklist_users"), ctx.account.blacklist_users().len().to_string()],
            vec![t(lang, "security.field_sgroups"), sgroup_count.to_string()],
            vec![t(lang, "security.field_tsec"), tsec_count.to_string()],
            vec![
                t(lang, "security.field_inline_query"),
                if inline_allowed {
                    t(lang, "security.query_allowed")
                } else {
                    t(lang, "security.query_denied")
                },
            ],
        ];
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.star, t(lang, "security.title")))
            .p(t(lang, "security.note"))
            .table(vec![t(lang, "help.field"), t(lang, "help.value")], rows)
            .footer(tf(lang, "security.usage", &[("prefix", &ctx.account.prefix())]));
        ctx.reply_page(page).await
    }

    async fn query_sec(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let arg = ctx.first_arg().map(|s| s.to_lowercase());
        let mut invalid = false;
        let allowed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut allowed: bool = store.get(KEY_ALLOW_INLINE_QUERY).unwrap_or(false);
            if let Some(value) = arg.as_deref() {
                match value {
                    "on" | "enable" | "true" | "yes" | "вкл" => allowed = true,
                    "off" | "disable" | "false" | "no" | "выкл" => allowed = false,
                    _ => invalid = true,
                }
                if !invalid {
                    store.set(KEY_ALLOW_INLINE_QUERY, &allowed)?;
                    store.save()?;
                }
            }
            allowed
        };
        if invalid {
            let text = tf(lang, "security.query_usage", &[("prefix", &ctx.account.prefix())]);
            return self.reply(ctx, false, "security.query_title", text).await;
        }
        let state = if allowed {
            t(lang, "security.query_allowed")
        } else {
            t(lang, "security.query_denied")
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.star, t(lang, "security.query_title")))
            .p(tf(lang, "security.query_state", &[("state", &state)]))
            .p(t(lang, "security.query_note"));
        ctx.reply_page(page).await
    }

    async fn sudo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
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
        let raw_id = args.get(1).map(|value| value.to_string());
        let target = match resolve_user_target(ctx, raw_id.as_deref()).await {
            Ok(user) => user.id,
            Err(_) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "security.title")))
                    .p(t(lang, "security.invalid_id"));
                return ctx.reply_page(page).await;
            }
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

    async fn blacklist_user(&self, ctx: &CommandContext, add: bool) -> anyhow::Result<()> {
        let raw_opt = ctx.first_arg().map(str::to_string);
        let target: i64 = if let Some(raw) = raw_opt {
            match raw.trim().parse::<i64>() {
                Ok(id) => id,
                Err(_) => {
                    return self
                        .warn(
                            ctx,
                            "settings.target_not_found",
                            &[("target", raw.trim())],
                        )
                        .await;
                }
            }
        } else {
            let mut resolved: Option<i64> = None;
            if ctx.reply_to.is_some() {
                if let Some(info) = ctx.reply_sender_info().await {
                    resolved = Some(info.id);
                } else if let Some(message) = ctx.reply_message().await {
                    resolved = hetor_tl::sender_user_id(&message);
                }
            }
            if resolved.is_none() && ctx.is_private && ctx.chat_id != ctx.account.id {
                resolved = Some(ctx.chat_id);
            }
            let Some(id) = resolved else {
                let key = if add {
                    "settings.who_to_blacklist"
                } else {
                    "settings.who_to_unblacklist"
                };
                let lang = ctx.lang;
                let theme = ctx.account.theme();
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.warn, t(lang, "security.title")))
                    .p(t(lang, key));
                return ctx.reply_page(page).await;
            };
            id
        };
        if target == 0 {
            return self
                .warn(ctx, "settings.target_not_found", &[("target", "0")])
                .await;
        }
        if add && (target == ctx.account.id || ctx.account.owners_list().contains(&target)) {
            return self.warn(ctx, "settings.owner_blacklist", &[]).await;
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
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let ok = changed || !add;
        let page = Page::new()
            .h2(format!(
                "{} {}",
                if ok { &theme.icons.ok } else { &theme.icons.warn },
                t(lang, "security.title")
            ))
            .p(tf(lang, msg_key, &[("id", &id_text)]));
        ctx.reply_page(page).await
    }
}

fn store_of(ctx: &CommandContext) -> anyhow::Result<Store> {
    let store = ctx
        .account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    Ok(Store::from_snapshot(store.snapshot().clone()))
}

fn format_list(items: &[i64]) -> String {
    if items.is_empty() {
        return "—".to_string();
    }
    items
        .iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_rule(lang: hetor_core::Lang, rule: &Rule) -> String {
    let kind = match rule.rule_type.as_str() {
        "module" => t(lang, "security.rule_kind_module"),
        "command" => t(lang, "security.rule_kind_command"),
        other => other.to_string(),
    };
    let expires = if rule.expires == 0 {
        t(lang, "security.rule_forever")
    } else {
        tf(lang, "security.rule_until", &[("ts", &rule.expires.to_string())])
    };
    format!("{kind}:{} ({expires})", rule.rule)
}

/// Resolves a numeric id or an `@username` into a user id.
fn hk_security(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.heroku_security.{key}"))
}

fn fill_s(template: &str, args: &[&str]) -> String {
    fill_placeholders(template, args)
}

fn format_prefixes(prefixes: &[String]) -> String {
    if prefixes.len() == 1 {
        prefixes[0].clone()
    } else {
        format!("[{}]", prefixes.join(", "))
    }
}

fn html_without_buttons(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<tg-button-row") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(end) = after.find("</tg-button-row>") {
            rest = &after[end + "</tg-button-row>".len()..];
        } else {
            rest = "";
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn add_nonick(account: &AccountRuntime, target: i64) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let mut list: Vec<i64> = store.get("settings.nonick_users").unwrap_or_default();
    if !list.contains(&target) {
        list.push(target);
        store.set("settings.nonick_users", &list)?;
        store.save()?;
    }
    Ok(())
}

fn add_owner(
    account: &AccountRuntime,
    target: i64,
    name: &str,
    nonick: bool,
    prefixes: &[String],
) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let mut owners: Vec<i64> = store.get("security.owners").unwrap_or_default();
    if !owners.contains(&target) {
        owners.push(target);
        store.set("security.owners", &owners)?;
    }
    let mut meta: HashMap<String, String> = store.get("security.owners_meta").unwrap_or_default();
    meta.insert(target.to_string(), name.to_string());
    store.set("security.owners_meta", &meta)?;
    if !prefixes.is_empty() {
        let mut personal: HashMap<String, Vec<String>> = store
            .get("settings.command_prefixes")
            .unwrap_or_default();
        personal.insert(target.to_string(), prefixes.to_vec());
        store.set("settings.command_prefixes", &personal)?;
    }
    if nonick {
        let mut list: Vec<i64> = store.get("settings.nonick_users").unwrap_or_default();
        if !list.contains(&target) {
            list.push(target);
            store.set("settings.nonick_users", &list)?;
        }
    }
    store.save()?;
    Ok(())
}

fn remove_owner(account: &AccountRuntime, target: i64) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let mut owners: Vec<i64> = store.get("security.owners").unwrap_or_default();
    owners.retain(|id| *id != target);
    store.set("security.owners", &owners)?;
    let mut meta: HashMap<String, String> = store.get("security.owners_meta").unwrap_or_default();
    meta.remove(&target.to_string());
    store.set("security.owners_meta", &meta)?;
    let mut personal: HashMap<String, Vec<String>> = store
        .get("settings.command_prefixes")
        .unwrap_or_default();
    personal.remove(&target.to_string());
    store.set("settings.command_prefixes", &personal)?;
    store.save()?;
    Ok(())
}

fn owner_added_body(account: &AccountRuntime, target: i64, name: &str, prefixes: &[String]) -> String {
    let lang = account.lang();
    let mut body = fill_s(
        &hk_security(lang, "owner_added"),
        &[&target.to_string(), &escape_html(name)],
    );
    if !prefixes.is_empty() {
        body.push_str("<br><br>");
        body.push_str(&fill_s(
            &hk_security(lang, "owner_prefix"),
            &[&escape_html(&format_prefixes(prefixes))],
        ));
    }
    body
}

async fn edit_article(
    account: &AccountRuntime,
    api: &BotApi,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    html: &str,
) -> anyhow::Result<()> {
    let html = account.sanitize_html(html.to_string());
    if let Some(inline_message_id) = inline_message_id {
        api.edit_rich_inline_message(inline_message_id, &html).await?;
    } else if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
        api.edit_rich_message(chat_id, message_id, &html).await?;
    } else {
        anyhow::bail!("callback query has no editable message");
    }
    Ok(())
}

/// Handles confirmation / nonick prompt callbacks (`c:<token>:<action>`).
pub async fn handle_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    cb_id: &str,
    data: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let parts: Vec<&str> = data.splitn(3, ':').collect();
    if parts.len() != 3 || parts[0] != "c" {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    }
    let token = parts[1];
    let action = parts[2];
    let Some(payload) = account.take_callback(token) else {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    };
    let lang = account.lang();
    let act = payload.get("act").and_then(Value::as_str).unwrap_or("");
    match (act, action) {
        ("owner_add", "cancel") => {
            let html = format!("<p>{}</p>", hk_security(lang, "cancel"));
            edit_article(account, api, inline_message_id, chat_id, message_id, &html).await?;
            api.answer_callback(cb_id, "", false).await;
        }
        ("owner_add", "ok") => {
            let target = payload.get("target").and_then(Value::as_i64).unwrap_or(0);
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let nonick = payload
                .get("nonick")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let prefixes: Vec<String> = payload
                .get("prefixes")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            if target == 0 {
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            }
            if account.owners_list().contains(&target) {
                let html = apply_template(
                    &hk_security(lang, "owner_exists"),
                    &[
                        ("0", &target.to_string()),
                        ("1", &escape_html(&name)),
                        ("prefix", &account.prefix()),
                    ],
                );
                edit_article(account, api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    &format!("<p>{html}</p>"),
                )
                .await?;
                api.answer_callback(cb_id, "", false).await;
                return Ok(());
            }
            add_owner(account, target, &name, nonick, &prefixes)?;
            let body = owner_added_body(account, target, &name, &prefixes);
            let html = if nonick {
                let nn = fill_s(
                    &hk_security(lang, "user_nn"),
                    &[&target.to_string(), &escape_html(&name)],
                );
                format!("<p>{body}</p>\n<p>{nn}</p>\n")
            } else {
                let mut text = format!(
                    "<p>{body}</p>\n<p>{}</p>\n",
                    hk_security(lang, "suggest_nonick")
                );
                let new_token = crate::inline_panel::new_token("c");
                account.register_callback(
                    new_token.clone(),
                    json!({
                        "act": "nonick_prompt",
                        "target": target,
                        "name": name,
                        "base_html": body,
                    }),
                );
                text.push_str(&rich_button_row(&[
                    (
                        hk_security(lang, "nonick_skip_btn"),
                        format!("c:{new_token}:skip"),
                    ),
                    (
                        hk_security(lang, "enable_nonick_btn"),
                        format!("c:{new_token}:nn"),
                    ),
                ]));
                text.push('\n');
                text
            };
            edit_article(account, api, inline_message_id, chat_id, message_id, &html).await?;
            api.answer_callback(cb_id, "", false).await;
        }
        ("nonick_prompt", "skip") => {
            let base = payload.get("base_html").and_then(Value::as_str).unwrap_or("");
            let html = format!("<p>{base}</p>");
            edit_article(account, api, inline_message_id, chat_id, message_id, &html).await?;
            api.answer_callback(cb_id, "", false).await;
        }
        ("nonick_prompt", "nn") => {
            let target = payload.get("target").and_then(Value::as_i64).unwrap_or(0);
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if target != 0 {
                add_nonick(account, target)?;
            }
            let nn = fill_s(
                &hk_security(lang, "user_nn"),
                &[&target.to_string(), &escape_html(&name)],
            );
            let html = format!("<p>{nn}</p>");
            edit_article(account, api, inline_message_id, chat_id, message_id, &html).await?;
            api.answer_callback(cb_id, "", false).await;
        }
        _ => {
            api.answer_callback(cb_id, "", false).await;
        }
    }
    Ok(())
}

fn resolve_rule(ctx: &CommandContext, needle: &str) -> Option<ParsedRule> {
    let clean = needle
        .trim()
        .trim_start_matches(|c: char| c == '.' || c == '/')
        .to_lowercase();
    if clean.is_empty() {
        return None;
    }
    if let Some(module) = ctx.registry.module_by_name(&clean) {
        return Some(ParsedRule {
            rule_type: "module".to_string(),
            rule: module.name().to_string(),
        });
    }
    if let Some(command) = ctx.registry.find(&clean) {
        return Some(ParsedRule {
            rule_type: "command".to_string(),
            rule: command.def.name.to_string(),
        });
    }
    None
}

/// Parses `30m`, `1h30m`, `7d` etc. into seconds.
fn parse_duration_token(token: &str) -> Option<i64> {
    if token.is_empty() {
        return None;
    }
    let mut total = 0i64;
    let mut chars = token.chars().peekable();
    let mut consumed = false;
    while chars.peek().is_some() {
        let mut number = String::new();
        while let Some(c) = chars.peek().copied() {
            if c.is_ascii_digit() {
                number.push(c);
                chars.next();
            } else {
                break;
            }
        }
        if number.is_empty() {
            return None;
        }
        let unit = chars.next()?;
        let mult = match unit {
            'w' => 7 * 24 * 60 * 60,
            'd' => 24 * 60 * 60,
            'h' => 60 * 60,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total += number.parse::<i64>().ok()? * mult;
        consumed = true;
    }
    if consumed { Some(total) } else { None }
}

fn parse_rules(ctx: &CommandContext, tokens: &[&str]) -> std::result::Result<(i64, Vec<ParsedRule>), ArgError> {
    let mut duration = 0i64;
    let mut rules = Vec::new();
    for token in tokens {
        let lower = token.to_lowercase();
        if let Some(seconds) = parse_duration_token(&lower) {
            duration += seconds;
            continue;
        }
        if let Some(parsed) = resolve_rule(ctx, token) {
            rules.push(parsed);
            continue;
        }
        if token.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            return Err(ArgError::BadTime((*token).to_string()));
        }
        return Err(ArgError::NoRule);
    }
    Ok((duration, rules))
}
