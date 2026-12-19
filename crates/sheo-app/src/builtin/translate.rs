use async_trait::async_trait;
use grammers_tl_types as tl;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct TranslateModule;

#[async_trait]
impl Module for TranslateModule {
    fn name(&self) -> &'static str {
        "translate"
    }

    fn description_key(&self) -> &'static str {
        "module.translate.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("translate", "cmd.translate.desc")
                .aliases(&["tr"])
                .permission(Permission::Everyone)
                .usage("<СЏР·С‹Рє> <С‚РµРєСЃС‚>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.args.trim();
        let mut split = args.splitn(2, char::is_whitespace);
        let to_lang = split.next().unwrap_or("").trim().to_lowercase();
        let text = split.next().unwrap_or("").trim();

        if to_lang.is_empty() || text.is_empty() || to_lang.len() > 12 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "translate.title")))
                .p(tf(lang, "translate.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }

        let request = tl::functions::messages::TranslateText {
            peer: Some(ctx.peer.into()),
            id: None,
            text: Some(vec![tl::enums::TextWithEntities::Entities(
                tl::types::TextWithEntities {
                    text: text.to_string(),
                    entities: Vec::new(),
                },
            )]),
            to_lang: to_lang.clone(),
            tone: None,
        };

        match ctx.account.tg.client.invoke(&request).await {
            Ok(tl::enums::messages::TranslatedText::TranslateResult(result)) => {
                let mut translated = String::new();
                for item in result.result {
                    match item {
                        tl::enums::TextWithEntities::Entities(entry) => {
                            translated.push_str(&entry.text);
                        }
                    }
                }
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.info, t(lang, "translate.title")))
                    .quote(text.to_string(), None)
                    .p(translated)
                    .footer(tf(lang, "translate.to", &[("lang", &to_lang)]));
                ctx.reply_page(page).await
            }
            Err(err) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "translate.title")))
                    .p(tf(lang, "translate.failed_reason", &[("error", &err.to_string())]));
                ctx.reply_page(page).await
            }
        }
    }
}


