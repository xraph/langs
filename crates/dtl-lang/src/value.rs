//! Runtime values, exact decimals, moments, errors, and comparisons for DTL.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::Pos;

static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

/// Machine-readable category of a DTL runtime error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeErrorKind {
    /// Reference to a variable that is not defined.
    UndefinedVar,
    /// Call to a function that does not exist.
    UnknownFunction,
    /// Ordering attempted on incompatible value types.
    NotComparable,
    /// Division or remainder by zero.
    DivideByZero,
    /// Numeric value exceeded representable bounds.
    Overflow,
    /// Field access on a value that has no fields.
    NoField,
    /// Index access on a value that cannot be indexed.
    NotIndexable,
    /// Invalid index type for a list.
    WrongIndex,
    /// Value had the wrong type for an operation or built-in.
    WrongType,
    /// Value was called where a function was required.
    NotAFunction,
    /// Argument failed record parameter validation.
    WrongRecord,
    /// Value had an acceptable type but invalid contents.
    BadValue,
    /// Error raised explicitly by `raise`.
    Raised,
    /// Execution exceeded the wall-clock time limit.
    LimitTime,
    /// Call nesting exceeded the depth limit.
    LimitDepth,
    /// Execution exceeded the step limit.
    LimitSteps,
    /// Execution exceeded the memory limit.
    LimitMemory,
    /// Produced string, list, or output exceeded a size limit.
    LimitSize,
    /// Caller cancelled the evaluation.
    Cancelled,
    /// Async host function was invoked from a synchronous run.
    AsyncRequired,
    /// Host policy denied entry to a function.
    Denied,
}

impl RuntimeErrorKind {
    /// Returns the lowercase wire name of this error kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        let _ = self;
        ""
    }

    /// Returns whether `try`/`catch` may intercept this error kind.
    #[must_use]
    pub const fn is_catchable(self) -> bool {
        let _ = self;
        false
    }
}

/// Error produced while running or formatting DTL values.
#[derive(Clone, PartialEq, Eq)]
pub struct RuntimeError {
    /// Error category.
    pub kind: RuntimeErrorKind,
    /// Source position associated with the error.
    pub pos: Pos,
    /// Human-readable diagnostic message.
    pub message: String,
    /// When true, `try`/`catch` cannot intercept this error.
    pub is_final: bool,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (line {}, column {})",
            self.kind.name(),
            self.message,
            self.pos.line,
            self.pos.column
        )
    }
}

impl fmt::Debug for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for RuntimeError {}

pub(crate) fn err_at(kind: RuntimeErrorKind, message: &str) -> RuntimeError {
    RuntimeError {
        kind,
        pos: Pos {
            line: 1,
            column: 1,
            offset: 0,
        },
        message: message.to_owned(),
        is_final: false,
    }
}

/// Fixed-scale base-10 decimal (`unscaled * 10^-scale`) with at most 38 digits and scale 38.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DtlDecimal {
    unscaled: i128,
    scale: u8,
}

impl DtlDecimal {
    /// Maximum number of decimal digits allowed in `unscaled`.
    pub const MAX_DIGITS: u8 = 38;
    /// Maximum fractional scale allowed.
    pub const MAX_SCALE: u8 = 38;

    /// Constructs a validated decimal value.
    pub fn new(_unscaled: i128, _scale: u8) -> Result<Self, RuntimeError> {
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Parses a plain decimal string without exponents, underscores, or whitespace.
    pub fn parse(_text: &str) -> Result<Self, RuntimeError> {
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Converts a signed 64-bit integer into a scale-0 decimal.
    #[must_use]
    pub const fn from_i64(_n: i64) -> Self {
        Self {
            unscaled: 0,
            scale: 0,
        }
    }

    /// Returns the signed unscaled integer coefficient.
    #[must_use]
    pub const fn unscaled(self) -> i128 {
        self.unscaled
    }

    /// Returns the base-10 fractional scale.
    #[must_use]
    pub const fn scale(self) -> u8 {
        self.scale
    }

    /// Negates this decimal while preserving its scale.
    pub fn checked_neg(self) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Adds two decimals, rescaling to `max(self.scale, rhs.scale)`.
    pub fn checked_add(self, _rhs: Self) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Subtracts `rhs` from `self`, rescaling to `max(self.scale, rhs.scale)`.
    pub fn checked_sub(self, _rhs: Self) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Multiplies two decimals with `scale = self.scale + rhs.scale`.
    pub fn checked_mul(self, _rhs: Self) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Divides `self` by `rhs` at `div_scale`, rounding half away from zero.
    pub fn checked_div(self, _rhs: Self, _div_scale: u8) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }

    /// Computes the exact remainder at `max(self.scale, rhs.scale)`.
    pub fn checked_rem(self, _rhs: Self) -> Result<Self, RuntimeError> {
        let _ = self;
        Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
    }
}

/// Instant in UTC paired with a display offset and optional zone label.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DateTimeValue {
    /// Seconds since the Unix epoch in UTC.
    pub epoch_secs: i64,
    /// Nanosecond component within the second (`0..1_000_000_000`).
    pub nanos: u32,
    /// Display offset from UTC in seconds (`-86_399..=86_399`).
    pub offset_secs: i32,
    /// Optional zone name; `None` or `Some("")` repeats the bare offset.
    pub zone: Option<Arc<str>>,
}

/// Opaque handle identifying a closure bound within one evaluation run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FunctionRef {
    run_id: u64,
    index: u32,
    generation: u32,
}

impl FunctionRef {
    /// Allocates a function reference tagged with a fresh monotonic run id starting at 1.
    #[must_use]
    pub fn allocate(index: u32, generation: u32) -> Self {
        Self {
            run_id: next_run_id(),
            index,
            generation,
        }
    }

    /// Returns the arena slot index of this function handle.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }
}

pub(crate) fn next_run_id() -> u64 {
    NEXT_RUN_ID.fetch_add(1, AtomicOrdering::Relaxed)
}

/// Static cause attached to an unknown fact in access-rule evaluation mode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnknownReason(pub Arc<str>);

/// Immutable DTL runtime value with `O(1)` cloning via `Arc`.
#[derive(Clone)]
pub enum Value {
    /// Empty `null` value.
    Null,
    /// Boolean value.
    Bool(bool),
    /// Signed 64-bit integer value.
    Int(i64),
    /// IEEE 754 binary64 floating-point value.
    Float(f64),
    /// Fixed-scale base-10 decimal value.
    Decimal(DtlDecimal),
    /// Immutable UTF-8 text value.
    String(Arc<str>),
    /// Immutable list of values.
    Array(Arc<[Value]>),
    /// Immutable object mapping sorted UTF-8 keys to values.
    Object(Arc<BTreeMap<Arc<str>, Value>>),
    /// Timestamp with display offset and optional zone name.
    DateTime(DateTimeValue),
    /// Opaque closure reference.
    Function(FunctionRef),
    /// Unknown fact used in three-valued access-rule evaluation.
    Unknown(UnknownReason),
}

impl PartialEq for Value {
    fn eq(&self, _other: &Self) -> bool {
        let _ = self;
        false
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _ = self;
        f.write_str("Value")
    }
}

impl Value {
    /// Returns the DTL type name, or `None` for `Value::Unknown`.
    #[must_use]
    pub fn type_name(&self) -> Option<&'static str> {
        let _ = self;
        None
    }

    /// Returns whether this value counts as true in standard DTL evaluation.
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        let _ = self;
        false
    }
}

/// Three-valued result of an access-rule evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriBool {
    /// Rule evaluated to true.
    Yes,
    /// Rule evaluated to false or null.
    No,
    /// Rule depended on unknown facts or a limit.
    Unknown(Vec<UnknownReason>),
}

/// Three-valued equality result for access-rule mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EqAccess {
    /// Values are definitely equal.
    Yes,
    /// Values are definitely not equal.
    No,
    /// Equality depends on one or more unknown facts.
    Unknown(Vec<UnknownReason>),
}

/// Iterative DTL equality (`==`), distinct from structural `PartialEq`.
#[must_use]
pub fn dtl_eq(_a: &Value, _b: &Value) -> bool {
    false
}

/// Budget-checked iterative DTL equality (`==`).
pub fn dtl_eq_with_budget(
    _a: &Value,
    _b: &Value,
    _step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<bool, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Iterative access-mode DTL equality (`==`).
#[must_use]
pub fn dtl_eq_access(_a: &Value, _b: &Value) -> EqAccess {
    EqAccess::No
}

/// Budget-checked iterative access-mode DTL equality (`==`).
pub fn dtl_eq_access_with_budget(
    _a: &Value,
    _b: &Value,
    _step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<EqAccess, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Exact ordering for numbers, texts, and moments; `None` for `NaN` or incomparable types.
#[must_use]
pub fn dtl_cmp(_a: &Value, _b: &Value) -> Option<Ordering> {
    None
}

/// Access-mode ordering returning deduplicated first-seen unknown reasons on any `Unknown`.
pub fn dtl_cmp_access(_a: &Value, _b: &Value) -> Result<Option<Ordering>, Vec<UnknownReason>> {
    Ok(None)
}

/// Budget-checked access-mode ordering returning deduplicated first-seen unknown reasons.
pub fn dtl_cmp_access_with_budget(
    _a: &Value,
    _b: &Value,
    _step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<Result<Option<Ordering>, Vec<UnknownReason>>, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Budget-checked iterative scan returning deduplicated first-seen unknown reasons.
pub fn scan_unknown_with_budget(
    _value: &Value,
    _step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<Vec<UnknownReason>, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Total preorder used by `sort`, `sort_by`, `min`, `max`, and `mode`.
#[must_use]
pub fn dtl_sort_cmp(_a: &Value, _b: &Value) -> Ordering {
    Ordering::Equal
}
