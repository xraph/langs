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
    match parse_json(text, MAX_JSON_DEPTH).expect("valid json object") {
        JsonValue::Object(map) => map,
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
    match parsed {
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
    assert_eq!(redact_query_snippet("1e"), "1e");
    assert_eq!(redact_query_snippet("10ms"), "10ms");
    assert_eq!(redact_query_snippet("12abc"), "12abc");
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
