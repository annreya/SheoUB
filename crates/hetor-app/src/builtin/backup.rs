//! Backups: full (`backupall`), store only (`backupdb`), plugins (`backupmods`),
//! restoring and periodic automatic backups (`set_backup_period`).
//!
//! Backups are never kept on the server: they are built in memory and sent as documents
//! into the «Backups» topic of the service forum channel via the inline bot.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use hetor_core::{Permission, t, tf};
use hetor_ui::Page;

use crate::forums;
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

pub struct BackupModule;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupKind {
    All,
    Db,
    Mods,
}

impl BackupKind {
    pub fn code(self) -> &'static str {
        match self {
            BackupKind::All => "all",
            BackupKind::Db => "db",
            BackupKind::Mods => "mods",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "all" => Some(BackupKind::All),
            "db" => Some(BackupKind::Db),
            "mods" => Some(BackupKind::Mods),
            _ => None,
        }
    }

    fn file_prefix(self) -> &'static str {
        match self {
            BackupKind::All => "hetor",
            BackupKind::Db => "hetor-db",
            BackupKind::Mods => "hetor-mods",
        }
    }

    fn restore_command(self, prefix: &str) -> String {
        match self {
            BackupKind::All => format!("{prefix}restoreall"),
            BackupKind::Db => format!("{prefix}restoredb"),
            BackupKind::Mods => format!("{prefix}restoremods"),
        }
    }

    fn command_name(self) -> &'static str {
        match self {
            BackupKind::All => "backupall",
            BackupKind::Db => "backupdb",
            BackupKind::Mods => "backupmods",
        }
    }
}

#[async_trait]
impl Module for BackupModule {
    fn name(&self) -> &'static str {
        "backup"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_backup._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("backupall", "hk.heroku_backup._cmd_doc_backupall")
                .permission(Permission::Owner),
            CommandDef::new("backupdb", "hk.heroku_backup._cmd_doc_backupdb").permission(Permission::Owner),
            CommandDef::new("restoredb", "hk.heroku_backup._cmd_doc_restoredb")
                .permission(Permission::Owner)
                .usage("[файл]"),
            CommandDef::new("restoreall", "hk.heroku_backup._cmd_doc_restoreall")
                .permission(Permission::Owner)
                .usage("[файл]"),
            CommandDef::new("backupmods", "hk.heroku_backup._cmd_doc_backupmods").permission(Permission::Owner),
            CommandDef::new("restoremods", "hk.heroku_backup._cmd_doc_restoremods")
                .permission(Permission::Owner)
                .usage("[файл]"),
            CommandDef::new("set_backup_period", "hk.heroku_backup._cmd_doc_set_backup_period")
                .permission(Permission::Owner)
                .usage("<часы|0>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "backupall" => self.backup(ctx, BackupKind::All).await,
            "backupdb" => self.backup(ctx, BackupKind::Db).await,
            "restoredb" => self.restore_store_command(ctx).await,
            "restoreall" => self.restore_all_command(ctx).await,
            "backupmods" => self.backup(ctx, BackupKind::Mods).await,
            "restoremods" => self.restore_mods_command(ctx).await,
            "set_backup_period" => self.set_period(ctx).await,
            _ => Ok(()),
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn backup_filename(kind: BackupKind) -> String {
    let timestamp = crate::log_buffer::format_timestamp(SystemTime::now());
    let (date, time) = timestamp.split_once(' ').unwrap_or((&timestamp, "00:00:00"));
    let mut d = date.split('-');
    let year = d.next().unwrap_or("0000");
    let month = d.next().unwrap_or("00");
    let day = d.next().unwrap_or("00");
    let mut tm = time.split(':');
    let hour = tm.next().unwrap_or("00");
    let minute = tm.next().unwrap_or("00");
    format!("{}-{day}-{month}-{year}-{hour}-{minute}.backup", kind.file_prefix())
}

fn backup_message_html(kind: BackupKind, prefix: &str) -> String {
    let command = hetor_core::util::escape_html(&kind.restore_command(prefix));
    let intro = match kind {
        BackupKind::All => "Это ваша резервная копия базы и модулей.",
        BackupKind::Db => "Это ваша резервная копия базы.",
        BackupKind::Mods => "Это ваша резервная копия модулей.",
    };
    let buttons = crate::botapi::rich_button_row(&[(
        "Восстановить".to_string(),
        format!("bkr:{}", kind.code()),
    )]);
    format!(
        "<tg-document src=\"tg://document?id=backup\"></tg-document>\n<blockquote expandable><b>{intro}</b> Не передавайте её никому, она содержит личную информацию. Чтобы восстановить её, используйте <pre><code class=\"language-hetor\">{command}</code></pre> в ответ на этот файл.</blockquote>\n{buttons}"
    )
}

fn backup_reply_text(kind: BackupKind, link: &str) -> String {
    let what = match kind {
        BackupKind::All => "Резервная копия базы и модулей",
        BackupKind::Db => "Резервная копия базы",
        BackupKind::Mods => "Резервная копия модулей",
    };
    format!("{what} отправлена в топик «Backups» ({link}) канала {channel}", channel = forums::CHANNEL_TITLE)
}

fn backup_reply_html(kind: BackupKind, link: &str) -> String {
    let what = match kind {
        BackupKind::All => "Резервная копия базы и модулей",
        BackupKind::Db => "Резервная копия базы",
        BackupKind::Mods => "Резервная копия модулей",
    };
    let href = hetor_core::util::escape_attr(link);
    let shown = hetor_core::util::escape_html(link);
    format!(
        "<p>{what} отправлена в топик «Backups» (<a href=\"{href}\">{shown}</a>) канала {channel}</p>",
        channel = forums::CHANNEL_TITLE
    )
}

/// Sends backup bytes as a rich message with a document into the «Backups» topic and returns the link.
pub async fn send_backup_to_group(
    account: &AccountRuntime,
    kind: BackupKind,
    bytes: &[u8],
    file_name: &str,
) -> anyhow::Result<String> {
    let (_peer, topic_id) = forums::backups_topic(account).await?;
    let channel_id = forums::ensure_bot_member(account).await?;
    let api = account
        .bot_api()
        .ok_or_else(|| anyhow::anyhow!("инлайн-бот недоступен для отправки резервной копии"))?;
    let chat_id = forums::bot_chat_id(channel_id);
    let html = backup_message_html(kind, &account.prefix());
    let message_id = api
        .send_rich_document_topic_raw(
            chat_id,
            Some(i64::from(topic_id)),
            file_name,
            bytes.to_vec(),
            "application/octet-stream",
            &html,
            "backup",
        )
        .await?;
    if message_id == 0 {
        anyhow::bail!("Bot API не вернул id сообщения резервной копии");
    }
    Ok(format!("https://t.me/c/{channel_id}/{topic_id}/{message_id}"))
}

impl BackupModule {
    async fn backup(&self, ctx: &CommandContext, kind: BackupKind) -> anyhow::Result<()> {
        let payload = match kind {
            BackupKind::All => build_all_backup(&ctx.account).map(|(bytes, count)| (bytes, count)),
            BackupKind::Db => build_db_backup(&ctx.account).map(|(bytes, count)| (bytes, count)),
            BackupKind::Mods => build_mods_backup(&ctx.account).map(|(bytes, count)| (bytes, count)),
        };
        let (bytes, _count) = match payload {
            Ok(result) => result,
            Err(err) => return self.failed(ctx, &err).await,
        };
        let file_name = backup_filename(kind);
        match send_backup_to_group(&ctx.account, kind, &bytes, &file_name).await {
            Ok(link) => {
                let html = backup_reply_html(kind, &link);
                let text = backup_reply_text(kind, &link);
                ctx.account.reply_rich_html(ctx, html, text).await
            }
            Err(err) => self.failed(ctx, &err).await,
        }
    }

    async fn resolve_restore_bytes(&self, ctx: &CommandContext) -> Option<Vec<u8>> {
        if let Some(raw) = ctx.first_arg() {
            let path = PathBuf::from(raw);
            if path.is_file() {
                return std::fs::read(path).ok();
            }
            return None;
        }
        if ctx.reply_to.is_some() {
            match ctx.reply_file().await {
                Ok(Some((_name, bytes))) => return Some(bytes),
                Ok(None) => {}
                Err(err) => tracing::warn!("cannot download replied backup file: {err}"),
            }
        }
        None
    }

    async fn restore_store_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(bytes) = self.resolve_restore_bytes(ctx).await else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.no_backups"));
            return ctx.reply_page(page).await;
        };
        match restore_store_bytes(&ctx.account, &bytes) {
            Ok(count) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(tf(
                        lang,
                        "backup.restored",
                        &[("path", "файл резервной копии"), ("count", &count.to_string())],
                    ));
                ctx.reply_page(page).await
            }
            Err(err) => self.restore_failed(ctx, &err).await,
        }
    }

    async fn restore_all_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(bytes) = self.resolve_restore_bytes(ctx).await else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.no_backups"));
            return ctx.reply_page(page).await;
        };
        match restore_all_bytes(&ctx.account, &bytes) {
            Ok((store_count, mod_count)) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(format!(
                        "Полный бэкап восстановлен: база — {store_count}, модули — {mod_count}."
                    ));
                ctx.reply_page(page).await
            }
            Err(err) => self.restore_failed(ctx, &err).await,
        }
    }

    async fn restore_mods_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(bytes) = self.resolve_restore_bytes(ctx).await else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.no_backups"));
            return ctx.reply_page(page).await;
        };
        match restore_mods_bytes(&ctx.account, &bytes) {
            Ok(count) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(tf(
                        lang,
                        "backup.mods_restored",
                        &[("path", "файл резервной копии"), ("count", &count.to_string())],
                    ));
                ctx.reply_page(page).await
            }
            Err(err) => self.restore_failed(ctx, &err).await,
        }
    }

    async fn set_period(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let parsed = ctx.first_arg().and_then(|raw| raw.parse::<u64>().ok());
        let Some(hours) = parsed.filter(|hours| *hours < 200) else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.period_invalid"));
            return ctx.reply_page(page).await;
        };
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            store.set("backup.period_hours", &hours)?;
            if hours > 0 {
                store.set("backup.last_ts", &now_secs())?;
            }
            store.save()?;
        }
        let page = if hours == 0 {
            Page::new()
                .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                .p(tf(lang, "backup.period_off", &[("prefix", &prefix)]))
        } else {
            Page::new()
                .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                .p(tf(lang, "backup.period_set", &[("hours", &hours.to_string())]))
        };
        ctx.reply_page(page).await
    }

    async fn failed(&self, ctx: &CommandContext, err: &anyhow::Error) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.err, t(lang, "backup.title")))
            .p(tf(lang, "backup.failed", &[("error", &err.to_string())]));
        ctx.reply_page(page).await
    }

    async fn restore_failed(&self, ctx: &CommandContext, err: &anyhow::Error) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.err, t(lang, "backup.title")))
            .p(tf(lang, "backup.restore_failed", &[("error", &err.to_string())]));
        ctx.reply_page(page).await
    }
}

fn store_snapshot(account: &AccountRuntime) -> anyhow::Result<BTreeMap<String, Value>> {
    let store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    Ok(store.snapshot().clone())
}

/// Serializes the whole store for a database backup.
pub fn build_db_backup(account: &AccountRuntime) -> anyhow::Result<(Vec<u8>, usize)> {
    let snapshot = store_snapshot(account)?;
    let count = snapshot.len();
    let bytes = serde_json::to_vec_pretty(&snapshot)?;
    Ok((bytes, count))
}

/// Serializes config + store into a full backup.
pub fn build_all_backup(account: &AccountRuntime) -> anyhow::Result<(Vec<u8>, usize)> {
    let snapshot = store_snapshot(account)?;
    let count = snapshot.len();
    let config_snapshot = account
        .config
        .read()
        .ok()
        .and_then(|cfg| serde_json::to_value(&*cfg).ok())
        .unwrap_or_default();
    let mut mod_files = serde_json::Map::new();
    let mut mod_count = 0usize;
    let mod_root = crate::heroku_mods::modules_dir(&account.paths.root);
    collect_files(&mod_root, &mod_root, &mut mod_files, &mut mod_count)?;
    let payload = json!({
        "format": 1,
        "plugin": "hetor-backup",
        "version": env!("CARGO_PKG_VERSION"),
        "created_at": now_secs(),
        "account_id": account.id,
        "config": config_snapshot,
        "store": snapshot,
        "modules": {
            "format": "hetor-mods-1",
            "files": Value::Object(mod_files),
        },
    });
    Ok((serde_json::to_vec_pretty(&payload)?, count + mod_count))
}

/// Serializes plugin files (base64 file map) into a modules backup.
pub fn build_mods_backup(account: &AccountRuntime) -> anyhow::Result<(Vec<u8>, usize)> {
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    let mut files = serde_json::Map::new();
    let mut count = 0usize;
    collect_files(&root, &root, &mut files, &mut count)?;
    let payload = json!({
        "format": "hetor-mods-1",
        "created_at": now_secs(),
        "files": Value::Object(files),
    });
    Ok((serde_json::to_vec(&payload)?, count))
}

fn collect_files(
    root: &Path,
    dir: &Path,
    files: &mut serde_json::Map<String, Value>,
    count: &mut usize,
) -> anyhow::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files, count)?;
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        files.insert(
            rel,
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
        *count += 1;
    }
    Ok(())
}

/// Restores the store from raw db backup bytes or from the `store` field of a full backup.
pub fn restore_store_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<usize> {
    let value: Value = serde_json::from_slice(raw)?;
    let map_value = match value.get("store") {
        Some(store) if store.is_object() => store.clone(),
        _ => value,
    };
    let map: BTreeMap<String, Value> = serde_json::from_value(map_value)?;
    let count = map.len();
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    store.replace_all(map);
    store.save()?;
    Ok(count)
}

/// Restores plugin files from raw modules backup bytes.
pub fn restore_mods_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<usize> {
    let value: Value = serde_json::from_slice(raw)?;
    let files_value = if value.get("format").and_then(Value::as_str) == Some("hetor-mods-1") {
        value.get("files").cloned().unwrap_or_else(|| json!({}))
    } else if let Some(modules) = value.get("modules").and_then(Value::as_object) {
        modules.get("files").cloned().unwrap_or_else(|| json!({}))
    } else {
        anyhow::bail!("this is not a modules backup");
    };
    let files = files_value
        .as_object()
        .cloned()
        .unwrap_or_default();
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    std::fs::create_dir_all(&root)?;
    let mut count = 0usize;
    for (rel, data) in files {
        let rel_path = Path::new(&rel);
        if rel_path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            continue;
        }
        let Some(encoded) = data.as_str() else {
            continue;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            continue;
        };
        let target = root.join(rel_path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        hetor_core::util::atomic_write(&target, &bytes)?;
        count += 1;
    }
    Ok(count)
}

/// Restores a full backup: store first, then modules when present.
pub fn restore_all_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<(usize, usize)> {
    let value: Value = serde_json::from_slice(raw)?;
    let store_count = restore_store_bytes(account, raw)?;
    let mod_count = if value.get("modules").is_some() {
        restore_mods_bytes(account, raw).unwrap_or(0)
    } else {
        0
    };
    Ok((store_count, mod_count))
}

fn find_document_file_id(value: &Value) -> Option<&str> {
    match value {
        Value::Object(map) => {
            if let Some(doc) = map.get("document") {
                if let Some(file_id) = doc.get("file_id").and_then(Value::as_str) {
                    return Some(file_id);
                }
            }
            for child in map.values() {
                if let Some(found) = find_document_file_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(find_document_file_id),
        _ => None,
    }
}

/// Handles the «Восстановить» inline button attached to a backup document.
pub async fn handle_restore_callback(
    account: &AccountRuntime,
    api: &Arc<crate::botapi::BotApi>,
    cb_id: &str,
    kind_code: &str,
    query: &Value,
) -> bool {
    let kind = BackupKind::from_code(kind_code);
    let file_id = find_document_file_id(query.get("message").unwrap_or(&Value::Null))
        .map(str::to_string);
    let (Some(kind), Some(file_id)) = (kind, file_id) else {
        api.answer_callback(cb_id, "Файл резервной копии не найден", true).await;
        return true;
    };
    match api.get_file_bytes(&file_id).await {
        Ok(bytes) => {
            let result = match kind {
                BackupKind::Mods => restore_mods_bytes(account, &bytes).map(|count| (count, 0)),
                BackupKind::All => restore_all_bytes(account, &bytes),
                BackupKind::Db => restore_store_bytes(account, &bytes).map(|count| (count, 0)),
            };
            match result {
                Ok((store_count, mod_count)) => {
                    let message = if mod_count > 0 {
                        format!("Восстановлено: база {store_count}, модули {mod_count}")
                    } else {
                        format!("Восстановлено: {store_count}")
                    };
                    api.answer_callback(cb_id, &message, false).await;
                }
                Err(err) => {
                    api.answer_callback(cb_id, &format!("Ошибка восстановления: {err}"), true)
                        .await;
                }
            }
        }
        Err(err) => {
            api.answer_callback(cb_id, &format!("Не удалось скачать файл: {err}"), true)
                .await;
        }
    }
    true
}

/// Spawns the background task that performs periodic backups.
pub fn spawn_periodic(account: Arc<AccountRuntime>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let (hours, last) = match account.store.lock() {
                Ok(store) => (
                    store.get::<u64>("backup.period_hours").unwrap_or(0),
                    store.get::<u64>("backup.last_ts").unwrap_or(0),
                ),
                Err(_) => continue,
            };
            if hours == 0 {
                continue;
            }
            let period = hours.saturating_mul(3600);
            let now = now_secs();
            if last != 0 && now.saturating_sub(last) < period {
                continue;
            }
            let result = async {
                let (bytes, _) = build_all_backup(&account)?;
                let file_name = backup_filename(BackupKind::All);
                send_backup_to_group(&account, BackupKind::All, &bytes, &file_name).await
            }
            .await;
            match result {
                Ok(link) => {
                    tracing::info!("periodic backup sent: {link}");
                    if let Ok(mut store) = account.store.lock() {
                        let _ = store.set("backup.last_ts", &now);
                        let _ = store.save();
                    }
                }
                Err(err) => tracing::warn!("periodic backup failed: {err:#}"),
            }
        }
    });
}
