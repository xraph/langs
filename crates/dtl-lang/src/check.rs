//! Static checking pass for standalone DTL expressions, files, and schema-typed expressions.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use crate::types::{DataDep, DtlType, Stability, UseSite};
use crate::{File, Pos, Standalone};

/// One column passed to [`check_with_schema`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    /// Column name available to the expression.
    pub name: String,
    /// Declared column type.
    pub ty: DtlType,
}

/// Host-provided metadata for one non-built-in function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostFunctionSpec {
    /// Registered function name (short or namespace-qualified).
    pub name: String,
    /// Minimum required argument count.
    pub min_args: usize,
    /// Maximum allowed argument count, or `None` for variadic functions.
    pub max_args: Option<usize>,
    /// Declared parameter types for schema-mode checking.
    pub takes: Vec<DtlType>,
    /// Declared return type.
    pub returns: DtlType,
    /// Stability classification of the function.
    pub stability: Stability,
    /// Whether calling this function reaches an outside service.
    pub outside_service: bool,
}

/// Options controlling standalone and schema-mode checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckOptions {
    /// Maximum expression depth; defaults to `256` when `0`.
    pub max_depth: usize,
    /// Enables Lotaki's empty-list total rule (`avg([])` gives `float?`, `sum([])` gives `float`).
    pub empty_totals_null: bool,
    /// Metadata for host-registered functions.
    pub host_functions: Vec<HostFunctionSpec>,
    /// Named DTL helper files checked transitively for `query`, clock/random, and outside calls.
    pub helper_files: BTreeMap<String, File>,
}

/// Machine-readable check and save error kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckErrorKind {
    /// Expression depth or flat binary chain exceeded the limit.
    TooDeep,
    /// Reference to a name that is not in scope.
    UndefinedVar,
    /// Call to a function that does not exist in scope.
    UnknownFunction,
    /// Too few or too many arguments passed to a function.
    WrongArity,
    /// Known operand or argument types are incompatible.
    TypeMismatch,
    /// Name declared more than once in the same scope.
    DuplicateVariable,
    /// `match` expression lacks a `_` catch-all arm.
    MatchNotExhaustive,
    /// Call to a removed built-in function.
    DeprecatedBuiltin,
    /// Nullable value used where empty values must be handled first.
    MayBeEmpty,
    /// `query` or outside service call used in a disallowed site.
    NotAllowedHere,
    /// Clock or random function used in a site that requires stability.
    NotStable,
    /// Non-boolean value used where a boolean condition is required.
    NotACondition,
}

impl CheckErrorKind {
    /// Returns the lowercase wire name of this error kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TooDeep => "too_deep",
            Self::UndefinedVar => "undefined_var",
            Self::UnknownFunction => "unknown_function",
            Self::WrongArity => "wrong_arity",
            Self::TypeMismatch => "type_mismatch",
            Self::DuplicateVariable => "duplicate_variable",
            Self::MatchNotExhaustive => "match_not_exhaustive",
            Self::DeprecatedBuiltin => "deprecated_builtin",
            Self::MayBeEmpty => "may_be_empty",
            Self::NotAllowedHere => "not_allowed_here",
            Self::NotStable => "not_stable",
            Self::NotACondition => "not_a_condition",
        }
    }
}

/// Stage that reported a [`CheckError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckStage {
    /// Standalone check stage.
    Check,
    /// Schema-mode save stage.
    Save,
}

/// Error returned when a DTL expression or file fails static checking.
#[derive(Clone, PartialEq, Eq)]
pub struct CheckError {
    /// Stage that emitted the error.
    pub stage: CheckStage,
    /// Machine-readable error category.
    pub kind: CheckErrorKind,
    /// Source location of the error.
    pub pos: Pos,
    /// Human-readable description of the error.
    pub message: String,
    /// Optional deterministic suggestion such as a nearby name.
    pub suggestion: Option<String>,
}

impl fmt::Display for CheckError {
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

impl fmt::Debug for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for CheckError {}

/// A free variable name referenced by a checked standalone expression.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FreeName {
    /// Identifier text (including leading `$` for parameters).
    pub name: String,
    /// Whether this name is a `$param` reference.
    pub is_param: bool,
}

/// Summary returned after checking a standalone expression or file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedInfo {
    /// Inferred result type.
    pub ty: DtlType,
    /// Highest stability mark observed (`Stable` < `Clock` < `Random`).
    pub stability: Stability,
    /// Whether the expression directly or transitively calls `dataset::query`.
    pub uses_query: bool,
    /// Whether the expression directly or transitively calls an outside service.
    pub uses_outside_service: bool,
    /// External data table dependencies recorded for index rebuild versioning.
    pub data_deps: BTreeSet<DataDep>,
    /// Sorted free names (`global` excluded; `$param` entries marked `is_param: true`).
    pub free: Vec<FreeName>,
    /// Sorted canonical names of every called function (`dataset::query` included).
    pub used_functions: BTreeSet<String>,
    /// Inferred types indexed by `ExprId`.
    pub expr_types: Vec<DtlType>,
}

fn stub_error(stage: CheckStage) -> CheckError {
    CheckError {
        stage,
        kind: CheckErrorKind::DeprecatedBuiltin,
        pos: Pos {
            line: 0,
            column: 0,
            offset: 0,
        },
        message: "check pass not implemented".to_owned(),
        suggestion: None,
    }
}

/// Checks a standalone expression with no column list (`stage: Check`).
pub fn check_standalone(
    _expr: &Standalone,
    _opts: &CheckOptions,
) -> Result<CheckedInfo, CheckError> {
    Err(stub_error(CheckStage::Check))
}

/// Checks a named-function file with no column list (`stage: Check`).
pub fn check_file(_file: &File, _opts: &CheckOptions) -> Result<CheckedInfo, CheckError> {
    Err(stub_error(CheckStage::Check))
}

/// Checks a standalone expression against any caller-supplied column list and [`UseSite`] (`stage: Save`).
pub fn check_with_schema(
    _expr: &Standalone,
    _columns: &[ColumnSpec],
    _site: UseSite,
    _opts: &CheckOptions,
) -> Result<CheckedInfo, CheckError> {
    Err(stub_error(CheckStage::Save))
}
