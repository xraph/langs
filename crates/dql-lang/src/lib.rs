//! Reads and writes DQL, and holds the query plan.

mod catalogue;
mod check;
mod error;
mod normalize;
mod plan;
mod types;

pub use catalogue::{StepInfo, StepKind, catalogue};
pub use check::PlanLimits;
pub use error::{DqlError, ErrorKind, Place, Span, Warning, WarningKind};
pub use plan::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, CastSpec, CheckedPlan, ComputeSource,
    DedupeKeep, Expand, FillMethod, FlagOrList, GapfillMethod, Head, JoinOn, JoinSide, JoinType,
    LookupMode, NearTarget, PivotFn, Plan, PlanOptions, ProjectSpec, RowsInput, SampleMethod,
    SampleSize, SelectItem, SetValue, SheetErrorMode, SheetFormula, Source, Stage, Step,
    TransformItem, Viz, WalkBudget, WalkDir, WalkOptions, WalkSource, WalkStart, WalkStep,
    WriteHead,
};
pub use types::{
    CastErrorMode, CastType, ColumnOrigin, CompareOp, Condition, Expr, InList, Interval, Literal,
    NullsOrder, Operand, OrderKey, OrderTarget, ParamDecl, ParamOr, ParamType, Point, SortDir,
    TestOp, TextOp, TimeUnit,
};
