use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use hetor_core::{Lang, Permission};
use hetor_tl::PeerRef;
use hetor_ui::Page;

use crate::runtime::AccountRuntime;

/// Declaration of a single chat command.
#[derive(Clone, Debug)]
pub struct CommandDef {
    /// Canonical command name (lowercase, without prefix).
    pub name: &'static str,
    /// Additional names that resolve to this command.
    pub aliases: &'static [&'static str],
    /// Who may execute the command.
    pub permission: Permission,
    /// i18n key with the command description.
    pub description_key: &'static str,
    /// Optional usage hint like `<key> <value>`.
    pub usage: Option<&'static str>,
}

impl CommandDef {
    pub fn new(name: &'static str, description_key: &'static str) -> Self {
        Self {
            name,
            aliases: &[],
            permission: Permission::Owner,
            description_key,
            usage: None,
        }
    }

    pub fn aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    pub fn permission(mut self, permission: Permission) -> Self {
        self.permission = permission;
        self
    }

    pub fn usage(mut self, usage: &'static str) -> Self {
        self.usage = Some(usage);
        self
    }
}

/// Everything a module needs while handling a command.
#[derive(Clone)]
pub struct CommandContext {
    pub account: Arc<AccountRuntime>,
    pub registry: Arc<Registry>,
    pub command: &'static str,
    pub invoked_as: String,
    pub args: String,
    pub raw_text: String,
    pub peer: PeerRef,
    pub chat_id: i64,
    pub message_id: i32,
    pub reply_to: Option<i32>,
    pub sender_id: i64,
    pub is_private: bool,
    pub outgoing: bool,
    /// Forum topic root id when the command came from a topic.
    pub topic_id: Option<i32>,
    pub lang: Lang,
    /// Pattern from `| grep <text>` when the Grep setting is enabled.
    pub grep: Option<String>,
}

impl CommandContext {
    /// First whitespace-delimited argument.
    pub fn first_arg(&self) -> Option<&str> {
        self.args.split_whitespace().next()
    }

    /// Everything after the first argument (trimmed).
    pub fn rest_after_first(&self) -> &str {
        let trimmed = self.args.trim_start();
        match trimmed.find(char::is_whitespace) {
            Some(index) => trimmed[index..].trim(),
            None => "",
        }
    }

    pub fn arg_list(&self) -> Vec<&str> {
        self.args.split_whitespace().collect()
    }

    /// Reply target for sending into the same forum topic (or replying to the command message).
    pub fn reply_target(&self) -> Option<i32> {
        self.topic_id
            .or_else(|| if self.message_id > 0 { Some(self.message_id) } else { None })
    }

    /// Sends a rich reply into the chat where the command came from.
    pub async fn reply_page(&self, page: Page) -> anyhow::Result<()> {
        self.account.reply_page(self, page).await
    }

    /// Sends a plain-text reply.
    pub async fn reply_text(&self, text: impl Into<String>) -> anyhow::Result<()> {
        self.account.reply_text(self, text.into()).await
    }

    /// Sends an HTML-formatted reply (the text is trusted markup produced by the caller).
    pub async fn reply_rich_html(&self, html: impl Into<String>, fallback: impl Into<String>) -> anyhow::Result<()> {
        self.account.reply_rich_html(self, html.into(), fallback.into()).await
    }

    /// Fetches the message this command replies to (when any).
    pub async fn reply_message(&self) -> Option<grammers_client::message::Message> {
        let reply_to = self.reply_to?;
        self.account.fetch_message(self.peer, reply_to).await
    }

    /// Returns the replied message author when it is a user.
    pub async fn reply_sender_info(&self) -> Option<hetor_tl::UserInfo> {
        let message = self.reply_message().await?;
        hetor_tl::message_sender_info(&message)
    }

    /// Downloads a file attached to the replied message as `(file_name, bytes)`.
    pub async fn reply_file(&self) -> anyhow::Result<Option<(String, Vec<u8>)>> {
        let Some(message) = self.reply_message().await else {
            return Ok(None);
        };
        self.account.download_media_bytes(&message).await
    }
}

/// A feature module that provides commands (and, in the future, watchers).
#[async_trait]
pub trait Module: Send + Sync {
    /// Unique module id, lowercase.
    fn name(&self) -> &'static str;

    /// i18n key with the module description.
    fn description_key(&self) -> &'static str;

    /// Commands exposed by the module.
    fn commands(&self) -> Vec<CommandDef> {
        Vec::new()
    }

    /// Handles a command invocation. Default is a no-op.
    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let _ = ctx;
        Ok(())
    }
}

/// A command bound to the module that implements it.
pub struct RegisteredCommand {
    pub def: CommandDef,
    pub module: Arc<dyn Module>,
}

/// All modules and commands known to the userbot.
#[derive(Default)]
pub struct Registry {
    modules: Vec<Arc<dyn Module>>,
    commands: HashMap<&'static str, Arc<RegisteredCommand>>,
    canonical: Vec<Arc<RegisteredCommand>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, module: Arc<dyn Module>) -> anyhow::Result<()> {
        if self.modules.iter().any(|existing| existing.name() == module.name()) {
            anyhow::bail!("module `{}` is already registered", module.name());
        }
        for def in module.commands() {
            if def.name != def.name.to_lowercase() {
                anyhow::bail!("command `{}` must be lowercase", def.name);
            }
            if self.commands.contains_key(def.name) {
                anyhow::bail!("command `{}` is already registered", def.name);
            }
            let entry = Arc::new(RegisteredCommand {
                def: def.clone(),
                module: Arc::clone(&module),
            });
            self.commands.insert(def.name, Arc::clone(&entry));
            for alias in def.aliases {
                if self.commands.contains_key(alias) {
                    tracing::warn!("alias `{alias}` is already taken, skipping");
                    continue;
                }
                self.commands.insert(alias, Arc::clone(&entry));
            }
            self.canonical.push(entry);
        }
        self.modules.push(module);
        Ok(())
    }

    pub fn modules(&self) -> &[Arc<dyn Module>] {
        &self.modules
    }

    pub fn find(&self, name: &str) -> Option<Arc<RegisteredCommand>> {
        self.commands.get(name).cloned()
    }

    /// Commands by canonical name (aliases are excluded).
    pub fn canonical_commands(&self) -> &[Arc<RegisteredCommand>] {
        &self.canonical
    }

    pub fn module_by_name(&self, name: &str) -> Option<Arc<dyn Module>> {
        self.modules
            .iter()
            .find(|module| module.name() == name)
            .cloned()
    }

    pub fn commands_of(&self, module_name: &str) -> Vec<Arc<RegisteredCommand>> {
        self.canonical
            .iter()
            .filter(|command| command.module.name() == module_name)
            .cloned()
            .collect()
    }
}
