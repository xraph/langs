//! Identifier validation, quoting, ASCII-lowercased alias allocation, and placeholder allocation.

use std::collections::BTreeSet;

use dql_lang::DqlError;

use crate::types::{Dialect, PushdownReason, SqlBind, SqlParam, bad_value_error};

/// Failure when validating a query/plan identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanIdentError {
    /// Identifier is empty (`""`).
    Empty,
    /// Identifier contains a NUL byte (`'\0'`).
    ContainsNul,
    /// Identifier UTF-8 byte length exceeds `max_ident_bytes`.
    TooLong,
}

impl PlanIdentError {
    /// Converts `Empty` or `ContainsNul` into `ErrorKind::BadValue` (`LK115`), or
    /// `TooLong` into `ErrorKind::BadValue` when a caller chooses to reject it.
    #[must_use]
    pub fn into_dql_error(self) -> DqlError {
        let message = match self {
            Self::Empty => "identifier must not be empty",
            Self::ContainsNul => "identifier must not contain NUL byte",
            Self::TooLong => "identifier exceeds maximum byte length",
        };
        bad_value_error(message)
    }
}

/// Validates a schema or configuration identifier (`tables` key, `tenant_column`,
/// column name, or `stable_order` entry).
///
/// Rejects empty strings, `'\0'`, and UTF-8 byte length exceeding `max_ident_bytes`
/// (when `max_ident_bytes > 0`) with `ErrorKind::BadValue` (`LK115`).
#[allow(
    clippy::result_large_err,
    reason = "matches dql-sql public DqlError contract"
)]
pub fn validate_schema_ident(name: &str, max_ident_bytes: usize) -> Result<(), DqlError> {
    validate_plan_ident(name, max_ident_bytes).map_err(PlanIdentError::into_dql_error)
}

/// Validates a query or plan identifier.
///
/// Empty strings return `PlanIdentError::Empty`, strings containing `'\0'` return
/// `PlanIdentError::ContainsNul`, and UTF-8 byte lengths exceeding `max_ident_bytes`
/// (when `max_ident_bytes > 0`) return `PlanIdentError::TooLong`.
pub fn validate_plan_ident(name: &str, max_ident_bytes: usize) -> Result<(), PlanIdentError> {
    if name.is_empty() {
        Err(PlanIdentError::Empty)
    } else if name.contains('\0') {
        Err(PlanIdentError::ContainsNul)
    } else if max_ident_bytes > 0 && name.len() > max_ident_bytes {
        Err(PlanIdentError::TooLong)
    } else {
        Ok(())
    }
}

/// Double-quotes a SQL identifier, doubling every internal `"` as `""`.
///
/// Callers must validate identifiers before quoting.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    for ch in name.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

/// Validates a non-negative `limit`, `skip`, or `JoinSide.limit` value.
///
/// Negative values stop pushdown with `PushdownReason::UnbindableValue`.
pub fn validate_non_negative_bound(value: i64) -> Result<u64, PushdownReason> {
    if value < 0 {
        Err(PushdownReason::UnbindableValue)
    } else {
        Ok(value.unsigned_abs())
    }
}

/// Validates a positive `window` `offset` value for `dialect`.
///
/// Values `<= 0` return `PushdownReason::UnbindableValue`. On Postgres, values
/// above `i32::MAX` return `PushdownReason::DialectUnsupported`.
pub fn validate_window_offset(dialect: Dialect, offset: i64) -> Result<u64, PushdownReason> {
    if offset <= 0 {
        Err(PushdownReason::UnbindableValue)
    } else if dialect == Dialect::Postgres && offset > i64::from(i32::MAX) {
        Err(PushdownReason::DialectUnsupported)
    } else {
        Ok(offset.unsigned_abs())
    }
}

/// Internal SQL alias prefix family covering all 10 reserved prefixes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AliasPrefix {
    /// Table wrapper CTE (`_t`).
    Table,
    /// Stage CTE (`_s`).
    Stage,
    /// Base-scan subquery (`_b`).
    Base,
    /// Right base-scan subquery (`_rb`).
    RightBase,
    /// Left join alias (`_l`).
    Left,
    /// Right join alias (`_r`).
    Right,
    /// Hidden monotonic order column (`_ord`).
    Ord,
    /// Right join order column (`_r_ord`).
    RightOrd,
    /// Join match sentinel column (`_matched`).
    Matched,
    /// Distinct row number column (`_rn`).
    RowNum,
}

impl AliasPrefix {
    /// All 10 internal alias prefixes in stable order.
    pub const ALL: [Self; 10] = [
        Self::Table,
        Self::Stage,
        Self::Base,
        Self::RightBase,
        Self::Left,
        Self::Right,
        Self::Ord,
        Self::RightOrd,
        Self::Matched,
        Self::RowNum,
    ];

    /// Base prefix string before any collision suffix.
    #[must_use]
    pub const fn base(self) -> &'static str {
        match self {
            Self::Table => "_t",
            Self::Stage => "_s",
            Self::Base => "_b",
            Self::RightBase => "_rb",
            Self::Left => "_l",
            Self::Right => "_r",
            Self::Ord => "_ord",
            Self::RightOrd => "_r_ord",
            Self::Matched => "_matched",
            Self::RowNum => "_rn",
        }
    }
}

/// Collision-free internal alias allocator using ASCII-lowercased `BTreeSet` tracking.
#[derive(Clone, Debug)]
pub struct AliasAllocator {
    reserved: BTreeSet<String>,
    counters: [usize; 10],
    max_ident_bytes: usize,
}

const fn prefix_index(prefix: AliasPrefix) -> usize {
    match prefix {
        AliasPrefix::Table => 0,
        AliasPrefix::Stage => 1,
        AliasPrefix::Base => 2,
        AliasPrefix::RightBase => 3,
        AliasPrefix::Left => 4,
        AliasPrefix::Right => 5,
        AliasPrefix::Ord => 6,
        AliasPrefix::RightOrd => 7,
        AliasPrefix::Matched => 8,
        AliasPrefix::RowNum => 9,
    }
}

impl AliasAllocator {
    /// Builds an allocator pre-seeded with ASCII-lowercased reserved names.
    #[must_use]
    pub fn new<'a>(
        reserved_names: impl IntoIterator<Item = &'a str>,
        max_ident_bytes: usize,
    ) -> Self {
        let reserved = reserved_names
            .into_iter()
            .map(str::to_ascii_lowercase)
            .collect();
        Self {
            reserved,
            counters: [0; 10],
            max_ident_bytes,
        }
    }

    /// Reserves `name` using its ASCII-lowercased form.
    pub fn reserve(&mut self, name: &str) {
        self.reserved.insert(name.to_ascii_lowercase());
    }

    /// Returns `true` if `name` collides ASCII case-insensitively with any reserved or allocated name.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.reserved.contains(&name.to_ascii_lowercase())
    }

    fn check_len(&self, candidate: &str) -> Result<(), PushdownReason> {
        if self.max_ident_bytes > 0 && candidate.len() > self.max_ident_bytes {
            Err(PushdownReason::IdentTooLong)
        } else {
            Ok(())
        }
    }

    /// Allocates a numbered alias (e.g., `"_t0"`, `"_t1"`) avoiding ASCII case-insensitive
    /// collisions and enforcing `max_ident_bytes` (when `> 0`).
    pub fn alloc_numbered(&mut self, prefix: AliasPrefix) -> Result<String, PushdownReason> {
        let base = prefix.base();
        let idx = prefix_index(prefix);
        loop {
            let n = self.counters[idx];
            let candidate = format!("{base}{n}");
            self.check_len(&candidate)?;
            self.counters[idx] = n.saturating_add(1);
            if self.reserved.insert(candidate.to_ascii_lowercase()) {
                return Ok(candidate);
            }
        }
    }

    /// Allocates a column alias preferring `prefix.base()` (e.g., `"_ord"`), falling back
    /// to numbered suffixes (`"_ord0"`, `"_ord1"`, ...) on ASCII case-insensitive collision
    /// and enforcing `max_ident_bytes` (when `> 0`).
    pub fn alloc_unique(&mut self, prefix: AliasPrefix) -> Result<String, PushdownReason> {
        let base = prefix.base();
        self.check_len(base)?;
        if self.reserved.insert(base.to_ascii_lowercase()) {
            return Ok(base.to_string());
        }
        self.alloc_numbered(prefix)
    }
}

/// Sequential parameter placeholder allocator (`$1..$N` on Postgres, `?` on SQLite).
#[derive(Clone, Debug)]
pub struct ParamAllocator {
    dialect: Dialect,
    max_params: usize,
    params: Vec<SqlParam>,
}

impl ParamAllocator {
    /// Creates an empty placeholder allocator enforcing cumulative `max_params`.
    #[must_use]
    pub fn new(dialect: Dialect, max_params: usize) -> Self {
        Self {
            dialect,
            max_params,
            params: Vec::new(),
        }
    }

    /// Appends `value` and returns its sequential placeholder (`"$1"`..`"$N"` or `"?"`).
    ///
    /// Rejects non-finite floats (`NonFiniteFloat`), text containing `'\0'`
    /// (`UnbindableValue`), and exceeding `max_params` (`ParamLimitExceeded`).
    pub fn push(
        &mut self,
        source_param: Option<String>,
        value: SqlBind,
    ) -> Result<String, PushdownReason> {
        if self.params.len() >= self.max_params {
            return Err(PushdownReason::ParamLimitExceeded);
        }
        match &value {
            SqlBind::Float(f) if !f.is_finite() => {
                return Err(PushdownReason::NonFiniteFloat);
            }
            SqlBind::Text(s) if s.contains('\0') => {
                return Err(PushdownReason::UnbindableValue);
            }
            _ => {}
        }
        self.params.push(SqlParam {
            source_param,
            value,
        });
        Ok(match self.dialect {
            Dialect::Postgres => format!("${}", self.params.len()),
            Dialect::Sqlite => "?".to_string(),
        })
    }

    /// Number of parameters allocated so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// Returns `true` when no parameters have been allocated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Returns all allocated parameters in placeholder order.
    #[must_use]
    pub fn params(&self) -> &[SqlParam] {
        &self.params
    }

    /// Consumes the allocator and returns all allocated parameters in placeholder order.
    #[must_use]
    pub fn into_params(self) -> Vec<SqlParam> {
        self.params
    }
}
