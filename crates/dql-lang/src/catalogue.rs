//! Static step catalogue and lookup helpers.

/// One variant per step in the same order as `Step`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepKind {
    /// `filter` step.
    Filter,
    /// `project` step.
    Project,
    /// `rename` step.
    Rename,
    /// `drop` step.
    Drop,
    /// `compute` step.
    Compute,
    /// `sheet` step.
    Sheet,
    /// `transform` step.
    Transform,
    /// `cast` step.
    Cast,
    /// `dropNulls` step.
    DropNulls,
    /// `fillNulls` step.
    FillNulls,
    /// `flatten` step.
    Flatten,
    /// `unnestObject` step.
    UnnestObject,
    /// `nest` step.
    Nest,
    /// `pivot` step.
    Pivot,
    /// `unpivot` step.
    Unpivot,
    /// `distinct` step.
    Distinct,
    /// `dedupe` step.
    Dedupe,
    /// `sample` step.
    Sample,
    /// `assert` step.
    Assert,
    /// `timeBucket` step.
    TimeBucket,
    /// `gapfill` step.
    Gapfill,
    /// `sort` step.
    Sort,
    /// `limit` step.
    Limit,
    /// `skip` step.
    Skip,
    /// `topPerGroup` step.
    TopPerGroup,
    /// `groupBy` step.
    GroupBy,
    /// `aggregate` step.
    Aggregate,
    /// `histogram` step.
    Histogram,
    /// `window` step.
    Window,
    /// `lookup` step.
    Lookup,
    /// `join` step.
    Join,
    /// `asofJoin` step.
    AsofJoin,
    /// `crossJoin` step.
    CrossJoin,
    /// `intersect` step.
    Intersect,
    /// `except` step.
    Except,
    /// `merge` step.
    Merge,
    /// `branch` step.
    Branch,
    /// `tap` step.
    Tap,
    /// `callFunction` step.
    CallFunction,
    /// `callApp` step.
    CallApp,
    /// `algo` step.
    Algo,
    /// `asOf` step.
    AsOf,
    /// `match` step.
    Match,
    /// `near` step.
    Near,
    /// `walk` step.
    Walk,
    /// `with` step.
    With,
    /// `set` step.
    Set,
    /// `rows` step.
    Rows,
    /// `returning` step.
    Returning,
}

/// Static metadata for a step kind in the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "step catalogue flags specified by the brief"
)]
pub struct StepInfo {
    /// Step kind enum variant.
    pub kind: StepKind,
    /// Canonical document `op` spelling.
    pub op: &'static str,
    /// Accepted text words and legacy aliases.
    pub aliases: &'static [&'static str],
    /// Whether the step streams rows incrementally.
    pub streams: bool,
    /// Whether the step calls external code or services.
    pub calls_out: bool,
    /// Whether the step requires Lotaki host indexes or schema.
    pub lotaki_only: bool,
    /// Whether the step is valid only in write queries.
    pub write_only: bool,
}

const CATALOGUE: [StepInfo; 49] = [
    StepInfo {
        kind: StepKind::Filter,
        op: "filter",
        aliases: &["where"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Project,
        op: "project",
        aliases: &["select"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Rename,
        op: "rename",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Drop,
        op: "drop",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Compute,
        op: "compute",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Sheet,
        op: "sheet",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Transform,
        op: "transform",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Cast,
        op: "cast",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::DropNulls,
        op: "dropNulls",
        aliases: &["drop_nulls"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::FillNulls,
        op: "fillNulls",
        aliases: &["fill_nulls"],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Flatten,
        op: "flatten",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::UnnestObject,
        op: "unnestObject",
        aliases: &["unnest_object"],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Nest,
        op: "nest",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Pivot,
        op: "pivot",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Unpivot,
        op: "unpivot",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Distinct,
        op: "distinct",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Dedupe,
        op: "dedupe",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Sample,
        op: "sample",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Assert,
        op: "assert",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::TimeBucket,
        op: "timeBucket",
        aliases: &["time_bucket"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Gapfill,
        op: "gapfill",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Sort,
        op: "sort",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Limit,
        op: "limit",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Skip,
        op: "skip",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::TopPerGroup,
        op: "topPerGroup",
        aliases: &["top_per_group"],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::GroupBy,
        op: "groupBy",
        aliases: &["group_by"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Aggregate,
        op: "aggregate",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Histogram,
        op: "histogram",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Window,
        op: "window",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Lookup,
        op: "lookup",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Join,
        op: "join",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::AsofJoin,
        op: "asofJoin",
        aliases: &["asof_join"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::CrossJoin,
        op: "crossJoin",
        aliases: &["cross_join"],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Intersect,
        op: "intersect",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Except,
        op: "except",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Merge,
        op: "merge",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Branch,
        op: "branch",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Tap,
        op: "tap",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::CallFunction,
        op: "callFunction",
        aliases: &["call_function"],
        streams: true,
        calls_out: true,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::CallApp,
        op: "callApp",
        aliases: &["call_app"],
        streams: false,
        calls_out: true,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Algo,
        op: "algo",
        aliases: &[],
        streams: false,
        calls_out: true,
        lotaki_only: false,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::AsOf,
        op: "asOf",
        aliases: &["as_of"],
        streams: true,
        calls_out: false,
        lotaki_only: true,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Match,
        op: "match",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: true,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Near,
        op: "near",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: true,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Walk,
        op: "walk",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: true,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::With,
        op: "with",
        aliases: &[],
        streams: true,
        calls_out: false,
        lotaki_only: true,
        write_only: false,
    },
    StepInfo {
        kind: StepKind::Set,
        op: "set",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: true,
    },
    StepInfo {
        kind: StepKind::Rows,
        op: "rows",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: true,
    },
    StepInfo {
        kind: StepKind::Returning,
        op: "returning",
        aliases: &[],
        streams: false,
        calls_out: false,
        lotaki_only: false,
        write_only: true,
    },
];

impl StepKind {
    /// Looks up a step kind by canonical document `op` name.
    #[must_use]
    pub fn from_op(op: &str) -> Option<StepKind> {
        CATALOGUE
            .iter()
            .find(|item| item.op == op)
            .map(|item| item.kind)
    }

    /// Looks up a step kind by DQL text word or Go `snake_case` alias.
    #[must_use]
    pub fn from_text_word(word: &str) -> Option<StepKind> {
        CATALOGUE
            .iter()
            .find(|item| item.op == word || item.aliases.contains(&word))
            .map(|item| item.kind)
    }
}

/// Returns the static catalogue of all 49 steps in canonical order.
#[must_use]
pub fn catalogue() -> &'static [StepInfo] {
    &CATALOGUE
}
