//! Regression tests for Piece 2.5 Round-3 independent review findings.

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

fn r3_columns() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col(
            "maybe_amount",
            DtlType::Nullable(Box::new(DtlType::Decimal)),
        ),
        col("blob", DtlType::Bytes),
        col("obj", DtlType::Object),
        col("data", DtlType::Json),
        col(
            "maybe_rec",
            DtlType::Nullable(Box::new(DtlType::Record(vec![(
                "a".to_owned(),
                false,
                DtlType::Int,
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
fn r3_1_non_record_object_spreads() {
    let cols = r3_columns();

    assert_eq!(
        schema_err(
            "let o = {a: \"x\", ...data} in slugify(o.a) == \"a\"",
            &cols,
            UseSite::AccessRule
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "let o = {a: data.name, ...obj} in slugify(o.a) == \"a\"",
            &cols,
            UseSite::AccessRule
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "let o = {...maybe_rec, a: 1} in o.a",
            &cols,
            UseSite::ComputedColumn
        ),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_err("let o = {...blob} in o", &cols, UseSite::ComputedColumn),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok(
            "let o = {a: 1, ...obj} in o.a + 1",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Any
    );
    assert_eq!(
        schema_ok(
            "let o = {...obj, a: 1} in o.other",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Any
    );
    assert_eq!(
        schema_ok(
            "let o = {...data, a: \"x\"} in o.other == \"y\"",
            &cols,
            UseSite::AccessRule
        ),
        DtlType::Bool
    );
    assert_eq!(
        schema_err(
            "let o = {...data, a: \"x\"} in slugify(o.other) == \"y\"",
            &cols,
            UseSite::AccessRule
        ),
        CheckErrorKind::TypeMismatch
    );
}

#[test]
fn r3_2_optional_record_fields_are_nullable_on_field_and_static_index() {
    let cols = r3_columns();

    for src in [
        "let m = (if active then {a: 1} else {b: \"x\"}) in m.a + 1",
        "let m = (if active then {a: 1} else {b: \"x\"}) in m[\"a\"] + 1",
        "let m = (match active: when true => {a: 1} when false => {b: 2} when _ => {c: 3}) in m.a + 1",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn),
            CheckErrorKind::MayBeEmpty,
            "{src}"
        );
    }

    assert_eq!(
        schema_ok(
            "let m = (if active then {a: 1} else {b: \"x\"}) in (m.a ?? 0) + 1",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Int
    );
}

#[test]
fn r3_3_coalesce_decimal_with_float_literal() {
    let cols = r3_columns();

    assert_eq!(
        schema_ok(
            "coalesce(maybe_amount, 1.5)",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Decimal
    );
    assert_eq!(
        schema_ok(
            "coalesce(1.5, maybe_amount)",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Nullable(Box::new(DtlType::Decimal))
    );
    assert_eq!(
        schema_ok(
            "1.5 | coalesce(maybe_amount)",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Nullable(Box::new(DtlType::Decimal))
    );
    assert_eq!(
        schema_ok(
            "maybe_amount | coalesce(1.5)",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Decimal
    );
}
