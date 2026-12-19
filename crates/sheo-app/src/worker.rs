use std::sync::{Arc, RwLock};
use std::time::Duration;

use grammers_client::update::Update;
use sheo_core::{AppPaths, Config, Lang, Store, tf};
use sheo_tl::{AccountClient, message_text};
use tracing::{error, info, warn};

use crate::registry::{CommandContext, Registry};
use crate::runtime::AccountRuntime;

/// Runs the update loop for a single account. Never returns unless the stream breaks fatally.
pub async fn run_account(
    paths: AppPaths,
    config: Arc<RwLock<Config>>,
    registry: Arc<Registry>,
    account_id: i64,
) -> anyhow::Result<()> {
    let api_id = {
        let cfg = config.read().map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
        cfg.credentials()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?
            .0
    };

    let session_path = paths.session(account_id);
    if !session_path.exists() {
        anyhow::bail!("session for account {account_id} not found: {}", session_path.display());
    }

    let (tg, updates) = AccountClient::open(&session_path, api_id).await?;
    if !tg.is_authorized().await? {
        anyhow::bail!("account {account_id} is not authorized; run `sheo login` again");
    }
    let user = tg.me().await?;
    sheo_tl::log_login_ok(&user);

    let store = Store::load(paths.store(account_id));
    let account = Arc::new(AccountRuntime::new(
        account_id,
        user,
        tg,
        paths.clone(),
        Arc::clone(&config),
        Arc::clone(&registry),
        store,
    ));

    let mut stream = account.tg.stream_updates(updates).await?;
    info!("account {account_id}: update loop started");

    // If no inline bot token is configured, create one through BotFather.
    crate::botfather::ensure_inline_bot(&account).await;

    loop {
        match stream.next().await {
            Ok(update) => {
                if let Err(err) = handle_update(&account, update).await {
                    warn!("account {account_id}: update handling failed: {err:#}");
                }
            }
            Err(err) => {
                warn!("account {account_id}: update stream error: {err}; reconnecting in 2s");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

/// Dispatches a single grammers update.
pub async fn handle_update(account: &Arc<AccountRuntime>, update: Update) -> anyhow::Result<()> {
    match update {
        Update::NewMessage(message) => handle_new_message(account, &message).await,
        Update::MessageEdited(message) => handle_new_message(account, &message).await,
        _ => Ok(()),
    }
}

async fn handle_new_message(
    account: &Arc<AccountRuntime>,
    message: &grammers_client::update::Message,
) -> anyhow::Result<()> {
    // BotFather replies drive the inline-bot auto-creation flow.
    if !message.outgoing() && sheo_tl::sender_user_id(message) == Some(crate::botfather::BOTFATHER_ID) {
        crate::botfather::handle_incoming(account, message).await?;
        return Ok(());
    }

    let text = message_text(message);
    if text.is_empty() {
        return Ok(());
    }

    let trimmed = text.trim_start();
    let prefix = account.prefix();
    let mut matched_prefix: Option<char> = None;
    for ch in prefix.chars() {
        if trimmed.starts_with(ch) {
            matched_prefix = Some(ch);
            break;
        }
    }
    let Some(prefix_char) = matched_prefix else {
        return Ok(());
    };

    let body = trimmed[prefix_char.len_utf8()..].trim_start();
    let mut split = body.splitn(2, char::is_whitespace);
    let invoked = split.next().unwrap_or("").to_lowercase();
    if invoked.is_empty() {
        return Ok(());
    }
    let args = split.next().unwrap_or("").trim().to_string();

    let Some(command) = account.registry.find(&invoked) else {
        return Ok(());
    };

    // Disabled modules are completely silent.
    if account.is_module_disabled(command.module.name()) {
        return Ok(());
    }

    // The owner is the logged-in account itself. Outgoing messages always belong to the owner.
    let owner_id = account.id;
    let sender_id = if message.outgoing() {
        owner_id
    } else {
        match sheo_tl::sender_user_id(message) {
            Some(id) => id,
            None => return Ok(()),
        }
    };

    // Ignore messages from bots (BotFather dialogs etc. must not trigger user commands).
    if let Some(sender) = message.sender() {
        if let grammers_client::peer::Peer::User(user) = sender {
            if user.is_bot() && sender_id != owner_id {
                return Ok(());
            }
        }
    }

    let sudo = account.sudo_list();
    if !command.def.permission.allows(sender_id, owner_id, &sudo) {
        return Ok(());
    }

    let Some(peer) = message.peer_ref().await.ok().flatten() else {
        warn!("cannot resolve peer ref for message {}", message.id());
        return Ok(());
    };
    let chat = sheo_tl::chat_id(&message.peer_id()).unwrap_or_default();

    let ctx = CommandContext {
        account: Arc::clone(account),
        registry: Arc::clone(&account.registry),
        command: command.def.name,
        invoked_as: invoked,
        args,
        raw_text: text,
        peer,
        chat_id: chat,
        message_id: message.id(),
        reply_to: sheo_tl::reply_to_message_id(message),
        sender_id,
        is_private: chat > 0,
        lang: account.lang(),
    };

    match command.module.on_command(&ctx).await {
        Ok(()) => Ok(()),
        Err(err) => {
            error!("command `{}` failed: {err:#}", command.def.name);
            let lang: Lang = ctx.lang;
            let theme = account.theme();
            let text = format!(
                "{} {}",
                theme.icons.err,
                tf(lang, "error.command_failed", &[("error", &err.to_string())])
            );
            let _ = ctx.reply_text(text).await;
            Ok(())
        }
    }
}
