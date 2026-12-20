//! Heroku (Python) module compatibility.
//!
//! `.py` modules written for the reference Python userbot are discovered in
//! `<data>/heroku_modules/`. Their metadata (module name, description, commands, aliases)
//! is parsed so they appear in the interactive `.help` panel with management actions
//! (send file, unload, hide, enable/disable). Simple commands are executed through an
//! embedded Python compatibility shim (`heroku_runtime/`) that records the outgoing
//! actions; the Rust side applies them with the account client.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tracing::{debug, warn};

use crate::runtime::AccountRuntime;
use sheo_tl::PeerRef;

const RUNTIME_FILES: &[(&str, &str)] = &[
    ("heroku/__init__.py", include_str!("heroku_runtime/heroku/__init__.py")),
    ("heroku/loader.py", include_str!("heroku_runtime/heroku/loader.py")),
    ("heroku/utils.py", include_str!("heroku_runtime/heroku/utils.py")),
    ("heroku/types.py", include_str!("heroku_runtime/heroku/types.py")),
    ("heroku/main.py", include_str!("heroku_runtime/heroku/main.py")),
    ("heroku/modules/__init__.py", include_str!("heroku_runtime/heroku/modules/__init__.py")),
    ("sheo_host.py", include_str!("heroku_runtime/sheo_host.py")),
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
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(mut meta) = parse_module(&source, &path) else {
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
                            .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(&fn_name))
                            .collect();
                        if !commands.iter().any(|existing| existing.name == fn_name) {
                            commands.push(HCommand {
                                name: fn_name,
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

    Some(HModule {
        name,
        stem,
        class_name,
        file: path.to_path_buf(),
        description: description.split_whitespace().collect::<Vec<_>>().join(" "),
        commands,
        disabled: false,
    })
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
pub struct HerokuEvent<'a> {
    pub peer: PeerRef,
    pub invoked: &'a str,
    pub args_raw: &'a str,
    pub chat_id: i64,
    pub message_id: i32,
    pub sender_id: i64,
    pub is_private: bool,
    pub reply_to: Option<i32>,
    pub prefix: &'a str,
}

fn find_python() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("SHEO_PYTHON") {
        let path = PathBuf::from(value.trim());
        if path.is_file() {
            return Some(path);
        }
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
            sheo_core::util::atomic_write(&path, content.as_bytes())?;
        }
    }
    Ok(base.join("sheo_host.py"))
}

fn html_to_plain(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .replace("&nbsp;", " ")
}

/// Executes a command of a Heroku module through the Python compatibility host.
pub async fn execute(
    account: &Arc<AccountRuntime>,
    module: &HModule,
    event: &HerokuEvent<'_>,
) -> anyhow::Result<()> {
    let Some(python) = find_python() else {
        account
            .tg
            .send_text(
                event.peer,
                account.sanitize_text(
                    "🐍 Для Heroku-модулей нужен Python: установи его или задай SHEO_PYTHON."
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

    let payload = json!({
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
    });

    let mut child = tokio::process::Command::new(python)
        .arg(&host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(payload.to_string().as_bytes()).await?;
    }
    let output = tokio::time::timeout(Duration::from_secs(25), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("Heroku-модуль не ответил за 25 секунд"))??;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut response: Option<Value> = None;
    for line in stdout.lines().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
            if value.is_object() {
                response = Some(value);
                break;
            }
        }
    }
    let Some(response) = response else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        warn!("Heroku host gave no JSON response: {stderr}");
        anyhow::bail!("Python-хост Heroku-модуля вернул некорректный ответ");
    };
    if let Some(err) = response.get("error").and_then(Value::as_str) {
        account
            .tg
            .send_text(
                event.peer,
                account.sanitize_text(format!("🐍 Heroku-модуль «{}»: {err}", module.name)),
                Some(event.message_id),
                false,
            )
            .await?;
        return Ok(());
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

    let peer = event.peer;
    if let Some(actions) = response.get("actions").and_then(Value::as_array) {
        for action in actions {
            let kind = action.get("type").and_then(Value::as_str).unwrap_or("");
            let text = account.sanitize_text(html_to_plain(
                action.get("text").and_then(Value::as_str).unwrap_or(""),
            ));
            match kind {
                "edit" => {
                    if let Err(err) = account.tg.edit_text(peer, event.message_id, text.clone()).await {
                        debug!("Heroku edit failed ({err}); sending a new message");
                        let _ = account.tg.send_text(peer, text, Some(event.message_id), false).await;
                    }
                }
                "send" => {
                    if !text.is_empty() {
                        let _ = account.tg.send_text(peer, text, Some(event.message_id), false).await;
                    }
                }
                "delete" => {
                    let _ = account.tg.delete_message(peer, event.message_id).await;
                    break;
                }
                _ => {}
            }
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
        assert_eq!(meta.commands[0].name, "democmd");
        assert_eq!(meta.commands[0].aliases, vec!["dm".to_string()]);
        assert_eq!(meta.commands[0].description, "сделать что-то");
    }
}