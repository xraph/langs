//! Additional spec tests for the last five uncovered branches.

use std::collections::BTreeMap;
use std::fmt::{self, Write};

use dql_lang::{
    CompareOp, Condition, FillMethod, Head, InList, Interval, Literal, Operand, ParamOr, Plan,
    PlanLimits, PlanOptions, Source, Stage, Step, TestOp, WalkDir, WalkOptions, WalkSource,
};

struct FailWriter;

impl Write for FailWriter {
    fn write_str(&mut self, _s: &str) -> fmt::Result {
        Err(fmt::Error)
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
fn valid_source_walk_head_passes_check() {
    let plan = Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Walk(WalkSource {
            table: "asset".to_string(),
            start: vec![Operand::Literal(Literal::Text("a1".to_string()))],
            options: WalkOptions {
                links: vec!["part_of".to_string()],
                direction: Some(WalkDir::Out),
                to: Some("asset".to_string()),
                depth_from: Some(ParamOr::Value(1)),
                depth: Some(ParamOr::Value(3)),
                rule: None,
                path: false,
                budget: None,
                alias: None,
            },
        })),
        pipe: Vec::new(),
    };
    assert!(plan.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn normalize_keeps_multi_child_or_and_in_list_param() {
    let cond = Condition::Or(vec![
        Condition::Test {
            field: "id".to_string(),
            op: TestOp::In {
                negated: false,
                list: InList::Param("ids".to_string()),
            },
            at: None,
        },
        Condition::Test {
            field: "site".to_string(),
            op: TestOp::Compare(CompareOp::Eq, Operand::BareWord("north".to_string())),
            at: None,
        },
    ]);
    let norm = read_plan(vec![Stage {
        id: None,
        from: None,
        step: Step::Filter { filter: cond },
        at: None,
    }])
    .normalize();

    assert_eq!(
        norm.pipe[0].step,
        Step::Filter {
            filter: Condition::Or(vec![
                Condition::Test {
                    field: "id".to_string(),
                    op: TestOp::In {
                        negated: false,
                        list: InList::Param("ids".to_string()),
                    },
                    at: None,
                },
                Condition::Test {
                    field: "site".to_string(),
                    op: TestOp::Compare(
                        CompareOp::Eq,
                        Operand::Literal(Literal::Text("north".to_string())),
                    ),
                    at: None,
                },
            ]),
        }
    );
}

#[test]
fn normalize_fill_nulls_non_value_keeps_none() {
    let norm = read_plan(vec![Stage {
        id: None,
        from: None,
        step: Step::FillNulls {
            columns: vec!["price".to_string()],
            method: FillMethod::Mean,
            value: None,
            partition_by: Vec::new(),
            order_by: Vec::new(),
        },
        at: None,
    }])
    .normalize();

    match &norm.pipe[0].step {
        Step::FillNulls { method, value, .. } => {
            assert_eq!(*method, FillMethod::Mean);
            assert_eq!(*value, None);
        }
        other => panic!("unexpected step: {other:?}"),
    }
}

#[test]
fn interval_display_propagates_write_error() {
    let interval = Interval::parse("1h30m").expect("valid interval");
    let mut writer = FailWriter;
    assert_eq!(write!(writer, "{interval}"), Err(fmt::Error));
}
