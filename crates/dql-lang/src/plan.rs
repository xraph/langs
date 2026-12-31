//! Query plan, head, options, supporting step types, and all 49 steps.

use std::collections::BTreeMap;

use crate::error::{Place, Warning};
use crate::types::{
    CastErrorMode, CastType, Condition, Expr, Literal, Operand, OrderKey, ParamDecl, ParamOr, Point,
};

/// Unified query plan for all DQL surfaces.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Declared parameters.
    pub params: Vec<ParamDecl>,
    /// Inline parameter values supplied with the query.
    pub given: BTreeMap<String, Literal>,
    /// Query options.
    pub options: PlanOptions,
    /// Query source or write target.
    pub head: Head,
    /// Ordered pipeline stages.
    pub pipe: Vec<Stage>,
}

/// Query-level options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanOptions {
    /// Optional project identifier.
    pub project_id: Option<String>,
    /// Optional visualization config.
    pub viz: Option<Viz>,
    /// Optional legacy expand directive.
    pub expand: Option<Expand>,
    /// Optional formula inclusion setting.
    pub with_formulas: Option<FlagOrList>,
    /// Optional function inclusion setting.
    pub with_functions: Option<FlagOrList>,
    /// Omit per-step pipeline statistics when true.
    pub omit_pipe_stats: bool,
}

/// Query head: either a read source or a write operation.
#[derive(Clone, Debug, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "public Head::Source(Source) signature matches brief 2.2 without boxing"
)]
pub enum Head {
    /// Read query source.
    Source(Source),
    /// Write query target.
    Write(WriteHead),
}

/// Read query source.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Named dataset or table.
    Dataset(String),
    /// Source call with positional and named arguments.
    Call {
        /// Function or source name.
        name: String,
        /// Positional arguments.
        args: Vec<Operand>,
        /// Named arguments.
        named: BTreeMap<String, Operand>,
    },
    /// Graph walk starting as a source.
    Walk(WalkSource),
}

/// Write query target and mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteHead {
    /// Insert new rows.
    Insert {
        /// Target table name.
        table: String,
    },
    /// Insert or update rows matching `on`.
    Upsert {
        /// Target table name.
        table: String,
        /// Unique key columns.
        on: Vec<String>,
    },
    /// Update matching rows.
    Update {
        /// Target table name.
        table: String,
        /// True when updating all rows without a filter.
        all: bool,
    },
    /// Delete matching rows.
    Delete {
        /// Target table name.
        table: String,
        /// True when deleting all rows without a filter.
        all: bool,
    },
}

/// A single stage in a pipeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    /// Optional stage identifier.
    pub id: Option<String>,
    /// Optional reference to an earlier stage in the same pipe.
    pub from: Option<String>,
    /// Step payload.
    pub step: Step,
    /// Optional source location.
    pub at: Option<Place>,
}

/// Visualization configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct Viz {
    /// Optional chart kind.
    pub kind: Option<String>,
    /// Visualization config map.
    pub config: BTreeMap<String, Literal>,
    /// Optional automatic visualization flag.
    pub auto_viz: Option<bool>,
}

/// Legacy `expand` option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expand {
    /// Expand all links.
    All,
    /// Expand listed link columns.
    Columns(Vec<String>),
}

/// Boolean-all or explicit name list option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlagOrList {
    /// Include all entries.
    All,
    /// Include only listed names.
    Names(Vec<String>),
}

/// Projection specification for `project`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectSpec {
    /// Select listed items.
    Select(Vec<SelectItem>),
    /// Select all columns except listed names.
    Drop(Vec<String>),
}

/// Single item in a `project` `select` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectItem {
    /// All incoming columns (`*`).
    All {
        /// Optional alias (ignored by normalization).
        alias: Option<String>,
    },
    /// Single column reference.
    Field {
        /// Source column name.
        field: String,
        /// Optional output alias.
        alias: Option<String>,
    },
    /// Computed expression output.
    Expr {
        /// Expression source.
        expr: Expr,
        /// Output alias.
        alias: String,
    },
}

/// Source expression kind for `compute`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComputeSource {
    /// DTL expression.
    Expr(Expr),
    /// Spreadsheet-style formula.
    Formula(Expr),
}

/// Single formula entry in a `sheet` step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetFormula {
    /// Output column name.
    pub target: String,
    /// True for column-wise `reduce` formulas.
    pub reduce: bool,
    /// Formula expression.
    pub expr: Expr,
}

/// Error mode for a `sheet` step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetErrorMode {
    /// Stop the query on error.
    Fail,
    /// Leave the cell empty on error.
    Null,
}

/// Single item in a `transform` step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransformItem {
    /// Compute a new column from an expression.
    Expr {
        /// Output column name.
        target: String,
        /// Expression source.
        expr: Expr,
    },
    /// Copy an existing column.
    Copy {
        /// Output column name.
        target: String,
        /// Source column name.
        from: String,
    },
}

/// Single cast specification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastSpec {
    /// Column name to cast.
    pub field: String,
    /// Target type.
    pub to: CastType,
    /// Optional per-entry error mode.
    pub on_error: Option<CastErrorMode>,
}

/// Fill strategy for `fillNulls`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMethod {
    /// Fill with explicit value.
    Value,
    /// Fill with zero.
    Zero,
    /// Fill with partition mean.
    Mean,
    /// Forward fill from last non-empty value.
    LastValue,
    /// Backward fill from next non-empty value.
    NextValue,
}

/// Aggregation function allowed in `pivot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PivotFn {
    /// Sum of values.
    Sum,
    /// Average of values.
    Avg,
    /// Count of non-empty values.
    Count,
    /// Minimum value.
    Min,
    /// Maximum value.
    Max,
    /// First value.
    First,
    /// Last value.
    Last,
}

/// Which row to keep in `dedupe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupeKeep {
    /// Keep the first matching row.
    First,
    /// Keep the last matching row.
    Last,
}

/// Sample size specification.
#[derive(Clone, Debug, PartialEq)]
pub enum SampleSize {
    /// Fixed row count.
    Count(ParamOr<i64>),
    /// Fractional ratio in `(0.0, 1.0]`.
    Ratio(ParamOr<f64>),
}

/// Sampling method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleMethod {
    /// Pseudo-random reservoir sampling.
    Random,
    /// Systematic evenly spaced sampling.
    Systematic,
}

/// Evaluation scope for `assert`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssertScope {
    /// Check each row.
    Row,
    /// Check once over the whole result.
    Overall,
}

/// Fill method for `gapfill`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapfillMethod {
    /// Fill with `null`.
    Null,
    /// Fill with zero.
    Zero,
    /// Carry forward previous value.
    LastValue,
    /// Fill with explicit value.
    Value,
}

/// Single aggregation specification in `aggregate`.
#[derive(Clone, Debug, PartialEq)]
pub struct AggSpec {
    /// Aggregation function name.
    pub func: String,
    /// Optional target field name.
    pub field: Option<String>,
    /// Optional expression input.
    pub expr: Option<Expr>,
    /// Extra arguments (such as percentile or separator).
    pub args: Vec<Operand>,
    /// Output column name.
    pub target: String,
}

/// Join equality pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinOn {
    /// Left column name.
    pub left: String,
    /// Right column name.
    pub right: String,
}

/// Shared right-side options for join steps.
#[derive(Clone, Debug, PartialEq)]
pub struct JoinSide {
    /// Optional column prefix alias.
    pub alias: Option<String>,
    /// Selected right-side columns.
    pub select: Vec<String>,
    /// Optional right-side filter condition.
    pub filter: Option<Condition>,
    /// Optional right-side row limit.
    pub limit: Option<ParamOr<i64>>,
}

/// Mode for `lookup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupMode {
    /// Keep unmatched left rows.
    Left,
    /// Drop unmatched left rows.
    Inner,
}

/// Type for `join`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinType {
    /// Inner join.
    Inner,
    /// Left outer join.
    Left,
    /// Right outer join.
    Right,
    /// Full outer join.
    Full,
}

/// Matching direction for `asofJoin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsofDir {
    /// Last row at or before left time.
    Backward,
    /// First row at or after left time.
    Forward,
    /// Closest row in time.
    Nearest,
}

/// Argument passed to `callFunction`.
#[derive(Clone, Debug, PartialEq)]
pub enum CallArg {
    /// Column reference (`"$price"` in JSON).
    Column(String),
    /// Parameter reference (`{"$param": "n"}`).
    Param(String),
    /// Literal value.
    Literal(Literal),
}

/// Execution mode for `callFunction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMode {
    /// Call once per row.
    PerRow,
    /// Call once for the full batch.
    Batch,
}

/// Target for a `near` step.
#[derive(Clone, Debug, PartialEq)]
pub enum NearTarget {
    /// Text query embedded by a model (reads only).
    Text(String),
    /// Explicit numeric vector.
    Vector(Vec<ParamOr<f64>>),
    /// Geographic point.
    Point(Point),
    /// Parameter holding a vector or point.
    Param(String),
}

/// Traversal direction for `walk`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkDir {
    /// Follow outgoing links.
    Out,
    /// Follow incoming links.
    In,
    /// Follow links in both directions.
    Both,
}

/// Resource budget for `walk`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkBudget {
    /// Maximum rows visited.
    pub rows: Option<ParamOr<i64>>,
    /// Maximum bytes read.
    pub bytes: Option<ParamOr<i64>>,
    /// Maximum milliseconds spent.
    pub ms: Option<ParamOr<i64>>,
}

/// Explicit starting table and IDs for a `walk` step.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkStart {
    /// Starting table name.
    pub table: String,
    /// Starting row identifiers or parameters.
    pub ids: Vec<Operand>,
}

/// Shared options for `walk` sources and steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkOptions {
    /// Link names to traverse.
    pub links: Vec<String>,
    /// Optional traversal direction.
    pub direction: Option<WalkDir>,
    /// Optional destination table filter.
    pub to: Option<String>,
    /// Optional minimum depth.
    pub depth_from: Option<ParamOr<i64>>,
    /// Optional maximum depth.
    pub depth: Option<ParamOr<i64>>,
    /// Optional walk rule plugin name.
    pub rule: Option<String>,
    /// Include path column when true.
    pub path: bool,
    /// Optional traversal budget.
    pub budget: Option<WalkBudget>,
    /// Optional prefix alias for walk metadata columns.
    pub alias: Option<String>,
}

/// `walk` used as a query source.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkSource {
    /// Starting table name.
    pub table: String,
    /// Starting row identifiers or parameters.
    pub start: Vec<Operand>,
    /// Traversal options.
    pub options: WalkOptions,
}

/// `walk` used as a pipeline step.
#[derive(Clone, Debug, PartialEq)]
pub struct WalkStep {
    /// Optional explicit starting rows.
    pub start: Option<WalkStart>,
    /// Traversal options.
    pub options: WalkOptions,
}

/// Assignment value in a `set` step.
#[derive(Clone, Debug, PartialEq)]
pub enum SetValue {
    /// Literal, parameter, or bare word operand.
    Operand(Operand),
    /// Backtick DTL expression.
    Expr(Expr),
    /// Explicit JSON literal payload.
    Json(Literal),
}

/// Input rows payload for a `rows` step.
#[derive(Clone, Debug, PartialEq)]
pub enum RowsInput {
    /// Inline list of row objects.
    List(Vec<BTreeMap<String, Literal>>),
    /// Parameter holding the list of rows.
    Param(String),
}

/// All 49 DQL pipeline steps.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Filter rows by condition.
    Filter {
        /// Filter predicate.
        filter: Condition,
    },
    /// Keep or drop columns.
    Project {
        /// Selection or drop specification.
        spec: ProjectSpec,
    },
    /// Rename columns simultaneously. Kept as a list to catch duplicates.
    Rename {
        /// `(old_name, new_name)` pairs.
        map: Vec<(String, String)>,
    },
    /// Remove listed columns.
    Drop {
        /// Columns to drop.
        columns: Vec<String>,
    },
    /// Add or replace one computed column.
    Compute {
        /// Output column name.
        target: String,
        /// Expression or formula source.
        source: ComputeSource,
    },
    /// Multi-formula spreadsheet computation.
    Sheet {
        /// Formula definitions.
        formulas: Vec<SheetFormula>,
        /// Error handling mode.
        on_error: SheetErrorMode,
        /// Optional memory budget in bytes.
        column_budget_bytes: Option<ParamOr<i64>>,
    },
    /// Sequential multi-column transform.
    Transform {
        /// Transform entries.
        items: Vec<TransformItem>,
        /// Columns dropped after transforms.
        drop: Vec<String>,
        /// When true, keep only transformed columns.
        replace: bool,
    },
    /// Cast columns to target types.
    Cast {
        /// Cast specifications.
        casts: Vec<CastSpec>,
    },
    /// Drop rows containing null values.
    DropNulls {
        /// Columns to inspect (empty means all).
        columns: Vec<String>,
        /// True for any-null, false for all-null.
        any: bool,
    },
    /// Fill null values in selected columns.
    FillNulls {
        /// Target columns (empty means all).
        columns: Vec<String>,
        /// Fill strategy.
        method: FillMethod,
        /// Explicit fill value.
        value: Option<Operand>,
        /// Partition key columns.
        partition_by: Vec<String>,
        /// Ordering keys.
        order_by: Vec<OrderKey>,
    },
    /// Explode a list column into rows.
    Flatten {
        /// List column name.
        field: String,
        /// Optional replacement column name.
        alias: Option<String>,
        /// Optional index column name.
        index_as: Option<String>,
        /// Keep empty/null lists as a single row when true.
        preserve_empty: bool,
    },
    /// Promote object keys to top-level columns.
    UnnestObject {
        /// Object column name.
        field: String,
        /// Optional prefix for promoted keys.
        prefix: Option<String>,
        /// Drop the source object column when true.
        drop: bool,
    },
    /// Nest rows per group into a list of objects.
    Nest {
        /// Grouping key columns.
        by: Vec<String>,
        /// Output list column name.
        into: String,
        /// Optional subset of columns to include.
        include: Vec<String>,
    },
    /// Pivot row values into columns.
    Pivot {
        /// Row key columns.
        row_keys: Vec<String>,
        /// Column supplying new column names.
        column_key: String,
        /// Column supplying cell values.
        value_field: String,
        /// Aggregation function.
        aggregate: PivotFn,
        /// Optional fill value for missing combinations.
        fill_value: Option<Operand>,
        /// Optional column name prefix.
        prefix: Option<String>,
    },
    /// Unpivot columns into key/value rows.
    Unpivot {
        /// Identifier columns kept as-is.
        id_cols: Vec<String>,
        /// Value columns melted into rows.
        value_cols: Vec<String>,
        /// Output column name for the original column key.
        name_as: String,
        /// Output column name for the value.
        value_as: String,
    },
    /// Keep distinct rows.
    Distinct {
        /// Columns defining distinctness (empty means all).
        by: Vec<String>,
    },
    /// Deduplicate rows by keys.
    Dedupe {
        /// Key columns.
        by: Vec<String>,
        /// Keep first or last row per key.
        keep: DedupeKeep,
        /// Optional ordering before deduplication.
        order_by: Vec<OrderKey>,
    },
    /// Sample a subset of rows.
    Sample {
        /// Fixed count or fractional ratio.
        size: SampleSize,
        /// Optional random seed.
        seed: Option<ParamOr<i64>>,
        /// Optional sampling method.
        method: Option<SampleMethod>,
    },
    /// Assert a condition per row or overall.
    Assert {
        /// Boolean assertion expression.
        expr: Expr,
        /// Per-row or overall scope.
        scope: AssertScope,
        /// Optional custom error message.
        message: Option<ParamOr<String>>,
    },
    /// Bucket timestamps into fixed intervals.
    TimeBucket {
        /// Timestamp column name.
        field: String,
        /// Bucket interval text or parameter.
        interval: ParamOr<String>,
        /// Output column name.
        target: String,
        /// Optional timezone name or parameter.
        tz: Option<ParamOr<String>>,
        /// Optional origin timestamp or parameter.
        origin: Option<ParamOr<String>>,
    },
    /// Fill missing time buckets.
    Gapfill {
        /// Timestamp column name.
        field: String,
        /// Step interval text or parameter.
        interval: ParamOr<String>,
        /// Optional range start.
        start: Option<ParamOr<String>>,
        /// Optional range end.
        end: Option<ParamOr<String>>,
        /// Legacy alias normalized into `end`.
        to: Option<ParamOr<String>>,
        /// Optional fill method.
        method: Option<GapfillMethod>,
        /// Optional explicit fill value.
        value: Option<Operand>,
        /// Optional group columns.
        group_by: Vec<String>,
        /// Columns carried forward from the previous row.
        carry: Vec<String>,
    },
    /// Sort rows by keys.
    Sort {
        /// Sort key list.
        by: Vec<OrderKey>,
    },
    /// Keep at most `n` rows.
    Limit {
        /// Maximum row count.
        n: ParamOr<i64>,
    },
    /// Skip the first `n` rows.
    Skip {
        /// Rows to skip.
        n: ParamOr<i64>,
    },
    /// Keep top `n` rows per partition.
    TopPerGroup {
        /// Maximum rows per group.
        n: ParamOr<i64>,
        /// Sort keys inside each group.
        by: Vec<OrderKey>,
        /// Partition key columns.
        partition_by: Vec<String>,
    },
    /// Set grouping keys for a following `aggregate`.
    GroupBy {
        /// Grouping key columns.
        keys: Vec<String>,
    },
    /// Aggregate rows into summary rows.
    Aggregate {
        /// Grouping key columns.
        keys: Vec<String>,
        /// Aggregation definitions.
        aggs: Vec<AggSpec>,
    },
    /// Bucket numeric values into equal-width bins.
    Histogram {
        /// Numeric column name.
        field: String,
        /// Number of bins.
        bins: ParamOr<i64>,
        /// Optional minimum bound.
        min: Option<ParamOr<f64>>,
        /// Optional maximum bound.
        max: Option<ParamOr<f64>>,
        /// Optional count column name.
        as_count: Option<String>,
        /// Optional bin start column name.
        as_start: Option<String>,
        /// Optional bin end column name.
        as_end: Option<String>,
    },
    /// Compute window function values.
    Window {
        /// Window function name.
        func: String,
        /// Optional input column name.
        field: Option<String>,
        /// Optional offset for lag/lead.
        offset: Option<ParamOr<i64>>,
        /// Optional default value for lag/lead.
        default: Option<Operand>,
        /// Partition key columns.
        partition_by: Vec<String>,
        /// Ordering keys.
        order_by: Vec<OrderKey>,
        /// Output column name.
        target: String,
    },
    /// Single-match lookup into another dataset.
    Lookup {
        /// Right dataset name.
        dataset: String,
        /// Join equality keys.
        on: JoinOn,
        /// Left or inner lookup mode.
        mode: LookupMode,
        /// Shared right-side options.
        side: JoinSide,
        /// Optional host cache TTL in milliseconds.
        cache_ttl_ms: Option<ParamOr<i64>>,
    },
    /// Relational join with another dataset.
    Join {
        /// Join type.
        join_type: JoinType,
        /// Right dataset name.
        dataset: String,
        /// Join equality keys.
        on: JoinOn,
        /// Shared right-side options.
        side: JoinSide,
    },
    /// Temporal as-of join with another dataset.
    AsofJoin {
        /// Right dataset name.
        dataset: String,
        /// Left timestamp column.
        left_time: String,
        /// Right timestamp column.
        right_time: String,
        /// Optional left equality key.
        left_key: Option<String>,
        /// Optional right equality key.
        right_key: Option<String>,
        /// Optional matching direction.
        direction: Option<AsofDir>,
        /// Optional tolerance interval.
        tolerance: Option<ParamOr<String>>,
        /// Shared right-side options.
        side: JoinSide,
    },
    /// Cartesian product with another dataset.
    CrossJoin {
        /// Right dataset name.
        dataset: String,
        /// Shared right-side options.
        side: JoinSide,
    },
    /// Intersection across inner pipes.
    Intersect {
        /// Source pipes (at least two).
        sources: Vec<Vec<Stage>>,
        /// Optional comparison columns.
        by: Vec<String>,
    },
    /// Set difference between two inner pipes.
    Except {
        /// Left source pipe.
        left: Vec<Stage>,
        /// Right source pipe.
        right: Vec<Stage>,
        /// Optional comparison columns.
        by: Vec<String>,
    },
    /// Union of inner pipes.
    Merge {
        /// Source pipes (non-empty).
        sources: Vec<Vec<Stage>>,
    },
    /// Conditional split across two inner pipes.
    Branch {
        /// Branch predicate expression.
        when: Expr,
        /// Pipe for matching rows.
        then_pipe: Vec<Stage>,
        /// Pipe for non-matching rows.
        else_pipe: Vec<Stage>,
    },
    /// Named pass-through tap.
    Tap {
        /// Optional tap label.
        label: Option<String>,
    },
    /// External function call.
    CallFunction {
        /// Function name.
        name: String,
        /// Named call arguments.
        args: Vec<(String, CallArg)>,
        /// Optional output column name.
        alias: Option<String>,
        /// Per-row or batch mode.
        mode: CallMode,
        /// Whether the function is marked pure.
        pure: bool,
        /// Treat `$name` strings as literals when true.
        literal_args: bool,
    },
    /// External app call.
    CallApp {
        /// App identifier.
        app_id: String,
        /// Optional app method name.
        method: Option<String>,
        /// Optional payload object.
        payload: Option<BTreeMap<String, Literal>>,
        /// Optional capability name.
        capability: Option<String>,
        /// Batch mode when true.
        batch: bool,
        /// Optional dataset name.
        dataset: Option<String>,
    },
    /// Registered algorithm call.
    Algo {
        /// Algorithm name.
        name: String,
        /// Optional parameter object.
        params: Option<BTreeMap<String, Literal>>,
    },
    /// Read query at a historical timestamp.
    AsOf {
        /// Historical moment text or parameter.
        at: ParamOr<String>,
    },
    /// Full-text search match step.
    Match {
        /// Indexed text columns.
        columns: Vec<String>,
        /// Search query text or parameter.
        query: ParamOr<String>,
        /// Optional score column alias.
        alias: Option<String>,
    },
    /// Vector or geographic proximity step.
    Near {
        /// Target column name.
        field: String,
        /// Query target.
        target: NearTarget,
        /// Optional threshold distance or score.
        within: Option<ParamOr<f64>>,
        /// Optional score column alias.
        alias: Option<String>,
    },
    /// Graph walk step.
    Walk(WalkStep),
    /// Related row expansion step.
    With {
        /// Link name.
        link: String,
        /// Optional output prefix or column alias.
        alias: Option<String>,
        /// Optional selected columns.
        select: Vec<String>,
        /// Optional filter on related rows.
        filter: Option<Condition>,
        /// Optional ordering for to-many links.
        order_by: Vec<OrderKey>,
        /// Optional limit for to-many links.
        limit: Option<ParamOr<i64>>,
    },
    /// Column assignments for writes. Kept as a list to preserve order and catch duplicates.
    Set {
        /// `(column_name, value)` assignments.
        assignments: Vec<(String, SetValue)>,
    },
    /// Bulk row input for writes.
    Rows {
        /// Inline rows or parameter.
        input: RowsInput,
    },
    /// Columns returned from a write.
    Returning {
        /// Output column names or `["*"]`.
        columns: Vec<String>,
    },
}

impl Drop for Step {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_step_pipes(self, &mut stack);
        while let Some(pipe) = stack.pop() {
            for mut stage in pipe {
                drain_step_pipes(&mut stage.step, &mut stack);
            }
        }
    }
}

fn drain_step_pipes(step: &mut Step, stack: &mut Vec<Vec<Stage>>) {
    match step {
        Step::Intersect { sources, .. } | Step::Merge { sources } => {
            stack.append(sources);
        }
        Step::Except { left, right, .. } => {
            stack.push(std::mem::take(left));
            stack.push(std::mem::take(right));
        }
        Step::Branch {
            then_pipe,
            else_pipe,
            ..
        } => {
            stack.push(std::mem::take(then_pipe));
            stack.push(std::mem::take(else_pipe));
        }
        _ => {}
    }
}

/// A plan that has passed `Plan::check`, paired with any non-fatal warnings.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedPlan {
    plan: Plan,
    warnings: Vec<Warning>,
}

impl CheckedPlan {
    pub(crate) fn new(plan: Plan, warnings: Vec<Warning>) -> Self {
        Self { plan, warnings }
    }

    /// Returns the checked plan.
    #[must_use]
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Returns any non-fatal warnings produced while checking.
    #[must_use]
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }
}
