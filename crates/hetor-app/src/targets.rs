//! Shared user-target resolution for commands that accept an argument or a replied message
//! (Heroku `_resolve_user` behaviour: @username, numeric ID or reply sender).

use hetor_core::util::escape_html;
use hetor_tl::UserInfo;

use crate::registry::CommandContext;

/// Why a target user could not be resolved.
#[derive(Clone, Debug)]
pub enum TargetError {
    NoUser,
    NotFound(String),
    NotAUser,
}

/// Resolves a user from an explicit argument (`@username` / numeric ID) or, when the argument
/// is empty, from the author of the replied message.
pub async fn resolve_user_target(
    ctx: &CommandContext,
    raw: Option<&str>,
) -> Result<UserInfo, TargetError> {
    if let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) {
        let cleaned = raw.trim_start_matches('@');
        if cleaned.is_empty() {
            return Err(TargetError::NotFound(raw.to_string()));
        }
        if let Ok(id) = cleaned.parse::<i64>() {
            return Ok(UserInfo::from_id(id));
        }
        return match ctx.account.tg.client.resolve_username(cleaned).await {
            Ok(Some(peer)) => match hetor_tl::user_info_from_peer(&peer) {
                Some(info) => Ok(info),
                None => Err(TargetError::NotAUser),
            },
            Ok(None) => Err(TargetError::NotFound(cleaned.to_string())),
            Err(err) => {
                tracing::debug!("resolve_username({cleaned}) failed: {err}");
                Err(TargetError::NotFound(cleaned.to_string()))
            }
        };
    }

    let Some(message) = ctx.reply_message().await else {
        return Err(TargetError::NoUser);
    };
    if let Some(info) = hetor_tl::message_sender_info(&message) {
        return Ok(info);
    }
    match hetor_tl::sender_user_id(&message) {
        Some(id) => Ok(UserInfo::from_id(id)),
        None => Err(TargetError::NotAUser),
    }
}

/// `<a href="tg://user?id=…">Name</a>` mention used in formatted replies.
pub fn user_mention_html(user: &UserInfo) -> String {
    format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        user.id,
        escape_html(&user.display_name())
    )
}
