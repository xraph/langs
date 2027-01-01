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
            Self::Nullable(_) | Self::Null => self,
            other => Self::Nullable(Box::new(other)),
        }
    }

    pub(crate) const fn is_json(&self) -> bool {
        matches!(self, Self::Json)
    }

    pub(crate) const fn is_num(&self) -> bool {
        matches!(self, Self::Int | Self::Float)
    }

    pub(crate) fn contains_json(&self) -> bool {
        has_nested_type(self, |t| matches!(t, Self::Json))
    }

    pub(crate) fn contains_bytes(&self) -> bool {
        has_nested_type(self, |t| matches!(t, Self::Bytes))
    }
}

fn has_nested_type(root: &DtlType, pred: impl Fn(&DtlType) -> bool) -> bool {
    let mut stack = vec![root];
    while let Some(ty) = stack.pop() {
        if pred(ty) {
            return true;
        }
        match ty {
            DtlType::Nullable(inner) | DtlType::Array(inner) => stack.push(inner),
            DtlType::Record(fields) => {
                for (_, _, fty) in fields {
                    stack.push(fty);
                }
            }
            _ => {}
        }
    }
    false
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

pub(crate) fn is_decimal_float_pair(a: &DtlType, b: &DtlType) -> bool {
    matches!(
        (a.unwrap_nullable(), b.unwrap_nullable()),
        (DtlType::Decimal, DtlType::Float) | (DtlType::Float, DtlType::Decimal)
    )
}

/// Maximum nested `DtlType::Record` depth permitted during type checking.
pub(crate) const MAX_RECORD_DEPTH: usize = 16;

/// Maximum total type nodes permitted in a constructed `DtlType::Record`.
pub(crate) const MAX_RECORD_NODES: usize = 512;

/// Returns `Some((max_depth, node_count))` when `ty` fits within record limits.
pub(crate) fn record_budget_stats(
    ty: &DtlType,
    max_depth: usize,
    max_nodes: usize,
) -> Option<(usize, usize)> {
    let mut stack = vec![(ty, 0usize)];
    let mut nodes = 0usize;
    let mut deepest = 0usize;
    while let Some((cur, depth)) = stack.pop() {
        nodes += 1;
        if nodes > max_nodes || depth > max_depth {
            return None;
        }
        deepest = deepest.max(depth);
        match cur {
            DtlType::Nullable(inner) | DtlType::Array(inner) => {
                stack.push((inner, depth));
            }
            DtlType::Record(fields) => {
                for (_, _, fty) in fields {
                    stack.push((fty, depth + 1));
                }
            }
            _ => {}
        }
    }
    Some((deepest, nodes))
}

/// Inserts or overwrites a record field (keeping the last entry) and enforces record limits.
pub(crate) fn record_field_insert(
    fields: &mut Vec<(String, bool, DtlType)>,
    counts: &mut Vec<usize>,
    total_nodes: &mut usize,
    key: String,
    opt: bool,
    ty: DtlType,
) -> bool {
    let Some((_, n)) = record_budget_stats(&ty, MAX_RECORD_DEPTH - 1, MAX_RECORD_NODES) else {
        return false;
    };
    if let Some(idx) = fields.iter().position(|(k, _, _)| k == &key) {
        *total_nodes = total_nodes.saturating_sub(counts[idx]) + n;
        fields[idx].1 = opt;
        fields[idx].2 = ty;
        counts[idx] = n;
    } else {
        *total_nodes += n;
        fields.push((key, opt, ty));
        counts.push(n);
    }
    *total_nodes <= MAX_RECORD_NODES
}

fn unwrap_nullable_owned(ty: DtlType) -> DtlType {
    match ty {
        DtlType::Nullable(inner) => *inner,
        other => other,
    }
}

fn dedup_record_fields(fields: Vec<(String, bool, DtlType)>) -> Vec<(String, bool, DtlType)> {
    let mut out: Vec<(String, bool, DtlType)> = Vec::new();
    for (k, opt, ty) in fields {
        if let Some(slot) = out.iter_mut().find(|(ek, _, _)| ek == &k) {
            slot.1 = opt;
            slot.2 = ty;
        } else {
            out.push((k, opt, ty));
        }
    }
    out
}

enum MergeTask {
    Enter(DtlType, DtlType, usize),
    WrapArray,
    WrapNullable,
    FinishRecord {
        slots: Vec<(String, bool, Option<DtlType>)>,
        count: usize,
    },
}

pub(crate) fn try_coalesce_types(left: DtlType, right: DtlType) -> Option<DtlType> {
    if left == DtlType::Null {
        return Some(right);
    }
    if right == DtlType::Null || right.is_nullable() {
        return try_merge_types(left, right);
    }
    try_merge_types(unwrap_nullable_owned(left), right)
}

pub(crate) fn coalesce_strict_compatible(
    ast: &Ast,
    lhs_id: ExprId,
    rhs_id: ExprId,
    left: &DtlType,
    right: &DtlType,
) -> bool {
    let mut a = left.unwrap_nullable();
    let mut b = right.unwrap_nullable();
    let mut in_array = false;
    loop {
        if a == b
            || matches!(a, DtlType::Null | DtlType::Any | DtlType::Json)
            || matches!(b, DtlType::Null | DtlType::Any | DtlType::Json)
        {
            return true;
        }
        if let (DtlType::Array(inner_a), DtlType::Array(inner_b)) = (a, b) {
            a = inner_a.unwrap_nullable();
            b = inner_b.unwrap_nullable();
            in_array = true;
            continue;
        }
        if a == &DtlType::Decimal || b == &DtlType::Decimal {
            return if in_array {
                matches!(
                    (a, b),
                    (DtlType::Decimal, DtlType::Int) | (DtlType::Int, DtlType::Decimal)
                )
            } else {
                decimal_compatible(ast, lhs_id, rhs_id, a, b)
            };
        }
        return (a.is_num() && b.is_num())
            || (!in_array && left.is_nullable() && right.is_nullable());
    }
}

fn push_record_merge(
    a: Vec<(String, bool, DtlType)>,
    b: Vec<(String, bool, DtlType)>,
    depth: usize,
    stack: &mut Vec<MergeTask>,
) -> bool {
    if depth >= MAX_RECORD_DEPTH {
        return false;
    }
    let a = dedup_record_fields(a);
    let mut b_opts: Vec<Option<(String, bool, DtlType)>> =
        dedup_record_fields(b).into_iter().map(Some).collect();
    let mut slots = Vec::new();
    let mut pending = Vec::new();
    for (ak, a_opt, a_ty) in a {
        if let Some(bi) = b_opts
            .iter()
            .position(|e| e.as_ref().is_some_and(|(bk, _, _)| bk == &ak))
            && let Some((_, b_opt, b_ty)) = b_opts[bi].take()
        {
            slots.push((ak, a_opt || b_opt, None));
            pending.push((a_ty, b_ty));
        } else {
            slots.push((ak, true, Some(a_ty)));
        }
    }
    for (bk, _, b_ty) in b_opts.into_iter().flatten() {
        slots.push((bk, true, Some(b_ty)));
    }
    if slots.len() >= MAX_RECORD_NODES {
        return false;
    }
    stack.push(MergeTask::FinishRecord {
        slots,
        count: pending.len(),
    });
    for (at, bt) in pending.into_iter().rev() {
        stack.push(MergeTask::Enter(at, bt, depth + 1));
    }
    true
}

pub(crate) fn try_merge_types(left: DtlType, right: DtlType) -> Option<DtlType> {
    let mut stack = vec![MergeTask::Enter(left, right, 0)];
    let mut results: Vec<DtlType> = Vec::new();
    while let Some(task) = stack.pop() {
        match task {
            MergeTask::WrapArray => {
                let inner = results.pop().unwrap_or(DtlType::Any);
                results.push(DtlType::Array(Box::new(inner)));
            }
            MergeTask::WrapNullable => {
                let inner = results.pop().unwrap_or(DtlType::Null);
                results.push(inner.make_nullable());
            }
            MergeTask::FinishRecord { slots, count } => {
                let start = results.len().saturating_sub(count);
                let mut merged_vals = results.drain(start..);
                let mut fields = Vec::new();
                let mut counts = Vec::new();
                let mut total_nodes = 1usize;
                for (k, opt, ready) in slots {
                    let ty = ready.unwrap_or_else(|| merged_vals.next().unwrap_or(DtlType::Any));
                    if !record_field_insert(&mut fields, &mut counts, &mut total_nodes, k, opt, ty)
                    {
                        return None;
                    }
                }
                drop(merged_vals);
                results.push(DtlType::Record(fields));
            }
            MergeTask::Enter(l, r, depth) => {
                if l == r {
                    results.push(l);
                    continue;
                }
                if l.is_nullable() || r.is_nullable() || l == DtlType::Null || r == DtlType::Null {
                    let a = unwrap_nullable_owned(l);
                    let b = unwrap_nullable_owned(r);
                    if a == DtlType::Null {
                        results.push(b.make_nullable());
                    } else if b == DtlType::Null {
                        results.push(a.make_nullable());
                    } else {
                        stack.push(MergeTask::WrapNullable);
                        stack.push(MergeTask::Enter(a, b, depth));
                    }
                    continue;
                }
                match (l, r) {
                    (DtlType::Json, _) | (_, DtlType::Json) => results.push(DtlType::Json),
                    (DtlType::Bytes, _) | (_, DtlType::Bytes) => results.push(DtlType::Bytes),
                    (DtlType::Decimal, DtlType::Int) | (DtlType::Int, DtlType::Decimal) => {
                        results.push(DtlType::Decimal);
                    }
                    (DtlType::Float, DtlType::Int) | (DtlType::Int, DtlType::Float) => {
                        results.push(DtlType::Float);
                    }
                    (DtlType::Array(x), DtlType::Array(y)) => match (*x, *y) {
                        (DtlType::Any, other) | (other, DtlType::Any) => {
                            results.push(DtlType::Array(Box::new(other)));
                        }
                        (x, y) => {
                            stack.push(MergeTask::WrapArray);
                            stack.push(MergeTask::Enter(x, y, depth));
                        }
                    },
                    (DtlType::Record(a), DtlType::Record(b)) => {
                        if !push_record_merge(a, b, depth, &mut stack) {
                            return None;
                        }
                    }
                    _ => results.push(DtlType::Any),
                }
            }
        }
    }
    results.pop()
}

pub(crate) fn eq_compatible(
    ast: &Ast,
    lhs_id: ExprId,
    rhs_id: ExprId,
    lhs: &DtlType,
    rhs: &DtlType,
) -> bool {
    let mut a = lhs.unwrap_nullable();
    let mut b = rhs.unwrap_nullable();
    let mut in_array = false;
    loop {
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
        if let (DtlType::Array(inner_a), DtlType::Array(inner_b)) = (a, b) {
            a = inner_a.unwrap_nullable();
            b = inner_b.unwrap_nullable();
            in_array = true;
            continue;
        }
        if a == &DtlType::Decimal || b == &DtlType::Decimal {
            return if in_array {
                matches!(
                    (a, b),
                    (DtlType::Decimal, DtlType::Decimal | DtlType::Int)
                        | (DtlType::Int, DtlType::Decimal)
                )
            } else {
                decimal_compatible(ast, lhs_id, rhs_id, a, b)
            };
        }
        if a == &DtlType::Date || b == &DtlType::Date {
            return (a == &DtlType::Date
                && (b == &DtlType::Date || (!in_array && is_valid_date_lit(ast, rhs_id))))
                || (b == &DtlType::Date && !in_array && is_valid_date_lit(ast, lhs_id));
        }
        if a == &DtlType::Uuid || b == &DtlType::Uuid {
            return (a == &DtlType::Uuid
                && (b == &DtlType::Uuid || (!in_array && is_valid_uuid_lit(ast, rhs_id))))
                || (b == &DtlType::Uuid && !in_array && is_valid_uuid_lit(ast, lhs_id));
        }
        if a.is_num() && b.is_num() {
            return true;
        }
        return a == b
            || matches!(
                (a, b),
                (
                    DtlType::Object | DtlType::Record(_),
                    DtlType::Object | DtlType::Record(_)
                )
            );
    }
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
    if lhs == &DtlType::Null
        || rhs == &DtlType::Null
        || lhs == &DtlType::Bytes
        || rhs == &DtlType::Bytes
    {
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
        match ast.expr_at(cur).0 {
            ExprKind::Int(_) | ExprKind::Float { .. } => return true,
            ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => cur = *expr,
            _ => return false,
        }
    }
}

pub(crate) fn extract_plain_string(ast: &Ast, id: ExprId) -> Option<String> {
    let ExprKind::Text(parts) = ast.expr_at(id).0 else {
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
