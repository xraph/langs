//! Regression tests for Piece 2.5 Round-1 independent review findings.

use std::time::{Duration, Instant};

use dtl_lang::{
    CheckErrorKind, CheckOptions, CheckStage, ColumnSpec, DataDep, DtlType, HostFunctionSpec,
    ParseLimits, Stability, UseSite, check_file, check_file_as, check_standalone,
    check_with_schema, parse_expr, parse_file,
};

fn col(name: &str, ty: DtlType) -> ColumnSpec {
    ColumnSpec {
        name: name.to_owned(),
        ty,
    }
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

fn r1_columns() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col("qty", DtlType::Int),
        col("maybe_qty", DtlType::Nullable(Box::new(DtlType::Int))),
        col("cost", DtlType::Float),
        col("price", DtlType::Nullable(Box::new(DtlType::Float))),
        col("amount", DtlType::Decimal),
        col(
            "maybe_amount",
            DtlType::Nullable(Box::new(DtlType::Decimal)),
        ),
        col("decimals", DtlType::Array(Box::new(DtlType::Decimal))),
        col("name", DtlType::String),
        col("note", DtlType::Nullable(Box::new(DtlType::String))),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col("day", DtlType::Date),
        col("id", DtlType::Uuid),
        col("blob", DtlType::Bytes),
        col("obj", DtlType::Object),
        col("data", DtlType::Json),
        col("nullable_data", DtlType::Nullable(Box::new(DtlType::Json))),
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

fn add_helper(opts: &mut CheckOptions, name: &str, src: &str) {
    opts.helper_files.insert(
        name.to_owned(),
        parse_file(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("{name}: {e}")),
    );
}

fn r1_opts() -> CheckOptions {
    let mut opts = CheckOptions::default();
    opts.host_functions.push(host_spec(
        "convert_currency",
        vec![DtlType::Float],
        DtlType::Float,
        Stability::Stable,
        true,
    ));
    opts.host_functions.push(host_spec(
        "ext::fetch",
        Vec::new(),
        DtlType::Int,
        Stability::Stable,
        true,
    ));
    opts.host_functions.push(host_spec(
        "ext::clock",
        Vec::new(),
        DtlType::Timestamp,
        Stability::Clock,
        false,
    ));
    add_helper(
        &mut opts,
        "h_uuid_use",
        "fn h_uuid_use() -> string:\n  use id\n  uuid()",
    );
    add_helper(
        &mut opts,
        "h_regex_use",
        "fn h_regex_use(s: string) -> bool:\n  use regex\n  test(s, \"a\")",
    );
    add_helper(
        &mut opts,
        "pkg::secret_q",
        "fn secret_q() -> any => query(\"orders\")",
    );
    add_helper(
        &mut opts,
        "h_use_q",
        "fn h_use_q() -> any:\n  use pkg\n  secret_q()",
    );
    add_helper(
        &mut opts,
        "h_use_ext",
        "fn h_use_ext() -> any:\n  use ext\n  fetch()",
    );
    add_helper(
        &mut opts,
        "h_use_clock_host",
        "fn h_use_clock_host() -> any:\n  use ext\n  clock()",
    );
    add_helper(
        &mut opts,
        "h_unused_noisy",
        "fn noisy() -> any => query(\"orders\")\nfn clean() -> int => 1",
    );
    add_helper(&mut opts, "h_ok", "fn h_ok() -> int => 1");
    add_helper(
        &mut opts,
        "h_dead_ret",
        "fn h_dead_ret() -> int:\n  return 1\n  query(\"orders\")",
    );
    let deep_sum = vec!["1"; 300].join("+");
    add_helper(
        &mut opts,
        "h_deep",
        &format!("fn h_deep() -> int => {deep_sum}"),
    );
    opts
}

fn schema_ok(
    src: &str,
    cols: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> dtl_lang::CheckedInfo {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    check_with_schema(&parsed, cols, site, opts)
        .unwrap_or_else(|e| panic!("expected Ok for {src:?} at {site:?}, got {e}"))
}

fn schema_err(
    src: &str,
    cols: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> dtl_lang::CheckError {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    let err = match check_with_schema(&parsed, cols, site, opts) {
        Err(err) => err,
        Ok(info) => panic!("expected Err for {src:?} at {site:?}, got Ok({info:?})"),
    };
    assert_eq!(err.stage, CheckStage::Save, "{src} at {site:?}");
    err
}

#[test]
fn f1_nested_let_lambdas_do_not_blow_up() {
    let opts = CheckOptions::default();

    let mut cap_src = String::new();
    for i in 0..30 {
        cap_src.push_str(&format!("let f{i} = (x => x) in "));
    }
    cap_src.push('1');
    let cap_parsed = parse_expr(&cap_src, &ParseLimits::CRATE).expect("parse capture chain");
    let start = Instant::now();
    assert!(check_standalone(&cap_parsed, &opts).is_ok());
    assert!(
        start.elapsed() < Duration::from_millis(1000),
        "capture chain took {:?}",
        start.elapsed()
    );
    let start_s = Instant::now();
    assert!(check_with_schema(&cap_parsed, &[], UseSite::ComputedColumn, &opts).is_ok());
    assert!(
        start_s.elapsed() < Duration::from_millis(1000),
        "schema capture chain took {:?}",
        start_s.elapsed()
    );

    let mut call_src = String::from("let f0 = (x => x + x) in ");
    for i in 1..=20 {
        let prev = i - 1;
        call_src.push_str(&format!("let f{i} = (x => f{prev}(f{prev}(x))) in "));
    }
    call_src.push_str("f20(1)");
    let call_parsed = parse_expr(&call_src, &ParseLimits::CRATE).expect("parse call chain");
    let start_call = Instant::now();
    match check_standalone(&call_parsed, &opts) {
        Ok(_) => {}
        Err(err) => assert_eq!(err.kind, CheckErrorKind::TooDeep),
    }
    assert!(
        start_call.elapsed() < Duration::from_millis(1000),
        "call chain took {:?}",
        start_call.elapsed()
    );
    let start_call_s = Instant::now();
    match check_with_schema(&call_parsed, &[], UseSite::ComputedColumn, &opts) {
        Ok(_) => {}
        Err(err) => assert_eq!(err.kind, CheckErrorKind::TooDeep),
    }
    assert!(
        start_call_s.elapsed() < Duration::from_millis(1000),
        "schema call chain took {:?}",
        start_call_s.elapsed()
    );
}

#[test]
fn f2_helper_summary_honors_use_statements() {
    let cols = r1_columns();
    let opts = r1_opts();

    assert_eq!(
        schema_err("h_uuid_use()", &cols, UseSite::Index, &opts).kind,
        CheckErrorKind::NotStable
    );
    let rx = schema_ok("h_regex_use(name)", &cols, UseSite::Index, &opts);
    assert!(rx.data_deps.contains(&DataDep::UnicodeTables));
    assert_eq!(
        schema_err("h_use_q()", &cols, UseSite::Check, &opts).kind,
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        schema_err("h_use_ext()", &cols, UseSite::Filter, &opts).kind,
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        schema_err("h_use_clock_host()", &cols, UseSite::Index, &opts).kind,
        CheckErrorKind::NotStable
    );
}

#[test]
fn f3_json_taint_escapes_refused_in_access_rule() {
    let cols = r1_columns();
    let opts = r1_opts();
    let cases = [
        "data.name | (x => slugify(x) == \"a\")",
        "data.name | (x => slugify(x))",
        "let f = (x => slugify(x)) in data.name | (f)",
        "let f = (x => x) in slugify(data.name | (f)) == \"a\"",
        "slugify(data.name | (x => x)) == \"a\"",
        "let x = data.name in (x | (y => slugify(y) == \"a\"))",
        "let f = (x => x) in (f(data.name) | (y => slugify(y) == \"a\"))",
        "slugify([data.name]) == \"a\"",
        "join([data.name], \",\") == \"a\"",
        "json::stringify([data.name]) == \"a\"",
        "let x = first([data.name]) in slugify(x) == \"a\"",
        "let x = last([data.name]) in slugify(x) == \"a\"",
        "let a = reverse([data.name]) in slugify(a[0]) == \"a\"",
        "count_where(reverse([data.name]), x => slugify(x) == \"a\") > 0",
        "let o = {a: data.name} in slugify(o.a) == \"a\"",
        "let o = {a: data.name} in slugify(o[\"a\"]) == \"a\"",
        "let f = (x => first([x])) in slugify(f(data.name)) == \"a\"",
        "let x = concat([data.name], [\"a\"]) in slugify(x[0]) == \"a\"",
        "let x = compact([data.name]) in slugify(x[0]) == \"a\"",
        "let x = slice([data.name], 0) in slugify(x[0]) == \"a\"",
        "let x = sort([data.name]) in slugify(x[0]) == \"a\"",
        "let x = unique([data.name]) in slugify(x[0]) == \"a\"",
        "let x = filter([data.name], y => true) in slugify(x[0]) == \"a\"",
        "(\"a\" ++ data.name) == \"a\"",
        "slugify(\"a\" ++ data.name) == \"a\"",
        "\"{data.name}\" == \"a\"",
        "slugify(\"{data.name}\") == \"a\"",
    ];
    for src in cases {
        let err = schema_err(src, &cols, UseSite::AccessRule, &opts);
        assert_eq!(err.kind, CheckErrorKind::TypeMismatch, "{src}");
    }
}

#[test]
fn f4_levenshtein_long_names_stay_fast() {
    let long_name = "a".repeat(60_000);
    let cols: Vec<ColumnSpec> = (0..500)
        .map(|i| col(&format!("col_{i:04}"), DtlType::Int))
        .collect();
    let opts = CheckOptions::default();

    let parsed_var = parse_expr(&long_name, &ParseLimits::CRATE).expect("parse long var");
    let t1 = Instant::now();
    let err_var = check_with_schema(&parsed_var, &cols, UseSite::ComputedColumn, &opts)
        .expect_err("long var undefined");
    assert_eq!(err_var.kind, CheckErrorKind::UndefinedVar);
    assert_eq!(err_var.suggestion, None);
    assert!(
        t1.elapsed() < Duration::from_millis(500),
        "long var took {:?}",
        t1.elapsed()
    );

    let long_call = format!("{long_name}()");
    let parsed_fn = parse_expr(&long_call, &ParseLimits::CRATE).expect("parse long call");
    let t2 = Instant::now();
    let err_fn = check_standalone(&parsed_fn, &opts).expect_err("long call unknown");
    assert_eq!(err_fn.kind, CheckErrorKind::UnknownFunction);
    assert_eq!(err_fn.suggestion, None);
    assert!(
        t2.elapsed() < Duration::from_millis(500),
        "long call took {:?}",
        t2.elapsed()
    );
}

#[test]
fn f5_f6_nullable_decimal_and_null_ordering() {
    let cols = r1_columns();
    let opts = r1_opts();

    for src in [
        "(if active then price else note) > 1",
        "(if active then price else \"x\") > 1",
        "(match 1: when 1 => price when 2 => note when _ => 0) > 1",
        "coalesce(price, note) > 1",
        "default(price, note) > 1",
        "(if active then nullable_data else \"x\") + 1",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn, &opts).kind,
            CheckErrorKind::MayBeEmpty,
            "{src}"
        );
    }
    assert_eq!(
        schema_ok(
            "if active then nullable_data else \"x\"",
            &cols,
            UseSite::ComputedColumn,
            &opts
        )
        .ty,
        DtlType::Nullable(Box::new(DtlType::Json))
    );

    for src in [
        "(price ?? \"free\") + 1",
        "coalesce(maybe_amount, cost)",
        "amount ?? cost",
        "if active then amount else cost",
        "amount < null",
        "null < amount",
        "day < null",
        "null <= day",
        "id > null",
        "null >= id",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn, &opts).kind,
            CheckErrorKind::TypeMismatch,
            "{src}"
        );
    }
}

#[test]
fn f7_f9_f10_f11_shadowing_defaults_in_and_host_takes() {
    let cols = r1_columns();
    let opts = r1_opts();

    let shadow_builtin = "let len = (x => \"WRONG\") in let len = 3 in len([1, 2])";
    let sb_schema = schema_ok(shadow_builtin, &cols, UseSite::ComputedColumn, &opts);
    assert_eq!(sb_schema.ty, DtlType::Int);
    assert!(sb_schema.used_functions.contains("len"));
    let sb_standalone = check_standalone(
        &parse_expr(shadow_builtin, &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect("standalone shadow builtin ok");
    assert!(sb_standalone.used_functions.contains("len"));

    let shadow_non_builtin = "let f = (x => \"WRONG\") in let f = 3 in f(1)";
    assert_eq!(
        check_standalone(
            &parse_expr(shadow_non_builtin, &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("standalone shadow non-builtin")
        .kind,
        CheckErrorKind::UnknownFunction
    );
    assert_eq!(
        schema_err(shadow_non_builtin, &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::UnknownFunction
    );

    let def_rand = check_file(
        &parse_file("fn f(x: any = random()) -> int => 1", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect("default random ok");
    assert_eq!(def_rand.stability, Stability::Random);
    assert!(def_rand.used_functions.contains("random"));

    let def_q = check_file(
        &parse_file(
            "fn f(x: any = query(\"orders\")) -> int => 1",
            &ParseLimits::CRATE,
        )
        .unwrap(),
        &opts,
    )
    .expect("default query ok");
    assert!(def_q.uses_query);
    assert!(def_q.used_functions.contains("dataset::query"));

    let def_u = check_file(
        &parse_file(
            "fn f(x: any = upper(\"a\")) -> int => 1",
            &ParseLimits::CRATE,
        )
        .unwrap(),
        &opts,
    )
    .expect("default upper ok");
    assert!(def_u.data_deps.contains(&DataDep::UnicodeTables));

    let def_prev = check_file(
        &parse_file("fn f(a: int, b: int = a) -> int => b", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect("default earlier param ok");
    let no_free: [dtl_lang::FreeName; 0] = [];
    assert_eq!(def_prev.free, no_free);
}

#[test]
fn f10_f11_in_element_ids_and_host_takes() {
    let cols = r1_columns();
    let opts = r1_opts();

    assert_eq!(
        schema_ok("day in [\"2026-01-01\"]", &cols, UseSite::Filter, &opts).ty,
        DtlType::Bool
    );
    assert_eq!(
        schema_err("day in [\"2026-02-29\"]", &cols, UseSite::Filter, &opts).kind,
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok(
            "id in [\"550e8400-e29b-41d4-a716-446655440000\"]",
            &cols,
            UseSite::Filter,
            &opts
        )
        .ty,
        DtlType::Bool
    );
    assert_eq!(
        schema_ok("amount in [1.5]", &cols, UseSite::Filter, &opts).ty,
        DtlType::Bool
    );

    assert_eq!(
        schema_err(
            "convert_currency(\"bad\")",
            &cols,
            UseSite::BackgroundJob,
            &opts
        )
        .kind,
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_err(
            "convert_currency(price)",
            &cols,
            UseSite::BackgroundJob,
            &opts
        )
        .kind,
        CheckErrorKind::MayBeEmpty
    );
}

#[test]
fn f12_f13_f14_bytes_chains_isolation_and_dup_bindings() {
    let cols = r1_columns();
    let mut opts = r1_opts();

    for src in [
        "\"{blob}\"",
        "obj[blob]",
        "join([blob], \",\")",
        "sort([blob])",
        "blob | (x => upper(x))",
    ] {
        assert_eq!(
            schema_err(src, &cols, UseSite::ComputedColumn, &opts).kind,
            CheckErrorKind::TypeMismatch,
            "{src}"
        );
    }
    assert_eq!(
        schema_err(
            "price | (x => x + 1)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        )
        .kind,
        CheckErrorKind::MayBeEmpty
    );

    for i in 0..399 {
        add_helper(
            &mut opts,
            &format!("chain_{i}"),
            &format!("fn chain_{i}() -> any => chain_{}()", i + 1),
        );
    }
    add_helper(
        &mut opts,
        "chain_399",
        "fn chain_399() -> any => query(\"orders\")",
    );
    let t = Instant::now();
    assert_eq!(
        schema_err("chain_0()", &cols, UseSite::Check, &opts).kind,
        CheckErrorKind::NotAllowedHere
    );
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "400-helper chain took {:?}",
        t.elapsed()
    );

    let unused = schema_ok("h_unused_noisy() == 1", &cols, UseSite::Check, &opts);
    assert_eq!(unused.ty, DtlType::Bool);
    assert!(!unused.uses_query);

    let iso = parse_file(
        "fn noisy() -> any => query(\"orders\")\nfn f() -> int => 42",
        &ParseLimits::CRATE,
    )
    .expect("parse iso");
    let iso_info = check_file_as(&iso, Some("f"), &opts).expect("iso ok");
    assert!(!iso_info.uses_query);
    assert!(!iso_info.used_functions.contains("dataset::query"));

    for bad_bind in [
        "for global in [1]: global",
        "for x, global in [1]: x",
        "for x, x in [1]: x",
        "global => global",
        "(x, x) => x",
        "fn(global) => global",
    ] {
        let parsed = parse_expr(bad_bind, &ParseLimits::CRATE)
            .unwrap_or_else(|e| panic!("parse {bad_bind:?}: {e}"));
        let err = match check_standalone(&parsed, &opts) {
            Err(err) => err,
            Ok(info) => panic!("expected DuplicateVariable for {bad_bind:?}, got Ok({info:?})"),
        };
        assert_eq!(err.kind, CheckErrorKind::DuplicateVariable, "{bad_bind}");
    }
}

#[test]
fn f15_to_f21_and_deep_match_pattern_stack_safety() {
    let cols = r1_columns();
    let opts = r1_opts();

    assert_eq!(
        schema_err("min(amount, cost)", &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        schema_ok("abs(amount)", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::Decimal
    );
    assert_eq!(
        schema_ok(
            "sum_squares(decimals)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        )
        .ty,
        DtlType::Float
    );
    assert_eq!(
        schema_err(
            "let o = {p: price} in o.p + 1",
            &cols,
            UseSite::ComputedColumn,
            &opts
        )
        .kind,
        CheckErrorKind::MayBeEmpty
    );

    let caller = check_file(
        &parse_file("fn f() -> int => h_ok()", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect("caller h_ok");
    assert!(caller.used_functions.contains("h_ok"));

    assert_eq!(
        schema_err("query(data.name)", &cols, UseSite::AccessRule, &opts).kind,
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        schema_err(
            "dataset::query(data.name)",
            &cols,
            UseSite::AccessRule,
            &opts
        )
        .kind,
        CheckErrorKind::NotAllowedHere
    );

    assert_eq!(
        schema_ok("maybe_rec?.sub.name", &cols, UseSite::ComputedColumn, &opts).ty,
        DtlType::Nullable(Box::new(DtlType::String))
    );
    assert_eq!(
        schema_ok("h_dead_ret() == 1", &cols, UseSite::Check, &opts).ty,
        DtlType::Bool
    );
    assert_eq!(
        schema_err("tags[maybe_qty]", &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        schema_err("h_deep()", &cols, UseSite::ComputedColumn, &opts).kind,
        CheckErrorKind::TooDeep
    );

    let handle = std::thread::Builder::new()
        .stack_size(1_048_576)
        .spawn(|| {
            let make_match = |depth: usize| {
                let mut src = String::new();
                for _ in 0..depth {
                    src.push_str("match 1: when _ => ");
                }
                src.push('1');
                src
            };
            let wide_limits = ParseLimits {
                max_depth: 300,
                ..ParseLimits::CRATE
            };
            let m254 = parse_expr(&make_match(254), &wide_limits).expect("parse match 254");
            assert!(check_standalone(&m254, &CheckOptions::default()).is_ok());

            let m260 = parse_expr(&make_match(260), &wide_limits).expect("parse match 260");
            let err =
                check_standalone(&m260, &CheckOptions::default()).expect_err("match 260 too deep");
            assert_eq!(err.kind, CheckErrorKind::TooDeep);
        })
        .expect("spawn 1 MiB stack thread");
    handle.join().expect("match stack thread panicked");
}
