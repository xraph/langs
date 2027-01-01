//! Pure in-memory Go-vs-Rust DQL comparison, classification, redaction, and formatting engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use dql_lang::{
    Condition, DocLimits, Literal, Operand, OrderTarget, ParamOr, Plan, ProjectSpec, SelectItem,
    Step, TestOp, TextOp, UnknownKeyPolicy, WarningKind, read_json, write_json,
};

/// Default relative float tolerance matching `spec/dql.md` and brief `2.17`.
pub const FLOAT_TOLERANCE: f64 = 1e-9;

/// Default maximum JSON nesting depth accepted by the local JSON codec.
pub const MAX_JSON_DEPTH: usize = 128;

const REDACTED: &str = "<redacted>";

/// Error returned when parsing or validating a JSON value or Go oracle response line.
///
/// Messages never include raw data values (`Q43`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffError {
    /// Static human-readable description without raw data values.
    pub message: String,
}

fn diff_err(message: &'static str) -> DiffError {
    DiffError {
        message: message.to_string(),
    }
}

/// Owned JSON value tree for the local pure-std codec used by `diff`.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    /// JSON `null`.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// Exact signed 64-bit integer.
    Int(i64),
    /// Finite IEEE 754 floating-point number.
    Float(f64),
    /// UTF-8 JSON string.
    String(String),
    /// Ordered JSON array.
    Array(Vec<JsonValue>),
    /// Key-sorted JSON object.
    Object(BTreeMap<String, JsonValue>),
}

/// Error payload carried by a Go oracle response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoError {
    /// Machine-readable error kind.
    pub kind: String,
    /// Optional location descriptor.
    pub at: Option<String>,
    /// Optional raw error message (redacted when `redact_values` is `true`).
    pub message: Option<String>,
}

/// Execution outcome reported by Go (`in_memory` or `through_sql`).
#[derive(Clone, Debug, PartialEq)]
pub struct GoRunResult {
    /// Whether execution succeeded.
    pub ok: bool,
    /// Returned rows as column maps, when present.
    pub rows: Option<Vec<BTreeMap<String, JsonValue>>>,
    /// Returned column names, when present.
    pub columns: Option<Vec<String>>,
    /// Execution error details, when present.
    pub error: Option<GoError>,
}

/// Decoded `schema_version: 1` JSONL response line from the Go oracle.
#[derive(Clone, Debug, PartialEq)]
pub struct GoResponse {
    /// Whether Go parsed the query.
    pub parse_ok: bool,
    /// Go's plan document JSON object, when present.
    pub doc: Option<BTreeMap<String, JsonValue>>,
    /// Go's canonical formatted text, when present.
    pub standard_text: Option<String>,
    /// Go's parse error, when present.
    pub parse_error: Option<GoError>,
    /// Go's warning names.
    pub warnings: Vec<String>,
    /// Go's in-memory execution outcome, when run.
    pub in_memory: Option<GoRunResult>,
    /// Go's SQL-backed execution outcome, when run.
    pub through_sql: Option<GoRunResult>,
}

/// Execution outcome produced by Rust (`dql-run`).
#[derive(Clone, Debug, PartialEq)]
pub struct RustRunResult {
    /// Whether execution succeeded.
    pub ok: bool,
    /// Returned rows as column maps, when present.
    pub rows: Option<Vec<BTreeMap<String, JsonValue>>>,
    /// Returned column names, when present.
    pub columns: Option<Vec<String>>,
    /// Error kind name, when failed.
    pub error_kind: Option<String>,
}

/// Parse and optional execution outcome produced by Rust (`dql-lang` / `dql-run`).
#[derive(Clone, Debug, PartialEq)]
pub struct RustOutcome {
    /// Whether Rust parsed the query.
    pub parse_ok: bool,
    /// Parsed Rust `Plan`, when parsing succeeded.
    pub plan: Option<Plan>,
    /// Parse error kind name, when parsing failed.
    pub parse_error_kind: Option<String>,
    /// Rust warning kinds collected during parsing/checking.
    pub warnings: Vec<WarningKind>,
    /// Optional execution outcome (`None` in parse-only mode).
    pub run: Option<RustRunResult>,
}

/// Metadata and input for one saved query under comparison.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryInput {
    /// Query identifier.
    pub name: String,
    /// Original query source text or document.
    pub query: String,
    /// Optional caller parameters (redacted when `redact_values` is `true`).
    pub params: BTreeMap<String, JsonValue>,
    /// Optional inline `given` values (redacted when `redact_values` is `true`).
    pub given: BTreeMap<String, JsonValue>,
    /// Optional tenant identifier (redacted when `redact_values` is `true`).
    pub tenant: Option<String>,
    /// When `true`, row comparison ignores row ordering.
    pub unordered: bool,
}

/// Options controlling comparison and `Q43` redaction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiffOptions {
    /// Scrub `params`, `given`, `tenant`, row cell values, Go error messages, and query literals (`Q43`).
    pub redact_values: bool,
    /// Relative float tolerance (default `1e-9`).
    pub float_tolerance: f64,
    /// Treat known diffs and Rust-only warnings as strict failures in exit-code summaries.
    pub strict: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffOptions {
    /// Safe defaults: `redact_values: true`, `float_tolerance: 1e-9`, `strict: false`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            redact_values: true,
            float_tolerance: FLOAT_TOLERANCE,
            strict: false,
        }
    }
}

/// Narrow classification of a difference between Go and Rust.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffKind {
    /// Identical outcomes.
    Match,
    /// Known `Q1` difference (3VL empty-value conditions between Go in-memory and SQL).
    KnownQ1,
    /// Known `Q2` difference (one of the 14 Go planner-fusion bugs).
    KnownQ2,
    /// Known `Q44` difference (`LIKE` / `ILIKE` with backslash escape).
    KnownQ44,
    /// Unexpected difference requiring investigation.
    Unexpected,
}

impl DiffKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Match => "match",
            Self::KnownQ1 => "known_q1",
            Self::KnownQ2 => "known_q2",
            Self::KnownQ44 => "known_q44",
            Self::Unexpected => "unexpected",
        }
    }
}

/// Row comparison outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct RowDiff {
    /// Whether the compared row sets matched under the configured tolerance and ordering.
    pub matched: bool,
    /// First mismatch index (or row count mismatch marker).
    pub first_mismatch: Option<usize>,
    /// Static reason string (never includes raw cell values).
    pub reason: Option<String>,
    /// Optional redacted sample of the differing expected row.
    pub expected_sample: Option<BTreeMap<String, JsonValue>>,
    /// Optional redacted sample of the differing actual row.
    pub actual_sample: Option<BTreeMap<String, JsonValue>>,
}

/// Full comparison result for a single query.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryComparison {
    /// Query name.
    pub name: String,
    /// Redacted or raw query snippet depending on `DiffOptions::redact_values`.
    pub query: String,
    /// Redacted or raw caller parameters.
    pub params: BTreeMap<String, JsonValue>,
    /// Redacted or raw inline `given` parameters.
    pub given: BTreeMap<String, JsonValue>,
    /// Redacted or raw tenant identifier.
    pub tenant: Option<String>,
    /// Whether Go and Rust agreed on parse acceptance.
    pub parse_match: bool,
    /// Redacted or raw Go parse error message, if any.
    pub go_parse_error_message: Option<String>,
    /// Redacted or raw Go runtime error message, if any.
    pub go_run_error_message: Option<String>,
    /// Rust warning names.
    pub rust_warnings: Vec<String>,
    /// Whether normalized plans matched (`None` if either side did not parse).
    pub meaning_match: Option<bool>,
    /// Row diff against Go `in_memory` (`None` if not run).
    pub in_memory_diff: Option<RowDiff>,
    /// Row diff against Go `through_sql` (`None` if not run).
    pub through_sql_diff: Option<RowDiff>,
    /// Narrow classification of the query comparison.
    pub classification: DiffKind,
}

/// Aggregate comparison report across a batch of saved queries.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffReport {
    /// Whether `redact_values` was active when generating the report.
    pub redacted: bool,
    /// Whether `strict` mode was active.
    pub strict: bool,
    /// Total queries compared.
    pub total: usize,
    /// Queries matching across all dimensions.
    pub matched: usize,
    /// Queries classified as known diffs (`Q1`, `Q2`, `Q44`).
    pub known_diffs: usize,
    /// Queries classified as unexpected diffs.
    pub unexpected_diffs: usize,
    /// Per-query comparison results.
    pub queries: Vec<QueryComparison>,
}

enum JsonFrame {
    Arr(Vec<JsonValue>),
    Obj {
        map: BTreeMap<String, JsonValue>,
        pending_key: String,
    },
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_hex4(input: &str, pos: &mut usize) -> Result<u16, DiffError> {
    let val = input
        .get(*pos..*pos + 4)
        .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|s| u16::from_str_radix(s, 16).ok())
        .ok_or_else(|| diff_err("invalid unicode escape"))?;
    *pos += 4;
    Ok(val)
}

fn push_utf16_unit(
    input: &str,
    pos: &mut usize,
    code: u16,
    out: &mut String,
) -> Result<(), DiffError> {
    if (0xD800..=0xDBFF).contains(&code) {
        if input.get(*pos..*pos + 2) != Some("\\u") {
            return Err(diff_err("lone high surrogate in string"));
        }
        *pos += 2;
        let lo = parse_hex4(input, pos)?;
        if !(0xDC00..=0xDFFF).contains(&lo) {
            return Err(diff_err("invalid low surrogate in string"));
        }
        let full = 0x10000 + ((u32::from(code - 0xD800) << 10) | u32::from(lo - 0xDC00));
        out.extend(char::from_u32(full));
        Ok(())
    } else if (0xDC00..=0xDFFF).contains(&code) {
        Err(diff_err("lone low surrogate in string"))
    } else {
        out.extend(char::from_u32(u32::from(code)));
        Ok(())
    }
}

fn parse_json_string(input: &str, pos: &mut usize) -> Result<String, DiffError> {
    let bytes = input.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err(diff_err("expected quoted string"));
    }
    *pos += 1;
    let mut out = String::new();
    while let Some(ch) = input[*pos..].chars().next() {
        if ch == '"' {
            *pos += 1;
            return Ok(out);
        }
        if (ch as u32) < 0x20 {
            return Err(diff_err("unescaped control character in string"));
        }
        if ch == '\\' {
            *pos += 1;
            let esc = *bytes
                .get(*pos)
                .ok_or_else(|| diff_err("truncated escape sequence"))?;
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0c'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let code = parse_hex4(input, pos)?;
                    push_utf16_unit(input, pos, code, &mut out)?;
                }
                _ => return Err(diff_err("invalid escape sequence in string")),
            }
        } else {
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err(diff_err("unterminated string"))
}

fn parse_json_number(input: &str, pos: &mut usize) -> Result<JsonValue, DiffError> {
    let bytes = input.as_bytes();
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos).copied() {
        Some(b'0') => {
            *pos += 1;
            if bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                return Err(diff_err("leading zero in JSON number"));
            }
        }
        Some(b'1'..=b'9') => {
            while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                *pos += 1;
            }
        }
        _ => return Err(diff_err("invalid JSON number")),
    }
    let mut is_float = false;
    if bytes.get(*pos) == Some(&b'.') {
        is_float = true;
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err(diff_err("missing fractional digits in JSON number"));
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        is_float = true;
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err(diff_err("missing exponent digits in JSON number"));
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    let raw = &input[start..*pos];
    if is_float {
        let num = raw.parse::<f64>().unwrap_or(f64::INFINITY);
        if !num.is_finite() {
            return Err(diff_err("floating-point number out of range"));
        }
        Ok(JsonValue::Float(num))
    } else {
        raw.parse::<i64>()
            .map(JsonValue::Int)
            .map_err(|_| diff_err("integer outside signed 64-bit range"))
    }
}

fn parse_scalar(input: &str, pos: &mut usize, b: u8) -> Result<JsonValue, DiffError> {
    match b {
        b'"' => parse_json_string(input, pos).map(JsonValue::String),
        b't' if input[*pos..].starts_with("true") => {
            *pos += 4;
            Ok(JsonValue::Bool(true))
        }
        b'f' if input[*pos..].starts_with("false") => {
            *pos += 5;
            Ok(JsonValue::Bool(false))
        }
        b'n' if input[*pos..].starts_with("null") => {
            *pos += 4;
            Ok(JsonValue::Null)
        }
        b'-' | b'0'..=b'9' => parse_json_number(input, pos),
        _ => Err(diff_err("unexpected token in JSON")),
    }
}

fn parse_object_key(
    input: &str,
    pos: &mut usize,
    map: &BTreeMap<String, JsonValue>,
) -> Result<String, DiffError> {
    let key = parse_json_string(input, pos)?;
    if map.contains_key(&key) {
        return Err(diff_err("duplicate object key in JSON"));
    }
    skip_ws(input.as_bytes(), pos);
    if input.as_bytes().get(*pos) != Some(&b':') {
        return Err(diff_err("expected colon after JSON object key"));
    }
    *pos += 1;
    Ok(key)
}

fn open_json_value(
    input: &str,
    pos: &mut usize,
    frames: &mut Vec<JsonFrame>,
    max_depth: usize,
) -> Result<Option<JsonValue>, DiffError> {
    let bytes = input.as_bytes();
    skip_ws(bytes, pos);
    let b = *bytes
        .get(*pos)
        .ok_or_else(|| diff_err("unexpected end of JSON"))?;
    match b {
        b'[' => {
            if frames.len() >= max_depth {
                return Err(diff_err("JSON nesting depth limit exceeded"));
            }
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b']') {
                *pos += 1;
                Ok(Some(JsonValue::Array(Vec::new())))
            } else {
                frames.push(JsonFrame::Arr(Vec::new()));
                Ok(None)
            }
        }
        b'{' => {
            if frames.len() >= max_depth {
                return Err(diff_err("JSON nesting depth limit exceeded"));
            }
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b'}') {
                *pos += 1;
                Ok(Some(JsonValue::Object(BTreeMap::new())))
            } else {
                let map = BTreeMap::new();
                let key = parse_object_key(input, pos, &map)?;
                frames.push(JsonFrame::Obj {
                    map,
                    pending_key: key,
                });
                Ok(None)
            }
        }
        _ => parse_scalar(input, pos, b).map(Some),
    }
}

/// Parses a single strict JSON value iteratively with nesting depth cap `max_depth`.
///
/// Rejects trailing tokens, duplicate object keys, invalid escapes, unescaped
/// control characters, lone UTF-16 surrogates, non-finite numbers, and depth overflow.
pub fn parse_json(input: &str, max_depth: usize) -> Result<JsonValue, DiffError> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut frames: Vec<JsonFrame> = Vec::new();
    loop {
        let Some(mut finished) = open_json_value(input, &mut pos, &mut frames, max_depth)? else {
            continue;
        };
        loop {
            let Some(mut top) = frames.pop() else {
                skip_ws(bytes, &mut pos);
                if pos != bytes.len() {
                    return Err(diff_err("unexpected trailing content in JSON"));
                }
                return Ok(finished);
            };
            match &mut top {
                JsonFrame::Arr(items) => items.push(finished),
                JsonFrame::Obj { map, pending_key } => {
                    map.insert(std::mem::take(pending_key), finished);
                }
            }
            skip_ws(bytes, &mut pos);
            let next = *bytes
                .get(pos)
                .ok_or_else(|| diff_err("unexpected end of JSON container"))?;
            if next == b',' {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if let JsonFrame::Obj { map, pending_key } = &mut top {
                    *pending_key = parse_object_key(input, &mut pos, map)?;
                }
                frames.push(top);
                break;
            }
            finished = match top {
                JsonFrame::Arr(items) => {
                    if next != b']' {
                        return Err(diff_err("expected closing bracket in JSON array"));
                    }
                    pos += 1;
                    JsonValue::Array(items)
                }
                JsonFrame::Obj { map, .. } => {
                    if next != b'}' {
                        return Err(diff_err("expected closing brace in JSON object"));
                    }
                    pos += 1;
                    JsonValue::Object(map)
                }
            };
        }
    }
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

fn format_json_float(out: &mut String, num: f64) {
    if num == 0.0 && num.is_sign_negative() {
        out.push_str("-0.0");
        return;
    }
    let start = out.len();
    let _ = write!(out, "{num}");
    let written = &out[start..];
    if !written.contains('.') && !written.contains('e') && !written.contains('E') {
        out.push_str(".0");
    }
}

enum FmtItem<'a> {
    Value(&'a JsonValue),
    Object(&'a BTreeMap<String, JsonValue>),
    Raw(&'static str),
    Key(&'a str),
}

fn format_from_stack(mut stack: Vec<FmtItem<'_>>) -> String {
    let mut out = String::new();
    while let Some(item) = stack.pop() {
        match item {
            FmtItem::Raw(s) => out.push_str(s),
            FmtItem::Key(k) => {
                write_json_str(&mut out, k);
                out.push(':');
            }
            FmtItem::Object(map) => {
                out.push('{');
                stack.push(FmtItem::Raw("}"));
                for (idx, (k, child)) in map.iter().enumerate().rev() {
                    stack.push(FmtItem::Value(child));
                    stack.push(FmtItem::Key(k.as_str()));
                    if idx > 0 {
                        stack.push(FmtItem::Raw(","));
                    }
                }
            }
            FmtItem::Value(val) => match val {
                JsonValue::Null => out.push_str("null"),
                JsonValue::Bool(true) => out.push_str("true"),
                JsonValue::Bool(false) => out.push_str("false"),
                JsonValue::Int(n) => {
                    let _ = write!(out, "{n}");
                }
                JsonValue::Float(f) => format_json_float(&mut out, *f),
                JsonValue::String(s) => write_json_str(&mut out, s),
                JsonValue::Array(items) => {
                    out.push('[');
                    stack.push(FmtItem::Raw("]"));
                    for (idx, child) in items.iter().enumerate().rev() {
                        stack.push(FmtItem::Value(child));
                        if idx > 0 {
                            stack.push(FmtItem::Raw(","));
                        }
                    }
                }
                JsonValue::Object(map) => stack.push(FmtItem::Object(map)),
            },
        }
    }
    out
}

/// Formats a `JsonValue` as deterministic compact JSON iteratively.
#[must_use]
pub fn format_json(value: &JsonValue) -> String {
    format_from_stack(vec![FmtItem::Value(value)])
}

fn take_required(map: &mut BTreeMap<String, JsonValue>, key: &str) -> Result<JsonValue, DiffError> {
    map.remove(key)
        .ok_or_else(|| diff_err("missing required field in Go response"))
}

fn expect_bool(val: &JsonValue, msg: &'static str) -> Result<bool, DiffError> {
    let JsonValue::Bool(b) = *val else {
        return Err(diff_err(msg));
    };
    Ok(b)
}

fn expect_opt_string(val: JsonValue, msg: &'static str) -> Result<Option<String>, DiffError> {
    match val {
        JsonValue::Null => Ok(None),
        JsonValue::String(s) => Ok(Some(s)),
        _ => Err(diff_err(msg)),
    }
}

fn expect_opt_object(
    val: JsonValue,
    msg: &'static str,
) -> Result<Option<BTreeMap<String, JsonValue>>, DiffError> {
    match val {
        JsonValue::Null => Ok(None),
        JsonValue::Object(m) => Ok(Some(m)),
        _ => Err(diff_err(msg)),
    }
}

fn parse_opt_string(
    map: &mut BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<Option<String>, DiffError> {
    match map.remove(key) {
        None => Ok(None),
        Some(val) => expect_opt_string(val, "expected string or null in Go response"),
    }
}

fn parse_go_error(mut map: BTreeMap<String, JsonValue>) -> Result<GoError, DiffError> {
    let JsonValue::String(kind) = take_required(&mut map, "kind")? else {
        return Err(diff_err("expected string kind in Go error"));
    };
    let at = parse_opt_string(&mut map, "at")?;
    let message = parse_opt_string(&mut map, "message")?;
    Ok(GoError { kind, at, message })
}

fn parse_go_run_result(mut map: BTreeMap<String, JsonValue>) -> Result<GoRunResult, DiffError> {
    let ok = expect_bool(
        &take_required(&mut map, "ok")?,
        "expected bool ok in Go run result",
    )?;
    let rows = match take_required(&mut map, "rows")? {
        JsonValue::Null => None,
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let JsonValue::Object(row) = item else {
                    return Err(diff_err("expected object row in Go run result"));
                };
                out.push(row);
            }
            Some(out)
        }
        _ => return Err(diff_err("expected array or null rows in Go run result")),
    };
    let columns = match take_required(&mut map, "columns")? {
        JsonValue::Null => None,
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let JsonValue::String(col) = item else {
                    return Err(diff_err("expected string column in Go run result"));
                };
                out.push(col);
            }
            Some(out)
        }
        _ => return Err(diff_err("expected array or null columns in Go run result")),
    };
    let error = expect_opt_object(
        take_required(&mut map, "error")?,
        "expected object or null error in Go run result",
    )?
    .map(parse_go_error)
    .transpose()?;
    Ok(GoRunResult {
        ok,
        rows,
        columns,
        error,
    })
}

/// Parses and strictly validates one `schema_version: 1` Go oracle response JSONL line.
pub fn parse_go_response_line(line: &str) -> Result<GoResponse, DiffError> {
    let JsonValue::Object(mut map) = parse_json(line, MAX_JSON_DEPTH)? else {
        return Err(diff_err("expected JSON object for Go response line"));
    };
    if take_required(&mut map, "schema_version")? != JsonValue::Int(1) {
        return Err(diff_err("expected schema_version 1"));
    }
    let parse_ok = expect_bool(
        &take_required(&mut map, "parse_ok")?,
        "expected bool parse_ok in Go response",
    )?;
    let doc = expect_opt_object(
        take_required(&mut map, "doc")?,
        "expected object or null doc in Go response",
    )?;
    let standard_text = expect_opt_string(
        take_required(&mut map, "standard_text")?,
        "expected string or null standard_text",
    )?;
    let parse_error = expect_opt_object(
        take_required(&mut map, "parse_error")?,
        "expected object or null parse_error",
    )?
    .map(parse_go_error)
    .transpose()?;
    let JsonValue::Array(raw_warnings) = take_required(&mut map, "warnings")? else {
        return Err(diff_err("expected array warnings in Go response"));
    };
    let mut warnings = Vec::with_capacity(raw_warnings.len());
    for item in raw_warnings {
        match item {
            JsonValue::String(s) => warnings.push(s),
            JsonValue::Object(mut wm) => {
                let Some(JsonValue::String(kind)) = wm.remove("kind") else {
                    return Err(diff_err("expected string kind in Go warning object"));
                };
                warnings.push(kind);
            }
            _ => return Err(diff_err("expected string or object in Go warnings")),
        }
    }
    let in_memory = expect_opt_object(
        take_required(&mut map, "in_memory")?,
        "expected object or null run result in Go response",
    )?
    .map(parse_go_run_result)
    .transpose()?;
    let through_sql = expect_opt_object(
        take_required(&mut map, "through_sql")?,
        "expected object or null run result in Go response",
    )?
    .map(parse_go_run_result)
    .transpose()?;
    if !map.is_empty() {
        return Err(diff_err("unexpected top-level field in Go response"));
    }
    Ok(GoResponse {
        parse_ok,
        doc,
        standard_text,
        parse_error,
        warnings,
        in_memory,
        through_sql,
    })
}

/// Compares a Go plan document (decoded with `dql_lang::read_json` and `UnknownKeyPolicy::Error`)
/// against a Rust `Plan` after calling `Plan::normalize()` and `dql_lang::write_json` on both.
pub fn compare_plan(
    go_doc: &BTreeMap<String, JsonValue>,
    rust_plan: &Plan,
) -> Result<bool, DiffError> {
    let go_json = format_from_stack(vec![FmtItem::Object(go_doc)]);
    let go_read = read_json(&go_json, &DocLimits::CRATE, UnknownKeyPolicy::Error)
        .map_err(|_| diff_err("invalid Go plan document"))?;
    let go_norm = write_json(&go_read.plan.normalize());
    let rust_norm = write_json(&rust_plan.normalize());
    let (Ok(g), Ok(r)) = (go_norm, rust_norm) else {
        return Err(diff_err("failed to format normalized plan"));
    };
    Ok(g == r)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpecialFloat {
    Nan,
    PosInf,
    NegInf,
}

enum TagScalar {
    Int(Option<i64>),
    Float(Option<SpecialFloat>),
    DateTime(Option<(i128, u32)>),
    NotTagged,
}

fn parse_fixed_u32(bytes: &[u8], start: usize, len: usize) -> Option<u32> {
    let slice = bytes.get(start..start + len)?;
    let mut val = 0u32;
    for &b in slice {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Some(val)
}

fn days_in_month(year: i64, month: u32) -> Option<u32> {
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap { 29 } else { 28 }),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_rfc3339_instant(s: &str) -> Option<(i128, u32)> {
    let bytes = s.as_bytes();
    let year = i64::from(parse_fixed_u32(bytes, 0, 4)?);
    if bytes.get(4) != Some(&b'-') {
        return None;
    }
    let month = parse_fixed_u32(bytes, 5, 2)?;
    if bytes.get(7) != Some(&b'-') {
        return None;
    }
    let day = parse_fixed_u32(bytes, 8, 2)?;
    let max_day = days_in_month(year, month)?;
    if day < 1 || day > max_day {
        return None;
    }
    if !matches!(bytes.get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    let hour = parse_fixed_u32(bytes, 11, 2)?;
    if bytes.get(13) != Some(&b':') {
        return None;
    }
    let minute = parse_fixed_u32(bytes, 14, 2)?;
    if bytes.get(16) != Some(&b':') {
        return None;
    }
    let second = parse_fixed_u32(bytes, 17, 2)?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let mut pos = 19usize;
    let mut nanos = 0u32;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let mut scale = 100_000_000u32;
        let frac_start = pos;
        while let Some(&b) = bytes.get(pos) {
            if !b.is_ascii_digit() {
                break;
            }
            if scale == 0 {
                return None;
            }
            nanos += u32::from(b - b'0') * scale;
            scale /= 10;
            pos += 1;
        }
        if pos == frac_start {
            return None;
        }
    }

    let offset_secs = match bytes.get(pos) {
        Some(b'Z' | b'z') => {
            pos += 1;
            0i64
        }
        Some(sign @ (b'+' | b'-')) => {
            pos += 1;
            let oh = parse_fixed_u32(bytes, pos, 2)?;
            if bytes.get(pos + 2) != Some(&b':') {
                return None;
            }
            let om = parse_fixed_u32(bytes, pos + 3, 2)?;
            if oh > 23 || om > 59 {
                return None;
            }
            pos += 5;
            let abs = i64::from(oh) * 3_600 + i64::from(om) * 60;
            if *sign == b'-' { -abs } else { abs }
        }
        _ => return None,
    };
    if pos != bytes.len() {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let secs = i128::from(days) * 86_400
        + i128::from(hour) * 3_600
        + i128::from(minute) * 60
        + i128::from(second)
        - i128::from(offset_secs);
    Some((secs, nanos))
}

fn classify_tag(val: &JsonValue) -> TagScalar {
    let JsonValue::Object(map) = val else {
        return TagScalar::NotTagged;
    };
    if map.len() != 1 {
        return TagScalar::NotTagged;
    }
    if let Some(JsonValue::String(s)) = map.get("$int") {
        TagScalar::Int(s.parse::<i64>().ok())
    } else if let Some(JsonValue::String(s)) = map.get("$float") {
        let parsed = match s.as_str() {
            "NaN" => Some(SpecialFloat::Nan),
            "Infinity" => Some(SpecialFloat::PosInf),
            "-Infinity" => Some(SpecialFloat::NegInf),
            _ => None,
        };
        TagScalar::Float(parsed)
    } else if let Some(JsonValue::String(s)) = map.get("$datetime") {
        TagScalar::DateTime(parse_rfc3339_instant(s))
    } else {
        TagScalar::NotTagged
    }
}

enum EqPair<'a> {
    Val(&'a JsonValue, &'a JsonValue),
    Obj(
        &'a BTreeMap<String, JsonValue>,
        &'a BTreeMap<String, JsonValue>,
    ),
}

fn objects_equal(
    left: &BTreeMap<String, JsonValue>,
    right: &BTreeMap<String, JsonValue>,
    tol: f64,
) -> bool {
    let null = JsonValue::Null;
    let mut stack = vec![EqPair::Obj(left, right)];
    while let Some(pair) = stack.pop() {
        match pair {
            EqPair::Obj(xm, ym) => {
                for (k, xv) in xm {
                    let yv = ym.get(k).unwrap_or(&null);
                    stack.push(EqPair::Val(xv, yv));
                }
                for (k, yv) in ym {
                    if !xm.contains_key(k) {
                        stack.push(EqPair::Val(&null, yv));
                    }
                }
            }
            EqPair::Val(a, b) => match (classify_tag(a), classify_tag(b)) {
                (TagScalar::Int(Some(x)), TagScalar::Int(Some(y))) if x == y => {}
                (TagScalar::Int(Some(x)), TagScalar::NotTagged) if matches!(b, JsonValue::Int(y) if *y == x) =>
                    {}
                (TagScalar::NotTagged, TagScalar::Int(Some(y))) if matches!(a, JsonValue::Int(x) if *x == y) =>
                    {}
                (TagScalar::Float(Some(x)), TagScalar::Float(Some(y))) if x == y => {}
                (TagScalar::DateTime(Some(x)), TagScalar::DateTime(Some(y))) if x == y => {}
                (TagScalar::NotTagged, TagScalar::NotTagged) => match (a, b) {
                    (JsonValue::Null, JsonValue::Null) => {}
                    (JsonValue::Bool(x), JsonValue::Bool(y)) if x == y => {}
                    (JsonValue::Int(x), JsonValue::Int(y)) if x == y => {}
                    (JsonValue::Float(x), JsonValue::Float(y))
                        if (x - y).abs() <= tol * 1.0_f64.max(x.abs()).max(y.abs()) => {}
                    (JsonValue::String(x), JsonValue::String(y)) if x == y => {}
                    (JsonValue::Array(xs), JsonValue::Array(ys)) if xs.len() == ys.len() => {
                        for (xv, yv) in xs.iter().zip(ys.iter()) {
                            stack.push(EqPair::Val(xv, yv));
                        }
                    }
                    (JsonValue::Object(xm), JsonValue::Object(ym)) => {
                        stack.push(EqPair::Obj(xm, ym));
                    }
                    _ => return false,
                },
                _ => return false,
            },
        }
    }
    true
}

/// Compares two row lists using `spec/dql.md` tagged JSON and tolerance rules:
/// missing key == `null`, exact `{"$int": "..."}`, `{"$float": "NaN"|"Infinity"|"-Infinity"}`,
/// `-0.0 == 0.0`, `{"$datetime": "..."}` instant equality, and relative float tolerance.
#[must_use]
pub fn compare_rows(
    expected: &[BTreeMap<String, JsonValue>],
    actual: &[BTreeMap<String, JsonValue>],
    unordered: bool,
    options: &DiffOptions,
) -> RowDiff {
    if expected.len() != actual.len() {
        return RowDiff {
            matched: false,
            first_mismatch: Some(expected.len().min(actual.len())),
            reason: Some("row count mismatch".to_string()),
            expected_sample: expected.get(actual.len()).cloned(),
            actual_sample: actual.get(expected.len()).cloned(),
        };
    }

    if unordered {
        let mut used = vec![false; actual.len()];
        for (idx, exp_row) in expected.iter().enumerate() {
            let mut found = false;
            for (act_idx, act_row) in actual.iter().enumerate() {
                if !used[act_idx] && objects_equal(exp_row, act_row, options.float_tolerance) {
                    used[act_idx] = true;
                    found = true;
                    break;
                }
            }
            if !found {
                let fallback_actual = used
                    .iter()
                    .position(|u| !*u)
                    .map(|act_idx| actual[act_idx].clone());
                return RowDiff {
                    matched: false,
                    first_mismatch: Some(idx),
                    reason: Some("unordered row mismatch".to_string()),
                    expected_sample: Some(exp_row.clone()),
                    actual_sample: fallback_actual,
                };
            }
        }
    } else {
        for (idx, (exp_row, act_row)) in expected.iter().zip(actual.iter()).enumerate() {
            if !objects_equal(exp_row, act_row, options.float_tolerance) {
                return RowDiff {
                    matched: false,
                    first_mismatch: Some(idx),
                    reason: Some("row value mismatch".to_string()),
                    expected_sample: Some(exp_row.clone()),
                    actual_sample: Some(act_row.clone()),
                };
            }
        }
    }

    RowDiff {
        matched: true,
        first_mismatch: None,
        reason: None,
        expected_sample: None,
        actual_sample: None,
    }
}

fn any_test_in(mut stack: Vec<&Condition>, predicate: impl Fn(&TestOp, &str) -> bool) -> bool {
    while let Some(cond) = stack.pop() {
        match cond {
            Condition::Test { field, op, .. } => {
                if predicate(op, field.as_str()) {
                    return true;
                }
            }
            Condition::And(items) | Condition::Or(items) => stack.extend(items),
            Condition::Not(inner) => stack.push(inner),
            Condition::Expr(_) => {}
        }
    }
    false
}

fn any_condition_test(plan: &Plan, predicate: impl Fn(&TestOp, &str) -> bool) -> bool {
    let roots = plan
        .pipe
        .iter()
        .filter_map(|stage| match &stage.step {
            Step::Filter { filter } => Some(filter),
            _ => None,
        })
        .collect();
    any_test_in(roots, predicate)
}

fn update_project_cols<'a>(
    items: &'a [SelectItem],
    output_cols: &mut Option<BTreeSet<&'a str>>,
    renamed: &mut BTreeSet<&'a str>,
) {
    renamed.clear();
    if items.is_empty() {
        *output_cols = None;
        return;
    }
    let mut next_cols = BTreeSet::new();
    for item in items {
        match item {
            SelectItem::All { .. } => {
                renamed.clear();
                *output_cols = None;
                return;
            }
            SelectItem::Field { field, alias } => {
                let out = alias.as_deref().unwrap_or(field.as_str());
                next_cols.insert(out);
                if let Some(a) = alias.as_deref()
                    && a != field.as_str()
                {
                    renamed.insert(a);
                }
            }
            SelectItem::Expr { alias, .. } => {
                next_cols.insert(alias.as_str());
            }
        }
    }
    *output_cols = Some(next_cols);
}

fn is_q2_mem_ok_sql_bad(plan: &Plan, go: &GoResponse, rust: &RustOutcome) -> bool {
    let mut limit_count = 0usize;
    let mut skip_count = 0usize;
    let mut sort_count = 0usize;
    let mut seen_limit = false;
    let mut seen_skip = false;
    let mut prev_groupby: Option<&[String]> = None;
    let mut output_cols: Option<BTreeSet<&str>> = None;
    let mut renamed: BTreeSet<&str> = BTreeSet::new();

    for stage in &plan.pipe {
        match &stage.step {
            Step::Limit { .. } => {
                limit_count += 1;
                seen_limit = true;
                prev_groupby = None;
            }
            Step::Skip { .. } => {
                skip_count += 1;
                seen_skip = true;
                prev_groupby = None;
            }
            Step::Sort { by } => {
                sort_count += 1;
                prev_groupby = None;
                if let Some(cols) = &output_cols
                    && by.iter().any(|k| {
                        matches!(&k.target, OrderTarget::Field(f) if !cols.contains(f.as_str()))
                    })
                {
                    return true;
                }
            }
            Step::GroupBy { keys } => {
                prev_groupby = Some(keys.as_slice());
            }
            Step::Aggregate { keys, aggs } => {
                if seen_limit
                    || seen_skip
                    || (!keys.is_empty() && prev_groupby != Some(keys.as_slice()))
                    || keys.iter().any(|k| renamed.contains(k.as_str()))
                    || aggs
                        .iter()
                        .any(|a| a.field.as_deref().is_some_and(|f| renamed.contains(f)))
                {
                    return true;
                }
                prev_groupby = None;
            }
            Step::Project {
                spec: ProjectSpec::Select(items),
            } => {
                prev_groupby = None;
                update_project_cols(items, &mut output_cols, &mut renamed);
            }
            Step::Filter { filter } => {
                prev_groupby = None;
                if any_test_in(vec![filter], |_, field| {
                    renamed.contains(field)
                        || output_cols.as_ref().is_some_and(|c| !c.contains(field))
                }) {
                    return true;
                }
            }
            _ => {
                prev_groupby = None;
            }
        }
    }

    if limit_count >= 2 || skip_count >= 2 || sort_count >= 2 {
        return true;
    }
    if limit_count == 0 {
        let sql_len = go
            .through_sql
            .as_ref()
            .and_then(|r| r.rows.as_ref())
            .map(Vec::len);
        let rust_len = rust
            .run
            .as_ref()
            .and_then(|r| r.rows.as_ref())
            .map(Vec::len);
        return sql_len == Some(100) && rust_len.is_some_and(|n| n > 100);
    }
    false
}

/// Classifies a query comparison narrowly as `Match`, `KnownQ1`, `KnownQ2`, `KnownQ44`, or `Unexpected`.
#[must_use]
pub fn classify_diff(
    plan: Option<&Plan>,
    parse_match: bool,
    meaning_match: Option<bool>,
    go: &GoResponse,
    rust: &RustOutcome,
    in_memory_diff: Option<&RowDiff>,
    through_sql_diff: Option<&RowDiff>,
) -> DiffKind {
    if !parse_match || meaning_match == Some(false) {
        return DiffKind::Unexpected;
    }
    let mem_ok = in_memory_diff.is_none_or(|d| d.matched);
    let sql_ok = through_sql_diff.is_none_or(|d| d.matched);
    if mem_ok && sql_ok {
        return DiffKind::Match;
    }
    let Some(plan) = plan else {
        return DiffKind::Unexpected;
    };

    if !mem_ok && sql_ok {
        if go.in_memory != go.through_sql
            && any_condition_test(plan, |op, _| !matches!(op, TestOp::IsNull { .. }))
        {
            return DiffKind::KnownQ1;
        }
        if plan.pipe.iter().any(|s| {
            matches!(
                s.step,
                Step::Limit {
                    n: ParamOr::Value(0)
                }
            )
        }) {
            return DiffKind::KnownQ2;
        }
    } else if mem_ok && !sql_ok {
        if is_q2_mem_ok_sql_bad(plan, go, rust) {
            return DiffKind::KnownQ2;
        }
        if any_condition_test(plan, |op, _| {
            matches!(
                op,
                TestOp::Text(
                    TextOp::Like | TextOp::NotLike | TextOp::ILike | TextOp::NotILike,
                    Operand::Literal(Literal::Text(pat)),
                ) if pat.contains('\\')
            )
        }) {
            return DiffKind::KnownQ44;
        }
    } else if plan.pipe.iter().enumerate().any(|(idx, stage)| {
        idx > 0
            && matches!(
                &stage.step,
                Step::Sheet { formulas, .. } if formulas.iter().any(|f| f.reduce)
            )
    }) {
        return DiffKind::KnownQ2;
    }

    DiffKind::Unexpected
}

fn consume_quoted_end(query: &str, bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut pos = start + 1;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'\\' {
            pos += 1;
            for c in query[pos..].chars().take(1) {
                pos += c.len_utf8();
            }
            continue;
        }
        if b == quote {
            return pos + 1;
        }
        for c in query[pos..].chars().take(1) {
            pos += c.len_utf8();
        }
    }
    bytes.len()
}

fn consume_number_end(bytes: &[u8], start: usize) -> usize {
    let mut pos = start;
    if bytes.get(pos) == Some(&b'-') {
        pos += 1;
    }
    while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
        pos += 1;
    }
    if bytes.get(pos) == Some(&b'.') && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit) {
        pos += 1;
        while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
    }
    if matches!(bytes.get(pos), Some(b'e' | b'E')) {
        let mut exp = pos + 1;
        if matches!(bytes.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
            pos = exp;
            while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
                pos += 1;
            }
        }
    }
    pos
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Scrubs literal values inside a DQL or JSON query snippet for `Q43` redaction.
#[must_use]
pub fn redact_query_snippet(query: &str) -> String {
    let bytes = query.as_bytes();
    let mut out = String::with_capacity(query.len());
    let mut pos = 0usize;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'\'' {
            pos = consume_quoted_end(query, bytes, pos, b'\'');
            out.push('\'');
            out.push_str(REDACTED);
            out.push('\'');
        } else if b == b'"' {
            let end = consume_quoted_end(query, bytes, pos, b'"');
            let mut look = end;
            skip_ws(bytes, &mut look);
            if bytes.get(look) == Some(&b':') {
                out.push_str(&query[pos..end]);
            } else {
                out.push('"');
                out.push_str(REDACTED);
                out.push('"');
            }
            pos = end;
        } else if (b.is_ascii_digit()
            || (b == b'-' && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)))
            && (pos == 0 || !is_ident_byte(bytes[pos - 1]))
        {
            let end = consume_number_end(bytes, pos);
            if bytes.get(end).is_some_and(|&nb| is_ident_byte(nb)) {
                out.push_str(&query[pos..end]);
            } else {
                out.push_str(REDACTED);
            }
            pos = end;
        } else {
            for c in query[pos..].chars().take(1) {
                out.push(c);
                pos += c.len_utf8();
            }
        }
    }
    out
}

fn redact_json_value(root: &JsonValue) -> JsonValue {
    enum Work<'a> {
        Enter(&'a JsonValue),
        BuildArr(usize),
        BuildObj(Vec<String>),
    }
    let mut work = vec![Work::Enter(root)];
    let mut results: Vec<JsonValue> = Vec::new();
    while let Some(item) = work.pop() {
        match item {
            Work::Enter(val) => match val {
                JsonValue::Null => results.push(JsonValue::Null),
                JsonValue::Bool(_)
                | JsonValue::Int(_)
                | JsonValue::Float(_)
                | JsonValue::String(_) => {
                    results.push(JsonValue::String(REDACTED.to_string()));
                }
                JsonValue::Array(items) => {
                    work.push(Work::BuildArr(items.len()));
                    for child in items.iter().rev() {
                        work.push(Work::Enter(child));
                    }
                }
                JsonValue::Object(map) => {
                    let keys: Vec<String> = map.keys().cloned().collect();
                    work.push(Work::BuildObj(keys));
                    for child in map.values().rev() {
                        work.push(Work::Enter(child));
                    }
                }
            },
            Work::BuildArr(count) => {
                let start = results.len() - count;
                let items = results.split_off(start);
                results.push(JsonValue::Array(items));
            }
            Work::BuildObj(keys) => {
                let start = results.len() - keys.len();
                let vals = results.split_off(start);
                let map = keys.into_iter().zip(vals).collect();
                results.push(JsonValue::Object(map));
            }
        }
    }
    results.pop().unwrap_or(JsonValue::Null)
}

fn redact_map(map: &BTreeMap<String, JsonValue>) -> BTreeMap<String, JsonValue> {
    map.iter()
        .map(|(k, v)| (k.clone(), redact_json_value(v)))
        .collect()
}

fn redact_row_diff(diff: &mut RowDiff) {
    diff.expected_sample = diff.expected_sample.as_ref().map(redact_map);
    diff.actual_sample = diff.actual_sample.as_ref().map(redact_map);
}

/// Compares one query's Go oracle response against its Rust outcome and applies `options` redaction.
#[must_use]
pub fn compare_query(
    input: &QueryInput,
    go: &GoResponse,
    rust: &RustOutcome,
    options: &DiffOptions,
) -> QueryComparison {
    let parse_match = go.parse_ok == rust.parse_ok;
    let meaning_match = match (&go.doc, &rust.plan) {
        (Some(go_doc), Some(rust_plan)) => Some(compare_plan(go_doc, rust_plan).unwrap_or(false)),
        _ => None,
    };
    let rust_rows = rust.run.as_ref().and_then(|r| r.rows.as_deref());
    let mut in_memory_diff = go
        .in_memory
        .as_ref()
        .and_then(|r| r.rows.as_deref())
        .zip(rust_rows)
        .map(|(exp, act)| compare_rows(exp, act, input.unordered, options));
    let mut through_sql_diff = go
        .through_sql
        .as_ref()
        .and_then(|r| r.rows.as_deref())
        .zip(rust_rows)
        .map(|(exp, act)| compare_rows(exp, act, input.unordered, options));
    let classification = classify_diff(
        rust.plan.as_ref(),
        parse_match,
        meaning_match,
        go,
        rust,
        in_memory_diff.as_ref(),
        through_sql_diff.as_ref(),
    );

    let go_parse_raw = go.parse_error.as_ref().and_then(|e| e.message.as_deref());
    let go_run_raw = go
        .in_memory
        .as_ref()
        .and_then(|r| r.error.as_ref())
        .and_then(|e| e.message.as_deref())
        .or_else(|| {
            go.through_sql
                .as_ref()
                .and_then(|r| r.error.as_ref())
                .and_then(|e| e.message.as_deref())
        });

    let (query, params, given, tenant, go_parse_error_message, go_run_error_message) =
        if options.redact_values {
            if let Some(diff) = &mut in_memory_diff {
                redact_row_diff(diff);
            }
            if let Some(diff) = &mut through_sql_diff {
                redact_row_diff(diff);
            }
            (
                redact_query_snippet(&input.query),
                redact_map(&input.params),
                redact_map(&input.given),
                input.tenant.as_ref().map(|_| REDACTED.to_string()),
                go_parse_raw.map(|_| REDACTED.to_string()),
                go_run_raw.map(|_| REDACTED.to_string()),
            )
        } else {
            (
                input.query.clone(),
                input.params.clone(),
                input.given.clone(),
                input.tenant.clone(),
                go_parse_raw.map(str::to_string),
                go_run_raw.map(str::to_string),
            )
        };

    QueryComparison {
        name: input.name.clone(),
        query,
        params,
        given,
        tenant,
        parse_match,
        go_parse_error_message,
        go_run_error_message,
        rust_warnings: rust.warnings.iter().map(|w| w.name().to_string()).collect(),
        meaning_match,
        in_memory_diff,
        through_sql_diff,
        classification,
    }
}

/// Builds an aggregate `DiffReport` from individual query comparisons.
#[must_use]
pub fn build_report(queries: Vec<QueryComparison>, options: &DiffOptions) -> DiffReport {
    let mut matched = 0usize;
    let mut known_diffs = 0usize;
    let mut unexpected_diffs = 0usize;
    for q in &queries {
        match q.classification {
            DiffKind::Match => matched += 1,
            DiffKind::KnownQ1 | DiffKind::KnownQ2 | DiffKind::KnownQ44 => known_diffs += 1,
            DiffKind::Unexpected => unexpected_diffs += 1,
        }
    }
    DiffReport {
        redacted: options.redact_values,
        strict: options.strict,
        total: queries.len(),
        matched,
        known_diffs,
        unexpected_diffs,
        queries,
    }
}

/// Formats a `DiffReport` as human-readable redacted text.
#[must_use]
pub fn format_report_text(report: &DiffReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "redacted={} strict={} total={} matched={} known_diffs={} unexpected_diffs={}",
        report.redacted,
        report.strict,
        report.total,
        report.matched,
        report.known_diffs,
        report.unexpected_diffs
    );
    for q in &report.queries {
        let _ = writeln!(
            out,
            "- {}: {} parse_match={}",
            q.name,
            q.classification.name(),
            q.parse_match
        );
    }
    out
}

fn usize_to_json(n: usize) -> JsonValue {
    JsonValue::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

fn opt_str_to_json(opt: Option<&str>) -> JsonValue {
    opt.map_or(JsonValue::Null, |s| JsonValue::String(s.to_string()))
}

fn row_diff_to_json(diff: &RowDiff) -> JsonValue {
    JsonValue::Object(BTreeMap::from([
        ("matched".to_string(), JsonValue::Bool(diff.matched)),
        (
            "first_mismatch".to_string(),
            diff.first_mismatch.map_or(JsonValue::Null, usize_to_json),
        ),
        (
            "reason".to_string(),
            opt_str_to_json(diff.reason.as_deref()),
        ),
        (
            "expected_sample".to_string(),
            diff.expected_sample
                .clone()
                .map_or(JsonValue::Null, JsonValue::Object),
        ),
        (
            "actual_sample".to_string(),
            diff.actual_sample
                .clone()
                .map_or(JsonValue::Null, JsonValue::Object),
        ),
    ]))
}

/// Formats a `DiffReport` as deterministic compact JSON.
#[must_use]
pub fn format_report_json(report: &DiffReport) -> String {
    let queries = report
        .queries
        .iter()
        .map(|q| {
            JsonValue::Object(BTreeMap::from([
                ("name".to_string(), JsonValue::String(q.name.clone())),
                ("query".to_string(), JsonValue::String(q.query.clone())),
                ("params".to_string(), JsonValue::Object(q.params.clone())),
                ("given".to_string(), JsonValue::Object(q.given.clone())),
                ("tenant".to_string(), opt_str_to_json(q.tenant.as_deref())),
                ("parse_match".to_string(), JsonValue::Bool(q.parse_match)),
                (
                    "go_parse_error_message".to_string(),
                    opt_str_to_json(q.go_parse_error_message.as_deref()),
                ),
                (
                    "go_run_error_message".to_string(),
                    opt_str_to_json(q.go_run_error_message.as_deref()),
                ),
                (
                    "rust_warnings".to_string(),
                    JsonValue::Array(
                        q.rust_warnings
                            .iter()
                            .map(|w| JsonValue::String(w.clone()))
                            .collect(),
                    ),
                ),
                (
                    "meaning_match".to_string(),
                    q.meaning_match.map_or(JsonValue::Null, JsonValue::Bool),
                ),
                (
                    "in_memory_diff".to_string(),
                    q.in_memory_diff
                        .as_ref()
                        .map_or(JsonValue::Null, row_diff_to_json),
                ),
                (
                    "through_sql_diff".to_string(),
                    q.through_sql_diff
                        .as_ref()
                        .map_or(JsonValue::Null, row_diff_to_json),
                ),
                (
                    "classification".to_string(),
                    JsonValue::String(q.classification.name().to_string()),
                ),
            ]))
        })
        .collect();

    format_json(&JsonValue::Object(BTreeMap::from([
        ("redacted".to_string(), JsonValue::Bool(report.redacted)),
        ("strict".to_string(), JsonValue::Bool(report.strict)),
        ("total".to_string(), usize_to_json(report.total)),
        ("matched".to_string(), usize_to_json(report.matched)),
        ("known_diffs".to_string(), usize_to_json(report.known_diffs)),
        (
            "unexpected_diffs".to_string(),
            usize_to_json(report.unexpected_diffs),
        ),
        ("queries".to_string(), JsonValue::Array(queries)),
    ])))
}
