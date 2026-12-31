//! Error types, warning types, and source locations for DQL plans.

use std::error::Error;
use std::fmt;

/// Character-counted 1-based position in DQL text, plus byte offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// 1-based line number.
    pub line: u32,
    /// 1-based column number in characters.
    pub column: u32,
    /// Span length in characters.
    pub length: u32,
    /// 0-based byte offset.
    pub offset: usize,
}

/// Where an error or warning points: text span or RFC 6901 JSON pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Position in DQL text.
    Text(Span),
    /// RFC 6901 JSON pointer in a document.
    Pointer(String),
}

/// Machine-readable error kinds from `spec/dql.md#7-errors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Unexpected token or leftover text (`LK101`).
    Unexpected,
    /// Missing syntax piece (`LK102`).
    Missing,
    /// Query does not start with a source or write (`LK103`).
    MissingSource,
    /// Unclosed text literal or expression (`LK104`).
    OpenText,
    /// Invalid escape sequence (`LK105`).
    BadEscape,
    /// Invalid number literal (`LK106`).
    BadNumber,
    /// Invalid JSON or YAML document (`LK107`).
    BadDocument,
    /// Unknown step name (`LK108`).
    UnknownStep,
    /// Unknown operator (`LK109`).
    UnknownOperator,
    /// Unknown keyword value (`LK110`).
    UnknownWord,
    /// Bare word used in `set` (`LK111`).
    BareWord,
    /// Nesting limit exceeded (`LK112`).
    TooDeep,
    /// Source exceeds size limit (`LK113`).
    SourceTooLong,
    /// Missing, conflicting, or invalid shape (`LK114`).
    BadShape,
    /// Right type but unusable value (`LK115`).
    BadValue,
    /// Step in an illegal position (`LK116`).
    WrongPlace,
    /// Table does not exist (`LK117`).
    UnknownTable,
    /// Column does not exist (`LK118`).
    UnknownColumn,
    /// Ambiguous column reference (`LK119`).
    AmbiguousColumn,
    /// `from` names no earlier stage (`LK120`).
    UnknownStage,
    /// Unknown aggregate or window function (`LK121`).
    UnknownFunction,
    /// Unknown function, app, or algorithm service (`LK122`).
    UnknownService,
    /// Unknown link (`LK123`).
    UnknownLink,
    /// Duplicate name (`LK124`).
    NameTaken,
    /// Incompatible types (`LK125`).
    TypeMismatch,
    /// Invalid DTL expression (`LK126`).
    BadExpression,
    /// Circular formula dependency (`LK127`).
    Circular,
    /// Columns cannot be known statically (`LK128`).
    KeysNeeded,
    /// Walk requires `to` (`LK129`).
    WalkNeedsTo,
    /// Required index is missing (`LK130`).
    NeedsIndex,
    /// Required plugin is missing (`LK131`).
    MissingPlugin,
    /// Feature not supported by host (`LK132`).
    NotSupported,
    /// Operation not allowed in this context (`LK133`).
    NotAllowedHere,
    /// Parameter value not provided (`LK140`).
    MissingParameter,
    /// Parameter value has wrong type (`LK141`).
    ParameterType,
    /// Parameter value is empty in a write (`LK142`).
    EmptyParameter,
    /// Parameter used in disallowed write slot (`LK178`).
    ParameterNotHere,
    /// Expression failed on a row (`LK150`).
    RowError,
    /// Cast failed (`LK151`).
    CastFailed,
    /// Invalid timestamp (`LK152`).
    BadTime,
    /// Assertion failed (`LK153`).
    AssertFailed,
    /// Histogram has no numeric range (`LK154`).
    NoRange,
    /// Numeric overflow (`LK155`).
    Overflow,
    /// External host call failed (`LK156`).
    HostFailed,
    /// Requested history is unavailable (`LK157`).
    HistoryGone,
    /// Row count exceeds limit (`LK158`).
    TooManyRows,
    /// Query time limit exceeded (`LK159`).
    LimitTime,
    /// Query memory limit exceeded (`LK160`).
    LimitMemory,
    /// Query size or step limit exceeded (`LK161`).
    LimitSize,
    /// Walk or search budget exceeded (`LK162`).
    LimitBudget,
    /// Query cancelled (`LK163`).
    Cancelled,
    /// Write lacks required filter (`LK170`).
    NeedsFilter,
    /// Saved query is read-only (`LK171`).
    ReadOnly,
    /// Access denied (`LK172`).
    NotAllowed,
    /// Upsert `on` columns are not unique (`LK173`).
    NotAUnique,
    /// Unique constraint violated (`LK174`).
    NotUnique,
    /// Required value is missing (`LK175`).
    ValueNeeded,
    /// Column cannot be set (`LK176`).
    NotSettable,
    /// Walk ended in wrong table (`LK177`).
    WrongTable,
}

impl ErrorKind {
    /// Returns the `(snake_case name, LK code)` pair for this error kind.
    const fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::Unexpected => ("unexpected", "LK101"),
            Self::Missing => ("missing", "LK102"),
            Self::MissingSource => ("missing_source", "LK103"),
            Self::OpenText => ("open_text", "LK104"),
            Self::BadEscape => ("bad_escape", "LK105"),
            Self::BadNumber => ("bad_number", "LK106"),
            Self::BadDocument => ("bad_document", "LK107"),
            Self::UnknownStep => ("unknown_step", "LK108"),
            Self::UnknownOperator => ("unknown_operator", "LK109"),
            Self::UnknownWord => ("unknown_word", "LK110"),
            Self::BareWord => ("bare_word", "LK111"),
            Self::TooDeep => ("too_deep", "LK112"),
            Self::SourceTooLong => ("source_too_long", "LK113"),
            Self::BadShape => ("bad_shape", "LK114"),
            Self::BadValue => ("bad_value", "LK115"),
            Self::WrongPlace => ("wrong_place", "LK116"),
            Self::UnknownTable => ("unknown_table", "LK117"),
            Self::UnknownColumn => ("unknown_column", "LK118"),
            Self::AmbiguousColumn => ("ambiguous_column", "LK119"),
            Self::UnknownStage => ("unknown_stage", "LK120"),
            Self::UnknownFunction => ("unknown_function", "LK121"),
            Self::UnknownService => ("unknown_service", "LK122"),
            Self::UnknownLink => ("unknown_link", "LK123"),
            Self::NameTaken => ("name_taken", "LK124"),
            Self::TypeMismatch => ("type_mismatch", "LK125"),
            Self::BadExpression => ("bad_expression", "LK126"),
            Self::Circular => ("circular", "LK127"),
            Self::KeysNeeded => ("keys_needed", "LK128"),
            Self::WalkNeedsTo => ("walk_needs_to", "LK129"),
            Self::NeedsIndex => ("needs_index", "LK130"),
            Self::MissingPlugin => ("missing_plugin", "LK131"),
            Self::NotSupported => ("not_supported", "LK132"),
            Self::NotAllowedHere => ("not_allowed_here", "LK133"),
            Self::MissingParameter => ("missing_parameter", "LK140"),
            Self::ParameterType => ("parameter_type", "LK141"),
            Self::EmptyParameter => ("empty_parameter", "LK142"),
            Self::ParameterNotHere => ("parameter_not_here", "LK178"),
            Self::RowError => ("row_error", "LK150"),
            Self::CastFailed => ("cast_failed", "LK151"),
            Self::BadTime => ("bad_time", "LK152"),
            Self::AssertFailed => ("assert_failed", "LK153"),
            Self::NoRange => ("no_range", "LK154"),
            Self::Overflow => ("overflow", "LK155"),
            Self::HostFailed => ("host_failed", "LK156"),
            Self::HistoryGone => ("history_gone", "LK157"),
            Self::TooManyRows => ("too_many_rows", "LK158"),
            Self::LimitTime => ("limit_time", "LK159"),
            Self::LimitMemory => ("limit_memory", "LK160"),
            Self::LimitSize => ("limit_size", "LK161"),
            Self::LimitBudget => ("limit_budget", "LK162"),
            Self::Cancelled => ("cancelled", "LK163"),
            Self::NeedsFilter => ("needs_filter", "LK170"),
            Self::ReadOnly => ("read_only", "LK171"),
            Self::NotAllowed => ("not_allowed", "LK172"),
            Self::NotAUnique => ("not_a_unique", "LK173"),
            Self::NotUnique => ("not_unique", "LK174"),
            Self::ValueNeeded => ("value_needed", "LK175"),
            Self::NotSettable => ("not_settable", "LK176"),
            Self::WrongTable => ("wrong_table", "LK177"),
        }
    }

    /// Returns the exact `snake_case` name from `spec/dql.md`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.meta().0
    }

    /// Returns the `LK` error code from `spec/dql.md`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        self.meta().1
    }
}

/// A structured DQL error whose `Display` and `Debug` omit data values.
#[derive(Clone, PartialEq, Eq)]
pub struct DqlError {
    /// Error classification.
    pub kind: ErrorKind,
    /// Location of the error, if known.
    pub at: Option<Place>,
    /// 0-based step index, if applicable.
    pub step: Option<usize>,
    /// Stage `id`, if applicable.
    pub step_id: Option<String>,
    /// 0-based row number for runtime errors.
    pub row: Option<u64>,
    /// Human-readable message without data values.
    pub message: String,
    /// Optional fix suggestion.
    pub suggestion: Option<String>,
    /// Optional DTL error kind name.
    pub dtl: Option<String>,
}

impl fmt::Display for DqlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.kind.code(), self.message)
    }
}

impl fmt::Debug for DqlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for DqlError {}

/// Machine-readable warning kinds from `spec/dql.md#7-errors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WarningKind {
    /// Unknown key in a document.
    UnknownKey,
    /// Declared parameter is unused.
    UnusedParameter,
    /// Bare word matches a table column.
    BareWordIsColumn,
    /// Condition compares directly with `null`.
    ComparedWithNull,
    /// Negated test may exclude empty values.
    MayLeaveOutEmpties,
    /// Existing column is replaced.
    ColumnReplaced,
    /// Lookup matched multiple rows.
    SeveralMatches,
    /// `groupBy` is not used by a following `aggregate`.
    GroupbyUnused,
    /// Comment hides subsequent steps.
    CommentHidesSteps,
}

impl WarningKind {
    /// Returns the exact `snake_case` name from `spec/dql.md`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::UnknownKey => "unknown_key",
            Self::UnusedParameter => "unused_parameter",
            Self::BareWordIsColumn => "bare_word_is_column",
            Self::ComparedWithNull => "compared_with_null",
            Self::MayLeaveOutEmpties => "may_leave_out_empties",
            Self::ColumnReplaced => "column_replaced",
            Self::SeveralMatches => "several_matches",
            Self::GroupbyUnused => "groupby_unused",
            Self::CommentHidesSteps => "comment_hides_steps",
        }
    }
}

/// A non-fatal warning produced while checking a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// Warning classification.
    pub kind: WarningKind,
    /// Location of the warning, if known.
    pub at: Option<Place>,
    /// 0-based step index, if applicable.
    pub step: Option<usize>,
    /// Human-readable warning message.
    pub message: String,
}
