//! Port of Heroku `heroku_info.py`.

use std::time::Instant;

use async_trait::async_trait;
use sheo_core::util::{escape_html, heroku_uptime, html_to_plain};
use sheo_core::{Permission, t};

use crate::registry::{CommandContext, CommandDef, Module};

const DEFAULT_BANNER: &str =
    "https://raw.githubusercontent.com/annreya/SheoUB/main/assets/sheoub-banner.jpg";
const DEFAULT_BANNER_BYTES: &[u8] = include_bytes!("../../../../assets/sheoub-banner.jpg");

pub struct InfoModule;

#[async_trait]
impl Module for InfoModule {
    fn name(&self) -> &'static str {
        "info"
    }

    fn description_key(&self) -> &'static str {
        "hk.heroku_info._cls_doc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("info", "hk.heroku_info._cmd_doc_info")
                .permission(Permission::Owner),
            CommandDef::new("ubinfo", "hk.heroku_info._cmd_doc_ubinfo")
                .permission(Permission::Owner),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        match ctx.command {
            "ubinfo" => self.ubinfo(ctx).await,
            "info" => self.info(ctx).await,
            _ => Ok(()),
        }
    }
}

fn store_string(account: &crate::runtime::AccountRuntime, key: &str) -> Option<String> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(key))
}

fn os_name() -> String {
    match std::env::consts::OS {
        "windows" => "Windows".to_string(),
        "macos" => "macOS".to_string(),
        "linux" => "Linux".to_string(),
        other => other.to_string(),
    }
}

fn platform_emoji(platform: bool) -> String {
    match std::env::consts::OS {
        "windows" => {
            if platform {
                "<tg-emoji emoji-id=5469825590884310445>💻</tg-emoji>".to_string()
            } else {
                "💻".to_string()
            }
        }
        "linux" => "🐧".to_string(),
        "macos" => "🍏".to_string(),
        "android" => "📱".to_string(),
        "ios" => "📱".to_string(),
        _ => "🪐".to_string(),
    }
}

async fn fetch_banner_bytes(
    account: &crate::runtime::AccountRuntime,
    url: &str,
) -> Option<Vec<u8>> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    if url == DEFAULT_BANNER {
        return Some(DEFAULT_BANNER_BYTES.to_vec());
    }
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20));
    if let Ok(proxy) = account.config.read().map(|cfg| cfg.proxy_url.clone()) {
        if let Some(proxy) = proxy.filter(|value| !value.trim().is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy.trim()) {
                builder = builder.proxy(proxy);
            }
        }
    }
    let client = builder.build().ok()?;
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?.to_vec();
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return None;
    }
    Some(bytes)
}

/// Sends the `.info` card: outgoing messages are edited in place (photo caption or HTML),
/// incoming commands get a new reply.
async fn send_info_html(
    ctx: &CommandContext,
    html: String,
    photo: Option<Vec<u8>>,
    banner_url: &str,
) -> anyhow::Result<()> {
    let account = &ctx.account;
    let html = account.sanitize_html(html);
    let fallback = account.sanitize_text(html_to_plain(&html));
    let reply_to = if ctx.message_id > 0 {
        Some(ctx.message_id)
    } else {
        None
    };
    let too_long_for_caption = html_to_plain(&html).chars().count() > 900;
    if ctx.outgoing && ctx.message_id > 0 && !too_long_for_caption {
        if let Some(bytes) = photo.as_ref() {
            if account
                .tg
                .edit_photo_html(ctx.peer, ctx.message_id, bytes, html.clone())
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    if too_long_for_caption && photo.is_some() && !banner_url.trim().is_empty() {
        let rich_html = format!(
            "<blockquote><figure><img src=\"{}\"/></figure></blockquote>\n{}",
            sheo_core::util::escape_attr(banner_url.trim()),
            html
        );
        if account.bot_api().is_some()
            && crate::inline_panel::send_article(
                account,
                ctx.peer,
                ctx.chat_id,
                "Info",
                "SheoUB",
                rich_html,
            )
            .await
            .is_ok()
        {
            if ctx.outgoing && ctx.message_id > 0 {
                let _ = account.tg.delete_message(ctx.peer, ctx.message_id).await;
            }
            return Ok(());
        }
    }
    if ctx.outgoing && ctx.message_id > 0 {
        if account
            .tg
            .edit_html(ctx.peer, ctx.message_id, html.clone())
            .await
            .is_ok()
        {
            return Ok(());
        }
    }
    if let Some(bytes) = photo.as_ref() {
        if account
            .tg
            .send_photo_html(ctx.peer, bytes, html.clone(), reply_to)
            .await
            .is_ok()
        {
            return Ok(());
        }
    }
    if account
        .tg
        .send_html(ctx.peer, html.clone(), reply_to, false)
        .await
        .is_ok()
    {
        return Ok(());
    }
    account
        .tg
        .send_text(ctx.peer, fallback, reply_to, false)
        .await?;
    Ok(())
}


fn venv_pyvenv_cfg(account: &crate::runtime::AccountRuntime) -> Option<String> {
    for rel in ["venv/pyvenv.cfg", ".venv/pyvenv.cfg"] {
        let path = account.paths.root.join(rel);
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                if let Some(value) = line.trim().strip_prefix("version") {
                    if let Some(rest) = value.trim_start().strip_prefix('=') {
                        let version = rest.trim();
                        if !version.is_empty() {
                            return Some(version.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn htl_version(account: &crate::runtime::AccountRuntime) -> Option<String> {
    for rel in ["venv/Lib/site-packages", ".venv/Lib/site-packages", "venv/lib/python3.14/site-packages"] {
        let dir = account.paths.root.join(rel);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(rest) = name.strip_prefix("herokutl-") {
                    if let Some(version) = rest.strip_suffix(".dist-info") {
                        return Some(version.to_string());
                    }
                }
            }
        }
    }
    None
}

fn kernel_version() -> String {
    if let Ok(value) = std::env::var("OS") {
        if !value.trim().is_empty() {
            return value;
        }
    }
    if let Ok(value) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    os_name()
}

#[cfg(windows)]
fn ram_usage_mb() -> Option<f64> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    fn to_u64(ft: FileTime) -> u64 {
        ((ft.high as u64) << 32) | ft.low as u64
    }
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        peak_working_set_size: 0,
        working_set_size: 0,
        quota_peak_paged_pool_usage: 0,
        quota_paged_pool_usage: 0,
        quota_peak_non_paged_pool_usage: 0,
        quota_non_paged_pool_usage: 0,
        pagefile_usage: 0,
        peak_pagefile_usage: 0,
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<ProcessMemoryCounters>() as u32,
        )
    };
    let _ = to_u64(FileTime { low: 0, high: 0 });
    if ok == 0 {
        None
    } else {
        Some(counters.working_set_size as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(windows)]
fn system_times() -> Option<(u64, u64, u64)> {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    fn to_u64(ft: FileTime) -> u64 {
        ((ft.high as u64) << 32) | ft.low as u64
    }
    unsafe extern "system" {
        fn GetSystemTimes(
            idle: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let mut idle = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        None
    } else {
        Some((to_u64(idle), to_u64(kernel), to_u64(user)))
    }
}

#[cfg(windows)]
fn cpu_usage_percent() -> f64 {
    use std::sync::Mutex;
    static PREV: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);
    let Some((idle, kernel, user)) = system_times() else {
        return 0.0;
    };
    let Ok(mut guard) = PREV.lock() else {
        return 0.0;
    };
    let result = match *guard {
        Some((prev_idle, prev_kernel, prev_user)) => {
            let idle_delta = idle.saturating_sub(prev_idle);
            let total_delta = kernel.saturating_sub(prev_kernel) + user.saturating_sub(prev_user);
            if total_delta > 0 {
                let busy = total_delta.saturating_sub(idle_delta);
                (busy as f64 / total_delta as f64) * 100.0
            } else {
                0.0
            }
        }
        None => 0.0,
    };
    *guard = Some((idle, kernel, user));
    result
}

#[cfg(not(windows))]
fn cpu_usage_percent() -> f64 {
    0.0
}

#[cfg(not(windows))]
fn ram_usage_mb() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages as f64 * 4096.0 / (1024.0 * 1024.0))
}

impl InfoModule {
    async fn ubinfo(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let html = t(ctx.lang, "hk.heroku_info.desc");
        ctx.account.answer_html(ctx, html, true).await
    }

    async fn info(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let start = Instant::now();
        let lang = ctx.lang;
        let account = &ctx.account;
        let banner_url = store_string(account, "info.banner_url")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BANNER.to_string());
        let custom_message = store_string(account, "info.custom_message")
            .filter(|value| !value.trim().is_empty() && !value.trim().eq_ignore_ascii_case("none"));
        let template = custom_message
            .clone()
            .unwrap_or_else(|| t(lang, "hk.heroku_info.info_message"));
        let ping_emoji = store_string(account, "info.ping_emoji").unwrap_or_else(|| "🪐".to_string());
        if custom_message
            .as_deref()
            .map(|value| value.contains("{ping}"))
            .unwrap_or(false)
        {
            let initial = {
                let cleaned = account.sanitize_text(ping_emoji);
                if cleaned.trim().is_empty() {
                    "…".to_string()
                } else {
                    cleaned
                }
            };
            if ctx.outgoing && ctx.message_id > 0 {
                let _ = account.tg.edit_text(ctx.peer, ctx.message_id, initial).await;
            }
        }
        let me_name = escape_html(&account.user.full_name()).replace('{', "").replace('}', "");
        let me = format!(
            "<b><a href=\"tg://user?id={}\">{}</a></b>",
            account.id, me_name
        );
        let version = format!("<i>{}</i>", env!("CARGO_PKG_VERSION"));
        let rust_ver = env!("SHEO_RUSTC_VERSION").to_string();
        let prefix = format!("«<code>{}</code>»", escape_html(&account.prefix()));
        let uptime = heroku_uptime(account.uptime().as_secs());
        let host_platform = os_name();
        let kernel = kernel_version();
        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "unknown".to_string());
        let user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown".to_string());
        let python_ver = venv_pyvenv_cfg(account).unwrap_or_else(|| "—".to_string());
        let htl_ver = htl_version(account).unwrap_or_else(|| "—".to_string());
        let cores = std::thread::available_parallelism()
            .map(|value| value.get())
            .unwrap_or(0);
        let cpu_percent = cpu_usage_percent();
        let cpu = format!("{cores} logical core(-s); {cpu_percent:.0}% total");
        let cpu_usage = format!("{cpu_percent:.2}");
        let ram_usage = ram_usage_mb()
            .map(|mb| format!("{mb:.1} MB"))
            .unwrap_or_else(|| "—".to_string());
        let upd = t(lang, "hk.heroku_info.up-to-date");
        let banner_trimmed = banner_url.trim().to_string();
        let ping = format!("{:.3}", start.elapsed().as_secs_f64() * 1000.0);
        let values: Vec<(&str, String)> = vec![
            ("banner_url", escape_html(&banner_trimmed)),
            ("me", me.clone()),
            ("version", version.clone()),
            ("build", "https://github.com/annreya/SheoUB".to_string()),
            ("prefix", prefix.clone()),
            ("platform", host_platform.clone()),
            ("platform_emoji", platform_emoji(true)),
            ("upd", upd.clone()),
            ("python_ver", escape_html(&python_ver)),
            ("uptime", uptime.clone()),
            ("cpu_usage", cpu_usage.clone()),
            ("ram_usage", escape_html(&ram_usage)),
            ("branch", "main".to_string()),
            ("hostname", hostname.clone()),
            ("user", user.clone()),
            ("os", host_platform.clone()),
            ("kernel", escape_html(&kernel)),
            ("htl_ver", escape_html(&htl_ver)),
            ("rust_ver", escape_html(&rust_ver)),
            ("git_status", String::new()),
            ("cpu", escape_html(&cpu)),
            ("ping", ping.clone()),
            ("img", String::new()),
        ];
        let platform_prefix = if account.is_premium() {
            platform_emoji(true)
        } else {
            String::new()
        };
        let fill = |text: &str, report_missing: bool| -> String {
            let mut out = text.to_string();
            if out.contains("{}") {
                out = out.replacen("{}", &platform_prefix, 1);
            }
            for (key, value) in &values {
                out = out.replace(&format!("{{{key}}}"), value);
            }
            if report_missing {
                let mut rest: String = out.clone();
                let mut result = String::new();
                while let Some(pos) = rest.find('{') {
                    let after = rest[pos + 1..].to_string();
                    if let Some(end) = after.find('}') {
                        let name = &after[..end];
                        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                            result.push_str(&rest[..pos]);
                            let placeholder = format!("{{{name}}}");
                            let replacement = t(lang, "hk.heroku_info.missing_placeholder")
                                .replace("{placeholder}", &escape_html(&placeholder))
                                .replace("{prefix}", &escape_html(&ctx.account.prefix()));
                            result.push_str(&replacement);
                            rest = after[end + 1..].to_string();
                            continue;
                        }
                    }
                    let ch = rest.chars().next().unwrap();
                    result.push(ch);
                    rest = rest[ch.len_utf8()..].to_string();
                }
                result.push_str(&rest);
                out = result;
            }
            out
        };
        let mut html = fill(&template, custom_message.is_some());
        if custom_message.is_some() {
            html = html.replace("\r\n", "<br>").replace('\n', "<br>");
        }
        if !template.contains("{rust_ver}") {
            html.push_str(&format!(
                "\n<blockquote>🦀 <b>Rust</b>: <code>{}</code></blockquote>",
                escape_html(&rust_ver)
            ));
        }
        let photo = if banner_trimmed.is_empty() {
            None
        } else {
            fetch_banner_bytes(account, &banner_trimmed).await
        };
        send_info_html(ctx, html, photo, &banner_trimmed).await
    }
}
