//! Additional spec-driven tests for edge cases and normalization completeness.

use std::collections::BTreeMap;

use dql_lang::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, ComputeSource, Condition, DedupeKeep,
    ErrorKind, Expr, FillMethod, GapfillMethod, Head, InList, Interval, JoinOn, JoinSide, JoinType,
    Literal, LookupMode, NearTarget, Operand, OrderKey, OrderTarget, ParamOr, PivotFn, Place, Plan,
    PlanLimits, PlanOptions, Point, ProjectSpec, RowsInput, SelectItem, SetValue, SheetErrorMode,
    SheetFormula, SortDir, Source, Span, Stage, Step, TestOp, TextOp, TransformItem, WalkBudget,
    WalkDir, WalkOptions, WalkSource, WalkStart, WalkStep, WarningKind, WriteHead,
};

fn place() -> Place {
    Place::Text(Span {
        line: 1,
        column: 2,
        length: 3,
        offset: 1,
    })
}

fn expr(src: &str) -> Expr {
    Expr {
        source: src.to_string(),
        at: Some(place()),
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

fn stage_at(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: Some(place()),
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

fn write_plan(head: WriteHead, pipe: Vec<Stage>) -> Plan {
    Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Write(head),
        pipe,
    }
}

fn order_expr(src: &str) -> OrderKey {
    OrderKey {
        target: OrderTarget::Expr(expr(src)),
        dir: SortDir::Desc,
        nulls: None,
    }
}

fn bare_filter() -> Condition {
    Condition::Not(Box::new(Condition::And(vec![
        Condition::Test {
            field: "a".to_string(),
            op: TestOp::Text(TextOp::Contains, Operand::BareWord("needle".to_string())),
            at: Some(place()),
        },
        Condition::Test {
            field: "b".to_string(),
            op: TestOp::In {
                negated: false,
                list: InList::Items(vec![
                    Operand::BareWord("one".to_string()),
                    Operand::Param("p".to_string()),
                ]),
            },
            at: Some(place()),
        },
        Condition::Test {
            field: "c".to_string(),
            op: TestOp::Between(
                Operand::BareWord("lo".to_string()),
                Operand::BareWord("hi".to_string()),
            ),
            at: Some(place()),
        },
        Condition::Test {
            field: "d".to_string(),
            op: TestOp::IsNull { negated: true },
            at: Some(place()),
        },
        Condition::Expr(expr("flag")),
    ])))
}

fn side_with_filter(filter: Option<Condition>, limit: Option<ParamOr<i64>>) -> JoinSide {
    JoinSide {
        alias: Some("s".to_string()),
        select: vec!["label".to_string()],
        filter,
        limit,
    }
}

fn walk_opts(
    links: Vec<&str>,
    depth_from: Option<ParamOr<i64>>,
    depth: Option<ParamOr<i64>>,
    budget: Option<WalkBudget>,
) -> WalkOptions {
    WalkOptions {
        links: links.into_iter().map(ToString::to_string).collect(),
        direction: Some(WalkDir::Both),
        to: Some("asset".to_string()),
        depth_from,
        depth,
        rule: None,
        path: true,
        budget,
        alias: Some("w".to_string()),
    }
}

fn assert_err_kind(plan: &Plan, limits: &PlanLimits, expected: ErrorKind) {
    let errs = plan.check(limits).expect_err("expected plan check to fail");
    assert!(
        errs.iter().any(|err| err.kind == expected),
        "expected {expected:?}, got {errs:?}"
    );
}

#[test]
fn interval_parse_overflow_returns_bad_value() {
    assert_eq!(
        Interval::parse("99999999999999999999999999s"),
        Err(ErrorKind::BadValue)
    );
    assert_eq!(
        Interval::parse("18446744073709551616s"),
        Err(ErrorKind::BadValue)
    );
    assert_eq!(Interval::parse("1h0m"), Err(ErrorKind::BadValue));
}

#[test]
fn error_cap_hits_20_across_inner_pipes_and_write_steps() {
    let bad_limit = || {
        stage(Step::Limit {
            n: ParamOr::Value(-1),
        })
    };
    let merge_many = read_plan(vec![
        stage(Step::Merge {
            sources: vec![
                (0..10).map(|_| bad_limit()).collect(),
                (0..10).map(|_| bad_limit()).collect(),
            ],
        }),
        stage(Step::Branch {
            when: expr("true"),
            then_pipe: (0..5).map(|_| bad_limit()).collect(),
            else_pipe: (0..5).map(|_| bad_limit()).collect(),
        }),
    ]);
    let limits = PlanLimits {
        max_steps: 100,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };
    let errs = merge_many.check(&limits).expect_err("must hit error cap");
    assert_eq!(errs.len(), 20);

    let write_many = write_plan(
        WriteHead::Update {
            table: "asset".to_string(),
            all: false,
        },
        (0..25)
            .map(|_| {
                stage(Step::Filter {
                    filter: Condition::And(vec![]),
                })
            })
            .collect(),
    );
    let write_errs = write_many.check(&limits).expect_err("must hit error cap");
    assert_eq!(write_errs.len(), 20);
    assert!(write_errs.iter().all(|e| e.kind == ErrorKind::BadShape));
}

#[test]
fn consecutive_groupby_and_unused_warnings() {
    let gb1 = stage(Step::GroupBy {
        keys: vec!["a".to_string()],
    });
    let gb2 = stage(Step::GroupBy {
        keys: vec!["b".to_string()],
    });
    let agg = stage(Step::Aggregate {
        keys: vec![],
        aggs: vec![AggSpec {
            func: "COUNT".to_string(),
            field: None,
            expr: None,
            args: vec![],
            target: "n".to_string(),
        }],
    });

    let with_agg = read_plan(vec![gb1.clone(), gb2.clone(), agg])
        .check(&PlanLimits::CRATE)
        .expect("valid plan");
    let count_with_agg = with_agg
        .warnings()
        .iter()
        .filter(|w| w.kind == WarningKind::GroupbyUnused)
        .count();
    assert_eq!(count_with_agg, 1);

    let without_agg = read_plan(vec![gb1, gb2])
        .check(&PlanLimits::CRATE)
        .expect("valid plan");
    let count_without_agg = without_agg
        .warnings()
        .iter()
        .filter(|w| w.kind == WarningKind::GroupbyUnused)
        .count();
    assert_eq!(count_without_agg, 2);
}

#[test]
fn join_lookup_asof_cross_and_with_filter_conditions() {
    let valid_filter = Condition::And(vec![
        Condition::Expr(expr("active")),
        Condition::Or(vec![
            Condition::Test {
                field: "name".to_string(),
                op: TestOp::Text(
                    TextOp::StartsWith,
                    Operand::Literal(Literal::Text("a".to_string())),
                ),
                at: None,
            },
            Condition::Test {
                field: "x".to_string(),
                op: TestOp::IsNull { negated: false },
                at: None,
            },
        ]),
    ]);
    let ok_plan = read_plan(vec![
        stage(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            mode: LookupMode::Left,
            side: side_with_filter(Some(valid_filter.clone()), Some(ParamOr::Value(10))),
            cache_ttl_ms: Some(ParamOr::Value(100)),
        }),
        stage(Step::Join {
            join_type: JoinType::Left,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            side: side_with_filter(Some(valid_filter.clone()), None),
        }),
        stage(Step::AsofJoin {
            dataset: "quote".to_string(),
            left_time: "at".to_string(),
            right_time: "at".to_string(),
            left_key: Some("k".to_string()),
            right_key: Some("k".to_string()),
            direction: Some(AsofDir::Nearest),
            tolerance: Some(ParamOr::Value("5m".to_string())),
            side: side_with_filter(Some(valid_filter.clone()), None),
        }),
        stage(Step::CrossJoin {
            dataset: "site".to_string(),
            side: side_with_filter(Some(valid_filter.clone()), None),
        }),
        stage(Step::With {
            link: "assets".to_string(),
            alias: Some("a".to_string()),
            select: vec!["id".to_string()],
            filter: Some(valid_filter),
            order_by: vec![order_expr("id")],
            limit: Some(ParamOr::Value(5)),
        }),
    ]);
    assert!(ok_plan.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn join_lookup_asof_and_with_reject_empty_filter_conditions() {
    for bad_filter in [Condition::And(vec![]), Condition::Or(vec![])] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Lookup {
                dataset: "site".to_string(),
                on: JoinOn {
                    left: "site".to_string(),
                    right: "site".to_string(),
                },
                mode: LookupMode::Inner,
                side: side_with_filter(Some(bad_filter.clone()), None),
                cache_ttl_ms: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
        assert_err_kind(
            &read_plan(vec![stage(Step::Join {
                join_type: JoinType::Full,
                dataset: "site".to_string(),
                on: JoinOn {
                    left: "site".to_string(),
                    right: "site".to_string(),
                },
                side: side_with_filter(Some(bad_filter.clone()), None),
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
        assert_err_kind(
            &read_plan(vec![stage(Step::AsofJoin {
                dataset: "quote".to_string(),
                left_time: "at".to_string(),
                right_time: "at".to_string(),
                left_key: None,
                right_key: None,
                direction: None,
                tolerance: None,
                side: side_with_filter(Some(bad_filter.clone()), None),
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
        assert_err_kind(
            &read_plan(vec![stage(Step::With {
                link: "assets".to_string(),
                alias: None,
                select: vec![],
                filter: Some(bad_filter),
                order_by: vec![],
                limit: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
    }
}

#[test]
fn walk_empty_links_and_write_disallowed_param_slots() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Walk(WalkStep {
            start: None,
            options: walk_opts(vec![], None, None, None),
        }))]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    let bad_source_walk = Plan {
        params: vec![],
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Walk(WalkSource {
            table: "asset".to_string(),
            start: vec![Operand::Literal(Literal::Text("a1".to_string()))],
            options: walk_opts(vec![], None, None, None),
        })),
        pipe: vec![],
    };
    assert_err_kind(&bad_source_walk, &PlanLimits::CRATE, ErrorKind::BadShape);

    let disallowed_opts = [
        walk_opts(
            vec!["part_of"],
            Some(ParamOr::Param("df".to_string())),
            None,
            None,
        ),
        walk_opts(
            vec!["part_of"],
            None,
            Some(ParamOr::Param("d".to_string())),
            None,
        ),
        walk_opts(
            vec!["part_of"],
            None,
            None,
            Some(WalkBudget {
                rows: Some(ParamOr::Param("r".to_string())),
                bytes: None,
                ms: None,
            }),
        ),
        walk_opts(
            vec!["part_of"],
            None,
            None,
            Some(WalkBudget {
                rows: None,
                bytes: Some(ParamOr::Param("b".to_string())),
                ms: None,
            }),
        ),
        walk_opts(
            vec!["part_of"],
            None,
            None,
            Some(WalkBudget {
                rows: None,
                bytes: None,
                ms: Some(ParamOr::Param("m".to_string())),
            }),
        ),
    ];

    for opts in disallowed_opts {
        let plan = write_plan(
            WriteHead::Delete {
                table: "asset".to_string(),
                all: false,
            },
            vec![stage(Step::Walk(WalkStep {
                start: Some(WalkStart {
                    table: "folder".to_string(),
                    ids: vec![Operand::Literal(Literal::Text("f1".to_string()))],
                }),
                options: opts,
            }))],
        );
        assert_err_kind(&plan, &PlanLimits::CRATE, ErrorKind::ParameterNotHere);
    }
}

#[test]
fn valid_project_sheet_transform_intervals_and_misc_steps() {
    let plan = read_plan(vec![
        stage(Step::Project {
            spec: ProjectSpec::Select(vec![
                SelectItem::All { alias: None },
                SelectItem::Expr {
                    expr: expr("id * 2"),
                    alias: "twice".to_string(),
                },
            ]),
        }),
        stage(Step::Project {
            spec: ProjectSpec::Drop(vec!["twice".to_string()]),
        }),
        stage(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "s".to_string(),
                reduce: false,
                expr: expr("id + 1"),
            }],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: Some(ParamOr::Value(1024)),
        }),
        stage(Step::Transform {
            items: vec![
                TransformItem::Expr {
                    target: "t1".to_string(),
                    expr: expr("id + 2"),
                },
                TransformItem::Copy {
                    target: "t2".to_string(),
                    from: "t1".to_string(),
                },
            ],
            drop: vec!["t1".to_string()],
            replace: false,
        }),
        stage(Step::TimeBucket {
            field: "at".to_string(),
            interval: ParamOr::Value("1h30m".to_string()),
            target: "bucket".to_string(),
            tz: Some(ParamOr::Value("UTC".to_string())),
            origin: None,
        }),
        stage(Step::Gapfill {
            field: "bucket".to_string(),
            interval: ParamOr::Value("1h30m".to_string()),
            start: None,
            end: None,
            to: None,
            method: Some(GapfillMethod::LastValue),
            value: None,
            group_by: vec![],
            carry: vec![],
        }),
    ]);
    assert!(plan.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn valid_compute_assert_dedupe_calls_and_shape_steps() {
    let plan = read_plan(vec![
        stage(Step::Compute {
            target: "c".to_string(),
            source: ComputeSource::Expr(expr("1")),
        }),
        stage(Step::Assert {
            expr: expr("id > 0"),
            scope: AssertScope::Row,
            message: Some(ParamOr::Value("ok".to_string())),
        }),
        stage(Step::Dedupe {
            by: vec!["id".to_string()],
            keep: DedupeKeep::Last,
            order_by: vec![order_expr("id")],
        }),
        stage(Step::CallFunction {
            name: "demo::f".to_string(),
            args: vec![("x".to_string(), CallArg::Column("id".to_string()))],
            alias: Some("fx".to_string()),
            mode: CallMode::PerRow,
            pure: true,
            literal_args: false,
        }),
        stage(Step::CallApp {
            app_id: "report".to_string(),
            method: None,
            payload: None,
            capability: None,
            batch: true,
            dataset: None,
        }),
        stage(Step::Algo {
            name: "first".to_string(),
            params: None,
        }),
        stage(Step::Distinct { by: vec![] }),
        stage(Step::Flatten {
            field: "tags".to_string(),
            alias: Some("tag".to_string()),
            index_as: Some("i".to_string()),
            preserve_empty: false,
        }),
        stage(Step::UnnestObject {
            field: "meta".to_string(),
            prefix: Some("m_".to_string()),
            drop: false,
        }),
        stage(Step::Nest {
            by: vec!["site".to_string()],
            into: "items".to_string(),
            include: vec![],
        }),
        stage(Step::Unpivot {
            id_cols: vec!["id".to_string()],
            value_cols: vec!["price".to_string()],
            name_as: "k".to_string(),
            value_as: "v".to_string(),
        }),
    ]);
    assert!(plan.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn top_per_group_empty_by_histogram_dups_and_aggregate_dups() {
    assert_err_kind(
        &read_plan(vec![stage(Step::TopPerGroup {
            n: ParamOr::Value(3),
            by: vec![],
            partition_by: vec![],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Histogram {
            field: "price".to_string(),
            bins: ParamOr::Value(10),
            min: None,
            max: None,
            as_count: Some("dup".to_string()),
            as_start: Some("dup".to_string()),
            as_end: None,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Histogram {
            field: "price".to_string(),
            bins: ParamOr::Value(10),
            min: None,
            max: None,
            as_count: Some("c".to_string()),
            as_start: Some("dup".to_string()),
            as_end: Some("dup".to_string()),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Aggregate {
            keys: vec![],
            aggs: vec![
                AggSpec {
                    func: "COUNT".to_string(),
                    field: Some("*".to_string()),
                    expr: None,
                    args: vec![],
                    target: "total".to_string(),
                },
                AggSpec {
                    func: "SUM".to_string(),
                    field: Some("price".to_string()),
                    expr: None,
                    args: vec![],
                    target: "total".to_string(),
                },
            ],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Unpivot {
            id_cols: vec!["id".to_string()],
            value_cols: vec!["price".to_string()],
            name_as: "same".to_string(),
            value_as: "same".to_string(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
}

#[test]
fn write_filter_condition_variants_and_deep_expr_nesting() {
    let write_ok = write_plan(
        WriteHead::Update {
            table: "asset".to_string(),
            all: false,
        },
        vec![
            stage(Step::Filter {
                filter: Condition::Or(vec![
                    Condition::And(vec![
                        Condition::Expr(expr("ok")),
                        Condition::Not(Box::new(Condition::Test {
                            field: "note".to_string(),
                            op: TestOp::IsNull { negated: false },
                            at: None,
                        })),
                    ]),
                    Condition::Test {
                        field: "name".to_string(),
                        op: TestOp::Text(TextOp::IContains, Operand::Param("term".to_string())),
                        at: None,
                    },
                    Condition::Test {
                        field: "tag".to_string(),
                        op: TestOp::In {
                            negated: true,
                            list: InList::Items(vec![Operand::Literal(Literal::Text(
                                "x".to_string(),
                            ))]),
                        },
                        at: None,
                    },
                    Condition::Test {
                        field: "price".to_string(),
                        op: TestOp::Between(
                            Operand::Literal(Literal::Int(1)),
                            Operand::Param("max_p".to_string()),
                        ),
                        at: None,
                    },
                ]),
            }),
            stage(Step::Set {
                assignments: vec![
                    ("a".to_string(), SetValue::Expr(expr("price + 1"))),
                    (
                        "b".to_string(),
                        SetValue::Json(Literal::Object(BTreeMap::new())),
                    ),
                ],
            }),
            stage(Step::Returning {
                columns: vec!["a".to_string(), "b".to_string()],
            }),
        ],
    );
    assert!(write_ok.check(&PlanLimits::CRATE).is_ok());

    let mut deep = Condition::Expr(expr("true"));
    for i in 0..70 {
        deep = if i % 2 == 0 {
            Condition::And(vec![deep])
        } else {
            Condition::Or(vec![deep])
        };
    }
    assert_err_kind(
        &read_plan(vec![stage(Step::Filter { filter: deep })]),
        &PlanLimits::CRATE,
        ErrorKind::TooDeep,
    );

    let bad_insert = write_plan(
        WriteHead::Insert {
            table: "asset".to_string(),
        },
        vec![
            stage(Step::Rows {
                input: RowsInput::List(vec![]),
            }),
            stage(Step::Returning {
                columns: vec!["*".to_string()],
            }),
            stage(Step::Tap { label: None }),
        ],
    );
    assert_err_kind(&bad_insert, &PlanLimits::CRATE, ErrorKind::WrongPlace);

    let bad_delete_rows = write_plan(
        WriteHead::Delete {
            table: "asset".to_string(),
            all: true,
        },
        vec![stage(Step::Rows {
            input: RowsInput::Param("rows".to_string()),
        })],
    );
    assert_err_kind(&bad_delete_rows, &PlanLimits::CRATE, ErrorKind::WrongPlace);
}

#[test]
fn normalize_covers_remaining_conditions_steps_and_join_sides() {
    let plan = Plan {
        params: vec![],
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe: vec![
            stage_at(Step::Filter {
                filter: bare_filter(),
            }),
            stage_at(Step::Project {
                spec: ProjectSpec::Select(vec![
                    SelectItem::Field {
                        field: "a".to_string(),
                        alias: Some("a1".to_string()),
                    },
                    SelectItem::Expr {
                        expr: expr("a + 1"),
                        alias: "e1".to_string(),
                    },
                ]),
            }),
            stage_at(Step::Project {
                spec: ProjectSpec::Drop(vec!["e1".to_string()]),
            }),
            stage_at(Step::Compute {
                target: "c1".to_string(),
                source: ComputeSource::Expr(expr("1")),
            }),
            stage_at(Step::Compute {
                target: "c2".to_string(),
                source: ComputeSource::Formula(expr("=A1")),
            }),
            stage_at(Step::Transform {
                items: vec![
                    TransformItem::Expr {
                        target: "t1".to_string(),
                        expr: expr("2"),
                    },
                    TransformItem::Copy {
                        target: "t2".to_string(),
                        from: "a1".to_string(),
                    },
                ],
                drop: vec![],
                replace: false,
            }),
            stage_at(Step::Dedupe {
                by: vec!["a1".to_string()],
                keep: DedupeKeep::First,
                order_by: vec![order_expr("a1")],
            }),
        ],
    };
    let once = plan.normalize();
    let twice = once.normalize();
    assert_eq!(once, twice);
    let rendered = format!("{once:?}");
    assert!(!rendered.contains("BareWord("), "{rendered}");
    assert!(
        !rendered.contains("Pointer(") && !rendered.contains("Text(Span"),
        "{rendered}"
    );
    assert!(rendered.contains("Literal(Text(\"needle\"))"));
}

#[test]
fn normalize_covers_assert_sort_top_fill_gapfill_pivot_and_window() {
    let plan = Plan {
        params: vec![],
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe: vec![
            stage_at(Step::Assert {
                expr: expr("a1 > 0"),
                scope: AssertScope::Overall,
                message: None,
            }),
            stage_at(Step::Sort {
                by: vec![order_expr("a1")],
            }),
            stage_at(Step::TopPerGroup {
                n: ParamOr::Value(2),
                by: vec![order_expr("a1")],
                partition_by: vec!["site".to_string()],
            }),
            stage_at(Step::FillNulls {
                columns: vec!["a1".to_string()],
                method: FillMethod::Value,
                value: Some(Operand::BareWord("fallback".to_string())),
                partition_by: vec![],
                order_by: vec![order_expr("a1")],
            }),
            stage_at(Step::Gapfill {
                field: "t".to_string(),
                interval: ParamOr::Value("1h".to_string()),
                start: None,
                end: None,
                to: None,
                method: Some(GapfillMethod::Value),
                value: Some(Operand::BareWord("gap".to_string())),
                group_by: vec![],
                carry: vec![],
            }),
            stage_at(Step::Pivot {
                row_keys: vec![],
                column_key: "k".to_string(),
                value_field: "v".to_string(),
                aggregate: PivotFn::First,
                fill_value: Some(Operand::BareWord("missing".to_string())),
                prefix: Some(String::new()),
            }),
            stage_at(Step::Window {
                func: "FIRST_VALUE".to_string(),
                field: Some("a1".to_string()),
                offset: None,
                default: Some(Operand::BareWord("def".to_string())),
                partition_by: vec![],
                order_by: vec![order_expr("a1")],
                target: "w".to_string(),
            }),
        ],
    };

    let once = plan.normalize();
    let twice = once.normalize();
    assert_eq!(once, twice);

    let rendered = format!("{once:?}");
    assert!(!rendered.contains("BareWord("), "{rendered}");
    assert!(
        !rendered.contains("Pointer(") && !rendered.contains("Text(Span"),
        "{rendered}"
    );
    assert!(rendered.contains("Literal(Text(\"fallback\"))"));
    assert!(rendered.contains("Literal(Text(\"gap\"))"));
    assert!(rendered.contains("Literal(Text(\"missing\"))"));
    assert!(rendered.contains("Literal(Text(\"def\"))"));
}

#[test]
fn normalize_covers_join_sides_and_set_ops() {
    let plan = read_plan(vec![
        stage_at(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            mode: LookupMode::Left,
            side: side_with_filter(Some(bare_filter()), None),
            cache_ttl_ms: None,
        }),
        stage_at(Step::Join {
            join_type: JoinType::Inner,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            side: side_with_filter(Some(bare_filter()), None),
        }),
        stage_at(Step::AsofJoin {
            dataset: "quote".to_string(),
            left_time: "t".to_string(),
            right_time: "t".to_string(),
            left_key: None,
            right_key: None,
            direction: None,
            tolerance: None,
            side: side_with_filter(Some(bare_filter()), None),
        }),
        stage_at(Step::CrossJoin {
            dataset: "site".to_string(),
            side: side_with_filter(Some(bare_filter()), None),
        }),
        stage_at(Step::Intersect {
            sources: vec![
                vec![stage_at(Step::Filter {
                    filter: bare_filter(),
                })],
                vec![stage_at(Step::Tap { label: None })],
            ],
            by: vec!["a1".to_string()],
        }),
        stage_at(Step::Except {
            left: vec![stage_at(Step::Filter {
                filter: bare_filter(),
            })],
            right: vec![stage_at(Step::Filter {
                filter: bare_filter(),
            })],
            by: vec!["a1".to_string()],
        }),
    ]);

    let once = plan.normalize();
    let twice = once.normalize();
    assert_eq!(once, twice);
    let rendered = format!("{once:?}");
    assert!(!rendered.contains("BareWord("), "{rendered}");
    assert!(
        !rendered.contains("Pointer(") && !rendered.contains("Text(Span"),
        "{rendered}"
    );
}

#[test]
fn normalize_covers_branch_with_set_and_sheet_param() {
    let plan = read_plan(vec![
        stage_at(Step::Branch {
            when: expr("flag"),
            then_pipe: vec![stage_at(Step::Filter {
                filter: bare_filter(),
            })],
            else_pipe: vec![stage_at(Step::Filter {
                filter: bare_filter(),
            })],
        }),
        stage_at(Step::With {
            link: "assets".to_string(),
            alias: None,
            select: vec![],
            filter: Some(bare_filter()),
            order_by: vec![order_expr("id")],
            limit: None,
        }),
        stage_at(Step::Set {
            assignments: vec![
                ("e".to_string(), SetValue::Expr(expr("1 + 2"))),
                ("j".to_string(), SetValue::Json(Literal::Int(3))),
                (
                    "p".to_string(),
                    SetValue::Operand(Operand::Param("x".to_string())),
                ),
            ],
        }),
        stage_at(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "s".to_string(),
                reduce: false,
                expr: expr("1"),
            }],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: Some(ParamOr::Param("budget".to_string())),
        }),
        stage_at(Step::Near {
            field: "p".to_string(),
            target: NearTarget::Point(Point {
                lat: ParamOr::Value(1.0),
                lon: ParamOr::Value(2.0),
            }),
            within: None,
            alias: None,
        }),
    ]);

    let once = plan.normalize();
    let twice = once.normalize();
    assert_eq!(once, twice);

    let rendered = format!("{once:?}");
    assert!(
        !rendered.contains("BareWord("),
        "normalized plan still contains BareWord: {rendered}"
    );
    assert!(
        !rendered.contains("Pointer(") && !rendered.contains("Text(Span"),
        "normalized plan still contains Place: {rendered}"
    );
    assert!(
        rendered.contains("Param(\"budget\")"),
        "sheet param budget must be preserved: {rendered}"
    );
    assert!(rendered.contains("Literal(Text(\"needle\"))"));
}
