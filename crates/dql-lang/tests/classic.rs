//! Tests for classic DQL document lowering into pipe plans.

use std::fs;
use std::path::Path;

use dql_lang::{
    Condition, DocLimits, ErrorKind, JoinType, Literal, Operand, OrderTarget, ParamOr, PlanLimits,
    ProjectSpec, SelectItem, SortDir, Step, TestOp, UnknownKeyPolicy, WarningKind, read_json,
    read_yaml,
};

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

fn cases_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lotaki/docs/spec/cases/dql")
}

#[test]
fn all_twelve_classic_spec_cases() {
    let text = fs::read_to_string(cases_dir().join("classic.json")).unwrap();
    let root = parse_jval(&text);
    let cases = root.get("cases").unwrap().as_list().unwrap();
    assert_eq!(cases.len(), 12);

    let mut lowered = 0usize;
    let mut errors = 0usize;
    for case in cases {
        let name = case.get("name").and_then(JVal::as_str).unwrap();
        let doc_raw = case.get("document").unwrap().raw;
        if let Some(pipe_val) = case.get("pipe") {
            let actual = read_json(doc_raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                .unwrap_or_else(|e| panic!("classic case {name} failed: {e:?}"));
            let expected = read_json(pipe_val.raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                .unwrap_or_else(|e| panic!("classic pipe {name} failed: {e:?}"));
            assert_eq!(
                actual.plan.normalize(),
                expected.plan.normalize(),
                "classic case {name} mismatch"
            );
            lowered += 1;
        } else {
            let expected_err = case
                .get("expect")
                .and_then(|e| e.get("error"))
                .and_then(JVal::as_str)
                .unwrap();
            let errs = read_json(doc_raw, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
                .expect_err(&format!("classic case {name} should fail"));
            assert!(
                errs.iter().any(|e| e.kind.name() == expected_err),
                "classic case {name}: expected {expected_err}, got {errs:?}"
            );
            errors += 1;
        }
    }
    assert_eq!(lowered, 9);
    assert_eq!(errors, 3);
}

#[test]
fn classic_ten_row_lowering_order_and_where_not_split() {
    // Join (cross drops on) -> computed -> entire where referencing computed -> aggregate -> having -> sort -> skip -> limit -> (select ignored when aggregate present).
    let agg_doc = r#"{
        "mode":"classic",
        "from":"asset",
        "join":[
            {"dataset":"site","on":{"left":"site","right":"site"},"type":"cross"}
        ],
        "computed":[
            {"name":"d","expr":"price * 2"}
        ],
        "where":{
            "and":[
                {"field":"price","op":">","value":5},
                {"field":"d","op":"<","value":40}
            ]
        },
        "groupBy":["site"],
        "aggregate":[{"fn":"COUNT","as":"c"}],
        "having":{"field":"c","op":">","value":1},
        "orderBy":[{"field":"c"}],
        "offset":2,
        "limit":25000,
        "select":["ignored"]
    }"#;
    let doc = read_json(agg_doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let p = &doc.plan.pipe;
    assert_eq!(p.len(), 8);
    assert!(matches!(&p[0].step, Step::CrossJoin { dataset, .. } if dataset == "site"));
    assert!(matches!(&p[1].step, Step::Compute { target, .. } if target == "d"));
    assert!(matches!(
        &p[2].step,
        Step::Filter {
            filter: Condition::And(items)
        } if items.len() == 2
    ));
    assert!(matches!(
        &p[3].step,
        Step::Aggregate { keys, aggs } if keys == &vec!["site".to_string()] && aggs.len() == 1
    ));
    assert!(matches!(&p[4].step, Step::Filter { .. }));
    assert!(matches!(
        &p[5].step,
        Step::Sort { by } if by[0].dir == SortDir::Asc
    ));
    assert!(matches!(
        &p[6].step,
        Step::Skip {
            n: ParamOr::Value(2)
        }
    ));
    // Q42: limit > 10,000 is preserved without cap.
    assert!(matches!(
        &p[7].step,
        Step::Limit {
            n: ParamOr::Value(25_000)
        }
    ));
}

#[test]
fn classic_plain_default_limit_and_select_append() {
    // Plain where goes before computed; offset 0 omitted; default limit 100; select appends missing computed.
    let plain_doc = r#"{
        "from":"asset",
        "where":{"field":"price","op":">","value":5},
        "computed":[{"name":"d","expr":"id * 2"}],
        "offset":0,
        "select":["id"]
    }"#;
    let plain = read_json(plain_doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(plain.plan.pipe.len(), 4);
    assert!(matches!(&plain.plan.pipe[0].step, Step::Filter { .. }));
    assert!(matches!(&plain.plan.pipe[1].step, Step::Compute { target, .. } if target == "d"));
    assert!(matches!(
        &plain.plan.pipe[2].step,
        Step::Limit {
            n: ParamOr::Value(100)
        }
    ));
    match &plain.plan.pipe[3].step {
        Step::Project {
            spec: ProjectSpec::Select(items),
        } => {
            assert_eq!(
                items,
                &vec![
                    SelectItem::Field {
                        field: "id".into(),
                        alias: None
                    },
                    SelectItem::Field {
                        field: "d".into(),
                        alias: None
                    },
                ]
            );
        }
        other => panic!("expected Project, got {other:?}"),
    }

    // Star in select does not duplicate computed columns.
    let star_doc = r#"{"from":"asset","computed":[{"name":"d","expr":"id * 2"}],"select":["*"]}"#;
    let star = read_json(star_doc, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    match &star.plan.pipe[2].step {
        Step::Project {
            spec: ProjectSpec::Select(items),
        } => {
            assert_eq!(items.len(), 1);
            assert!(matches!(items[0], SelectItem::All { .. }));
        }
        other => panic!("expected Project *, got {other:?}"),
    }
}

#[test]
fn classic_join_alias_rewriting_and_unused_alias() {
    let aliased = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "where":{"field":"s.rank","op":">","value":1},
        "computed":[{"name":"tag","expr":"s.label"}],
        "orderBy":[{"field":"s.rank","dir":"desc"}],
        "select":["id","s.label"]
    }"#;
    let doc = read_json(aliased, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let p = &doc.plan.pipe;
    assert_eq!(p.len(), 7);
    match &p[0].step {
        Step::Join {
            join_type, side, ..
        } => {
            assert_eq!(*join_type, JoinType::Left);
            assert_eq!(side.alias.as_deref(), Some("s"));
        }
        other => panic!("expected Join, got {other:?}"),
    }
    assert!(matches!(
        &p[1].step,
        Step::Filter {
            filter: Condition::Test { field, .. }
        } if field == "s_rank"
    ));
    assert!(matches!(
        &p[2].step,
        Step::Compute {
            target,
            source: dql_lang::ComputeSource::Expr(e)
        } if target == "tag" && e.source == "s_label"
    ));
    assert!(matches!(
        &p[3].step,
        Step::Sort { by } if by[0].target == OrderTarget::Field("s_rank".into())
    ));
    assert!(matches!(
        &p[4].step,
        Step::Limit {
            n: ParamOr::Value(100)
        }
    ));
    assert!(matches!(
        &p[5].step,
        Step::Rename { map } if map.contains(&("s_label".into(), "label".into()))
    ));
    match &p[6].step {
        Step::Project {
            spec: ProjectSpec::Select(items),
        } => {
            assert_eq!(
                items,
                &vec![
                    SelectItem::Field {
                        field: "id".into(),
                        alias: None
                    },
                    SelectItem::Field {
                        field: "label".into(),
                        alias: None
                    },
                    SelectItem::Field {
                        field: "tag".into(),
                        alias: None
                    },
                ]
            );
        }
        other => panic!("expected Project, got {other:?}"),
    }
}

#[test]
fn classic_join_alias_aggregate_and_unused_alias() {
    // Alias rewriting across groupBy, aggregate, and having.
    let agg_alias = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"inner"}],
        "groupBy":["s.label"],
        "aggregate":[{"fn":"SUM","field":"s.rank","as":"rsum"}],
        "having":{"field":"rsum","op":">","value":1},
        "orderBy":[{"field":"s.label"}]
    }"#;
    let adoc = read_json(agg_alias, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert!(matches!(
        &adoc.plan.pipe[1].step,
        Step::Aggregate { keys, aggs }
            if keys == &vec!["s_label".to_string()] && aggs[0].field.as_deref() == Some("s_rank")
    ));
    assert!(matches!(
        &adoc.plan.pipe[3].step,
        Step::Sort { by } if by[0].target == OrderTarget::Field("s_label".into())
    ));

    // Unused alias is dropped cleanly with no Rename.
    let unused = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"inner"}],
        "select":["id","label"]
    }"#;
    let udoc = read_json(unused, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert!(matches!(
        &udoc.plan.pipe[0].step,
        Step::Join { side, .. } if side.alias.is_none()
    ));
    assert!(
        !udoc
            .plan
            .pipe
            .iter()
            .any(|st| matches!(st.step, Step::Rename { .. }))
    );
}

#[test]
fn classic_errors_null_warning_unknown_keys_and_yaml_parity() {
    let cases = [
        (
            r#"{"from":"asset","having":{"field":"c","op":">","value":1}}"#,
            ErrorKind::BadShape,
        ),
        (
            r#"{"from":"asset","groupBy":["site"]}"#,
            ErrorKind::BadShape,
        ),
        (r#"{"from":"asset","pipe":[]}"#, ErrorKind::BadShape),
        (
            r#"{"mode":"classic","from":"asset","pipe":[]}"#,
            ErrorKind::BadShape,
        ),
        (r#"{"mode":"weird","from":"asset"}"#, ErrorKind::UnknownWord),
        (r#"{"from":"asset","offset":-1}"#, ErrorKind::BadValue),
    ];
    for (input, expected) in cases {
        let errs = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
        assert!(
            errs.iter().any(|e| e.kind == expected),
            "expected {expected:?} for {input}, got {errs:?}"
        );
    }

    // Q40: == null accepted in classic where and Plan::check emits ComparedWithNull.
    let eq_null =
        r#"{"from":"asset","where":{"field":"price","op":"==","value":null},"select":["id"]}"#;
    let doc = read_json(eq_null, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert!(matches!(
        &doc.plan.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                op: TestOp::Compare(_, Operand::Literal(Literal::Null)),
                ..
            }
        }
    ));
    let checked = doc.plan.check(&PlanLimits::CRATE).unwrap();
    assert!(
        checked
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::ComparedWithNull)
    );

    // Unknown keys in classic mode.
    let unk = r#"{"from":"asset","limt":5}"#;
    let warned = read_json(unk, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(warned.warnings.len(), 1);
    assert_eq!(warned.warnings[0].kind, WarningKind::UnknownKey);
    let errs = read_json(unk, &DocLimits::CRATE, UnknownKeyPolicy::Error).unwrap_err();
    assert!(errs.iter().all(|e| e.kind == ErrorKind::Unexpected));

    // YAML classic parity.
    let yaml = "from: asset\nwhere:\n  field: price\n  op: '>'\n  value: 5\norderBy:\n  - field: id\n    dir: desc\nlimit: 10\noffset: 1\nselect:\n  - id\n";
    let json = r#"{"from":"asset","where":{"field":"price","op":">","value":5},"orderBy":[{"field":"id","dir":"desc"}],"limit":10,"offset":1,"select":["id"]}"#;
    let ydoc = read_yaml(yaml, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let jdoc = read_json(json, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(ydoc.plan.normalize(), jdoc.plan.normalize());
}

#[test]
fn classic_deep_where_does_not_overflow_one_mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let depth = 1500usize;
            let mut input = String::from(r#"{"from":"asset","where":"#);
            for _ in 0..depth {
                input.push_str(r#"{"not":"#);
            }
            input.push_str(r#"{"field":"x","op":"==","value":1}"#);
            input.extend(std::iter::repeat_n('}', depth));
            input.push('}');
            let errs = read_json(&input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap_err();
            assert!(errs.iter().any(|e| e.kind == ErrorKind::TooDeep));
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn classic_join_alias_preserves_utf8_in_expr_strings() {
    let input = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "computed":[
            {"name":"c","expr":"\"café\" ++ s.label"},
            {"name":"d","expr":"\"\\é\" ++ s.label"}
        ],
        "select":["id","c","d"]
    }"#;
    let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert!(matches!(
        &doc.plan.pipe[1].step,
        Step::Compute {
            target,
            source: dql_lang::ComputeSource::Expr(e)
        } if target == "c" && e.source == "\"café\" ++ s_label"
    ));
    assert!(matches!(
        &doc.plan.pipe[2].step,
        Step::Compute {
            target,
            source: dql_lang::ComputeSource::Expr(e)
        } if target == "d" && e.source == "\"\\é\" ++ s_label"
    ));
}

#[test]
fn classic_join_alias_select_expr_uses_post_rename_column() {
    let input = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "select":["s.label",{"expr":"upper(s.label)","as":"u"}]
    }"#;
    let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let rename_pos = doc
        .plan
        .pipe
        .iter()
        .position(|st| matches!(st.step, Step::Rename { .. }));
    let project_pos = doc
        .plan
        .pipe
        .iter()
        .position(|st| matches!(st.step, Step::Project { .. }))
        .expect("expected Project stage");
    let proj_items = match &doc.plan.pipe[project_pos].step {
        Step::Project {
            spec: ProjectSpec::Select(items),
        } => items,
        other => panic!("expected Project Select, got {other:?}"),
    };
    let expr_src = proj_items
        .iter()
        .find_map(|item| match item {
            SelectItem::Expr { expr, alias } if alias == "u" => Some(expr.source.as_str()),
            _ => None,
        })
        .expect("expected expr alias u");

    if let Some(rpos) = rename_pos
        && rpos < project_pos
    {
        let Step::Rename { map } = &doc.plan.pipe[rpos].step else {
            unreachable!();
        };
        if let Some((_, new_name)) = map.iter().find(|(old, _)| old == "s_label") {
            assert_eq!(
                expr_src,
                format!("upper({new_name})"),
                "Project expr must reference post-rename column after Rename {map:?}"
            );
            return;
        }
    }
    assert_eq!(expr_src, "upper(s_label)");
}

#[test]
fn classic_join_alias_duplicate_select_aliases_preserved() {
    let input = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "select":[{"field":"s.label","as":"x"},{"field":"s.label","as":"y"}]
    }"#;
    let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    let project_pos = doc
        .plan
        .pipe
        .iter()
        .position(|st| matches!(st.step, Step::Project { .. }))
        .expect("expected Project stage");
    let proj_items = match &doc.plan.pipe[project_pos].step {
        Step::Project {
            spec: ProjectSpec::Select(items),
        } => items,
        other => panic!("expected Project Select, got {other:?}"),
    };
    assert_eq!(proj_items.len(), 2);

    let mut s_label_renamed_to: Option<&str> = None;
    let mut rename_targets: Vec<&str> = Vec::new();
    for st in &doc.plan.pipe[..project_pos] {
        if let Step::Rename { map } = &st.step {
            for (old, new_name) in map {
                rename_targets.push(new_name.as_str());
                if old == "s_label" {
                    s_label_renamed_to = Some(new_name.as_str());
                }
            }
        }
    }

    let mut out_names = Vec::new();
    for item in proj_items {
        let SelectItem::Field { field, alias } = item else {
            panic!("expected SelectItem::Field, got {item:?}");
        };
        let valid_src = if let Some(target) = s_label_renamed_to {
            field == target || rename_targets.contains(&field.as_str())
        } else {
            field == "s_label"
        };
        assert!(
            valid_src,
            "Project references nonexistent column {field:?} after renames (s_label -> {s_label_renamed_to:?}) in {:?}",
            doc.plan.pipe
        );
        out_names.push(alias.as_deref().unwrap_or(field.as_str()));
    }
    assert_eq!(out_names, vec!["x", "y"]);
}

#[test]
fn classic_join_alias_does_not_rewrite_non_ascii_prefixed_ident() {
    let input = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "computed":[{"name":"c","expr":"rés.label"}],
        "select":["id","c"]
    }"#;
    let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert!(matches!(
        &doc.plan.pipe[1].step,
        Step::Compute {
            target,
            source: dql_lang::ComputeSource::Expr(e)
        } if target == "c" && e.source == "rés.label"
    ));
}

#[test]
fn classic_join_alias_does_not_overwrite_base_column_on_select() {
    let input = r#"{
        "from":"asset",
        "join":[{"dataset":"site","alias":"s","on":{"left":"site","right":"site"},"type":"left"}],
        "select":["s.label","label"]
    }"#;
    let doc = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    for st in &doc.plan.pipe {
        if let Step::Rename { map } = &st.step {
            assert!(
                !map.contains(&("s_label".into(), "label".into())),
                "Rename must not overwrite base column label: {map:?}"
            );
        }
    }
    let proj = doc
        .plan
        .pipe
        .iter()
        .find_map(|st| match &st.step {
            Step::Project {
                spec: ProjectSpec::Select(items),
            } => Some(items),
            _ => None,
        })
        .expect("expected Project stage");
    assert_eq!(proj.len(), 2);
    let src0 = match &proj[0] {
        SelectItem::Field { field, .. } => field.as_str(),
        other => panic!("expected Field, got {other:?}"),
    };
    let src1 = match &proj[1] {
        SelectItem::Field { field, .. } => field.as_str(),
        other => panic!("expected Field, got {other:?}"),
    };
    assert_ne!(
        src0, src1,
        "s.label and base label must project from distinct source columns: {proj:?}"
    );
}

#[test]
fn classic_null_aggregate_having_and_group_by_treated_as_absent() {
    let agg_null = r#"{"from":"asset","aggregate":null,"select":["id"]}"#;
    let doc = read_json(agg_null, &DocLimits::CRATE, UnknownKeyPolicy::Warn).unwrap();
    assert_eq!(doc.plan.pipe.len(), 2);
    assert!(matches!(
        &doc.plan.pipe[0].step,
        Step::Limit {
            n: ParamOr::Value(100)
        }
    ));
    assert!(matches!(
        &doc.plan.pipe[1].step,
        Step::Project {
            spec: ProjectSpec::Select(items)
        } if items == &vec![SelectItem::Field {
            field: "id".into(),
            alias: None
        }]
    ));

    for input in [
        r#"{"from":"asset","having":null}"#,
        r#"{"from":"asset","groupBy":null}"#,
    ] {
        let d = read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Warn)
            .unwrap_or_else(|e| panic!("expected Ok for {input}, got {e:?}"));
        assert_eq!(d.plan.pipe.len(), 1);
        assert!(matches!(
            &d.plan.pipe[0].step,
            Step::Limit {
                n: ParamOr::Value(100)
            }
        ));
    }
}

#[test]
fn classic_rejects_write_delete_and_negative_limit_and_no_dup_renamed_computed() {
    let write_errs = read_json(
        r#"{"mode":"classic","write":"delete","from":"asset","all":true}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap_err();
    assert!(
        write_errs.iter().any(|e| e.kind == ErrorKind::BadShape),
        "expected BadShape for classic with write=delete, got {write_errs:?}"
    );

    let lim_errs = read_json(
        r#"{"from":"asset","limit":-1}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap_err();
    assert!(
        lim_errs.iter().any(|e| e.kind == ErrorKind::BadValue),
        "expected BadValue for classic limit=-1, got {lim_errs:?}"
    );

    let renamed = read_json(
        r#"{"from":"asset","computed":[{"name":"c","expr":"id * 2"}],"select":[{"field":"c","as":"c2"}]}"#,
        &DocLimits::CRATE,
        UnknownKeyPolicy::Warn,
    )
    .unwrap();
    let proj = renamed
        .plan
        .pipe
        .iter()
        .find_map(|st| match &st.step {
            Step::Project {
                spec: ProjectSpec::Select(items),
            } => Some(items),
            _ => None,
        })
        .expect("expected Project stage");
    assert_eq!(
        proj,
        &vec![SelectItem::Field {
            field: "c".into(),
            alias: Some("c2".into())
        }]
    );
}
