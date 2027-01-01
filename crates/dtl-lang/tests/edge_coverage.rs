//! Targeted edge-case and error-path tests for `dtl-lang`.

use dtl_lang::{
    ExprKind, Hint, LambdaBody, ListItem, ParseErrorKind, ParseLimits, Pos, Stmt, TypeExpr,
    parse_expr, parse_expr_with_bools, parse_file,
};

fn expr_err(src: &str, limits: &ParseLimits) -> dtl_lang::ParseError {
    parse_expr(src, limits).expect_err(&format!("expected expr error on {src:?}"))
}

fn file_err(src: &str, limits: &ParseLimits) -> dtl_lang::ParseError {
    parse_file(src, limits).expect_err(&format!("expected file error on {src:?}"))
}

#[test]
fn upfront_lex_first_error_wins() {
    let lim = &ParseLimits::CRATE;

    let rparen = expr_err("1 + ) @", lim);
    assert_eq!(rparen.kind, ParseErrorKind::Syntax);
    assert_eq!((rparen.pos.line, rparen.pos.column), (1, 5));

    let eq = expr_err("a = 1 @", lim);
    assert_eq!(eq.kind, ParseErrorKind::Syntax);
    assert_eq!((eq.pos.line, eq.pos.column), (1, 3));

    let at = expr_err("1 + @", lim);
    assert_eq!(at.kind, ParseErrorKind::Syntax);
    assert_eq!((at.pos.line, at.pos.column), (1, 6));

    let comment = file_err("let x = 1 {- unclosed", lim);
    assert_eq!(comment.kind, ParseErrorKind::Syntax);
    assert!(comment.message.contains("expected"), "got {comment}");

    let comment_after_tok = expr_err("1 {- unclosed", lim);
    assert_eq!(comment_after_tok.kind, ParseErrorKind::Syntax);
    assert!(
        comment_after_tok.message.contains("block comment"),
        "got {comment_after_tok}"
    );
}

#[test]
fn lexer_edge_cases() {
    let lim = &ParseLimits::CRATE;

    let tab_after_block =
        parse_file("fn f() -> int:\n  {- c -}\t1", lim).expect("tab after comment");
    assert_eq!(tab_after_block.functions.len(), 1);

    let bs_eof = expr_err("\"abc\\", lim);
    assert_eq!(bs_eof.kind, ParseErrorKind::Syntax);
    assert_eq!((bs_eof.pos.line, bs_eof.pos.column), (1, 6));

    let bs_nl = expr_err("\"abc\\\ndef\"", lim);
    assert_eq!(bs_nl.kind, ParseErrorKind::Syntax);
    assert_eq!((bs_nl.pos.line, bs_nl.pos.column), (1, 6));

    for bad_exp in ["1e", "1e+", "1e-"] {
        let err = expr_err(bad_exp, lim);
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={bad_exp}");
        assert!(err.message.contains("exponent"), "got {err}");
    }

    let nl_interp = expr_err("\"{1\n}\"", lim);
    assert_eq!(nl_interp.kind, ParseErrorKind::Syntax);
    assert_eq!((nl_interp.pos.line, nl_interp.pos.column), (1, 4));
    assert!(
        nl_interp.message.contains("interpolation"),
        "got {nl_interp}"
    );

    let non_ascii = expr_err("§", lim);
    assert_eq!(non_ascii.kind, ParseErrorKind::Syntax);
    assert_eq!(
        non_ascii.pos,
        Pos {
            line: 1,
            column: 3,
            offset: 2,
        }
    );

    let non_ascii_after = expr_err("1 + §", lim);
    assert_eq!(non_ascii_after.kind, ParseErrorKind::Syntax);
    assert_eq!(
        (non_ascii_after.pos.line, non_ascii_after.pos.column),
        (1, 7)
    );

    let dollar_digit = expr_err("$1", lim);
    assert_eq!(dollar_digit.kind, ParseErrorKind::Syntax);
    assert_eq!((dollar_digit.pos.line, dollar_digit.pos.column), (1, 2));

    let dollar_space = expr_err("$ ", lim);
    assert_eq!(dollar_space.kind, ParseErrorKind::Syntax);
    assert_eq!((dollar_space.pos.line, dollar_space.pos.column), (1, 2));

    let dollar_under = parse_expr("$_a", lim).expect("$_a is a valid name");
    assert!(matches!(
        dollar_under.ast.expr(dollar_under.root).expect("root").0,
        ExprKind::Var(n) if n.path == vec!["$_a"]
    ));

    let eof_dedent = parse_file("fn f() -> int:\n  let x = 1\n  x", lim).expect("dedent at EOF");
    assert_eq!(eof_dedent.functions.len(), 1);
}

#[test]
fn leftover_diagnostics_and_condition_shapes() {
    let lim = &ParseLimits::CRATE;

    let not_in_expr = parse_expr("NOT in [1]", lim).expect("NOT is a name before in");
    assert!(matches!(
        not_in_expr.ast.expr(not_in_expr.root).expect("root").0,
        ExprKind::Compare { .. }
    ));

    let not_in_let = parse_expr("let x = NOT in [1] in x", lim).expect("NOT in closes let binding");
    assert!(matches!(
        not_in_let.ast.expr(not_in_let.root).expect("root").0,
        ExprKind::LetIn { .. }
    ));

    let eq_not_in = expr_err("a == not in", lim);
    assert_eq!(eq_not_in.kind, ParseErrorKind::Syntax);
    assert_eq!(eq_not_in.hint, Some(Hint::NoNotIn));
    assert_eq!(eq_not_in.correction, None);

    let nested_and = parse_expr_with_bools("(a == 1 and b == 2) AND (c == 3 or d == 4)", lim, &[])
        .expect_err("nested AND fails");
    assert_eq!(nested_and.correction.as_deref(), Some("and"));

    let if_non_cond = expr_err("if true then a == 1 AND b == 2", lim);
    assert_eq!(if_non_cond.correction, None);

    let trailing_not = expr_err("a NOT b", lim);
    assert_eq!(trailing_not.hint, Some(Hint::LowercaseOperators));
    assert_eq!(trailing_not.correction, None);

    let file_stmt_let = file_err("fn f(a: bool, b: bool) -> bool:\n  let x = a AND b", lim);
    assert_eq!(file_stmt_let.correction.as_deref(), Some("and"));

    let file_stmt_expr = file_err("fn f(a: bool, b: bool) -> bool:\n  a AND b", lim);
    assert_eq!(file_stmt_expr.correction.as_deref(), Some("and"));

    let file_stmt_ret = file_err("fn f(a: bool, b: bool) -> bool:\n  return a AND b", lim);
    assert_eq!(file_stmt_ret.correction.as_deref(), Some("and"));

    let file_stmt_two_ands = file_err("fn f(a: bool, b: bool) -> bool => a AND b AND true", lim);
    assert_eq!(file_stmt_two_ands.correction, None);

    let file_list_param = file_err("fn f(a: bool[], b: bool) -> bool => a AND b", lim);
    assert_eq!(file_list_param.correction, None);

    let file_use_leftover = file_err("fn f() -> int:\n  use lib AND 1\n  return 1", lim);
    assert_eq!(file_use_leftover.kind, ParseErrorKind::Syntax);
    assert_eq!(file_use_leftover.correction, None);
}

#[test]
fn valid_nested_records_lists_and_bodies() {
    let lim = &ParseLimits::CRATE;

    let rec_list = parse_file(
        "fn f(x: record { a: record { b: int }[] }) -> int => 1",
        lim,
    )
    .expect("nested record list");
    let (outer_ty, _) = rec_list
        .ast
        .ty(rec_list.functions[0].params[0].ty)
        .expect("outer");
    match outer_ty {
        TypeExpr::Record(fields) => {
            assert_eq!(fields.len(), 1);
            assert!(matches!(
                rec_list.ast.ty(fields[0].ty).expect("field ty").0,
                TypeExpr::List(_)
            ));
        }
        other @ (TypeExpr::Named(_) | TypeExpr::List(_)) => {
            panic!("expected Record, got {other:?}")
        }
    }

    let rec_sibling = parse_file(
        "fn f(x: record { a: record { b: int }, c: int }) -> int => 1",
        lim,
    )
    .expect("nested record with sibling field");
    let (sib_ty, _) = rec_sibling
        .ast
        .ty(rec_sibling.functions[0].params[0].ty)
        .expect("outer");
    match sib_ty {
        TypeExpr::Record(fields) => assert_eq!(fields.len(), 2),
        other @ (TypeExpr::Named(_) | TypeExpr::List(_)) => {
            panic!("expected Record, got {other:?}")
        }
    }

    let unit_add = parse_expr("(() + 1)", lim).expect("(() + 1)");
    assert!(matches!(
        unit_add.ast.expr(unit_add.root).expect("root").0,
        ExprKind::Binary { .. }
    ));

    let spread_nested = parse_expr("[...[1]]", lim).expect("[...[1]]");
    match spread_nested.ast.expr(spread_nested.root).expect("root").0 {
        ExprKind::List(items) => {
            assert_eq!(items.len(), 1);
            assert!(matches!(items[0], ListItem::Spread(_)));
        }
        other => panic!("expected List, got {other:?}"),
    }

    let lam_trailing = parse_expr("fn(a, b,) => a", lim).expect("fn(a, b,) => a");
    match lam_trailing.ast.expr(lam_trailing.root).expect("root").0 {
        ExprKind::Lambda { params, .. } => assert_eq!(params.len(), 2),
        other => panic!("expected Lambda, got {other:?}"),
    }

    let unindented_fn = parse_file("fn f() -> int:\n\nreturn 1", lim).expect("unindented fn body");
    match &unindented_fn.functions[0].body {
        LambdaBody::Block(stmts) => {
            assert_eq!(stmts.len(), 1);
            assert!(matches!(
                unindented_fn.ast.stmt(stmts[0]).expect("stmt").0,
                Stmt::Return { .. }
            ));
        }
        other @ LambdaBody::Expr(_) => panic!("expected Block, got {other:?}"),
    }

    let unindented_lam = parse_expr("(fn(x):\n\nx)", lim).expect("unindented lambda in parens");
    assert!(matches!(
        unindented_lam
            .ast
            .expr(unindented_lam.root)
            .expect("root")
            .0,
        ExprKind::Lambda {
            body: LambdaBody::Block(_),
            ..
        }
    ));
}

#[test]
fn file_typedef_record_and_stmt_syntax_errors() {
    let lim = &ParseLimits::CRATE;

    for src in [
        "let ",
        "fn ",
        "type 1 = int",
        "type T 1",
        "type T = 1",
        "type T = int[1",
        "type T = record 1",
        "type T = record { a int }",
        "type T = record { a: 1 }",
        "type T = record { a: int ",
        "type T = record { a: record 1 }",
        "type T = record { a: record { b: int } ",
        "type T = record { a: record { b: int }[1 }",
        "fn f(a: int = +) -> int => 1",
        "fn f() -> 1 => 1",
        "fn f() -> int 1",
        "fn f() -> int =>\n  1 +",
        "fn f() -> int:\n\nreturn +",
        "fn f() -> int:\n  let 1 = 2",
        "fn f() -> int:\n  let x 2",
        "fn f() -> int:\n  use 1",
        "fn f() -> int:\n  use a.1",
        "fn f() -> int:\n  use a-1",
    ] {
        assert_eq!(
            file_err(src, lim).kind,
            ParseErrorKind::Syntax,
            "src={src:?}"
        );
    }
}

#[test]
fn expr_grammar_and_depth_syntax_errors() {
    let lim = &ParseLimits::CRATE;

    for src in [
        "a::1",
        "team:lib::1",
        "x | a::1",
        "f(+)",
        "f(> +)",
        "((1).1)",
        "((1) + )",
        "(() + )",
        "((x) => +)",
        "((x) => x | +)",
        "x => +",
        "(x) => +",
        "[[1] + ]",
        "[[1]",
        "a?.[+]",
        "a?.[0",
        r#"{"a{b}": 1}"#,
        "{\"a\": +}",
        "{if 1}",
        "{if: +}",
        "if + then 1",
        "if t then 1 else +",
        "match +:",
        "match a 1",
        "match a: when < + => 1",
        "match a: when 1..+ => 1",
        "try +",
        "try 1 catch +",
        "let x = 1 in +",
        "for 1 in xs: 1",
        "for x, 1 in xs: 1",
        "for x xs: 1",
        "for x in +: 1",
        "for x in xs:\n  1 +",
        "for x in xs: +",
        "fn(1) => 1",
        "fn(x) => +",
    ] {
        assert_eq!(
            expr_err(src, lim).kind,
            ParseErrorKind::Syntax,
            "src={src:?}"
        );
    }

    let tight = ParseLimits {
        max_bytes: 1_024,
        max_depth: 1,
        max_text_depth: 1,
    };
    for src in ["f(1)", "(x) => 1", "let x = 1 in 2", "fn() => 1"] {
        assert_eq!(
            expr_err(src, &tight).kind,
            ParseErrorKind::TooDeep,
            "src={src:?}"
        );
    }
}
