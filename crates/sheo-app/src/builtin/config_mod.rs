use async_trait::async_trait;
use sheo_core::Permission;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct ConfigModule;

#[async_trait]
impl Module for ConfigModule {
    fn name(&self) -> &'static str {
        "config"
    }

    fn description_key(&self) -> &'static str {
        "module.config.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("config", "cmd.config.desc")
                .aliases(&["cfg", "fcfg", "configcmd"])
                .permission(Permission::Owner)
                .usage("[модуль] [параметр] [значение]"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        crate::builtin::cfg::run_command(ctx).await
    }
}
