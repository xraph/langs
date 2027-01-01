//! Canonical DQL text writer (stub).

use crate::error::{DqlError, ErrorKind};
use crate::plan::Plan;

/// Writes a `Plan` in the canonical DQL text layout from `spec/dql.md#the-standard-layout`.
#[allow(
    clippy::result_large_err,
    reason = "public write_text signature specified by brief 2.9 returns DqlError directly"
)]
pub fn write_text(_plan: &Plan) -> Result<String, DqlError> {
    Err(DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "text writer is not yet implemented".to_string(),
        suggestion: None,
        dtl: None,
    })
}
