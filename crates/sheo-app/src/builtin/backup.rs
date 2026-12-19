use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::json;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct BackupModule;

#[async_trait]
impl Module for BackupModule {
    fn name(&self) -> &'static str {
        "backup"
    }

    fn description_key(&self) -> &'static str {
        "module.backup.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![CommandDef::new("backup", "cmd.backup.desc").permission(Permission::Owner)]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let account = &ctx.account;

        let config_snapshot = account
            .config
            .read()
            .ok()
            .and_then(|cfg| serde_json::to_value(&*cfg).ok())
            .unwrap_or_default();
        let store_snapshot = account
            .store
            .lock()
            .ok()
            .and_then(|store| serde_json::to_value(store.snapshot()).ok())
            .unwrap_or_default();

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let payload = json!({
            "format": 1,
            "plugin": "sheo-backup",
            "version": env!("CARGO_PKG_VERSION"),
            "created_at": timestamp,
            "account_id": account.id,
            "config": config_snapshot,
            "store": store_snapshot,
        });
        let bytes = serde_json::to_vec_pretty(&payload)?;
        let path = account
            .paths
            .root
            .join("backups")
            .join(format!("backup-{timestamp}.json"));

        match sheo_core::util::atomic_write(&path, &bytes) {
            Ok(()) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "backup.title")))
                    .p(tf(
                        lang,
                        "backup.saved",
                        &[
                            ("path", &path.display().to_string()),
                            ("size", &bytes.len().to_string()),
                        ],
                    ))
                    .divider()
                    .p(t(lang, "backup.note"));
                ctx.reply_page(page).await
            }
            Err(err) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "backup.title")))
                    .p(tf(lang, "backup.failed", &[("error", &err.to_string())]));
                ctx.reply_page(page).await
            }
        }
    }
}
