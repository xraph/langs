//! Regression tests for unambiguous findings from the piece 2.2 review.

use std::collections::BTreeMap;
use std::thread;

use dql_lang::{
    AggSpec, AsofDir, CompareOp, Condition, DedupeKeep, ErrorKind, Expr, Head, JoinOn, JoinSide,
    JoinType, Literal, LookupMode, NearTarget, Operand, ParamOr, Plan, PlanLimits, PlanOptions,
    Point, SheetErrorMode, SheetFormula, Source, Stage, Step, TestOp, WalkBudget, WalkDir,
    WalkOptions, WalkSource, WalkStart, WalkStep, WriteHead,
};

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: None,
    }
}

fn named_stage(id: &str, from: Option<&str>, step: Step) -> Stage {
    Stage {
        id: Some(id.to_string()),
        from: from.map(ToString::to_string),
        step,
        at: None,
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

fn side_with_limit(limit: Option<ParamOr<i64>>) -> JoinSide {
    JoinSide {
        alias: None,
        select: Vec::new(),
        filter: None,
        limit,
    }
}

fn walk_opts(
    depth_from: Option<ParamOr<i64>>,
    depth: Option<ParamOr<i64>>,
    budget: Option<WalkBudget>,
) -> WalkOptions {
    WalkOptions {
        links: vec!["part_of".to_string()],
        direction: Some(WalkDir::Out),
        to: None,
        depth_from,
        depth,
        rule: None,
        path: false,
        budget,
        alias: None,
    }
}

fn set_price_one() -> Stage {
    stage(Step::Set {
        assignments: vec![(
            "price".to_string(),
            dql_lang::SetValue::Operand(Operand::Literal(Literal::Int(1))),
        )],
    })
}

fn assert_err_kind(plan: &Plan, limits: &PlanLimits, expected: ErrorKind) {
    let errs = plan.check(limits).expect_err("expected plan check to fail");
    assert!(
        errs.iter().any(|err| err.kind == expected),
        "expected {expected:?}, got {errs:?}"
    );
}

#[test]
fn h1_stack_safe_normalize_and_drop_deep_merges() {
    let handle = thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut inner = vec![stage(Step::Tap { label: None })];
            for _ in 0..1_000 {
                inner = vec![stage(Step::Merge {
                    sources: vec![inner],
                })];
            }
            let plan = read_plan(inner);
            let normalized = plan.normalize();
            assert_eq!(normalized.pipe.len(), 1);
            drop(normalized);
            drop(plan);
        })
        .expect("spawn 1 MiB thread");
    handle.join().expect("deep merge normalize/drop succeeded");
}

#[test]
fn h1_stack_safe_normalize_and_drop_deep_conditions_and_5000_merges() {
    let handle = thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut cond = Condition::Test {
                field: "a".to_string(),
                op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Int(1))),
                at: None,
            };
            for _ in 0..25_000 {
                cond = Condition::Not(Box::new(cond));
            }
            let cond_plan = read_plan(vec![stage(Step::Filter { filter: cond })]);
            let norm_cond = cond_plan.normalize();
            assert_eq!(norm_cond.pipe.len(), 1);
            drop(norm_cond);
            drop(cond_plan);

            let mut inner = vec![stage(Step::Tap { label: None })];
            for _ in 0..5_000 {
                inner = vec![stage(Step::Merge {
                    sources: vec![inner],
                })];
            }
            let merge_plan = read_plan(inner);
            let norm_merge = merge_plan.normalize();
            assert_eq!(norm_merge.pipe.len(), 1);
            drop(norm_merge);
            drop(merge_plan);
        })
        .expect("spawn 2 MiB thread");
    handle
        .join()
        .expect("deep condition and merge normalize/drop succeeded");
}

#[test]
fn h2_write_refuses_params_inside_near_vector_and_point() {
    let vector_param = NearTarget::Vector(vec![ParamOr::Param("x".to_string())]);
    let lat_param = NearTarget::Point(Point {
        lat: ParamOr::Param("lat".to_string()),
        lon: ParamOr::Value(18.0),
    });
    let lon_param = NearTarget::Point(Point {
        lat: ParamOr::Value(59.3),
        lon: ParamOr::Param("lon".to_string()),
    });

    for target in [vector_param, lat_param, lon_param] {
        let update = write_plan(
            WriteHead::Update {
                table: "asset".to_string(),
                all: false,
            },
            vec![
                stage(Step::Near {
                    field: "emb".to_string(),
                    target: target.clone(),
                    within: Some(ParamOr::Value(0.5)),
                    alias: None,
                }),
                set_price_one(),
            ],
        );
        assert_err_kind(&update, &PlanLimits::CRATE, ErrorKind::ParameterNotHere);

        let delete = write_plan(
            WriteHead::Delete {
                table: "asset".to_string(),
                all: false,
            },
            vec![stage(Step::Near {
                field: "emb".to_string(),
                target,
                within: Some(ParamOr::Value(0.5)),
                alias: None,
            })],
        );
        assert_err_kind(&delete, &PlanLimits::CRATE, ErrorKind::ParameterNotHere);
    }
}

#[test]
fn h3_missing_non_empty_nest_name_taken_and_paired_key_checks() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Nest {
            by: Vec::new(),
            into: "items".to_string(),
            include: Vec::new(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Nest {
            by: vec!["site".to_string()],
            into: "site".to_string(),
            include: Vec::new(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Dedupe {
            by: Vec::new(),
            keep: DedupeKeep::First,
            order_by: Vec::new(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    for (left_key, right_key) in [
        (Some("kind".to_string()), None),
        (None, Some("kind".to_string())),
    ] {
        assert_err_kind(
            &read_plan(vec![stage(Step::AsofJoin {
                dataset: "quote".to_string(),
                left_time: "at".to_string(),
                right_time: "at".to_string(),
                left_key,
                right_key,
                direction: Some(AsofDir::Backward),
                tolerance: None,
                side: side_with_limit(None),
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
    }

    assert_err_kind(
        &read_plan(vec![stage(Step::Near {
            field: "emb".to_string(),
            target: NearTarget::Vector(Vec::new()),
            within: None,
            alias: None,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Walk(WalkStep {
            start: Some(WalkStart {
                table: "folder".to_string(),
                ids: Vec::new(),
            }),
            options: walk_opts(None, None, None),
        }))]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    let empty_walk_source = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Walk(WalkSource {
            table: "asset".to_string(),
            start: Vec::new(),
            options: walk_opts(None, None, None),
        })),
        pipe: Vec::new(),
    };
    assert_err_kind(&empty_walk_source, &PlanLimits::CRATE, ErrorKind::BadShape);
}

#[test]
fn m1_walk_and_near_numeric_bounds() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Walk(WalkStep {
            start: None,
            options: walk_opts(Some(ParamOr::Value(-1)), Some(ParamOr::Value(2)), None),
        }))]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Walk(WalkStep {
            start: None,
            options: walk_opts(Some(ParamOr::Value(3)), None, None),
        }))]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    for budget in [
        WalkBudget {
            rows: Some(ParamOr::Value(-1)),
            bytes: None,
            ms: None,
        },
        WalkBudget {
            rows: None,
            bytes: Some(ParamOr::Value(-1)),
            ms: None,
        },
        WalkBudget {
            rows: None,
            bytes: None,
            ms: Some(ParamOr::Value(-1)),
        },
    ] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Walk(WalkStep {
                start: None,
                options: walk_opts(None, None, Some(budget)),
            }))]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }

    for elem in [f64::NAN, f64::INFINITY] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Near {
                field: "emb".to_string(),
                target: NearTarget::Vector(vec![ParamOr::Value(elem)]),
                within: None,
                alias: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }

    for within in [f64::NAN, f64::INFINITY] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Near {
                field: "emb".to_string(),
                target: NearTarget::Vector(vec![ParamOr::Value(1.0)]),
                within: Some(ParamOr::Value(within)),
                alias: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }
}

#[test]
fn m1_sheet_budget_side_limit_and_cache_ttl_negative_bounds() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Sheet {
            formulas: vec![SheetFormula {
                target: "x".to_string(),
                reduce: false,
                expr: Expr {
                    source: "1".to_string(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: Some(ParamOr::Value(-100)),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            mode: LookupMode::Left,
            side: side_with_limit(Some(ParamOr::Value(-5))),
            cache_ttl_ms: None,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            mode: LookupMode::Left,
            side: side_with_limit(None),
            cache_ttl_ms: Some(ParamOr::Value(-1)),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Join {
            join_type: JoinType::Inner,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            side: side_with_limit(Some(ParamOr::Value(-1))),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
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
            side: side_with_limit(Some(ParamOr::Value(-1))),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::CrossJoin {
            dataset: "site".to_string(),
            side: side_with_limit(Some(ParamOr::Value(-1))),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::With {
            link: "assets".to_string(),
            alias: None,
            select: Vec::new(),
            filter: None,
            order_by: Vec::new(),
            limit: Some(ParamOr::Value(-1)),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
}

#[test]
fn m2_aggregate_unpivot_and_flatten_name_taken() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Aggregate {
            keys: vec!["site".to_string()],
            aggs: vec![AggSpec {
                func: "COUNT".to_string(),
                field: Some("*".to_string()),
                expr: None,
                args: Vec::new(),
                target: "site".to_string(),
            }],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Unpivot {
            id_cols: vec!["id".to_string()],
            value_cols: vec!["price".to_string()],
            name_as: "id".to_string(),
            value_as: "val".to_string(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Unpivot {
            id_cols: vec!["id".to_string()],
            value_cols: vec!["price".to_string()],
            name_as: "key".to_string(),
            value_as: "id".to_string(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Flatten {
            field: "tags".to_string(),
            alias: Some("x".to_string()),
            index_as: Some("x".to_string()),
            preserve_empty: false,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Flatten {
            field: "tags".to_string(),
            alias: None,
            index_as: Some("tags".to_string()),
            preserve_empty: false,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
}

#[test]
fn l2_disjoint_from_branches_may_reuse_default_score_name() {
    let disjoint = read_plan(vec![
        named_stage(
            "base",
            None,
            Step::Filter {
                filter: Condition::Test {
                    field: "ok".to_string(),
                    op: TestOp::Compare(CompareOp::Eq, Operand::Literal(Literal::Bool(true))),
                    at: None,
                },
            },
        ),
        named_stage(
            "b1",
            Some("base"),
            Step::Match {
                columns: vec!["note".to_string()],
                query: ParamOr::Value("pump".to_string()),
                alias: None,
            },
        ),
        named_stage(
            "b2",
            Some("base"),
            Step::Near {
                field: "emb".to_string(),
                target: NearTarget::Text("pump".to_string()),
                within: None,
                alias: None,
            },
        ),
    ]);
    assert!(disjoint.check(&PlanLimits::CRATE).is_ok());

    let same_lineage = read_plan(vec![
        named_stage(
            "b1",
            None,
            Step::Match {
                columns: vec!["note".to_string()],
                query: ParamOr::Value("pump".to_string()),
                alias: None,
            },
        ),
        named_stage(
            "b2",
            Some("b1"),
            Step::Near {
                field: "emb".to_string(),
                target: NearTarget::Text("pump".to_string()),
                within: None,
                alias: None,
            },
        ),
    ]);
    assert_err_kind(&same_lineage, &PlanLimits::CRATE, ErrorKind::NameTaken);
}

#[test]
fn l4_single_limit_size_error_across_multiple_inner_pipes() {
    let plan = read_plan(vec![
        stage(Step::Merge {
            sources: vec![(0..20).map(|_| stage(Step::Tap { label: None })).collect()],
        }),
        stage(Step::Merge {
            sources: vec![(0..20).map(|_| stage(Step::Tap { label: None })).collect()],
        }),
        stage(Step::Merge {
            sources: vec![(0..20).map(|_| stage(Step::Tap { label: None })).collect()],
        }),
    ]);

    let errs = plan
        .check(&PlanLimits::CRATE)
        .expect_err("expected step limit error");
    let limit_errors = errs
        .iter()
        .filter(|err| err.kind == ErrorKind::LimitSize)
        .count();
    assert_eq!(limit_errors, 1, "expected 1 LimitSize error, got {errs:?}");
}
