//! Targeted assertions killing surviving mutation-testing mutants in `dtl-lang`.

use dtl_lang::{
    ExprKind, LambdaBody, ParseErrorKind, ParseLimits, Pos, Stmt, parse_expr, parse_file,
};

fn tight_limits() -> ParseLimits {
    ParseLimits {
        max_bytes: 65_536,
        max_depth: 5,
        max_text_depth: 64,
    }
}

#[test]
fn parse_error_display_and_debug_include_details() {
    let err = parse_expr("1 @", &ParseLimits::CRATE).expect_err("illegal char");
    let rendered = err.to_string();
    assert_ne!(rendered, "");
    assert!(rendered.contains("syntax"), "got {rendered:?}");
    assert!(rendered.contains("line 1"), "got {rendered:?}");
    assert!(rendered.contains("column 4"), "got {rendered:?}");
    assert!(rendered.contains(&err.message), "got {rendered:?}");
    assert_eq!(format!("{err:?}"), rendered);
}

#[test]
fn lexer_nested_comments_indentation_and_dedents() {
    let nested_ok = parse_expr("1 {- {- -} -}", &ParseLimits::CRATE).expect("nested block comment");
    assert_eq!(
        nested_ok.ast.expr(nested_ok.root).expect("root").0,
        &ExprKind::Int(1)
    );

    let nested_err =
        parse_expr("1 {- {- -} -} @", &ParseLimits::CRATE).expect_err("illegal char after comment");
    assert_eq!(nested_err.kind, ParseErrorKind::Syntax);
    assert_eq!(
        nested_err.pos,
        Pos {
            line: 1,
            column: 16,
            offset: 15,
        }
    );

    let deep_nested = parse_expr("1 {- {- {- -} -} -} 42", &ParseLimits::CRATE)
        .expect_err("leftover after comment");
    assert_eq!(deep_nested.kind, ParseErrorKind::Syntax);
    assert_eq!((deep_nested.pos.line, deep_nested.pos.column), (1, 21));

    let unclosed =
        parse_expr("1 {- {- -} 42", &ParseLimits::CRATE).expect_err("unclosed nested comment");
    assert_eq!(unclosed.kind, ParseErrorKind::Syntax);

    let trailing_ws_eof = parse_file(
        "fn f() -> int:\n  let x = 1\n  x\n    ",
        &ParseLimits::CRATE,
    )
    .expect("indented trailing blank line at EOF");
    assert_eq!(trailing_ws_eof.functions.len(), 1);

    let deep_line_comment = parse_file(
        "fn f() -> int:\n  let x = 1\n     -- deeper comment\n  x",
        &ParseLimits::CRATE,
    )
    .expect("deep line comment ignored");
    assert_eq!(deep_line_comment.functions.len(), 1);

    let deep_block_comment = parse_file(
        "fn f() -> int:\n  let x = 1\n     {- deeper block comment -}\n  x",
        &ParseLimits::CRATE,
    )
    .expect("deep block comment ignored");
    assert_eq!(deep_block_comment.functions.len(), 1);

    let first_line_indent =
        parse_expr("  1", &ParseLimits::CRATE).expect_err("indented first line");
    assert_eq!(first_line_indent.kind, ParseErrorKind::Syntax);
    assert_eq!(
        (first_line_indent.pos.line, first_line_indent.pos.column),
        (1, 3)
    );
    assert!(
        first_line_indent.message.contains("indentation"),
        "got {:?}",
        first_line_indent.message
    );

    let multi_dedent = parse_file(
        "fn f() -> int:\n  for y in ys:\n    for x in xs:\n      x\n  1",
        &ParseLimits::CRATE,
    )
    .expect("two-level dedent");
    match &multi_dedent.functions[0].body {
        LambdaBody::Block(stmts) => assert_eq!(stmts.len(), 2),
        other @ LambdaBody::Expr(_) => panic!("expected Block, got {other:?}"),
    }
}

#[test]
fn sequential_constructs_release_depth_and_text_depth() {
    let lim = &tight_limits();

    assert!(
        parse_file(
            "type R = record { a: int, b: int, c: int, d: int, e: int, f: int }\nfn g() -> int => 1",
            lim,
        )
        .is_ok()
    );
    assert!(
        parse_file(
            "type R = record { a: record { x: int }, b: record { y: int }, c: record { z: int }, d: record { w: int } }\nfn g() -> int => 1",
            lim,
        )
        .is_ok()
    );
    assert!(
        parse_file(
            "fn f() -> int:\n  fn(x):\n    1\n  fn(x):\n    2\n  fn(x):\n    3\n  fn(x):\n    4\n  fn(x):\n    5",
            lim,
        )
        .is_ok()
    );

    let text_lim = ParseLimits {
        max_bytes: 65_536,
        max_depth: 5,
        max_text_depth: 2,
    };
    assert!(parse_expr(r#""{a}{b}{c}{d}{e}""#, &text_lim).is_ok());

    for src in [
        "- -1 + - -1 + - -1",
        "a == ! !b and c == ! !d and e == ! !f",
        "((1)) + ((2)) + ((3))",
        "a[b[0]] + a[b[0]] + a[b[0]]",
        "{a: {x: 1}} + {a: {x: 1}} + {a: {x: 1}}",
        "f(g(1), g(2), g(3), g(4))",
    ] {
        assert!(parse_expr(src, lim).is_ok(), "depth leaked on {src:?}");
    }

    for src in [
        "fn f() -> int:\n  if t then if t then 1\n  if t then if t then 2\n  if t then if t then 3",
        "fn f() -> int:\n  match x: when 1 => match y: when _ => 2\n  match x: when 1 => match y: when _ => 3\n  match x: when 1 => match y: when _ => 4",
    ] {
        assert!(parse_file(src, lim).is_ok(), "depth leaked on file {src:?}");
    }
}

#[test]
fn body_newline_forbid_in_and_match_boundaries() {
    let lim = &ParseLimits::CRATE;

    let fn_nl_expr = parse_file("fn f() -> int =>\n1", lim).expect("fn arrow newline expr");
    assert!(matches!(fn_nl_expr.functions[0].body, LambdaBody::Expr(_)));

    let paren_lam_let =
        parse_expr("let f = ((x) => x in xs) in f", lim).expect("paren lambda keeps in inside");
    assert!(matches!(
        paren_lam_let.ast.expr(paren_lam_let.root).expect("root").0,
        ExprKind::LetIn { .. }
    ));

    let lam_arrow_nl = parse_expr("fn(x) =>\n1", lim).expect("fn lambda arrow newline expr");
    assert!(matches!(
        lam_arrow_nl.ast.expr(lam_arrow_nl.root).expect("root").0,
        ExprKind::Lambda {
            body: LambdaBody::Expr(_),
            ..
        }
    ));

    let lam_colon_nl = parse_expr("(fn(x):\n1)", lim).expect("fn lambda colon newline unindented");
    match lam_colon_nl.ast.expr(lam_colon_nl.root).expect("root").0 {
        ExprKind::Lambda {
            body: LambdaBody::Block(stmts),
            ..
        } => {
            assert_eq!(stmts.len(), 1);
            assert!(matches!(
                lam_colon_nl.ast.stmt(stmts[0]).expect("stmt").0,
                Stmt::Expr(_)
            ));
        }
        other => panic!("expected Lambda block, got {other:?}"),
    }

    let if_nl_in = parse_expr("if t then 1\nin [1, 2]", lim).expect("if then newline in");
    assert!(matches!(
        if_nl_in.ast.expr(if_nl_in.root).expect("root").0,
        ExprKind::Compare { .. }
    ));

    let let_if_nl_eq =
        parse_expr("let x = if t then 1\n== 2 in x", lim).expect("let if newline eq before in");
    assert!(matches!(
        let_if_nl_eq.ast.expr(let_if_nl_eq.root).expect("root").0,
        ExprKind::LetIn { .. }
    ));

    let match_unindented_arm =
        parse_expr("match x:\nwhen 1 => 2", lim).expect("unindented when arm");
    match match_unindented_arm
        .ast
        .expr(match_unindented_arm.root)
        .expect("root")
        .0
    {
        ExprKind::Match { arms, .. } => assert_eq!(arms.len(), 1),
        other => panic!("expected Match, got {other:?}"),
    }

    let for_nl_expr = parse_expr("for x in xs:\n1", lim).expect("unindented for body expr");
    assert!(matches!(
        for_nl_expr.ast.expr(for_nl_expr.root).expect("root").0,
        ExprKind::For {
            body: LambdaBody::Expr(_),
            ..
        }
    ));

    let match_before_dedent = parse_file(
        "fn f() -> int:\n  for y in ys:\n    match x: when 1 => 2\n  3",
        lim,
    )
    .expect("inline match must not consume enclosing dedent");
    match &match_before_dedent.functions[0].body {
        LambdaBody::Block(stmts) => {
            assert_eq!(stmts.len(), 2);
            match match_before_dedent.ast.stmt(stmts[0]).expect("stmt0").0 {
                Stmt::Expr(e) => match match_before_dedent.ast.expr(*e).expect("for").0 {
                    ExprKind::For {
                        body: LambdaBody::Block(inner),
                        ..
                    } => assert_eq!(inner.len(), 1),
                    other => panic!("expected For block, got {other:?}"),
                },
                other => panic!("expected Expr stmt, got {other:?}"),
            }
        }
        other @ LambdaBody::Expr(_) => panic!("expected Block, got {other:?}"),
    }
}
