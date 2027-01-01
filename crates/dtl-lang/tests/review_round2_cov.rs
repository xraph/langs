//! Frame-machine and correction-safety coverage tests for `dtl-lang`.

use dtl_lang::{ParseErrorKind, ParseLimits, parse_expr, parse_file};

fn expr_err(src: &str, limits: &ParseLimits) -> dtl_lang::ParseError {
    parse_expr(src, limits).expect_err(&format!("expected expr error on {src:?}"))
}

fn file_err(src: &str, limits: &ParseLimits) -> dtl_lang::ParseError {
    parse_file(src, limits).expect_err(&format!("expected file error on {src:?}"))
}

#[test]
fn stmt_let_used_across_all_expr_shapes() {
    let lim = &ParseLimits::CRATE;

    for src in [
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return \"{used}\"",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return \"plain {used}\"",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return g(used, > 1)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return g(1, > used)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return 1 | (used)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return 1 | g(used)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return 1 | g(> used)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return 1 + used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return used == 1",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return xs[used]",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return let z = 1 in used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return !used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return used.x",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return raise used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return query(used)",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return [1, used]",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return [...used]",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return {k: used}",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return {...used}",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return {other, used}",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return x => used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return for x in used: 1",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return for x in xs: used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return if true then 1 else used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return if true then used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return match 1: when _ => used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return try 1 catch used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return try used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  1\n  return used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let y = used\n  return y",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let other = 1\n  return used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  use lib\n  return used",
    ] {
        let err = file_err(src, lim);
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction.as_deref(), Some("and"), "src={src:?}");
    }

    for src in [
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  used\n  return 1",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let used = true\n  return used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return true",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return {other}",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return \"plain\"",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return 1",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return for x in xs:\n    1",
    ] {
        let err = file_err(src, lim);
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction, None, "src={src:?}");
    }

    let after_use_and_expr = file_err(
        "fn f(a: bool, b: bool) -> bool:\n  use lib\n  1\n  return a AND b",
        lim,
    );
    assert_eq!(after_use_and_expr.kind, ParseErrorKind::Syntax);
    assert_eq!(after_use_and_expr.correction.as_deref(), Some("and"));
}

#[test]
fn frame_machine_newline_cmp_and_error_paths() {
    let lim = &ParseLimits::CRATE;

    let if_cmp = parse_expr("if t then 1\n== 2", lim).expect("if then cmp on next line");
    assert_ne!(if_cmp.ast.exprs(), []);

    let let_if_in = parse_expr("let x = if t then 1\nin 2", lim).expect("let if closed by in");
    assert_ne!(let_if_in.ast.exprs(), []);

    let inline_lam = parse_expr("(fn(x): 1)", lim).expect("inline block lambda in parens");
    assert_ne!(inline_lam.ast.exprs(), []);

    assert_eq!(expr_err("fn() 1", lim).kind, ParseErrorKind::Syntax);
    assert_eq!(expr_err("{a: 1", lim).kind, ParseErrorKind::Syntax);
    assert_eq!(
        expr_err("match a: when _ => 1 when 1..+ => 2", lim).kind,
        ParseErrorKind::Syntax
    );
    assert_eq!(
        expr_err("match x: when a::1 => 1", lim).kind,
        ParseErrorKind::Syntax
    );

    let tight = ParseLimits {
        max_bytes: 1_024,
        max_depth: 1,
        max_text_depth: 1,
    };
    for src in [
        "fn() =>\n  1",
        "1 | f(2)",
        "a?.[0]",
        "a[0]",
        "match x: when f(1) => 1",
    ] {
        assert_eq!(
            expr_err(src, &tight).kind,
            ParseErrorKind::TooDeep,
            "src={src:?}"
        );
    }
}
