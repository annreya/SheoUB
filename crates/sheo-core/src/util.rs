use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

/// Russian keyboard layout rows used for layout-agnostic prefix matching.
const LAYOUT_RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.Ё\"№;%:?ЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭ/ЯЧСМИТЬБЮ,";
/// English keyboard layout rows (same length as [`LAYOUT_RU`]).
const LAYOUT_EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./~@#$%^&QWERTYUIOP{}ASDFGHJKL:\"|ZXCVBNM<>?";

/// Translates characters between Russian and English keyboard layouts.
///
/// For example `ю` becomes `.` and `.` becomes `ю`, so a user who forgot to switch
/// the layout can still type a command.
pub fn layout_translate(text: &str) -> String {
    let ru: Vec<char> = LAYOUT_RU.chars().collect();
    let en: Vec<char> = LAYOUT_EN.chars().collect();
    text.chars()
        .map(|ch| {
            // English letters are checked first: punctuation present in both rows
            // (`.`, `,`) must behave like the original `str.maketrans(en+ru)` table,
            // where the second half overrides the first.
            if let Some(index) = en.iter().position(|item| *item == ch) {
                ru.get(index).copied().unwrap_or(ch)
            } else if let Some(index) = ru.iter().position(|item| *item == ch) {
                en.get(index).copied().unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// Finds which of the configured prefixes starts the text.
///
/// Longer prefixes take priority. If none matches literally, the text is compared
/// against the layout-translated prefixes; the flag tells whether the caller should
/// translate the whole message with [`layout_translate`] before parsing it.
pub fn match_prefix(text: &str, prefixes: &[String]) -> Option<(String, bool)> {
    let mut ordered: Vec<&String> = prefixes.iter().filter(|prefix| !prefix.is_empty()).collect();
    ordered.sort_by_key(|prefix| std::cmp::Reverse(prefix.chars().count()));
    for prefix in &ordered {
        if text.starts_with(prefix.as_str()) {
            return Some(((*prefix).clone(), false));
        }
    }
    for prefix in &ordered {
        let translated = layout_translate(prefix);
        if !translated.is_empty() && text.starts_with(&translated) {
            return Some(((*prefix).clone(), true));
        }
    }
    None
}

/// Escapes text for inclusion in HTML content.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escapes text for inclusion inside a double-quoted HTML attribute.
pub fn escape_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Truncates by Unicode chars and appends an ellipsis when needed.
pub fn truncate(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Writes bytes to `path` atomically: temp file in the same directory, fsync, rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        tighten_dir(parent);
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!(".{file_name}.tmp"));
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    tighten_file(&tmp);
    if path.exists() {
        // Windows rename does not replace existing files.
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    tighten_file(path);
    Ok(())
}

/// Reads a text file; returns `None` when the file does not exist.
pub fn read_text(path: &Path) -> std::io::Result<Option<String>> {
    match File::open(path) {
        Ok(mut file) => {
            let mut buf = String::new();
            file.read_to_string(&mut buf)?;
            Ok(Some(buf))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Marks a file as private (owner read/write only) on Unix systems.
pub fn tighten_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Marks a directory as private (owner only) on Unix systems.
pub fn tighten_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Generates an URL-safe random token of `len` characters.
pub fn random_token(len: usize) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = (0..len).map(|_| rand::random::<u8>()).collect();
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    encoded.chars().take(len).collect()
}

/// Generates a positive 63-bit random id (suitable for MTProto random_id).
pub fn random_id() -> i64 {
    rand::random::<i64>() & i64::MAX
}

/// Formats uptime the way the reference userbot does (`1 day(s), 2:03:04` or `2:03:04`).
pub fn heroku_uptime(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let remainder = total_secs % 86_400;
    let hours = remainder / 3_600;
    let minutes = (remainder % 3_600) / 60;
    let seconds = remainder % 60;
    if days > 0 {
        format!("{days} day(s), {hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

/// Formats seconds into `1d 2h 3m 4s`, skipping zero units.
pub fn format_duration(total_secs: u64) -> String {
    let mut secs = total_secs;
    let days = secs / 86_400;
    secs %= 86_400;
    let hours = secs / 3_600;
    secs %= 3_600;
    let minutes = secs / 60;
    secs %= 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    if secs > 0 || parts.is_empty() {
        parts.push(format!("{secs}s"));
    }
    parts.join(" ")
}

/// Replaces Heroku-style positional `{}` placeholders one by one.
pub fn fill_placeholders(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    for arg in args {
        if let Some(index) = rest.find("{}") {
            out.push_str(&rest[..index]);
            out.push_str(arg);
            rest = &rest[index + 2..];
        } else {
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Replaces named `{key}` placeholders in a template (e.g. `{prefix}`, `{0}`).
pub fn apply_template(template: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in pairs {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

/// Converts Telegram/Heroku HTML into readable plain text (best-effort fallback).
pub fn html_to_plain(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            for c in chars.by_ref() {
                if c == '>' {
                    break;
                }
                tag.push(c);
            }
            let lower = tag.trim().to_lowercase();
            if lower.starts_with("br")
                || lower.starts_with("hr")
                || lower.starts_with("/p")
                || lower.starts_with("/blockquote")
                || lower.starts_with("/li")
                || lower.starts_with("/details")
                || lower.starts_with("/summary")
                || lower.starts_with("/h")
                || lower.starts_with("/footer")
                || lower.starts_with("/pre")
            {
                out.push('\n');
            }
        } else {
            out.push(ch);
        }
    }
    let decoded = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    decoded
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_emoji_codepoint(cp: u32) -> bool {
    matches!(
        cp,
        0x1F000..=0x1FAFF
            | 0x2600..=0x27BF
            | 0x231A..=0x231B
            | 0x23E9..=0x23EC
            | 0x23F0
            | 0x23F3
            | 0x23F8..=0x23FA
            | 0x2B00..=0x2BFF
            | 0xFE00..=0xFE0F
            | 0x200D
            | 0x20E3
            | 0xE0020..=0xE007F
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2934..=0x2935
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x2199
            | 0x21A9..=0x21AA
            | 0x24C2
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
    )
}

/// Removes emoji and emoji modifiers from plain text (used when the account has no Premium).
pub fn strip_emojis(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut after_emoji = false;
    for ch in input.chars() {
        if is_emoji_codepoint(ch as u32) {
            after_emoji = true;
            continue;
        }
        if after_emoji && ch == ' ' {
            after_emoji = false;
            continue;
        }
        after_emoji = false;
        out.push(ch);
    }
    out.trim().to_string()
}

/// Replaces premium-only custom emoji tags with their regular emoji fallback.
/// Regular emoji are allowed for non-premium accounts and must stay visible.
pub fn strip_emojis_html(html: &str) -> String {
    let mut cleaned = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<tg-emoji") {
        cleaned.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(open_end) = after.find('>') {
            let inner_start = open_end + 1;
            if let Some(close_rel) = after[inner_start..].find("</tg-emoji>") {
                cleaned.push_str(&after[inner_start..inner_start + close_rel]);
                rest = &after[inner_start + close_rel + "</tg-emoji>".len()..];
                continue;
            }
            rest = &after[inner_start..];
        } else {
            rest = "";
        }
    }
    cleaned.push_str(rest);
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_and_attributes() {
        assert_eq!(escape_html("a<b>&c"), "a&lt;b&gt;&amp;c");
        assert_eq!(escape_attr("\"x\" 'y' & <z>"), "&quot;x&quot; &#39;y&#39; &amp; &lt;z&gt;");
    }

    #[test]
    fn truncates_by_chars() {
        assert_eq!(truncate("привет", 10), "привет");
        assert_eq!(truncate("привет мир", 4), "при…");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(61), "1m 1s");
        assert_eq!(format_duration(90_061), "1d 1h 1m 1s");
    }

    #[test]
    fn random_tokens_have_requested_length() {
        assert_eq!(random_token(12).len(), 12);
        assert!(random_id() >= 0);
    }

    #[test]
    fn translates_keyboard_layout() {
        assert_eq!(layout_translate("ю"), ".");
        assert_eq!(layout_translate("."), "ю");
        assert_eq!(layout_translate("юру"), ".he");
        assert_eq!(layout_translate("привет"), "ghbdtn");
    }

    #[test]
    fn matches_prefix_directly_and_with_wrong_layout() {
        let prefixes = vec![".".to_string()];
        assert_eq!(match_prefix(".help", &prefixes), Some((".".to_string(), false)));
        assert_eq!(match_prefix("юhelp", &prefixes), Some((".".to_string(), true)));
        assert!(match_prefix("help", &prefixes).is_none());

        let multi = vec!["..".to_string(), ".".to_string()];
        let (prefix, switched) = match_prefix("..help", &multi).unwrap();
        assert_eq!(prefix, "..");
        assert!(!switched);
        assert!(match_prefix("", &prefixes).is_none());
    }

    #[test]
    fn strips_emojis_and_custom_emoji_tags() {
        assert_eq!(strip_emojis("🧩 Help"), "Help");
        assert_eq!(strip_emojis("✅ включено"), "включено");
        assert_eq!(strip_emojis("Привет 👋 мир"), "Привет мир");
        assert_eq!(strip_emojis("⌘ ◦ • →"), "⌘ ◦ • →");
        assert_eq!(
            strip_emojis_html("<p>😎 <b>Готово</b></p>"),
            "<p>😎 <b>Готово</b></p>"
        );
        assert_eq!(
            strip_emojis_html("<tg-emoji emoji-id=1>😎</tg-emoji> <b>Текст</b>"),
            "😎 <b>Текст</b>"
        );
    }

    #[test]
    fn fills_positional_and_named_placeholders() {
        assert_eq!(fill_placeholders("Модулей: {}, скрыто: {}", &["19", "0"]), "Модулей: 19, скрыто: 0");
        assert_eq!(
            apply_template("Модуль <code>{}</code>, {prefix}help", &[("prefix", ".")]),
            "Модуль <code>{}</code>, .help"
        );
        assert_eq!(
            html_to_plain("<b>Модуль</b> <code>x</code><br>строка &amp; ещё"),
            "Модуль x\nстрока & ещё"
        );
    }

    #[test]
    fn atomic_write_replaces_content() {
        let dir = std::env::temp_dir().join(format!("sheo-test-{}", random_token(8)));
        let path = dir.join("file.txt");
        atomic_write(&path, b"first").unwrap();
        atomic_write(&path, b"second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
