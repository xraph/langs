//! Round-trip tests across `round_trip.json`, classic JSON, YAML 1.2, and all 49 DQL steps.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use dql_lang::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, CastErrorMode, CastSpec, CastType, CompareOp,
    ComputeSource, Condition, DedupeKeep, DocLimits, Expand, Expr, FillMethod, FlagOrList,
    GapfillMethod, Head, InList, JoinOn, JoinSide, JoinType, Literal, LookupMode, NearTarget,
    NullsOrder, Operand, OrderKey, OrderTarget, ParamDecl, ParamOr, ParamType, PivotFn, Plan,
    PlanOptions, Point, ProjectSpec, RowsInput, SampleMethod, SampleSize, SelectItem, SetValue,
    SheetErrorMode, SheetFormula, SortDir, Source, Stage, Step, StepKind, TestOp, TextLimits,
    TextOp, TransformItem, UnknownKeyPolicy, Viz, WalkBudget, WalkDir, WalkOptions, WalkSource,
    WalkStart, WalkStep, WriteHead, catalogue, read_json, read_text, read_yaml, write_text,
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

fn assert_plan_round_trips(label: &str, plan: &Plan) {
    let text1 = write_text(plan).unwrap_or_else(|e| panic!("{label}: write_text failed: {e:?}"));
    let parsed1 = read_text(&text1, &TextLimits::CRATE)
        .unwrap_or_else(|e| panic!("{label}: read_text failed on:\n{text1}\nerr: {e:?}"));
    assert!(
        parsed1.warnings.is_empty(),
        "{label}: unexpected warnings on:\n{text1}\nwarnings: {:?}",
        parsed1.warnings
    );
    assert_eq!(
        parsed1.plan.normalize(),
        plan.normalize(),
        "{label}: normalized plan mismatch after text round-trip:\n{text1}"
    );
    let text2 = write_text(&parsed1.plan)
        .unwrap_or_else(|e| panic!("{label}: second write_text failed: {e:?}"));
    assert_eq!(text2, text1, "{label}: write_text is not idempotent");
}

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: None,
    }
}

fn expr(source: &str) -> Expr {
    Expr {
        source: source.to_string(),
        at: None,
    }
}

fn step_kind_of(step: &Step) -> StepKind {
    match step {
        Step::Filter { .. } => StepKind::Filter,
        Step::Project { .. } => StepKind::Project,
        Step::Rename { .. } => StepKind::Rename,
        Step::Drop { .. } => StepKind::Drop,
        Step::Compute { .. } => StepKind::Compute,
        Step::Sheet { .. } => StepKind::Sheet,
        Step::Transform { .. } => StepKind::Transform,
        Step::Cast { .. } => StepKind::Cast,
        Step::DropNulls { .. } => StepKind::DropNulls,
        Step::FillNulls { .. } => StepKind::FillNulls,
        Step::Flatten { .. } => StepKind::Flatten,
        Step::UnnestObject { .. } => StepKind::UnnestObject,
        Step::Nest { .. } => StepKind::Nest,
        Step::Pivot { .. } => StepKind::Pivot,
        Step::Unpivot { .. } => StepKind::Unpivot,
        Step::Distinct { .. } => StepKind::Distinct,
        Step::Dedupe { .. } => StepKind::Dedupe,
        Step::Sample { .. } => StepKind::Sample,
        Step::Assert { .. } => StepKind::Assert,
        Step::TimeBucket { .. } => StepKind::TimeBucket,
        Step::Gapfill { .. } => StepKind::Gapfill,
        Step::Sort { .. } => StepKind::Sort,
        Step::Limit { .. } => StepKind::Limit,
        Step::Skip { .. } => StepKind::Skip,
        Step::TopPerGroup { .. } => StepKind::TopPerGroup,
        Step::GroupBy { .. } => StepKind::GroupBy,
        Step::Aggregate { .. } => StepKind::Aggregate,
        Step::Histogram { .. } => StepKind::Histogram,
        Step::Window { .. } => StepKind::Window,
        Step::Lookup { .. } => StepKind::Lookup,
        Step::Join { .. } => StepKind::Join,
        Step::AsofJoin { .. } => StepKind::AsofJoin,
        Step::CrossJoin { .. } => StepKind::CrossJoin,
        Step::Intersect { .. } => StepKind::Intersect,
        Step::Except { .. } => StepKind::Except,
        Step::Merge { .. } => StepKind::Merge,
        Step::Branch { .. } => StepKind::Branch,
        Step::Tap { .. } => StepKind::Tap,
        Step::CallFunction { .. } => StepKind::CallFunction,
        Step::CallApp { .. } => StepKind::CallApp,
        Step::Algo { .. } => StepKind::Algo,
        Step::AsOf { .. } => StepKind::AsOf,
        Step::Match { .. } => StepKind::Match,
        Step::Near { .. } => StepKind::Near,
        Step::Walk(_) => StepKind::Walk,
        Step::With { .. } => StepKind::With,
        Step::Set { .. } => StepKind::Set,
        Step::Rows { .. } => StepKind::Rows,
        Step::Returning { .. } => StepKind::Returning,
    }
}

#[test]
fn round_trip_json_all_243_cases() {
    let raw = load_cases("round_trip.json");
    let root = parse_jval(&raw);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    assert_eq!(cases.len(), 243);

    for case in cases {
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc = case.get("document").unwrap();
        let standard = case.get("standard").and_then(JVal::as_str).unwrap();
        let doc_plan = read_json(doc.raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap()
            .plan;
        let std_plan = read_text(standard, &TextLimits::CRATE)
            .unwrap_or_else(|e| panic!("round_trip.json :: {name} standard failed: {e:?}"))
            .plan;
        assert_eq!(
            std_plan.normalize(),
            doc_plan.normalize(),
            "round_trip.json :: {name} standard != document"
        );
        assert_plan_round_trips(&format!("round_trip.json::{name}"), &doc_plan);
    }
}

#[test]
fn classic_json_to_text_round_trip() {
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
        let plan = read_json(doc.raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap()
            .plan;
        assert_plan_round_trips(&format!("classic.json::{name}"), &plan);
        checked += 1;
    }

    assert_eq!(checked, 9);
}

const YAML_DOCS: [(&str, &str); 4] = [
    (
        "pipe_with_headers",
        r#"
mode: pipe
projectId: p-1
omit_pipe_stats: true
expand: [site]
withFormulas: true
withFunctions: [fn1]
viz:
  type: bar
  config:
    flag: no
    other: on
  autoViz: true
params:
  - name: site
    type: string
    required: true
    default: "$raw"
    description:
      $text: "$hint"
parameters:
  site: x
  tags: [no, on]
from: asset
pipe:
  - op: filter
    where:
      and:
        - field: site
          op: "=="
          value: "$site"
        - field: tag
          op: "=="
          value:
            $text: "$x"
  - op: callFunction
    name: demo::echo
    args:
      c: "$price"
      p:
        $param: n
      t:
        $text: "$x"
  - op: near
    field: vec
    to: "$v"
    within: 2.5
"#,
    ),
    (
        "classic_yaml",
        r#"
from: asset
where:
  field: price
  op: ">"
  value: 5
orderBy:
  - field: id
    dir: desc
limit: 3
select: [id, price]
"#,
    ),
    (
        "write_yaml",
        r#"
mode: pipe
write: update
from: asset
all: true
pipe:
  - op: set
    set:
      meta:
        $json:
          a: 1
          b: "on"
      price:
        expr: "price + 1"
  - op: returning
    columns: ["*"]
"#,
    ),
    (
        "nested_pipes_yaml",
        r#"
mode: pipe
from: asset
pipe:
  - op: branch
    when: "id > 1"
    then:
      - op: merge
        sources:
          - pipe:
              - op: tap
          - pipe:
              - op: tap
    else:
      - op: except
        left:
          pipe:
            - op: limit
              n: 2
        right:
          pipe: []
"#,
    ),
];

#[test]
fn yaml_to_text_round_trip() {
    for (label, doc) in YAML_DOCS {
        let parsed = read_yaml(doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap_or_else(|e| panic!("{label}: read_yaml failed: {e:?}"));
        assert_plan_round_trips(label, &parsed.plan);
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "single exhaustive fixture constructing all 49 Step variants together"
)]
fn synthetic_exhaustive_all_49_steps_and_variants() {
    let mut obj = BTreeMap::new();
    obj.insert("z".to_string(), Literal::Text("$x".to_string()));
    obj.insert("a".to_string(), Literal::Float(1e-300_f64));
    obj.insert("b".to_string(), Literal::Float(1e300_f64));
    obj.insert("c".to_string(), Literal::Text("\x00\n\r\t\"\\".to_string()));

    let mut wrapper_shaped = BTreeMap::new();
    wrapper_shaped.insert("$text".to_string(), Literal::Text("literal".to_string()));
    let mut param_shaped = BTreeMap::new();
    param_shaped.insert("$param".to_string(), Literal::Text("n".to_string()));
    let mut json_shaped = BTreeMap::new();
    json_shaped.insert("$json".to_string(), Literal::Int(7));

    let side = JoinSide {
        alias: Some("select".to_string()),
        select: vec!["$x".to_string(), "id".to_string()],
        filter: Some(Condition::Test {
            field: "not".to_string(),
            op: TestOp::Text(
                TextOp::IContains,
                Operand::Literal(Literal::Text("q".to_string())),
            ),
            at: None,
        }),
        limit: Some(ParamOr::Value(5)),
    };

    let order = vec![
        OrderKey {
            target: OrderTarget::Field("a:".to_string()),
            dir: SortDir::Asc,
            nulls: Some(NullsOrder::First),
        },
        OrderKey {
            target: OrderTarget::Expr(expr("a `b` ``c``")),
            dir: SortDir::Desc,
            nulls: Some(NullsOrder::Last),
        },
    ];

    let all_steps = vec![
        Step::Filter {
            filter: Condition::Or(vec![
                Condition::Test {
                    field: "where".to_string(),
                    op: TestOp::Compare(
                        CompareOp::Ne,
                        Operand::Literal(Literal::Text("$x".to_string())),
                    ),
                    at: None,
                },
                Condition::Test {
                    field: "k".to_string(),
                    op: TestOp::In {
                        negated: true,
                        list: InList::Items(vec![
                            Operand::Param("p".to_string()),
                            Operand::Literal(Literal::Object(wrapper_shaped.clone())),
                            Operand::Literal(Literal::Float(-0.0_f64)),
                        ]),
                    },
                    at: None,
                },
                Condition::Test {
                    field: "m".to_string(),
                    op: TestOp::In {
                        negated: false,
                        list: InList::Param("ids".to_string()),
                    },
                    at: None,
                },
                Condition::Test {
                    field: "p".to_string(),
                    op: TestOp::Between(
                        Operand::Literal(Literal::Int(1)),
                        Operand::Literal(Literal::Int(10)),
                    ),
                    at: None,
                },
                Condition::Test {
                    field: "n".to_string(),
                    op: TestOp::IsNull { negated: false },
                    at: None,
                },
                Condition::Not(Box::new(Condition::Expr(expr("x ```y```")))),
            ]),
        },
        Step::Project {
            spec: ProjectSpec::Select(vec![
                SelectItem::All { alias: None },
                SelectItem::Field {
                    field: "from".to_string(),
                    alias: Some("$x".to_string()),
                },
                SelectItem::Expr {
                    expr: expr("a + b"),
                    alias: "sum_ab".to_string(),
                },
            ]),
        },
        Step::Rename {
            map: vec![
                ("z".to_string(), "b".to_string()),
                ("a".to_string(), "c".to_string()),
            ],
        },
        Step::Drop {
            columns: vec!["end".to_string(), "ünï".to_string()],
        },
        Step::Compute {
            target: "comp".to_string(),
            source: ComputeSource::Formula(expr("=A1+1")),
        },
        Step::Sheet {
            formulas: vec![
                SheetFormula {
                    target: "s1".to_string(),
                    reduce: false,
                    expr: expr("a + 1"),
                },
                SheetFormula {
                    target: "s2".to_string(),
                    reduce: true,
                    expr: expr("sum(s1)"),
                },
            ],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: Some(ParamOr::Value(1024)),
        },
        Step::Transform {
            items: vec![
                TransformItem::Expr {
                    target: "t1".to_string(),
                    expr: expr("1"),
                },
                TransformItem::Copy {
                    target: "t2".to_string(),
                    from: "t1".to_string(),
                },
            ],
            drop: vec!["old".to_string()],
            replace: true,
        },
        Step::Cast {
            casts: vec![
                CastSpec {
                    field: "a".to_string(),
                    to: CastType::Int,
                    on_error: Some(CastErrorMode::Skip),
                },
                CastSpec {
                    field: "b".to_string(),
                    to: CastType::Timestamp,
                    on_error: Some(CastErrorMode::Fail),
                },
                CastSpec {
                    field: "c".to_string(),
                    to: CastType::Bool,
                    on_error: None,
                },
                CastSpec {
                    field: "d".to_string(),
                    to: CastType::Float,
                    on_error: Some(CastErrorMode::Null),
                },
                CastSpec {
                    field: "e".to_string(),
                    to: CastType::String,
                    on_error: None,
                },
            ],
        },
        Step::DropNulls {
            columns: vec!["a".to_string()],
            any: false,
        },
        Step::FillNulls {
            columns: vec!["a".to_string()],
            method: FillMethod::LastValue,
            value: Some(Operand::Literal(Literal::Int(0))),
            partition_by: vec!["site".to_string()],
            order_by: order.clone(),
        },
        Step::Flatten {
            field: "tags".to_string(),
            alias: Some("tag".to_string()),
            index_as: Some("idx".to_string()),
            preserve_empty: true,
        },
        Step::UnnestObject {
            field: "meta".to_string(),
            prefix: Some("m_".to_string()),
            drop: true,
        },
        Step::Nest {
            by: vec!["site".to_string()],
            into: "items".to_string(),
            include: vec!["id".to_string()],
        },
        Step::Pivot {
            row_keys: vec!["r".to_string()],
            column_key: "k".to_string(),
            value_field: "v".to_string(),
            aggregate: PivotFn::Sum,
            fill_value: Some(Operand::Literal(Literal::Float(0.5))),
            prefix: Some("p_".to_string()),
        },
        Step::Unpivot {
            id_cols: vec!["id".to_string()],
            value_cols: vec!["a".to_string(), "b".to_string()],
            name_as: "k".to_string(),
            value_as: "v".to_string(),
        },
        Step::Distinct {
            by: vec!["site".to_string()],
        },
        Step::Dedupe {
            by: vec!["id".to_string()],
            keep: DedupeKeep::Last,
            order_by: order.clone(),
        },
        Step::Sample {
            size: SampleSize::Ratio(ParamOr::Value(0.25)),
            seed: Some(ParamOr::Value(42)),
            method: Some(SampleMethod::Systematic),
        },
        Step::Assert {
            expr: expr("count > 0"),
            scope: AssertScope::Overall,
            message: Some(ParamOr::Value("$msg".to_string())),
        },
        Step::TimeBucket {
            field: "at".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            target: "bucket".to_string(),
            tz: Some(ParamOr::Value("UTC".to_string())),
            origin: Some(ParamOr::Value("2026-01-01T00:00:00Z".to_string())),
        },
        Step::Gapfill {
            field: "at".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: Some(ParamOr::Value("2026-01-01T00:00:00Z".to_string())),
            end: Some(ParamOr::Value("2026-01-02T00:00:00Z".to_string())),
            to: None,
            method: Some(GapfillMethod::LastValue),
            value: None,
            group_by: vec!["site".to_string()],
            carry: vec!["$x".to_string()],
        },
        Step::Sort { by: order.clone() },
        Step::Limit {
            n: ParamOr::Param("lim".to_string()),
        },
        Step::Skip {
            n: ParamOr::Value(2),
        },
        Step::TopPerGroup {
            n: ParamOr::Value(3),
            by: order.clone(),
            partition_by: vec!["site".to_string()],
        },
        Step::GroupBy {
            keys: vec!["site".to_string()],
        },
        Step::Aggregate {
            keys: vec!["site".to_string()],
            aggs: vec![
                AggSpec {
                    func: "COUNT".to_string(),
                    field: Some("*".to_string()),
                    expr: None,
                    args: Vec::new(),
                    target: "c".to_string(),
                },
                AggSpec {
                    func: "PERCENTILE".to_string(),
                    field: Some("price".to_string()),
                    expr: None,
                    args: vec![Operand::Literal(Literal::Int(90))],
                    target: "p90".to_string(),
                },
                AggSpec {
                    func: "EXPR".to_string(),
                    field: None,
                    expr: Some(expr("sum(price)")),
                    args: Vec::new(),
                    target: "sp".to_string(),
                },
            ],
        },
        Step::Histogram {
            field: "price".to_string(),
            bins: ParamOr::Value(5),
            min: Some(ParamOr::Value(0.0)),
            max: Some(ParamOr::Value(100.0)),
            as_count: Some("cnt".to_string()),
            as_start: Some("lo".to_string()),
            as_end: Some("hi".to_string()),
        },
        Step::Window {
            func: "lag".to_string(),
            field: Some("price".to_string()),
            offset: Some(ParamOr::Value(2)),
            default: Some(Operand::Literal(Literal::Int(0))),
            partition_by: vec!["site".to_string()],
            order_by: order.clone(),
            target: "prev".to_string(),
        },
        Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "id".to_string(),
            },
            mode: LookupMode::Inner,
            side: side.clone(),
            cache_ttl_ms: Some(ParamOr::Value(500)),
        },
        Step::Join {
            join_type: JoinType::Full,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "id".to_string(),
            },
            side: side.clone(),
        },
        Step::AsofJoin {
            dataset: "q".to_string(),
            left_time: "at".to_string(),
            right_time: "at".to_string(),
            left_key: Some("site".to_string()),
            right_key: Some("site".to_string()),
            direction: Some(AsofDir::Nearest),
            tolerance: Some(ParamOr::Value("5m".to_string())),
            side: side.clone(),
        },
        Step::CrossJoin {
            dataset: "other".to_string(),
            side,
        },
        Step::Intersect {
            sources: vec![vec![stage(Step::Tap { label: None })], Vec::new()],
            by: vec!["id".to_string()],
        },
        Step::Except {
            left: vec![stage(Step::Limit {
                n: ParamOr::Value(1),
            })],
            right: Vec::new(),
            by: vec!["id".to_string()],
        },
        Step::Merge {
            sources: vec![
                vec![stage(Step::Tap {
                    label: Some("l1".to_string()),
                })],
                Vec::new(),
            ],
        },
        Step::Branch {
            when: expr("id > 1"),
            then_pipe: vec![stage(Step::Limit {
                n: ParamOr::Value(2),
            })],
            else_pipe: vec![stage(Step::Skip {
                n: ParamOr::Value(1),
            })],
        },
        Step::Tap {
            label: Some("lbl".to_string()),
        },
        Step::CallFunction {
            name: "demo::echo".to_string(),
            args: vec![
                ("c".to_string(), CallArg::Column("id".to_string())),
                ("p".to_string(), CallArg::Param("n".to_string())),
                (
                    "t".to_string(),
                    CallArg::Literal(Literal::Text("$x".to_string())),
                ),
                (
                    "w1".to_string(),
                    CallArg::Literal(Literal::Object(wrapper_shaped)),
                ),
                (
                    "w2".to_string(),
                    CallArg::Literal(Literal::Object(param_shaped)),
                ),
                (
                    "w3".to_string(),
                    CallArg::Literal(Literal::Object(json_shaped)),
                ),
            ],
            alias: Some("res".to_string()),
            mode: CallMode::Batch,
            pure: true,
            literal_args: false,
        },
        Step::CallApp {
            app_id: "a\"b".to_string(),
            method: Some("run".to_string()),
            payload: Some(obj.clone()),
            capability: Some("cap".to_string()),
            batch: false,
            dataset: Some("ds".to_string()),
        },
        Step::Algo {
            name: "first".to_string(),
            params: Some(obj.clone()),
        },
        Step::AsOf {
            at: ParamOr::Value("2026-01-01T00:00:00Z".to_string()),
        },
        Step::Match {
            columns: vec!["name".to_string()],
            query: ParamOr::Value("$q".to_string()),
            alias: Some("score".to_string()),
        },
        Step::Near {
            field: "loc".to_string(),
            target: NearTarget::Point(Point {
                lat: ParamOr::Value(59.33),
                lon: ParamOr::Param("lon".to_string()),
            }),
            within: Some(ParamOr::Value(100.0)),
            alias: Some("dist".to_string()),
        },
        Step::Walk(WalkStep {
            start: Some(WalkStart {
                table: "folder".to_string(),
                ids: vec![Operand::Literal(Literal::Text("f-1".to_string()))],
            }),
            options: WalkOptions {
                links: vec!["part_of".to_string()],
                direction: Some(WalkDir::Both),
                to: Some("asset".to_string()),
                depth_from: Some(ParamOr::Value(1)),
                depth: Some(ParamOr::Value(3)),
                rule: Some("cheapest".to_string()),
                path: true,
                budget: Some(WalkBudget {
                    rows: Some(ParamOr::Value(10)),
                    bytes: Some(ParamOr::Value(2048)),
                    ms: Some(ParamOr::Value(50)),
                }),
                alias: Some("w".to_string()),
            },
        }),
        Step::With {
            link: "assets".to_string(),
            alias: Some("top".to_string()),
            select: vec!["id".to_string()],
            filter: Some(Condition::Test {
                field: "price".to_string(),
                op: TestOp::Compare(CompareOp::Gt, Operand::Literal(Literal::Int(5))),
                at: None,
            }),
            order_by: order,
            limit: Some(ParamOr::Value(1)),
        },
        Step::Set {
            assignments: vec![
                (
                    "second".to_string(),
                    SetValue::Operand(Operand::Literal(Literal::Text("$x".to_string()))),
                ),
                ("first".to_string(), SetValue::Expr(expr("`a`"))),
                (
                    "meta".to_string(),
                    SetValue::Json(Literal::Object(obj.clone())),
                ),
            ],
        },
        Step::Rows {
            input: RowsInput::List(vec![obj.clone()]),
        },
        Step::Returning {
            columns: vec!["*".to_string()],
        },
    ];

    let kinds: HashSet<_> = all_steps.iter().map(step_kind_of).collect();
    let expected_kinds: HashSet<_> = catalogue().iter().map(|i| i.kind).collect();
    assert_eq!(kinds, expected_kinds, "must cover all 49 Step variants");
    assert_eq!(all_steps.len(), 49);

    let full_plan = Plan {
        params: vec![
            ParamDecl {
                name: "p1".to_string(),
                ty: ParamType::String,
                required: true,
                default: Some(Literal::Text("def".to_string())),
                description: Some(ParamOr::Value("desc".to_string())),
                at: None,
            },
            ParamDecl {
                name: "p2".to_string(),
                ty: ParamType::Datetime,
                required: false,
                default: None,
                description: Some(ParamOr::Param("d".to_string())),
                at: None,
            },
        ],
        given: obj,
        options: PlanOptions {
            project_id: Some("proj".to_string()),
            viz: Some(Viz {
                kind: Some("line".to_string()),
                config: BTreeMap::new(),
                auto_viz: Some(true),
            }),
            expand: Some(Expand::Columns(vec!["site".to_string()])),
            with_formulas: Some(FlagOrList::Names(vec!["f".to_string()])),
            with_functions: Some(FlagOrList::All),
            omit_pipe_stats: true,
        },
        head: Head::Source(Source::Walk(WalkSource {
            table: "asset".to_string(),
            start: vec![
                Operand::Literal(Literal::Text("a-1".to_string())),
                Operand::Param("s".to_string()),
            ],
            options: WalkOptions {
                links: vec!["part_of".to_string()],
                direction: Some(WalkDir::In),
                to: None,
                depth_from: None,
                depth: Some(ParamOr::Value(2)),
                rule: None,
                path: false,
                budget: None,
                alias: None,
            },
        })),
        pipe: all_steps.into_iter().map(stage).collect(),
    };

    assert_plan_round_trips("exhaustive_49_steps", &full_plan);

    // Confirm Set preserves Vec order while Rename normalizes sorted order.
    let set_text = write_text(&Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Write(WriteHead::Update {
            table: "asset".to_string(),
            all: true,
        }),
        pipe: vec![stage(Step::Set {
            assignments: vec![
                (
                    "z".to_string(),
                    SetValue::Operand(Operand::Literal(Literal::Int(1))),
                ),
                (
                    "a".to_string(),
                    SetValue::Operand(Operand::Literal(Literal::Int(2))),
                ),
            ],
        })],
    })
    .unwrap();
    assert_eq!(set_text, "update asset all\n| set z = 1, a = 2\n");

    let rename_text = write_text(&Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe: vec![stage(Step::Rename {
            map: vec![
                ("z".to_string(), "b".to_string()),
                ("a".to_string(), "c".to_string()),
            ],
        })],
    })
    .unwrap();
    assert_eq!(rename_text, "source asset\n| rename a -> c, z -> b\n");

    // Additional heads and variants: Source::Call, Insert, Upsert, Delete, NearTarget::Param/Text/Vector, RowsInput::Param, Branch without else.
    let mut named = BTreeMap::new();
    named.insert("depth".to_string(), Operand::Literal(Literal::Int(2)));
    let extra_plans = [
        Plan {
            params: Vec::new(),
            given: BTreeMap::new(),
            options: PlanOptions::default(),
            head: Head::Source(Source::Call {
                name: "kg.rel".to_string(),
                args: vec![Operand::Param("id".to_string())],
                named,
            }),
            pipe: vec![
                stage(Step::Branch {
                    when: expr("true"),
                    then_pipe: Vec::new(),
                    else_pipe: Vec::new(),
                }),
                stage(Step::Near {
                    field: "v".to_string(),
                    target: NearTarget::Param("vec".to_string()),
                    within: None,
                    alias: None,
                }),
                stage(Step::Near {
                    field: "v".to_string(),
                    target: NearTarget::Text("$x".to_string()),
                    within: None,
                    alias: None,
                }),
                stage(Step::Near {
                    field: "v".to_string(),
                    target: NearTarget::Vector(vec![
                        ParamOr::Value(0.25),
                        ParamOr::Param("d".to_string()),
                    ]),
                    within: None,
                    alias: None,
                }),
                stage(Step::CallFunction {
                    name: "demo::lit".to_string(),
                    args: vec![(
                        "x".to_string(),
                        CallArg::Literal(Literal::Text("$id".to_string())),
                    )],
                    alias: None,
                    mode: CallMode::PerRow,
                    pure: false,
                    literal_args: true,
                }),
                stage(Step::Rows {
                    input: RowsInput::Param("rows".to_string()),
                }),
            ],
        },
        Plan {
            params: Vec::new(),
            given: BTreeMap::new(),
            options: PlanOptions::default(),
            head: Head::Write(WriteHead::Insert {
                table: "asset".to_string(),
            }),
            pipe: Vec::new(),
        },
        Plan {
            params: Vec::new(),
            given: BTreeMap::new(),
            options: PlanOptions::default(),
            head: Head::Write(WriteHead::Upsert {
                table: "asset".to_string(),
                on: vec!["code".to_string()],
            }),
            pipe: Vec::new(),
        },
        Plan {
            params: Vec::new(),
            given: BTreeMap::new(),
            options: PlanOptions::default(),
            head: Head::Write(WriteHead::Delete {
                table: "asset".to_string(),
                all: false,
            }),
            pipe: Vec::new(),
        },
    ];
    for (idx, p) in extra_plans.iter().enumerate() {
        assert_plan_round_trips(&format!("extra_plan_{idx}"), p);
    }
}
