//! Round-3 coverage tests for record type budgets, merges, and spreads in `dtl-lang`.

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

fn big_record(prefix: &str, count: usize) -> DtlType {
    DtlType::Record(
        (0..count)
            .map(|i| (format!("{prefix}{i}"), false, DtlType::Int))
            .collect(),
    )
}

fn nested_record(depth: usize, leaf: DtlType) -> DtlType {
    let mut ty = leaf;
    for _ in 0..depth {
        ty = DtlType::Record(vec![("n".to_owned(), false, ty)]);
    }
    ty
}

fn r3_columns() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col("name", DtlType::String),
        col("amount", DtlType::Decimal),
        col(
            "maybe_amount",
            DtlType::Nullable(Box::new(DtlType::Decimal)),
        ),
        col(
            "maybe_tags",
            DtlType::Nullable(Box::new(DtlType::Array(Box::new(DtlType::String)))),
        ),
        col("big_a", big_record("a", 300)),
        col("big_b", big_record("b", 300)),
        col(
            "maybe_big_a",
            DtlType::Nullable(Box::new(big_record("a", 300))),
        ),
        col(
            "maybe_big_b",
            DtlType::Nullable(Box::new(big_record("b", 300))),
        ),
        col("deep16", nested_record(16, DtlType::Int)),
        col("deep17", nested_record(17, DtlType::Int)),
        col("deep17_b", nested_record(17, DtlType::String)),
        col(
            "dup_rec",
            DtlType::Record(vec![
                ("a".to_owned(), false, DtlType::Int),
                ("a".to_owned(), false, DtlType::String),
            ]),
        ),
        col(
            "dyn_rec",
            DtlType::Record(vec![
                ("x".to_owned(), false, big_record("x", 300)),
                ("y".to_owned(), false, big_record("y", 300)),
            ]),
        ),
        col(
            "rec_a",
            DtlType::Record(vec![
                ("a".to_owned(), false, DtlType::Int),
                ("b".to_owned(), false, DtlType::String),
            ]),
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
fn record_budget_too_deep_paths() {
    let cols = r3_columns();

    for src in [
        "coalesce(big_a, big_b)",
        "let f = x => x in f(deep17)",
        "{a: deep16}",
        "if active then deep17 else deep17_b",
        "if active then big_a else big_b",
        "if active then {a: big_a} else {b: big_a}",
        "[big_a, big_b]",
        "match active: when true => big_a when _ => big_b",
        "maybe_big_a ?? maybe_big_b",
        "dyn_rec[name]",
        "{...big_a, ...big_b}",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn),
            CheckErrorKind::TooDeep,
            "{src}"
        );
    }
}

#[test]
fn record_merges_spreads_arrays_and_decimal_coalesce() {
    let cols = r3_columns();

    let merged_dup = schema_ok(
        "if active then dup_rec else {b: 1}",
        &cols,
        UseSite::ComputedColumn,
    );
    assert!(matches!(merged_dup, DtlType::Record(_)));

    let merged_opt = schema_ok(
        "if active then {a: 1} else {b: 2}",
        &cols,
        UseSite::ComputedColumn,
    );
    assert_eq!(
        merged_opt,
        DtlType::Record(vec![
            ("a".to_owned(), true, DtlType::Int),
            ("b".to_owned(), true, DtlType::Int),
        ])
    );

    assert_eq!(
        schema_ok("[amount] ?? [1]", &cols, UseSite::ComputedColumn),
        DtlType::Array(Box::new(DtlType::Decimal))
    );
    assert_eq!(
        schema_err("[amount] ?? [1.5]", &cols, UseSite::ComputedColumn),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok("[amount] == [1]", &cols, UseSite::Filter),
        DtlType::Bool
    );
    assert_eq!(
        schema_err("[amount] == [1.5]", &cols, UseSite::Filter),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err("[...maybe_tags]", &cols, UseSite::ComputedColumn),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_ok("let o = {name} in o.name", &cols, UseSite::ComputedColumn),
        DtlType::String
    );
    assert_eq!(
        schema_ok("{...rec_a, a: 1}", &cols, UseSite::ComputedColumn),
        DtlType::Record(vec![
            ("a".to_owned(), false, DtlType::Int),
            ("b".to_owned(), false, DtlType::String),
        ])
    );
    assert_eq!(
        schema_ok(
            "1 | (if true then (x => x + 1) else (x => 0))",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Any
    );
    assert_eq!(
        schema_ok("1.5 ?? maybe_amount", &cols, UseSite::ComputedColumn),
        DtlType::Nullable(Box::new(DtlType::Decimal))
    );
    assert_eq!(
        schema_ok(
            "let m = (if active then {a: 1} else {b: 2}) in m[name]",
            &cols,
            UseSite::ComputedColumn
        ),
        DtlType::Nullable(Box::new(DtlType::Int))
    );
}
