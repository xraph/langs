//! Pure in-memory Go-vs-Rust DQL comparison, classification, redaction, and formatting engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use dql_lang::{
    CompareOp, Condition, DocLimits, InList, Literal, Operand, OrderTarget, ParamOr, Plan,
    ProjectSpec, SelectItem, Step, TestOp, TextOp, UnknownKeyPolicy, WarningKind, read_json,
    write_json,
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
        JsonValue::Object(map) => {
            let taken = std::mem::take(map);
            for (_, child) in taken {
                stack.push(child);
            }
        }
        JsonValue::Null
        | JsonValue::Bool(_)
        | JsonValue::Int(_)
        | JsonValue::Float(_)
        | JsonValue::String(_) => {}
    }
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
    /// Scalar values are scrubbed while field, parameter, and object keys remain visible.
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
    if num.is_nan() {
        out.push_str(r#"{"$float":"NaN"}"#);
        return;
    }
    if num.is_infinite() {
        out.push_str(if num.is_sign_negative() {
            r#"{"$float":"-Infinity"}"#
        } else {
            r#"{"$float":"Infinity"}"#
        });
        return;
    }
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

fn take_string(mut val: JsonValue) -> Option<String> {
    if let JsonValue::String(s) = &mut val {
        Some(std::mem::take(s))
    } else {
        None
    }
}

fn take_array(mut val: JsonValue) -> Option<Vec<JsonValue>> {
    if let JsonValue::Array(items) = &mut val {
        Some(std::mem::take(items))
    } else {
        None
    }
}

fn take_object(mut val: JsonValue) -> Option<BTreeMap<String, JsonValue>> {
    if let JsonValue::Object(map) = &mut val {
        Some(std::mem::take(map))
    } else {
        None
    }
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
        other => take_string(other).map(Some).ok_or_else(|| diff_err(msg)),
    }
}

fn expect_opt_object(
    val: JsonValue,
    msg: &'static str,
) -> Result<Option<BTreeMap<String, JsonValue>>, DiffError> {
    match val {
        JsonValue::Null => Ok(None),
        other => take_object(other).map(Some).ok_or_else(|| diff_err(msg)),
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
    let kind = take_string(take_required(&mut map, "kind")?)
        .ok_or_else(|| diff_err("expected string kind in Go error"))?;
    let at = parse_opt_string(&mut map, "at")?;
    let message = parse_opt_string(&mut map, "message")?;
    if !map.is_empty() {
        return Err(diff_err("unexpected field in Go error"));
    }
    Ok(GoError { kind, at, message })
}

fn parse_go_run_result(mut map: BTreeMap<String, JsonValue>) -> Result<GoRunResult, DiffError> {
    let ok = expect_bool(
        &take_required(&mut map, "ok")?,
        "expected bool ok in Go run result",
    )?;
    let rows = match take_required(&mut map, "rows")? {
        JsonValue::Null => None,
        other => {
            let items = take_array(other)
                .ok_or_else(|| diff_err("expected array or null rows in Go run result"))?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(
                    take_object(item)
                        .ok_or_else(|| diff_err("expected object row in Go run result"))?,
                );
            }
            Some(out)
        }
    };
    let columns = match take_required(&mut map, "columns")? {
        JsonValue::Null => None,
        other => {
            let items = take_array(other)
                .ok_or_else(|| diff_err("expected array or null columns in Go run result"))?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(
                    take_string(item)
                        .ok_or_else(|| diff_err("expected string column in Go run result"))?,
                );
            }
            Some(out)
        }
    };
    let error = expect_opt_object(
        take_required(&mut map, "error")?,
        "expected object or null error in Go run result",
    )?
    .map(parse_go_error)
    .transpose()?;
    if !map.is_empty() {
        return Err(diff_err("unexpected field in Go run result"));
    }
    Ok(GoRunResult {
        ok,
        rows,
        columns,
        error,
    })
}

/// Parses and strictly validates one `schema_version: 1` Go oracle response JSONL line.
pub fn parse_go_response_line(line: &str) -> Result<GoResponse, DiffError> {
    let mut map = take_object(parse_json(line, MAX_JSON_DEPTH)?)
        .ok_or_else(|| diff_err("expected JSON object for Go response line"))?;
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
    let raw_warnings = take_array(take_required(&mut map, "warnings")?)
        .ok_or_else(|| diff_err("expected array warnings in Go response"))?;
    let mut warnings = Vec::with_capacity(raw_warnings.len());
    for mut item in raw_warnings {
        match &mut item {
            JsonValue::String(s) => warnings.push(std::mem::take(s)),
            JsonValue::Object(wm) => {
                let Some(kind) = wm.remove("kind").and_then(take_string) else {
                    return Err(diff_err("expected string kind in Go warning object"));
                };
                if !wm.is_empty() {
                    return Err(diff_err("unexpected field in Go warning object"));
                }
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
                        if tol.is_finite()
                            && tol >= 0.0
                            && (x - y).abs() <= tol * 1.0_f64.max(x.abs()).max(y.abs()) => {}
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

fn matched_row_diff() -> RowDiff {
    RowDiff {
        matched: true,
        first_mismatch: None,
        reason: None,
        expected_sample: None,
        actual_sample: None,
    }
}

fn unmatched_diff(
    first_mismatch: Option<usize>,
    reason: &'static str,
    expected_sample: Option<BTreeMap<String, JsonValue>>,
    actual_sample: Option<BTreeMap<String, JsonValue>>,
) -> RowDiff {
    RowDiff {
        matched: false,
        first_mismatch,
        reason: Some(reason.to_string()),
        expected_sample,
        actual_sample,
    }
}

enum SkelItem<'a> {
    Val(&'a JsonValue),
    Obj(&'a BTreeMap<String, JsonValue>),
    Raw(&'static str),
    Key(&'a str),
}

fn row_skeleton(row: &BTreeMap<String, JsonValue>) -> String {
    let mut out = String::new();
    let mut stack = vec![SkelItem::Obj(row)];
    while let Some(item) = stack.pop() {
        match item {
            SkelItem::Raw(s) => out.push_str(s),
            SkelItem::Key(k) => {
                write_json_str(&mut out, k);
                out.push(':');
            }
            SkelItem::Obj(map) => {
                out.push('{');
                stack.push(SkelItem::Raw("}"));
                let non_null: Vec<(&String, &JsonValue)> = map
                    .iter()
                    .filter(|(_, v)| !matches!(v, JsonValue::Null))
                    .collect();
                for (idx, (k, child)) in non_null.into_iter().enumerate().rev() {
                    stack.push(SkelItem::Val(child));
                    stack.push(SkelItem::Key(k.as_str()));
                    if idx > 0 {
                        stack.push(SkelItem::Raw(","));
                    }
                }
            }
            SkelItem::Val(val) => match classify_tag(val) {
                TagScalar::Int(Some(x)) => {
                    let _ = write!(out, "$i:{x}");
                }
                TagScalar::Float(Some(SpecialFloat::Nan)) => out.push_str("$sf:NaN"),
                TagScalar::Float(Some(SpecialFloat::PosInf)) => out.push_str("$sf:Inf"),
                TagScalar::Float(Some(SpecialFloat::NegInf)) => out.push_str("$sf:-Inf"),
                TagScalar::DateTime(Some((secs, nanos))) => {
                    let _ = write!(out, "$dt:{secs}.{nanos}");
                }
                TagScalar::Int(None) | TagScalar::Float(None) | TagScalar::DateTime(None) => {
                    out.push_str("$bad");
                }
                TagScalar::NotTagged => match val {
                    JsonValue::Null => out.push('n'),
                    JsonValue::Bool(true) => out.push_str("b:t"),
                    JsonValue::Bool(false) => out.push_str("b:f"),
                    JsonValue::Int(x) => {
                        let _ = write!(out, "$i:{x}");
                    }
                    JsonValue::Float(_) => out.push_str("$flt"),
                    JsonValue::String(s) => write_json_str(&mut out, s),
                    JsonValue::Array(items) => {
                        out.push('[');
                        stack.push(SkelItem::Raw("]"));
                        for (idx, child) in items.iter().enumerate().rev() {
                            stack.push(SkelItem::Val(child));
                            if idx > 0 {
                                stack.push(SkelItem::Raw(","));
                            }
                        }
                    }
                    JsonValue::Object(map) => stack.push(SkelItem::Obj(map)),
                },
            },
        }
    }
    out
}

fn try_augment(u_start: usize, adj: &[Vec<usize>], match_right: &mut [Option<usize>]) -> bool {
    let mut parent_right: Vec<Option<usize>> = vec![None; match_right.len()];
    let mut parent_left: Vec<Option<usize>> = vec![None; adj.len()];
    let mut visited = vec![false; match_right.len()];
    let mut stack = vec![u_start];
    while let Some(u) = stack.pop() {
        for &v in &adj[u] {
            if visited[v] {
                continue;
            }
            visited[v] = true;
            parent_right[v] = Some(u);
            match match_right[v] {
                None => {
                    let mut cur_v = Some(v);
                    while let Some(rv) = cur_v {
                        let lu = parent_right[rv];
                        match_right[rv] = lu;
                        cur_v = lu.and_then(|idx| parent_left[idx]);
                    }
                    return true;
                }
                Some(next_u) => {
                    parent_left[next_u] = Some(v);
                    stack.push(next_u);
                }
            }
        }
    }
    false
}

fn kuhn_match_bucket(
    exp_indices: &[usize],
    act_indices: &[usize],
    expected: &[BTreeMap<String, JsonValue>],
    actual: &[BTreeMap<String, JsonValue>],
    tol: f64,
) -> Option<(usize, Option<BTreeMap<String, JsonValue>>)> {
    let n = exp_indices.len();
    let mut adj = vec![Vec::new(); n];
    for (u, &ei) in exp_indices.iter().enumerate() {
        for (v, &ai) in act_indices.iter().enumerate() {
            if objects_equal(&expected[ei], &actual[ai], tol) {
                adj[u].push(v);
            }
        }
    }
    let mut match_right: Vec<Option<usize>> = vec![None; n];
    for (u, &ei) in exp_indices.iter().enumerate() {
        if !try_augment(u, &adj, &mut match_right) {
            let fallback = match_right
                .iter()
                .position(Option::is_none)
                .map(|rv| actual[act_indices[rv]].clone());
            return Some((ei, fallback));
        }
    }
    None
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
        return unmatched_diff(
            Some(expected.len().min(actual.len())),
            "row count mismatch",
            expected.get(actual.len()).cloned(),
            actual.get(expected.len()).cloned(),
        );
    }

    if unordered {
        let mut buckets: BTreeMap<String, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        for (idx, row) in expected.iter().enumerate() {
            buckets.entry(row_skeleton(row)).or_default().0.push(idx);
        }
        for (idx, row) in actual.iter().enumerate() {
            buckets.entry(row_skeleton(row)).or_default().1.push(idx);
        }
        for (exp_indices, act_indices) in buckets.into_values() {
            if exp_indices.len() != act_indices.len() {
                let first = exp_indices
                    .first()
                    .copied()
                    .or_else(|| act_indices.first().copied());
                let exp_s = exp_indices.first().map(|&i| expected[i].clone());
                let act_s = act_indices.first().map(|&i| actual[i].clone());
                return unmatched_diff(first, "unordered row mismatch", exp_s, act_s);
            }
            if exp_indices.len() == 1 {
                let ei = exp_indices[0];
                let ai = act_indices[0];
                if !objects_equal(&expected[ei], &actual[ai], options.float_tolerance) {
                    return unmatched_diff(
                        Some(ei),
                        "unordered row mismatch",
                        Some(expected[ei].clone()),
                        Some(actual[ai].clone()),
                    );
                }
            } else if let Some((ei, act_s)) = kuhn_match_bucket(
                &exp_indices,
                &act_indices,
                expected,
                actual,
                options.float_tolerance,
            ) {
                return unmatched_diff(
                    Some(ei),
                    "unordered row mismatch",
                    Some(expected[ei].clone()),
                    act_s,
                );
            }
        }
    } else {
        for (idx, (exp_row, act_row)) in expected.iter().zip(actual.iter()).enumerate() {
            if !objects_equal(exp_row, act_row, options.float_tolerance) {
                return unmatched_diff(
                    Some(idx),
                    "row value mismatch",
                    Some(exp_row.clone()),
                    Some(act_row.clone()),
                );
            }
        }
    }

    matched_row_diff()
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

fn is_q1_3vl_op(op: &TestOp) -> bool {
    match op {
        TestOp::Compare(CompareOp::Ne, _)
        | TestOp::Compare(_, Operand::Literal(Literal::Null))
        | TestOp::In { negated: true, .. }
        | TestOp::Text(TextOp::NotLike | TextOp::NotILike, _)
        | TestOp::Text(_, Operand::Literal(Literal::Null)) => true,
        TestOp::In {
            negated: false,
            list: InList::Items(items),
        } => items
            .iter()
            .any(|item| matches!(item, Operand::Literal(Literal::Null))),
        TestOp::Between(lo, hi) => matches!(
            (lo, hi),
            (Operand::Literal(Literal::Null), _) | (_, Operand::Literal(Literal::Null))
        ),
        _ => false,
    }
}

fn has_q1_3vl_condition(plan: &Plan) -> bool {
    let mut stack: Vec<(&Condition, bool)> = plan
        .pipe
        .iter()
        .filter_map(|stage| match &stage.step {
            Step::Filter { filter } => Some((filter, false)),
            _ => None,
        })
        .collect();
    while let Some((cond, under_not)) = stack.pop() {
        match cond {
            Condition::Test { op, .. } => {
                if (under_not && !matches!(op, TestOp::IsNull { .. })) || is_q1_3vl_op(op) {
                    return true;
                }
            }
            Condition::Not(inner) => stack.push((inner, true)),
            Condition::And(items) | Condition::Or(items) => {
                for item in items {
                    stack.push((item, under_not));
                }
            }
            Condition::Expr(_) => {}
        }
    }
    false
}

fn update_project_cols(
    items: &[SelectItem],
    output_cols: &mut Option<BTreeSet<String>>,
    renamed: &mut BTreeSet<String>,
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
                next_cols.insert(out.to_string());
                if let Some(a) = alias.as_deref()
                    && a != field.as_str()
                {
                    renamed.insert(a.to_string());
                }
            }
            SelectItem::Expr { alias, .. } => {
                next_cols.insert(alias.clone());
            }
        }
    }
    *output_cols = Some(next_cols);
}

struct Q2SchemaState<'a> {
    prev_groupby: Option<&'a [String]>,
    output_cols: Option<BTreeSet<String>>,
    renamed: BTreeSet<String>,
}

impl Q2SchemaState<'_> {
    fn apply_drop(&mut self, dropped: &[String]) {
        self.prev_groupby = None;
        for col in dropped {
            self.renamed.remove(col.as_str());
            if let Some(cols) = &mut self.output_cols {
                cols.remove(col.as_str());
            }
        }
    }

    fn apply_rename(&mut self, map: &[(String, String)]) {
        self.prev_groupby = None;
        self.renamed.clear();
        if let Some(cols) = &mut self.output_cols {
            for (old, _) in map {
                cols.remove(old.as_str());
            }
            for (_, new) in map {
                cols.insert(new.clone());
            }
        }
    }

    fn reset_unknown(&mut self) {
        self.prev_groupby = None;
        self.renamed.clear();
        self.output_cols = None;
    }

    fn apply_aggregate(
        &mut self,
        keys: &[String],
        aggs: &[dql_lang::AggSpec],
        seen_limit_or_skip: bool,
    ) -> bool {
        if seen_limit_or_skip
            || (!keys.is_empty() && self.prev_groupby != Some(keys))
            || keys.iter().any(|k| self.renamed.contains(k.as_str()))
            || aggs
                .iter()
                .any(|a| a.field.as_deref().is_some_and(|f| self.renamed.contains(f)))
        {
            return true;
        }
        self.renamed.clear();
        self.output_cols = Some(
            keys.iter()
                .cloned()
                .chain(aggs.iter().map(|a| a.target.clone()))
                .collect(),
        );
        self.prev_groupby = None;
        false
    }
}

fn step_preserves_schema(step: &Step) -> bool {
    match step {
        Step::Distinct { .. }
        | Step::Dedupe { .. }
        | Step::Sample { .. }
        | Step::Assert { .. }
        | Step::DropNulls { .. }
        | Step::FillNulls { .. }
        | Step::Cast { .. }
        | Step::Gapfill { .. }
        | Step::TopPerGroup { .. }
        | Step::Tap { .. }
        | Step::AsOf { .. } => true,
        Step::Join { .. }
        | Step::Lookup { .. }
        | Step::CrossJoin { .. }
        | Step::Sheet { .. }
        | Step::Transform { .. }
        | Step::Flatten { .. }
        | Step::UnnestObject { .. }
        | Step::Nest { .. }
        | Step::Pivot { .. }
        | Step::Unpivot { .. }
        | Step::TimeBucket { .. }
        | Step::Histogram { .. }
        | Step::AsofJoin { .. }
        | Step::Merge { .. }
        | Step::Branch { .. }
        | Step::CallFunction { .. }
        | Step::CallApp { .. }
        | Step::Algo { .. }
        | Step::Match { .. }
        | Step::Near { .. }
        | Step::Walk(_)
        | Step::With { .. }
        | Step::Intersect { .. }
        | Step::Except { .. }
        | Step::Set { .. }
        | Step::Rows { .. }
        | Step::Returning { .. }
        | Step::Filter { .. }
        | Step::Project { .. }
        | Step::Rename { .. }
        | Step::Drop { .. }
        | Step::Compute { .. }
        | Step::Sort { .. }
        | Step::Limit { .. }
        | Step::Skip { .. }
        | Step::GroupBy { .. }
        | Step::Aggregate { .. }
        | Step::Window { .. } => false,
    }
}

fn is_q2_mem_ok_sql_bad(plan: &Plan, go: &GoResponse, rust: &RustOutcome) -> bool {
    let mut limit_count = 0usize;
    let mut skip_count = 0usize;
    let mut sort_count = 0usize;
    let mut seen_limit = false;
    let mut seen_skip = false;
    let mut state = Q2SchemaState {
        prev_groupby: None,
        output_cols: None,
        renamed: BTreeSet::new(),
    };

    for stage in &plan.pipe {
        match &stage.step {
            Step::Limit { .. } => {
                limit_count += 1;
                seen_limit = true;
                state.prev_groupby = None;
            }
            Step::Skip { .. } => {
                skip_count += 1;
                seen_skip = true;
                state.prev_groupby = None;
            }
            Step::Sort { by } => {
                sort_count += 1;
                state.prev_groupby = None;
                if let Some(cols) = &state.output_cols
                    && by.iter().any(|k| {
                        matches!(&k.target, OrderTarget::Field(f) if !cols.contains(f.as_str()))
                    })
                {
                    return true;
                }
            }
            Step::GroupBy { keys } => state.prev_groupby = Some(keys.as_slice()),
            Step::Aggregate { keys, aggs } => {
                if state.apply_aggregate(keys, aggs, seen_limit || seen_skip) {
                    return true;
                }
            }
            Step::Project {
                spec: ProjectSpec::Select(items),
            } => {
                state.prev_groupby = None;
                update_project_cols(items, &mut state.output_cols, &mut state.renamed);
            }
            Step::Project {
                spec: ProjectSpec::Drop(dropped),
            }
            | Step::Drop { columns: dropped } => state.apply_drop(dropped),
            Step::Rename { map } => state.apply_rename(map),
            Step::Compute { target, .. } | Step::Window { target, .. } => {
                state.prev_groupby = None;
                state.renamed.remove(target.as_str());
                if let Some(cols) = &mut state.output_cols {
                    cols.insert(target.clone());
                }
            }
            Step::Filter { filter } => {
                state.prev_groupby = None;
                if any_test_in(vec![filter], |_, field| {
                    state.renamed.contains(field)
                        || state
                            .output_cols
                            .as_ref()
                            .is_some_and(|c| !c.contains(field))
                }) {
                    return true;
                }
            }
            other if step_preserves_schema(other) => state.prev_groupby = None,
            _ => state.reset_unknown(),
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
///
/// `Operand::Param` resolution for `Q44` joins in piece `2.16b`.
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

    let go_mem_rows = go.in_memory.as_ref().and_then(|r| r.rows.as_ref());
    let go_sql_rows = go.through_sql.as_ref().and_then(|r| r.rows.as_ref());

    if !mem_ok && sql_ok {
        if plan.pipe.iter().any(|s| {
            matches!(
                s.step,
                Step::Limit {
                    n: ParamOr::Value(0)
                }
            )
        }) && rust
            .run
            .as_ref()
            .and_then(|r| r.rows.as_ref())
            .is_some_and(Vec::is_empty)
        {
            return DiffKind::KnownQ2;
        }
        if go_mem_rows.is_some()
            && go_sql_rows.is_some()
            && go_mem_rows != go_sql_rows
            && has_q1_3vl_condition(plan)
        {
            return DiffKind::KnownQ1;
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
                    Operand::Literal(Literal::Text(pat)) | Operand::BareWord(pat),
                ) if pat.contains('\\')
            )
        }) {
            return DiffKind::KnownQ44;
        }
    } else if go_mem_rows.is_some()
        && go_mem_rows == go_sql_rows
        && plan.pipe.iter().enumerate().any(|(idx, stage)| {
            idx > 0
                && matches!(
                    &stage.step,
                    Step::Sheet { formulas, .. } if formulas.iter().any(|f| f.reduce)
                )
        })
    {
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

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn consume_word_end(query: &str, start: usize, allow_ext: bool) -> usize {
    let mut pos = start;
    for c in query[start..].chars() {
        if c.is_alphanumeric() || c == '_' || (allow_ext && matches!(c, '.' | ':')) {
            pos += c.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn is_duration_unit(suffix: &str) -> bool {
    matches!(suffix, "w" | "d" | "h" | "m" | "s" | "ms" | "us" | "ns")
}

fn is_text_rhs_op(word: &str) -> bool {
    matches!(
        word,
        "starts_with"
            | "ends_with"
            | "contains"
            | "istarts_with"
            | "iends_with"
            | "icontains"
            | "like"
            | "not_like"
            | "ilike"
            | "not_ilike"
    )
}

fn is_clause_breaker(word: &str) -> bool {
    matches!(
        word,
        "filter"
            | "where"
            | "and"
            | "or"
            | "select"
            | "project"
            | "sort"
            | "limit"
            | "skip"
            | "alias"
            | "mode"
            | "rename"
            | "drop"
            | "compute"
            | "sheet"
            | "transform"
            | "cast"
            | "groupby"
            | "aggregate"
            | "window"
            | "distinct"
            | "dedupe"
            | "sample"
            | "assert"
            | "join"
            | "lookup"
            | "asofjoin"
            | "crossjoin"
    )
}

fn prev_non_ws_byte(bytes: &[u8], mut pos: usize) -> Option<u8> {
    while pos > 0 {
        pos -= 1;
        if !matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n') {
            return Some(bytes[pos]);
        }
    }
    None
}

fn consume_numeric_token(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut pos = start;
    if bytes.get(pos) == Some(&b'-') {
        pos += 1;
    }
    if bytes.get(pos) == Some(&b'0') && matches!(bytes.get(pos + 1), Some(b'x' | b'X')) {
        pos += 2;
        while bytes.get(pos).is_some_and(|&b| is_ident_byte(b)) {
            pos += 1;
        }
        return (pos, true);
    }
    if bytes.get(pos..pos + 10).is_some_and(|s| {
        s[0..4].iter().all(u8::is_ascii_digit)
            && s[4] == b'-'
            && s[5..7].iter().all(u8::is_ascii_digit)
            && s[7] == b'-'
            && s[8..10].iter().all(u8::is_ascii_digit)
    }) {
        pos += 10;
        while bytes.get(pos).is_some_and(|&b| {
            b.is_ascii_digit() || matches!(b, b'T' | b't' | b'Z' | b'z' | b':' | b'.' | b'-' | b'+')
        }) {
            pos += 1;
        }
        return (pos, true);
    }
    let mut has_underscore = false;
    while let Some(&b) = bytes.get(pos) {
        if b.is_ascii_digit() {
            pos += 1;
        } else if b == b'_' {
            has_underscore = true;
            pos += 1;
        } else {
            break;
        }
    }
    if bytes.get(pos) == Some(&b'.') && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit) {
        pos += 1;
        while let Some(&b) = bytes.get(pos) {
            if b.is_ascii_digit() {
                pos += 1;
            } else if b == b'_' {
                has_underscore = true;
                pos += 1;
            } else {
                break;
            }
        }
    }
    if matches!(bytes.get(pos), Some(b'e' | b'E')) {
        let mut exp = pos + 1;
        if matches!(bytes.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
            pos = exp;
            while let Some(&b) = bytes.get(pos) {
                if b.is_ascii_digit() {
                    pos += 1;
                } else if b == b'_' {
                    has_underscore = true;
                    pos += 1;
                } else {
                    break;
                }
            }
        }
    }
    let suffix_start = pos;
    while bytes.get(pos).is_some_and(|&b| is_ident_byte(b)) {
        pos += 1;
    }
    let suffix = std::str::from_utf8(&bytes[suffix_start..pos]).unwrap_or("");
    let keep_duration = !has_underscore && !suffix.is_empty() && is_duration_unit(suffix);
    (pos, !keep_duration)
}

#[derive(Default)]
enum JoinClause {
    #[default]
    None,
    AfterJoin,
    InOn,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RhsMode {
    #[default]
    None,
    ExpectRhs,
    AfterIn,
    InList,
    BetweenLow,
    BetweenWaitAnd,
}

#[derive(Default)]
struct RedactState {
    in_backtick: bool,
    in_given: bool,
    rhs_mode: RhsMode,
    join_clause: JoinClause,
}

impl RedactState {
    fn is_redacting_value_rhs(&self) -> bool {
        !matches!(self.join_clause, JoinClause::InOn)
            && matches!(
                self.rhs_mode,
                RhsMode::ExpectRhs | RhsMode::InList | RhsMode::BetweenLow
            )
    }

    fn finish_value_operand(&mut self) {
        match self.rhs_mode {
            RhsMode::BetweenLow => self.rhs_mode = RhsMode::BetweenWaitAnd,
            RhsMode::InList => {}
            _ => self.rhs_mode = RhsMode::None,
        }
    }

    fn push_word(&mut self, word: &str, out: &mut String) {
        let lower = word.to_ascii_lowercase();
        let in_on = matches!(self.join_clause, JoinClause::InOn);
        if matches!(lower.as_str(), "join" | "lookup" | "asofjoin") {
            self.join_clause = JoinClause::AfterJoin;
            self.in_given = false;
            self.rhs_mode = RhsMode::None;
            out.push_str(word);
        } else if lower == "on" && matches!(self.join_clause, JoinClause::AfterJoin) {
            self.join_clause = JoinClause::InOn;
            self.rhs_mode = RhsMode::None;
            out.push_str(word);
        } else if lower == "given" {
            self.join_clause = JoinClause::None;
            self.in_given = true;
            self.rhs_mode = RhsMode::None;
            out.push_str(word);
        } else if lower == "and" && self.rhs_mode == RhsMode::BetweenWaitAnd {
            self.rhs_mode = RhsMode::ExpectRhs;
            out.push_str(word);
        } else if self.is_redacting_value_rhs() {
            out.push_str(if matches!(lower.as_str(), "true" | "false" | "null") {
                word
            } else {
                REDACTED
            });
            self.finish_value_operand();
        } else if !in_on && matches!(lower.as_str(), "in" | "not_in") {
            self.rhs_mode = RhsMode::AfterIn;
            out.push_str(word);
        } else if !in_on && lower == "between" {
            self.rhs_mode = RhsMode::BetweenLow;
            out.push_str(word);
        } else if is_text_rhs_op(&lower) {
            self.rhs_mode = RhsMode::ExpectRhs;
            out.push_str(word);
        } else {
            if is_clause_breaker(&lower) {
                self.join_clause = JoinClause::None;
                self.in_given = false;
            }
            self.rhs_mode = RhsMode::None;
            out.push_str(word);
        }
    }
}

/// Scrubs literal values inside a DQL or JSON query snippet for `Q43` redaction.
#[must_use]
pub fn redact_query_snippet(query: &str) -> String {
    let bytes = query.as_bytes();
    let mut out = String::with_capacity(query.len());
    let mut pos = 0usize;
    let mut st = RedactState::default();

    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'`' {
            st.in_backtick = !st.in_backtick;
            st.rhs_mode = RhsMode::None;
            out.push('`');
            pos += 1;
        } else if b == b'\'' {
            pos = consume_quoted_end(query, bytes, pos, b'\'');
            st.finish_value_operand();
            out.push('\'');
            out.push_str(REDACTED);
            out.push('\'');
        } else if b == b'"' {
            let end = consume_quoted_end(query, bytes, pos, b'"');
            let mut look = end;
            skip_ws(bytes, &mut look);
            let is_json_key = !st.in_backtick
                && matches!(prev_non_ws_byte(bytes, pos), Some(b'{' | b','))
                && bytes.get(look) == Some(&b':');
            if is_json_key {
                out.push_str(&query[pos..end]);
            } else {
                out.push('"');
                out.push_str(REDACTED);
                out.push('"');
            }
            st.finish_value_operand();
            pos = end;
        } else if (b.is_ascii_digit()
            || (b == b'-' && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)))
            && (pos == 0 || !is_ident_byte(bytes[pos - 1]))
        {
            let (end, redact) = consume_numeric_token(bytes, pos);
            out.push_str(if redact { REDACTED } else { &query[pos..end] });
            st.finish_value_operand();
            pos = end;
        } else if query[pos..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            let end = consume_word_end(query, pos, st.is_redacting_value_rhs());
            st.push_word(&query[pos..end], &mut out);
            pos = end;
        } else if matches!(
            bytes.get(pos..pos + 2),
            Some(b"==" | b"!=" | b"<>" | b"<=" | b">=")
        ) {
            out.push_str(&query[pos..pos + 2]);
            st.rhs_mode = RhsMode::ExpectRhs;
            pos += 2;
        } else if b == b'=' && st.in_given {
            out.push('=');
            st.rhs_mode = RhsMode::ExpectRhs;
            pos += 1;
        } else if matches!(b, b'<' | b'>') {
            out.push(b as char);
            st.rhs_mode = RhsMode::ExpectRhs;
            pos += 1;
        } else if b == b'|' {
            st.join_clause = JoinClause::None;
            st.in_given = false;
            st.rhs_mode = RhsMode::None;
            out.push('|');
            pos += 1;
        } else if b == b'(' {
            out.push('(');
            st.rhs_mode = if st.rhs_mode == RhsMode::AfterIn {
                RhsMode::InList
            } else {
                RhsMode::None
            };
            pos += 1;
        } else if b == b')' {
            out.push(')');
            if st.rhs_mode == RhsMode::InList {
                st.rhs_mode = RhsMode::None;
            }
            pos += 1;
        } else if b == b'$' {
            let end = consume_word_end(query, pos + 1, false);
            out.push_str(&query[pos..end]);
            st.finish_value_operand();
            pos = end;
        } else {
            if matches!(b, b'[' | b'{') {
                st.rhs_mode = RhsMode::None;
            }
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

fn compare_run_outcome(
    go_run: &GoRunResult,
    rust_run: &RustRunResult,
    unordered: bool,
    options: &DiffOptions,
) -> RowDiff {
    if go_run.ok != rust_run.ok {
        return unmatched_diff(Some(0), "execution outcome mismatch", None, None);
    }
    if !go_run.ok {
        let go_kind = go_run.error.as_ref().map(|e| e.kind.as_str());
        return if go_kind == rust_run.error_kind.as_deref() {
            matched_row_diff()
        } else {
            unmatched_diff(Some(0), "execution error kind mismatch", None, None)
        };
    }
    match (go_run.rows.as_deref(), rust_run.rows.as_deref()) {
        (Some(exp), Some(act)) => compare_rows(exp, act, unordered, options),
        (None, None) => matched_row_diff(),
        _ => unmatched_diff(Some(0), "execution rows presence mismatch", None, None),
    }
}

/// Compares one query's Go oracle response against its Rust outcome and applies `options` redaction.
#[must_use]
pub fn compare_query(
    input: &QueryInput,
    go: &GoResponse,
    rust: &RustOutcome,
    options: &DiffOptions,
) -> QueryComparison {
    let parse_match = (go.parse_ok && rust.parse_ok)
        || (!go.parse_ok
            && !rust.parse_ok
            && go.parse_error.as_ref().map(|e| e.kind.as_str())
                == rust.parse_error_kind.as_deref());
    let meaning_match = match (&go.doc, &rust.plan) {
        (Some(go_doc), Some(rust_plan)) => Some(compare_plan(go_doc, rust_plan).unwrap_or(false)),
        _ => None,
    };
    let mut in_memory_diff = go
        .in_memory
        .as_ref()
        .zip(rust.run.as_ref())
        .map(|(g, r)| compare_run_outcome(g, r, input.unordered, options));
    let mut through_sql_diff = go
        .through_sql
        .as_ref()
        .zip(rust.run.as_ref())
        .map(|(g, r)| compare_run_outcome(g, r, input.unordered, options));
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
    let mem_err = go
        .in_memory
        .as_ref()
        .and_then(|r| r.error.as_ref())
        .and_then(|e| e.message.as_deref());
    let sql_err = go
        .through_sql
        .as_ref()
        .and_then(|r| r.error.as_ref())
        .and_then(|e| e.message.as_deref());
    let go_run_error_message = match (mem_err, sql_err) {
        (None, None) => None,
        _ if options.redact_values => Some(REDACTED.to_string()),
        (Some(m), Some(s)) => Some(format!("in_memory={m}; through_sql={s}")),
        (Some(m), None) | (None, Some(m)) => Some(m.to_string()),
    };

    let (query, params, given, tenant, go_parse_error_message) = if options.redact_values {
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
        )
    } else {
        (
            input.query.clone(),
            input.params.clone(),
            input.given.clone(),
            input.tenant.clone(),
            go_parse_raw.map(str::to_string),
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
