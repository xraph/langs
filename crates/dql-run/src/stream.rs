//! Streaming row batches, tenant-checked streams, walk starts, and bound parameters.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use dql_lang::{ColumnOrigin, DqlError, ErrorKind, Literal};
use dtl_lang::{DtlType, Value};

use crate::tenant::{CancelFn, TenantScope, static_error};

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
    inner: Option<Box<dyn RowStream + 'a>>,
    expected_tenant: TenantScope,
    cancel: Option<CancelFn<'a>>,
}

impl<'a> CheckedRowStream<'a> {
    /// Wraps `inner` to enforce `expected_tenant` and cooperative `cancel`.
    #[must_use]
    pub fn new(
        inner: Box<dyn RowStream + 'a>,
        expected_tenant: TenantScope,
        cancel: Option<CancelFn<'a>>,
    ) -> Self {
        Self {
            inner: Some(inner),
            expected_tenant,
            cancel,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_some_and(|cancel| cancel())
    }
}

impl RowStream for CheckedRowStream<'_> {
    fn next_batch(&mut self) -> Result<Option<RowBatch>, DqlError> {
        let Some(mut inner) = self.inner.take() else {
            return Ok(None);
        };
        if self.is_cancelled() {
            drop(inner);
            return Err(cancelled_error());
        }
        let batch = match inner.next_batch() {
            Ok(Some(batch)) => batch,
            Ok(None) => return Ok(None),
            Err(err) => return Err(err),
        };
        if batch.tenant != self.expected_tenant {
            drop(inner);
            return Err(static_error(
                ErrorKind::NotAllowed,
                "batch tenant does not match expected scope",
            ));
        }
        if self.is_cancelled() {
            drop(inner);
            return Err(cancelled_error());
        }
        self.inner = Some(inner);
        Ok(Some(batch))
    }
}

fn cancelled_error() -> DqlError {
    static_error(ErrorKind::Cancelled, "query cancelled")
}

/// Resolved explicit starting table and identifiers for a `walk` source or step.
#[derive(Clone)]
pub struct ResolvedWalkStart<'a> {
    table: &'a str,
    ids: Vec<Value>,
}

impl fmt::Debug for ResolvedWalkStart<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedWalkStart")
            .field("table", &self.table)
            .field("ids", &self.ids.len())
            .finish()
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
    pub fn from_map(values: BTreeMap<String, Value>) -> Self {
        Self { values }
    }

    /// Looks up a bound parameter value by name without leading `$`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    /// Iterates over bound `(name, value)` pairs in sorted name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }
}

enum LitOp<'a> {
    Enter(&'a Literal),
    FinishList(usize),
    FinishObject(Vec<&'a str>),
}

/// Iteratively converts a [`Literal`] into a [`Value`] without losing `i64` precision.
#[must_use]
pub fn literal_to_value(lit: &Literal) -> Value {
    let mut work = vec![LitOp::Enter(lit)];
    let mut values = Vec::new();

    while let Some(op) = work.pop() {
        match op {
            LitOp::Enter(Literal::Null) => values.push(Value::Null),
            LitOp::Enter(Literal::Bool(b)) => values.push(Value::Bool(*b)),
            LitOp::Enter(Literal::Int(n)) => values.push(Value::Int(*n)),
            LitOp::Enter(Literal::Float(f)) => values.push(Value::Float(*f)),
            LitOp::Enter(Literal::Text(s)) => values.push(Value::String(Arc::from(s.as_str()))),
            LitOp::Enter(Literal::List(items)) => {
                work.push(LitOp::FinishList(items.len()));
                work.extend(items.iter().rev().map(LitOp::Enter));
            }
            LitOp::Enter(Literal::Object(map)) => {
                let keys = map.keys().map(String::as_str).collect();
                work.push(LitOp::FinishObject(keys));
                work.extend(map.values().rev().map(LitOp::Enter));
            }
            LitOp::FinishList(len) => {
                let start = values.len() - len;
                let items = values.drain(start..).collect();
                values.push(Value::Array(items));
            }
            LitOp::FinishObject(keys) => {
                let start = values.len() - keys.len();
                let map = keys
                    .into_iter()
                    .zip(values.drain(start..))
                    .map(|(k, v)| (Arc::from(k), v))
                    .collect();
                values.push(Value::Object(Arc::new(map)));
            }
        }
    }

    values.pop().unwrap_or(Value::Null)
}
