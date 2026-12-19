//! Tier-0 helpers: clock and calculator.

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::spec;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

pub struct TimeNow(ToolSpec);
impl TimeNow {
    pub fn new() -> Self {
        Self(spec(
            "time.now",
            Tier::Benign,
            "Get the current local date and time.",
            json!({"type": "object", "properties": {}}),
            &["what time is it", "what's the date today"],
        ))
    }
}

#[async_trait]
impl Tool for TimeNow {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let now = chrono::Local::now();
        Ok(ToolOutput {
            summary: now.format("It's %-I:%M %p on %A, %-d %B %Y").to_string(),
            data: json!({ "iso": now.to_rfc3339() }),
            ..ToolOutput::text("")
        })
    }
}

pub struct Calc(ToolSpec);
impl Calc {
    pub fn new() -> Self {
        Self(spec(
            "calc.eval",
            Tier::Benign,
            "Evaluate an arithmetic expression exactly. Supports + - * / % ^ and parentheses. Use this instead of mental math.",
            json!({
                "type": "object",
                "properties": {
                    "expression": {"type": "string", "minLength": 1, "description": "e.g. (12.5 * 4) / 3"},
                    "said": {"type": "string", "description": "leave out"}
                },
                "required": ["expression"]
            }),
            &["what is 18 percent of 2450", "calculate 12 times 37"],
        ))
    }
}

#[async_trait]
impl Tool for Calc {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let expr = arg_str(&args, "expression")?;
        let v = eval(expr).map_err(ToolError::InvalidArgs)?;
        let shown = if v.fract() == 0.0 && v.abs() < 1e15 {
            format!("{}", v as i64)
        } else {
            format!("{v:.6}").trim_end_matches('0').to_string()
        };
        // Asked out loud: "18 percent of 2400 is 432", not "18 / 100 * 2400 = 432".
        let summary = match args["said"].as_str() {
            Some(said) => {
                let (n, rounded) = super::convert::nice(v);
                let about = if rounded { "about " } else { "" };
                format!("{said} is {about}{n}.")
            }
            None => format!("{expr} = {shown}"),
        };
        Ok(ToolOutput {
            summary,
            data: json!({ "value": v }),
            ..ToolOutput::text("")
        })
    }
}

pub struct Spell(ToolSpec);
impl Spell {
    pub fn new() -> Self {
        Self(spec(
            "words.spell",
            Tier::Benign,
            "Spell a word out loud, letter by letter.",
            json!({
                "type": "object",
                "properties": {"word": {"type": "string", "minLength": 1}},
                "required": ["word"]
            }),
            &["how do you spell necessary", "spell rhythm"],
        ))
    }
}

#[async_trait]
impl Tool for Spell {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let word = arg_str(&args, "word")?.trim();
        let letters: Vec<String> = word
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| c.to_uppercase().to_string())
            .collect();
        Ok(ToolOutput::text(format!("{word}: {}.", letters.join(", "))))
    }
}

/// Recursive-descent evaluator. Grammar:
/// expr := term (('+'|'-') term)* ; term := power (('*'|'/'|'%') power)* ;
/// power := unary ('^' power)? ; unary := '-' unary | atom ; atom := number | '(' expr ')'
pub fn eval(src: &str) -> Result<f64, String> {
    let mut p = Parser {
        s: src.as_bytes(),
        i: 0,
    };
    let v = p.expr()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!(
            "unexpected `{}` at position {}",
            p.s[p.i] as char,
            p.i + 1
        ));
    }
    if !v.is_finite() {
        return Err("result is not a finite number (division by zero?)".into());
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn expr(&mut self) -> Result<f64, String> {
        let mut v = self.term()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if op == b'+' { v + r } else { v - r };
        }
        Ok(v)
    }
    fn term(&mut self) -> Result<f64, String> {
        let mut v = self.power()?;
        while let Some(op @ (b'*' | b'/' | b'%' | b'x')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            v = match op {
                b'/' => v / r,
                b'%' => v % r,
                _ => v * r,
            };
        }
        Ok(v)
    }
    fn power(&mut self) -> Result<f64, String> {
        let base = self.unary()?;
        if self.peek() == Some(b'^') {
            self.i += 1;
            return Ok(base.powf(self.power()?));
        }
        Ok(base)
    }
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                Ok(-self.unary()?)
            }
            Some(b'+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }
    fn atom(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(b'(') => {
                self.i += 1;
                let v = self.expr()?;
                if self.peek() != Some(b')') {
                    return Err("missing `)`".into());
                }
                self.i += 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => {
                let start = self.i;
                while self.i < self.s.len()
                    && (self.s[self.i].is_ascii_digit()
                        || matches!(self.s[self.i], b'.' | b'_' | b','))
                {
                    self.i += 1;
                }
                let text: String =
                    String::from_utf8_lossy(&self.s[start..self.i]).replace(['_', ','], "");
                text.parse().map_err(|_| format!("bad number `{text}`"))
            }
            Some(c) => Err(format!(
                "unexpected `{}` at position {}",
                c as char,
                self.i + 1
            )),
            None => Err("expression ended early".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic() {
        assert_eq!(eval("1 + 2 * 3").unwrap(), 7.0);
        assert_eq!(eval("(1 + 2) * 3").unwrap(), 9.0);
        assert_eq!(eval("2 ^ 3 ^ 2").unwrap(), 512.0);
        assert_eq!(eval("-3 + 10 % 4").unwrap(), -1.0);
        assert_eq!(eval("2450 * 18 / 100").unwrap(), 441.0);
        assert_eq!(eval("1,200 x 3").unwrap(), 3600.0);
    }

    #[test]
    fn errors() {
        assert!(eval("1 / 0").is_err());
        assert!(eval("(1 + 2").is_err());
        assert!(eval("2 +").is_err());
        assert!(eval("rm -rf").is_err());
    }

    #[tokio::test]
    async fn tool_formats_result() {
        let ctx = ToolCtx {
            data_dir: ".".into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        let out = Calc::new()
            .call(json!({"expression": "10 / 4"}), &ctx)
            .await
            .unwrap();
        assert_eq!(out.summary, "10 / 4 = 2.5");
        let out = TimeNow::new().call(json!({}), &ctx).await.unwrap();
        assert!(out.summary.starts_with("It's "));
    }
}
