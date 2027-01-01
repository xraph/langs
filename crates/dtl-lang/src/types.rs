//! Standalone and schema-mode DTL types, stability marks, and use sites.

/// Standalone DTL type system extended with nullable, decimal, date, uuid, and bytes for schema mode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DtlType {
    /// Dynamic or unknown type.
    Any,
    /// Empty `null` value.
    Null,
    /// Boolean `true` or `false`.
    Bool,
    /// Signed 64-bit integer.
    Int,
    /// 64-bit IEEE 754 floating-point number.
    Float,
    /// Exact decimal number.
    Decimal,
    /// UTF-8 text string.
    String,
    /// Calendar date value.
    Date,
    /// Timestamp or datetime moment.
    Timestamp,
    /// Canonical UUID value.
    Uuid,
    /// Raw byte sequence.
    Bytes,
    /// List of elements with a shared element type.
    Array(Box<DtlType>),
    /// Unstructured key-value object.
    Object,
    /// Structural record with `(field_name, optional, field_type)` entries.
    Record(Vec<(String, bool, DtlType)>),
    /// Unvalidated JSON column value.
    Json,
    /// First-class callable lambda value.
    Function,
    /// Value that may also be `null`.
    Nullable(Box<DtlType>),
}

/// Stability mark for a built-in, host function, or checked expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stability {
    /// Output depends only on inputs (and possibly versioned external tables).
    Stable,
    /// Reads the current date or time.
    Clock,
    /// Generates random values or fresh identifiers.
    Random,
}

/// External data tables a stable expression depends on for index rebuild versioning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DataDep {
    /// Depends on IANA time-zone or calendar data.
    TimeZoneData,
    /// Depends on Unicode case, whitespace, slug, or regex tables.
    UnicodeTables,
}

/// Where a checked expression will be used in schema mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UseSite {
    /// Row filter expression.
    Filter,
    /// Virtual computed column expression.
    ComputedColumn,
    /// Persisted stored column expression.
    StoredColumn,
    /// Row check constraint expression.
    Check,
    /// Column or range bound expression.
    Bound,
    /// Index key expression.
    Index,
    /// Access-control rule expression.
    AccessRule,
    /// Saved DTL function, noting whether outside service calls are permitted.
    SavedFunction {
        /// Whether this saved function is declared as calling outside services.
        outside_service: bool,
    },
    /// Background job expression.
    BackgroundJob,
}
