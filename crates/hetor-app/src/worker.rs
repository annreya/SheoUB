use std::sync::{Arc, RwLock};
use std::time::Duration;

use grammers_client::update::Update;
use grammers_tl_types as tl;
use hetor_core::util::{escape_html, html_to_plain, layout_translate, match_prefix};
use hetor_core::{AppPaths, Config, Store, t};
use hetor_tl::{AccountClient, PeerId, PeerRef, message_text};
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
        anyhow::bail!("account {account_id} is not authorized; run `hetor login` again");
    }
    let user = tg.me().await?;
    hetor_tl::log_login_ok(&user);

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

    // Heroku creates a private forum with a Logs topic as soon as the userbot is connected.
    {
        let log_account = Arc::clone(&account);
        tokio::spawn(async move {
            match crate::forums::logs_topic(&log_account).await {
                Ok((_, topic_id)) => {
                    info!("account {account_id}: logs forum topic ready (topic {topic_id})");
                }
                Err(err) => {
                    warn!("account {account_id}: cannot prepare logs forum topic: {err:#}");
                }
            }
        });
    }

    // First-run onboarding: welcome -> language -> backup period.
    {
        let onb_account = Arc::clone(&account);
        tokio::spawn(async move {
            crate::builtin::help::start_onboarding(&onb_account).await;
        });
    }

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
            // Skip edits hetor made itself (e.g. the double-prefix escape), otherwise
            // the edited text would immediately be executed as a command.
            let chat = hetor_tl::chat_id(&message.peer_id()).unwrap_or_default();
            if account.take_ignored_edit(chat, message.id()) {
                return Ok(());
            }
            handle_new_message(account, &message).await
        }
        Update::Raw(raw) => {
            if let tl::enums::Update::DraftMessage(update) = raw.raw {
                handle_draft_message(account, update).await?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn handle_new_message(
    account: &Arc<AccountRuntime>,
    message: &grammers_client::update::Message,
) -> anyhow::Result<()> {
    // BotFather replies drive the inline-bot auto-creation flow.
    if !message.outgoing() && hetor_tl::sender_user_id(message) == Some(crate::botfather::BOTFATHER_ID) {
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
    let outgoing = message.outgoing() || hetor_tl::sender_user_id(message) == Some(owner_id);
    let chat = hetor_tl::chat_id(&message.peer_id()).unwrap_or_default();

    // Blacklisted chats are ignored completely; blacklisted users cannot run commands.
    if account.blacklist_chats().contains(&chat) {
        return Ok(());
    }
    if !outgoing {
        if let Some(sender) = hetor_tl::sender_user_id(message) {
            if account.blacklist_users().contains(&sender) {
                return Ok(());
            }
        }
    }

    let sender_for_prefix = if outgoing {
        owner_id
    } else {
        hetor_tl::sender_user_id(message).unwrap_or(owner_id)
    };
    // A pending value input from `.cfg` consumes the next plain message from an owner/sudo user.
    let privileged_sender = outgoing
        || sender_for_prefix == owner_id
        || account.owners_list().contains(&sender_for_prefix);
    if privileged_sender && account.has_pending_input(chat) {
        let prefixes_owner = account.prefixes_for(owner_id);
        let trimmed = original_text.trim_start();
        let looks_like_command = prefixes_owner
            .iter()
            .filter(|prefix| !prefix.is_empty())
            .any(|prefix| trimmed.starts_with(prefix.as_str()));
        if !looks_like_command {
            if let Some(peer) = message.peer_ref().await.ok().flatten() {
                if crate::builtin::cfg::consume_pending_input(
                    account,
                    chat,
                    peer,
                    message.id(),
                    &original_text,
                )
                .await
                {
                    return Ok(());
                }
            }
        }
    }
    let prefixes = account.prefixes_for(sender_for_prefix);
    let Some((matched_prefix, switched_layout)) = match_prefix(&original_text, &prefixes) else {
        tracing::debug!("no prefix match for message text {original_text:?}");
        return Ok(());
    };
    tracing::debug!("prefix matched: {matched_prefix:?} layout_switched={switched_layout}");

    // "Answered and forgot": the same (message id, text) pair is processed at most once.
    // A different hash is stored for edited text, so editing a message into a command works.
    if account.is_duplicate_message(chat, message.id(), &original_text) {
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
                    account.mark_ignored_edit(chat, message.id());
                    if let Err(err) = account.tg.edit_text(peer, message.id(), new_text).await {
                        warn!("double-prefix escape edit failed: {err}");
                    }
                }
                return Ok(());
            }
        }
    }

    // Ignore messages from bots (BotFather dialogs etc. must not trigger user commands).
    let sender_id = if outgoing {
        owner_id
    } else {
        match hetor_tl::sender_user_id(message) {
            Some(id) => id,
            None => return Ok(()),
        }
    };
    if let Some(sender) = message.sender() {
        if let grammers_client::peer::Peer::User(user) = sender {
            if user.is_bot() && sender_id != owner_id {
                return Ok(());
            }
        }
    }

    let Some(peer) = message.peer_ref().await.ok().flatten() else {
        warn!("cannot resolve peer ref for message {}", message.id());
        return Ok(());
    };

    execute_prefixed_command(
        account,
        CmdInput {
            original_text,
            matched_prefix,
            switched_layout,
            outgoing,
            sender_id,
            chat,
            peer,
            message_id: message.id(),
            reply_to: hetor_tl::reply_to_message_id(message),
            topic_id: hetor_tl::topic_id(message),
        },
    )
    .await
}

/// Handles `updateDraftMessage`: `.command ..` in a draft executes without sending it.
async fn handle_draft_message(
    account: &Arc<AccountRuntime>,
    update: tl::types::UpdateDraftMessage,
) -> anyhow::Result<()> {
    let tl::enums::DraftMessage::Message(draft) = update.draft else {
        return Ok(());
    };
    let Some(peer_id) = tl_peer_to_peer_id(&update.peer) else {
        return Ok(());
    };
    handle_draft_text(account, peer_id, &draft.message).await
}

/// Executes a command text read from a draft (`peer_id` + draft text).
pub async fn handle_draft_text(
    account: &Arc<AccountRuntime>,
    peer_id: PeerId,
    draft_text: &str,
) -> anyhow::Result<()> {
    let text = draft_text.trim().to_string();
    if text.is_empty() {
        return Ok(());
    }
    // Draft execution is available only to the logged-in owner session (updates of drafts
    // only ever arrive for the account's own session; added owners use their own prefixes).
    let chat = hetor_tl::chat_id(&peer_id).unwrap_or_default();
    if account.blacklist_chats().contains(&chat) {
        return Ok(());
    }
    let prefixes = account.prefixes_for(account.id);
    let Some(command_text) = parse_draft_command(&text, &prefixes) else {
        return Ok(());
    };
    let (matched_prefix, switched_layout) = match match_prefix(&command_text, &prefixes) {
        Some(value) => value,
        None => return Ok(()),
    };
    if !account.mark_draft_executed(chat, &command_text) {
        return Ok(());
    }
    let Some(peer) = resolve_peer_ref(account, peer_id).await else {
        warn!("draft command: cannot resolve peer for chat {chat}");
        return Ok(());
    };
    let _ = account.tg.clear_draft(peer).await;
    tracing::debug!("draft command accepted: {command_text:?}");
    execute_prefixed_command(
        account,
        CmdInput {
            original_text: command_text,
            matched_prefix,
            switched_layout,
            outgoing: true,
            sender_id: account.id,
            chat,
            peer,
            message_id: 0,
            reply_to: None,
            topic_id: None,
        },
    )
    .await
}

/// Extracts the command text from a draft ending with a doubled active prefix
/// (for example `.ping ..` or `&ping &&`).
pub fn parse_draft_command(text: &str, prefixes: &[String]) -> Option<String> {
    let trimmed = text.trim_end();
    let mut best: Option<&String> = None;
    for prefix in prefixes {
        if prefix.is_empty() {
            continue;
        }
        let doubled = format!("{prefix}{prefix}");
        if trimmed.ends_with(&doubled) {
            if best
                .map(|current| prefix.chars().count() > current.chars().count())
                .unwrap_or(true)
            {
                best = Some(prefix);
            }
        }
    }
    let prefix = best?;
    let suffix_len = prefix.len() * 2;
    if trimmed.len() < suffix_len {
        return None;
    }
    let command = trimmed[..trimmed.len() - suffix_len].trim_end().to_string();
    if command.is_empty() {
        return None;
    }
    let (matched, _) = match_prefix(&command, prefixes)?;
    if command.len() <= matched.len() {
        return None;
    }
    Some(command)
}

fn tl_peer_to_peer_id(peer: &tl::enums::Peer) -> Option<PeerId> {
    match peer {
        tl::enums::Peer::User(value) => PeerId::user(value.user_id),
        tl::enums::Peer::Chat(value) => PeerId::chat(value.chat_id),
        tl::enums::Peer::Channel(value) => PeerId::channel(value.channel_id),
    }
}

async fn resolve_peer_ref(account: &AccountRuntime, peer_id: PeerId) -> Option<PeerRef> {
    use grammers_session::Session as _;
    if let Ok(Some(peer)) = account.tg.session.peer_ref(peer_id).await {
        return Some(peer);
    }
    if peer_id.bare_id() == Some(account.id) {
        if let Ok(peer) = account.tg.self_peer().await {
            return Some(peer);
        }
    }
    peer_id
        .bare_id()
        .map(|_| peer_id.to_ambient_ref())
}

struct CmdInput {
    original_text: String,
    matched_prefix: String,
    switched_layout: bool,
    outgoing: bool,
    sender_id: i64,
    chat: i64,
    peer: PeerRef,
    message_id: i32,
    reply_to: Option<i32>,
    topic_id: Option<i32>,
}

async fn execute_prefixed_command(
    account: &Arc<AccountRuntime>,
    input: CmdInput,
) -> anyhow::Result<()> {
    let CmdInput {
        original_text,
        matched_prefix,
        switched_layout,
        outgoing,
        sender_id,
        chat,
        peer,
        message_id,
        reply_to,
        topic_id,
    } = input;
    let owner_id = account.id;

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

    // `| grep <text>` filters command output when the Grep setting is enabled.
    let grep = if account.grep_enabled() {
        extract_grep_pattern(&mut args)
    } else {
        None
    };

    let Some(command) = account.registry.find(&lookup_name) else {
        // Not a built-in command: try Python modules.
        return run_heroku_command(
            account,
            peer,
            reply_to,
            message_id,
            topic_id,
            &lookup_name,
            &args,
            sender_id,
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

    let ctx = CommandContext {
        account: Arc::clone(account),
        registry: Arc::clone(&account.registry),
        command: command.def.name,
        invoked_as: invoked,
        args,
        raw_text: original_text,
        peer,
        chat_id: chat,
        message_id,
        reply_to,
        sender_id,
        is_private: chat > 0,
        outgoing,
        topic_id,
        lang: account.lang(),
        grep,
    };

    match command.module.on_command(&ctx).await {
        Ok(()) => Ok(()),
        Err(err) => {
            error!("command `{}` failed: {err:#}", command.def.name);
            send_command_error(account, peer, reply_to, message_id, topic_id, &err.to_string()).await;
            Ok(())
        }
    }
}

/// Extracts a trailing `| grep <pattern>` from command arguments and returns the pattern.
fn extract_grep_pattern(args: &mut String) -> Option<String> {
    let pipe = args.rfind('|')?;
    let after = args[pipe + 1..].trim_start();
    let lower = after.to_lowercase();
    if !lower.starts_with("grep") {
        return None;
    }
    let rest = after[4..].trim();
    if rest.is_empty() || !after[4..].starts_with(char::is_whitespace) {
        return None;
    }
    let pattern = rest.to_string();
    *args = args[..pipe].trim_end().to_string();
    Some(pattern)
}

/// Sends a command error, respecting the InlineLogs setting (details vs short notice).
async fn send_command_error(
    account: &AccountRuntime,
    peer: PeerRef,
    reply_to: Option<i32>,
    message_id: i32,
    topic_id: Option<i32>,
    error_text: &str,
) {
    let lang = account.lang();
    let detailed = account.inline_logs_enabled();
    let template = t(
        lang,
        if detailed {
            "hk.$inline.invoke_failed_logs"
        } else {
            "hk.$inline.invoke_failed"
        },
    );
    let html = if detailed {
        template.replacen("{}", &escape_html(error_text), 1)
    } else {
        template
    };
    let html = account.sanitize_html(html);
    let fallback = account.sanitize_text(html_to_plain(&html));
    let target = topic_id.or_else(|| {
        reply_to.or(if message_id > 0 { Some(message_id) } else { None })
    });
    if account
        .tg
        .send_html(peer, html, target, false)
        .await
        .is_err()
    {
        let _ = account.tg.send_text(peer, fallback, target, false).await;
    }
}

/// Dispatches an unknown command to Heroku (Python) modules.
#[allow(clippy::too_many_arguments)]
async fn run_heroku_command(
    account: &Arc<AccountRuntime>,
    peer: PeerRef,
    reply_to: Option<i32>,
    message_id: i32,
    topic_id: Option<i32>,
    invoked: &str,
    args: &str,
    sender_id: i64,
    chat: i64,
    original_text: &str,
) -> anyhow::Result<()> {
    let Some((module, _command)) = crate::heroku_mods::find_command(account, invoked) else {
        tracing::debug!("unknown command: {invoked:?}");
        return Ok(());
    };
    let owner_id = account.id;
    let outgoing = sender_id == owner_id;
    // Heroku modules are owner-only by default (same default security mask as the reference).
    if sender_id != owner_id && !account.owners_list().contains(&sender_id) {
        tracing::debug!("Python command {invoked} denied for sender {sender_id}");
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
        tracing::debug!("Python command {invoked} denied by tsec");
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
            tracing::debug!("Python command {invoked} ignored: NoNick is off and the account is not mentioned");
            return Ok(());
        }
    }
    let prefix = account.prefix_for(sender_id);
    let event = crate::heroku_mods::HerokuEvent {
        peer,
        invoked: invoked.to_string(),
        args_raw: args.to_string(),
        chat_id: chat,
        message_id,
        sender_id,
        is_private: chat > 0,
        reply_to,
        topic_id,
        prefix,
        api: None,
        inline_message_id: None,
        cb_id: None,
    };
    let task_account = std::sync::Arc::clone(account);
    tokio::spawn(async move {
        if let Err(err) = crate::heroku_mods::execute(&task_account, &module, &event).await {
            warn!("Python module {} failed: {err:#}", module.name);
            send_command_error(
                &task_account,
                peer,
                reply_to,
                message_id,
                topic_id,
                &err.to_string(),
            )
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

#[cfg(test)]
mod tests {
    use super::parse_draft_command;

    #[test]
    fn parses_draft_commands_with_double_prefix() {
        let prefixes = vec![".".to_string()];
        assert_eq!(parse_draft_command(".ping ..", &prefixes).as_deref(), Some(".ping"));
        assert_eq!(parse_draft_command(".ping..", &prefixes).as_deref(), Some(".ping"));
        assert_eq!(parse_draft_command(".echo hi ..", &prefixes).as_deref(), Some(".echo hi"));
        assert_eq!(parse_draft_command("ping ..", &prefixes), None);
        assert_eq!(parse_draft_command(".ping", &prefixes), None);
        assert_eq!(parse_draft_command("..", &prefixes), None);
    }

    #[test]
    fn parses_draft_commands_with_custom_prefix() {
        let prefixes = vec!["&".to_string(), "!".to_string()];
        assert_eq!(parse_draft_command("&ping &&", &prefixes).as_deref(), Some("&ping"));
        assert_eq!(parse_draft_command("!help !!", &prefixes).as_deref(), Some("!help"));
        assert_eq!(parse_draft_command("&ping !!", &prefixes).as_deref(), Some("&ping"));
    }
}
