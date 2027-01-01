//! Regression tests for `NOT IN` leftover diagnostics.

use dtl_lang::{Hint, ParseErrorKind, ParseLimits, parse_expr, parse_file};

#[test]
fn not_in_upper_standalone_reports_no_not_in_without_correction() {
    for src in ["NOT IN [1]", "NOT IN xs"] {
        let err = parse_expr(src, &ParseLimits::CRATE)
            .expect_err(&format!("expected syntax error on {src:?}"));
        assert_eq!(err.kind, ParseErrorKind::Syntax, "src={src}");
        assert_eq!((err.pos.line, err.pos.column), (1, 5), "src={src}");
        assert_eq!(err.hint, Some(Hint::NoNotIn), "src={src}");
        assert_eq!(err.correction, None, "src={src}");
    }
}

#[test]
fn not_in_upper_in_file_reports_no_not_in_without_correction() {
    let err = parse_file("fn f(a: int) -> bool => NOT IN [1]", &ParseLimits::CRATE)
        .expect_err("expected syntax error on file NOT IN [1]");
    assert_eq!(err.kind, ParseErrorKind::Syntax);
    assert_eq!(err.hint, Some(Hint::NoNotIn));
    assert_eq!(err.correction, None);
}
