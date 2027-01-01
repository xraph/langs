//! Strict JSON codec and shared document value tree for DQL documents.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::doc_read::DocLimits;
use crate::error::{DqlError, ErrorKind, Place};

/// Format-agnostic document tree produced by JSON and YAML readers and consumed by writers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DocValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<DocValue>),
    Object(Vec<(String, DocValue)>),
}

impl DocValue {
    pub(crate) fn as_str(&self) -> Option<&str> {
        if let Self::Text(s) = self {
            Some(s.as_str())
        } else {
            None
        }
    }

    pub(crate) fn as_list(&self) -> Option<&[DocValue]> {
        if let Self::List(items) = self {
            Some(items.as_slice())
        } else {
            None
        }
    }

    pub(crate) fn as_object(&self) -> Option<&[(String, DocValue)]> {
        if let Self::Object(fields) = self {
            Some(fields.as_slice())
        } else {
            None
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&DocValue> {
        self.as_object()
            .and_then(|fields| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v))
    }
}

impl Drop for DocValue {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_doc_children(self, &mut stack);
        while let Some(mut val) = stack.pop() {
            drain_doc_children(&mut val, &mut stack);
        }
    }
}

fn drain_doc_children(val: &mut DocValue, stack: &mut Vec<DocValue>) {
    match val {
        DocValue::List(items) => {
            stack.append(items);
        }
        DocValue::Object(fields) => {
            for (_, child) in fields.drain(..) {
                stack.push(child);
            }
        }
        DocValue::Null
        | DocValue::Bool(_)
        | DocValue::Int(_)
        | DocValue::Float(_)
        | DocValue::Text(_) => {}
    }
}

pub(crate) fn join_pointer(base: &str, seg: &str) -> String {
    let mut out = String::with_capacity(base.len() + seg.len() + 1);
    out.push_str(base);
    out.push('/');
    for ch in seg.chars() {
        match ch {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn join_index_pointer(base: &str, idx: usize) -> String {
    let mut out = String::with_capacity(base.len() + 12);
    out.push_str(base);
    out.push('/');
    let _ = write!(out, "{idx}");
    out
}

/// Boxed error alias for internal document codec calls to keep `Result` small.
pub(crate) type DocResult<T> = Result<T, Box<DqlError>>;

pub(crate) fn make_err(kind: ErrorKind, ptr: Option<String>, message: &str) -> Box<DqlError> {
    Box::new(DqlError {
        kind,
        at: ptr.map(Place::Pointer),
        step: None,
        step_id: None,
        row: None,
        message: message.to_string(),
        suggestion: None,
        dtl: None,
    })
}

enum JsonFrame {
    Arr {
        items: Vec<DocValue>,
    },
    Obj {
        fields: Vec<(String, DocValue)>,
        seen: BTreeSet<String>,
        pending_key: String,
    },
}

fn push_escaped_seg(out: &mut String, seg: &str) {
    out.push('/');
    for ch in seg.chars() {
        match ch {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            other => out.push(other),
        }
    }
}

fn frames_ptr(frames: &[JsonFrame]) -> String {
    let mut out = String::new();
    for frame in frames {
        match frame {
            JsonFrame::Arr { items } => {
                out.push('/');
                let _ = write!(out, "{}", items.len());
            }
            JsonFrame::Obj { pending_key, .. } => push_escaped_seg(&mut out, pending_key),
        }
    }
    out
}

fn frames_key_ptr(frames: &[JsonFrame], key: &str) -> String {
    let mut out = frames_ptr(frames);
    push_escaped_seg(&mut out, key);
    out
}

#[derive(Clone, Copy)]
enum PtrCtx<'a> {
    Static(&'a str),
    Frames(&'a [JsonFrame]),
}

impl PtrCtx<'_> {
    fn resolve(self) -> String {
        match self {
            Self::Static(s) => s.to_string(),
            Self::Frames(frames) => frames_ptr(frames),
        }
    }
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_hex4(input: &str, pos: &mut usize, ctx: PtrCtx<'_>) -> DocResult<u16> {
    let slice = input.get(*pos..*pos + 4).ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "truncated unicode escape",
        )
    })?;
    let val = u16::from_str_radix(slice, 16).map_err(|_| {
        make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "invalid unicode escape",
        )
    })?;
    *pos += 4;
    Ok(val)
}

fn parse_json_string_ctx(input: &str, pos: &mut usize, ctx: PtrCtx<'_>) -> DocResult<String> {
    let bytes = input.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err(make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "expected quoted string",
        ));
    }
    *pos += 1;
    let mut out = String::new();
    while let Some(&b) = bytes.get(*pos) {
        if b == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if b < 0x20 {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(ctx.resolve()),
                "unescaped control character in string",
            ));
        }
        if b == b'\\' {
            *pos += 1;
            let esc = *bytes.get(*pos).ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(ctx.resolve()),
                    "truncated escape sequence",
                )
            })?;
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
                    let code = parse_hex4(input, pos, ctx)?;
                    let ch = decode_utf16_unit_ctx(input, pos, code, ctx)?;
                    out.push(ch);
                }
                _ => {
                    return Err(make_err(
                        ErrorKind::BadDocument,
                        Some(ctx.resolve()),
                        "invalid escape sequence in string",
                    ));
                }
            }
        } else {
            let Some(ch) = input[*pos..].chars().next() else {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(ctx.resolve()),
                    "invalid UTF-8 in string",
                ));
            };
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err(make_err(
        ErrorKind::BadDocument,
        Some(ctx.resolve()),
        "unterminated string",
    ))
}

pub(crate) fn decode_utf16_unit(
    input: &str,
    pos: &mut usize,
    code: u16,
    ptr: &str,
) -> DocResult<char> {
    decode_utf16_unit_ctx(input, pos, code, PtrCtx::Static(ptr))
}

fn decode_utf16_unit_ctx(
    input: &str,
    pos: &mut usize,
    code: u16,
    ctx: PtrCtx<'_>,
) -> DocResult<char> {
    if (0xD800..=0xDBFF).contains(&code) {
        if input.get(*pos..*pos + 2) != Some("\\u") {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(ctx.resolve()),
                "lone high surrogate in string",
            ));
        }
        *pos += 2;
        let lo = parse_hex4(input, pos, ctx)?;
        if !(0xDC00..=0xDFFF).contains(&lo) {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(ctx.resolve()),
                "invalid low surrogate in string",
            ));
        }
        let full = 0x10000 + ((u32::from(code - 0xD800) << 10) | u32::from(lo - 0xDC00));
        char::from_u32(full).ok_or_else(|| {
            make_err(
                ErrorKind::BadDocument,
                Some(ctx.resolve()),
                "invalid Unicode scalar value",
            )
        })
    } else if (0xDC00..=0xDFFF).contains(&code) {
        Err(make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "lone low surrogate in string",
        ))
    } else {
        char::from_u32(u32::from(code)).ok_or_else(|| {
            make_err(
                ErrorKind::BadDocument,
                Some(ctx.resolve()),
                "invalid Unicode scalar value",
            )
        })
    }
}

fn parse_json_number(input: &str, pos: &mut usize, ctx: PtrCtx<'_>) -> DocResult<DocValue> {
    let bytes = input.as_bytes();
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos).copied() {
        Some(b'0') => {
            *pos += 1;
            if bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                return Err(make_err(
                    ErrorKind::BadNumber,
                    Some(ctx.resolve()),
                    "leading zero is not allowed in JSON number",
                ));
            }
        }
        Some(b'1'..=b'9') => {
            while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                *pos += 1;
            }
        }
        _ => {
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "invalid JSON number",
            ));
        }
    }
    let mut is_float = false;
    if bytes.get(*pos) == Some(&b'.') {
        is_float = true;
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "missing fractional digits in JSON number",
            ));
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
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "missing exponent digits in JSON number",
            ));
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    let raw = &input[start..*pos];
    if is_float {
        let num: f64 = raw.parse().map_err(|_| {
            make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "floating-point number is out of range",
            )
        })?;
        if !num.is_finite() {
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "floating-point number is out of range",
            ));
        }
        Ok(DocValue::Float(num))
    } else if raw == "-0" {
        Ok(DocValue::Int(0))
    } else {
        let num: i64 = raw.parse().map_err(|_| {
            make_err(
                ErrorKind::BadNumber,
                Some(ctx.resolve()),
                "integer is outside signed 64-bit range",
            )
        })?;
        Ok(DocValue::Int(num))
    }
}

fn parse_scalar(input: &str, pos: &mut usize, ctx: PtrCtx<'_>) -> DocResult<DocValue> {
    let bytes = input.as_bytes();
    let b = *bytes.get(*pos).ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "unexpected end of JSON document",
        )
    })?;
    match b {
        b'"' => Ok(DocValue::Text(parse_json_string_ctx(input, pos, ctx)?)),
        b't' if input[*pos..].starts_with("true") => {
            *pos += 4;
            Ok(DocValue::Bool(true))
        }
        b'f' if input[*pos..].starts_with("false") => {
            *pos += 5;
            Ok(DocValue::Bool(false))
        }
        b'n' if input[*pos..].starts_with("null") => {
            *pos += 4;
            Ok(DocValue::Null)
        }
        b'-' | b'0'..=b'9' => parse_json_number(input, pos, ctx),
        b'+' | b'.' => Err(make_err(
            ErrorKind::BadNumber,
            Some(ctx.resolve()),
            "invalid JSON number syntax",
        )),
        _ => Err(make_err(
            ErrorKind::BadDocument,
            Some(ctx.resolve()),
            "unexpected character in JSON document",
        )),
    }
}

fn parse_object_key(
    input: &str,
    pos: &mut usize,
    frames: &[JsonFrame],
    seen: &mut BTreeSet<String>,
) -> DocResult<String> {
    let bytes = input.as_bytes();
    let key = parse_json_string_ctx(input, pos, PtrCtx::Frames(frames))?;
    if !seen.insert(key.clone()) {
        return Err(make_err(
            ErrorKind::BadDocument,
            Some(frames_key_ptr(frames, &key)),
            "duplicate object key in JSON document",
        ));
    }
    skip_ws(bytes, pos);
    if bytes.get(*pos) != Some(&b':') {
        return Err(make_err(
            ErrorKind::BadDocument,
            Some(frames_key_ptr(frames, &key)),
            "expected ':' after JSON object key",
        ));
    }
    *pos += 1;
    Ok(key)
}

fn open_json_value(
    input: &str,
    pos: &mut usize,
    frames: &mut Vec<JsonFrame>,
    limits: &DocLimits,
) -> DocResult<Option<DocValue>> {
    let bytes = input.as_bytes();
    skip_ws(bytes, pos);
    let b = *bytes.get(*pos).ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(frames_ptr(frames)),
            "unexpected end of JSON document",
        )
    })?;
    match b {
        b'[' => {
            if frames.len() >= limits.max_doc_depth {
                return Err(make_err(
                    ErrorKind::TooDeep,
                    Some(frames_ptr(frames)),
                    "JSON nesting depth limit exceeded",
                ));
            }
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b']') {
                *pos += 1;
                Ok(Some(DocValue::List(Vec::new())))
            } else {
                frames.push(JsonFrame::Arr { items: Vec::new() });
                Ok(None)
            }
        }
        b'{' => {
            if frames.len() >= limits.max_doc_depth {
                return Err(make_err(
                    ErrorKind::TooDeep,
                    Some(frames_ptr(frames)),
                    "JSON nesting depth limit exceeded",
                ));
            }
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b'}') {
                *pos += 1;
                Ok(Some(DocValue::Object(Vec::new())))
            } else {
                let mut seen = BTreeSet::new();
                let key = parse_object_key(input, pos, frames, &mut seen)?;
                frames.push(JsonFrame::Obj {
                    fields: Vec::new(),
                    seen,
                    pending_key: key,
                });
                Ok(None)
            }
        }
        _ => parse_scalar(input, pos, PtrCtx::Frames(frames)).map(Some),
    }
}

fn close_json_frame(
    top: JsonFrame,
    next: u8,
    pos: &mut usize,
    frames: &[JsonFrame],
) -> DocResult<DocValue> {
    match top {
        JsonFrame::Arr { items } => {
            if next != b']' {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(frames_ptr(frames)),
                    "expected ']' to close JSON array",
                ));
            }
            *pos += 1;
            Ok(DocValue::List(items))
        }
        JsonFrame::Obj { fields, .. } => {
            if next != b'}' {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(frames_ptr(frames)),
                    "expected '}' to close JSON object",
                ));
            }
            *pos += 1;
            Ok(DocValue::Object(fields))
        }
    }
}

pub(crate) fn parse_json(input: &str, limits: &DocLimits) -> DocResult<DocValue> {
    if input.len() > limits.max_bytes {
        return Err(make_err(
            ErrorKind::SourceTooLong,
            Some(String::new()),
            "JSON document exceeds maximum byte limit",
        ));
    }
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut frames: Vec<JsonFrame> = Vec::new();
    loop {
        let Some(mut finished) = open_json_value(input, &mut pos, &mut frames, limits)? else {
            continue;
        };
        loop {
            let Some(mut top) = frames.pop() else {
                skip_ws(bytes, &mut pos);
                if pos != bytes.len() {
                    return Err(make_err(
                        ErrorKind::BadDocument,
                        Some(String::new()),
                        "unexpected trailing content in JSON document",
                    ));
                }
                return Ok(finished);
            };
            match &mut top {
                JsonFrame::Arr { items } => items.push(finished),
                JsonFrame::Obj {
                    fields,
                    pending_key,
                    ..
                } => fields.push((std::mem::take(pending_key), finished)),
            }
            skip_ws(bytes, &mut pos);
            let next = *bytes.get(pos).ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(frames_ptr(&frames)),
                    "unexpected end of JSON container",
                )
            })?;
            if next == b',' {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if let JsonFrame::Obj {
                    seen, pending_key, ..
                } = &mut top
                {
                    *pending_key = parse_object_key(input, &mut pos, &frames, seen)?;
                }
                frames.push(top);
                break;
            }
            finished = close_json_frame(top, next, &mut pos, &frames)?;
        }
    }
}

pub(crate) fn write_json_str(out: &mut String, s: &str) {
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

pub(crate) fn format_float(out: &mut String, num: f64) -> DocResult<()> {
    if !num.is_finite() {
        return Err(make_err(
            ErrorKind::BadNumber,
            None,
            "non-finite floating-point value cannot be serialized",
        ));
    }
    let clean = if num == 0.0 { 0.0 } else { num };
    let start = out.len();
    let _ = write!(out, "{clean}");
    let written = &out[start..];
    if !written.contains('.') && !written.contains('e') && !written.contains('E') {
        out.push_str(".0");
    }
    Ok(())
}

enum JsonWriteItem<'a> {
    Value(&'a DocValue),
    Raw(&'static str),
    Key(&'a str),
}

pub(crate) fn format_json(root: &DocValue) -> DocResult<String> {
    let mut out = String::new();
    let mut stack = vec![JsonWriteItem::Value(root)];
    while let Some(item) = stack.pop() {
        match item {
            JsonWriteItem::Raw(s) => out.push_str(s),
            JsonWriteItem::Key(k) => {
                write_json_str(&mut out, k);
                out.push(':');
            }
            JsonWriteItem::Value(val) => match val {
                DocValue::Null => out.push_str("null"),
                DocValue::Bool(true) => out.push_str("true"),
                DocValue::Bool(false) => out.push_str("false"),
                DocValue::Int(n) => {
                    let _ = write!(out, "{n}");
                }
                DocValue::Float(f) => format_float(&mut out, *f)?,
                DocValue::Text(s) => write_json_str(&mut out, s),
                DocValue::List(items) => {
                    out.push('[');
                    stack.push(JsonWriteItem::Raw("]"));
                    for (idx, child) in items.iter().enumerate().rev() {
                        stack.push(JsonWriteItem::Value(child));
                        if idx > 0 {
                            stack.push(JsonWriteItem::Raw(","));
                        }
                    }
                }
                DocValue::Object(fields) => {
                    out.push('{');
                    stack.push(JsonWriteItem::Raw("}"));
                    for (idx, (k, child)) in fields.iter().enumerate().rev() {
                        stack.push(JsonWriteItem::Value(child));
                        stack.push(JsonWriteItem::Key(k.as_str()));
                        if idx > 0 {
                            stack.push(JsonWriteItem::Raw(","));
                        }
                    }
                }
            },
        }
    }
    Ok(out)
}
