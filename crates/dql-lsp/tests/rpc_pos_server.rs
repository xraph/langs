//! Integration tests for `dql-lsp` core framing, UTF-16 position mapping, schema context,
//! baseline diagnostics, and `Server` JSON-RPC 2.0 lifecycle.

use std::io::{self, BufRead, ErrorKind, Read, Write};
use std::process::{Command, Stdio};

use dql_lang::{DocLimits, PlanLimits, TextLimits, read_text};
use dql_lsp::{
    DEFAULT_MAX_MESSAGE_BYTES, Diagnostic, DiagnosticSeverity, DocFormat, LanguageMode, LineIndex,
    LspPosition, LspRange, MAX_HEADER_LINE_BYTES, MAX_HEADERS, RpcError, RpcErrorKind, Server,
    TableSpec, WorkspaceContext, detect_doc_format, read_frame, run_stdio, write_frame,
};
use dtl_lang::{ColumnSpec, DtlType, Hint, ParseLimits, Pos, Span, UseSite, parse_expr};

const STDIO_CHILD_ENV: &str = "DQL_LSP_TEST_RUN_STDIO_MODE";

const EXPECTED_TOKEN_TYPES: [&str; 12] = [
    "keyword",
    "function",
    "variable",
    "parameter",
    "property",
    "type",
    "operator",
    "string",
    "number",
    "comment",
    "namespace",
    "enumMember",
];

const EXPECTED_TOKEN_MODIFIERS: [&str; 4] =
    ["declaration", "readonly", "deprecated", "defaultLibrary"];

const EXPECTED_COMPLETION_TRIGGERS: [&str; 8] = [".", ":", "|", "$", "`", "(", ",", "\""];
const EXPECTED_SIGNATURE_TRIGGERS: [&str; 2] = ["(", ","];

// ---------------------------------------------------------------------------
// Minimal strict-enough test JSON parser (keeps tests independent of stubs).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum JVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<JVal>),
    Obj(Vec<(String, JVal)>),
}

impl JVal {
    fn get(&self, key: &str) -> Option<&JVal> {
        let JVal::Obj(entries) = self else {
            return None;
        };
        entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            JVal::Int(n) => Some(*n),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&[JVal]> {
        match self {
            JVal::Arr(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    fn str_list(&self) -> Option<Vec<&str>> {
        let items = self.as_arr()?;
        items.iter().map(JVal::as_str).collect()
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at {}", expected as char, self.pos))
        }
    }

    fn parse(mut self) -> Result<JVal, String> {
        self.skip_ws();
        let val = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(format!("trailing bytes at {}", self.pos));
        }
        Ok(val)
    }

    fn parse_value(&mut self) -> Result<JVal, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.parse_lit(b"null", JVal::Null),
            Some(b't') => self.parse_lit(b"true", JVal::Bool(true)),
            Some(b'f') => self.parse_lit(b"false", JVal::Bool(false)),
            Some(b'"') => self.parse_string().map(JVal::Str),
            Some(b'[') => self.parse_array(),
            Some(b'{') => self.parse_object(),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            other => Err(format!("unexpected byte {other:?} at {}", self.pos)),
        }
    }

    fn parse_lit(&mut self, lit: &[u8], val: JVal) -> Result<JVal, String> {
        let end = self.pos + lit.len();
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(val)
        } else {
            Err(format!("bad literal at {}", self.pos))
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let end = self.pos + 4;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "truncated unicode escape".to_string())?;
        let s = std::str::from_utf8(slice).map_err(|_| "bad utf8 in escape".to_string())?;
        self.pos = end;
        u16::from_str_radix(s, 16).map_err(|_| "invalid hex escape".to_string())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(b) = self.peek() {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self
                    .peek()
                    .ok_or_else(|| "unterminated escape".to_string())?;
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
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("missing low surrogate".to_string());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate".to_string());
                            }
                            let scalar = 0x1_0000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            let ch = char::from_u32(scalar)
                                .ok_or_else(|| "invalid surrogate scalar".to_string())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(u32::from(code))
                                .ok_or_else(|| "invalid unicode scalar".to_string())?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(format!("unknown escape '{}'", esc as char)),
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid utf8 in string".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "unterminated string".to_string())?;
                self.pos += ch.len_utf8();
                out.push(ch);
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_number(&mut self) -> Result<JVal, String> {
        let start = self.pos;
        let mut is_float = false;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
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
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "bad number utf8".to_string())?;
        if is_float {
            let n = s
                .parse::<f64>()
                .map_err(|e| format!("bad float '{s}': {e}"))?;
            Ok(JVal::Float(n))
        } else {
            let n = s
                .parse::<i64>()
                .map_err(|e| format!("bad int '{s}': {e}"))?;
            Ok(JVal::Int(n))
        }
    }

    fn parse_array(&mut self) -> Result<JVal, String> {
        self.expect_byte(b'[')?;
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JVal::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JVal::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JVal, String> {
        self.expect_byte(b'{')?;
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JVal::Obj(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JVal::Obj(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
            }
        }
    }
}

fn assert_empty<T: PartialEq + std::fmt::Debug>(items: &[T]) {
    assert_eq!(items, []);
}

fn assert_non_empty<T: PartialEq + std::fmt::Debug>(items: &[T]) {
    assert_ne!(items, []);
}

fn parse_json(raw: &str) -> JVal {
    JsonParser::new(raw)
        .parse()
        .unwrap_or_else(|e| panic!("invalid JSON emitted by server: {e}\npayload: {raw}"))
}

fn parse_single_json(msgs: &[String]) -> JVal {
    assert_eq!(
        msgs.len(),
        1,
        "expected exactly 1 outbound message, got {}: {msgs:?}",
        msgs.len()
    );
    parse_json(&msgs[0])
}

fn assert_rpc_error(msgs: &[String], expected_code: i64, expected_id: &JVal) {
    let val = parse_single_json(msgs);
    assert_eq!(val.get("jsonrpc").and_then(JVal::as_str), Some("2.0"));
    assert_eq!(val.get("id"), Some(expected_id));
    let err = val
        .get("error")
        .unwrap_or_else(|| panic!("expected error object, got {val:?}"));
    assert_eq!(err.get("code").and_then(JVal::as_i64), Some(expected_code));
    assert!(
        err.get("message")
            .and_then(JVal::as_str)
            .is_some_and(|m| !m.is_empty())
    );
    assert!(val.get("result").is_none());
}

fn frame_bytes(payload: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{payload}", payload.len()).into_bytes()
}

fn parse_raw_frames(bytes: &[u8]) -> Vec<String> {
    let needle = b"Content-Length:";
    let Some(start) = bytes.windows(needle.len()).position(|w| w == needle) else {
        return Vec::new();
    };
    let mut rest = &bytes[start..];
    let mut out = Vec::new();
    while !rest.is_empty() {
        let Some(hdr_end) = rest.windows(4).position(|w| w == b"\r\n\r\n") else {
            break;
        };
        let hdr = std::str::from_utf8(&rest[..hdr_end]).expect("utf8 header");
        let mut content_len = None;
        for line in hdr.split("\r\n") {
            if let Some((k, v)) = line.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                content_len = Some(v.trim().parse::<usize>().expect("valid content-length"));
            }
        }
        let len = content_len.expect("Content-Length header");
        let body_start = hdr_end + 4;
        let body_end = body_start + len;
        let body = std::str::from_utf8(&rest[body_start..body_end]).expect("utf8 body");
        out.push(body.to_string());
        rest = &rest[body_end..];
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn init_server(mode: LanguageMode) -> Server {
    let mut server = Server::new(mode, WorkspaceContext::default());
    let out =
        server.handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    assert_eq!(out.len(), 1, "initialize must emit one response");
    server
}

fn init_server_with_opts(mode: LanguageMode, opts_json: &str) -> (Server, JVal) {
    let mut server = Server::new(mode, WorkspaceContext::default());
    let msg = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"initializationOptions":{opts_json}}}}}"#
    );
    let out = server.handle_message(&msg);
    let resp = parse_single_json(&out);
    (server, resp)
}

fn did_open_msg(uri: &str, language_id: &str, version: i64, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":{},"languageId":{},"version":{version},"text":{}}}}}}}"#,
        json_escape(uri),
        json_escape(language_id),
        json_escape(text)
    )
}

fn did_change_msg(uri: &str, version: i64, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":{},"version":{version}}},"contentChanges":[{{"text":{}}}]}}}}"#,
        json_escape(uri),
        json_escape(text)
    )
}

fn did_close_msg(uri: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didClose","params":{{"textDocument":{{"uri":{}}}}}}}"#,
        json_escape(uri)
    )
}

fn pos(line: u32, character: u32) -> LspPosition {
    LspPosition { line, character }
}

fn range(start_line: u32, start_char: u32, end_line: u32, end_char: u32) -> LspRange {
    LspRange {
        start: pos(start_line, start_char),
        end: pos(end_line, end_char),
    }
}

// ---------------------------------------------------------------------------
// I/O test doubles for framing tests.
// ---------------------------------------------------------------------------

struct ChunkedReader {
    data: Vec<u8>,
    pos: usize,
    chunk_step: usize,
    interrupted_once: bool,
    buf: Vec<u8>,
}

impl ChunkedReader {
    fn new(data: &[u8]) -> Self {
        Self {
            data: data.to_vec(),
            pos: 0,
            chunk_step: 0,
            interrupted_once: false,
            buf: Vec::new(),
        }
    }
}

impl Read for ChunkedReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted_once {
            self.interrupted_once = true;
            return Err(io::Error::new(ErrorKind::Interrupted, "retry"));
        }
        let remaining = self.data.len().saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let want = if self.chunk_step % 2 == 0 { 1 } else { 2 };
        self.chunk_step += 1;
        let n = want.min(remaining).min(out.len());
        out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl BufRead for ChunkedReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if !self.buf.is_empty() {
            return Ok(&self.buf);
        }
        let mut tmp = [0u8; 4];
        let n = self.read(&mut tmp)?;
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(&self.buf)
    }

    fn consume(&mut self, amt: usize) {
        let take = amt.min(self.buf.len());
        self.buf.drain(..take);
    }
}

struct FailingReader;

impl Read for FailingReader {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "pipe broke"))
    }
}

impl BufRead for FailingReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "pipe broke"))
    }

    fn consume(&mut self, _amt: usize) {}
}

struct FailingWriter {
    fail_on_write: bool,
    fail_on_flush: bool,
    written: Vec<u8>,
}

impl Write for FailingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.fail_on_write {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "write failed"));
        }
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_on_flush {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "flush failed"));
        }
        Ok(())
    }
}

struct CountingReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Read for CountingReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(self.data.len().saturating_sub(self.pos));
        out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl BufRead for CountingReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&self.data[self.pos..])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.data.len());
    }
}

fn format_rpc_result(res: Result<u8, RpcError>) -> String {
    match res {
        Ok(code) => format!("OK:{code}"),
        Err(err) => format!("ERR:{:?}:{}", err.kind, err.message),
    }
}

fn run_stdio_subprocess(mode: &str, stdin_bytes: &[u8]) -> (String, Vec<u8>) {
    let exe = std::env::current_exe().expect("current_exe");
    let mut child = Command::new(exe)
        .args(["--exact", "run_stdio_child_entry", "--nocapture"])
        .env(STDIO_CHILD_ENV, mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child test binary");

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_bytes);
        let _ = stdin.flush();
    }

    let output = child.wait_with_output().expect("wait child");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let marker = stderr
        .lines()
        .find(|line| line.starts_with("CHILD_RESULT="))
        .unwrap_or_else(|| {
            panic!(
                "missing CHILD_RESULT marker; status={:?}, stderr={stderr}",
                output.status
            )
        })
        .trim_start_matches("CHILD_RESULT=")
        .to_string();
    (marker, output.stdout)
}

#[test]
fn run_stdio_child_entry() {
    let Ok(mode_str) = std::env::var(STDIO_CHILD_ENV) else {
        return;
    };
    let mode = match mode_str.as_str() {
        "dtl" => LanguageMode::Dtl,
        "dql-ready" => {
            let _ = writeln!(io::stderr(), "CHILD_READY");
            let _ = io::stderr().flush();
            LanguageMode::Dql
        }
        _ => LanguageMode::Dql,
    };
    let result = run_stdio(mode);
    let _ = writeln!(io::stderr(), "CHILD_RESULT={}", format_rpc_result(result));
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    std::process::exit(0);
}

// ---------------------------------------------------------------------------
// 1. Framing (rpc.rs)
// ---------------------------------------------------------------------------

#[test]
fn rpc_constants_match_contract() {
    assert_eq!(DEFAULT_MAX_MESSAGE_BYTES, 4 * 1024 * 1024);
    assert_eq!(MAX_HEADER_LINE_BYTES, 8 * 1024);
    assert_eq!(MAX_HEADERS, 32);
}

#[test]
fn read_frame_clean_eof_and_valid_headers() {
    let mut eof = io::Cursor::new(b"".as_slice());
    assert_eq!(read_frame(&mut eof, 0), Ok(None));

    let payload = r#"{"jsonrpc":"2.0","id":1}"#;
    let raw = format!(
        "content-length: \t {} \t \r\n\
         Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\
         X-Trace: ok\r\n\
         \r\n\
         {payload}",
        payload.len()
    );
    let mut cursor = io::Cursor::new(raw.into_bytes());
    assert_eq!(read_frame(&mut cursor, 0), Ok(Some(payload.to_string())));
}

#[test]
fn read_frame_rejects_malformed_header_syntax() {
    let cases = [
        b"Content-Length: 2\n\n{}".as_slice(),
        b"Content-Length: 2\r\nextra\rbad: 1\r\n\r\n{}".as_slice(),
        b"ContentLength 2\r\n\r\n{}".as_slice(),
        b": 2\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        b"Content Length: 2\r\n\r\n{}".as_slice(),
        b"Content\tLength: 2\r\n\r\n{}".as_slice(),
    ];
    for bytes in cases {
        let mut cursor = io::Cursor::new(bytes);
        let err = read_frame(&mut cursor, 0).expect_err("malformed header must fail");
        assert_eq!(err.kind, RpcErrorKind::InvalidHeader, "input: {bytes:?}");
    }
}

#[test]
fn read_frame_header_line_length_boundary() {
    let prefix = "X-Pad: ";
    let payload = "{}";
    let ok_line = format!(
        "{prefix}{}",
        "a".repeat(MAX_HEADER_LINE_BYTES - prefix.len())
    );
    assert_eq!(ok_line.len(), MAX_HEADER_LINE_BYTES);
    let ok_frame = format!(
        "{ok_line}\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let mut ok_cursor = io::Cursor::new(ok_frame.into_bytes());
    assert_eq!(read_frame(&mut ok_cursor, 0), Ok(Some(payload.to_string())));

    let over_line = format!(
        "{prefix}{}",
        "a".repeat(MAX_HEADER_LINE_BYTES - prefix.len() + 1)
    );
    assert_eq!(over_line.len(), MAX_HEADER_LINE_BYTES + 1);
    let over_crlf = format!(
        "{over_line}\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let mut over_cursor = io::Cursor::new(over_crlf.into_bytes());
    let err = read_frame(&mut over_cursor, 0).expect_err("8193-byte header line must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidHeader);

    let mut no_nl_cursor = io::Cursor::new(over_line.into_bytes());
    let err = read_frame(&mut no_nl_cursor, 0).expect_err("8193-byte line without LF must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidHeader);
}

#[test]
fn read_frame_header_count_boundary() {
    let payload = "{}";
    let mut ok_raw = format!("Content-Length: {}\r\n", payload.len());
    for i in 1..MAX_HEADERS {
        ok_raw.push_str(&format!("X-H{i}: v\r\n"));
    }
    ok_raw.push_str("\r\n");
    ok_raw.push_str(payload);
    let mut ok_cursor = io::Cursor::new(ok_raw.into_bytes());
    assert_eq!(read_frame(&mut ok_cursor, 0), Ok(Some(payload.to_string())));

    let mut over_raw = format!("Content-Length: {}\r\n", payload.len());
    for i in 1..=MAX_HEADERS {
        over_raw.push_str(&format!("X-H{i}: v\r\n"));
    }
    over_raw.push_str("\r\n");
    over_raw.push_str(payload);
    let mut over_cursor = io::Cursor::new(over_raw.into_bytes());
    let err = read_frame(&mut over_cursor, 0).expect_err("33 headers must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidHeader);
}

#[test]
fn read_frame_rejects_non_utf8_header() {
    let raw = b"X-Bad: \xff\xfe\r\nContent-Length: 2\r\n\r\n{}";
    let mut cursor = io::Cursor::new(raw.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("non-UTF-8 header must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidUtf8);
}

#[test]
fn read_frame_content_length_validation() {
    let over_usize = format!("{}0", usize::MAX);
    let over_isize = (isize::MAX as usize).saturating_add(1).to_string();
    let bad_headers = [
        "Content-Length: -1\r\n\r\n{}".to_string(),
        "Content-Length: +5\r\n\r\nhello".to_string(),
        "Content-Length: 0\r\n\r\n".to_string(),
        "Content-Length: 00\r\n\r\n".to_string(),
        "Content-Length: \r\n\r\n".to_string(),
        "Content-Length: 5 0\r\n\r\n".to_string(),
        "Content-Length: 0x10\r\n\r\n".to_string(),
        format!("Content-Length: {over_usize}\r\n\r\n"),
        format!("Content-Length: {over_isize}\r\n\r\n"),
        "X-Only: 1\r\n\r\n{}".to_string(),
        "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}".to_string(),
        "Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}".to_string(),
        "Content-Length: 2\r\nContent-Type: a\r\nContent-Type: b\r\n\r\n{}".to_string(),
    ];
    for raw in bad_headers {
        let mut cursor = io::Cursor::new(raw.as_bytes());
        let err = read_frame(&mut cursor, 0).expect_err("invalid Content-Length must fail");
        assert_eq!(err.kind, RpcErrorKind::InvalidHeader, "raw: {raw:?}");
    }
}

#[test]
fn read_frame_partial_chunks_and_interrupted() {
    let payload = r#"{"ok":true,"emoji":"😀"}"#;
    let raw = frame_bytes(payload);
    let mut reader = ChunkedReader::new(&raw);
    assert_eq!(read_frame(&mut reader, 0), Ok(Some(payload.to_string())));
    assert!(reader.interrupted_once);
}

#[test]
fn read_frame_max_bytes_and_default_cap() {
    let ok_payload = "abcd";
    let mut ok_cursor = io::Cursor::new(frame_bytes(ok_payload));
    assert_eq!(
        read_frame(&mut ok_cursor, 4),
        Ok(Some(ok_payload.to_string()))
    );

    let mut over_cursor = io::Cursor::new(frame_bytes("abcde"));
    let err = read_frame(&mut over_cursor, 4).expect_err("cap + 1 must fail");
    assert_eq!(err.kind, RpcErrorKind::PayloadTooLarge);

    let mut default_ok = io::Cursor::new(frame_bytes("ok"));
    assert_eq!(read_frame(&mut default_ok, 0), Ok(Some("ok".to_string())));

    let header_only = format!("Content-Length: {}\r\n\r\n", DEFAULT_MAX_MESSAGE_BYTES + 1);
    let mut reader = CountingReader {
        data: header_only.as_bytes(),
        pos: 0,
    };
    let err = read_frame(&mut reader, 0).expect_err("default cap + 1 must fail");
    assert_eq!(err.kind, RpcErrorKind::PayloadTooLarge);
    assert_eq!(
        reader.pos,
        header_only.len(),
        "must reject oversized Content-Length without attempting to read body"
    );
}

#[test]
fn read_frame_invalid_utf8_eof_and_io_error() {
    let bad_utf8 = b"Content-Length: 2\r\n\r\n\xff\xfe";
    let mut cursor = io::Cursor::new(bad_utf8.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("invalid UTF-8 body must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidUtf8);

    let mid_header = b"Content-Length: 5";
    let mut cursor = io::Cursor::new(mid_header.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("EOF mid-header must fail");
    assert_eq!(err.kind, RpcErrorKind::UnexpectedEof);

    let truncated_body = b"Content-Length: 5\r\n\r\nab";
    let mut cursor = io::Cursor::new(truncated_body.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("truncated body must fail");
    assert_eq!(err.kind, RpcErrorKind::UnexpectedEof);

    let mut failing = FailingReader;
    let err = read_frame(&mut failing, 0).expect_err("BrokenPipe must map to Io");
    assert_eq!(err.kind, RpcErrorKind::Io);
}

#[test]
fn rpc_error_display_and_error_trait() {
    let err = RpcError {
        kind: RpcErrorKind::InvalidHeader,
        message: "bad header".to_string(),
    };
    assert_eq!(err.to_string(), "bad header");
    let as_err: &dyn std::error::Error = &err;
    assert_eq!(as_err.to_string(), "bad header");
    assert!(as_err.source().is_none());
}

#[test]
fn write_frame_utf8_and_io_errors() {
    let payload = r#"{"text":"😀"}"#;
    let mut out = Vec::new();
    assert_eq!(write_frame(&mut out, payload), Ok(()));
    assert_eq!(payload.len(), 15);
    assert_eq!(
        out,
        format!("Content-Length: 15\r\n\r\n{payload}").as_bytes()
    );

    let mut fail_write = FailingWriter {
        fail_on_write: true,
        fail_on_flush: false,
        written: Vec::new(),
    };
    let err = write_frame(&mut fail_write, "hi").expect_err("write error must fail");
    assert_eq!(err.kind, RpcErrorKind::Io);

    let mut fail_flush = FailingWriter {
        fail_on_write: false,
        fail_on_flush: true,
        written: Vec::new(),
    };
    let err = write_frame(&mut fail_flush, "hi").expect_err("flush error must fail");
    assert_eq!(err.kind, RpcErrorKind::Io);
}

#[test]
fn run_stdio_clean_eof_returns_zero() {
    let (marker, stdout) = run_stdio_subprocess("dql", b"");
    assert_eq!(marker, "OK:0");
    assert_empty(&parse_raw_frames(&stdout));
}

#[test]
fn run_stdio_exit_before_shutdown_returns_one() {
    let input = frame_bytes(r#"{"jsonrpc":"2.0","method":"exit"}"#);
    let (marker, _) = run_stdio_subprocess("dql", &input);
    assert_eq!(marker, "OK:1");
}

#[test]
fn run_stdio_initialize_shutdown_exit_emits_frame_and_returns_zero() {
    let mut input = Vec::new();
    input.extend_from_slice(&frame_bytes(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    ));
    input.extend_from_slice(&frame_bytes(
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
    ));
    input.extend_from_slice(&frame_bytes(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    let (marker, stdout) = run_stdio_subprocess("dql", &input);
    assert_eq!(marker, "OK:0");
    let frames = parse_raw_frames(&stdout);
    assert!(
        !frames.is_empty(),
        "expected Content-Length frames on stdout"
    );
    assert!(
        frames.iter().any(|f| f.contains(r#""textDocumentSync":1"#)),
        "expected initialize capabilities frame, got {frames:?}"
    );
}

#[test]
fn run_stdio_malformed_header_returns_invalid_header() {
    let (marker, _) = run_stdio_subprocess("dtl", b"Content-Length: nope\r\n\r\n{}");
    assert!(
        marker.starts_with("ERR:InvalidHeader:"),
        "expected InvalidHeader, got {marker}"
    );
}

#[test]
fn run_stdio_pre_init_oversized_initialize_returns_payload_too_large() {
    let header_only = format!("Content-Length: {}\r\n\r\n", DEFAULT_MAX_MESSAGE_BYTES + 1);
    let (marker, _) = run_stdio_subprocess("dql", header_only.as_bytes());
    assert!(
        marker.starts_with("ERR:PayloadTooLarge:"),
        "expected PayloadTooLarge, got {marker}"
    );
}

#[test]
fn run_stdio_post_init_max_message_bytes_override_rejects_oversized() {
    let mut input = Vec::new();
    input.extend_from_slice(&frame_bytes(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"initializationOptions":{"maxMessageBytes":128}}}"#,
    ));
    let oversized_body = format!(r#"{{"x":"{}"}}"#, "a".repeat(121));
    assert_eq!(oversized_body.len(), 129);
    input.extend_from_slice(&frame_bytes(&oversized_body));
    let (marker, _) = run_stdio_subprocess("dql", &input);
    assert!(
        marker.starts_with("ERR:PayloadTooLarge:"),
        "expected PayloadTooLarge after maxMessageBytes=128 override, got {marker}"
    );
}

// ---------------------------------------------------------------------------
// 2. JSON-RPC 2.0 & Server lifecycle (server.rs)
// ---------------------------------------------------------------------------

#[test]
fn server_malformed_json_returns_parse_error() {
    let mut server = init_server(LanguageMode::Dql);
    let bad_inputs = [
        "{",
        r#"{"jsonrpc":"2.0"} trailing"#,
        r#"{"jsonrpc":"2.0","id":01}"#,
        r#"{"jsonrpc":"2.0","id":1,}"#,
        r#"{"jsonrpc":"2.0","method":"\uD800"}"#,
        "{\"jsonrpc\":\"2.0\",\"method\":\"a\x01b\"}",
        r#"{"jsonrpc":"2.0","method":"\q"}"#,
        r#"{"jsonrpc":"2.0","id":1e}"#,
        r#"{"jsonrpc":"2.0","id":-01}"#,
        r#"{"jsonrpc":"2.0","id":+1}"#,
        r#"{"jsonrpc":"2.0","id":NaN}"#,
    ];
    for input in bad_inputs {
        let out = server.handle_message(input);
        assert_rpc_error(&out, -32700, &JVal::Null);
    }
}

#[test]
fn server_invalid_request_shapes_and_ids() {
    let mut server = init_server(LanguageMode::Dql);

    for non_obj in [
        "[]",
        r#"[{"jsonrpc":"2.0"}]"#,
        "123",
        r#""hi""#,
        "true",
        "null",
    ] {
        let out = server.handle_message(non_obj);
        assert_rpc_error(&out, -32600, &JVal::Null);
    }

    let missing_ver = server.handle_message(r#"{"id":7,"method":"shutdown"}"#);
    assert_rpc_error(&missing_ver, -32600, &JVal::Int(7));

    let bad_ver_str = server.handle_message(r#"{"jsonrpc":"1.0","id":"r1","method":"shutdown"}"#);
    assert_rpc_error(&bad_ver_str, -32600, &JVal::Str("r1".to_string()));

    let bad_ver_num = server.handle_message(r#"{"jsonrpc":2,"method":"shutdown"}"#);
    assert_rpc_error(&bad_ver_num, -32600, &JVal::Null);

    for bad_id in ["true", "false", "1.0", "1.5", "[]", "{}"] {
        let msg = format!(r#"{{"jsonrpc":"2.0","id":{bad_id},"method":"shutdown"}}"#);
        let out = server.handle_message(&msg);
        assert_rpc_error(&out, -32600, &JVal::Null);
    }

    for bad_method in [
        r#"{"jsonrpc":"2.0","id":2}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":42}"#,
    ] {
        let out = server.handle_message(bad_method);
        assert_rpc_error(&out, -32600, &JVal::Int(2));
    }

    for bad_params in ["true", "1", r#""x""#] {
        let msg =
            format!(r#"{{"jsonrpc":"2.0","id":3,"method":"shutdown","params":{bad_params}}}"#);
        let out = server.handle_message(&msg);
        assert_rpc_error(&out, -32600, &JVal::Int(3));
    }
}

#[test]
fn server_valid_id_types_and_params_handling() {
    let mut server = init_server(LanguageMode::Dql);
    let ids = [
        ("1", JVal::Int(1)),
        ("-5", JVal::Int(-5)),
        ("0", JVal::Int(0)),
        (r#""abc""#, JVal::Str("abc".to_string())),
        ("null", JVal::Null),
    ];
    for (raw_id, expected_id) in ids {
        let msg = format!(r#"{{"jsonrpc":"2.0","id":{raw_id},"method":"nope"}}"#);
        let out = server.handle_message(&msg);
        assert_rpc_error(&out, -32601, &expected_id);
    }

    for params_tail in [
        "",
        r#","params":{}"#,
        r#","params":[]"#,
        r#","params":null"#,
    ] {
        let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
        let init_msg = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"initialize"{params_tail}}}"#);
        let out = s.handle_message(&init_msg);
        let val = parse_single_json(&out);
        assert!(val.get("result").is_some());
        let sd_msg = format!(r#"{{"jsonrpc":"2.0","id":2,"method":"shutdown"{params_tail}}}"#);
        let sd_out = s.handle_message(&sd_msg);
        assert_eq!(parse_single_json(&sd_out).get("result"), Some(&JVal::Null));
    }
}

#[test]
fn server_known_notifications_with_id_rejected_before_not_initialized() {
    let notif_methods = [
        ("initialized", "{}"),
        ("exit", "{}"),
        (
            "textDocument/didOpen",
            r#"{"textDocument":{"uri":"file:///a.dql","languageId":"dql","version":1,"text":"from orders"}}"#,
        ),
        (
            "textDocument/didChange",
            r#"{"textDocument":{"uri":"file:///a.dql","version":2},"contentChanges":[{"text":"from users"}]}"#,
        ),
        (
            "textDocument/didClose",
            r#"{"textDocument":{"uri":"file:///a.dql"}}"#,
        ),
    ];
    let ids = [
        ("1", JVal::Int(1)),
        (r#""a""#, JVal::Str("a".to_string())),
        ("null", JVal::Null),
    ];

    // Before initialize.
    for (method, params) in notif_methods {
        for (raw_id, expected_id) in &ids {
            let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
            let msg = format!(
                r#"{{"jsonrpc":"2.0","id":{raw_id},"method":"{method}","params":{params}}}"#
            );
            let out = s.handle_message(&msg);
            assert_rpc_error(&out, -32600, expected_id);
            assert_eq!(s.exit_code(), None);
            assert_empty(&s.diagnostics("file:///a.dql"));
        }
    }

    // After initialize (also verify open doc is not mutated or closed).
    let mut s = init_server(LanguageMode::Dql);
    let open = did_open_msg("file:///a.dql", "dql", 1, "bad syntax @");
    let open_out = s.handle_message(&open);
    assert_eq!(open_out.len(), 1);
    let before = s.diagnostics("file:///a.dql");
    assert_non_empty(&before);
    for (method, params) in notif_methods {
        for (raw_id, expected_id) in &ids {
            let msg = format!(
                r#"{{"jsonrpc":"2.0","id":{raw_id},"method":"{method}","params":{params}}}"#
            );
            let out = s.handle_message(&msg);
            assert_rpc_error(&out, -32600, expected_id);
            assert_eq!(s.exit_code(), None);
            assert_eq!(s.diagnostics("file:///a.dql"), before);
        }
    }

    // After shutdown.
    let sd = s.handle_message(r#"{"jsonrpc":"2.0","id":9,"method":"shutdown"}"#);
    assert_eq!(parse_single_json(&sd).get("result"), Some(&JVal::Null));
    for (method, params) in notif_methods {
        for (raw_id, expected_id) in &ids {
            let msg = format!(
                r#"{{"jsonrpc":"2.0","id":{raw_id},"method":"{method}","params":{params}}}"#
            );
            let out = s.handle_message(&msg);
            assert_rpc_error(&out, -32600, expected_id);
            assert_eq!(s.exit_code(), None);
        }
    }
}

#[test]
fn server_unknown_methods_before_and_after_initialize() {
    let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
    let pre_req = s.handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"custom/ping"}"#);
    assert_rpc_error(&pre_req, -32002, &JVal::Int(1));
    assert_empty(&s.handle_message(r#"{"jsonrpc":"2.0","method":"custom/note"}"#));

    let _ = s.handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#);
    let post_req = s.handle_message(r#"{"jsonrpc":"2.0","id":3,"method":"custom/ping"}"#);
    assert_rpc_error(&post_req, -32601, &JVal::Int(3));
    assert_empty(&s.handle_message(r#"{"jsonrpc":"2.0","method":"custom/note"}"#));
}

#[test]
fn server_initialize_capabilities_and_duplicate_rejected() {
    for (mode, expected_name) in [
        (LanguageMode::Dtl, "dtl-lsp"),
        (LanguageMode::Dql, "dql-lsp"),
    ] {
        let (mut s, resp) = init_server_with_opts(mode, "{}");
        assert_eq!(resp.get("id"), Some(&JVal::Int(1)));
        let result = resp.get("result").expect("result object");
        assert_eq!(
            result
                .get("serverInfo")
                .and_then(|v| v.get("name"))
                .and_then(JVal::as_str),
            Some(expected_name)
        );
        let caps = result.get("capabilities").expect("capabilities object");
        assert_eq!(caps.get("textDocumentSync").and_then(JVal::as_i64), Some(1));
        assert_eq!(
            caps.get("hoverProvider").and_then(JVal::as_bool),
            Some(true)
        );
        assert_eq!(
            caps.get("completionProvider")
                .and_then(|v| v.get("triggerCharacters"))
                .and_then(JVal::str_list),
            Some(EXPECTED_COMPLETION_TRIGGERS.to_vec())
        );
        assert_eq!(
            caps.get("signatureHelpProvider")
                .and_then(|v| v.get("triggerCharacters"))
                .and_then(JVal::str_list),
            Some(EXPECTED_SIGNATURE_TRIGGERS.to_vec())
        );
        let sem = caps
            .get("semanticTokensProvider")
            .expect("semanticTokensProvider");
        assert_eq!(sem.get("full").and_then(JVal::as_bool), Some(true));
        let legend = sem.get("legend").expect("legend");
        assert_eq!(
            legend.get("tokenTypes").and_then(JVal::str_list),
            Some(EXPECTED_TOKEN_TYPES.to_vec())
        );
        assert_eq!(
            legend.get("tokenModifiers").and_then(JVal::str_list),
            Some(EXPECTED_TOKEN_MODIFIERS.to_vec())
        );

        let dup = s.handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#);
        assert_rpc_error(&dup, -32600, &JVal::Int(2));
    }
}

#[test]
fn server_shutdown_and_exit_lifecycle() {
    let mut pre = Server::new(LanguageMode::Dql, WorkspaceContext::default());
    let pre_sd = pre.handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#);
    assert_rpc_error(&pre_sd, -32002, &JVal::Int(1));
    assert_empty(&pre.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(pre.exit_code(), Some(1));

    let mut no_sd = init_server(LanguageMode::Dtl);
    assert_empty(&no_sd.handle_message(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#));
    assert_empty(&no_sd.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(no_sd.exit_code(), Some(1));

    let mut clean = init_server(LanguageMode::Dql);
    let sd = clean.handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#);
    assert_eq!(parse_single_json(&sd).get("result"), Some(&JVal::Null));

    for method in [
        "initialize",
        "shutdown",
        "textDocument/completion",
        "unknown/method",
    ] {
        let msg = format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"{method}","params":{{"textDocument":{{"uri":"file:///a.dql"}},"position":{{"line":0,"character":0}}}}}}"#
        );
        let out = clean.handle_message(&msg);
        assert_rpc_error(&out, -32600, &JVal::Int(3));
    }
    assert_empty(&clean.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(clean.exit_code(), Some(0));
}

#[test]
fn server_document_sync_open_and_change() {
    let mut s = init_server(LanguageMode::Dtl);
    assert_empty(&s.handle_message(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///bad.dtl"}}}"#,
    ));

    let open_out = s.handle_message(&did_open_msg("file:///doc.dtl", "dtl", 1, "1 @"));
    let pub_open = parse_single_json(&open_out);
    assert_eq!(
        pub_open.get("method").and_then(JVal::as_str),
        Some("textDocument/publishDiagnostics")
    );
    let params = pub_open.get("params").expect("params");
    assert_eq!(
        params.get("uri").and_then(JVal::as_str),
        Some("file:///doc.dtl")
    );
    assert_eq!(params.get("version").and_then(JVal::as_i64), Some(1));
    assert!(
        params
            .get("diagnostics")
            .and_then(JVal::as_arr)
            .is_some_and(|d| !d.is_empty())
    );
    let initial_diags = s.diagnostics("file:///doc.dtl");
    assert_non_empty(&initial_diags);

    // Empty contentChanges leaves document unchanged and emits nothing.
    let empty_chg = r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.dtl","version":2},"contentChanges":[]}}"#;
    assert_empty(&s.handle_message(empty_chg));
    assert_eq!(s.diagnostics("file:///doc.dtl"), initial_diags);

    // Malformed entries ignored without mutating buffer or emitting response.
    let bad_changes = [
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.dtl","version":3},"contentChanges":[{"text":"1 + 2"},{"nope":1}]}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.dtl","version":3},"contentChanges":[{"text":42}]}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.dtl","version":3},"contentChanges":["1 + 2"]}}"#,
    ];
    for bad_chg in bad_changes {
        assert_empty(&s.handle_message(bad_chg));
        assert_eq!(s.diagnostics("file:///doc.dtl"), initial_diags);
    }

    // Multiple entries apply sequentially so last entry's text wins.
    let multi_chg = r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.dtl","version":4},"contentChanges":[{"text":"1 @"},{"text":"1 + 2"}]}}"#;
    let chg_out = s.handle_message(multi_chg);
    let pub_chg = parse_single_json(&chg_out);
    let chg_params = pub_chg.get("params").expect("params");
    assert_eq!(chg_params.get("version").and_then(JVal::as_i64), Some(4));
    assert_eq!(
        chg_params
            .get("diagnostics")
            .and_then(JVal::as_arr)
            .map(<[JVal]>::len),
        Some(0)
    );
    assert_empty(&s.diagnostics("file:///doc.dtl"));
}

#[test]
fn server_document_sync_pre_init_close_and_post_shutdown() {
    let mut pre = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    assert_empty(&pre.handle_message(&did_open_msg("file:///a.dtl", "dtl", 1, "1 @")));
    assert_empty(&pre.handle_message(&did_change_msg("file:///a.dtl", 2, "1 + 2")));
    assert_empty(&pre.handle_message(&did_close_msg("file:///a.dtl")));

    let mut s = init_server(LanguageMode::Dtl);
    let _ = s.handle_message(&did_open_msg("file:///doc.dtl", "dtl", 1, "1 @"));
    assert_empty(&s.handle_message(&did_change_msg("file:///missing.dtl", 1, "1 + 2")));
    assert_empty(&s.handle_message(
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"contentChanges":[{"text":"1"}]}}"#,
    ));
    assert_empty(&s.handle_message(
        r#"{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{}}}"#,
    ));

    let close_out = s.handle_message(&did_close_msg("file:///doc.dtl"));
    let pub_close = parse_single_json(&close_out);
    assert_eq!(
        pub_close.get("method").and_then(JVal::as_str),
        Some("textDocument/publishDiagnostics")
    );
    assert_eq!(
        pub_close
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JVal::as_arr)
            .map(<[JVal]>::len),
        Some(0)
    );
    assert_empty(&s.diagnostics("file:///doc.dtl"));

    let _ = s.handle_message(r#"{"jsonrpc":"2.0","id":9,"method":"shutdown"}"#);
    assert_empty(&s.handle_message(&did_open_msg("file:///after.dtl", "dtl", 1, "1 @")));
    assert_empty(&s.handle_message(&did_change_msg("file:///after.dtl", 2, "1")));
    assert_empty(&s.handle_message(&did_close_msg("file:///after.dtl")));
}

#[test]
fn server_unopened_uri_and_invalid_params_requests() {
    let mut s = init_server(LanguageMode::Dql);
    let comp = s.handle_message(
        r#"{"jsonrpc":"2.0","id":1,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0,"character":0}}}"#,
    );
    assert_eq!(
        parse_single_json(&comp)
            .get("result")
            .and_then(JVal::as_arr)
            .map(<[JVal]>::len),
        Some(0)
    );

    let hov = s.handle_message(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0,"character":0}}}"#,
    );
    assert_eq!(parse_single_json(&hov).get("result"), Some(&JVal::Null));

    let sig = s.handle_message(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0,"character":0}}}"#,
    );
    assert_eq!(parse_single_json(&sig).get("result"), Some(&JVal::Null));

    let sem = s.handle_message(
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/semanticTokens/full","params":{"textDocument":{"uri":"file:///u.dql"}}}"#,
    );
    assert_eq!(
        parse_single_json(&sem)
            .get("result")
            .and_then(|r| r.get("data"))
            .and_then(JVal::as_arr)
            .map(<[JVal]>::len),
        Some(0)
    );

    let bad_calls = [
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/completion","params":{"position":{"line":0,"character":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///u.dql"}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":123},"position":{"line":0,"character":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":"x","character":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/semanticTokens/full","params":{}}"#,
    ];
    for msg in bad_calls {
        let out = s.handle_message(msg);
        assert_rpc_error(&out, -32602, &JVal::Int(10));
    }
}

#[test]
fn server_direct_api_methods() {
    let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    assert_empty(&s.diagnostics("file:///none.dtl"));
    assert_empty(&s.complete("file:///none.dtl", pos(0, 0)));
    assert_eq!(s.hover("file:///none.dtl", pos(0, 0)), None);
    assert_eq!(s.signature_help("file:///none.dtl", pos(0, 0)), None);
    assert_empty(&s.semantic_tokens("file:///none.dtl"));

    let d_open = s.open_document("file:///x.dtl", "dtl", 1, "1 @");
    assert_non_empty(&d_open);
    assert_eq!(s.diagnostics("file:///x.dtl"), d_open);

    let d_unopened = s.change_document("file:///missing.dtl", 1, "1 @");
    assert_empty(&d_unopened);

    let d_chg = s.change_document("file:///x.dtl", 2, "1 + 2");
    assert_empty(&d_chg);
    assert_empty(&s.diagnostics("file:///x.dtl"));

    // Feature stubs in 2.15a return empty/None.
    assert_empty(&s.complete("file:///x.dtl", pos(0, 0)));
    assert_eq!(s.hover("file:///x.dtl", pos(0, 0)), None);
    assert_eq!(s.signature_help("file:///x.dtl", pos(0, 0)), None);
    assert_empty(&s.semantic_tokens("file:///x.dtl"));

    let d_bad = s.change_document("file:///x.dtl", 3, "1 FOO");
    assert_eq!(d_bad.len(), 1);
    assert!(d_bad[0].message.contains("FOO"));

    let ctx_redact = WorkspaceContext {
        redact_values: true,
        ..WorkspaceContext::default()
    };
    s.set_context(ctx_redact);
    let d_redacted = s.diagnostics("file:///x.dtl");
    assert_eq!(d_redacted.len(), 1);
    assert!(
        !d_redacted[0].message.contains("FOO"),
        "expected FOO scrubbed, got: {}",
        d_redacted[0].message
    );

    s.close_document("file:///x.dtl");
    assert_empty(&s.diagnostics("file:///x.dtl"));
}

#[test]
fn server_json_string_escape_round_trip() {
    let mut s = init_server(LanguageMode::Dtl);
    let raw_uri_escaped = r#"file:///a\b\f\n\r\t\u0041\uD83D\uDE00\"\\"#;
    let expected_uri = "file:///a\u{0008}\u{000C}\n\r\tA😀\"\\";
    let msg = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{raw_uri_escaped}","languageId":"dtl","version":1,"text":"1 @"}}}}}}"#
    );
    let out = s.handle_message(&msg);
    let val = parse_single_json(&out);
    assert_eq!(
        val.get("params")
            .and_then(|p| p.get("uri"))
            .and_then(JVal::as_str),
        Some(expected_uri)
    );
}

#[test]
fn server_stack_safety_on_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .name("lsp-1mib-stack".to_string())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
            let mut arrays = String::with_capacity(10_000);
            for _ in 0..5_000 {
                arrays.push('[');
            }
            for _ in 0..5_000 {
                arrays.push(']');
            }
            let out = s.handle_message(&arrays);
            assert_rpc_error(&out, -32600, &JVal::Null);

            let mut nested_obj = String::from("1");
            for _ in 0..3_000 {
                nested_obj = format!(r#"{{"a":{nested_obj}}}"#);
            }
            let init_msg = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"initializationOptions":{nested_obj}}}}}"#
            );
            let out_obj = s.handle_message(&init_msg);
            assert_eq!(out_obj.len(), 1);

            let mut s2 = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
            let mut nested_ty = r#""int""#.to_string();
            for _ in 0..1_000 {
                nested_ty = format!(r#"{{"nullable":{nested_ty}}}"#);
            }
            let init_ty = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"initializationOptions":{{"dtlColumns":[{{"name":"c","type":{nested_ty}}}]}}}}}}"#
            );
            let out_ty = s2.handle_message(&init_ty);
            assert_eq!(out_ty.len(), 1);
        })
        .expect("spawn 1 MiB stack thread");
    handle.join().expect("1 MiB stack thread must not overflow");
}

// ---------------------------------------------------------------------------
// 3. UTF-16 Position Mapping (pos.rs)
// ---------------------------------------------------------------------------

#[test]
fn line_index_line_counts_and_endings() {
    assert_eq!(LineIndex::new("").line_count(), 1);
    assert_eq!(LineIndex::new("a\nb").line_count(), 2);
    assert_eq!(LineIndex::new("a\nb\n").line_count(), 3);
    assert_eq!(LineIndex::new("a\r\nb").line_count(), 2);
    assert_eq!(LineIndex::new("a\rb").line_count(), 2);
    assert_eq!(LineIndex::new("a\r\r\nb").line_count(), 3);
}

#[test]
fn line_index_offset_to_position_unicode_and_clamping() {
    let text = "aé😀\r\nz";
    let idx = LineIndex::new(text);
    assert_eq!(idx.offset_to_position(text, 0), pos(0, 0));
    assert_eq!(idx.offset_to_position(text, 1), pos(0, 1));
    // Mid-UTF-8 of 'é' (bytes 1..3) snaps back to start of 'é'.
    assert_eq!(idx.offset_to_position(text, 2), pos(0, 1));
    assert_eq!(idx.offset_to_position(text, 3), pos(0, 2));
    // Mid-UTF-8 of '😀' (bytes 3..7) snaps back to start of '😀'.
    assert_eq!(idx.offset_to_position(text, 5), pos(0, 2));
    assert_eq!(idx.offset_to_position(text, 7), pos(0, 4));
    // Between '\r' (byte 7) and '\n' (byte 8) stays at end of line 0 before CRLF.
    assert_eq!(idx.offset_to_position(text, 8), pos(0, 4));
    assert_eq!(idx.offset_to_position(text, 9), pos(1, 0));
    assert_eq!(idx.offset_to_position(text, 10), pos(1, 1));
    // Past EOF clamps to EOF.
    assert_eq!(idx.offset_to_position(text, 999), pos(1, 1));
}

#[test]
fn line_index_position_to_offset_round_trip_and_clamping() {
    let text = "😀a\r\né\r\nb\rc\nd";
    let idx = LineIndex::new(text);

    for (byte_idx, ch) in text.char_indices() {
        // '\n' inside CRLF snaps to end of line before '\r'.
        if ch == '\n' && byte_idx > 0 && text.as_bytes()[byte_idx - 1] == b'\r' {
            continue;
        }
        let p = idx.offset_to_position(text, byte_idx);
        assert_eq!(idx.position_to_offset(text, p), byte_idx);
    }
    assert_eq!(
        idx.position_to_offset(text, idx.offset_to_position(text, 6)),
        5
    );
    assert_eq!(
        idx.position_to_offset(text, idx.offset_to_position(text, 10)),
        9
    );
    assert_eq!(
        idx.position_to_offset(text, idx.offset_to_position(text, text.len())),
        text.len()
    );

    // Mid-surrogate inside '😀' (UTF-16 0..2, bytes 0..4) snaps back to byte 0.
    assert_eq!(idx.position_to_offset(text, pos(0, 1)), 0);
    // Out-of-range column clamps before '\r\n', '\r', and '\n'.
    assert_eq!(idx.position_to_offset(text, pos(0, 99)), 5);
    assert_eq!(idx.position_to_offset(text, pos(2, 99)), 12);
    assert_eq!(idx.position_to_offset(text, pos(3, 99)), 14);
    // Out-of-range line clamps to last line.
    assert_eq!(idx.position_to_offset(text, pos(99, 0)), 15);
    assert_eq!(idx.position_to_offset(text, pos(99, 99)), text.len());
}

#[test]
fn dtl_pos_and_span_mapping() {
    let limits = ParseLimits::LOTAKI;

    let src_at = "1 @";
    let err_at = parse_expr(src_at, &limits).expect_err("1 @ must fail");
    assert_eq!(
        LineIndex::new(src_at).dtl_pos_to_lsp(src_at, err_at.pos),
        pos(0, 3)
    );

    let src_unterm = "\"hi";
    let err_unterm = parse_expr(src_unterm, &limits).expect_err("unterminated string must fail");
    assert_eq!(
        LineIndex::new(src_unterm).dtl_pos_to_lsp(src_unterm, err_unterm.pos),
        LineIndex::new(src_unterm).offset_to_position(src_unterm, err_unterm.pos.offset)
    );
    // Special position from spec/dtl.md: byte after opening quote (offset 1, col 2).
    assert_eq!(
        LineIndex::new(src_unterm).dtl_pos_to_lsp(
            src_unterm,
            Pos {
                line: 1,
                column: 2,
                offset: 1
            }
        ),
        pos(0, 1)
    );

    let src_bmp = "\"é\" @";
    let err_bmp = parse_expr(src_bmp, &limits).expect_err("unexpected @ after bmp string");
    assert_eq!(
        LineIndex::new(src_bmp).dtl_pos_to_lsp(src_bmp, err_bmp.pos),
        pos(0, 5)
    );

    let src_emoji = "\"😀\" @";
    let err_emoji = parse_expr(src_emoji, &limits).expect_err("unexpected @ after emoji string");
    assert_eq!(
        LineIndex::new(src_emoji).dtl_pos_to_lsp(src_emoji, err_emoji.pos),
        pos(0, 6)
    );

    let src_eof = "a\nb";
    let idx = LineIndex::new(src_eof);
    assert_eq!(
        idx.dtl_pos_to_lsp(
            src_eof,
            Pos {
                line: 2,
                column: 2,
                offset: src_eof.len()
            }
        ),
        pos(1, 1)
    );

    // Offset past text.len() falls back to 1-based (line, byte column), clamped.
    let src_fb = "😀x\ny";
    let idx_fb = LineIndex::new(src_fb);
    assert_eq!(
        idx_fb.dtl_pos_to_lsp(
            src_fb,
            Pos {
                line: 1,
                column: 5,
                offset: src_fb.len() + 10
            }
        ),
        pos(0, 2)
    );
    assert_eq!(
        idx_fb.dtl_pos_to_lsp(
            src_fb,
            Pos {
                line: 99,
                column: 99,
                offset: src_fb.len() + 10
            }
        ),
        pos(1, 1)
    );

    // Span with end < start clamps end to start.
    let start = Pos {
        line: 1,
        column: 5,
        offset: 4,
    };
    let end = Pos {
        line: 1,
        column: 1,
        offset: 0,
    };
    assert_eq!(
        idx_fb.dtl_span_to_lsp(src_fb, Span { start, end }),
        range(0, 2, 0, 2)
    );
}

#[test]
fn dql_span_mapping_emoji_crlf_and_real_error() {
    let emoji_src = "\"😀\"";
    let emoji_idx = LineIndex::new(emoji_src);
    assert_eq!(
        emoji_idx.dql_span_to_lsp(
            emoji_src,
            dql_lang::Span {
                line: 1,
                column: 1,
                length: 3,
                offset: 0
            }
        ),
        range(0, 0, 0, 4)
    );

    let crlf_src = "a\r\nb";
    let crlf_idx = LineIndex::new(crlf_src);
    assert_eq!(
        crlf_idx.dql_span_to_lsp(
            crlf_src,
            dql_lang::Span {
                line: 1,
                column: 1,
                length: 4,
                offset: 0
            }
        ),
        range(0, 0, 1, 1)
    );

    // Out-of-range offset and length clamp safely.
    assert_eq!(
        crlf_idx.dql_span_to_lsp(
            crlf_src,
            dql_lang::Span {
                line: 99,
                column: 99,
                length: 50,
                offset: 999
            }
        ),
        range(1, 1, 1, 1)
    );

    let bad_dql = "source orders | filter name == \"😀\" @";
    let errs = read_text(bad_dql, &TextLimits::LOTAKI).expect_err("expected dql error");
    let first = &errs[0];
    let Some(dql_lang::Place::Text(sp)) = first.at else {
        panic!("expected text span, got {:?}", first.at);
    };
    let mapped = LineIndex::new(bad_dql).dql_span_to_lsp(bad_dql, sp);
    let expected_start = LineIndex::new(bad_dql).offset_to_position(bad_dql, sp.offset);
    let end_byte = bad_dql[sp.offset.min(bad_dql.len())..]
        .chars()
        .take(sp.length as usize)
        .fold(sp.offset.min(bad_dql.len()), |acc, c| acc + c.len_utf8());
    let expected_end = LineIndex::new(bad_dql).offset_to_position(bad_dql, end_byte);
    assert_eq!(
        mapped,
        LspRange {
            start: expected_start,
            end: expected_end
        }
    );
}

// ---------------------------------------------------------------------------
// 4. WorkspaceContext, DocFormat, and Baseline Diagnostics (schema.rs)
// ---------------------------------------------------------------------------

#[test]
fn workspace_context_defaults_and_overrides() {
    let def = WorkspaceContext::default();
    assert!(!def.redact_values);
    assert!(!def.empty_totals_null);
    assert_eq!(def.max_message_bytes, 0);
    assert_eq!(def.effective_max_message_bytes(), DEFAULT_MAX_MESSAGE_BYTES);
    assert_eq!(def.effective_parse_limits(), ParseLimits::LOTAKI);
    assert_eq!(def.effective_text_limits(), TextLimits::LOTAKI);
    assert_eq!(def.effective_doc_limits(), DocLimits::LOTAKI);
    assert_eq!(def.effective_plan_limits(), PlanLimits::LOTAKI);

    let custom_parse = ParseLimits {
        max_bytes: 16,
        max_depth: 8,
        max_text_depth: 4,
    };
    let custom_text = TextLimits {
        max_bytes: 20,
        max_pipe_depth: 2,
        max_condition_depth: 4,
    };
    let custom_doc = DocLimits {
        max_bytes: 30,
        max_yaml_expanded_bytes: 60,
        max_doc_depth: 4,
    };
    let custom_plan = PlanLimits {
        max_steps: 2,
        max_pipe_depth: 2,
        max_condition_depth: 4,
    };
    let custom = WorkspaceContext {
        max_message_bytes: 512,
        parse_limits: Some(custom_parse),
        text_limits: Some(custom_text),
        doc_limits: Some(custom_doc),
        plan_limits: Some(custom_plan),
        ..WorkspaceContext::default()
    };
    assert_eq!(custom.effective_max_message_bytes(), 512);
    assert_eq!(custom.effective_parse_limits(), custom_parse);
    assert_eq!(custom.effective_text_limits(), custom_text);
    assert_eq!(custom.effective_doc_limits(), custom_doc);
    assert_eq!(custom.effective_plan_limits(), custom_plan);
}

#[test]
fn detect_doc_format_dtl_and_dql() {
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl-file", "1 + 2"),
        DocFormat::DtlFile
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "1 + 2"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "fn f() -> int: 1"),
        DocFormat::DtlFile
    );
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a",
            "dtl",
            "  -- c\n{- {- nested -} -}\ntype User = record { id: int }"
        ),
        DocFormat::DtlFile
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "typeof + 1"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "fn_call()"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "{- unterminated"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a",
            "plaintext",
            "fn g() -> int: 2"
        ),
        DocFormat::DtlFile
    );

    for (lang, expected) in [
        ("dql", DocFormat::DqlText),
        ("dql-text", DocFormat::DqlText),
        ("DQL-TEXT", DocFormat::DqlText),
        ("json", DocFormat::DqlJson),
        ("dql-json", DocFormat::DqlJson),
        ("JSON", DocFormat::DqlJson),
        ("yaml", DocFormat::DqlYaml),
        ("yml", DocFormat::DqlYaml),
        ("dql-yaml", DocFormat::DqlYaml),
        ("YAML", DocFormat::DqlYaml),
    ] {
        assert_eq!(
            detect_doc_format(LanguageMode::Dql, "file:///q", lang, ""),
            expected,
            "lang={lang}"
        );
    }

    for (uri, expected) in [
        ("file:///q.dql", DocFormat::DqlText),
        ("file:///q.DQL?x=1#h", DocFormat::DqlText),
        ("file:///q.json", DocFormat::DqlJson),
        ("file:///q.JSON?v=2#top", DocFormat::DqlJson),
        ("file:///q.yaml", DocFormat::DqlYaml),
        ("file:///q.yml#frag", DocFormat::DqlYaml),
        ("file:///q.YML?a=b", DocFormat::DqlYaml),
        ("file:///q.txt", DocFormat::DqlText),
    ] {
        assert_eq!(
            detect_doc_format(LanguageMode::Dql, uri, "plaintext", ""),
            expected,
            "uri={uri}"
        );
    }
}

fn first_diag(diags: &[Diagnostic]) -> &Diagnostic {
    assert!(!diags.is_empty(), "expected at least one diagnostic");
    &diags[0]
}

#[test]
fn diagnostics_dtl_expr_parse_hints_correction_and_redaction() {
    let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());

    let lower_err = parse_expr("true AND false", &ParseLimits::LOTAKI).expect_err("uppercase AND");
    assert_eq!(lower_err.correction.as_deref(), Some("and"));
    assert_eq!(lower_err.hint, Some(Hint::LowercaseOperators));

    let lower_diags = s.open_document("file:///and.dtl", "dtl", 1, "true AND false");
    let lower = first_diag(&lower_diags);
    assert_eq!(lower.severity, DiagnosticSeverity::Error);
    assert_eq!(lower.source, "dtl");
    assert_eq!(lower.code.as_deref(), Some("syntax"));
    assert!(
        lower.message.to_lowercase().contains("and"),
        "expected correction/hint mentioning 'and', got: {}",
        lower.message
    );

    let not_in_err = parse_expr("1 not in [1]", &ParseLimits::LOTAKI).expect_err("not in");
    assert_eq!(not_in_err.correction, None);
    assert_eq!(not_in_err.hint, Some(Hint::NoNotIn));

    let not_in_diags = s.open_document("file:///notin.dtl", "dtl", 1, "1 not in [1]");
    let not_in = first_diag(&not_in_diags);
    assert_eq!(not_in.severity, DiagnosticSeverity::Error);
    assert!(
        not_in.message.to_lowercase().contains("not in"),
        "expected NoNotIn hint, got: {}",
        not_in.message
    );

    let at_diags = s.open_document("file:///at.dtl", "dtl", 1, "1 @");
    let at = first_diag(&at_diags);
    assert!(at.message.contains('@'));
    assert!(
        !at.message.to_lowercase().contains("did you mean"),
        "must not invent fake correction when ParseError::correction is None: {}",
        at.message
    );

    let foo_diags = s.open_document("file:///foo.dtl", "dtl", 1, "1 FOO");
    assert!(first_diag(&foo_diags).message.contains("FOO"));

    s.set_context(WorkspaceContext {
        redact_values: true,
        ..WorkspaceContext::default()
    });
    let redacted_at_diags = s.diagnostics("file:///at.dtl");
    let redacted_at = first_diag(&redacted_at_diags);
    assert!(
        !redacted_at.message.contains('@'),
        "{}",
        redacted_at.message
    );
    assert!(redacted_at.message.to_lowercase().contains("syntax"));

    let redacted_foo_diags = s.diagnostics("file:///foo.dtl");
    let redacted_foo = first_diag(&redacted_foo_diags);
    assert!(
        !redacted_foo.message.contains("FOO"),
        "{}",
        redacted_foo.message
    );

    let redacted_lower_diags = s.diagnostics("file:///and.dtl");
    let redacted_lower = first_diag(&redacted_lower_diags);
    assert!(
        !redacted_lower.message.contains("AND"),
        "{}",
        redacted_lower.message
    );
    assert!(
        !redacted_lower.message.contains("did you mean"),
        "redacted mode must omit correction: {}",
        redacted_lower.message
    );
}

#[test]
fn diagnostics_dtl_expr_check_standalone_schema_and_redaction() {
    let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    // Standalone check error (type mismatch: 1 + "a").
    let standalone_err = s.open_document("file:///tm.dtl", "dtl", 1, "1 + \"a\"");
    let d = first_diag(&standalone_err);
    assert_eq!(d.source, "dtl");
    assert_eq!(d.severity, DiagnosticSeverity::Error);
    assert!(d.code.is_some());

    let schema_ctx = WorkspaceContext {
        dtl_columns: vec![ColumnSpec {
            name: "age".to_string(),
            ty: DtlType::Int,
        }],
        dtl_use_site: Some(UseSite::Filter),
        ..WorkspaceContext::default()
    };
    let mut ss = Server::new(LanguageMode::Dtl, schema_ctx.clone());
    let not_cond = ss.open_document("file:///nc.dtl", "dtl", 1, "age + 1");
    assert_eq!(
        first_diag(&not_cond).code.as_deref(),
        Some("not_a_condition")
    );
    assert_eq!(first_diag(&not_cond).source, "dtl");
    assert_eq!(first_diag(&not_cond).severity, DiagnosticSeverity::Error);

    let undef = ss.open_document("file:///uv.dtl", "dtl", 1, "secret_col == 1");
    assert_eq!(first_diag(&undef).code.as_deref(), Some("undefined_var"));
    assert!(first_diag(&undef).message.contains("secret_col"));

    ss.set_context(WorkspaceContext {
        redact_values: true,
        ..schema_ctx
    });
    let undef_redacted_diags = ss.diagnostics("file:///uv.dtl");
    let undef_redacted = first_diag(&undef_redacted_diags);
    assert_eq!(undef_redacted.code.as_deref(), Some("undefined_var"));
    assert!(
        !undef_redacted.message.contains("secret_col"),
        "expected secret_col scrubbed, got: {}",
        undef_redacted.message
    );
}

#[test]
fn diagnostics_dtl_file_valid_syntax_and_check() {
    let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    assert_empty(&s.open_document(
        "file:///ok.dtl",
        "dtl-file",
        1,
        "fn f(x: int) -> int: x + 1",
    ));
    let syn = s.open_document("file:///syn.dtl", "dtl-file", 1, "fn f(");
    assert_eq!(first_diag(&syn).severity, DiagnosticSeverity::Error);
    assert_eq!(first_diag(&syn).source, "dtl");

    let chk = s.open_document(
        "file:///chk.dtl",
        "dtl-file",
        1,
        "fn f(x: int) -> int: missing",
    );
    assert_eq!(first_diag(&chk).severity, DiagnosticSeverity::Error);
    assert_eq!(first_diag(&chk).code.as_deref(), Some("undefined_var"));
}

#[test]
fn diagnostics_dql_text_valid_syntax_warnings_plan_and_redaction() {
    let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
    assert_empty(&s.open_document("file:///ok.dql", "dql", 1, "source orders | limit 10"));

    let syn = s.open_document(
        "file:///syn.dql",
        "dql",
        1,
        "source orders | filter name == \"😀\" @",
    );
    let sd = first_diag(&syn);
    assert_eq!(sd.source, "dql");
    assert_eq!(sd.severity, DiagnosticSeverity::Error);
    assert!(
        sd.code.as_deref().is_some_and(|c| c.starts_with("LK")),
        "expected LK code, got {:?}",
        sd.code
    );
    assert!(sd.range.start.character > 0);

    let comment_warn = s.open_document(
        "file:///cmt.dql",
        "dql",
        1,
        "source orders -- a | b\n| limit 5",
    );
    assert!(
        comment_warn.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning
                && d.code.as_deref() == Some("comment_hides_steps")
        }),
        "expected comment_hides_steps warning, got {comment_warn:?}"
    );

    let null_warn = s.open_document(
        "file:///null.dql",
        "dql",
        1,
        "source orders | filter price == null",
    );
    assert!(
        null_warn.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning
                && d.code.as_deref() == Some("compared_with_null")
        }),
        "expected compared_with_null warning, got {null_warn:?}"
    );

    let gb_warn = s.open_document(
        "file:///gb.dql",
        "dql",
        1,
        "source orders | groupBy site | limit 5",
    );
    assert!(
        gb_warn.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning && d.code.as_deref() == Some("groupby_unused")
        }),
        "expected groupby_unused warning, got {gb_warn:?}"
    );

    let plan_err = s.open_document("file:///perr.dql", "dql", 1, "source orders | limit -1");
    assert!(
        plan_err.iter().any(|d| {
            d.severity == DiagnosticSeverity::Error
                && d.code.as_deref().is_some_and(|c| c.starts_with("LK"))
        }),
        "expected Plan::check error, got {plan_err:?}"
    );

    let unknown_step = s.open_document(
        "file:///unk.dql",
        "dql",
        1,
        "source orders | secret_badstep 1",
    );
    let ud = first_diag(&unknown_step);
    assert!(ud.code.as_deref().is_some_and(|c| c.starts_with("LK")));

    s.set_context(WorkspaceContext {
        redact_values: true,
        ..WorkspaceContext::default()
    });
    let redacted_diags = s.diagnostics("file:///unk.dql");
    let redacted = first_diag(&redacted_diags);
    assert!(
        redacted
            .code
            .as_deref()
            .is_some_and(|c| c.starts_with("LK"))
    );
    assert!(
        !redacted.message.contains("secret_badstep"),
        "expected secret_badstep scrubbed, got: {}",
        redacted.message
    );
    assert!(
        !redacted.message.is_empty(),
        "redacted message should keep kind name"
    );
}

#[test]
fn diagnostics_dql_json_valid_error_unknown_key_and_plan() {
    let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
    assert_empty(&s.open_document(
        "file:///ok.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders","pipe":[{"op":"limit","n":5}]}"#,
    ));

    let bad = s.open_document("file:///bad.json", "json", 1, "{");
    assert_eq!(first_diag(&bad).severity, DiagnosticSeverity::Error);
    assert_eq!(first_diag(&bad).source, "dql");

    let unk = s.open_document(
        "file:///unk.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders","extra":1}"#,
    );
    assert!(
        unk.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning && d.code.as_deref() == Some("unknown_key")
        }),
        "expected unknown_key warning, got {unk:?}"
    );

    let plan_warn = s.open_document(
        "file:///pw.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders","pipe":[{"op":"groupBy","keys":["site"]},{"op":"limit","n":5}]}"#,
    );
    assert!(
        plan_warn.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning && d.code.as_deref() == Some("groupby_unused")
        }),
        "expected groupby_unused warning, got {plan_warn:?}"
    );

    let plan_err = s.open_document(
        "file:///pe.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders","pipe":[{"op":"limit","n":-1}]}"#,
    );
    assert!(
        plan_err
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    );
}

#[test]
fn diagnostics_dql_yaml_valid_error_unknown_key_and_plan() {
    let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
    assert_empty(&s.open_document(
        "file:///ok.yaml",
        "yaml",
        1,
        "mode: pipe\nfrom: orders\npipe:\n  - op: limit\n    n: 5\n",
    ));

    let bad = s.open_document("file:///bad.yaml", "yaml", 1, "from: [unterminated\n");
    assert_eq!(first_diag(&bad).severity, DiagnosticSeverity::Error);
    assert_eq!(first_diag(&bad).source, "dql");

    let unk = s.open_document(
        "file:///unk.yaml",
        "yaml",
        1,
        "mode: pipe\nfrom: orders\nextra: 1\n",
    );
    assert!(
        unk.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning && d.code.as_deref() == Some("unknown_key")
        }),
        "expected unknown_key warning, got {unk:?}"
    );

    let plan_warn = s.open_document(
        "file:///pw.yaml",
        "yaml",
        1,
        "mode: pipe\nfrom: orders\npipe:\n  - op: groupBy\n    keys:\n      - site\n  - op: limit\n    n: 5\n",
    );
    assert!(
        plan_warn.iter().any(|d| {
            d.severity == DiagnosticSeverity::Warning && d.code.as_deref() == Some("groupby_unused")
        }),
        "expected groupby_unused warning, got {plan_warn:?}"
    );

    let plan_err = s.open_document(
        "file:///pe.yaml",
        "yaml",
        1,
        "mode: pipe\nfrom: orders\npipe:\n  - op: limit\n    n: -1\n",
    );
    assert!(
        plan_err
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    );
}

#[test]
fn diagnostics_limits_default_and_overrides() {
    let mut s_dtl = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    let big_dtl = "1".repeat(65_537);
    let diags = s_dtl.open_document("file:///big.dtl", "dtl", 1, &big_dtl);
    assert_eq!(first_diag(&diags).code.as_deref(), Some("source_too_long"));

    s_dtl.set_context(WorkspaceContext {
        parse_limits: Some(ParseLimits {
            max_bytes: 5,
            max_depth: 8,
            max_text_depth: 4,
        }),
        ..WorkspaceContext::default()
    });
    let small_over = s_dtl.open_document("file:///s.dtl", "dtl", 1, "123456");
    assert_eq!(
        first_diag(&small_over).code.as_deref(),
        Some("source_too_long")
    );

    let mut s_dql = Server::new(
        LanguageMode::Dql,
        WorkspaceContext {
            text_limits: Some(TextLimits {
                max_bytes: 16,
                max_pipe_depth: 2,
                max_condition_depth: 4,
            }),
            doc_limits: Some(DocLimits {
                max_bytes: 16,
                max_yaml_expanded_bytes: 32,
                max_doc_depth: 4,
            }),
            plan_limits: Some(PlanLimits {
                max_steps: 1,
                max_pipe_depth: 2,
                max_condition_depth: 4,
            }),
            ..WorkspaceContext::default()
        },
    );
    let text_over = s_dql.open_document("file:///t.dql", "dql", 1, "source orders | limit 10");
    assert_eq!(first_diag(&text_over).code.as_deref(), Some("LK113"));

    let doc_over = s_dql.open_document(
        "file:///d.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders"}"#,
    );
    assert_eq!(first_diag(&doc_over).code.as_deref(), Some("LK113"));

    // Plan step limit override with generous text limits.
    s_dql.set_context(WorkspaceContext {
        plan_limits: Some(PlanLimits {
            max_steps: 1,
            max_pipe_depth: 2,
            max_condition_depth: 4,
        }),
        ..WorkspaceContext::default()
    });
    let step_over = s_dql.open_document(
        "file:///steps.dql",
        "dql",
        1,
        "source orders | limit 10 | limit 5",
    );
    assert_eq!(first_diag(&step_over).code.as_deref(), Some("LK161"));
}

#[test]
fn set_context_recomputes_open_document_diagnostics() {
    let mut s = Server::new(
        LanguageMode::Dtl,
        WorkspaceContext {
            dtl_columns: vec![ColumnSpec {
                name: "x".to_string(),
                ty: DtlType::Int,
            }],
            dtl_use_site: Some(UseSite::Filter),
            ..WorkspaceContext::default()
        },
    );
    let initial = s.open_document("file:///c.dtl", "dtl", 1, "x == 1");
    assert_empty(&initial);

    // Change context to remove column `x`.
    s.set_context(WorkspaceContext {
        tables: vec![TableSpec::default()],
        dtl_columns: vec![],
        dtl_use_site: Some(UseSite::Filter),
        ..WorkspaceContext::default()
    });
    let updated = s.diagnostics("file:///c.dtl");
    assert_eq!(first_diag(&updated).code.as_deref(), Some("undefined_var"));

    // Toggling redact_values scrubs immediately.
    s.set_context(WorkspaceContext {
        dtl_columns: vec![],
        dtl_use_site: Some(UseSite::Filter),
        redact_values: true,
        ..WorkspaceContext::default()
    });
    let redacted = s.diagnostics("file:///c.dtl");
    assert_eq!(first_diag(&redacted).code.as_deref(), Some("undefined_var"));
    assert!(!first_diag(&redacted).message.contains("'x'"));
}

const SAMPLE_INIT_OPTIONS: &str = r#"{
    "tables": [
        {
            "name": "orders",
            "columns": [
                { "name": "id", "type": "int" },
                { "name": "note", "type": { "nullable": "string" } }
            ],
            "links": ["customer"]
        },
        { "bad": true }
    ],
    "dtlColumns": [
        { "name": "c_any", "type": "any" },
        { "name": "c_null", "type": "null" },
        { "name": "c_bool", "type": "bool" },
        { "name": "c_int", "type": "int" },
        { "name": "c_float", "type": "float" },
        { "name": "c_dec", "type": "decimal" },
        { "name": "c_str", "type": "string" },
        { "name": "c_date", "type": "date" },
        { "name": "c_ts", "type": "timestamp" },
        { "name": "c_uuid", "type": "uuid" },
        { "name": "c_bytes", "type": "bytes" },
        { "name": "c_obj", "type": "object" },
        { "name": "c_json", "type": "json" },
        { "name": "c_fn", "type": "function" },
        { "name": "c_arr", "type": { "array": "string" } },
        { "name": "c_opt", "type": { "nullable": "decimal" } },
        { "name": "c_rec", "type": { "record": [{ "name": "k", "optional": true, "type": "int" }] } },
        { "name": "c_bad", "type": "nonexistent" }
    ],
    "dtlUseSite": { "savedFunction": { "outsideService": true } },
    "hostFunctions": [
        { "name": "clk_fn", "minArgs": 1, "maxArgs": 2, "takes": ["int", "string"], "returns": "bool", "stability": "clock", "outsideService": false },
        { "name": "rnd_fn", "minArgs": 0, "maxArgs": null, "takes": [], "returns": "uuid", "stability": "random", "outsideService": true },
        { "name": "pure_fn", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "stable", "outsideService": false },
        { "name": "bad_fn", "stability": "nope" }
    ],
    "emptyTotalsNull": true,
    "redactValues": true,
    "maxMessageBytes": 256,
    "parseLimits": { "maxBytes": 20, "maxDepth": 16, "maxTextDepth": 8 },
    "textLimits": { "maxBytes": 40, "maxPipeDepth": 4, "maxConditionDepth": 8 },
    "docLimits": { "maxBytes": 50, "maxYamlExpandedBytes": 100, "maxDocDepth": 8 },
    "planLimits": { "maxSteps": 1, "maxPipeDepth": 4, "maxConditionDepth": 8 },
    "unknownOption": { "nested": [1, 2, 3] }
}"#;

#[test]
fn initialization_options_dtl_end_to_end() {
    let (mut s_dtl, resp) = init_server_with_opts(LanguageMode::Dtl, SAMPLE_INIT_OPTIONS);
    assert!(resp.get("result").is_some());

    // parseLimits.maxBytes = 20 applies.
    let over = s_dtl.handle_message(&did_open_msg(
        "file:///long.dtl",
        "dtl",
        1,
        "123456789012345678901",
    ));
    let over_json = parse_single_json(&over);
    assert_eq!(
        over_json
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JVal::as_arr)
            .and_then(|a| a.first())
            .and_then(|d| d.get("code"))
            .and_then(JVal::as_str),
        Some("source_too_long")
    );

    // dtlColumns + dtlUseSite (savedFunction allowing outsideService) + hostFunctions + redactValues.
    let ok_host = s_dtl.handle_message(&did_open_msg("file:///ok.dtl", "dtl", 1, "rnd_fn()"));
    let ok_json = parse_single_json(&ok_host);
    assert_eq!(
        ok_json
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JVal::as_arr)
            .map(<[JVal]>::len),
        Some(0)
    );

    let undef = s_dtl.handle_message(&did_open_msg("file:///bad.dtl", "dtl", 1, "secret_var"));
    let undef_json = parse_single_json(&undef);
    let diag = undef_json
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(JVal::as_arr)
        .and_then(|a| a.first())
        .expect("expected undefined_var diagnostic");
    assert_eq!(
        diag.get("code").and_then(JVal::as_str),
        Some("undefined_var")
    );
    assert!(
        !diag
            .get("message")
            .and_then(JVal::as_str)
            .unwrap_or_default()
            .contains("secret_var")
    );
}

#[test]
fn initialization_options_dql_end_to_end() {
    let (mut s_dql, _) = init_server_with_opts(LanguageMode::Dql, SAMPLE_INIT_OPTIONS);
    let text_over = s_dql.handle_message(&did_open_msg(
        "file:///long.dql",
        "dql",
        1,
        "source orders | limit 10 | limit 5 | limit 1",
    ));
    assert_eq!(
        parse_single_json(&text_over)
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JVal::as_arr)
            .and_then(|a| a.first())
            .and_then(|d| d.get("code"))
            .and_then(JVal::as_str),
        Some("LK113")
    );

    // docLimits.maxBytes = 50 applies.
    let doc_over = s_dql.handle_message(&did_open_msg(
        "file:///long.json",
        "json",
        1,
        r#"{"mode":"pipe","from":"orders","pipe":[{"op":"limit","n":5}]}"#,
    ));
    assert_eq!(
        parse_single_json(&doc_over)
            .get("params")
            .and_then(|p| p.get("diagnostics"))
            .and_then(JVal::as_arr)
            .and_then(|a| a.first())
            .and_then(|d| d.get("code"))
            .and_then(JVal::as_str),
        Some("LK113")
    );
}

#[test]
fn read_frame_eof_after_complete_header_line() {
    let raw = b"Content-Length: 5\r\n";
    let mut cursor = io::Cursor::new(raw.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("EOF before blank line must fail");
    assert_eq!(err.kind, RpcErrorKind::UnexpectedEof);
}

#[test]
fn server_json_codec_edge_cases_and_escapes() {
    let mut s = init_server(LanguageMode::Dtl);

    // Escaped forward slash `\/` decodes to `/`.
    let msg = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a\/b.dtl","languageId":"dtl","version":1,"text":"1 + 2"}}}"#;
    let out = s.handle_message(msg);
    let val = parse_single_json(&out);
    assert_eq!(
        val.get("params")
            .and_then(|p| p.get("uri"))
            .and_then(JVal::as_str),
        Some("file:///a/b.dtl")
    );

    let bad_inputs = [
        r#"{"a" 1}"#,
        r#"{"jsonrpc":"2.0","method":"\uD83D\u0041"}"#,
        r#"{"jsonrpc":"2.0","method":"\uD83D"}"#,
        r#"{"jsonrpc":"2.0","method":"\uD83Dx"}"#,
        r#""abc"#,
        r#"{"a":-}"#,
        r#"{"a":1.a}"#,
        r#"{"a":1e+}"#,
        r#"{"a":1e-}"#,
        "[1 2]",
        r#"{"a":1 "b":2}"#,
    ];
    for input in bad_inputs {
        let out = s.handle_message(input);
        assert_rpc_error(&out, -32700, &JVal::Null);
    }

    // Valid signed-exponent floats are parsed cleanly, then rejected as JSON-RPC ids.
    for float_id in ["1e+2", "1e-12"] {
        let req = format!(r#"{{"jsonrpc":"2.0","id":{float_id},"method":"shutdown"}}"#);
        let out = s.handle_message(&req);
        assert_rpc_error(&out, -32600, &JVal::Null);
    }
}

#[test]
fn server_malformed_notifications_and_multi_diagnostics() {
    let mut s = init_server(LanguageMode::Dql);

    // didOpen missing textDocument is ignored silently.
    assert_empty(
        &s.handle_message(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{}}"#),
    );

    // Open a valid document producing two diagnostics at once.
    let multi_text = "source orders -- a | b\n| filter price == null";
    let open_out = s.handle_message(&did_open_msg("file:///m.dql", "dql", 1, multi_text));
    let open_val = parse_single_json(&open_out);
    let diags = open_val
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(JVal::as_arr)
        .expect("diagnostics array");
    assert!(
        diags.len() >= 2,
        "expected at least 2 diagnostics, got: {diags:?}"
    );
    let codes: Vec<&str> = diags
        .iter()
        .filter_map(|d| d.get("code").and_then(JVal::as_str))
        .collect();
    assert!(codes.contains(&"comment_hides_steps"), "codes={codes:?}");
    assert!(codes.contains(&"compared_with_null"), "codes={codes:?}");
    let saved = s.diagnostics("file:///m.dql");

    // didChange missing version or with non-array contentChanges is ignored silently.
    let missing_ver = r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///m.dql"},"contentChanges":[{"text":"source orders"}]}}"#;
    assert_empty(&s.handle_message(missing_ver));
    assert_eq!(s.diagnostics("file:///m.dql"), saved);

    let obj_changes = r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///m.dql","version":2},"contentChanges":{}}}"#;
    assert_empty(&s.handle_message(obj_changes));
    assert_eq!(s.diagnostics("file:///m.dql"), saved);
}

#[test]
fn detect_doc_format_comment_only_and_extensionless_dql() {
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "-- comment\n"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a", "dtl", "   \t\n"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dql, "file:///query", "", ""),
        DocFormat::DqlText
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dql, "file:///query", "unknown", ""),
        DocFormat::DqlText
    );
}

#[test]
fn initialization_options_records_use_sites_and_malformed_fields() {
    let opts = r#"{
        "dtlColumns": [
            { "name": "x", "type": "int" },
            { "name": "empty_rec", "type": { "record": [] } },
            { "name": "rec", "type": { "record": [
                { "name": "a", "type": "int" },
                { "name": "b", "optional": true, "type": "string" }
            ] } }
        ],
        "dtlUseSite": "computedColumn",
        "hostFunctions": [
            { "name": "clk_fn", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "clock", "outsideService": "yes" },
            { "name": "ext_fn", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "stable", "outsideService": true },
            { "name": "bad_takes_non_arr", "minArgs": 0, "maxArgs": 0, "takes": "int", "returns": "int", "stability": "stable" },
            { "name": "bad_takes_ty", "minArgs": 0, "maxArgs": 0, "takes": ["nope"], "returns": "int", "stability": "stable" }
        ]
    }"#;
    let (mut s, _) = init_server_with_opts(LanguageMode::Dtl, opts);

    // Record types (empty and multi-field) are parsed and type-checked.
    assert_empty(&s.open_document("file:///er_ok.dtl", "dtl", 1, "empty_rec"));
    assert_non_empty(&s.open_document("file:///er_bad.dtl", "dtl", 1, "empty_rec.missing"));
    assert_empty(&s.open_document("file:///rec_a.dtl", "dtl", 1, "rec.a + 1"));
    assert_empty(&s.open_document("file:///rec_b.dtl", "dtl", 1, "rec.b"));
    assert_non_empty(&s.open_document("file:///rec_bad.dtl", "dtl", 1, "rec.a + \"x\""));

    // Malformed hostFunctions entries are ignored safely.
    assert_non_empty(&s.open_document("file:///ht1.dtl", "dtl", 1, "bad_takes_non_arr()"));
    assert_non_empty(&s.open_document("file:///ht2.dtl", "dtl", 1, "bad_takes_ty()"));

    // Non-bool outsideService on savedFunction defaults to false (blocks ext_fn).
    let saved_opts = r#"{
        "dtlUseSite": { "savedFunction": { "outsideService": 1 } },
        "hostFunctions": [
            { "name": "ext_fn", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "stable", "outsideService": true }
        ]
    }"#;
    let (mut s_saved, _) = init_server_with_opts(LanguageMode::Dtl, saved_opts);
    assert_non_empty(&s_saved.open_document("file:///ext.dtl", "dtl", 1, "ext_fn()"));

    // Exercise every string dtlUseSite variant plus an unknown string.
    let site_cases = [
        ("filter", "x + 1", Some("not_a_condition")),
        ("computedColumn", "x + 1", None),
        ("storedColumn", "clk_fn()", Some("not_stable")),
        ("check", "x + 1", Some("not_a_condition")),
        ("bound", "x > 0", None),
        ("index", "clk_fn()", Some("not_stable")),
        ("accessRule", "x == 1", None),
        ("backgroundJob", "clk_fn()", None),
        ("bogus", "x + 1", None),
    ];
    for (site, expr, expected_code) in site_cases {
        let site_opts = format!(
            r#"{{
                "dtlColumns": [{{ "name": "x", "type": "int" }}],
                "dtlUseSite": "{site}",
                "hostFunctions": [
                    {{ "name": "clk_fn", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "clock", "outsideService": false }}
                ]
            }}"#
        );
        let (mut s_site, _) = init_server_with_opts(LanguageMode::Dtl, &site_opts);
        let diags = s_site.open_document("file:///site.dtl", "dtl", 1, expr);
        assert_eq!(
            diags.first().and_then(|d| d.code.as_deref()),
            expected_code,
            "site={site}, expr={expr}, diags={diags:?}"
        );
    }
}

#[test]
fn diagnostics_too_deep_redacted_and_dtl_check_suggestion() {
    let mut s = Server::new(
        LanguageMode::Dtl,
        WorkspaceContext {
            redact_values: true,
            ..WorkspaceContext::default()
        },
    );
    let deep = format!("{}{}", "(".repeat(260), ")".repeat(260));
    let deep_diags = s.open_document("file:///deep.dtl", "dtl", 1, &deep);
    let deep_diag = first_diag(&deep_diags);
    assert_eq!(deep_diag.code.as_deref(), Some("too_deep"));
    assert_eq!(deep_diag.message, "expression nesting exceeds limit");

    let sugg_ctx = WorkspaceContext {
        dtl_columns: vec![ColumnSpec {
            name: "count".to_string(),
            ty: DtlType::Int,
        }],
        dtl_use_site: Some(UseSite::ComputedColumn),
        ..WorkspaceContext::default()
    };
    let mut s_sugg = Server::new(LanguageMode::Dtl, sugg_ctx.clone());
    let diags = s_sugg.open_document("file:///typo.dtl", "dtl", 1, "cont");
    let diag = first_diag(&diags);
    assert_eq!(diag.code.as_deref(), Some("undefined_var"));
    assert!(
        diag.message.contains("count"),
        "expected suggestion mentioning 'count', got: {}",
        diag.message
    );

    s_sugg.set_context(WorkspaceContext {
        redact_values: true,
        ..sugg_ctx
    });
    let redacted_diags = s_sugg.diagnostics("file:///typo.dtl");
    let redacted = first_diag(&redacted_diags);
    assert_eq!(redacted.code.as_deref(), Some("undefined_var"));
    assert!(
        !redacted.message.contains("count") && !redacted.message.contains("cont"),
        "expected names scrubbed, got: {}",
        redacted.message
    );
}

struct BodyFailingReader {
    head: &'static [u8],
    pos: usize,
}

impl Read for BodyFailingReader {
    fn read(&mut self, _out: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "body read failed"))
    }
}

impl BufRead for BodyFailingReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos < self.head.len() {
            return Ok(&self.head[self.pos..]);
        }
        Err(io::Error::new(ErrorKind::BrokenPipe, "body read failed"))
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.head.len());
    }
}

#[test]
fn read_frame_body_io_error_and_closed_stdout() {
    let mut reader = BodyFailingReader {
        head: b"Content-Length: 5\r\n\r\nab",
        pos: 0,
    };
    let err = read_frame(&mut reader, 0).expect_err("mid-body I/O error must fail");
    assert_eq!(err.kind, RpcErrorKind::Io);

    let exe = std::env::current_exe().expect("current_exe");
    let mut child = Command::new(exe)
        .args(["--exact", "run_stdio_child_entry", "--nocapture"])
        .env(STDIO_CHILD_ENV, "dql-ready")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child test binary");

    let mut stderr_reader = io::BufReader::new(child.stderr.take().expect("stderr pipe"));
    let mut ready_line = String::new();
    let mut ready = false;
    while stderr_reader
        .read_line(&mut ready_line)
        .expect("read stderr")
        > 0
    {
        if ready_line.trim() == "CHILD_READY" {
            ready = true;
            break;
        }
        ready_line.clear();
    }
    assert!(ready, "child did not emit CHILD_READY before blocking");

    drop(child.stdout.take());
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&frame_bytes(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        let _ = stdin.flush();
    }
    let mut rest_stderr = String::new();
    stderr_reader
        .read_to_string(&mut rest_stderr)
        .expect("read remaining stderr");
    let status = child.wait().expect("wait child");
    assert!(
        rest_stderr.contains("CHILD_RESULT=ERR:Io:"),
        "expected Io error on closed stdout, status={status:?}, stderr={rest_stderr}"
    );
}

#[test]
fn server_json_codec_literals_unicode_and_control_escaping() {
    let mut s = init_server(LanguageMode::Dtl);

    let bad_inputs = [
        "tru",
        "fals",
        "nul",
        r#""\u12""#,
        "\"\\uaéé\"",
        r#""\"#,
        r#""\uZZZZ""#,
        r#""\uD83D\uZZZZ""#,
        r#""\uDC00""#,
        r#"{"a":1,"b" 2}"#,
    ];
    for input in bad_inputs {
        let out = s.handle_message(input);
        assert_rpc_error(&out, -32700, &JVal::Null);
    }

    // Control characters below 0x20 are emitted as \uXXXX escapes in outbound JSON.
    let msg = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a\u0001b.dtl","languageId":"dtl","version":1,"text":"1 + 2"}}}"#;
    let out = s.handle_message(msg);
    assert_eq!(out.len(), 1);
    assert!(
        out[0].contains(r#""uri":"file:///a\u0001b.dtl""#),
        "expected control char escaped in outbound JSON, got: {}",
        out[0]
    );
}

#[test]
fn server_missing_and_negative_position_params() {
    let mut s = init_server(LanguageMode::Dql);
    let bad_calls = [
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/semanticTokens/full"}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"character":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":-1,"character":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0,"character":"x"}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///u.dql"},"position":{"line":0,"character":-1}}}"#,
    ];
    for msg in bad_calls {
        let out = s.handle_message(msg);
        assert_rpc_error(&out, -32602, &JVal::Int(10));
    }
}

#[test]
fn initialization_options_malformed_specs_and_limits_fall_back_safely() {
    let opts = r#"{
        "tables": [
            { "name": 123 }
        ],
        "dtlColumns": [
            {},
            { "name": 123, "type": "int" },
            { "name": "no_ty" },
            { "name": "bad_obj", "type": { "record": "nope" } },
            { "name": "bad_rec1", "type": { "record": [{}] } },
            { "name": "bad_rec2", "type": { "record": [{ "name": 1, "type": "int" }] } },
            { "name": "bad_rec3", "type": { "record": [{ "name": "f" }] } },
            { "name": "bad_rec4", "type": { "record": [{ "name": "a", "type": "int" }, {}] } },
            { "name": "ok_col", "type": "int" }
        ],
        "dtlUseSite": { "other": 1 },
        "hostFunctions": [
            {},
            { "name": 123, "stability": "stable" },
            { "name": "f1" },
            { "name": "f2", "stability": 1 },
            { "name": "f3", "stability": "stable" },
            { "name": "f4", "stability": "stable", "minArgs": "x" },
            { "name": "f5", "stability": "stable", "minArgs": 0, "maxArgs": "x" },
            { "name": "f6", "stability": "stable", "minArgs": 0, "maxArgs": null },
            { "name": "f7", "stability": "stable", "minArgs": 0, "maxArgs": 0, "takes": [] },
            { "name": "f8", "stability": "stable", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "nope" }
        ],
        "maxMessageBytes": "bad",
        "parseLimits": { "maxBytes": "bad", "maxDepth": 8, "maxTextDepth": 4 },
        "textLimits": { "maxBytes": "bad", "maxPipeDepth": 4, "maxConditionDepth": 8 },
        "docLimits": { "maxBytes": "bad", "maxYamlExpandedBytes": 64, "maxDocDepth": 8 },
        "planLimits": { "maxSteps": "bad", "maxPipeDepth": 4, "maxConditionDepth": 8 }
    }"#;
    let (mut s_dtl, _) = init_server_with_opts(LanguageMode::Dtl, opts);
    // Invalid dtlUseSite object leaves standalone mode active; valid parse falls back to default limits.
    assert_empty(&s_dtl.open_document("file:///ok.dtl", "dtl", 1, "ok_col + 1"));
    assert_non_empty(&s_dtl.open_document("file:///f8.dtl", "dtl", 1, "f8()"));

    // Exercise remaining missing/invalid limit fields.
    let partial_limits = [
        r#"{"parseLimits":{"maxDepth":8,"maxTextDepth":4}}"#,
        r#"{"parseLimits":{"maxBytes":100,"maxTextDepth":4}}"#,
        r#"{"parseLimits":{"maxBytes":100,"maxDepth":"x","maxTextDepth":4}}"#,
        r#"{"parseLimits":{"maxBytes":100,"maxDepth":8}}"#,
        r#"{"parseLimits":{"maxBytes":100,"maxDepth":8,"maxTextDepth":"x"}}"#,
        r#"{"textLimits":{"maxPipeDepth":4,"maxConditionDepth":8}}"#,
        r#"{"textLimits":{"maxBytes":100,"maxConditionDepth":8}}"#,
        r#"{"textLimits":{"maxBytes":100,"maxPipeDepth":"x","maxConditionDepth":8}}"#,
        r#"{"textLimits":{"maxBytes":100,"maxPipeDepth":4}}"#,
        r#"{"textLimits":{"maxBytes":100,"maxPipeDepth":4,"maxConditionDepth":"x"}}"#,
        r#"{"docLimits":{"maxYamlExpandedBytes":64,"maxDocDepth":8}}"#,
        r#"{"docLimits":{"maxBytes":100,"maxDocDepth":8}}"#,
        r#"{"docLimits":{"maxBytes":100,"maxYamlExpandedBytes":"x","maxDocDepth":8}}"#,
        r#"{"docLimits":{"maxBytes":100,"maxYamlExpandedBytes":64}}"#,
        r#"{"docLimits":{"maxBytes":100,"maxYamlExpandedBytes":64,"maxDocDepth":"x"}}"#,
        r#"{"planLimits":{"maxPipeDepth":4,"maxConditionDepth":8}}"#,
        r#"{"planLimits":{"maxSteps":5,"maxConditionDepth":8}}"#,
        r#"{"planLimits":{"maxSteps":5,"maxPipeDepth":"x","maxConditionDepth":8}}"#,
        r#"{"planLimits":{"maxSteps":5,"maxPipeDepth":4}}"#,
        r#"{"planLimits":{"maxSteps":5,"maxPipeDepth":4,"maxConditionDepth":"x"}}"#,
    ];
    for limit_opt in partial_limits {
        let (mut s_dql, _) = init_server_with_opts(LanguageMode::Dql, limit_opt);
        assert_empty(&s_dql.open_document("file:///q.dql", "dql", 1, "source orders | limit 5"));
    }
}

#[test]
fn server_json_rejects_plus_in_unicode_escape() {
    let mut s = init_server(LanguageMode::Dtl);
    let cases = [
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///\u+041.dtl","languageId":"dtl","version":1,"text":"1 + 2"}}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"\u+041"}"#,
    ];
    for input in cases {
        let out = s.handle_message(input);
        assert_rpc_error(&out, -32700, &JVal::Null);
    }
}

#[test]
fn server_json_rejects_duplicate_object_keys() {
    let mut s = init_server(LanguageMode::Dql);
    let cases = [
        r#"{"jsonrpc":"2.0","id":true,"id":2,"method":"unknown/x"}"#,
        r#"{"jsonrpc":"2.0","method":"exit","id":3,"method":"shutdown"}"#,
        r#"{"jsonrpc":"1.0","jsonrpc":"2.0","id":4,"method":"unknown/x"}"#,
        r#"{"a":1,"a":2}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"unknown/x","params":{"k":1,"k":2}}"#,
    ];
    for input in cases {
        let out = s.handle_message(input);
        assert_rpc_error(&out, -32700, &JVal::Null);
    }
    assert_eq!(s.exit_code(), None);
    let probe = s.handle_message(r#"{"jsonrpc":"2.0","id":6,"method":"unknown/x"}"#);
    assert_rpc_error(&probe, -32601, &JVal::Int(6));
}

#[test]
fn detect_doc_format_stops_line_comment_at_cr() {
    let src = "-- comment\rfn f() -> int: 1";
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a.dtl", "dtl", src),
        DocFormat::DtlFile
    );
    let mut s = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    assert_empty(&s.open_document("file:///a.dtl", "dtl", 1, src));
}

#[test]
fn detect_doc_format_scans_unicode_identifiers() {
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a.dtl",
            "dtl",
            "type T = record { a: int }\nfn f() -> int: 1"
        ),
        DocFormat::DtlFile
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a.dtl", "dtl", "typeé"),
        DocFormat::DtlExpr
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a.dtl", "dtl", "fné + 1"),
        DocFormat::DtlExpr
    );
}

#[test]
fn server_json_accepts_integers_outside_i64() {
    let mut s = init_server(LanguageMode::Dql);
    let in_params = s.handle_message(
        r#"{"jsonrpc":"2.0","id":2,"method":"unknown/x","params":{"n":9223372036854775808}}"#,
    );
    assert_rpc_error(&in_params, -32601, &JVal::Int(2));

    let pos_overflow_id =
        s.handle_message(r#"{"jsonrpc":"2.0","id":9223372036854775808,"method":"shutdown"}"#);
    assert_rpc_error(&pos_overflow_id, -32600, &JVal::Null);

    let neg_overflow_id =
        s.handle_message(r#"{"jsonrpc":"2.0","id":-9223372036854775809,"method":"shutdown"}"#);
    assert_rpc_error(&neg_overflow_id, -32600, &JVal::Null);
}

#[test]
fn read_frame_rejects_non_token_names_and_control_or_non_ascii_values() {
    let valid =
        b"X-Tab: a\tb\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: 2\r\n\r\n{}";
    let mut ok_cursor = io::Cursor::new(valid.as_slice());
    assert_eq!(read_frame(&mut ok_cursor, 0), Ok(Some("{}".to_string())));

    let cases = [
        b"X-\x00Bad: ok\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        b"X-Ok: a\x00b\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        b"X-Ok: a\x7fb\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        "X-é: 1\r\nContent-Length: 2\r\n\r\n{}".as_bytes(),
        "X-Ok: é\r\nContent-Length: 2\r\n\r\n{}".as_bytes(),
    ];
    for bytes in cases {
        let mut cursor = io::Cursor::new(bytes);
        let err = read_frame(&mut cursor, 0).expect_err("invalid header must fail");
        assert_eq!(err.kind, RpcErrorKind::InvalidHeader, "input: {bytes:?}");
    }
}

#[test]
fn write_frame_rejects_empty_payload() {
    let mut buf = Vec::new();
    let err = write_frame(&mut buf, "").expect_err("empty payload must fail");
    assert_eq!(err.kind, RpcErrorKind::Protocol);
    assert_empty(&buf);
}

#[test]
fn server_exit_latches_exit_code() {
    let mut s = init_server(LanguageMode::Dtl);
    assert_empty(&s.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(s.exit_code(), Some(1));
    let sd = s.handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#);
    assert_rpc_error(&sd, -32600, &JVal::Int(2));
    assert_empty(&s.handle_message(&did_open_msg("file:///after.dtl", "dtl", 1, "1 @")));
    assert_empty(&s.diagnostics("file:///after.dtl"));
    assert_empty(&s.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(s.exit_code(), Some(1));

    let mut pre = Server::new(LanguageMode::Dtl, WorkspaceContext::default());
    assert_empty(&pre.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(pre.exit_code(), Some(1));
    let init = pre.handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
    assert_rpc_error(&init, -32600, &JVal::Int(1));
    assert_empty(&pre.handle_message(r#"{"jsonrpc":"2.0","method":"exit"}"#));
    assert_eq!(pre.exit_code(), Some(1));
}

// ---------------------------------------------------------------------------
// 5. Targeted edge-case tests for framing, codec, format detection, and schema
// ---------------------------------------------------------------------------

struct TwoChunkReader {
    data: Vec<u8>,
    split: usize,
    pos: usize,
}

impl Read for TwoChunkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let end = if self.pos < self.split {
            self.split
        } else {
            self.data.len()
        };
        let n = out.len().min(end.saturating_sub(self.pos));
        out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl BufRead for TwoChunkReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let end = if self.pos < self.split {
            self.split
        } else {
            self.data.len()
        };
        Ok(&self.data[self.pos..end])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.data.len());
    }
}

#[test]
fn read_frame_rejects_stray_cr_in_header_before_value_and_utf8_checks() {
    let stray_cr = b"X-Bad: a\rb\r\nContent-Length: 2\r\n\r\n{}";
    let mut cursor = io::Cursor::new(stray_cr.as_slice());
    let err = read_frame(&mut cursor, 0).expect_err("stray CR in header must fail");
    assert_eq!(err.kind, RpcErrorKind::InvalidHeader);
    assert!(
        err.message.contains("CRLF"),
        "expected CRLF rejection from header line check, got: {}",
        err.message
    );

    let stray_cr_non_utf8 = b"X-Bad: \xff\r\r\nContent-Length: 2\r\n\r\n{}";
    let mut cursor2 = io::Cursor::new(stray_cr_non_utf8.as_slice());
    let err2 = read_frame(&mut cursor2, 0).expect_err("stray CR with non-UTF-8 must fail");
    assert_eq!(err2.kind, RpcErrorKind::InvalidHeader);
}

#[test]
fn read_frame_accepts_isize_max_header_then_enforces_max_bytes() {
    let raw = format!("Content-Length: {}\r\n\r\n", isize::MAX);
    let mut cursor = io::Cursor::new(raw.as_bytes());
    let err = read_frame(&mut cursor, 1).expect_err("isize::MAX must exceed max_bytes=1");
    assert_eq!(err.kind, RpcErrorKind::PayloadTooLarge);
}

#[test]
fn read_frame_pipelined_frames_split_mid_body() {
    let first = r#"{"a":1234}"#;
    let second = r#"{"b":5678}"#;
    assert_eq!(first.len(), 10);
    assert_eq!(second.len(), 10);

    let mut raw = frame_bytes(first);
    let first_frame_len = raw.len();
    raw.extend_from_slice(&frame_bytes(second));

    // Split 5 bytes into the first body so chunk 2 carries both the rest of frame 1 and frame 2.
    let split = first_frame_len - 5;
    let mut reader = TwoChunkReader {
        data: raw,
        split,
        pos: 0,
    };
    assert_eq!(read_frame(&mut reader, 0), Ok(Some(first.to_string())));
    assert_eq!(read_frame(&mut reader, 0), Ok(Some(second.to_string())));
    assert_eq!(read_frame(&mut reader, 0), Ok(None));
}

#[test]
fn server_deep_object_stack_safety_on_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .name("lsp-deep-obj-1mib".to_string())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = 12_000usize;
            let mut nested_obj = String::with_capacity(depth * 6 + 1);
            for _ in 0..depth {
                nested_obj.push_str(r#"{"a":"#);
            }
            nested_obj.push('1');
            for _ in 0..depth {
                nested_obj.push('}');
            }
            let mut s = Server::new(LanguageMode::Dql, WorkspaceContext::default());
            let init_msg = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"initializationOptions":{nested_obj}}}}}"#
            );
            let out = s.handle_message(&init_msg);
            assert_eq!(out.len(), 1);
        })
        .expect("spawn 1 MiB stack thread");
    handle.join().expect("1 MiB stack thread must not overflow");
}

#[test]
fn server_json_decodes_lowercase_hex_escapes() {
    let mut s = init_server(LanguageMode::Dtl);
    let msg = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///\u0061\u006a\u006f.dtl","languageId":"dtl","version":1,"text":"1 + 2"}}}"#;
    let out = s.handle_message(msg);
    let val = parse_single_json(&out);
    assert_eq!(
        val.get("params")
            .and_then(|p| p.get("uri"))
            .and_then(JVal::as_str),
        Some("file:///ajo.dtl")
    );
}

#[test]
fn server_json_does_not_escape_ascii_space() {
    let mut s = init_server(LanguageMode::Dtl);
    let out = s.handle_message(&did_open_msg("file:///a b.dtl", "dtl", 1, "1 + 2"));
    assert_eq!(out.len(), 1);
    assert!(
        out[0].contains(r#""uri":"file:///a b.dtl""#),
        "expected literal space in outbound JSON, got: {}",
        out[0]
    );
    assert!(
        !out[0].contains(r"\u0020"),
        "ASCII space must not be escaped, got: {}",
        out[0]
    );
}

#[test]
fn detect_doc_format_dtl_comment_and_ident_offsets() {
    // 5 leading spaces before "--\nfn": i *= 2 jumps from 5 to 10, past "\nfn".
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a.dtl",
            "dtl",
            "     --\nfn f() -> int: 1"
        ),
        DocFormat::DtlFile
    );
    // Line comment with no trailing newline stops cleanly at EOF.
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a.dtl",
            "dtl",
            "-- comment with no newline"
        ),
        DocFormat::DtlExpr
    );
    // 4 leading spaces before outer "{-": inner "{-" at index 7 jumps to 14 with i *= 2, skipping "-}".
    assert_eq!(
        detect_doc_format(
            LanguageMode::Dtl,
            "file:///a.dtl",
            "dtl",
            "    {- {- -} -} fn f() -> int: 1"
        ),
        DocFormat::DtlFile
    );
    // 3 leading spaces before 2-byte UTF-8 letter: i *= 2 jumps from 3 to 6, past len 5.
    assert_eq!(
        detect_doc_format(LanguageMode::Dtl, "file:///a.dtl", "dtl", "   \u{00e9}"),
        DocFormat::DtlExpr
    );
}

#[test]
fn detect_doc_format_dql_language_id_overrides_extension() {
    assert_eq!(
        detect_doc_format(LanguageMode::Dql, "file:///query.json", "dql", ""),
        DocFormat::DqlText
    );
    assert_eq!(
        detect_doc_format(LanguageMode::Dql, "file:///query.yaml", "dql-text", ""),
        DocFormat::DqlText
    );
}

#[test]
fn initialization_options_parses_all_primitive_dtl_column_types() {
    let opts = r#"{
        "dtlUseSite": "computedColumn",
        "dtlColumns": [
            { "name": "col_any", "type": "any" },
            { "name": "col_null", "type": "null" },
            { "name": "col_bool", "type": "bool" },
            { "name": "col_float", "type": "float" },
            { "name": "col_decimal", "type": "decimal" },
            { "name": "col_date", "type": "date" },
            { "name": "col_timestamp", "type": "timestamp" },
            { "name": "col_object", "type": "object" },
            { "name": "col_json", "type": "json" },
            { "name": "col_function", "type": "function" }
        ]
    }"#;
    let (mut s, _) = init_server_with_opts(LanguageMode::Dtl, opts);
    for col in [
        "col_any",
        "col_null",
        "col_bool",
        "col_float",
        "col_decimal",
        "col_date",
        "col_timestamp",
        "col_object",
        "col_json",
        "col_function",
    ] {
        let uri = format!("file:///{col}.dtl");
        let diags = s.open_document(&uri, "dtl", 1, col);
        assert_empty(&diags);
    }
}

#[test]
fn initialization_options_use_sites_and_stable_host_function() {
    let cases = [
        ("bound", "now()", "not_stable"),
        ("accessRule", "1", "not_a_condition"),
        ("backgroundJob", "unknown_var", "undefined_var"),
    ];
    for (site, expr, expected_code) in cases {
        let opts = format!(r#"{{"dtlUseSite":"{site}"}}"#);
        let (mut s, _) = init_server_with_opts(LanguageMode::Dtl, &opts);
        let diags = s.open_document("file:///site.dtl", "dtl", 1, expr);
        assert_eq!(
            first_diag(&diags).code.as_deref(),
            Some(expected_code),
            "site={site}, expr={expr}, diags={diags:?}"
        );
    }

    let stable_opts = r#"{
        "dtlUseSite": "index",
        "hostFunctions": [
            { "name": "my_stable", "minArgs": 0, "maxArgs": 0, "takes": [], "returns": "int", "stability": "stable", "outsideService": false }
        ]
    }"#;
    let (mut s, _) = init_server_with_opts(LanguageMode::Dtl, stable_opts);
    assert_empty(&s.open_document("file:///stable.dtl", "dtl", 1, "my_stable()"));
}

#[test]
fn initialization_options_plan_limits_enforced_with_default_text_limits() {
    let opts = r#"{
        "planLimits": { "maxSteps": 2, "maxPipeDepth": 8, "maxConditionDepth": 64 }
    }"#;
    let (mut s, _) = init_server_with_opts(LanguageMode::Dql, opts);
    let diags = s.open_document(
        "file:///plan.dql",
        "dql",
        1,
        "source orders | limit 10 | limit 5 | limit 1",
    );
    assert_eq!(first_diag(&diags).code.as_deref(), Some("LK161"));
}
