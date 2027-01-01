//! Integration tests for the pure in-memory Go-vs-Rust DQL diff engine.

use std::collections::BTreeMap;

use dql_lang::{
    Expr, Plan, SheetErrorMode, SheetFormula, Stage, Step, TextLimits, WarningKind, read_text,
};
use dql_sql::diff::MAX_JSON_DEPTH;
use dql_sql::{
    DiffKind, DiffOptions, GoError, GoResponse, GoRunResult, JsonValue, QueryInput, RowDiff,
    RustOutcome, RustRunResult, build_report, classify_diff, compare_plan, compare_query,
    compare_rows, format_json, format_report_json, format_report_text, parse_go_response_line,
    parse_json, redact_query_snippet,
};

fn obj(entries: Vec<(&str, JsonValue)>) -> BTreeMap<String, JsonValue> {
    entries
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

fn j_obj(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(obj(entries))
}

fn parse_plan(text: &str) -> Plan {
    read_text(text, &TextLimits::CRATE)
        .expect("valid DQL text")
        .plan
}

fn parse_obj(text: &str) -> BTreeMap<String, JsonValue> {
    let parsed = parse_json(text, MAX_JSON_DEPTH).expect("valid json object");
    match &parsed {
        JsonValue::Object(map) => map.clone(),
        other => panic!("expected object, got {other:?}"),
    }
}

fn run_ok(rows: Vec<BTreeMap<String, JsonValue>>) -> GoRunResult {
    GoRunResult {
        ok: true,
        rows: Some(rows),
        columns: None,
        error: None,
    }
}

fn rust_run_ok(rows: Vec<BTreeMap<String, JsonValue>>) -> RustRunResult {
    RustRunResult {
        ok: true,
        rows: Some(rows),
        columns: None,
        error_kind: None,
    }
}

fn go_with_runs(in_mem: Option<GoRunResult>, sql: Option<GoRunResult>) -> GoResponse {
    GoResponse {
        parse_ok: true,
        doc: None,
        standard_text: None,
        parse_error: None,
        warnings: Vec::new(),
        in_memory: in_mem,
        through_sql: sql,
    }
}

fn rust_with_plan(plan: Plan, run: Option<RustRunResult>) -> RustOutcome {
    RustOutcome {
        parse_ok: true,
        plan: Some(plan),
        parse_error_kind: None,
        warnings: Vec::new(),
        run,
    }
}

fn matched_diff() -> RowDiff {
    RowDiff {
        matched: true,
        first_mismatch: None,
        reason: None,
        expected_sample: None,
        actual_sample: None,
    }
}

fn mismatched_diff() -> RowDiff {
    RowDiff {
        matched: false,
        first_mismatch: Some(0),
        reason: Some("value mismatch".into()),
        expected_sample: None,
        actual_sample: None,
    }
}

#[test]
fn json_round_trips_all_types_and_sorts_object_keys() {
    let inputs = [
        ("null", JsonValue::Null),
        ("true", JsonValue::Bool(true)),
        ("false", JsonValue::Bool(false)),
        ("0", JsonValue::Int(0)),
        ("-1", JsonValue::Int(-1)),
        ("9007199254740993", JsonValue::Int(9_007_199_254_740_993)),
        ("9223372036854775807", JsonValue::Int(i64::MAX)),
        ("-9223372036854775808", JsonValue::Int(i64::MIN)),
        ("1.5", JsonValue::Float(1.5)),
        ("1e20", JsonValue::Float(1e20)),
        (
            r#""\"\\\/\b\f\n\r\t\u0041\uD83D\uDE00""#,
            JsonValue::String("\"\\/\x08\x0c\n\r\tA😀".into()),
        ),
    ];
    for (raw, expected) in inputs {
        let parsed = parse_json(raw, MAX_JSON_DEPTH).expect("valid json");
        assert_eq!(parsed, expected, "raw={raw}");
        let formatted = format_json(&parsed);
        let reparsed = parse_json(&formatted, MAX_JSON_DEPTH).expect("round-trip parse");
        assert_eq!(reparsed, expected, "formatted={formatted}");
    }

    let neg_zero = parse_json("-0.0", MAX_JSON_DEPTH).expect("parse -0.0");
    match neg_zero {
        JsonValue::Float(f) => assert!(f.is_sign_negative()),
        other => panic!("expected Float(-0.0), got {other:?}"),
    }
    let formatted_nz = format_json(&JsonValue::Float(-0.0));
    match parse_json(&formatted_nz, MAX_JSON_DEPTH).expect("reparse -0.0") {
        JsonValue::Float(f) => assert!(f.is_sign_negative()),
        other => panic!("expected Float(-0.0) after round-trip, got {other:?}"),
    }

    let nested = parse_json(r#"{"z":[1,{"b":true,"a":null}],"a":"hi"}"#, MAX_JSON_DEPTH)
        .expect("nested object");
    assert_eq!(
        format_json(&nested),
        r#"{"a":"hi","z":[1,{"a":null,"b":true}]}"#
    );
}

#[test]
fn json_rejects_malformed_inputs_and_depth_overflow() {
    let bad_inputs = [
        "",
        "   ",
        "1 2",
        "true false",
        "{}{}",
        "null x",
        r#"{"a":1,"a":2}"#,
        r#""\x""#,
        r#""\a""#,
        r#""\u123""#,
        r#""\u123g""#,
        "\"\\",
        "\"a\nb\"",
        "\"a\tb\"",
        "\"a\0b\"",
        "\"a\u{001f}b\"",
        r#""\uD800""#,
        r#""\uDC00""#,
        r#""\uD83D\u0041""#,
        r#""\uD83Dx""#,
        "01",
        "-01",
        "00",
        "+1",
        ".5",
        "1.",
        "1e",
        "1e+",
        "-",
        "9223372036854775808",
        "-9223372036854775809",
        "1e309",
    ];
    for bad in bad_inputs {
        let err = parse_json(bad, MAX_JSON_DEPTH).expect_err("should reject malformed json");
        assert!(!err.message.is_empty(), "empty error for {bad:?}");
    }

    // Secret values never leak into DiffError messages.
    let err = parse_json(r#"{"k":"SECRET_JSON_CANARY" "#, MAX_JSON_DEPTH)
        .expect_err("unterminated object");
    assert!(!err.message.contains("SECRET_JSON_CANARY"));

    // Depth boundary for arrays and objects.
    let arr5 = format!("{}1{}", "[".repeat(5), "]".repeat(5));
    assert!(parse_json(&arr5, 4).is_err());
    assert!(parse_json(&arr5, 5).is_ok());
    let obj5 = r#"{"a":{"a":{"a":{"a":{"a":1}}}}}"#;
    assert!(parse_json(obj5, 4).is_err());
    assert!(parse_json(obj5, 5).is_ok());
}

#[test]
fn parse_go_response_line_accepts_parse_only_and_full_run() {
    let parse_only = r#"{"schema_version":1,"parse_ok":true,"doc":{"mode":"pipe","from":"asset","pipe":[]},"standard_text":"source asset","parse_error":null,"warnings":["unused_parameter"],"in_memory":null,"through_sql":null}"#;
    let resp = parse_go_response_line(parse_only).expect("valid parse-only response");
    assert!(resp.parse_ok);
    assert!(resp.doc.is_some());
    assert_eq!(resp.standard_text.as_deref(), Some("source asset"));
    assert!(resp.parse_error.is_none());
    assert_eq!(resp.warnings, vec!["unused_parameter".to_string()]);
    assert!(resp.in_memory.is_none());
    assert!(resp.through_sql.is_none());

    let full_run = r#"{"schema_version":1,"parse_ok":false,"doc":null,"standard_text":null,"parse_error":{"kind":"unexpected","at":"1:4","message":"bad token"},"warnings":[{"kind":"compared_with_null"}],"in_memory":{"ok":true,"rows":[{"id":1}],"columns":["id"],"error":null},"through_sql":{"ok":false,"rows":null,"columns":null,"error":{"kind":"host_failed"}}}"#;
    let resp = parse_go_response_line(full_run).expect("valid full run response");
    assert!(!resp.parse_ok);
    assert_eq!(
        resp.parse_error,
        Some(GoError {
            kind: "unexpected".into(),
            at: Some("1:4".into()),
            message: Some("bad token".into()),
        })
    );
    assert_eq!(resp.warnings, vec!["compared_with_null".to_string()]);
    let in_mem = resp.in_memory.expect("in_memory present");
    assert!(in_mem.ok);
    assert_eq!(in_mem.columns, Some(vec!["id".into()]));
    let sql = resp.through_sql.expect("through_sql present");
    assert!(!sql.ok);
    assert_eq!(
        sql.error,
        Some(GoError {
            kind: "host_failed".into(),
            at: None,
            message: None,
        })
    );
}

#[test]
fn parse_go_response_line_rejects_invalid_schema_missing_fields_and_bad_types() {
    let invalid_lines = [
        // Wrong or missing schema_version.
        r#"{"schema_version":0,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":2,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1.0,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":"1","parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        // Trailing token.
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null} {}"#,
        // Missing each required top-level field.
        r#"{"schema_version":1,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null}"#,
        // Missing each field inside non-null in_memory.
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"rows":[],"columns":[],"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"columns":[],"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":[],"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":[],"columns":[]},"through_sql":null}"#,
        // Missing each field inside non-null through_sql.
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":{"rows":[],"columns":[],"error":null}}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":{"ok":true,"columns":[],"error":null}}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":{"ok":true,"rows":[],"error":null}}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":{"ok":true,"rows":[],"columns":[]}}"#,
        // Wrong field types.
        r#"{"schema_version":1,"parse_ok":"true","doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":[],"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":42,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":"bad","warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":{"at":"1:1"},"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":{"kind":"x","at":1},"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":{"kind":"x","message":1},"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":"oops","in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[123],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":[],"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":true}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":1,"rows":null,"columns":null,"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":{},"columns":null,"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":[1],"columns":null,"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":[1],"error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":null,"error":{}},"through_sql":null}"#,
        // Non-object roots, duplicate keys, unknown top-level key.
        "[]",
        "null",
        "\"hi\"",
        "1",
        r#"{"schema_version":1,"parse_ok":true,"parse_ok":false,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":null,"through_sql":null,"extra":1}"#,
    ];
    for line in invalid_lines {
        assert!(
            parse_go_response_line(line).is_err(),
            "expected rejection for: {line}"
        );
    }
}

#[test]
fn compare_plan_normalizes_classic_and_pipe_and_rejects_unknown_keys() {
    let classic_doc = parse_obj(
        r#"{"from":"asset","where":{"field":"price","op":">","value":5},"orderBy":[{"field":"id","dir":"desc"}],"limit":10,"offset":1,"select":["id"]}"#,
    );
    let pipe_plan =
        parse_plan("source asset | where price > 5 | sort id desc | skip 1 | limit 10 | select id");
    assert_eq!(compare_plan(&classic_doc, &pipe_plan), Ok(true));

    // Bare-word operand matches quoted string literal in Go pipe doc.
    let pipe_doc = parse_obj(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"filter","where":{"field":"site","op":"==","value":"north"}}]}"#,
    );
    let bare_plan = parse_plan("source asset | where site == north");
    assert_eq!(compare_plan(&pipe_doc, &bare_plan), Ok(true));

    // Semantically different plans return Ok(false).
    let diff_plan = parse_plan("source asset | limit 5");
    let limit_doc = parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit","n":10}]}"#);
    assert_eq!(compare_plan(&limit_doc, &diff_plan), Ok(false));

    // Unknown key in Go doc is rejected via UnknownKeyPolicy::Error.
    let unknown_key_doc =
        parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[],"bogus_field":true}"#);
    assert!(compare_plan(&unknown_key_doc, &diff_plan).is_err());

    // Invalid Go doc fails closed with Err.
    let invalid_doc = parse_obj(r#"{"mode":"pipe"}"#);
    assert!(compare_plan(&invalid_doc, &diff_plan).is_err());
}

#[test]
fn compare_rows_covers_nulls_tagged_scalars_tolerance_and_ordering() {
    let opts = DiffOptions::new();

    // Missing key == null on both sides and nested objects.
    let exp = vec![obj(vec![
        ("a", JsonValue::Null),
        ("nested", j_obj(vec![("x", JsonValue::Null)])),
    ])];
    let act = vec![obj(vec![("nested", j_obj(vec![]))])];
    assert!(compare_rows(&exp, &act, false, &opts).matched);
    assert!(compare_rows(&act, &exp, false, &opts).matched);

    // Exact 64-bit integer tag {"$int": "..."}.
    let big_tag = j_obj(vec![("$int", JsonValue::String("9007199254740993".into()))]);
    let big_int = JsonValue::Int(9_007_199_254_740_993);
    let off_by_one = JsonValue::Int(9_007_199_254_740_992);
    let as_float = JsonValue::Float(9_007_199_254_740_992.0);
    assert!(
        compare_rows(
            &[obj(vec![("n", big_tag.clone())])],
            &[obj(vec![("n", big_int)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("n", big_tag.clone())])],
            &[obj(vec![("n", off_by_one)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("n", big_tag)])],
            &[obj(vec![("n", as_float)])],
            false,
            &opts
        )
        .matched
    );
    let bad_int = j_obj(vec![("$int", JsonValue::String("nope".into()))]);
    assert!(
        !compare_rows(
            &[obj(vec![("n", bad_int.clone())])],
            &[obj(vec![("n", JsonValue::Int(0))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("n", bad_int.clone())])],
            &[obj(vec![("n", bad_int)])],
            false,
            &opts
        )
        .matched
    );

    // Tagged special floats {"$float": "NaN" | "Infinity" | "-Infinity"}.
}

#[test]
fn compare_rows_handles_tagged_floats_and_neg_zero() {
    let opts = DiffOptions::new();

    // Tagged special floats {"$float": "NaN" | "Infinity" | "-Infinity"}.
    let nan = j_obj(vec![("$float", JsonValue::String("NaN".into()))]);
    let pos_inf = j_obj(vec![("$float", JsonValue::String("Infinity".into()))]);
    let neg_inf = j_obj(vec![("$float", JsonValue::String("-Infinity".into()))]);
    let bad_flt = j_obj(vec![("$float", JsonValue::String("bogus".into()))]);
    assert!(
        compare_rows(
            &[obj(vec![("f", nan.clone())])],
            &[obj(vec![("f", nan.clone())])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("f", pos_inf.clone())])],
            &[obj(vec![("f", pos_inf.clone())])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("f", pos_inf)])],
            &[obj(vec![("f", neg_inf)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("f", nan)])],
            &[obj(vec![("f", JsonValue::Float(0.0))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("f", bad_flt.clone())])],
            &[obj(vec![("f", bad_flt)])],
            false,
            &opts
        )
        .matched
    );

    // -0.0 == 0.0.
    assert!(
        compare_rows(
            &[obj(vec![("f", JsonValue::Float(-0.0))])],
            &[obj(vec![("f", JsonValue::Float(0.0))])],
            false,
            &opts
        )
        .matched
    );
}

#[test]
fn compare_rows_handles_datetimes_tolerance_ordering_and_types() {
    let opts = DiffOptions::new();

    // Tagged timestamps {"$datetime": "..."} compare by instant across offsets.
    let dt_z = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-01-01T12:00:00Z".into()),
    )]);
    let dt_p2 = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-01-01T14:00:00+02:00".into()),
    )]);
    let dt_m5 = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-01-01T07:00:00-05:00".into()),
    )]);
    let dt_nano_a = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-01-01T12:00:00.123456789Z".into()),
    )]);
    let dt_nano_b = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-01-01T12:00:00.123456788Z".into()),
    )]);
    let dt_leap_a = j_obj(vec![(
        "$datetime",
        JsonValue::String("2024-02-29T23:30:00Z".into()),
    )]);
    let dt_leap_b = j_obj(vec![(
        "$datetime",
        JsonValue::String("2024-03-01T01:30:00+02:00".into()),
    )]);
    let dt_bad = j_obj(vec![("$datetime", JsonValue::String("not-a-date".into()))]);
    let dt_bad_leap = j_obj(vec![(
        "$datetime",
        JsonValue::String("2025-02-29T00:00:00Z".into()),
    )]);
    assert!(
        compare_rows(
            &[obj(vec![("t", dt_z.clone())])],
            &[obj(vec![("t", dt_p2)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("t", dt_z)])],
            &[obj(vec![("t", dt_m5)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("t", dt_nano_a)])],
            &[obj(vec![("t", dt_nano_b)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("t", dt_leap_a)])],
            &[obj(vec![("t", dt_leap_b)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("t", dt_bad.clone())])],
            &[obj(vec![("t", dt_bad)])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("t", dt_bad_leap.clone())])],
            &[obj(vec![("t", dt_bad_leap)])],
            false,
            &opts
        )
        .matched
    );
}

#[test]
fn compare_rows_checks_float_tolerance_ordering_and_cross_types() {
    let opts = DiffOptions::new();

    // Float tolerance: 1e-9 * max(1.0, |a|, |b|).
    assert!(
        compare_rows(
            &[obj(vec![("f", JsonValue::Float(0.0))])],
            &[obj(vec![("f", JsonValue::Float(5e-10))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("f", JsonValue::Float(0.0))])],
            &[obj(vec![("f", JsonValue::Float(1.1e-9))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("f", JsonValue::Float(1e12))])],
            &[obj(vec![("f", JsonValue::Float(1e12 + 500.0))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("f", JsonValue::Float(1e12))])],
            &[obj(vec![("f", JsonValue::Float(1e12 + 1500.0))])],
            false,
            &opts
        )
        .matched
    );
}

#[test]
fn compare_rows_handles_ordering_arrays_and_cross_types() {
    let opts = DiffOptions::new();

    // Ordered vs unordered row matching, tolerance inside unordered, length mismatch, nested arrays.
    let r1 = obj(vec![
        ("id", JsonValue::Int(1)),
        ("v", JsonValue::Float(1.0)),
    ]);
    let r2 = obj(vec![
        ("id", JsonValue::Int(2)),
        ("v", JsonValue::Float(2.0)),
    ]);
    let r1_close = obj(vec![
        ("id", JsonValue::Int(1)),
        ("v", JsonValue::Float(1.0 + 5e-10)),
    ]);
    assert!(
        !compare_rows(
            &[r1.clone(), r2.clone()],
            &[r2.clone(), r1.clone()],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[r1.clone(), r2.clone()],
            &[r2.clone(), r1_close],
            true,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[r1.clone(), r1.clone(), r2.clone()],
            &[r1.clone(), r2.clone(), r2.clone()],
            true,
            &opts
        )
        .matched
    );
    assert!(!compare_rows(&[r1.clone(), r2], &[r1], true, &opts).matched);
    assert!(
        !compare_rows(
            &[obj(vec![(
                "arr",
                JsonValue::Array(vec![JsonValue::Int(1), JsonValue::Int(2)])
            )])],
            &[obj(vec![(
                "arr",
                JsonValue::Array(vec![JsonValue::Int(2), JsonValue::Int(1)])
            )])],
            true,
            &opts
        )
        .matched
    );

    // Cross-type distinctions: Int vs Float, Bool vs Int vs Null vs String.
    let unequal_pairs = [
        (JsonValue::Int(1), JsonValue::Float(1.0)),
        (JsonValue::Bool(true), JsonValue::Int(1)),
        (JsonValue::Bool(false), JsonValue::Int(0)),
        (JsonValue::Bool(false), JsonValue::Null),
        (JsonValue::Int(1), JsonValue::String("1".into())),
        (JsonValue::Null, JsonValue::String(String::new())),
    ];
    for (left, right) in unequal_pairs {
        assert!(
            !compare_rows(
                &[obj(vec![("v", left.clone())])],
                &[obj(vec![("v", right.clone())])],
                false,
                &opts
            )
            .matched,
            "expected {left:?} != {right:?}"
        );
    }
}

#[test]
fn classify_diff_matches_narrow_q1_q2_and_q44_rules() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];

    // Match and Unexpected basics.
    let simple_plan = parse_plan("source asset | limit 5");
    let go_same = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_a.clone())));
    let rust_same = rust_with_plan(simple_plan.clone(), Some(rust_run_ok(rows_a.clone())));
    assert_eq!(
        classify_diff(
            Some(&simple_plan),
            true,
            Some(true),
            &go_same,
            &rust_same,
            Some(&ok),
            Some(&ok)
        ),
        DiffKind::Match
    );
    assert_eq!(
        classify_diff(
            Some(&simple_plan),
            false,
            None,
            &go_same,
            &rust_same,
            None,
            None
        ),
        DiffKind::Unexpected
    );

    // Q1 positive: in_memory != through_sql, Rust matches through_sql, 3VL condition.
    let q1_plan = parse_plan("source asset | where a == null");
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b.clone())));
    let rust_sql = rust_with_plan(q1_plan.clone(), Some(rust_run_ok(rows_b.clone())));
    assert_eq!(
        classify_diff(
            Some(&q1_plan),
            true,
            Some(true),
            &go_split,
            &rust_sql,
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::KnownQ1
    );

    // Q1 negatives: IsNull-only, equal Go answers, Rust matches memory instead of SQL, no condition.
    let is_null_plan = parse_plan("source asset | where a is_null");
    assert_eq!(
        classify_diff(
            Some(&is_null_plan),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(is_null_plan.clone(), Some(rust_run_ok(rows_b.clone()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );
    assert_eq!(
        classify_diff(
            Some(&q1_plan),
            true,
            Some(true),
            &go_same,
            &rust_sql,
            Some(&bad),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
    assert_eq!(
        classify_diff(
            Some(&q1_plan),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(q1_plan.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
    assert_eq!(
        classify_diff(
            Some(&simple_plan),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(simple_plan.clone(), Some(rust_run_ok(rows_b.clone()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // Q2 shapes where in_memory matches Rust and through_sql differs.
}

fn id_rows(count: i64) -> Vec<BTreeMap<String, JsonValue>> {
    (0..count)
        .map(|i| obj(vec![("id", JsonValue::Int(i))]))
        .collect()
}

#[test]
fn classify_diff_matches_narrow_q2_rules() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_same = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_a.clone())));
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b.clone())));

    // Q2 shapes where in_memory matches Rust and through_sql differs.
    let q2_mem_ok_texts = [
        "source asset | limit 2 | limit 3",
        "source asset | skip 1 | skip 2",
        "source asset | sort id desc | sort price",
        "source asset | limit 2 | aggregate count(*) as c",
        "source asset | skip 3 | aggregate count(*) as c",
        "source asset | limit 2 | groupBy site | aggregate count(*) as c",
        "source asset | select id as price | where price == 4",
        "source asset | select id as price | aggregate sum(price) as s",
        "source asset | select id | where price == 10",
        "source asset | select id | sort price",
        "source asset | aggregate count(*) as c by site",
        "source asset | groupBy price | aggregate count(*) as c by site",
    ];
    for text in q2_mem_ok_texts {
        let plan = parse_plan(text);
        let rust = rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone())));
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust,
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::KnownQ2,
            "expected KnownQ2 for: {text}"
        );
    }

    // Q2: limit 0 (memory is wrong, through_sql matches Rust).
    let limit_zero = parse_plan("source asset | limit 0");
    assert_eq!(
        classify_diff(
            Some(&limit_zero),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(limit_zero.clone(), Some(rust_run_ok(Vec::new()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::KnownQ2
    );

    // Q2: sheet with reduce after a pushed step (wrong in memory too).
    let mut sheet_plan = parse_plan("source asset | where price > 0");
    sheet_plan.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Sheet {
            formulas: vec![SheetFormula {
                target: "total".into(),
                reduce: true,
                expr: Expr {
                    source: "sum(price)".into(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: None,
        },
        at: None,
    });
    assert_eq!(
        classify_diff(
            Some(&sheet_plan),
            true,
            Some(true),
            &go_same,
            &rust_with_plan(sheet_plan.clone(), Some(rust_run_ok(rows_b.clone()))),
            Some(&bad),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );

    // Q2: no-Limit pipe with through_sql.len() == 100 && rust.len() > 100.
    let no_limit = parse_plan("source asset | where price > 0");
    let rows_100 = id_rows(100);
    let rows_101 = id_rows(101);
    let go_capped = go_with_runs(Some(run_ok(rows_101.clone())), Some(run_ok(rows_100)));
    let rust_all = rust_with_plan(no_limit.clone(), Some(rust_run_ok(rows_101)));
    assert_eq!(
        classify_diff(
            Some(&no_limit),
            true,
            Some(true),
            &go_capped,
            &rust_all,
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );
}

#[test]
fn classify_diff_rejects_q2_negatives() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = id_rows(1);
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_same = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_a.clone())));
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b.clone())));
    let no_limit = parse_plan("source asset | where price > 0");
    let rows_100 = id_rows(100);
    let rows_101 = id_rows(101);
    let go_capped = go_with_runs(Some(run_ok(rows_101.clone())), Some(run_ok(rows_100)));
    let rust_all = rust_with_plan(no_limit.clone(), Some(rust_run_ok(rows_101.clone())));

    let rows_99 = id_rows(99);
    assert_eq!(
        classify_diff(
            Some(&no_limit),
            true,
            Some(true),
            &go_with_runs(Some(run_ok(rows_101.clone())), Some(run_ok(rows_99))),
            &rust_all,
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
    let has_limit = parse_plan("source asset | limit 200");
    assert_eq!(
        classify_diff(
            Some(&has_limit),
            true,
            Some(true),
            &go_capped,
            &rust_with_plan(has_limit.clone(), Some(rust_run_ok(rows_101))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
    for text in [
        "source asset | select id, price | where price == 10",
        "source asset | groupBy site | aggregate count(*) as c by site",
        "source asset | where price > 0",
    ] {
        let plan = parse_plan(text);
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone()))),
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::Unexpected,
            "expected Unexpected for: {text}"
        );
    }
    let mut sheet_no_reduce = parse_plan("source asset | where price > 0");
    sheet_no_reduce.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Sheet {
            formulas: vec![SheetFormula {
                target: "dbl".into(),
                reduce: false,
                expr: Expr {
                    source: "price * 2".into(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: None,
        },
        at: None,
    });
    assert_eq!(
        classify_diff(
            Some(&sheet_no_reduce),
            true,
            Some(true),
            &go_same,
            &rust_with_plan(sheet_no_reduce.clone(), Some(rust_run_ok(rows_b))),
            Some(&bad),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn classify_diff_matches_narrow_q44_rules() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    // Q44 positives: like/not_like/ilike/not_ilike with backslash.
    for text in [
        r"source asset | where name like 'a\\%b'",
        r"source asset | where name not_like 'a\\_b'",
        r"source asset | where name ilike 'a\\\\b'",
        r"source asset | where name not_ilike 'a\\%b'",
    ] {
        let plan = parse_plan(text);
        let rust = rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone())));
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust,
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::KnownQ44,
            "expected KnownQ44 for: {text}"
        );
    }

    // Q44 negatives: like without backslash, contains with backslash.
    for text in [
        "source asset | where name like 'a%b'",
        r"source asset | where name contains 'a\\b'",
    ] {
        let plan = parse_plan(text);
        let rust = rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone())));
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust,
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::Unexpected,
            "expected Unexpected for: {text}"
        );
    }
}

#[test]
fn q43_redaction_defaults_and_scrubbing_behavior() {
    let opts = DiffOptions::new();
    let def_opts = DiffOptions::default();
    assert_eq!(opts, def_opts);
    assert!(opts.redact_values);
    assert_eq!(opts.float_tolerance.to_bits(), 1e-9_f64.to_bits());
    assert!(!opts.strict);

    let snippet = redact_query_snippet(
        r#"source asset | where owner == 'SECRET_SINGLE' and tag == "SECRET_DOUBLE" and n > 987654321"#,
    );
    assert!(!snippet.contains("SECRET_SINGLE"));
    assert!(!snippet.contains("SECRET_DOUBLE"));
    assert!(!snippet.contains("987654321"));

    let json_snippet = redact_query_snippet(
        r#"{"from":"asset","where":{"field":"owner","op":"==","value":"SECRET_JSON_VAL"},"limit":987654321}"#,
    );
    assert!(json_snippet.contains("\"from\""));
    assert!(json_snippet.contains("\"where\""));
    assert!(json_snippet.contains("\"field\""));
    assert!(json_snippet.contains("\"op\""));
    assert!(json_snippet.contains("\"value\""));
    assert!(json_snippet.contains("\"limit\""));
    assert!(!json_snippet.contains("SECRET_JSON_VAL"));
    assert!(!json_snippet.contains("987654321"));
}

#[test]
fn q43_compare_query_redacts_and_opt_out_retains_values() {
    let opts = DiffOptions::new();

    let input = QueryInput {
        name: "sensitive_query".into(),
        query: r#"source asset | where owner == 'SECRET_SINGLE' and tag == "SECRET_DOUBLE" and n > 987654321"#.into(),
        params: obj(vec![("p", JsonValue::String("SECRET_PARAM_CANARY".into()))]),
        given: obj(vec![("g", JsonValue::String("SECRET_GIVEN_CANARY".into()))]),
        tenant: Some("SECRET_TENANT_CANARY".into()),
        unordered: false,
    };
    let go = GoResponse {
        parse_ok: true,
        doc: None,
        standard_text: None,
        parse_error: Some(GoError {
            kind: "unexpected".into(),
            at: None,
            message: Some("SECRET_GO_PARSE_CANARY".into()),
        }),
        warnings: Vec::new(),
        in_memory: Some(GoRunResult {
            ok: false,
            rows: Some(vec![obj(vec![(
                "owner",
                JsonValue::String("SECRET_CELL_EXP".into()),
            )])]),
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("SECRET_GO_RUN_CANARY".into()),
            }),
        }),
        through_sql: Some(run_ok(vec![obj(vec![(
            "owner",
            JsonValue::String("SECRET_CELL_EXP".into()),
        )])])),
    };
    let rust = rust_with_plan(
        parse_plan("source asset | where n > 0"),
        Some(rust_run_ok(vec![obj(vec![(
            "owner",
            JsonValue::String("SECRET_CELL_ACT".into()),
        )])])),
    );

    let redacted_cmp = compare_query(&input, &go, &rust, &opts);
    let report = build_report(vec![redacted_cmp.clone()], &opts);
    let text = format_report_text(&report);
    let json = format_report_json(&report);
    let cmp_dbg = format!("{redacted_cmp:?}");

    for canary in [
        "SECRET_SINGLE",
        "SECRET_DOUBLE",
        "987654321",
        "SECRET_PARAM_CANARY",
        "SECRET_GIVEN_CANARY",
        "SECRET_TENANT_CANARY",
        "SECRET_GO_PARSE_CANARY",
        "SECRET_GO_RUN_CANARY",
        "SECRET_CELL_EXP",
        "SECRET_CELL_ACT",
    ] {
        assert!(!cmp_dbg.contains(canary), "comparison leaked {canary}");
        assert!(!text.contains(canary), "text report leaked {canary}");
        assert!(!json.contains(canary), "json report leaked {canary}");
    }

    // Opt-out keeps raw values intact.
    let unredacted_opts = DiffOptions {
        redact_values: false,
        float_tolerance: 1e-9,
        strict: false,
    };
    let raw_cmp = compare_query(&input, &go, &rust, &unredacted_opts);
    assert!(raw_cmp.query.contains("SECRET_SINGLE"));
    assert_eq!(raw_cmp.tenant.as_deref(), Some("SECRET_TENANT_CANARY"));
    assert_eq!(
        raw_cmp.params.get("p"),
        Some(&JsonValue::String("SECRET_PARAM_CANARY".into()))
    );
    assert_eq!(
        raw_cmp.given.get("g"),
        Some(&JsonValue::String("SECRET_GIVEN_CANARY".into()))
    );
    assert_eq!(
        raw_cmp.go_parse_error_message.as_deref(),
        Some("SECRET_GO_PARSE_CANARY")
    );
    assert_eq!(
        raw_cmp.go_run_error_message.as_deref(),
        Some("SECRET_GO_RUN_CANARY")
    );
    let raw_sql_diff = raw_cmp.through_sql_diff.expect("through_sql_diff present");
    let raw_samples = format!("{raw_sql_diff:?}");
    assert!(raw_samples.contains("SECRET_CELL_EXP"));
    assert!(raw_samples.contains("SECRET_CELL_ACT"));
}

fn sample_query_input(name: &str, query: &str) -> QueryInput {
    QueryInput {
        name: name.into(),
        query: query.into(),
        params: BTreeMap::new(),
        given: BTreeMap::new(),
        tenant: None,
        unordered: false,
    }
}

#[test]
fn build_report_and_formatters_emit_exact_counts_and_valid_json() {
    let opts = DiffOptions {
        redact_values: true,
        float_tolerance: 1e-9,
        strict: true,
    };
    let plan_match = parse_plan("source asset | limit 5");
    let doc_match = parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit","n":5}]}"#);
    let q_match = compare_query(
        &sample_query_input("q_match", "source asset | limit 5"),
        &GoResponse {
            parse_ok: true,
            doc: Some(doc_match),
            standard_text: None,
            parse_error: None,
            warnings: Vec::new(),
            in_memory: None,
            through_sql: None,
        },
        &rust_with_plan(plan_match, None),
        &opts,
    );

    let q1_plan = parse_plan("source asset | where a == null");
    let q1_doc = parse_obj(
        r#"{"mode":"pipe","from":"asset","pipe":[{"op":"filter","where":{"field":"a","op":"==","value":null}}]}"#,
    );
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let q_known = compare_query(
        &sample_query_input("q_known", "source asset | where a == null"),
        &GoResponse {
            parse_ok: true,
            doc: Some(q1_doc),
            standard_text: None,
            parse_error: None,
            warnings: Vec::new(),
            in_memory: Some(run_ok(rows_a)),
            through_sql: Some(run_ok(rows_b.clone())),
        },
        &rust_with_plan(q1_plan, Some(rust_run_ok(rows_b))),
        &opts,
    );

    let q_unexpected = compare_query(
        &sample_query_input("q_unexpected", "source asset | limit 5"),
        &GoResponse {
            parse_ok: false,
            doc: None,
            standard_text: None,
            parse_error: Some(GoError {
                kind: "unexpected".into(),
                at: None,
                message: None,
            }),
            warnings: Vec::new(),
            in_memory: None,
            through_sql: None,
        },
        &RustOutcome {
            parse_ok: true,
            plan: Some(parse_plan("source asset | limit 5")),
            parse_error_kind: None,
            warnings: vec![WarningKind::ComparedWithNull],
            run: None,
        },
        &opts,
    );

    let report = build_report(vec![q_match, q_known, q_unexpected], &opts);
    assert!(report.redacted);
    assert!(report.strict);
    assert_eq!(report.total, 3);
    assert_eq!(report.matched, 1);
    assert_eq!(report.known_diffs, 1);
    assert_eq!(report.unexpected_diffs, 1);

    let text = format_report_text(&report);
    assert!(text.contains("q_match"));
    assert!(text.contains("q_known"));
    assert!(text.contains("q_unexpected"));
    assert!(text.contains('3'));

    let json = format_report_json(&report);
    let parsed = parse_json(&json, MAX_JSON_DEPTH).expect("report json must parse cleanly");
    match &parsed {
        JsonValue::Object(map) => {
            assert_eq!(map.get("total"), Some(&JsonValue::Int(3)));
            assert_eq!(map.get("matched"), Some(&JsonValue::Int(1)));
            assert_eq!(map.get("known_diffs"), Some(&JsonValue::Int(1)));
            assert_eq!(map.get("unexpected_diffs"), Some(&JsonValue::Int(1)));
            assert_eq!(map.get("redacted"), Some(&JsonValue::Bool(true)));
            assert_eq!(map.get("strict"), Some(&JsonValue::Bool(true)));
        }
        other => panic!("expected report object, got {other:?}"),
    }
}

#[test]
fn compares_thousand_queries_and_depth_128_on_1mib_stack() {
    let opts = DiffOptions::new();
    let plan = parse_plan("source asset | limit 5");
    let doc = parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit","n":5}]}"#);
    let go = GoResponse {
        parse_ok: true,
        doc: Some(doc),
        standard_text: None,
        parse_error: None,
        warnings: Vec::new(),
        in_memory: Some(run_ok(vec![obj(vec![("id", JsonValue::Int(1))])])),
        through_sql: Some(run_ok(vec![obj(vec![("id", JsonValue::Int(1))])])),
    };
    let rust = rust_with_plan(
        plan,
        Some(rust_run_ok(vec![obj(vec![("id", JsonValue::Int(1))])])),
    );

    let mut comparisons = Vec::with_capacity(1_000);
    for idx in 0..1_000 {
        let input = QueryInput {
            name: format!("q_{idx}"),
            query: "source asset | limit 5".into(),
            params: BTreeMap::new(),
            given: BTreeMap::new(),
            tenant: None,
            unordered: false,
        };
        comparisons.push(compare_query(&input, &go, &rust, &opts));
    }
    let report = build_report(comparisons, &opts);
    assert_eq!(report.total, 1_000);
    assert_eq!(report.matched, 1_000);
    assert_eq!(report.known_diffs, 0);
    assert_eq!(report.unexpected_diffs, 0);

    let handle = std::thread::Builder::new()
        .stack_size(1_048_576)
        .spawn(move || {
            let depth = MAX_JSON_DEPTH;
            let deep_arr = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
            let val = parse_json(&deep_arr, depth).expect("depth 128 must parse on 1 MiB stack");
            let formatted = format_json(&val);
            assert_eq!(formatted, deep_arr);

            let too_deep = format!("{}1{}", "[".repeat(depth + 1), "]".repeat(depth + 1));
            assert!(parse_json(&too_deep, depth).is_err());

            let row = obj(vec![("deep", val)]);
            assert!(
                compare_rows(
                    std::slice::from_ref(&row),
                    std::slice::from_ref(&row),
                    false,
                    &DiffOptions::new()
                )
                .matched
            );
        })
        .expect("spawn 1 MiB thread");
    handle
        .join()
        .expect("thread finished without stack overflow");
}

#[test]
fn formatters_emit_known_q2_and_known_q44_labels() {
    let opts = DiffOptions::new();
    let make_cmp = |name: &str, classification: DiffKind| dql_sql::QueryComparison {
        name: name.into(),
        query: "source asset".into(),
        params: BTreeMap::new(),
        given: BTreeMap::new(),
        tenant: None,
        parse_match: true,
        go_parse_error_message: None,
        go_run_error_message: None,
        rust_warnings: Vec::new(),
        meaning_match: Some(true),
        in_memory_diff: None,
        through_sql_diff: None,
        classification,
    };

    let report = build_report(
        vec![
            make_cmp("case_q2", DiffKind::KnownQ2),
            make_cmp("case_q44", DiffKind::KnownQ44),
        ],
        &opts,
    );
    assert_eq!(report.total, 2);
    assert_eq!(report.known_diffs, 2);
    assert_eq!(report.unexpected_diffs, 0);

    let text = format_report_text(&report);
    assert!(text.contains("- case_q2: known_q2 parse_match=true"));
    assert!(text.contains("- case_q44: known_q44 parse_match=true"));

    let json = format_report_json(&report);
    assert!(json.contains(r#""classification":"known_q2""#));
    assert!(json.contains(r#""classification":"known_q44""#));
}

#[test]
fn json_codec_rejects_structural_errors_and_escapes_control_chars() {
    for bad in [
        "{1:2}",
        "\"unterminated",
        r#"{"a" 1}"#,
        "[1}",
        r#"{"a":1]"#,
        r#""\uD83D\u123""#,
    ] {
        assert!(
            parse_json(bad, MAX_JSON_DEPTH).is_err(),
            "expected parse_json error for {bad:?}"
        );
    }
    assert_eq!(
        format_json(&JsonValue::String("\u{0001}".into())),
        r#""\u0001""#
    );
}

#[test]
fn parse_go_response_line_rejects_nested_type_errors() {
    let invalid_lines = [
        r#"{"schema_version":1,"parse_ok":false,"doc":null,"standard_text":null,"parse_error":{"kind":123},"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":"bad","error":null},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":null,"error":123},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[{}],"in_memory":null,"through_sql":null}"#,
    ];
    for line in invalid_lines {
        assert!(
            parse_go_response_line(line).is_err(),
            "expected rejection for: {line}"
        );
    }
}

#[test]
fn compare_plan_errors_when_rust_plan_contains_nan() {
    let go_doc = parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[]}"#);
    let mut nan_plan = parse_plan("source asset");
    nan_plan.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Filter {
            filter: dql_lang::Condition::Test {
                field: "x".into(),
                op: dql_lang::TestOp::Compare(
                    dql_lang::CompareOp::Eq,
                    dql_lang::Operand::Literal(dql_lang::Literal::Float(f64::NAN)),
                ),
                at: None,
            },
        },
        at: None,
    });
    assert!(compare_plan(&go_doc, &nan_plan).is_err());
}

#[test]
fn compare_rows_covers_rfc3339_edges() {
    let opts = DiffOptions::new();

    // 30-day month succeeds across offsets; day 31 and month 13 are rejected.
    let apr_z = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-04-30T00:00:00Z".into()),
    )]);
    let apr_p2 = j_obj(vec![(
        "$datetime",
        JsonValue::String("2026-04-30T02:00:00+02:00".into()),
    )]);
    assert!(
        compare_rows(
            &[obj(vec![("t", apr_z)])],
            &[obj(vec![("t", apr_p2)])],
            false,
            &opts
        )
        .matched
    );

    let invalid_timestamps = [
        "2026-01-01T12:00:0",
        "2026-01-01T12:00",
        "2026-xx-01T00:00:00Z",
        "2026-01-xxT00:00:00Z",
        "2026-01-01Txx:00:00Z",
        "2026-01-01T00:xx:00Z",
        "2026-01-01T00:00:xxZ",
        "2026-01-01T00:00:00+xx:00",
        "2026-01-01T00:00:00+02:xx",
        "2026-04-31T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026/01-01T00:00:00Z",
        "2026-01/01T00:00:00Z",
        "2026-01-01X00:00:00Z",
        "2026-01-01T00-00:00Z",
        "2026-01-01T00:00-00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:00:00.1234567890Z",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00+0200",
        "2026-01-01T00:00:00+24:00",
        "2026-01-01T00:00:00",
        "2026-01-01T00:00:00Z!",
    ];
    for ts in invalid_timestamps {
        let tagged = j_obj(vec![("$datetime", JsonValue::String(ts.into()))]);
        assert!(
            !compare_rows(
                &[obj(vec![("t", tagged.clone())])],
                &[obj(vec![("t", tagged)])],
                false,
                &opts
            )
            .matched,
            "expected invalid timestamp rejected: {ts}"
        );
    }
}

#[test]
fn compare_rows_covers_int_symmetry_bool_and_string_diff() {
    let opts = DiffOptions::new();

    // Tagged $int vs tagged $int, and untagged Int on the left vs tagged $int on the right.
    let big_tag = j_obj(vec![("$int", JsonValue::String("9007199254740993".into()))]);
    let big_int = JsonValue::Int(9_007_199_254_740_993);
    assert!(
        compare_rows(
            &[obj(vec![("n", big_tag.clone())])],
            &[obj(vec![("n", big_tag.clone())])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("n", big_int)])],
            &[obj(vec![("n", big_tag.clone())])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("n", JsonValue::Int(9_007_199_254_740_992))])],
            &[obj(vec![("n", big_tag)])],
            false,
            &opts
        )
        .matched
    );

    // Bool and string equality/inequality.
    assert!(
        compare_rows(
            &[obj(vec![("b", JsonValue::Bool(true))])],
            &[obj(vec![("b", JsonValue::Bool(true))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("b", JsonValue::Bool(true))])],
            &[obj(vec![("b", JsonValue::Bool(false))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        compare_rows(
            &[obj(vec![("s", JsonValue::String("a".into()))])],
            &[obj(vec![("s", JsonValue::String("a".into()))])],
            false,
            &opts
        )
        .matched
    );
    assert!(
        !compare_rows(
            &[obj(vec![("s", JsonValue::String("a".into()))])],
            &[obj(vec![("s", JsonValue::String("b".into()))])],
            false,
            &opts
        )
        .matched
    );
}

#[test]
fn classify_diff_covers_none_plan_and_compound_conditions() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a)), Some(run_ok(rows_b.clone())));

    // plan: None with mismatched rows is Unexpected.
    let rust_none = RustOutcome {
        parse_ok: true,
        plan: None,
        parse_error_kind: None,
        warnings: Vec::new(),
        run: Some(rust_run_ok(rows_b.clone())),
    };
    assert_eq!(
        classify_diff(
            None,
            true,
            None,
            &go_split,
            &rust_none,
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // Condition::And, Condition::Or, and Condition::Not inside Filter match KnownQ1.
    let null_test = || dql_lang::Condition::Test {
        field: "a".into(),
        op: dql_lang::TestOp::Compare(
            dql_lang::CompareOp::Eq,
            dql_lang::Operand::Literal(dql_lang::Literal::Null),
        ),
        at: None,
    };
    let with_filter = |filter: dql_lang::Condition| {
        let mut plan = parse_plan("source asset");
        plan.pipe.push(Stage {
            id: None,
            from: None,
            step: Step::Filter { filter },
            at: None,
        });
        plan
    };
    for cond in [
        dql_lang::Condition::And(vec![null_test()]),
        dql_lang::Condition::Or(vec![null_test()]),
        dql_lang::Condition::Not(Box::new(null_test())),
    ] {
        let plan = with_filter(cond);
        let rust = rust_with_plan(plan.clone(), Some(rust_run_ok(rows_b.clone())));
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust,
                Some(&bad),
                Some(&ok)
            ),
            DiffKind::KnownQ1
        );
    }

    // Condition::Expr only does not qualify for KnownQ1.
    let expr_plan = with_filter(dql_lang::Condition::Expr(Expr {
        source: "a == null".into(),
        at: None,
    }));
    let expr_rust = rust_with_plan(expr_plan.clone(), Some(rust_run_ok(rows_b)));
    assert_eq!(
        classify_diff(
            Some(&expr_plan),
            true,
            Some(true),
            &go_split,
            &expr_rust,
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn classify_diff_covers_select_variants_and_broken_groupby() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    // SelectItem::All clears projected column tracking.
    let select_all = parse_plan("source asset | select * | where price == 10");
    assert_eq!(
        classify_diff(
            Some(&select_all),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(select_all.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // SelectItem::Expr records alias as a projected output column.
    let select_expr_kept =
        parse_plan("source asset | select id, dbl = `price * 2` | where dbl > 10");
    assert_eq!(
        classify_diff(
            Some(&select_expr_kept),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(select_expr_kept.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
    let select_expr_dropped =
        parse_plan("source asset | select id, dbl = `price * 2` | where missing > 10");
    assert_eq!(
        classify_diff(
            Some(&select_expr_dropped),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(
                select_expr_dropped.clone(),
                Some(rust_run_ok(rows_a.clone()))
            ),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );

    // Non-matching step between groupBy and aggregate breaks adjacency (KnownQ2).
    let broken_group =
        parse_plan(r#"source asset | groupBy site | tap "x" | aggregate count(*) as c by site"#);
    assert_eq!(
        classify_diff(
            Some(&broken_group),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(broken_group.clone(), Some(rust_run_ok(rows_a))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );
}

#[test]
fn redact_query_snippet_handles_escapes_utf8_numbers_and_suffixes() {
    assert_eq!(redact_query_snippet(r"'a\'b'"), "'<redacted>'");
    assert_eq!(
        redact_query_snippet("\"unterminated_secret"),
        "\"<redacted>\""
    );
    assert_eq!(redact_query_snippet("-42"), "<redacted>");
    assert_eq!(redact_query_snippet("3.14"), "<redacted>");
    assert_eq!(redact_query_snippet("1.5e-3"), "<redacted>");
    assert_eq!(redact_query_snippet("2E+4"), "<redacted>");
    assert_eq!(redact_query_snippet("1e"), "<redacted>");
    assert_eq!(redact_query_snippet("10ms"), "10ms");
    assert_eq!(redact_query_snippet("12abc"), "<redacted>");
    assert_eq!(redact_query_snippet("café"), "café");
}

#[test]
fn redact_query_snippet_handles_multibyte_utf8_after_backslash() {
    let single = redact_query_snippet("'\\é' secret");
    assert_eq!(single, "'<redacted>' secret");
    assert!(!single.contains('é'));

    let double = redact_query_snippet("\"\\é\" 123");
    assert_eq!(double, "\"<redacted>\" <redacted>");
    assert!(!double.contains('é'));
    assert!(!double.contains("123"));
}

#[test]
fn compare_query_redacts_nested_values_and_falls_back_to_through_sql_error() {
    let nested_value = j_obj(vec![
        ("empty", JsonValue::Null),
        (
            "arr",
            JsonValue::Array(vec![
                JsonValue::Null,
                JsonValue::Bool(true),
                JsonValue::Int(42),
                JsonValue::String("SECRET_ARR_ITEM".into()),
            ]),
        ),
        (
            "obj",
            j_obj(vec![("deep", JsonValue::String("SECRET_OBJ_ITEM".into()))]),
        ),
    ]);
    let input = QueryInput {
        name: "nested_and_sql_err".into(),
        query: "source asset | where x == 1".into(),
        params: obj(vec![("nested", nested_value.clone())]),
        given: obj(vec![("given_nested", nested_value)]),
        tenant: None,
        unordered: false,
    };
    let go = GoResponse {
        parse_ok: true,
        doc: None,
        standard_text: None,
        parse_error: None,
        warnings: Vec::new(),
        in_memory: Some(run_ok(vec![obj(vec![("id", JsonValue::Int(1))])])),
        through_sql: Some(GoRunResult {
            ok: false,
            rows: None,
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("SECRET_SQL_ERR_MSG".into()),
            }),
        }),
    };
    let rust = rust_with_plan(parse_plan("source asset | where x == 1"), None);

    let redacted_cmp = compare_query(&input, &go, &rust, &DiffOptions::new());
    assert_eq!(
        redacted_cmp.go_run_error_message.as_deref(),
        Some("<redacted>")
    );
    let dbg = format!("{redacted_cmp:?}");
    assert!(!dbg.contains("SECRET_ARR_ITEM"));
    assert!(!dbg.contains("SECRET_OBJ_ITEM"));
    assert!(!dbg.contains("SECRET_SQL_ERR_MSG"));
    assert_eq!(
        redacted_cmp.params.get("nested"),
        Some(&j_obj(vec![
            ("empty", JsonValue::Null),
            (
                "arr",
                JsonValue::Array(vec![
                    JsonValue::Null,
                    JsonValue::String("<redacted>".into()),
                    JsonValue::String("<redacted>".into()),
                    JsonValue::String("<redacted>".into()),
                ]),
            ),
            (
                "obj",
                j_obj(vec![("deep", JsonValue::String("<redacted>".into()))]),
            ),
        ]))
    );

    let raw_opts = DiffOptions {
        redact_values: false,
        float_tolerance: 1e-9,
        strict: false,
    };
    let raw_cmp = compare_query(&input, &go, &rust, &raw_opts);
    assert_eq!(
        raw_cmp.go_run_error_message.as_deref(),
        Some("SECRET_SQL_ERR_MSG")
    );
}

fn with_single_filter(filter: dql_lang::Condition) -> Plan {
    let mut plan = parse_plan("source asset");
    plan.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Filter { filter },
        at: None,
    });
    plan
}

#[test]
fn q1_round2_regressions() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b.clone())));

    // S1: non-3VL predicate `id == 1` with split Go rows is Unexpected.
    let non_3vl = parse_plan("source asset | where id == 1");
    assert_eq!(
        classify_diff(
            Some(&non_3vl),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(non_3vl.clone(), Some(rust_run_ok(rows_b))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // S1: identical rows with differing `columns` (None vs Some(["a"])) is Unexpected.
    let q1_plan = parse_plan("source asset | where a == null");
    let go_cols_diff = go_with_runs(
        Some(GoRunResult {
            ok: true,
            rows: Some(rows_a.clone()),
            columns: None,
            error: None,
        }),
        Some(GoRunResult {
            ok: true,
            rows: Some(rows_a.clone()),
            columns: Some(vec!["a".into()]),
            error: None,
        }),
    );
    assert_eq!(
        classify_diff(
            Some(&q1_plan),
            true,
            Some(true),
            &go_cols_diff,
            &rust_with_plan(q1_plan.clone(), Some(rust_run_ok(rows_a))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // S1: `limit 0` takes priority over Q1 when Rust rows are empty and Go rows differ.
    let q1_limit0 = parse_plan("source asset | where a == null | limit 0");
    assert_eq!(
        classify_diff(
            Some(&q1_limit0),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(q1_limit0.clone(), Some(rust_run_ok(Vec::new()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::KnownQ2
    );
}

#[test]
fn q1_round2_positive_3vl_operators_and_not_wrapping() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a)), Some(run_ok(rows_b.clone())));

    let positive_ops = [
        dql_lang::TestOp::Compare(
            dql_lang::CompareOp::Ne,
            dql_lang::Operand::Literal(dql_lang::Literal::Int(1)),
        ),
        dql_lang::TestOp::In {
            negated: true,
            list: dql_lang::InList::Items(vec![dql_lang::Operand::Literal(
                dql_lang::Literal::Int(1),
            )]),
        },
        dql_lang::TestOp::In {
            negated: false,
            list: dql_lang::InList::Items(vec![
                dql_lang::Operand::Literal(dql_lang::Literal::Int(1)),
                dql_lang::Operand::Literal(dql_lang::Literal::Null),
            ]),
        },
        dql_lang::TestOp::Text(
            dql_lang::TextOp::NotLike,
            dql_lang::Operand::Literal(dql_lang::Literal::Text("a%".into())),
        ),
        dql_lang::TestOp::Text(
            dql_lang::TextOp::NotILike,
            dql_lang::Operand::Literal(dql_lang::Literal::Text("a%".into())),
        ),
        dql_lang::TestOp::Text(
            dql_lang::TextOp::Contains,
            dql_lang::Operand::Literal(dql_lang::Literal::Null),
        ),
        dql_lang::TestOp::Between(
            dql_lang::Operand::Literal(dql_lang::Literal::Null),
            dql_lang::Operand::Literal(dql_lang::Literal::Int(5)),
        ),
        dql_lang::TestOp::Between(
            dql_lang::Operand::Literal(dql_lang::Literal::Int(1)),
            dql_lang::Operand::Literal(dql_lang::Literal::Null),
        ),
    ];
    for op in positive_ops {
        let plan = with_single_filter(dql_lang::Condition::Test {
            field: "a".into(),
            op: op.clone(),
            at: None,
        });
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust_with_plan(plan.clone(), Some(rust_run_ok(rows_b.clone()))),
                Some(&bad),
                Some(&ok)
            ),
            DiffKind::KnownQ1,
            "expected KnownQ1 for {op:?}"
        );
    }
}

// Condition::Not wrapping non-IsNull -> KnownQ1; wrapping IsNull -> Unexpected.
#[test]
fn q1_round2_not_wrapping_non_isnull_and_isnull() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a)), Some(run_ok(rows_b.clone())));

    let not_eq = with_single_filter(dql_lang::Condition::Not(Box::new(
        dql_lang::Condition::Test {
            field: "a".into(),
            op: dql_lang::TestOp::Compare(
                dql_lang::CompareOp::Eq,
                dql_lang::Operand::Literal(dql_lang::Literal::Int(1)),
            ),
            at: None,
        },
    )));
    assert_eq!(
        classify_diff(
            Some(&not_eq),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(not_eq.clone(), Some(rust_run_ok(rows_b.clone()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::KnownQ1
    );
    let not_is_null = with_single_filter(dql_lang::Condition::Not(Box::new(
        dql_lang::Condition::Test {
            field: "a".into(),
            op: dql_lang::TestOp::IsNull { negated: false },
            at: None,
        },
    )));
    assert_eq!(
        classify_diff(
            Some(&not_is_null),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(not_is_null.clone(), Some(rust_run_ok(rows_b))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn q2_round2_false_positives_and_drop_variants() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    // S2: all 6 false-positive reproducers return Unexpected.
    for text in [
        "source asset | select id | compute price = `id * 2` | where price == 10",
        "source asset | select id | rename id -> price | sort price",
        "source asset | select id | aggregate count(*) as c | sort c",
        "source asset | select id | window row_number() over (orderBy id) as rn | sort rn",
        "source asset | select id | join inner other on id == id | sort other_col",
        "source asset | select id as price | compute price = `10` | where price == 10",
    ] {
        let plan = parse_plan(text);
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone()))),
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::Unexpected,
            "expected Unexpected for: {text}"
        );
    }

    // S2: ProjectSpec::Drop and Step::Drop removing a column before where/sort -> KnownQ2.
    let mut proj_drop_where = parse_plan("source asset | select id, price | where price == 10");
    proj_drop_where.pipe.insert(
        1,
        Stage {
            id: None,
            from: None,
            step: Step::Project {
                spec: dql_lang::ProjectSpec::Drop(vec!["price".into()]),
            },
            at: None,
        },
    );
    assert_eq!(
        classify_diff(
            Some(&proj_drop_where),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(proj_drop_where.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );

    let mut step_drop_sort = parse_plan("source asset | select id as price | sort price");
    step_drop_sort.pipe.insert(
        1,
        Stage {
            id: None,
            from: None,
            step: Step::Drop {
                columns: vec!["price".into()],
            },
            at: None,
        },
    );
    assert_eq!(
        classify_diff(
            Some(&step_drop_sort),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(step_drop_sort.clone(), Some(rust_run_ok(rows_a))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );
}

#[test]
fn q2_round2_select_empty_rename_swap_limit0_and_sheet() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    // S2: ProjectSpec::Select(vec![]) clears tracked columns -> Unexpected.
    let mut select_empty = parse_plan("source asset | select id | where price == 10");
    select_empty.pipe.insert(
        1,
        Stage {
            id: None,
            from: None,
            step: Step::Project {
                spec: dql_lang::ProjectSpec::Select(Vec::new()),
            },
            at: None,
        },
    );
    assert_eq!(
        classify_diff(
            Some(&select_empty),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(select_empty.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // S2: simultaneous Rename swap (a -> b, b -> a) keeps both a and b -> Unexpected.
    let rename_swap =
        parse_plan("source asset | select a, b | rename a -> b, b -> a | where a == 1 and b == 2");
    assert_eq!(
        classify_diff(
            Some(&rename_swap),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(rename_swap.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // S2: `limit 0` with non-empty Rust rows -> Unexpected.
    let limit_zero = parse_plan("source asset | limit 0");
    assert_eq!(
        classify_diff(
            Some(&limit_zero),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(limit_zero.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // S2: `sheet` with `reduce: true` after index 0 when Go in_memory != through_sql -> Unexpected.
    let mut sheet_plan = parse_plan("source asset | where price > 0");
    sheet_plan.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Sheet {
            formulas: vec![SheetFormula {
                target: "total".into(),
                reduce: true,
                expr: Expr {
                    source: "sum(price)".into(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: None,
        },
        at: None,
    });
    assert_eq!(
        classify_diff(
            Some(&sheet_plan),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(sheet_plan.clone(), Some(rust_run_ok(rows_a))),
            Some(&bad),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn q2_covers_preserving_step_and_same_alias_projection() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    // Same-name alias (`select id as id`) is not recorded as renamed.
    let same_alias = parse_plan("source asset | select id as id | where id == 1");
    assert_eq!(
        classify_diff(
            Some(&same_alias),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(same_alias.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // Schema-preserving step (`distinct`) preserves tracked output_cols while clearing prev_groupby.
    let distinct_drops = parse_plan("source asset | select id | distinct | where missing == 1");
    assert_eq!(
        classify_diff(
            Some(&distinct_drops),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(distinct_drops.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ2
    );

    // Rename without prior `output_cols` leaves `output_cols` as None -> Unexpected.
    let rename_only = parse_plan("source asset | rename id -> price | where id == 1");
    assert_eq!(
        classify_diff(
            Some(&rename_only),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(rename_only.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // Drop without prior `output_cols` leaves `output_cols` as None -> Unexpected.
    let drop_only = parse_plan("source asset | drop id | where id == 1");
    assert_eq!(
        classify_diff(
            Some(&drop_only),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(drop_only.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    // Compute without prior `output_cols` leaves `output_cols` as None -> Unexpected.
    let compute_only = parse_plan("source asset | compute price = `id * 2` | sort price");
    assert_eq!(
        classify_diff(
            Some(&compute_only),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(compute_only.clone(), Some(rust_run_ok(rows_a))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn compare_query_checks_run_outcome_mismatches() {
    let opts = DiffOptions::new();
    let plan = parse_plan("source asset | limit 1");
    let rows = vec![obj(vec![("id", JsonValue::Int(1))])];
    let input = sample_query_input("outcome_mismatch", "source asset | limit 1");

    // M1: Go ok:false, rows:None vs Rust ok:true, rows:Some(...) -> Unexpected.
    let go_fail = |kind: &str, msg: &str| {
        go_with_runs(
            Some(GoRunResult {
                ok: false,
                rows: None,
                columns: None,
                error: Some(GoError {
                    kind: kind.into(),
                    at: None,
                    message: Some(msg.into()),
                }),
            }),
            None,
        )
    };
    let cmp = compare_query(
        &input,
        &go_fail("host_failed", "boom"),
        &rust_with_plan(plan.clone(), Some(rust_run_ok(rows.clone()))),
        &opts,
    );
    assert_eq!(cmp.classification, DiffKind::Unexpected);
    assert_eq!(
        cmp.in_memory_diff
            .expect("in_memory_diff")
            .reason
            .as_deref(),
        Some("execution outcome mismatch")
    );

    // M1: Both ok:false with different error kinds -> Unexpected; same error kind -> Match.
    let rust_fail = |kind: &str| {
        rust_with_plan(
            plan.clone(),
            Some(RustRunResult {
                ok: false,
                rows: None,
                columns: None,
                error_kind: Some(kind.into()),
            }),
        )
    };
    let diff_kind_cmp = compare_query(
        &input,
        &go_fail("timeout", "t"),
        &rust_fail("host_failed"),
        &opts,
    );
    assert_eq!(diff_kind_cmp.classification, DiffKind::Unexpected);
    assert_eq!(
        diff_kind_cmp
            .in_memory_diff
            .expect("in_memory_diff")
            .reason
            .as_deref(),
        Some("execution error kind mismatch")
    );
    let same_kind_cmp = compare_query(
        &input,
        &go_fail("timeout", "t"),
        &rust_fail("timeout"),
        &opts,
    );
    assert_eq!(same_kind_cmp.classification, DiffKind::Match);
}

// M1: Both ok:true with rows:None vs rows:Some(...) -> Unexpected; both None -> Match.
#[test]
fn compare_query_checks_rows_presence_mismatches() {
    let opts = DiffOptions::new();
    let plan = parse_plan("source asset | limit 1");
    let rows = vec![obj(vec![("id", JsonValue::Int(1))])];
    let input = sample_query_input("rows_presence", "source asset | limit 1");

    let go_ok_none = go_with_runs(
        Some(GoRunResult {
            ok: true,
            rows: None,
            columns: None,
            error: None,
        }),
        None,
    );
    let rust_ok_none = rust_with_plan(
        plan.clone(),
        Some(RustRunResult {
            ok: true,
            rows: None,
            columns: None,
            error_kind: None,
        }),
    );
    let presence_mismatch = compare_query(
        &input,
        &go_ok_none,
        &rust_with_plan(plan, Some(rust_run_ok(rows))),
        &opts,
    );
    assert_eq!(presence_mismatch.classification, DiffKind::Unexpected);
    assert_eq!(
        presence_mismatch
            .in_memory_diff
            .expect("in_memory_diff")
            .reason
            .as_deref(),
        Some("execution rows presence mismatch")
    );
    assert_eq!(
        compare_query(&input, &go_ok_none, &rust_ok_none, &opts).classification,
        DiffKind::Match
    );
}

#[test]
fn compare_query_checks_parse_errors_and_dual_run_messages() {
    let opts = DiffOptions::new();
    let raw_opts = DiffOptions {
        redact_values: false,
        float_tolerance: 1e-9,
        strict: false,
    };
    let plan = parse_plan("source asset | limit 1");
    let input = sample_query_input("parse_and_dual_err", "source asset | limit 1");

    // L2: both Go and Rust fail to parse with mismatched vs matching error kinds.
    let go_parse_fail = GoResponse {
        parse_ok: false,
        doc: None,
        standard_text: None,
        parse_error: Some(GoError {
            kind: "syntax".into(),
            at: None,
            message: None,
        }),
        warnings: Vec::new(),
        in_memory: None,
        through_sql: None,
    };
    let rust_parse_mismatch = RustOutcome {
        parse_ok: false,
        plan: None,
        parse_error_kind: Some("limit".into()),
        warnings: Vec::new(),
        run: None,
    };
    let cmp_parse_diff = compare_query(&input, &go_parse_fail, &rust_parse_mismatch, &opts);
    assert!(!cmp_parse_diff.parse_match);
    assert_eq!(cmp_parse_diff.classification, DiffKind::Unexpected);

    let rust_parse_match = RustOutcome {
        parse_ok: false,
        plan: None,
        parse_error_kind: Some("syntax".into()),
        warnings: Vec::new(),
        run: None,
    };
    let cmp_parse_same = compare_query(&input, &go_parse_fail, &rust_parse_match, &opts);
    assert!(cmp_parse_same.parse_match);
    assert_eq!(cmp_parse_same.classification, DiffKind::Match);

    // L3: both in_memory and through_sql fail with distinct messages.
    let go_dual_fail = GoResponse {
        parse_ok: true,
        doc: None,
        standard_text: None,
        parse_error: None,
        warnings: Vec::new(),
        in_memory: Some(GoRunResult {
            ok: false,
            rows: None,
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("mem boom".into()),
            }),
        }),
        through_sql: Some(GoRunResult {
            ok: false,
            rows: None,
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("sql boom".into()),
            }),
        }),
    };
    let rust_no_run = rust_with_plan(plan, None);
    assert_eq!(
        compare_query(&input, &go_dual_fail, &rust_no_run, &opts)
            .go_run_error_message
            .as_deref(),
        Some("<redacted>")
    );
    assert_eq!(
        compare_query(&input, &go_dual_fail, &rust_no_run, &raw_opts)
            .go_run_error_message
            .as_deref(),
        Some("in_memory=mem boom; through_sql=sql boom")
    );
}

#[test]
fn redact_query_snippet_round2_ternaries_bare_words_and_numbers() {
    // M2: DTL ternary expressions scrub both branches, with or without space before ':'.
    let ternary_tight =
        redact_query_snippet(r#"source asset | where `ok ? "SECRET_TERNARY": "OTHER"`"#);
    assert!(!ternary_tight.contains("SECRET_TERNARY"));
    assert!(!ternary_tight.contains("OTHER"));
    assert_eq!(
        ternary_tight,
        r#"source asset | where `ok ? "<redacted>": "<redacted>"`"#
    );

    let ternary_spaced = redact_query_snippet(
        r#"source asset | select x = `flag ? "SECRET_TERNARY_SPACED" : "OTHER"`"#,
    );
    assert!(!ternary_spaced.contains("SECRET_TERNARY_SPACED"));
    assert!(!ternary_spaced.contains("OTHER"));
    assert_eq!(
        ternary_spaced,
        r#"source asset | select x = `flag ? "<redacted>" : "<redacted>"`"#
    );

    // M2: bare-word RHS scrubbed; booleans, null, $param, and join on fields preserved.
    assert_eq!(
        redact_query_snippet("source asset | where owner == SECRET_BARE_VALUE"),
        "source asset | where owner == <redacted>"
    );
    assert_eq!(
        redact_query_snippet(
            "source asset | where a == true and b == false and c == null and d == $param"
        ),
        "source asset | where a == true and b == false and c == null and d == $param"
    );
    assert_eq!(
        redact_query_snippet("source asset | join inner other on id == id | where owner < ZZZ"),
        "source asset | join inner other on id == id | where owner < <redacted>"
    );
    assert_eq!(
        redact_query_snippet("source asset | where name like SECRET_PAT"),
        "source asset | where name like <redacted>"
    );
    assert_eq!(
        redact_query_snippet("source asset | join inner other where name like SECRET"),
        "source asset | join inner other where name like <redacted>"
    );

    // M2: ISO timestamp, hex, underscores, and invalid trailing letters scrub to <redacted>; 10ms preserved.
    for raw in [
        "2026-01-01T12:00:00Z",
        "0xDEADBEEF",
        "123_456",
        "12_3.4_5",
        "1e2_3",
        "1e2x",
        "9999X",
        "10_ms",
    ] {
        assert_eq!(
            redact_query_snippet(raw),
            "<redacted>",
            "expected redacted for {raw}"
        );
    }
    assert_eq!(redact_query_snippet("10ms"), "10ms");
}

#[test]
fn json_value_iterative_drop_handles_25000_nested_arrays_on_1mib_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1_048_576)
        .spawn(|| {
            let depth = 25_000usize;
            let deep = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
            let val = parse_json(&deep, depth).expect("25k nested arrays must parse");
            drop(val);
        })
        .expect("spawn 1 MiB thread");
    handle
        .join()
        .expect("25k nested array drop finished without stack overflow");
}

#[test]
fn json_skip_ws_handles_spaces_tabs_cr_and_lf() {
    let raw = " \t\r\n{ \"a\" : [ 1 , 2 ] }\n";
    let parsed = parse_json(raw, MAX_JSON_DEPTH).expect("whitespace-padded json");
    assert_eq!(format_json(&parsed), r#"{"a":[1,2]}"#);
}

#[test]
fn compare_rows_round2_bipartite_skeleton_tags_and_1000_rows() {
    let opts = DiffOptions::new();

    // M4: overlapping float tolerance intervals requiring augmenting-path matching.
    let exp_overlap = vec![
        obj(vec![("v", JsonValue::Float(1.0))]),
        obj(vec![("v", JsonValue::Float(1.0 + 1.6e-9))]),
    ];
    let act_overlap = vec![
        obj(vec![("v", JsonValue::Float(1.0 + 0.8e-9))]),
        obj(vec![("v", JsonValue::Float(1.0 - 0.8e-9))]),
    ];
    assert!(compare_rows(&exp_overlap, &act_overlap, true, &opts).matched);

    // M4: 3-hop augmenting path inside one skeleton bucket.
    let exp_chain = vec![
        obj(vec![("v", JsonValue::Float(1.0 + 0.9e-9))]),
        obj(vec![("v", JsonValue::Float(1.0 + 2.7e-9))]),
        obj(vec![("v", JsonValue::Float(1.0))]),
    ];
    let act_chain = vec![
        obj(vec![("v", JsonValue::Float(1.0 + 3.6e-9))]),
        obj(vec![("v", JsonValue::Float(1.0 + 1.8e-9))]),
        obj(vec![("v", JsonValue::Float(1.0))]),
    ];
    assert!(compare_rows(&exp_chain, &act_chain, true, &opts).matched);

    // M4: unordered mismatch when no bijection exists (same bucket, and mismatched bucket counts).
    let exp_no_bij = vec![
        obj(vec![("v", JsonValue::Float(1.0))]),
        obj(vec![("v", JsonValue::Float(1.0))]),
        obj(vec![("v", JsonValue::Float(1.0 + 2.5e-9))]),
    ];
    let act_no_bij = vec![
        obj(vec![("v", JsonValue::Float(1.0 + 0.8e-9))]),
        obj(vec![("v", JsonValue::Float(1.0 + 1.6e-9))]),
        obj(vec![("v", JsonValue::Float(1.0 + 1.6e-9))]),
    ];
    assert!(!compare_rows(&exp_no_bij, &act_no_bij, true, &opts).matched);

    let exp_buckets = vec![
        obj(vec![("k", JsonValue::Int(1))]),
        obj(vec![("k", JsonValue::Int(1))]),
        obj(vec![("k", JsonValue::Int(2))]),
    ];
    let act_buckets = vec![
        obj(vec![("k", JsonValue::Int(1))]),
        obj(vec![("k", JsonValue::Int(2))]),
        obj(vec![("k", JsonValue::Int(2))]),
    ];
    assert!(!compare_rows(&exp_buckets, &act_buckets, true, &opts).matched);

    // Single-item skeleton bucket with differing float values.
    assert!(
        !compare_rows(
            &[obj(vec![("v", JsonValue::Float(1.0))])],
            &[obj(vec![("v", JsonValue::Float(2.0))])],
            true,
            &opts
        )
        .matched
    );

    // M4: 1,000 distinct-key rows matched unordered.
    let exp_1000 = id_rows(1_000);
    let mut act_1000 = exp_1000.clone();
    act_1000.reverse();
    assert!(compare_rows(&exp_1000, &act_1000, true, &opts).matched);
}

#[test]
fn compare_rows_round2_unordered_missing_null_and_tags() {
    let opts = DiffOptions::new();

    // M4: unordered matching with missing key == null, $int vs Int, $float, $datetime across offsets,
    // arrays containing null/bool, and invalid tag mismatch.
    let exp_rich = vec![
        obj(vec![
            ("a", JsonValue::Null),
            (
                "arr",
                JsonValue::Array(vec![
                    JsonValue::Null,
                    JsonValue::Bool(true),
                    JsonValue::Bool(false),
                ]),
            ),
            (
                "n",
                j_obj(vec![("$int", JsonValue::String("9007199254740993".into()))]),
            ),
            (
                "nan",
                j_obj(vec![("$float", JsonValue::String("NaN".into()))]),
            ),
            (
                "pinf",
                j_obj(vec![("$float", JsonValue::String("Infinity".into()))]),
            ),
            (
                "ninf",
                j_obj(vec![("$float", JsonValue::String("-Infinity".into()))]),
            ),
            (
                "t",
                j_obj(vec![(
                    "$datetime",
                    JsonValue::String("2026-01-01T12:00:00Z".into()),
                )]),
            ),
            ("nested", j_obj(vec![("x", JsonValue::String("ok".into()))])),
        ]),
        obj(vec![("only", JsonValue::Int(7))]),
    ];
    let act_rich = vec![
        obj(vec![("only", JsonValue::Int(7))]),
        obj(vec![
            (
                "arr",
                JsonValue::Array(vec![
                    JsonValue::Null,
                    JsonValue::Bool(true),
                    JsonValue::Bool(false),
                ]),
            ),
            ("n", JsonValue::Int(9_007_199_254_740_993)),
            (
                "nan",
                j_obj(vec![("$float", JsonValue::String("NaN".into()))]),
            ),
            (
                "pinf",
                j_obj(vec![("$float", JsonValue::String("Infinity".into()))]),
            ),
            (
                "ninf",
                j_obj(vec![("$float", JsonValue::String("-Infinity".into()))]),
            ),
            (
                "t",
                j_obj(vec![(
                    "$datetime",
                    JsonValue::String("2026-01-01T14:00:00+02:00".into()),
                )]),
            ),
            ("nested", j_obj(vec![("x", JsonValue::String("ok".into()))])),
        ]),
    ];
    assert!(compare_rows(&exp_rich, &act_rich, true, &opts).matched);

    let bad_tag = j_obj(vec![("$float", JsonValue::String("bogus".into()))]);
    assert!(
        !compare_rows(
            &[obj(vec![("f", bad_tag.clone())])],
            &[obj(vec![("f", bad_tag)])],
            true,
            &opts
        )
        .matched
    );

    // Skeleton bucket present only in `actual` triggers fallback first_mismatch index.
    let act_only = compare_rows(
        &[obj(vec![("k", JsonValue::Int(2))])],
        &[obj(vec![("k", JsonValue::Int(1))])],
        true,
        &opts,
    );
    assert!(!act_only.matched);
    assert_eq!(act_only.first_mismatch, Some(0));
}

#[test]
fn parse_go_response_line_rejects_nested_unknown_fields() {
    let invalid_lines = [
        r#"{"schema_version":1,"parse_ok":false,"doc":null,"standard_text":null,"parse_error":{"kind":"syntax","extra":"SECRET"},"warnings":[],"in_memory":null,"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":null,"error":null,"extra":"SECRET"},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[],"in_memory":{"ok":true,"rows":null,"columns":null,"error":{"kind":"host_failed","extra":"SECRET"}},"through_sql":null}"#,
        r#"{"schema_version":1,"parse_ok":true,"doc":null,"standard_text":null,"parse_error":null,"warnings":[{"kind":"unused_parameter","extra":"SECRET"}],"in_memory":null,"through_sql":null}"#,
    ];
    for line in invalid_lines {
        let err = parse_go_response_line(line).expect_err("expected unknown nested field error");
        assert!(!err.message.contains("SECRET"));
    }
}

#[test]
fn q44_matches_bare_word_backslash_pattern() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b)));

    let plan = with_single_filter(dql_lang::Condition::Test {
        field: "name".into(),
        op: dql_lang::TestOp::Text(
            dql_lang::TextOp::Like,
            dql_lang::Operand::BareWord(r"a\b".into()),
        ),
        at: None,
    });
    assert_eq!(
        classify_diff(
            Some(&plan),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone()))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ44
    );

    // Compound And + Not + Expr traversal inside any_test_in still finds Q44 pattern.
    let compound = with_single_filter(dql_lang::Condition::And(vec![
        dql_lang::Condition::Test {
            field: "name".into(),
            op: dql_lang::TestOp::Text(
                dql_lang::TextOp::Like,
                dql_lang::Operand::Literal(dql_lang::Literal::Text(r"a\%b".into())),
            ),
            at: None,
        },
        dql_lang::Condition::Not(Box::new(dql_lang::Condition::Expr(Expr {
            source: "x == 1".into(),
            at: None,
        }))),
    ]));
    assert_eq!(
        classify_diff(
            Some(&compound),
            true,
            Some(true),
            &go_split,
            &rust_with_plan(compound.clone(), Some(rust_run_ok(rows_a))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::KnownQ44
    );
}

#[test]
fn format_json_special_floats_and_invalid_float_tolerances() {
    assert_eq!(
        format_json(&JsonValue::Float(f64::NAN)),
        r#"{"$float":"NaN"}"#
    );
    assert_eq!(
        format_json(&JsonValue::Float(f64::INFINITY)),
        r#"{"$float":"Infinity"}"#
    );
    assert_eq!(
        format_json(&JsonValue::Float(f64::NEG_INFINITY)),
        r#"{"$float":"-Infinity"}"#
    );
    assert_eq!(format_json(&JsonValue::Float(1.0)), "1.0");

    let r = vec![obj(vec![("f", JsonValue::Float(1.0))])];
    for tol in [f64::NAN, -1.0, f64::INFINITY] {
        let opts = DiffOptions {
            redact_values: true,
            float_tolerance: tol,
            strict: false,
        };
        assert!(
            !compare_rows(&r, &r, false, &opts).matched,
            "invalid tolerance {tol} must never match finite floats"
        );
    }
}

#[test]
fn redact_query_snippet_join_on_then_where_preserves_column_name() {
    assert_eq!(
        redact_query_snippet("source asset | join inner other on id == id where name like SECRET"),
        "source asset | join inner other on id == id where name like <redacted>"
    );
    assert_eq!(
        redact_query_snippet("source asset | join inner other on id == id and owner == SECRET"),
        "source asset | join inner other on id == id and owner == <redacted>"
    );
}

#[test]
fn classify_diff_r2_m1_does_not_classify_missing_go_rows_as_q1() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let plan = parse_plan("source asset | where a != 1");
    let rust_ok = rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone())));

    let go_mem_failed = go_with_runs(
        Some(GoRunResult {
            ok: false,
            rows: None,
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("boom".into()),
            }),
        }),
        Some(run_ok(rows_a.clone())),
    );
    assert_eq!(
        classify_diff(
            Some(&plan),
            true,
            Some(true),
            &go_mem_failed,
            &rust_ok,
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );

    // Symmetric case: go.through_sql failed with rows = None while go.in_memory has rows.
    let go_sql_failed = go_with_runs(
        Some(run_ok(rows_a)),
        Some(GoRunResult {
            ok: false,
            rows: None,
            columns: None,
            error: Some(GoError {
                kind: "host_failed".into(),
                at: None,
                message: Some("boom".into()),
            }),
        }),
    );
    assert_eq!(
        classify_diff(
            Some(&plan),
            true,
            Some(true),
            &go_sql_failed,
            &rust_ok,
            Some(&bad),
            Some(&ok)
        ),
        DiffKind::Unexpected
    );
    assert_eq!(
        classify_diff(
            Some(&plan),
            true,
            Some(true),
            &go_sql_failed,
            &rust_ok,
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn redact_query_snippet_r2_m2_keywords_extended_words_lists_between_given_and_durations() {
    let cases = [
        (
            "source asset | where name LIKE SECRET_UPPER_LIKE",
            "source asset | where name LIKE <redacted>",
        ),
        (
            "source asset | where name CONTAINS SECRET_UPPER_CONTAINS",
            "source asset | where name CONTAINS <redacted>",
        ),
        (
            "source asset | join inner other on id == other_id WHERE owner == SECRET_UPPER_WHERE",
            "source asset | join inner other on id == other_id WHERE owner == <redacted>",
        ),
        (
            "source asset | where owner == alice.secret",
            "source asset | where owner == <redacted>",
        ),
        (
            "source asset | where key == org:SECRET_TOKEN",
            "source asset | where key == <redacted>",
        ),
        (
            "source asset | where owner == élève",
            "source asset | where owner == <redacted>",
        ),
        (
            "source asset | where owner in (SECRET_A, SECRET_B)",
            "source asset | where owner in (<redacted>, <redacted>)",
        ),
        (
            "source asset | where owner not_in ($p, SECRET_B, true, 's')",
            "source asset | where owner not_in ($p, <redacted>, true, '<redacted>')",
        ),
        (
            "source asset | where (owner == SECRET_PAREN)",
            "source asset | where (owner == <redacted>)",
        ),
        (
            "source asset | where x between SECRET_LO and SECRET_HI",
            "source asset | where x between <redacted> and <redacted>",
        ),
        (
            "source asset | where x between 'a' and 'b'",
            "source asset | where x between '<redacted>' and '<redacted>'",
        ),
        (
            "source asset | where x between 1 and 2",
            "source asset | where x between <redacted> and <redacted>",
        ),
        ("given token = SECRET_GIVEN", "given token = <redacted>"),
        (
            "given a = SECRET_1, b = SECRET_2 | source asset | where owner == SECRET_3",
            "given a = <redacted>, b = <redacted> | source asset | where owner == <redacted>",
        ),
        ("10ms", "10ms"),
        ("9999s", "9999s"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            redact_query_snippet(input),
            expected,
            "unexpected redaction for {input:?}"
        );
    }
}

#[test]
fn mutant_kill_json_numbers_scalars_and_formatting() {
    assert_eq!(
        parse_json("1e+2", MAX_JSON_DEPTH),
        Ok(JsonValue::Float(100.0))
    );
    assert_eq!(
        parse_json("1e-2", MAX_JSON_DEPTH),
        Ok(JsonValue::Float(0.01))
    );

    for bad in [
        "tx", "fx", "nx", "tru", "fals", "nul", "txxx", "fxxxx", "nxxx",
    ] {
        assert!(
            parse_json(bad, MAX_JSON_DEPTH).is_err(),
            "expected JSON scalar rejection for {bad:?}"
        );
    }

    assert_eq!(format_json(&JsonValue::String(" ".into())), r#"" ""#);
    assert_eq!(format_json(&JsonValue::Float(-1.5)), "-1.5");
    assert_eq!(format_json(&JsonValue::Float(0.0)), "0.0");
}

#[test]
fn mutant_kill_rfc3339_leap_years_calendar_and_fractions() {
    let opts = DiffOptions::new();
    let dt = |s: &str| {
        obj(vec![(
            "t",
            j_obj(vec![("$datetime", JsonValue::String(s.into()))]),
        )])
    };

    for invalid in [
        "1900-02-29T00:00:00Z",
        "2025-02-29T00:00:00Z",
        "2026-01-01T00:60:00Z",
        "2026-01-01T00:00:60Z",
        "2026-01-01T00:00:00+23:60",
    ] {
        let row = dt(invalid);
        assert!(
            !compare_rows(
                std::slice::from_ref(&row),
                std::slice::from_ref(&row),
                false,
                &opts
            )
            .matched,
            "expected invalid timestamp rejected: {invalid}"
        );
    }

    let equal_pairs = [
        ("2000-02-29T23:00:00Z", "2000-03-01T01:00:00+02:00"),
        ("2024-02-29T23:00:00Z", "2024-03-01T01:00:00+02:00"),
        ("1900-02-28T23:00:00Z", "1900-03-01T01:00:00+02:00"),
        ("1999-12-31T23:00:00Z", "2000-01-01T01:00:00+02:00"),
        ("2026-06-15T00:00:00Z", "2026-06-14T23:00:00-01:00"),
        ("2026-01-31T23:00:00Z", "2026-02-01T01:00:00+02:00"),
        ("2400-01-01T00:00:00Z", "2400-01-01T01:00:00+01:00"),
        ("2026-01-01T23:59:59Z", "2026-01-02T00:59:59+01:00"),
        ("2026-01-01T00:00:00Z", "2025-12-31T00:01:00-23:59"),
        ("2026-01-01T00:00:00.5Z", "2026-01-01T00:00:00.500000000Z"),
        (
            "2026-01-01T00:00:00.123456789Z",
            "2026-01-01T00:00:00.123456789+00:00",
        ),
        ("2026-01-01T00:00:00.05Z", "2026-01-01T00:00:00.050Z"),
        ("2026-01-01T01:02:03Z", "2026-01-01T02:02:03+01:00"),
        ("2026-01-01T01:02:03Z", "2026-01-01T01:03:03+00:01"),
    ];
    for (left, right) in equal_pairs {
        assert!(
            compare_rows(&[dt(left)], &[dt(right)], false, &opts).matched,
            "expected equal instants: {left} == {right}"
        );
    }

    let unequal_pairs = [
        ("2026-03-01T00:00:00Z", "2026-03-02T00:00:00Z"),
        ("2400-01-01T00:00:00Z", "2000-01-01T00:00:00Z"),
        ("2024-03-01T00:00:00Z", "2024-02-29T00:00:00Z"),
        ("2001-01-01T00:00:00Z", "2000-01-01T00:00:00Z"),
        (
            "2026-01-01T00:00:00.123456789Z",
            "2026-01-01T00:00:00.123456780Z",
        ),
        ("2026-01-01T00:00:00.05Z", "2026-01-01T00:00:00.5Z"),
        ("2026-01-01T00:00:00.5Z", "2026-01-01T00:00:00.0Z"),
        ("2026-01-01T01:02:03Z", "2026-01-01T01:02:04Z"),
        ("2026-01-01T01:02:03Z", "2026-01-01T01:03:03Z"),
        ("2026-01-01T01:02:03Z", "2026-01-01T02:02:03Z"),
    ];
    for (left, right) in unequal_pairs {
        assert!(
            !compare_rows(&[dt(left)], &[dt(right)], false, &opts).matched,
            "expected distinct instants: {left} != {right}"
        );
    }
}

#[test]
fn mutant_kill_objects_equal_tagged_int_and_array_lengths() {
    let opts = DiffOptions::new();
    let i_hi = j_obj(vec![("$int", JsonValue::String("9007199254740993".into()))]);
    let i_lo = j_obj(vec![("$int", JsonValue::String("9007199254740992".into()))]);
    assert!(
        !compare_rows(
            &[obj(vec![("n", i_hi)])],
            &[obj(vec![("n", i_lo)])],
            false,
            &opts
        )
        .matched
    );

    let arr1 = obj(vec![("a", JsonValue::Array(vec![JsonValue::Int(1)]))]);
    let arr2 = obj(vec![(
        "a",
        JsonValue::Array(vec![JsonValue::Int(1), JsonValue::Int(2)]),
    )]);
    assert!(
        !compare_rows(
            std::slice::from_ref(&arr1),
            std::slice::from_ref(&arr2),
            false,
            &opts
        )
        .matched
    );
    assert!(!compare_rows(&[arr2], &[arr1], false, &opts).matched);
}

#[test]
fn mutant_kill_q2_schema_tracking_cap_and_sheet_index_zero() {
    let ok = matched_diff();
    let bad = mismatched_diff();
    let rows_a = vec![obj(vec![("id", JsonValue::Int(1))])];
    let rows_b = vec![obj(vec![("id", JsonValue::Int(2))])];
    let go_same = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_a.clone())));
    let go_split = go_with_runs(Some(run_ok(rows_a.clone())), Some(run_ok(rows_b.clone())));

    for text in [
        "source asset | select id | rename id -> price | where other == 1",
        "source asset | select id | compute price = `id * 2` | where other == 1",
        "source asset | select id | window row_number() over (orderBy id) as rn | where other == 1",
    ] {
        let plan = parse_plan(text);
        assert_eq!(
            classify_diff(
                Some(&plan),
                true,
                Some(true),
                &go_split,
                &rust_with_plan(plan.clone(), Some(rust_run_ok(rows_a.clone()))),
                Some(&ok),
                Some(&bad)
            ),
            DiffKind::KnownQ2,
            "expected KnownQ2 for: {text}"
        );
    }

    let no_limit = parse_plan("source asset | where price > 0");
    let rows_100 = id_rows(100);
    let go_100 = go_with_runs(
        Some(run_ok(rows_100.clone())),
        Some(run_ok(rows_100.clone())),
    );
    assert_eq!(
        classify_diff(
            Some(&no_limit),
            true,
            Some(true),
            &go_100,
            &rust_with_plan(no_limit.clone(), Some(rust_run_ok(rows_100))),
            Some(&ok),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );

    let mut sheet_at_zero = parse_plan("source asset");
    sheet_at_zero.pipe.push(Stage {
        id: None,
        from: None,
        step: Step::Sheet {
            formulas: vec![SheetFormula {
                target: "total".into(),
                reduce: true,
                expr: Expr {
                    source: "sum(price)".into(),
                    at: None,
                },
            }],
            on_error: SheetErrorMode::Null,
            column_budget_bytes: None,
        },
        at: None,
    });
    assert_eq!(
        classify_diff(
            Some(&sheet_at_zero),
            true,
            Some(true),
            &go_same,
            &rust_with_plan(sheet_at_zero.clone(), Some(rust_run_ok(rows_b))),
            Some(&bad),
            Some(&bad)
        ),
        DiffKind::Unexpected
    );
}

#[test]
fn mutant_kill_redaction_numeric_tokens_join_on_and_parens() {
    let cases = [
        ("0ms", "0ms"),
        ("0x1F", "<redacted>"),
        ("-0x1F", "<redacted>"),
        (
            "source asset | where x == -0x1F and y == 1",
            "source asset | where x == <redacted> and y == <redacted>",
        ),
        ("1x", "<redacted>"),
        ("2026-01-01", "<redacted>"),
        ("2026-01-01-02", "<redacted>"),
        ("2026-01-01-extra", "<redacted>extra"),
        ("2026-01-01T12:00:00+02:00", "<redacted>"),
        (
            "source asset | where d == 2026-01-01 and y == 1",
            "source asset | where d == <redacted> and y == <redacted>",
        ),
        ("2026a01-01", "<redacted>-<redacted>"),
        ("2026-aa-01", "<redacted>-aa-<redacted>"),
        ("2026-01a01", "<redacted>-<redacted>"),
        ("2026-01-aa", "<redacted>-<redacted>-aa"),
        ("12.a", "<redacted>.a"),
        ("12.", "<redacted>."),
        ("1.2_3ms", "<redacted>"),
        ("1.2ms", "1.2ms"),
        ("1e2_3ms", "<redacted>"),
        ("1e2ms", "1e2ms"),
        (
            "source asset | where on == SECRET",
            "source asset | where on == <redacted>",
        ),
        (
            "source asset | join inner other where name == SECRET",
            "source asset | join inner other where name == <redacted>",
        ),
        (
            "source asset | join inner other == SECRET",
            "source asset | join inner other == <redacted>",
        ),
        (
            r#"source asset | where `a == 1` | {"k": "SECRET"}"#,
            r#"source asset | where `a == <redacted>` | {"k": "<redacted>"}"#,
        ),
        (
            "source asset | where (owner == SECRET_A) and b == SECRET_B",
            "source asset | where (owner == <redacted>) and b == <redacted>",
        ),
        (
            "source asset | where (owner in (A, B)) and c == SECRET_C",
            "source asset | where (owner in (<redacted>, <redacted>)) and c == <redacted>",
        ),
        (
            "source asset | where (x between A and B) and y == SECRET_Y",
            "source asset | where (x between <redacted> and <redacted>) and y == <redacted>",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            redact_query_snippet(input),
            expected,
            "unexpected redaction for {input:?}"
        );
    }
}

#[test]
fn mutant_kill_compare_query_sets_meaning_match() {
    let opts = DiffOptions::new();
    let plan = parse_plan("source asset | limit 5");
    let matching_doc = parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit","n":5}]}"#);
    let differing_doc =
        parse_obj(r#"{"mode":"pipe","from":"asset","pipe":[{"op":"limit","n":10}]}"#);

    let q_match = compare_query(
        &sample_query_input("meaning_match", "source asset | limit 5"),
        &GoResponse {
            parse_ok: true,
            doc: Some(matching_doc),
            standard_text: None,
            parse_error: None,
            warnings: Vec::new(),
            in_memory: None,
            through_sql: None,
        },
        &rust_with_plan(plan.clone(), None),
        &opts,
    );
    assert_eq!(q_match.meaning_match, Some(true));
    assert_eq!(q_match.classification, DiffKind::Match);

    let q_mismatch = compare_query(
        &sample_query_input("meaning_mismatch", "source asset | limit 5"),
        &GoResponse {
            parse_ok: true,
            doc: Some(differing_doc),
            standard_text: None,
            parse_error: None,
            warnings: Vec::new(),
            in_memory: None,
            through_sql: None,
        },
        &rust_with_plan(plan, None),
        &opts,
    );
    assert_eq!(q_mismatch.meaning_match, Some(false));
    assert_eq!(q_mismatch.classification, DiffKind::Unexpected);
}

#[test]
fn mutant_kill_backtick_disables_json_key_exemption() {
    assert_eq!(
        redact_query_snippet(r#"source asset | where `{"k": "SECRET"}`"#),
        r#"source asset | where `{"<redacted>": "<redacted>"}`"#
    );
}
