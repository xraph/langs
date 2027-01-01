//! Validated tenant scope and character guards for `dql-run`.

use std::fmt;

use dql_lang::{DqlError, ErrorKind, Place};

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
        f.write_str("TenantScope(<redacted>)")
    }
}

impl TenantScope {
    /// Validates and constructs an immutable tenant scope.
    #[allow(
        clippy::result_large_err,
        reason = "public API specified by brief 2.10 returns DqlError directly"
    )]
    pub fn new(id: &str) -> Result<Self, DqlError> {
        if id.is_empty()
            || id.len() > MAX_TENANT_ID_BYTES
            || id.trim() != id
            || has_forbidden_id_char(id)
        {
            return Err(invalid_tenant_error());
        }
        Ok(Self {
            id: String::from(id),
        })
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
pub fn require_tenant(tenant: Option<&str>) -> Result<TenantScope, DqlError> {
    let Some(id) = tenant else {
        return Err(invalid_tenant_error());
    };
    TenantScope::new(id)
}

/// Refuses `None` when a caller passes an optional [`TenantScope`].
#[allow(
    clippy::result_large_err,
    reason = "public API specified by brief 2.10 returns DqlError directly"
)]
pub fn require_scope(tenant: Option<TenantScope>) -> Result<TenantScope, DqlError> {
    tenant.ok_or_else(invalid_tenant_error)
}

/// Returns whether `ch` is a Unicode control, format, line/paragraph separator,
/// blank filler, or variation-selector code point forbidden in identifiers and
/// treated as invisible in blankness checks.
#[must_use]
pub fn is_invisible_or_control(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{1343F}'
                | '\u{13441}'..='\u{13442}'
                | '\u{16FE4}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0001}'
                | '\u{E0020}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

/// Returns whether every character in `s` is whitespace or invisible/control.
#[must_use]
pub fn is_blank_or_invisible(s: &str) -> bool {
    s.chars()
        .all(|ch| ch.is_whitespace() || is_invisible_or_control(ch))
}

/// Returns whether `s` contains any character matched by [`is_invisible_or_control`].
#[must_use]
pub fn has_forbidden_id_char(s: &str) -> bool {
    s.chars().any(is_invisible_or_control)
}

fn invalid_tenant_error() -> DqlError {
    static_error(ErrorKind::NotAllowed, "tenant scope is missing or invalid")
}

pub(crate) fn static_error(kind: ErrorKind, message: &'static str) -> DqlError {
    static_error_at(kind, message, None)
}

pub(crate) fn static_error_at(
    kind: ErrorKind,
    message: &'static str,
    at: Option<Place>,
) -> DqlError {
    DqlError {
        kind,
        at,
        step: None,
        step_id: None,
        row: None,
        message: String::from(message),
        suggestion: None,
        dtl: None,
    }
}
