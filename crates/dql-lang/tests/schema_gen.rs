//! Tests for JSON Schema generation and Markdown step reference generation.

use std::collections::BTreeSet;

use dql_lang::{catalogue, json_schema, step_reference_markdown};

#[derive(Clone, Debug)]
enum JKind {
    Null,
    Bool,
    Num,
    Str(String),
    List(Vec<JVal>),
    Obj(Vec<(String, JVal)>),
}

#[derive(Clone, Debug)]
struct JVal {
    kind: JKind,
}

impl JVal {
    fn get(&self, key: &str) -> Option<&JVal> {
        match &self.kind {
            JKind::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match &self.kind {
            JKind::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[JVal]> {
        match &self.kind {
            JKind::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

enum Frame {
    Arr(Vec<JVal>),
    Obj(Vec<(String, JVal)>, Option<String>, BTreeSet<String>),
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_str(input: &str, pos: &mut usize) -> Result<String, String> {
    let bytes = input.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err(format!("expected quote at {pos}"));
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if b < 0x20 {
            return Err(format!("unescaped control char at {pos}"));
        }
        if b == b'\\' {
            *pos += 1;
            let esc = *bytes.get(*pos).ok_or("truncated escape")?;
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
                    let hex = input.get(*pos..*pos + 4).ok_or("truncated unicode")?;
                    let code = u16::from_str_radix(hex, 16).map_err(|_| "bad unicode")?;
                    *pos += 4;
                    if (0xD800..=0xDBFF).contains(&code) {
                        if input.get(*pos..*pos + 2) != Some("\\u") {
                            return Err("lone high surrogate".into());
                        }
                        *pos += 2;
                        let lo_hex = input.get(*pos..*pos + 4).ok_or("truncated low surrogate")?;
                        let lo = u16::from_str_radix(lo_hex, 16).map_err(|_| "bad low")?;
                        *pos += 4;
                        if !(0xDC00..=0xDFFF).contains(&lo) {
                            return Err("invalid low surrogate".into());
                        }
                        let full =
                            0x10000 + ((u32::from(code - 0xD800) << 10) | u32::from(lo - 0xDC00));
                        out.push(char::from_u32(full).ok_or("bad scalar")?);
                    } else if (0xDC00..=0xDFFF).contains(&code) {
                        return Err("lone low surrogate".into());
                    } else {
                        out.push(char::from_u32(u32::from(code)).ok_or("bad scalar")?);
                    }
                }
                _ => return Err(format!("invalid escape byte {esc}")),
            }
        } else {
            let ch = input[*pos..].chars().next().ok_or("bad utf8")?;
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err("unterminated string".into())
}

fn parse_strict_number(bytes: &[u8], pos: &mut usize) -> Result<JVal, String> {
    let start = *pos;
    if bytes[*pos] == b'-' {
        *pos += 1;
    }
    if bytes.get(*pos) == Some(&b'0') {
        *pos += 1;
    } else if bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    } else {
        return Err(format!("bad number at {start}"));
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err("bad fraction".into());
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        if !bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            return Err("bad exponent".into());
        }
        while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
    }
    Ok(JVal { kind: JKind::Num })
}

fn parse_strict_scalar(input: &str, pos: &mut usize) -> Result<JVal, String> {
    let bytes = input.as_bytes();
    let b = *bytes.get(*pos).ok_or("unexpected eof")?;
    match b {
        b'"' => Ok(JVal {
            kind: JKind::Str(parse_str(input, pos)?),
        }),
        b't' if input[*pos..].starts_with("true") => {
            *pos += 4;
            Ok(JVal { kind: JKind::Bool })
        }
        b'f' if input[*pos..].starts_with("false") => {
            *pos += 5;
            Ok(JVal { kind: JKind::Bool })
        }
        b'n' if input[*pos..].starts_with("null") => {
            *pos += 4;
            Ok(JVal { kind: JKind::Null })
        }
        b'-' | b'0'..=b'9' => parse_strict_number(bytes, pos),
        _ => Err(format!("unexpected byte {b} at {pos}")),
    }
}

fn parse_strict_json(input: &str) -> Result<JVal, String> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut frames: Vec<Frame> = Vec::new();
    loop {
        skip_ws(bytes, &mut pos);
        let b = *bytes.get(pos).ok_or("unexpected eof")?;
        let val = match b {
            b'[' => {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if bytes.get(pos) == Some(&b']') {
                    pos += 1;
                    JVal {
                        kind: JKind::List(Vec::new()),
                    }
                } else {
                    frames.push(Frame::Arr(Vec::new()));
                    continue;
                }
            }
            b'{' => {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if bytes.get(pos) == Some(&b'}') {
                    pos += 1;
                    JVal {
                        kind: JKind::Obj(Vec::new()),
                    }
                } else {
                    let key = parse_str(input, &mut pos)?;
                    skip_ws(bytes, &mut pos);
                    if bytes.get(pos) != Some(&b':') {
                        return Err("expected colon".into());
                    }
                    pos += 1;
                    let mut seen = BTreeSet::new();
                    seen.insert(key.clone());
                    frames.push(Frame::Obj(Vec::new(), Some(key), seen));
                    continue;
                }
            }
            _ => parse_strict_scalar(input, &mut pos)?,
        };
        let mut finished = val;
        loop {
            let Some(top) = frames.last_mut() else {
                skip_ws(bytes, &mut pos);
                if pos != bytes.len() {
                    return Err("trailing tokens".into());
                }
                return Ok(finished);
            };
            match top {
                Frame::Arr(items) => items.push(finished),
                Frame::Obj(fields, pending, _) => {
                    fields.push((pending.take().unwrap(), finished));
                }
            }
            skip_ws(bytes, &mut pos);
            let next = *bytes.get(pos).ok_or("unexpected eof in container")?;
            if next == b',' {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if let Some(Frame::Obj(_, pending, seen)) = frames.last_mut() {
                    let key = parse_str(input, &mut pos)?;
                    if !seen.insert(key.clone()) {
                        return Err(format!("duplicate key {key}"));
                    }
                    skip_ws(bytes, &mut pos);
                    if bytes.get(pos) != Some(&b':') {
                        return Err("expected colon".into());
                    }
                    pos += 1;
                    *pending = Some(key);
                }
                break;
            }
            match frames.pop().unwrap() {
                Frame::Arr(items) => {
                    if next != b']' {
                        return Err("expected ]".into());
                    }
                    pos += 1;
                    finished = JVal {
                        kind: JKind::List(items),
                    };
                }
                Frame::Obj(fields, _, _) => {
                    if next != b'}' {
                        return Err("expected }".into());
                    }
                    pos += 1;
                    finished = JVal {
                        kind: JKind::Obj(fields),
                    };
                }
            }
        }
    }
}

fn collect_strings(val: &JVal, out: &mut BTreeSet<String>) {
    let mut stack = vec![val];
    while let Some(cur) = stack.pop() {
        match &cur.kind {
            JKind::Str(s) => {
                out.insert(s.clone());
            }
            JKind::List(items) => {
                for item in items {
                    stack.push(item);
                }
            }
            JKind::Obj(fields) => {
                for (k, v) in fields {
                    out.insert(k.clone());
                    stack.push(v);
                }
            }
            JKind::Null | JKind::Bool | JKind::Num => {}
        }
    }
}

fn collect_refs(val: &JVal, out: &mut BTreeSet<String>) {
    let mut stack = vec![val];
    while let Some(cur) = stack.pop() {
        match &cur.kind {
            JKind::List(items) => {
                for item in items {
                    stack.push(item);
                }
            }
            JKind::Obj(fields) => {
                for (k, v) in fields {
                    if k == "$ref"
                        && let Some(r) = v.as_str()
                    {
                        out.insert(r.to_string());
                    }
                    stack.push(v);
                }
            }
            JKind::Null | JKind::Bool | JKind::Num | JKind::Str(_) => {}
        }
    }
}

fn resolve_def<'a>(defs: &'a JVal, node: &'a JVal) -> &'a JVal {
    let mut cur = node;
    for _ in 0..8 {
        if let Some(r) = cur.get("$ref").and_then(JVal::as_str)
            && let Some(name) = r.strip_prefix("#/$defs/")
            && let Some(target) = defs.get(name)
        {
            cur = target;
            continue;
        }
        return cur;
    }
    cur
}

fn has_schema_type(defs: &JVal, node: &JVal) -> bool {
    let target = resolve_def(defs, node);
    target.get("type").is_some()
        || target.get("oneOf").is_some()
        || target.get("anyOf").is_some()
        || target.get("allOf").is_some()
        || target.get("enum").is_some()
}

fn flag_matches(section_lower: &str, labels: &[&str], expected: bool) -> bool {
    let want_tokens = if expected {
        &["yes", "true"][..]
    } else {
        &["no", "false"][..]
    };
    for line in section_lower.lines() {
        for label in labels {
            if let Some(rest) = line.find(label).map(|idx| &line[idx + label.len()..]) {
                let first_word = rest
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .find(|w| !w.is_empty());
                if let Some(word) = first_word
                    && want_tokens.contains(&word)
                {
                    return true;
                }
            }
        }
    }
    false
}

#[test]
fn json_schema_is_valid_draft_2020_12_and_covers_all_49_steps() {
    let schema_text = json_schema();
    assert!(
        !schema_text.is_empty(),
        "json_schema() returned empty string"
    );
    assert!(
        !schema_text.contains('\u{2014}'),
        "em dash forbidden in schema"
    );

    let parsed = parse_strict_json(&schema_text)
        .unwrap_or_else(|e| panic!("json_schema() is not valid strict JSON: {e}"));
    assert_eq!(
        parsed.get("$schema").and_then(JVal::as_str),
        Some("https://json-schema.org/draft/2020-12/schema")
    );
    let one_of = parsed
        .get("oneOf")
        .and_then(JVal::as_list)
        .expect("top-level oneOf for pipe and classic required");
    assert_eq!(one_of.len(), 2);

    let mut all_tokens = BTreeSet::new();
    collect_strings(&parsed, &mut all_tokens);

    let cat = catalogue();
    assert_eq!(cat.len(), 49);
    for info in cat {
        assert!(
            all_tokens.contains(info.op),
            "json_schema() missing step op {}",
            info.op
        );
    }

    for required_token in [
        "field", "op", "value", "and", "or", "not", "expr", "string", "int32", "int64", "float",
        "bool", "datetime", "viz", "type", "config", "autoViz", "insert", "update", "upsert",
        "delete", "$text", "$param", "$json",
    ] {
        assert!(
            all_tokens.contains(required_token),
            "json_schema() missing token {required_token}"
        );
    }

    check_schema_refs_and_classic(&parsed, one_of);
}

fn check_schema_refs_and_classic(parsed: &JVal, one_of: &[JVal]) {
    // L7 & L8: every $ref resolves, $defs/wrappers is referenced, pipeDocument does not require
    // "pipe", and classicDocument defines typed properties for join/computed/groupBy/aggregate/select/orderBy.
    let defs = parsed.get("$defs").expect("json_schema() missing $defs");
    let mut refs = BTreeSet::new();
    collect_refs(parsed, &mut refs);
    assert!(!refs.is_empty(), "expected at least one $ref in schema");
    for r in &refs {
        let name = r
            .strip_prefix("#/$defs/")
            .unwrap_or_else(|| panic!("unexpected $ref format: {r}"));
        assert!(defs.get(name).is_some(), "unresolved $ref target {r}");
    }
    assert!(
        defs.get("wrappers").is_some(),
        "expected $defs/wrappers to exist"
    );
    assert!(
        refs.contains("#/$defs/wrappers"),
        "$defs/wrappers is unused; expected at least one $ref to #/$defs/wrappers"
    );

    let pipe_doc = defs
        .get("pipeDocument")
        .or_else(|| Some(resolve_def(defs, &one_of[0])))
        .expect("missing pipeDocument schema");
    if let Some(req) = pipe_doc.get("required").and_then(JVal::as_list) {
        assert!(
            !req.iter().any(|v| v.as_str() == Some("pipe")),
            "pipeDocument must not require \"pipe\" (doc_read.rs treats it as optional)"
        );
    }

    let classic_doc = defs
        .get("classicDocument")
        .or_else(|| Some(resolve_def(defs, &one_of[1])))
        .expect("missing classicDocument schema");
    let classic_props = classic_doc
        .get("properties")
        .expect("classicDocument missing properties");
    for prop in [
        "join",
        "computed",
        "groupBy",
        "aggregate",
        "select",
        "orderBy",
    ] {
        let entry = classic_props
            .get(prop)
            .unwrap_or_else(|| panic!("classicDocument missing property {prop}"));
        let resolved = resolve_def(defs, entry);
        assert_eq!(
            resolved.get("type").and_then(JVal::as_str),
            Some("array"),
            "classicDocument.properties.{prop} must be typed as array"
        );
        let items = resolved
            .get("items")
            .unwrap_or_else(|| panic!("classicDocument.properties.{prop} missing items schema"));
        assert!(
            has_schema_type(defs, items),
            "classicDocument.properties.{prop}.items must define a schema type"
        );
        if matches!(prop, "join" | "computed" | "aggregate" | "orderBy") {
            let item_resolved = resolve_def(defs, items);
            let has_props = item_resolved
                .get("properties")
                .is_some_and(|p| matches!(&p.kind, JKind::Obj(f) if !f.is_empty()));
            assert!(
                has_props,
                "classicDocument.properties.{prop}.items must define non-empty object properties"
            );
        }
    }
}

const STEP_KEYS: &[(&str, &[&str])] = &[
    ("filter", &["where"]),
    ("project", &["select", "drop"]),
    ("rename", &["map"]),
    ("drop", &["columns"]),
    ("compute", &["as", "expr", "kind", "formula"]),
    ("sheet", &["formulas", "onError", "columnBudgetBytes"]),
    ("transform", &["compute", "drop", "replace"]),
    ("cast", &["casts"]),
    ("dropNulls", &["columns", "any"]),
    (
        "fillNulls",
        &["columns", "method", "value", "partitionBy", "orderBy"],
    ),
    ("flatten", &["field", "as", "indexAs", "preserveEmpty"]),
    ("unnestObject", &["field", "prefix", "drop"]),
    ("nest", &["by", "into", "include"]),
    (
        "pivot",
        &[
            "columnKey",
            "valueField",
            "rowKeys",
            "aggregate",
            "fillValue",
            "prefix",
        ],
    ),
    ("unpivot", &["nameAs", "valueAs", "idCols", "valueCols"]),
    ("distinct", &["by"]),
    ("dedupe", &["by", "keep", "orderBy"]),
    ("sample", &["n", "ratio", "seed", "method"]),
    ("assert", &["expr", "scope", "message"]),
    ("timeBucket", &["field", "interval", "as", "tz", "origin"]),
    (
        "gapfill",
        &[
            "field", "interval", "start", "end", "method", "value", "groupBy", "carry",
        ],
    ),
    ("sort", &["by"]),
    ("limit", &["n"]),
    ("skip", &["n"]),
    ("topPerGroup", &["n", "by", "partitionBy"]),
    ("groupBy", &["keys"]),
    ("aggregate", &["aggs", "keys"]),
    (
        "histogram",
        &["field", "bins", "min", "max", "asCount", "asStart", "asEnd"],
    ),
    (
        "window",
        &[
            "fn",
            "as",
            "orderBy",
            "field",
            "partitionBy",
            "offset",
            "default",
        ],
    ),
    (
        "lookup",
        &[
            "dataset",
            "on",
            "as",
            "select",
            "mode",
            "where",
            "limit",
            "cacheTtlMs",
        ],
    ),
    (
        "join",
        &["type", "dataset", "on", "as", "select", "where", "limit"],
    ),
    (
        "asofJoin",
        &[
            "dataset",
            "leftTime",
            "rightTime",
            "leftKey",
            "rightKey",
            "direction",
            "tolerance",
            "as",
            "select",
            "where",
            "limit",
        ],
    ),
    ("crossJoin", &["dataset", "as", "select", "where", "limit"]),
    ("intersect", &["sources", "by"]),
    ("except", &["left", "right", "by"]),
    ("merge", &["sources"]),
    ("branch", &["when", "then", "else"]),
    ("tap", &["label"]),
    (
        "callFunction",
        &["name", "args", "as", "mode", "pure", "literalArgs"],
    ),
    (
        "callApp",
        &[
            "appId",
            "method",
            "payload",
            "capability",
            "batch",
            "dataset",
        ],
    ),
    ("algo", &["name", "params"]),
    ("asOf", &["at"]),
    ("match", &["columns", "for", "as"]),
    ("near", &["field", "to", "within", "as"]),
    (
        "walk",
        &[
            "links",
            "direction",
            "depth",
            "depthFrom",
            "rule",
            "path",
            "budget",
            "start",
            "to",
            "as",
        ],
    ),
    (
        "with",
        &["link", "as", "select", "where", "orderBy", "limit"],
    ),
    ("set", &["set"]),
    ("rows", &["rows"]),
    ("returning", &["columns"]),
];

fn spot_check_keys(op: &str) -> &'static [&'static str] {
    STEP_KEYS
        .iter()
        .find(|(name, _)| *name == op)
        .map_or_else(|| panic!("unhandled step {op} in key table"), |(_, k)| *k)
}

#[test]
fn step_reference_markdown_matches_catalogue_order_aliases_keys_and_flags() {
    let md = step_reference_markdown();
    assert!(
        !md.is_empty(),
        "step_reference_markdown() returned empty string"
    );
    assert!(!md.contains('\u{2014}'), "em dash forbidden in markdown");

    let cat = catalogue();
    assert_eq!(cat.len(), 49);

    let mut positions: Vec<usize> = Vec::with_capacity(cat.len());
    let mut offset = 0usize;
    let lines: Vec<(usize, &str)> = md
        .split_inclusive('\n')
        .map(|line| {
            let start = offset;
            offset += line.len();
            (start, line)
        })
        .collect();

    for info in cat {
        let needle = format!("`{}`", info.op);
        let found = lines
            .iter()
            .find(|(_, line)| line.starts_with('#') && line.contains(&needle))
            .map_or_else(
                || panic!("missing heading for step {needle}"),
                |(start, _)| *start,
            );
        if let Some(&prev) = positions.last() {
            assert!(
                found > prev,
                "step {} appeared out of catalogue order",
                info.op
            );
        }
        positions.push(found);
    }

    for (idx, info) in cat.iter().enumerate() {
        let start = positions[idx];
        let end = positions.get(idx + 1).copied().unwrap_or(md.len());
        let section = &md[start..end];
        let section_lower = section.to_ascii_lowercase();

        for alias in info.aliases {
            assert!(
                section.contains(alias),
                "step {} section missing alias {alias}",
                info.op
            );
        }
        assert!(
            flag_matches(&section_lower, &["streams"], info.streams),
            "step {} streams={} not reflected in:\n{section}",
            info.op,
            info.streams
        );
        assert!(
            flag_matches(&section_lower, &["calls_out", "calls out"], info.calls_out),
            "step {} calls_out={} not reflected in:\n{section}",
            info.op,
            info.calls_out
        );
        assert!(
            flag_matches(
                &section_lower,
                &["lotaki_only", "lotaki only"],
                info.lotaki_only
            ),
            "step {} lotaki_only={} not reflected in:\n{section}",
            info.op,
            info.lotaki_only
        );
        assert!(
            flag_matches(
                &section_lower,
                &["write_only", "write only"],
                info.write_only
            ),
            "step {} write_only={} not reflected in:\n{section}",
            info.op,
            info.write_only
        );
        for key in spot_check_keys(info.op) {
            assert!(
                section.contains(&format!("`{key}`")),
                "step {} section missing key `{key}`",
                info.op
            );
        }
    }
}
