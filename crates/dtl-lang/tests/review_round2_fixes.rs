//! Regression tests for round-2 review findings on `dtl-lang`.

use std::thread;

use dtl_lang::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, LambdaBody, ObjectEntry, ParseError,
    ParseErrorKind, ParseLimits, PipeStage, Stmt, UnaryOp, parse_expr, parse_file,
};

fn must_expr(src: &str) -> (Ast, ExprId) {
    let parsed =
        parse_expr(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("failed on {src:?}: {e}"));
    (parsed.ast, parsed.root)
}

fn node(ast: &Ast, id: ExprId) -> &ExprKind {
    ast.expr(id).expect("valid expr id").0
}

fn run_on_2mib_stack<F: FnOnce() + Send + 'static>(f: F) {
    thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn 2 MiB stack thread")
        .join()
        .expect("2 MiB stack thread panicked");
}

fn pat_bare(depth: usize) -> String {
    let mut s = "1".to_owned();
    for _ in 0..depth {
        s = format!("match x: when {s} => 1");
    }
    s
}

fn pat_paren(depth: usize) -> String {
    let mut s = "1".to_owned();
    for _ in 0..depth {
        s = format!("match x: when ({s}) => 1");
    }
    s
}

fn mixed11_inline(depth: usize) -> String {
    let mut prefix = String::new();
    let mut suffix = String::new();
    for i in 0..depth {
        match i % 11 {
            0 => {
                prefix.push('(');
                suffix.insert(0, ')');
            }
            1 => {
                prefix.push('[');
                suffix.insert(0, ']');
            }
            2 => {
                prefix.push_str("{a: ");
                suffix.insert(0, '}');
            }
            3 => {
                prefix.push_str("f(");
                suffix.insert(0, ')');
            }
            4 => {
                prefix.push_str("query(");
                suffix.insert(0, ')');
            }
            5 => prefix.push_str("if t then "),
            6 => prefix.push_str("try "),
            7 => prefix.push_str("raise "),
            8 => prefix.push_str("let x = 1 in "),
            9 => prefix.push_str("match x: when _ => "),
            _ => prefix.push_str("for x in xs: "),
        }
    }
    format!("{prefix}1{suffix}")
}

fn assert_add_one_lambda(ast: &Ast, id: ExprId, label: &str) {
    match node(ast, id) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            rhs,
        } => {
            assert_eq!(node(ast, *lhs), &ExprKind::Int(1), "{label}: lhs");
            assert!(
                matches!(node(ast, *rhs), ExprKind::Lambda { .. }),
                "{label}: rhs was {:?}",
                node(ast, *rhs)
            );
        }
        other => panic!("{label}: expected Add(1, Lambda), got {other:?}"),
    }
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
fn enter_paren_preserves_enclosing_ctx() {
    let (ast, root) = must_expr("false and () => false");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => {
            assert_eq!(node(&ast, *lhs), &ExprKind::Bool(false));
            assert!(matches!(node(&ast, *rhs), ExprKind::Lambda { .. }));
        }
        other => panic!("false and () => false: got {other:?}"),
    }

    let (ast, root) = must_expr("false and (x) => false");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => {
            assert_eq!(node(&ast, *lhs), &ExprKind::Bool(false));
            assert!(matches!(node(&ast, *rhs), ExprKind::Lambda { .. }));
        }
        other => panic!("false and (x) => false: got {other:?}"),
    }

    let (ast, root) = must_expr("not (x) => false");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } => assert!(matches!(node(&ast, *expr), ExprKind::Lambda { .. })),
        other => panic!("not (x) => false: got {other:?}"),
    }

    let (ast, root) = must_expr("-(x) => 1");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => assert!(matches!(node(&ast, *expr), ExprKind::Lambda { .. })),
        other => panic!("-(x) => 1: got {other:?}"),
    }

    let (ast, root) = must_expr("a == () => 1");
    match node(&ast, root) {
        ExprKind::Compare {
            op: CmpOp::Eq,
            lhs,
            rhs,
        } => {
            assert!(matches!(node(&ast, *lhs), ExprKind::Var(n) if n.path == vec!["a"]));
            assert!(matches!(node(&ast, *rhs), ExprKind::Lambda { .. }));
        }
        other => panic!("a == () => 1: got {other:?}"),
    }

    check_enter_paren_binary_and_containers();
}

fn check_enter_paren_binary_and_containers() {
    for (src, want_op) in [
        ("a ?? (x) => x", BinOp::Coalesce),
        ("a * (x) => x", BinOp::Mul),
    ] {
        let (ast, root) = must_expr(src);
        match node(&ast, root) {
            ExprKind::Binary { op, lhs, rhs } => {
                assert_eq!(*op, want_op, "{src}");
                assert!(matches!(node(&ast, *lhs), ExprKind::Var(n) if n.path == vec!["a"]));
                assert!(matches!(node(&ast, *rhs), ExprKind::Lambda { .. }));
            }
            other => panic!("{src}: got {other:?}"),
        }
    }

    let (ast, root) = must_expr("1 + 2 + (x) => x");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            rhs,
        } => {
            assert!(matches!(
                node(&ast, *lhs),
                ExprKind::Binary { op: BinOp::Add, .. }
            ));
            assert!(matches!(node(&ast, *rhs), ExprKind::Lambda { .. }));
        }
        other => panic!("1 + 2 + (x) => x: got {other:?}"),
    }

    let (ast, root) = must_expr("1 + (x) => x | f");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            rhs,
        } => {
            assert_eq!(node(&ast, *lhs), &ExprKind::Int(1));
            match node(&ast, *rhs) {
                ExprKind::Lambda {
                    body: LambdaBody::Expr(body),
                    ..
                } => assert!(matches!(
                    node(&ast, *body),
                    ExprKind::Pipe {
                        stage: PipeStage::Call { func, .. },
                        ..
                    } if func.path == vec!["f"]
                )),
                other => panic!("1 + (x) => x | f rhs: got {other:?}"),
            }
        }
        other => panic!("1 + (x) => x | f: got {other:?}"),
    }

    check_enter_paren_containers();
}

fn check_enter_paren_containers() {
    let (ast, root) = must_expr("[1 + (x) => x, 2]");
    match node(&ast, root) {
        ExprKind::List(items) => {
            assert_eq!(items.len(), 2);
            match items[0] {
                dtl_lang::ListItem::Expr(e) => assert_add_one_lambda(&ast, e, "list[0]"),
                dtl_lang::ListItem::Spread(_) => panic!("expected Expr item"),
            }
        }
        other => panic!("[1 + (x) => x, 2]: got {other:?}"),
    }

    let (ast, root) = must_expr("let g = [1 + (x) => x, 2] in g");
    match node(&ast, root) {
        ExprKind::LetIn { value, .. } => match node(&ast, *value) {
            ExprKind::List(items) => match items[0] {
                dtl_lang::ListItem::Expr(e) => assert_add_one_lambda(&ast, e, "let list[0]"),
                dtl_lang::ListItem::Spread(_) => panic!("expected Expr item"),
            },
            other => panic!("let g list value: got {other:?}"),
        },
        other => panic!("let g = [...]: got {other:?}"),
    }

    let (ast, root) = must_expr("if t then 1 + (x) => x else 2");
    match node(&ast, root) {
        ExprKind::If { then_branch, .. } => {
            assert_add_one_lambda(&ast, *then_branch, "if then");
        }
        other => panic!("if then: got {other:?}"),
    }

    let (ast, root) = must_expr("for x in xs:\n  1 + (y) => y\n  2");
    match node(&ast, root) {
        ExprKind::For {
            body: LambdaBody::Block(stmts),
            ..
        } => {
            assert_eq!(stmts.len(), 2);
            match ast.stmt(stmts[0]).expect("stmt0").0 {
                Stmt::Expr(e) => assert_add_one_lambda(&ast, *e, "for stmt0"),
                other => panic!("for stmt0: got {other:?}"),
            }
        }
        other => panic!("for block: got {other:?}"),
    }

    let (ast, root) = must_expr("{a: 1 + (x) => x}");
    match node(&ast, root) {
        ExprKind::Object(entries) => match &entries[0] {
            ObjectEntry::KeyValue { value, .. } => {
                assert_add_one_lambda(&ast, *value, "object entry");
            }
            other => panic!("object entry: got {other:?}"),
        },
        other => panic!("object: got {other:?}"),
    }

    let (ast, root) = must_expr("f(a, 1 + (x) => x, b)");
    match node(&ast, root) {
        ExprKind::Call { args, .. } => {
            assert_eq!(args.len(), 3);
            match &args[1] {
                CallArg::Expr(e) => assert_add_one_lambda(&ast, *e, "call arg 1"),
                other @ CallArg::Implicit { .. } => panic!("call arg 1: got {other:?}"),
            }
        }
        other => panic!("call: got {other:?}"),
    }

    let tight = ParseLimits {
        max_bytes: 65_536,
        max_depth: 5,
        max_text_depth: 64,
    };
    let five_nots = "[not (x) => x, not (x) => x, not (x) => x, not (x) => x, not (x) => x]";
    assert!(
        parse_expr(five_nots, &tight).is_ok(),
        "depth must not leak across list items"
    );
}

#[test]
fn match_pattern_operands_2mib_stack() {
    run_on_2mib_stack(|| {
        for depth in [120, 150, 240] {
            let src = pat_bare(depth);
            assert!(
                parse_expr(&src, &ParseLimits::CRATE).is_ok(),
                "pat_bare at depth {depth} should parse"
            );
        }
        let deep_bare = pat_bare(260);
        let err_bare = parse_expr(&deep_bare, &ParseLimits::CRATE)
            .expect_err("pat_bare at depth 260 must fail");
        assert_eq!(err_bare.kind, ParseErrorKind::TooDeep, "pat_bare@260");

        let ok_paren = pat_paren(120);
        assert!(
            parse_expr(&ok_paren, &ParseLimits::CRATE).is_ok(),
            "pat_paren at 120 (depth 240) should parse"
        );
        for depth in [150, 240, 260] {
            let src = pat_paren(depth);
            let err = parse_expr(&src, &ParseLimits::CRATE)
                .expect_err(&format!("pat_paren at {depth} must fail"));
            assert_eq!(err.kind, ParseErrorKind::TooDeep, "pat_paren@{depth}");
        }

        let open = r#""{"#.repeat(64);
        let close = r#"}""#.repeat(64);
        let wrapped = format!("{open}{}{close}", mixed11_inline(240));
        assert_ok_or_too_deep(&wrapped, "text64_mixed11_240");
    });
}

#[test]
fn stmt_let_liveness_and_inner_shadowing() {
    let lim = &ParseLimits::CRATE;

    for src in [
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = used\n  return 1",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = used\n  let y = 1\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = (let used = 1 in used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = (used => used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = ((used) => used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = (fn(used) => used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = (for used in xs: used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = (for item, used in xs: used)\n  return y",
        "fn f(a: bool, b: bool) -> int:\n  let used = a AND b\n  let y = {used}\n  return 1",
    ] {
        let err = parse_file(src, lim).expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction, None, "unsafe correction on {src:?}");
    }

    for src in [
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  used",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let y = (let used = used in 1)\n  return y",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let y = (for x in used: 1)\n  return y",
        "fn f(a: bool, b: bool) -> bool:\n  let used = a AND b\n  let y = used\n  y",
    ] {
        let err = parse_file(src, lim).expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction.as_deref(), Some("and"), "src={src:?}");
    }
}

#[test]
fn correction_in_rhs_allowlist() {
    let lim = &ParseLimits::CRATE;

    for src in [
        "a IN 1 + 2",
        r#"a IN "a" ++ "b""#,
        "a IN -1",
        "a IN (1 + 2)",
        "a IN true && false",
        r#"a IN "a" + "b""#,
        "a IN (if t then 1 else 2)",
    ] {
        let err = parse_expr(src, lim).expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction, None, "unsafe IN correction on {src:?}");
    }

    for src in [
        "a IN xs",
        "a IN [1]",
        "a IN {k: 1}",
        "a IN user.roles",
        r#"a IN m["keys"]"#,
        "a IN keys(obj)",
        "a IN (a | keys)",
    ] {
        let err = parse_expr(src, lim).expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src:?}");
        assert_eq!(err.correction.as_deref(), Some("in"), "src={src:?}");
    }
}
