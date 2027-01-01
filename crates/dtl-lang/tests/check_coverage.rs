//! Targeted coverage tests for `dtl-lang` checker, types, and built-in signatures.

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DtlType, ParseLimits, UseSite,
    check_file, check_standalone, check_with_schema, parse_expr, parse_file,
};

fn col(name: &str, ty: DtlType) -> ColumnSpec {
    ColumnSpec {
        name: name.to_owned(),
        ty,
    }
}

fn cov_columns() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col("qty", DtlType::Int),
        col("cost", DtlType::Float),
        col("price", DtlType::Nullable(Box::new(DtlType::Float))),
        col("name", DtlType::String),
        col("note", DtlType::Nullable(Box::new(DtlType::String))),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col(
            "maybe_tags",
            DtlType::Nullable(Box::new(DtlType::Array(Box::new(DtlType::String)))),
        ),
        col("day", DtlType::Date),
        col("id", DtlType::Uuid),
        col("data", DtlType::Json),
        col("blob", DtlType::Bytes),
        col("dyn_col", DtlType::Any),
        col(
            "maybe_rec",
            DtlType::Nullable(Box::new(DtlType::Record(vec![(
                "name".to_owned(),
                false,
                DtlType::String,
            )]))),
        ),
    ]
}

fn schema_ok(src: &str, cols: &[ColumnSpec], site: UseSite, opts: &CheckOptions) -> DtlType {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let info = check_with_schema(&parsed, cols, site, opts)
        .unwrap_or_else(|e| panic!("expected Ok for {src:?}, got {e}"));
    assert_eq!(info.expr_types.len(), parsed.ast.exprs().len());
    info.ty
}

fn schema_err(
    src: &str,
    cols: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> CheckErrorKind {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let err = match check_with_schema(&parsed, cols, site, opts) {
        Err(err) => err,
        Ok(info) => panic!("expected Err for {src:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Save, "{src}");
    err.kind
}

#[test]
fn builtins_and_types_branches() {
    let cols = cov_columns();
    let opts = CheckOptions::default();

    assert_eq!(
        schema_ok(
            "reduce([1, 2], 0, (a, x) => a + x)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Any
    );
    assert_eq!(
        schema_ok(
            "if active then data else \"x\"",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Json
    );
    assert_eq!(
        schema_ok(
            "if active then price else note",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Any
    );
    assert_eq!(
        schema_ok(
            "if active then [qty] else [cost]",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Float))
    );
    assert_eq!(
        schema_err("day == \"202a-01-01\"", &cols, UseSite::Filter, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok(
            "\"550e8400-e29b-41d4-a716-446655440000\" == id",
            &cols,
            UseSite::Filter,
            &opts
        ),
        DtlType::Bool
    );

    let typed_params = parse_file(
        "fn f(b: array, c: object, d: datetime, e: decimal, g: date, h: uuid, i: bytes, j: json) -> int => 1",
        &ParseLimits::CRATE,
    )
    .expect("parse typed_params");
    let info = check_file(&typed_params, &opts).expect("typed_params ok");
    assert_eq!(info.ty, DtlType::Int);
}

#[test]
fn checker_scope_operator_postfix_and_narrowing_branches() {
    let cols = cov_columns();
    let opts = CheckOptions::default();

    let shadow_lambda = parse_expr(
        "let f = (x => x) in let f = (y => y + 1) in f(1)",
        &ParseLimits::CRATE,
    )
    .expect("parse shadow_lambda");
    assert!(check_standalone(&shadow_lambda, &opts).is_ok());

    let dead_after_return = parse_file("fn f() -> int:\n  return 1\n  2", &ParseLimits::CRATE)
        .expect("parse dead_after_return");
    assert_eq!(
        check_file(&dead_after_return, &opts)
            .expect("dead_after_return ok")
            .ty,
        DtlType::Int
    );

    let ns_var = parse_file("fn f() -> any => ns::x", &ParseLimits::CRATE).expect("parse ns_var");
    let ns_err = check_file(&ns_var, &opts).expect_err("ns::x undefined");
    assert_eq!(ns_err.stage, CheckStage::Check);
    assert_eq!(ns_err.kind, CheckErrorKind::UndefinedVar);

    assert_eq!(
        schema_ok(
            "for t in tags: upper(t)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_ok(
            "if qty == null then 0 else qty",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        schema_err("upper(blob)", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok(
            "sort_by(tags, \"name\")",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Any))
    );
    assert_eq!(
        schema_err("note ++ \"!\"", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_ok("dyn_col + 1", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Any
    );
    assert_eq!(
        schema_ok("name + \"!\"", &cols, UseSite::ComputedColumn, &opts),
        DtlType::String
    );
    assert_eq!(
        schema_err("-name", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err("note.x", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::MayBeEmpty
    );
}

#[test]
fn checker_postfix_and_narrowing_branches() {
    let cols = cov_columns();
    let opts = CheckOptions::default();

    assert_eq!(
        schema_ok("maybe_rec?.name", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Nullable(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_err("maybe_tags[0]", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_ok("data[0]", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Json
    );
    assert_eq!(
        schema_ok("maybe_tags?.[0]", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Nullable(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_ok(
            "if null == price then 0.0 else price + 1.0",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Float
    );
    assert_eq!(
        schema_ok(
            "if qty == 1 then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        schema_ok(
            "if is_null(> 1) then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        schema_ok(
            "if (qty + 1) == null then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
}

#[test]
fn checker_helper_file_resolution_and_effects() {
    let cols = cov_columns();
    let mut opts = CheckOptions::default();

    opts.helper_files.insert(
        "pkg::hlp".to_owned(),
        parse_file("fn hlp() -> int => 1", &ParseLimits::CRATE).expect("parse pkg::hlp"),
    );
    opts.helper_files.insert(
        "typed_hlp".to_owned(),
        parse_file(
            "type Num = int\nfn typed_hlp(x: Num) -> Num => x",
            &ParseLimits::CRATE,
        )
        .expect("parse typed_hlp"),
    );
    opts.helper_files.insert(
        "q_long".to_owned(),
        parse_file(
            "fn q_long() -> any => dataset::query(\"orders\")",
            &ParseLimits::CRATE,
        )
        .expect("parse q_long"),
    );

    opts.helper_files.insert(
        "def_hlp".to_owned(),
        parse_file("fn def_hlp(x: int = 1) -> int => x", &ParseLimits::CRATE)
            .expect("parse def_hlp"),
    );

    let caller = parse_file("fn f() -> int:\n  use pkg\n  hlp()", &ParseLimits::CRATE)
        .expect("parse caller");
    assert_eq!(
        check_file(&caller, &opts).expect("caller ok").ty,
        DtlType::Int
    );

    assert_eq!(
        schema_ok("typed_hlp(1)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );
    assert_eq!(
        schema_ok("def_hlp()", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );
    assert_eq!(
        schema_err("q_long()", &cols, UseSite::Check, &opts),
        CheckErrorKind::NotAllowedHere
    );
}
