//! NoNick: control when commands are accepted in groups without mentioning the account.

use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct NoNickModule;

#[async_trait]
impl Module for NoNickModule {
    fn name(&self) -> &'static str {
        "nonick"
    }

    fn description_key(&self) -> &'static str {
        "module.nonick.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("nonick", "cmd.nonick.desc")
                .aliases(&["no_nickname"])
                .permission(Permission::Owner)
                .usage("[on|off]"),
            CommandDef::new("nonickuser", "cmd.nonickuser.desc")
                .permission(Permission::Owner)
                .usage("<id|@username>"),
            CommandDef::new("nonickusers", "cmd.nonickusers.desc").permission(Permission::Owner),
            CommandDef::new("nonickchat", "cmd.nonickchat.desc").permission(Permission::Owner),
            CommandDef::new("nonickchats", "cmd.nonickchats.desc").permission(Permission::Owner),
            CommandDef::new("nonickcmdcmd", "cmd.nonickcmdcmd.desc")
                .aliases(&["nonickcmd"])
                .permission(Permission::Owner)
                .usage("<команда>"),
            CommandDef::new("nonickcmds", "cmd.nonickcmds.desc").permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "nonick" => self.global(ctx).await,
            "nonickuser" => self.toggle_user(ctx).await,
            "nonickusers" => self.list_users(ctx).await,
            "nonickchat" => self.toggle_chat(ctx).await,
            "nonickchats" => self.list_chats(ctx).await,
            "nonickcmdcmd" => self.toggle_cmd(ctx).await,
            "nonickcmds" => self.list_cmds(ctx).await,
            _ => Ok(()),
        }
    }
}

impl NoNickModule {
    async fn reply(
        &self,
        ctx: &CommandContext,
        ok: bool,
        text: String,
    ) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let icon = if ok { &theme.icons.ok } else { &theme.icons.warn };
        let page = Page::new()
            .h2(format!("{icon} {}", t(lang, "nonick.title")))
            .p(text);
        ctx.reply_page(page).await
    }

    async fn global(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let arg = ctx.first_arg().map(|s| s.to_lowercase());
        let mut invalid = false;
        let enabled = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut value: bool = store.get("settings.no_nickname").unwrap_or(false);
            if let Some(arg) = arg.as_deref() {
                match arg {
                    "on" | "enable" | "true" | "yes" | "вкл" => value = true,
                    "off" | "disable" | "false" | "no" | "выкл" => value = false,
                    _ => invalid = true,
                }
                if !invalid {
                    store.set("settings.no_nickname", &value)?;
                    store.save()?;
                }
            }
            value
        };
        if invalid {
            let text = tf(lang, "nonick.usage", &[("prefix", &ctx.account.prefix())]);
            return self.reply(ctx, false, text).await;
        }
        let state = if enabled {
            t(lang, "nonick.state_on")
        } else {
            t(lang, "nonick.state_off")
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.star, t(lang, "nonick.title")))
            .p(tf(lang, "nonick.current", &[("state", &state)]))
            .p(t(lang, "nonick.note"))
            .footer(tf(lang, "nonick.usage", &[("prefix", &ctx.account.prefix())]));
        ctx.reply_page(page).await
    }

    async fn toggle_user(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let Some(raw) = ctx.first_arg() else {
            let text = tf(lang, "nonick.usage_user", &[("prefix", &ctx.account.prefix())]);
            return self.reply(ctx, false, text).await;
        };
        let raw = raw.to_string();
        let target: Option<i64> = if let Ok(id) = raw.parse::<i64>() {
            Some(id)
        } else if let Some(name) = raw.strip_prefix('@') {
            match ctx.account.tg.resolve_username(name).await {
                Ok(Some(peer)) => sheo_tl::message_user_id(&peer.id),
                _ => None,
            }
        } else {
            None
        };
        let Some(target) = target else {
            let text = tf(lang, "settings.target_not_found", &[("target", &raw)]);
            return self.reply(ctx, false, text).await;
        };
        let enabled = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut list: Vec<i64> = store.get("settings.nonick_users").unwrap_or_default();
            let enabled = if list.contains(&target) {
                list.retain(|id| *id != target);
                false
            } else {
                list.push(target);
                true
            };
            store.set("settings.nonick_users", &list)?;
            store.save()?;
            enabled
        };
        let key = if enabled {
            "nonick.user_toggled_on"
        } else {
            "nonick.user_toggled_off"
        };
        let text = tf(lang, key, &[("id", &target.to_string())]);
        self.reply(ctx, true, text).await
    }

    async fn list_users(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let users = ctx.account.nonick_users();
        if users.is_empty() {
            return self.reply(ctx, false, t(lang, "nonick.nothing")).await;
        }
        let items = users.iter().map(|id| id.to_string()).collect();
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.user, t(lang, "nonick.users_title")))
            .list(items);
        ctx.reply_page(page).await
    }

    async fn toggle_chat(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        if ctx.is_private {
            return self.reply(ctx, false, t(lang, "nonick.private_not_allowed")).await;
        }
        let chat = ctx.chat_id;
        let enabled = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut list: Vec<i64> = store.get("settings.nonick_chats").unwrap_or_default();
            let enabled = if list.contains(&chat) {
                list.retain(|id| *id != chat);
                false
            } else {
                list.push(chat);
                true
            };
            store.set("settings.nonick_chats", &list)?;
            store.save()?;
            enabled
        };
        let key = if enabled {
            "nonick.chat_toggled_on"
        } else {
            "nonick.chat_toggled_off"
        };
        let text = tf(lang, key, &[("chat", &chat.to_string())]);
        self.reply(ctx, true, text).await
    }

    async fn list_chats(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let chats = ctx.account.nonick_chats();
        if chats.is_empty() {
            return self.reply(ctx, false, t(lang, "nonick.nothing")).await;
        }
        let items = chats.iter().map(|id| id.to_string()).collect();
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.command, t(lang, "nonick.chats_title")))
            .list(items);
        ctx.reply_page(page).await
    }

    async fn toggle_cmd(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let Some(raw) = ctx.first_arg() else {
            let text = tf(lang, "nonick.usage_cmd", &[("prefix", &ctx.account.prefix())]);
            return self.reply(ctx, false, text).await;
        };
        let name = raw.trim().trim_start_matches('.').to_lowercase();
        let Some(command) = ctx.registry.find(&name) else {
            let text = tf(lang, "settings.cmd404", &[("name", &name)]);
            return self.reply(ctx, false, text).await;
        };
        let canonical = command.def.name.to_string();
        let enabled = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut list: Vec<String> = store.get("settings.nonick_cmds").unwrap_or_default();
            let enabled = if list.iter().any(|item| item == &canonical) {
                list.retain(|item| item != &canonical);
                false
            } else {
                list.push(canonical.clone());
                true
            };
            store.set("settings.nonick_cmds", &list)?;
            store.save()?;
            enabled
        };
        let key = if enabled {
            "nonick.cmd_toggled_on"
        } else {
            "nonick.cmd_toggled_off"
        };
        let text = tf(lang, key, &[("command", &canonical)]);
        self.reply(ctx, true, text).await
    }

    async fn list_cmds(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let cmds = ctx.account.nonick_cmds();
        if cmds.is_empty() {
            return self.reply(ctx, false, t(lang, "nonick.nothing")).await;
        }
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.command, t(lang, "nonick.cmds_title")))
            .list(cmds);
        ctx.reply_page(page).await
    }
}
