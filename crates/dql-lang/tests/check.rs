//! Integration tests for `Plan::check`, intervals, errors, and warnings.

use std::collections::BTreeMap;

use dql_lang::{
    AggSpec, AsofDir, CastErrorMode, CastSpec, CastType, CompareOp, Condition, ErrorKind, Expr,
    FillMethod, Head, InList, Interval, JoinOn, JoinSide, JoinType, Literal, LookupMode,
    NearTarget, Operand, OrderKey, OrderTarget, ParamOr, PivotFn, Plan, PlanLimits, PlanOptions,
    Point, ProjectSpec, RowsInput, SampleMethod, SampleSize, SelectItem, SetValue, SheetErrorMode,
    SheetFormula, SortDir, Source, Stage, Step, TestOp, TextOp, TimeUnit, TransformItem,
    WalkBudget, WalkDir, WalkOptions, WalkStart, WalkStep, WarningKind, WriteHead,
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

fn eq_test(field: &str, val: Operand) -> Condition {
    Condition::Test {
        field: field.to_string(),
        op: TestOp::Compare(CompareOp::Eq, val),
        at: None,
    }
}

fn filter_step(field: &str, val: i64) -> Stage {
    stage(Step::Filter {
        filter: eq_test(field, Operand::Literal(Literal::Int(val))),
    })
}

fn tap_step() -> Stage {
    stage(Step::Tap { label: None })
}

fn set_step(pairs: Vec<(&str, SetValue)>) -> Stage {
    stage(Step::Set {
        assignments: pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    })
}

fn set_one(col: &str, val: i64) -> Stage {
    set_step(vec![(
        col,
        SetValue::Operand(Operand::Literal(Literal::Int(val))),
    )])
}

fn returning_all() -> Stage {
    stage(Step::Returning {
        columns: vec!["*".to_string()],
    })
}

fn order_field(name: &str) -> OrderKey {
    OrderKey {
        target: OrderTarget::Field(name.to_string()),
        dir: SortDir::Asc,
        nulls: None,
    }
}

fn empty_join_side() -> JoinSide {
    JoinSide {
        alias: None,
        select: Vec::new(),
        filter: None,
        limit: None,
    }
}

fn walk_step(
    start: Option<WalkStart>,
    depth_from: Option<ParamOr<i64>>,
    depth: Option<ParamOr<i64>>,
) -> Stage {
    stage(Step::Walk(WalkStep {
        start,
        options: WalkOptions {
            links: vec!["part_of".to_string()],
            direction: Some(WalkDir::Out),
            to: None,
            depth_from,
            depth,
            rule: None,
            path: false,
            budget: None,
            alias: None,
        },
    }))
}

fn match_step(alias: Option<&str>) -> Stage {
    stage(Step::Match {
        columns: vec!["note".to_string()],
        query: ParamOr::Value("pump".to_string()),
        alias: alias.map(ToString::to_string),
    })
}

fn near_step(target: NearTarget, within: Option<ParamOr<f64>>, alias: Option<&str>) -> Stage {
    stage(Step::Near {
        field: "emb".to_string(),
        target,
        within,
        alias: alias.map(ToString::to_string),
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
fn empty_read_pipe_is_valid() {
    let plan = read_plan(vec![]);
    let checked = plan.check(&PlanLimits::CRATE).expect("empty pipe allowed");
    assert_eq!(checked.plan(), &plan);
    assert_eq!(checked.warnings(), []);
}

#[test]
fn step_and_nesting_limits_enforced_without_stack_overflow() {
    let ok_32 = read_plan((0..32).map(|_| tap_step()).collect());
    assert!(ok_32.check(&PlanLimits::CRATE).is_ok());

    let err_33 = read_plan((0..33).map(|_| tap_step()).collect());
    assert_err_kind(&err_33, &PlanLimits::CRATE, ErrorKind::LimitSize);

    let ok_100 = read_plan((0..100).map(|_| tap_step()).collect());
    assert!(ok_100.check(&PlanLimits::LOTAKI).is_ok());

    let err_101 = read_plan((0..101).map(|_| tap_step()).collect());
    assert_err_kind(&err_101, &PlanLimits::LOTAKI, ErrorKind::LimitSize);

    let inner_count = read_plan(vec![stage(Step::Merge {
        sources: vec![(0..32).map(|_| tap_step()).collect()],
    })]);
    assert_err_kind(&inner_count, &PlanLimits::CRATE, ErrorKind::LimitSize);

    let make_nested_pipes = |depth: usize| {
        let mut inner = vec![tap_step()];
        for _ in 0..depth {
            inner = vec![stage(Step::Merge {
                sources: vec![inner],
            })];
        }
        read_plan(inner)
    };
    assert!(make_nested_pipes(8).check(&PlanLimits::CRATE).is_ok());
    assert_err_kind(
        &make_nested_pipes(9),
        &PlanLimits::CRATE,
        ErrorKind::TooDeep,
    );

    let make_nested_cond = |depth: usize| {
        let mut cond = eq_test("a", Operand::Literal(Literal::Int(1)));
        for _ in 1..depth {
            cond = Condition::Not(Box::new(cond));
        }
        read_plan(vec![stage(Step::Filter { filter: cond })])
    };
    assert!(make_nested_cond(64).check(&PlanLimits::CRATE).is_ok());
    assert_err_kind(
        &make_nested_cond(65),
        &PlanLimits::CRATE,
        ErrorKind::TooDeep,
    );
    assert_err_kind(
        &make_nested_cond(200),
        &PlanLimits::CRATE,
        ErrorKind::TooDeep,
    );
}

#[test]
fn stage_id_and_from_scoping_rules() {
    let valid = read_plan(vec![
        named_stage("a", None, tap_step().step),
        named_stage("_b2", Some("a"), tap_step().step),
        named_stage("Stage_3", Some("_b2"), tap_step().step),
    ]);
    assert!(valid.check(&PlanLimits::CRATE).is_ok());

    for bad_id in ["", "1abc", "a-b", "a b", "a.b"] {
        let plan = read_plan(vec![named_stage(bad_id, None, tap_step().step)]);
        assert_err_kind(&plan, &PlanLimits::CRATE, ErrorKind::BadShape);
    }

    let dup = read_plan(vec![
        named_stage("s", None, tap_step().step),
        named_stage("s", None, tap_step().step),
    ]);
    assert_err_kind(&dup, &PlanLimits::CRATE, ErrorKind::NameTaken);

    let self_ref = read_plan(vec![named_stage("s", Some("s"), tap_step().step)]);
    assert_err_kind(&self_ref, &PlanLimits::CRATE, ErrorKind::UnknownStage);

    let forward_ref = read_plan(vec![
        named_stage("a", Some("b"), tap_step().step),
        named_stage("b", None, tap_step().step),
    ]);
    assert_err_kind(&forward_ref, &PlanLimits::CRATE, ErrorKind::UnknownStage);

    let missing_ref = read_plan(vec![named_stage("a", Some("nope"), tap_step().step)]);
    assert_err_kind(&missing_ref, &PlanLimits::CRATE, ErrorKind::UnknownStage);
}

#[test]
fn stage_id_and_from_are_isolated_across_inner_pipes() {
    let leak_into_merge = read_plan(vec![
        named_stage("outer", None, tap_step().step),
        stage(Step::Merge {
            sources: vec![vec![named_stage("inner", Some("outer"), tap_step().step)]],
        }),
    ]);
    assert_err_kind(
        &leak_into_merge,
        &PlanLimits::CRATE,
        ErrorKind::UnknownStage,
    );

    let leak_into_branch = read_plan(vec![
        named_stage("outer", None, tap_step().step),
        stage(Step::Branch {
            when: Expr {
                source: "true".to_string(),
                at: None,
            },
            then_pipe: vec![named_stage("inner", Some("outer"), tap_step().step)],
            else_pipe: vec![],
        }),
    ]);
    assert_err_kind(
        &leak_into_branch,
        &PlanLimits::CRATE,
        ErrorKind::UnknownStage,
    );

    let leak_into_intersect = read_plan(vec![
        named_stage("outer", None, tap_step().step),
        stage(Step::Intersect {
            sources: vec![
                vec![tap_step()],
                vec![named_stage("inner", Some("outer"), tap_step().step)],
            ],
            by: vec![],
        }),
    ]);
    assert_err_kind(
        &leak_into_intersect,
        &PlanLimits::CRATE,
        ErrorKind::UnknownStage,
    );

    let leak_into_except = read_plan(vec![
        named_stage("outer", None, tap_step().step),
        stage(Step::Except {
            left: vec![named_stage("inner", Some("outer"), tap_step().step)],
            right: vec![],
            by: vec![],
        }),
    ]);
    assert_err_kind(
        &leak_into_except,
        &PlanLimits::CRATE,
        ErrorKind::UnknownStage,
    );

    let sibling_ok = read_plan(vec![stage(Step::Merge {
        sources: vec![
            vec![named_stage("x", None, tap_step().step)],
            vec![named_stage("x", None, tap_step().step)],
        ],
    })]);
    assert!(sibling_ok.check(&PlanLimits::CRATE).is_ok());

    let leak_out = read_plan(vec![
        stage(Step::Merge {
            sources: vec![vec![named_stage("inner", None, tap_step().step)]],
        }),
        named_stage("after", Some("inner"), tap_step().step),
    ]);
    assert_err_kind(&leak_out, &PlanLimits::CRATE, ErrorKind::UnknownStage);
}

#[test]
fn read_forbids_write_only_and_misplaced_as_of() {
    assert_err_kind(
        &read_plan(vec![set_one("price", 1)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Rows {
            input: RowsInput::Param("r".to_string()),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![returning_all()]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );

    let as_of = stage(Step::AsOf {
        at: ParamOr::Value("2026-01-01T00:00:00Z".to_string()),
    });
    assert!(
        read_plan(vec![as_of.clone(), filter_step("a", 1)])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert_err_kind(
        &read_plan(vec![filter_step("a", 1), as_of.clone()]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![as_of.clone(), as_of.clone()]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Merge {
            sources: vec![vec![as_of]],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
}

#[test]
fn read_match_near_walk_allowed_in_outer_pipe_before_reshaping() {
    let combo = read_plan(vec![
        stage(Step::AsOf {
            at: ParamOr::Value("2026-01-01T00:00:00Z".to_string()),
        }),
        filter_step("a", 1),
        match_step(Some("m_score")),
        near_step(NearTarget::Text("pump".to_string()), None, Some("n_score")),
        walk_step(None, None, Some(ParamOr::Value(2))),
    ]);
    assert!(combo.check(&PlanLimits::CRATE).is_ok());

    assert_err_kind(
        &read_plan(vec![stage(Step::Merge {
            sources: vec![vec![match_step(None)]],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Branch {
            when: Expr {
                source: "true".to_string(),
                at: None,
            },
            then_pipe: vec![near_step(NearTarget::Text("x".to_string()), None, None)],
            else_pipe: vec![],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Except {
            left: vec![walk_step(None, None, None)],
            right: vec![],
            by: vec![],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
}

#[test]
fn read_match_near_forbidden_after_reshaping_and_from_reshaped_stage() {
    let blockers = vec![
        stage(Step::Sort {
            by: vec![order_field("id")],
        }),
        stage(Step::Limit {
            n: ParamOr::Value(10),
        }),
        stage(Step::Skip {
            n: ParamOr::Value(5),
        }),
        stage(Step::Sample {
            size: SampleSize::Count(ParamOr::Value(5)),
            seed: None,
            method: Some(SampleMethod::Random),
        }),
        stage(Step::GroupBy {
            keys: vec!["site".to_string()],
        }),
        stage(Step::Aggregate {
            keys: vec!["site".to_string()],
            aggs: vec![AggSpec {
                func: "COUNT".to_string(),
                field: Some("*".to_string()),
                expr: None,
                args: vec![],
                target: "n".to_string(),
            }],
        }),
        stage(Step::Project {
            spec: ProjectSpec::Select(vec![SelectItem::Field {
                field: "id".to_string(),
                alias: None,
            }]),
        }),
        stage(Step::Rename {
            map: vec![("a".to_string(), "b".to_string())],
        }),
        stage(Step::Drop {
            columns: vec!["a".to_string()],
        }),
        stage(Step::Join {
            join_type: JoinType::Inner,
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            side: empty_join_side(),
        }),
        stage(Step::Lookup {
            dataset: "site".to_string(),
            on: JoinOn {
                left: "site".to_string(),
                right: "site".to_string(),
            },
            mode: LookupMode::Left,
            side: empty_join_side(),
            cache_ttl_ms: None,
        }),
        stage(Step::CrossJoin {
            dataset: "site".to_string(),
            side: empty_join_side(),
        }),
    ];
    for blocker in blockers {
        assert_err_kind(
            &read_plan(vec![blocker.clone(), match_step(None)]),
            &PlanLimits::CRATE,
            ErrorKind::WrongPlace,
        );
        assert_err_kind(
            &read_plan(vec![
                blocker,
                near_step(NearTarget::Text("q".to_string()), None, None),
            ]),
            &PlanLimits::CRATE,
            ErrorKind::WrongPlace,
        );
    }

    let from_reshaped = read_plan(vec![
        named_stage("f", None, filter_step("a", 1).step),
        named_stage(
            "s",
            Some("f"),
            Step::Limit {
                n: ParamOr::Value(5),
            },
        ),
        named_stage("m", Some("s"), match_step(None).step),
    ]);
    assert_err_kind(&from_reshaped, &PlanLimits::CRATE, ErrorKind::WrongPlace);
}

#[test]
fn read_match_allowed_from_filtered_stage() {
    let from_filtered = read_plan(vec![
        named_stage("f", None, filter_step("a", 1).step),
        named_stage(
            "s",
            Some("f"),
            Step::Limit {
                n: ParamOr::Value(5),
            },
        ),
        named_stage("m", Some("f"), match_step(None).step),
    ]);
    assert!(from_filtered.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn insert_and_upsert_step_order_rules() {
    let insert = |pipe| {
        write_plan(
            WriteHead::Insert {
                table: "asset".to_string(),
            },
            pipe,
        )
    };
    assert!(
        insert(vec![set_one("price", 5)])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert!(
        insert(vec![set_one("price", 5), returning_all()])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert!(
        insert(vec![stage(Step::Rows {
            input: RowsInput::Param("rows".to_string()),
        })])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    assert_err_kind(&insert(vec![]), &PlanLimits::CRATE, ErrorKind::WrongPlace);
    assert_err_kind(
        &insert(vec![set_one("a", 1), set_one("b", 2)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &insert(vec![filter_step("a", 1), set_one("b", 2)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &insert(vec![returning_all(), set_one("a", 1)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );

    let bad_upsert = write_plan(
        WriteHead::Upsert {
            table: "asset".to_string(),
            on: vec![],
        },
        vec![set_one("price", 1)],
    );
    assert_err_kind(&bad_upsert, &PlanLimits::CRATE, ErrorKind::BadShape);

    let ok_upsert = write_plan(
        WriteHead::Upsert {
            table: "asset".to_string(),
            on: vec!["code".to_string()],
        },
        vec![set_one("price", 1), returning_all()],
    );
    assert!(ok_upsert.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn update_step_order_and_filter_rules() {
    let update = |all, pipe| {
        write_plan(
            WriteHead::Update {
                table: "asset".to_string(),
                all,
            },
            pipe,
        )
    };
    assert!(
        update(false, vec![filter_step("id", 1), set_one("price", 5)])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert!(
        update(
            false,
            vec![match_step(None), set_one("price", 5), returning_all()]
        )
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    assert!(
        update(
            false,
            vec![
                near_step(
                    NearTarget::Vector(vec![ParamOr::Value(1.0)]),
                    Some(ParamOr::Value(0.8)),
                    None,
                ),
                set_one("price", 5),
            ],
        )
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    assert!(
        update(
            false,
            vec![
                walk_step(
                    Some(WalkStart {
                        table: "folder".to_string(),
                        ids: vec![Operand::Literal(Literal::Text("f1".to_string()))],
                    }),
                    None,
                    None,
                ),
                set_one("price", 5),
            ],
        )
        .check(&PlanLimits::CRATE)
        .is_ok()
    );

    assert_err_kind(
        &update(false, vec![set_one("price", 5)]),
        &PlanLimits::CRATE,
        ErrorKind::NeedsFilter,
    );
    assert_err_kind(
        &update(
            false,
            vec![
                near_step(NearTarget::Vector(vec![ParamOr::Value(1.0)]), None, None),
                set_one("price", 5),
            ],
        ),
        &PlanLimits::CRATE,
        ErrorKind::NeedsFilter,
    );
    assert_err_kind(
        &update(
            false,
            vec![walk_step(None, None, None), set_one("price", 5)],
        ),
        &PlanLimits::CRATE,
        ErrorKind::NeedsFilter,
    );
}

#[test]
fn update_all_and_invalid_step_order_rules() {
    let update = |all, pipe| {
        write_plan(
            WriteHead::Update {
                table: "asset".to_string(),
                all,
            },
            pipe,
        )
    };
    assert!(
        update(true, vec![set_one("price", 5)])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert_err_kind(
        &update(true, vec![filter_step("id", 1), set_one("price", 5)]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &update(
            false,
            vec![
                filter_step("id", 1),
                stage(Step::Limit {
                    n: ParamOr::Value(10),
                }),
                set_one("price", 5),
            ],
        ),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
    assert_err_kind(
        &update(false, vec![filter_step("id", 1)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
}

#[test]
fn delete_and_all_with_filters_rules() {
    let delete = |all, pipe| {
        write_plan(
            WriteHead::Delete {
                table: "asset".to_string(),
                all,
            },
            pipe,
        )
    };
    assert!(
        delete(false, vec![filter_step("id", 1)])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert!(
        delete(false, vec![filter_step("id", 1), returning_all()])
            .check(&PlanLimits::CRATE)
            .is_ok()
    );
    assert!(delete(true, vec![]).check(&PlanLimits::CRATE).is_ok());
    assert_err_kind(
        &delete(false, vec![]),
        &PlanLimits::CRATE,
        ErrorKind::NeedsFilter,
    );
    assert_err_kind(
        &delete(true, vec![filter_step("id", 1)]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &delete(true, vec![match_step(None)]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &delete(
            true,
            vec![near_step(
                NearTarget::Vector(vec![ParamOr::Value(1.0)]),
                Some(ParamOr::Value(0.8)),
                None,
            )],
        ),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &delete(
            true,
            vec![walk_step(
                Some(WalkStart {
                    table: "folder".to_string(),
                    ids: vec![Operand::Literal(Literal::Text("f1".to_string()))],
                }),
                None,
                None,
            )],
        ),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &delete(false, vec![filter_step("id", 1), set_one("price", 1)]),
        &PlanLimits::CRATE,
        ErrorKind::WrongPlace,
    );
}

#[test]
fn write_allows_valid_parameter_slots() {
    let allowed = write_plan(
        WriteHead::Update {
            table: "asset".to_string(),
            all: false,
        },
        vec![
            stage(Step::Filter {
                filter: Condition::And(vec![
                    eq_test("site", Operand::Param("site".to_string())),
                    Condition::Test {
                        field: "name".to_string(),
                        op: TestOp::Text(TextOp::Contains, Operand::Param("word".to_string())),
                        at: None,
                    },
                    Condition::Test {
                        field: "id".to_string(),
                        op: TestOp::In {
                            negated: false,
                            list: InList::Param("ids".to_string()),
                        },
                        at: None,
                    },
                    Condition::Test {
                        field: "price".to_string(),
                        op: TestOp::Between(
                            Operand::Param("lo".to_string()),
                            Operand::Param("hi".to_string()),
                        ),
                        at: None,
                    },
                ]),
            }),
            stage(Step::Match {
                columns: vec!["note".to_string()],
                query: ParamOr::Param("q".to_string()),
                alias: Some("m".to_string()),
            }),
            near_step(
                NearTarget::Param("vec".to_string()),
                Some(ParamOr::Param("lim".to_string())),
                Some("n"),
            ),
            walk_step(
                Some(WalkStart {
                    table: "folder".to_string(),
                    ids: vec![Operand::Param("start_ids".to_string())],
                }),
                None,
                None,
            ),
            set_step(vec![(
                "price",
                SetValue::Operand(Operand::Param("p".to_string())),
            )]),
        ],
    );
    assert!(allowed.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn write_refuses_near_text_disallowed_params_and_bare_word_set() {
    let delete_near_text = write_plan(
        WriteHead::Delete {
            table: "asset".to_string(),
            all: false,
        },
        vec![near_step(
            NearTarget::Text("leaking pump".to_string()),
            Some(ParamOr::Value(0.8)),
            None,
        )],
    );
    assert_err_kind(
        &delete_near_text,
        &PlanLimits::CRATE,
        ErrorKind::NotAllowedHere,
    );

    let update_near_text = write_plan(
        WriteHead::Update {
            table: "asset".to_string(),
            all: false,
        },
        vec![
            near_step(
                NearTarget::Text("leaking pump".to_string()),
                Some(ParamOr::Value(0.8)),
                None,
            ),
            set_one("price", 1),
        ],
    );
    assert_err_kind(
        &update_near_text,
        &PlanLimits::CRATE,
        ErrorKind::NotAllowedHere,
    );

    let walk_depth_param = write_plan(
        WriteHead::Delete {
            table: "asset".to_string(),
            all: false,
        },
        vec![walk_step(
            Some(WalkStart {
                table: "folder".to_string(),
                ids: vec![Operand::Literal(Literal::Text("f1".to_string()))],
            }),
            None,
            Some(ParamOr::Param("d".to_string())),
        )],
    );
    assert_err_kind(
        &walk_depth_param,
        &PlanLimits::CRATE,
        ErrorKind::ParameterNotHere,
    );

    let walk_budget_param = write_plan(
        WriteHead::Delete {
            table: "asset".to_string(),
            all: false,
        },
        vec![stage(Step::Walk(WalkStep {
            start: Some(WalkStart {
                table: "folder".to_string(),
                ids: vec![Operand::Literal(Literal::Text("f1".to_string()))],
            }),
            options: WalkOptions {
                links: vec!["part_of".to_string()],
                direction: None,
                to: None,
                depth_from: None,
                depth: None,
                rule: None,
                path: false,
                budget: Some(WalkBudget {
                    rows: Some(ParamOr::Param("max_rows".to_string())),
                    bytes: None,
                    ms: None,
                }),
                alias: None,
            },
        }))],
    );
    assert_err_kind(
        &walk_budget_param,
        &PlanLimits::CRATE,
        ErrorKind::ParameterNotHere,
    );

    let bare_in_set = write_plan(
        WriteHead::Insert {
            table: "asset".to_string(),
        },
        vec![set_step(vec![(
            "name",
            SetValue::Operand(Operand::BareWord("foo".to_string())),
        )])],
    );
    assert_err_kind(&bare_in_set, &PlanLimits::CRATE, ErrorKind::BareWord);
}

#[test]
fn empty_conditions_and_required_empty_lists_fail_bad_shape() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Filter {
            filter: Condition::And(vec![]),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Filter {
            filter: Condition::Or(vec![]),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );

    for empty_step in [
        Step::Rename { map: vec![] },
        Step::Drop { columns: vec![] },
        Step::GroupBy { keys: vec![] },
        Step::Aggregate {
            keys: vec![],
            aggs: vec![],
        },
        Step::Sort { by: vec![] },
        Step::Cast { casts: vec![] },
        Step::Sheet {
            formulas: vec![],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: None,
        },
        Step::Transform {
            items: vec![],
            drop: vec![],
            replace: false,
        },
        Step::Match {
            columns: vec![],
            query: ParamOr::Value("q".to_string()),
            alias: None,
        },
        Step::Project {
            spec: ProjectSpec::Drop(vec![]),
        },
        Step::Set {
            assignments: vec![],
        },
        Step::Returning { columns: vec![] },
    ] {
        let plan = if matches!(empty_step, Step::Set { .. }) {
            write_plan(
                WriteHead::Insert {
                    table: "asset".to_string(),
                },
                vec![stage(empty_step)],
            )
        } else if matches!(empty_step, Step::Returning { .. }) {
            write_plan(
                WriteHead::Delete {
                    table: "asset".to_string(),
                    all: true,
                },
                vec![stage(empty_step)],
            )
        } else {
            read_plan(vec![stage(empty_step)])
        };
        assert_err_kind(&plan, &PlanLimits::CRATE, ErrorKind::BadShape);
    }
}

#[test]
fn numeric_bounds_for_limit_skip_top_sample_histogram() {
    assert!(
        read_plan(vec![
            stage(Step::Limit {
                n: ParamOr::Value(0),
            }),
            stage(Step::Skip {
                n: ParamOr::Value(0),
            }),
            stage(Step::TopPerGroup {
                n: ParamOr::Value(1),
                by: vec![order_field("id")],
                partition_by: vec![],
            }),
            stage(Step::Sample {
                size: SampleSize::Ratio(ParamOr::Value(1.0)),
                seed: None,
                method: None,
            }),
            stage(Step::Histogram {
                field: "price".to_string(),
                bins: ParamOr::Value(10_000),
                min: Some(ParamOr::Value(5.0)),
                max: Some(ParamOr::Value(5.0)),
                as_count: None,
                as_start: None,
                as_end: None,
            }),
        ])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Limit {
            n: ParamOr::Value(-1),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Skip {
            n: ParamOr::Value(-1),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::TopPerGroup {
            n: ParamOr::Value(0),
            by: vec![order_field("id")],
            partition_by: vec![],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    for bad_size in [
        SampleSize::Count(ParamOr::Value(0)),
        SampleSize::Count(ParamOr::Value(-3)),
        SampleSize::Ratio(ParamOr::Value(0.0)),
        SampleSize::Ratio(ParamOr::Value(-0.1)),
        SampleSize::Ratio(ParamOr::Value(1.1)),
        SampleSize::Ratio(ParamOr::Value(f64::NAN)),
        SampleSize::Ratio(ParamOr::Value(f64::INFINITY)),
    ] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Sample {
                size: bad_size,
                seed: None,
                method: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }

    for (bins, min, max) in [
        (0, None, None),
        (10_001, None, None),
        (10, Some(ParamOr::Value(10.0)), Some(ParamOr::Value(5.0))),
    ] {
        assert_err_kind(
            &read_plan(vec![stage(Step::Histogram {
                field: "price".to_string(),
                bins: ParamOr::Value(bins),
                min,
                max,
                as_count: None,
                as_start: None,
                as_end: None,
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }
}

#[test]
fn walk_point_cast_and_set_op_source_rules() {
    assert!(
        read_plan(vec![walk_step(
            None,
            Some(ParamOr::Value(0)),
            Some(ParamOr::Value(100)),
        )])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    assert_err_kind(
        &read_plan(vec![walk_step(None, None, Some(ParamOr::Value(0)))]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![walk_step(None, None, Some(ParamOr::Value(101)))]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![walk_step(
            None,
            Some(ParamOr::Value(5)),
            Some(ParamOr::Value(2)),
        )]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );

    assert!(
        read_plan(vec![near_step(
            NearTarget::Point(Point {
                lat: ParamOr::Value(-90.0),
                lon: ParamOr::Value(180.0),
            }),
            None,
            None,
        )])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    for (lat, lon) in [
        (90.1, 0.0),
        (-90.1, 0.0),
        (0.0, 180.1),
        (0.0, -180.1),
        (f64::NAN, 0.0),
        (0.0, f64::INFINITY),
    ] {
        assert_err_kind(
            &read_plan(vec![near_step(
                NearTarget::Point(Point {
                    lat: ParamOr::Value(lat),
                    lon: ParamOr::Value(lon),
                }),
                None,
                None,
            )]),
            &PlanLimits::CRATE,
            ErrorKind::BadValue,
        );
    }

    assert!(
        read_plan(vec![stage(Step::Cast {
            casts: vec![CastSpec {
                field: "a".to_string(),
                to: CastType::Int,
                on_error: Some(CastErrorMode::Fail),
            }],
        })])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
}

#[test]
fn merge_intersect_and_except_source_rules() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Merge { sources: vec![] })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Merge {
            sources: vec![vec![]],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Intersect {
            sources: vec![vec![tap_step()]],
            by: vec![],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
    assert!(
        read_plan(vec![stage(Step::Intersect {
            sources: vec![vec![], vec![tap_step()]],
            by: vec![],
        })])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
    assert!(
        read_plan(vec![stage(Step::Except {
            left: vec![],
            right: vec![],
            by: vec![],
        })])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
}

#[test]
fn aggregate_function_validation() {
    let all_17_aggs = [
        "COUNT",
        "COUNT_DISTINCT",
        "SUM",
        "AVG",
        "MIN",
        "MAX",
        "MEDIAN",
        "PERCENTILE",
        "VARIANCE",
        "STDEV",
        "FIRST",
        "LAST",
        "ARRAY_AGG",
        "STRING_AGG",
        "COUNTIF",
        "SUMIF",
        "EXPR",
    ];
    for (idx, func) in all_17_aggs.iter().enumerate() {
        let needs_expr = matches!(*func, "SUMIF" | "EXPR");
        let plan = read_plan(vec![stage(Step::Aggregate {
            keys: vec![],
            aggs: vec![AggSpec {
                func: (*func).to_string(),
                field: if needs_expr {
                    None
                } else {
                    Some("price".to_string())
                },
                expr: if needs_expr {
                    Some(Expr {
                        source: "price > 0".to_string(),
                        at: None,
                    })
                } else {
                    None
                },
                args: vec![],
                target: format!("out_{idx}"),
            }],
        })]);
        assert!(plan.check(&PlanLimits::CRATE).is_ok(), "failed for {func}");
    }

    assert_err_kind(
        &read_plan(vec![stage(Step::Aggregate {
            keys: vec![],
            aggs: vec![AggSpec {
                func: "BOGUS".to_string(),
                field: Some("price".to_string()),
                expr: None,
                args: vec![],
                target: "x".to_string(),
            }],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::UnknownFunction,
    );

    assert_err_kind(
        &read_plan(vec![stage(Step::Aggregate {
            keys: vec![],
            aggs: vec![AggSpec {
                func: "SUMIF".to_string(),
                field: Some("price".to_string()),
                expr: None,
                args: vec![],
                target: "s".to_string(),
            }],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadShape,
    );
}

#[test]
fn window_function_validation() {
    for func in ["row_number", "rank", "dense_rank"] {
        assert!(
            read_plan(vec![stage(Step::Window {
                func: func.to_string(),
                field: None,
                offset: None,
                default: None,
                partition_by: vec![],
                order_by: vec![order_field("id")],
                target: "w".to_string(),
            })])
            .check(&PlanLimits::CRATE)
            .is_ok()
        );
        assert_err_kind(
            &read_plan(vec![stage(Step::Window {
                func: func.to_string(),
                field: None,
                offset: None,
                default: None,
                partition_by: vec![],
                order_by: vec![],
                target: "w".to_string(),
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
    }

    for func in ["lag", "lead", "first_value", "last_value"] {
        assert!(
            read_plan(vec![stage(Step::Window {
                func: func.to_string(),
                field: Some("price".to_string()),
                offset: Some(ParamOr::Value(1)),
                default: None,
                partition_by: vec![],
                order_by: vec![],
                target: "w".to_string(),
            })])
            .check(&PlanLimits::CRATE)
            .is_ok()
        );
        assert_err_kind(
            &read_plan(vec![stage(Step::Window {
                func: func.to_string(),
                field: None,
                offset: Some(ParamOr::Value(1)),
                default: None,
                partition_by: vec![],
                order_by: vec![],
                target: "w".to_string(),
            })]),
            &PlanLimits::CRATE,
            ErrorKind::BadShape,
        );
    }

    assert_err_kind(
        &read_plan(vec![stage(Step::Window {
            func: "lag".to_string(),
            field: Some("price".to_string()),
            offset: Some(ParamOr::Value(0)),
            default: None,
            partition_by: vec![],
            order_by: vec![],
            target: "w".to_string(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Window {
            func: "ntile".to_string(),
            field: None,
            offset: None,
            default: None,
            partition_by: vec![],
            order_by: vec![order_field("id")],
            target: "w".to_string(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::UnknownFunction,
    );
}

#[test]
fn interval_parse_display_and_step_checks() {
    let parsed = Interval::parse("1h30m15s500ms250us100ns").expect("valid interval");
    assert_eq!(
        parsed.parts,
        vec![
            (1, TimeUnit::H),
            (30, TimeUnit::M),
            (15, TimeUnit::S),
            (500, TimeUnit::Ms),
            (250, TimeUnit::Us),
            (100, TimeUnit::Ns),
        ]
    );
    assert_eq!(parsed.to_string(), "1h30m15s500ms250us100ns");
    assert_eq!(Interval::parse("1d").expect("1d").to_string(), "1d");
    assert_eq!(Interval::parse("2w").expect("2w").to_string(), "2w");
    assert_eq!(Interval::parse("90s").expect("90s").to_string(), "90s");

    for bad in [
        "", "0s", "0d", "0w", "-1h", "1mo", "1y", "1d2h", "1w1d", "30m1h", "1h1h", "abc", "1", "h",
        "1h ", " 1h", "1s0ms",
    ] {
        assert_eq!(
            Interval::parse(bad),
            Err(ErrorKind::BadValue),
            "expected BadValue for interval {bad:?}"
        );
    }

    assert_err_kind(
        &read_plan(vec![stage(Step::TimeBucket {
            field: "at".to_string(),
            interval: ParamOr::Value("1mo".to_string()),
            target: "t".to_string(),
            tz: None,
            origin: None,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Gapfill {
            field: "at".to_string(),
            interval: ParamOr::Value("0m".to_string()),
            start: None,
            end: None,
            to: None,
            method: None,
            value: None,
            group_by: vec![],
            carry: vec![],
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
            direction: Some(AsofDir::Backward),
            tolerance: Some(ParamOr::Value("2d1h".to_string())),
            side: empty_join_side(),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::BadValue,
    );
}

#[test]
fn duplicate_rename_set_and_project_names_report_name_taken() {
    let swap = read_plan(vec![stage(Step::Rename {
        map: vec![
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "a".to_string()),
        ],
    })]);
    assert!(swap.check(&PlanLimits::CRATE).is_ok());

    assert_err_kind(
        &read_plan(vec![stage(Step::Rename {
            map: vec![
                ("a".to_string(), "x".to_string()),
                ("a".to_string(), "y".to_string()),
            ],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Rename {
            map: vec![
                ("a".to_string(), "x".to_string()),
                ("b".to_string(), "x".to_string()),
            ],
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &write_plan(
            WriteHead::Insert {
                table: "asset".to_string(),
            },
            vec![set_step(vec![
                ("a", SetValue::Operand(Operand::Literal(Literal::Int(1)))),
                ("a", SetValue::Operand(Operand::Literal(Literal::Int(2)))),
            ])],
        ),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Project {
            spec: ProjectSpec::Select(vec![
                SelectItem::Field {
                    field: "a".to_string(),
                    alias: Some("dup".to_string()),
                },
                SelectItem::Field {
                    field: "b".to_string(),
                    alias: Some("dup".to_string()),
                },
            ]),
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
}

#[test]
fn duplicate_sheet_transform_and_score_names_report_name_taken() {
    assert_err_kind(
        &read_plan(vec![stage(Step::Sheet {
            formulas: vec![
                SheetFormula {
                    target: "x".to_string(),
                    reduce: false,
                    expr: Expr {
                        source: "1".to_string(),
                        at: None,
                    },
                },
                SheetFormula {
                    target: "x".to_string(),
                    reduce: false,
                    expr: Expr {
                        source: "2".to_string(),
                        at: None,
                    },
                },
            ],
            on_error: SheetErrorMode::Fail,
            column_budget_bytes: None,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &read_plan(vec![stage(Step::Transform {
            items: vec![
                TransformItem::Copy {
                    target: "x".to_string(),
                    from: "a".to_string(),
                },
                TransformItem::Copy {
                    target: "x".to_string(),
                    from: "b".to_string(),
                },
            ],
            drop: vec![],
            replace: false,
        })]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert_err_kind(
        &read_plan(vec![
            match_step(None),
            near_step(NearTarget::Text("pump".to_string()), None, None),
        ]),
        &PlanLimits::CRATE,
        ErrorKind::NameTaken,
    );
    assert!(
        read_plan(vec![
            match_step(Some("m_score")),
            near_step(NearTarget::Text("pump".to_string()), None, Some("n_score")),
        ])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );

    assert!(
        read_plan(vec![
            stage(Step::FillNulls {
                columns: vec![],
                method: FillMethod::Value,
                value: Some(Operand::Literal(Literal::Int(0))),
                partition_by: vec![],
                order_by: vec![],
            }),
            stage(Step::Pivot {
                row_keys: vec![],
                column_key: "month".to_string(),
                value_field: "price".to_string(),
                aggregate: PivotFn::Sum,
                fill_value: None,
                prefix: None,
            }),
        ])
        .check(&PlanLimits::CRATE)
        .is_ok()
    );
}

#[test]
fn error_collection_stops_at_first_error_per_step_and_caps_at_20() {
    let steps: Vec<Stage> = (0..25)
        .map(|_| {
            stage(Step::Limit {
                n: ParamOr::Value(-1),
            })
        })
        .collect();
    let limits = PlanLimits {
        max_steps: 50,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };
    let errs = read_plan(steps)
        .check(&limits)
        .expect_err("expected errors");
    assert_eq!(errs.len(), 20);
    for (idx, err) in errs.iter().enumerate() {
        assert_eq!(err.kind, ErrorKind::BadValue);
        assert_eq!(err.step, Some(idx));
    }

    let single_step_multi = read_plan(vec![
        stage(Step::Histogram {
            field: "price".to_string(),
            bins: ParamOr::Value(0),
            min: Some(ParamOr::Value(10.0)),
            max: Some(ParamOr::Value(1.0)),
            as_count: Some("dup".to_string()),
            as_start: Some("dup".to_string()),
            as_end: None,
        }),
        stage(Step::Limit {
            n: ParamOr::Value(-1),
        }),
    ]);
    let errs2 = single_step_multi
        .check(&PlanLimits::CRATE)
        .expect_err("expected errors");
    assert_eq!(errs2.len(), 2);
    assert_eq!(errs2[0].step, Some(0));
    assert_eq!(errs2[1].step, Some(1));
}

#[test]
fn warnings_for_compared_with_null_and_groupby_unused() {
    let null_cmp = read_plan(vec![stage(Step::Filter {
        filter: eq_test("price", Operand::Literal(Literal::Null)),
    })]);
    let checked = null_cmp
        .check(&PlanLimits::CRATE)
        .expect("valid with warning");
    assert!(
        checked
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::ComparedWithNull)
    );

    let agg_no_keys = stage(Step::Aggregate {
        keys: vec![],
        aggs: vec![AggSpec {
            func: "COUNT".to_string(),
            field: Some("*".to_string()),
            expr: None,
            args: vec![],
            target: "n".to_string(),
        }],
    });
    let agg_with_keys = stage(Step::Aggregate {
        keys: vec!["other".to_string()],
        aggs: vec![AggSpec {
            func: "COUNT".to_string(),
            field: Some("*".to_string()),
            expr: None,
            args: vec![],
            target: "n".to_string(),
        }],
    });
    let gb = stage(Step::GroupBy {
        keys: vec!["site".to_string()],
    });

    let ok_direct = read_plan(vec![gb.clone(), agg_no_keys.clone()])
        .check(&PlanLimits::CRATE)
        .expect("valid");
    assert!(
        !ok_direct
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::GroupbyUnused)
    );

    let ok_tap = read_plan(vec![gb.clone(), tap_step(), agg_no_keys.clone()])
        .check(&PlanLimits::CRATE)
        .expect("valid");
    assert!(
        !ok_tap
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::GroupbyUnused)
    );

    let warn_end = read_plan(vec![gb.clone()])
        .check(&PlanLimits::CRATE)
        .expect("valid with warning");
    assert!(
        warn_end
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::GroupbyUnused)
    );

    let warn_between = read_plan(vec![gb.clone(), filter_step("a", 1), agg_no_keys])
        .check(&PlanLimits::CRATE)
        .expect("valid with warning");
    assert!(
        warn_between
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::GroupbyUnused)
    );

    let warn_override = read_plan(vec![gb, agg_with_keys])
        .check(&PlanLimits::CRATE)
        .expect("valid with warning");
    assert!(
        warn_override
            .warnings()
            .iter()
            .any(|w| w.kind == WarningKind::GroupbyUnused)
    );
}
