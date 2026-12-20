pub mod accounts;
pub mod ai;
pub mod backup;
pub mod calc;
pub mod cfg;
pub mod config_mod;
pub mod help;
pub mod info;
pub mod inline;
pub mod lang;
pub mod loader;
pub mod nonick;
pub mod ping;
pub mod plugins;
pub mod quickstart;
pub mod ratelimit;
pub mod security;
pub mod settings;
pub mod test_mod;
pub mod translate;
pub mod updater;

use std::sync::Arc;

use crate::registry::Registry;

/// Registers every built-in module.
pub fn register_all(registry: &mut Registry) -> anyhow::Result<()> {
    registry.register(Arc::new(help::HelpModule))?;
    registry.register(Arc::new(ping::PingModule))?;
    registry.register(Arc::new(info::InfoModule))?;
    registry.register(Arc::new(settings::SettingsModule))?;
    registry.register(Arc::new(lang::LangModule))?;
    registry.register(Arc::new(loader::LoaderModule))?;
    registry.register(Arc::new(nonick::NoNickModule))?;
    registry.register(Arc::new(security::SecurityModule))?;
    registry.register(Arc::new(backup::BackupModule))?;
    registry.register(Arc::new(config_mod::ConfigModule))?;
    registry.register(Arc::new(accounts::AccountsModule))?;
    registry.register(Arc::new(translate::TranslateModule))?;
    registry.register(Arc::new(ratelimit::RateLimitModule))?;
    registry.register(Arc::new(calc::CalcModule))?;
    registry.register(Arc::new(plugins::PluginsModule))?;
    registry.register(Arc::new(quickstart::QuickstartModule))?;
    registry.register(Arc::new(updater::UpdaterModule))?;
    registry.register(Arc::new(inline::InlineModule))?;
    registry.register(Arc::new(ai::AiModule))?;
    registry.register(Arc::new(test_mod::TestModule))?;
    Ok(())
}
