//! Tests for YAML 1.2 core-schema reading, writing, aliases, expansion caps, and parity with JSON.

use std::fs;
use std::path::Path;

use dql_lang::{
    Condition, DocLimits, ErrorKind, Head, Literal, Operand, Place, Plan, Source, Step, TestOp,
    UnknownKeyPolicy, WarningKind, read_json, read_yaml, write_yaml,
};

fn cases_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec/cases/dql")
}

fn filter_yaml(value_yaml: &str) -> String {
    format!(
        "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: {value_yaml}\n"
    )
}

fn first_filter_value(plan: &Plan) -> &Operand {
    match &plan.pipe[0].step {
        Step::Filter {
            filter: Condition::Test { op, .. },
        } => match op {
            TestOp::Compare(_, val) => val,
            other => panic!("expected Compare, got {other:?}"),
        },
        other => panic!("expected Filter test, got {other:?}"),
    }
}

fn expect_yaml_err(input: &str, kind: ErrorKind) {
    let errs = read_yaml(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .expect_err(&format!("expected {kind:?} for YAML:\n{input}"));
    assert!(
        errs.iter().any(|e| e.kind == kind),
        "expected {kind:?}, got {errs:?} for YAML:\n{input}"
    );
}

#[derive(Clone, Debug)]
enum JKind<'a> {
    Str(String),
    List(Vec<JVal<'a>>),
    Obj(Vec<(String, JVal<'a>)>),
    Atom,
}

#[derive(Clone, Debug)]
struct JVal<'a> {
    raw: &'a str,
    kind: JKind<'a>,
}

impl<'a> JVal<'a> {
    fn get(&self, key: &str) -> Option<&JVal<'a>> {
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

    fn as_list(&self) -> Option<&[JVal<'a>]> {
        match &self.kind {
            JKind::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

enum Frame<'a> {
    Arr(usize, Vec<JVal<'a>>),
    Obj(usize, Vec<(String, JVal<'a>)>, Option<String>),
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_jstr(input: &str, pos: &mut usize) -> String {
    let bytes = input.as_bytes();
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
                    out.push(char::from_u32(u32::from(hi)).unwrap());
                }
                other => panic!("unexpected escape: {other}"),
            }
        } else {
            let ch = input[*pos..].chars().next().unwrap();
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    panic!("unterminated fixture string");
}

fn read_atom<'a>(input: &'a str, pos: &mut usize) -> JVal<'a> {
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
                    frames.push(Frame::Arr(start, Vec::new()));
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
                    pos += 1;
                    frames.push(Frame::Obj(start, Vec::new(), Some(key)));
                    continue;
                }
            }
            _ => read_atom(input, &mut pos),
        };
        let mut finished = val;
        loop {
            let Some(top) = frames.last_mut() else {
                return finished;
            };
            match top {
                Frame::Arr(_, items) => items.push(finished),
                Frame::Obj(_, fields, pending) => {
                    fields.push((pending.take().unwrap(), finished));
                }
            }
            skip_ws(bytes, &mut pos);
            let next = bytes[pos];
            if next == b',' {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if let Some(Frame::Obj(_, _, pending)) = frames.last_mut() {
                    let key = parse_jstr(input, &mut pos);
                    skip_ws(bytes, &mut pos);
                    pos += 1;
                    *pending = Some(key);
                }
                break;
            }
            match frames.pop().unwrap() {
                Frame::Arr(start, items) => {
                    pos += 1;
                    finished = JVal {
                        raw: &input[start..pos],
                        kind: JKind::List(items),
                    };
                }
                Frame::Obj(start, fields, _) => {
                    pos += 1;
                    finished = JVal {
                        raw: &input[start..pos],
                        kind: JKind::Obj(fields),
                    };
                }
            }
        }
    }
}

#[test]
fn errors_json_duplicate_yaml_key() {
    let text = fs::read_to_string(cases_dir().join("errors.json")).unwrap();
    let root = parse_jval(&text);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let case = cases
        .iter()
        .find(|c| c.get("name").and_then(JVal::as_str) == Some("a key twice in YAML"))
        .unwrap();
    let raw_yaml = case.get("raw").unwrap().as_str().unwrap();
    expect_yaml_err(raw_yaml, ErrorKind::BadDocument);
}

#[test]
fn yaml_1_2_core_schema_booleans_nulls_and_norway_words() {
    // YAML 1.2 core schema: no/yes/on/off/y/n are strings, NEVER booleans.
    for word in [
        "no", "No", "NO", "yes", "Yes", "YES", "on", "On", "ON", "off", "Off", "OFF", "y", "n",
    ] {
        let doc = read_yaml(
            &filter_yaml(word),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Text(word.into())),
            "word {word} must stay text in YAML 1.2 core schema"
        );
    }

    for word in ["true", "True", "TRUE"] {
        let doc = read_yaml(
            &filter_yaml(word),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Bool(true))
        );
    }

    for word in ["false", "False", "FALSE"] {
        let doc = read_yaml(
            &filter_yaml(word),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Bool(false))
        );
    }

    for word in ["null", "Null", "NULL", "~", ""] {
        let doc = read_yaml(
            &filter_yaml(word),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Null)
        );
    }
}

#[test]
fn yaml_numbers_decimal_hex_octal_floats_and_errors() {
    let ints = [
        ("-9223372036854775808", i64::MIN),
        ("9223372036854775807", i64::MAX),
        ("9007199254740993", 9_007_199_254_740_993),
        ("0x10", 16),
        ("0xFF", 255),
        ("0o10", 8),
        ("0o755", 493),
        ("+42", 42),
    ];
    for (raw, expected) in ints {
        let doc = read_yaml(&filter_yaml(raw), &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Int(expected)),
            "failed for {raw}"
        );
    }

    for (raw, expected) in [("1.0", 1.0_f64), ("1.5e2", 150.0_f64), ("-0.25", -0.25_f64)] {
        let doc = read_yaml(&filter_yaml(raw), &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Float(expected))
        );
    }

    for bad in [
        "9223372036854775808",
        "-9223372036854775809",
        "0x8000000000000000",
        ".inf",
        "-.inf",
        "+.inf",
        ".nan",
        ".NaN",
        ".NAN",
        "1e309",
    ] {
        expect_yaml_err(&filter_yaml(bad), ErrorKind::BadNumber);
    }
}

#[test]
fn yaml_quoted_strings_escapes_and_block_scalars() {
    let single = read_yaml(
        &filter_yaml("'it''s fine'"),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&single.plan),
        &Operand::Literal(Literal::Text("it's fine".into()))
    );

    let dbl = read_yaml(
        &filter_yaml(r#""a\nb\rc\td\\e\"f\/g\x41\u00e9\U0001F600""#),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&dbl.plan),
        &Operand::Literal(Literal::Text("a\nb\rc\td\\e\"f/gAé😀".into()))
    );

    let pair = read_yaml(
        &filter_yaml(r#""\uD83D\uDE00""#),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&pair.plan),
        &Operand::Literal(Literal::Text("😀".into()))
    );

    for bad in [r#""\uD800""#, r#""\uDC00""#, r#""\q""#] {
        expect_yaml_err(&filter_yaml(bad), ErrorKind::BadDocument);
    }

    let lit_strip = "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: |-\n        line1\n        line2\n";
    let d1 = read_yaml(lit_strip, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&d1.plan),
        &Operand::Literal(Literal::Text("line1\nline2".into()))
    );

    let lit_keep = "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: |+\n        line1\n        \n";
    let d2 = read_yaml(lit_keep, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&d2.plan),
        &Operand::Literal(Literal::Text("line1\n\n".into()))
    );

    let folded = "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: >-\n        hello\n        world\n";
    let d3 = read_yaml(folded, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&d3.plan),
        &Operand::Literal(Literal::Text("hello world".into()))
    );

    let indent_ind = "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: |2-\n          indented\n        plain\n";
    let d4 = read_yaml(indent_ind, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&d4.plan),
        &Operand::Literal(Literal::Text("  indented\nplain".into()))
    );
}

#[test]
fn yaml_flow_markers_comments_multi_doc_and_tabs() {
    let flow = "---\n# header comment\nmode: pipe\nfrom: {dataset: asset}\npipe: [{op: limit, n: 5,}]\n...\n";
    let doc = read_yaml(flow, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.head, Head::Source(Source::Dataset("asset".into())));
    assert_eq!(doc.plan.pipe.len(), 1);

    // Multi-document stream rejected.
    expect_yaml_err(
        "---\nmode: pipe\nfrom: asset\npipe: []\n---\nmode: pipe\nfrom: site\npipe: []\n",
        ErrorKind::BadDocument,
    );

    // Tab in block indentation rejected.
    expect_yaml_err(
        "mode: pipe\nfrom: asset\npipe:\n\t- op: tap\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_anchors_aliases_cycles_and_expansion_bomb() {
    let valid =
        "mode: pipe\nfrom: asset\nparameters:\n  a: &base\n    k: v\n  b: *base\npipe: []\n";
    let doc = read_yaml(valid, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.given.get("a"), doc.plan.given.get("b"));

    // Undefined alias.
    expect_yaml_err(
        "mode: pipe\nfrom: asset\nparameters:\n  a: *missing\npipe: []\n",
        ErrorKind::BadDocument,
    );

    // Cyclic / self-referential alias.
    expect_yaml_err(
        "mode: pipe\nfrom: asset\nparameters:\n  a: &x [*x]\npipe: []\n",
        ErrorKind::BadDocument,
    );

    // Alias resolving to duplicate key.
    let dup_from = read_yaml(
        "mode: pipe\nfrom: &k from\n*k: other\npipe: []\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap_err();
    assert!(
        dup_from.iter().any(|e| {
            e.kind == ErrorKind::BadDocument
                && matches!(&e.at, Some(Place::Pointer(p)) if p == "/from")
        }),
        "expected BadDocument at /from, got {dup_from:?}"
    );

    let dup_param = read_yaml(
        "mode: pipe\nfrom: asset\nparameters:\n  a: &k b\n  b: 1\n  *k: 2\npipe: []\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap_err();
    assert!(
        dup_param.iter().any(|e| {
            e.kind == ErrorKind::BadDocument
                && matches!(&e.at, Some(Place::Pointer(p)) if p == "/parameters/b")
        }),
        "expected BadDocument at /parameters/b, got {dup_param:?}"
    );

    // Billion-laughs alias bomb exceeding 1 MiB -> SourceTooLong without allocating gigabytes.
    let mut bomb = String::from("mode: pipe\nfrom: asset\nparameters:\n  a0: &a0 \"xxxxxxxxxx\"\n");
    for i in 1..=20 {
        bomb.push_str(&format!(
            "  a{i}: &a{i} [*a{prev}, *a{prev}]\n",
            prev = i - 1
        ));
    }
    bomb.push_str("pipe: []\n");
    expect_yaml_err(&bomb, ErrorKind::SourceTooLong);

    // Custom expansion limit boundary check.
    let small = "mode: pipe\nfrom: asset\nparameters:\n  a: &a \"12345678901234567890\"\n  b: [*a, *a, *a, *a]\npipe: []\n";
    let tight = DocLimits {
        max_bytes: 1024,
        max_yaml_expanded_bytes: 120,
        max_doc_depth: 128,
    };
    let errs = read_yaml(small, &tight, UnknownKeyPolicy::Warn).unwrap_err();
    assert!(errs.iter().any(|e| e.kind == ErrorKind::SourceTooLong));
    let loose = DocLimits {
        max_bytes: 1024,
        max_yaml_expanded_bytes: 4096,
        max_doc_depth: 128,
    };
    assert!(read_yaml(small, &loose, UnknownKeyPolicy::Warn).is_ok());
}

#[test]
fn yaml_rejects_tags_non_string_keys_and_duplicates() {
    for tagged in [
        "mode: pipe\nfrom: !tag asset\npipe: []\n",
        "mode: pipe\nfrom: !!str asset\npipe: []\n",
        "mode: pipe\nfrom: !<tag:yaml.org,2002:str> asset\npipe: []\n",
    ] {
        expect_yaml_err(tagged, ErrorKind::BadDocument);
    }

    for non_str_key in [
        "mode: pipe\nfrom: asset\nparameters:\n  1: a\npipe: []\n",
        "mode: pipe\nfrom: asset\nparameters:\n  true: b\npipe: []\n",
        "mode: pipe\nfrom: asset\nparameters:\n  null: c\npipe: []\n",
        "mode: pipe\nfrom: asset\nparameters:\n  [a]: b\npipe: []\n",
        "mode: pipe\nfrom: asset\nparameters:\n  {a: 1}: b\npipe: []\n",
    ] {
        expect_yaml_err(non_str_key, ErrorKind::BadDocument);
    }

    // Quoted numeric/bool keys are strings and allowed.
    let quoted_keys = "mode: pipe\nfrom: asset\nparameters:\n  \"1\": a\n  \"true\": b\npipe: []\n";
    let doc = read_yaml(quoted_keys, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.given.get("1"), Some(&Literal::Text("a".into())));
    assert_eq!(doc.plan.given.get("true"), Some(&Literal::Text("b".into())));

    // Duplicate key (quoted matching plain) rejected with pointer.
    let dup = "mode: pipe\nfrom: asset\nparameters:\n  a: 1\n  \"a\": 2\npipe: []\n";
    let errs = read_yaml(dup, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    assert!(errs.iter().any(|e| e.kind == ErrorKind::BadDocument));
    assert!(matches!(&errs[0].at, Some(Place::Pointer(p)) if p.contains("parameters")));

    // Secret privacy on YAML errors.
    let secret = "mode: pipe\nfrom: asset\nparameters:\n  dup: \"SECRET_YAML_999\"\n  dup: \"SECRET_YAML_999\"\npipe: []\n";
    let sec_errs = read_yaml(secret, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    for err in &sec_errs {
        assert!(!format!("{err}").contains("SECRET_YAML_999"));
        assert!(!format!("{err:?}").contains("SECRET_YAML_999"));
    }
}

#[test]
fn yaml_parity_with_json_and_unknown_key_policy() {
    let json = r#"{"mode":"pipe","from":"asset","extra_top":1,"pipe":[{"op":"filter","where":{"field":"price","op":">","value":5},"extra_step":2}]}"#;
    let yaml = "mode: pipe\nfrom: asset\nextra_top: 1\npipe:\n  - op: filter\n    extra_step: 2\n    where:\n      field: price\n      op: '>'\n      value: 5\n";

    let jdoc = read_json(json, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let ydoc = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(ydoc.plan.normalize(), jdoc.plan.normalize());
    assert_eq!(ydoc.warnings.len(), 2);
    assert!(
        ydoc.warnings
            .iter()
            .all(|w| w.kind == WarningKind::UnknownKey)
    );

    let errs = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Error).unwrap_err();
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Unexpected));
}

#[test]
fn yaml_deep_nesting_does_not_overflow_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = 2000usize;
            let mut flow = String::from("mode: pipe\nfrom: asset\nparameters:\n  a: ");
            flow.extend(std::iter::repeat_n('[', depth));
            flow.extend(std::iter::repeat_n(']', depth));
            flow.push_str("\npipe: []\n");
            let errs = read_yaml(&flow, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));

            let mut flow_map = String::from("mode: pipe\nfrom: asset\nparameters:\n  a: ");
            for _ in 0..depth {
                flow_map.push_str("{k: ");
            }
            flow_map.push('1');
            flow_map.extend(std::iter::repeat_n('}', depth));
            flow_map.push_str("\npipe: []\n");
            let errs = read_yaml(&flow_map, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));

            let block_depth = 1200usize;
            let mut block = String::from("mode: pipe\nfrom: asset\nparameters:\n");
            for i in 0..block_depth {
                for _ in 0..=i {
                    block.push(' ');
                }
                block.push_str("k:\n");
            }
            block.push_str("pipe: []\n");
            assert!(block.len() < DocLimits::CRATE.max_bytes);
            let errs = read_yaml(&block, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn write_yaml_round_trips_all_243_documents_and_ambiguous_strings() {
    let text = fs::read_to_string(cases_dir().join("round_trip.json")).unwrap();
    let root = parse_jval(&text);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    assert_eq!(cases.len(), 243);

    for case in cases {
        let name = case.get("name").and_then(JVal::as_str).unwrap_or("?");
        let raw_doc = case.get("document").unwrap().raw;
        let parsed = read_json(raw_doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap_or_else(|e| panic!("round_trip {name} read_json failed: {e:?}"));
        let yaml = write_yaml(&parsed.plan)
            .unwrap_or_else(|e| panic!("round_trip {name} write_yaml failed: {e:?}"));
        let reread = read_yaml(&yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap_or_else(|e| panic!("round_trip {name} read_yaml failed on:\n{yaml}\n{e:?}"));
        assert_eq!(
            reread.plan.normalize(),
            parsed.plan.normalize(),
            "round_trip {name} YAML mismatch"
        );
    }

    let ambiguous = [
        "no",
        "No",
        "NO",
        "yes",
        "Yes",
        "YES",
        "on",
        "On",
        "ON",
        "off",
        "Off",
        "OFF",
        "y",
        "n",
        "true",
        "True",
        "TRUE",
        "false",
        "False",
        "FALSE",
        "null",
        "Null",
        "NULL",
        "~",
        "123",
        "-45",
        "0x10",
        "0o10",
        "1.5",
        ".inf",
        "-.inf",
        ".nan",
        "",
        "a: b",
        "a # b",
        "line1\nline2",
        "it's",
        "a\"b",
        "$x",
        " leading",
        "trailing ",
    ];
    let mut given = std::collections::BTreeMap::new();
    for (i, s) in ambiguous.iter().enumerate() {
        given.insert(format!("k{i}"), Literal::Text((*s).to_string()));
    }
    let plan = Plan {
        params: Vec::new(),
        given,
        options: dql_lang::PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".into())),
        pipe: vec![dql_lang::Stage {
            id: None,
            from: None,
            step: Step::Filter {
                filter: Condition::Test {
                    field: "s".into(),
                    op: TestOp::Compare(
                        dql_lang::CompareOp::Eq,
                        Operand::Literal(Literal::Text("$x".into())),
                    ),
                    at: None,
                },
            },
            at: None,
        }],
    };
    let yaml = write_yaml(&plan).unwrap();
    let reread = read_yaml(&yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(reread.plan.normalize(), plan.normalize());
}

#[test]
fn yaml_alias_resolving_to_non_duplicate_key_warns_unknown_key() {
    let doc = read_yaml(
        "mode: pipe\nfrom: &k asset\n*k: other\npipe: []\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(doc.plan.head, Head::Source(Source::Dataset("asset".into())));
    assert!(
        doc.warnings.iter().any(|w| {
            w.kind == WarningKind::UnknownKey
                && matches!(&w.at, Some(Place::Pointer(p)) if p == "/asset")
        }),
        "expected UnknownKey warning at /asset, got {:?}",
        doc.warnings
    );
}

#[test]
fn yaml_block_sequence_at_parent_key_indent() {
    let doc = read_yaml(
        "mode: pipe\nfrom: asset\npipe:\n- op: limit\n  n: 5\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(doc.plan.pipe.len(), 1);
    assert!(matches!(
        &doc.plan.pipe[0].step,
        Step::Limit {
            n: dql_lang::ParamOr::Value(5)
        }
    ));
}

#[test]
fn yaml_doc_marker_inline_root() {
    let doc = read_yaml(
        "--- {mode: pipe, from: asset, pipe: []}\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(doc.plan.head, Head::Source(Source::Dataset("asset".into())));
    assert_eq!(doc.plan.pipe, Vec::new());
}

#[test]
fn yaml_doc_marker_rejects_trailing_garbage() {
    expect_yaml_err(
        "mode: pipe\nfrom: asset\npipe: []\n... garbage\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_doc_marker_does_not_drop_first_line() {
    expect_yaml_err(
        "--- {mode: pipe, from: site, pipe: []}\nfrom: asset\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_anchored_block_scalar_keeps_hash_line() {
    let yaml = "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: &blk |-\n        # keep\n        line2\n";
    let doc = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&doc.plan),
        &Operand::Literal(Literal::Text("# keep\nline2".into()))
    );
}

#[test]
fn yaml_multiline_flow_collection() {
    let doc = read_yaml(
        "mode: pipe\nfrom: asset\npipe: [\n  {op: tap}\n]\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(doc.plan.pipe.len(), 1);
    assert!(matches!(&doc.plan.pipe[0].step, Step::Tap { label: None }));
}

#[test]
fn yaml_multiline_quoted_strings_and_marker_inside_quotes() {
    let dbl = read_yaml(
        &filter_yaml("\"hello\nworld\""),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&dbl.plan),
        &Operand::Literal(Literal::Text("hello world".into()))
    );

    let sgl = read_yaml(
        &filter_yaml("'hello\nworld'"),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&sgl.plan),
        &Operand::Literal(Literal::Text("hello world".into()))
    );

    let marker = read_yaml(
        &filter_yaml("\"hello\n---\nworld\""),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&marker.plan),
        &Operand::Literal(Literal::Text("hello --- world".into()))
    );
}

#[test]
fn yaml_sequence_anchor_before_mapping() {
    let yaml = "mode: pipe\nfrom: asset\nparameters:\n  items:\n    - &a\n      x: 1\n    - *a\npipe: []\n";
    let doc = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let mut obj = std::collections::BTreeMap::new();
    obj.insert("x".into(), Literal::Int(1));
    assert_eq!(
        doc.plan.given.get("items"),
        Some(&Literal::List(vec![
            Literal::Object(obj.clone()),
            Literal::Object(obj),
        ]))
    );
}

#[test]
fn yaml_block_scalar_all_blank_keep_and_folded_more_indented() {
    let all_blank = read_yaml(
        "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: |+\n\n\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&all_blank.plan),
        &Operand::Literal(Literal::Text("\n\n".into()))
    );

    let folded = read_yaml(
        "mode: pipe\nfrom: asset\npipe:\n  - op: filter\n    where:\n      field: x\n      op: '=='\n      value: >\n        a\n          indented\n        b\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&folded.plan),
        &Operand::Literal(Literal::Text("a\n  indented\nb\n".into()))
    );
}

#[test]
fn yaml_edge_case_nested_seq() {
    let doc = read_yaml(
        "mode: pipe\nfrom: asset\nparameters:\n  items:\n    - - 1\npipe: []\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        doc.plan.given.get("items"),
        Some(&Literal::List(vec![Literal::List(vec![Literal::Int(1)])]))
    );
}

#[test]
fn yaml_edge_case_empty_flow_comma() {
    expect_yaml_err(
        "mode: pipe\nfrom: asset\nparameters:\n  items: [,]\npipe: []\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_edge_case_double_anchor() {
    expect_yaml_err(
        "mode: pipe\nfrom: asset\nparameters:\n  a: &x &y 1\npipe: []\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_edge_case_acyclic_key_alias_chain_depth() {
    let mut yaml = String::from("mode: pipe\nfrom: asset\nparameters:\n  k0: &k0 leaf\n");
    for i in 1..=135 {
        yaml.push_str(&format!("  k{i}: &k{i} *k{prev}\n", prev = i - 1));
    }
    yaml.push_str("  *k135: 1\npipe: []\n");
    let errs = read_yaml(&yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    assert!(
        errs.iter().any(|e| e.kind == ErrorKind::TooDeep),
        "expected TooDeep, got {errs:?}"
    );
    assert!(
        !format!("{errs:?}").contains("cyclic"),
        "acyclic alias chain must not be reported as cyclic: {errs:?}"
    );
}

#[test]
fn yaml_edge_case_raw_nul_in_double_quoted_string() {
    expect_yaml_err(&filter_yaml("\"a\x00b\""), ErrorKind::BadDocument);
}

#[test]
fn yaml_edge_case_flow_colon_in_url_key() {
    let doc = read_yaml(
        "mode: pipe\nfrom: asset\nparameters: {http://x: 1}\npipe: []\n",
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(doc.plan.given.get("http://x"), Some(&Literal::Int(1)));
}

#[test]
fn yaml_edge_case_tab_after_seq_dash() {
    expect_yaml_err(
        "mode: pipe\nfrom: asset\npipe:\n  -\top: tap\n",
        ErrorKind::BadDocument,
    );
}

#[test]
fn yaml_norway_words_as_keys_and_values_block_and_flow() {
    for word in [
        "no", "No", "NO", "yes", "Yes", "YES", "on", "On", "ON", "off", "Off", "OFF", "y", "n",
        "Y", "N",
    ] {
        // Block value.
        let bv = read_yaml(
            &filter_yaml(word),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            first_filter_value(&bv.plan),
            &Operand::Literal(Literal::Text(word.into())),
            "block value failed for {word}"
        );

        // Block key.
        let bk = read_yaml(
            &format!("mode: pipe\nfrom: asset\nparameters:\n  {word}: 1\npipe: []\n"),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            bk.plan.given.get(word),
            Some(&Literal::Int(1)),
            "block key failed for {word}"
        );

        // Flow value.
        let fv = read_yaml(
            &format!("mode: pipe\nfrom: asset\nparameters: {{k: {word}}}\npipe: []\n"),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            fv.plan.given.get("k"),
            Some(&Literal::Text(word.into())),
            "flow value failed for {word}"
        );

        // Flow key.
        let fk = read_yaml(
            &format!("mode: pipe\nfrom: asset\nparameters: {{{word}: 1}}\npipe: []\n"),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(
            fk.plan.given.get(word),
            Some(&Literal::Int(1)),
            "flow key failed for {word}"
        );
    }
}

#[test]
fn yaml_duplicate_anchor_redefinition() {
    let yaml =
        "mode: pipe\nfrom: asset\nparameters:\n  a: &x 1\n  b: *x\n  c: &x 2\n  d: *x\npipe: []\n";
    let doc = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.given.get("a"), Some(&Literal::Int(1)));
    assert_eq!(doc.plan.given.get("b"), Some(&Literal::Int(1)));
    assert_eq!(doc.plan.given.get("c"), Some(&Literal::Int(2)));
    assert_eq!(doc.plan.given.get("d"), Some(&Literal::Int(2)));
}
