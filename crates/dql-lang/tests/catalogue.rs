//! Integration tests for the step catalogue and `PlanLimits`.

use dql_lang::{PlanLimits, StepKind, catalogue};

const CANONICAL_STEPS: [(StepKind, &str); 49] = [
    (StepKind::Filter, "filter"),
    (StepKind::Project, "project"),
    (StepKind::Rename, "rename"),
    (StepKind::Drop, "drop"),
    (StepKind::Compute, "compute"),
    (StepKind::Sheet, "sheet"),
    (StepKind::Transform, "transform"),
    (StepKind::Cast, "cast"),
    (StepKind::DropNulls, "dropNulls"),
    (StepKind::FillNulls, "fillNulls"),
    (StepKind::Flatten, "flatten"),
    (StepKind::UnnestObject, "unnestObject"),
    (StepKind::Nest, "nest"),
    (StepKind::Pivot, "pivot"),
    (StepKind::Unpivot, "unpivot"),
    (StepKind::Distinct, "distinct"),
    (StepKind::Dedupe, "dedupe"),
    (StepKind::Sample, "sample"),
    (StepKind::Assert, "assert"),
    (StepKind::TimeBucket, "timeBucket"),
    (StepKind::Gapfill, "gapfill"),
    (StepKind::Sort, "sort"),
    (StepKind::Limit, "limit"),
    (StepKind::Skip, "skip"),
    (StepKind::TopPerGroup, "topPerGroup"),
    (StepKind::GroupBy, "groupBy"),
    (StepKind::Aggregate, "aggregate"),
    (StepKind::Histogram, "histogram"),
    (StepKind::Window, "window"),
    (StepKind::Lookup, "lookup"),
    (StepKind::Join, "join"),
    (StepKind::AsofJoin, "asofJoin"),
    (StepKind::CrossJoin, "crossJoin"),
    (StepKind::Intersect, "intersect"),
    (StepKind::Except, "except"),
    (StepKind::Merge, "merge"),
    (StepKind::Branch, "branch"),
    (StepKind::Tap, "tap"),
    (StepKind::CallFunction, "callFunction"),
    (StepKind::CallApp, "callApp"),
    (StepKind::Algo, "algo"),
    (StepKind::AsOf, "asOf"),
    (StepKind::Match, "match"),
    (StepKind::Near, "near"),
    (StepKind::Walk, "walk"),
    (StepKind::With, "with"),
    (StepKind::Set, "set"),
    (StepKind::Rows, "rows"),
    (StepKind::Returning, "returning"),
];

#[test]
fn catalogue_lists_all_49_steps_in_canonical_order() {
    let entries = catalogue();
    assert_eq!(entries.len(), CANONICAL_STEPS.len());
    for (entry, (expected_kind, expected_op)) in entries.iter().zip(CANONICAL_STEPS.iter()) {
        assert_eq!(entry.kind, *expected_kind);
        assert_eq!(entry.op, *expected_op);
    }
}

#[test]
fn catalogue_includes_expected_aliases() {
    let entries = catalogue();
    let expected_aliases: [(StepKind, &[&str]); 12] = [
        (StepKind::Filter, &["where"]),
        (StepKind::DropNulls, &["drop_nulls"]),
        (StepKind::FillNulls, &["fill_nulls"]),
        (StepKind::UnnestObject, &["unnest_object"]),
        (StepKind::TimeBucket, &["time_bucket"]),
        (StepKind::TopPerGroup, &["top_per_group"]),
        (StepKind::GroupBy, &["group_by"]),
        (StepKind::AsofJoin, &["asof_join"]),
        (StepKind::CrossJoin, &["cross_join"]),
        (StepKind::CallFunction, &["call_function"]),
        (StepKind::CallApp, &["call_app"]),
        (StepKind::AsOf, &["as_of"]),
    ];

    for (kind, required) in expected_aliases {
        let info = entries
            .iter()
            .find(|item| item.kind == kind)
            .expect("step must exist in catalogue");
        for alias in required {
            assert!(
                info.aliases.contains(alias),
                "step {kind:?} missing alias {alias}"
            );
        }
    }
}

#[test]
fn catalogue_flags_calls_out_lotaki_only_and_write_only() {
    let entries = catalogue();
    assert_eq!(entries.len(), 49);

    for info in entries {
        let expected_calls_out = matches!(
            info.kind,
            StepKind::CallFunction | StepKind::CallApp | StepKind::Algo
        );
        assert_eq!(
            info.calls_out, expected_calls_out,
            "calls_out mismatch for {:?}",
            info.kind
        );

        let expected_lotaki_only = matches!(
            info.kind,
            StepKind::AsOf | StepKind::Match | StepKind::Near | StepKind::Walk | StepKind::With
        );
        assert_eq!(
            info.lotaki_only, expected_lotaki_only,
            "lotaki_only mismatch for {:?}",
            info.kind
        );

        let expected_write_only = matches!(
            info.kind,
            StepKind::Set | StepKind::Rows | StepKind::Returning
        );
        assert_eq!(
            info.write_only, expected_write_only,
            "write_only mismatch for {:?}",
            info.kind
        );
    }
}

#[test]
fn catalogue_streams_flags_match_unambiguous_spec_steps() {
    let entries = catalogue();
    assert_eq!(entries.len(), 49);

    let always_streaming = [
        StepKind::Filter,
        StepKind::Project,
        StepKind::Rename,
        StepKind::Drop,
        StepKind::Compute,
        StepKind::Transform,
        StepKind::Cast,
        StepKind::DropNulls,
        StepKind::Flatten,
        StepKind::Unpivot,
        StepKind::Distinct,
        StepKind::TimeBucket,
        StepKind::Limit,
        StepKind::Skip,
        StepKind::Lookup,
        StepKind::CrossJoin,
        StepKind::Tap,
        StepKind::Match,
        StepKind::Near,
        StepKind::With,
    ];
    let never_streaming = [
        StepKind::UnnestObject,
        StepKind::Nest,
        StepKind::Pivot,
        StepKind::Sample,
        StepKind::Gapfill,
        StepKind::Sort,
        StepKind::TopPerGroup,
        StepKind::Aggregate,
        StepKind::Histogram,
        StepKind::Window,
        StepKind::Intersect,
        StepKind::Except,
        StepKind::Algo,
    ];

    for kind in always_streaming {
        let info = entries
            .iter()
            .find(|item| item.kind == kind)
            .expect("step must exist in catalogue");
        assert!(info.streams, "expected {kind:?} to stream");
    }

    for kind in never_streaming {
        let info = entries
            .iter()
            .find(|item| item.kind == kind)
            .expect("step must exist in catalogue");
        assert!(!info.streams, "expected {kind:?} not to stream");
    }
}

#[test]
fn from_op_matches_exact_canonical_spellings_only() {
    for (kind, op) in CANONICAL_STEPS {
        assert_eq!(StepKind::from_op(op), Some(kind), "from_op({op}) failed");
    }
    assert_eq!(StepKind::from_op("unknown_step"), None);
    assert_eq!(StepKind::from_op("FILTER"), None);
    assert_eq!(StepKind::from_op("drop_nulls"), None);
    assert_eq!(StepKind::from_op(""), None);
}

#[test]
fn from_text_word_accepts_canonical_names_and_aliases() {
    for (kind, op) in CANONICAL_STEPS {
        assert_eq!(
            StepKind::from_text_word(op),
            Some(kind),
            "from_text_word({op}) failed"
        );
    }

    let aliases = [
        ("where", StepKind::Filter),
        ("filter", StepKind::Filter),
        ("select", StepKind::Project),
        ("drop_nulls", StepKind::DropNulls),
        ("fill_nulls", StepKind::FillNulls),
        ("unnest_object", StepKind::UnnestObject),
        ("time_bucket", StepKind::TimeBucket),
        ("top_per_group", StepKind::TopPerGroup),
        ("group_by", StepKind::GroupBy),
        ("asof_join", StepKind::AsofJoin),
        ("cross_join", StepKind::CrossJoin),
        ("call_function", StepKind::CallFunction),
        ("call_app", StepKind::CallApp),
        ("as_of", StepKind::AsOf),
    ];
    for (word, kind) in aliases {
        assert_eq!(
            StepKind::from_text_word(word),
            Some(kind),
            "from_text_word({word}) failed"
        );
    }

    assert_eq!(StepKind::from_text_word("bogus"), None);
    assert_eq!(StepKind::from_text_word(""), None);
}

#[test]
fn plan_limits_constants_match_spec() {
    assert_eq!(
        PlanLimits::CRATE,
        PlanLimits {
            max_steps: 32,
            max_pipe_depth: 8,
            max_condition_depth: 64,
        }
    );
    assert_eq!(
        PlanLimits::LOTAKI,
        PlanLimits {
            max_steps: 100,
            max_pipe_depth: 8,
            max_condition_depth: 64,
        }
    );
}
