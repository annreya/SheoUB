//! Automated inline-bot creation through @BotFather.
//!
//! When no inline bot token is configured and `inline_bot.auto_create` is enabled,
//! hetor walks through the `/newbot` dialog: sends the command, picks a name,
//! submits a generated username, extracts the token from BotFather's reply and
//! stores it into the global config.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hetor_core::util::truncate;
use hetor_tl::PeerRef;
use tracing::{debug, info, warn};

use crate::runtime::AccountRuntime;

/// Telegram user id of @BotFather.
pub const BOTFATHER_ID: i64 = 93_372_553;

const STAGE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_ATTEMPTS: u32 = 5;

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    WaitName,
    WaitUsername,
}

#[derive(Default)]
pub struct BotFatherState {
    pub stage: Stage,
    pub started_at: Option<Instant>,
    pub attempts: u32,
}

impl BotFatherState {
    fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.started_at = None;
        self.attempts = 0;
    }
}

/// Starts the `/newbot` dialog when the inline bot is missing and auto-create is allowed.
pub async fn ensure_inline_bot(account: &Arc<AccountRuntime>) {
    {
        let cfg = match account.config.read() {
            Ok(cfg) => cfg,
            Err(_) => return,
        };
        let token_missing = cfg
            .inline_bot
            .token
            .as_deref()
            .map(|token| token.trim().is_empty())
            .unwrap_or(true);
        if !token_missing || !cfg.inline_bot.auto_create {
            return;
        }
    }

    {
        let state = match account.botfather.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        if state.stage != Stage::Idle {
            return;
        }
    }

    let Some(peer) = resolve_botfather(account).await else {
        warn!("inline bot auto-create: cannot resolve @BotFather");
        return;
    };
    if let Err(err) = account
        .tg
        .send_text(peer, "/newbot".to_string(), None, false)
        .await
    {
        warn!("inline bot auto-create: cannot send /newbot: {err}");
        return;
    }
    if let Ok(mut state) = account.botfather.lock() {
        state.stage = Stage::WaitName;
        state.started_at = Some(Instant::now());
        state.attempts = 0;
    }
    info!("inline bot auto-create: /newbot sent to BotFather");
}

/// Handles a message from BotFather while the dialog is active.
pub async fn handle_incoming(
    account: &Arc<AccountRuntime>,
    message: &grammers_client::update::Message,
) -> anyhow::Result<()> {
    if hetor_tl::sender_user_id(message) != Some(BOTFATHER_ID) {
        return Ok(());
    }

    let raw_text = hetor_tl::message_text(message);
    let text = raw_text.to_lowercase();

    let stage = {
        let mut state = match account.botfather.lock() {
            Ok(state) => state,
            Err(_) => return Ok(()),
        };
        if state.stage == Stage::Idle {
            debug!("BotFather message ignored (idle): {}", truncate(&raw_text, 80));
            return Ok(());
        }
        if let Some(started) = state.started_at {
            if started.elapsed() > STAGE_TIMEOUT {
                state.reset();
                return Ok(());
            }
        }
        state.stage.clone()
    };

    // The token usually arrives right away — check it first in every stage.
    if let Some(token) = parse_token(&raw_text) {
        save_token(account, &token, &raw_text);
        return Ok(());
    }

    let refused = text.contains("sorry")
        || text.contains("too many attempts")
        || text.contains("error")
        || text.contains("can't")
        || text.contains("cannot");

    match stage {
        Stage::Idle => Ok(()),
        Stage::WaitName => {
            // Spamban or the 20-bot limit: BotFather will not create a bot for this account.
            if refused || text.contains("cannot create new bots") || text.contains("20") {
                warn!(
                    "inline bot auto-create: BotFather refused to create a bot: {}",
                    truncate(&raw_text, 160)
                );
                reset(account);
                return Ok(());
            }
            let name = format!("nexors Assistant {}", account.id % 100_000);
            send_to_botfather(account, &name).await?;
            if let Ok(mut state) = account.botfather.lock() {
                state.stage = Stage::WaitUsername;
            }
            debug!("inline bot auto-create: bot name sent");
            Ok(())
        }
        Stage::WaitUsername => {
            if refused
                || text.contains("username")
                || text.contains("already taken")
                || text.contains("invalid")
            {
                let attempts = match account.botfather.lock() {
                    Ok(mut state) => {
                        if state.attempts >= MAX_ATTEMPTS {
                            warn!("inline bot auto-create: exhausted username attempts");
                            state.reset();
                            return Ok(());
                        }
                        state.attempts += 1;
                        state.attempts
                    }
                    Err(_) => return Ok(()),
                };
                let preferred: Option<String> = account
                    .store
                    .lock()
                    .ok()
                    .and_then(|store| store.get::<String>("inline.custom_bot"));
                let username = if attempts == 1 {
                    preferred.unwrap_or_else(make_username)
                } else {
                    make_username()
                };
                debug!("inline bot auto-create: trying username {username} (attempt {attempts})");
                send_to_botfather(account, &username).await?;
            } else {
                debug!(
                    "inline bot auto-create: waiting for token, BotFather said: {}",
                    truncate(&raw_text, 120)
                );
            }
            Ok(())
        }
    }
}

fn reset(account: &Arc<AccountRuntime>) {
    if let Ok(mut state) = account.botfather.lock() {
        state.reset();
    }
}

async fn send_to_botfather(account: &Arc<AccountRuntime>, text: &str) -> anyhow::Result<()> {
    let Some(peer) = resolve_botfather(account).await else {
        anyhow::bail!("cannot resolve @BotFather");
    };
    account
        .tg
        .send_text(peer, text.to_string(), None, false)
        .await?;
    Ok(())
}

async fn resolve_botfather(account: &Arc<AccountRuntime>) -> Option<PeerRef> {
    match account.tg.resolve_username("BotFather").await {
        Ok(peer) => peer,
        Err(err) => {
            warn!("resolve @BotFather failed: {err}");
            None
        }
    }
}

/// Generates a lowercase Telegram bot username ending with `bot`.
fn make_username() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut suffix = String::with_capacity(10);
    for _ in 0..10 {
        let index = rand::random::<u8>() as usize % ALPHABET.len();
        suffix.push(ALPHABET[index] as char);
    }
    format!("nexors{suffix}bot")
}

/// Extracts a bot token (`123456:ABC…`) from BotFather's message.
pub fn parse_token(text: &str) -> Option<String> {
    for raw in text.split_whitespace() {
        let candidate = raw.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || c == '_' || c == '-'));
        let Some((left, right)) = candidate.split_once(':') else {
            continue;
        };
        if left.len() < 5 || !left.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if right.len() < 20
            || !right
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        return Some(candidate.to_string());
    }
    None
}

/// Extracts `username` from a `t.me/username` link in BotFather's message.
pub fn parse_username(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("t.me/")?;
    let username: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if username.is_empty() {
        None
    } else {
        Some(username)
    }
}

fn save_token(account: &Arc<AccountRuntime>, token: &str, full_text: &str) {
    let username = parse_username(full_text);
    let saved = {
        let mut cfg = match account.config.write() {
            Ok(cfg) => cfg,
            Err(_) => return,
        };
        cfg.inline_bot.token = Some(token.to_string());
        if let Some(name) = &username {
            cfg.inline_bot.username = Some(name.clone());
        }
        cfg.save(&account.paths.config())
    };
    match saved {
        Ok(()) => {
            info!(
                "inline bot created: {}",
                username.map(|u| format!("@{u}")).unwrap_or_else(|| "username unknown".to_string())
            );
            let account = Arc::clone(account);
            tokio::spawn(async move {
                crate::inline_ui::start(Arc::clone(&account)).await;
                crate::builtin::help::start_onboarding(&account).await;
            });
        }
        Err(err) => warn!("inline bot auto-create: cannot save config: {err}"),
    }
    reset(account);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_token_from_botfather_reply() {
        let text = "Done! Congratulations on your new bot. You will find it at t.me/hetorabc_bot.\nUse this token to access the HTTP API:\n123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw\nKeep your token secure";
        assert_eq!(
            parse_token(text).as_deref(),
            Some("123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw")
        );
        assert_eq!(parse_username(text).as_deref(), Some("hetorabc_bot"));
    }

    #[test]
    fn ignores_non_tokens() {
        assert!(parse_token("hello:world").is_none());
        assert!(parse_token("no tokens here").is_none());
        assert!(parse_username("no link here").is_none());
    }

    #[test]
    fn generated_usernames_are_valid() {
        let username = make_username();
        assert!(username.ends_with("bot"));
        assert!(username.len() <= 32);
        assert!(username.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    }
}
