use async_trait::async_trait;
use sheo_core::util::format_duration;
use sheo_core::{Permission, t};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct InfoModule;

#[async_trait]
impl Module for InfoModule {
    fn name(&self) -> &'static str {
        "info"
    }

    fn description_key(&self) -> &'static str {
        "module.info.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("info", "cmd.info.desc")
                .aliases(&["about", "infocmd"])
                .permission(Permission::Everyone),
            CommandDef::new("id", "cmd.id.desc").permission(Permission::Everyone),
            CommandDef::new("ubinfo", "cmd.ubinfo.desc").permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        match ctx.command {
            "ubinfo" => {
                let page = Page::new()
                    .h2(format!("{} SheoUB", theme.brand))
                    .p(t(lang, "info.ubinfo_text"))
                    .list(vec![
                        t(lang, "info.ubinfo_feature_rich"),
                        t(lang, "info.ubinfo_feature_modules"),
                        t(lang, "info.ubinfo_feature_i18n"),
                        t(lang, "info.ubinfo_feature_plugins"),
                    ])
                    .buttons(vec![vec![sheo_ui::Button::url(
                        "GitHub",
                        "https://github.com/annreya/SheoUB",
                    )]])
                    .footer(format!("v{}", env!("CARGO_PKG_VERSION")));
                ctx.reply_page(page).await
            }
            "info" => {
                let account = &ctx.account;
                let username = account
                    .user
                    .username
                    .as_deref()
                    .map(|name| format!("@{name}"))
                    .unwrap_or_else(|| "вЂ”".to_string());
                let rows = vec![
                    vec![t(lang, "info.version"), env!("CARGO_PKG_VERSION").to_string()],
                    vec![
                        t(lang, "info.account"),
                        format!("{} ({})", account.user.full_name(), account.id),
                    ],
                    vec![t(lang, "info.username"), username],
                    vec![t(lang, "info.language"), lang.code().to_string()],
                    vec![t(lang, "info.prefix"), account.prefix()],
                    vec![
                        t(lang, "info.modules"),
                        account.registry.modules().len().to_string(),
                    ],
                    vec![
                        t(lang, "info.commands"),
                        account.registry.canonical_commands().len().to_string(),
                    ],
                    vec![
                        t(lang, "info.uptime"),
                        format_duration(account.uptime().as_secs()),
                    ],
                    vec![
                        t(lang, "info.platform"),
                        format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
                    ],
                ];
                let page = Page::new()
                    .h2(format!("{} SheoUB", theme.brand))
                    .p(t(lang, "info.title"))
                    .table(
                        vec![t(lang, "info.field"), t(lang, "info.value")],
                        rows,
                    )
                    .footer("https://github.com/annreya/SheoUB");
                ctx.reply_page(page).await
            }
            "id" => {
                let chat_kind = if ctx.is_private {
                    t(lang, "id.private")
                } else {
                    t(lang, "id.group")
                };
                let mut rows = vec![
                    vec![t(lang, "id.chat_id"), ctx.chat_id.to_string()],
                    vec![t(lang, "id.chat_type"), chat_kind],
                    vec![t(lang, "id.sender_id"), ctx.sender_id.to_string()],
                    vec![t(lang, "id.message_id"), ctx.message_id.to_string()],
                ];
                if let Some(reply) = ctx.reply_to {
                    rows.push(vec![t(lang, "id.reply_to"), reply.to_string()]);
                }
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.info, t(lang, "id.title")))
                    .table(vec![t(lang, "id.field"), t(lang, "id.value")], rows);
                ctx.reply_page(page).await
            }
            _ => Ok(()),
        }
    }
}

