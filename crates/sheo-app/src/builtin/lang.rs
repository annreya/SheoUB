//! Port of Heroku `translations.py` (`.setlang` command and language menu).

use async_trait::async_trait;
use sheo_core::util::escape_html;
use sheo_core::{Lang, Permission, t};

use crate::botapi::rich_button_row;
use crate::registry::{CommandContext, CommandDef, Module};

pub struct TranslationsModule;

#[async_trait]
impl Module for TranslationsModule {
    fn name(&self) -> &'static str {
        "translations"
    }

    fn description_key(&self) -> &'static str {
        "hk.translations._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("setlang", "hk.translations._cmd_doc_setlang")
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        if ctx.command != "setlang" {
            return Ok(());
        }
        let lang = ctx.lang;
        let raw = ctx.args.trim();
        if raw.is_empty() {
            let html = language_menu(account_lang(ctx));
            let fallback = sheo_core::util::html_to_plain(&ctx.account.sanitize_html(html.clone()));
            return crate::builtin::cfg::send_menu(&ctx.account, ctx, html, fallback).await;
        }
        let tokens: Vec<String> = raw
            .split_whitespace()
            .map(|token| token.to_lowercase())
            .collect();
        let known = ["en", "ru", "uk", "de", "ja", "ua", "jp", "leet", "uwu", "tiktok", "neofit"];
        if tokens.iter().any(|token| !known.contains(&token.as_str())) {
            return ctx
                .account
                .answer_html(ctx, t(lang, "hk.translations.incorrect_language"), false)
                .await;
        }
        let supported = ["en", "ru"];
        let chosen = tokens
            .iter()
            .find(|token| supported.contains(&token.as_str()))
            .cloned();
        let Some(chosen) = chosen else {
            return ctx
                .account
                .answer_html(ctx, t(lang, "hk.translations.incorrect_language"), false)
                .await;
        };
        set_language(&ctx.account, &chosen)?;
        let flags: String = tokens
            .iter()
            .map(|token| flag(token))
            .collect::<Vec<_>>()
            .join("");
        let new_lang = account_lang(ctx);
        let html = t(new_lang, "hk.translations.lang_saved").replace("{}", &flags);
        ctx.account.answer_html(ctx, html, false).await
    }
}

fn account_lang(ctx: &CommandContext) -> Lang {
    ctx.account.lang()
}

pub fn flag(code: &str) -> String {
    match code {
        "ru" => "🇷🇺".to_string(),
        "en" => "🇬🇧".to_string(),
        "uk" | "ua" => "🇺🇦".to_string(),
        "de" => "🇩🇪".to_string(),
        "ja" | "jp" => "🇯🇵".to_string(),
        "leet" | "uwu" | "tiktok" | "neofit" => "🏴‍☠️".to_string(),
        other => other.to_string(),
    }
}

pub fn language_menu(lang: Lang) -> String {
    let mut html = t(lang, "hk.translations.choose_language");
    html.push('\n');
    html.push_str(&rich_button_row(&[
        ("🇬🇧 English".to_string(), "g:lang:en".to_string()),
        ("🇷🇺 Русский".to_string(), "g:lang:ru".to_string()),
    ]));
    html.push('\n');
    html.push_str(&rich_button_row(&[(
        t(lang, "hk.translations.meme_langs"),
        "g:lang:meme".to_string(),
    )]));
    html.push('\n');
    html.push_str(&rich_button_row(&[(
        t(lang, "hk.translations.downloaded_langs"),
        "g:lang:downloaded".to_string(),
    )]));
    html
}

pub fn meme_menu(lang: Lang) -> String {
    let mut html = t(lang, "hk.translations.choose_language");
    html.push('\n');
    html.push_str(&rich_button_row(&[
        ("🏴‍☠️ 1337".to_string(), "g:lang:leet".to_string()),
        ("🏴‍☠️ UwU".to_string(), "g:lang:uwu".to_string()),
    ]));
    html.push('\n');
    html.push_str(&rich_button_row(&[
        ("🏴‍☠️ TikTokKid".to_string(), "g:lang:tiktok".to_string()),
        ("🏴‍☠️ Neofit".to_string(), "g:lang:neofit".to_string()),
    ]));
    html.push('\n');
    html.push_str(&rich_button_row(&[(
        t(lang, "hk.translations.off_langs"),
        "g:lang:menu".to_string(),
    )]));
    html
}

pub fn set_language(account: &crate::runtime::AccountRuntime, code: &str) -> anyhow::Result<()> {
    let normalized = match code {
        "en" | "ru" => code,
        _ => return Ok(()),
    };
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    store.set("settings.lang", &normalized)?;
    store.save()?;
    drop(store);
    if let Ok(mut cfg) = account.config.write() {
        cfg.language = normalized.to_string();
        let _ = cfg.save(&account.paths.config());
    }
    Ok(())
}

pub fn saved_html(lang: Lang, code: &str) -> String {
    t(lang, "hk.translations.lang_saved").replace("{}", &escape_html(&flag(code)))
}
