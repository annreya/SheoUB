use async_trait::async_trait;
use hetor_core::Permission;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct ConfigModule;

#[async_trait]
impl Module for ConfigModule {
    fn name(&self) -> &'static str {
        "config"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_config._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("config", "hk.heroku_config._cmd_doc_config")
                .aliases(&["cfg", "fcfg"])
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        crate::builtin::cfg::run_command(ctx).await
    }
}
