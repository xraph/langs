//! Core SQL dialect, schema, option, and redacted bind parameter types.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use dql_lang::{DqlError, ErrorKind};

use crate::ident::validate_schema_ident;

pub(crate) fn bad_value_error(message: &'static str) -> DqlError {
    DqlError {
        kind: ErrorKind::BadValue,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: message.to_string(),
        suggestion: None,
        dtl: None,
    }
}

/// Target SQL dialect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    /// PostgreSQL (tested against Postgres 17 semantics in `spec/dql.md`).
    Postgres,
    /// SQLite 3.32.0+ (callers on older builds lower `max_params` to 999).
    Sqlite,
}

/// Scalar value bound strictly through SQL driver parameters (never interpolated).
///
/// Custom `Debug` prints only the variant name and `<redacted>`, never the value (`Q43`).
/// `Timestamp(DateTimeValue)` joins in piece `2.16b` when `dtl-lang` links.
#[derive(Clone, PartialEq)]
pub enum SqlBind {
    /// SQL `NULL`.
    Null,
    /// Boolean (`TRUE`/`FALSE` in Postgres; `1`/`0` integer in SQLite).
    Bool(bool),
    /// Exact signed 64-bit integer.
    Int(i64),
    /// Finite IEEE 754 float (`NaN` and infinity are refused during binding).
    Float(f64),
    /// UTF-8 text without `\0`.
    Text(String),
}

impl fmt::Debug for SqlBind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Null => "SqlBind::Null",
            Self::Bool(_) => "SqlBind::Bool(<redacted>)",
            Self::Int(_) => "SqlBind::Int(<redacted>)",
            Self::Float(_) => "SqlBind::Float(<redacted>)",
            Self::Text(_) => "SqlBind::Text(<redacted>)",
        };
        f.write_str(label)
    }
}

/// One positional bind parameter in exact placeholder emission order.
///
/// Custom `Debug` prints `source_param` and `<redacted>`, never the value (`Q43`).
#[derive(Clone, PartialEq)]
pub struct SqlParam {
    /// Logical origin (`Some(name)` for caller `$name` or `plan.given`; `None` for internal binds).
    pub source_param: Option<String>,
    /// Typed value to pass to the SQL driver.
    pub value: SqlBind,
}

impl fmt::Debug for SqlParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqlParam")
            .field("source_param", &self.source_param)
            .field("value", &self.value)
            .finish()
    }
}

/// Static column type metadata required for safe SQL pushdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SqlType {
    /// Exact signed 64-bit integer.
    Int,
    /// IEEE 754 float.
    Float,
    /// UTF-8 text.
    Text,
    /// Boolean.
    Bool,
    /// Timestamp.
    Timestamp,
    /// JSON, array, object, or other non-scalar value (only `is_null`/`is_not_null` allowed).
    Other,
}

/// Stored timestamp format and precision contract for `SqlType::Timestamp` columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimestampPrecision {
    /// Sub-microsecond instants may exist or format is unknown (blocks pushdown).
    UnknownOrSubMicro,
    /// Postgres `timestamptz` holding microsecond precision only (`nanos % 1000 == 0`).
    PostgresMicros,
    /// SQLite text stored strictly as UTC `YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ` (exact 9 fractional digits).
    SqliteFixedUtcNanos,
}

/// Metadata for one column on a table allowed into SQL generation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "explicit fail-closed column safety flags"
)]
pub struct SqlColumnMeta {
    /// Column name.
    pub name: String,
    /// Static column type.
    pub ty: SqlType,
    /// True when the column may hold `NULL`.
    pub nullable: bool,
    /// True when the column may hold `NaN`, `+Infinity`, or `-Infinity` (blocks float pushdown).
    pub may_have_nan_or_inf: bool,
    /// True when this single column is uniquely constrained (allows `lookup` pushdown).
    pub unique: bool,
    /// True when all stored values are pure ASCII (required for case-insensitive pushdown).
    pub ascii_only: bool,
    /// Format/precision guarantee for `SqlType::Timestamp` columns (ignored for other types).
    pub ts_precision: TimestampPrecision,
}

/// Per-table schema contract required before `dql-sql` emits any SQL for that table.
///
/// The key in `SqlOptions::tables` is the sole table name (no duplicate `name` field).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlTableSchema {
    /// Mandatory tenant-isolation column name; must exist in `columns` with `SqlType::Text`.
    pub tenant_column: String,
    /// When `false`, `tenant_column` is filtered in the base scan only and excluded from visible columns.
    pub expose_tenant_column: bool,
    /// Known columns (no duplicates); unknown column references stop pushdown cleanly.
    pub columns: Vec<SqlColumnMeta>,
    /// Optional deterministic tie-break columns (no duplicates; unique tuple required for deterministic ties).
    pub stable_order: Vec<String>,
}

/// Compilation options controlling dialect, schemas, and driver bind limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlOptions {
    /// Target SQL dialect.
    pub dialect: Dialect,
    /// Schemas keyed by table name. Missing table stops pushdown (fail closed).
    pub tables: BTreeMap<String, SqlTableSchema>,
    /// Cumulative max bind parameters (`1..=65_535` Postgres, `1..=32_766` SQLite).
    pub max_params: usize,
    /// Max `IN` list length (`>= 1`; default `100_000` per `spec/dql.md#8-limits`).
    pub max_in_items: usize,
    /// Max identifier UTF-8 bytes (`1..=63` Postgres; `0` = unchecked on SQLite).
    pub max_ident_bytes: usize,
    /// Emit `AS MATERIALIZED` on CTEs (default `true` on Postgres 12+, `false` on SQLite).
    pub materialize_ctes: bool,
}

impl SqlOptions {
    /// Builds safe defaults for `dialect` and `tables`:
    /// `max_params` = `65_535` (Postgres) / `32_766` (SQLite),
    /// `max_in_items` = `100_000`,
    /// `max_ident_bytes` = `63` (Postgres) / `0` (SQLite),
    /// `materialize_ctes` = `true` (Postgres) / `false` (SQLite).
    #[must_use]
    pub fn new(dialect: Dialect, tables: BTreeMap<String, SqlTableSchema>) -> Self {
        let (max_params, max_ident_bytes, materialize_ctes) = match dialect {
            Dialect::Postgres => (65_535, 63, true),
            Dialect::Sqlite => (32_766, 0, false),
        };
        Self {
            dialect,
            tables,
            max_params,
            max_in_items: 100_000,
            max_ident_bytes,
            materialize_ctes,
        }
    }

    /// Rejects invalid caps, bad schema/tenant/column/order identifiers, duplicate
    /// column or `stable_order` names (ASCII case-insensitive), missing or non-text
    /// `tenant_column`, and `tenant_column` inside `stable_order` when
    /// `expose_tenant_column` is `false` (`ErrorKind::BadValue`).
    ///
    /// `compile_sql` (piece `2.16b`) additionally enforces `stable_order` column
    /// existence, exact casing, `SqlType::Other`, and `may_have_nan_or_inf`.
    #[allow(
        clippy::result_large_err,
        reason = "public SqlOptions::validate signature specified by brief 2.16 returns DqlError directly"
    )]
    pub fn validate(&self) -> Result<(), DqlError> {
        let max_param_cap = match self.dialect {
            Dialect::Postgres => 65_535,
            Dialect::Sqlite => 32_766,
        };
        if !(1..=max_param_cap).contains(&self.max_params) {
            return Err(bad_value_error("max_params out of range for dialect"));
        }
        if self.max_in_items < 1 {
            return Err(bad_value_error("max_in_items must be at least 1"));
        }
        if self.dialect == Dialect::Postgres && !(1..=63).contains(&self.max_ident_bytes) {
            return Err(bad_value_error("max_ident_bytes out of range for Postgres"));
        }

        for (table_name, schema) in &self.tables {
            validate_schema_ident(table_name, self.max_ident_bytes)?;
            validate_schema_ident(&schema.tenant_column, self.max_ident_bytes)?;

            let mut col_names = BTreeSet::new();
            let mut tenant_ok = false;
            for col in &schema.columns {
                validate_schema_ident(&col.name, self.max_ident_bytes)?;
                if !col_names.insert(col.name.to_ascii_lowercase()) {
                    return Err(bad_value_error("duplicate column name in table schema"));
                }
                if col.name == schema.tenant_column && col.ty == SqlType::Text {
                    tenant_ok = true;
                }
            }
            if !tenant_ok {
                return Err(bad_value_error(
                    "tenant_column must exist in columns with type Text",
                ));
            }

            let tenant_lower = schema.tenant_column.to_ascii_lowercase();
            let mut order_names = BTreeSet::new();
            for order_col in &schema.stable_order {
                validate_schema_ident(order_col, self.max_ident_bytes)?;
                let order_lower = order_col.to_ascii_lowercase();
                if !order_names.insert(order_lower.clone()) {
                    return Err(bad_value_error("duplicate stable_order column name"));
                }
                if !schema.expose_tenant_column && order_lower == tenant_lower {
                    return Err(bad_value_error(
                        "hidden tenant_column cannot appear in stable_order",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Reason why pushdown stopped at the source or a stage (never carries row or parameter values).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PushdownReason {
    /// Step or source is not supported for SQL pushdown.
    UnsupportedStep,
    /// Step contains a DTL expression (`Expr`).
    ContainsExpr,
    /// Table is absent from `SqlOptions::tables`.
    UnknownTable,
    /// Referenced column is absent from tracked columns.
    UnknownColumn,
    /// Table lacks a valid `SqlType::Text` tenant column.
    MissingTenantColumn,
    /// Incompatible operand or column types.
    TypeMismatch,
    /// Comparison or join mixes `Int` and `Float`.
    IntFloatComparison,
    /// Non-finite float operand or column (`NaN` / infinity).
    NonFiniteFloat,
    /// Case-insensitive match with non-ASCII pattern or column.
    NonAsciiCaseInsensitive,
    /// Case-sensitive `LIKE` / `NOT LIKE` requested on SQLite.
    SqliteCaseSensitiveLike,
    /// `lookup` targets a non-unique right column.
    NonUniqueLookup,
    /// Order-sensitive step lacks `stable_order`.
    MissingStableOrder,
    /// Stage uses or is referenced by `from @id`.
    StageReference,
    /// Feature is unsupported on the target dialect.
    DialectUnsupported,
    /// Cumulative bind count or `IN` list exceeds configured limits.
    ParamLimitExceeded,
    /// Value cannot be safely bound as a SQL parameter.
    UnbindableValue,
    /// Plan or internal identifier exceeds `max_ident_bytes`.
    IdentTooLong,
}

/// Diagnostic entry describing the source cutoff or first stage not pushed to SQL.
///
/// Source-level cutoffs use `step_index: 0, op: "source"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedStep {
    /// Zero-based stage index (`0` for source-level cutoff).
    pub step_index: usize,
    /// Step operator name (`"source"` for source-level cutoff).
    pub op: &'static str,
    /// Reason pushdown stopped.
    pub reason: PushdownReason,
}
