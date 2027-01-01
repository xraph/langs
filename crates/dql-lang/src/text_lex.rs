//! Iterative lexer for DQL text with character-counted spans and comment warnings.

use crate::error::{ErrorKind, Place, Span, Warning, WarningKind};

/// Token payload produced by `Lexer`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TokKind<'a> {
    Word(&'a str),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Lit(String),
    Raw(&'a str),
    Param(&'a str),
    Op(&'static str),
    Err(ErrorKind, &'static str),
    Eof,
}

/// A token paired with its 1-based character span and 0-based byte offset.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Token<'a> {
    pub(crate) kind: TokKind<'a>,
    pub(crate) span: Span,
}

const TWO_CHAR_OPS: [&str; 5] = ["->", "==", "!=", ">=", "<="];

const ONE_CHAR_OPS: [(u8, &str); 27] = [
    (b'=', "="),
    (b'>', ">"),
    (b'<', "<"),
    (b'!', "!"),
    (b'(', "("),
    (b')', ")"),
    (b',', ","),
    (b'|', "|"),
    (b'-', "-"),
    (b'@', "@"),
    (b'[', "["),
    (b']', "]"),
    (b':', ":"),
    (b'*', "*"),
    (b'.', "."),
    (b'+', "+"),
    (b';', ";"),
    (b'%', "%"),
    (b'/', "/"),
    (b'&', "&"),
    (b'^', "^"),
    (b'~', "~"),
    (b'?', "?"),
    (b'\\', "\\"),
    (b'#', "#"),
    (b'{', "{"),
    (b'}', "}"),
];

/// Zero-copy-where-possible iterative lexer over UTF-8 DQL text.
pub(crate) struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    line: u32,
    col: u32,
    pub(crate) warnings: Vec<Warning>,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            line: 1,
            col: 1,
            warnings: Vec::new(),
        }
    }

    pub(crate) fn source(&self) -> &'a str {
        self.src
    }

    pub(crate) fn reset_to(&mut self, offset: usize, line: u32, col: u32) {
        self.pos = offset;
        self.line = line;
        self.col = col;
    }

    pub(crate) fn advance_over(&mut self, end: usize) {
        let target = end.min(self.src.len());
        while self.pos < target {
            self.advance_char();
        }
    }

    fn cur_span(&self, length: u32) -> Span {
        Span {
            line: self.line,
            column: self.col,
            length,
            offset: self.pos,
        }
    }

    fn span_from(&self, start: Span) -> Span {
        let char_len =
            u32::try_from(self.src[start.offset..self.pos].chars().count()).unwrap_or(u32::MAX);
        Span {
            line: start.line,
            column: start.column,
            length: char_len,
            offset: start.offset,
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    /// Consumes one character (treating `\r\n` as a single newline) and updates line/col.
    fn advance_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        if ch == '\r' {
            if self.src.as_bytes().get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
            self.line += 1;
            self.col = 1;
        } else if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn skip_ws_and_comments(&mut self) {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if b == b'-' && bytes.get(self.pos + 1) == Some(&b'-') {
                let start = self.cur_span(0);
                while self.pos < bytes.len() && !matches!(bytes[self.pos], b'\n' | b'\r') {
                    self.advance_char();
                }
                let comment = &self.src[start.offset..self.pos];
                if comment.contains('|') {
                    self.warnings.push(Warning {
                        kind: WarningKind::CommentHidesSteps,
                        at: Some(Place::Text(self.span_from(start))),
                        step: None,
                        message: "comment contains '|' and hides the rest of the line".to_string(),
                    });
                }
                continue;
            }
            if let Some(ch) = self.peek_char()
                && ch.is_whitespace()
            {
                self.advance_char();
                continue;
            }
            break;
        }
    }

    pub(crate) fn next_token(&mut self) -> Token<'a> {
        self.skip_ws_and_comments();
        let Some(ch) = self.peek_char() else {
            return Token {
                kind: TokKind::Eof,
                span: self.cur_span(0),
            };
        };
        let bytes = self.src.as_bytes();
        if ch.is_alphabetic() || ch == '_' {
            return self.lex_word();
        }
        if ch.is_ascii_digit()
            || (ch == '-' && bytes.get(self.pos + 1).is_some_and(u8::is_ascii_digit))
        {
            return self.lex_number();
        }
        match ch {
            '"' => self.lex_dq_string(),
            '\'' => self.lex_sq_string(),
            '`' => self.lex_raw(),
            '$' => self.lex_param(),
            _ => self.lex_op(ch),
        }
    }

    fn lex_word(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        self.advance_char();
        while let Some(ch) = self.peek_char() {
            if ch.is_alphabetic() || ch.is_numeric() || matches!(ch, '_' | '.' | ':') {
                self.advance_char();
            } else {
                break;
            }
        }
        Token {
            kind: TokKind::Word(&self.src[start.offset..self.pos]),
            span: self.span_from(start),
        }
    }

    fn lex_number(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        let bytes = self.src.as_bytes();
        let mut dots = 0u32;
        self.pos += 1;
        self.col += 1;
        while let Some(&b) = bytes.get(self.pos) {
            if b.is_ascii_digit() {
                self.pos += 1;
                self.col += 1;
            } else if b == b'.' {
                dots += 1;
                self.pos += 1;
                self.col += 1;
            } else {
                break;
            }
        }
        let raw = &self.src[start.offset..self.pos];
        let span = self.span_from(start);
        let kind = if dots > 1 {
            TokKind::Err(ErrorKind::BadNumber, "invalid number literal")
        } else if dots == 1 {
            match raw.parse::<f64>() {
                Ok(num) if num.is_finite() => TokKind::Float(num),
                _ => TokKind::Err(
                    ErrorKind::BadNumber,
                    "floating-point number is out of range",
                ),
            }
        } else if raw == "-0" {
            TokKind::Int(0)
        } else if let Ok(num) = raw.parse::<i64>() {
            TokKind::Int(num)
        } else {
            TokKind::Err(
                ErrorKind::BadNumber,
                "integer is outside signed 64-bit range",
            )
        };
        Token { kind, span }
    }

    fn lex_dq_string(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        self.advance_char();
        let content_start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch == '"' {
                let content = &self.src[content_start..self.pos];
                self.advance_char();
                let span = self.span_from(start);
                if content.ends_with("\\\"") {
                    return Token {
                        kind: TokKind::Err(
                            ErrorKind::BadEscape,
                            "quoted text ends in an escaped quote",
                        ),
                        span,
                    };
                }
                return Token {
                    kind: TokKind::Str(content),
                    span,
                };
            }
            if ch == '\\' {
                self.advance_char();
                self.advance_char();
            } else {
                self.advance_char();
            }
        }
        Token {
            kind: TokKind::Err(ErrorKind::OpenText, "unclosed quoted text"),
            span: self.span_from(start),
        }
    }

    fn lex_sq_string(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        self.advance_char();
        let mut buf = String::new();
        while self.pos < self.src.len() {
            let Some(ch) = self.peek_char() else {
                break;
            };
            if ch == '\'' {
                self.advance_char();
                return Token {
                    kind: TokKind::Lit(buf),
                    span: self.span_from(start),
                };
            }
            if ch == '\\' {
                let esc_start = self.cur_span(0);
                self.advance_char();
                match self.lex_sq_escape(&mut buf) {
                    Ok(()) => {}
                    Err(msg) => {
                        let span = self.span_from(esc_start);
                        self.skip_rest_of_sq();
                        return Token {
                            kind: TokKind::Err(ErrorKind::BadEscape, msg),
                            span,
                        };
                    }
                }
            } else if ch == '\r' && self.src.as_bytes().get(self.pos + 1) == Some(&b'\n') {
                buf.push_str("\r\n");
                self.advance_char();
            } else {
                buf.push(ch);
                self.advance_char();
            }
        }
        Token {
            kind: TokKind::Err(ErrorKind::OpenText, "unclosed single-quoted text"),
            span: self.span_from(start),
        }
    }

    fn lex_sq_escape(&mut self, buf: &mut String) -> Result<(), &'static str> {
        let Some(esc) = self.advance_char() else {
            return Err("invalid escape sequence");
        };
        match esc {
            '\'' => buf.push('\''),
            '\\' => buf.push('\\'),
            'n' => buf.push('\n'),
            'r' => buf.push('\r'),
            't' => buf.push('\t'),
            'u' => {
                if self.peek_char() != Some('{') {
                    return Err("invalid unicode escape sequence");
                }
                self.advance_char();
                let hex_start = self.pos;
                let mut count = 0usize;
                while let Some(c) = self.peek_char() {
                    if c.is_ascii_hexdigit() && count < 6 {
                        self.advance_char();
                        count += 1;
                    } else {
                        break;
                    }
                }
                if count == 0 || self.peek_char() != Some('}') {
                    return Err("invalid unicode escape sequence");
                }
                let hex = &self.src[hex_start..self.pos];
                self.advance_char();
                let code = u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or("invalid unicode scalar value in escape")?;
                buf.push(code);
            }
            _ => return Err("invalid escape sequence"),
        }
        Ok(())
    }

    fn skip_rest_of_sq(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch == '\'' {
                self.advance_char();
                return;
            }
            if ch == '\\' {
                self.advance_char();
                self.advance_char();
            } else {
                self.advance_char();
            }
        }
    }

    fn lex_raw(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        let bytes = self.src.as_bytes();
        let mut fence = 0usize;
        while bytes.get(self.pos) == Some(&b'`') {
            self.pos += 1;
            self.col += 1;
            fence += 1;
        }
        let content_start = self.pos;
        if fence == 1 {
            let Some(rel) = self.src[content_start..].find('`') else {
                self.advance_over(self.src.len());
                return Token {
                    kind: TokKind::Err(ErrorKind::OpenText, "unclosed backtick expression"),
                    span: self.span_from(start),
                };
            };
            let close_start = content_start + rel;
            self.advance_over(close_start + 1);
            return Token {
                kind: TokKind::Raw(&self.src[content_start..close_start]),
                span: self.span_from(start),
            };
        }
        let mut scan = content_start;
        while scan < bytes.len() {
            if bytes[scan] == b'`' {
                let run_start = scan;
                while scan < bytes.len() && bytes[scan] == b'`' {
                    scan += 1;
                }
                if scan - run_start == fence {
                    let well_spaced = bytes.get(content_start) == Some(&b' ')
                        && run_start > content_start + 1
                        && bytes.get(run_start - 1) == Some(&b' ');
                    self.advance_over(scan);
                    let span = self.span_from(start);
                    if !well_spaced {
                        return Token {
                            kind: TokKind::Err(
                                ErrorKind::OpenText,
                                "multi-backtick expression requires single padding spaces",
                            ),
                            span,
                        };
                    }
                    return Token {
                        kind: TokKind::Raw(&self.src[content_start + 1..run_start - 1]),
                        span,
                    };
                }
            } else {
                scan += 1;
            }
        }
        self.advance_over(self.src.len());
        Token {
            kind: TokKind::Err(ErrorKind::OpenText, "unclosed backtick expression fence"),
            span: self.span_from(start),
        }
    }

    fn lex_param(&mut self) -> Token<'a> {
        let start = self.cur_span(0);
        let bytes = self.src.as_bytes();
        self.pos += 1;
        self.col += 1;
        let Some(&first) = bytes.get(self.pos) else {
            return Token {
                kind: TokKind::Err(ErrorKind::Unexpected, "expected parameter name after '$'"),
                span: self.span_from(start),
            };
        };
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return Token {
                kind: TokKind::Err(ErrorKind::Unexpected, "invalid parameter name after '$'"),
                span: self.span_from(start),
            };
        }
        while let Some(&b) = bytes.get(self.pos) {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
                self.col += 1;
            } else {
                break;
            }
        }
        Token {
            kind: TokKind::Param(&self.src[start.offset + 1..self.pos]),
            span: self.span_from(start),
        }
    }

    fn lex_op(&mut self, ch: char) -> Token<'a> {
        let start = self.cur_span(0);
        let rest = &self.src[self.pos..];
        for op in TWO_CHAR_OPS {
            if rest.starts_with(op) {
                self.pos += 2;
                self.col += 2;
                return Token {
                    kind: TokKind::Op(op),
                    span: Span {
                        line: start.line,
                        column: start.column,
                        length: 2,
                        offset: start.offset,
                    },
                };
            }
        }
        if let Some(&b) = rest.as_bytes().first()
            && let Some(&(_, op)) = ONE_CHAR_OPS.iter().find(|&&(k, _)| k == b)
        {
            self.pos += 1;
            self.col += 1;
            return Token {
                kind: TokKind::Op(op),
                span: Span {
                    line: start.line,
                    column: start.column,
                    length: 1,
                    offset: start.offset,
                },
            };
        }
        self.advance_char();
        let _ = ch;
        Token {
            kind: TokKind::Err(ErrorKind::Unexpected, "unexpected character"),
            span: self.span_from(start),
        }
    }

    /// Skips past a malformed JSON object or array without stopping on `|` inside JSON strings.
    pub(crate) fn skip_json_like(&mut self, start_offset: usize, start_line: u32, start_col: u32) {
        self.reset_to(start_offset, start_line, start_col);
        let mut depth = 0usize;
        let mut in_str = false;
        while let Some(ch) = self.peek_char() {
            if in_str {
                if ch == '\\' {
                    self.advance_char();
                    self.advance_char();
                    continue;
                }
                if ch == '"' {
                    in_str = false;
                }
                self.advance_char();
                continue;
            }
            match ch {
                '"' => {
                    in_str = true;
                    self.advance_char();
                }
                '{' | '[' => {
                    depth += 1;
                    self.advance_char();
                }
                '}' | ']' => {
                    self.advance_char();
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                _ => {
                    self.advance_char();
                }
            }
        }
    }
}
