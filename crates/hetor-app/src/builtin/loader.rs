use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use hetor_core::util::{apply_template, escape_html, fill_placeholders, html_to_plain};
use hetor_core::{Lang, Permission, t, tf};
use hetor_ui::Page;

use crate::heroku_mods::{self, HModule};
use crate::registry::{CommandContext, CommandDef, Module};
use crate::runtime::AccountRuntime;

pub struct LoaderModule;

#[async_trait]
impl Module for LoaderModule {
    fn name(&self) -> &'static str {
        "loader"
    }

    fn description_key(&self) -> &'static str {
        "hk.loader._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("loadmod", "hk.loader._cmd_doc_loadmod")
                .aliases(&["lm"])
                .permission(Permission::Owner)
                .usage("<ответ на .py файл>"),
            CommandDef::new("unloadmod", "hk.loader._cmd_doc_unloadmod")
                .aliases(&["ulm"])
                .permission(Permission::Owner)
                .usage("[-f] <модуль>"),
            CommandDef::new("ml", "hk.loader._cmd_doc_ml")
                .aliases(&["mlcmd"])
                .permission(Permission::Owner)
                .usage("<модуль>"),
            CommandDef::new("clearmodules", "hk.loader._cmd_doc_clearmodules").permission(Permission::Owner),
            CommandDef::new("dlmod", "hk.loader._cmd_doc_dlmod")
                .aliases(&["dlm"])
                .permission(Permission::Owner)
                .usage("[имя|https-ссылка ...]"),
            CommandDef::new("dlmall", "hk.loader._cmd_doc_dlmall")
                .permission(Permission::Owner),
            CommandDef::new("addrepo", "hk.loader._cmd_doc_addrepo")
                .permission(Permission::Owner)
                .usage("<https-ссылка>"),
            CommandDef::new("delrepo", "hk.loader._cmd_doc_delrepo")
                .permission(Permission::Owner)
                .usage("<https-ссылка>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "loadmod" => self.load_mod(ctx).await,
            "unloadmod" => self.unload_mod(ctx).await,
            "ml" => self.ml(ctx).await,
            "clearmodules" => self.clear_modules(ctx).await,
            "dlmod" => self.dlmod(ctx).await,
            "dlmall" => self.dlmall(ctx).await,
            "addrepo" => self.add_repo(ctx).await,
            "delrepo" => self.del_repo(ctx).await,
            _ => Ok(()),
        }
    }
}

const DEFAULT_MODULES_REPO: &str = "https://raw.githubusercontent.com/coddrago/modules/main";

fn store_get<T: serde::de::DeserializeOwned>(account: &AccountRuntime, key: &str) -> Option<T> {
    account.store.lock().ok().and_then(|store| store.get(key))
}

fn store_set<T: serde::Serialize>(account: &AccountRuntime, key: &str, value: &T) -> anyhow::Result<()> {
    if let Ok(mut store) = account.store.lock() {
        store.set(key, value)?;
        store.save()?;
    }
    Ok(())
}

const SOURCES_KEY: &str = "loader.sources";

/// Sources (name -> URL) of modules installed from links or repositories.
pub(crate) fn module_sources(account: &AccountRuntime) -> BTreeMap<String, String> {
    store_get(account, SOURCES_KEY).unwrap_or_default()
}

pub(crate) fn merge_module_sources(account: &AccountRuntime, extra: BTreeMap<String, String>) {
    if extra.is_empty() {
        return;
    }
    let mut sources = module_sources(account);
    for (name, url) in extra {
        if name.trim().is_empty() || url.trim().is_empty() {
            continue;
        }
        sources.insert(name, url);
    }
    let _ = store_set(account, SOURCES_KEY, &sources);
}

pub(crate) fn record_module_source(account: &AccountRuntime, name: &str, url: &str) {
    let mut extra = BTreeMap::new();
    extra.insert(name.trim().to_string(), url.trim().to_string());
    merge_module_sources(account, extra);
}

fn known_module_source(account: &AccountRuntime, name: &str) -> Option<String> {
    let wanted = name.trim().trim_end_matches(".py").to_ascii_lowercase();
    module_sources(account)
        .into_iter()
        .find(|(key, _)| key.to_ascii_lowercase() == wanted)
        .map(|(_, url)| url)
}

pub(crate) fn modules_repo(account: &AccountRuntime) -> String {
    store_get::<String>(account, "loader.modules_repo")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MODULES_REPO.to_string())
}

pub(crate) fn additional_repos(account: &AccountRuntime) -> Vec<String> {
    store_get::<Vec<String>>(account, "loader.additional_repos").unwrap_or_default()
}

pub(crate) fn all_repos(account: &AccountRuntime) -> Vec<String> {
    let mut repos = vec![modules_repo(account)];
    for repo in additional_repos(account) {
        if !repos.iter().any(|item| item == &repo) {
            repos.push(repo);
        }
    }
    repos
}

fn normalize_repo(input: &str) -> String {
    let mut value = input.trim().trim_end_matches('/').to_string();
    if !value.starts_with("http://") && !value.starts_with("https://") {
        value = format!("https://{value}");
    }
    value
}

fn normalize_module_url(input: &str) -> String {
    let mut url = input.trim().to_string();
    if url.starts_with("github.com/") || url.starts_with("gitlab.com/") {
        url = format!("https://{url}");
    }
    if url.contains("github.com/") && url.contains("/blob/") {
        url = url.replace("/blob/", "/raw/");
    }
    if url.contains("gitlab.com/") && url.contains("/-/blob/") {
        url = url.replace("/-/blob/", "/-/raw/");
    }
    url
}

fn is_http_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

async fn http_client(account: &AccountRuntime) -> anyhow::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(40))
        .user_agent("hetor");
    if let Ok(proxy) = account.config.read().map(|cfg| cfg.proxy_url.clone()) {
        if let Some(proxy) = proxy.filter(|value| !value.trim().is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy.trim()) {
                builder = builder.proxy(proxy);
            }
        }
    }
    Ok(builder.build()?)
}

async fn fetch_repo_text(account: &AccountRuntime, url: &str) -> Result<String, String> {
    let client = http_client(account).await.map_err(|err| err.to_string())?;
    let mut request = client.get(url);
    if let Some(auth) = store_get::<String>(account, "loader.basic_auth")
        .filter(|value| value.contains(':'))
    {
        if let Some((user, password)) = auth.split_once(':') {
            request = request.basic_auth(user.trim(), Some(password.trim()));
        }
    }
    let response = request.send().await.map_err(|err| err.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    response.text().await.map_err(|err| err.to_string())
}

pub(crate) async fn fetch_repo_modules(account: &AccountRuntime, repo: &str) -> Vec<String> {
    let base = repo.trim().trim_end_matches('/');
    let Ok(text) = fetch_repo_text(account, &format!("{base}/full.txt")).await else {
        return Vec::new();
    };
    let mut modules: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    modules.sort();
    modules.dedup();
    modules
}

fn repo_module_url(repo: &str, module: &str) -> String {
    let base = repo.trim().trim_end_matches('/');
    let module = module.trim();
    if module.to_ascii_lowercase().ends_with(".py") {
        format!("{base}/{module}")
    } else {
        format!("{base}/{module}.py")
    }
}

async fn find_module_in_repos(account: &AccountRuntime, name: &str) -> Option<String> {
    let wanted = name.trim().trim_end_matches(".py").to_ascii_lowercase();
    for repo in all_repos(account) {
        for module in fetch_repo_modules(account, &repo).await {
            let module_name = module
                .rsplit('/')
                .next()
                .unwrap_or(&module)
                .trim_end_matches(".py")
                .to_ascii_lowercase();
            if module_name == wanted {
                return Some(repo_module_url(&repo, &module));
            }
        }
    }
    None
}

fn module_file_name(input: &str) -> String {
    let cleaned = input
        .split('?')
        .next()
        .unwrap_or(input)
        .split('#')
        .next()
        .unwrap_or(input);
    let base = cleaned.rsplit(['/', '\\']).next().unwrap_or("module.py");
    let stem = base.strip_suffix(".py").unwrap_or(base);
    let safe: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches('_');
    if safe.is_empty() {
        "module.py".to_string()
    } else {
        format!("{safe}.py")
    }
}

async fn install_downloaded(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
    url: &str,
) -> anyhow::Result<()> {
    let lang = ctx.lang;
    let prefix = ctx.account.prefix();
    if let Err(error) = heroku_mods::compile_source(&ctx.account, source, file_name).await {
        tracing::warn!("dlmod: compile failed for {file_name}: {error}");
        return crate::builtin::ai::handle_compile_error(ctx, source, file_name, &error).await;
    }
    if crate::builtin::ai::review_module_direct(ctx, source, file_name).await? {
        return Ok(());
    }
    match install_module_source(&ctx.account, source, file_name).await {
        Ok((meta, installed)) => {
            record_module_source(&ctx.account, &meta.name, url);
            let html = render_loaded_html(lang, &prefix, &meta, &installed);
            let title = format!("Модуль {} загружен", meta.name);
            let description = if meta.description.is_empty() {
                format!("{} · {}", meta.class_name, file_name)
            } else {
                meta.description.clone()
            };
            send_module_panel(ctx, &title, &description, html).await
        }
        Err(error) => {
            tracing::warn!("dlmod: install failed for {file_name}: {error}");
            crate::builtin::ai::handle_install_error(ctx, source, file_name, &error).await
        }
    }
}

pub(crate) async fn install_downloaded_silent(
    account: &AccountRuntime,
    source: &str,
    file_name: &str,
    url: &str,
) -> Result<String, String> {
    heroku_mods::compile_source(account, source, file_name)
        .await
        .map_err(|error| error.to_string())?;
    match install_module_source(account, source, file_name).await {
        Ok((meta, _)) => {
            record_module_source(account, &meta.name, url);
            Ok(meta.name)
        }
        Err(error) => Err(error),
    }
}

impl LoaderModule {
    #[allow(dead_code)]
    async fn list(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let mut rows = Vec::new();
        for module in ctx.registry.modules() {
            let enabled = !ctx.account.is_module_disabled(module.name());
            rows.push(vec![
                module.name().to_string(),
                ctx.registry.commands_of(module.name()).len().to_string(),
                if enabled {
                    format!("{} {}", theme.icons.ok, t(lang, "common.enabled"))
                } else {
                    format!("{} {}", theme.icons.err, t(lang, "common.disabled"))
                },
            ]);
        }
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.module, t(lang, "loader.title")))
            .p(t(lang, "loader.intro"))
            .table(
                vec![
                    t(lang, "loader.module"),
                    t(lang, "loader.commands"),
                    t(lang, "loader.status"),
                ],
                rows,
            )
            .footer(tf(
                lang,
                "loader.footer",
                &[("prefix", &ctx.account.prefix())],
            ));
        ctx.reply_page(page).await
    }

    #[allow(dead_code)]
    async fn toggle(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let args = ctx.arg_list();
        if args.len() < 2 {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }
        let name = args[0].to_lowercase();
        let action = args[1].to_lowercase();
        if ctx.registry.module_by_name(&name).is_none() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "loader.title")))
                .p(tf(lang, "loader.unknown_module", &[("name", &name)]));
            return ctx.reply_page(page).await;
        }
        if action != "enable" && action != "disable" {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        }

        let disabled_now = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            let mut disabled: Vec<String> = store.get("loader.disabled").unwrap_or_default();
            let currently_disabled = disabled.iter().any(|item| item == &name);
            if action == "disable" && !currently_disabled {
                disabled.push(name.clone());
            } else if action == "enable" && currently_disabled {
                disabled.retain(|item| item != &name);
            }
            store.set("loader.disabled", &disabled)?;
            store.save()?;
            action == "disable"
        };

        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "loader.title")))
            .p(if disabled_now {
                tf(lang, "loader.disabled_now", &[("name", &name)])
            } else {
                tf(lang, "loader.enabled_now", &[("name", &name)])
            });
        ctx.reply_page(page).await
    }

    /// `togglemod <module>` flips the module state without an explicit action argument.
    pub(crate) async fn toggle_plain(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let Some(raw) = ctx.first_arg() else {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(tf(lang, "loader.usage_togglemod", &[("prefix", &ctx.account.prefix())]));
            return ctx.reply_page(page).await;
        };
        let name = raw.to_lowercase();
        let native = ctx.registry.module_by_name(&name).is_some();
        if native {
            let message = if lang == Lang::En {
                "Core modules cannot be disabled."
            } else {
                "Основные модули нельзя выключать."
            };
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.warn, t(lang, "loader.title")))
                .p(message.to_string());
            return ctx.reply_page(page).await;
        }
        let heroku = if native {
            None
        } else {
            heroku_mods::scan(&ctx.account).into_iter().find(|module| {
                module.name.eq_ignore_ascii_case(&name)
                    || module.stem.eq_ignore_ascii_case(&name)
                    || module.class_name.eq_ignore_ascii_case(&name)
            })
        };
        if !native && heroku.is_none() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.err, t(lang, "loader.title")))
                .p(tf(lang, "loader.unknown_module", &[("name", &name)]));
            return ctx.reply_page(page).await;
        }
        let display_name = heroku
            .as_ref()
            .map(|module| module.name.clone())
            .unwrap_or_else(|| name.clone());
        let disabled_now = {
            let mut store = ctx
                .account
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
            if let Some(module) = &heroku {
                let mut disabled: Vec<String> = store
                    .get("heroku_modules.disabled")
                    .unwrap_or_default();
                let was_disabled = disabled
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(&module.stem));
                if was_disabled {
                    disabled.retain(|item| !item.eq_ignore_ascii_case(&module.stem));
                } else {
                    disabled.push(module.stem.clone());
                }
                store.set("heroku_modules.disabled", &disabled)?;
                store.save()?;
                !was_disabled
            } else {
                let mut disabled: Vec<String> = store.get("loader.disabled").unwrap_or_default();
                let was_disabled = disabled.iter().any(|item| item == &name);
                if was_disabled {
                    disabled.retain(|item| item != &name);
                } else {
                    disabled.push(name.clone());
                }
                store.set("loader.disabled", &disabled)?;
                store.save()?;
                !was_disabled
            }
        };
        let page = Page::new()
            .h2(format!("{} {}", theme.icons.ok, t(lang, "loader.title")))
            .p(if disabled_now {
                tf(lang, "loader.disabled_now", &[("name", &display_name)])
            } else {
                tf(lang, "loader.enabled_now", &[("name", &display_name)])
            });
        ctx.reply_page(page).await
    }

    async fn list_repo_modules(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let mut html = String::new();
        for repo in all_repos(&ctx.account) {
            let modules = fetch_repo_modules(&ctx.account, &repo).await;
            let names = if modules.is_empty() {
                hk_loader(lang, "no_repo_modules")
            } else {
                modules
                    .iter()
                    .map(|module| escape_html(module.rsplit('/').next().unwrap_or(module).trim_end_matches(".py")))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            html.push_str(&format!(
                "<h3>{}</h3>\n<p> {}</p>\n<blockquote expandable>{}</blockquote>\n",
                hk_loader(lang, "avail_header"),
                escape_html(repo.trim()),
                names
            ));
        }
        let footer = apply_template(
            &hk_loader(lang, "avail_footer"),
            &[("prefix", &escape_html(&prefix))],
        );
        html.push_str(&footer);
        reply_html(ctx, &html).await
    }

    async fn dlmod(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let args: Vec<String> = ctx.args.split_whitespace().map(str::to_string).collect();
        if args.is_empty() {
            return self.list_repo_modules(ctx).await;
        }
        let single = args.len() == 1;
        if !single {
            let html = fill_placeholders(
                &hk_loader(lang, "batch_installing"),
                &[&args.len().to_string()],
            );
            reply_html(ctx, &html).await?;
        }
        let mut loaded: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for arg in &args {
            let (url, file_name) = if is_http_url(arg) {
                (normalize_module_url(arg), module_file_name(arg))
            } else if arg.starts_with("github.com/") || arg.starts_with("gitlab.com/") {
                let normalized = normalize_module_url(arg);
                (normalized.clone(), module_file_name(&normalized))
            } else if let Some(url) = known_module_source(&ctx.account, arg) {
                (url, module_file_name(arg))
            } else {
                match find_module_in_repos(&ctx.account, arg).await {
                    Some(url) => (url, module_file_name(arg)),
                    None => {
                        if single {
                            let template = apply_template(
                                &hk_loader(lang, "no_module"),
                                &[("prefix", &escape_html(&prefix))],
                            );
                            let html = fill_placeholders(&template, &[&escape_html(arg)]);
                            return reply_html(ctx, &html).await;
                        }
                        failed.push(arg.clone());
                        continue;
                    }
                }
            };
            let source = match fetch_repo_text(&ctx.account, &url).await {
                Ok(source) => source,
                Err(err) => {
                    tracing::warn!("dlmod: download failed for {url}: {err}");
                    if single {
                        let template = apply_template(
                            &hk_loader(lang, "download_failed"),
                            &[("prefix", &escape_html(&prefix))],
                        );
                        let html = fill_placeholders(&template, &[&escape_html(arg)]);
                        return reply_html(ctx, &html).await;
                    }
                    failed.push(format!("{arg} ({err})"));
                    continue;
                }
            };
            if single {
                return install_downloaded(ctx, &source, &file_name, &url).await;
            }
            match install_downloaded_silent(&ctx.account, &source, &file_name, &url).await {
                Ok(name) => loaded.push(name),
                Err(err) => {
                    tracing::warn!("dlmod: install failed for {file_name}: {err}");
                    failed.push(format!("{arg} ({err})"));
                }
            }
        }
        let mut html = String::new();
        html.push_str(&format!(
            "<p>{}</p>",
            fill_placeholders(&hk_loader(lang, "batch_loaded"), &[&loaded.len().to_string()])
        ));
        if !loaded.is_empty() {
            let lines = loaded
                .iter()
                .map(|name| format!(" <code>{}</code>", escape_html(name)))
                .collect::<Vec<_>>()
                .join("\n");
            html.push_str(&format!("\n<blockquote expandable>{lines}</blockquote>"));
        }
        if !failed.is_empty() {
            let header = apply_template(
                &hk_loader(lang, "batch_failed"),
                &[("prefix", &escape_html(&prefix))],
            );
            let lines = failed
                .iter()
                .map(|name| format!(" <code>{}</code>", escape_html(name)))
                .collect::<Vec<_>>()
                .join("\n");
            html.push_str(&format!(
                "\n<p>{header}</p>\n<blockquote expandable>{lines}</blockquote>"
            ));
        }
        reply_html(ctx, &html).await
    }

    async fn dlmall(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let repos = all_repos(&ctx.account);
        let mut html = format!("<p>{}</p>\n", hk_loader(lang, "choose_repo"));
        for (index, repo) in repos.iter().enumerate() {
            let row = vec![(
                hetor_core::util::truncate(repo.trim(), 48),
                format!("l:r:{index}"),
            )];
            html.push_str(&crate::botapi::rich_button_row(&row));
            html.push('\n');
        }
        let fallback = html_to_plain(&html);
        ctx.reply_rich_html(html, fallback).await
    }

    async fn add_repo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let raw = ctx.args.trim();
        if raw.is_empty() {
            let html = apply_template(
                &hk_loader(lang, "no_repo"),
                &[("prefix", &escape_html(&prefix))],
            );
            return reply_html(ctx, &html).await;
        }
        let url = normalize_repo(raw);
        let valid = fetch_repo_text(&ctx.account, &format!("{url}/full.txt"))
            .await
            .map(|text| !text.trim().is_empty())
            .unwrap_or(false);
        if !valid {
            let html = fill_placeholders(
                &hk_loader(lang, "repo_invalid"),
                &[&escape_html(&url)],
            );
            return reply_html(ctx, &html).await;
        }
        let mut repos = additional_repos(&ctx.account);
        if repos.iter().any(|repo| repo == &url) {
            let html = fill_placeholders(
                &hk_loader(lang, "repo_exists"),
                &[&escape_html(&url)],
            );
            return reply_html(ctx, &html).await;
        }
        repos.push(url.clone());
        store_set(&ctx.account, "loader.additional_repos", &repos)?;
        let html = fill_placeholders(&hk_loader(lang, "repo_added"), &[&escape_html(&url)]);
        reply_html(ctx, &html).await
    }

    async fn del_repo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let raw = ctx.args.trim();
        if raw.is_empty() {
            let html = apply_template(
                &hk_loader(lang, "no_repo_del"),
                &[("prefix", &escape_html(&prefix))],
            );
            return reply_html(ctx, &html).await;
        }
        let url = normalize_repo(raw);
        let mut repos = additional_repos(&ctx.account);
        let Some(index) = repos.iter().position(|repo| repo == &url) else {
            let template = apply_template(
                &hk_loader(lang, "repo_not_exists"),
                &[("prefix", &escape_html(&prefix))],
            );
            let html = fill_placeholders(&template, &[&escape_html(&url)]);
            return reply_html(ctx, &html).await;
        };
        repos.remove(index);
        store_set(&ctx.account, "loader.additional_repos", &repos)?;
        let html = fill_placeholders(&hk_loader(lang, "repo_deleted"), &[&escape_html(&url)]);
        reply_html(ctx, &html).await
    }

    async fn load_mod(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let reply_file = if ctx.reply_to.is_some() {
            ctx.reply_file().await?
        } else {
            None
        };
        let Some((name, bytes)) = reply_file else {
            let html = apply_template(&hk_loader(lang, "provide_module"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };
        tracing::debug!("loadmod: file {name:?} bytes={}", bytes.len());
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
            let html = apply_template(&hk_loader(lang, "load_failed"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        }
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => return reply_html(ctx, &hk_loader(lang, "bad_unicode")).await,
        };
        let raw_name = name.rsplit(['/', '\\']).next().unwrap_or("module.py");
        let mut file_name: String = raw_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if !file_name.to_lowercase().ends_with(".py") {
            file_name.push_str(".py");
        }
        if file_name == ".py" {
            file_name = "module.py".to_string();
        }
        let dir = heroku_mods::modules_dir(&ctx.account.paths.root);
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(&file_name);
        let Some(_meta) = heroku_mods::parse_module(&source, &target) else {
            tracing::warn!(
                "loadmod: parse failed for {file_name:?}, source head={:?}",
                source.chars().take(80).collect::<String>()
            );
            let html = apply_template(&hk_loader(lang, "load_failed"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };

        // Module compiler: verify syntax before anything is written or imported.
        if let Err(error) = heroku_mods::compile_source(&ctx.account, &source, &file_name).await {
            tracing::warn!("loadmod: compile failed for {file_name}: {error}");
            return crate::builtin::ai::handle_compile_error(ctx, &source, &file_name, &error).await;
        }
        // Built-in AI guard: malicious-code check and static errors review.
        if crate::builtin::ai::review_module_direct(ctx, &source, &file_name).await? {
            return Ok(());
        }

        match install_module_source(&ctx.account, &source, &file_name).await {
            Ok((meta, installed)) => {
                let html = render_loaded_html(lang, &prefix, &meta, &installed);
                let title = format!("Модуль {} загружен", meta.name);
                let description = if meta.description.is_empty() {
                    format!("{} · {}", meta.class_name, file_name)
                } else {
                    meta.description.clone()
                };
                send_module_panel(ctx, &title, &description, html).await
            }
            Err(error) => {
                tracing::warn!("loadmod: install failed for {file_name}: {error}");
                crate::builtin::ai::handle_install_error(ctx, &source, &file_name, &error).await
            }
        }
    }

    async fn unload_mod(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let args = ctx.arg_list();
        let mut force = false;
        let mut names: Vec<String> = Vec::new();
        for arg in &args {
            if *arg == "-f" || *arg == "--force" {
                force = true;
                continue;
            }
            for part in arg.split(',') {
                let part = part.trim();
                if !part.is_empty() {
                    names.push(part.to_string());
                }
            }
        }
        if names.is_empty() && ctx.reply_to.is_some() {
            if let Ok(Some((file_name, bytes))) = ctx.reply_file().await {
                let stem = file_name.trim_end_matches(".py");
                if !stem.is_empty() {
                    names.push(stem.to_string());
                }
                if let Ok(source) = String::from_utf8(bytes) {
                    if let Some(meta) = heroku_mods::parse_module(&source, Path::new(&file_name)) {
                        names.push(meta.class_name);
                        names.push(meta.name);
                    }
                }
            }
        }
        if names.is_empty() {
            let html = apply_template(&hk_loader(lang, "no_class"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        }
        if names.iter().any(|name| {
            ctx.registry
                .module_by_name(&name.to_lowercase())
                .is_some()
        }) {
            let message = if lang == Lang::En {
                "Core modules cannot be unloaded."
            } else {
                "Основные модули нельзя выгрузить."
            };
            let page = Page::new()
                .h2(format!("{} {}", ctx.account.theme().icons.warn, t(lang, "loader.title")))
                .p(message.to_string());
            return ctx.reply_page(page).await;
        }
        let modules = heroku_mods::scan(&ctx.account);
        let mut unloaded: Vec<HModule> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        for wanted in &names {
            let found = modules.iter().find(|module| {
                module.class_name.eq_ignore_ascii_case(wanted)
                    || module.name.eq_ignore_ascii_case(wanted)
                    || module.stem.eq_ignore_ascii_case(wanted)
            });
            let Some(module) = found else {
                continue;
            };
            if unloaded
                .iter()
                .any(|item| item.stem.eq_ignore_ascii_case(&module.stem))
            {
                continue;
            }
            match heroku_mods::unload_module(module) {
                Ok(()) => {
                    if force {
                        clear_heroku_db(&ctx.account, &module.stem)?;
                    }
                    unloaded.push(module.clone());
                }
                Err(err) => {
                    tracing::warn!("unload module {} failed: {err}", module.stem);
                    missing.push(wanted.clone());
                }
            }
        }
        if unloaded.is_empty() {
            let names_text = if names.is_empty() {
                missing.join(", ")
            } else {
                names.join(", ")
            };
            let html = apply_template(
                &fill_placeholders(
                    &hk_loader(lang, "not_unloaded"),
                    &[&escape_html(&names_text)],
                ),
                &[("prefix", &prefix)],
            );
            return reply_html(ctx, &html).await;
        }
        let ok_icon = ctx.account.theme().icons.ok.clone();
        let mut html = String::new();
        for module in &unloaded {
            html.push_str(&fill_placeholders(
                &hk_loader(lang, "unloaded"),
                &[&ok_icon, &escape_html(&module.class_name)],
            ));
            html.push('\n');
        }
        reply_html(ctx, &html).await
    }

    async fn ml(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let prefix = ctx.account.prefix();
        let Some(raw) = ctx.first_arg() else {
            let html = apply_template(&hk_loader(lang, "args"), &[("prefix", &prefix)]);
            return reply_html(ctx, &html).await;
        };
        let wanted = raw.trim();
        let modules = heroku_mods::scan(&ctx.account);
        if let Some(module) = modules.iter().find(|module| {
            module.class_name.eq_ignore_ascii_case(wanted)
                || module.name.eq_ignore_ascii_case(wanted)
                || module.stem.eq_ignore_ascii_case(wanted)
        }) {
            let caption = ctx
                .account
                .sanitize_text(format!("{} ({})", module.name, module.class_name));
            ctx.account
                .tg
                .send_document(
                    ctx.peer,
                    &module.file,
                    Some(caption).filter(|value| !value.is_empty()),
                    ctx.reply_target(),
                )
                .await?;
            return Ok(());
        }
        if let Some(native) = ctx.registry.module_by_name(&wanted.to_lowercase()) {
            let html = apply_template(
                &hk_loader(lang, "file_core"),
                &[("class_name", native.name()), ("prefix", &prefix), ("not_exact", "")],
            );
            return reply_html(ctx, &html).await;
        }
        let html = apply_template(
            &fill_placeholders(&hk_loader(lang, "not_unloaded"), &[&escape_html(wanted)]),
            &[("prefix", &prefix)],
        );
        reply_html(ctx, &html).await
    }

    async fn clear_modules(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let modules = heroku_mods::scan(&ctx.account);
        let mut names = Vec::new();
        let mut count = 0usize;
        for module in modules {
            if heroku_mods::unload_module(&module).is_ok() {
                count += 1;
                names.push(escape_html(&module.class_name));
            }
        }
        let html = apply_template(
            &apply_template(
                &hk_loader(lang, "modules_unloaded"),
                &[("unloaded_num", &count.to_string())],
            ),
            &[("unloaded", &names.join("\n"))],
        );
        reply_html(ctx, &html).await
    }

}

/// Writes the module file, installs dependencies and verifies imports.
pub(crate) async fn install_module_source(
    account: &AccountRuntime,
    source: &str,
    file_name: &str,
) -> Result<(HModule, Vec<String>), String> {
    let dir = heroku_mods::modules_dir(&account.paths.root);
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let target = dir.join(file_name);
    let Some(meta) = heroku_mods::parse_module(source, &target) else {
        return Err("Не удалось распознать модуль: не найден класс loader.Module или команды".to_string());
    };
    if account.registry.module_by_name(&meta.name.to_lowercase()).is_some()
        || account.registry.module_by_name(&meta.stem.to_lowercase()).is_some()
        || account.registry.module_by_name(&meta.class_name.to_lowercase()).is_some()
    {
        return Err("Основной модуль нельзя загрузить как внешний.".to_string());
    }
    hetor_core::util::atomic_write(&target, source.as_bytes()).map_err(|err| err.to_string())?;
    let mut installed: Vec<String> = Vec::new();
    if !meta.requires.is_empty() {
        if let Err(err) = heroku_mods::install_requirements(&meta.requires).await {
            let _ = std::fs::remove_file(&target);
            let packages = meta.requires.join(", ");
            return Err(format!("Не удалось установить зависимости ({packages}): {err}"));
        }
        installed.extend(meta.requires.iter().cloned());
    }
    let mut last_error = String::new();
    for _ in 0..6 {
        match heroku_mods::check_import(account, &meta).await {
            heroku_mods::ImportCheck::Ok => {
                last_error.clear();
                break;
            }
            heroku_mods::ImportCheck::Missing(name) => {
                let Some(package) = heroku_mods::pip_package_for_import(&name) else {
                    last_error = format!("Не найден обязательный модуль Python: {name}");
                    break;
                };
                tracing::info!("loadmod: installing missing library {package} for {}", meta.stem);
                if let Err(err) = heroku_mods::install_requirements(&[package.clone()]).await {
                    last_error = format!("Не удалось установить зависимость {package}: {err}");
                    break;
                }
                if !installed.iter().any(|item| item.eq_ignore_ascii_case(&package)) {
                    installed.push(package);
                }
            }
            heroku_mods::ImportCheck::Failed(err) => {
                last_error = err;
                break;
            }
        }
    }
    if !last_error.is_empty() {
        let _ = std::fs::remove_file(&target);
        return Err(last_error);
    }
    Ok((meta, installed))
}

fn hk_loader(lang: Lang, key: &str) -> String {
    t(lang, &format!("hk.loader.{key}"))
}

fn hk_section(lang: Lang, section: &str, key: &str) -> String {
    t(lang, &format!("hk.{section}.{key}"))
}

pub(crate) fn render_loaded_html(lang: Lang, prefix: &str, meta: &HModule, installed: &[String]) -> String {
    let undoc = hk_section(lang, "loader", "undoc");
    let mut commands = meta.commands.clone();
    commands.sort_by_key(|command| command.name.to_lowercase());
    let mut lines: Vec<String> = Vec::new();
    for command in &commands {
        let mut cmd_html = format!("<code>{}{}</code>", escape_html(prefix), escape_html(&command.name));
        if !command.aliases.is_empty() {
            let aliases = command
                .aliases
                .iter()
                .map(|alias| format!("<code>{}{}</code>", escape_html(prefix), escape_html(alias)))
                .collect::<Vec<_>>()
                .join(", ");
            cmd_html.push_str(&format!(" ({aliases})"));
        }
        let description = if command.description.trim().is_empty() {
            undoc.clone()
        } else {
            escape_html(command.description.trim())
        };
        lines.push(format!(" {cmd_html} — {description}"));
    }
    let commands_block = if lines.is_empty() {
        String::new()
    } else {
        format!("\n<blockquote expandable>{}</blockquote>", lines.join("<br>"))
    };
    let description_block = if meta.description.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\n<blockquote><i> {}</i></blockquote>",
            escape_html(meta.description.trim())
        )
    };
    let version = meta
        .version
        .as_ref()
        .map(|version| format!(" <b><i>(v{})</i></b>", escape_html(version)))
        .unwrap_or_default();
    let faces = [
        "ヽ(๑ܫ๑)ﾉ",
        "(ᴥʋ)",
        "ᕙ(`´)ᕗ",
        "(‿)",
        "٩(^ᴗ^)۶",
        "ʕ•ᴥ•ʔ",
    ];
    let face = faces[rand::random_range(0..faces.len())];
    let developer = meta
        .developer
        .as_ref()
        .map(|developer| {
            format!(
                "\n\n{}",
                fill_placeholders(
                    &hk_section(lang, "loader", "developer"),
                    &[&escape_html(developer.trim())]
                )
            )
        })
        .unwrap_or_default();
    let dependencies: Vec<String> = if installed.is_empty() {
        meta.requires.clone()
    } else {
        installed.to_vec()
    };
    let depends = if dependencies.is_empty() {
        String::new()
    } else {
        let list = dependencies
            .iter()
            .map(|dependency| format!(" <code>{}</code>", escape_html(dependency)))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "\n\n{}",
            fill_placeholders(&hk_section(lang, "loader", "depends_from"), &[&list])
        )
    };
    let template = fill_placeholders(
        &hk_section(lang, "loader", "loaded"),
        &[
            &escape_html(&meta.name),
            &version,
            face,
            &description_block,
            &commands_block,
            "",
            &developer,
            &depends,
            "",
            "",
            "",
        ],
    );
    let mut html = String::new();
    if let Some(banner) = meta.banner.as_ref() {
        html.push_str(&format!(
            "<p><a href=\"{}\">{}</a></p>\n",
            hetor_core::util::escape_attr(banner),
            escape_html(&t(lang, "help.ui_banner"))
        ));
    }
    html.push_str(&template);
    html.push_str(&format!(
        "\n<p><code>{}</code> · <code>{}.py</code></p>",
        escape_html(&meta.class_name),
        escape_html(&meta.stem)
    ));
    html
}

async fn send_module_panel(
    ctx: &CommandContext,
    _title: &str,
    _description: &str,
    html: String,
) -> anyhow::Result<()> {
    ctx.account.answer_html(ctx, html, true).await
}

async fn reply_html(ctx: &CommandContext, html: &str) -> anyhow::Result<()> {
    let fallback = html_to_plain(html);
    ctx.reply_rich_html(html.to_string(), fallback).await
}

/// Handles `l:r:<index>` callbacks from the `.dlmall` repository picker.
pub(crate) async fn handle_callback(
    account: &AccountRuntime,
    api: &crate::botapi::BotApi,
    cb_id: &str,
    data: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let Some(index) = data
        .strip_prefix("l:r:")
        .and_then(|value| value.parse::<usize>().ok())
    else {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    };
    let repos = all_repos(account);
    let Some(repo) = repos.get(index).cloned() else {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    };
    let lang = account.lang();
    let prefix = account.prefix();
    let installing = account.sanitize_html(hk_loader(lang, "installing_all_from_repo"));
    let _ = crate::builtin::help::edit_panel(
        api,
        inline_message_id,
        chat_id,
        message_id,
        &installing,
    )
    .await;
    api.answer_callback(cb_id, "", false).await;

    let modules = fetch_repo_modules(account, &repo).await;
    if modules.is_empty() {
        let html = account.sanitize_html(hk_loader(lang, "dlm_all_from_repo_error_nomods"));
        let _ = crate::builtin::help::edit_panel(api, inline_message_id, chat_id, message_id, &html).await;
        return Ok(());
    }
    let total = modules.len();
    let mut failed: Vec<String> = Vec::new();
    for module in &modules {
        let url = repo_module_url(&repo, module);
        let short = module.rsplit('/').next().unwrap_or(module).to_string();
        match fetch_repo_text(account, &url).await {
            Ok(source) => {
                let file_name = module_file_name(module);
                if let Err(err) = install_downloaded_silent(account, &source, &file_name, &url).await {
                    tracing::warn!("dlmall: install failed for {file_name}: {err}");
                    failed.push(short);
                }
            }
            Err(err) => {
                tracing::warn!("dlmall: download failed for {url}: {err}");
                failed.push(short);
            }
        }
    }
    let html = if failed.len() == total {
        let template = apply_template(
            &hk_loader(lang, "dlm_all_from_repo_error_none"),
            &[("prefix", &escape_html(&prefix))],
        );
        fill_placeholders(&template, &[&total.to_string()])
    } else if !failed.is_empty() {
        let list = failed
            .iter()
            .map(|name| format!(" <code>{}</code>", escape_html(name)))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{}\n<blockquote expandable>{}</blockquote>",
            hk_loader(lang, "dlm_all_from_repo_error_somemods"),
            list
        )
    } else {
        hk_loader(lang, "installed_all_from_repo")
    };
    let html = account.sanitize_html(html);
    let _ = crate::builtin::help::edit_panel(api, inline_message_id, chat_id, message_id, &html).await;
    Ok(())
}

fn clear_heroku_db(account: &AccountRuntime, stem: &str) -> anyhow::Result<()> {
    let mut store = account
        .store
        .lock()
        .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
    let prefix = format!("hmod.{}.", stem.to_lowercase());
    let keys: Vec<String> = store
        .snapshot()
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    for key in keys {
        store.remove(&key);
    }
    store.save()?;
    Ok(())
}
