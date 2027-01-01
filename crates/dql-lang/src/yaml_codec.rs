//! Iterative YAML 1.2 core-schema parser, alias expander, and writer for DQL documents.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::doc_read::DocLimits;
use crate::error::ErrorKind;
use crate::json_codec::{
    DocResult, DocValue, format_float, join_index_pointer, join_pointer, make_err, push_utf16_unit,
    write_json_str,
};

#[derive(Clone, Debug)]
enum YKind {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Seq(Vec<usize>),
    Map(Vec<(usize, usize)>),
    Alias(Option<usize>),
}

struct Arena {
    nodes: Vec<YKind>,
    anchors: BTreeMap<String, usize>,
}

impl Arena {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            anchors: BTreeMap::new(),
        }
    }

    fn alloc(&mut self, kind: YKind, anchor: Option<String>) -> usize {
        let id = self.nodes.len();
        self.nodes.push(kind);
        if let Some(name) = anchor {
            self.anchors.insert(name, id);
        }
        id
    }

    fn alias(&mut self, name: &str, anchor: Option<String>) -> usize {
        let target = self.anchors.get(name).copied();
        self.alloc(YKind::Alias(target), anchor)
    }
}

struct Line<'a> {
    indent: usize,
    content: &'a str,
}

fn starts_quoted(bytes: &[u8], i: usize) -> bool {
    i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b',' | b'[' | b'{' | b':')
}

fn scan_line_delims(s: &str, in_quote: &mut Option<u8>, flow_depth: &mut usize) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = *in_quote {
            if q == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if q == b'"' && b == b'\\' {
                if i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if b == q {
                *in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' if starts_quoted(bytes, i) => *in_quote = Some(b),
            b'#' if i == 0 || matches!(bytes[i - 1], b' ' | b'\t') => break,
            b'[' | b'{' => *flow_depth = flow_depth.saturating_add(1),
            b']' | b'}' => *flow_depth = flow_depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
}

struct Preproc<'a> {
    body: &'a str,
    lines: Vec<Line<'a>>,
    started: bool,
    ended: bool,
    doc_count: usize,
    in_block_scalar: Option<usize>,
    in_quote: Option<u8>,
    flow_depth: usize,
    open_span: Option<(usize, usize)>,
}

impl Preproc<'_> {
    fn handle_doc_start(&mut self, line_start: usize, raw_end: usize) -> DocResult<()> {
        if self.doc_count >= 1 || self.started {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "multi-document YAML streams are not supported",
            ));
        }
        self.doc_count += 1;
        self.ended = false;
        let after_marker = &self.body[line_start + 3..raw_end];
        let trimmed_after = after_marker.trim_start();
        let rest = strip_inline_comment(trimmed_after);
        if !rest.is_empty() {
            self.started = true;
            let rest_start = line_start + 3 + (after_marker.len() - trimmed_after.len());
            self.push_or_open(rest_start, raw_end, 0, rest);
        }
        Ok(())
    }

    fn push_or_open(&mut self, start: usize, raw_end: usize, indent: usize, clean: &str) {
        scan_line_delims(
            &self.body[start..raw_end],
            &mut self.in_quote,
            &mut self.flow_depth,
        );
        if self.in_quote.is_some() || self.flow_depth > 0 {
            self.open_span = Some((start, indent));
        } else {
            if ends_with_block_scalar_header(clean) {
                self.in_block_scalar = Some(indent);
            }
            self.lines.push(Line {
                indent,
                content: &self.body[start..raw_end],
            });
        }
    }

    fn process_line(&mut self, line_start: usize, raw_end: usize) -> DocResult<()> {
        let line = &self.body[line_start..raw_end];
        if let Some((span_start, span_indent)) = self.open_span {
            scan_line_delims(line, &mut self.in_quote, &mut self.flow_depth);
            if self.in_quote.is_none() && self.flow_depth == 0 {
                self.lines.push(Line {
                    indent: span_indent,
                    content: &self.body[span_start..raw_end],
                });
                self.open_span = None;
            }
            return Ok(());
        }
        let bytes = line.as_bytes();
        let mut indent = 0usize;
        while indent < bytes.len() && bytes[indent] == b' ' {
            indent += 1;
        }
        if let Some(parent_indent) = self.in_block_scalar {
            if indent > parent_indent || bytes[indent..].iter().all(|b| *b == b' ' || *b == b'\t') {
                self.lines.push(Line {
                    indent,
                    content: &line[indent..],
                });
                return Ok(());
            }
            self.in_block_scalar = None;
        }
        if bytes.get(indent) == Some(&b'\t') {
            let first_non_ws = bytes[indent..]
                .iter()
                .copied()
                .find(|b| *b != b' ' && *b != b'\t');
            if let Some(b) = first_non_ws
                && b != b'#'
            {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "tabs are not allowed in YAML block indentation",
                ));
            }
            return Ok(());
        }
        let trimmed = line[indent..].trim_end();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return Ok(());
        }
        if indent == 0 && is_doc_marker(trimmed, "---") {
            return self.handle_doc_start(line_start, raw_end);
        }
        if indent == 0 && is_doc_marker(trimmed, "...") {
            if !strip_inline_comment(trimmed[3..].trim_start()).is_empty() {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "unexpected content after YAML document end marker",
                ));
            }
            self.ended = true;
            return Ok(());
        }
        if self.ended {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "unexpected content after YAML document end marker",
            ));
        }
        if trimmed
            .strip_prefix('-')
            .is_some_and(|rest| rest.trim_start_matches(' ').starts_with('\t'))
        {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "tabs are not allowed after YAML sequence indicator",
            ));
        }
        self.started = true;
        self.push_or_open(
            line_start + indent,
            raw_end,
            indent,
            strip_inline_comment(trimmed),
        );
        Ok(())
    }
}

fn preprocess_lines(input: &str) -> DocResult<Vec<Line<'_>>> {
    let body = input
        .strip_suffix("\r\n")
        .or_else(|| input.strip_suffix('\n'))
        .unwrap_or(input);
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let mut pp = Preproc {
        body,
        lines: Vec::new(),
        started: false,
        ended: false,
        doc_count: 0,
        in_block_scalar: None,
        in_quote: None,
        flow_depth: 0,
        open_span: None,
    };
    let body_bytes = body.as_bytes();
    let mut pos = 0usize;
    while pos <= body_bytes.len() {
        let line_start = pos;
        let mut line_end = line_start;
        while line_end < body_bytes.len() && body_bytes[line_end] != b'\n' {
            line_end += 1;
        }
        let raw_end = if line_end > line_start && body_bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        pp.process_line(line_start, raw_end)?;
        pos = if line_end < body_bytes.len() {
            line_end + 1
        } else {
            body_bytes.len() + 1
        };
    }
    if let Some((span_start, span_indent)) = pp.open_span {
        pp.lines.push(Line {
            indent: span_indent,
            content: &body[span_start..body.len()],
        });
    }
    Ok(pp.lines)
}

fn is_doc_marker(s: &str, marker: &str) -> bool {
    s.strip_prefix(marker)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t'))
}

fn ends_with_block_scalar_header(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut after_sep = true;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if q == b'"' && b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' if starts_quoted(bytes, i) => quote = Some(b),
            b'&' if after_sep => {
                let len = anchor_name_len(&s[i + 1..]);
                i += 1 + len;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                continue;
            }
            b':' if i + 1 < bytes.len() && bytes[i + 1] == b' ' => {
                after_sep = true;
                i += 2;
                while i < bytes.len() && bytes[i] == b' ' {
                    i += 1;
                }
                continue;
            }
            b'-' if after_sep && (i + 1 == bytes.len() || bytes[i + 1] == b' ') => {
                after_sep = true;
                i += 1;
                while i < bytes.len() && bytes[i] == b' ' {
                    i += 1;
                }
                continue;
            }
            b'|' | b'>' if after_sep => {
                if is_valid_block_header_suffix(s[i + 1..].trim_end()) {
                    return true;
                }
                after_sep = false;
            }
            _ => after_sep = false,
        }
        i += 1;
    }
    false
}

fn is_valid_block_header_suffix(rest: &str) -> bool {
    match rest.as_bytes() {
        [] => true,
        [a] => matches!(a, b'-' | b'+' | b'1'..=b'9'),
        [a, b] => {
            (matches!(a, b'-' | b'+') && matches!(b, b'1'..=b'9'))
                || (matches!(a, b'1'..=b'9') && matches!(b, b'-' | b'+'))
        }
        _ => false,
    }
}

fn strip_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut flow_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if q == b'"' && b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if matches!(b, b'\'' | b'"') && starts_quoted(bytes, i) {
            quote = Some(b);
        } else if matches!(b, b'[' | b'{') {
            flow_depth = flow_depth.saturating_add(1);
        } else if matches!(b, b']' | b'}') {
            flow_depth = flow_depth.saturating_sub(1);
        } else if flow_depth == 0 && b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t')) {
            return s[..i].trim_end();
        }
        i += 1;
    }
    s.trim_end()
}

fn parse_anchor_or_tag(s: &str) -> DocResult<(Option<String>, &str)> {
    let mut rest = s.trim_start();
    let mut anchor = None;
    loop {
        if rest.starts_with('!') {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "YAML tags are not supported",
            ));
        }
        if let Some(after) = rest.strip_prefix('&') {
            if anchor.is_some() {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "multiple YAML anchors on the same node are not allowed",
                ));
            }
            let end = anchor_name_len(after);
            if end == 0 {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "empty YAML anchor name",
                ));
            }
            anchor = Some(after[..end].to_string());
            rest = after[end..].trim_start();
        } else {
            break;
        }
    }
    Ok((anchor, rest))
}

fn anchor_name_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(
            b,
            b' ' | b'\t' | b'\r' | b'\n' | b',' | b'[' | b']' | b'{' | b'}'
        ) {
            break;
        }
        if b == b':'
            && (i + 1 == bytes.len()
                || matches!(
                    bytes[i + 1],
                    b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}'
                ))
        {
            break;
        }
        i += 1;
    }
    i
}

fn fold_yaml_newline(input: &str, pos: &mut usize, out: &mut String) {
    let bytes = input.as_bytes();
    while out.ends_with([' ', '\t']) {
        out.pop();
    }
    let mut breaks = 0usize;
    loop {
        if bytes.get(*pos) == Some(&b'\r') && bytes.get(*pos + 1) == Some(&b'\n') {
            *pos += 2;
            breaks += 1;
        } else if bytes.get(*pos) == Some(&b'\n') {
            *pos += 1;
            breaks += 1;
        } else {
            break;
        }
        while matches!(bytes.get(*pos), Some(b' ' | b'\t')) {
            *pos += 1;
        }
    }
    if breaks == 1 {
        out.push(' ');
    } else {
        for _ in 1..breaks {
            out.push('\n');
        }
    }
}

fn parse_single_quoted(input: &str, pos: &mut usize) -> DocResult<String> {
    let bytes = input.as_bytes();
    let mut out = String::new();
    while let Some(ch) = input[*pos..].chars().next() {
        if ch == '\'' {
            if bytes.get(*pos + 1) == Some(&b'\'') {
                out.push('\'');
                *pos += 2;
            } else {
                *pos += 1;
                return Ok(out);
            }
        } else if ch == '\n' || (ch == '\r' && bytes.get(*pos + 1) == Some(&b'\n')) {
            fold_yaml_newline(input, pos, &mut out);
        } else {
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err(make_err(
        ErrorKind::BadDocument,
        Some(String::new()),
        "unterminated single-quoted YAML string",
    ))
}

fn parse_hex_n(input: &str, pos: &mut usize, digits: usize) -> DocResult<u32> {
    let slice = input.get(*pos..*pos + digits).ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "truncated hex escape in YAML string",
        )
    })?;
    let val = u32::from_str_radix(slice, 16).map_err(|_| {
        make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "invalid hex escape in YAML string",
        )
    })?;
    *pos += digits;
    Ok(val)
}

fn push_yaml_escape(input: &str, pos: &mut usize, esc: u8, out: &mut String) -> DocResult<()> {
    match esc {
        b'"' => out.push('"'),
        b'\\' => out.push('\\'),
        b'/' => out.push('/'),
        b'0' => out.push('\0'),
        b'a' => out.push('\x07'),
        b'b' => out.push('\x08'),
        b't' | b'\t' => out.push('\t'),
        b'n' => out.push('\n'),
        b'v' => out.push('\x0b'),
        b'f' => out.push('\x0c'),
        b'r' => out.push('\r'),
        b'e' => out.push('\x1b'),
        b' ' => out.push(' '),
        b'N' => out.push('\u{0085}'),
        b'_' => out.push('\u{00A0}'),
        b'L' => out.push('\u{2028}'),
        b'P' => out.push('\u{2029}'),
        b'x' => out.extend(char::from_u32(parse_hex_n(input, pos, 2)?)),
        b'u' => {
            let code = u16::try_from(parse_hex_n(input, pos, 4)?).unwrap_or(0);
            push_utf16_unit(input, pos, code, "", out)?;
        }
        b'U' => {
            let ch = char::from_u32(parse_hex_n(input, pos, 8)?).ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "invalid \\U escape in YAML string",
                )
            })?;
            out.push(ch);
        }
        _ => {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "invalid escape sequence in YAML string",
            ));
        }
    }
    Ok(())
}

fn parse_double_quoted(input: &str, pos: &mut usize) -> DocResult<String> {
    let bytes = input.as_bytes();
    let mut out = String::new();
    while let Some(ch) = input[*pos..].chars().next() {
        if ch == '"' {
            *pos += 1;
            return Ok(out);
        }
        if ch == '\\' {
            *pos += 1;
            let esc = *bytes.get(*pos).ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "truncated escape in YAML string",
                )
            })?;
            if esc == b'\n' || (esc == b'\r' && bytes.get(*pos + 1) == Some(&b'\n')) {
                *pos += if esc == b'\r' { 2 } else { 1 };
                while matches!(bytes.get(*pos), Some(b' ' | b'\t')) {
                    *pos += 1;
                }
                continue;
            }
            *pos += 1;
            push_yaml_escape(input, pos, esc, &mut out)?;
        } else if ch == '\n' || (ch == '\r' && bytes.get(*pos + 1) == Some(&b'\n')) {
            fold_yaml_newline(input, pos, &mut out);
        } else if ch == '\0' {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "raw NUL character is not allowed in YAML string",
            ));
        } else {
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err(make_err(
        ErrorKind::BadDocument,
        Some(String::new()),
        "unterminated double-quoted YAML string",
    ))
}

fn resolve_plain_scalar(raw: &str) -> DocResult<YKind> {
    let s = raw.trim();
    match s {
        "" | "null" | "Null" | "NULL" | "~" => return Ok(YKind::Null),
        "true" | "True" | "TRUE" => return Ok(YKind::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(YKind::Bool(false)),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" | "-.inf" | "-.Inf" | "-.INF"
        | ".nan" | ".NaN" | ".NAN" => {
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(String::new()),
                "non-finite YAML number is not allowed",
            ));
        }
        _ => {}
    }
    if let Some(hex) = s.strip_prefix("0x")
        && !hex.is_empty()
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let num = i64::from_str_radix(hex, 16).map_err(|_| {
            make_err(
                ErrorKind::BadNumber,
                Some(String::new()),
                "hex integer outside signed 64-bit range",
            )
        })?;
        return Ok(YKind::Int(num));
    }
    if let Some(oct) = s.strip_prefix("0o")
        && !oct.is_empty()
        && oct.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        let num = i64::from_str_radix(oct, 8).map_err(|_| {
            make_err(
                ErrorKind::BadNumber,
                Some(String::new()),
                "octal integer outside signed 64-bit range",
            )
        })?;
        return Ok(YKind::Int(num));
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !unsigned.is_empty() && unsigned.bytes().all(|b| b.is_ascii_digit()) {
        let num: i64 = s.parse().map_err(|_| {
            make_err(
                ErrorKind::BadNumber,
                Some(String::new()),
                "integer outside signed 64-bit range",
            )
        })?;
        return Ok(YKind::Int(num));
    }
    if looks_like_yaml_float(unsigned) {
        let num = s.parse::<f64>().unwrap_or(f64::INFINITY);
        if !num.is_finite() {
            return Err(make_err(
                ErrorKind::BadNumber,
                Some(String::new()),
                "floating-point number is out of range",
            ));
        }
        return Ok(YKind::Float(num));
    }
    Ok(YKind::Text(s.to_string()))
}

fn looks_like_yaml_float(unsigned: &str) -> bool {
    let bytes = unsigned.as_bytes();
    let mut i = 0usize;
    let mut int_digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        int_digits += 1;
        i += 1;
    }
    let mut has_dot = false;
    let mut frac_digits = 0usize;
    if bytes.get(i) == Some(&b'.') {
        has_dot = true;
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            frac_digits += 1;
            i += 1;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    let mut has_exp = false;
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        has_exp = true;
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len() && (has_dot || has_exp)
}

enum FlowFrame {
    Seq {
        items: Vec<usize>,
        slot: usize,
    },
    Map {
        entries: Vec<(usize, usize)>,
        pending_key: Option<usize>,
        slot: usize,
    },
}

fn skip_flow_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() {
        if matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else if bytes[*pos] == b'#'
            && (*pos == 0 || matches!(bytes[*pos - 1], b' ' | b'\t' | b'\r' | b'\n'))
        {
            while *pos < bytes.len() && bytes[*pos] != b'\n' {
                *pos += 1;
            }
        } else {
            break;
        }
    }
}

fn open_flow_item(
    input: &str,
    pos: &mut usize,
    arena: &mut Arena,
    frames: &mut Vec<FlowFrame>,
    limits: &DocLimits,
    base_depth: usize,
    anchor: Option<String>,
) -> DocResult<Option<usize>> {
    let bytes = input.as_bytes();
    let b = *bytes.get(*pos).ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "unexpected end of YAML flow collection",
        )
    })?;
    match b {
        b',' => Err(make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "empty entry in YAML flow collection",
        )),
        b'[' => {
            if base_depth + frames.len() >= limits.max_doc_depth {
                return Err(make_err(
                    ErrorKind::TooDeep,
                    Some(String::new()),
                    "YAML nesting depth limit exceeded",
                ));
            }
            *pos += 1;
            skip_flow_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b']') {
                *pos += 1;
                Ok(Some(arena.alloc(YKind::Seq(Vec::new()), anchor)))
            } else {
                let slot = arena.alloc(YKind::Null, anchor);
                frames.push(FlowFrame::Seq {
                    items: Vec::new(),
                    slot,
                });
                Ok(None)
            }
        }
        b'{' => {
            if base_depth + frames.len() >= limits.max_doc_depth {
                return Err(make_err(
                    ErrorKind::TooDeep,
                    Some(String::new()),
                    "YAML nesting depth limit exceeded",
                ));
            }
            *pos += 1;
            skip_flow_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b'}') {
                *pos += 1;
                Ok(Some(arena.alloc(YKind::Map(Vec::new()), anchor)))
            } else {
                let slot = arena.alloc(YKind::Null, anchor);
                frames.push(FlowFrame::Map {
                    entries: Vec::new(),
                    pending_key: None,
                    slot,
                });
                Ok(None)
            }
        }
        b'\'' => {
            *pos += 1;
            Ok(Some(arena.alloc(
                YKind::Text(parse_single_quoted(input, pos)?),
                anchor,
            )))
        }
        b'"' => {
            *pos += 1;
            Ok(Some(arena.alloc(
                YKind::Text(parse_double_quoted(input, pos)?),
                anchor,
            )))
        }
        b'*' => {
            *pos += 1;
            let rest = &input[*pos..];
            let len = anchor_name_len(rest);
            if len == 0 {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "empty YAML alias name",
                ));
            }
            *pos += len;
            Ok(Some(arena.alias(&rest[..len], anchor)))
        }
        _ => Ok(Some(arena.alloc(parse_flow_plain(input, pos)?, anchor))),
    }
}

fn parse_flow_plain(input: &str, pos: &mut usize) -> DocResult<YKind> {
    let bytes = input.as_bytes();
    let start = *pos;
    while *pos < bytes.len() {
        let c = bytes[*pos];
        if matches!(c, b',' | b']' | b'}' | b'[' | b'{') {
            break;
        }
        if c == b'#' && *pos > start && matches!(bytes[*pos - 1], b' ' | b'\t' | b'\r' | b'\n') {
            break;
        }
        if c == b':' {
            let next_c = bytes.get(*pos + 1).copied();
            if matches!(
                next_c,
                None | Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}')
            ) {
                break;
            }
        }
        *pos += 1;
    }
    resolve_plain_scalar(input[start..*pos].trim())
}

fn close_flow_frame(
    frame: FlowFrame,
    close: u8,
    pos: &mut usize,
    arena: &mut Arena,
) -> DocResult<usize> {
    match frame {
        FlowFrame::Seq { items, slot } => {
            if close != b']' {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "expected ']' in YAML flow sequence",
                ));
            }
            *pos += 1;
            arena.nodes[slot] = YKind::Seq(items);
            Ok(slot)
        }
        FlowFrame::Map { entries, slot, .. } => {
            if close != b'}' {
                return Err(make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "expected '}' in YAML flow mapping",
                ));
            }
            *pos += 1;
            arena.nodes[slot] = YKind::Map(entries);
            Ok(slot)
        }
    }
}

fn parse_flow(
    input: &str,
    pos: &mut usize,
    arena: &mut Arena,
    limits: &DocLimits,
    base_depth: usize,
    outer_anchor: Option<String>,
) -> DocResult<usize> {
    let bytes = input.as_bytes();
    let mut frames: Vec<FlowFrame> = Vec::new();
    let mut next_anchor = outer_anchor;
    loop {
        skip_flow_ws(bytes, pos);
        let slice = input.get(*pos..).unwrap_or("");
        let (inline_anchor, after) = parse_anchor_or_tag(slice)?;
        *pos += slice.len() - after.len();
        let anchor = inline_anchor.or_else(|| next_anchor.take());
        let Some(mut finished) =
            open_flow_item(input, pos, arena, &mut frames, limits, base_depth, anchor)?
        else {
            continue;
        };
        loop {
            let Some(mut top) = frames.pop() else {
                return Ok(finished);
            };
            skip_flow_ws(bytes, pos);
            match &mut top {
                FlowFrame::Map {
                    entries,
                    pending_key,
                    ..
                } => match pending_key.take() {
                    None => {
                        if bytes.get(*pos) != Some(&b':') {
                            return Err(make_err(
                                ErrorKind::BadDocument,
                                Some(String::new()),
                                "expected ':' in YAML flow mapping",
                            ));
                        }
                        *pos += 1;
                        *pending_key = Some(finished);
                        frames.push(top);
                        break;
                    }
                    Some(k) => entries.push((k, finished)),
                },
                FlowFrame::Seq { items, .. } => items.push(finished),
            }
            skip_flow_ws(bytes, pos);
            let next = *bytes.get(*pos).ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "unexpected end of YAML flow collection",
                )
            })?;
            let mut close = next;
            if next == b',' {
                *pos += 1;
                skip_flow_ws(bytes, pos);
                let after_comma = *bytes.get(*pos).ok_or_else(|| {
                    make_err(
                        ErrorKind::BadDocument,
                        Some(String::new()),
                        "unexpected end of YAML flow collection",
                    )
                })?;
                let closed = matches!(
                    (&top, after_comma),
                    (FlowFrame::Seq { .. }, b']') | (FlowFrame::Map { .. }, b'}')
                );
                if !closed {
                    frames.push(top);
                    break;
                }
                close = after_comma;
            }
            finished = close_flow_frame(top, close, pos, arena)?;
        }
    }
}

fn split_block_mapping(line: &str) -> DocResult<Option<(&str, &str)>> {
    let bytes = line.as_bytes();
    if matches!(bytes.first(), Some(b'\'' | b'"')) {
        let mut pos = 1usize;
        if bytes[0] == b'\'' {
            let _ = parse_single_quoted(line, &mut pos)?;
        } else {
            let _ = parse_double_quoted(line, &mut pos)?;
        }
        let rest = line[pos..].trim_start();
        if let Some(after) = rest.strip_prefix(':')
            && (after.is_empty() || after.starts_with(' ') || after.starts_with('\t'))
        {
            return Ok(Some((&line[..pos], after.trim_start())));
        }
        return Ok(None);
    }
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut flow_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if q == b'"' && b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' if starts_quoted(bytes, i) => quote = Some(b),
                b'[' | b'{' => flow_depth += 1,
                b']' | b'}' => flow_depth = flow_depth.saturating_sub(1),
                b':' if flow_depth == 0
                    && matches!(bytes.get(i + 1).copied(), None | Some(b' ' | b'\t')) =>
                {
                    return Ok(Some((line[..i].trim_end(), line[i + 1..].trim_start())));
                }
                _ => {}
            }
        }
        i += 1;
    }
    Ok(None)
}

fn parse_block_scalar(
    header: &str,
    lines: &[Line<'_>],
    idx: &mut usize,
    parent_indent: usize,
) -> DocResult<String> {
    let mut chars = header.chars();
    let folded = chars.next() == Some('>');
    let rest = chars.as_str().trim_end();
    if !is_valid_block_header_suffix(rest) {
        return Err(make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "invalid YAML block scalar header",
        ));
    }
    let mut chomp = 0i8;
    let mut explicit_indent: Option<usize> = None;
    for &b in rest.as_bytes() {
        if b == b'-' {
            chomp = -1;
        } else if b == b'+' {
            chomp = 1;
        } else {
            explicit_indent = Some((b - b'0') as usize);
        }
    }
    let mut detected_indent = explicit_indent.map(|d| parent_indent + d);
    let mut raw_lines: Vec<(usize, &str)> = Vec::new();
    while *idx < lines.len() {
        let ln = &lines[*idx];
        let is_blank = ln.content.bytes().all(|b| b == b' ' || b == b'\t');
        if is_blank {
            raw_lines.push((
                ln.indent,
                if detected_indent.is_some() {
                    ln.content
                } else {
                    ""
                },
            ));
            *idx += 1;
            continue;
        }
        if detected_indent.is_none() {
            if ln.indent <= parent_indent {
                break;
            }
            detected_indent = Some(ln.indent);
        }
        if ln.indent < detected_indent.unwrap_or(0) {
            break;
        }
        raw_lines.push((ln.indent, ln.content));
        *idx += 1;
    }
    Ok(join_block_scalar(
        raw_lines,
        detected_indent.unwrap_or(parent_indent + 1),
        folded,
        chomp,
    ))
}

fn join_block_scalar(raw_lines: Vec<(usize, &str)>, ci: usize, folded: bool, chomp: i8) -> String {
    let mut stripped: Vec<String> = Vec::with_capacity(raw_lines.len());
    for (ind, text) in raw_lines {
        if text.is_empty() && ind <= ci {
            stripped.push(String::new());
        } else {
            let mut line_out = String::new();
            for _ in 0..ind.saturating_sub(ci) {
                line_out.push(' ');
            }
            line_out.push_str(text);
            stripped.push(line_out);
        }
    }
    let mut trailing_blanks = 0usize;
    while stripped.last().is_some_and(String::is_empty) {
        stripped.pop();
        trailing_blanks += 1;
    }
    let mut out = String::new();
    for (i, line) in stripped.iter().enumerate() {
        if i > 0 {
            let prev = &stripped[i - 1];
            let sep = if folded
                && !line.is_empty()
                && !prev.is_empty()
                && !line.starts_with([' ', '\t'])
                && !prev.starts_with([' ', '\t'])
            {
                ' '
            } else {
                '\n'
            };
            out.push(sep);
        }
        out.push_str(line);
    }
    match chomp {
        -1 => {}
        1 => {
            if !stripped.is_empty() {
                out.push('\n');
            }
            for _ in 0..trailing_blanks {
                out.push('\n');
            }
        }
        _ if !stripped.is_empty() => out.push('\n'),
        _ => {}
    }
    out
}

enum BlockFrame {
    Map {
        indent: usize,
        entries: Vec<(usize, usize)>,
        slot: usize,
        pending_key: Option<usize>,
        pending_anchor: Option<String>,
    },
    Seq {
        indent: usize,
        items: Vec<usize>,
        slot: usize,
        pending_anchor: Option<String>,
        pending_item: bool,
    },
}

fn check_parent_accepts_child(
    frames: &[BlockFrame],
    indent: usize,
    is_seq_dash: bool,
) -> DocResult<()> {
    if let Some(BlockFrame::Seq {
        indent: fi,
        pending_item: false,
        ..
    }) = frames.last()
        && !(is_seq_dash && indent == *fi)
    {
        return Err(make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "unexpected nested YAML block after sequence item",
        ));
    }
    Ok(())
}

fn take_parent_anchor(frames: &mut [BlockFrame]) -> Option<String> {
    match frames.last_mut() {
        Some(BlockFrame::Map { pending_anchor, .. } | BlockFrame::Seq { pending_anchor, .. }) => {
            pending_anchor.take()
        }
        None => None,
    }
}

fn attach_block_value(frames: &mut [BlockFrame], val_id: usize) -> DocResult<Option<usize>> {
    match frames.last_mut() {
        None => Ok(Some(val_id)),
        Some(BlockFrame::Map {
            entries,
            pending_key,
            ..
        }) => {
            let k = pending_key.take().ok_or_else(|| {
                make_err(
                    ErrorKind::BadDocument,
                    Some(String::new()),
                    "unexpected YAML mapping value",
                )
            })?;
            entries.push((k, val_id));
            Ok(None)
        }
        Some(BlockFrame::Seq {
            items,
            pending_item,
            ..
        }) => {
            items.push(val_id);
            *pending_item = false;
            Ok(None)
        }
    }
}

fn finalize_block_frame(
    frame: BlockFrame,
    arena: &mut Arena,
    frames: &mut [BlockFrame],
    root: &mut Option<usize>,
) -> DocResult<()> {
    let closed_id = match frame {
        BlockFrame::Map {
            mut entries,
            slot,
            pending_key,
            ..
        } => {
            if let Some(k) = pending_key {
                let null_id = arena.alloc(YKind::Null, None);
                entries.push((k, null_id));
            }
            arena.nodes[slot] = YKind::Map(entries);
            slot
        }
        BlockFrame::Seq { items, slot, .. } => {
            arena.nodes[slot] = YKind::Seq(items);
            slot
        }
    };
    if let Some(parent) = frames.last_mut() {
        match parent {
            BlockFrame::Map {
                entries,
                pending_key,
                ..
            } => {
                let k = pending_key.take().ok_or_else(|| {
                    make_err(
                        ErrorKind::BadDocument,
                        Some(String::new()),
                        "unexpected nested YAML block value",
                    )
                })?;
                entries.push((k, closed_id));
            }
            BlockFrame::Seq {
                items,
                pending_item,
                ..
            } => {
                items.push(closed_id);
                *pending_item = false;
            }
        }
    } else {
        *root = Some(closed_id);
    }
    Ok(())
}

fn close_frames_above(
    frames: &mut Vec<BlockFrame>,
    arena: &mut Arena,
    indent: usize,
    is_seq_dash: bool,
    root: &mut Option<usize>,
) -> DocResult<()> {
    while let Some(frame) = frames.pop() {
        let should_close = match &frame {
            BlockFrame::Map {
                indent: fi,
                pending_key,
                ..
            } => {
                if pending_key.is_some() {
                    if is_seq_dash {
                        indent < *fi
                    } else {
                        indent <= *fi
                    }
                } else {
                    indent < *fi
                }
            }
            BlockFrame::Seq { indent: fi, .. } => {
                if is_seq_dash {
                    indent < *fi
                } else {
                    indent <= *fi
                }
            }
        };
        if !should_close {
            frames.push(frame);
            break;
        }
        finalize_block_frame(frame, arena, frames, root)?;
    }
    Ok(())
}

fn parse_inline_node(
    raw: &str,
    arena: &mut Arena,
    limits: &DocLimits,
    depth: usize,
) -> DocResult<usize> {
    let trimmed = strip_inline_comment(raw).trim();
    let (anchor, after) = parse_anchor_or_tag(trimmed)?;
    if after.starts_with('[') || after.starts_with('{') {
        let mut pos = 0usize;
        let id = parse_flow(after, &mut pos, arena, limits, depth, anchor)?;
        if !after[pos..].trim().is_empty() {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "trailing content after YAML flow value",
            ));
        }
        Ok(id)
    } else if after.starts_with('\'') || after.starts_with('"') {
        let mut pos = 1usize;
        let s = if after.starts_with('\'') {
            parse_single_quoted(after, &mut pos)?
        } else {
            parse_double_quoted(after, &mut pos)?
        };
        if !after[pos..].trim().is_empty() {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "trailing content after quoted YAML value",
            ));
        }
        Ok(arena.alloc(YKind::Text(s), anchor))
    } else if let Some(alias) = after.strip_prefix('*') {
        let len = anchor_name_len(alias);
        if len == 0 || !alias[len..].trim().is_empty() {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "invalid YAML alias",
            ));
        }
        Ok(arena.alias(&alias[..len], anchor))
    } else {
        Ok(arena.alloc(resolve_plain_scalar(after)?, anchor))
    }
}

struct SeqFrame {
    indent: usize,
    items: Vec<usize>,
    slot: usize,
    anchor: Option<String>,
}

struct BlockParser<'a> {
    lines: &'a [Line<'a>],
    idx: usize,
    arena: Arena,
    frames: Vec<BlockFrame>,
    limits: &'a DocLimits,
    root: Option<usize>,
}

impl BlockParser<'_> {
    fn parse_seq_map_entry(
        &mut self,
        key_raw: &str,
        val_raw: &str,
        cur_indent: usize,
        item_indent: usize,
    ) -> DocResult<()> {
        self.idx += 1;
        if self.frames.len() >= self.limits.max_doc_depth {
            return Err(make_err(
                ErrorKind::TooDeep,
                Some(String::new()),
                "YAML nesting depth limit exceeded",
            ));
        }
        let key_id = parse_inline_node(key_raw, &mut self.arena, self.limits, self.frames.len())?;
        let map_slot = self.arena.alloc(YKind::Null, None);
        let mut entries = Vec::new();
        let mut pending_key = None;
        let mut pending_anchor = None;
        let (val_anchor, val_after) = parse_anchor_or_tag(val_raw)?;
        if val_after.is_empty() {
            pending_anchor = val_anchor;
            pending_key = Some(key_id);
        } else if val_after.starts_with('|') || val_after.starts_with('>') {
            let text = parse_block_scalar(val_after, self.lines, &mut self.idx, cur_indent)?;
            entries.push((key_id, self.arena.alloc(YKind::Text(text), val_anchor)));
        } else {
            entries.push((
                key_id,
                parse_inline_node(val_raw, &mut self.arena, self.limits, self.frames.len())?,
            ));
        }
        self.frames.push(BlockFrame::Map {
            indent: item_indent,
            entries,
            slot: map_slot,
            pending_key,
            pending_anchor,
        });
        Ok(())
    }

    fn pop_or_open_seq(&mut self, cur_indent: usize) -> DocResult<SeqFrame> {
        match self.frames.pop() {
            Some(BlockFrame::Seq {
                indent,
                items,
                slot,
                pending_anchor,
                ..
            }) if indent == cur_indent => Ok(SeqFrame {
                indent,
                items,
                slot,
                anchor: pending_anchor,
            }),
            other => {
                if let Some(prev) = other {
                    self.frames.push(prev);
                }
                if self.frames.len() >= self.limits.max_doc_depth {
                    return Err(make_err(
                        ErrorKind::TooDeep,
                        Some(String::new()),
                        "YAML nesting depth limit exceeded",
                    ));
                }
                let anchor = take_parent_anchor(&mut self.frames);
                let slot = self.arena.alloc(YKind::Null, anchor);
                Ok(SeqFrame {
                    indent: cur_indent,
                    items: Vec::new(),
                    slot,
                    anchor: None,
                })
            }
        }
    }

    fn push_seq(&mut self, seq: SeqFrame, pending_item: bool) {
        self.frames.push(BlockFrame::Seq {
            indent: seq.indent,
            items: seq.items,
            slot: seq.slot,
            pending_anchor: seq.anchor,
            pending_item,
        });
    }

    fn parse_seq_dash(&mut self, clean: &str, indent: usize) -> DocResult<()> {
        let mut cur_clean = clean;
        let mut cur_indent = indent;
        loop {
            let mut seq = self.pop_or_open_seq(cur_indent)?;
            let after_dash = if cur_clean == "-" {
                ""
            } else {
                &cur_clean[2..]
            };
            let trimmed_after = after_dash.trim_start();
            let item_indent = cur_indent + 2 + (after_dash.len() - trimmed_after.len());
            if trimmed_after.is_empty() {
                self.push_seq(seq, true);
                self.idx += 1;
                return Ok(());
            }
            if let Some((key_raw, val_raw)) = split_block_mapping(trimmed_after)? {
                self.push_seq(seq, true);
                return self.parse_seq_map_entry(key_raw, val_raw, cur_indent, item_indent);
            }
            let (val_anchor, val_after) = parse_anchor_or_tag(trimmed_after)?;
            if val_after == "-" || val_after.starts_with("- ") {
                seq.anchor = val_anchor;
                self.push_seq(seq, true);
                cur_clean = val_after;
                cur_indent = item_indent + (trimmed_after.len() - val_after.len());
                continue;
            }
            self.idx += 1;
            if val_after.is_empty() && val_anchor.is_some() {
                let next_is_child = self
                    .lines
                    .get(self.idx)
                    .is_some_and(|next_ln| next_ln.indent > cur_indent);
                if next_is_child {
                    seq.anchor = val_anchor;
                    self.push_seq(seq, true);
                    return Ok(());
                }
            }
            let val_id = if val_after.starts_with('|') || val_after.starts_with('>') {
                let text = parse_block_scalar(val_after, self.lines, &mut self.idx, cur_indent)?;
                self.arena.alloc(YKind::Text(text), val_anchor)
            } else {
                parse_inline_node(
                    trimmed_after,
                    &mut self.arena,
                    self.limits,
                    self.frames.len() + 1,
                )?
            };
            seq.items.push(val_id);
            self.push_seq(seq, false);
            return Ok(());
        }
    }

    fn parse_map_entry(&mut self, key_raw: &str, val_raw: &str, indent: usize) -> DocResult<()> {
        let (map_indent, mut entries, map_slot, mut pending_key, mut pending_anchor) =
            match self.frames.pop() {
                Some(BlockFrame::Map {
                    indent: fi,
                    entries,
                    slot,
                    pending_key,
                    pending_anchor,
                }) if fi == indent => (fi, entries, slot, pending_key, pending_anchor),
                other => {
                    if let Some(prev) = other {
                        self.frames.push(prev);
                    }
                    if self.frames.len() >= self.limits.max_doc_depth {
                        return Err(make_err(
                            ErrorKind::TooDeep,
                            Some(String::new()),
                            "YAML nesting depth limit exceeded",
                        ));
                    }
                    let anchor = take_parent_anchor(&mut self.frames);
                    let slot = self.arena.alloc(YKind::Null, anchor);
                    (indent, Vec::new(), slot, None, None)
                }
            };
        let depth = self.frames.len() + 1;
        let key_id = parse_inline_node(key_raw, &mut self.arena, self.limits, depth)?;
        self.idx += 1;
        let (mut val_anchor, val_after) = parse_anchor_or_tag(val_raw)?;
        if val_after.is_empty() {
            let next_is_child = self.lines.get(self.idx).is_some_and(|next_ln| {
                let nc = strip_inline_comment(next_ln.content);
                let next_is_seq = nc == "-" || nc.starts_with("- ");
                next_ln.indent > indent || (next_is_seq && next_ln.indent == indent)
            });
            if next_is_child {
                pending_key = Some(key_id);
                pending_anchor = val_anchor.take();
            } else {
                let null_id = self.arena.alloc(YKind::Null, val_anchor);
                entries.push((key_id, null_id));
            }
        } else if val_after.starts_with('|') || val_after.starts_with('>') {
            let text = parse_block_scalar(val_after, self.lines, &mut self.idx, indent)?;
            let val_id = self.arena.alloc(YKind::Text(text), val_anchor);
            entries.push((key_id, val_id));
        } else {
            let val_id = parse_inline_node(val_raw, &mut self.arena, self.limits, depth)?;
            entries.push((key_id, val_id));
        }
        self.frames.push(BlockFrame::Map {
            indent: map_indent,
            entries,
            slot: map_slot,
            pending_key,
            pending_anchor,
        });
        Ok(())
    }
}

fn parse_blocks(lines: &[Line<'_>], limits: &DocLimits) -> DocResult<(Arena, usize)> {
    let mut bp = BlockParser {
        lines,
        idx: 0,
        arena: Arena::new(),
        frames: Vec::new(),
        limits,
        root: None,
    };
    while bp.idx < bp.lines.len() {
        let indent = bp.lines[bp.idx].indent;
        let clean = strip_inline_comment(bp.lines[bp.idx].content);
        let is_seq_dash = clean == "-" || clean.starts_with("- ");
        close_frames_above(
            &mut bp.frames,
            &mut bp.arena,
            indent,
            is_seq_dash,
            &mut bp.root,
        )?;
        check_parent_accepts_child(&bp.frames, indent, is_seq_dash)?;
        if bp.root.is_some() {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(String::new()),
                "unexpected trailing content after YAML root value",
            ));
        }
        if is_seq_dash {
            bp.parse_seq_dash(clean, indent)?;
        } else if let Some((key_raw, val_raw)) = split_block_mapping(clean)? {
            bp.parse_map_entry(key_raw, val_raw, indent)?;
        } else {
            let (val_anchor, val_after) = parse_anchor_or_tag(clean)?;
            bp.idx += 1;
            let val_id = if val_after.starts_with('|') || val_after.starts_with('>') {
                let text = parse_block_scalar(val_after, bp.lines, &mut bp.idx, indent)?;
                bp.arena.alloc(YKind::Text(text), val_anchor)
            } else {
                parse_inline_node(clean, &mut bp.arena, bp.limits, bp.frames.len())?
            };
            if let Some(r) = attach_block_value(&mut bp.frames, val_id)? {
                bp.root = Some(r);
            }
        }
    }
    while let Some(frame) = bp.frames.pop() {
        finalize_block_frame(frame, &mut bp.arena, &mut bp.frames, &mut bp.root)?;
    }
    let root_id = bp.root.ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            Some(String::new()),
            "YAML document is empty",
        )
    })?;
    Ok((bp.arena, root_id))
}

enum PathSeg {
    Key(String),
    Index(usize),
}

fn format_path(path: &[PathSeg]) -> String {
    let mut out = String::new();
    for seg in path {
        out = match seg {
            PathSeg::Key(k) => join_pointer(&out, k),
            PathSeg::Index(i) => join_index_pointer(&out, *i),
        };
    }
    out
}

fn resolve_key_text(
    arena: &Arena,
    key_id: usize,
    path: &[PathSeg],
    limits: &DocLimits,
    used_bytes: &mut usize,
) -> DocResult<String> {
    let mut cur = key_id;
    let mut hops = 0usize;
    while let YKind::Alias(target_opt) = &arena.nodes[cur] {
        if hops >= limits.max_doc_depth {
            return Err(make_err(
                ErrorKind::TooDeep,
                Some(format_path(path)),
                "YAML alias depth limit exceeded in map key",
            ));
        }
        cur = target_opt.ok_or_else(|| {
            make_err(
                ErrorKind::BadDocument,
                Some(format_path(path)),
                "undefined YAML alias",
            )
        })?;
        hops += 1;
    }
    match &arena.nodes[cur] {
        YKind::Text(s) => {
            charge_bytes(used_bytes, s.len().saturating_add(2), limits, path)?;
            Ok(s.clone())
        }
        _ => Err(make_err(
            ErrorKind::BadDocument,
            Some(format_path(path)),
            "YAML map key must be a string",
        )),
    }
}

fn charge_bytes(
    used: &mut usize,
    cost: usize,
    limits: &DocLimits,
    path: &[PathSeg],
) -> DocResult<()> {
    let next = used.saturating_add(cost);
    if next > limits.max_yaml_expanded_bytes {
        return Err(make_err(
            ErrorKind::SourceTooLong,
            Some(format_path(path)),
            "YAML expanded size exceeds limit",
        ));
    }
    *used = next;
    Ok(())
}

enum ResolvedNode<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(&'a str),
    Seq(&'a [usize]),
    Map(&'a [(usize, usize)]),
}

enum ExpFrame<'a> {
    Seq {
        id: usize,
        items: Vec<DocValue>,
        children: &'a [usize],
        next_idx: usize,
    },
    Map {
        id: usize,
        keys: Vec<String>,
        vals: Vec<DocValue>,
        entries: &'a [(usize, usize)],
        next_idx: usize,
    },
}

fn resolve_alias_target<'a>(
    arena: &'a Arena,
    id: usize,
    visiting: &BTreeSet<usize>,
    path: &[PathSeg],
) -> DocResult<(usize, ResolvedNode<'a>)> {
    let mut cur = id;
    loop {
        let node = match &arena.nodes[cur] {
            YKind::Null => ResolvedNode::Null,
            YKind::Bool(b) => ResolvedNode::Bool(*b),
            YKind::Int(n) => ResolvedNode::Int(*n),
            YKind::Float(f) => ResolvedNode::Float(*f),
            YKind::Text(s) => ResolvedNode::Text(s.as_str()),
            YKind::Seq(items) => ResolvedNode::Seq(items.as_slice()),
            YKind::Map(entries) => ResolvedNode::Map(entries.as_slice()),
            YKind::Alias(target_opt) => {
                let target = target_opt.ok_or_else(|| {
                    make_err(
                        ErrorKind::BadDocument,
                        Some(format_path(path)),
                        "undefined YAML alias",
                    )
                })?;
                if visiting.contains(&target) {
                    return Err(make_err(
                        ErrorKind::BadDocument,
                        Some(format_path(path)),
                        "cyclic YAML alias",
                    ));
                }
                cur = target;
                continue;
            }
        };
        return Ok((cur, node));
    }
}

fn resolve_map_keys(
    arena: &Arena,
    entries: &[(usize, usize)],
    path: &[PathSeg],
    limits: &DocLimits,
    used_bytes: &mut usize,
) -> DocResult<Vec<String>> {
    let mut keys = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for &(k_id, _) in entries {
        let k = resolve_key_text(arena, k_id, path, limits, used_bytes)?;
        if !seen.insert(k.clone()) {
            return Err(make_err(
                ErrorKind::BadDocument,
                Some(join_pointer(&format_path(path), &k)),
                "duplicate key in YAML mapping",
            ));
        }
        keys.push(k);
    }
    Ok(keys)
}

enum ExpStep {
    Descend(usize),
    Done(DocValue),
}

struct ExpState<'a> {
    arena: &'a Arena,
    limits: &'a DocLimits,
    used_bytes: usize,
    visiting: BTreeSet<usize>,
    path: Vec<PathSeg>,
    depth: usize,
    frames: Vec<ExpFrame<'a>>,
}

impl<'a> ExpState<'a> {
    fn enter_node(&mut self, cur_id: usize) -> DocResult<ExpStep> {
        let (cur, node) = resolve_alias_target(self.arena, cur_id, &self.visiting, &self.path)?;
        match node {
            ResolvedNode::Null => {
                charge_bytes(&mut self.used_bytes, 4, self.limits, &self.path)?;
                Ok(ExpStep::Done(DocValue::Null))
            }
            ResolvedNode::Bool(b) => {
                charge_bytes(
                    &mut self.used_bytes,
                    if b { 4 } else { 5 },
                    self.limits,
                    &self.path,
                )?;
                Ok(ExpStep::Done(DocValue::Bool(b)))
            }
            ResolvedNode::Int(n) => {
                charge_bytes(&mut self.used_bytes, 8, self.limits, &self.path)?;
                Ok(ExpStep::Done(DocValue::Int(n)))
            }
            ResolvedNode::Float(f) => {
                charge_bytes(&mut self.used_bytes, 8, self.limits, &self.path)?;
                Ok(ExpStep::Done(DocValue::Float(f)))
            }
            ResolvedNode::Text(s) => {
                charge_bytes(
                    &mut self.used_bytes,
                    s.len().saturating_add(2),
                    self.limits,
                    &self.path,
                )?;
                Ok(ExpStep::Done(DocValue::Text(s.to_string())))
            }
            ResolvedNode::Seq(children) => self.open_seq(cur, children),
            ResolvedNode::Map(entries) => self.open_map(cur, entries),
        }
    }

    fn open_seq(&mut self, cur: usize, children: &'a [usize]) -> DocResult<ExpStep> {
        if self.depth >= self.limits.max_doc_depth {
            return Err(make_err(
                ErrorKind::TooDeep,
                Some(format_path(&self.path)),
                "YAML nesting depth limit exceeded",
            ));
        }
        charge_bytes(
            &mut self.used_bytes,
            children.len().saturating_add(2),
            self.limits,
            &self.path,
        )?;
        if let Some(&first_id) = children.first() {
            self.visiting.insert(cur);
            self.depth += 1;
            self.frames.push(ExpFrame::Seq {
                id: cur,
                items: Vec::with_capacity(children.len()),
                children,
                next_idx: 0,
            });
            self.path.push(PathSeg::Index(0));
            return Ok(ExpStep::Descend(first_id));
        }
        Ok(ExpStep::Done(DocValue::List(Vec::new())))
    }

    fn open_map(&mut self, cur: usize, entries: &'a [(usize, usize)]) -> DocResult<ExpStep> {
        if self.depth >= self.limits.max_doc_depth {
            return Err(make_err(
                ErrorKind::TooDeep,
                Some(format_path(&self.path)),
                "YAML nesting depth limit exceeded",
            ));
        }
        charge_bytes(
            &mut self.used_bytes,
            entries.len().saturating_mul(2).saturating_add(2),
            self.limits,
            &self.path,
        )?;
        let keys = resolve_map_keys(
            self.arena,
            entries,
            &self.path,
            self.limits,
            &mut self.used_bytes,
        )?;
        if let Some(&(_, first_v)) = entries.first() {
            self.visiting.insert(cur);
            self.depth += 1;
            let first_k = keys[0].clone();
            self.frames.push(ExpFrame::Map {
                id: cur,
                keys,
                vals: Vec::with_capacity(entries.len()),
                entries,
                next_idx: 0,
            });
            self.path.push(PathSeg::Key(first_k));
            return Ok(ExpStep::Descend(first_v));
        }
        Ok(ExpStep::Done(DocValue::Object(Vec::new())))
    }

    fn close_or_advance(&mut self, frame: ExpFrame<'a>, done: DocValue) -> ExpStep {
        match frame {
            ExpFrame::Seq {
                id,
                mut items,
                children,
                next_idx,
            } => {
                items.push(done);
                let next = next_idx + 1;
                if let Some(&next_child) = children.get(next) {
                    self.path.push(PathSeg::Index(next));
                    self.frames.push(ExpFrame::Seq {
                        id,
                        items,
                        children,
                        next_idx: next,
                    });
                    return ExpStep::Descend(next_child);
                }
                self.visiting.remove(&id);
                self.depth = self.depth.saturating_sub(1);
                ExpStep::Done(DocValue::List(items))
            }
            ExpFrame::Map {
                id,
                keys,
                mut vals,
                entries,
                next_idx,
            } => {
                vals.push(done);
                let next = next_idx + 1;
                if let Some(&(_, next_v)) = entries.get(next) {
                    self.path.push(PathSeg::Key(keys[next].clone()));
                    self.frames.push(ExpFrame::Map {
                        id,
                        keys,
                        vals,
                        entries,
                        next_idx: next,
                    });
                    return ExpStep::Descend(next_v);
                }
                self.visiting.remove(&id);
                self.depth = self.depth.saturating_sub(1);
                ExpStep::Done(DocValue::Object(keys.into_iter().zip(vals).collect()))
            }
        }
    }
}

fn expand_yaml(arena: &Arena, root_id: usize, limits: &DocLimits) -> DocResult<DocValue> {
    let mut state = ExpState {
        arena,
        limits,
        used_bytes: 0,
        visiting: BTreeSet::new(),
        path: Vec::new(),
        depth: 0,
        frames: Vec::new(),
    };
    let mut cur_id = root_id;
    loop {
        let mut done = match state.enter_node(cur_id)? {
            ExpStep::Descend(next_id) => {
                cur_id = next_id;
                continue;
            }
            ExpStep::Done(val) => val,
        };
        state.path.pop();
        loop {
            let Some(frame) = state.frames.pop() else {
                return Ok(done);
            };
            match state.close_or_advance(frame, done) {
                ExpStep::Descend(next_id) => {
                    cur_id = next_id;
                    break;
                }
                ExpStep::Done(val) => {
                    state.path.pop();
                    done = val;
                }
            }
        }
    }
}

pub(crate) fn parse_yaml(input: &str, limits: &DocLimits) -> DocResult<DocValue> {
    if input.len() > limits.max_bytes {
        return Err(make_err(
            ErrorKind::SourceTooLong,
            Some(String::new()),
            "YAML document exceeds maximum byte limit",
        ));
    }
    let lines = preprocess_lines(input)?;
    let (arena, root_id) = parse_blocks(&lines, limits)?;
    expand_yaml(&arena, root_id, limits)
}

fn needs_yaml_quoting(s: &str) -> bool {
    if s.is_empty()
        || s.starts_with([' ', '\t'])
        || s.ends_with([' ', '\t'])
        || matches!(s, "---" | "..." | "~")
    {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "null"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "y"
            | "n"
            | ".inf"
            | "+.inf"
            | "-.inf"
            | ".nan"
    ) {
        return true;
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if (!unsigned.is_empty() && unsigned.bytes().all(|b| b.is_ascii_digit()))
        || s.starts_with("0x")
        || s.starts_with("0o")
        || looks_like_yaml_float(unsigned)
        || s.starts_with(['$', '-', '?'])
    {
        return true;
    }
    s.bytes()
        .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/')))
}

fn write_yaml_str(out: &mut String, s: &str) {
    if needs_yaml_quoting(s) {
        write_json_str(out, s);
    } else {
        out.push_str(s);
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

enum YamlWrite<'a> {
    BlockValue {
        val: &'a DocValue,
        indent: usize,
    },
    MapEntry {
        key: &'a str,
        val: &'a DocValue,
        indent: usize,
        first_inline: bool,
    },
    SeqItem {
        val: &'a DocValue,
        indent: usize,
    },
}

pub(crate) fn format_yaml_object(fields: &[(String, DocValue)]) -> String {
    let mut out = String::new();
    let mut stack: Vec<YamlWrite<'_>> = fields
        .iter()
        .rev()
        .map(|(k, v)| YamlWrite::MapEntry {
            key: k,
            val: v,
            indent: 0,
            first_inline: false,
        })
        .collect();
    while let Some(task) = stack.pop() {
        match task {
            YamlWrite::BlockValue { val, indent } => match val {
                DocValue::List(items) if items.is_empty() => out.push_str(" []\n"),
                DocValue::Object(entries) if entries.is_empty() => out.push_str(" {}\n"),
                DocValue::List(items) => {
                    out.push('\n');
                    for child in items.iter().rev() {
                        stack.push(YamlWrite::SeqItem {
                            val: child,
                            indent: indent + 2,
                        });
                    }
                }
                DocValue::Object(entries) => {
                    out.push('\n');
                    for (k, v) in entries.iter().rev() {
                        stack.push(YamlWrite::MapEntry {
                            key: k,
                            val: v,
                            indent: indent + 2,
                            first_inline: false,
                        });
                    }
                }
                DocValue::Null => out.push_str(" null\n"),
                DocValue::Bool(true) => out.push_str(" true\n"),
                DocValue::Bool(false) => out.push_str(" false\n"),
                DocValue::Int(n) => {
                    let _ = writeln!(out, " {n}");
                }
                DocValue::Float(f) => {
                    out.push(' ');
                    format_float(&mut out, *f);
                    out.push('\n');
                }
                DocValue::Text(s) => {
                    out.push(' ');
                    write_yaml_str(&mut out, s);
                    out.push('\n');
                }
            },
            YamlWrite::MapEntry {
                key,
                val,
                indent,
                first_inline,
            } => {
                if !first_inline {
                    push_indent(&mut out, indent);
                }
                write_yaml_str(&mut out, key);
                out.push(':');
                stack.push(YamlWrite::BlockValue { val, indent });
            }
            YamlWrite::SeqItem { val, indent } => {
                push_indent(&mut out, indent);
                out.push('-');
                match val {
                    DocValue::Object(entries) if !entries.is_empty() => {
                        out.push(' ');
                        for (i, (k, v)) in entries.iter().enumerate().rev() {
                            stack.push(YamlWrite::MapEntry {
                                key: k,
                                val: v,
                                indent: indent + 2,
                                first_inline: i == 0,
                            });
                        }
                    }
                    other => stack.push(YamlWrite::BlockValue { val: other, indent }),
                }
            }
        }
    }
    out
}
