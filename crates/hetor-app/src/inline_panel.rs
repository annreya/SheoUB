//! Reusable inline-bot Rich Message articles posted into the originating chat.

use hetor_tl::PeerRef;

use crate::runtime::{AccountRuntime, PendingInline};

/// Generates a short random token with the given prefix.
pub fn new_token(prefix: &str) -> String {
    format!("{prefix}{:032x}", rand::random::<u128>())
}

/// Registers a rich article for the inline bot and makes the userbot post it into `peer`.
pub async fn send_article(
    account: &AccountRuntime,
    peer: PeerRef,
    chat_id: i64,
    title: &str,
    description: &str,
    html: String,
    reply_to: Option<i32>,
    topic_id: Option<i32>,
) -> anyhow::Result<()> {
    if account.bot_api().is_none() {
        anyhow::bail!("inline bot is not running");
    }
    let username = account
        .config
        .read()
        .ok()
        .and_then(|cfg| cfg.inline_bot.username.clone())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("inline bot username is unknown"))?;
    let token = new_token("h");
    account.register_inline_unit(
        token.clone(),
        PendingInline {
            title: account.sanitize_text(title.to_string()),
            description: account.sanitize_text(description.to_string()),
            html: account.sanitize_html(html),
        },
    );
    account.remember_panel_peer(chat_id, peer);
    if let Err(err) = account
        .tg
        .send_inline_result(&username, &token, peer, reply_to, topic_id)
        .await
    {
        let _ = account.take_inline_unit(&token);
        return Err(err);
    }
    Ok(())
}
