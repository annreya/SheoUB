//! Port of Heroku `help.py`: module/command help, hidden modules, support links.
//! Rich output is preserved because SheoUB renders the interface with Rich messages.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use sheo_core::util::{escape_html, html_to_plain};
use sheo_core::{Lang, Permission, t};

use crate::botapi::BotApi;
use crate::heroku_mods;
use crate::registry::{CommandContext, CommandDef, Module, RegisteredCommand};
use crate::runtime::AccountRuntime;

pub struct HelpModule;

#[async_trait]
impl Module for HelpModule {
    fn name(&self) -> &'static str {
        "help"
    }

    fn description_key(&self) -> &'static str {
        "hk.help._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("help", "hk.help._cmd_doc_help")
                .permission(Permission::Everyone),
            CommandDef::new("helphide", "hk.help._cmd_doc_helphide")
                .permission(Permission::Owner),
            CommandDef::new("support", "hk.help._cmd_doc_support")
                .permission(Permission::Everyone),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "help" => self.help(ctx).await,
            "helphide" => self.helphide(ctx).await,
            "support" => self.support(ctx).await,
            _ => Ok(()),
        }
    }
}

fn hk(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.help.{key}"))
}

fn hk_raw(lang: Lang, key: &str) -> Option<String> {
    let full = format!("hk.help.{key}");
    let value = t(lang, &full);
    if value == full {
        None
    } else {
        Some(value)
    }
}

fn store_string(account: &AccountRuntime, key: &str) -> Option<String> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(key))
        .filter(|value| !value.is_empty())
}

fn store_bool(account: &AccountRuntime, key: &str, default: bool) -> bool {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
        .unwrap_or(default)
}

fn config_string(account: &AccountRuntime, option: &str, default: &str) -> String {
    store_string(account, &format!("help.{option}")).unwrap_or_else(|| default.to_string())
}

fn config_bool(account: &AccountRuntime, option: &str, default: bool) -> bool {
    store_bool(account, &format!("help.{option}"), default)
}

/// Maps Rust module names to Heroku language-pack module sections.
pub fn hk_module_name(module: &str) -> &str {
    match module {
        "info" => "heroku_info",
        "config" => "heroku_config",
        "security" => "heroku_security",
        "backup" => "heroku_backup",
        "nonick" | "heroku_settings" => "heroku_settings",
        "inline" | "inline_stuff" => "inline_stuff",
        "lang" | "translations" => "translations",
        "ai" => "ai",
        other => other,
    }
}

/// Human module name as shown in Heroku help.
pub fn module_display_name(module: &str) -> String {
    match module {
        "help" => "Help".to_string(),
        "test" | "ping" => "Test".to_string(),
        "info" => "HerokuInfo".to_string(),
        "settings" => "Settings".to_string(),
        "loader" => "Loader".to_string(),
        "security" => "HerokuSecurity".to_string(),
        "backup" => "HerokuBackup".to_string(),
        "config" => "HerokuConfig".to_string(),
        "translate" => "Translator".to_string(),
        "quickstart" => "Quickstart".to_string(),
        "nonick" | "heroku_settings" => "HerokuSettings".to_string(),
        "inline" | "inline_stuff" => "InlineStuff".to_string(),
        "lang" | "translations" => "Translations".to_string(),
        "ai" => "AI".to_string(),
        other => other.to_string(),
    }
}

fn module_doc(lang: Lang, module: &dyn Module) -> String {
    let hex = hk_module_name(module.name());
    let key = format!("hk.{hex}._cls_doc");
    let value = t(lang, &key);
    if value != key {
        return value;
    }
    let fallback = t(lang, module.description_key());
    if fallback == module.description_key() {
        String::new()
    } else {
        fallback
    }
}

fn command_doc(lang: Lang, module_name: &str, command: &str, fallback_key: &str) -> String {
    let hex = hk_module_name(module_name);
    let key = format!("hk.{hex}._cmd_doc_{command}");
    let value = t(lang, &key);
    if value != key {
        return value;
    }
    let fallback = t(lang, fallback_key);
    if fallback == fallback_key {
        hk(lang, "undoc")
    } else {
        fallback
    }
}

fn allowed_for(ctx: &CommandContext, def: &CommandDef, owners: &[i64], sudo: &[i64]) -> bool {
    def.permission
        .allows_with(ctx.sender_id, ctx.account.id, owners, sudo)
}

fn hidden_list(account: &AccountRuntime) -> Vec<String> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<Vec<String>>("help.hidden"))
        .unwrap_or_default()
}

fn set_hidden(account: &AccountRuntime, list: &[String]) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    store.set("help.hidden", &list.to_vec())?;
    store.save()?;
    Ok(())
}

fn is_hidden(list: &[String], name: &str, module_id: &str) -> bool {
    list.iter().any(|item| {
        let clean = item
            .rsplit(':')
            .next()
            .unwrap_or(item.as_str());
        clean.eq_ignore_ascii_case(name)
            || clean.eq_ignore_ascii_case(module_id)
            || item.eq_ignore_ascii_case(name)
    })
}

fn all_aliases(account: &AccountRuntime, command: &str, def: &CommandDef) -> Vec<String> {
    let mut out: Vec<String> = def.aliases.iter().map(|alias| (*alias).to_string()).collect();
    for (alias, target) in account.aliases() {
        let target_name = target.split_whitespace().next().unwrap_or("");
        if target_name.eq_ignore_ascii_case(command) && !out.iter().any(|item| item == &alias) {
            out.push(alias);
        }
    }
    out
}

async fn answer_html(
    ctx: &CommandContext,
    html: &str,
    fallback: Option<String>,
) -> anyhow::Result<()> {
    let html = ctx.account.sanitize_html(html.to_string());
    let plain = fallback
        .unwrap_or_else(|| html_to_plain(&html))
        .trim()
        .to_string();
    if ctx.outgoing && ctx.message_id > 0 {
        if ctx.account.rich_view() {
            if ctx
                .account
                .tg
                .edit_rich(ctx.peer, ctx.message_id, html.clone(), Some(plain.clone()))
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        if ctx
            .account
            .tg
            .edit_html(ctx.peer, ctx.message_id, html.clone())
            .await
            .is_ok()
        {
            return Ok(());
        }
    }
    if ctx.account.rich_view() {
        return ctx.account.reply_rich_html(ctx, html, plain).await;
    }
    let reply_to = if ctx.message_id > 0 { Some(ctx.message_id) } else { None };
    ctx.account.tg.send_text(ctx.peer, ctx.account.sanitize_text(plain), reply_to, false).await?;
    Ok(())
}

#[derive(Clone)]
struct ModuleEntry {
    key: String,
    name: String,
    description: String,
    core: bool,
    commands: Vec<(String, String, Vec<String>)>,
    banner: Option<String>,
    developer: Option<String>,
}

fn builtin_entries(ctx: &CommandContext, force: bool) -> (Vec<ModuleEntry>, Vec<String>, bool) {
    let lang = ctx.lang;
    let owners = ctx.account.owners_list();
    let sudo = ctx.account.sudo_list();
    let account = &ctx.account;
    let hidden = hidden_list(account);
    let mut entries = Vec::new();
    let mut empty = Vec::new();
    let mut only_permitted_warned = false;

    for module in account.registry.modules() {
        if module.name() == "ping" {
            // Ping is rendered as part of the Test module.
            continue;
        }
        let name = module_display_name(module.name());
        if !force && is_hidden(&hidden, &name, module.name()) {
            continue;
        }
        let canonical = account.registry.commands_of(module.name());
        let mut commands: Vec<(String, String, Vec<String>)> = Vec::new();
        let mut any_declared = false;
        for command in &canonical {
            if command.module.name() == "ping" {
                any_declared = true;
                if force || command.def.permission == Permission::Everyone || owners.contains(&ctx.sender_id) || ctx.sender_id == account.id {
                    commands.push((
                        command.def.name.to_string(),
                        command_doc(lang, "test", &command.def.name, command.def.description_key),
                        all_aliases(account, command.def.name, &command.def),
                    ));
                }
                continue;
            }
            any_declared = true;
            if force || allowed_for(ctx, &command.def, &owners, &sudo) {
                commands.push((
                    command.def.name.to_string(),
                    command_doc(lang, module.name(), command.def.name, command.def.description_key),
                    all_aliases(account, command.def.name, &command.def),
                ));
            }
        }
        // Include ping command under Test even though the Rust module is separate.
        if module.name() == "test" {
            if let Some(ping) = account.registry.find("ping") {
                if ping.module.name() == "ping" {
                    any_declared = true;
                    let permitted = force
                        || ping.def.permission == Permission::Everyone
                        || owners.contains(&ctx.sender_id)
                        || ctx.sender_id == account.id;
                    if permitted {
                        commands.push((
                            "ping".to_string(),
                            command_doc(lang, "test", "ping", ping.def.description_key),
                            all_aliases(account, "ping", &ping.def),
                        ));
                    }
                }
            }
        }
        if commands.is_empty() {
            if any_declared {
                if !force && !only_permitted_warned {
                    only_permitted_warned = true;
                }
                if force {
                    // Modules without commands are still shown in the empty section when forcing.
                    let has_any = !canonical.is_empty();
                    if !has_any {
                        empty.push(name);
                    }
                } else if canonical.is_empty() {
                    empty.push(name);
                }
                continue;
            }
            empty.push(name);
            continue;
        }
        entries.push(ModuleEntry {
            key: module.name().to_string(),
            name,
            description: module_doc(lang, module.as_ref()),
            core: true,
            commands,
            banner: None,
            developer: None,
        });
    }

    // Loaded Heroku modules are the "external" modules in Heroku terms.
    for module in heroku_mods::scan(account) {
        if !force && is_hidden(&hidden, &module.name, &module.stem) {
            continue;
        }
        let permitted = force
            || ctx.sender_id == account.id
            || owners.contains(&ctx.sender_id);
        let mut commands = Vec::new();
        for command in &module.commands {
            if permitted {
                let doc = if command.description.trim().is_empty() {
                    hk(lang, "undoc")
                } else {
                    escape_html(command.description.trim())
                };
                let aliases = command
                    .aliases
                    .iter()
                    .map(|alias| format!("<code>{}{}</code>", "", escape_html(alias)))
                    .collect::<Vec<_>>();
                let _ = aliases;
                commands.push((
                    command.name.clone(),
                    doc,
                    command.aliases.clone(),
                ));
            }
        }
        if commands.is_empty() && force {
            empty.push(module.name.clone());
            continue;
        }
        if commands.is_empty() && module.commands.is_empty() {
            empty.push(module.name.clone());
            continue;
        }
        entries.push(ModuleEntry {
            key: module.stem.clone(),
            name: module.name.clone(),
            description: module.description.clone(),
            core: false,
            commands,
            banner: module.banner.clone(),
            developer: module.developer.clone(),
        });
    }

    (entries, empty, only_permitted_warned)
}

fn render_help_list(ctx: &CommandContext, force: bool, only_core: bool, only_loaded: bool) -> String {
    let lang = ctx.lang;
    let account = &ctx.account;
    let hidden = hidden_list(account);
    let (entries, empty, warned) = builtin_entries(ctx, force);
    let total = entries.len()
        + if empty.is_empty() { 0 } else { empty.len() }
        + if force { 0 } else { hidden.len() };
    let hidden_count = if force { 0 } else { hidden.len() };
    let mut reply = hk(lang, "all_header")
        .replacen("{}", &total.to_string(), 1)
        .replacen("{}", &hidden_count.to_string(), 1);
    if warned {
        reply = format!("{}\n{}", hk(lang, "only_permitted"), reply);
    }
    let core_emoji = config_string(account, "core_emoji", "<tg-emoji emoji-id=4974681956907221809>▪️</tg-emoji>");
    let plain_emoji = config_string(account, "plain_emoji", "<tg-emoji emoji-id=4974508259839836856>▪️</tg-emoji>");
    let empty_emoji = config_string(account, "empty_emoji", "<tg-emoji emoji-id=5100652175172830068>🟠</tg-emoji>");
    let desc_icon = config_string(account, "desc_icon", "<tg-emoji emoji-id=5188377234380954537>🪐</tg-emoji>");

    let build_line = |entry: &ModuleEntry| -> String {
        let emoji = if entry.core { &core_emoji } else { &plain_emoji };
        let cmds = entry
            .commands
            .iter()
            .map(|(name, _, _)| name.clone())
            .collect::<Vec<_>>()
            .join(" | ");
        if cmds.is_empty() {
            format!("\n{} <code>{}</code>", emoji, escape_html(&entry.name))
        } else {
            format!("\n{} <code>{}</code>: ( {} )", emoji, escape_html(&entry.name), cmds)
        }
    };
    let mut core_lines: Vec<String> = entries
        .iter()
        .filter(|entry| entry.core)
        .map(&build_line)
        .collect();
    let mut plain_lines: Vec<String> = entries
        .iter()
        .filter(|entry| !entry.core)
        .map(&build_line)
        .collect();
    core_lines.sort_by_key(|item| item.to_lowercase());
    plain_lines.sort_by_key(|item| item.to_lowercase());
    let mut empty_lines: Vec<String> = empty
        .iter()
        .map(|name| format!("\n{} <code>{}</code>", empty_emoji, escape_html(name)))
        .collect();
    empty_lines.sort_by_key(|item| item.to_lowercase());

    let rich_mode = config_bool(account, "rich_mode", false);
    let banner_url = config_string(account, "banner_url", "");
    if rich_mode {
        let mut html = String::new();
        if !banner_url.is_empty() {
            html.push_str(&format!("<figure><img src=\"{}\"/></figure>", escape_html(&banner_url)));
        }
        html.push_str(&format!("{} {}", desc_icon, reply));
        let mut sections: Vec<(String, String)> = Vec::new();
        if !only_loaded {
            let content = core_lines
                .iter()
                .map(|line| format!("<p>{}</p>", escape_html(line.trim())))
                .collect::<String>();
            sections.push((hk(lang, "rich_core"), content));
        }
        if !only_core {
            let mut content = plain_lines
                .iter()
                .map(|line| format!("<p>{}</p>", escape_html(line.trim())))
                .collect::<String>();
            if force {
                for line in &empty_lines {
                    content.push_str(&format!("<p>{}</p>", escape_html(line.trim())));
                }
            }
            sections.push((hk(lang, "rich_modules"), content));
        }
        for (title, content) in sections {
            if !content.is_empty() {
                html.push_str(&format!(
                    "<details><summary>{}</summary>{}</details>",
                    escape_html(&title),
                    content
                ));
            }
        }
        html
    } else {
        let core_text = core_lines.join("");
        let plain_text = plain_lines.join("");
        let empty_text = empty_lines.join("");
        if only_core {
            format!(
                "{} {}\n<blockquote expandable>{}</blockquote><blockquote expandable>{}</blockquote>",
                desc_icon, reply, core_text, empty_text
            )
        } else if only_loaded {
            format!(
                "{} {}\n<blockquote expandable>{}</blockquote><blockquote expandable>{}</blockquote>",
                desc_icon, reply, plain_text, empty_text
            )
        } else {
            format!(
                "{} {}\n<blockquote expandable>{}</blockquote><blockquote expandable>{}</blockquote>",
                desc_icon, reply, core_text, plain_text
            )
        }
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn similarity(a: &str, b: &str) -> f64 {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein(&a, &b);
    1.0 - (dist as f64 / max_len as f64)
}

fn render_module_help(ctx: &CommandContext, raw_args: &str) -> String {
    let lang = ctx.lang;
    let account = &ctx.account;
    let owners = account.owners_list();
    let sudo = account.sudo_list();
    let prefix = account.prefix();
    let hidden = hidden_list(account);
    let args = raw_args.trim();
    let (entries, _, _) = builtin_entries(ctx, true);
    let lookup = |needle: &str| -> Option<&ModuleEntry> {
        entries.iter().find(|entry| {
            entry.name.eq_ignore_ascii_case(needle)
                || entry.key.eq_ignore_ascii_case(needle)
                || needle.eq_ignore_ascii_case(&module_display_name(&entry.key))
        })
    };
    let mut exact = true;
    let mut entry = lookup(args).cloned();
    let mut command_match: Option<(String, String)> = None;
    if entry.is_none() {
        let clean = args.trim_start_matches(|c: char| prefix.contains(c));
        if let Some(command) = account.registry.find(&clean.to_lowercase()) {
            let module_key = command.module.name();
            if let Some(found) = entries.iter().find(|item| {
                if module_key == "ping" {
                    item.key == "test"
                } else {
                    item.key == module_key
                }
            }) {
                entry = Some(found.clone());
                command_match = Some((command.def.name.to_string(), module_key.to_string()));
            }
        }
    }
    if entry.is_none() {
        let mut best: Option<(String, f64)> = None;
        for item in &entries {
            let ratio = similarity(args, &item.name);
            if best.as_ref().map(|(_, r)| ratio > *r).unwrap_or(true) {
                best = Some((item.name.clone(), ratio));
            }
        }
        let Some((best_name, ratio)) = best else {
            return hk(lang, "not_found").replace("{}", &escape_html(args));
        };
        if ratio < 0.6 {
            let mut text = hk(lang, "not_found").replace("{}", &escape_html(args));
            if ratio >= 0.4 {
                text.push_str(&hk(lang, "did_you_mean").replace("{}", &escape_html(&best_name)));
            }
            return text;
        }
        entry = entries.iter().find(|item| item.name == best_name).cloned();
        exact = false;
    }
    let Some(entry) = entry else {
        return hk(lang, "not_found").replace("{}", &escape_html(args));
    };
    let command_emoji = config_string(account, "command_emoji", "<tg-emoji emoji-id=5197195523794157505>▫️</tg-emoji>");
    let mut reply = format!(
        "<tg-emoji emoji-id=5134452506935427991>🪐</tg-emoji> <b>{}</b>:",
        escape_html(&entry.name)
    );
    if !entry.description.trim().is_empty() {
        reply.push_str(&format!(
            "\n<i><tg-emoji emoji-id=5879813604068298387>ℹ️</tg-emoji> {}\n</i>",
            escape_html(entry.description.trim())
        ));
    }
    let mut lines: Vec<String> = Vec::new();
    for (name, doc, aliases) in &entry.commands {
        let alias_part = if aliases.is_empty() {
            String::new()
        } else {
            format!(
                " ({})",
                aliases
                    .iter()
                    .map(|alias| format!(
                        "<code>{}{}</code>",
                        escape_html(&prefix),
                        escape_html(alias)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        lines.push(format!(
            "{} <code>{}{}</code>{} {}",
            command_emoji,
            escape_html(&prefix),
            escape_html(name),
            alias_part,
            doc
        ));
    }
    let legend = if lines.is_empty() {
        String::new()
    } else {
        hk(lang, "legend")
    };
    let shown_commands: Vec<String> = entry
        .commands
        .iter()
        .filter(|(name, _, _)| {
            let _ = command_match.as_ref().map(|(_, _)| name);
            true
        })
        .map(|(name, _, _)| name.clone())
        .collect();
    let _ = (shown_commands, owners, sudo);
    let developer = entry
        .developer
        .as_ref()
        .map(|dev| hk(lang, "developer").replace("{}", &escape_html(dev.trim())));
    let banner = if config_bool(account, "show_preview_in_help", true) {
        entry.banner.clone()
    } else {
        None
    };
    let rich_mode = config_bool(account, "rich_mode", false);
    if rich_mode {
        let mut html = String::new();
        if let Some(banner) = banner.as_ref().filter(|value| !value.trim().is_empty()) {
            html.push_str(&format!("<figure><img src=\"{}\"/></figure>", escape_html(banner)));
        }
        html.push_str(&reply.replace('\n', "<br>"));
        let mut commands_html = String::new();
        for line in &lines {
            commands_html.push_str(&format!("<p>{}</p>", line.replace('\n', "<br>")));
        }
        if !legend.is_empty() {
            commands_html.push_str(&format!("<p>{}</p>", escape_html(&legend)));
        }
        if !commands_html.is_empty() {
            html.push_str(&format!(
                "<details><summary>{}</summary>{}</details>",
                hk(lang, "rich_commands"),
                commands_html
            ));
        }
        if let Some(dev) = developer {
            html.push_str(&format!("<p>{}</p>", dev));
        }
        if !exact {
            html.push_str(&format!("<p>{}</p>", hk(lang, "not_exact")));
        }
        if entry.core {
            html.push_str(&format!("<p>{}</p>", hk(lang, "core_notice")));
        }
        html
    } else {
        let mut html = format!(
            "{}<blockquote expandable>{}{}{}</blockquote>",
            reply,
            lines.join("\n"),
            if lines.is_empty() { String::new() } else { format!("\n{legend}") },
            ""
        );
        if let Some(dev) = developer {
            html.push_str(&format!("\n\n{dev}"));
        }
        if !exact {
            html.push_str(&format!("\n\n{}", hk(lang, "not_exact")));
        }
        if entry.core {
            html.push_str(&format!("\n{}", hk(lang, "core_notice")));
        }
        let _ = hidden;
        html
    }
}

impl HelpModule {
    async fn help(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let tokens: Vec<&str> = ctx.args.split_whitespace().collect();
        let mut force = false;
        let mut only_core = false;
        let mut only_loaded = false;
        for token in &tokens {
            match *token {
                "-f" => force = true,
                "-c" => only_core = true,
                "-l" => only_loaded = true,
                _ => {}
            }
        }
        if only_core || only_loaded {
            force = true;
        }
        let rest = tokens
            .iter()
            .filter(|token| !matches!(**token, "-f" | "-c" | "-l"))
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let html = if rest.is_empty() {
            render_help_list(ctx, force, only_core, only_loaded)
        } else {
            render_module_help(ctx, &rest)
        };
        answer_html(ctx, &html, None).await
    }

    async fn helphide(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let modules = ctx.arg_list();
        if modules.is_empty() {
            let html = hk(lang, "no_mod").replace("{prefix}", &escape_html(&ctx.account.prefix()));
            return answer_html(ctx, &html, None).await;
        }
        let (entries, _, _) = builtin_entries(ctx, true);
        let mut current = hidden_list(&ctx.account);
        let mut hidden_now = Vec::new();
        let mut shown_now = Vec::new();
        let mut not_found = Vec::new();
        for raw in &modules {
            let raw = raw.trim();
            let found = entries.iter().find(|entry| {
                entry.name.eq_ignore_ascii_case(raw)
                    || entry.key.eq_ignore_ascii_case(raw)
                    || module_display_name(&entry.key).eq_ignore_ascii_case(raw)
            });
            let Some(entry) = found else {
                not_found.push(raw.to_string());
                continue;
            };
            let name = entry.name.clone();
            if is_hidden(&current, &name, &entry.key) {
                current.retain(|item| {
                    let clean = item.rsplit(':').next().unwrap_or(item.as_str());
                    !clean.eq_ignore_ascii_case(&name) && !clean.eq_ignore_ascii_case(&entry.key)
                });
                shown_now.push(name);
            } else {
                current.push(name.clone());
                hidden_now.push(name);
            }
        }
        set_hidden(&ctx.account, &current)?;
        let hidden_text = hidden_now
            .iter()
            .map(|name| format!("👁‍🗨 <i>{}</i>", escape_html(name)))
            .collect::<Vec<_>>()
            .join("\n");
        let shown_text = shown_now
            .iter()
            .map(|name| format!("👁 <i>{}</i>", escape_html(name)))
            .collect::<Vec<_>>()
            .join("\n");
        let mut html = hk(lang, "hidden_shown");
        html = html.replacen("{}", &hidden_now.len().to_string(), 1);
        html = html.replacen("{}", &shown_now.len().to_string(), 1);
        html = html.replacen("{}", &hidden_text, 1);
        html = html.replacen("{}", &shown_text, 1);
        if !not_found.is_empty() {
            let list = not_found
                .iter()
                .map(|name| format!("<code>{}</code>", escape_html(name)))
                .collect::<Vec<_>>()
                .join(", ");
            html.push_str(&hk(lang, "mods_not_found").replace("{}", &list));
        }
        answer_html(ctx, &html, None).await
    }

    async fn support(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let html = hk(ctx.lang, "offchats");
        answer_html(ctx, &html, None).await
    }
}

/// Decodes Rich Message button callback data values.
pub fn decode_rich_callback(raw: &str) -> String {
    if raw.starts_with("h:") || raw.starts_with("c:") || raw.starts_with("g:") || raw.starts_with("a:") {
        return raw.to_string();
    }
    use base64::Engine;
    for engine in [
        &base64::engine::general_purpose::URL_SAFE,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        &base64::engine::general_purpose::STANDARD,
    ] {
        if let Ok(bytes) = engine.decode(raw) {
            if let Ok(text) = String::from_utf8(bytes) {
                if text.starts_with("h:")
                    || text.starts_with("c:")
                    || text.starts_with("g:")
                    || text.starts_with("a:")
                    || text.starts_with('/')
                {
                    return text;
                }
            }
        }
    }
    raw.to_string()
}

/// Handles a Bot API `inline_query` coming from the userbot's own inline panel request.
pub async fn handle_inline_query(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    query: &Value,
) -> anyhow::Result<()> {
    let query_id = query.get("id").and_then(Value::as_str).unwrap_or("");
    if query_id.is_empty() {
        return Ok(());
    }
    let from_id = query.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    let text = query.get("query").and_then(Value::as_str).unwrap_or("").trim();
    if from_id != account.id {
        let _ = api.answer_inline_query(query_id, json!([]), 0).await;
        return Ok(());
    }
    let Some(unit) = account.take_inline_unit(text) else {
        let _ = api.answer_inline_query(query_id, json!([]), 0).await;
        return Ok(());
    };
    let result = crate::botapi::rich_article_result(text, &unit.title, &unit.description, &unit.html);
    api.answer_inline_query(query_id, json!([result]), 0).await?;
    Ok(())
}

/// Edits the panel message: inline messages use `inline_message_id`, direct bot messages use
/// `chat_id` + `message_id`.
pub(crate) async fn edit_panel(
    api: &BotApi,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    html: &str,
) -> anyhow::Result<()> {
    if let Some(inline_message_id) = inline_message_id {
        api.edit_rich_inline_message(inline_message_id, html).await?;
    } else if let (Some(chat_id), Some(message_id)) = (chat_id, message_id) {
        api.edit_rich_message(chat_id, message_id, html).await?;
    } else {
        anyhow::bail!("callback query has no editable message");
    }
    Ok(())
}

/// Handles a Bot API `callback_query` produced by interactive panels.
pub async fn handle_callback(
    account: &Arc<AccountRuntime>,
    api: &Arc<BotApi>,
    query: &Value,
) -> anyhow::Result<()> {
    let cb_id = query.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let raw_data = query.get("data").and_then(Value::as_str).unwrap_or("").to_string();
    let data = decode_rich_callback(&raw_data);
    tracing::debug!("rich callback raw={raw_data:?} decoded={data:?}");
    let from_id = query.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    let inline_message_id = query
        .get("inline_message_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let chat_id = query.pointer("/message/chat/id").and_then(Value::as_i64);
    let message_id = query
        .pointer("/message/message_id")
        .and_then(Value::as_i64);
    let lang = account.lang();
    if from_id != account.id {
        api.answer_callback(&cb_id, &t(lang, "help.toast_owner_only"), true).await;
        return Ok(());
    }
    if inline_message_id.is_none() && (chat_id.is_none() || message_id.is_none()) {
        api.answer_callback(&cb_id, "", false).await;
        return Ok(());
    }
    if data.starts_with("c:") {
        crate::builtin::security::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }
    if data.starts_with("a:") {
        crate::builtin::ai::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }
    if data.starts_with("g:") {
        crate::builtin::cfg::handle_callback(
            account,
            api,
            &cb_id,
            &data,
            inline_message_id.as_deref(),
            chat_id,
            message_id,
        )
        .await?;
        return Ok(());
    }
    api.answer_callback(&cb_id, "", false).await;
    Ok(())
}
