//! Minimal Telegram-HTML parser producing plain text plus TL message entities.
//!
//! Supports the subset of formatting used by the reference userbot texts:
//! `<b>/<strong>`, `<i>/<em>`, `<u>/<ins>`, `<s>/<strike>/<del>`, `<code>`,
//! `<pre>`, `<a href>`, `<blockquote [expandable]>`, `<tg-spoiler>`, `<tg-emoji>`,
//! `<br>`, `<hr>` and block tags producing line breaks.

use grammers_tl_types as tl;

#[derive(Clone, Debug, Default)]
pub struct ParsedHtml {
    pub text: String,
    pub entities: Vec<tl::enums::MessageEntity>,
}

enum Kind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Pre,
    Blockquote { collapsed: bool },
    Spoiler,
    TextUrl { url: String },
    CustomEmoji { document_id: i64 },
}

struct OpenTag {
    tag: String,
    start: usize,
    kind: Kind,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn attr(tag_body: &str, name: &str) -> Option<String> {
    let lower = tag_body.to_lowercase();
    let bytes = lower.as_bytes();
    let needle = format!("{name}=");
    let mut pos = 0usize;
    while let Some(found) = lower[pos..].find(&needle) {
        let at = pos + found;
        let before_ok = at == 0
            || bytes[at - 1].is_ascii_whitespace();
        if before_ok {
            let rest = &tag_body[at + needle.len()..];
            let rest = rest.trim_start();
            if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
                if let Some(end) = rest[1..].find(quote) {
                    return Some(rest[1..1 + end].to_string());
                }
            } else {
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                    .unwrap_or(rest.len());
                return Some(rest[..end].to_string());
            }
        }
        pos = at + needle.len();
    }
    None
}

fn has_attr(tag_body: &str, name: &str) -> bool {
    let lower = tag_body.to_lowercase();
    lower
        .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .any(|token| token == name || token.starts_with(&format!("{name}=")))
}

fn decode_entity(entity: &str) -> String {
    match entity {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => " ".to_string(),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            u32::from_str_radix(&entity[2..], 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| format!("&{entity};"))
        }
        _ if entity.starts_with('#') => entity[1..]
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string())
            .unwrap_or_else(|| format!("&{entity};")),
        _ => format!("&{entity};"),
    }
}

fn make_entity(kind: &Kind, start: usize, length: usize) -> Option<tl::enums::MessageEntity> {
    if length == 0 {
        return None;
    }
    let offset = start as i32;
    let length = length as i32;
    let entity = match kind {
        Kind::Bold => tl::types::MessageEntityBold { offset, length }.into(),
        Kind::Italic => tl::types::MessageEntityItalic { offset, length }.into(),
        Kind::Underline => tl::types::MessageEntityUnderline { offset, length }.into(),
        Kind::Strike => tl::types::MessageEntityStrike { offset, length }.into(),
        Kind::Code => tl::types::MessageEntityCode { offset, length }.into(),
        Kind::Pre => tl::types::MessageEntityPre {
            offset,
            length,
            language: String::new(),
        }
        .into(),
        Kind::Blockquote { collapsed } => tl::types::MessageEntityBlockquote {
            collapsed: *collapsed,
            offset,
            length,
        }
        .into(),
        Kind::Spoiler => tl::types::MessageEntitySpoiler { offset, length }.into(),
        Kind::TextUrl { url } => tl::types::MessageEntityTextUrl {
            offset,
            length,
            url: url.clone(),
        }
        .into(),
        Kind::CustomEmoji { document_id } => tl::types::MessageEntityCustomEmoji {
            offset,
            length,
            document_id: *document_id,
        }
        .into(),
    };
    Some(entity)
}

pub fn parse_html(input: &str) -> ParsedHtml {
    let mut text = String::with_capacity(input.len());
    let mut entities: Vec<(usize, usize, tl::enums::MessageEntity)> = Vec::new();
    let mut stack: Vec<OpenTag> = Vec::new();
    let mut chars = input.char_indices().peekable();
    let mut in_pre = false;

    let ensure_newline = |text: &mut String| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    };

    while let Some((idx, ch)) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            while let Some((_, c)) = chars.next() {
                if c == '>' {
                    closed = true;
                    break;
                }
                tag.push(c);
            }
            if !closed {
                text.push('<');
                continue;
            }
            let trimmed = tag.trim();
            if trimmed.starts_with('!') || trimmed.starts_with('?') {
                continue;
            }
            let is_close = trimmed.starts_with('/');
            let body = trimmed.trim_start_matches('/').trim();
            let name_part = body
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_lowercase();
            let self_closing = trimmed.ends_with('/') || matches!(name_part.as_str(), "br" | "hr" | "img");
            let tag = name_part.as_str();
            if is_close {
                if let Some(pos) = stack.iter().rposition(|open| open.tag == tag) {
                    let open = stack.remove(pos);
                    let end = utf16_len(&text);
                    if let Some(entity) = make_entity(&open.kind, open.start, end.saturating_sub(open.start)) {
                        entities.push((open.start, end, entity));
                    }
                    if matches!(tag, "pre") {
                        in_pre = false;
                    }
                } else if tag == "tg-emoji" {
                    // sanitized or unmatched custom emoji: nothing to close
                }
                if matches!(tag, "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "details" | "summary" | "footer" | "li" | "tr") {
                    ensure_newline(&mut text);
                }
                continue;
            }
            match tag {
                "br" => text.push('\n'),
                "hr" => {
                    ensure_newline(&mut text);
                    text.push_str("────────\n");
                }
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "details" | "summary" | "footer" => {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
                "li" => {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str("• ");
                }
                "tr" => {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
                "img" => {}
                "b" | "strong" => stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Bold }),
                "i" | "em" => stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Italic }),
                "u" | "ins" => stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Underline }),
                "s" | "strike" | "del" => stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Strike }),
                "code" => stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Code }),
                "pre" => {
                    in_pre = true;
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Pre });
                }
                "blockquote" => {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    let collapsed = has_attr(body, "expandable");
                    stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Blockquote { collapsed } });
                }
                "a" => {
                    let url = attr(body, "href").unwrap_or_default();
                    stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::TextUrl { url } });
                }
                "tg-spoiler" | "span" if attr(body, "class").as_deref().map(|c| c.contains("tg-spoiler")).unwrap_or(false) || tag == "tg-spoiler" => {
                    stack.push(OpenTag { tag: tag.to_string(), start: utf16_len(&text), kind: Kind::Spoiler });
                }
                "tg-emoji" => {
                    if let Some(id) = attr(body, "emoji-id").and_then(|v| v.trim().parse::<i64>().ok()) {
                        stack.push(OpenTag { tag: "tg-emoji".to_string(), start: utf16_len(&text), kind: Kind::CustomEmoji { document_id: id } });
                    }
                }
                _ => {
                    if !self_closing && tag == "span" {
                        // plain span: no formatting
                    }
                }
            }
            let _ = (idx, in_pre);
            continue;
        }
        if ch == '&' {
            let mut entity = String::new();
            let mut consumed = 0usize;
            let mut ended = false;
            let mut clone = chars.clone();
            while let Some((_, c)) = clone.next() {
                consumed += 1;
                if c == ';' {
                    ended = true;
                    break;
                }
                if entity.len() > 12 || c == '<' || c.is_whitespace() {
                    break;
                }
                entity.push(c);
            }
            if ended && !entity.is_empty() {
                for _ in 0..consumed {
                    chars.next();
                }
                text.push_str(&decode_entity(&entity));
                continue;
            }
        }
        text.push(ch);
    }
    entities.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let entities = entities.into_iter().map(|(_, _, entity)| entity).collect();
    ParsedHtml { text, entities }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_markup() {
        let parsed = parse_html("Привет, <b>мир</b> &amp; <code>x</code>!");
        assert_eq!(parsed.text, "Привет, мир & x!");
        assert_eq!(parsed.entities.len(), 2);
        let tl::enums::MessageEntity::Bold(b) = &parsed.entities[0] else { panic!() };
        assert_eq!((b.offset, b.length), (8, 3));
        let tl::enums::MessageEntity::Code(c) = &parsed.entities[1] else { panic!() };
        assert_eq!((c.offset, c.length), (14, 1));
    }

    #[test]
    fn handles_emoji_utf16_offsets() {
        let parsed = parse_html("\u{1F600} <b>ok</b>");
        let tl::enums::MessageEntity::Bold(b) = &parsed.entities[0] else { panic!() };
        assert_eq!(b.offset, 3);
        assert_eq!(b.length, 2);
    }

    #[test]
    fn handles_links_quotes_and_custom_emoji() {
        let parsed = parse_html("<tg-emoji emoji-id=\"123\">\u{26A1}</tg-emoji> <a href=\"https://e.com\">link</a><blockquote expandable>q</blockquote>");
        assert!(parsed.text.contains("\u{26A1} link"));
        assert!(parsed.entities.iter().any(|e| matches!(e, tl::enums::MessageEntity::CustomEmoji(x) if x.document_id == 123)));
        assert!(parsed.entities.iter().any(|e| matches!(e, tl::enums::MessageEntity::TextUrl(x) if x.url == "https://e.com")));
        assert!(parsed.entities.iter().any(|e| matches!(e, tl::enums::MessageEntity::Blockquote(x) if x.collapsed)));
    }

    #[test]
    fn parses_two_separate_blockquotes() {
        let parsed = parse_html(
            "<blockquote><b>Ping</b> <code>1</code></blockquote><br><blockquote><b>Uptime</b> <code>2</code></blockquote>",
        );
        assert_eq!(parsed.text, "Ping 1\n\nUptime 2\n");
        let quotes: Vec<(i32, i32)> = parsed
            .entities
            .iter()
            .filter_map(|e| match e {
                tl::enums::MessageEntity::Blockquote(q) => Some((q.offset, q.length)),
                _ => None,
            })
            .collect();
        assert_eq!(quotes, vec![(0, 6), (8, 8)]);
        assert!(matches!(parsed.entities[0], tl::enums::MessageEntity::Blockquote(_)));
    }
}
