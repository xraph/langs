//! Targeted coverage tests for `dtl-lang` checker, types, and built-in signatures.

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DtlType, HostFunctionSpec, ParseLimits,
    Stability, UseSite, check_file, check_standalone, check_with_schema, parse_expr, parse_file,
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
        DtlType::Nullable(Box::new(DtlType::Any))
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

#[test]
fn remaining_depth_scope_and_arity_regions() {
    let cols = cov_columns();
    let depth_opts = CheckOptions {
        max_depth: 5,
        ..CheckOptions::default()
    };

    let deep_file =
        parse_file("fn f() -> int => 1+1+1+1+1+1", &ParseLimits::CRATE).expect("parse deep_file");
    let df_err = check_file(&deep_file, &depth_opts).expect_err("deep_file too deep");
    assert_eq!(df_err.stage, CheckStage::Check);
    assert_eq!(df_err.kind, CheckErrorKind::TooDeep);

    assert_eq!(
        schema_err("1+1+1+1+1+1", &cols, UseSite::ComputedColumn, &depth_opts),
        CheckErrorKind::TooDeep
    );

    let opts = CheckOptions::default();
    let bad_default = parse_file("fn f(a: int = nope()) -> int => a", &ParseLimits::CRATE)
        .expect("parse bad_default");
    assert_eq!(
        check_file(&bad_default, &opts)
            .expect_err("nope in default")
            .kind,
        CheckErrorKind::UnknownFunction
    );

    let short_obj =
        parse_file("fn f() -> any => {missing}", &ParseLimits::CRATE).expect("parse short_obj");
    assert_eq!(
        check_file(&short_obj, &opts)
            .expect_err("missing shorthand")
            .kind,
        CheckErrorKind::UndefinedVar
    );
    assert_eq!(
        schema_err("{missing}", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::UndefinedVar
    );

    let regex_arity = parse_file(
        "fn f() -> bool:\n  use regex\n  test(\"a\")",
        &ParseLimits::CRATE,
    )
    .expect("parse regex_arity");
    assert_eq!(
        check_file(&regex_arity, &opts)
            .expect_err("regex::test wrong arity")
            .kind,
        CheckErrorKind::WrongArity
    );

    assert_eq!(
        schema_ok(
            "if null == (qty + 1) then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        schema_ok(
            "if is_null(qty + 1) then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
}

fn host_spec(
    name: &str,
    takes: Vec<DtlType>,
    returns: DtlType,
    stability: Stability,
    outside_service: bool,
) -> HostFunctionSpec {
    HostFunctionSpec {
        name: name.to_owned(),
        min_args: takes.len(),
        max_args: Some(takes.len()),
        takes,
        returns,
        stability,
        outside_service,
    }
}

fn host_and_helper_opts() -> CheckOptions {
    let mut opts = CheckOptions::default();
    opts.host_functions.push(host_spec(
        "convert_currency",
        vec![DtlType::Float],
        DtlType::Float,
        Stability::Stable,
        true,
    ));
    opts.host_functions.push(host_spec(
        "clock_host",
        Vec::new(),
        DtlType::Timestamp,
        Stability::Clock,
        false,
    ));
    opts.host_functions.push(host_spec(
        "mylib::foo",
        vec![DtlType::Int],
        DtlType::Int,
        Stability::Stable,
        false,
    ));
    opts.host_functions.push(host_spec(
        "com.my-app::g",
        Vec::new(),
        DtlType::Int,
        Stability::Stable,
        false,
    ));
    opts.host_functions.push(host_spec(
        "com::my-app::h",
        Vec::new(),
        DtlType::Int,
        Stability::Stable,
        false,
    ));
    opts.helper_files.insert(
        "h_json".to_owned(),
        parse_file("fn h_json(x: any) -> bool => true", &ParseLimits::CRATE).expect("parse h_json"),
    );
    opts.helper_files.insert(
        "order_count".to_owned(),
        parse_file(
            "fn order_count() -> int => count(query(\"orders\"))",
            &ParseLimits::CRATE,
        )
        .expect("parse order_count"),
    );
    opts.helper_files.insert(
        "pkg::hlp".to_owned(),
        parse_file("fn hlp() -> int => 1", &ParseLimits::CRATE).expect("parse pkg::hlp"),
    );
    let mut empty = parse_file("fn e() -> int => 1", &ParseLimits::CRATE).expect("parse empty");
    empty.functions.clear();
    opts.helper_files.insert("empty_hlp".to_owned(), empty);
    opts
}

#[test]
fn remaining_host_helper_json_and_use_namespace_regions() {
    let cols = cov_columns();
    let opts = host_and_helper_opts();

    assert_eq!(
        schema_err("h_json(data)", &cols, UseSite::AccessRule, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err("convert_currency(data)", &cols, UseSite::AccessRule, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err("clock_host()", &cols, UseSite::Index, &opts),
        CheckErrorKind::NotStable
    );
    assert_eq!(
        schema_err("dataset::query(blob)", &cols, UseSite::Filter, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err("order_count(1)", &cols, UseSite::Filter, &opts),
        CheckErrorKind::WrongArity
    );
    assert_eq!(
        schema_err("empty_hlp()", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::UnknownFunction
    );

    let use_host_arity = parse_file("fn f() -> int:\n  use mylib\n  foo()", &ParseLimits::CRATE)
        .expect("parse use_host_arity");
    assert_eq!(
        check_file(&use_host_arity, &opts)
            .expect_err("mylib::foo wrong arity")
            .kind,
        CheckErrorKind::WrongArity
    );

    let use_hlp_arity = parse_file("fn f() -> int:\n  use pkg\n  hlp(1)", &ParseLimits::CRATE)
        .expect("parse use_hlp_arity");
    assert_eq!(
        check_file(&use_hlp_arity, &opts)
            .expect_err("pkg::hlp wrong arity")
            .kind,
        CheckErrorKind::WrongArity
    );

    let use_dot_colon = parse_file(
        "fn f() -> int:\n  use com.my-app\n  g() + h()",
        &ParseLimits::CRATE,
    )
    .expect("parse use_dot_colon");
    assert_eq!(
        check_file(&use_dot_colon, &opts)
            .expect("dot and colon ns ok")
            .ty,
        DtlType::Int
    );
}
