use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::{Block, Button, Page};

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
            CommandDef::new("helphide", "cmd.helphide.desc")
                .permission(Permission::Owner)
                .usage("<модуль…>"),
            CommandDef::new("support", "cmd.support.desc").permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "helphide" => self.helphide(ctx).await,
            "support" => self.support(ctx).await,
            _ => self.help(ctx).await,
        }
    }
}

impl HelpModule {
    async fn support(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.info, t(lang, "help.support_title")))
            .p(t(lang, "help.support_text"))
            .buttons(vec![vec![
                Button::url("GitHub", "https://github.com/annreya/SheoUB"),
                Button::url(t(lang, "help.support_issues"), "https://github.com/annreya/SheoUB/issues"),
            ]]);
        ctx.reply_page(page).await
    }

    async fn helphide(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        if args.is_empty() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "help.hidden_title")))
                .p(tf(lang, "help.helphide_usage", &[("prefix", &prefix)]));
            return ctx.reply_page(page).await;
        }

        let mut hidden_list: Vec<String> = Vec::new();
        let mut shown_list: Vec<String> = Vec::new();
        let mut not_found: Vec<String> = Vec::new();
        {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut hidden: Vec<String> = store.get("help.hidden").unwrap_or_default();
            for arg in args {
                let name = arg.to_lowercase();
                match ctx.registry.module_by_name(&name) {
                    Some(module) => {
                        let canonical = module.name().to_string();
                        if hidden.iter().any(|item| item == &canonical) {
                            hidden.retain(|item| item != &canonical);
                            shown_list.push(canonical);
                        } else {
                            hidden.push(canonical.clone());
                            hidden_list.push(canonical);
                        }
                    }
                    None => not_found.push(arg.to_string()),
                }
            }
            store.set("help.hidden", &hidden)?;
            store.save()?;
        }

        let mut lines = Vec::new();
        if !hidden_list.is_empty() {
            lines.push(tf(lang, "help.hidden_now", &[("list", &hidden_list.join(", "))]));
        }
        if !shown_list.is_empty() {
            lines.push(tf(lang, "help.shown_now", &[("list", &shown_list.join(", "))]));
        }
        if !not_found.is_empty() {
            lines.push(tf(lang, "help.unknown_modules", &[("list", &not_found.join(", "))]));
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "help.hidden_title")))
            .list(lines);
        ctx.reply_page(page).await
    }

    async fn help(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let main_prefix = prefix.chars().next().unwrap_or('.');

        let tokens: Vec<&str> = ctx.args.split_whitespace().collect();
        let force = tokens
            .iter()
            .any(|token| matches!(*token, "-f" | "-c" | "-l"));
        let mut query = tokens
            .iter()
            .filter(|token| !matches!(**token, "-f" | "-c" | "-l"))
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        query = query
            .trim_start_matches(|c: char| c == '.' || c == '/')
            .to_string();
        let lower_prefix = prefix.to_lowercase();
        if !lower_prefix.is_empty() {
            if let Some(rest) = query.strip_prefix(&lower_prefix) {
                query = rest.trim_start().to_string();
            }
        }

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

        let hidden = ctx.account.hidden_modules();
        let mut page = Page::new()
            .h1(format!("{} SheoUB — {}", theme.brand, t(lang, "help.title")))
            .p(tf(lang, "help.intro", &[("prefix", &prefix)]));

        for module in ctx.registry.modules() {
            if !force && hidden.iter().any(|name| name == module.name()) {
                continue;
            }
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
