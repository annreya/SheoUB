//! Inline-bot manager: long-polls Bot API updates and routes callback queries to UI handlers.
//!
//! The bot is created automatically through BotFather (`botfather.rs`) and its token is kept
//! in `config.toml`. This module brings the bot online for interactive inline-keyboard
//! messages (the same approach the reference userbot uses for its forms).

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tracing::{debug, info, warn};

use crate::botapi::BotApi;
use crate::runtime::AccountRuntime;

/// Starts the inline bot (when a token is configured) and spawns the polling task.
pub async fn start(account: Arc<AccountRuntime>) -> Option<Arc<BotApi>> {
    let (token, username, proxy) = {
        let cfg = account.config.read().ok()?;
        (
            cfg.inline_bot.token.clone().unwrap_or_default(),
            cfg.inline_bot.username.clone(),
            cfg.proxy_url.clone(),
        )
    };
    if token.trim().is_empty() {
        return None;
    }
    let api = match BotApi::new(&token, proxy.as_deref()) {
        Ok(api) => {
            api.set_premium(account.is_premium());
            Arc::new(api)
        }
        Err(err) => {
            warn!("inline bot: cannot create Bot API client: {err}");
            return None;
        }
    };
    match api.get_me().await {
        Ok(me) => {
            let name = me
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            info!("inline bot ready: @{name}");
            match api.set_inline_mode("help").await {
                Ok(()) => debug!("inline bot: inline mode enabled"),
                Err(err) => warn!("inline bot: cannot enable inline mode: {err}"),
            }
            if username.as_deref().map(str::trim).unwrap_or("").is_empty() && !name.is_empty() {
                let saved = account.config.write().ok().map(|mut cfg| {
                    cfg.inline_bot.username = Some(name.clone());
                    cfg.save(&account.paths.config())
                });
                if let Some(Err(err)) = saved {
                    warn!("inline bot: cannot save username: {err}");
                }
            }
            if let Some(username) = username
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .or(Some(name.as_str()).filter(|value| !value.is_empty()))
            {
                let already_unlocked = account
                    .store
                    .lock()
                    .ok()
                    .and_then(|store| store.get::<bool>("inline_bot.unlocked"))
                    .unwrap_or(false);
                if !already_unlocked && unlock_bot(account.as_ref(), username).await {
                    if let Ok(mut store) = account.store.lock() {
                        let _ = store.set("inline_bot.unlocked", &true);
                        let _ = store.save();
                    }
                }
            }
        }
        Err(err) => {
            warn!("inline bot: getMe failed (is the token valid?): {err}");
            return None;
        }
    }
    account.set_bot_api(Arc::clone(&api));
    let poll_account = Arc::clone(&account);
    let poll_api = Arc::clone(&api);
    tokio::spawn(async move {
        poll_loop(poll_account, poll_api).await;
    });
    Some(api)
}

/// Sends `/start` to the bot so Telegram lets it message the account owner.
async fn unlock_bot(account: &AccountRuntime, username: &str) -> bool {
    match account.tg.resolve_username(username).await {
        Ok(Some(peer)) => match account.tg.send_text(peer, "/start".to_string(), None, false).await {
            Ok(sent) => {
                let _ = account.tg.delete_message(peer, sent.id()).await;
                debug!("inline bot: /start sent to @{username}");
                true
            }
            Err(err) => {
                warn!("inline bot: cannot send /start: {err}");
                false
            }
        },
        Ok(None) => {
            warn!("inline bot: @{username} was not resolved");
            false
        }
        Err(err) => {
            warn!("inline bot: cannot resolve @{username}: {err}");
            false
        }
    }
}

async fn poll_loop(account: Arc<AccountRuntime>, api: Arc<BotApi>) {
    let mut offset: i64 = 0;
    loop {
        match api.get_updates(offset, 25).await {
            Ok(updates) => {
                for update in updates {
                    if let Some(id) = update.get("update_id").and_then(Value::as_i64) {
                        offset = offset.max(id + 1);
                    }
                    if let Some(query) = update.get("callback_query") {
                        if let Err(err) =
                            crate::builtin::help::handle_callback(&account, &api, query).await
                        {
                            warn!("inline callback failed: {err:#}");
                        }
                    }
                    if let Some(query) = update.get("inline_query") {
                        if let Err(err) =
                            crate::builtin::help::handle_inline_query(&account, &api, query).await
                        {
                            warn!("inline query failed: {err:#}");
                        }
                    }
                    if let Some(message) = update.get("message") {
                        if let Err(err) =
                            crate::builtin::help::handle_bot_message(&account, &api, message).await
                        {
                            warn!("bot message failed: {err:#}");
                        }
                    }
                }
            }
            Err(err) => {
                debug!("inline bot polling error: {err}");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}
