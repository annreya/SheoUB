//! Private forum channel with service topics (Logs, Backups) ported from Heroku.

use serde_json::{Value, json};

use crate::runtime::AccountRuntime;

pub const CHANNEL_TITLE: &str = "hetor-userbot";
const CHANNEL_ABOUT: &str = "Служебные топики hetor-userbot: логи и резервные копии";
const CACHE_KEY: &str = "heroku.forums.forums_cache";
const CHANNEL_ID_KEY: &str = "heroku.forums.channel_id";
const CHANNEL_HASH_KEY: &str = "heroku.forums.channel_hash";

fn cached_channel(account: &AccountRuntime) -> Option<(i64, i64)> {
    let store = account.store.lock().ok()?;
    let id: i64 = store.get(CHANNEL_ID_KEY)?;
    let hash: i64 = store.get(CHANNEL_HASH_KEY).unwrap_or(0);
    Some((id, hash))
}

fn save_channel(account: &AccountRuntime, id: i64, hash: i64) -> anyhow::Result<()> {
    if let Ok(mut store) = account.store.lock() {
        store.set(CHANNEL_ID_KEY, &id)?;
        store.set(CHANNEL_HASH_KEY, &hash)?;
        store.save()?;
    }
    Ok(())
}

fn cached_topic(account: &AccountRuntime, title: &str) -> Option<i32> {
    let store = account.store.lock().ok()?;
    let cache: Value = store.get(CACHE_KEY)?;
    cache
        .get(CHANNEL_TITLE)
        .and_then(|channel| channel.get(title))
        .and_then(Value::as_i64)
        .and_then(|id| i32::try_from(id).ok())
}

fn save_topic(account: &AccountRuntime, title: &str, topic_id: i32) -> anyhow::Result<()> {
    if let Ok(mut store) = account.store.lock() {
        let mut cache: Value = store.get(CACHE_KEY).unwrap_or_else(|| json!({}));
        if !cache.is_object() {
            cache = json!({});
        }
        let root = cache.as_object_mut().expect("object");
        let entry = root
            .entry(CHANNEL_TITLE.to_string())
            .or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        entry
            .as_object_mut()
            .expect("object")
            .insert(title.to_string(), json!(topic_id));
        store.set(CACHE_KEY, &cache)?;
        store.save()?;
    }
    Ok(())
}

/// Returns (or creates) the private forum channel used for service topics.
pub async fn ensure_channel(account: &AccountRuntime) -> anyhow::Result<(i64, i64)> {
    if let Some((id, hash)) = cached_channel(account) {
        if hash != 0 {
            return Ok((id, hash));
        }
    }
    let (id, hash) = account
        .tg
        .create_forum_channel(CHANNEL_TITLE, CHANNEL_ABOUT)
        .await?;
    save_channel(account, id, hash)?;
    Ok((id, hash))
}

/// Returns the forum topic id, creating the topic when it does not exist yet.
pub async fn ensure_topic(
    account: &AccountRuntime,
    title: &str,
    description: Option<&str>,
) -> anyhow::Result<(hetor_tl::PeerRef, i32)> {
    let (channel_id, hash) = ensure_channel(account).await?;
    let peer = hetor_tl::AccountClient::channel_ref(channel_id, hash)
        .ok_or_else(|| anyhow::anyhow!("invalid forum channel id {channel_id}"))?;
    if let Some(topic_id) = cached_topic(account, title) {
        return Ok((peer, topic_id));
    }
    let icon = if account.is_premium() {
        Some(5877307202888273539)
    } else {
        None
    };
    let topic_id = account
        .tg
        .ensure_forum_topic(peer, title, description, icon)
        .await?;
    save_topic(account, title, topic_id)?;
    Ok((peer, topic_id))
}

/// Topic where `.logs` files and error reports are stored.
pub async fn logs_topic(account: &AccountRuntime) -> anyhow::Result<(hetor_tl::PeerRef, i32)> {
    ensure_topic(
        account,
        "Logs",
        Some("Журналы и отчёты об ошибках hetor-userbot"),
    )
    .await
}

/// Topic where database and module backups are stored.
pub async fn backups_topic(account: &AccountRuntime) -> anyhow::Result<(hetor_tl::PeerRef, i32)> {
    ensure_topic(account, "Backups", Some("Резервные копии hetor-userbot"))
        .await
}

const BOT_INVITED_KEY: &str = "hetor.forums.bot_invited_channel";

/// Numeric chat id in Bot API format (`-100...`) for a supergroup/channel.
pub fn bot_chat_id(channel_id: i64) -> i64 {
    -1_000_000_000_000 - channel_id.abs()
}

/// Returns the cached service channel id, creating the forum channel if needed.
pub async fn service_channel_id(account: &AccountRuntime) -> anyhow::Result<i64> {
    Ok(ensure_channel(account).await?.0)
}

/// Ensures the inline bot is a member of the service forum channel (needed for Bot API posts).
pub async fn ensure_bot_member(account: &AccountRuntime) -> anyhow::Result<i64> {
    let (channel_id, hash) = ensure_channel(account).await?;
    let invited: Option<i64> = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get(BOT_INVITED_KEY));
    if invited == Some(channel_id) {
        return Ok(channel_id);
    }
    let username = account
        .config
        .read()
        .ok()
        .and_then(|cfg| cfg.inline_bot.username.clone())
        .filter(|value| !value.trim().is_empty());
    if let Some(username) = username {
        account
            .tg
            .invite_bot_to_channel(channel_id, hash, username.trim())
            .await?;
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set(BOT_INVITED_KEY, &channel_id);
            let _ = store.save();
        }
    }
    Ok(channel_id)
}
