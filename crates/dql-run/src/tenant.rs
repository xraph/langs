//! Validated tenant scope and character guards for `dql-run`.

use std::fmt;

use dql_lang::{DqlError, ErrorKind};

/// Maximum UTF-8 byte length accepted by [`TenantScope::new`].
pub const MAX_TENANT_ID_BYTES: usize = 256;

/// Cooperative cancellation predicate matching `dtl-lang`.
pub type CancelFn<'a> = &'a (dyn Fn() -> bool + Sync);

/// Validated, non-empty, immutable tenant scope.
///
/// Intentionally omits `Display`, `Default`, `From`, `TryFrom`, public fields,
/// and mutators so callers cannot bypass validation.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TenantScope {
    id: String,
}

impl fmt::Debug for TenantScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TenantScope(<stub>)")
    }
}

impl TenantScope {
    /// Validates and constructs an immutable tenant scope.
    #[allow(
        clippy::result_large_err,
        reason = "public API specified by brief 2.10 returns DqlError directly"
    )]
    pub fn new(_id: &str) -> Result<Self, DqlError> {
        Err(stub_error())
    }

    /// Returns the validated tenant identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.id
    }
}

/// Validates an optional tenant identifier string before touching any data source.
#[allow(
    clippy::result_large_err,
    reason = "public API specified by brief 2.10 returns DqlError directly"
)]
pub fn require_tenant(_tenant: Option<&str>) -> Result<TenantScope, DqlError> {
    Err(stub_error())
}

/// Refuses `None` when a caller passes an optional [`TenantScope`].
#[allow(
    clippy::result_large_err,
    reason = "public API specified by brief 2.10 returns DqlError directly"
)]
pub fn require_scope(_tenant: Option<TenantScope>) -> Result<TenantScope, DqlError> {
    Err(stub_error())
}

/// Returns whether `ch` is a Unicode control, format, line/paragraph separator,
/// blank filler, or variation-selector code point forbidden in identifiers and
/// treated as invisible in blankness checks.
#[must_use]
pub fn is_invisible_or_control(_ch: char) -> bool {
    false
}

/// Returns whether every character in `s` is whitespace or invisible/control.
#[must_use]
pub fn is_blank_or_invisible(_s: &str) -> bool {
    false
}

/// Returns whether `s` contains any character matched by [`is_invisible_or_control`].
#[must_use]
pub fn has_forbidden_id_char(_s: &str) -> bool {
    false
}

fn stub_error() -> DqlError {
    DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: String::from("dql-run stub"),
        suggestion: None,
        dtl: None,
    }
}
