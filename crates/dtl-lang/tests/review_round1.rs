//! Regression tests for round-1 review findings on `dtl-lang`.

use std::thread;

use dtl_lang::{ParseError, ParseErrorKind, ParseLimits, parse_expr, parse_file};

fn nested_for_blocks(depth: usize, indent_step: usize) -> String {
    let mut out = String::new();
    for level in 0..depth {
        out.push_str(&" ".repeat(level * indent_step));
        out.push_str("for x in xs:\n");
    }
    out.push_str(&" ".repeat(depth * indent_step));
    out.push('1');
    out
}

fn nested_fn_blocks(depth: usize) -> String {
    let mut out = String::new();
    for level in 0..depth {
        out.push_str(&" ".repeat(level));
        out.push_str("fn(x):\n");
    }
    out.push_str(&" ".repeat(depth));
    out.push('1');
    out
}

fn run_on_2mib_stack<F: FnOnce() + Send + 'static>(f: F) {
    thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn 2 MiB stack thread")
        .join()
        .expect("2 MiB stack thread panicked");
}

fn assert_ok_or_too_deep(src: &str, label: &str) {
    match parse_expr(src, &ParseLimits::CRATE) {
        Ok(_)
        | Err(ParseError {
            kind: ParseErrorKind::TooDeep,
            ..
        }) => {}
        Err(err) => panic!("{label}: expected Ok or TooDeep, got {err}"),
    }
}

#[test]
fn for_block_depth_limit() {
    let limits = ParseLimits {
        max_bytes: 65_536,
        max_depth: 5,
        max_text_depth: 64,
    };
    let src = nested_for_blocks(20, 2);
    let err = parse_expr(&src, &limits).expect_err("20 nested for blocks must hit TooDeep");
    assert_eq!(err.kind, ParseErrorKind::TooDeep);
}

#[test]
fn for_block_2mib_stack() {
    run_on_2mib_stack(|| {
        let ok_src = nested_for_blocks(200, 2);
        assert!(
            parse_expr(&ok_src, &ParseLimits::CRATE).is_ok(),
            "200 nested for blocks should parse"
        );
        for depth in [256, 300, 1000] {
            let src = nested_for_blocks(depth, 2);
            assert!(src.len() <= ParseLimits::CRATE.max_bytes, "depth={depth}");
            let err = parse_expr(&src, &ParseLimits::CRATE)
                .expect_err(&format!("{depth} nested for blocks must fail"));
            assert_eq!(err.kind, ParseErrorKind::TooDeep, "depth={depth}");
        }
    });
}

type DepthBuilder = (&'static str, fn(usize) -> String);

#[test]
fn all_recursive_constructs_2mib_stack() {
    run_on_2mib_stack(|| {
        let constructs: [DepthBuilder; 12] = [
            ("fn_block", nested_fn_blocks),
            ("object", |d| {
                format!("{}1{}", "{a: ".repeat(d), "}".repeat(d))
            }),
            ("match", |d| format!("{}1", "match x: when _ => ".repeat(d))),
            ("for_inline", |d| format!("{}1", "for x in xs: ".repeat(d))),
            ("fn_arrow", |d| format!("{}1", "fn(x) => ".repeat(d))),
            ("paren_lambda", |d| format!("{}1", "(x) => ".repeat(d))),
            ("if", |d| format!("{}1", "if t then ".repeat(d))),
            ("let_in", |d| format!("{}1", "let x = 1 in ".repeat(d))),
            ("query", |d| {
                format!("{}1{}", "query(".repeat(d), ")".repeat(d))
            }),
            ("try", |d| format!("{}1", "try ".repeat(d))),
            ("raise", |d| format!("{}1", "raise ".repeat(d))),
            ("call", |d| format!("{}1{}", "f(".repeat(d), ")".repeat(d))),
        ];
        for (name, build) in constructs {
            let ok_src = build(240);
            assert!(
                parse_expr(&ok_src, &ParseLimits::CRATE).is_ok(),
                "{name} at depth 240 should parse"
            );
            let deep_src = build(260);
            let err = parse_expr(&deep_src, &ParseLimits::CRATE)
                .expect_err(&format!("{name} at depth 260 must fail"));
            assert_eq!(err.kind, ParseErrorKind::TooDeep, "{name} at depth 260");
        }

        let open = r#""{"#.repeat(64);
        let close = r#"}""#.repeat(64);
        for (name, inner) in [
            (
                "interp_object",
                format!("{}1{}", "{a: ".repeat(250), "}".repeat(250)),
            ),
            ("interp_if", format!("{}1", "if t then ".repeat(250))),
            ("interp_let", format!("{}1", "let x = 1 in ".repeat(250))),
            ("interp_fn", format!("{}1", "fn(x) => ".repeat(250))),
            (
                "interp_call",
                format!("{}1{}", "f(".repeat(250), ")".repeat(250)),
            ),
            (
                "interp_match",
                format!("{}1", "match x: when _ => ".repeat(250)),
            ),
            ("interp_try", format!("{}1", "try ".repeat(250))),
            ("interp_for", format!("{}1", "for x in xs: ".repeat(250))),
        ] {
            let wrapped = format!("{open}{inner}{close}");
            assert_ok_or_too_deep(&wrapped, name);
        }
    });
}

#[test]
fn correction_safety_in_files() {
    for src in [
        "fn f(x: bool) -> bool:\n  let x = 1\n  x AND true",
        "fn f(x: bool) -> bool:\n  let x = \"guest\"\n  x OR false",
        "fn f(x: bool) -> bool:\n  let x = 1\n  return x AND true",
        "fn f(x: bool) -> bool:\n  let x = 1\n  let y = x AND true\n  return y",
        "fn f(a: bool) -> bool:\n  let a = 1\n  NOT a",
        "fn f(...flags: bool) -> bool => flags AND true",
        "fn f(a: bool = 1) -> bool => a AND true",
        "fn f(a: bool, a: int) -> bool => a AND true",
        "fn f(a: bool, b: bool) -> int:\n  a AND b\n  return 1",
        "fn f(a: bool, b: bool) -> int:\n  let unused = a AND b\n  return 1",
        "fn f(a: bool, b: bool) -> bool:\n  return true\n  a AND b",
    ] {
        let err = parse_file(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction, None, "unsafe correction on {src:?}");
    }

    for src in [
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  return used",
        "fn f(a: bool, b: bool) -> bool => a AND b",
        "fn f(a: bool, b: bool) -> bool:\n  let x = 1\n  return a AND b",
    ] {
        let err = parse_file(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction.as_deref(), Some("and"), "src={src:?}");
    }
}

#[test]
fn correction_in_non_collection_literals() {
    for src in [
        r#""a" IN "abc""#,
        "x IN null",
        "1 IN 2",
        "x IN true",
        "x IN 1.5",
        "x IN ()",
    ] {
        let err = parse_expr(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction, None, "unsafe IN correction on {src:?}");
    }

    for src in ["a IN xs", "a IN [1]", "a IN {k: 1}"] {
        let err = parse_expr(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction.as_deref(), Some("in"), "src={src:?}");
    }
}

#[test]
fn block_comment_newline_in_interpolation() {
    for src in [
        "\"{1 {- a\nb -}}\"",
        "\"{1 {- a\rb -}}\"",
        "\"{1 {- a\r\nb -}}\"",
        "\"{1 {- a\nb\nc -}}\"",
    ] {
        let err = parse_expr(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
    }

    assert!(parse_expr("\"{1 {- a -}}\"", &ParseLimits::CRATE).is_ok());
}

#[test]
fn if_and_match_do_not_swallow_following_statements() {
    for src in [
        "fn f() -> int:\n  if true then 1\n  2",
        "fn f() -> int:\n  if true then 1\n  let x = 2\n  x",
        "fn f() -> int:\n  match x: when _ => 1\n  2",
        "fn f() -> int:\n  match x:\n  2",
    ] {
        assert!(
            parse_file(src, &ParseLimits::CRATE).is_ok(),
            "expected Ok for file {src:?}"
        );
    }

    for src in [
        "for x in xs:\n  if t then x\n  x",
        "for x in xs:\n  match x: when _ => 1\n  x",
        "for x in xs:\n  match x:\n  x",
        "if t then a\n+ b",
        "match a:\n  when _ => 1\n+ 2",
    ] {
        assert!(
            parse_expr(src, &ParseLimits::CRATE).is_ok(),
            "expected Ok for expr {src:?}"
        );
    }

    let err = parse_expr("try if t then 1\ncatch 2", &ParseLimits::CRATE)
        .expect_err("try if without else followed by newline catch must fail");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert_eq!((err.pos.line, err.pos.column), (2, 1));
}

#[test]
fn forbid_in_fn_lambda_in_let() {
    for src in [
        "let f = fn(x) => x in f",
        "let f = fn(x) => x in [1,2]",
        "let f = fn(x) => (x in xs) in f",
    ] {
        assert!(
            parse_expr(src, &ParseLimits::CRATE).is_ok(),
            "expected Ok for {src:?}"
        );
    }
}
