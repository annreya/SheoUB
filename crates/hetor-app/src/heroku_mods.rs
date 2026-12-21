//! Heroku (Python) module compatibility.
//!
//! `.py` modules written for the reference Python userbot are discovered in
//! `<data>/heroku_modules/`. Their metadata (module name, description, commands, aliases)
//! is parsed so they appear in the interactive `.help` panel with management actions
//! (send file, unload, hide, enable/disable). Commands run through an embedded Python
//! compatibility shim (`heroku_runtime/`) that talks back to the Rust side and reuses the
//! already authorized account session — no new Telegram session is ever created.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::sync::{oneshot, Mutex as AsyncMutex};

use grammers_tl_types as tl;
use serde_json::{Value, json};
use hetor_core::util::{html_to_plain, truncate};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::{debug, info, warn};

use crate::runtime::AccountRuntime;
use hetor_tl::PeerRef;

const RUNTIME_FILES: &[(&str, &str)] = &[
    ("heroku/__init__.py", include_str!("heroku_runtime/heroku/__init__.py")),
    ("heroku/loader.py", include_str!("heroku_runtime/heroku/loader.py")),
    ("heroku/utils.py", include_str!("heroku_runtime/heroku/utils.py")),
    ("heroku/types.py", include_str!("heroku_runtime/heroku/types.py")),
    ("heroku/validators.py", include_str!("heroku_runtime/heroku/validators.py")),
    ("heroku/inline/__init__.py", include_str!("heroku_runtime/heroku/inline/__init__.py")),
    ("heroku/inline/types.py", include_str!("heroku_runtime/heroku/inline/types.py")),
    ("heroku/main.py", include_str!("heroku_runtime/heroku/main.py")),
    ("heroku/modules/__init__.py", include_str!("heroku_runtime/heroku/modules/__init__.py")),
    ("herokutl/__init__.py", include_str!("heroku_runtime/herokutl/__init__.py")),
    ("herokutl/errors.py", include_str!("heroku_runtime/herokutl/errors.py")),
    ("herokutl/types.py", include_str!("heroku_runtime/herokutl/types.py")),
    ("herokutl/utils.py", include_str!("heroku_runtime/herokutl/utils.py")),
    ("herokutl/functions/__init__.py", include_str!("heroku_runtime/herokutl/functions/__init__.py")),
    ("herokutl/functions/channels.py", include_str!("heroku_runtime/herokutl/functions/channels.py")),
    ("herokutl/functions/account.py", include_str!("heroku_runtime/herokutl/functions/account.py")),
    ("herokutl/functions/contacts.py", include_str!("heroku_runtime/herokutl/functions/contacts.py")),
    ("herokutl/tl/__init__.py", include_str!("heroku_runtime/herokutl/tl/__init__.py")),
    ("herokutl/tl/types.py", include_str!("heroku_runtime/herokutl/tl/types.py")),
    ("herokutl/tl/functions/__init__.py", include_str!("heroku_runtime/herokutl/tl/functions/__init__.py")),
    ("herokutl/tl/functions/channels.py", include_str!("heroku_runtime/herokutl/tl/functions/channels.py")),
    ("herokutl/tl/functions/account.py", include_str!("heroku_runtime/herokutl/tl/functions/account.py")),
    ("herokutl/tl/functions/contacts.py", include_str!("heroku_runtime/herokutl/tl/functions/contacts.py")),
    ("hetor_host.py", include_str!("heroku_runtime/hetor_host.py")),
];

#[derive(Clone, Debug)]
pub struct HCommand {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct HModule {
    /// Display name (`strings["name"]` or the file stem).
    pub name: String,
    pub stem: String,
    pub class_name: String,
    pub file: PathBuf,
    pub description: String,
    pub commands: Vec<HCommand>,
    pub disabled: bool,
    pub version: Option<String>,
    pub developer: Option<String>,
    pub banner: Option<String>,
    pub requires: Vec<String>,
}

impl HModule {
    pub fn find_command(&self, invoked: &str) -> Option<&HCommand> {
        self.commands.iter().find(|command| {
            command.name.eq_ignore_ascii_case(invoked)
                || command
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(invoked))
        })
    }
}

pub fn modules_dir(root: &Path) -> PathBuf {
    root.join("heroku_modules")
}

pub fn unloaded_dir(root: &Path) -> PathBuf {
    modules_dir(root).join("unloaded")
}

/// Moves a loaded Heroku module file into `<data>/heroku_modules/unloaded/`.
pub fn unload_module(module: &HModule) -> anyhow::Result<()> {
    let Some(parent) = module.file.parent() else {
        anyhow::bail!("invalid module path");
    };
    let target_dir = parent.join("unloaded");
    std::fs::create_dir_all(&target_dir)?;
    let Some(file_name) = module.file.file_name() else {
        anyhow::bail!("invalid module file name");
    };
    let target = target_dir.join(file_name);
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&module.file, &target)?;
    Ok(())
}

fn warn_once(path: &Path, state: &str, message: &str) {
    static WARNED: OnceLock<std::sync::Mutex<HashSet<String>>> = OnceLock::new();
    let key = format!("{}::{}", path.display(), state);
    let set = WARNED.get_or_init(|| std::sync::Mutex::new(HashSet::new()));
    if let Ok(mut guard) = set.lock() {
        if !guard.insert(key) {
            return;
        }
    }
    warn!("модуль {}: {message}", path.file_name().and_then(|name| name.to_str()).unwrap_or("?"));
}

/// Lists Heroku modules found in `<data>/heroku_modules/` (top level only).
pub fn scan(account: &AccountRuntime) -> Vec<HModule> {
    let dir = modules_dir(&account.paths.root);
    let disabled: Vec<String> = account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<Vec<String>>("heroku_modules.disabled"))
        .unwrap_or_default();
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()).map(str::to_lowercase).as_deref() != Some("py") {
            continue;
        }
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(err) => {
                warn_once(&path, &format!("read failed: {err}"), &format!("не удалось прочитать файл: {err}"));
                continue;
            }
        };
        let Some(mut meta) = parse_module(&source, &path) else {
            warn_once(
                &path,
                &format!("parse failed: {}", source.len()),
                "не удалось распознать модуль (нет класса loader.Module или команд)",
            );
            continue;
        };
        meta.disabled = disabled.iter().any(|item| item.eq_ignore_ascii_case(&meta.stem));
        out.push(meta);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Finds a loaded (not disabled) Heroku module that provides `invoked`.
pub fn find_command(account: &AccountRuntime, invoked: &str) -> Option<(HModule, HCommand)> {
    scan(account).into_iter().find_map(|module| {
        if module.disabled {
            return None;
        }
        module
            .find_command(invoked)
            .map(|command| (module.clone(), command.clone()))
    })
}

pub fn parse_module(source: &str, path: &Path) -> Option<HModule> {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("module")
        .to_string();
    let lines: Vec<&str> = source.lines().collect();

    let mut class_name = String::new();
    let mut class_idx = 0usize;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("class ")
            && (trimmed.contains("loader.Module") || trimmed.contains("(Module)") || trimmed.contains("types.Module"))
        {
            let rest = trimmed.trim_start_matches("class ").trim_start();
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                class_name = name;
                class_idx = index;
                break;
            }
        }
    }
    if class_name.is_empty() && !source.contains("@loader.command") {
        return None;
    }

    // Module docstring: the first string literal inside the class body.
    let mut description = String::new();
    let limit = lines.len().min(class_idx + 14);
    for index in (class_idx + 1)..limit {
        let trimmed = lines[index].trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
            description = extract_triple(&lines, index).0;
        }
        break;
    }

    let name = parse_strings_name(source)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            if class_name.is_empty() {
                stem.clone()
            } else {
                class_name.clone()
            }
        });

    // Commands: `@loader.command(...)` decorators followed by `def`/`async def`.
    let mut commands: Vec<HCommand> = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let trimmed = lines[index].trim_start();
        if trimmed.starts_with("@loader.command") {
            let mut decorator = String::new();
            let mut end = index;
            let mut balance: i32 = 0;
            let mut started = false;
            while end < lines.len() {
                let part = lines[end].trim();
                decorator.push_str(part);
                decorator.push(' ');
                for ch in part.chars() {
                    match ch {
                        '(' => {
                            balance += 1;
                            started = true;
                        }
                        ')' => balance -= 1,
                        _ => {}
                    }
                }
                if started && balance <= 0 {
                    break;
                }
                if !started {
                    break;
                }
                end += 1;
            }
            // Find the function definition after the decorator.
            let mut def_index = end + 1;
            while def_index < lines.len() {
                let t = lines[def_index].trim_start();
                if t.is_empty() || t.starts_with('#') || t.starts_with('@') {
                    def_index += 1;
                    continue;
                }
                break;
            }
            if def_index < lines.len() {
                let def_line = lines[def_index].trim_start();
                if def_line.starts_with("async def ") || def_line.starts_with("def ") {
                    let after = if let Some(rest) = def_line.strip_prefix("async def ") {
                        rest
                    } else {
                        def_line.strip_prefix("def ").unwrap_or("")
                    };
                    let fn_name: String = after
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !fn_name.is_empty() {
                        let explicit_name = kwarg_string(&decorator, "name")
                            .or_else(|| kwarg_string(&decorator, "command"))
                            .filter(|name| !name.trim().is_empty());
                        let command_name = explicit_name
                            .map(|name| name.trim().to_string())
                            .unwrap_or_else(|| {
                                fn_name
                                    .strip_suffix("cmd")
                                    .filter(|name| !name.is_empty())
                                    .unwrap_or(fn_name.as_str())
                                    .to_string()
                            });
                        let mut doc = String::new();
                        let mut look = def_index + 1;
                        while look < lines.len() {
                            let t = lines[look].trim_start();
                            if t.is_empty() || t.starts_with('#') || t.starts_with('@') {
                                look += 1;
                                continue;
                            }
                            if t.starts_with("\"\"\"") || t.starts_with("'''") {
                                doc = extract_triple(&lines, look).0;
                            }
                            break;
                        }
                        let decorator_doc = kwarg_string(&decorator, "ru_doc")
                            .or_else(|| kwarg_string(&decorator, "en_doc"))
                            .unwrap_or_default();
                        let command_doc = if !decorator_doc.trim().is_empty() {
                            decorator_doc.trim().to_string()
                        } else if !doc.trim().is_empty() {
                            doc.trim().to_string()
                        } else {
                            String::new()
                        };
                        let mut aliases = kwarg_list(&decorator, "aliases");
                        if let Some(alias) = kwarg_string(&decorator, "alias") {
                            aliases.push(alias);
                        }
                        let aliases: Vec<String> = aliases
                            .into_iter()
                            .map(|a| a.trim().to_string())
                            .filter(|a| {
                                !a.is_empty()
                                    && !a.eq_ignore_ascii_case(&fn_name)
                                    && !a.eq_ignore_ascii_case(&command_name)
                            })
                            .collect();
                        if !commands.iter().any(|existing| existing.name == command_name) {
                            commands.push(HCommand {
                                name: command_name,
                                aliases,
                                description: command_doc,
                            });
                        }
                    }
                }
            }
            index = end + 1;
            continue;
        }
        index += 1;
    }

    // Also register Heroku-style command methods without an explicit decorator:
    // methods named `*cmd` are commands in Heroku.
    let mut extra_index = 0usize;
    while extra_index < lines.len() {
        let trimmed = lines[extra_index].trim_start();
        let after = if let Some(rest) = trimmed.strip_prefix("async def ") {
            Some(rest)
        } else if let Some(rest) = trimmed.strip_prefix("def ") {
            Some(rest)
        } else {
            None
        };
        if let Some(after) = after {
            let fn_name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if let Some(base) = fn_name.strip_suffix("cmd") {
                if !base.is_empty() && !commands.iter().any(|existing| existing.name == base) {
                    let mut doc = String::new();
                    let mut look = extra_index + 1;
                    while look < lines.len() {
                        let t = lines[look].trim_start();
                        if t.is_empty() || t.starts_with('#') {
                            look += 1;
                            continue;
                        }
                        if t.starts_with("\"\"\"") {
                            doc = extract_triple(&lines, look).0;
                        }
                        break;
                    }
                    commands.push(HCommand {
                        name: base.to_string(),
                        aliases: Vec::new(),
                        description: doc.trim().to_string(),
                    });
                }
            }
        }
        extra_index += 1;
    }

    Some(HModule {
        name,
        stem,
        class_name,
        file: path.to_path_buf(),
        description: description.split_whitespace().collect::<Vec<_>>().join(" "),
        commands,
        disabled: false,
        version: parse_version(source),
        developer: meta_value(source, "meta developer:"),
        banner: meta_value(source, "meta banner:").filter(|url| {
            let lower = url.to_ascii_lowercase();
            lower.starts_with("http://") || lower.starts_with("https://")
        }),
        requires: parse_list_meta(source, "requires:"),
    })
}

fn meta_value(source: &str, key: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('#') else {
            continue;
        };
        let rest = rest.trim_start();
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with(key) {
            let value = rest[key.len()..].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn parse_list_meta(source: &str, key: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('#') else {
            continue;
        };
        let rest = rest.trim_start();
        let lower = rest.to_ascii_lowercase();
        if !lower.starts_with(key) {
            continue;
        }
        for token in rest[key.len()..].split_whitespace() {
            let token = token.trim();
            if token.is_empty() || token.starts_with(['-', '_', '.']) {
                continue;
            }
            if !out.iter().any(|item| item.eq_ignore_ascii_case(token)) {
                out.push(token.to_string());
            }
        }
    }
    out
}

fn parse_version(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("__version__") else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = rest.trim();
        if value.is_empty() {
            continue;
        }
        if value.starts_with('(') || value.starts_with('[') {
            let close = value.find([')', ']']).unwrap_or(value.len());
            let inner = &value[1..close];
            let parts: Vec<String> = inner
                .split(',')
                .map(|part| part.trim().trim_matches(['"', '\'']).to_string())
                .filter(|part| !part.is_empty())
                .collect();
            if !parts.is_empty() {
                return Some(parts.join("."));
            }
        }
        if let Some(quoted) = parse_quoted(value) {
            if !quoted.trim().is_empty() {
                return Some(quoted.trim().to_string());
            }
        }
        let token: String = value
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

fn parse_strings_name(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(position) = trimmed.find("\"name\":") {
            let rest = trimmed[position + "\"name\":".len()..].trim_start();
            if let Some(value) = parse_quoted(rest) {
                return Some(value);
            }
        }
    }
    None
}

fn parse_quoted(text: &str) -> Option<String> {
    let text = text.trim_start();
    let quote = text.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &text[1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

fn extract_triple(lines: &[&str], start: usize) -> (String, usize) {
    let mut out = String::new();
    let mut index = start;
    while index < lines.len() {
        let line = lines[index];
        let (search_from, first_line) = if index == start {
            let trimmed = line.trim_start();
            let offset = line.len() - trimmed.len();
            let offset = offset
                + if trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
                    3
                } else {
                    0
                };
            (offset, true)
        } else {
            (0, false)
        };
        let slice = &line[search_from..];
        let delim = if lines[start].trim_start().starts_with("'''") { "'''" } else { "\"\"\"" };
        if let Some(end) = slice.find(delim) {
            let before = &slice[..end];
            if !before.trim().is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(before.trim());
            }
            return (out.split_whitespace().collect::<Vec<_>>().join(" "), index);
        }
        if !slice.trim().is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(slice.trim());
        }
        if first_line && index == start && slice.trim().is_empty() {
            // opening line ended with just the quote; continue
        }
        index += 1;
    }
    (out.split_whitespace().collect::<Vec<_>>().join(" "), lines.len().saturating_sub(1))
}

fn kwarg_string(decorator: &str, key: &str) -> Option<String> {
    let pattern = format!("{key}=");
    let position = decorator.find(&pattern)?;
    let rest = decorator[position + pattern.len()..].trim_start();
    parse_quoted(rest)
}

fn kwarg_list(decorator: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let pattern = format!("{key}=");
    let Some(position) = decorator.find(&pattern) else {
        return out;
    };
    let rest = decorator[position + pattern.len()..].trim_start();
    if let Some(stripped) = rest.strip_prefix('[') {
        if let Some(end) = stripped.find(']') {
            for part in stripped[..end].split(',') {
                if let Some(value) = parse_quoted(part.trim()) {
                    out.push(value);
                }
            }
        }
    } else if let Some(value) = parse_quoted(rest) {
        out.push(value);
    }
    out
}

/// Parameters of a single command invocation forwarded to the Python host.
#[derive(Clone)]
pub struct HerokuEvent {
    pub peer: PeerRef,
    pub invoked: String,
    pub args_raw: String,
    pub chat_id: i64,
    pub message_id: i32,
    pub sender_id: i64,
    pub is_private: bool,
    pub reply_to: Option<i32>,
    pub topic_id: Option<i32>,
    pub prefix: String,
    pub api: Option<Arc<crate::botapi::BotApi>>,
    pub inline_message_id: Option<String>,
    pub cb_id: Option<String>,
}

fn venv_python(root: &Path) -> Option<PathBuf> {
    for relative in [
        "venv/Scripts/python.exe",
        "venv/bin/python",
        ".venv/Scripts/python.exe",
        ".venv/bin/python",
    ] {
        let candidate = root.join(relative);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_python() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("HETOR_PYTHON") {
        let path = PathBuf::from(value.trim());
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(value) = std::env::var("HETOR_VENV") {
        let root = PathBuf::from(value.trim());
        if let Some(path) = venv_python(&root) {
            return Some(path);
        }
        let direct = PathBuf::from(value.trim());
        if direct.is_file() {
            return Some(direct);
        }
    }
    let data_root = hetor_core::AppPaths::resolve().root;
    if let Some(path) = venv_python(&data_root) {
        return Some(path);
    }
    for name in ["python", "python3"] {
        if let Ok(status) = std::process::Command::new(name)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            if status.success() {
                return Some(PathBuf::from(name));
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local).join("Programs").join("Python");
        if let Ok(entries) = std::fs::read_dir(base) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.join("python.exe").is_file())
                .collect();
            dirs.sort();
            dirs.reverse();
            if let Some(dir) = dirs.first() {
                return Some(dir.join("python.exe"));
            }
        }
    }
    None
}

fn ensure_runtime(root: &Path) -> anyhow::Result<PathBuf> {
    let base = root.join("heroku_runtime");
    for (relative, content) in RUNTIME_FILES {
        let path = base.join(relative);
        let needs_write = match std::fs::read_to_string(&path) {
            Ok(existing) => existing != *content,
            Err(_) => true,
        };
        if needs_write {
            hetor_core::util::atomic_write(&path, content.as_bytes())?;
        }
    }
    Ok(base.join("hetor_host.py"))
}

fn html_to_plain_local(html: &str) -> String {
    html_to_plain(html)
}

/// Installs Python packages through `pip` using the interpreter that runs the host.
pub async fn install_requirements(requirements: &[String]) -> anyhow::Result<()> {
    let Some(python) = find_python() else {
        anyhow::bail!("python is not installed");
    };
    let mut cmd = tokio::process::Command::new(python);
    cmd.env("GIT_PYTHON_REFRESH", "quiet");
    cmd.arg("-m")
        .arg("pip")
        .arg("install")
        .arg("--upgrade")
        .arg("-q")
        .arg("--disable-pip-version-check")
        .arg("--no-warn-script-location");
    for requirement in requirements {
        cmd.arg(requirement);
    }
    let output = tokio::time::timeout(Duration::from_secs(240), cmd.output())
        .await
        .map_err(|_| anyhow::anyhow!("pip install timed out"))??;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() { stdout } else { stderr };
        anyhow::bail!("pip install failed: {}", truncate(detail.trim(), 300));
    }
    Ok(())
}

/// Maps a missing Python import name to the package that should be installed via pip.
pub fn pip_package_for_import(name: &str) -> Option<String> {
    let original = name.trim();
    if original.is_empty() {
        return None;
    }
    let lower = original.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "heroku" | "herokutl" | "telethon" | "hetor_host" | "hetor" | "builtins" | "__future__"
    ) || original.starts_with('.')
    {
        return None;
    }
    let mapped = match lower.as_str() {
        "sklearn" => "scikit-learn",
        "pil" => "Pillow",
        "cv2" => "opencv-python",
        "yaml" => "PyYAML",
        "bs4" => "beautifulsoup4",
        "dotenv" => "python-dotenv",
        "crypto" => "pycryptodome",
        "dateutil" => "python-dateutil",
        "telebot" => "pyTelegramBotAPI",
        "psycopg2" => "psycopg2-binary",
        "jwt" => "PyJWT",
        "serial" => "pyserial",
        "magic" => "python-magic",
        "docx" => "python-docx",
        "pptx" => "python-pptx",
        _ => original,
    };
    Some(mapped.to_string())
}

pub enum ImportCheck {
    Ok,
    Missing(String),
    Failed(String),
}

/// Compiles a Python module (without executing it) through the host compiler.
/// Returns the compiler error when the syntax is invalid or Python/compiler is missing.
pub async fn compile_source(account: &AccountRuntime, source: &str, file_name: &str) -> Result<(), String> {
    let Some(python) = find_python() else {
        return Err("Python/компилятор не найден".to_string());
    };
    let host = ensure_runtime(&account.paths.root).map_err(|err| err.to_string())?;
    let payload = json!({
        "mode": "compile_source",
        "source": source,
        "file_name": file_name,
    });
    let mut child = tokio::process::Command::new(python)
        .env("GIT_PYTHON_REFRESH", "quiet")
        .arg(&host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
        let _ = stdin.flush().await;
    }
    let output = match tokio::time::timeout(Duration::from_secs(40), child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(err.to_string()),
        Err(_) => return Err("компилятор не ответил вовремя".to_string()),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut parsed: Option<Value> = None;
    for line in stdout.lines().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if value.is_object() {
                parsed = Some(value);
                break;
            }
        }
    }
    let Some(value) = parsed else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = truncate(stderr.trim(), 300);
        return Err(if detail.is_empty() {
            "компилятор не вернул результат".to_string()
        } else {
            detail.to_string()
        });
    };
    if let Some(err) = value.get("error").and_then(Value::as_str) {
        if !err.is_empty() {
            return Err(err.to_string());
        }
    }
    Ok(())
}

/// Imports the module once through the host to catch missing Python libraries.
pub async fn check_import(account: &AccountRuntime, module: &HModule) -> ImportCheck {
    let Some(python) = find_python() else {
        return ImportCheck::Failed("Python не найден".to_string());
    };
    let host = match ensure_runtime(&account.paths.root) {
        Ok(host) => host,
        Err(err) => return ImportCheck::Failed(err.to_string()),
    };
    let payload = json!({
        "mode": "import_check",
        "module_file": module.file.display().to_string(),
        "class_name": module.class_name,
    });
    let mut child = match tokio::process::Command::new(python)
        .env("GIT_PYTHON_REFRESH", "quiet")
        .arg(&host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => return ImportCheck::Failed(err.to_string()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
        let _ = stdin.flush().await;
    }
    let output = match tokio::time::timeout(Duration::from_secs(40), child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return ImportCheck::Failed(err.to_string()),
        Err(_) => return ImportCheck::Failed("проверка импорта не ответила вовремя".to_string()),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut parsed: Option<Value> = None;
    for line in stdout.lines().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if value.is_object() {
                parsed = Some(value);
                break;
            }
        }
    }
    let Some(value) = parsed else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = truncate(stderr.trim(), 300);
        return ImportCheck::Failed(if detail.is_empty() {
            "Python-хост не вернул результат импорта".to_string()
        } else {
            detail.to_string()
        });
    };
    if let Some(missing) = value.get("missing").and_then(Value::as_str) {
        if !missing.is_empty() {
            return ImportCheck::Missing(missing.to_string());
        }
    }
    if let Some(err) = value.get("error").and_then(Value::as_str) {
        if !err.is_empty() {
            return ImportCheck::Failed(err.to_string());
        }
    }
    ImportCheck::Ok
}

fn module_db_map(account: &AccountRuntime, stem: &str) -> (serde_json::Map<String, Value>, String) {
    let prefix = format!("hmod.{stem}.");
    let mut map = serde_json::Map::new();
    if let Ok(store) = account.store.lock() {
        for key in store.keys_with_prefix(&prefix) {
            if let Some(value) = store.get::<Value>(&key) {
                map.insert(key[prefix.len()..].to_string(), value);
            }
        }
    }
    (map, prefix)
}

async fn run_host_once(
    account: &AccountRuntime,
    mut payload: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let Some(python) = find_python() else {
        return Err("Python не найден".to_string());
    };
    let host = ensure_runtime(&account.paths.root).map_err(|err| err.to_string())?;
    payload["account_id"] = json!(account.id);
    let mut child = tokio::process::Command::new(python)
        .env("GIT_PYTHON_REFRESH", "quiet")
        .arg(&host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
        let _ = stdin.flush().await;
    }
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(err.to_string()),
        Err(_) => return Err("модуль не ответил вовремя".to_string()),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut parsed: Option<Value> = None;
    for line in stdout.lines().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if value.is_object() {
                parsed = Some(value);
                break;
            }
        }
    }
    let Some(value) = parsed else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = truncate(stderr.trim(), 300);
        return Err(if detail.is_empty() {
            "Python-хост не вернул результат".to_string()
        } else {
            detail.to_string()
        });
    };
    Ok(value)
}

/// Reads the config schema of an external module through the Python host.
pub async fn module_config_info(
    account: &AccountRuntime,
    module: &HModule,
) -> Result<Vec<Value>, String> {
    let (db, _) = module_db_map(account, &module.stem);
    let payload = json!({
        "mode": "config_info",
        "module_file": module.file.display().to_string(),
        "class_name": module.class_name,
        "db": db,
        "lang": account.lang().code(),
    });
    let value = run_host_once(account, payload, Duration::from_secs(40))
        .await
        .map_err(|err| {
            tracing::error!("модуль {}: настройки не загружены: {err}", module.name);
            err
        })?;
    if let Some(err) = value
        .get("error")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        tracing::error!("модуль {}: настройки не загружены: {err}", module.name);
        return Err(err.to_string());
    }
    Ok(value
        .get("config")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

pub struct ConfigSetOutcome {
    pub value: Value,
    pub error: Option<String>,
    pub validation: bool,
}

/// Sets a config value of an external module (validation runs inside the Python host).
pub async fn module_config_set(
    account: &AccountRuntime,
    module: &HModule,
    key: &str,
    value: &Value,
) -> ConfigSetOutcome {
    let (db, prefix) = module_db_map(account, &module.stem);
    let payload = json!({
        "mode": "config_set",
        "module_file": module.file.display().to_string(),
        "class_name": module.class_name,
        "db": db,
        "key": key,
        "value": value,
    });
    match run_host_once(account, payload, Duration::from_secs(60)).await {
        Ok(response) => {
            let error = response
                .get("error")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
            if let Some(err) = error.as_deref() {
                tracing::error!("модуль {}: настройка «{key}» не сохранена: {err}", module.name);
            }
            if error.is_none() {
                if let Some(map) = response.get("db").and_then(Value::as_object) {
                    if let Ok(mut store) = account.store.lock() {
                        for (key, value) in map {
                            let _ = store.set(&format!("{prefix}{key}"), value);
                        }
                        let _ = store.save();
                    }
                }
            }
            ConfigSetOutcome {
                value: response.get("value").cloned().unwrap_or(Value::Null),
                error,
                validation: response
                    .get("validation_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }
        }
        Err(error) => {
            tracing::error!("модуль {}: настройка «{key}» не сохранена: {error}", module.name);
            ConfigSetOutcome {
                value: Value::Null,
                error: Some(error),
                validation: false,
            }
        }
    }
}

struct CallError {
    kind: String,
    message: String,
    value: Option<i64>,
}

impl CallError {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            message: message.into(),
            value: None,
        }
    }

    fn rpc(message: impl Into<String>) -> Self {
        Self::new("RpcError", message)
    }

    fn to_json(&self) -> Value {
        json!({
            "type": self.kind,
            "message": self.message,
            "value": self.value,
        })
    }
}

fn map_invocation_error(err: grammers_client::InvocationError) -> CallError {
    use grammers_client::InvocationError;
    match err {
        InvocationError::Rpc(rpc) => {
            let name = rpc.name.as_str();
            let message = match rpc.value {
                Some(value) => format!("{} ({value})", rpc.name),
                None => rpc.name.clone(),
            };
            let (kind, value) = match name {
                "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" | "SLOWMODE_WAIT" => {
                    ("FloodWaitError", rpc.value.map(i64::from))
                }
                "USERNAME_NOT_OCCUPIED" => ("UsernameNotOccupiedError", None),
                "USERNAME_INVALID" => ("UsernameInvalidError", None),
                "USERNAME_PURCHASE_AVAILABLE" => ("UsernamePurchaseAvailableError", None),
                "CHANNELS_ADMIN_PUBLIC_TOO_MUCH" => ("ChannelsAdminPublicTooMuchError", None),
                "CHAT_TITLE_EMPTY" => ("ChatTitleEmptyError", None),
                "CHANNEL_INVALID" => ("ChannelInvalidError", None),
                "CHANNEL_PRIVATE" => ("ChannelPrivateError", None),
                "CHAT_FORBIDDEN" => ("ChatForbiddenError", None),
                "CHAT_WRITE_FORBIDDEN" => ("ChatWriteForbiddenError", None),
                "USER_BANNED_IN_CHANNEL" => ("UserBannedInChannelError", None),
                "PEER_FLOOD" => ("PeerFloodError", None),
                _ => ("RpcError", None),
            };
            CallError {
                kind: kind.to_string(),
                message,
                value,
            }
        }
        other => CallError::new("RpcError", other.to_string()),
    }
}

fn chat_to_json(chat: &tl::enums::Chat) -> Value {
    match chat {
        tl::enums::Chat::Channel(channel) => json!({
            "_": "channel",
            "id": channel.id,
            "access_hash": channel.access_hash.unwrap_or(0),
            "title": channel.title,
            "username": channel.username,
            "megagroup": channel.megagroup,
            "broadcast": channel.broadcast,
        }),
        tl::enums::Chat::Chat(chat) => json!({
            "_": "chat",
            "id": chat.id,
            "title": chat.title,
        }),
        tl::enums::Chat::ChannelForbidden(channel) => json!({
            "_": "channel",
            "id": channel.id,
            "access_hash": channel.access_hash,
            "title": channel.title,
        }),
        tl::enums::Chat::Forbidden(chat) => json!({
            "_": "chat",
            "id": chat.id,
            "title": chat.title,
        }),
        tl::enums::Chat::Empty(chat) => json!({"id": chat.id}),
        _ => json!({}),
    }
}

fn updates_to_json(updates: tl::enums::Updates) -> Value {
    match updates {
        tl::enums::Updates::Updates(inner) => json!({
            "_": "Updates",
            "chats": inner.chats.iter().map(chat_to_json).collect::<Vec<_>>(),
        }),
        tl::enums::Updates::Combined(inner) => json!({
            "_": "Updates",
            "chats": inner.chats.iter().map(chat_to_json).collect::<Vec<_>>(),
        }),
        _ => json!({}),
    }
}

fn input_channel_from(value: &Value) -> Result<tl::enums::InputChannel, CallError> {
    let obj = value.get("channel").unwrap_or(value);
    let channel_id = obj
        .get("channel_id")
        .and_then(Value::as_i64)
        .or_else(|| obj.get("id").and_then(Value::as_i64))
        .ok_or_else(|| CallError::new("ValueError", "channel_id is required"))?;
    let access_hash = obj.get("access_hash").and_then(Value::as_i64).unwrap_or(0);
    Ok(tl::enums::InputChannel::Channel(tl::types::InputChannel {
        channel_id,
        access_hash,
    }))
}

async fn get_entity_call(account: &Arc<AccountRuntime>, params: &Value) -> Result<Value, CallError> {
    if let Some(username) = params.get("username").and_then(Value::as_str) {
        let name = username.trim().trim_start_matches('@').to_string();
        if name.is_empty() {
            return Err(CallError::new("UsernameInvalidError", "username is empty"));
        }
        let result = account
            .tg
            .invoke_tl(&tl::functions::contacts::ResolveUsername {
                username: name.clone(),
                referer: None,
            })
            .await
            .map_err(map_invocation_error)?;
        let tl::enums::contacts::ResolvedPeer::Peer(resolved) = result;
        let peer_id = match &resolved.peer {
            tl::enums::Peer::User(user) => user.user_id,
            tl::enums::Peer::Chat(chat) => chat.chat_id,
            tl::enums::Peer::Channel(channel) => channel.channel_id,
        };
        let mut entity = json!({
            "_": "user",
            "id": peer_id,
            "username": name,
            "title": name,
        });
        for chat in &resolved.chats {
            if let tl::enums::Chat::Channel(channel) = chat {
                if channel.id == peer_id {
                    entity = json!({
                        "_": "channel",
                        "id": channel.id,
                        "access_hash": channel.access_hash.unwrap_or(0),
                        "title": channel.title,
                        "username": channel.username,
                        "megagroup": channel.megagroup,
                        "broadcast": channel.broadcast,
                    });
                }
            }
        }
        for user in &resolved.users {
            if let tl::enums::User::User(user) = user {
                if user.id == peer_id {
                    entity = json!({
                        "_": "user",
                        "id": user.id,
                        "access_hash": user.access_hash.unwrap_or(0),
                        "username": user.username,
                        "first_name": user.first_name,
                        "title": name,
                    });
                }
            }
        }
        return Ok(entity);
    }
    if let Some(id) = params.get("id").and_then(Value::as_i64) {
        return Ok(json!({"_": "user", "id": id}));
    }
    Err(CallError::new("ValueError", "username or id is required"))
}

async fn rpc_call(account: &Arc<AccountRuntime>, params: &Value) -> Result<Value, CallError> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("args").cloned().unwrap_or(Value::Null);
    match name {
        "channels.CreateChannel" => {
            let request = tl::functions::channels::CreateChannel {
                broadcast: args.get("broadcast").and_then(Value::as_bool).unwrap_or(false),
                megagroup: args.get("megagroup").and_then(Value::as_bool).unwrap_or(false),
                for_import: args.get("for_import").and_then(Value::as_bool).unwrap_or(false),
                forum: args.get("forum").and_then(Value::as_bool).unwrap_or(false),
                title: args.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                about: args.get("about").and_then(Value::as_str).unwrap_or("").to_string(),
                geo_point: None,
                address: args.get("address").and_then(Value::as_str).map(str::to_string),
                ttl_period: args
                    .get("ttl_period")
                    .and_then(Value::as_i64)
                    .map(|value| value as i32),
            };
            let updates = account
                .tg
                .invoke_tl(&request)
                .await
                .map_err(map_invocation_error)?;
            Ok(updates_to_json(updates))
        }
        "channels.UpdateUsername" => {
            let channel = input_channel_from(&args)?;
            let username = args
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .trim_start_matches('@')
                .to_string();
            let request = tl::functions::channels::UpdateUsername { channel, username };
            let ok = account
                .tg
                .invoke_tl(&request)
                .await
                .map_err(map_invocation_error)?;
            Ok(json!(ok))
        }
        "channels.CheckUsername" => {
            let channel = input_channel_from(&args)?;
            let username = args
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .trim_start_matches('@')
                .to_string();
            let request = tl::functions::channels::CheckUsername { channel, username };
            let ok = account
                .tg
                .invoke_tl(&request)
                .await
                .map_err(map_invocation_error)?;
            Ok(json!(ok))
        }
        "account.CheckUsername" => {
            let username = args
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .trim_start_matches('@')
                .to_string();
            let request = tl::functions::account::CheckUsername { username };
            let ok = account
                .tg
                .invoke_tl(&request)
                .await
                .map_err(map_invocation_error)?;
            Ok(json!(ok))
        }
        other => Err(CallError::rpc(format!(
            "TL-метод {other} пока не поддерживается мостом nexors"
        ))),
    }
}

async fn peer_for_chat(
    account: &Arc<AccountRuntime>,
    event: &HerokuEvent,
    chat_id: i64,
) -> Result<PeerRef, CallError> {
    if chat_id == 0 || chat_id == event.chat_id {
        return Ok(event.peer);
    }
    if let Some(peer) = account.panel_peer(chat_id) {
        return Ok(peer);
    }
    if chat_id == account.id {
        return account
            .tg
            .self_peer()
            .await
            .map_err(|err| CallError::rpc(err.to_string()));
    }
    Err(CallError::new(
        "ValueError",
        format!("чат {chat_id} недоступен для модуля"),
    ))
}


fn save_py_callback(account: &Arc<AccountRuntime>, token: &str, payload: &Value) {
    if let Ok(mut store) = account.store.lock() {
        let _ = store.set(&format!("heroku.pycb.{token}"), payload);
        let _ = store.save();
    }
}

pub fn take_py_callback(account: &Arc<AccountRuntime>, token: &str) -> Option<Value> {
    let store = account.store.lock().ok()?;
    let key = format!("heroku.pycb.{token}");
    store.get::<Value>(&key)
}

fn build_inline_html(
    account: &Arc<AccountRuntime>,
    module: &HModule,
    event: &HerokuEvent,
    text: &str,
    buttons: &Value,
) -> Result<String, CallError> {
    let body = account.sanitize_html(text.to_string()).replace('\n', "<br>");
    let mut html = format!("<p>{body}</p>\n");
    if let Some(rows) = buttons.as_array() {
        for row in rows {
            let cells = row.as_array().cloned().unwrap_or_default();
            let mut pairs: Vec<(String, String)> = Vec::new();
            let mut urls: Vec<(String, String)> = Vec::new();
            for cell in cells {
                let label = cell.get("text").and_then(Value::as_str).unwrap_or("").chars().take(60).collect::<String>();
                let kind = cell.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "url" || (kind != "action" && cell.get("url").and_then(Value::as_str).is_some()) {
                    if let Some(url) = cell.get("url").and_then(Value::as_str) {
                        urls.push((label, url.to_string()));
                    }
                    continue;
                }
                if matches!(kind, "close" | "delete" | "close_notify") {
                    pairs.push((if label.is_empty() { "Закрыть".to_string() } else { label }, "m:close".to_string()));
                    continue;
                }
                if kind == "action" {
                    let action = cell.get("action").and_then(Value::as_str).unwrap_or("");
                    if action == "url" {
                        if let Some(url) = cell.get("url").and_then(Value::as_str) {
                            urls.push((label, url.to_string()));
                        }
                    } else if matches!(action, "close" | "delete" | "close_notify") {
                        pairs.push((if label.is_empty() { "Закрыть".to_string() } else { label }, "m:close".to_string()));
                    }
                    continue;
                }
                if let Some(method) = cell.get("callback").and_then(Value::as_str) {
                    let token = crate::inline_panel::new_token("m");
                    let payload = json!({
                        "module_file": module.file.display().to_string(),
                        "class_name": module.class_name,
                        "method": method,
                        "args": cell.get("args").cloned().unwrap_or_else(|| json!([])),
                        "chat_id": event.chat_id,
                    });
                    save_py_callback(account, &token, &payload);
                    pairs.push((label, format!("m:{token}")));
                }
            }
            if !pairs.is_empty() {
                html.push_str(&crate::botapi::rich_button_row(&pairs));
                html.push('\n');
            }
            if !urls.is_empty() {
                let items = urls
                    .iter()
                    .map(|(label, url)| {
                        format!(
                            "<tg-button type=\"url\" url=\"{}\">{}</tg-button>",
                            hetor_core::util::escape_attr(url),
                            hetor_core::util::escape_html(label)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("");
                html.push_str(&format!("<tg-button-row>{items}</tg-button-row>\n"));
            }
        }
    }
    Ok(html)
}


fn document_to_json(doc: &tl::enums::Document) -> Value {
    let mut out = serde_json::Map::new();
    if let tl::enums::Document::Document(d) = doc {
        out.insert("id".into(), json!(d.id));
        out.insert("access_hash".into(), json!(d.access_hash));
        out.insert("file_reference".into(), json!(hex_encode(&d.file_reference)));
        out.insert("mime_type".into(), json!(d.mime_type));
        out.insert("size".into(), json!(d.size));
        out.insert("dc_id".into(), json!(d.dc_id));
        let attrs: Vec<Value> = d
            .attributes
            .iter()
            .map(|attr| match attr {
                tl::enums::DocumentAttribute::Audio(a) => json!({
                    "_": "DocumentAttributeAudio",
                    "duration": a.duration,
                    "voice": a.voice,
                    "title": a.title,
                    "performer": a.performer,
                }),
                tl::enums::DocumentAttribute::Filename(f) => json!({
                    "_": "DocumentAttributeFilename",
                    "file_name": f.file_name,
                }),
                _ => json!({}),
            })
            .collect();
        out.insert("attributes".into(), Value::Array(attrs));
    }
    Value::Object(out)
}

fn inline_result_to_json(raw: &tl::enums::BotInlineResult) -> Value {
    let (id, title, description, send) = match raw {
        tl::enums::BotInlineResult::Result(r) => (
            r.id.clone(),
            r.title.clone(),
            r.description.clone(),
            r.send_message.clone(),
        ),
        tl::enums::BotInlineResult::BotInlineMediaResult(r) => (
            r.id.clone(),
            r.title.clone(),
            r.description.clone(),
            r.send_message.clone(),
        ),
    };
    let mut result = json!({"type": "article", "id": id, "title": title, "description": description});
    if let tl::enums::BotInlineResult::BotInlineMediaResult(r) = raw {
        if let Some(doc) = &r.document {
            result["document"] = document_to_json(doc);
        }
    }
    result["type"] = json!("article");
    result["send_message"] = match &send {
        tl::enums::BotInlineMessage::MediaAuto(m) => json!({"_": "BotInlineMessageMediaAuto", "message": m.message}),
        tl::enums::BotInlineMessage::Text(m) => json!({"_": "BotInlineMessageText", "message": m.message}),
        _ => json!({"_": "BotInlineMessageText", "message": ""}),
    };
    json!({"type": "inline", "result": result})
}

async fn send_document_by_ref(
    account: &Arc<AccountRuntime>,
    peer: PeerRef,
    doc: &serde_json::Map<String, Value>,
    caption: String,
    reply_to: Option<i32>,
) -> Result<Value, CallError> {
    let id = doc.get("id").and_then(Value::as_i64).unwrap_or(0);
    let access_hash = doc.get("access_hash").and_then(Value::as_i64).unwrap_or(0);
    let file_reference = doc
        .get("file_reference")
        .and_then(Value::as_str)
        .map(hex_decode)
        .unwrap_or_default();
    let mime_type = doc.get("mime_type").and_then(Value::as_str).unwrap_or("audio/mpeg").to_string();
    let size = doc.get("size").and_then(Value::as_i64).unwrap_or(0);
    let dc_id = doc.get("dc_id").and_then(Value::as_i64).unwrap_or(0) as i32;
    let mut attributes: Vec<tl::enums::DocumentAttribute> = Vec::new();
    if let Some(items) = doc.get("attributes").and_then(Value::as_array) {
        for item in items {
            match item.get("_").and_then(Value::as_str).unwrap_or("") {
                "DocumentAttributeAudio" => attributes.push(tl::enums::DocumentAttribute::Audio(tl::types::DocumentAttributeAudio {
                    voice: item.get("voice").and_then(Value::as_bool).unwrap_or(false),
                    duration: item.get("duration").and_then(Value::as_i64).unwrap_or(0) as i32,
                    title: item.get("title").and_then(Value::as_str).map(str::to_string),
                    performer: item.get("performer").and_then(Value::as_str).map(str::to_string),
                    waveform: None,
                })),
                "DocumentAttributeFilename" => attributes.push(tl::enums::DocumentAttribute::Filename(tl::types::DocumentAttributeFilename {
                    file_name: item.get("file_name").and_then(Value::as_str).unwrap_or("audio").to_string(),
                })),
                _ => {}
            }
        }
    }
    let input_document = tl::enums::InputDocument::Document(tl::types::InputDocument {
        id,
        access_hash,
        file_reference: file_reference.clone(),
    });
    let media = tl::enums::InputMedia::Document(tl::types::InputMediaDocument {
        spoiler: false,
        id: input_document,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
        query: None,
    });
    let mut message = grammers_client::message::InputMessage::new().text(caption.clone()).reply_to(reply_to);
    message = message.media(media);
    let sent = account
        .tg
        .client
        .send_message(peer, message)
        .await
        .map_err(|err| CallError::rpc(err.to_string()))?;
    Ok(json!({"id": sent.id(), "chat_id": 0, "text": caption}))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn hex_decode(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).unwrap_or(0);
        let lo = (bytes[i + 1] as char).to_digit(16).unwrap_or(0);
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    out
}

fn chat_message_to_json(
    message: &grammers_client::message::Message,
    chat_id: i64,
    is_private: bool,
) -> Value {
    json!({
        "id": message.id(),
        "chat_id": chat_id,
        "sender_id": hetor_tl::sender_user_id(message).unwrap_or(0),
        "text": hetor_tl::message_text(message),
        "reply_to": hetor_tl::reply_to_message_id(message),
        "is_private": is_private,
        "out": hetor_tl::is_outgoing(message),
    })
}

fn event_reply_target(event: &HerokuEvent, explicit: Option<i32>) -> Option<i32> {
    if event.topic_id.is_some() {
        event.topic_id
    } else {
        explicit.or(if event.message_id > 0 { Some(event.message_id) } else { None })
    }
}

async fn handle_call(
    account: &Arc<AccountRuntime>,
    module: &HModule,
    event: &HerokuEvent,
    method: &str,
    params: &Value,
) -> Result<Value, CallError> {
    match method {
        "get_entity" | "resolve_username" => get_entity_call(account, params).await,
        "get_me" => {
            let user = &account.user;
            Ok(json!({
                "_": "User",
                "id": user.id,
                "username": user.username,
                "first_name": user.first_name,
                "last_name": user.last_name,
                "phone": user.phone,
                "premium": user.premium,
            }))
        }
        "get_messages" => {
            let chat_id = params
                .get("chat_id")
                .and_then(Value::as_i64)
                .unwrap_or(event.chat_id);
            let peer = peer_for_chat(account, event, chat_id).await?;
            let is_private = chat_id > 0;
            let mut out: Vec<Value> = Vec::new();
            if let Some(ids) = params.get("ids").and_then(Value::as_array) {
                for id in ids.iter().filter_map(Value::as_i64).take(100) {
                    if let Some(message) = account.fetch_message(peer, id as i32).await {
                        out.push(chat_message_to_json(&message, chat_id, is_private));
                    }
                }
            } else {
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .clamp(1, 100) as usize;
                let mut iter = account.tg.client.iter_messages(peer).limit(limit);
                while let Ok(Some(message)) = iter.next().await {
                    out.push(chat_message_to_json(&message, chat_id, is_private));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            Ok(Value::Array(out))
        }
        "rpc" => rpc_call(account, params).await,
        "inline_query" => {
            let bot_username = params.get("bot").and_then(Value::as_str).unwrap_or("").trim().trim_start_matches('@').to_string();
            let query = params.get("query").and_then(Value::as_str).unwrap_or("").to_string();
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            if bot_username.is_empty() {
                return Ok(json!([]));
            }
            let peer = params.get("peer_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let Some(bot_peer) = account.tg.resolve_username(&bot_username).await.map_err(|err| CallError::rpc(err.to_string()))? else {
                return Ok(json!([]));
            };
            let mut iter = account.tg.client.inline_query(bot_peer, query.as_str());
            if let Ok(peer_ref) = peer_for_chat(account, event, peer).await {
                iter = iter.peer(peer_ref);
            }
            let mut out: Vec<Value> = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while out.len() < limit {
                let next = match tokio::time::timeout_at(deadline, iter.next()).await {
                    Ok(Ok(Some(item))) => item,
                    Ok(Ok(None)) => break,
                    Ok(Err(err)) => return Err(CallError::rpc(err.to_string())),
                    Err(_) => break,
                };
                out.push(inline_result_to_json(&next.raw));
            }
            Ok(Value::Array(out))
        }
        "send_file" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let peer = peer_for_chat(account, event, chat_id).await?;
            let document = params.get("document").cloned().unwrap_or(Value::Null);
            let caption = params.get("caption").and_then(Value::as_str).unwrap_or("").to_string();
            let explicit_reply = params.get("reply_to").and_then(Value::as_i64).map(|v| v as i32);
            let reply_to = event_reply_target(event, explicit_reply);
            if document.is_null() {
                let buttons = params.get("buttons").cloned().unwrap_or_else(|| json!([]));
                if buttons.as_array().map(|rows| !rows.is_empty()).unwrap_or(false) {
                    let html = build_inline_html(account, module, event, &caption, &buttons)?;
                    let plain = hetor_core::util::html_to_plain(&caption);
                    let title = plain.lines().next().unwrap_or("nexors").chars().take(80).collect::<String>();
                    let desc = plain.lines().nth(1).unwrap_or("").chars().take(120).collect::<String>();
                    if crate::inline_panel::send_article(
                        account,
                        peer,
                        chat_id,
                        &title,
                        &desc,
                        html,
                        reply_to,
                        event.topic_id,
                    )
                    .await
                    .is_ok()
                    {
                        return Ok(json!({"id": 0, "chat_id": chat_id, "text": caption}));
                    }
                }
                let sent = if caption.contains('<') && caption.contains('>') {
                    let html = account.sanitize_html(caption.clone());
                    account.tg.send_html(peer, html, reply_to, false).await
                } else {
                    let text = account.sanitize_text(caption.clone());
                    account.tg.send_text(peer, text, reply_to, false).await
                }
                .map_err(|err| CallError::rpc(err.to_string()))?;
                return Ok(json!({"id": sent.id(), "chat_id": chat_id, "text": caption}));
            }
            if let Some(doc) = document.as_object() {
                let sent = send_document_by_ref(account, peer, doc, caption, reply_to).await?;
                return Ok(sent);
            }
            Err(CallError::new("ValueError", "document is required"))
        }
        "inline_form" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let peer = peer_for_chat(account, event, chat_id).await?;
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            let buttons = params.get("buttons").cloned().unwrap_or_else(|| json!([]));
            let html = build_inline_html(account, module, event, text, &buttons)?;
            let plain = hetor_core::util::html_to_plain(text);
            let title = plain.lines().next().unwrap_or("nexors").chars().take(80).collect::<String>();
            let desc = plain.lines().nth(1).unwrap_or("").chars().take(120).collect::<String>();
            let target = event_reply_target(event, None);
            crate::inline_panel::send_article(
                account,
                peer,
                chat_id,
                &title,
                &desc,
                html,
                target,
                event.topic_id,
            )
            .await
            .map_err(|err| CallError::rpc(err.to_string()))?;
            if let Some(mid) = params.get("message_id").and_then(Value::as_i64) {
                let _ = account.tg.delete_message(peer, mid as i32).await;
            }
            Ok(json!({"ok": true}))
        }
        "inline_edit" => {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            let buttons = params.get("buttons").cloned().unwrap_or_else(|| json!([]));
            let html = build_inline_html(account, module, event, text, &buttons)?;
            let Some(api) = event.api.as_ref() else {
                return Err(CallError::rpc("inline bot is not available"));
            };
            let msg_id = if event.message_id > 0 { Some(event.message_id as i64) } else { None };
            crate::builtin::help::edit_panel(
                api,
                event.inline_message_id.as_deref(),
                Some(event.chat_id),
                msg_id,
                &html,
            )
            .await
            .map_err(|err| CallError::rpc(err.to_string()))?;
            Ok(json!({"ok": true}))
        }
        "callback_answer" => {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            let alert = params.get("show_alert").and_then(Value::as_bool).unwrap_or(false);
            if let (Some(api), Some(cb_id)) = (event.api.as_ref(), event.cb_id.as_deref()) {
                api.answer_callback(cb_id, text, alert).await;
            }
            Ok(json!(true))
        }
        "inline_delete" => {
            if let Some(api) = event.api.as_ref() {
                if event.inline_message_id.is_none() && event.message_id > 0 {
                    api.delete_message(event.chat_id, event.message_id as i64).await;
                } else {
                    let msg_id = if event.message_id > 0 { Some(event.message_id as i64) } else { None };
                    let _ = crate::builtin::help::edit_panel(
                        api,
                        event.inline_message_id.as_deref(),
                        Some(event.chat_id),
                        msg_id,
                        "<p>Сообщение закрыто</p>",
                    )
                    .await;
                }
            }
            Ok(json!(true))
        }
        "send_message" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let peer = peer_for_chat(account, event, chat_id).await?;
            let raw_text = params.get("text").and_then(Value::as_str).unwrap_or("");
            let explicit_reply = params
                .get("reply_to")
                .and_then(Value::as_i64)
                .map(|value| value as i32);
            let reply_to = event_reply_target(event, explicit_reply);
            if let Some(buttons) = params.get("buttons") {
                if buttons.as_array().map(|rows| !rows.is_empty()).unwrap_or(false) {
                    let html = build_inline_html(account, module, event, raw_text, buttons)?;
                    let plain = hetor_core::util::html_to_plain(raw_text);
                    let title = plain.lines().next().unwrap_or("nexors").chars().take(80).collect::<String>();
                    let desc = plain.lines().nth(1).unwrap_or("").chars().take(120).collect::<String>();
                    if crate::inline_panel::send_article(
                        account,
                        peer,
                        chat_id,
                        &title,
                        &desc,
                        html,
                        reply_to,
                        event.topic_id,
                    )
                    .await
                    .is_ok()
                    {
                        return Ok(json!({"id": 0, "chat_id": chat_id, "text": raw_text}));
                    }
                }
            }
            let looks_like_html = raw_text.contains('<') && raw_text.contains('>');
            let sent = if looks_like_html {
                let html = account.sanitize_html(raw_text.to_string());
                account
                    .tg
                    .send_html(peer, html, reply_to, false)
                    .await
                    .map_err(|err| CallError::rpc(err.to_string()))?
            } else {
                let text = account.sanitize_text(raw_text.to_string());
                account
                    .tg
                    .send_text(peer, text, reply_to, false)
                    .await
                    .map_err(|err| CallError::rpc(err.to_string()))?
            };
            Ok(json!({
                "id": sent.id(),
                "chat_id": chat_id,
                "text": raw_text,
            }))
        }
        "edit_message" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let message_id = params
                .get("message_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| CallError::new("ValueError", "message_id is required"))?;
            let peer = peer_for_chat(account, event, chat_id).await?;
            let raw_text = params.get("text").and_then(Value::as_str).unwrap_or("");
            let target_id = message_id as i32;
            if event.cb_id.is_some() {
                if let Some(buttons) = params.get("buttons") {
                    if buttons.as_array().map(|rows| !rows.is_empty()).unwrap_or(false) {
                        let html = build_inline_html(account, module, event, raw_text, buttons)?;
                        if let Some(api) = event.api.as_ref() {
                            crate::builtin::help::edit_panel(
                                api,
                                event.inline_message_id.as_deref(),
                                Some(chat_id),
                                Some(message_id),
                                &html,
                            )
                            .await
                            .map_err(|err| CallError::rpc(err.to_string()))?;
                            return Ok(json!({"id": message_id, "text": raw_text}));
                        }
                    }
                }
            }
            let looks_like_html = raw_text.contains('<') && raw_text.contains('>');
            let edit_result = if looks_like_html {
                let html = account.sanitize_html(raw_text.to_string());
                account.tg.edit_html(peer, target_id, html).await
            } else {
                let text = account.sanitize_text(raw_text.to_string());
                account.tg.edit_text(peer, target_id, text).await
            };
            match edit_result {
                Ok(()) => {
                    account.mark_ignored_edit(chat_id, target_id);
                }
                Err(err) => {
                    let lower = err.to_string().to_lowercase();
                    if !(lower.contains("message is not modified") || lower.contains("message_not_modified")) {
                        return Err(CallError::rpc(err.to_string()));
                    }
                }
            }
            Ok(json!({"id": message_id, "text": raw_text}))
        }
        "delete_message" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let message_id = params
                .get("message_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| CallError::new("ValueError", "message_id is required"))?;
            let peer = peer_for_chat(account, event, chat_id).await?;
            account
                .tg
                .delete_message(peer, message_id as i32)
                .await
                .map_err(|err| CallError::rpc(err.to_string()))?;
            Ok(json!(true))
        }
        "get_message" => {
            let chat_id = params.get("chat_id").and_then(Value::as_i64).unwrap_or(event.chat_id);
            let message_id = params
                .get("message_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| CallError::new("ValueError", "message_id is required"))?;
            let peer = peer_for_chat(account, event, chat_id).await?;
            let Some(message) = account.fetch_message(peer, message_id as i32).await else {
                return Ok(Value::Null);
            };
            Ok(json!({
                "id": message.id(),
                "chat_id": chat_id,
                "sender_id": hetor_tl::sender_user_id(&message).unwrap_or(0),
                "text": hetor_tl::message_text(&message),
                "is_private": event.is_private,
            }))
        }
        other => Err(CallError::rpc(format!(
            "метод {other} не поддерживается мостом nexors"
        ))),
    }
}

struct HostSession {
    stdin: Arc<AsyncMutex<tokio::process::ChildStdin>>,
    pending: Arc<std::sync::Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    context: Arc<std::sync::Mutex<Option<(HModule, HerokuEvent)>>>,
    event_lock: AsyncMutex<()>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

impl HostSession {
    async fn call(
        &self,
        payload: &Value,
        module: &HModule,
        event: &HerokuEvent,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let _guard = self.event_lock.lock().await;
        if !self.alive.load(Ordering::SeqCst) {
            anyhow::bail!("Python-хост модуля уже остановлен");
        }
        if let Ok(mut guard) = self.context.lock() {
            *guard = Some((module.clone(), event.clone()));
        }
        let req_id = format!("r{}", SESSION_REQ_ID.fetch_add(1, Ordering::Relaxed));
        let mut payload = payload.clone();
        if let Some(object) = payload.as_object_mut() {
            object.insert("persistent".into(), json!(true));
            object.insert("req_id".into(), json!(req_id));
        }
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(req_id.clone(), tx);
        }
        let line = format!("{payload}\n");
        {
            let mut stdin = self.stdin.lock().await;
            if let Err(err) = stdin.write_all(line.as_bytes()).await {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&req_id);
                }
                anyhow::bail!("не удалось отправить команду Python-хосту: {err}");
            }
            if let Err(err) = stdin.flush().await {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&req_id);
                }
                anyhow::bail!("не удалось отправить команду Python-хосту: {err}");
            }
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => anyhow::bail!("Python-хост модуля завершился без ответа"),
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&req_id);
                }
                anyhow::bail!("Python-модуль не ответил вовремя")
            }
        }
    }
}

static SESSION_REQ_ID: AtomicU64 = AtomicU64::new(1);
static HOST_SESSIONS: OnceLock<AsyncMutex<HashMap<i64, Arc<HostSession>>>> = OnceLock::new();

fn host_sessions() -> &'static AsyncMutex<HashMap<i64, Arc<HostSession>>> {
    HOST_SESSIONS.get_or_init(|| AsyncMutex::new(HashMap::new()))
}

async fn send_host_response(
    stdin: &Arc<AsyncMutex<tokio::process::ChildStdin>>,
    value: Value,
) -> bool {
    let line = format!("{value}\n");
    let mut guard = stdin.lock().await;
    if guard.write_all(line.as_bytes()).await.is_err() {
        return false;
    }
    guard.flush().await.is_ok()
}

async fn host_session_reader(
    account: Arc<AccountRuntime>,
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    stdin: Arc<AsyncMutex<tokio::process::ChildStdin>>,
    pending: Arc<std::sync::Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    context: Arc<std::sync::Mutex<Option<(HModule, HerokuEvent)>>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if trimmed.starts_with("Traceback")
                || trimmed.contains("Error")
                || trimmed.contains("Exception")
                || lower.contains("error")
                || lower.contains("exception")
            {
                tracing::error!("module host: {trimmed}");
            } else {
                warn!("module host: {trimmed}");
            }
        }
    });
    let mut reader = BufReader::new(stdout).lines();
    loop {
        let line = match reader.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(err) => {
                debug!("module host stdout read failed: {err}");
                break;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            debug!("module host output: {trimmed}");
            continue;
        };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "call" => {
                let id = value.get("id").cloned().unwrap_or(Value::Null);
                let method = value.get("method").and_then(Value::as_str).unwrap_or("");
                let params = value.get("params").cloned().unwrap_or(Value::Null);
                let current = context
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                let response = if let Some((module, event)) = current {
                    match handle_call(&account, &module, &event, method, &params).await {
                        Ok(result) => json!({"id": id, "ok": true, "result": result}),
                        Err(err) => json!({"id": id, "ok": false, "error": err.to_json()}),
                    }
                } else {
                    let err = CallError::rpc("у модуля нет активного события для вызова");
                    json!({"id": id, "ok": false, "error": err.to_json()})
                };
                if !send_host_response(&stdin, response).await {
                    break;
                }
            }
            "log" => {
                let level = value
                    .get("level")
                    .and_then(Value::as_str)
                    .unwrap_or("INFO")
                    .to_ascii_uppercase();
                let message = value.get("message").and_then(Value::as_str).unwrap_or("");
                match level.as_str() {
                    "ERROR" | "CRITICAL" => tracing::error!("module host {message}"),
                    "WARNING" => warn!("module host {message}"),
                    "DEBUG" => debug!("module host {message}"),
                    _ => info!("module host {message}"),
                }
            }
            "final" => {
                let req_id = value
                    .get("req_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(req_id) = req_id {
                    let sender = pending
                        .lock()
                        .ok()
                        .and_then(|mut map| map.remove(&req_id));
                    if let Some(sender) = sender {
                        let _ = sender.send(value);
                    }
                }
            }
            _ => {}
        }
    }
    alive.store(false, Ordering::SeqCst);
    if let Ok(mut map) = pending.lock() {
        map.clear();
    }
}

async fn session_for(
    account: &Arc<AccountRuntime>,
    python: &Path,
    host: &Path,
) -> anyhow::Result<Arc<HostSession>> {
    let mut sessions = host_sessions().lock().await;
    if let Some(session) = sessions.get(&account.id) {
        if session.alive.load(Ordering::SeqCst) {
            return Ok(Arc::clone(session));
        }
    }
    let mut child = tokio::process::Command::new(python)
        .env("GIT_PYTHON_REFRESH", "quiet")
        .arg(host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("cannot open Python stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("cannot open Python stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("cannot open Python stderr"))?;
    let stdin = Arc::new(AsyncMutex::new(stdin));
    let pending = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let context = Arc::new(std::sync::Mutex::new(None));
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let session = Arc::new(HostSession {
        stdin: Arc::clone(&stdin),
        pending: Arc::clone(&pending),
        context: Arc::clone(&context),
        event_lock: AsyncMutex::new(()),
        alive: Arc::clone(&alive),
    });
    tokio::spawn(host_session_reader(
        Arc::clone(account),
        stdout,
        stderr,
        stdin,
        pending,
        context,
        alive,
    ));
    sessions.insert(account.id, Arc::clone(&session));
    Ok(session)
}

fn missing_python_module(error: &str) -> Option<String> {
    let marker = "No module named '";
    let start = error.find(marker)? + marker.len();
    let rest = &error[start..];
    let end = rest.find('\'')?;
    let name = &rest[..end];
    let top = name.split('.').next().unwrap_or(name);
    if top.is_empty() || top == "heroku" || top == "herokutl" {
        return None;
    }
    Some(top.to_string())
}

fn pip_package_for(module: &str) -> &str {
    match module {
        "PIL" => "Pillow",
        "cv2" => "opencv-python-headless",
        "yaml" => "PyYAML",
        "bs4" => "beautifulsoup4",
        "dateutil" => "python-dateutil",
        "Crypto" => "pycryptodome",
        "OpenSSL" => "pyOpenSSL",
        "sklearn" => "scikit-learn",
        "magic" => "python-magic",
        "grapheme" => "grapheme",
        "telethon" => "telethon",
        _ => module,
    }
}

async fn install_python_package(python: &Path, module: &str) -> bool {
    let package = pip_package_for(module);
    info!("устанавливаю Python-зависимость модуля: {package}");
    let output = tokio::process::Command::new(python)
        .args(["-m", "pip", "install", "--disable-pip-version-check", package])
        .stdin(Stdio::null())
        .output()
        .await;
    match output {
        Ok(output) if output.status.success() => {
            info!("Python-зависимость установлена: {package}");
            true
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let lines: Vec<&str> = stderr.lines().rev().take(3).collect();
            let tail = lines.into_iter().rev().collect::<Vec<_>>().join(" | ");
            tracing::error!("не удалось установить {package}: {tail}");
            false
        }
        Err(err) => {
            tracing::error!("не удалось запустить pip для {package}: {err}");
            false
        }
    }
}

/// Executes a command of a Heroku module through the Python compatibility host.
pub async fn execute(
    account: &Arc<AccountRuntime>,
    module: &HModule,
    event: &HerokuEvent,
) -> anyhow::Result<()> {
    let Some(python) = find_python() else {
        account
            .tg
            .send_text(
                event.peer,
                account.sanitize_text(
                    "Для Python-модулей нужен Python: установи его или задай HETOR_PYTHON."
                        .to_string(),
                ),
                Some(event.message_id),
                false,
            )
            .await?;
        return Ok(());
    };
    let host = ensure_runtime(&account.paths.root)?;

    let (db_values, db_keys) = {
        let store = account
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let prefix = format!("hmod.{}.", module.stem);
        let keys: Vec<String> = store.keys_with_prefix(&prefix);
        let mut map = serde_json::Map::new();
        for key in &keys {
            if let Some(value) = store.get::<Value>(key) {
                map.insert(key[prefix.len()..].to_string(), value);
            }
        }
        (Value::Object(map), prefix)
    };

    let reply_message = if let Some(reply_to) = event.reply_to {
        let mut payload = json!({
            "id": reply_to,
            "chat_id": event.chat_id,
            "sender_id": 0,
            "text": "",
            "is_private": event.is_private,
        });
        if let Some(message) = account.fetch_message(event.peer, reply_to).await {
            payload["id"] = json!(message.id());
            payload["text"] = json!(hetor_tl::message_text(&message));
            if let Some(sender_id) = hetor_tl::sender_user_id(&message) {
                payload["sender_id"] = json!(sender_id);
            }
        }
        Some(payload)
    } else {
        None
    };

    let payload = json!({
        "mode": "execute",
        "account_id": account.id,
        "module_file": module.file.display().to_string(),
        "class_name": module.class_name,
        "command": event.invoked,
        "args_raw": event.args_raw,
        "prefix": event.prefix,
        "db": db_values,
        "message": {
            "id": event.message_id,
            "chat_id": event.chat_id,
            "sender_id": event.sender_id,
            "is_private": event.is_private,
            "text": format!("{}{} {}", event.prefix, event.invoked, event.args_raw).trim().to_string(),
            "reply_to": event.reply_to,
        },
        "reply_message": reply_message,
    });

    let session = session_for(account, &python, &host).await?;
    let result = session
        .call(&payload, module, event, Duration::from_secs(900))
        .await;
    if event.cb_id.is_some() {
        if let Some(api) = event.api.as_ref() {
            api.answer_callback(event.cb_id.as_deref().unwrap_or(""), "", false).await;
        }
    }
    let mut response = match result {
        Ok(response) => response,
        Err(err) => {
            let message = format!("{err:#}");
            tracing::error!("модуль {}: команда {}: {message}", module.name, event.invoked);
            if let Some(missing) = missing_python_module(&message) {
                tracing::error!("модуль {}: не хватает Python-пакета «{missing}»", module.name);
                if install_python_package(&python, &missing).await {
                    session
                        .call(&payload, module, event, Duration::from_secs(900))
                        .await?
                } else {
                    return Err(err);
                }
            } else {
                return Err(err);
            }
        }
    };
    if let Some(err) = response
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
    {
        if let Some(missing) = missing_python_module(&err) {
            tracing::error!("модуль {}: не хватает Python-пакета «{missing}»", module.name);
            if install_python_package(&python, &missing).await {
                let retry = session
                    .call(&payload, module, event, Duration::from_secs(900))
                    .await?;
                response = retry;
            }
        }
    }

    if let Some(db) = response.get("db").and_then(Value::as_object) {
        let mut store = account
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        for (key, value) in db {
            store.set(&format!("{db_keys}{key}"), value)?;
        }
        store.save()?;
    }

    if let Some(err) = response.get("error").and_then(Value::as_str) {
        if !err.trim().is_empty() {
            tracing::error!("модуль {} (команда {}): {err}", module.name, event.invoked);
            let text = account.sanitize_text(format!("Ошибка модуля «{}»: {err}", module.name));
            let _ = account
                .tg
                .send_text(event.peer, text, Some(event.message_id), false)
                .await;
        }
    }
    Ok(())
}


/// Runs a Python module callback (inline button press) in a fresh host process.
pub async fn execute_callback(
    account: &Arc<AccountRuntime>,
    api: Arc<crate::botapi::BotApi>,
    payload: Value,
    cb_id: &str,
    inline_message_id: Option<&str>,
    chat_id: i64,
    message_id: i32,
) -> anyhow::Result<()> {
    let module_file = payload.get("module_file").and_then(Value::as_str).unwrap_or("").to_string();
    let class_name = payload.get("class_name").and_then(Value::as_str).unwrap_or("").to_string();
    let method = payload.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let args = payload.get("args").cloned().unwrap_or_else(|| json!([]));
    if module_file.is_empty() || method.is_empty() {
        anyhow::bail!("invalid module callback payload");
    }
    let path = PathBuf::from(&module_file);
    let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("module").to_string();
    let module = HModule {
        name: payload.get("name").and_then(Value::as_str).unwrap_or(&stem).to_string(),
        stem: stem.clone(),
        class_name: class_name.clone(),
        file: path,
        description: String::new(),
        commands: Vec::new(),
        disabled: false,
        version: None,
        developer: None,
        banner: None,
        requires: Vec::new(),
    };
    let Some(python) = find_python() else {
        anyhow::bail!("python is not installed");
    };
    let host = ensure_runtime(&account.paths.root)?;
    let (db_values, db_keys) = {
        let store = account.store.lock().map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let prefix = format!("hmod.{}.", module.stem);
        let keys: Vec<String> = store.keys_with_prefix(&prefix);
        let mut map = serde_json::Map::new();
        for key in &keys {
            if let Some(value) = store.get::<Value>(key) {
                map.insert(key[prefix.len()..].to_string(), value);
            }
        }
        (Value::Object(map), prefix)
    };
    let peer = if let Some(p) = account.panel_peer(chat_id).or_else(|| account.panel_peer(account.id)) {
        p
    } else if chat_id == account.id {
        account.tg.self_peer().await?
    } else {
        anyhow::bail!("callback chat peer is unknown");
    };
    let event = HerokuEvent {
        peer,
        invoked: method.clone(),
        args_raw: String::new(),
        chat_id,
        message_id,
        sender_id: account.id,
        is_private: chat_id > 0,
        reply_to: None,
        topic_id: None,
        prefix: account.prefix(),
        api: Some(Arc::clone(&api)),
        inline_message_id: inline_message_id.map(str::to_string),
        cb_id: Some(cb_id.to_string()),
    };
    let host_payload = json!({
        "mode": "callback",
        "account_id": account.id,
        "module_file": module.file.display().to_string(),
        "class_name": module.class_name,
        "method": method,
        "args": args,
        "db": db_values,
        "call": {
            "chat_id": chat_id,
            "message_id": message_id,
            "inline_message_id": inline_message_id,
            "cb_id": cb_id,
        },
    });
    let session = session_for(account, &python, &host).await?;
    let response = session
        .call(&host_payload, &module, &event, Duration::from_secs(120))
        .await;
    api.answer_callback(cb_id, "", false).await;
    let response = response?;
    if let Some(db) = response.get("db").and_then(Value::as_object) {
        if let Ok(mut store) = account.store.lock() {
            for (key, value) in db {
                let _ = store.set(&format!("{db_keys}{key}"), value);
            }
            let _ = store.save();
        }
    }
    if let Some(err) = response.get("error").and_then(Value::as_str) {
        if !err.trim().is_empty() {
            tracing::error!("модуль {} (callback {method}): {err}", module.name);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_heroku_module_metadata() {
        let source = r#"
from .. import loader, utils

@loader.tds
class DemoMod(loader.Module):
    """Demo module description"""

    strings = {"name": "DemoMod"}

    @loader.command(ru_doc="сделать что-то", alias="dm")
    async def democmd(self, message):
        """Do something"""
        await utils.answer(message, "ok")
"#;
        let meta = parse_module(source, Path::new("demo_mod.py")).expect("parsed");
        assert_eq!(meta.name, "DemoMod");
        assert_eq!(meta.class_name, "DemoMod");
        assert_eq!(meta.description, "Demo module description");
        assert_eq!(meta.commands.len(), 1);
        assert_eq!(meta.commands[0].name, "demo");
        assert_eq!(meta.commands[0].aliases, vec!["dm".to_string()]);
        assert_eq!(meta.commands[0].description, "сделать что-то");
    }

    #[test]
    fn parses_meta_banner_developer_version_requires() {
        let source = r#"# meta developer: @hetormod
# meta banner: https://example.com/banner.png
# requires: aiohttp pillow
__version__ = (1, 2, 3)

@loader.tds
class MetaMod(loader.Module):
    """Meta description"""
    strings = {"name": "MetaMod"}

    @loader.command()
    async def metacmd(self, message):
        """Meta command doc"""
"#;
        let meta = parse_module(source, Path::new("meta_mod.py")).expect("parsed");
        assert_eq!(meta.developer.as_deref(), Some("@hetormod"));
        assert_eq!(meta.banner.as_deref(), Some("https://example.com/banner.png"));
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.requires, vec!["aiohttp".to_string(), "pillow".to_string()]);
        assert_eq!(meta.description, "Meta description");
        assert_eq!(meta.commands[0].description, "Meta command doc");
    }
}
