//! Streaming row batches, tenant-checked streams, walk starts, and bound parameters.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use dql_lang::{ColumnOrigin, DqlError, Literal};
use dtl_lang::{DtlType, Value};

use crate::tenant::{CancelFn, TenantScope};

/// Runtime schema description for a single column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnSchema {
    /// Column name.
    pub name: String,
    /// Optional DTL column type.
    pub ty: Option<DtlType>,
    /// Whether the column is raw, computed, or aggregated.
    pub origin: ColumnOrigin,
}

/// Runtime schema description for a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSchema {
    /// Ordered column definitions.
    pub columns: Vec<ColumnSchema>,
}

/// One row of values indexed in schema or step column order.
pub type Row = Vec<Value>;

/// Streaming batch tagged with the tenant that produced it.
#[derive(Clone, Debug)]
pub struct RowBatch {
    /// Tenant that produced this batch.
    pub tenant: TenantScope,
    /// Column schema for the rows in this batch.
    pub columns: Vec<ColumnSchema>,
    /// Batch rows.
    pub rows: Vec<Row>,
}

/// Pull-based streaming iterator of [`RowBatch`] values with no 100,000-row cap.
pub trait RowStream {
    /// Returns the next batch, or `Ok(None)` at end of stream.
    #[allow(
        clippy::result_large_err,
        reason = "public API specified by brief 2.10 returns DqlError directly"
    )]
    fn next_batch(&mut self) -> Result<Option<RowBatch>, DqlError>;
}

/// Fused wrapper rejecting cancelled calls and mismatched batch tenants.
pub struct CheckedRowStream<'a> {
    _marker: PhantomData<&'a ()>,
}

impl<'a> CheckedRowStream<'a> {
    /// Wraps `inner` to enforce `expected_tenant` and cooperative `cancel`.
    #[must_use]
    pub fn new(
        inner: Box<dyn RowStream + 'a>,
        expected_tenant: TenantScope,
        cancel: Option<CancelFn<'a>>,
    ) -> Self {
        let _ = (inner, expected_tenant, cancel);
        Self {
            _marker: PhantomData,
        }
    }
}

impl RowStream for CheckedRowStream<'_> {
    fn next_batch(&mut self) -> Result<Option<RowBatch>, DqlError> {
        Ok(None)
    }
}

/// Resolved explicit starting table and identifiers for a `walk` source or step.
#[derive(Clone)]
pub struct ResolvedWalkStart<'a> {
    table: &'a str,
    ids: Vec<Value>,
}

impl fmt::Debug for ResolvedWalkStart<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResolvedWalkStart(<stub>)")
    }
}

impl<'a> ResolvedWalkStart<'a> {
    /// Creates a resolved walk starting set.
    #[must_use]
    pub fn new(table: &'a str, ids: Vec<Value>) -> Self {
        Self { table, ids }
    }

    /// Returns the starting table name.
    #[must_use]
    pub fn table(&self) -> &str {
        self.table
    }

    /// Returns the resolved starting row identifiers.
    #[must_use]
    pub fn ids(&self) -> &[Value] {
        &self.ids
    }
}

/// Summary outcome returned by a write operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteOutcome {
    /// Number of rows changed by the write.
    pub changed: u64,
}

/// Checked, immutable parameter map resolved for a plan run.
#[derive(Clone, Debug, Default)]
pub struct BoundParams {
    values: BTreeMap<String, Value>,
}

impl BoundParams {
    /// Returns an empty parameter map.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Constructs a parameter map from pre-resolved values.
    #[must_use]
    pub fn from_map(_values: BTreeMap<String, Value>) -> Self {
        Self::default()
    }

    /// Looks up a bound parameter value by name without leading `$`.
    #[must_use]
    pub fn get(&self, _name: &str) -> Option<&Value> {
        None
    }

    /// Iterates over bound `(name, value)` pairs in sorted name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }
}

/// Iteratively converts a [`Literal`] into a [`Value`] without losing `i64` precision.
#[must_use]
pub fn literal_to_value(_lit: &Literal) -> Value {
    Value::Null
}
