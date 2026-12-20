use std::sync::{Arc, RwLock};
use std::time::Duration;

use grammers_client::update::Update;
use sheo_core::util::{layout_translate, match_prefix};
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
    let (api_id, proxy_url) = {
        let cfg = config.read().map_err(|_| anyhow::anyhow!("config lock poisoned"))?;
        let api_id = cfg
            .credentials()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?
            .0;
        (api_id, cfg.proxy_url.clone())
    };

    let session_path = paths.session(account_id);
    if !session_path.exists() {
        anyhow::bail!("session for account {account_id} not found: {}", session_path.display());
    }

    let (tg, updates) = AccountClient::open(&session_path, api_id, proxy_url.as_deref()).await?;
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

    // Start the inline bot (Bot API polling) for interactive inline-keyboard UI.
    crate::inline_ui::start(Arc::clone(&account)).await;

    // Periodic backups (`set_backup_period`).
    crate::builtin::backup::spawn_periodic(Arc::clone(&account));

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
        Update::NewMessage(message) => {
            // Never answer stale commands replayed from the server queue on connect/reconnect.
            let date = message.date().as_second();
            if date < account.started_unix - 5 {
                tracing::debug!(
                    "skip stale message id={} date={} started={}",
                    message.id(),
                    date,
                    account.started_unix
                );
                return Ok(());
            }
            handle_new_message(account, &message).await
        }
        Update::MessageEdited(message) => {
            // Skip edits SheoUB made itself (e.g. the double-prefix escape), otherwise
            // the edited text would immediately be executed as a command.
            let chat = sheo_tl::chat_id(&message.peer_id()).unwrap_or_default();
            if account.take_ignored_edit(chat, message.id()) {
                return Ok(());
            }
            handle_new_message(account, &message).await
        }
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

    // Messages sent through inline bots are never commands (same rule as classic userbots).
    if message.via_bot_id().is_some() {
        return Ok(());
    }

    let original_text = message_text(message);
    if original_text.is_empty() {
        return Ok(());
    }

    // In Saved Messages the `out` flag may be cleared by the server, so messages written
    // by the account owner are detected by sender id as well.
    let owner_id = account.id;
    let outgoing = message.outgoing() || sheo_tl::sender_user_id(message) == Some(owner_id);
    let chat = sheo_tl::chat_id(&message.peer_id()).unwrap_or_default();

    // Blacklisted chats are ignored completely; blacklisted users cannot run commands.
    if account.blacklist_chats().contains(&chat) {
        return Ok(());
    }
    if !outgoing {
        if let Some(sender) = sheo_tl::sender_user_id(message) {
            if account.blacklist_users().contains(&sender) {
                return Ok(());
            }
        }
    }

    let sender_for_prefix = if outgoing {
        owner_id
    } else {
        sheo_tl::sender_user_id(message).unwrap_or(owner_id)
    };
    let prefixes = account.prefixes_for(sender_for_prefix);
    let Some((matched_prefix, switched_layout)) = match_prefix(&original_text, &prefixes) else {
        tracing::debug!("no prefix match for message text {original_text:?}");
        return Ok(());
    };
    tracing::debug!("prefix matched: {matched_prefix:?} layout_switched={switched_layout}");

    // "Answered and forgot": a command message id is processed at most once, ever.
    if account.is_duplicate_message(chat, message.id()) {
        tracing::debug!("skip duplicate message id={} chat={chat}", message.id());
        return Ok(());
    }

    // Escaping trick: an outgoing message that starts with a doubled prefix followed by a
    // known command (e.g. `..help`) is edited to a single-prefix text and is not executed.
    if outgoing {
        let doubled = format!("{matched_prefix}{matched_prefix}");
        if original_text.starts_with(&doubled)
            && original_text.chars().count() > doubled.chars().count()
        {
            let remainder = &original_text[doubled.len()..];
            let candidate = remainder
                .trim_start()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .split('@')
                .next()
                .unwrap_or("")
                .to_lowercase();
            if !candidate.is_empty() && account.registry.find(&candidate).is_some() {
                let new_text = original_text[matched_prefix.len()..].to_string();
                if let Some(peer) = message.peer_ref().await.ok().flatten() {
                    let chat = sheo_tl::chat_id(&message.peer_id()).unwrap_or_default();
                    account.mark_ignored_edit(chat, message.id());
                    if let Err(err) = account.tg.edit_text(peer, message.id(), new_text).await {
                        warn!("double-prefix escape edit failed: {err}");
                    }
                }
                return Ok(());
            }
        }
    }

    // If the prefix was typed on the wrong keyboard layout, translate the whole message.
    let working: String = if switched_layout {
        layout_translate(&original_text)
    } else {
        original_text.clone()
    };
    let after_prefix: String = working
        .chars()
        .skip(matched_prefix.chars().count())
        .collect();
    let after_prefix = after_prefix.trim();
    if after_prefix.is_empty() {
        return Ok(());
    }

    let mut split = after_prefix.splitn(2, char::is_whitespace);
    let raw_command = split.next().unwrap_or("");
    let mut tag_split = raw_command.splitn(2, '@');
    let invoked = tag_split.next().unwrap_or("").to_lowercase();
    let tag = tag_split.next();
    let mut args = split.next().unwrap_or("").trim().to_string();

    if invoked.is_empty() {
        return Ok(());
    }

    // `command@me` works only for outgoing messages, `command@own_username` for any
    // message; any other tag addresses a different account and must be ignored.
    if let Some(tag) = tag {
        let tag = tag.to_lowercase();
        if tag == "me" {
            if !outgoing {
                return Ok(());
            }
        } else if !account.usernames().iter().any(|name| name == &tag) {
            return Ok(());
        }
    }

    // Resolve aliases: alias -> "command [preset args]".
    let lookup_name = if account.registry.find(&invoked).is_some() {
        invoked.clone()
    } else if let Some(target) = account.aliases().get(&invoked) {
        let mut parts = target.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("").to_lowercase();
        let preset = parts.next().unwrap_or("").trim();
        if !preset.is_empty() {
            args = if args.is_empty() {
                preset.to_string()
            } else {
                format!("{preset} {args}")
            };
        }
        name
    } else {
        invoked.clone()
    };

    let Some(command) = account.registry.find(&lookup_name) else {
        // Not a built-in command: try Heroku (Python) modules.
        return run_heroku_command(
            account,
            message,
            &lookup_name,
            &args,
            outgoing,
            owner_id,
            chat,
            &original_text,
        )
        .await;
    };
    tracing::debug!("command found: {} (outgoing={outgoing})", command.def.name);

    // Disabled modules and commands are completely silent.
    if account.is_module_disabled(command.module.name()) {
        tracing::debug!("module {} is disabled", command.module.name());
        return Ok(());
    }
    if account
        .disabled_commands()
        .iter()
        .any(|name| name == command.def.name)
    {
        tracing::debug!("command {} is disabled", command.def.name);
        return Ok(());
    }

    let module_name = command.module.name();
    if account
        .blacklist_modules()
        .iter()
        .any(|entry| entry == &format!("{chat}:{module_name}"))
    {
        tracing::debug!("module {module_name} is blacklisted in chat {chat}");
        return Ok(());
    }

    // The owner is the logged-in account itself. Outgoing messages always belong to the owner.
    let sender_id = if outgoing {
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

    // Temporary security rules (`tsec`) can forbid commands for a user, a chat or a group.
    if account.is_denied(sender_id, chat, command.def.name, module_name) {
        tracing::debug!(
            "command {} denied by tsec for sender {sender_id} in chat {chat}",
            command.def.name
        );
        return Ok(());
    }

    // NoNick: in groups, incoming messages must mention the account unless allowed.
    if !outgoing && chat < 0 && !mentioned_account(&working, account) {
        let allowed = account.no_nickname()
            || account
                .nonick_cmds()
                .iter()
                .any(|name| name == command.def.name || name == &lookup_name)
            || account.nonick_users().contains(&sender_id)
            || account.nonick_chats().contains(&chat);
        if !allowed {
            tracing::debug!("group message ignored: account is not mentioned and NoNick is off");
            return Ok(());
        }
    }

    let owners = account.owners_list();
    let sudo = account.sudo_list();
    if !command
        .def
        .permission
        .allows_with(sender_id, owner_id, &owners, &sudo)
    {
        tracing::debug!(
            "permission denied for command {}: sender={sender_id} owner={owner_id}",
            command.def.name
        );
        return Ok(());
    }

    let Some(peer) = message.peer_ref().await.ok().flatten() else {
        warn!("cannot resolve peer ref for message {}", message.id());
        return Ok(());
    };

    let ctx = CommandContext {
        account: Arc::clone(account),
        registry: Arc::clone(&account.registry),
        command: command.def.name,
        invoked_as: invoked,
        args,
        raw_text: original_text,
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

/// Dispatches an unknown command to Heroku (Python) modules.
#[allow(clippy::too_many_arguments)]
async fn run_heroku_command(
    account: &Arc<AccountRuntime>,
    message: &grammers_client::update::Message,
    invoked: &str,
    args: &str,
    outgoing: bool,
    owner_id: i64,
    chat: i64,
    original_text: &str,
) -> anyhow::Result<()> {
    let Some((module, _command)) = crate::heroku_mods::find_command(account, invoked) else {
        tracing::debug!("unknown command: {invoked:?}");
        return Ok(());
    };
    let sender_id = if outgoing {
        owner_id
    } else {
        match sheo_tl::sender_user_id(message) {
            Some(id) => id,
            None => return Ok(()),
        }
    };
    // Heroku modules are owner-only by default (same default security mask as the reference).
    if sender_id != owner_id && !account.owners_list().contains(&sender_id) {
        tracing::debug!("Heroku command {invoked} denied for sender {sender_id}");
        return Ok(());
    }
    if account
        .disabled_commands()
        .iter()
        .any(|name| name.eq_ignore_ascii_case(invoked))
    {
        return Ok(());
    }
    if account.is_denied(sender_id, chat, invoked, &module.stem) {
        tracing::debug!("Heroku command {invoked} denied by tsec");
        return Ok(());
    }
    if !outgoing && chat < 0 && !mentioned_account(original_text, account) {
        let allowed = account.no_nickname()
            || account
                .nonick_cmds()
                .iter()
                .any(|name| name.eq_ignore_ascii_case(invoked))
            || account.nonick_users().contains(&sender_id)
            || account.nonick_chats().contains(&chat);
        if !allowed {
            tracing::debug!("Heroku command {invoked} ignored: NoNick is off and the account is not mentioned");
            return Ok(());
        }
    }
    let Some(peer) = message.peer_ref().await.ok().flatten() else {
        return Ok(());
    };
    let prefix = account.prefix_for(sender_id);
    let event = crate::heroku_mods::HerokuEvent {
        peer,
        invoked: invoked.to_string(),
        args_raw: args.to_string(),
        chat_id: chat,
        message_id: message.id(),
        sender_id,
        is_private: chat > 0,
        reply_to: sheo_tl::reply_to_message_id(message),
        prefix,
    };
    let task_account = std::sync::Arc::clone(account);
    let message_id = message.id();
    tokio::spawn(async move {
        if let Err(err) = crate::heroku_mods::execute(&task_account, &module, &event).await {
            warn!("Heroku module {} failed: {err:#}", module.name);
            let lang = task_account.lang();
            let theme = task_account.theme();
            let text = task_account.sanitize_text(format!(
                "{} {}",
                theme.icons.err,
                tf(
                    lang,
                    "error.command_failed",
                    &[("error", &err.to_string())]
                )
            ));
            let _ = task_account
                .tg
                .send_text(peer, text, Some(message_id), false)
                .await;
        }
    });
    Ok(())
}

/// Whether the message text mentions one of the account usernames (NoNick check).
fn mentioned_account(text: &str, account: &AccountRuntime) -> bool {
    let lower = text.to_lowercase();
    account
        .usernames()
        .iter()
        .any(|name| lower.contains(&format!("@{name}")))
}
