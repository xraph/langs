//! Targeted regression tests killing surviving `cargo-mutants` mutants in `dtl-lang`.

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

fn host_spec(name: &str, returns: DtlType) -> HostFunctionSpec {
    HostFunctionSpec {
        name: name.to_owned(),
        min_args: 0,
        max_args: Some(0),
        takes: Vec::new(),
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

fn mk_cols() -> Vec<ColumnSpec> {
    vec![
        col("active", DtlType::Bool),
        col("qty", DtlType::Int),
        col("cost", DtlType::Float),
        col("price", DtlType::Nullable(Box::new(DtlType::Float))),
        col("amount", DtlType::Decimal),
        col("name", DtlType::String),
        col("note", DtlType::Nullable(Box::new(DtlType::String))),
        col("tags", DtlType::Array(Box::new(DtlType::String))),
        col("day", DtlType::Date),
        col("id", DtlType::Uuid),
        col("blob", DtlType::Bytes),
        col("data", DtlType::Json),
        col("dyn_col", DtlType::Any),
        col("made", DtlType::Timestamp),
        col(
            "rec_int",
            DtlType::Record(vec![("a".to_owned(), false, DtlType::Int)]),
        ),
        col("big_2", big_record("s", 2)),
        col("big_100", big_record("p", 100)),
        col("big_210", big_record("q", 210)),
        col("big_300", big_record("r", 300)),
        col("rec_511", big_record("k", 511)),
        col("rec_512", big_record("k", 512)),
        col("deep16", nested_record(16, DtlType::Int)),
        col("deep17", nested_record(17, DtlType::Int)),
        col(
            "arr_deep17",
            DtlType::Array(Box::new(nested_record(17, DtlType::Int))),
        ),
    ]
}

fn mk_opts() -> CheckOptions {
    let mut opts = CheckOptions::default();
    opts.host_functions
        .push(host_spec("dec_host", DtlType::Decimal));
    opts.host_functions
        .push(host_spec("bytes_host", DtlType::Bytes));
    opts.host_functions.push(HostFunctionSpec {
        name: "pkg::is_null".to_owned(),
        min_args: 1,
        max_args: Some(1),
        takes: vec![DtlType::Any],
        returns: DtlType::Bool,
        stability: Stability::Stable,
        outside_service: false,
    });
    add_helper(
        &mut opts,
        "h_pick",
        "fn h_pick() -> any => query(\"orders\")\nfn other() -> int => 1",
    );
    add_helper(
        &mut opts,
        "h_ns_local",
        "fn sub() -> any => query(\"orders\")\nfn h_ns_local() -> int:\n  sub::x()",
    );
    add_helper(
        &mut opts,
        "h_chain_main_first",
        "fn h_chain_main_first() -> any => b()\nfn a() -> any => query(\"orders\")\nfn b() -> any => a()",
    );
    add_helper(
        &mut opts,
        "h_chain_fwd",
        "fn a() -> any => b()\nfn b() -> any => query(\"orders\")\nfn h_chain_fwd() -> any => a()",
    );
    add_helper(
        &mut opts,
        "h_lam_q",
        "fn h_lam_q() -> any => map([1], x => query(\"orders\"))",
    );
    add_helper(
        &mut opts,
        "h_for_q",
        "fn h_for_q() -> any => for x in [1]: query(\"orders\")",
    );
    add_helper(&mut opts, "h_list", "fn h_list() -> int[] => [1]");
    add_helper(&mut opts, "h_flt", "fn h_flt() -> float => 1.0");
    add_helper(&mut opts, "h_bool", "fn h_bool() -> bool => true");
    add_helper(&mut opts, "h_arr", "fn h_arr() -> array => [1]");
    add_helper(&mut opts, "h_obj", "fn h_obj() -> object => {}");
    add_helper(&mut opts, "h_dt", "fn h_dt() -> datetime => now()");
    add_helper(&mut opts, "h_dec", "fn h_dec() -> decimal => 1");
    add_helper(&mut opts, "h_date", "fn h_date() -> date => \"2026-01-01\"");
    add_helper(
        &mut opts,
        "h_uuid",
        "fn h_uuid() -> uuid => \"550e8400-e29b-41d4-a716-446655440000\"",
    );
    add_helper(&mut opts, "h_bytes", "fn h_bytes() -> bytes => \"\"");
    add_helper(&mut opts, "h_json", "fn h_json() -> json => {}");
    opts
}

fn s_ok(src: &str, cols: &[ColumnSpec], site: UseSite, opts: &CheckOptions) -> DtlType {
    let parsed = parse_expr(src, &ParseLimits::CRATE)
        .unwrap_or_else(|e| panic!("failed to parse {src:?}: {e}"));
    check_with_schema(&parsed, cols, site, opts)
        .unwrap_or_else(|e| panic!("expected Ok for {src:?} at {site:?}, got {e}"))
        .ty
}

fn s_err(src: &str, cols: &[ColumnSpec], site: UseSite, opts: &CheckOptions) -> CheckErrorKind {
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
fn builtins_blocks_standalone_and_narrowing_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    assert_eq!(
        s_err(
            "reduce(tags, 0, (a, x) => a + x)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        s_ok("abs(qty)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );

    assert_eq!(
        s_ok(
            "for x in [1]:\n  let y = 1\n  y",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Int))
    );
    assert_eq!(
        s_ok(
            "for x in [1]:\n  let y = 1",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Null))
    );
    assert_eq!(
        s_ok(
            "for x in [1]:\n  return 1\n  missing",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Int))
    );
    assert_eq!(
        s_ok(
            "for x in [1]:\n  1\n  2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Array(Box::new(DtlType::Int))
    );
    assert_eq!(
        s_ok(
            "let g = fn(x):\n  let y = 1\n  y\nin 1 + g(1)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
}

#[test]
fn standalone_and_narrowing_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    let dec_coal = parse_expr("coalesce(dec_host(), 1.5)", &ParseLimits::CRATE).expect("parse");
    assert_eq!(
        check_standalone(&dec_coal, &opts)
            .expect("standalone dec_host ok")
            .ty,
        DtlType::Any
    );
    assert_eq!(
        s_ok("\"{data}\"", &cols, UseSite::ComputedColumn, &opts),
        DtlType::String
    );
    assert_eq!(
        s_ok("data ++ \"a\"", &cols, UseSite::ComputedColumn, &opts),
        DtlType::String
    );
    assert_eq!(
        s_ok(
            "\"a\" ++ \"b\" == \"ab\"",
            &cols,
            UseSite::AccessRule,
            &opts
        ),
        DtlType::Bool
    );
    let bytes_up = parse_expr("upper(bytes_host())", &ParseLimits::CRATE).expect("parse");
    assert_eq!(
        check_standalone(&bytes_up, &opts)
            .expect("standalone bytes_host ok")
            .ty,
        DtlType::String
    );
    for src in [
        "\"{bytes_host()}\"",
        "bytes_host() ++ \"a\"",
        "bytes_host() | (x => x)",
    ] {
        let parsed = parse_expr(src, &ParseLimits::CRATE).expect("parse bytes standalone");
        assert!(
            check_standalone(&parsed, &opts).is_ok(),
            "expected standalone Ok for {src}"
        );
    }
    let ns_free = parse_expr("a::b", &ParseLimits::CRATE).expect("parse");
    assert_eq!(
        check_standalone(&ns_free, &opts)
            .expect("standalone a::b ok")
            .free[0]
            .name,
        "a::b"
    );

    for bad in [
        "price != null or price > 10",
        "price == null and price > 10",
        "if is_number(price) then 0.0 else price + 1.0",
        "if pkg::is_null(price) then 0.0 else price + 1.0",
        "let is_null = ((x, y) => true) in if is_null(price, 0) then 0.0 else price + 1.0",
    ] {
        assert_eq!(
            s_err(bad, &cols, UseSite::ComputedColumn, &opts),
            CheckErrorKind::MayBeEmpty,
            "{bad}"
        );
    }
    assert_eq!(
        s_err(
            "if note then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::NotACondition
    );
    assert_eq!(
        s_ok(
            "if not (price != null) then 0.0 else price + 1.0",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Float
    );
}

#[test]
fn lambdas_helpers_arithmetic_and_postfix_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    assert_eq!(
        s_err(
            "let f = (x => slugify(x) == \"a\") in let g = f in data.name | (g)",
            &cols,
            UseSite::AccessRule,
            &opts
        ),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        s_ok(
            "let f = (x => x + 1) in let g = f in g(1)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        check_standalone(
            &parse_expr(
                "let f = (x => x + 1) in let g = f in g(1)",
                &ParseLimits::CRATE
            )
            .unwrap(),
            &opts
        )
        .expect("aliased local lambda call")
        .ty,
        DtlType::Any
    );
    let ns_lam = parse_expr(
        "let pkg = (x => x) in let g = pkg::sub in g(1)",
        &ParseLimits::CRATE,
    )
    .expect("parse ns_lam");
    assert_eq!(
        check_standalone(&ns_lam, &opts)
            .expect_err("pkg::sub is not a lambda")
            .kind,
        CheckErrorKind::UnknownFunction
    );
    let ns_call =
        parse_expr("let len = (x => x) in len::sub()", &ParseLimits::CRATE).expect("parse ns_call");
    assert_eq!(
        check_standalone(&ns_call, &opts)
            .expect_err("len::sub unknown")
            .kind,
        CheckErrorKind::UnknownFunction
    );

    assert_eq!(
        s_err("h_pick() == 1", &cols, UseSite::Check, &opts),
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        s_ok("h_ns_local() == 1", &cols, UseSite::Check, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_err("h_chain_main_first() == 1", &cols, UseSite::Check, &opts),
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        s_ok("h_chain_fwd() == 1", &cols, UseSite::Check, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_err("h_lam_q() == 1", &cols, UseSite::Check, &opts),
        CheckErrorKind::NotAllowedHere
    );
    assert_eq!(
        s_err("h_for_q() == 1", &cols, UseSite::Check, &opts),
        CheckErrorKind::NotAllowedHere
    );
}

#[test]
fn depth_arithmetic_and_postfix_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    let depth3 = CheckOptions {
        max_depth: 3,
        ..opts.clone()
    };
    assert_eq!(
        check_standalone(
            &parse_expr("x => (1+1+1+1+1)", &ParseLimits::CRATE).unwrap(),
            &depth3
        )
        .expect_err("lambda body depth")
        .kind,
        CheckErrorKind::TooDeep
    );
    assert_eq!(
        check_standalone(
            &parse_expr("for x in [1]: (1+1+1+1+1)", &ParseLimits::CRATE).unwrap(),
            &depth3
        )
        .expect_err("for body depth")
        .kind,
        CheckErrorKind::TooDeep
    );

    assert_eq!(
        s_err("blob + qty", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::TypeMismatch
    );
    assert_eq!(
        s_err("qty + blob", &cols, UseSite::ComputedColumn, &opts),
        CheckErrorKind::TypeMismatch
    );
    for bad in [
        "blob + data",
        "data + blob",
        "blob + dyn_col",
        "dyn_col + blob",
    ] {
        assert_eq!(
            s_err(bad, &cols, UseSite::ComputedColumn, &opts),
            CheckErrorKind::TypeMismatch,
            "{bad}"
        );
    }
    assert_eq!(
        check_standalone(
            &parse_expr("\"a\" + \"b\"", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect("str + str")
        .ty,
        DtlType::String
    );
    assert_eq!(
        check_standalone(&parse_expr("1 + 2", &ParseLimits::CRATE).unwrap(), &opts)
            .expect("int + int")
            .ty,
        DtlType::Int
    );
    assert_eq!(
        check_standalone(
            &parse_expr("\"a\" + x", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect("str + any")
        .ty,
        DtlType::Any
    );
    assert_eq!(
        check_standalone(
            &parse_expr("x + \"a\"", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect("any + str")
        .ty,
        DtlType::Any
    );
    assert_eq!(
        s_ok("rec_int?.a + 1", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Int
    );
    assert_eq!(
        s_ok("tags?.[0] + \"!\"", &cols, UseSite::ComputedColumn, &opts),
        DtlType::String
    );
    assert_eq!(
        s_ok("coalesce(qty, 1.5)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Float
    );
    assert_eq!(
        s_ok("coalesce(1.5, qty)", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Float
    );
}

#[test]
fn op_pos_kills() {
    let opts = mk_opts();

    let ml = check_standalone(
        &parse_expr("3 +\n\"abc\"", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect_err("multiline op pos");
    assert_eq!((ml.pos.line, ml.pos.column), (1, 2));

    let tight = check_standalone(
        &parse_expr("3+\"abc\"", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect_err("tight op pos");
    assert_eq!((tight.pos.line, tight.pos.column), (1, 2));

    let asym = check_standalone(
        &parse_expr("3   +  \"abc\"", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect_err("asym op pos");
    assert_eq!((asym.pos.line, asym.pos.column, asym.pos.offset), (1, 4, 3));

    let one_sp = check_standalone(
        &parse_expr("3 + \"abc\"", &ParseLimits::CRATE).unwrap(),
        &opts,
    )
    .expect_err("one-space op pos");
    assert_eq!(
        (one_sp.pos.line, one_sp.pos.column, one_sp.pos.offset),
        (1, 3, 2)
    );
}

#[test]
fn levenshtein_and_suggest_kills() {
    let opts = mk_opts();

    assert_eq!(
        check_file(
            &parse_file("fn f(price: int) -> int => xprice", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("insert")
        .suggestion
        .as_deref(),
        Some("price")
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(price: int) -> int => prce", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("delete")
        .suggestion
        .as_deref(),
        Some("price")
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(price: int) -> int => pxice", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("sub")
        .suggestion
        .as_deref(),
        Some("price")
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(abcd: int) -> int => axyd", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("len 4 dist 2")
        .suggestion,
        None
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(abcde: int) -> int => axcye", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("len 5 dist 2")
        .suggestion
        .as_deref(),
        Some("abcde")
    );
    assert_eq!(
        check_file(
            &parse_file(
                "fn f(p_rice: int, price: int) -> int => pricz",
                &ParseLimits::CRATE
            )
            .unwrap(),
            &opts
        )
        .expect_err("closer wins over alpha")
        .suggestion
        .as_deref(),
        Some("price")
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(abc: int) -> int => xabxc", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("delete from target keeps dist 2")
        .suggestion
        .as_deref(),
        Some("abc")
    );
    assert_eq!(
        check_file(
            &parse_file("fn f(abc: int) -> int => abxxx", &ParseLimits::CRATE).unwrap(),
            &opts
        )
        .expect_err("dist 3 exceeds max_dist 2")
        .suggestion,
        None
    );
}

#[test]
fn types_budget_compat_dates_and_resolve_type_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    assert!(matches!(
        s_ok(
            "let f = x => x in f(rec_511)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Record(_)
    ));
    assert_eq!(
        s_err(
            "let f = x => x in f(rec_512)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::TooDeep
    );
    assert!(matches!(
        s_ok(
            "let f = x => x in f(deep16)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Record(_)
    ));
    assert_eq!(
        s_err(
            "let f = x => x in f(arr_deep17)",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::TooDeep
    );
    assert!(matches!(
        s_ok(
            "{k: big_100, a: big_300, a: big_2, b: big_210}",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Record(_)
    ));
    assert_eq!(
        s_err(
            "let m = (if active then (if active then {a: 1} else {b: 2}) else {a: 3}) in m.a + 1",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        CheckErrorKind::MayBeEmpty
    );
    assert_eq!(
        s_ok(
            "if active then price else null",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Nullable(Box::new(DtlType::Float))
    );
    assert_eq!(
        s_ok(
            "if active then qty else null",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Nullable(Box::new(DtlType::Int))
    );
    assert_eq!(
        s_ok(
            "if active then null else qty",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Nullable(Box::new(DtlType::Int))
    );
    assert_eq!(
        s_ok("null == name", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_ok("name == null", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_ok("data == name", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
}

#[test]
fn compat_dates_and_resolve_type_kills() {
    let cols = mk_cols();
    let opts = mk_opts();

    for bad in [
        "blob == data",
        "data == blob",
        "\"2026-02-29\" == day",
        "\"bad\" == day",
        "\"not-a-uuid\" == id",
        "[day] == [\"2026-01-01\"]",
        "[\"2026-01-01\"] == [day]",
        "[id] == [\"550e8400-e29b-41d4-a716-446655440000\"]",
        "[\"550e8400-e29b-41d4-a716-446655440000\"] == [id]",
        "1 < null",
        "null < 1",
        "blob < name",
        "blob < data",
        "data < blob",
        "blob < dyn_col",
        "dyn_col < blob",
        "day == \"0000-01-01\"",
        "day == \"2026-00-01\"",
        "day == \"2026-13-01\"",
        "day == \"2026-01-00\"",
        "day == \"2026-01x01\"",
        "day == \"2026x01-01\"",
        "day == \"2026-04-31\"",
        "day == \"2026-06-31\"",
        "day == \"2026-09-31\"",
        "day == \"2026-11-31\"",
        "h_list() + 1",
        "h_bool() + 1",
        "h_arr() + 1",
        "h_obj() + 1",
        "h_dt() - made",
        "h_dec() + cost",
        "h_date() == \"bad\"",
        "h_uuid() == \"bad\"",
        "h_bytes() + 1",
    ] {
        assert_eq!(
            s_err(bad, &cols, UseSite::ComputedColumn, &opts),
            CheckErrorKind::TypeMismatch,
            "{bad}"
        );
    }
    for ok_date in [
        "day == \"2026-04-30\"",
        "day == \"2026-06-30\"",
        "day == \"2026-09-30\"",
        "day == \"2026-11-30\"",
    ] {
        assert_eq!(
            s_ok(ok_date, &cols, UseSite::Filter, &opts),
            DtlType::Bool,
            "{ok_date}"
        );
    }
    assert_eq!(
        s_ok("dyn_col < name", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_ok("name < data", &cols, UseSite::Filter, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_ok("h_flt() + 1", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Float
    );
    assert_eq!(
        s_ok(
            "if h_bool() then 1 else 2",
            &cols,
            UseSite::ComputedColumn,
            &opts
        ),
        DtlType::Int
    );
    assert_eq!(
        s_ok("h_arr()[0]", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Any
    );
    assert_eq!(
        s_ok("h_obj().k", &cols, UseSite::ComputedColumn, &opts),
        DtlType::Any
    );
    assert_eq!(
        s_ok("h_json().x == 1", &cols, UseSite::AccessRule, &opts),
        DtlType::Bool
    );
    assert_eq!(
        s_err(
            "slugify(h_json()) == \"a\"",
            &cols,
            UseSite::AccessRule,
            &opts
        ),
        CheckErrorKind::TypeMismatch
    );
}
