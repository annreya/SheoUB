use async_trait::async_trait;
use grammers_tl_types as tl;
use sheo_core::util::{escape_html, html_to_plain};
use sheo_core::{Lang, Permission, t};
use sheo_tl::message_text;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct TranslateModule;

fn hk_translate(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.translate.{key}"))
}

async fn reply_html(ctx: &CommandContext, html: &str) -> anyhow::Result<()> {
    let fallback = html_to_plain(html);
    ctx.reply_rich_html(html.to_string(), fallback).await
}

async fn google_translate(ctx: &CommandContext, to_lang: &str, text: &str) -> anyhow::Result<String> {
    let proxy = ctx
        .account
        .config
        .read()
        .ok()
        .and_then(|cfg| cfg.proxy_url.clone());
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(15));
    if let Some(proxy_url) = proxy.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        builder = builder.proxy(reqwest::Proxy::all(proxy_url)?);
    }
    let client = builder.build()?;
    let response = client
        .get("https://translate.googleapis.com/translate_a/single")
        .query(&[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", to_lang),
            ("dt", "t"),
            ("q", text),
        ])
        .send()
        .await?;
    let value: serde_json::Value = response.json().await?;
    let mut out = String::new();
    if let Some(segments) = value.get(0).and_then(|item| item.as_array()) {
        for segment in segments {
            if let Some(part) = segment.get(0).and_then(|item| item.as_str()) {
                out.push_str(part);
            }
        }
    }
    if out.trim().is_empty() {
        anyhow::bail!("empty translation");
    }
    Ok(out)
}

async fn telegram_translate(ctx: &CommandContext, to_lang: String, text: String) -> Option<String> {
    let request = tl::functions::messages::TranslateText {
        peer: Some(ctx.peer.into()),
        id: None,
        text: Some(vec![tl::enums::TextWithEntities::Entities(
            tl::types::TextWithEntities {
                text,
                entities: Vec::new(),
            },
        )]),
        to_lang,
        tone: None,
    };
    match ctx.account.tg.client.invoke(&request).await {
        Ok(tl::enums::messages::TranslatedText::TranslateResult(result)) => {
            let mut translated = String::new();
            for item in result.result {
                match item {
                    tl::enums::TextWithEntities::Entities(entry) => translated.push_str(&entry.text),
                }
            }
            if translated.trim().is_empty() { None } else { Some(translated) }
        }
        Err(err) => {
            tracing::debug!("telegram translate failed: {err}");
            None
        }
    }
}

#[async_trait]
impl Module for TranslateModule {
    fn name(&self) -> &'static str {
        "translate"
    }

    fn description_key(&self) -> &'static str {
        "hk.translate._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("tr", "hk.translate._cmd_doc_tr")
                .permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        if ctx.command != "tr" { return Ok(()); }
        let lang = ctx.lang;
        let args = ctx.args.trim();
        let default_lang = hk_translate(lang, "language");
        let (to_lang, text_arg): (String, Option<String>) = if args.is_empty() {
            (default_lang, None)
        } else {
            let mut split = args.splitn(2, char::is_whitespace);
            let first = split.next().unwrap_or("").trim();
            let rest = split
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let lower = first.to_lowercase();
            let looks_like_code = (lower.len() == 2
                && lower.chars().all(|c| c.is_ascii_alphabetic()))
                || lower
                    .split_once('-')
                    .map(|(head, tail)| {
                        head.len() == 2
                            && head.chars().all(|c| c.is_ascii_alphabetic())
                            && !tail.is_empty()
                            && tail.chars().all(|c| c.is_ascii_alphanumeric())
                    })
                    .unwrap_or(false);
            if looks_like_code {
                (lower, rest)
            } else {
                (default_lang, Some(args.to_string()))
            }
        };

        let text = if let Some(text) = text_arg {
            text
        } else {
            let Some(reply) = ctx.reply_message().await else {
                return reply_html(ctx, &hk_translate(lang, "no_args")).await;
            };
            let text = message_text(&reply);
            if text.trim().is_empty() {
                return reply_html(ctx, &hk_translate(lang, "no_args")).await;
            }
            text
        };

        let provider = ctx
            .account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<String>("translate.provider"))
            .unwrap_or_else(|| "telegram".to_string());
        let only_text = ctx
            .account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("translate.only_text"))
            .unwrap_or(false);
        let translated = if provider == "google" {
            match google_translate(ctx, &to_lang, &text).await {
                Ok(value) => value,
                Err(err) => {
                    tracing::warn!("google translate failed: {err}");
                    match telegram_translate(ctx, to_lang.clone(), text.clone()).await {
                        Some(value) => value,
                        None => return reply_html(ctx, &hk_translate(lang, "error")).await,
                    }
                }
            }
        } else {
            match telegram_translate(ctx, to_lang.clone(), text.clone()).await {
                Some(value) => value,
                None => match google_translate(ctx, &to_lang, &text).await {
                    Ok(value) => value,
                    Err(err) => {
                        tracing::warn!("google translate failed: {err}");
                        return reply_html(ctx, &hk_translate(lang, "error")).await;
                    }
                },
            }
        };
        if only_text {
            return reply_html(ctx, &escape_html(&translated)).await;
        }
        let html = hk_translate(lang, "translated_text")
            .replace("{tr_text}", &escape_html(&translated));
        reply_html(ctx, &html).await
    }
}
