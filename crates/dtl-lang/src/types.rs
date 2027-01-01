//! Standalone and schema-mode DTL types, stability marks, and use sites.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Ast, ExprId, ExprKind, TextPart, TypeExpr, TypeId, UnaryOp};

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

impl DtlType {
    pub(crate) const fn is_nullable(&self) -> bool {
        matches!(self, Self::Nullable(_))
    }

    pub(crate) fn unwrap_nullable(&self) -> &Self {
        match self {
            Self::Nullable(inner) => inner.as_ref(),
            other => other,
        }
    }

    pub(crate) fn make_nullable(self) -> Self {
        match self {
            Self::Nullable(_) | Self::Null | Self::Any | Self::Json => self,
            other => Self::Nullable(Box::new(other)),
        }
    }

    pub(crate) const fn is_json(&self) -> bool {
        matches!(self, Self::Json)
    }

    pub(crate) const fn is_num(&self) -> bool {
        matches!(self, Self::Int | Self::Float)
    }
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

impl Stability {
    pub(crate) const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Random, _) | (_, Self::Random) => Self::Random,
            (Self::Clock, _) | (_, Self::Clock) => Self::Clock,
            (Self::Stable, Self::Stable) => Self::Stable,
        }
    }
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

impl UseSite {
    pub(crate) const fn allows_query(self) -> bool {
        matches!(
            self,
            Self::Filter | Self::ComputedColumn | Self::SavedFunction { .. } | Self::BackgroundJob
        )
    }

    pub(crate) const fn allows_outside(self) -> bool {
        matches!(
            self,
            Self::BackgroundJob
                | Self::SavedFunction {
                    outside_service: true
                }
        )
    }

    pub(crate) const fn requires_stable(self) -> bool {
        matches!(
            self,
            Self::Index | Self::Check | Self::StoredColumn | Self::Bound
        )
    }

    pub(crate) const fn requires_condition(self) -> bool {
        matches!(self, Self::Filter | Self::Check | Self::AccessRule)
    }
}

pub(crate) fn elem_type_of(ty: &DtlType) -> DtlType {
    match ty.unwrap_nullable() {
        DtlType::Array(inner) => inner.as_ref().clone(),
        DtlType::Json => DtlType::Json,
        _ => DtlType::Any,
    }
}

pub(crate) fn coalesce_types(left: DtlType, right: DtlType) -> DtlType {
    if right == DtlType::Null || right.is_nullable() {
        return merge_types(left, right);
    }
    merge_non_null(left.unwrap_nullable().clone(), right)
}

pub(crate) fn merge_types(left: DtlType, right: DtlType) -> DtlType {
    if left == right {
        return left;
    }
    match (left, right) {
        (DtlType::Json, _) | (_, DtlType::Json) => DtlType::Json,
        (DtlType::Any, _) | (_, DtlType::Any) => DtlType::Any,
        (DtlType::Nullable(a), DtlType::Null) | (DtlType::Null, DtlType::Nullable(a)) => {
            DtlType::Nullable(a)
        }
        (DtlType::Nullable(a), DtlType::Nullable(b)) => merge_non_null(*a, *b).make_nullable(),
        (DtlType::Nullable(a), b) | (b, DtlType::Nullable(a)) => {
            merge_non_null(*a, b).make_nullable()
        }
        (DtlType::Null, other) | (other, DtlType::Null) => other.make_nullable(),
        (a, b) => merge_non_null(a, b),
    }
}

fn merge_non_null(left: DtlType, right: DtlType) -> DtlType {
    if left == right {
        return left;
    }
    match (left, right) {
        (DtlType::Json, _) | (_, DtlType::Json) => DtlType::Json,
        (DtlType::Decimal, DtlType::Int) | (DtlType::Int, DtlType::Decimal) => DtlType::Decimal,
        (DtlType::Float, DtlType::Int) | (DtlType::Int, DtlType::Float) => DtlType::Float,
        (DtlType::Array(a), DtlType::Array(b)) => DtlType::Array(Box::new(merge_types(*a, *b))),
        _ => DtlType::Any,
    }
}

pub(crate) fn eq_compatible(
    ast: &Ast,
    lhs_id: ExprId,
    rhs_id: ExprId,
    lhs: &DtlType,
    rhs: &DtlType,
) -> bool {
    let a = lhs.unwrap_nullable();
    let b = rhs.unwrap_nullable();
    if a == &DtlType::Null || b == &DtlType::Null {
        return true;
    }
    if a == &DtlType::Bytes || b == &DtlType::Bytes {
        return matches!(
            (a, b),
            (DtlType::Bytes, DtlType::Bytes | DtlType::Any) | (DtlType::Any, DtlType::Bytes)
        );
    }
    if a == &DtlType::Any || b == &DtlType::Any || a.is_json() || b.is_json() {
        return true;
    }
    if a == &DtlType::Decimal || b == &DtlType::Decimal {
        return decimal_compatible(ast, lhs_id, rhs_id, a, b);
    }
    if a == &DtlType::Date || b == &DtlType::Date {
        return (a == &DtlType::Date && (b == &DtlType::Date || is_valid_date_lit(ast, rhs_id)))
            || (b == &DtlType::Date && is_valid_date_lit(ast, lhs_id));
    }
    if a == &DtlType::Uuid || b == &DtlType::Uuid {
        return (a == &DtlType::Uuid && (b == &DtlType::Uuid || is_valid_uuid_lit(ast, rhs_id)))
            || (b == &DtlType::Uuid && is_valid_uuid_lit(ast, lhs_id));
    }
    if a.is_num() && b.is_num() {
        return true;
    }
    a == b
        || matches!(
            (a, b),
            (
                DtlType::Object | DtlType::Record(_),
                DtlType::Object | DtlType::Record(_)
            )
        )
}

pub(crate) fn decimal_compatible(
    ast: &Ast,
    lhs_id: ExprId,
    rhs_id: ExprId,
    lhs: &DtlType,
    rhs: &DtlType,
) -> bool {
    (lhs == &DtlType::Decimal
        && (rhs == &DtlType::Decimal || rhs == &DtlType::Int || is_numeric_literal(ast, rhs_id)))
        || (rhs == &DtlType::Decimal && (lhs == &DtlType::Int || is_numeric_literal(ast, lhs_id)))
}

pub(crate) fn ord_compatible(
    ast: &Ast,
    lhs_id: ExprId,
    rhs_id: ExprId,
    lhs: &DtlType,
    rhs: &DtlType,
) -> bool {
    if lhs == &DtlType::Bytes || rhs == &DtlType::Bytes {
        return false;
    }
    if lhs == &DtlType::Any || rhs == &DtlType::Any || lhs.is_json() || rhs.is_json() {
        return true;
    }
    if matches!(lhs, DtlType::Decimal | DtlType::Date | DtlType::Uuid)
        || matches!(rhs, DtlType::Decimal | DtlType::Date | DtlType::Uuid)
    {
        return eq_compatible(ast, lhs_id, rhs_id, lhs, rhs);
    }
    (lhs.is_num() && rhs.is_num())
        || matches!(
            (lhs, rhs),
            (DtlType::String, DtlType::String) | (DtlType::Timestamp, DtlType::Timestamp)
        )
}

pub(crate) fn is_numeric_literal(ast: &Ast, id: ExprId) -> bool {
    let mut cur = id;
    loop {
        match ast.expr(cur) {
            Some((ExprKind::Int(_) | ExprKind::Float { .. }, _)) => return true,
            Some((
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr,
                },
                _,
            )) => cur = *expr,
            _ => return false,
        }
    }
}

fn extract_plain_string(ast: &Ast, id: ExprId) -> Option<String> {
    let Some((ExprKind::Text(parts), _)) = ast.expr(id) else {
        return None;
    };
    let mut out = String::new();
    for part in parts {
        match part {
            TextPart::Literal(s) => out.push_str(s),
            TextPart::Expr(_) => return None,
        }
    }
    Some(out)
}

fn is_valid_date_lit(ast: &Ast, id: ExprId) -> bool {
    let Some(s) = extract_plain_string(ast, id) else {
        return false;
    };
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        parse_ascii_digits(&b[0..4]),
        parse_ascii_digits(&b[5..7]),
        parse_ascii_digits(&b[8..10]),
    ) else {
        return false;
    };
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap => 29,
        _ => 28,
    };
    day <= max_day
}

fn is_valid_uuid_lit(ast: &Ast, id: ExprId) -> bool {
    let Some(s) = extract_plain_string(ast, id) else {
        return false;
    };
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &ch)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Some(val)
}

pub(crate) fn resolve_type_expr(
    ast: &Ast,
    id: TypeId,
    typedefs: &BTreeMap<&str, TypeId>,
) -> DtlType {
    let mut cur = id;
    let mut list_depth = 0usize;
    let mut visiting = BTreeSet::new();
    let mut out = loop {
        match ast.ty(cur).map(|(t, _)| t) {
            Some(TypeExpr::List(inner)) => {
                list_depth += 1;
                cur = *inner;
            }
            Some(TypeExpr::Named(name)) => match name.as_str() {
                "int" => break DtlType::Int,
                "float" => break DtlType::Float,
                "string" | "text" => break DtlType::String,
                "bool" => break DtlType::Bool,
                "null" => break DtlType::Null,
                "array" => break DtlType::Array(Box::new(DtlType::Any)),
                "object" => break DtlType::Object,
                "datetime" | "timestamp" => break DtlType::Timestamp,
                "decimal" => break DtlType::Decimal,
                "date" => break DtlType::Date,
                "uuid" => break DtlType::Uuid,
                "bytes" => break DtlType::Bytes,
                "json" => break DtlType::Json,
                _ => {
                    if let Some(&target) = typedefs.get(name.as_str())
                        && visiting.insert(name.as_str())
                    {
                        cur = target;
                    } else {
                        break DtlType::Any;
                    }
                }
            },
            Some(TypeExpr::Record(_)) | None => break DtlType::Object,
        }
    };
    for _ in 0..list_depth {
        out = DtlType::Array(Box::new(out));
    }
    out
}
