//! Telegram MTProto layer for hetor built on `grammers` (layer 237, rich messages included).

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

pub mod html;
pub use html::{parse_html, ParsedHtml};

/// Minimal information about an arbitrary Telegram user (command target, reply sender, owner…).
#[derive(Clone, Debug)]
pub struct UserInfo {
    pub id: i64,
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
    pub is_bot: bool,
}

impl UserInfo {
    pub fn from_id(id: i64) -> Self {
        Self {
            id,
            first_name: id.to_string(),
            last_name: None,
            username: None,
            is_bot: false,
        }
    }

    pub fn display_name(&self) -> String {
        match &self.last_name {
            Some(last) if !last.trim().is_empty() => {
                format!("{} {}", self.first_name.trim(), last.trim()).trim().to_string()
            }
            _ => {
                let first = self.first_name.trim();
                if !first.is_empty() {
                    first.to_string()
                } else if let Some(username) = self.username.as_deref().filter(|u| !u.is_empty()) {
                    format!("@{username}")
                } else {
                    self.id.to_string()
                }
            }
        }
    }
}

/// Extracts user information from a grammers peer (returns `None` for chats/channels).
pub fn user_info_from_peer(peer: &grammers_client::peer::Peer) -> Option<UserInfo> {
    let grammers_client::peer::Peer::User(user) = peer else {
        return None;
    };
    Some(UserInfo {
        id: user.id().bare_id()?,
        first_name: user.first_name().unwrap_or_default().to_string(),
        last_name: user.last_name().map(str::to_string),
        username: user.username().map(str::to_string),
        is_bot: user.is_bot(),
    })
}

/// Returns the sender of a message when it is a user (not a chat/channel).
pub fn message_sender_info(message: &ChatMessage) -> Option<UserInfo> {
    message.sender().and_then(user_info_from_peer)
}

/// Minimal information about the logged-in Telegram user.
#[derive(Clone, Debug)]
pub struct TlUser {
    pub id: i64,
    pub username: Option<String>,
    pub first_name: String,
    pub last_name: Option<String>,
    pub phone: Option<String>,
    pub premium: bool,
}

impl TlUser {
    pub fn from_grammers(user: &grammers_client::peer::User) -> Self {
        let premium = match &user.raw {
            tl::enums::User::User(raw) => raw.premium,
            tl::enums::User::Empty(_) => false,
        };
        Self {
            id: user.id().bare_id().unwrap_or_default(),
            username: user.username().map(str::to_string),
            first_name: user.first_name().unwrap_or_default().to_string(),
            last_name: user.last_name().map(str::to_string),
            phone: user.phone().map(str::to_string),
            premium,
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
    ///
    /// `proxy_url` is an optional SOCKS5 proxy (`socks5://host:port`).
    pub async fn open(
        session_path: &Path,
        api_id: i32,
        proxy_url: Option<&str>,
    ) -> anyhow::Result<(Self, mpsc::Receiver<UpdatesLike>)> {
        let session = Arc::new(SqliteSession::open(session_path).await?);
        let mut params = grammers_client::sender::ConnectionParams::default();
        if let Some(url) = proxy_url.map(str::trim).filter(|url| !url.is_empty()) {
            params.proxy_url = Some(url.to_string());
        }
        let SenderPool { runner, handle, updates } =
            SenderPool::with_configuration(Arc::clone(&session), api_id, params);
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
        // Same behaviour as the reference userbot (Telethon without catch-up): updates sent
        // while offline are ignored, so answered commands are never replayed on reconnect.
        let stream = self
            .client
            .stream_updates(receiver, UpdatesConfiguration { catch_up: false })
            .await
            .map_err(|err| anyhow::anyhow!("stream_updates failed: {err}"))?;
        Ok(stream)
    }

    /// Gracefully closes the connection pool.
    pub fn quit(&self) {
        self.handle.quit();
    }

    /// Fetches a single message by id in `peer`.
    pub async fn get_message(
        &self,
        peer: PeerRef,
        message_id: i32,
    ) -> anyhow::Result<Option<ChatMessage>> {
        let mut messages = self.client.get_messages_by_id(peer, &[message_id]).await?;
        Ok(messages.pop().flatten())
    }

    /// Downloads the media of a message into memory, returning `(file_name, bytes)`.
    pub async fn download_media_bytes(
        &self,
        message: &ChatMessage,
    ) -> anyhow::Result<Option<(String, Vec<u8>)>> {
        use grammers_client::media::Media;
        if let Some(tl::enums::RichMessage::Message(rich)) = message.rich_message() {
            if let Some(doc) = rich.documents.first() {
                let name = doc_name(doc).unwrap_or_else(|| "file.bin".to_string());
                let dir = std::env::temp_dir().join("gigatool").join("hetor-downloads");
                std::fs::create_dir_all(&dir)?;
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let path = dir.join(format!("{}-{nanos}.bin", std::process::id()));
                let grammers_doc = grammers_client::media::Document {
                    raw: tl::types::MessageMediaDocument {
                        nopremium: false,
                        spoiler: false,
                        video: false,
                        round: false,
                        voice: false,
                        document: Some(doc.clone()),
                        alt_documents: None,
                        video_cover: None,
                        video_timestamp: None,
                        ttl_seconds: None,
                    },
                };
                self.client
                    .download_media(&grammers_doc, &path)
                    .await
                    .map_err(|err| anyhow::anyhow!("download failed: {err}"))?;
                let bytes = std::fs::read(&path)?;
                let _ = std::fs::remove_file(&path);
                return Ok(Some((name, bytes)));
            }
        }
        let Some(media) = message.media() else {
            return Ok(None);
        };
        let name = match &media {
            Media::Document(document) => document
                .name()
                .filter(|value| !value.is_empty())
                .unwrap_or("file.bin")
                .to_string(),
            Media::Photo(_) => "photo.jpg".to_string(),
            _ => "file.bin".to_string(),
        };
        let dir = std::env::temp_dir().join("gigatool").join("hetor-downloads");
        std::fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("{}-{nanos}.bin", std::process::id()));
        let downloaded = message
            .download_media(&path)
            .await
            .map_err(|err| anyhow::anyhow!("download failed: {err}"))?;
        if !downloaded {
            let _ = std::fs::remove_file(&path);
            return Ok(None);
        }
        let bytes = std::fs::read(&path)?;
        let _ = std::fs::remove_file(&path);
        Ok(Some((name, bytes)))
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

    /// Sends a rich HTML message with an attached inline photo (`tg://photo?id=banner`).
    pub async fn send_rich_photo(
        &self,
        peer: PeerRef,
        html: String,
        fallback: String,
        reply_to: Option<i32>,
        photo_bytes: &[u8],
    ) -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join("gigatool").join("hetor-rich");
        std::fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("rich-photo-{}-{nanos}.jpg", std::process::id()));
        std::fs::write(&path, photo_bytes)?;
        let uploaded = self.client.upload_file(&path).await;
        let _ = std::fs::remove_file(&path);
        let uploaded = uploaded.map_err(|err| anyhow::anyhow!("upload failed: {err}"))?;
        let media = tl::enums::InputMedia::UploadedPhoto(tl::types::InputMediaUploadedPhoto {
            spoiler: false,
            live_photo: false,
            file: uploaded.raw,
            stickers: None,
            ttl_seconds: None,
            video: None,
        });
        let uploaded_media = self
            .client
            .invoke(&tl::functions::messages::UploadMedia {
                business_connection_id: None,
                peer: peer.into(),
                media,
            })
            .await
            .map_err(|err| anyhow::anyhow!("uploadMedia failed: {err}"))?;
        let input_photo = match uploaded_media {
            tl::enums::MessageMedia::Photo(media) => match media.photo {
                Some(tl::enums::Photo::Photo(photo)) => tl::types::InputPhoto {
                    id: photo.id,
                    access_hash: photo.access_hash,
                    file_reference: photo.file_reference,
                },
                _ => anyhow::bail!("uploadMedia returned no photo"),
            },
            _ => anyhow::bail!("uploadMedia returned unexpected media"),
        };
        let rich = tl::types::InputRichMessageHtml {
            rtl: false,
            noautolink: false,
            html,
            files: Some(vec![tl::enums::InputRichFile::Photo(
                tl::types::InputRichFilePhoto {
                    id: "banner".to_string(),
                    photo: tl::enums::InputPhoto::Photo(input_photo),
                },
            )]),
        };
        let reply = reply_to.map(|id| {
            tl::enums::InputReplyTo::Message(tl::types::InputReplyToMessage {
                reply_to_msg_id: id,
                top_msg_id: None,
                reply_to_peer_id: None,
                quote_text: None,
                quote_entities: None,
                quote_offset: None,
                monoforum_peer_id: None,
                todo_item_id: None,
                poll_option: None,
                quote_rich: None,
            })
        });
        let random_id = ((nanos as u64) ^ ((std::process::id() as u64) << 32)) as i64;
        let request = tl::functions::messages::SendMessage {
            no_webpage: false,
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: peer.into(),
            reply_to: reply,
            message: fallback,
            random_id,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: Some(tl::enums::InputRichMessage::Html(rich)),
        };
        self.client
            .invoke(&request)
            .await
            .map_err(|err| anyhow::anyhow!("sendMessage rich photo failed: {err}"))?;
        Ok(())
    }

    /// Sends a photo with an HTML-formatted caption (used when rich messages with media are not
    /// available for user accounts).
    pub async fn send_photo_html(
        &self,
        peer: PeerRef,
        photo_bytes: &[u8],
        html: String,
        reply_to: Option<i32>,
    ) -> anyhow::Result<ChatMessage> {
        let dir = std::env::temp_dir().join("gigatool").join("hetor-photo");
        std::fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("photo-{}-{nanos}.jpg", std::process::id()));
        std::fs::write(&path, photo_bytes)?;
        let uploaded = self.client.upload_file(&path).await;
        let _ = std::fs::remove_file(&path);
        let uploaded = uploaded.map_err(|err| anyhow::anyhow!("upload failed: {err}"))?;
        let caption_html = strip_media_tags(&html);
        let parsed = parse_html(&caption_html);
        let mut text = parsed.text;
        let mut entities = parsed.entities;
        if text.chars().count() > 1024 {
            text = text.chars().take(1024).collect();
            entities.clear();
        }
        let mut message = InputMessage::new().photo(uploaded).reply_to(reply_to);
        if !text.is_empty() {
            message = message.text(text).fmt_entities(entities);
        }
        let sent = self.client.send_message(peer, message).await?;
        Ok(sent)
    }

    /// Edits an existing outgoing message into a photo with an HTML-formatted caption.
    pub async fn edit_photo_html(
        &self,
        peer: PeerRef,
        message_id: i32,
        photo_bytes: &[u8],
        html: String,
    ) -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join("gigatool").join("hetor-photo");
        std::fs::create_dir_all(&dir)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("edit-photo-{}-{nanos}.jpg", std::process::id()));
        std::fs::write(&path, photo_bytes)?;
        let uploaded = self.client.upload_file(&path).await;
        let _ = std::fs::remove_file(&path);
        let uploaded = uploaded.map_err(|err| anyhow::anyhow!("upload failed: {err}"))?;
        let caption_html = strip_media_tags(&html);
        let parsed = parse_html(&caption_html);
        let mut text = parsed.text;
        let mut entities = parsed.entities;
        if text.chars().count() > 1024 {
            text = text.chars().take(1024).collect();
            entities.clear();
        }
        let mut message = InputMessage::new().photo(uploaded);
        if !text.is_empty() {
            message = message.text(text).fmt_entities(entities);
        }
        self.client
            .edit_message(peer, message_id, message)
            .await
            .map_err(|err| anyhow::anyhow!("edit photo failed: {err}"))?;
        Ok(())
    }

    /// Builds a channel peer reference from its id and cached access hash.
    pub fn channel_ref(channel_id: i64, access_hash: i64) -> Option<PeerRef> {
        let id = PeerId::channel(channel_id)?;
        Some(PeerRef {
            id,
            auth: grammers_session::types::PeerAuth::from_hash(access_hash),
        })
    }

    /// Creates a private forum-enabled channel owned by the account.
    pub async fn create_forum_channel(
        &self,
        title: &str,
        about: &str,
    ) -> anyhow::Result<(i64, i64)> {
        let updates = self
            .client
            .invoke(&tl::functions::channels::CreateChannel {
                broadcast: false,
                megagroup: true,
                for_import: false,
                forum: true,
                title: title.to_string(),
                about: about.to_string(),
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await
            .map_err(|err| anyhow::anyhow!("createChannel failed: {err}"))?;
        let tl::enums::Updates::Updates(updates) = updates else {
            anyhow::bail!("createChannel returned no channel");
        };
        let mut created: Option<(i64, i64)> = None;
        for chat in updates.chats {
            if let tl::enums::Chat::Channel(channel) = chat {
                if channel.title == title {
                    created = Some((channel.id, channel.access_hash.unwrap_or(0)));
                    break;
                }
            }
        }
        if let Some((id, hash)) = created {
            let _ = self
                .client
                .invoke(&tl::functions::channels::ToggleForum {
                    channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                        channel_id: id,
                        access_hash: hash,
                    }),
                    enabled: true,
                    tabs: true,
                    sidebar: false,
                })
                .await;
            return Ok((id, hash));
        }
        anyhow::bail!("createChannel: created channel not found in response")
    }

    /// Adds the inline bot to a private forum channel so it can post logs/backups there.
    pub async fn invite_bot_to_channel(
        &self,
        channel_id: i64,
        access_hash: i64,
        username: &str,
    ) -> anyhow::Result<()> {
        let resolved = self
            .client
            .invoke(&tl::functions::contacts::ResolveUsername {
                username: username.to_string(),
                referer: None,
            })
            .await
            .map_err(|err| anyhow::anyhow!("resolve bot @{username} failed: {err}"))?;
        let tl::enums::contacts::ResolvedPeer::Peer(resolved) = resolved;
        let mut input_user = None;
        for user in resolved.users {
            if let tl::enums::User::User(user) = user {
                if let Some(hash) = user.access_hash {
                    input_user = Some(tl::enums::InputUser::User(tl::types::InputUser {
                        user_id: user.id,
                        access_hash: hash,
                    }));
                    break;
                }
            }
        }
        let Some(input_user) = input_user else {
            anyhow::bail!("bot @{username} not found");
        };
        let channel = tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id,
            access_hash,
        });
        if let Err(err) = self
            .client
            .invoke(&tl::functions::channels::InviteToChannel {
                channel,
                users: vec![input_user],
            })
            .await
        {
            let text = err.to_string();
            if !text.contains("USER_ALREADY_PARTICIPANT") {
                anyhow::bail!("invite bot @{username} failed: {err}");
            }
        }
        Ok(())
    }

    /// Finds or creates a forum topic in the channel, returning its topic id.
    pub async fn ensure_forum_topic(
        &self,
        peer: PeerRef,
        title: &str,
        description: Option<&str>,
        icon_emoji_id: Option<i64>,
    ) -> anyhow::Result<i32> {
        let topics = self
            .client
            .invoke(&tl::functions::messages::GetForumTopics {
                peer: peer.into(),
                q: Some(title.to_string()),
                icon_emoji_id: None,
                closed: None,
                offset_date: 0,
                offset_id: 0,
                offset_topic: 0,
                limit: 100,
            })
            .await
            .map_err(|err| anyhow::anyhow!("getForumTopics failed: {err}"))?;
        if let tl::enums::messages::ForumTopics::Topics(topics) = topics {
            for topic in topics.topics {
                if let tl::enums::ForumTopic::Topic(topic) = topic {
                    if topic.title == title {
                        return Ok(topic.id);
                    }
                }
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let random_id = ((nanos as u64) ^ ((std::process::id() as u64) << 32) ^ 0x5deece66d) as i64;
        let updates = self
            .client
            .invoke(&tl::functions::messages::CreateForumTopic {
                title_missing: false,
                peer: peer.into(),
                title: title.to_string(),
                icon_color: None,
                icon_emoji_id,
                random_id,
                send_as: None,
            })
            .await
            .map_err(|err| anyhow::anyhow!("createForumTopic failed: {err}"))?;
        let mut topic_id = None;
        if let tl::enums::Updates::Updates(updates) = updates {
            for update in updates.updates {
                match update {
                    tl::enums::Update::MessageId(update) => topic_id = Some(update.id),
                    tl::enums::Update::NewChannelMessage(update) => {
                        topic_id = Some(update.message.id())
                    }
                    _ => {}
                }
            }
        }
        let Some(topic_id) = topic_id else {
            anyhow::bail!("createForumTopic: topic id not found in response");
        };
        if let Some(description) = description.filter(|text| !text.is_empty()) {
            let _ = self
                .send_text(peer, description.to_string(), Some(topic_id), true)
                .await;
        }
        Ok(topic_id)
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

    /// Sends a message with Telegram HTML formatting converted into text + entities.
    pub async fn send_html(
        &self,
        peer: PeerRef,
        html: String,
        reply_to: Option<i32>,
        silent: bool,
    ) -> anyhow::Result<ChatMessage> {
        let parsed = parse_html(&html);
        let message = InputMessage::new()
            .text(parsed.text)
            .fmt_entities(parsed.entities)
            .reply_to(reply_to)
            .silent(silent);
        let sent = self.client.send_message(peer, message).await?;
        Ok(sent)
    }

    /// Edits a message into HTML-formatted text (entities are recalculated).
    pub async fn edit_html(
        &self,
        peer: PeerRef,
        message_id: i32,
        html: String,
    ) -> anyhow::Result<()> {
        let parsed = parse_html(&html);
        let message = InputMessage::new()
            .text(parsed.text)
            .fmt_entities(parsed.entities);
        self.client.edit_message(peer, message_id, message).await?;
        Ok(())
    }

    /// Asks the inline bot for the result of `query` and sends it into `peer` as the user.
    ///
    /// The bot's rich article with its rich buttons then appears in `peer` itself (including
    /// Saved Messages), instead of in the private chat with the bot.
    pub async fn send_inline_result(
        &self,
        bot_username: &str,
        query: &str,
        peer: PeerRef,
        reply_to: Option<i32>,
        topic_id: Option<i32>,
    ) -> anyhow::Result<()> {
        let Some(bot) = self.resolve_username(bot_username).await? else {
            anyhow::bail!("inline bot @{bot_username} not found");
        };
        let bot_input: tl::enums::InputUser = bot.into();
        let peer_input: tl::enums::InputPeer = peer.into();
        let future = async {
            let results = self
                .client
                .invoke(&tl::functions::messages::GetInlineBotResults {
                    bot: bot_input,
                    peer: peer_input.clone(),
                    geo_point: None,
                    query: query.to_string(),
                    offset: String::new(),
                })
                .await
                .map_err(|err| anyhow::anyhow!("inline query failed: {err}"))?;
            let tl::enums::messages::BotResults::Results(results) = results;
            let Some(first) = results.results.first() else {
                anyhow::bail!("inline bot returned no results");
            };
            let result_id = match first {
                tl::enums::BotInlineResult::Result(item) => item.id.clone(),
                tl::enums::BotInlineResult::BotInlineMediaResult(item) => item.id.clone(),
            };
            let reply = if let Some(topic) = topic_id {
                Some(tl::enums::InputReplyTo::Message(tl::types::InputReplyToMessage {
                    reply_to_msg_id: reply_to.unwrap_or(topic),
                    top_msg_id: Some(topic),
                    reply_to_peer_id: None,
                    quote_text: None,
                    quote_entities: None,
                    quote_offset: None,
                    monoforum_peer_id: None,
                    todo_item_id: None,
                    poll_option: None,
                    quote_rich: None,
                }))
            } else {
                reply_to.map(|id| {
                    tl::enums::InputReplyTo::Message(tl::types::InputReplyToMessage {
                        reply_to_msg_id: id,
                        top_msg_id: None,
                        reply_to_peer_id: None,
                        quote_text: None,
                        quote_entities: None,
                        quote_offset: None,
                        monoforum_peer_id: None,
                        todo_item_id: None,
                        poll_option: None,
                        quote_rich: None,
                    })
                })
            };
            self.client
                .invoke(&tl::functions::messages::SendInlineBotResult {
                    silent: false,
                    background: false,
                    clear_draft: false,
                    hide_via: false,
                    peer: peer_input,
                    reply_to: reply,
                    random_id: rand::random::<i64>(),
                    query_id: results.query_id,
                    id: result_id,
                    schedule_date: None,
                    send_as: None,
                    quick_reply_shortcut: None,
                    allow_paid_stars: None,
                })
                .await
                .map_err(|err| anyhow::anyhow!("sendInlineBotResult failed: {err}"))?;
            Ok::<(), anyhow::Error>(())
        };
        match tokio::time::timeout(std::time::Duration::from_secs(15), future).await {
            Ok(result) => result,
            Err(_) => anyhow::bail!("inline query timed out"),
        }
    }

    /// Uploads a local file and sends it as a document with an optional HTML caption.
    pub async fn send_document(
        &self,
        peer: PeerRef,
        path: &Path,
        caption: Option<String>,
        reply_to: Option<i32>,
    ) -> anyhow::Result<ChatMessage> {
        let uploaded = self
            .client
            .upload_file(path)
            .await
            .map_err(|err| anyhow::anyhow!("upload failed: {err}"))?;
        let mut message = InputMessage::new().document(uploaded).reply_to(reply_to);
        if let Some(caption) = caption.filter(|text| !text.is_empty()) {
            message = message.text(caption);
        }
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

    /// Clicks a callback button embedded in a Rich Message (sends messages.getBotCallbackAnswer).
    pub async fn click_rich_button(
        &self,
        peer: PeerRef,
        message_id: i32,
        data: Vec<u8>,
    ) -> anyhow::Result<()> {
        let request = tl::functions::messages::GetBotCallbackAnswer {
            game: false,
            peer: peer.into(),
            msg_id: message_id,
            data: Some(data),
            password: None,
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

    /// Clears the current draft in `peer`.
    pub async fn clear_draft(&self, peer: PeerRef) -> anyhow::Result<()> {
        self.save_draft_text(peer, "").await
    }

    /// Saves a text draft in `peer` (used by draft-command mode and tests).
    pub async fn save_draft_text(&self, peer: PeerRef, text: &str) -> anyhow::Result<()> {
        let request = tl::functions::messages::SaveDraft {
            no_webpage: false,
            invert_media: false,
            reply_to: None,
            peer: peer.into(),
            message: text.to_string(),
            entities: None,
            media: None,
            effect: None,
            suggested_post: None,
            rich_message: None,
        };
        self.client.invoke(&request).await?;
        Ok(())
    }

    /// Clicks a bot callback button (raw callback data as sent by the button).
    pub async fn click_bot_callback(
        &self,
        peer: PeerRef,
        message_id: i32,
        data: &[u8],
    ) -> anyhow::Result<Option<String>> {
        let request = tl::functions::messages::GetBotCallbackAnswer {
            game: false,
            peer: peer.into(),
            msg_id: message_id,
            data: Some(data.to_vec()),
            password: None,
        };
        let answer: tl::enums::messages::BotCallbackAnswer = self.client.invoke(&request).await?;
        match answer {
            tl::enums::messages::BotCallbackAnswer::Answer(answer) => Ok(answer.message),
        }
    }

    /// Deletes a message.
    pub async fn delete_message(&self, peer: PeerRef, message_id: i32) -> anyhow::Result<()> {
        self.client.delete_messages(peer, &[message_id]).await?;
        Ok(())
    }

    /// Returns a peer reference for the logged-in account itself (Saved Messages).
    pub async fn self_peer(&self) -> anyhow::Result<PeerRef> {
        let user = self.client.get_me().await?;
        let peer = user
            .to_ref()
            .await
            .map_err(|err| anyhow::anyhow!("cannot build self peer ref: {err}"))?;
        peer.ok_or_else(|| anyhow::anyhow!("self peer reference is missing"))
    }

    /// Invokes a raw TL request with the already authorized client session.
    pub async fn invoke_tl<R: tl::RemoteCall>(
        &self,
        request: &R,
    ) -> Result<R::Return, grammers_client::InvocationError> {
        self.client.invoke(request).await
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

/// Parsed Telethon `StringSession`.
#[derive(Clone, Debug)]
pub struct StringSessionData {
    pub dc_id: i32,
    /// Server IPv4 address stored in the session (IPv4 sessions only).
    pub ipv4: Option<std::net::Ipv4Addr>,
    pub port: Option<u16>,
    pub auth_key: [u8; 256],
}

/// Decodes a Telethon `StringSession`.
///
/// Format (version `1` + base64url): `dc_id: u8`, `ip: 4 or 16 bytes`, `port: u16 BE`,
/// `auth_key: 256 bytes`. The same format is used by many Python userbots to store
/// an already authorized session.
pub fn decode_string_session(input: &str) -> anyhow::Result<StringSessionData> {
    use base64::Engine;
    let raw = input.trim();
    let body = raw
        .strip_prefix('1')
        .ok_or_else(|| anyhow::anyhow!("unsupported session string: expected leading `1`"))?;
    let cleaned = body.trim_end_matches('=');
    let data = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cleaned.as_bytes())
        .map_err(|err| anyhow::anyhow!("session string is not valid base64: {err}"))?;
    if data.len() < 7 {
        anyhow::bail!("session string is too short: {} bytes", data.len());
    }
    let dc_id = data[0] as i32;
    if !(1..=5).contains(&dc_id) {
        anyhow::bail!("unsupported datacenter id {dc_id}");
    }

    let (ipv4, port, key_slice) = match data.len() {
        // 1 (dc) + 4 (IPv4) + 2 (port) + 256 (auth key)
        263 => {
            let ip = std::net::Ipv4Addr::new(data[1], data[2], data[3], data[4]);
            let port = u16::from_be_bytes([data[5], data[6]]);
            (Some(ip), Some(port), &data[7..263])
        }
        // 1 (dc) + 16 (IPv6) + 2 (port) + 256 (auth key)
        275 => (None, u16::from_be_bytes([data[17], data[18]]).into(), &data[19..275]),
        other => anyhow::bail!("unexpected session string length: {other} bytes"),
    };

    let mut auth_key = [0u8; 256];
    auth_key.copy_from_slice(key_slice);
    Ok(StringSessionData {
        dc_id,
        ipv4,
        port: port.and_then(|p| if p == 0 { None } else { Some(p) }),
        auth_key,
    })
}

/// Imports a Telethon `StringSession` into a grammers SQLite session file.
///
/// Returns the datacenter id the account is bound to.
pub async fn import_string_session(session_string: &str, target_path: &Path) -> anyhow::Result<i32> {
    use grammers_session::Session as _;

    let parsed = decode_string_session(session_string)?;
    let dc_id = parsed.dc_id;
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let session = SqliteSession::open(target_path)
        .await
        .map_err(|err| anyhow::anyhow!("cannot open session file: {err}"))?;

    let defaults = grammers_session::SessionData::default();
    let mut option = defaults
        .dc_options
        .get(&dc_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("unknown datacenter {dc_id}"))?;
    if let Some(ipv4) = parsed.ipv4 {
        let port = parsed.port.unwrap_or(option.ipv4.port());
        option.ipv4 = std::net::SocketAddrV4::new(ipv4, port);
    }
    option.auth_key = Some(parsed.auth_key);

    session
        .set_home_dc_id(dc_id)
        .await
        .map_err(|err| anyhow::anyhow!("cannot set home dc: {err}"))?;
    session
        .set_dc_option(&option)
        .await
        .map_err(|err| anyhow::anyhow!("cannot store dc option: {err}"))?;
    Ok(dc_id)
}

/// Removes media blocks (`<figure>…</figure>` and standalone `<img …>`) from HTML.
pub fn strip_media_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let figure = rest.find("<figure");
        let img = rest.find("<img");
        let start = match (figure, img) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => {
                out.push_str(rest);
                break;
            }
        };
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if tail.starts_with("<figure") {
            if let Some(close) = tail.find("</figure>") {
                rest = &tail[close + "</figure>".len()..];
            } else if let Some(end) = tail.find('>') {
                rest = &tail[end + 1..];
            } else {
                rest = "";
            }
        } else if let Some(end) = tail.find('>') {
            rest = &tail[end + 1..];
        } else {
            rest = "";
        }
    }
    out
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


/// Extracts the file name from a TL document's attributes.
pub fn doc_name(doc: &tl::enums::Document) -> Option<String> {
    let tl::enums::Document::Document(doc) = doc else {
        return None;
    };
    for attr in &doc.attributes {
        if let tl::enums::DocumentAttribute::Filename(file) = attr {
            if !file.file_name.is_empty() {
                return Some(file.file_name.clone());
            }
        }
    }
    None
}

/// Extracts the id of the message being replied to, if any.
/// A forum topic root (non-reply message in a topic) is not treated as a reply.
pub fn reply_to_message_id(message: &ChatMessage) -> Option<i32> {
    match message.reply_header()? {
        tl::enums::MessageReplyHeader::Header(header) => {
            if header.forum_topic {
                match (header.reply_to_top_id, header.reply_to_msg_id) {
                    (Some(top), Some(reply)) if reply != top => Some(reply),
                    _ => None,
                }
            } else {
                header.reply_to_msg_id
            }
        }
        tl::enums::MessageReplyHeader::MessageReplyStoryHeader(_) => None,
    }
}

/// Returns the forum topic root id for a message posted inside a topic.
pub fn topic_id(message: &ChatMessage) -> Option<i32> {
    match message.reply_header()? {
        tl::enums::MessageReplyHeader::Header(header) if header.forum_topic => {
            header.reply_to_top_id.or(header.reply_to_msg_id)
        }
        _ => None,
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

/// Returns `(label, raw_callback_data)` pairs of buttons embedded in a rich message.
pub fn rich_callback_buttons(message: &ChatMessage) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    if let Some(tl::enums::RichMessage::Message(rich)) = message.rich_message() {
        for block in &rich.blocks {
            collect_rich_buttons(block, &mut out);
        }
    }
    out
}

fn collect_rich_buttons(block: &tl::enums::PageBlock, out: &mut Vec<(String, Vec<u8>)>) {
    match block {
        tl::enums::PageBlock::ButtonRow(row) => {
            for button in &row.buttons {
                let tl::enums::PageButton::Button(button) = button;
                if let tl::enums::InlineButtonType::Callback(callback) = &button.r#type {
                    out.push((text_of(&button.text), callback.data.clone()));
                }
            }
        }
        tl::enums::PageBlock::Details(details) => {
            for child in &details.blocks {
                collect_rich_buttons(child, out);
            }
        }
        tl::enums::PageBlock::BlockquoteBlocks(quote) => {
            for child in &quote.blocks {
                collect_rich_buttons(child, out);
            }
        }
        tl::enums::PageBlock::Paragraph(paragraph) => {
            collect_rich_text_buttons(&paragraph.text, out);
        }
        tl::enums::PageBlock::Table(table) => {
            for row in &table.rows {
                let tl::enums::PageTableRow::Row(row) = row;
                for cell in &row.cells {
                    let tl::enums::PageTableCell::Cell(cell) = cell;
                    if let Some(text) = &cell.text {
                        collect_rich_text_buttons(text, out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn collect_rich_text_buttons(text: &tl::enums::RichText, out: &mut Vec<(String, Vec<u8>)>) {
    match text {
        tl::enums::RichText::TextButton(button) => {
            if let tl::enums::InlineButtonType::Callback(callback) = &button.r#type {
                out.push((text_of(&button.text), callback.data.clone()));
            }
        }
        tl::enums::RichText::TextConcat(concat) => {
            for child in &concat.texts {
                collect_rich_text_buttons(child, out);
            }
        }
        _ => {}
    }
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
    let push = |out: &mut Vec<String>, text: String| {
        if !text.is_empty() {
            out.push(text);
        }
    };
    match block {
        tl::enums::PageBlock::Paragraph(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Title(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Subtitle(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Header(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Subheader(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading1(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading2(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading3(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading4(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading5(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Heading6(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Preformatted(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Footer(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Kicker(b) => push(out, text_of(&b.text)),
        tl::enums::PageBlock::Blockquote(b) => {
            push(out, text_of(&b.text));
            push(out, text_of(&b.caption));
        }
        tl::enums::PageBlock::Pullquote(b) => {
            push(out, text_of(&b.text));
            push(out, text_of(&b.caption));
        }
        tl::enums::PageBlock::BlockquoteBlocks(b) => {
            for child in &b.blocks {
                collect_block_text(child, out);
            }
            push(out, text_of(&b.caption));
        }
        tl::enums::PageBlock::Details(b) => {
            push(out, text_of(&b.title));
            for child in &b.blocks {
                collect_block_text(child, out);
            }
        }
        tl::enums::PageBlock::Table(b) => {
            push(out, text_of(&b.title));
            for row in &b.rows {
                let tl::enums::PageTableRow::Row(row) = row;
                let mut cells = Vec::new();
                for cell in &row.cells {
                    let tl::enums::PageTableCell::Cell(cell) = cell;
                    if let Some(text) = &cell.text {
                        let value = text_of(text);
                        if !value.is_empty() {
                            cells.push(value);
                        }
                    }
                }
                if !cells.is_empty() {
                    out.push(cells.join(" | "));
                }
            }
        }
        tl::enums::PageBlock::List(b) => {
            for item in &b.items {
                if let tl::enums::PageListItem::Text(item) = item {
                    push(out, text_of(&item.text));
                }
            }
        }
        _ => {}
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
        tl::enums::RichText::TextEmail(t) => text_of(&t.text),
        tl::enums::RichText::TextSubscript(t) => text_of(&t.text),
        tl::enums::RichText::TextSuperscript(t) => text_of(&t.text),
        tl::enums::RichText::TextPhone(t) => text_of(&t.text),
        tl::enums::RichText::TextAnchor(t) => text_of(&t.text),
        tl::enums::RichText::TextMention(t) => text_of(&t.text),
        tl::enums::RichText::TextHashtag(t) => text_of(&t.text),
        tl::enums::RichText::TextBotCommand(t) => text_of(&t.text),
        tl::enums::RichText::TextCashtag(t) => text_of(&t.text),
        tl::enums::RichText::TextAutoUrl(t) => text_of(&t.text),
        tl::enums::RichText::TextAutoEmail(t) => text_of(&t.text),
        tl::enums::RichText::TextAutoPhone(t) => text_of(&t.text),
        tl::enums::RichText::TextCustomEmoji(t) => t.alt.clone(),
        tl::enums::RichText::TextMath(t) => t.source.clone(),
        tl::enums::RichText::TextButton(t) => text_of(&t.text),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_string_session(dc_id: u8, ip: [u8; 4], port: u16, key: &[u8; 256]) -> String {
        use base64::Engine;
        let mut bytes = Vec::with_capacity(263);
        bytes.push(dc_id);
        bytes.extend_from_slice(&ip);
        bytes.extend_from_slice(&port.to_be_bytes());
        bytes.extend_from_slice(key);
        format!(
            "1{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
        )
    }

    #[test]
    fn decodes_telethon_string_session() {
        let key = [7u8; 256];
        let session = make_string_session(5, [91, 108, 56, 121], 443, &key);
        let parsed = decode_string_session(&session).unwrap();
        assert_eq!(parsed.dc_id, 5);
        assert_eq!(parsed.auth_key, key);
        assert_eq!(parsed.ipv4, Some(std::net::Ipv4Addr::new(91, 108, 56, 121)));
        assert_eq!(parsed.port, Some(443));
    }

    #[test]
    fn rejects_broken_string_sessions() {
        assert!(decode_string_session("2abcdef").is_err());
        assert!(decode_string_session("1short").is_err());
        let key = [1u8; 256];
        let bad_dc = make_string_session(9, [1, 2, 3, 4], 443, &key);
        assert!(decode_string_session(&bad_dc).is_err());
        assert!(decode_string_session(&make_string_session(5, [1, 2, 3, 4], 443, &key)[..30]).is_err());
    }

    #[tokio::test]
    async fn imports_string_session_into_sqlite_session() {
        use grammers_session::Session as _;

        let dir = std::env::temp_dir().join(format!(
            "hetor-session-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("imported.session");
        let key = [42u8; 256];
        let session = make_string_session(5, [91, 108, 56, 121], 443, &key);
        let dc_id = import_string_session(&session, &path).await.unwrap();
        assert_eq!(dc_id, 5);

        let opened = SqliteSession::open(&path).await.unwrap();
        assert_eq!(opened.home_dc_id().unwrap(), 5);
        let option = opened.dc_option(5).unwrap().unwrap();
        assert_eq!(option.auth_key, Some(key));
        assert_eq!(option.ipv4.port(), 443);
        drop(opened);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
