use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::{Block, Page};

use crate::registry::{CommandContext, CommandDef, Module};

pub struct HelpModule;

#[async_trait]
impl Module for HelpModule {
    fn name(&self) -> &'static str {
        "help"
    }

    fn description_key(&self) -> &'static str {
        "module.help.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("help", "cmd.help.desc")
                .aliases(&["h", "commands"])
                .permission(Permission::Everyone)
                .usage("<команда>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let main_prefix = prefix.chars().next().unwrap_or('.');

        let query = ctx
            .args
            .trim()
            .trim_start_matches(|c: char| c == '.' || c == '/')
            .to_lowercase();

        if !query.is_empty() {
            // `help <module>` shows everything the module can do.
            if let Some(module) = ctx.registry.module_by_name(&query) {
                let commands = ctx.registry.commands_of(module.name());
                let mut page = Page::new()
                    .h2(format!(
                        "{} {} — {}",
                        theme.icons.module,
                        module.name(),
                        t(lang, module.description_key())
                    ))
                    .p(t(lang, module.description_key()));
                if commands.is_empty() {
                    page = page.p(t(lang, "help.no_commands"));
                } else {
                    let mut items = Vec::new();
                    for command in commands {
                        let usage = command
                            .def
                            .usage
                            .map(|u| format!(" {u}"))
                            .unwrap_or_default();
                        items.push(format!(
                            "{main_prefix}{}{usage} — {}",
                            command.def.name,
                            t(lang, command.def.description_key)
                        ));
                    }
                    page = page
                        .p(t(lang, "help.module_commands"))
                        .list(items);
                }
                return ctx.reply_page(page).await;
            }

            let Some(command) = ctx.registry.find(&query) else {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.warn, t(lang, "help.not_found_title")))
                    .p(tf(lang, "help.not_found", &[("name", &query)]));
                return ctx.reply_page(page).await;
            };

            let mut rows = vec![
                vec![
                    t(lang, "help.module"),
                    command.module.name().to_string(),
                ],
                vec![
                    t(lang, "help.permission"),
                    t(lang, &format!("perm.{}", command.def.permission.label())),
                ],
            ];
            if let Some(usage) = command.def.usage {
                rows.push(vec![t(lang, "help.usage"), format!("{main_prefix}{} {usage}", command.def.name)]);
            }
            if !command.def.aliases.is_empty() {
                let aliases = command
                    .def
                    .aliases
                    .iter()
                    .map(|alias| format!("{main_prefix}{alias}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                rows.push(vec![t(lang, "help.aliases"), aliases]);
            }

            let mut page = Page::new()
                .h2(format!("{} {main_prefix}{}", theme.icons.command, command.def.name))
                .p(t(lang, command.def.description_key))
                .table(vec![t(lang, "help.field"), t(lang, "help.value")], rows);

            let module_commands = ctx.registry.commands_of(command.module.name());
            if module_commands.len() > 1 {
                let mut items = Vec::new();
                for other in module_commands {
                    if other.def.name == command.def.name {
                        continue;
                    }
                    items.push(format!(
                        "{main_prefix}{} — {}",
                        other.def.name,
                        t(lang, other.def.description_key)
                    ));
                }
                if !items.is_empty() {
                    page = page.details(
                        format!("{} {}", theme.icons.module, command.module.name()),
                        false,
                        vec![Block::List { ordered: false, items }],
                    );
                }
            }
            return ctx.reply_page(page).await;
        }

        let mut page = Page::new()
            .h1(format!("{} SheoUB — {}", theme.brand, t(lang, "help.title")))
            .p(tf(lang, "help.intro", &[("prefix", &prefix)]));

        for module in ctx.registry.modules() {
            let commands = ctx.registry.commands_of(module.name());
            if commands.is_empty() {
                continue;
            }
            let mut items = Vec::new();
            for command in commands {
                let usage = command
                    .def
                    .usage
                    .map(|u| format!(" {u}"))
                    .unwrap_or_default();
                items.push(format!(
                    "{main_prefix}{}{usage} — {}",
                    command.def.name,
                    t(lang, command.def.description_key)
                ));
            }
            page = page.details(
                format!(
                    "{} {} — {}",
                    theme.icons.module,
                    module.name(),
                    t(lang, module.description_key())
                ),
                false,
                vec![Block::List { ordered: false, items }],
            );
        }

        page = page
            .divider()
            .footer(tf(lang, "help.footer", &[("prefix", &prefix)]));

        ctx.reply_page(page).await
    }
}
