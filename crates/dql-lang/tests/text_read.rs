//! Tests for DQL text reading, spans, warnings, limits, privacy, and spec case files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use dql_lang::{
    CallArg, CompareOp, ComputeSource, Condition, DocLimits, DqlError, ErrorKind, Expand,
    FlagOrList, Head, InList, Literal, NearTarget, Operand, ParamOr, ParamType, Place, Plan,
    PlanOptions, ReadText, Source, Step, TestOp, TextLimits, UnknownKeyPolicy, WalkStart,
    WarningKind, WriteHead, read_json, read_text,
};

#[derive(Clone, Debug)]
struct JField<'a> {
    key: String,
    val: JVal<'a>,
}

#[derive(Clone, Debug)]
struct JVal<'a> {
    raw: &'a str,
    kind: JKind<'a>,
}

#[derive(Clone, Debug)]
enum JKind<'a> {
    Str(String),
    List(Vec<JVal<'a>>),
    Obj(Vec<JField<'a>>),
    Atom,
}

impl<'a> JVal<'a> {
    fn get(&self, key: &str) -> Option<&JVal<'a>> {
        match &self.kind {
            JKind::Obj(fields) => fields.iter().find(|f| f.key == key).map(|f| &f.val),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match &self.kind {
            JKind::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_usize(&self) -> Option<usize> {
        match &self.kind {
            JKind::Atom => self.raw.parse::<usize>().ok(),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[JVal<'a>]> {
        match &self.kind {
            JKind::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

enum Frame<'a> {
    Arr {
        start: usize,
        items: Vec<JVal<'a>>,
    },
    Obj {
        start: usize,
        fields: Vec<JField<'a>>,
        pending_key: Option<String>,
    },
}

fn parse_jstr(input: &str, pos: &mut usize) -> String {
    let bytes = input.as_bytes();
    assert_eq!(bytes[*pos], b'"');
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            *pos += 1;
            return out;
        }
        if b == b'\\' {
            *pos += 1;
            let esc = bytes[*pos];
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
                    let hi = u16::from_str_radix(&input[*pos..*pos + 4], 16).unwrap();
                    *pos += 4;
                    if (0xD800..=0xDBFF).contains(&hi) {
                        assert_eq!(&input[*pos..*pos + 2], "\\u");
                        *pos += 2;
                        let lo = u16::from_str_radix(&input[*pos..*pos + 4], 16).unwrap();
                        *pos += 4;
                        let code =
                            0x10000 + ((u32::from(hi - 0xD800) << 10) | u32::from(lo - 0xDC00));
                        out.push(char::from_u32(code).unwrap());
                    } else {
                        out.push(char::from_u32(u32::from(hi)).unwrap());
                    }
                }
                other => panic!("unexpected escape: {other}"),
            }
        } else {
            let ch = input[*pos..].chars().next().unwrap();
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    panic!("unterminated string in fixture");
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn read_json_atom<'a>(input: &'a str, pos: &mut usize) -> JVal<'a> {
    let bytes = input.as_bytes();
    if bytes[*pos] == b'"' {
        let start = *pos;
        let s = parse_jstr(input, pos);
        JVal {
            raw: &input[start..*pos],
            kind: JKind::Str(s),
        }
    } else {
        let start = *pos;
        while *pos < bytes.len()
            && !matches!(
                bytes[*pos],
                b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
            )
        {
            *pos += 1;
        }
        JVal {
            raw: &input[start..*pos],
            kind: JKind::Atom,
        }
    }
}

fn close_frame<'a>(input: &'a str, frame: Frame<'a>, pos: &mut usize, next: u8) -> JVal<'a> {
    match frame {
        Frame::Arr { start, items } => {
            assert_eq!(next, b']');
            *pos += 1;
            JVal {
                raw: &input[start..*pos],
                kind: JKind::List(items),
            }
        }
        Frame::Obj { start, fields, .. } => {
            assert_eq!(next, b'}');
            *pos += 1;
            JVal {
                raw: &input[start..*pos],
                kind: JKind::Obj(fields),
            }
        }
    }
}

fn parse_jval(input: &str) -> JVal<'_> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut frames: Vec<Frame<'_>> = Vec::new();
    loop {
        skip_ws(bytes, &mut pos);
        let val = match bytes[pos] {
            b'[' => {
                let start = pos;
                pos += 1;
                skip_ws(bytes, &mut pos);
                if bytes[pos] == b']' {
                    pos += 1;
                    JVal {
                        raw: &input[start..pos],
                        kind: JKind::List(Vec::new()),
                    }
                } else {
                    frames.push(Frame::Arr {
                        start,
                        items: Vec::new(),
                    });
                    continue;
                }
            }
            b'{' => {
                let start = pos;
                pos += 1;
                skip_ws(bytes, &mut pos);
                if bytes[pos] == b'}' {
                    pos += 1;
                    JVal {
                        raw: &input[start..pos],
                        kind: JKind::Obj(Vec::new()),
                    }
                } else {
                    let key = parse_jstr(input, &mut pos);
                    skip_ws(bytes, &mut pos);
                    assert_eq!(bytes[pos], b':');
                    pos += 1;
                    frames.push(Frame::Obj {
                        start,
                        fields: Vec::new(),
                        pending_key: Some(key),
                    });
                    continue;
                }
            }
            _ => read_json_atom(input, &mut pos),
        };
        let mut finished = val;
        loop {
            let Some(top) = frames.last_mut() else {
                skip_ws(bytes, &mut pos);
                assert_eq!(pos, bytes.len());
                return finished;
            };
            match top {
                Frame::Arr { items, .. } => items.push(finished),
                Frame::Obj {
                    fields,
                    pending_key,
                    ..
                } => {
                    fields.push(JField {
                        key: pending_key.take().unwrap(),
                        val: finished,
                    });
                }
            }
            skip_ws(bytes, &mut pos);
            let next = bytes[pos];
            if next == b',' {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if let Some(Frame::Obj { pending_key, .. }) = frames.last_mut() {
                    let key = parse_jstr(input, &mut pos);
                    skip_ws(bytes, &mut pos);
                    assert_eq!(bytes[pos], b':');
                    pos += 1;
                    *pending_key = Some(key);
                }
                break;
            }
            finished = close_frame(input, frames.pop().unwrap(), &mut pos, next);
        }
    }
}

fn cases_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec/cases/dql")
}

fn load_cases(file: &str) -> String {
    fs::read_to_string(cases_dir().join(file)).unwrap()
}

fn expect_ok(input: &str) -> ReadText {
    read_text(input, &TextLimits::CRATE)
        .unwrap_or_else(|e| panic!("expected ok for {input:?}, got {e:?}"))
}

fn expect_err_kind(input: &str, kind: ErrorKind) -> Vec<DqlError> {
    let errs = read_text(input, &TextLimits::CRATE)
        .expect_err(&format!("expected error {kind:?} for {input:?}"));
    assert_eq!(
        errs[0].kind, kind,
        "expected first error {kind:?} for {input:?}, got {errs:?}"
    );
    errs
}

fn first_filter_value(plan: &Plan) -> &Operand {
    match &plan.pipe[0].step {
        Step::Filter {
            filter:
                Condition::Test {
                    op: TestOp::Compare(_, val),
                    ..
                },
        } => val,
        other => panic!("expected Filter compare, got {other:?}"),
    }
}

fn doc_plan(raw_json: &str) -> Plan {
    read_json(raw_json, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .unwrap_or_else(|e| panic!("fixture JSON failed read_json: {e:?}\n{raw_json}"))
        .plan
}

fn line_col_at(input: &str, byte_offset: usize) -> (u32, u32) {
    let mut line = 1u32;
    let mut col = 1u32;
    for (idx, ch) in input.char_indices() {
        if idx == byte_offset {
            return (line, col);
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    assert_eq!(byte_offset, input.len());
    (line, col)
}

#[test]
fn text_limits_constants_match_spec() {
    assert_eq!(
        TextLimits::CRATE,
        TextLimits {
            max_bytes: 1_048_576,
            max_pipe_depth: 8,
            max_condition_depth: 64,
        }
    );
    assert_eq!(
        TextLimits::LOTAKI,
        TextLimits {
            max_bytes: 262_144,
            max_pipe_depth: 8,
            max_condition_depth: 64,
        }
    );
}

#[test]
fn text_json_all_87_valid_cases_match_document() {
    let raw = load_cases("text.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut checked = 0usize;

    for case in cases {
        let Some(doc) = case.get("document") else {
            continue;
        };
        if doc.raw == "null" {
            continue;
        }
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let text = case.get("text").and_then(JVal::as_str).unwrap();
        let got = read_text(text, &TextLimits::CRATE)
            .unwrap_or_else(|e| panic!("text.json :: {name} failed: {e:?}"));
        assert!(
            got.warnings.is_empty(),
            "text.json :: {name} emitted warnings: {:?}",
            got.warnings
        );
        let want = doc_plan(doc.raw);
        assert_eq!(
            got.plan.normalize(),
            want.normalize(),
            "text.json :: {name} plan mismatch for {text:?}"
        );
        checked += 1;
    }

    assert_eq!(checked, 87);
}

#[test]
fn text_json_all_79_error_cases_match_kind_and_offset() {
    let raw = load_cases("text.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut checked = 0usize;

    for case in cases {
        let Some(err_name) = case.get("error").and_then(JVal::as_str) else {
            continue;
        };
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let text = case.get("text").and_then(JVal::as_str).unwrap();
        let at = case.get("at").and_then(JVal::as_usize).unwrap();
        let errs = read_text(text, &TextLimits::CRATE)
            .expect_err(&format!("text.json :: {name} should fail with {err_name}"));
        assert_eq!(
            errs[0].kind.name(),
            err_name,
            "text.json :: {name}: expected {err_name}, got {errs:?}"
        );
        match errs[0].at {
            Some(Place::Text(span)) => {
                assert_eq!(
                    span.offset, at,
                    "text.json :: {name}: expected offset {at}, got {span:?}"
                );
                assert!(span.line >= 1 && span.column >= 1);
            }
            ref other => panic!("text.json :: {name}: expected Place::Text, got {other:?}"),
        }
        checked += 1;
    }

    assert_eq!(checked, 79);
}

#[test]
fn pipeline_json_all_12_text_cases() {
    let raw = load_cases("pipeline.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut total = 0usize;
    let mut reading_errs = 0usize;

    for case in cases {
        let Some(text) = case.get("text").and_then(JVal::as_str) else {
            continue;
        };
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        total += 1;
        if case.get("stops_at").and_then(JVal::as_str) == Some("reading") {
            let expected = case
                .get("expect")
                .and_then(|e| e.get("error"))
                .and_then(JVal::as_str)
                .unwrap();
            let errs = read_text(text, &TextLimits::CRATE)
                .expect_err(&format!("pipeline.json :: {name} should fail reading"));
            assert_eq!(
                errs[0].kind.name(),
                expected,
                "pipeline.json :: {name}: expected {expected}, got {errs:?}"
            );
            reading_errs += 1;
        } else {
            let doc = case.get("document").unwrap();
            let got = expect_ok(text);
            assert!(got.warnings.is_empty(), "pipeline.json :: {name} warnings");
            assert_eq!(
                got.plan.normalize(),
                doc_plan(doc.raw).normalize(),
                "pipeline.json :: {name} mismatch"
            );
        }
    }

    assert_eq!(total, 12);
    assert_eq!(reading_errs, 4);
}

#[test]
fn parameters_json_all_11_text_cases() {
    let raw = load_cases("parameters.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut total = 0usize;

    for case in cases {
        let Some(text) = case.get("text").and_then(JVal::as_str) else {
            continue;
        };
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc = case.get("document").unwrap();
        let got = expect_ok(text);
        assert!(
            got.warnings.is_empty(),
            "parameters.json :: {name} warnings: {:?}",
            got.warnings
        );
        assert_eq!(
            got.plan.normalize(),
            doc_plan(doc.raw).normalize(),
            "parameters.json :: {name} mismatch"
        );
        if name == "a text that looks like one" {
            assert_eq!(
                first_filter_value(&got.plan),
                &Operand::Literal(Literal::Text("$x".to_string()))
            );
        }
        total += 1;
    }

    assert_eq!(total, 11);
}

#[test]
fn warnings_json_all_8_text_cases() {
    let raw = load_cases("warnings.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut total = 0usize;

    for case in cases {
        let Some(text) = case.get("text").and_then(JVal::as_str) else {
            continue;
        };
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc = case.get("document").unwrap();
        let got = expect_ok(text);
        assert_eq!(
            got.plan.normalize(),
            doc_plan(doc.raw).normalize(),
            "warnings.json :: {name} mismatch"
        );
        if name == "a comment that hides a step" {
            assert_eq!(got.warnings.len(), 1, "expected one warning for {name}");
            let w = &got.warnings[0];
            assert_eq!(w.kind, WarningKind::CommentHidesSteps);
            let comment = "-- dearest first | limit 1";
            let offset = text.find(comment).unwrap();
            let (line, col) = line_col_at(text, offset);
            assert_eq!(
                w.at,
                Some(Place::Text(dql_lang::Span {
                    line,
                    column: col,
                    length: u32::try_from(comment.chars().count()).unwrap(),
                    offset,
                }))
            );
            assert!(!w.message.contains("dearest"));
            assert!(!w.message.contains("limit 1"));
        } else {
            assert!(
                got.warnings.is_empty(),
                "warnings.json :: {name} should have no read_text warnings, got {:?}",
                got.warnings
            );
        }
        total += 1;
    }

    assert_eq!(total, 8);
}

#[test]
fn errors_json_all_12_text_cases() {
    let raw = load_cases("errors.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut total = 0usize;

    for case in cases {
        let Some(text) = case.get("text").and_then(JVal::as_str) else {
            continue;
        };
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        total += 1;
        if let Some(setup) = case.get("setup") {
            if let Some(after) = setup.get("spaces_after").and_then(JVal::as_usize) {
                assert_eq!(after, TextLimits::LOTAKI.max_bytes);
                let mut padded = String::with_capacity(text.len() + after);
                padded.push_str(text);
                padded.extend(std::iter::repeat_n(' ', after));
                let errs = read_text(&padded, &TextLimits::LOTAKI).unwrap_err();
                assert_eq!(errs[0].kind, ErrorKind::SourceTooLong);
                continue;
            }
            if let Some(to) = setup.get("spaces_to").and_then(JVal::as_usize) {
                assert_eq!(to, TextLimits::LOTAKI.max_bytes);
                let mut padded = String::with_capacity(to);
                padded.push_str(text);
                padded.extend(std::iter::repeat_n(' ', to - text.len()));
                assert_eq!(padded.len(), to);
                let got = read_text(&padded, &TextLimits::LOTAKI).unwrap();
                let plain = expect_ok(text);
                assert_eq!(got.plan.normalize(), plain.plan.normalize());
                continue;
            }
        }
        if let Some(doc) = case.get("document") {
            let got = expect_ok(text);
            assert_eq!(
                got.plan.normalize(),
                doc_plan(doc.raw).normalize(),
                "errors.json :: {name} mismatch"
            );
        } else {
            let expected = case
                .get("expect")
                .and_then(|e| e.get("error"))
                .and_then(JVal::as_str)
                .unwrap();
            let errs = read_text(text, &TextLimits::CRATE)
                .expect_err(&format!("errors.json :: {name} should fail"));
            assert_eq!(errs[0].kind.name(), expected);
            assert!(matches!(errs[0].at, Some(Place::Text(_))));
        }
    }

    assert_eq!(total, 12);
}

#[test]
fn all_other_53_spec_files_and_all_39_stops_at_reading_cases() {
    let skip: BTreeSet<&str> = [
        "text.json",
        "round_trip.json",
        "classic.json",
        "pipeline.json",
        "parameters.json",
        "warnings.json",
        "errors.json",
    ]
    .into_iter()
    .collect();

    let mut entries: Vec<_> = fs::read_dir(cases_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    entries.sort();
    assert_eq!(entries.len(), 60);

    let mut other_files = 0usize;
    let mut matched_docs = 0usize;
    let mut all_reading_errors = 0usize;

    for path in entries {
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        let text_json = fs::read_to_string(&path).unwrap();
        let root = parse_jval(&text_json);
        let cases = root.get("cases").unwrap().as_list().unwrap();
        let is_other = !skip.contains(name.as_str());
        if is_other {
            other_files += 1;
        }

        for case in cases {
            let Some(query_text) = case.get("text").and_then(JVal::as_str) else {
                continue;
            };
            let case_name = case.get("name").and_then(JVal::as_str).unwrap();
            if case.get("stops_at").and_then(JVal::as_str) == Some("reading") {
                let expected = case
                    .get("expect")
                    .and_then(|e| e.get("error"))
                    .and_then(JVal::as_str)
                    .unwrap();
                let errs = read_text(query_text, &TextLimits::CRATE)
                    .expect_err(&format!("{name} :: {case_name} should fail reading"));
                assert_eq!(
                    errs[0].kind.name(),
                    expected,
                    "{name} :: {case_name}: expected {expected}, got {errs:?}"
                );
                all_reading_errors += 1;
                continue;
            }
            if is_other && let Some(doc) = case.get("document") {
                // `update.json` `"no set"` is only a `Plan::check()` error; `read_text` parses it.
                let got = read_text(query_text, &TextLimits::CRATE).unwrap_or_else(|e| {
                    panic!("{name} :: {case_name} failed read_text: {e:?}\n{query_text}")
                });
                assert_eq!(
                    got.plan.normalize(),
                    doc_plan(doc.raw).normalize(),
                    "{name} :: {case_name} plan mismatch\n{query_text}"
                );
                matched_docs += 1;
            }
        }
    }

    assert_eq!(other_files, 53);
    assert_eq!(all_reading_errors, 39);
    assert_eq!(matched_docs, 509);
}

#[test]
fn utf8_multibyte_span_accuracy() {
    let err_input = "source asset\r\n| where é中😀 == 1\n| where a = 2";
    let errs = expect_err_kind(err_input, ErrorKind::UnknownOperator);
    let eq_off = err_input.find("= 2").unwrap();
    let (line, column) = line_col_at(err_input, eq_off);
    assert_eq!(
        errs[0].at,
        Some(Place::Text(dql_lang::Span {
            line,
            column,
            length: 1,
            offset: eq_off,
        }))
    );

    let name_err = "source asset | where é中😀 foo 1";
    let errs2 = expect_err_kind(name_err, ErrorKind::UnknownOperator);
    let foo_off = name_err.find("foo").unwrap();
    let (l2, c2) = line_col_at(name_err, foo_off);
    assert_eq!(
        errs2[0].at,
        Some(Place::Text(dql_lang::Span {
            line: l2,
            column: c2,
            length: 3,
            offset: foo_off,
        }))
    );

    let warn_input = "source asset\n| where name == \"é中😀\" -- 注释 | limit 1\n| select id";
    let got = expect_ok(warn_input);
    assert_eq!(got.warnings.len(), 1);
    assert_eq!(got.warnings[0].kind, WarningKind::CommentHidesSteps);
    let comment = "-- 注释 | limit 1";
    let c_off = warn_input.find(comment).unwrap();
    let (cl, cc) = line_col_at(warn_input, c_off);
    assert_eq!(
        got.warnings[0].at,
        Some(Place::Text(dql_lang::Span {
            line: cl,
            column: cc,
            length: u32::try_from(comment.chars().count()).unwrap(),
            offset: c_off,
        }))
    );
    assert!(!got.warnings[0].message.contains("注释"));
}

#[test]
fn quote_and_escape_rules() {
    let keep_bs = expect_ok(r#"source a | where x == "it\"s""#);
    assert_eq!(
        first_filter_value(&keep_bs.plan),
        &Operand::Literal(Literal::Text(r#"it\"s"#.to_string()))
    );
    assert_eq!(r#"it\"s"#.chars().count(), 5);

    let end_bs = expect_ok(r#"source a | where x == "a\\""#);
    assert_eq!(
        first_filter_value(&end_bs.plan),
        &Operand::Literal(Literal::Text(r"a\\".to_string()))
    );

    expect_err_kind(r#"source a | where x == "tail\"""#, ErrorKind::BadEscape);
    expect_err_kind(r#"source a | where x == "open"#, ErrorKind::OpenText);
    expect_err_kind("source a | where x == 'open", ErrorKind::OpenText);

    let escapes = expect_ok(r"source a | where x == '\'\\\n\r\t\u{1F600}\u{0}'");
    assert_eq!(
        first_filter_value(&escapes.plan),
        &Operand::Literal(Literal::Text("'\\\n\r\t😀\0".to_string()))
    );

    for bad in [
        r"source a | where x == '\u{D800}'",
        r"source a | where x == '\u{DFFF}'",
        r"source a | where x == '\u{110000}'",
        r"source a | where x == '\u{}'",
        r"source a | where x == '\u{1234567}'",
        r"source a | where x == '\x'",
        r"source a | where x == '\a'",
        "source a | where x == '\\",
    ] {
        let errs = read_text(bad, &TextLimits::CRATE).unwrap_err();
        assert_eq!(
            errs[0].kind,
            ErrorKind::BadEscape,
            "expected BadEscape for {bad:?}, got {errs:?}"
        );
    }

    // Parameter-like text rules.
    let sq_param = expect_ok("source a | where x == '$x'");
    assert_eq!(
        first_filter_value(&sq_param.plan),
        &Operand::Literal(Literal::Text("$x".to_string()))
    );
    let dq_param = expect_ok(r#"source a | where x == "$x""#);
    assert_eq!(
        first_filter_value(&dq_param.plan),
        &Operand::Param("x".to_string())
    );
    let non_param = expect_ok(r#"source a | where x == "$5 off""#);
    assert_eq!(
        first_filter_value(&non_param.plan),
        &Operand::Literal(Literal::Text("$5 off".to_string()))
    );
    let near_sq = expect_ok("source a | near v to '$x'");
    assert!(matches!(
        &near_sq.plan.pipe[0].step,
        Step::Near {
            target: NearTarget::Text(t),
            ..
        } if t == "$x"
    ));
    let tb_sq = expect_ok("source a | timeBucket t by '$x' as b");
    assert!(matches!(
        &tb_sq.plan.pipe[0].step,
        Step::TimeBucket {
            interval: ParamOr::Value(v),
            ..
        } if v == "$x"
    ));
}

#[test]
fn backtick_fence_rules() {
    let single = expect_ok("source a | compute x = `a + 1`");
    assert!(matches!(
        &single.plan.pipe[0].step,
        Step::Compute {
            source: ComputeSource::Expr(e),
            ..
        } if e.source == "a + 1"
    ));

    let double = expect_ok("source a | compute x = `` a ++ \"`\" ``");
    assert!(matches!(
        &double.plan.pipe[0].step,
        Step::Compute {
            source: ComputeSource::Expr(e),
            ..
        } if e.source == "a ++ \"`\""
    ));

    let triple = expect_ok("source a | compute x = ``` a ++ \"``\" ```");
    assert!(matches!(
        &triple.plan.pipe[0].step,
        Step::Compute {
            source: ComputeSource::Expr(e),
            ..
        } if e.source == "a ++ \"``\""
    ));

    expect_err_kind("source a | compute x = ` `", ErrorKind::Missing);
    expect_err_kind("source a | compute x = `   `", ErrorKind::Missing);

    for bad in [
        "source a | compute x = `unclosed",
        "source a | compute x = `` a ++ \"`\"",
        "source a | compute x = ``a``",
        "source a | compute x = `` a``",
        "source a | compute x = ``a ``",
        "source a | compute x = `` a ```",
    ] {
        expect_err_kind(bad, ErrorKind::OpenText);
    }
}

#[test]
fn identifiers_keywords_colons_and_head_backticks() {
    // All 11 Go snake_case aliases and uppercase keywords.
    let aliases = expect_ok(
        "SOURCE a \
         | DROP_NULLS x \
         | FILL_NULLS x METHOD LASTVALUE \
         | UNNEST_OBJECT m \
         | TIME_BUCKET t BY \"1h\" AS b \
         | TOP_PER_GROUP 1 BY k ORDERBY x DESC \
         | GROUP_BY k \
         | ASOF_JOIN q ON t == t \
         | CROSS_JOIN r \
         | CALL_FUNCTION f \
         | CALL_APP rep \
         | AS_OF \"2026-01-01T00:00:00Z\"",
    );
    assert_eq!(aliases.plan.pipe.len(), 11);

    expect_err_kind("source a | project x", ErrorKind::UnknownStep);
    expect_err_kind("source a | order x", ErrorKind::UnknownStep);

    // Colon splitting in param and source call named args.
    let p_space = expect_ok("param depth: int64\nsource kg.rel(depth: 2)");
    let p_tight = expect_ok("param depth:int64\nsource kg.rel(depth:2)");
    assert_eq!(p_space.plan.normalize(), p_tight.plan.normalize());

    // Backticked table name refused in all five head forms.
    for head in [
        "source `a`",
        "insert `a` | set x = 1",
        "upsert `a` on x | set x = 1",
        "update `a` all | set x = 1",
        "delete `a` all",
    ] {
        expect_err_kind(head, ErrorKind::Unexpected);
    }

    // source walk accepts word, double-quoted, and single-quoted table names.
    for tbl in ["tbl", "\"tbl\"", "'tbl'"] {
        let got = expect_ok(&format!("source walk {tbl}(1) via link"));
        assert!(matches!(
            got.plan.head,
            Head::Source(Source::Walk(ref ws)) if ws.table == "tbl"
        ));
    }

    // Plain arg after named arg in source call is Unexpected.
    expect_err_kind("source kg.rel(depth: 2, 1)", ErrorKind::Unexpected);

    // Invalid parameter tokens.
    for bad in [
        "source a | where x == $",
        "source a | where x == $1",
        "source a | where x == $-a",
    ] {
        expect_err_kind(bad, ErrorKind::Unexpected);
    }

    // Invalid stage id.
    expect_err_kind("source a | @1bad tap", ErrorKind::Unexpected);
}

#[test]
fn number_parsing_rules() {
    let leading_zero = expect_ok("source a | where x == 007");
    assert_eq!(
        first_filter_value(&leading_zero.plan),
        &Operand::Literal(Literal::Int(7))
    );

    let max_i64 = expect_ok("source a | where x == 9223372036854775807");
    assert_eq!(
        first_filter_value(&max_i64.plan),
        &Operand::Literal(Literal::Int(i64::MAX))
    );

    let min_i64 = expect_ok("source a | where x == -9223372036854775808");
    assert_eq!(
        first_filter_value(&min_i64.plan),
        &Operand::Literal(Literal::Int(i64::MIN))
    );

    let neg = expect_ok("source a | where x == -3");
    assert_eq!(
        first_filter_value(&neg.plan),
        &Operand::Literal(Literal::Int(-3))
    );

    let float = expect_ok("source a | where x == 1.5");
    assert_eq!(
        first_filter_value(&float.plan),
        &Operand::Literal(Literal::Float(1.5))
    );

    let neg_zero = expect_ok("source a | where x == -0");
    assert_eq!(
        first_filter_value(&neg_zero.plan),
        &Operand::Literal(Literal::Int(0))
    );

    expect_err_kind("source a | where x == - 5", ErrorKind::Unexpected);
    expect_err_kind("source a | where x == 1e5", ErrorKind::Unexpected);
    expect_err_kind("source a | where x == 1.2.3", ErrorKind::BadNumber);
    expect_err_kind(
        "source a | where x == 9223372036854775808",
        ErrorKind::BadNumber,
    );
    expect_err_kind(
        "source a | where x == -9223372036854775809",
        ErrorKind::BadNumber,
    );
}

#[test]
fn embedded_json_and_bare_objects() {
    let obj_ok = expect_ok(r#"source a | where x == json {"a": 1, "b": [true, null, 2.5]}"#);
    assert!(matches!(
        first_filter_value(&obj_ok.plan),
        Operand::Literal(Literal::Object(m)) if m.get("a") == Some(&Literal::Int(1))
    ));

    let list_ok = expect_ok(r#"source a | where x == json [1, {"k": "v"}]"#);
    assert!(matches!(
        first_filter_value(&list_ok.plan),
        Operand::Literal(Literal::List(items)) if items.len() == 2
    ));

    // Bare object in condition value slot keeps raw text verbatim.
    let bare_obj = expect_ok(r#"source a | where x == {"x":1}"#);
    assert_eq!(
        first_filter_value(&bare_obj.plan),
        &Operand::Literal(Literal::Text(r#"{"x":1}"#.to_string()))
    );

    // Embedded JSON errors.
    for bad_doc in [
        r#"source a | where x == json {"a": 1, "a": 2}"#,
        r#"source a | where x == json {"a": "\uD800"}"#,
        r#"source a | where x == json {"a": "\uDC00"}"#,
        "source a | where x == json {\"a\": \"x\x01y\"}",
    ] {
        expect_err_kind(bad_doc, ErrorKind::BadDocument);
    }
    expect_err_kind(
        r#"source a | where x == json {"a": 9223372036854775808}"#,
        ErrorKind::BadNumber,
    );

    let mut deep = String::from("source a | where x == json ");
    deep.extend(std::iter::repeat_n('[', 150));
    deep.extend(std::iter::repeat_n(']', 150));
    expect_err_kind(&deep, ErrorKind::TooDeep);

    // set requires json keyword before objects/lists (spec/dql.md `setvalue` rule).
    let set_json = expect_ok(r#"update a all | set m = json {"a": 1}, l = json [1, 2]"#);
    assert!(matches!(
        &set_json.plan.pipe[0].step,
        Step::Set { assignments }
            if matches!(&assignments[0].1, dql_lang::SetValue::Json(Literal::Object(_)))
                && matches!(&assignments[1].1, dql_lang::SetValue::Json(Literal::List(_)))
    ));
    expect_err_kind(r#"update a all | set m = {"a": 1}"#, ErrorKind::Unexpected);

    // given supports both `[...]` and `json [...]`.
    let g1 = expect_ok("given k = [1, 2]\nsource a");
    let g2 = expect_ok("given k = json [1, 2]\nsource a");
    assert_eq!(g1.plan.normalize(), g2.plan.normalize());
}

#[test]
fn bare_words_allowed_and_refused() {
    // Allowed slots preserve Operand::BareWord.
    let cond = expect_ok("source a | where x == site");
    assert_eq!(
        first_filter_value(&cond.plan),
        &Operand::BareWord("site".to_string())
    );
    let fill = expect_ok("source a | fillNulls x with fallback");
    assert!(matches!(
        &fill.plan.pipe[0].step,
        Step::FillNulls { value: Some(Operand::BareWord(w)), .. } if w == "fallback"
    ));
    let fill_m = expect_ok("source a | fillNulls x method value fallback");
    assert!(matches!(
        &fill_m.plan.pipe[0].step,
        Step::FillNulls { value: Some(Operand::BareWord(w)), .. } if w == "fallback"
    ));
    let pivot = expect_ok("source a | pivot k, v for r fill zero");
    assert!(matches!(
        &pivot.plan.pipe[0].step,
        Step::Pivot { fill_value: Some(Operand::BareWord(w)), .. } if w == "zero"
    ));
    let gap = expect_ok("source a | gapfill t by \"1h\" with fallback");
    assert!(matches!(
        &gap.plan.pipe[0].step,
        Step::Gapfill { value: Some(Operand::BareWord(w)), .. } if w == "fallback"
    ));
    let win = expect_ok("source a | window lag(x, default fallback) over (orderBy id) as w");
    assert!(matches!(
        &win.plan.pipe[0].step,
        Step::Window { default: Some(Operand::BareWord(w)), .. } if w == "fallback"
    ));

    // Refused slots return ErrorKind::BareWord.
    for bad in [
        "update a all | set name = price",
        "param p: string = hello\nsource a",
        "given p = hello\nsource a",
        "option projectId = proj\nsource a",
        "source kg.rel(hello)",
        "source kg.rel(depth: hello)",
        "source walk asset(a1) via part_of",
        "update a | walk part_of from folder(f1) | set x = 1",
        "source a | aggregate percentile(price, ninety) as p",
    ] {
        expect_err_kind(bad, ErrorKind::BareWord);
    }
}

#[test]
fn headers_options_params_and_given() {
    let q = "given g = [1, 2]\n\
             option omitPipeStats = true\n\
             param s: string required = \"x\" description '$y'\n\
             param i32: int32\n\
             param i64: int64\n\
             param fl: float\n\
             param bo: bool\n\
             param dt: datetime\n\
             option projectId = \"p1\"\n\
             option expand = [\"site\"]\n\
             option withFormulas = true\n\
             option withFunctions = [\"f1\"]\n\
             option viz = {\"type\": \"bar\", \"config\": {\"k\": 1}, \"autoViz\": true}\n\
             source asset";
    let got = expect_ok(q);
    assert_eq!(got.plan.options.project_id.as_deref(), Some("p1"));
    assert_eq!(
        got.plan.options.expand,
        Some(Expand::Columns(vec!["site".to_string()]))
    );
    assert_eq!(got.plan.options.with_formulas, Some(FlagOrList::All));
    assert_eq!(
        got.plan.options.with_functions,
        Some(FlagOrList::Names(vec!["f1".to_string()]))
    );
    assert!(got.plan.options.omit_pipe_stats);
    assert_eq!(got.plan.options.viz.as_ref().unwrap().auto_viz, Some(true));
    assert_eq!(
        got.plan
            .params
            .iter()
            .map(|p| p.ty)
            .collect::<Vec<ParamType>>(),
        vec![
            ParamType::String,
            ParamType::Int32,
            ParamType::Int64,
            ParamType::Float,
            ParamType::Bool,
            ParamType::Datetime,
        ]
    );
    assert!(got.plan.params[0].required);
    assert_eq!(
        got.plan.params[0].default,
        Some(Literal::Text("x".to_string()))
    );
    assert_eq!(
        got.plan.params[0].description,
        Some(ParamOr::Value("$y".to_string()))
    );

    expect_err_kind("option bogus = 1\nsource a", ErrorKind::UnknownWord);
    expect_err_kind("param p: uint64\nsource a", ErrorKind::UnknownWord);
}

#[test]
fn compute_callapp_and_near_edge_cases() {
    for (text, want_expr) in [
        ("source a | compute x = 10", "10"),
        ("source a | compute x = 1.5", "1.5"),
        (r#"source a | compute x = "abc""#, "abc"),
    ] {
        let got = expect_ok(text);
        assert!(matches!(
            &got.plan.pipe[0].step,
            Step::Compute {
                source: ComputeSource::Expr(e),
                ..
            } if e.source == want_expr
        ));
    }
    expect_err_kind("source a | compute x = true", ErrorKind::Unexpected);

    let app_dotted = expect_ok("source a | callApp a.b");
    assert!(matches!(
        &app_dotted.plan.pipe[0].step,
        Step::CallApp { app_id, method: None, .. } if app_dotted.plan.pipe.len() == 1 && app_id == "a.b"
    ));
    let app_method = expect_ok(r#"source a | callApp "a".b"#);
    assert!(matches!(
        &app_method.plan.pipe[0].step,
        Step::CallApp { app_id, method: Some(m), .. } if app_id == "a" && m == "b"
    ));
    expect_err_kind(r#"source a | callApp "a".b as z"#, ErrorKind::Unexpected);

    for (target_src, check_kind) in [
        ("[0.5, 1.0]", "vec"),
        ("point(59.33, 18.06)", "pt"),
        ("$p", "par"),
        ("\"hello\"", "txt"),
        ("'$x'", "sq"),
    ] {
        let got = expect_ok(&format!("source a | near v to {target_src}"));
        match (&got.plan.pipe[0].step, check_kind) {
            (
                Step::Near {
                    target: NearTarget::Vector(v),
                    ..
                },
                "vec",
            ) => assert_eq!(v.len(), 2),
            (
                Step::Near {
                    target: NearTarget::Point(_),
                    ..
                },
                "pt",
            ) => {}
            (
                Step::Near {
                    target: NearTarget::Param(p),
                    ..
                },
                "par",
            ) => assert_eq!(p, "p"),
            (
                Step::Near {
                    target: NearTarget::Text(t),
                    ..
                },
                "txt",
            ) => assert_eq!(t, "hello"),
            (
                Step::Near {
                    target: NearTarget::Text(t),
                    ..
                },
                "sq",
            ) => assert_eq!(t, "$x"),
            (other, k) => panic!("unexpected near target {other:?} for {k}"),
        }
    }
}

#[test]
fn walk_from_and_callfunction_edge_cases() {
    // Stage `from @s0` combined with walk `from folder("f-1", 2)`.
    let walked = expect_ok(
        "source a | @s0 tap | @s1 from @s0 walk part_of from folder(\"f-1\", 2) depth 1 to 3",
    );
    let st = &walked.plan.pipe[1];
    assert_eq!(st.id.as_deref(), Some("s1"));
    assert_eq!(st.from.as_deref(), Some("s0"));
    match &st.step {
        Step::Walk(ws) => {
            assert_eq!(
                ws.start,
                Some(WalkStart {
                    table: "folder".to_string(),
                    ids: vec![
                        Operand::Literal(Literal::Text("f-1".to_string())),
                        Operand::Literal(Literal::Int(2)),
                    ],
                })
            );
            assert_eq!(ws.options.depth_from, Some(ParamOr::Value(1)));
            assert_eq!(ws.options.depth, Some(ParamOr::Value(3)));
        }
        other => panic!("expected Walk, got {other:?}"),
    }

    // callFunction args reuse doc_read wrapper decoding.
    let cf = expect_ok(
        r#"source a | callFunction f args {"c": "$col", "p": {"$param": "n"}, "t": {"$text": "$x"}, "j": {"$json": {"a": 1}}}"#,
    );
    match &cf.plan.pipe[0].step {
        Step::CallFunction { args, .. } => {
            let map: BTreeMap<_, _> = args.iter().cloned().collect();
            assert_eq!(map.get("c"), Some(&CallArg::Column("col".to_string())));
            assert_eq!(map.get("p"), Some(&CallArg::Param("n".to_string())));
            assert_eq!(
                map.get("t"),
                Some(&CallArg::Literal(Literal::Text("$x".to_string())))
            );
            let mut inner = BTreeMap::new();
            inner.insert("a".to_string(), Literal::Int(1));
            assert_eq!(
                map.get("j"),
                Some(&CallArg::Literal(Literal::Object(inner)))
            );
        }
        other => panic!("expected CallFunction, got {other:?}"),
    }
}

#[test]
fn multi_error_collection_and_cap_twenty() {
    let mut query = String::from("source a");
    for i in 0..25 {
        query.push_str(&format!(" | badstep_{i}"));
    }
    let errs = read_text(&query, &TextLimits::CRATE).unwrap_err();
    assert_eq!(errs.len(), 20);
    assert!(errs.iter().all(|e| e.kind == ErrorKind::UnknownStep));

    // Stops at first error per step, ignores pipes inside strings/comments/inner pipes, resumes at next top-level `|`.
    let mixed = "source a \
                 | where x == \"a|b\" foo bar \
                 | merge (limit 1 | tap) \
                 | sort y down -- comment | ignored\n\
                 | where z = 1";
    let errs2 = read_text(mixed, &TextLimits::CRATE).unwrap_err();
    assert_eq!(errs2.len(), 3, "got {errs2:?}");
    assert_eq!(errs2[0].kind, ErrorKind::Unexpected);
    assert_eq!(errs2[1].kind, ErrorKind::Unexpected);
    assert_eq!(errs2[2].kind, ErrorKind::UnknownOperator);
}

#[test]
fn error_privacy_q43() {
    let secret = "SENSITIVE_SECRET_TOKEN_4291";
    let cases = [
        (
            format!(r#"source a | where x == "{secret}\"""#),
            ErrorKind::BadEscape,
        ),
        (
            format!(r#"source a | where x == "{secret}"#),
            ErrorKind::OpenText,
        ),
        (
            format!(r#"source a | where x == json {{"k": "{secret}", "k": 1}}"#),
            ErrorKind::BadDocument,
        ),
        (
            format!(r#"source a | where x == "{secret}" foo"#),
            ErrorKind::Unexpected,
        ),
        (
            format!(r#"source a | where x = "{secret}""#),
            ErrorKind::UnknownOperator,
        ),
        (
            format!(r"source a | unknown_{secret}"),
            ErrorKind::UnknownStep,
        ),
        (
            format!(r"update a all | set k = {secret}"),
            ErrorKind::BareWord,
        ),
        (
            format!(r#"source a | where x == "{secret}" -- {secret} | limit 1"#),
            ErrorKind::Unexpected,
        ),
        (
            format!(r#"given p = "{secret}"\nsource a | badword_{secret}"#),
            ErrorKind::UnknownStep,
        ),
    ];
    for (input, kind) in cases {
        let errs = expect_err_kind(&input, kind);
        for err in &errs {
            let disp = format!("{err}");
            let dbg = format!("{err:?}");
            assert_eq!(disp, dbg);
            assert!(
                disp.starts_with(&format!("error[{}]: ", err.kind.code())),
                "unexpected Display format: {disp}"
            );
            assert!(
                !err.message.contains(secret),
                "leaked secret in message: {disp}"
            );
            assert!(
                err.suggestion
                    .as_deref()
                    .is_none_or(|s| !s.contains(secret)),
                "leaked secret in suggestion"
            );
            assert!(!disp.contains(secret));
            assert!(!dbg.contains(secret));
        }
    }
}

#[test]
fn specific_error_kinds_coverage() {
    // NameTaken in rename (old and new) and set.
    expect_err_kind("source a | rename x -> y, x -> z", ErrorKind::NameTaken);
    expect_err_kind("source a | rename x -> z, y -> z", ErrorKind::NameTaken);
    expect_err_kind("update a all | set x = 1, x = 2", ErrorKind::NameTaken);

    // BadShape for repeated optional clauses.
    for repeated in [
        "source a | sheet x = `1` onError fail onError null",
        "source a | flatten tags as t as u",
        "source a | unnestObject m drop drop",
        "source a | pivot k, v for r fill 0 fill 1",
        "source a | dedupe by k keep first keep last",
        "source a | sample 1 seed 1 seed 2",
        "source a | assert `true` overall overall",
        "source a | timeBucket t by \"1h\" as b tz \"UTC\" tz \"UTC\"",
        "source a | gapfill t by \"1h\" start \"a\" start \"b\"",
        "source a | histogram x bins 2 min 0 min 1",
        "source a | window lag(x) over (orderBy a orderBy b) as w",
        "source a | lookup b on a == a left inner",
        "source a | join inner b on a == a limit 1 limit 2",
        "source a | asofJoin b on t == t backward forward",
        "source a | crossJoin b as x as y",
        "source a | callFunction f pure pure",
        "source a | callApp a.b each each",
        "source a | match col for \"q\" as s1 as s2",
        "source a | near v to [1.0] within 1.0 within 2.0",
        "source a | walk l out in",
        "source a | with l limit 1 limit 2",
    ] {
        expect_err_kind(repeated, ErrorKind::BadShape);
    }

    expect_err_kind("source a | where x = 1", ErrorKind::UnknownOperator);
    expect_err_kind("source a | where x ! 1", ErrorKind::UnknownOperator);
    expect_err_kind("source a | where x foo 1", ErrorKind::UnknownOperator);
    expect_err_kind("source a | where not is null", ErrorKind::UnknownOperator);

    expect_err_kind(
        "source a | fillNulls x method median",
        ErrorKind::UnknownWord,
    );
    expect_err_kind("param x: badtype\nsource a", ErrorKind::UnknownWord);
    expect_err_kind("option badopt = 1\nsource a", ErrorKind::UnknownWord);

    expect_err_kind(
        "source a | aggregate foo(x) as c",
        ErrorKind::UnknownFunction,
    );
    expect_err_kind("source a | window foo() as w", ErrorKind::UnknownFunction);
    expect_err_kind(
        "source a | pivot k, median(v) for r",
        ErrorKind::UnknownFunction,
    );

    expect_err_kind("limit 1", ErrorKind::MissingSource);

    // Condition depth 64 ok / 65 TooDeep (both parens and not chains).
    let cond_64 = format!(
        "source a | where {}a == 1{}",
        "(".repeat(64),
        ")".repeat(64)
    );
    expect_ok(&cond_64);
    let cond_65 = format!(
        "source a | where {}a == 1{}",
        "(".repeat(65),
        ")".repeat(65)
    );
    expect_err_kind(&cond_65, ErrorKind::TooDeep);

    let not_63 = format!("source a | where {}a == 1", "not ".repeat(63));
    expect_ok(&not_63);
    let not_65 = format!("source a | where {}a == 1", "not ".repeat(65));
    expect_err_kind(&not_65, ErrorKind::TooDeep);

    // Inner pipe depth 8 ok / 9 TooDeep.
    let pipe_8 = format!(
        "source a | merge ({}tap{})",
        "merge (".repeat(7),
        ")".repeat(7)
    );
    expect_ok(&pipe_8);
    let pipe_9 = format!(
        "source a | merge ({}tap{})",
        "merge (".repeat(8),
        ")".repeat(8)
    );
    expect_err_kind(&pipe_9, ErrorKind::TooDeep);

    // SourceTooLong boundary.
    let base = "source a";
    let exact = format!(
        "{base}{}",
        " ".repeat(TextLimits::CRATE.max_bytes - base.len())
    );
    assert_eq!(exact.len(), TextLimits::CRATE.max_bytes);
    expect_ok(&exact);
    let over = format!("{exact} ");
    expect_err_kind(&over, ErrorKind::SourceTooLong);
}

#[test]
fn spec_section_2_reinterpreted_texts() {
    let in_param = expect_ok("source a | where a in ($x)");
    assert!(matches!(
        &in_param.plan.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                op: TestOp::In {
                    negated: false,
                    list: InList::Items(items),
                },
                ..
            },
        } if items == &[Operand::Param("x".to_string())]
    ));

    let in_sq = expect_ok("source a | where a in ('x')");
    assert!(matches!(
        &in_sq.plan.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                op: TestOp::In {
                    list: InList::Items(items),
                    ..
                },
                ..
            },
        } if items == &[Operand::Literal(Literal::Text("x".to_string()))]
    ));

    let in_json = expect_ok(r#"source a | where a in (json {"x": 1})"#);
    let mut inner = BTreeMap::new();
    inner.insert("x".to_string(), Literal::Int(1));
    assert!(matches!(
        &in_json.plan.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                op: TestOp::In {
                    list: InList::Items(items),
                    ..
                },
                ..
            },
        } if items == &[Operand::Literal(Literal::Object(inner))]
    ));

    let agg = expect_ok("source a | aggregate count(*) as c by site");
    assert!(matches!(
        &agg.plan.pipe[0].step,
        Step::Aggregate { keys, .. } if keys == &["site"]
    ));

    let sel_except = expect_ok("source a | select except tags, meta");
    assert!(matches!(
        &sel_except.plan.pipe[0].step,
        Step::Project { spec: dql_lang::ProjectSpec::Drop(cols) } if cols == &["tags", "meta"]
    ));

    let sel_expr = expect_ok("source a | select id, twice = `id * 2`");
    assert!(matches!(
        &sel_expr.plan.pipe[0].step,
        Step::Project { spec: dql_lang::ProjectSpec::Select(items) }
            if matches!(&items[1], dql_lang::SelectItem::Expr { alias, .. } if alias == "twice")
    ));

    let dedupe = expect_ok("source a | dedupe by site orderBy id desc");
    assert!(matches!(
        &dedupe.plan.pipe[0].step,
        Step::Dedupe { order_by, .. } if order_by.len() == 1
    ));

    let dn = expect_ok("source a | dropNulls price, any");
    assert!(matches!(
        &dn.plan.pipe[0].step,
        Step::DropNulls { columns, any: true } if columns == &["price", "any"]
    ));

    let sort_expr = expect_ok("source a | sort expr `0 - id`");
    assert!(matches!(
        &sort_expr.plan.pipe[0].step,
        Step::Sort { by } if matches!(&by[0].target, dql_lang::OrderTarget::Expr(e) if e.source == "0 - id")
    ));

    let call_app = expect_ok("source a | callApp report each");
    assert!(matches!(
        &call_app.plan.pipe[0].step,
        Step::CallApp { batch: false, .. }
    ));

    let flatten = expect_ok("source a | flatten tags index i keepEmpty");
    assert!(matches!(
        &flatten.plan.pipe[0].step,
        Step::Flatten { index_as: Some(idx), preserve_empty: true, .. } if idx == "i"
    ));

    // Trailing write head flags.
    let ins = expect_ok("upsert asset on code | set code = \"a\"");
    assert_eq!(
        ins.plan.head,
        Head::Write(WriteHead::Upsert {
            table: "asset".to_string(),
            on: vec!["code".to_string()],
        })
    );
    let del_all = expect_ok("delete asset all");
    assert_eq!(
        del_all.plan.head,
        Head::Write(WriteHead::Delete {
            table: "asset".to_string(),
            all: true,
        })
    );
    let _ = (CompareOp::Eq, PlanOptions::default());
}

#[test]
fn linear_scaling_and_one_mib_input() {
    fn build_query(target_bytes: usize) -> String {
        let step = " | limit 1";
        let mut out = String::with_capacity(target_bytes + step.len());
        out.push_str("source asset");
        while out.len() + step.len() <= target_bytes {
            out.push_str(step);
        }
        out
    }

    let small = build_query(262_144);
    let large = build_query(TextLimits::CRATE.max_bytes);
    assert!(large.len() <= TextLimits::CRATE.max_bytes);

    let t0 = std::time::Instant::now();
    let p_small = expect_ok(&small);
    let d_small = t0.elapsed();

    let t1 = std::time::Instant::now();
    let p_large = expect_ok(&large);
    let d_large = t1.elapsed();

    assert!(p_small.plan.pipe.len() > 10_000);
    assert!(p_large.plan.pipe.len() > 4 * p_small.plan.pipe.len() - 10);
    assert!(
        d_large < std::time::Duration::from_secs(5),
        "1 MiB query took too long: {d_large:?}"
    );
    assert!(
        d_large
            <= d_small.max(std::time::Duration::from_millis(10)) * 12
                + std::time::Duration::from_millis(200),
        "1 MiB scaling looks non-linear: 256 KiB={d_small:?}, 1 MiB={d_large:?}"
    );
}

#[test]
fn deep_invalid_nesting_on_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = 2_000usize;

            let parens = format!(
                "source a | where {}a == 1{}",
                "(".repeat(depth),
                ")".repeat(depth)
            );
            expect_err_kind(&parens, ErrorKind::TooDeep);

            let nots = format!("source a | where {}a == 1", "not ".repeat(depth));
            expect_err_kind(&nots, ErrorKind::TooDeep);

            let pipes = format!(
                "source a | merge ({}tap{})",
                "merge (".repeat(depth),
                ")".repeat(depth)
            );
            expect_err_kind(&pipes, ErrorKind::TooDeep);

            let json_arr = format!(
                "source a | where x == json {}{}",
                "[".repeat(depth),
                "]".repeat(depth)
            );
            expect_err_kind(&json_arr, ErrorKind::TooDeep);

            let mut json_obj = String::from("source a | where x == json ");
            for _ in 0..depth {
                json_obj.push_str(r#"{"k":"#);
            }
            json_obj.push('1');
            json_obj.extend(std::iter::repeat_n('}', depth));
            expect_err_kind(&json_obj, ErrorKind::TooDeep);
        })
        .unwrap();
    handle.join().unwrap();
}
