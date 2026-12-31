//! Extra spec tests for valid `walk` budget and parameterized `depth` bounds.

use std::collections::BTreeMap;

use dql_lang::{
    Head, ParamOr, Plan, PlanLimits, PlanOptions, Source, Stage, Step, WalkBudget, WalkDir,
    WalkOptions, WalkStep,
};

fn read_plan(step: Step) -> Plan {
    Plan {
        params: Vec::new(),
        given: BTreeMap::new(),
        options: PlanOptions::default(),
        head: Head::Source(Source::Dataset("asset".to_string())),
        pipe: vec![Stage {
            id: None,
            from: None,
            step,
            at: None,
        }],
    }
}

fn walk_with(
    depth_from: Option<ParamOr<i64>>,
    depth: Option<ParamOr<i64>>,
    budget: Option<WalkBudget>,
) -> Plan {
    read_plan(Step::Walk(WalkStep {
        start: None,
        options: WalkOptions {
            links: vec!["part_of".to_string()],
            direction: Some(WalkDir::Out),
            to: None,
            depth_from,
            depth,
            rule: None,
            path: false,
            budget,
            alias: None,
        },
    }))
}

#[test]
fn walk_with_valid_non_negative_budget_passes_check() {
    let positive = walk_with(
        None,
        None,
        Some(WalkBudget {
            rows: Some(ParamOr::Value(10)),
            bytes: Some(ParamOr::Value(1024)),
            ms: Some(ParamOr::Value(100)),
        }),
    );
    assert!(positive.check(&PlanLimits::CRATE).is_ok());

    let zero_boundary = walk_with(
        None,
        None,
        Some(WalkBudget {
            rows: Some(ParamOr::Value(0)),
            bytes: Some(ParamOr::Value(0)),
            ms: Some(ParamOr::Value(0)),
        }),
    );
    assert!(zero_boundary.check(&PlanLimits::CRATE).is_ok());
}

#[test]
fn walk_with_concrete_depth_from_and_param_depth_defers_comparison() {
    let plan = walk_with(
        Some(ParamOr::Value(5)),
        Some(ParamOr::Param("d".to_string())),
        None,
    );
    assert!(plan.check(&PlanLimits::CRATE).is_ok());
}
