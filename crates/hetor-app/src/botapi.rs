//! Minimal Telegram Bot API client used for interactive Rich Message UI.
//!
//! The account's own inline bot answers inline queries with rich articles (`rich_article_result`),
//! the userbot posts the chosen result into the chat where the command was typed, and the bot
//! edits the article in place through `editMessageText`/`rich_message` (by `inline_message_id`).
//! The userbot process long-polls `getUpdates` and dispatches `callback_query`/`inline_query`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tracing::debug;

#[derive(Clone)]
pub struct BotApi {
    http: reqwest::Client,
    token: String,
    premium: Arc<AtomicBool>,
}

impl BotApi {
    pub fn new(token: &str, proxy_url: Option<&str>) -> anyhow::Result<Self> {
        let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(90));
        if let Some(proxy) = proxy_url.map(str::trim).filter(|value| !value.is_empty()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy)?);
        }
        Ok(Self {
            http: builder.build()?,
            token: token.trim().to_string(),
            premium: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn set_premium(&self, premium: bool) {
        self.premium.store(premium, Ordering::Relaxed);
    }

    fn sanitize_text(&self, text: &str) -> String {
        hetor_core::util::strip_emojis(text)
    }

    fn sanitize_html(&self, html: &str) -> String {
        hetor_core::util::strip_emojis_html(html)
    }

    async fn call(&self, method: &str, body: Value) -> anyhow::Result<Value> {
        let url = format!("https://api.telegram.org/bot{}/{method}", self.token);
        let response = self.http.post(&url).json(&body).send().await?;
        let value: Value = response.json().await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            let description = value
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            anyhow::bail!("Bot API {method} failed: {description}");
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn get_me(&self) -> anyhow::Result<Value> {
        self.call("getMe", json!({})).await
    }

    pub async fn get_updates(&self, offset: i64, timeout_secs: u32) -> anyhow::Result<Vec<Value>> {
        let result = self
            .call(
                "getUpdates",
                json!({
                    "offset": offset,
                    "timeout": timeout_secs,
                    "allowed_updates": ["callback_query", "message", "inline_query"],
                }),
            )
            .await?;
        Ok(result.as_array().cloned().unwrap_or_default())
    }

    pub async fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        reply_markup: Option<Value>,
    ) -> anyhow::Result<i64> {
        let text = self.sanitize_html(text);
        let mut body = json!({
            "chat_id": chat_id,
            "text": text,
            "parse_mode": "HTML",
            "disable_web_page_preview": true,
        });
        if let Some(markup) = reply_markup {
            body["reply_markup"] = markup;
        }
        let result = self.call("sendMessage", body).await?;
        Ok(result.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// Sends a raw HTML message (no emoji sanitizing) into a forum topic via Bot API.
    pub async fn send_topic_message_raw(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        text: &str,
        reply_markup: Option<Value>,
    ) -> anyhow::Result<i64> {
        let mut body = json!({
            "chat_id": chat_id,
            "text": text,
            "parse_mode": "HTML",
            "disable_web_page_preview": true,
        });
        if let Some(thread_id) = thread_id {
            body["message_thread_id"] = json!(thread_id);
        }
        if let Some(markup) = reply_markup {
            body["reply_markup"] = markup;
        }
        let result = self.call("sendMessage", body).await?;
        Ok(result.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// Sends a document into a forum topic with a raw HTML caption and optional inline keyboard.
    pub async fn send_document_topic_raw(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        file_name: &str,
        bytes: Vec<u8>,
        mime: &str,
        caption: &str,
        reply_markup: Option<Value>,
    ) -> anyhow::Result<i64> {
        let url = format!("https://api.telegram.org/bot{}/sendDocument", self.token);
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(file_name.to_string())
            .mime_str(mime)?;
        let mut form = reqwest::multipart::Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", caption.to_string())
            .text("parse_mode", "HTML".to_string())
            .part("document", part);
        if let Some(thread_id) = thread_id {
            form = form.text("message_thread_id", thread_id.to_string());
        }
        if let Some(markup) = reply_markup {
            form = form.text("reply_markup", markup.to_string());
        }
        let response = self.http.post(&url).multipart(form).send().await?;
        let value: Value = response.json().await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            anyhow::bail!(
                "Bot API sendDocument failed: {}",
                value.get("description").and_then(Value::as_str).unwrap_or("unknown error")
            );
        }
        Ok(value
            .pointer("/result/message_id")
            .and_then(Value::as_i64)
            .unwrap_or(0))
    }

    /// Downloads a file uploaded to this bot by its Bot API `file_id`.
    pub async fn get_file_bytes(&self, file_id: &str) -> anyhow::Result<Vec<u8>> {
        let result = self.call("getFile", json!({ "file_id": file_id })).await?;
        let file_path = result
            .get("file_path")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Bot API getFile returned no file_path"))?;
        let url = format!("https://api.telegram.org/file/bot{}/{file_path}", self.token);
        let response = self.http.get(&url).send().await?;
        if !response.status().is_success() {
            anyhow::bail!("Bot API file download failed: {}", response.status());
        }
        Ok(response.bytes().await?.to_vec())
    }

    pub async fn edit_message(
        &self,
        chat_id: i64,
        message_id: i64,
        text: &str,
        reply_markup: Option<Value>,
    ) -> anyhow::Result<()> {
        let text = self.sanitize_html(text);
        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": text,
            "parse_mode": "HTML",
            "disable_web_page_preview": true,
        });
        if let Some(markup) = reply_markup {
            body["reply_markup"] = markup;
        }
        match self.call("editMessageText", body).await {
            Ok(_) => Ok(()),
            Err(err) => {
                if err.to_string().contains("message is not modified") {
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    pub async fn answer_callback(&self, callback_id: &str, text: &str, alert: bool) {
        let text = self.sanitize_text(text);
        let body = json!({
            "callback_query_id": callback_id,
            "text": text,
            "show_alert": alert,
        });
        if let Err(err) = self.call("answerCallbackQuery", body).await {
            debug!("answerCallbackQuery failed: {err}");
        }
    }

    pub async fn send_document(
        &self,
        chat_id: i64,
        file_name: &str,
        bytes: Vec<u8>,
        caption: &str,
    ) -> anyhow::Result<()> {
        let url = format!("https://api.telegram.org/bot{}/sendDocument", self.token);
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(file_name.to_string())
            .mime_str("text/x-python")?;
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", self.sanitize_html(caption))
            .text("parse_mode", "HTML".to_string())
            .part("document", part);
        let response = self.http.post(&url).multipart(form).send().await?;
        let value: Value = response.json().await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            anyhow::bail!(
                "Bot API sendDocument failed: {}",
                value.get("description").and_then(Value::as_str).unwrap_or("unknown error")
            );
        }
        Ok(())
    }

    /// Sends a Rich Message (article with blocks) via Bot API `sendRichMessage`.
    pub async fn send_rich_message(&self, chat_id: i64, html: &str) -> anyhow::Result<i64> {
        let html = self.sanitize_html(html);
        let result = self
            .call(
                "sendRichMessage",
                json!({
                    "chat_id": chat_id,
                    "rich_message": { "html": html },
                }),
            )
            .await?;
        Ok(result.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// Sends a raw Rich HTML message into a forum topic (no emoji sanitizing).
    pub async fn send_rich_message_topic_raw(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        html: &str,
    ) -> anyhow::Result<i64> {
        let mut body = json!({
            "chat_id": chat_id,
            "rich_message": { "html": html },
        });
        if let Some(thread_id) = thread_id {
            body["message_thread_id"] = json!(thread_id);
        }
        let result = self.call("sendRichMessage", body).await?;
        Ok(result.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    /// Sends a Rich HTML message with an attached document into a forum topic.
    pub async fn send_rich_document_topic_raw(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        file_name: &str,
        bytes: Vec<u8>,
        mime: &str,
        html: &str,
        media_id: &str,
    ) -> anyhow::Result<i64> {
        let url = format!("https://api.telegram.org/bot{}/sendRichMessage", self.token);
        let rich = json!({
            "html": html,
            "media": [{
                "id": media_id,
                "media": {
                    "type": "document",
                    "media": format!("attach://{media_id}"),
                }
            }]
        });
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(file_name.to_string())
            .mime_str(mime)?;
        let mut form = reqwest::multipart::Form::new()
            .text("chat_id", chat_id.to_string())
            .text("rich_message", rich.to_string())
            .part(media_id.to_string(), part);
        if let Some(thread_id) = thread_id {
            form = form.text("message_thread_id", thread_id.to_string());
        }
        let response = self.http.post(&url).multipart(form).send().await?;
        let value: Value = response.json().await?;
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            anyhow::bail!(
                "Bot API sendRichMessage failed: {}",
                value.get("description").and_then(Value::as_str).unwrap_or("unknown error")
            );
        }
        Ok(value
            .pointer("/result/message_id")
            .and_then(Value::as_i64)
            .unwrap_or(0))
    }

    /// Enables inline mode for the bot (so its results can be sent into any chat by the userbot).
    pub async fn set_inline_mode(&self, placeholder: &str) -> anyhow::Result<()> {
        self.call(
            "setMySettings",
            json!({
                "supports_inline_queries": true,
                "inline_query_placeholder": placeholder,
            }),
        )
        .await?;
        Ok(())
    }

    /// Answers an inline query with pre-built results.
    pub async fn answer_inline_query(
        &self,
        inline_query_id: &str,
        results: Value,
        cache_time: u32,
    ) -> anyhow::Result<()> {
        self.call(
            "answerInlineQuery",
            json!({
                "inline_query_id": inline_query_id,
                "results": results,
                "cache_time": cache_time,
                "is_personal": true,
            }),
        )
        .await?;
        Ok(())
    }

    /// Edits a Rich Message via `editMessageText` with the `rich_message` field.
    pub async fn edit_rich_message(&self, chat_id: i64, message_id: i64, html: &str) -> anyhow::Result<()> {
        let html = self.sanitize_html(html);
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "rich_message": { "html": html },
        });
        self.edit_rich_body(body).await
    }

    /// Edits a Rich Message sent through inline mode (`inline_message_id` instead of chat/message).
    pub async fn edit_rich_inline_message(
        &self,
        inline_message_id: &str,
        html: &str,
    ) -> anyhow::Result<()> {
        let html = self.sanitize_html(html);
        let body = json!({
            "inline_message_id": inline_message_id,
            "rich_message": { "html": html },
        });
        self.edit_rich_body(body).await
    }

    async fn edit_rich_body(&self, body: Value) -> anyhow::Result<()> {
        match self.call("editMessageText", body).await {
            Ok(_) => Ok(()),
            Err(err) => {
                if err.to_string().contains("message is not modified") {
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    pub async fn delete_message(&self, chat_id: i64, message_id: i64) {
        let _ = self
            .call("deleteMessage", json!({"chat_id": chat_id, "message_id": message_id}))
            .await;
    }
}

/// Builds an inline query result that sends a Rich Message article (`InputRichMessageContent`).
pub fn rich_article_result(id: &str, title: &str, description: &str, html: &str) -> Value {
    let mut result = json!({
        "type": "article",
        "id": id,
        "title": title,
        "input_message_content": {
            "rich_message": { "html": html },
        },
    });
    if !description.is_empty() {
        result["description"] = json!(description);
    }
    result
}

/// Builds an inline keyboard JSON value from rows of `(text, callback_data)`.
pub fn keyboard(rows: Vec<Vec<(String, String)>>) -> Value {
    let inline: Vec<Vec<Value>> = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|(text, data)| json!({"text": text, "callback_data": data}))
                .collect()
        })
        .collect();
    json!({ "inline_keyboard": inline })
}

/// Escapes text for Telegram HTML parse mode.
pub fn esc(value: &str) -> String {
    hetor_core::util::escape_html(value)
}

/// Encodes callback data the way Rich HTML `<tg-button data="…">` expects it.
pub fn rich_button_data(data: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE.encode(data.as_bytes())
}

/// Builds a Rich HTML `<tg-button-row>` of callback buttons from `(label, data)` pairs.
pub fn rich_button_row(buttons: &[(String, String)]) -> String {
    let items: Vec<String> = buttons
        .iter()
        .map(|(label, data)| {
            format!(
                "<tg-button type=\"callback_data\" data=\"{}\">{}</tg-button>",
                rich_button_data(data),
                esc(label)
            )
        })
        .collect();
    format!("<tg-button-row>{}</tg-button-row>", items.join(""))
}

/// Builds a Rich HTML `<tg-button-row align="…">` from `(label, url)` pairs.
pub fn rich_url_row(align: &str, buttons: &[(String, String)]) -> String {
    let items: Vec<String> = buttons
        .iter()
        .map(|(label, url)| {
            format!(
                "<tg-button type=\"url\" url=\"{}\">{}</tg-button>",
                hetor_core::util::escape_attr(url),
                esc(label)
            )
        })
        .collect();
    format!("<tg-button-row align=\"{align}\">{}</tg-button-row>", items.join(""))
}
