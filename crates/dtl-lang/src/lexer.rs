//! Lexical scanner and indentation tracker for DTL source text.

use crate::{ParseError, ParseErrorKind, Pos, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kw {
    Fn,
    Let,
    Return,
    If,
    Then,
    Else,
    When,
    Match,
    Try,
    Catch,
    And,
    Or,
    Not,
    True,
    False,
    Null,
    Query,
    For,
    In,
    Raise,
    Use,
    Record,
    Type,
}

impl Kw {
    fn from_word(s: &str) -> Option<Self> {
        Some(match s {
            "fn" => Self::Fn,
            "let" => Self::Let,
            "return" => Self::Return,
            "if" => Self::If,
            "then" => Self::Then,
            "else" => Self::Else,
            "when" => Self::When,
            "match" => Self::Match,
            "try" => Self::Try,
            "catch" => Self::Catch,
            "and" => Self::And,
            "or" => Self::Or,
            "not" => Self::Not,
            "true" => Self::True,
            "false" => Self::False,
            "null" => Self::Null,
            "query" => Self::Query,
            "for" => Self::For,
            "in" => Self::In,
            "raise" => Self::Raise,
            "use" => Self::Use,
            "record" => Self::Record,
            "type" => Self::Type,
            _ => return None,
        })
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Fn => "fn",
            Self::Let => "let",
            Self::Return => "return",
            Self::If => "if",
            Self::Then => "then",
            Self::Else => "else",
            Self::When => "when",
            Self::Match => "match",
            Self::Try => "try",
            Self::Catch => "catch",
            Self::And => "and",
            Self::Or => "or",
            Self::Not => "not",
            Self::True => "true",
            Self::False => "false",
            Self::Null => "null",
            Self::Query => "query",
            Self::For => "for",
            Self::In => "in",
            Self::Raise => "raise",
            Self::Use => "use",
            Self::Record => "record",
            Self::Type => "type",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Eof,
    Err,
    Nl,
    Indent,
    Dedent,
    Int(i64),
    Float { value: f64, raw: String },
    StringStart,
    StringChars(String),
    InterpStart,
    InterpEnd,
    StringEnd,
    Name(String),
    Kw(Kw),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Concat,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    Pipe,
    Coalesce,
    OptDot,
    Dot,
    DotDot,
    Ellipsis,
    FatArrow,
    Arrow,
    Eq,
    Colon,
    ColonColon,
    Question,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Token {
    pub(crate) kind: Tok,
    pub(crate) span: Span,
}

pub(crate) fn syntax_err(pos: Pos, message: impl Into<String>) -> ParseError {
    ParseError {
        kind: ParseErrorKind::Syntax,
        pos,
        message: message.into(),
        correction: None,
        hint: None,
    }
}

pub(crate) struct Lexed {
    pub(crate) tokens: Vec<Token>,
    pub(crate) sentinel: Token,
    pub(crate) err: Option<ParseError>,
}

pub(crate) fn lex(src: &str) -> Lexed {
    let mut lexer = Lexer::new(src);
    let mut tokens = Vec::new();
    loop {
        match lexer.next_token() {
            Ok(tok) if tok.kind == Tok::Eof => {
                return Lexed {
                    tokens,
                    sentinel: tok,
                    err: None,
                };
            }
            Ok(tok) => tokens.push(tok),
            Err(err) => {
                let pos = err.pos;
                return Lexed {
                    tokens,
                    sentinel: Token {
                        kind: Tok::Err,
                        span: Span {
                            start: pos,
                            end: pos,
                        },
                    },
                    err: Some(err),
                };
            }
        }
    }
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: u32,
    col: u32,
    indent_stack: Vec<usize>,
    pending_dedents: usize,
    dedent_pos: Pos,
    at_line_start: bool,
    seen_token: bool,
    in_string: bool,
    interp_braces: Vec<usize>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
            indent_stack: vec![0],
            pending_dedents: 0,
            dedent_pos: Pos {
                line: 1,
                column: 1,
                offset: 0,
            },
            at_line_start: true,
            seen_token: false,
            in_string: false,
            interp_braces: Vec::new(),
        }
    }

    fn cur_pos(&self) -> Pos {
        Pos {
            line: self.line,
            column: self.col,
            offset: self.pos,
        }
    }

    fn peek_byte(&self, off: usize) -> Option<u8> {
        self.bytes.get(self.pos + off).copied()
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn bump_ascii(&mut self) {
        self.pos += 1;
        self.col += 1;
    }

    fn bump_newline(&mut self) {
        if self.bytes[self.pos] == b'\r' && self.peek_byte(1) == Some(b'\n') {
            self.pos += 2;
        } else {
            self.pos += 1;
        }
        self.line += 1;
        self.col = 1;
    }

    fn bump_char_len(&mut self, ch: char) {
        let len = ch.len_utf8();
        self.pos += len;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "a UTF-8 scalar is at most 4 bytes"
        )]
        {
            self.col += len as u32;
        }
    }

    fn skip_line_comment(&mut self) {
        while let Some(b) = self.peek_byte(0) {
            if b == b'\n' || b == b'\r' {
                break;
            }
            self.bump_ascii();
        }
    }

    fn skip_block_comment(&mut self) -> Result<(), ParseError> {
        self.pos += 2;
        self.col += 2;
        let mut depth = 1usize;
        while depth > 0 {
            match (self.peek_byte(0), self.peek_byte(1)) {
                (None, _) => return Err(syntax_err(self.cur_pos(), "unterminated block comment")),
                (Some(b'{'), Some(b'-')) => {
                    depth += 1;
                    self.pos += 2;
                    self.col += 2;
                }
                (Some(b'-'), Some(b'}')) => {
                    depth -= 1;
                    self.pos += 2;
                    self.col += 2;
                }
                (Some(b'\n' | b'\r'), _) => {
                    if !self.interp_braces.is_empty() {
                        return Err(syntax_err(
                            self.cur_pos(),
                            "newline inside string interpolation",
                        ));
                    }
                    self.bump_newline();
                }
                _ => self.bump_ascii(),
            }
        }
        Ok(())
    }

    fn pop_above(&mut self, target: usize, pos: Pos) -> Option<Token> {
        let mut count = 0usize;
        while self.indent_stack[self.indent_stack.len() - 1] > target {
            self.indent_stack.pop();
            count += 1;
        }
        if count == 0 {
            return None;
        }
        self.pending_dedents = count - 1;
        self.dedent_pos = pos;
        Some(Token {
            kind: Tok::Dedent,
            span: Span {
                start: pos,
                end: pos,
            },
        })
    }

    fn pop_dedents(&mut self, target: usize, pos: Pos) -> Result<Option<Token>, ParseError> {
        let tok = self.pop_above(target, pos);
        if self.indent_stack[self.indent_stack.len() - 1] != target {
            return Err(syntax_err(pos, "inconsistent indentation"));
        }
        Ok(tok)
    }

    fn consume_line_start(&mut self) -> Result<Option<Token>, ParseError> {
        let mut indent = 0usize;
        let mut locked = false;
        loop {
            while let Some(b) = self.peek_byte(0) {
                match b {
                    b' ' => {
                        if !locked {
                            indent += 1;
                        }
                        self.bump_ascii();
                    }
                    b'\t' => {
                        if !locked {
                            indent += 4;
                        }
                        self.bump_ascii();
                    }
                    _ => break,
                }
            }
            match (self.peek_byte(0), self.peek_byte(1)) {
                (None, _) => {
                    self.at_line_start = false;
                    return Ok(self.pop_above(0, self.cur_pos()));
                }
                (Some(b'\n' | b'\r'), _) => {
                    self.bump_newline();
                    indent = 0;
                    locked = false;
                }
                (Some(b'-'), Some(b'-')) => self.skip_line_comment(),
                (Some(b'{'), Some(b'-')) => {
                    self.skip_block_comment()?;
                    locked = true;
                }
                _ => return self.finish_indent(indent),
            }
        }
    }

    fn finish_indent(&mut self, indent: usize) -> Result<Option<Token>, ParseError> {
        self.at_line_start = false;
        let pos = self.cur_pos();
        let top = self.indent_stack[self.indent_stack.len() - 1];
        if !self.seen_token && indent > 0 {
            return Err(syntax_err(pos, "unexpected indentation"));
        }
        if indent > top {
            self.indent_stack.push(indent);
            return Ok(Some(Token {
                kind: Tok::Indent,
                span: Span {
                    start: pos,
                    end: pos,
                },
            }));
        }
        if indent < top {
            return self.pop_dedents(indent, pos);
        }
        Ok(None)
    }

    fn is_regex_brace(&self) -> bool {
        let mut i = self.pos + 1;
        let start = i;
        while matches!(self.bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
        if i == start {
            return false;
        }
        if self.bytes.get(i) == Some(&b'}') {
            return true;
        }
        if self.bytes.get(i) == Some(&b',') {
            i += 1;
            while matches!(self.bytes.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
            return self.bytes.get(i) == Some(&b'}');
        }
        false
    }

    fn lex_string_token(&mut self) -> Result<Token, ParseError> {
        let start = self.cur_pos();
        match self.peek_byte(0) {
            None => return Err(syntax_err(start, "unterminated string")),
            Some(b'\n' | b'\r') => return Err(syntax_err(start, "newline inside string")),
            Some(b'"') => {
                self.bump_ascii();
                self.in_string = false;
                return Ok(Token {
                    kind: Tok::StringEnd,
                    span: Span {
                        start,
                        end: self.cur_pos(),
                    },
                });
            }
            Some(b'{') if !self.is_regex_brace() => {
                self.bump_ascii();
                self.interp_braces.push(0);
                self.in_string = false;
                return Ok(Token {
                    kind: Tok::InterpStart,
                    span: Span {
                        start,
                        end: self.cur_pos(),
                    },
                });
            }
            _ => {}
        }
        let mut buf = String::new();
        let mut escaped = false;
        let rest = &self.src[self.pos..];
        for ch in rest.chars() {
            if escaped {
                escaped = false;
                if ch == '\n' || ch == '\r' {
                    break;
                }
                self.bump_char_len(ch);
                match ch {
                    'n' => buf.push('\n'),
                    't' => buf.push('\t'),
                    'r' => buf.push('\r'),
                    '\\' | '"' | '{' => buf.push(ch),
                    other => {
                        buf.push('\\');
                        buf.push(other);
                    }
                }
                continue;
            }
            match ch {
                '"' | '\n' | '\r' => break,
                '{' if !self.is_regex_brace() => break,
                '\\' => {
                    escaped = true;
                    self.bump_ascii();
                }
                _ => {
                    self.bump_char_len(ch);
                    buf.push(ch);
                }
            }
        }
        Ok(Token {
            kind: Tok::StringChars(buf),
            span: Span {
                start,
                end: self.cur_pos(),
            },
        })
    }

    fn lex_number(&mut self, start: Pos) -> Result<Token, ParseError> {
        while matches!(self.peek_byte(0), Some(b'0'..=b'9')) {
            self.bump_ascii();
        }
        let mut is_float = false;
        if self.peek_byte(0) == Some(b'.') && self.peek_byte(1) != Some(b'.') {
            self.bump_ascii();
            if !matches!(self.peek_byte(0), Some(b'0'..=b'9')) {
                return Err(syntax_err(self.cur_pos(), "expected digit after '.'"));
            }
            is_float = true;
            while matches!(self.peek_byte(0), Some(b'0'..=b'9')) {
                self.bump_ascii();
            }
        }
        if matches!(self.peek_byte(0), Some(b'e' | b'E')) {
            is_float = true;
            self.bump_ascii();
            if matches!(self.peek_byte(0), Some(b'+' | b'-')) {
                self.bump_ascii();
            }
            if !matches!(self.peek_byte(0), Some(b'0'..=b'9')) {
                return Err(syntax_err(self.cur_pos(), "expected digit in exponent"));
            }
            while matches!(self.peek_byte(0), Some(b'0'..=b'9')) {
                self.bump_ascii();
            }
        }
        let raw = &self.src[start.offset..self.pos];
        let kind = if is_float {
            let value = raw.parse::<f64>().unwrap_or(f64::INFINITY);
            if !value.is_finite() {
                return Err(syntax_err(self.cur_pos(), "float literal out of range"));
            }
            Tok::Float {
                value,
                raw: raw.to_owned(),
            }
        } else {
            let Ok(value) = raw.parse::<i64>() else {
                return Err(syntax_err(self.cur_pos(), "integer literal out of range"));
            };
            Tok::Int(value)
        };
        Ok(Token {
            kind,
            span: Span {
                start,
                end: self.cur_pos(),
            },
        })
    }

    fn lex_name(&mut self, start: Pos) -> Token {
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '_' {
                self.bump_char_len(ch);
            } else {
                break;
            }
        }
        let raw = &self.src[start.offset..self.pos];
        let kind = Kw::from_word(raw).map_or_else(|| Tok::Name(raw.to_owned()), Tok::Kw);
        Token {
            kind,
            span: Span {
                start,
                end: self.cur_pos(),
            },
        }
    }

    fn pair(&mut self, next: u8, yes: Tok, no: Tok) -> Tok {
        if self.peek_byte(0) == Some(next) {
            self.bump_ascii();
            yes
        } else {
            no
        }
    }

    fn lex_symbol(&mut self, start: Pos, b: u8) -> Result<Token, ParseError> {
        self.bump_ascii();
        let kind = match b {
            b'+' => self.pair(b'+', Tok::Concat, Tok::Plus),
            b'-' => self.pair(b'>', Tok::Arrow, Tok::Minus),
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'%' => Tok::Percent,
            b'=' if self.peek_byte(0) == Some(b'=') => {
                self.bump_ascii();
                Tok::EqEq
            }
            b'=' => self.pair(b'>', Tok::FatArrow, Tok::Eq),
            b'!' => self.pair(b'=', Tok::Ne, Tok::Bang),
            b'<' => self.pair(b'=', Tok::Le, Tok::Lt),
            b'>' => self.pair(b'=', Tok::Ge, Tok::Gt),
            b'&' if self.peek_byte(0) == Some(b'&') => {
                self.bump_ascii();
                Tok::AndAnd
            }
            b'|' => self.pair(b'|', Tok::OrOr, Tok::Pipe),
            b'?' if self.peek_byte(0) == Some(b'?') => {
                self.bump_ascii();
                Tok::Coalesce
            }
            b'?' => self.pair(b'.', Tok::OptDot, Tok::Question),
            b'.' if self.peek_byte(0) == Some(b'.') && self.peek_byte(1) == Some(b'.') => {
                self.pos += 2;
                self.col += 2;
                Tok::Ellipsis
            }
            b'.' => self.pair(b'.', Tok::DotDot, Tok::Dot),
            b':' => self.pair(b':', Tok::ColonColon, Tok::Colon),
            b',' => Tok::Comma,
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            b'[' => Tok::LBracket,
            b']' => Tok::RBracket,
            b'{' => {
                if let Some(depth) = self.interp_braces.last_mut() {
                    *depth += 1;
                }
                Tok::LBrace
            }
            b'}' => self.lex_rbrace(),
            b'"' => {
                self.in_string = true;
                Tok::StringStart
            }
            _ => {
                return Err(syntax_err(
                    self.cur_pos(),
                    format!("unexpected character {:?}", b as char),
                ));
            }
        };
        Ok(Token {
            kind,
            span: Span {
                start,
                end: self.cur_pos(),
            },
        })
    }

    fn lex_rbrace(&mut self) -> Tok {
        if let Some(depth) = self.interp_braces.last_mut() {
            if *depth == 0 {
                self.interp_braces.pop();
                self.in_string = true;
                return Tok::InterpEnd;
            }
            *depth -= 1;
        }
        Tok::RBrace
    }

    fn next_token(&mut self) -> Result<Token, ParseError> {
        if self.pending_dedents > 0 {
            self.pending_dedents -= 1;
            return Ok(Token {
                kind: Tok::Dedent,
                span: Span {
                    start: self.dedent_pos,
                    end: self.dedent_pos,
                },
            });
        }
        if self.in_string {
            return self.lex_string_token();
        }
        if self.at_line_start
            && let Some(tok) = self.consume_line_start()?
        {
            return Ok(tok);
        }
        loop {
            match (self.peek_byte(0), self.peek_byte(1)) {
                (Some(b' ' | b'\t'), _) => self.bump_ascii(),
                (Some(b'-'), Some(b'-')) => self.skip_line_comment(),
                (Some(b'{'), Some(b'-')) => self.skip_block_comment()?,
                (Some(b'\n' | b'\r'), _) => {
                    let start = self.cur_pos();
                    if !self.interp_braces.is_empty() {
                        return Err(syntax_err(start, "newline inside string interpolation"));
                    }
                    self.bump_newline();
                    self.at_line_start = true;
                    return Ok(Token {
                        kind: Tok::Nl,
                        span: Span {
                            start,
                            end: self.cur_pos(),
                        },
                    });
                }
                _ => break,
            }
        }
        let start = self.cur_pos();
        let Some(ch) = self.peek_char() else {
            if !self.interp_braces.is_empty() {
                return Err(syntax_err(start, "unterminated string interpolation"));
            }
            if let Some(tok) = self.pop_above(0, start) {
                return Ok(tok);
            }
            return Ok(Token {
                kind: Tok::Eof,
                span: Span { start, end: start },
            });
        };
        self.seen_token = true;
        if ch.is_ascii_digit() {
            return self.lex_number(start);
        }
        if ch.is_alphabetic() || ch == '_' {
            self.bump_char_len(ch);
            return Ok(self.lex_name(start));
        }
        if ch == '$' {
            if let Some(next) = self.src[self.pos + 1..].chars().next()
                && (next.is_alphabetic() || next == '_')
            {
                self.bump_ascii();
                return Ok(self.lex_name(start));
            }
            self.bump_ascii();
            return Err(syntax_err(self.cur_pos(), "unexpected character '$'"));
        }
        if ch.is_ascii() {
            return self.lex_symbol(start, ch as u8);
        }
        self.bump_char_len(ch);
        Err(syntax_err(
            self.cur_pos(),
            format!("unexpected character {ch:?}"),
        ))
    }
}
