use async_trait::async_trait;
use sheo_core::{Lang, Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct LangModule;

#[async_trait]
impl Module for LangModule {
    fn name(&self) -> &'static str {
        "lang"
    }

    fn description_key(&self) -> &'static str {
        "module.lang.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("lang", "cmd.lang.desc")
                .aliases(&["language", "setlang"])
                .permission(Permission::Owner)
                .usage("<ru|en>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let arg = ctx.first_arg().map(|s| s.to_lowercase());

        match arg.as_deref() {
            None => {
                let rows = Lang::all()
                    .iter()
                    .map(|item| {
                        vec![
                            item.code().to_string(),
                            item.label().to_string(),
                            if *item == lang {
                                theme.icons.ok.clone()
                            } else {
                                String::new()
                            },
                        ]
                    })
                    .collect::<Vec<_>>();
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.info, t(lang, "lang.title")))
                    .p(tf(lang, "lang.current", &[("lang", lang.label())]))
                    .table(
                        vec![
                            t(lang, "lang.code"),
                            t(lang, "lang.name"),
                            t(lang, "lang.active"),
                        ],
                        rows,
                    );
                ctx.reply_page(page).await
            }
            Some(code) => {
                let Some(new_lang) = Lang::all().into_iter().find(|l| l.code() == code) else {
                    let page = Page::new()
                        .h2(format!("{} {}", theme.icons.warn, t(lang, "lang.title")))
                        .p(t(lang, "lang.unknown"));
                    return ctx.reply_page(page).await;
                };
                {
                    let mut store = ctx
                        .account
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
                    store.set("settings.lang", &new_lang.code())?;
                    store.save()?;
                }
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(new_lang, "lang.changed_title")))
                    .p(t(new_lang, "lang.changed"));
                ctx.reply_page(page).await
            }
        }
    }
}
