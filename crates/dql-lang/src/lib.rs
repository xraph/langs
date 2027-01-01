//! Reads and writes DQL, and holds the query plan.

mod catalogue;
mod check;
mod classic;
mod doc_read;
mod doc_write;
mod error;
mod json_codec;
mod normalize;
mod plan;
mod schema_gen;
mod text_lex;
mod text_read;
mod text_write;
mod types;
mod yaml_codec;

pub use catalogue::{StepInfo, StepKind, catalogue};
pub use check::PlanLimits;
pub use doc_read::{DocLimits, ReadDocument, UnknownKeyPolicy, read_json, read_yaml};
pub use doc_write::{write_json, write_yaml};
pub use error::{DqlError, ErrorKind, Place, Span, Warning, WarningKind};
pub use plan::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, CastSpec, CheckedPlan, ComputeSource,
    DedupeKeep, Expand, FillMethod, FlagOrList, GapfillMethod, Head, JoinOn, JoinSide, JoinType,
    LookupMode, NearTarget, PivotFn, Plan, PlanOptions, ProjectSpec, RowsInput, SampleMethod,
    SampleSize, SelectItem, SetValue, SheetErrorMode, SheetFormula, Source, Stage, Step,
    TransformItem, Viz, WalkBudget, WalkDir, WalkOptions, WalkSource, WalkStart, WalkStep,
    WriteHead,
};
pub use schema_gen::{json_schema, step_reference_markdown};
pub use text_read::{ReadText, TextLimits, read_text};
pub use text_write::write_text;
pub use types::{
    CastErrorMode, CastType, ColumnOrigin, CompareOp, Condition, Expr, InList, Interval, Literal,
    NullsOrder, Operand, OrderKey, OrderTarget, ParamDecl, ParamOr, ParamType, Point, SortDir,
    TestOp, TextOp, TimeUnit,
};
