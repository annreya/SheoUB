//! Built-in AI assistant: `.ai` chat, module security review and automatic error fixing.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use hetor_core::util::{escape_html, html_to_plain};
use hetor_core::Permission;
use tracing::{debug, warn};

use crate::botapi::{BotApi, rich_button_row};
use crate::registry::{CommandContext, CommandDef, Module};

pub struct AiModule;

#[async_trait]
impl Module for AiModule {
    fn name(&self) -> &'static str {
        "ai"
    }

    fn description_key(&self) -> &'static str {
        "module.ai.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![CommandDef::new("ai", "cmd.ai.desc")
            .aliases(&["ask", "gpt"])
            .permission(Permission::Owner)
            .usage("<запрос>")]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        if ctx.command != "ai" {
            return Ok(());
        }
        let prompt = ctx.args.trim();
        if is_reset_command(prompt) {
            clear_history(&ctx.account, ctx.chat_id);
            let html = "<b>Память диалога очищена.</b>".to_string();
            return answer_html(ctx, html).await;
        }
        let reply_context = if ctx.reply_to.is_some() {
            fetch_reply_context(ctx).await
        } else {
            None
        };
        if prompt.is_empty() && reply_context.is_none() {
            let html = "<b>ИИ-помощник</b>\n\n• <code>.ai вопрос</code> — спросить ИИ\n• Ответь на любое сообщение командой <code>.ai</code> (можно с вопросом) — ИИ прочитает это сообщение и ответит на него\n• <code>.ai сброс</code> — очистить память диалога в этом чате\n\nИИ помнит последние сообщения диалога в каждом чате отдельно (отключается в <code>.cfg ai</code>).\n\nПо умолчанию используется локальный ИИ — <code>http://127.0.0.1:11434/v1</code>, модель <code>qwen2.5-1.5b-instruct</code>.\n\nМожно подключить бесплатный API (ключ выдаётся бесплатно):\n• OpenRouter — <code>https://openrouter.ai/api/v1</code>, модель с суффиксом <code>:free</code>\n• Groq — <code>https://api.groq.com/openai/v1</code>, например <code>llama-3.3-70b-versatile</code>\n• Google AI Studio — <code>https://generativelanguage.googleapis.com/v1beta/openai</code>, модель <code>gemini-2.0-flash</code>\n\nВсе настройки — в <code>.cfg ai</code>.".to_string();
            return answer_html(ctx, html).await;
        }
        if resolve_ai(&ctx.account).is_none() {
            let html = "<b>ИИ выключен.</b>\nВключи его в <code>.cfg ai</code> — «ИИ-помощник».";
            return answer_html(ctx, html.to_string()).await;
        }
        let user_content = build_user_content(reply_context.as_deref(), prompt);
        let memory = memory_enabled(&ctx.account);
        let mut history = if memory {
            load_history(&ctx.account, ctx.chat_id)
        } else {
            Vec::new()
        };
        let mut messages = vec![json!({"role": "system", "content": AI_SYSTEM_PROMPT})];
        if memory {
            for entry in &history {
                messages.push(entry.clone());
            }
        }
        messages.push(json!({"role": "user", "content": user_content}));
        match request_messages(&ctx.account, &messages, 1400, 0.4).await {
            Ok(text) => {
                if memory {
                    append_history(&mut history, user_content, text.clone());
                    save_history(&ctx.account, ctx.chat_id, &history);
                }
                let html = format!(
                    "<blockquote expandable>{}</blockquote>",
                    escape_html(text.trim()).replace('\n', "<br>")
                );
                send_ai_answer(ctx, html).await
            }
            Err(err) => {
                let html = format!(
                    "<b>ИИ не ответил:</b> <code>{}</code>\n\nПроверь, что локальный сервер запущен (<code>scripts/start-local-ai.ps1</code>) или укажи другой адрес и ключ в <code>.cfg ai</code>.",
                    escape_html(&err)
                );
                answer_html(ctx, html).await
            }
        }
    }
}

const AI_SYSTEM_PROMPT: &str = "Ты — умный и точный ИИ-ассистент, встроенный в Telegram-юзбот nexors. Отвечай по делу и на языке пользователя; если не уверен — честно скажи. Не выдумывай факты и API. Учитывай предыдущие сообщения диалога в этом чате. Если в запросе есть блок «Сообщение, на которое отвечает пользователь», прочитай это сообщение и учти его в ответе; если отдельного вопроса нет — ответь на это сообщение по существу.";

const MAX_HISTORY_MESSAGES: usize = 12;
const HISTORY_MESSAGE_CHARS: usize = 2000;
const REPLY_CHARS: usize = 3500;

fn clip_text(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

fn is_reset_command(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "сброс" | "очистить" | "забудь" | "reset" | "clear"
    )
}

fn build_user_content(reply: Option<&str>, prompt: &str) -> String {
    let mut content = String::new();
    let reply = reply.map(str::trim).filter(|text| !text.is_empty());
    if let Some(reply) = reply {
        content.push_str("Сообщение, на которое отвечает пользователь:\n");
        content.push_str(&clip_text(reply, REPLY_CHARS));
        content.push_str("\n\n");
    }
    let prompt = prompt.trim();
    if prompt.is_empty() && reply.is_some() {
        content.push_str("Запрос пользователя: ответь на это сообщение по существу.");
    } else if !prompt.is_empty() {
        content.push_str("Запрос пользователя:\n");
        content.push_str(prompt);
    }
    content
}

async fn fetch_reply_context(ctx: &CommandContext) -> Option<String> {
    let message = ctx.reply_message().await?;
    let text = hetor_tl::message_text(&message);
    let body = if text.trim().is_empty() {
        "[сообщение без текста — возможно, медиа, стикер или файл]".to_string()
    } else {
        clip_text(text.trim(), REPLY_CHARS)
    };
    let sender = hetor_tl::message_sender_info(&message).map(|info| match info.username {
        Some(username) if !username.is_empty() => format!("{} (@{})", info.first_name, username),
        _ => info.first_name,
    });
    match sender {
        Some(who) if !who.trim().is_empty() => Some(format!("От: {who}\n{body}")),
        _ => Some(body),
    }
}

fn memory_enabled(account: &Arc<crate::runtime::AccountRuntime>) -> bool {
    store_bool(account, "ai.memory", true)
}

fn history_key(chat_id: i64) -> String {
    format!("ai.history.{chat_id}")
}

fn load_history(account: &Arc<crate::runtime::AccountRuntime>, chat_id: i64) -> Vec<Value> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<Vec<Value>>(&history_key(chat_id)))
        .unwrap_or_default()
        .into_iter()
        .filter(|item| {
            matches!(item.get("role").and_then(Value::as_str), Some("user" | "assistant"))
                && item
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false)
        })
        .collect()
}

fn save_history(account: &Arc<crate::runtime::AccountRuntime>, chat_id: i64, history: &[Value]) {
    if let Ok(mut store) = account.store.lock() {
        let _ = store.set(&history_key(chat_id), &history.to_vec());
        let _ = store.save();
    }
}

fn clear_history(account: &Arc<crate::runtime::AccountRuntime>, chat_id: i64) {
    if let Ok(mut store) = account.store.lock() {
        let _ = store.remove(&history_key(chat_id));
        let _ = store.save();
    }
}

fn append_history(history: &mut Vec<Value>, user: String, assistant: String) {
    history.push(json!({"role": "user", "content": clip_text(&user, HISTORY_MESSAGE_CHARS)}));
    history.push(json!({"role": "assistant", "content": clip_text(&assistant, HISTORY_MESSAGE_CHARS)}));
    if history.len() > MAX_HISTORY_MESSAGES {
        let drain = history.len() - MAX_HISTORY_MESSAGES;
        history.drain(0..drain);
    }
    while history.first().and_then(|item| item.get("role")).and_then(Value::as_str) == Some("assistant") {
        history.remove(0);
    }
}

async fn send_ai_answer(ctx: &CommandContext, html: String) -> anyhow::Result<()> {
    if let Some(target) = ctx.reply_to {
        let rich = ctx.account.sanitize_html(html.clone());
        if ctx.account.tg.send_html(ctx.peer, rich.clone(), Some(target), false).await.is_ok() {
            if ctx.outgoing && ctx.message_id > 0 {
                let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
            }
            return Ok(());
        }
        let plain = ctx.account.sanitize_text(html_to_plain(&rich));
        if ctx.account.tg.send_text(ctx.peer, plain, Some(target), false).await.is_ok() {
            if ctx.outgoing && ctx.message_id > 0 {
                let _ = ctx.account.tg.delete_message(ctx.peer, ctx.message_id).await;
            }
            return Ok(());
        }
    }
    answer_html(ctx, html).await
}

async fn answer_html(ctx: &CommandContext, html: String) -> anyhow::Result<()> {
    ctx.account.answer_html(ctx, html, true).await
}

struct AiSettings {
    endpoint: String,
    api_key: String,
    model: String,
}

fn store_bool(account: &Arc<crate::runtime::AccountRuntime>, key: &str, default: bool) -> bool {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
        .unwrap_or(default)
}

fn store_string(account: &Arc<crate::runtime::AccountRuntime>, key: &str) -> Option<String> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<String>(key))
        .filter(|value| !value.trim().is_empty())
}

fn is_local_endpoint(url: &str) -> bool {
    let lower = url.to_lowercase();
    lower.contains("127.0.0.1")
        || lower.contains("localhost")
        || lower.contains("0.0.0.0")
        || lower.contains("::1")
        || lower.contains("192.168.")
        || lower.contains("10.0.")
}

fn resolve_ai(account: &Arc<crate::runtime::AccountRuntime>) -> Option<AiSettings> {
    if !store_bool(account, "ai.enabled", true) {
        return None;
    }
    let mut api_key = store_string(account, "ai.api_key")
        .or_else(|| std::env::var("HETOR_AI_API_KEY").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("OPENAI_API_KEY").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("DEEPSEEK_API_KEY").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("OPENROUTER_API_KEY").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("GROQ_API_KEY").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("GEMINI_API_KEY").ok().filter(|v| !v.trim().is_empty()));
    let explicit_base = store_string(account, "ai.base_url")
        .or_else(|| std::env::var("HETOR_AI_URL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("OPENAI_BASE_URL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| {
            if std::env::var("OPENROUTER_API_KEY").ok().map(|v| !v.trim().is_empty()).unwrap_or(false) {
                Some("https://openrouter.ai/api/v1".to_string())
            } else if std::env::var("GROQ_API_KEY").ok().map(|v| !v.trim().is_empty()).unwrap_or(false) {
                Some("https://api.groq.com/openai/v1".to_string())
            } else if std::env::var("GEMINI_API_KEY").ok().map(|v| !v.trim().is_empty()).unwrap_or(false) {
                Some("https://generativelanguage.googleapis.com/v1beta/openai".to_string())
            } else {
                None
            }
        });
    let base = match explicit_base {
        Some(base) => base,
        None if api_key.is_none() => "http://127.0.0.1:11434/v1".to_string(),
        None => {
            if std::env::var("DEEPSEEK_API_KEY").ok().map(|v| !v.trim().is_empty()).unwrap_or(false)
                && std::env::var("OPENAI_API_KEY").ok().map(|v| v.trim().is_empty()).unwrap_or(true)
            {
                "https://api.deepseek.com/v1".to_string()
            } else {
                "https://api.openai.com/v1".to_string()
            }
        }
    };
    let base = base.trim().trim_end_matches('/').to_string();
    if is_local_endpoint(&base) && api_key.is_none() {
        api_key = Some("local".to_string());
    }
    let api_key = api_key?;
    let endpoint = if base.ends_with("/chat/completions") {
        base.clone()
    } else {
        format!("{base}/chat/completions")
    };
    let model = store_string(account, "ai.model")
        .or_else(|| std::env::var("HETOR_AI_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("OPENAI_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("DEEPSEEK_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("OPENROUTER_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("GROQ_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| std::env::var("GEMINI_MODEL").ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| {
            if is_local_endpoint(&base) {
                "qwen2.5-1.5b-instruct".to_string()
            } else if endpoint.contains("deepseek.com") {
                "deepseek-chat".to_string()
            } else if endpoint.contains("openrouter.ai") {
                "deepseek/deepseek-chat-v3-0324:free".to_string()
            } else if endpoint.contains("groq.com") {
                "llama-3.3-70b-versatile".to_string()
            } else if endpoint.contains("generativelanguage.googleapis.com") {
                "gemini-2.0-flash".to_string()
            } else {
                "gpt-4o-mini".to_string()
            }
        });
    Some(AiSettings {
        endpoint,
        api_key,
        model,
    })
}
async fn request_chat(
    account: &Arc<crate::runtime::AccountRuntime>,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<String, String> {
    let messages = vec![
        json!({"role": "system", "content": system}),
        json!({"role": "user", "content": user}),
    ];
    request_messages(account, &messages, max_tokens, 0.05).await
}

async fn request_messages(
    account: &Arc<crate::runtime::AccountRuntime>,
    messages: &[Value],
    max_tokens: u32,
    temperature: f64,
) -> Result<String, String> {
    let Some(settings) = resolve_ai(account) else {
        return Err("ИИ не настроен".to_string());
    };
    let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(90));
    if let Ok(cfg) = account.config.read() {
        if let Some(proxy) = cfg.proxy_url.as_deref().filter(|value| !value.is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy) {
                builder = builder.proxy(proxy);
            }
        }
    }
    let client = builder.build().map_err(|err| err.to_string())?;
    let body = json!({
        "model": settings.model,
        "messages": messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
        "stream": false
    });
    let mut request = client.post(&settings.endpoint).json(&body);
    if !settings.api_key.trim().is_empty() && settings.api_key != "local" {
        request = request.bearer_auth(&settings.api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|err| format!("сетевая ошибка: {err}"))?;
    let status = response.status();
    let text = response.text().await.map_err(|err| err.to_string())?;
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(format!("HTTP {}: {detail}", status.as_u16()));
    }
    let value: Value = serde_json::from_str(&text).map_err(|err| format!("некорректный ответ ИИ: {err}"))?;
    let content = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .or_else(|| value.get("output_text").and_then(Value::as_str))
        .or_else(|| value.get("response").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    if content.trim().is_empty() {
        return Err("ИИ вернул пустой ответ".to_string());
    }
    Ok(content)
}

pub fn ai_configured(account: &Arc<crate::runtime::AccountRuntime>) -> bool {
    resolve_ai(account).is_some()
}

fn fix_enabled(account: &Arc<crate::runtime::AccountRuntime>) -> bool {
    store_bool(account, "ai.fix_errors", true)
}

fn malicious_check_enabled(account: &Arc<crate::runtime::AccountRuntime>) -> bool {
    store_bool(account, "ai.check_malicious", true)
}

struct Review {
    malicious: bool,
    reason: String,
    errors: String,
}

async fn review_code(account: &Arc<crate::runtime::AccountRuntime>, source: &str, file_name: &str) -> Result<Review, String> {
    let truncated: String = source.chars().take(120_000).collect();
    let system = "Ты — эксперт по безопасности Telegram-юзерботов (nexors-совместимые Python-модули). \
Проанализируй код модуля на вредоносное поведение: кража сессий/токенов/паролей/файлов пользователя, отправка данных на сторонние серверы, \
обфусцированный код и exec/eval, скачивание и запуск внешнего кода, массовая рассылка/спам, самораспространение, удаление или шифрование файлов, \
майнинг, скрытая слежка, обход разрешений. Не проверяй синтаксис и не сообщай об ошибках кода — это делает компилятор. \
Верни СТРОГО валидный JSON без markdown и без комментариев: {\"malicious\": true или false, \"reason\": \"краткая причина на русском\", \"errors\": \"\"}. Если вредоносного поведения нет — malicious=false, reason пустая строка.";
    let user = format!("Файл: {file_name}\n\n```python\n{truncated}\n```");
    let response = request_chat(account, system, &user, 700).await?;
    let (malicious, reason, errors) = parse_review(&response);
    debug!("AI review {file_name}: malicious={malicious} reason={reason:?} errors={errors:?}");
    Ok(Review {
        malicious,
        reason,
        errors,
    })
}

fn parse_review(text: &str) -> (bool, String, String) {
    let start = text.find('{');
    let end = text.rfind('}');
    if let (Some(start), Some(end)) = (start, end) {
        if end > start {
            if let Ok(value) = serde_json::from_str::<Value>(&text[start..=end]) {
                let malicious = value
                    .get("malicious")
                    .and_then(|v| {
                        v.as_bool().or_else(|| v.as_str().map(|s| matches!(s.to_lowercase().as_str(), "true" | "yes" | "да")))
                    })
                    .unwrap_or(false);
                let reason = value
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let errors = value
                    .get("errors")
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .or_else(|| v.as_array().map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ")))
                    })
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                return (malicious, reason, errors);
            }
        }
    }
    // Fallback: look for explicit keywords when the model ignored JSON formatting.
    let lower = text.to_lowercase();
    let malicious = lower.contains("\"malicious\": true") || lower.contains("\"malicious\":true");
    (malicious, text.chars().take(300).collect(), String::new())
}

async fn fix_code(account: &Arc<crate::runtime::AccountRuntime>, source: &str, error: &str) -> Result<String, String> {
    let truncated: String = source.chars().take(120_000).collect();
    let system = "Ты исправляешь Python-модуль для nexors-совместимого юзербота. \
Верни ТОЛЬКО исправленный код модуля без markdown-разметки и без пояснений. Сохрани класс модуля, декораторы @loader.command, \
strings, meta-комментарии и исходную функциональность. Исправь указанную ошибку и совместимость с loader.Module / utils.";
    let user = format!("Ошибка:\n{error}\n\nКод модуля:\n```python\n{truncated}\n```");
    let response = request_chat(account, system, &user, 8192).await?;
    Ok(extract_code(&response))
}

fn extract_code(response: &str) -> String {
    let trimmed = response.trim();
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body_start = after.find('\n').map(|idx| idx + 1).unwrap_or(0);
        let body = &after[body_start..];
        if let Some(end) = body.rfind("```") {
            return body[..end].trim().to_string();
        }
    }
    trimmed.to_string()
}

fn yes_no_buttons(token: &str) -> String {
    rich_button_row(&[
        (" Да".to_string(), format!("a:{token}:yes")),
        (" Нет".to_string(), format!("a:{token}:no")),
    ])
}

fn make_token(account: &Arc<crate::runtime::AccountRuntime>, payload: Value) -> String {
    let token = crate::inline_panel::new_token("");
    account.register_callback(token.clone(), payload);
    token
}

fn malicious_html(file_name: &str, reason: &str, source_len: usize) -> String {
    let reason_text = if reason.trim().is_empty() {
        "ИИ обнаружил подозрительные конструкции в коде.".to_string()
    } else {
        escape_html(reason.trim())
    };
    format!(
        " <b>Внимание! Модуль может быть вредоносным</b>\n\n<b>Файл:</b> <code>{}</code>\n<b>Размер:</b> <code>{} байт</code>\n<b>Причина:</b> <i>{}</i>\n\n<b>Загружать модуль?</b>",
        escape_html(file_name),
        source_len,
        reason_text
    )
}

fn fix_html(file_name: &str, error: &str) -> String {
    format!(
        " <b>В модуле найдены ошибки</b>\n\n<b>Файл:</b> <code>{}</code>\n<blockquote expandable><code>{}</code></blockquote>\n\n<b>Попробовать исправить с помощью ИИ?</b>",
        escape_html(file_name),
        escape_html(error.trim())
    )
}

async fn send_fix_prompt_direct(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
    error: &str,
    attempt: u32,
) -> anyhow::Result<()> {
    let payload = json!({
        "act": "fix",
        "source": source,
        "file_name": file_name,
        "error": error,
        "attempt": attempt,
    });
    let token = make_token(&ctx.account, payload);
    let html = format!("{}\n{}", fix_html(file_name, error), yes_no_buttons(&token));
    let fallback = html_to_plain(&ctx.account.sanitize_html(html.clone()));
    crate::builtin::cfg::send_menu(&ctx.account, ctx, html, fallback).await
}

async fn send_load_confirm_direct(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
    reason: &str,
) -> anyhow::Result<()> {
    let payload = json!({
        "act": "load_confirm",
        "stage": 1,
        "source": source,
        "file_name": file_name,
        "reason": reason,
    });
    let token = make_token(&ctx.account, payload);
    let html = format!("{}\n{}", malicious_html(file_name, reason, source.len()), yes_no_buttons(&token));
    let fallback = html_to_plain(&ctx.account.sanitize_html(html.clone()));
    crate::builtin::cfg::send_menu(&ctx.account, ctx, html, fallback).await
}

/// Handles compile errors before loading: offers AI fixing when configured.
pub async fn handle_compile_error(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
    error: &str,
) -> anyhow::Result<()> {
    if ai_configured(&ctx.account) && fix_enabled(&ctx.account) {
        return send_fix_prompt_direct(ctx, source, file_name, error, 0).await;
    }
    let html = format!(
        " <b>Ошибка компиляции модуля</b>\n<blockquote expandable><code>{}</code></blockquote>",
        escape_html(error.trim())
    );
    answer_html(ctx, html).await
}

/// Reviews a module before loading. Returns `true` when an interactive prompt was sent.
pub async fn review_module_direct(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
) -> anyhow::Result<bool> {
    if !ai_configured(&ctx.account) || !malicious_check_enabled(&ctx.account) {
        return Ok(false);
    }
    match review_code(&ctx.account, source, file_name).await {
        Ok(review) => {
            if review.malicious {
                send_load_confirm_direct(ctx, source, file_name, &review.reason).await?;
                return Ok(true);
            }
            // Compiler/import errors are handled by real checks; AI must not block loading
            // working modules because of hallucinated syntax problems.
            let _ = review.errors;
            Ok(false)
        }
        Err(err) => {
            warn!("AI review failed: {err}");
            Ok(false)
        }
    }
}

/// Handles an installation/import error: offers AI fixing when configured.
pub async fn handle_install_error(
    ctx: &CommandContext,
    source: &str,
    file_name: &str,
    error: &str,
) -> anyhow::Result<()> {
    if ai_configured(&ctx.account) && fix_enabled(&ctx.account) {
        return send_fix_prompt_direct(ctx, source, file_name, error, 0).await;
    }
    let html = format!(
        " <b>Не удалось загрузить модуль</b>\n<blockquote expandable><code>{}</code></blockquote>",
        escape_html(error.trim())
    );
    answer_html(ctx, html).await
}

async fn edit_text_panel(
    api: &Arc<BotApi>,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    html: &str,
) -> anyhow::Result<()> {
    crate::builtin::help::edit_panel(api, inline_message_id, chat_id, message_id, html).await
}

async fn send_fix_prompt_edit(
    account: &Arc<crate::runtime::AccountRuntime>,
    api: &Arc<BotApi>,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    source: &str,
    file_name: &str,
    error: &str,
    attempt: u32,
) -> anyhow::Result<()> {
    let payload = json!({
        "act": "fix",
        "source": source,
        "file_name": file_name,
        "error": error,
        "attempt": attempt,
    });
    let token = make_token(account, payload);
    let html = format!("{}\n{}", fix_html(file_name, error), yes_no_buttons(&token));
    edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await
}

async fn send_load_confirm_edit(
    account: &Arc<crate::runtime::AccountRuntime>,
    api: &Arc<BotApi>,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    source: &str,
    file_name: &str,
    reason: &str,
    stage: u32,
) -> anyhow::Result<()> {
    let payload = json!({
        "act": "load_confirm",
        "stage": stage,
        "source": source,
        "file_name": file_name,
        "reason": reason,
    });
    let token = make_token(account, payload);
    let text = if stage <= 1 {
        malicious_html(file_name, reason, source.len())
    } else {
        " <b>Вы уверены, что не хотите загружать модуль?</b>\n\n<i>Модуль помечен ИИ как потенциально опасный. Нажмите «Нет» ещё раз, чтобы точно отменить загрузку.</i>".to_string()
    };
    let html = format!("{}\n{}", text, yes_no_buttons(&token));
    edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await
}

async fn edit_loaded_card(
    account: &Arc<crate::runtime::AccountRuntime>,
    api: &Arc<BotApi>,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    meta: &crate::heroku_mods::HModule,
    installed: &[String],
) -> anyhow::Result<()> {
    let html = crate::builtin::loader::render_loaded_html(account.lang(), &account.prefix(), meta, installed);
    edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await
}

async fn continue_after_fix_edit(
    account: &Arc<crate::runtime::AccountRuntime>,
    api: &Arc<BotApi>,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
    source: String,
    file_name: &str,
    attempt: u32,
) -> anyhow::Result<()> {
    // 1. Compile again.
    if let Err(error) = crate::heroku_mods::compile_source(account.as_ref(), &source, file_name).await {
        if ai_configured(account) && fix_enabled(account) && attempt < 2 {
            return send_fix_prompt_edit(account, api, inline_message_id, chat_id, message_id, &source, file_name, &error, attempt).await;
        }
        let html = format!(
            " <b>Не удалось исправить модуль</b>\n<blockquote expandable><code>{}</code></blockquote>",
            escape_html(error.trim())
        );
        return edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await;
    }
    // 2. Security / static review.
    if ai_configured(account) && malicious_check_enabled(account) {
        match review_code(account, &source, file_name).await {
            Ok(review) => {
                if review.malicious {
                    return send_load_confirm_edit(
                        account,
                        api,
                        inline_message_id,
                        chat_id,
                        message_id,
                        &source,
                        file_name,
                        &review.reason,
                        1,
                    )
                    .await;
                }
                if !review.errors.trim().is_empty() && fix_enabled(account) && attempt < 2 {
                    return send_fix_prompt_edit(
                        account,
                        api,
                        inline_message_id,
                        chat_id,
                        message_id,
                        &source,
                        file_name,
                        &review.errors,
                        attempt,
                    )
                    .await;
                }
            }
            Err(err) => warn!("AI review after fix failed: {err}"),
        }
    }
    // 3. Install.
    match crate::builtin::loader::install_module_source(account.as_ref(), &source, file_name).await {
        Ok((meta, installed)) => {
            edit_loaded_card(account, api, inline_message_id, chat_id, message_id, &meta, &installed).await
        }
        Err(error) => {
            if ai_configured(account) && fix_enabled(account) && attempt < 2 {
                return send_fix_prompt_edit(
                    account,
                    api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    &source,
                    file_name,
                    &error,
                    attempt,
                )
                .await;
            }
            let html = format!(
                " <b>Не удалось загрузить модуль</b>\n<blockquote expandable><code>{}</code></blockquote>",
                escape_html(error.trim())
            );
            edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await
        }
    }
}

/// Handles `a:<token>:<action>` callback queries from AI prompts.
pub async fn handle_callback(
    account: &Arc<crate::runtime::AccountRuntime>,
    api: &Arc<BotApi>,
    cb_id: &str,
    data: &str,
    inline_message_id: Option<&str>,
    chat_id: Option<i64>,
    message_id: Option<i64>,
) -> anyhow::Result<()> {
    let parts: Vec<&str> = data.splitn(3, ':').collect();
    if parts.len() != 3 || parts[0] != "a" {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    }
    let token = parts[1];
    let action = parts[2];
    let Some(payload) = account.take_callback(token) else {
        api.answer_callback(cb_id, "", false).await;
        return Ok(());
    };
    let act = payload.get("act").and_then(Value::as_str).unwrap_or("");
    let source = payload.get("source").and_then(Value::as_str).unwrap_or("").to_string();
    let file_name = payload.get("file_name").and_then(Value::as_str).unwrap_or("module.py").to_string();
    match (act, action) {
        ("load_confirm", "yes") => {
            api.answer_callback(cb_id, "", false).await;
            match crate::builtin::loader::install_module_source(account.as_ref(), &source, &file_name).await {
                Ok((meta, installed)) => {
                    edit_loaded_card(account, api, inline_message_id, chat_id, message_id, &meta, &installed).await?;
                }
                Err(error) => {
                    if ai_configured(account) && fix_enabled(account) {
                        let attempt = payload.get("attempt").and_then(Value::as_u64).unwrap_or(0) as u32;
                        send_fix_prompt_edit(
                            account,
                            api,
                            inline_message_id,
                            chat_id,
                            message_id,
                            &source,
                            &file_name,
                            &error,
                            attempt,
                        )
                        .await?;
                    } else {
                        let html = format!(
                            " <b>Не удалось загрузить модуль</b>\n<blockquote expandable><code>{}</code></blockquote>",
                            escape_html(error.trim())
                        );
                        edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await?;
                    }
                }
            }
        }
        ("load_confirm", "no") => {
            let stage = payload.get("stage").and_then(Value::as_u64).unwrap_or(1);
            if stage < 2 {
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                send_load_confirm_edit(
                    account,
                    api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    &source,
                    &file_name,
                    reason,
                    (stage + 1) as u32,
                )
                .await?;
                api.answer_callback(cb_id, "", false).await;
            } else {
                edit_text_panel(
                    api,
                    inline_message_id,
                    chat_id,
                    message_id,
                    "<p>Загрузка модуля отменена.</p>",
                )
                .await?;
                api.answer_callback(cb_id, "", false).await;
            }
        }
        ("fix", "yes") => {
            let error = payload.get("error").and_then(Value::as_str).unwrap_or("");
            let attempt = payload.get("attempt").and_then(Value::as_u64).unwrap_or(0) as u32;
            api.answer_callback(cb_id, "Исправляю…", false).await;
            edit_text_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                &account.sanitize_html("<p> <b>Исправляю модуль…</b></p>".to_string()),
            )
            .await?;
            match fix_code(account, &source, error).await {
                Ok(fixed) => {
                    continue_after_fix_edit(
                        account,
                        api,
                        inline_message_id,
                        chat_id,
                        message_id,
                        fixed,
                        &file_name,
                        attempt + 1,
                    )
                    .await?;
                }
                Err(err) => {
                    let html = format!(
                        " <b>ИИ не смог исправить модуль</b>\n<blockquote expandable><code>{}</code></blockquote>",
                        escape_html(&err)
                    );
                    edit_text_panel(api, inline_message_id, chat_id, message_id, &account.sanitize_html(html)).await?;
                }
            }
        }
        ("fix", "no") => {
            edit_text_panel(
                api,
                inline_message_id,
                chat_id,
                message_id,
                "<p>Исправление отменено.</p>",
            )
            .await?;
            api.answer_callback(cb_id, "", false).await;
        }
        _ => {
            api.answer_callback(cb_id, "", false).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_history_is_trimmed_and_starts_with_user() {
        let mut history = Vec::new();
        for index in 0..10 {
            append_history(&mut history, format!("q{index}"), format!("a{index}"));
        }
        assert_eq!(history.len(), MAX_HISTORY_MESSAGES);
        assert_eq!(
            history.first().and_then(|item| item.get("role")).and_then(Value::as_str),
            Some("user")
        );
        assert_eq!(
            history.last().and_then(|item| item.get("content")).and_then(Value::as_str),
            Some("a9")
        );
    }

    #[test]
    fn reply_context_is_included_in_prompt() {
        let content = build_user_content(Some("Привет, как дела?"), "Переведи на английский");
        assert!(content.contains("Сообщение, на которое отвечает пользователь"));
        assert!(content.contains("Привет, как дела?"));
        assert!(content.contains("Переведи на английский"));
        let only_reply = build_user_content(Some("Текст сообщения"), "");
        assert!(only_reply.contains("ответь на это сообщение"));
        assert!(build_user_content(None, "вопрос").contains("Запрос пользователя"));
    }

    #[test]
    fn reset_commands_are_recognized() {
        assert!(is_reset_command("Сброс"));
        assert!(is_reset_command(" clear "));
        assert!(!is_reset_command("сбрось настройки"));
    }

    #[test]
    fn clipping_adds_ellipsis() {
        let text = "а".repeat(30);
        let clipped = clip_text(&text, 10);
        assert_eq!(clipped.chars().count(), 11);
        assert!(clipped.ends_with('…'));
        assert_eq!(clip_text("коротко", 10), "коротко");
    }
}
