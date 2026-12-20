pub mod ai;
pub mod backup;
pub mod cfg;
pub mod config_mod;
pub mod help;
pub mod info;
pub mod inline;
pub mod lang;
pub mod loader;
pub mod nonick;
pub mod ping;
pub mod security;
pub mod settings;
pub mod test_mod;
pub mod translate;

use std::sync::Arc;

use crate::registry::Registry;

/// Registers every built-in module (Heroku module set).
pub fn register_all(registry: &mut Registry) -> anyhow::Result<()> {
    registry.register(Arc::new(help::HelpModule))?;
    registry.register(Arc::new(info::InfoModule))?;
    registry.register(Arc::new(settings::SettingsModule))?;
    registry.register(Arc::new(loader::LoaderModule))?;
    registry.register(Arc::new(nonick::HerokuSettingsModule))?;
    registry.register(Arc::new(security::SecurityModule))?;
    registry.register(Arc::new(backup::BackupModule))?;
    registry.register(Arc::new(config_mod::ConfigModule))?;
    registry.register(Arc::new(lang::TranslationsModule))?;
    registry.register(Arc::new(translate::TranslateModule))?;
    registry.register(Arc::new(inline::InlineStuffModule))?;
    registry.register(Arc::new(ai::AiModule))?;
    registry.register(Arc::new(test_mod::TestModule))?;
    Ok(())
}
