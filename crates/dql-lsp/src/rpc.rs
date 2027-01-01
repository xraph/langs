//! LSP `Content-Length` framing, pure-std JSON codec, and stdio transport loop.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::io::{self, BufRead, ErrorKind, Write};

use crate::{LanguageMode, Server, WorkspaceContext};

/// Default maximum LSP message payload size in bytes (4 MiB).
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Default maximum bytes allowed for a single LSP header line (8 KiB).
pub const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
/// Default maximum number of LSP headers before the blank line.
pub const MAX_HEADERS: usize = 32;

const MAX_CONTENT_LENGTH: usize = usize::MAX / 2;

/// Error category returned by framing and stdio helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RpcErrorKind {
    /// Underlying I/O error.
    Io,
    /// Malformed or oversized header block or `Content-Length` value.
    InvalidHeader,
    /// Body size exceeded the configured maximum payload size.
    PayloadTooLarge,
    /// Stream ended mid-header or mid-body.
    UnexpectedEof,
    /// Header or body bytes were not valid UTF-8.
    InvalidUtf8,
    /// JSON-RPC protocol violation.
    Protocol,
}

/// Framing or stdio transport error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    /// Machine-readable error category.
    pub kind: RpcErrorKind,
    /// Human-readable error message.
    pub message: String,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for RpcError {}

fn rpc_err(kind: RpcErrorKind, message: impl Into<String>) -> RpcError {
    RpcError {
        kind,
        message: message.into(),
    }
}

fn io_err(err: &io::Error) -> RpcError {
    rpc_err(RpcErrorKind::Io, err.to_string())
}

fn read_from_buf<T>(
    reader: &mut dyn BufRead,
    f: impl FnOnce(&[u8]) -> (usize, T),
) -> Result<T, RpcError> {
    loop {
        let buf = match reader.fill_buf() {
            Ok(b) => b,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(io_err(&err)),
        };
        let (consumed, out) = f(buf);
        reader.consume(consumed);
        return Ok(out);
    }
}

enum LineStep {
    Eof,
    More,
    Done,
    TooLong,
}

fn read_header_line(reader: &mut dyn BufRead) -> Result<Option<Vec<u8>>, RpcError> {
    let mut line = Vec::new();
    loop {
        let step = read_from_buf(reader, |buf| {
            if buf.is_empty() {
                return (0, LineStep::Eof);
            }
            let nl = buf.iter().position(|&b| b == b'\n');
            let slice = nl.map_or(buf, |pos| &buf[..pos]);
            let next_len = line.len().saturating_add(slice.len());
            let last_byte = slice.last().or_else(|| line.last()).copied();
            if next_len > MAX_HEADER_LINE_BYTES + 1
                || (next_len == MAX_HEADER_LINE_BYTES + 1 && last_byte != Some(b'\r'))
            {
                return (0, LineStep::TooLong);
            }
            line.extend_from_slice(slice);
            if nl.is_some() {
                (slice.len() + 1, LineStep::Done)
            } else {
                (slice.len(), LineStep::More)
            }
        })?;
        match step {
            LineStep::Eof => {
                return if line.is_empty() {
                    Ok(None)
                } else {
                    Err(rpc_err(
                        RpcErrorKind::UnexpectedEof,
                        "unexpected EOF in header",
                    ))
                };
            }
            LineStep::More => {}
            LineStep::TooLong => {
                return Err(rpc_err(
                    RpcErrorKind::InvalidHeader,
                    "header line exceeds maximum length",
                ));
            }
            LineStep::Done => {
                if line.pop() != Some(b'\r') || line.contains(&b'\r') {
                    return Err(rpc_err(
                        RpcErrorKind::InvalidHeader,
                        "header line must end with CRLF",
                    ));
                }
                return Ok(Some(line));
            }
        }
    }
}

fn parse_content_length(value: &str) -> Result<usize, RpcError> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(rpc_err(
            RpcErrorKind::InvalidHeader,
            "invalid Content-Length value",
        ));
    }
    let len = value.parse::<usize>().map_err(|_| {
        rpc_err(
            RpcErrorKind::InvalidHeader,
            "Content-Length overflows usize",
        )
    })?;
    if len == 0 || len > MAX_CONTENT_LENGTH {
        return Err(rpc_err(
            RpcErrorKind::InvalidHeader,
            "Content-Length out of range",
        ));
    }
    Ok(len)
}

/// Reads one `Content-Length`-framed LSP message (`Ok(None)` on clean EOF).
///
/// `max_bytes == 0` defaults to [`DEFAULT_MAX_MESSAGE_BYTES`] (4 MiB).
pub fn read_frame<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, RpcError> {
    read_frame_dyn(reader, max_bytes)
}

fn is_http_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn is_header_value_byte(b: u8) -> bool {
    b == b'\t' || (0x20..=0x7E).contains(&b)
}

fn read_frame_dyn(reader: &mut dyn BufRead, max_bytes: usize) -> Result<Option<String>, RpcError> {
    let mut content_length: Option<usize> = None;
    let mut seen_content_type = false;
    let mut header_count = 0usize;

    loop {
        let Some(line) = read_header_line(reader)? else {
            return if header_count == 0 {
                Ok(None)
            } else {
                Err(rpc_err(
                    RpcErrorKind::UnexpectedEof,
                    "unexpected EOF before end of headers",
                ))
            };
        };
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADERS {
            return Err(rpc_err(RpcErrorKind::InvalidHeader, "too many headers"));
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| rpc_err(RpcErrorKind::InvalidUtf8, "header is not valid UTF-8"))?;
        let Some((name, raw_value)) = text.split_once(':') else {
            return Err(rpc_err(RpcErrorKind::InvalidHeader, "header missing colon"));
        };
        if name.is_empty() || !name.bytes().all(is_http_token_byte) {
            return Err(rpc_err(RpcErrorKind::InvalidHeader, "invalid header name"));
        }
        let value = raw_value.trim_matches([' ', '\t']);
        if !value.bytes().all(is_header_value_byte) {
            return Err(rpc_err(RpcErrorKind::InvalidHeader, "invalid header value"));
        }
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(rpc_err(
                    RpcErrorKind::InvalidHeader,
                    "duplicate Content-Length header",
                ));
            }
            content_length = Some(parse_content_length(value)?);
        } else if name.eq_ignore_ascii_case("content-type") {
            if seen_content_type {
                return Err(rpc_err(
                    RpcErrorKind::InvalidHeader,
                    "duplicate Content-Type header",
                ));
            }
            seen_content_type = true;
        }
    }

    let len = content_length
        .ok_or_else(|| rpc_err(RpcErrorKind::InvalidHeader, "missing Content-Length header"))?;
    let cap = if max_bytes == 0 {
        DEFAULT_MAX_MESSAGE_BYTES
    } else {
        max_bytes
    };
    if len > cap {
        return Err(rpc_err(
            RpcErrorKind::PayloadTooLarge,
            format!("payload size {len} exceeds limit {cap}"),
        ));
    }

    let mut body = Vec::with_capacity(len.min(64 * 1024));
    while body.len() < len {
        let got_bytes = read_from_buf(reader, |buf| {
            if buf.is_empty() {
                return (0, false);
            }
            let take = buf.len().min(len - body.len());
            body.extend_from_slice(&buf[..take]);
            (take, true)
        })?;
        if !got_bytes {
            return Err(rpc_err(
                RpcErrorKind::UnexpectedEof,
                "unexpected EOF in message body",
            ));
        }
    }

    String::from_utf8(body)
        .map(Some)
        .map_err(|_| rpc_err(RpcErrorKind::InvalidUtf8, "message body is not valid UTF-8"))
}

/// Writes one `Content-Length`-framed LSP message.
pub fn write_frame<W: Write>(writer: &mut W, payload: &str) -> Result<(), RpcError> {
    write_frame_dyn(writer, payload)
}

fn write_frame_dyn(writer: &mut dyn Write, payload: &str) -> Result<(), RpcError> {
    if payload.is_empty() {
        return Err(rpc_err(
            RpcErrorKind::Protocol,
            "cannot write empty LSP frame",
        ));
    }
    let frame = format!("Content-Length: {}\r\n\r\n{payload}", payload.len());
    writer.write_all(frame.as_bytes()).map_err(|e| io_err(&e))?;
    writer.flush().map_err(|e| io_err(&e))
}

/// Runs a blocking stdio LSP loop until `exit` or EOF, returning the LSP exit code.
pub fn run_stdio(mode: LanguageMode) -> Result<u8, RpcError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut server = Server::new(mode, WorkspaceContext::default());
    while let Some(payload) = read_frame_dyn(&mut reader, server.frame_limit())? {
        for out in server.handle_message(&payload) {
            write_frame_dyn(&mut writer, &out)?;
        }
        if let Some(code) = server.exit_code() {
            return Ok(code);
        }
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Pure-std iterative RFC 8259 JSON codec with iterative Drop.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Float,
    Str(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        entries.iter().find(|(k, _)| k == key).map(|(_, val)| val)
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

impl Drop for JsonValue {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_json_children(self, &mut stack);
        while let Some(mut val) = stack.pop() {
            drain_json_children(&mut val, &mut stack);
        }
    }
}

fn drain_json_children(val: &mut JsonValue, stack: &mut Vec<JsonValue>) {
    match val {
        JsonValue::Array(items) => stack.append(items),
        JsonValue::Object(entries) => {
            for (_, child) in entries.drain(..) {
                stack.push(child);
            }
        }
        _ => {}
    }
}

enum ParseFrame {
    Array(Vec<JsonValue>),
    Object {
        entries: Vec<(String, JsonValue)>,
        seen: HashSet<String>,
        key: String,
    },
}

struct JsonParser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), ()> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(())
        }
    }

    fn parse_lit(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, ()> {
        let end = self.pos.saturating_add(lit.len());
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(val)
        } else {
            Err(())
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        let end = self.pos.saturating_add(4);
        let slice = self.bytes.get(self.pos..end).ok_or(())?;
        let mut value = 0u16;
        for &b in slice {
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(()),
            };
            value = (value << 4) | u16::from(digit);
        }
        self.pos = end;
        Ok(value)
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(ch) = self.input[self.pos..].chars().next() {
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let esc = self.peek().ok_or(())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                let end = self.pos.saturating_add(2);
                                if self.bytes.get(self.pos..end) != Some(b"\\u") {
                                    return Err(());
                                }
                                self.pos = end;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(());
                                }
                                let scalar = 0x1_0000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                out.extend(char::from_u32(scalar));
                            } else {
                                out.push(char::from_u32(u32::from(code)).ok_or(())?);
                            }
                        }
                        _ => return Err(()),
                    }
                }
                '\0'..'\u{0020}' => return Err(()),
                _ => {
                    self.pos += ch.len_utf8();
                    out.push(ch);
                }
            }
        }
        Err(())
    }

    fn parse_number(&mut self) -> Result<JsonValue, ()> {
        let start = self.pos;
        let mut is_float = false;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(());
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(()),
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = &self.input[start..self.pos];
        if is_float {
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(|_| JsonValue::Float)
                .ok_or(())
        } else {
            Ok(text.parse::<i64>().map_or(JsonValue::Float, JsonValue::Int))
        }
    }

    fn parse_object_key(&mut self, seen: &mut HashSet<String>) -> Result<String, ()> {
        self.skip_ws();
        let key = self.parse_string()?;
        if !seen.insert(key.clone()) {
            return Err(());
        }
        self.skip_ws();
        self.expect_byte(b':')?;
        Ok(key)
    }
}

pub(crate) fn parse_json(input: &str) -> Result<JsonValue, ()> {
    let mut parser = JsonParser::new(input);
    let mut stack = Vec::new();
    loop {
        parser.skip_ws();
        let mut val = match parser.peek() {
            Some(b'[') => {
                parser.pos += 1;
                parser.skip_ws();
                if parser.peek() == Some(b']') {
                    parser.pos += 1;
                    JsonValue::Array(Vec::new())
                } else {
                    stack.push(ParseFrame::Array(Vec::new()));
                    continue;
                }
            }
            Some(b'{') => {
                parser.pos += 1;
                parser.skip_ws();
                if parser.peek() == Some(b'}') {
                    parser.pos += 1;
                    JsonValue::Object(Vec::new())
                } else {
                    let mut seen = HashSet::new();
                    let key = parser.parse_object_key(&mut seen)?;
                    stack.push(ParseFrame::Object {
                        entries: Vec::new(),
                        seen,
                        key,
                    });
                    continue;
                }
            }
            Some(b'"') => JsonValue::Str(parser.parse_string()?),
            Some(b't') => parser.parse_lit(b"true", JsonValue::Bool(true))?,
            Some(b'f') => parser.parse_lit(b"false", JsonValue::Bool(false))?,
            Some(b'n') => parser.parse_lit(b"null", JsonValue::Null)?,
            Some(b'-' | b'0'..=b'9') => parser.parse_number()?,
            _ => return Err(()),
        };

        loop {
            let Some(frame) = stack.pop() else {
                parser.skip_ws();
                return if parser.pos == parser.bytes.len() {
                    Ok(val)
                } else {
                    Err(())
                };
            };
            parser.skip_ws();
            match frame {
                ParseFrame::Array(mut items) => {
                    items.push(val);
                    match parser.peek() {
                        Some(b',') => {
                            parser.pos += 1;
                            stack.push(ParseFrame::Array(items));
                            break;
                        }
                        Some(b']') => {
                            parser.pos += 1;
                            val = JsonValue::Array(items);
                        }
                        _ => return Err(()),
                    }
                }
                ParseFrame::Object {
                    mut entries,
                    mut seen,
                    key,
                } => {
                    entries.push((key, val));
                    match parser.peek() {
                        Some(b',') => {
                            parser.pos += 1;
                            let next_key = parser.parse_object_key(&mut seen)?;
                            stack.push(ParseFrame::Object {
                                entries,
                                seen,
                                key: next_key,
                            });
                            break;
                        }
                        Some(b'}') => {
                            parser.pos += 1;
                            val = JsonValue::Object(entries);
                        }
                        _ => return Err(()),
                    }
                }
            }
        }
    }
}

pub(crate) struct JsonWriter(String);

impl JsonWriter {
    pub(crate) fn new() -> Self {
        Self(String::new())
    }

    pub(crate) fn push_raw(&mut self, raw: &str) {
        self.0.push_str(raw);
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        push_json_string(&mut self.0, s);
    }

    pub(crate) fn push_i64(&mut self, n: i64) {
        self.0.push_str(&n.to_string());
    }

    pub(crate) fn push_id(&mut self, id: &JsonValue) {
        match id {
            JsonValue::Int(n) => self.push_i64(*n),
            JsonValue::Str(s) => self.push_str(s),
            _ => self.push_raw("null"),
        }
    }

    pub(crate) fn push_str_array(&mut self, items: &[&str]) {
        self.0.push('[');
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                self.0.push(',');
            }
            self.push_str(item);
        }
        self.0.push(']');
    }

    pub(crate) fn finish(self) -> String {
        self.0
    }
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
