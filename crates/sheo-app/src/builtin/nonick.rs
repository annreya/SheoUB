//! Port of Heroku `heroku_settings.py`: `.settings` inline menu and NoNick commands.

use std::sync::Arc;

use async_trait::async_trait;
use sheo_core::util::escape_html;
use sheo_core::{Lang, Permission, t};
use sheo_tl::PeerRef;

use crate::botapi::BotApi;
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

pub struct HerokuSettingsModule;

#[async_trait]
impl Module for HerokuSettingsModule {
    fn name(&self) -> &'static str {
        "heroku_settings"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_settings._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("settings", "hk.heroku_settings._cmd_doc_settings")
                .permission(Permission::Owner),
            CommandDef::new("nonickuser", "hk.heroku_settings._cmd_doc_nonickuser")
                .permission(Permission::Owner),
            CommandDef::new("nonickusers", "hk.heroku_settings._cmd_doc_nonickusers")
                .permission(Permission::Owner),
            CommandDef::new("nonickchat", "hk.heroku_settings._cmd_doc_nonickchat")
                .permission(Permission::Owner),
            CommandDef::new("nonickchats", "hk.heroku_settings._cmd_doc_nonickchats")
                .permission(Permission::Owner),
            CommandDef::new("nonickcmd", "hk.heroku_settings._cmd_doc_nonickcmd")
                .permission(Permission::Owner),
            CommandDef::new("nonickcmds", "hk.heroku_settings._cmd_doc_nonickcmds")
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "settings" => self.settings(ctx).await,
            "nonickuser" => self.nonick_user(ctx).await,
            "nonickusers" => self.nonick_users(ctx).await,
            "nonickchat" => self.nonick_chat(ctx).await,
            "nonickchats" => self.nonick_chats(ctx).await,
            "nonickcmd" => self.nonick_cmd(ctx).await,
            "nonickcmds" => self.nonick_cmds(ctx).await,
            _ => Ok(()),
        }
    }
}

fn hk(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.heroku_settings.{key}"))
}

fn fill1(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

fn store_bool(account: &AccountRuntime, key: &str, default: bool) -> bool {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
        .unwrap_or(default)
}

fn store_set_bool(account: &AccountRuntime, key: &str, value: bool) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    store.set(key, &value)?;
    store.save()?;
    Ok(())
}

impl HerokuSettingsModule {
    async fn settings(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let html = render_settings_menu(&ctx.account);
        let fallback = sheo_core::util::html_to_plain(&ctx.account.sanitize_html(html.clone()));
        crate::builtin::cfg::send_menu(&ctx.account, ctx, html, fallback).await
    }

    async fn nonick_user(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        if ctx.reply_to.is_none() {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "reply_required"), false)
                .await;
        }
        let Some(info) = ctx.reply_sender_info().await else {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "reply_required"), false)
                .await;
        };
        let user_id = info.id;
        let mut list = ctx.account.nonick_users();
        let enabled = if let Some(index) = list.iter().position(|id| *id == user_id) {
            list.remove(index);
            false
        } else {
            list.push(user_id);
            true
        };
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("settings.nonick_users", &list)?;
            store.save()?;
        }
        let state = hk(lang, if enabled { "nn_on" } else { "nn_off" });
        let html = fill1(&hk(lang, "user_nn"), &state);
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn nonick_users(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let users = ctx.account.nonick_users();
        if users.is_empty() {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "nothing"), false)
                .await;
        }
        let lines = users
            .iter()
            .map(|id| {
                format!(
                    "▫️ <b><a href=\"tg://user?id={id}\">{id}</a></b>"
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let html = fill1(&hk(lang, "user_nn_list"), &lines);
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn nonick_chat(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        if ctx.is_private {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "private_not_allowed"), false)
                .await;
        }
        let chat_id = ctx.chat_id;
        let mut list = ctx.account.nonick_chats();
        let enabled = if let Some(index) = list.iter().position(|id| *id == chat_id) {
            list.remove(index);
            false
        } else {
            list.push(chat_id);
            true
        };
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("settings.nonick_chats", &list)?;
            store.save()?;
        }
        let state = hk(lang, if enabled { "nn_on" } else { "nn_off" });
        let mut html = hk(lang, "cmd_nn");
        html = html.replacen("{}", &escape_html(&chat_id.to_string()), 1);
        html = html.replacen("{}", &state, 1);
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn nonick_chats(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let chats = ctx.account.nonick_chats();
        if chats.is_empty() {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "nothing"), false)
                .await;
        }
        let lines = chats
            .iter()
            .map(|id| format!("▫️ <b><code>{id}</code></b>"))
            .collect::<Vec<_>>()
            .join("\n");
        let html = fill1(&hk(lang, "chat_nn_list"), &lines);
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn nonick_cmd(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let raw = ctx.args.trim();
        if raw.is_empty() {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "no_cmd"), false)
                .await;
        }
        let known = ctx.registry.find(&raw.to_lowercase()).is_some()
            || crate::heroku_mods::find_command(&ctx.account, raw).is_some();
        if !known {
            let html = fill1(&hk(lang, "cmd404"), &escape_html(raw));
            return ctx.account.answer_html(ctx, html, false).await;
        }
        let command = raw.to_string();
        let mut list = ctx.account.nonick_cmds();
        let enabled = if let Some(index) = list.iter().position(|name| name == &command) {
            list.remove(index);
            false
        } else {
            list.push(command.clone());
            true
        };
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("settings.nonick_cmds", &list)?;
            store.save()?;
        }
        let state = hk(lang, if enabled { "nn_on" } else { "nn_off" });
        let mut html = hk(lang, "cmd_nn");
        html = html.replacen(
            "{}",
            &escape_html(&format!("{}{}", ctx.account.prefix(), command)),
            1,
        );
        html = html.replacen("{}", &state, 1);
        ctx.account.answer_html(ctx, html, false).await
    }

    async fn nonick_cmds(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let cmds = ctx.account.nonick_cmds();
        if cmds.is_empty() {
            return ctx
                .account
                .answer_html(ctx, hk(lang, "nothing"), false)
                .await;
        }
        let prefix = ctx.account.prefix();
        let lines = cmds
            .iter()
            .map(|cmd| {
                format!(
                    "▫️ <code>{}{}</code>",
                    escape_html(&prefix),
                    escape_html(cmd)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let html = fill1(&hk(lang, "cmd_nn_list"), &lines);
        ctx.account.answer_html(ctx, html, false).await
    }
}

fn rich_row(buttons: &[(String, String)]) -> String {
    crate::botapi::rich_button_row(buttons)
}

pub fn render_settings_menu(account: &AccountRuntime) -> String {
    let lang = account.lang();
    let no_nickname = account.no_nickname();
    let grep = store_bool(account, "settings.grep", false);
    let inlinelogs = store_bool(account, "settings.inlinelogs", true);
    let suggest = store_bool(account, "settings.suggest_subscribe", true);
    let mut html = hk(lang, "inline_settings");
    html.push('\n');
    html.push_str(&rich_row(&[
        (
            format!("{} NoNick", if no_nickname { "✅" } else { "🚫" }),
            "g:menu:nonick".to_string(),
        ),
        (
            format!("{} Grep", if grep { "✅" } else { "🚫" }),
            "g:menu:grep".to_string(),
        ),
        (
            format!("{} InlineLogs", if inlinelogs { "✅" } else { "🚫" }),
            "g:menu:inlinelogs".to_string(),
        ),
    ]));
    html.push('\n');
    html.push_str(&rich_row(&[(
        if suggest {
            hk(lang, "suggest_subscribe")
        } else {
            hk(lang, "do_not_suggest_subscribe")
        },
        "g:menu:subscribe".to_string(),
    )]));
    html.push('\n');
    html.push_str(&rich_row(&[(
        hk(lang, "close_menu"),
        "g:close".to_string(),
    )]));
    html
}

pub async fn handle_menu_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    cb_id: &str,
    sub: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let lang = account.lang();
    match sub {
        "nonick" => {
            let now = !account.no_nickname();
            store_set_bool(account, "settings.no_nickname", now)?;
            if now && account.prefix() == "." {
                api.answer_callback(cb_id, &hk(lang, "nonick_warning"), true).await;
            } else {
                api.answer_callback(cb_id, &hk(lang, "setting_saved"), false).await;
            }
        }
        "grep" => {
            let now = !store_bool(account, "settings.grep", false);
            store_set_bool(account, "settings.grep", now)?;
            api.answer_callback(cb_id, &hk(lang, "setting_saved"), false).await;
        }
        "inlinelogs" => {
            let now = !store_bool(account, "settings.inlinelogs", true);
            store_set_bool(account, "settings.inlinelogs", now)?;
            api.answer_callback(cb_id, &hk(lang, "setting_saved"), false).await;
        }
        "subscribe" => {
            let now = !store_bool(account, "settings.suggest_subscribe", true);
            store_set_bool(account, "settings.suggest_subscribe", now)?;
            api.answer_callback(cb_id, &hk(lang, "setting_saved"), false).await;
        }
        _ => {
            api.answer_callback(cb_id, "", false).await;
            return Ok(());
        }
    }
    let html = render_settings_menu(account);
    crate::builtin::help::edit_panel(
        api,
        inline_message_id,
        chat_id,
        message_id,
        &account.sanitize_html(html),
    )
    .await?;
    Ok(())
}
