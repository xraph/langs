//! SQL compilation primitives and pure in-memory Go-vs-Rust diff engine.
//!
//! This piece (`2.16a-core`) provides identifier validation, ASCII-lowercased
//! alias allocation, placeholder allocation, redacted SQL parameter/option
//! types, and the pure in-memory `diff` comparison engine. SQL compilation
//! (`cond.rs`, `compile.rs`), `SqlBind::Timestamp`, `SqlQuery`, `SqlPlan`,
//! and the `dql-diff` binary join in piece `2.16b` once `dtl-lang` and
//! `dql-run` link.

pub mod diff;
pub mod ident;
pub mod types;

pub use diff::{
    DiffError, DiffKind, DiffOptions, DiffReport, GoError, GoResponse, GoRunResult, JsonValue,
    QueryComparison, QueryInput, RowDiff, RustOutcome, RustRunResult, build_report, classify_diff,
    compare_plan, compare_query, compare_rows, format_json, format_report_json, format_report_text,
    parse_go_response_line, parse_json, redact_query_snippet,
};
pub use ident::{
    AliasAllocator, AliasPrefix, ParamAllocator, PlanIdentError, quote_ident,
    validate_non_negative_bound, validate_plan_ident, validate_schema_ident,
    validate_window_offset,
};
pub use types::{
    Dialect, PushdownReason, SkippedStep, SqlBind, SqlColumnMeta, SqlOptions, SqlParam,
    SqlTableSchema, SqlType, TimestampPrecision,
};
