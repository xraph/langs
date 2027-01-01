//! Regression tests for Piece 2.5 Round-2 independent review findings.

use std::time::{Duration, Instant};

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DtlType, ParseLimits, UseSite,
    check_with_schema, parse_expr,
};

fn col(name: &str, ty: DtlType) -> ColumnSpec {
    ColumnSpec {
        name: name.to_owned(),
        ty,
    }
}

fn r2_columns() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col("qty", DtlType::Int),
        col("cost", DtlType::Float),
        col("price", DtlType::Nullable(Box::new(DtlType::Float))),
        col("amount", DtlType::Decimal),
        col(
            "maybe_amount",
            DtlType::Nullable(Box::new(DtlType::Decimal)),
        ),
        col("name", DtlType::String),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col(
            "maybe_tags",
            DtlType::Nullable(Box::new(DtlType::Array(Box::new(DtlType::String)))),
        ),
        col("day", DtlType::Date),
        col(
            "maybe_dates",
            DtlType::Array(Box::new(DtlType::Nullable(Box::new(DtlType::Date)))),
        ),
        col("blob", DtlType::Bytes),
        col("obj", DtlType::Object),
        col("data", DtlType::Json),
        col(
            "maybe_rec",
            DtlType::Nullable(Box::new(DtlType::Record(vec![(
                "sub".to_owned(),
                false,
                DtlType::Record(vec![("name".to_owned(), false, DtlType::String)]),
            )]))),
        ),
    ]
}

fn schema_ok(src: &str, cols: &[ColumnSpec], site: UseSite) -> DtlType {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    check_with_schema(&parsed, cols, site, &CheckOptions::default())
        .unwrap_or_else(|e| panic!("expected Ok for {src:?} at {site:?}, got {e}"))
        .ty
}

fn schema_err(src: &str, cols: &[ColumnSpec], site: UseSite) -> CheckErrorKind {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let err = match check_with_schema(&parsed, cols, site, &CheckOptions::default()) {
        Err(err) => err,
        Ok(info) => panic!("expected Err for {src:?} at {site:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Save, "{src} at {site:?}");
    err.kind
}

#[test]
fn r2_1_exponential_record_types_do_not_blow_up() {
    let cols = r2_columns();
    let opts = CheckOptions::default();

    let mut rec_src = String::from("let a0 = 1 in ");
    for i in 1..30 {
        let prev = i - 1;
        rec_src.push_str(&format!("let a{i} = {{x: a{prev}, y: a{prev}}} in "));
    }
    rec_src.push('1');
    let rec_parsed = parse_expr(&rec_src, &ParseLimits::CRATE).expect("parse exp_record");
    let t1 = Instant::now();
    match check_with_schema(&rec_parsed, &cols, UseSite::ComputedColumn, &opts) {
        Ok(_) => {}
        Err(err) => assert_eq!(err.kind, CheckErrorKind::TooDeep),
    }
    assert!(
        t1.elapsed() < Duration::from_millis(500),
        "exp_record took {:?}",
        t1.elapsed()
    );

    let mut lam_src = String::from("let f0 = (x => {a: x, b: x}) in ");
    for i in 1..10 {
        let prev = i - 1;
        lam_src.push_str(&format!("let f{i} = (x => f{prev}(f{prev}(x))) in "));
    }
    lam_src.push_str("f9(1)");
    let lam_parsed = parse_expr(&lam_src, &ParseLimits::CRATE).expect("parse exp_lam_record");
    let t2 = Instant::now();
    match check_with_schema(&lam_parsed, &cols, UseSite::ComputedColumn, &opts) {
        Ok(_) => {}
        Err(err) => assert_eq!(err.kind, CheckErrorKind::TooDeep),
    }
    assert!(
        t2.elapsed() < Duration::from_millis(500),
        "exp_lam_record took {:?}",
        t2.elapsed()
    );

    let entries: Vec<String> = (0..200).map(|i| format!("k{i}: {i}")).collect();
    let flat_obj = format!("{{{}}}", entries.join(", "));
    let flat_parsed = parse_expr(&flat_obj, &ParseLimits::CRATE).expect("parse flat_obj");
    assert!(check_with_schema(&flat_parsed, &cols, UseSite::ComputedColumn, &opts).is_ok());
}

#[test]
fn r2_2_duplicate_object_keys_keep_last_entry() {
    let cols = r2_columns();

    assert_eq!(
        schema_err(
            "let o = {a: 1, a: price} in o.a + 1",
            &cols,
            UseSite::ComputedColumn
        ),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_err(
            "let o = {a: \"x\", a: data.name} in slugify(o.a) == \"a\"",
            &cols,
            UseSite::AccessRule
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "let o = {a: \"x\", a: blob} in upper(o.a)",
            &cols,
            UseSite::ComputedColumn
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok(
            "let o = {a: price, a: 1} in o.a + 1",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Int
    );
}

#[test]
fn r2_3_spread_dynamic_index_and_record_merges_preserve_types() {
    let cols = r2_columns();

    for src in [
        "let o = {...obj, a: data.name} in slugify(o.a) == \"a\"",
        "let o = {a: data.name} in slugify(o[name]) == \"a\"",
        "let o = {a: data.name} in slugify(o[qty]) == \"a\"",
        "let m = (match active: when true => {a: data.name} when _ => {a: \"x\"}) in slugify(m.a) == \"a\"",
        "let m = (if active then {a: data.name} else {a: \"x\"}) in slugify(m.a) == \"a\"",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::AccessRule),
            CheckErrorKind::TypeMismatch,
            "{src}"
        );
    }

    for src in [
        "let o = {...obj, p: price} in o.p + 1",
        "let o = {a: price} in o[name] + 1",
        "let m = (if active then {p: price} else {p: 1.0}) in m.p + 1",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn),
            CheckErrorKind::MayBeEmpty,
            "{src}"
        );
    }

    for src in [
        "let o = {...obj, b: blob} in upper(o.b)",
        "let o = {a: blob} in upper(o[name])",
        "let m = (if active then {b: blob} else {b: \"x\"}) in upper(m.b)",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn),
            CheckErrorKind::TypeMismatch,
            "{src}"
        );
    }
}

#[test]
fn r2_4_to_r2_10_coalesce_pipe_expr_lists_decimal_date_and_optional_index() {
    let cols = r2_columns();

    assert_eq!(
        schema_ok("tags ?? []", &cols, UseSite::ComputedColumn),
        DtlType::Array(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_ok("maybe_tags ?? []", &cols, UseSite::ComputedColumn),
        DtlType::Array(Box::new(DtlType::String))
    );
    for src in [
        "([data.name] ?? []) == []",
        "coalesce([data.name], []) == []",
        "default([data.name], []) == []",
        "len([data.name]) == 1",
        "includes([data.name], \"a\")",
    ] {
        assert_eq!(
            schema_ok(src, &cols, UseSite::AccessRule),
            DtlType::Bool,
            "{src}"
        );
    }

    assert_eq!(
        schema_ok("(null ?? 1) + 1", &cols, UseSite::ComputedColumn),
        DtlType::Int
    );
    assert_eq!(
        schema_ok("null ?? \"a\"", &cols, UseSite::ComputedColumn),
        DtlType::String
    );

    assert_eq!(
        schema_err(
            "data.name | (if true then (x => slugify(x) == \"a\") else (x => true))",
            &cols,
            UseSite::AccessRule
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "blob | (if true then (x => upper(x)) else (x => \"a\"))",
            &cols,
            UseSite::ComputedColumn
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "price | (if true then (x => x + 1) else (x => 0))",
            &cols,
            UseSite::ComputedColumn
        ),
        CheckErrorKind::MayBeEmpty
    );

    for src in [
        "slugify(as_string([data.name])) == \"a\"",
        "slugify(lower([data.name])) == \"a\"",
        "contains([data.name], \"a\")",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::AccessRule),
            CheckErrorKind::TypeMismatch,
            "{src}"
        );
    }

    for src in ["amount ?? 1.5", "maybe_amount ?? 1.5", "1.5 ?? amount"] {
        assert_eq!(
            schema_ok(src, &cols, UseSite::ComputedColumn),
            DtlType::Decimal,
            "{src}"
        );
    }

    assert_eq!(
        schema_err("day in [...maybe_dates]", &cols, UseSite::Filter),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_ok("maybe_rec?.sub[0]", &cols, UseSite::ComputedColumn),
        DtlType::Nullable(Box::new(DtlType::String))
    );
}
