//! Minimal Telegram Bot API client used for interactive inline-keyboard UI.
//!
//! Messages with callback buttons are sent by the account's own inline bot, exactly like
//! the reference userbot does: the bot talks to Telegram over HTTPS Bot API, and the userbot
//! process long-polls `getUpdates` and dispatches `callback_query` updates.

use std::time::Duration;

use serde_json::{Value, json};
use tracing::debug;

#[derive(Clone)]
pub struct BotApi {
    http: reqwest::Client,
    token: String,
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
        })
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
                    "allowed_updates": ["callback_query", "message"],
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

    pub async fn edit_message(
        &self,
        chat_id: i64,
        message_id: i64,
        text: &str,
        reply_markup: Option<Value>,
    ) -> anyhow::Result<()> {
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
            .text("caption", caption.to_string())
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

    /// Edits a Rich Message via `editMessageText` with the `rich_message` field.
    pub async fn edit_rich_message(&self, chat_id: i64, message_id: i64, html: &str) -> anyhow::Result<()> {
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "rich_message": { "html": html },
        });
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
    sheo_core::util::escape_html(value)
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
                sheo_core::util::escape_attr(url),
                esc(label)
            )
        })
        .collect();
    format!("<tg-button-row align=\"{align}\">{}</tg-button-row>", items.join(""))
}
