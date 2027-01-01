//! Round-2 coverage tests for `dtl-lang` checker and type helpers.

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DtlType, HostFunctionSpec, LambdaBody,
    ParseLimits, Stability, UseSite, check_file, check_with_schema, parse_expr, parse_file,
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
        col("name", DtlType::String),
        col("note", DtlType::Nullable(Box::new(DtlType::String))),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col("data", DtlType::Json),
    ]
}

fn host_spec(name: &str, takes: Vec<DtlType>, returns: DtlType) -> HostFunctionSpec {
    HostFunctionSpec {
        name: name.to_owned(),
        min_args: takes.len(),
        max_args: Some(takes.len()),
        takes,
        returns,
        stability: Stability::Stable,
        outside_service: false,
    }
}

fn add_helper(opts: &mut CheckOptions, name: &str, src: &str) {
    opts.helper_files.insert(
        name.to_owned(),
        parse_file(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("{name}: {e}")),
    );
}

fn schema_ok(src: &str, cols: &[ColumnSpec], site: UseSite, opts: &CheckOptions) -> DtlType {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    check_with_schema(&parsed, cols, site, opts)
        .unwrap_or_else(|e| panic!("expected Ok for {src:?} at {site:?}, got {e}"))
        .ty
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
        Ok(info) => panic!("expected Err for {src:?} at {site:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Save, "{src} at {site:?}");
    err.kind
}

#[test]
fn types_and_schema_branches() {
    let cols = r2_columns();
    let mut opts = CheckOptions::default();
    opts.host_functions
        .push(host_spec("h_any", vec![DtlType::Any], DtlType::Int));
    opts.host_functions
        .push(host_spec("h_int", vec![DtlType::Int], DtlType::Int));
    opts.host_functions
        .push(host_spec("h_flt", vec![DtlType::Float], DtlType::Float));

    assert_eq!(
        schema_ok("try note", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Nullable(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_ok("try null", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Null
    );
    assert_eq!(
        schema_err(
            "let o = {a: data.name} in slugify(o)",
            &cols,
            UseSite::AccessRule,
            &opts
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "match active: when true => amount when _ => cost",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::TypeMismatch
    );
    for bad in [
        "filter(tags, (x, x) => true)",
        "filter(tags, global => true)",
        "price | (global => 1)",
        "price | ((x, x) => x)",
    ] {
        assert_eq!(
            schema_err(bad, &cols, UseSite::ComputedColumn, &opts),
            CheckErrorKind::DuplicateVariable,
            "{bad}"
        );
    }

    assert_eq!(
        schema_ok("h_any(name)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );
    assert_eq!(
        schema_ok("h_int(data)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );
    assert_eq!(
        schema_ok("h_flt(qty)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Float
    );
    assert_eq!(
        schema_ok("\"a\" in [...tags]", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
    assert_eq!(
        schema_err("1 in [...tags]", &cols, UseSite::Filter, &opts),
        CheckErrorKind::TypeMismatch
    );
}

#[test]
fn deep_local_lambda_and_pipe_expr_chains() {
    let cols = r2_columns();
    let deep_opts = CheckOptions {
        max_depth: 10,
        ..CheckOptions::default()
    };

    let mut pipe_src = String::from("for u in [1]:\n  let f0 = x => x\n");
    for i in 1..=11 {
        let prev = i - 1;
        pipe_src.push_str(&format!("  let f{i} = x => x | (f{prev})\n"));
    }
    pipe_src.push_str("  u | (f11)");
    let p_pipe = parse_expr(&pipe_src, &ParseLimits::CRATE).expect("parse pipe chain");
    let e_pipe = check_with_schema(&p_pipe, &cols, UseSite::ComputedColumn, &deep_opts)
        .expect_err("pipe lambda call depth exceeded");
    assert_eq!(e_pipe.stage, CheckStage::Save);
    assert_eq!(e_pipe.kind, CheckErrorKind::TooDeep);
    assert!(
        e_pipe.pos.line > 1,
        "expected call-depth pos, got {}",
        e_pipe.pos.line
    );

    let mut call_src = String::from("for u in [1]:\n  let f0 = x => x\n");
    for i in 1..=11 {
        let prev = i - 1;
        call_src.push_str(&format!("  let f{i} = x => f{prev}(x)\n"));
    }
    call_src.push_str("  f11(u)");
    let p_call = parse_expr(&call_src, &ParseLimits::CRATE).expect("parse call chain");
    let e_call = check_with_schema(&p_call, &cols, UseSite::ComputedColumn, &deep_opts)
        .expect_err("call lambda call depth exceeded");
    assert_eq!(e_call.stage, CheckStage::Save);
    assert_eq!(e_call.kind, CheckErrorKind::TooDeep);
    assert!(
        e_call.pos.line > 1,
        "expected call-depth pos, got {}",
        e_call.pos.line
    );

    let mut use_deep_opts = CheckOptions {
        max_depth: 3,
        ..CheckOptions::default()
    };
    add_helper(&mut use_deep_opts, "deep::h", "fn h() -> int => 1+1+1+1+1");
    add_helper(
        &mut use_deep_opts,
        "h_deep",
        "fn h_deep() -> int => 1+1+1+1+1",
    );
    add_helper(
        &mut use_deep_opts,
        "h_outer",
        "fn h_outer() -> int => h_deep()",
    );

    let use_deep = parse_file("fn f() -> int:\n  use deep\n  h()", &ParseLimits::CRATE)
        .expect("parse use_deep");
    let err = check_file(&use_deep, &use_deep_opts).expect_err("deep::h too deep");
    assert_eq!(err.stage, CheckStage::Check);
    assert_eq!(err.kind, CheckErrorKind::TooDeep);

    assert_eq!(
        schema_err("h_outer()", &cols, UseSite::ComputedColumn, &use_deep_opts),
        CheckErrorKind::TooDeep
    );
}

#[test]
fn helper_file_caching_and_body_shapes() {
    let cols = r2_columns();
    let mut opts = CheckOptions::default();

    add_helper(&mut opts, "h_ok", "fn h_ok() -> int => 1");
    add_helper(&mut opts, "h_b", "fn h_b() -> int => 1");
    add_helper(&mut opts, "h_a", "fn h_a() -> int => h_b()");
    let mut empty = parse_file("fn e() -> int => 1", &ParseLimits::CRATE).expect("parse empty");
    empty.functions.clear();
    opts.helper_files.insert("empty_sub".to_owned(), empty);
    add_helper(
        &mut opts,
        "h_calls_empty",
        "fn h_calls_empty() -> int => empty_sub()",
    );
    add_helper(
        &mut opts,
        "h_sub_twice",
        "fn sub() -> int => 1\nfn main() -> int => sub() + sub()",
    );
    add_helper(
        &mut opts,
        "h_lam",
        "fn h_lam() -> int => len(map([1], x => x))",
    );
    add_helper(
        &mut opts,
        "h_for",
        "fn h_for() -> int => len(for x in [1]: x)",
    );
    let mut empty_block =
        parse_file("fn h_empty_blk() -> int => 1", &ParseLimits::CRATE).expect("parse empty_blk");
    empty_block.functions[0].body = LambdaBody::Block(Vec::new());
    opts.helper_files
        .insert("h_empty_blk".to_owned(), empty_block);
    add_helper(
        &mut opts,
        "h_fwd",
        "fn h1() -> int => h2()\nfn h2() -> int => 1\nfn main() -> int => h1()",
    );
    add_helper(
        &mut opts,
        "h_use_miss",
        "fn h_use_miss() -> int:\n  use foo\n  len(\"a\")",
    );
    add_helper(
        &mut opts,
        "h_local_lam",
        "fn h_local_lam() -> int:\n  let g = x => x\n  g(1)",
    );

    for src in [
        "h_ok() + h_ok()",
        "h_b() + h_a()",
        "h_calls_empty()",
        "h_sub_twice()",
        "h_lam()",
        "h_for()",
        "h_empty_blk()",
        "h_fwd()",
        "h_use_miss()",
        "h_local_lam()",
    ] {
        assert!(
            matches!(
                schema_ok(src, &cols, UseSite::ComputedColumn, &opts),
                DtlType::Int | DtlType::Any
            ),
            "{src}"
        );
    }
}
