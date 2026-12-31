//! Integration tests for `Plan::normalize`.

use std::collections::BTreeMap;

use dql_lang::{
    AggSpec, CompareOp, Condition, Expr, FillMethod, GapfillMethod, Head, Literal, Operand,
    OrderKey, OrderTarget, ParamDecl, ParamOr, ParamType, PivotFn, Place, Plan, PlanOptions, Point,
    ProjectSpec, SelectItem, SheetErrorMode, SheetFormula, SortDir, Source, Span, Stage, Step,
    TestOp, WalkBudget, WalkOptions, WalkSource, WalkStart, WalkStep,
};

fn place() -> Place {
    Place::Text(Span {
        line: 1,
        column: 1,
        length: 3,
        offset: 0,
    })
}

fn ptr() -> Place {
    Place::Pointer("/pipe/0".to_string())
}

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: Some(ptr()),
    }
}

fn read_plan(pipe: Vec<Stage>) -> Plan {
    Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe,
    }
}

#[test]
fn normalize_strips_places_and_folds_bare_words_without_touching_params_or_escaped_text() {
    let mut named = BTreeMap::new();
    named.insert("b".to_string(), Operand::BareWord("x".to_string()));
    named.insert("p".to_string(), Operand::Param("x".to_string()));
    named.insert(
        "esc".to_string(),
        Operand::Literal(Literal::Text("$x".to_string())),
    );

    let plan = Plan {
        params: vec![ParamDecl {
            name: "x".to_string(),
            ty: ParamType::String,
            required: false,
            default: None,
            description: Some(ParamOr::Value("desc".to_string())),
            at: Some(place()),
        }],
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Call {
            name: "fn".to_string(),
            args: vec![Operand::BareWord("arg".to_string())],
            named,
        }),
        pipe: vec![
            stage(Step::Filter {
                filter: Condition::Test {
                    field: "site".to_string(),
                    op: TestOp::Compare(CompareOp::Eq, Operand::BareWord("north".to_string())),
                    at: Some(place()),
                },
            }),
            stage(Step::Filter {
                filter: Condition::Expr(Expr {
                    source: "price > 0".to_string(),
                    at: Some(place()),
                }),
            }),
        ],
    };

    let norm = plan.normalize();
    assert_eq!(norm.params[0].at, None);
    assert_eq!(norm.pipe[0].at, None);
    assert_eq!(norm.pipe[1].at, None);

    match &norm.head {
        Head::Source(Source::Call { args, named, .. }) => {
            assert_eq!(args, &[Operand::Literal(Literal::Text("arg".to_string()))]);
            assert_eq!(
                named.get("b"),
                Some(&Operand::Literal(Literal::Text("x".to_string())))
            );
            assert_eq!(named.get("p"), Some(&Operand::Param("x".to_string())));
            assert_eq!(
                named.get("esc"),
                Some(&Operand::Literal(Literal::Text("$x".to_string())))
            );
        }
        other => panic!("unexpected head: {other:?}"),
    }

    assert_eq!(
        norm.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                field: "site".to_string(),
                op: TestOp::Compare(
                    CompareOp::Eq,
                    Operand::Literal(Literal::Text("north".to_string())),
                ),
                at: None,
            },
        }
    );
    assert_eq!(
        norm.pipe[1].step,
        Step::Filter {
            filter: Condition::Expr(Expr {
                source: "price > 0".to_string(),
                at: None,
            }),
        }
    );
}

#[test]
fn normalize_unwraps_single_child_and_and_or() {
    let leaf = Condition::Test {
        field: "a".to_string(),
        op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Int(1))),
        at: Some(place()),
    };
    let wrapped = Condition::And(vec![Condition::Or(vec![Condition::And(vec![
        leaf.clone(),
    ])])]);
    let norm = read_plan(vec![stage(Step::Filter { filter: wrapped })]).normalize();

    assert_eq!(
        norm.pipe[0].step,
        Step::Filter {
            filter: Condition::Test {
                field: "a".to_string(),
                op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Int(1))),
                at: None,
            },
        }
    );

    let multi = Condition::And(vec![Condition::Or(vec![leaf.clone()]), leaf.clone()]);
    let norm_multi = read_plan(vec![stage(Step::Filter { filter: multi })]).normalize();
    assert_eq!(
        norm_multi.pipe[0].step,
        Step::Filter {
            filter: Condition::And(vec![
                Condition::Test {
                    field: "a".to_string(),
                    op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Int(1))),
                    at: None,
                },
                Condition::Test {
                    field: "a".to_string(),
                    op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Int(1))),
                    at: None,
                },
            ]),
        }
    );
}

#[test]
fn normalize_project_and_rename() {
    let plan = read_plan(vec![
        stage(Step::Project {
            spec: ProjectSpec::Select(vec![SelectItem::All {
                alias: Some("ignored".to_string()),
            }]),
        }),
        stage(Step::Project {
            spec: ProjectSpec::Select(vec![]),
        }),
        stage(Step::Rename {
            map: vec![
                ("z".to_string(), "c".to_string()),
                ("a".to_string(), "b".to_string()),
                ("m".to_string(), "a".to_string()),
            ],
        }),
    ]);

    let norm = plan.normalize();
    assert_eq!(
        norm.pipe[0].step,
        Step::Project {
            spec: ProjectSpec::Select(vec![SelectItem::All { alias: None }]),
        }
    );
    assert_eq!(
        norm.pipe[1].step,
        Step::Project {
            spec: ProjectSpec::Select(vec![SelectItem::All { alias: None }]),
        }
    );
    assert_eq!(
        norm.pipe[2].step,
        Step::Rename {
            map: vec![
                ("a".to_string(), "b".to_string()),
                ("m".to_string(), "a".to_string()),
                ("z".to_string(), "c".to_string()),
            ],
        }
    );
}

#[test]
fn normalize_aggregate_and_window_casing_and_star_field() {
    let plan = read_plan(vec![
        stage(Step::Aggregate {
            keys: vec![],
            aggs: vec![
                AggSpec {
                    func: "count".to_string(),
                    field: None,
                    expr: None,
                    args: vec![],
                    target: "n".to_string(),
                },
                AggSpec {
                    func: "sumif".to_string(),
                    field: None,
                    expr: Some(Expr {
                        source: "price > 0".to_string(),
                        at: Some(place()),
                    }),
                    args: vec![Operand::BareWord("x".to_string())],
                    target: "s".to_string(),
                },
            ],
        }),
        stage(Step::Window {
            func: "LAG".to_string(),
            field: Some("price".to_string()),
            offset: Some(ParamOr::Value(1)),
            default: Some(Operand::Literal(Literal::Null)),
            partition_by: vec![],
            order_by: vec![OrderKey {
                target: OrderTarget::Field("id".to_string()),
                dir: SortDir::Asc,
                nulls: None,
            }],
            target: "prev".to_string(),
        }),
        stage(Step::Window {
            func: "LEAD".to_string(),
            field: Some("price".to_string()),
            offset: Some(ParamOr::Value(1)),
            default: Some(Operand::Literal(Literal::Int(0))),
            partition_by: vec![],
            order_by: vec![],
            target: "next".to_string(),
        }),
    ]);

    let norm = plan.normalize();
    match &norm.pipe[0].step {
        Step::Aggregate { aggs, .. } => {
            assert_eq!(aggs[0].func, "COUNT");
            assert_eq!(aggs[0].field.as_deref(), Some("*"));
            assert_eq!(aggs[1].func, "SUMIF");
            assert_eq!(aggs[1].field, None);
            assert_eq!(
                aggs[1].expr.as_ref().and_then(|expr| expr.at.as_ref()),
                None
            );
            assert_eq!(
                aggs[1].args,
                vec![Operand::Literal(Literal::Text("x".to_string()))]
            );
        }
        other => panic!("unexpected step: {other:?}"),
    }

    match &norm.pipe[1].step {
        Step::Window { func, default, .. } => {
            assert_eq!(func, "lag");
            assert_eq!(*default, None);
        }
        other => panic!("unexpected step: {other:?}"),
    }

    match &norm.pipe[2].step {
        Step::Window { func, default, .. } => {
            assert_eq!(func, "lead");
            assert_eq!(*default, Some(Operand::Literal(Literal::Int(0))));
        }
        other => panic!("unexpected step: {other:?}"),
    }
}

#[test]
fn normalize_gapfill_and_fill_nulls() {
    let plan = read_plan(vec![
        stage(Step::Gapfill {
            field: "t".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: None,
            to: Some(ParamOr::Value("2026-01-02T00:00:00Z".to_string())),
            method: Some(GapfillMethod::Value),
            value: None,
            group_by: vec![],
            carry: vec![],
        }),
        stage(Step::Gapfill {
            field: "t".to_string(),
            interval: ParamOr::Value("1h".to_string()),
            start: None,
            end: Some(ParamOr::Value("2026-01-03T00:00:00Z".to_string())),
            to: Some(ParamOr::Value("2026-01-02T00:00:00Z".to_string())),
            method: Some(GapfillMethod::Zero),
            value: Some(Operand::Literal(Literal::Int(99))),
            group_by: vec![],
            carry: vec![],
        }),
        stage(Step::FillNulls {
            columns: vec!["price".to_string()],
            method: FillMethod::Value,
            value: None,
            partition_by: vec![],
            order_by: vec![],
        }),
    ]);

    let norm = plan.normalize();
    match &norm.pipe[0].step {
        Step::Gapfill { end, to, value, .. } => {
            assert_eq!(
                *end,
                Some(ParamOr::Value("2026-01-02T00:00:00Z".to_string()))
            );
            assert_eq!(*to, None);
            assert_eq!(*value, Some(Operand::Literal(Literal::Null)));
        }
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[1].step {
        Step::Gapfill { end, to, value, .. } => {
            assert_eq!(
                *end,
                Some(ParamOr::Value("2026-01-03T00:00:00Z".to_string()))
            );
            assert_eq!(*to, None);
            assert_eq!(*value, None);
        }
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[2].step {
        Step::FillNulls { value, .. } => {
            assert_eq!(*value, Some(Operand::Literal(Literal::Null)));
        }
        other => panic!("unexpected step: {other:?}"),
    }
}

#[test]
fn normalize_pivot_sheet_and_unnest_object() {
    let plan = read_plan(vec![
        stage(Step::Pivot {
            row_keys: vec!["site".to_string()],
            column_key: "month".to_string(),
            value_field: "price".to_string(),
            aggregate: PivotFn::Sum,
            fill_value: Some(Operand::Literal(Literal::Null)),
            prefix: Some(String::new()),
        }),
        stage(Step::Pivot {
            row_keys: vec!["site".to_string()],
            column_key: "month".to_string(),
            value_field: "price".to_string(),
            aggregate: PivotFn::Sum,
            fill_value: Some(Operand::Literal(Literal::Int(0))),
            prefix: Some("m_".to_string()),
        }),
        stage(Step::UnnestObject {
            field: "meta".to_string(),
            prefix: Some(String::new()),
            drop: false,
        }),
        stage(Step::UnnestObject {
            field: "meta".to_string(),
            prefix: Some("o_".to_string()),
            drop: true,
        }),
        stage(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "x".to_string(),
                reduce: false,
                expr: Expr {
                    source: "1".to_string(),
                    at: Some(place()),
                },
            }],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: Some(ParamOr::Value(0)),
        }),
        stage(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "y".to_string(),
                reduce: false,
                expr: Expr {
                    source: "2".to_string(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: Some(ParamOr::Value(4096)),
        }),
    ]);

    let norm = plan.normalize();
    match &norm.pipe[0].step {
        Step::Pivot {
            fill_value, prefix, ..
        } => {
            assert_eq!(*fill_value, None);
            assert_eq!(*prefix, None);
        }
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[1].step {
        Step::Pivot {
            fill_value, prefix, ..
        } => {
            assert_eq!(*fill_value, Some(Operand::Literal(Literal::Int(0))));
            assert_eq!(prefix.as_deref(), Some("m_"));
        }
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[2].step {
        Step::UnnestObject { prefix, .. } => assert_eq!(*prefix, None),
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[3].step {
        Step::UnnestObject { prefix, .. } => assert_eq!(prefix.as_deref(), Some("o_")),
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[4].step {
        Step::Sheet {
            column_budget_bytes,
            formulas,
            ..
        } => {
            assert_eq!(*column_budget_bytes, None);
            assert_eq!(formulas[0].expr.at, None);
        }
        other => panic!("unexpected step: {other:?}"),
    }
    match &norm.pipe[5].step {
        Step::Sheet {
            column_budget_bytes,
            ..
        } => {
            assert_eq!(*column_budget_bytes, Some(ParamOr::Value(4096)));
        }
        other => panic!("unexpected step: {other:?}"),
    }
}

#[test]
fn normalize_is_idempotent_across_nested_pipes_and_walk_operands() {
    let plan = Plan {
        params: vec![],
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Walk(WalkSource {
            table: "asset".to_string(),
            start: vec![Operand::BareWord("a1".to_string())],
            options: WalkOptions {
                links: vec!["part_of".to_string()],
                direction: None,
                to: None,
                depth_from: None,
                depth: Some(ParamOr::Value(2)),
                rule: None,
                path: false,
                budget: Some(WalkBudget {
                    rows: None,
                    bytes: None,
                    ms: None,
                }),
                alias: None,
            },
        })),
        pipe: vec![
            stage(Step::Walk(WalkStep {
                start: Some(WalkStart {
                    table: "folder".to_string(),
                    ids: vec![Operand::BareWord("f1".to_string())],
                }),
                options: WalkOptions {
                    links: vec!["contains".to_string()],
                    direction: None,
                    to: None,
                    depth_from: None,
                    depth: None,
                    rule: None,
                    path: false,
                    budget: None,
                    alias: None,
                },
            })),
            stage(Step::Merge {
                sources: vec![vec![stage(Step::Rename {
                    map: vec![
                        ("b".to_string(), "y".to_string()),
                        ("a".to_string(), "x".to_string()),
                    ],
                })]],
            }),
            stage(Step::Project {
                spec: ProjectSpec::Select(vec![]),
            }),
            stage(Step::Near {
                field: "place".to_string(),
                target: dql_lang::NearTarget::Point(Point {
                    lat: ParamOr::Value(10.0),
                    lon: ParamOr::Value(20.0),
                }),
                within: Some(ParamOr::Value(100.0)),
                alias: None,
            }),
        ],
    };

    let once = plan.normalize();
    let twice = once.normalize();
    assert_eq!(once, twice);

    match &once.head {
        Head::Source(Source::Walk(ws)) => {
            assert_eq!(
                ws.start,
                vec![Operand::Literal(Literal::Text("a1".to_string()))]
            );
        }
        other => panic!("unexpected head: {other:?}"),
    }
    match &once.pipe[0].step {
        Step::Walk(ws) => {
            assert_eq!(
                ws.start.as_ref().map(|s| &s.ids),
                Some(&vec![Operand::Literal(Literal::Text("f1".to_string()))])
            );
        }
        other => panic!("unexpected step: {other:?}"),
    }
}
