//! Telegram MTProto layer for SheoUB built on `grammers` (layer 237, rich messages included).

use std::path::Path;
use std::sync::Arc;

use grammers_client::client::UpdateStream;
use grammers_client::message::{InputMessage, InputRichMessage, Message as ChatMessage};
use grammers_client::sender::UpdatesConfiguration;
use grammers_client::update::Update;
use grammers_client::{Client, SenderPool, SignInError};
use grammers_session::storages::SqliteSession;
pub use grammers_session::types::{PeerId, PeerRef};
use grammers_session::updates::UpdatesLike;
use grammers_tl_types as tl;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

pub use grammers_client::client::PasswordToken;
pub use grammers_client::client::LoginToken;

/// Minimal information about the logged-in Telegram user.
#[derive(Clone, Debug)]
pub struct TlUser {
    pub id: i64,
    pub username: Option<String>,
    pub first_name: String,
    pub last_name: Option<String>,
    pub phone: Option<String>,
}

impl TlUser {
    pub fn from_grammers(user: &grammers_client::peer::User) -> Self {
        Self {
            id: user.id().bare_id().unwrap_or_default(),
            username: user.username().map(str::to_string),
            first_name: user.first_name().unwrap_or_default().to_string(),
            last_name: user.last_name().map(str::to_string),
            phone: user.phone().map(str::to_string),
        }
    }

    pub fn full_name(&self) -> String {
        match &self.last_name {
            Some(last) if !last.is_empty() => format!("{} {}", self.first_name, last),
            _ => self.first_name.clone(),
        }
    }

    pub fn mention(&self) -> String {
        match &self.username {
            Some(username) => format!("@{username}"),
            None => self.full_name(),
        }
    }
}

/// Live connection to Telegram for a single account.
pub struct AccountClient {
    pub client: Client,
    pub session: Arc<SqliteSession>,
    handle: grammers_client::sender::SenderPoolFatHandle,
}

impl AccountClient {
    /// Opens a SQLite session file and starts the sender pool.
    /// Returns the client together with the receiver of raw updates.
    pub async fn open(
        session_path: &Path,
        api_id: i32,
    ) -> anyhow::Result<(Self, mpsc::Receiver<UpdatesLike>)> {
        let session = Arc::new(SqliteSession::open(session_path).await?);
        let SenderPool { runner, handle, updates } = SenderPool::new(Arc::clone(&session), api_id);
        let client = Client::new(handle.clone());
        tokio::spawn(async move {
            runner.run().await;
            warn!("sender pool stopped");
        });
        Ok((
            Self {
                client,
                session,
                handle,
            },
            updates,
        ))
    }

    pub async fn is_authorized(&self) -> anyhow::Result<bool> {
        Ok(self.client.is_authorized().await?)
    }

    /// Requests a login code for the phone number.
    pub async fn request_code(&self, phone: &str, api_hash: &str) -> anyhow::Result<LoginToken> {
        Ok(self.client.request_login_code(phone, api_hash).await?)
    }

    /// Submits the login code. May require a 2FA password next.
    pub async fn submit_code(
        &self,
        token: &LoginToken,
        code: &str,
    ) -> Result<SubmitCodeOutcome, SignInError> {
        match self.client.sign_in(token, code).await {
            Ok(user) => Ok(SubmitCodeOutcome::SignedIn(TlUser::from_grammers(&user))),
            Err(SignInError::PasswordRequired(password_token)) => {
                Ok(SubmitCodeOutcome::PasswordRequired(password_token))
            }
            Err(err) => Err(err),
        }
    }

    /// Completes login with the 2FA password.
    pub async fn submit_password(
        &self,
        token: PasswordToken,
        password: &str,
    ) -> Result<TlUser, SignInError> {
        let user = self.client.check_password(token, password).await?;
        Ok(TlUser::from_grammers(&user))
    }

    /// Returns the currently authorized user.
    pub async fn me(&self) -> anyhow::Result<TlUser> {
        let user = self.client.get_me().await?;
        Ok(TlUser::from_grammers(&user))
    }

    /// Starts the processed update stream.
    pub async fn stream_updates(
        &self,
        receiver: mpsc::Receiver<UpdatesLike>,
    ) -> anyhow::Result<UpdateStream> {
        let stream = self
            .client
            .stream_updates(receiver, UpdatesConfiguration { catch_up: true })
            .await
            .map_err(|err| anyhow::anyhow!("stream_updates failed: {err}"))?;
        Ok(stream)
    }

    /// Gracefully closes the connection pool.
    pub fn quit(&self) {
        self.handle.quit();
    }

    /// Sends a rich message with a plain-text fallback (the fallback is what old clients show).
    pub async fn send_rich(
        &self,
        peer: PeerRef,
        html: String,
        fallback: String,
        reply_to: Option<i32>,
        silent: bool,
    ) -> anyhow::Result<ChatMessage> {
        let mut message = InputMessage::new()
            .rich_message(InputRichMessage::html(html))
            .reply_to(reply_to)
            .silent(silent);
        if !fallback.is_empty() {
            message = message.text(fallback);
        }
        let sent = self.client.send_message(peer, message).await?;
        Ok(sent)
    }

    /// Sends a plain-text message.
    pub async fn send_text(
        &self,
        peer: PeerRef,
        text: String,
        reply_to: Option<i32>,
        silent: bool,
    ) -> anyhow::Result<ChatMessage> {
        let message = InputMessage::new().text(text).reply_to(reply_to).silent(silent);
        let sent = self.client.send_message(peer, message).await?;
        Ok(sent)
    }

    /// Edits a message into a rich one (raw TL call because the high-level helper lacks rich support).
    pub async fn edit_rich(
        &self,
        peer: PeerRef,
        message_id: i32,
        html: String,
        fallback: Option<String>,
    ) -> anyhow::Result<()> {
        let request = tl::functions::messages::EditMessage {
            no_webpage: true,
            invert_media: false,
            peer: peer.into(),
            id: message_id,
            message: fallback.filter(|text| !text.is_empty()),
            media: None,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
            rich_message: Some(InputRichMessage::html(html).raw),
        };
        self.client.invoke(&request).await?;
        Ok(())
    }

    /// Edits a message with plain text.
    pub async fn edit_text(
        &self,
        peer: PeerRef,
        message_id: i32,
        text: String,
    ) -> anyhow::Result<()> {
        let message = InputMessage::new().text(text);
        self.client.edit_message(peer, message_id, message).await?;
        Ok(())
    }

    /// Deletes a message.
    pub async fn delete_message(&self, peer: PeerRef, message_id: i32) -> anyhow::Result<()> {
        self.client.delete_messages(peer, &[message_id]).await?;
        Ok(())
    }

    /// Resolves `@username` (with or without the leading `@`) into a peer reference.
    pub async fn resolve_username(&self, username: &str) -> anyhow::Result<Option<PeerRef>> {
        let username = username.trim_start_matches('@');
        let Some(peer) = self.client.resolve_username(username).await? else {
            return Ok(None);
        };
        let peer_ref = peer
            .to_ref()
            .await
            .map_err(|err| anyhow::anyhow!("failed to build peer reference: {err}"))?;
        Ok(peer_ref)
    }
}

/// Result of submitting a login code.
pub enum SubmitCodeOutcome {
    SignedIn(TlUser),
    PasswordRequired(PasswordToken),
}

/// Extracts the numeric user id of the message author.
pub fn sender_user_id(message: &ChatMessage) -> Option<i64> {
    message.sender_id().and_then(|id| message_user_id(&id))
}

/// Numeric id for user peers, `None` for chats/channels.
pub fn message_user_id(peer_id: &PeerId) -> Option<i64> {
    match peer_id.bare_id() {
        Some(id) if id > 0 => Some(id),
        _ => None,
    }
}

/// Chat id in Bot API style (users positive, groups negative, supergroups `-100…`).
pub fn chat_id(peer_id: &PeerId) -> Option<i64> {
    match peer_id.bare_id() {
        Some(id) => Some(id),
        None => None,
    }
}

/// Whether the update is a message sent by the logged-in account itself.
pub fn is_outgoing(message: &ChatMessage) -> bool {
    message.outgoing()
}

/// Helper: turns any grammers update into a short debug line.
pub fn describe_update(update: &Update) -> String {
    match update {
        Update::NewMessage(message) => {
            format!(
                "new message id={} chat={:?} sender={:?}",
                message.id(),
                chat_id(&message.peer_id()),
                message.sender_id().and_then(|id| id.bare_id())
            )
        }
        Update::MessageEdited(message) => format!("edited message id={}", message.id()),
        Update::MessageDeleted(_) => "message deleted".to_string(),
        Update::CallbackQuery(_) => "callback query".to_string(),
        Update::InlineQuery(_) => "inline query".to_string(),
        Update::InlineSend(_) => "inline send".to_string(),
        Update::GuestChatQuery(_) => "guest chat query".to_string(),
        Update::Raw(_) => "raw update".to_string(),
        _ => "update".to_string(),
    }
}

/// Resolves a peer ref for the message's chat.
pub async fn message_peer_ref(message: &ChatMessage) -> anyhow::Result<Option<PeerRef>> {
    let peer = message
        .peer_ref()
        .await
        .map_err(|err| anyhow::anyhow!("peer_ref failed: {err}"))?;
    debug!("peer_ref resolved: {}", peer.is_some());
    Ok(peer)
}

/// Extracts the id of the message being replied to, if any.
pub fn reply_to_message_id(message: &ChatMessage) -> Option<i32> {
    match message.reply_header()? {
        tl::enums::MessageReplyHeader::Header(header) => header.reply_to_msg_id,
        tl::enums::MessageReplyHeader::MessageReplyStoryHeader(_) => None,
    }
}

/// Reads the plain text of an incoming message (rich messages contribute their text blocks too).
pub fn message_text(message: &ChatMessage) -> String {
    let text = message.text();
    if !text.is_empty() {
        return text.to_string();
    }
    if let Some(rich) = message.rich_message() {
        return rich_to_plain(rich);
    }
    String::new()
}

fn rich_to_plain(rich: &tl::enums::RichMessage) -> String {
    match rich {
        tl::enums::RichMessage::Message(message) => {
            let mut parts = Vec::new();
            for block in &message.blocks {
                collect_block_text(block, &mut parts);
            }
            parts.join("\n")
        }
    }
}

fn collect_block_text(block: &tl::enums::PageBlock, out: &mut Vec<String>) {
    let text = match block {
        tl::enums::PageBlock::Paragraph(b) => text_of(&b.text),
        tl::enums::PageBlock::Title(b) => text_of(&b.text),
        tl::enums::PageBlock::Subtitle(b) => text_of(&b.text),
        tl::enums::PageBlock::Heading1(b) => text_of(&b.text),
        tl::enums::PageBlock::Heading2(b) => text_of(&b.text),
        tl::enums::PageBlock::Heading3(b) => text_of(&b.text),
        tl::enums::PageBlock::Preformatted(b) => text_of(&b.text),
        tl::enums::PageBlock::Footer(b) => text_of(&b.text),
        tl::enums::PageBlock::Kicker(b) => text_of(&b.text),
        _ => String::new(),
    };
    if !text.is_empty() {
        out.push(text);
    }
}

fn text_of(text: &tl::enums::RichText) -> String {
    match text {
        tl::enums::RichText::TextEmpty => String::new(),
        tl::enums::RichText::TextPlain(t) => t.text.clone(),
        tl::enums::RichText::TextBold(t) => text_of(&t.text),
        tl::enums::RichText::TextItalic(t) => text_of(&t.text),
        tl::enums::RichText::TextUnderline(t) => text_of(&t.text),
        tl::enums::RichText::TextStrike(t) => text_of(&t.text),
        tl::enums::RichText::TextFixed(t) => text_of(&t.text),
        tl::enums::RichText::TextUrl(t) => text_of(&t.text),
        tl::enums::RichText::TextConcat(t) => t.texts.iter().map(text_of).collect::<Vec<_>>().join(""),
        tl::enums::RichText::TextSpoiler(t) => text_of(&t.text),
        tl::enums::RichText::TextMarked(t) => text_of(&t.text),
        _ => String::new(),
    }
}

/// Convenience wrapper used across the app: log and unwrap errors from updates.
pub fn log_update_error(err: &dyn std::fmt::Display) {
    warn!("update error: {err}");
}

pub fn log_login_ok(user: &TlUser) {
    info!(
        "authorized as {} ({}{})",
        user.full_name(),
        user.username.as_deref().map(|u| format!("@{u}, ")).unwrap_or_default(),
        user.id
    );
}
