//! Rich message page builder for SheoUB.
//!
//! Every interface surface is a [`Page`] rendered into Telegram Rich HTML
//! (see Bot API "Rich HTML style") and sent as an `InputRichMessageHTML`.
//! A plain-text fallback is rendered for clients that cannot display rich messages.

use sheo_core::util::escape_html;

/// Escapes plain text for HTML content.
pub fn esc(input: &str) -> String {
    escape_html(input)
}

/// A single interactive button placed inside the page body.
#[derive(Clone, Debug)]
pub enum Button {
    Url { text: String, url: String },
    Callback { text: String, data: String },
    Copy { text: String, value: String },
}

impl Button {
    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Button::Url {
            text: text.into(),
            url: url.into(),
        }
    }

    pub fn callback(text: impl Into<String>, data: impl Into<String>) -> Self {
        Button::Callback {
            text: text.into(),
            data: data.into(),
        }
    }

    pub fn copy(text: impl Into<String>, value: impl Into<String>) -> Self {
        Button::Copy {
            text: text.into(),
            value: value.into(),
        }
    }

    fn render_html(&self) -> String {
        match self {
            Button::Url { text, url } => format!(
                r#"<tg-button type="url" url="{}">{}</tg-button>"#,
                sheo_core::util::escape_attr(url),
                esc(text)
            ),
            Button::Callback { text, data } => {
                use base64::Engine;
                let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data.as_bytes());
                format!(
                    r#"<tg-button type="callback_data" data="{}">{}</tg-button>"#,
                    sheo_core::util::escape_attr(&encoded),
                    esc(text)
                )
            }
            Button::Copy { text, value } => format!(
                r#"<tg-button type="copy_text" text="{}">{}</tg-button>"#,
                sheo_core::util::escape_attr(value),
                esc(text)
            ),
        }
    }
}

/// Building block of a rich page.
#[derive(Clone, Debug)]
pub enum Block {
    Heading { level: u8, text: String },
    Paragraph(String),
    /// Trusted HTML produced by SheoUB itself (already escaped where needed).
    Html(String),
    Divider,
    Code { language: Option<String>, text: String },
    Quote { text: String, credit: Option<String> },
    Details { summary: String, open: bool, blocks: Vec<Block> },
    List { ordered: bool, items: Vec<String> },
    Checklist { items: Vec<(bool, String)> },
    Table { caption: Option<String>, headers: Vec<String>, rows: Vec<Vec<String>>, striped: bool, bordered: bool, compact: bool },
    Footer(String),
    Kicker(String),
    Buttons(Vec<Vec<Button>>),
}

/// A rich message page.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub blocks: Vec<Block>,
}

impl Page {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn block(mut self, block: Block) -> Self {
        self.blocks.push(block);
        self
    }

    pub fn h1(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Heading { level: 1, text: text.into() });
        self
    }

    pub fn h2(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Heading { level: 2, text: text.into() });
        self
    }

    pub fn h3(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Heading { level: 3, text: text.into() });
        self
    }

    pub fn h4(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Heading { level: 4, text: text.into() });
        self
    }

    pub fn p(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Paragraph(text.into()));
        self
    }

    /// Appends pre-built HTML (the caller is responsible for escaping user data).
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.blocks.push(Block::Html(html.into()));
        self
    }

    pub fn divider(mut self) -> Self {
        self.blocks.push(Block::Divider);
        self
    }

    pub fn code(mut self, language: Option<&str>, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Code {
            language: language.map(|s| s.to_string()),
            text: text.into(),
        });
        self
    }

    pub fn quote(mut self, text: impl Into<String>, credit: Option<String>) -> Self {
        self.blocks.push(Block::Quote { text: text.into(), credit });
        self
    }

    pub fn details(mut self, summary: impl Into<String>, open: bool, blocks: Vec<Block>) -> Self {
        self.blocks.push(Block::Details { summary: summary.into(), open, blocks });
        self
    }

    pub fn list(mut self, items: Vec<String>) -> Self {
        self.blocks.push(Block::List { ordered: false, items });
        self
    }

    pub fn olist(mut self, items: Vec<String>) -> Self {
        self.blocks.push(Block::List { ordered: true, items });
        self
    }

    pub fn checklist(mut self, items: Vec<(bool, String)>) -> Self {
        self.blocks.push(Block::Checklist { items });
        self
    }

    pub fn table(mut self, headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        self.blocks.push(Block::Table {
            caption: None,
            headers,
            rows,
            striped: true,
            bordered: true,
            compact: true,
        });
        self
    }

    pub fn footer(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Footer(text.into()));
        self
    }

    pub fn kicker(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(Block::Kicker(text.into()));
        self
    }

    pub fn buttons(mut self, rows: Vec<Vec<Button>>) -> Self {
        self.blocks.push(Block::Buttons(rows));
        self
    }

    /// Whether the page contains interactive buttons that require a rich inline article.
    pub fn has_buttons(&self) -> bool {
        self.blocks.iter().any(|block| matches!(block, Block::Buttons(_)))
    }

    /// Renders the page into Telegram Rich HTML.
    pub fn render_html(&self) -> String {
        self.blocks
            .iter()
            .map(render_block)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Renders a compact plain-text fallback.
    pub fn render_text(&self) -> String {
        self.blocks
            .iter()
            .map(render_block_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn render_block(block: &Block) -> String {
    match block {
        Block::Heading { level, text } => {
            let level = (*level).clamp(1, 6);
            format!("<h{level}>{}</h{level}>", esc(text))
        }
        Block::Paragraph(text) => format!("<p>{}</p>", esc(text).replace('\n', "<br>")),
        Block::Html(html) => html.clone(),
        Block::Divider => "<hr>".to_string(),
        Block::Code { language, text } => {
            let class = match language {
                Some(lang) if !lang.is_empty() => {
                    format!(r#" class="language-{}""#, sheo_core::util::escape_attr(lang))
                }
                _ => String::new(),
            };
            format!("<pre><code{class}>{}</code></pre>", esc(text))
        }
        Block::Quote { text, credit } => {
            let mut inner = esc(text).replace('\n', "<br>");
            if let Some(credit) = credit {
                inner.push_str(&format!("<cite>{}</cite>", esc(credit)));
            }
            format!("<blockquote>{inner}</blockquote>")
        }
        Block::Details { summary, open, blocks } => {
            let body = blocks
                .iter()
                .map(render_block)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "<details{}><summary>{}</summary>{body}</details>",
                if *open { " open" } else { "" },
                esc(summary)
            )
        }
        Block::List { ordered, items } => {
            let tag = if *ordered { "ol" } else { "ul" };
            let body = items
                .iter()
                .map(|item| format!("<li>{}</li>", esc(item)))
                .collect::<String>();
            format!("<{tag}>{body}</{tag}>")
        }
        Block::Checklist { items } => {
            let body = items
                .iter()
                .map(|(checked, text)| {
                    format!(
                        "<li><input type=\"checkbox\"{}>{}</li>",
                        if *checked { " checked" } else { "" },
                        esc(text)
                    )
                })
                .collect::<String>();
            format!("<ul>{body}</ul>")
        }
        Block::Table { caption, headers, rows, striped, bordered, compact } => {
            let mut flags = String::new();
            if *bordered {
                flags.push_str(" bordered");
            }
            if *striped {
                flags.push_str(" striped");
            }
            if *compact {
                flags.push_str(" compact");
            }
            let mut inner = String::new();
            if let Some(caption) = caption {
                inner.push_str(&format!("<caption>{}</caption>", esc(caption)));
            }
            if !headers.is_empty() {
                inner.push_str("<tr>");
                for cell in headers {
                    inner.push_str(&format!("<th>{}</th>", esc(cell)));
                }
                inner.push_str("</tr>");
            }
            for row in rows {
                inner.push_str("<tr>");
                for cell in row {
                    inner.push_str(&format!("<td>{}</td>", esc(cell)));
                }
                inner.push_str("</tr>");
            }
            format!("<table{flags}>{inner}</table>")
        }
        Block::Footer(text) => format!("<footer>{}</footer>", esc(text)),
        Block::Kicker(text) => esc(text),
        Block::Buttons(rows) => rows
            .iter()
            .map(|row| {
                let buttons = row.iter().map(Button::render_html).collect::<String>();
                format!("<tg-button-row>{buttons}</tg-button-row>")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn render_block_text(block: &Block) -> String {
    match block {
        Block::Heading { level, text } => {
            let hashes = "#".repeat((*level).clamp(1, 3) as usize);
            format!("{hashes} {text}")
        }
        Block::Paragraph(text) => text.clone(),
        Block::Html(html) => strip_tags(html),
        Block::Divider => "────────".to_string(),
        Block::Code { text, .. } => text.clone(),
        Block::Quote { text, credit } => match credit {
            Some(credit) => format!("> {text}\n— {credit}"),
            None => format!("> {text}"),
        },
        Block::Details { summary, blocks, .. } => {
            let body = blocks
                .iter()
                .map(render_block_text)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            format!("▸ {summary}\n{body}")
        }
        Block::List { ordered, items } => items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                if *ordered {
                    format!("{}. {item}", i + 1)
                } else {
                    format!("• {item}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Checklist { items } => items
            .iter()
            .map(|(checked, text)| format!("{} {text}", if *checked { "[x]" } else { "[ ]" }))
            .collect::<Vec<_>>()
            .join("\n"),
        Block::Table { caption, headers, rows, .. } => {
            let mut lines = Vec::new();
            if let Some(caption) = caption {
                lines.push(caption.clone());
            }
            if !headers.is_empty() {
                lines.push(headers.join(" | "));
            }
            for row in rows {
                lines.push(row.join(" | "));
            }
            lines.join("\n")
        }
        Block::Footer(text) => text.clone(),
        Block::Kicker(text) => text.clone(),
        Block::Buttons(rows) => rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|button| match button {
                        Button::Url { text, .. } => format!("[{text}]"),
                        Button::Callback { text, .. } => format!("[{text}]"),
                        Button::Copy { text, .. } => format!("[{text}]"),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Very small tag stripper used only for the plain text fallback.
fn strip_tags(html: &str) -> String {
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
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_user_text_in_paragraphs() {
        let page = Page::new().p("<script>alert('x')</script> & co");
        let html = page.render_html();
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&amp; co"));
    }

    #[test]
    fn renders_blocks_as_rich_html() {
        let page = Page::new()
            .h2("Title")
            .details(
                "More",
                false,
                vec![Block::List {
                    ordered: false,
                    items: vec!["one".into(), "two".into()],
                }],
            )
            .checklist(vec![(true, "done".into()), (false, "todo".into())])
            .table(vec!["A".into(), "B".into()], vec![vec!["1".into(), "2".into()]])
            .buttons(vec![vec![
                Button::url("site", "https://example.com/?a=1&b=2"),
                Button::callback("go", "help:main"),
                Button::copy("copy", "text"),
            ]]);
        let html = page.render_html();
        assert!(html.contains("<h2>Title</h2>"));
        assert!(html.contains("<details><summary>More</summary><ul><li>one</li><li>two</li></ul></details>"));
        assert!(html.contains("<input type=\"checkbox\" checked>done"));
        assert!(html.contains("<th>A</th><th>B</th>"));
        assert!(html.contains("https://example.com/?a=1&amp;b=2"));
        assert!(html.contains("type=\"copy_text\" text=\"text\""));
        assert!(html.contains("type=\"callback_data\""));
    }

    #[test]
    fn plain_fallback_is_human_readable() {
        let page = Page::new()
            .h3("Heading")
            .p("Body")
            .list(vec!["item".into()])
            .buttons(vec![vec![Button::url("link", "https://example.com")]]);
        let text = page.render_text();
        assert!(text.contains("### Heading"));
        assert!(text.contains("Body"));
        assert!(text.contains("• item"));
        assert!(text.contains("[link]"));
    }
}
