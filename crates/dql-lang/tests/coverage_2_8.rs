//! Integration tests covering reachable branches in piece 2.8 codecs, reader, writer, and classic lowering.

use std::collections::BTreeMap;

use dql_lang::{
    AggSpec, AssertScope, CallArg, CallMode, CompareOp, ComputeSource, Condition, DedupeKeep,
    DocLimits, DqlError, ErrorKind, Expand, FillMethod, FlagOrList, GapfillMethod, Head, JoinOn,
    JoinSide, JoinType, Literal, LookupMode, NearTarget, NullsOrder, Operand, OrderKey,
    OrderTarget, ParamDecl, ParamOr, ParamType, PivotFn, Plan, PlanOptions, ProjectSpec,
    SampleMethod, SampleSize, SelectItem, SortDir, Source, Stage, Step, TestOp, TextOp,
    UnknownKeyPolicy, WalkBudget, WalkDir, WalkOptions, WalkStart, WalkStep, read_json, read_yaml,
    write_json, write_yaml,
};

fn read_j(input: &str) -> Result<dql_lang::ReadDocument, Vec<DqlError>> {
    read_json(input, &DocLimits::CRATE, UnknownKeyPolicy::Error)
}

fn read_y(input: &str) -> Result<dql_lang::ReadDocument, Vec<DqlError>> {
    read_yaml(input, &DocLimits::CRATE, UnknownKeyPolicy::Error)
}

fn assert_first_err(res: Result<dql_lang::ReadDocument, Vec<DqlError>>, expected: ErrorKind) {
    let errs = res.expect_err("expected error");
    assert!(!errs.is_empty(), "expected at least one error");
    assert_eq!(errs[0].kind, expected, "unexpected error: {:?}", errs[0]);
}

fn assert_has_err(res: Result<dql_lang::ReadDocument, Vec<DqlError>>, expected: ErrorKind) {
    let errs = res.expect_err("expected error");
    assert!(
        errs.iter().any(|e| e.kind == expected),
        "expected {expected:?} in {errs:?}"
    );
}

fn base_plan(pipe: Vec<Stage>) -> Plan {
    Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("orders".to_string())),
        pipe,
    }
}

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: None,
    }
}

fn assert_no_secret(res: &Result<dql_lang::ReadDocument, Vec<DqlError>>, secret: &str) {
    let errs = res.as_ref().expect_err("expected error");
    for err in errs {
        assert!(
            !err.message.contains(secret),
            "error leaked secret value: {}",
            err.message
        );
    }
}

#[test]
fn classic_alias_rewriting_and_errors() {
    // Classic join types: right, full, and invalid join shapes/types.
    let doc = read_j(
        r#"{
            "from": "orders",
            "join": [
                {"dataset": "users", "alias": "u", "type": "right", "on": {"left": "user_id", "right": "id"}},
                {"dataset": "orgs", "alias": "o", "type": "full", "on": {"left": "org_id", "right": "id"}}
            ],
            "where": {
                "and": [
                    {"not": {"expr": "u.active == true"}},
                    {"field": "other.flag", "op": "==", "value": 1},
                    {"field": "u.score", "op": ">=", "value": 2},
                    {"field": "o.tier", "op": "<=", "value": 3}
                ]
            },
            "computed": [
                {"name": "label", "expr": "\"unterminated\\"}
            ],
            "groupBy": ["u.country", "status"],
            "aggregate": [
                {"fn": "SUM", "field": "u.amount", "as": "total"},
                {"fn": "SUM", "expr": "o.fee * 2", "as": "fees"}
            ],
            "orderBy": [{"expr": "u.amount + 1", "dir": "desc"}]
        }"#,
    )
    .expect("classic query with join aliases should parse");

    let pipe = &doc.plan.pipe;
    assert!(matches!(
        &pipe[0].step,
        Step::Join {
            join_type: JoinType::Right,
            ..
        }
    ));
    assert!(matches!(
        &pipe[1].step,
        Step::Join {
            join_type: JoinType::Full,
            ..
        }
    ));
    assert!(matches!(
        &pipe[2].step,
        Step::Compute { target, .. } if target == "label"
    ));
    assert!(matches!(&pipe[3].step, Step::Filter { .. }));
    assert!(matches!(
        &pipe[4].step,
        Step::Aggregate { keys, aggs }
            if keys == &["u_country", "status"]
                && aggs[0].field.as_deref() == Some("u_amount")
                && aggs[1].expr.as_ref().map(|e| e.source.as_str()) == Some("o_fee * 2")
    ));
    assert!(matches!(
        &pipe[5].step,
        Step::Sort { by }
            if matches!(&by[0].target, OrderTarget::Expr(e) if e.source == "u_amount + 1")
    ));
}

#[test]
fn classic_select_aliases_and_errors() {
    // Select items with join aliases: wildcard, alias rename rewrite, expr without renames,
    // and alias followed by dot and non-ident char.
    let star = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "select": ["*"]
        }"#,
    )
    .expect("classic select star with join");
    assert!(matches!(
        &star.plan.pipe[2].step,
        Step::Project {
            spec: ProjectSpec::Select(items)
        } if matches!(items.first(), Some(SelectItem::All { .. }))
    ));

    let no_rename_expr = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "select": [
                {"field": "u.id", "as": "uid"},
                {"expr": "u.+1", "as": "odd"}
            ]
        }"#,
    )
    .expect("classic select with explicit alias and trailing dot");
    assert!(matches!(
        &no_rename_expr.plan.pipe[2].step,
        Step::Project {
            spec: ProjectSpec::Select(items),
        } if matches!(&items[0], SelectItem::Field { field, alias: Some(a) } if field == "u_id" && a == "uid")
            && matches!(&items[1], SelectItem::Expr { expr, alias } if expr.source == "u.+1" && alias == "odd")
    ));

    let rename_hit = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "select": ["u.name", {"field": "u.email", "as": "em"}, "u.email", "u.role", "u_name", {"expr": "u.name + u_name", "as": "both"}]
        }"#,
    )
    .expect("classic select with rename collision");
    assert!(
        matches!(&rename_hit.plan.pipe[2].step, Step::Rename { map } if map == &[
            ("u_email".to_string(), "email".to_string()),
            ("u_role".to_string(), "role".to_string()),
        ])
    );
    assert!(matches!(
        &rename_hit.plan.pipe[3].step,
        Step::Project {
            spec: ProjectSpec::Select(items),
        } if matches!(&items[0], SelectItem::Field { field, alias: Some(a) } if field == "u_name" && a == "name")
            && matches!(&items[1], SelectItem::Field { field, alias: Some(a) } if field == "email" && a == "em")
            && matches!(&items[2], SelectItem::Field { field, alias: None } if field == "email")
            && matches!(&items[3], SelectItem::Field { field, alias: None } if field == "role")
            && matches!(&items[4], SelectItem::Field { field, alias: None } if field == "u_name")
            && matches!(&items[5], SelectItem::Expr { expr, .. } if expr.source == "u_name + u_name")
    ));

    // Classic validation errors.
    assert_first_err(read_j(r#"{"from":"t","join":"bad"}"#), ErrorKind::BadShape);
    assert_first_err(read_j(r#"{"from":"t","join":[1]}"#), ErrorKind::BadShape);
    assert_first_err(
        read_j(r#"{"from":"t","join":[{"dataset":"u","type":"sideways"}]}"#),
        ErrorKind::UnknownWord,
    );
    assert_first_err(
        read_j(r#"{"from":"t","computed":"bad"}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"from":"t","computed":[1]}"#),
        ErrorKind::BadShape,
    );
}

#[test]
fn doc_read_helper_and_header_errors() {
    // Hit MAX_ERRORS (20) inside push_err using classic keys + unknown keys in pipe mode.
    let too_many = read_j(
        r#"{
            "mode": "pipe",
            "from": "t",
            "where": "x",
            "having": "x",
            "computed": [],
            "groupBy": [],
            "aggregate": [],
            "select": [],
            "orderBy": [],
            "limit": 1,
            "offset": 0,
            "join": [],
            "u1": 1, "u2": 2, "u3": 3, "u4": 4, "u5": 5,
            "u6": 6, "u7": 7, "u8": 8, "u9": 9, "u10": 10,
            "u11": 11, "u12": 12, "u13": 13, "u14": 14, "u15": 15
        }"#,
    );
    assert_eq!(too_many.expect_err("expected capped errors").len(), 20);

    // Non-object root and non-string mode.
    assert_first_err(read_j("[1,2,3]"), ErrorKind::BadShape);
    assert_first_err(read_j(r#"{"mode": 42}"#), ErrorKind::BadShape);

    // Missing/bad header shapes.
    assert_first_err(read_j(r#"{"mode":"pipe"}"#), ErrorKind::MissingSource);
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"insert","from":123}"#),
        ErrorKind::MissingSource,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"upsert","from":"t"}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(read_j(r#"{"mode":"pipe","from":123}"#), ErrorKind::BadShape);
    assert_first_err(read_j(r#"{"mode":"pipe","from":{}}"#), ErrorKind::BadShape);
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":{"dataset":"a","call":"b"}}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":{"call":"fn","args":"bad"}}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":{"call":"fn","named":"bad"}}"#),
        ErrorKind::BadShape,
    );
    let call_plain = read_j(r#"{"mode":"pipe","from":{"call":"fn"}}"#).expect("bare call source");
    assert!(matches!(
        call_plain.plan.head,
        Head::Source(Source::Call { ref name, ref args, ref named })
            if name == "fn" && args.is_empty() && named.is_empty()
    ));

    // Walk source without start list and with non-object budget.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":{"walk":"edges","links":["e"]}}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":{"walk":"edges","start":["a"],"links":["e"],"budget":1}}"#),
        ErrorKind::BadShape,
    );

    // Params, parameters, viz, opt_str, opt_bool, str_list errors.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","params":"bad"}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","params":[1]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","params":[{"name":"p","type":"string","required":"yes"}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","parameters":"bad"}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","viz":123}"#),
        ErrorKind::BadShape,
    );
    let viz_no_cfg = read_j(r#"{"mode":"pipe","from":"t","viz":{"type":"bar","autoViz":true}}"#)
        .expect("viz without config");
    assert!(
        viz_no_cfg
            .plan
            .options
            .viz
            .is_some_and(|v| v.config.is_empty())
    );
}

#[test]
fn doc_read_option_and_condition_errors() {
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","expand":"a"}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","expand":[1]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","projectId":7}"#),
        ErrorKind::BadShape,
    );

    // Condition errors and deep condition depth limit (65 nested `not`).
    let mut deep_not = r#"{"expr":"true"}"#.to_string();
    for _ in 0..65 {
        deep_not = format!(r#"{{"not":{deep_not}}}"#);
    }
    assert_first_err(
        read_j(&format!(
            r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{deep_not}}}]}}"#
        )),
        ErrorKind::TooDeep,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":123}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"and":1}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"and":[]}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"in"}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"in","value":123}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"=="}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"contains"}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"between","value":5}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    let cmp_secret = read_j(
        r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"field":"a","op":"between","value":"secret-tok"}}]}"#,
    );
    assert_no_secret(&cmp_secret, "secret-tok");
    assert_first_err(cmp_secret, ErrorKind::BadShape);
}

#[test]
fn doc_read_list_and_scalar_errors() {
    // Order list, param_or_str, param_or_i64, param_or_f64, agg list, join on errors.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sort","by":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sort","by":[1]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"sort","by":[{"field":"a","expr":"b"}]}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"match","columns":["a"],"for":{"bad":1}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","n":"nope"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","n":true}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"near","field":"v","to":[1.0],"within":"nope"}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"near","field":"v","to":[1.0],"within":true}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"aggregate","aggs":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"aggregate","aggs":[1]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"aggregate","aggs":[{"fn":"COUNT","as":"c","args":1}]}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"join","type":"inner","dataset":"u","on":1}]}"#,
        ),
        ErrorKind::BadShape,
    );
}

#[test]
fn doc_read_pipe_and_compound_errors() {
    // Non-list pipe, non-object stage, missing/non-string op, empty stage id (`is_valid_ident("")`).
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":123}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[1]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{}]}"#),
        ErrorKind::UnknownStep,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","id":"","n":1}]}"#),
        ErrorKind::BadShape,
    );
    // Invalid stage inside a nested pipe covers top_level == false path.
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"merge","sources":[{"pipe":[{"op":"bogus"}]}]}]}"#,
        ),
        ErrorKind::UnknownStep,
    );

    // Pipe depth limit (> 8 nested pipes).
    let mut nested = r#"[{"op":"limit","n":1}]"#.to_string();
    for _ in 0..9 {
        nested = format!(r#"[{{"op":"merge","sources":[{{"pipe":{nested}}}]}}]"#);
    }
    assert_first_err(
        read_j(&format!(r#"{{"mode":"pipe","from":"t","pipe":{nested}}}"#)),
        ErrorKind::TooDeep,
    );

    // Compound step errors.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"merge","sources":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"merge","sources":[{}]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"intersect","sources":[{"pipe":[{"op":"limit","n":1}]},{"pipe":[{"op":"limit","n":2}]}],"by":123}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"except","right":{"pipe":[]}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"except","left":{"pipe":[]}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"except","left":{"pipe":[]},"right":{"pipe":[]},"by":1}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"branch","then":[{"op":"limit","n":1}]}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"branch","when":"x == 1"}]}"#),
        ErrorKind::BadShape,
    );
}

#[test]
fn doc_read_leaf_step_errors_and_variants() {
    // Missing/bad leaf step fields.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"rename"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"rename","map":{}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"timeBucket","field":"ts","as":"b"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sort"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"topPerGroup"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"topPerGroup","n":3}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"topPerGroup","n":3,"by":[]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"aggregate"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"histogram","field":"x"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"asOf"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"match","columns":["a"]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"project","select":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"project","select":[1]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"project","select":[{"field":"a","expr":"b"}]}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"compute","as":"x"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"compute","as":"x","kind":"formula"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sheet"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sheet","formulas":[]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"sheet","formulas":[1]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"transform","compute":[]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"transform","compute":[1]}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"cast"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"cast","casts":[1]}]}"#),
        ErrorKind::BadShape,
    );
}

#[test]
fn doc_read_leaf_step_errors_part_two_and_variants() {
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"gapfill","field":"ts"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"callFunction","name":"f","args":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"near","field":"v"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"near","field":"v","to":{"$text":"hi","x":1}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"near","field":"v","to":123}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"walk","links":["e"],"start":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"walk","links":["e"],"start":{"table":"n","ids":1}}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set","set":{}}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"insert","from":"t","pipe":[{"op":"rows"}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","write":"insert","from":"t","pipe":[{"op":"rows","rows":123}]}"#),
        ErrorKind::BadShape,
    );
}

#[test]
fn doc_read_leaf_step_valid_variants() {
    // Valid leaf step variants previously uncovered.
    let doc = read_j(
        r#"{
            "mode": "pipe",
            "from": "t",
            "pipe": [
                {"op": "project"},
                {"op": "pivot", "columnKey": "k", "valueField": "v", "aggregate": "min"},
                {"op": "pivot", "columnKey": "k", "valueField": "v", "aggregate": "max"},
                {"op": "sample", "n": 10, "method": "random"},
                {"op": "gapfill", "field": "ts", "interval": "1h", "method": "null"},
                {"op": "callFunction", "name": "f", "args": {"cfg": {"k": 1}}},
                {"op": "near", "field": "v", "to": "$vec"},
                {"op": "walk", "start": {"table": "nodes", "ids": ["a", "b"]}, "links": ["e"]}
            ]
        }"#,
    )
    .expect("valid leaf step variants");
    let steps = &doc.plan.pipe;
    assert!(matches!(
        &steps[0].step,
        Step::Project { spec: ProjectSpec::Select(items) } if matches!(items.as_slice(), [SelectItem::All { alias: None }])
    ));
    assert!(matches!(
        &steps[1].step,
        Step::Pivot {
            aggregate: PivotFn::Min,
            ..
        }
    ));
    assert!(matches!(
        &steps[2].step,
        Step::Pivot {
            aggregate: PivotFn::Max,
            ..
        }
    ));
    assert!(matches!(
        &steps[3].step,
        Step::Sample {
            method: Some(SampleMethod::Random),
            ..
        }
    ));
    assert!(matches!(
        &steps[4].step,
        Step::Gapfill {
            method: Some(GapfillMethod::Null),
            ..
        }
    ));
    assert!(matches!(
        &steps[5].step,
        Step::CallFunction { args, .. } if matches!(&args[0].1, CallArg::Literal(Literal::Object(_)))
    ));
    assert!(matches!(
        &steps[6].step,
        Step::Near { target: NearTarget::Param(p), .. } if p == "vec"
    ));
    assert!(matches!(
        &steps[7].step,
        Step::Walk(ws) if ws.start.as_ref().is_some_and(|s| s.table == "nodes" && s.ids.len() == 2)
    ));

    let set_list = read_j(
        r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set","set":{"tags":["a","b"]}}]}"#,
    )
    .expect("set with list literal");
    assert!(
        matches!(&set_list.plan.pipe[0].step, Step::Set { assignments } if assignments[0].0 == "tags")
    );
}

fn write_sample_plan_steps() -> Vec<Stage> {
    let mut steps = vec![
        stage(Step::Filter {
            filter: Condition::And(vec![
                Condition::Test {
                    field: "a".to_string(),
                    op: TestOp::Compare(CompareOp::Ge, Operand::Literal(Literal::Int(1))),
                    at: None,
                },
                Condition::Test {
                    field: "b".to_string(),
                    op: TestOp::Compare(CompareOp::Le, Operand::Literal(Literal::Int(9))),
                    at: None,
                },
            ]),
        }),
        stage(Step::Project {
            spec: ProjectSpec::Select(Vec::new()),
        }),
        stage(Step::FillNulls {
            columns: vec!["x".to_string()],
            method: FillMethod::Value,
            value: None,
            partition_by: Vec::new(),
            order_by: Vec::new(),
        }),
        stage(Step::Pivot {
            row_keys: Vec::new(),
            column_key: "k".to_string(),
            value_field: "v".to_string(),
            aggregate: PivotFn::Min,
            fill_value: None,
            prefix: None,
        }),
        stage(Step::Pivot {
            row_keys: Vec::new(),
            column_key: "k".to_string(),
            value_field: "v".to_string(),
            aggregate: PivotFn::Max,
            fill_value: None,
            prefix: None,
        }),
        stage(Step::Sample {
            size: SampleSize::Count(ParamOr::Value(5)),
            seed: None,
            method: Some(SampleMethod::Random),
        }),
        stage(Step::Gapfill {
            field: "ts".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: None,
            method: Some(GapfillMethod::Null),
            value: None,
            group_by: Vec::new(),
            carry: Vec::new(),
        }),
        stage(Step::Gapfill {
            field: "ts".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: None,
            method: Some(GapfillMethod::Value),
            value: None,
            group_by: Vec::new(),
            carry: Vec::new(),
        }),
    ];
    steps.extend(write_sample_plan_tail());
    steps
}

fn write_sample_plan_tail() -> Vec<Stage> {
    vec![
        stage(Step::Window {
            func: "ROW_NUMBER".to_string(),
            field: None,
            offset: None,
            default: None,
            partition_by: Vec::new(),
            order_by: vec![OrderKey {
                target: OrderTarget::Field("ts".to_string()),
                dir: SortDir::Asc,
                nulls: Some(NullsOrder::First),
            }],
            target: "rn".to_string(),
        }),
        stage(Step::Near {
            field: "emb".to_string(),
            target: NearTarget::Param("q".to_string()),
            within: None,
            alias: None,
        }),
        stage(Step::Walk(WalkStep {
            start: Some(WalkStart {
                table: "nodes".to_string(),
                ids: vec![Operand::Literal(Literal::Text("n1".to_string()))],
            }),
            options: WalkOptions {
                links: vec!["edge".to_string()],
                direction: Some(WalkDir::Out),
                to: None,
                depth_from: None,
                depth: None,
                rule: None,
                path: false,
                budget: Some(WalkBudget {
                    rows: Some(ParamOr::Value(100)),
                    bytes: None,
                    ms: Some(ParamOr::Value(50)),
                }),
                alias: None,
            },
        })),
    ]
}

#[test]
fn doc_write_options_params_and_step_variants() {
    let mut viz_cfg = BTreeMap::new();
    viz_cfg.insert("stacked".to_string(), Literal::Bool(true));

    let mut call_named = BTreeMap::new();
    call_named.insert("region".to_string(), Operand::BareWord("us".to_string()));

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
                name: "f".to_string(),
                ty: ParamType::Float,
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
            ParamDecl {
                name: "d".to_string(),
                ty: ParamType::Datetime,
                required: false,
                default: None,
                description: None,
                at: None,
            },
        ],
        given: BTreeMap::new(),
        options: PlanOptions {
            project_id: None,
            viz: Some(dql_lang::Viz {
                kind: Some("line".to_string()),
                config: viz_cfg,
                auto_viz: Some(false),
            }),
            expand: Some(Expand::All),
            with_formulas: Some(FlagOrList::All),
            with_functions: Some(FlagOrList::Names(vec!["fn_a".to_string()])),
            omit_pipe_stats: true,
        },
        head: Head::Source(Source::Call {
            name: "fetch".to_string(),
            args: vec![Operand::BareWord("daily".to_string())],
            named: call_named,
        }),
        pipe: write_sample_plan_steps(),
    };
    let json = write_json(&plan).expect("write_json should succeed");
    let yaml = write_yaml(&plan).expect("write_yaml should succeed");
    let from_j = read_j(&json).expect("written JSON must re-read");
    let from_y = read_y(&yaml).expect("written YAML must re-read");
    assert!(from_j.plan.options.omit_pipe_stats);
    assert_eq!(from_j.plan.options.expand, Some(Expand::All));
    assert_eq!(from_j.plan.options.with_formulas, Some(FlagOrList::All));
    assert_eq!(
        from_j.plan.options.with_functions,
        Some(FlagOrList::Names(vec!["fn_a".to_string()]))
    );
    assert_eq!(from_j.plan.params.len(), 4);
    assert_eq!(from_y.plan.params.len(), 4);
    assert!(json.contains("\"op\":\"project\",\"select\":[{\"field\":\"*\"}]"));
    assert!(json.contains("\"method\":\"random\""));
    assert!(json.contains("\"method\":\"null\""));
    assert!(json.contains("\"to\":\"$q\""));
    assert!(json.contains("\"budget\":{\"rows\":100,\"ms\":50}"));
}

#[test]
fn doc_write_omissions_and_non_finite_yaml() {
    // Also cover FlagOrList::Names for with_formulas and FlagOrList::All for with_functions.
    let mut p2 = base_plan(vec![
        stage(Step::Assert {
            expr: dql_lang::Expr {
                source: "a > 0".to_string(),
                at: None,
            },
            scope: AssertScope::Row,
            message: None,
        }),
        stage(Step::Compute {
            target: "c".to_string(),
            source: ComputeSource::Expr(dql_lang::Expr {
                source: "1".to_string(),
                at: None,
            }),
        }),
        stage(Step::Dedupe {
            by: vec!["id".to_string()],
            keep: DedupeKeep::First,
            order_by: Vec::new(),
        }),
        stage(Step::Aggregate {
            keys: Vec::new(),
            aggs: vec![AggSpec {
                func: "count".to_string(),
                field: None,
                expr: None,
                args: Vec::new(),
                target: "n".to_string(),
            }],
        }),
        stage(Step::Lookup {
            dataset: "d".to_string(),
            on: JoinOn {
                left: "a".to_string(),
                right: "b".to_string(),
            },
            mode: LookupMode::Left,
            side: JoinSide {
                alias: None,
                select: Vec::new(),
                filter: None,
                limit: None,
            },
            cache_ttl_ms: None,
        }),
        stage(Step::CallFunction {
            name: "f".to_string(),
            args: Vec::new(),
            alias: None,
            mode: CallMode::PerRow,
            pure: false,
            literal_args: false,
        }),
    ]);
    p2.options.viz = Some(dql_lang::Viz {
        kind: None,
        config: BTreeMap::new(),
        auto_viz: None,
    });
    p2.options.with_formulas = Some(FlagOrList::Names(vec!["f1".to_string()]));
    p2.options.with_functions = Some(FlagOrList::All);
    p2.head = Head::Source(Source::Call {
        name: "bare".to_string(),
        args: Vec::new(),
        named: BTreeMap::new(),
    });
    p2.pipe.push(stage(Step::Window {
        func: "LAG".to_string(),
        field: Some("x".to_string()),
        offset: None,
        default: None,
        partition_by: Vec::new(),
        order_by: Vec::new(),
        target: "prev_x".to_string(),
    }));
    p2.pipe.push(stage(Step::Walk(WalkStep {
        start: None,
        options: WalkOptions {
            links: vec!["edge".to_string()],
            direction: None,
            to: None,
            depth_from: None,
            depth: None,
            rule: None,
            path: false,
            budget: Some(WalkBudget {
                rows: None,
                bytes: None,
                ms: None,
            }),
            alias: None,
        },
    })));
    let j2 = write_json(&p2).expect("write_json p2");
    assert!(j2.contains("\"withFormulas\":[\"f1\"]"));
    assert!(j2.contains("\"withFunctions\":true"));
    assert!(!j2.contains("\"viz\""));
    assert!(!j2.contains("\"budget\""));
    assert!(j2.contains("\"from\":{\"call\":\"bare\"}"));
}

#[test]
fn doc_write_non_finite_yaml_rejected() {
    let mut non_finite = base_plan(Vec::new());
    non_finite
        .given
        .insert("bad".to_string(), Literal::Float(f64::NAN));
    let yaml_err = write_yaml(&non_finite).expect_err("non-finite float rejected in YAML");
    assert_eq!(yaml_err.kind, ErrorKind::BadNumber);
}

#[test]
fn json_codec_errors_escapes_and_pointers() {
    // Non-string id triggers DocValue::as_str -> None; non-list pipe triggers DocValue::as_list -> None.
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","id":1,"n":1}]}"#),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":42}"#),
        ErrorKind::BadShape,
    );

    // RFC 6901 escaping (~ -> ~0, / -> ~1) in duplicate key pointer.
    let dup = read_j(r#"{"a~b/c":1,"a~b/c":2}"#).expect_err("duplicate key");
    assert_eq!(dup[0].kind, ErrorKind::BadDocument);
    assert_eq!(
        dup[0].at,
        Some(dql_lang::Place::Pointer("/a~0b~1c".to_string()))
    );

    // String escape decoding (\/, \b, \f, \r) and round-trip encoding (\b, \f, \r).
    let esc_doc = read_j(r#"{"mode":"pipe","from":"t","parameters":{"s":"a\/b\bc\fd\re"}}"#)
        .expect("valid escapes");
    assert_eq!(
        esc_doc.plan.given.get("s"),
        Some(&Literal::Text("a/b\x08c\x0cd\re".to_string()))
    );
    let written = write_json(&esc_doc.plan).expect("write escapes");
    assert!(written.contains(r"\b"));
    assert!(written.contains(r"\f"));
    assert!(written.contains(r"\r"));

    // Syntax error paths.
    assert_first_err(read_j(r#"{"a":"\u12"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a":"\u12"}"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a":"\"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a":"unterminated"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a" 1}"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r"[1}"), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a":1]"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r#"{"a":1"#), ErrorKind::BadDocument);
    assert_first_err(read_j(r"[1"), ErrorKind::BadDocument);
}

#[test]
fn yaml_codec_preprocess_quotes_and_escapes() {
    // Empty input, content after `...`, CRLF line endings,
    // trailing block scalar reset, unclosed quote at EOF.
    assert_first_err(read_y(""), ErrorKind::BadDocument);
    assert_first_err(read_y("from: t\n...\nextra: 1\n"), ErrorKind::BadDocument);
    let crlf = read_y("from: t\r\nlimit: 5\r\n").expect("CRLF line endings");
    assert_eq!(crlf.plan.pipe.len(), 1);
    assert_first_err(read_y("from: \"unterminated"), ErrorKind::BadDocument);
    assert_first_err(read_y("from: 'unterminated"), ErrorKind::BadDocument);

    // Block scalar followed by another key resets in_block_scalar; invalid header suffix.
    let bs_reset =
        read_y("mode: pipe\nfrom: t\nparameters:\n  a: |\n    line1\n  b: |foo\npipe: []\n");
    assert_first_err(bs_reset, ErrorKind::BadDocument);

    let bs_ok = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  a:   |\n    line1\n  b: 2\n  c: |-\n    x\n  list:\n    -   |\n      indented\n  note: val # inline\npipe: []\n",
    )
    .expect("block scalar reset and inline comments");
    assert_eq!(
        bs_ok.plan.given.get("a"),
        Some(&Literal::Text("line1\n".to_string()))
    );
    assert_eq!(bs_ok.plan.given.get("b"), Some(&Literal::Int(2)));
    assert_eq!(
        bs_ok.plan.given.get("note"),
        Some(&Literal::Text("val".to_string()))
    );

    // Double-quoted multiline escapes: trailing backslash on line, escaped LF/CRLF,
    // trailing whitespace trimming, blank line folding, CRLF folding, leading spaces.
    let multi = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  e: \"a\\\n    b\"\n  ec: \"a\\\r\n    b\"\n  f: \"hi  \r\n    \r\n    there\"\n  g: \"\\0\\a\\b\\v\\f\\e\\ \\N\\_\\L\\P\"\npipe: []\n",
    )
    .expect("yaml escapes and multiline folding");
    assert_eq!(
        multi.plan.given.get("e"),
        Some(&Literal::Text("ab".to_string()))
    );
    assert_eq!(
        multi.plan.given.get("ec"),
        Some(&Literal::Text("ab".to_string()))
    );
    assert_eq!(
        multi.plan.given.get("f"),
        Some(&Literal::Text("hi\nthere".to_string()))
    );
    assert_eq!(
        multi.plan.given.get("g"),
        Some(&Literal::Text(
            "\0\x07\x08\x0b\x0c\x1b \u{0085}\u{00A0}\u{2028}\u{2029}".to_string()
        ))
    );

    // Invalid escapes and numbers.
    assert_first_err(read_y("a: \"\\x1"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: \"\\x1\""), ErrorKind::BadDocument);
    assert_first_err(read_y("a: \"\\xZZ\""), ErrorKind::BadDocument);
    assert_first_err(read_y("a: \"\\U00110000\""), ErrorKind::BadDocument);
    assert_first_err(read_y("a: \"\\"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: 0o7777777777777777777777"), ErrorKind::BadNumber);

    // Float exponents with +/- and non-float token ending in `e`.
    let num_doc =
        read_y("mode: pipe\nfrom: t\nparameters:\n  p: 1e+2\n  n: 2e-1\n  s: 1e\npipe: []\n")
            .expect("yaml float exponents and plain string");
    assert_eq!(num_doc.plan.given.get("p"), Some(&Literal::Float(100.0)));
    assert_eq!(num_doc.plan.given.get("n"), Some(&Literal::Float(0.2)));
    assert_eq!(
        num_doc.plan.given.get("s"),
        Some(&Literal::Text("1e".to_string()))
    );

    // Empty anchor name and anchor name terminated by `:`.
    assert_first_err(read_y("a: & val"), ErrorKind::BadDocument);
    let colon_anchor = read_y("mode: pipe\nfrom: &anc:\n  t\npipe: []\n");
    assert_first_err(colon_anchor, ErrorKind::BadDocument);
    let colon_anc_ok =
        read_y("mode: pipe\nfrom: t\nparameters:\n  a: &anc: hi\n  b: *anc:\npipe: []\n");
    assert_first_err(colon_anc_ok, ErrorKind::BadDocument);
    let anc_eol = read_y("mode: pipe\nfrom: t\nparameters:\n  a: &anc:\n  b: *anc\npipe: []\n")
        .expect("anchor stopping before colon at EOL");
    assert_eq!(
        anc_eol.plan.given.get("a"),
        Some(&Literal::Text(":".to_string()))
    );
    assert_eq!(
        anc_eol.plan.given.get("b"),
        Some(&Literal::Text(":".to_string()))
    );

    // Multiline flow line containing `#` comment and trailing backslash in double-quoted line.
    let flow_comment = read_y("mode: pipe\nfrom: t\nparameters:\n  l: [1, # cmt\n    2, 's', \"d\", plain # tail\n  ]\n  m: {}\npipe: []\n")
        .expect("flow collection with comment and quotes");
    assert_eq!(
        flow_comment.plan.given.get("l"),
        Some(&Literal::List(vec![
            Literal::Int(1),
            Literal::Int(2),
            Literal::Text("s".to_string()),
            Literal::Text("d".to_string()),
            Literal::Text("plain".to_string()),
        ]))
    );
    assert_eq!(
        flow_comment.plan.given.get("m"),
        Some(&Literal::Object(BTreeMap::new()))
    );
}

#[test]
fn yaml_codec_flow_and_block_parsing() {
    // Flow syntax errors.
    assert_first_err(read_y("a: ["), ErrorKind::BadDocument);
    assert_first_err(read_y("a: [*]"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: [1}"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: {x: 1]"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: {x}"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: [1"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: [1,"), ErrorKind::BadDocument);

    // Inline trailing content and invalid alias syntax.
    assert_first_err(read_y("a: [1, 2] extra"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: \"hi\" extra"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: *"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: *foo bar"), ErrorKind::BadDocument);

    // Single-quoted block mapping key, quoted segments inside unquoted keys, and comment on scalar.
    let block = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  'sq': 1\n  empty_bs: |\n  empty_bs2: |2\n    hi\n  next: 1\n  rows:\n    - a: |\n        block\n    - b:\n    - |\n      seq_block\n    - &seq_anc - 9\n    - &map_anc\n      k: 1\n    - &orphan_anc\n    - \n      sub: 2\n  nested_scalar:\n    hello # cmt\n  x 'a''b': 1\n  y \"a\\\"b\": 2\npipe: []\n",
    )
    .expect("block parsing edge cases");
    assert_eq!(block.plan.given.get("sq"), Some(&Literal::Int(1)));
    assert_eq!(
        block.plan.given.get("empty_bs"),
        Some(&Literal::Text(String::new()))
    );
    assert_eq!(
        block.plan.given.get("empty_bs2"),
        Some(&Literal::Text("hi\n".to_string()))
    );
    assert_eq!(
        block.plan.given.get("nested_scalar"),
        Some(&Literal::Text("hello".to_string()))
    );
    assert_eq!(block.plan.given.get("x 'a''b'"), Some(&Literal::Int(1)));
    assert_eq!(block.plan.given.get("y \"a\\\"b\""), Some(&Literal::Int(2)));

    // Block scalar with line dedented below explicit indent.
    let dedent = read_y("mode: pipe\nfrom: t\nparameters:\n  a: |2\n    hi\n  b: 1\npipe: []\n")
        .expect("block scalar stops on dedent");
    assert_eq!(
        dedent.plan.given.get("a"),
        Some(&Literal::Text("hi\n".to_string()))
    );
    assert_eq!(dedent.plan.given.get("b"), Some(&Literal::Int(1)));

    // Root-level scalar and root-level block scalar (fail document shape check after YAML parses).
    assert_first_err(read_y("hello\n"), ErrorKind::BadShape);
    assert_first_err(read_y("|\n  hello\n"), ErrorKind::BadShape);

    // Trailing content after root scalar and unexpected value inside map without pending key.
    assert_first_err(read_y("hello\na: 1\n"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: 1\n  hello\n"), ErrorKind::BadDocument);

    // Seq map entry with empty value (no child) gets null via finalize_block_frame.
    let seq_null = read_y("mode: pipe\nfrom: t\nparameters:\n  s:\n    - a:\npipe: []\n")
        .expect("seq map entry empty value");
    let mut expected_obj = BTreeMap::new();
    expected_obj.insert("a".to_string(), Literal::Null);
    assert_eq!(
        seq_null.plan.given.get("s"),
        Some(&Literal::List(vec![Literal::Object(expected_obj)]))
    );
}

#[test]
fn yaml_codec_alias_errors_and_limits() {
    // Byte limit.
    let tiny_bytes = DocLimits {
        max_bytes: 4,
        max_yaml_expanded_bytes: 1024,
        max_doc_depth: 128,
    };
    assert_first_err(
        read_yaml("from: orders\n", &tiny_bytes, UnknownKeyPolicy::Error),
        ErrorKind::SourceTooLong,
    );

    // Expanded byte limit hit on Bool value.
    let tiny_exp = DocLimits {
        max_bytes: 1024,
        max_yaml_expanded_bytes: 10,
        max_doc_depth: 128,
    };
    assert_first_err(
        read_yaml("a: true\n", &tiny_exp, UnknownKeyPolicy::Error),
        ErrorKind::SourceTooLong,
    );

    // Cyclic and undefined aliases in map keys and values.
    assert_first_err(read_y("&k *k: 1\n"), ErrorKind::BadDocument);
    assert_first_err(read_y("*missing: 1\n"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: &v *v\n"), ErrorKind::BadDocument);

    // Block parser depth limits (seq-map-entry and nested seq dash).
    let shallow = DocLimits {
        max_bytes: 4096,
        max_yaml_expanded_bytes: 4096,
        max_doc_depth: 3,
    };
    assert_has_err(
        read_yaml(
            "- a:\n  - b:\n    - c:\n      - d: 1\n",
            &shallow,
            UnknownKeyPolicy::Error,
        ),
        ErrorKind::TooDeep,
    );
    assert_has_err(
        read_yaml("- - - - 1\n", &shallow, UnknownKeyPolicy::Error),
        ErrorKind::TooDeep,
    );

    // Expander depth limits when an alias embeds a map or seq at the depth boundary.
    let exp_depth = DocLimits {
        max_bytes: 4096,
        max_yaml_expanded_bytes: 4096,
        max_doc_depth: 3,
    };
    assert_has_err(
        read_yaml(
            "m: &m\n  x: 1\na:\n  b:\n    c: *m\n",
            &exp_depth,
            UnknownKeyPolicy::Error,
        ),
        ErrorKind::TooDeep,
    );
    assert_has_err(
        read_yaml(
            "s: &s\n  - 1\na:\n  b:\n    c: *s\n",
            &exp_depth,
            UnknownKeyPolicy::Error,
        ),
        ErrorKind::TooDeep,
    );
}

#[test]
fn yaml_tab_indented_comment_and_blank_line() {
    let doc = read_y("mode: pipe\r\nfrom: asset\r\n\t# comment\r\n\t   \r\npipe: []\r\n")
        .expect("tab-indented comment and whitespace-only line should be ignored");
    assert!(matches!(
        &doc.plan.head,
        Head::Source(Source::Dataset(name)) if name == "asset"
    ));
    assert_eq!(doc.plan.pipe, []);
}

#[test]
fn yaml_nested_mapping_under_valued_entry_rejected() {
    assert_has_err(read_y("a: 1\n  b: 2\n"), ErrorKind::BadDocument);
    assert_has_err(
        read_y("mode: pipe\nfrom: asset\n  extra: 1\npipe: []\n"),
        ErrorKind::BadDocument,
    );
}

fn assert_err_at(json: &str, expected_kind: ErrorKind, expected_ptr: &str) {
    match read_j(json) {
        Ok(_) => panic!("expected error for {json}"),
        Err(errs) => {
            assert!(!errs.is_empty(), "expected at least one error for {json}");
            assert_eq!(
                errs[0].kind, expected_kind,
                "wrong kind for {json}: {:?}",
                errs[0]
            );
            assert_eq!(
                errs[0].at,
                Some(dql_lang::Place::Pointer(expected_ptr.to_string())),
                "wrong pointer for {json}: {:?}",
                errs[0]
            );
        }
    }
}

fn assert_err_cases(cases: &[(&str, ErrorKind, &str)]) {
    for &(json, kind, ptr) in cases {
        assert_err_at(json, kind, ptr);
    }
}

#[test]
fn json_codec_invalid_low_surrogate_hex() {
    assert_err_at(r#"{"a":"\uD800\uZZZZ"}"#, ErrorKind::BadDocument, "/a");
}

#[test]
fn classic_join_and_computed_field_errors() {
    assert_err_cases(&[
        (
            r#"{"from":"t","join":[{"dataset":1,"type":"inner","on":{"left":"a","right":"b"}}]}"#,
            ErrorKind::BadShape,
            "/join/0/dataset",
        ),
        (
            r#"{"from":"t","join":[{"dataset":"u","alias":1,"type":"inner","on":{"left":"a","right":"b"}}]}"#,
            ErrorKind::BadShape,
            "/join/0/alias",
        ),
        (
            r#"{"from":"t","join":[{"dataset":"u","type":1,"on":{"left":"a","right":"b"}}]}"#,
            ErrorKind::BadShape,
            "/join/0/type",
        ),
        (
            r#"{"from":"t","join":[{"dataset":"u","type":"inner","on":1}]}"#,
            ErrorKind::BadShape,
            "/join/0/on",
        ),
        (
            r#"{"from":"t","computed":[{"name":1,"expr":"x"}]}"#,
            ErrorKind::BadShape,
            "/computed/0/name",
        ),
        (
            r#"{"from":"t","computed":[{"name":"c","expr":1}]}"#,
            ErrorKind::BadShape,
            "/computed/0/expr",
        ),
    ]);
}

#[test]
fn yaml_codec_remaining_syntax_and_header_regions() {
    // Doc start/end markers followed by tab and inline comment (trim_end strips trailing tab).
    let tab_doc = read_y("---\t# start\nfrom: t\n...\t# end\n").expect("tab after doc markers");
    assert!(matches!(
        &tab_doc.plan.head,
        Head::Source(Source::Dataset(name)) if name == "t"
    ));

    // Block header suffixes with chomp + indent in both orders.
    let headers =
        read_y("mode: pipe\nfrom: t\nparameters:\n  a: |-2\n    hi\n  b: |2-\n    yo\npipe: []\n")
            .expect("block scalar chomp and indent suffixes");
    assert_eq!(
        headers.plan.given.get("a"),
        Some(&Literal::Text("hi".to_string()))
    );
    assert_eq!(
        headers.plan.given.get("b"),
        Some(&Literal::Text("yo".to_string()))
    );

    // Single-quoted CRLF folding, tab after colon on quoted key, and indented seq item value.
    let misc = read_y(
        "mode: pipe\r\nfrom: t\r\nparameters:\r\n  sq: 'hi\r\n    there'\r\n  'k':\t1\r\n  s:\r\n    -\r\n      hello\r\npipe: []\r\n",
    )
    .expect("single-quoted CRLF, quoted key tab, and nested seq value");
    assert_eq!(
        misc.plan.given.get("sq"),
        Some(&Literal::Text("hi there".to_string()))
    );
    assert_eq!(misc.plan.given.get("k"), Some(&Literal::Int(1)));
    assert_eq!(
        misc.plan.given.get("s"),
        Some(&Literal::List(vec![Literal::Text("hello".to_string())]))
    );

    // Syntax error paths across escapes, flow values, anchors, block scalars, and keys.
    let bad_docs = [
        "a: \"\\u12\"",
        "a: \"\\U1234\"",
        "a: ['unterminated]",
        "a: [\"\\xZZ\"]",
        "a: [&]",
        "'unterminated",
        "\"\\xZZ\": 1",
        "& : 1",
        "- & : 1",
        "- k: & foo",
        "- k: |bad",
        "- k: [1",
        "- \"\\xZZ\": 1",
        "- & foo",
        "- |bad",
        "- [1",
        "& foo",
        "|bad",
        "[1",
    ];
    for input in bad_docs {
        assert_first_err(read_y(input), ErrorKind::BadDocument);
    }

    // Overflowing octal integers in flow scalar and block mapping key.
    assert_first_err(
        read_y("a: [0o7777777777777777777777]"),
        ErrorKind::BadNumber,
    );
    assert_first_err(read_y("0o7777777777777777777777: 1"), ErrorKind::BadNumber);
}

#[test]
fn yaml_codec_expanded_limits_and_empty_object_write() {
    let cases = [
        ("abcdef: 1\n", 5),
        ("a: null\n", 8),
        ("a: 1\n", 10),
        ("a: 1.5\n", 10),
        ("a: [1, 2, 3]\n", 10),
        ("a: {x: 1, y: 2}\n", 10),
    ];
    for (input, max_yaml_expanded_bytes) in cases {
        let limits = DocLimits {
            max_bytes: 1024,
            max_yaml_expanded_bytes,
            max_doc_depth: 128,
        };
        assert_first_err(
            read_yaml(input, &limits, UnknownKeyPolicy::Error),
            ErrorKind::SourceTooLong,
        );
    }

    let mut plan = base_plan(Vec::new());
    plan.given
        .insert("empty".to_string(), Literal::Object(BTreeMap::new()));
    let yaml = write_yaml(&plan).expect("write_yaml with empty object");
    assert!(yaml.contains("empty: {}\n"), "unexpected yaml:\n{yaml}");
}

fn assert_pipe_bad(cases: &[(&str, &str)]) {
    for &(step, ptr) in cases {
        let json = format!(r#"{{"mode":"pipe","from":"t","pipe":[{step}]}}"#);
        assert_err_at(&json, ErrorKind::BadShape, ptr);
    }
}

#[test]
fn doc_read_helper_and_cond_err_paths() {
    assert_pipe_bad(&[
        (r#"{"op":"groupBy","keys":1}"#, "/pipe/0/keys"),
        (
            r#"{"op":"timeBucket","field":"ts","interval":{"$text":1},"as":"b"}"#,
            "/pipe/0/interval/$text",
        ),
        (
            r#"{"op":"timeBucket","field":"ts","interval":1,"as":"b"}"#,
            "/pipe/0/interval",
        ),
        (
            r#"{"op":"timeBucket","field":"ts","interval":"1h","as":"b","tz":1}"#,
            "/pipe/0/tz",
        ),
        (
            r#"{"op":"window","fn":"LAG","as":"p","offset":"bad"}"#,
            "/pipe/0/offset",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":"==","value":{"$text":1}}}"#,
            "/pipe/0/where/value/$text",
        ),
        (r#"{"op":"sort","by":[{"field":1}]}"#, "/pipe/0/by/0/field"),
        (r#"{"op":"sort","by":[{"expr":1}]}"#, "/pipe/0/by/0/expr"),
        (
            r#"{"op":"sort","by":[{"field":"a","dir":1}]}"#,
            "/pipe/0/by/0/dir",
        ),
        (
            r#"{"op":"sort","by":[{"field":"a","nulls":1}]}"#,
            "/pipe/0/by/0/nulls",
        ),
        (
            r#"{"op":"filter","where":{"expr":1}}"#,
            "/pipe/0/where/expr",
        ),
        (
            r#"{"op":"filter","where":{"field":1,"op":"==","value":1}}"#,
            "/pipe/0/where/field",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":1,"value":1}}"#,
            "/pipe/0/where/op",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":"in","value":[{"$text":1}]}}"#,
            "/pipe/0/where/value/0/$text",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":"contains","value":{"$text":1}}}"#,
            "/pipe/0/where/value/$text",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":"between","value":[{"$text":1},2]}}"#,
            "/pipe/0/where/value/0/$text",
        ),
        (
            r#"{"op":"filter","where":{"field":"a","op":"between","value":[1,{"$text":1}]}}"#,
            "/pipe/0/where/value/1/$text",
        ),
        (r#"{"op":"limit","from":1,"n":1}"#, "/pipe/0/from"),
    ]);
}

#[test]
fn doc_read_params_viz_and_write_header_err_paths() {
    assert_err_cases(&[
        (
            r#"{"mode":"pipe","from":"t","params":[{"name":1,"type":"string"}]}"#,
            ErrorKind::BadShape,
            "/params/0/name",
        ),
        (
            r#"{"mode":"pipe","from":"t","params":[{"name":"p","type":1}]}"#,
            ErrorKind::BadShape,
            "/params/0/type",
        ),
        (
            r#"{"mode":"pipe","from":"t","params":[{"name":"p","type":"string","description":1}]}"#,
            ErrorKind::BadShape,
            "/params/0/description",
        ),
        (
            r#"{"mode":"pipe","from":"t","viz":{"type":1}}"#,
            ErrorKind::BadShape,
            "/viz/type",
        ),
        (
            r#"{"mode":"pipe","from":"t","viz":{"config":1}}"#,
            ErrorKind::BadShape,
            "/viz/config",
        ),
        (
            r#"{"mode":"pipe","from":"t","viz":{"autoViz":1}}"#,
            ErrorKind::BadShape,
            "/viz/autoViz",
        ),
        (
            r#"{"mode":"pipe","from":"t","withFormulas":1}"#,
            ErrorKind::BadShape,
            "/withFormulas",
        ),
        (
            r#"{"mode":"pipe","from":"t","withFunctions":1}"#,
            ErrorKind::BadShape,
            "/withFunctions",
        ),
        (
            r#"{"mode":"pipe","from":"t","omit_pipe_stats":1}"#,
            ErrorKind::BadShape,
            "/omit_pipe_stats",
        ),
        (
            r#"{"mode":"pipe","from":"t","withFormulas":[1]}"#,
            ErrorKind::BadShape,
            "/withFormulas/0",
        ),
        (
            r#"{"mode":"pipe","write":1,"from":"t"}"#,
            ErrorKind::BadShape,
            "/write",
        ),
        (
            r#"{"mode":"pipe","write":"update","from":"t","all":1}"#,
            ErrorKind::BadShape,
            "/all",
        ),
        (
            r#"{"mode":"pipe","write":"delete","from":"t","all":1}"#,
            ErrorKind::BadShape,
            "/all",
        ),
    ]);
}

#[test]
fn doc_read_source_and_walk_header_err_paths() {
    assert_err_cases(&[
        (
            r#"{"mode":"pipe","from":{"dataset":1}}"#,
            ErrorKind::BadShape,
            "/from/dataset",
        ),
        (
            r#"{"mode":"pipe","from":{"call":1}}"#,
            ErrorKind::BadShape,
            "/from/call",
        ),
        (
            r#"{"mode":"pipe","from":{"call":"f","args":[{"$text":1}]}}"#,
            ErrorKind::BadShape,
            "/from/args/0/$text",
        ),
        (
            r#"{"mode":"pipe","from":{"call":"f","named":{"k":{"$text":1}}}}"#,
            ErrorKind::BadShape,
            "/from/named/k/$text",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":1,"start":["a"],"links":["e"]}}"#,
            ErrorKind::BadShape,
            "/from/walk",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":[{"$text":1}],"links":["e"]}}"#,
            ErrorKind::BadShape,
            "/from/start/0/$text",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":1}}"#,
            ErrorKind::BadShape,
            "/from/links",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"direction":1}}"#,
            ErrorKind::BadShape,
            "/from/direction",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"to":1}}"#,
            ErrorKind::BadShape,
            "/from/to",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"depthFrom":"x"}}"#,
            ErrorKind::BadShape,
            "/from/depthFrom",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"depth":"x"}}"#,
            ErrorKind::BadShape,
            "/from/depth",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"rule":1}}"#,
            ErrorKind::BadShape,
            "/from/rule",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"path":1}}"#,
            ErrorKind::BadShape,
            "/from/path",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"budget":{"rows":"x"}}}"#,
            ErrorKind::BadShape,
            "/from/budget/rows",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"budget":{"bytes":"x"}}}"#,
            ErrorKind::BadShape,
            "/from/budget/bytes",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"budget":{"ms":"x"}}}"#,
            ErrorKind::BadShape,
            "/from/budget/ms",
        ),
        (
            r#"{"mode":"pipe","from":{"walk":"n","start":["a"],"links":["e"],"as":1}}"#,
            ErrorKind::BadShape,
            "/from/as",
        ),
    ]);
}

#[test]
fn doc_read_agg_join_side_and_shape_err_paths() {
    assert_pipe_bad(&[
        (
            r#"{"op":"aggregate","aggs":[{"fn":1,"as":"c"}]}"#,
            "/pipe/0/aggs/0/fn",
        ),
        (
            r#"{"op":"aggregate","aggs":[{"fn":"count","as":1}]}"#,
            "/pipe/0/aggs/0/as",
        ),
        (
            r#"{"op":"aggregate","aggs":[{"fn":"sum","as":"s","field":1}]}"#,
            "/pipe/0/aggs/0/field",
        ),
        (
            r#"{"op":"aggregate","aggs":[{"fn":"sum","as":"s","expr":1}]}"#,
            "/pipe/0/aggs/0/expr",
        ),
        (
            r#"{"op":"aggregate","aggs":[{"fn":"pct","as":"p","args":[{"$text":1}]}]}"#,
            "/pipe/0/aggs/0/args/0/$text",
        ),
        (
            r#"{"op":"join","type":"inner","dataset":"u","on":{"left":1,"right":"b"}}"#,
            "/pipe/0/on/left",
        ),
        (
            r#"{"op":"join","type":"inner","dataset":"u","on":{"left":"a","right":1}}"#,
            "/pipe/0/on/right",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"as":1}"#,
            "/pipe/0/as",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"select":1}"#,
            "/pipe/0/select",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"where":1}"#,
            "/pipe/0/where",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"limit":"x"}"#,
            "/pipe/0/limit",
        ),
        (r#"{"op":"rename","map":{"a":1}}"#, "/pipe/0/map/a"),
        (r#"{"op":"drop","columns":1}"#, "/pipe/0/columns"),
        (r#"{"op":"dropNulls","columns":1}"#, "/pipe/0/columns"),
        (r#"{"op":"dropNulls","any":1}"#, "/pipe/0/any"),
        (r#"{"op":"flatten","field":1}"#, "/pipe/0/field"),
        (r#"{"op":"flatten","field":"a","as":1}"#, "/pipe/0/as"),
        (
            r#"{"op":"flatten","field":"a","indexAs":1}"#,
            "/pipe/0/indexAs",
        ),
        (
            r#"{"op":"flatten","field":"a","preserveEmpty":1}"#,
            "/pipe/0/preserveEmpty",
        ),
        (r#"{"op":"unnestObject","field":1}"#, "/pipe/0/field"),
        (
            r#"{"op":"unnestObject","field":"a","prefix":1}"#,
            "/pipe/0/prefix",
        ),
        (
            r#"{"op":"unnestObject","field":"a","drop":1}"#,
            "/pipe/0/drop",
        ),
        (r#"{"op":"nest","by":1,"into":"g"}"#, "/pipe/0/by"),
        (r#"{"op":"nest","by":["a"],"into":1}"#, "/pipe/0/into"),
        (
            r#"{"op":"nest","by":["a"],"into":"g","include":1}"#,
            "/pipe/0/include",
        ),
        (
            r#"{"op":"unpivot","idCols":1,"nameAs":"k","valueAs":"v"}"#,
            "/pipe/0/idCols",
        ),
        (
            r#"{"op":"unpivot","valueCols":1,"nameAs":"k","valueAs":"v"}"#,
            "/pipe/0/valueCols",
        ),
        (
            r#"{"op":"unpivot","nameAs":1,"valueAs":"v"}"#,
            "/pipe/0/nameAs",
        ),
        (
            r#"{"op":"unpivot","nameAs":"k","valueAs":1}"#,
            "/pipe/0/valueAs",
        ),
        (r#"{"op":"distinct","by":1}"#, "/pipe/0/by"),
    ]);
}

#[test]
fn doc_read_agg_call_with_and_project_err_paths() {
    assert_pipe_bad(&[
        (
            r#"{"op":"timeBucket","field":1,"interval":"1h","as":"b"}"#,
            "/pipe/0/field",
        ),
        (
            r#"{"op":"timeBucket","field":"ts","interval":"1h","as":"b","origin":1}"#,
            "/pipe/0/origin",
        ),
        (
            r#"{"op":"topPerGroup","n":"bad","by":[{"field":"a"}]}"#,
            "/pipe/0/n",
        ),
        (r#"{"op":"topPerGroup","n":1,"by":1}"#, "/pipe/0/by"),
        (
            r#"{"op":"topPerGroup","n":1,"by":[{"field":"a"}],"partitionBy":1}"#,
            "/pipe/0/partitionBy",
        ),
        (r#"{"op":"aggregate","keys":1,"aggs":[]}"#, "/pipe/0/keys"),
        (r#"{"op":"histogram","field":1,"bins":5}"#, "/pipe/0/field"),
        (
            r#"{"op":"histogram","field":"x","bins":"bad"}"#,
            "/pipe/0/bins",
        ),
        (
            r#"{"op":"histogram","field":"x","bins":5,"min":"bad"}"#,
            "/pipe/0/min",
        ),
        (
            r#"{"op":"histogram","field":"x","bins":5,"max":"bad"}"#,
            "/pipe/0/max",
        ),
        (
            r#"{"op":"histogram","field":"x","bins":5,"asCount":1}"#,
            "/pipe/0/asCount",
        ),
        (
            r#"{"op":"histogram","field":"x","bins":5,"asStart":1}"#,
            "/pipe/0/asStart",
        ),
        (
            r#"{"op":"histogram","field":"x","bins":5,"asEnd":1}"#,
            "/pipe/0/asEnd",
        ),
        (r#"{"op":"crossJoin","dataset":1}"#, "/pipe/0/dataset"),
        (r#"{"op":"crossJoin","dataset":"u","as":1}"#, "/pipe/0/as"),
        (r#"{"op":"tap","label":1}"#, "/pipe/0/label"),
        (r#"{"op":"callApp","appId":1}"#, "/pipe/0/appId"),
        (
            r#"{"op":"callApp","appId":"a","method":1}"#,
            "/pipe/0/method",
        ),
        (
            r#"{"op":"callApp","appId":"a","payload":1}"#,
            "/pipe/0/payload",
        ),
        (
            r#"{"op":"callApp","appId":"a","capability":1}"#,
            "/pipe/0/capability",
        ),
        (r#"{"op":"callApp","appId":"a","batch":1}"#, "/pipe/0/batch"),
        (
            r#"{"op":"callApp","appId":"a","dataset":1}"#,
            "/pipe/0/dataset",
        ),
        (r#"{"op":"algo","name":1}"#, "/pipe/0/name"),
        (r#"{"op":"algo","name":"a","params":1}"#, "/pipe/0/params"),
        (r#"{"op":"asOf","at":1}"#, "/pipe/0/at"),
        (r#"{"op":"match","columns":1,"for":"q"}"#, "/pipe/0/columns"),
        (
            r#"{"op":"match","columns":["a"],"for":"q","as":1}"#,
            "/pipe/0/as",
        ),
    ]);
}

#[test]
fn doc_read_with_project_and_returning_err_paths() {
    assert_pipe_bad(&[
        (r#"{"op":"with","link":1}"#, "/pipe/0/link"),
        (r#"{"op":"with","link":"e","as":1}"#, "/pipe/0/as"),
        (r#"{"op":"with","link":"e","select":1}"#, "/pipe/0/select"),
        (r#"{"op":"with","link":"e","where":1}"#, "/pipe/0/where"),
        (r#"{"op":"with","link":"e","orderBy":1}"#, "/pipe/0/orderBy"),
        (r#"{"op":"with","link":"e","limit":"x"}"#, "/pipe/0/limit"),
        (
            r#"{"op":"project","select":[{"field":1}]}"#,
            "/pipe/0/select/0/field",
        ),
        (
            r#"{"op":"project","select":[{"field":"a","as":1}]}"#,
            "/pipe/0/select/0/as",
        ),
        (
            r#"{"op":"project","select":[{"expr":1,"as":"x"}]}"#,
            "/pipe/0/select/0/expr",
        ),
        (
            r#"{"op":"project","select":[{"expr":"1","as":1}]}"#,
            "/pipe/0/select/0/as",
        ),
        (r#"{"op":"project","drop":1}"#, "/pipe/0/drop"),
    ]);
    assert_err_at(
        r#"{"mode":"pipe","write":"insert","from":"t","pipe":[{"op":"returning","columns":1}]}"#,
        ErrorKind::BadShape,
        "/pipe/0/columns",
    );
}

#[test]
fn doc_read_compute_sheet_transform_and_cast_err_paths() {
    assert_pipe_bad(&[
        (r#"{"op":"compute","as":1,"expr":"1"}"#, "/pipe/0/as"),
        (
            r#"{"op":"compute","as":"c","kind":1,"expr":"1"}"#,
            "/pipe/0/kind",
        ),
        (r#"{"op":"compute","as":"c","expr":1}"#, "/pipe/0/expr"),
        (
            r#"{"op":"compute","as":"c","kind":"formula","formula":1}"#,
            "/pipe/0/formula",
        ),
        (
            r#"{"op":"sheet","formulas":[{"as":1,"expr":"1"}]}"#,
            "/pipe/0/formulas/0/as",
        ),
        (
            r#"{"op":"sheet","formulas":[{"as":"a","expr":1}]}"#,
            "/pipe/0/formulas/0/expr",
        ),
        (
            r#"{"op":"sheet","formulas":[{"as":"a","reduce":1}]}"#,
            "/pipe/0/formulas/0/reduce",
        ),
        (
            r#"{"op":"sheet","formulas":[{"as":"a","expr":"1"}],"onError":1}"#,
            "/pipe/0/onError",
        ),
        (
            r#"{"op":"sheet","formulas":[{"as":"a","expr":"1"}],"columnBudgetBytes":"x"}"#,
            "/pipe/0/columnBudgetBytes",
        ),
        (
            r#"{"op":"transform","compute":[{"as":1,"expr":"1"}]}"#,
            "/pipe/0/compute/0/as",
        ),
        (
            r#"{"op":"transform","compute":[{"as":"a","expr":1}]}"#,
            "/pipe/0/compute/0/expr",
        ),
        (
            r#"{"op":"transform","compute":[{"as":"a","from":1}]}"#,
            "/pipe/0/compute/0/from",
        ),
        (
            r#"{"op":"transform","compute":[{"as":"a","expr":"1"}],"drop":1}"#,
            "/pipe/0/drop",
        ),
        (
            r#"{"op":"transform","compute":[{"as":"a","expr":"1"}],"replace":1}"#,
            "/pipe/0/replace",
        ),
        (
            r#"{"op":"cast","casts":[{"field":1,"to":"string"}]}"#,
            "/pipe/0/casts/0/field",
        ),
        (
            r#"{"op":"cast","casts":[{"field":"a","to":1}]}"#,
            "/pipe/0/casts/0/to",
        ),
        (
            r#"{"op":"cast","casts":[{"field":"a","to":"string","onError":1}]}"#,
            "/pipe/0/casts/0/onError",
        ),
        (r#"{"op":"fillNulls","columns":1}"#, "/pipe/0/columns"),
        (r#"{"op":"fillNulls","method":1}"#, "/pipe/0/method"),
        (
            r#"{"op":"fillNulls","value":{"$text":1}}"#,
            "/pipe/0/value/$text",
        ),
        (
            r#"{"op":"fillNulls","partitionBy":1}"#,
            "/pipe/0/partitionBy",
        ),
        (r#"{"op":"fillNulls","orderBy":1}"#, "/pipe/0/orderBy"),
    ]);
}

#[test]
fn doc_read_pivot_dedupe_sample_gapfill_and_window_err_paths() {
    assert_pipe_bad(&[
        (
            r#"{"op":"pivot","rowKeys":1,"columnKey":"k","valueField":"v"}"#,
            "/pipe/0/rowKeys",
        ),
        (
            r#"{"op":"pivot","columnKey":1,"valueField":"v"}"#,
            "/pipe/0/columnKey",
        ),
        (
            r#"{"op":"pivot","columnKey":"k","valueField":1}"#,
            "/pipe/0/valueField",
        ),
        (
            r#"{"op":"pivot","columnKey":"k","valueField":"v","aggregate":1}"#,
            "/pipe/0/aggregate",
        ),
        (
            r#"{"op":"pivot","columnKey":"k","valueField":"v","fillValue":{"$text":1}}"#,
            "/pipe/0/fillValue/$text",
        ),
        (
            r#"{"op":"pivot","columnKey":"k","valueField":"v","prefix":1}"#,
            "/pipe/0/prefix",
        ),
        (r#"{"op":"dedupe","by":1}"#, "/pipe/0/by"),
        (r#"{"op":"dedupe","by":["a"],"keep":1}"#, "/pipe/0/keep"),
        (
            r#"{"op":"dedupe","by":["a"],"orderBy":1}"#,
            "/pipe/0/orderBy",
        ),
        (r#"{"op":"sample","n":"bad"}"#, "/pipe/0/n"),
        (r#"{"op":"sample","ratio":"bad"}"#, "/pipe/0/ratio"),
        (r#"{"op":"sample","n":5,"seed":"bad"}"#, "/pipe/0/seed"),
        (r#"{"op":"sample","n":5,"method":1}"#, "/pipe/0/method"),
        (r#"{"op":"assert","expr":1}"#, "/pipe/0/expr"),
        (
            r#"{"op":"assert","expr":"a > 0","scope":1}"#,
            "/pipe/0/scope",
        ),
        (
            r#"{"op":"assert","expr":"a > 0","message":1}"#,
            "/pipe/0/message",
        ),
        (
            r#"{"op":"gapfill","field":1,"interval":"1h"}"#,
            "/pipe/0/field",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":1}"#,
            "/pipe/0/interval",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","start":1}"#,
            "/pipe/0/start",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","end":1}"#,
            "/pipe/0/end",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","to":1}"#,
            "/pipe/0/to",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","method":1}"#,
            "/pipe/0/method",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","value":{"$text":1}}"#,
            "/pipe/0/value/$text",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","groupBy":1}"#,
            "/pipe/0/groupBy",
        ),
        (
            r#"{"op":"gapfill","field":"ts","interval":"1h","carry":1}"#,
            "/pipe/0/carry",
        ),
        (r#"{"op":"window","fn":1,"as":"w"}"#, "/pipe/0/fn"),
        (r#"{"op":"window","fn":"LAG","as":1}"#, "/pipe/0/as"),
        (
            r#"{"op":"window","fn":"LAG","as":"w","field":1}"#,
            "/pipe/0/field",
        ),
        (
            r#"{"op":"window","fn":"LAG","as":"w","default":{"$text":1}}"#,
            "/pipe/0/default/$text",
        ),
        (
            r#"{"op":"window","fn":"LAG","as":"w","partitionBy":1}"#,
            "/pipe/0/partitionBy",
        ),
        (
            r#"{"op":"window","fn":"LAG","as":"w","orderBy":1}"#,
            "/pipe/0/orderBy",
        ),
    ]);
}

#[test]
fn doc_read_join_call_near_walk_and_write_err_paths() {
    assert_pipe_bad(&[
        (
            r#"{"op":"lookup","dataset":1,"on":{"left":"a","right":"b"}}"#,
            "/pipe/0/dataset",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"mode":1}"#,
            "/pipe/0/mode",
        ),
        (
            r#"{"op":"lookup","dataset":"u","on":{"left":"a","right":"b"},"cacheTtlMs":"x"}"#,
            "/pipe/0/cacheTtlMs",
        ),
        (
            r#"{"op":"join","type":1,"dataset":"u","on":{"left":"a","right":"b"}}"#,
            "/pipe/0/type",
        ),
        (
            r#"{"op":"join","type":"inner","dataset":1,"on":{"left":"a","right":"b"}}"#,
            "/pipe/0/dataset",
        ),
        (
            r#"{"op":"join","type":"inner","dataset":"u","on":{"left":"a","right":"b"},"as":1}"#,
            "/pipe/0/as",
        ),
        (
            r#"{"op":"asofJoin","dataset":1,"leftTime":"ts"}"#,
            "/pipe/0/dataset",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":1}"#,
            "/pipe/0/leftTime",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":"ts","rightTime":"ts","leftKey":1}"#,
            "/pipe/0/leftKey",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":"ts","rightTime":"ts","rightKey":1}"#,
            "/pipe/0/rightKey",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":"ts","rightTime":"ts","direction":1}"#,
            "/pipe/0/direction",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":"ts","rightTime":"ts","tolerance":1}"#,
            "/pipe/0/tolerance",
        ),
        (
            r#"{"op":"asofJoin","dataset":"u","leftTime":"ts","rightTime":"ts","as":1}"#,
            "/pipe/0/as",
        ),
    ]);
}

#[test]
fn doc_read_call_near_walk_and_write_err_paths() {
    assert_pipe_bad(&[
        (r#"{"op":"callFunction","name":1}"#, "/pipe/0/name"),
        (r#"{"op":"callFunction","name":"f","as":1}"#, "/pipe/0/as"),
        (
            r#"{"op":"callFunction","name":"f","mode":1}"#,
            "/pipe/0/mode",
        ),
        (
            r#"{"op":"callFunction","name":"f","pure":1}"#,
            "/pipe/0/pure",
        ),
        (
            r#"{"op":"callFunction","name":"f","literalArgs":1}"#,
            "/pipe/0/literalArgs",
        ),
        (
            r#"{"op":"callFunction","name":"f","args":{"x":{"$param":1}}}"#,
            "/pipe/0/args/x/$param",
        ),
        (
            r#"{"op":"callFunction","name":"f","args":{"x":{"$text":1}}}"#,
            "/pipe/0/args/x/$text",
        ),
        (r#"{"op":"near","field":1,"to":"$v"}"#, "/pipe/0/field"),
        (r#"{"op":"near","field":"v","to":["bad"]}"#, "/pipe/0/to/0"),
        (
            r#"{"op":"near","field":"v","to":{"$text":1}}"#,
            "/pipe/0/to/$text",
        ),
        (
            r#"{"op":"near","field":"v","to":{"lat":"x","lon":1.0}}"#,
            "/pipe/0/to/lat",
        ),
        (
            r#"{"op":"near","field":"v","to":{"lat":1.0,"lon":"x"}}"#,
            "/pipe/0/to/lon",
        ),
        (
            r#"{"op":"near","field":"v","to":"$v","as":1}"#,
            "/pipe/0/as",
        ),
        (
            r#"{"op":"walk","start":{"table":1,"ids":["a"]},"links":["e"]}"#,
            "/pipe/0/start/table",
        ),
        (
            r#"{"op":"walk","start":{"table":"n","ids":[{"$text":1}]},"links":["e"]}"#,
            "/pipe/0/start/ids/0/$text",
        ),
    ]);
    assert_err_cases(&[
        (
            r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set","set":{"a":{"expr":1}}}]}"#,
            ErrorKind::BadShape,
            "/pipe/0/set/a/expr",
        ),
        (
            r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set","set":{"a":{"$text":1}}}]}"#,
            ErrorKind::BadShape,
            "/pipe/0/set/a/$text",
        ),
        (
            r#"{"mode":"pipe","write":"update","from":"t","pipe":[{"op":"set","set":{"a":{"$param":1}}}]}"#,
            ErrorKind::BadShape,
            "/pipe/0/set/a",
        ),
        (
            r#"{"mode":"pipe","write":"insert","from":"t","pipe":[{"op":"rows","rows":[1]}]}"#,
            ErrorKind::BadShape,
            "/pipe/0/rows/0",
        ),
    ]);
}

#[test]
fn classic_join_alias_does_not_clobber_expr_or_flattened_base_column() {
    let expr_case = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "sources", "alias": "s", "type": "left", "on": {"left": "source_id", "right": "id"}}],
            "select": ["s.label", {"expr": "upper(label)", "as": "base_upper"}]
        }"#,
    )
    .expect("classic select with expr referencing base label should parse");
    assert!(
        !expr_case
            .plan
            .pipe
            .iter()
            .any(|s| matches!(&s.step, Step::Rename { .. })),
        "must not emit Step::Rename when expr references bare label: {:?}",
        expr_case.plan.pipe
    );
    assert!(
        matches!(
            &expr_case.plan.pipe[2].step,
            Step::Project {
                spec: ProjectSpec::Select(items),
            } if items.len() == 2
                && matches!(&items[0], SelectItem::Field { field, alias: Some(a) } if field == "s_label" && a == "label")
                && matches!(&items[1], SelectItem::Expr { expr, alias } if expr.source == "upper(label)" && alias == "base_upper")
        ),
        "unexpected pipe for expr case: {:?}",
        expr_case.plan.pipe
    );

    let flat_case = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "sources", "alias": "s", "type": "left", "on": {"left": "source_id", "right": "id"}}],
            "select": ["s.label", "s_label"]
        }"#,
    )
    .expect("classic select with aliased and flattened column should parse");
    assert!(
        !flat_case
            .plan
            .pipe
            .iter()
            .any(|s| matches!(&s.step, Step::Rename { .. })),
        "must not emit Step::Rename when flattened s_label is also selected: {:?}",
        flat_case.plan.pipe
    );
    assert!(
        matches!(
            &flat_case.plan.pipe[2].step,
            Step::Project {
                spec: ProjectSpec::Select(items),
            } if items.len() == 2
                && matches!(&items[0], SelectItem::Field { field, alias: Some(a) } if field == "s_label" && a == "label")
                && matches!(&items[1], SelectItem::Field { field, alias: None } if field == "s_label")
        ),
        "unexpected pipe for flattened case: {:?}",
        flat_case.plan.pipe
    );
}

#[test]
fn yaml_mapping_under_scalar_sequence_item_rejected() {
    let input = "mode: pipe\nfrom: asset\nparameters:\n  items:\n    - 1\n      b: 2\npipe: []\n";
    assert_has_err(read_y(input), ErrorKind::BadDocument);
}

#[test]
fn yaml_space_then_tab_after_seq_dash_rejected() {
    let input = "mode: pipe\nfrom: asset\npipe:\n  - \top: tap\n";
    assert_has_err(read_y(input), ErrorKind::BadDocument);
}

#[test]
fn doc_write_literal_args_and_schema_reference_markdown() {
    let plan = base_plan(vec![stage(Step::CallFunction {
        name: "f".to_string(),
        args: vec![(
            "k".to_string(),
            CallArg::Literal(Literal::Text("$id".to_string())),
        )],
        alias: None,
        mode: CallMode::PerRow,
        pure: false,
        literal_args: true,
    })]);
    let json = write_json(&plan).expect("write_json with literal_args");
    assert!(
        json.contains(r#""args":{"k":"$id"}"#),
        "literal_args text must not be wrapped: {json}"
    );
    assert!(!json.contains("$text"), "unexpected $text wrapper: {json}");
    let roundtrip = read_j(&json).expect("round-trip literal_args JSON");
    assert!(matches!(
        &roundtrip.plan.pipe[0].step,
        Step::CallFunction {
            args,
            literal_args: true,
            ..
        } if matches!(args.as_slice(), [(k, CallArg::Literal(Literal::Text(v)))] if k == "k" && v == "$id")
    ));

    let md = dql_lang::step_reference_markdown();
    assert!(
        md.contains(
            "## `filter`\n\n- Aliases: `where`\n- Required keys: `where`\n- Optional keys: none\n"
        ),
        "filter spec mismatch in markdown"
    );
    assert!(
        md.contains("## `set`\n\n- Aliases: none\n- Required keys: `set`\n- Optional keys: none\n"),
        "set spec mismatch in markdown"
    );
    assert!(
        md.contains(
            "## `project`\n\n- Aliases: `select`\n- Required keys: none\n- Optional keys: `select`, `drop`\n"
        ),
        "project spec mismatch in markdown"
    );
}

#[test]
fn classic_limit_boundary_and_alias_token_rewriting() {
    let zero_limit = read_j(r#"{"from":"t","limit":0}"#).expect("limit 0 is valid");
    assert!(matches!(
        &zero_limit.plan.pipe[0].step,
        Step::Limit {
            n: ParamOr::Value(0),
        }
    ));
    assert_first_err(read_j(r#"{"from":"t","limit":-1}"#), ErrorKind::BadValue);

    let expr_doc = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "computed": [
                {"name": "c1", "expr": "\"a\\é\" + u.x"},
                {"name": "c2", "expr": "\"a\" + u.x"},
                {"name": "c3", "expr": "foo.u.bar + xu.baz"}
            ],
            "groupBy": ["u.", "other.flag"],
            "aggregate": [{"fn": "COUNT", "as": "c"}],
            "orderBy": [{"field": "other.flag"}, {"field": "u."}]
        }"#,
    )
    .expect("classic expression and field alias edge cases");
    assert!(matches!(
        &expr_doc.plan.pipe[1].step,
        Step::Compute { target, source: ComputeSource::Expr(e) }
            if target == "c1" && e.source == "\"a\\é\" + u_x"
    ));
    assert!(matches!(
        &expr_doc.plan.pipe[2].step,
        Step::Compute { target, source: ComputeSource::Expr(e) }
            if target == "c2" && e.source == "\"a\" + u_x"
    ));
    assert!(matches!(
        &expr_doc.plan.pipe[3].step,
        Step::Compute { target, source: ComputeSource::Expr(e) }
            if target == "c3" && e.source == "foo.u.bar + xu.baz"
    ));
    assert!(matches!(
        &expr_doc.plan.pipe[4].step,
        Step::Aggregate { keys, .. } if keys == &["u.", "other.flag"]
    ));
    assert!(matches!(
        &expr_doc.plan.pipe[5].step,
        Step::Sort { by }
            if matches!(&by[0].target, OrderTarget::Field(f) if f == "other.flag")
                && matches!(&by[1].target, OrderTarget::Field(f) if f == "u.")
    ));

    let nested_join_ref = read_j(
        r#"{
            "from": "orders",
            "join": [
                {"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}},
                {"dataset": "vendors", "alias": "v", "type": "left", "on": {"left": "vendor_id", "right": "id"}}
            ],
            "select": ["v.u.x", "u.x"]
        }"#,
    )
    .expect("nested dotted join refs should rename both");
    assert!(
        matches!(&nested_join_ref.plan.pipe[3].step, Step::Rename { map } if map == &[
            ("v_u.x".to_string(), "u.x".to_string()),
            ("u_x".to_string(), "x".to_string()),
        ]),
        "unexpected pipe for nested_join_ref: {:?}",
        nested_join_ref.plan.pipe
    );

    let non_join_dotted = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "select": ["u.a.b", "a.b"]
        }"#,
    )
    .expect("non-join dotted field must reserve col name");
    assert!(
        !non_join_dotted
            .plan
            .pipe
            .iter()
            .any(|s| matches!(&s.step, Step::Rename { .. })),
        "must not emit Rename when dotted base field reserves target: {:?}",
        non_join_dotted.plan.pipe
    );
}

#[test]
fn json_codec_scalar_control_chars_and_deep_drop() {
    for bad in [r#"{"a":truX}"#, r#"{"a":falXe}"#, r#"{"a":nulX}"#] {
        assert_first_err(read_j(bad), ErrorKind::BadDocument);
    }
    assert_first_err(read_j(r#"{"a":+1}"#), ErrorKind::BadNumber);
    assert_first_err(read_j(r#"{"a":.5}"#), ErrorKind::BadNumber);

    let mut plan = base_plan(Vec::new());
    plan.given
        .insert("sp".to_string(), Literal::Text("a b\x1fc".to_string()));
    let json = write_json(&plan).expect("write_json with space and 0x1f");
    assert!(
        json.contains(r#""sp":"a b\u001fc""#),
        "space must stay raw and 0x1f must escape: {json}"
    );
    assert!(
        !json.contains(r"\u0020"),
        "space must not be escaped: {json}"
    );

    // Verify iterative Drop handles deep nesting without overflowing a 1 MiB stack.
    let depth = 20_000usize;
    let deep = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            let limits = DocLimits {
                max_bytes: 100_000,
                max_yaml_expanded_bytes: 100_000,
                max_doc_depth: depth + 1,
            };
            assert_first_err(
                read_json(&deep, &limits, UnknownKeyPolicy::Error),
                ErrorKind::BadShape,
            );
        })
        .expect("spawn deep drop thread");
    handle
        .join()
        .expect("deep DocValue drop must not overflow stack");
}

#[test]
fn doc_read_test_ops_exact_variants() {
    let doc = read_j(
        r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"and":[
            {"field":"a","op":"==","value":1},
            {"field":"a","op":"!=","value":2},
            {"field":"a","op":">","value":3},
            {"field":"a","op":">=","value":4},
            {"field":"a","op":"<","value":5},
            {"field":"a","op":"<=","value":6},
            {"field":"s","op":"starts_with","value":"p"},
            {"field":"s","op":"ends_with","value":"q"},
            {"field":"s","op":"contains","value":"r"},
            {"field":"s","op":"istarts_with","value":"s"},
            {"field":"s","op":"iends_with","value":"t"},
            {"field":"s","op":"icontains","value":"u"},
            {"field":"s","op":"like","value":"v%"},
            {"field":"s","op":"not_like","value":"w%"},
            {"field":"s","op":"ilike","value":"x%"},
            {"field":"s","op":"not_ilike","value":"y%"}
        ]}}]}"#,
    )
    .expect("all 16 test operators should parse");
    let Step::Filter {
        filter: Condition::And(children),
    } = &doc.plan.pipe[0].step
    else {
        panic!("expected filter with and condition");
    };
    let cmp_ops: Vec<CompareOp> = children[..6]
        .iter()
        .map(|c| match c {
            Condition::Test {
                op: TestOp::Compare(op, _),
                ..
            } => *op,
            other => panic!("expected compare test, got {other:?}"),
        })
        .collect();
    assert_eq!(
        cmp_ops,
        vec![
            CompareOp::Eq,
            CompareOp::Ne,
            CompareOp::Gt,
            CompareOp::Ge,
            CompareOp::Lt,
            CompareOp::Le,
        ]
    );
    let text_ops: Vec<TextOp> = children[6..]
        .iter()
        .map(|c| match c {
            Condition::Test {
                op: TestOp::Text(op, _),
                ..
            } => *op,
            other => panic!("expected text test, got {other:?}"),
        })
        .collect();
    assert_eq!(
        text_ops,
        vec![
            TextOp::StartsWith,
            TextOp::EndsWith,
            TextOp::Contains,
            TextOp::IStartsWith,
            TextOp::IEndsWith,
            TextOp::IContains,
            TextOp::Like,
            TextOp::NotLike,
            TextOp::ILike,
            TextOp::NotILike,
        ]
    );
}

#[test]
fn doc_read_depth_wrapper_context_and_ident_boundaries() {
    // parse_param_or_str must reject extra keys and wrong wrapper key.
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"timeBucket","field":"ts","interval":{"$text":"1h","extra":1},"as":"b"}]}"#,
        ),
        ErrorKind::BadShape,
    );
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"timeBucket","field":"ts","interval":{"other":"1h"},"as":"b"}]}"#,
        ),
        ErrorKind::BadShape,
    );

    // Condition depth: 63 nested `not` gives depth 64 (valid); 64 nested `not` or `and` gives 65 (TooDeep).
    let mut not63 = r#"{"expr":"true"}"#.to_string();
    for _ in 0..63 {
        not63 = format!(r#"{{"not":{not63}}}"#);
    }
    assert!(
        read_j(&format!(
            r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{not63}}}]}}"#
        ))
        .is_ok(),
        "condition depth 64 must pass"
    );
    let not64 = format!(r#"{{"not":{not63}}}"#);
    assert_first_err(
        read_j(&format!(
            r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{not64}}}]}}"#
        )),
        ErrorKind::TooDeep,
    );
    let mut and64 = r#"{"expr":"true"}"#.to_string();
    for _ in 0..64 {
        and64 = format!(r#"{{"and":[{and64}]}}"#);
    }
    assert_first_err(
        read_j(&format!(
            r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{and64}}}]}}"#
        )),
        ErrorKind::TooDeep,
    );

    // Mixed condition forms must fail with BadShape even when unknown keys are ignored.
    for cond in [
        r#"{"field":"a","expr":"true"}"#,
        r#"{"field":"a","op":"==","expr":"true"}"#,
    ] {
        let input =
            format!(r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{cond}}}]}}"#);
        assert_first_err(
            read_json(&input, &DocLimits::CRATE, UnknownKeyPolicy::Warn),
            ErrorKind::BadShape,
        );
    }

    // Top-level compound step context must persist into nested pipe errors.
    let nested_err = read_j(
        r#"{"mode":"pipe","from":"t","pipe":[{"op":"merge","id":"m1","sources":[{"pipe":[{"op":"bogus"}]}]}]}"#,
    )
    .expect_err("nested bogus step should fail");
    assert_eq!(nested_err[0].kind, ErrorKind::UnknownStep);
    assert_eq!(nested_err[0].step, Some(0));
    assert_eq!(nested_err[0].step_id.as_deref(), Some("m1"));
}

#[test]
fn doc_read_pipe_depth_window_offset_and_ident_boundaries() {
    // Pipe depth boundaries for merge (8 valid, 9 TooDeep), except (left/right), and branch (then/else).
    let mut merge8 = r#"[{"op":"limit","n":1}]"#.to_string();
    for _ in 0..8 {
        merge8 = format!(r#"[{{"op":"merge","sources":[{{"pipe":{merge8}}}]}}]"#);
    }
    assert!(
        read_j(&format!(r#"{{"mode":"pipe","from":"t","pipe":{merge8}}}"#)).is_ok(),
        "pipe depth 8 must pass"
    );
    let mut except_left = r#"[{"op":"limit","n":1}]"#.to_string();
    let mut except_right = r#"[{"op":"limit","n":1}]"#.to_string();
    let mut branch_then = r#"[{"op":"limit","n":1}]"#.to_string();
    let mut branch_else = r#"[{"op":"limit","n":1}]"#.to_string();
    for _ in 0..9 {
        except_left =
            format!(r#"[{{"op":"except","left":{{"pipe":{except_left}}},"right":{{"pipe":[]}}}}]"#);
        except_right = format!(
            r#"[{{"op":"except","left":{{"pipe":[]}},"right":{{"pipe":{except_right}}}}}]"#
        );
        branch_then = format!(r#"[{{"op":"branch","when":"true","then":{branch_then}}}]"#);
        branch_else = format!(
            r#"[{{"op":"branch","when":"true","then":[{{"op":"limit","n":1}}],"else":{branch_else}}}]"#
        );
    }
    for deep_pipe in [except_left, except_right, branch_then, branch_else] {
        assert_first_err(
            read_j(&format!(
                r#"{{"mode":"pipe","from":"t","pipe":{deep_pipe}}}"#
            )),
            ErrorKind::TooDeep,
        );
    }

    // Window offset boundary: 1 valid, 0 invalid.
    let win_ok =
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"window","fn":"LAG","field":"x","offset":1,"as":"p"}]}"#)
            .expect("window offset 1 is valid");
    assert!(matches!(
        &win_ok.plan.pipe[0].step,
        Step::Window {
            offset: Some(ParamOr::Value(1)),
            ..
        }
    ));
    assert_first_err(
        read_j(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"window","fn":"LAG","field":"x","offset":0,"as":"p"}]}"#,
        ),
        ErrorKind::BadValue,
    );

    // Stage id ident boundary: leading underscore valid, leading digit rejected.
    let under_id = read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","id":"_a1","n":1}]}"#)
        .expect("underscore-prefixed stage id is valid");
    assert_eq!(under_id.plan.pipe[0].id.as_deref(), Some("_a1"));
    assert_first_err(
        read_j(r#"{"mode":"pipe","from":"t","pipe":[{"op":"limit","id":"1a","n":1}]}"#),
        ErrorKind::BadShape,
    );
}

#[test]
fn yaml_codec_scan_doc_markers_and_comments() {
    // starts_quoted must reject apostrophes inside plain words.
    let apos = read_y("mode: pipe\nfrom: t\nparameters:\n  a: it's\n  b: 1\npipe: []\n")
        .expect("apostrophe inside plain word");
    assert_eq!(
        apos.plan.given.get("a"),
        Some(&Literal::Text("it's".to_string()))
    );
    assert_eq!(apos.plan.given.get("b"), Some(&Literal::Int(1)));

    // Multiline single-quoted with '' and double-quoted with \" and leading \".
    let quotes = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  s: 'a''b\n    c'\n  d: \"a\\\"b\n    c\"\n  e: \"a\n\\\"b\"\npipe: []\n",
    )
    .expect("multiline quotes with escapes");
    assert_eq!(
        quotes.plan.given.get("s"),
        Some(&Literal::Text("a'b c".to_string()))
    );
    assert_eq!(
        quotes.plan.given.get("d"),
        Some(&Literal::Text("a\"b c".to_string()))
    );
    assert_eq!(
        quotes.plan.given.get("e"),
        Some(&Literal::Text("a \"b".to_string()))
    );

    // Flow comments: comment with unmatched [, unspaced # in token, column-0 comment in flow.
    let flow_cmt = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  a: [1 # [unmatched\n    , 2]\n  b: [x#y]\n  c: [\n# [col0\n    3]\npipe: []\n",
    )
    .expect("flow comments edge cases");
    assert_eq!(
        flow_cmt.plan.given.get("a"),
        Some(&Literal::List(vec![Literal::Int(1), Literal::Int(2)]))
    );
    assert_eq!(
        flow_cmt.plan.given.get("b"),
        Some(&Literal::List(vec![Literal::Text("x#y".to_string())]))
    );
    assert_eq!(
        flow_cmt.plan.given.get("c"),
        Some(&Literal::List(vec![Literal::Int(3)]))
    );

    // Document start markers: multi-doc rejections and inline content after spaced ---.
    assert_first_err(read_y("from: t\n---\nfrom: u\n"), ErrorKind::BadDocument);
    assert_first_err(read_y("---\n---\n"), ErrorKind::BadDocument);
    let inline_start =
        read_y("# lead\n---   mode: pipe\nfrom: t\npipe: []\n").expect("inline doc start");
    assert!(matches!(&inline_start.plan.head, Head::Source(Source::Dataset(n)) if n == "t"));

    // Leading blank line in preprocess_lines.
    let lead_blank = read_y("\nfrom: t\n").expect("leading blank line");
    assert!(matches!(&lead_blank.plan.head, Head::Source(Source::Dataset(n)) if n == "t"));

    // Block scalar indent == parent_indent comment, tab-blank line, and empty-line stripping.
    let bs = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  a: |\n    hi\n\t \n    there\n  # sibling comment\n  b: 1\n  c: |+\n   \n  d: |+\n      \npipe: []\n",
    )
    .expect("block scalar whitespace and sibling comment");
    assert_eq!(
        bs.plan.given.get("a"),
        Some(&Literal::Text("hi\n\t \nthere\n".to_string()))
    );
    assert_eq!(bs.plan.given.get("b"), Some(&Literal::Int(1)));
    assert_eq!(
        bs.plan.given.get("c"),
        Some(&Literal::Text("\n".to_string()))
    );
    assert_eq!(
        bs.plan.given.get("d"),
        Some(&Literal::Text("   \n".to_string()))
    );

    // Tab-only blank line less indented than block scalar content keeps scalar alive.
    let tab_mid =
        read_y("mode: pipe\nfrom: t\nparameters:\n  a: |\n    hi\n  \t \n    there\npipe: []\n")
            .expect("less-indented tab-blank line inside block scalar");
    assert_eq!(
        tab_mid.plan.given.get("a"),
        Some(&Literal::Text("hi\n\t \nthere\n".to_string()))
    );
}

#[test]
fn yaml_codec_block_header_detection_and_inline_comments() {
    // Quoted keys/values, escapes, anchors, colons, dashes, and pipes for header detection.
    let doc = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  'a': |\n    # c1\n  'abc'' ': |\n    # c1b\n  'x'' : |': 1\n  # after_sq\n  \"abc\\\"\": |\n    # c2\n  \"abc\\\" \": |\n    # c2b\n  qskip: w \"x: &y\" - |\n  # after_qskip\n  it's: |\n    # c3\n  anc: &h |\n    # c4\n  qanc: foo&x:' : |'\n  # after_qanc\n  nospace: x:b|\n  # after_ns\n  spaced:   |\n    # c5\n  neg_pipe: foo- |\n  # after_np\n  bad_pipe: -|\n  # after_bp\n  mid_pipe: foo|\n  # after_mp\n  seq:\n    - -   |\n        # c6\n    - |\n      # c7\n  sq_cmt: 'x'' # keep'\n  sq_drop: 'x''y' # drop\n  dq_cmt: \"x\\\" # keep\"\n  dq_drop: \"abc\\\"d\" # drop\npipe: []\n",
    )
    .expect("block scalar header detection and inline comments");
    assert_eq!(
        doc.plan.given.get("a"),
        Some(&Literal::Text("# c1\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("abc' "),
        Some(&Literal::Text("# c1b\n".to_string()))
    );
    assert_eq!(doc.plan.given.get("x' : |"), Some(&Literal::Int(1)));
    assert_eq!(
        doc.plan.given.get("abc\""),
        Some(&Literal::Text("# c2\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("abc\" "),
        Some(&Literal::Text("# c2b\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("qskip"),
        Some(&Literal::Text("w \"x: &y\" - |".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("it's"),
        Some(&Literal::Text("# c3\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("anc"),
        Some(&Literal::Text("# c4\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("qanc"),
        Some(&Literal::Text("foo&x:' : |'".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("nospace"),
        Some(&Literal::Text("x:b|".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("spaced"),
        Some(&Literal::Text("# c5\n".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("neg_pipe"),
        Some(&Literal::Text("foo- |".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("bad_pipe"),
        Some(&Literal::Text("-|".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("mid_pipe"),
        Some(&Literal::Text("foo|".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("seq"),
        Some(&Literal::List(vec![
            Literal::List(vec![Literal::Text("# c6\n".to_string())]),
            Literal::Text("# c7\n".to_string()),
        ]))
    );
    assert_eq!(
        doc.plan.given.get("sq_cmt"),
        Some(&Literal::Text("x' # keep".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("sq_drop"),
        Some(&Literal::Text("x'y".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("dq_cmt"),
        Some(&Literal::Text("x\" # keep".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("dq_drop"),
        Some(&Literal::Text("abc\"d".to_string()))
    );

    // Invalid two-char block scalar header suffixes.
    assert_first_err(read_y("a: |-0\n  hi\n"), ErrorKind::BadDocument);
    assert_first_err(read_y("a: |20\n  hi\n"), ErrorKind::BadDocument);
}

#[test]
fn yaml_codec_folding_floats_flow_and_split_mapping() {
    // Bare LF blank line folding, escaped \n before real LF, float edge cases, anchor + # comment.
    let doc = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  lf: \"a\n\n    b\"\n  en: \"a\\n\n    b\"\n  f: .5\n  nf: 1.2x\n  hash_item: [1,#x, 2]\n  anc_hash: [&x # cmt\n    1]\n  anc_ref: [1, 2, 3, &y 4, *y]\n  k 'x'' : y': 1\n  k 'y': 2\n  k \"abc\\\" : y\": 3\n  k \"z\": 4\n  k [1]: 5\n  it's: 6\npipe: []\n",
    )
    .expect("folding, floats, flow, and split mapping edge cases");
    assert_eq!(
        doc.plan.given.get("lf"),
        Some(&Literal::Text("a\nb".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("en"),
        Some(&Literal::Text("a\n b".to_string()))
    );
    assert_eq!(doc.plan.given.get("f"), Some(&Literal::Float(0.5)));
    assert_eq!(
        doc.plan.given.get("nf"),
        Some(&Literal::Text("1.2x".to_string()))
    );
    assert_eq!(
        doc.plan.given.get("hash_item"),
        Some(&Literal::List(vec![
            Literal::Int(1),
            Literal::Text("#x".to_string()),
            Literal::Int(2),
        ]))
    );
    assert_eq!(
        doc.plan.given.get("anc_hash"),
        Some(&Literal::List(vec![Literal::Text(
            "# cmt\n    1".to_string()
        )]))
    );
    assert_eq!(
        doc.plan.given.get("anc_ref"),
        Some(&Literal::List(vec![
            Literal::Int(1),
            Literal::Int(2),
            Literal::Int(3),
            Literal::Int(4),
            Literal::Int(4),
        ]))
    );
    assert_eq!(doc.plan.given.get("k 'x'' : y'"), Some(&Literal::Int(1)));
    assert_eq!(doc.plan.given.get("k 'y'"), Some(&Literal::Int(2)));
    assert_eq!(
        doc.plan.given.get("k \"abc\\\" : y\""),
        Some(&Literal::Int(3))
    );
    assert_eq!(doc.plan.given.get("k \"z\""), Some(&Literal::Int(4)));
    assert_eq!(doc.plan.given.get("k [1]"), Some(&Literal::Int(5)));
    assert_eq!(doc.plan.given.get("it's"), Some(&Literal::Int(6)));

    // Unterminated flow comment at EOF exercises skip_flow_ws loop bound.
    assert_first_err(read_y("a: [1, # cmt"), ErrorKind::BadDocument);
}

#[test]
fn yaml_codec_depth_blocks_limits_and_writer() {
    // Flow nesting depth limit with non-zero base_depth; assert empty pointer so parser (not expander) rejects.
    let d2 = DocLimits {
        max_bytes: 4096,
        max_yaml_expanded_bytes: 4096,
        max_doc_depth: 2,
    };
    let d3 = DocLimits {
        max_bytes: 4096,
        max_yaml_expanded_bytes: 4096,
        max_doc_depth: 3,
    };
    for (input, limits) in [
        ("a:\n  b: [1]\n", &d2),
        ("a:\n  b: {x: 1}\n", &d2),
        ("a:\n  b:\n    - [1]\n", &d3),
        ("a:\n  b:\n    c: [1]\n", &d3),
    ] {
        let errs = read_yaml(input, limits, UnknownKeyPolicy::Error).expect_err("expected TooDeep");
        assert_eq!(errs[0].kind, ErrorKind::TooDeep, "input: {input:?}");
        assert_eq!(
            errs[0].at,
            Some(dql_lang::Place::Pointer(String::new())),
            "TooDeep must come from block/flow parser, not expander, for {input:?}"
        );
    }

    // Nested sequence dash after scalar item rejected; seq map/anchor/indent edge cases.
    assert_first_err(
        read_y("parameters:\n  s:\n    - 1\n      - 2\n"),
        ErrorKind::BadDocument,
    );
    assert_first_err(
        read_y("mode: pipe\nfrom: t\nparameters:\n  s:\n    - &anc hi\n      sub: 1\npipe: []\n"),
        ErrorKind::BadDocument,
    );
    let blocks = read_y(
        "mode: pipe\nfrom: t\nparameters:\n  s:\n    -   a: 1\n        b: 2\n  nest:\n    - &anc - 1\n           - 2\n  null_anc:\n    - &na\n    - 2\n  bare_seq:\n  -\n    1\n  empty_map_key:\n  after_empty: 1\npipe: []\n",
    )
    .expect("block sequence and map entry edge cases");
    let mut ab = BTreeMap::new();
    ab.insert("a".to_string(), Literal::Int(1));
    ab.insert("b".to_string(), Literal::Int(2));
    assert_eq!(
        blocks.plan.given.get("s"),
        Some(&Literal::List(vec![Literal::Object(ab)]))
    );
    assert_eq!(
        blocks.plan.given.get("nest"),
        Some(&Literal::List(vec![Literal::List(vec![
            Literal::Int(1),
            Literal::Int(2),
        ])]))
    );
    assert_eq!(
        blocks.plan.given.get("null_anc"),
        Some(&Literal::List(vec![Literal::Null, Literal::Int(2)]))
    );
    assert_eq!(
        blocks.plan.given.get("bare_seq"),
        Some(&Literal::List(vec![Literal::Int(1)]))
    );
    assert_eq!(blocks.plan.given.get("empty_map_key"), Some(&Literal::Null));
    assert_eq!(blocks.plan.given.get("after_empty"), Some(&Literal::Int(1)));
}

#[test]
fn yaml_codec_exact_limits_and_writer_quoting() {
    // Exact byte and expanded-byte limits pass at limit and fail at limit - 1.
    let exact = DocLimits {
        max_bytes: 8,
        max_yaml_expanded_bytes: 13,
        max_doc_depth: 128,
    };
    assert!(read_yaml("from: t\n", &exact, UnknownKeyPolicy::Error).is_ok());
    let short_raw = DocLimits {
        max_bytes: 7,
        max_yaml_expanded_bytes: 13,
        max_doc_depth: 128,
    };
    assert_first_err(
        read_yaml("from: t\n", &short_raw, UnknownKeyPolicy::Error),
        ErrorKind::SourceTooLong,
    );
    let short_exp = DocLimits {
        max_bytes: 8,
        max_yaml_expanded_bytes: 12,
        max_doc_depth: 128,
    };
    assert_first_err(
        read_yaml("from: t\n", &short_exp, UnknownKeyPolicy::Error),
        ErrorKind::SourceTooLong,
    );

    // YAML writer quoting (empty, leading ws, trailing ws), list indentation, empty/non-empty object in list.
    let mut plan = base_plan(vec![stage(Step::Limit {
        n: ParamOr::Value(1),
    })]);
    plan.given
        .insert("empty".to_string(), Literal::Text(String::new()));
    plan.given
        .insert("lead".to_string(), Literal::Text(" a".to_string()));
    plan.given
        .insert("trail".to_string(), Literal::Text("a ".to_string()));
    let mut non_empty = BTreeMap::new();
    non_empty.insert("k".to_string(), Literal::Int(1));
    plan.given.insert(
        "objs".to_string(),
        Literal::List(vec![
            Literal::Object(BTreeMap::new()),
            Literal::Object(non_empty),
        ]),
    );
    let yaml = write_yaml(&plan).expect("write_yaml quoting and list objects");
    assert!(yaml.contains("empty: \"\"\n"), "unexpected yaml:\n{yaml}");
    assert!(yaml.contains("lead: \" a\"\n"), "unexpected yaml:\n{yaml}");
    assert!(yaml.contains("trail: \"a \"\n"), "unexpected yaml:\n{yaml}");
    assert!(yaml.contains("pipe:\n  - "), "unexpected yaml:\n{yaml}");
    assert!(
        yaml.contains("  objs:\n    - {}\n    - k: 1\n"),
        "unexpected yaml:\n{yaml}"
    );
}

#[test]
fn classic_and_doc_read_remaining_mutants() {
    // Closing quote in classic expression rewriting does not prematurely end string literals.
    let doc = read_j(
        r#"{
            "from": "orders",
            "join": [{"dataset": "users", "alias": "u", "type": "left", "on": {"left": "user_id", "right": "id"}}],
            "computed": [{"name": "c", "expr": "\"a u.x\""}]
        }"#,
    )
    .expect("classic computed expression with string literal containing join alias");
    assert!(matches!(
        &doc.plan.pipe[1].step,
        Step::Compute {
            target,
            source: ComputeSource::Expr(expr),
        } if target == "c" && expr.source == "\"a u.x\""
    ));

    // Condition object mixing `value` and `expr` must fail with BadShape even under Warn policy.
    assert_first_err(
        read_json(
            r#"{"mode":"pipe","from":"t","pipe":[{"op":"filter","where":{"value":1,"expr":"true"}}]}"#,
            &DocLimits::CRATE,
            UnknownKeyPolicy::Warn,
        ),
        ErrorKind::BadShape,
    );

    // Outer `not` (depth 2) wrapping 63 nested `and` nodes reaches depth 65 > MAX_CONDITION_DEPTH (64).
    // Raise max_doc_depth above the 131 JSON container levels so enter_condition_node enforces the limit.
    let mut nested = r#"{"expr":"true"}"#.to_string();
    for _ in 0..63 {
        nested = format!(r#"{{"and":[{nested}]}}"#);
    }
    let wrapped = format!(r#"{{"not":{nested}}}"#);
    let deep_limits = DocLimits {
        max_bytes: 1_048_576,
        max_yaml_expanded_bytes: 1_048_576,
        max_doc_depth: 256,
    };
    let deep_errs = read_json(
        &format!(r#"{{"mode":"pipe","from":"t","pipe":[{{"op":"filter","where":{wrapped}}}]}}"#),
        &deep_limits,
        UnknownKeyPolicy::Error,
    )
    .expect_err("expected condition depth error");
    assert_eq!(deep_errs[0].kind, ErrorKind::TooDeep);
    assert_eq!(
        deep_errs[0].message,
        "condition nesting depth limit exceeded"
    );
}

#[test]
fn yaml_codec_remaining_mutants() {
    // Second doc-start marker after content (doc_count == 0, started == true).
    assert_first_err(
        read_y("mode: pipe\n---\nfrom: asset\n"),
        ErrorKind::BadDocument,
    );

    // Second doc-start marker with no content before it (doc_count == 1, started == false).
    assert_first_err(
        read_y("---\n---\nmode: pipe\nfrom: asset\npipe: []\n"),
        ErrorKind::BadDocument,
    );

    // Inline doc-start marker with single-byte opening brace makes rest_start offset exact.
    let inline_open =
        read_y("--- {\nmode: pipe,\nfrom: asset,\npipe: []\n}\n").expect("inline doc start brace");
    assert_eq!(
        inline_open.plan.head,
        Head::Source(Source::Dataset("asset".to_string()))
    );

    // Quoted value ending with `|` must still be treated as a block header in preprocess_lines,
    // so an indented tab line is skipped before parse_blocks rejects the trailing `|`.
    let quoted_pipe_errs = read_y("mode: pipe\nfrom: asset\nparameters:\n  a: \"x\"|\n    \tfoo\n")
        .expect_err("trailing pipe after quoted value must fail");
    assert_eq!(quoted_pipe_errs[0].kind, ErrorKind::BadDocument);
    assert_eq!(
        quoted_pipe_errs[0].message,
        "trailing content after quoted YAML value"
    );

    // Non-separator `&` followed by `:"y: "b: |` must keep quote tracking so `# cmt` is preserved.
    let amp_key =
        read_y("mode: pipe\nfrom: asset\nparameters:\n  foo&x:\"y: \"b: |\n    # cmt\npipe: []\n")
            .expect("plain key with ampersand and quoted colon before block scalar");
    assert_eq!(
        amp_key.plan.given.get(r#"foo&x:"y: "b"#),
        Some(&Literal::Text("# cmt\n".to_string()))
    );

    // Anchor followed immediately by comma and `|` is not a block header; indented comment must drop.
    let anchor_comma =
        read_y("mode: pipe\nfrom: asset\nparameters:\n  a: &x, |\n    # cmt\n  b: 1\npipe: []\n")
            .expect("anchor before comma and pipe");
    assert_eq!(
        anchor_comma.plan.given.get("a"),
        Some(&Literal::Text(", |".to_string()))
    );
    assert_eq!(anchor_comma.plan.given.get("b"), Some(&Literal::Int(1)));

    // Plain scalars ending with `::|`, `x- |`, `x |`, and sequence item `- -|` must not open block scalars.
    let non_headers = read_y(
        "mode: pipe\nfrom: asset\nparameters:\n  c: foo::|\n    # cmt\n  d: x- |\n    # cmt\n  p: x |\n    # cmt\n  items:\n    - -|\n      # cmt\n    - 2\npipe: []\n",
    )
    .expect("non-header trailing pipe tokens");
    assert_eq!(
        non_headers.plan.given.get("c"),
        Some(&Literal::Text("foo::|".to_string()))
    );
    assert_eq!(
        non_headers.plan.given.get("d"),
        Some(&Literal::Text("x- |".to_string()))
    );
    assert_eq!(
        non_headers.plan.given.get("p"),
        Some(&Literal::Text("x |".to_string()))
    );
    assert_eq!(
        non_headers.plan.given.get("items"),
        Some(&Literal::List(vec![
            Literal::Text("-|".to_string()),
            Literal::Int(2),
        ]))
    );

    // Doubled single quote at offset >= 3 inside single-quoted scalar still strips trailing comment.
    let sq_comment =
        read_y("mode: pipe\nfrom: asset\nparameters:\n  a: 'abcd''ef' # trailing\npipe: []\n")
            .expect("single-quoted scalar with escaped quote and trailing comment");
    assert_eq!(
        sq_comment.plan.given.get("a"),
        Some(&Literal::Text("abcd'ef".to_string()))
    );
}
