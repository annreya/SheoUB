use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::{Button, Page};

use crate::registry::{CommandContext, CommandDef, Module};

pub struct QuickstartModule;

#[async_trait]
impl Module for QuickstartModule {
    fn name(&self) -> &'static str {
        "quickstart"
    }

    fn description_key(&self) -> &'static str {
        "module.quickstart.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("start", "cmd.start.desc")
                .aliases(&["quickstart", "welcome"])
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let prefix = ctx.account.prefix();
        let name = ctx.account.user.full_name();

        let page = Page::new()
            .h1(format!("{} SheoUB", theme.brand))
            .p(tf(lang, "quickstart.greeting", &[("name", &name)]))
            .p(t(lang, "quickstart.summary"))
            .divider()
            .h3(t(lang, "quickstart.steps_title"))
            .checklist(vec![
                (true, tf(lang, "quickstart.step_account", &[("id", &ctx.account.id.to_string())])),
                (false, tf(lang, "quickstart.step_lang", &[("prefix", &prefix)])),
                (false, tf(lang, "quickstart.step_prefix", &[("prefix", &prefix)])),
                (false, tf(lang, "quickstart.step_inline", &[("prefix", &prefix)])),
                (false, tf(lang, "quickstart.step_help", &[("prefix", &prefix)])),
            ])
            .details(
                t(lang, "quickstart.features_title"),
                false,
                vec![sheo_ui::Block::List {
                    ordered: false,
                    items: vec![
                        t(lang, "quickstart.feature_rich"),
                        t(lang, "quickstart.feature_modules"),
                        t(lang, "quickstart.feature_i18n"),
                        t(lang, "quickstart.feature_plugins"),
                    ],
                }],
            )
            .buttons(vec![vec![
                Button::url("GitHub", "https://github.com/annreya/SheoUB"),
                Button::copy(t(lang, "quickstart.copy_prefix"), prefix.clone()),
            ]])
            .footer("SheoUB");
        ctx.reply_page(page).await
    }
}
