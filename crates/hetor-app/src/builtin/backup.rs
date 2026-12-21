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
            BackupKind::Mods => "mods",
        }
    }

    fn file_ext(self) -> &'static str {
        match self {
            BackupKind::All => "backup",
            BackupKind::Db => "json",
            BackupKind::Mods => "zip",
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
    format!(
        "{}-{day}-{month}-{year}-{hour}-{minute}.{}",
        kind.file_prefix(),
        kind.file_ext()
    )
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

const DB_FILE: &str = "db.json";
const MODS_ZIP_FILE: &str = "mods.zip";
const DB_MODS_FILE: &str = "db_mods.json";

fn write_zip(entries: Vec<(String, Vec<u8>)>) -> anyhow::Result<Vec<u8>> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        writer.start_file(name, options)?;
        writer.write_all(&data)?;
    }
    let cursor = writer.finish()?;
    Ok(cursor.into_inner())
}

/// Collects module `.py` files as `<name>_<owner id>.py` entries (flattened).
fn collect_module_files(root: &Path, owner_id: i64) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    collect_module_dir(root, &mut found);
    let mut files = BTreeMap::new();
    for (stem, bytes) in found {
        let base = module_target_name(&format!("{stem}.py"));
        let base = base[..base.len() - 3].to_string();
        files.insert(format!("{base}_{owner_id}.py"), bytes);
    }
    files
}

fn collect_module_dir(dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.to_ascii_lowercase().ends_with(".py") {
            continue;
        }
        let stem = name[..name.len() - 3].to_string();
        if stem.is_empty() || files.contains_key(&stem) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        files.insert(stem, bytes);
    }
    for sub in dirs {
        collect_module_dir(&sub, files);
    }
}

fn build_mods_archive(
    root: &Path,
    owner_id: i64,
    sources: &BTreeMap<String, String>,
) -> anyhow::Result<(Vec<u8>, usize)> {
    let files = collect_module_files(root, owner_id);
    let count = files.len();
    let mut entries: Vec<(String, Vec<u8>)> = files.into_iter().collect();
    entries.push((DB_MODS_FILE.to_string(), serde_json::to_vec_pretty(sources)?));
    let bytes = write_zip(entries)?;
    Ok((bytes, count))
}

/// Builds `mods.zip`: module files plus `db_mods.json` with their sources.
pub fn build_mods_backup(account: &AccountRuntime) -> anyhow::Result<(Vec<u8>, usize)> {
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    let sources = crate::builtin::loader::module_sources(account);
    build_mods_archive(&root, account.id, &sources)
}

fn build_all_archive(
    root: &Path,
    owner_id: i64,
    sources: &BTreeMap<String, String>,
    snapshot: &BTreeMap<String, Value>,
) -> anyhow::Result<(Vec<u8>, usize)> {
    let store_count = snapshot.len();
    let db_bytes = serde_json::to_vec_pretty(snapshot)?;
    let (mods_bytes, mod_count) = build_mods_archive(root, owner_id, sources)?;
    let bytes = write_zip(vec![
        (DB_FILE.to_string(), db_bytes),
        (MODS_ZIP_FILE.to_string(), mods_bytes),
    ])?;
    Ok((bytes, store_count + mod_count))
}

/// Builds the full backup archive: `db.json` plus nested `mods.zip`.
pub fn build_all_backup(account: &AccountRuntime) -> anyhow::Result<(Vec<u8>, usize)> {
    let snapshot = store_snapshot(account)?;
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    let sources = crate::builtin::loader::module_sources(account);
    build_all_archive(&root, account.id, &sources, &snapshot)
}

fn is_zip(raw: &[u8]) -> bool {
    raw.starts_with(b"PK\x03\x04") || raw.starts_with(b"PK\x05\x06")
}

fn zip_entries(raw: &[u8]) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw))?;
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        if file.is_dir() {
            continue;
        }
        let Some(path) = file.enclosed_name() else {
            continue;
        };
        let name = path.to_string_lossy().replace('\\', "/");
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        entries.insert(name, data);
    }
    Ok(entries)
}

/// `Name_123456.py` -> `Name.py`: Heroku keeps module files with the owner id suffix.
fn module_target_name(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if !lower.ends_with(".py") {
        return file_name.to_string();
    }
    let stem = &file_name[..file_name.len() - 3];
    if let Some((base, suffix)) = stem.rsplit_once('_') {
        if !base.is_empty()
            && suffix.len() >= 5
            && suffix.chars().all(|ch| ch.is_ascii_digit())
        {
            return format!("{base}.py");
        }
    }
    file_name.to_string()
}

fn restore_modules_zip(
    root: &Path,
    raw: &[u8],
) -> anyhow::Result<(usize, BTreeMap<String, String>)> {
    let entries = zip_entries(raw)?;
    std::fs::create_dir_all(root)?;
    let mut count = 0usize;
    let mut sources = BTreeMap::new();
    for (name, data) in &entries {
        let base = name.rsplit('/').next().unwrap_or(name);
        if base.eq_ignore_ascii_case(DB_MODS_FILE) {
            if let Ok(map) = serde_json::from_slice::<BTreeMap<String, String>>(data) {
                sources.extend(map);
            }
            continue;
        }
        if !base.to_ascii_lowercase().ends_with(".py") {
            continue;
        }
        let target = root.join(module_target_name(base));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        hetor_core::util::atomic_write(&target, data)?;
        count += 1;
    }
    Ok((count, sources))
}

fn restore_legacy_mod_b64(root: &Path, files_value: &Value) -> anyhow::Result<usize> {
    let files = files_value.as_object().cloned().unwrap_or_default();
    std::fs::create_dir_all(root)?;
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

fn is_heroku_internal_table(table: &str) -> bool {
    matches!(
        table,
        "LoaderMod"
            | "CoreMod"
            | "UpdaterMod"
            | "HerokuBackupMod"
            | "Help"
            | "HerokuConfigMod"
            | "HerokuInfoMod"
            | "Translator"
            | "APIRatelimiterMod"
            | "Quickstart"
            | "Updater"
            | "LoaderRestrictor"
    ) || table.starts_with("heroku.")
}

/// Detects a database exported by the Python userbot (tables map: `LoaderMod`, `heroku.main`, ...).
fn is_heroku_db(value: &Value) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    if map.contains_key("store") {
        return false;
    }
    if map.contains_key("settings.prefix") || map.contains_key("loader.sources") {
        return false;
    }
    map.contains_key("heroku.security") || map.contains_key("heroku.main") || map.contains_key("LoaderMod")
}

/// Converts a Python-userbot database into hetor store keys.
fn heroku_db_to_store(db: &serde_json::Map<String, Value>) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    if let Some(security) = db.get("heroku.security").and_then(Value::as_object) {
        if let Some(owner) = security.get("owner") {
            let owners: Vec<Value> = match owner {
                Value::Array(items) => items.clone(),
                Value::Number(number) => vec![Value::Number(number.clone())],
                Value::String(text) => text
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .map(|id| vec![json!(id)])
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            if !owners.is_empty() {
                out.insert("security.owners".to_string(), Value::Array(owners));
            }
        }
    }
    if let Some(main) = db.get("heroku.main").and_then(Value::as_object) {
        if let Some(prefix) = main.get("command_prefix").and_then(Value::as_str) {
            if !prefix.is_empty() {
                out.insert("settings.prefix".to_string(), json!(prefix));
            }
        }
        if let Some(prefixes) = main.get("command_prefixes") {
            if prefixes.as_object().map(|map| !map.is_empty()).unwrap_or(false) {
                out.insert("settings.command_prefixes".to_string(), prefixes.clone());
            }
        }
        if let Some(users) = main.get("nonickusers") {
            let ids: Vec<i64> = match users {
                Value::Array(items) => items.iter().filter_map(Value::as_i64).collect(),
                Value::Number(number) => number.as_i64().into_iter().collect(),
                _ => Vec::new(),
            };
            if !ids.is_empty() {
                out.insert("settings.nonick_users".to_string(), json!(ids));
            }
        }
    }
    if let Some(core) = db.get("CoreMod").and_then(Value::as_object) {
        if let Some(config) = core.get("__config__").and_then(Value::as_object) {
            if let Some(flag) = config.get("rich_mode") {
                out.insert("settings.rich_mode".to_string(), flag.clone());
            }
            if let Some(flag) = config.get("allow_nonstandart_prefixes") {
                out.insert("settings.allow_nonstandart_prefixes".to_string(), flag.clone());
            }
        }
    }
    if let Some(sources) = db
        .get("LoaderMod")
        .and_then(|value| value.get("loaded_modules"))
        .and_then(Value::as_object)
    {
        if !sources.is_empty() {
            out.insert("loader.sources".to_string(), Value::Object(sources.clone()));
        }
    }
    for (table, value) in db {
        if is_heroku_internal_table(table) {
            continue;
        }
        let Some(columns) = value.as_object() else {
            continue;
        };
        for (key, column) in columns {
            out.insert(format!("hmod.{table}.{table}.{key}"), column.clone());
        }
    }
    out
}

fn restore_store_json(store: &std::sync::Mutex<hetor_core::Store>, raw: &[u8]) -> anyhow::Result<usize> {
    let value: Value = serde_json::from_slice(raw)?;
    if is_heroku_db(&value) {
        let db = value.as_object().cloned().unwrap_or_default();
        let mut map = heroku_db_to_store(&db);
        let mut store = store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        if let (Some(new_owners), Some(existing)) = (
            map.get("security.owners").and_then(Value::as_array).cloned(),
            store.get::<Vec<Value>>("security.owners"),
        ) {
            let mut merged: Vec<Value> = existing;
            for owner in new_owners {
                if !merged.iter().any(|item| item == &owner) {
                    merged.push(owner);
                }
            }
            map.insert("security.owners".to_string(), Value::Array(merged));
        }
        let count = map.len();
        store.replace_all(map);
        store.save()?;
        tracing::info!("backup: Heroku database imported ({count} store keys)");
        return Ok(count);
    }
    let map_value = match value.get("store") {
        Some(store) if store.is_object() => store.clone(),
        _ => value,
    };
    let map: BTreeMap<String, Value> = serde_json::from_value(map_value)?;
    let count = map.len();
    let mut store = store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    store.replace_all(map);
    store.save()?;
    Ok(count)
}

/// Restores the store from a db backup, a full backup archive or a legacy full backup.
pub fn restore_store_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<usize> {
    if is_zip(raw) {
        let entries = zip_entries(raw)?;
        let Some(db) = entries.get(DB_FILE) else {
            anyhow::bail!("в архиве нет db.json");
        };
        return restore_store_json(&account.store, db);
    }
    restore_store_json(&account.store, raw)
}

/// Restores module files from `mods.zip`, a legacy JSON modules backup or a module source map.
pub fn restore_mods_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<usize> {
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    if is_zip(raw) {
        let (count, sources) = restore_modules_zip(&root, raw)?;
        crate::builtin::loader::merge_module_sources(account, sources);
        return Ok(count);
    }
    let value: Value = serde_json::from_slice(raw)?;
    if value.get("format").and_then(Value::as_str) == Some("hetor-mods-1") {
        let files = value.get("files").cloned().unwrap_or_else(|| json!({}));
        return restore_legacy_mod_b64(&root, &files);
    }
    if let Some(modules) = value.get("modules").and_then(Value::as_object) {
        if let Some(files) = modules.get("files") {
            return restore_legacy_mod_b64(&root, files);
        }
    }
    if let Some(map) = value.as_object() {
        if !map.is_empty() && map.values().all(Value::is_string) {
            let sources: BTreeMap<String, String> = serde_json::from_value(value)?;
            let count = sources.len();
            crate::builtin::loader::merge_module_sources(account, sources);
            return Ok(count);
        }
    }
    anyhow::bail!("это не резервная копия модулей")
}

/// Restores a full backup: `db.json` first, then `mods.zip` when present.
pub fn restore_all_bytes(account: &AccountRuntime, raw: &[u8]) -> anyhow::Result<(usize, usize)> {
    let root = crate::heroku_mods::modules_dir(&account.paths.root);
    if is_zip(raw) {
        let entries = zip_entries(raw)?;
        let Some(db) = entries.get(DB_FILE) else {
            anyhow::bail!("в архиве нет db.json");
        };
        let store_count = restore_store_json(&account.store, db)?;
        let mod_count = match entries.get(MODS_ZIP_FILE) {
            Some(mods) => match restore_modules_zip(&root, mods) {
                Ok((count, sources)) => {
                    crate::builtin::loader::merge_module_sources(account, sources);
                    count
                }
                Err(err) => {
                    tracing::error!("restoreall: mods.zip restore failed: {err:#}");
                    0
                }
            },
            None => 0,
        };
        return Ok((store_count, mod_count));
    }
    let value: Value = serde_json::from_slice(raw)?;
    let store_count = restore_store_json(&account.store, raw)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hetor-backup-test-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn zip_roundtrip_keeps_entries() {
        let raw = write_zip(vec![
            ("db.json".to_string(), b"{\"a\":1}".to_vec()),
            ("SheoMus_467181358.py".to_string(), b"print(1)\r\n".to_vec()),
        ])
        .unwrap();
        assert!(is_zip(&raw));
        let entries = zip_entries(&raw).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries.get("db.json").unwrap(), b"{\"a\":1}");
        assert_eq!(entries.get("SheoMus_467181358.py").unwrap(), b"print(1)\r\n");
    }

    #[test]
    fn module_names_strip_owner_suffix_only() {
        assert_eq!(module_target_name("SheoMus_467181358.py"), "SheoMus.py");
        assert_eq!(module_target_name("RandomUserMod_7082737834.py"), "RandomUserMod.py");
        assert_eq!(module_target_name("SheoMus.py"), "SheoMus.py");
        assert_eq!(module_target_name("check_12.py"), "check_12.py");
        assert_eq!(module_target_name("my_module_v2.py"), "my_module_v2.py");
    }

    #[test]
    fn json_is_not_a_zip() {
        assert!(!is_zip(br#"{"format":"hetor-backup"}"#));
    }

    #[test]
    fn mods_backup_is_zip_and_restores() {
        let root = temp_dir("mods");
        let mods_dir = crate::heroku_mods::modules_dir(&root);
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("SheoMus.py"), b"# sheomus\n").unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "SheoMus".to_string(),
            "https://example.com/SheoMus.py".to_string(),
        );

        let (bytes, count) = build_mods_archive(&mods_dir, 467181358, &sources).unwrap();
        assert_eq!(count, 1);
        assert_eq!(backup_filename(BackupKind::Mods).rsplit('.').next(), Some("zip"));
        let entries = zip_entries(&bytes).unwrap();
        let mut names: Vec<&str> = entries.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, vec!["SheoMus_467181358.py", "db_mods.json"]);
        let db_mods: BTreeMap<String, String> =
            serde_json::from_slice(entries.get("db_mods.json").unwrap()).unwrap();
        assert_eq!(
            db_mods.get("SheoMus").map(String::as_str),
            Some("https://example.com/SheoMus.py")
        );

        std::fs::remove_file(mods_dir.join("SheoMus.py")).unwrap();
        let (restored, restored_sources) = restore_modules_zip(&mods_dir, &bytes).unwrap();
        assert_eq!(restored, 1);
        assert_eq!(
            std::fs::read(mods_dir.join("SheoMus.py")).unwrap(),
            b"# sheomus\n"
        );
        assert!(!mods_dir.join("SheoMus_467181358.py").exists());
        assert_eq!(
            restored_sources.get("SheoMus").map(String::as_str),
            Some("https://example.com/SheoMus.py")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_backup_is_zip_with_db_and_mods() {
        let root = temp_dir("all");
        let mods_dir = crate::heroku_mods::modules_dir(&root);
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("Nick.py"), b"# nick\n").unwrap();
        let mut snapshot = BTreeMap::new();
        snapshot.insert("demo.key".to_string(), json!("value"));
        let mut sources = BTreeMap::new();
        sources.insert("Nick".to_string(), "https://example.com/Nick.py".to_string());

        let (bytes, _) = build_all_archive(&mods_dir, 467181358, &sources, &snapshot).unwrap();
        assert_eq!(backup_filename(BackupKind::All).rsplit('.').next(), Some("backup"));
        let entries = zip_entries(&bytes).unwrap();
        let mut names: Vec<&str> = entries.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, vec!["db.json", "mods.zip"]);
        let db: Value = serde_json::from_slice(entries.get("db.json").unwrap()).unwrap();
        assert_eq!(db.get("demo.key"), Some(&json!("value")));
        let inner = zip_entries(entries.get("mods.zip").unwrap()).unwrap();
        assert!(inner.contains_key("db_mods.json"));
        assert!(inner.contains_key("Nick_467181358.py"));

        let store = std::sync::Mutex::new(hetor_core::Store::load(root.join("store.json")));
        let store_count = restore_store_json(&store, entries.get("db.json").unwrap()).unwrap();
        assert_eq!(store_count, 1);
        {
            let store = store.lock().unwrap();
            assert_eq!(store.get::<String>("demo.key").as_deref(), Some("value"));
        }
        std::fs::remove_file(mods_dir.join("Nick.py")).unwrap();
        let (mod_count, restored_sources) =
            restore_modules_zip(&mods_dir, entries.get("mods.zip").unwrap()).unwrap();
        assert_eq!(mod_count, 1);
        assert_eq!(
            restored_sources.get("Nick").map(String::as_str),
            Some("https://example.com/Nick.py")
        );
        assert_eq!(std::fs::read(mods_dir.join("Nick.py")).unwrap(), b"# nick\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn heroku_database_is_imported() {
        let root = temp_dir("heroku-db");
        let store = std::sync::Mutex::new(hetor_core::Store::load(root.join("store.json")));
        {
            let mut guard = store.lock().unwrap();
            guard.set("security.owners", &vec![json!(1)]).unwrap();
        }
        let db = json!({
            "heroku.security": {"owner": [77646148, 33955752], "all_users": [33955752]},
            "heroku.main": {
                "command_prefix": "&",
                "command_prefixes": {"1": ["!"]},
                "nonickusers": [857940992]
            },
            "heroku.inline": {"custom_bot": "bot"},
            "LoaderMod": {"loaded_modules": {"SheoMusMod": "https://example.com/SheoMus.py"}},
            "CoreMod": {"__config__": {"rich_mode": false, "allow_nonstandart_prefixes": false}},
            "SheoMus": {"allowed_chats": ["-1001"], "emojis_enabled": true}
        });
        let raw = serde_json::to_vec(&db).unwrap();
        let count = restore_store_json(&store, &raw).unwrap();
        assert!(count >= 4);
        let guard = store.lock().unwrap();
        let owners: Vec<Value> = guard.get("security.owners").unwrap();
        assert!(owners.contains(&json!(1)));
        assert!(owners.contains(&json!(77646148)));
        assert!(owners.contains(&json!(33955752)));
        assert_eq!(guard.get::<String>("settings.prefix").as_deref(), Some("&"));
        assert_eq!(
            guard.get::<Vec<i64>>("settings.nonick_users"),
            Some(vec![857940992])
        );
        let chats: Vec<String> = guard.get("hmod.SheoMus.SheoMus.allowed_chats").unwrap();
        assert_eq!(chats, vec!["-1001".to_string()]);
        assert!(guard.get::<bool>("hmod.SheoMus.SheoMus.emojis_enabled").unwrap());
        assert!(guard.get::<Value>("heroku.inline").is_none());
        assert!(guard.get::<Value>("hmod.heroku.inline").is_none());
        let sources: BTreeMap<String, String> = guard.get("loader.sources").unwrap();
        assert_eq!(
            sources.get("SheoMusMod").map(String::as_str),
            Some("https://example.com/SheoMus.py")
        );
        drop(guard);
        let _ = std::fs::remove_dir_all(&root);
    }
}
