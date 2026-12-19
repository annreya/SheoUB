use async_trait::async_trait;
use sheo_core::{Permission, t, tf};
use sheo_ui::Page;

use crate::registry::{CommandContext, CommandDef, Module};

pub struct CalcModule;

#[async_trait]
impl Module for CalcModule {
    fn name(&self) -> &'static str {
        "calc"
    }

    fn description_key(&self) -> &'static str {
        "module.calc.desc"
    }

    fn commands(&self) -> Vec<CommandDef> {
        vec![
            CommandDef::new("calc", "cmd.calc.desc")
                .aliases(&["math"])
                .permission(Permission::Everyone)
                .usage("<выражение>"),
        ]
    }

    async fn on_command(&self, ctx: &CommandContext) -> anyhow::Result<()> {
        let lang = ctx.lang;
        let theme = ctx.account.theme();
        let expression = ctx.args.trim();
        if expression.is_empty() {
            let page = Page::new()
                .h2(format!("{} {}", theme.icons.info, t(lang, "calc.title")))
                .p(tf(lang, "calc.usage", &[("prefix", &ctx.account.prefix())]))
                .p(t(lang, "calc.help"));
            return ctx.reply_page(page).await;
        }
        match evaluate(expression) {
            Ok(value) => {
                let formatted = format_number(value);
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.ok, t(lang, "calc.title")))
                    .code(None, format!("{expression} = {formatted}"));
                ctx.reply_page(page).await
            }
            Err(reason) => {
                let page = Page::new()
                    .h2(format!("{} {}", theme.icons.err, t(lang, "calc.title")))
                    .p(tf(lang, "calc.error", &[("reason", &reason)]));
                ctx.reply_page(page).await
            }
        }
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let formatted = format!("{value:.10}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_string()
    }
}

/// Recursive descent parser for arithmetic expressions.
pub fn evaluate(input: &str) -> Result<f64, String> {
    let chars: Vec<char> = input.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return Err("empty expression".to_string());
    }
    let mut parser = Parser { chars, pos: 0 };
    let value = parser.parse_expr()?;
    if parser.pos < parser.chars.len() {
        return Err(format!(
            "unexpected character `{}`",
            parser.chars[parser.pos]
        ));
    }
    if !value.is_finite() {
        return Err("result is not finite".to_string());
    }
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek();
        if ch.is_some() {
            self.pos += 1;
        }
        ch
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut left = self.parse_term()?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.bump();
                    left += self.parse_term()?;
                }
                Some('-') => {
                    self.bump();
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut left = self.parse_power()?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.bump();
                    left *= self.parse_power()?;
                }
                Some('/') => {
                    self.bump();
                    let right = self.parse_power()?;
                    if right == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    left /= right;
                }
                Some('%') => {
                    self.bump();
                    let right = self.parse_power()?;
                    if right == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    left %= right;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_unary()?;
        if self.peek() == Some('^') {
            self.bump();
            let exponent = self.parse_power()?;
            Ok(base.powf(exponent))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some('-') => {
                self.bump();
                Ok(-self.parse_unary()?)
            }
            Some('+') => {
                self.bump();
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some('(') => {
                self.bump();
                let value = self.parse_expr()?;
                if self.bump() != Some(')') {
                    return Err("missing closing parenthesis".to_string());
                }
                Ok(value)
            }
            Some(ch) if ch.is_ascii_digit() || ch == '.' => {
                let start = self.pos;
                while let Some(current) = self.peek() {
                    if current.is_ascii_digit() || current == '.' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let token: String = self.chars[start..self.pos].iter().collect();
                token
                    .parse::<f64>()
                    .map_err(|_| format!("invalid number `{token}`"))
            }
            Some(ch) => Err(format!("unexpected character `{ch}`")),
            None => Err("unexpected end of expression".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic() {
        assert_eq!(evaluate("2+2*2").unwrap(), 6.0);
        assert_eq!(evaluate("(2+3)*4").unwrap(), 20.0);
        assert_eq!(evaluate("-3 + 10 / 2").unwrap(), 2.0);
        assert_eq!(evaluate("2^3^2").unwrap(), 512.0);
        assert_eq!(evaluate("7 % 4").unwrap(), 3.0);
    }

    #[test]
    fn rejects_bad_expressions() {
        assert!(evaluate("1/0").is_err());
        assert!(evaluate("2+").is_err());
        assert!(evaluate("abc").is_err());
        assert!(evaluate("(1+2").is_err());
    }
}
