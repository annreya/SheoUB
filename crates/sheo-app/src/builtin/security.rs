//! Security: sudo list, additional owners, security groups (`sgroup`), temporary rules (`tsec`)
//! and inline query policy.

use async_trait::async_trait;
use sheo_core::{Permission, Store, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};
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
        "module.security.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("sudo", "cmd.sudo.desc")
                .permission(Permission::Owner)
                .usage("[add|del] <id>"),
            CommandDef::new("owneradd", "cmd.owneradd.desc")
                .permission(Permission::Owner)
                .usage("[-f] [-n] <id|@username>"),
            CommandDef::new("ownerrm", "cmd.ownerrm.desc")
                .aliases(&["ownerdel"])
                .permission(Permission::Owner)
                .usage("<id|@username>"),
            CommandDef::new("ownerlist", "cmd.ownerlist.desc")
                .aliases(&["owners"])
                .permission(Permission::Owner),
            CommandDef::new("newsgroup", "cmd.newsgroup.desc")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("sgroups", "cmd.sgroups.desc").permission(Permission::Owner),
            CommandDef::new("sgroup", "cmd.sgroup.desc")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("delsgroup", "cmd.delsgroup.desc")
                .permission(Permission::Owner)
                .usage("<имя>"),
            CommandDef::new("sgroupadd", "cmd.sgroupadd.desc")
                .permission(Permission::Owner)
                .usage("<группа> <id|@username>"),
            CommandDef::new("sgroupdel", "cmd.sgroupdel.desc")
                .permission(Permission::Owner)
                .usage("<группа> <id|@username>"),
            CommandDef::new("tsec", "cmd.tsec.desc")
                .permission(Permission::Owner)
                .usage("[user|chat|sgroup …]"),
            CommandDef::new("tsecrm", "cmd.tsecrm.desc")
                .permission(Permission::Owner)
                .usage("<user|chat|sgroup> …"),
            CommandDef::new("tsecclr", "cmd.tsecclr.desc")
                .permission(Permission::Owner)
                .usage("<user|chat|sgroup> …"),
            CommandDef::new("security", "cmd.security.desc")
                .permission(Permission::Owner)
                .usage("[команда]"),
            CommandDef::new("querysec", "cmd.querysec.desc")
                .permission(Permission::Owner)
                .usage("[on|off]"),
            CommandDef::new("inlinesec", "cmd.inlinesec.desc")
                .permission(Permission::Owner)
                .usage("[on|off]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "sudo" => self.sudo(ctx).await,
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
            _ => Ok(()),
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

    async fn manage_owners(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let extra = ctx.account.owners_list();

        if ctx.command == "ownerlist" {
            let mut page = Page::new()
                .h2(format!("{} {}", theme.icons.user, t(lang, "security.owners_title")))
                .p(tf(
                    lang,
                    "security.owner",
                    &[
                        ("name", &ctx.account.user.full_name()),
                        ("id", &ctx.account.id.to_string()),
                    ],
                ));
            if extra.is_empty() {
                page = page.p(t(lang, "security.owners_empty"));
            } else {
                page = page.list(extra.iter().map(|id| id.to_string()).collect());
            }
            page = page.footer(tf(
                lang,
                "security.owners_usage",
                &[("prefix", &ctx.account.prefix())],
            ));
            return ctx.reply_page(page).await;
        }

        let args = ctx.arg_list();
        let mut target_raw: Option<String> = None;
        let mut enable_nonick = false;
        let mut invalid = false;
        let mut iter = args.iter().copied();
        while let Some(arg) = iter.next() {
            match arg {
                "-f" | "--force" => {}
                "-n" | "--nonick" => enable_nonick = true,
                "-p" | "--prefix" => {
                    let _ = iter.next();
                }
                other => {
                    if target_raw.is_none() {
                        target_raw = Some(other.to_string());
                    } else {
                        invalid = true;
                    }
                }
            }
        }
        if invalid {
            return self
                .warn(ctx, "security.owners_usage", &[("prefix", &ctx.account.prefix())])
                .await;
        }
        let Some(target_raw) = target_raw else {
            return self
                .warn(ctx, "security.owners_usage", &[("prefix", &ctx.account.prefix())])
                .await;
        };
        let Some(target) = resolve_user_id(ctx, &target_raw).await else {
            let text = tf(lang, "security.target_not_found", &[("target", &target_raw)]);
            return self.reply(ctx, false, "security.owners_title", text).await;
        };
        if target == ctx.account.id {
            let text = t(lang, "security.owner_self");
            return self.reply(ctx, true, "security.owners_title", text).await;
        }

        let add = ctx.command == "owneradd";
        let changed = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut owners: Vec<i64> = store.get("security.owners").unwrap_or_default();
            let changed = if add {
                if owners.contains(&target) {
                    false
                } else {
                    owners.push(target);
                    true
                }
            } else if owners.contains(&target) {
                owners.retain(|id| *id != target);
                true
            } else {
                false
            };
            store.set("security.owners", &owners)?;
            if add && enable_nonick {
                let mut nonick: Vec<i64> = store.get("settings.nonick_users").unwrap_or_default();
                if !nonick.contains(&target) {
                    nonick.push(target);
                    store.set("settings.nonick_users", &nonick)?;
                }
            }
            store.save()?;
            changed
        };

        let key = match (add, changed) {
            (true, true) => "security.owner_added",
            (true, false) => "security.owner_already",
            (false, true) => "security.owner_removed",
            (false, false) => "security.owner_not_found",
        };
        let text = tf(lang, key, &[("id", &target.to_string())]);
        self.reply(ctx, true, "security.owners_title", text).await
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
        if args.len() != 2 {
            let text = tf(
                lang,
                "security.sgroup_user_usage",
                &[("prefix", &ctx.account.prefix())],
            );
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        }
        let name = args[0].to_lowercase();
        let groups = load_sgroups(&store_of(ctx)?);
        if !groups.contains_key(&name) {
            let text = tf(lang, "security.sgroup_not_found", &[("name", &name)]);
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        }
        let Some(user_id) = resolve_user_id(ctx, args[1]).await else {
            let text = tf(lang, "security.target_not_found", &[("target", args[1])]);
            return self.reply(ctx, false, "security.sgroup_title", text).await;
        };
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
            (true, true) => "security.sgroup_user_added",
            (true, false) => "security.sgroup_user_already",
            (false, true) => "security.sgroup_user_removed",
            (false, false) => "security.sgroup_user_not_member",
        };
        let text = tf(
            lang,
            key,
            &[("user", &user_id.to_string()), ("name", &name)],
        );
        self.reply(ctx, changed || !add, "security.sgroup_title", text).await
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
                if rest.is_empty() {
                    return self.warn(ctx, "security.no_target", &[]).await;
                }
                let is_target = rest[0].parse::<i64>().is_ok() || rest[0].starts_with('@');
                if !is_target || rest.len() < 2 {
                    return self.warn(ctx, "security.no_target", &[]).await;
                }
                let Some(target) = resolve_user_id(ctx, rest[0]).await else {
                    return self.warn(ctx, "security.target_not_found", &[("target", rest[0])]).await;
                };
                if target == ctx.account.id || ctx.account.owners_list().contains(&target) {
                    return self.warn(ctx, "security.owner_target", &[]).await;
                }
                let (duration, rules) = match parse_rules(ctx, &rest[1..]) {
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
                if args.len() < 3 {
                    return self.warn(ctx, "security.tsec_usage_rm", &[]).await;
                }
                let Some(target) = resolve_user_id(ctx, args[1]).await else {
                    return self.warn(ctx, "security.target_not_found", &[("target", args[1])]).await;
                };
                let Some(rule) = resolve_rule(ctx, args[2]) else {
                    return self.warn(ctx, "security.rule_not_found", &[("rule", args[2])]).await;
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
                    self.warn(ctx, "security.rule_not_found", &[("rule", args[2])]).await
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
                if args.len() < 2 {
                    return self.warn(ctx, "security.no_target", &[]).await;
                }
                let Some(target) = resolve_user_id(ctx, args[1]).await else {
                    return self.warn(ctx, "security.target_not_found", &[("target", args[1])]).await;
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

fn format_rule(lang: sheo_core::Lang, rule: &Rule) -> String {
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
async fn resolve_user_id(ctx: &CommandContext, raw: &str) -> Option<i64> {
    let cleaned = raw.trim();
    if let Ok(id) = cleaned.parse::<i64>() {
        return Some(id);
    }
    let username = cleaned.trim_start_matches('@');
    if username.is_empty() {
        return None;
    }
    match ctx.account.tg.resolve_username(username).await {
        Ok(Some(peer)) => sheo_tl::message_user_id(&peer.id),
        _ => None,
    }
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
