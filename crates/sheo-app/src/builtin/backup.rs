//! Backups: full (`backup`), store only (`backupdb`), plugins (`backupmods`),
//! restoring and periodic automatic backups (`set_backup_period`).
//!
//! Files are written into `<data>/backups/` of the account.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;
use tracing::{info, warn};

use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

pub struct BackupModule;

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
            "backupall" => self.backup(ctx).await,
            "backupdb" => self.backup_db(ctx).await,
            "restoredb" | "restoreall" => self.restore_store_command(ctx).await,
            "backupmods" => self.backup_mods(ctx).await,
            "restoremods" => self.restore_mods_command(ctx).await,
            "set_backup_period" => self.set_period(ctx).await,
            _ => Ok(()),
        }
    }
}

impl BackupModule {
    async fn backup(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let path = match write_all_backup(&ctx.account) {
            Ok((path, _)) => path,
            Err(err) => return self.failed(ctx, &err).await,
        };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
            .p(tf(
                lang,
                "backup.saved",
                &[
                    ("path", &path.display().to_string()),
                    ("size", &size.to_string()),
                ],
            ))
            .divider()
            .p(t(lang, "backup.note"));
        ctx.reply_page(page).await
    }

    async fn backup_db(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let (path, count) = match write_db_backup(&ctx.account) {
            Ok(result) => result,
            Err(err) => return self.failed(ctx, &err).await,
        };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
            .p(tf(
                lang,
                "backup.db_saved",
                &[
                    ("path", &path.display().to_string()),
                    ("count", &count.to_string()),
                    ("size", &size.to_string()),
                ],
            ));
        ctx.reply_page(page).await
    }

    /// Path for restore: explicit argument, or a backup file attached to the replied message.
    async fn resolve_restore_path(&self, ctx: &CommandContext) -> Option<PathBuf> {
        if let Some(raw) = ctx.first_arg() {
            return resolve_path(&ctx.account, Some(raw));
        }
        if ctx.reply_to.is_some() {
            match ctx.reply_file().await {
                Ok(Some((name, bytes))) => {
                    let dir = backups_dir(&ctx.account);
                    let safe: String = name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    let file_name = if safe.to_ascii_lowercase().ends_with(".json") {
                        safe
                    } else {
                        format!("{safe}.json")
                    };
                    let target = dir.join(format!("reply-{}-{file_name}", now_secs()));
                    if let Err(err) = std::fs::write(&target, &bytes) {
                        warn!("cannot save replied backup file: {err}");
                        return None;
                    }
                    return Some(target);
                }
                Ok(None) => {}
                Err(err) => warn!("cannot download replied backup file: {err}"),
            }
        }
        resolve_path(&ctx.account, None)
    }

    async fn restore_store_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(path) = self.resolve_restore_path(ctx).await else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.no_backups"));
            return ctx.reply_page(page).await;
        };
        match restore_store(&ctx.account, &path) {
            Ok(count) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(tf(
                        lang,
                        "backup.restored",
                        &[
                            ("path", &path.display().to_string()),
                            ("count", &count.to_string()),
                        ],
                    ));
                ctx.reply_page(page).await
            }
            Err(err) => self.restore_failed(ctx, &err).await,
        }
    }

    async fn backup_mods(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let (path, count) = match write_mods_backup(&ctx.account) {
            Ok(result) => result,
            Err(err) => return self.failed(ctx, &err).await,
        };
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
            .p(tf(
                lang,
                "backup.mods_saved",
                &[
                    ("path", &path.display().to_string()),
                    ("count", &count.to_string()),
                    ("size", &size.to_string()),
                ],
            ));
        ctx.reply_page(page).await
    }

    async fn restore_mods_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(path) = self.resolve_restore_path(ctx).await else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "backup.title")))
                .p(t(lang, "backup.no_backups"));
            return ctx.reply_page(page).await;
        };
        match restore_mods(&ctx.account, &path) {
            Ok(count) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(tf(
                        lang,
                        "backup.mods_restored",
                        &[
                            ("path", &path.display().to_string()),
                            ("count", &count.to_string()),
                        ],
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn backups_dir(account: &AccountRuntime) -> PathBuf {
    let dir = account.paths.root.join("backups");
    let _ = std::fs::create_dir_all(&dir);
    let _ = sheo_core::util::tighten_dir(&dir);
    dir
}

fn store_snapshot(account: &AccountRuntime) -> anyhow::Result<BTreeMap<String, Value>> {
    let store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    Ok(store.snapshot().clone())
}

/// Writes the whole store into `backups/db-backup-<ts>.json`.
pub fn write_db_backup(account: &AccountRuntime) -> anyhow::Result<(PathBuf, usize)> {
    let snapshot = store_snapshot(account)?;
    let count = snapshot.len();
    let bytes = serde_json::to_vec_pretty(&snapshot)?;
    let path = backups_dir(account).join(format!("db-backup-{}.json", now_secs()));
    sheo_core::util::atomic_write(&path, &bytes)?;
    Ok((path, count))
}

/// Writes config + store into `backups/backup-<ts>.json`.
pub fn write_all_backup(account: &AccountRuntime) -> anyhow::Result<(PathBuf, usize)> {
    let snapshot = store_snapshot(account)?;
    let count = snapshot.len();
    let config_snapshot = account
        .config
        .read()
        .ok()
        .and_then(|cfg| serde_json::to_value(&*cfg).ok())
        .unwrap_or_default();
    let ts = now_secs();
    let payload = json!({
        "format": 1,
        "plugin": "sheo-backup",
        "version": env!("CARGO_PKG_VERSION"),
        "created_at": ts,
        "account_id": account.id,
        "config": config_snapshot,
        "store": snapshot,
    });
    let bytes = serde_json::to_vec_pretty(&payload)?;
    let path = backups_dir(account).join(format!("backup-{ts}.json"));
    sheo_core::util::atomic_write(&path, &bytes)?;
    Ok((path, count))
}

/// Archives plugin files into `backups/mods-<ts>.json` (base64 file map).
pub fn write_mods_backup(account: &AccountRuntime) -> anyhow::Result<(PathBuf, usize)> {
    let root = account.paths.plugins();
    let mut files = serde_json::Map::new();
    let mut count = 0usize;
    collect_files(&root, &root, &mut files, &mut count)?;
    let payload = json!({
        "format": "sheo-mods-1",
        "created_at": now_secs(),
        "files": Value::Object(files),
    });
    let bytes = serde_json::to_vec(&payload)?;
    let path = backups_dir(account).join(format!("mods-{}.json", now_secs()));
    sheo_core::util::atomic_write(&path, &bytes)?;
    Ok((path, count))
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

/// Restores the store from a db backup or from the `store` field of a full backup.
pub fn restore_store(account: &AccountRuntime, path: &Path) -> anyhow::Result<usize> {
    let raw = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&raw)?;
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

/// Restores plugin files from a `sheo-mods-1` archive.
pub fn restore_mods(account: &AccountRuntime, path: &Path) -> anyhow::Result<usize> {
    let raw = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&raw)?;
    if value.get("format").and_then(Value::as_str) != Some("sheo-mods-1") {
        anyhow::bail!("this is not a modules backup");
    }
    let files = value
        .get("files")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let root = account.paths.plugins();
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
        sheo_core::util::atomic_write(&target, &bytes)?;
        count += 1;
    }
    Ok(count)
}

/// Resolves a user supplied path: as-is, then relative to the backups directory,
/// falling back to the newest backup file.
fn resolve_path(account: &AccountRuntime, raw: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = raw {
        let direct = PathBuf::from(raw);
        if direct.is_file() {
            return Some(direct);
        }
        let relative = backups_dir(account).join(raw);
        if relative.is_file() {
            return Some(relative);
        }
        return None;
    }
    let dir = backups_dir(account);
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
            continue;
        };
        if best.as_ref().map(|(time, _)| modified > *time).unwrap_or(true) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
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
            match write_all_backup(&account) {
                Ok((path, _)) => {
                    info!("periodic backup saved: {}", path.display());
                    if let Ok(mut store) = account.store.lock() {
                        let _ = store.set("backup.last_ts", &now);
                        let _ = store.save();
                    }
                }
                Err(err) => warn!("periodic backup failed: {err:#}"),
            }
        }
    });
}
