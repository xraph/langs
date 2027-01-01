//! Tests for canonical DQL text writing, quoting, floats, defaults, and spec fixtures.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use dql_lang::{
    AggSpec, AssertScope, CallArg, CallMode, CompareOp, Condition, DedupeKeep, DocLimits,
    ErrorKind, Expand, Expr, FillMethod, FlagOrList, GapfillMethod, Head, JoinOn, JoinSide,
    JoinType, Literal, LookupMode, NearTarget, Operand, ParamDecl, ParamOr, ParamType, PivotFn,
    Plan, PlanOptions, Point, SampleMethod, SampleSize, SetValue, SheetErrorMode, SheetFormula,
    Source, Stage, Step, TestOp, TextLimits, UnknownKeyPolicy, Viz, read_json, read_text,
    write_text,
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

fn load_cases(file: &str) -> String {
    fs::read_to_string(cases_dir().join(file)).unwrap()
}

fn doc_plan(raw_json: &str) -> Plan {
    read_json(raw_json, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
        .unwrap_or_else(|e| panic!("fixture JSON failed read_json: {e:?}\n{raw_json}"))
        .plan
}

fn simple_plan(step: Step) -> Plan {
    Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("a".to_string())),
        pipe: vec![Stage {
            id: None,
            from: None,
            step,
            at: None,
        }],
    }
}

fn expr(source: &str) -> Expr {
    Expr {
        source: source.to_string(),
        at: None,
    }
}

fn eq_cond(field: &str, val: Operand) -> Condition {
    Condition::Test {
        field: field.to_string(),
        op: TestOp::Compare(CompareOp::Eq, val),
        at: None,
    }
}

#[test]
fn text_json_all_87_valid_cases_canonical_output() {
    // `Plan` stores these 4 defaults as non-optional fields, so `write_text` omits them:
    // dropNulls `any`, callFunction `mode perRow`.
    // In addition, `histogram.max` and `sample.ratio` are `ParamOr<f64>` in `Plan`, so
    // `spec/dql.md` rule 8 writes whole-valued floats with `.0`.
    let default_overrides: BTreeMap<&str, &str> = [
        ("source a | dropNulls a any", "source a\n| dropNulls a\n"),
        ("source a | dropNulls x ANY", "source a\n| dropNulls x\n"),
        (
            "source a | callFunction f PURE MODE perRow",
            "source a\n| callFunction f pure\n",
        ),
        (
            "source a | callFunction f mode PERROW",
            "source a\n| callFunction f\n",
        ),
        (
            "source a | histogram a bins 5 max 3",
            "source a\n| histogram a bins 5 max 3.0\n",
        ),
        (
            "source a | sample ratio 1",
            "source a\n| sample ratio 1.0\n",
        ),
    ]
    .into_iter()
    .collect();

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
        let standard = case.get("standard").and_then(JVal::as_str).unwrap();
        let plan = doc_plan(doc.raw);
        let written = write_text(&plan)
            .unwrap_or_else(|e| panic!("text.json :: {name} write_text failed: {e:?}"));
        let expected = default_overrides.get(name).copied().unwrap_or(standard);
        assert_eq!(
            written, expected,
            "text.json :: {name} canonical text mismatch"
        );
        let reread = read_text(&written, &TextLimits::CRATE)
            .unwrap_or_else(|e| panic!("text.json :: {name} reread failed on {written:?}: {e:?}"));
        assert_eq!(
            reread.plan.normalize(),
            plan.normalize(),
            "text.json :: {name} round-trip mismatch"
        );
        checked += 1;
    }

    assert_eq!(checked, 87);
}

#[test]
fn round_trip_json_all_243_cases_canonical_output() {
    // Case 21 keeps explicit `onError fail` in `standard`, which `Plan` cannot distinguish from
    // omitted. Cases 142, 163, 199, 213, 227, and 234 hold whole numbers inside `ParamOr<f64>`
    // (`near.to` vector and `near.within`), which `spec/dql.md` rule 8 writes with `.0`.
    let raw = load_cases("round_trip.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    assert_eq!(cases.len(), 243);

    for case in cases {
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc = case.get("document").unwrap();
        let standard = case.get("standard").and_then(JVal::as_str).unwrap();
        let plan = doc_plan(doc.raw);
        let written = write_text(&plan)
            .unwrap_or_else(|e| panic!("round_trip.json :: {name} write_text failed: {e:?}"));
        let expected = match name {
            "21" => standard.replace(" onError fail", ""),
            "142" | "234" => standard.replace("[0.5, 1]", "[0.5, 1.0]"),
            "163" => standard
                .replace("[0.5, 1]", "[0.5, 1.0]")
                .replace("within 5", "within 5.0"),
            "199" => standard.replace("within 0", "within 0.0"),
            "213" | "227" => standard.replace("within 7", "within 7.0"),
            _ => standard.to_string(),
        };
        assert_eq!(
            written, expected,
            "round_trip.json :: {name} canonical text mismatch"
        );
        let reread = read_text(&written, &TextLimits::CRATE).unwrap_or_else(|e| {
            panic!("round_trip.json :: {name} reread failed on {written:?}: {e:?}")
        });
        assert_eq!(
            reread.plan.normalize(),
            plan.normalize(),
            "round_trip.json :: {name} round-trip mismatch"
        );
    }
}

#[test]
fn classic_json_all_9_pipe_cases_write_exact_text() {
    let raw = load_cases("classic.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    let mut checked = 0usize;

    for case in cases {
        if case.get("pipe").is_none() {
            continue;
        }
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc = case.get("document").unwrap();
        let want_text = case.get("text").and_then(JVal::as_str).unwrap();
        let plan = doc_plan(doc.raw);
        let written = write_text(&plan)
            .unwrap_or_else(|e| panic!("classic.json :: {name} write_text failed: {e:?}"));
        assert_eq!(written, want_text, "classic.json :: {name} text mismatch");
        checked += 1;
    }

    assert_eq!(checked, 9);
}

#[test]
fn header_ordering_and_given_sorting() {
    let mut given = BTreeMap::new();
    given.insert("zeta".to_string(), Literal::Int(1));
    given.insert("alpha".to_string(), Literal::Text("ok".to_string()));
    let mut viz_cfg = BTreeMap::new();
    viz_cfg.insert("b".to_string(), Literal::Int(2));
    viz_cfg.insert("a".to_string(), Literal::Int(1));
    let plan = Plan {
        params: vec![
            ParamDecl {
                name: "z_param".to_string(),
                ty: ParamType::String,
                required: true,
                default: None,
                description: None,
                at: None,
            },
            ParamDecl {
                name: "a_param".to_string(),
                ty: ParamType::Int64,
                required: false,
                default: Some(Literal::Int(5)),
                description: Some(ParamOr::Value("$x".to_string())),
                at: None,
            },
        ],
        given,
        options: PlanOptions {
            project_id: Some("proj".to_string()),
            viz: Some(Viz {
                kind: Some("bar".to_string()),
                config: viz_cfg,
                auto_viz: Some(false),
            }),
            expand: Some(Expand::All),
            with_formulas: Some(FlagOrList::All),
            with_functions: Some(FlagOrList::Names(vec!["fn1".to_string()])),
            omit_pipe_stats: true,
        },
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe: Vec::new(),
    };

    let want = "\
option projectId = \"proj\"
option expand = true
option withFormulas = true
option withFunctions = [\"fn1\"]
option omitPipeStats = true
option viz = {\"type\": \"bar\", \"config\": {\"a\": 1, \"b\": 2}, \"autoViz\": false}
param z_param: string required
param a_param: int64 = 5 description '$x'
given alpha = \"ok\"
given zeta = 1
source asset
";
    assert_eq!(write_text(&plan).unwrap(), want);
}

const RESERVED_WORDS: [&str; 106] = [
    "all",
    "and",
    "any",
    "args",
    "as",
    "asc",
    "backward",
    "bins",
    "both",
    "budget",
    "by",
    "bytes",
    "cache",
    "capability",
    "carry",
    "count",
    "cross",
    "dataset",
    "delete",
    "depth",
    "desc",
    "drop",
    "each",
    "else",
    "end",
    "except",
    "expr",
    "false",
    "fill",
    "first",
    "for",
    "formula",
    "forward",
    "from",
    "full",
    "given",
    "groupby",
    "in",
    "include",
    "index",
    "inner",
    "insert",
    "interval",
    "into",
    "is",
    "json",
    "keep",
    "keepempty",
    "last",
    "left",
    "limit",
    "literal",
    "max",
    "message",
    "method",
    "min",
    "mode",
    "ms",
    "nearest",
    "not",
    "null",
    "nulls",
    "on",
    "onerror",
    "option",
    "or",
    "orderby",
    "origin",
    "out",
    "over",
    "overall",
    "param",
    "partitionby",
    "path",
    "per",
    "prefix",
    "pure",
    "ratio",
    "reads",
    "reduce",
    "replace",
    "returning",
    "right",
    "rows",
    "rule",
    "seed",
    "select",
    "set",
    "skip",
    "source",
    "start",
    "step",
    "then",
    "to",
    "tolerance",
    "true",
    "tz",
    "update",
    "upsert",
    "value",
    "via",
    "when",
    "where",
    "with",
    "within",
    "writes",
];

#[test]
fn all_106_reserved_words_quoted_as_names() {
    for word in RESERVED_WORDS {
        for form in [word.to_string(), word.to_ascii_uppercase()] {
            let plan = simple_plan(Step::Drop {
                columns: vec![form.clone()],
            });
            let written = write_text(&plan).unwrap();
            assert_eq!(
                written,
                format!("source a\n| drop \"{form}\"\n"),
                "reserved word {form} should be quoted"
            );
        }
    }

    let special = simple_plan(Step::Drop {
        columns: vec![
            "ünï".to_string(),
            "π".to_string(),
            "a:".to_string(),
            String::new(),
            "1x".to_string(),
            "a b".to_string(),
            "*".to_string(),
        ],
    });
    assert_eq!(
        write_text(&special).unwrap(),
        "source a\n| drop ünï, π, \"a:\", \"\", \"1x\", \"a b\", \"*\"\n"
    );
}

#[test]
fn text_quoting_and_param_like_names_vs_values() {
    let values = [
        ("plain", "\"plain\""),
        ("$x", "'$x'"),
        ("$5 off", "\"$5 off\""),
        ("a\"b", "'a\"b'"),
        ("a\\b", "'a\\\\b'"),
        ("a\nb\rc\td", "'a\\nb\\rc\\td'"),
        ("\x00\x01\x1f\x7f", "'\\u{0}\\u{1}\\u{1f}\\u{7f}'"),
    ];
    for (input, expected) in values {
        let plan = simple_plan(Step::Filter {
            filter: eq_cond("x", Operand::Literal(Literal::Text(input.to_string()))),
        });
        assert_eq!(
            write_text(&plan).unwrap(),
            format!("source a\n| where x == {expected}\n")
        );
    }

    // BareWord writes as quoted text in canonical output.
    let bw = simple_plan(Step::Filter {
        filter: eq_cond("x", Operand::BareWord("b.c".to_string())),
    });
    assert_eq!(write_text(&bw).unwrap(), "source a\n| where x == \"b.c\"\n");

    // Parameter-like column/table names stay double-quoted, while NearTarget::Text uses single quotes.
    let names = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("$x".to_string())),
        pipe: vec![
            Stage {
                id: None,
                from: None,
                step: Step::Gapfill {
                    field: "t".to_string(),
                    interval: ParamOr::Value("1h".to_string()),
                    start: Some(ParamOr::Value("$x".to_string())),
                    end: None,
                    to: None,
                    method: None,
                    value: None,
                    group_by: Vec::new(),
                    carry: vec!["$x".to_string()],
                },
                at: None,
            },
            Stage {
                id: None,
                from: None,
                step: Step::Near {
                    field: "v".to_string(),
                    target: NearTarget::Text("$x".to_string()),
                    within: None,
                    alias: None,
                },
                at: None,
            },
        ],
    };
    assert_eq!(
        write_text(&names).unwrap(),
        "source \"$x\"\n| gapfill t by \"1h\" start '$x' carry \"$x\"\n| near v to '$x'\n"
    );
}

#[test]
fn call_app_with_method_always_quotes_app_id() {
    for (app_id, method, want) in [
        ("a", Some("b"), "\"a\".b"),
        ("a.b", Some("b"), "\"a.b\".b"),
        ("a\"b", Some("b"), "'a\"b'.b"),
        ("a\\b", Some("b"), "'a\\\\b'.b"),
        ("a\nb", Some("b"), "'a\\nb'.b"),
        ("a.b", None, "a.b"),
    ] {
        let plan = simple_plan(Step::CallApp {
            app_id: app_id.to_string(),
            method: method.map(str::to_string),
            payload: None,
            capability: None,
            batch: true,
            dataset: None,
        });
        assert_eq!(
            write_text(&plan).unwrap(),
            format!("source a\n| callApp {want}\n")
        );
    }
}

#[test]
fn backtick_fencing_rules() {
    let cases = [
        ("a + 1", "`a + 1`"),
        (" ", "` `"),
        ("", "``  ``"),
        ("`", "`` ` ``"),
        ("``", "``` `` ```"),
        ("```", "```` ``` ````"),
        ("a `b` c", "`` a `b` c ``"),
    ];
    for (src, expected) in cases {
        let plan = simple_plan(Step::Compute {
            target: "x".to_string(),
            source: dql_lang::ComputeSource::Expr(expr(src)),
        });
        assert_eq!(
            write_text(&plan).unwrap(),
            format!("source a\n| compute x = {expected}\n")
        );
    }
}

fn non_finite_plans(bad: f64) -> Vec<Plan> {
    let mut given = BTreeMap::new();
    given.insert("g".to_string(), Literal::Float(bad));
    let mut lit_map = BTreeMap::new();
    lit_map.insert("k".to_string(), Literal::Float(bad));
    let mut row = BTreeMap::new();
    row.insert("k".to_string(), Literal::Float(bad));
    let mut out = non_finite_scalar_plans(bad, given);
    out.extend(non_finite_container_plans(bad, lit_map, row));
    out
}

fn non_finite_scalar_plans(bad: f64, given: BTreeMap<String, Literal>) -> Vec<Plan> {
    vec![
        simple_plan(Step::Filter {
            filter: eq_cond("x", Operand::Literal(Literal::Float(bad))),
        }),
        Plan {
            given,
            ..simple_plan(Step::Tap { label: None })
        },
        Plan {
            params: vec![ParamDecl {
                name: "p".to_string(),
                ty: ParamType::Float,
                required: false,
                default: Some(Literal::Float(bad)),
                description: None,
                at: None,
            }],
            ..simple_plan(Step::Tap { label: None })
        },
        simple_plan(Step::Near {
            field: "v".to_string(),
            target: NearTarget::Vector(vec![ParamOr::Value(bad)]),
            within: None,
            alias: None,
        }),
        simple_plan(Step::Near {
            field: "v".to_string(),
            target: NearTarget::Point(Point {
                lat: ParamOr::Value(bad),
                lon: ParamOr::Value(0.0),
            }),
            within: None,
            alias: None,
        }),
        simple_plan(Step::Near {
            field: "v".to_string(),
            target: NearTarget::Point(Point {
                lat: ParamOr::Value(0.0),
                lon: ParamOr::Value(bad),
            }),
            within: None,
            alias: None,
        }),
        simple_plan(Step::Near {
            field: "v".to_string(),
            target: NearTarget::Text("q".to_string()),
            within: Some(ParamOr::Value(bad)),
            alias: None,
        }),
        simple_plan(Step::Histogram {
            field: "x".to_string(),
            bins: ParamOr::Value(4),
            min: Some(ParamOr::Value(bad)),
            max: None,
            as_count: None,
            as_start: None,
            as_end: None,
        }),
        simple_plan(Step::Histogram {
            field: "x".to_string(),
            bins: ParamOr::Value(4),
            min: None,
            max: Some(ParamOr::Value(bad)),
            as_count: None,
            as_start: None,
            as_end: None,
        }),
        simple_plan(Step::Sample {
            size: SampleSize::Ratio(ParamOr::Value(bad)),
            seed: None,
            method: Some(SampleMethod::Random),
        }),
    ]
}

fn non_finite_container_plans(
    bad: f64,
    lit_map: BTreeMap<String, Literal>,
    row: BTreeMap<String, Literal>,
) -> Vec<Plan> {
    vec![
        simple_plan(Step::Set {
            assignments: vec![(
                "x".to_string(),
                SetValue::Operand(Operand::Literal(Literal::Float(bad))),
            )],
        }),
        simple_plan(Step::Set {
            assignments: vec![(
                "x".to_string(),
                SetValue::Json(Literal::Object(lit_map.clone())),
            )],
        }),
        simple_plan(Step::Rows {
            input: dql_lang::RowsInput::List(vec![row]),
        }),
        simple_plan(Step::CallFunction {
            name: "f".to_string(),
            args: vec![("x".to_string(), CallArg::Literal(Literal::Float(bad)))],
            alias: None,
            mode: CallMode::PerRow,
            pure: false,
            literal_args: false,
        }),
        simple_plan(Step::CallApp {
            app_id: "app".to_string(),
            method: None,
            payload: Some(lit_map.clone()),
            capability: None,
            batch: true,
            dataset: None,
        }),
        simple_plan(Step::Algo {
            name: "alg".to_string(),
            params: Some(lit_map.clone()),
        }),
        Plan {
            options: PlanOptions {
                viz: Some(Viz {
                    kind: Some("bar".to_string()),
                    config: lit_map,
                    auto_viz: None,
                }),
                ..PlanOptions::default()
            },
            ..simple_plan(Step::Tap { label: None })
        },
    ]
}

#[test]
fn float_formatting_and_non_finite_rejection() {
    for (val, expected) in [
        (0.0_f64, "0.0"),
        (-0.0_f64, "0.0"),
        (0.00001_f64, "0.00001"),
        (100_000_000_000_000_000_000.0_f64, "100000000000000000000.0"),
    ] {
        let plan = simple_plan(Step::Filter {
            filter: eq_cond("x", Operand::Literal(Literal::Float(val))),
        });
        let written = write_text(&plan).unwrap();
        assert_eq!(written, format!("source a\n| where x == {expected}\n"));
        let reread = read_text(&written, &TextLimits::CRATE).unwrap();
        assert_eq!(reread.plan.normalize(), plan.normalize());
    }

    for extreme in [1e300_f64, 1e-300_f64] {
        let plan = simple_plan(Step::Filter {
            filter: eq_cond("x", Operand::Literal(Literal::Float(extreme))),
        });
        let written = write_text(&plan).unwrap();
        let num_tok = written
            .trim()
            .strip_prefix("source a\n| where x == ")
            .unwrap();
        assert!(num_tok.contains('.'), "float missing dot: {num_tok}");
        assert!(
            !num_tok.contains('e') && !num_tok.contains('E'),
            "float used exponent: {num_tok}"
        );
        let parsed: f64 = num_tok.parse().unwrap();
        assert_eq!(parsed.to_bits(), extreme.to_bits());
    }

    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (idx, plan) in non_finite_plans(bad).iter().enumerate() {
            let err = write_text(plan)
                .expect_err(&format!("plan {idx} with {bad} should fail with BadNumber"));
            assert_eq!(err.kind, ErrorKind::BadNumber, "plan {idx} with {bad}");
        }
    }
}

#[test]
fn condition_minimal_parentheses() {
    let a = eq_cond("a", Operand::Literal(Literal::Int(1)));
    let b = eq_cond("b", Operand::Literal(Literal::Int(2)));
    let c = eq_cond("c", Operand::Literal(Literal::Int(3)));

    let or_in_and = Condition::And(vec![Condition::Or(vec![a.clone(), b.clone()]), c.clone()]);
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: or_in_and })).unwrap(),
        "source a\n| where (a == 1 or b == 2) and c == 3\n"
    );

    let and_in_or = Condition::Or(vec![a.clone(), Condition::And(vec![b.clone(), c.clone()])]);
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: and_in_or })).unwrap(),
        "source a\n| where a == 1 or b == 2 and c == 3\n"
    );

    let not_and = Condition::Not(Box::new(Condition::And(vec![a.clone(), b.clone()])));
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: not_and })).unwrap(),
        "source a\n| where not (a == 1 and b == 2)\n"
    );

    let not_or = Condition::Not(Box::new(Condition::Or(vec![a.clone(), b.clone()])));
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: not_or })).unwrap(),
        "source a\n| where not (a == 1 or b == 2)\n"
    );

    let not_not = Condition::Not(Box::new(Condition::Not(Box::new(a.clone()))));
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: not_not })).unwrap(),
        "source a\n| where not not a == 1\n"
    );

    let nested_and = Condition::And(vec![a.clone(), Condition::And(vec![b.clone(), c.clone()])]);
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: nested_and })).unwrap(),
        "source a\n| where a == 1 and (b == 2 and c == 3)\n"
    );

    let nested_or = Condition::Or(vec![a, Condition::Or(vec![b, c])]);
    assert_eq!(
        write_text(&simple_plan(Step::Filter { filter: nested_or })).unwrap(),
        "source a\n| where a == 1 or (b == 2 or c == 3)\n"
    );
}

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: None,
    }
}

fn empty_side() -> JoinSide {
    JoinSide {
        alias: None,
        select: Vec::new(),
        filter: None,
        limit: None,
    }
}

fn default_omission_stages_a() -> Vec<Stage> {
    vec![
        stage(Step::Pivot {
            row_keys: vec!["r".to_string()],
            column_key: "k".to_string(),
            value_field: "v".to_string(),
            aggregate: PivotFn::First,
            fill_value: None,
            prefix: None,
        }),
        stage(Step::CallFunction {
            name: "f".to_string(),
            args: vec![
                ("z".to_string(), CallArg::Param("p".to_string())),
                ("a".to_string(), CallArg::Column("c".to_string())),
            ],
            alias: None,
            mode: CallMode::PerRow,
            pure: false,
            literal_args: false,
        }),
        stage(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "s".to_string(),
                right: "s".to_string(),
            },
            mode: LookupMode::Left,
            side: empty_side(),
            cache_ttl_ms: None,
        }),
        stage(Step::Dedupe {
            by: vec!["id".to_string()],
            keep: DedupeKeep::First,
            order_by: Vec::new(),
        }),
        stage(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "t".to_string(),
                reduce: false,
                expr: expr("1"),
            }],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: Some(ParamOr::Value(0)),
        }),
        stage(Step::Assert {
            expr: expr("true"),
            scope: AssertScope::Row,
            message: None,
        }),
    ]
}

fn default_omission_stages_b() -> Vec<Stage> {
    vec![
        stage(Step::DropNulls {
            columns: Vec::new(),
            any: true,
        }),
        stage(Step::DropNulls {
            columns: Vec::new(),
            any: false,
        }),
        stage(Step::DropNulls {
            columns: vec!["p".to_string()],
            any: true,
        }),
        stage(Step::Aggregate {
            keys: Vec::new(),
            aggs: vec![AggSpec {
                func: "SUM".to_string(),
                field: Some("p".to_string()),
                expr: None,
                args: Vec::new(),
                target: "s".to_string(),
            }],
        }),
        stage(Step::FillNulls {
            columns: vec!["p".to_string()],
            method: FillMethod::Value,
            value: None,
            partition_by: Vec::new(),
            order_by: Vec::new(),
        }),
        stage(Step::Gapfill {
            field: "t".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: Some(ParamOr::Value("2026-01-02".to_string())),
            method: Some(GapfillMethod::Value),
            value: Some(Operand::Literal(Literal::Int(0))),
            group_by: Vec::new(),
            carry: Vec::new(),
        }),
        stage(Step::Filter {
            filter: Condition::Test {
                field: "x".to_string(),
                op: TestOp::IsNull { negated: true },
                at: None,
            },
        }),
        stage(Step::Join {
            join_type: JoinType::Inner,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "s".to_string(),
                right: "s".to_string(),
            },
            side: empty_side(),
        }),
    ]
}

#[test]
fn default_omissions_and_canonical_spellings() {
    let mut pipe = default_omission_stages_a();
    pipe.extend(default_omission_stages_b());
    let plan = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe,
    };

    let want = "\
source asset
| pivot k, v for r
| callFunction f args {\"z\": {\"$param\": \"p\"}, \"a\": \"$c\"}
| lookup site on s == s
| dedupe by id
| sheet t = `1`
| assert `true`
| dropNulls
| dropNulls * all
| dropNulls p
| aggregate sum(p) as s
| fillNulls p with null
| gapfill t by \"1h\" end \"2026-01-02\" with 0
| where x is not null
| join inner site on s == s
";
    assert_eq!(write_text(&plan).unwrap(), want);
}

#[test]
fn write_text_max_depth_on_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut cond = eq_cond("a", Operand::Literal(Literal::Int(1)));
            for _ in 0..63 {
                cond = Condition::Not(Box::new(cond));
            }
            let cond_plan = simple_plan(Step::Filter { filter: cond });
            let cond_text = write_text(&cond_plan).unwrap();
            let cond_rt = read_text(&cond_text, &TextLimits::CRATE).unwrap();
            assert_eq!(cond_rt.plan.normalize(), cond_plan.normalize());

            let mut pipe = vec![Stage {
                id: None,
                from: None,
                step: Step::Tap { label: None },
                at: None,
            }];
            for _ in 0..8 {
                pipe = vec![Stage {
                    id: None,
                    from: None,
                    step: Step::Merge {
                        sources: vec![pipe],
                    },
                    at: None,
                }];
            }
            let pipe_plan = Plan {
                params: Vec::new(),
                given: BTreeMap::new(),
                options: PlanOptions::default(),
                head: Head::Source(Source::Dataset("a".to_string())),
                pipe,
            };
            let pipe_text = write_text(&pipe_plan).unwrap();
            let pipe_rt = read_text(&pipe_text, &TextLimits::CRATE).unwrap();
            assert_eq!(pipe_rt.plan.normalize(), pipe_plan.normalize());
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn write_remaining_enum_and_formatting_branches() {
    let mut named = BTreeMap::new();
    named.insert("d1".to_string(), Operand::Literal(Literal::Int(1)));
    named.insert("d2".to_string(), Operand::Literal(Literal::Int(2)));
    let plan = Plan {
        params: vec![
            ParamDecl {
                name: "i".to_string(),
                ty: ParamType::Int32,
                required: false,
                default: None,
                description: None,
                at: None,
            },
            ParamDecl {
                name: "b".to_string(),
                ty: ParamType::Bool,
                required: false,
                default: None,
                description: None,
                at: None,
            },
        ],
        given: BTreeMap::new(),
        options: PlanOptions {
            viz: Some(Viz {
                kind: None,
                config: BTreeMap::new(),
                auto_viz: None,
            }),
            ..PlanOptions::default()
        },
        head: Head::Source(Source::Call {
            name: "kg.rel".to_string(),
            args: vec![
                Operand::Literal(Literal::Int(1)),
                Operand::Literal(Literal::Int(2)),
            ],
            named,
        }),
        pipe: write_remaining_stages(),
    };

    let written = write_text(&plan).unwrap();
    assert!(!written.contains("option viz"));
    assert!(written.contains("param i: int32\nparam b: bool\n"));
    assert!(written.contains("source kg.rel(1, 2, d1: 1, d2: 2)\n"));
    assert!(written.contains("| where a >= 'a\"\\'b' and b <= 2\n"));
    assert!(written.contains("| fillNulls x method mean\n"));
    assert!(written.contains("| fillNulls x method nextValue\n"));
    assert!(written.contains("| pivot k, avg(v) for r\n"));
    assert!(written.contains("| pivot k, count(v) for r\n"));
    assert!(written.contains("| pivot k, min(v) for r\n"));
    assert!(written.contains("| pivot k, max(v) for r\n"));
    assert!(written.contains("| pivot k, last(v) for r\n"));
    assert!(written.contains("| gapfill t by \"1h\" with null\n"));
    assert!(written.contains("| gapfill t by \"1h\" method null\n"));
    assert!(
        written.contains(
            "| window lag(x, offset 2, default 0) over (partitionBy p orderBy id) as w1\n"
        )
    );
    assert!(written.contains("| window row_number() over (partitionBy p) as w2\n"));
    assert!(written.contains("| window row_number() over (orderBy id) as w3\n"));
    assert!(written.contains("| join left site on s == s\n"));
    assert!(written.contains("| join right site on s == s\n"));
    assert!(written.contains("| asofJoin q on t == t backward\n"));
    assert!(written.contains("| asofJoin q on t == t forward\n"));
    assert!(written.contains("| select *\n| select \"*\"\n"));
    assert!(written.contains("| aggregate percentile(x, 50, 90) as p\n"));
    assert!(written.contains("| walk l out from folder(1, 2) budget rows 1 bytes 2 ms 3\n"));

    let reread = read_text(&written, &TextLimits::CRATE).unwrap();
    assert_eq!(write_text(&reread.plan).unwrap(), written);
}

#[test]
fn m1_quoted_star_field_stays_distinct_from_wildcard() {
    for input in [
        r#"source a | select "*" as x"#,
        "source a | select '*' as x",
        "source a | select `*` as x",
    ] {
        let parsed = read_text(input, &TextLimits::CRATE).unwrap();
        let want_step = Step::Project {
            spec: dql_lang::ProjectSpec::Select(vec![dql_lang::SelectItem::Field {
                field: "*".to_string(),
                alias: Some("x".to_string()),
            }]),
        };
        assert_eq!(parsed.plan.pipe[0].step, want_step, "input: {input}");
        let written = write_text(&parsed.plan).unwrap();
        assert_eq!(written, "source a\n| select \"*\" as x\n", "input: {input}");
        let reread = read_text(&written, &TextLimits::CRATE).unwrap();
        assert_eq!(reread.plan.pipe[0].step, want_step, "input: {input}");
    }

    let bare_field = read_text(r#"source a | select "*""#, &TextLimits::CRATE).unwrap();
    let want_field = Step::Project {
        spec: dql_lang::ProjectSpec::Select(vec![dql_lang::SelectItem::Field {
            field: "*".to_string(),
            alias: None,
        }]),
    };
    assert_eq!(bare_field.plan.pipe[0].step, want_field);
    let field_written = write_text(&bare_field.plan).unwrap();
    assert_eq!(field_written, "source a\n| select \"*\"\n");
    let field_reread = read_text(&field_written, &TextLimits::CRATE).unwrap();
    assert_eq!(field_reread.plan.pipe[0].step, want_field);

    let wildcard_plan = simple_plan(Step::Project {
        spec: dql_lang::ProjectSpec::Select(vec![dql_lang::SelectItem::All { alias: None }]),
    });
    assert_eq!(
        write_text(&wildcard_plan).unwrap(),
        "source a\n| select *\n"
    );
}

#[test]
fn write_sparse_call_window_agg_and_budget() {
    // Named-only source call, fieldless window args / no-over window, fieldless agg arg, partial walk budgets.
    let mut only_named = BTreeMap::new();
    only_named.insert("depth".to_string(), Operand::Literal(Literal::Int(2)));
    let sparse = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Call {
            name: "kg.rel".to_string(),
            args: Vec::new(),
            named: only_named,
        }),
        pipe: vec![
            stage(Step::Window {
                func: "lag".to_string(),
                field: None,
                offset: Some(ParamOr::Value(2)),
                default: None,
                partition_by: Vec::new(),
                order_by: Vec::new(),
                target: "w_off".to_string(),
            }),
            stage(Step::Window {
                func: "lag".to_string(),
                field: None,
                offset: None,
                default: Some(Operand::Literal(Literal::Int(0))),
                partition_by: Vec::new(),
                order_by: Vec::new(),
                target: "w_def".to_string(),
            }),
            stage(Step::Aggregate {
                keys: Vec::new(),
                aggs: vec![AggSpec {
                    func: "PERCENTILE".to_string(),
                    field: None,
                    expr: None,
                    args: vec![Operand::Literal(Literal::Int(90))],
                    target: "p90".to_string(),
                }],
            }),
            stage(Step::Walk(dql_lang::WalkStep {
                start: None,
                options: dql_lang::WalkOptions {
                    links: vec!["l".to_string()],
                    direction: None,
                    to: None,
                    depth_from: None,
                    depth: None,
                    rule: None,
                    path: false,
                    budget: Some(dql_lang::WalkBudget {
                        rows: None,
                        bytes: Some(ParamOr::Value(4)),
                        ms: None,
                    }),
                    alias: None,
                },
            })),
            stage(Step::Walk(dql_lang::WalkStep {
                start: None,
                options: dql_lang::WalkOptions {
                    links: vec!["l".to_string()],
                    direction: None,
                    to: None,
                    depth_from: None,
                    depth: None,
                    rule: None,
                    path: false,
                    budget: Some(dql_lang::WalkBudget {
                        rows: None,
                        bytes: None,
                        ms: Some(ParamOr::Value(5)),
                    }),
                    alias: None,
                },
            })),
        ],
    };
    let sparse_txt = write_text(&sparse).unwrap();
    assert_eq!(
        sparse_txt,
        "\
source kg.rel(depth: 2)
| window lag(offset 2) as w_off
| window lag(default 0) as w_def
| aggregate percentile(*, 90) as p90
| walk l budget bytes 4
| walk l budget ms 5
"
    );
}

fn write_remaining_stages() -> Vec<Stage> {
    let mut stages = write_remaining_stages_a();
    stages.extend(write_remaining_stages_b());
    stages
}

fn write_remaining_stages_a() -> Vec<Stage> {
    vec![
        stage(Step::Filter {
            filter: Condition::And(vec![
                Condition::Test {
                    field: "a".to_string(),
                    op: TestOp::Compare(
                        CompareOp::Ge,
                        Operand::Literal(Literal::Text("a\"'b".to_string())),
                    ),
                    at: None,
                },
                Condition::Test {
                    field: "b".to_string(),
                    op: TestOp::Compare(CompareOp::Le, Operand::Literal(Literal::Int(2))),
                    at: None,
                },
            ]),
        }),
        stage(Step::FillNulls {
            columns: vec!["x".to_string()],
            method: FillMethod::Mean,
            value: None,
            partition_by: Vec::new(),
            order_by: Vec::new(),
        }),
        stage(Step::FillNulls {
            columns: vec!["x".to_string()],
            method: FillMethod::NextValue,
            value: None,
            partition_by: Vec::new(),
            order_by: Vec::new(),
        }),
        stage(pivot_stage(PivotFn::Avg)),
        stage(pivot_stage(PivotFn::Count)),
        stage(pivot_stage(PivotFn::Min)),
        stage(pivot_stage(PivotFn::Max)),
        stage(pivot_stage(PivotFn::Last)),
        stage(Step::Gapfill {
            field: "t".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: None,
            method: Some(GapfillMethod::Value),
            value: None,
            group_by: Vec::new(),
            carry: Vec::new(),
        }),
        stage(Step::Gapfill {
            field: "t".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: None,
            method: Some(GapfillMethod::Null),
            value: None,
            group_by: Vec::new(),
            carry: Vec::new(),
        }),
    ]
}

fn pivot_stage(aggregate: PivotFn) -> Step {
    Step::Pivot {
        row_keys: vec!["r".to_string()],
        column_key: "k".to_string(),
        value_field: "v".to_string(),
        aggregate,
        fill_value: None,
        prefix: None,
    }
}

fn write_remaining_stages_b() -> Vec<Stage> {
    let order_id = vec![dql_lang::OrderKey {
        target: dql_lang::OrderTarget::Field("id".to_string()),
        dir: dql_lang::SortDir::Asc,
        nulls: None,
    }];
    vec![
        stage(Step::Window {
            func: "lag".to_string(),
            field: Some("x".to_string()),
            offset: Some(ParamOr::Value(2)),
            default: Some(Operand::Literal(Literal::Int(0))),
            partition_by: vec!["p".to_string()],
            order_by: order_id.clone(),
            target: "w1".to_string(),
        }),
        stage(Step::Window {
            func: "row_number".to_string(),
            field: None,
            offset: None,
            default: None,
            partition_by: vec!["p".to_string()],
            order_by: Vec::new(),
            target: "w2".to_string(),
        }),
        stage(Step::Window {
            func: "row_number".to_string(),
            field: None,
            offset: None,
            default: None,
            partition_by: Vec::new(),
            order_by: order_id,
            target: "w3".to_string(),
        }),
        stage(join_stage(JoinType::Left)),
        stage(join_stage(JoinType::Right)),
        stage(asof_stage(dql_lang::AsofDir::Backward)),
        stage(asof_stage(dql_lang::AsofDir::Forward)),
        stage(Step::Project {
            spec: dql_lang::ProjectSpec::Select(Vec::new()),
        }),
        stage(Step::Project {
            spec: dql_lang::ProjectSpec::Select(vec![dql_lang::SelectItem::Field {
                field: "*".to_string(),
                alias: None,
            }]),
        }),
        stage(Step::Aggregate {
            keys: Vec::new(),
            aggs: vec![AggSpec {
                func: "PERCENTILE".to_string(),
                field: Some("x".to_string()),
                expr: None,
                args: vec![
                    Operand::Literal(Literal::Int(50)),
                    Operand::Literal(Literal::Int(90)),
                ],
                target: "p".to_string(),
            }],
        }),
        stage(Step::Walk(dql_lang::WalkStep {
            start: Some(dql_lang::WalkStart {
                table: "folder".to_string(),
                ids: vec![
                    Operand::Literal(Literal::Int(1)),
                    Operand::Literal(Literal::Int(2)),
                ],
            }),
            options: dql_lang::WalkOptions {
                links: vec!["l".to_string()],
                direction: Some(dql_lang::WalkDir::Out),
                to: None,
                depth_from: None,
                depth: None,
                rule: None,
                path: false,
                budget: Some(dql_lang::WalkBudget {
                    rows: Some(ParamOr::Value(1)),
                    bytes: Some(ParamOr::Value(2)),
                    ms: Some(ParamOr::Value(3)),
                }),
                alias: None,
            },
        })),
    ]
}

fn join_stage(join_type: JoinType) -> Step {
    Step::Join {
        join_type,
        dataset: "site".to_string(),
        on: JoinOn {
            left: "s".to_string(),
            right: "s".to_string(),
        },
        side: empty_side(),
    }
}

fn asof_stage(direction: dql_lang::AsofDir) -> Step {
    Step::AsofJoin {
        dataset: "q".to_string(),
        left_time: "t".to_string(),
        right_time: "t".to_string(),
        left_key: None,
        right_key: None,
        direction: Some(direction),
        tolerance: None,
        side: empty_side(),
    }
}
