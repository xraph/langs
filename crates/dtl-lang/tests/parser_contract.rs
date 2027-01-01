//! Public API, grammar, depth, performance, and span contract tests for `dtl-lang`.

use std::error::Error;
use std::time::{Duration, Instant};

use dtl_lang::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, FuncName, Hint, ImplicitOp, LambdaBody, ListItem,
    ObjectEntry, ParseErrorKind, ParseLimits, Pattern, PipeStage, Pos, Stmt, StmtId, TextPart,
    TypeExpr, TypeId, UnaryOp, parse_expr, parse_expr_with_bools, parse_file,
};

fn must_expr(src: &str) -> (Ast, ExprId) {
    let parsed =
        parse_expr(src, &ParseLimits::CRATE).unwrap_or_else(|e| panic!("failed on {src:?}: {e}"));
    (parsed.ast, parsed.root)
}

fn parse_err(src: &str) -> dtl_lang::ParseError {
    parse_expr(src, &ParseLimits::CRATE).expect_err(&format!("expected parse error on {src:?}"))
}

fn file_err(src: &str) -> dtl_lang::ParseError {
    parse_file(src, &ParseLimits::CRATE)
        .expect_err(&format!("expected file parse error on {src:?}"))
}

fn node(ast: &Ast, id: ExprId) -> &ExprKind {
    ast.expr(id).expect("valid expr id").0
}

fn var_name(ast: &Ast, id: ExprId) -> &FuncName {
    match node(ast, id) {
        ExprKind::Var(name) => name,
        other => panic!("expected Var, got {other:?}"),
    }
}

fn literal_text(parts: &[TextPart]) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            TextPart::Literal(s) => out.push_str(s),
            TextPart::Expr(id) => panic!("expected literal text only, found Expr({id:?})"),
        }
    }
    out
}

#[test]
fn limits_error_traits_and_ast_lookups() {
    assert_eq!(
        ParseLimits::CRATE,
        ParseLimits {
            max_bytes: 1_048_576,
            max_depth: 256,
            max_text_depth: 64,
        }
    );
    assert_eq!(
        ParseLimits::LOTAKI,
        ParseLimits {
            max_bytes: 65_536,
            max_depth: 256,
            max_text_depth: 64,
        }
    );
    assert_eq!(ParseErrorKind::Syntax.name(), "syntax");
    assert_eq!(ParseErrorKind::TooDeep.name(), "too_deep");
    assert_eq!(ParseErrorKind::SourceTooLong.name(), "source_too_long");

    let err = parse_err("1 @");
    assert_eq!(format!("{err:?}"), format!("{err}"));
    let as_err: &dyn Error = &err;
    assert!(as_err.source().is_none());
    assert_eq!(err, err.clone());

    let parsed = parse_file(
        "type Id = int\nfn f(x: Id) -> Id:\n  let y = x\n  return y",
        &ParseLimits::CRATE,
    )
    .expect("valid file");
    assert_ne!(parsed.ast.exprs(), []);
    assert_ne!(parsed.ast.stmts(), []);
    assert_ne!(parsed.ast.types(), []);
    assert!(parsed.ast.expr(ExprId(0)).is_some());
    assert!(parsed.ast.stmt(StmtId(0)).is_some());
    assert!(parsed.ast.ty(TypeId(0)).is_some());
    assert!(parsed.ast.expr(ExprId(u32::MAX)).is_none());
    assert!(parsed.ast.stmt(StmtId(u32::MAX)).is_none());
    assert!(parsed.ast.ty(TypeId(u32::MAX)).is_none());
}

#[test]
fn source_too_long_boundaries() {
    let origin = Pos {
        line: 1,
        column: 1,
        offset: 0,
    };

    let lotaki_ok = format!("1{}", " ".repeat(65_535));
    assert_eq!(lotaki_ok.len(), 65_536);
    assert!(parse_expr(&lotaki_ok, &ParseLimits::LOTAKI).is_ok());

    let lotaki_over = format!("1{}", " ".repeat(65_536));
    assert_eq!(lotaki_over.len(), 65_537);
    let err = parse_expr(&lotaki_over, &ParseLimits::LOTAKI).expect_err("over LOTAKI");
    assert_eq!(err.kind, ParseErrorKind::SourceTooLong);
    assert_eq!(err.pos, origin);

    let err_bools =
        parse_expr_with_bools(&lotaki_over, &ParseLimits::LOTAKI, &["a"]).expect_err("over LOTAKI");
    assert_eq!(err_bools.kind, ParseErrorKind::SourceTooLong);
    assert_eq!(err_bools.pos, origin);

    let crate_ok = format!("1{}", " ".repeat(1_048_575));
    assert_eq!(crate_ok.len(), 1_048_576);
    assert!(parse_expr(&crate_ok, &ParseLimits::CRATE).is_ok());

    let crate_over = format!("1{}", " ".repeat(1_048_576));
    assert_eq!(crate_over.len(), 1_048_577);
    let err = parse_expr(&crate_over, &ParseLimits::CRATE).expect_err("over CRATE");
    assert_eq!(err.kind, ParseErrorKind::SourceTooLong);
    assert_eq!(err.pos, origin);

    let file_prefix = "fn f() -> int => 1";
    let file_ok = format!("{file_prefix}{}", " ".repeat(65_536 - file_prefix.len()));
    assert_eq!(file_ok.len(), 65_536);
    assert!(parse_file(&file_ok, &ParseLimits::LOTAKI).is_ok());

    let file_over = format!("{file_prefix}{}", " ".repeat(65_537 - file_prefix.len()));
    assert_eq!(file_over.len(), 65_537);
    let err = parse_file(&file_over, &ParseLimits::LOTAKI).expect_err("file over LOTAKI");
    assert_eq!(err.kind, ParseErrorKind::SourceTooLong);
    assert_eq!(err.pos, origin);
}

#[test]
fn linear_time_leftover_and_stack_safety() {
    let budget_58k = Duration::from_millis(500);
    let budget_256k = Duration::from_secs(1);

    let and_58k = format!("{}1 AND true", "1 + ".repeat(14_500));
    assert!(and_58k.len() >= 58_000);
    let t0 = Instant::now();
    let err = parse_expr_with_bools(&and_58k, &ParseLimits::CRATE, &["a"])
        .expect_err("58 KB AND must fail");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert!(
        t0.elapsed() < budget_58k,
        "58 KB AND took {:?}",
        t0.elapsed()
    );

    let leftover_58k = format!("{}1 leftover", "1 + ".repeat(14_500));
    assert!(leftover_58k.len() >= 58_000);
    let t1 = Instant::now();
    let err = parse_expr(&leftover_58k, &ParseLimits::CRATE).expect_err("58 KB leftover must fail");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert!(
        t1.elapsed() < budget_58k,
        "58 KB leftover took {:?}",
        t1.elapsed()
    );

    let and_256k = format!("{}1 AND true", "1 + ".repeat(64_000));
    assert!(and_256k.len() >= 256_000);
    let t2 = Instant::now();
    let err = parse_expr(&and_256k, &ParseLimits::CRATE).expect_err("256 KB AND must fail");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert!(
        t2.elapsed() < budget_256k,
        "256 KB AND took {:?}",
        t2.elapsed()
    );

    let leftover_256k = format!("{}1 leftover", "1 + ".repeat(64_000));
    assert!(leftover_256k.len() >= 256_000);
    let t3 = Instant::now();
    let err =
        parse_expr(&leftover_256k, &ParseLimits::CRATE).expect_err("256 KB leftover must fail");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert!(
        t3.elapsed() < budget_256k,
        "256 KB leftover took {:?}",
        t3.elapsed()
    );

    let plus_chain = format!("1{}", "+1".repeat(128_000));
    assert!(plus_chain.len() >= 256_000);
    let parsed_plus = parse_expr(&plus_chain, &ParseLimits::CRATE).expect("256 KB + chain");
    drop(parsed_plus);

    let or_chain = format!("false{}", " or false".repeat(28_500));
    assert!(or_chain.len() >= 256_000);
    let parsed_or = parse_expr(&or_chain, &ParseLimits::CRATE).expect("256 KB or chain");
    drop(parsed_or);
}

#[test]
fn precedence_unary_if_and_binary_levels() {
    let (ast, root) = must_expr("!a == b");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } => {
            assert!(matches!(
                node(&ast, *expr),
                ExprKind::Compare { op: CmpOp::Eq, .. }
            ));
        }
        other => panic!("expected Unary(Not, Compare), got {other:?}"),
    }

    let (ast, root) = must_expr("a == !b");
    match node(&ast, root) {
        ExprKind::Compare {
            op: CmpOp::Eq, rhs, ..
        } => {
            assert!(matches!(
                node(&ast, *rhs),
                ExprKind::Unary {
                    op: UnaryOp::Bang,
                    ..
                }
            ));
        }
        other => panic!("expected Compare(_, Bang), got {other:?}"),
    }

    let (ast, root) = must_expr("-xs[1]");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => assert!(matches!(node(&ast, *expr), ExprKind::Index { .. })),
        other => panic!("expected Neg(Index), got {other:?}"),
    }

    let (ast, root) = must_expr("- - a");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => assert!(matches!(
            node(&ast, *expr),
            ExprKind::Unary {
                op: UnaryOp::Neg,
                ..
            }
        )),
        other => panic!("expected Neg(Neg), got {other:?}"),
    }

    let (ast, root) = must_expr("not not a");
    match node(&ast, root) {
        ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } => assert!(matches!(
            node(&ast, *expr),
            ExprKind::Unary {
                op: UnaryOp::Not,
                ..
            }
        )),
        other => panic!("expected Not(Not), got {other:?}"),
    }

    let (ast, root) = must_expr("1 + if t then 1 else 2 + 5");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            rhs,
            ..
        } => match node(&ast, *rhs) {
            ExprKind::If {
                else_branch: Some(e),
                ..
            } => assert!(matches!(
                node(&ast, *e),
                ExprKind::Binary { op: BinOp::Add, .. }
            )),
            other => panic!("expected If with else Add, got {other:?}"),
        },
        other => panic!("expected Add(_, If), got {other:?}"),
    }

    let (ast, root) = must_expr("if t then 1 else 2 | f");
    match node(&ast, root) {
        ExprKind::If {
            else_branch: Some(e),
            ..
        } => assert!(matches!(node(&ast, *e), ExprKind::Pipe { .. })),
        other => panic!("expected If with piped else, got {other:?}"),
    }
}

#[test]
fn precedence_associativity_postfix_calls_and_pipes() {
    let (ast, root) = must_expr("a ?? b ?? c");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Coalesce,
            lhs,
            ..
        } => assert!(matches!(
            node(&ast, *lhs),
            ExprKind::Binary {
                op: BinOp::Coalesce,
                ..
            }
        )),
        other => panic!("expected left-assoc Coalesce, got {other:?}"),
    }

    let (ast, root) = must_expr("a || b && c");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Or, rhs, ..
        } => assert!(matches!(
            node(&ast, *rhs),
            ExprKind::Binary { op: BinOp::And, .. }
        )),
        other => panic!("expected Or(_, And), got {other:?}"),
    }

    let (ast, root) = must_expr("a ++ b + c");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(matches!(
            node(&ast, *lhs),
            ExprKind::Binary {
                op: BinOp::Concat,
                ..
            }
        )),
        other => panic!("expected Add(Concat, _), got {other:?}"),
    }

    let (ast, root) = must_expr("a * b / c % d");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Rem,
            lhs,
            ..
        } => match node(&ast, *lhs) {
            ExprKind::Binary {
                op: BinOp::Div,
                lhs: inner,
                ..
            } => assert!(matches!(
                node(&ast, *inner),
                ExprKind::Binary { op: BinOp::Mul, .. }
            )),
            other => panic!("expected Div, got {other:?}"),
        },
        other => panic!("expected Rem, got {other:?}"),
    }

    check_postfix_calls_and_pipes();
}

fn check_postfix_calls_and_pipes() {
    let (ast, root) = must_expr("a?.b.c");
    match node(&ast, root) {
        ExprKind::Field {
            base,
            name,
            optional: false,
        } => {
            assert_eq!(name, "c");
            assert!(matches!(
                node(&ast, *base),
                ExprKind::Field {
                    name: inner,
                    optional: true,
                    ..
                } if inner == "b"
            ));
        }
        other => panic!("expected optional then required Field, got {other:?}"),
    }

    let (ast, root) = must_expr("a?.[0]");
    assert!(matches!(
        node(&ast, root),
        ExprKind::Index { optional: true, .. }
    ));

    let (ast, root) = must_expr("o.type");
    assert!(matches!(
        node(&ast, root),
        ExprKind::Field {
            name,
            optional: false,
            ..
        } if name == "type"
    ));

    let (ast, root) = must_expr("team:lib::name(1, > 2)");
    match node(&ast, root) {
        ExprKind::Call { func, args } => {
            assert_eq!(func.package.as_deref(), Some("team"));
            assert_eq!(func.path, vec!["lib", "name"]);
            assert_eq!(args.len(), 2);
            assert!(matches!(args[0], CallArg::Expr(_)));
            assert!(matches!(
                args[1],
                CallArg::Implicit {
                    op: ImplicitOp::Gt,
                    ..
                }
            ));
        }
        other => panic!("expected scoped Call, got {other:?}"),
    }

    let (ast, root) = must_expr("team:lib::query(1)");
    match node(&ast, root) {
        ExprKind::Call { func, args } => {
            assert_eq!(func.package.as_deref(), Some("team"));
            assert_eq!(func.path, vec!["lib", "query"]);
            assert_eq!(args.len(), 1);
        }
        other => panic!("expected query-named Call, got {other:?}"),
    }

    let (ast, root) = must_expr("x | f");
    match node(&ast, root) {
        ExprKind::Pipe {
            stage: PipeStage::Call { func, args, .. },
            ..
        } => {
            assert_eq!(func.path, vec!["f"]);
            assert_eq!(args.as_slice(), []);
        }
        other => panic!("expected pipe call f, got {other:?}"),
    }

    let (ast, root) = must_expr("x | f(a)");
    match node(&ast, root) {
        ExprKind::Pipe {
            stage: PipeStage::Call { func, args, .. },
            ..
        } => {
            assert_eq!(func.path, vec!["f"]);
            assert_eq!(args.len(), 1);
        }
        other => panic!("expected pipe call f(a), got {other:?}"),
    }

    let (ast, root) = must_expr("x | (v => v * 10)");
    match node(&ast, root) {
        ExprKind::Pipe {
            stage: PipeStage::Expr(expr),
            ..
        } => assert!(matches!(node(&ast, *expr), ExprKind::Lambda { .. })),
        other => panic!("expected pipe expr lambda, got {other:?}"),
    }
}

#[test]
fn literals_escapes_and_interpolations() {
    let (ast, root) = must_expr("null");
    assert_eq!(node(&ast, root), &ExprKind::Null);

    let (ast, root) = must_expr("()");
    assert_eq!(node(&ast, root), &ExprKind::Unit);

    let (ast, root) = must_expr("true");
    assert_eq!(node(&ast, root), &ExprKind::Bool(true));

    let (ast, root) = must_expr("false");
    assert_eq!(node(&ast, root), &ExprKind::Bool(false));

    let (ast, root) = must_expr("9223372036854775807");
    assert_eq!(node(&ast, root), &ExprKind::Int(i64::MAX));

    for raw in ["0.1", "1.5", "1e5", "25e-1", "1E+2"] {
        let (ast, root) = must_expr(raw);
        match node(&ast, root) {
            ExprKind::Float {
                value,
                raw: actual_raw,
            } => {
                assert_eq!(actual_raw, raw);
                let expected: f64 = raw.parse().expect("valid f64");
                assert_eq!(value.to_bits(), expected.to_bits());
            }
            other => panic!("expected Float for {raw}, got {other:?}"),
        }
    }

    let (ast, root) = must_expr(r#""\n\t\r\\\"\{\q""#);
    match node(&ast, root) {
        ExprKind::Text(parts) => assert_eq!(literal_text(parts), "\n\t\r\\\"{\\q"),
        other => panic!("expected Text, got {other:?}"),
    }

    let (ast, root) = must_expr(r#""{x}{y}""#);
    match node(&ast, root) {
        ExprKind::Text(parts) => {
            assert_eq!(parts.len(), 2);
            match (&parts[0], &parts[1]) {
                (TextPart::Expr(a), TextPart::Expr(b)) => {
                    assert_eq!(var_name(&ast, *a).path, vec!["x"]);
                    assert_eq!(var_name(&ast, *b).path, vec!["y"]);
                }
                other => panic!("expected two adjacent Expr parts, got {other:?}"),
            }
        }
        other => panic!("expected Text, got {other:?}"),
    }

    let (ast, root) = must_expr(r#""{4} {2,} {2,5} }""#);
    match node(&ast, root) {
        ExprKind::Text(parts) => assert_eq!(literal_text(parts), "{4} {2,} {2,5} }"),
        other => panic!("expected literal regex braces, got {other:?}"),
    }

    let (ast, root) = must_expr(r#""{ 4 }""#);
    match node(&ast, root) {
        ExprKind::Text(parts) => {
            assert_eq!(parts.len(), 1);
            match &parts[0] {
                TextPart::Expr(id) => assert_eq!(node(&ast, *id), &ExprKind::Int(4)),
                other @ TextPart::Literal(_) => panic!("expected Expr(4), got {other:?}"),
            }
        }
        other => panic!("expected interpolated text, got {other:?}"),
    }

    let empty_interp = parse_err(r#""{}""#);
    assert_eq!((empty_interp.pos.line, empty_interp.pos.column), (1, 3));
    let space_interp = parse_err(r#""{ }""#);
    assert_eq!((space_interp.pos.line, space_interp.pos.column), (1, 4));
    let lone_open = parse_err(r#""{""#);
    assert_eq!((lone_open.pos.line, lone_open.pos.column), (1, 4));
    let raw_nl = parse_err("\"a\nb\"");
    assert_eq!((raw_nl.pos.line, raw_nl.pos.column), (1, 3));
    let unterm = parse_err("\"abc");
    assert_eq!((unterm.pos.line, unterm.pos.column), (1, 5));
    let unterm_interp = parse_err("\"a{1");
    assert_eq!((unterm_interp.pos.line, unterm_interp.pos.column), (1, 5));
    let unterm_interp_quoted = parse_err("\"a{1\"");
    assert_eq!(
        (
            unterm_interp_quoted.pos.line,
            unterm_interp_quoted.pos.column
        ),
        (1, 6)
    );
}

#[test]
fn comments_line_endings_and_indentation() {
    let (ast, root) = must_expr("-- c1\n\n-- c2\r\n5--3");
    assert_eq!(node(&ast, root), &ExprKind::Int(5));

    let (ast, root) = must_expr("1 + -- c\r2");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            rhs,
            ..
        } => {
            let (rhs_kind, rhs_span) = ast.expr(*rhs).expect("rhs");
            assert_eq!(rhs_kind, &ExprKind::Int(2));
            assert_eq!(
                rhs_span.start,
                Pos {
                    line: 2,
                    column: 1,
                    offset: 9,
                }
            );
        }
        other => panic!("expected Add after lone CR comment, got {other:?}"),
    }

    let (ast, root) = must_expr("{- outer {- inner -} outer -} 7");
    assert_eq!(node(&ast, root), &ExprKind::Int(7));

    assert_eq!(parse_err("{- {- -}").kind, ParseErrorKind::Syntax);
    let indented = parse_err("  1");
    assert_eq!((indented.pos.line, indented.pos.column), (1, 3));

    assert!(parse_file("fn f() -> int:\n\tlet x = 1\n    x", &ParseLimits::CRATE).is_ok());
    assert_eq!(
        file_err("fn f() -> int:\n\tlet x = 1\n   x").kind,
        ParseErrorKind::Syntax
    );
    assert_eq!(
        file_err("fn f() -> int:\n    1\n  2").kind,
        ParseErrorKind::Syntax
    );
    assert_eq!(
        file_err("fn f() -> any:\n   [\n  1,\n  2\n   ]").kind,
        ParseErrorKind::Syntax
    );
    assert_eq!(
        file_err("fn f() -> any:\n  let a = [\n    1,\n    2]\n  a").kind,
        ParseErrorKind::Syntax
    );

    let (ast, root) = must_expr("if t then a\n+ b");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(matches!(
            node(&ast, *lhs),
            ExprKind::If {
                else_branch: None,
                ..
            }
        )),
        other => panic!("expected (if t then a) + b, got {other:?}"),
    }

    let (ast, root) = must_expr("match a:\n  when 1 => 2\n  when _ => 3\n+ 4");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(matches!(node(&ast, *lhs), ExprKind::Match { .. })),
        other => panic!("expected (match ...) + 4, got {other:?}"),
    }

    let (ast, root) = must_expr("for x in xs:\n  x\n+ 1");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(matches!(node(&ast, *lhs), ExprKind::For { .. })),
        other => panic!("expected (for ...) + 1, got {other:?}"),
    }

    let (ast, root) = must_expr("fn(x):\n  x\n+ 1");
    match node(&ast, root) {
        ExprKind::Binary {
            op: BinOp::Add,
            lhs,
            ..
        } => assert!(matches!(node(&ast, *lhs), ExprKind::Lambda { .. })),
        other => panic!("expected (fn ...) + 1, got {other:?}"),
    }
}

#[test]
fn collections_and_match_patterns() {
    let (ast, root) = must_expr(r"[1, ...xs,]");
    match node(&ast, root) {
        ExprKind::List(items) => {
            assert_eq!(items.len(), 2);
            assert!(matches!(items[0], ListItem::Expr(_)));
            assert!(matches!(items[1], ListItem::Spread(_)));
        }
        other => panic!("expected List, got {other:?}"),
    }

    let (ast, root) = must_expr(r#"{a: 1, if: 2, "a-b": 3, b, ...o,}"#);
    match node(&ast, root) {
        ExprKind::Object(entries) => {
            assert_eq!(entries.len(), 5);
            assert!(matches!(&entries[0], ObjectEntry::KeyValue { key, .. } if key == "a"));
            assert!(matches!(&entries[1], ObjectEntry::KeyValue { key, .. } if key == "if"));
            assert!(matches!(&entries[2], ObjectEntry::KeyValue { key, .. } if key == "a-b"));
            assert!(matches!(&entries[3], ObjectEntry::Shorthand(id) if id.name == "b"));
            assert!(matches!(&entries[4], ObjectEntry::Spread(_)));
        }
        other => panic!("expected Object, got {other:?}"),
    }

    let (ast, root) = must_expr("match x:");
    match node(&ast, root) {
        ExprKind::Match { arms, .. } => assert_eq!(arms.as_slice(), []),
        other => panic!("expected empty Match, got {other:?}"),
    }

    let (ast, root) = must_expr(
        "match x: when == 1 => 1 when != 2 => 2 when < 3 => 3 when <= 4 => 4 when > 5 => 5 when >= 6 => 6 when -7 => 7 when -1..2 => 8 when _ => 9",
    );
    match node(&ast, root) {
        ExprKind::Match { arms, .. } => {
            assert_eq!(arms.len(), 9);
            assert!(matches!(
                arms[0].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Eq,
                    ..
                }
            ));
            assert!(matches!(
                arms[1].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Ne,
                    ..
                }
            ));
            assert!(matches!(
                arms[2].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Lt,
                    ..
                }
            ));
            assert!(matches!(
                arms[3].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Le,
                    ..
                }
            ));
            assert!(matches!(
                arms[4].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Gt,
                    ..
                }
            ));
            assert!(matches!(
                arms[5].pattern,
                Pattern::Compare {
                    op: ImplicitOp::Ge,
                    ..
                }
            ));
            assert!(matches!(&arms[6].pattern, Pattern::Value(v) if v.neg));
            assert!(matches!(&arms[7].pattern, Pattern::Range { start, .. } if start.neg));
            assert!(matches!(arms[8].pattern, Pattern::Wildcard(_)));
        }
        other => panic!("expected Match, got {other:?}"),
    }
}

#[test]
fn operators_control_forms_and_lambdas() {
    for (src, expected_op) in [
        ("a == b", CmpOp::Eq),
        ("a != b", CmpOp::Ne),
        ("a < b", CmpOp::Lt),
        ("a <= b", CmpOp::Le),
        ("a > b", CmpOp::Gt),
        ("a >= b", CmpOp::Ge),
        ("a in b", CmpOp::In),
    ] {
        let (ast, root) = must_expr(src);
        assert!(matches!(
            node(&ast, root),
            ExprKind::Compare { op, .. } if *op == expected_op
        ));
    }

    for (src, expected_op) in [
        ("a ?? b", BinOp::Coalesce),
        ("a or b", BinOp::Or),
        ("a and b", BinOp::And),
        ("a + b", BinOp::Add),
        ("a - b", BinOp::Sub),
        ("a ++ b", BinOp::Concat),
        ("a * b", BinOp::Mul),
        ("a / b", BinOp::Div),
        ("a % b", BinOp::Rem),
    ] {
        let (ast, root) = must_expr(src);
        assert!(matches!(
            node(&ast, root),
            ExprKind::Binary { op, .. } if *op == expected_op
        ));
    }

    let (ast, root) = must_expr("try a");
    assert!(matches!(
        node(&ast, root),
        ExprKind::Try {
            catch_branch: None,
            ..
        }
    ));
    let (ast, root) = must_expr("try a catch b");
    assert!(matches!(
        node(&ast, root),
        ExprKind::Try {
            catch_branch: Some(_),
            ..
        }
    ));
    let (ast, root) = must_expr("raise \"boom\"");
    assert!(matches!(node(&ast, root), ExprKind::Raise(_)));
    let (ast, root) = must_expr("let x = 1 in x");
    assert!(matches!(node(&ast, root), ExprKind::LetIn { .. }));
    let (ast, root) = must_expr("query(\"t\")");
    assert!(matches!(node(&ast, root), ExprKind::Query(_)));
    let (ast, root) = must_expr("if t then a");
    assert!(matches!(
        node(&ast, root),
        ExprKind::If {
            else_branch: None,
            ..
        }
    ));
    let (ast, root) = must_expr("for x in xs: x");
    assert!(matches!(
        node(&ast, root),
        ExprKind::For {
            index: None,
            body: LambdaBody::Expr(_),
            ..
        }
    ));
    let (ast, root) = must_expr("for x, i in xs:\n  x + i");
    assert!(matches!(
        node(&ast, root),
        ExprKind::For {
            index: Some(_),
            body: LambdaBody::Block(_),
            ..
        }
    ));

    for lam in [
        "x => x",
        "() => 1",
        "(x, y) => x",
        "fn(x) => x",
        "fn(x): return x",
    ] {
        let (ast, root) = must_expr(lam);
        assert!(matches!(node(&ast, root), ExprKind::Lambda { .. }));
    }
}

#[test]
fn statements_types_and_chaining() {
    let file = parse_file(
        "type Rec = record { a: int, b?: string[], }\nfn f(a: int = 1, ...rest: int,) -> Rec:\n  use app.if.query\n  let x = a\n  x\n  return x",
        &ParseLimits::CRATE,
    )
    .expect("full file");
    assert_eq!(file.typedefs.len(), 1);
    assert_eq!(file.typedefs[0].name.name, "Rec");
    let (ty, _) = file.ast.ty(file.typedefs[0].ty).expect("typedef type");
    match ty {
        TypeExpr::Record(fields) => {
            assert_eq!(fields.len(), 2);
            assert!(!fields[0].optional);
            assert!(matches!(
                file.ast.ty(fields[0].ty).expect("field0 ty").0,
                TypeExpr::Named(n) if n == "int"
            ));
            assert!(fields[1].optional);
            assert!(matches!(
                file.ast.ty(fields[1].ty).expect("field1 ty").0,
                TypeExpr::List(_)
            ));
        }
        other => panic!("expected Record type, got {other:?}"),
    }

    assert_eq!(file.functions.len(), 1);
    let func = &file.functions[0];
    assert_eq!(func.params.len(), 2);
    assert!(!func.params[0].rest);
    assert!(func.params[0].default.is_some());
    assert!(func.params[1].rest);
    assert!(func.params[1].default.is_none());
    match &func.body {
        LambdaBody::Block(stmts) => {
            assert_eq!(stmts.len(), 4);
            assert!(matches!(
                file.ast.stmt(stmts[0]).expect("stmt0").0,
                Stmt::Use { segments, .. } if segments == &vec!["app", "if", "query"]
            ));
            assert!(matches!(
                file.ast.stmt(stmts[1]).expect("stmt1").0,
                Stmt::Let { name, .. } if name.name == "x"
            ));
            assert!(matches!(
                file.ast.stmt(stmts[2]).expect("stmt2").0,
                Stmt::Expr(_)
            ));
            assert!(matches!(
                file.ast.stmt(stmts[3]).expect("stmt3").0,
                Stmt::Return { .. }
            ));
        }
        other @ LambdaBody::Expr(_) => panic!("expected block body, got {other:?}"),
    }

    assert!(
        parse_file(
            "fn f() -> int:\n  let a = 1 let b = 2 return a + b",
            &ParseLimits::CRATE
        )
        .is_ok()
    );
    assert!(
        parse_file(
            "fn f() -> int:\n  use a.b-c use if.in return 1",
            &ParseLimits::CRATE
        )
        .is_ok()
    );
    assert!(parse_file("fn f() -> int =>\n  let x = 1\n  x", &ParseLimits::CRATE).is_ok());
    assert_eq!(parse_err("f(1,)").kind, ParseErrorKind::Syntax);

    let after_comment = file_err("fn f() -> int:\n  1 {- a\n  b -} 2");
    assert_eq!(after_comment.kind, ParseErrorKind::Syntax);
    assert_eq!((after_comment.pos.line, after_comment.pos.column), (3, 8));
}

#[test]
fn leftover_hints_and_corrections() {
    for src in [
        r#"role not in ["guest"]"#,
        r#"role NOT IN ["guest"]"#,
        r#"role !in ["guest"]"#,
    ] {
        let err = parse_err(src);
        assert_eq!(err.kind, ParseErrorKind::Syntax);
        assert_eq!(err.hint, Some(Hint::NoNotIn), "src={src}");
        assert_eq!(err.correction, None, "src={src}");
    }

    for src in [
        r"a == 1 AND b == 2 AND c == 3",
        r#"role == "owner" OR user.roles["admin"]"#,
        r#"role == "owner" OR "admin""#,
        r"rows | filter(r => r > 1 AND r < 3)",
        r"NOT 1",
        r"user.site == site AND active",
    ] {
        let err = parse_err(src);
        assert_eq!(err.kind, ParseErrorKind::Syntax);
        assert_eq!(err.hint, Some(Hint::LowercaseOperators), "src={src}");
        assert_eq!(err.correction, None, "src={src}");
    }

    let interp_err = parse_err(r#""{a AND b}""#);
    assert_eq!(interp_err.kind, ParseErrorKind::Syntax);
    assert_eq!(interp_err.correction, None);

    for (src, expected_corr) in [
        ("1 == 1 OR 2 == 2", "or"),
        ("true AND false", "and"),
        ("not a == 1 AND b == 2", "and"),
        ("a IN xs", "in"),
        ("NOT a in xs", "not"),
        ("a == 1 And b == 2", "and"),
    ] {
        let err = parse_err(src);
        assert_eq!(err.kind, ParseErrorKind::Syntax);
        assert_eq!(err.correction.as_deref(), Some(expected_corr), "src={src}");
    }

    let (call_ast, call_root) = must_expr("NOT (a in xs)");
    assert!(matches!(
        node(&call_ast, call_root),
        ExprKind::Call { func, .. } if func.path == vec!["NOT"]
    ));

    let file_ok_corr = file_err("fn f(a: bool, b: bool) -> bool => a AND b");
    assert_eq!(file_ok_corr.correction.as_deref(), Some("and"));

    let file_mixed_corr = file_err("fn f(a: bool, b: int) -> bool => a AND b");
    assert_eq!(file_mixed_corr.correction, None);

    let file_no_leak =
        file_err("fn g(a: bool, b: bool) -> bool => a\nfn f(a: int, b: int) -> bool => a AND b");
    assert_eq!(file_no_leak.correction, None);

    let caller_bool_err = parse_expr_with_bools("a AND b", &ParseLimits::CRATE, &["a", "b"])
        .expect_err("caller bools AND");
    assert_eq!(caller_bool_err.correction.as_deref(), Some("and"));

    let file_untyped_bool = file_err("fn f(a: int, b: int) -> bool => a AND b");
    assert_eq!(file_untyped_bool.correction, None);
}

#[test]
fn depth_limits_all_forms() {
    let limits = ParseLimits {
        max_bytes: 65_536,
        max_depth: 5,
        max_text_depth: 3,
    };

    let expr_cases = [
        format!("{}1{}", "(".repeat(8), ")".repeat(8)),
        format!("{}1{}", "[".repeat(8), "]".repeat(8)),
        format!("{}1{}", "{a: ".repeat(8), "}".repeat(8)),
        format!("{}true", "!".repeat(8)),
        format!("{}true", "not ".repeat(8)),
        format!("{}1", "- ".repeat(8)),
        format!("{}1", "if t then ".repeat(8)),
        format!("{}1", "try ".repeat(8)),
        format!("{}1", "raise ".repeat(8)),
        format!("{}1", "let x = 1 in ".repeat(8)),
        format!("{}1", "match x: when _ => ".repeat(8)),
        format!("{}1", "for x in xs: ".repeat(8)),
        format!("{}1", "x => ".repeat(8)),
    ];
    for src in expr_cases {
        let err = parse_expr(&src, &limits).expect_err(&format!("expected TooDeep on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::TooDeep, "src={src}");
    }

    let rec_src = format!(
        "fn f(x: {}int{}) -> int => 1",
        "record { a: ".repeat(8),
        " }".repeat(8)
    );
    let rec_err = parse_file(&rec_src, &limits).expect_err("deep record type");
    assert_eq!(rec_err.kind, ParseErrorKind::TooDeep);

    assert!(parse_expr(r#""{1}""#, &limits).is_ok());
    let deep_text = format!(r"{}1{}", r#""{"#.repeat(6), r"}".repeat(6));
    let text_err = parse_expr(&deep_text, &limits).expect_err("deep text interpolation");
    assert_eq!(text_err.kind, ParseErrorKind::TooDeep);
}

#[test]
fn utf8_positions_and_expr_spans() {
    let err_quoted = parse_err("\"é\" @");
    assert_eq!(
        err_quoted.pos,
        Pos {
            line: 1,
            column: 7,
            offset: 6,
        }
    );

    let err_ident = parse_err("é + @");
    assert_eq!(
        err_ident.pos,
        Pos {
            line: 1,
            column: 7,
            offset: 6,
        }
    );

    let err_lines = parse_err("a +\nb +\r\nc +\rd @");
    assert_eq!(
        err_lines.pos,
        Pos {
            line: 4,
            column: 4,
            offset: 16,
        }
    );

    let id_src = "café + 1";
    let (ast, root) = must_expr(id_src);
    match node(&ast, root) {
        ExprKind::Binary { lhs, .. } => {
            let (kind, span) = ast.expr(*lhs).expect("lhs");
            assert!(matches!(kind, ExprKind::Var(n) if n.path == vec!["café"]));
            assert_eq!(&id_src[span.start.offset..span.end.offset], "café");
            assert_eq!(span.start.column, 1);
            assert_eq!(span.end.column, 6);
        }
        other => panic!("expected Binary, got {other:?}"),
    }

    let expr_src = "123 + 456";
    let (ast, root) = must_expr(expr_src);
    let (_, root_span) = ast.expr(root).expect("root");
    assert_eq!(
        &expr_src[root_span.start.offset..root_span.end.offset],
        "123 + 456"
    );

    let call_src = "team:lib::score(1)";
    let (ast, root) = must_expr(call_src);
    let (call_kind, call_span) = ast.expr(root).expect("call");
    assert_eq!(
        &call_src[call_span.start.offset..call_span.end.offset],
        "team:lib::score(1)"
    );
    match call_kind {
        ExprKind::Call { func, .. } => {
            assert_eq!(
                &call_src[func.span.start.offset..func.span.end.offset],
                "team:lib::score"
            );
        }
        other => panic!("expected Call, got {other:?}"),
    }

    let let_src = "let x = 1 in x";
    let (ast, root) = must_expr(let_src);
    match node(&ast, root) {
        ExprKind::LetIn { name, .. } => {
            assert_eq!(&let_src[name.span.start.offset..name.span.end.offset], "x");
        }
        other => panic!("expected LetIn, got {other:?}"),
    }

    let match_src = "match a: when 1 => 2 when _ => 0";
    let (ast, root) = must_expr(match_src);
    match node(&ast, root) {
        ExprKind::Match { arms, .. } => {
            let arm_span = arms[0].span;
            assert_eq!(
                &match_src[arm_span.start.offset..arm_span.end.offset],
                "when 1 => 2"
            );
        }
        other => panic!("expected Match, got {other:?}"),
    }
}

#[test]
fn file_typedef_function_and_stmt_spans() {
    let file_src =
        "type Id = int\nfn add(a: int, b: int) -> int:\n  use a.b-c\n  let s = a + b\n  return s";
    let file = parse_file(file_src, &ParseLimits::CRATE).expect("span file");
    let td = &file.typedefs[0];
    assert_eq!(
        &file_src[td.span.start.offset..td.span.end.offset],
        "type Id = int"
    );
    assert_eq!(
        &file_src[td.name.span.start.offset..td.name.span.end.offset],
        "Id"
    );
    let (_, ty_span) = file.ast.ty(td.ty).expect("typedef ty");
    assert_eq!(&file_src[ty_span.start.offset..ty_span.end.offset], "int");

    let func = &file.functions[0];
    assert_eq!(
        &file_src[func.name.span.start.offset..func.name.span.end.offset],
        "add"
    );
    assert_eq!(
        &file_src[func.span.start.offset..func.span.end.offset],
        "fn add(a: int, b: int) -> int:\n  use a.b-c\n  let s = a + b\n  return s"
    );
    if let LambdaBody::Block(stmts) = &func.body {
        let (_, use_span) = file.ast.stmt(stmts[0]).expect("use");
        assert_eq!(
            &file_src[use_span.start.offset..use_span.end.offset],
            "use a.b-c"
        );
        let (_, let_span) = file.ast.stmt(stmts[1]).expect("let");
        assert_eq!(
            &file_src[let_span.start.offset..let_span.end.offset],
            "let s = a + b"
        );
        let (_, ret_span) = file.ast.stmt(stmts[2]).expect("return");
        assert_eq!(
            &file_src[ret_span.start.offset..ret_span.end.offset],
            "return s"
        );
    } else {
        panic!("expected block body");
    }
}
