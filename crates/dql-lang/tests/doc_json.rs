//! Tests for strict JSON reading, writing, limits, RFC 6901 pointers, and spec case files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use dql_lang::{
    CallArg, CallMode, Condition, DocLimits, DqlError, ErrorKind, Expand, FlagOrList, Head,
    Literal, NearTarget, Operand, ParamOr, ParamType, Place, Plan, PlanOptions, ProjectSpec,
    SelectItem, SetValue, Source, Stage, Step, UnknownKeyPolicy, WarningKind, read_json, read_yaml,
    write_json, write_yaml,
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

fn expect_err_kind(input: &str, kind: ErrorKind) -> Vec<DqlError> {
    let errs = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .expect_err(&format!("expected error {kind:?} for input: {input}"));
    assert!(
        errs.iter().any(|e| e.kind == kind),
        "expected {kind:?}, got {errs:?} for input: {input}"
    );
    errs
}

fn first_filter_value(plan: &Plan) -> &Operand {
    match &plan.pipe[0].step {
        Step::Filter {
            filter: Condition::Test { op, .. },
        } => match op {
            dql_lang::TestOp::Compare(_, val) => val,
            other => panic!("expected Compare, got {other:?}"),
        },
        other => panic!("expected Filter test, got {other:?}"),
    }
}

fn filter_doc(value_json: &str) -> String {
    format!(
        r#"{{"mode":"pipe","from":"asset","pipe":[{{"op":"filter","where":{{"field":"x","op":"==","value":{value_json}}}}}]}}"#
    )
}

#[test]
fn doc_limits_constants_match_spec() {
    assert_eq!(
        DocLimits::CRATE,
        DocLimits {
            max_bytes: 1_048_576,
            max_yaml_expanded_bytes: 1_048_576,
            max_doc_depth: 128,
        }
    );
    assert_eq!(
        DocLimits::LOTAKI,
        DocLimits {
            max_bytes: 262_144,
            max_yaml_expanded_bytes: 1_048_576,
            max_doc_depth: 128,
        }
    );
}

#[test]
fn strict_json_syntax_escapes_and_surrogates() {
    let bad_inputs = [
        "",
        "   ",
        r#"{"mode":"pipe","from":"asset","pipe":[]} trailing"#,
        r#"{"mode":"pipe","from":"asset","pipe":[]},"#,
        "{\"mode\":\"pipe\",\"from\":\"a\nb\",\"pipe\":[]}",
        "{\"mode\":\"pipe\",\"from\":\"a\x00b\",\"pipe\":[]}",
        "{\"mode\":\"pipe\",\"from\":\"a\x1fb\",\"pipe\":[]}",
        r#"{"mode":"pipe","from":"a\xb","pipe":[]}"#,
        r#"{"mode":"pipe","from":"\u123","pipe":[]}"#,
        r#"{"mode":"pipe","from":"\uD800","pipe":[]}"#,
        r#"{"mode":"pipe","from":"\uDC00","pipe":[]}"#,
        r#"{"mode":"pipe","from":"\uD800a","pipe":[]}"#,
        r#"{"mode":"pipe","from":"\uD800\u0041","pipe":[]}"#,
        r#"{"mode":"pipe","from":'asset',"pipe":[]}"#,
        r#"{mode:"pipe","from":"asset","pipe":[]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[],}"#,
    ];
    for input in bad_inputs {
        let errs = expect_err_kind(input, ErrorKind::BadDocument);
        assert!(
            matches!(errs[0].at, Some(Place::Pointer(_))),
            "expected pointer location for {input}: {errs:?}"
        );
    }

    // Valid surrogate pair decodes cleanly to emoji.
    let emoji_doc = r#"{"mode":"pipe","from":"\uD83D\uDE00","pipe":[]}"#;
    let doc = read_json(emoji_doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.head, Head::Source(Source::Dataset("😀".into())));
}

#[test]
fn errors_json_truncated_document() {
    let raw = fs::read_to_string(cases_dir().join("errors.json")).unwrap();
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let case = cases
        .iter()
        .find(|c| c.get("name").and_then(JVal::as_str) == Some("a document that stops"))
        .unwrap();
    let raw_doc = case.get("raw").unwrap().as_str().unwrap();
    expect_err_kind(raw_doc, ErrorKind::BadDocument);
}

#[test]
fn duplicate_keys_rejected_everywhere() {
    let cases = [
        r#"{"mode":"pipe","mode":"pipe","from":"asset","pipe":[]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"rows","rows":[{"a":1,"a":2}]}]}"#,
        r#"{"mode":"pipe","from":"asset","viz":{"type":"bar","config":{"a":1,"a":2}},"pipe":[]}"#,
        r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[{"op":"set","set":{"m":{"$json":{"a":1,"a":2}}}}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"rename","map":{"\u0061":"x","a":"y"}}]}"#,
        r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[{"op":"set","set":{"\u0061":1,"a":2}}]}"#,
        r#"{"\u006d\u006fde":"pipe","mode":"pipe","from":"asset","pipe":[]}"#,
    ];
    for input in cases {
        let errs = expect_err_kind(input, ErrorKind::BadDocument);
        assert!(matches!(errs[0].at, Some(Place::Pointer(_))));
    }
}

#[test]
fn strict_json_numbers_exact_i64_and_overflow() {
    let min_doc = read_json(
        &filter_doc("-9223372036854775808"),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&min_doc.plan),
        &Operand::Literal(Literal::Int(i64::MIN))
    );

    let max_doc = read_json(
        &filter_doc("9223372036854775807"),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&max_doc.plan),
        &Operand::Literal(Literal::Int(i64::MAX))
    );

    let exact_doc = read_json(
        &filter_doc("9007199254740993"),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&exact_doc.plan),
        &Operand::Literal(Literal::Int(9_007_199_254_740_993))
    );

    let neg_zero = read_json(&filter_doc("-0"), &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(
        first_filter_value(&neg_zero.plan),
        &Operand::Literal(Literal::Int(0))
    );

    for (num, expected) in [
        ("1.0", 1.0_f64),
        ("1e3", 1000.0_f64),
        ("-2.5e-1", -0.25_f64),
    ] {
        let doc = read_json(&filter_doc(num), &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
        assert_eq!(
            first_filter_value(&doc.plan),
            &Operand::Literal(Literal::Float(expected))
        );
    }

    for overflow in [
        "9223372036854775808",
        "-9223372036854775809",
        "1e309",
        "-1e309",
    ] {
        expect_err_kind(&filter_doc(overflow), ErrorKind::BadNumber);
    }

    for invalid in ["01", "-01", "+1", "1.", ".5", "1e", "1e+", "1e-", "-"] {
        let input = filter_doc(invalid);
        let errs = read_json(&input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| matches!(e.kind, ErrorKind::BadNumber | ErrorKind::BadDocument)),
            "expected BadNumber or BadDocument for {invalid}, got {errs:?}"
        );
    }
}

#[test]
fn wrappers_text_param_and_call_args() {
    // $text wrapper, $param reference, and non-param "$5 off".
    let text_doc = read_json(
        &filter_doc(r#"{"$text":"$x"}"#),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&text_doc.plan),
        &Operand::Literal(Literal::Text("$x".into()))
    );
    let rt_text = write_json(&text_doc.plan).unwrap();
    assert!(
        rt_text.contains("$text"),
        "expected $text wrapper in {rt_text}"
    );
    let text_reread = read_json(&rt_text, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(text_reread.plan.normalize(), text_doc.plan.normalize());

    let param_doc = read_json(
        &filter_doc(r#""$x""#),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&param_doc.plan),
        &Operand::Param("x".into())
    );

    let price_doc = read_json(
        &filter_doc(r#""$5 off""#),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        first_filter_value(&price_doc.plan),
        &Operand::Literal(Literal::Text("$5 off".into()))
    );

    // callFunction.args: default literalArgs false vs true.
    let call_default = read_json(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"callFunction","name":"f","args":{"c":"$price","p":{"$param":"n"},"t":{"$text":"$x"}}}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    match &call_default.plan.pipe[0].step {
        Step::CallFunction {
            args,
            mode,
            literal_args,
            ..
        } => {
            assert_eq!(*mode, CallMode::PerRow);
            assert!(!literal_args);
            let map: BTreeMap<_, _> = args.iter().cloned().collect();
            assert_eq!(map.get("c"), Some(&CallArg::Column("price".into())));
            assert_eq!(map.get("p"), Some(&CallArg::Param("n".into())));
            assert_eq!(
                map.get("t"),
                Some(&CallArg::Literal(Literal::Text("$x".into())))
            );
        }
        other => panic!("expected CallFunction, got {other:?}"),
    }
    let call_rt = read_json(
        &write_json(&call_default.plan).unwrap(),
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(call_rt.plan.normalize(), call_default.plan.normalize());

    let call_lit = read_json(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"callFunction","name":"f","args":{"x":"$id"},"literalArgs":true}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    match &call_lit.plan.pipe[0].step {
        Step::CallFunction {
            args, literal_args, ..
        } => {
            assert!(*literal_args);
            assert_eq!(
                args,
                &vec![("x".into(), CallArg::Literal(Literal::Text("$id".into())))]
            );
        }
        other => panic!("expected CallFunction, got {other:?}"),
    }
}

#[test]
fn set_and_rows_dollar_rules() {
    // set: $json, expr, $text, param, and plain object rejected.
    let set_doc = read_json(
        r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[{"op":"set","set":{"j":{"$json":{"k":1}},"e":{"expr":"a + 1"},"t":{"$text":"$p"},"p":"$p"}}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    match &set_doc.plan.pipe[0].step {
        Step::Set { assignments } => {
            let map: BTreeMap<_, _> = assignments.iter().cloned().collect();
            let mut inner = BTreeMap::new();
            inner.insert("k".into(), Literal::Int(1));
            assert_eq!(map.get("j"), Some(&SetValue::Json(Literal::Object(inner))));
            assert!(matches!(map.get("e"), Some(SetValue::Expr(e)) if e.source == "a + 1"));
            assert_eq!(
                map.get("t"),
                Some(&SetValue::Operand(Operand::Literal(Literal::Text(
                    "$p".into()
                ))))
            );
            assert_eq!(
                map.get("p"),
                Some(&SetValue::Operand(Operand::Param("p".into())))
            );
        }
        other => panic!("expected Set, got {other:?}"),
    }
    expect_err_kind(
        r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[{"op":"set","set":{"m":{"k":1}}}]}"#,
        ErrorKind::BadShape,
    );

    // rows: "$x" inside row stays literal text; "rows": "$new" is RowsInput::Param.
    let rows_doc = read_json(
        r#"{"mode":"pipe","write":"insert","from":"asset","pipe":[{"op":"rows","rows":[{"name":"$x"}]}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    match &rows_doc.plan.pipe[0].step {
        Step::Rows {
            input: dql_lang::RowsInput::List(items),
        } => {
            assert_eq!(items[0].get("name"), Some(&Literal::Text("$x".into())));
        }
        other => panic!("expected Rows List, got {other:?}"),
    }
    let rows_param = read_json(
        r#"{"mode":"pipe","write":"insert","from":"asset","pipe":[{"op":"rows","rows":"$new"}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert!(matches!(
        &rows_param.plan.pipe[0].step,
        Step::Rows {
            input: dql_lang::RowsInput::Param(name)
        } if name == "new"
    ));
}

#[test]
fn literal_contexts_keep_dollar_strings() {
    // Literal-only contexts keep "$p" as Literal::Text("$p"); description parses param/$text.
    let lit_ctx = read_json(
        r#"{
            "mode":"pipe",
            "from":"asset",
            "params":[
                {"name":"a","type":"string","default":"$p","description":"$p"},
                {"name":"b","type":"string","description":{"$text":"$p"}}
            ],
            "parameters":{"k":"$p"},
            "viz":{"type":"bar","config":{"title":"$p"}},
            "pipe":[
                {"op":"callApp","appId":"app1","payload":{"v":"$p"}},
                {"op":"algo","name":"alg1","params":{"v":"$p"}}
            ]
        }"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        lit_ctx.plan.params[0].default,
        Some(Literal::Text("$p".into()))
    );
    assert_eq!(
        lit_ctx.plan.params[0].description,
        Some(ParamOr::Param("p".into()))
    );
    assert_eq!(
        lit_ctx.plan.params[1].description,
        Some(ParamOr::Value("$p".into()))
    );
    assert_eq!(
        lit_ctx.plan.given.get("k"),
        Some(&Literal::Text("$p".into()))
    );
    assert_eq!(
        lit_ctx
            .plan
            .options
            .viz
            .as_ref()
            .unwrap()
            .config
            .get("title"),
        Some(&Literal::Text("$p".into()))
    );
    match &lit_ctx.plan.pipe[0].step {
        Step::CallApp { payload, .. } => {
            assert_eq!(
                payload.as_ref().unwrap().get("v"),
                Some(&Literal::Text("$p".into()))
            );
        }
        other => panic!("expected CallApp, got {other:?}"),
    }
    match &lit_ctx.plan.pipe[1].step {
        Step::Algo { params, .. } => {
            assert_eq!(
                params.as_ref().unwrap().get("v"),
                Some(&Literal::Text("$p".into()))
            );
        }
        other => panic!("expected Algo, got {other:?}"),
    }
}

#[test]
fn all_top_level_keys_heads_and_param_types() {
    let full = read_json(
        r#"{
            "mode":"pipe",
            "from":{"call":"kg.related_to","args":["$id",1],"named":{"depth":2}},
            "params":[
                {"name":"p1","type":"string","required":true,"default":"hi","description":"desc"},
                {"name":"p2","type":"int32"},
                {"name":"p3","type":"int64"},
                {"name":"p4","type":"float"},
                {"name":"p5","type":"bool"},
                {"name":"p6","type":"datetime"}
            ],
            "parameters":{"p1":"ok"},
            "viz":{"type":"line","config":{"x":"a"},"autoViz":true},
            "expand":true,
            "projectId":"proj-1",
            "withFormulas":true,
            "withFunctions":["fn1"],
            "omit_pipe_stats":true,
            "pipe":[]
        }"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(full.warnings, []);
    assert_eq!(
        full.plan.params.iter().map(|p| p.ty).collect::<Vec<_>>(),
        vec![
            ParamType::String,
            ParamType::Int32,
            ParamType::Int64,
            ParamType::Float,
            ParamType::Bool,
            ParamType::Datetime
        ]
    );
    assert!(full.plan.params[0].required);
    assert_eq!(full.plan.options.project_id.as_deref(), Some("proj-1"));
    assert_eq!(full.plan.options.expand, Some(Expand::All));
    assert_eq!(full.plan.options.with_formulas, Some(FlagOrList::All));
    assert_eq!(
        full.plan.options.with_functions,
        Some(FlagOrList::Names(vec!["fn1".into()]))
    );
    assert!(full.plan.options.omit_pipe_stats);
    assert_eq!(full.plan.options.viz.as_ref().unwrap().auto_viz, Some(true));
    assert!(matches!(
        &full.plan.head,
        Head::Source(Source::Call { name, args, named })
            if name == "kg.related_to"
                && args == &vec![Operand::Param("id".into()), Operand::Literal(Literal::Int(1))]
                && named.get("depth") == Some(&Operand::Literal(Literal::Int(2)))
    ));
}

#[test]
fn write_heads_and_list_options_round_trip() {
    let write_heads = [
        (
            r#"{"mode":"pipe","write":"insert","from":"asset","pipe":[]}"#,
            true,
        ),
        (
            r#"{"mode":"pipe","write":"upsert","from":"asset","on":["code"],"pipe":[]}"#,
            true,
        ),
        (
            r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[]}"#,
            true,
        ),
        (
            r#"{"mode":"pipe","write":"delete","from":"asset","all":true,"pipe":[]}"#,
            true,
        ),
    ];
    for (input, _) in write_heads {
        let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
        let rt = read_json(
            &write_json(&doc.plan).unwrap(),
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        )
        .unwrap();
        assert_eq!(rt.plan.normalize(), doc.plan.normalize());
    }

    // List forms of expand / withFormulas / withFunctions and walk source.
    let list_opts = read_json(
        r#"{
            "mode":"pipe",
            "from":{"walk":"asset","start":["a1"],"links":["part_of"],"direction":"both","to":"asset","depthFrom":0,"depth":3,"rule":"r1","path":true,"budget":{"rows":10,"bytes":100,"ms":50},"as":"w"},
            "expand":["site"],
            "withFormulas":["f1"],
            "withFunctions":true,
            "pipe":[]
        }"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(
        list_opts.plan.options.expand,
        Some(Expand::Columns(vec!["site".into()]))
    );
    assert_eq!(
        list_opts.plan.options.with_formulas,
        Some(FlagOrList::Names(vec!["f1".into()]))
    );
    assert_eq!(list_opts.plan.options.with_functions, Some(FlagOrList::All));
    assert!(matches!(list_opts.plan.head, Head::Source(Source::Walk(_))));
}

#[test]
fn mode_rules_and_two_forms_at_once() {
    // pipe without mode or with classic mode -> BadShape.
    expect_err_kind(r#"{"from":"asset","pipe":[]}"#, ErrorKind::BadShape);
    expect_err_kind(
        r#"{"mode":"classic","from":"asset","pipe":[]}"#,
        ErrorKind::BadShape,
    );
    expect_err_kind(
        r#"{"mode":"sql","from":"asset","pipe":[]}"#,
        ErrorKind::UnknownWord,
    );

    // Every classic top-level key rejected in mode: "pipe".
    let classic_keys = [
        r#""where":{"field":"a","op":"==","value":1}"#,
        r#""having":{"field":"c","op":">","value":1}"#,
        r#""computed":[{"name":"d","expr":"a + 1"}]"#,
        r#""groupBy":["site"]"#,
        r#""aggregate":[{"fn":"COUNT","as":"c"}]"#,
        r#""select":["id"]"#,
        r#""orderBy":[{"field":"id"}]"#,
        r#""limit":10"#,
        r#""offset":1"#,
        r#""join":[{"dataset":"site","on":{"left":"site","right":"site"},"type":"inner"}]"#,
    ];
    for kv in classic_keys {
        let input = format!(r#"{{"mode":"pipe","from":"asset",{kv},"pipe":[]}}"#);
        expect_err_kind(&input, ErrorKind::BadShape);
    }

    // Two forms at once and limit without n (Q48).
    let bad_shapes = [
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"filter","where":{"field":"a","op":"==","value":1,"or":[{"field":"b","op":"==","value":2}]}}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"project","select":["id"],"drop":["site"]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"compute","as":"x","expr":"a","formula":"=A1"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"transform","compute":[{"as":"x","expr":"a","from":"b"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sheet","formulas":[{"as":"x","expr":"a","reduce":"sum(a)"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sample","n":1,"ratio":0.5}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit"}]}"#,
    ];
    for input in bad_shapes {
        expect_err_kind(input, ErrorKind::BadShape);
    }
}

#[test]
fn unknown_steps_operators_and_enum_words() {
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"frobnicate"}]}"#,
        ErrorKind::UnknownStep,
    );
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"Filter","where":{"field":"a","op":"==","value":1}}]}"#,
        ErrorKind::UnknownStep,
    );
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"filter","where":{"field":"a","op":"~=","value":1}}]}"#,
        ErrorKind::UnknownOperator,
    );

    let bad_words = [
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sort","by":[{"field":"id","dir":"down"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sort","by":[{"field":"id","nulls":"middle"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"lookup","dataset":"site","on":{"left":"a","right":"b"},"mode":"outer"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"assert","expr":"true","scope":"all"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"cast","casts":[{"field":"a","to":"int","onError":"ignore"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"cast","casts":[{"field":"a","to":"bytes"}]}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sheet","formulas":[{"as":"x","expr":"1"}],"onError":"ignore"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"fillNulls","method":"median"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"gapfill","field":"t","interval":"1h","method":"mean"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"sample","n":1,"method":"hash"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"pivot","columnKey":"k","valueField":"v","aggregate":"median"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"walk","links":["l"],"direction":"sideways"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"asofJoin","dataset":"q","leftTime":"a","rightTime":"b","direction":"closest"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"join","type":"cross","dataset":"site","on":{"left":"a","right":"b"}}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"callFunction","name":"f","mode":"stream"}]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"dedupe","by":["a"],"keep":"middle"}]}"#,
        r#"{"mode":"pipe","from":"asset","params":[{"name":"p","type":"uint64"}],"pipe":[]}"#,
        r#"{"mode":"pipe","write":"merge","from":"asset","pipe":[]}"#,
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"compute","as":"x","kind":"sql","expr":"1"}]}"#,
    ];
    for input in bad_words {
        expect_err_kind(input, ErrorKind::UnknownWord);
    }
}

#[test]
fn unknown_keys_warn_and_error_with_rfc6901_pointers() {
    let input = r#"{"mode":"pipe","from":"asset","a~b/c":"SECRET_VALUE_1","pipe":[{"op":"limit","n":1,"limt":5}]}"#;
    let warned = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(warned.warnings.len(), 2);
    assert!(
        warned
            .warnings
            .iter()
            .all(|w| w.kind == WarningKind::UnknownKey)
    );
    let ptrs: BTreeSet<&str> = warned
        .warnings
        .iter()
        .filter_map(|w| match &w.at {
            Some(Place::Pointer(p)) => Some(p.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        ptrs.contains("/a~0b~1c"),
        "missing escaped pointer: {ptrs:?}"
    );
    assert!(
        ptrs.contains("/pipe/0/limt"),
        "missing step pointer: {ptrs:?}"
    );

    // UnknownKeyPolicy::Error emits ErrorKind::Unexpected (Q9).
    let errs = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Error).unwrap_err();
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Unexpected));
    assert!(
        errs.iter()
            .any(|e| { matches!(&e.at, Some(Place::Pointer(p)) if p == "/a~0b~1c") })
    );
    assert!(
        errs.iter()
            .any(|e| { matches!(&e.at, Some(Place::Pointer(p)) if p == "/pipe/0/limt") })
    );
    for err in &errs {
        assert!(!format!("{err}").contains("SECRET_VALUE_1"));
        assert!(!format!("{err:?}").contains("SECRET_VALUE_1"));
    }
}

#[test]
fn error_cap_twenty_stops_per_step_and_privacy() {
    // 25 bad steps -> capped at 20 errors.
    let steps = (0..25)
        .map(|i| format!(r#"{{"op":"bad_step_{i}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let doc = format!(r#"{{"mode":"pipe","from":"asset","pipe":[{steps}]}}"#);
    let errs = read_json(&doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    assert_eq!(errs.len(), 20);
    assert_eq!(errs[0].step, Some(0));
    assert_eq!(errs[19].step, Some(19));

    // Stops at first error inside a step, continues to next step.
    let two_in_one = r#"{
        "mode":"pipe",
        "from":"asset",
        "pipe":[
            {"op":"nope","id":"1 bad"},
            {"op":"filter","where":{"field":"x","op":"==","value":1}},
            {"op":"filter","where":{"field":"x","op":"bad_op","value":"SUPER_SECRET_TOKEN_98765"}}
        ]
    }"#;
    let errs = read_json(two_in_one, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    assert_eq!(errs.len(), 2);
    assert_eq!(errs[0].step, Some(0));
    assert_eq!(errs[1].step, Some(2));
    assert!(matches!(&errs[1].at, Some(Place::Pointer(p)) if p.starts_with("/pipe/2/where")));
    for err in &errs {
        assert!(!format!("{err}").contains("SUPER_SECRET_TOKEN_98765"));
        assert!(!format!("{err:?}").contains("SUPER_SECRET_TOKEN_98765"));
    }

    // Privacy in set invalid object and bad_number adjacent field.
    let secret_set = r#"{"mode":"pipe","write":"update","from":"asset","all":true,"pipe":[{"op":"set","set":{"a~b/c":{"secret":"SUPER_SECRET_TOKEN_98765"}}}]}"#;
    let set_errs = read_json(secret_set, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
    assert!(matches!(&set_errs[0].at, Some(Place::Pointer(p)) if p.contains("a~0b~1c")));
    for err in &set_errs {
        assert!(!format!("{err}").contains("SUPER_SECRET_TOKEN_98765"));
        assert!(!format!("{err:?}").contains("SUPER_SECRET_TOKEN_98765"));
    }
}

#[test]
fn write_json_canonical_omissions_invalid_expr_and_non_finite_floats() {
    let plan = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".into())),
        pipe: vec![
            Stage {
                id: None,
                from: None,
                step: Step::Compute {
                    target: "x".into(),
                    source: dql_lang::ComputeSource::Expr(dql_lang::Expr {
                        source: "(((".into(),
                        at: None,
                    }),
                },
                at: None,
            },
            Stage {
                id: None,
                from: None,
                step: Step::Assert {
                    expr: dql_lang::Expr {
                        source: "true".into(),
                        at: None,
                    },
                    scope: dql_lang::AssertScope::Row,
                    message: None,
                },
                at: None,
            },
            Stage {
                id: None,
                from: None,
                step: Step::DropNulls {
                    columns: Vec::new(),
                    any: true,
                },
                at: None,
            },
            Stage {
                id: None,
                from: None,
                step: Step::Project {
                    spec: ProjectSpec::Select(vec![SelectItem::Field {
                        field: "id".into(),
                        alias: None,
                    }]),
                },
                at: None,
            },
            Stage {
                id: None,
                from: None,
                step: Step::CallApp {
                    app_id: "rep".into(),
                    method: None,
                    payload: None,
                    capability: None,
                    batch: true,
                    dataset: None,
                },
                at: None,
            },
        ],
    };
    let out = write_json(&plan).unwrap();
    assert!(out.contains(r#"{"dataset":"asset"}"#) || out.contains(r#"{"dataset": "asset"}"#));
    assert!(out.contains("((("));
    assert!(!out.contains(r#""kind""#));
    assert!(!out.contains(r#""scope""#));
    assert!(!out.contains(r#""any""#));
    assert!(!out.contains(r#""batch""#));
    assert!(!out.contains(r#""columns""#));
    assert!(!out.contains(r#""omit_pipe_stats""#));
    let reread = read_json(&out, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(reread.plan.normalize(), plan.normalize());

    // Non-finite floats rejected with BadNumber.
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut p = plan.clone();
        p.pipe = vec![Stage {
            id: None,
            from: None,
            step: Step::Filter {
                filter: Condition::Test {
                    field: "x".into(),
                    op: dql_lang::TestOp::Compare(
                        dql_lang::CompareOp::Eq,
                        Operand::Literal(Literal::Float(bad)),
                    ),
                    at: None,
                },
            },
            at: None,
        }];
        let err = write_json(&p).unwrap_err();
        assert_eq!(err.kind, ErrorKind::BadNumber);
    }
}

#[test]
fn size_limit_and_one_mib_document() {
    let prefix = r#"{"mode":"pipe","from":"asset","pipe":[{"op":"rows","rows":[{"s":""#;
    let suffix = r#""}]}]}"#;
    let payload_len = DocLimits::CRATE.max_bytes - prefix.len() - suffix.len();
    let mut exact = String::with_capacity(DocLimits::CRATE.max_bytes);
    exact.push_str(prefix);
    exact.extend(std::iter::repeat_n('a', payload_len));
    exact.push_str(suffix);
    assert_eq!(exact.len(), DocLimits::CRATE.max_bytes);

    let ok = read_json(&exact, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(ok.plan.pipe.len(), 1);

    let mut too_big = exact;
    too_big.push(' ');
    expect_err_kind(&too_big, ErrorKind::SourceTooLong);
}

#[test]
fn deep_nesting_does_not_overflow_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = 2000usize;
            let mut arr = String::with_capacity(depth * 2 + 80);
            arr.push_str(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"rows","rows":[{"a":"#);
            arr.extend(std::iter::repeat_n('[', depth));
            arr.extend(std::iter::repeat_n(']', depth));
            arr.push_str("}]}]}");
            let errs = read_json(&arr, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));

            let mut obj = String::with_capacity(depth * 5 + 80);
            obj.push_str(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"rows","rows":[{"a":"#);
            for _ in 0..depth {
                obj.push_str(r#"{"k":"#);
            }
            obj.push('1');
            obj.extend(std::iter::repeat_n('}', depth));
            obj.push_str("}]}]}");
            let errs = read_json(&obj, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn all_non_classic_spec_case_files_round_trip_or_fail_reading() {
    // Known owner-deferred discrepancy: `docs/spec/cases/dql/update.json` case `"no set"`
    // expects `"missing"`, while `dql-lang`'s `Plan::check()` returns `ErrorKind::WrongPlace`
    // (matching `spec/dql.md#writing`). It is left untouched here and still decodes cleanly
    // through `read_json` since `stops_at` is not `"reading"`.
    let dir = cases_dir();
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    entries.sort();
    assert_eq!(entries.len(), 60);

    let mut reading_errors = 0usize;
    let mut round_tripped = 0usize;
    let mut rt_cases = 0usize;

    for path in entries {
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        if name == "classic.json" {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let root = parse_jval(&text);
        let cases = root.get("cases").unwrap().as_list().unwrap();
        for case in cases {
            let Some(doc_val) = case.get("document") else {
                continue;
            };
            let case_name = case.get("name").and_then(JVal::as_str).unwrap_or("?");
            if case.get("stops_at").and_then(JVal::as_str) == Some("reading") {
                let expected = case
                    .get("expect")
                    .and_then(|e| e.get("error"))
                    .and_then(JVal::as_str)
                    .unwrap();
                let errs = read_json(doc_val.raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                    .expect_err(&format!("{name} :: {case_name} should fail reading"));
                assert!(
                    errs.iter().any(|e| e.kind.name() == expected),
                    "{name} :: {case_name}: expected {expected}, got {errs:?}"
                );
                reading_errors += 1;
            } else {
                let parsed = read_json(doc_val.raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                    .unwrap_or_else(|e| panic!("{name} :: {case_name} failed read_json: {e:?}"));
                assert!(
                    parsed.warnings.is_empty(),
                    "{name} :: {case_name} emitted unexpected warnings: {:?}",
                    parsed.warnings
                );
                let written = write_json(&parsed.plan)
                    .unwrap_or_else(|e| panic!("{name} :: {case_name} failed write_json: {e:?}"));
                let reread = read_json(&written, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                    .unwrap_or_else(|e| {
                        panic!("{name} :: {case_name} failed reread on {written}: {e:?}")
                    });
                assert_eq!(
                    reread.plan.normalize(),
                    parsed.plan.normalize(),
                    "{name} :: {case_name} did not round-trip"
                );
                round_tripped += 1;
                if name == "round_trip.json" {
                    rt_cases += 1;
                }
            }
        }
    }

    assert!(
        reading_errors >= 25,
        "expected reading error cases, got {reading_errors}"
    );
    assert_eq!(rt_cases, 243);
    assert!(
        round_tripped >= 850,
        "expected >= 850 round-tripped docs, got {round_tripped}"
    );
}

#[test]
fn near_text_dollar_round_trips_json_and_yaml() {
    let plan = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".into())),
        pipe: vec![Stage {
            id: None,
            from: None,
            step: Step::Near {
                field: "notes".into(),
                target: NearTarget::Text("$v".into()),
                within: None,
                alias: None,
            },
            at: None,
        }],
    };
    let json = write_json(&plan).unwrap();
    let jrt = read_json(&json, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .unwrap_or_else(|e| panic!("near text JSON round-trip failed on {json}: {e:?}"));
    assert_eq!(jrt.plan.normalize(), plan.normalize());
    assert!(matches!(
        &jrt.plan.pipe[0].step,
        Step::Near {
            target: NearTarget::Text(t),
            ..
        } if t == "$v"
    ));

    let yaml = write_yaml(&plan).unwrap();
    let yrt = read_yaml(&yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .unwrap_or_else(|e| panic!("near text YAML round-trip failed on:\n{yaml}\n{e:?}"));
    assert_eq!(yrt.plan.normalize(), plan.normalize());
    assert!(matches!(
        &yrt.plan.pipe[0].step,
        Step::Near {
            target: NearTarget::Text(t),
            ..
        } if t == "$v"
    ));
}

#[test]
fn literal_objects_shaped_like_wrappers_round_trip() {
    let mut text_obj = BTreeMap::new();
    text_obj.insert("$text".into(), Literal::Text("hello".into()));
    let filter_plan = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".into())),
        pipe: vec![Stage {
            id: None,
            from: None,
            step: Step::Filter {
                filter: Condition::Test {
                    field: "x".into(),
                    op: dql_lang::TestOp::Compare(
                        dql_lang::CompareOp::Eq,
                        Operand::Literal(Literal::Object(text_obj.clone())),
                    ),
                    at: None,
                },
            },
            at: None,
        }],
    };
    let fjson = write_json(&filter_plan).unwrap();
    let frt = read_json(&fjson, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .unwrap_or_else(|e| panic!("filter wrapper-shaped object failed on {fjson}: {e:?}"));
    assert_eq!(
        first_filter_value(&frt.plan),
        &Operand::Literal(Literal::Object(text_obj))
    );

    let mut param_obj = BTreeMap::new();
    param_obj.insert("$param".into(), Literal::Text("n".into()));
    for literal_args in [true, false] {
        let call_plan = Plan {
            params: Vec::new(),
            given: BTreeMap::new(),
            options: PlanOptions::default(),
            head: Head::Source(Source::Dataset("asset".into())),
            pipe: vec![Stage {
                id: None,
                from: None,
                step: Step::CallFunction {
                    name: "f".into(),
                    args: vec![(
                        "a".into(),
                        CallArg::Literal(Literal::Object(param_obj.clone())),
                    )],
                    alias: None,
                    mode: CallMode::PerRow,
                    pure: false,
                    literal_args,
                },
                at: None,
            }],
        };
        let cjson = write_json(&call_plan).unwrap();
        let crt =
            read_json(&cjson, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_or_else(|e| {
                panic!("callFunction literal_args={literal_args} failed on {cjson}: {e:?}")
            });
        match &crt.plan.pipe[0].step {
            Step::CallFunction { args, .. } => {
                assert_eq!(
                    args,
                    &vec![(
                        "a".into(),
                        CallArg::Literal(Literal::Object(param_obj.clone()))
                    )],
                    "literal_args={literal_args} misinterpreted object on {cjson}"
                );
            }
            other => panic!("expected CallFunction, got {other:?}"),
        }
    }
}

#[test]
fn gapfill_rejects_both_end_and_to() {
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"gapfill","field":"t","interval":"1h","end":"2026-01-02","to":"2026-01-03"}]}"#,
        ErrorKind::BadShape,
    );
}

#[test]
fn branch_null_else_missing_pipe_wrapper_extra_keys_and_read_write_flags() {
    let br = read_json(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"branch","when":"a > 1","then":[{"op":"tap"}],"else":null}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert!(matches!(
        &br.plan.pipe[0].step,
        Step::Branch { else_pipe, .. } if else_pipe.is_empty()
    ));

    expect_err_kind(
        &filter_doc(r#"{"$text":"$x","extra":1}"#),
        ErrorKind::BadShape,
    );
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"callFunction","name":"f","args":{"p":{"$param":"n","extra":1}}}]}"#,
        ErrorKind::BadShape,
    );

    let no_pipe = read_json(
        r#"{"mode":"pipe","from":"asset"}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    assert_eq!(no_pipe.plan.pipe, Vec::new());

    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","on":["code"],"pipe":[]}"#,
        ErrorKind::BadShape,
    );
    expect_err_kind(
        r#"{"mode":"pipe","from":"asset","all":true,"pipe":[]}"#,
        ErrorKind::BadShape,
    );
}

#[test]
fn deep_large_key_json_parses_within_sanity_bound() {
    let mut input = String::from(r#"{"mode":"pipe","from":"asset","parameters":"#);
    let pad = "k".repeat(4000);
    for i in 0..100 {
        input.push_str(&format!(r#"{{"k{i:03}_{pad}":"#));
    }
    input.push('[');
    for i in 0..1000 {
        if i > 0 {
            input.push(',');
        }
        input.push_str(&i.to_string());
    }
    input.push(']');
    input.extend(std::iter::repeat_n('}', 100));
    input.push_str(r#","pipe":[]}"#);
    assert!(input.len() < DocLimits::CRATE.max_bytes);

    let start = std::time::Instant::now();
    let doc = read_json(&input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(doc.plan.pipe, Vec::new());
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "parsing 100 nested 4 KB keys + 1,000 ints took too long: {elapsed:?}"
    );
}
