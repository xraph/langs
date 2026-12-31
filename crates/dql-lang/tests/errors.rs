//! Integration tests for error kinds, warning kinds, and error privacy.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;

use dql_lang::{
    CompareOp, Condition, DqlError, ErrorKind, Head, Literal, Operand, ParamOr, Place, Plan,
    PlanLimits, PlanOptions, RowsInput, SetValue, Source, Span, Stage, Step, TestOp, WarningKind,
    WriteHead,
};

const ALL_ERROR_KINDS: [(ErrorKind, &str, &str); 59] = [
    (ErrorKind::Unexpected, "unexpected", "LK101"),
    (ErrorKind::Missing, "missing", "LK102"),
    (ErrorKind::MissingSource, "missing_source", "LK103"),
    (ErrorKind::OpenText, "open_text", "LK104"),
    (ErrorKind::BadEscape, "bad_escape", "LK105"),
    (ErrorKind::BadNumber, "bad_number", "LK106"),
    (ErrorKind::BadDocument, "bad_document", "LK107"),
    (ErrorKind::UnknownStep, "unknown_step", "LK108"),
    (ErrorKind::UnknownOperator, "unknown_operator", "LK109"),
    (ErrorKind::UnknownWord, "unknown_word", "LK110"),
    (ErrorKind::BareWord, "bare_word", "LK111"),
    (ErrorKind::TooDeep, "too_deep", "LK112"),
    (ErrorKind::SourceTooLong, "source_too_long", "LK113"),
    (ErrorKind::BadShape, "bad_shape", "LK114"),
    (ErrorKind::BadValue, "bad_value", "LK115"),
    (ErrorKind::WrongPlace, "wrong_place", "LK116"),
    (ErrorKind::UnknownTable, "unknown_table", "LK117"),
    (ErrorKind::UnknownColumn, "unknown_column", "LK118"),
    (ErrorKind::AmbiguousColumn, "ambiguous_column", "LK119"),
    (ErrorKind::UnknownStage, "unknown_stage", "LK120"),
    (ErrorKind::UnknownFunction, "unknown_function", "LK121"),
    (ErrorKind::UnknownService, "unknown_service", "LK122"),
    (ErrorKind::UnknownLink, "unknown_link", "LK123"),
    (ErrorKind::NameTaken, "name_taken", "LK124"),
    (ErrorKind::TypeMismatch, "type_mismatch", "LK125"),
    (ErrorKind::BadExpression, "bad_expression", "LK126"),
    (ErrorKind::Circular, "circular", "LK127"),
    (ErrorKind::KeysNeeded, "keys_needed", "LK128"),
    (ErrorKind::WalkNeedsTo, "walk_needs_to", "LK129"),
    (ErrorKind::NeedsIndex, "needs_index", "LK130"),
    (ErrorKind::MissingPlugin, "missing_plugin", "LK131"),
    (ErrorKind::NotSupported, "not_supported", "LK132"),
    (ErrorKind::NotAllowedHere, "not_allowed_here", "LK133"),
    (ErrorKind::MissingParameter, "missing_parameter", "LK140"),
    (ErrorKind::ParameterType, "parameter_type", "LK141"),
    (ErrorKind::EmptyParameter, "empty_parameter", "LK142"),
    (ErrorKind::ParameterNotHere, "parameter_not_here", "LK178"),
    (ErrorKind::RowError, "row_error", "LK150"),
    (ErrorKind::CastFailed, "cast_failed", "LK151"),
    (ErrorKind::BadTime, "bad_time", "LK152"),
    (ErrorKind::AssertFailed, "assert_failed", "LK153"),
    (ErrorKind::NoRange, "no_range", "LK154"),
    (ErrorKind::Overflow, "overflow", "LK155"),
    (ErrorKind::HostFailed, "host_failed", "LK156"),
    (ErrorKind::HistoryGone, "history_gone", "LK157"),
    (ErrorKind::TooManyRows, "too_many_rows", "LK158"),
    (ErrorKind::LimitTime, "limit_time", "LK159"),
    (ErrorKind::LimitMemory, "limit_memory", "LK160"),
    (ErrorKind::LimitSize, "limit_size", "LK161"),
    (ErrorKind::LimitBudget, "limit_budget", "LK162"),
    (ErrorKind::Cancelled, "cancelled", "LK163"),
    (ErrorKind::NeedsFilter, "needs_filter", "LK170"),
    (ErrorKind::ReadOnly, "read_only", "LK171"),
    (ErrorKind::NotAllowed, "not_allowed", "LK172"),
    (ErrorKind::NotAUnique, "not_a_unique", "LK173"),
    (ErrorKind::NotUnique, "not_unique", "LK174"),
    (ErrorKind::ValueNeeded, "value_needed", "LK175"),
    (ErrorKind::NotSettable, "not_settable", "LK176"),
    (ErrorKind::WrongTable, "wrong_table", "LK177"),
];

const ALL_WARNING_KINDS: [(WarningKind, &str); 9] = [
    (WarningKind::UnknownKey, "unknown_key"),
    (WarningKind::UnusedParameter, "unused_parameter"),
    (WarningKind::BareWordIsColumn, "bare_word_is_column"),
    (WarningKind::ComparedWithNull, "compared_with_null"),
    (WarningKind::MayLeaveOutEmpties, "may_leave_out_empties"),
    (WarningKind::ColumnReplaced, "column_replaced"),
    (WarningKind::SeveralMatches, "several_matches"),
    (WarningKind::GroupbyUnused, "groupby_unused"),
    (WarningKind::CommentHidesSteps, "comment_hides_steps"),
];

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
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

#[test]
fn error_kind_names_and_codes_match_spec() {
    let mut names = BTreeSet::new();
    let mut codes = BTreeSet::new();
    for (kind, expected_name, expected_code) in ALL_ERROR_KINDS {
        assert_eq!(kind.name(), expected_name, "name mismatch for {kind:?}");
        assert_eq!(kind.code(), expected_code, "code mismatch for {kind:?}");
        assert!(names.insert(kind.name()), "duplicate name {expected_name}");
        assert!(codes.insert(kind.code()), "duplicate code {expected_code}");
    }
}

#[test]
fn warning_kind_names_match_spec() {
    let mut names = BTreeSet::new();
    for (kind, expected_name) in ALL_WARNING_KINDS {
        assert_eq!(kind.name(), expected_name, "name mismatch for {kind:?}");
        assert!(names.insert(kind.name()), "duplicate name {expected_name}");
    }
}

#[test]
fn dql_error_display_and_debug_match_and_implement_error() {
    let err = DqlError {
        kind: ErrorKind::BadValue,
        at: Some(Place::Text(Span {
            line: 2,
            column: 5,
            length: 4,
            offset: 18,
        })),
        step: Some(1),
        step_id: Some("check_step".to_string()),
        row: None,
        message: "limit must be at least 0".to_string(),
        suggestion: Some("use 0 or higher".to_string()),
        dtl: None,
    };

    let display = format!("{err}");
    let debug = format!("{err:?}");
    assert_eq!(display, debug);
    assert!(display.contains("LK115"), "missing code in: {display}");
    assert!(
        display.contains("limit must be at least 0"),
        "missing message in: {display}"
    );
    let as_std_error: &dyn Error = &err;
    assert_eq!(as_std_error.to_string(), display);
    assert!(as_std_error.source().is_none());
}

#[test]
fn check_errors_never_leak_literal_values_from_given_rows_set_or_conditions() {
    let secret_given = "SECRET_GIVEN_98421";
    let secret_cond = "SECRET_COND_77312";
    let secret_set = "SECRET_SET_55109";
    let secret_row = "SECRET_ROW_44098";

    let mut given = BTreeMap::new();
    given.insert("token".to_string(), Literal::Text(secret_given.to_string()));

    let mut row = BTreeMap::new();
    row.insert("note".to_string(), Literal::Text(secret_row.to_string()));

    let plan = Plan {
        params: Vec::new(),
        given,
        options: PlanOptions::default(),
        head: Head::Write(WriteHead::Update {
            table: "asset".to_string(),
            all: true,
        }),
        pipe: vec![
            stage(Step::Filter {
                filter: Condition::Test {
                    field: "name".to_string(),
                    op: TestOp::Compare(
                        CompareOp::Eq,
                        Operand::Literal(Literal::Text(secret_cond.to_string())),
                    ),
                    at: None,
                },
            }),
            stage(Step::Set {
                assignments: vec![
                    (
                        "a".to_string(),
                        SetValue::Operand(Operand::Literal(Literal::Text(secret_set.to_string()))),
                    ),
                    (
                        "a".to_string(),
                        SetValue::Operand(Operand::Literal(Literal::Text(secret_set.to_string()))),
                    ),
                ],
            }),
            stage(Step::Rows {
                input: RowsInput::List(vec![row]),
            }),
        ],
    };

    let errs = plan
        .check(&PlanLimits::CRATE)
        .expect_err("plan must fail checking");
    assert!(!errs.is_empty(), "expected at least one error");

    for err in &errs {
        let display = format!("{err}");
        let debug = format!("{err:?}");
        assert_eq!(display, debug);
        for secret in [secret_given, secret_cond, secret_set, secret_row] {
            assert!(
                !display.contains(secret),
                "Display leaked secret value {secret}: {display}"
            );
            assert!(
                !debug.contains(secret),
                "Debug leaked secret value {secret}: {debug}"
            );
        }
    }

    // Also test a read plan with an invalid interval alongside a secret literal in a condition.
    let secret_read = "SECRET_READ_LITERAL_66201";
    let read_err = read_plan(vec![
        stage(Step::Filter {
            filter: Condition::Test {
                field: "token".to_string(),
                op: TestOp::Compare(
                    CompareOp::Eq,
                    Operand::Literal(Literal::Text(secret_read.to_string())),
                ),
                at: None,
            },
        }),
        stage(Step::TimeBucket {
            field: "at".to_string(),
            interval: ParamOr::Value("0s".to_string()),
            target: "bucket".to_string(),
            tz: None,
            origin: None,
        }),
    ])
    .check(&PlanLimits::CRATE)
    .expect_err("bad interval must fail");
    assert_eq!(read_err[0].kind, ErrorKind::BadValue);
    let rendered = format!("{}", read_err[0]);
    assert!(!rendered.contains(secret_read));
    assert!(!rendered.contains("0s") || rendered.contains("LK115"));
}
