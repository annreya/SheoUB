use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sheo_core::util::{html_to_plain, truncate};
use sheo_core::{AppPaths, Config, Lang, Store, ThemeConfig, tf};
use sheo_tl::{AccountClient, PeerRef, TlUser};
use sheo_ui::Page;
use tracing::{debug, warn};

use crate::registry::{CommandContext, Registry};

/// Per-account metadata stored in `accounts/<id>/account.toml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountMeta {
    pub phone: Option<String>,
    pub username: Option<String>,
    pub first_name: Option<String>,
}

impl AccountMeta {
    pub fn load(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let raw = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        sheo_core::util::atomic_write(path, raw.as_bytes())
    }
}

/// Rich article prepared for a pending inline query (userbot asks its bot for this unit).
#[derive(Clone, Debug)]
pub struct PendingInline {
    pub title: String,
    pub description: String,
    pub html: String,
}

/// Live state of a single logged-in account.
pub struct AccountRuntime {
    pub id: i64,
    pub user: TlUser,
    pub tg: AccountClient,
    pub paths: AppPaths,
    pub config: Arc<RwLock<Config>>,
    pub store: Mutex<Store>,
    pub registry: Arc<Registry>,
    pub started_at: Instant,
    /// Wall-clock start time (Unix seconds): updates older than this are stale queue replays.
    pub started_unix: i64,
    pub botfather: Mutex<crate::botfather::BotFatherState>,
    /// Bot API client of the inline bot (used for interactive inline-keyboard UI).
    bot_api: RwLock<Option<Arc<crate::botapi::BotApi>>>,
    /// Edits made by SheoUB itself (e.g. double-prefix escape) that must not re-trigger dispatch.
    ignored_edits: Mutex<std::collections::HashSet<(i64, i32)>>,
    /// Pending rich articles the inline bot should return for the next inline query token.
    pending_inline: Mutex<HashMap<String, PendingInline>>,
    /// Chat peers where interactive panels were sent (for userbot-side file delivery).
    panel_peers: Mutex<HashMap<i64, PeerRef>>,
    /// Pending callback payloads keyed by a random token (confirmation forms etc.).
    pending_callbacks: Mutex<HashMap<String, serde_json::Value>>,
    /// Last draft text executed per chat (draft updates repeat while typing).
    executed_drafts: Mutex<HashMap<i64, String>>,
    /// Pending config values waiting for the next plain message in a chat.
    pending_inputs: Mutex<HashMap<i64, serde_json::Value>>,
}

impl AccountRuntime {
    pub fn new(
        id: i64,
        user: TlUser,
        tg: AccountClient,
        paths: AppPaths,
        config: Arc<RwLock<Config>>,
        registry: Arc<Registry>,
        store: Store,
    ) -> Self {
        Self {
            id,
            user,
            tg,
            paths,
            config,
            store: Mutex::new(store),
            registry,
            started_at: Instant::now(),
            started_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            botfather: Mutex::new(crate::botfather::BotFatherState::default()),
            bot_api: RwLock::new(None),
            ignored_edits: Mutex::new(std::collections::HashSet::new()),
            pending_inline: Mutex::new(HashMap::new()),
            panel_peers: Mutex::new(HashMap::new()),
            pending_callbacks: Mutex::new(HashMap::new()),
            executed_drafts: Mutex::new(HashMap::new()),
            pending_inputs: Mutex::new(HashMap::new()),
        }
    }

    /// Registers a pending config-value input for `chat_id`.
    pub fn set_pending_input(&self, chat_id: i64, payload: serde_json::Value) {
        if let Ok(mut map) = self.pending_inputs.lock() {
            if map.len() >= 256 {
                map.clear();
            }
            map.insert(chat_id, payload);
        }
    }

    pub fn has_pending_input(&self, chat_id: i64) -> bool {
        self.pending_inputs.lock().map(|map| map.contains_key(&chat_id)).unwrap_or(false)
    }

    pub fn take_pending_input(&self, chat_id: i64) -> Option<serde_json::Value> {
        self.pending_inputs.lock().ok()?.remove(&chat_id)
    }

    /// Marks a draft command text as executed; returns `true` when it is new for this chat.
    pub fn mark_draft_executed(&self, chat_id: i64, text: &str) -> bool {
        let Ok(mut map) = self.executed_drafts.lock() else {
            return true;
        };
        if map.get(&chat_id).map(|value| value == text).unwrap_or(false) {
            return false;
        }
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(chat_id, text.to_string());
        true
    }

    /// Stores a callback payload under a random token (confirmation buttons, prompts).
    pub fn register_callback(&self, token: String, payload: serde_json::Value) {
        if let Ok(mut pending) = self.pending_callbacks.lock() {
            if pending.len() >= 256 {
                pending.clear();
            }
            pending.insert(token, payload);
        }
    }

    /// Takes (removes) a callback payload by its token.
    pub fn take_callback(&self, token: &str) -> Option<serde_json::Value> {
        self.pending_callbacks.lock().ok()?.remove(token)
    }

    /// Peeks a callback payload without removing it.
    pub fn peek_callback(&self, token: &str) -> Option<serde_json::Value> {
        self.pending_callbacks.lock().ok()?.get(token).cloned()
    }

    /// Registers a rich article that the inline bot will return for `token`.
    pub fn register_inline_unit(&self, token: String, unit: PendingInline) {
        if let Ok(mut pending) = self.pending_inline.lock() {
            if pending.len() >= 128 {
                pending.clear();
            }
            pending.insert(token, unit);
        }
    }

    /// Takes (and removes) the pending rich article for an inline query token.
    pub fn take_inline_unit(&self, token: &str) -> Option<PendingInline> {
        self.pending_inline.lock().ok()?.remove(token)
    }

    /// Remembers the peer of a chat where an interactive panel was posted.
    pub fn remember_panel_peer(&self, chat_id: i64, peer: PeerRef) {
        if let Ok(mut peers) = self.panel_peers.lock() {
            if peers.len() >= 128 {
                peers.clear();
            }
            peers.insert(chat_id, peer);
        }
    }

    /// Returns a cached peer reference for a chat where a panel was posted.
    pub fn panel_peer(&self, chat_id: i64) -> Option<PeerRef> {
        self.panel_peers.lock().ok()?.get(&chat_id).copied()
    }

    /// Persistent dedupe: returns `true` when the message was already handled before.
    ///
    /// Answered messages are remembered in the account store (ring buffer of the last 4000
    /// ids), so even an update replay cannot trigger the same command twice.
    pub fn is_duplicate_message(&self, chat_id: i64, message_id: i32, text: &str) -> bool {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let marker = format!("{chat_id}:{message_id}:{:x}", hasher.finish());
        let Ok(mut store) = self.store.lock() else {
            return false;
        };
        let mut seen: Vec<String> = store.get("runtime.seen").unwrap_or_default();
        if seen.iter().any(|item| item == &marker) {
            return true;
        }
        seen.push(marker);
        if seen.len() > 4000 {
            let overflow = seen.len() - 4000;
            seen.drain(0..overflow);
        }
        let _ = store.set("runtime.seen", &seen);
        let _ = store.save();
        false
    }

    /// Fetches a single message in `peer` (used for replied-message arguments).
    pub async fn fetch_message(
        &self,
        peer: PeerRef,
        message_id: i32,
    ) -> Option<grammers_client::message::Message> {
        match self.tg.get_message(peer, message_id).await {
            Ok(message) => message,
            Err(err) => {
                debug!("fetch_message({message_id}) failed: {err}");
                None
            }
        }
    }

    /// Downloads media of a message into memory as `(file_name, bytes)`.
    pub async fn download_media_bytes(
        &self,
        message: &grammers_client::message::Message,
    ) -> anyhow::Result<Option<(String, Vec<u8>)>> {
        self.tg.download_media_bytes(message).await
    }

    /// Whether the logged-in account has Telegram Premium.
    pub fn is_premium(&self) -> bool {
        self.user.premium
    }

    /// Number of columns for help module buttons (`help.columns`, default 2).
    pub fn help_columns(&self) -> usize {
        let columns = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<serde_json::Value>("help.columns"))
            .and_then(|value| match value {
                serde_json::Value::Number(number) => number.as_u64().map(|n| n as usize),
                serde_json::Value::String(text) => text.trim().parse::<usize>().ok(),
                _ => None,
            })
            .unwrap_or(2);
        columns.clamp(1, 4)
    }

    /// Removes emoji from plain text when the account has no Premium.
    pub fn sanitize_text(&self, text: String) -> String {
        if self.user.premium {
            text
        } else {
            sheo_core::util::strip_emojis(&text)
        }
    }

    /// Removes emoji and custom emoji tags from HTML when the account has no Premium.
    pub fn sanitize_html(&self, html: String) -> String {
        if self.user.premium {
            html
        } else {
            sheo_core::util::strip_emojis_html(&html)
        }
    }

    /// Stores the inline-bot API client once the bot has been started.
    pub fn set_bot_api(&self, api: Arc<crate::botapi::BotApi>) {
        if let Ok(mut guard) = self.bot_api.write() {
            *guard = Some(api);
        }
    }

    /// Returns the inline-bot API client if the inline bot is running.
    pub fn bot_api(&self) -> Option<Arc<crate::botapi::BotApi>> {
        self.bot_api.read().ok().and_then(|guard| guard.clone())
    }

    /// Remembers an edit performed by SheoUB so the resulting update is skipped.
    pub fn mark_ignored_edit(&self, chat_id: i64, message_id: i32) {
        if let Ok(mut set) = self.ignored_edits.lock() {
            if set.len() > 512 {
                set.clear();
            }
            set.insert((chat_id, message_id));
        }
    }

    /// Returns `true` (and forgets the entry) when the edit was made by SheoUB itself.
    pub fn take_ignored_edit(&self, chat_id: i64, message_id: i32) -> bool {
        match self.ignored_edits.lock() {
            Ok(mut set) => set.remove(&(chat_id, message_id)),
            Err(_) => false,
        }
    }

    /// Own usernames (used for the `command@username` tag syntax).
    pub fn usernames(&self) -> Vec<String> {
        self.user
            .username
            .as_deref()
            .map(|name| vec![name.to_lowercase()])
            .unwrap_or_default()
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    /// Current interface language: per-account override, then global config.
    pub fn lang(&self) -> Lang {
        let override_lang: Option<String> = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<String>("settings.lang"));
        match override_lang {
            Some(value) => Lang::parse(&value),
            None => self.config.read().map(|cfg| cfg.lang()).unwrap_or(Lang::Ru),
        }
    }

    /// Current command prefix: per-account override, then global config.
    /// The whole string is matched as one prefix (like `command_prefix` in Heroku).
    pub fn prefix(&self) -> String {
        let override_prefix: Option<String> = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<String>("settings.prefix"));
        match override_prefix {
            Some(value) if !value.is_empty() => value,
            _ => self
                .config
                .read()
                .map(|cfg| cfg.prefix.clone())
                .unwrap_or_else(|_| ".".to_string()),
        }
    }

    pub fn sudo_list(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("security.sudo"))
            .unwrap_or_default()
    }

    /// Additional owners added with `owneradd` (they may run owner-only commands).
    pub fn owners_list(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("security.owners"))
            .unwrap_or_default()
    }

    /// Command prefixes: per-account list from `setprefixes`, or a single prefix.
    pub fn prefixes(&self) -> Vec<String> {
        let list: Option<Vec<String>> = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("settings.prefixes"));
        match list {
            Some(list) if !list.is_empty() => list,
            _ => vec![self.prefix()],
        }
    }

    /// Personal prefixes of a user (`command_prefixes` in Heroku terms).
    pub fn personal_prefixes(&self, user_id: i64) -> Option<Vec<String>> {
        let map: HashMap<String, Vec<String>> = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get("settings.command_prefixes"))
            .unwrap_or_default();
        map.get(&user_id.to_string())
            .cloned()
            .filter(|list| !list.is_empty())
    }

    /// Prefixes effective for `user_id`: personal prefixes override the global ones for
    /// other users; the account owner always uses the global list (same as Heroku).
    pub fn prefixes_for(&self, user_id: i64) -> Vec<String> {
        if user_id == self.id {
            self.prefixes()
        } else {
            self.personal_prefixes(user_id).unwrap_or_else(|| self.prefixes())
        }
    }

    /// Primary prefix effective for `user_id`.
    pub fn prefix_for(&self, user_id: i64) -> String {
        self.prefixes_for(user_id)
            .into_iter()
            .next()
            .unwrap_or_else(|| self.prefix())
    }

    /// Whether long / non-standard prefixes are allowed (`allow_nonstandart_prefixes`).
    pub fn allow_nonstandard_prefixes(&self) -> bool {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("settings.allow_nonstandart_prefixes"))
            .unwrap_or(false)
    }

    /// Command aliases: alias -> "command [preset args]".
    pub fn aliases(&self) -> std::collections::HashMap<String, String> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<std::collections::HashMap<String, String>>("settings.aliases"))
            .unwrap_or_default()
    }

    pub fn blacklist_chats(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("settings.blacklist_chats"))
            .unwrap_or_default()
    }

    pub fn blacklist_users(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("settings.blacklist_users"))
            .unwrap_or_default()
    }

    pub fn disabled_commands(&self) -> Vec<String> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("settings.disabled_commands"))
            .unwrap_or_default()
    }

    pub fn hidden_modules(&self) -> Vec<String> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("help.hidden"))
            .unwrap_or_default()
    }

    /// `chat:module` pairs blacklisted for command execution.
    pub fn blacklist_modules(&self) -> Vec<String> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("settings.blacklist_modules"))
            .unwrap_or_default()
    }

    /// Global NoNick switch: allow commands in groups without mentioning the account.
    pub fn no_nickname(&self) -> bool {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("settings.no_nickname"))
            .unwrap_or(false)
    }

    /// Whether `| grep <text>` output filtering is enabled (`.settings` → Grep).
    pub fn grep_enabled(&self) -> bool {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("settings.grep"))
            .unwrap_or(false)
    }

    /// Whether command errors include details/traceback (`.settings` → InlineLogs).
    pub fn inline_logs_enabled(&self) -> bool {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("settings.inlinelogs"))
            .unwrap_or(true)
    }

    /// Commands allowed in groups without a nickname mention.
    pub fn nonick_cmds(&self) -> Vec<String> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("settings.nonick_cmds"))
            .unwrap_or_default()
    }

    /// Users whose commands are allowed in groups without a nickname mention.
    pub fn nonick_users(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("settings.nonick_users"))
            .unwrap_or_default()
    }

    /// Chats where commands are allowed without a nickname mention.
    pub fn nonick_chats(&self) -> Vec<i64> {
        self.store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<i64>>("settings.nonick_chats"))
            .unwrap_or_default()
    }

    /// Returns `true` when a `tsec` rule forbids the command for this sender/chat.
    pub fn is_denied(&self, sender_id: i64, chat_id: i64, command: &str, module: &str) -> bool {
        self.store
            .lock()
            .ok()
            .map(|store| crate::security_state::is_denied(&store, sender_id, chat_id, command, module))
            .unwrap_or(false)
    }

    pub fn is_module_disabled(&self, name: &str) -> bool {
        let disabled: Vec<String> = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<Vec<String>>("loader.disabled"))
            .unwrap_or_default();
        disabled.iter().any(|item| item == name)
    }

    /// Theme with per-account overrides from the store applied on top of the config.
    pub fn theme(&self) -> ThemeConfig {
        let mut theme = self
            .config
            .read()
            .map(|cfg| cfg.theme.clone())
            .unwrap_or_default();
        if let Ok(store) = self.store.lock() {
            if let Some(value) = store.get::<String>("theme.brand") {
                theme.brand = value;
            }
            if let Some(value) = store.get::<String>("theme.sub_bullet") {
                theme.sub_bullet = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.ok") {
                theme.icons.ok = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.err") {
                theme.icons.err = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.info") {
                theme.icons.info = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.warn") {
                theme.icons.warn = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.bullet") {
                theme.icons.bullet = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.arrow") {
                theme.icons.arrow = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.command") {
                theme.icons.command = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.module") {
                theme.icons.module = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.star") {
                theme.icons.star = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.clock") {
                theme.icons.clock = value;
            }
            if let Some(value) = store.get::<String>("theme.icons.user") {
                theme.icons.user = value;
            }
        }
        theme
    }

    pub fn save_store(&self) {
        if let Ok(mut store) = self.store.lock() {
            if let Err(err) = store.save() {
                warn!("failed to save store: {err}");
            }
        }
    }

    fn rate_limit_delay(&self) -> Duration {
        let millis = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<u64>("ratelimit.delay_ms"))
            .unwrap_or(0);
        Duration::from_millis(millis.min(60_000))
    }

    /// Sends a page as a Rich HTML article through the inline bot (when `view` allows it)
    /// or as plain text.
    pub async fn send_page(
        &self,
        peer: PeerRef,
        chat_id: i64,
        page: &Page,
        reply_to: Option<i32>,
    ) -> anyhow::Result<()> {
        let delay = self.rate_limit_delay();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let html = self.sanitize_html(page.render_html());
        let fallback = self.sanitize_text(truncate(&page.render_text(), 4000));
        if self.bot_api().is_some() {
            let (title, description) = page_title_description(page, &fallback);
            if crate::inline_panel::send_article(self, peer, chat_id, &title, &description, html.clone())
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        let sent = self.tg.send_text(peer, fallback, reply_to, false).await?;
        debug!("text message sent as message {}", sent.id());
        Ok(())
    }

    pub async fn reply_page(&self, ctx: &CommandContext, page: Page) -> anyhow::Result<()> {
        if !page.has_buttons() {
            let html = page.render_html();
            return self.answer_html(ctx, html, true).await;
        }
        let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
        self.send_page(ctx.peer, ctx.chat_id, &page, reply_to).await
    }

    /// Filters HTML/text output by `ctx.grep` when the user requested `| grep <pattern>`.
    pub fn filter_grep(&self, ctx: &CommandContext, html: String, fallback: String) -> (String, String) {
        let Some(pattern) = ctx.grep.as_deref().map(str::trim).filter(|value| !value.is_empty()) else {
            return (html, fallback);
        };
        let plain = html_to_plain(&html);
        let needle = pattern.to_lowercase();
        let lines: Vec<&str> = plain
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && line.to_lowercase().contains(&needle))
            .collect();
        if lines.is_empty() {
            let text = tf(ctx.lang, "error.grep_empty", &[("pattern", pattern)]);
            return (format!("<p>{}</p>", sheo_core::util::escape_html(&text)), text);
        }
        let joined = lines.join("\n");
        let filtered = format!(
            "<p>{}</p>",
            sheo_core::util::escape_html(&joined).replace('\n', "<br>")
        );
        let _ = fallback;
        (filtered, joined)
    }

    pub async fn reply_text(&self, ctx: &CommandContext, text: String) -> anyhow::Result<()> {
        let delay = self.rate_limit_delay();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let html = format!(
            "<p>{}</p>",
            sheo_core::util::escape_html(&text).replace('\n', "<br>")
        );
        self.reply_rich_html(ctx, html, text).await
    }

    /// Sends trusted HTML as native Telegram formatted text (without the inline bot) whenever
    /// possible; interactive panels with buttons/details still use the inline article.
    pub async fn reply_rich_html(
        &self,
        ctx: &CommandContext,
        html: String,
        fallback: String,
    ) -> anyhow::Result<()> {
        let html = self.sanitize_html(html);
        let fallback = self.sanitize_text(fallback);
        let (html, fallback) = self.filter_grep(ctx, html, fallback);
        let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
        let interactive = rich_needs_bot(&html);
        if !interactive {
            if ctx.outgoing && ctx.message_id > 0
                && self.tg.edit_html(ctx.peer, ctx.message_id, html.clone()).await.is_ok()
            {
                return Ok(());
            }
            if self.tg.send_html(ctx.peer, html.clone(), reply_to, false).await.is_ok() {
                return Ok(());
            }
        }
        if !interactive && self.is_premium() {
            if self
                .tg
                .send_rich(ctx.peer, html.clone(), fallback.clone(), reply_to, false)
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        let has_media = html.contains("<img") || html.contains("<figure");
        if !has_media && self.bot_api().is_some() {
            let (title, description) = html_title_description(&html, &fallback);
            if crate::inline_panel::send_article(self, ctx.peer, ctx.chat_id, &title, &description, html.clone())
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        if interactive && self.is_premium()
            && self
                .tg
                .send_rich(ctx.peer, html.clone(), fallback.clone(), reply_to, false)
                .await
                .is_ok()
        {
            return Ok(());
        }
        self.tg.send_text(ctx.peer, fallback, reply_to, false).await?;
        Ok(())
    }

    /// Answers a command by editing the originating outgoing message in place when possible;
    /// simple formatted messages stay native (no inline bot), only interactive panels use it.
    pub async fn answer_html(
        &self,
        ctx: &CommandContext,
        html: String,
        _rich_envelope: bool,
    ) -> anyhow::Result<()> {
        let html = self.sanitize_html(html);
        let fallback = self.sanitize_text(html_to_plain(&html));
        let (html, fallback) = self.filter_grep(ctx, html, fallback);
        let interactive = rich_needs_bot(&html);
        if ctx.outgoing && ctx.message_id > 0 {
            if !interactive {
                if self.tg.edit_html(ctx.peer, ctx.message_id, html.clone()).await.is_ok() {
                    return Ok(());
                }
            } else if self.is_premium()
                && self
                    .tg
                    .edit_rich(ctx.peer, ctx.message_id, html.clone(), Some(fallback.clone()))
                    .await
                    .is_ok()
            {
                return Ok(());
            }
        }
        if !interactive {
            let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
            if self.tg.send_html(ctx.peer, html.clone(), reply_to, false).await.is_ok() {
                return Ok(());
            }
        }
        let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
        let has_media = html.contains("<img") || html.contains("<figure");
        if !has_media && self.bot_api().is_some() {
            let (title, description) = html_title_description(&html, &fallback);
            if crate::inline_panel::send_article(
                self,
                ctx.peer,
                ctx.chat_id,
                &title,
                &description,
                html.clone(),
            )
            .await
            .is_ok()
            {
                return Ok(());
            }
        }
        if self.is_premium()
            && self
                .tg
                .send_rich(ctx.peer, html.clone(), fallback.clone(), reply_to, false)
                .await
                .is_ok()
        {
            return Ok(());
        }
        if ctx.outgoing && ctx.message_id > 0 {
            if self.tg.edit_html(ctx.peer, ctx.message_id, html.clone()).await.is_ok() {
                return Ok(());
            }
        }
        self.tg.send_html(ctx.peer, html, reply_to, false).await?;
        Ok(())
    }
    /// Edits an existing message into a new page.
    pub async fn edit_page(&self, peer: PeerRef, message_id: i32, page: &Page) -> anyhow::Result<()> {
        let fallback = self.sanitize_text(truncate(&page.render_text(), 4000));
        self.tg.edit_text(peer, message_id, fallback).await?;
        Ok(())
    }
}

fn rich_needs_bot(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    [
        "<tg-button",
        "<tg-slideshow",
        "<details",
        "<table",
        "<figure",
        "<img",
    ]
    .iter()
    .any(|tag| lower.contains(tag))
}

fn page_title_description(page: &Page, fallback: &str) -> (String, String) {
    let mut title = String::new();
    let mut description = String::new();
    for block in &page.blocks {
        if let sheo_ui::Block::Heading { text, .. } = block {
            if title.is_empty() {
                title = text.clone();
            }
        }
        if let sheo_ui::Block::Paragraph(text) = block {
            if description.is_empty() {
                description = text.clone();
            }
        }
    }
    if title.is_empty() {
        title = "SheoUB".to_string();
    }
    if description.is_empty() {
        description = fallback.lines().next().unwrap_or("SheoUB").to_string();
    }
    (truncate(&title, 80), truncate(&description, 120))
}

fn html_title_description(html: &str, fallback: &str) -> (String, String) {
    let plain = sheo_core::util::html_to_plain(html);
    let mut lines = plain.lines().filter(|line| !line.trim().is_empty());
    let title = lines.next().unwrap_or("SheoUB");
    let description = lines.next().unwrap_or(fallback);
    (truncate(title, 80), truncate(description, 120))
}
